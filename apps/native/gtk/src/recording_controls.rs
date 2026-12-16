//! Live recording controls. New Capture transfers its X11 selection and
//! capture guard here; on Wayland it hands over a ScreenCast portal target
//! (and a Region drawn over its still). Sessions and media never live on
//! GTK's thread. The parent capture guard survives pauses, screenshots and
//! hiding.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use captures_app::capture_flow::{self, CaptureFlow};
use captures_app::recording_hud::{self as hud, Control};
use captures_capture::{DisplayDescriptor, XcapBackend};
use captures_recording::{
    AudioOptions, CaptureRect, GifOptions, RecordingKind, RecordingOptions,
    RecordingSessionSnapshot, RecordingState, RecordingTarget,
};
use captures_recording_platform::worker::{Command, Event, Worker};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::{Host, emit, widgets::Icon};

const TITLE: &str = "Captures Recording Controls";
/// The HUD note for a ScreenCast window take, whose stream omits it.
const PORTAL_WINDOW_NOTE: &str = "Capture is limited to the portal-selected window";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    Prepare,
    Countdown,
    Start,
    None,
    Change,
    Refresh,
    Restart,
    Finish,
    Discard,
    Confirm,
}

type TooltipPlacement = (Control, &'static str, i32, i32, i32, i32);

pub struct Controls {
    pub window: gtk::ApplicationWindow,
    pub flow: RefCell<CaptureFlow>,
    host: Weak<Host>,
    worker: RefCell<Worker>,
    wake: crate::wake::Wake,
    display: RefCell<Option<DisplayDescriptor>>,
    settings: captures_settings::AppSettings,
    target: Option<RecordingTarget>,
    /// Wayland Region: the rectangle drawn over New Capture's still, in
    /// that still's pixels, and the still's size.
    portal_region: Option<(CaptureRect, (u32, u32))>,
    hidden: Vec<gtk::Window>,
    snapshot: RefCell<Option<RecordingSessionSnapshot>>,
    pending: Cell<Pending>,
    accepted: Cell<bool>,
    closing: Cell<bool>,
    polled: Cell<Instant>,
    poll_pending: Cell<bool>,
    clock: Cell<Instant>,
    elapsed: gtk::Label,
    status: gtk::Label,
    dot: gtk::Box,
    error: gtk::Label,
    error_text: RefCell<hud::ErrorLine>,
    meter: gtk::ProgressBar,
    buttons: Vec<(Control, gtk::Button, Option<Icon>)>,
    /// The accessible labels and error visibility last announced, so the
    /// 50 ms poll only notifies screen readers when they change.
    announced_labels: RefCell<HashMap<Control, &'static str>>,
    announced_error_hidden: Cell<Option<bool>>,
    last_status: Cell<&'static str>,
    last_elapsed_seconds: Cell<Option<u64>>,
    last_error_label: RefCell<String>,
    last_tooltip_animated: Cell<Option<bool>>,
    last_tooltip_state: RefCell<Option<TooltipPlacement>>,
    announced_tooltip_hidden: Cell<Option<bool>>,
    tooltip_layer: gtk::Fixed,
    tooltip: gtk::Label,
    tooltip_hover: Cell<Option<Control>>,
    notice: RefCell<Option<gtk::ApplicationWindow>>,
    confirmation: RefCell<Option<gtk::MessageDialog>>,
    /// Shipping's region guide for a Region take, until it ends or fails.
    guide: RefCell<Option<gtk::ApplicationWindow>>,
}

impl Host {
    /// Deliberately not a tray/menu capability yet. This launch flag tests the
    /// real HUD/session boundary without implying capture-menu parity.
    pub fn record_display(self: &Rc<Self>) {
        if self.restore_recording_controls() {
            return;
        }
        if self.capture.borrow().is_some() {
            return self.capture_failed("A capture is already in progress");
        }
        let settings = captures_settings::load(&self.settings_file).unwrap_or_default();
        if crate::capture::wayland(self) {
            let host = self.clone();
            glib::spawn_future_local(async move {
                if !crate::capture::screencast_available().await {
                    return host.capture_failed(crate::capture::SCREENCAST_UNAVAILABLE);
                }
                // The portal's picker chooses the screen; nothing of
                // Captures stays mapped for consent or the take.
                let hidden: Vec<gtk::Window> = host
                    .app
                    .windows()
                    .into_iter()
                    .filter(|window| window.is_visible())
                    .collect();
                for window in &hidden {
                    window.set_visible(false);
                }
                host.record_portal(RecordingTarget::PortalDisplay, None, settings, hidden);
            });
            return;
        }
        let flow = match CaptureFlow::begin(0) {
            Ok(flow) => flow,
            Err(error) => return self.capture_failed(&error),
        };
        let controls = Controls::new(self, flow, None, None, None, settings, Vec::new());
        *self.recorder.borrow_mut() = Some(controls.clone());
        controls.watch();
        glib::spawn_future_local(async move {
            let display = gio::spawn_blocking(|| {
                let id = crate::capture::pointer_display()?;
                XcapBackend
                    .displays()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|display| display.id == id)
                    .ok_or_else(|| "The selected display is no longer available".to_owned())
            })
            .await
            .unwrap_or_else(|_| Err("The display worker stopped".into()));
            if controls.closing.get() {
                return;
            }
            match display {
                Ok(display) if controls.current() => {
                    *controls.display.borrow_mut() = Some(display);
                    controls.send(Command::VerifyToolchain {
                        generation: controls.generation(),
                    });
                }
                Ok(_) => controls.end(),
                Err(error) => {
                    if let Some(host) = controls.host.upgrade() {
                        host.capture_failed(&error);
                    }
                    controls.end();
                }
            }
        });
    }

    pub fn record_selected(
        self: &Rc<Self>,
        flow: CaptureFlow,
        display: DisplayDescriptor,
        target: RecordingTarget,
        settings: captures_settings::AppSettings,
        hidden: Vec<gtk::Window>,
    ) {
        let controls = Controls::new(
            self,
            flow,
            Some(display),
            Some(target.clone()),
            None,
            settings,
            hidden,
        );
        // Before the controls first show, so they stack above it.
        if let (Some(display), RecordingTarget::Region { rect, .. }) =
            (controls.display.borrow().as_ref(), &target)
        {
            *controls.guide.borrow_mut() = region_guide(self, display, *rect);
        }
        *self.recorder.borrow_mut() = Some(controls.clone());
        controls.watch();
        glib::spawn_future_local(async move {
            glib::timeout_future(crate::capture::SETTLE).await;
            controls.send(Command::VerifyToolchain {
                generation: controls.generation(),
            });
        });
    }

    /// Wayland: record a ScreenCast portal target. The portal asks for the
    /// screen or window when each segment starts (after the countdown), as
    /// shipping's portal recorder; no restore token is kept, so every
    /// segment asks again. `hidden` (every Captures window) returns when the
    /// take ends.
    pub fn record_portal(
        self: &Rc<Self>,
        target: RecordingTarget,
        region: Option<(CaptureRect, (u32, u32))>,
        settings: captures_settings::AppSettings,
        hidden: Vec<gtk::Window>,
    ) {
        let flow = match CaptureFlow::begin_portal(0) {
            Ok(flow) => flow,
            Err(error) => {
                for window in &hidden {
                    window.set_visible(true);
                }
                return self.capture_failed(&error);
            }
        };
        emit(
            "portal-recording",
            serde_json::json!({"target": target, "region": region.map(|(rect, _)| rect)}),
        );
        let controls = Controls::new(self, flow, None, Some(target), region, settings, hidden);
        *self.recorder.borrow_mut() = Some(controls.clone());
        controls.watch();
        glib::spawn_future_local(async move {
            glib::timeout_future(crate::capture::SETTLE).await;
            controls.send(Command::VerifyToolchain {
                generation: controls.generation(),
            });
        });
    }

    pub fn restore_recording_controls(&self) -> bool {
        if let Some(controls) = self.recorder.borrow().as_ref() {
            controls.restore();
            true
        } else {
            false
        }
    }
}

impl Controls {
    fn watch(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        // Worker events wake `drain()` immediately via `self.wake`; this timer
        // only drives the 1-second elapsed display, 500 ms mic snapshots, and
        // capture-flow cancellation checks (4 Hz instead of 20 Hz).
        glib::timeout_add_local(Duration::from_millis(250), move || {
            let Some(controls) = weak.upgrade().filter(|c| !c.closing.get()) else {
                return glib::ControlFlow::Break;
            };
            controls.drain();
            glib::ControlFlow::Continue
        });
    }

    fn generation(&self) -> u64 {
        self.flow.borrow().generation()
    }
    fn current(&self) -> bool {
        self.flow.borrow().is_current()
    }
    fn send(&self, command: Command) {
        self.worker.borrow().send(command);
    }

    fn new(
        host: &Rc<Host>,
        flow: CaptureFlow,
        display: Option<DisplayDescriptor>,
        target: Option<RecordingTarget>,
        portal_region: Option<(CaptureRect, (u32, u32))>,
        settings: captures_settings::AppSettings,
        hidden: Vec<gtk::Window>,
    ) -> Rc<Self> {
        let window = gtk::ApplicationWindow::builder()
            .application(&host.app)
            .title(TITLE)
            .decorated(false)
            .resizable(false)
            .build();
        window.add_css_class("captures");
        window.add_css_class("recording-controls-window");
        let outer = gtk::Box::new(gtk::Orientation::Vertical, 5);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 2);
        card.add_css_class("recording-hud");
        // A portal window stream never contains the controls.
        let privacy = gtk::Label::new(None);
        if target == Some(RecordingTarget::PortalWindow) {
            privacy.set_text(PORTAL_WINDOW_NOTE);
        } else {
            // Shipping's `.recording-hud-privacy strong`: bold in `--glass-text`.
            let note = captures_app::capture_menu::visibility_note(
                captures_app::capture_menu::MenuMode::Recording,
                false,
                false,
            );
            let strong = host.tokens.borrow().rgba("glass-text");
            privacy.set_markup(&format!(
                "{}<span weight=\"bold\" foreground=\"#{:02x}{:02x}{:02x}\" fgalpha=\"{}%\">{}</span>{}{}",
                note.lead,
                (strong.red() * 255.).round() as u8,
                (strong.green() * 255.).round() as u8,
                (strong.blue() * 255.).round() as u8,
                (strong.alpha() * 100.).round().max(1.) as u8,
                note.emphasis,
                note.trail,
                note.hint.unwrap_or_default()
            ));
        }
        privacy.add_css_class("recording-hud-privacy");
        card.append(&privacy);
        // `.recording-hud-main` (12 px gap) holding `.recording-hud-status`:
        // an 11 px dot column, an 8 px gap and the text, 96 px at least.
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let status_group = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("recording-hud-dot");
        dot.set_valign(gtk::Align::Center);
        dot.set_margin_end(1);
        status_group.append(&dot);
        let status_column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        status_column.set_size_request(77, -1);
        let elapsed = gtk::Label::new(Some("0:00"));
        elapsed.add_css_class("recording-hud-time");
        elapsed.set_xalign(0.);
        let status = gtk::Label::new(Some("STARTING…"));
        status.add_css_class("recording-hud-status");
        status.set_xalign(0.);
        status_column.append(&elapsed);
        status_column.append(&status);
        status_group.append(&status_column);
        row.append(&status_group);
        let meter = gtk::ProgressBar::new();
        meter.add_css_class("recording-hud-meter");
        meter.update_property(&[gtk::accessible::Property::Label("Microphone level")]);
        meter.set_size_request(34, -1);
        meter.set_valign(gtk::Align::Center);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        actions.add_css_class("recording-hud-actions");
        let buttons = Control::ALL
            .into_iter()
            .map(|control| {
                if control == Control::Microphone {
                    actions.append(&meter);
                }
                let button = gtk::Button::new();
                let icon = if control == Control::Stop {
                    button.add_css_class("recording-stop");
                    let square = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    square.add_css_class("recording-stop-square");
                    square.set_halign(gtk::Align::Center);
                    square.set_valign(gtk::Align::Center);
                    button.set_child(Some(&square));
                    None
                } else {
                    let icon = Icon::new("pause", 16);
                    icon.set_halign(gtk::Align::Center);
                    icon.set_valign(gtk::Align::Center);
                    button.set_child(Some(&icon));
                    Some(icon)
                };
                if control == Control::Delete {
                    button.add_css_class("recording-discard");
                }
                if control == Control::Hide {
                    button.set_margin_start(4);
                }
                actions.append(&button);
                (control, button, icon)
            })
            .collect();
        row.append(&actions);
        card.append(&row);
        outer.append(&card);
        let error = gtk::Label::new(None);
        error.add_css_class("recording-hud-error");
        error.set_ellipsize(gtk::pango::EllipsizeMode::End);
        error.set_max_width_chars(65);
        // Keep the transparent native surface stable when an error arrives.
        error.set_size_request(-1, 16);
        outer.append(&error);
        // Keep tooltips inside the existing transparent HUD, without a popup
        // surface that can steal focus or intercept recording controls.
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&outer));
        let tooltip_layer = gtk::Fixed::new();
        tooltip_layer.set_can_target(false);
        overlay.add_overlay(&tooltip_layer);
        let tooltip = gtk::Label::builder()
            .accessible_role(gtk::AccessibleRole::Tooltip)
            .build();
        tooltip.add_css_class("recording-hud-tooltip");
        tooltip.update_state(&[gtk::accessible::State::Hidden(true)]);
        tooltip_layer.put(&tooltip, 0., 0.);
        window.set_child(Some(&overlay));
        window.connect_realize(|w| crate::capture_bar::point_at_buttons(w.upcast_ref()));
        let target_controls: Rc<RefCell<Option<Weak<Self>>>> = Rc::default();
        let target_slot = target_controls.clone();
        let wake = crate::wake::Wake::new(move || {
            if let Some(controls) = target_slot
                .borrow()
                .as_ref()
                .and_then(Weak::upgrade)
                .filter(|c| !c.closing.get())
            {
                controls.drain();
            }
        });
        let wake_worker = wake.clone();
        let worker = Worker::new(
            || {
                let (ffmpeg, ffprobe) = crate::recording::media_tools();
                captures_media::MediaToolchain::new(ffmpeg, ffprobe)
            },
            move || wake_worker.notify(),
            capture_flow::is_current,
        );
        let controls = Rc::new(Self {
            window,
            flow: RefCell::new(flow),
            host: Rc::downgrade(host),
            worker: RefCell::new(worker),
            wake,
            display: RefCell::new(display),
            settings,
            target,
            portal_region,
            hidden,
            snapshot: RefCell::default(),
            pending: Cell::new(Pending::Prepare),
            accepted: Cell::new(false),
            closing: Cell::new(false),
            polled: Cell::new(Instant::now()),
            poll_pending: Cell::new(false),
            clock: Cell::new(Instant::now()),
            elapsed,
            status,
            dot,
            error,
            error_text: RefCell::default(),
            meter,
            buttons,
            announced_labels: RefCell::default(),
            announced_error_hidden: Cell::new(None),
            last_status: Cell::new(""),
            last_elapsed_seconds: Cell::new(None),
            last_error_label: RefCell::default(),
            last_tooltip_animated: Cell::new(None),
            last_tooltip_state: RefCell::new(None),
            announced_tooltip_hidden: Cell::new(None),
            tooltip_layer,
            tooltip,
            tooltip_hover: Cell::new(None),
            notice: RefCell::default(),
            confirmation: RefCell::default(),
            guide: RefCell::default(),
        });
        *target_controls.borrow_mut() = Some(Rc::downgrade(&controls));
        for (control, button, _) in &controls.buttons {
            let (control, weak) = (*control, Rc::downgrade(&controls));
            button.connect_clicked(move |_| {
                if let Some(controls) = weak.upgrade() {
                    controls.action(control);
                }
            });
            let weak = Rc::downgrade(&controls);
            button.connect_has_focus_notify(move |_| {
                if let Some(controls) = weak.upgrade() {
                    controls.refresh_tooltip();
                }
            });
        }
        // Hit-test at the window so disabled controls also show shipping's
        // immediate tooltip; their accessible names retain the disabled reason.
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&controls);
        motion.connect_enter(move |_, x, y| {
            if let Some(controls) = weak.upgrade() {
                controls.hover_tooltip(x, y);
            }
        });
        let weak = Rc::downgrade(&controls);
        motion.connect_motion(move |_, x, y| {
            if let Some(controls) = weak.upgrade() {
                controls.hover_tooltip(x, y);
            }
        });
        let weak = Rc::downgrade(&controls);
        motion.connect_leave(move |_| {
            if let Some(controls) = weak.upgrade() {
                controls.tooltip_hover.set(None);
                controls.refresh_tooltip();
            }
        });
        controls.window.add_controller(motion);
        let weak = Rc::downgrade(&controls);
        controls.window.connect_unmap(move |_| {
            if let Some(controls) = weak.upgrade() {
                controls.tooltip_hover.set(None);
                controls.refresh_tooltip();
            }
        });
        let weak = Rc::downgrade(&controls);
        controls.window.connect_close_request(move |_| {
            if let Some(controls) = weak.upgrade() {
                if controls
                    .snapshot
                    .borrow()
                    .as_ref()
                    .is_some_and(|s| s.state == RecordingState::Failed)
                {
                    controls.end();
                } else {
                    controls.action(Control::Stop);
                }
            }
            glib::Propagation::Stop
        });
        // Drag only the status/blank chrome, never a button or meter. A
        // layer surface stays where the compositor anchors it.
        let layered = controls.place();
        let drag = gtk::GestureClick::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        if !layered {
            status_column.add_controller(drag.clone());
        }
        let window = controls.window.downgrade();
        drag.connect_pressed(move |gesture, _, x, y| {
            if let Some(window) = window.upgrade()
                && let Some(surface) = window.surface().and_downcast::<gdk::Toplevel>()
                && let Some(device) = gesture.current_event_device()
            {
                let origin = status_column
                    .compute_point(&window, &gtk::graphene::Point::new(x as f32, y as f32));
                if let Some(point) = origin {
                    surface.begin_move(
                        &device,
                        1,
                        f64::from(point.x()),
                        f64::from(point.y()),
                        gesture.current_event_time(),
                    );
                }
            }
        });
        controls.refresh();
        controls
    }

    fn input(&self) -> hud::Input {
        let snapshot = self.snapshot.borrow();
        let child = self
            .host
            .upgrade()
            .is_some_and(|host| host.capture.borrow().is_some());
        hud::Input {
            state: if self.pending.get() == Pending::Finish {
                RecordingState::Finalizing
            } else {
                snapshot
                    .as_ref()
                    .map_or(RecordingState::Countdown, |s| s.state)
            },
            busy: self.pending.get() != Pending::None || child,
            has_microphone: snapshot
                .as_ref()
                .is_some_and(|s| s.options.audio.microphone_device_id.is_some()),
            microphone_muted: snapshot
                .as_ref()
                .is_some_and(|s| s.options.audio.microphone_muted),
            hide_available: self
                .host
                .upgrade()
                .is_some_and(|host| host.tray.borrow().is_some()),
        }
    }

    fn refresh(&self) {
        let input = self.input();
        let view = hud::present(&input);
        if self.last_status.replace(view.status_label) != view.status_label {
            self.status.set_label(&view.status_label.to_uppercase());
        }
        let mut classes = vec![
            "recording-hud-dot",
            match view.dot {
                hud::Dot::Signal => "signal",
                hud::Dot::Accent => "accent",
                hud::Dot::Info => "info",
                hud::Dot::Subtle => "subtle",
            },
        ];
        if view.pulsing && self.dot.settings().is_gtk_enable_animations() {
            classes.push("pulsing");
        }
        // This runs every 50 ms, and setting classes restyles the dot even
        // when they are unchanged.
        if self.dot.css_classes() != classes {
            self.dot.set_css_classes(&classes);
        }
        let elapsed = self.snapshot.borrow().as_ref().map_or(0, |s| s.elapsed_ms)
            + if view.timer_running && self.pending.get() != Pending::Finish {
                self.clock.get().elapsed().as_millis() as u64
            } else {
                0
            };
        let seconds = elapsed / 1000;
        if self.last_elapsed_seconds.replace(Some(seconds)) != Some(seconds) {
            self.elapsed.set_label(&if seconds >= 3600 {
                format!(
                    "{}:{:02}:{:02}",
                    seconds / 3600,
                    seconds / 60 % 60,
                    seconds % 60
                )
            } else {
                format!("{}:{:02}", seconds / 60, seconds % 60)
            });
        }
        if self.meter.is_visible() != view.show_meter {
            self.meter.set_visible(view.show_meter);
        }
        for (control, button, icon) in &self.buttons {
            let state = view.control(*control);
            if button.is_sensitive() != state.enabled {
                button.set_sensitive(state.enabled);
            }
            if self
                .announced_labels
                .borrow_mut()
                .insert(*control, state.label)
                != Some(state.label)
            {
                button.update_property(&[gtk::accessible::Property::Label(state.label)]);
            }
            if state.selected {
                if !button.has_css_class("active") {
                    button.add_css_class("active");
                }
            } else if button.has_css_class("active") {
                button.remove_css_class("active");
            }
            if let (Some(icon), Some(name)) = (icon, state.icon) {
                icon.set_name(name);
            }
        }
        let snapshot = self.snapshot.borrow();
        let error = self
            .error_text
            .borrow()
            .line(snapshot.as_ref().and_then(|s| s.error.as_deref()));
        let error_label = error.as_deref().map(hud::error_message).unwrap_or_default();
        if *self.last_error_label.borrow() != error_label {
            self.error.set_label(&error_label);
            *self.last_error_label.borrow_mut() = error_label;
        }
        let error_opacity = if error.is_some() { 1. } else { 0. };
        if (self.error.opacity() - error_opacity).abs() > f64::EPSILON {
            self.error.set_opacity(error_opacity);
        }
        if self.announced_error_hidden.replace(Some(error.is_none())) != Some(error.is_none()) {
            self.error
                .update_state(&[gtk::accessible::State::Hidden(error.is_none())]);
        }
        self.refresh_tooltip();
    }

    fn hover_tooltip(&self, x: f64, y: f64) {
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        let control = self.buttons.iter().find_map(|(control, button, _)| {
            button
                .compute_bounds(&self.window)
                .filter(|bounds| bounds.contains_point(&point))
                .map(|_| *control)
        });
        self.tooltip_hover.set(control);
        self.refresh_tooltip();
    }

    fn refresh_tooltip(&self) {
        use captures_app::tray_notice::LogicalRect;

        let animated = self.tooltip.settings().is_gtk_enable_animations();
        if self.last_tooltip_animated.replace(Some(animated)) != Some(animated) {
            if animated {
                self.tooltip.add_css_class("animated");
            } else {
                self.tooltip.remove_css_class("animated");
            }
        }
        // Read actual focus, including after sensitivity changes during a
        // recording command, rather than retaining a separate focus owner.
        let owner = self
            .tooltip_hover
            .get()
            .or_else(|| {
                self.buttons
                    .iter()
                    .find_map(|(control, button, _)| button.has_focus().then_some(*control))
            })
            .filter(|_| self.window.is_mapped());
        let Some(control) = owner else {
            if self.tooltip.has_css_class("showing") {
                self.tooltip.remove_css_class("showing");
            }
            *self.last_tooltip_state.borrow_mut() = None;
            if self.announced_tooltip_hidden.replace(Some(true)) != Some(true) {
                self.tooltip
                    .update_state(&[gtk::accessible::State::Hidden(true)]);
            }
            return;
        };
        let Some((_, button, _)) = self.buttons.iter().find(|(c, _, _)| *c == control) else {
            return;
        };
        let Some(anchor) = button.compute_bounds(&self.tooltip_layer) else {
            return;
        };
        let view = hud::present(&self.input());
        let text = view.control(control).tooltip;
        let state_key = (
            control,
            text,
            anchor.x().round() as i32,
            anchor.y().round() as i32,
            self.window.width(),
            self.window.height(),
        );
        if *self.last_tooltip_state.borrow() == Some(state_key) {
            return;
        }
        *self.last_tooltip_state.borrow_mut() = Some(state_key);
        self.tooltip.set_label(text);
        let (_, width, _, _) = self.tooltip.measure(gtk::Orientation::Horizontal, -1);
        let (_, height, _, _) = self.tooltip.measure(gtk::Orientation::Vertical, width);
        let frame = hud::tooltip_frame(
            LogicalRect::new(
                anchor.x().into(),
                anchor.y().into(),
                anchor.width().into(),
                anchor.height().into(),
            ),
            f64::from(width) - hud::TOOLTIP_PADDING_X * 2. - 2.,
            f64::from(height) - hud::TOOLTIP_PADDING_Y * 2. - 2.,
            control.tooltip_right_aligned(),
            1.,
            LogicalRect::new(
                0.,
                0.,
                self.window.width().into(),
                self.window.height().into(),
            ),
        );
        self.tooltip_layer.move_(&self.tooltip, frame.x, frame.y);
        if self.announced_tooltip_hidden.replace(Some(false)) != Some(false) {
            self.tooltip
                .update_state(&[gtk::accessible::State::Hidden(false)]);
        }
        if !self.tooltip.has_css_class("showing") {
            self.tooltip.add_css_class("showing");
        }
    }

    fn drain(self: &Rc<Self>) {
        loop {
            let event = self.worker.borrow().try_recv();
            let Some(event) = event else { break };
            self.event(event);
            if self.closing.get() {
                return;
            }
        }
        if !self.current()
            && !matches!(
                self.pending.get(),
                Pending::Finish | Pending::Discard | Pending::Countdown
            )
        {
            // Session lock/loss saves an accepted take. Escape before acceptance
            // cancels only the pending take, never a previously accepted one.
            if self.snapshot.borrow().is_some() {
                self.stop_cancelled();
            }
        }
        if self.pending.get() == Pending::None
            && self.accepted.get()
            && !self.poll_pending.get()
            && self.polled.get().elapsed() >= Duration::from_millis(500)
        {
            self.poll_pending.set(true);
            self.polled.set(Instant::now());
            self.send(Command::Snapshot {
                generation: self.generation(),
            });
        }
        self.refresh();
    }

    fn stop_cancelled(&self) {
        let generation = self.generation();
        if self.accepted.get() {
            self.finish();
        } else {
            self.pending.set(Pending::Discard);
            self.send(Command::Discard { generation });
        }
    }

    fn finish(&self) {
        if let Some(snapshot) = self.snapshot.borrow_mut().as_mut()
            && snapshot.state == RecordingState::Recording
        {
            snapshot.elapsed_ms += self.clock.get().elapsed().as_millis() as u64;
        }
        self.clock.set(Instant::now());
        if let Some(host) = self.host.upgrade() {
            self.pending.set(Pending::Finish);
            self.send(Command::Finish {
                generation: self.generation(),
                history_root: host.history_root.clone(),
            });
        }
    }

    fn snapshot(&self, snapshot: RecordingSessionSnapshot) {
        self.clock.set(Instant::now());
        self.error_text
            .borrow_mut()
            .apply(hud::ErrorEvent::Warning {
                warning: snapshot.warning.clone(),
            });
        emit(
            "recording-state",
            serde_json::json!({"state": snapshot.state, "elapsedMs": snapshot.elapsed_ms}),
        );
        // Shipping removes the region guide when a take fails.
        if snapshot.state == RecordingState::Failed {
            self.guide
                .borrow_mut()
                .take()
                .inspect(|guide| guide.destroy());
        }
        *self.snapshot.borrow_mut() = Some(snapshot);
    }

    /// The region guide window, so a screenshot beside the take hides it.
    pub fn guide(&self) -> Option<gtk::Window> {
        self.guide
            .borrow()
            .as_ref()
            .map(|guide| guide.clone().upcast())
    }

    fn event(self: &Rc<Self>, event: Event) {
        // A session-loss decision can be queued behind a start/pause/snapshot.
        // That earlier reply must not reopen the HUD or submit a second finish.
        if matches!(self.pending.get(), Pending::Finish | Pending::Discard)
            && !matches!(event, Event::Finished { .. } | Event::Discarded { .. })
        {
            return;
        }
        match event {
            Event::ToolchainVerified { result, .. } => match result {
                Ok(()) if self.current() => {
                    // A portal target names no monitor; the portal picks it.
                    let display = self.display.borrow().clone();
                    let portal = self.target.as_ref().is_some_and(RecordingTarget::is_portal);
                    let settings = &self.settings.recording;
                    let options = RecordingOptions {
                        kind: RecordingKind::Video,
                        target: self
                            .target
                            .clone()
                            .unwrap_or_else(|| RecordingTarget::Display {
                                display_id: display
                                    .as_ref()
                                    .expect("display before verification")
                                    .id
                                    .clone(),
                            }),
                        frames_per_second: settings.video_fps,
                        max_resolution: settings.video_max_resolution,
                        countdown_seconds: settings.countdown_seconds,
                        // Wayland offers no cursor, click or keystroke
                        // options (New Capture shows them Unavailable, and
                        // shipping records no cursor there).
                        show_cursor: settings.show_cursor && !portal,
                        highlight_clicks: settings.highlight_clicks && !portal,
                        show_keystrokes: settings.show_keystrokes && !portal,
                        audio: AudioOptions {
                            capture_system_audio: settings.capture_system_audio,
                            microphone_device_id: settings.microphone_device_id.clone(),
                            mono_output: settings.mono_audio,
                            ..AudioOptions::default()
                        },
                        gif: GifOptions::default(),
                    };
                    if let Some(host) = self.host.upgrade() {
                        self.send(Command::Prepare {
                            generation: self.generation(),
                            options,
                            recovery_root: host.history_root.with_file_name("recording-recovery"),
                            display,
                        });
                    }
                }
                result => {
                    if let Err(error) = result
                        && let Some(host) = self.host.upgrade()
                    {
                        host.capture_failed(&error);
                    }
                    self.end();
                }
            },
            Event::Prepared { result, .. } => match result {
                Ok(snapshot) => {
                    self.snapshot(snapshot);
                    self.countdown(false);
                }
                Err(error) => {
                    if let Some(host) = self.host.upgrade() {
                        host.capture_failed(&error);
                    }
                    self.end();
                }
            },
            Event::Restarted { result, .. } => match result {
                Ok(snapshot) => {
                    self.error_text
                        .borrow_mut()
                        .apply(hud::ErrorEvent::SessionChanged);
                    self.snapshot(snapshot);
                    self.accepted.set(false);
                    self.countdown(true);
                }
                Err(error) => self.failed(error),
            },
            Event::Started { result, .. } => match result {
                Ok(snapshot) => {
                    self.snapshot(snapshot);
                    let accepted = self.flow.borrow_mut().disarm_escape().is_ok();
                    if accepted {
                        self.accepted.set(true);
                        self.pending.set(Pending::None);
                        self.restore();
                    } else {
                        self.stop_cancelled();
                    }
                }
                Err(failure) => {
                    if let Some(snapshot) = failure.snapshot {
                        self.snapshot(*snapshot);
                    }
                    if !self.current() {
                        self.stop_cancelled();
                    } else {
                        self.failed(failure.error);
                    }
                }
            },
            Event::Paused { result, .. } => match result {
                Ok(snapshot) => {
                    self.snapshot(snapshot);
                    self.pending.set(Pending::None);
                }
                Err(error) => self.failed(error),
            },
            Event::MicrophoneMuted { result, .. } => match result {
                Ok(snapshot) => {
                    self.snapshot(snapshot);
                    self.pending.set(Pending::None);
                }
                Err(failure) => {
                    if let Some(snapshot) = failure.snapshot {
                        self.snapshot(*snapshot);
                    }
                    self.failed(failure.error);
                }
            },
            Event::Snapshot {
                result,
                microphone_peak,
                ..
            } => {
                self.poll_pending.set(false);
                self.meter
                    .set_fraction(f64::from(microphone_peak.clamp(0., 1.)));
                match result {
                    Ok(snapshot) => {
                        let failed = snapshot.state == RecordingState::Failed
                            && self
                                .snapshot
                                .borrow()
                                .as_ref()
                                .is_none_or(|s| s.state != RecordingState::Failed);
                        self.snapshot(snapshot);
                        let refreshed = self.pending.get() == Pending::Refresh;
                        if refreshed {
                            self.pending.set(Pending::None);
                        }
                        if failed || refreshed {
                            self.restore();
                        }
                    }
                    Err(error) => {
                        // No session snapshot is available. Keep recovery and
                        // expose Retry/Delete rather than repeatedly querying.
                        self.pending.set(Pending::None);
                        if let Some(snapshot) = self.snapshot.borrow_mut().as_mut() {
                            snapshot.state = RecordingState::Failed;
                        }
                        self.error_text
                            .borrow_mut()
                            .apply(hud::ErrorEvent::ActionFailed { message: error });
                        self.restore();
                    }
                }
            }
            Event::Finished { result, .. } => match result {
                Ok(recording) => {
                    if let Some(host) = self.host.upgrade() {
                        emit(
                            "recording-saved",
                            serde_json::json!({"id": recording.entry.id}),
                        );
                        if let Some(history) = host.history.borrow().as_ref() {
                            history.reload();
                        }
                        if self.settings.show_mini_previews {
                            host.show_captured_preview(recording.entry.clone());
                        }
                        if self.settings.recording.open_editor_after_recording {
                            host.show_recording(&recording.entry.id);
                        }
                        if let Some(warning) = recording.warning {
                            host.show_error(&warning);
                        }
                    }
                    self.end();
                }
                Err(error) => self.terminal_error(error),
            },
            Event::Discarded { result, .. } => match result {
                Ok(_) => {
                    emit("recording-discarded", serde_json::json!({}));
                    self.end();
                }
                Err(error) => self.terminal_error(error),
            },
            Event::SelectRegion { frame, reply, .. } => {
                // The first granted frame of a Wayland Region take. The
                // rectangle was drawn over New Capture's still: it applies
                // only to a stream of the same size (one screen). Otherwise
                // refuse rather than guess which part of the desktop it is.
                let size = (frame.width(), frame.height());
                let rect = self
                    .portal_region
                    .filter(|(_, still)| *still == size)
                    .map(|(rect, _)| rect);
                emit(
                    "portal-region-frame",
                    serde_json::json!({"frame": [size.0, size.1], "accepted": rect.is_some()}),
                );
                if rect.is_none() {
                    let still = self.portal_region.map_or((0, 0), |(_, still)| still);
                    if let Some(host) = self.host.upgrade() {
                        host.capture_failed(&format!(
                            "The shared screen ({} × {}) is not the desktop the region was \
                             drawn on ({} × {}). Record Full screen, or share the same screen.",
                            size.0, size.1, still.0, still.1
                        ));
                    }
                    self.flow.borrow().cancel();
                }
                let _ = reply.send(rect);
            }
            Event::Microphones { .. } | Event::Retired => {}
        }
        if !self.closing.get() {
            self.refresh();
        }
    }

    fn countdown(self: &Rc<Self>, restart: bool) {
        let seconds = self.settings.recording.countdown_seconds;
        let result = if restart {
            self.flow.borrow_mut().restart_countdown(seconds)
        } else {
            self.flow.borrow_mut().start_countdown(seconds)
        };
        if let Err(error) = result {
            if self.current() {
                self.failed(error);
            }
            return;
        }
        self.pending.set(Pending::Countdown);
        self.window.set_visible(false);
        let controls = self.clone();
        glib::spawn_future_local(async move {
            if let Some(host) = controls.host.upgrade() {
                let display = controls.display.borrow().clone();
                crate::countdown::wait_recording(
                    &host,
                    controls.generation(),
                    seconds,
                    display.as_ref(),
                )
                .await;
                glib::timeout_future(crate::capture::SETTLE).await;
                if !controls.closing.get() && controls.pending.get() == Pending::Countdown {
                    if controls.current() {
                        controls.pending.set(Pending::Start);
                        controls.send(Command::Start {
                            generation: controls.generation(),
                            exclude_captures_app: false,
                        });
                    } else {
                        controls.stop_cancelled();
                    }
                }
            }
        });
    }

    fn terminal_error(&self, error: String) {
        if self.current() {
            self.failed(error);
        } else {
            if let Some(host) = self.host.upgrade() {
                host.show_error(&format!(
                    "{error}\nThe recording recovery files have been retained."
                ));
            }
            emit(
                "recording-recovery-retained",
                serde_json::json!({"error": error}),
            );
            self.end();
        }
    }

    fn failed(&self, error: String) {
        // A failed resume/microphone reopen can leave a valid paused take.
        // Ask the session for its actual state before enabling any actions;
        // never turn a recoverable action error into a failed recording.
        self.pending.set(Pending::Refresh);
        self.poll_pending.set(true);
        self.send(Command::Snapshot {
            generation: self.generation(),
        });
        self.error_text
            .borrow_mut()
            .apply(hud::ErrorEvent::ActionFailed {
                message: error.clone(),
            });
        // A failed start still has Retry/Delete, and Escape must not quietly
        // throw away its recovery bundle while the error is being read.
        let _ = self.flow.borrow_mut().disarm_escape();
        emit("recording-failed", serde_json::json!({"error": error}));
        self.restore();
    }

    fn action(self: &Rc<Self>, control: Control) {
        let input = self.input();
        let view = hud::present(&input);
        if !view.control(control).enabled {
            return;
        }
        self.error_text
            .borrow_mut()
            .apply(hud::ErrorEvent::ActionStarted);
        let generation = self.generation();
        match control {
            Control::Stop => self.finish(),
            Control::PauseResume => {
                self.pending.set(Pending::Change);
                self.send(if input.state == RecordingState::Paused {
                    Command::Resume {
                        generation,
                        exclude_captures_app: false,
                    }
                } else {
                    Command::Pause { generation }
                });
            }
            Control::Microphone => {
                self.pending.set(Pending::Change);
                self.send(Command::SetMicrophoneMuted {
                    generation,
                    muted: !input.microphone_muted,
                    exclude_captures_app: false,
                });
            }
            Control::Restart
                if !view.restart_confirms
                    && self
                        .snapshot
                        .borrow()
                        .as_ref()
                        .is_none_or(|s| s.elapsed_ms == 0) =>
            {
                self.pending.set(Pending::Restart);
                self.send(Command::Restart { generation });
            }
            Control::Restart | Control::Delete => self.confirm(control),
            Control::Screenshot => {
                if let Some(host) = self.host.upgrade() {
                    host.capture_region();
                }
            }
            Control::Hide => {
                self.window.set_visible(false);
                crate::live::recording_hidden(true);
                self.hidden_notice();
            }
        }
        self.refresh();
    }

    #[allow(deprecated)] // The same native confirmation as shipping; GTK 4.8.
    fn confirm(self: &Rc<Self>, control: Control) {
        let restart = control == Control::Restart;
        let dialog = gtk::MessageDialog::builder()
            .application(&self.window.application().expect("recording app"))
            .transient_for(&self.window)
            .modal(true)
            .message_type(gtk::MessageType::Question)
            .text(if restart {
                "Restart recording?"
            } else {
                "Delete recording?"
            })
            .secondary_text(if restart {
                "The current recording will be deleted and a new countdown will begin."
            } else {
                "This recording will be deleted permanently."
            })
            .build();
        dialog.add_button("Cancel", gtk::ResponseType::Cancel);
        dialog.add_button(
            if restart { "Restart" } else { "Delete" },
            gtk::ResponseType::Accept,
        );
        dialog.set_default_response(gtk::ResponseType::Cancel);
        self.pending.set(Pending::Confirm);
        let weak = Rc::downgrade(self);
        dialog.connect_response(move |dialog, response| {
            dialog.destroy();
            if let Some(controls) = weak.upgrade() {
                controls.confirmation.borrow_mut().take();
                if controls.closing.get() || controls.pending.get() != Pending::Confirm {
                    return;
                }
                if response == gtk::ResponseType::Accept {
                    controls.pending.set(if restart {
                        Pending::Restart
                    } else {
                        Pending::Discard
                    });
                    controls.send(if restart {
                        Command::Restart {
                            generation: controls.generation(),
                        }
                    } else {
                        Command::Discard {
                            generation: controls.generation(),
                        }
                    });
                } else {
                    controls.pending.set(Pending::None);
                }
                controls.refresh();
            }
        });
        *self.confirmation.borrow_mut() = Some(dialog.clone());
        dialog.present();
    }

    /// The take's state for shipping's capture routing
    /// (`capture_error::busy_route`).
    pub fn route_state(&self) -> RecordingState {
        self.input().state
    }

    pub fn restore(&self) {
        self.notice
            .borrow_mut()
            .take()
            .inspect(|notice| notice.close());
        crate::live::recording_hidden(false);
        if self.accepted.get() || self.input().state == RecordingState::Failed {
            self.window.present();
        }
    }

    fn hidden_notice(&self) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let mut copy = captures_app::recording_hud::hidden_notice_copy(
            &self.settings.new_capture_shortcut,
            captures_app::shortcuts::ShortcutPlatform::Linux,
        );
        if crate::capture::wayland(&host) {
            copy = copy.with_desktop_trigger(crate::live::portal_new_capture_trigger().as_deref());
        }
        let window = crate::notices::recording_hidden(&host.app, copy, &self.window);
        window.set_visible(true);
        *self.notice.borrow_mut() = Some(window);
    }

    /// X11: bottom centre of the work area, kept off the taskbar. Wayland:
    /// a layer surface anchored bottom centre where the compositor offers
    /// wlr-layer-shell (true), else the compositor places the window.
    fn place(&self) -> bool {
        #[cfg(feature = "layer-shell")]
        if crate::previews::layer_shell::recording_controls(&self.window) {
            return true;
        }
        #[cfg(feature = "x11")]
        if let Some(placer) =
            crate::previews::x11::Placer::new(&WidgetExt::display(&self.window)).map(Rc::new)
        {
            self.window.connect_realize(move |window| {
                if let Some(surface) = window.surface().and_downcast::<gdk4_x11::X11Surface>() {
                    surface.set_skip_taskbar_hint(true);
                    surface.set_skip_pager_hint(true);
                    let weak = surface.downgrade();
                    let window = window.downgrade();
                    placer.watch_managed(&surface, move |pin| {
                        if let (Some(surface), Some(window)) = (weak.upgrade(), window.upgrade()) {
                            pin.pin(&surface);
                            // The surface can still be 0×0 when the window
                            // manager maps it, which put the HUD's corner at
                            // the bottom centre; the window's size is known.
                            let (_, size) = window.preferred_size();
                            if let Some((_, area)) = pin.areas(&surface) {
                                pin.move_to(
                                    &surface,
                                    area.x + (area.width - f64::from(size.width())) / 2.,
                                    area.y + area.height - f64::from(size.height()) - 24.,
                                );
                            }
                        }
                    });
                }
            });
        }
        false
    }

    fn end(&self) {
        self.closing.set(true);
        self.wake.remove();
        crate::live::recording_hidden(false);
        self.flow.borrow().cancel();
        self.send(Command::Retire);
        self.window.destroy();
        self.guide
            .borrow_mut()
            .take()
            .inspect(|guide| guide.destroy());
        self.notice
            .borrow_mut()
            .take()
            .inspect(|notice| notice.destroy());
        let dialog = self.confirmation.borrow_mut().take();
        if let Some(dialog) = dialog {
            dialog.destroy();
        }
        if let Some(host) = self.host.upgrade() {
            host.recorder.borrow_mut().take();
        }
        for window in &self.hidden {
            window.set_visible(true);
        }
    }

    /// SIGTERM/normal Quit saves accepted media before joining the worker.
    /// A failed take is retained for recovery, never interpreted as Discard.
    pub fn shutdown(&self) {
        self.closing.set(true);
        self.wake.remove();
        self.flow.borrow().cancel();
        let generation = self.generation();
        let state = self.input().state;
        if !matches!(self.pending.get(), Pending::Finish | Pending::Discard) {
            if self.accepted.get() && state != RecordingState::Failed {
                if let Some(host) = self.host.upgrade() {
                    self.send(Command::Finish {
                        generation,
                        history_root: host.history_root.clone(),
                    });
                }
            } else if !self.accepted.get() && state != RecordingState::Failed {
                self.send(Command::Discard { generation });
            }
        }
        self.worker.borrow_mut().shutdown();
        while let Some(event) = self.worker.borrow().try_recv() {
            if let Event::Finished { result, .. } = event {
                match result {
                    Ok(recording) => emit(
                        "recording-saved",
                        serde_json::json!({"id": recording.entry.id, "onQuit": true}),
                    ),
                    Err(error) => emit(
                        "recording-recovery-retained",
                        serde_json::json!({"error": error}),
                    ),
                }
            }
        }
    }
}

/// The veil and accent frame of shipping's `RecordingRegionIndicator`, as
/// rectangles in the display's overlay points. Every one lies outside
/// `hole`, the recorded rectangle, so none of its pixels enter the take
/// even where the guide is captured with it.
fn guide_rects(
    bounds: &gtk::graphene::Rect,
    hole: &gtk::graphene::Rect,
    frame: f32,
) -> (Vec<gtk::graphene::Rect>, Vec<gtk::graphene::Rect>) {
    use gtk::graphene::Rect;
    let Some(hole) = hole.intersection(bounds) else {
        return (vec![*bounds], Vec::new());
    };
    let outside = |outer: &Rect| {
        let (left, top) = (outer.x(), outer.y());
        let (right, bottom) = (left + outer.width(), top + outer.height());
        let (hl, ht) = (hole.x(), hole.y());
        let (hr, hb) = (hl + hole.width(), ht + hole.height());
        [
            Rect::new(left, top, right - left, ht - top),
            Rect::new(left, hb, right - left, bottom - hb),
            Rect::new(left, ht, hl - left, hole.height()),
            Rect::new(hr, ht, right - hr, hole.height()),
        ]
        .into_iter()
        .filter(|rect| rect.width() > 0. && rect.height() > 0.)
        .collect::<Vec<_>>()
    };
    let ring = Rect::new(
        hole.x() - frame,
        hole.y() - frame,
        hole.width() + 2. * frame,
        hole.height() + 2. * frame,
    )
    .intersection(bounds)
    .unwrap_or(hole);
    (outside(bounds), outside(&ring))
}

/// Shipping's passive region guide for the length of a Region take: a
/// click-through, always-on-top window over the display that veils
/// everything outside the region and rings it in the accent. X11 only (a
/// Region take is X11-only; Wayland records a portal crop), and only with a
/// compositor: without one a transparent window paints black over the
/// region being recorded.
#[cfg(feature = "x11")]
fn region_guide(
    host: &Rc<Host>,
    display: &DisplayDescriptor,
    rect: CaptureRect,
) -> Option<gtk::ApplicationWindow> {
    use crate::previews::x11::Placer;
    let gdk_display = gdk::Display::default()?;
    if !gdk_display.is_composited() || !gdk_display.is_rgba() {
        return None;
    }
    let placer = Rc::new(Placer::new(&gdk_display)?);
    let tokens = host.tokens.borrow().clone();
    let (veil, accent, frame) = (
        tokens.rgba("glass-veil"),
        tokens.rgba("theme-accent"),
        tokens.number("s-1"),
    );
    let hole = gtk::graphene::Rect::new(
        rect.x as f32,
        rect.y as f32,
        rect.width as f32,
        rect.height as f32,
    );
    let area = crate::widgets::SnapshotArea::new(move |snapshot, width, height| {
        let bounds = gtk::graphene::Rect::new(0., 0., width, height);
        let (shade, ring) = guide_rects(&bounds, &hole, frame);
        for rect in &shade {
            snapshot.append_color(&veil, rect);
        }
        for rect in &ring {
            snapshot.append_color(&accent, rect);
        }
    });
    area.set_can_target(false);
    area.set_hexpand(true);
    area.set_vexpand(true);
    let window = gtk::ApplicationWindow::builder()
        .application(&host.app)
        .title("Captures Recording Region")
        .decorated(false)
        .resizable(false)
        .build();
    window.add_css_class("captures");
    window.add_css_class("notice-window");
    window.set_focusable(false);
    window.set_child(Some(&area));
    let (width, height) = display.overlay_size();
    window.set_default_size(width as i32, height as i32);
    let (x, y) = (display.x, display.y);
    window.connect_realize(move |window| {
        let Some(surface) = window.surface() else {
            return;
        };
        surface.set_input_region(&gtk::cairo::Region::create());
        let Ok(surface) = surface.downcast::<gdk4_x11::X11Surface>() else {
            return;
        };
        surface.set_skip_taskbar_hint(true);
        surface.set_skip_pager_hint(true);
        placer.refuse_focus(&surface);
        // The display's origin is in X device pixels.
        let scale = f64::from(surface.scale_factor());
        let place = move |placer: &crate::previews::x11::Placer, surface: &gdk4_x11::X11Surface| {
            placer.move_to(surface, f64::from(x) / scale, f64::from(y) / scale);
        };
        place(&placer, &surface);
        let pinned = surface.downgrade();
        placer.watch_managed(&surface, move |placer| {
            if let Some(surface) = pinned.upgrade() {
                placer.pin(&surface);
                place(placer, &surface);
            }
        });
    });
    window.set_visible(true);
    emit(
        "recording-region-guide",
        serde_json::json!({"x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height}),
    );
    Some(window)
}

#[cfg(not(feature = "x11"))]
fn region_guide(
    _host: &Rc<Host>,
    _display: &DisplayDescriptor,
    _rect: CaptureRect,
) -> Option<gtk::ApplicationWindow> {
    None
}

#[cfg(test)]
mod guide_tests {
    use super::guide_rects;
    use gtk::graphene::Rect;

    #[test]
    fn region_guide_never_paints_inside_the_recorded_rectangle() {
        let bounds = Rect::new(0., 0., 1280., 800.);
        // Inside, flush with the top-left corner, and partly off the display.
        for hole in [
            Rect::new(100., 200., 300., 150.),
            Rect::new(0., 0., 640., 400.),
            Rect::new(1200., 700., 300., 300.),
        ] {
            let (shade, ring) = guide_rects(&bounds, &hole, 2.);
            let inside = hole.intersection(&bounds).unwrap();
            for rect in shade.iter().chain(&ring) {
                assert!(
                    rect.intersection(&inside)
                        .is_none_or(|overlap| overlap.width() == 0. || overlap.height() == 0.),
                    "{rect:?} enters {inside:?}"
                );
                assert!(bounds.contains_rect(rect), "{rect:?} leaves the display");
            }
            // The veil covers everything else on the display.
            let area: f32 = shade.iter().map(|r| r.width() * r.height()).sum();
            let expected = bounds.width() * bounds.height() - inside.width() * inside.height();
            assert!((area - expected).abs() < 0.5, "{area} != {expected}");
            // The ring hugs the hole: 2 px wide where the display allows it.
            let ring_area: f32 = ring.iter().map(|r| r.width() * r.height()).sum();
            assert!(ring_area > 0.);
        }
        // The middle hole gets a full 2 px ring on all four sides.
        let (_, ring) = guide_rects(&bounds, &Rect::new(100., 200., 300., 150.), 2.);
        let ring_area: f32 = ring.iter().map(|r| r.width() * r.height()).sum();
        assert_eq!(ring_area, 304. * 154. - 300. * 150.);
    }
}
