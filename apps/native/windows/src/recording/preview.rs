//! Retained recording preview: one replaceable decoded frame, a cached GPU
//! bitmap, Fit/actual sizing and the shipping playback controls.
use std::cell::{Cell, RefCell};
use std::sync::{Arc, atomic::Ordering};

use image::RgbaImage;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;
use windows::core::Result;
use windows_numerics::Matrix3x2;

use super::*;
use captures_app::controls::range;

/// The toolbar speed slider: track width, thumb radius (the track's inset so
/// the thumb stays inside the control), and the fixed "200%" label width.
const SPEED_TRACK_W: f32 = 96.;
const SPEED_THUMB: f32 = 7.;
const SPEED_LABEL_W: f32 = 38.;

enum FramePixels {
    Opaque(Arc<RgbaImage>),
    RecycledOpaque {
        image: Option<Arc<RgbaImage>>,
        recycler: captures_media::PlaybackBufferRecycler,
    },
    PremultipliedRgba(Vec<u8>),
}

impl Drop for FramePixels {
    fn drop(&mut self) {
        if let Self::RecycledOpaque { image, recycler } = self
            && let Some(pixels) = image.take()
            && let Ok(raw) = Arc::try_unwrap(pixels)
        {
            recycler.recycle(raw.into_raw());
        }
    }
}

pub(super) struct Frame {
    width: u32,
    height: u32,
    pixels: FramePixels,
}

impl Frame {
    fn bytes(&self) -> &[u8] {
        match &self.pixels {
            FramePixels::Opaque(image) => image.as_raw(),
            FramePixels::RecycledOpaque { image, .. } => {
                image.as_ref().map_or(&[], |image| image.as_raw())
            }
            FramePixels::PremultipliedRgba(bytes) => bytes,
        }
    }

    fn alpha_mode(&self) -> D2D1_ALPHA_MODE {
        match &self.pixels {
            FramePixels::Opaque(_) | FramePixels::RecycledOpaque { .. } => D2D1_ALPHA_MODE_IGNORE,
            FramePixels::PremultipliedRgba(_) => D2D1_ALPHA_MODE_PREMULTIPLIED,
        }
    }

    pub fn bitmap(&self, dc: &ID2D1DeviceContext) -> Result<ID2D1Bitmap1> {
        unsafe {
            dc.CreateBitmap(
                D2D_SIZE_U {
                    width: self.width,
                    height: self.height,
                },
                Some(self.bytes().as_ptr().cast()),
                self.width * 4,
                &D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        alphaMode: self.alpha_mode(),
                    },
                    dpiX: 96.,
                    dpiY: 96.,
                    ..Default::default()
                },
            )
        }
    }

    fn premultiply_rgba(image: &RgbaImage) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(image.as_raw().len());
        for px in image.as_raw().chunks_exact(4) {
            let a = u16::from(px[3]);
            if a == u16::from(u8::MAX) {
                rgba.extend_from_slice(px);
            } else {
                let premul = |c: u8| ((u16::from(c) * a + 127) / 255) as u8;
                rgba.extend_from_slice(&[premul(px[0]), premul(px[1]), premul(px[2]), px[3]]);
            }
        }
        rgba
    }

    /// Zero-copy for opaque decoded video frames; premultiplies translucent
    /// frames (e.g. GIFs with transparency) on the media worker without
    /// swizzling RGBA to BGRA.
    pub fn from_arc(image: Arc<RgbaImage>) -> Self {
        let (width, height) = image.dimensions();
        let opaque = captures_history::is_opaque(image.as_raw());
        let pixels = if opaque {
            FramePixels::Opaque(image)
        } else {
            FramePixels::PremultipliedRgba(Self::premultiply_rgba(&image))
        };
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Zero-copy playback frame that returns its decoded RGBA buffer to
    /// `recycler` on drop instead of cloning 33 MB per 4K frame.
    pub fn from_recycled(
        image: Arc<RgbaImage>,
        recycler: captures_media::PlaybackBufferRecycler,
        known_opaque: bool,
    ) -> Self {
        let (width, height) = image.dimensions();
        let opaque = known_opaque || captures_history::is_opaque(image.as_raw());
        let pixels = if opaque {
            FramePixels::RecycledOpaque {
                image: Some(image),
                recycler,
            }
        } else {
            let rgba = Self::premultiply_rgba(&image);
            if let Ok(raw) = Arc::try_unwrap(image) {
                recycler.recycle(raw.into_raw());
            }
            FramePixels::PremultipliedRgba(rgba)
        };
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Convert on the media worker, never while painting a native control.
    pub fn new(image: &RgbaImage) -> Self {
        Self::from_arc(Arc::new(image.clone()))
    }
}

pub(super) struct Preview {
    pub frame: Option<Arc<Frame>>,
    bitmap: RefCell<Option<(ID2D1Bitmap1, D2D1_ALPHA_MODE, ID2D1BitmapBrush1)>>,
    /// `bitmap` still holds an earlier frame's pixels; the next paint copies
    /// the new frame into it instead of allocating a texture per frame.
    stale: Cell<bool>,
    /// Source-pixel scale; `None` is Fit.
    pub zoom: Option<f32>,
    pub scroll: (f32, f32),
    pub playing: bool,
    pub hovered: bool,
    pub generation: u64,
    pub position_ms: u64,
    pub playback_rate: f64,
    /// The rate the running playback job was started at.
    playing_rate: f64,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            frame: None,
            bitmap: RefCell::new(None),
            stale: Cell::new(false),
            zoom: None,
            scroll: (0., 0.),
            playing: false,
            hovered: false,
            generation: 0,
            position_ms: 0,
            playback_rate: 1.0,
            playing_rate: 1.0,
        }
    }
}

impl Preview {
    /// Drop the GPU copy of the frame; the next paint makes a new one.
    pub fn release_bitmap(&self) {
        self.bitmap.borrow_mut().take();
        self.stale.set(false);
    }
}

impl Recording {
    pub fn target_label(&self, target: Target) -> &'static str {
        if target == Target::Play && self.preview.playing {
            "Pause preview"
        } else {
            target.label()
        }
    }

    pub fn toggled(&self, target: Target) -> Option<bool> {
        match target {
            Target::Copy => Some(self.make_copy),
            Target::Loop => Some(self.worker.looping.load(Ordering::Relaxed)),
            Target::Fit => Some(self.preview.zoom.is_none()),
            Target::Actual => Some(self.preview.zoom == Some(1.)),
            Target::System => Some(!self.output.values.audio.mute_system_audio),
            Target::Microphone => Some(!self.output.values.audio.mute_microphone),
            Target::Mono => Some(self.output.values.audio.mono_output),
            Target::Crop => Some(self.output.values.crop_on),
            Target::CropLock => Some(self.output.crop_locked),
            _ => None,
        }
    }

    pub(super) fn set_preview_frame(&mut self, frame: Arc<Frame>) {
        self.preview.frame = Some(frame);
        self.preview.stale.set(true);
        self.dirty[PREVIEW] = true;
    }

    pub(super) fn take_preview_frame(&mut self) {
        let frame = self.worker.latest.lock().expect("playback mailbox").take();
        if let Some(frame) = frame
            && frame.generation == self.preview.generation
            && self.preview.playing
        {
            self.preview.position_ms = frame.position_ms;
            self.set_preview_frame(frame.frame);
            if self.timeline.viewport.is_zoomed() {
                let vp = self.timeline.viewport;
                let next = vp.follow_playhead(frame.position_ms as f64);
                if (next.start_ms - vp.start_ms).abs() > 0.5 {
                    self.set_timeline_viewport(next, true);
                }
            }
            self.dirty[TIMELINE] = true;
        }
    }

    pub(super) fn set_playback_rate(&mut self, rate: f64) {
        let rate = rate.clamp(
            captures_media::MIN_PLAYBACK_RATE,
            captures_media::MAX_PLAYBACK_RATE,
        );
        if (rate - self.preview.playback_rate).abs() < 1e-6 {
            return;
        }
        self.preview.playback_rate = rate;
        self.dirty[slot(Target::PlaybackSpeed)] = true;
        self.events.push(Event::Range(Target::PlaybackSpeed));
        self.events.push(Event::OutputValue(Target::PlaybackSpeed));
        // A slider drag updates the label live and restarts playback once,
        // on release (`apply_playback_rate`), not at every step.
        if self.output.slider != Some(Target::PlaybackSpeed) {
            self.apply_playback_rate();
        }
    }

    /// Restart a playing preview at the stored rate if it runs at another.
    pub(super) fn apply_playback_rate(&mut self) {
        if self.preview.playing
            && (self.preview.playing_rate - self.preview.playback_rate).abs() > 1e-6
        {
            self.start_preview();
        }
    }

    pub(super) fn step_playback_speed_by(&mut self, delta: i32) {
        let next = ui::step_playback_speed(self.preview.playback_rate, delta);
        self.set_playback_rate(next);
    }

    /// The speed slider's `(percent, min, max)`, as UIA's RangeValue.
    pub fn playback_speed_range(&self, target: Target) -> Option<(f64, f64, f64)> {
        (target == Target::PlaybackSpeed).then(|| {
            (
                f64::from(ui::playback_speed_percent(self.preview.playback_rate)),
                f64::from(ui::PLAYBACK_SPEED_MIN_PERCENT),
                f64::from(ui::PLAYBACK_SPEED_MAX_PERCENT),
            )
        })
    }

    /// Set the speed from a slider position in percent; it snaps to 5% steps.
    pub fn set_playback_speed_percent(&mut self, percent: f64) {
        if !self.enabled(Target::PlaybackSpeed) || !percent.is_finite() {
            return;
        }
        self.set_playback_rate(ui::playback_speed_rate(percent));
    }

    /// The speed slider's percent under pointer `x`.
    pub(super) fn playback_speed_at(&self, x: f32) -> f64 {
        let track = self.playback_speed_track();
        range::value_at(
            ((x - track.x) / track.w).into(),
            ui::PLAYBACK_SPEED_MIN_PERCENT.into(),
            ui::PLAYBACK_SPEED_MAX_PERCENT.into(),
            ui::PLAYBACK_SPEED_STEP_PERCENT.into(),
        )
    }

    /// The speed slider's 4 px track: thumb-radius inset on the left, its
    /// fixed-width percent label on the right (`layout_preview`).
    pub(super) fn playback_speed_track(&self) -> Rect {
        let r = self.target_rect(Target::PlaybackSpeed);
        Rect::new(r.x + SPEED_THUMB, r.y + r.h / 2. - 2., SPEED_TRACK_W, 4.)
    }

    pub(super) fn stop_preview(&mut self) {
        self.take_preview_frame();
        self.preview.generation += 1;
        if let Some(cancel) = self.worker.playback_cancel.take() {
            cancel.cancel();
        }
        self.preview.playing = false;
        self.dirty[slot(Target::Play)] = true;
        self.events.push(Event::Name(Target::Play));
    }

    pub(super) fn start_preview(&mut self) {
        self.cancel_compare();
        self.stop_preview();
        let cancel = CancelToken::default();
        let job = Job::Play {
            generation: self.preview.generation,
            position_ms: self.preview.position_ms,
            playback_rate: self.preview.playback_rate,
            cancel: cancel.clone(),
        };
        if self.worker.jobs.send(job).is_err() {
            self.notify(
                "The recording session closed. Reopen the editor to preview.",
                true,
            );
            return;
        }
        self.worker.playback_cancel = Some(cancel);
        self.preview.playing = true;
        self.preview.playing_rate = self.preview.playback_rate;
        self.place_play();
        self.dirty[slot(Target::Play)] = true;
        self.events.push(Event::Name(Target::Play));
    }

    pub(super) fn layout_preview(&mut self) {
        let title = self.title_rect();
        let top = if self.warning().is_some() {
            let warning = self.warning_rect();
            warning.y + warning.h + self.t.n("s-5")
        } else {
            title.y + title.h + self.t.n("s-6")
        };
        // Like Tauri, the stage follows the source, not export dimensions or
        // the playback texture (which decodes at up to 1280×720).
        let source = self.presented.as_ref();
        let media_h = source.map_or(160., |f| match self.preview.zoom {
            Some(zoom) => f.height as f32 * zoom,
            None => ((title.w - 2. - 2. * self.t.n("s-5")) * f.height as f32 / f.width as f32)
                .min(self.height * 0.52),
        });
        let height = (media_h + 2. * self.t.n("s-5")).clamp(160., self.height * 0.58);
        self.rects[PREVIEW] = Rect::new(title.x, top, title.w, 46. + height);
        // Shipping `.recording-preview-toolbar`: a 132 × 36 `.editor-segmented`
        // track (1 px border, 3 px padding) holding two `--h-sm` segments, and
        // the `--h-sm` Loop preview button `--s-4` before it.
        let right = title.x + title.w - 1. - self.t.n("s-5");
        let (track, segment) = (self.size_track(), self.t.n("h-sm"));
        let seg_w = (track.w - 8.) / 2.;
        self.rects[slot(Target::Fit)] = Rect::new(track.x + 4., track.y + 4., seg_w, segment);
        self.rects[slot(Target::Actual)] =
            Rect::new(track.x + 4. + seg_w, track.y + 4., seg_w, segment);
        let loop_x = right - track.w - self.t.n("s-4") - 116.;
        self.rects[slot(Target::Loop)] = Rect::new(loop_x, track.y + 4., 116., segment);
        // The speed slider: a thumb-inset track, then its percent label at a
        // fixed width so the track holds still as the value changes.
        let speed_w = SPEED_THUMB + SPEED_TRACK_W + SPEED_THUMB + self.t.n("s-2") + SPEED_LABEL_W;
        let speed_x = if self.shown(Target::Loop) {
            loop_x - self.t.n("s-4") - speed_w
        } else {
            right - track.w - self.t.n("s-4") - speed_w
        };
        self.rects[slot(Target::PlaybackSpeed)] =
            Rect::new(speed_x, track.y + 4., speed_w, segment);
        self.clamp_preview_scroll();
        self.place_play();
        self.dirty[PREVIEW] = true;
        for target in [
            Target::Play,
            Target::PlaybackSpeed,
            Target::Loop,
            Target::Fit,
            Target::Actual,
        ] {
            self.dirty[slot(target)] = true;
        }
        self.layout_timeline();
        self.layout_output();
    }

    /// The Fit / 100% segmented track, centered in the 46 px toolbar.
    fn size_track(&self) -> Rect {
        let r = self.rects[PREVIEW];
        let height = self.t.n("h-sm") + 8.;
        Rect::new(
            r.x + r.w - 1. - self.t.n("s-5") - 132.,
            r.y + 1. + (45. - height) / 2.,
            132.,
            height,
        )
    }

    pub(super) fn preview_view(&self) -> Rect {
        let r = self.rects[PREVIEW];
        Rect::new(r.x + 1., r.y + 46., r.w - 2., r.h - 47.)
    }

    pub(super) fn preview_media(&self) -> Rect {
        let r = self.preview_view();
        let pad = self.t.n("s-5");
        let Some(frame) = self.presented.as_ref() else {
            return Rect::default();
        };
        let scale = self.preview.zoom.unwrap_or_else(|| {
            ((r.w - 2. * pad) / frame.width as f32)
                .min((r.h - 2. * pad) / frame.height as f32)
                .max(0.)
        });
        let (w, h) = (frame.width as f32 * scale, frame.height as f32 * scale);
        Rect::new(
            r.x + ((r.w - w) / 2.).max(pad) - self.preview.scroll.0,
            r.y + ((r.h - h) / 2.).max(pad) - self.preview.scroll.1,
            w,
            h,
        )
    }

    /// Fit's source-pixel scale at Fit's stage height, whatever the zoom.
    fn preview_fit(&self) -> f32 {
        let Some(frame) = self.presented.as_ref() else {
            return 1.;
        };
        let pad = self.t.n("s-5");
        let (w, h) = (frame.width as f32, frame.height as f32);
        let width = (self.preview_view().w - 2. * pad) / w;
        let stage = ((width * h).min(self.height * 0.52) + 2. * pad)
            .min(self.height * 0.58)
            .max(160.);
        width.min((stage - 1. - 2. * pad) / h).max(0.)
    }

    /// Ctrl+wheel zoom that keeps the media point under `(x, y)` in place.
    pub(super) fn zoom_preview(&mut self, factor: f64, x: f32, y: f32) {
        let old = self.preview_media();
        let zoom = ui::preview_zoom(
            self.preview.zoom.map(f64::from),
            f64::from(self.preview_fit()),
            factor,
        )
        .map(|zoom| zoom as f32);
        if zoom == self.preview.zoom || old.w <= 0. || old.h <= 0. {
            return;
        }
        let (fx, fy) = ((x - old.x) / old.w, (y - old.y) / old.h);
        self.preview.zoom = zoom;
        self.preview.scroll = (0., 0.);
        self.layout_preview();
        let base = self.preview_media();
        self.preview.scroll = (base.x + fx * base.w - x, base.y + fy * base.h - y);
        self.clamp_preview_scroll();
        self.place_play();
        self.events.push(Event::Toggle(Target::Fit));
        self.events.push(Event::Toggle(Target::Actual));
    }

    pub(super) fn clamp_preview_scroll(&mut self) {
        let r = self.preview_view();
        let pad = 2. * self.t.n("s-5");
        let (w, h) = self
            .presented
            .as_ref()
            .map_or((0., 0.), |p| (p.width as f32, p.height as f32));
        let (x, y) = self.preview.scroll;
        self.preview.scroll = match self.preview.zoom {
            Some(zoom) => (
                x.clamp(0., (w * zoom + pad - r.w).max(0.)),
                y.clamp(0., (h * zoom + pad - r.h).max(0.)),
            ),
            None => (0., 0.),
        };
    }

    /// Play sits in the bottom-left corner of the visible media, out of the
    /// way of what a scrub inspects; compare keeps it above its label strip.
    pub(super) fn place_play(&mut self) {
        let media = self.preview_media();
        let view = self.preview_view();
        let inset = self.t.n("s-4");
        let left = media.x.max(view.x);
        let bottom = (media.y + media.h).min(view.y + view.h);
        self.rects[slot(Target::Play)] = Rect::new(
            left + inset,
            if self.compare_visible() {
                media.y + media.h - self.t.n("s-5") - 40. - 56.
            } else {
                bottom - inset - 56.
            },
            56.,
            56.,
        );
        self.dirty[slot(Target::Play)] = true;
        self.layout_crop();
        self.layout_compare();
    }

    pub fn play_clip(&self) -> Rect {
        self.preview_control_clip(Target::Play)
    }

    pub(super) fn preview_control_clip(&self, target: Target) -> Rect {
        let button = self.target_rect(target);
        let view = self.preview_view();
        let (x, y) = (button.x.max(view.x), button.y.max(view.y));
        Rect::new(
            x,
            y,
            ((button.x + button.w).min(view.x + view.w) - x).max(0.),
            ((button.y + button.h).min(view.y + view.h) - y).max(0.),
        )
    }

    /// `place_play` keeps Play inside the visible media, so this only scrolls
    /// when that is impossible (compare's strip offset while zoomed, or media
    /// smaller than the button), and then only along the clipped axis by the
    /// least distance, so it does not fight the corner placement.
    pub(super) fn reveal_play(&mut self) {
        let view = self.preview_view();
        let button = self.target_rect(Target::Play);
        let clipped = self.play_clip();
        let delta = |a: f32, b: f32, n: f32, size: f32| {
            if a < b {
                a - b
            } else {
                (a + n - b - size).max(0.)
            }
        };
        if clipped.w < button.w || clipped.h < button.h {
            if clipped.w < button.w {
                self.preview.scroll.0 += delta(button.x, view.x, button.w, view.w);
            }
            if clipped.h < button.h {
                self.preview.scroll.1 += delta(button.y, view.y, button.h, view.h);
            }
            self.clamp_preview_scroll();
            self.place_play();
            self.dirty[PREVIEW] = true;
        }
    }

    pub(super) fn draw_preview(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let r = self.rects[PREVIEW];
        let all = gfx::rect(0., 0., r.w, r.h);
        let t = &self.t;
        let radius = t.n("r-xl");
        gfx::fill_round(dc, all, radius, t.color("surface-raised"))?;
        let media = self.preview_media();
        let media_local = gfx::rect(
            media.x - r.x,
            media.y - r.y,
            media.x + media.w - r.x,
            media.y + media.h - r.y,
        );
        // Only allocate a full-card offscreen geometric-mask PushLayer when
        // zoomed/scrolled media or overlays can actually reach the card's
        // bottom rounded corners. In Fit mode (default), media stays inset and
        // `draw_preview_content` clips the rounded stage fill with a cheap
        // axis-aligned clip.
        let needs_layer = self.compare_visible()
            || self.output.values.crop_on
            || (media_local.bottom > r.h - radius
                && (media_local.left < radius || media_local.right > r.w - radius));
        if needs_layer {
            let clip = unsafe {
                self.g
                    .factory
                    .CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT {
                        rect: all,
                        radiusX: radius,
                        radiusY: radius,
                    })?
            };
            let mut layer = D2D1_LAYER_PARAMETERS1 {
                contentBounds: all,
                geometricMask: std::mem::ManuallyDrop::new(Some(clip.cast()?)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.,
                ..Default::default()
            };
            unsafe { dc.PushLayer(&layer, None::<&ID2D1Layer>) };
            let result = self.draw_preview_content(dc, true);
            unsafe {
                dc.PopLayer();
                std::mem::ManuallyDrop::drop(&mut layer.geometricMask);
            }
            result?;
        } else {
            self.draw_preview_content(dc, false)?;
        }
        gfx::border(dc, all, radius, 1., t.color("border-subtle"))?;
        Ok(())
    }

    fn draw_preview_content(&self, dc: &ID2D1DeviceContext, in_layer: bool) -> Result<()> {
        let r = self.rects[PREVIEW];
        let all = gfx::rect(0., 0., r.w, r.h);
        let t = &self.t;
        self.draw_text(
            dc,
            Style::Control,
            "Preview",
            Rect::new(t.n("s-5"), 0., 140., 46.),
            "text-muted",
            false,
        )?;
        let track = self.size_track();
        let track = gfx::rect(
            track.x - r.x,
            track.y - r.y,
            track.x + track.w - r.x,
            track.y + track.h - r.y,
        );
        let track_r = (track.bottom - track.top) / 2.;
        gfx::fill_round(dc, track, track_r, t.color("surface-sunken"))?;
        gfx::border(dc, track, track_r, 1., t.color("border-subtle"))?;
        let view = self.preview_view();
        let clip = gfx::rect(
            view.x - r.x,
            view.y - r.y,
            view.x + view.w - r.x,
            view.y + view.h - r.y,
        );
        let stage_bg = if t.appearance == "light" {
            "surface-sunken"
        } else {
            "n-1"
        };
        if in_layer {
            gfx::fill(dc, clip, t.color(stage_bg))?;
        } else {
            unsafe { dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED) };
            let stage_result = gfx::fill_round(dc, all, t.n("r-xl"), t.color(stage_bg));
            unsafe { dc.PopAxisAlignedClip() };
            stage_result?;
        }
        gfx::fill(
            dc,
            gfx::rect(1., 45., r.w - 1., 46.),
            t.color("border-subtle"),
        )?;
        let Some(frame) = &self.preview.frame else {
            return Ok(());
        };
        let mut cache = self.preview.bitmap.borrow_mut();
        unsafe {
            let mode = frame.alpha_mode();
            if self.preview.stale.replace(false)
                && !cache.as_ref().is_some_and(|(bitmap, cached_mode, _)| {
                    let size = bitmap.GetPixelSize();
                    *cached_mode == mode
                        && (size.width, size.height) == (frame.width, frame.height)
                        && bitmap
                            .CopyFromMemory(None, frame.bytes().as_ptr().cast(), frame.width * 4)
                            .is_ok()
                })
            {
                cache.take();
            }
            if cache.is_none() {
                let bitmap = frame.bitmap(dc)?;
                let brush = dc.CreateBitmapBrush(
                    &bitmap,
                    Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                    }),
                    None,
                )?;
                *cache = Some((bitmap, mode, brush));
            }
            let (_, _, brush) = cache.as_ref().expect("created bitmap");
            let media = self.preview_media();
            let media = gfx::rect(
                media.x - r.x,
                media.y - r.y,
                media.x + media.w - r.x,
                media.y + media.h - r.y,
            );
            brush.SetTransform(&Matrix3x2 {
                M11: (media.right - media.left) / frame.width as f32,
                M22: (media.bottom - media.top) / frame.height as f32,
                M31: media.left,
                M32: media.top,
                ..Matrix3x2::identity()
            });
            dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
            let result = if mode == D2D1_ALPHA_MODE_IGNORE {
                Ok(())
            } else {
                gfx::fill_round(dc, media, t.n("r-md"), t.color("glass-strong-solid"))
            };
            if result.is_ok() {
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: media,
                        radiusX: t.n("r-md"),
                        radiusY: t.n("r-md"),
                    },
                    brush,
                );
            }
            dc.PopAxisAlignedClip();
            result?;
        }
        self.draw_compare(dc)?;
        self.draw_crop(dc)
    }

    pub(super) fn draw_preview_control(
        &self,
        dc: &ID2D1DeviceContext,
        target: Target,
    ) -> Result<()> {
        let r = self.target_rect(target);
        let all = gfx::rect(0., 0., r.w, r.h);
        let t = &self.t;
        let hovered = self.hover == Some(target);
        if target == Target::Play {
            gfx::shadow(dc, all, 28., t.shadow("shadow-lg"))?;
            gfx::fill_round(
                dc,
                all,
                28.,
                t.color(if hovered {
                    "theme-accent-hover"
                } else {
                    "theme-accent"
                }),
            )?;
            gfx::border(dc, all, 28., 1., t.color("glass-border-strong"))?;
            gfx::icon(
                dc,
                &self.g.factory,
                if self.preview.playing {
                    "pause"
                } else {
                    "resume"
                },
                &[],
                (12., 12., 32.),
                2.,
                t.color("theme-accent-ink"),
            )?;
        } else if matches!(target, Target::Fit | Target::Actual) {
            // A segment of the size track: the active one is the raised pill thumb.
            let seg_r = r.h / 2.;
            if self.toggled(target) == Some(true) {
                gfx::shadow(dc, all, seg_r, t.shadow("shadow-xs"))?;
                gfx::fill_round(dc, all, seg_r, t.color("surface-raised"))?;
                gfx::border(dc, all, seg_r, 1., t.color("border-subtle"))?;
            }
            let text = self.g.text(t, Style::Control, target.label(), r.w)?;
            let color = t.color(if self.toggled(target) == Some(true) || hovered {
                "text"
            } else {
                "text-subtle"
            });
            gfx::text(
                dc,
                &text,
                ((r.w - text.width) / 2.).round(),
                (r.h - text.height) / 2.,
                color,
            )?;
        } else if target == Target::PlaybackSpeed {
            // The output volume sliders' track and thumb, then the percent.
            let track = self.playback_speed_track();
            let (x, y) = (track.x - r.x, track.y - r.y);
            let percent = ui::playback_speed_percent(self.preview.playback_rate);
            let fraction = range::fraction(
                percent.into(),
                ui::PLAYBACK_SPEED_MIN_PERCENT.into(),
                ui::PLAYBACK_SPEED_MAX_PERCENT.into(),
            ) as f32;
            let head = x + track.w * fraction;
            gfx::fill_round(dc, gfx::rect(x, y, x + track.w, y + 4.), 2., t.color("n-6"))?;
            gfx::fill_round(
                dc,
                gfx::rect(x, y, head, y + 4.),
                2.,
                t.color("theme-accent"),
            )?;
            let radius = if hovered || self.output.slider == Some(target) {
                SPEED_THUMB * 1.08
            } else {
                SPEED_THUMB
            };
            let thumb = gfx::rect(
                head - radius,
                y + 2. - radius,
                head + radius,
                y + 2. + radius,
            );
            gfx::shadow(dc, thumb, radius, t.shadow("shadow-sm"))?;
            gfx::fill_round(dc, thumb, radius, t.color("surface-raised"))?;
            gfx::border(dc, thumb, radius, 1., t.color("border-strong"))?;
            if self.focus == Some(target) && self.focus_visible {
                gfx::ring(dc, thumb, radius, 2., 4., t.color("theme-accent"))?;
            }
            self.draw_text(
                dc,
                Style::Control,
                &ui::format_playback_speed(self.preview.playback_rate),
                Rect::new(r.w - SPEED_LABEL_W, 0., SPEED_LABEL_W, r.h),
                if percent == ui::PLAYBACK_SPEED_DEFAULT_PERCENT {
                    "text-subtle"
                } else {
                    "text"
                },
                true,
            )?;
        } else {
            let selected = self.toggled(target) == Some(true);
            gfx::fill_round(
                dc,
                all,
                t.n("r-md"),
                t.color(if selected {
                    "surface-active"
                } else if hovered {
                    "surface-hover"
                } else {
                    "surface-raised"
                }),
            )?;
            if selected {
                gfx::border(dc, all, t.n("r-md"), 1., t.color("border"))?;
            }
            let text = self.g.text(t, Style::Control, target.label(), r.w)?;
            let icon_width = if target == Target::Loop { 20. } else { 0. };
            let x = (r.w - text.width - icon_width) / 2.;
            let color = t.color(if selected || hovered {
                "text"
            } else {
                "text-subtle"
            });
            if target == Target::Loop {
                gfx::icon(
                    dc,
                    &self.g.factory,
                    "loop",
                    &[],
                    (x, (r.h - 14.) / 2., 14.),
                    2.,
                    color,
                )?;
            }
            gfx::text(dc, &text, x + icon_width, (r.h - text.height) / 2., color)?;
        }
        if self.focus == Some(target) && self.focus_visible && target != Target::PlaybackSpeed {
            gfx::ring(
                dc,
                all,
                if target == Target::Play {
                    28.
                } else if matches!(target, Target::Fit | Target::Actual) {
                    t.n("r-sm")
                } else {
                    t.n("r-md")
                },
                2.,
                4.,
                t.color("theme-accent"),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    fn frame(width: u32, height: u32) -> Arc<Frame> {
        Arc::new(Frame::new(&RgbaImage::from_fn(width, height, |x, y| {
            image::Rgba(if x >= width * 7 / 8 && y >= height * 7 / 8 {
                [37, 91, 153, 255]
            } else {
                [173, 41, 88, 255]
            })
        })))
    }

    fn fixture() -> (Recording, PathBuf) {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        // Tests run in parallel and can read the same clock tick, so a
        // counter keeps each profile its own (one test's cleanup otherwise
        // removes another's).
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let profile = std::env::temp_dir().join(format!(
            "captures-playback-size-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let options = crate::parse(
            ["captures", "--profile", profile.to_str().unwrap()]
                .into_iter()
                .map(str::to_owned),
        )
        .unwrap();
        let t = Tokens::variant("light", "mustard");
        let g = Gfx::new(&t, false).unwrap();
        let mut w = Recording::new(HWND::default(), &options, "missing", g.clone(), t).unwrap();
        // No decoder is needed: feed the same accepted-still/decoded-frame
        // boundary as the worker, with known pixels at different resolutions.
        let _ = w.worker.outcomes.recv().unwrap();
        w.apply_outcome(Outcome::Opened(Ok(Presented {
            mime_type: "video/mp4".into(),
            dropped_frames: 0,
            export: captures_media::ExportSpec {
                format: captures_media::ExportFormat::Mp4,
                quality: captures_media::QualityPreset::Preserve,
                max_size_bytes: None,
                frames_per_second: None,
                gif_max_colors: None,
            },
            original: None,
            defaults: ui::SaveDefaults {
                directory: profile.to_string_lossy().into_owned(),
                stem: "Recording".into(),
            },
            frame: frame(1920, 1080),
            duration_ms: 6000,
            source_fps: Some(30),
            edit: captures_media::EditSpec::default(),
            position_ms: 0,
            width: 1920,
            height: 1080,
            output: output::Values::new(1920, 1080, &Default::default()),
            full_source: false,
            revision: 0,
            size_bytes: 100_000,
        })));
        (w, profile)
    }

    #[test]
    fn ctrl_wheel_zooms_the_preview_around_the_pointer_and_back_to_fit() {
        let (mut w, profile) = fixture();
        (w.width, w.height) = (640., 480.);
        w.layout().unwrap();
        let fit = w.preview_media();
        let (x, y) = (fit.x + fit.w * 0.75, fit.y + fit.h * 0.25);
        w.zoom_preview(2.5, x, y);
        let zoom = (fit.w / 1920. * 2.5 * 1000.).round() / 1000.;
        let zoomed = w.preview_media();
        assert!((zoomed.w - 1920. * zoom).abs() < 0.01, "{zoomed:?}");
        assert!(zoomed.w > w.preview_view().w && zoomed.h > w.preview_view().h);
        assert!(((x - zoomed.x) / zoomed.w - 0.75).abs() < 1e-3);
        assert!(((y - zoomed.y) / zoomed.h - 0.25).abs() < 1e-3);
        assert_eq!(w.toggled(Target::Fit), Some(false));
        assert_eq!(w.toggled(Target::Actual), Some(false));
        // A step across 100% stops there; zooming out past Fit returns to Fit.
        w.zoom_preview(2.5, x, y);
        assert_eq!(w.toggled(Target::Actual), Some(true));
        w.zoom_preview(0.01, x, y);
        assert_eq!(w.toggled(Target::Fit), Some(true));
        assert_eq!(w.preview_media(), fit);
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn lower_resolution_playback_keeps_scrolled_media_filling_the_viewport() {
        let (mut w, profile) = fixture();
        let g = w.g.clone();
        (w.width, w.height) = (640., 480.);
        w.layout().unwrap();
        w.activate(Target::Actual);
        w.preview.scroll = (f32::MAX, f32::MAX);
        w.clamp_preview_scroll();
        w.place_play();

        let render_pixel = |w: &Recording| unsafe {
            let properties = |bitmap_options| D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.,
                dpiY: 96.,
                bitmapOptions: bitmap_options,
                ..Default::default()
            };
            let size = D2D_SIZE_U {
                width: 640,
                height: 480,
            };
            let target =
                g.dc.CreateBitmap(size, None, 0, &properties(D2D1_BITMAP_OPTIONS_TARGET))
                    .unwrap();
            g.dc.SetTarget(&target);
            g.dc.BeginDraw();
            w.paint(&g.dc).unwrap();
            g.dc.EndDraw(None, None).unwrap();
            g.dc.SetTarget(None);
            let read =
                g.dc.CreateBitmap(
                    size,
                    None,
                    0,
                    &properties(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW),
                )
                .unwrap();
            read.CopyFromBitmap(None, &target, None).unwrap();
            let mapped = read.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            // Well inside the visible bottom-right media, away from rounded
            // edges, padding, Play and the fixed footer. At minimum size the
            // bottom of the full media view is clipped behind that footer.
            let view = w.page_visible_rect(w.preview_view());
            let x = (view.x + view.w - 30.) as usize;
            let y = (view.y + view.h - 30.) as usize;
            let pixel =
                std::slice::from_raw_parts(mapped.bits.add(y * mapped.pitch as usize + x * 4), 4)
                    .to_vec();
            read.Unmap().unwrap();
            pixel
        };
        assert_eq!(render_pixel(&w), [153, 91, 37, 255]);
        w.preview.playing = true;
        *w.worker.latest.lock().unwrap() = Some(worker::PlaybackFrame {
            generation: w.preview.generation,
            position_ms: 100,
            frame: frame(1280, 720),
        });
        w.take_preview_frame();
        assert_eq!(
            render_pixel(&w),
            [153, 91, 37, 255],
            "playback must not uncover the stage"
        );
        w.layout().unwrap();
        assert_eq!(
            render_pixel(&w),
            [153, 91, 37, 255],
            "relayout must preserve the same bottom-right source pixels"
        );
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn play_restarts_within_the_final_ten_milliseconds_on_the_first_press() {
        let (mut w, profile) = fixture();
        w.timeline.start = 1100;
        for (end, position, expected) in [
            (6000, 5999, 1100),
            (6000, 5990, 1100),
            (6000, 5989, 5989),
            (4200, 4190, 1100),
            (4200, 4189, 4189),
            (1105, 1104, 1100),
        ] {
            w.timeline.end = end;
            w.preview.position_ms = position;
            w.activate(Target::Play);
            assert!(w.preview.playing);
            assert_eq!(
                w.preview.position_ms, expected,
                "end={end}, position={position}"
            );
            w.activate(Target::Play);
            assert!(!w.preview.playing);
        }
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn looping_preview_restarts_an_empty_tail_but_not_an_empty_trim() {
        for (looping, position, restarts) in [
            (true, 5999, true),
            (false, 5999, false),
            (true, 1100, false),
        ] {
            let (mut w, profile) = fixture();
            w.presented.as_mut().unwrap().mime_type = "image/gif".into();
            w.compare.dismissed = true;
            w.timeline.start = 1100;
            w.preview.position_ms = position;
            w.preview.playing = true;
            w.worker.looping.store(looping, Ordering::Relaxed);
            w.apply_outcome(Outcome::PlaybackEnded(w.preview.generation, Ok(())));
            assert!(
                !w.preview.playing,
                "wait for the starting frame before replay"
            );
            let mut accepted = w.presented.take().unwrap();
            accepted.edit.trim_start_ms = 1100;
            accepted.position_ms = 1100;
            w.apply_outcome(Outcome::Preview(
                w.timeline.generation,
                Box::new(accepted),
                None,
            ));
            assert_eq!(w.preview.position_ms, 1100);
            assert_eq!(
                w.preview.playing, restarts,
                "looping={looping}, position={position}"
            );
            assert!(!w.error);
            drop(w);
            std::fs::remove_dir_all(profile).unwrap();
        }
    }

    #[test]
    fn editor_wide_keys_follow_tauris_recording_editor() {
        let (mut w, profile) = fixture();
        let none = (false, false, false);
        let shift = (false, false, true);
        w.set_focus(None, false);
        w.seek_timeline(1000);
        // One frame at 30 fps, not the trim handle's 1 ms step.
        assert!(w.editor_key(VK_RIGHT, none, false));
        assert_eq!(w.preview.position_ms, 1033);
        assert!(w.editor_key(VK_RIGHT, shift, false));
        assert_eq!(w.preview.position_ms, 2033);
        // I/O move the trim to the playhead; Home/End seek to the edges.
        assert!(w.editor_key(VK_I, none, false));
        assert_eq!(w.timeline.start, 2033);
        w.seek_timeline(4500);
        assert!(w.editor_key(VK_O, none, false));
        assert_eq!((w.timeline.start, w.timeline.end), (2033, 4500));
        assert!(w.editor_key(VK_HOME, none, false));
        assert_eq!(w.preview.position_ms, 2033);
        assert!(w.editor_key(VK_END, none, false));
        assert_eq!(w.preview.position_ms, 4499, "the trim end is exclusive");
        w.seek_timeline(10);
        assert!(w.editor_key(VK_LEFT, shift, false));
        assert_eq!(w.preview.position_ms, 0);

        // Space goes through Play: refused while a seek is pending, and a
        // held key doesn't toggle again.
        assert!(w.editor_key(VK_SPACE, none, false));
        assert!(
            !w.preview.playing,
            "Play is disabled while a seek is pending"
        );
        w.timeline.pending = false;
        assert!(w.editor_key(VK_SPACE, none, false));
        assert!(w.preview.playing);
        assert!(w.editor_key(VK_SPACE, none, true));
        assert!(w.preview.playing);
        assert!(w.editor_key(VK_SPACE, none, false));
        assert!(!w.preview.playing);

        // A focused control keeps its own keys; only Ctrl+S still applies.
        w.set_focus(Some(Target::TrimStart), true);
        assert!(!w.editor_key(VK_RIGHT, none, false));
        assert!(!w.editor_key(VK_I, none, false));
        assert!(!w.editor_key(VK_SPACE, none, false));
        assert!(w.editor_key(VK_S, (true, false, false), false));
        assert!(!w.editor_key(VK_S, (true, false, true), false));
        assert!(!w.editor_key(VK_S, none, false));
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn tooltips_wait_the_hover_delay_and_follow_tauris_titles() {
        use super::super::tips::Tip;
        let (mut w, profile) = fixture();
        (w.width, w.height) = (1280., 840.);
        w.layout().unwrap();
        let center = |r: Rect| (r.x + r.w / 2., r.y + r.h / 2.);
        let (sx, sy) = center(w.target_rect(Target::Save));
        let (tx, ty) = center(w.visible_target_rect(Target::TrimStart));
        assert_eq!(w.tip_at(sx, sy), Some(Tip::Save));
        assert_eq!(w.tip_at(tx, ty), Some(Tip::TrimStart));
        // Hovering waits for the delay; the timer shows it.
        w.hover_tip(w.tip_at(sx, sy));
        assert!(!w.tips_visible());
        w.tip_due();
        assert!(w.tips_visible());
        // Another anchor while one shows switches without a new delay.
        w.hover_tip(w.tip_at(tx, ty));
        let shown: Vec<_> = w
            .tips
            .fade
            .frames(&w.t, 1e12)
            .into_iter()
            .map(|f| f.0)
            .collect();
        assert_eq!(shown, [Tip::TrimStart]);
        // A press hides it until the pointer leaves that anchor.
        w.dismiss_tip();
        w.hover_tip(Some(Tip::TrimStart));
        w.tip_due();
        assert!(w.tips.fade.frames(&w.t, 1e12).is_empty());
        w.hover_tip(None);
        w.hover_tip(Some(Tip::TrimStart));
        w.tip_due();
        assert_eq!(w.tips.fade.frames(&w.t, 1e12), vec![(Tip::TrimStart, 1.)]);

        assert_eq!(w.tip_label(Tip::Play), "Play (Space)");
        w.preview.playing = true;
        assert_eq!(w.tip_label(Tip::Play), "Pause (Space)");
        assert_eq!(w.tip_label(Tip::Save), "Save (Ctrl+S)");
        assert_eq!(
            w.tip_label(Tip::Copy),
            "Save as a new file and leave the original untouched"
        );
        // The canonical source folder reads without its verbatim prefix.
        w.directory = PathBuf::from(r"\\?\S:\Videos\Captures");
        assert_eq!(w.tip_label(Tip::Destination), r"S:\Videos\Captures");
        w.directory = PathBuf::from(r"\\?\UNC\nas\share\clips");
        assert_eq!(w.tip_label(Tip::Destination), r"\\nas\share\clips");
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn timeline_keeps_source_time_and_only_accepts_the_latest_preview() {
        let (mut w, profile) = fixture();
        (w.width, w.height) = (640., 480.);
        w.layout().unwrap();
        let footer = w.target_rect(Target::Save);
        // Keyboard focus must reveal the whole handle above the fixed footer.
        w.set_focus(Some(Target::TrimStart), true);
        let handle = w.visible_target_rect(Target::TrimStart);
        assert_eq!(handle.h, 82.);
        assert!(handle.y >= 0. && handle.y + handle.h < footer.y);
        assert_eq!(w.target_rect(Target::Save).y, footer.y);
        w.key(VK_RIGHT);
        assert_eq!(w.trim_range(Target::TrimStart), Some((1, 0, 5999)));
        w.key(VK_PRIOR);
        assert_eq!(w.trim_range(Target::TrimStart), Some((1001, 0, 5999)));
        w.set_trim(Target::TrimEnd, 4200.);
        assert_eq!(w.trim_range(Target::TrimEnd), Some((4200, 1002, 6000)));
        assert_eq!(w.preview.position_ms, 4199, "trim end is exclusive");
        w.set_focus(Some(Target::TrimEnd), true);
        let end = w.target_rect(Target::TrimEnd);
        assert!(w.timeline_pointer(WM_LBUTTONDOWN, end.x + end.w / 2., end.y + end.h / 2.));
        assert_eq!((w.timeline.end, w.preview.position_ms), (4200, 4199));
        w.end_timeline_drag();

        // Full-duration trim endpoints are valid, but preview seeks must
        // remain inside the source's final presentation interval.
        w.set_trim(Target::TrimEnd, 6000.);
        assert_eq!(w.trim_range(Target::TrimEnd), Some((6000, 1002, 6000)));
        assert_eq!(w.preview.position_ms, 5999);
        w.set_focus(Some(Target::TrimEnd), true);
        w.set_trim(Target::TrimEnd, 5999.);
        w.key(VK_RIGHT);
        assert_eq!((w.timeline.end, w.preview.position_ms), (6000, 5999));
        w.set_trim(Target::TrimEnd, 5000.);
        w.key(VK_PRIOR);
        assert_eq!((w.timeline.end, w.preview.position_ms), (6000, 5999));
        w.set_trim(Target::TrimEnd, 4200.);
        let track = w.timeline_track();
        assert!(w.timeline_pointer(WM_LBUTTONDOWN, track.x + track.w - 1., track.y + 20.));
        assert!(w.timeline_pointer(WM_MOUSEMOVE, track.x + track.w, track.y + 20.));
        assert_eq!(w.preview.position_ms, 5999);
        assert_eq!(w.timeline.end, 4200, "scrubbing must not alter the trim");
        w.end_timeline_drag();

        // Scrubbing is source-relative, not restricted to the selected range.
        let track = w.timeline_track();
        assert!(w.timeline_pointer(WM_LBUTTONDOWN, track.x + track.w / 12., track.y + 20.));
        assert_eq!(w.preview.position_ms, 500);
        assert!(!w.enabled(Target::Save));
        assert!(!w.enabled(Target::Play));
        w.end_timeline_drag();
        let generation = w.timeline.generation;

        let mut stale = w.presented.take().unwrap();
        stale.edit.trim_start_ms = 100;
        stale.edit.trim_end_ms = Some(5000);
        w.apply_outcome(Outcome::Preview(generation - 1, Box::new(stale), None));
        assert_eq!((w.timeline.start, w.timeline.end), (1001, 4200));
        assert!(w.timeline.pending);

        // A failed latest decode must restore the worker's accepted edit,
        // including an earlier success whose stale UI outcome was ignored.
        let (mut source, source_profile) = fixture();
        let mut accepted = source.presented.take().unwrap();
        accepted.edit.trim_start_ms = 100;
        accepted.edit.trim_end_ms = Some(5000);
        accepted.position_ms = 800;
        w.apply_outcome(Outcome::Preview(
            generation,
            Box::new(accepted),
            Some("decode failed".into()),
        ));
        assert_eq!(
            (w.timeline.start, w.timeline.end, w.preview.position_ms),
            (100, 5000, 800)
        );
        assert!(w.enabled(Target::Save) && w.error);
        w.set_trim(Target::TrimStart, 6000.);
        assert_eq!(w.trim_range(Target::TrimStart), Some((4999, 0, 4999)));
        w.set_trim(Target::TrimEnd, 0.);
        assert_eq!(w.trim_range(Target::TrimEnd), Some((5000, 5000, 6000)));
        assert_eq!(
            w.preview.position_ms, 4999,
            "one-millisecond trim previews its start"
        );

        w.presented.as_mut().unwrap().duration_ms = 75_000;
        w.set_trim(Target::TrimEnd, 74_990.);
        w.key(VK_RIGHT);
        assert_eq!((w.timeline.end, w.preview.position_ms), (75_000, 74_999));
        w.set_focus(Some(Target::TrimStart), true);
        w.set_trim(Target::TrimStart, 1000.);
        w.key(VK_RIGHT);
        assert_eq!(w.timeline.start, 1010);
        let accepted = w.presented.take().unwrap();
        w.apply_outcome(Outcome::Preview(
            w.timeline.generation,
            Box::new(accepted),
            None,
        ));
        assert!(!w.error && w.status.is_empty());
        drop(w);
        drop(source);
        std::fs::remove_dir_all(profile).unwrap();
        std::fs::remove_dir_all(source_profile).unwrap();
    }

    #[test]
    fn comparison_tracks_accepted_edits_and_keeps_split_independent_of_save() {
        use super::super::compare::Encoded;
        let (mut w, profile) = fixture();
        let encoded = |revision, position_ms| {
            Ok(Encoded {
                revision,
                position_ms,
                before: frame(1920, 1080),
                after: frame(1920, 1080),
                bytes: 40_000,
            })
        };
        w.layout().unwrap();
        assert!(!w.shown(Target::CompareHide));
        w.choose_output(Target::QualityMode, 1);
        w.choose_output(Target::Quality, 0);
        let mut p = w.presented.take().unwrap();
        p.output = w.output.values.clone();
        (p.edit, p.export) = p.output.specs(p.width, p.height, p.edit, p.export);
        p.revision = 7;
        w.apply_outcome(Outcome::Preview(w.timeline.generation, Box::new(p), None));
        assert!(w.shown(Target::CompareHide));
        assert!(!w.enabled(Target::CompareSplit));
        let mut generation = w.compare.generation;
        w.apply_outcome(Outcome::Comparison(generation - 1, encoded(6, 0)));
        assert!(!w.shown(Target::CompareSplit));
        for (revision, position) in [(6, 0), (7, 1)] {
            w.apply_outcome(Outcome::Comparison(generation, encoded(revision, position)));
            assert!(!w.shown(Target::CompareSplit) && w.status.contains("selected frame"));
            w.schedule_compare();
            generation = w.compare.generation;
        }
        w.apply_outcome(Outcome::Comparison(generation, encoded(7, 0)));
        assert!(w.enabled(Target::CompareSplit));
        assert_eq!(
            w.presented.as_ref().unwrap().export.quality,
            captures_media::QualityPreset::Tiny
        );
        w.set_compare_split(23.4);
        w.set_focus(Some(Target::CompareSplit), true);
        w.key(VK_RIGHT);
        assert!((w.compare_range(Target::CompareSplit).unwrap().0 - 23.5).abs() < 1e-8);
        w.key(VK_PRIOR);
        assert!((w.compare_range(Target::CompareSplit).unwrap().0 - 32.3).abs() < 1e-8);
        w.key(VK_END);
        assert_eq!(w.compare_range(Target::CompareSplit), Some((94., 6., 94.)));
        let media = w.preview_media();
        assert!(w.compare_pointer(
            WM_LBUTTONDOWN,
            media.x + media.w * 0.3,
            media.y + media.h * 0.25
        ));
        w.compare_pointer(WM_MOUSEMOVE, media.x - 20., media.y + media.h * 0.25);
        w.compare_pointer(WM_LBUTTONUP, media.x - 20., media.y + media.h * 0.25);
        assert_eq!(w.compare_range(Target::CompareSplit).unwrap().0, 6.);
        assert!(w.enabled(Target::Save));
        assert_eq!(
            w.presented.as_ref().unwrap().export.quality,
            captures_media::QualityPreset::Tiny
        );
        w.activate(Target::CompareHide);
        assert!(!w.shown(Target::CompareSplit) && w.shown(Target::CompareShow));
        w.activate(Target::CompareShow);
        w.apply_outcome(Outcome::Comparison(
            w.compare.generation,
            Err("encoder unavailable".into()),
        ));
        assert!(w.status.contains("encoder unavailable") && w.enabled(Target::Save));
        w.activate(Target::CompareHide);
        w.activate(Target::CompareShow);
        w.apply_outcome(Outcome::Comparison(w.compare.generation, encoded(7, 0)));
        assert!(w.enabled(Target::CompareSplit));
        assert!(w.status.is_empty() && !w.error);
        (w.width, w.height) = (640., 480.);
        w.activate(Target::Actual);
        w.set_focus(Some(Target::CompareSplit), true);
        let visible = w.visible_target_rect(Target::CompareSplit);
        assert_eq!((visible.w, visible.h), (36., 36.));
        assert!(visible.y + visible.h + 4. <= w.rects[FOOTER].y);
        w.activate(Target::Play);
        assert!(!w.shown(Target::CompareHide));
        w.apply_outcome(Outcome::Comparison(generation, encoded(7, 0)));
        assert!(!w.shown(Target::CompareSplit));
        w.stop_preview();
        w.activate(Target::Fit);
        w.activate(Target::Crop);
        let mut p = w.presented.take().unwrap();
        p.output = w.output.values.clone();
        p.full_source = true;
        w.apply_outcome(Outcome::Preview(w.timeline.generation, Box::new(p), None));
        w.apply_outcome(Outcome::Comparison(w.compare.generation, encoded(7, 0)));
        assert!(!w.shown(Target::CompareHide) && !w.shown(Target::CompareSplit));
        let media = w.preview_media();
        // While crop is active, comparison hides so cropped frames never
        // stretch behind the uncropped crop box, and pointer drags move the crop.
        assert!(!w.compare_pointer(WM_LBUTTONDOWN, media.x + 18., media.y + 18.));
        assert!(w.crop_pointer(WM_LBUTTONDOWN, media.x + 18., media.y + 18.));
        w.crop_pointer(WM_LBUTTONUP, media.x + 18., media.y + 18.);
        w.choose_output(Target::QualityMode, 0);
        assert!(!w.compresses());
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn crop_controls_share_source_coordinates_and_keep_handles_visible() {
        use captures_media::{CropDragHandle::*, CropRect};
        let (mut w, profile) = fixture();
        (w.width, w.height) = (640., 480.);
        w.layout().unwrap();
        assert!(!w.enabled(Target::CropWidth));
        w.activate(Target::Crop);
        w.presented.as_mut().unwrap().full_source = true;
        w.set_output_number(Target::CropWidth, "640");
        w.set_output_number(Target::CropX, "17");
        w.set_output_number(Target::CropY, "29");
        assert_eq!(w.output_value(Target::CropHeight), "360");
        w.set_crop_range(Target::CropHandle(East), 625.);
        assert_eq!(
            w.output.values.crop,
            CropRect {
                x: 17,
                y: 38,
                width: 608,
                height: 342
            }
        );
        assert_eq!(w.crop_range(Target::CropHandle(East)).unwrap().0, 625.);
        w.activate(Target::CropLock);
        w.set_focus(Some(Target::CropHandle(NorthWest)), true);
        assert!(w.crop_key(VK_DOWN, true));
        assert_eq!(
            w.output.values.crop,
            CropRect {
                x: 17,
                y: 48,
                width: 608,
                height: 332
            }
        );
        w.set_output_number(Target::CropWidth, "640");
        w.set_output_number(Target::CropHeight, "360");
        w.set_output_number(Target::CropX, "100");
        w.set_output_number(Target::CropY, "200");
        w.scroll_page(-f32::MAX);
        let media = w.preview_media();
        let (sx, sy) = (media.w / 1920., media.h / 1080.);
        let (x, y) = (media.x + 200. * sx, media.y + 290. * sy);
        assert!(w.crop_pointer(WM_LBUTTONDOWN, x, y));
        assert!(w.crop_pointer(WM_MOUSEMOVE, x + 37. * sx, y - 23. * sy));
        assert_eq!(w.output.values.crop.x, 137);
        assert_eq!(w.output.values.crop.y, 177);
        assert!(w.crop_pointer(WM_LBUTTONUP, x + 100. * sx, y - 23. * sy));
        assert_eq!(
            w.output.values.crop,
            CropRect {
                x: 200,
                y: 177,
                width: 640,
                height: 360
            }
        );
        assert!(w.crop_drag.is_none());
        assert!(!w.enabled(Target::Save));
        w.set_output_number(Target::CropX, "1280");
        w.set_output_number(Target::CropY, "720");
        w.activate(Target::Actual);
        w.set_focus(Some(Target::CropHandle(SouthEast)), true);
        let target = w.target_rect(Target::CropHandle(SouthEast));
        let visible = w.visible_target_rect(Target::CropHandle(SouthEast));
        assert_eq!((visible.w, visible.h), (11., 11.));
        assert!(target.y + target.h + 4. <= w.rects[FOOTER].y);
        w.activate(Target::Crop);
        assert!(!w.shown(Target::CropHandle(SouthEast)));
        assert!(!w.enabled(Target::CropWidth));
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn output_controls_keep_drafts_ranges_and_accepted_settings_together() {
        use captures_app::recording_editor_ui::ResolutionChoice;
        let (mut w, profile) = fixture();
        (w.width, w.height) = (640., 480.);
        let p = w.presented.as_mut().unwrap();
        p.edit.audio.source_has_system_audio = true;
        p.edit.audio.source_has_microphone_audio = true;
        w.layout().unwrap();
        w.set_output_menu(Target::Resolution, true);
        w.key(VK_END);
        w.key(VK_ESCAPE);
        assert!(
            !w.shown(Target::Width),
            "highlighting then Escape does not choose"
        );
        w.set_output_menu(Target::Resolution, true);
        w.key(VK_END);
        w.key(VK_RETURN);
        assert!(w.shown(Target::Width));
        w.set_focus(Some(Target::Width), true);
        assert_eq!(
            w.visible_target_rect(Target::Width).h,
            w.target_rect(Target::Width).h
        );
        w.set_output_number(Target::Width, "1");
        assert_eq!(
            w.output.values.custom.0, 1920,
            "incomplete text must not resize"
        );
        w.set_output_number(Target::Width, "641");
        w.set_output_number(Target::Height, "479");
        let p = w.presented.as_ref().unwrap();
        let (edit, _) = w
            .output
            .values
            .specs(p.width, p.height, p.edit.clone(), p.export.clone());
        assert_eq!(
            (edit.output_width, edit.output_height),
            (Some(640), Some(478))
        );
        assert!(
            !w.enabled(Target::Save),
            "pending settings cannot save the previous edit"
        );
        w.set_output_number(Target::Width, "");
        w.key(VK_UP);
        assert_eq!(
            w.output_value(Target::Width),
            "642",
            "empty draft steps from the current value"
        );
        w.set_output_number(Target::Width, "0");
        w.set_focus(Some(Target::Height), true);
        assert_eq!(
            w.output_value(Target::Width),
            "2",
            "blur clamps to the minimum"
        );

        w.set_volume(Target::SystemVolume, 37.);
        w.set_volume(Target::MicrophoneVolume, 161.);
        w.activate(Target::System);
        assert_eq!(w.toggled(Target::System), Some(false));
        assert!(!w.enabled(Target::SystemVolume));
        w.set_volume(Target::SystemVolume, 80.);
        assert_eq!(w.volume_range(Target::SystemVolume).unwrap().0, 37.);
        w.activate(Target::System);
        w.activate(Target::Mono);
        let p = w.presented.as_ref().unwrap();
        let (edit, _) = w
            .output
            .values
            .specs(p.width, p.height, p.edit.clone(), p.export.clone());
        assert_eq!(
            (edit.audio.system_volume, edit.audio.microphone_volume),
            (0.37, 1.61)
        );
        assert!(edit.audio.mono_output && edit.audio.source_has_microphone_audio);
        assert!(!edit.audio.mute_system_audio);
        w.set_focus(Some(Target::MicrophoneVolume), true);
        w.key(VK_HOME);
        w.key(VK_PRIOR);
        assert_eq!(
            w.volume_range(Target::MicrophoneVolume),
            Some((20., 0., 200.))
        );

        let before = w.preview_media();
        let preview_height = w.rects[PREVIEW].h;
        let mut resized = w.presented.take().unwrap();
        resized.frame = frame(1282, 2);
        resized.edit.output_width = Some(1282);
        resized.edit.output_height = Some(2);
        w.apply_outcome(Outcome::Preview(
            w.timeline.generation,
            Box::new(resized),
            None,
        ));
        let after = w.preview_media();
        assert_eq!((after.w, after.h), (before.w, before.h));
        assert_eq!(
            w.rects[PREVIEW].h, preview_height,
            "export size must not move the controls"
        );

        let mut accepted = w.presented.take().unwrap();
        accepted.output.resolution = ResolutionChoice::P720;
        accepted.edit.output_width = Some(1280);
        accepted.edit.output_height = Some(720);
        w.apply_outcome(Outcome::Preview(
            w.timeline.generation,
            Box::new(accepted),
            Some("decode failed".into()),
        ));
        assert_eq!(w.output_value(Target::Resolution), "720p maximum");
        assert!(!w.shown(Target::Width));
        assert_eq!(w.volume_range(Target::SystemVolume).unwrap().0, 100.);
        assert!(w.enabled(Target::Save) && w.error);
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn format_selection_preserves_edits_and_requires_a_new_file_for_conversion() {
        use captures_media::ExportFormat;
        use captures_settings::VideoFormat;
        let (mut w, profile) = fixture();
        let p = w.presented.as_mut().unwrap();
        p.original = Some(profile.join("Recording.mp4"));
        p.edit.trim_start_ms = 700;
        p.edit.trim_end_ms = Some(4300);
        p.edit.audio.source_has_system_audio = true;
        w.make_copy = false;
        w.output.values.audio.system_volume = 0.63;
        w.output.values.fps = 12;
        w.output.values.maximum_width = 320;
        w.layout().unwrap();

        // The filename suffix is a separate, non-scrolling keyboard/pointer
        // target. Escape cancels a highlighted choice without converting.
        let rect = w.target_rect(Target::Format);
        assert_eq!(w.hit(rect.x + 5., rect.y + 5.), Some(Target::Format));
        w.set_focus(Some(Target::Format), true);
        assert!(w.output_menu_key(VK_DOWN));
        assert!(w.output_menu_key(VK_ESCAPE));
        assert_eq!(w.output_value(Target::Format), "MP4");
        assert!(!w.make_copy);

        // A format change while replacing must protect the original, even
        // when the user had typed a different destination beforehand.
        w.set_value("custom-name");
        w.directory = profile.join("elsewhere");
        w.choose_output(Target::Format, 1);
        assert_eq!(w.destination(), profile.join("Recording-edited.gif"));
        assert!(w.make_copy && !w.enabled(Target::Copy));
        w.activate(Target::Copy);
        assert!(w.make_copy);
        assert!(w.shown(Target::Fps) && !w.shown(Target::System));
        assert_eq!(w.output.values.mode, ui::QualityMode::Compress);
        assert!(!w.enabled(Target::Save));
        let mut accepted = w.presented.take().unwrap();
        accepted.output = w.output.values.clone();
        (accepted.edit, accepted.export) = accepted.output.specs(
            accepted.width,
            accepted.height,
            accepted.edit,
            accepted.export,
        );
        assert_eq!(accepted.export.format, ExportFormat::Gif);
        assert_eq!(accepted.export.frames_per_second, Some(12));
        assert_eq!(accepted.export.gif_max_colors, Some(256));
        assert_eq!(
            (accepted.edit.output_width, accepted.edit.output_height),
            (Some(320), Some(180))
        );
        assert!(accepted.edit.audio.mute_system_audio);
        assert_eq!(
            (accepted.edit.trim_start_ms, accepted.edit.trim_end_ms),
            (700, Some(4300))
        );
        w.apply_outcome(Outcome::Preview(
            w.timeline.generation,
            Box::new(accepted),
            None,
        ));
        assert!(w.enabled(Target::Save) && w.shown(Target::Play));
        // MP4 sources remain video previews even when exporting GIF.
        w.preview.playing = true;
        assert!(!w.compare_visible());
        w.preview.playing = false;

        w.choose_output(Target::Format, 0);
        assert!(w.enabled(Target::Copy));
        assert_eq!(w.destination(), profile.join("Recording-edited.mp4"));
        assert!(!w.shown(Target::Fps) && w.shown(Target::System));
        let p = w.presented.as_ref().unwrap();
        let (edit, export) =
            w.output
                .values
                .specs(p.width, p.height, p.edit.clone(), p.export.clone());
        assert_eq!(export.format, ExportFormat::Mp4);
        assert_eq!(
            (export.frames_per_second, export.gif_max_colors),
            (None, None)
        );
        assert_eq!((edit.output_width, edit.output_height), (None, None));
        assert!(!edit.audio.mute_system_audio);
        assert_eq!(edit.audio.system_volume, 0.63);
        w.activate(Target::Copy);
        assert_eq!(w.destination(), profile.join("Recording.mp4"));
        assert!(!w.make_copy);

        w.choose_output(Target::Format, 2);
        assert_eq!(w.output.values.format, VideoFormat::WebM);
        assert!(w.make_copy && !w.compresses());
        let mut p = w.presented.take().unwrap();
        p.output = w.output.values.clone();
        (p.edit, p.export) = p.output.specs(p.width, p.height, p.edit, p.export);
        w.apply_outcome(Outcome::Preview(w.timeline.generation, Box::new(p), None));
        w.activate(Target::Save);
        assert_eq!(w.status, ui::WEBM_EXPORT_ERROR);
        assert!(!w.saving);

        // A rejected conversion restores the accepted format and its suffix.
        w.choose_output(Target::Format, 1);
        let accepted = w.presented.take().unwrap();
        w.apply_outcome(Outcome::Preview(
            w.timeline.generation,
            Box::new(accepted),
            Some("decode failed".into()),
        ));
        assert_eq!(w.output_value(Target::Format), "WebM");
        assert_eq!(w.extension(), "webm");
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn maximum_file_size_keeps_exact_drafts_and_only_saves_a_valid_cap() {
        use super::super::compare::Encoded;
        use captures_media::QualityPreset;
        let (mut w, profile) = fixture();
        let accept = |w: &mut Recording| {
            let mut p = w.presented.take().unwrap();
            p.output = w.output.values.clone();
            (p.edit, p.export) = p.output.specs(p.width, p.height, p.edit, p.export);
            p.revision += 1;
            w.apply_outcome(Outcome::Preview(w.timeline.generation, Box::new(p), None));
        };
        let typed = |w: &mut Recording, text: &str| {
            w.set_focus(Some(Target::MaximumSize), true);
            w.set_output_number(Target::MaximumSize, text);
        };
        let cap = |w: &Recording| w.presented.as_ref().unwrap().export.max_size_bytes;
        w.layout().unwrap();
        assert!(!w.shown(Target::MaximumSize));
        w.choose_output(Target::QualityMode, 2);
        accept(&mut w);
        assert!(w.shown(Target::MaximumSize) && w.shown(Target::MaximumUnit));
        assert_eq!(w.output_value(Target::MaximumSize), "10");
        assert_eq!(w.maximum_estimate(), "≤ 10.0 MB");
        assert_eq!(cap(&w), Some(10_485_760));
        assert_eq!(
            w.presented.as_ref().unwrap().export.quality,
            QualityPreset::Preserve
        );

        // Unit changes convert the exact bytes, not an f64 or 8-digit display.
        typed(&mut w, "123.5");
        for (unit, text) in [(0, "126464"), (2, "0.120605469"), (1, "123.5")] {
            w.choose_output(Target::MaximumUnit, unit);
            assert_eq!(w.output_value(Target::MaximumSize), text);
            assert_eq!(w.output.values.maximum_bytes, 129_499_136);
        }
        // Extra digits floor to whole bytes, as shipping's Math.floor.
        w.choose_output(Target::MaximumUnit, 0);
        typed(&mut w, "100.0009");
        assert_eq!(w.output.values.maximum_bytes, 102_400);

        // 100 KB (102,400 B on Windows) is the inclusive minimum in every unit.
        typed(&mut w, "99.999");
        assert_eq!(w.maximum_estimate(), "—");
        assert_eq!(
            w.output.values.maximum_bytes, 102_400,
            "invalid keeps accepted"
        );
        typed(&mut w, "100");
        assert_eq!(w.maximum_estimate(), "≤ 100 KB");
        w.choose_output(Target::MaximumUnit, 2);
        assert_eq!(w.output_value(Target::MaximumSize), "0.000095368");
        typed(&mut w, "0.00009");
        assert_eq!(w.maximum_estimate(), "—");

        // Steps follow the unit and shipping's toFixed; unreadable text starts
        // from the minimum and below-minimum text clamps up to it.
        w.key(VK_UP);
        assert_eq!(w.output_value(Target::MaximumSize), "0.0002");
        w.key(VK_UP);
        assert_eq!(w.output_value(Target::MaximumSize), "0.0003");
        w.choose_output(Target::MaximumUnit, 1);
        typed(&mut w, "0.15");
        w.key(VK_UP);
        assert_eq!(w.output_value(Target::MaximumSize), "0.3");
        typed(&mut w, "0.1");
        w.key(VK_DOWN);
        assert_eq!(w.output_value(Target::MaximumSize), "0.1");
        w.choose_output(Target::MaximumUnit, 0);
        typed(&mut w, "");
        w.key(VK_UP);
        assert_eq!(w.output_value(Target::MaximumSize), "100");
        typed(&mut w, "not a number");
        w.key(VK_UP);
        assert_eq!(w.output_value(Target::MaximumSize), "101");
        typed(&mut w, "50");
        w.key(VK_UP);
        assert_eq!(w.output_value(Target::MaximumSize), "100");
        accept(&mut w);
        assert_eq!(cap(&w), Some(102_400));

        // An invalid draft survives blur and unit changes, never clamps, and
        // cannot save the previously accepted limit.
        w.saved_fingerprint = Some((w.destination(), w.make_copy));
        assert!(!w.enabled(Target::Save));
        typed(&mut w, "50");
        w.set_focus(Some(Target::Filename), true);
        assert_eq!(w.output_value(Target::MaximumSize), "50");
        w.choose_output(Target::MaximumUnit, 1);
        assert_eq!(w.output_value(Target::MaximumSize), "0.048829");
        accept(&mut w);
        assert!(w.enabled(Target::Save), "Save explains the draft");
        w.activate(Target::Save);
        assert!(!w.saving && w.error && w.status == ui::MAXIMUM_SIZE_ERROR);
        assert_eq!(cap(&w), Some(102_400));
        // No comparison can show a cap the draft no longer states.
        assert!(!w.compare.pending && w.compare.encoded_bytes.is_none());

        // A valid edit supersedes older comparisons; only the accepted cap shows.
        typed(&mut w, "2.5");
        let stale = w.compare.generation;
        assert!(w.timeline.pending && !w.enabled(Target::Save));
        accept(&mut w);
        assert_eq!(cap(&w), Some(2_621_440));
        let p = w.presented.as_ref().unwrap();
        let (revision, position_ms) = (p.revision, p.position_ms);
        let encoded = |bytes| {
            Ok(Encoded {
                revision,
                position_ms,
                before: frame(1920, 1080),
                after: frame(1920, 1080),
                bytes,
            })
        };
        w.apply_outcome(Outcome::Comparison(stale, encoded(102_400)));
        assert!(w.compare.encoded_bytes.is_none());
        w.apply_outcome(Outcome::Comparison(
            w.compare.generation,
            encoded(2_621_440),
        ));
        assert_eq!(w.compare.encoded_bytes, Some(2_621_440));
        assert!(w.enabled(Target::Save));

        // Leaving Maximum clears the cap; returning restores the kept draft.
        w.choose_output(Target::QualityMode, 1);
        accept(&mut w);
        assert!(!w.shown(Target::MaximumSize) && w.shown(Target::Quality));
        assert_eq!(cap(&w), None);
        assert_eq!(
            w.presented.as_ref().unwrap().export.quality,
            ui::DEFAULT_COMPRESS_PRESET
        );
        w.choose_output(Target::QualityMode, 0);
        accept(&mut w);
        assert_eq!(cap(&w), None);
        w.choose_output(Target::QualityMode, 2);
        accept(&mut w);
        assert_eq!(w.output_value(Target::MaximumSize), "2.5");
        // Windows sizes are binary, like Explorer: 2.5 × 1024² bytes.
        assert_eq!(cap(&w), Some(2_621_440));

        // GIF offers Compress and Maximum; a capped GIF keeps its palette.
        w.choose_output(Target::Format, 1);
        w.choose_output(Target::QualityMode, 0);
        w.choose_output(Target::Quality, 0);
        let modes: Vec<_> = w
            .output_choices(Target::QualityMode)
            .into_iter()
            .map(|c| c.label)
            .collect();
        assert_eq!(modes, ["Compress", "Maximum file size"]);
        w.choose_output(Target::QualityMode, 1);
        accept(&mut w);
        let export = &w.presented.as_ref().unwrap().export;
        assert_eq!(
            (export.quality, export.max_size_bytes, export.gif_max_colors),
            (QualityPreset::Preserve, Some(2_621_440), Some(64))
        );
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn saving_disables_only_the_export_row_and_keeps_edits_made_meanwhile() {
        use captures_media::{ExportProgress, ExportStage};
        let (mut w, profile) = fixture();
        let accept = |w: &mut Recording| {
            let mut p = w.presented.take().unwrap();
            p.output = w.output.values.clone();
            (p.edit, p.export) = p.output.specs(p.width, p.height, p.edit, p.export);
            p.edit.trim_start_ms = w.timeline.start;
            p.edit.trim_end_ms = Some(w.timeline.end);
            p.revision += 1;
            w.apply_outcome(Outcome::Preview(w.timeline.generation, Box::new(p), None));
        };
        let row = [
            Target::Filename,
            Target::Change,
            Target::Format,
            Target::Copy,
            Target::Save,
        ];
        let editing = [
            Target::TrimStart,
            Target::TrimEnd,
            Target::Play,
            Target::Crop,
            Target::Resolution,
            Target::QualityMode,
        ];
        w.layout().unwrap();
        assert!(w.make_copy, "the fixture has no original to replace");
        w.activate(Target::Play);
        assert!(w.preview.playing);

        // Save as new file: only its row greys; playback keeps running.
        w.activate(Target::Save);
        assert!(w.saving && w.status == "Preparing…");
        assert!(w.preview.playing, "a new-file save leaves playback running");
        assert!(w.enabled(Target::Cancel));
        for t in row {
            assert!(!w.enabled(t), "{t:?} is part of the export row");
            assert_eq!(w.opacity(slot(t)), 0.5, "{t:?} greys");
        }
        for t in editing.into_iter().chain([Target::Loop, Target::Fit]) {
            assert!(w.enabled(t), "{t:?} stays usable during a new-file save");
        }
        w.activate(Target::Play);
        assert!(!w.preview.playing);

        // An edit during the export previews at once and keeps the progress.
        w.apply_outcome(Outcome::Progress(ExportProgress {
            stage: ExportStage::Encoding,
            completed_per_mille: 400,
            attempt: 1,
            message: None,
        }));
        let progress = w.status.clone();
        w.set_trim(Target::TrimStart, 1200.);
        assert!(w.timeline.pending);
        accept(&mut w);
        assert_eq!(w.presented.as_ref().unwrap().edit.trim_start_ms, 1200);
        assert_eq!(w.status, progress, "previews keep the save's progress line");
        assert_eq!(w.progress, 400);

        // The finished file lacks that edit: it stays, and Save offers it.
        let copy = profile.join("Recording-edited.mp4");
        w.apply_outcome(Outcome::Saved(Ok(worker::Saved {
            path: copy.clone(),
            size: 1_000,
            warning: None,
            replaced: None,
        })));
        assert!(!w.saving && w.saved.as_ref() == Some(&copy));
        assert_eq!(w.timeline.start, 1200);
        assert_eq!(w.presented.as_ref().unwrap().edit.trim_start_ms, 1200);
        assert!(
            w.enabled(Target::Save),
            "the edit made meanwhile is unsaved"
        );

        // Saving again with nothing changed meanwhile marks it saved.
        w.activate(Target::Save);
        assert!(w.saving);
        w.apply_outcome(Outcome::Saved(Ok(worker::Saved {
            path: w.destination(),
            size: 1_000,
            warning: None,
            replaced: None,
        })));
        assert!(!w.enabled(Target::Save));

        // Replace original holds the session and rebases it onto the saved
        // file, which starts over from defaults: editing waits, viewing stays.
        w.presented.as_mut().unwrap().original = Some(profile.join("Recording.mp4"));
        w.make_copy = false;
        w.set_value("Recording");
        w.activate(Target::Play);
        assert!(w.enabled(Target::Save));
        w.activate(Target::Save);
        assert!(w.saving && !w.preview.playing);
        for t in row.into_iter().chain(editing) {
            assert!(!w.enabled(t), "{t:?} waits for the replacement");
        }
        for t in [Target::Cancel, Target::Loop, Target::Fit, Target::Actual] {
            assert!(w.enabled(t), "{t:?} stays usable while replacing");
        }
        // The worker rebases onto the saved file: full length, no edits.
        let mut rebased = w.presented.take().unwrap();
        assert_eq!(rebased.edit.trim_start_ms, 1200);
        rebased.edit = captures_media::EditSpec::default();
        rebased.duration_ms = 4800;
        rebased.position_ms = 0;
        rebased.revision += 1;
        w.apply_outcome(Outcome::Saved(Ok(worker::Saved {
            path: profile.join("Recording.mp4"),
            size: 1_000,
            warning: None,
            replaced: Some(rebased),
        })));
        assert!(!w.saving);
        assert_eq!((w.timeline.start, w.timeline.end), (0, 4800));
        for t in editing {
            assert!(w.enabled(t), "{t:?} returns after the rebase");
        }
        assert!(
            !w.enabled(Target::Save),
            "the rebased file is the saved state"
        );
        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn scrubbing_updates_preview_frame_while_dragging() {
        let solid = |color: [u8; 4]| {
            Arc::new(Frame::new(&RgbaImage::from_fn(16, 16, |_, _| {
                image::Rgba(color)
            })))
        };
        let (mut w, profile) = fixture();
        w.layout().unwrap();
        let track = w.timeline_track();
        let y = track.y + track.h / 2.;

        assert!(w.timeline_pointer(WM_LBUTTONDOWN, track.x + track.w * 0.25, y));
        let first_gen = w.timeline.generation;
        assert_eq!(w.preview.position_ms, 1500);

        // Vertical pointer jitter at the same millisecond must not bump generation.
        assert!(w.timeline_pointer(WM_MOUSEMOVE, track.x + track.w * 0.25, y + 6.));
        assert_eq!(w.timeline.generation, first_gen);

        assert!(w.timeline_pointer(WM_MOUSEMOVE, track.x + track.w * 0.50, y));
        let second_gen = w.timeline.generation;
        assert!(second_gen > first_gen);

        // Later steps redraw only the timeline, not the preview, the footer
        // or the output panel.
        w.dirty = [false; COUNT];
        assert!(w.timeline_pointer(WM_MOUSEMOVE, track.x + track.w * 0.75, y));
        assert_eq!(
            (0..COUNT).filter(|&i| w.dirty[i]).collect::<Vec<_>>(),
            [TIMELINE]
        );
        let latest_gen = w.timeline.generation;
        assert!(latest_gen > second_gen);
        assert_eq!(w.preview.position_ms, 4500);
        w.dirty[PREVIEW] = false;

        // Play and Save refuse until the frame lands, but keep their look for
        // the whole drag instead of dimming at every step.
        for t in [Target::Play, Target::Save] {
            assert!(!w.enabled(t), "{t:?} waits for the decode");
            assert_eq!(w.opacity(slot(t)), 1., "{t:?} keeps its look");
        }
        // A Save with nothing new to save stays dimmed through the drag.
        w.saved_fingerprint = Some((w.destination(), w.make_copy));
        assert_eq!(w.opacity(slot(Target::Save)), 0.5);
        w.saved_fingerprint = None;

        // Intermediate decoded frames paint live onto the preview stage without
        // snapping the playhead backward or clearing `pending`.
        let (mut src, src_profile) = fixture();
        let mut mid = src.presented.take().unwrap();
        let mid_frame = solid([12, 220, 40, 255]);
        mid.position_ms = 1500;
        mid.frame = mid_frame.clone();
        w.apply_outcome(Outcome::Preview(first_gen, Box::new(mid), None));
        assert!(w.dirty[PREVIEW]);
        assert!(Arc::ptr_eq(w.preview.frame.as_ref().unwrap(), &mid_frame));
        assert_eq!(w.preview.position_ms, 4500);
        assert!(w.timeline.pending);

        // Errored intermediate outcomes must not replace the live frame.
        w.dirty[PREVIEW] = false;
        let (mut err_src, err_profile) = fixture();
        let mut failed = err_src.presented.take().unwrap();
        failed.frame = solid([250, 10, 10, 255]);
        w.apply_outcome(Outcome::Preview(
            second_gen,
            Box::new(failed),
            Some("decode failed".into()),
        ));
        assert!(Arc::ptr_eq(w.preview.frame.as_ref().unwrap(), &mid_frame));
        assert!(!w.dirty[PREVIEW]);

        // Releasing and receiving the latest generation settles pending state.
        w.end_timeline_drag();
        let mut final_p = w.presented.take().unwrap();
        let final_frame = solid([30, 80, 240, 255]);
        final_p.position_ms = 4500;
        final_p.frame = final_frame.clone();
        w.apply_outcome(Outcome::Preview(latest_gen, Box::new(final_p), None));
        assert!(!w.timeline.pending);
        assert!(Arc::ptr_eq(w.preview.frame.as_ref().unwrap(), &final_frame));
        assert!(w.enabled(Target::Play));

        drop(w);
        drop(src);
        drop(err_src);
        std::fs::remove_dir_all(profile).unwrap();
        std::fs::remove_dir_all(src_profile).unwrap();
        std::fs::remove_dir_all(err_profile).unwrap();
    }

    #[test]
    fn timeline_zoom_frame_step_and_playback_speed_work_without_dirtying_export() {
        let (mut w, profile) = fixture();
        w.presented.as_mut().unwrap().source_fps = Some(60);
        w.layout().unwrap();
        let none = (false, false, false);

        // Play sits in the bottom-left corner of the visible media.
        let (media, view, play) = (
            w.preview_media(),
            w.preview_view(),
            w.target_rect(Target::Play),
        );
        let inset = w.t.n("s-4");
        assert_eq!(play.x, media.x.max(view.x) + inset);
        assert_eq!(
            play.y + play.h,
            (media.y + media.h).min(view.y + view.h) - inset
        );
        assert_eq!((play.w, play.h), (56., 56.));

        // Default speed is 100%; changing speed is preview-only and never dirties Save.
        w.saved_fingerprint = Some((w.destination(), w.make_copy));
        assert!(!w.enabled(Target::Save));
        assert_eq!(w.output_value(Target::PlaybackSpeed), "100%");
        assert_eq!(
            w.playback_speed_range(Target::PlaybackSpeed),
            Some((100., 5., 200.))
        );
        assert!(!Target::PlaybackSpeed.is_select());
        assert_eq!(
            w.tip_label(tips::Tip::PlaybackSpeed),
            "Preview playback speed ([ / ]) · preview only"
        );

        // [ steps one 5% step down from 100%.
        w.set_focus(None, false);
        assert!(w.editor_key(VK_OEM_4, none, false));
        assert_eq!(w.output_value(Target::PlaybackSpeed), "95%");
        assert!(w.editor_key(VK_OEM_6, none, false));
        assert!((w.preview.playback_rate - 1.0).abs() < 1e-9);

        // Dragging the slider to its left end gives 5%, live, and plays on
        // at the old rate until the release restarts it once.
        let track = w.playback_speed_track();
        let y = track.y + 2.;
        w.preview.playing = true;
        w.preview.playing_rate = 1.0;
        assert!(w.output_pointer(WM_LBUTTONDOWN, track.x + track.w / 2., y));
        assert_eq!(w.output.slider, Some(Target::PlaybackSpeed));
        assert!(w.output_pointer(WM_MOUSEMOVE, track.x - 40., y));
        assert!((w.preview.playback_rate - 0.05).abs() < 1e-9);
        assert_eq!(w.output_value(Target::PlaybackSpeed), "5%");
        assert!(
            (w.preview.playing_rate - 1.0).abs() < 1e-9,
            "no restart mid-drag"
        );
        w.preview.playing = false;
        assert!(w.output_pointer(WM_LBUTTONUP, track.x - 40., y));
        assert_eq!(w.output.slider, None);
        assert_eq!(
            w.tip_label(tips::Tip::PlaybackSpeed),
            format!(
                "Preview playback speed ([ / ]) · preview only · {}",
                ui::PLAYBACK_SPEED_MUTED_NOTE
            )
        );
        assert!(
            !w.enabled(Target::Save),
            "speed change must not dirty export"
        );

        // Focused, arrows step 5% and Page Up/Down step 25%.
        w.set_focus(Some(Target::PlaybackSpeed), true);
        w.key(VK_RIGHT);
        assert_eq!(w.output_value(Target::PlaybackSpeed), "10%");
        w.key(VK_PRIOR);
        assert_eq!(w.output_value(Target::PlaybackSpeed), "35%");
        w.key(VK_LEFT);
        assert_eq!(w.output_value(Target::PlaybackSpeed), "30%");
        w.set_playback_speed_percent(5.);
        assert!((w.preview.playback_rate - 0.05).abs() < 1e-9);
        w.set_focus(None, false);

        // Frame stepping uses source FPS (60 fps -> 16 ms) via buttons and , / . keys.
        w.seek_timeline(1000);
        w.activate(Target::StepForward);
        assert_eq!(w.preview.position_ms, 1016);
        assert!(w.editor_key(VK_OEM_COMMA, none, false));
        assert_eq!(w.preview.position_ms, 1000);
        assert!(w.editor_key(VK_OEM_PERIOD, none, false));
        assert_eq!(w.preview.position_ms, 1016);

        // Zooming in reveals the pan bar, enables zoom-out/reset, and refines scrubbing.
        assert!(!w.timeline.viewport.is_zoomed());
        assert!(!w.enabled(Target::TimelineZoomOut));
        assert!(!w.enabled(Target::TimelineZoomReset));
        assert!(w.enabled(Target::TimelineZoomIn));
        w.activate(Target::TimelineZoomIn);
        w.activate(Target::TimelineZoomIn);
        assert!(w.timeline.viewport.is_zoomed());
        assert!((w.timeline.viewport.zoom() - 4.0).abs() < 0.05);
        assert!(w.timeline_pan_bar().h > 0.);
        assert!(w.enabled(Target::TimelineZoomOut));
        assert!(w.enabled(Target::TimelineZoomReset));

        // Wheel zoom with Ctrl and horizontal pan with Shift+Wheel / HWHEEL over timeline.
        let track = w.timeline_track();
        let before_span = w.timeline.viewport.span_ms;
        assert!(w.timeline_wheel(
            WM_MOUSEWHEEL,
            track.x + track.w * 0.5,
            track.y + track.h * 0.5,
            1.0,
            true,
            false,
        ));
        assert!(w.timeline.viewport.span_ms < before_span);
        let before_start = w.timeline.viewport.start_ms;
        assert!(w.timeline_wheel(
            WM_MOUSEHWHEEL,
            track.x + track.w * 0.5,
            track.y + track.h * 0.5,
            1.0,
            false,
            false,
        ));
        assert!(w.timeline.viewport.start_ms > before_start);

        // Reset restores 1× full duration and hides pan bar.
        w.activate(Target::TimelineZoomReset);
        assert!(!w.timeline.viewport.is_zoomed());
        assert_eq!(w.timeline_pan_bar().h, 0.);

        drop(w);
        std::fs::remove_dir_all(profile).unwrap();
    }
}
