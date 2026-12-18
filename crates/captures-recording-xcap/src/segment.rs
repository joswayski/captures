use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use captures_capture::{DisplayDescriptor, WindowDescriptor, XcapBackend};
use captures_recording::{
    CaptureRect, PortalRegionSelection, RecordingOptions, RecordingSegmentInfo, RecordingTarget,
};
use captures_video::{H264Mp4Error, H264Mp4Info, H264Mp4Writer};
use image::RgbaImage;
use parking_lot::Mutex;
use thiserror::Error;
use xcap::Frame;
#[cfg(not(target_os = "windows"))]
use xcap::Monitor;

use crate::{
    audio::AudioSegment,
    overlay::{OverlayPatch, PointerCaptureSpace, PointerLayout, PointerOverlay},
    pointer::{PointerSource, pointer_features_available},
    transform::{FrameRect, FrameTransform},
};

/// Display recording frames: this crate's WGC reader on Windows, its paced
/// X11 reader (or xcap's recorder) on Linux.
#[cfg(target_os = "windows")]
type DirectRecorder = crate::windows_wgc::WgcRecorder;
#[cfg(not(target_os = "windows"))]
type DirectRecorder = crate::x11_recorder::LinuxRecorder;

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(3);
/// How often the portal's first-frame wait and Region drain check for a stop.
#[cfg(any(target_os = "linux", test))]
const CONTROL_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// How often the frame receiver checks for a stop while no frame arrives
/// (Windows Graphics Capture sends none while the screen is still). Frames
/// still wake it at once; a disconnected source ends it at once.
const RECEIVER_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// How long before a frame is due the encoder stops parking and sleeps.
/// On Windows `park_timeout` rounds up to a whole millisecond and then waits
/// for the system timer, which by default ticks every 15.6 ms: a parked
/// encoder started frames up to 16.6 ms late (median about 7 ms on Windows
/// 11). `thread::sleep` uses a high-resolution timer there, within about
/// 0.3 ms. Elsewhere parking is precise.
#[cfg(target_os = "windows")]
const PARK_SLACK: Duration = Duration::from_millis(20);
#[cfg(not(target_os = "windows"))]
const PARK_SLACK: Duration = Duration::ZERO;
/// After a Region selection, how long to wait for a frame without the selector.
#[cfg(target_os = "linux")]
const POST_SELECTION_FRAME_WAIT: Duration = Duration::from_millis(200);

/// Shows the first granted frame of a Region recording and blocks until the
/// user confirms a rectangle in that frame's pixels (`None` cancels).
pub type PortalRegionSelector<'a> = dyn Fn(&RgbaImage) -> Option<CaptureRect> + 'a;

#[derive(Debug, Error)]
pub enum XcapRecordingError {
    #[error("recording target is no longer available")]
    TargetUnavailable,
    #[error("the selected recording target is outside its display")]
    InvalidTarget,
    #[error("audio capture failed: {0}")]
    Audio(String),
    #[error("cursor and click capture are unavailable in this desktop session")]
    PointerUnavailable,
    #[error("the screen recorder did not deliver a usable frame")]
    FirstFrameUnavailable,
    #[error("screen capture failed: {0}")]
    Capture(String),
    #[cfg(target_os = "linux")]
    #[error("Recording cancelled")]
    PortalCancelled,
    #[error("recording worker failed: {0}")]
    Worker(String),
    #[error(transparent)]
    Video(#[from] H264Mp4Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type XcapRecordingResult<T> = Result<T, XcapRecordingError>;

pub(crate) struct WorkerOutcome {
    pub(crate) duration_ms: u64,
    pub(crate) dropped_frames: u64,
}

/// The CPU-fed writer everywhere; the GPU encoder on Windows when the machine
/// has one.
enum VideoEncoder {
    Software(Box<VideoWriter>),
    #[cfg(target_os = "windows")]
    Hardware(Box<crate::windows_hw::HardwareEncoder>),
}

struct EncoderContext {
    transform: FrameTransform,
    frame_rate: u16,
    writer: VideoWriter,
    started_at: Instant,
    pointer_overlay: Option<PointerOverlay>,
    bgra: bool,
}

/// The fastest openh264 records: it is CPU-bound, and above this it drops
/// most frames at large sizes instead of encoding them.
const SOFTWARE_MAX_FRAME_RATE: u16 = 60;

/// The rate a recording of this output size records at: `frame_rate` with a
/// hardware encoder, otherwise at most [`SOFTWARE_MAX_FRAME_RATE`]. With
/// `probe` it runs the encoder probes this needs (on Linux an FFmpeg test
/// encode each, up to seconds; keep it off UI threads); without, a size not
/// probed yet returns `None`.
pub fn recorded_frame_rate(width: u32, height: u32, frame_rate: u16, probe: bool) -> Option<u16> {
    if frame_rate <= SOFTWARE_MAX_FRAME_RATE {
        return Some(frame_rate);
    }
    #[cfg(target_os = "linux")]
    let hardware = if probe {
        Some(captures_video::FfmpegH264Writer::hardware_available(
            width, height, frame_rate,
        ))
    } else {
        captures_video::FfmpegH264Writer::hardware_available_cached(width, height, frame_rate)
    };
    #[cfg(target_os = "windows")]
    let hardware = {
        let _ = (width, height, probe);
        Some(crate::windows_hw::hardware_h264_registered())
    };
    hardware.map(|hardware| {
        if hardware {
            frame_rate
        } else {
            SOFTWARE_MAX_FRAME_RATE
        }
    })
}

/// The software openh264 writer, or on Linux the system FFmpeg's VA-API or
/// NVENC encoder when it handles this size: openh264 at 4K costs several cores.
enum VideoWriter {
    Software(Box<H264Mp4Writer>),
    #[cfg(target_os = "linux")]
    Hardware(captures_video::FfmpegH264Writer),
}

impl VideoWriter {
    /// The writer and the rate it records at: a hardware encoder takes the
    /// requested rate, openh264 at most [`SOFTWARE_MAX_FRAME_RATE`].
    fn create(
        path: &Path,
        width: u32,
        height: u32,
        frame_rate: u16,
    ) -> XcapRecordingResult<(Self, u16)> {
        #[cfg(target_os = "linux")]
        {
            use captures_video::FfmpegH264Writer;
            let bitrate = recording_bitrate(width, height, frame_rate);
            if let Some(writer) = FfmpegH264Writer::vaapi(path, width, height, frame_rate, bitrate)
                .or_else(|| FfmpegH264Writer::nvenc(path, width, height, frame_rate, bitrate))
            {
                return Ok((Self::Hardware(writer), frame_rate));
            }
        }
        let frame_rate = frame_rate.min(SOFTWARE_MAX_FRAME_RATE);
        let bitrate = recording_bitrate(width, height, frame_rate);
        let writer = H264Mp4Writer::create(path, width, height, frame_rate, bitrate)?;
        Ok((Self::Software(Box::new(writer)), frame_rate))
    }

    fn is_software(&self) -> bool {
        matches!(self, Self::Software(_))
    }

    fn encode_strided(
        &mut self,
        pixels: &[u8],
        stride: usize,
        bgra: bool,
        timestamp_ms: u64,
    ) -> Result<bool, H264Mp4Error> {
        match (self, bgra) {
            (Self::Software(writer), false) => {
                writer.encode_rgba_strided(pixels, stride, timestamp_ms)
            }
            (Self::Software(writer), true) => {
                writer.encode_bgra_strided(pixels, stride, timestamp_ms)
            }
            #[cfg(target_os = "linux")]
            (Self::Hardware(writer), false) => {
                writer.encode_rgba_strided(pixels, stride, timestamp_ms)
            }
            #[cfg(target_os = "linux")]
            (Self::Hardware(writer), true) => {
                writer.encode_bgra_strided(pixels, stride, timestamp_ms)
            }
        }
    }

    fn repeat_last_frame(&mut self, timestamp_ms: u64) -> Result<bool, H264Mp4Error> {
        match self {
            Self::Software(writer) => writer.encode_last_yuv(timestamp_ms),
            #[cfg(target_os = "linux")]
            Self::Hardware(writer) => writer.repeat_frame(timestamp_ms),
        }
    }

    fn finish(self, end_timestamp_ms: u64) -> Result<H264Mp4Info, H264Mp4Error> {
        match self {
            Self::Software(writer) => writer.finish(end_timestamp_ms),
            #[cfg(target_os = "linux")]
            Self::Hardware(writer) => writer.finish(end_timestamp_ms),
        }
    }
}

enum CaptureRecorder {
    Direct(DirectRecorder),
    /// The source and its dropped-frame count before encoding began. Frames
    /// discarded while the user selected a Region are not dropped frames.
    #[cfg(target_os = "linux")]
    Portal(crate::PortalVideoSource, u64),
}

impl CaptureRecorder {
    fn warning(&self) -> Option<String> {
        match self {
            Self::Direct(_) => None,
            #[cfg(target_os = "linux")]
            Self::Portal(source, _) => source.warning(),
        }
    }

    fn is_portal(&self) -> bool {
        match self {
            Self::Direct(_) => false,
            #[cfg(target_os = "linux")]
            Self::Portal(..) => true,
        }
    }

    fn stop(self) -> XcapRecordingResult<u64> {
        match self {
            Self::Direct(recorder) => recorder
                .stop()
                .map(|()| 0)
                .map_err(|error| XcapRecordingError::Capture(error.to_string())),
            #[cfg(target_os = "linux")]
            Self::Portal(mut source, dropped_before) => {
                source.finish().map_err(XcapRecordingError::Capture)?;
                if let Some(problem) = source.warning() {
                    return Err(XcapRecordingError::Capture(problem));
                }
                Ok(source.dropped_frames().saturating_sub(dropped_before))
            }
        }
    }
}

struct RecordingInput {
    recorder: CaptureRecorder,
    receiver: Receiver<Frame>,
    first_image: RgbaImage,
    transform: FrameTransform,
    bgra: bool,
    #[cfg(target_os = "windows")]
    hardware: Option<crate::windows_hw::HardwareEncoder>,
}

pub struct XcapRecordingSegment {
    recorder: Option<CaptureRecorder>,
    stop_requested: Arc<AtomicBool>,
    capture_worker: Option<thread::JoinHandle<()>>,
    encoder_worker: Option<thread::JoinHandle<XcapRecordingResult<WorkerOutcome>>>,
    output_path: PathBuf,
    width: u32,
    height: u32,
    warning: Arc<Mutex<Option<String>>>,
    /// Why the segment records below the requested frame rate, if it does.
    frame_rate_notice: Option<String>,
    system_audio: Option<AudioSegment>,
    microphone: Option<AudioSegment>,
    portal_region: Option<PortalRegionSelection>,
}

impl XcapRecordingSegment {
    pub fn start(
        options: &RecordingOptions,
        output_path: &Path,
        display: &DisplayDescriptor,
    ) -> XcapRecordingResult<Self> {
        options
            .validate()
            .map_err(|error| XcapRecordingError::Worker(error.to_owned()))?;
        if options.target.is_portal() {
            return Err(XcapRecordingError::InvalidTarget);
        }
        if (options.show_cursor || options.highlight_clicks) && !pointer_features_available() {
            return Err(XcapRecordingError::PointerUnavailable);
        }
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)?;
        }

        #[cfg(target_os = "windows")]
        let source = source_rect(options, display)?;
        #[cfg(target_os = "windows")]
        let (recorder, receiver) =
            crate::windows_wgc::WgcRecorder::start(&display.id, options.frames_per_second)?;
        #[cfg(not(target_os = "windows"))]
        let monitor = find_monitor(&display.id)?;
        #[cfg(not(target_os = "windows"))]
        let source = source_rect(options, display)?;
        #[cfg(not(target_os = "windows"))]
        let (recorder, receiver) = crate::x11_recorder::LinuxRecorder::start(
            &monitor,
            &display.id,
            options.frames_per_second,
        )
        .map_err(|error| XcapRecordingError::Capture(error.to_string()))?;
        let first = match receiver.recv_timeout(FIRST_FRAME_TIMEOUT) {
            Ok(frame) => frame,
            Err(_) => {
                drop(receiver);
                let _ = recorder.stop();
                return Err(XcapRecordingError::FirstFrameUnavailable);
            }
        };
        let first_image = match frame_image(first) {
            Ok(image) => image,
            Err(error) => {
                drop(receiver);
                let _ = recorder.stop();
                return Err(error);
            }
        };
        // Region targets are selected in overlay/CSS DIPs. Display/window
        // geometry stays in the backend's native units (physical on Windows).
        let (map_width, map_height) = match &options.target {
            RecordingTarget::Region { .. } => {
                let (width, height) = display.overlay_size();
                (
                    width.round().max(1.0) as u32,
                    height.round().max(1.0) as u32,
                )
            }
            _ => (display.width.max(1), display.height.max(1)),
        };
        let frame_rect = FrameRect::from_logical(
            source,
            map_width,
            map_height,
            first_image.width(),
            first_image.height(),
        );
        let Some(frame_rect) = frame_rect else {
            drop(receiver);
            let _ = recorder.stop();
            return Err(XcapRecordingError::InvalidTarget);
        };
        let transform = FrameTransform::new(
            frame_rect,
            options.max_resolution,
            first_image.width(),
            first_image.height(),
        );
        let Some(transform) = transform else {
            drop(receiver);
            let _ = recorder.stop();
            return Err(XcapRecordingError::InvalidTarget);
        };
        #[cfg(not(target_os = "windows"))]
        if frame_rect.width < first_image.width() || frame_rect.height < first_image.height() {
            recorder.crop_to(frame_rect);
        }
        #[cfg(target_os = "windows")]
        let bgra = true;
        #[cfg(not(target_os = "windows"))]
        let bgra = recorder.is_bgra();
        let (width, height) = transform.dimensions();
        let source_is_overlay_space = matches!(options.target, RecordingTarget::Region { .. });
        let pointer_overlay = (options.show_cursor || options.highlight_clicks).then(|| {
            PointerOverlay::new(
                PointerLayout::for_capture(
                    PointerCaptureSpace {
                        display_x: display.x,
                        display_y: display.y,
                        scale_factor: display.scale_factor,
                        physical_display_geometry: DisplayDescriptor::reports_physical_geometry(),
                        source,
                        source_is_overlay_space,
                    },
                    width,
                    height,
                ),
                options.show_cursor,
                options.highlight_clicks,
            )
        });
        #[cfg(target_os = "windows")]
        let hardware = crate::windows_hw::HardwareEncoder::create(
            &recorder,
            &first_image,
            frame_rect,
            (width, height),
            options.frames_per_second,
            recording_bitrate(width, height, options.frames_per_second),
            output_path,
            pointer_overlay.is_some(),
        );
        Self::encode(
            options,
            output_path,
            RecordingInput {
                recorder: CaptureRecorder::Direct(recorder),
                receiver,
                first_image,
                transform,
                bgra,
                #[cfg(target_os = "windows")]
                hardware,
            },
            pointer_overlay,
        )
    }

    /// Records only the portal-selected display/window. Cursor pixels come from the
    /// granted stream; no pointer polling, monitor enumeration or fallback.
    /// A Region crops a display stream: without a stored selection, the first
    /// granted frame goes to `select_region` (one consent, exact stream pixels).
    #[cfg(target_os = "linux")]
    pub fn start_portal(
        options: &RecordingOptions,
        output_path: &Path,
        cancelled: &dyn Fn() -> bool,
        select_region: Option<&PortalRegionSelector<'_>>,
    ) -> XcapRecordingResult<Self> {
        options
            .validate()
            .map_err(|error| XcapRecordingError::Worker(error.to_owned()))?;
        if !options.target.is_portal() {
            return Err(XcapRecordingError::InvalidTarget);
        }
        let (source, receiver) = crate::PortalVideoSource::start_recording(
            &options.target,
            options.show_cursor,
            options.frames_per_second,
            cancelled,
        )
        .map_err(|error| match error {
            crate::PortalVideoError::Cancelled => XcapRecordingError::PortalCancelled,
            crate::PortalVideoError::Failed(error) => XcapRecordingError::Capture(error),
        })?;
        let deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
        let mut first_image = loop {
            if cancelled() {
                return Err(XcapRecordingError::PortalCancelled);
            }
            if Instant::now() >= deadline {
                return Err(XcapRecordingError::FirstFrameUnavailable);
            }
            match receiver.recv_timeout(CONTROL_POLL_INTERVAL) {
                Ok(frame) => break frame_image(frame)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(XcapRecordingError::Capture(
                        source.warning().unwrap_or_else(|| {
                            "The portal video stream ended before its first frame.".into()
                        }),
                    ));
                }
            }
        };
        let bgra = source.is_bgra();
        let (receiver, region) = match &options.target {
            RecordingTarget::PortalRegion {
                selection: Some(selection),
            } => (receiver, Some(*selection)),
            RecordingTarget::PortalRegion { selection: None } => {
                let select = select_region.ok_or_else(|| {
                    XcapRecordingError::Worker("Region recording requires a selection".into())
                })?;
                let preview_rgba = if bgra {
                    let mut raw = first_image.as_raw().clone();
                    for px in raw.chunks_exact_mut(4) {
                        px.swap(0, 2);
                        px[3] = 255;
                    }
                    Some(
                        RgbaImage::from_raw(first_image.width(), first_image.height(), raw)
                            .ok_or(XcapRecordingError::FirstFrameUnavailable)?,
                    )
                } else if !first_image.as_raw().chunks_exact(4).all(|px| px[3] == 255) {
                    // `RGBx` frames skip padding-byte alpha fill during recording;
                    // repair alpha on the one-time selection preview if needed.
                    let mut raw = first_image.as_raw().clone();
                    for px in raw.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                    Some(
                        RgbaImage::from_raw(first_image.width(), first_image.height(), raw)
                            .ok_or(XcapRecordingError::FirstFrameUnavailable)?,
                    )
                } else {
                    None
                };
                let (chosen, receiver, latest) = select_while_draining(
                    receiver,
                    preview_rgba.as_ref().unwrap_or(&first_image),
                    select,
                )?;
                let Some(rect) = chosen else {
                    return Err(XcapRecordingError::PortalCancelled);
                };
                if cancelled() {
                    return Err(XcapRecordingError::PortalCancelled);
                }
                let selection = PortalRegionSelection {
                    rect,
                    frame_width: first_image.width(),
                    frame_height: first_image.height(),
                };
                if !selection.is_valid() {
                    return Err(XcapRecordingError::InvalidTarget);
                }
                // Encode from a frame taken after the selector closed: prefer a
                // fresh one, else the newest frame drained during selection.
                let after = match receiver.recv_timeout(POST_SELECTION_FRAME_WAIT) {
                    Ok(frame) => Some(frame),
                    Err(RecvTimeoutError::Timeout) => latest,
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(XcapRecordingError::Capture(
                            source.warning().unwrap_or_else(|| {
                                "The portal video stream ended during region selection.".into()
                            }),
                        ));
                    }
                };
                if let Some(frame) = after {
                    first_image = frame_image(frame)?;
                }
                (receiver, Some(selection))
            }
            _ => (receiver, None),
        };
        let source_rect = portal_source_rect(region, first_image.width(), first_image.height())
            .ok_or(XcapRecordingError::InvalidTarget)?;
        let transform = FrameTransform::new(
            source_rect,
            options.max_resolution,
            first_image.width(),
            first_image.height(),
        )
        .ok_or(XcapRecordingError::InvalidTarget)?;
        if region.is_some() {
            source.crop_to(first_image.width(), first_image.height(), source_rect);
        }
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let dropped_before = source.dropped_frames();
        let mut segment = Self::encode(
            options,
            output_path,
            RecordingInput {
                recorder: CaptureRecorder::Portal(source, dropped_before),
                receiver,
                first_image,
                transform,
                bgra,
            },
            None,
        )?;
        segment.portal_region = region;
        Ok(segment)
    }

    /// The Region selection this portal segment crops, to persist for later
    /// segments. `None` for every other target.
    pub const fn portal_region_selection(&self) -> Option<PortalRegionSelection> {
        self.portal_region
    }

    fn encode(
        options: &RecordingOptions,
        output_path: &Path,
        input: RecordingInput,
        pointer_overlay: Option<PointerOverlay>,
    ) -> XcapRecordingResult<Self> {
        let RecordingInput {
            recorder,
            receiver,
            first_image,
            transform,
            bgra,
            #[cfg(target_os = "windows")]
            hardware,
        } = input;
        let (width, height) = transform.dimensions();
        #[cfg(target_os = "windows")]
        let hardware = hardware.map(|encoder| VideoEncoder::Hardware(Box::new(encoder)));
        #[cfg(not(target_os = "windows"))]
        let hardware = None;
        let (encoder, frame_rate) = match hardware {
            Some(encoder) => (encoder, options.frames_per_second),
            None => {
                match VideoWriter::create(output_path, width, height, options.frames_per_second) {
                    Ok((writer, frame_rate)) => {
                        (VideoEncoder::Software(Box::new(writer)), frame_rate)
                    }
                    Err(error) => {
                        drop(receiver);
                        let _ = recorder.stop();
                        return Err(error);
                    }
                }
            }
        };
        // Say why a fast display records at 60 instead of dropping frames.
        let frame_rate_notice = (frame_rate < options.frames_per_second).then(|| {
            format!(
                "Recording at {frame_rate} FPS: no hardware video encoder is available for {} FPS.",
                options.frames_per_second
            )
        });
        // The hardware encoder already holds the first frame on the GPU.
        let first_image = matches!(encoder, VideoEncoder::Software(_)).then_some(first_image);
        let output_path = output_path.to_path_buf();
        let stop_requested = Arc::new(AtomicBool::new(false));
        let warning = Arc::new(Mutex::new(None));
        let latest_frame = Arc::new(Mutex::new(first_image));
        let dropped_frames = Arc::new(AtomicU64::new(0));
        let stop_on_disconnect = recorder.is_portal();
        // The portal stream is negotiated at no more than the recording rate.
        let source_matches_frame_rate = recorder.is_portal();
        let capture_worker = if matches!(encoder, VideoEncoder::Software(_)) {
            let stop_requested = stop_requested.clone();
            let warning = warning.clone();
            let latest_frame = latest_frame.clone();
            let dropped_frames = dropped_frames.clone();
            match thread::Builder::new()
                .name("captures-xcap-frame-receiver".to_owned())
                .spawn(move || {
                    receive_frames(
                        receiver,
                        &latest_frame,
                        &dropped_frames,
                        &stop_requested,
                        &warning,
                        stop_on_disconnect,
                        source_matches_frame_rate,
                    );
                }) {
                Ok(worker) => Some(worker),
                Err(error) => {
                    let _ = recorder.stop();
                    let _ = fs::remove_file(&output_path);
                    return Err(XcapRecordingError::Worker(error.to_string()));
                }
            }
        } else {
            drop(receiver);
            None
        };
        let video_started_at = Instant::now();
        // The X11 reader grabs each frame shortly before the encoder takes it.
        #[cfg(target_os = "linux")]
        if let CaptureRecorder::Direct(direct) = &recorder {
            direct.follow_encoder(
                video_started_at,
                Duration::from_secs_f64(1.0 / f64::from(frame_rate)),
            );
        }
        let encoder_worker = {
            let encoder_stop = stop_requested.clone();
            let latest_frame = latest_frame.clone();
            let dropped_frames = dropped_frames.clone();
            match thread::Builder::new()
                .name("captures-xcap-encoder".to_owned())
                .spawn(move || match encoder {
                    VideoEncoder::Software(writer) => record_frames(
                        &latest_frame,
                        EncoderContext {
                            transform,
                            frame_rate,
                            writer: *writer,
                            started_at: video_started_at,
                            pointer_overlay,
                            bgra,
                        },
                        &dropped_frames,
                        &encoder_stop,
                    ),
                    #[cfg(target_os = "windows")]
                    VideoEncoder::Hardware(encoder) => crate::windows_hw::record_frames(
                        *encoder,
                        frame_rate,
                        video_started_at,
                        pointer_overlay,
                        &encoder_stop,
                    ),
                }) {
                Ok(worker) => worker,
                Err(error) => {
                    let _ = recorder.stop();
                    stop_requested.store(true, Ordering::Release);
                    if let Some(worker) = capture_worker {
                        let _ = worker.join();
                    }
                    let _ = fs::remove_file(&output_path);
                    return Err(XcapRecordingError::Worker(error.to_string()));
                }
            }
        };
        let mut system_audio = None;
        if options.audio.capture_system_audio {
            let path = system_audio_path(&output_path);
            match AudioSegment::start_system(&path, video_started_at) {
                Ok(segment) => system_audio = Some(segment),
                Err(error) => {
                    let _ = recorder.stop();
                    stop_requested.store(true, Ordering::Release);
                    encoder_worker.thread().unpark();
                    if let Some(worker) = capture_worker {
                        let _ = worker.join();
                    }
                    let _ = encoder_worker.join();
                    let _ = fs::remove_file(&output_path);
                    return Err(error);
                }
            }
        }
        let mut microphone = None;
        if !options.audio.microphone_muted
            && let Some(device_id) = options.audio.microphone_device_id.as_deref()
        {
            let path = microphone_path(&output_path);
            match AudioSegment::start_microphone(device_id, &path, video_started_at) {
                Ok(segment) => microphone = Some(segment),
                Err(error) => {
                    let _ = recorder.stop();
                    stop_requested.store(true, Ordering::Release);
                    encoder_worker.thread().unpark();
                    if let Some(worker) = capture_worker {
                        let _ = worker.join();
                    }
                    let _ = encoder_worker.join();
                    if let Some(system_audio) = system_audio {
                        let _ = system_audio.discard();
                    }
                    let _ = fs::remove_file(&output_path);
                    return Err(error);
                }
            }
        }

        Ok(Self {
            recorder: Some(recorder),
            stop_requested,
            capture_worker,
            encoder_worker: Some(encoder_worker),
            output_path,
            width,
            height,
            warning,
            frame_rate_notice,
            system_audio,
            microphone,
            portal_region: None,
        })
    }

    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn stop(mut self) -> XcapRecordingResult<RecordingSegmentInfo> {
        self.stop_requested.store(true, Ordering::Release);
        self.wake_encoder();
        let system_audio_result = self.system_audio.take().map(AudioSegment::stop).transpose();
        let microphone_result = self.microphone.take().map(AudioSegment::stop).transpose();
        // Join workers before closing the capture recorder so Windows' hardware
        // encoder finishes draining on the shared WinRT/D3D11 device before
        // `WgcRecorder::stop` closes it.
        let capture_result = self.join_capture_worker();
        let encoder_result = self.join_encoder_worker();
        let recorder_result = self.recorder.take().map(CaptureRecorder::stop).transpose();
        capture_result?;
        let outcome = encoder_result?;
        let source_dropped = recorder_result?.unwrap_or_default();
        let system_audio = system_audio_result?;
        let microphone = microphone_result?;
        let size_bytes = fs::metadata(&self.output_path)?.len();
        Ok(RecordingSegmentInfo {
            path: self.output_path.clone(),
            system_audio_path: system_audio.as_ref().and_then(|audio| audio.path.clone()),
            system_audio_offset_ms: system_audio.as_ref().map_or(0, |audio| audio.offset_ms),
            system_audio_warning: system_audio.and_then(|audio| audio.warning),
            microphone_path: microphone.as_ref().and_then(|audio| audio.path.clone()),
            microphone_offset_ms: microphone.as_ref().map_or(0, |audio| audio.offset_ms),
            microphone_warning: microphone.and_then(|audio| audio.warning),
            width: self.width,
            height: self.height,
            duration_ms: outcome.duration_ms,
            size_bytes,
            dropped_frames: outcome.dropped_frames.saturating_add(source_dropped),
        })
    }

    pub fn discard(mut self) -> XcapRecordingResult<()> {
        self.abort();
        match fs::remove_file(&self.output_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn abort(&mut self) {
        self.stop_requested.store(true, Ordering::Release);
        self.wake_encoder();
        if let Some(system_audio) = self.system_audio.take() {
            let _ = system_audio.discard();
        }
        if let Some(microphone) = self.microphone.take() {
            let _ = microphone.discard();
        }
        let _ = self.capture_worker.take().map(thread::JoinHandle::join);
        let _ = self.encoder_worker.take().map(thread::JoinHandle::join);
        if let Some(recorder) = self.recorder.take() {
            let _ = recorder.stop();
        }
    }

    pub fn warning(&self) -> Option<String> {
        self.recorder
            .as_ref()
            .and_then(CaptureRecorder::warning)
            .or_else(|| self.warning.lock().clone())
            .or_else(|| self.system_audio.as_ref().and_then(AudioSegment::warning))
            .or_else(|| self.microphone.as_ref().and_then(AudioSegment::warning))
            .or_else(|| self.frame_rate_notice.clone())
    }

    /// Fatal loss of a granted video source, distinct from device warnings.
    pub fn source_failure(&self) -> Option<String> {
        let recorder = self
            .recorder
            .as_ref()
            .filter(|recorder| recorder.is_portal())?;
        recorder.warning().or_else(|| {
            if self.stop_requested.load(Ordering::Acquire) {
                self.warning.lock().clone()
            } else {
                None
            }
        })
    }

    pub fn microphone_level(&self) -> f32 {
        self.microphone.as_ref().map_or(0.0, AudioSegment::level)
    }

    pub fn microphone_draft_info(&self) -> Option<(PathBuf, i64)> {
        self.microphone.as_ref().map(AudioSegment::draft_info)
    }

    pub fn system_audio_draft_info(&self) -> Option<(PathBuf, i64)> {
        self.system_audio.as_ref().map(AudioSegment::draft_info)
    }

    fn join_capture_worker(&mut self) -> XcapRecordingResult<()> {
        let Some(worker) = self.capture_worker.take() else {
            return Ok(());
        };
        worker
            .join()
            .map_err(|_| XcapRecordingError::Worker("frame receiver worker panicked".to_owned()))
    }

    /// The encoder parks between frames; wake it to see `stop_requested`.
    fn wake_encoder(&self) {
        if let Some(worker) = &self.encoder_worker {
            worker.thread().unpark();
        }
    }

    fn join_encoder_worker(&mut self) -> XcapRecordingResult<WorkerOutcome> {
        self.encoder_worker
            .take()
            .ok_or_else(|| XcapRecordingError::Worker("encoder worker was missing".to_owned()))?
            .join()
            .map_err(|_| XcapRecordingError::Worker("encoder worker panicked".to_owned()))?
    }
}

impl Drop for XcapRecordingSegment {
    fn drop(&mut self) {
        self.abort();
    }
}

fn receive_frames(
    receiver: Receiver<Frame>,
    latest_frame: &Mutex<Option<RgbaImage>>,
    dropped_frames: &AtomicU64,
    stop_requested: &AtomicBool,
    warning: &Mutex<Option<String>>,
    stop_on_disconnect: bool,
    source_matches_frame_rate: bool,
) {
    while !stop_requested.load(Ordering::Acquire) {
        match receiver.recv_timeout(RECEIVER_POLL_INTERVAL) {
            Ok(frame) => match frame_image(frame) {
                Ok(image) => {
                    // A frame the encoder never took is lost only when the portal
                    // stream, negotiated at the recording rate, replaces it.
                    // Windows Graphics Capture delivers as fast as the display
                    // allows and the X11 reader times its grabs to the encoder,
                    // so there the encoder just uses the newest frame each tick;
                    // its own late ticks are counted in `record_frames`.
                    let replaced = latest_frame.lock().replace(image);
                    if let Some(old) = replaced {
                        if source_matches_frame_rate {
                            dropped_frames.fetch_add(1, Ordering::Relaxed);
                        }
                        recycle(old);
                    }
                }
                Err(error) => set_warning_once(warning, error.to_string()),
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                set_warning_once(
                    warning,
                    "The screen capture stream stopped unexpectedly.".to_owned(),
                );
                if stop_on_disconnect {
                    stop_requested.store(true, Ordering::Release);
                }
                break;
            }
        }
    }
}

fn record_frames(
    latest_frame: &Mutex<Option<RgbaImage>>,
    context: EncoderContext,
    dropped_frames: &AtomicU64,
    stop_requested: &AtomicBool,
) -> XcapRecordingResult<WorkerOutcome> {
    let EncoderContext {
        mut transform,
        frame_rate,
        mut writer,
        started_at,
        mut pointer_overlay,
        bgra,
    } = context;
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(frame_rate));
    let _high_res_timer = HighResTimerGuard::new();
    let first_image = latest_frame
        .lock()
        .take()
        .ok_or(XcapRecordingError::FirstFrameUnavailable)?;
    let mut last_image: Option<RgbaImage> = None;
    let mut overlay_patch = OverlayPatch::default();
    let mut skipped_frames = 0_u64;
    let pointer_source = pointer_overlay.as_ref().map(|_| PointerSource::new());
    let mut last_encoded_ms = 0_u64;
    let mut last_overlay = {
        let (rgba, stride) = transform
            .rgba_mut(&mut last_image, Some(first_image), recycle)
            .ok_or(XcapRecordingError::FirstFrameUnavailable)?;
        encode_frame(
            &mut writer,
            rgba,
            stride,
            bgra,
            0,
            &mut last_encoded_ms,
            &mut pointer_overlay,
            pointer_source.as_ref(),
            &mut overlay_patch,
            Instant::now(),
            None,
        )?
    };
    let mut next_frame_at = started_at + frame_interval;

    while !stop_requested.load(Ordering::Acquire) {
        if Instant::now() < next_frame_at {
            wait_for_frame(next_frame_at);
            continue;
        }

        // Take the frame and release the lock before converting it, so the
        // receiver can store the next frame meanwhile.
        let image = latest_frame.lock().take();
        let has_new_image = image.is_some();
        let elapsed_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        if let Some((rgba, stride)) = transform.rgba_mut(&mut last_image, image, recycle) {
            last_overlay = encode_frame(
                &mut writer,
                rgba,
                stride,
                bgra,
                elapsed_ms,
                &mut last_encoded_ms,
                &mut pointer_overlay,
                pointer_source.as_ref(),
                &mut overlay_patch,
                Instant::now(),
                (!has_new_image).then_some(&last_overlay),
            )?;
        }

        next_frame_at += frame_interval;
        skipped_frames = skipped_frames.saturating_add(skip_ended_ticks(
            &mut next_frame_at,
            frame_interval,
            Instant::now(),
        ));
    }

    if let Some(image) = last_image {
        recycle(image);
    }

    let duration_ms = u64::try_from(started_at.elapsed().as_millis())
        .unwrap_or(u64::MAX)
        .max(1);
    let info = writer.finish(duration_ms)?;
    Ok(WorkerOutcome {
        duration_ms: info.duration_ms,
        dropped_frames: dropped_frames
            .load(Ordering::Relaxed)
            .saturating_add(skipped_frames)
            .saturating_add(info.skipped_frames),
    })
}

/// Waits toward the frame due at `due`; the caller loops until it is due.
/// Stopping unparks the encoder, so a stop takes effect within `PARK_SLACK`.
/// Requests 1 ms timer resolution on Windows for the lifetime of an active
/// recording so 1 ms encoder waits and 60–240 FPS frame pacing do not stall on
/// the default 15.6 ms system clock tick.
#[cfg(target_os = "windows")]
pub(crate) struct HighResTimerGuard {
    active: bool,
}

#[cfg(target_os = "windows")]
impl HighResTimerGuard {
    pub(crate) fn new() -> Self {
        use windows_sys::Win32::Media::{TIMERR_NOERROR, timeBeginPeriod};
        // SAFETY: `timeBeginPeriod(1)` is thread-safe and paired with
        // `timeEndPeriod(1)` in `Drop` when it returns `TIMERR_NOERROR`.
        let active = unsafe { timeBeginPeriod(1) } == TIMERR_NOERROR;
        Self { active }
    }
}

#[cfg(target_os = "windows")]
impl Drop for HighResTimerGuard {
    fn drop(&mut self) {
        if self.active {
            use windows_sys::Win32::Media::timeEndPeriod;
            // SAFETY: Paired with the matching `timeBeginPeriod(1)` in `new`.
            unsafe {
                timeEndPeriod(1);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) struct HighResTimerGuard;

#[cfg(not(target_os = "windows"))]
impl HighResTimerGuard {
    pub(crate) fn new() -> Self {
        Self
    }
}

pub(crate) fn wait_for_frame(due: Instant) {
    let left = due.saturating_duration_since(Instant::now());
    if left > PARK_SLACK {
        thread::park_timeout(left - PARK_SLACK);
    } else {
        thread::sleep(left);
    }
}

/// After a frame encodes, moves `next` (the following tick) past the ticks
/// that ended meanwhile and returns how many were skipped. A tick that is
/// due but not over yet still encodes, a little late, instead of dropping:
/// an encoder slightly slower than the frame rate then loses only the
/// frames it cannot keep up with, not every other one.
pub(crate) fn skip_ended_ticks(next: &mut Instant, interval: Duration, now: Instant) -> u64 {
    let behind = now.saturating_duration_since(*next);
    let ended = u32::try_from(behind.as_nanos() / interval.as_nanos().max(1)).unwrap_or(u32::MAX);
    *next += interval * ended;
    u64::from(ended)
}

/// Snapshot of the overlay drawn into the most recently encoded frame, used to
/// detect unchanged ticks and skip re-running `rgb_to_i420`.
enum StaticOverlayState {
    None,
    Static {
        position: Option<(i32, i32)>,
        cursor: Option<Arc<captures_capture::CursorImage>>,
    },
    Animated,
}

impl PartialEq for StaticOverlayState {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::None, Self::None) | (Self::Animated, Self::Animated) => true,
            (
                Self::Static {
                    position: a_pos,
                    cursor: a_cur,
                },
                Self::Static {
                    position: b_pos,
                    cursor: b_cur,
                },
            ) => {
                a_pos == b_pos
                    && match (a_cur, b_cur) {
                        (None, None) => true,
                        (Some(a), Some(b)) => {
                            Arc::ptr_eq(a, b)
                                || (a.pixels.dimensions() == b.pixels.dimensions()
                                    && a.pixels.as_raw() == b.pixels.as_raw()
                                    && a.and_mask.as_ref().map(|m| m.as_raw())
                                        == b.and_mask.as_ref().map(|m| m.as_raw()))
                        }
                        _ => false,
                    }
            }
            _ => false,
        }
    }
}

/// Static-screen heartbeat interval for VFR software H.264 (`H264Mp4Writer`),
/// matching macOS `MediaWriter` and Windows `windows_hw` (4 FPS while still
/// instead of 60 redundant full-frame software encodes/sec).
const SOFTWARE_STATIC_HEARTBEAT_MS: u64 = 250;

#[allow(clippy::too_many_arguments)]
fn encode_frame(
    writer: &mut VideoWriter,
    rgba: &mut [u8],
    stride: usize,
    bgra: bool,
    elapsed_ms: u64,
    last_encoded_ms: &mut u64,
    overlay: &mut Option<PointerOverlay>,
    pointer: Option<&PointerSource>,
    patch: &mut OverlayPatch,
    now: Instant,
    previous_static: Option<&StaticOverlayState>,
) -> XcapRecordingResult<StaticOverlayState> {
    let Some(overlay) = overlay.as_mut() else {
        if previous_static == Some(&StaticOverlayState::None) {
            if !writer.is_software()
                || elapsed_ms.saturating_sub(*last_encoded_ms) >= SOFTWARE_STATIC_HEARTBEAT_MS
            {
                let _ = writer.repeat_last_frame(elapsed_ms)?;
                *last_encoded_ms = elapsed_ms;
            }
        } else {
            let _ = writer.encode_strided(rgba, stride, bgra, elapsed_ms)?;
            *last_encoded_ms = elapsed_ms;
        }
        return Ok(StaticOverlayState::None);
    };
    let sample = pointer.and_then(PointerSource::sample);
    let cursor = overlay
        .shows_cursor()
        .then(|| pointer.and_then(PointerSource::cursor_image))
        .flatten();
    let current_state = if overlay.has_active_clicks(sample, now) {
        StaticOverlayState::Animated
    } else if overlay.shows_cursor() {
        let position = overlay.map_sample(sample);
        StaticOverlayState::Static {
            position,
            cursor: cursor.clone(),
        }
    } else {
        StaticOverlayState::None
    };
    if current_state != StaticOverlayState::Animated && previous_static == Some(&current_state) {
        overlay.sync_buttons(sample);
        if !writer.is_software()
            || elapsed_ms.saturating_sub(*last_encoded_ms) >= SOFTWARE_STATIC_HEARTBEAT_MS
        {
            let _ = writer.repeat_last_frame(elapsed_ms)?;
            *last_encoded_ms = elapsed_ms;
        }
        return Ok(current_state);
    }
    overlay.draw_pixels_into(rgba, stride, bgra, sample, cursor.as_ref(), now, patch);
    let encoded = writer.encode_strided(rgba, stride, bgra, elapsed_ms);
    patch.restore_in_place(rgba);
    let _ = encoded?;
    *last_encoded_ms = elapsed_ms;
    Ok(current_state)
}

/// Runs the blocking Region selection while a worker keeps receiving frames, so
/// the bounded stream never backs up. Returns the choice, the receiver and the
/// newest frame that arrived meanwhile.
#[cfg(any(target_os = "linux", test))]
fn select_while_draining(
    receiver: Receiver<Frame>,
    first_image: &RgbaImage,
    select: &PortalRegionSelector<'_>,
) -> XcapRecordingResult<(Option<CaptureRect>, Receiver<Frame>, Option<Frame>)> {
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let drain = thread::Builder::new()
            .name("captures-portal-region-drain".to_owned())
            .spawn_scoped(scope, || {
                let mut latest: Option<Frame> = None;
                while !done.load(Ordering::Acquire) {
                    match receiver.recv_timeout(CONTROL_POLL_INTERVAL) {
                        Ok(frame) => {
                            if let Some(old) = latest.replace(frame) {
                                #[cfg(target_os = "linux")]
                                crate::portal::recycle(old.raw);
                                #[cfg(not(target_os = "linux"))]
                                drop(old);
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                (receiver, latest)
            })
            .map_err(|error| XcapRecordingError::Worker(error.to_string()))?;
        let chosen = select(first_image);
        done.store(true, Ordering::Release);
        let (receiver, latest) = drain.join().map_err(|_| {
            XcapRecordingError::Worker("region selection frame worker panicked".to_owned())
        })?;
        Ok((chosen, receiver, latest))
    })
}

/// The portal frame area to encode: the whole frame, or a Region selection
/// mapped from the frame size it was chosen on onto this stream's size.
#[cfg(any(target_os = "linux", test))]
fn portal_source_rect(
    region: Option<PortalRegionSelection>,
    width: u32,
    height: u32,
) -> Option<FrameRect> {
    match region {
        None => Some(FrameRect {
            x: 0,
            y: 0,
            width,
            height,
        }),
        Some(selection) if selection.is_valid() => FrameRect::from_logical(
            selection.rect,
            selection.frame_width,
            selection.frame_height,
            width,
            height,
        ),
        Some(_) => None,
    }
}

#[cfg(not(target_os = "windows"))]
fn find_monitor(display_id: &str) -> XcapRecordingResult<Monitor> {
    Monitor::all()
        .map_err(|error| XcapRecordingError::Capture(error.to_string()))?
        .into_iter()
        .find(|monitor| {
            monitor
                .id()
                .map(|id| id.to_string() == display_id)
                .unwrap_or(false)
        })
        .ok_or(XcapRecordingError::TargetUnavailable)
}

fn source_rect(
    options: &RecordingOptions,
    display: &DisplayDescriptor,
) -> XcapRecordingResult<CaptureRect> {
    match &options.target {
        RecordingTarget::Display { display_id } if display_id == &display.id => Ok(CaptureRect {
            x: 0,
            y: 0,
            width: display.width,
            height: display.height,
        }),
        RecordingTarget::Region { display_id, rect } if display_id == &display.id => Ok(*rect),
        RecordingTarget::Window { window_id } => {
            let window = XcapBackend
                .windows()
                .map_err(|error| XcapRecordingError::Capture(error.to_string()))?
                .into_iter()
                .find(|window| &window.id == window_id)
                .ok_or(XcapRecordingError::TargetUnavailable)?;
            window_rect(&window, display)
        }
        _ => Err(XcapRecordingError::InvalidTarget),
    }
}

fn window_rect(
    window: &WindowDescriptor,
    display: &DisplayDescriptor,
) -> XcapRecordingResult<CaptureRect> {
    let x = window.x.saturating_sub(display.x);
    let y = window.y.saturating_sub(display.y);
    if x < 0 || y < 0 {
        return Err(XcapRecordingError::InvalidTarget);
    }
    Ok(CaptureRect {
        x,
        y,
        width: window.width,
        height: window.height,
    })
}

/// Hands pixels the encoder no longer needs back to the frame reader.
fn recycle(image: RgbaImage) {
    #[cfg(target_os = "windows")]
    crate::windows_wgc::recycle(image.into_raw());
    #[cfg(target_os = "linux")]
    crate::portal::recycle(image.into_raw());
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    drop(image);
}

fn frame_image(frame: Frame) -> XcapRecordingResult<RgbaImage> {
    RgbaImage::from_raw(frame.width, frame.height, frame.raw)
        .ok_or(XcapRecordingError::FirstFrameUnavailable)
}

/// 120 Mbps, the top of H.264 level 5.1's Main profile is 240 Mbps.
const MAX_RECORDING_BITRATE: u64 = 120_000_000;

fn recording_bitrate(width: u32, height: u32, frame_rate: u16) -> u32 {
    // 12% bits-per-pixel. Compress exports on Windows/Linux must stay at or
    // below this (see `openh264_bitrate`) or Highest can enlarge the file.
    // The cap fits 4K at 120 FPS (119 Mbps) at that density; above it, such
    // as 4K at 240 FPS, frames share the cap: they also change less.
    let estimated = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(u64::from(frame_rate))
        .saturating_mul(12)
        / 100;
    u32::try_from(estimated.clamp(1_000_000, MAX_RECORDING_BITRATE)).unwrap_or(u32::MAX)
}

fn set_warning_once(warning: &Mutex<Option<String>>, message: String) {
    let mut warning = warning.lock();
    if warning.is_none() {
        *warning = Some(message);
    }
}

fn system_audio_path(output_path: &Path) -> PathBuf {
    companion_audio_path(output_path, "system")
}

fn microphone_path(output_path: &Path) -> PathBuf {
    companion_audio_path(output_path, "mic")
}

fn companion_audio_path(output_path: &Path, suffix: &str) -> PathBuf {
    let stem = output_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("segment");
    output_path.with_file_name(format!("{stem}.{suffix}.wav"))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use captures_recording::{CaptureRect, MaxResolution, PortalRegionSelection};
    use image::{Rgba, RgbaImage};
    use parking_lot::Mutex;
    use xcap::Frame;

    use super::{
        FrameRect, FrameTransform, portal_source_rect, receive_frames, select_while_draining,
        skip_ended_ticks,
    };

    /// Each pixel encodes its own coordinates, so a shifted, transposed or
    /// unscaled crop cannot match.
    fn encoded(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            Rgba([
                (x % 251) as u8,
                (y % 241) as u8,
                (x / 251 + y / 241 * 8) as u8,
                255,
            ])
        })
    }

    fn pixel(rgb: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
        let offset = ((y * width + x) * 3) as usize;
        [rgb[offset], rgb[offset + 1], rgb[offset + 2]]
    }

    #[test]
    fn region_crops_exact_asymmetric_stream_pixels() {
        let frame = encoded(1_280, 900);
        let selection = PortalRegionSelection {
            rect: CaptureRect {
                x: 101,
                y: 37,
                width: 300,
                height: 200,
            },
            frame_width: 1_280,
            frame_height: 900,
        };
        let source = portal_source_rect(Some(selection), 1_280, 900).unwrap();
        assert_eq!(
            source,
            FrameRect {
                x: 101,
                y: 37,
                width: 300,
                height: 200,
            }
        );
        let mut transform =
            FrameTransform::new(source, MaxResolution::Original, 1_280, 900).unwrap();
        assert_eq!(transform.dimensions(), (300, 200));
        let rgb = transform.rgb(&frame);
        let expected = |x: u32, y: u32| {
            let [r, g, b, _] = frame.get_pixel(x, y).0;
            [r, g, b]
        };
        assert_eq!(pixel(&rgb, 300, 0, 0), expected(101, 37));
        assert_eq!(pixel(&rgb, 300, 299, 0), expected(400, 37));
        assert_eq!(pixel(&rgb, 300, 0, 199), expected(101, 236));
        assert_eq!(pixel(&rgb, 300, 299, 199), expected(400, 236));

        // Odd sizes are even-rounded by the encoder, keeping the top-left.
        let odd = PortalRegionSelection {
            rect: CaptureRect {
                x: 7,
                y: 5,
                width: 301,
                height: 199,
            },
            ..selection
        };
        let source = portal_source_rect(Some(odd), 1_280, 900).unwrap();
        let transform = FrameTransform::new(source, MaxResolution::Original, 1_280, 900).unwrap();
        assert_eq!(transform.dimensions(), (300, 198));
        assert_eq!(portal_source_rect(None, 1_280, 900).unwrap().width, 1_280);
    }

    #[test]
    fn resumed_region_maps_onto_a_differently_sized_stream() {
        let selection = PortalRegionSelection {
            rect: CaptureRect {
                x: 100,
                y: 120,
                width: 300,
                height: 200,
            },
            frame_width: 1_280,
            frame_height: 900,
        };
        // The same output now streams at 2x, then at an asymmetric size.
        assert_eq!(
            portal_source_rect(Some(selection), 2_560, 1_800).unwrap(),
            FrameRect {
                x: 200,
                y: 240,
                width: 600,
                height: 400,
            }
        );
        assert_eq!(
            portal_source_rect(Some(selection), 640, 1_800).unwrap(),
            FrameRect {
                x: 50,
                y: 240,
                width: 150,
                height: 400,
            }
        );
        let invalid = PortalRegionSelection {
            rect: CaptureRect {
                x: 1_200,
                ..selection.rect
            },
            ..selection
        };
        assert_eq!(portal_source_rect(Some(invalid), 1_280, 900), None);
    }

    #[test]
    fn selection_keeps_draining_the_bounded_stream_and_returns_its_newest_frame() {
        let (tx, rx) = mpsc::sync_channel(1);
        let first = encoded(64, 48);
        let (chosen, receiver, latest) = select_while_draining(rx, &first, &|image| {
            assert_eq!(image.dimensions(), (64, 48));
            // A blocked selector must not back up the one-slot stream.
            for index in 0..20_u8 {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                let mut frame = Some(Frame {
                    width: 1,
                    height: 1,
                    raw: vec![index, 0, 0, 255],
                });
                while let Some(pending) = frame.take() {
                    match tx.try_send(pending) {
                        Ok(()) => {}
                        Err(mpsc::TrySendError::Full(pending)) => {
                            assert!(std::time::Instant::now() < deadline, "stream backed up");
                            frame = Some(pending);
                            std::thread::sleep(std::time::Duration::from_millis(1));
                        }
                        Err(mpsc::TrySendError::Disconnected(_)) => panic!("receiver dropped"),
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            Some(CaptureRect {
                x: 1,
                y: 2,
                width: 3,
                height: 4,
            })
        })
        .unwrap();
        assert_eq!(chosen.unwrap().width, 3);
        assert_eq!(latest.unwrap().raw[0], 19);
        // The receiver is handed back for encoding.
        tx.send(Frame {
            width: 1,
            height: 1,
            raw: vec![99, 0, 0, 255],
        })
        .unwrap();
        assert_eq!(receiver.recv().unwrap().raw[0], 99);

        let (_tx, rx) = mpsc::sync_channel(1);
        let (chosen, _, latest) = select_while_draining(rx, &first, &|_| None).unwrap();
        assert!(chosen.is_none() && latest.is_none());
    }

    #[test]
    fn only_a_source_paced_to_the_recording_counts_replaced_frames_as_dropped() {
        for (source_matches_frame_rate, expected_dropped) in [(false, 0), (true, 2)] {
            let (tx, rx) = mpsc::channel();
            for index in 0..3_u8 {
                tx.send(Frame {
                    width: 1,
                    height: 1,
                    raw: vec![index, 0, 0, 255],
                })
                .unwrap();
            }
            drop(tx);
            let latest_frame = Mutex::new(None);
            let dropped_frames = AtomicU64::new(0);
            receive_frames(
                rx,
                &latest_frame,
                &dropped_frames,
                &AtomicBool::new(false),
                &Mutex::new(None),
                false,
                source_matches_frame_rate,
            );
            // Either way the encoder gets the newest frame.
            assert_eq!(latest_frame.lock().take().unwrap().get_pixel(0, 0).0[0], 2);
            assert_eq!(dropped_frames.load(Ordering::Relaxed), expected_dropped);
        }
    }

    #[test]
    fn only_ticks_that_ended_during_an_encode_are_dropped() {
        let interval = Duration::from_millis(10);
        let tick = Instant::now();
        // (time after the next tick when the encode finished, ticks dropped,
        // next tick to encode, in intervals after `tick`)
        for (finished_ms, dropped, next) in
            [(0, 0, 0), (3, 0, 0), (9, 0, 0), (10, 1, 1), (25, 2, 2)]
        {
            let mut next_tick = tick;
            let now = tick + Duration::from_millis(finished_ms);
            assert_eq!(
                skip_ended_ticks(&mut next_tick, interval, now),
                dropped,
                "{finished_ms} ms late"
            );
            assert_eq!(next_tick, tick + interval * next, "{finished_ms} ms late");
        }
        // An encode that finished early leaves the next tick alone.
        let mut next_tick = tick + interval;
        assert_eq!(skip_ended_ticks(&mut next_tick, interval, tick), 0);
        assert_eq!(next_tick, tick + interval);
    }
}
