#![forbid(unsafe_code)]

use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use mp4::{
    AvcConfig, FourCC, MediaConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig, TrackType,
};
use openh264::{
    Timestamp,
    encoder::{
        BitRate, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod,
        Profile, QpRange, RateControlMode, UsageType, VuiConfig,
    },
    formats::YUVSlices,
};
use thiserror::Error;

#[cfg(target_os = "linux")]
mod vaapi;
#[cfg(target_os = "linux")]
pub use vaapi::FfmpegH264Writer;

const MP4_TIMESCALE: u32 = 90_000;
/// Cap the retained NAL sample buffer so an unusually large IDR keyframe
/// doesn't pin tens of megabytes for the rest of a recording.
const MAX_RETAINED_SAMPLE_BUF: usize = 4 * 1024 * 1024;
/// The fastest video either writer accepts: a 240 Hz display's refresh rate.
pub const MAX_FRAME_RATE: u16 = 240;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct H264Mp4Info {
    pub duration_ms: u64,
    pub encoded_frames: u64,
    pub skipped_frames: u64,
}

#[derive(Debug, Error)]
pub enum H264Mp4Error {
    #[error("video dimensions must be non-zero, even, and no larger than 3840 by 2160")]
    InvalidDimensions,
    #[error("video frame rate must be between 1 and 240 FPS")]
    InvalidFrameRate,
    #[error("an RGB frame did not match the configured video dimensions")]
    InvalidFrame,
    #[error("the H.264 encoder did not emit its required SPS and PPS headers")]
    MissingParameterSets,
    #[error("the H.264 encoder produced a malformed NAL unit")]
    MalformedNalUnit,
    #[error("the recording did not contain a complete video frame")]
    EmptyRecording,
    #[error("H.264 encoding failed: {0}")]
    Encoder(String),
    #[error("MP4 writing failed: {0}")]
    Mp4(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

struct PendingSample {
    start_ticks: u64,
    is_sync: bool,
    bytes: mp4::Bytes,
}

pub struct H264Mp4Writer {
    output_path: PathBuf,
    width: u32,
    height: u32,
    frame_rate: u16,
    encoder: Encoder,
    /// I420 planes, lazily allocated and reused when encoding RGB frames.
    yuv: Option<[Vec<u8>; 3]>,
    /// Recording-scoped Rayon pool for YUV conversion; initialized lazily when
    /// encoding RGB/RGBA/BGRA frames (skipped for `encode_i420`) and dropped on stop.
    pool: Option<rayon::ThreadPool>,
    pool_initialized: bool,
    /// Reusable NAL assembly buffer reclaimed from `PendingSample` after each
    /// `write_sample` call so steady-state encoding does zero NAL allocations.
    sample_buf: Vec<u8>,
    /// Buffered: at stop, mp4 writes the sample tables one integer at a
    /// time, about three syscalls per frame on an unbuffered file.
    writer: Option<Mp4Writer<BufWriter<File>>>,
    pending: Option<PendingSample>,
    encoded_frames: u64,
    skipped_frames: u64,
}

impl H264Mp4Writer {
    pub fn create(
        output_path: &Path,
        width: u32,
        height: u32,
        frame_rate: u16,
        bitrate_bps: u32,
    ) -> Result<Self, H264Mp4Error> {
        if width == 0
            || height == 0
            || !width.is_multiple_of(2)
            || !height.is_multiple_of(2)
            || !((width <= 3_840 && height <= 2_160) || (width <= 2_160 && height <= 3_840))
        {
            return Err(H264Mp4Error::InvalidDimensions);
        }
        if !(1..=MAX_FRAME_RATE).contains(&frame_rate) {
            return Err(H264Mp4Error::InvalidFrameRate);
        }
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)?;
        }
        match fs::remove_file(output_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }

        // Screen-content mode spent 35-85 ms per 1440p-4K frame, so 60 FPS
        // recordings encoded only every third to fifth frame. Camera mode with
        // sliced, threaded encoding is 2-3x faster at the same PSNR on UI.
        let threads = worker_threads();
        let config = EncoderConfig::new()
            .usage_type(UsageType::CameraVideoRealTime)
            .num_threads(u16::try_from(threads).unwrap_or(1))
            .max_slice_len(16_000)
            .max_frame_rate(FrameRate::from_hz(f32::from(frame_rate)))
            .bitrate(BitRate::from_bps(bitrate_bps.max(250_000)))
            .rate_control_mode(RateControlMode::Bitrate)
            .skip_frames(true)
            .complexity(Complexity::Low)
            .profile(Profile::Main)
            .qp(QpRange::new(10, 42))
            .adaptive_quantization(false)
            .background_detection(false)
            .intra_frame_period(IntraFramePeriod::from_num_frames(u32::from(frame_rate) * 2))
            // read_rgb8 produces BT.601 limited-range YUV. Label that actual
            // buffer, otherwise players lift black and decode the wrong chroma.
            .vui(VuiConfig::bt601());
        let encoder = Encoder::with_api_config(openh264::OpenH264API::from_source(), config)
            .map_err(|error| H264Mp4Error::Encoder(error.to_string()))?;

        Ok(Self {
            output_path: output_path.to_path_buf(),
            width,
            height,
            frame_rate,
            encoder,
            yuv: None,
            pool: None,
            pool_initialized: false,
            sample_buf: Vec::new(),
            writer: None,
            pending: None,
            encoded_frames: 0,
            skipped_frames: 0,
        })
    }

    fn ensure_pool(&mut self) {
        if !self.pool_initialized {
            self.pool_initialized = true;
            self.pool = build_i420_pool();
        }
    }

    pub fn encode_rgb(&mut self, rgb: &[u8], timestamp_ms: u64) -> Result<bool, H264Mp4Error> {
        let expected = usize::try_from(self.width)
            .ok()
            .and_then(|width| {
                usize::try_from(self.height)
                    .ok()
                    .and_then(|height| width.checked_mul(height))
            })
            .and_then(|pixels| pixels.checked_mul(3))
            .ok_or(H264Mp4Error::InvalidFrame)?;
        if rgb.len() != expected {
            return Err(H264Mp4Error::InvalidFrame);
        }

        self.ensure_pool();
        let (width, height) = (self.width as usize, self.height as usize);
        let pixels = width * height;
        let pool = self.pool.as_ref();
        let [y, u, v] = self
            .yuv
            .get_or_insert_with(|| [vec![0; pixels], vec![0; pixels / 4], vec![0; pixels / 4]]);
        rgb_to_i420(rgb, width, y, u, v, pool);
        let yuv = YUVSlices::new((y, u, v), (width, height), (width, width / 2, width / 2));
        let bitstream = self
            .encoder
            .encode_at(&yuv, Timestamp::from_millis(timestamp_ms))
            .map_err(|error| H264Mp4Error::Encoder(error.to_string()))?;
        let frame_type = bitstream.frame_type();
        let buf = std::mem::take(&mut self.sample_buf);
        let encoded = collect_sample_bytes(&bitstream, self.writer.is_none(), buf)?;
        self.record_encoded_frame(frame_type, encoded, timestamp_ms)
    }

    /// Encode a strided RGBA frame directly into BT.601 limited-range I420,
    /// skipping the intermediate RGBA-to-RGB24 copy and keeping 4-byte pixel
    /// alignment for faster color conversion.
    pub fn encode_rgba_strided(
        &mut self,
        rgba: &[u8],
        stride: usize,
        timestamp_ms: u64,
    ) -> Result<bool, H264Mp4Error> {
        self.encode_rgba_or_bgra_strided::<0, 1, 2>(rgba, stride, timestamp_ms)
    }

    /// Encode a strided BGRA/BGRx frame directly into BT.601 limited-range
    /// I420, skipping both RGBA swizzling and intermediate RGB24 packing.
    pub fn encode_bgra_strided(
        &mut self,
        bgra: &[u8],
        stride: usize,
        timestamp_ms: u64,
    ) -> Result<bool, H264Mp4Error> {
        self.encode_rgba_or_bgra_strided::<2, 1, 0>(bgra, stride, timestamp_ms)
    }

    fn encode_rgba_or_bgra_strided<const R: usize, const G: usize, const B: usize>(
        &mut self,
        pixels_buf: &[u8],
        stride: usize,
        timestamp_ms: u64,
    ) -> Result<bool, H264Mp4Error> {
        let (width, height) = (self.width as usize, self.height as usize);
        let row_bytes = width.checked_mul(4).ok_or(H264Mp4Error::InvalidFrame)?;
        let required = height
            .checked_sub(1)
            .and_then(|rows| rows.checked_mul(stride))
            .and_then(|offset| offset.checked_add(row_bytes))
            .ok_or(H264Mp4Error::InvalidFrame)?;
        if stride < row_bytes || pixels_buf.len() < required {
            return Err(H264Mp4Error::InvalidFrame);
        }

        self.ensure_pool();
        let pixels = width * height;
        let pool = self.pool.as_ref();
        let [y, u, v] = self
            .yuv
            .get_or_insert_with(|| [vec![0; pixels], vec![0; pixels / 4], vec![0; pixels / 4]]);
        rgba_or_bgra_to_i420_strided::<R, G, B>(pixels_buf, width, height, stride, y, u, v, pool);
        let yuv = YUVSlices::new((y, u, v), (width, height), (width, width / 2, width / 2));
        let bitstream = self
            .encoder
            .encode_at(&yuv, Timestamp::from_millis(timestamp_ms))
            .map_err(|error| H264Mp4Error::Encoder(error.to_string()))?;
        let frame_type = bitstream.frame_type();
        let buf = std::mem::take(&mut self.sample_buf);
        let encoded = collect_sample_bytes(&bitstream, self.writer.is_none(), buf)?;
        self.record_encoded_frame(frame_type, encoded, timestamp_ms)
    }

    /// Re-encode the most recently converted I420 frame without repeating
    /// `rgb_to_i420` when neither the captured image nor pointer overlay changed.
    pub fn encode_last_yuv(&mut self, timestamp_ms: u64) -> Result<bool, H264Mp4Error> {
        let Some([y, u, v]) = &self.yuv else {
            return Err(H264Mp4Error::InvalidFrame);
        };
        let (width, height) = (self.width as usize, self.height as usize);
        let yuv = YUVSlices::new((y, u, v), (width, height), (width, width / 2, width / 2));
        let bitstream = self
            .encoder
            .encode_at(&yuv, Timestamp::from_millis(timestamp_ms))
            .map_err(|error| H264Mp4Error::Encoder(error.to_string()))?;
        let frame_type = bitstream.frame_type();
        let buf = std::mem::take(&mut self.sample_buf);
        let encoded = collect_sample_bytes(&bitstream, self.writer.is_none(), buf)?;
        self.record_encoded_frame(frame_type, encoded, timestamp_ms)
    }

    /// Encode a BT.601 limited-range planar `yuv420p` (`I420`) frame directly,
    /// avoiding a round-trip through packed RGB when the caller already has YUV.
    pub fn encode_i420(&mut self, i420: &[u8], timestamp_ms: u64) -> Result<bool, H264Mp4Error> {
        let (width, height) = (self.width as usize, self.height as usize);
        let y_len = width
            .checked_mul(height)
            .ok_or(H264Mp4Error::InvalidFrame)?;
        let chroma_len = (width / 2)
            .checked_mul(height / 2)
            .ok_or(H264Mp4Error::InvalidFrame)?;
        let expected = y_len
            .checked_add(chroma_len)
            .and_then(|size| size.checked_add(chroma_len))
            .ok_or(H264Mp4Error::InvalidFrame)?;
        if i420.len() != expected {
            return Err(H264Mp4Error::InvalidFrame);
        }
        let (y, uv) = i420.split_at(y_len);
        let (u, v) = uv.split_at(chroma_len);
        let yuv = YUVSlices::new((y, u, v), (width, height), (width, width / 2, width / 2));
        let bitstream = self
            .encoder
            .encode_at(&yuv, Timestamp::from_millis(timestamp_ms))
            .map_err(|error| H264Mp4Error::Encoder(error.to_string()))?;
        let frame_type = bitstream.frame_type();
        let buf = std::mem::take(&mut self.sample_buf);
        let encoded = collect_sample_bytes(&bitstream, self.writer.is_none(), buf)?;
        self.record_encoded_frame(frame_type, encoded, timestamp_ms)
    }

    fn record_encoded_frame(
        &mut self,
        frame_type: FrameType,
        encoded: EncodedNals,
        timestamp_ms: u64,
    ) -> Result<bool, H264Mp4Error> {
        if matches!(frame_type, FrameType::Skip | FrameType::Invalid)
            || encoded.sample_bytes.is_empty()
        {
            self.reclaim_sample_buf(encoded.sample_bytes);
            self.skipped_frames = self.skipped_frames.saturating_add(1);
            return Ok(false);
        }
        let EncodedNals {
            sequence_parameter_set,
            picture_parameter_set,
            sample_bytes,
        } = encoded;

        if self.writer.is_none() {
            let sequence_parameter_set =
                sequence_parameter_set.ok_or(H264Mp4Error::MissingParameterSets)?;
            let picture_parameter_set =
                picture_parameter_set.ok_or(H264Mp4Error::MissingParameterSets)?;
            self.writer = Some(create_mp4_writer(
                &self.output_path,
                self.width,
                self.height,
                sequence_parameter_set,
                picture_parameter_set,
            )?);
        }

        let start_ticks = milliseconds_to_ticks(timestamp_ms);
        if let Some(pending) = self.pending.take() {
            let duration = sample_duration(pending.start_ticks, start_ticks, 1);
            self.write_pending(pending, duration)?;
        }
        self.pending = Some(PendingSample {
            start_ticks,
            is_sync: matches!(frame_type, FrameType::IDR | FrameType::I),
            bytes: sample_bytes.into(),
        });
        self.encoded_frames = self.encoded_frames.saturating_add(1);
        Ok(true)
    }

    pub fn finish(mut self, end_timestamp_ms: u64) -> Result<H264Mp4Info, H264Mp4Error> {
        let Some(pending) = self.pending.take() else {
            let _ = fs::remove_file(&self.output_path);
            return Err(H264Mp4Error::EmptyRecording);
        };
        let end_ticks = milliseconds_to_ticks(end_timestamp_ms);
        let duration = sample_duration(
            pending.start_ticks,
            end_ticks,
            u64::from(MP4_TIMESCALE) / u64::from(self.frame_rate),
        );
        self.write_pending(pending, duration)?;
        let mut writer = self.writer.take().ok_or(H264Mp4Error::EmptyRecording)?;
        writer
            .write_end()
            .map_err(|error| H264Mp4Error::Mp4(error.to_string()))?;
        writer.into_writer().flush()?;
        Ok(H264Mp4Info {
            duration_ms: end_timestamp_ms.max(1),
            encoded_frames: self.encoded_frames,
            skipped_frames: self.skipped_frames,
        })
    }

    fn write_pending(&mut self, pending: PendingSample, duration: u32) -> Result<(), H264Mp4Error> {
        let sample = Mp4Sample {
            start_time: pending.start_ticks,
            duration,
            rendering_offset: 0,
            is_sync: pending.is_sync,
            bytes: pending.bytes,
        };
        self.writer
            .as_mut()
            .ok_or(H264Mp4Error::EmptyRecording)?
            .write_sample(1, &sample)
            .map_err(|error| H264Mp4Error::Mp4(error.to_string()))?;
        // `Mp4Writer::write_sample` only borrows `&Mp4Sample`, so `sample.bytes`
        // remains uniquely owned and converts back into `Vec<u8>` with zero copy.
        self.reclaim_sample_buf(sample.bytes.into());
        Ok(())
    }

    fn reclaim_sample_buf(&mut self, mut buf: Vec<u8>) {
        buf.clear();
        if buf.capacity() > MAX_RETAINED_SAMPLE_BUF {
            buf.shrink_to(MAX_RETAINED_SAMPLE_BUF);
        }
        if buf.capacity() > self.sample_buf.capacity() {
            self.sample_buf = buf;
        }
    }
}

struct EncodedNals {
    sequence_parameter_set: Option<Vec<u8>>,
    picture_parameter_set: Option<Vec<u8>>,
    sample_bytes: Vec<u8>,
}

fn collect_sample_bytes(
    bitstream: &openh264::encoder::EncodedBitStream<'_>,
    capture_parameter_sets: bool,
    mut sample_bytes: Vec<u8>,
) -> Result<EncodedNals, H264Mp4Error> {
    sample_bytes.clear();
    if matches!(bitstream.frame_type(), FrameType::Skip | FrameType::Invalid) {
        return Ok(EncodedNals {
            sequence_parameter_set: None,
            picture_parameter_set: None,
            sample_bytes,
        });
    }
    let mut sample_capacity = 0_usize;
    for layer_index in 0..bitstream.num_layers() {
        let Some(layer) = bitstream.layer(layer_index) else {
            continue;
        };
        for nal_index in 0..layer.nal_count() {
            if let Some(nal) = layer.nal_unit(nal_index) {
                sample_capacity = sample_capacity.saturating_add(nal.len()).saturating_add(4);
            }
        }
    }
    if sample_bytes.capacity() < sample_capacity {
        sample_bytes.reserve(sample_capacity - sample_bytes.len());
    }
    let mut sequence_parameter_set = None;
    let mut picture_parameter_set = None;
    for layer_index in 0..bitstream.num_layers() {
        let Some(layer) = bitstream.layer(layer_index) else {
            continue;
        };
        for nal_index in 0..layer.nal_count() {
            let nal = layer
                .nal_unit(nal_index)
                .ok_or(H264Mp4Error::MalformedNalUnit)?;
            let payload = strip_annex_b_start_code(nal)?;
            match payload[0] & 0x1f {
                7 => {
                    if capture_parameter_sets {
                        sequence_parameter_set = Some(payload.to_vec());
                    }
                }
                8 => {
                    if capture_parameter_sets {
                        picture_parameter_set = Some(payload.to_vec());
                    }
                }
                _ => {
                    let length =
                        u32::try_from(payload.len()).map_err(|_| H264Mp4Error::MalformedNalUnit)?;
                    sample_bytes.extend_from_slice(&length.to_be_bytes());
                    sample_bytes.extend_from_slice(payload);
                }
            }
        }
    }
    Ok(EncodedNals {
        sequence_parameter_set,
        picture_parameter_set,
        sample_bytes,
    })
}

fn create_mp4_writer(
    output_path: &Path,
    width: u32,
    height: u32,
    sequence_parameter_set: Vec<u8>,
    picture_parameter_set: Vec<u8>,
) -> Result<Mp4Writer<BufWriter<File>>, H264Mp4Error> {
    let file = BufWriter::with_capacity(64 * 1024, File::create(output_path)?);
    let config = Mp4Config {
        major_brand: FourCC::from(*b"isom"),
        minor_version: 512,
        compatible_brands: vec![
            FourCC::from(*b"isom"),
            FourCC::from(*b"iso2"),
            FourCC::from(*b"avc1"),
            FourCC::from(*b"mp41"),
        ],
        timescale: MP4_TIMESCALE,
    };
    let mut writer = Mp4Writer::write_start(file, &config)
        .map_err(|error| H264Mp4Error::Mp4(error.to_string()))?;
    writer
        .add_track(&TrackConfig {
            track_type: TrackType::Video,
            timescale: MP4_TIMESCALE,
            language: "und".to_owned(),
            media_conf: MediaConfig::AvcConfig(AvcConfig {
                width: u16::try_from(width).map_err(|_| H264Mp4Error::InvalidDimensions)?,
                height: u16::try_from(height).map_err(|_| H264Mp4Error::InvalidDimensions)?,
                seq_param_set: sequence_parameter_set,
                pic_param_set: picture_parameter_set,
            }),
        })
        .map_err(|error| H264Mp4Error::Mp4(error.to_string()))?;
    Ok(writer)
}

/// BT.601 limited-range I420 from packed RGB with even dimensions,
/// byte-identical to openh264 0.9.7's `YUVBuffer::read_rgb8` (its scalar
/// `write_yuv_scalar`), in row-pair bands across up to four threads. That
/// conversion took about 17 ms per 4K frame, more than half the encode.
fn rgb_to_i420(
    rgb: &[u8],
    width: usize,
    y: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    let pairs = y.len() / width.max(1) / 2;
    i420_bands(
        rgb,
        width,
        worker_threads().min(pairs / 32).max(1),
        y,
        u,
        v,
        pool,
    );
}

/// Up to four, read once: on Linux each `available_parallelism` call reads
/// cgroup files, and `rgb_to_i420` runs for every frame.
fn worker_threads() -> usize {
    static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *THREADS.get_or_init(|| {
        std::thread::available_parallelism().map_or(1, |threads| threads.get().min(4))
    })
}

pub(crate) fn build_i420_pool() -> Option<rayon::ThreadPool> {
    let threads = worker_threads();
    (threads > 1)
        .then(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .thread_name(|index| format!("captures-i420-{index}"))
                .build()
                .ok()
        })
        .flatten()
}

fn i420_bands(
    rgb: &[u8],
    width: usize,
    bands: usize,
    y: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    use rayon::prelude::*;

    if bands <= 1 {
        i420_rows(rgb, width, y, u, v);
        return;
    }
    let pairs = y.len() / width.max(1) / 2;
    let per_band = pairs.div_ceil(bands).max(1);
    let half = width / 2;
    if bands > 1
        && let Some(pool) = pool
    {
        pool.install(|| {
            rgb.par_chunks(per_band * width * 6)
                .zip(y.par_chunks_mut(per_band * width * 2))
                .zip(u.par_chunks_mut(per_band * half))
                .zip(v.par_chunks_mut(per_band * half))
                .for_each(|(((rgb, y), u), v)| i420_rows(rgb, width, y, u, v));
        });
    } else {
        i420_rows(rgb, width, y, u, v);
    }
}

/// Fused 16-pixel (8-chroma-block) single-pass BT.601 luma + chroma kernel for
/// packed RGB24 rows, matching [`rgba_block16_to_yuv`].
#[inline(always)]
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
fn rgb_block16_to_yuv(
    top: &[u8; 48],
    bottom: &[u8; 48],
    y_top: &mut [u8; 16],
    y_bottom: &mut [u8; 16],
) -> ([u8; 8], [u8; 8]) {
    let mut r = [0_u16; 16];
    let mut g = [0_u16; 16];
    let mut b = [0_u16; 16];
    for i in 0..16 {
        let o = i * 3;
        r[i] = u16::from(top[o]);
        g[i] = u16::from(top[o + 1]);
        b[i] = u16::from(top[o + 2]);
    }
    for i in 0..16 {
        y_top[i] = (((66 * r[i] + 129 * g[i] + 25 * b[i]) >> 8) + 16) as u8;
    }
    let mut cr = [0_u16; 8];
    let mut cg = [0_u16; 8];
    let mut cb = [0_u16; 8];
    for k in 0..8 {
        let i = k * 2;
        cr[k] = r[i] + r[i + 1];
        cg[k] = g[i] + g[i + 1];
        cb[k] = b[i] + b[i + 1];
    }

    for i in 0..16 {
        let o = i * 3;
        r[i] = u16::from(bottom[o]);
        g[i] = u16::from(bottom[o + 1]);
        b[i] = u16::from(bottom[o + 2]);
    }
    for i in 0..16 {
        y_bottom[i] = (((66 * r[i] + 129 * g[i] + 25 * b[i]) >> 8) + 16) as u8;
    }
    let mut ar = [0_i16; 8];
    let mut ag = [0_i16; 8];
    let mut ab = [0_i16; 8];
    for k in 0..8 {
        let i = k * 2;
        ar[k] = ((cr[k] + r[i] + r[i + 1] + 2) >> 2) as i16;
        ag[k] = ((cg[k] + g[i] + g[i + 1] + 2) >> 2) as i16;
        ab[k] = ((cb[k] + b[i] + b[i + 1] + 2) >> 2) as i16;
    }
    let mut u_out = [0_u8; 8];
    let mut v_out = [0_u8; 8];
    for k in 0..8 {
        u_out[k] = (((-38 * ar[k] + 112 * ab[k] - 74 * ag[k]) >> 8) + 128) as u8;
        v_out[k] = (((112 * ar[k] - 18 * ab[k] - 94 * ag[k]) >> 8) + 128) as u8;
    }
    (u_out, v_out)
}

/// Fused single-pass BT.601 limited-range I420 conversion for packed RGB24 rows.
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
fn i420_rows(rgb: &[u8], width: usize, y: &mut [u8], u: &mut [u8], v: &mut [u8]) {
    let half = width / 2;
    let row_bytes = width * 3;
    for (((pair, y_pair), u_row), v_row) in rgb
        .chunks_exact(row_bytes * 2)
        .zip(y.chunks_exact_mut(width * 2))
        .zip(u.chunks_exact_mut(half))
        .zip(v.chunks_exact_mut(half))
    {
        let (top, bottom) = pair.split_at(row_bytes);
        let (y_top, y_bottom) = y_pair.split_at_mut(width);
        let (top_blocks, top_tail) = top.as_chunks::<48>();
        let (bot_blocks, bot_tail) = bottom.as_chunks::<48>();
        let (yt_blocks, yt_tail) = y_top.as_chunks_mut::<16>();
        let (yb_blocks, yb_tail) = y_bottom.as_chunks_mut::<16>();
        let (u_blocks, u_tail) = u_row.as_chunks_mut::<8>();
        let (v_blocks, v_tail) = v_row.as_chunks_mut::<8>();
        for (((((tb, bb), ytb), ybb), ub), vb) in top_blocks
            .iter()
            .zip(bot_blocks)
            .zip(yt_blocks.iter_mut())
            .zip(yb_blocks.iter_mut())
            .zip(u_blocks.iter_mut())
            .zip(v_blocks.iter_mut())
        {
            let (u8s, v8s) = rgb_block16_to_yuv(tb, bb, ytb, ybb);
            *ub = u8s;
            *vb = v8s;
        }
        if !u_tail.is_empty() {
            i420_luma(top_tail, yt_tail);
            i420_luma(bot_tail, yb_tail);
            let (top_pairs, _) = top_tail.as_chunks::<6>();
            let (bot_pairs, _) = bot_tail.as_chunks::<6>();
            for (((t, b), u), v) in top_pairs
                .iter()
                .zip(bot_pairs)
                .zip(u_tail.iter_mut())
                .zip(v_tail.iter_mut())
            {
                let average = |channel: usize| {
                    ((u16::from(t[channel])
                        + u16::from(t[channel + 3])
                        + u16::from(b[channel])
                        + u16::from(b[channel + 3])
                        + 2)
                        >> 2) as i16
                };
                let (r, g, b) = (average(0), average(1), average(2));
                *u = (((-38 * r + 112 * b - 74 * g) >> 8) + 128) as u8;
                *v = (((112 * r - 18 * b - 94 * g) >> 8) + 128) as u8;
            }
        }
    }
}

/// BT.601 limited-range NV12 from packed RGB with even dimensions, producing
/// the exact same luma and chroma bytes as [`rgb_to_i420`] with interleaved UV
/// chroma so VA-API FFmpeg can `hwupload` directly without a CPU `format=nv12`
/// pass.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn rgb_to_nv12(
    rgb: &[u8],
    width: usize,
    y: &mut [u8],
    uv: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    let pairs = y.len() / width.max(1) / 2;
    nv12_bands(
        rgb,
        width,
        worker_threads().min(pairs / 32).max(1),
        y,
        uv,
        pool,
    );
}

#[cfg(any(target_os = "linux", test))]
fn nv12_bands(
    rgb: &[u8],
    width: usize,
    bands: usize,
    y: &mut [u8],
    uv: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    use rayon::prelude::*;

    if bands <= 1 {
        nv12_rows(rgb, width, y, uv);
        return;
    }
    let pairs = y.len() / width.max(1) / 2;
    let per_band = pairs.div_ceil(bands).max(1);
    if bands > 1
        && let Some(pool) = pool
    {
        pool.install(|| {
            rgb.par_chunks(per_band * width * 6)
                .zip(y.par_chunks_mut(per_band * width * 2))
                .zip(uv.par_chunks_mut(per_band * width))
                .for_each(|((rgb, y), uv)| nv12_rows(rgb, width, y, uv));
        });
    } else {
        nv12_rows(rgb, width, y, uv);
    }
}

#[cfg(any(target_os = "linux", test))]
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
fn nv12_rows(rgb: &[u8], width: usize, y: &mut [u8], uv: &mut [u8]) {
    let row_bytes = width * 3;
    for ((pair, y_pair), uv_row) in rgb
        .chunks_exact(row_bytes * 2)
        .zip(y.chunks_exact_mut(width * 2))
        .zip(uv.chunks_exact_mut(width))
    {
        let (top, bottom) = pair.split_at(row_bytes);
        let (y_top, y_bottom) = y_pair.split_at_mut(width);
        let (top_blocks, top_tail) = top.as_chunks::<48>();
        let (bot_blocks, bot_tail) = bottom.as_chunks::<48>();
        let (yt_blocks, yt_tail) = y_top.as_chunks_mut::<16>();
        let (yb_blocks, yb_tail) = y_bottom.as_chunks_mut::<16>();
        let (uv_blocks, uv_tail) = uv_row.as_chunks_mut::<16>();
        for ((((tb, bb), ytb), ybb), uvb) in top_blocks
            .iter()
            .zip(bot_blocks)
            .zip(yt_blocks.iter_mut())
            .zip(yb_blocks.iter_mut())
            .zip(uv_blocks.iter_mut())
        {
            let (u8s, v8s) = rgb_block16_to_yuv(tb, bb, ytb, ybb);
            for k in 0..8 {
                uvb[k * 2] = u8s[k];
                uvb[k * 2 + 1] = v8s[k];
            }
        }
        if !uv_tail.is_empty() {
            i420_luma(top_tail, yt_tail);
            i420_luma(bot_tail, yb_tail);
            let (top_pairs, _) = top_tail.as_chunks::<6>();
            let (bot_pairs, _) = bot_tail.as_chunks::<6>();
            let (uv_pairs, _) = uv_tail.as_chunks_mut::<2>();
            for ((t, b), uv_pair) in top_pairs.iter().zip(bot_pairs).zip(uv_pairs.iter_mut()) {
                let average = |channel: usize| {
                    ((u16::from(t[channel])
                        + u16::from(t[channel + 3])
                        + u16::from(b[channel])
                        + u16::from(b[channel + 3])
                        + 2)
                        >> 2) as i16
                };
                let (r, g, b) = (average(0), average(1), average(2));
                uv_pair[0] = (((-38 * r + 112 * b - 74 * g) >> 8) + 128) as u8;
                uv_pair[1] = (((112 * r - 18 * b - 94 * g) >> 8) + 128) as u8;
            }
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn i420_luma(row: &[u8], y: &mut [u8]) {
    let (pixels, _) = row.as_chunks::<3>();
    for (pixel, y) in pixels.iter().zip(y.iter_mut()) {
        let sum = 66 * u16::from(pixel[0]) + 129 * u16::from(pixel[1]) + 25 * u16::from(pixel[2]);
        *y = ((sum >> 8) + 16) as u8;
    }
}

/// BT.601 limited-range I420 directly from strided RGBA with even dimensions,
/// byte-identical to [`rgb_to_i420`] while keeping 4-byte pixel alignment and
/// skipping any intermediate RGBA-to-RGB24 packing pass.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn rgba_to_i420_strided(
    rgba: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    y: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    rgba_or_bgra_to_i420_strided::<0, 1, 2>(rgba, width, height, stride, y, u, v, pool);
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn bgra_to_i420_strided(
    bgra: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    y: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    rgba_or_bgra_to_i420_strided::<2, 1, 0>(bgra, width, height, stride, y, u, v, pool);
}

#[allow(clippy::too_many_arguments)]
fn rgba_or_bgra_to_i420_strided<const R: usize, const G: usize, const B: usize>(
    rgba: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    y: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    let pairs = height / 2;
    rgba_i420_bands::<R, G, B>(
        rgba,
        width,
        stride,
        worker_threads().min(pairs / 32).max(1),
        y,
        u,
        v,
        pool,
    );
}

#[allow(clippy::too_many_arguments)]
fn rgba_i420_bands<const R: usize, const G: usize, const B: usize>(
    rgba: &[u8],
    width: usize,
    stride: usize,
    bands: usize,
    y: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    use rayon::prelude::*;

    if bands <= 1 {
        rgba_i420_rows::<R, G, B>(rgba, width, stride, 0, y, u, v);
        return;
    }
    let pairs = y.len() / width.max(1) / 2;
    let per_band = pairs.div_ceil(bands).max(1);
    let half = width / 2;
    if let Some(pool) = pool {
        pool.install(|| {
            y.par_chunks_mut(per_band * width * 2)
                .zip(u.par_chunks_mut(per_band * half))
                .zip(v.par_chunks_mut(per_band * half))
                .enumerate()
                .for_each(|(band, ((y, u), v))| {
                    rgba_i420_rows::<R, G, B>(rgba, width, stride, band * per_band, y, u, v);
                });
        });
    } else {
        rgba_i420_rows::<R, G, B>(rgba, width, stride, 0, y, u, v);
    }
}

/// Fused 16-pixel (8-chroma-block) single-pass BT.601 luma + chroma kernel.
/// Uses portable safe SIMD (`wide`, compiling to SSE2/AVX2 `pmaddwd`/`packuswb`
/// and aarch64 NEON) on little-endian targets, staying bit-exact with
/// `openh264::YUVBuffer::read_rgb8` under `#![forbid(unsafe_code)]`.
#[cfg(target_endian = "little")]
#[inline(always)]
fn rgba_block16_to_uv_i16<const R: usize>(
    top: &[u8; 64],
    bottom: &[u8; 64],
    y_top: &mut [u8; 16],
    y_bottom: &mut [u8; 16],
) -> (wide::i16x8, wide::i16x8) {
    use wide::{bytemuck::cast, i16x8, i32x4, i32x8, u8x16, u16x8, u32x4, u64x2};

    let mask_lo = u16x8::splat(0x00FF);
    let y_c02 = if R == 0 {
        i16x8::new([66, 25, 66, 25, 66, 25, 66, 25])
    } else {
        i16x8::new([25, 66, 25, 66, 25, 66, 25, 66])
    };
    let y_ga = i16x8::new([129, 0, 129, 0, 129, 0, 129, 0]);
    let y_bias = i32x4::splat(16);
    let u_c02 = if R == 0 {
        i16x8::new([-38, 112, -38, 112, -38, 112, -38, 112])
    } else {
        i16x8::new([112, -38, 112, -38, 112, -38, 112, -38])
    };
    let u_ga = i16x8::new([-74, 0, -74, 0, -74, 0, -74, 0]);
    let v_c02 = if R == 0 {
        i16x8::new([112, -18, 112, -18, 112, -18, 112, -18])
    } else {
        i16x8::new([-18, 112, -18, 112, -18, 112, -18, 112])
    };
    let v_ga = i16x8::new([-94, 0, -94, 0, -94, 0, -94, 0]);
    let uv_bias = i32x4::splat(128);
    let two = u16x8::splat(2);

    let (top_chunks, _) = top.as_chunks::<16>();
    let (bot_chunks, _) = bottom.as_chunks::<16>();

    let process4 = |t: [u8; 16], b: [u8; 16]| -> (i32x4, i32x4, [u32; 4], [u32; 4]) {
        let tp: u16x8 = cast(t);
        let t_c02 = tp & mask_lo;
        let t_ga = tp >> 8;
        let yt = ((cast::<u16x8, i16x8>(t_c02).dot(y_c02) + cast::<u16x8, i16x8>(t_ga).dot(y_ga))
            >> 8)
            + y_bias;

        let bp: u16x8 = cast(b);
        let b_c02 = bp & mask_lo;
        let b_ga = bp >> 8;
        let yb = ((cast::<u16x8, i16x8>(b_c02).dot(y_c02) + cast::<u16x8, i16x8>(b_ga).dot(y_ga))
            >> 8)
            + y_bias;

        let sum_c02 = t_c02 + b_c02;
        let pair_c02 = sum_c02 + cast::<u64x2, u16x8>(cast::<u16x8, u64x2>(sum_c02) >> 32);
        let avg_c02: [u32; 4] = cast((pair_c02 + two) >> 2);

        let sum_ga = t_ga + b_ga;
        let pair_ga = sum_ga + cast::<u64x2, u16x8>(cast::<u16x8, u64x2>(sum_ga) >> 32);
        let avg_ga: [u32; 4] = cast((pair_ga + two) >> 2);

        (yt, yb, avg_c02, avg_ga)
    };

    let (yt0, yb0, ac0, ag0) = process4(top_chunks[0], bot_chunks[0]);
    let (yt1, yb1, ac1, ag1) = process4(top_chunks[1], bot_chunks[1]);
    let (yt2, yb2, ac2, ag2) = process4(top_chunks[2], bot_chunks[2]);
    let (yt3, yb3, ac3, ag3) = process4(top_chunks[3], bot_chunks[3]);

    let yt_lo = i16x8::from_i32x8_saturate(cast::<[i32x4; 2], i32x8>([yt0, yt1]));
    let yt_hi = i16x8::from_i32x8_saturate(cast::<[i32x4; 2], i32x8>([yt2, yt3]));
    *y_top = cast(u8x16::narrow_i16x8(yt_lo, yt_hi));

    let yb_lo = i16x8::from_i32x8_saturate(cast::<[i32x4; 2], i32x8>([yb0, yb1]));
    let yb_hi = i16x8::from_i32x8_saturate(cast::<[i32x4; 2], i32x8>([yb2, yb3]));
    *y_bottom = cast(u8x16::narrow_i16x8(yb_lo, yb_hi));

    let c02_lo: i16x8 = cast(u32x4::new([ac0[0], ac0[2], ac1[0], ac1[2]]));
    let ga_lo: i16x8 = cast(u32x4::new([ag0[0], ag0[2], ag1[0], ag1[2]]));
    let u0 = ((c02_lo.dot(u_c02) + ga_lo.dot(u_ga)) >> 8) + uv_bias;
    let v0 = ((c02_lo.dot(v_c02) + ga_lo.dot(v_ga)) >> 8) + uv_bias;

    let c02_hi: i16x8 = cast(u32x4::new([ac2[0], ac2[2], ac3[0], ac3[2]]));
    let ga_hi: i16x8 = cast(u32x4::new([ag2[0], ag2[2], ag3[0], ag3[2]]));
    let u1 = ((c02_hi.dot(u_c02) + ga_hi.dot(u_ga)) >> 8) + uv_bias;
    let v1 = ((c02_hi.dot(v_c02) + ga_hi.dot(v_ga)) >> 8) + uv_bias;

    let u_i16 = i16x8::from_i32x8_saturate(cast::<[i32x4; 2], i32x8>([u0, u1]));
    let v_i16 = i16x8::from_i32x8_saturate(cast::<[i32x4; 2], i32x8>([v0, v1]));
    (u_i16, v_i16)
}

#[cfg(target_endian = "little")]
#[inline(always)]
fn rgba_block16_to_yuv<const R: usize, const G: usize, const B: usize>(
    top: &[u8; 64],
    bottom: &[u8; 64],
    y_top: &mut [u8; 16],
    y_bottom: &mut [u8; 16],
) -> ([u8; 8], [u8; 8]) {
    let (u_i16, v_i16) = rgba_block16_to_uv_i16::<R>(top, bottom, y_top, y_bottom);
    let uv_halves: [[u8; 8]; 2] = wide::bytemuck::cast(wide::u8x16::narrow_i16x8(u_i16, v_i16));
    (uv_halves[0], uv_halves[1])
}

#[cfg(all(target_endian = "little", any(target_os = "linux", test)))]
#[inline(always)]
fn rgba_block16_to_nv12<const R: usize, const G: usize, const B: usize>(
    top: &[u8; 64],
    bottom: &[u8; 64],
    y_top: &mut [u8; 16],
    y_bottom: &mut [u8; 16],
    uv_out: &mut [u8; 16],
) {
    let (u_i16, v_i16) = rgba_block16_to_uv_i16::<R>(top, bottom, y_top, y_bottom);
    let u_u8 = wide::u8x16::narrow_i16x8(u_i16, u_i16);
    let v_u8 = wide::u8x16::narrow_i16x8(v_i16, v_i16);
    *uv_out = wide::bytemuck::cast(wide::u8x16::unpack_low(u_u8, v_u8));
}

#[cfg(all(not(target_endian = "little"), any(target_os = "linux", test)))]
#[inline(always)]
fn rgba_block16_to_nv12<const R: usize, const G: usize, const B: usize>(
    top: &[u8; 64],
    bottom: &[u8; 64],
    y_top: &mut [u8; 16],
    y_bottom: &mut [u8; 16],
    uv_out: &mut [u8; 16],
) {
    let (u_out, v_out) = rgba_block16_to_yuv::<R, G, B>(top, bottom, y_top, y_bottom);
    for k in 0..8 {
        uv_out[k * 2] = u_out[k];
        uv_out[k * 2 + 1] = v_out[k];
    }
}

#[cfg(not(target_endian = "little"))]
#[inline(always)]
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
fn rgba_block16_to_yuv<const R: usize, const G: usize, const B: usize>(
    top: &[u8; 64],
    bottom: &[u8; 64],
    y_top: &mut [u8; 16],
    y_bottom: &mut [u8; 16],
) -> ([u8; 8], [u8; 8]) {
    let mut r = [0_u16; 16];
    let mut g = [0_u16; 16];
    let mut b = [0_u16; 16];
    for i in 0..16 {
        let o = i * 4;
        r[i] = u16::from(top[o + R]);
        g[i] = u16::from(top[o + G]);
        b[i] = u16::from(top[o + B]);
    }
    for i in 0..16 {
        y_top[i] = (((66 * r[i] + 129 * g[i] + 25 * b[i]) >> 8) + 16) as u8;
    }
    let mut cr = [0_u16; 8];
    let mut cg = [0_u16; 8];
    let mut cb = [0_u16; 8];
    for k in 0..8 {
        let i = k * 2;
        cr[k] = r[i] + r[i + 1];
        cg[k] = g[i] + g[i + 1];
        cb[k] = b[i] + b[i + 1];
    }

    for i in 0..16 {
        let o = i * 4;
        r[i] = u16::from(bottom[o + R]);
        g[i] = u16::from(bottom[o + G]);
        b[i] = u16::from(bottom[o + B]);
    }
    for i in 0..16 {
        y_bottom[i] = (((66 * r[i] + 129 * g[i] + 25 * b[i]) >> 8) + 16) as u8;
    }
    let mut ar = [0_i16; 8];
    let mut ag = [0_i16; 8];
    let mut ab = [0_i16; 8];
    for k in 0..8 {
        let i = k * 2;
        ar[k] = ((cr[k] + r[i] + r[i + 1] + 2) >> 2) as i16;
        ag[k] = ((cg[k] + g[i] + g[i + 1] + 2) >> 2) as i16;
        ab[k] = ((cb[k] + b[i] + b[i + 1] + 2) >> 2) as i16;
    }
    let mut u_out = [0_u8; 8];
    let mut v_out = [0_u8; 8];
    for k in 0..8 {
        u_out[k] = (((-38 * ar[k] + 112 * ab[k] - 74 * ag[k]) >> 8) + 128) as u8;
        v_out[k] = (((112 * ar[k] - 18 * ab[k] - 94 * ag[k]) >> 8) + 128) as u8;
    }
    (u_out, v_out)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
fn rgba_i420_rows<const R: usize, const G: usize, const B: usize>(
    rgba: &[u8],
    width: usize,
    stride: usize,
    start_pair: usize,
    y: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
) {
    let half = width / 2;
    let row_bytes = width * 4;
    for (pair_offset, ((y_pair, u_row), v_row)) in y
        .chunks_exact_mut(width * 2)
        .zip(u.chunks_exact_mut(half))
        .zip(v.chunks_exact_mut(half))
        .enumerate()
    {
        let top_start = (start_pair + pair_offset) * 2 * stride;
        let bottom_start = top_start + stride;
        let top = &rgba[top_start..top_start + row_bytes];
        let bottom = &rgba[bottom_start..bottom_start + row_bytes];
        let (y_top, y_bottom) = y_pair.split_at_mut(width);

        let (top_blocks, top_rem) = top.as_chunks::<64>();
        let (bot_blocks, bot_rem) = bottom.as_chunks::<64>();
        let (yt_blocks, yt_rem) = y_top.as_chunks_mut::<16>();
        let (yb_blocks, yb_rem) = y_bottom.as_chunks_mut::<16>();
        let (u_blocks, u_rem) = u_row.as_chunks_mut::<8>();
        let (v_blocks, v_rem) = v_row.as_chunks_mut::<8>();

        for (((((tb, bb), yt), yb), ub), vb) in top_blocks
            .iter()
            .zip(bot_blocks)
            .zip(yt_blocks.iter_mut())
            .zip(yb_blocks.iter_mut())
            .zip(u_blocks.iter_mut())
            .zip(v_blocks.iter_mut())
        {
            let (u_out, v_out) = rgba_block16_to_yuv::<R, G, B>(tb, bb, yt, yb);
            *ub = u_out;
            *vb = v_out;
        }

        if !top_rem.is_empty() {
            rgba_luma::<R, G, B>(top_rem, yt_rem);
            rgba_luma::<R, G, B>(bot_rem, yb_rem);
            let (top_pairs, _) = top_rem.as_chunks::<8>();
            let (bot_pairs, _) = bot_rem.as_chunks::<8>();
            for (((t, b), u), v) in top_pairs
                .iter()
                .zip(bot_pairs)
                .zip(u_rem.iter_mut())
                .zip(v_rem.iter_mut())
            {
                let average = |channel: usize| {
                    ((u16::from(t[channel])
                        + u16::from(t[channel + 4])
                        + u16::from(b[channel])
                        + u16::from(b[channel + 4])
                        + 2)
                        >> 2) as i16
                };
                let (r, g, b) = (average(R), average(G), average(B));
                *u = (((-38 * r + 112 * b - 74 * g) >> 8) + 128) as u8;
                *v = (((112 * r - 18 * b - 94 * g) >> 8) + 128) as u8;
            }
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn rgba_luma<const R: usize, const G: usize, const B: usize>(row: &[u8], y: &mut [u8]) {
    let (pixels, _) = row.as_chunks::<4>();
    for (pixel, y) in pixels.iter().zip(y.iter_mut()) {
        let sum = 66 * u16::from(pixel[R]) + 129 * u16::from(pixel[G]) + 25 * u16::from(pixel[B]);
        *y = ((sum >> 8) + 16) as u8;
    }
}

/// BT.601 limited-range semi-planar NV12 directly from strided RGBA,
/// writing interleaved UV pairs so Linux VA-API and NVENC do not need a
/// second CPU `format=nv12` conversion inside FFmpeg.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn rgba_to_nv12_strided(
    rgba: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    y: &mut [u8],
    uv: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    rgba_or_bgra_to_nv12_strided::<0, 1, 2>(rgba, width, height, stride, y, uv, pool);
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn bgra_to_nv12_strided(
    bgra: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    y: &mut [u8],
    uv: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    rgba_or_bgra_to_nv12_strided::<2, 1, 0>(bgra, width, height, stride, y, uv, pool);
}

#[cfg(any(target_os = "linux", test))]
fn rgba_or_bgra_to_nv12_strided<const R: usize, const G: usize, const B: usize>(
    rgba: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    y: &mut [u8],
    uv: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    let pairs = height / 2;
    rgba_nv12_bands::<R, G, B>(
        rgba,
        width,
        stride,
        worker_threads().min(pairs / 32).max(1),
        y,
        uv,
        pool,
    );
}

#[cfg(any(target_os = "linux", test))]
fn rgba_nv12_bands<const R: usize, const G: usize, const B: usize>(
    rgba: &[u8],
    width: usize,
    stride: usize,
    bands: usize,
    y: &mut [u8],
    uv: &mut [u8],
    pool: Option<&rayon::ThreadPool>,
) {
    use rayon::prelude::*;

    if bands <= 1 {
        rgba_nv12_rows::<R, G, B>(rgba, width, stride, 0, y, uv);
        return;
    }
    let pairs = y.len() / width.max(1) / 2;
    let per_band = pairs.div_ceil(bands).max(1);
    if let Some(pool) = pool {
        pool.install(|| {
            y.par_chunks_mut(per_band * width * 2)
                .zip(uv.par_chunks_mut(per_band * width))
                .enumerate()
                .for_each(|(band, (y, uv))| {
                    rgba_nv12_rows::<R, G, B>(rgba, width, stride, band * per_band, y, uv);
                });
        });
    } else {
        rgba_nv12_rows::<R, G, B>(rgba, width, stride, 0, y, uv);
    }
}

#[cfg(any(target_os = "linux", test))]
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
fn rgba_nv12_rows<const R: usize, const G: usize, const B: usize>(
    rgba: &[u8],
    width: usize,
    stride: usize,
    start_pair: usize,
    y: &mut [u8],
    uv: &mut [u8],
) {
    let row_bytes = width * 4;
    for (pair_offset, (y_pair, uv_row)) in y
        .chunks_exact_mut(width * 2)
        .zip(uv.chunks_exact_mut(width))
        .enumerate()
    {
        let top_start = (start_pair + pair_offset) * 2 * stride;
        let bottom_start = top_start + stride;
        let top = &rgba[top_start..top_start + row_bytes];
        let bottom = &rgba[bottom_start..bottom_start + row_bytes];
        let (y_top, y_bottom) = y_pair.split_at_mut(width);

        let (top_blocks, top_rem) = top.as_chunks::<64>();
        let (bot_blocks, bot_rem) = bottom.as_chunks::<64>();
        let (yt_blocks, yt_rem) = y_top.as_chunks_mut::<16>();
        let (yb_blocks, yb_rem) = y_bottom.as_chunks_mut::<16>();
        let (uv_blocks, uv_rem) = uv_row.as_chunks_mut::<16>();

        for ((((tb, bb), yt), yb), uvb) in top_blocks
            .iter()
            .zip(bot_blocks)
            .zip(yt_blocks.iter_mut())
            .zip(yb_blocks.iter_mut())
            .zip(uv_blocks.iter_mut())
        {
            rgba_block16_to_nv12::<R, G, B>(tb, bb, yt, yb, uvb);
        }

        if !top_rem.is_empty() {
            rgba_luma::<R, G, B>(top_rem, yt_rem);
            rgba_luma::<R, G, B>(bot_rem, yb_rem);
            let (top_pairs, _) = top_rem.as_chunks::<8>();
            let (bot_pairs, _) = bot_rem.as_chunks::<8>();
            let (uv_pairs, _) = uv_rem.as_chunks_mut::<2>();
            for ((t, b), uv_pair) in top_pairs.iter().zip(bot_pairs).zip(uv_pairs.iter_mut()) {
                let average = |channel: usize| {
                    ((u16::from(t[channel])
                        + u16::from(t[channel + 4])
                        + u16::from(b[channel])
                        + u16::from(b[channel + 4])
                        + 2)
                        >> 2) as i16
                };
                let (r, g, b) = (average(R), average(G), average(B));
                uv_pair[0] = (((-38 * r + 112 * b - 74 * g) >> 8) + 128) as u8;
                uv_pair[1] = (((112 * r - 18 * b - 94 * g) >> 8) + 128) as u8;
            }
        }
    }
}

fn strip_annex_b_start_code(nal: &[u8]) -> Result<&[u8], H264Mp4Error> {
    let mut zeroes = 0;
    for (index, byte) in nal.iter().copied().enumerate() {
        match byte {
            0 => zeroes += 1,
            1 if zeroes >= 2 => {
                let payload = nal
                    .get(index + 1..)
                    .filter(|payload| !payload.is_empty())
                    .ok_or(H264Mp4Error::MalformedNalUnit)?;
                return Ok(payload);
            }
            _ => zeroes = 0,
        }
    }
    Err(H264Mp4Error::MalformedNalUnit)
}

fn milliseconds_to_ticks(milliseconds: u64) -> u64 {
    milliseconds.saturating_mul(u64::from(MP4_TIMESCALE)) / 1_000
}

/// A sample lasts until the next one starts, so the track keeps the
/// recording's real timing. Only the last frame gets a one-frame minimum: a
/// minimum between frames stretched the 16 ms gaps that millisecond
/// timestamps give a 60 FPS recording to 16.7 ms, so the video ran 1.3%
/// longer than its audio.
fn sample_duration(start_ticks: u64, end_ticks: u64, minimum: u64) -> u32 {
    u32::try_from(end_ticks.saturating_sub(start_ticks).max(minimum)).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use mp4::{MediaType, Mp4Reader};
    use tempfile::tempdir;

    use super::{H264Mp4Writer, strip_annex_b_start_code};

    #[test]
    fn nv12_matches_i420_luma_and_chroma_for_every_band_split() {
        let (width, height) = (38, 26);
        let rgb: Vec<u8> = (0..width * height * 3)
            .map(|i| ((i * 73 + 19) % 256) as u8)
            .collect();
        let pixels = width * height;
        let (mut y_i420, mut u, mut v) =
            (vec![0; pixels], vec![0; pixels / 4], vec![0; pixels / 4]);
        let pool = super::build_i420_pool();
        super::rgb_to_i420(&rgb, width, &mut y_i420, &mut u, &mut v, pool.as_ref());

        for bands in [1, 2, 4] {
            let (mut y_nv12, mut uv) = (vec![0; pixels], vec![0; pixels / 2]);
            super::nv12_bands(&rgb, width, bands, &mut y_nv12, &mut uv, pool.as_ref());
            assert_eq!(y_nv12, y_i420, "luma mismatch at {bands} bands");
            for (index, pair) in uv.chunks_exact(2).enumerate() {
                assert_eq!(
                    pair[0], u[index],
                    "U mismatch at pixel {index} ({bands} bands)"
                );
                assert_eq!(
                    pair[1], v[index],
                    "V mismatch at pixel {index} ({bands} bands)"
                );
            }
        }
    }

    #[test]
    fn i420_matches_openh264_for_every_band_split() {
        use openh264::formats::{RgbSliceU8, YUVBuffer, YUVSource};

        // Asymmetric size, an odd number of row pairs and full-range,
        // position-dependent values (negative chroma sums included).
        let (width, height) = (38, 26);
        let rgb: Vec<u8> = (0..width * height * 3)
            .map(|index| (index * 97 % 251 + index / 7 % 5) as u8)
            .collect();
        let mut expected = YUVBuffer::new(width, height);
        expected.read_rgb8(RgbSliceU8::new(&rgb, (width, height)));
        let pool = super::build_i420_pool();
        for bands in [1, 2, 4, 13] {
            let pixels = width * height;
            let (mut y, mut u, mut v) = (vec![0; pixels], vec![0; pixels / 4], vec![0; pixels / 4]);
            super::i420_bands(&rgb, width, bands, &mut y, &mut u, &mut v, pool.as_ref());
            assert_eq!(y, expected.y(), "Y with {bands} bands");
            assert_eq!(u, expected.u(), "U with {bands} bands");
            assert_eq!(v, expected.v(), "V with {bands} bands");
        }
    }

    #[test]
    fn rgba_strided_i420_and_nv12_match_rgb_i420() {
        let (width, height) = (38, 26);
        let stride = (width + 7) * 4; // non-tight row stride
        let rgb: Vec<u8> = (0..width * height * 3)
            .map(|index| (index * 97 % 251 + index / 7 % 5) as u8)
            .collect();
        let mut rgba = vec![0xAA_u8; stride * height];
        for row in 0..height {
            for col in 0..width {
                let src = (row * width + col) * 3;
                let dst = row * stride + col * 4;
                rgba[dst] = rgb[src];
                rgba[dst + 1] = rgb[src + 1];
                rgba[dst + 2] = rgb[src + 2];
                rgba[dst + 3] = ((row + col) % 256) as u8;
            }
        }
        let pixels = width * height;
        let (mut expected_y, mut expected_u, mut expected_v) =
            (vec![0; pixels], vec![0; pixels / 4], vec![0; pixels / 4]);
        let pool = super::build_i420_pool();
        super::rgb_to_i420(
            &rgb,
            width,
            &mut expected_y,
            &mut expected_u,
            &mut expected_v,
            pool.as_ref(),
        );

        for bands in [1, 2, 4, 13] {
            let (mut y, mut u, mut v) = (vec![0; pixels], vec![0; pixels / 4], vec![0; pixels / 4]);
            super::rgba_i420_bands::<0, 1, 2>(
                &rgba,
                width,
                stride,
                bands,
                &mut y,
                &mut u,
                &mut v,
                pool.as_ref(),
            );
            assert_eq!(y, expected_y, "RGBA I420 Y with {bands} bands");
            assert_eq!(u, expected_u, "RGBA I420 U with {bands} bands");
            assert_eq!(v, expected_v, "RGBA I420 V with {bands} bands");

            let (mut nv_y, mut nv_uv) = (vec![0; pixels], vec![0; pixels / 2]);
            super::rgba_nv12_bands::<0, 1, 2>(
                &rgba,
                width,
                stride,
                bands,
                &mut nv_y,
                &mut nv_uv,
                pool.as_ref(),
            );
            assert_eq!(nv_y, expected_y, "RGBA NV12 Y with {bands} bands");
            for (i, pair) in nv_uv.chunks_exact(2).enumerate() {
                assert_eq!(
                    pair[0], expected_u[i],
                    "RGBA NV12 U[{i}] with {bands} bands"
                );
                assert_eq!(
                    pair[1], expected_v[i],
                    "RGBA NV12 V[{i}] with {bands} bands"
                );
            }
        }

        let (mut direct_y, mut direct_u, mut direct_v) =
            (vec![0; pixels], vec![0; pixels / 4], vec![0; pixels / 4]);
        super::rgba_to_i420_strided(
            &rgba,
            width,
            height,
            stride,
            &mut direct_y,
            &mut direct_u,
            &mut direct_v,
            pool.as_ref(),
        );
        assert_eq!(direct_y, expected_y);
        assert_eq!(direct_u, expected_u);
        assert_eq!(direct_v, expected_v);

        let (mut direct_nv_y, mut direct_nv_uv) = (vec![0; pixels], vec![0; pixels / 2]);
        super::rgba_to_nv12_strided(
            &rgba,
            width,
            height,
            stride,
            &mut direct_nv_y,
            &mut direct_nv_uv,
            pool.as_ref(),
        );
        assert_eq!(direct_nv_y, expected_y);
        for (i, pair) in direct_nv_uv.chunks_exact(2).enumerate() {
            assert_eq!(pair[0], expected_u[i]);
            assert_eq!(pair[1], expected_v[i]);
        }

        let (mut rgb_nv_y, mut rgb_nv_uv) = (vec![0; pixels], vec![0; pixels / 2]);
        super::rgb_to_nv12(&rgb, width, &mut rgb_nv_y, &mut rgb_nv_uv, pool.as_ref());
        assert_eq!(rgb_nv_y, expected_y);
        for (i, pair) in rgb_nv_uv.chunks_exact(2).enumerate() {
            assert_eq!(pair[0], expected_u[i]);
            assert_eq!(pair[1], expected_v[i]);
        }

        // Verify direct BGRA strided I420 and NV12 match RGBA bit-for-bit.
        let mut bgra = vec![0xAA_u8; stride * height];
        for row in 0..height {
            for col in 0..width {
                let src = (row * width + col) * 3;
                let dst = row * stride + col * 4;
                bgra[dst] = rgb[src + 2];
                bgra[dst + 1] = rgb[src + 1];
                bgra[dst + 2] = rgb[src];
                bgra[dst + 3] = ((row + col) % 256) as u8;
            }
        }
        let (mut bgra_y, mut bgra_u, mut bgra_v) =
            (vec![0; pixels], vec![0; pixels / 4], vec![0; pixels / 4]);
        super::bgra_to_i420_strided(
            &bgra,
            width,
            height,
            stride,
            &mut bgra_y,
            &mut bgra_u,
            &mut bgra_v,
            pool.as_ref(),
        );
        assert_eq!(bgra_y, expected_y);
        assert_eq!(bgra_u, expected_u);
        assert_eq!(bgra_v, expected_v);

        let (mut bgra_nv_y, mut bgra_nv_uv) = (vec![0; pixels], vec![0; pixels / 2]);
        super::bgra_to_nv12_strided(
            &bgra,
            width,
            height,
            stride,
            &mut bgra_nv_y,
            &mut bgra_nv_uv,
            pool.as_ref(),
        );
        assert_eq!(bgra_nv_y, expected_y);
        for (i, pair) in bgra_nv_uv.chunks_exact(2).enumerate() {
            assert_eq!(pair[0], expected_u[i]);
            assert_eq!(pair[1], expected_v[i]);
        }
    }

    #[test]
    fn strips_three_and_four_byte_annex_b_prefixes() {
        assert_eq!(
            strip_annex_b_start_code(&[0, 0, 1, 0x67, 1]).expect("three-byte prefix"),
            &[0x67, 1]
        );
        assert_eq!(
            strip_annex_b_start_code(&[0, 0, 0, 1, 0x68, 2]).expect("four-byte prefix"),
            &[0x68, 2]
        );
    }

    #[test]
    fn writes_a_playable_h264_mp4_track() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("sample.mp4");
        let mut writer = H264Mp4Writer::create(&path, 64, 64, 30, 500_000).expect("writer starts");
        for frame_index in 0..6_u64 {
            let mut rgb = vec![0_u8; 64 * 64 * 3];
            for pixel in rgb.chunks_exact_mut(3) {
                pixel[0] = u8::try_from(frame_index * 24).unwrap_or(u8::MAX);
                pixel[1] = 80;
                pixel[2] = 160;
            }
            writer
                .encode_rgb(&rgb, frame_index * 33)
                .expect("frame encodes");
        }
        let info = writer.finish(200).expect("writer finishes");
        assert!(info.encoded_frames > 0);
        assert!(path.metadata().expect("recording metadata").len() > 0);

        let file = File::open(path).expect("recording opens");
        let size = file.metadata().expect("recording metadata").len();
        let reader = Mp4Reader::read_header(file, size).expect("MP4 header parses");
        let track = reader.tracks().values().next().expect("video track");
        assert_eq!(track.media_type().expect("media type"), MediaType::H264);
        assert_eq!((track.width(), track.height()), (64, 64));
        assert!(track.sample_count() > 0);
    }

    #[test]
    fn a_60_fps_track_lasts_as_long_as_the_recording() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("timing.mp4");
        let mut writer = H264Mp4Writer::create(&path, 64, 64, 60, 500_000).expect("writer starts");
        // One frame per 60 FPS tick, stamped in whole milliseconds as the
        // recorder does: gaps of 17, 16, 17, 17, 16, 17 ms...
        for frame_index in 0..60_u64 {
            let rgb = vec![u8::try_from(frame_index * 4).unwrap_or(u8::MAX); 64 * 64 * 3];
            writer
                .encode_rgb(&rgb, (frame_index * 1_000 + 30) / 60)
                .expect("frame encodes");
        }
        writer.finish(1_000).expect("writer finishes");
        let file = File::open(path).expect("recording opens");
        let size = file.metadata().expect("recording metadata").len();
        let reader = Mp4Reader::read_header(file, size).expect("MP4 header parses");
        let track = reader.tracks().values().next().expect("video track");
        assert_eq!(track.duration().as_millis(), 1_000);
    }

    #[test]
    #[ignore = "requires FFmpeg; run explicitly in Linux CI"]
    fn decoded_colors_match_rgb_input() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("colors.mp4");
        let colors = [[0u8, 0, 0], [255, 255, 255], [192, 32, 64], [32, 112, 192]];
        let mut rgb = Vec::with_capacity(64 * 64 * 3);
        for y in 0..64 {
            for x in 0..64 {
                rgb.extend_from_slice(&colors[usize::from(x >= 32) + 2 * usize::from(y >= 32)]);
            }
        }
        let mut writer = H264Mp4Writer::create(&path, 64, 64, 30, 500_000).unwrap();
        writer.encode_rgb(&rgb, 0).unwrap();
        writer.finish(100).unwrap();
        let decoded = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&path)
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .expect("FFmpeg is installed");
        assert!(
            decoded.status.success(),
            "{}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        assert_eq!(decoded.stdout.len(), rgb.len());
        for ((x, y), expected) in [(16, 16), (48, 16), (16, 48), (48, 48)]
            .into_iter()
            .zip(colors)
        {
            let offset = (y * 64 + x) * 3;
            let actual = &decoded.stdout[offset..offset + 3];
            for (&actual, expected) in actual.iter().zip(expected) {
                assert!(
                    actual.abs_diff(expected) <= 6,
                    "decoded {actual}, expected {expected} at ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn encode_i420_matches_encode_rgb_bitstream() {
        let directory = tempdir().expect("temporary directory");
        let rgb_path = directory.path().join("rgb.mp4");
        let yuv_path = directory.path().join("yuv.mp4");
        let mut rgb_writer =
            H264Mp4Writer::create(&rgb_path, 64, 64, 30, 500_000).expect("rgb writer starts");
        let mut yuv_writer =
            H264Mp4Writer::create(&yuv_path, 64, 64, 30, 500_000).expect("yuv writer starts");
        let mut yuv = vec![0_u8; 64 * 64 * 3 / 2];
        for frame_index in 0..4_u64 {
            let mut rgb = vec![0_u8; 64 * 64 * 3];
            for (index, pixel) in rgb.chunks_exact_mut(3).enumerate() {
                pixel[0] = ((index + frame_index as usize * 17) % 256) as u8;
                pixel[1] = ((index / 64 * 4 + frame_index as usize * 9) % 256) as u8;
                pixel[2] = ((index % 64 * 4) % 256) as u8;
            }
            let (y, uv) = yuv.split_at_mut(64 * 64);
            let (u, v) = uv.split_at_mut(64 * 64 / 4);
            crate::rgb_to_i420(&rgb, 64, y, u, v, None);
            rgb_writer
                .encode_rgb(&rgb, frame_index * 33)
                .expect("rgb frame encodes");
            yuv_writer
                .encode_i420(&yuv, frame_index * 33)
                .expect("i420 frame encodes");
        }
        let rgb_info = rgb_writer.finish(132).expect("rgb writer finishes");
        let yuv_info = yuv_writer.finish(132).expect("yuv writer finishes");
        assert_eq!(rgb_info.encoded_frames, yuv_info.encoded_frames);
        assert_eq!(
            std::fs::read(&rgb_path).expect("rgb mp4"),
            std::fs::read(&yuv_path).expect("yuv mp4"),
        );
    }

    #[test]
    fn simd_yuv_matches_scalar_on_extreme_channel_corners() {
        // Test every combination of extreme channel values (0, 1, 127, 128, 254, 255)
        // across RGBA/BGRA I420/NV12 to guarantee zero sign/overflow/rounding drift.
        let vals = [0_u8, 1, 127, 128, 254, 255];
        let mut rgb = Vec::new();
        for &r in &vals {
            for &g in &vals {
                for &b in &vals {
                    rgb.extend_from_slice(&[r, g, b]);
                }
            }
        }
        // 216 pixels = 36 x 6 (exercises both 16-px SIMD blocks and tail)
        let (width, height) = (36usize, 6usize);
        assert_eq!(rgb.len(), width * height * 3);
        let mut rgba = Vec::with_capacity(width * height * 4);
        let mut bgra = Vec::with_capacity(width * height * 4);
        for (i, px) in rgb.chunks_exact(3).enumerate() {
            let alpha = (i as u8).wrapping_mul(37);
            rgba.extend_from_slice(&[px[0], px[1], px[2], alpha]);
            bgra.extend_from_slice(&[px[2], px[1], px[0], alpha]);
        }
        let pixels = width * height;
        let (mut ey, mut eu, mut ev) = (vec![0; pixels], vec![0; pixels / 4], vec![0; pixels / 4]);
        super::rgb_to_i420(&rgb, width, &mut ey, &mut eu, &mut ev, None);

        let (mut y, mut u, mut v) = (vec![0; pixels], vec![0; pixels / 4], vec![0; pixels / 4]);
        super::rgba_to_i420_strided(
            &rgba,
            width,
            height,
            width * 4,
            &mut y,
            &mut u,
            &mut v,
            None,
        );
        assert_eq!((&y, &u, &v), (&ey, &eu, &ev));

        super::bgra_to_i420_strided(
            &bgra,
            width,
            height,
            width * 4,
            &mut y,
            &mut u,
            &mut v,
            None,
        );
        assert_eq!((&y, &u, &v), (&ey, &eu, &ev));

        let mut uv = vec![0; pixels / 2];
        super::rgba_to_nv12_strided(&rgba, width, height, width * 4, &mut y, &mut uv, None);
        assert_eq!(y, ey);
        for (i, pair) in uv.chunks_exact(2).enumerate() {
            assert_eq!((pair[0], pair[1]), (eu[i], ev[i]));
        }

        super::bgra_to_nv12_strided(&bgra, width, height, width * 4, &mut y, &mut uv, None);
        assert_eq!(y, ey);
        for (i, pair) in uv.chunks_exact(2).enumerate() {
            assert_eq!((pair[0], pair[1]), (eu[i], ev[i]));
        }
    }
}
