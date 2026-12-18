use std::{ffi::CString, os::raw::c_char, path::Path, sync::Arc};

use screencapturekit::cm::CMSampleBuffer;

use crate::{MacRecordingError, MacRecordingResult};

unsafe extern "C" {
    fn captures_media_writer_create(
        path: *const c_char,
        width: u32,
        height: u32,
        frames_per_second: u32,
        hevc: bool,
        captures_audio: bool,
        mono: bool,
        highlights_clicks: bool,
        source_x: f64,
        source_y: f64,
        source_width: f64,
        source_height: f64,
    ) -> *mut std::ffi::c_void;
    fn captures_media_writer_append(
        handle: *mut std::ffi::c_void,
        sample: *mut std::ffi::c_void,
        kind: i32,
    ) -> bool;
    fn captures_media_writer_finish(handle: *mut std::ffi::c_void) -> bool;
    fn captures_media_writer_cancel(handle: *mut std::ffi::c_void);
    fn captures_media_writer_has_video_frame(handle: *mut std::ffi::c_void) -> bool;
    fn captures_media_writer_duration_ms(handle: *mut std::ffi::c_void) -> u64;
    fn captures_media_writer_dropped_frames(handle: *mut std::ffi::c_void) -> u64;
    fn captures_media_writer_error(
        handle: *mut std::ffi::c_void,
        buffer: *mut c_char,
        capacity: isize,
    ) -> isize;
    fn captures_media_writer_release(handle: *mut std::ffi::c_void);
    fn captures_hevc_encode_rate(width: u32, height: u32) -> f64;
}

/// Frames a second this Mac's hardware HEVC encoder sustains at this size,
/// as the recording writer configures it; 0 without one. Measured once per
/// size for the process (about half a second at 4K).
pub(crate) fn hevc_frame_rate(width: u32, height: u32) -> f64 {
    static MEASURED: std::sync::Mutex<Vec<((u32, u32), f64)>> = std::sync::Mutex::new(Vec::new());
    let mut measured = MEASURED.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((_, rate)) = measured.iter().find(|(size, _)| *size == (width, height)) {
        return *rate;
    }
    // Reuse a cached measurement when the requested region is subsumed by a
    // larger passing benchmark (at least 256x256 so encoder minimum-size rules
    // stay compatible) or when a smaller >=256x256 size already reported no
    // hardware HEVC support (0.0).
    if width >= 256 && height >= 256 {
        if let Some((_, rate)) = measured
            .iter()
            .filter(|((pw, ph), rate)| *rate > 0.0 && *pw >= width && *ph >= height)
            .min_by_key(|((pw, ph), _)| u64::from(*pw) * u64::from(*ph))
        {
            return *rate;
        }
        if measured.iter().any(|((pw, ph), rate)| {
            *rate == 0.0 && *pw >= 256 && *ph >= 256 && *pw <= width && *ph <= height
        }) {
            return 0.0;
        }
    }
    // SAFETY: plain values in and out; the Swift side owns its session.
    let rate = unsafe { captures_hevc_encode_rate(width, height) };
    measured.push(((width, height), rate));
    rate
}

#[derive(Clone)]
pub struct MediaWriter(Arc<MediaWriterInner>);

#[derive(Clone, Copy)]
pub(crate) struct ClickHighlightSource {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

struct MediaWriterInner {
    handle: usize,
}

impl MediaWriter {
    pub fn new(
        path: &Path,
        width: u32,
        height: u32,
        encoding: crate::VideoEncoding,
        captures_audio: bool,
        mono: bool,
        click_highlight_source: Option<ClickHighlightSource>,
    ) -> MacRecordingResult<Self> {
        let path = path.to_str().ok_or(MacRecordingError::InvalidOutputPath)?;
        let path = CString::new(path).map_err(|_| MacRecordingError::InvalidOutputPath)?;
        let (highlights_clicks, source_x, source_y, source_width, source_height) =
            click_highlight_source.map_or((false, 0.0, 0.0, 0.0, 0.0), |source| {
                (true, source.x, source.y, source.width, source.height)
            });
        // SAFETY: the path is a live NUL-terminated C string for the duration
        // of the call. The Swift bridge either returns a retained writer or
        // null; the retained writer is released exactly once by Drop.
        let handle = unsafe {
            captures_media_writer_create(
                path.as_ptr(),
                width,
                height,
                u32::from(encoding.frames_per_second),
                encoding.hevc,
                captures_audio,
                mono,
                highlights_clicks,
                source_x,
                source_y,
                source_width,
                source_height,
            )
        };
        if handle.is_null() {
            return Err(MacRecordingError::RecordingFailed(
                "Apple's video writer could not be created".to_owned(),
            ));
        }
        Ok(Self(Arc::new(MediaWriterInner {
            handle: handle as usize,
        })))
    }

    pub fn append_video(&self, sample: &CMSampleBuffer) -> bool {
        self.append(sample, 0)
    }

    pub fn append_idle_video(&self, sample: &CMSampleBuffer) -> bool {
        self.append(sample, 2)
    }

    pub fn append_audio(&self, sample: &CMSampleBuffer) -> bool {
        self.append(sample, 1)
    }

    fn append(&self, sample: &CMSampleBuffer, kind: i32) -> bool {
        // SAFETY: the handle owns a live Swift writer and ScreenCaptureKit
        // keeps the CMSampleBuffer alive for this synchronous call.
        unsafe { captures_media_writer_append(self.handle(), sample.as_ptr(), kind) }
    }

    pub fn finish(&self) -> MacRecordingResult<()> {
        // SAFETY: the handle remains retained by self for the whole call.
        if unsafe { captures_media_writer_finish(self.handle()) } {
            Ok(())
        } else {
            Err(MacRecordingError::RecordingFailed(self.error_message()))
        }
    }

    pub fn cancel(&self) {
        // SAFETY: the handle remains retained by self for the whole call.
        unsafe { captures_media_writer_cancel(self.handle()) };
    }

    pub fn has_video_frame(&self) -> bool {
        // SAFETY: the handle remains retained by self for the whole call.
        unsafe { captures_media_writer_has_video_frame(self.handle()) }
    }

    pub fn duration_ms(&self) -> u64 {
        // SAFETY: the handle remains retained by self for the whole call.
        unsafe { captures_media_writer_duration_ms(self.handle()) }
    }

    pub fn dropped_frames(&self) -> u64 {
        // SAFETY: the handle remains retained by self for the whole call.
        unsafe { captures_media_writer_dropped_frames(self.handle()) }
    }

    pub fn error_message(&self) -> String {
        let mut buffer = [0_u8; 1_024];
        // SAFETY: buffer is writable for its full capacity and the handle is
        // retained. The bridge always NUL-terminates when capacity is nonzero.
        let length = unsafe {
            captures_media_writer_error(
                self.handle(),
                buffer.as_mut_ptr().cast(),
                isize::try_from(buffer.len()).unwrap_or(isize::MAX),
            )
        };
        let length = usize::try_from(length)
            .unwrap_or_default()
            .min(buffer.len());
        let message = String::from_utf8_lossy(&buffer[..length]).into_owned();
        if message.is_empty() {
            "Apple's media writer failed without an error message".to_owned()
        } else {
            message
        }
    }

    fn handle(&self) -> *mut std::ffi::c_void {
        self.0.handle as *mut std::ffi::c_void
    }
}

impl Drop for MediaWriterInner {
    fn drop(&mut self) {
        // SAFETY: this is the final Arc owner and create returned this exact
        // retained pointer, so the bridge release balances it once.
        unsafe { captures_media_writer_release(self.handle as *mut std::ffi::c_void) };
    }
}
