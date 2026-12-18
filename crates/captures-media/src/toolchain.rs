use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{ChildStderr, Command, ExitStatus, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(any(target_os = "windows", target_os = "linux"))]
use captures_video::H264Mp4Writer;
use serde::Deserialize;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use thiserror::Error;

use crate::playback_audio::{
    AudioOutputFormat, AudioProducerControl, PreparedAudioOutput, read_audio_laps,
};
use crate::playback_loop::{DecoderProcess, LapGate, LapTiming, PlaybackProcesses, error_message};
use crate::{
    EditSpec, ExportEstimate, ExportFormat, ExportProgress, ExportSpec, ExportStage, MediaKind,
    MediaMetadata, QualityPreset, SizeBudgetError, calculate_size_budget, estimate_sample_windows,
    export::{MIN_AUDIO_BITRATE, MIN_VIDEO_BITRATE},
    extrapolate_sampled_size, sampled_export_spec,
};

#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

const PLAYBACK_MAX_WIDTH: u32 = 1_280;
const PLAYBACK_MAX_HEIGHT: u32 = 720;
const PLAYBACK_MAX_FRAMES_PER_SECOND: u16 = 30;
const PLAYBACK_SLOW_MAX_SOURCE_FPS: u16 = 120;
pub const MIN_PLAYBACK_RATE: f64 = 0.05;
pub const MAX_PLAYBACK_RATE: f64 = 2.0;
/// Audio plays pitch-preserved through `atempo` from 0.5× up to 2×; slower
/// rates stay video-only so frame-level slow motion starts cleanly without
/// stretched-audio artifacts or buffer lag.
pub const MIN_AUDIO_PLAYBACK_RATE: f64 = 0.5;
const PLAYBACK_POLL_INTERVAL: Duration = Duration::from_millis(10);
const PLAYBACK_MAX_DIAGNOSTIC_BYTES: usize = 64 * 1024;
/// zlib level for preview PNGs that are decoded at once and deleted.
const PREVIEW_PNG_COMPRESSION_LEVEL: u8 = 1;
const EXPORT_COMPARISON_SAMPLE_MS: u64 = 1_500;
const EXPORT_COMPARISON_FRAME_LEAD_MS: u64 = 1_000;
const EXPORT_COMPARISON_MAX_PNG_BYTES: u64 = 128 * 1024 * 1024;
const PREVIEW_MAX_RGBA_BYTES: u64 = 256 * 1024 * 1024;

/// One decoded silent-playback frame with a source-relative timestamp.
pub struct MediaPlaybackFrame {
    pub position_ms: u64,
    pixels: Vec<u8>,
}

impl MediaPlaybackFrame {
    #[must_use]
    pub fn into_pixels(self) -> Vec<u8> {
        self.pixels
    }
}

struct BufferedPlaybackFrame {
    frame: MediaPlaybackFrame,
    /// Milliseconds since playback began on the continuous (all-lap) timeline.
    timeline_ms: u64,
    present_at: Option<Instant>,
}

#[derive(Clone)]
enum PlaybackReaderEnd {
    Eof,
    Error(String),
}

#[derive(Clone)]
enum PlaybackTerminal {
    Eof,
    Cancelled,
    Error(String),
}

const MAX_PLAYBACK_SPARE: usize = 3;

#[derive(Default)]
struct PlaybackReaderState {
    frame: Option<BufferedPlaybackFrame>,
    end: Option<PlaybackReaderEnd>,
    spare: Vec<Vec<u8>>,
}

#[derive(Default)]
struct PlaybackShared {
    state: Mutex<PlaybackReaderState>,
    changed: Condvar,
    stop: AtomicBool,
}

/// One persistent FFmpeg raw-RGBA playback stream. Frames are paced against a
/// shared monotonic clock and only the latest pending frame is retained. With
/// Loop preview, the stream continues through every lap on one timeline: the
/// next lap's decoders are pre-spawned while the current lap plays, and the
/// audio output device and its clock keep running across the boundary.
pub struct MediaPlayback {
    width: u32,
    height: u32,
    frames_per_second: u16,
    playback_rate: f64,
    start_position_ms: u64,
    cancel: CancelToken,
    shared: Arc<PlaybackShared>,
    processes: Arc<PlaybackProcesses>,
    reader: Option<thread::JoinHandle<()>>,
    audio: Option<MediaPlaybackAudio>,
    terminal: Option<PlaybackTerminal>,
    closed: bool,
}

struct MediaPlaybackAudio {
    output: PreparedAudioOutput,
    reader: Option<thread::JoinHandle<()>>,
    closed: bool,
}

impl MediaPlayback {
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub const fn frames_per_second(&self) -> u16 {
        self.frames_per_second
    }

    #[must_use]
    pub const fn playback_rate(&self) -> f64 {
        self.playback_rate
    }

    #[must_use]
    pub const fn start_position_ms(&self) -> u64 {
        self.start_position_ms
    }

    #[must_use]
    pub const fn audio_enabled(&self) -> bool {
        self.audio.is_some()
    }

    /// Return a consumed RGBA frame buffer to the reader pool so steady-state
    /// playback reuses already-faulted pages instead of allocating 3.7 MB/frame.
    pub fn recycle_buffer(&self, buffer: Vec<u8>) {
        if let Ok(mut state) = self.shared.state.lock()
            && !self.shared.stop.load(Ordering::Acquire)
            && state.spare.len() < MAX_PLAYBACK_SPARE
        {
            state.spare.push(buffer);
        }
    }

    /// Cheap, cloneable handle for returning consumed RGBA playback buffers
    /// from UI or texture-drop callbacks without borrowing `MediaPlayback`.
    #[must_use]
    pub fn recycler(&self) -> PlaybackBufferRecycler {
        PlaybackBufferRecycler {
            shared: self.shared.clone(),
        }
    }
}

/// Cloneable handle that returns consumed playback frame buffers to their
/// `MediaPlayback` reader pool.
#[derive(Clone)]
pub struct PlaybackBufferRecycler {
    shared: Arc<PlaybackShared>,
}

impl PlaybackBufferRecycler {
    pub fn recycle(&self, buffer: Vec<u8>) {
        // A stopped playback reads no more frames; free the buffer instead.
        // Checked under the lock, which `finish` takes to empty the pool.
        if let Ok(mut state) = self.shared.state.lock()
            && !self.shared.stop.load(Ordering::Acquire)
            && state.spare.len() < MAX_PLAYBACK_SPARE
        {
            state.spare.push(buffer);
        }
    }
}

impl MediaPlayback {
    /// Return the next clock-paced frame, or `None` after the exclusive trim
    /// end. A lagging consumer skips stale pending frames instead of building a
    /// queue.
    pub fn next_frame(&mut self) -> Result<Option<MediaPlaybackFrame>, MediaToolError> {
        loop {
            if let Some(terminal) = self.terminal.clone() {
                return terminal_result(terminal);
            }
            if self.cancel.is_cancelled() {
                let _ = self.finish(true);
                self.terminal = Some(PlaybackTerminal::Cancelled);
                return Err(MediaToolError::Cancelled);
            }

            let mut state = self.shared.state.lock().map_err(|_| {
                MediaToolError::Process("playback frame buffer was poisoned".to_owned())
            })?;
            if let Some(audio) = self.audio.as_mut() {
                let ready = audio
                    .check_error()
                    .and_then(|()| audio.output.start_if_ready(state.frame.is_some()));
                let ready = match ready {
                    Ok(ready) => ready,
                    Err(error) => {
                        drop(state);
                        let _ = self.finish(true);
                        let error = error.to_string();
                        self.terminal = Some(PlaybackTerminal::Error(error.clone()));
                        return Err(MediaToolError::Process(error));
                    }
                };
                if state.frame.is_some() && !ready {
                    drop(
                        self.shared
                            .changed
                            .wait_timeout(state, PLAYBACK_POLL_INTERVAL)
                            .map_err(|_| {
                                MediaToolError::Process(
                                    "playback frame buffer was poisoned".to_owned(),
                                )
                            })?,
                    );
                    continue;
                }
            }
            if let Some(frame) = state.frame.as_ref() {
                let wait = if let Some(audio) = self.audio.as_ref() {
                    match audio.output.position_ms(0) {
                        Some(elapsed) if elapsed >= frame.timeline_ms => {
                            let frame = state.frame.take().expect("checked pending playback frame");
                            self.shared.changed.notify_all();
                            return Ok(Some(frame.frame));
                        }
                        Some(elapsed) => Duration::from_millis(frame.timeline_ms - elapsed)
                            .min(PLAYBACK_POLL_INTERVAL),
                        None => PLAYBACK_POLL_INTERVAL,
                    }
                } else if frame
                    .present_at
                    .is_some_and(|present_at| Instant::now() >= present_at)
                {
                    let frame = state.frame.take().expect("checked pending playback frame");
                    self.shared.changed.notify_all();
                    return Ok(Some(frame.frame));
                } else {
                    frame
                        .present_at
                        .map_or(PLAYBACK_POLL_INTERVAL, |present_at| {
                            present_at
                                .saturating_duration_since(Instant::now())
                                .min(PLAYBACK_POLL_INTERVAL)
                        })
                };
                // Sleep rather than wait on `changed`: Windows rounds a timed
                // wait up to its 15.6 ms timer tick, so each frame showed up
                // to a tick late, while `sleep` uses a high-resolution timer.
                // Nothing the reader signals can make this frame due sooner.
                drop(state);
                thread::sleep(wait);
                continue;
            }

            if let Some(end) = state.end.clone() {
                if self
                    .audio
                    .as_ref()
                    .is_some_and(|audio| !audio.output.drained())
                {
                    drop(
                        self.shared
                            .changed
                            .wait_timeout(state, PLAYBACK_POLL_INTERVAL)
                            .map_err(|_| {
                                MediaToolError::Process(
                                    "playback frame buffer was poisoned".to_owned(),
                                )
                            })?,
                    );
                    continue;
                }
                drop(state);
                return match end {
                    PlaybackReaderEnd::Eof => match self.finish(false) {
                        Ok(()) => {
                            self.terminal = Some(PlaybackTerminal::Eof);
                            Ok(None)
                        }
                        Err(MediaToolError::Cancelled) => {
                            self.terminal = Some(PlaybackTerminal::Cancelled);
                            Err(MediaToolError::Cancelled)
                        }
                        Err(error) => {
                            let error = error.to_string();
                            self.terminal = Some(PlaybackTerminal::Error(error.clone()));
                            Err(MediaToolError::Process(error))
                        }
                    },
                    PlaybackReaderEnd::Error(error) => {
                        let _ = self.finish(true);
                        self.terminal = Some(PlaybackTerminal::Error(error.clone()));
                        Err(MediaToolError::Process(error))
                    }
                };
            }

            drop(
                self.shared
                    .changed
                    .wait_timeout(state, PLAYBACK_POLL_INTERVAL)
                    .map_err(|_| {
                        MediaToolError::Process("playback frame buffer was poisoned".to_owned())
                    })?,
            );
        }
    }

    fn finish(&mut self, kill: bool) -> Result<(), MediaToolError> {
        if self.closed {
            return Ok(());
        }
        // Readers complete each lap's decoder themselves; teardown only stops
        // them, kills anything still running (a blocked or pre-spawned lap),
        // and joins.
        self.shared.stop.store(true, Ordering::Release);
        self.shared.changed.notify_all();
        self.processes.close();

        let mut result = Ok(());
        if let Some(audio) = self.audio.as_mut()
            && let Err(error) = audio.finish(kill)
        {
            result = Err(error);
        }
        if let Some(reader) = self.reader.take()
            && reader.join().is_err()
            && result.is_ok()
        {
            result = Err(MediaToolError::Process(
                "playback frame reader panicked".to_owned(),
            ));
        }
        // Nothing reads frames once playback has stopped, but a host keeps
        // the last shown frame, and with it a recycler that holds this pool,
        // for as long as the paused editor stays open: up to four full frames.
        if let Ok(mut state) = self.shared.state.lock() {
            state.frame = None;
            state.spare = Vec::new();
        }
        self.closed = true;
        result
    }
}

impl MediaPlaybackAudio {
    fn check_error(&mut self) -> Result<(), MediaToolError> {
        self.output.check_error()
    }

    fn finish(&mut self, kill: bool) -> Result<(), MediaToolError> {
        if self.closed {
            return Ok(());
        }
        self.output.stop();
        let mut result = Ok(());
        if let Some(reader) = self.reader.take()
            && reader.join().is_err()
        {
            result = Err(MediaToolError::Process(
                "audio playback reader panicked".to_owned(),
            ));
        }
        self.closed = true;
        if !kill && result.is_ok() {
            result = self.output.check_error();
        }
        result
    }
}

impl Drop for MediaPlaybackAudio {
    fn drop(&mut self) {
        let _ = self.finish(true);
    }
}

impl Drop for MediaPlayback {
    fn drop(&mut self) {
        let _ = self.finish(true);
    }
}

fn terminal_result(
    terminal: PlaybackTerminal,
) -> Result<Option<MediaPlaybackFrame>, MediaToolError> {
    match terminal {
        PlaybackTerminal::Eof => Ok(None),
        PlaybackTerminal::Cancelled => Err(MediaToolError::Cancelled),
        PlaybackTerminal::Error(error) => Err(MediaToolError::Process(error)),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProbeResult {
    pub metadata: MediaMetadata,
    pub has_audio: bool,
    pub audio_stream_count: usize,
    /// The video's frame rate, snapped to a display rate (see
    /// [`source_frame_rate`]); `None` when FFprobe reports none.
    pub frames_per_second: Option<u16>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportOutcome {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub attempts: u8,
}

/// Matching source-filtered and encoded PNG frames from one short export
/// sample. The generic media operation clamps the requested position into the
/// validated edit range and reports both positions explicitly.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncodedFrameComparison {
    pub requested_position_ms: u64,
    pub position_ms: u64,
    /// Source-relative seek requested of the encoded sample. Its decoded
    /// frame may still land on a neighboring timestamp at output cadence.
    pub after_seek_position_ms: u64,
    pub sample_start_ms: u64,
    pub sample_duration_ms: u64,
    pub attempts: u8,
    pub before_png: Vec<u8>,
    pub after_png: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordingSegmentInput {
    pub video_path: PathBuf,
    pub system_audio_path: Option<PathBuf>,
    pub system_audio_offset_ms: i64,
    pub microphone_path: Option<PathBuf>,
    pub microphone_offset_ms: i64,
    pub duration_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimelineSpriteSpec {
    pub duration_ms: u64,
    pub frame_count: u16,
    pub frame_width: u32,
    pub frame_height: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimelineRangeSpriteSpec {
    pub start_ms: u64,
    pub duration_ms: u64,
    pub frame_count: u16,
    pub frame_width: u32,
    pub frame_height: u32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RecordingAudioLayout {
    pub system_audio: bool,
    pub microphone_audio: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordingAssemblyKind {
    Video {
        capture_system_audio: bool,
    },
    Gif {
        frames_per_second: u16,
        max_width: u32,
        max_colors: u16,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordingAssemblyOutcome {
    pub probe: ProbeResult,
    pub has_microphone_audio: bool,
}

#[derive(Debug, Error)]
pub enum MediaToolError {
    #[error("the bundled {0} media tool is unavailable")]
    ToolUnavailable(&'static str),
    #[error("media processing was cancelled")]
    Cancelled,
    #[error("media processing failed: {0}")]
    Process(String),
    #[error("the requested maximum file size cannot be reached without trimming the recording")]
    UnattainableTarget,
    #[error("media metadata is incomplete")]
    IncompleteMetadata,
    #[error("the source does not contain independently editable system and microphone tracks")]
    SeparateAudioUnavailable,
    #[error("invalid edit request: {0}")]
    InvalidEdit(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl From<SizeBudgetError> for MediaToolError {
    fn from(_: SizeBudgetError) -> Self {
        Self::UnattainableTarget
    }
}

#[derive(Clone, Debug)]
pub struct MediaToolchain {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
}

impl MediaToolchain {
    pub fn new(ffmpeg: PathBuf, ffprobe: PathBuf) -> Self {
        Self { ffmpeg, ffprobe }
    }

    pub fn from_command_names() -> Self {
        Self::new(PathBuf::from("ffmpeg"), PathBuf::from("ffprobe"))
    }

    pub fn verify(&self) -> Result<(), MediaToolError> {
        verify_tool(&self.ffmpeg, "FFmpeg")?;
        verify_tool(&self.ffprobe, "ffprobe")
    }

    /// `verify`, but a pair that already passed in this process is not
    /// launched again. For checks that run before every recording; update
    /// health and imports use `verify`, which always runs the tools.
    pub fn verify_once(&self) -> Result<(), MediaToolError> {
        static VERIFIED: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());
        let pair = (self.ffmpeg.clone(), self.ffprobe.clone());
        let verified = || VERIFIED.lock().unwrap_or_else(|e| e.into_inner());
        if verified().contains(&pair) {
            return Ok(());
        }
        self.verify()?;
        verified().push(pair);
        Ok(())
    }

    pub fn probe(&self, input: &Path) -> Result<ProbeResult, MediaToolError> {
        let output = media_command(&self.ffprobe)
            .args([
                "-v",
                "error",
                "-show_streams",
                "-show_format",
                "-of",
                "json",
            ])
            .arg(input)
            .output()
            .map_err(|error| map_spawn_error(error, "ffprobe"))?;
        Self::parse_probe_output(input, &output)
    }

    /// Cancellable probe for interrupted recording recovery. The existing
    /// `probe` contract remains unchanged for synchronous callers.
    pub fn probe_with_cancel(
        &self,
        input: &Path,
        cancel: &CancelToken,
    ) -> Result<ProbeResult, MediaToolError> {
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        let mut child = media_command(&self.ffprobe)
            .args([
                "-v",
                "error",
                "-show_streams",
                "-show_format",
                "-of",
                "json",
            ])
            .arg(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| map_spawn_error(error, "ffprobe"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or(MediaToolError::IncompleteMetadata)?;
        let stderr = child
            .stderr
            .take()
            .ok_or(MediaToolError::IncompleteMetadata)?;
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let out = thread::spawn(move || read_capped(stdout, 8 * 1024 * 1024));
        let done_stderr = Arc::clone(&done);
        let err = thread::spawn(move || {
            let result = read_capped(stderr, 64 * 1024);
            if let Ok(mut finished) = done_stderr.0.lock() {
                *finished = true;
                done_stderr.1.notify_all();
            }
            result
        });
        let mut exit_poll = ExitPoll::default();
        let status = loop {
            if cancel.is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out.join();
                let _ = err.join();
                return Err(MediaToolError::Cancelled);
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => exit_poll.wait_or_notify(&done),
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out.join();
                    let _ = err.join();
                    return Err(error.into());
                }
            }
        };
        let stdout = out
            .join()
            .map_err(|_| MediaToolError::IncompleteMetadata)??;
        let stderr = err
            .join()
            .map_err(|_| MediaToolError::IncompleteMetadata)??;
        if stdout.len() > 8 * 1024 * 1024 || stderr.len() > 64 * 1024 {
            return Err(MediaToolError::IncompleteMetadata);
        }
        Self::parse_probe_output(
            input,
            &std::process::Output {
                status,
                stdout,
                stderr,
            },
        )
    }

    fn parse_probe_output(
        input: &Path,
        output: &std::process::Output,
    ) -> Result<ProbeResult, MediaToolError> {
        if !output.status.success() {
            return Err(MediaToolError::Process(process_message(&output.stderr)));
        }
        let probe: FfprobeOutput = serde_json::from_slice(&output.stdout)?;
        let video = probe
            .streams
            .iter()
            .find(|stream| stream.codec_type.as_deref() == Some("video"))
            .ok_or(MediaToolError::IncompleteMetadata)?;
        let duration_seconds = video
            .duration
            .as_deref()
            .or(probe.format.duration.as_deref())
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(0.0);
        let size_bytes = probe
            .format
            .size
            .as_deref()
            .and_then(|value| value.parse::<u64>().ok())
            .or_else(|| fs::metadata(input).ok().map(|metadata| metadata.len()))
            .unwrap_or(0);
        let audio_stream_count = probe
            .streams
            .iter()
            .filter(|stream| stream.codec_type.as_deref() == Some("audio"))
            .count();
        let mime_type = source_container(input, probe.format.format_name.as_deref())?;
        let kind = match mime_type {
            "image/gif" => MediaKind::Gif,
            "image/png" => MediaKind::Screenshot,
            _ => MediaKind::Video,
        };
        let coded_width = video.width.ok_or(MediaToolError::IncompleteMetadata)?;
        let coded_height = video.height.ok_or(MediaToolError::IncompleteMetadata)?;
        // FFmpeg autorotates every decode, so report the size frames arrive
        // at: a portrait phone video is stored landscape with a 90° matrix.
        let quarter_turn = video
            .side_data_list
            .iter()
            .filter_map(|side_data| side_data.rotation)
            .any(|rotation| (rotation.rem_euclid(180.) - 90.).abs() < 1.);
        let (width, height) = if quarter_turn {
            (coded_height, coded_width)
        } else {
            (coded_width, coded_height)
        };
        Ok(ProbeResult {
            metadata: MediaMetadata {
                kind,
                mime_type: mime_type.to_owned(),
                width,
                height,
                duration_ms: Some((duration_seconds.max(0.0) * 1_000.0).round() as u64),
                size_bytes,
            },
            has_audio: audio_stream_count > 0,
            audio_stream_count,
            frames_per_second: video.avg_frame_rate.as_deref().and_then(source_frame_rate),
        })
    }

    pub fn assemble_recording(
        &self,
        segments: &[RecordingSegmentInput],
        destination: &Path,
        session_directory: &Path,
        kind: RecordingAssemblyKind,
        cancel: &CancelToken,
    ) -> Result<RecordingAssemblyOutcome, MediaToolError> {
        let has_microphone_audio = matches!(kind, RecordingAssemblyKind::Video { .. })
            && segments
                .iter()
                .any(|segment| segment.microphone_path.is_some());
        let mut reused_probe = None;
        match kind {
            RecordingAssemblyKind::Video {
                capture_system_audio,
            } => {
                reused_probe = self.assemble_recording_segments_inner(
                    segments,
                    destination,
                    RecordingAudioLayout {
                        system_audio: capture_system_audio,
                        microphone_audio: has_microphone_audio,
                    },
                    cancel,
                )?;
            }
            RecordingAssemblyKind::Gif {
                frames_per_second,
                max_width,
                max_colors,
            } => {
                let paths = segments
                    .iter()
                    .map(|segment| segment.video_path.clone())
                    .collect::<Vec<_>>();
                let master = if paths.len() == 1 {
                    paths[0].clone()
                } else {
                    let master = session_directory.join("master.mp4");
                    if !master.exists() {
                        self.concatenate_segments(&paths, &master, cancel)?;
                    }
                    master
                };
                let total_duration_ms: u64 = segments.iter().map(|s| s.duration_ms).sum();
                let estimated_buffer_bytes = if total_duration_ms > 0 && total_duration_ms <= 30_000
                {
                    if cancel.is_cancelled() {
                        return Err(MediaToolError::Cancelled);
                    }
                    self.probe_with_cancel(&master, cancel)
                        .ok()
                        .and_then(|probe| {
                            let iw = u64::from(probe.metadata.width);
                            let ih = u64::from(probe.metadata.height);
                            if iw == 0 || ih == 0 {
                                return None;
                            }
                            let out_w = iw.min(u64::from(max_width));
                            let out_h = (ih.saturating_mul(out_w) / iw).max(2);
                            total_duration_ms
                                .div_ceil(1_000)
                                .checked_add(1)?
                                .checked_mul(u64::from(frames_per_second))?
                                .checked_mul(out_w)?
                                .checked_mul(out_h)?
                                .checked_mul(4)
                        })
                } else {
                    None
                };
                self.create_gif_with_estimate(
                    &master,
                    destination,
                    frames_per_second,
                    max_width,
                    max_colors,
                    estimated_buffer_bytes,
                    cancel,
                )?;
            }
        }
        let probe = match reused_probe {
            Some(probe) => probe,
            None => self.probe_with_cancel(destination, cancel)?,
        };
        Ok(RecordingAssemblyOutcome {
            probe,
            has_microphone_audio,
        })
    }

    pub fn concatenate_segments(
        &self,
        segments: &[PathBuf],
        destination: &Path,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        if segments.is_empty() {
            return Err(MediaToolError::IncompleteMetadata);
        }
        if segments.len() == 1 {
            // Copy rather than hard-link: a link changes the source's ctime,
            // and recovery treats any change to its sources as a changed
            // draft. `fs::copy` clones on APFS, btrfs and XFS anyway.
            return atomic_copy(&segments[0], destination);
        }
        let parent = destination.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let concat_path = temporary_output_path(destination, "concat-list").with_extension("txt");
        let temporary = temporary_output_path(destination, "concat");
        let result = (|| {
            let mut concat = fs::File::create(&concat_path)?;
            for segment in segments {
                let escaped = escape_concat_path(segment)?;
                writeln!(concat, "file '{escaped}'")?;
            }
            concat.sync_all()?;
            let mut command = media_command(&self.ffmpeg);
            command
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "concat",
                    "-safe",
                    "0",
                    "-i",
                ])
                .arg(&concat_path)
                .args(["-c", "copy", "-movflags", "+faststart"])
                .arg(&temporary);
            run_command(&mut command, cancel, "FFmpeg")?;
            commit_temporary(&temporary, destination)
        })();
        let _ = fs::remove_file(concat_path);
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    pub fn assemble_recording_segments(
        &self,
        segments: &[RecordingSegmentInput],
        destination: &Path,
        audio: RecordingAudioLayout,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        self.assemble_recording_segments_inner(segments, destination, audio, cancel)
            .map(|_| ())
    }

    fn assemble_recording_segments_inner(
        &self,
        segments: &[RecordingSegmentInput],
        destination: &Path,
        audio: RecordingAudioLayout,
        cancel: &CancelToken,
    ) -> Result<Option<ProbeResult>, MediaToolError> {
        if segments.is_empty() {
            return Err(MediaToolError::IncompleteMetadata);
        }
        let has_external_system_audio = segments
            .iter()
            .any(|segment| segment.system_audio_path.is_some());
        let probed_segments = if audio.system_audio && !has_external_system_audio {
            Some(
                segments
                    .iter()
                    .map(|segment| self.probe_with_cancel(&segment.video_path, cancel))
                    .collect::<Result<Vec<_>, _>>()?,
            )
        } else {
            None
        };
        let probed_has_audio = probed_segments.as_ref().map(|probes| {
            probes
                .iter()
                .map(|probe| probe.has_audio)
                .collect::<Vec<_>>()
        });
        let has_missing_system_audio = probed_has_audio
            .as_ref()
            .is_some_and(|flags| flags.iter().any(|&has_audio| !has_audio));
        if !audio.microphone_audio && !has_external_system_audio && !has_missing_system_audio {
            let paths = segments
                .iter()
                .map(|segment| segment.video_path.clone())
                .collect::<Vec<_>>();
            self.concatenate_segments(&paths, destination, cancel)?;
            let reused = if segments.len() == 1 {
                probed_segments.and_then(|mut probes| probes.pop())
            } else {
                None
            };
            return Ok(reused);
        }

        let parent = destination.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let normalized: Vec<PathBuf> = (0..segments.len())
            .map(|index| temporary_output_path(destination, &format!("normalized-{index}")))
            .collect();
        let faststart = segments.len() == 1;
        let result = (|| {
            if segments.len() == 1 {
                let cached_has_audio = probed_has_audio.as_ref().map(|flags| flags[0]);
                self.normalize_recording_segment(
                    &segments[0],
                    &normalized[0],
                    audio,
                    cached_has_audio,
                    faststart,
                    cancel,
                )?;
                // A single normalized segment is already the finished recording:
                // move it into place instead of copying the whole file and then
                // deleting the original.
                return commit_temporary(&normalized[0], destination);
            }
            // Multi-segment recordings normalize independent AAC tracks across up
            // to 4 workers without intermediate `+faststart` rewrites (the final
            // `concatenate_segments` pass writes `+faststart` once).
            let next_index = std::sync::atomic::AtomicUsize::new(0);
            let workers = std::thread::available_parallelism()
                .map_or(1, |n| n.get().min(4))
                .min(segments.len())
                .max(1);
            let first_error: Mutex<Option<MediaToolError>> = Mutex::new(None);
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    let next_index = &next_index;
                    let first_error = &first_error;
                    let normalized_ref = &normalized;
                    let probed_ref = probed_has_audio.as_ref();
                    scope.spawn(move || {
                        loop {
                            if cancel.is_cancelled()
                                || first_error
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                                    .is_some()
                            {
                                break;
                            }
                            let index =
                                next_index.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                            if index >= segments.len() {
                                break;
                            }
                            let cached_has_audio = probed_ref.map(|flags| flags[index]);
                            if let Err(error) = self.normalize_recording_segment(
                                &segments[index],
                                &normalized_ref[index],
                                audio,
                                cached_has_audio,
                                false,
                                cancel,
                            ) {
                                let mut slot = first_error
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                if slot.is_none() {
                                    *slot = Some(error);
                                }
                                break;
                            }
                        }
                    });
                }
            });
            if let Some(error) = first_error
                .into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
            {
                return Err(error);
            }
            if cancel.is_cancelled() {
                return Err(MediaToolError::Cancelled);
            }
            self.concatenate_segments(&normalized, destination, cancel)
        })();
        for path in normalized {
            let _ = fs::remove_file(path);
        }
        result.map(|()| None)
    }

    #[allow(clippy::too_many_arguments)]
    fn normalize_recording_segment(
        &self,
        segment: &RecordingSegmentInput,
        destination: &Path,
        audio: RecordingAudioLayout,
        cached_has_audio: Option<bool>,
        faststart: bool,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let embedded_system_audio = if audio.system_audio && segment.system_audio_path.is_none() {
            match cached_has_audio {
                Some(has_audio) => has_audio,
                None => {
                    self.probe_with_cancel(&segment.video_path, cancel)?
                        .has_audio
                }
            }
        } else {
            false
        };
        let mut command = media_command(&self.ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error", "-y", "-i"]);
        command.arg(&segment.video_path);
        let mut next_input = 1_usize;
        let system_audio_input = segment.system_audio_path.as_ref().map(|system_audio_path| {
            command.arg("-i").arg(system_audio_path);
            let input = next_input;
            next_input += 1;
            input
        });
        let microphone_input = segment.microphone_path.as_ref().map(|microphone_path| {
            command.arg("-i").arg(microphone_path);
            next_input
        });

        let duration = seconds(segment.duration_ms.max(1));
        let (filters, audio_labels) = recording_segment_audio_graph(
            &duration,
            audio,
            system_audio_input,
            microphone_input,
            embedded_system_audio,
            segment.system_audio_offset_ms,
            segment.microphone_offset_ms,
        );

        command.args(["-filter_complex", &filters.join(";")]);
        command.args(["-map", "0:v:0", "-c:v", "copy"]);
        for (index, (label, title)) in audio_labels.iter().enumerate() {
            command.arg("-map").arg(label);
            command
                .arg(format!("-metadata:s:a:{index}"))
                .arg(format!("title={title}"));
        }
        command.args([
            "-c:a",
            "aac",
            "-ar",
            "48000",
            "-b:a",
            "128k",
            "-ch_layout:a",
            aac_encoder_channel_layout(false),
        ]);
        if faststart {
            command.args(["-movflags", "+faststart"]);
        }
        command.arg(destination);
        run_command(&mut command, cancel, "FFmpeg")
    }

    pub fn create_poster(
        &self,
        input: &Path,
        destination: &Path,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let temporary = temporary_output_path(destination, "poster.png");
        let mut command = media_command(&self.ffmpeg);
        command
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-threads",
                "2",
                "-an",
                "-sn",
                "-dn",
                "-ss",
                "0",
                "-i",
            ])
            .arg(input)
            .args([
                "-frames:v",
                "1",
                "-vf",
                "scale='min(960,iw)':-2:flags=bilinear",
            ])
            .arg(&temporary);
        let result = run_command(&mut command, cancel, "FFmpeg")
            .and_then(|()| commit_temporary(&temporary, destination));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    pub fn create_timeline_sprite(
        &self,
        input: &Path,
        destination: &Path,
        spec: TimelineSpriteSpec,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        self.create_timeline_range_sprite(
            input,
            destination,
            TimelineRangeSpriteSpec {
                start_ms: 0,
                duration_ms: spec.duration_ms,
                frame_count: spec.frame_count,
                frame_width: spec.frame_width,
                frame_height: spec.frame_height,
            },
            cancel,
        )
    }

    pub fn create_timeline_range_sprite(
        &self,
        input: &Path,
        destination: &Path,
        spec: TimelineRangeSpriteSpec,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        if spec.duration_ms == 0
            || spec.frame_count == 0
            || spec.frame_width < 2
            || spec.frame_height < 2
        {
            return Err(MediaToolError::InvalidEdit(
                "timeline preview dimensions and duration must be greater than zero".to_owned(),
            ));
        }
        let temporary = temporary_output_path(destination, "timeline");
        let compression = PREVIEW_PNG_COMPRESSION_LEVEL.to_string();
        let seekable_video = input
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "mp4" | "m4v" | "mov" | "webm" | "mkv"
                )
            });
        // For multi-second seekable ranges, decoding every frame with `fps=`
        // decodes thousands of 4K frames just to emit 12 tiny tiles. Fast input
        // seeks decode one keyframe per tile instead, falling back on error.
        if seekable_video
            && spec.frame_count > 1
            && spec.duration_ms / u64::from(spec.frame_count) >= 500
        {
            let mut command = media_command(&self.ffmpeg);
            command.args(["-hide_banner", "-loglevel", "error", "-y"]);
            let count = u64::from(spec.frame_count);
            let mut graph = Vec::with_capacity(usize::from(spec.frame_count) + 1);
            let mut inputs = String::new();
            for index in 0..spec.frame_count {
                let sample_ms = spec.start_ms.saturating_add(
                    spec.duration_ms.saturating_mul(u64::from(index) * 2 + 1) / (count * 2),
                );
                // Each input only decodes one keyframe: cap to 1 decoder thread
                // and skip audio/subtitle/data streams so 12 concurrent inputs
                // don't spawn ~100+ threads or multi-frame DPB pools.
                command
                    .args([
                        "-threads",
                        "1",
                        "-an",
                        "-sn",
                        "-dn",
                        "-noaccurate_seek",
                        "-ss",
                        &seconds(sample_ms),
                        "-i",
                    ])
                    .arg(input);
                graph.push(format!(
                    "[{index}:v]trim=end_frame=1,scale={}:{}:force_original_aspect_ratio=increase:flags=bilinear,crop={}:{},setsar=1[t{index}]",
                    spec.frame_width, spec.frame_height, spec.frame_width, spec.frame_height,
                ));
                inputs.push_str(&format!("[t{index}]"));
            }
            graph.push(format!("{inputs}hstack=inputs={}[out]", spec.frame_count));
            let filter_complex = graph.join(";");
            command
                .args([
                    "-filter_complex",
                    &filter_complex,
                    "-map",
                    "[out]",
                    "-frames:v",
                    "1",
                    "-compression_level",
                    &compression,
                ])
                .arg(&temporary);
            match run_command(&mut command, cancel, "FFmpeg") {
                Ok(())
                    if temporary
                        .metadata()
                        .is_ok_and(|meta| meta.is_file() && meta.len() > 0) =>
                {
                    let committed = commit_temporary(&temporary, destination);
                    if committed.is_err() {
                        let _ = fs::remove_file(&temporary);
                    }
                    return committed;
                }
                Err(MediaToolError::Cancelled) => {
                    let _ = fs::remove_file(&temporary);
                    return Err(MediaToolError::Cancelled);
                }
                _ => {
                    let _ = fs::remove_file(&temporary);
                }
            }
        }
        let frames_per_second = f64::from(spec.frame_count) * 1_000.0 / spec.duration_ms as f64;
        // Pad the tail by cloning the final thumbnail tile (after fps+scale so
        // `tpad` never clones 60-240 full-resolution 4K frames) so short or
        // end-of-clip zoomed ranges always supply all `frame_count` tiles.
        let filter = format!(
            "trim=duration={},fps={frames_per_second:.6},scale={}:{}:force_original_aspect_ratio=increase:flags=bilinear,crop={}:{},setsar=1,tpad=stop_mode=clone:stop_duration=1,tile={}x1",
            seconds(spec.duration_ms),
            spec.frame_width,
            spec.frame_height,
            spec.frame_width,
            spec.frame_height,
            spec.frame_count,
        );
        let mut command = media_command(&self.ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error", "-y"]);
        if spec.start_ms > 0 {
            command.args(["-ss", &seconds(spec.start_ms)]);
        }
        command
            .args(["-threads", "4", "-an", "-sn", "-dn", "-i"])
            .arg(input)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &filter,
                "-compression_level",
                &compression,
            ])
            .arg(&temporary);
        let result = run_command(&mut command, cancel, "FFmpeg")
            .and_then(|()| commit_temporary(&temporary, destination));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    /// Stream timeline thumbnail sprite pixels directly as raw RGBA over FFmpeg
    /// stdout, skipping PNG compression, temp-file I/O, and PNG decompression.
    pub fn create_timeline_range_sprite_rgba(
        &self,
        input: &Path,
        spec: TimelineRangeSpriteSpec,
        cancel: &CancelToken,
    ) -> Result<Vec<u8>, MediaToolError> {
        if spec.duration_ms == 0
            || spec.frame_count == 0
            || spec.frame_width < 2
            || spec.frame_height < 2
        {
            return Err(MediaToolError::InvalidEdit(
                "timeline preview dimensions and duration must be greater than zero".to_owned(),
            ));
        }
        let sprite_width = spec
            .frame_width
            .checked_mul(u32::from(spec.frame_count))
            .ok_or(MediaToolError::IncompleteMetadata)?;
        let expected_bytes = rgba_frame_byte_len(sprite_width, spec.frame_height)?;
        let seekable_video = input
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "mp4" | "m4v" | "mov" | "webm" | "mkv"
                )
            });
        if seekable_video
            && spec.frame_count > 1
            && spec.duration_ms / u64::from(spec.frame_count) >= 500
        {
            let mut command = media_command(&self.ffmpeg);
            command.args(["-hide_banner", "-loglevel", "error"]);
            let count = u64::from(spec.frame_count);
            let mut graph = Vec::with_capacity(usize::from(spec.frame_count) + 1);
            let mut inputs = String::new();
            for index in 0..spec.frame_count {
                let sample_ms = spec.start_ms.saturating_add(
                    spec.duration_ms.saturating_mul(u64::from(index) * 2 + 1) / (count * 2),
                );
                command
                    .args([
                        "-threads",
                        "1",
                        "-an",
                        "-sn",
                        "-dn",
                        "-noaccurate_seek",
                        "-ss",
                        &seconds(sample_ms),
                        "-i",
                    ])
                    .arg(input);
                graph.push(format!(
                    "[{index}:v]trim=end_frame=1,scale={}:{}:force_original_aspect_ratio=increase:flags=bilinear,crop={}:{},setsar=1[t{index}]",
                    spec.frame_width, spec.frame_height, spec.frame_width, spec.frame_height,
                ));
                inputs.push_str(&format!("[t{index}]"));
            }
            graph.push(format!("{inputs}hstack=inputs={}[out]", spec.frame_count));
            let filter_complex = graph.join(";");
            command.args([
                "-filter_complex",
                &filter_complex,
                "-map",
                "[out]",
                "-frames:v",
                "1",
                "-pix_fmt",
                "rgba",
                "-f",
                "rawvideo",
                "pipe:1",
            ]);
            match run_command_stdout_bounded(
                &mut command,
                expected_bytes,
                expected_bytes,
                cancel,
                "FFmpeg",
            ) {
                Ok(bytes) if bytes.len() == expected_bytes => return Ok(bytes),
                Err(MediaToolError::Cancelled) => return Err(MediaToolError::Cancelled),
                _ => {}
            }
        }
        let frames_per_second = f64::from(spec.frame_count) * 1_000.0 / spec.duration_ms as f64;
        let filter = format!(
            "trim=duration={},fps={frames_per_second:.6},scale={}:{}:force_original_aspect_ratio=increase:flags=bilinear,crop={}:{},setsar=1,tpad=stop_mode=clone:stop_duration=1,tile={}x1",
            seconds(spec.duration_ms),
            spec.frame_width,
            spec.frame_height,
            spec.frame_width,
            spec.frame_height,
            spec.frame_count,
        );
        let mut command = media_command(&self.ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error"]);
        if spec.start_ms > 0 {
            command.args(["-ss", &seconds(spec.start_ms)]);
        }
        command
            .args(["-threads", "4", "-an", "-sn", "-dn", "-i"])
            .arg(input)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &filter,
                "-pix_fmt",
                "rgba",
                "-f",
                "rawvideo",
                "pipe:1",
            ]);
        let bytes = run_command_stdout_bounded(
            &mut command,
            expected_bytes,
            expected_bytes,
            cancel,
            "FFmpeg",
        )?;
        if bytes.len() != expected_bytes {
            return Err(MediaToolError::Process(
                "decoded timeline sprite dimensions do not match the planned size".to_owned(),
            ));
        }
        Ok(bytes)
    }

    pub fn create_gif(
        &self,
        input: &Path,
        destination: &Path,
        frames_per_second: u16,
        max_width: u32,
        max_colors: u16,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        self.create_gif_with_estimate(
            input,
            destination,
            frames_per_second,
            max_width,
            max_colors,
            None,
            cancel,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_gif_with_estimate(
        &self,
        input: &Path,
        destination: &Path,
        frames_per_second: u16,
        max_width: u32,
        max_colors: u16,
        estimated_buffer_bytes: Option<u64>,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let temporary = temporary_output_path(destination, "gif");
        let frames = gif_filter(frames_per_second, max_width);
        let result = self
            .encode_gif(
                &|command: &mut Command| {
                    command.args(["-an", "-sn", "-dn"]).arg("-i").arg(input);
                },
                &frames,
                max_colors,
                estimated_buffer_bytes,
                &temporary,
                cancel,
            )
            .and_then(|()| commit_temporary(&temporary, destination));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    /// Extract one decoded frame at `at_ms` from an already-encoded file as a
    /// PNG, without applying any edits.
    pub fn extract_frame(
        &self,
        input: &Path,
        at_ms: u64,
        destination: &Path,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        self.extract_frame_with_compression(input, at_ms, destination, None, cancel)
    }

    fn extract_frame_with_compression(
        &self,
        input: &Path,
        at_ms: u64,
        destination: &Path,
        compression_level: Option<u8>,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let mut command = media_command(&self.ffmpeg);
        command
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-threads",
                "2",
                "-ss",
                &seconds(at_ms),
                "-an",
                "-sn",
                "-dn",
                "-i",
            ])
            .arg(input)
            .args(["-frames:v", "1"]);
        if let Some(level) = compression_level {
            command.args(["-compression_level", &level.to_string()]);
        }
        command.arg(destination);
        run_command(&mut command, cancel, "FFmpeg")
    }

    /// Extract an unedited preview, holding the last decoded frame through the
    /// source's trailing presentation interval. Callers validate `at_ms` against
    /// the source duration. Literal encoded comparison seeks use `extract_frame`.
    /// Like `extract_preview_frame`, the PNG is decoded once and deleted, so it
    /// uses the fast `PREVIEW_PNG_COMPRESSION_LEVEL`; the pixels are the same.
    pub fn extract_source_frame(
        &self,
        input: &Path,
        at_ms: u64,
        destination: &Path,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let level = Some(PREVIEW_PNG_COMPRESSION_LEVEL);
        self.extract_still(input, at_ms, destination, None, level, cancel)
    }

    fn extract_still(
        &self,
        input: &Path,
        at_ms: u64,
        destination: &Path,
        filter: Option<&str>,
        compression_level: Option<u8>,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let temporary = temporary_output_path(destination, "png");
        let result = (|| {
            let mut backoff_ms = 0;
            loop {
                if cancel.is_cancelled() {
                    return Err(MediaToolError::Cancelled);
                }
                let seek_ms = at_ms.saturating_sub(backoff_ms);
                let hold_ms = at_ms - seek_ms;
                let mut command = media_command(&self.ffmpeg);
                command
                    .args([
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-y",
                        "-threads",
                        "2",
                        "-ss",
                        &seconds(seek_ms),
                        "-an",
                        "-sn",
                        "-dn",
                        "-i",
                    ])
                    .arg(input);
                let mut filters = Vec::new();
                if hold_ms > 0 {
                    // Input seeking can discard the final PTS while the frame
                    // still owns the requested time. Seek earlier, extend that
                    // final frame, then seek forward to the original intent.
                    // Streaming padding retains one frame, not a reverse buffer.
                    filters.push(format!(
                        "tpad=stop_mode=clone:stop_duration={}",
                        seconds(hold_ms)
                    ));
                    command.args(["-ss", &seconds(hold_ms)]);
                }
                if let Some(filter) = filter {
                    filters.push(filter.to_owned());
                }
                if !filters.is_empty() {
                    command.args(["-vf", &filters.join(",")]);
                }
                command.args(["-frames:v", "1"]);
                if let Some(level) = compression_level {
                    command.args(["-compression_level", &level.to_string()]);
                }
                command.arg(&temporary);
                run_command(&mut command, cancel, "FFmpeg")?;
                if temporary.is_file() {
                    return commit_temporary(&temporary, destination);
                }
                if seek_ms == 0 {
                    return Err(MediaToolError::Process(
                        "source contains no decodable preview frame".into(),
                    ));
                }
                // Sparse GIF/VFR frames can own seconds, not just one nominal
                // frame interval. Grow the lookback, terminating at source zero.
                backoff_ms = if backoff_ms == 0 {
                    100
                } else {
                    backoff_ms.saturating_mul(2)
                };
            }
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    /// Extract one source frame at `at_ms` as a PNG with the export's crop and
    /// scaling applied, holding the final frame through its trailing interval.
    pub fn extract_edited_frame(
        &self,
        input: &Path,
        edit: &EditSpec,
        spec: &ExportSpec,
        at_ms: u64,
        destination: &Path,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let probe = self.probe_with_cancel(input, cancel)?;
        self.extract_edited_frame_with_probe(input, &probe, edit, spec, at_ms, destination, cancel)
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_edited_frame_with_probe(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        at_ms: u64,
        destination: &Path,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        self.extract_edited_still(input, probe, edit, spec, at_ms, destination, None, cancel)
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_edited_still(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        at_ms: u64,
        destination: &Path,
        compression_level: Option<u8>,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let filter = preview_frame_filter(probe, edit, spec)?;
        self.extract_still(
            input,
            at_ms,
            destination,
            Some(&filter),
            compression_level,
            cancel,
        )
    }

    /// `extract_edited_frame` for a preview frame that is decoded at once and
    /// deleted: it takes the caller's trusted probe of `input` instead of
    /// running ffprobe again, and writes the PNG with zlib level
    /// `PREVIEW_PNG_COMPRESSION_LEVEL`, which skips most of FFmpeg's time on
    /// a large frame. PNG is lossless, so the pixels are the same.
    #[allow(clippy::too_many_arguments)]
    pub fn extract_preview_frame(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        at_ms: u64,
        destination: &Path,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let level = Some(PREVIEW_PNG_COMPRESSION_LEVEL);
        self.extract_edited_still(input, probe, edit, spec, at_ms, destination, level, cancel)
    }

    /// Pipe one raw RGBA source frame directly from FFmpeg stdout, avoiding
    /// PNG encode, temp-file disk I/O, and PNG decode on every timeline seek.
    pub fn extract_source_frame_rgba(
        &self,
        input: &Path,
        width: u32,
        height: u32,
        at_ms: u64,
        cancel: &CancelToken,
    ) -> Result<Vec<u8>, MediaToolError> {
        let expected_bytes = rgba_frame_byte_len(width, height)?;
        self.extract_still_rgba(
            input,
            at_ms,
            None,
            expected_bytes,
            expected_bytes,
            Some(expected_bytes),
            cancel,
        )
    }

    /// Pipe one raw RGBA edited preview frame directly from FFmpeg stdout,
    /// avoiding PNG encode, temp-file disk I/O, and PNG decode on every seek.
    #[allow(clippy::too_many_arguments)]
    pub fn extract_preview_frame_rgba(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        at_ms: u64,
        cancel: &CancelToken,
    ) -> Result<(u32, u32, Vec<u8>), MediaToolError> {
        validate_edit_spec(probe, edit)?;
        let attempts = export_attempts(probe, edit, spec)?;
        let attempt = attempts.first().ok_or(MediaToolError::IncompleteMetadata)?;
        let filter = preview_video_filter(probe, edit, spec, attempt)?;
        let (width, height) = preview_dimensions(probe, edit, spec, attempt);
        let dynamic_gif_height =
            spec.format == ExportFormat::Gif && edit.output_width.zip(edit.output_height).is_none();
        if dynamic_gif_height {
            let row_bytes = usize::try_from(width)
                .ok()
                .and_then(|w| w.checked_mul(4))
                .filter(|&bytes| bytes > 0)
                .ok_or(MediaToolError::IncompleteMetadata)?;
            let max_bytes = usize::try_from(PREVIEW_MAX_RGBA_BYTES).unwrap_or(usize::MAX);
            let initial_capacity = rgba_frame_byte_len(width, height).unwrap_or(256 * 1024);
            let bytes = self.extract_still_rgba(
                input,
                at_ms,
                Some(&filter),
                max_bytes,
                initial_capacity,
                None,
                cancel,
            )?;
            if bytes.len() % row_bytes != 0 {
                return Err(MediaToolError::Process(
                    "decoded preview frame dimensions do not match the recording metadata".into(),
                ));
            }
            let actual_height = u32::try_from(bytes.len() / row_bytes)
                .ok()
                .filter(|&h| h > 0)
                .ok_or(MediaToolError::IncompleteMetadata)?;
            Ok((width, actual_height, bytes))
        } else {
            let expected_bytes = rgba_frame_byte_len(width, height)?;
            let crop_only_filter = if spec.format == ExportFormat::Mp4 {
                match edit.crop {
                    None if (width, height) == (probe.metadata.width, probe.metadata.height) => {
                        Some(None)
                    }
                    Some(crop) if (width, height) == (crop.width, crop.height) => Some(Some(
                        format!("crop={}:{}:{}:{}", crop.width, crop.height, crop.x, crop.y),
                    )),
                    _ => None,
                }
            } else {
                None
            };
            let effective_filter = match &crop_only_filter {
                Some(override_filter) => override_filter.as_deref(),
                None => Some(filter.as_str()),
            };
            let bytes = self.extract_still_rgba(
                input,
                at_ms,
                effective_filter,
                expected_bytes,
                expected_bytes,
                Some(expected_bytes),
                cancel,
            )?;
            Ok((width, height, bytes))
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_still_rgba(
        &self,
        input: &Path,
        at_ms: u64,
        filter: Option<&str>,
        max_bytes: usize,
        initial_capacity: usize,
        exact_bytes: Option<usize>,
        cancel: &CancelToken,
    ) -> Result<Vec<u8>, MediaToolError> {
        let mut backoff_ms = 0;
        loop {
            if cancel.is_cancelled() {
                return Err(MediaToolError::Cancelled);
            }
            let seek_ms = at_ms.saturating_sub(backoff_ms);
            let hold_ms = at_ms - seek_ms;
            let mut command = media_command(&self.ffmpeg);
            command
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-threads",
                    "2",
                    "-ss",
                    &seconds(seek_ms),
                    "-an",
                    "-sn",
                    "-dn",
                    "-i",
                ])
                .arg(input);
            let mut filters = Vec::new();
            if hold_ms > 0 {
                filters.push(format!(
                    "tpad=stop_mode=clone:stop_duration={}",
                    seconds(hold_ms)
                ));
                command.args(["-ss", &seconds(hold_ms)]);
            }
            if let Some(filter) = filter {
                filters.push(filter.to_owned());
            }
            if !filters.is_empty() {
                command.args(["-vf", &filters.join(",")]);
            }
            command.args([
                "-frames:v",
                "1",
                "-pix_fmt",
                "rgba",
                "-f",
                "rawvideo",
                "pipe:1",
            ]);
            let bytes = run_command_stdout_bounded(
                &mut command,
                max_bytes,
                initial_capacity,
                cancel,
                "FFmpeg",
            )?;
            if let Some(expected) = exact_bytes {
                if bytes.len() == expected {
                    return Ok(bytes);
                }
                if !bytes.is_empty() {
                    return Err(MediaToolError::Process(
                        "decoded preview frame dimensions do not match the recording metadata"
                            .into(),
                    ));
                }
            } else if !bytes.is_empty() {
                return Ok(bytes);
            }
            if seek_ms == 0 {
                return Err(MediaToolError::Process(
                    "source contains no decodable preview frame".into(),
                ));
            }
            backoff_ms = if backoff_ms == 0 {
                100
            } else {
                backoff_ms.saturating_mul(2)
            };
        }
    }

    /// Encode a short sample and return matching source-filtered and encoded
    /// PNG frames. The provided trusted probe avoids a second synchronous
    /// probe; existing public export/extract wrappers retain their behavior.
    #[allow(clippy::too_many_arguments)]
    pub fn compare_encoded_frame(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        export: &ExportSpec,
        requested_position_ms: u64,
        scratch_root: &Path,
        cancel: &CancelToken,
    ) -> Result<EncodedFrameComparison, MediaToolError> {
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        validate_edit_spec(probe, edit)?;
        drop(export_attempts(probe, edit, export)?);
        let source_duration_ms = probe
            .metadata
            .duration_ms
            .ok_or(MediaToolError::IncompleteMetadata)?;
        let trim_start_ms = edit.trim_start_ms;
        let trim_end_ms = edit.trim_end_ms.unwrap_or(source_duration_ms);
        let trimmed_ms = trim_end_ms - trim_start_ms;
        let position_ms = requested_position_ms.clamp(trim_start_ms, trim_end_ms - 1);
        let sample_duration_ms = EXPORT_COMPARISON_SAMPLE_MS.min(trimmed_ms);
        let sample_start_ms = position_ms
            .saturating_sub(EXPORT_COMPARISON_FRAME_LEAD_MS)
            .min(trim_end_ms - sample_duration_ms)
            .max(trim_start_ms);
        let mut sample_edit = edit.clone();
        sample_edit.trim_start_ms = sample_start_ms;
        sample_edit.trim_end_ms = Some(sample_start_ms + sample_duration_ms);
        // Comparison only extracts a video frame and discards audio. When no
        // size cap links audio bitrate to video bitrate, mute audio to skip the
        // extra audio mux/AAC pass without changing the video bitstream.
        if export.max_size_bytes.is_none() {
            sample_edit.audio.mute_system_audio = true;
            sample_edit.audio.mute_microphone = true;
        }
        let sample_export = sampled_export_spec(export, sample_duration_ms, trimmed_ms);
        // Comparison previews only extract one video frame (`-an`) and discard
        // the temporary sample file. When there is no max-size budget (so audio
        // does not influence video bitrate), validate any audio filter upfront
        // and skip encoding/muxing audio that would immediately be thrown away.
        if export.max_size_bytes.is_none() && export.format == ExportFormat::Mp4 {
            let attempts = export_attempts(probe, edit, export)?;
            if let Some(first) = attempts.first()
                && first.has_audio
            {
                let _ = audio_filter(edit, first)?;
            }
            if mp4_preserves_video_stream(probe, &sample_edit, &sample_export) {
                sample_edit.audio.mute_system_audio = false;
                sample_edit.audio.mute_microphone = false;
                sample_edit.audio.mono_output = false;
                sample_edit.audio.system_volume = 1.0;
                sample_edit.audio.microphone_volume = 1.0;
            } else {
                sample_edit.audio.mute_system_audio = true;
                sample_edit.audio.mute_microphone = true;
            }
        }
        let extension = match export.format {
            ExportFormat::Mp4 => "mp4",
            ExportFormat::Gif => "gif",
            ExportFormat::WebM => {
                return Err(MediaToolError::Process(
                    "previews are not available for WebM".to_owned(),
                ));
            }
        };
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        let scratch = tempfile::Builder::new()
            .prefix("captures-export-comparison-")
            .tempdir_in(scratch_root)?;
        let sample_path = scratch.path().join(format!("sample.{extension}"));
        let after_path = scratch.path().join("after.png");
        let before_path = scratch.path().join("before.png");
        let requested_offset_ms = position_ms - sample_start_ms;
        // Extract the transient source-filtered `before.png` concurrently with
        // sample encoding + `after.png`, using fast lossless PNG compression.
        let (after_result, before_result) = thread::scope(|scope| {
            let before_handle = scope.spawn(|| {
                self.extract_preview_frame(
                    input,
                    probe,
                    edit,
                    export,
                    position_ms,
                    &before_path,
                    cancel,
                )
            });
            let after_result = (|| -> Result<_, MediaToolError> {
                let outcome = self.export_with_probe(
                    input,
                    &sample_path,
                    probe,
                    &sample_edit,
                    &sample_export,
                    cancel,
                    |_| {},
                )?;
                if cancel.is_cancelled() {
                    return Err(MediaToolError::Cancelled);
                }
                // FFmpeg may produce no image (with a successful status) when seeking
                // beyond the final encoded PTS. Neither the requested FPS nor the
                // retry plan predicts that PTS, especially for GIF centisecond timing.
                // Retry a bounded number of earlier positions, reporting the seek
                // actually used rather than pretending it was the selected time.
                let mut after_seek_ms = None;
                for backoff_ms in [0, 100, 250, 500, 1_000, 1_500] {
                    if cancel.is_cancelled() {
                        return Err(MediaToolError::Cancelled);
                    }
                    let seek_ms = requested_offset_ms.saturating_sub(backoff_ms);
                    self.extract_frame_with_compression(
                        &sample_path,
                        seek_ms,
                        &after_path,
                        Some(PREVIEW_PNG_COMPRESSION_LEVEL),
                        cancel,
                    )?;
                    if after_path.is_file() {
                        after_seek_ms = Some(seek_ms);
                        break;
                    }
                    if seek_ms == 0 {
                        break;
                    }
                }
                let after_seek_ms = after_seek_ms.ok_or_else(|| {
                    MediaToolError::Process(
                        "encoded comparison sample contains no decodable frame".into(),
                    )
                })?;
                Ok((outcome, after_seek_ms))
            })();
            let before_result = before_handle.join().unwrap_or_else(|_| {
                Err(MediaToolError::Process(
                    "comparison before-frame extraction panicked".into(),
                ))
            });
            (after_result, before_result)
        });
        let (outcome, after_seek_ms) = after_result?;
        before_result?;
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        let after_png = read_bounded_file(&after_path, EXPORT_COMPARISON_MAX_PNG_BYTES)?;
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        let before_png = read_bounded_file(&before_path, EXPORT_COMPARISON_MAX_PNG_BYTES)?;
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        Ok(EncodedFrameComparison {
            requested_position_ms,
            position_ms,
            after_seek_position_ms: sample_start_ms + after_seek_ms,
            sample_start_ms,
            sample_duration_ms,
            attempts: outcome.attempts,
            before_png,
            after_png,
        })
    }

    /// Start one persistent, silent raw-RGBA decoder for the first export
    /// attempt represented by `spec`.
    pub fn playback(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        position_ms: u64,
        cancel: &CancelToken,
    ) -> Result<MediaPlayback, MediaToolError> {
        self.playback_inner(
            input,
            probe,
            edit,
            spec,
            position_ms,
            cancel,
            false,
            None,
            1.0,
        )
    }

    /// Start persistent raw-RGBA and PCM decoders for accepted video and audio
    /// edits. Media without audible accepted audio retains video-only playback
    /// and reports [`MediaPlayback::audio_enabled`] as false.
    pub fn playback_with_audio(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        position_ms: u64,
        cancel: &CancelToken,
    ) -> Result<MediaPlayback, MediaToolError> {
        self.playback_inner(
            input,
            probe,
            edit,
            spec,
            position_ms,
            cancel,
            true,
            None,
            1.0,
        )
    }

    /// Start playback that continues gaplessly from the accepted trim end back
    /// to the accepted trim start while `looping` is set when a lap ends.
    /// `request_audio` selects [`Self::playback_with_audio`] semantics. The
    /// stream reports one EOF after the final lap, never restarts a lap that
    /// presented no video frame, and keeps one audio device and clock for
    /// every lap. Frame positions stay source-relative inside the trim.
    #[allow(clippy::too_many_arguments)]
    pub fn looping_playback(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        position_ms: u64,
        request_audio: bool,
        looping: Arc<AtomicBool>,
        cancel: &CancelToken,
    ) -> Result<MediaPlayback, MediaToolError> {
        self.looping_playback_at_rate(
            input,
            probe,
            edit,
            spec,
            position_ms,
            request_audio,
            looping,
            1.0,
            cancel,
        )
    }

    /// Start looping playback paced at `playback_rate` (from
    /// [`MIN_PLAYBACK_RATE`] `0.05×` up to [`MAX_PLAYBACK_RATE`] `2.0×`).
    /// Slower rates preserve source frames up to 120 FPS while keeping the
    /// presented frame cadence at most 30 FPS; audio plays pitch-preserved
    /// from [`MIN_AUDIO_PLAYBACK_RATE`] (`0.5×`) upward and stays muted below
    /// that threshold.
    #[allow(clippy::too_many_arguments)]
    pub fn looping_playback_at_rate(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        position_ms: u64,
        request_audio: bool,
        looping: Arc<AtomicBool>,
        playback_rate: f64,
        cancel: &CancelToken,
    ) -> Result<MediaPlayback, MediaToolError> {
        self.playback_inner(
            input,
            probe,
            edit,
            spec,
            position_ms,
            cancel,
            request_audio,
            Some(looping),
            playback_rate,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn playback_inner(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        position_ms: u64,
        cancel: &CancelToken,
        request_audio: bool,
        looping: Option<Arc<AtomicBool>>,
        playback_rate: f64,
    ) -> Result<MediaPlayback, MediaToolError> {
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        if !playback_rate.is_finite()
            || !(MIN_PLAYBACK_RATE..=MAX_PLAYBACK_RATE).contains(&playback_rate)
        {
            return Err(MediaToolError::InvalidEdit(format!(
                "playback speed must stay between {MIN_PLAYBACK_RATE}x and {MAX_PLAYBACK_RATE}x"
            )));
        }
        validate_edit_spec(probe, edit)?;
        let attempts = export_attempts(probe, edit, spec)?;
        let attempt = attempts.first().ok_or(MediaToolError::IncompleteMetadata)?;
        if spec.format == ExportFormat::WebM {
            return Err(MediaToolError::Process(
                "WebM export is not available in the bundled media tools".to_owned(),
            ));
        }
        let (planned_width, planned_height) = preview_dimensions(probe, edit, spec, attempt);
        let (width, height) = fit_playback_dimensions(planned_width, planned_height);
        let max_source_fps = if (playback_rate - 1.0).abs() < 1e-6 {
            PLAYBACK_MAX_FRAMES_PER_SECOND
        } else {
            (f64::from(PLAYBACK_MAX_FRAMES_PER_SECOND) / playback_rate)
                .floor()
                .clamp(1.0, f64::from(PLAYBACK_SLOW_MAX_SOURCE_FPS)) as u16
        };
        let frames_per_second = attempt.frames_per_second.clamp(1, max_source_fps);
        // Drop excess frames before cropping/scaling so 60–240 FPS recordings
        // don't Lanczos-scale frames that `fps=30` immediately discards, and
        // scale straight to the playback dimensions in one pass.
        let mut filter = format!("fps={frames_per_second},");
        filter.push_str(&spatial_video_filter(
            edit,
            &format!("{width}:{height}:flags=bilinear"),
        ));

        let duration_ms = probe
            .metadata
            .duration_ms
            .ok_or(MediaToolError::IncompleteMetadata)?;
        let end_position_ms = edit.trim_end_ms.unwrap_or(duration_ms);
        let start_position_ms =
            if position_ms < edit.trim_start_ms || position_ms >= end_position_ms {
                edit.trim_start_ms
            } else {
                position_ms
            };
        let timing = LapTiming {
            first_start_ms: start_position_ms,
            loop_start_ms: edit.trim_start_ms,
            end_ms: end_position_ms,
        };
        let gate = Arc::new(LapGate::new(looping));
        let processes = Arc::new(PlaybackProcesses::default());
        let audible = request_audio
            && playback_rate >= MIN_AUDIO_PLAYBACK_RATE
            && accepted_audio_is_audible(edit, attempt);
        let audio_filter = audible.then(|| audio_filter(edit, attempt)).transpose()?;
        let frame_size = usize::try_from(width)
            .ok()
            .and_then(|width| {
                usize::try_from(height)
                    .ok()
                    .and_then(|height| width.checked_mul(height))
            })
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(MediaToolError::IncompleteMetadata)?;

        // Spawn the video decoder before opening the OS audio device so video
        // seek and first-frame decode overlap audio output initialization.
        let video = PlaybackVideoCommand {
            ffmpeg: self.ffmpeg.clone(),
            input: input.to_owned(),
            filter,
            decoder_threads: playback_decoder_threads(probe.frames_per_second),
        };
        let first = processes.spawn(
            &mut video.command(timing.start_ms(0), timing.duration_ms(0)),
            "FFmpeg",
            read_playback_diagnostics,
        )?;
        let audio = if let Some(audio_filter) = audio_filter {
            match self.start_playback_audio(
                input,
                audio_filter,
                timing,
                playback_rate,
                &gate,
                &processes,
                cancel,
            ) {
                Ok(audio) => Some(audio),
                Err(error) => {
                    processes.close();
                    drop(first);
                    return Err(error);
                }
            }
        } else {
            None
        };
        let shared = Arc::new(PlaybackShared::default());
        let reader = PlaybackVideoReader {
            frame_size,
            frames_per_second,
            playback_rate,
            timing,
            audio_clock: audio.as_ref().map(|audio| audio.output.producer_control()),
            cancel: cancel.clone(),
            shared: shared.clone(),
            gate,
            processes: processes.clone(),
            command: video,
        };
        let reader = thread::spawn(move || reader.run(first));
        Ok(MediaPlayback {
            width,
            height,
            frames_per_second,
            playback_rate,
            start_position_ms,
            cancel: cancel.clone(),
            shared,
            processes,
            reader: Some(reader),
            audio,
            terminal: None,
            closed: false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn start_playback_audio(
        &self,
        input: &Path,
        accepted_filter: String,
        timing: LapTiming,
        playback_rate: f64,
        gate: &Arc<LapGate>,
        processes: &Arc<PlaybackProcesses>,
        cancel: &CancelToken,
    ) -> Result<MediaPlaybackAudio, MediaToolError> {
        let mut output = PreparedAudioOutput::prepare(cancel)?;
        let format = output.format();
        let producer = output.take_producer()?;
        let command = PlaybackAudioCommand {
            ffmpeg: self.ffmpeg.clone(),
            input: input.to_owned(),
            accepted_filter,
            playback_rate,
            format,
        };
        let first = processes.spawn(
            &mut command.command(timing.start_ms(0), timing.duration_ms(0)),
            "FFmpeg",
            read_playback_diagnostics,
        )?;
        let reader_control = output.producer_control();
        let reader_cancel = cancel.clone();
        let reader_gate = gate.clone();
        let reader_processes = processes.clone();
        let reader = thread::spawn(move || {
            let spawn_lap = |lap: u64| {
                reader_processes.spawn(
                    &mut command.command(timing.start_ms(lap), timing.duration_ms(lap)),
                    "FFmpeg",
                    read_playback_diagnostics,
                )
            };
            read_audio_laps(
                first,
                &spawn_lap,
                &reader_gate,
                timing,
                playback_rate,
                producer,
                &reader_control,
                &reader_cancel,
                format,
            );
        });
        Ok(MediaPlaybackAudio {
            output,
            reader: Some(reader),
            closed: false,
        })
    }

    /// Estimate one export with the same encode plan as [`Self::export`].
    /// Short ranges are fully encoded; longer ranges encode two sample windows.
    pub fn estimate_export_size(
        &self,
        input: &Path,
        edit: &EditSpec,
        spec: &ExportSpec,
        cancel: &CancelToken,
    ) -> Result<ExportEstimate, MediaToolError> {
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        let probe = self.probe_with_cancel(input, cancel)?;
        self.estimate_export_size_with_probe(input, &probe, edit, spec, cancel)
    }

    /// Estimate one export using a caller-supplied [`ProbeResult`], avoiding a
    /// redundant `ffprobe` spawn when the recording editor already probed `input`.
    pub fn estimate_export_size_with_probe(
        &self,
        input: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        cancel: &CancelToken,
    ) -> Result<ExportEstimate, MediaToolError> {
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        validate_edit_spec(probe, edit)?;
        let extension = match spec.format {
            ExportFormat::Mp4 => "mp4",
            ExportFormat::Gif => "gif",
            ExportFormat::WebM => {
                return Err(MediaToolError::Process(
                    "size estimates are not available for WebM".to_owned(),
                ));
            }
        };
        // Build the real attempt plan before any shortcut so invalid size
        // budgets fail the same way as an export instead of returning a size.
        drop(export_attempts(probe, edit, spec)?);
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        if export_preserves_source_bytes(probe, edit, spec) {
            return Ok(ExportEstimate {
                size_bytes: probe.metadata.size_bytes,
                exact: true,
            });
        }
        if mp4_preserves_video_stream(probe, edit, spec) && spec.max_size_bytes.is_none() {
            // Only audio is re-encoded. The copied video dominates the file,
            // so shipping behavior uses source size as an approximate result.
            return Ok(ExportEstimate {
                size_bytes: probe.metadata.size_bytes,
                exact: false,
            });
        }

        let source_duration_ms = probe
            .metadata
            .duration_ms
            .ok_or(MediaToolError::IncompleteMetadata)?;
        let trim_end_ms = edit.trim_end_ms.unwrap_or(source_duration_ms);
        let trimmed_ms = trim_end_ms - edit.trim_start_ms;
        let windows = estimate_sample_windows(edit.trim_start_ms, trimmed_ms);
        let exact = windows.len() == 1;
        let scratch = tempfile::Builder::new()
            .prefix("captures-export-estimate-")
            .tempdir()?;
        let (sampled_bytes, sampled_ms) = if windows.len() <= 1 {
            let mut sampled_bytes = 0_u64;
            let mut sampled_ms = 0_u64;
            for (index, (start_ms, window_ms)) in windows.into_iter().enumerate() {
                if cancel.is_cancelled() {
                    return Err(MediaToolError::Cancelled);
                }
                let mut sample_edit = edit.clone();
                sample_edit.trim_start_ms = start_ms;
                sample_edit.trim_end_ms = Some(start_ms + window_ms);
                let sample_spec = sampled_export_spec(spec, window_ms, trimmed_ms);
                let destination = scratch.path().join(format!("sample-{index}.{extension}"));
                // Reuse the probe instead of running ffprobe per sample.
                let outcome = self.export_with_probe_inner(
                    input,
                    &destination,
                    probe,
                    &sample_edit,
                    &sample_spec,
                    cancel,
                    |_| {},
                )?;
                sampled_bytes = sampled_bytes.saturating_add(outcome.size_bytes);
                sampled_ms = sampled_ms.saturating_add(window_ms);
            }
            (sampled_bytes, sampled_ms)
        } else {
            let scratch_path = scratch.path();
            let results: Vec<Result<(u64, u64), MediaToolError>> = thread::scope(|scope| {
                let handles: Vec<_> = windows
                    .into_iter()
                    .enumerate()
                    .map(|(index, (start_ms, window_ms))| {
                        scope.spawn(move || {
                            if cancel.is_cancelled() {
                                return Err(MediaToolError::Cancelled);
                            }
                            let mut sample_edit = edit.clone();
                            sample_edit.trim_start_ms = start_ms;
                            sample_edit.trim_end_ms = Some(start_ms + window_ms);
                            let sample_spec = sampled_export_spec(spec, window_ms, trimmed_ms);
                            let destination =
                                scratch_path.join(format!("sample-{index}.{extension}"));
                            let outcome = self.export_with_probe_inner(
                                input,
                                &destination,
                                probe,
                                &sample_edit,
                                &sample_spec,
                                cancel,
                                |_| {},
                            )?;
                            Ok((outcome.size_bytes, window_ms))
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|handle| {
                        handle.join().unwrap_or_else(|_| {
                            Err(MediaToolError::Process(
                                "export estimate worker panicked".to_owned(),
                            ))
                        })
                    })
                    .collect()
            });
            let mut sampled_bytes = 0_u64;
            let mut sampled_ms = 0_u64;
            for result in results {
                let (bytes, ms) = result?;
                sampled_bytes = sampled_bytes.saturating_add(bytes);
                sampled_ms = sampled_ms.saturating_add(ms);
            }
            (sampled_bytes, sampled_ms)
        };
        Ok(ExportEstimate {
            size_bytes: extrapolate_sampled_size(sampled_bytes, sampled_ms, trimmed_ms),
            exact,
        })
    }

    pub fn export<F>(
        &self,
        input: &Path,
        destination: &Path,
        edit: &EditSpec,
        spec: &ExportSpec,
        cancel: &CancelToken,
        mut on_progress: F,
    ) -> Result<ExportOutcome, MediaToolError>
    where
        F: FnMut(ExportProgress),
    {
        on_progress(progress(ExportStage::Preparing, 0, 0, None));
        let probe = self.probe_with_cancel(input, cancel)?;
        self.export_with_probe_inner(input, destination, &probe, edit, spec, cancel, on_progress)
    }

    /// Export using a caller-supplied [`ProbeResult`], skipping a redundant
    /// `ffprobe` run while preserving the same progress callbacks as [`Self::export`].
    #[allow(clippy::too_many_arguments)]
    pub fn export_with_probe<F>(
        &self,
        input: &Path,
        destination: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        cancel: &CancelToken,
        mut on_progress: F,
    ) -> Result<ExportOutcome, MediaToolError>
    where
        F: FnMut(ExportProgress),
    {
        on_progress(progress(ExportStage::Preparing, 0, 0, None));
        self.export_with_probe_inner(input, destination, probe, edit, spec, cancel, on_progress)
    }

    #[allow(clippy::too_many_arguments)]
    fn export_with_probe_inner<F>(
        &self,
        input: &Path,
        destination: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        cancel: &CancelToken,
        mut on_progress: F,
    ) -> Result<ExportOutcome, MediaToolError>
    where
        F: FnMut(ExportProgress),
    {
        validate_edit_spec(probe, edit)?;
        let attempts = export_attempts(probe, edit, spec)?;
        if mp4_preserves_video_stream(probe, edit, spec) {
            if cancel.is_cancelled() {
                on_progress(progress(ExportStage::Cancelled, 0, 0, None));
                return Err(MediaToolError::Cancelled);
            }
            on_progress(progress(
                ExportStage::Encoding,
                100,
                1,
                Some(if audio_edit_is_identity(edit) {
                    "Copying original recording".to_owned()
                } else {
                    "Saving audio changes".to_owned()
                }),
            ));
            if audio_edit_is_identity(edit) {
                atomic_copy(input, destination)?;
            } else {
                self.run_audio_only_export(
                    input,
                    destination,
                    edit,
                    attempts.first().ok_or(MediaToolError::IncompleteMetadata)?,
                    cancel,
                )?;
            }
            let size_bytes = fs::metadata(destination)?.len();
            on_progress(progress(ExportStage::Complete, 1_000, 1, None));
            return Ok(ExportOutcome {
                path: destination.to_path_buf(),
                size_bytes,
                attempts: 1,
            });
        }
        let max_attempts = if spec.max_size_bytes.is_some() { 4 } else { 1 };

        for (index, attempt) in attempts.into_iter().take(max_attempts).enumerate() {
            if cancel.is_cancelled() {
                on_progress(progress(ExportStage::Cancelled, 0, index as u8, None));
                return Err(MediaToolError::Cancelled);
            }
            let attempt_number = u8::try_from(index + 1).unwrap_or(u8::MAX);
            on_progress(progress(
                ExportStage::Encoding,
                100,
                attempt_number,
                Some(format!("Encoding attempt {attempt_number}")),
            ));
            let temporary =
                temporary_output_path(destination, &format!("attempt-{attempt_number}"));
            let result =
                self.run_export_attempt(input, &temporary, probe, edit, spec, &attempt, cancel);
            if let Err(error) = result {
                let _ = fs::remove_file(&temporary);
                if matches!(error, MediaToolError::Cancelled) {
                    on_progress(progress(ExportStage::Cancelled, 0, attempt_number, None));
                }
                return Err(error);
            }
            on_progress(progress(ExportStage::Verifying, 900, attempt_number, None));
            let size_bytes = fs::metadata(&temporary)?.len();
            let fits = spec
                .max_size_bytes
                .is_none_or(|maximum| size_bytes <= maximum);
            if fits {
                if let Err(error) = commit_temporary(&temporary, destination) {
                    let _ = fs::remove_file(&temporary);
                    return Err(error);
                }
                on_progress(progress(ExportStage::Complete, 1_000, attempt_number, None));
                return Ok(ExportOutcome {
                    path: destination.to_path_buf(),
                    size_bytes,
                    attempts: attempt_number,
                });
            }
            let _ = fs::remove_file(temporary);
        }

        on_progress(progress(
            ExportStage::Failed,
            1_000,
            u8::try_from(max_attempts).unwrap_or(u8::MAX),
            Some("The target is too small; trim the recording and try again.".to_owned()),
        ));
        Err(MediaToolError::UnattainableTarget)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_export_attempt(
        &self,
        input: &Path,
        output: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        attempt: &VideoAttempt,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        if spec.format == ExportFormat::Gif {
            return self.run_gif_export(
                input,
                output,
                probe.metadata.duration_ms,
                edit,
                attempt,
                cancel,
            );
        }
        if spec.format == ExportFormat::WebM {
            return Err(MediaToolError::Process(
                "WebM export is not available in the bundled media tools".to_owned(),
            ));
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            self.run_openh264_export(input, output, probe, edit, spec, attempt, cancel)
        }
        #[cfg(target_os = "macos")]
        {
            self.run_videotoolbox_export(input, output, probe, edit, spec, attempt, cancel)
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    fn run_videotoolbox_export(
        &self,
        input: &Path,
        output: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        attempt: &VideoAttempt,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        match self.run_videotoolbox_encode(
            input,
            output,
            probe,
            edit,
            spec,
            attempt,
            attempt.video_bitrate,
            cancel,
        ) {
            // Constant quality (-q:v) needs the Apple Silicon hardware encoder.
            // When that is busy, -allow_sw falls back to the software encoder,
            // which rejects the quality property. Retry once at the preset's
            // equivalent bitrate, which both encoders accept.
            Err(MediaToolError::Process(message))
                if attempt.video_bitrate.is_none()
                    && videotoolbox_rejected_rate_control(&message) =>
            {
                let _ = fs::remove_file(output);
                self.run_videotoolbox_encode(
                    input,
                    output,
                    probe,
                    edit,
                    spec,
                    attempt,
                    Some(preset_video_bitrate(attempt, spec)),
                    cancel,
                )
            }
            result => result,
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    fn run_videotoolbox_encode(
        &self,
        input: &Path,
        output: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        attempt: &VideoAttempt,
        video_bitrate: Option<u64>,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let mut command = media_command(&self.ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error", "-y"]);
        if edit.trim_start_ms > 0 {
            command.args(["-ss", &seconds(edit.trim_start_ms)]);
        }
        if attempt.has_audio {
            command.args(["-sn", "-dn"]);
        } else {
            command.args(["-an", "-sn", "-dn"]);
        }
        command.arg("-i").arg(input);
        if let Some(trim_end_ms) = edit.trim_end_ms {
            command.args([
                "-to",
                &seconds(trim_end_ms.saturating_sub(edit.trim_start_ms)),
            ]);
        }
        let (width, height) = mp4_attempt_dimensions(attempt);
        let cropped_width = edit.crop.map_or(probe.metadata.width, |crop| crop.width);
        let cropped_height = edit.crop.map_or(probe.metadata.height, |crop| crop.height);
        let scale = if (width, height) == (cropped_width, cropped_height) {
            String::new()
        } else {
            format!("scale={width}:{height}:flags=lanczos")
        };
        let video_filter = video_filter_with_scale(edit, &scale, attempt.frames_per_second);
        if !video_filter.is_empty() {
            command.args(["-vf", &video_filter]);
        }
        command.args(["-map", "0:v:0"]);
        // VideoToolbox selects hardware when it is available. Its explicit
        // software fallback keeps exports working in VMs and when the hardware
        // encoder is temporarily busy without changing the H.264 container.
        command.args(["-c:v", "h264_videotoolbox", "-allow_sw", "1"]);
        if let Some(video_bitrate) = video_bitrate {
            command.args([
                "-b:v",
                &video_bitrate.to_string(),
                "-maxrate",
                &video_bitrate.to_string(),
            ]);
        } else {
            let quality = match spec.quality {
                QualityPreset::Highest => "95",
                QualityPreset::Preserve | QualityPreset::High => "90",
                QualityPreset::Standard => "70",
                QualityPreset::Small => "50",
                QualityPreset::Tiny => "35",
            };
            command.args(["-q:v", quality]);
        }
        if attempt.has_audio {
            let audio_filter = audio_filter(edit, attempt)?;
            command.args(["-filter_complex", &audio_filter, "-map", "[audio_out]"]);
            apply_aac_encoder(
                &mut command,
                &attempt.audio_bitrate.to_string(),
                edit.audio.mono_output || attempt.force_mono,
            );
        } else {
            command.arg("-an");
        }
        command.args(["-movflags", "+faststart"]).arg(output);
        run_command(&mut command, cancel, "FFmpeg")
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[allow(clippy::too_many_arguments)]
    fn run_openh264_export(
        &self,
        input: &Path,
        output: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        attempt: &VideoAttempt,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let encoded_video = if attempt.has_audio {
            temporary_output_path(output, "openh264-video")
        } else {
            output.to_path_buf()
        };
        let encoded_audio = attempt
            .has_audio
            .then(|| temporary_output_path(output, "openh264-audio"));
        let result = if let Some(encoded_audio) = encoded_audio.as_deref() {
            // Overlap AAC audio transcoding with OpenH264 video encoding, then
            // stream-copy both tracks into the final +faststart MP4.
            let (video_res, audio_res) = std::thread::scope(|scope| {
                let audio_handle = scope.spawn(|| {
                    self.encode_openh264_audio(input, encoded_audio, edit, attempt, cancel)
                });
                let video_res = self.encode_openh264_video(
                    input,
                    &encoded_video,
                    probe,
                    edit,
                    spec,
                    attempt,
                    cancel,
                );
                let audio_res = audio_handle.join().unwrap_or_else(|_| {
                    Err(MediaToolError::Process("audio worker panicked".into()))
                });
                (video_res, audio_res)
            });
            video_res.and(audio_res).and_then(|()| {
                self.mux_openh264_streams(&encoded_video, encoded_audio, output, cancel)
            })
        } else {
            self.encode_openh264_video(input, &encoded_video, probe, edit, spec, attempt, cancel)
        };
        if result.is_err() {
            let _ = fs::remove_file(output);
        }
        if attempt.has_audio {
            let _ = fs::remove_file(encoded_video);
        }
        if let Some(encoded_audio) = encoded_audio {
            let _ = fs::remove_file(encoded_audio);
        }
        result
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[allow(clippy::too_many_arguments)]
    fn encode_openh264_video(
        &self,
        input: &Path,
        output: &Path,
        probe: &ProbeResult,
        edit: &EditSpec,
        spec: &ExportSpec,
        attempt: &VideoAttempt,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        if cancel.is_cancelled() {
            return Err(MediaToolError::Cancelled);
        }
        let (width, height) = mp4_attempt_dimensions(attempt);
        let frame_size = usize::try_from(width)
            .ok()
            .and_then(|width| {
                usize::try_from(height)
                    .ok()
                    .and_then(|height| width.checked_mul(height))
            })
            .and_then(|pixels| pixels.checked_mul(3))
            .map(|size| size / 2)
            .ok_or(MediaToolError::IncompleteMetadata)?;
        let mut writer = H264Mp4Writer::create(
            output,
            width,
            height,
            attempt.frames_per_second,
            openh264_bitrate(attempt, spec),
        )
        .map_err(|error| MediaToolError::Process(error.to_string()))?;
        let mut command = media_command(&self.ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error", "-y"]);
        if edit.trim_start_ms > 0 {
            command.args(["-ss", &seconds(edit.trim_start_ms)]);
        }
        // Cap FFmpeg decode threads to avoid ~300-400 MB extra 4K frame-pool
        // RAM and thread oversubscription against OpenH264's encoder threads.
        command
            .args(["-threads", "4", "-an", "-sn", "-dn"])
            .arg("-i")
            .arg(input);
        if let Some(trim_end_ms) = edit.trim_end_ms {
            command.args([
                "-to",
                &seconds(trim_end_ms.saturating_sub(edit.trim_start_ms)),
            ]);
        }
        let cropped_width = edit.crop.map_or(probe.metadata.width, |crop| crop.width);
        let cropped_height = edit.crop.map_or(probe.metadata.height, |crop| crop.height);
        let scale_flags = if (width, height) == (cropped_width, cropped_height) {
            "fast_bilinear"
        } else {
            "lanczos"
        };
        let video_filter = format!(
            "{},format=yuv420p",
            video_filter_with_scale(
                edit,
                &format!(
                    "scale={width}:{height}:flags={scale_flags}:out_color_matrix=bt601:out_range=tv"
                ),
                attempt.frames_per_second,
            )
        );
        command
            .args(["-vf", &video_filter, "-map", "0:v:0", "-an"])
            .args(["-pix_fmt", "yuv420p", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|error| map_spawn_error(error, "FFmpeg"))?;
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(MediaToolError::Process(
                "failed to read decoded video frames".to_owned(),
            ));
        };
        let Some(mut stderr) = child.stderr.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(MediaToolError::Process(
                "failed to capture media tool errors".to_owned(),
            ));
        };
        let mut stderr_reader = Some(thread::spawn(move || {
            read_bounded_diagnostics(&mut stderr, PLAYBACK_MAX_DIAGNOSTIC_BYTES)
        }));
        let (frame_tx, frame_rx) =
            std::sync::mpsc::sync_channel::<Result<Vec<u8>, MediaToolError>>(3);
        let (recycle_tx, recycle_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(3);
        let _ = recycle_tx.send(vec![0_u8; frame_size]);
        let _ = recycle_tx.send(vec![0_u8; frame_size]);
        let _ = recycle_tx.send(vec![0_u8; frame_size]);
        let reader_cancel = cancel.clone();
        let mut frame_reader = Some(thread::spawn(move || {
            while let Ok(mut buf) = recycle_rx.recv() {
                if reader_cancel.is_cancelled() {
                    break;
                }
                match read_complete_frame(&mut stdout, &mut buf) {
                    Ok(true) => {
                        if frame_tx.send(Ok(buf)).is_err() {
                            break;
                        }
                    }
                    Ok(false) => break,
                    Err(error) => {
                        let _ = frame_tx.send(Err(error.into()));
                        break;
                    }
                }
            }
        }));
        let mut frame_index = 0_u64;
        let result = (|| -> Result<(), MediaToolError> {
            loop {
                if cancel.is_cancelled() {
                    return Err(MediaToolError::Cancelled);
                }
                match frame_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Ok(frame)) => {
                        let timestamp_ms = frame_index.saturating_mul(1_000)
                            / u64::from(attempt.frames_per_second);
                        let encode_result = writer
                            .encode_i420(&frame, timestamp_ms)
                            .map_err(|error| MediaToolError::Process(error.to_string()));
                        let _ = recycle_tx.try_send(frame);
                        encode_result?;
                        frame_index = frame_index.saturating_add(1);
                    }
                    Ok(Err(error)) => return Err(error),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            drop(recycle_tx);
            if let Some(reader) = frame_reader.take() {
                let _ = reader.join();
            }
            let status = child.wait()?;
            let stderr = stderr_reader
                .take()
                .ok_or_else(|| {
                    MediaToolError::Process("media tool error reader was missing".to_owned())
                })?
                .join()
                .map_err(|_| {
                    MediaToolError::Process("media tool error reader panicked".to_owned())
                })??;
            complete_child(status, &stderr)?;
            let duration_ms =
                frame_index.saturating_mul(1_000) / u64::from(attempt.frames_per_second);
            writer
                .finish(duration_ms.max(1))
                .map_err(|error| MediaToolError::Process(error.to_string()))?;
            Ok(())
        })();
        if result.is_err() {
            drop(frame_rx);
            let _ = child.kill();
            let _ = child.wait();
            if let Some(reader) = frame_reader.take() {
                let _ = reader.join();
            }
            if let Some(stderr_reader) = stderr_reader.take() {
                let _ = stderr_reader.join();
            }
            let _ = fs::remove_file(output);
        }
        result
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn encode_openh264_audio(
        &self,
        input: &Path,
        encoded_audio: &Path,
        edit: &EditSpec,
        attempt: &VideoAttempt,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let mut command = media_command(&self.ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error", "-y"]);
        if edit.trim_start_ms > 0 {
            command.args(["-ss", &seconds(edit.trim_start_ms)]);
        }
        command.args(["-vn", "-sn", "-dn"]).arg("-i").arg(input);
        if let Some(trim_end_ms) = edit.trim_end_ms {
            command.args([
                "-t",
                &seconds(trim_end_ms.saturating_sub(edit.trim_start_ms)),
            ]);
        }
        let audio_filter = audio_filter(edit, attempt)?;
        command.args(["-filter_complex", &audio_filter, "-map", "[audio_out]"]);
        apply_aac_encoder(
            &mut command,
            &attempt.audio_bitrate.to_string(),
            edit.audio.mono_output || attempt.force_mono,
        );
        command.arg(encoded_audio);
        run_command(&mut command, cancel, "FFmpeg")
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn mux_openh264_streams(
        &self,
        encoded_video: &Path,
        encoded_audio: &Path,
        output: &Path,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let mut command = media_command(&self.ffmpeg);
        command
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-an", "-sn", "-dn", "-i"])
            .arg(encoded_video)
            .args(["-vn", "-sn", "-dn", "-i"])
            .arg(encoded_audio)
            .args([
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c",
                "copy",
                "-movflags",
                "+faststart",
            ])
            .arg(output);
        run_command(&mut command, cancel, "FFmpeg")
    }

    fn run_audio_only_export(
        &self,
        input: &Path,
        destination: &Path,
        edit: &EditSpec,
        attempt: &VideoAttempt,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        let temporary = temporary_output_path(destination, "audio-edit");
        let mut command = media_command(&self.ffmpeg);
        command
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(input)
            .args(["-map", "0:v:0", "-c:v", "copy"]);
        if attempt.has_audio {
            let audio_filter = audio_filter(edit, attempt)?;
            command.args(["-filter_complex", &audio_filter, "-map", "[audio_out]"]);
            apply_aac_encoder(
                &mut command,
                &attempt.audio_bitrate.to_string(),
                edit.audio.mono_output || attempt.force_mono,
            );
        } else {
            command.arg("-an");
        }
        command.args(["-movflags", "+faststart"]).arg(&temporary);
        let result = run_command(&mut command, cancel, "FFmpeg")
            .and_then(|()| commit_temporary(&temporary, destination));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    fn run_gif_export(
        &self,
        input: &Path,
        output: &Path,
        source_duration_ms: Option<u64>,
        edit: &EditSpec,
        attempt: &VideoAttempt,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        // The trim limits what is read, so the palette sees only kept frames
        // and FFmpeg stops decoding at the trim's end.
        let trimmed = |command: &mut Command| {
            if edit.trim_start_ms > 0 {
                command.args(["-ss", &seconds(edit.trim_start_ms)]);
            }
            if let Some(trim_end_ms) = edit.trim_end_ms {
                command.args([
                    "-t",
                    &seconds(trim_end_ms.saturating_sub(edit.trim_start_ms)),
                ]);
            }
            command.args(["-an", "-sn", "-dn"]).arg("-i").arg(input);
        };
        let duration_ms = edit
            .trim_end_ms
            .or(source_duration_ms)
            .map(|end| end.saturating_sub(edit.trim_start_ms));
        let estimated_buffer_bytes = duration_ms.and_then(|ms| {
            ms.div_ceil(1_000)
                .checked_add(1)?
                .checked_mul(u64::from(attempt.frames_per_second))?
                .checked_mul(u64::from(attempt.width))?
                .checked_mul(u64::from(attempt.height))?
                .checked_mul(4)
        });
        let frames = gif_export_filter(edit, attempt);
        self.encode_gif(
            &trimmed,
            &frames,
            attempt.gif_colors,
            estimated_buffer_bytes,
            output,
            cancel,
        )
    }

    /// Short GIFs (comparison previews, size-estimate windows, and clips whose
    /// buffered RGBA frames fit within 64 MiB) use a single `split` filtergraph
    /// to avoid decoding, cropping, and Lanczos-scaling every frame twice.
    /// Longer GIFs fall back to two FFmpeg runs via `palette.png` so memory
    /// stays flat instead of queuing hundreds of megabytes in `paletteuse`.
    /// Both paths produce the same palette and output bytes.
    fn encode_gif(
        &self,
        input: &dyn Fn(&mut Command),
        frames: &str,
        max_colors: u16,
        estimated_buffer_bytes: Option<u64>,
        output: &Path,
        cancel: &CancelToken,
    ) -> Result<(), MediaToolError> {
        const SINGLE_PASS_GIF_BUFFER_LIMIT: u64 = 64 * 1024 * 1024;
        if estimated_buffer_bytes.is_some_and(|bytes| bytes <= SINGLE_PASS_GIF_BUFFER_LIMIT) {
            let mut command = media_command(&self.ffmpeg);
            command.args(["-hide_banner", "-loglevel", "error", "-y"]);
            input(&mut command);
            command
                .args([
                    "-filter_complex",
                    &format!(
                        "[0:v]{frames},split[s0][s1];[s0]palettegen=max_colors={max_colors}:stats_mode=full[p];[s1][p]paletteuse=dither=sierra2_4a:diff_mode=rectangle"
                    ),
                    "-loop",
                    "0",
                ])
                .arg(output);
            return run_command(&mut command, cancel, "FFmpeg");
        }
        let palette = temporary_output_path(output, "palette").with_extension("png");
        let mut command = media_command(&self.ffmpeg);
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-an",
            "-sn",
            "-dn",
        ]);
        input(&mut command);
        command
            .args([
                "-vf",
                &format!("{frames},palettegen=max_colors={max_colors}:stats_mode=full"),
                "-frames:v",
                "1",
                "-update",
                "1",
            ])
            .arg(&palette);
        let result = run_command(&mut command, cancel, "FFmpeg").and_then(|()| {
            let mut command = media_command(&self.ffmpeg);
            command.args(["-hide_banner", "-loglevel", "error", "-y", "-an", "-sn", "-dn"]);
            input(&mut command);
            command
                .arg("-i")
                .arg(&palette)
                .args([
                    "-filter_complex",
                    &format!(
                        "[0:v]{frames}[frames];[frames][1:v]paletteuse=dither=sierra2_4a:diff_mode=rectangle"
                    ),
                    "-loop",
                    "0",
                ])
                .arg(output);
            run_command(&mut command, cancel, "FFmpeg")
        });
        let _ = fs::remove_file(palette);
        result
    }
}

#[derive(Clone, Copy, Debug)]
struct VideoAttempt {
    width: u32,
    height: u32,
    frames_per_second: u16,
    video_bitrate: Option<u64>,
    audio_bitrate: u64,
    has_audio: bool,
    system_audio: bool,
    microphone_audio: bool,
    audio_stream_count: usize,
    force_mono: bool,
    gif_colors: u16,
}

#[derive(Clone, Copy, Debug, Default)]
struct AttemptAudio {
    has_audio: bool,
    system_audio: bool,
    microphone_audio: bool,
    stream_count: usize,
}

fn accepted_audio_is_audible(edit: &EditSpec, attempt: &VideoAttempt) -> bool {
    attempt.has_audio
        && ((attempt.system_audio
            && !edit.audio.mute_system_audio
            && edit.audio.system_volume.clamp(0.0, 2.0) > 0.0)
            || (attempt.microphone_audio
                && !edit.audio.mute_microphone
                && edit.audio.microphone_volume.clamp(0.0, 2.0) > 0.0))
}

fn scaled_wall_ms(source_ms: u64, playback_rate: f64) -> u64 {
    ((source_ms as f64) / playback_rate)
        .round()
        .clamp(0.0, u64::MAX as f64) as u64
}

fn playback_audio_filter_at_rate(
    accepted_filter: &str,
    playback_duration_ms: u64,
    playback_rate: f64,
) -> String {
    if (playback_rate - 1.0).abs() < 1e-6 {
        format!(
            "{accepted_filter};[audio_out]apad,atrim=duration={},asetpts=N/SR/TB[playback_audio]",
            seconds(playback_duration_ms)
        )
    } else {
        let wall_duration_ms = scaled_wall_ms(playback_duration_ms, playback_rate).max(1);
        format!(
            "{accepted_filter};[audio_out]apad,atrim=duration={},atempo={playback_rate:.4},apad,atrim=duration={},asetpts=N/SR/TB[playback_audio]",
            seconds(playback_duration_ms),
            seconds(wall_duration_ms),
        )
    }
}

fn export_attempts(
    probe: &ProbeResult,
    edit: &EditSpec,
    spec: &ExportSpec,
) -> Result<Vec<VideoAttempt>, MediaToolError> {
    let cropped_width = edit.crop.map_or(probe.metadata.width, |crop| crop.width);
    let cropped_height = edit.crop.map_or(probe.metadata.height, |crop| crop.height);
    let source_width = edit.output_width.unwrap_or(cropped_width);
    let source_height = edit.output_height.unwrap_or(cropped_height);
    let source_fps = if spec.format == ExportFormat::Gif {
        spec.frames_per_second.unwrap_or(15).clamp(1, 30)
    } else {
        // The recording's own rate, so a 144 FPS take exports at 144.
        spec.frames_per_second
            .or(probe.frames_per_second)
            .unwrap_or(30)
            .clamp(15, 240)
    };
    let source_has_microphone_audio = edit.audio.source_has_microphone_audio;
    let source_has_system_audio =
        edit.audio.source_has_system_audio || (probe.has_audio && !source_has_microphone_audio);
    let has_audio = probe.has_audio
        && ((source_has_system_audio && !edit.audio.mute_system_audio)
            || (source_has_microphone_audio && !edit.audio.mute_microphone))
        && spec.format != ExportFormat::Gif;
    let duration_ms = edit
        .trim_end_ms
        .unwrap_or(
            probe
                .metadata
                .duration_ms
                .ok_or(MediaToolError::IncompleteMetadata)?,
        )
        .saturating_sub(edit.trim_start_ms);
    let gif_colors = spec.gif_max_colors.unwrap_or(256).clamp(64, 256);
    let source_audio = AttemptAudio {
        has_audio,
        system_audio: source_has_system_audio,
        microphone_audio: source_has_microphone_audio,
        stream_count: probe.audio_stream_count,
    };

    if spec.format == ExportFormat::Gif {
        // Fit the last retry by width, using the same even-dimension rules as
        // the first attempt. Custom output must not lose its aspect ratio.
        let (retry_height, retry_width) = fit_even(source_height, source_width, 320);
        return Ok(vec![
            video_attempt(
                (source_width, source_height),
                source_fps,
                None,
                0,
                AttemptAudio::default(),
                gif_colors,
            ),
            video_attempt(
                (source_width, source_height),
                source_fps,
                None,
                0,
                AttemptAudio::default(),
                gif_colors.min(128),
            ),
            video_attempt(
                (source_width, source_height),
                source_fps.min(12),
                None,
                0,
                AttemptAudio::default(),
                gif_colors.min(96),
            ),
            video_attempt(
                (retry_width, retry_height),
                source_fps.min(8),
                None,
                0,
                AttemptAudio::default(),
                gif_colors.min(64),
            ),
        ]);
    }

    let Some(max_size_bytes) = spec.max_size_bytes else {
        return Ok(vec![video_attempt(
            (source_width, source_height),
            source_fps,
            None,
            128_000,
            source_audio,
            gif_colors,
        )]);
    };
    let budget = calculate_size_budget(max_size_bytes, duration_ms, has_audio)?;
    let dimensions = [
        fit_even(source_width, source_height, source_height),
        fit_even(source_width, source_height, source_height),
        fit_even(source_width, source_height, 720),
        fit_even(source_width, source_height, 480),
    ];
    let frames = [source_fps, source_fps, source_fps.min(30), 15];
    let video_bitrates = [
        budget.video_bitrate,
        (budget.video_bitrate.saturating_mul(85) / 100).max(MIN_VIDEO_BITRATE),
        (budget.video_bitrate.saturating_mul(70) / 100).max(MIN_VIDEO_BITRATE),
        (budget.video_bitrate.saturating_mul(60) / 100).max(MIN_VIDEO_BITRATE),
    ];
    let audio_bitrates = [
        budget.audio_bitrate,
        budget.audio_bitrate,
        budget.audio_bitrate,
        if has_audio {
            budget.audio_bitrate.clamp(MIN_AUDIO_BITRATE, 64_000)
        } else {
            0
        },
    ];
    Ok((0..4)
        .map(|index| {
            let mut attempt = video_attempt(
                dimensions[index],
                frames[index],
                Some(video_bitrates[index]),
                audio_bitrates[index],
                source_audio,
                gif_colors,
            );
            attempt.force_mono = has_audio && index == 3;
            attempt
        })
        .collect())
}

fn video_attempt(
    dimensions: (u32, u32),
    frames_per_second: u16,
    video_bitrate: Option<u64>,
    audio_bitrate: u64,
    audio: AttemptAudio,
    gif_colors: u16,
) -> VideoAttempt {
    let (width, height) = fit_even(dimensions.0, dimensions.1, dimensions.1);
    VideoAttempt {
        width,
        height,
        frames_per_second,
        video_bitrate,
        audio_bitrate,
        has_audio: audio.has_audio,
        system_audio: audio.system_audio,
        microphone_audio: audio.microphone_audio,
        audio_stream_count: audio.stream_count,
        force_mono: false,
        gif_colors,
    }
}

fn mp4_preserves_video_stream(probe: &ProbeResult, edit: &EditSpec, spec: &ExportSpec) -> bool {
    probe.metadata.kind == MediaKind::Video
        && probe.metadata.mime_type == "video/mp4"
        && spec.format == ExportFormat::Mp4
        && spec.quality == QualityPreset::Preserve
        && visual_edit_is_identity(probe, edit)
        && spec
            .max_size_bytes
            .is_none_or(|maximum| probe.metadata.size_bytes <= maximum)
}

/// Return the exact FFmpeg video filter string that `extract_preview_frame`
/// applies for `(edit, spec)`. Callers can cache decoded preview frames by
/// `(position_ms, filter)` to skip spawning FFmpeg on non-visual edits.
pub fn preview_frame_filter(
    probe: &ProbeResult,
    edit: &EditSpec,
    spec: &ExportSpec,
) -> Result<String, MediaToolError> {
    validate_edit_spec(probe, edit)?;
    let attempts = export_attempts(probe, edit, spec)?;
    let attempt = attempts.first().ok_or(MediaToolError::IncompleteMetadata)?;
    preview_video_filter(probe, edit, spec, attempt)
}

fn preview_video_filter(
    probe: &ProbeResult,
    edit: &EditSpec,
    spec: &ExportSpec,
    attempt: &VideoAttempt,
) -> Result<String, MediaToolError> {
    match spec.format {
        ExportFormat::WebM => Err(MediaToolError::Process(
            "WebM export is not available in the bundled media tools".to_owned(),
        )),
        ExportFormat::Gif => Ok(spatial_video_filter(edit, &gif_scale_filter(edit, attempt))),
        ExportFormat::Mp4 => {
            let (width, height) = if mp4_preserves_video_stream(probe, edit, spec) {
                (probe.metadata.width, probe.metadata.height)
            } else {
                mp4_attempt_dimensions(attempt)
            };
            Ok(spatial_video_filter(
                edit,
                &format!("{width}:{height}:flags=lanczos"),
            ))
        }
    }
}

fn preview_dimensions(
    probe: &ProbeResult,
    edit: &EditSpec,
    spec: &ExportSpec,
    attempt: &VideoAttempt,
) -> (u32, u32) {
    match spec.format {
        ExportFormat::Gif if edit.output_width.is_none() => {
            let source_width = edit.crop.map_or(probe.metadata.width, |crop| crop.width);
            let source_height = edit.crop.map_or(probe.metadata.height, |crop| crop.height);
            let width = attempt.width.min(source_width);
            let scaled_height =
                f64::from(source_height) * f64::from(width) / f64::from(source_width);
            (width, nearest_even(scaled_height))
        }
        ExportFormat::Gif => (attempt.width, attempt.height),
        ExportFormat::Mp4 if mp4_preserves_video_stream(probe, edit, spec) => {
            (probe.metadata.width, probe.metadata.height)
        }
        ExportFormat::Mp4 => mp4_attempt_dimensions(attempt),
        ExportFormat::WebM => (attempt.width, attempt.height),
    }
}

fn nearest_even(value: f64) -> u32 {
    ((value / 2.0).round().max(1.0) as u32).saturating_mul(2)
}

fn fit_playback_dimensions(width: u32, height: u32) -> (u32, u32) {
    let scale = (f64::from(PLAYBACK_MAX_WIDTH) / f64::from(width))
        .min(f64::from(PLAYBACK_MAX_HEIGHT) / f64::from(height))
        .min(1.0);
    if scale >= 1.0 {
        return (width, height);
    }
    (
        nearest_even(f64::from(width) * scale),
        nearest_even(f64::from(height) * scale),
    )
}

fn spatial_video_filter(edit: &EditSpec, scale: &str) -> String {
    let mut filters = Vec::new();
    if let Some(crop) = edit.crop {
        filters.push(format!(
            "crop={}:{}:{}:{}",
            crop.width, crop.height, crop.x, crop.y
        ));
    }
    filters.push(format!("scale={scale}"));
    filters.join(",")
}

/// Validate one edit against already-probed source metadata. Callers that retain
/// a trusted probe can use this without duplicating trim/crop/output rules.
pub fn validate_edit_spec(probe: &ProbeResult, edit: &EditSpec) -> Result<(), MediaToolError> {
    let duration_ms = probe
        .metadata
        .duration_ms
        .ok_or(MediaToolError::IncompleteMetadata)?;
    let trim_end_ms = edit.trim_end_ms.unwrap_or(duration_ms);
    if edit.trim_start_ms >= trim_end_ms || trim_end_ms > duration_ms {
        return Err(MediaToolError::InvalidEdit(
            "trim bounds must select time within the source recording".to_owned(),
        ));
    }

    if let Some(crop) = edit.crop {
        let right = crop.x.checked_add(crop.width);
        let bottom = crop.y.checked_add(crop.height);
        if crop.width < 2
            || crop.height < 2
            || right.is_none_or(|value| value > probe.metadata.width)
            || bottom.is_none_or(|value| value > probe.metadata.height)
        {
            return Err(MediaToolError::InvalidEdit(
                "crop bounds must stay within the source recording".to_owned(),
            ));
        }
    }

    match (edit.output_width, edit.output_height) {
        (None, None) => {}
        (Some(width), Some(height)) if width >= 2 && height >= 2 => {}
        _ => {
            return Err(MediaToolError::InvalidEdit(
                "output width and height must both be at least two pixels".to_owned(),
            ));
        }
    }
    Ok(())
}

/// Validate an export against trusted source metadata without probing or
/// encoding. This builds the same retry plan used by export and estimation.
pub fn validate_export_spec(
    probe: &ProbeResult,
    edit: &EditSpec,
    spec: &ExportSpec,
) -> Result<(), MediaToolError> {
    validate_edit_spec(probe, edit)?;
    drop(export_attempts(probe, edit, spec)?);
    Ok(())
}

/// True when [`MediaToolchain::export`] would copy the source file unchanged,
/// so the saved file's size equals the source size exactly.
pub fn export_preserves_source_bytes(
    probe: &ProbeResult,
    edit: &EditSpec,
    spec: &ExportSpec,
) -> bool {
    mp4_preserves_video_stream(probe, edit, spec) && audio_edit_is_identity(edit)
}

/// True when the edit leaves the video stream untouched (no trim, crop, or
/// resize), so a Preserve-quality MP4 export copies it instead of re-encoding.
pub fn visual_edit_is_identity(probe: &ProbeResult, edit: &EditSpec) -> bool {
    edit.trim_start_ms == 0
        && edit
            .trim_end_ms
            .is_none_or(|end| Some(end) == probe.metadata.duration_ms)
        && edit.crop.is_none()
        && edit.output_width.is_none()
        && edit.output_height.is_none()
}

fn audio_edit_is_identity(edit: &EditSpec) -> bool {
    !edit.audio.mute_system_audio
        && !edit.audio.mute_microphone
        && !edit.audio.mono_output
        && (edit.audio.system_volume - 1.0).abs() < f32::EPSILON
        && (edit.audio.microphone_volume - 1.0).abs() < f32::EPSILON
}

fn fit_even(width: u32, height: u32, maximum_height: u32) -> (u32, u32) {
    let scale = if height > maximum_height {
        f64::from(maximum_height) / f64::from(height)
    } else {
        1.0
    };
    let width = (f64::from(width) * scale).round().max(2.0) as u32 & !1;
    let height = (f64::from(height) * scale).round().max(2.0) as u32 & !1;
    (width, height)
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn fit_openh264_dimensions(width: u32, height: u32) -> (u32, u32) {
    let (maximum_width, maximum_height) = if width >= height {
        (3_840.0, 2_160.0)
    } else {
        (2_160.0, 3_840.0)
    };
    let scale = (maximum_width / f64::from(width.max(1)))
        .min(maximum_height / f64::from(height.max(1)))
        .min(1.0);
    (
        ((f64::from(width) * scale).floor() as u32 & !1).max(2),
        ((f64::from(height) * scale).floor() as u32 & !1).max(2),
    )
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn mp4_attempt_dimensions(attempt: &VideoAttempt) -> (u32, u32) {
    fit_openh264_dimensions(attempt.width, attempt.height)
}

#[cfg(target_os = "macos")]
const fn mp4_attempt_dimensions(attempt: &VideoAttempt) -> (u32, u32) {
    (attempt.width, attempt.height)
}

/// Windows/Linux capture masters use 12% bits-per-pixel (`recording_bitrate`
/// in captures-recording-xcap). Compress re-encodes must stay at or below
/// that so a quality preset cannot enlarge the file.
const CAPTURE_MASTER_BITS_PER_PIXEL_PERCENT: u64 = 12;

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn openh264_bitrate(attempt: &VideoAttempt, spec: &ExportSpec) -> u32 {
    u32::try_from(preset_video_bitrate(attempt, spec)).unwrap_or(50_000_000)
}

/// The attempt's size-target bitrate, or a bits-per-pixel estimate for its
/// quality preset when the encoder needs a rate instead of constant quality.
fn preset_video_bitrate(attempt: &VideoAttempt, spec: &ExportSpec) -> u64 {
    let bits_per_pixel_percent = match spec.quality {
        QualityPreset::Preserve => CAPTURE_MASTER_BITS_PER_PIXEL_PERCENT,
        // Modest cut under the capture master. Must stay below 12% or Highest
        // is a larger, lossier file than the recording it came from.
        QualityPreset::Highest => 10,
        QualityPreset::High => 8,
        QualityPreset::Standard => 6,
        QualityPreset::Small => 5,
        QualityPreset::Tiny => 3,
    };
    let estimated = u64::from(attempt.width)
        .saturating_mul(u64::from(attempt.height))
        .saturating_mul(u64::from(attempt.frames_per_second))
        .saturating_mul(bits_per_pixel_percent)
        / 100;
    let bitrate = attempt.video_bitrate.unwrap_or(estimated);
    bitrate.clamp(250_000, 50_000_000)
}

/// FFmpeg reports a VideoToolbox session that rejects its quality or bitrate
/// property (kVTPropertyNotSupportedErr) with this message in either mode.
#[cfg(target_os = "macos")]
fn videotoolbox_rejected_rate_control(message: &str) -> bool {
    message.contains("Error setting bitrate property")
}

fn apply_aac_encoder(command: &mut Command, bitrate: &str, mono: bool) {
    command.args([
        "-c:a",
        "aac",
        "-b:a",
        bitrate,
        "-ch_layout:a",
        aac_encoder_channel_layout(mono),
    ]);
}

fn aac_encoder_channel_layout(mono: bool) -> &'static str {
    if mono { "mono" } else { "stereo" }
}

/// Native AAC rejects a 1-channel Front Left layout, which is how FFmpeg
/// labels many microphone captures. Relabel those sources as centered mono
/// before expanding to stereo so the signal is in both ears; going straight
/// to stereo can keep Front Left identity (left channel only). Do not run
/// this on stereo system audio, which would collapse left/right.
fn aac_centered_stereo_layout_filter() -> &'static str {
    ",aformat=sample_fmts=fltp:channel_layouts=mono,aformat=channel_layouts=stereo"
}

fn aac_stereo_layout_filter() -> &'static str {
    ",aformat=sample_fmts=fltp:channel_layouts=stereo"
}

fn aac_mono_layout_filter() -> &'static str {
    ",aformat=sample_fmts=fltp:channel_layouts=mono"
}

fn aac_output_layout_filter(mono: bool) -> &'static str {
    if mono {
        aac_mono_layout_filter()
    } else {
        aac_stereo_layout_filter()
    }
}

fn recording_segment_audio_graph(
    duration: &str,
    audio: RecordingAudioLayout,
    system_audio_input: Option<usize>,
    microphone_input: Option<usize>,
    embedded_system_audio: bool,
    system_audio_offset_ms: i64,
    microphone_offset_ms: i64,
) -> (Vec<String>, Vec<(&'static str, &'static str)>) {
    let mut filters = Vec::new();
    let mut audio_labels = Vec::new();
    let independent_tracks = audio.system_audio && audio.microphone_audio;
    let system_layout = aac_stereo_layout_filter();
    let microphone_layout = aac_centered_stereo_layout_filter();
    let system_output = if independent_tracks {
        "[system-source]"
    } else {
        "[system]"
    };
    let microphone_output = if independent_tracks {
        "[microphone-source]"
    } else {
        "[microphone]"
    };
    if audio.system_audio {
        if let Some(input) = system_audio_input {
            let delay = system_audio_offset_ms.max(0);
            filters.push(format!(
                "[{input}:a:0]adelay={delay}:all=1,aresample=48000:async=1:first_pts=0,apad,atrim=duration={duration}{system_layout}{system_output}"
            ));
        } else if embedded_system_audio {
            filters.push(format!(
                "[0:a:0]aresample=48000:async=1:first_pts=0,apad,atrim=duration={duration}{system_layout}{system_output}"
            ));
        } else {
            filters.push(format!(
                "anullsrc=r=48000:cl=stereo,atrim=duration={duration}{system_layout}{system_output}"
            ));
        }
        audio_labels.push(("[system]", "System Audio"));
    }
    if audio.microphone_audio {
        if let Some(input) = microphone_input {
            let delay = microphone_offset_ms.max(0);
            filters.push(format!(
                "[{input}:a:0]adelay={delay}:all=1,aresample=48000:async=1:first_pts=0,apad,atrim=duration={duration}{microphone_layout}{microphone_output}"
            ));
        } else {
            filters.push(format!(
                "anullsrc=r=48000:cl=stereo,atrim=duration={duration}{microphone_layout}{microphone_output}"
            ));
        }
        audio_labels.push(("[microphone]", "Microphone"));
    }

    if independent_tracks {
        filters.push("[system-source]asplit=2[system-playback][system]".to_owned());
        filters.push("[microphone-source]asplit=2[microphone-playback][microphone]".to_owned());
        filters.push(
            "[system-playback][microphone-playback]amix=inputs=2:normalize=0:dropout_transition=0[playback]".to_owned(),
        );
        audio_labels.insert(0, ("[playback]", "System Audio + Microphone"));
    }

    (filters, audio_labels)
}

fn video_filter_with_scale(edit: &EditSpec, scale: &str, fps: u16) -> String {
    let mut filters = Vec::with_capacity(3);
    filters.push(format!("fps={fps}"));
    if let Some(crop) = edit.crop {
        filters.push(format!(
            "crop={}:{}:{}:{}",
            crop.width, crop.height, crop.x, crop.y
        ));
    }
    if !scale.is_empty() {
        filters.push(scale.to_owned());
    }
    filters.join(",")
}

fn audio_filter(edit: &EditSpec, attempt: &VideoAttempt) -> Result<String, MediaToolError> {
    let audio = &edit.audio;
    let mono_output = audio.mono_output || attempt.force_mono;
    if attempt.system_audio && attempt.microphone_audio && attempt.audio_stream_count < 2 {
        let unchanged = !audio.mute_system_audio
            && !audio.mute_microphone
            && (audio.system_volume - audio.microphone_volume).abs() < f32::EPSILON;
        if !unchanged {
            return Err(MediaToolError::SeparateAudioUnavailable);
        }
        let volume = audio.system_volume.clamp(0.0, 2.0);
        return Ok(single_audio_filter(0, volume, mono_output));
    }

    let mut filters = Vec::new();
    let mut labels = Vec::new();
    let separate_track_offset = usize::from(
        attempt.system_audio && attempt.microphone_audio && attempt.audio_stream_count >= 3,
    );
    if attempt.system_audio && !audio.mute_system_audio {
        filters.push(format!(
            "[0:a:{separate_track_offset}]volume={:.3},aresample=48000:async=1:first_pts=0[system_edit]",
            audio.system_volume.clamp(0.0, 2.0)
        ));
        labels.push("[system_edit]");
    }
    if attempt.microphone_audio && !audio.mute_microphone {
        let index = separate_track_offset + usize::from(attempt.system_audio);
        filters.push(format!(
            "[0:a:{index}]volume={:.3},aresample=48000:async=1:first_pts=0{}[microphone_edit]",
            audio.microphone_volume.clamp(0.0, 2.0),
            aac_centered_stereo_layout_filter()
        ));
        labels.push("[microphone_edit]");
    }
    match labels.as_slice() {
        [] => Err(MediaToolError::IncompleteMetadata),
        [label] => {
            filters.push(format!(
                "{label}anull{}[audio_out]",
                aac_output_layout_filter(mono_output)
            ));
            Ok(filters.join(";"))
        }
        _ => {
            filters.push(format!(
                "{}amix=inputs={}:normalize=0{}[audio_out]",
                labels.join(""),
                labels.len(),
                aac_output_layout_filter(mono_output)
            ));
            Ok(filters.join(";"))
        }
    }
}

fn single_audio_filter(index: usize, volume: f32, mono: bool) -> String {
    format!(
        "[0:a:{index}]volume={volume:.3},aresample=48000:async=1:first_pts=0{}[audio_out]",
        aac_output_layout_filter(mono)
    )
}

fn gif_export_filter(edit: &EditSpec, attempt: &VideoAttempt) -> String {
    let crop = edit.crop.map_or_else(String::new, |crop| {
        format!("crop={}:{}:{}:{},", crop.width, crop.height, crop.x, crop.y)
    });
    let scale = gif_scale_filter(edit, attempt);
    format!("fps={},{}scale={scale}", attempt.frames_per_second, crop)
}

fn gif_scale_filter(edit: &EditSpec, attempt: &VideoAttempt) -> String {
    if edit.output_width.zip(edit.output_height).is_some() {
        format!(
            "{}:{}:flags=lanczos,setsar=1",
            attempt.width, attempt.height
        )
    } else {
        format!("'min({},iw)':-2:flags=lanczos", attempt.width)
    }
}

fn gif_filter(frames_per_second: u16, max_width: u32) -> String {
    format!("fps={frames_per_second},scale='min({max_width},iw)':-2:flags=lanczos")
}

fn read_capped(mut reader: impl Read, max: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let count = reader.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        let keep = count.min(max.saturating_add(1).saturating_sub(bytes.len()));
        bytes.extend_from_slice(&chunk[..keep]);
    }
    Ok(bytes)
}

fn run_command(
    command: &mut Command,
    cancel: &CancelToken,
    tool: &'static str,
) -> Result<(), MediaToolError> {
    if cancel.is_cancelled() {
        return Err(MediaToolError::Cancelled);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| map_spawn_error(error, tool))?;
    let mut stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(MediaToolError::Process(
                "failed to capture media tool errors".to_owned(),
            ));
        }
    };
    let done = Arc::new((Mutex::new(false), Condvar::new()));
    let done_stderr = Arc::clone(&done);
    let stderr_reader = thread::spawn(move || {
        let result = read_bounded_diagnostics(&mut stderr, PLAYBACK_MAX_DIAGNOSTIC_BYTES);
        if let Ok(mut finished) = done_stderr.0.lock() {
            *finished = true;
            done_stderr.1.notify_all();
        }
        result
    });
    let mut exit_poll = ExitPoll::default();
    loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_reader.join();
            return Err(MediaToolError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let stderr = stderr_reader.join().map_err(|_| {
                    MediaToolError::Process("media tool error reader panicked".to_owned())
                })??;
                return complete_child(status, &stderr);
            }
            Ok(None) => exit_poll.wait_or_notify(&done),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_reader.join();
                return Err(error.into());
            }
        }
    }
}

fn rgba_frame_byte_len(width: u32, height: u32) -> Result<usize, MediaToolError> {
    let bytes = usize::try_from(width)
        .ok()
        .and_then(|width| {
            usize::try_from(height)
                .ok()
                .and_then(|height| width.checked_mul(height))
        })
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(MediaToolError::IncompleteMetadata)?;
    if bytes == 0 || bytes as u64 > PREVIEW_MAX_RGBA_BYTES {
        return Err(MediaToolError::Process(
            "decoded preview frame exceeds the byte limit".to_owned(),
        ));
    }
    Ok(bytes)
}

fn run_command_stdout_bounded(
    command: &mut Command,
    max_stdout_bytes: usize,
    initial_capacity: usize,
    cancel: &CancelToken,
    tool: &'static str,
) -> Result<Vec<u8>, MediaToolError> {
    if cancel.is_cancelled() {
        return Err(MediaToolError::Cancelled);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| map_spawn_error(error, tool))?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(MediaToolError::Process(
            "failed to read media tool output".to_owned(),
        ));
    };
    let Some(mut stderr) = child.stderr.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(MediaToolError::Process(
            "failed to capture media tool errors".to_owned(),
        ));
    };
    let done = Arc::new((Mutex::new(false), Condvar::new()));
    let reserve = initial_capacity.min(max_stdout_bytes);
    let stdout_reader = thread::spawn(move || -> io::Result<Vec<u8>> {
        // Reserve 64 B beyond `reserve` so exact-sized frame reads (e.g. 4K
        // raw RGBA) never double on `read_to_end`'s final EOF probe AND skip
        // upfront zero-filling via std's `BorrowedBuf` read loop.
        let mut bytes = Vec::with_capacity(reserve.saturating_add(64));
        stdout
            .take(max_stdout_bytes as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    });
    let done_stderr = Arc::clone(&done);
    let stderr_reader = thread::spawn(move || {
        let result = read_bounded_diagnostics(&mut stderr, PLAYBACK_MAX_DIAGNOSTIC_BYTES);
        if let Ok(mut finished) = done_stderr.0.lock() {
            *finished = true;
            done_stderr.1.notify_all();
        }
        result
    });
    let mut exit_poll = ExitPoll::default();
    loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(MediaToolError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = stdout_reader.join().map_err(|_| {
                    MediaToolError::Process("media tool output reader panicked".to_owned())
                })??;
                let stderr = stderr_reader.join().map_err(|_| {
                    MediaToolError::Process("media tool error reader panicked".to_owned())
                })??;
                complete_child(status, &stderr)?;
                if stdout.len() > max_stdout_bytes {
                    return Err(MediaToolError::Process(
                        "decoded preview frame exceeds the byte limit".to_owned(),
                    ));
                }
                return Ok(stdout);
            }
            Ok(None) => exit_poll.wait_or_notify(&done),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(error.into());
            }
        }
    }
}

/// Waits between checks for a media tool's exit and for cancellation. Probes,
/// muxes and stream copies finish in a few milliseconds, so the wait starts
/// short and doubles up to the 50 ms that bounds cancellation latency for long
/// encodes. When a reader thread signals EOF on `done`, the wait wakes
/// immediately instead of sleeping through the rest of the poll interval.
pub(crate) struct ExitPoll(Duration);

impl ExitPoll {
    const LONGEST: Duration = Duration::from_millis(50);

    pub(crate) fn wait(&mut self) {
        thread::sleep(self.0);
        self.0 = (self.0 * 2).min(Self::LONGEST);
    }

    pub(crate) fn wait_or_notify(&mut self, done: &(Mutex<bool>, Condvar)) {
        let Ok(guard) = done.0.lock() else {
            self.wait();
            return;
        };
        if *guard {
            drop(guard);
            thread::sleep(Duration::from_millis(1));
            return;
        }
        let _ = done.1.wait_timeout(guard, self.0);
        self.0 = (self.0 * 2).min(Self::LONGEST);
    }
}

impl Default for ExitPoll {
    fn default() -> Self {
        Self(Duration::from_millis(1))
    }
}

fn read_complete_frame(reader: &mut impl Read, frame: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0;
    while filled < frame.len() {
        match reader.read(&mut frame[filled..])? {
            0 if filled == 0 => return Ok(false),
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "FFmpeg returned a partial raw video frame",
                ));
            }
            count => filled += count,
        }
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn read_playback_diagnostics(stderr: &mut ChildStderr) -> io::Result<Vec<u8>> {
    read_bounded_diagnostics(stderr, PLAYBACK_MAX_DIAGNOSTIC_BYTES)
}

/// Decoder threads for playback, or `None` for FFmpeg's default (cores + 1,
/// up to 16). Each frame thread holds its own full-size frames: a 4K60 source
/// peaked at 684 MB with 17 threads and 296 MB with 5, with identical output
/// (H.264 decoding is bit-exact at any thread count). Four threads decode
/// display-rate sources faster than playback's 30 FPS needs; sources above
/// 60 FPS, or of unknown rate, keep the default so playback keeps up with
/// every frame `fps` must read before dropping it.
fn playback_decoder_threads(source_frames_per_second: Option<u16>) -> Option<u8> {
    source_frames_per_second
        .filter(|&rate| rate <= 60)
        .map(|_| 4)
}

/// Builds the raw-RGBA video decoder command for one lap.
struct PlaybackVideoCommand {
    ffmpeg: PathBuf,
    input: PathBuf,
    filter: String,
    decoder_threads: Option<u8>,
}

impl PlaybackVideoCommand {
    fn command(&self, start_ms: u64, duration_ms: u64) -> Command {
        let mut command = media_command(&self.ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error"]);
        if start_ms > 0 {
            command.args(["-ss", &seconds(start_ms)]);
        }
        if let Some(threads) = self.decoder_threads {
            command.args(["-threads", &threads.to_string()]);
        }
        command
            .args(["-an", "-sn", "-dn", "-i"])
            .arg(&self.input)
            .args(["-t", &seconds(duration_ms), "-map", "0:v:0"])
            .args(["-vf", &self.filter, "-an", "-pix_fmt", "rgba"])
            .args(["-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

/// Builds the accepted-mix PCM decoder command for one lap. The PCM is padded
/// and trimmed to exactly the lap's duration so every lap boundary lands at
/// the same place on the audio and video timelines.
struct PlaybackAudioCommand {
    ffmpeg: PathBuf,
    input: PathBuf,
    accepted_filter: String,
    playback_rate: f64,
    format: AudioOutputFormat,
}

impl PlaybackAudioCommand {
    fn command(&self, start_ms: u64, duration_ms: u64) -> Command {
        let filter =
            playback_audio_filter_at_rate(&self.accepted_filter, duration_ms, self.playback_rate);
        let wall_duration_ms = scaled_wall_ms(duration_ms, self.playback_rate).max(1);
        let mut command = media_command(&self.ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error"]);
        if start_ms > 0 {
            command.args(["-ss", &seconds(start_ms)]);
        }
        command
            .args(["-vn", "-sn", "-dn", "-i"])
            .arg(&self.input)
            .args(["-t", &seconds(wall_duration_ms)])
            .args(["-filter_complex", &filter, "-map", "[playback_audio]"])
            .args(["-vn", "-c:a", "pcm_f32le", "-f", "f32le"])
            .args(["-ar", &self.format.sample_rate.to_string()])
            .args(["-ac", &self.format.channels.to_string()])
            .arg("pipe:1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

enum VideoLapEnd {
    Eof { presented_frames: bool },
    Stopped,
    Error(String),
}

/// Reads every video lap of one playback stream into the latest-frame slot,
/// pacing all laps against one continuous timeline.
struct PlaybackVideoReader {
    frame_size: usize,
    frames_per_second: u16,
    playback_rate: f64,
    timing: LapTiming,
    audio_clock: Option<AudioProducerControl>,
    cancel: CancelToken,
    shared: Arc<PlaybackShared>,
    gate: Arc<LapGate>,
    processes: Arc<PlaybackProcesses>,
    command: PlaybackVideoCommand,
}

impl PlaybackVideoReader {
    fn stopped(&self) -> bool {
        self.cancel.is_cancelled() || self.shared.stop.load(Ordering::Acquire)
    }

    fn spawn_lap(&self, lap: u64) -> Result<DecoderProcess, MediaToolError> {
        self.processes.spawn(
            &mut self
                .command
                .command(self.timing.start_ms(lap), self.timing.duration_ms(lap)),
            "FFmpeg",
            read_playback_diagnostics,
        )
    }

    fn run(self, first: DecoderProcess) {
        let mut clock = None;
        let mut lap = 0_u64;
        let mut process = first;
        let mut next: Option<Result<DecoderProcess, MediaToolError>> = None;
        loop {
            let Some(mut stdout) = process.take_stdout() else {
                set_playback_end(
                    &self.shared,
                    PlaybackReaderEnd::Error("failed to read decoded playback frames".to_owned()),
                );
                return;
            };
            let end = self.read_lap(&mut stdout, lap, &mut clock, &mut next);
            drop(stdout);
            let presented_frames = match end {
                VideoLapEnd::Eof { presented_frames } => presented_frames,
                VideoLapEnd::Stopped => return,
                VideoLapEnd::Error(error) => {
                    set_playback_end(&self.shared, PlaybackReaderEnd::Error(error));
                    return;
                }
            };
            match process.finish(&self.cancel, &|| self.shared.stop.load(Ordering::Acquire)) {
                Ok(()) => {}
                Err(MediaToolError::Cancelled) => return,
                Err(error) => {
                    set_playback_end(&self.shared, PlaybackReaderEnd::Error(error_message(error)));
                    return;
                }
            }
            if !self.gate.video_finished(lap, presented_frames) {
                drop(next.take());
                set_playback_end(&self.shared, PlaybackReaderEnd::Eof);
                return;
            }
            process = match next.take().unwrap_or_else(|| self.spawn_lap(lap + 1)) {
                Ok(process) => process,
                Err(MediaToolError::Cancelled) => return,
                Err(error) => {
                    set_playback_end(
                        &self.shared,
                        PlaybackReaderEnd::Error(format!(
                            "failed to restart looped playback: {}",
                            error_message(error)
                        )),
                    );
                    return;
                }
            };
            lap += 1;
        }
    }

    fn take_buffer(&self) -> Vec<u8> {
        if let Ok(mut state) = self.shared.state.lock()
            && let Some(buffer) = state.spare.pop()
            && buffer.len() == self.frame_size
        {
            return buffer;
        }
        vec![0_u8; self.frame_size]
    }

    fn recycle_buffer(&self, buffer: Vec<u8>) {
        if buffer.len() == self.frame_size
            && let Ok(mut state) = self.shared.state.lock()
            && state.spare.len() < MAX_PLAYBACK_SPARE
        {
            state.spare.push(buffer);
        }
    }

    fn read_lap(
        &self,
        stdout: &mut impl Read,
        lap: u64,
        clock: &mut Option<Instant>,
        next: &mut Option<Result<DecoderProcess, MediaToolError>>,
    ) -> VideoLapEnd {
        let lap_start_ms = self.timing.start_ms(lap);
        let timeline_base_ms = self.timing.timeline_base_ms(lap);
        let mut frame_index = 0_u64;
        let mut presented_frames = false;
        let mut reuse: Option<Vec<u8>> = None;
        loop {
            if self.stopped() {
                if let Some(buffer) = reuse.take() {
                    self.recycle_buffer(buffer);
                }
                return VideoLapEnd::Stopped;
            }
            let mut pixels = reuse.take().unwrap_or_else(|| self.take_buffer());
            match read_complete_frame(stdout, &mut pixels) {
                Ok(true) => {}
                Ok(false) => {
                    self.recycle_buffer(pixels);
                    return VideoLapEnd::Eof { presented_frames };
                }
                Err(error) => {
                    self.recycle_buffer(pixels);
                    if self.stopped() {
                        return VideoLapEnd::Stopped;
                    }
                    return VideoLapEnd::Error(format!(
                        "failed to read a complete decoded playback frame: {error}"
                    ));
                }
            }
            let elapsed_ms = frame_index.saturating_mul(1_000) / u64::from(self.frames_per_second);
            let position_ms = lap_start_ms.saturating_add(elapsed_ms);
            let timeline_ms = scaled_wall_ms(
                timeline_base_ms.saturating_add(elapsed_ms),
                self.playback_rate,
            );
            frame_index = frame_index.saturating_add(1);
            if position_ms >= self.timing.end_ms {
                reuse = Some(pixels);
                continue;
            }
            if !presented_frames {
                presented_frames = true;
                self.gate.video_frame(lap);
            }
            let present_at = self.audio_clock.is_none().then(|| {
                let clock = *clock.get_or_insert_with(Instant::now);
                clock
                    .checked_add(Duration::from_millis(timeline_ms))
                    .unwrap_or(clock)
            });
            if !self.offer(BufferedPlaybackFrame {
                frame: MediaPlaybackFrame {
                    position_ms,
                    pixels,
                },
                timeline_ms,
                present_at,
            }) {
                return VideoLapEnd::Stopped;
            }
            if next.is_none()
                && self.gate.looping()
                && scaled_wall_ms(
                    self.timing.end_ms.saturating_sub(position_ms),
                    self.playback_rate,
                ) <= 2_000
            {
                // Pre-roll the next lap as this one approaches its end: its
                // decoder opens, seeks and decodes while the final seconds play,
                // avoiding an idle second FFmpeg process for the whole recording.
                *next = Some(self.spawn_lap(lap + 1));
            }
        }
    }

    /// Store `frame` once the slot is free or the pending frame is stale.
    fn offer(&self, frame: BufferedPlaybackFrame) -> bool {
        let timeline_ms = frame.timeline_ms;
        let present_at = frame.present_at;
        let Ok(mut state) = self.shared.state.lock() else {
            return false;
        };
        const OFFER_WAIT_CAP: Duration = Duration::from_millis(50);
        while state.frame.is_some() {
            if self.stopped() {
                return false;
            }
            let wait = if let Some(audio_clock) = self.audio_clock.as_ref() {
                match audio_clock.position_ms(0) {
                    Some(elapsed) if elapsed >= timeline_ms => break,
                    Some(elapsed) => {
                        Duration::from_millis(timeline_ms - elapsed).min(OFFER_WAIT_CAP)
                    }
                    None => OFFER_WAIT_CAP,
                }
            } else if present_at.is_some_and(|present_at| Instant::now() >= present_at) {
                break;
            } else {
                present_at.map_or(OFFER_WAIT_CAP, |present_at| {
                    present_at
                        .saturating_duration_since(Instant::now())
                        .min(OFFER_WAIT_CAP)
                })
            };
            let Ok((next, _)) = self.shared.changed.wait_timeout(state, wait) else {
                return false;
            };
            state = next;
        }
        if let Some(replaced) = state.frame.replace(frame)
            && replaced.frame.pixels.len() == self.frame_size
            && state.spare.len() < MAX_PLAYBACK_SPARE
        {
            state.spare.push(replaced.frame.pixels);
        }
        self.shared.changed.notify_all();
        true
    }
}

fn set_playback_end(shared: &PlaybackShared, end: PlaybackReaderEnd) {
    if let Ok(mut state) = shared.state.lock() {
        state.end = Some(end);
        shared.changed.notify_all();
    }
}

fn read_bounded_diagnostics(reader: &mut impl Read, maximum: usize) -> io::Result<Vec<u8>> {
    let mut retained = Vec::new();
    let mut chunk = [0_u8; 8 * 1024];
    loop {
        let count = reader.read(&mut chunk)?;
        if count == 0 {
            return Ok(retained);
        }
        retained.extend_from_slice(&chunk[..count]);
        if retained.len() > maximum {
            retained.drain(..retained.len() - maximum);
        }
    }
}

fn read_bounded_file(path: &Path, maximum: u64) -> Result<Vec<u8>, MediaToolError> {
    let file = fs::File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len > maximum {
        return Err(MediaToolError::Process(
            "decoded comparison frame exceeds the byte limit".to_owned(),
        ));
    }
    // Add 32 bytes of spare room so `read_to_end`'s final EOF check does not
    // double the buffer right after reading the exact file length.
    let reserve = usize::try_from(file_len).unwrap_or(0);
    let mut bytes = Vec::with_capacity(reserve.saturating_add(32));
    file.take(maximum + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > maximum {
        return Err(MediaToolError::Process(
            "decoded comparison frame exceeds the byte limit".to_owned(),
        ));
    }
    Ok(bytes)
}

fn complete_child(status: ExitStatus, stderr: &[u8]) -> Result<(), MediaToolError> {
    if status.success() {
        Ok(())
    } else {
        Err(MediaToolError::Process(process_message(stderr)))
    }
}

/// Media sidecars are background workers, including probes and version checks.
/// Redirecting stdio alone does not prevent Windows from creating a console.
fn media_command(path: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(path);
    #[cfg(target_os = "windows")]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW; preserve piped I/O.
    command
}

fn verify_tool(path: &Path, name: &'static str) -> Result<(), MediaToolError> {
    let status = media_command(path)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| MediaToolError::ToolUnavailable(name))?;
    status
        .success()
        .then_some(())
        .ok_or(MediaToolError::ToolUnavailable(name))
}

fn atomic_copy(source: &Path, destination: &Path) -> Result<(), MediaToolError> {
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = temporary_output_path(destination, "copy");
    fs::copy(source, &temporary)?;
    let result = commit_temporary(&temporary, destination);
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn commit_temporary(temporary: &Path, destination: &Path) -> Result<(), MediaToolError> {
    let file = fs::File::open(temporary)?;
    let path = tempfile::TempPath::try_from_path(temporary)?;
    tempfile::NamedTempFile::from_parts(file, path)
        .persist_noclobber(destination)
        .map_err(|error| error.error)?;
    Ok(())
}

fn temporary_output_path(destination: &Path, suffix: &str) -> PathBuf {
    static NEXT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(1);
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let extension = destination
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("tmp");
    parent.join(format!(
        ".captures-{}-{}-{suffix}.{extension}",
        std::process::id(),
        NEXT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed),
    ))
}

fn escape_concat_path(path: &Path) -> Result<String, MediaToolError> {
    let text = path.to_string_lossy();
    if text.contains(['\r', '\n', '\0']) {
        return Err(MediaToolError::Process(
            "recording segment path contains an unsupported control character".to_owned(),
        ));
    }
    Ok(text.replace('\'', "'\\''"))
}

fn seconds(milliseconds: u64) -> String {
    format!("{}.{:03}", milliseconds / 1_000, milliseconds % 1_000)
}

pub(crate) fn process_message(stderr: &[u8]) -> String {
    let message = String::from_utf8_lossy(stderr).trim().to_owned();
    if message.is_empty() {
        "the media tool exited unsuccessfully".to_owned()
    } else {
        message
    }
}

fn map_spawn_error(error: std::io::Error, tool: &'static str) -> MediaToolError {
    if error.kind() == std::io::ErrorKind::NotFound {
        MediaToolError::ToolUnavailable(tool)
    } else {
        MediaToolError::Io(error)
    }
}

fn progress(
    stage: ExportStage,
    completed_per_mille: u16,
    attempt: u8,
    message: Option<String>,
) -> ExportProgress {
    ExportProgress {
        stage,
        completed_per_mille,
        attempt,
        message,
    }
}

#[derive(Debug, Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    #[serde(default)]
    format: FfprobeFormat,
}

#[derive(Debug, Deserialize)]
struct FfprobeStream {
    codec_type: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    duration: Option<String>,
    avg_frame_rate: Option<String>,
    /// A phone video's display matrix; FFmpeg decodes it already rotated.
    #[serde(default)]
    side_data_list: Vec<FfprobeSideData>,
}

#[derive(Debug, Deserialize)]
struct FfprobeSideData {
    rotation: Option<f64>,
}

/// Rates a display refreshes at, which recordings are made at.
const DISPLAY_FRAME_RATES: [u16; 17] = [
    15, 24, 25, 30, 48, 50, 60, 72, 75, 90, 100, 120, 144, 165, 180, 200, 240,
];

/// The display rate nearest FFprobe's average frame rate (such as
/// "30000/1001" or "143/1"). Recordings stamp frames as they arrive, so a
/// 120 FPS take that dropped a few frames averages 118.6 and exports at 120.
fn source_frame_rate(average: &str) -> Option<u16> {
    let (numerator, denominator) = average.split_once('/')?;
    let rate = numerator.parse::<f64>().ok()? / denominator.parse::<f64>().ok()?;
    if !rate.is_finite() || rate <= 0.0 {
        return None;
    }
    DISPLAY_FRAME_RATES.into_iter().min_by(|a, b| {
        let distance = |fps: u16| (f64::from(fps) / rate).ln().abs();
        distance(*a).total_cmp(&distance(*b))
    })
}

#[derive(Debug, Default, Deserialize)]
struct FfprobeFormat {
    format_name: Option<String>,
    duration: Option<String>,
    size: Option<String>,
}

// FFprobe groups MOV with MP4 and Matroska with WebM. Require the matching
// bounded container signature as well, rather than trusting an extension or
// accepting an arbitrary sibling format as an MP4/WebM recording.
fn source_container(input: &Path, demuxer: Option<&str>) -> Result<&'static str, MediaToolError> {
    let mut header = [0_u8; 4096];
    let len = fs::File::open(input)?.read(&mut header)?;
    let header = &header[..len];
    // FFprobe is also used for extracted PNG frames by existing media callers.
    if demuxer == Some("png_pipe") && header.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok("image/png");
    }
    if demuxer == Some("gif") && (header.starts_with(b"GIF87a") || header.starts_with(b"GIF89a")) {
        return Ok("image/gif");
    }
    if demuxer.is_some_and(|name| name.split(',').any(|part| part == "mp4"))
        && header.len() >= 12
        && &header[4..8] == b"ftyp"
        && matches!(
            &header[8..12],
            b"isom"
                | b"iso2"
                | b"iso3"
                | b"iso4"
                | b"iso5"
                | b"iso6"
                | b"mp41"
                | b"mp42"
                | b"mp71"
                | b"avc1"
                | b"M4V "
                | b"dash"
                | b"mp4v"
        )
    {
        return Ok("video/mp4");
    }
    if demuxer.is_some_and(|name| name.split(',').any(|part| part == "webm")) && webm_header(header)
    {
        return Ok("video/webm");
    }
    Err(MediaToolError::Process(
        "Only GIF, MP4 and WebM recording containers are supported".into(),
    ))
}

// Only walk the bounded EBML Header's direct children. Sizes may use any
// legal 1–8-byte VINT encoding, including nonminimal encodings; unknown sizes,
// truncated headers and repeated DocType elements are not accepted. Void and
// unknown child payloads are skipped, never searched for a DocType signature.
fn webm_header(bytes: &[u8]) -> bool {
    if !bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return false;
    }
    let Some((header_size, size_width)) = ebml_size(&bytes[4..]) else {
        return false;
    };
    let start = 4 + size_width;
    let Some(end) = start
        .checked_add(header_size)
        .filter(|&end| end <= bytes.len())
    else {
        return false;
    };
    let mut at = start;
    let mut document_type = None;
    while at < end {
        let id_width = bytes[at].leading_zeros() as usize + 1;
        if id_width > 4 || at + id_width > end {
            return false;
        }
        let id = &bytes[at..at + id_width];
        at += id_width;
        let Some((size, width)) = ebml_size(&bytes[at..end]) else {
            return false;
        };
        let Some(next) = at
            .checked_add(width)
            .and_then(|value| value.checked_add(size))
            .filter(|&next| next <= end)
        else {
            return false;
        };
        if id == [0x42, 0x82] && document_type.replace(&bytes[at + width..next]).is_some() {
            return false;
        }
        at = next;
    }
    document_type == Some(b"webm".as_slice())
}

fn ebml_size(bytes: &[u8]) -> Option<(usize, usize)> {
    let first = *bytes.first()?;
    let width = first.leading_zeros() as usize + 1;
    if width > 8 || bytes.len() < width {
        return None;
    }
    let mut value = usize::from(first & (0x7f_u8 >> (width - 1)));
    for &byte in &bytes[1..width] {
        value = value.checked_mul(256)?.checked_add(usize::from(byte))?;
    }
    // All one-bits denotes an unknown-sized element, not a bounded Header.
    if value == (1_usize.checked_shl((7 * width) as u32)? - 1) {
        return None;
    }
    Some((value, width))
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::MediaPlayback;
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    use super::{
        CAPTURE_MASTER_BITS_PER_PIXEL_PERCENT, RecordingAssemblyKind, RecordingSegmentInput,
        openh264_bitrate,
    };
    use super::{
        CancelToken, MediaToolError, MediaToolchain, RecordingAudioLayout, VideoAttempt,
        aac_centered_stereo_layout_filter, aac_output_layout_filter, accepted_audio_is_audible,
        audio_edit_is_identity, audio_filter, commit_temporary, escape_concat_path,
        export_attempts, export_preserves_source_bytes, fit_even, fit_playback_dimensions,
        gif_export_filter, gif_filter, playback_audio_filter_at_rate, preset_video_bitrate,
        preview_dimensions, preview_video_filter, read_bounded_diagnostics, read_complete_frame,
        recording_segment_audio_graph, seconds, validate_edit_spec, visual_edit_is_identity,
        webm_header,
    };
    #[cfg(target_os = "macos")]
    use super::{TimelineSpriteSpec, videotoolbox_rejected_rate_control};
    use crate::{
        AudioEdit, CropRect, EditSpec, ExportFormat, ExportSpec, MediaKind, MediaMetadata,
        QualityPreset, toolchain::ProbeResult,
    };

    fn probe() -> ProbeResult {
        ProbeResult {
            metadata: MediaMetadata {
                kind: MediaKind::Video,
                mime_type: "video/mp4".to_owned(),
                width: 1_920,
                height: 1_080,
                duration_ms: Some(60_000),
                size_bytes: 10_000_000,
            },
            has_audio: true,
            audio_stream_count: 2,
            frames_per_second: None,
        }
    }

    #[test]
    fn rotated_phone_video_probes_and_decodes_at_its_display_size() {
        let tools = MediaToolchain::from_command_names();
        if tools.verify().is_err() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let plain = directory.path().join("plain.mp4");
        let rotated = directory.path().join("rotated.mp4");
        let ffmpeg = |args: &[&str]| {
            std::process::Command::new(&tools.ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y"])
                .args(args)
                .status()
                .is_ok_and(|status| status.success())
        };
        // Stored landscape, red left half and blue right half.
        assert!(ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "color=c=red:size=64x36:rate=10:duration=1,drawbox=x=32:w=32:h=36:color=blue:t=fill",
            "-c:v",
            "mpeg4",
            plain.to_str().unwrap(),
        ]));
        // -display_rotation needs FFmpeg 6 or newer.
        if !ffmpeg(&[
            "-display_rotation",
            "90",
            "-i",
            plain.to_str().unwrap(),
            "-c",
            "copy",
            rotated.to_str().unwrap(),
        ]) {
            return;
        }
        let metadata = tools.probe(&rotated).unwrap().metadata;
        assert_eq!((metadata.width, metadata.height), (36, 64));
        let rgba = tools
            .extract_source_frame_rgba(&rotated, 36, 64, 0, &CancelToken::default())
            .unwrap();
        // Turned a quarter, the halves stack instead of sitting side by side.
        let red = |x: usize, y: usize| {
            let pixel = &rgba[(y * 36 + x) * 4..][..3];
            pixel[0] > 150 && pixel[2] < 100
        };
        assert_ne!(red(18, 8), red(18, 56));
        assert_eq!(red(2, 8), red(33, 8));
    }

    #[test]
    fn webm_doctype_is_a_unique_direct_header_child_with_bounded_vint_sizes() {
        let mut children = vec![0xec, 0x8a]; // Void, ten bytes of opaque payload.
        children.extend_from_slice(b"\x42\x82\x84webm123");
        children.extend_from_slice(&[0x42, 0x82, 0x40, 0x04]); // Nonminimal 2-byte size.
        children.extend_from_slice(b"webm");
        let mut header = vec![0x1a, 0x45, 0xdf, 0xa3, 0x40, children.len() as u8];
        header.extend_from_slice(&children);
        assert!(webm_header(&header));

        let mut matroska = vec![0x1a, 0x45, 0xdf, 0xa3, 0x80 | (11 + 12)];
        matroska.extend_from_slice(&[0x42, 0x82, 0x88]);
        matroska.extend_from_slice(b"matroska");
        matroska.extend_from_slice(&children[..12]);
        assert!(
            !webm_header(&matroska),
            "Void payload must not impersonate DocType"
        );

        let mut duplicate = header.clone();
        duplicate[5] += 7;
        duplicate.extend_from_slice(b"\x42\x82\x84webm");
        assert!(!webm_header(&duplicate));
        assert!(!webm_header(&header[..header.len() - 1]));
        header[4] = 0x7f; // Unknown-size VINT is not a bounded EBML Header.
        header[5] = 0xff;
        assert!(!webm_header(&header));
    }

    #[test]
    fn webm_eight_byte_sizes_are_bounded_and_never_shift_out_of_range() {
        let child = b"\x42\x82\x01\0\0\0\0\0\0\x04webm";
        let mut header = vec![
            0x1a,
            0x45,
            0xdf,
            0xa3,
            0x01,
            0,
            0,
            0,
            0,
            0,
            0,
            child.len() as u8,
        ];
        header.extend_from_slice(child);
        assert!(webm_header(&header));
        assert!(!webm_header(&header[..11])); // Truncated eight-byte Header size.
        assert!(!webm_header(&header[..header.len() - 1])); // Truncated child.

        let mut unknown_header = header.clone();
        unknown_header[5..12].fill(0xff); // Unknown-sized 8-byte Header.
        assert!(!webm_header(&unknown_header));
        let mut unknown_child = header;
        unknown_child[15..22].fill(0xff); // Unknown-sized 8-byte DocType.
        assert!(!webm_header(&unknown_child));
    }

    #[test]
    fn video_exports_keep_the_recordings_frame_rate() {
        for (average, fps) in [
            ("144/1", Some(144)),
            ("30000/1001", Some(30)),
            ("118600/1000", Some(120)),
            ("57/1", Some(60)),
            ("0/0", None),
            ("", None),
        ] {
            assert_eq!(super::source_frame_rate(average), fps, "{average}");
        }
        let fast = ProbeResult {
            frames_per_second: Some(144),
            ..probe()
        };
        let mut mp4 = ExportSpec {
            format: ExportFormat::Mp4,
            quality: QualityPreset::Standard,
            max_size_bytes: None,
            frames_per_second: None,
            gif_max_colors: None,
        };
        let rates = |probe: &ProbeResult, spec: &ExportSpec| {
            export_attempts(probe, &EditSpec::default(), spec)
                .unwrap()
                .iter()
                .map(|attempt| attempt.frames_per_second)
                .collect::<Vec<_>>()
        };
        assert_eq!(rates(&fast, &mp4), [144]);
        // An unknown rate keeps the old 30 FPS default.
        assert_eq!(rates(&probe(), &mp4), [30]);
        // Size-limited retries still step down to 30 and 15.
        mp4.max_size_bytes = Some(5_000_000);
        assert_eq!(rates(&fast, &mp4), [144, 144, 30, 15]);
    }

    #[test]
    fn playback_geometry_preserves_preview_rounding_and_bounds() {
        let portrait = ProbeResult {
            metadata: MediaMetadata {
                width: 640,
                height: 1_440,
                ..probe().metadata
            },
            ..probe()
        };
        let gif = ExportSpec {
            format: ExportFormat::Gif,
            quality: QualityPreset::Preserve,
            max_size_bytes: None,
            frames_per_second: None,
            gif_max_colors: None,
        };
        let attempts = export_attempts(&portrait, &EditSpec::default(), &gif).unwrap();
        assert_eq!(
            preview_dimensions(&portrait, &EditSpec::default(), &gif, &attempts[0]),
            (640, 1_440)
        );
        assert_eq!(fit_playback_dimensions(640, 1_440), (320, 720));

        let odd = ProbeResult {
            metadata: MediaMetadata {
                width: 160,
                height: 91,
                ..probe().metadata
            },
            ..probe()
        };
        let attempts = export_attempts(&odd, &EditSpec::default(), &gif).unwrap();
        assert_eq!(
            preview_dimensions(&odd, &EditSpec::default(), &gif, &attempts[0]),
            (160, 92),
            "automatic GIF playback keeps FFmpeg -2 rounding"
        );
        assert_eq!(fit_playback_dimensions(4_000, 600), (1_280, 192));
    }

    #[test]
    fn audible_playback_requires_a_positive_accepted_track() {
        let mut edit = EditSpec {
            audio: AudioEdit {
                source_has_system_audio: true,
                source_has_microphone_audio: true,
                ..AudioEdit::default()
            },
            ..EditSpec::default()
        };
        let attempt = export_attempts(
            &probe(),
            &edit,
            &ExportSpec {
                format: ExportFormat::Mp4,
                quality: QualityPreset::Preserve,
                max_size_bytes: None,
                frames_per_second: None,
                gif_max_colors: None,
            },
        )
        .unwrap()
        .remove(0);
        assert!(accepted_audio_is_audible(&edit, &attempt));
        edit.audio.system_volume = 0.0;
        edit.audio.microphone_volume = -1.0;
        assert!(!accepted_audio_is_audible(&edit, &attempt));
        edit.audio.microphone_volume = 0.25;
        assert!(accepted_audio_is_audible(&edit, &attempt));
        edit.audio.mute_microphone = true;
        assert!(!accepted_audio_is_audible(&edit, &attempt));

        let mut gif_attempt = attempt;
        gif_attempt.has_audio = false;
        assert!(!accepted_audio_is_audible(&edit, &gif_attempt));
    }

    #[test]
    fn playback_reads_complete_frames_and_bounds_diagnostics() {
        let mut partial = &b"12345678"[..];
        let mut frame = [0_u8; 16];
        assert_eq!(
            read_complete_frame(&mut partial, &mut frame)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::UnexpectedEof
        );

        let diagnostics = vec![b'x'; 80 * 1024];
        let retained = read_bounded_diagnostics(&mut diagnostics.as_slice(), 64 * 1024).unwrap();
        assert_eq!(retained.len(), 64 * 1024);
    }

    #[cfg(unix)]
    fn scripted_playback(script: &str) -> (tempfile::TempDir, MediaPlayback, CancelToken) {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("ffmpeg-test");
        std::fs::write(&executable, format!("#!/bin/sh\n{script}\n")).unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).unwrap();
        let input = directory.path().join("source.mp4");
        std::fs::write(&input, b"immutable").unwrap();
        let probe = ProbeResult {
            metadata: MediaMetadata {
                kind: MediaKind::Video,
                mime_type: "video/mp4".into(),
                width: 2,
                height: 2,
                duration_ms: Some(100),
                size_bytes: 9,
            },
            has_audio: false,
            audio_stream_count: 0,
            frames_per_second: None,
        };
        let edit = EditSpec {
            trim_end_ms: Some(100),
            ..EditSpec::default()
        };
        let spec = ExportSpec {
            format: ExportFormat::Mp4,
            quality: QualityPreset::Preserve,
            max_size_bytes: None,
            frames_per_second: Some(30),
            gif_max_colors: None,
        };
        let cancel = CancelToken::default();
        let playback = MediaToolchain::new(executable, "unused".into())
            .playback(&input, &probe, &edit, &spec, 0, &cancel)
            .unwrap();
        (directory, playback, cancel)
    }

    #[cfg(unix)]
    #[test]
    fn playback_terminal_results_repeat_and_clock_starts_with_first_frame() {
        let started = std::time::Instant::now();
        // One frame isolates startup-clock behavior from intentional latest-frame
        // coalescing when the consumer is descheduled on a busy runner.
        let (_directory, mut playback, cancel) =
            scripted_playback("sleep 0.2; printf '0000000000000000'");
        let first = playback.next_frame().unwrap().unwrap();
        assert!(started.elapsed() >= std::time::Duration::from_millis(150));
        assert_eq!(
            first.position_ms, 0,
            "slow startup must not skip the first frame"
        );
        assert!(playback.next_frame().unwrap().is_none());
        assert!(playback.next_frame().unwrap().is_none());
        assert!(!cancel.is_cancelled());
        assert!(playback.closed);
        assert!(playback.reader.is_none());

        let (_directory, mut playback, cancel) =
            scripted_playback("printf '000000000000000000000000000000000000000000000000'");
        // Wait for decoding, not an assumed scheduling interval. A consumer that
        // has not polled must receive the final 66 ms frame rather than a queue.
        let state = playback.shared.state.lock().unwrap();
        let (state, timeout) = playback
            .shared
            .changed
            .wait_timeout_while(state, std::time::Duration::from_secs(5), |state| {
                state.end.is_none()
            })
            .unwrap();
        assert!(!timeout.timed_out(), "scripted decoder must reach EOF");
        drop(state);
        let shown = playback.next_frame().unwrap().unwrap();
        assert_eq!(shown.position_ms, 66);
        assert!(playback.next_frame().unwrap().is_none());
        assert!(playback.next_frame().unwrap().is_none());
        assert!(!cancel.is_cancelled());
        assert!(playback.closed);
        assert!(playback.reader.is_none());
        // A paused host keeps its last frame and recycler; the finished pool
        // must not keep spare frames alive through them.
        playback.recycler().recycle(shown.into_pixels());
        let state = playback.shared.state.lock().unwrap();
        assert!(state.frame.is_none() && state.spare.is_empty());
        drop(state);

        let (_directory, mut playback, _cancel) = scripted_playback("printf '12345678'");
        let first = match playback.next_frame() {
            Ok(_) => panic!("partial frame must fail"),
            Err(error) => error.to_string(),
        };
        let second = match playback.next_frame() {
            Ok(_) => panic!("terminal error must repeat"),
            Err(error) => error.to_string(),
        };
        assert_eq!(first, second, "terminal decoder errors are deterministic");
        assert!(first.contains("partial raw video frame"));

        let (_directory, mut playback, _cancel) = scripted_playback(
            "i=0; while [ $i -lt 5000 ]; do echo 'discard-old-diagnostic-line' >&2; i=$((i+1)); done; echo 'retained-tail-marker' >&2; exit 7",
        );
        let error = match playback.next_frame() {
            Ok(_) => panic!("nonzero decoder must fail"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("retained-tail-marker"));
        assert!(error.len() <= super::PLAYBACK_MAX_DIAGNOSTIC_BYTES + 64);
    }

    #[cfg(unix)]
    #[test]
    fn playback_cancel_interrupts_open_and_closed_stdout_stalls() {
        for script in ["exec sleep 30", "exec 1>&-; exec sleep 30"] {
            let (_directory, mut playback, cancel) = scripted_playback(script);
            let cancellation = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                cancellation.cancel();
            });
            let started = std::time::Instant::now();
            assert!(matches!(
                playback.next_frame(),
                Err(super::MediaToolError::Cancelled)
            ));
            assert!(started.elapsed() < std::time::Duration::from_millis(500));
            assert!(matches!(
                playback.next_frame(),
                Err(super::MediaToolError::Cancelled)
            ));
            assert!(playback.closed);
            assert!(playback.reader.is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn playback_pre_cancel_refuses_to_spawn() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("ffmpeg-test");
        let marker = directory.path().join("spawned");
        std::fs::write(
            &executable,
            format!("#!/bin/sh\ntouch '{}'\nexec sleep 30\n", marker.display()),
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).unwrap();
        let probe = ProbeResult {
            metadata: MediaMetadata {
                kind: MediaKind::Video,
                mime_type: "video/mp4".into(),
                width: 2,
                height: 2,
                duration_ms: Some(100),
                size_bytes: 1,
            },
            has_audio: false,
            audio_stream_count: 0,
            frames_per_second: None,
        };
        let cancel = CancelToken::default();
        cancel.cancel();
        let tools = MediaToolchain::new(executable, "unused".into());
        let result = tools.playback(
            &directory.path().join("source.mp4"),
            &probe,
            &EditSpec {
                trim_end_ms: Some(100),
                ..EditSpec::default()
            },
            &ExportSpec {
                format: ExportFormat::Mp4,
                quality: QualityPreset::Preserve,
                max_size_bytes: None,
                frames_per_second: None,
                gif_max_colors: None,
            },
            0,
            &cancel,
        );
        assert!(matches!(result, Err(super::MediaToolError::Cancelled)));
        let mut audible_probe = probe;
        audible_probe.has_audio = true;
        audible_probe.audio_stream_count = 1;
        let result = tools.playback_with_audio(
            &directory.path().join("source.mp4"),
            &audible_probe,
            &EditSpec {
                trim_end_ms: Some(100),
                audio: AudioEdit {
                    source_has_system_audio: true,
                    ..AudioEdit::default()
                },
                ..EditSpec::default()
            },
            &ExportSpec {
                format: ExportFormat::Mp4,
                quality: QualityPreset::Preserve,
                max_size_bytes: None,
                frames_per_second: None,
                gif_max_colors: None,
            },
            0,
            &cancel,
        );
        assert!(matches!(result, Err(super::MediaToolError::Cancelled)));
        assert!(!marker.exists());
    }

    #[test]
    fn targeted_video_attempts_reach_the_quality_floor_in_order() {
        let attempts = export_attempts(
            &probe(),
            &EditSpec::default(),
            &ExportSpec {
                format: ExportFormat::Mp4,
                quality: QualityPreset::Standard,
                max_size_bytes: Some(10_000_000),
                frames_per_second: Some(60),
                gif_max_colors: None,
            },
        )
        .expect("attempts");
        assert_eq!(attempts.len(), 4);
        assert_eq!((attempts[0].width, attempts[0].height), (1_920, 1_080));
        assert_eq!((attempts[1].width, attempts[1].height), (1_920, 1_080));
        assert_eq!(attempts[1].frames_per_second, 60);
        assert_eq!((attempts[2].width, attempts[2].height), (1_280, 720));
        assert_eq!(attempts[2].frames_per_second, 30);
        assert_eq!((attempts[3].width, attempts[3].height), (852, 480));
        assert_eq!(attempts[3].frames_per_second, 15);
        assert_eq!(attempts[3].audio_bitrate, 64_000);
        assert!(attempts[3].force_mono);
    }

    fn bitrate_probe_attempt() -> VideoAttempt {
        VideoAttempt {
            width: 1_920,
            height: 1_080,
            frames_per_second: 30,
            video_bitrate: None,
            audio_bitrate: 128_000,
            has_audio: false,
            system_audio: false,
            microphone_audio: false,
            audio_stream_count: 0,
            force_mono: false,
            gif_colors: 256,
        }
    }

    fn bitrate_spec(quality: QualityPreset) -> ExportSpec {
        ExportSpec {
            format: ExportFormat::Mp4,
            quality,
            max_size_bytes: None,
            frames_per_second: Some(30),
            gif_max_colors: None,
        }
    }

    #[test]
    fn preset_bitrate_estimates_quality_exports_and_keeps_size_targets() {
        let mut attempt = bitrate_probe_attempt();
        let high = preset_video_bitrate(&attempt, &bitrate_spec(QualityPreset::High));
        assert_eq!(high, 1_920 * 1_080 * 30 * 8 / 100);
        assert!(preset_video_bitrate(&attempt, &bitrate_spec(QualityPreset::Tiny)) < high);

        attempt.video_bitrate = Some(3_000_000);
        assert_eq!(
            preset_video_bitrate(&attempt, &bitrate_spec(QualityPreset::High)),
            3_000_000
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn recognizes_videotoolbox_rate_control_rejection() {
        assert!(videotoolbox_rejected_rate_control(
            "[h264_videotoolbox @ 0x8b0c54a80] Error setting bitrate property: -12900\n\
             [vost#0:0/h264_videotoolbox @ 0x8b0ce4000] Error while opening encoder"
        ));
        assert!(!videotoolbox_rejected_rate_control(
            "input.mp4: Invalid data found when processing input"
        ));
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn compress_bitrates_stay_below_the_capture_master() {
        let attempt = bitrate_probe_attempt();
        let master = u64::from(attempt.width)
            * u64::from(attempt.height)
            * u64::from(attempt.frames_per_second)
            * CAPTURE_MASTER_BITS_PER_PIXEL_PERCENT
            / 100;
        let highest = u64::from(openh264_bitrate(
            &attempt,
            &bitrate_spec(QualityPreset::Highest),
        ));
        let high = u64::from(openh264_bitrate(
            &attempt,
            &bitrate_spec(QualityPreset::High),
        ));
        let standard = u64::from(openh264_bitrate(
            &attempt,
            &bitrate_spec(QualityPreset::Standard),
        ));
        assert!(
            highest <= master,
            "Highest ({highest}) must not exceed the 12% capture master ({master})"
        );
        assert!(
            high < highest,
            "High ({high}) should be a stronger compress than Highest ({highest})"
        );
        assert!(
            standard < high,
            "Balanced ({standard}) should be stronger than High ({high})"
        );
    }

    #[test]
    fn muted_audio_is_not_budgeted() {
        let edit = EditSpec {
            audio: AudioEdit {
                mute_system_audio: true,
                mute_microphone: true,
                ..AudioEdit::default()
            },
            ..EditSpec::default()
        };
        let attempts = export_attempts(
            &probe(),
            &edit,
            &ExportSpec {
                format: ExportFormat::Mp4,
                quality: QualityPreset::Standard,
                max_size_bytes: Some(10_000_000),
                frames_per_second: None,
                gif_max_colors: None,
            },
        )
        .expect("attempts");
        assert!(!attempts[0].has_audio);
        assert_eq!(attempts[0].audio_bitrate, 0);
    }

    #[test]
    fn helpers_keep_ffmpeg_arguments_deterministic() {
        assert_eq!(fit_even(1_919, 1_079, 720), (1_280, 720));
        assert_eq!(seconds(61_042), "61.042");
        assert_eq!(
            escape_concat_path(std::path::Path::new("a'b.mp4")).unwrap(),
            "a'\\''b.mp4"
        );
        assert!(escape_concat_path(std::path::Path::new("a\nfile '/etc/passwd'")).is_err());
        assert!(escape_concat_path(std::path::Path::new("a\rb.mp4")).is_err());
        assert_eq!(
            gif_filter(15, 800),
            "fps=15,scale='min(800,iw)':-2:flags=lanczos"
        );
    }

    #[test]
    fn publication_refuses_a_destination_created_after_encoding_and_cleans_up() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let temporary = directory.path().join(".captures-encoded.mp4");
        let destination = directory.path().join("saved.mp4");
        std::fs::write(&temporary, b"new export").expect("temporary export");
        // Simulate another writer publishing after the caller's initial
        // destination validation but before the encoded file is committed.
        std::fs::write(&destination, b"other writer").expect("racing destination");

        assert!(commit_temporary(&temporary, &destination).is_err());
        assert_eq!(
            std::fs::read(&destination).expect("destination remains"),
            b"other writer"
        );
        assert!(!temporary.exists(), "failed encoded temporary is removed");
    }

    #[test]
    fn separate_audio_tracks_keep_independent_controls() {
        let edit = EditSpec {
            audio: AudioEdit {
                system_volume: 0.5,
                microphone_volume: 1.5,
                source_has_system_audio: true,
                source_has_microphone_audio: true,
                ..AudioEdit::default()
            },
            ..EditSpec::default()
        };
        let filter = audio_filter(
            &edit,
            &VideoAttempt {
                width: 1_920,
                height: 1_080,
                frames_per_second: 30,
                video_bitrate: None,
                audio_bitrate: 128_000,
                has_audio: true,
                system_audio: true,
                microphone_audio: true,
                audio_stream_count: 3,
                force_mono: false,
                gif_colors: 256,
            },
        )
        .expect("audio filter");
        assert!(filter.contains("[0:a:1]volume=0.500"));
        assert!(filter.contains("[0:a:2]volume=1.500"));
        assert!(filter.contains("amix=inputs=2"));
        assert!(filter.contains(
            "[0:a:2]volume=1.500,aresample=48000:async=1:first_pts=0,aformat=sample_fmts=fltp:channel_layouts=mono,aformat=channel_layouts=stereo[microphone_edit]"
        ));
        assert!(
            !filter.contains("[0:a:1]volume=0.500,aresample=48000:async=1:first_pts=0,aformat")
        );
        assert!(filter.contains("channel_layouts=stereo"));
    }

    #[test]
    fn recording_and_export_audio_graphs_rematrix_front_left_sources() {
        assert_eq!(
            aac_output_layout_filter(false),
            ",aformat=sample_fmts=fltp:channel_layouts=stereo"
        );
        assert_eq!(
            aac_output_layout_filter(true),
            ",aformat=sample_fmts=fltp:channel_layouts=mono"
        );
        assert_eq!(
            aac_centered_stereo_layout_filter(),
            ",aformat=sample_fmts=fltp:channel_layouts=mono,aformat=channel_layouts=stereo"
        );

        let (filters, labels) = recording_segment_audio_graph(
            "1.000",
            RecordingAudioLayout {
                system_audio: false,
                microphone_audio: true,
            },
            None,
            Some(1),
            false,
            0,
            12,
        );
        assert_eq!(labels, vec![("[microphone]", "Microphone")]);
        assert_eq!(filters.len(), 1);
        assert!(
            filters[0].contains(
                "aformat=sample_fmts=fltp:channel_layouts=mono,aformat=channel_layouts=stereo[microphone]"
            ),
            "microphone graph should center Front Left before stereo AAC: {}",
            filters[0]
        );

        let (filters, labels) = recording_segment_audio_graph(
            "2.500",
            RecordingAudioLayout {
                system_audio: true,
                microphone_audio: true,
            },
            Some(1),
            Some(2),
            false,
            0,
            0,
        );
        assert_eq!(
            labels,
            vec![
                ("[playback]", "System Audio + Microphone"),
                ("[system]", "System Audio"),
                ("[microphone]", "Microphone"),
            ]
        );
        let system = filters
            .iter()
            .find(|filter| filter.contains("[system-source]"))
            .expect("system source");
        assert!(system.contains("aformat=sample_fmts=fltp:channel_layouts=stereo[system-source]"));
        assert!(
            !system.contains("channel_layouts=mono"),
            "system audio must stay stereo: {system}"
        );
        assert!(filters.iter().any(|filter| {
            filter.contains(
                "aformat=sample_fmts=fltp:channel_layouts=mono,aformat=channel_layouts=stereo[microphone-source]",
            )
        }));
    }

    #[test]
    fn gif_export_preserves_crop_and_duration_controls() {
        let filter = gif_export_filter(
            &EditSpec {
                crop: Some(CropRect {
                    x: 10,
                    y: 20,
                    width: 640,
                    height: 360,
                }),
                ..EditSpec::default()
            },
            &VideoAttempt {
                width: 640,
                height: 360,
                frames_per_second: 12,
                video_bitrate: None,
                audio_bitrate: 0,
                has_audio: false,
                system_audio: false,
                microphone_audio: false,
                audio_stream_count: 0,
                force_mono: false,
                gif_colors: 128,
            },
        );
        assert!(filter.starts_with("fps=12,crop=640:360:10:20"));
    }

    #[test]
    fn gif_custom_dimensions_match_preview_and_keep_the_ratio_in_size_retries() {
        for (width, height, first, last) in [
            (81, 61, "scale=80:60:", "scale=80:60:"),
            (801, 601, "scale=800:600:", "scale=320:240:"),
        ] {
            let edit = EditSpec {
                crop: Some(CropRect {
                    x: 10,
                    y: 6,
                    width: 160,
                    height: 90,
                }),
                output_width: Some(width),
                output_height: Some(height),
                ..EditSpec::default()
            };
            let attempts = export_attempts(
                &probe(),
                &edit,
                &ExportSpec {
                    format: ExportFormat::Gif,
                    quality: QualityPreset::Preserve,
                    max_size_bytes: Some(100_000),
                    frames_per_second: None,
                    gif_max_colors: None,
                },
            )
            .unwrap();
            for (attempt, expected) in [(&attempts[0], first), (&attempts[3], last)] {
                let filter = gif_export_filter(&edit, attempt);
                assert!(
                    filter.starts_with("fps=") && filter.contains(",crop=160:90:10:6,"),
                    "{filter}"
                );
                assert!(filter.contains(expected), "{filter}");
                assert!(filter.contains("setsar=1"), "{filter}");
            }
            let uncapped = gif_export_filter(&EditSpec::default(), &attempts[0]);
            assert!(uncapped.contains("':-2:flags=lanczos"), "{uncapped}");
        }
    }

    #[test]
    fn preview_filter_uses_the_first_real_format_plan() {
        let mut oversized = probe();
        oversized.metadata.width = 4_000;
        oversized.metadata.height = 2_200;
        let preserve = ExportSpec {
            format: ExportFormat::Mp4,
            quality: QualityPreset::Preserve,
            max_size_bytes: None,
            frames_per_second: None,
            gif_max_colors: None,
        };
        let identity_attempts =
            export_attempts(&oversized, &EditSpec::default(), &preserve).unwrap();
        let identity = preview_video_filter(
            &oversized,
            &EditSpec::default(),
            &preserve,
            &identity_attempts[0],
        )
        .unwrap();
        assert_eq!(identity, "scale=4000:2200:flags=lanczos");

        let edit = EditSpec {
            output_width: Some(4_001),
            output_height: Some(601),
            ..EditSpec::default()
        };
        let standard = ExportSpec {
            quality: QualityPreset::Standard,
            ..preserve.clone()
        };
        let mp4_attempts = export_attempts(&oversized, &edit, &standard).unwrap();
        let mp4 = preview_video_filter(&oversized, &edit, &standard, &mp4_attempts[0]).unwrap();
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        assert_eq!(mp4, "scale=3840:576:flags=lanczos");
        #[cfg(target_os = "macos")]
        assert_eq!(mp4, "scale=4000:600:flags=lanczos");

        let gif = ExportSpec {
            format: ExportFormat::Gif,
            ..preserve.clone()
        };
        let gif_attempts = export_attempts(&oversized, &edit, &gif).unwrap();
        let gif_preview = preview_video_filter(&oversized, &edit, &gif, &gif_attempts[0]).unwrap();
        assert_eq!(gif_preview, "scale=4000:600:flags=lanczos,setsar=1");
        assert!(gif_export_filter(&edit, &gif_attempts[0]).contains(&gif_preview));

        let automatic_gif_edit = EditSpec {
            crop: Some(CropRect {
                x: 4,
                y: 6,
                width: 160,
                height: 91,
            }),
            ..EditSpec::default()
        };
        let automatic_attempts = export_attempts(&oversized, &automatic_gif_edit, &gif).unwrap();
        let automatic_preview = preview_video_filter(
            &oversized,
            &automatic_gif_edit,
            &gif,
            &automatic_attempts[0],
        )
        .unwrap();
        assert_eq!(
            automatic_preview,
            "crop=160:91:4:6,scale='min(160,iw)':-2:flags=lanczos"
        );
        assert!(
            gif_export_filter(&automatic_gif_edit, &automatic_attempts[0])
                .contains("scale='min(160,iw)':-2:flags=lanczos")
        );

        let webm = ExportSpec {
            format: ExportFormat::WebM,
            ..preserve
        };
        let webm_attempts = export_attempts(&oversized, &edit, &webm).unwrap();
        assert!(preview_video_filter(&oversized, &edit, &webm, &webm_attempts[0]).is_err());
    }

    #[test]
    fn strict_size_floor_forces_audio_to_mono() {
        let edit = EditSpec {
            audio: AudioEdit {
                source_has_system_audio: true,
                ..AudioEdit::default()
            },
            ..EditSpec::default()
        };
        let attempts = export_attempts(
            &probe(),
            &edit,
            &ExportSpec {
                format: ExportFormat::Mp4,
                quality: QualityPreset::Standard,
                max_size_bytes: Some(10_000_000),
                frames_per_second: Some(60),
                gif_max_colors: None,
            },
        )
        .expect("attempts");
        let filter =
            audio_filter(&edit, attempts.last().expect("floor attempt")).expect("audio filter");
        assert!(filter.contains("channel_layouts=mono"));
        assert!(!filter.contains("channel_layouts=stereo"));
    }

    #[test]
    fn edit_validation_rejects_out_of_bounds_requests() {
        let invalid_crop = EditSpec {
            crop: Some(CropRect {
                x: 1_900,
                y: 0,
                width: 100,
                height: 100,
            }),
            ..EditSpec::default()
        };
        assert!(validate_edit_spec(&probe(), &invalid_crop).is_err());

        let invalid_trim = EditSpec {
            trim_start_ms: 20_000,
            trim_end_ms: Some(20_000),
            ..EditSpec::default()
        };
        assert!(validate_edit_spec(&probe(), &invalid_trim).is_err());

        let incomplete_dimensions = EditSpec {
            output_width: Some(640),
            output_height: None,
            ..EditSpec::default()
        };
        assert!(validate_edit_spec(&probe(), &incomplete_dimensions).is_err());
    }

    #[test]
    fn preserve_identity_requires_no_visual_or_audio_changes() {
        let untouched = EditSpec::default();
        assert!(visual_edit_is_identity(&probe(), &untouched));
        assert!(audio_edit_is_identity(&untouched));
        let preserve = ExportSpec {
            format: ExportFormat::Mp4,
            quality: QualityPreset::Preserve,
            max_size_bytes: None,
            frames_per_second: None,
            gif_max_colors: None,
        };
        assert!(export_preserves_source_bytes(
            &probe(),
            &untouched,
            &preserve
        ));
        let mut gif_probe = probe();
        gif_probe.metadata.kind = MediaKind::Gif;
        gif_probe.metadata.mime_type = "image/gif".into();
        assert!(!export_preserves_source_bytes(
            &gif_probe, &untouched, &preserve
        ));

        let audio_edit = EditSpec {
            audio: AudioEdit {
                system_volume: 0.75,
                ..AudioEdit::default()
            },
            ..EditSpec::default()
        };
        assert!(visual_edit_is_identity(&probe(), &audio_edit));
        assert!(!audio_edit_is_identity(&audio_edit));

        let crop = EditSpec {
            crop: Some(CropRect {
                x: 0,
                y: 0,
                width: 1_280,
                height: 720,
            }),
            ..EditSpec::default()
        };
        assert!(!visual_edit_is_identity(&probe(), &crop));
    }

    #[cfg(target_os = "macos")]
    fn bundled_toolchain() -> (MediaToolchain, std::path::PathBuf) {
        let repository = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repository root");
        let ffmpeg = repository.join("apps/native/bundle/binaries/ffmpeg-aarch64-apple-darwin");
        let ffprobe = repository.join("apps/native/bundle/binaries/ffprobe-aarch64-apple-darwin");
        (MediaToolchain::new(ffmpeg.clone(), ffprobe), ffmpeg)
    }

    #[cfg(target_os = "macos")]
    fn media_test_guard() -> Option<std::sync::MutexGuard<'static, ()>> {
        let (toolchain, _) = bundled_toolchain();
        if !toolchain.ffmpeg.is_file() || !toolchain.ffprobe.is_file() {
            eprintln!("macOS media sidecars are not prepared in this checkout");
            return None;
        }
        static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        Some(
            LOCK.get_or_init(|| std::sync::Mutex::new(()))
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    #[cfg(target_os = "macos")]
    fn video_toolbox_available() -> bool {
        let (_, ffmpeg) = bundled_toolchain();
        std::process::Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=size=64x64:rate=1",
                "-frames:v",
                "1",
                "-c:v",
                "h264_videotoolbox",
                "-allow_sw",
                "1",
                "-f",
                "null",
                "-",
            ])
            .status()
            .is_ok_and(|status| status.success())
    }

    #[cfg(target_os = "macos")]
    fn create_test_recording(path: &std::path::Path, with_audio: bool) {
        let (_, ffmpeg) = bundled_toolchain();
        let mut command = std::process::Command::new(ffmpeg);
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30",
        ]);
        if with_audio {
            command.args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"]);
        }
        command.args(["-t", "2", "-c:v", "mpeg4", "-q:v", "2"]);
        if with_audio {
            command.args(["-c:a", "aac", "-b:a", "128k", "-shortest"]);
        } else {
            command.arg("-an");
        }
        let status = command.arg(path).status().expect("bundled FFmpeg starts");
        assert!(status.success(), "test recording generated");
    }

    #[cfg(target_os = "macos")]
    fn preserve_spec(max_size_bytes: Option<u64>) -> ExportSpec {
        ExportSpec {
            format: ExportFormat::Mp4,
            quality: QualityPreset::Preserve,
            max_size_bytes,
            frames_per_second: None,
            gif_max_colors: None,
        }
    }

    #[cfg(target_os = "macos")]
    fn video_stream_hash(path: &std::path::Path) -> Vec<u8> {
        let (_, ffmpeg) = bundled_toolchain();
        let output = std::process::Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(path)
            .args(["-map", "0:v:0", "-c", "copy", "-f", "md5", "-"])
            .output()
            .expect("video stream hash");
        assert!(output.status.success());
        output.stdout
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn preserve_export_is_byte_identical_when_untouched() {
        let Some(_guard) = media_test_guard() else {
            return;
        };
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.mp4");
        let destination = directory.path().join("copy.mp4");
        create_test_recording(&source, false);
        let toolchain = bundled_toolchain().0;

        toolchain
            .export(
                &source,
                &destination,
                &EditSpec::default(),
                &preserve_spec(None),
                &CancelToken::default(),
                |_| {},
            )
            .expect("preserve export");

        assert_eq!(
            std::fs::read(source).expect("source bytes"),
            std::fs::read(destination).expect("copy bytes")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn audio_only_edits_copy_the_video_stream() {
        let Some(_guard) = media_test_guard() else {
            return;
        };
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.mp4");
        let destination = directory.path().join("audio-edit.mp4");
        create_test_recording(&source, true);
        let toolchain = bundled_toolchain().0;
        let edit = EditSpec {
            audio: AudioEdit {
                system_volume: 0.5,
                source_has_system_audio: true,
                ..AudioEdit::default()
            },
            ..EditSpec::default()
        };

        toolchain
            .export(
                &source,
                &destination,
                &edit,
                &preserve_spec(None),
                &CancelToken::default(),
                |_| {},
            )
            .expect("audio-only export");

        assert_eq!(video_stream_hash(&source), video_stream_hash(&destination));
        assert!(
            toolchain
                .probe(&destination)
                .expect("edited probe")
                .has_audio
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn visual_edits_use_the_high_quality_h264_path() {
        let Some(_guard) = media_test_guard() else {
            return;
        };
        if !video_toolbox_available() {
            eprintln!("VideoToolbox is unavailable in this execution context");
            return;
        }
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.mp4");
        let destination = directory.path().join("crop.mp4");
        create_test_recording(&source, false);
        let toolchain = bundled_toolchain().0;
        let edit = EditSpec {
            crop: Some(CropRect {
                x: 10,
                y: 10,
                width: 300,
                height: 160,
            }),
            ..EditSpec::default()
        };

        toolchain
            .export(
                &source,
                &destination,
                &edit,
                &preserve_spec(None),
                &CancelToken::default(),
                |_| {},
            )
            .expect("high-quality crop");

        let metadata = toolchain
            .probe(&destination)
            .expect("cropped probe")
            .metadata;
        assert_eq!((metadata.width, metadata.height), (300, 160));
        assert_ne!(video_stream_hash(&source), video_stream_hash(&destination));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn timeline_sprite_contains_twelve_sampled_frames() {
        let Some(_guard) = media_test_guard() else {
            return;
        };
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.mp4");
        let destination = directory.path().join("timeline.png");
        create_test_recording(&source, false);
        let toolchain = bundled_toolchain().0;

        toolchain
            .create_timeline_sprite(
                &source,
                &destination,
                TimelineSpriteSpec {
                    duration_ms: 2_000,
                    frame_count: 12,
                    frame_width: 160,
                    frame_height: 90,
                },
                &CancelToken::default(),
            )
            .expect("timeline sprite");
        let png = std::fs::read(destination).expect("timeline bytes");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 1_920);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 90);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn maximum_size_export_never_exceeds_the_exact_ceiling() {
        let Some(_guard) = media_test_guard() else {
            return;
        };
        if !video_toolbox_available() {
            eprintln!("VideoToolbox is unavailable in this execution context");
            return;
        }
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.mp4");
        let destination = directory.path().join("limited.mp4");
        create_test_recording(&source, true);
        let toolchain = bundled_toolchain().0;
        let mut edit = EditSpec::default();
        edit.audio.source_has_system_audio = true;
        let maximum = 200_000;

        let outcome = toolchain
            .export(
                &source,
                &destination,
                &edit,
                &preserve_spec(Some(maximum)),
                &CancelToken::default(),
                |_| {},
            )
            .expect("size-limited export");

        assert!(outcome.size_bytes <= maximum);
        assert!(std::fs::metadata(destination).unwrap().len() <= maximum);
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn cross_platform_toolchain() -> Option<(MediaToolchain, std::path::PathBuf, std::path::PathBuf)>
    {
        let repository = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repository root");
        let target = if cfg!(target_os = "windows") {
            "x86_64-pc-windows-msvc.exe"
        } else {
            "x86_64-unknown-linux-gnu"
        };
        let ffmpeg = std::env::var_os("CAPTURES_TEST_FFMPEG")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                repository
                    .join("apps/native/bundle/binaries")
                    .join(format!("ffmpeg-{target}"))
            });
        let ffprobe = std::env::var_os("CAPTURES_TEST_FFPROBE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                repository
                    .join("apps/native/bundle/binaries")
                    .join(format!("ffprobe-{target}"))
            });
        if !ffmpeg.is_file() || !ffprobe.is_file() {
            eprintln!("cross-platform media sidecars are not prepared in this checkout");
            return None;
        }
        Some((
            MediaToolchain::new(ffmpeg.clone(), ffprobe.clone()),
            ffmpeg,
            ffprobe,
        ))
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn create_cross_platform_segment(ffmpeg: &std::path::Path, path: &std::path::Path) {
        let status = std::process::Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=10",
                "-t",
                "0.5",
                "-c:v",
                "mpeg4",
                "-q:v",
                "2",
                "-an",
            ])
            .arg(path)
            .status()
            .expect("bundled FFmpeg starts");
        assert!(status.success(), "test recording segment generated");
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn looping_playback_wraps_on_one_timeline_and_loop_off_finishes_the_lap() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let Some((toolchain, ffmpeg, _ffprobe)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("loop-source.mp4");
        let status = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .args(["-i", "testsrc=size=64x48:rate=30:duration=1.2"])
            .args(["-c:v", "mpeg4"])
            .arg(&source)
            .status()
            .expect("FFmpeg starts");
        assert!(status.success());
        let probe = toolchain.probe(&source).expect("probe loop source");
        let edit = EditSpec {
            trim_start_ms: 300,
            trim_end_ms: Some(800),
            ..EditSpec::default()
        };
        let spec = ExportSpec {
            format: ExportFormat::Mp4,
            quality: QualityPreset::Preserve,
            max_size_bytes: None,
            frames_per_second: Some(30),
            gif_max_colors: None,
        };
        let looping = Arc::new(AtomicBool::new(true));
        let cancel = CancelToken::default();
        let mut playback = toolchain
            .looping_playback(
                &source,
                &probe,
                &edit,
                &spec,
                600,
                false,
                looping.clone(),
                &cancel,
            )
            .expect("start looping playback");
        assert_eq!(playback.start_position_ms(), 600);
        let mut frames = Vec::new();
        let mut laps = 0;
        while let Some(frame) = playback.next_frame().expect("looped frame") {
            let now = std::time::Instant::now();
            if frames
                .last()
                .is_some_and(|(_, previous)| frame.position_ms < *previous)
            {
                laps += 1;
                // Every later lap starts at the trim start; a descheduled
                // consumer may only coalesce into a later latest frame.
                assert!(
                    (300..400).contains(&frame.position_ms),
                    "lap {laps} wrapped to {} ms",
                    frame.position_ms
                );
                if laps == 2 {
                    // Loop off finishes the current lap, then the stream ends.
                    looping.store(false, Ordering::Relaxed);
                }
            }
            frames.push((now, frame.position_ms));
            assert!(laps <= 2, "loop off must stop after the current lap");
        }
        assert_eq!(laps, 2);
        assert!(
            frames
                .iter()
                .all(|(_, position)| (300..800).contains(position))
        );
        assert!(playback.next_frame().unwrap().is_none(), "EOF repeats");
        assert!(playback.closed);
        assert!(!cancel.is_cancelled());

        // Every frame, including each lap's first, is presented on one
        // continuous 30 fps timeline: 200 ms for the first lap from 600 ms,
        // then 500 ms per lap. A reopened decoder would add its startup to
        // each wrap and accumulate lateness across laps.
        let origin = frames[0].0;
        let mut timeline = 0_u64;
        let mut worst_wrap = std::time::Duration::ZERO;
        for pair in frames.windows(2) {
            let ((previous_at, previous), (at, position)) = (pair[0], pair[1]);
            timeline += if position < previous {
                800 - previous + (position - 300)
            } else {
                position - previous
            };
            let late = at
                .saturating_duration_since(origin)
                .saturating_sub(std::time::Duration::from_millis(timeline));
            assert!(
                late < std::time::Duration::from_millis(300),
                "frame at {position} ms is {late:?} behind the loop timeline"
            );
            if position < previous {
                worst_wrap = worst_wrap.max(at.saturating_duration_since(previous_at));
            }
        }
        eprintln!("looped playback: worst lap wrap {worst_wrap:?} across {laps} wraps");
        assert!(
            timeline <= 200 + 500 * 2 - 34,
            "last frame starts by 766 ms"
        );
        assert!(
            worst_wrap < std::time::Duration::from_millis(200),
            "lap wrap took {worst_wrap:?}"
        );

        // Cancelling mid-loop tears down the current and pre-rolled decoders.
        let cancel = CancelToken::default();
        let mut playback = toolchain
            .looping_playback(
                &source,
                &probe,
                &edit,
                &spec,
                300,
                false,
                Arc::new(AtomicBool::new(true)),
                &cancel,
            )
            .expect("start looping playback");
        assert_eq!(playback.next_frame().unwrap().unwrap().position_ms, 300);
        cancel.cancel();
        assert!(matches!(
            playback.next_frame(),
            Err(MediaToolError::Cancelled)
        ));
        assert!(playback.closed);
        assert_eq!(playback.processes.live_count(), 0);
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn playback_pcm_uses_accepted_gain_mono_trim_and_frequency() {
        let Some((toolchain, ffmpeg, _ffprobe)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("audio-source.mp4");
        let status = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=black:size=32x24:rate=10:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=1",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&source)
            .status()
            .expect("FFmpeg starts");
        assert!(status.success());

        let probe = toolchain.probe(&source).expect("probe audio source");
        let edit = EditSpec {
            trim_start_ms: 250,
            trim_end_ms: Some(750),
            audio: AudioEdit {
                source_has_system_audio: true,
                system_volume: 0.5,
                mono_output: true,
                ..AudioEdit::default()
            },
            ..EditSpec::default()
        };
        let spec = ExportSpec {
            format: ExportFormat::Mp4,
            quality: QualityPreset::Preserve,
            max_size_bytes: None,
            frames_per_second: None,
            gif_max_colors: None,
        };
        let attempt = export_attempts(&probe, &edit, &spec).unwrap().remove(0);
        let accepted = audio_filter(&edit, &attempt).expect("accepted audio filter");
        let filter = playback_audio_filter_at_rate(&accepted, 500, 1.0);
        let output = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-ss", "0.250"])
            .arg("-i")
            .arg(&source)
            .args([
                "-t",
                "0.500",
                "-filter_complex",
                &filter,
                "-map",
                "[playback_audio]",
                "-vn",
                "-c:a",
                "pcm_f32le",
                "-f",
                "f32le",
                "-ar",
                "48000",
                "-ac",
                "1",
                "pipe:1",
            ])
            .output()
            .expect("decode playback PCM");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let samples = output
            .stdout
            .chunks_exact(4)
            .map(|sample| f32::from_le_bytes(sample.try_into().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(samples.len(), 24_000, "500ms of mono 48kHz PCM");
        let rms = (samples.iter().map(|sample| sample * sample).sum::<f32>()
            / samples.len() as f32)
            .sqrt();
        assert!(
            (0.035..0.055).contains(&rms),
            "accepted 0.5 gain RMS: {rms}"
        );
        let positive_crossings = samples
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count();
        assert!(
            (215..=225).contains(&positive_crossings),
            "440Hz retained across 500ms: {positive_crossings} crossings"
        );
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn playback_pcm_preserves_delayed_audio_and_pads_through_video_end() {
        let Some((toolchain, ffmpeg, _ffprobe)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("delayed-short-audio.mp4");
        let status = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=black:size=32x24:rate=10:duration=1",
                "-itsoffset",
                "0.2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=0.4",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
            ])
            .arg(&source)
            .status()
            .expect("FFmpeg starts");
        assert!(status.success());

        let probe = toolchain
            .probe(&source)
            .expect("probe delayed audio source");
        let edit = EditSpec {
            trim_start_ms: 100,
            trim_end_ms: Some(900),
            audio: AudioEdit {
                source_has_system_audio: true,
                mono_output: true,
                ..AudioEdit::default()
            },
            ..EditSpec::default()
        };
        let spec = ExportSpec {
            format: ExportFormat::Mp4,
            quality: QualityPreset::Preserve,
            max_size_bytes: None,
            frames_per_second: None,
            gif_max_colors: None,
        };
        let attempt = export_attempts(&probe, &edit, &spec).unwrap().remove(0);
        let filter = playback_audio_filter_at_rate(
            &audio_filter(&edit, &attempt).expect("accepted audio filter"),
            800,
            1.0,
        );
        let output = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-ss", "0.100"])
            .arg("-i")
            .arg(&source)
            .args([
                "-t",
                "0.800",
                "-filter_complex",
                &filter,
                "-map",
                "[playback_audio]",
                "-vn",
                "-c:a",
                "pcm_f32le",
                "-f",
                "f32le",
                "-ar",
                "48000",
                "-ac",
                "1",
                "pipe:1",
            ])
            .output()
            .expect("decode delayed playback PCM");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let samples = output
            .stdout
            .chunks_exact(4)
            .map(|sample| f32::from_le_bytes(sample.try_into().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(samples.len(), 38_400, "audio clock spans the 800ms trim");
        let window_rms = |start_ms: usize, end_ms: usize| {
            let window = &samples[start_ms * 48..end_ms * 48];
            (window.iter().map(|sample| sample * sample).sum::<f32>() / window.len() as f32).sqrt()
        };
        assert!(
            window_rms(0, 80) < 0.02,
            "source-relative delay is retained before the tone"
        );
        assert!(
            window_rms(150, 450) > 0.07,
            "the asymmetric tone occupies its source-relative interval"
        );
        assert!(
            window_rms(600, 800) < 0.001,
            "clean audio EOF is padded with clock-advancing silence"
        );
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn create_export_estimate_recording(ffmpeg: &std::path::Path, path: &std::path::Path) {
        let status = std::process::Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=15:duration=8",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=8",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:v",
                "mpeg4",
                "-q:v",
                "3",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(path)
            .status()
            .expect("FFmpeg starts");
        assert!(status.success(), "export estimate recording generated");
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn encoded_comparison_clamps_sampled_budget_and_cleans_scratch() {
        let Some((tools, ffmpeg, _)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.mp4");
        create_export_estimate_recording(&ffmpeg, &source);
        let probe = tools.probe(&source).unwrap();
        let scratch = directory.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let edit = EditSpec {
            trim_start_ms: 1_000,
            trim_end_ms: Some(5_000),
            crop: Some(CropRect {
                x: 40,
                y: 20,
                width: 480,
                height: 270,
            }),
            ..EditSpec::default()
        };
        let export = ExportSpec {
            format: ExportFormat::Gif,
            quality: QualityPreset::Preserve,
            max_size_bytes: Some(1_000_000),
            frames_per_second: Some(12),
            gif_max_colors: Some(64),
        };
        let cancelled = CancelToken::default();
        cancelled.cancel();
        assert!(matches!(
            tools.compare_encoded_frame(&source, &probe, &edit, &export, 0, &scratch, &cancelled),
            Err(MediaToolError::Cancelled)
        ));
        assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);

        let comparison = tools
            .compare_encoded_frame(
                &source,
                &probe,
                &edit,
                &export,
                5_000,
                &scratch,
                &CancelToken::default(),
            )
            .unwrap();
        assert_eq!(comparison.requested_position_ms, 5_000);
        assert_eq!(comparison.position_ms, 4_999);
        assert!(comparison.after_seek_position_ms <= comparison.position_ms);
        assert!(comparison.after_seek_position_ms >= 4_749);
        assert_eq!(comparison.sample_duration_ms, 1_500);
        assert_eq!(comparison.sample_start_ms, 3_500);
        assert!(comparison.attempts >= 1);
        assert!(comparison.before_png.starts_with(b"\x89PNG"));
        assert!(comparison.after_png.starts_with(b"\x89PNG"));
        assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn encoded_comparison_preserves_copy_seek_and_falls_back_only_past_gif_last_frame() {
        let Some((tools, ffmpeg, _)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let scratch = directory.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        for (name, rate, duration) in [("fast", 60, "1.5"), ("slow", 12, "3")] {
            let source = directory.path().join(format!("{name}.mp4"));
            let status = std::process::Command::new(&ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                ])
                .arg(format!(
                    "testsrc2=size=320x180:rate={rate}:duration={duration}"
                ))
                .args(["-c:v", "mpeg4", "-q:v", "2", "-an"])
                .arg(&source)
                .status()
                .unwrap();
            assert!(status.success());
            let probe = tools.probe(&source).unwrap();
            let (edit, export, position) = if name == "fast" {
                (
                    EditSpec::default(),
                    ExportSpec {
                        format: ExportFormat::Mp4,
                        quality: QualityPreset::Preserve,
                        max_size_bytes: None,
                        frames_per_second: None,
                        gif_max_colors: None,
                    },
                    1_480,
                )
            } else {
                (
                    EditSpec {
                        trim_start_ms: 211,
                        trim_end_ms: Some(1_711),
                        ..EditSpec::default()
                    },
                    ExportSpec {
                        format: ExportFormat::Gif,
                        quality: QualityPreset::Preserve,
                        max_size_bytes: None,
                        frames_per_second: Some(24),
                        gif_max_colors: Some(64),
                    },
                    1_700,
                )
            };
            let comparison = tools
                .compare_encoded_frame(
                    &source,
                    &probe,
                    &edit,
                    &export,
                    position,
                    &scratch,
                    &CancelToken::default(),
                )
                .unwrap();
            assert_eq!(comparison.position_ms, position);
            if name == "fast" {
                assert_eq!(comparison.after_seek_position_ms, position);
                assert_eq!(
                    comparison.before_png, comparison.after_png,
                    "copied moving source should compare the same decoded frame"
                );
            } else {
                assert!(
                    comparison.after_seek_position_ms < position,
                    "GIF final PTS precedes the requested in-trim time"
                );
                assert!(comparison.after_png.starts_with(b"\x89PNG"));
            }
            assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn encoded_comparison_cancels_a_stalled_export_and_removes_scratch() {
        use std::os::unix::fs::PermissionsExt;

        let Some((tools, ffmpeg, ffprobe)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.mp4");
        create_export_estimate_recording(&ffmpeg, &source);
        let probe = tools.probe(&source).unwrap();
        let script = directory.path().join("stalled-ffmpeg");
        let marker = directory.path().join("child-started");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho started > '{}'\nexec sleep 30\n",
                marker.display()
            ),
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).unwrap();
        let tools = MediaToolchain::new(script, ffprobe);
        let scratch = directory.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let worker_scratch = scratch.clone();
        let started = std::time::Instant::now();
        let worker = std::thread::spawn(move || {
            tools.compare_encoded_frame(
                &source,
                &probe,
                &EditSpec {
                    trim_end_ms: Some(2_000),
                    ..EditSpec::default()
                },
                &ExportSpec {
                    format: ExportFormat::Gif,
                    quality: QualityPreset::Preserve,
                    max_size_bytes: None,
                    frames_per_second: Some(12),
                    gif_max_colors: Some(64),
                },
                750,
                &worker_scratch,
                &worker_cancel,
            )
        });
        while !marker.exists() {
            assert!(started.elapsed() < std::time::Duration::from_secs(5));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cancel.cancel();
        assert!(matches!(
            worker.join().unwrap(),
            Err(MediaToolError::Cancelled)
        ));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn export_estimate_scratch_entries() -> std::collections::BTreeSet<std::ffi::OsString> {
        std::fs::read_dir(std::env::temp_dir())
            .expect("temporary directory is readable")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .filter(|name| {
                name.to_string_lossy()
                    .starts_with("captures-export-estimate-")
            })
            .collect()
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn create_portrait_color_recording(ffmpeg: &std::path::Path, path: &std::path::Path) {
        let filter = "[0:v]drawbox=x=15:y=10:w=45:h=25:color=white:t=fill[red];\
                      [1:v]drawbox=x=15:y=10:w=45:h=25:color=white:t=fill[green];\
                      [2:v]drawbox=x=15:y=10:w=45:h=25:color=white:t=fill[blue];\
                      [red][green][blue]concat=n=3:v=1:a=0[video]";
        let status = std::process::Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args([
                "-f",
                "lavfi",
                "-i",
                "color=red:size=640x1440:rate=10:duration=1",
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                "color=green:size=640x1440:rate=10:duration=1",
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                "color=blue:size=640x1440:rate=10:duration=1",
            ])
            .args(["-filter_complex", filter, "-map", "[video]"])
            .args(["-c:v", "mpeg4", "-q:v", "2", "-an"])
            .arg(path)
            .status()
            .expect("bundled FFmpeg starts");
        assert!(status.success(), "portrait color recording generated");
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn sample_rgb(ffmpeg: &std::path::Path, path: &std::path::Path, at_ms: u64) -> [u8; 3] {
        let output = std::process::Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-ss",
                &seconds(at_ms),
                "-i",
            ])
            .arg(path)
            .args([
                "-vf",
                "crop=1:1:100:100,format=rgb24",
                "-frames:v",
                "1",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .expect("sample frame decoded");
        assert!(output.status.success(), "sample frame decoded");
        output.stdout[..3].try_into().expect("one RGB pixel")
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn export_size_estimates_preserve_shipping_exactness_and_clean_scratch() {
        let Some((toolchain, ffmpeg, ffprobe)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.mp4");
        create_export_estimate_recording(&ffmpeg, &source);
        let source_bytes = std::fs::read(&source).expect("source bytes");
        let source_size = source_bytes.len() as u64;
        let mut identity = EditSpec::default();
        identity.audio.source_has_system_audio = true;
        let preserve_mp4 = ExportSpec {
            format: ExportFormat::Mp4,
            quality: QualityPreset::Preserve,
            max_size_bytes: None,
            frames_per_second: None,
            gif_max_colors: None,
        };

        let estimate = toolchain
            .estimate_export_size(&source, &identity, &preserve_mp4, &CancelToken::default())
            .expect("identity estimate");
        assert_eq!(estimate.size_bytes, source_size);
        assert!(estimate.exact);

        let cancelled = CancelToken::default();
        cancelled.cancel();
        assert!(matches!(
            toolchain.estimate_export_size(&source, &identity, &preserve_mp4, &cancelled),
            Err(MediaToolError::Cancelled)
        ));

        let mut audio_only = identity.clone();
        audio_only.audio.system_volume = 0.5;
        let estimate = toolchain
            .estimate_export_size(&source, &audio_only, &preserve_mp4, &CancelToken::default())
            .expect("audio-only estimate");
        assert_eq!(estimate.size_bytes, source_size);
        assert!(!estimate.exact);

        let short_edit = EditSpec {
            trim_start_ms: 1_000,
            trim_end_ms: Some(4_500),
            crop: Some(CropRect {
                x: 10,
                y: 10,
                width: 600,
                height: 330,
            }),
            output_width: Some(320),
            output_height: Some(176),
            audio: identity.audio.clone(),
        };
        for (name, spec) in [
            (
                "mp4",
                ExportSpec {
                    quality: QualityPreset::Standard,
                    ..preserve_mp4.clone()
                },
            ),
            (
                "gif",
                ExportSpec {
                    format: ExportFormat::Gif,
                    quality: QualityPreset::Preserve,
                    max_size_bytes: None,
                    frames_per_second: Some(10),
                    gif_max_colors: Some(128),
                },
            ),
        ] {
            let estimate = toolchain
                .estimate_export_size(&source, &short_edit, &spec, &CancelToken::default())
                .unwrap_or_else(|error| panic!("{name} estimate failed: {error}"));
            assert!(estimate.exact, "short {name} estimate must be exact");
            let destination = directory.path().join(format!("short.{name}"));
            let exported = toolchain
                .export(
                    &source,
                    &destination,
                    &short_edit,
                    &spec,
                    &CancelToken::default(),
                    |_| {},
                )
                .unwrap_or_else(|error| panic!("{name} export failed: {error}"));
            assert_eq!(estimate.size_bytes, exported.size_bytes, "{name} size");
            assert_eq!(
                estimate.size_bytes,
                std::fs::metadata(destination).unwrap().len()
            );
        }

        let long_edit = EditSpec {
            trim_start_ms: 0,
            trim_end_ms: Some(8_000),
            crop: short_edit.crop,
            output_width: short_edit.output_width,
            output_height: short_edit.output_height,
            audio: identity.audio.clone(),
        };
        let estimate = toolchain
            .estimate_export_size(
                &source,
                &long_edit,
                &ExportSpec {
                    quality: QualityPreset::High,
                    ..preserve_mp4.clone()
                },
                &CancelToken::default(),
            )
            .expect("sampled estimate");
        assert!(estimate.size_bytes > 0);
        assert!(!estimate.exact);

        let invalid_edit = EditSpec {
            trim_start_ms: 4_000,
            trim_end_ms: Some(3_000),
            ..identity.clone()
        };
        assert!(matches!(
            toolchain.estimate_export_size(
                &source,
                &invalid_edit,
                &preserve_mp4,
                &CancelToken::default()
            ),
            Err(MediaToolError::InvalidEdit(_))
        ));
        assert!(
            toolchain
                .estimate_export_size(
                    &source,
                    &identity,
                    &ExportSpec {
                        format: ExportFormat::WebM,
                        ..preserve_mp4.clone()
                    },
                    &CancelToken::default(),
                )
                .is_err()
        );
        assert!(matches!(
            toolchain.estimate_export_size(
                &source,
                &identity,
                &ExportSpec {
                    max_size_bytes: Some(1),
                    ..preserve_mp4.clone()
                },
                &CancelToken::default(),
            ),
            Err(MediaToolError::UnattainableTarget)
        ));

        let scratch_before = export_estimate_scratch_entries();
        let broken = MediaToolchain::new(directory.path().join("missing-ffmpeg"), ffprobe);
        assert!(
            broken
                .estimate_export_size(&source, &short_edit, &preserve_mp4, &CancelToken::default(),)
                .is_err()
        );
        assert_eq!(export_estimate_scratch_entries(), scratch_before);
        assert_eq!(std::fs::read(source).unwrap(), source_bytes);
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn edited_stills_hold_the_final_frame_through_mp4_and_sparse_gif_duration() {
        let Some((tools, ffmpeg, _)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        for (extension, rate, final_frame, duration_ms) in
            [("mp4", 10, 9, 1_000), ("gif", 2, 1, 3_000)]
        {
            let source = directory.path().join(format!("last.{extension}"));
            let mut command = std::process::Command::new(&ffmpeg);
            command.args(["-v", "error", "-y", "-f", "lavfi", "-i"]);
            command.arg(format!("color=red:size=320x180:rate={rate}:duration=1"));
            command.args([
                "-vf",
                &format!("drawbox=color=blue:t=fill:enable='eq(n,{final_frame})'"),
            ]);
            if extension == "mp4" {
                command.args(["-c:v", "mpeg4", "-q:v", "2", "-an"]);
            } else {
                command.args(["-final_delay", "250"]);
            }
            assert!(command.arg(&source).status().unwrap().success());
            assert_eq!(
                tools.probe(&source).unwrap().metadata.duration_ms,
                Some(duration_ms)
            );
            let original = std::fs::read(&source).unwrap();
            let edit = EditSpec {
                crop: Some(crate::CropRect {
                    x: 40,
                    y: 10,
                    width: 180,
                    height: 140,
                }),
                output_width: Some(120),
                output_height: Some(110),
                ..EditSpec::default()
            };
            let export = ExportSpec {
                format: ExportFormat::Mp4,
                quality: QualityPreset::Preserve,
                max_size_bytes: None,
                frames_per_second: None,
                gif_max_colors: None,
            };
            for (position, channel) in [(0, 0), (duration_ms - 1, 2)] {
                let output = directory.path().join(format!("{extension}-{position}.png"));
                tools
                    .extract_edited_frame(
                        &source,
                        &edit,
                        &export,
                        position,
                        &output,
                        &CancelToken::default(),
                    )
                    .unwrap();
                assert_eq!(
                    (
                        tools.probe(&output).unwrap().metadata.width,
                        tools.probe(&output).unwrap().metadata.height
                    ),
                    (120, 110)
                );
                // The editor's preview path (trusted probe, light PNG
                // compression) must decode to exactly the same pixels.
                let preview = directory
                    .path()
                    .join(format!("{extension}-{position}-preview.png"));
                tools
                    .extract_preview_frame(
                        &source,
                        &tools.probe(&source).unwrap(),
                        &edit,
                        &export,
                        position,
                        &preview,
                        &CancelToken::default(),
                    )
                    .unwrap();
                let pixels = |path: &std::path::Path| {
                    let output = std::process::Command::new(&ffmpeg)
                        .args(["-v", "error", "-i"])
                        .arg(path)
                        .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
                        .output()
                        .unwrap();
                    assert!(output.status.success());
                    output.stdout
                };
                assert_eq!(
                    pixels(&preview),
                    pixels(&output),
                    "{extension} at {position}"
                );
                let rgb = sample_rgb(&ffmpeg, &output, 0);
                assert!(
                    rgb[channel] > 220
                        && rgb[(channel + 1) % 3] < 30
                        && rgb[(channel + 2) % 3] < 30,
                    "{extension} at {position}: {rgb:?}"
                );
            }
            let source_frame = directory.path().join(format!("{extension}-source.png"));
            tools
                .extract_source_frame(
                    &source,
                    duration_ms - 1,
                    &source_frame,
                    &CancelToken::default(),
                )
                .unwrap();
            let probe = tools.probe(&source_frame).unwrap();
            assert_eq!((probe.metadata.width, probe.metadata.height), (320, 180));
            let rgb = sample_rgb(&ffmpeg, &source_frame, 0);
            assert_eq!(
                rgb,
                sample_rgb(&ffmpeg, &source, final_frame * 1_000 / rate)
            );
            assert!(
                rgb[2] > 140 && rgb[0] < 30 && rgb[1] < 30,
                "uncropped {extension}: {rgb:?}"
            );
            let accepted = std::fs::read(&source_frame).unwrap();
            let cancel = CancelToken::default();
            cancel.cancel();
            assert!(matches!(
                tools.extract_source_frame(&source, duration_ms - 1, &source_frame, &cancel),
                Err(MediaToolError::Cancelled)
            ));
            assert!(
                tools
                    .extract_source_frame(
                        &directory.path().join("missing.mp4"),
                        duration_ms - 1,
                        &source_frame,
                        &CancelToken::default()
                    )
                    .is_err()
            );
            assert_eq!(
                std::fs::read(&source_frame).unwrap(),
                accepted,
                "failed/cancelled seeks cannot replace the accepted frame"
            );
            assert!(!std::fs::read_dir(directory.path()).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".captures-")
            }));
            assert_eq!(std::fs::read(source).unwrap(), original);
        }
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn portrait_gif_palette_preserves_late_scene_colors() {
        let Some((toolchain, ffmpeg, _)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.mp4");
        let preview = directory.path().join("preview.png");
        let destination = directory.path().join("trimmed.gif");
        create_portrait_color_recording(&ffmpeg, &source);
        let source_bytes = std::fs::read(&source).expect("source bytes");
        let edit = EditSpec {
            trim_start_ms: 1_100,
            trim_end_ms: Some(2_300),
            ..EditSpec::default()
        };
        let export = ExportSpec {
            format: ExportFormat::Gif,
            quality: QualityPreset::Preserve,
            max_size_bytes: None,
            frames_per_second: None,
            gif_max_colors: None,
        };

        toolchain
            .extract_edited_frame(
                &source,
                &edit,
                &export,
                2_100,
                &preview,
                &CancelToken::default(),
            )
            .expect("blue preview");
        toolchain
            .export(
                &source,
                &destination,
                &edit,
                &export,
                &CancelToken::default(),
                |_| {},
            )
            .expect("portrait GIF export");

        for path in [&preview, &destination] {
            let metadata = toolchain.probe(path).expect("output probe").metadata;
            assert_eq!((metadata.width, metadata.height), (640, 1_440));
        }
        let green = sample_rgb(&ffmpeg, &destination, 200);
        assert!(
            green[1] > 100 && green[0] < 20 && green[2] < 20,
            "early trimmed frame should remain green, got {green:?}"
        );
        let preview_blue = sample_rgb(&ffmpeg, &preview, 0);
        let gif_blue = sample_rgb(&ffmpeg, &destination, 1_000);
        for (name, blue) in [("preview", preview_blue), ("GIF", gif_blue)] {
            assert!(
                blue[2] > 220 && blue[0] < 20 && blue[1] < 20,
                "late {name} frame should remain blue, got {blue:?}"
            );
        }
        assert_eq!(
            std::fs::read(source).expect("unchanged source bytes"),
            source_bytes
        );
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn cross_platform_media_pipeline_encodes_and_muxes_audio_tracks() {
        let Some((toolchain, ffmpeg, _)) = cross_platform_toolchain() else {
            return;
        };

        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.mp4");
        let destination = directory.path().join("crop.mp4");
        let status = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "1",
                "-c:v",
                "mpeg4",
                "-q:v",
                "2",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&source)
            .status()
            .expect("bundled FFmpeg starts");
        assert!(status.success(), "test recording generated");

        let mut edit = EditSpec {
            crop: Some(CropRect {
                x: 10,
                y: 10,
                width: 300,
                height: 160,
            }),
            ..EditSpec::default()
        };
        edit.audio.source_has_system_audio = true;
        toolchain
            .export(
                &source,
                &destination,
                &edit,
                &ExportSpec {
                    format: ExportFormat::Mp4,
                    quality: QualityPreset::Preserve,
                    max_size_bytes: None,
                    frames_per_second: Some(30),
                    gif_max_colors: None,
                },
                &CancelToken::default(),
                |_| {},
            )
            .expect("OpenH264 crop and audio mux");

        let probe = toolchain.probe(&destination).expect("edited probe");
        assert_eq!((probe.metadata.width, probe.metadata.height), (300, 160));
        assert!(probe.has_audio);
        let codec = std::process::Command::new(&toolchain.ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
            ])
            .arg(destination)
            .output()
            .expect("codec probe");
        assert!(codec.status.success());
        assert_eq!(String::from_utf8_lossy(&codec.stdout).trim(), "h264");

        let system_audio = directory.path().join("system.wav");
        let microphone = directory.path().join("microphone.wav");
        for (path, frequency) in [(&system_audio, 440), (&microphone, 880)] {
            let source = format!("sine=frequency={frequency}:sample_rate=48000");
            let status = std::process::Command::new(&ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    &source,
                    "-t",
                    "1",
                    "-c:a",
                    "pcm_f32le",
                ])
                .arg(path)
                .status()
                .expect("audio fixture generated");
            assert!(status.success());
        }
        let assembled = directory.path().join("assembled.mp4");
        let outcome = toolchain
            .assemble_recording(
                &[RecordingSegmentInput {
                    video_path: source.clone(),
                    system_audio_path: Some(system_audio),
                    system_audio_offset_ms: 0,
                    microphone_path: Some(microphone),
                    microphone_offset_ms: 0,
                    duration_ms: 1_000,
                }],
                &assembled,
                directory.path(),
                RecordingAssemblyKind::Video {
                    capture_system_audio: true,
                },
                &CancelToken::default(),
            )
            .expect("independent audio tracks assembled");
        assert!(outcome.has_microphone_audio);
        assert_eq!(outcome.probe.audio_stream_count, 3);

        let front_left_mic = directory.path().join("microphone-fl.wav");
        let status = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "1",
                "-ac",
                "1",
                "-ch_layout",
                "FL",
                "-c:a",
                "pcm_f32le",
            ])
            .arg(&front_left_mic)
            .status()
            .expect("front-left microphone fixture generated");
        assert!(status.success());
        let assembled_front_left = directory.path().join("assembled-fl.mp4");
        toolchain
            .assemble_recording_segments(
                &[RecordingSegmentInput {
                    video_path: source,
                    system_audio_path: None,
                    system_audio_offset_ms: 0,
                    microphone_path: Some(front_left_mic),
                    microphone_offset_ms: 0,
                    duration_ms: 1_000,
                }],
                &assembled_front_left,
                RecordingAudioLayout {
                    system_audio: false,
                    microphone_audio: true,
                },
                &CancelToken::default(),
            )
            .expect("front-left microphone audio assembled");
        let probe = toolchain
            .probe(&assembled_front_left)
            .expect("front-left recording probe");
        assert!(probe.has_audio);
        assert_eq!(probe.audio_stream_count, 1);
        let (left_rms, right_rms) =
            stereo_channel_rms(&ffmpeg, &assembled_front_left).expect("channel energy");
        assert!(
            left_rms > 0.01 && right_rms > 0.01,
            "centered microphone should be audible on both channels, got L={left_rms} R={right_rms}"
        );
        let louder = left_rms.max(right_rms);
        let quieter = left_rms.min(right_rms);
        assert!(
            quieter / louder > 0.9,
            "Front Left microphone should be duplicated, not left-only, got L={left_rms} R={right_rms}"
        );
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn recording_assembly_produces_silent_video_and_multisegment_gif() {
        let Some((toolchain, ffmpeg, _)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().expect("temporary directory");
        let first = directory.path().join("first.mp4");
        let second = directory.path().join("second.mp4");
        create_cross_platform_segment(&ffmpeg, &first);
        create_cross_platform_segment(&ffmpeg, &second);
        let segment = |video_path| RecordingSegmentInput {
            video_path,
            system_audio_path: None,
            system_audio_offset_ms: 37,
            microphone_path: None,
            microphone_offset_ms: -19,
            duration_ms: 500,
        };

        let video = directory.path().join("assembled.mp4");
        let video_outcome = toolchain
            .assemble_recording(
                &[segment(first.clone())],
                &video,
                directory.path(),
                RecordingAssemblyKind::Video {
                    capture_system_audio: false,
                },
                &CancelToken::default(),
            )
            .expect("silent video assembled");
        assert!(!video_outcome.probe.has_audio);
        assert!(!video_outcome.has_microphone_audio);
        assert_eq!(video_outcome.probe.metadata.kind, MediaKind::Video);

        let gif = directory.path().join("assembled.gif");
        let gif_outcome = toolchain
            .assemble_recording(
                &[segment(first), segment(second)],
                &gif,
                directory.path(),
                RecordingAssemblyKind::Gif {
                    frames_per_second: 10,
                    max_width: 120,
                    max_colors: 64,
                },
                &CancelToken::default(),
            )
            .expect("multi-segment GIF assembled");
        assert_eq!(gif_outcome.probe.metadata.kind, MediaKind::Gif);
        assert_eq!(gif_outcome.probe.metadata.width, 120);
        assert!(!gif_outcome.has_microphone_audio);
        assert!(directory.path().join("master.mp4").is_file());
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn recording_assembly_cancellation_does_not_publish_gif() {
        let Some((toolchain, ffmpeg, _)) = cross_platform_toolchain() else {
            return;
        };
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.mp4");
        let destination = directory.path().join("assembled.gif");
        create_cross_platform_segment(&ffmpeg, &source);
        let cancel = CancelToken::default();
        cancel.cancel();

        let error = toolchain
            .assemble_recording(
                &[RecordingSegmentInput {
                    video_path: source,
                    system_audio_path: None,
                    system_audio_offset_ms: 0,
                    microphone_path: None,
                    microphone_offset_ms: 0,
                    duration_ms: 500,
                }],
                &destination,
                directory.path(),
                RecordingAssemblyKind::Gif {
                    frames_per_second: 10,
                    max_width: 120,
                    max_colors: 64,
                },
                &cancel,
            )
            .expect_err("cancelled GIF assembly");
        assert!(matches!(error, super::MediaToolError::Cancelled));
        assert!(!destination.exists());
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn stereo_channel_rms(
        ffmpeg: &std::path::Path,
        input: &std::path::Path,
    ) -> Result<(f32, f32), String> {
        let output = std::process::Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(input)
            .args(["-map", "0:a:0", "-f", "f32le", "-ac", "2", "-"])
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        let samples = output
            .stdout
            .chunks_exact(4)
            .map(|bytes| f32::from_le_bytes(bytes.try_into().expect("f32le sample")))
            .collect::<Vec<_>>();
        if samples.len() < 2 {
            return Err("PCM dump was empty".to_owned());
        }
        let mut left_sum = 0.0_f32;
        let mut right_sum = 0.0_f32;
        let mut frames = 0.0_f32;
        for pair in samples.chunks_exact(2) {
            left_sum += pair[0] * pair[0];
            right_sum += pair[1] * pair[1];
            frames += 1.0;
        }
        Ok(((left_sum / frames).sqrt(), (right_sum / frames).sqrt()))
    }

    fn find_real_media_tools() -> Option<(MediaToolchain, std::path::PathBuf, std::path::PathBuf)> {
        let env_ffmpeg = std::env::var_os("CAPTURES_TEST_FFMPEG").map(std::path::PathBuf::from);
        let env_ffprobe = std::env::var_os("CAPTURES_TEST_FFPROBE").map(std::path::PathBuf::from);
        if let (Some(ffmpeg), Some(ffprobe)) = (env_ffmpeg, env_ffprobe)
            && ffmpeg.is_file()
            && ffprobe.is_file()
        {
            return Some((
                MediaToolchain::new(ffmpeg.clone(), ffprobe.clone()),
                ffmpeg,
                ffprobe,
            ));
        }
        let ffmpeg = std::path::PathBuf::from("ffmpeg");
        let ffprobe = std::path::PathBuf::from("ffprobe");
        let ffmpeg_ok = std::process::Command::new(&ffmpeg)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        let ffprobe_ok = std::process::Command::new(&ffprobe)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if ffmpeg_ok && ffprobe_ok {
            Some((
                MediaToolchain::new(ffmpeg.clone(), ffprobe.clone()),
                ffmpeg,
                ffprobe,
            ))
        } else {
            None
        }
    }

    fn sample_image_pixel_rgb(
        ffmpeg: &std::path::Path,
        image: &std::path::Path,
        x: u32,
        y: u32,
    ) -> [u8; 3] {
        let output = std::process::Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(image)
            .args([
                "-vf",
                &format!("crop=1:1:{x}:{y},format=rgb24"),
                "-frames:v",
                "1",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .expect("image pixel sampled");
        assert!(output.status.success(), "image pixel sampled");
        output.stdout[..3].try_into().expect("one RGB pixel")
    }

    #[test]
    fn playback_audio_filter_scales_wall_duration_for_non_unit_rates() {
        let base = "[0:a]volume=1.0000[audio_out]";
        let unit = playback_audio_filter_at_rate(base, 1_000, 1.0);
        assert!(!unit.contains("atempo="));
        assert!(unit.contains("atrim=duration=1.000"));
        let half = playback_audio_filter_at_rate(base, 1_000, 0.5);
        assert!(half.contains("atrim=duration=1.000,atempo=0.5000,apad,atrim=duration=2.000"));
        let double = playback_audio_filter_at_rate(base, 1_000, 2.0);
        assert!(double.contains("atrim=duration=1.000,atempo=2.0000,apad,atrim=duration=0.500"));
    }

    #[test]
    fn playback_rate_validates_bounds_paces_slow_motion_and_preserves_60fps_frames() {
        use std::sync::{Arc, atomic::AtomicBool};

        let Some((tools, ffmpeg, _ffprobe)) = find_real_media_tools() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("sixty.mp4");
        assert!(
            std::process::Command::new(&ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=64x48:rate=60:duration=0.5",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:sample_rate=48000:duration=0.5",
                    "-c:v",
                    "mpeg4",
                    "-q:v",
                    "2",
                    "-c:a",
                    "aac",
                ])
                .arg(&source)
                .status()
                .unwrap()
                .success()
        );
        let probe = tools.probe(&source).unwrap();
        let edit = EditSpec::default();
        let spec = ExportSpec {
            format: ExportFormat::Mp4,
            quality: QualityPreset::Preserve,
            max_size_bytes: None,
            frames_per_second: None,
            gif_max_colors: None,
        };
        let cancel = CancelToken::default();
        let looping = Arc::new(AtomicBool::new(false));

        for invalid in [0.0, 0.04, 2.01, f64::NAN, f64::INFINITY] {
            let err = tools
                .looping_playback_at_rate(
                    &source,
                    &probe,
                    &edit,
                    &spec,
                    0,
                    false,
                    looping.clone(),
                    invalid,
                    &cancel,
                )
                .err()
                .expect("invalid rate must be rejected");
            assert!(matches!(err, MediaToolError::InvalidEdit(_)), "{invalid}");
        }

        // At 0.05× on a 60 fps clip with audio, playback stays silent (muted below 0.5×),
        // preserves all 60 source fps (~16 ms per source frame -> ~333 ms wall clock per frame).
        let mut slow = tools
            .looping_playback_at_rate(
                &source,
                &probe,
                &edit,
                &spec,
                0,
                true,
                looping.clone(),
                0.05,
                &cancel,
            )
            .unwrap();
        assert!(!slow.audio_enabled());
        assert_eq!(slow.playback_rate(), 0.05);
        assert_eq!(slow.frames_per_second(), 60);
        let first = slow.next_frame().unwrap().unwrap();
        let started = std::time::Instant::now();
        let second = slow.next_frame().unwrap().unwrap();
        let delta = started.elapsed();
        assert_eq!(first.position_ms, 0);
        assert!(second.position_ms > 0 && second.position_ms <= 25);
        assert!(
            delta >= std::time::Duration::from_millis(200),
            "0.05x must pace frames slowly, got {delta:?}"
        );
        drop(slow);

        // At 2.0×, decoder caps to 15 source fps so wall-clock rate stays at 30 fps.
        let fast = tools
            .looping_playback_at_rate(
                &source, &probe, &edit, &spec, 0, false, looping, 2.0, &cancel,
            )
            .unwrap();
        assert_eq!(fast.frames_per_second(), 15);
        assert_eq!(fast.playback_rate(), 2.0);
        drop(fast);
    }

    #[test]
    fn timeline_range_sprite_extracts_zoomed_window_and_end_tail() {
        let Some((tools, ffmpeg, _ffprobe)) = find_real_media_tools() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("colors.mp4");
        assert!(
            std::process::Command::new(&ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=red:size=80x48:rate=30:duration=0.5",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=green:size=80x48:rate=30:duration=0.5",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=blue:size=80x48:rate=30:duration=0.5",
                    "-filter_complex",
                    "[0:v][1:v][2:v]concat=n=3:v=1:a=0",
                    "-c:v",
                    "mpeg4",
                    "-q:v",
                    "2",
                    "-an",
                ])
                .arg(&source)
                .status()
                .unwrap()
                .success()
        );
        let cancel = CancelToken::default();

        // Zoomed middle window covering green (500..1000) and blue (1000..1500).
        let mid_out = directory.path().join("mid.png");
        tools
            .create_timeline_range_sprite(
                &source,
                &mid_out,
                super::TimelineRangeSpriteSpec {
                    start_ms: 500,
                    duration_ms: 1_000,
                    frame_count: 12,
                    frame_width: 40,
                    frame_height: 24,
                },
                &cancel,
            )
            .unwrap();
        let mid_probe = tools.probe(&mid_out).unwrap();
        assert_eq!(
            (mid_probe.metadata.width, mid_probe.metadata.height),
            (480, 24)
        );
        let first_tile = sample_image_pixel_rgb(&ffmpeg, &mid_out, 20, 12);
        let last_tile = sample_image_pixel_rgb(&ffmpeg, &mid_out, 460, 12);
        assert!(
            first_tile[1] > 100 && first_tile[0] < 40 && first_tile[2] < 40,
            "first tile should be green: {first_tile:?}"
        );
        assert!(
            last_tile[2] > 200 && last_tile[0] < 40 && last_tile[1] < 40,
            "last tile should be blue: {last_tile:?}"
        );

        // Very end tail (last 200ms): must still emit all 12 blue tiles without failing.
        let tail_out = directory.path().join("tail.png");
        tools
            .create_timeline_range_sprite(
                &source,
                &tail_out,
                super::TimelineRangeSpriteSpec {
                    start_ms: 1_300,
                    duration_ms: 200,
                    frame_count: 12,
                    frame_width: 40,
                    frame_height: 24,
                },
                &cancel,
            )
            .unwrap();
        let tail_probe = tools.probe(&tail_out).unwrap();
        assert_eq!(
            (tail_probe.metadata.width, tail_probe.metadata.height),
            (480, 24)
        );
        let tail_pixel = sample_image_pixel_rgb(&ffmpeg, &tail_out, 460, 12);
        assert!(
            tail_pixel[2] > 200 && tail_pixel[0] < 40 && tail_pixel[1] < 40,
            "tail tile should be blue: {tail_pixel:?}"
        );
    }
}
