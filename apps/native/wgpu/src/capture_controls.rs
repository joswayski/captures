use captures_app::capture_menu::{self, MenuMode, PreferenceTarget, PrimaryState, RecordingToggle};
use captures_app::motion::{Motion, Transition};
use captures_app::selection::{Bounds, Rect};
use captures_app::shortcuts::CaptureShortcut;
use captures_capture::{DisplayDescriptor, WindowDescriptor};
use captures_recording::{AudioDevice, MaxResolution};
use captures_recording_platform::RecordingCapabilities;
use captures_settings::RecordingSettings;
use eframe::egui::{self, Align2, Color32, RichText, Stroke, TextureHandle};

use crate::{
    motion::SlidingIndicator,
    selector::{self, Selector},
    tokens::Tokens,
    window_selector::{self, SelectionTarget, WindowSelector},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TargetMode {
    #[default]
    Region,
    Window,
    Display,
}

impl TargetMode {
    pub fn target(self) -> captures_app::capture_error::Target {
        use captures_app::capture_error::Target;
        match self {
            Self::Region => Target::Region,
            Self::Window => Target::Window,
            Self::Display => Target::Display,
        }
    }

    pub fn of(target: captures_app::capture_error::Target) -> Self {
        use captures_app::capture_error::Target;
        match target {
            Target::Region => Self::Region,
            Target::Window => Self::Window,
            Target::Display => Self::Display,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ActionMode {
    #[default]
    Screenshot,
    Recording,
}

/// A start or display switch the menu has sent and still shows (shipping
/// `starting` / `switchingDisplay`): "Capturing…" or "Starting…", then
/// "Switching…", until the host closes or reopens the menu.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InFlight {
    Starting,
    Switching,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Region(Rect),
    Window(usize),
    Display,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Capture(Target),
    StartRecording(Target),
    SwitchDisplay(String),
    /// Close the menu and open Preferences at this row, highlighted.
    OpenPreference(PreferenceTarget),
    Cancel,
}

pub struct View<'a> {
    pub panel_id: egui::Id,
    pub frozen: Option<&'a TextureHandle>,
    pub display: &'a DisplayDescriptor,
    pub displays: &'a [DisplayDescriptor],
    pub windows: &'a [WindowDescriptor],
    pub auto_start: bool,
    pub recording_available: bool,
    pub recording_unavailable_reason: Option<&'a str>,
    /// A start or display switch failed while the menu stayed open.
    pub error: Option<&'a str>,
}

pub struct CaptureControls {
    action_mode: ActionMode,
    mode: TargetMode,
    region: Selector,
    window: WindowSelector,
    recording: RecordingSelection,
    recording_capabilities: RecordingCapabilities,
    microphones: Vec<AudioDevice>,
    /// Like shipping, devices enumerate on the recording worker once the menu
    /// is first in Record mode; the host takes the request.
    microphones_requested: bool,
    microphones_loading: bool,
    in_flight: Option<InFlight>,
    /// egui time the Record options row appeared, for its entrance.
    recording_options_since: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordingSelection {
    pub frames_per_second: u16,
    pub max_resolution: MaxResolution,
    pub countdown_seconds: u8,
    pub show_cursor: bool,
    pub highlight_clicks: bool,
    pub capture_system_audio: bool,
    pub microphone_device_id: Option<String>,
    pub mono_audio: bool,
}

impl Default for CaptureControls {
    fn default() -> Self {
        Self {
            action_mode: ActionMode::Screenshot,
            mode: TargetMode::Region,
            region: Selector::default(),
            window: WindowSelector::default(),
            recording: RecordingSelection {
                frames_per_second: 60,
                max_resolution: MaxResolution::Original,
                countdown_seconds: 3,
                show_cursor: true,
                highlight_clicks: false,
                capture_system_audio: false,
                microphone_device_id: None,
                mono_audio: false,
            },
            recording_capabilities: RecordingCapabilities::current(false),
            microphones: vec![],
            microphones_requested: false,
            microphones_loading: false,
            in_flight: None,
            recording_options_since: None,
        }
    }
}

impl CaptureControls {
    pub fn fixture() -> Self {
        Self {
            window: WindowSelector::fixture(),
            ..Self::default()
        }
    }

    pub fn recording_fixture() -> Self {
        Self {
            action_mode: ActionMode::Recording,
            window: WindowSelector::fixture(),
            ..Self::default()
        }
    }

    pub fn mode(&self) -> TargetMode {
        self.mode
    }

    pub fn configure_recording(
        &mut self,
        settings: &RecordingSettings,
        capabilities: RecordingCapabilities,
    ) {
        self.recording = RecordingSelection {
            frames_per_second: settings.video_fps,
            max_resolution: settings.video_max_resolution,
            countdown_seconds: settings.countdown_seconds,
            show_cursor: capabilities.cursor_control && settings.show_cursor,
            highlight_clicks: capabilities.click_highlights && settings.highlight_clicks,
            capture_system_audio: capabilities.system_audio && settings.capture_system_audio,
            microphone_device_id: capabilities
                .microphone
                .then(|| settings.microphone_device_id.clone())
                .flatten(),
            mono_audio: settings.mono_audio,
        };
        self.microphones_requested = false;
        self.microphones_loading = false;
        self.recording_capabilities = capabilities;
    }

    pub fn set_microphones(&mut self, microphones: Vec<AudioDevice>) {
        self.microphones = microphones;
        self.microphones_loading = false;
    }

    /// Whether the host should enumerate microphones now: once per menu, when
    /// it first shows Record with a microphone available (shipping
    /// `loadAudioDevices`). Shows "Loading microphones…" until
    /// [`Self::set_microphones`].
    pub fn take_microphone_request(&mut self) -> bool {
        let wanted = self.action_mode == ActionMode::Recording
            && self.recording_capabilities.microphone
            && !self.microphones_requested;
        if wanted {
            self.microphones_requested = true;
            self.microphones_loading = true;
        }
        wanted
    }

    /// The start or display switch still in flight, if any.
    pub fn in_flight(&self) -> Option<InFlight> {
        self.in_flight
    }

    /// The host kept the menu open without starting (an inline error), or
    /// reopened it on another display: end the in-flight state.
    pub fn end_in_flight(&mut self) {
        self.in_flight = None;
    }

    #[cfg(test)]
    pub(crate) fn begin_in_flight(&mut self, in_flight: InFlight) {
        self.in_flight = Some(in_flight);
    }

    pub fn recording_selection(&self) -> RecordingSelection {
        self.recording.clone()
    }

    #[cfg(test)]
    fn region(&self) -> Option<Rect> {
        self.region.rect()
    }

    #[cfg(test)]
    fn window(&self) -> Option<SelectionTarget> {
        self.window.selected()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn reset_for_display_change(&mut self) {
        self.region.clear_selection();
        self.window.reset();
    }

    pub fn select_recording_target(&mut self, target: TargetMode) {
        self.action_mode = ActionMode::Recording;
        self.mode = target;
    }

    pub fn apply_target_shortcut(&mut self, shortcut: CaptureShortcut) {
        self.mode = match shortcut {
            CaptureShortcut::Region | CaptureShortcut::RecordRegion => {
                self.window.clear_selection_and_hover();
                TargetMode::Region
            }
            CaptureShortcut::Window | CaptureShortcut::RecordWindow => {
                self.window.clear_hover();
                TargetMode::Window
            }
            CaptureShortcut::Display | CaptureShortcut::RecordDisplay => {
                self.window.clear_selection_and_hover();
                TargetMode::Display
            }
            CaptureShortcut::NewCapture => return,
        };
        self.action_mode = if shortcut.is_recording() {
            ActionMode::Recording
        } else {
            ActionMode::Screenshot
        };
    }

    pub fn exercise(
        &mut self,
        cycle: usize,
        bounds: Bounds,
        hit_test: impl Fn(captures_app::selection::Point) -> Option<usize>,
    ) {
        match cycle {
            0 => {
                self.mode = TargetMode::Region;
                self.region.exercise(0, bounds);
            }
            1 => {
                self.mode = TargetMode::Window;
                self.window.exercise(0, hit_test);
            }
            2 => self.mode = TargetMode::Display,
            3 => self.mode = TargetMode::Region,
            4 => self.mode = TargetMode::Window,
            5 => self.reset(),
            _ => {}
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        tokens: &Tokens,
        view: View<'_>,
        hit_test: impl Fn(captures_app::selection::Point) -> Option<usize>,
    ) -> Option<Action> {
        let (overlay_width, overlay_height) = view.display.overlay_size();
        let bounds = Bounds {
            width: overlay_width,
            height: overlay_height,
        };
        if self.mode != TargetMode::Region {
            // Target shortcuts can overtake a queued pointer-up. The region
            // still owns that release, but cannot auto-capture while inactive.
            self.region.settle_release(ui, bounds);
        }
        // One pointer owner survives target presentations. Source stamps, not
        // changing egui IDs, distinguish old input from the first fresh click.
        let response = ui.interact(
            ui.max_rect(),
            view.panel_id.with("surface"),
            egui::Sense::CLICK,
        );
        let mode_before = self.mode;
        let eligibility = crate::selector_input::eligibility(ui.ctx());
        let enter_eligible = ui.input(|input| {
            input.events.iter().enumerate().any(|(index, event)| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        ..
                    }
                ) && eligibility
                    .as_ref()
                    .is_none_or(|batch| batch.get(index).copied().unwrap_or(false))
            })
        });
        // Shipping cancels the selector with one Escape even with a menu open.
        let cancel_pressed = ui.input(|input| input.key_pressed(egui::Key::Escape));
        let menu_mode = self.menu_mode();
        let mut action = match self.mode {
            TargetMode::Region => self
                .region
                .show_menu_surface(ui, tokens, view.frozen, view.auto_start, Some(bounds))
                .and_then(|action| match action {
                    selector::Action::Confirm => self.current_action(),
                    selector::Action::Cancel => Some(Action::Cancel),
                }),
            TargetMode::Window => {
                let target = self.window.show_menu_surface(
                    ui,
                    tokens,
                    &window_selector::View {
                        frozen: view.frozen,
                        display: view.display,
                        windows: view.windows,
                        auto_start: view.auto_start,
                    },
                    hit_test,
                    &response,
                );
                if target == Some(SelectionTarget::Display)
                    || self.window.selected() == Some(SelectionTarget::Display)
                {
                    self.mode = TargetMode::Display;
                }
                target.map(|target| self.action_for_target(window_target(target)))
            }
            TargetMode::Display => {
                let clicked = window_selector::show_display_surface(
                    ui,
                    tokens,
                    &window_selector::View {
                        frozen: view.frozen,
                        display: view.display,
                        windows: view.windows,
                        auto_start: view.auto_start,
                    },
                    &capture_menu::display_identity(
                        &view.display.name,
                        view.display.width,
                        view.display.height,
                        (self.action_mode == ActionMode::Recording).then(|| {
                            capture_menu::recording_fps(
                                self.recording.frames_per_second,
                                &view.display.id,
                                self.recording.max_resolution,
                            )
                        }),
                    ),
                    &response,
                );
                (clicked && view.auto_start).then(|| self.action_for_target(Target::Display))
            }
        };
        let mode_after_surface = self.mode;

        let in_flight = self.in_flight;
        let primary = capture_menu::primary_action(
            menu_mode,
            view.auto_start,
            PrimaryState {
                starting: in_flight == Some(InFlight::Starting),
                switching_display: in_flight == Some(InFlight::Switching),
                error: view.error.is_some(),
            },
        );
        let content_rect = ui.ctx().content_rect();
        let panel_bounds = content_rect.shrink(16.);
        let panel = egui::Area::new(view.panel_id)
            .pivot(Align2::CENTER_BOTTOM)
            .default_pos(content_rect.center_bottom() - egui::vec2(0., 26.))
            .constrain_to(panel_bounds)
            .movable(true)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(tokens.color("glass-strong"))
                    .stroke(Stroke::new(1., tokens.color("glass-border")))
                    .corner_radius(tokens.number("r-2xl") as u8)
                    .inner_margin(tokens.number("s-4") as i8)
                    .show(ui, |ui| {
                        // Match the shipping toolbar's stable outer width while
                        // retaining a sixteen-point margin on narrow displays.
                        let outer_width = (content_rect.width() - 32.).min(854.);
                        let frame_chrome = 2. * (tokens.number("s-4") + 1.);
                        ui.set_min_width(outer_width - frame_chrome);
                        tokens.glass_controls(ui);
                        if content_rect.width() <= 800. {
                            ui.spacing_mut().item_spacing.x = tokens.number("s-2");
                            ui.spacing_mut().button_padding.x = tokens.number("s-4");
                        }
                        ui.spacing_mut().item_spacing.y = tokens.number("s-3");
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                if close_button(ui, tokens)
                                    .on_hover_text("Close capture controls (Esc)")
                                    .clicked()
                                {
                                    action = Some(Action::Cancel);
                                }
                                // Shipping `.capture-action-switch` indicator.
                                let action_switch = SlidingIndicator::begin(
                                    ui,
                                    view.panel_id.with("action-indicator"),
                                    ui.min_rect().min,
                                );
                                let screenshot = segment(
                                    ui,
                                    tokens,
                                    self.action_mode == ActionMode::Screenshot,
                                    true,
                                    "Screenshot",
                                    SegmentGlyph::Icon("capture"),
                                );
                                if screenshot.clicked() {
                                    self.action_mode = ActionMode::Screenshot;
                                }
                                let record = segment(
                                    ui,
                                    tokens,
                                    self.action_mode == ActionMode::Recording,
                                    view.recording_available,
                                    "Record",
                                    SegmentGlyph::RecordDot,
                                )
                                .on_disabled_hover_text(
                                    view.recording_unavailable_reason.unwrap_or(
                                        "Screen recording is unavailable in this desktop session",
                                    ),
                                );
                                if record.clicked() {
                                    self.action_mode = ActionMode::Recording;
                                }
                                paint_indicator(
                                    ui,
                                    tokens,
                                    action_switch,
                                    if self.action_mode == ActionMode::Recording {
                                        record.rect
                                    } else {
                                        screenshot.rect
                                    },
                                );
                                divider(ui, tokens);
                                // Shipping `.recording-target-switch` indicator.
                                let target_switch = SlidingIndicator::begin(
                                    ui,
                                    view.panel_id.with("target-indicator"),
                                    ui.min_rect().min,
                                );
                                let mut selected_segment = None;
                                for (mode, label, icon) in [
                                    (TargetMode::Region, "Region", "target-region"),
                                    (TargetMode::Window, "Window", "target-window"),
                                    (TargetMode::Display, "Full screen", "target-display"),
                                ] {
                                    let response = segment(
                                        ui,
                                        tokens,
                                        self.mode == mode,
                                        true,
                                        label,
                                        SegmentGlyph::Icon(icon),
                                    );
                                    if self.mode == mode {
                                        selected_segment = Some(response.rect);
                                    }
                                    if response.clicked() {
                                        let same = self.mode == mode;
                                        self.mode = mode;
                                        if mode == TargetMode::Window
                                            && self.window.selected()
                                                == Some(SelectionTarget::Display)
                                        {
                                            // Explicit Window can leave a desktop choice;
                                            // do not flip back to Display on the next frame.
                                            self.window.clear_selection_and_hover();
                                        }
                                        if mode == TargetMode::Display && view.auto_start {
                                            action = Some(self.action_for_target(Target::Display));
                                        } else if same
                                            && view.auto_start
                                            && let Some(target) = self.current_target()
                                        {
                                            action = Some(self.action_for_target(target));
                                        }
                                    }
                                }
                                if let Some(rect) = selected_segment {
                                    paint_indicator(ui, tokens, target_switch, rect);
                                }
                                if self.mode == TargetMode::Region {
                                    self.region.show_aspect_picker(ui, tokens, bounds);
                                } else if self.mode == TargetMode::Display {
                                    let mut display_id = view.display.id.clone();
                                    let mut selected = display_label(view.display).to_owned();
                                    if content_rect.width() <= 800. {
                                        selected = truncate_label(&selected, 14);
                                    }
                                    let labels: Vec<String> = view
                                        .displays
                                        .iter()
                                        .map(|display| {
                                            format!(
                                                "{} — {}×{}{}",
                                                display_label(display),
                                                display.width,
                                                display.height,
                                                if display.is_primary { " (Primary)" } else { "" }
                                            )
                                        })
                                        .collect();
                                    let choices: Vec<_> = view
                                        .displays
                                        .iter()
                                        .zip(&labels)
                                        .map(|(display, label)| {
                                            crate::primitives::SelectOption::new(
                                                display.id.clone(),
                                                label.as_str(),
                                            )
                                        })
                                        .collect();
                                    let height = ui.spacing().interact_size.y;
                                    if let Some(chosen) = crate::primitives::Select::new(
                                        "capture-controls-display",
                                        "Display",
                                        ui.spacing().combo_width,
                                    )
                                    .style(crate::primitives::SelectStyle::Glass)
                                    .height(height)
                                    .trigger_text(&selected)
                                    .show(ui, tokens, &choices, &display_id)
                                    .chosen
                                    {
                                        display_id = chosen;
                                    }
                                    if display_id != view.display.id {
                                        action = Some(Action::SwitchDisplay(display_id));
                                    }
                                }
                                if !primary.hidden {
                                    // `.recording-start { margin-left: var(--s-2) }`.
                                    ui.add_space(tokens.number("s-2"));
                                    let target = self.current_target();
                                    let ink = tokens.color("theme-accent-ink");
                                    let label = RichText::new(primary.label).color(ink);
                                    let recording = self.action_mode == ActionMode::Recording;
                                    // `.capture-record-dot` before Start recording,
                                    // `CaptureIcon` before Take screenshot.
                                    let glyph = egui::IdSalt::new("capture-primary-glyph");
                                    let button = egui::Button::new((
                                        egui::Atom::custom(
                                            glyph,
                                            egui::Vec2::splat(if recording { 10. } else { 16. }),
                                        ),
                                        label,
                                    ))
                                    .gap(tokens.number("s-3"))
                                    .fill(tokens.color("theme-accent"))
                                    .stroke(Stroke::NONE);
                                    // Shipping disables the primary while starting.
                                    let shown = ui
                                        .add_enabled_ui(
                                            target.is_some()
                                                && in_flight != Some(InFlight::Starting),
                                            |ui| {
                                                let shown = button.atom_ui(ui);
                                                if let Some(rect) = shown.rect(glyph)
                                                    && !recording
                                                {
                                                    paint_icon(
                                                        ui.painter(),
                                                        "capture",
                                                        rect,
                                                        1.8,
                                                        ink,
                                                    );
                                                }
                                                shown
                                            },
                                        )
                                        .inner;
                                    if let Some(rect) = shown.rect(glyph)
                                        && recording
                                    {
                                        paint_record_dot(ui, tokens, rect, target.is_some());
                                    }
                                    if shown
                                        .response
                                        .on_hover_text(format!(
                                            "{} (Enter)",
                                            primary.accessibility_label
                                        ))
                                        .clicked()
                                        && let Some(target) = target
                                    {
                                        action = Some(self.action_for_target(target));
                                    }
                                }
                            });
                            if self.action_mode == ActionMode::Recording {
                                ui.separator();
                                // Shipping `recording-options-arrive` on the Record row.
                                let now = ui.input(|input| input.time);
                                let since = *self.recording_options_since.get_or_insert(now);
                                let arrive = tokens.motion(Motion::CaptureMenuOptionsArrive);
                                let reduced = crate::motion::reduced(ui.ctx());
                                let elapsed = (now - since) * 1000.;
                                if arrive.running(elapsed, reduced) {
                                    ui.ctx().request_repaint();
                                }
                                let rect = ui.available_rect_before_wrap();
                                crate::motion::with_pose(
                                    ui,
                                    arrive.pose_at(elapsed, reduced),
                                    rect,
                                    |ui| self.show_recording_options(ui, tokens),
                                );
                            } else {
                                self.recording_options_since = None;
                            }
                            if let Some(target) =
                                self.show_note(ui, tokens, menu_mode, view.auto_start)
                            {
                                action = Some(Action::OpenPreference(target));
                            }
                            if let Some(reason) = view.recording_unavailable_reason {
                                ui.label(
                                    RichText::new(reason)
                                        .small()
                                        .color(tokens.color("theme-signal")),
                                );
                            }
                            if let Some(error) = view.error {
                                show_error_band(ui, tokens, error);
                            }
                        });
                    });
            });
        if panel.response.contains_pointer() && ui.input(|input| input.pointer.any_pressed()) {
            // A press on foreground controls must not begin a region drag below them.
            if self.mode == TargetMode::Region {
                self.region.cancel_drag();
            }
        }
        if self.mode != mode_before {
            // The surface and indicator were painted before the target click.
            ui.ctx().request_repaint();
        }
        // Selects get first refusal on Return. A target click and Return may arrive in
        // one pass; confirm the updated target, never the pre-toolbar target.
        if cancel_pressed {
            action = Some(Action::Cancel);
        } else if enter_eligible
            && ui.input(|input| input.key_pressed(egui::Key::Enter))
            && let Some(target) =
                if mode_before == TargetMode::Window && self.mode == mode_after_surface {
                    self.window.enter_target().map(window_target)
                } else {
                    self.current_target()
                }
        {
            action = Some(self.action_for_target(target));
        }
        if in_flight.is_some() {
            // Shipping ignores starts and switches while one is in flight;
            // Escape and Close still cancel.
            return action.filter(|action| *action == Action::Cancel);
        }
        self.in_flight = match action {
            Some(Action::Capture(_) | Action::StartRecording(_)) => Some(InFlight::Starting),
            Some(Action::SwitchDisplay(_)) => Some(InFlight::Switching),
            _ => None,
        };
        if self.in_flight.is_some() {
            // Paint the in-flight label until the host closes the menu.
            ui.ctx().request_repaint();
        }
        action
    }

    fn menu_mode(&self) -> MenuMode {
        match self.action_mode {
            ActionMode::Screenshot => MenuMode::Screenshot,
            ActionMode::Recording => MenuMode::Recording,
        }
    }

    /// Shipping `capture-selector-note`: the capability-driven visibility note
    /// (linked to its Preferences row when this platform can exclude the
    /// controls), then the Enter hint or the linked auto-capture notice.
    fn show_note(
        &self,
        ui: &mut egui::Ui,
        tokens: &Tokens,
        mode: MenuMode,
        auto_start: bool,
    ) -> Option<PreferenceTarget> {
        let note = capture_menu::visibility_note(
            mode,
            self.recording_capabilities.can_exclude_controls,
            self.recording_capabilities.controls_excluded,
        );
        let confirm = capture_menu::confirm_note(auto_start);
        let hint = note.hint.unwrap_or_default();
        let pieces = [
            NotePiece {
                parts: vec![
                    (note.lead, false),
                    (note.emphasis, true),
                    (note.trail.as_str(), false),
                    (hint, false),
                ],
                target: note.target,
            },
            NotePiece {
                parts: vec![(capture_menu::NOTE_SEPARATOR, false)],
                target: None,
            },
            NotePiece {
                parts: vec![(confirm.text, false)],
                target: confirm.target,
            },
        ];
        let gap = tokens.number("s-2");
        let width = pieces
            .iter()
            .map(|piece| piece.size(ui, tokens).x)
            .sum::<f32>()
            + gap * (pieces.len() - 1) as f32;
        let mut opened = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.add_space(((ui.available_width() - width) / 2.).max(0.));
            for piece in &pieces {
                if piece.show(ui, tokens).clicked() {
                    opened = piece.target;
                }
            }
        });
        opened
    }

    fn current_target(&self) -> Option<Target> {
        match self.mode {
            TargetMode::Region => self
                .region
                .can_confirm()
                .then(|| self.region.rect())
                .flatten()
                .map(Target::Region),
            TargetMode::Window => self.window.selected().map(window_target),
            TargetMode::Display => Some(Target::Display),
        }
    }

    fn current_action(&self) -> Option<Action> {
        self.current_target()
            .map(|target| self.action_for_target(target))
    }

    fn action_for_target(&self, target: Target) -> Action {
        match self.action_mode {
            ActionMode::Screenshot => Action::Capture(target),
            ActionMode::Recording => Action::StartRecording(target),
        }
    }

    /// Shipping `recording-options-row`: labelled FPS / Max resolution selects,
    /// Show cursor / Show clicks / Desktop audio switches and the microphone.
    fn show_recording_options(&mut self, ui: &mut egui::Ui, tokens: &Tokens) {
        let capabilities = self.recording_capabilities.clone();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = tokens.number("s-4");
            field(ui, tokens, capture_menu::FIELD_FPS, 76., |ui| {
                let labels = capture_menu::FPS_OPTIONS.map(capture_menu::fps_option_label);
                let choices: Vec<_> = capture_menu::FPS_OPTIONS
                    .iter()
                    .zip(&labels)
                    .map(|(fps, label)| crate::primitives::SelectOption::new(*fps, label.as_str()))
                    .collect();
                if let Some(fps) = crate::primitives::Select::new(
                    "recording-fps",
                    capture_menu::FPS_ACCESSIBILITY_LABEL,
                    ui.available_width(),
                )
                .style(crate::primitives::SelectStyle::Glass)
                .show(ui, tokens, &choices, &self.recording.frames_per_second)
                .chosen
                {
                    self.recording.frames_per_second = fps;
                }
            });
            field(ui, tokens, capture_menu::FIELD_MAX_RESOLUTION, 132., |ui| {
                let choices: Vec<_> = [
                    MaxResolution::Original,
                    MaxResolution::P1080,
                    MaxResolution::P720,
                ]
                .into_iter()
                .map(|resolution| {
                    crate::primitives::SelectOption::new(resolution, resolution_label(resolution))
                })
                .collect();
                if let Some(resolution) = crate::primitives::Select::new(
                    "recording-resolution",
                    capture_menu::MAX_RESOLUTION_ACCESSIBILITY_LABEL,
                    ui.available_width(),
                )
                .style(crate::primitives::SelectStyle::Glass)
                .show(ui, tokens, &choices, &self.recording.max_resolution)
                .chosen
                {
                    self.recording.max_resolution = resolution;
                }
            });
            for (toggle, width, available) in [
                (
                    RecordingToggle::ShowCursor,
                    92.,
                    capabilities.cursor_control,
                ),
                (
                    RecordingToggle::ShowClicks,
                    92.,
                    capabilities.click_highlights,
                ),
                (
                    RecordingToggle::DesktopAudio,
                    118.,
                    capabilities.system_audio,
                ),
            ] {
                field(ui, tokens, toggle.label(), width, |ui| {
                    let value = match toggle {
                        RecordingToggle::ShowCursor => &mut self.recording.show_cursor,
                        RecordingToggle::ShowClicks => &mut self.recording.highlight_clicks,
                        RecordingToggle::DesktopAudio => &mut self.recording.capture_system_audio,
                    };
                    if recording_switch(ui, tokens, toggle, value, available) {
                        (self.recording.show_cursor, self.recording.highlight_clicks) =
                            capture_menu::couple_pointer_options(
                                toggle,
                                self.recording.show_cursor,
                                self.recording.highlight_clicks,
                            );
                    }
                });
            }
            let width = ui.available_width().clamp(120., 240.);
            field(ui, tokens, capture_menu::FIELD_MICROPHONE, width, |ui| {
                self.show_microphone_select(ui, tokens, capabilities.microphone);
            });
        });
    }

    fn show_microphone_select(&mut self, ui: &mut egui::Ui, tokens: &Tokens, available: bool) {
        let devices = self
            .microphones
            .iter()
            .map(|device| (device.id.as_str(), device.name.as_str()))
            .collect::<Vec<_>>();
        let selected = self.recording.microphone_device_id.as_deref();
        let entries = capture_menu::microphone_entries(
            available,
            self.microphones_loading,
            selected,
            &devices,
        );
        let label = capture_menu::microphone_selected_label(
            available,
            self.microphones_loading,
            selected,
            &devices,
        );
        let mut choice = self.recording.microphone_device_id.clone();
        let width = ui.available_width();
        ui.add_enabled_ui(available && !self.microphones_loading, |ui| {
            let choices: Vec<_> = entries
                .iter()
                .map(|entry| {
                    crate::primitives::SelectOption::new(entry.id.clone(), entry.label.as_str())
                        .disabled(!entry.enabled)
                })
                .collect();
            let trigger = truncate_label(&label, 22);
            if let Some(id) = crate::primitives::Select::new(
                "recording-microphone",
                capture_menu::FIELD_MICROPHONE,
                width,
            )
            .style(crate::primitives::SelectStyle::Glass)
            .trigger_text(&trigger)
            .show(ui, tokens, &choices, &choice)
            .chosen
            {
                choice = id;
            }
        });
        self.recording.microphone_device_id = choice;
    }
}

/// One shipping `recording-field`: an uppercase caption over its control.
fn field(
    ui: &mut egui::Ui,
    tokens: &Tokens,
    label: &str,
    width: f32,
    add: impl FnOnce(&mut egui::Ui),
) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, 0.),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = tokens.number("s-3");
            // Shipping `.recording-field` renders its caption uppercase.
            ui.label(
                RichText::new(label.to_uppercase())
                    .size(tokens.number("text-2xs"))
                    .color(tokens.color("glass-text-subtle")),
            );
            add(ui);
        },
    );
}

/// Shipping `recording-toggle`: a 30×18 switch and its On/Off/Unavailable text,
/// with the unavailable reason as a tooltip. Returns true when toggled.
fn recording_switch(
    ui: &mut egui::Ui,
    tokens: &Tokens,
    toggle: RecordingToggle,
    value: &mut bool,
    available: bool,
) -> bool {
    let on = available && *value;
    let status = capture_menu::toggle_status(available, *value);
    let font = egui::FontId::proportional(tokens.number("text-xs"));
    let text_width = ui
        .painter()
        .layout_no_wrap(
            status.into(),
            font.clone(),
            tokens.color("glass-text-muted"),
        )
        .size()
        .x;
    let track = egui::vec2(30., 18.);
    let gap = tokens.number("s-3");
    let (rect, mut response) = ui.allocate_exact_size(
        egui::vec2(track.x + gap + text_width, ui.spacing().interact_size.y),
        if available {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let changed = available && response.clicked();
    if changed {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            available,
            available && *value,
            toggle.accessibility_label(),
        )
    });
    let response = if available {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response.on_hover_text(toggle.unavailable_reason())
    };
    let on = if changed { available && *value } else { on };
    let painter = ui.painter();
    let track_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.center().y - track.y / 2.),
        track,
    );
    painter.rect(
        track_rect,
        track.y / 2.,
        if on {
            tokens.color("theme-accent")
        } else {
            egui::Color32::from_black_alpha(89)
        },
        if on {
            Stroke::NONE
        } else {
            Stroke::new(1., tokens.color("glass-border-strong"))
        },
        egui::StrokeKind::Inside,
    );
    painter.circle_filled(
        egui::pos2(
            track_rect.left() + 8. + if on { 12. } else { 0. },
            track_rect.center().y,
        ),
        6.,
        tokens.color(if on {
            "theme-accent-ink"
        } else {
            "glass-text-subtle"
        }),
    );
    if response.has_focus() {
        crate::primitives::focus_indicated(ui.ctx());
        painter.rect_stroke(
            track_rect.expand(2.),
            track.y / 2. + 2.,
            Stroke::new(1., tokens.color("theme-accent")),
            egui::StrokeKind::Outside,
        );
    }
    painter.text(
        egui::pos2(track_rect.right() + gap, rect.center().y),
        Align2::LEFT_CENTER,
        status,
        font,
        tokens.color(if available && response.hovered() {
            "glass-text"
        } else {
            "glass-text-muted"
        }),
    );
    changed
}

fn resolution_label(resolution: MaxResolution) -> &'static str {
    let key = match resolution {
        MaxResolution::Original => "original",
        MaxResolution::P1080 => "p1080",
        MaxResolution::P720 => "p720",
    };
    capture_menu::RESOLUTION_OPTIONS
        .iter()
        .find(|(value, _)| *value == key)
        .map_or("Original", |(_, label)| label)
}

/// A run of note text; a `target` makes it a Preferences link with the
/// shipping external-link glyph, hover wash and accent text.
struct NotePiece<'a> {
    parts: Vec<(&'a str, bool)>,
    target: Option<PreferenceTarget>,
}

impl NotePiece<'_> {
    const PADDING: egui::Vec2 = egui::vec2(5., 2.);
    const ICON: f32 = 10.;

    fn galley(
        &self,
        ui: &egui::Ui,
        tokens: &Tokens,
        hovered: bool,
    ) -> std::sync::Arc<egui::Galley> {
        let mut job = egui::text::LayoutJob::default();
        let font = egui::FontId::proportional(tokens.number("text-xs"));
        for (text, strong) in &self.parts {
            let color = if hovered {
                tokens.color("theme-accent-text-strong")
            } else if *strong {
                tokens.color("glass-text")
            } else {
                tokens.color("glass-text-subtle")
            };
            job.append(text, 0., egui::TextFormat::simple(font.clone(), color));
        }
        ui.painter().layout_job(job)
    }

    fn size(&self, ui: &egui::Ui, tokens: &Tokens) -> egui::Vec2 {
        let text = self.galley(ui, tokens, false).size();
        if self.target.is_some() {
            text + 2. * Self::PADDING + egui::vec2(Self::ICON + 5., 0.)
        } else {
            text
        }
    }

    fn show(&self, ui: &mut egui::Ui, tokens: &Tokens) -> egui::Response {
        let size = self.size(ui, tokens);
        let Some(_) = self.target else {
            let galley = self.galley(ui, tokens, false);
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
            ui.painter()
                .galley(rect.min, galley, tokens.color("glass-text-subtle"));
            return response;
        };
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
        let text = self.parts.iter().map(|(text, _)| *text).collect::<String>();
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, &text));
        let active = response.hovered() || response.has_focus();
        let painter = ui.painter();
        if active {
            painter.rect_filled(rect, tokens.number("r-sm"), tokens.color("glass-hover"));
        }
        if response.has_focus() {
            crate::primitives::focus_indicated(ui.ctx());
            painter.rect_stroke(
                rect.expand(2.),
                tokens.number("r-sm"),
                Stroke::new(2., tokens.color("theme-accent")),
                egui::StrokeKind::Outside,
            );
        }
        let galley = self.galley(ui, tokens, active);
        let origin = rect.min + Self::PADDING;
        let icon = egui::Rect::from_min_size(
            egui::pos2(
                origin.x + galley.size().x + 5.,
                rect.center().y - Self::ICON / 2.,
            ),
            egui::vec2(Self::ICON, Self::ICON),
        );
        painter.galley(origin, galley, tokens.color("glass-text-subtle"));
        // Shipping `ExternalPreferenceIcon`: an open box with an outward arrow.
        let color = if active {
            tokens.color("theme-accent-text-strong")
        } else {
            tokens.color("glass-text-subtle").gamma_multiply(0.72)
        };
        let stroke = Stroke::new(2.4 * Self::ICON / 24., color);
        for line in
            captures_app::icons::polylines("external-link").expect("shared external-link icon")
        {
            painter.line(
                line.iter()
                    .map(|[x, y]| icon.min + egui::vec2(*x, *y) * (Self::ICON / 24.))
                    .collect(),
                stroke,
            );
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

/// Per-overlay state of the guidance chip: its motion and the pointer
/// hysteresis. Owned by the selector, so a new overlay session (a reset
/// selector) mounts a fresh chip and replays the entrance.
#[derive(Default)]
pub(crate) struct GuidanceState {
    chip: Option<capture_menu::GuidanceChip>,
    over: bool,
    /// Shipping's feedback attempt (`selectionFeedback`); a change re-keys
    /// the chip.
    feedback: u32,
    /// When the overlay first painted, for the shade's fade-in.
    shade_since: Option<f64>,
}

impl GuidanceState {
    /// A state whose shade has already faded in, for paint tests.
    #[cfg(test)]
    pub(crate) fn revealed() -> Self {
        Self {
            shade_since: Some(f64::NEG_INFINITY),
            ..Self::default()
        }
    }

    /// Opacity of the overlay's dim now: shipping fades the region shade
    /// (and New Capture's region and window shades) in over `--dur-4`
    /// `ease-in-out` once the overlay is revealed; the frozen snapshot under
    /// it is opaque from the first frame.
    pub(crate) fn shade_opacity(&mut self, ui: &egui::Ui, tokens: &Tokens) -> f32 {
        let now = ui.input(|input| input.time) * 1000.;
        let since = *self.shade_since.get_or_insert(now);
        let fade = tokens.transition(captures_app::motion::Transition::CaptureShadeFade);
        let reduced = crate::motion::reduced(ui.ctx());
        if fade.running(now - since, reduced) {
            ui.ctx().request_repaint();
        }
        fade.progress(now - since, reduced) as f32
    }
}

/// The chip's resting frame: centred, its top edge 16% down the overlay.
pub(crate) fn guidance_rect(
    surface: egui::Rect,
    tokens: &Tokens,
    title: egui::Vec2,
    hint: egui::Vec2,
) -> egui::Rect {
    let padding = egui::vec2(tokens.number("s-6"), tokens.number("s-4"));
    let size = egui::vec2(
        title.x.max(hint.x),
        title.y + capture_menu::GUIDANCE_ROW_GAP as f32 + hint.y,
    ) + 2. * padding;
    egui::Rect::from_min_size(
        egui::pos2(
            surface.center().x - size.x / 2.,
            surface.top() + capture_menu::guidance_top(surface.height().into()) as f32,
        ),
        size,
    )
}

/// Shipping `CaptureGuidance` chip, shared by New Capture and the direct
/// Region/Window overlays: a two-row glass chip 16% from the top that fades
/// and slides in, hides while `hidden` (a region drag), and ducks out of the
/// way when the pointer comes within 28 points, restoring only past a
/// 12-point leave slack. A `feedback` attempt (an empty click) re-keys it
/// with the accent border and the sideways nudge.
pub(crate) fn paint_guidance(
    ui: &egui::Ui,
    tokens: &Tokens,
    surface: egui::Rect,
    state: &mut GuidanceState,
    copy: (&str, &str),
    hidden: bool,
    feedback: u32,
) {
    let painter = ui.painter();
    let title = painter.layout_no_wrap(
        copy.0.into(),
        egui::FontId::proportional(tokens.number("text-md")),
        tokens.color("glass-text"),
    );
    let hint = painter.layout_no_wrap(
        copy.1.into(),
        egui::FontId::proportional(tokens.number("text-xs")),
        tokens.color("glass-text-muted"),
    );
    let chip = guidance_rect(surface, tokens, title.size(), hint.size());
    let over = ui
        .input(|input| input.pointer.latest_pos())
        .filter(|_| ui.input(|input| input.pointer.has_pointer()))
        .is_some_and(|pointer| {
            capture_menu::pointer_over_guidance(
                pointer.x.into(),
                pointer.y.into(),
                chip.left().into(),
                chip.top().into(),
                chip.right().into(),
                chip.bottom().into(),
                state.over,
            )
        });
    state.over = over;
    let shown = !hidden && !over;
    let now = ui.input(|input| input.time) * 1000.;
    let reduced = crate::motion::reduced(ui.ctx());
    match state.chip.as_mut() {
        Some(motion) if state.feedback == feedback => motion.set_shown(shown, now),
        Some(motion) => motion.remount(now, shown, feedback > 0),
        None => {
            state.chip = capture_menu::GuidanceChip::new(tokens, reduced, now, shown, feedback > 0);
        }
    }
    state.feedback = feedback;
    let Some(motion) = state.chip else {
        return;
    };
    if motion.animating(now) {
        ui.ctx().request_repaint();
    }
    let pose = motion.pose(now);
    if pose.opacity <= 0. {
        return;
    }
    let chip = chip.translate(egui::vec2(pose.translate_x as f32, pose.translate_y as f32));
    let mut painter = painter.clone();
    painter.multiply_opacity(pose.opacity as f32);
    let border = if pose.accent {
        tokens
            .color("theme-accent")
            .gamma_multiply(capture_menu::GUIDANCE_FEEDBACK_BORDER_ALPHA as f32)
    } else {
        tokens.color("glass-border-strong")
    };
    crate::effects::paint_box_shadows(
        &painter,
        chip,
        tokens.number("r-xl"),
        tokens.shadow("glass-shadow"),
        1.,
    );
    painter.rect(
        chip,
        tokens.number("r-xl"),
        tokens.color("glass-strong"),
        Stroke::new(1., border),
        egui::StrokeKind::Inside,
    );
    let padding_y = tokens.number("s-4");
    painter.galley(
        egui::pos2(
            chip.center().x - title.size().x / 2.,
            chip.top() + padding_y,
        ),
        title,
        egui::Color32::WHITE,
    );
    painter.galley(
        egui::pos2(
            chip.center().x - hint.size().x / 2.,
            chip.bottom() - padding_y - hint.size().y,
        ),
        hint,
        egui::Color32::WHITE,
    );
}

/// The painted guidance chip's glass body and border colour, if any.
#[cfg(test)]
pub(crate) fn painted_guidance_chip(
    shapes: &[egui::Shape],
    tokens: &Tokens,
) -> Option<(egui::Rect, Color32)> {
    let radius = tokens.number("r-xl").round() as u8;
    let fill = tokens.color("glass-strong");
    shapes.iter().find_map(|shape| match shape {
        egui::Shape::Rect(rect)
            if rect.corner_radius.nw == radius
                && rect.stroke.width == 1.
                && rect.fill.a() > 0
                && rect.fill.r() <= fill.r() =>
        {
            Some((rect.rect, rect.stroke.color))
        }
        _ => None,
    })
}

fn window_target(target: SelectionTarget) -> Target {
    match target {
        SelectionTarget::Display => Target::Display,
        SelectionTarget::Window(index) => Target::Window(index),
    }
}

/// A segment's leading glyph: a shared shipping icon, or `.capture-record-dot`.
#[derive(Clone, Copy)]
enum SegmentGlyph {
    Icon(&'static str),
    RecordDot,
}

/// One segment; its raised fill is the switch's [`SlidingIndicator`].
/// Shipping segment icons are 15 px with a 1.7 stroke; the record dot is 9 px.
fn segment(
    ui: &mut egui::Ui,
    tokens: &Tokens,
    selected: bool,
    enabled: bool,
    label: &str,
    glyph: SegmentGlyph,
) -> egui::Response {
    // `.on-media` segments: muted, lit when active or hovered, over
    // `color var(--dur-3) var(--ease-standard)`. Hover is last frame's, since
    // the label colour is set before the button lays out.
    let hover_id = ui.scope_id().with(("capture-segment-hover", label));
    let hovered = enabled && ui.data(|data| data.get_temp::<bool>(hover_id).unwrap_or(false));
    let lit = crate::motion::eased_bool(
        ui.ctx(),
        hover_id.with("colour"),
        selected || hovered,
        &tokens.transition(captures_app::motion::Transition::SegmentLabel),
    );
    let color = tokens
        .color("glass-text-muted")
        .lerp_to_gamma(tokens.color("glass-text"), lit);
    let id = egui::IdSalt::new("capture-segment-glyph");
    let side = match glyph {
        SegmentGlyph::Icon(_) => 15.,
        SegmentGlyph::RecordDot => 9.,
    };
    let button = egui::Button::new((
        egui::Atom::custom(id, egui::Vec2::splat(side)),
        RichText::new(label).color(color),
    ))
    .gap(tokens.number("s-3"))
    .fill(Color32::TRANSPARENT)
    .stroke(Stroke::NONE);
    // Paint inside the enabled scope so a disabled segment fades its glyph too.
    ui.add_enabled_ui(enabled, |ui| {
        let shown = button.atom_ui(ui);
        if let Some(rect) = shown.rect(id) {
            match glyph {
                SegmentGlyph::Icon(name) => paint_icon(ui.painter(), name, rect, 1.7, color),
                SegmentGlyph::RecordDot => {
                    ui.painter().circle_filled(
                        rect.center(),
                        side / 2.,
                        tokens.color("theme-signal"),
                    );
                }
            }
        }
        let hovered = shown.response.hovered();
        if ui.data(|data| data.get_temp::<bool>(hover_id)) != Some(hovered) {
            ui.data_mut(|data| data.insert_temp(hover_id, hovered));
            ui.ctx().request_repaint();
        }
        shown.response
    })
    .inner
}

/// Stroke a shared shipping icon (24-unit grid) into `rect`. `CaptureIcon`'s
/// spark is filled (`.capture-icon-spark`), like the shipping menu.
pub(crate) fn paint_icon(
    painter: &egui::Painter,
    name: &str,
    rect: egui::Rect,
    width: f32,
    color: Color32,
) {
    let scale = rect.width() / 24.;
    let at = |[x, y]: [f32; 2]| rect.min + egui::vec2(x * scale, y * scale);
    let stroke = Stroke::new(width * scale, color);
    let paths = captures_app::icons::paths(name).unwrap_or_default();
    for (index, d) in paths.iter().enumerate() {
        for line in captures_app::icons::flatten(d) {
            let points: Vec<egui::Pos2> = line.iter().copied().map(at).collect();
            if name == "capture" && index == 1 && points.len() > 2 {
                // Fan-fill the circular FunSaver shutter dot about its centre.
                let centre = at([18., 6.]);
                let mut mesh = egui::Mesh::default();
                mesh.colored_vertex(centre, color);
                for point in &points {
                    mesh.colored_vertex(*point, color);
                }
                for i in 1..points.len() as u32 {
                    mesh.add_triangle(0, i, i + 1);
                }
                painter.add(mesh);
            } else {
                painter.add(egui::Shape::line(points, stroke));
            }
        }
    }
}

/// Shipping `.capture-selector-close`: a 32 px quiet button with a 15 px ×.
fn close_button(ui: &mut egui::Ui, tokens: &Tokens) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(32.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close capture controls")
    });
    let hovered = response.hovered();
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, tokens.number("r-md"), tokens.color("glass-hover"));
    }
    if response.has_focus() {
        crate::primitives::focus_indicated(ui.ctx());
        painter.rect_stroke(
            rect.expand(2.),
            tokens.number("r-md"),
            Stroke::new(2., tokens.color("theme-accent")),
            egui::StrokeKind::Outside,
        );
    }
    let color = tokens.color(if hovered {
        "glass-text"
    } else {
        "glass-text-subtle"
    });
    paint_icon(
        painter,
        "close",
        egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(15.)),
        2.,
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Shipping `.capture-selector-divider`: a 1 × 24 px `--glass-border` rule.
/// Shipping `.recording-selector-error` (`role="alert"`): the panel's last row
/// after a failed start or display switch. A full-width band under the note
/// with a `--danger-border` top rule, the signal tint at 16%,
/// `--theme-signal-text` at `--text-sm`, `--s-4 --s-5` padding and the panel's
/// `--r-2xl` bottom corners. It stays until the next start or switch.
fn show_error_band(ui: &mut egui::Ui, tokens: &Tokens, error: &str) {
    // The panel frame's inner margin, which the band spans like shipping's
    // unpadded panel.
    let edge = tokens.number("s-4");
    let (pad_x, pad_y) = (tokens.number("s-5"), tokens.number("s-4"));
    // The note's own `--s-4` bottom padding sits above the band.
    ui.add_space((tokens.number("s-4") - ui.spacing().item_spacing.y).max(0.));
    let width = ui.available_width() + 2. * edge;
    let ink = tokens.color("theme-signal-text");
    let galley = ui.painter().layout(
        error.to_owned(),
        egui::FontId::proportional(tokens.number("text-sm")),
        ink,
        (width - 2. * pad_x).max(1.),
    );
    let height = galley.size().y + 2. * pad_y;
    // The frame's bottom margin completes the band's height.
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), (height - edge).max(0.)),
        egui::Sense::hover(),
    );
    let band = egui::Rect::from_min_size(
        egui::pos2(rect.left() - edge, rect.top()),
        egui::vec2(width, height),
    );
    let radius = tokens.number("r-2xl") as u8;
    let painter = ui.painter();
    painter.rect_filled(
        band,
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: radius,
            se: radius,
        },
        tokens.color("theme-signal").gamma_multiply(0.16),
    );
    painter.hline(
        band.x_range(),
        band.top() + 0.5,
        Stroke::new(1., tokens.color("danger-border")),
    );
    painter.galley(band.min + egui::vec2(pad_x, pad_y), galley, ink);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, error));
}

fn divider(ui: &mut egui::Ui, tokens: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1., 24.), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 0., tokens.color("glass-border"));
}

/// The selected segment's `glass-raised` pill, sliding over `--dur-4`.
fn paint_indicator(
    ui: &egui::Ui,
    tokens: &Tokens,
    indicator: SlidingIndicator,
    selected: egui::Rect,
) {
    let radius = ui.visuals().widgets.inactive.corner_radius;
    let fill = tokens.color("glass-raised");
    let stroke = Stroke::new(1., tokens.color("glass-border"));
    let tween = tokens.transition(Transition::SegmentedIndicator);
    indicator.finish(ui, selected, &tween, |rect| {
        egui::Shape::Rect(egui::epaint::RectShape::new(
            rect,
            radius,
            fill,
            stroke,
            egui::StrokeKind::Inside,
        ))
    });
}

/// The OS display name, with the shipping `session.display.name || "Display"` fallback.
fn display_label(display: &DisplayDescriptor) -> &str {
    let name = display.name.trim();
    if name.is_empty() { "Display" } else { name }
}

fn truncate_label(label: &str, maximum_characters: usize) -> String {
    if label.chars().count() <= maximum_characters {
        return label.into();
    }

    let mut truncated = label
        .chars()
        .take(maximum_characters.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

/// Shipping `.capture-record-dot`: a 10 px signal dot ringed in accent ink.
/// While Start recording is enabled its `::after` copy plays
/// `recording-ready-ping`, growing to twice its size as it fades; under
/// reduced motion the copy rests invisible.
fn paint_record_dot(ui: &egui::Ui, tokens: &Tokens, rect: egui::Rect, enabled: bool) {
    let centre = rect.center();
    let radius = rect.width().min(rect.height()) / 2.;
    let signal = tokens.color("theme-signal");
    if enabled {
        let reduced = crate::motion::reduced(ui.ctx());
        let now = ui.input(|input| input.time);
        let pose = tokens
            .motion(Motion::CaptureRecordReadyPing)
            .pose_repeating(now * 1000., reduced);
        if pose.opacity > 0. {
            ui.painter().circle_filled(
                centre,
                radius * pose.scale as f32,
                signal.gamma_multiply(pose.opacity as f32),
            );
        }
        if !reduced {
            ui.ctx().request_repaint();
        }
    }
    // `box-shadow: 0 0 0 1.5px var(--theme-accent-ink)` outside the dot.
    ui.painter()
        .circle_filled(centre, radius + 1.5, tokens.color("theme-accent-ink"));
    ui.painter().circle_filled(centre, radius, signal);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display() -> DisplayDescriptor {
        DisplayDescriptor {
            id: "display".into(),
            name: "Fixture display".into(),
            x: 0,
            y: 0,
            width: 1000,
            height: 720,
            scale_factor: 1.,
            is_primary: true,
        }
    }

    fn run_frame(
        ctx: &egui::Context,
        controls: &mut CaptureControls,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        panel_id: egui::Id,
    ) -> Option<Action> {
        run_frame_with_auto_start(ctx, controls, size, events, panel_id, false)
    }

    fn run_frame_with_auto_start(
        ctx: &egui::Context,
        controls: &mut CaptureControls,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        panel_id: egui::Id,
        auto_start: bool,
    ) -> Option<Action> {
        render(ctx, controls, size, events, panel_id, auto_start, None).0
    }

    /// One pass; also returns every painted text run with its screen rect.
    fn render(
        ctx: &egui::Context,
        controls: &mut CaptureControls,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        panel_id: egui::Id,
        auto_start: bool,
        error: Option<&str>,
    ) -> (Option<Action>, Vec<(String, egui::Rect)>) {
        let (action, texts, _) =
            render_shapes(ctx, controls, size, events, panel_id, auto_start, error);
        (action, texts)
    }

    type Fills = Vec<(Color32, egui::Rect)>;

    /// [`render`], plus every filled rectangle with its fill.
    fn render_shapes(
        ctx: &egui::Context,
        controls: &mut CaptureControls,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        panel_id: egui::Id,
        auto_start: bool,
        error: Option<&str>,
    ) -> (Option<Action>, Vec<(String, egui::Rect)>, Fills) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let display = display();
        let displays = [
            display.clone(),
            DisplayDescriptor {
                id: "display-2".into(),
                name: "Secondary".into(),
                x: display.width as i32,
                is_primary: false,
                ..display.clone()
            },
        ];
        let tokens = crate::tokens::load()["dark-mustard"].clone();
        ctx.begin_pass(egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        });
        let mut ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::unique("capture-controls-input-test"),
            egui::UiBuilder::new().max_rect(screen),
        );
        let action = controls.show(
            &mut ui,
            &tokens,
            View {
                panel_id,
                frozen: None,
                display: &display,
                displays: &displays,
                windows: &[],
                auto_start,
                recording_available: true,
                recording_unavailable_reason: None,
                error,
            },
            |_| None,
        );
        let mut output = ctx.end_pass();
        output.textures_delta.clear();
        fn collect(shape: &egui::Shape, texts: &mut Vec<(String, egui::Rect)>, fills: &mut Fills) {
            match shape {
                egui::Shape::Text(text) => {
                    texts.push((text.galley.text().to_owned(), text.visual_bounding_rect()));
                }
                egui::Shape::Rect(rect) => fills.push((rect.fill, rect.rect)),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, texts, fills);
                    }
                }
                _ => {}
            }
        }
        let (mut texts, mut fills) = (Vec::new(), Vec::new());
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts, &mut fills);
        }
        (action, texts, fills)
    }

    fn painted(texts: &[(String, egui::Rect)], text: &str) -> Option<egui::Rect> {
        texts
            .iter()
            .find(|(painted, _)| painted == text)
            .map(|(_, rect)| *rect)
    }

    /// Settle the Area layout and guidance animation, then return painted text.
    fn settle(
        controls: &mut CaptureControls,
        auto_start: bool,
        error: Option<&str>,
    ) -> (egui::Context, egui::Id, Vec<(String, egui::Rect)>) {
        let ctx = egui::Context::default();
        // Settle the Record row's entrance (40 ms delay, then instant); its
        // timing has its own test.
        crate::motion::set_reduced(&ctx, true);
        let panel_id = egui::Id::unique("capture-controls-settle");
        let size = egui::vec2(1280., 900.);
        for _ in 0..4 {
            render(&ctx, controls, size, vec![], panel_id, auto_start, error);
        }
        let texts = render(&ctx, controls, size, vec![], panel_id, auto_start, error).1;
        (ctx, panel_id, texts)
    }

    fn run_input(controls: &mut CaptureControls, events: Vec<egui::Event>) -> Option<Action> {
        run_frame(
            &egui::Context::default(),
            controls,
            egui::vec2(1000., 720.),
            events,
            egui::Id::unique("capture-controls-input-toolbar"),
        )
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn click(
        ctx: &egui::Context,
        controls: &mut CaptureControls,
        position: egui::Pos2,
        panel_id: egui::Id,
    ) {
        run_frame(
            ctx,
            controls,
            egui::vec2(1000., 720.),
            vec![
                egui::Event::PointerMoved(position),
                pointer_button(position, true),
            ],
            panel_id,
        );
        run_frame(
            ctx,
            controls,
            egui::vec2(1000., 720.),
            vec![pointer_button(position, false)],
            panel_id,
        );
    }

    #[test]
    fn enter_after_target_toggles_confirms_only_the_selected_region() {
        let ctx = egui::Context::default();
        crate::motion::set_reduced(&ctx, true);
        let panel_id = egui::Id::unique("capture-controls-target-confirm");
        let size = egui::vec2(1000., 720.);
        let mut controls = CaptureControls::default();
        controls.region.exercise(
            0,
            Bounds {
                width: 1000.,
                height: 720.,
            },
        );
        // exercise(0) drags (120, 90) → (520, 330), not the full display.
        let expected = Target::Region(Rect {
            x: 120.,
            y: 90.,
            width: 400.,
            height: 240.,
        });
        for _ in 0..4 {
            render(&ctx, &mut controls, size, vec![], panel_id, false, None);
        }
        for label in ["Full screen", "Region"] {
            let texts = render(&ctx, &mut controls, size, vec![], panel_id, false, None).1;
            click(
                &ctx,
                &mut controls,
                painted(&texts, label).unwrap().center(),
                panel_id,
            );
        }
        assert_eq!(controls.mode(), TargetMode::Region);
        assert_eq!(
            run_frame(
                &ctx,
                &mut controls,
                size,
                vec![key(egui::Key::Enter)],
                panel_id
            ),
            Some(Action::Capture(expected)),
        );
        assert_eq!(controls.mode(), TargetMode::Region);
    }

    #[test]
    fn enter_batched_with_region_click_confirms_the_new_target() {
        let ctx = egui::Context::default();
        crate::motion::set_reduced(&ctx, true);
        let panel_id = egui::Id::unique("capture-controls-batched-confirm");
        let size = egui::vec2(1000., 720.);
        let mut controls = CaptureControls::default();
        controls.region.exercise(
            0,
            Bounds {
                width: 1000.,
                height: 720.,
            },
        );
        let expected = Target::Region(Rect {
            x: 120.,
            y: 90.,
            width: 400.,
            height: 240.,
        });
        controls.mode = TargetMode::Display;
        for _ in 0..4 {
            render(&ctx, &mut controls, size, vec![], panel_id, false, None);
        }
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, false, None).1;
        let region = painted(&texts, "Region").unwrap().center();
        run_frame(
            &ctx,
            &mut controls,
            size,
            vec![
                egui::Event::PointerMoved(region),
                pointer_button(region, true),
            ],
            panel_id,
        );
        let action = run_frame(
            &ctx,
            &mut controls,
            size,
            vec![pointer_button(region, false), key(egui::Key::Enter)],
            panel_id,
        );
        assert_eq!(controls.mode(), TargetMode::Region);
        assert_eq!(action, Some(Action::Capture(expected)));
    }

    #[test]
    fn display_select_handles_return_without_starting_capture() {
        let ctx = egui::Context::default();
        crate::motion::set_reduced(&ctx, true);
        let panel_id = egui::Id::unique("capture-controls-select-keys");
        let size = egui::vec2(1000., 720.);
        let mut controls = CaptureControls {
            mode: TargetMode::Display,
            ..Default::default()
        };
        for _ in 0..4 {
            render(&ctx, &mut controls, size, vec![], panel_id, false, None);
        }
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, false, None).1;
        let trigger = texts
            .iter()
            .filter(|(text, _)| text == "Fixture display")
            .map(|(_, rect)| *rect)
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap();
        click(&ctx, &mut controls, trigger.center(), panel_id);
        assert!(egui::Popup::is_any_open(&ctx));
        assert_eq!(
            run_frame(
                &ctx,
                &mut controls,
                size,
                vec![key(egui::Key::Enter)],
                panel_id
            ),
            None
        );
        assert!(!egui::Popup::is_any_open(&ctx));
        assert_eq!(controls.in_flight(), None);
    }

    #[test]
    fn explicit_window_target_clears_a_stale_desktop_choice() {
        let ctx = egui::Context::default();
        crate::motion::set_reduced(&ctx, true);
        let panel_id = egui::Id::unique("capture-controls-desktop-to-window");
        let size = egui::vec2(1000., 720.);
        let mut controls = CaptureControls::default();
        controls.window.exercise(0, |_| None);
        controls.mode = TargetMode::Display;
        for _ in 0..4 {
            render(&ctx, &mut controls, size, vec![], panel_id, false, None);
        }
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, false, None).1;
        click(
            &ctx,
            &mut controls,
            painted(&texts, "Window").unwrap().center(),
            panel_id,
        );
        assert_eq!(run_frame(&ctx, &mut controls, size, vec![], panel_id), None);
        assert_eq!(controls.mode(), TargetMode::Window);
        assert_eq!(controls.window(), None);
    }

    #[test]
    fn target_switching_retains_settled_region_and_window_choices() {
        let mut controls = CaptureControls::default();
        controls.region.exercise(
            0,
            Bounds {
                width: 1000.,
                height: 720.,
            },
        );
        controls.window.exercise(0, |_| Some(2));
        controls.mode = TargetMode::Window;
        assert_eq!(controls.current_target(), Some(Target::Window(2)));
        controls.mode = TargetMode::Region;
        assert!(matches!(controls.current_target(), Some(Target::Region(_))));
        controls.mode = TargetMode::Display;
        assert_eq!(controls.current_target(), Some(Target::Display));
    }

    #[test]
    fn keyboard_target_shortcuts_apply_shipping_selection_policy_without_auto_start() {
        let bounds = Bounds {
            width: 1000.,
            height: 720.,
        };
        let mut controls = CaptureControls::default();
        controls.region.exercise(0, bounds);
        let settled_region = controls.region();
        controls.window.exercise(0, |_| Some(2));

        controls.apply_target_shortcut(CaptureShortcut::Window);
        assert_eq!(controls.mode(), TargetMode::Window);
        assert_eq!(controls.window(), Some(SelectionTarget::Window(2)));
        assert_eq!(controls.window.hovered(), None);
        assert_eq!(controls.region(), settled_region);

        controls.apply_target_shortcut(CaptureShortcut::Display);
        assert_eq!(controls.mode(), TargetMode::Display);
        assert_eq!(controls.window(), None);
        assert_eq!(controls.window.hovered(), None);
        assert_eq!(controls.region(), settled_region);
        assert_eq!(
            run_frame_with_auto_start(
                &egui::Context::default(),
                &mut controls,
                egui::vec2(1000., 720.),
                vec![],
                egui::Id::unique("capture-controls-shortcut-auto-start"),
                true,
            ),
            None,
            "keyboard target changes must not arm pointer auto-start",
        );

        controls.window.exercise(0, |_| Some(1));
        controls.apply_target_shortcut(CaptureShortcut::Region);
        assert_eq!(controls.mode(), TargetMode::Region);
        assert_eq!(controls.window(), None);
        assert_eq!(controls.window.hovered(), None);
        assert_eq!(controls.region(), settled_region);
    }

    #[test]
    fn inactive_region_release_settles_at_pointer_up_without_auto_capture() {
        for shortcut in [CaptureShortcut::Display, CaptureShortcut::Window] {
            for auto_start in [false, true] {
                for (aspect, modifiers, width, height) in [
                    ("Free", egui::Modifiers::NONE, 310., 170.),
                    ("16 : 9", egui::Modifiers::NONE, 310., 174.375),
                    ("16 : 9", egui::Modifiers::SHIFT, 310., 310.),
                ] {
                    let ctx = egui::Context::default();
                    crate::motion::set_reduced(&ctx, true);
                    let panel_id = egui::Id::unique("inactive-region-release");
                    let size = egui::vec2(1000., 720.);
                    let mut controls = CaptureControls::default();
                    for _ in 0..4 {
                        render(
                            &ctx,
                            &mut controls,
                            size,
                            vec![],
                            panel_id,
                            auto_start,
                            None,
                        );
                    }
                    if aspect != "Free" {
                        let texts = render(
                            &ctx,
                            &mut controls,
                            size,
                            vec![],
                            panel_id,
                            auto_start,
                            None,
                        )
                        .1;
                        click(
                            &ctx,
                            &mut controls,
                            painted(&texts, "Free").unwrap().center(),
                            panel_id,
                        );
                        let texts = render(
                            &ctx,
                            &mut controls,
                            size,
                            vec![],
                            panel_id,
                            auto_start,
                            None,
                        )
                        .1;
                        click(
                            &ctx,
                            &mut controls,
                            painted(&texts, aspect).unwrap().center(),
                            panel_id,
                        );
                    }
                    let frame = |controls: &mut CaptureControls, events| {
                        run_frame_with_auto_start(
                            &ctx, controls, size, events, panel_id, auto_start,
                        )
                    };
                    assert_eq!(
                        frame(
                            &mut controls,
                            vec![
                                egui::Event::PointerMoved(egui::pos2(140., 180.)),
                                pointer_button(egui::pos2(140., 180.), true),
                            ],
                        ),
                        None
                    );
                    assert_eq!(
                        frame(
                            &mut controls,
                            vec![egui::Event::PointerMoved(egui::pos2(380., 300.))],
                        ),
                        None
                    );
                    controls.apply_target_shortcut(shortcut);
                    // A shortcut can switch the rendered surface before pointer-up
                    // is consumed. Neither the last drag motion nor subsequent
                    // motion/modifier changes are the release's geometry.
                    assert_eq!(
                        frame(
                            &mut controls,
                            vec![
                                egui::Event::PointerButton {
                                    pos: egui::pos2(450., 350.),
                                    button: egui::PointerButton::Primary,
                                    pressed: false,
                                    modifiers,
                                },
                                egui::Event::PointerMoved(egui::pos2(700., 470.)),
                                egui::Event::ModifiersChanged(if modifiers.shift {
                                    egui::Modifiers::NONE
                                } else {
                                    egui::Modifiers::SHIFT
                                }),
                            ],
                        ),
                        None,
                        "inactive region release must never start the active target"
                    );
                    controls.apply_target_shortcut(CaptureShortcut::Region);
                    assert_eq!(frame(&mut controls, vec![]), None);
                    assert_eq!(
                        frame(&mut controls, vec![key(egui::Key::Enter)]),
                        Some(Action::Capture(Target::Region(Rect {
                            x: 140.,
                            y: 180.,
                            width,
                            height,
                        }))),
                        "{shortcut:?}, auto_start={auto_start}, aspect={aspect}, {modifiers:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn recording_shortcuts_switch_mode_preserve_region_and_require_confirmation() {
        let mut controls = CaptureControls::default();
        controls.region.exercise(
            0,
            Bounds {
                width: 1000.,
                height: 720.,
            },
        );
        let region = controls.region();
        for (shortcut, target) in [
            (CaptureShortcut::RecordWindow, TargetMode::Window),
            (CaptureShortcut::RecordDisplay, TargetMode::Display),
            (CaptureShortcut::RecordRegion, TargetMode::Region),
        ] {
            controls.window.exercise(0, |_| Some(2));
            controls.apply_target_shortcut(shortcut);
            assert_eq!(controls.mode(), target);
            assert_eq!(controls.action_mode, ActionMode::Recording);
            assert_eq!(controls.region(), region);
            assert_eq!(
                controls.window(),
                (target == TargetMode::Window).then_some(SelectionTarget::Window(2))
            );
            assert_eq!(controls.window.hovered(), None);
            assert_eq!(
                run_frame_with_auto_start(
                    &egui::Context::default(),
                    &mut controls,
                    egui::vec2(1000., 720.),
                    vec![],
                    egui::Id::unique("record-shortcut"),
                    true
                ),
                None
            );
        }
        assert!(matches!(
            run_input(&mut controls, vec![key(egui::Key::Enter)]),
            Some(Action::StartRecording(Target::Region(_)))
        ));
        // The host answers a start by closing the menu or ending it.
        controls.end_in_flight();
        controls.apply_target_shortcut(CaptureShortcut::Display);
        assert_eq!(controls.action_mode, ActionMode::Screenshot);
        assert_eq!(
            run_input(&mut controls, vec![key(egui::Key::Enter)]),
            Some(Action::Capture(Target::Display))
        );
    }

    #[test]
    fn starts_and_switches_show_shipping_in_flight_labels_until_settled() {
        let panel_id = egui::Id::unique("in-flight");
        let size = egui::vec2(1000., 720.);
        let ctx = egui::Context::default();
        let mut controls = CaptureControls {
            mode: TargetMode::Display,
            ..Default::default()
        };
        let frame = |controls: &mut CaptureControls, events| {
            render(&ctx, controls, size, events, panel_id, false, None)
        };
        // The Area sizes itself on its first pass.
        frame(&mut controls, vec![]);
        assert!(painted(&frame(&mut controls, vec![]).1, "Capture").is_some());
        let (action, _) = frame(&mut controls, vec![key(egui::Key::Enter)]);
        assert_eq!(action, Some(Action::Capture(Target::Display)));
        assert_eq!(controls.in_flight(), Some(InFlight::Starting));
        let (action, texts) = frame(&mut controls, vec![key(egui::Key::Enter)]);
        assert_eq!(action, None, "a start in flight ignores Enter");
        assert!(painted(&texts, "Capturing…").is_some(), "{texts:?}");
        assert_eq!(
            frame(&mut controls, vec![key(egui::Key::Escape)]).0,
            Some(Action::Cancel),
            "Escape still cancels"
        );
        controls.end_in_flight();
        assert!(painted(&frame(&mut controls, vec![]).1, "Capture").is_some());

        controls.action_mode = ActionMode::Recording;
        let (action, _) = frame(&mut controls, vec![key(egui::Key::Enter)]);
        assert_eq!(action, Some(Action::StartRecording(Target::Display)));
        let texts = frame(&mut controls, vec![]).1;
        assert!(painted(&texts, "Starting…").is_some(), "{texts:?}");
        controls.end_in_flight();

        // Auto-start hides the primary, but not while a start is in flight.
        controls.in_flight = Some(InFlight::Starting);
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, true, None).1;
        assert!(painted(&texts, "Starting…").is_some(), "{texts:?}");
        controls.in_flight = Some(InFlight::Switching);
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, false, None).1;
        assert!(painted(&texts, "Switching…").is_some(), "{texts:?}");
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, true, None).1;
        assert!(
            painted(&texts, "Switching…").is_none(),
            "auto-start keeps it hidden"
        );
        controls.end_in_flight();
        assert!(painted(&frame(&mut controls, vec![]).1, "Start recording").is_some());
    }

    #[test]
    fn microphones_enumerate_once_when_the_menu_first_shows_record() {
        let mut capabilities = RecordingCapabilities::current(false);
        capabilities.microphone = true;
        let mut controls = CaptureControls::default();
        controls.configure_recording(&RecordingSettings::default(), capabilities.clone());
        assert!(
            !controls.take_microphone_request(),
            "Screenshot mode lists none"
        );
        controls.action_mode = ActionMode::Recording;
        assert!(controls.take_microphone_request());
        assert!(controls.microphones_loading);
        assert!(!controls.take_microphone_request());
        controls.set_microphones(vec![]);
        assert!(!controls.microphones_loading);
        capabilities.microphone = false;
        controls.configure_recording(&RecordingSettings::default(), capabilities);
        assert!(
            !controls.take_microphone_request(),
            "no microphone, no request"
        );
    }

    #[test]
    fn reset_clears_choices_and_returns_to_empty_region() {
        let mut controls = CaptureControls::default();
        controls.region.exercise(
            0,
            Bounds {
                width: 1000.,
                height: 720.,
            },
        );
        controls.window.exercise(0, |_| Some(1));
        controls.reset();
        assert_eq!(controls.mode(), TargetMode::Region);
        assert!(controls.region().is_none());
        assert!(controls.window().is_none());
        assert!(controls.current_target().is_none());
    }

    #[test]
    fn display_change_retains_mode_but_clears_display_local_choices() {
        let mut controls = CaptureControls::default();
        controls.region.exercise(
            0,
            Bounds {
                width: 1000.,
                height: 720.,
            },
        );
        controls.window.exercise(0, |_| Some(1));
        controls.mode = TargetMode::Window;
        controls.reset_for_display_change();
        assert_eq!(controls.mode(), TargetMode::Window);
        assert!(controls.region().is_none());
        assert!(controls.window().is_none());
    }

    #[test]
    fn empty_desktop_click_changes_window_segment_to_full_screen() {
        let ctx = egui::Context::default();
        let panel_id = egui::Id::unique("capture-controls-desktop-click");
        let mut controls = CaptureControls {
            mode: TargetMode::Window,
            ..Default::default()
        };
        run_frame(
            &ctx,
            &mut controls,
            egui::vec2(1000., 720.),
            vec![],
            panel_id,
        );
        click(&ctx, &mut controls, egui::pos2(100., 100.), panel_id);
        assert_eq!(controls.mode(), TargetMode::Display);
        assert_eq!(controls.current_target(), Some(Target::Display));
    }

    #[test]
    fn escape_cancels_but_enter_requires_a_valid_target() {
        let mut controls = CaptureControls::default();
        assert_eq!(run_input(&mut controls, vec![key(egui::Key::Enter)]), None);
        assert_eq!(
            run_input(&mut controls, vec![key(egui::Key::Escape)]),
            Some(Action::Cancel)
        );

        controls.region.exercise(
            0,
            Bounds {
                width: 1000.,
                height: 720.,
            },
        );
        assert!(matches!(
            run_input(&mut controls, vec![key(egui::Key::Enter)]),
            Some(Action::Capture(Target::Region(_)))
        ));
    }

    #[test]
    fn narrow_toolbar_stays_inside_sixteen_point_monitor_margins() {
        let ctx = egui::Context::default();
        let panel_id = egui::Id::unique("capture-controls-narrow-toolbar");
        let mut controls = CaptureControls {
            mode: TargetMode::Display,
            ..Default::default()
        };
        for _ in 0..2 {
            run_frame(
                &ctx,
                &mut controls,
                egui::vec2(768., 720.),
                vec![],
                panel_id,
            );
        }
        let rect = ctx
            .memory(|memory| memory.area_rect(panel_id))
            .expect("capture toolbar area");
        assert!(rect.left() >= 16., "left edge was {}", rect.left());
        assert!(rect.right() <= 752., "right edge was {}", rect.right());
        assert!(rect.bottom() <= 704., "bottom edge was {}", rect.bottom());
    }

    #[test]
    fn wide_toolbar_keeps_shipping_width_and_center_across_targets() {
        let ctx = egui::Context::default();
        let panel_id = egui::Id::unique("capture-controls-wide-toolbar");
        let size = egui::vec2(1280., 900.);
        let mut controls = CaptureControls::default();
        let mut rects = Vec::new();
        for mode in [TargetMode::Region, TargetMode::Window, TargetMode::Display] {
            controls.mode = mode;
            for _ in 0..2 {
                run_frame(&ctx, &mut controls, size, vec![], panel_id);
            }
            rects.push(ctx.memory(|memory| memory.area_rect(panel_id)).unwrap());
        }

        for rect in &rects {
            assert!((rect.width() - 854.).abs() <= 1., "width was {rect:?}");
            assert!((rect.center().x - 640.).abs() <= 1., "center was {rect:?}");
            assert!((rect.bottom() - 874.).abs() <= 1., "bottom was {rect:?}");
        }
    }

    #[test]
    fn toolbar_background_drag_moves_and_clamps_without_starting_region() {
        let ctx = egui::Context::default();
        let panel_id = egui::Id::unique("capture-controls-movable-toolbar");
        let size = egui::vec2(1000., 720.);
        let mut controls = CaptureControls::default();
        for _ in 0..2 {
            run_frame(&ctx, &mut controls, size, vec![], panel_id);
        }
        let original = ctx.memory(|memory| memory.area_rect(panel_id)).unwrap();
        let start = egui::pos2(original.center().x, original.bottom() - 10.);
        run_frame(
            &ctx,
            &mut controls,
            size,
            vec![
                egui::Event::PointerMoved(start),
                pointer_button(start, true),
            ],
            panel_id,
        );
        let destination = egui::pos2(4., 4.);
        run_frame(
            &ctx,
            &mut controls,
            size,
            vec![egui::Event::PointerMoved(destination)],
            panel_id,
        );
        run_frame(
            &ctx,
            &mut controls,
            size,
            vec![pointer_button(destination, false)],
            panel_id,
        );

        let moved = ctx.memory(|memory| memory.area_rect(panel_id)).unwrap();
        assert_ne!(moved, original);
        assert!(moved.left() >= 16., "left edge was {}", moved.left());
        assert!(moved.top() >= 16., "top edge was {}", moved.top());
        assert!(controls.region().is_none());
    }

    #[test]
    fn narrow_display_label_is_unicode_safe() {
        assert_eq!(truncate_label("Built-in display", 8), "Built-i…");
        assert_eq!(truncate_label("主ディスプレイ", 8), "主ディスプレイ");
    }

    #[test]
    fn display_label_uses_os_name_then_shipping_fallback() {
        let mut named = display();
        named.name = "  Built-in Retina Display ".into();
        assert_eq!(display_label(&named), "Built-in Retina Display");
        named.name = " ".into();
        assert_eq!(display_label(&named), "Display");
    }

    #[test]
    fn record_dot_pings_while_ready_and_rests_under_reduced_motion() {
        let tokens = crate::tokens::load().remove("dark-mustard").unwrap();
        let circles = |reduced: bool, enabled: bool| {
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(Default::default(), |ui| {
                crate::motion::set_reduced(ui.ctx(), reduced);
                let rect =
                    egui::Rect::from_center_size(egui::pos2(20., 20.), egui::Vec2::splat(10.));
                paint_record_dot(ui, &tokens, rect, enabled);
            });
            output.textures_delta.clear();
            let circles: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Circle(circle) => Some((circle.radius, circle.fill)),
                    _ => None,
                })
                .collect();
            let repaints = output
                .viewport_output
                .values()
                .any(|viewport| viewport.repaint_delay.is_zero());
            (circles, repaints)
        };
        let signal = tokens.color("theme-signal");
        let (ping, repaint) = circles(false, true);
        assert_eq!(ping.len(), 3, "ping copy, ink ring and dot");
        // The copy grows from the dot to twice its size as it fades from 0.7.
        assert!(ping[0].0 >= 5. && ping[0].0 <= 10., "{:?}", ping[0]);
        assert!(
            ping[0].1.a() <= signal.gamma_multiply(0.7).a(),
            "{:?}",
            ping[0]
        );
        assert_eq!(ping[2], (5., signal));
        assert_eq!(ping[1].0, 6.5);
        assert!(repaint, "the ping keeps animating");
        let (still, _) = circles(true, true);
        assert_eq!(
            still.len(),
            2,
            "reduced motion rests on the invisible final frame"
        );
        let (disabled, _) = circles(false, false);
        assert_eq!(
            disabled.len(),
            2,
            "no ping while Start recording is disabled"
        );
    }

    #[test]
    fn primary_button_follows_shipping_labels_and_auto_start_hide_rule() {
        let mut controls = CaptureControls::default();
        let (_, _, texts) = settle(&mut controls, false, None);
        assert!(painted(&texts, "Capture").is_some());
        let (_, _, texts) = settle(&mut controls, true, None);
        assert!(
            painted(&texts, "Capture").is_none(),
            "auto-start hides the button"
        );
        let (_, _, texts) = settle(&mut controls, true, Some("Display changed"));
        assert!(painted(&texts, "Retry capture").is_some());
        assert!(painted(&texts, "Display changed").is_some());
        controls.action_mode = ActionMode::Recording;
        let (_, _, texts) = settle(&mut controls, false, None);
        assert!(painted(&texts, "Start recording").is_some());
    }

    #[test]
    fn failed_start_keeps_the_menu_and_selections_with_the_shipping_error_band() {
        let tokens = crate::tokens::load()["dark-mustard"].clone();
        let mut controls = CaptureControls::recording_fixture();
        controls.region.exercise(
            0,
            Bounds {
                width: 1000.,
                height: 720.,
            },
        );
        let region = controls.region().expect("fixture region");
        let (ctx, panel_id, _) = settle(&mut controls, false, None);
        let size = egui::vec2(1280., 900.);
        let (action, _) = render(
            &ctx,
            &mut controls,
            size,
            vec![key(egui::Key::Enter)],
            panel_id,
            false,
            None,
        );
        assert_eq!(action, Some(Action::StartRecording(Target::Region(region))));
        assert_eq!(controls.in_flight(), Some(InFlight::Starting));

        // The host keeps the menu open: the in-flight state ends and the
        // error shows inline; the mode, target and region are untouched.
        controls.end_in_flight();
        let error = "Could not create the recording draft.";
        let (_, texts, fills) = render_shapes(
            &ctx,
            &mut controls,
            size,
            vec![],
            panel_id,
            false,
            Some(error),
        );
        assert!(painted(&texts, "Starting…").is_none(), "{texts:?}");
        assert!(painted(&texts, "Start recording").is_some(), "{texts:?}");
        assert_eq!(controls.action_mode, ActionMode::Recording);
        assert_eq!(controls.mode(), TargetMode::Region);
        assert_eq!(controls.region(), Some(region));

        // Shipping `.recording-selector-error`: the last row, spanning the
        // panel under the note, tinted with the signal at 16%.
        let text = painted(&texts, error).expect("inline error");
        let note = painted(&texts, capture_menu::confirm_note(false).text).expect("note");
        assert!(text.top() > note.bottom(), "{text:?} below {note:?}");
        // The Area is still fading in (test time is frozen), so match the
        // band by geometry and hue rather than its exact premultiplied fill.
        let (tint, band) = fills
            .iter()
            .filter(|(_, rect)| rect.contains_rect(text) && rect.top() > note.bottom())
            .min_by(|a, b| a.1.area().total_cmp(&b.1.area()))
            .copied()
            .unwrap_or_else(|| panic!("error band {text:?} {fills:?}"));
        assert!(
            tint.r() > 2 * tint.g() && tint.r() > 2 * tint.b(),
            "signal tint {tint:?}"
        );
        let panel = fills
            .iter()
            .map(|(_, rect)| *rect)
            .filter(|rect| rect.width() < size.x && *rect != band && rect.contains_rect(band))
            .max_by(|a, b| a.area().total_cmp(&b.area()))
            .expect("the band sits inside the panel");
        assert!(
            (band.left() - panel.left()).abs() <= 1.5,
            "{band:?} in {panel:?}"
        );
        assert!(
            (band.right() - panel.right()).abs() <= 1.5,
            "{band:?} in {panel:?}"
        );
        assert!(
            (band.bottom() - panel.bottom()).abs() <= 1.5,
            "{band:?} in {panel:?}"
        );
        assert!(band.contains_rect(text), "{text:?} inside {band:?}");
        assert!(
            (text.left() - band.left() - tokens.number("s-5")).abs() <= 2.,
            "--s-5 inline padding"
        );

        // Retry: the same start is offered again and clears nothing else.
        let (action, _) = render(
            &ctx,
            &mut controls,
            size,
            vec![key(egui::Key::Enter)],
            panel_id,
            false,
            Some(error),
        );
        assert_eq!(action, Some(Action::StartRecording(Target::Region(region))));
        controls.end_in_flight();
        // Under auto-start the hidden primary returns as Retry recording.
        let (_, _, texts) = settle(&mut controls, true, Some(error));
        assert!(painted(&texts, "Retry recording").is_some(), "{texts:?}");
        // Or pick something else: another target still acts.
        controls.mode = TargetMode::Display;
        let (action, _) = render(
            &ctx,
            &mut controls,
            size,
            vec![key(egui::Key::Enter)],
            panel_id,
            false,
            Some(error),
        );
        assert_eq!(action, Some(Action::StartRecording(Target::Display)));
    }

    #[test]
    fn escape_with_an_open_menu_select_closes_it_and_cancels_once_like_shipping() {
        // Shipping's selector listens for Escape on `window` in the capture
        // phase, so one press closes an open CustomSelect and cancels the
        // capture ("lets one Escape close an open control and cancel the
        // selector exactly once"). The wgpu menu keeps that order.
        let mut controls = CaptureControls {
            mode: TargetMode::Display,
            ..Default::default()
        };
        let (ctx, panel_id, texts) = settle(&mut controls, false, None);
        let size = egui::vec2(1280., 900.);
        // The display identity also paints the name; the trigger is in the
        // toolbar below it.
        let trigger = texts
            .iter()
            .filter(|(text, _)| text == "Fixture display")
            .map(|(_, rect)| *rect)
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("display select trigger");
        let at = trigger.center();
        let press = |controls: &mut CaptureControls, events| {
            render(&ctx, controls, size, events, panel_id, false, None).0
        };
        assert_eq!(
            press(
                &mut controls,
                vec![egui::Event::PointerMoved(at), pointer_button(at, true)]
            ),
            None
        );
        assert_eq!(press(&mut controls, vec![pointer_button(at, false)]), None);
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, false, None).1;
        assert!(egui::Popup::is_any_open(&ctx), "the listbox is open");
        assert!(
            painted(&texts, "Secondary — 1000×720").is_some(),
            "{texts:?}"
        );

        assert_eq!(
            press(&mut controls, vec![key(egui::Key::Escape)]),
            Some(Action::Cancel),
            "one Escape cancels the capture"
        );
        assert!(
            !egui::Popup::is_any_open(&ctx),
            "the same Escape closed the listbox"
        );
        assert_eq!(controls.in_flight(), None);
    }

    #[test]
    fn visibility_note_follows_capabilities_and_links_to_preferences() {
        let mut controls = CaptureControls::default();
        let (ctx, panel_id, texts) = settle(&mut controls, true, None);
        let expected = if cfg!(target_os = "linux") {
            "These controls will show in screenshots"
        } else {
            "These controls won’t show in screenshots"
        };
        assert!(painted(&texts, expected).is_some(), "{texts:?}");
        let auto_start = painted(&texts, capture_menu::AUTO_START_NOTE).expect("auto-start link");
        let size = egui::vec2(1280., 900.);
        let position = auto_start.center();
        render(
            &ctx,
            &mut controls,
            size,
            vec![
                egui::Event::PointerMoved(position),
                pointer_button(position, true),
            ],
            panel_id,
            true,
            None,
        );
        let (action, _) = render(
            &ctx,
            &mut controls,
            size,
            vec![pointer_button(position, false)],
            panel_id,
            true,
            None,
        );
        assert_eq!(
            action,
            Some(Action::OpenPreference(
                PreferenceTarget::AutoStartOnSelection
            ))
        );
        let (_, _, texts) = settle(&mut controls, false, None);
        assert!(painted(&texts, "Press Enter to confirm").is_some());
    }

    #[test]
    fn record_options_row_arrives_after_the_shipping_delay_and_never_under_reduced_motion() {
        let mut controls = CaptureControls::recording_fixture();
        let ctx = egui::Context::default();
        let panel_id = egui::Id::unique("capture-controls-arrival");
        let size = egui::vec2(1280., 900.);
        // The first frames fall inside the 40 ms delay: the row is invisible.
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, false, None).1;
        assert!(painted(&texts, "FPS").is_none(), "{texts:?}");
        for _ in 0..30 {
            render(&ctx, &mut controls, size, vec![], panel_id, false, None);
        }
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, false, None).1;
        assert!(painted(&texts, "FPS").is_some(), "{texts:?}");

        // Reduced motion keeps the delay, then lands at rest with no frames between.
        let mut controls = CaptureControls::recording_fixture();
        let ctx = egui::Context::default();
        crate::motion::set_reduced(&ctx, true);
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, false, None).1;
        assert!(painted(&texts, "FPS").is_none(), "{texts:?}");
        for _ in 0..3 {
            render(&ctx, &mut controls, size, vec![], panel_id, false, None);
        }
        let texts = render(&ctx, &mut controls, size, vec![], panel_id, false, None).1;
        assert!(painted(&texts, "FPS").is_some(), "{texts:?}");
    }

    #[test]
    fn recording_row_uses_labelled_fields_switch_states_and_microphone_loading() {
        let mut controls = CaptureControls::recording_fixture();
        let mut capabilities = RecordingCapabilities::current(false);
        capabilities.cursor_control = true;
        capabilities.click_highlights = false;
        capabilities.microphone = true;
        controls.configure_recording(&RecordingSettings::default(), capabilities);
        assert!(
            controls.take_microphone_request(),
            "Record asks for devices"
        );
        assert!(!controls.take_microphone_request(), "once per menu");
        let (_, _, texts) = settle(&mut controls, false, None);
        for label in [
            "FPS",
            "MAX RESOLUTION",
            "SHOW CURSOR",
            "SHOW CLICKS",
            "DESKTOP AUDIO",
            "MICROPHONE",
            "Unavailable",
            "Off",
        ] {
            assert!(
                painted(&texts, label).is_some(),
                "{label} missing: {texts:?}"
            );
        }
        assert!(painted(&texts, "Loading microphones…").is_none());
        controls.recording.microphone_device_id = Some("missing".into());
        let (_, _, texts) = settle(&mut controls, false, None);
        assert!(
            painted(&texts, "Loading microphone…").is_some(),
            "{texts:?}"
        );
        controls.set_microphones(vec![]);
        let (_, _, texts) = settle(&mut controls, false, None);
        assert!(
            painted(&texts, "Selected microphone").is_some(),
            "{texts:?}"
        );
    }

    #[test]
    fn full_screen_shows_display_identity_with_record_fps() {
        let mut controls = CaptureControls {
            mode: TargetMode::Display,
            ..Default::default()
        };
        let (_, _, texts) = settle(&mut controls, false, None);
        assert!(painted(&texts, "Fixture display").is_some());
        assert!(painted(&texts, "1000 × 720").is_some());
        assert!(painted(&texts, "Click to capture this display").is_none());
        controls.action_mode = ActionMode::Recording;
        let (_, _, texts) = settle(&mut controls, false, None);
        assert!(
            painted(&texts, "1000 × 720 · 60 FPS").is_some(),
            "{texts:?}"
        );
    }

    #[test]
    fn menu_guidance_uses_shipping_copy_and_hides_after_window_selection() {
        let mut controls = CaptureControls::default();
        let (_, _, texts) = settle(&mut controls, false, None);
        let chip = painted(&texts, "Drag to select a region").expect("region guidance");
        assert!(painted(&texts, "Shift for square · Esc to cancel").is_some());
        assert!(
            (chip.top() - 900. * 0.16).abs() < 24.,
            "chip at 16%: {chip:?}"
        );
        controls.mode = TargetMode::Window;
        let (_, _, texts) = settle(&mut controls, false, None);
        assert!(painted(&texts, "Select a window to continue").is_some());
        controls.window.exercise(0, |_| Some(0));
        let (_, _, texts) = settle(&mut controls, false, None);
        assert!(painted(&texts, "Select a window to continue").is_none());
    }
}
