use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use captures_recording::{AudioDevice, AudioDeviceKind};
use cpal::{
    FromSample, I24, Sample, SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use ringbuf::{
    HeapCons, HeapProd, HeapRb,
    traits::{Consumer, Producer, Split},
};

use crate::{XcapRecordingError, XcapRecordingResult};

#[cfg(target_os = "linux")]
use crate::system_audio_linux::PipeWireSystemAudioSegment;

const DEVICE_ID_PREFIX: &str = "microphone:";
const AUDIO_READY_TIMEOUT: Duration = Duration::from_secs(5);
// The ring holds at least 2 s of samples, so draining it ten times a second
// keeps over 90% headroom without waking the writer 50 times a second.
pub(crate) const AUDIO_DRAIN_INTERVAL: Duration = Duration::from_millis(100);
pub(crate) const AUDIO_WRITER_BUFFER_BYTES: usize = 64 * 1024;

type Writer = hound::WavWriter<BufWriter<File>>;

pub struct AudioSegmentInfo {
    pub path: Option<PathBuf>,
    pub offset_ms: i64,
    pub warning: Option<String>,
}

pub struct AudioSegment {
    inner: AudioSegmentInner,
}

enum AudioSegmentInner {
    Cpal(CpalAudioSegment),
    #[cfg(target_os = "linux")]
    PipeWire(PipeWireSystemAudioSegment),
}

impl AudioSegment {
    pub fn start_microphone(
        device_id: &str,
        path: &Path,
        video_started_at: Instant,
    ) -> XcapRecordingResult<Self> {
        let device_name = microphone_name_for_id(device_id)?;
        CpalAudioSegment::start(
            CpalSource::Microphone(device_name),
            path,
            video_started_at,
            "captures-microphone",
        )
        .map(|inner| Self {
            inner: AudioSegmentInner::Cpal(inner),
        })
    }

    pub fn start_system(path: &Path, video_started_at: Instant) -> XcapRecordingResult<Self> {
        #[cfg(target_os = "windows")]
        {
            CpalAudioSegment::start(
                CpalSource::SystemAudio,
                path,
                video_started_at,
                "captures-system-audio",
            )
            .map(|inner| Self {
                inner: AudioSegmentInner::Cpal(inner),
            })
        }
        #[cfg(target_os = "linux")]
        {
            PipeWireSystemAudioSegment::start(path, video_started_at).map(|inner| Self {
                inner: AudioSegmentInner::PipeWire(inner),
            })
        }
    }

    pub fn warning(&self) -> Option<String> {
        match &self.inner {
            AudioSegmentInner::Cpal(segment) => segment.warning(),
            #[cfg(target_os = "linux")]
            AudioSegmentInner::PipeWire(segment) => segment.warning(),
        }
    }

    pub fn level(&self) -> f32 {
        match &self.inner {
            AudioSegmentInner::Cpal(segment) => segment.level(),
            #[cfg(target_os = "linux")]
            AudioSegmentInner::PipeWire(_) => 0.0,
        }
    }

    pub fn draft_info(&self) -> (PathBuf, i64) {
        match &self.inner {
            AudioSegmentInner::Cpal(segment) => segment.draft_info(),
            #[cfg(target_os = "linux")]
            AudioSegmentInner::PipeWire(segment) => segment.draft_info(),
        }
    }

    pub fn stop(self) -> XcapRecordingResult<AudioSegmentInfo> {
        match self.inner {
            AudioSegmentInner::Cpal(segment) => segment.stop(),
            #[cfg(target_os = "linux")]
            AudioSegmentInner::PipeWire(segment) => segment.stop(),
        }
    }

    pub fn discard(self) -> XcapRecordingResult<()> {
        match self.inner {
            AudioSegmentInner::Cpal(segment) => segment.discard(),
            #[cfg(target_os = "linux")]
            AudioSegmentInner::PipeWire(segment) => segment.discard(),
        }
    }
}

enum CpalSource {
    Microphone(Option<String>),
    #[cfg(target_os = "windows")]
    SystemAudio,
}

impl CpalSource {
    const fn label(&self) -> &'static str {
        match self {
            Self::Microphone(_) => "microphone",
            #[cfg(target_os = "windows")]
            Self::SystemAudio => "desktop audio",
        }
    }

    const fn other_audio(&self) -> &'static str {
        match self {
            Self::Microphone(_) => "Video and desktop audio are still recording",
            #[cfg(target_os = "windows")]
            Self::SystemAudio => "Video and microphone audio are still recording",
        }
    }
}

struct CpalAudioSegment {
    control: mpsc::Sender<()>,
    thread: Option<thread::JoinHandle<XcapRecordingResult<()>>>,
    path: PathBuf,
    offset_ms: i64,
    failure: Arc<Mutex<Option<String>>>,
    has_failure: Arc<AtomicBool>,
    level_bits: Arc<AtomicU32>,
}

impl CpalAudioSegment {
    fn start(
        source: CpalSource,
        path: &Path,
        video_started_at: Instant,
        thread_name: &str,
    ) -> XcapRecordingResult<Self> {
        prepare_audio_path(path)?;
        let path = path.to_path_buf();
        let thread_path = path.clone();
        let failure = Arc::new(Mutex::new(None));
        let thread_failure = failure.clone();
        let has_failure = Arc::new(AtomicBool::new(false));
        let thread_has_failure = has_failure.clone();
        let level_bits = Arc::new(AtomicU32::new(0));
        let thread_level = level_bits.clone();
        let (control, control_receiver) = mpsc::channel();
        let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name(thread_name.to_owned())
            .spawn(move || {
                run_cpal_audio(
                    source,
                    &thread_path,
                    thread_failure,
                    thread_has_failure,
                    thread_level,
                    control_receiver,
                    ready_sender,
                )
            })
            .map_err(audio_error)?;
        match ready_receiver.recv_timeout(AUDIO_READY_TIMEOUT) {
            Ok(Ok(())) => Ok(Self {
                control,
                thread: Some(thread),
                path,
                offset_ms: elapsed_milliseconds(video_started_at),
                failure,
                has_failure,
                level_bits,
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                let _ = remove_audio_file(&path);
                Err(error)
            }
            Err(error) => {
                let _ = control.send(());
                let _ = thread.join();
                let _ = remove_audio_file(&path);
                Err(audio_error(error))
            }
        }
    }

    fn warning(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn level(&self) -> f32 {
        if self.has_failure.load(Ordering::Acquire) {
            0.0
        } else {
            f32::from_bits(self.level_bits.load(Ordering::Acquire))
        }
    }

    fn draft_info(&self) -> (PathBuf, i64) {
        (self.path.clone(), self.offset_ms)
    }

    fn stop(mut self) -> XcapRecordingResult<AudioSegmentInfo> {
        self.finish_thread()?;
        let warning = self.warning();
        let path = usable_audio_path(&self.path);
        Ok(AudioSegmentInfo {
            path,
            offset_ms: self.offset_ms,
            warning,
        })
    }

    fn discard(mut self) -> XcapRecordingResult<()> {
        let result = self.finish_thread();
        let remove_result = remove_audio_file(&self.path);
        result.and(remove_result)
    }

    fn finish_thread(&mut self) -> XcapRecordingResult<()> {
        let _ = self.control.send(());
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        thread
            .join()
            .map_err(|_| XcapRecordingError::Audio("audio capture thread panicked".to_owned()))?
    }
}

impl Drop for CpalAudioSegment {
    fn drop(&mut self) {
        let _ = self.finish_thread();
    }
}

fn run_cpal_audio(
    source: CpalSource,
    path: &Path,
    failure: Arc<Mutex<Option<String>>>,
    has_failure: Arc<AtomicBool>,
    level_bits: Arc<AtomicU32>,
    control: mpsc::Receiver<()>,
    ready: mpsc::SyncSender<XcapRecordingResult<()>>,
) -> XcapRecordingResult<()> {
    let initialized = initialize_cpal_stream(&source, path, &failure, &has_failure, &level_bits);
    let (stream, mut writer, mut consumer) = match initialized {
        Ok(initialized) => {
            let _ = ready.send(Ok(()));
            initialized
        }
        Err(error) => {
            let _ = ready.send(Err(error));
            return Ok(());
        }
    };
    let label = source.label();
    let other_audio = source.other_audio();
    let mut last_checkpoint = Instant::now();
    let mut batch = [0.0_f32; 4096];
    let mut write_failed = false;
    loop {
        match control.recv_timeout(AUDIO_DRAIN_INTERVAL) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        drain_samples(
            &mut consumer,
            &mut writer,
            &mut batch,
            &mut write_failed,
            &failure,
            &has_failure,
            label,
            other_audio,
        );
        if !write_failed && last_checkpoint.elapsed() >= Duration::from_secs(1) {
            if let Err(error) = writer.flush() {
                record_failure(
                    &failure,
                    &has_failure,
                    format!(
                        "{label} recovery data could not be checkpointed. {other_audio} ({error})."
                    ),
                );
                write_failed = true;
            }
            last_checkpoint = Instant::now();
        }
    }
    drop(stream);
    level_bits.store(0, Ordering::Release);
    drain_samples(
        &mut consumer,
        &mut writer,
        &mut batch,
        &mut write_failed,
        &failure,
        &has_failure,
        label,
        other_audio,
    );
    writer.finalize().map_err(audio_error)
}

#[allow(clippy::too_many_arguments)]
fn drain_samples(
    consumer: &mut HeapCons<f32>,
    writer: &mut Writer,
    batch: &mut [f32],
    write_failed: &mut bool,
    failure: &Arc<Mutex<Option<String>>>,
    has_failure: &Arc<AtomicBool>,
    label: &str,
    other_audio: &str,
) {
    loop {
        let count = consumer.pop_slice(batch);
        if count == 0 {
            break;
        }
        if *write_failed {
            continue;
        }
        for &sample in &batch[..count] {
            if let Err(error) = writer.write_sample(sample) {
                record_failure(
                    failure,
                    has_failure,
                    format!("{label} could not be written. {other_audio} ({error})."),
                );
                *write_failed = true;
                break;
            }
        }
    }
}

fn initialize_cpal_stream(
    source: &CpalSource,
    path: &Path,
    failure: &Arc<Mutex<Option<String>>>,
    has_failure: &Arc<AtomicBool>,
    level_bits: &Arc<AtomicU32>,
) -> XcapRecordingResult<(Stream, Writer, HeapCons<f32>)> {
    let host = cpal::default_host();
    let device = match source {
        CpalSource::Microphone(Some(expected_name)) => host
            .input_devices()
            .map_err(audio_error)?
            .find(|device| device.name().is_ok_and(|name| name == *expected_name))
            .ok_or(XcapRecordingError::TargetUnavailable)?,
        CpalSource::Microphone(None) => host.default_input_device().ok_or_else(|| {
            XcapRecordingError::Audio(format!("no {} device is available", source.label()))
        })?,
        #[cfg(target_os = "windows")]
        CpalSource::SystemAudio => host.default_output_device().ok_or_else(|| {
            XcapRecordingError::Audio(format!("no {} device is available", source.label()))
        })?,
    };
    let config = match source {
        CpalSource::Microphone(_) => device.default_input_config(),
        #[cfg(target_os = "windows")]
        CpalSource::SystemAudio => device.default_output_config(),
    }
    .map_err(audio_error)?;
    let file = File::create(path).map_err(audio_error)?;
    let writer = hound::WavWriter::new(
        BufWriter::with_capacity(AUDIO_WRITER_BUFFER_BYTES, file),
        hound::WavSpec {
            channels: config.channels(),
            sample_rate: config.sample_rate().0,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )
    .map_err(audio_error)?;
    let ring_capacity = (usize::try_from(config.sample_rate().0).unwrap_or(48_000)
        * usize::from(config.channels())
        * 2)
    .max(65_536);
    let (producer, consumer) = HeapRb::<f32>::new(ring_capacity).split();
    let stream = match config.sample_format() {
        SampleFormat::I8 => build_cpal_stream::<i8>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        SampleFormat::I16 => build_cpal_stream::<i16>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        SampleFormat::I24 => build_cpal_stream::<I24>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        SampleFormat::I32 => build_cpal_stream::<i32>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        SampleFormat::I64 => build_cpal_stream::<i64>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        SampleFormat::U8 => build_cpal_stream::<u8>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        SampleFormat::U16 => build_cpal_stream::<u16>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        SampleFormat::U32 => build_cpal_stream::<u32>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        SampleFormat::U64 => build_cpal_stream::<u64>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        SampleFormat::F32 => build_cpal_stream::<f32>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        SampleFormat::F64 => build_cpal_stream::<f64>(
            &device,
            &config,
            producer,
            failure,
            has_failure,
            level_bits,
            source,
        ),
        format => Err(XcapRecordingError::Audio(format!(
            "the selected {} device uses unsupported {format} samples",
            source.label()
        ))),
    }?;
    stream.play().map_err(audio_error)?;
    Ok((stream, writer, consumer))
}

fn build_cpal_stream<T>(
    device: &cpal::Device,
    config: &cpal::SupportedStreamConfig,
    mut producer: HeapProd<f32>,
    failure: &Arc<Mutex<Option<String>>>,
    has_failure: &Arc<AtomicBool>,
    level_bits: &Arc<AtomicU32>,
    source: &CpalSource,
) -> XcapRecordingResult<Stream>
where
    T: Sample + SizedSample,
    f32: FromSample<T>,
{
    let callback_level = level_bits.clone();
    let stream_failure = failure.clone();
    let stream_has_failure = has_failure.clone();
    let stream_level = level_bits.clone();
    let label = source.label();
    let other_audio = source.other_audio();
    device
        .build_input_stream(
            &config.clone().into(),
            move |samples: &[T], _| {
                push_samples(samples, &mut producer, &callback_level);
            },
            move |error| {
                stream_level.store(0, Ordering::Release);
                record_failure(
                    &stream_failure,
                    &stream_has_failure,
                    format!("The {label} device disconnected. {other_audio} ({error})."),
                );
            },
            None,
        )
        .map_err(audio_error)
}

fn push_samples<T>(samples: &[T], producer: &mut HeapProd<f32>, level_bits: &AtomicU32)
where
    T: Sample,
    f32: FromSample<T>,
{
    let mut peak = 0.0_f32;
    let mut batch = [0.0_f32; 512];
    for chunk in samples.chunks(batch.len()) {
        for (slot, &sample) in batch.iter_mut().zip(chunk) {
            let sample = f32::from_sample(sample);
            peak = peak.max(sample.abs().min(1.0));
            *slot = sample;
        }
        let _ = producer.push_slice(&batch[..chunk.len()]);
    }
    level_bits.store(peak.to_bits(), Ordering::Release);
}

fn record_failure(failure: &Arc<Mutex<Option<String>>>, has_failure: &AtomicBool, message: String) {
    has_failure.store(true, Ordering::Release);
    set_failure(failure, message);
}

pub fn microphone_devices() -> Vec<AudioDevice> {
    let host = cpal::default_host();
    let default_name = host
        .default_input_device()
        .and_then(|device| device.name().ok());
    let mut names = host
        .input_devices()
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|device| device.name().ok())
        .collect::<BTreeSet<_>>();
    let mut devices = Vec::new();
    if let Some(default_name) = default_name {
        names.remove(&default_name);
        devices.push(AudioDevice {
            id: "default".to_owned(),
            name: format!("Default — {default_name}"),
            kind: AudioDeviceKind::Default,
            is_default: true,
        });
    }
    devices.extend(names.into_iter().map(|name| AudioDevice {
        id: format!("{DEVICE_ID_PREFIX}{name}"),
        name,
        kind: AudioDeviceKind::Microphone,
        is_default: false,
    }));
    devices
}

fn microphone_name_for_id(device_id: &str) -> XcapRecordingResult<Option<String>> {
    if device_id == "default" {
        return Ok(None);
    }
    let name = device_id
        .strip_prefix(DEVICE_ID_PREFIX)
        .filter(|name| !name.is_empty())
        .ok_or(XcapRecordingError::TargetUnavailable)?;
    // Avoid enumerating all CPAL input devices twice on recording start;
    // `initialize_cpal_stream` performs the single enumeration and returns
    // `TargetUnavailable` if the named device is not present.
    Ok(Some(name.to_owned()))
}

pub(crate) fn prepare_audio_path(path: &Path) -> XcapRecordingResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub(crate) fn usable_audio_path(path: &Path) -> Option<PathBuf> {
    fs::metadata(path)
        .ok()
        .filter(|metadata| metadata.len() > 44)
        .map(|_| path.to_path_buf())
}

pub(crate) fn remove_audio_file(path: &Path) -> XcapRecordingResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn set_failure(failure: &Arc<Mutex<Option<String>>>, message: String) {
    let mut current = failure
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if current.is_none() {
        *current = Some(message);
    }
}

pub(crate) fn audio_error(error: impl std::fmt::Display) -> XcapRecordingError {
    XcapRecordingError::Audio(error.to_string())
}

pub(crate) fn elapsed_milliseconds(started_at: Instant) -> i64 {
    i64::try_from(started_at.elapsed().as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphone_peak_tracks_asymmetric_samples_and_clears_on_failure() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("microphone.wav");
        let file = File::create(&path).unwrap();
        let mut writer = hound::WavWriter::new(
            BufWriter::with_capacity(AUDIO_WRITER_BUFFER_BYTES, file),
            hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        let (mut producer, mut consumer) = HeapRb::<f32>::new(64).split();
        let failure = Arc::new(Mutex::new(None));
        let has_failure = Arc::new(AtomicBool::new(false));
        let level_bits = Arc::new(AtomicU32::new(0));
        let (control, _) = mpsc::channel();
        let segment = CpalAudioSegment {
            control,
            thread: None,
            path,
            offset_ms: 0,
            failure: failure.clone(),
            has_failure: has_failure.clone(),
            level_bits: level_bits.clone(),
        };
        push_samples(&[-0.75_f32, 0.25], &mut producer, &level_bits);
        let mut batch = [0.0_f32; 16];
        let mut write_failed = false;
        drain_samples(
            &mut consumer,
            &mut writer,
            &mut batch,
            &mut write_failed,
            &failure,
            &has_failure,
            "microphone",
            "video",
        );
        assert!(!write_failed);
        assert_eq!(segment.level(), 0.75);
        record_failure(&failure, &has_failure, "device disconnected".into());
        assert_eq!(segment.level(), 0.0);
        // Even an in-flight callback publishing after the error cannot revive the meter.
        push_samples(&[0.5_f32], &mut producer, &level_bits);
        assert_eq!(segment.level(), 0.0);
        drop(segment);
        writer.finalize().unwrap();
    }
}
