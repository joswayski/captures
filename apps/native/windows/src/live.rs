//! `--live`: Captures as the resident app instead of one fixture window.
//!
//! The first launch for a profile wins the shared `captures_app::instance`
//! election and stays running in the notification area; later launches
//! forward to it and exit. Windows open as shipping's
//! `interactive_launch_action` and `app_reactivation` decide.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use captures_app::app_windows::{self, AppWindow, InteractiveLaunch, PrimaryWindow, Reactivation};
use captures_app::capture_error::{self, Action::Record, Action::Screenshot, Target};
use captures_app::instance::{Instance, Launch, OpenRequest};
use captures_app::shortcuts::CaptureShortcuts;
use captures_app::tray_notice;
use captures_app::updater::checks::{CheckStatus, CheckWorker};
use captures_app::updater::{
    HealthAcknowledgement, RestartCaptureWindow, RestartIntent, WindowFrame, WindowStacking,
};
use captures_history::HistoryEntry;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, EnumThreadWindows, GetClassNameW, HWND_MESSAGE, KillTimer, MB_ICONERROR,
    MB_OK, MSG, MessageBoxW, PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassW,
    SW_SHOWNORMAL, SendMessageW, SetForegroundWindow, SetTimer, ShowWindow, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP, WM_CLOSE, WM_SETTINGCHANGE, WNDCLASSW,
};
use windows::core::{BOOL, HSTRING, w};

use crate::Options;
use crate::capture::Outcome;
use crate::tray::{Action, Tray};
use captures_app::capture_menu::MenuMode;

/// Posted to the UI thread so its wait returns; carries no data.
const WM_APP_LIVE: u32 = WM_APP + 20;

struct Resident {
    options: Options,
    /// The installed Preview's update worker; `None` in development builds.
    /// Declared before `instance` so it is joined while the election is held.
    updates: Option<CheckWorker>,
    /// Update now was pressed: install once the package is verified.
    update_install: bool,
    /// The helper is waiting for this process: quit at this instant, once
    /// the notice has counted down and faded, as shipping.
    restart_quit_at: Option<Instant>,
    /// Automatic checks after the first, as shipping's five-minute interval.
    next_update_check: Instant,
    /// The worker's status or `update_install` may have changed since the
    /// Updates card, notice and tray last followed them.
    update_changed: bool,
    /// The other inputs they last followed: [`UpdateInputs`].
    update_inputs: Option<UpdateInputs>,
    /// Open With files waiting to import, in arrival order.
    open_queue: VecDeque<PathBuf>,
    /// The import running on its worker.
    opening: Option<Receiver<(PathBuf, Result<HistoryEntry, String>)>>,
    /// The startup acknowledgement, until settings, the renderer and the
    /// bundled media tools are ready.
    health: Option<Health>,
    instance: Instance,
    /// `None` when the notification area is unavailable: like the other
    /// hosts, closing the last window then quits.
    tray: Option<Tray>,
    /// The saved capture shortcuts; `None` until first-run setup finishes,
    /// like shipping, or when registration failed.
    shortcuts: Option<CaptureShortcuts>,
    /// Last `(preferences_open, shortcut_conflicts)` pushed to the tray and
    /// Preferences, so `service()` skips cloning and pushing when unchanged.
    last_conflicts: Option<(bool, Vec<captures_app::shortcuts::CaptureShortcut>)>,
    /// Released while a Preferences shortcut recorder is active so it can
    /// receive chords Captures owns.
    shortcuts_suspended: bool,
    settings_modified: Option<SystemTime>,
    settings_checked: Instant,
    /// A timer will look at the settings file again (`SETTINGS_CHECK`).
    settings_recheck: bool,
    thread: u32,
    /// A message-only window that owns the clipboard for auto-copy (created
    /// lazily on the first copy so the idle app spawns one fewer OS thread).
    clipboard: Option<HWND>,
    /// Windows closed after the renderer's device was lost, reopened once
    /// they are gone, and whether History was among them.
    recovery: Option<(RestartIntent, bool)>,
}

/// `WM_APP_LIVE`'s `wParam` for the development test hook that treats the
/// shared renderer's device as lost (`gfx::lose_shared`).
pub const LOSE_RENDERER: usize = 0x10_57;

/// A thread message to the UI thread. Development builds act on the test
/// hook; installed builds ignore it.
pub fn thread_message(msg: &MSG) {
    if msg.hwnd.is_invalid()
        && msg.message == WM_APP_LIVE
        && msg.wParam.0 == LOSE_RENDERER
        && captures_app::preview_channel::version().is_none()
    {
        crate::gfx::lose_shared();
    }
}

/// Shipping's automatic update check interval.
const UPDATE_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// The update readiness gate, as the wgpu host: persisted settings load, a
/// Direct2D device starts and the bundled FFmpeg/FFprobe run.
struct Health {
    acknowledgement: HealthAcknowledgement,
    renderer: bool,
    tools: Receiver<Result<(), String>>,
}

thread_local! {
    static RESIDENT: RefCell<Option<Resident>> = const { RefCell::new(None) };
    /// The elected primary's local crash diagnostics (`captures_app::crash`:
    /// session marker, panic hook and `WM_QUERYENDSESSION` handling), as
    /// the GTK and wgpu hosts. Kept outside `RESIDENT` so Feedback can read
    /// it from any window borrow.
    static CRASH: RefCell<Option<Arc<captures_app::crash::Session>>> = const { RefCell::new(None) };
    /// How many copies `copy_png_bytes` offered, to tell them apart.
    static COPIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The live app's crash diagnostics, for Send Feedback's review card.
pub fn crash() -> Option<Arc<captures_app::crash::Session>> {
    CRASH.with(|c| c.borrow().clone())
}

/// Run before any window opens. `None` means another process owns this
/// profile and accepted the relaunch with any Open With files.
pub fn elect(options: &Options) -> std::io::Result<Option<Instance>> {
    let root = options
        .history_root
        .clone()
        .unwrap_or_else(captures_app::default_history_root);
    // A relaunch is the foreground process; let the resident copy it
    // forwards to bring its window forward instead of opening it behind.
    let _ = unsafe {
        windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
            windows::Win32::UI::WindowsAndMessaging::ASFW_ANY,
        )
    };
    Ok(
        match Instance::start(&root, OpenRequest::from_paths(options.open.clone())?)? {
            Launch::Primary(instance) => Some(instance),
            Launch::Forwarded => None,
        },
    )
}

/// Closing the last window keeps a resident app with a tray running.
pub fn resident() -> bool {
    RESIDENT.with(|r| {
        r.try_borrow()
            .map_or(true, |r| r.as_ref().is_some_and(|r| r.tray.is_some()))
    })
}

fn wake_on(thread: u32) -> impl Fn() + Send + Sync + Clone + 'static {
    move || unsafe {
        let _ = PostThreadMessageW(thread, WM_APP_LIVE, WPARAM(0), LPARAM(0));
    }
}

fn modified(options: &Options) -> Option<SystemTime> {
    std::fs::metadata(&options.settings_file)
        .and_then(|m| m.modified())
        .ok()
}

/// Become the resident app and open what shipping opens at launch.
pub fn start(options: &Options, instance: Instance) {
    let thread = unsafe { GetCurrentThreadId() };
    let wake = wake_on(thread);
    instance.set_wake(wake.clone());
    // Diagnostics belong to the elected primary only.
    let root = options
        .history_root
        .clone()
        .unwrap_or_else(captures_app::default_history_root);
    match captures_app::crash::Session::start(&root) {
        Ok(session) => CRASH.with(|c| *c.borrow_mut() = Some(Arc::new(session))),
        Err(error) => eprintln!("{error} Capture remains available."),
    }
    let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
    let tray = match Tray::new(&settings, wake) {
        Ok(tray) => Some(tray),
        Err(error) => {
            eprintln!("{error}");
            None
        }
    };
    let tray_missing = tray.is_none();
    // Drag exports from the last session are disposable (`crate::drag`). Then
    // History's listing loads, so even its first open shows cards at once.
    std::thread::spawn(move || {
        crate::drag::clear_previous_exports(&root);
        let _ = captures_app::history_view::load_listing(&root);
    });
    // An installed Preview checks for updates at launch and every five
    // minutes after, as shipping; development builds make no request.
    // `ReleaseInfo` keeps `Renderer::Wgpu` (see docs/native-rewrite.md).
    let updates = captures_app::preview_channel::version().and_then(|_| {
        let wake = wake_on(thread);
        match CheckWorker::preview(captures_app::updater::Renderer::Wgpu, Arc::new(wake)) {
            Ok(mut worker) => {
                worker.check_automatically();
                Some(worker)
            }
            Err(error) => {
                eprintln!("Updates unavailable: {error}");
                None
            }
        }
    });
    let health = options.health.clone().map(|acknowledgement| {
        let (sender, tools) = channel();
        let wake = wake_on(thread);
        std::thread::spawn(move || {
            let _ = sender.send(
                crate::recording::toolchain()
                    .verify()
                    .map_err(|error| error.to_string()),
            );
            wake();
        });
        let tokens = crate::appearance::tokens(options.appearance.as_deref(), &settings);
        Health {
            acknowledgement,
            renderer: crate::gfx::Gfx::shared(&tokens).is_ok(),
            tools,
        }
    });
    RESIDENT.with(|r| {
        *r.borrow_mut() = Some(Resident {
            options: options.clone(),
            updates,
            update_install: false,
            restart_quit_at: None,
            next_update_check: Instant::now() + UPDATE_INTERVAL,
            update_changed: true,
            update_inputs: None,
            open_queue: VecDeque::new(),
            opening: None,
            health,
            instance,
            tray,
            shortcuts: None,
            last_conflicts: None,
            shortcuts_suspended: false,
            settings_modified: modified(options),
            settings_checked: Instant::now(),
            settings_recheck: false,
            thread,
            clipboard: None,
            recovery: None,
        })
    });
    sync_shortcuts(&settings);
    // Open With opens only the files' editors. An update restart is a quiet
    // launch, as shipping: the launch notice says Captures is back, and
    // `restore` reopens only what was open before; unfinished setup still
    // shows.
    let quiet = options.quiet || options.restart.is_some();
    let launch = app_windows::interactive_launch(
        settings.onboarding_completed,
        quiet,
        !options.open.is_empty(),
        false,
    );
    if let Some(restart) = &options.restart {
        restore(options, restart);
    }
    open_media(options.open.clone());
    // A visible launch after an unclean exit opens Send Feedback with the
    // local review, as the GTK and wgpu hosts; nothing is sent or added
    // unasked.
    if !quiet
        && launch.is_some_and(|launch| launch != InteractiveLaunch::Setup)
        && crash().is_some_and(|session| session.preview().is_some())
        && let Err(error) = crate::feedback::open(options)
    {
        eprintln!("couldn't open Send Feedback: {error}");
    }
    match launch {
        // A quiet launch stays in the notification area with the launch
        // notice for 5 s.
        Some(InteractiveLaunch::StartupNotice) if !tray_missing => {
            startup_notice(options, tray_notice::STARTUP_NOTICE_AUTOSTART_VISIBLE)
        }
        Some(InteractiveLaunch::StartupNoticeAndPreferences) if !tray_missing => {
            startup_notice(options, tray_notice::STARTUP_NOTICE_AUTOSTART_VISIBLE);
            open_preferences(options);
        }
        Some(InteractiveLaunch::Setup) => open_setup(options),
        Some(_) => open_preferences(options),
        None => {}
    }
}

/// Release the tray and the profile election.
pub fn stop() {
    crate::recorder::shutdown();
    // Mark a clean exit before the election is released.
    if let Some(session) = CRASH.with(|c| c.borrow_mut().take())
        && let Err(error) = session.clean_exit()
    {
        eprintln!("{error}");
    }
    // Destroying the clipboard owner renders its pending formats
    // (`WM_RENDERALLFORMATS`), so a copied capture still pastes after exit.
    // Its thread destroys it; sending waits until it has.
    if let Some(owner) = RESIDENT.with(|r| r.borrow().as_ref().and_then(|r| r.clipboard)) {
        unsafe { SendMessageW(owner, WM_CLOSE, None, None) };
    }
    RESIDENT.with(|r| r.borrow_mut().take());
}

fn open_preferences(options: &Options) {
    if let Err(error) = crate::host::open(options) {
        eprintln!("couldn't open Preferences: {error}");
    }
}

/// A note link (the capture bar's or the recording controls'): Preferences
/// scrolled to `row`, highlighted.
pub fn open_preference(row: captures_app::capture_menu::PreferenceTarget) {
    if let Some(options) = RESIDENT.with(|r| r.borrow().as_ref().map(|r| r.options.clone())) {
        open_preferences(&options);
        crate::host::with_host(|h| h.show_target(row));
    }
}

/// Shipping's launch notice with the saved New Capture keys.
fn startup_notice(options: &Options, visible_for: std::time::Duration) {
    let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
    let shortcut = Some(settings.new_capture_shortcut.clone())
        .filter(|shortcut| !shortcut.trim().is_empty())
        .unwrap_or_else(captures_settings::default_new_capture_shortcut);
    let keys = captures_app::shortcuts::shortcut_display_tokens(
        &shortcut,
        captures_app::shortcuts::ShortcutPlatform::Windows,
    );
    let tokens = crate::appearance::tokens(options.appearance.as_deref(), &settings);
    crate::startup_notice::show(tokens, keys, visible_for, tray_rect);
}

fn tray_rect() -> Option<RECT> {
    RESIDENT.with(|r| r.try_borrow().ok()?.as_ref()?.tray.as_ref()?.rect())
}

/// First-run setup finished: the resident app shows the launch notice for
/// 15 s, like shipping's `complete_onboarding`.
pub fn setup_finished() {
    let options = RESIDENT.with(|r| {
        r.try_borrow()
            .ok()?
            .as_ref()
            .filter(|r| r.tray.is_some())
            .map(|r| r.options.clone())
    });
    if let Some(options) = options {
        startup_notice(&options, tray_notice::STARTUP_NOTICE_AFTER_SETUP_VISIBLE);
    }
}

fn open_setup(options: &Options) {
    if let Err(error) = crate::setup::open(options) {
        eprintln!("couldn't open setup: {error}");
    }
}

fn focus(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// How often `service` looks at the settings file's modification time.
const SETTINGS_CHECK: Duration = Duration::from_millis(250);

/// `service`'s settings timer: the loop services the app after this.
unsafe extern "system" fn recheck_settings(_: HWND, _: u32, timer: usize, _: u32) {
    unsafe {
        let _ = KillTimer(None, timer);
    }
    RESIDENT.with(|r| {
        if let Some(r) = r.try_borrow_mut().ok().as_mut().and_then(|r| r.as_mut()) {
            r.settings_recheck = false;
        }
    });
}

/// Milliseconds until the resident app's next scheduled update check or
/// restart-quit deadline, for `MsgWaitForMultipleObjectsEx` (avoids keeping a
/// dedicated OS sleeper thread alive while idle).
pub fn next_timeout_ms() -> u32 {
    use windows::Win32::System::Threading::INFINITE;
    let due = RESIDENT.with(|r| {
        let r = r.try_borrow().ok()?;
        let r = r.as_ref()?;
        if let Some(at) = r.restart_quit_at {
            return Some(at);
        }
        r.updates.as_ref().map(|_| r.next_update_check)
    });
    let Some(due) = due else {
        return INFINITE;
    };
    let wait = due.saturating_duration_since(Instant::now());
    u32::try_from(wait.as_millis())
        .map_or(INFINITE - 1, |ms| ms.saturating_add(1).min(INFINITE - 1))
}

/// Handle tray events, forwarded launches and saved-shortcut changes. Call
/// from the host loop outside any window borrow.
pub fn service() {
    let Some(options) = RESIDENT.with(|r| r.borrow().as_ref().map(|r| r.options.clone())) else {
        return;
    };
    recover_renderer(&options);
    // Preferences saves in this process, so the message that saved wakes
    // the loop. Within `SETTINGS_CHECK` of the last look that message may
    // be the last one for a while (a switch toggled by keyboard or UI
    // Automation, or a click without moving after it), so a timer looks
    // again once the interval is up.
    let changed = RESIDENT.with(|r| {
        let mut r = r.borrow_mut();
        let r = r.as_mut()?;
        let elapsed = r.settings_checked.elapsed();
        if elapsed < SETTINGS_CHECK {
            if !r.settings_recheck {
                r.settings_recheck = true;
                let wait = (SETTINGS_CHECK - elapsed).as_millis() as u32 + 1;
                unsafe { SetTimer(None, 0, wait, Some(recheck_settings)) };
            }
            return None;
        }
        r.settings_checked = Instant::now();
        let now = modified(&r.options);
        (now != r.settings_modified).then(|| r.settings_modified = now)
    });
    if changed.is_some() {
        let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
        RESIDENT.with(|r| {
            if let Some(tray) = r.borrow_mut().as_mut().and_then(|r| r.tray.as_mut()) {
                tray.update(&settings);
            }
        });
        crate::update_notice::settings_changed(&settings);
        crate::previews::settings_changed(&settings);
        sync_shortcuts(&settings);
        retheme_windows();
    }
    let recorder = crate::host::with_host(|h| h.scene.recording.is_some()).unwrap_or(false);
    suspend_shortcuts(recorder);
    show_shortcut_conflicts();
    match crate::capture::service() {
        Some(Outcome::Captured(result)) => match *result {
            Ok(Some(artifact)) => captured(&options, artifact),
            Ok(None) => {}
            Err(error) => show_error(&error),
        },
        None => {}
        Some(Outcome::Preferences(row)) => open_preference(row),
        Some(Outcome::Record(handoff)) => {
            let thread = RESIDENT.with(|r| r.borrow().as_ref().map(|r| r.thread));
            if let Some(thread) = thread {
                crate::recorder::start(&options, *handoff, wake_on(thread));
            }
        }
    }
    crate::recorder::service();
    crate::previews::set_suppressed(crate::capture::active());
    crate::recorder::protect_for_snapshot(crate::capture::preparing());
    while let Some(action) = RESIDENT.with(|r| r.borrow().as_ref()?.tray.as_ref()?.next_action()) {
        run(&options, action);
    }
    // An open bar takes every capture chord (shipping retargets it in place).
    let selector = crate::capture::selector_generation();
    RESIDENT.with(|r| {
        if let Some(shortcuts) = r.borrow().as_ref().and_then(|r| r.shortcuts.as_ref()) {
            shortcuts.set_selector_generation(selector);
        }
    });
    while let Some(shortcut) =
        RESIDENT.with(|r| r.borrow().as_ref()?.shortcuts.as_ref()?.next_action())
    {
        // As the tray rows.
        new_capture(&options, shortcut.action(), false);
    }
    for _ in 0..32 {
        let next = RESIDENT.with(|r| r.borrow().as_ref().map(|r| r.instance.next_request()));
        match next {
            // A relaunch with files opens their editors, as shipping.
            Some(Ok(Some(request))) if !request.paths.is_empty() => open_media(request.paths),
            Some(Ok(Some(_))) => reactivate(&options),
            Some(Err(error)) => {
                eprintln!("Native instance forwarding failed: {error}");
                break;
            }
            _ => break,
        }
    }
    opened(&options);
    acknowledge(&options);
    service_updates();
}

/// Acknowledge the installer's or recovery companion's readiness file once
/// settings load, the renderer started and the media tools verified.
fn acknowledge(options: &Options) {
    let ready = RESIDENT.with(|r| {
        let mut r = r.borrow_mut();
        let health = r.as_mut()?.health.as_ref()?;
        let tools = match health.tools.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err("the media check stopped".into()),
        };
        Some((tools, health.renderer))
    });
    let Some((tools, renderer)) = ready else {
        return;
    };
    let health = RESIDENT.with(|r| r.borrow_mut().as_mut()?.health.take());
    let settings = captures_settings::load(&options.settings_file);
    match (tools, renderer, settings, health) {
        (Ok(()), true, Ok(_), Some(health)) => {
            if let Err(error) = health.acknowledgement.acknowledge() {
                eprintln!("Could not confirm startup: {error}");
            }
        }
        (tools, renderer, settings, _) => eprintln!(
            "Startup not confirmed: media tools {tools:?}, renderer {renderer}, settings {:?}",
            settings.err().map(|e| e.to_string())
        ),
    }
}

/// Open With: import each file into History through the shared `OpenMedia`
/// request on a worker, one at a time in arrival order, then open its
/// editor. A file already in History reuses its entry; one being edited
/// focuses its window.
fn open_media(paths: Vec<PathBuf>) {
    RESIDENT.with(|r| {
        if let Some(r) = r.borrow_mut().as_mut() {
            r.open_queue.extend(paths);
            open_next(r);
        }
    });
}

fn open_next(r: &mut Resident) {
    if r.opening.is_some() {
        return;
    }
    let Some(path) = r.open_queue.pop_front() else {
        return;
    };
    let root = r
        .options
        .history_root
        .clone()
        .unwrap_or_else(captures_app::default_history_root);
    let open_artifact_ids = crate::editor::ids()
        .into_iter()
        .chain(crate::recording::ids())
        .collect();
    let (ffmpeg, ffprobe) = crate::recording::tool_paths();
    let (sender, receiver) = channel();
    let wake = wake_on(r.thread);
    std::thread::spawn(move || {
        let result = captures_app::execute(captures_app::Request::OpenMedia {
            root,
            path: path.clone(),
            open_artifact_ids,
            ffmpeg: Some(ffmpeg),
            ffprobe: Some(ffprobe),
        })
        .map_err(|error| error.to_string())
        .and_then(|response| match response {
            captures_app::Response::OpenedMedia { artifact, .. } => Ok(artifact.entry),
            _ => Err("Captures could not open this file.".to_owned()),
        });
        let _ = sender.send((path, result));
        wake();
    });
    r.opening = Some(receiver);
}

/// A finished import: History reloads and the matching editor opens, or
/// shipping's "Captures" error shows.
fn opened(options: &Options) {
    let result = RESIDENT.with(|r| {
        let mut r = r.borrow_mut();
        let r = r.as_mut()?;
        let result = match r.opening.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(_) => (PathBuf::new(), Err("The import worker stopped.".into())),
        };
        r.opening = None;
        Some(result)
    });
    let Some((path, result)) = result else {
        return;
    };
    match result {
        Ok(entry) => {
            crate::history::with_history(|h| h.reload());
            let opened = if entry.kind.is_recording() {
                crate::recording::open(options, &entry.id)
            } else {
                crate::editor::open(options, &entry.id)
            };
            if let Err(error) = opened {
                show_error(&error.message());
            }
        }
        Err(error) => {
            eprintln!("Could not open {}: {error}", path.display());
            show_error(&error);
        }
    }
    RESIDENT.with(|r| {
        if let Some(r) = r.borrow_mut().as_mut() {
            open_next(r);
        }
    });
}

/// The previews, editors and Preferences that are open, for an update
/// restart or a renderer recovery: one entry per editor window, by the
/// capture it opened, not every capture it shows as a layer.
fn open_windows() -> RestartIntent {
    RestartIntent {
        restore_preferences: crate::host::with_host(|h| h.hwnd).is_some(),
        preview_artifact_ids: crate::previews::ids(),
        capture_windows: crate::editor::handles()
            .into_iter()
            .map(|(artifact_id, _)| RestartCaptureWindow::ScreenshotEditor {
                artifact_id,
                source_artifact_id: None,
            })
            .chain(
                crate::recording::ids()
                    .into_iter()
                    .map(|artifact_id| RestartCaptureWindow::RecordingEditor { artifact_id }),
            )
            .collect(),
        ..Default::default()
    }
}

/// The shared renderer's device was removed or reset, so every window on it
/// stopped drawing. Close the windows an update restart reopens, plus
/// History (editors keep their drafts as on Quit), then reopen them on a new
/// device once they are gone. A running capture or recording finishes on
/// the old device first; notices, Send Feedback and setup are left as they
/// are and use the new device when they next open.
fn recover_renderer(options: &Options) {
    let closing = || {
        crate::host::exists()
            || crate::history::exists()
            || crate::editor::exists()
            || crate::recording::exists()
    };
    if RESIDENT.with(|r| r.borrow().as_ref().is_some_and(|r| r.recovery.is_some())) {
        if closing() {
            return;
        }
        if let Some((intent, history)) = RESIDENT.with(|r| r.borrow_mut().as_mut()?.recovery.take())
        {
            restore(options, &intent);
            if history && let Err(error) = crate::history::open(options, None) {
                eprintln!("couldn't reopen Capture History: {error}");
            }
        }
        return;
    }
    if !crate::gfx::renderer_lost() || crate::capture::active() || crate::recorder::active() {
        return;
    }
    let intent = open_windows();
    let history = crate::history::with_history(|h| h.hwnd);
    let open: Vec<HWND> = crate::host::with_host(|h| h.hwnd)
        .into_iter()
        .chain(history)
        .chain(crate::editor::windows())
        .chain(crate::recording::windows())
        .collect();
    crate::previews::close();
    crate::gfx::renderer_recovered();
    RESIDENT.with(|r| {
        if let Some(r) = r.borrow_mut().as_mut() {
            r.recovery = Some((intent, history.is_some()));
        }
    });
    for hwnd in open {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

thread_local! {
    /// While an update restart reopens a window that sat behind another
    /// window, the window it goes back behind.
    static REOPEN_BEHIND: Cell<Option<HWND>> = const { Cell::new(None) };
    /// While an update restart reopens a window, where it sat on screen.
    static REOPEN_FRAME: Cell<Option<WindowFrame>> = const { Cell::new(None) };
}

/// Where `hwnd` sits on screen, unless it is minimized or maximized (which
/// reopen at their usual place).
fn window_frame(hwnd: HWND) -> Option<WindowFrame> {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsZoomed};
    unsafe {
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            return None;
        }
        let mut rect = windows::Win32::Foundation::RECT::default();
        GetWindowRect(hwnd, &mut rect).ok()?;
        Some(WindowFrame {
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        })
    }
}

/// Show a new Preferences or editor window in front, or, while an update
/// restart reopens one that sat behind another window, back there without
/// activating it, so it does not interrupt what the user is doing.
pub fn show_opened(hwnd: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_BOTTOM, IsWindow, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
        SetWindowPos, ShowWindow,
    };
    // Back where it sat, at the same size, while a display still shows it.
    if let Some(frame) = REOPEN_FRAME.get() {
        use windows::Win32::{
            Foundation::RECT,
            Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect},
            UI::WindowsAndMessaging::{SWP_NOZORDER, SetWindowPos},
        };
        let rect = RECT {
            left: frame.x,
            top: frame.y,
            right: frame.x + frame.width,
            bottom: frame.y + frame.height,
        };
        unsafe {
            if frame.width > 0
                && frame.height > 0
                && !MonitorFromRect(&rect, MONITOR_DEFAULTTONULL).is_invalid()
            {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    frame.x,
                    frame.y,
                    frame.width,
                    frame.height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }
    let Some(above) = REOPEN_BEHIND.get() else {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        return;
    };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
    unsafe {
        // The window it sat behind closed meanwhile: stay out of the way.
        let placed = IsWindow(Some(above)).as_bool()
            && SetWindowPos(hwnd, Some(above), 0, 0, 0, 0, flags).is_ok();
        if !placed {
            let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, flags);
        }
    }
}

/// Where each of `ours` sits among the desktop's visible, normal (not
/// always-on-top) windows: the window directly above it, if any. Captures'
/// other windows (History, which an update does not reopen) are skipped, so
/// nothing anchors to a window that will not come back.
fn stacking(ours: &[HWND]) -> HashMap<isize, WindowStacking> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_HWNDNEXT, GWL_EXSTYLE, GetTopWindow, GetWindow, GetWindowLongPtrW,
        GetWindowThreadProcessId, IsWindowVisible, WS_EX_TOPMOST,
    };
    let process = std::process::id();
    let mut found = HashMap::new();
    let mut above: Option<HWND> = None;
    let mut next = unsafe { GetTopWindow(None) }.ok();
    while let Some(hwnd) = next.filter(|hwnd| !hwnd.is_invalid()) {
        next = unsafe { GetWindow(hwnd, GW_HWNDNEXT) }.ok();
        let topmost = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
        if topmost || !unsafe { IsWindowVisible(hwnd) }.as_bool() || crate::capture::cloaked(hwnd) {
            continue;
        }
        if ours.contains(&hwnd) {
            found.insert(
                hwnd.0 as isize,
                WindowStacking {
                    window: hwnd.0 as u64,
                    below: above.map(|above| above.0 as u64),
                },
            );
        } else {
            let mut owner = 0;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
            if owner == process {
                continue;
            }
        }
        above = Some(hwnd);
    }
    found
}

/// An update restart: the previews, editors and Preferences that were open.
/// Preferences and editors reopen where they sat among the user's windows,
/// topmost first so one that sat behind another of them finds it reopened.
fn restore(options: &Options, restart: &RestartIntent) {
    let root = options
        .history_root
        .clone()
        .unwrap_or_else(captures_app::default_history_root);
    let entries = captures_history::load(&root, chrono::Utc::now()).unwrap_or_default();
    for id in &restart.preview_artifact_ids {
        if let Some(entry) = entries.iter().find(|entry| &entry.id == id) {
            crate::previews::restore(options, entry);
        }
    }
    let mut pending: Vec<(Option<&RestartCaptureWindow>, Option<WindowStacking>)> = restart
        .capture_windows
        .iter()
        .map(|window| {
            let id = match window {
                RestartCaptureWindow::ScreenshotEditor { artifact_id, .. }
                | RestartCaptureWindow::RecordingEditor { artifact_id } => artifact_id,
            };
            (Some(window), restart.capture_stacking.get(id).copied())
        })
        .chain(
            restart
                .restore_preferences
                .then_some((None, restart.preferences_stacking)),
        )
        .collect();
    // The windows already reopened, by their handle before the update.
    let mut reopened: HashMap<u64, HWND> = HashMap::new();
    while !pending.is_empty() {
        // Next, one whose window above is not still waiting to reopen.
        let waiting = |below: u64| {
            pending
                .iter()
                .any(|(_, stacking)| stacking.is_some_and(|s| s.window == below))
        };
        let index = pending
            .iter()
            .position(|(_, stacking)| !stacking.and_then(|s| s.below).is_some_and(waiting))
            .unwrap_or(0);
        let (window, stacking) = pending.remove(index);
        // Older intents listed each capture an editor showed, so one may
        // already be on screen; opening it again would bring that editor
        // to the front.
        if let Some(RestartCaptureWindow::ScreenshotEditor { artifact_id, .. }) = window
            && crate::editor::ids().contains(artifact_id)
        {
            continue;
        }
        let behind = stacking.and_then(|s| s.below).map(|below| {
            reopened
                .get(&below)
                .copied()
                .unwrap_or(HWND(below as usize as *mut _))
        });
        REOPEN_BEHIND.set(behind);
        let key = match window {
            Some(
                RestartCaptureWindow::ScreenshotEditor { artifact_id, .. }
                | RestartCaptureWindow::RecordingEditor { artifact_id },
            ) => artifact_id.as_str(),
            None => "preferences",
        };
        REOPEN_FRAME.set(restart.window_frames.get(key).copied());
        let opened = match window {
            Some(RestartCaptureWindow::ScreenshotEditor { artifact_id, .. }) => {
                crate::editor::open(options, artifact_id).map(|()| {
                    crate::editor::handles()
                        .into_iter()
                        .find(|(id, _)| id == artifact_id)
                })
            }
            Some(RestartCaptureWindow::RecordingEditor { artifact_id }) => {
                crate::recording::open(options, artifact_id).map(|()| {
                    crate::recording::handles()
                        .into_iter()
                        .find(|(id, _)| id == artifact_id)
                })
            }
            None => {
                open_preferences(options);
                Ok(crate::host::with_host(|h| h.hwnd).map(|hwnd| (String::new(), hwnd)))
            }
        };
        REOPEN_BEHIND.set(None);
        REOPEN_FRAME.set(None);
        match opened {
            Ok(Some((_, hwnd))) => {
                if let Some(stacking) = stacking {
                    reopened.insert(stacking.window, hwnd);
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!("Could not reopen a capture after the update: {error}"),
        }
    }
}

/// The Preferences Updates card for the current update state; `None` in a
/// development build, which keeps "Updates unavailable".
pub fn update_card() -> Option<crate::updates::Card> {
    RESIDENT.with(|r| {
        let r = r.try_borrow().ok()?;
        let r = r.as_ref()?;
        let worker = r.updates.as_ref()?;
        Some(crate::updates::card(
            captures_app::preview_channel::version()?,
            worker.status(),
            r.update_install,
        ))
    })
}

/// Publish worker progress, run the five-minute check, act on the card's
/// button and hand a verified package to the update helper.
fn service_updates() {
    // The helper has the package: hold the restarting notice, then quit.
    if let Some(at) = RESIDENT.with(|r| r.borrow().as_ref().and_then(|r| r.restart_quit_at)) {
        if Instant::now() >= at {
            unsafe { PostQuitMessage(0) };
        }
        return;
    }
    let step = crate::host::with_host(|h| h.update_step.take())
        .flatten()
        .or_else(crate::update_notice::take_step);
    let install = RESIDENT.with(|r| {
        let mut r = r.borrow_mut();
        let r = r.as_mut()?;
        let worker = r.updates.as_mut()?;
        // `check`, `download` and `check_automatically` change the status
        // without `poll` reporting it, so each counts as a change.
        let mut changed = worker.poll() || step.is_some();
        let now = Instant::now();
        if now >= r.next_update_check {
            r.next_update_check = now + UPDATE_INTERVAL;
            // Also refreshes an Available or Staged offer to the newest release.
            worker.check_automatically();
            changed = true;
        }
        r.update_changed |= changed;
        match step {
            Some(crate::updates::Step::Check) => {
                worker.check();
            }
            Some(crate::updates::Step::Download) => {
                r.update_install = worker.download();
            }
            Some(crate::updates::Step::Install) => r.update_install = true,
            None => {}
        }
        // A failed download or install ends this attempt.
        if matches!(worker.status(), CheckStatus::DownloadError { .. }) {
            r.update_install = false;
        }
        Some(r.update_install && matches!(worker.status(), CheckStatus::Staged { .. }))
    });
    if install == Some(true) {
        // Changes `update_install`, the status, or the notice's error.
        install_update();
        RESIDENT.with(|r| {
            if let Some(r) = r.borrow_mut().as_mut() {
                r.update_changed = true;
            }
        });
    }
    // This runs on every pass of the host loop, as often as it wakes:
    // rebuild the card and notice status only when something they follow
    // changed.
    let inputs = UpdateInputs::now();
    let due = RESIDENT.with(|r| {
        let mut r = r.borrow_mut();
        let r = r.as_mut()?;
        let due = std::mem::take(&mut r.update_changed) || r.update_inputs != Some(inputs);
        r.update_inputs = Some(inputs);
        Some(due)
    });
    if due != Some(true) {
        return;
    }
    if let Some(card) = update_card()
        && crate::host::with_host(|h| h.set_update(card)).is_none()
        // Busy, not closed (a new Preferences reads the card itself): retry.
        && crate::host::exists()
    {
        RESIDENT.with(|r| {
            if let Some(r) = r.borrow_mut().as_mut() {
                r.update_changed = true;
            }
        });
    }
    sync_update_notice(false);
}

/// What the Updates card, notice and tray follow besides the worker's status
/// and `update_install`.
#[derive(Clone, Copy, PartialEq, Eq)]
struct UpdateInputs {
    capture_active: bool,
    /// An editor is open, which the update closes and reopens. A capture
    /// in progress is not: Update waits for it to finish.
    will_close: bool,
    /// The notice is up (its schedule and refresh depend on it).
    notice: bool,
    /// A notice waiting on a fullscreen app can open now that it left.
    fullscreen: bool,
}

impl UpdateInputs {
    fn now() -> Self {
        let capture_active = crate::capture::active() || crate::recorder::active();
        Self {
            capture_active,
            will_close: crate::editor::exists() || crate::recording::has_ids(),
            notice: crate::update_notice::visible(),
            // Asked only while a notice waits, not on every pass of the loop.
            fullscreen: crate::update_notice::waiting() && crate::update_notice::fullscreen_app(),
        }
    }
}

/// Hand the floating update notice the worker's status; `force` opens it
/// (the tray's Check for Updates while an update is available).
fn sync_update_notice(force: bool) {
    let live = RESIDENT.with(|r| {
        let r = r.try_borrow().ok()?;
        let r = r.as_ref()?;
        let worker = r.updates.as_ref()?;
        let current = captures_app::preview_channel::version()?;
        let UpdateInputs {
            capture_active,
            will_close,
            ..
        } = UpdateInputs::now();
        let status = crate::update_notice::status(
            current,
            worker.status(),
            r.update_install,
            true,
            will_close,
        );
        Some(crate::update_notice::Live {
            status,
            step: crate::updates::card(current, worker.status(), r.update_install).step,
            busy: capture_active || crate::update_notice::fullscreen_app(),
            settings_file: r.options.settings_file.clone(),
            appearance: r.options.appearance.clone(),
            tray: tray_rect,
        })
    });
    // The tray's update row and tooltip follow the same status.
    RESIDENT.with(|r| {
        if let Ok(mut r) = r.try_borrow_mut()
            && let Some(tray) = r.as_mut().and_then(|r| r.tray.as_mut())
        {
            tray.set_update(live.as_ref().map(|live| &live.status));
        }
    });
    if let Some(live) = live {
        if force {
            crate::update_notice::show(live);
        } else {
            crate::update_notice::sync(live);
        }
    }
}

/// Shipping's Update now after verification: refuse during a capture or
/// recording, remember what is open, start the copied helper and quit. The
/// helper waits for this process's package lock before running the
/// installer, which relaunches with the readiness token.
fn install_update() {
    let blocker = if crate::recorder::active() {
        Some("Finish or cancel the active recording before installing the update.")
    } else if crate::capture::active() {
        Some("Finish the capture before installing the update.")
    } else {
        None
    };
    if let Some(message) = blocker {
        RESIDENT.with(|r| {
            if let Some(r) = r.borrow_mut().as_mut() {
                r.update_install = false;
            }
        });
        // Shipping returns the refusal to the notice that asked.
        if crate::update_notice::blocked(message) {
            return;
        }
        return show_error(message);
    }
    let mut restart = open_windows();
    // The update reopens Preferences in front only when the user can see it
    // now, not when it sits minimized or on another virtual desktop.
    restart.restore_preferences = crate::host::with_host(|h| h.hwnd).is_some_and(|hwnd| unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
        IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && !crate::capture::cloaked(hwnd)
    });
    // Each reopens where it sits now among the user's windows, instead of
    // jumping in front of the document or meeting they moved on to.
    let preferences = crate::host::with_host(|h| h.hwnd).filter(|_| restart.restore_preferences);
    let editors: Vec<(String, HWND)> = crate::editor::handles()
        .into_iter()
        .chain(crate::recording::handles())
        .collect();
    let ours: Vec<HWND> = preferences
        .into_iter()
        .chain(editors.iter().map(|(_, hwnd)| *hwnd))
        .collect();
    let mut found = stacking(&ours);
    restart.preferences_stacking = preferences.and_then(|hwnd| found.remove(&(hwnd.0 as isize)));
    // And where each sits on screen, to reopen there at the same size.
    restart.window_frames = preferences
        .map(|hwnd| ("preferences".to_owned(), hwnd))
        .into_iter()
        .chain(editors.iter().cloned())
        .filter_map(|(key, hwnd)| Some((key, window_frame(hwnd)?)))
        .collect();
    restart.capture_stacking = editors
        .into_iter()
        .filter_map(|(id, hwnd)| Some((id, found.remove(&(hwnd.0 as isize))?)))
        .collect();
    let result = RESIDENT.with(|r| {
        let mut r = r.borrow_mut();
        let r = r.as_mut().ok_or("Captures is closing")?;
        let worker = r.updates.as_mut().ok_or("Updates are unavailable")?;
        let result = worker
            .launch_preview_install(restart)
            .map_err(|error| error.to_string());
        if result.is_err() {
            r.update_install = false;
        }
        result
    });
    match result {
        // The notice counts "Restarting in 3…" down and fades, then the loop
        // quits, which drains editors (drafts are kept) before the process
        // exits and releases the package lock the helper waits for.
        Ok(()) => {
            let hold = crate::update_notice::restart_hold();
            let scheduled = RESIDENT.with(|r| {
                let mut r = r.borrow_mut();
                let Some(r) = r.as_mut() else {
                    return false;
                };
                r.restart_quit_at = Some(Instant::now() + hold);
                true
            });
            if !scheduled {
                unsafe { PostQuitMessage(0) };
            }
        }
        // The worker now reports Update failed with the reason.
        Err(error) => eprintln!("Could not start the update: {error}"),
    }
}

fn run(options: &Options, action: Action) {
    match action {
        // A left click first dismisses a visible launch notice, as shipping.
        Action::LeftClick if crate::startup_notice::hide() => {}
        // Check for Updates checks now and shows the Updates card.
        // Shipping's `handle_tray_action`: an available or downloading
        // update shows its notice instead.
        Action::CheckUpdates
            if RESIDENT.with(|r| {
                r.borrow()
                    .as_ref()
                    .and_then(|r| r.updates.as_ref())
                    .is_some_and(|w| {
                        matches!(
                            w.status(),
                            CheckStatus::Available { .. }
                                | CheckStatus::Downloading { .. }
                                | CheckStatus::Verifying { .. }
                        )
                    })
            }) =>
        {
            sync_update_notice(true)
        }
        Action::CheckUpdates => {
            open_preferences(options);
            crate::host::with_host(|h| {
                h.update_step = Some(crate::updates::Step::Check);
                h.show_updates();
            });
        }
        // Opening Preferences checks the conflicts again, so its notes are current.
        Action::Preferences | Action::LeftClick => {
            open_preferences(options);
            recheck_shortcut_conflicts();
        }
        Action::Pressed => recheck_shortcut_conflicts(),
        Action::ChangeShortcut => {
            open_preferences(options);
            recheck_shortcut_conflicts();
            crate::host::with_host(|h| h.show_shortcuts());
        }
        Action::History => {
            if let Err(error) = crate::history::open(options, None) {
                show_error(&format!("Couldn't open Capture History: {error}"));
            }
        }
        Action::OpenOutputFolder => {
            let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
            let path = std::path::PathBuf::from(settings.output_directory);
            let opened = std::fs::create_dir_all(&path).and_then(|()| {
                std::process::Command::new("explorer.exe")
                    .arg(&path)
                    .spawn()
                    .map(drop)
            });
            if let Err(error) = opened {
                show_error(&format!("Could not open the save location: {error}"));
            }
        }
        Action::Quit => {
            // A downloaded update installs once Captures has exited, so the
            // next launch is already the new version.
            RESIDENT.with(|r| {
                if let Some(worker) = r.borrow_mut().as_mut().and_then(|r| r.updates.as_mut()) {
                    worker.install_on_quit();
                }
            });
            unsafe { PostQuitMessage(0) }
        }
        Action::NewCapture => new_capture(options, capture_error::Action::NewCapture, true),
        Action::CaptureRegion => new_capture(options, Screenshot(Target::Region), true),
        Action::CaptureWindow => new_capture(options, Screenshot(Target::Window), true),
        Action::CaptureDisplay => new_capture(options, Screenshot(Target::Display), true),
        Action::RecordRegion => new_capture(options, Record(Target::Region), true),
        Action::RecordWindow => new_capture(options, Record(Target::Window), true),
        Action::RecordDisplay => new_capture(options, Record(Target::Display), true),
        Action::SendFeedback => {
            if let Err(error) = crate::feedback::open(options) {
                eprintln!("couldn't open Send Feedback: {error}");
            }
        }
    }
}

/// Saved settings changed: every Captures window on this thread hears it as a
/// settings change, so History, the editors, Feedback and setup re-theme when
/// the appearance or accent changed in Preferences, as shipping's windows did
/// through the shared settings event. Each window compares its own look.
/// `WM_SETTINGCHANGE` cannot be posted, so it is sent; this runs outside every
/// window borrow.
fn retheme_windows() {
    unsafe extern "system" fn send(hwnd: HWND, _: LPARAM) -> BOOL {
        let mut class = [0u16; 32];
        let n = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
        if String::from_utf16_lossy(&class[..n]).starts_with("Captures") {
            unsafe { SendMessageW(hwnd, WM_SETTINGCHANGE, Some(WPARAM(0)), Some(LPARAM(0))) };
        }
        true.into()
    }
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(send), LPARAM(0));
    }
}

/// Register the saved capture shortcuts, or follow a change to them. Like
/// shipping, none are live until first-run setup finishes, and registering
/// takes over overlapping OS keys (Print Screen for Snipping Tool,
/// Win+Shift+S). While New Capture's bar is up every chord routes to it
/// (`capture::selector_generation`), which switches or recaptures in place.
fn sync_shortcuts(settings: &captures_settings::AppSettings) {
    RESIDENT.with(|r| {
        let mut r = r.borrow_mut();
        let Some(r) = r.as_mut() else { return };
        if !settings.onboarding_completed {
            r.shortcuts = None;
            return;
        }
        let result = match r.shortcuts.as_mut() {
            Some(shortcuts) => shortcuts.update(settings),
            None => CaptureShortcuts::new(settings, wake_on(r.thread)).map(|shortcuts| {
                r.shortcuts = Some(shortcuts);
                r.shortcuts_suspended = false;
            }),
        };
        // The shared error already says what failed.
        if let Err(error) = result {
            eprintln!("{error}");
        }
        // Shipping logs system-key takeover failures and keeps its bindings.
        if let Some(shortcuts) = r.shortcuts.as_mut() {
            for error in shortcuts.take_system_takeover().errors {
                eprintln!("{error}");
            }
        }
    });
}

/// Retry the chords another app held, as the tray menu is about to open.
fn recheck_shortcut_conflicts() {
    RESIDENT.with(|r| {
        let mut r = r.borrow_mut();
        let Some(r) = r.as_mut() else { return };
        if r.shortcuts_suspended {
            return;
        }
        if let Some(shortcuts) = r.shortcuts.as_mut()
            && let Err(error) = shortcuts.recheck_conflicts()
        {
            eprintln!("Could not check capture shortcuts again: {error}");
        }
    });
    show_shortcut_conflicts();
}

/// The shortcuts another app holds, in the tray and an open Preferences.
fn show_shortcut_conflicts() {
    let host_open = crate::host::exists();
    let conflicts = RESIDENT.with(|r| {
        let mut r = r.borrow_mut();
        let r = r.as_mut()?;
        let conflicts = r
            .shortcuts
            .as_ref()
            .map(CaptureShortcuts::conflicts)
            .unwrap_or_default();
        if r.last_conflicts
            .as_ref()
            .is_some_and(|(was_open, prev)| *was_open == host_open && prev == &conflicts)
        {
            return None;
        }
        let tray_changed = r
            .last_conflicts
            .as_ref()
            .is_none_or(|(_, prev)| prev != &conflicts);
        r.last_conflicts = Some((host_open, conflicts.clone()));
        if tray_changed && let Some(tray) = r.tray.as_mut() {
            tray.set_conflicts(conflicts.clone());
        }
        host_open.then_some(conflicts)
    });
    if let Some(conflicts) = conflicts {
        crate::host::set_shortcut_conflicts(&conflicts);
    }
}

/// Hidden recording controls keep New Capture as the chord that restores
/// them; the shared owner otherwise drops presses while a recording runs.
pub fn recording_hidden(hidden: bool) {
    RESIDENT.with(|r| {
        if let Ok(r) = r.try_borrow()
            && let Some(shortcuts) = r.as_ref().and_then(|r| r.shortcuts.as_ref())
        {
            shortcuts.set_restore_only(hidden);
        }
    });
}

/// Release the OS registrations while a Preferences recorder listens, and
/// restore them when it stops.
fn suspend_shortcuts(suspended: bool) {
    RESIDENT.with(|r| {
        let mut r = r.borrow_mut();
        let Some(r) = r.as_mut() else { return };
        if r.shortcuts_suspended == suspended {
            return;
        }
        let Some(shortcuts) = r.shortcuts.as_mut() else {
            return;
        };
        match shortcuts.set_suspended(suspended) {
            Ok(()) => r.shortcuts_suspended = suspended,
            Err(error) => eprintln!("Could not change capture shortcut registration: {error}"),
        }
    });
}

/// Shipping `app_reactivation` for a relaunch: focus the open window with
/// the highest priority (an editor, then History, then Preferences), or
/// open Preferences.
fn reactivate(options: &Options) {
    let editors: Vec<HWND> = crate::editor::windows()
        .into_iter()
        .chain(crate::recording::windows())
        .collect();
    let mut visible: Vec<_> = (0..editors.len()).map(PrimaryWindow::Editor).collect();
    let history = crate::history::with_history(|h| h.hwnd);
    if history.is_some() {
        visible.push(PrimaryWindow::App(AppWindow::History));
    }
    if crate::host::with_host(|h| h.hwnd).is_some() {
        visible.push(PrimaryWindow::App(AppWindow::Preferences));
    }
    let onboarded = captures_settings::load(&options.settings_file)
        .unwrap_or_default()
        .onboarding_completed;
    match app_windows::reactivation(onboarded, false, &visible) {
        Reactivation::Focus(PrimaryWindow::Editor(index)) => focus(editors[index]),
        Reactivation::Focus(PrimaryWindow::App(AppWindow::History)) => {
            if let Some(hwnd) = history {
                focus(hwnd);
            }
        }
        Reactivation::ShowSetup => open_setup(options),
        _ => open_preferences(options),
    }
}

/// A capture shortcut or tray row: first-run setup while it is unfinished,
/// else like shipping New Capture opens the bar on Region, Screenshot Region
/// and Window their bar-less selector, Screenshot Display the bar on Full
/// screen and the Record rows the bar in Record on their target.
fn new_capture(options: &Options, action: capture_error::Action, from_menu: bool) {
    use crate::capture::Target as T;
    // Captures is about to quit for an update restart: start nothing it
    // would cut short, as shipping refused captures while restarting.
    if RESIDENT.with(|r| {
        r.borrow()
            .as_ref()
            .is_some_and(|r| r.restart_quit_at.is_some())
    }) {
        return;
    }
    let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
    if !settings.onboarding_completed {
        return open_setup(options);
    }
    // A running recording owns the capture flow: bring its controls back.
    if crate::recorder::active() {
        return crate::recorder::restore();
    }
    // An open bar or selector switches in place or recaptures itself.
    if crate::capture::shortcut(action) {
        return;
    }
    let target = |target| match target {
        Target::Region => T::Region,
        Target::Window => T::Window,
        Target::Display => T::Display,
    };
    let (target, mode, direct) = match action {
        capture_error::Action::NewCapture => (T::Region, MenuMode::Screenshot, false),
        Screenshot(Target::Display) => (T::Display, MenuMode::Screenshot, false),
        Screenshot(t) => (target(t), MenuMode::Screenshot, true),
        Record(t) => (target(t), MenuMode::Recording, false),
    };
    open_capture(options, target, mode, direct, from_menu);
}

/// The recording controls' Screenshot: the bar on Region, where the running
/// take keeps Record locked.
pub fn recording_screenshot() {
    if let Some(options) = RESIDENT.with(|r| r.borrow().as_ref().map(|r| r.options.clone())) {
        open_capture(
            &options,
            crate::capture::Target::Region,
            MenuMode::Screenshot,
            false,
            false,
        );
    }
}

fn open_capture(
    options: &Options,
    target: crate::capture::Target,
    mode: MenuMode,
    direct: bool,
    from_menu: bool,
) {
    let Some(thread) = RESIDENT.with(|r| r.borrow().as_ref().map(|r| r.thread)) else {
        return;
    };
    // An idle tray released the device: a fast one for the overlay.
    crate::gfx::prewarm_overlay();
    // Shipping hides the mini previews before the snapshot, and closes the
    // Recording ready notice.
    crate::previews::set_suppressed(true);
    crate::recording_ready::hide();
    let wake = wake_on(thread);
    if let Err(error) = crate::capture::open(options, target, mode, direct, from_menu, wake) {
        show_error(&error);
    }
}

/// A saved screenshot: an open History reloads, auto-copy puts it on the
/// clipboard as PNG and `CF_DIB`, and its mini preview appears.
fn captured(options: &Options, artifact: captures_app::Artifact) {
    crate::history::with_history(|h| h.reload());
    let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
    let (copied, copy_failed) = if settings.auto_copy_to_clipboard {
        match copy_png(&artifact.image_path) {
            Ok(()) => (true, false),
            Err(error) => {
                eprintln!("Could not copy the screenshot: {error}");
                (false, true)
            }
        }
    } else {
        (false, false)
    };
    crate::previews::show(
        options,
        &artifact.entry,
        &artifact.preview_path,
        Some(artifact.image_path.as_path()),
        copied,
        copy_failed,
    );
}

struct ClipboardOffer {
    png: Arc<Vec<u8>>,
    png_rendered: bool,
    dib_rendered: bool,
}

/// The PNG behind this app's clipboard formats while it owns the clipboard.
/// The clipboard window's thread renders them from it, and drops the bytes
/// once both offered formats (`PNG` and `CF_DIB`) have been handed to Windows.
static CLIPBOARD_PNG: std::sync::Mutex<Option<ClipboardOffer>> = std::sync::Mutex::new(None);

/// The message-only window that owns the clipboard for [`copy_png`], on a
/// thread of its own: rendering `CF_DIB` decodes the PNG, 50–75 ms for a 4K
/// capture, and an app that reads every copy as it happens (WSLg's clipboard
/// sync, clipboard managers) asks right away, which on the UI thread stalled
/// whatever was animating there.
fn clipboard_window() -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW};
    let (sender, window) = channel();
    std::thread::Builder::new()
        .name("clipboard".into())
        .spawn(move || unsafe {
            let instance = GetModuleHandleW(None).ok().map(Into::into);
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(clipboard_proc),
                hInstance: instance.unwrap_or_default(),
                lpszClassName: w!("CapturesClipboard"),
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("CapturesClipboard"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                instance,
                None,
            )
            .ok();
            let _ = sender.send(hwnd.map(|hwnd| hwnd.0 as isize));
            if hwnd.is_some() {
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
            }
        })
        .ok()?;
    let hwnd = window.recv().ok().flatten()?;
    Some(HWND(hwnd as *mut _))
}

/// Put a PNG on the clipboard as PNG and `CF_DIB`, owned by the resident
/// app's clipboard window. Both are rendered when an app asks for them
/// (`WM_RENDERFORMAT`): clipboard data set up front stays allocated in this
/// process until another app takes the clipboard, which for a 4K capture
/// was a 32 MB DIB plus the PNG, and decoding the DIB took about 50 ms on
/// the UI thread before the mini preview showed.
pub fn copy_png(path: &std::path::Path) -> std::result::Result<(), String> {
    clipboard_owner().ok_or("The clipboard is unavailable")?;
    copy_png_bytes(std::fs::read(path).map_err(|e| e.to_string())?)
}

/// The resident app's clipboard window, which renders [`copy_png`]'s formats.
/// Created lazily on the first copy so the idle tray app keeps one fewer thread.
fn clipboard_owner() -> Option<HWND> {
    RESIDENT.with(|r| {
        let mut r = r.try_borrow_mut().ok()?;
        let r = r.as_mut()?;
        if r.clipboard.is_none() {
            r.clipboard = clipboard_window();
        }
        r.clipboard
    })
}

/// Whether [`copy_png_bytes`] can offer a copy (the resident app runs).
pub fn can_defer_copy() -> bool {
    RESIDENT.with(|r| r.try_borrow().ok().is_some_and(|r| r.is_some()))
}

/// [`copy_png`] for an encoded PNG already in memory (an edited image).
pub fn copy_png_bytes(png: Vec<u8>) -> std::result::Result<(), String> {
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW, SetClipboardData,
    };
    let owner = clipboard_owner().ok_or("The clipboard is unavailable")?;
    image::ImageReader::new(std::io::Cursor::new(&png))
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_dimensions()
        .map_err(|e| e.to_string())?;
    unsafe {
        // An app may still hold the clipboard open while the clipboard
        // thread renders the last copy for it.
        let mut tries = 0;
        while let Err(error) = OpenClipboard(Some(owner)) {
            tries += 1;
            if tries == 20 {
                return Err(error.message().to_string());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let png_format = RegisterClipboardFormatW(w!("PNG"));
        let result = EmptyClipboard().map(|()| {
            *CLIPBOARD_PNG.lock().unwrap_or_else(|e| e.into_inner()) = Some(ClipboardOffer {
                png: Arc::new(png),
                png_rendered: false,
                dib_rendered: false,
            });
            // A delayed format returns a NULL handle even when it is
            // offered, which windows-rs reports as an error, so check that
            // both formats are on the clipboard instead.
            let _ = SetClipboardData(png_format, None);
            let _ = SetClipboardData(CF_DIB, None);
            IsClipboardFormatAvailable(png_format).is_ok()
                && IsClipboardFormatAvailable(CF_DIB).is_ok()
        });
        let _ = CloseClipboard();
        match result {
            Ok(true) => {
                COPIES.set(COPIES.get() + 1);
                Ok(())
            }
            Ok(false) => Err("The clipboard did not take the screenshot".into()),
            Err(e) => Err(e.message().to_string()),
        }
    }
}

/// Whether the clipboard still holds `copy`, a [`copies`] count taken right
/// after it was offered: another app's copy, or clearing the clipboard,
/// takes ownership from the resident clipboard window, and an editor or
/// History copy replaces it. `None` while that cannot be checked right now.
pub fn owns_clipboard(copy: u64) -> Option<bool> {
    let owner = RESIDENT.with(|r| Some(r.try_borrow().ok()?.as_ref()?.clipboard))?;
    let current = unsafe { windows::Win32::System::DataExchange::GetClipboardOwner() };
    Some(
        COPIES.get() == copy
            && owner.is_some_and(|owner| current.is_ok_and(|current| current == owner)),
    )
}

/// How many copies [`copy_png_bytes`] has offered.
pub fn copies() -> u64 {
    COPIES.get()
}

/// `CF_DIB`, which the `windows` crate leaves to `Win32_System_Ole`.
const CF_DIB: u32 = 8;

/// One delayed format from the PNG `copy_png` offered, on the clipboard
/// window's thread. The clipboard is open, by the app asking or by
/// `WM_RENDERALLFORMATS`.
fn render_clipboard(format: u32) {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{RegisterClipboardFormatW, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    let Some(png) = CLIPBOARD_PNG
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|offer| Arc::clone(&offer.png))
    else {
        return;
    };
    let png_format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    let is_dib = format == CF_DIB;
    let bytes = if is_dib {
        match image::load_from_memory(&png) {
            Ok(image) => crate::editor::dib(&image.into_rgba8()),
            Err(_) => return,
        }
    } else if format == png_format {
        png.to_vec()
    } else {
        return;
    };
    let placed = unsafe {
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else {
            return;
        };
        let target = GlobalLock(memory).cast::<u8>();
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            return;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
        let _ = GlobalUnlock(memory);
        if SetClipboardData(format, Some(HANDLE(memory.0))).is_err() {
            let _ = GlobalFree(Some(memory));
            false
        } else {
            true
        }
    };
    if placed {
        let mut slot = CLIPBOARD_PNG.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(offer) = slot.as_mut()
            && Arc::ptr_eq(&offer.png, &png)
        {
            if is_dib {
                offer.dib_rendered = true;
            } else {
                offer.png_rendered = true;
            }
            if offer.png_rendered && offer.dib_rendered {
                *slot = None;
            }
        }
    }
}

unsafe extern "system" fn clipboard_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardOwner, OpenClipboard, RegisterClipboardFormatW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, WM_DESTROY, WM_DESTROYCLIPBOARD, WM_RENDERALLFORMATS, WM_RENDERFORMAT,
    };
    match msg {
        WM_RENDERFORMAT => render_clipboard(wp.0 as u32),
        WM_RENDERALLFORMATS => unsafe {
            if OpenClipboard(Some(hwnd)).is_ok() {
                if GetClipboardOwner().ok() == Some(hwnd) {
                    render_clipboard(RegisterClipboardFormatW(w!("PNG")));
                    render_clipboard(CF_DIB);
                }
                let _ = CloseClipboard();
            }
        },
        WM_DESTROYCLIPBOARD => *CLIPBOARD_PNG.lock().unwrap_or_else(|e| e.into_inner()) = None,
        // `stop` closed it: end its thread.
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// Capture failures use a system message box until the native error surface
/// is ported.
pub fn show_error(message: &str) {
    eprintln!("{message}");
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("Captures"),
            MB_OK | MB_ICONERROR,
        );
    }
}
