use std::{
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

use cpal::{
    FromSample, Sample, SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use ringbuf::{
    HeapCons, HeapProd, HeapRb,
    traits::{Consumer, Producer, Split},
};

use crate::{MacRecordingError, MacRecordingResult, native};

// The ring holds at least 2 s of samples, so draining it ten times a second
// keeps over 90% headroom without waking the writer 50 times a second.
const AUDIO_DRAIN_INTERVAL: Duration = Duration::from_millis(100);
const AUDIO_WRITER_BUFFER_BYTES: usize = 64 * 1024;

type Writer = hound::WavWriter<BufWriter<File>>;

/// CPAL's CoreAudio stream is intentionally kept on its owning thread.
/// The public handle contains only Send-safe controls and telemetry so it can
/// live inside shared application state without unsafe trait impls.
pub struct MicrophoneSegment {
    control: mpsc::Sender<()>,
    thread: Option<thread::JoinHandle<MacRecordingResult<()>>>,
    path: PathBuf,
    offset_ms: i64,
    failure: Arc<Mutex<Option<String>>>,
    has_failure: Arc<AtomicBool>,
    level_bits: Arc<AtomicU32>,
}

pub struct MicrophoneSegmentInfo {
    pub path: Option<PathBuf>,
    pub offset_ms: i64,
    pub warning: Option<String>,
}

impl MicrophoneSegment {
    pub fn start(device_id: &str, path: &Path, offset_ms: i64) -> MacRecordingResult<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        if path.exists() {
            fs::remove_file(path)?;
        }

        let device_name = if device_id == "default" {
            None
        } else {
            Some(
                native::microphone_name_for_id(device_id)
                    .ok_or(MacRecordingError::TargetUnavailable)?,
            )
        };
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
            .name("captures-microphone".to_owned())
            .spawn(move || {
                run_microphone(
                    device_name,
                    &thread_path,
                    thread_failure,
                    thread_has_failure,
                    thread_level,
                    control_receiver,
                    ready_sender,
                )
            })
            .map_err(microphone_error)?;
        // Wait for the device however long it takes to open: a timeout would
        // still have to join this thread, then fail the whole recording.
        match ready_receiver.recv() {
            Ok(Ok(())) => Ok(Self {
                control,
                thread: Some(thread),
                path,
                offset_ms,
                failure,
                has_failure,
                level_bits,
            }),
            Ok(Err(message)) => {
                let _ = thread.join();
                let _ = remove_audio_file(&path);
                Err(MacRecordingError::Microphone(message))
            }
            Err(error) => {
                let _ = thread.join();
                let _ = remove_audio_file(&path);
                Err(microphone_error(error))
            }
        }
    }

    pub fn warning(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn level(&self) -> f32 {
        if self.has_failure.load(Ordering::Acquire) {
            0.0
        } else {
            f32::from_bits(self.level_bits.load(Ordering::Acquire))
        }
    }

    pub fn draft_info(&self) -> (PathBuf, i64) {
        (self.path.clone(), self.offset_ms)
    }

    pub fn stop(mut self) -> MacRecordingResult<MicrophoneSegmentInfo> {
        self.finish_thread()?;
        let warning = self.warning();
        let path = fs::metadata(&self.path)
            .ok()
            .filter(|metadata| metadata.len() > 44)
            .map(|_| self.path.clone());
        Ok(MicrophoneSegmentInfo {
            path,
            offset_ms: self.offset_ms,
            warning,
        })
    }

    pub fn discard(mut self) -> MacRecordingResult<()> {
        let result = self.finish_thread();
        let remove_result = remove_audio_file(&self.path);
        result.and(remove_result)
    }

    fn finish_thread(&mut self) -> MacRecordingResult<()> {
        let _ = self.control.send(());
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        thread
            .join()
            .map_err(|_| MacRecordingError::Microphone("capture thread panicked".to_owned()))?
    }
}

impl Drop for MicrophoneSegment {
    fn drop(&mut self) {
        let _ = self.finish_thread();
    }
}

fn run_microphone(
    device_name: Option<String>,
    path: &Path,
    failure: Arc<Mutex<Option<String>>>,
    has_failure: Arc<AtomicBool>,
    level_bits: Arc<AtomicU32>,
    control: mpsc::Receiver<()>,
    ready: mpsc::SyncSender<Result<(), String>>,
) -> MacRecordingResult<()> {
    let initialized = initialize_stream(
        device_name.as_deref(),
        path,
        &failure,
        &has_failure,
        &level_bits,
    );
    let (stream, mut writer, mut consumer) = match initialized {
        Ok(initialized) => {
            let _ = ready.send(Ok(()));
            initialized
        }
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return Err(error);
        }
    };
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
        );
        if !write_failed && last_checkpoint.elapsed() >= Duration::from_secs(1) {
            if let Err(error) = writer.flush() {
                set_failure(
                    &failure,
                    &has_failure,
                    format!(
                        "Microphone recovery data could not be checkpointed. Video and desktop audio are still recording ({error})."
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
    );
    writer.finalize().map_err(microphone_error)
}

fn drain_samples(
    consumer: &mut HeapCons<f32>,
    writer: &mut Writer,
    batch: &mut [f32],
    write_failed: &mut bool,
    failure: &Arc<Mutex<Option<String>>>,
    has_failure: &AtomicBool,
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
                set_failure(
                    failure,
                    has_failure,
                    format!(
                        "Microphone audio could not be written. Video and desktop audio are still recording ({error})."
                    ),
                );
                *write_failed = true;
                break;
            }
        }
    }
}

fn initialize_stream(
    device_name: Option<&str>,
    path: &Path,
    failure: &Arc<Mutex<Option<String>>>,
    has_failure: &Arc<AtomicBool>,
    level_bits: &Arc<AtomicU32>,
) -> MacRecordingResult<(Stream, Writer, HeapCons<f32>)> {
    let host = cpal::default_host();
    let device = if let Some(expected_name) = device_name {
        host.input_devices()
            .map_err(microphone_error)?
            .find(|device| device.name().is_ok_and(|name| name == expected_name))
    } else {
        host.default_input_device()
    }
    .ok_or(MacRecordingError::TargetUnavailable)?;
    let config = device.default_input_config().map_err(microphone_error)?;
    let spec = hound::WavSpec {
        channels: config.channels(),
        sample_rate: config.sample_rate().0,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let file = File::create(path).map_err(microphone_error)?;
    let writer = hound::WavWriter::new(
        BufWriter::with_capacity(AUDIO_WRITER_BUFFER_BYTES, file),
        spec,
    )
    .map_err(microphone_error)?;
    let ring_capacity = (usize::try_from(config.sample_rate().0).unwrap_or(48_000)
        * usize::from(config.channels())
        * 2)
    .max(65_536);
    let (producer, consumer) = HeapRb::<f32>::new(ring_capacity).split();
    let stream = match config.sample_format() {
        SampleFormat::F32 => {
            build_stream::<f32>(&device, &config, producer, failure, has_failure, level_bits)
        }
        SampleFormat::I16 => {
            build_stream::<i16>(&device, &config, producer, failure, has_failure, level_bits)
        }
        SampleFormat::I32 => {
            build_stream::<i32>(&device, &config, producer, failure, has_failure, level_bits)
        }
        format => Err(MacRecordingError::Microphone(format!(
            "the selected device uses unsupported {format} samples"
        ))),
    }?;
    stream.play().map_err(microphone_error)?;
    Ok((stream, writer, consumer))
}

fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::SupportedStreamConfig,
    mut producer: HeapProd<f32>,
    failure: &Arc<Mutex<Option<String>>>,
    has_failure: &Arc<AtomicBool>,
    level_bits: &Arc<AtomicU32>,
) -> MacRecordingResult<Stream>
where
    T: Sample + SizedSample,
    f32: FromSample<T>,
{
    let callback_level = level_bits.clone();
    let stream_failure = failure.clone();
    let stream_has_failure = has_failure.clone();
    let stream_level = level_bits.clone();
    device
        .build_input_stream(
            &config.clone().into(),
            move |samples: &[T], _| {
                push_samples(samples, &mut producer, &callback_level);
            },
            move |error| {
                stream_level.store(0, Ordering::Release);
                set_failure(
                    &stream_failure,
                    &stream_has_failure,
                    format!(
                        "The selected microphone disconnected. Video and desktop audio are still recording ({error})."
                    ),
                );
            },
            None,
        )
        .map_err(microphone_error)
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

fn set_failure(failure: &Arc<Mutex<Option<String>>>, has_failure: &AtomicBool, message: String) {
    has_failure.store(true, Ordering::Release);
    let mut current = failure
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if current.is_none() {
        *current = Some(message);
    }
}

fn remove_audio_file(path: &Path) -> MacRecordingResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn microphone_error(error: impl std::fmt::Display) -> MacRecordingError {
    MacRecordingError::Microphone(error.to_string())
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
        let segment = MicrophoneSegment {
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
        );
        assert!(!write_failed);
        assert_eq!(segment.level(), 0.75);
        set_failure(&failure, &has_failure, "device disconnected".into());
        assert_eq!(segment.level(), 0.0);
        push_samples(&[0.5_f32], &mut producer, &level_bits);
        assert_eq!(segment.level(), 0.0);
        drop(segment);
        writer.finalize().unwrap();
    }
}
