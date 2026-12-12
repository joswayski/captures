//! Shared recording-editor copy and presentation that both native hosts render.
//!
//! Ports the shipping Tauri editor's labels and formatting (`App.tsx`
//! `RecordingEditor`, `lib/recordingEditor.ts` and `lib/format.ts`). Everything
//! here is pure: no media, files, host windows or clocks.

use captures_media::{ExportStage, QualityPreset};
use captures_settings::VideoFormat;
use serde::{Deserialize, Serialize};

pub const TITLE_RECORDING: &str = "Edit recording";
pub const TITLE_GIF: &str = "Edit GIF";
pub const GIF_AUDIO_NOTE: &str = "GIFs do not include recorded audio.";
pub const FILENAME_ERROR: &str = "Enter a filename without folders or reserved characters.";
/// Save with a Maximum file size draft below 100 KB or not a decimal number.
pub const MAXIMUM_SIZE_ERROR: &str = "Enter a maximum file size of at least 100 KB.";
/// Host-native 100 KB minimum for the recording Maximum file size field.
pub const MINIMUM_MAX_SIZE_BYTES: u64 = crate::file_size::MINIMUM_RECORDING_MAX_SIZE_BYTES;
pub const ESTIMATE_HELP: &str = "Estimated saved file size for the current edits and settings";
pub const DELTA_HELP: &str = "Change versus the original recording file";
pub const GIF_FRAME_RATES: [u16; 7] = [8, 10, 12, 15, 20, 24, 30];
pub const GIF_MAXIMUM_WIDTHS: [u32; 5] = [320, 480, 640, 800, 1200];
/// Preview playback speeds, from 0.05× frame-inspection slow motion to 2×.
/// Preview-only; exported recordings keep their original timing.
pub const PLAYBACK_SPEEDS: [f64; 12] = [
    0.05, 0.1, 0.15, 0.2, 0.25, 0.35, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0,
];
pub const DEFAULT_PLAYBACK_SPEED_INDEX: usize = 8;
pub const PLAYBACK_SPEED_MUTED_NOTE: &str = "Muted below 0.5×";
/// Shipping `.timeline-track` height and handle/label geometry, in points.
pub const TIMELINE_TRACK_HEIGHT: f32 = 76.;
/// Time ruler strip directly above the timeline track, in points.
pub const TIMELINE_RULER_HEIGHT: f32 = 18.;
/// Zoomed timeline overview pan scrollbar directly below the track, in points.
pub const TIMELINE_PAN_BAR_HEIGHT: f32 = 14.;
/// Debounce before decoding a zoomed filmstrip sprite after zoom/pan settles.
pub const TIMELINE_ZOOM_STRIP_DEBOUNCE_MS: u64 = 150;
/// Largest recording preview zoom, as a multiple of source pixels (the
/// screenshot editor's 800%).
pub const PREVIEW_ZOOM_MAX: f64 = 8.;

/// The recording preview zoom after a Ctrl/Cmd+wheel or pinch `factor`, as a
/// multiple of source pixels; `None` is Fit, which shows the frame at `fit`.
/// Zooming out returns to Fit, zooming in stops at 800% (or Fit when that is
/// larger), and a step that crosses 100% stops there. Invalid input keeps `zoom`.
pub fn preview_zoom(zoom: Option<f64>, fit: f64, factor: f64) -> Option<f64> {
    if !(fit.is_finite() && fit > 0. && factor.is_finite() && factor > 0.) {
        return zoom;
    }
    let current = zoom.unwrap_or(fit);
    let next = (current * factor).min(PREVIEW_ZOOM_MAX.max(fit));
    let next = if (current - 1.) * (next - 1.) < 0. {
        1.
    } else {
        (next * 1000.).round() / 1000.
    };
    (next > fit * 1.001).then_some(next)
}

/// Shipping `recordingInitialOutputFormat`: GIF sources stay GIF; an explicit
/// GIF/WebM preference applies to videos, while MP4 preserves the source format.
pub fn initial_output_format(source_mime: &str, preferred: VideoFormat) -> VideoFormat {
    let essence = source_mime.split(';').next().unwrap_or_default().trim();
    if essence.eq_ignore_ascii_case("image/gif") {
        VideoFormat::Gif
    } else if preferred != VideoFormat::Mp4 {
        preferred
    } else if essence.eq_ignore_ascii_case("video/webm")
        || essence.eq_ignore_ascii_case("audio/webm")
    {
        VideoFormat::WebM
    } else {
        VideoFormat::Mp4
    }
}

/// Header title: shipping shows "Edit GIF" for GIF sources.
pub fn title(mime_type: &str) -> &'static str {
    let essence = mime_type.split(';').next().unwrap_or_default().trim();
    if essence.eq_ignore_ascii_case("image/gif") {
        TITLE_GIF
    } else {
        TITLE_RECORDING
    }
}

/// Shipping's `.recording-editor-warning` for a source that dropped frames
/// (`toLocaleString` grouping, en-US).
pub fn dropped_frames_warning(dropped_frames: u64) -> Option<String> {
    if dropped_frames == 0 {
        return None;
    }
    let digits = dropped_frames.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    Some(format!(
        "This source dropped {grouped} frame{} during capture. The original timing is preserved.",
        if dropped_frames == 1 { "" } else { "s" }
    ))
}

/// `formatEditorTime`: millisecond precision under a minute, else `m:ss`.
pub fn format_editor_time(milliseconds: u64, duration_ms: u64) -> String {
    let minutes = milliseconds / 60_000;
    let seconds = (milliseconds % 60_000) / 1_000;
    if duration_ms < 60_000 {
        format!("{minutes}:{seconds:02}.{:03}", milliseconds % 1_000)
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TrimSummary {
    /// `0:00.000 – 0:03.000`
    pub range: String,
}

/// The timeline card's `.timeline-summary` row.
pub fn trim_summary(start_ms: u64, end_ms: u64, duration_ms: u64) -> TrimSummary {
    let duration = duration_ms.max(1);
    TrimSummary {
        range: format!(
            "{} – {}",
            format_editor_time(start_ms, duration),
            format_editor_time(end_ms, duration)
        ),
    }
}

/// Host-native file size (`1,024` on Windows, `1,000` on macOS/Linux), one
/// decimal below 100.
pub fn format_file_size(bytes: u64) -> String {
    crate::file_size::format_file_size(bytes)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SizeDelta {
    pub percent: i64,
    /// `−38%` / `+12%` (U+2212 minus, like shipping).
    pub label: String,
}

impl SizeDelta {
    pub fn smaller(&self) -> bool {
        self.percent < 0
    }
}

/// `formatFileSizeDelta`: JavaScript `Math.round` (half ties toward +∞), hidden
/// for unknown/zero baselines and rounded-zero changes.
pub fn file_size_delta(estimated_bytes: Option<u64>, original_bytes: u64) -> Option<SizeDelta> {
    let estimated = estimated_bytes?;
    if original_bytes == 0 {
        return None;
    }
    let change = (estimated as f64 / original_bytes as f64 - 1.) * 100.;
    let rounded = change.round();
    let percent = if change < 0. && (change - rounded).abs() == 0.5 {
        rounded + 1.
    } else {
        rounded
    } as i64;
    (percent != 0).then(|| SizeDelta {
        percent,
        label: if percent < 0 {
            format!("−{}%", percent.unsigned_abs())
        } else {
            format!("+{percent}%")
        },
    })
}

/// Shipping debounces its background size estimate this long after the
/// latest edit (`App.tsx` `estimate_recording_export` timer).
pub const ESTIMATE_DEBOUNCE_MS: u64 = 600;

/// Native hosts decode an edited preview frame once edits settle this long.
/// Shipping renders edits on a live `<video>` element, so it has no
/// equivalent; the delay only coalesces key repeats and typed values.
pub const LIVE_APPLY_DELAY_MS: u64 = 250;

/// The error shipping surfaces when saving WebM: its bundled FFmpeg has no
/// libvpx, and `MediaToolError::Process` is shown verbatim by
/// `recordingErrorMessage`.
pub const WEBM_EXPORT_ERROR: &str =
    "media processing failed: WebM export is not available in the bundled media tools";

/// Host state behind the Save quality card's `Est. size` value.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct EstimateInput {
    /// A background estimate is in flight (shipping's `estimatePending`).
    #[serde(default)]
    pub estimating: bool,
    /// WebM output has no estimate.
    #[serde(default)]
    pub webm: bool,
    /// Maximum file size mode is selected.
    #[serde(default)]
    pub maximum: bool,
    /// The typed Maximum limit when it is valid (at least 100 KB).
    #[serde(default)]
    pub maximum_bytes: Option<u64>,
    /// The latest estimate, retained while a newer one is pending.
    #[serde(default)]
    pub estimate_bytes: Option<u64>,
    #[serde(default)]
    pub estimate_exact: bool,
    #[serde(default)]
    pub original_bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EstimatePresentation {
    pub label: String,
    pub delta: Option<SizeDelta>,
    /// Shipping's `data-pending` muted style while an estimate is in flight.
    pub muted: bool,
}

/// Shipping's `estimatedSizeLabel`/`estimatedDelta`: Maximum shows its cap,
/// WebM and failures show "—", and a pending estimate keeps the previous
/// value (muted, without a delta) until the new one arrives.
pub fn estimate(input: &EstimateInput) -> EstimatePresentation {
    let shown = |label: String, delta, muted| EstimatePresentation {
        label,
        delta,
        muted,
    };
    if input.maximum {
        return shown(
            input
                .maximum_bytes
                .map_or_else(|| "—".into(), |cap| format!("≤ {}", format_file_size(cap))),
            None,
            false,
        );
    }
    if input.webm {
        return shown("—".into(), None, false);
    }
    let label = match input.estimate_bytes {
        None if input.estimating => "Estimating…".into(),
        None => "—".into(),
        Some(bytes) => format!(
            "{}{}",
            if input.estimate_exact { "" } else { "≈ " },
            format_file_size(bytes)
        ),
    };
    let delta = if input.estimating {
        None
    } else {
        file_size_delta(input.estimate_bytes, input.original_bytes)
    };
    shown(label, delta, input.estimating)
}

/// `recordingEditedFileStem`: the non-destructive `-edited` save name.
pub fn edited_file_stem(stem: &str) -> String {
    let trimmed = stem.trim();
    if trimmed.is_empty() {
        return "Captures_recording-edited".into();
    }
    if trimmed.ends_with("-edited") || trimmed.ends_with("-copy") {
        return trimmed.into();
    }
    format!("{trimmed}-edited")
}

/// `capturesTimestampStem`: `Captures_YYYY-MM-DD_HH-MM-SS_mmm` in local time,
/// or the current time when `created_at` is not RFC 3339.
pub fn timestamp_stem(created_at: &str) -> String {
    let value = chrono::DateTime::parse_from_rfc3339(created_at)
        .map(|value| value.with_timezone(&chrono::Local))
        .unwrap_or_else(|_| chrono::Local::now());
    value.format("Captures_%Y-%m-%d_%H-%M-%S_%3f").to_string()
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SaveDefaults {
    pub directory: String,
    pub stem: String,
}

fn file_stem(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    // `/\.[^.]+$/`: strip an extension only when one follows the dot.
    let stem = match name.rfind('.') {
        Some(dot) if dot + 1 < name.len() => &name[..dot],
        _ => name,
    };
    if stem.is_empty() {
        "Captures_recording".into()
    } else {
        stem.into()
    }
}

fn parent_directory(path: &str) -> String {
    match path.rfind(['/', '\\']) {
        None => ".".into(),
        Some(0) => path[..1].into(),
        Some(separator) => path[..separator].into(),
    }
}

/// Private Capture History recovery media (`media.<ext>`).
fn recovery_media(path: &str) -> bool {
    path.rsplit(['/', '\\'])
        .next()
        .is_some_and(|name| name.to_ascii_lowercase().starts_with("media."))
}

/// `recordingUserFacingDefaults`: the footer's initial folder and filename.
/// Prefer the permanent Captures save; never surface private recovery media.
pub fn save_defaults(
    saved_path: Option<&str>,
    path: &str,
    created_at: &str,
    output_directory: &str,
) -> SaveDefaults {
    if let Some(saved) = saved_path.map(str::trim).filter(|saved| !saved.is_empty()) {
        return SaveDefaults {
            directory: parent_directory(saved),
            stem: file_stem(saved),
        };
    }
    if !path.is_empty() && !recovery_media(path) {
        return SaveDefaults {
            directory: parent_directory(path),
            stem: file_stem(path),
        };
    }
    SaveDefaults {
        directory: if output_directory.trim().is_empty() {
            parent_directory(path)
        } else {
            output_directory.trim().into()
        },
        stem: timestamp_stem(created_at),
    }
}

/// `exportStageLabel`, used when progress carries no message of its own.
pub fn export_stage_label(stage: ExportStage) -> &'static str {
    match stage {
        ExportStage::Preparing => "Preparing…",
        ExportStage::Encoding => "Saving…",
        ExportStage::Verifying => "Checking file size…",
        ExportStage::Cancelled => "Save cancelled.",
        ExportStage::Failed => "Save failed.",
        ExportStage::Complete => "Saved.",
    }
}

/// Shipping's success toast after a save.
pub fn saved_message(gif: bool, size_bytes: u64) -> String {
    format!(
        "{} saved — {}.",
        if gif { "GIF" } else { "Video" },
        format_file_size(size_bytes)
    )
}

/// `recordingFilenameError`: a bare, portable filename stem.
pub fn filename_error(stem: &str) -> Option<&'static str> {
    let trimmed = stem.trim();
    let lower = trimmed.to_ascii_lowercase();
    let base = lower.split('.').next().unwrap_or_default();
    let reserved = matches!(base, "con" | "prn" | "aux" | "nul")
        || ((base.starts_with("com") || base.starts_with("lpt"))
            && base.len() == 4
            && matches!(base.as_bytes()[3], b'1'..=b'9'));
    let invalid = trimmed.is_empty()
        || trimmed != stem
        || trimmed == "."
        || trimmed == ".."
        || trimmed
            .chars()
            .any(|c| (c as u32) < 32 || "<>:\"/\\|?*".contains(c))
        || trimmed.ends_with('.')
        || trimmed.ends_with(' ')
        || reserved;
    invalid.then_some(FILENAME_ERROR)
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityMode {
    Preserve,
    Compress,
    Maximum,
}

impl QualityMode {
    pub fn of(quality: QualityPreset, maximum: bool) -> Self {
        if maximum {
            Self::Maximum
        } else if quality == QualityPreset::Preserve {
            Self::Preserve
        } else {
            Self::Compress
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Preserve => "Preserve quality",
            Self::Compress => "Compress",
            Self::Maximum => "Maximum file size",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Preserve => {
                "Original quality with no extra compression unless an edit requires it."
            }
            Self::Compress => "Choose a smaller file with Tiny through Highest quality presets.",
            Self::Maximum => "Set a hard size limit for the saved file.",
        }
    }

    /// Shipping offers Preserve quality only for MP4.
    pub fn available(gif: bool) -> &'static [Self] {
        if gif {
            &[Self::Compress, Self::Maximum]
        } else {
            &[Self::Preserve, Self::Compress, Self::Maximum]
        }
    }
}

/// Compress presets in shipping menu order (smallest first).
pub const COMPRESS_PRESETS: [QualityPreset; 5] = [
    QualityPreset::Tiny,
    QualityPreset::Small,
    QualityPreset::Standard,
    QualityPreset::High,
    QualityPreset::Highest,
];

/// The preset Compress starts from, as in shipping.
pub const DEFAULT_COMPRESS_PRESET: QualityPreset = QualityPreset::Highest;

pub fn quality_label(quality: QualityPreset) -> &'static str {
    match quality {
        QualityPreset::Preserve => "Preserve quality",
        QualityPreset::Highest => "Highest",
        QualityPreset::High => "High",
        QualityPreset::Standard => "Balanced",
        QualityPreset::Small => "Smaller",
        QualityPreset::Tiny => "Tiny",
    }
}

pub fn quality_description(quality: QualityPreset) -> &'static str {
    match quality {
        QualityPreset::Preserve => QualityMode::Preserve.description(),
        QualityPreset::Highest => "Light compression. Near-original quality, a modest size cut.",
        QualityPreset::High => "Much smaller file with little visible quality loss.",
        QualityPreset::Standard => "Good quality with a meaningfully smaller file.",
        QualityPreset::Small => "Very small file with more visible compression.",
        QualityPreset::Tiny => "Smallest file with the most visible compression.",
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionChoice {
    Original,
    P1080,
    P720,
    Custom,
}

impl ResolutionChoice {
    pub const ALL: [Self; 4] = [Self::Original, Self::P1080, Self::P720, Self::Custom];

    /// `Original — 1920 × 1080` carries the current crop/output base.
    pub fn label(self, base_width: u32, base_height: u32) -> String {
        match self {
            Self::Original => format!("Original — {base_width} × {base_height}"),
            Self::P1080 => "1080p maximum".into(),
            Self::P720 => "720p maximum".into(),
            Self::Custom => "Custom".into(),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Original => "Keep the recording’s pixel dimensions.",
            Self::P1080 => "Scale down so the video is at most 1080 pixels tall.",
            Self::P720 => "Scale down so the video is at most 720 pixels tall.",
            Self::Custom => "Choose exact pixel dimensions.",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
    pub description: String,
}

fn quality_value(quality: QualityPreset) -> &'static str {
    match quality {
        QualityPreset::Preserve => "preserve",
        QualityPreset::Highest => "highest",
        QualityPreset::High => "high",
        QualityPreset::Standard => "standard",
        QualityPreset::Small => "small",
        QualityPreset::Tiny => "tiny",
    }
}

/// Compact numeric label for a preview playback rate (`0.05×`, `0.25×`, `1×`, `1.5×`).
pub fn format_playback_speed(rate: f64) -> String {
    let clamped = if rate.is_finite() {
        rate.clamp(
            captures_media::MIN_PLAYBACK_RATE,
            captures_media::MAX_PLAYBACK_RATE,
        )
    } else {
        1.0
    };
    let formatted = format!("{clamped:.2}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}×")
}

/// Nearest preset index in [`PLAYBACK_SPEEDS`] for `rate`.
pub fn playback_speed_index(rate: f64) -> usize {
    if !rate.is_finite() {
        return DEFAULT_PLAYBACK_SPEED_INDEX;
    }
    PLAYBACK_SPEEDS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - rate).abs().total_cmp(&(*b - rate).abs()))
        .map_or(DEFAULT_PLAYBACK_SPEED_INDEX, |(index, _)| index)
}

/// Step to a slower (`delta < 0`) or faster (`delta > 0`) preset playback speed.
pub fn step_playback_speed(current_rate: f64, delta: i32) -> f64 {
    let index = playback_speed_index(current_rate) as isize;
    let next = (index + delta as isize).clamp(0, (PLAYBACK_SPEEDS.len() - 1) as isize) as usize;
    PLAYBACK_SPEEDS[next]
}

/// Dropdown choices for the preview playback-speed picker.
pub fn playback_speed_choices() -> Vec<Choice> {
    PLAYBACK_SPEEDS
        .iter()
        .map(|&rate| {
            let formatted = format!("{rate:.2}");
            let value = formatted
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_owned();
            let description = if rate + 1e-6 < captures_media::MIN_AUDIO_PLAYBACK_RATE {
                "Muted".to_owned()
            } else if (rate - 1.0).abs() < 1e-6 {
                "Normal".to_owned()
            } else {
                String::new()
            };
            Choice {
                value,
                label: format_playback_speed(rate),
                description,
            }
        })
        .collect()
}

/// Every menu the hosts build, with shipping labels and descriptions.
#[derive(Clone, Debug, Serialize)]
pub struct Menus {
    pub quality_modes: Vec<Choice>,
    pub quality_presets: Vec<Choice>,
    pub resolutions: Vec<Choice>,
    pub gif_frame_rates: Vec<Choice>,
    pub gif_maximum_widths: Vec<Choice>,
}

pub fn menus(gif: bool, base_width: u32, base_height: u32) -> Menus {
    Menus {
        quality_modes: QualityMode::available(gif)
            .iter()
            .map(|mode| Choice {
                value: serde_json::to_value(mode)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                label: mode.label().into(),
                description: mode.description().into(),
            })
            .collect(),
        quality_presets: COMPRESS_PRESETS
            .iter()
            .map(|&quality| Choice {
                value: quality_value(quality).into(),
                label: quality_label(quality).into(),
                description: quality_description(quality).into(),
            })
            .collect(),
        resolutions: ResolutionChoice::ALL
            .iter()
            .map(|choice| Choice {
                value: serde_json::to_value(choice)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                label: choice.label(base_width, base_height),
                description: choice.description().into(),
            })
            .collect(),
        gif_frame_rates: GIF_FRAME_RATES
            .iter()
            .map(|fps| Choice {
                value: fps.to_string(),
                label: format!("{fps} FPS"),
                description: String::new(),
            })
            .collect(),
        gif_maximum_widths: GIF_MAXIMUM_WIDTHS
            .iter()
            .map(|width| Choice {
                value: width.to_string(),
                label: format!("{width} px"),
                description: String::new(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_zoom_steps_between_fit_and_800_percent_and_stops_at_100() {
        assert_eq!(preview_zoom(None, 0.4, 1.25), Some(0.5));
        assert_eq!(preview_zoom(Some(0.9), 0.4, 1.25), Some(1.));
        assert_eq!(preview_zoom(Some(1.), 0.4, 1.25), Some(1.25));
        assert_eq!(preview_zoom(Some(1.25), 0.4, 0.5), Some(1.));
        assert_eq!(preview_zoom(Some(1.), 0.4, 0.6), Some(0.6));
        assert_eq!(preview_zoom(Some(0.5), 0.4, 0.5), None);
        assert_eq!(preview_zoom(Some(7.), 0.4, 2.), Some(8.));
        assert_eq!(preview_zoom(Some(0.4567), 0.1, 1.), Some(0.457));
        // Small recordings Fit above 100%; zoom never drops below Fit.
        assert_eq!(preview_zoom(None, 1.5, 0.8), None);
        assert_eq!(preview_zoom(Some(1.875), 1.5, 0.5), None);
        assert_eq!(preview_zoom(None, 10., 1.25), None);
        for (factor, fit) in [
            (f64::NAN, 0.4),
            (0., 0.4),
            (1.25, 0.),
            (1.25, f64::INFINITY),
        ] {
            assert_eq!(preview_zoom(Some(2.), fit, factor), Some(2.));
        }
    }

    #[test]
    fn initial_format_matches_shipping_source_and_preference_precedence() {
        use VideoFormat::{Gif, Mp4, WebM};
        for (mime, expected) in [
            ("video/mp4", [Mp4, Gif, WebM]),
            ("image/gif", [Gif, Gif, Gif]),
            ("video/webm", [WebM, Gif, WebM]),
            (" AUDIO/WEBM ; codecs=opus", [WebM, Gif, WebM]),
            ("IMAGE/GIF; charset=binary", [Gif, Gif, Gif]),
        ] {
            for (preferred, expected) in [Mp4, Gif, WebM].into_iter().zip(expected) {
                assert_eq!(initial_output_format(mime, preferred), expected, "{mime}");
            }
        }
    }

    #[test]
    fn titles_and_times_follow_shipping_formatting() {
        assert_eq!(title("video/mp4"), "Edit recording");
        assert_eq!(title("image/gif"), "Edit GIF");
        assert_eq!(title("IMAGE/GIF; charset=binary"), "Edit GIF");
        assert_eq!(format_editor_time(0, 3_000), "0:00.000");
        assert_eq!(format_editor_time(61_234, 59_999), "1:01.234");
        assert_eq!(format_editor_time(61_234, 60_000), "1:01");
        let summary = trim_summary(250, 2_750, 3_000);
        assert_eq!(summary.range, "0:00.250 – 0:02.750");
        assert_eq!(dropped_frames_warning(0), None);
        assert_eq!(
            dropped_frames_warning(1).as_deref(),
            Some("This source dropped 1 frame during capture. The original timing is preserved.")
        );
        assert_eq!(
            dropped_frames_warning(1_234_567).as_deref(),
            Some(
                "This source dropped 1,234,567 frames during capture. The original timing is preserved."
            )
        );
    }

    #[test]
    fn file_sizes_and_deltas_match_shipping_rounding() {
        let kb = crate::file_size::FileSizeBase::NATIVE.factor();
        let mb = kb * kb;
        let gb = mb * kb;
        for (bytes, label) in [
            (0, "0 B"),
            (kb - 1, &format!("{} B", kb - 1)),
            (kb, "1.0 KB"),
            (12 * kb + (kb * 345) / 1_000, "12.3 KB"),
            (123 * kb + (kb * 456) / 1_000, "123 KB"),
            (10 * mb, "10.0 MB"),
            (123 * gb + (gb * 456) / 1_000, "123 GB"),
            // toFixed rounds exact ties up; Rust formatting would give 1.2 / 100.
            (kb + kb / 4, "1.3 KB"),
            (100 * kb + kb / 2, "101 KB"),
            // Just under a unit boundary moves up instead of reading "1000 KB" / "1024 KB".
            (99 * kb + (kb * 96) / 100, "100 KB"),
            ((kb - 1) * kb + (kb * 4) / 10, &format!("{} KB", kb - 1)),
            ((kb - 1) * kb + (kb * 6) / 10, "1.0 MB"),
        ] {
            assert_eq!(format_file_size(bytes), label);
        }
        // A tie that rounds up out of the one-decimal range. Only base 1000
        // has one: 99.95 KB is not a whole number of bytes in base 1024.
        assert_eq!(
            crate::file_size::format_file_size_with_base(
                99_950,
                crate::file_size::FileSizeBase::Decimal
            ),
            "100 KB"
        );
        let label = |estimated, original| file_size_delta(estimated, original).map(|d| d.label);
        assert_eq!(label(Some(400_000), 1_000_000).as_deref(), Some("−60%"));
        assert_eq!(label(Some(1_250_000), 1_000_000).as_deref(), Some("+25%"));
        assert_eq!(label(Some(9), 8).as_deref(), Some("+13%"));
        assert_eq!(label(Some(7), 8).as_deref(), Some("−12%"));
        assert_eq!(label(Some(3), 8).as_deref(), Some("−62%"));
        assert_eq!(label(Some(0), 100).as_deref(), Some("−100%"));
        assert_eq!(label(None, 1_000_000), None);
        assert_eq!(label(Some(1_004_000), 1_000_000), None);
        assert_eq!(label(Some(250_000), 0), None);
        assert!(file_size_delta(Some(7), 8).unwrap().smaller());
    }

    #[test]
    fn estimate_presentation_matches_shipping_placeholders_and_pending_states() {
        let kb = crate::file_size::FileSizeBase::NATIVE.factor();
        let mb = kb * kb;
        let base = EstimateInput {
            estimate_bytes: Some((kb * 4567) / 1_000),
            estimate_exact: true,
            original_bytes: 9 * kb,
            ..Default::default()
        };
        let shown = estimate(&base);
        assert_eq!(shown.label, "4.6 KB");
        assert_eq!(shown.delta.unwrap().label, "−49%");
        assert!(!shown.muted);
        let approximate = estimate(&EstimateInput {
            estimate_exact: false,
            ..base
        });
        assert_eq!(approximate.label, "≈ 4.6 KB");
        // A pending estimate keeps the previous value, muted and without a delta.
        let pending = estimate(&EstimateInput {
            estimating: true,
            ..base
        });
        assert_eq!(pending.label, "4.6 KB");
        assert!(pending.muted && pending.delta.is_none());
        let first = estimate(&EstimateInput {
            estimating: true,
            estimate_bytes: None,
            ..base
        });
        assert_eq!(first.label, "Estimating…");
        assert!(first.muted && first.delta.is_none());
        for input in [
            EstimateInput {
                estimate_bytes: None,
                ..base
            },
            EstimateInput {
                webm: true,
                estimating: true,
                ..base
            },
            EstimateInput {
                maximum: true,
                estimating: true,
                ..base
            },
        ] {
            let shown = estimate(&input);
            assert_eq!(shown.label, "—");
            assert!(shown.delta.is_none() && !shown.muted);
        }
        let capped = estimate(&EstimateInput {
            maximum: true,
            maximum_bytes: Some(10 * mb),
            webm: true,
            ..base
        });
        assert_eq!(capped.label, "≤ 10.0 MB");
        assert!(capped.delta.is_none(), "a cap is not an estimate");
    }

    #[test]
    fn save_names_follow_shipping_defaults() {
        assert_eq!(edited_file_stem("clip"), "clip-edited");
        assert_eq!(edited_file_stem(" clip "), "clip-edited");
        assert_eq!(edited_file_stem("clip-edited"), "clip-edited");
        assert_eq!(edited_file_stem("clip-copy"), "clip-copy");
        assert_eq!(edited_file_stem(" "), "Captures_recording-edited");
        let saved = save_defaults(
            Some("/Users/me/Captures/Captures_2026-01-02_03-04-05_006.mp4"),
            "/history/abc/media.mp4",
            "2026-01-02T03:04:05.006Z",
            "/elsewhere",
        );
        assert_eq!(saved.directory, "/Users/me/Captures");
        assert_eq!(saved.stem, "Captures_2026-01-02_03-04-05_006");
        let legacy = save_defaults(None, "C:\\Clips\\demo.gif", "", "/out");
        assert_eq!(legacy.directory, "C:\\Clips");
        assert_eq!(legacy.stem, "demo");
        let private = save_defaults(Some(" "), "/history/abc/media.mp4", "bad", "/out");
        assert_eq!(private.directory, "/out");
        assert!(private.stem.starts_with("Captures_"));
        let stem = timestamp_stem("2026-01-02T03:04:05.006Z");
        assert_eq!(stem.len(), "Captures_2026-01-02_03-04-05_006".len());
        assert!(stem.ends_with("_006"));
        assert_eq!(
            save_defaults(None, "/history/abc/media.gif", "", " ").directory,
            "/history/abc"
        );
    }

    #[test]
    fn stage_saved_and_filename_copy_match_shipping() {
        assert_eq!(export_stage_label(ExportStage::Encoding), "Saving…");
        assert_eq!(
            export_stage_label(ExportStage::Verifying),
            "Checking file size…"
        );
        let kb = crate::file_size::FileSizeBase::NATIVE.factor();
        let mb = kb * kb;
        assert_eq!(
            saved_message(false, (mb * 12) / 10),
            "Video saved — 1.2 MB."
        );
        assert_eq!(saved_message(true, 999), "GIF saved — 999 B.");
        for valid in ["Captures_2026-01-01", "clip.v2", "COM0", "console"] {
            assert_eq!(filename_error(valid), None, "{valid}");
        }
        for invalid in [
            "", " clip", "clip ", "clip.", ".", "..", "a/b", "a\\b", "a:b", "nul", "COM1.txt",
            "lpt9", "tab\t",
        ] {
            assert_eq!(filename_error(invalid), Some(FILENAME_ERROR), "{invalid:?}");
        }
    }

    #[test]
    fn quality_modes_presets_and_menus_follow_shipping() {
        assert_eq!(
            QualityMode::of(QualityPreset::Preserve, false),
            QualityMode::Preserve
        );
        assert_eq!(
            QualityMode::of(QualityPreset::Tiny, false),
            QualityMode::Compress
        );
        assert_eq!(
            QualityMode::of(QualityPreset::Tiny, true),
            QualityMode::Maximum
        );
        let mp4 = menus(false, 1920, 1080);
        assert_eq!(
            mp4.quality_modes
                .iter()
                .map(|c| c.value.as_str())
                .collect::<Vec<_>>(),
            ["preserve", "compress", "maximum"]
        );
        assert_eq!(
            mp4.quality_presets
                .iter()
                .map(|c| c.label.as_str())
                .collect::<Vec<_>>(),
            ["Tiny", "Smaller", "Balanced", "High", "Highest"]
        );
        assert_eq!(mp4.resolutions[0].label, "Original — 1920 × 1080");
        assert_eq!(mp4.resolutions[1].value, "p1080");
        assert_eq!(mp4.gif_frame_rates[3].label, "15 FPS");
        assert_eq!(mp4.gif_maximum_widths[3].label, "800 px");
        let gif = menus(true, 320, 180);
        assert_eq!(gif.quality_modes[0].value, "compress");
    }

    #[test]
    fn playback_speeds_cover_0_05x_to_2x_with_clean_labels_and_stepping() {
        assert_eq!(PLAYBACK_SPEEDS[0], 0.05);
        assert_eq!(PLAYBACK_SPEEDS[DEFAULT_PLAYBACK_SPEED_INDEX], 1.0);
        assert_eq!(*PLAYBACK_SPEEDS.last().unwrap(), 2.0);
        assert_eq!(format_playback_speed(0.05), "0.05×");
        assert_eq!(format_playback_speed(0.1), "0.1×");
        assert_eq!(format_playback_speed(0.25), "0.25×");
        assert_eq!(format_playback_speed(1.0), "1×");
        assert_eq!(format_playback_speed(1.5), "1.5×");
        assert_eq!(format_playback_speed(2.0), "2×");
        assert_eq!(step_playback_speed(1.0, -1), 0.75);
        assert_eq!(step_playback_speed(1.0, 1), 1.25);
        assert_eq!(step_playback_speed(0.05, -1), 0.05);
        assert_eq!(step_playback_speed(2.0, 1), 2.0);

        let choices = playback_speed_choices();
        assert_eq!(choices.len(), PLAYBACK_SPEEDS.len());
        assert_eq!(choices[0].label, "0.05×");
        assert_eq!(choices[0].description, "Muted");
        assert_eq!(choices[DEFAULT_PLAYBACK_SPEED_INDEX].description, "Normal");
        assert!(choices[6].description.is_empty()); // 0.5× keeps audio
    }
}
