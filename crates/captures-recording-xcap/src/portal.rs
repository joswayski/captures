//! Portal-consented, CPU-mapped Wayland video. Never connect to an unrestricted
//! PipeWire remote or fall back to another screen capture backend.
use std::{
    io::Cursor,
    os::fd::{FromRawFd, IntoRawFd, OwnedFd},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

use captures_recording::RecordingTarget;
use dbus::{
    Path,
    arg::{PropMap, RefArg, Variant},
    blocking::{Connection, stdintf::org_freedesktop_dbus::Properties},
    message::MatchRule,
};
use image::RgbaImage;
use libspa::buffer::meta::{MetaVideoCrop, MetaVideoTransform};
use parking_lot::Mutex;
use pipewire as pw;
use pw::{
    properties::properties,
    spa::{
        self,
        buffer::{ChunkFlags, DataType},
        param::{
            ParamType,
            format::{MediaSubtype, MediaType},
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{Pod, serialize::PodSerializer},
        utils::{Direction, SpaTypes},
    },
    stream::{StreamFlags, StreamState},
};
use xcap::Frame;

use crate::transform::FrameRect;

const DESKTOP: &str = "org.freedesktop.portal.Desktop";
const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";
const SCREENCAST: &str = "org.freedesktop.portal.ScreenCast";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const CONSENT_TIMEOUT: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(50);
const MAX_FRAME_BYTES: usize = 128 * 1024 * 1024;
const MAX_SPARE: usize = 3;

/// Frame buffers the encoder is done with, while a PipeWire stream runs (`None`
/// otherwise). Reusing them avoids faulting in 33 MB of fresh pages per 4K
/// frame (~2 GB/s churn at 4K/60).
static SPARE: Mutex<Option<Vec<Vec<u8>>>> = Mutex::new(None);

/// Takes back a frame's pixels for the next PipeWire frame while recording.
pub(crate) fn recycle(buffer: Vec<u8>) {
    if let Some(spare) = SPARE.lock().as_mut()
        && spare.len() < MAX_SPARE
    {
        spare.push(buffer);
    }
}

fn frame_buffer(len: usize) -> Vec<u8> {
    let reused = SPARE.lock().as_mut().and_then(Vec::pop);
    reused
        .filter(|buffer| buffer.len() == len)
        .unwrap_or_else(|| vec![0; len])
}

struct SpareGuard;

impl SpareGuard {
    fn activate() -> Self {
        *SPARE.lock() = Some(Vec::with_capacity(MAX_SPARE));
        Self
    }
}

impl Drop for SpareGuard {
    fn drop(&mut self) {
        *SPARE.lock() = None;
    }
}

type Response = (String, Result<(u32, PropMap), String>);

#[derive(Debug, thiserror::Error)]
pub enum PortalVideoError {
    #[error("Desktop recording portal: selection cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

impl From<String> for PortalVideoError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

struct PortalSession {
    connection: Connection,
    owner: String,
    path: Path<'static>,
    responses: Receiver<Response>,
    closed: Receiver<String>,
    deadline: Instant,
}

impl PortalSession {
    fn open(
        source_type: u32,
        show_cursor: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Self, OwnedFd, Stream), PortalVideoError> {
        check_cancel(cancelled)?;
        let deadline = Instant::now() + CONSENT_TIMEOUT;
        let connection = Connection::new_session().map_err(error)?;
        // Activate the desktop's public portal on first use, before pinning its
        // owner. This is not a direct backend or unrestricted PipeWire fallback.
        let _: (u32,) = connection
            .with_proxy(
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                CALL_TIMEOUT,
            )
            .method_call(
                "org.freedesktop.DBus",
                "StartServiceByName",
                (DESKTOP, 0_u32),
            )
            .map_err(error)?;
        check_cancel(cancelled)?;
        let (owner,): (String,) = connection
            .with_proxy(
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                CALL_TIMEOUT,
            )
            .method_call("org.freedesktop.DBus", "GetNameOwner", (DESKTOP,))
            .map_err(error)?;
        // Pin the unique owner for both calls and signals. A restarted portal
        // must not inherit an old session or impersonate its responses.
        let (tx, responses) = mpsc::sync_channel(8);
        let sender = owner.clone();
        connection
            .add_match(
                MatchRule::new_signal(REQUEST, "Response").with_sender(DESKTOP),
                move |_: (), _, message| {
                    if message
                        .sender()
                        .is_some_and(|actual| actual.as_ref() == sender)
                        && let Some(path) = message.path()
                    {
                        let response = message.read2::<u32, PropMap>().map_err(error);
                        let _ = tx.try_send((path.to_string(), response));
                    }
                    true
                },
            )
            .map_err(error)?;
        let (tx, closed) = mpsc::sync_channel(8);
        let sender = owner.clone();
        connection
            .add_match(
                MatchRule::new_signal(SESSION, "Closed").with_sender(DESKTOP),
                move |_: (), _, message| {
                    if message
                        .sender()
                        .is_some_and(|actual| actual.as_ref() == sender)
                        && let Some(path) = message.path()
                    {
                        let _ = tx.try_send(path.to_string());
                    }
                    true
                },
            )
            .map_err(error)?;
        let token = token();
        let sender = connection
            .unique_name()
            .to_string()
            .trim_start_matches(':')
            .replace('.', "_");
        let path = Path::new(format!("{DESKTOP_PATH}/session/{sender}/{token}")).map_err(error)?;
        let mut session = Self {
            connection,
            owner,
            path,
            responses,
            closed,
            deadline,
        };
        let results = session.request("CreateSession", cancelled, |proxy, mut options| {
            options.insert("session_handle_token".into(), value(token));
            proxy.method_call(SCREENCAST, "CreateSession", (options,))
        })?;
        let path = results
            .get("session_handle")
            .and_then(|value| value.0.as_str())
            .ok_or_else(|| error("CreateSession has no session handle"))?;
        if !path.starts_with(&format!("{DESKTOP_PATH}/session/")) {
            return Err(error("CreateSession returned an invalid session handle").into());
        }
        session.path = Path::new(path.to_owned()).map_err(error)?;
        check_cancel(cancelled)?;
        let proxy = session
            .connection
            .with_proxy(&session.owner, DESKTOP_PATH, CALL_TIMEOUT);
        let version: u32 = proxy.get(SCREENCAST, "version").map_err(error)?;
        let sources: u32 = proxy
            .get(SCREENCAST, "AvailableSourceTypes")
            .map_err(error)?;
        if sources & source_type == 0 {
            let name = if source_type == 1 {
                "display"
            } else {
                "window"
            };
            return Err(error(format!("the portal cannot share a {name}")).into());
        }
        // Window streams must identify their source type, introduced in v3.
        // Do not publish a display stream under a promised window target.
        if source_type == 2 && version < 3 {
            return Err(
                error("window recording requires ScreenCast portal version 3 or later").into(),
            );
        }
        let cursor_mode = if show_cursor { 2_u32 } else { 1_u32 };
        if version >= 2 {
            let modes: u32 = proxy
                .get(SCREENCAST, "AvailableCursorModes")
                .map_err(error)?;
            if modes & cursor_mode == 0 {
                return Err(error("the portal does not support the requested cursor mode").into());
            }
        } else if show_cursor {
            return Err(error("this portal cannot embed the cursor").into());
        }
        let path = session.path.clone();
        session.request("SelectSources", cancelled, |proxy, mut options| {
            options.insert("types".into(), value(source_type));
            options.insert("multiple".into(), value(false));
            if version >= 2 {
                options.insert("cursor_mode".into(), value(cursor_mode));
            }
            // No restore token or persistent permission. Every new session asks
            // the portal; cancellation/denial ends this acquisition.
            proxy.method_call(SCREENCAST, "SelectSources", (path, options))
        })?;
        let path = session.path.clone();
        let results = session.request("Start", cancelled, |proxy, options| {
            proxy.method_call(SCREENCAST, "Start", (path, "", options))
        })?;
        let stream = selected_stream(&results, source_type)?;
        check_cancel(cancelled)?;
        let (fd,): (dbus::arg::OwnedFd,) = session
            .connection
            .with_proxy(&session.owner, DESKTOP_PATH, CALL_TIMEOUT)
            .method_call(
                SCREENCAST,
                "OpenPipeWireRemote",
                (session.path.clone(), PropMap::new()),
            )
            .map_err(error)?;
        // D-Bus 0.9 transfers this descriptor through IntoRawFd, suppressing its
        // destructor. Exactly one std OwnedFd now owns that same valid FD.
        let fd = unsafe { OwnedFd::from_raw_fd(fd.into_raw_fd()) };
        check_cancel(cancelled)?;
        Ok((session, fd, stream))
    }

    fn request(
        &self,
        method: &str,
        cancelled: &dyn Fn() -> bool,
        call: impl FnOnce(
            dbus::blocking::Proxy<'_, &Connection>,
            PropMap,
        ) -> Result<(Path<'static>,), dbus::Error>,
    ) -> Result<PropMap, PortalVideoError> {
        self.pending(cancelled)?;
        let token = token();
        let sender = self
            .connection
            .unique_name()
            .to_string()
            .trim_start_matches(':')
            .replace('.', "_");
        let expected = format!("{DESKTOP_PATH}/request/{sender}/{token}");
        let options = [("handle_token".into(), value(token))].into();
        let timeout = self
            .deadline
            .saturating_duration_since(Instant::now())
            .min(CALL_TIMEOUT);
        let handle = match call(
            self.connection
                .with_proxy(&self.owner, DESKTOP_PATH, timeout),
            options,
        ) {
            Ok((path,)) => path,
            Err(problem) => {
                self.close_request(&expected);
                return Err(error(format!("{method}: {problem}")).into());
            }
        };
        let result = (|| {
            loop {
                self.pending(cancelled)?;
                for (path, result) in self.responses.try_iter() {
                    if path == handle.as_ref() {
                        let (status, results) = result?;
                        return match status {
                            0 => Ok(results),
                            1 => Err(PortalVideoError::Cancelled),
                            _ => Err(error(format!("{method} was denied or failed")).into()),
                        };
                    }
                }
                self.connection
                    .process(POLL.min(self.deadline.saturating_duration_since(Instant::now())))
                    .map_err(error)?;
            }
        })();
        if result.is_err() {
            self.close_request(&handle);
        }
        result
    }

    fn pending(&self, cancelled: &dyn Fn() -> bool) -> Result<(), PortalVideoError> {
        check_cancel(cancelled)?;
        if Instant::now() >= self.deadline {
            return Err(error("timed out waiting for consent").into());
        }
        if self
            .closed
            .try_iter()
            .any(|path| path == self.path.as_ref())
        {
            return Err(error("the screen cast session was closed").into());
        }
        Ok(())
    }

    fn close_request(&self, path: &str) {
        let _: Result<(), _> = self
            .connection
            .with_proxy(&self.owner, path, Duration::from_secs(1))
            .method_call(REQUEST, "Close", ());
    }
}

impl Drop for PortalSession {
    fn drop(&mut self) {
        let _: Result<(), _> = self
            .connection
            .with_proxy(&self.owner, &self.path, Duration::from_secs(1))
            .method_call(SESSION, "Close", ());
    }
}

fn value(item: impl RefArg + 'static) -> Variant<Box<dyn RefArg>> {
    Variant(Box::new(item))
}
fn token() -> String {
    format!("captures_{}", uuid::Uuid::new_v4().simple())
}
fn error(item: impl std::fmt::Display) -> String {
    format!("Desktop recording portal: {item}")
}
fn check_cancel(cancelled: &dyn Fn() -> bool) -> Result<(), PortalVideoError> {
    if cancelled() {
        Err(PortalVideoError::Cancelled)
    } else {
        Ok(())
    }
}

struct Stream {
    node: u32,
    serial: Option<u64>,
}

fn selected_stream(results: &PropMap, source_type: u32) -> Result<Stream, String> {
    let mut streams = results
        .get("streams")
        .and_then(|value| value.0.as_iter())
        .ok_or_else(|| error("Start has no streams"))?;
    let first = streams
        .next()
        .ok_or_else(|| error("Start returned no stream"))?;
    if streams.next().is_some() {
        return Err(error("Start returned more than one stream"));
    }
    let mut fields = first
        .as_iter()
        .ok_or_else(|| error("invalid stream tuple"))?;
    let node = fields
        .next()
        .and_then(RefArg::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|node| *node != u32::MAX)
        .ok_or_else(|| error("invalid stream node"))?;
    let properties = fields
        .next()
        .and_then(RefArg::as_iter)
        .ok_or_else(|| error("invalid stream properties"))?;
    if fields.next().is_some() {
        return Err(error("invalid stream tuple"));
    }
    let mut properties = properties;
    let mut serial = None;
    let mut source_matched = false;
    while let Some(name) = properties.next() {
        let item = properties
            .next()
            .ok_or_else(|| error("invalid stream property"))?;
        let value = item
            .as_iter()
            .and_then(|mut values| values.next())
            .unwrap_or(item);
        match name.as_str() {
            Some("pipewire-serial") => {
                serial = Some(
                    value
                        .as_u64()
                        .filter(|serial| *serial != 0)
                        .ok_or_else(|| error("invalid stream serial"))?,
                );
            }
            Some("source_type") => {
                if value.as_u64() != Some(u64::from(source_type)) {
                    return Err(error(
                        "the selected source does not match the requested recording target",
                    ));
                }
                source_matched = true;
            }
            _ => {}
        }
    }
    if source_type == 2 && !source_matched {
        return Err(error(
            "the portal did not identify the selected window source",
        ));
    }
    Ok(Stream { node, serial })
}

/// A bounded, portal-granted video source. Dropping it stops its worker, releases
/// the PipeWire connection and closes the portal session. Call on a worker.
pub struct PortalVideoSource {
    control: pw::channel::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
    warning: Arc<Mutex<Option<String>>>,
    dropped: Arc<AtomicU64>,
    region: Arc<Mutex<Option<SelectedRegion>>>,
    bgra: Arc<AtomicBool>,
}

/// A Region chosen on frames of `(width, height)`, in their pixels.
#[derive(Clone, Copy)]
struct SelectedRegion {
    width: u32,
    height: u32,
    rect: FrameRect,
}

impl PortalVideoSource {
    pub fn start(
        target: &RecordingTarget,
        show_cursor: bool,
        frame_rate: u16,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Self, Receiver<Frame>), PortalVideoError> {
        Self::start_inner(target, show_cursor, frame_rate, false, cancelled)
    }

    /// Start a portal recording stream that keeps native PipeWire `BGRx`/`BGRA`
    /// byte order (and skips `RGBx` alpha-fill) so the video encoder can convert
    /// BGRA directly to I420/NV12 without a per-frame 4K swizzle pass.
    pub(crate) fn start_recording(
        target: &RecordingTarget,
        show_cursor: bool,
        frame_rate: u16,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Self, Receiver<Frame>), PortalVideoError> {
        Self::start_inner(target, show_cursor, frame_rate, true, cancelled)
    }

    fn start_inner(
        target: &RecordingTarget,
        show_cursor: bool,
        frame_rate: u16,
        preserve_bgra: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Self, Receiver<Frame>), PortalVideoError> {
        let source_type = match target {
            // A Region is cropped from a display stream after selection.
            RecordingTarget::PortalDisplay | RecordingTarget::PortalRegion { .. } => 1,
            RecordingTarget::PortalWindow => 2,
            _ => return Err(error("recording target is not a portal source").into()),
        };
        if !(1..=captures_video::MAX_FRAME_RATE).contains(&frame_rate) {
            return Err(error("invalid video frame rate").into());
        }
        let (session, fd, stream) = PortalSession::open(source_type, show_cursor, cancelled)?;
        let (control, commands) = pw::channel::channel();
        let (tx, frames) = mpsc::sync_channel(1);
        let warning = Arc::new(Mutex::new(None));
        let dropped = Arc::new(AtomicU64::new(0));
        let region = Arc::new(Mutex::new(None));
        let bgra = Arc::new(AtomicBool::new(false));
        let thread_warning = warning.clone();
        let thread_dropped = dropped.clone();
        let thread_region = region.clone();
        let thread_bgra = bgra.clone();
        let worker = thread::Builder::new()
            .name("captures-portal-video".into())
            .spawn(move || {
                if let Err(problem) = video_loop(
                    session,
                    fd,
                    stream,
                    frame_rate,
                    preserve_bgra,
                    commands,
                    tx,
                    thread_warning.clone(),
                    thread_dropped,
                    thread_region,
                    thread_bgra,
                ) {
                    *thread_warning.lock() = Some(problem);
                }
            })
            .map_err(error)?;
        Ok((
            Self {
                control,
                worker: Some(worker),
                warning,
                dropped,
                region,
                bgra,
            },
            frames,
        ))
    }

    /// Whether delivered recording frames are in native BGRA/BGRx byte order.
    pub(crate) fn is_bgra(&self) -> bool {
        self.bgra.load(Ordering::Acquire)
    }

    /// Deliver only `rect` of frames that are `width` x `height`, the
    /// selected Region, instead of the whole display: a small Region of a
    /// 4K display then converts and passes on a fraction of each frame.
    /// Rotated frames and frames of another size still arrive whole.
    pub(crate) fn crop_to(&self, width: u32, height: u32, rect: FrameRect) {
        *self.region.lock() = Some(SelectedRegion {
            width,
            height,
            rect,
        });
    }

    pub fn warning(&self) -> Option<String> {
        self.warning.lock().clone()
    }
    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Acquire one window-only grant and CPU-mapped frame on a worker. Consent
    /// is bounded by CONSENT_TIMEOUT; the first frame has a five-second limit.
    /// Stop/join and close the session before returning any accepted pixels.
    pub fn window_screenshot(
        show_cursor: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<RgbaImage>, PortalVideoError> {
        let (mut source, frames) =
            match Self::start(&RecordingTarget::PortalWindow, show_cursor, 30, cancelled) {
                Ok(source) => source,
                Err(PortalVideoError::Cancelled) => return Ok(None),
                Err(problem) => return Err(problem),
            };
        let deadline = Instant::now() + Duration::from_secs(5);
        let result = loop {
            if cancelled() {
                break Ok(None);
            }
            if let Some(problem) = source.warning() {
                break Err(PortalVideoError::Failed(problem));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break Err(error("timed out waiting for a window screenshot frame").into());
            }
            match frames.recv_timeout(POLL.min(remaining)) {
                Ok(frame) => {
                    break RgbaImage::from_raw(frame.width, frame.height, frame.raw)
                        .map(Some)
                        .ok_or_else(|| error("invalid window screenshot frame").into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(source
                        .warning()
                        .unwrap_or_else(|| error("the window screenshot stream ended"))
                        .into());
                }
            }
        };
        source.finish()?;
        // Include errors reported during disconnect/join, and cancellation that
        // raced the accepted frame or session close. Never publish either.
        if cancelled() {
            return Ok(None);
        }
        let image = result?;
        if let Some(problem) = source.warning() {
            return Err(problem.into());
        }
        Ok(image)
    }

    pub fn stop(mut self) -> Result<(), String> {
        self.finish()
    }

    pub(crate) fn finish(&mut self) -> Result<(), String> {
        let _ = self.control.send(());
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| error("video worker panicked"))?;
        }
        Ok(())
    }
}

impl Drop for PortalVideoSource {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

struct VideoData {
    format: Option<(VideoFormat, u32, u32)>,
    frames: SyncSender<Frame>,
    dropped: Arc<AtomicU64>,
    warning: Arc<Mutex<Option<String>>>,
    region: Arc<Mutex<Option<SelectedRegion>>>,
    preserve_bgra: bool,
    bgra: Arc<AtomicBool>,
}

#[allow(clippy::too_many_arguments)]
fn video_loop(
    session: PortalSession,
    fd: OwnedFd,
    selected: Stream,
    frame_rate: u16,
    preserve_bgra: bool,
    control: pw::channel::Receiver<()>,
    frames: SyncSender<Frame>,
    warning: Arc<Mutex<Option<String>>>,
    dropped: Arc<AtomicU64>,
    region: Arc<Mutex<Option<SelectedRegion>>>,
    bgra: Arc<AtomicBool>,
) -> Result<(), String> {
    crate::init_pipewire();
    let main_loop = pw::main_loop::MainLoopRc::new(None).map_err(error)?;
    let context = pw::context::ContextRc::new(&main_loop, None).map_err(error)?;
    let core = context.connect_fd_rc(fd, None).map_err(error)?;
    let mut properties = properties! {
        *pw::keys::MEDIA_TYPE => "Video",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Screen",
    };
    if let Some(serial) = selected.serial {
        // Portal v6 serials cannot be reused after node destruction. Older
        // portals are confined to their granted remote and use the returned ID.
        properties.insert("target.object", serial.to_string());
    }
    let stream =
        pw::stream::StreamRc::new(core, "Captures portal video", properties).map_err(error)?;
    let quit = main_loop.clone();
    let _control = control.attach(main_loop.loop_(), move |_| quit.quit());
    let quit = main_loop.clone();
    let session_warning = warning.clone();
    let _session_poll = main_loop.loop_().add_timer(move |_| {
        let problem = session
            .connection
            .process(Duration::ZERO)
            .err()
            .map(error)
            .or_else(|| {
                session
                    .closed
                    .try_iter()
                    .any(|path| path == session.path.as_ref())
                    .then(|| error("the portal ended the recording session"))
            });
        if let Some(problem) = problem {
            *session_warning.lock() = Some(problem);
            quit.quit();
        }
    });
    _session_poll
        .update_timer(Some(POLL), Some(POLL))
        .into_result()
        .map_err(error)?;
    let quit = main_loop.clone();
    let state_warning = warning.clone();
    let format_quit = main_loop.clone();
    let process_quit = main_loop.clone();
    // MAP_BUFFERS requests mapping, not a memory-type restriction. Complete
    // Format negotiation with our actual CPU-only contract before allocation.
    let buffer_values = PodSerializer::serialize(
        Cursor::new(Vec::new()),
        &spa::pod::Value::Object(spa::pod::Object {
            type_: SpaTypes::ObjectParamBuffers.as_raw(),
            id: ParamType::Buffers.as_raw(),
            properties: vec![spa::pod::Property::new(
                spa::sys::SPA_PARAM_BUFFERS_dataType,
                spa::pod::Value::Choice(spa::pod::ChoiceValue::Int(spa::utils::Choice(
                    spa::utils::ChoiceFlags::empty(),
                    spa::utils::ChoiceEnum::Flags {
                        default: (1 << DataType::MemPtr.as_raw()) | (1 << DataType::MemFd.as_raw()),
                        flags: vec![],
                    },
                ))),
            )],
        }),
    )
    .map_err(error)?
    .0
    .into_inner();
    let _listener = stream
        .add_local_listener_with_user_data(VideoData {
            format: None,
            frames,
            dropped,
            warning,
            region,
            preserve_bgra,
            bgra,
        })
        .state_changed(move |_, data, _, state| {
            if let StreamState::Error(problem) = state {
                *state_warning.lock() = Some(error(problem));
                quit.quit();
            } else if matches!(state, StreamState::Unconnected) && data.format.is_some() {
                *state_warning.lock() = Some(error("the granted video stream disconnected"));
                quit.quit();
            }
        })
        .param_changed(move |stream, data, id, param| {
            if id != ParamType::Format.as_raw() {
                return;
            }
            let Some(param) = param else {
                return;
            };
            let parsed = (|| {
                let (media, subtype) =
                    spa::param::format_utils::parse_format(param).map_err(error)?;
                if media != MediaType::Video || subtype != MediaSubtype::Raw {
                    return Err(error("video is not raw RGB"));
                }
                let mut info = VideoInfoRaw::new();
                info.parse(param).map_err(error)?;
                validate_format(info.format(), info.size().width, info.size().height)?;
                if data.format.is_some_and(|previous| {
                    previous != (info.format(), info.size().width, info.size().height)
                }) {
                    return Err(error("video format changed during recording"));
                }
                let buffers = Pod::from_bytes(&buffer_values)
                    .ok_or_else(|| error("invalid video buffer parameters"))?;
                stream.update_params(&mut [buffers]).map_err(error)?;
                Ok((info.format(), info.size().width, info.size().height))
            })();
            match parsed {
                Ok(format) => {
                    data.bgra.store(
                        data.preserve_bgra
                            && matches!(format.0, VideoFormat::BGRx | VideoFormat::BGRA),
                        Ordering::Release,
                    );
                    data.format = Some(format);
                }
                Err(problem) => {
                    *data.warning.lock() = Some(problem);
                    format_quit.quit();
                }
            }
        })
        .process(move |stream, data| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let Some((format, width, height)) = data.format else {
                return;
            };
            let decoded = (|| {
                // Read each buffer: a 180° change need not renegotiate dimensions.
                // Like OBS, absent metadata preserves already-normalized producers.
                let transform = buffer
                    .find_meta::<MetaVideoTransform>()
                    .map(|meta| meta.transform().as_raw())
                    .unwrap_or(0);
                let crop = buffer.find_meta::<MetaVideoCrop>().and_then(|meta| {
                    let region = meta.meta_region();
                    let position = region.position();
                    let size = region.size();
                    region
                        .is_valid()
                        .then_some((position.x, position.y, size.width, size.height))
                });
                let planes = buffer.datas_mut();
                if planes.len() != 1 {
                    return Err(error("video is not a single CPU-mapped plane"));
                }
                let plane = &mut planes[0];
                if !matches!(plane.type_(), DataType::MemPtr | DataType::MemFd) {
                    return Err(error(format!(
                        "video buffer type {:?} is not CPU-mapped; only MemPtr/MemFd are supported",
                        plane.type_()
                    )));
                }
                if plane.chunk().flags().contains(ChunkFlags::CORRUPTED) {
                    return Err(error("corrupted video frame"));
                }
                let offset = plane.chunk().offset() as usize;
                let size = plane.chunk().size() as usize;
                let stride = plane.chunk().stride();
                if size == 0 {
                    return Ok(None);
                } // Empty buffers do not contain a frame.
                let bytes = plane
                    .data()
                    .ok_or_else(|| error("video buffer has no CPU mapping"))?;
                let crop = region_crop(crop, width, height, transform, *data.region.lock());
                let frame = decode_frame_cropped_with_order(
                    bytes,
                    format,
                    width,
                    height,
                    offset,
                    size,
                    stride,
                    crop,
                    data.preserve_bgra,
                )?;
                orient_frame(frame, transform).map(Some)
            })();
            match decoded {
                Ok(Some(frame)) => match data.frames.try_send(Frame {
                    width: frame.width(),
                    height: frame.height(),
                    raw: frame.into_raw(),
                }) {
                    Ok(()) => {}
                    Err(TrySendError::Full(dropped)) => {
                        recycle(dropped.raw);
                        data.dropped.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(TrySendError::Disconnected(dropped)) => {
                        recycle(dropped.raw);
                        process_quit.quit();
                    }
                },
                Ok(None) => {}
                Err(problem) => {
                    *data.warning.lock() = Some(problem);
                    process_quit.quit();
                }
            }
        })
        .register()
        .map_err(error)?;
    let values: Vec<u8> = PodSerializer::serialize(
        Cursor::new(Vec::new()),
        &spa::pod::Value::Object(spa::pod::Object {
            type_: SpaTypes::ObjectParamFormat.as_raw(),
            id: ParamType::EnumFormat.as_raw(),
            properties: vec![
                spa::pod::Property::new(
                    spa::param::format::FormatProperties::MediaType.as_raw(),
                    spa::pod::Value::Id(spa::utils::Id(MediaType::Video.as_raw())),
                ),
                spa::pod::Property::new(
                    spa::param::format::FormatProperties::MediaSubtype.as_raw(),
                    spa::pod::Value::Id(spa::utils::Id(MediaSubtype::Raw.as_raw())),
                ),
                spa::pod::Property::new(
                    spa::param::format::FormatProperties::VideoFormat.as_raw(),
                    spa::pod::Value::Choice(spa::pod::ChoiceValue::Id(spa::utils::Choice(
                        spa::utils::ChoiceFlags::empty(),
                        spa::utils::ChoiceEnum::Enum {
                            default: spa::utils::Id(VideoFormat::BGRx.as_raw()),
                            alternatives: [
                                VideoFormat::BGRx,
                                VideoFormat::RGBx,
                                VideoFormat::BGRA,
                                VideoFormat::RGBA,
                            ]
                            .map(|format| spa::utils::Id(format.as_raw()))
                            .to_vec(),
                        },
                    ))),
                ),
                spa::pod::Property::new(
                    spa::param::format::FormatProperties::VideoSize.as_raw(),
                    spa::pod::Value::Choice(spa::pod::ChoiceValue::Rectangle(spa::utils::Choice(
                        spa::utils::ChoiceFlags::empty(),
                        spa::utils::ChoiceEnum::Range {
                            default: spa::utils::Rectangle {
                                width: 1920,
                                height: 1080,
                            },
                            min: spa::utils::Rectangle {
                                width: 1,
                                height: 1,
                            },
                            max: spa::utils::Rectangle {
                                width: 16384,
                                height: 16384,
                            },
                        },
                    ))),
                ),
                spa::pod::Property::new(
                    spa::param::format::FormatProperties::VideoFramerate.as_raw(),
                    spa::pod::Value::Choice(spa::pod::ChoiceValue::Fraction(spa::utils::Choice(
                        spa::utils::ChoiceFlags::empty(),
                        spa::utils::ChoiceEnum::Range {
                            default: spa::utils::Fraction {
                                num: u32::from(frame_rate),
                                denom: 1,
                            },
                            min: spa::utils::Fraction { num: 0, denom: 1 },
                            max: spa::utils::Fraction {
                                num: u32::from(frame_rate),
                                denom: 1,
                            },
                        },
                    ))),
                ),
            ],
        }),
    )
    .map_err(error)?
    .0
    .into_inner();
    let mut metadata = Vec::new();
    for (type_, size) in [
        (
            spa::sys::SPA_META_VideoTransform,
            std::mem::size_of::<spa::sys::spa_meta_videotransform>(),
        ),
        (
            spa::sys::SPA_META_VideoCrop,
            std::mem::size_of::<spa::sys::spa_meta_region>(),
        ),
    ] {
        let bytes = PodSerializer::serialize(
            Cursor::new(Vec::new()),
            &spa::pod::Value::Object(spa::pod::Object {
                type_: SpaTypes::ObjectParamMeta.as_raw(),
                id: ParamType::Meta.as_raw(),
                properties: vec![
                    spa::pod::Property::new(
                        spa::sys::SPA_PARAM_META_type,
                        spa::pod::Value::Id(spa::utils::Id(type_)),
                    ),
                    spa::pod::Property::new(
                        spa::sys::SPA_PARAM_META_size,
                        spa::pod::Value::Int(size as i32),
                    ),
                ],
            }),
        )
        .map_err(error)?
        .0
        .into_inner();
        metadata.push(bytes);
    }
    let mut params =
        vec![Pod::from_bytes(&values).ok_or_else(|| error("invalid video format parameters"))?];
    for bytes in &metadata {
        params.push(
            Pod::from_bytes(bytes).ok_or_else(|| error("invalid video metadata parameters"))?,
        );
    }
    stream
        .connect(
            Direction::Input,
            selected.serial.is_none().then_some(selected.node),
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::DONT_RECONNECT,
            &mut params,
        )
        .map_err(error)?;
    let _spare = SpareGuard::activate();
    main_loop.run();
    // A local stop deliberately transitions to Unconnected. Remove callbacks
    // first so cleanup cannot replace a healthy stream's outcome with failure.
    drop(_listener);
    stream.disconnect().map_err(error)?;
    Ok(())
}

fn validate_format(format: VideoFormat, width: u32, height: u32) -> Result<usize, String> {
    if !matches!(
        format,
        VideoFormat::RGBA | VideoFormat::BGRA | VideoFormat::RGBx | VideoFormat::BGRx
    ) {
        return Err(error("unsupported raw video format"));
    }
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return Err(error("invalid video dimensions"));
    }
    let size = (width as usize)
        .checked_mul(height as usize)
        .and_then(|size| size.checked_mul(4))
        .filter(|size| *size <= MAX_FRAME_BYTES)
        .ok_or_else(|| error("video frame exceeds its size limit"))?;
    Ok(size)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn decode_frame(
    bytes: &[u8],
    format: VideoFormat,
    width: u32,
    height: u32,
    offset: usize,
    size: usize,
    stride: i32,
) -> Result<RgbaImage, String> {
    decode_frame_cropped(bytes, format, width, height, offset, size, stride, None)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn decode_frame_cropped(
    bytes: &[u8],
    format: VideoFormat,
    width: u32,
    height: u32,
    offset: usize,
    size: usize,
    stride: i32,
    crop: Option<(i32, i32, u32, u32)>,
) -> Result<RgbaImage, String> {
    decode_frame_cropped_with_order(
        bytes, format, width, height, offset, size, stride, crop, false,
    )
}

#[allow(clippy::too_many_arguments)]
fn decode_frame_cropped_with_order(
    bytes: &[u8],
    format: VideoFormat,
    width: u32,
    height: u32,
    offset: usize,
    size: usize,
    stride: i32,
    crop: Option<(i32, i32, u32, u32)>,
    preserve_bgra: bool,
) -> Result<RgbaImage, String> {
    let _full_length = validate_format(format, width, height)?;
    let stride =
        usize::try_from(stride).map_err(|_| error("negative video stride is unsupported"))?;
    let row_bytes = width as usize * 4;
    let required = (height as usize - 1)
        .checked_mul(stride)
        .and_then(|size| size.checked_add(row_bytes))
        .ok_or_else(|| error("video row geometry overflow"))?;
    let end = offset
        .checked_add(size)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| error("video chunk escapes its mapping"))?;
    if stride < row_bytes || required > size {
        return Err(error("truncated video rows"));
    }
    // VideoCrop uses raw buffer coordinates, before VideoTransform. Applying it
    // here avoids allocating and swizzling pixels that would be discarded.
    let (crop_x, crop_y, out_width, out_height) = if let Some((x, y, cw, ch)) = crop {
        let x = u32::try_from(x).map_err(|_| error("negative video crop position"))?;
        let y = u32::try_from(y).map_err(|_| error("negative video crop position"))?;
        if x.checked_add(cw).is_none_or(|end| end > width)
            || y.checked_add(ch).is_none_or(|end| end > height)
        {
            return Err(error("video crop escapes its frame"));
        }
        (x as usize, y as usize, cw, ch)
    } else {
        (0, 0, width, height)
    };
    let out_row_bytes = out_width as usize * 4;
    let out_length = out_row_bytes * out_height as usize;
    let mut output = frame_buffer(out_length);
    let source = &bytes[offset..end];
    let x_offset = crop_x * 4;
    if format == VideoFormat::RGBA || preserve_bgra {
        if crop_x == 0 && crop_y == 0 && stride == out_row_bytes {
            output.copy_from_slice(&source[..out_length]);
        } else {
            for (row, output_row) in output.chunks_exact_mut(out_row_bytes).enumerate() {
                let start = (crop_y + row) * stride + x_offset;
                output_row.copy_from_slice(&source[start..start + out_row_bytes]);
            }
        }
    } else if format == VideoFormat::RGBx {
        for (row, output_row) in output.chunks_exact_mut(out_row_bytes).enumerate() {
            let start = (crop_y + row) * stride + x_offset;
            let input = &source[start..start + out_row_bytes];
            let (src_pixels, _) = input.as_chunks::<4>();
            let (dst_pixels, _) = output_row.as_chunks_mut::<4>();
            for (dst, src) in dst_pixels.iter_mut().zip(src_pixels) {
                let px = u32::from_le_bytes(*src) | 0xff00_0000;
                *dst = px.to_le_bytes();
            }
        }
    } else if format == VideoFormat::BGRx {
        for (row, output_row) in output.chunks_exact_mut(out_row_bytes).enumerate() {
            let start = (crop_y + row) * stride + x_offset;
            let input = &source[start..start + out_row_bytes];
            let (src_pixels, _) = input.as_chunks::<4>();
            let (dst_pixels, _) = output_row.as_chunks_mut::<4>();
            for (dst, src) in dst_pixels.iter_mut().zip(src_pixels) {
                let px = u32::from_le_bytes(*src);
                let swizzled =
                    ((px & 0x00ff_00ff).rotate_left(16) | (px & 0xff00_ff00)) | 0xff00_0000;
                *dst = swizzled.to_le_bytes();
            }
        }
    } else {
        // BGRA
        for (row, output_row) in output.chunks_exact_mut(out_row_bytes).enumerate() {
            let start = (crop_y + row) * stride + x_offset;
            let input = &source[start..start + out_row_bytes];
            let (src_pixels, _) = input.as_chunks::<4>();
            let (dst_pixels, _) = output_row.as_chunks_mut::<4>();
            for (dst, src) in dst_pixels.iter_mut().zip(src_pixels) {
                let px = u32::from_le_bytes(*src);
                let swizzled = (px & 0x00ff_00ff).rotate_left(16) | (px & 0xff00_ff00);
                *dst = swizzled.to_le_bytes();
            }
        }
    }
    RgbaImage::from_raw(out_width, out_height, output)
        .ok_or_else(|| error("invalid decoded video frame"))
}

/// The buffer area to decode: the compositor's `crop` (else the whole
/// `width` x `height` buffer), narrowed to the selected `region` when the
/// frame is unrotated and has the size the Region was chosen on. Otherwise
/// the frame is decoded whole and the encoder crops it.
fn region_crop(
    crop: Option<(i32, i32, u32, u32)>,
    width: u32,
    height: u32,
    transform: u32,
    region: Option<SelectedRegion>,
) -> Option<(i32, i32, u32, u32)> {
    let (x, y, frame_width, frame_height) = crop.unwrap_or((0, 0, width, height));
    let Some(region) = region.filter(|region| {
        transform == 0 && (region.width, region.height) == (frame_width, frame_height)
    }) else {
        return crop;
    };
    let rect = region.rect;
    let offset = |origin: i32, by: u32| i32::try_from(by).ok()?.checked_add(origin);
    match (offset(x, rect.x), offset(y, rect.y)) {
        (Some(x), Some(y)) => Some((x, y, rect.width, rect.height)),
        _ => crop,
    }
}

fn rotate_pooled_frame(frame: RgbaImage, clockwise_90: bool) -> RgbaImage {
    const TILE: usize = 32;
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    let out_w = height;
    let out_h = width;
    let src_raw = frame.into_raw();
    let mut dst_raw = frame_buffer(out_w * out_h * 4);
    let src_stride = width * 4;
    let dst_stride = out_w * 4;
    for tile_y in (0..out_h).step_by(TILE) {
        let y_end = (tile_y + TILE).min(out_h);
        for tile_x in (0..out_w).step_by(TILE) {
            let x_end = (tile_x + TILE).min(out_w);
            for y in tile_y..y_end {
                let dst_row = y * dst_stride;
                for x in tile_x..x_end {
                    let (sx, sy) = if clockwise_90 {
                        (y, height - 1 - x)
                    } else {
                        (width - 1 - y, x)
                    };
                    let s = sy * src_stride + sx * 4;
                    let d = dst_row + x * 4;
                    dst_raw[d..d + 4].copy_from_slice(&src_raw[s..s + 4]);
                }
            }
        }
    }
    recycle(src_raw);
    RgbaImage::from_raw(out_w as u32, out_h as u32, dst_raw)
        .expect("exact rotated portal frame dimensions")
}

fn orient_frame(mut frame: RgbaImage, transform: u32) -> Result<RgbaImage, String> {
    // Undo the transform applied to the raw buffer before publishing its pixels.
    // Reflected rotations are self-inverse; plain rotations reverse direction.
    if transform > 7 {
        return Err(error("unsupported video orientation"));
    }
    if transform >= 4 {
        image::imageops::flip_horizontal_in_place(&mut frame);
    }
    match transform % 4 {
        0 => Ok(frame),
        1 if transform < 4 => Ok(rotate_pooled_frame(frame, true)),
        1 => Ok(rotate_pooled_frame(frame, false)),
        2 => {
            image::imageops::rotate180_in_place(&mut frame);
            Ok(frame)
        }
        3 if transform < 4 => Ok(rotate_pooled_frame(frame, false)),
        _ => Ok(rotate_pooled_frame(frame, true)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_window_screenshot_returns_no_pixels_without_a_desktop() {
        for show_cursor in [false, true] {
            assert!(
                PortalVideoSource::window_screenshot(show_cursor, &|| true)
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn padded_offset_rows_keep_channel_order_alpha_and_dimensions() {
        let bytes = [
            90, 91, 92, 3, 17, 201, 19, 8, 51, 111, 23, 99, 98, 97, 96, 41, 61, 81, 27, 53, 73, 93,
            31, 89,
        ];
        for format in [
            VideoFormat::BGRA,
            VideoFormat::BGRx,
            VideoFormat::RGBA,
            VideoFormat::RGBx,
        ] {
            let image = decode_frame(&bytes, format, 2, 2, 3, 20, 12).unwrap();
            assert_eq!(image.dimensions(), (2, 2));
            let expected = match format {
                VideoFormat::BGRA => vec![
                    201, 17, 3, 19, 111, 51, 8, 23, 81, 61, 41, 27, 93, 73, 53, 31,
                ],
                VideoFormat::BGRx => vec![
                    201, 17, 3, 255, 111, 51, 8, 255, 81, 61, 41, 255, 93, 73, 53, 255,
                ],
                VideoFormat::RGBA => vec![
                    3, 17, 201, 19, 8, 51, 111, 23, 41, 61, 81, 27, 53, 73, 93, 31,
                ],
                _ => vec![
                    3, 17, 201, 255, 8, 51, 111, 255, 41, 61, 81, 255, 53, 73, 93, 255,
                ],
            };
            assert_eq!(image.into_raw(), expected);
        }
    }

    #[test]
    fn invalid_geometry_never_interprets_padding_or_unmapped_bytes_as_pixels() {
        for (offset, size, stride) in [
            (3, 19, 12),
            (3, 22, 12),
            (usize::MAX, 20, 12),
            (3, 20, 7),
            (3, 20, -12),
        ] {
            assert!(decode_frame(&[0; 24], VideoFormat::BGRx, 2, 2, offset, size, stride).is_err());
        }
        assert!(validate_format(VideoFormat::RGB, 2, 2).is_err());
        assert!(validate_format(VideoFormat::RGBA, 0, 2).is_err());
        assert!(validate_format(VideoFormat::RGBA, 16384, 16384).is_err());
    }

    #[test]
    fn selected_stream_preserves_target_type_and_rejects_ambiguous_windows() {
        let results = |streams: Vec<(u32, PropMap)>| [("streams".into(), value(streams))].into();
        assert!(selected_stream(&results(vec![]), 1).is_err());
        assert!(
            selected_stream(
                &results(vec![(13, PropMap::new()), (37, PropMap::new())]),
                1
            )
            .is_err()
        );
        assert!(selected_stream(&results(vec![(u32::MAX, PropMap::new())]), 1).is_err());
        // Older display-only portals omit source_type; window grants cannot.
        assert!(selected_stream(&results(vec![(13, PropMap::new())]), 1).is_ok());
        assert!(selected_stream(&results(vec![(13, PropMap::new())]), 2).is_err());
        for returned in [1_u32, 2, 4] {
            for requested in [1, 2] {
                let properties = [
                    ("source_type".into(), value(returned)),
                    ("pipewire-serial".into(), value(987654321_u64)),
                ]
                .into();
                let stream = selected_stream(&results(vec![(37, properties)]), requested);
                if returned == requested {
                    let stream = stream.unwrap();
                    assert_eq!(stream.node, 37);
                    assert_eq!(stream.serial, Some(987654321));
                } else {
                    assert!(
                        stream.is_err(),
                        "requested {requested}, returned {returned}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_selected_region_decodes_only_its_pixels_of_unrotated_frames() {
        let (width, height, stride, offset) = (12_u32, 9_u32, 52_i32, 4_usize);
        let raw: Vec<u8> = (0..offset + stride as usize * height as usize)
            .map(|index| (index * 7 % 251) as u8)
            .collect();
        let size = stride as usize * height as usize;
        let decode = |crop| {
            decode_frame_cropped(
                &raw,
                VideoFormat::BGRx,
                width,
                height,
                offset,
                size,
                stride,
                crop,
            )
            .unwrap()
        };
        let rect = FrameRect {
            x: 3,
            y: 2,
            width: 4,
            height: 5,
        };
        // Without and with a compositor crop: the Region is in the frame the
        // compositor's crop leaves, so its origin shifts by the crop's.
        for compositor in [None, Some((1, 2, 10, 7))] {
            let (_, _, frame_width, frame_height) = compositor.unwrap_or((0, 0, width, height));
            let region = Some(SelectedRegion {
                width: frame_width,
                height: frame_height,
                rect,
            });
            let crop = region_crop(compositor, width, height, 0, region);
            let expected = image::imageops::crop_imm(&decode(compositor), 3, 2, 4, 5).to_image();
            assert_eq!(decode(crop), expected, "compositor crop {compositor:?}");
            // Rotated, or chosen on another frame size: decoded whole.
            assert_eq!(
                region_crop(compositor, width, height, 1, region),
                compositor
            );
            let resized = region.map(|region| SelectedRegion {
                width: region.width - 1,
                ..region
            });
            assert_eq!(
                region_crop(compositor, width, height, 0, resized),
                compositor
            );
            assert_eq!(region_crop(compositor, width, height, 0, None), compositor);
        }
    }

    #[test]
    fn decode_frame_cropped_matches_full_decode_and_crop() {
        let (width, height, stride, offset) = (4_u32, 3_u32, 20_i32, 4_usize);
        let mut raw = vec![0xAA_u8; offset + (stride as usize) * (height as usize)];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let p = offset + y * stride as usize + x * 4;
                raw[p] = (y * 40 + x * 7 + 1) as u8;
                raw[p + 1] = (y * 30 + x * 11 + 2) as u8;
                raw[p + 2] = (y * 20 + x * 13 + 3) as u8;
                raw[p + 3] = (100 + y * 15 + x * 5) as u8;
            }
        }
        let size = (stride as usize) * (height as usize);
        let crop = Some((1_i32, 1_i32, 2_u32, 2_u32));
        for format in [
            VideoFormat::BGRA,
            VideoFormat::BGRx,
            VideoFormat::RGBA,
            VideoFormat::RGBx,
        ] {
            let full = decode_frame(&raw, format, width, height, offset, size, stride).unwrap();
            let expected = image::imageops::crop_imm(&full, 1, 1, 2, 2).to_image();
            let direct =
                decode_frame_cropped(&raw, format, width, height, offset, size, stride, crop)
                    .unwrap();
            assert_eq!(direct.dimensions(), (2, 2));
            assert_eq!(direct.into_raw(), expected.into_raw(), "format {format:?}");
        }
    }
}
