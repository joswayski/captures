//! Ephemeral recording-timeline geometry. Hosts own staged trim values and
//! discard drag state when pointer capture ends; no edit or media is published.

pub const TRIM_DRAG_THRESHOLD_PX: f64 = 3.;
/// Minimum visible window when zoomed into the timeline, in milliseconds.
/// At 60 FPS across a typical desktop timeline this gives ~50+ px per frame.
pub const MIN_VISIBLE_SPAN_MS: f64 = 200.;
/// Zoom factor applied by timeline `+`/`−` buttons and keyboard shortcuts.
pub const TIMELINE_BUTTON_ZOOM_FACTOR: f64 = 2.;
/// Zoom factor applied per mouse wheel notch over the timeline.
pub const TIMELINE_WHEEL_ZOOM_FACTOR: f64 = 1.25;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum TimelineTrimEdge {
    Start = 0,
    End = 1,
}

impl TryFrom<u8> for TimelineTrimEdge {
    type Error = ();

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Start),
            1 => Ok(Self::End),
            _ => Err(()),
        }
    }
}

/// Copyable state captured on pointer down. Coordinates are host logical points;
/// times are source-relative milliseconds and may remain fractional while staged.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct TimelineTrimDrag {
    pub start_time_ms: f64,
    pub start_x: f64,
    pub last_x: f64,
    pub min_time_ms: f64,
    pub max_time_ms: f64,
    pub duration_ms: f64,
    pub dragging: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct TimelineTrimUpdate {
    pub drag: TimelineTrimDrag,
    pub time_ms: f64,
}

impl TimelineTrimDrag {
    pub fn begin(
        edge: TimelineTrimEdge,
        pointer_x: f64,
        trim_start_ms: f64,
        trim_end_ms: f64,
        duration_ms: f64,
    ) -> Option<Self> {
        if ![pointer_x, trim_start_ms, trim_end_ms, duration_ms]
            .into_iter()
            .all(f64::is_finite)
        {
            return None;
        }
        let duration_ms = duration_ms.max(1.);
        if trim_start_ms < 0. || trim_end_ms > duration_ms || trim_end_ms - trim_start_ms < 1. {
            return None;
        }
        let (start_time_ms, min_time_ms, max_time_ms) = match edge {
            TimelineTrimEdge::Start => (trim_start_ms, 0., trim_end_ms - 1.),
            TimelineTrimEdge::End => (trim_end_ms, trim_start_ms + 1., duration_ms),
        };
        Some(Self {
            start_time_ms,
            start_x: pointer_x,
            last_x: pointer_x,
            min_time_ms,
            max_time_ms,
            duration_ms,
            dragging: false,
        })
    }

    /// Apply one pointer sample. Samples farther than one track width outside
    /// either edge are ignored without advancing `last_x`; later valid samples
    /// therefore recover from the original pointer-down origin.
    pub fn update(
        self,
        client_x: f64,
        track_left: f64,
        track_width: f64,
    ) -> Option<TimelineTrimUpdate> {
        self.update_in_span(client_x, track_left, track_width, self.duration_ms)
    }

    /// Apply one pointer sample within a zoomed timeline window whose full
    /// track width represents `span_ms` milliseconds.
    pub fn update_in_span(
        self,
        client_x: f64,
        track_left: f64,
        track_width: f64,
        span_ms: f64,
    ) -> Option<TimelineTrimUpdate> {
        if ![
            self.start_time_ms,
            self.start_x,
            self.last_x,
            self.min_time_ms,
            self.max_time_ms,
            self.duration_ms,
            client_x,
            track_left,
            track_width,
            span_ms,
        ]
        .into_iter()
        .all(f64::is_finite)
            || self.min_time_ms > self.max_time_ms
            || self.duration_ms < 1.
            || span_ms < 1.
        {
            return None;
        }
        let width = track_width.max(1.);
        let span = span_ms.min(self.duration_ms);
        let current = self.time_at_in_span(self.last_x, width, span)?;
        let mut drag = self;
        let distance = (client_x - self.start_x).abs();
        if !distance.is_finite() {
            return None;
        }
        if !drag.dragging {
            if distance < TRIM_DRAG_THRESHOLD_PX {
                return Some(TimelineTrimUpdate {
                    drag,
                    time_ms: current,
                });
            }
            drag.dragging = true;
        }

        let min_x = track_left - width;
        let max_x = track_left + width + width;
        if !min_x.is_finite() || !max_x.is_finite() {
            return None;
        }
        if client_x < min_x || client_x > max_x {
            return Some(TimelineTrimUpdate {
                drag,
                time_ms: current,
            });
        }
        let time_ms = drag.time_at_in_span(client_x, width, span)?;
        drag.last_x = client_x;
        Some(TimelineTrimUpdate { drag, time_ms })
    }

    fn time_at_in_span(self, x: f64, width: f64, span_ms: f64) -> Option<f64> {
        let delta = (x - self.start_x) / width * span_ms;
        let time_ms = self.start_time_ms + delta;
        time_ms
            .is_finite()
            .then(|| time_ms.clamp(self.min_time_ms, self.max_time_ms))
    }
}

/// Visible window on the recording timeline for zooming and panning.
///
/// Times are source-relative milliseconds. At 1× zoom `start_ms == 0` and
/// `span_ms == duration_ms`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct TimelineViewport {
    pub start_ms: f64,
    pub span_ms: f64,
    pub duration_ms: f64,
}

impl TimelineViewport {
    pub fn full(duration_ms: f64) -> Self {
        let duration_ms = if duration_ms.is_finite() {
            duration_ms.max(1.)
        } else {
            1.
        };
        Self {
            start_ms: 0.,
            span_ms: duration_ms,
            duration_ms,
        }
    }

    pub fn min_span_ms(self) -> f64 {
        let duration = if self.duration_ms.is_finite() {
            self.duration_ms.max(1.)
        } else {
            1.
        };
        MIN_VISIBLE_SPAN_MS.min(duration)
    }

    pub fn clamped(self) -> Self {
        let duration_ms = if self.duration_ms.is_finite() {
            self.duration_ms.max(1.)
        } else {
            1.
        };
        let min_span = MIN_VISIBLE_SPAN_MS.min(duration_ms);
        let raw_span = if self.span_ms.is_finite() && self.span_ms > 0. {
            self.span_ms
        } else {
            duration_ms
        };
        let span_ms = raw_span.clamp(min_span, duration_ms);
        if span_ms >= duration_ms - 0.5 {
            return Self {
                start_ms: 0.,
                span_ms: duration_ms,
                duration_ms,
            };
        }
        let max_start = (duration_ms - span_ms).max(0.);
        let start_ms = if self.start_ms.is_finite() {
            self.start_ms.clamp(0., max_start)
        } else {
            0.
        };
        Self {
            start_ms,
            span_ms,
            duration_ms,
        }
    }

    pub fn end_ms(self) -> f64 {
        let vp = self.clamped();
        (vp.start_ms + vp.span_ms).min(vp.duration_ms)
    }

    pub fn zoom(self) -> f64 {
        let vp = self.clamped();
        (vp.duration_ms / vp.span_ms.max(1.)).max(1.)
    }

    pub fn is_zoomed(self) -> bool {
        let vp = self.clamped();
        vp.span_ms + 0.5 < vp.duration_ms
    }

    pub fn can_zoom_in(self) -> bool {
        let vp = self.clamped();
        vp.span_ms > vp.min_span_ms() + 0.5
    }

    pub fn can_zoom_out(self) -> bool {
        self.is_zoomed()
    }

    /// Scale the visible window around a normalized horizontal anchor `0..=1`.
    /// `factor > 1` zooms in; `factor < 1` zooms out.
    pub fn zoom_at(self, factor: f64, anchor_ratio: f64) -> Self {
        let vp = self.clamped();
        if !factor.is_finite() || factor <= 0. {
            return vp;
        }
        let anchor = if anchor_ratio.is_finite() {
            anchor_ratio.clamp(0., 1.)
        } else {
            0.5
        };
        let anchor_time = vp.start_ms + anchor * vp.span_ms;
        let new_span = (vp.span_ms / factor).clamp(vp.min_span_ms(), vp.duration_ms);
        if new_span >= vp.duration_ms - 0.5 {
            return Self::full(vp.duration_ms);
        }
        let new_start = (anchor_time - anchor * new_span).clamp(0., vp.duration_ms - new_span);
        Self {
            start_ms: new_start,
            span_ms: new_span,
            duration_ms: vp.duration_ms,
        }
    }

    /// Scale the visible window keeping `time_ms` fixed on screen when it is
    /// currently visible, or centering on `time_ms` when it is off-screen.
    pub fn zoom_around_time(self, factor: f64, time_ms: f64) -> Self {
        let vp = self.clamped();
        if !factor.is_finite() || factor <= 0. {
            return vp;
        }
        let target = if time_ms.is_finite() {
            time_ms.clamp(0., vp.duration_ms)
        } else {
            vp.start_ms + vp.span_ms * 0.5
        };
        if target >= vp.start_ms && target <= vp.end_ms() {
            let anchor = (target - vp.start_ms) / vp.span_ms.max(1.);
            vp.zoom_at(factor, anchor)
        } else {
            let new_span = (vp.span_ms / factor).clamp(vp.min_span_ms(), vp.duration_ms);
            if new_span >= vp.duration_ms - 0.5 {
                return Self::full(vp.duration_ms);
            }
            let new_start = (target - new_span * 0.5).clamp(0., vp.duration_ms - new_span);
            Self {
                start_ms: new_start,
                span_ms: new_span,
                duration_ms: vp.duration_ms,
            }
        }
    }

    pub fn pan_by_ms(self, delta_ms: f64) -> Self {
        let vp = self.clamped();
        if !delta_ms.is_finite() {
            return vp;
        }
        Self {
            start_ms: vp.start_ms + delta_ms,
            ..vp
        }
        .clamped()
    }

    pub fn pan_to_start(self, start_ms: f64) -> Self {
        let vp = self.clamped();
        if !start_ms.is_finite() {
            return vp;
        }
        Self { start_ms, ..vp }.clamped()
    }

    /// Pan minimally when `time_ms` falls outside the zoomed viewport (e.g.
    /// frame stepping or keyboard seeks).
    pub fn ensure_visible(self, time_ms: f64) -> Self {
        let vp = self.clamped();
        if !vp.is_zoomed() || !time_ms.is_finite() {
            return vp;
        }
        let target = time_ms.clamp(0., vp.duration_ms);
        let end = vp.end_ms();
        if target < vp.start_ms {
            vp.pan_to_start(target - vp.span_ms * 0.1)
        } else if target > end {
            vp.pan_to_start(target - vp.span_ms * 0.9)
        } else {
            vp
        }
    }

    /// Page the zoomed viewport smoothly during playback so the playhead stays
    /// in view without shifting thumbnails on every frame.
    pub fn follow_playhead(self, time_ms: f64) -> Self {
        let vp = self.clamped();
        if !vp.is_zoomed() || !time_ms.is_finite() {
            return vp;
        }
        let target = time_ms.clamp(0., vp.duration_ms);
        if target < vp.start_ms || target > vp.start_ms + vp.span_ms * 0.92 {
            vp.pan_to_start(target - vp.span_ms * 0.15)
        } else {
            vp
        }
    }

    /// Unclamped viewport ratio (`0` = left edge, `1` = right edge). May fall
    /// outside `0..=1` when `time_ms` lies outside the zoomed window.
    pub fn ratio_of(self, time_ms: f64) -> Option<f64> {
        let vp = self.clamped();
        if !time_ms.is_finite() {
            return None;
        }
        let ratio = (time_ms - vp.start_ms) / vp.span_ms.max(1.);
        ratio.is_finite().then_some(ratio)
    }

    pub fn time_at_x(self, client_x: f64, track_left: f64, track_width: f64) -> Option<f64> {
        let vp = self.clamped();
        if ![client_x, track_left, track_width]
            .into_iter()
            .all(f64::is_finite)
        {
            return None;
        }
        let ratio = ((client_x - track_left) / track_width.max(1.)).clamp(0., 1.);
        let time_ms = vp.start_ms + ratio * vp.span_ms;
        time_ms
            .is_finite()
            .then(|| time_ms.clamp(0., vp.duration_ms))
    }

    pub fn format_zoom(self) -> String {
        let vp = self.clamped();
        if !vp.is_zoomed() {
            return "1×".into();
        }
        let z = vp.zoom();
        let rounded = z.round();
        if z >= 10. || (z - rounded).abs() < 0.05 {
            format!("{}×", rounded as u64)
        } else {
            format!("{z:.1}×")
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimelineTick {
    pub time_ms: f64,
    pub ratio: f64,
    pub major: bool,
    pub label: Option<String>,
}

/// Format a major time-ruler tick label cleanly for the active `major_step_ms`.
fn format_ruler_tick(milliseconds: u64, major_step_ms: u64) -> String {
    let total_seconds = milliseconds / 1_000;
    let ms = milliseconds % 1_000;
    let hours = total_seconds / 3_600;
    let minutes = (total_seconds % 3_600) / 60;
    let seconds = total_seconds % 60;
    if major_step_ms < 1_000 {
        let prefix = if hours > 0 {
            format!("{hours}:{minutes:02}:{seconds:02}")
        } else {
            format!("{minutes}:{seconds:02}")
        };
        if major_step_ms >= 100 && major_step_ms.is_multiple_of(100) {
            format!("{prefix}.{}", ms / 100)
        } else if major_step_ms >= 10 && major_step_ms.is_multiple_of(10) {
            format!("{prefix}.{:02}", ms / 10)
        } else {
            format!("{prefix}.{ms:03}")
        }
    } else if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Compute major and minor time-ruler ticks for the visible viewport.
pub fn timeline_ticks(viewport: TimelineViewport, track_width_px: f64) -> Vec<TimelineTick> {
    let vp = viewport.clamped();
    if !track_width_px.is_finite() || track_width_px < 16. {
        return Vec::new();
    }
    const MAJOR_STEPS_MS: &[u64] = &[
        10, 20, 50, 100, 200, 250, 500, 1_000, 2_000, 5_000, 10_000, 15_000, 30_000, 60_000,
        120_000, 300_000, 600_000, 1_800_000, 3_600_000,
    ];
    let min_major_ms = vp.span_ms * (84. / track_width_px);
    let major_step_ms = MAJOR_STEPS_MS
        .iter()
        .copied()
        .find(|&step| (step as f64) >= min_major_ms)
        .unwrap_or(*MAJOR_STEPS_MS.last().unwrap());

    let subdivisions: u64 = match major_step_ms {
        20 | 200 | 250 | 2_000 | 120_000 => 4,
        15_000 | 30_000 | 60_000 | 300_000 | 1_800_000 => 3,
        _ => 5,
    };
    let minor_step_ms = (major_step_ms / subdivisions).max(1);
    let emit_minor =
        minor_step_ms < major_step_ms && (minor_step_ms as f64 / vp.span_ms) * track_width_px >= 8.;
    let step_ms = if emit_minor {
        minor_step_ms
    } else {
        major_step_ms
    };

    let start_index = (vp.start_ms / step_ms as f64).ceil().max(0.) as u64;
    let end_ms = vp.end_ms();
    let end_index = (end_ms / step_ms as f64).floor().max(0.) as u64;
    let count = end_index
        .saturating_sub(start_index)
        .saturating_add(1)
        .min(512);
    let mut ticks = Vec::with_capacity(count as usize);
    for offset in 0..count {
        let t = (start_index + offset).saturating_mul(step_ms);
        let time_ms = t as f64;
        if time_ms > vp.duration_ms + 0.001 {
            break;
        }
        let ratio = ((time_ms - vp.start_ms) / vp.span_ms.max(1.)).clamp(0., 1.);
        let major = t.is_multiple_of(major_step_ms);
        ticks.push(TimelineTick {
            time_ms,
            ratio,
            major,
            label: major.then(|| format_ruler_tick(t, major_step_ms)),
        });
    }
    ticks
}

/// Duration of one frame step in milliseconds for a recording's source frame rate.
/// Defaults to 33 ms (30 FPS) when the source frame rate is unavailable.
pub fn frame_step_ms(source_fps: Option<u16>) -> u64 {
    let fps = u64::from(source_fps.unwrap_or(30).max(1));
    (1_000 / fps).max(1)
}

/// Step the playhead by `delta_frames` source frames, clamped to `[min_ms, max_ms]`.
pub fn step_playhead_ms(
    position_ms: u64,
    delta_frames: i64,
    source_fps: Option<u16>,
    min_ms: u64,
    max_ms: u64,
) -> u64 {
    let low = min_ms.min(max_ms);
    let high = min_ms.max(max_ms);
    let step = frame_step_ms(source_fps);
    let magnitude = delta_frames.unsigned_abs().saturating_mul(step);
    let next = if delta_frames < 0 {
        position_ms.saturating_sub(magnitude)
    } else {
        position_ms.saturating_add(magnitude)
    };
    next.clamp(low, high)
}

/// Millisecond-precision timestamp for the playhead readout and frame stepping:
/// `m:ss.mmm` below an hour and `h:mm:ss.mmm` from one hour.
pub fn format_precise_time(milliseconds: u64) -> String {
    let total_seconds = milliseconds / 1_000;
    let ms = milliseconds % 1_000;
    let hours = total_seconds / 3_600;
    let minutes = (total_seconds % 3_600) / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{ms:03}")
    } else {
        format!("{minutes}:{seconds:02}.{ms:03}")
    }
}

pub fn timeline_ratio(time_ms: f64, duration_ms: f64) -> Option<f64> {
    if !time_ms.is_finite() || !duration_ms.is_finite() {
        return None;
    }
    Some((time_ms / duration_ms.max(1.)).clamp(0., 1.))
}

pub fn timeline_time_at_client_x(
    client_x: f64,
    track_left: f64,
    track_width: f64,
    duration_ms: f64,
) -> Option<f64> {
    if ![client_x, track_left, track_width, duration_ms]
        .into_iter()
        .all(f64::is_finite)
    {
        return None;
    }
    let duration_ms = duration_ms.max(1.);
    let time_ms = (client_x - track_left) / track_width.max(1.) * duration_ms;
    time_ms.is_finite().then(|| time_ms.clamp(0., duration_ms))
}

/// Elapsed or saved recording length, matching the shipping UI's
/// `formatRecordingTime`: `m:ss` below an hour and `h:mm:ss` from one hour.
pub fn format_recording_time(milliseconds: u64) -> String {
    let total_seconds = milliseconds / 1_000;
    let hours = total_seconds / 3_600;
    let minutes = total_seconds % 3_600 / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_time_matches_shipping_minutes_and_hours_format() {
        for (milliseconds, expected) in [
            (0, "0:00"),
            (999, "0:00"),
            (94_000, "1:34"),
            (3_599_999, "59:59"),
            (3_600_000, "1:00:00"),
            (3_725_000, "1:02:05"),
            (36_059_000, "10:00:59"),
        ] {
            assert_eq!(format_recording_time(milliseconds), expected);
        }
    }

    fn oracle_start() -> TimelineTrimDrag {
        TimelineTrimDrag::begin(
            TimelineTrimEdge::Start,
            228.571_428_571_428_58,
            2_000.,
            6_750.,
            8_750.,
        )
        .unwrap()
    }

    #[test]
    fn ratios_and_track_positions_match_shipping_bounds() {
        assert_eq!(timeline_ratio(0., 8_750.), Some(0.));
        assert_eq!(timeline_ratio(4_375., 8_750.), Some(0.5));
        assert_eq!(timeline_ratio(9_000., 8_750.), Some(1.));
        assert_eq!(
            timeline_time_at_client_x(500., 0., 1_000., 8_750.),
            Some(4_375.)
        );
        assert_eq!(
            timeline_time_at_client_x(-20., 0., 1_000., 8_750.),
            Some(0.)
        );
        assert_eq!(
            timeline_time_at_client_x(2_000., 0., 1_000., 8_750.),
            Some(8_750.)
        );
        assert_eq!(timeline_ratio(f64::NAN, 1.), None);
        assert_eq!(timeline_time_at_client_x(0., 0., f64::INFINITY, 1.), None);
    }

    #[test]
    fn begin_sets_shipping_one_millisecond_bounds_for_each_edge() {
        let start =
            TimelineTrimDrag::begin(TimelineTrimEdge::Start, 40., 1_200., 2_000., 3_000.).unwrap();
        assert_eq!(
            (start.start_time_ms, start.min_time_ms, start.max_time_ms),
            (1_200., 0., 1_999.)
        );
        let end =
            TimelineTrimDrag::begin(TimelineTrimEdge::End, 80., 1_200., 2_000., 3_000.).unwrap();
        assert_eq!(
            (end.start_time_ms, end.min_time_ms, end.max_time_ms),
            (2_000., 1_201., 3_000.)
        );
        assert!(TimelineTrimDrag::begin(TimelineTrimEdge::Start, 0., 5., 5.5, 10.).is_none());
        assert!(TimelineTrimDrag::begin(TimelineTrimEdge::End, 0., 0., 11., 10.).is_none());
    }

    #[test]
    fn threshold_is_inclusive_and_retains_the_pointer_down_origin() {
        let start =
            TimelineTrimDrag::begin(TimelineTrimEdge::Start, 73., 2_000., 6_750., 8_750.).unwrap();
        let pending = start.update(75.999, 10., 1_000.).unwrap();
        assert!(!pending.drag.dragging);
        assert_eq!(pending.time_ms, 2_000.);
        assert_eq!(pending.drag.last_x, 73.);
        let moved = pending.drag.update(76., 10., 1_000.).unwrap();
        assert!(moved.drag.dragging);
        assert!((moved.time_ms - 2_026.25).abs() < 1e-10);
        assert_eq!(
            (moved.drag.start_x, moved.drag.start_time_ms),
            (73., 2_000.)
        );
    }

    #[test]
    fn asymmetric_oracle_accepts_fast_motion_rejects_glitches_and_recovers() {
        let start = oracle_start();
        let small = start.update(start.start_x + 50., 0., 1_000.).unwrap();
        assert!((small.time_ms - 2_437.5).abs() < 1e-10);
        let fast = start.update(start.start_x + 500., 0., 1_000.).unwrap();
        assert!((fast.time_ms - 6_375.).abs() < 1e-10);

        let glitch = start.update(9_000., 0., 1_000.).unwrap();
        assert!(glitch.drag.dragging);
        assert_eq!(glitch.time_ms, 2_000.);
        assert_eq!(glitch.drag.last_x, start.last_x);
        let repeated = glitch.drag.update(9_050., 0., 1_000.).unwrap();
        assert_eq!(repeated.time_ms, 2_000.);
        assert_eq!(repeated.drag.last_x, start.last_x);
        let recovered = repeated
            .drag
            .update(start.start_x + 50., 0., 1_000.)
            .unwrap();
        assert!((recovered.time_ms - 2_437.5).abs() < 1e-10);
        assert_eq!(
            (recovered.drag.start_x, recovered.drag.start_time_ms),
            (start.start_x, 2_000.)
        );
    }

    #[test]
    fn slack_boundaries_are_inclusive_and_times_clamp_to_handle_bounds() {
        let start = oracle_start();
        let left = start.update(-1_000., 0., 1_000.).unwrap();
        assert_eq!(left.time_ms, 0.);
        assert_eq!(left.drag.last_x, -1_000.);
        let right = start.update(2_000., 0., 1_000.).unwrap();
        assert_eq!(right.time_ms, 6_749.);
        assert_eq!(right.drag.last_x, 2_000.);
        let outside = start.update(2_000.001, 0., 1_000.).unwrap();
        assert_eq!(outside.time_ms, 2_000.);
        assert_eq!(outside.drag.last_x, start.last_x);
    }

    #[test]
    fn nonfinite_and_overflowing_samples_are_transactional() {
        let start = oracle_start();
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(start.update(invalid, 0., 1_000.).is_none());
        }
        assert!(start.update(0., f64::NAN, 1_000.).is_none());
        assert!(start.update(0., 0., f64::INFINITY).is_none());
        let extreme = TimelineTrimDrag {
            start_x: -f64::MAX,
            ..start
        };
        assert!(extreme.update(f64::MAX, 0., 1.).is_none());
    }

    #[test]
    fn trim_drag_update_in_span_scales_by_zoomed_window() {
        let start = TimelineTrimDrag::begin(TimelineTrimEdge::Start, 200., 2_000., 6_750., 10_000.)
            .unwrap();
        // Moving 100 px across a 1000 px track when zoomed to a 500 ms window moves 50 ms.
        let zoomed = start.update_in_span(300., 0., 1_000., 500.).unwrap();
        assert!(zoomed.drag.dragging);
        assert!((zoomed.time_ms - 2_050.).abs() < 1e-10);
        // Invalid span is rejected.
        assert!(start.update_in_span(300., 0., 1_000., 0.).is_none());
        assert!(start.update_in_span(300., 0., 1_000., f64::NAN).is_none());
    }

    #[test]
    fn viewport_zoom_keeps_anchor_fixed_clamps_to_min_span_and_pans() {
        let full = TimelineViewport::full(10_000.);
        assert!(!full.is_zoomed());
        assert!(full.can_zoom_in());
        assert!(!full.can_zoom_out());
        assert_eq!(full.format_zoom(), "1×");

        // Zoom 2× anchored at ratio 0.3 (3000 ms stays at ratio 0.3).
        let z2 = full.zoom_at(2., 0.3);
        assert!(z2.is_zoomed());
        assert_eq!(z2.span_ms, 5_000.);
        assert!((z2.start_ms - 1_500.).abs() < 1e-9);
        assert!((z2.ratio_of(3_000.).unwrap() - 0.3).abs() < 1e-9);
        assert_eq!(z2.format_zoom(), "2×");

        // Zoom in all the way to MIN_VISIBLE_SPAN_MS (200 ms -> 50×).
        let zmax = z2.zoom_at(1_000., 0.5);
        assert_eq!(zmax.span_ms, MIN_VISIBLE_SPAN_MS);
        assert!(!zmax.can_zoom_in());
        assert!(zmax.can_zoom_out());
        assert_eq!(zmax.format_zoom(), "50×");

        // Zooming around an off-screen time centers on that time.
        let recentered = zmax.zoom_around_time(1., 8_000.);
        assert!((recentered.start_ms - 7_900.).abs() < 1e-9);
        assert!((recentered.ratio_of(8_000.).unwrap() - 0.5).abs() < 1e-9);

        // Zooming out snaps back to exact 1× full range.
        let back = z2.zoom_at(0.4, 0.5);
        assert_eq!(back, full);

        // Short clips (< 200 ms) cannot zoom past full duration.
        let short = TimelineViewport::full(120.);
        assert!(!short.can_zoom_in());
        assert_eq!(short.zoom_at(2., 0.5), short);

        // Pan and ensure_visible / follow_playhead stay within bounds.
        let panned = z2.pan_by_ms(10_000.);
        assert_eq!(panned.start_ms, 5_000.);
        assert_eq!(panned.end_ms(), 10_000.);
        let revealed = panned.ensure_visible(1_000.);
        assert!(revealed.start_ms <= 1_000. && revealed.end_ms() >= 1_000.);
        let followed_clamped = z2.follow_playhead(6_300.);
        assert_eq!(followed_clamped.start_ms, 5_000.);
        let z4 = TimelineViewport {
            start_ms: 0.,
            span_ms: 2_500.,
            duration_ms: 10_000.,
        };
        let followed = z4.follow_playhead(2_400.);
        assert!((followed.ratio_of(2_400.).unwrap() - 0.15).abs() < 1e-9);
    }

    #[test]
    fn ruler_ticks_adapt_granularity_to_zoom_and_width() {
        let wide = timeline_ticks(TimelineViewport::full(10_000.), 800.);
        let majors: Vec<_> = wide.iter().filter(|t| t.major).collect();
        assert!(majors.len() >= 4 && majors.len() <= 12, "{majors:?}");
        assert_eq!(majors[0].label.as_deref(), Some("0:00"));
        assert!(wide.iter().any(|t| !t.major));

        let zoomed = TimelineViewport {
            start_ms: 1_000.,
            span_ms: 400.,
            duration_ms: 10_000.,
        };
        let fine = timeline_ticks(zoomed, 800.);
        let fine_labels: Vec<_> = fine.iter().filter_map(|t| t.label.as_deref()).collect();
        assert!(fine_labels.contains(&"0:01.00") || fine_labels.contains(&"0:01.0"));
        assert!(fine_labels.iter().any(|l| l.contains('.')));
    }

    #[test]
    fn frame_stepping_and_precise_time_use_source_fps() {
        assert_eq!(frame_step_ms(None), 33);
        assert_eq!(frame_step_ms(Some(30)), 33);
        assert_eq!(frame_step_ms(Some(60)), 16);
        assert_eq!(frame_step_ms(Some(24)), 41);
        assert_eq!(step_playhead_ms(1_000, 1, Some(60), 0, 5_000), 1_016);
        assert_eq!(step_playhead_ms(1_000, -1, Some(30), 0, 5_000), 967);
        assert_eq!(step_playhead_ms(10, -5, Some(30), 0, 5_000), 0);
        assert_eq!(step_playhead_ms(4_995, 5, Some(30), 0, 5_000), 5_000);
        assert_eq!(format_precise_time(0), "0:00.000");
        assert_eq!(format_precise_time(1_642), "0:01.642");
        assert_eq!(format_precise_time(3_661_005), "1:01:01.005");
    }
}
