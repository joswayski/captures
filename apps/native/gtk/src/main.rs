//! Captures' Linux host on GTK4: OS text, input and AT-SPI with Captures'
//! own token-drawn surfaces and controls. Runs beside the wgpu workbench
//! until it passes the feature, screenshot, performance and accessibility
//! gates in `docs/native-rewrite.md`.
mod capture;
mod capture_bar;
mod countdown;
mod editor;
mod feedback;
mod history;
mod live;
mod notices;
mod onboarding;
mod preferences;
mod previews;
mod recording;
mod recording_controls;
mod selector;
mod style;
mod switch;
mod system_look;
mod tokens;
mod tray;
mod updates;
mod wake;
mod widgets;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gio, glib, graphene};

const USAGE: &str = "captures-gtk [--scene preferences|history|editor|recording|preview|feedback|setup|update|startup] [--artifact ID] [--appearance light|dark]\n\
  [--update available|single|closing|manual|downloading|restarting|error|checking|up-to-date] [--dust-at MS]\n\
  [--update-card idle|checking|current|available|closing|manual|downloading|verifying|restarting|failed|check-failed]\n\
  [--update-live available|closing|manual|downloading|verifying|installing|failed|check-failed] [--update-script available|retry]\n\
  [--settings-file PATH] [--history-root PATH] [--size WxH] [--feedback-endpoint URL]\n\
  [--screenshot OUT.png] [--find QUERY] [--count N] [--drag frosted|dock|well|dock-close|close|reorder] [--exercise] [--quit-after SECONDS]\n\
  [--open-media PATH]... [-- FILE...]\n\
  --live [--captures-autostart] [--capture display|region|window|new|record-display|record-region|record-window] [--history-root PATH] [--settings-file PATH] [--open-media PATH]... [-- FILE...]\n\
  --live --native-update-ready-file ABSOLUTE_PATH --native-update-ready-token UUID_V4 (update relaunches only)\n\
  record-display records the display under the pointer (X11) or through the ScreenCast portal (Wayland).";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scene {
    Preferences,
    History,
    Editor,
    Recording,
    Preview,
    Feedback,
    Setup,
    /// The update notice on a shared `update_notice::fixture` status.
    Update,
    /// The launch notice.
    Startup,
    /// The Recording ready notice for `--artifact`.
    RecordingReady,
}

impl Scene {
    fn name(self) -> &'static str {
        match self {
            Scene::Preferences => "preferences",
            Scene::History => "history",
            Scene::Editor => "editor",
            Scene::Recording => "recording",
            Scene::Preview => "preview",
            Scene::Feedback => "feedback",
            Scene::Setup => "setup",
            Scene::Update => "update",
            Scene::Startup => "startup",
            Scene::RecordingReady => "recording-ready",
        }
    }
}

struct Options {
    scene: Scene,
    appearance: Option<String>,
    settings_file: PathBuf,
    history_root: Option<PathBuf>,
    artifact: Option<String>,
    screenshot: Option<PathBuf>,
    /// Preferences opens Find with this query.
    find: Option<String>,
    /// Preferences opens on this capture-menu link's row (`--preference-target`).
    preference_target: Option<captures_app::capture_menu::PreferenceTarget>,
    /// Where Send feedback posts; without it the form is a fixture.
    feedback_endpoint: Option<String>,
    size: Option<(i32, i32)>,
    /// How many of the newest entries `--scene preview` restores.
    count: usize,
    exercise: bool,
    quit_after: Option<Duration>,
    /// Open With: files to import into History and edit.
    open: Vec<PathBuf>,
    /// `--scene` was given; without it, files open only their editors.
    scene_given: bool,
    settings_given: bool,
    /// Run as the resident app (`live.rs`).
    live: bool,
    /// `--captures-autostart`: a quiet launch that opens no window.
    quiet: bool,
    /// `--capture display|region|window|…`: start that capture once the
    /// live app is ready.
    capture: Option<tray::Action>,
    /// `--update NAME`: the fixture status `--scene update` shows.
    update: String,
    /// `--update-card NAME`: a Preview Updates card fixture in Preferences.
    update_card: Option<updates::Card>,
    /// `--update-live NAME`: `--scene update` on a live worker state.
    update_live: Option<String>,
    /// `--update-script NAME`: a development `--live` app's scripted
    /// update source (`updates::LIVE_SCRIPTS`).
    update_script: Option<String>,
    /// `--native-update-ready-file` and `--native-update-ready-token` from
    /// the update helper, or the startup recovery companion's own file.
    health: Option<captures_app::updater::HealthAcknowledgement>,
    /// `--drag KIND`: `--scene preview` held in one frame of a drag.
    drag: Option<String>,
    /// `--dust-at MS`: `--scene update --update restarting` held this long
    /// into the restart dust.
    dust_at: Option<f64>,
}

/// `--drag` kinds (`previews::Previews::drag_fixture`).
const DRAG_FIXTURES: [&str; 6] = ["frosted", "dock", "well", "dock-close", "close", "reorder"];

fn parse(args: impl Iterator<Item = String>) -> Result<Options, String> {
    parse_args(args, captures_app::preview_channel::version().is_some())
}

/// [`parse`] for a Preview build (`preview`) or a development build.
fn parse_args(args: impl Iterator<Item = String>, preview: bool) -> Result<Options, String> {
    let mut options = Options {
        scene: Scene::Preferences,
        appearance: None,
        settings_file: captures_settings::default_native_settings_path(),
        history_root: None,
        artifact: None,
        screenshot: None,
        find: None,
        preference_target: None,
        feedback_endpoint: None,
        size: None,
        count: 2,
        exercise: false,
        quit_after: None,
        open: Vec::new(),
        scene_given: false,
        settings_given: false,
        // An installed Preview is the resident app, as its launchers expect.
        live: preview,
        quiet: false,
        capture: None,
        update: "available".into(),
        update_card: None,
        update_live: None,
        update_script: None,
        health: None,
        drag: None,
        dust_at: None,
    };
    let (mut ready_file, mut ready_token) = (None, None);
    let mut args = args.skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--scene" => {
                options.scene_given = true;
                options.scene = match value()?.as_str() {
                    "preferences" => Scene::Preferences,
                    "history" => Scene::History,
                    "editor" => Scene::Editor,
                    "recording" => Scene::Recording,
                    "preview" => Scene::Preview,
                    "feedback" => Scene::Feedback,
                    "setup" => Scene::Setup,
                    "update" => Scene::Update,
                    "startup" => Scene::Startup,
                    "recording-ready" => Scene::RecordingReady,
                    other => return Err(format!("unsupported scene {other}")),
                }
            }
            "--artifact" => options.artifact = Some(value()?),
            "--update" => {
                let name = value()?;
                if !captures_app::update_notice::FIXTURES.contains(&name.as_str()) {
                    return Err(format!("unknown update fixture {name}"));
                }
                options.update = name;
            }
            "--update-card" => {
                let name = value()?;
                options.update_card = Some(updates::fixture(&name).ok_or_else(|| {
                    format!(
                        "unknown update card fixture {name}; one of {}",
                        updates::FIXTURES.join(", ")
                    )
                })?);
            }
            "--update-live" => {
                let name = value()?;
                if !updates::LIVE_FIXTURES.contains(&name.as_str()) {
                    return Err(format!(
                        "unknown live update fixture {name}; one of {}",
                        updates::LIVE_FIXTURES.join(", ")
                    ));
                }
                options.update_live = Some(name);
            }
            "--update-script" => {
                let name = value()?;
                if !updates::LIVE_SCRIPTS.contains(&name.as_str()) {
                    return Err(format!(
                        "unknown update script {name}; one of {}",
                        updates::LIVE_SCRIPTS.join(", ")
                    ));
                }
                options.update_script = Some(name);
            }
            "--native-update-ready-file" if ready_file.is_none() => {
                ready_file = Some(PathBuf::from(value()?));
            }
            "--native-update-ready-token" if ready_token.is_none() => {
                ready_token = Some(value()?);
            }
            "--native-update-ready-file" | "--native-update-ready-token" => {
                return Err(format!("duplicate {flag}"));
            }
            "--appearance" => options.appearance = Some(value()?),
            "--settings-file" => {
                options.settings_given = true;
                options.settings_file = value()?.into();
            }
            "--live" => options.live = true,
            "--captures-autostart" => options.quiet = true,
            "--capture" => {
                options.capture = Some(match value()?.as_str() {
                    "display" => tray::Action::CaptureDisplay,
                    "region" => tray::Action::CaptureRegion,
                    "window" => tray::Action::CaptureWindow,
                    "new" => tray::Action::NewCapture,
                    "record-display" => tray::Action::RecordDisplay,
                    "record-region" => tray::Action::RecordRegion,
                    "record-window" => tray::Action::RecordWindow,
                    other => return Err(format!("unsupported capture {other}")),
                })
            }
            "--history-root" => options.history_root = Some(value()?.into()),
            "--screenshot" => options.screenshot = Some(value()?.into()),
            "--find" => options.find = Some(value()?),
            "--preference-target" => {
                let id = value()?;
                options.preference_target = Some(
                    captures_app::capture_menu::PreferenceTarget::from_id(&id)
                        .ok_or_else(|| format!("unknown preference target {id}"))?,
                );
            }
            "--feedback-endpoint" => options.feedback_endpoint = Some(value()?),
            "--open-media" => options.open.push(value()?.into()),
            // Everything after `--` is a local path (Open With).
            "--" => options.open.extend(args.by_ref().map(PathBuf::from)),
            "--count" => options.count = value()?.parse().map_err(|_| "bad --count")?,
            "--dust-at" => {
                let ms = value()?.parse::<f64>().map_err(|_| "bad --dust-at")?;
                if !(0. ..=captures_app::preview_motion::DUST_CLIP_MS).contains(&ms) {
                    return Err("--dust-at takes 0 to 2550 milliseconds".into());
                }
                options.dust_at = Some(ms);
            }
            "--drag" => {
                let kind = value()?;
                if !DRAG_FIXTURES.contains(&kind.as_str()) {
                    return Err(format!("unknown --drag {kind}"));
                }
                options.drag = Some(kind);
            }
            "--exercise" => options.exercise = true,
            "--quit-after" => {
                let seconds: f64 = value()?.parse().map_err(|_| "bad --quit-after")?;
                if seconds.is_nan() || seconds <= 0. {
                    return Err("--quit-after must be positive".into());
                }
                options.quit_after = Some(Duration::from_secs_f64(seconds));
            }
            "--size" => {
                let size = value()?;
                let (w, h) = size.split_once('x').ok_or("--size is WIDTHxHEIGHT")?;
                options.size = Some((
                    w.parse().map_err(|_| "bad width")?,
                    h.parse().map_err(|_| "bad height")?,
                ));
            }
            "--help" => return Err(USAGE.into()),
            // The installed desktop entry's `%U`: local paths or file URIs.
            path if preview && !path.starts_with('-') => {
                options
                    .open
                    .push(captures_app::preview_channel::local_media_path(
                        path.into(),
                    )?);
            }
            _ => return Err(format!("unknown argument {flag}\n{USAGE}")),
        }
    }
    if options.live
        && (options.scene_given
            || options.screenshot.is_some()
            || options.exercise
            || options.artifact.is_some())
    {
        return Err(
            "--live opens windows itself; drop --scene, --artifact, --screenshot and --exercise"
                .into(),
        );
    }
    if (options.quiet || options.capture.is_some()) && !options.live {
        return Err("--captures-autostart and --capture need --live".into());
    }
    if matches!(
        options.scene,
        Scene::Editor | Scene::Recording | Scene::RecordingReady
    ) && options.artifact.is_none()
    {
        return Err(format!(
            "--scene {} needs --artifact ID",
            options.scene.name()
        ));
    }
    if options.update_card.is_some() && (options.live || options.scene != Scene::Preferences) {
        return Err("--update-card renders the Preferences fixture only".into());
    }
    if options.drag.is_some() && (options.live || options.scene != Scene::Preview) {
        return Err("--drag renders --scene preview only".into());
    }
    if options.dust_at.is_some()
        && (options.live || options.scene != Scene::Update || options.update != "restarting")
    {
        return Err("--dust-at renders --scene update --update restarting only".into());
    }
    if options.update_live.is_some() && (options.live || options.scene != Scene::Update) {
        return Err("--update-live renders --scene update only".into());
    }
    if options.update_script.is_some() && (!options.live || preview) {
        return Err("--update-script scripts a development build's --live app only".into());
    }
    match (ready_file, ready_token) {
        (None, None) => {}
        (Some(file), Some(token)) => {
            // The update helper relaunches a plain `--live` on the installed
            // profile; a development check needs explicit absolute paths.
            let absolute = options
                .history_root
                .as_ref()
                .is_some_and(|root| root.is_absolute())
                && options.settings_given
                && options.settings_file.is_absolute();
            let installed = preview && options.history_root.is_none() && !options.settings_given;
            if !options.live
                || options.quiet
                || options.capture.is_some()
                || !options.open.is_empty()
                || !(absolute || installed)
            {
                return Err("Update readiness needs a plain --live launch on the installed Captures profile or explicit absolute --history-root and --settings-file".into());
            }
            options.health = Some(
                captures_app::updater::HealthAcknowledgement::new(file, token)
                    .map_err(|error| error.to_string())?,
            );
        }
        _ => {
            return Err(
                "--native-update-ready-file and --native-update-ready-token go together".into(),
            );
        }
    }
    Ok(options)
}

/// One JSON line on stdout for `apps/native/profile.py`.
fn emit(event: &str, mut fields: serde_json::Value) {
    fields["event"] = event.into();
    println!("{fields}");
}

/// Windows shared across the app: one Preferences and one History.
/// Lightweight preview card metadata and collapsed state stashed when
/// Show mini previews is turned off.
type HiddenPreviews = (Vec<captures_history::HistoryEntry>, bool);

struct Host {
    app: gtk::Application,
    /// The current look; Preferences replaces it when Appearance changes.
    tokens: RefCell<Rc<tokens::Tokens>>,
    /// `--appearance`, until the user picks one in Preferences.
    forced_appearance: RefCell<Option<String>>,
    provider: gtk::CssProvider,
    settings_file: PathBuf,
    /// The live profile's History, when Captures runs as the app.
    live_history_root: Option<PathBuf>,
    history_root: PathBuf,
    preferences: RefCell<Option<gtk::ApplicationWindow>>,
    history: RefCell<Option<Rc<history::History>>>,
    /// Open screenshot editors, one per artifact.
    editors: RefCell<Vec<(String, Rc<editor::Editor>)>>,
    /// Open recording editors, one per artifact.
    recordings: RefCell<Vec<(String, Rc<recording::RecordingEditor>)>>,
    previews: RefCell<Option<Rc<previews::Previews>>>,
    /// Lightweight card metadata stashed when Show mini previews is off so
    /// the GTK window, textures, and X11 placer socket are freed at idle.
    hidden_previews: RefCell<Option<HiddenPreviews>>,
    /// `--find`, for the first Preferences window.
    find: RefCell<Option<String>>,
    feedback: RefCell<Option<gtk::ApplicationWindow>>,
    feedback_endpoint: Option<String>,
    /// First-run setup, while open.
    setup: RefCell<Option<gtk::ApplicationWindow>>,
    /// Holds the app while Open With imports run before any window opens.
    opening: RefCell<Option<gio::ApplicationHoldGuard>>,
    /// Open With files waiting for the import worker, in arrival order.
    pending: RefCell<VecDeque<PathBuf>>,
    importing: Cell<bool>,
    /// `--live`: the profile election and the hold that keeps the resident
    /// app running with no window.
    instance: RefCell<Option<captures_app::instance::Instance>>,
    resident: RefCell<Option<gio::ApplicationHoldGuard>>,
    /// The capture in flight (`capture.rs`).
    capture: RefCell<Option<capture::Flow>>,
    tray: RefCell<Option<tray::Tray>>,
    /// The live app's local crash diagnostics (`captures_app::crash`).
    crash: RefCell<Option<std::sync::Arc<captures_app::crash::Session>>>,
    /// The launch notice, while shown.
    startup_notice: RefCell<Option<gtk::ApplicationWindow>>,
    /// The "Recording ready" notice, while shown.
    recording_ready: RefCell<Option<gtk::ApplicationWindow>>,
    /// The Region or Window overlay, while open (`selector.rs`).
    selector: RefCell<Option<selector::Handle>>,
    /// An accepted or starting take, independent of a screenshot beside it.
    recorder: RefCell<Option<Rc<recording_controls::Controls>>>,
    /// True once `live::stop()` begins shutting down windows on quit.
    stopping: Cell<bool>,
    /// Debounced glibc heap trim scheduled after heavy windows close.
    #[cfg(target_env = "gnu")]
    idle_trim: RefCell<Option<glib::SourceId>>,
}

impl Host {
    fn show_preferences(self: &Rc<Self>) -> gtk::ApplicationWindow {
        if let Some(window) = self.preferences.borrow().as_ref() {
            window.present();
            return window.clone();
        }
        let window = preferences::build(
            &self.app,
            self.tokens.borrow().clone(),
            preferences::Options {
                settings_file: self.settings_file.clone(),
                history_root: self.live_history_root.clone(),
                on_look: Box::new({
                    let host = Rc::downgrade(self);
                    move |settings, appearance_changed| {
                        let host = host.upgrade().expect("host outlives Preferences");
                        host.apply_look(settings, appearance_changed)
                    }
                }),
                find: self.find.borrow_mut().take(),
                open_feedback: Box::new({
                    let host = Rc::downgrade(self);
                    move || {
                        if let Some(host) = host.upgrade() {
                            host.show_feedback();
                        }
                    }
                }),
            },
            {
                let host = Rc::downgrade(self);
                move || {
                    if let Some(host) = host.upgrade() {
                        host.show_history();
                    }
                }
            },
        );
        // Forget windows on close, not destroy: GTK 4 emits `destroy` only
        // once the last reference drops, and these handles are references,
        // so a closed window would be re-presented without its toplevel
        // entry (gone from AT-SPI) and with its stale state.
        let host = Rc::downgrade(self);
        window.connect_close_request(move |_| {
            if let Some(host) = host.upgrade() {
                host.preferences.borrow_mut().take();
                host.schedule_idle_trim();
            }
            glib::Propagation::Proceed
        });
        *self.preferences.borrow_mut() = Some(window.clone());
        updates::size_reopened(&window);
        window.present();
        window
    }

    /// Send Feedback: one window, reused while open.
    fn show_feedback(self: &Rc<Self>) -> gtk::ApplicationWindow {
        if let Some(window) = self.feedback.borrow().as_ref() {
            window.present();
            return window.clone();
        }
        let window = feedback::build(
            &self.app,
            &self.tokens.borrow(),
            self.feedback_endpoint.clone(),
            self.crash.borrow().clone(),
        );
        let host = Rc::downgrade(self);
        window.connect_close_request(move |_| {
            if let Some(host) = host.upgrade() {
                host.feedback.borrow_mut().take();
                host.schedule_idle_trim();
            }
            glib::Propagation::Proceed
        });
        *self.feedback.borrow_mut() = Some(window.clone());
        window.present();
        window
    }

    /// First-run setup: one window, reused while open.
    fn show_setup(self: &Rc<Self>) -> gtk::ApplicationWindow {
        if let Some(window) = self.setup.borrow().as_ref() {
            window.present();
            return window.clone();
        }
        // Finishing setup in the live app shows the launch notice for 15 s.
        let finished = {
            let host = Rc::downgrade(self);
            move || {
                if let Some(host) = host.upgrade()
                    && host.instance.borrow().is_some()
                {
                    host.show_startup_notice(
                        captures_app::tray_notice::STARTUP_NOTICE_AFTER_SETUP_VISIBLE,
                    );
                }
            }
        };
        let window = onboarding::build(
            &self.app,
            &self.tokens.borrow(),
            self.settings_file.clone(),
            finished,
        );
        let host = Rc::downgrade(self);
        window.connect_close_request(move |_| {
            if let Some(host) = host.upgrade() {
                host.setup.borrow_mut().take();
            }
            glib::Propagation::Proceed
        });
        *self.setup.borrow_mut() = Some(window.clone());
        window.present();
        window
    }

    /// Shipping shows "Recording ready" as a recording editor closes, when
    /// the take is still in History; a later one replaces it. Only the
    /// resident app has it, as shipping.
    fn show_recording_ready(self: &Rc<Self>, id: &str) {
        if self.stopping.get() || self.instance.borrow().is_none() {
            return;
        }
        let Some(entry) = captures_history::load_entry(&self.history_root, id, chrono::Utc::now())
            .ok()
            .flatten()
            .filter(|entry| entry.kind.is_recording())
        else {
            return;
        };
        // Release the borrow first: the window's close-request handler takes it.
        let previous = self.recording_ready.borrow_mut().take();
        if let Some(previous) = previous {
            previous.close();
        }
        let window = notices::recording_ready(
            &self.app,
            self.history_root.clone(),
            self.settings_file.clone(),
            &entry,
        );
        let host = Rc::downgrade(self);
        window.connect_close_request(move |window| {
            if let Some(host) = host.upgrade() {
                let mut slot = host.recording_ready.borrow_mut();
                if slot.as_ref() == Some(window) {
                    slot.take();
                }
            }
            glib::Propagation::Proceed
        });
        window.set_visible(true);
        emit("recording-ready", serde_json::json!({"artifact": id}));
        *self.recording_ready.borrow_mut() = Some(window);
    }

    /// Shipping's launch notice for `visible_for`; a later one replaces it.
    fn show_startup_notice(self: &Rc<Self>, visible_for: Duration) -> gtk::ApplicationWindow {
        // Release the borrow first: the window's close-request handler takes it.
        let previous = self.startup_notice.borrow_mut().take();
        if let Some(previous) = previous {
            previous.close();
        }
        let settings = captures_settings::load(&self.settings_file).unwrap_or_default();
        let keys = notices::startup_keys(&settings, capture::wayland(self));
        let window = notices::startup(&self.app, &keys, visible_for);
        let host = Rc::downgrade(self);
        window.connect_close_request(move |window| {
            if let Some(host) = host.upgrade() {
                let mut slot = host.startup_notice.borrow_mut();
                if slot.as_ref() == Some(window) {
                    slot.take();
                }
            }
            glib::Propagation::Proceed
        });
        *self.startup_notice.borrow_mut() = Some(window.clone());
        window.present();
        emit(
            "startup-notice",
            serde_json::json!({"keys": keys, "visibleMs": visible_for.as_millis() as u64,
            "caret": "none"}),
        );
        window
    }

    /// Restyle every window for the look `settings` asks for. Widgets that
    /// draw from tokens pick the new look up when they are next built.
    fn apply_look(
        &self,
        settings: &captures_settings::AppSettings,
        appearance_changed: bool,
    ) -> Rc<tokens::Tokens> {
        if appearance_changed {
            self.forced_appearance.borrow_mut().take();
        }
        let forced = self.forced_appearance.borrow().clone();
        let (_, tokens) = tokens::Tokens::for_settings(settings, forced.as_deref());
        let tokens = Rc::new(tokens);
        self.provider.load_from_data(&style::css(&tokens));
        *self.tokens.borrow_mut() = tokens.clone();
        for (_, editor) in self.editors.borrow().iter() {
            editor.set_tokens(tokens.clone());
        }
        for (_, editor) in self.recordings.borrow().iter() {
            editor.set_tokens(tokens.clone());
        }
        tokens
    }

    /// The desktop switched light and dark: a System look follows it.
    fn follow_system(&self) {
        if self.forced_appearance.borrow().is_some() {
            return;
        }
        let settings = captures_settings::load(&self.settings_file).unwrap_or_default();
        if settings.appearance != captures_settings::Appearance::System {
            return;
        }
        let (appearance, _) = tokens::Tokens::for_settings(&settings, None);
        // Dark tokens have light text.
        let current = if self.tokens.borrow().rgba("text").red() < 0.5 {
            "light"
        } else {
            "dark"
        };
        if appearance != current {
            preferences::restyle(self.apply_look(&settings, false));
        }
    }

    fn show_history(self: &Rc<Self>) -> Rc<history::History> {
        if let Some(history) = self.history.borrow().as_ref() {
            history.window.present();
            history.reload();
            return history.clone();
        }
        let host = Rc::downgrade(self);
        let history = Rc::new(history::build(
            &self.app,
            self.tokens.borrow().clone(),
            self.history_root.clone(),
            history::Actions {
                open_preferences: Box::new(move || {
                    if let Some(host) = host.upgrade() {
                        host.show_preferences();
                    }
                }),
                edit: Box::new({
                    let host = Rc::downgrade(self);
                    move |entry| {
                        if let Some(host) = host.upgrade() {
                            host.edit(entry);
                        }
                    }
                }),
                restore: Box::new({
                    let host = Rc::downgrade(self);
                    move |entry| {
                        let Some(host) = host.upgrade() else {
                            return Ok(());
                        };
                        let settings =
                            captures_settings::load(&host.settings_file).unwrap_or_default();
                        if !settings.show_mini_previews {
                            return Err("Mini previews are turned off in Preferences.".into());
                        }
                        host.show_preview(entry.clone());
                        Ok(())
                    }
                }),
                destination: Box::new({
                    let settings_file = self.settings_file.clone();
                    move || {
                        let settings = captures_settings::load(&settings_file).unwrap_or_default();
                        (settings.output_directory.into(), settings.screenshot_format)
                    }
                }),
                on_deleted: Box::new({
                    let host = Rc::downgrade(self);
                    move |id| {
                        if let Some(host) = host.upgrade()
                            && let Some(previews) = host.previews.borrow().clone()
                        {
                            previews.remove_by_id(id);
                        }
                    }
                }),
                on_cleared: Box::new({
                    let host = Rc::downgrade(self);
                    move || {
                        if let Some(host) = host.upgrade()
                            && let Some(previews) = host.previews.borrow().clone()
                        {
                            previews.clear_from_history();
                        }
                    }
                }),
                on_saved: Box::new({
                    let host = Rc::downgrade(self);
                    move |id, path| {
                        if let Some(host) = host.upgrade()
                            && let Some(previews) = host.previews.borrow().clone()
                        {
                            previews.update_saved_path(id, path);
                        }
                    }
                }),
            },
        ));
        let host = Rc::downgrade(self);
        history.window.connect_close_request(move |_| {
            if let Some(host) = host.upgrade()
                && let Some(history) = host.history.borrow_mut().take()
            {
                history.remember();
                host.schedule_idle_trim();
            }
            glib::Propagation::Proceed
        });
        *self.history.borrow_mut() = Some(history.clone());
        history.window.present();
        history
    }
}

impl Host {
    /// The floating preview stack, created on first Restore (expands the stack).
    fn show_preview(
        self: &Rc<Self>,
        entry: captures_history::HistoryEntry,
    ) -> Rc<previews::Previews> {
        let previews = self.ensure_previews();
        previews.restore(entry);
        previews
    }

    /// Add a newly captured screenshot/recording without expanding a collapsed stack.
    pub(crate) fn show_captured_preview(
        self: &Rc<Self>,
        entry: captures_history::HistoryEntry,
    ) -> Rc<previews::Previews> {
        let previews = self.ensure_previews();
        previews.add(entry);
        previews
    }

    pub(crate) fn apply_preview_settings(
        self: &Rc<Self>,
        settings: &captures_settings::AppSettings,
    ) {
        if !settings.show_mini_previews {
            if let Some(previews) = self.previews.borrow_mut().take() {
                let (entries, collapsed) = previews.snapshot_entries();
                if !entries.is_empty() {
                    *self.hidden_previews.borrow_mut() = Some((entries, collapsed));
                }
                previews.close_for_hide();
                self.schedule_idle_trim();
            }
            return;
        }
        if let Some(previews) = self.previews.borrow().clone() {
            previews.apply_settings(settings);
            return;
        }
        // `ensure_previews` restores the hidden cards and collapsed state;
        // the borrow must end before it takes them.
        if self
            .hidden_previews
            .borrow()
            .as_ref()
            .is_some_and(|(entries, _)| !entries.is_empty())
        {
            self.ensure_previews();
        }
    }

    fn ensure_previews(self: &Rc<Self>) -> Rc<previews::Previews> {
        let existing = self.previews.borrow().clone();
        existing.unwrap_or_else(|| {
            let edit = Rc::downgrade(self);
            let changed = Rc::downgrade(self);
            let editing = Rc::downgrade(self);
            let empty = Rc::downgrade(self);
            let placement = captures_settings::load(&self.settings_file)
                .unwrap_or_default()
                .mini_preview_placement;
            let previews = Rc::new(previews::build(
                &self.app,
                &self.tokens.borrow(),
                placement,
                self.history_root.clone(),
                self.settings_file.clone(),
                previews::Actions {
                    edit: Box::new(move |entry| {
                        if let Some(host) = edit.upgrade() {
                            host.edit(entry);
                        }
                    }),
                    changed: Box::new(move || {
                        if let Some(host) = changed.upgrade()
                            && let Some(history) = host.history.borrow().as_ref()
                        {
                            history.reload();
                        }
                    }),
                    editing: Box::new(move |id| {
                        editing.upgrade().is_some_and(|host| {
                            host.editors
                                .borrow()
                                .iter()
                                .any(|(_, editor)| editor.present_ids().iter().any(|p| p == id))
                                || host.recordings.borrow().iter().any(|(open, _)| open == id)
                        })
                    }),
                    empty: Rc::new(move || {
                        if let Some(host) = empty.upgrade() {
                            host.destroy_empty_previews();
                        }
                    }),
                },
            ));
            *self.previews.borrow_mut() = Some(previews.clone());
            let hidden = self.hidden_previews.borrow_mut().take();
            if let Some((entries, collapsed)) = hidden {
                // Reload each entry from History so captures deleted while
                // previews were off aren't resurrected and saved paths stay fresh.
                let mut restored = 0usize;
                for entry in entries {
                    if let Ok(Some(fresh)) = captures_history::load_entry(
                        &self.history_root,
                        &entry.id,
                        chrono::Utc::now(),
                    ) {
                        previews.add(fresh);
                        restored += 1;
                    }
                }
                if collapsed && restored > 0 {
                    previews.toggle_collapsed();
                }
            }
            previews
        })
    }

    fn has_other_windows(&self) -> bool {
        self.preferences.borrow().is_some()
            || self.history.borrow().is_some()
            || !self.editors.borrow().is_empty()
            || !self.recordings.borrow().is_empty()
            || self.feedback.borrow().is_some()
            || self.setup.borrow().is_some()
            || self.selector.borrow().is_some()
            || self.recorder.borrow().is_some()
            || self.startup_notice.borrow().is_some()
            || self.recording_ready.borrow().is_some()
    }

    /// Release the hidden preview stack window (and its GSK renderer surface
    /// and X11 placer FD) once every card has finished leaving. Keeps a lone
    /// non-resident `--scene preview` window alive for fixture inspection.
    fn destroy_empty_previews(self: &Rc<Self>) {
        if self.resident.borrow().is_none() && !self.has_other_windows() {
            return;
        }
        let destroy = self
            .previews
            .borrow()
            .as_ref()
            .is_some_and(|p| p.ids().is_empty() && !p.window.is_visible());
        if destroy && let Some(previews) = self.previews.borrow_mut().take() {
            previews.window.destroy();
            self.schedule_idle_trim();
        }
    }

    /// Return freed sub-1 MiB glibc heap pages to the OS shortly after the
    /// last window closes, without touching arenas while windows are open.
    fn schedule_idle_trim(self: &Rc<Self>) {
        #[cfg(target_env = "gnu")]
        {
            if let Some(id) = self.idle_trim.borrow_mut().take() {
                id.remove();
            }
            let weak = Rc::downgrade(self);
            let id = glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
                let Some(host) = weak.upgrade() else { return };
                host.idle_trim.borrow_mut().take();
                let previews_visible = host
                    .previews
                    .borrow()
                    .as_ref()
                    .is_some_and(|p| p.window.is_visible());
                if !host.has_other_windows() && !previews_visible {
                    unsafe extern "C" {
                        fn malloc_trim(pad: usize) -> i32;
                    }
                    // SAFETY: thread-safe glibc heap trim; releases unused arena pages.
                    unsafe {
                        malloc_trim(0);
                    }
                }
            });
            *self.idle_trim.borrow_mut() = Some(id);
        }
    }

    fn sync_preview_editing(&self) {
        if let Some(previews) = self.previews.borrow().as_ref() {
            previews.sync_editing();
        }
    }

    /// Open With: import each file into History off the UI thread, as
    /// shipping does, then open its editor. A file already in History opens
    /// that entry; one already being edited focuses its window. Files
    /// import one at a time in arrival order, including forwarded ones.
    fn open_media(self: &Rc<Self>, paths: Vec<PathBuf>) {
        self.pending.borrow_mut().extend(paths);
        if !self.importing.get() {
            self.import_next();
        }
    }

    fn import_next(self: &Rc<Self>) {
        let Some(path) = self.pending.borrow_mut().pop_front() else {
            self.importing.set(false);
            self.opening.borrow_mut().take();
            return;
        };
        self.importing.set(true);
        let root = self.history_root.clone();
        let open_artifact_ids = self
            .editors
            .borrow()
            .iter()
            .map(|(id, _)| id)
            .chain(self.recordings.borrow().iter().map(|(id, _)| id))
            .cloned()
            .collect();
        let host = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let (ffmpeg, ffprobe) = recording::media_tools();
            let request = captures_app::Request::OpenMedia {
                root,
                path: path.clone(),
                open_artifact_ids,
                ffmpeg: Some(ffmpeg),
                ffprobe: Some(ffprobe),
            };
            let result = gio::spawn_blocking(move || captures_app::execute(request))
                .await
                .map_err(|_| "the import worker stopped".to_owned())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let Some(host) = host.upgrade() else { return };
            match result {
                Ok(captures_app::Response::OpenedMedia { artifact, .. }) => {
                    emit("media-opened", serde_json::json!({"id": artifact.entry.id}));
                    if let Some(history) = host.history.borrow().as_ref() {
                        history.reload();
                    }
                    host.edit(&artifact.entry);
                }
                Ok(_) => unreachable!("OpenMedia returns OpenedMedia"),
                Err(error) => {
                    emit(
                        "media-open-failed",
                        serde_json::json!({"path": path, "error": error}),
                    );
                    host.show_error(&error);
                }
            }
            host.import_next();
        });
    }

    /// Shipping's open-media error: the system's "Captures" message dialog
    /// with an OK button.
    #[allow(deprecated)] // GtkAlertDialog needs GTK 4.10.
    fn show_error(&self, error: &str) {
        let dialog = gtk::MessageDialog::builder()
            .title("Captures")
            .text(error)
            .message_type(gtk::MessageType::Error)
            .buttons(gtk::ButtonsType::Ok)
            .modal(true)
            .build();
        if let Some(parent) = self.app.active_window() {
            dialog.set_transient_for(Some(&parent));
        }
        dialog.set_application(Some(&self.app));
        dialog.connect_response(|dialog, _| dialog.destroy());
        dialog.present();
    }

    /// Edit opens the editor that matches the artifact's kind.
    fn edit(self: &Rc<Self>, entry: &captures_history::HistoryEntry) {
        if entry.kind.is_recording() {
            self.show_recording(&entry.id);
        } else {
            self.show_editor(&entry.id, entry.mode, &entry.created_at);
        }
    }

    /// The recording editor for one History recording; reopening focuses it.
    fn show_recording(self: &Rc<Self>, artifact_id: &str) -> Rc<recording::RecordingEditor> {
        if let Some((_, editor)) = self
            .recordings
            .borrow()
            .iter()
            .find(|(id, _)| id == artifact_id)
        {
            editor.present();
            return editor.clone();
        }
        let settings = captures_settings::load(&self.settings_file).unwrap_or_default();
        let editor = Rc::new(recording::build(
            &self.app,
            self.tokens.borrow().clone(),
            recording::Options {
                history_root: self.history_root.clone(),
                artifact_id: artifact_id.to_owned(),
                output_directory: settings.output_directory.into(),
                preferences: settings.recording,
            },
        ));
        let host = Rc::downgrade(self);
        let id = artifact_id.to_owned();
        editor.window.connect_close_request(move |_| {
            if let Some(host) = host.upgrade() {
                host.recordings.borrow_mut().retain(|(open, _)| *open != id);
                host.sync_preview_editing();
                host.show_recording_ready(&id);
                host.schedule_idle_trim();
            }
            glib::Propagation::Proceed
        });
        self.recordings
            .borrow_mut()
            .push((artifact_id.to_owned(), editor.clone()));
        self.sync_preview_editing();
        updates::size_reopened(&editor.window);
        editor.present();
        editor
    }

    /// The screenshot editor for one History artifact; reopening focuses it.
    fn show_editor(
        self: &Rc<Self>,
        artifact_id: &str,
        mode: Option<captures_capture::CaptureMode>,
        created_at: &str,
    ) -> Rc<editor::Editor> {
        // A capture an editor already shows, opened or dragged in as a
        // layer, is "In editor": Show in editor reveals that window, as
        // macOS and Windows do.
        let showing = {
            let editors = self.editors.borrow();
            editors
                .iter()
                .find(|(id, _)| id == artifact_id)
                .or_else(|| {
                    editors
                        .iter()
                        .find(|(_, editor)| editor.present_ids().iter().any(|id| id == artifact_id))
                })
                .map(|(_, editor)| editor.clone())
        };
        if let Some(editor) = showing {
            editor.present();
            return editor;
        }
        let settings = captures_settings::load(&self.settings_file).unwrap_or_default();
        let editor = Rc::new(editor::build(
            &self.app,
            self.tokens.borrow().clone(),
            editor::Options {
                history_root: self.history_root.clone(),
                artifact_id: artifact_id.to_owned(),
                output_directory: settings.output_directory.into(),
                created_at: created_at.to_owned(),
            },
            mode.unwrap_or(captures_capture::CaptureMode::Region),
        ));
        // The capture's mini preview follows the edit live.
        let host = Rc::downgrade(self);
        let id = artifact_id.to_owned();
        let (shown_host, shown_id) = (host.clone(), id.clone());
        editor.connect_card(
            move || {
                shown_host.upgrade().is_some_and(|host| {
                    host.previews
                        .borrow()
                        .as_ref()
                        .is_some_and(|previews| previews.ids().contains(&shown_id))
                })
            },
            move |texture| {
                if let Some(host) = host.upgrade()
                    && let Some(previews) = host.previews.borrow().as_ref()
                {
                    previews.show_edited(&id, texture);
                }
            },
        );
        let host = Rc::downgrade(self);
        editor.connect_presence(move || {
            if let Some(host) = host.upgrade() {
                host.sync_preview_editing();
            }
        });
        let host = Rc::downgrade(self);
        let id = artifact_id.to_owned();
        editor.window.connect_close_request(move |_| {
            if let Some(host) = host.upgrade() {
                host.editors.borrow_mut().retain(|(open, _)| *open != id);
                host.sync_preview_editing();
                host.schedule_idle_trim();
            }
            glib::Propagation::Proceed
        });
        self.editors
            .borrow_mut()
            .push((artifact_id.to_owned(), editor.clone()));
        self.sync_preview_editing();
        updates::size_reopened(&editor.window);
        editor.present();
        editor
    }
}

/// Freed display frames go back to the OS. glibc raises its mmap threshold
/// past each freed 8 MB frame buffer, so later frames, made on GTK's worker
/// threads, land in heap arenas it keeps: the resident app grew by about 8 MB
/// per capture while its live heap stayed flat. A fixed threshold also turns
/// that adjustment off.
#[cfg(target_env = "gnu")]
fn return_large_buffers_to_os() {
    unsafe extern "C" {
        fn mallopt(param: i32, value: i32) -> i32;
    }
    const M_MMAP_THRESHOLD: i32 = -3;
    const M_ARENA_MAX: i32 = -8;
    // SAFETY: mallopt only adjusts allocator tuning; called before any thread starts.
    unsafe {
        mallopt(M_MMAP_THRESHOLD, 1024 * 1024);
        mallopt(M_ARENA_MAX, 4);
    }
}

fn main() -> glib::ExitCode {
    #[cfg(target_env = "gnu")]
    return_large_buffers_to_os();
    // The installer builder refuses a package whose host is not this one.
    if std::env::args().nth(1).as_deref() == Some("--preview-build-info") {
        let version = captures_app::preview_channel::version();
        println!(
            "{}",
            serde_json::json!({"renderer": "gtk", "version": version})
        );
        return glib::ExitCode::SUCCESS;
    }
    // An installed Preview holds its package for its whole lifetime, so the
    // update helper never replaces files under a running host.
    let _preview_use = match captures_app::preview_channel::package_use() {
        Ok(lock) => lock,
        Err(error) => {
            eprintln!("Captures could not start: {error}");
            return glib::ExitCode::FAILURE;
        }
    };
    // System Monitor and top show the process name, not the binary's.
    let _ = std::fs::write("/proc/self/comm", "Captures");
    let mut options = match parse(std::env::args()) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            return glib::ExitCode::from(2);
        }
    };
    let started = Instant::now();
    // An installed Preview arms its separate, renderer-free recovery helper
    // before profile import can fail; development builds start none.
    let recovery = if options.live {
        match captures_app::updater::preview::recovery::Startup::start(options.health.clone()) {
            Ok(recovery) => recovery,
            Err(error) => {
                eprintln!("Startup recovery unavailable: {error}. Continuing launch.");
                None
            }
        }
    } else {
        None
    };
    if let Some(recovery) = &recovery {
        options.health = Some(recovery.acknowledgement.clone());
    }
    let mut update = live::Update::default();
    // Election precedes GTK, workers and windows; fixtures never take part.
    let instance = if options.live {
        if options.history_root.is_none() && !options.settings_given {
            match captures_app::preview_channel::startup() {
                Ok(Some(startup)) => {
                    options.history_root = Some(startup.history_root);
                    options.settings_file = startup.settings_file;
                }
                Ok(None) => {}
                Err(error) => {
                    eprintln!("Captures could not start: {error}");
                    return glib::ExitCode::FAILURE;
                }
            }
        }
        let root = options
            .history_root
            .clone()
            .unwrap_or_else(captures_app::default_history_root);
        match live::elect(&root, &options.open) {
            Ok(Some(instance)) => Some(instance),
            // Another process owns this profile and took the relaunch and
            // any files; that is not a failed launch.
            Ok(None) => {
                emit(
                    "forwarded",
                    serde_json::json!({"paths": options.open.len()}),
                );
                if let Some(recovery) = &recovery {
                    recovery.finish();
                }
                return glib::ExitCode::SUCCESS;
            }
            Err(error) => {
                eprintln!("Captures could not start: {error}");
                return glib::ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    // Only the elected primary consumes an update's restart intent.
    if let Some(health) = options.health.take() {
        match health.take_restart_intent() {
            Ok(restart) => update.restart = restart,
            Err(error) => {
                eprintln!("Captures could not start: {error}");
                return glib::ExitCode::FAILURE;
            }
        }
        update.health = Some(health);
    }
    let instance = RefCell::new(instance);
    let update = RefCell::new(Some(update));
    editor::register_fonts();
    let app = gtk::Application::builder()
        .application_id("es.captur.Captures.Gtk")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let options = Rc::new(RefCell::new(Some(options)));
    let hosts: Rc<RefCell<Vec<Rc<Host>>>> = Rc::default();
    let shutdown = hosts.clone();
    app.connect_activate(move |app| {
        let Some(options) = options.borrow_mut().take() else {
            return;
        };
        // Shipping's X11 WM_CLASS, which the shared window list reads to
        // keep Captures' own notices out of Window capture targets.
        #[cfg(feature = "x11")]
        if let Some(display) = gtk::gdk::Display::default().and_downcast::<gdk4_x11::X11Display>() {
            display.set_program_class("Captures");
        }
        if options.appearance.is_none() {
            system_look::start();
        }
        let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
        let (appearance, tokens) =
            tokens::Tokens::for_settings(&settings, options.appearance.as_deref());
        let tokens = Rc::new(tokens);
        let provider = style::install(&tokens);
        let host = Rc::new(Host {
            app: app.clone(),
            tokens: RefCell::new(tokens),
            forced_appearance: RefCell::new(options.appearance.clone()),
            provider,
            settings_file: options.settings_file.clone(),
            live_history_root: options.history_root.clone(),
            history_root: options
                .history_root
                .clone()
                .unwrap_or_else(captures_app::default_history_root),
            preferences: RefCell::default(),
            history: RefCell::default(),
            editors: RefCell::default(),
            recordings: RefCell::default(),
            previews: RefCell::default(),
            hidden_previews: RefCell::default(),
            find: RefCell::new(options.find.clone()),
            feedback: RefCell::default(),
            feedback_endpoint: options.feedback_endpoint.clone(),
            setup: RefCell::default(),
            opening: RefCell::default(),
            pending: RefCell::default(),
            importing: Cell::new(false),
            instance: RefCell::default(),
            resident: RefCell::default(),
            capture: RefCell::default(),
            tray: RefCell::default(),
            crash: RefCell::default(),
            startup_notice: RefCell::default(),
            recording_ready: RefCell::default(),
            selector: RefCell::default(),
            recorder: RefCell::default(),
            stopping: Cell::new(false),
            #[cfg(target_env = "gnu")]
            idle_trim: RefCell::default(),
        });
        hosts.borrow_mut().push(host.clone());
        let weak = Rc::downgrade(&host);
        system_look::watch(move || {
            if let Some(host) = weak.upgrade() {
                host.follow_system();
            }
        });
        if let Some(instance) = instance.borrow_mut().take() {
            // The last session's exports of edited screenshots for drags.
            let drags = host.history_root.clone();
            // Then History's listing loads, so its first open shows cards at once.
            std::thread::spawn(move || {
                if let Err(error) = captures_app::preview_drag::clear_previous_exports(&drags) {
                    eprintln!("couldn't clear old drag exports: {error}");
                }
                let _ = captures_app::history_view::load_listing(&drags);
            });
            if let Some(script) = &options.update_script {
                updates::use_script(script);
            }
            live::start(
                &host,
                instance,
                options.quiet,
                !options.open.is_empty(),
                update.borrow_mut().take().unwrap_or_default(),
            );
            host.open_media(options.open.clone());
            emit(
                "ready",
                serde_json::json!({
                    "scene": "live", "renderer": "gtk4",
                    "gsk": std::env::var("GSK_RENDERER").ok(),
                    "os": std::env::consts::OS, "appearance": appearance,
                    "launchToReadyMs": started.elapsed().as_secs_f64() * 1000.,
                    "windows": app.windows().len(),
                }),
            );
            match options.capture {
                Some(tray::Action::CaptureRegion) => host.capture_region(),
                Some(tray::Action::CaptureWindow) => host.capture_window(),
                Some(tray::Action::NewCapture) => host.new_capture(),
                Some(tray::Action::RecordDisplay) => host.record_display(),
                // As the tray's Record rows: New Capture in Record mode.
                Some(tray::Action::RecordRegion) => host.record_menu(capture_bar::Target::Region),
                Some(tray::Action::RecordWindow) => host.record_menu(capture_bar::Target::Window),
                Some(_) => host.capture_display(),
                None => {}
            }
            if let Some(after) = options.quit_after {
                let app = app.clone();
                glib::timeout_add_local_once(after, move || app.quit());
            }
            return;
        }
        // Open With alone opens only the files' editors, as shipping.
        if !options.open.is_empty() {
            host.open_media(options.open.clone());
            if !options.scene_given {
                if let Some(after) = options.quit_after {
                    let app = app.clone();
                    glib::timeout_add_local_once(after, move || app.quit());
                }
                // Keep running while the imports have no window yet.
                *host.opening.borrow_mut() = Some(app.hold());
                return;
            }
        }
        if let Some(card) = options.update_card.clone() {
            updates::set_fixture(card);
        }
        let window: gtk::ApplicationWindow = match options.scene {
            Scene::Preferences => {
                let window = host.show_preferences();
                // A card fixture opens on its card.
                if options.update_card.is_some() {
                    preferences::show_section("updates");
                }
                if let Some(target) = options.preference_target {
                    preferences::reveal(target);
                }
                window
            }
            Scene::Feedback => host.show_feedback(),
            Scene::Setup => host.show_setup(),
            Scene::Update => {
                let notice = match options
                    .update_live
                    .as_deref()
                    .and_then(updates::live_fixture)
                {
                    Some((status, installing)) => {
                        notices::update_live(app, host.settings_file.clone(), status, installing)
                    }
                    None => notices::update(
                        app,
                        host.settings_file.clone(),
                        &options.update,
                        options.dust_at,
                    ),
                };
                notice.window.present();
                let window = notice.window.clone();
                // The notice lives as long as its window.
                let keep = RefCell::new(Some(notice));
                window.connect_destroy(move |_| {
                    keep.borrow_mut().take();
                });
                window
            }
            Scene::Startup => host
                .show_startup_notice(captures_app::tray_notice::STARTUP_NOTICE_AFTER_SETUP_VISIBLE),
            Scene::History => host.show_history().window.clone(),
            Scene::Editor => {
                let id = options.artifact.clone().expect("checked in parse");
                let entry = captures_history::load(&host.history_root, chrono::Utc::now())
                    .ok()
                    .and_then(|entries| entries.into_iter().find(|e| e.id == id));
                let (mode, created_at) = entry.map(|e| (e.mode, e.created_at)).unwrap_or_default();
                host.show_editor(&id, mode, &created_at).window.clone()
            }
            Scene::Recording => {
                let id = options.artifact.clone().expect("checked in parse");
                host.show_recording(&id).window.clone()
            }
            Scene::RecordingReady => {
                let id = options.artifact.clone().expect("checked in parse");
                let entry = captures_history::load(&host.history_root, chrono::Utc::now())
                    .ok()
                    .and_then(|entries| entries.into_iter().find(|e| e.id == id));
                let Some(entry) = entry else {
                    eprintln!("no History entry {id}");
                    app.quit();
                    return;
                };
                let window = notices::recording_ready(
                    &host.app,
                    host.history_root.clone(),
                    host.settings_file.clone(),
                    &entry,
                );
                window.set_visible(true);
                window
            }
            // `--artifact ID` restores one entry; otherwise the `--count` newest.
            Scene::Preview => {
                let entries = captures_history::load(&host.history_root, chrono::Utc::now())
                    .unwrap_or_default();
                let mut chosen: Vec<_> = match &options.artifact {
                    Some(id) => entries.into_iter().filter(|e| e.id == *id).collect(),
                    None => entries.into_iter().take(options.count).collect(),
                };
                chosen.reverse();
                let mut shown = None;
                for entry in chosen {
                    shown = Some(host.show_preview(entry));
                }
                match shown {
                    Some(previews) => {
                        // Once the cards have arrived and laid out.
                        if let Some(kind) = options.drag.clone() {
                            let held = previews.clone();
                            glib::timeout_add_local_once(Duration::from_millis(700), move || {
                                held.drag_fixture(&kind);
                            });
                        }
                        previews.window.clone()
                    }
                    None => {
                        eprintln!("no History entries to preview");
                        app.quit();
                        return;
                    }
                }
            }
        };
        if let Some((w, h)) = options.size {
            window.set_default_size(w, h);
        }
        let scene = options.scene;
        let ready = move || {
            emit(
                "ready",
                serde_json::json!({
                    "scene": scene.name(), "renderer": "gtk4",
                    "gsk": std::env::var("GSK_RENDERER").ok(),
                    "os": std::env::consts::OS, "appearance": appearance,
                    "launchToMapMs": started.elapsed().as_secs_f64() * 1000.,
                    "readiness": "window mapped; not first presentation",
                    "displayEnvironment": {
                        "wayland": std::env::var("WAYLAND_DISPLAY").ok(),
                        "x11": std::env::var("DISPLAY").ok()
                    }
                }),
            );
        };
        if window.is_mapped() {
            ready();
        } else {
            let ready = RefCell::new(Some(ready));
            window.connect_map(move |_| {
                if let Some(ready) = ready.borrow_mut().take() {
                    ready();
                }
            });
        }
        if options.exercise {
            exercise(&host, scene, started);
        }
        if let Some(after) = options.quit_after {
            let app = app.clone();
            glib::timeout_add_local_once(after, move || app.quit());
        }
        if let Some(path) = options.screenshot {
            let window = window.clone();
            glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                if let Err(error) = screenshot(&window, &path) {
                    eprintln!("screenshot failed: {error}");
                }
                window.application().expect("app").quit();
            });
        }
    });
    // A resident app quits on SIGINT/SIGTERM through the normal shutdown,
    // which releases the profile election.
    for signal in [2, 15] {
        let app = app.clone();
        glib::unix_signal_add_local(signal, move || {
            app.quit();
            glib::ControlFlow::Continue
        });
    }
    app.connect_shutdown(move |_| {
        for host in shutdown.borrow().iter() {
            live::stop(host);
        }
    });
    let code = app.run_with_args::<&str>(&[]);
    // A normal Quit (including one that hands off to the update helper) is
    // not a failed launch.
    if let Some(recovery) = &recovery {
        recovery.finish();
    }
    code
}

/// `profile.py --exercise`: six scripted mutations at 2, 6, … 22 s, like the
/// wgpu workbench's `exercise_at`, each reported as `scripted-action`.
fn exercise(host: &Rc<Host>, scene: Scene, started: Instant) {
    for cycle in 0..6u64 {
        let host = host.clone();
        let at = Duration::from_secs(2 + cycle * 4).saturating_sub(started.elapsed());
        glib::timeout_add_local_once(at, move || {
            let start = Instant::now();
            match scene {
                // Shipping-equivalent of the workbench's appearance flip: the
                // stylesheet is rebuilt and every widget restyles.
                Scene::Preferences => {
                    let appearance = if cycle % 2 == 0 { "dark" } else { "light" };
                    let tokens = tokens::Tokens::variant(appearance, "mustard");
                    host.provider.load_from_data(&style::css(&tokens));
                }
                Scene::Preview => {
                    if let Some(previews) = host.previews.borrow().as_ref() {
                        previews.toggle_collapsed();
                    }
                }
                Scene::Editor => {
                    if let Some((_, editor)) = host.editors.borrow().first() {
                        editor.set_zoom(if cycle % 2 == 0 { 200. } else { 50. });
                    }
                }
                // Trim nudges re-stage the edit like the workbench's trim exercise.
                Scene::Recording => {
                    if let Some((_, editor)) = host.recordings.borrow().first() {
                        editor.nudge_trim(cycle % 2 == 0);
                    }
                }
                Scene::History => {
                    if let Some(history) = host.history.borrow().as_ref() {
                        history.scroll_to_end(cycle % 2 == 0);
                    }
                }
                // Static forms: nothing to exercise.
                Scene::Feedback
                | Scene::Setup
                | Scene::Update
                | Scene::Startup
                | Scene::RecordingReady => {}
            }
            emit(
                "scripted-action",
                serde_json::json!({"scene": scene.name(), "cycle": cycle,
                "milliseconds": start.elapsed().as_secs_f64() * 1000.,
                "note": "CPU mutation, not presentation or hardware input latency"}),
            );
        });
    }
}

/// Render the window's content (without decorations) to a PNG.
fn screenshot(window: &gtk::ApplicationWindow, path: &std::path::Path) -> Result<(), String> {
    let child = window.child().ok_or("no content")?;
    let (w, h) = (child.width() as f32, child.height() as f32);
    let paintable = gtk::WidgetPaintable::new(Some(&child));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(w), f64::from(h));
    let node = snapshot.to_node().ok_or("empty frame")?;
    let renderer = window.renderer().ok_or("no renderer")?;
    let texture = renderer.render_texture(&node, Some(&graphene::Rect::new(0., 0., w, h)));
    texture.save_to_png(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::parse_args;

    fn parse(preview: bool, args: &[&str]) -> Result<super::Options, String> {
        let args = std::iter::once("captures")
            .chain(args.iter().copied())
            .map(String::from);
        parse_args(args, preview)
    }

    #[test]
    fn update_readiness_flags_go_together_on_a_plain_live_launch() {
        let token = "6f1c3b7a-2d4e-4f8a-9b0c-1d2e3f4a5b6c";
        let ready = "/tmp/captures-preview-x/ready";
        let ok = [
            "--live",
            "--native-update-ready-file",
            ready,
            "--native-update-ready-token",
            token,
        ];
        assert!(parse(true, &ok).unwrap().health.is_some());
        // An installed Preview is live without the flag.
        assert!(parse(true, &ok[1..]).unwrap().health.is_some());
        assert!(parse(true, &["--native-update-ready-file", ready]).is_err());
        assert!(parse(true, &["--native-update-ready-token", token]).is_err());
        // Not a canonical UUIDv4, a relative file, a duplicate, quiet, or
        // with files.
        let bad: [&[&str]; 5] = [
            &[
                "--native-update-ready-file",
                ready,
                "--native-update-ready-token",
                "x",
            ],
            &[
                "--native-update-ready-file",
                "ready",
                "--native-update-ready-token",
                token,
            ],
            &[
                "--native-update-ready-file",
                ready,
                "--native-update-ready-file",
                ready,
                "--native-update-ready-token",
                token,
            ],
            &[
                "--captures-autostart",
                "--native-update-ready-file",
                ready,
                "--native-update-ready-token",
                token,
            ],
            &[
                "--native-update-ready-file",
                ready,
                "--native-update-ready-token",
                token,
                "/tmp/a.png",
            ],
        ];
        for args in bad {
            assert!(parse(true, args).is_err(), "{args:?}");
        }
        // A development build needs explicit absolute paths.
        assert!(parse(false, &ok).is_err());
        let explicit = [
            &ok[..],
            &["--history-root", "/tmp/h", "--settings-file", "/tmp/s.json"],
        ]
        .concat();
        assert!(parse(false, &explicit).unwrap().health.is_some());
    }

    #[test]
    fn update_card_fixtures_render_only_in_preferences() {
        assert!(
            parse(false, &["--update-card", "downloading"])
                .unwrap()
                .update_card
                .is_some()
        );
        assert!(parse(false, &["--update-card", "nope"]).is_err());
        assert!(parse(false, &["--scene", "history", "--update-card", "idle"]).is_err());
        assert!(parse(false, &["--live", "--update-card", "idle"]).is_err());
    }

    #[test]
    fn drag_fixtures_render_only_the_preview_stack() {
        let drag = parse(false, &["--scene", "preview", "--drag", "dock-close"]).unwrap();
        assert_eq!(drag.drag.as_deref(), Some("dock-close"));
        assert!(parse(false, &["--scene", "preview", "--drag", "nope"]).is_err());
        assert!(parse(false, &["--scene", "history", "--drag", "well"]).is_err());
    }
}
