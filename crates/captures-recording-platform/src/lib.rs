//! Platform recording engine dispatch shared by desktop hosts. Starting/stopping
//! a segment and enumerating devices may block; the host owns worker scheduling,
//! permissions, window exclusion and the recording session lifecycle.

#![forbid(unsafe_code)]

mod session;
pub use session::{FinalizedRecording, RecordingSession};
mod recovery;
pub use recovery::{RecordingRecovery, RecoveryDraft, RecoveryOutcome, RecoveryProgress};
pub mod worker;

use std::path::Path;

use captures_capture::{DisplayDescriptor, XcapBackend};
use captures_recording::{
    AudioDevice, CaptureRect, MATCH_DISPLAY_FPS, RecordingKind, RecordingOptions,
    display_frames_per_second,
};
#[cfg(target_os = "macos")]
pub use captures_recording_macos::MacRecordingSegment as NativeRecordingSegment;
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub use captures_recording_xcap::XcapRecordingSegment as NativeRecordingSegment;
use serde::{Deserialize, Serialize};

/// Host callback for a portal Region recording's first segment: show the
/// granted stream's first frame, block until the user confirms a rectangle in
/// its pixels, or return `None` to cancel like a declined portal consent.
pub type RegionSelector<'a> = dyn Fn(&image::RgbaImage) -> Option<CaptureRect> + 'a;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RecordingCapabilities {
    pub system_audio: bool,
    pub microphone: bool,
    pub cursor_control: bool,
    pub click_highlights: bool,
    pub controls_excluded: bool,
    /// False on Linux: the recording bar cannot be omitted from the capture stream.
    pub can_exclude_controls: bool,
}

/// Platforms that can keep the recording control bar out of the output.
pub const fn platform_can_exclude_recording_controls() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

/// Whether recording controls will be excluded from the next capture/recording
/// given the user's include preference.
pub const fn recording_controls_are_excluded(include_in_captures: bool) -> bool {
    platform_can_exclude_recording_controls() && !include_in_captures
}

impl RecordingCapabilities {
    pub fn current(include_recording_controls_in_captures: bool) -> Self {
        let can_exclude_controls = platform_can_exclude_recording_controls();
        let controls_excluded =
            recording_controls_are_excluded(include_recording_controls_in_captures);
        warm_video_encoding();
        #[cfg(target_os = "macos")]
        {
            Self {
                system_audio: true,
                microphone: true,
                cursor_control: true,
                click_highlights: true,
                controls_excluded,
                can_exclude_controls,
            }
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            let pointer_features = captures_recording_xcap::pointer_features_available();
            Self {
                system_audio: true,
                // Capability describes platform support, not whether a device
                // happens to be connected during selector startup. The device
                // picker performs the one asynchronous enumeration it needs.
                microphone: true,
                cursor_control: pointer_features,
                click_highlights: pointer_features,
                controls_excluded,
                can_exclude_controls,
            }
        }
    }
}

pub fn microphone_devices() -> Vec<AudioDevice> {
    #[cfg(target_os = "macos")]
    {
        captures_recording_macos::microphone_devices()
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        captures_recording_xcap::microphone_devices()
    }
}

pub fn start_native_segment(
    options: &RecordingOptions,
    path: &Path,
    display: Option<&DisplayDescriptor>,
    exclude_captures_app: bool,
    is_current: &dyn Fn() -> bool,
) -> Result<NativeRecordingSegment, String> {
    start_segment(
        options,
        path,
        display,
        exclude_captures_app,
        is_current,
        None,
    )
    .map_err(|error| match error {
        #[cfg(target_os = "linux")]
        StartFailure::Cancelled => "Recording cancelled".into(),
        StartFailure::Failed(error) => error,
    })
}

enum StartFailure {
    #[cfg(target_os = "linux")]
    Cancelled,
    Failed(String),
}

fn start_segment(
    options: &RecordingOptions,
    path: &Path,
    display: Option<&DisplayDescriptor>,
    exclude_captures_app: bool,
    is_current: &dyn Fn() -> bool,
    select_region: Option<&RegionSelector<'_>>,
) -> Result<NativeRecordingSegment, StartFailure> {
    #[cfg(not(target_os = "linux"))]
    let _ = (is_current, select_region);
    let resolved = matches_display(options, display);
    let options = resolved.as_ref().unwrap_or(options);
    if options.target.is_portal() {
        if display.is_some() {
            return Err(StartFailure::Failed(
                "Portal recording must not use invented monitor geometry".into(),
            ));
        }
        #[cfg(target_os = "linux")]
        return NativeRecordingSegment::start_portal(
            options,
            path,
            &|| !is_current(),
            select_region,
        )
        .map_err(|error| match error {
            captures_recording_xcap::XcapRecordingError::PortalCancelled => StartFailure::Cancelled,
            error => StartFailure::Failed(error.to_string()),
        });
        #[cfg(not(target_os = "linux"))]
        return Err(StartFailure::Failed(
            "Portal recording is only supported on Linux".into(),
        ));
    }
    let display = display
        .ok_or_else(|| StartFailure::Failed("Recording target requires a display".into()))?;
    #[cfg(target_os = "macos")]
    {
        let _ = display;
        NativeRecordingSegment::start(options, path, exclude_captures_app)
            .map_err(|error| StartFailure::Failed(error.to_string()))
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let _ = exclude_captures_app;
        NativeRecordingSegment::start(options, path, display)
            .map_err(|error| StartFailure::Failed(error.to_string()))
    }
}

/// Measures the encoder speed the capture bar's FPS label and the recorder
/// need for each display at full resolution and refresh rate, so the label
/// shows the rate the file gets. Cached per size, so later calls cost
/// nothing. macOS measures here, since hosts load capabilities on a worker
/// before the capture bar opens; Windows and Linux probe on a background
/// thread, since their hosts load capabilities on the UI thread.
fn warm_video_encoding() {
    #[cfg(target_os = "macos")]
    {
        for (display, refresh_rate_hz) in XcapBackend
            .displays_with_refresh_rates()
            .unwrap_or_default()
        {
            let (width, height) = display.pixel_size();
            let fps = display_frames_per_second(refresh_rate_hz);
            captures_recording_macos::video_encoding(width & !1, height & !1, fps.max(60));
        }
    }
    #[cfg(target_os = "linux")]
    {
        // Linux hosts load capabilities on the UI thread; keep display
        // enumeration and FFmpeg hardware probes off that thread, and run at
        // most one warm-up sweep at a time.
        use std::sync::atomic::{AtomicBool, Ordering};
        static PROBING: AtomicBool = AtomicBool::new(false);
        if PROBING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let _ = std::thread::Builder::new()
                .name("captures-encoder-probe".into())
                .spawn(|| {
                    struct Reset;
                    impl Drop for Reset {
                        fn drop(&mut self) {
                            PROBING.store(false, Ordering::Release);
                        }
                    }
                    let _reset = Reset;
                    for (display, refresh_rate_hz) in XcapBackend
                        .displays_with_refresh_rates()
                        .unwrap_or_default()
                    {
                        let (width, height) = display.pixel_size();
                        let fps = display_frames_per_second(refresh_rate_hz);
                        if captures_recording_xcap::recorded_frame_rate(
                            width & !1,
                            height & !1,
                            fps,
                            false,
                        )
                        .is_none()
                        {
                            captures_recording_xcap::recorded_frame_rate(
                                width & !1,
                                height & !1,
                                fps,
                                true,
                            );
                        }
                    }
                });
        }
    }
    // Windows checks Media Foundation registration without spawning probes, so
    // no warm-up display enumeration or background thread is needed.
}

/// A video set to match the display, at the target display's current refresh
/// rate. A portal stream names no display, so it gets the fastest one's
/// rate; the compositor sends no more than its display shows.
/// `RecordingSession` pins the result for the whole take, so every segment
/// has the same rate and codec and they join without re-encoding.
pub(crate) fn matches_display(
    options: &RecordingOptions,
    display: Option<&DisplayDescriptor>,
) -> Option<RecordingOptions> {
    if options.kind != RecordingKind::Video || options.frames_per_second != MATCH_DISPLAY_FPS {
        return None;
    }
    let refresh_hz = match display {
        Some(display) => XcapBackend.refresh_rate_hz(&display.id),
        None => XcapBackend.max_refresh_rate_hz(),
    };
    Some(RecordingOptions {
        frames_per_second: display_frames_per_second(refresh_hz),
        ..options.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_wire_fields_and_include_preference_are_preserved() {
        let can_exclude = cfg!(any(target_os = "macos", target_os = "windows"));
        #[cfg(target_os = "macos")]
        let pointer_features = true;
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        let pointer_features = captures_recording_xcap::pointer_features_available();
        for include in [false, true] {
            let capabilities = RecordingCapabilities::current(include);
            // Device presence must not change the platform capability contract.
            assert!(capabilities.microphone && capabilities.system_audio);
            assert_eq!(capabilities.can_exclude_controls, can_exclude);
            assert_eq!(capabilities.controls_excluded, can_exclude && !include);
            assert_eq!(
                serde_json::to_value(&capabilities).unwrap(),
                serde_json::json!({
                    "system_audio": true,
                    "microphone": true,
                    "cursor_control": pointer_features,
                    "click_highlights": pointer_features,
                    "controls_excluded": can_exclude && !include,
                    "can_exclude_controls": can_exclude,
                }),
            );
        }
    }
}
