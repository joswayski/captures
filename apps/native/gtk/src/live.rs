//! `--live`: Captures as the resident app rather than one fixture window.
//!
//! The first launch for a profile wins the shared `captures_app::instance`
//! election and stays running without a window; later launches forward
//! their files (or a bare relaunch) to it and exit before GTK starts.
//! Windows open as shipping's `interactive_launch_action` and
//! `app_reactivation` decide.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use captures_app::app_windows::{self, AppWindow, InteractiveLaunch, PrimaryWindow, Reactivation};
use captures_app::instance::{Instance, Launch, OpenRequest};
use captures_app::shortcuts::{CaptureShortcut, CaptureShortcuts};
use gtk::prelude::*;
use gtk::{gio, glib};

use crate::{Host, emit};

thread_local! {
    /// The resident host, for instance wakes and tray events scheduled from
    /// other threads.
    static HOST: RefCell<Weak<Host>> = RefCell::default();
    /// Watches the settings file so the tray and global shortcuts follow
    /// saved shortcuts.
    static SETTINGS: RefCell<Option<gio::FileMonitor>> = RefCell::default();
    /// The shared global capture shortcuts (X11 keys or the Wayland
    /// GlobalShortcuts portal), once setup is finished.
    static SHORTCUTS: RefCell<Option<CaptureShortcuts>> = RefCell::default();
    /// Active in-app drag icon geometry so the editor's "Place on top" glow
    /// can hug the dragged preview itself.
    static DRAG_PREVIEW: std::cell::Cell<Option<DragPreviewGeometry>> =
        const { std::cell::Cell::new(None) };
    /// True when the active file drag landed on one of Captures' own windows
    /// (such as the Screenshot Editor), so mini previews retain the card.
    static APP_DROP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Logical size and cursor hotspot of an active in-app drag preview icon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DragPreviewGeometry {
    pub width: f64,
    pub height: f64,
    pub hot_x: f64,
    pub hot_y: f64,
}

/// A tray menu row, on the main loop. Until setup finishes, every row but
/// Quit shows setup, as shipping.
pub fn tray_action(action: crate::tray::Action) {
    if let Some(host) = HOST.with(|resident| resident.borrow().upgrade()) {
        if action != crate::tray::Action::Quit && !onboarded(&host) {
            host.show_setup();
            return;
        }
        crate::tray::run(&host, action);
    }
}

/// Run before GTK, workers or windows start. `None` means another process
/// already owns this profile and accepted `open` (empty for a relaunch).
pub fn elect(history_root: &Path, open: &[PathBuf]) -> std::io::Result<Option<Instance>> {
    let request = OpenRequest::from_paths(open.to_vec())?;
    Ok(match Instance::start(history_root, request)? {
        Launch::Primary(instance) => Some(instance),
        Launch::Forwarded => None,
    })
}

/// Make `host` the resident app: keep running with no window, receive
/// forwarded launches, and show the window shipping shows at launch.
pub fn start(
    host: &Rc<Host>,
    instance: Instance,
    quiet: bool,
    opening_files: bool,
    update: Update,
) {
    *host.resident.borrow_mut() = Some(host.app.hold());
    HOST.with(|resident| *resident.borrow_mut() = Rc::downgrade(host));
    // The wake runs on the IPC worker; drain on the main loop, never inside
    // `set_wake` itself.
    instance.set_wake(|| {
        glib::MainContext::default().invoke(|| {
            glib::idle_add_local_once(drain);
        })
    });
    *host.instance.borrow_mut() = Some(instance);
    // Diagnostics belong to the elected primary only.
    match captures_app::crash::Session::start(&host.history_root) {
        Ok(session) => *host.crash.borrow_mut() = Some(std::sync::Arc::new(session)),
        Err(error) => eprintln!("{error} Capture remains available."),
    }
    let settings = captures_settings::load(&host.settings_file).unwrap_or_default();
    let tray = crate::tray::start(&settings);
    // Without a tray a windowless app is unreachable: open Preferences, and
    // let closing the last window quit, as the wgpu host.
    let tray_missing = tray.is_none();
    *host.tray.borrow_mut() = tray;
    if tray_missing {
        host.resident.borrow_mut().take();
    }
    sync_shortcuts(host, &settings);
    // Settings save atomically (a rename over the file): react to any event,
    // once per main-loop pass.
    let file = gio::File::for_path(&host.settings_file);
    if let Ok(monitor) =
        file.monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
    {
        let weak = Rc::downgrade(host);
        let queued = Rc::new(std::cell::Cell::new(false));
        monitor.connect_changed(move |_, _, _, _| {
            if queued.replace(true) {
                return;
            }
            let (weak, queued) = (weak.clone(), queued.clone());
            glib::idle_add_local_once(move || {
                queued.set(false);
                if let Some(host) = weak.upgrade() {
                    let settings = captures_settings::load(&host.settings_file).unwrap_or_default();
                    if let Some(tray) = host.tray.borrow_mut().as_mut() {
                        tray.update(&settings);
                    }
                    sync_shortcuts(&host, &settings);
                    host.apply_preview_settings(&settings);
                }
            });
        });
        SETTINGS.with(|watch| *watch.borrow_mut() = Some(monitor));
    }
    // An installed Preview checks for updates at launch and every 5 minutes.
    crate::updates::start(host);
    // An update restart is a quiet launch, as shipping: the launch notice
    // says Captures is back, and `restore` reopens only what was open
    // before; unfinished setup still shows.
    let quiet = quiet || update.restart.is_some();
    let launch = app_windows::interactive_launch(onboarded(host), quiet, opening_files, false);
    // A visible launch after an unclean exit opens Send Feedback with the
    // local review, as the wgpu host; nothing is sent or added unasked.
    let review = !quiet
        && launch.is_some_and(|launch| launch != InteractiveLaunch::Setup)
        && host
            .crash
            .borrow()
            .as_ref()
            .is_some_and(|session| session.preview().is_some());
    emit(
        "launch",
        serde_json::json!({"action": launch.map(|launch| format!("{launch:?}")),
        "crashReview": review}),
    );
    if review {
        host.show_feedback();
    }
    match launch {
        Some(InteractiveLaunch::Setup) => {
            host.show_setup();
        }
        Some(InteractiveLaunch::Preferences | InteractiveLaunch::StartupNoticeAndPreferences) => {
            host.show_preferences();
        }
        Some(InteractiveLaunch::StartupNotice) if tray_missing => {
            host.show_preferences();
        }
        // A quiet launch into the tray says so for 5 s.
        Some(InteractiveLaunch::StartupNotice) => {
            host.show_startup_notice(captures_app::tray_notice::STARTUP_NOTICE_AUTOSTART_VISIBLE);
        }
        None => {}
    }
    if let Some(restart) = &update.restart {
        crate::updates::restore(host, restart);
    }
    if let Some(acknowledgement) = update.health {
        crate::updates::acknowledge(host, acknowledgement);
    }
}

/// An update's startup handoff for the elected primary.
#[derive(Default)]
pub struct Update {
    /// The installer's or recovery companion's readiness file.
    pub health: Option<captures_app::updater::HealthAcknowledgement>,
    /// Windows to reopen after an update restart.
    pub restart: Option<captures_app::updater::RestartIntent>,
}

/// Stop accepting forwarded launches and release the profile.
pub fn stop(host: &Host) {
    host.stopping.set(true);
    // Release each borrow before `close`: the windows' close-request
    // handlers borrow the same slots.
    let recording_ready = host.recording_ready.borrow_mut().take();
    if let Some(window) = recording_ready {
        window.close();
    }
    let startup_notice = host.startup_notice.borrow_mut().take();
    if let Some(window) = startup_notice {
        window.close();
    }
    // `GApplication::quit` destroys windows without `close-request`, which is
    // where an editor commits its open label and flushes its draft. Close the
    // editors first so tray Quit, SIGTERM (logout) and `--quit-after` keep
    // unsaved edits, as the update install already does.
    let editors: Vec<_> = host
        .editors
        .borrow()
        .iter()
        .map(|(_, editor)| editor.window.clone())
        .chain(
            host.recordings
                .borrow()
                .iter()
                .map(|(_, editor)| editor.window.clone()),
        )
        .collect();
    for window in editors {
        window.close();
    }
    let recorder = host.recorder.borrow_mut().take();
    if let Some(recorder) = recorder {
        recorder.shutdown();
    }
    SETTINGS.with(|watch| watch.borrow_mut().take());
    // Joined while the election is still held.
    crate::updates::stop();
    SHORTCUTS.with(|shortcuts| shortcuts.borrow_mut().take());
    host.tray.borrow_mut().take();
    // Mark a clean exit before releasing the profile election.
    if let Some(session) = host.crash.borrow_mut().take()
        && let Err(error) = session.clean_exit()
    {
        eprintln!("{error}");
    }
    host.instance.borrow_mut().take();
    host.resident.borrow_mut().take();
}

/// Register the saved capture shortcuts, or follow a change to them. Like
/// shipping, none are live until first-run setup finishes.
fn sync_shortcuts(host: &Rc<Host>, settings: &captures_settings::AppSettings) {
    SHORTCUTS.with(|cell| {
        let mut owner = cell.borrow_mut();
        if !settings.onboarding_completed {
            owner.take();
            return;
        }
        let wake = || {
            glib::MainContext::default().invoke(|| {
                glib::idle_add_local_once(drain_shortcuts);
            });
        };
        let result = match owner.as_mut() {
            Some(shortcuts) => shortcuts.update(settings),
            None if crate::capture::wayland(host) => CaptureShortcuts::new_wayland(settings, wake)
                .map(|shortcuts| {
                    *owner = Some(shortcuts);
                }),
            None => CaptureShortcuts::new(settings, wake).map(|shortcuts| {
                *owner = Some(shortcuts);
            }),
        };
        // Shipping logs system-key takeover failures and keeps its bindings.
        if let Some(shortcuts) = owner.as_mut() {
            for error in shortcuts.take_system_takeover().errors {
                eprintln!("{error}");
            }
        }
        emit(
            "shortcuts",
            serde_json::json!({"ok": result.is_ok(), "error": result.err()}),
        );
    });
    show_shortcut_conflicts(host);
}

/// Retry the chords another app held, as Preferences opens, so a chord the
/// other app gave up works again and the notes are current.
pub(crate) fn recheck_shortcut_conflicts(host: &Rc<Host>) {
    SHORTCUTS.with(|cell| {
        if let Some(shortcuts) = cell.borrow_mut().as_mut()
            && let Err(error) = shortcuts.recheck_conflicts()
        {
            eprintln!("Could not check capture shortcuts again: {error}");
        }
    });
    show_shortcut_conflicts(host);
}

/// The shortcuts another app holds (X11 grabs; the Wayland portal reports
/// none), in the tray and an open Preferences.
fn show_shortcut_conflicts(host: &Rc<Host>) {
    let conflicts = SHORTCUTS
        .with(|cell| cell.borrow().as_ref().map(CaptureShortcuts::conflicts))
        .unwrap_or_default();
    if !conflicts.is_empty() {
        emit(
            "shortcut-conflicts",
            serde_json::json!({"actions": conflicts.iter().map(|a| a.id()).collect::<Vec<_>>()}),
        );
    }
    let paths = conflicts
        .iter()
        .map(|action| match action {
            CaptureShortcut::NewCapture => "new_capture_shortcut",
            CaptureShortcut::Region => "region_shortcut",
            CaptureShortcut::Window => "window_shortcut",
            CaptureShortcut::Display => "display_shortcut",
            CaptureShortcut::RecordRegion => "recording.video_shortcut",
            CaptureShortcut::RecordWindow => "recording.window_shortcut",
            CaptureShortcut::RecordDisplay => "recording.display_shortcut",
        })
        .map(str::to_owned)
        .collect();
    crate::preferences::set_shortcut_conflicts(paths);
    if let Some(tray) = host.tray.borrow_mut().as_mut() {
        tray.set_conflicts(conflicts);
    }
}

/// While New Capture selects, the shared routes hand it every chord
/// despite the running capture flow; `None` once it closes or confirms.
pub(crate) fn route_shortcuts_to_selector(generation: Option<u64>) {
    SHORTCUTS.with(|cell| {
        if let Some(shortcuts) = cell.borrow().as_ref() {
            shortcuts.set_selector_generation(generation);
        }
    });
}

/// A file drag out of a mini preview or History started or ended, so capture
/// shortcuts keep working while it holds the X11 keyboard.
pub(crate) fn file_drag(active: bool) {
    if active {
        APP_DROP.with(|cell| cell.set(false));
    } else {
        DRAG_PREVIEW.with(|cell| cell.set(None));
    }
    SHORTCUTS.with(|cell| {
        if let Some(shortcuts) = cell.borrow().as_ref() {
            shortcuts.watch_keyboard(active);
        }
    });
}

/// Record that an in-process Captures window accepted the current file drop.
pub(crate) fn mark_app_drop() {
    APP_DROP.with(|cell| cell.set(true));
}

/// Consume whether an in-process Captures window accepted the file drop.
pub(crate) fn take_app_drop() -> bool {
    APP_DROP.with(|cell| cell.replace(false))
}

/// Record the logical size and cursor hotspot of the active in-app drag icon.
pub(crate) fn set_file_drag_preview(preview: Option<DragPreviewGeometry>) {
    DRAG_PREVIEW.with(|cell| cell.set(preview));
}

/// Logical size and cursor hotspot of the active in-app drag icon, if any.
pub(crate) fn file_drag_preview() -> Option<DragPreviewGeometry> {
    DRAG_PREVIEW.with(|cell| cell.get())
}

/// A hidden HUD retains New Capture as its restoration chord.
pub(crate) fn recording_hidden(hidden: bool) {
    SHORTCUTS.with(|cell| {
        if let Some(shortcuts) = cell.borrow().as_ref() {
            shortcuts.set_restore_only(hidden);
        }
    });
}

/// Suspend global shortcuts while a Preferences shortcut recorder is active so
/// pressing an already-bound chord records it instead of firing a capture.
pub(crate) fn suspend_shortcuts(suspended: bool) {
    SHORTCUTS.with(|cell| {
        if let Some(shortcuts) = cell.borrow_mut().as_mut()
            && let Err(error) = shortcuts.set_suspended(suspended)
        {
            eprintln!("Could not update capture shortcut suspension: {error}");
        }
    });
}

/// The desktop's description of the New Capture trigger once the
/// GlobalShortcuts portal has bound it; `None` before then or off the portal.
pub(crate) fn portal_new_capture_trigger() -> Option<String> {
    SHORTCUTS.with(|cell| match cell.borrow().as_ref()?.portal_status()? {
        captures_app::shortcuts::PortalShortcutStatus::Bound { mut triggers, .. } => {
            triggers.remove(CaptureShortcut::NewCapture.id())
        }
        _ => None,
    })
}

/// Run queued shortcut presses on the main loop.
fn drain_shortcuts() {
    let Some(host) = HOST.with(|resident| resident.borrow().upgrade()) else {
        return;
    };
    while let Some(action) = SHORTCUTS.with(|cell| cell.borrow().as_ref()?.next_action()) {
        emit("shortcut", serde_json::json!({"action": action.id()}));
        use captures_app::capture_error::{Action, Target};
        host.capture_action(match action {
            CaptureShortcut::Display => Action::Screenshot(Target::Display),
            CaptureShortcut::Region => Action::Screenshot(Target::Region),
            CaptureShortcut::Window => Action::Screenshot(Target::Window),
            CaptureShortcut::NewCapture => Action::NewCapture,
            CaptureShortcut::RecordRegion => Action::Record(Target::Region),
            CaptureShortcut::RecordWindow => Action::Record(Target::Window),
            CaptureShortcut::RecordDisplay => Action::Record(Target::Display),
        });
    }
}

fn onboarded(host: &Host) -> bool {
    captures_settings::load(&host.settings_file)
        .unwrap_or_default()
        .onboarding_completed
}

/// Handle queued forwarded launches, at most 32 per main-loop pass.
fn drain() {
    let Some(host) = HOST.with(|resident| resident.borrow().upgrade()) else {
        return;
    };
    for _ in 0..32 {
        let next = {
            let instance = host.instance.borrow();
            let Some(instance) = instance.as_ref() else {
                return;
            };
            instance.next_request()
        };
        match next {
            Ok(Some(request)) if request.paths.is_empty() => {
                reactivate(&host);
                emit("instance-relaunch", serde_json::json!({}));
            }
            Ok(Some(request)) => {
                emit(
                    "instance-request",
                    serde_json::json!({"paths": request.paths.len()}),
                );
                host.open_media(request.paths);
            }
            Ok(None) => return,
            Err(error) => {
                host.show_error(&format!("Native instance forwarding failed: {error}"));
                return;
            }
        }
    }
    glib::idle_add_local_once(drain);
}

/// Shipping `app_reactivation` for a bare relaunch: focus the open window
/// with the highest priority (an editor before History before
/// Preferences), or open Preferences.
fn reactivate(host: &Rc<Host>) {
    if host.restore_recording_controls() {
        return;
    }
    let editors: Vec<gtk::ApplicationWindow> = host
        .editors
        .borrow()
        .iter()
        .map(|(_, editor)| editor.window.clone())
        .chain(
            host.recordings
                .borrow()
                .iter()
                .map(|(_, editor)| editor.window.clone()),
        )
        .collect();
    let mut visible: Vec<_> = (0..editors.len()).map(PrimaryWindow::Editor).collect();
    if host.setup.borrow().is_some() {
        visible.push(PrimaryWindow::App(AppWindow::Setup));
    }
    if host.history.borrow().is_some() {
        visible.push(PrimaryWindow::App(AppWindow::History));
    }
    if host.preferences.borrow().is_some() {
        visible.push(PrimaryWindow::App(AppWindow::Preferences));
    }
    match app_windows::reactivation(onboarded(host), false, &visible) {
        Reactivation::Focus(PrimaryWindow::Editor(index)) => editors[index].present(),
        Reactivation::Focus(PrimaryWindow::App(AppWindow::History)) => {
            host.show_history();
        }
        Reactivation::Focus(PrimaryWindow::App(AppWindow::Setup)) | Reactivation::ShowSetup => {
            host.show_setup();
        }
        Reactivation::Focus(PrimaryWindow::App(AppWindow::Preferences))
        | Reactivation::ShowPreferences
        | Reactivation::RestoreRecordingControls => {
            host.show_preferences();
        }
    }
}
