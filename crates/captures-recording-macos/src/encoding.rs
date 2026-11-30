//! The frame rate and codec a macOS recording uses, so that a recording
//! keeps every frame it promises.
//!
//! Apple's hardware H.264 encoder topped out at about 79 FPS at 3456 × 2234
//! (about 610 Mpx/s) on an M5 Pro, which made a 120 FPS take alternate 1/120
//! and 1/60 s gaps. HEVC with encoding speed prioritised reached about
//! 125 FPS there. Below [`H264_PIXEL_RATE`] recordings keep H.264, so
//! ordinary takes stay as compatible as before.

/// Pixels a second H.264 records without a speed check, under the M5 Pro's
/// measured ceiling.
pub const H264_PIXEL_RATE: u64 = 550_000_000;
/// The lowest rate a stepped-down recording uses.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MIN_FRAME_RATE: u16 = 15;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VideoEncoding {
    pub frames_per_second: u16,
    pub hevc: bool,
}

/// The fastest whole fraction of `target` (target, target/2, target/3…, so
/// frames stay evenly spaced on the display) that an encoder keeps up with
/// at `width` × `height`: H.264 within [`H264_PIXEL_RATE`], otherwise HEVC
/// when `hevc_frame_rate` (measured frames a second, 0 without a hardware
/// HEVC encoder) has 5% to spare. It is called only above the H.264 rate.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn choose_encoding(
    width: u32,
    height: u32,
    target: u16,
    hevc_frame_rate: impl FnOnce() -> f64,
) -> VideoEncoding {
    let pixels = u64::from(width) * u64::from(height);
    let mut hevc_frame_rate = Some(hevc_frame_rate);
    let mut measured = None;
    for divisor in 1..=target.max(1) {
        let fps = target / divisor;
        if fps < MIN_FRAME_RATE.min(target) {
            break;
        }
        if pixels * u64::from(fps) <= H264_PIXEL_RATE {
            return VideoEncoding {
                frames_per_second: fps,
                hevc: false,
            };
        }
        let hevc = *measured.get_or_insert_with(|| hevc_frame_rate.take().map_or(0.0, |f| f()));
        if hevc >= f64::from(fps) * 0.95 {
            return VideoEncoding {
                frames_per_second: fps,
                hevc: true,
            };
        }
    }
    VideoEncoding {
        frames_per_second: MIN_FRAME_RATE.min(target),
        hevc: false,
    }
}

/// [`choose_encoding`] with this Mac's measured HEVC speed at this size,
/// measured once per size for the process. Elsewhere it keeps `target`.
pub fn video_encoding(width: u32, height: u32, target: u16) -> VideoEncoding {
    #[cfg(target_os = "macos")]
    {
        choose_encoding(width, height, target, || {
            crate::writer::hevc_frame_rate(width, height)
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (width, height);
        VideoEncoding {
            frames_per_second: target,
            hevc: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{VideoEncoding, choose_encoding};

    fn encoding(frames_per_second: u16, hevc: bool) -> VideoEncoding {
        VideoEncoding {
            frames_per_second,
            hevc,
        }
    }

    #[test]
    fn records_only_at_rates_an_encoder_keeps_up_with() {
        let unmeasured = || -> f64 { panic!("H.264 handles this without a speed check") };
        // 1080p at 240 and a MacBook at 60 stay H.264 without measuring.
        assert_eq!(
            choose_encoding(1_920, 1_080, 240, unmeasured),
            encoding(240, false)
        );
        assert_eq!(
            choose_encoding(3_456, 2_234, 60, unmeasured),
            encoding(60, false)
        );
        // The M5 Pro: HEVC at 125 FPS records 120; H.264 alone made 80.
        assert_eq!(
            choose_encoding(3_456, 2_234, 120, || 125.0),
            encoding(120, true)
        );
        // A slower HEVC encoder steps to an even 60 on H.264, never 80.
        assert_eq!(
            choose_encoding(3_456, 2_234, 120, || 79.0),
            encoding(60, false)
        );
        assert_eq!(
            choose_encoding(3_456, 2_234, 120, || 0.0),
            encoding(60, false)
        );
        // 4K at 144: 125 FPS HEVC cannot hold 144, so 72, still HEVC
        // because 8.3 Mpx at 72 is past H.264's rate.
        assert_eq!(
            choose_encoding(3_840, 2_160, 144, || 125.0),
            encoding(72, true)
        );
        // 6K at 60: slow HEVC holds 30; without HEVC, 20 fits H.264.
        assert_eq!(
            choose_encoding(6_016, 3_384, 60, || 40.0),
            encoding(30, true)
        );
        assert_eq!(
            choose_encoding(6_016, 3_384, 60, || 0.0),
            encoding(20, false)
        );
    }
}
