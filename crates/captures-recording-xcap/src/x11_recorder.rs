//! Display recording frames on Linux, paced to the recording on X11.
//!
//! xcap 0.9.8's X11 recorder grabs back to back with a 1 ms sleep whatever
//! the recording rate, each grab over three new X connections with a
//! per-pixel conversion: about 86% of a core and 67 grabs a second at 1080p
//! under Xvfb, for a 30 fps recording. This reader grabs over one
//! connection, once for each frame the encoder takes: once the encoder has
//! started, each grab is timed to finish a third of a frame before the
//! encoder's next tick. Before that, and while a grab takes longer than
//! two thirds of a frame, it grabs no sooner than three quarters of the
//! recording interval after the last grab, as the Windows reader does.
//! Frames match xcap's byte for byte. Sessions xcap treats as Wayland, and
//! pixel formats the one-connection grab does not handle, keep xcap's
//! recorder.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use captures_capture::X11OutputGrabber;
use image::RgbaImage;
use parking_lot::Mutex;
use xcap::{Frame, Monitor, VideoRecorder, XCapError};

use crate::transform::FrameRect;

/// How long to wait before grabbing again after a failed grab, as xcap.
const RETRY: Duration = Duration::from_millis(10);

pub(crate) enum LinuxRecorder {
    X11(X11Recorder),
    Xcap(VideoRecorder),
}

impl LinuxRecorder {
    /// Starts recording `monitor`, whose xcap id is `display_id`.
    pub(crate) fn start(
        monitor: &Monitor,
        display_id: &str,
        frames_per_second: u16,
    ) -> Result<(Self, Receiver<Frame>), XCapError> {
        if let Some((recorder, receiver)) = X11Recorder::start(display_id, frames_per_second) {
            return Ok((Self::X11(recorder), receiver));
        }
        let (recorder, receiver) = monitor.video_recorder()?;
        recorder.start()?;
        Ok((Self::Xcap(recorder), receiver))
    }

    /// Time grabs to the encoder, whose frames fall `interval` apart after
    /// `origin`. xcap's recorder keeps its own pace.
    pub(crate) fn follow_encoder(&self, origin: Instant, interval: Duration) {
        if let Self::X11(recorder) = self {
            let _ = recorder.encoder.set((origin, interval));
        }
    }

    /// Source-crop subsequent X11 grabs to `rect` so region/window recordings
    /// transfer only the recorded area over the X11 socket instead of the full
    /// monitor.
    pub(crate) fn crop_to(&self, rect: FrameRect) {
        if let Self::X11(recorder) = self {
            *recorder.crop.lock() = Some((rect.x, rect.y, rect.width, rect.height));
        }
    }

    pub(crate) fn is_bgra(&self) -> bool {
        match self {
            Self::X11(recorder) => recorder.bgra,
            Self::Xcap(_) => false,
        }
    }

    pub(crate) fn stop(&self) -> Result<(), XCapError> {
        match self {
            Self::X11(recorder) => {
                recorder.stop();
                Ok(())
            }
            Self::Xcap(recorder) => recorder.stop(),
        }
    }
}

type Subrect = (u32, u32, u32, u32);

pub(crate) struct X11Recorder {
    stop: Arc<AtomicBool>,
    /// The encoder's start and the time between its frames, once it starts.
    encoder: Arc<OnceLock<(Instant, Duration)>>,
    /// Optional `(x, y, width, height)` sub-rectangle within the display to grab.
    crop: Arc<Mutex<Option<Subrect>>>,
    bgra: bool,
    thread: Option<JoinHandle<()>>,
}

impl X11Recorder {
    /// `None` where the one-connection grab is unavailable or its first
    /// grab fails.
    fn start(display_id: &str, frames_per_second: u16) -> Option<(Self, Receiver<Frame>)> {
        let output = display_id.parse().ok()?;
        let grabber = X11OutputGrabber::connect()?;
        let started = Instant::now();
        let (first, bgra) = grabber.grab_subrect_native(output, None)?;
        let grab_time = started.elapsed();
        let min_gap = Duration::from_secs_f64(0.75 / f64::from(frames_per_second.max(1)));
        let (sender, receiver) = sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let encoder = Arc::new(OnceLock::new());
        let crop = Arc::new(Mutex::new(None));
        let thread = thread::Builder::new()
            .name("captures-x11-recorder".into())
            .spawn({
                let (stop, encoder, crop) = (stop.clone(), encoder.clone(), crop.clone());
                move || {
                    let pace = Pace {
                        min_gap,
                        encoder: &encoder,
                        grab_time,
                    };
                    run(&grabber, output, first, &crop, pace, &sender, &stop);
                }
            })
            .ok()?;
        Some((
            Self {
                stop,
                encoder,
                crop,
                bgra,
                thread: Some(thread),
            },
            receiver,
        ))
    }

    /// Signals the grab loop to exit and wakes it from any park wait.
    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}

impl Drop for X11Recorder {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// When the next grab starts.
struct Pace<'a> {
    /// Before the encoder starts, and while a grab takes longer than two
    /// thirds of a frame: no sooner than this after the last grab began.
    min_gap: Duration,
    /// The encoder's start and the time between its frames, once it starts.
    encoder: &'a OnceLock<(Instant, Duration)>,
    /// The longest recent grab, decaying so one slow grab does not start
    /// grabs early for long.
    grab_time: Duration,
}

impl Pace<'_> {
    /// When to start the grab for the first encoder tick after `previous`
    /// that it can still reach a third of a frame early, and that tick.
    fn next(&self, now: Instant, last: Instant, previous: Option<u32>) -> (Instant, Option<u32>) {
        let fallback = (last + self.min_gap, None);
        let Some(&(origin, interval)) = self.encoder.get() else {
            return fallback;
        };
        let lead = self.grab_time + interval / 3;
        if lead >= interval {
            return fallback;
        }
        let earliest = (now + lead).saturating_duration_since(origin);
        let Ok(tick) = u32::try_from(earliest.as_nanos().div_ceil(interval.as_nanos())) else {
            return fallback;
        };
        let tick = previous.map_or(tick, |previous| tick.max(previous.saturating_add(1)));
        (origin + interval * tick - lead, Some(tick))
    }
}

fn run(
    grabber: &X11OutputGrabber,
    output: u32,
    first: RgbaImage,
    crop: &Mutex<Option<Subrect>>,
    mut pace: Pace<'_>,
    sender: &SyncSender<Frame>,
    stop: &AtomicBool,
) {
    let mut image = Some(first);
    let mut last = Instant::now();
    let mut tick = None;
    while !stop.load(Ordering::Acquire) {
        if let Some(image) = image.take() {
            let frame = Frame::new(image.width(), image.height(), image.into_raw());
            // The receiver takes each frame as it arrives, so the slot is
            // free in practice; when it is not, this frame is skipped
            // rather than blocking a stop.
            if let Err(TrySendError::Disconnected(_)) = sender.try_send(frame) {
                return;
            }
        }
        // Decided once per grab: a late wake still grabs for its tick.
        let (start_at, next_tick) = pace.next(Instant::now(), last, tick);
        loop {
            // Stopping unparks this thread.
            if stop.load(Ordering::Acquire) {
                return;
            }
            let now = Instant::now();
            if now >= start_at {
                break;
            }
            thread::park_timeout(start_at - now);
        }
        tick = next_tick;
        last = Instant::now();
        let subrect = *crop.lock();
        image = grabber
            .grab_subrect_native(output, subrect)
            .map(|(img, _)| img);
        if image.is_some() {
            pace.grab_time = last.elapsed().max(pace.grab_time.mul_f64(0.95));
        } else {
            thread::park_timeout(RETRY);
        }
    }
}
