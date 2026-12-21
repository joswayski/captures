//! One cancellable native capture at a time. The host owns this guard on its
//! native event-loop thread; workers carry only the generation, never OS handles.
use global_hotkey::{
    GlobalHotKeyManager,
    hotkey::{Code, HotKey},
};
use std::{
    marker::PhantomData,
    rc::Rc,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const COMMITTED: u64 = 1;
const ESCAPE_DISARMED: u64 = 2;
const STATE_BITS: u64 = COMMITTED | ESCAPE_DISARMED;

#[derive(Default)]
struct Gate {
    next: AtomicU64,
    current: AtomicU64,
    child: AtomicU64,
}

impl Gate {
    fn begin(&self) -> Result<u64, String> {
        if self.child.load(Ordering::Acquire) != 0 {
            return Err("A capture is already in progress".into());
        }
        // Reserve two low bits for persistence commit and Escape ownership.
        let generation = self.next.fetch_add(4, Ordering::AcqRel) + 4;
        self.current
            .compare_exchange(0, generation, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| generation)
            .map_err(|_| "A capture is already in progress".into())
    }
    fn begin_child(&self, parent: u64) -> Result<u64, String> {
        if parent == 0
            || parent & STATE_BITS != 0
            || self.current.load(Ordering::Acquire) != parent | ESCAPE_DISARMED
        {
            return Err("The recording is no longer active".into());
        }
        let generation = self.next.fetch_add(4, Ordering::AcqRel) + 4;
        self.child
            .compare_exchange(0, generation, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "A recording screenshot is already in progress".to_owned())?;
        if self.current.load(Ordering::Acquire) != parent | ESCAPE_DISARMED {
            self.cancel(generation);
            return Err("The recording is no longer active".into());
        }
        Ok(generation)
    }
    fn is_current(&self, generation: u64) -> bool {
        generation != 0
            && (self.current.load(Ordering::Acquire) & !STATE_BITS == generation
                || self.child.load(Ordering::Acquire) & !STATE_BITS == generation)
    }
    fn is_pending(&self, generation: u64) -> bool {
        generation != 0
            && (self.current.load(Ordering::Acquire) == generation
                || self.child.load(Ordering::Acquire) == generation)
    }
    fn shortcuts_allowed(&self, selector_generation: Option<u64>) -> bool {
        let current = self.current.load(Ordering::Acquire);
        match selector_generation {
            None => current == 0,
            Some(generation) => {
                generation != 0 && generation & STATE_BITS == 0 && current == generation
            }
        }
    }
    fn cancel(&self, generation: u64) {
        let _ = self
            .current
            .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
        let _ = self.current.compare_exchange(
            generation | ESCAPE_DISARMED,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        let _ = self
            .child
            .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
        notify_session_watcher();
    }
    fn escape(&self) {
        let child = self.child.load(Ordering::Acquire);
        if child != 0 && child & STATE_BITS == 0 {
            let _ = self
                .child
                .compare_exchange(child, 0, Ordering::AcqRel, Ordering::Acquire);
            return;
        }
        let current = self.current.load(Ordering::Acquire);
        if current != 0 && current & STATE_BITS == 0 {
            // Unlike session cancellation, this must lose to disarm_escape even
            // when a queued key release read the generation before disarming.
            let _ = self
                .current
                .compare_exchange(current, 0, Ordering::AcqRel, Ordering::Acquire);
        }
    }
    fn disarm_escape(&self, generation: u64) -> bool {
        match self.current.compare_exchange(
            generation,
            generation | ESCAPE_DISARMED,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => true,
            Err(current) => current == generation | ESCAPE_DISARMED,
        }
    }
    fn rearm_escape(&self, generation: u64) -> bool {
        self.current
            .compare_exchange(
                generation | ESCAPE_DISARMED,
                generation,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }
    fn commit(&self, generation: u64) -> bool {
        if generation == 0 {
            return false;
        }
        self.child
            .compare_exchange(
                generation,
                generation | COMMITTED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
            || self
                .current
                .compare_exchange(
                    generation,
                    generation | COMMITTED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
    }
    fn active_generations(&self) -> (u64, u64) {
        (
            self.current.load(Ordering::Acquire) & !STATE_BITS,
            self.child.load(Ordering::Acquire) & !STATE_BITS,
        )
    }
    fn finish(&self, generation: u64) {
        self.cancel(generation);
        let _ = self.child.compare_exchange(
            generation | COMMITTED,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        let _ = self.current.compare_exchange(
            generation | COMMITTED,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        notify_session_watcher();
    }
}

static GATE: Gate = Gate {
    next: AtomicU64::new(0),
    current: AtomicU64::new(0),
    child: AtomicU64::new(0),
};

struct SessionWatcher {
    state: Mutex<u64>,
    wake: Condvar,
}

static SESSION_WATCHER: OnceLock<Arc<SessionWatcher>> = OnceLock::new();

fn notify_session_watcher() {
    if let Some(watcher) = SESSION_WATCHER.get() {
        let mut seq = watcher.state.lock().unwrap_or_else(|e| e.into_inner());
        *seq = seq.wrapping_add(1);
        watcher.wake.notify_one();
    }
}

fn watch_session(_generation: u64) {
    // Session queries can block on D-Bus. Share one lazily started watcher
    // thread across all captures (and recording-screenshot child generations):
    // it parks indefinitely while idle and wakes immediately when a capture
    // starts or ends.
    let watcher = SESSION_WATCHER.get_or_init(|| {
        let watcher = Arc::new(SessionWatcher {
            state: Mutex::new(0),
            wake: Condvar::new(),
        });
        let thread_watcher = Arc::clone(&watcher);
        let _ = std::thread::Builder::new()
            .name("captures-session-watch".into())
            .spawn(move || {
                loop {
                    let (current, child) = GATE.active_generations();
                    if current == 0 && child == 0 {
                        let guard = thread_watcher
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let (c, ch) = GATE.active_generations();
                        if c == 0 && ch == 0 {
                            drop(thread_watcher.wake.wait(guard));
                        }
                        continue;
                    }
                    if !captures_session::capture_session_available() {
                        if current != 0 {
                            GATE.cancel(current);
                        }
                        if child != 0 {
                            GATE.cancel(child);
                        }
                        // A committed capture is not cancelled and stays
                        // active until it finishes: wait as below instead of
                        // asking for the session again at once in a busy loop.
                    }
                    let guard = thread_watcher
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    drop(
                        thread_watcher
                            .wake
                            .wait_timeout(guard, Duration::from_millis(250)),
                    );
                }
            });
        watcher
    });
    let mut seq = watcher.state.lock().unwrap_or_else(|e| e.into_inner());
    *seq = seq.wrapping_add(1);
    watcher.wake.notify_one();
}

pub fn is_current(generation: u64) -> bool {
    GATE.is_current(generation)
}

pub fn cancel(generation: u64) {
    GATE.cancel(generation);
}

pub(crate) fn commit(generation: u64) -> bool {
    GATE.commit(generation)
}

pub(crate) fn shortcuts_allowed(selector_generation: Option<u64>) -> bool {
    GATE.shortcuts_allowed(selector_generation)
}

pub(crate) fn escape() {
    GATE.escape();
}

/// Process-wide ownership for a Linux desktop-portal screenshot. Unlike
/// [`CaptureFlow`], this guard does not register Escape: the portal owns its
/// consent and cancellation UI.
#[cfg(target_os = "linux")]
pub struct PortalCapture {
    generation: u64,
}

#[cfg(target_os = "linux")]
impl PortalCapture {
    pub fn begin() -> Result<Self, String> {
        let generation = GATE.begin()?;
        watch_session(generation);
        Ok(Self { generation })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_current(&self) -> bool {
        GATE.is_current(self.generation)
    }

    pub fn cancel(&self) {
        GATE.cancel(self.generation);
    }
}

#[cfg(target_os = "linux")]
impl Drop for PortalCapture {
    fn drop(&mut self) {
        GATE.finish(self.generation);
    }
}

/// Uses a monotonic deadline, not a decrementing frame/timer counter. Late UI
/// callbacks cannot extend the countdown or round the final fraction down early.
#[derive(Clone, Copy)]
pub struct Countdown {
    deadline: Instant,
}

impl Countdown {
    pub fn new(now: Instant, seconds: u8) -> Self {
        Self {
            deadline: now + Duration::from_secs(seconds.into()),
        }
    }
    pub fn remaining(self, now: Instant) -> u8 {
        self.deadline
            .saturating_duration_since(now)
            .as_nanos()
            .div_ceil(1_000_000_000) as u8
    }
}

/// Temporary global Escape ownership. Construct, poll and drop on the AppKit or
/// winit event-loop thread. Session polling stops after the guard ends; Escape
/// hotkeys are released and the Windows low-level capture hook is disarmed.
/// Registration failure refuses the capture rather than silently losing Cancel.
/// Linux portal flows instead use focused-window cancellation and the portal's
/// consent UI, without attempting an X11 global hotkey registration.
pub struct CaptureFlow {
    generation: u64,
    countdown: Countdown,
    manager: Option<Rc<GlobalHotKeyManager>>,
    escape_registered: bool,
    _event_loop_thread: PhantomData<Rc<()>>,
}

impl CaptureFlow {
    /// Own the real process gate and clock without OS hooks or a session watcher.
    /// Only native host unit tests enable this fixture.
    #[cfg(any(test, feature = "test-support"))]
    pub fn begin_for_test(seconds: u8) -> Result<Self, String> {
        if seconds > 10 {
            return Err("Unsupported screenshot countdown".into());
        }
        Ok(Self {
            generation: GATE.begin()?,
            countdown: Countdown::new(Instant::now(), seconds),
            manager: None,
            escape_registered: false,
            _event_loop_thread: PhantomData,
        })
    }

    #[cfg(target_os = "linux")]
    pub fn begin_portal(seconds: u8) -> Result<Self, String> {
        if seconds > 10 {
            return Err("Unsupported recording countdown".into());
        }
        let generation = GATE.begin()?;
        watch_session(generation);
        Ok(Self {
            generation,
            countdown: Countdown::new(Instant::now(), seconds),
            manager: None,
            escape_registered: false,
            _event_loop_thread: PhantomData,
        })
    }

    pub fn begin(seconds: u8) -> Result<Self, String> {
        if seconds > 10 {
            return Err("Unsupported screenshot countdown".into());
        }
        let generation = GATE.begin()?;
        let registration: Result<_, String> = (|| {
            let manager = crate::shortcuts::hotkey_manager()?;
            manager
                .register(HotKey::new(None, Code::Escape))
                .map_err(|error| format!("Could not register capture Escape: {error}"))?;
            captures_session::ensure_capture_escape_hook().inspect_err(|_| {
                let _ = manager.unregister(HotKey::new(None, Code::Escape));
            })?;
            captures_session::set_capture_escape_handler(Some(escape));
            captures_session::set_capture_escape_enabled(true);
            Ok(manager)
        })();
        match registration {
            Ok(manager) => {
                watch_session(generation);
                Ok(Self {
                    generation,
                    countdown: Countdown::new(Instant::now(), seconds),
                    manager: Some(manager),
                    escape_registered: true,
                    _event_loop_thread: PhantomData,
                })
            }
            Err(error) => {
                GATE.cancel(generation);
                Err(error)
            }
        }
    }
    /// A portal screenshot owns only a child generation; the accepted recording
    /// keeps its parent and the desktop owns consent and cancellation (no grabs).
    #[cfg(target_os = "linux")]
    pub fn begin_recording_portal_screenshot(&self) -> Result<PortalCapture, String> {
        let generation = GATE.begin_child(self.generation)?;
        watch_session(generation);
        Ok(PortalCapture { generation })
    }

    /// Temporarily owns Escape and screenshot persistence while this accepted
    /// recording retains the process-wide parent generation and hotkey manager.
    pub fn begin_recording_screenshot(&self, seconds: u8) -> Result<Self, String> {
        if seconds > 10 {
            return Err("Unsupported screenshot countdown".into());
        }
        let manager = self
            .manager
            .as_ref()
            .ok_or("Portal recordings require desktop-portal screenshots")?;
        let generation = GATE.begin_child(self.generation)?;
        let registration: Result<(), String> = (|| {
            manager
                .register(HotKey::new(None, Code::Escape))
                .map_err(|error| error.to_string())?;
            captures_session::ensure_capture_escape_hook().inspect_err(|_| {
                let _ = manager.unregister(HotKey::new(None, Code::Escape));
            })?;
            captures_session::set_capture_escape_handler(Some(escape));
            captures_session::set_capture_escape_enabled(true);
            Ok(())
        })();
        if let Err(error) = registration {
            GATE.cancel(generation);
            return Err(error);
        }
        watch_session(generation);
        Ok(Self {
            generation,
            countdown: Countdown::new(Instant::now(), seconds),
            manager: Some(Rc::clone(manager)),
            escape_registered: true,
            _event_loop_thread: PhantomData,
        })
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn countdown(&self) -> Countdown {
        self.countdown
    }
    /// Start the configured delay only after region confirmation. The same
    /// generation and Escape registration cover preparation, selection and delay.
    pub fn start_countdown(&mut self, seconds: u8) -> Result<(), String> {
        if seconds > 10 {
            return Err("Unsupported screenshot countdown".into());
        }
        if !GATE.is_pending(self.generation) {
            return Err("Capture is no longer pending".into());
        }
        self.countdown = Countdown::new(Instant::now(), seconds);
        Ok(())
    }
    /// Restart an accepted recording's countdown without yielding its process-wide
    /// generation. Escape is registered before the atomic gate handoff, so a
    /// successful return always makes the replacement take cancellable.
    pub fn restart_countdown(&mut self, seconds: u8) -> Result<(), String> {
        if seconds > 10 {
            return Err("Unsupported recording countdown".into());
        }
        if self.escape_registered {
            return Err("Recording countdown Escape is already armed".into());
        }
        let Some(manager) = &self.manager else {
            if !GATE.rearm_escape(self.generation) {
                return Err("Capture is no longer pending".into());
            }
            self.countdown = Countdown::new(Instant::now(), seconds);
            return Ok(());
        };
        manager
            .register(HotKey::new(None, Code::Escape))
            .map_err(|error| error.to_string())?;
        captures_session::ensure_capture_escape_hook().inspect_err(|_| {
            let _ = manager.unregister(HotKey::new(None, Code::Escape));
        })?;
        captures_session::set_capture_escape_handler(Some(escape));
        captures_session::set_capture_escape_enabled(true);
        if !GATE.rearm_escape(self.generation) {
            captures_session::set_capture_escape_enabled(false);
            captures_session::set_capture_escape_handler(None);
            let _ = manager.unregister(HotKey::new(None, Code::Escape));
            return Err("Capture is no longer pending".into());
        }
        self.escape_registered = true;
        self.countdown = Countdown::new(Instant::now(), seconds);
        Ok(())
    }
    pub fn is_current(&self) -> bool {
        GATE.is_current(self.generation)
    }
    /// Once a recording has started, Escape must no longer discard the take.
    /// Keep this guard for single-flow ownership and desktop-session monitoring.
    /// Call on the native event thread after accepting a current Started reply.
    /// Cancellation that wins the atomic handoff is still reported as an error.
    pub fn disarm_escape(&mut self) -> Result<(), String> {
        if !GATE.disarm_escape(self.generation) {
            return Err("Capture was cancelled before recording started".into());
        }
        if let Some(manager) = &self.manager {
            captures_session::set_capture_escape_enabled(false);
            captures_session::set_capture_escape_handler(None);
            if self.escape_registered {
                manager
                    .unregister(HotKey::new(None, Code::Escape))
                    .map_err(|error| error.to_string())?;
                self.escape_registered = false;
            }
        }
        Ok(())
    }
    pub fn cancel(&self) {
        GATE.cancel(self.generation);
    }
}

impl Drop for CaptureFlow {
    fn drop(&mut self) {
        GATE.finish(self.generation);
        if let Some(manager) = &self.manager {
            captures_session::set_capture_escape_enabled(false);
            captures_session::set_capture_escape_handler(None);
            if self.escape_registered {
                let _ = manager.unregister(HotKey::new(None, Code::Escape));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn portal_recording_handoff_restart_and_child_refusal_preserve_ownership() {
        // Exercise the manager-free lifecycle without a real desktop-session
        // watcher; the resident Wayland smoke covers begin_portal on D-Bus.
        let mut flow = CaptureFlow::begin_for_test(0).unwrap();
        assert!(flow.start_countdown(11).is_err());
        flow.start_countdown(3).unwrap();
        assert_eq!(flow.countdown().remaining(Instant::now()), 3);
        flow.disarm_escape().unwrap();
        escape();
        assert!(
            flow.is_current(),
            "accepted portal media must survive Escape"
        );
        assert!(flow.begin_recording_screenshot(0).is_err());
        assert_eq!(GATE.child.load(Ordering::Acquire), 0);
        assert!(
            flow.is_current(),
            "unsupported child cannot cancel the take"
        );
        let child = PortalCapture {
            generation: GATE.begin_child(flow.generation()).unwrap(),
        };
        assert!(flow.begin_recording_portal_screenshot().is_err());
        assert!(GATE.commit(child.generation()));
        child.cancel();
        assert!(
            child.is_current(),
            "cancellation cannot undo committed pixels"
        );
        drop(child);
        assert_eq!(GATE.child.load(Ordering::Acquire), 0);
        assert!(flow.is_current(), "child completion retains the recording");
        let cancelled = PortalCapture {
            generation: GATE.begin_child(flow.generation()).unwrap(),
        };
        cancelled.cancel();
        assert!(!GATE.commit(cancelled.generation()));
        drop(cancelled);
        assert!(
            flow.is_current(),
            "child cancellation retains the recording"
        );
        assert!(flow.restart_countdown(11).is_err());
        assert!(flow.is_current());
        flow.restart_countdown(1).unwrap();
        assert!(flow.restart_countdown(1).is_err());
        assert_eq!(flow.countdown().remaining(Instant::now()), 1);
        flow.disarm_escape().unwrap();
        flow.cancel();
        assert!(!flow.is_current());
        let next = GATE.begin().unwrap();
        drop(flow);
        assert!(
            GATE.is_current(next),
            "stale cleanup cannot release a new owner"
        );
        GATE.finish(next);
    }

    #[test]
    fn deadline_boundaries_and_delayed_wakes_do_not_capture_early() {
        let start = Instant::now();
        let clock = Countdown::new(start, 3);
        for (milliseconds, expected) in [
            (0, 3),
            (999, 3),
            (1000, 2),
            (2499, 1),
            (2999, 1),
            (3000, 0),
            (12000, 0),
        ] {
            assert_eq!(
                clock.remaining(start + Duration::from_millis(milliseconds)),
                expected
            );
        }
        assert_eq!(
            clock.remaining(start + Duration::from_secs(3) - Duration::from_nanos(1)),
            1
        );
        assert_eq!(Countdown::new(start, 0).remaining(start), 0);
    }

    #[test]
    fn cancelled_worker_and_stale_cleanup_cannot_affect_a_new_capture() {
        let gate = Gate::default();
        assert!(!gate.is_current(0));
        let old = gate.begin().unwrap();
        assert!(gate.begin().is_err());
        assert!(gate.is_current(old));
        gate.cancel(old);
        let new = gate.begin().unwrap();
        assert!(!gate.is_current(old));
        gate.cancel(old);
        assert!(gate.is_current(new));
        gate.cancel(new);
        assert!(!gate.is_current(new));
    }

    #[test]
    fn shortcut_scope_requires_idle_or_the_exact_uncommitted_selector() {
        let gate = Gate::default();
        assert!(gate.shortcuts_allowed(None));
        assert!(!gate.shortcuts_allowed(Some(0)));
        let old = gate.begin().unwrap();
        assert!(!gate.shortcuts_allowed(None));
        assert!(gate.shortcuts_allowed(Some(old)));
        gate.cancel(old);
        assert!(!gate.shortcuts_allowed(Some(old)));
        let new = gate.begin().unwrap();
        assert!(!gate.shortcuts_allowed(Some(old)));
        assert!(gate.shortcuts_allowed(Some(new)));
        assert!(gate.commit(new));
        assert!(!gate.shortcuts_allowed(Some(new)));
        assert!(!gate.shortcuts_allowed(Some(new | 1)));
        assert!(!gate.shortcuts_allowed(None));
        gate.finish(new);
        assert!(!gate.shortcuts_allowed(Some(new)));
        assert!(gate.shortcuts_allowed(None));
    }

    #[test]
    fn cancellation_and_commit_have_one_unambiguous_winner() {
        let gate = Gate::default();
        let cancelled = gate.begin().unwrap();
        gate.cancel(cancelled);
        assert!(!gate.commit(cancelled));
        let committed = gate.begin().unwrap();
        assert!(gate.commit(committed));
        gate.cancel(committed);
        assert!(
            gate.is_current(committed),
            "saving cannot report cancellation after commit"
        );
        assert!(!gate.commit(committed), "a worker may persist only once");
        gate.finish(cancelled);
        assert!(gate.is_current(committed));
        gate.finish(committed);
        assert!(!gate.is_current(committed));
        assert!(gate.begin().is_ok());
    }

    #[test]
    fn recording_handoff_disarms_escape_without_losing_session_cancellation() {
        let gate = Gate::default();
        let cancelled = gate.begin().unwrap();
        gate.escape();
        assert!(!gate.disarm_escape(cancelled), "Escape won before handoff");
        let recording = gate.begin().unwrap();
        assert!(gate.disarm_escape(recording));
        assert!(gate.disarm_escape(recording), "handoff is idempotent");
        gate.escape();
        assert!(
            gate.is_current(recording),
            "Escape cannot discard a started take"
        );
        assert!(!gate.shortcuts_allowed(Some(recording)));
        assert!(!gate.shortcuts_allowed(None));
        assert!(gate.begin().is_err(), "recording still owns the flow");
        gate.cancel(recording);
        assert!(
            !gate.is_current(recording),
            "session lock still cancels the flow"
        );
        let next = gate.begin().unwrap();
        assert!(
            !gate.disarm_escape(recording),
            "stale handoff cannot disarm a new selector"
        );
        gate.finish(recording);
        assert!(gate.is_current(next));
        gate.escape();
        assert!(
            !gate.is_current(next),
            "the next selector arms Escape again"
        );
    }

    #[test]
    fn recording_restart_rearms_escape_on_the_same_generation() {
        let gate = Gate::default();
        let recording = gate.begin().unwrap();
        assert!(gate.disarm_escape(recording));
        assert!(gate.rearm_escape(recording));
        assert!(!gate.rearm_escape(recording), "rearm is a one-way handoff");
        gate.escape();
        assert!(
            !gate.is_current(recording),
            "Escape cancels the restarted countdown"
        );
        assert!(
            !gate.rearm_escape(recording),
            "a stale restart cannot reclaim the generation"
        );
    }

    #[test]
    fn recording_child_cancel_and_commit_do_not_replace_the_parent() {
        let gate = Gate::default();
        let recording = gate.begin().unwrap();
        assert!(gate.disarm_escape(recording));

        let cancelled = gate.begin_child(recording).unwrap();
        assert!(gate.begin_child(recording).is_err());
        gate.escape();
        assert!(!gate.is_current(cancelled));
        assert!(gate.is_current(recording));

        let captured = gate.begin_child(recording).unwrap();
        assert!(gate.commit(captured));
        gate.escape();
        assert!(
            gate.is_current(captured),
            "Escape loses after screenshot commit"
        );
        gate.finish(captured);
        assert!(gate.is_current(recording));
        gate.finish(recording);
    }

    #[test]
    fn a_screenshot_during_a_recording_never_starts_or_replaces_a_second_recording() {
        let gate = Gate::default();
        let recording = gate.begin().unwrap();
        // Shipping `screenshot_capture_is_blocked`: no screenshot while the
        // take is still counting down (Escape still owns the take).
        assert!(gate.begin_child(recording).is_err());
        assert!(gate.disarm_escape(recording));

        let screenshot = gate.begin_child(recording).unwrap();
        assert!(gate.is_current(recording) && gate.is_current(screenshot));
        assert!(
            gate.begin().is_err(),
            "a second recording or capture cannot start beside the screenshot"
        );
        assert!(
            gate.begin_child(recording).is_err(),
            "one screenshot at a time"
        );
        assert!(!gate.shortcuts_allowed(None));
        assert!(gate.commit(screenshot));
        gate.finish(screenshot);
        assert!(
            gate.is_current(recording),
            "the finished screenshot leaves the recording owning the flow"
        );
        assert!(
            gate.begin().is_err(),
            "a second recording still waits for the first"
        );

        // Ending the recording cancels an unfinished screenshot's parent, and
        // only then can a new recording begin.
        let orphan = gate.begin_child(recording).unwrap();
        gate.finish(recording);
        assert!(gate.begin_child(recording).is_err());
        assert!(gate.begin().is_err(), "the child still owns the flow");
        gate.finish(orphan);
        let next = gate.begin().unwrap();
        assert!(!gate.is_current(orphan) && !gate.is_current(recording));
        gate.finish(next);
    }

    #[test]
    fn stale_parent_or_child_cleanup_cannot_touch_a_new_generation() {
        let gate = Gate::default();
        let recording = gate.begin().unwrap();
        assert!(gate.disarm_escape(recording));
        let child = gate.begin_child(recording).unwrap();
        gate.cancel(recording);
        assert!(gate.begin_child(recording).is_err());
        gate.cancel(child);

        let next = gate.begin().unwrap();
        gate.finish(recording);
        gate.finish(child);
        assert!(gate.is_current(next));
        gate.cancel(next);
    }
}
