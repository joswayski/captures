//! Hardware H.264 on Linux: I420 frames are piped to the system FFmpeg's
//! VA-API encoder (Intel and AMD) or NVENC (NVIDIA, whose VA-API driver only
//! decodes). The bundled LGPL FFmpeg is built without either so it keeps
//! starting on machines without their libraries; recording probes the system
//! one and otherwise keeps the openh264 software encoder.

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    H264Mp4Error, H264Mp4Info, MAX_FRAME_RATE, bgra_to_nv12_strided, build_i420_pool, rgb_to_nv12,
    rgba_to_nv12_strided,
};
#[cfg(test)]
use crate::{bgra_to_i420_strided, rgb_to_i420, rgba_to_i420_strided};

/// Raw pixel layout written to FFmpeg's stdin pipe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InputPixelFormat {
    #[cfg(test)]
    I420,
    Nv12,
}

impl InputPixelFormat {
    fn ffmpeg_name(self) -> &'static str {
        match self {
            #[cfg(test)]
            Self::I420 => "yuv420p",
            Self::Nv12 => "nv12",
        }
    }
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// A probe's size and frame rate.
type ProbeKey = (u32, u32, u16);
/// Render nodes whose VA-API encoded a test clip, per size and rate.
static VAAPI_PROBES: Mutex<Vec<(ProbeKey, Option<PathBuf>)>> = Mutex::new(Vec::new());
/// Whether NVENC encoded a test clip, per size and rate.
static NVENC_PROBES: Mutex<Vec<(ProbeKey, bool)>> = Mutex::new(Vec::new());
/// Serializes in-flight FFmpeg probes so a warm-up thread and a concurrent
/// `VideoWriter::create` share one test encode instead of spawning two.
static PROBE_LOCK: Mutex<()> = Mutex::new(());
/// Set once `Command::new("ffmpeg").spawn()` returns `NotFound` so new region
/// dimensions skip spawning missing processes.
static FFMPEG_MISSING: AtomicBool = AtomicBool::new(false);

/// A frame for the pipe-writer thread: optionally repeat the previous frame
/// across missed slots and then write a new YUV frame `write_new` times, or
/// repeat the last frame `n` more times. Combining repeats and the new frame
/// avoids back-to-back blocking sends on the capacity-1 sync channel.
enum PipeWrite {
    Frame {
        repeat_previous: u64,
        frame: Vec<u8>,
        write_new: u64,
    },
    Repeat(u64),
}

/// An H.264 MP4 encoded by an FFmpeg child process. Frames are placed on the
/// constant frame-rate grid by timestamp: a late frame fills the slots it
/// missed and `finish` holds the last frame until the end timestamp, so the
/// track lasts as long as the recording, like the software writer's.
///
/// A 4K I420 frame is 12.4 MB, and writing it blocks until FFmpeg has read
/// it, so a writer thread does the writes while the next frame converts.
pub struct FfmpegH264Writer {
    child: Child,
    frames_tx: Option<SyncSender<PipeWrite>>,
    /// Written frames come back here for reuse; at most three exist.
    recycled: Receiver<Vec<u8>>,
    writer: Option<thread::JoinHandle<std::io::Result<()>>>,
    stderr: Option<thread::JoinHandle<String>>,
    output_path: PathBuf,
    width: usize,
    frame_rate: u16,
    pixel_format: InputPixelFormat,
    /// Bytes in one contiguous YUV 4:2:0 frame (I420 or NV12).
    frame_len: usize,
    /// Recording-scoped Rayon pool for YUV conversion; dropped when stopped.
    pool: Option<rayon::ThreadPool>,
    frames: u64,
    completed: bool,
}

/// How many previous-frame repeats and new-frame writes `slot` needs when
/// `frames` constant-rate slots have already been emitted. When a frame arrives
/// after missed slots (`slot > frames`) and a prior frame already exists
/// (`frames > 0`), hold the prior frame across the missed slots so visual
/// transitions stay aligned with their capture timestamps instead of shifting
/// earlier. If the very first frame arrives at `slot > 0`, fill `0..=slot`
/// with it because there is no prior frame to hold.
fn plan_frame_writes(frames: u64, slot: u64) -> Option<(u64, u64)> {
    if slot < frames {
        return None;
    }
    if frames == 0 {
        Some((0, slot + 1))
    } else {
        Some((slot - frames, 1))
    }
}

impl FfmpegH264Writer {
    /// The VA-API writer when the system FFmpeg encoded a test clip of this
    /// size on a render node. The probe result is cached per size and rate.
    pub fn vaapi(
        output_path: &Path,
        width: u32,
        height: u32,
        frame_rate: u16,
        bitrate_bps: u32,
    ) -> Option<Self> {
        let device = vaapi_device(width, height, frame_rate)?;
        Self::create(
            Path::new("ffmpeg"),
            &vaapi_env(),
            &vaapi_device_args(&device),
            &vaapi_encoder_args(bitrate_bps, frame_rate, false),
            InputPixelFormat::Nv12,
            output_path,
            width,
            height,
            frame_rate,
        )
        .ok()
    }

    /// The NVENC writer when the system FFmpeg encoded a test clip of this
    /// size on an NVIDIA GPU. FFmpeg loads NVENC from the NVIDIA driver, so
    /// this needs no VA-API driver. The probe result is cached like VA-API's.
    pub fn nvenc(
        output_path: &Path,
        width: u32,
        height: u32,
        frame_rate: u16,
        bitrate_bps: u32,
    ) -> Option<Self> {
        if !nvenc_available((width, height, frame_rate)) {
            return None;
        }
        Self::create(
            Path::new("ffmpeg"),
            &[],
            &[],
            &nvenc_encoder_args(bitrate_bps, frame_rate),
            InputPixelFormat::Nv12,
            output_path,
            width,
            height,
            frame_rate,
        )
        .ok()
    }

    /// Whether VA-API or NVENC encodes this size and rate, probing them
    /// (each up to `PROBE_TIMEOUT`) when they have not been yet.
    pub fn hardware_available(width: u32, height: u32, frame_rate: u16) -> bool {
        vaapi_device(width, height, frame_rate).is_some()
            || nvenc_available((width, height, frame_rate))
    }

    /// [`Self::hardware_available`] from earlier probes, without probing or
    /// waiting for one in progress; `None` when that is not known yet.
    pub fn hardware_available_cached(width: u32, height: u32, frame_rate: u16) -> Option<bool> {
        let key = (width, height, frame_rate);
        let vaapi = VAAPI_PROBES.try_lock().ok()?;
        match lookup_probe(&vaapi, key, |device| device.is_some())? {
            Some(_) => Some(true),
            None => {
                let nvenc = NVENC_PROBES.try_lock().ok()?;
                lookup_probe(&nvenc, key, |available| *available)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create(
        ffmpeg: &Path,
        env: &[(&str, &str)],
        device_args: &[String],
        encoder_args: &[String],
        pixel_format: InputPixelFormat,
        output_path: &Path,
        width: u32,
        height: u32,
        frame_rate: u16,
    ) -> Result<Self, H264Mp4Error> {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(H264Mp4Error::InvalidDimensions);
        }
        if !(1..=MAX_FRAME_RATE).contains(&frame_rate) {
            return Err(H264Mp4Error::InvalidFrameRate);
        }
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut child = Command::new(ffmpeg)
            .envs(env.iter().copied())
            .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
            .args(device_args)
            .args(["-f", "rawvideo", "-pix_fmt", pixel_format.ffmpeg_name()])
            .args(["-color_range", "tv", "-colorspace", "smpte170m"])
            .arg("-video_size")
            .arg(format!("{width}x{height}"))
            .arg("-framerate")
            .arg(frame_rate.to_string())
            .args(["-i", "pipe:0"])
            .args(encoder_args)
            // The same BT.601 limited-range label the software writer uses.
            .args(["-color_range", "tv", "-colorspace", "smpte170m"])
            .args(["-color_primaries", "smpte170m", "-color_trc", "smpte170m"])
            .args(["-an", "-f", "mp4", "-y"])
            .arg(output_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().ok_or(H264Mp4Error::EmptyRecording)?;
        let (frames_tx, frames_rx) = mpsc::sync_channel::<PipeWrite>(1);
        let (recycle_tx, recycled) = mpsc::channel();
        let writer = thread::Builder::new()
            .name("captures-ffmpeg-pipe".to_owned())
            .spawn(move || {
                let mut last: Option<Vec<u8>> = None;
                for write in frames_rx {
                    match write {
                        PipeWrite::Frame {
                            repeat_previous,
                            frame,
                            write_new,
                        } => {
                            if repeat_previous > 0
                                && let Some(prev) = &last
                            {
                                for _ in 0..repeat_previous {
                                    stdin.write_all(prev)?;
                                }
                            }
                            if let Some(old) = last.replace(frame) {
                                let _ = recycle_tx.send(old);
                            }
                            if let Some(current) = &last {
                                for _ in 0..write_new {
                                    stdin.write_all(current)?;
                                }
                            }
                        }
                        PipeWrite::Repeat(repeats) => {
                            if let Some(frame) = &last {
                                for _ in 0..repeats {
                                    stdin.write_all(frame)?;
                                }
                            }
                        }
                    }
                }
                Ok(())
            });
        let writer = match writer {
            Ok(writer) => writer,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.into());
            }
        };
        let stderr = child.stderr.take().map(|mut stderr| {
            thread::spawn(move || {
                let mut text = String::new();
                let _ = stderr.read_to_string(&mut text);
                text
            })
        });
        let pixels = width as usize * height as usize;
        Ok(Self {
            child,
            frames_tx: Some(frames_tx),
            recycled,
            writer: Some(writer),
            stderr,
            output_path: output_path.to_path_buf(),
            width: width as usize,
            frame_rate,
            pixel_format,
            frame_len: pixels + pixels / 2,
            pool: if (height as usize / 2) >= 64 {
                build_i420_pool()
            } else {
                None
            },
            frames: 0,
            completed: false,
        })
    }

    pub fn encode_rgb(&mut self, rgb: &[u8], timestamp_ms: u64) -> Result<bool, H264Mp4Error> {
        let pixels = self.frame_len / 3 * 2;
        if rgb.len() != pixels * 3 {
            return Err(H264Mp4Error::InvalidFrame);
        }
        let slot = self.slot(timestamp_ms);
        let Some((repeat_previous, write_new)) = plan_frame_writes(self.frames, slot) else {
            return Ok(false);
        };
        let mut frame = self
            .recycled
            .try_recv()
            .unwrap_or_else(|_| vec![0; self.frame_len]);
        let (y, chroma) = frame.split_at_mut(pixels);
        match self.pixel_format {
            #[cfg(test)]
            InputPixelFormat::I420 => {
                let (u, v) = chroma.split_at_mut(pixels / 4);
                rgb_to_i420(rgb, self.width, y, u, v, self.pool.as_ref());
            }
            InputPixelFormat::Nv12 => {
                rgb_to_nv12(rgb, self.width, y, chroma, self.pool.as_ref());
            }
        }
        self.send(PipeWrite::Frame {
            repeat_previous,
            frame,
            write_new,
        })?;
        self.frames = slot + 1;
        Ok(true)
    }

    /// Encode a strided RGBA frame directly into this writer's YUV 4:2:0
    /// input layout (I420 or NV12) without packing an intermediate RGB24 buffer.
    pub fn encode_rgba_strided(
        &mut self,
        rgba: &[u8],
        stride: usize,
        timestamp_ms: u64,
    ) -> Result<bool, H264Mp4Error> {
        self.encode_packed4_strided(rgba, stride, timestamp_ms, false)
    }

    /// Encode a strided BGRA/BGRx frame directly into this writer's YUV 4:2:0
    /// input layout (I420 or NV12), skipping both RGBA swizzling and RGB24 packing.
    pub fn encode_bgra_strided(
        &mut self,
        bgra: &[u8],
        stride: usize,
        timestamp_ms: u64,
    ) -> Result<bool, H264Mp4Error> {
        self.encode_packed4_strided(bgra, stride, timestamp_ms, true)
    }

    fn encode_packed4_strided(
        &mut self,
        pixels_buf: &[u8],
        stride: usize,
        timestamp_ms: u64,
        bgra: bool,
    ) -> Result<bool, H264Mp4Error> {
        let pixels = self.frame_len / 3 * 2;
        let height = pixels / self.width.max(1);
        let row_bytes = self
            .width
            .checked_mul(4)
            .ok_or(H264Mp4Error::InvalidFrame)?;
        let required = height
            .checked_sub(1)
            .and_then(|rows| rows.checked_mul(stride))
            .and_then(|offset| offset.checked_add(row_bytes))
            .ok_or(H264Mp4Error::InvalidFrame)?;
        if stride < row_bytes || pixels_buf.len() < required {
            return Err(H264Mp4Error::InvalidFrame);
        }
        let slot = self.slot(timestamp_ms);
        let Some((repeat_previous, write_new)) = plan_frame_writes(self.frames, slot) else {
            return Ok(false);
        };
        let mut frame = self
            .recycled
            .try_recv()
            .unwrap_or_else(|_| vec![0; self.frame_len]);
        let (y, chroma) = frame.split_at_mut(pixels);
        match (self.pixel_format, bgra) {
            #[cfg(test)]
            (InputPixelFormat::I420, false) => {
                let (u, v) = chroma.split_at_mut(pixels / 4);
                rgba_to_i420_strided(
                    pixels_buf,
                    self.width,
                    height,
                    stride,
                    y,
                    u,
                    v,
                    self.pool.as_ref(),
                );
            }
            #[cfg(test)]
            (InputPixelFormat::I420, true) => {
                let (u, v) = chroma.split_at_mut(pixels / 4);
                bgra_to_i420_strided(
                    pixels_buf,
                    self.width,
                    height,
                    stride,
                    y,
                    u,
                    v,
                    self.pool.as_ref(),
                );
            }
            (InputPixelFormat::Nv12, false) => {
                rgba_to_nv12_strided(
                    pixels_buf,
                    self.width,
                    height,
                    stride,
                    y,
                    chroma,
                    self.pool.as_ref(),
                );
            }
            (InputPixelFormat::Nv12, true) => {
                bgra_to_nv12_strided(
                    pixels_buf,
                    self.width,
                    height,
                    stride,
                    y,
                    chroma,
                    self.pool.as_ref(),
                );
            }
        }
        self.send(PipeWrite::Frame {
            repeat_previous,
            frame,
            write_new,
        })?;
        self.frames = slot + 1;
        Ok(true)
    }

    /// Repeat the last encoded I420 frame up to `timestamp_ms` without
    /// re-running `rgb_to_i420` or re-allocating a frame buffer.
    pub fn repeat_frame(&mut self, timestamp_ms: u64) -> Result<bool, H264Mp4Error> {
        if self.frames == 0 {
            return Err(H264Mp4Error::InvalidFrame);
        }
        let slot = self.slot(timestamp_ms);
        if slot < self.frames {
            return Ok(false);
        }
        self.send(PipeWrite::Repeat(slot + 1 - self.frames))?;
        self.frames = slot + 1;
        Ok(true)
    }

    pub fn finish(mut self, end_timestamp_ms: u64) -> Result<H264Mp4Info, H264Mp4Error> {
        if self.frames == 0 {
            return Err(H264Mp4Error::EmptyRecording);
        }
        let end = self.slot(end_timestamp_ms);
        if end > self.frames {
            self.send(PipeWrite::Repeat(end - self.frames))?;
            self.frames = end;
        }
        self.close()?;
        self.completed = true;
        Ok(H264Mp4Info {
            duration_ms: end_timestamp_ms.max(1),
            encoded_frames: self.frames,
            skipped_frames: 0,
        })
    }

    /// The nearest frame-grid slot. Rounding, because a tick's millisecond
    /// timestamp truncates (60 FPS tick 1 arrives at 16 ms, slot 0.96).
    fn slot(&self, timestamp_ms: u64) -> u64 {
        ((u128::from(timestamp_ms) * u128::from(self.frame_rate) + 500) / 1_000)
            .try_into()
            .unwrap_or(u64::MAX)
    }

    fn send(&mut self, write: PipeWrite) -> Result<(), H264Mp4Error> {
        if self
            .frames_tx
            .as_ref()
            .is_some_and(|frames| frames.send(write).is_ok())
        {
            return Ok(());
        }
        // The writer stopped: report why.
        self.close()?;
        Err(H264Mp4Error::Encoder(
            "FFmpeg stopped reading frames".into(),
        ))
    }

    /// Ends the input, then waits for the writer and FFmpeg.
    fn close(&mut self) -> Result<(), H264Mp4Error> {
        drop(self.frames_tx.take());
        let written = self.writer.take().map(thread::JoinHandle::join);
        let status = self.child.wait();
        let stderr = self
            .stderr
            .take()
            .and_then(|reader| reader.join().ok())
            .unwrap_or_default();
        let status = status?;
        match written {
            Some(Ok(Err(error))) => Err(H264Mp4Error::Encoder(format!(
                "FFmpeg stopped reading frames ({error}): {}",
                stderr.trim()
            ))),
            Some(Err(_)) => Err(H264Mp4Error::Encoder("FFmpeg pipe writer panicked".into())),
            _ if !status.success() => Err(H264Mp4Error::Encoder(format!(
                "FFmpeg exited with {status}: {}",
                stderr.trim()
            ))),
            _ => Ok(()),
        }
    }
}

impl Drop for FfmpegH264Writer {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take() {
            // Abandoned before `finish`: kill FFmpeg first so a blocked
            // write fails, then reap child and reader threads.
            drop(self.frames_tx.take());
            let _ = self.child.kill();
            let _ = writer.join();
            let _ = self.child.wait();
        }
        if let Some(stderr) = self.stderr.take() {
            let _ = stderr.join();
        }
        if !self.completed {
            let _ = fs::remove_file(&self.output_path);
        }
    }
}

/// WSL exposes the GPU through Mesa's d3d12 drivers, which VA-API only
/// initializes when both are named; elsewhere libva picks the driver.
fn vaapi_env() -> Vec<(&'static str, &'static str)> {
    if !Path::new("/dev/dxg").exists() {
        return Vec::new();
    }
    [("LIBVA_DRIVER_NAME", "d3d12"), ("GALLIUM_DRIVER", "d3d12")]
        .into_iter()
        .filter(|(name, _)| std::env::var_os(name).is_none())
        .collect()
}

fn vaapi_device_args(device: &Path) -> Vec<String> {
    vec!["-vaapi_device".into(), device.display().to_string()]
}

fn vaapi_encoder_args(bitrate_bps: u32, frame_rate: u16, convert_to_nv12: bool) -> Vec<String> {
    let bitrate = bitrate_bps.max(250_000).to_string();
    let filter = if convert_to_nv12 {
        "format=nv12,hwupload"
    } else {
        "hwupload"
    };
    vec![
        "-vf".into(),
        filter.into(),
        "-c:v".into(),
        "h264_vaapi".into(),
        "-b:v".into(),
        bitrate.clone(),
        "-maxrate".into(),
        bitrate,
        "-g".into(),
        (u32::from(frame_rate) * 2).to_string(),
        "-bf".into(),
        "0".into(),
    ]
}

/// Low-latency constant-bitrate NVENC with no B-frames, like the VA-API
/// settings. NVENC takes the piped NV12 frames directly without CPU planar
/// repacking inside FFmpeg.
fn nvenc_encoder_args(bitrate_bps: u32, frame_rate: u16) -> Vec<String> {
    let bitrate = bitrate_bps.max(250_000).to_string();
    vec![
        "-c:v".into(),
        "h264_nvenc".into(),
        "-preset".into(),
        "p1".into(),
        "-tune".into(),
        "ll".into(),
        "-rc".into(),
        "cbr".into(),
        "-b:v".into(),
        bitrate.clone(),
        "-maxrate".into(),
        bitrate.clone(),
        "-bufsize".into(),
        bitrate,
        "-g".into(),
        (u32::from(frame_rate) * 2).to_string(),
        "-bf".into(),
        "0".into(),
    ]
}

const MAX_PROBE_CACHE: usize = 64;
/// Minimum dimension where a passing larger probe implies smaller regions work
/// (hardware H.264 encoders can reject tiny sizes like <128 px).
const SAFE_SUBSUMPTION_MIN_SIDE: u32 = 256;

/// Look up a cached hardware probe result. In addition to exact `(w, h, fps)`
/// hits, reuse a passing probe when `key` is at least `256×256` and fits within
/// a previously verified `(w, h, fps)` ceiling (so custom Region recordings do
/// not spawn fresh 200-800 ms FFmpeg probes after the display was probed), and
/// reuse a failing probe when `key` is at least as demanding as a previously
/// failed `>= 256×256` probe.
fn lookup_probe<T: Clone>(
    probes: &[(ProbeKey, T)],
    key: ProbeKey,
    succeeded: impl Fn(&T) -> bool,
) -> Option<T> {
    if let Some((_, value)) = probes.iter().find(|(probed, _)| *probed == key) {
        return Some(value.clone());
    }
    let (w, h, fps) = key;
    if w >= SAFE_SUBSUMPTION_MIN_SIDE && h >= SAFE_SUBSUMPTION_MIN_SIDE {
        if let Some((_, value)) = probes.iter().find(|((pw, ph, pfps), value)| {
            succeeded(value) && *pw >= w && *ph >= h && *pfps >= fps
        }) {
            return Some(value.clone());
        }
        if let Some((_, value)) = probes.iter().find(|((pw, ph, pfps), value)| {
            !succeeded(value)
                && *pw >= SAFE_SUBSUMPTION_MIN_SIDE
                && *ph >= SAFE_SUBSUMPTION_MIN_SIDE
                && *pw <= w
                && *ph <= h
                && *pfps <= fps
        }) {
            return Some(value.clone());
        }
    }
    None
}

/// The first render node whose VA-API driver encoded a test clip of this
/// size with the system FFmpeg, cached per size and rate for the process.
fn nvenc_available(key: ProbeKey) -> bool {
    {
        let probes = NVENC_PROBES
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(available) = lookup_probe(&probes, key, |ok| *ok) {
            return available;
        }
    }
    if FFMPEG_MISSING.load(Ordering::Acquire) {
        return false;
    }
    let _probe_guard = PROBE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    {
        let probes = NVENC_PROBES
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(available) = lookup_probe(&probes, key, |ok| *ok) {
            return available;
        }
    }
    let available = encodes_test_clip(&[], &[], &nvenc_encoder_args(1_000_000, key.2), key);
    let mut probes = NVENC_PROBES
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !probes.iter().any(|(probed, _)| *probed == key) {
        if probes.len() >= MAX_PROBE_CACHE {
            probes.remove(0);
        }
        probes.push((key, available));
    }
    available
}

fn vaapi_device(width: u32, height: u32, frame_rate: u16) -> Option<PathBuf> {
    let key = (width, height, frame_rate);
    {
        let probes = VAAPI_PROBES
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(device) = lookup_probe(&probes, key, Option::is_some) {
            return device;
        }
    }
    if FFMPEG_MISSING.load(Ordering::Acquire) {
        return None;
    }
    let _probe_guard = PROBE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    {
        let probes = VAAPI_PROBES
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(device) = lookup_probe(&probes, key, Option::is_some) {
            return device;
        }
    }
    let mut nodes = fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("renderD"))
        })
        .collect::<Vec<_>>();
    nodes.sort();
    let device = nodes.into_iter().find(|node| {
        encodes_test_clip(
            &vaapi_env(),
            &vaapi_device_args(node),
            &vaapi_encoder_args(1_000_000, frame_rate, true),
            key,
        )
    });
    let mut probes = VAAPI_PROBES
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !probes.iter().any(|(probed, _)| *probed == key) {
        if probes.len() >= MAX_PROBE_CACHE {
            probes.remove(0);
        }
        probes.push((key, device.clone()));
    }
    device
}

/// Whether the system FFmpeg encodes three frames of this size and rate with
/// these arguments, within `PROBE_TIMEOUT`.
fn encodes_test_clip(
    env: &[(&str, &str)],
    device_args: &[String],
    encoder_args: &[String],
    (width, height, frame_rate): (u32, u32, u16),
) -> bool {
    if FFMPEG_MISSING.load(Ordering::Acquire) {
        return false;
    }
    let mut child = match Command::new("ffmpeg")
        .envs(env.iter().copied())
        .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
        .args(device_args)
        .args(["-f", "lavfi", "-i"])
        .arg(format!("color=c=black:s={width}x{height}:r={frame_rate}"))
        .args(["-frames:v", "3"])
        .args(encoder_args)
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            if error.kind() == std::io::ErrorKind::NotFound {
                FFMPEG_MISSING.store(true, Ordering::Release);
            }
            return false;
        }
    };
    let started = Instant::now();
    let mut poll = Duration::from_millis(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if started.elapsed() < PROBE_TIMEOUT => {
                thread::sleep(poll);
                poll = (poll * 2).min(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::FfmpegH264Writer;

    fn ffprobe(path: &std::path::Path, entries: &str) -> String {
        let output = Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0", "-count_frames"])
            .args(["-show_entries", entries, "-of", "default=nw=1:nk=1"])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    /// The child-process pipeline, with libx264 standing in for VA-API so it
    /// runs without a GPU. Requires an FFmpeg with libx264 on PATH.
    #[test]
    #[ignore = "requires ffmpeg and ffprobe with libx264 on PATH"]
    fn late_frames_fill_the_grid_and_finish_holds_the_last_frame() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("out.mp4");
        let encoder = ["-c:v", "libx264", "-preset", "ultrafast", "-bf", "0"].map(String::from);
        let mut writer = FfmpegH264Writer::create(
            std::path::Path::new("ffmpeg"),
            &[],
            &[],
            &encoder,
            super::InputPixelFormat::I420,
            &path,
            64,
            48,
            10,
        )
        .unwrap();
        let red = [255_u8, 0, 0].repeat(64 * 48);
        let blue = [0_u8, 0, 255].repeat(64 * 48);
        // Slots 0, then 5 (late: fills 1..=5), a repeat of slot 5, then the
        // end at 1.24 s (slot 12) holds blue through slot 11.
        assert!(writer.encode_rgb(&red, 0).unwrap());
        assert!(writer.encode_rgb(&blue, 520).unwrap());
        assert!(!writer.encode_rgb(&red, 540).unwrap());
        let info = writer.finish(1_240).unwrap();
        assert_eq!(info.encoded_frames, 12);
        assert_eq!(info.duration_ms, 1_240);
        assert_eq!(ffprobe(&path, "stream=nb_read_frames").trim(), "12");
        assert_eq!(ffprobe(&path, "stream=color_range").trim(), "tv");

        // Frame 1 holds the previous red frame across missed slots 1..=4, and
        // frame 5 transitions to the late blue frame at its timestamp.
        let sample_pixel = |frame_index: usize| {
            let pixel = Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&path)
                .args([
                    "-vf",
                    &format!("select=eq(n\\,{frame_index})"),
                    "-frames:v",
                    "1",
                ])
                .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .output()
                .unwrap()
                .stdout;
            let center = (24 * 64 + 32) * 3;
            [pixel[center], pixel[center + 1], pixel[center + 2]]
        };
        let [r1, _, b1] = sample_pixel(1);
        assert!(r1 > 200 && b1 < 50, "frame 1 did not hold red: {r1} {b1}");
        let [r5, _, b5] = sample_pixel(5);
        assert!(b5 > 200 && r5 < 50, "frame 5 was not blue: {r5} {b5}");
    }

    #[test]
    fn plan_frame_writes_holds_previous_frame_across_missed_slots() {
        // First frame at slot 0 writes once with no prior repeat.
        assert_eq!(super::plan_frame_writes(0, 0), Some((0, 1)));
        // Late first frame at slot 3 fills 0..=3 with itself.
        assert_eq!(super::plan_frame_writes(0, 3), Some((0, 4)));
        // Contiguous next frame writes once with no extra repeat.
        assert_eq!(super::plan_frame_writes(1, 1), Some((0, 1)));
        // Late frame at slot 5 after 1 emitted frame holds previous for 1..=4, writes new at 5.
        assert_eq!(super::plan_frame_writes(1, 5), Some((4, 1)));
        // Duplicate/older slot is skipped.
        assert_eq!(super::plan_frame_writes(6, 5), None);
    }

    #[test]
    fn probe_cache_reuses_compatible_sizes_and_failures() {
        let probes = vec![((1920, 1080, 60), true), ((3840, 2160, 60), false)];
        // Smaller region at equal/lower FPS reuses passing display probe.
        assert_eq!(
            super::lookup_probe(&probes, (1280, 720, 30), |ok| *ok),
            Some(true)
        );
        // Tiny region below minimum subsumption threshold must probe explicitly.
        assert_eq!(super::lookup_probe(&probes, (128, 128, 30), |ok| *ok), None);
        // Equal or more demanding size/rate reuses failing probe.
        assert_eq!(
            super::lookup_probe(&probes, (3840, 2160, 120), |ok| *ok),
            Some(false)
        );
        // Intermediate size not covered by either must probe explicitly.
        assert_eq!(
            super::lookup_probe(&probes, (2560, 1440, 60), |ok| *ok),
            None
        );
    }
}
