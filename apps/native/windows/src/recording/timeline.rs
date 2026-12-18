//! Source-relative trim/scrub controls. Drag state stays on the UI thread;
//! the worker coalesces decoding and publishes accepted edits atomically.
use captures_app::recording_timeline::{
    TIMELINE_BUTTON_ZOOM_FACTOR, TIMELINE_WHEEL_ZOOM_FACTOR, TimelineTrimDrag, TimelineTrimEdge,
    TimelineViewport, format_precise_time, frame_step_ms, timeline_ticks,
};

use super::*;

type RulerCacheKey = (u64, u64, u64, u32);
type CachedRulerTicks = Vec<(f64, bool, Option<gfx::Text>)>;

type StripBrushCache = std::cell::RefCell<Option<(usize, usize, ID2D1BitmapBrush1)>>;

pub(super) struct Timeline {
    pub start: u64,
    pub end: u64,
    pub generation: u64,
    pub displayed_generation: u64,
    pub pending: bool,
    pub resume: bool,
    pub drag: Option<(Target, TimelineTrimDrag)>,
    pub scrubbing: bool,
    pub strip: Option<ID2D1Bitmap1>,
    strip_brush: StripBrushCache,
    pub viewport: TimelineViewport,
    pub zoom_strip: Option<(u64, u64, ID2D1Bitmap1)>,
    zoom_strip_brush: StripBrushCache,
    pub zoom_strip_generation: u64,
    pub pan_drag: Option<(f32, f64)>,
    cached_summary: std::cell::RefCell<Option<(String, u32, gfx::Text)>>,
    cached_playhead: std::cell::RefCell<Option<(String, gfx::Text)>>,
    cached_ruler: std::cell::RefCell<Option<(RulerCacheKey, CachedRulerTicks)>>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            start: 0,
            end: 0,
            generation: 0,
            displayed_generation: 0,
            pending: false,
            resume: false,
            drag: None,
            scrubbing: false,
            strip: None,
            strip_brush: std::cell::RefCell::new(None),
            viewport: TimelineViewport::full(1.),
            zoom_strip: None,
            zoom_strip_brush: std::cell::RefCell::new(None),
            zoom_strip_generation: 0,
            pan_drag: None,
            cached_summary: std::cell::RefCell::new(None),
            cached_playhead: std::cell::RefCell::new(None),
            cached_ruler: std::cell::RefCell::new(None),
        }
    }
}

impl Timeline {
    pub(super) fn release_brushes(&self) {
        self.strip_brush.borrow_mut().take();
        self.zoom_strip_brush.borrow_mut().take();
    }
}

impl Recording {
    pub fn trim_range(&self, target: Target) -> Option<(u64, u64, u64)> {
        let duration = self.presented.as_ref()?.duration_ms.max(1);
        match target {
            Target::TrimStart => {
                Some((self.timeline.start, 0, self.timeline.end.saturating_sub(1)))
            }
            Target::TrimEnd => Some((self.timeline.end, self.timeline.start + 1, duration)),
            _ => None,
        }
    }

    pub(super) fn timeline_ruler(&self) -> Rect {
        let r = self.rects[TIMELINE];
        let pad = self.t.n("s-6");
        Rect::new(
            r.x + pad + 1.,
            r.y + self.t.n("s-5") + 20. + self.t.n("s-2"),
            (r.w - 2. * pad - 2.).max(1.),
            ui::TIMELINE_RULER_HEIGHT,
        )
    }

    pub(super) fn timeline_track(&self) -> Rect {
        let ruler = self.timeline_ruler();
        Rect::new(
            ruler.x,
            ruler.y + ruler.h + 2.,
            ruler.w,
            ui::TIMELINE_TRACK_HEIGHT,
        )
    }

    pub(super) fn timeline_pan_bar(&self) -> Rect {
        let track = self.timeline_track();
        if !self.timeline.viewport.is_zoomed() {
            return Rect::new(track.x, track.y + track.h, track.w, 0.);
        }
        Rect::new(
            track.x,
            track.y + track.h + self.t.n("s-3"),
            track.w,
            ui::TIMELINE_PAN_BAR_HEIGHT,
        )
    }

    fn timeline_tools_top(&self) -> f32 {
        let pan = self.timeline_pan_bar();
        pan.y + pan.h + self.t.n("s-3")
    }

    fn timeline_step_group_rect(&self) -> Rect {
        let track = self.timeline_track();
        Rect::new(track.x, self.timeline_tools_top(), 62., 28.)
    }

    fn timeline_zoom_group_rect(&self) -> Rect {
        let track = self.timeline_track();
        Rect::new(
            track.x + track.w - 106.,
            self.timeline_tools_top(),
            106.,
            28.,
        )
    }

    pub(super) fn layout_timeline(&mut self) {
        let preview = self.rects[PREVIEW];
        self.rects[TIMELINE] = Rect::new(
            preview.x,
            preview.y + preview.h + self.t.n("s-5"),
            preview.w,
            self.timeline_height(),
        );
        let track = self.timeline_track();
        let inset = self.t.n("s-2");
        let vp = self.timeline.viewport;
        for (target, time) in [
            (Target::TrimStart, self.timeline.start),
            (Target::TrimEnd, self.timeline.end),
        ] {
            let ratio = vp.ratio_of(time as f64).unwrap_or(-1.);
            if (-0.01..=1.01).contains(&ratio) {
                let x = track.x + inset + (track.w - 2. * inset) * ratio as f32;
                self.rects[slot(target)] =
                    Rect::new(x - inset, track.y - 3., 2. * inset, track.h + 6.);
            } else {
                self.rects[slot(target)] = Rect::default();
            }
            self.dirty[slot(target)] = true;
        }
        let step_group = self.timeline_step_group_rect();
        self.rects[slot(Target::StepBack)] =
            Rect::new(step_group.x + 2., step_group.y + 2., 28., 24.);
        self.rects[slot(Target::StepForward)] =
            Rect::new(step_group.x + 32., step_group.y + 2., 28., 24.);
        let zoom_group = self.timeline_zoom_group_rect();
        self.rects[slot(Target::TimelineZoomOut)] =
            Rect::new(zoom_group.x + 2., zoom_group.y + 2., 28., 24.);
        self.rects[slot(Target::TimelineZoomReset)] =
            Rect::new(zoom_group.x + 32., zoom_group.y + 2., 42., 24.);
        self.rects[slot(Target::TimelineZoomIn)] =
            Rect::new(zoom_group.x + 76., zoom_group.y + 2., 28., 24.);
        for target in [
            Target::StepBack,
            Target::StepForward,
            Target::TimelineZoomOut,
            Target::TimelineZoomReset,
            Target::TimelineZoomIn,
        ] {
            self.dirty[slot(target)] = true;
        }
        self.dirty[TIMELINE] = true;
    }

    pub(super) fn timeline_height(&self) -> f32 {
        let pan_extra = if self.timeline.viewport.is_zoomed() {
            self.t.n("s-3") + ui::TIMELINE_PAN_BAR_HEIGHT
        } else {
            0.
        };
        self.t.n("s-5")
            + 20.
            + self.t.n("s-2")
            + ui::TIMELINE_RULER_HEIGHT
            + 2.
            + ui::TIMELINE_TRACK_HEIGHT
            + pan_extra
            + self.t.n("s-3")
            + 28.
            + self.t.n("s-5")
            + 2.
    }

    pub(super) fn load_timeline(&mut self) {
        self.timeline.strip = None;
        self.clear_zoom_strip();
        let cancel = CancelToken::default();
        self.worker.thumbnail_cancel = Some(cancel.clone());
        let _ = self.worker.jobs.send(Job::Thumbnails(cancel));
    }

    pub(super) fn clear_zoom_strip(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), ZOOM_STRIP_TIMER);
            }
        }
        if let Some(cancel) = self.worker.zoom_thumbnail_cancel.take() {
            cancel.cancel();
        }
        self.timeline.zoom_strip_generation = self.timeline.zoom_strip_generation.wrapping_add(1);
        self.timeline.zoom_strip = None;
    }

    pub(super) fn schedule_zoom_strip(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), ZOOM_STRIP_TIMER);
            }
        }
        if let Some(cancel) = self.worker.zoom_thumbnail_cancel.take() {
            cancel.cancel();
        }
        self.timeline.zoom_strip_generation = self.timeline.zoom_strip_generation.wrapping_add(1);
        if !self.timeline.viewport.is_zoomed() {
            self.timeline.zoom_strip = None;
            return;
        }
        if !self.hwnd.is_invalid() {
            unsafe {
                SetTimer(
                    Some(self.hwnd),
                    ZOOM_STRIP_TIMER,
                    ui::TIMELINE_ZOOM_STRIP_DEBOUNCE_MS as u32,
                    None,
                );
            }
        }
    }

    pub(super) fn zoom_strip_due(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), ZOOM_STRIP_TIMER);
            }
        }
        let vp = self.timeline.viewport;
        if !vp.is_zoomed() || self.closing || self.replacing {
            return;
        }
        let cancel = CancelToken::default();
        self.worker.zoom_thumbnail_cancel = Some(cancel.clone());
        self.worker.zoom_thumbnails(worker::ZoomStripRequest {
            generation: self.timeline.zoom_strip_generation,
            start_ms: vp.start_ms.round().max(0.) as u64,
            span_ms: vp.span_ms.round().max(1.) as u64,
            cancel,
        });
    }

    pub(super) fn set_timeline_viewport(&mut self, next: TimelineViewport, schedule_strip: bool) {
        let clamped = next.clamped();
        let prev = self.timeline.viewport;
        let was_zoomed = prev.is_zoomed();
        let now_zoomed = clamped.is_zoomed();
        self.timeline.viewport = clamped;
        if !now_zoomed {
            self.clear_zoom_strip();
        } else if schedule_strip
            && ((clamped.start_ms - prev.start_ms).abs() > 0.5
                || (clamped.span_ms - prev.span_ms).abs() > 0.5)
        {
            self.schedule_zoom_strip();
        }
        if was_zoomed != now_zoomed {
            let _ = self.layout();
        } else {
            self.layout_timeline();
        }
        self.events.push(Event::Name(Target::TimelineZoomReset));
    }

    pub(super) fn zoom_timeline_step(&mut self, zoom_in: bool) {
        let factor = if zoom_in {
            TIMELINE_BUTTON_ZOOM_FACTOR
        } else {
            1. / TIMELINE_BUTTON_ZOOM_FACTOR
        };
        self.zoom_timeline_around_playhead(factor);
    }

    pub(super) fn zoom_timeline_around_playhead(&mut self, factor: f64) {
        let next = self
            .timeline
            .viewport
            .zoom_around_time(factor, self.preview.position_ms as f64);
        self.set_timeline_viewport(next, true);
    }

    pub(super) fn reset_timeline_zoom(&mut self) {
        let duration = self.presented.as_ref().map_or(1, |p| p.duration_ms.max(1));
        self.set_timeline_viewport(TimelineViewport::full(duration as f64), true);
    }

    pub(super) fn step_frames(&mut self, delta_frames: i64) {
        let Some(p) = self.presented.as_ref() else {
            return;
        };
        let step = frame_step_ms(p.source_fps);
        let mag = delta_frames.unsigned_abs().saturating_mul(step);
        let target = if delta_frames < 0 {
            self.preview.position_ms.saturating_sub(mag)
        } else {
            self.preview.position_ms.saturating_add(mag)
        };
        if self.preview.playing {
            self.stop_preview();
        }
        self.timeline.resume = false;
        self.seek_timeline_and_reveal(target);
    }

    pub(super) fn seek_timeline_and_reveal(&mut self, position_ms: u64) {
        self.seek_timeline(position_ms);
        let vp = self.timeline.viewport;
        if vp.is_zoomed() {
            let next = vp.ensure_visible(self.preview.position_ms as f64);
            if (next.start_ms - vp.start_ms).abs() > 0.5 {
                self.set_timeline_viewport(next, true);
            }
        }
    }

    pub(super) fn pan_thumb_geometry(&self) -> (f32, f32, f32, f32) {
        let bar = self.timeline_pan_bar();
        let vp = self.timeline.viewport;
        let duration = vp.duration_ms.max(1.);
        let raw_w = (vp.span_ms / duration) as f32 * bar.w;
        let thumb_w = raw_w.clamp(24.0_f32.min(bar.w), bar.w);
        let scrollable_ms = (duration - vp.span_ms).max(1.);
        let scrollable_w = (bar.w - thumb_w).max(0.);
        let thumb_x = bar.x + (vp.start_ms / scrollable_ms) as f32 * scrollable_w;
        (bar.x, bar.w, thumb_x, thumb_w)
    }

    pub(super) fn timeline_wheel(
        &mut self,
        msg: u32,
        x: f32,
        y: f32,
        notches: f32,
        ctrl: bool,
        shift: bool,
    ) -> bool {
        if !self.enabled(Target::TrimStart) {
            return false;
        }
        let card = self.rects[TIMELINE];
        if y >= self.rects[FOOTER].y || !card.contains(x, y) {
            return false;
        }
        if ctrl && msg == WM_MOUSEWHEEL && notches.abs() > 1e-6 {
            let track = self.timeline_track();
            let anchor = ((x - track.x) / track.w.max(1.)).clamp(0., 1.);
            let factor = TIMELINE_WHEEL_ZOOM_FACTOR.powf(f64::from(notches));
            let next = self.timeline.viewport.zoom_at(factor, f64::from(anchor));
            self.set_timeline_viewport(next, true);
            return true;
        }
        let vp = self.timeline.viewport;
        if vp.is_zoomed() {
            let pan_notches = if msg == WM_MOUSEHWHEEL {
                notches
            } else if shift && msg == WM_MOUSEWHEEL {
                -notches
            } else {
                0.
            };
            if pan_notches.abs() > 1e-6 {
                let next = vp.pan_by_ms(f64::from(pan_notches) * vp.span_ms * 0.12);
                self.set_timeline_viewport(next, true);
                return true;
            }
        }
        false
    }

    pub fn set_trim(&mut self, target: Target, value: f64) {
        let Some((_, min, max)) = self.trim_range(target) else {
            return;
        };
        if !self.enabled(target) || !value.is_finite() {
            return;
        }
        let value = value.round().clamp(min as f64, max as f64) as u64;
        if target == Target::TrimStart {
            self.timeline.start = value;
        } else {
            self.timeline.end = value;
        }
        // Show in Folder and Save change when a saved state is dropped, even
        // mid-drag, where `seek_timeline` leaves the footer alone.
        let unsaved = self.saved.take().is_some() | self.saved_fingerprint.take().is_some();
        self.edited_during_save = true;
        // The export end is exclusive; accept a preview inside the trim
        // without changing that boundary or comparison's frame identity.
        self.seek_timeline(if target == Target::TrimEnd {
            value.saturating_sub(1)
        } else {
            value
        });
        if unsaved {
            self.refresh_footer();
        }
        self.events.push(Event::Range(target));
        self.layout_timeline();
    }

    pub(super) fn seek_timeline(&mut self, position_ms: u64) {
        // The first seek cancels the comparison and greys Play and Save.
        // While its decode is pending nothing restarts the comparison
        // (`schedule_compare` waits) or changes the footer, so each later
        // step of a scrub or trim drag redraws only the timeline, not the
        // preview and every control.
        let first = !self.timeline.pending;
        if first {
            self.cancel_compare();
        }
        let Some(p) = self.presented.as_ref() else {
            return;
        };
        let mut edit = p.edit.clone();
        edit.trim_start_ms = self.timeline.start;
        edit.trim_end_ms = Some(self.timeline.end);
        let (edit, export) = self
            .output
            .values
            .specs(p.width, p.height, edit, p.export.clone());
        // General source scrubs may lie outside the selected trim. Only the
        // source's final presentation interval bounds this shared seek path.
        let position_ms = position_ms.min(p.duration_ms.saturating_sub(1));
        self.timeline.resume |= self.preview.playing;
        if self.preview.playing {
            self.stop_preview();
        }
        self.preview.position_ms = position_ms;
        self.timeline.generation += 1;
        self.timeline.pending = true;
        self.output.due = None;
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), OUTPUT_TIMER);
            }
        }
        self.worker.preview(worker::PreviewRequest {
            generation: self.timeline.generation,
            edit,
            position_ms,
            export,
            output: self.output.values.clone(),
        });
        self.dirty[TIMELINE] = true;
        if first {
            self.refresh_footer();
        }
    }

    pub(super) fn timeline_pointer(&mut self, msg: u32, x: f32, y: f32) -> bool {
        if !self.enabled(Target::TrimStart) {
            return false;
        }
        let ruler = self.timeline_ruler();
        let track = self.timeline_track();
        let pan_bar = self.timeline_pan_bar();
        let duration = self.presented.as_ref().map_or(1, |p| p.duration_ms.max(1));
        if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
            if y < 0. || y >= self.rects[FOOTER].y {
                return false;
            }
            if pan_bar.h > 0. && pan_bar.contains(x, y) {
                if msg == WM_LBUTTONDBLCLK {
                    self.reset_timeline_zoom();
                    return true;
                }
                let (bar_x, bar_w, thumb_x, thumb_w) = self.pan_thumb_geometry();
                let vp = self.timeline.viewport;
                if x >= thumb_x && x <= thumb_x + thumb_w {
                    self.timeline.pan_drag = Some((x, vp.start_ms));
                } else {
                    let ratio = ((x - bar_x) / bar_w.max(1.)).clamp(0., 1.);
                    let center = f64::from(ratio) * vp.duration_ms;
                    let next = vp.pan_to_start(center - vp.span_ms * 0.5);
                    self.set_timeline_viewport(next, true);
                    self.timeline.pan_drag = Some((x, next.start_ms));
                }
                unsafe {
                    let _ = SetFocus(Some(self.hwnd));
                    SetCapture(self.hwnd);
                }
                return true;
            }
            let target = [Target::TrimEnd, Target::TrimStart]
                .into_iter()
                .find(|&t| self.target_rect(t).contains(x, y));
            if let Some(target) = target {
                let edge = if target == Target::TrimStart {
                    TimelineTrimEdge::Start
                } else {
                    TimelineTrimEdge::End
                };
                self.timeline.drag = TimelineTrimDrag::begin(
                    edge,
                    x.into(),
                    self.timeline.start as f64,
                    self.timeline.end as f64,
                    duration as f64,
                )
                .map(|drag| (target, drag));
                self.set_focus(Some(target), false);
                self.seek_timeline(if target == Target::TrimStart {
                    self.timeline.start
                } else {
                    self.timeline.end.saturating_sub(1)
                });
            } else if track.contains(x, y) || ruler.contains(x, y) {
                self.timeline.scrubbing = true;
            } else {
                return false;
            }
            // Play and Save hold their look from here (`steady_while_dragging`).
            self.dirty[slot(Target::Play)] = true;
            self.dirty[slot(Target::Save)] = true;
            unsafe {
                let _ = SetFocus(Some(self.hwnd));
                SetCapture(self.hwnd);
            }
        }
        if !self.timeline.scrubbing
            && self.timeline.drag.is_none()
            && self.timeline.pan_drag.is_none()
        {
            return false;
        }
        if matches!(msg, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
            if let Some((start_x, start_ms0)) = self.timeline.pan_drag {
                let (_, bar_w, _, thumb_w) = self.pan_thumb_geometry();
                let vp = self.timeline.viewport;
                let scrollable_w = f64::from((bar_w - thumb_w).max(1.));
                let scrollable_ms = (vp.duration_ms - vp.span_ms).max(0.);
                let next = vp.pan_to_start(
                    start_ms0 + f64::from(x - start_x) / scrollable_w * scrollable_ms,
                );
                self.set_timeline_viewport(next, true);
            } else if let Some((target, drag)) = self.timeline.drag {
                let span = self.timeline.viewport.span_ms;
                if let Some(update) =
                    drag.update_in_span(x.into(), track.x.into(), track.w.into(), span)
                {
                    self.timeline.drag = Some((target, update.drag));
                    if update.drag.dragging {
                        self.set_trim(target, update.time_ms);
                    }
                }
            } else if let Some(time) =
                self.timeline
                    .viewport
                    .time_at_x(x.into(), track.x.into(), track.w.into())
            {
                let target_ms = (time.round() as u64).min(duration.saturating_sub(1));
                if msg == WM_LBUTTONDOWN
                    || self.preview.playing
                    || target_ms != self.preview.position_ms
                {
                    self.seek_timeline(target_ms);
                }
            }
        }
        if msg == WM_LBUTTONUP {
            self.end_timeline_drag();
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        true
    }

    pub(super) fn end_timeline_drag(&mut self) {
        self.timeline.drag = None;
        self.timeline.scrubbing = false;
        self.timeline.pan_drag = None;
        // Play and Save held their look during the drag; show their state.
        self.dirty[slot(Target::Play)] = true;
        self.dirty[slot(Target::Save)] = true;
        self.resume_timeline();
    }

    pub(super) fn resume_timeline(&mut self) {
        // GIF comparison replaces its moving source with a static sample.
        // Hiding it restores autoplay.
        if self.source_is_gif() && self.compare_visible() {
            self.timeline.resume = false;
        }
        if self.timeline.resume
            && !self.timeline.pending
            && self.timeline.drag.is_none()
            && self.crop_drag.is_none()
            && !self.timeline.scrubbing
            && self.timeline.pan_drag.is_none()
            && !self.closing
            && !self.replacing
        {
            self.timeline.resume = false;
            self.start_preview();
        }
    }

    pub(super) fn draw_timeline(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let r = self.rects[TIMELINE];
        let t = &self.t;
        let local = gfx::rect(0., 0., r.w, r.h);
        gfx::fill_round(dc, local, t.n("r-xl"), t.color("surface-raised"))?;
        gfx::border(dc, local, t.n("r-xl"), 1., t.color("border-subtle"))?;
        let vp = self.timeline.viewport;
        let precision_span = vp.span_ms.round().max(1.) as u64;
        let summary = ui::trim_summary(self.timeline.start, self.timeline.end, precision_span);
        let pad = t.n("s-6");
        let line = Rect::new(pad, t.n("s-5"), r.w - 2. * pad, 20.);
        {
            let mut cached = self.timeline.cached_summary.borrow_mut();
            let line_w_bits = line.w.to_bits();
            let hit = cached
                .as_ref()
                .is_some_and(|(text, w_bits, _)| *text == summary.range && *w_bits == line_w_bits);
            if !hit {
                let layout = self
                    .g
                    .text(t, Style::Strong, &summary.range, line.w.max(1.))?;
                self.g.ellipsis(&layout, line.w)?;
                *cached = Some((summary.range, line_w_bits, layout));
            }
            if let Some((_, _, layout)) = cached.as_ref() {
                gfx::text(
                    dc,
                    layout,
                    line.x,
                    line.y + (line.h - layout.height) / 2.,
                    t.color("text"),
                )?;
            }
        }
        {
            let playhead_label = format_precise_time(self.preview.position_ms);
            let mut cached = self.timeline.cached_playhead.borrow_mut();
            let hit = cached
                .as_ref()
                .is_some_and(|(text, _)| *text == playhead_label);
            if !hit {
                let layout = self.g.text(t, Style::Control, &playhead_label, 160.)?;
                *cached = Some((playhead_label, layout));
            }
            if let Some((_, playhead_text)) = cached.as_ref() {
                gfx::text(
                    dc,
                    playhead_text,
                    r.w - pad - playhead_text.width,
                    t.n("s-5") + (20. - playhead_text.height) / 2.,
                    t.color("text-subtle"),
                )?;
            }
        }

        // Time ruler directly above the filmstrip track.
        let ruler = self.timeline_ruler();
        let inset = t.n("s-2");
        let rx = ruler.x - r.x;
        let ry = ruler.y - r.y;
        let major_color = t.color_alpha("text-muted", 0.45);
        let minor_color = t.color_alpha("text-muted", 0.24);
        {
            let key: RulerCacheKey = (
                vp.start_ms.to_bits(),
                vp.span_ms.to_bits(),
                vp.duration_ms.to_bits(),
                ruler.w.to_bits(),
            );
            let mut cached = self.timeline.cached_ruler.borrow_mut();
            let hit = cached.as_ref().is_some_and(|(k, _)| *k == key);
            if !hit {
                let mut built = Vec::new();
                for tick in timeline_ticks(vp, f64::from(ruler.w)) {
                    let text = match tick.label {
                        Some(label) => Some(self.g.text(t, Style::Tiny, &label, 120.)?),
                        None => None,
                    };
                    built.push((tick.ratio, tick.major, text));
                }
                *cached = Some((key, built));
            }
            if let Some((_, ticks)) = cached.as_ref() {
                for (ratio, major, label_text) in ticks {
                    let tx = (rx + *ratio as f32 * ruler.w).round();
                    let tick_h = if *major { 5. } else { 3. };
                    gfx::fill(
                        dc,
                        gfx::rect(tx - 0.5, ry + ruler.h - tick_h, tx + 0.5, ry + ruler.h),
                        if *major { major_color } else { minor_color },
                    )?;
                    if let Some(text) = label_text {
                        let lx =
                            (tx - text.width / 2.).clamp(rx, (rx + ruler.w - text.width).max(rx));
                        let ly = ry + ((ruler.h - 6. - text.height) / 2.).max(0.);
                        gfx::text(dc, text, lx, ly, t.color("text-muted"))?;
                    }
                }
            }
        }

        let track = self.timeline_track();
        let (x, y) = (track.x - r.x, track.y - r.y);
        let bounds = gfx::rect(x, y, x + track.w, y + track.h);
        gfx::fill_round(dc, bounds, t.n("r-md"), t.color("surface-sunken"))?;
        let strip_rect = gfx::rect(
            x + inset,
            y + inset,
            x + track.w - inset,
            y + track.h - inset,
        );
        let strip_w = (track.w - 2. * inset).max(1.);
        let strip_h = (track.h - 2. * inset).max(1.);
        let device_key = unsafe { dc.GetDevice().map_or(0, |d| d.as_raw() as usize) };
        if let Some(strip) = &self.timeline.strip {
            unsafe {
                let bmp_key = strip.as_raw() as usize;
                let mut brush_cache = self.timeline.strip_brush.borrow_mut();
                if brush_cache
                    .as_ref()
                    .is_none_or(|(dev, bmp, _)| *dev != device_key || *bmp != bmp_key)
                {
                    let brush = dc.CreateBitmapBrush(
                        strip,
                        Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                            extendModeX: D2D1_EXTEND_MODE_CLAMP,
                            extendModeY: D2D1_EXTEND_MODE_CLAMP,
                            interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                        }),
                        None,
                    )?;
                    *brush_cache = Some((device_key, bmp_key, brush));
                }
                let brush = &brush_cache.as_ref().expect("strip brush").2;
                let size = strip.GetSize();
                let full_w = strip_w * (vp.duration_ms / vp.span_ms.max(1.)) as f32;
                let full_x = x + inset - (vp.start_ms / vp.span_ms.max(1.)) as f32 * strip_w;
                brush.SetTransform(&Matrix3x2 {
                    M11: full_w / size.width.max(1.),
                    M22: strip_h / size.height.max(1.),
                    M31: full_x,
                    M32: y + inset,
                    ..Matrix3x2::identity()
                });
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: strip_rect,
                        radiusX: t.n("r-xs"),
                        radiusY: t.n("r-xs"),
                    },
                    brush,
                );
            }
        }
        if vp.is_zoomed()
            && let Some((z_start, z_span, z_strip)) = &self.timeline.zoom_strip
        {
            let span = vp.span_ms.max(1.);
            let zx = x + inset + ((*z_start as f64 - vp.start_ms) / span) as f32 * strip_w;
            let zw = (*z_span as f64 / span) as f32 * strip_w;
            if zw > 1. {
                let clip_l = zx.max(strip_rect.left);
                let clip_r = (zx + zw).min(strip_rect.right);
                if clip_r > clip_l {
                    unsafe {
                        let bmp_key = z_strip.as_raw() as usize;
                        let mut brush_cache = self.timeline.zoom_strip_brush.borrow_mut();
                        if brush_cache
                            .as_ref()
                            .is_none_or(|(dev, bmp, _)| *dev != device_key || *bmp != bmp_key)
                        {
                            let brush = dc.CreateBitmapBrush(
                                z_strip,
                                Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                                }),
                                None,
                            )?;
                            *brush_cache = Some((device_key, bmp_key, brush));
                        }
                        let brush = &brush_cache.as_ref().expect("zoom strip brush").2;
                        let size = z_strip.GetSize();
                        brush.SetTransform(&Matrix3x2 {
                            M11: zw / size.width.max(1.),
                            M22: strip_h / size.height.max(1.),
                            M31: zx,
                            M32: y + inset,
                            ..Matrix3x2::identity()
                        });
                        dc.PushAxisAlignedClip(
                            &gfx::rect(clip_l, strip_rect.top, clip_r, strip_rect.bottom),
                            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                        );
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: strip_rect,
                                radiusX: t.n("r-xs"),
                                radiusY: t.n("r-xs"),
                            },
                            brush,
                        );
                        dc.PopAxisAlignedClip();
                    }
                }
            }
        }

        let dim = t.color_alpha(
            "surface-canvas",
            if t.appearance == "light" { 0.76 } else { 0.66 },
        );
        let time_to_local_x = |time_ms: u64| {
            let ratio = vp.ratio_of(time_ms as f64).unwrap_or(0.) as f32;
            x + ratio * track.w
        };
        let start_x = time_to_local_x(self.timeline.start).clamp(x, x + track.w);
        let end_x = time_to_local_x(self.timeline.end).clamp(x, x + track.w);
        for (left, right) in [(x, start_x), (end_x, x + track.w)] {
            if right <= left {
                continue;
            }
            unsafe {
                dc.PushAxisAlignedClip(
                    &gfx::rect(left, y, right, y + track.h),
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
            }
            let result = gfx::fill_round(dc, bounds, t.n("r-md"), dim);
            unsafe {
                dc.PopAxisAlignedClip();
            }
            result?;
        }
        gfx::border(dc, bounds, t.n("r-md"), 1., t.color("border"))?;
        let head = time_to_local_x(self.preview.position_ms);
        if head >= x - 4. && head <= x + track.w + 4. {
            gfx::fill(
                dc,
                gfx::rect(head - 1., y - 3., head + 1., y + track.h + 3.),
                t.color("text"),
            )?;
            gfx::fill_round(
                dc,
                gfx::rect(head - 5., y - 6., head + 5., y + 2.),
                2.,
                t.color("text"),
            )?;
        }

        // Overview pan scrollbar when zoomed in.
        if vp.is_zoomed() {
            let pan = self.timeline_pan_bar();
            let (bar_x, bar_w, thumb_x, thumb_w) = self.pan_thumb_geometry();
            let px = bar_x - r.x;
            let py = pan.y - r.y;
            let groove_h = 8.0_f32.min(pan.h - 2.);
            let groove_y = py + (pan.h - groove_h) / 2.;
            let groove = gfx::rect(px, groove_y, px + bar_w, groove_y + groove_h);
            gfx::fill_round(dc, groove, groove_h / 2., t.color("surface-sunken"))?;
            let duration = vp.duration_ms.max(1.) as f32;
            let trim_l = px + (self.timeline.start as f32 / duration) * bar_w;
            let trim_r = px + (self.timeline.end as f32 / duration) * bar_w;
            gfx::fill(
                dc,
                gfx::rect(
                    trim_l,
                    groove_y,
                    trim_r.max(trim_l + 1.),
                    groove_y + groove_h,
                ),
                t.color_alpha("theme-accent", 0.24),
            )?;
            let head_px = px + (self.preview.position_ms as f32 / duration) * bar_w;
            gfx::fill(
                dc,
                gfx::rect(
                    head_px - 0.75,
                    groove_y,
                    head_px + 0.75,
                    groove_y + groove_h,
                ),
                t.color("text"),
            )?;
            gfx::border(dc, groove, groove_h / 2., 1., t.color("border"))?;
            let thumb_h = 10.0_f32.min(pan.h);
            let thumb_y = py + (pan.h - thumb_h) / 2.;
            let thumb = gfx::rect(
                thumb_x - r.x,
                thumb_y,
                thumb_x - r.x + thumb_w,
                thumb_y + thumb_h,
            );
            gfx::fill_round(dc, thumb, thumb_h / 2., t.color_alpha("theme-accent", 0.38))?;
            gfx::border(
                dc,
                thumb,
                thumb_h / 2.,
                1.,
                t.color_alpha("theme-accent", 0.85),
            )?;
        }

        // Pill wells behind frame-stepping and timeline-zoom tool groups.
        for group in [
            self.timeline_step_group_rect(),
            self.timeline_zoom_group_rect(),
        ] {
            let well = gfx::rect(
                group.x - r.x,
                group.y - r.y,
                group.x - r.x + group.w,
                group.y - r.y + group.h,
            );
            let radius = group.h / 2.;
            gfx::fill_round(dc, well, radius, t.color("surface-sunken"))?;
            gfx::border(dc, well, radius, 1., t.color("border-subtle"))?;
        }

        for target in [Target::TrimStart, Target::TrimEnd] {
            let handle = self.target_rect(target);
            if handle.w <= 0. || handle.h <= 0. {
                continue;
            }
            if self.hover != Some(target)
                && !(self.focus == Some(target) && self.focus_visible)
                && !self
                    .timeline
                    .drag
                    .is_some_and(|(dragged, _)| dragged == target)
            {
                continue;
            }
            let time = if target == Target::TrimStart {
                self.timeline.start
            } else {
                self.timeline.end
            };
            let text = self.g.text(
                t,
                Style::Tiny,
                &ui::format_editor_time(time, precision_span),
                200.,
            )?;
            let width = text.width + 2. * t.n("s-3");
            let raw_left = handle.x - r.x
                + if target == Target::TrimEnd {
                    handle.w - width
                } else {
                    0.
                };
            let left = raw_left.clamp(pad, (r.w - pad - width).max(pad));
            let top = handle.y - r.y - 5. - text.height - 6.;
            gfx::fill_round(
                dc,
                gfx::rect(left, top, left + width, top + text.height + 6.),
                t.n("r-xs"),
                t.color("theme-accent"),
            )?;
            gfx::text(
                dc,
                &text,
                left + t.n("s-3"),
                top + 3.,
                t.color("theme-accent-ink"),
            )?;
        }
        Ok(())
    }

    pub(super) fn draw_timeline_tool(&self, dc: &ID2D1DeviceContext, target: Target) -> Result<()> {
        let r = self.target_rect(target);
        let all = gfx::rect(0., 0., r.w, r.h);
        let radius = r.h / 2.;
        let t = &self.t;
        let enabled = self.enabled(target);
        let hovered = enabled && self.hover == Some(target);
        let zoomed_reset =
            target == Target::TimelineZoomReset && self.timeline.viewport.is_zoomed();
        if zoomed_reset {
            gfx::shadow(dc, all, radius, t.shadow("shadow-xs"))?;
            gfx::fill_round(dc, all, radius, t.color("surface-raised"))?;
            gfx::border(dc, all, radius, 1., t.color("border-subtle"))?;
        } else if hovered {
            gfx::fill_round(dc, all, radius, t.color("surface-hover"))?;
        }
        let alpha = if enabled { 1. } else { 0.4 };
        let color = t.color_alpha(
            if zoomed_reset || hovered {
                "text"
            } else {
                "text-subtle"
            },
            alpha,
        );
        match target {
            Target::StepBack | Target::StepForward => {
                let icon = if target == Target::StepBack {
                    "step-back"
                } else {
                    "step-forward"
                };
                gfx::icon(
                    dc,
                    &self.g.factory,
                    icon,
                    &[],
                    ((r.w - 14.) / 2., (r.h - 14.) / 2., 14.),
                    1.9,
                    color,
                )?;
            }
            Target::TimelineZoomOut | Target::TimelineZoomIn => {
                let icon = if target == Target::TimelineZoomOut {
                    "minus"
                } else {
                    "plus"
                };
                gfx::icon(
                    dc,
                    &self.g.factory,
                    icon,
                    &[],
                    ((r.w - 14.) / 2., (r.h - 14.) / 2., 14.),
                    2.0,
                    color,
                )?;
            }
            Target::TimelineZoomReset => {
                let label = self.timeline.viewport.format_zoom();
                let text = self.g.text(t, Style::Tiny, &label, r.w)?;
                gfx::text(
                    dc,
                    &text,
                    ((r.w - text.width) / 2.).round(),
                    (r.h - text.height) / 2.,
                    color,
                )?;
            }
            _ => {}
        }
        if self.focus == Some(target) && self.focus_visible {
            gfx::ring(dc, all, radius, 2., 2., t.color("theme-accent"))?;
        }
        Ok(())
    }

    pub(super) fn draw_trim_handle(&self, dc: &ID2D1DeviceContext, target: Target) -> Result<()> {
        let r = self.target_rect(target);
        let t = &self.t;
        let local = gfx::rect(0., 0., r.w, r.h);
        gfx::shadow(dc, local, t.n("r-xs"), t.shadow("shadow-sm"))?;
        gfx::fill_round(dc, local, t.n("r-xs"), t.color("theme-accent"))?;
        for x in [t.n("s-1"), r.w - t.n("s-1") - 1.] {
            gfx::fill(
                dc,
                gfx::rect(x, 34., x + 1., 48.),
                t.color_alpha("theme-accent-ink", 0.45),
            )?;
        }
        if self.focus == Some(target) && self.focus_visible {
            gfx::ring(dc, local, t.n("r-xs"), 2., 4., t.color("text"))?;
        }
        Ok(())
    }
}
