//! Shipping's tray notices as small transparent windows in the tray corner:
//! the launch notice ("Captures is ready to use", `StartupNotice` and its
//! `.startup-notice*` rules) and the update notice (`UpdateNotice`,
//! `.update-*`). Copy, state and placement come from
//! `captures_app::tray_notice` and `captures_app::update_notice`.
//!
//! Linux StatusNotifier hosts never report the tray icon's position
//! (`tray_notice::should_retry_tray_rect`), so both notices take the shared
//! caretless fallback: the tray corner of the work area, with the launch
//! notice as the compact left-aligned rectangle. X11 positions the window
//! itself; Wayland uses wlr-layer-shell when the `layer-shell` feature and
//! compositor have it, and otherwise leaves placement to the compositor.

use std::cell::{Cell, RefCell};
use std::f64::consts::TAU;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use captures_app::preview_motion;
use captures_app::tray_notice::{self, TRAY_NOTICE_FRAME_PAD};
use captures_app::update_notice::{
    self as notice, Action, Presentation, StubEvent, UpdateStatus, ViewState,
};
use gtk::prelude::*;
use gtk::{gio, glib, graphene};

use crate::preferences::{description, label};
use crate::widgets::{Icon, MaxWidth, SnapshotArea};

pub const UPDATE_TITLE: &str = "Captures Update";

/// An undecorated, transparent notice window with the shared frame pad
/// around `card` for its shadow. The card is `width` wide: the window sizes
/// to its content, and wrapped copy would otherwise ask for its full line.
fn window(
    app: &gtk::Application,
    title: &str,
    card: &impl IsA<gtk::Widget>,
    width: f64,
) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title(title)
        .decorated(false)
        .resizable(false)
        .build();
    window.add_css_class("captures");
    window.add_css_class("notice-window");
    let pad = TRAY_NOTICE_FRAME_PAD as i32;
    let frame = MaxWidth::new(card, width as i32);
    frame.set_margin_top(pad);
    frame.set_margin_bottom(pad);
    frame.set_margin_start(pad);
    frame.set_margin_end(pad);
    frame.set_halign(gtk::Align::Start);
    frame.set_valign(gtk::Align::Start);
    window.set_child(Some(&frame));
    window
}

/// Shipping's click-through notice, centered where the recording HUD was.
/// It borrows the notice frame, but not the tray-corner placement or focus.
pub fn recording_hidden(
    app: &gtk::Application,
    copy: captures_app::recording_hud::HiddenNoticeCopy,
    hud_window: &gtk::ApplicationWindow,
) -> gtk::ApplicationWindow {
    use captures_app::recording_hud as hud;
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .accessible_role(gtk::AccessibleRole::Status)
        .build();
    card.add_css_class("recording-hidden-notice");
    card.set_size_request(
        hud::HIDDEN_NOTICE_WIDTH as i32,
        hud::HIDDEN_NOTICE_HEIGHT as i32,
    );
    card.update_property(&[
        gtk::accessible::Property::Label(copy.title),
        gtk::accessible::Property::Description(&copy.detail()),
    ]);
    if card.settings().is_gtk_enable_animations() {
        card.add_css_class("animated");
    }
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 0);
    tile.add_css_class("recording-hidden-icon");
    tile.set_valign(gtk::Align::Center);
    tile.set_accessible_role(gtk::AccessibleRole::Presentation);
    let icon = Icon::new("capture", 20).with_stroke(1.8);
    icon.set_halign(gtk::Align::Center);
    icon.set_valign(gtk::Align::Center);
    icon.set_vexpand(true);
    tile.append(&icon);
    card.append(&tile);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 3);
    text.set_valign(gtk::Align::Center);
    text.set_hexpand(true);
    text.append(&label(copy.title, "recording-hidden-title"));
    let sentence: HiddenSentence = glib::Object::new();
    for (value, class) in std::iter::once((copy.before_keys.as_str(), "recording-hidden-text"))
        .chain(
            copy.keys
                .iter()
                .map(|key| (key.as_str(), "recording-hidden-key")),
        )
        .chain(std::iter::once((copy.after_keys, "recording-hidden-text")))
    {
        let item = label(value, class);
        item.set_halign(gtk::Align::Start);
        item.set_valign(gtk::Align::Center);
        item.set_parent(&sentence);
    }
    text.append(&sentence);
    card.append(&text);
    let window = window(app, copy.title, &card, hud::HIDDEN_NOTICE_WIDTH);
    window.set_focusable(false);
    window.connect_realize(|window| {
        if let Some(surface) = window.surface() {
            surface.set_input_region(&gtk::cairo::Region::create());
        }
    });
    #[cfg(feature = "x11")]
    if let Some(placer) = crate::previews::x11::Placer::new(&WidgetExt::display(hud_window)) {
        let anchor = hud_window
            .surface()
            .and_downcast::<gdk4_x11::X11Surface>()
            .and_then(|surface| placer.geometry(&surface));
        window.connect_realize(move |window| {
            if let Some(surface) = window.surface().and_downcast::<gdk4_x11::X11Surface>() {
                surface.set_skip_taskbar_hint(true);
                surface.set_skip_pager_hint(true);
                placer.unmanaged_notification(&surface);
                let (_, size) = window.preferred_size();
                if let Some(anchor) = anchor {
                    placer.move_to(
                        &surface,
                        anchor.x + (anchor.width - f64::from(size.width())) / 2.,
                        anchor.y + (anchor.height - f64::from(size.height())) / 2.,
                    );
                }
            }
        });
    }
    #[cfg(feature = "layer-shell")]
    crate::previews::layer_shell::recording_hidden(
        &window,
        hud_window.height(),
        window.preferred_size().1.height(),
    );
    #[cfg(not(any(feature = "x11", feature = "layer-shell")))]
    let _ = hud_window;
    let weak = window.downgrade();
    glib::timeout_add_local_once(Duration::from_millis(6200), move || {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    window
}

// Shipping uses flex-wrap for text runs and individual keycaps. GtkFlowBox
// aligns columns across rows, which puts multi-key shortcuts on separate lines.
mod sentence_imp {
    use gtk::glib;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;

    #[derive(Default)]
    pub struct HiddenSentence;

    #[glib::object_subclass]
    impl ObjectSubclass for HiddenSentence {
        const NAME: &'static str = "CapturesHiddenSentence";
        type Type = super::HiddenSentence;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for HiddenSentence {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for HiddenSentence {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, width: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                let mut min = 0;
                let mut natural = 0;
                let mut child = self.obj().first_child();
                while let Some(item) = child {
                    let (item_min, item_width, _, _) = item.measure(orientation, -1);
                    min = min.max(item_min);
                    natural += item_width + if natural == 0 { 0 } else { 4 };
                    child = item.next_sibling();
                }
                (min, natural, -1, -1)
            } else {
                let height = self.obj().arrange(width, false);
                (height, height, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            self.obj().arrange(width, true);
        }
    }
}

glib::wrapper! {
    pub struct HiddenSentence(ObjectSubclass<sentence_imp::HiddenSentence>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl HiddenSentence {
    fn arrange(&self, width: i32, allocate: bool) -> i32 {
        let mut row: Vec<(gtk::Widget, i32, i32, i32)> = Vec::new();
        let (mut x, mut y, mut height) = (0, 0, 0);
        let flush = |row: &mut Vec<(gtk::Widget, i32, i32, i32)>, y, height| {
            for (item, x, w, h) in row.drain(..) {
                if allocate {
                    let at = gtk::gsk::Transform::new().translate(&graphene::Point::new(
                        x as f32,
                        (y + (height - h) / 2) as f32,
                    ));
                    item.allocate(w, h, -1, Some(at));
                }
            }
        };
        let mut child = self.first_child();
        while let Some(item) = child {
            let w = item.measure(gtk::Orientation::Horizontal, -1).1;
            let h = item.measure(gtk::Orientation::Vertical, w).1;
            if width >= 0 && x > 0 && x + w > width {
                flush(&mut row, y, height);
                y += height + 4;
                x = 0;
                height = 0;
            }
            child = item.next_sibling();
            row.push((item, x, w, h));
            x += w + 4;
            height = height.max(h);
        }
        flush(&mut row, y, height);
        y + height
    }
}

/// Put `window` in the tray corner: shipping's `fallback_tray_notice`
/// (work-area right edge, the panel's edge). `unmanaged` makes it a
/// notification the window manager never focuses or moves (the launch
/// notice); otherwise it stays a normal window kept above every workspace.
fn place(window: &gtk::ApplicationWindow, unmanaged: bool) {
    // Wayland has no work area to read; the layer surface's margins count
    // from the usable area, as the X11 fallback does from the work area.
    #[cfg(feature = "layer-shell")]
    let layered = crate::previews::layer_shell::notice(
        window,
        true,
        (18, tray_notice::TRAY_NOTICE_SCREEN_MARGIN as i32),
    );
    #[cfg(not(feature = "layer-shell"))]
    let layered = false;
    #[cfg(feature = "x11")]
    if !layered {
        place_on_x11(window, unmanaged);
    }
    #[cfg(not(feature = "x11"))]
    let _ = (window, layered, unmanaged);
}

/// The X11 half of [`place`]; a no-op on other displays.
#[cfg(feature = "x11")]
fn place_on_x11(window: &gtk::ApplicationWindow, unmanaged: bool) {
    use crate::previews::x11::Placer;
    use gdk4_x11::X11Surface;
    let Some(placer) = Placer::new(&WidgetExt::display(window)).map(Rc::new) else {
        return;
    };
    window.connect_realize(move |window| {
        let Some(surface) = window.surface().and_downcast::<X11Surface>() else {
            return;
        };
        surface.set_skip_taskbar_hint(true);
        surface.set_skip_pager_hint(true);
        if unmanaged {
            placer.unmanaged_notification(&surface);
        }
        let corner = {
            let window = window.downgrade();
            Rc::new(
                move |placer: &crate::previews::x11::Placer, surface: &X11Surface| {
                    let (Some(window), Some((monitor, work))) =
                        (window.upgrade(), placer.areas(surface))
                    else {
                        return;
                    };
                    // The window sizes to its content; the card is that
                    // minus the frame pad, which the restart dust widens
                    // around a card that stays put.
                    let (_, natural) = window.preferred_size();
                    let pad = frame_pad(&window);
                    let extra = pad - TRAY_NOTICE_FRAME_PAD;
                    let placement = tray_notice::fallback_tray_notice(
                        monitor,
                        work,
                        tray_notice::FallbackEdge::WorkAreaInsets.resolve(monitor, work),
                        f64::from(natural.width()) - pad * 2.,
                        f64::from(natural.height()) - pad * 2.,
                    );
                    placer.move_to(surface, placement.x - extra, placement.y - extra);
                },
            )
        };
        corner(&placer, &surface);
        // A bottom panel keeps the card's bottom edge as it grows.
        let (resized, placer_for_height) = (corner.clone(), placer.clone());
        surface.connect_height_notify(move |surface| resized(&placer_for_height, surface));
        if !unmanaged {
            let pinned = surface.downgrade();
            placer.watch_managed(&surface, move |placer| {
                if let Some(surface) = pinned.upgrade() {
                    placer.pin(&surface);
                    // The window manager may have placed it itself.
                    corner(placer, &surface);
                }
            });
        }
    });
}

/// The transparent pad around a notice's card: the frame's margin.
fn frame_pad(window: &gtk::ApplicationWindow) -> f64 {
    let child = window.child();
    let frame = match child
        .as_ref()
        .and_then(|c| c.downcast_ref::<gtk::Overlay>())
    {
        Some(overlay) => overlay.child(),
        None => child,
    };
    frame.map_or(TRAY_NOTICE_FRAME_PAD, |frame| f64::from(frame.margin_top()))
}

/// Set the update notice's frame pad to `pad` (the dust layer's
/// `DUST_LAYER_PAD` while its restart dust plays, the shadow's otherwise)
/// while its card stays where it is: X11 moves the window by the change,
/// wlr-layer-shell moves its margins. A compositor-placed toplevel would
/// move the card, so it keeps its pad and the dust is clipped closer to
/// the card.
fn set_frame_pad(window: &gtk::ApplicationWindow, pad: f64) {
    let Some(frame) = window
        .child()
        .and_downcast::<gtk::Overlay>()
        .and_then(|overlay| overlay.child())
    else {
        return;
    };
    let by = pad as i32 - frame.margin_top();
    #[cfg(feature = "layer-shell")]
    let room = crate::previews::layer_shell::widen_notice(window, by);
    #[cfg(not(feature = "layer-shell"))]
    let room = false;
    let x11 = cfg!(feature = "x11") && WidgetExt::display(window).type_().name() == "GdkX11Display";
    if by != 0 && (room || x11) {
        frame.set_margin_top(pad as i32);
        frame.set_margin_bottom(pad as i32);
        frame.set_margin_start(pad as i32);
        frame.set_margin_end(pad as i32);
    }
}

fn button(text: &str, classes: &[&str]) -> gtk::Button {
    // A label child, not `with_label`: GTK 4.14 names a label-mode button
    // after its text and drops the accessible label ("HIDE", "#265"). GTK
    // 4.8 does not name it from the child, so the text is the default name.
    let button = gtk::Button::new();
    button.set_child(Some(&gtk::Label::new(Some(text))));
    button.update_property(&[gtk::accessible::Property::Label(text)]);
    for class in classes {
        button.add_css_class(class);
    }
    button
}

// ------------------------------------------------------------ launch ----

/// The launch notice for `visible_for`, with the New Capture keys (or, with
/// none, the tray route). Closes itself; Close closes it early.
pub fn startup(
    app: &gtk::Application,
    keys: &[String],
    visible_for: Duration,
) -> gtk::ApplicationWindow {
    let card = gtk::Overlay::builder()
        .accessible_role(gtk::AccessibleRole::Status)
        .build();
    card.add_css_class("startup-notice");
    card.set_size_request(
        tray_notice::STARTUP_NOTICE_WIDTH as i32,
        tray_notice::STARTUP_NOTICE_HEIGHT as i32,
    );
    card.update_property(&[gtk::accessible::Property::Label(
        tray_notice::STARTUP_NOTICE_TITLE,
    )]);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.add_css_class("startup-notice-content");
    content.set_valign(gtk::Align::Center);
    content.append(&label(
        tray_notice::STARTUP_NOTICE_TITLE,
        "startup-notice-title",
    ));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class("startup-notice-row");
    row.append(&label(
        if keys.is_empty() {
            "Open History from the tray menu"
        } else {
            tray_notice::STARTUP_NOTICE_HINT
        },
        "startup-notice-hint",
    ));
    for (index, key) in keys.iter().enumerate() {
        let chip = label(key, "startup-notice-key");
        chip.set_valign(gtk::Align::Center);
        // Shipping's word space before the first `<kbd>`, then its margin.
        chip.add_css_class(if index == 0 { "first" } else { "next" });
        row.append(&chip);
    }
    content.append(&row);
    card.set_child(Some(&content));
    let close = gtk::Button::new();
    close.add_css_class("startup-notice-dismiss");
    close.set_child(Some(&Icon::new("close", 14).with_stroke(2.)));
    close.set_tooltip_text(None);
    close.update_property(&[gtk::accessible::Property::Label("Close")]);
    close.set_halign(gtk::Align::End);
    close.set_valign(gtk::Align::Center);
    card.add_overlay(&close);

    let window = window(
        app,
        tray_notice::STARTUP_NOTICE_WINDOW_TITLE,
        &card,
        tray_notice::STARTUP_NOTICE_WIDTH,
    );
    window.add_css_class("startup-notice-window");
    place(&window, true);
    let weak = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            crate::emit("startup-notice-closed", serde_json::json!({"by": "close"}));
            window.close();
        }
    });
    let weak = window.downgrade();
    glib::timeout_add_local_once(visible_for, move || {
        if let Some(window) = weak.upgrade() {
            crate::emit(
                "startup-notice-closed",
                serde_json::json!({"by": "timeout"}),
            );
            window.close();
        }
    });
    window
}

// --------------------------------------------------- recording ready ----

/// The compact card, sized like the launch notice so the floating notices
/// read as one family.
pub const RECORDING_READY_WIDTH: f64 = 420.;
const RECORDING_READY_HEIGHT: f64 = 68.;
/// Shipping `RECORDING_SAVED_NOTICE_VISIBLE_FOR`: the 15 s lifecycle
/// animation, then 200 ms before the window closes.
const RECORDING_READY_VISIBLE_FOR: Duration = Duration::from_millis(15_200);

/// Shipping's "Recording ready" notice (`RecordingSavedNotice`), shown when
/// a recording editor closes: Save file keeps a copy in the Captures folder
/// (then "Recording saved" with Show in Folder), Dismiss or 15 s closes it.
/// It floats over the desktop on the glass palette, in the top-right corner,
/// without taking focus.
pub fn recording_ready(
    app: &gtk::Application,
    history_root: PathBuf,
    settings_file: PathBuf,
    entry: &captures_history::HistoryEntry,
) -> gtk::ApplicationWindow {
    let card = gtk::Box::builder()
        .accessible_role(gtk::AccessibleRole::Status)
        .build();
    card.add_css_class("recording-saved-notice");
    if card.settings().is_gtk_enable_animations() {
        card.add_css_class("animated");
    }
    card.set_size_request(RECORDING_READY_WIDTH as i32, RECORDING_READY_HEIGHT as i32);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class("recording-saved-row");
    row.set_hexpand(true);
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 0);
    tile.add_css_class("recording-saved-icon");
    tile.set_valign(gtk::Align::Center);
    tile.set_accessible_role(gtk::AccessibleRole::Presentation);
    let check = Icon::new("check", 14).with_stroke(2.4);
    check.set_halign(gtk::Align::Center);
    check.set_valign(gtk::Align::Center);
    check.set_vexpand(true);
    tile.append(&check);
    row.append(&tile);
    let copy = gtk::Box::new(gtk::Orientation::Vertical, 2);
    copy.set_valign(gtk::Align::Center);
    copy.set_hexpand(true);
    let title = label("", "recording-saved-title");
    let detail = label("", "recording-saved-text");
    detail.set_wrap(true);
    detail.set_xalign(0.);
    copy.append(&title);
    copy.append(&detail);
    row.append(&copy);
    let action = gtk::Button::new();
    action.add_css_class("recording-saved-reveal");
    action.set_valign(gtk::Align::Center);
    action.set_cursor_from_name(Some("pointer"));
    row.append(&action);
    let dismiss = gtk::Button::new();
    dismiss.add_css_class("recording-saved-dismiss");
    dismiss.set_child(Some(&Icon::new("close", 14).with_stroke(2.)));
    dismiss.update_property(&[gtk::accessible::Property::Label("Dismiss")]);
    dismiss.set_valign(gtk::Align::Center);
    row.append(&dismiss);
    card.append(&row);

    // Shipping's `permanentlySaved`, `busy` and `error`.
    let saved = Rc::new(RefCell::new(entry.saved_path.clone().map(PathBuf::from)));
    let busy = Rc::new(Cell::new(false));
    let error = Rc::new(RefCell::new(None::<String>));
    let render = {
        let (saved, busy, error) = (saved.clone(), busy.clone(), error.clone());
        let (card, title, detail, action) =
            (card.clone(), title.clone(), detail.clone(), action.clone());
        Rc::new(move || {
            let saved = saved.borrow().is_some();
            let heading = if saved {
                "Recording saved"
            } else {
                "Recording ready"
            };
            title.set_label(heading);
            let line = error.borrow().clone().unwrap_or_else(|| {
                if saved {
                    "Saved to your Captures folder.".into()
                } else {
                    "Kept in History for 30 days.".into()
                }
            });
            detail.set_label(&line);
            let (text, icon) = match (saved, busy.get()) {
                (true, true) => ("Opening…", "folder"),
                (true, false) => ("Show in Folder", "folder"),
                (false, true) => ("Saving…", "save"),
                (false, false) => ("Save file", "save"),
            };
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            content.append(&Icon::new(icon, 14).with_stroke(1.8));
            content.append(&gtk::Label::new(Some(text)));
            action.set_child(Some(&content));
            action.update_property(&[gtk::accessible::Property::Label(text)]);
            action.set_sensitive(!busy.get());
            card.update_property(&[
                gtk::accessible::Property::Label(heading),
                gtk::accessible::Property::Description(&line),
            ]);
        })
    };
    render();

    let window = window(app, "Recording saved", &card, RECORDING_READY_WIDTH);
    window.add_css_class("recording-saved-window");
    window.set_focusable(false);
    place_top_right(&window);
    let weak = window.downgrade();
    dismiss.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    let close_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let arm_close = {
        let close_timer = close_timer.clone();
        let weak = window.downgrade();
        Rc::new(move || {
            if let Some(id) = close_timer.borrow_mut().take() {
                id.remove();
            }
            let close_timer_inner = close_timer.clone();
            let weak = weak.clone();
            let id = glib::timeout_add_local_once(RECORDING_READY_VISIBLE_FOR, move || {
                close_timer_inner.borrow_mut().take();
                if let Some(window) = weak.upgrade() {
                    window.close();
                }
            });
            *close_timer.borrow_mut() = Some(id);
        })
    };
    let id = entry.id.clone();
    let weak = window.downgrade();
    let arm_close_action = arm_close.clone();
    let card_for_save = card.clone();
    action.connect_clicked(move |_| {
        if busy.get() {
            return;
        }
        if let Some(path) = saved.borrow().clone() {
            // Shipping's Reveal dismisses the notice once the folder opens.
            crate::history::reveal(&path);
            if let Some(window) = weak.upgrade() {
                window.close();
            }
            return;
        }
        if let Some(timer) = close_timer.borrow_mut().take() {
            timer.remove();
        }
        // Stop the initial 15 s fade-out animation so saving near the end of
        // the notice's lifetime never leaves the saved card stuck at opacity 0.
        card_for_save.remove_css_class("animated");
        busy.set(true);
        error.borrow_mut().take();
        render();
        let settings = captures_settings::load(&settings_file).unwrap_or_default();
        let request = captures_app::Request::SaveRecording {
            root: history_root.clone(),
            id: id.clone(),
            directory: PathBuf::from(settings.output_directory),
        };
        let (saved, busy, error, render, arm_close) = (
            saved.clone(),
            busy.clone(),
            error.clone(),
            render.clone(),
            arm_close_action.clone(),
        );
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || match captures_app::execute(request) {
                Ok(captures_app::Response::Saved { path, .. }) => Ok(path),
                Ok(_) => Err("unexpected response".to_owned()),
                Err(error) => Err(error.to_string()),
            })
            .await
            .unwrap_or_else(|_| Err("couldn’t save the recording".into()));
            busy.set(false);
            match result {
                Ok(path) => *saved.borrow_mut() = Some(path),
                Err(message) => {
                    *error.borrow_mut() = Some(format!("Could not save the recording: {message}"))
                }
            }
            render();
            arm_close();
            crate::emit(
                "recording-ready-saved",
                serde_json::json!({"ok": saved.borrow().is_some()}),
            );
        });
    });
    arm_close();
    window
}

/// Shipping's `top_right_notice_position`: 18 px from the monitor's right
/// edge and 30 px below its top, kept above every workspace.
fn place_top_right(window: &gtk::ApplicationWindow) {
    #[cfg(feature = "layer-shell")]
    let layered = crate::previews::layer_shell::notice(window, true, (18, 30));
    #[cfg(not(feature = "layer-shell"))]
    let layered = false;
    #[cfg(feature = "x11")]
    if !layered {
        use crate::previews::x11::Placer;
        use gdk4_x11::X11Surface;
        let Some(placer) = Placer::new(&WidgetExt::display(window)).map(Rc::new) else {
            return;
        };
        window.connect_realize(move |window| {
            let Some(surface) = window.surface().and_downcast::<X11Surface>() else {
                return;
            };
            surface.set_skip_taskbar_hint(true);
            surface.set_skip_pager_hint(true);
            let corner = {
                let window = window.downgrade();
                move |placer: &crate::previews::x11::Placer, surface: &X11Surface| {
                    let (Some(window), Some((monitor, _))) =
                        (window.upgrade(), placer.areas(surface))
                    else {
                        return;
                    };
                    let (_, natural) = window.preferred_size();
                    placer.move_to(
                        surface,
                        monitor.x + monitor.width - f64::from(natural.width()) - 18.,
                        monitor.y + 30.,
                    );
                }
            };
            corner(&placer, &surface);
            let pinned = surface.downgrade();
            placer.watch_managed(&surface, move |placer| {
                if let Some(surface) = pinned.upgrade() {
                    placer.pin(&surface);
                    corner(placer, &surface);
                }
            });
        });
    }
    #[cfg(not(feature = "x11"))]
    let _ = (window, layered);
}

// ------------------------------------------------------------ update ----

/// Widgets a progress tick updates in place instead of rebuilding.
#[derive(Default)]
struct Live {
    /// The presentation without its progress, for spotting a real change.
    shape: String,
    detail: Option<gtk::Label>,
    percent: Option<gtk::Label>,
    bar: Option<gtk::ProgressBar>,
    pulse: Option<glib::SourceId>,
    restart: Option<gtk::Label>,
    /// The restart bar, where the dust starts as it drains.
    restart_bar: Option<gtk::ProgressBar>,
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(id) = self.pulse.take() {
            id.remove();
        }
    }
}

/// The card crumbling into the mini previews' Delete dust as the restart
/// countdown ends (`update_notice::restart_dust_particles`).
struct Dust {
    /// The card as the countdown left it, and where it was drawn.
    texture: gtk::gdk::Texture,
    drawn: graphene::Rect,
    particles: Vec<captures_app::preview_motion::DustParticle>,
    radius: f32,
    /// When it began (monotonic microseconds).
    started: i64,
}

/// "Restarting in N…" for a countdown that began at `started` (monotonic
/// microseconds): 3, 2, then 1 until Captures quits.
fn restart_copy(started: i64, now: i64) -> notice::Restart {
    let seconds = notice::RESTART_COUNTDOWN_SECONDS;
    let left = f64::from(seconds) - (now - started).max(0) as f64 / 1_000_000.;
    notice::Restart::counting(left.ceil().clamp(1., f64::from(seconds)) as u8)
}

/// The update notice: either a shared fixture status (`--scene update`)
/// walked through `update_notice::stub_next`, which never downloads or
/// installs, or the live Preview status from `updates.rs`, whose actions
/// run the real check, download, install and links.
pub struct UpdateNotice {
    pub window: gtk::ApplicationWindow,
    card: gtk::Box,
    /// Driven by `updates.rs` rather than the stub.
    live_source: bool,
    status: RefCell<Option<UpdateStatus>>,
    view: RefCell<ViewState>,
    live: RefCell<Live>,
    tick: RefCell<Option<glib::SourceId>>,
    restart_started: Cell<Option<i64>>,
    /// The offered card's fitted height, held while its list downloads and restarts.
    held: Cell<i32>,
    /// Draws the restart dust over the whole window.
    dust_area: SnapshotArea,
    dust: RefCell<Option<Dust>>,
    /// Starts the dust as the countdown ends.
    dust_timer: RefCell<Option<glib::SourceId>>,
    /// `--dust-at`: the dust held this many milliseconds in.
    dust_at: Option<f64>,
}

pub fn update(
    app: &gtk::Application,
    settings_file: PathBuf,
    fixture: &str,
    dust_at: Option<f64>,
) -> Rc<UpdateNotice> {
    update_notice(
        app,
        settings_file,
        notice::fixture(fixture),
        false,
        false,
        dust_at,
    )
}

/// The notice on a live status. Like shipping's non-focusable notice
/// window, it opens without taking focus from the app in use (X11: a zero
/// user time); a click on it still works.
pub fn update_live(
    app: &gtk::Application,
    settings_file: PathBuf,
    status: UpdateStatus,
    installing: bool,
) -> Rc<UpdateNotice> {
    let notice = update_notice(app, settings_file, Some(status), installing, true, None);
    #[cfg(feature = "x11")]
    notice.window.connect_realize(|window| {
        if let Some(surface) = window.surface().and_downcast::<gdk4_x11::X11Surface>() {
            surface.set_user_time(0);
        }
    });
    notice
}

fn update_notice(
    app: &gtk::Application,
    settings_file: PathBuf,
    status: Option<UpdateStatus>,
    installing: bool,
    live_source: bool,
    dust_at: Option<f64>,
) -> Rc<UpdateNotice> {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .accessible_role(gtk::AccessibleRole::Dialog)
        .focusable(true)
        .build();
    card.add_css_class("update-notice");
    card.set_overflow(gtk::Overflow::Hidden);
    let window = window(app, UPDATE_TITLE, &card, notice::CARD_WIDTH);
    // The restart dust draws over the card and the pad around it.
    let dust_area = SnapshotArea::new(|_, _, _| {});
    dust_area.set_can_target(false);
    dust_area.set_accessible_role(gtk::AccessibleRole::Presentation);
    let overlay = gtk::Overlay::new();
    let frame = window.child();
    window.set_child(None::<&gtk::Widget>);
    overlay.set_child(frame.as_ref());
    overlay.add_overlay(&dust_area);
    window.set_child(Some(&overlay));
    place(&window, false);
    let show_changelog = captures_settings::load(&settings_file)
        .map(|settings| settings.show_update_changelog)
        .unwrap_or(true);
    let notice = Rc::new(UpdateNotice {
        window,
        card,
        live_source,
        status: RefCell::new(status),
        view: RefCell::new(ViewState {
            show_changelog,
            installing,
            ..ViewState::default()
        }),
        live: RefCell::default(),
        tick: RefCell::default(),
        restart_started: Cell::default(),
        held: Cell::default(),
        dust_area,
        dust: RefCell::default(),
        dust_timer: RefCell::default(),
        dust_at,
    });
    let weak = Rc::downgrade(&notice);
    notice.dust_area.set_draw(move |snapshot, _, _| {
        if let Some(notice) = weak.upgrade() {
            notice.snapshot_dust(snapshot);
        }
    });
    // Escape dismisses unless a download or restart is running.
    let keys = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(&notice);
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape
            && let Some(notice) = weak.upgrade()
        {
            notice.act(Action::Dismiss);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    notice.window.add_controller(keys);
    crate::preferences::copy_selection(&notice.card);
    crate::preferences::select_across_copy(&notice.card);
    notice.render();
    notice
}

impl UpdateNotice {
    fn presentation(&self) -> Presentation {
        notice::present(self.status.borrow().as_ref(), &self.view.borrow())
    }

    /// A notice action, as `UpdateNotice`'s handlers and the wgpu fixture.
    fn act(self: &Rc<Self>, action: Action) {
        crate::emit("update-notice-action", serde_json::json!(action));
        match action {
            Action::Dismiss => {
                if self.presentation().dismiss_blocked {
                    crate::emit("update-notice-dismiss-blocked", serde_json::json!({}));
                    return;
                }
                self.close();
            }
            Action::Install if self.live_source => crate::updates::act_from_notice(),
            Action::Check if self.live_source => crate::updates::act(crate::updates::Step::Check),
            Action::OpenPullRequest { url } if self.live_source => {
                open_url("pull_request", &url);
            }
            Action::OpenDownloadPage if self.live_source => {
                open_url("download", notice::DOWNLOAD_PAGE_URL);
            }
            Action::Install | Action::Check => {
                let status = self.status.borrow().clone();
                let Some(status) = status else { return };
                if matches!(
                    status,
                    UpdateStatus::Available {
                        installable: false,
                        ..
                    }
                ) {
                    // View release: the fixture never opens a browser.
                    crate::emit(
                        "update-notice-open-url",
                        serde_json::json!({"kind": "release", "opened": false}),
                    );
                    return;
                }
                let event = if action == Action::Install {
                    StubEvent::Install
                } else {
                    StubEvent::Check
                };
                self.advance(notice::stub_next(&status, event));
            }
            Action::OpenPullRequest { url } => crate::emit(
                "update-notice-open-url",
                serde_json::json!({"kind": "pull_request", "url": url, "opened": false}),
            ),
            Action::OpenDownloadPage => crate::emit(
                "update-notice-open-url",
                serde_json::json!({"kind": "download", "opened": false}),
            ),
            Action::DownloadVerify | Action::CancelDownload => {}
        }
    }

    /// The version link's GitHub release; the fixture never opens a browser.
    fn open_release(&self, url: &str) {
        if self.live_source {
            open_url("release", url);
        } else {
            crate::emit(
                "update-notice-open-url",
                serde_json::json!({"kind": "release", "url": url, "opened": false}),
            );
        }
    }

    /// Move to `next` (`None` closes: the stub restart finished) and
    /// schedule the stub's next tick.
    fn advance(self: &Rc<Self>, next: Option<UpdateStatus>) {
        if let Some(source) = self.tick.borrow_mut().take() {
            source.remove();
        }
        let Some(next) = next else {
            // The stub restart ran out: the card crumbles, then closes.
            if self.restart_started.get().is_none() {
                self.close();
            }
            return;
        };
        let interval = notice::stub_tick_interval_ms(&next);
        self.view
            .borrow_mut()
            .follow(self.status.borrow().as_ref(), &next);
        *self.status.borrow_mut() = Some(next);
        self.render();
        if let Some(interval) = interval {
            let weak = Rc::downgrade(self);
            *self.tick.borrow_mut() = Some(glib::timeout_add_local_once(
                Duration::from_millis(interval),
                move || {
                    if let Some(notice) = weak.upgrade() {
                        notice.tick.borrow_mut().take();
                        let status = notice.status.borrow().clone();
                        if let Some(status) = status {
                            notice.advance(notice::stub_next(&status, StubEvent::Tick));
                        }
                    }
                },
            ));
        }
    }

    fn close(&self) {
        if let Some(source) = self.tick.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = self.dust_timer.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = self.live.borrow_mut().pulse.take() {
            source.remove();
        }
        crate::emit("update-notice-dismissed", serde_json::json!({}));
        self.window.close();
    }

    /// Follow the live status in place: no raise, no focus.
    pub fn set_live(self: &Rc<Self>, status: UpdateStatus, installing: bool) {
        let unchanged = self.status.borrow().as_ref() == Some(&status)
            && self.view.borrow().installing == installing;
        if unchanged {
            return;
        }
        self.view
            .borrow_mut()
            .follow(self.status.borrow().as_ref(), &status);
        *self.status.borrow_mut() = Some(status);
        self.view.borrow_mut().installing = installing;
        self.render();
    }

    /// The app is quitting to install the update.
    pub fn close_for_install(&self) {
        if let Some(source) = self.tick.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = self.dust_timer.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = self.live.borrow_mut().pulse.take() {
            source.remove();
        }
        crate::emit("update-notice-closed", serde_json::json!({"by": "install"}));
        self.window.close();
    }

    /// Rebuild the card for a new state, or only refresh its progress.
    fn render(self: &Rc<Self>) {
        let p = self.presentation();
        let mut shape = p.clone();
        shape.download = None;
        shape.restart = None;
        let shape = serde_json::to_string(&shape).unwrap_or_default();
        {
            let mut live = self.live.borrow_mut();
            if live.shape == shape {
                if let (Some(download), Some(detail), Some(bar)) =
                    (&p.download, live.detail.as_ref(), live.bar.as_ref())
                {
                    detail.set_text(&download.detail);
                    if let (Some(percent), Some(text)) =
                        (live.percent.as_ref(), &download.percent_label)
                    {
                        percent.set_text(text);
                    }
                    set_progress(bar, download);
                    let wants_pulse =
                        download.percent.is_none() && bar.settings().is_gtk_enable_animations();
                    if !wants_pulse {
                        if let Some(id) = live.pulse.take() {
                            id.remove();
                        }
                    } else if live.pulse.is_none() {
                        let bar = bar.downgrade();
                        live.pulse = Some(glib::timeout_add_local(
                            std::time::Duration::from_millis(50),
                            move || {
                                let Some(bar) = bar.upgrade() else {
                                    return glib::ControlFlow::Break;
                                };
                                if bar.is_mapped() && bar.settings().is_gtk_enable_animations() {
                                    bar.pulse();
                                }
                                glib::ControlFlow::Continue
                            },
                        ));
                    }
                }
                // The countdown follows the clock, not the status: a live
                // status always reads three seconds.
                if let (Some(_), Some(message), Some(started)) = (
                    &p.restart,
                    live.restart.as_ref(),
                    self.restart_started.get(),
                ) {
                    message.set_text(&restart_copy(started, glib::monotonic_time()).message);
                }
                return;
            }
        }
        while let Some(child) = self.card.first_child() {
            self.card.remove(&child);
        }
        let mut live = Live {
            shape,
            detail: None,
            percent: None,
            bar: None,
            pulse: None,
            restart: None,
            restart_bar: None,
        };
        self.build(&p, &mut live);
        // Title, version line and notes select and copy, as macOS and Windows.
        crate::preferences::selectable_copy(&self.card);
        if let Some(id) = self.live.borrow_mut().pulse.take() {
            id.remove();
        }
        *self.live.borrow_mut() = live;
        crate::emit(
            "update-notice",
            serde_json::json!({"state": p.visual_state, "title": p.title}),
        );
    }

    fn build(self: &Rc<Self>, p: &Presentation, live: &mut Live) {
        let card = &self.card;
        for class in card.css_classes() {
            if class.starts_with("update-notice-") {
                card.remove_css_class(&class);
            }
        }
        card.add_css_class(&format!("update-notice-{}", p.visual_state));
        // An update's own cards (offered, downloading, restarting): no icon,
        // one list under a hairline, and a footer bar for what happens next.
        let update_layout = p.icon == notice::Icon::None;
        if update_layout {
            card.add_css_class("update-notice-update");
        } else {
            card.remove_css_class("update-notice-update");
        }
        card.set_size_request(p.card_width as i32, p.card_height as i32);
        let action = |action: Action| {
            let weak = Rc::downgrade(self);
            move |_: &gtk::Button| {
                if let Some(notice) = weak.upgrade() {
                    notice.act(action.clone());
                }
            }
        };

        // `.update-notice-header`: icon, title and version, What's new.
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        header.add_css_class("update-notice-header");
        let glyph: Option<gtk::Widget> = match p.icon {
            notice::Icon::None => None,
            notice::Icon::Spinner => Some(spinner(14).upcast()),
            notice::Icon::App => Some(Icon::new("capture", 18).upcast()),
            notice::Icon::Check => Some(Icon::new("check", 18).upcast()),
            notice::Icon::Warning => Some(Icon::new("warning", 18).upcast()),
        };
        if let Some(glyph) = glyph {
            let icon = gtk::Box::new(gtk::Orientation::Vertical, 0);
            icon.add_css_class("update-app-icon");
            icon.set_valign(gtk::Align::Center);
            glyph.set_halign(gtk::Align::Center);
            glyph.set_valign(gtk::Align::Center);
            glyph.set_vexpand(true);
            icon.append(&glyph);
            header.append(&icon);
        }
        let copy = gtk::Box::new(gtk::Orientation::Vertical, 0);
        copy.add_css_class("update-notice-copy");
        copy.set_hexpand(true);
        copy.set_valign(gtk::Align::Center);
        let title = label(&p.title, "update-notice-title");
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        let subtitle = version_description(self, p);
        copy.append(&title);
        copy.append(&subtitle);
        header.append(&copy);
        card.update_relation(&[gtk::accessible::Relation::DescribedBy(&[
            subtitle.upcast_ref()
        ])]);
        card.update_property(&[gtk::accessible::Property::Label(&p.title)]);

        // `.update-notice-body`: notes, progress, restart, error or status.
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.add_css_class("update-notice-body");
        let mut fitted_list: Option<gtk::ScrolledWindow> = None;
        if let Some(notes) = &p.notes {
            let section = gtk::Box::new(gtk::Orientation::Vertical, 0);
            section.add_css_class("update-notes");
            section.set_vexpand(true);
            section.update_property(&[gtk::accessible::Property::Label(&notes.heading)]);
            if !update_layout {
                let heading = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                heading.add_css_class("update-notes-heading");
                let h2 = label(&notes.heading.to_uppercase(), "update-notes-title");
                h2.set_hexpand(true);
                h2.set_accessible_role(gtk::AccessibleRole::Heading);
                h2.update_property(&[gtk::accessible::Property::Label(&notes.heading)]);
                heading.append(&h2);
                section.append(&heading);
            }
            if let Some(intro) = &notes.intro {
                section.append(&description(intro, "update-notes-intro"));
            }
            let groups = gtk::Box::new(gtk::Orientation::Vertical, 0);
            groups.add_css_class("update-notes-groups");
            for group in &notes.groups {
                let block = gtk::Box::new(gtk::Orientation::Vertical, 0);
                block.add_css_class("update-notes-group");
                if notes.stacked && !update_layout {
                    let h3 = label(&group.display_version, "update-notes-version");
                    h3.set_accessible_role(gtk::AccessibleRole::Heading);
                    block.append(&h3);
                }
                let list = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .accessible_role(gtk::AccessibleRole::List)
                    .build();
                list.add_css_class("update-notes-list");
                list.update_property(&[gtk::accessible::Property::Label(&group.display_version)]);
                for item in &group.items {
                    list.append(&note_item(self, item, group.tag.as_ref()));
                }
                if group.items.is_empty() {
                    block.append(&description(&notes.group_empty, "update-notes-empty"));
                } else {
                    block.append(&list);
                }
                groups.append(&block);
            }
            if let Some(empty) = &notes.empty {
                // "No highlights for Linux. See all changes on GitHub" inline.
                let link = notes.empty_link.as_ref().map(|link| -> InlineButton {
                    let (weak, url) = (Rc::downgrade(self), link.url.clone());
                    (
                        &link.text,
                        &link.text,
                        Box::new(move || {
                            if let Some(notice) = weak.upgrade() {
                                notice.open_release(&url);
                            }
                        }),
                    )
                });
                section.append(&inline(
                    &format!("{empty} "),
                    link,
                    "",
                    "update-notes-empty",
                ));
            } else {
                // Long notes scroll inside the card's fixed height; an
                // update's card first asks for its list's natural height.
                let scroller = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .propagate_natural_height(update_layout)
                    .vexpand(true)
                    .child(&groups)
                    .build();
                scroller.add_css_class("update-notes-scroll");
                section.append(&scroller);
                fitted_list = Some(scroller);
            }
            body.append(&section);
        }
        // The footer bar: the restart note, progress, then the buttons.
        let bar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bar.add_css_class("update-notice-footer-bar");
        let lower = if update_layout { &bar } else { &body };
        if let Some(note) = &p.footer_note {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.add_css_class("update-footer-note");
            let icon = Icon::new("restart", 12).with_stroke(2.);
            icon.add_css_class("update-footer-note-icon");
            icon.set_valign(gtk::Align::Start);
            icon.set_accessible_role(gtk::AccessibleRole::Presentation);
            row.append(&icon);
            let text = description(note, "update-footer-note-text");
            text.set_hexpand(true);
            row.append(&text);
            bar.append(&row);
        }
        if let Some(download) = &p.download {
            let section = gtk::Box::new(gtk::Orientation::Vertical, 0);
            section.add_css_class("update-download");
            section.update_property(&[gtk::accessible::Property::Label(
                "Update installation progress",
            )]);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.add_css_class("update-progress-label");
            row.append(&label(&download.label, "update-progress-name"));
            let detail = label(&download.detail, "update-progress-detail");
            detail.set_hexpand(true);
            row.append(&detail);
            if let Some(text) = &download.percent_label {
                let percent = label(text, "update-progress-percent");
                row.append(&percent);
                live.percent = Some(percent);
            }
            section.append(&row);
            let bar = gtk::ProgressBar::new();
            bar.add_css_class("update-progress");
            bar.update_property(&[gtk::accessible::Property::Label("Downloading update")]);
            set_progress(&bar, download);
            if download.percent.is_none() && bar.settings().is_gtk_enable_animations() {
                let bar = bar.downgrade();
                live.pulse = Some(glib::timeout_add_local(
                    std::time::Duration::from_millis(50),
                    move || {
                        let Some(bar) = bar.upgrade() else {
                            return glib::ControlFlow::Break;
                        };
                        if bar.is_mapped() && bar.settings().is_gtk_enable_animations() {
                            bar.pulse();
                        }
                        glib::ControlFlow::Continue
                    },
                ));
            }
            section.append(&bar);
            lower.append(&section);
            live.detail = Some(detail);
            live.bar = Some(bar);
        }
        if let Some(restart) = &p.restart {
            let section = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .accessible_role(gtk::AccessibleRole::Status)
                .build();
            section.add_css_class("update-restart");
            let message = description(&restart.message, "update-status-message");
            section.append(&message);
            // `update-restart-progress`: the bar empties over three seconds.
            let bar = gtk::ProgressBar::new();
            bar.add_css_class("update-progress");
            bar.set_accessible_role(gtk::AccessibleRole::Presentation);
            // `--dust-at` holds the clock that far into the dust.
            let started = self.restart_started.get().unwrap_or_else(|| {
                let back = self
                    .dust_at
                    .map_or(0., |ms| notice::RESTART_DUST_DELAY_MS + ms);
                glib::monotonic_time() - (back * 1_000.) as i64
            });
            self.restart_started.set(Some(started));
            message.set_text(&restart_copy(started, glib::monotonic_time()).message);
            bar.set_fraction(1.);
            let counter = message.clone();
            bar.add_tick_callback(move |bar, clock| {
                let elapsed = (clock.frame_time() - started) as f64 / 3_000_000.;
                bar.set_fraction((1. - elapsed).clamp(0., 1.));
                // "Restarting in N…" counts down with the bar, as on Windows.
                let copy = restart_copy(started, clock.frame_time()).message;
                if counter.text() != copy {
                    counter.set_text(&copy);
                }
                if elapsed >= 1. {
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
            section.append(&bar);
            lower.append(&section);
            live.restart = Some(message);
            live.restart_bar = Some(bar);
            // As the countdown ends the card crumbles into dust; a failed
            // restart drops the state and the card comes back.
            self.schedule_dust(started);
        } else {
            self.restart_started.set(None);
            self.stop_dust();
        }
        if let Some(error) = &p.error {
            let message = description(&error.message, "update-error");
            message.set_accessible_role(gtk::AccessibleRole::Alert);
            body.append(&message);
            // "You can also download from captur.es." with the link inline.
            let weak = Rc::downgrade(self);
            let fallback = inline(
                &error.fallback_prefix,
                (!error.fallback_link.is_empty()).then(|| -> InlineButton {
                    (
                        &error.fallback_link,
                        &error.fallback_link,
                        Box::new(move || {
                            if let Some(notice) = weak.upgrade() {
                                notice.act(Action::OpenDownloadPage);
                            }
                        }),
                    )
                }),
                &error.fallback_suffix,
                "update-download-fallback",
            );
            fallback.add_css_class("update-download-fallback-row");
            body.append(&fallback);
        }
        if let Some(message) = &p.status_message {
            let status = description(message, "update-status-message");
            status.set_accessible_role(gtk::AccessibleRole::Status);
            body.append(&status);
        }
        let compact =
            !update_layout && p.notes.is_none() && p.download.is_none() && p.restart.is_none();
        let mut rows: Vec<gtk::Widget> = vec![header.upcast()];
        // `.update-notice-compact .update-notice-body:empty { display: none }`;
        // an update keeps it to hold the footer bar at the bottom.
        if body.first_child().is_some() || update_layout {
            rows.push(body.clone().upcast());
        }
        if let Some(footer) = &p.footer {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.add_css_class("update-notice-footer");
            let dismiss = button(&footer.dismiss.label, &["update-dismiss"]);
            dismiss.set_sensitive(footer.dismiss.enabled);
            dismiss.set_valign(gtk::Align::Center);
            dismiss.connect_clicked(action(footer.dismiss.action.clone()));
            // `margin-right: auto` beside a primary; otherwise flush right.
            if footer.primary.is_some() {
                dismiss.set_hexpand(true);
                dismiss.set_halign(gtk::Align::Start);
            } else {
                row.set_halign(gtk::Align::Fill);
                dismiss.set_hexpand(true);
                dismiss.set_halign(gtk::Align::End);
            }
            row.append(&dismiss);
            if let Some(primary) = &footer.primary {
                let button = button(&primary.label, &["update-primary"]);
                if let Some(icon) = &primary.trailing_icon {
                    button.set_child(Some(&crate::widgets::trailing_icon_content(
                        &primary.label,
                        icon,
                    )));
                }
                button.set_sensitive(primary.enabled);
                button.set_valign(gtk::Align::Center);
                button.connect_clicked(action(primary.action.clone()));
                row.append(&button);
            }
            if update_layout {
                bar.append(&row);
            } else {
                rows.push(row.upcast());
            }
        }
        if bar.first_child().is_some() {
            rows.push(bar.upcast());
        }
        // Shipping's four grid rows: compact cards share the spare height
        // between every row track (empty ones last); with notes or
        // progress, the body takes it all, so the header stays put while an
        // update's card holds its Available height (`ViewState::follow`).
        while compact && rows.len() < 4 {
            rows.push(gtk::Box::new(gtk::Orientation::Vertical, 0).upcast());
        }
        for row in rows {
            row.set_vexpand(if compact {
                true
            } else {
                row == *body.upcast_ref::<gtk::Widget>()
            });
            card.append(&row);
        }
        if update_layout {
            self.fit(p, fitted_list.as_ref());
        }
    }

    /// Start the dust when the countdown that began at `started` ends.
    fn schedule_dust(self: &Rc<Self>, started: i64) {
        if self.dust.borrow().is_some() || self.dust_timer.borrow().is_some() {
            return;
        }
        let due = started + (notice::RESTART_DUST_DELAY_MS * 1_000.) as i64;
        let mut wait = (due - glib::monotonic_time()).max(0) as u64;
        if self.dust_at.is_some() {
            // `--dust-at`: once the card has popped in.
            wait = wait.max(600_000);
        }
        let weak = Rc::downgrade(self);
        // After the restart section has laid out, even when it is due now.
        let source = glib::timeout_add_local_once(Duration::from_micros(wait.max(1)), move || {
            if let Some(notice) = weak.upgrade() {
                notice.dust_timer.borrow_mut().take();
                notice.begin_dust(due);
            }
        });
        *self.dust_timer.borrow_mut() = Some(source);
    }

    /// The card, as the countdown left it, crumbles from where the restart
    /// bar drained (reduced motion: it leaves at once).
    fn begin_dust(self: &Rc<Self>, started: i64) {
        let card = &self.card;
        if !card.settings().is_gtk_enable_animations() {
            card.set_opacity(0.);
            self.dust_finished();
            return;
        }
        let (w, h) = (card.width() as f32, card.height() as f32);
        if !card.is_mapped() || w <= 0. {
            // `--dust-at` is due before the window has shown.
            let weak = Rc::downgrade(self);
            let source = glib::timeout_add_local_once(Duration::from_millis(50), move || {
                if let Some(notice) = weak.upgrade() {
                    notice.dust_timer.borrow_mut().take();
                    notice.begin_dust(started);
                }
            });
            *self.dust_timer.borrow_mut() = Some(source);
            return;
        }
        let Some(texture) = self.card_texture(w, h) else {
            card.set_opacity(0.);
            self.dust_finished();
            return;
        };
        let origin = self
            .live
            .borrow()
            .restart_bar
            .as_ref()
            .and_then(|bar| {
                bar.compute_point(card, &graphene::Point::new(0., bar.height() as f32 / 2.))
            })
            .map_or((24., f64::from(h) - 24.), |point| {
                (f64::from(point.x()), f64::from(point.y()))
            });
        *self.dust.borrow_mut() = Some(Dust {
            texture,
            drawn: graphene::Rect::new(0., 0., w, h),
            particles: notice::restart_dust_particles(f64::from(w), f64::from(h), origin),
            radius: crate::tokens::Tokens::shared("light", "mustard").number("r-xl"),
            started,
        });
        set_frame_pad(&self.window, preview_motion::DUST_LAYER_PAD);
        // The chips replicate the card until they leave.
        card.set_opacity(0.);
        crate::emit("update-notice-dust", serde_json::json!({}));
        let weak = Rc::downgrade(self);
        self.dust_area.add_tick_callback(move |area, _| {
            let Some(notice) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            area.queue_draw();
            let Some(elapsed) = notice.dust_elapsed() else {
                return glib::ControlFlow::Break;
            };
            if elapsed >= captures_app::preview_motion::DUST_CLIP_MS {
                notice.dust_finished();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    /// The live app quits once the dust has gone; the fixture closes.
    fn dust_finished(&self) {
        if !self.live_source && self.dust_at.is_none() {
            self.close();
        }
    }

    /// A failed restart: the card comes back.
    fn stop_dust(&self) {
        if let Some(source) = self.dust_timer.borrow_mut().take() {
            source.remove();
        }
        if self.dust.borrow_mut().take().is_some() {
            self.card.set_opacity(1.);
            set_frame_pad(&self.window, TRAY_NOTICE_FRAME_PAD);
            self.dust_area.queue_draw();
        }
    }

    /// Milliseconds into the dust, held by `--dust-at`.
    fn dust_elapsed(&self) -> Option<f64> {
        let started = self.dust.borrow().as_ref()?.started;
        let now = self
            .dust_area
            .frame_clock()
            .map_or_else(glib::monotonic_time, |clock| clock.frame_time());
        Some(
            self.dust_at
                .unwrap_or(((now - started).max(0) as f64) / 1_000.),
        )
    }

    /// The card's pixels at the display scale, inside its rounded rect.
    fn card_texture(&self, w: f32, h: f32) -> Option<gtk::gdk::Texture> {
        if w <= 0. || h <= 0. {
            return None;
        }
        let scale = self.card.scale_factor() as f32;
        let snapshot = gtk::Snapshot::new();
        snapshot.scale(scale, scale);
        // Only the card's rounded rect: its shadow would square the corners.
        let radius = crate::tokens::Tokens::shared("light", "mustard").number("r-xl");
        snapshot.push_rounded_clip(&gtk::gsk::RoundedRect::from_rect(
            graphene::Rect::new(0., 0., w, h),
            radius,
        ));
        gtk::WidgetPaintable::new(Some(&self.card)).snapshot(&snapshot, f64::from(w), f64::from(h));
        snapshot.pop();
        let node = snapshot.to_node()?;
        let renderer = self.window.renderer()?;
        Some(renderer.render_texture(
            &node,
            Some(&graphene::Rect::new(0., 0., w * scale, h * scale)),
        ))
    }

    /// The dust chips over the card's place.
    fn snapshot_dust(&self, snapshot: &gtk::Snapshot) {
        let Some(elapsed) = self.dust_elapsed() else {
            return;
        };
        let dust = self.dust.borrow();
        let Some(dust) = dust.as_ref() else { return };
        let Some(at) = self
            .card
            .compute_point(&self.dust_area, &graphene::Point::new(0., 0.))
        else {
            return;
        };
        let frame = captures_app::preview_motion::dust_frame(elapsed, false);
        snapshot.save();
        snapshot.translate(&at);
        crate::previews::pile::snapshot_chips(
            snapshot,
            &dust.texture,
            dust.drawn,
            &dust.particles,
            (elapsed, frame),
            (dust.drawn.width(), dust.drawn.height(), dust.radius),
        );
        snapshot.restore();
    }

    /// Shrink an update's card from the shared estimate to its content, the
    /// list at its natural height; longer lists scroll at the estimate. It
    /// holds the offered card's height while that list stays on to download
    /// and restart (`ViewState::follow`).
    fn fit(&self, p: &Presentation, list: Option<&gtk::ScrolledWindow>) {
        let card = &self.card;
        let (width, estimate) = (p.card_width as i32, p.card_height as i32);
        card.set_size_request(width, -1);
        let (_, natural, _, _) = card.measure(gtk::Orientation::Vertical, width);
        let mut height = natural.min(estimate);
        if natural > estimate
            && let Some(list) = list
        {
            list.set_propagate_natural_height(false);
        }
        match p.visual_state.as_str() {
            "available" => self.held.set(height),
            "downloading" | "restarting" if p.notes.is_some() => {
                height = height.max(self.held.get()).min(estimate);
            }
            _ => self.held.set(0),
        }
        card.set_size_request(width, height);
    }
}

/// A link from the live notice, in the default browser.
fn open_url(kind: &str, url: &str) {
    let opened = gtk::gio::AppInfo::launch_default_for_uri(url, gtk::gio::AppLaunchContext::NONE);
    if let Err(error) = &opened {
        eprintln!("Could not open {url}: {error}");
    }
    crate::emit(
        "update-notice-open-url",
        serde_json::json!({"kind": kind, "url": url, "opened": opened.is_ok()}),
    );
}

fn set_progress(bar: &gtk::ProgressBar, download: &notice::Download) {
    if let Some(percent) = download.percent {
        bar.set_fraction(f64::from(percent) / 100.);
    }
    bar.update_property(&[gtk::accessible::Property::ValueText(
        &download.accessible_value,
    )]);
}

/// A release note bullet with its pull request link inline, as shipping's
/// `<li>{text} <button>#123</button></li>`.
fn note_item(
    notice: &Rc<UpdateNotice>,
    item: &notice::NoteItem,
    tag: Option<&notice::VersionLink>,
) -> gtk::Box {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .accessible_role(gtk::AccessibleRole::ListItem)
        .build();
    row.add_css_class("update-notes-item");
    // `li::before`: a 5 px dot in `--text-faint`.
    let bullet = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bullet.add_css_class("update-notes-bullet");
    bullet.set_valign(gtk::Align::Start);
    row.append(&bullet);
    let text = match &item.pull_request {
        // A plain change with both: its PR link, then its version tag.
        Some(pull) if item.title.is_none() && tag.is_some() => {
            let tail = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let link = button(&format!("#{}", pull.number), &["notice-inline-button"]);
            link.update_property(&[gtk::accessible::Property::Label(&format!(
                "Open pull request {}",
                pull.number
            ))]);
            let (weak, url) = (Rc::downgrade(notice), pull.url.clone());
            link.connect_clicked(move |_| {
                if let Some(notice) = weak.upgrade() {
                    notice.act(Action::OpenPullRequest { url: url.clone() });
                }
            });
            tail.append(&link);
            let version = release_link(notice, tag.expect("tag"), "update-notes-tag");
            version.set_margin_start(6);
            tail.append(&version);
            InlineTail::new(&description(&item.text, "update-notes-text"), &tail).upcast()
        }
        Some(pull) => {
            let (weak, url) = (Rc::downgrade(notice), pull.url.clone());
            inline(
                &item.text,
                Some((
                    &format!("#{}", pull.number),
                    &format!("Open pull request {}", pull.number),
                    Box::new(move || {
                        if let Some(notice) = weak.upgrade() {
                            notice.act(Action::OpenPullRequest { url: url.clone() });
                        }
                    }),
                )),
                "",
                "update-notes-text",
            )
        }
        None => inline(&item.text, None, "", "update-notes-text"),
    };
    // A highlight: its semibold title over the description, as the
    // retired Tauri UI's `<strong>` and `<span>` lines.
    // An older release's change ends its title (or plain text) with that
    // release's version as a small link.
    let tagged = |text: gtk::Label| -> gtk::Widget {
        match tag {
            Some(tag) => {
                let link = release_link(notice, tag, "update-notes-tag");
                InlineTail::new(&text, &link).upcast()
            }
            None => text.upcast(),
        }
    };
    if let Some(title) = &item.title {
        row.add_css_class("update-notes-highlight");
        let copy = gtk::Box::new(gtk::Orientation::Vertical, 0);
        copy.set_hexpand(true);
        copy.append(&tagged(description(title, "update-notes-highlight-title")));
        text.add_css_class("update-notes-highlight-text");
        copy.append(&text);
        row.append(&copy);
    } else if tag.is_some() && item.pull_request.is_none() {
        row.append(&tagged(description(&item.text, "update-notes-text")));
    } else {
        row.append(&text);
    }
    row
}

/// A version that opens its GitHub release: the text, then the
/// external-link icon raised to the text's top right. Muted at rest, the
/// text colour and underlined on hover.
fn release_link(notice: &Rc<UpdateNotice>, link: &notice::VersionLink, class: &str) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    content.append(&label(&link.text, "update-version-link-text"));
    let arrow = crate::widgets::Icon::new("release-link", 10).with_stroke(2.);
    arrow.add_css_class("update-version-link-icon");
    arrow.set_margin_start(2);
    arrow.set_valign(gtk::Align::Start);
    arrow.set_accessible_role(gtk::AccessibleRole::Presentation);
    content.append(&arrow);
    let button = gtk::Button::builder()
        .child(&content)
        .accessible_role(gtk::AccessibleRole::Link)
        .css_classes(["update-version-link", class])
        .valign(gtk::Align::Start)
        .build();
    button.set_cursor_from_name(Some("pointer"));
    button.set_tooltip_text(Some("View this release on GitHub"));
    button.update_property(&[
        gtk::accessible::Property::Label(&link.text),
        gtk::accessible::Property::Description(&link.url),
    ]);
    let (weak, url) = (Rc::downgrade(notice), link.url.clone());
    button.connect_clicked(move |_| {
        if let Some(notice) = weak.upgrade() {
            notice.open_release(&url);
        }
    });
    button
}

/// The notice description with the version as a plain external link
/// (muted with its icon, brightening and underlined on hover), or plain
/// wrapping copy when the version is absent or has no release page.
fn version_description(notice: &Rc<UpdateNotice>, p: &Presentation) -> gtk::Widget {
    let class = "update-notice-description";
    let Some((link, (before, after))) = p.version_link.as_ref().and_then(|link| {
        p.description
            .split_once(link.text.as_str())
            .map(|parts| (link, parts))
    }) else {
        return description(&p.description, class).upcast();
    };
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class(class);
    // The card is described by this row: give it the whole sentence.
    row.update_property(&[gtk::accessible::Property::Label(&p.description)]);
    if !before.is_empty() {
        row.append(&label(before, "update-notice-description-text"));
    }
    row.append(&release_link(notice, link, "update-version-link-header"));
    if !after.is_empty() {
        row.append(&label(after, "update-notice-description-text"));
    }
    row.upcast()
}

pub(crate) type InlineButton<'a> = (&'a str, &'a str, Box<dyn Fn()>);

/// Wrapping text with an optional text button after it (shipping's
/// `<p>…<button>…</button>…</p>`): the button follows the last line when it
/// fits and wraps to its own line otherwise, and stays a real keyboard and
/// AT-SPI button, which a label link is not.
pub(crate) fn inline(
    before: &str,
    button: Option<InlineButton>,
    after: &str,
    class: &str,
) -> gtk::Widget {
    let text = description(before.trim_end(), class);
    let Some((label, accessible, clicked)) = button else {
        text.set_text(&format!("{}{after}", before.trim_end()));
        return text.upcast();
    };
    let tail = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let link = self::button(label, &["notice-inline-button"]);
    link.update_property(&[gtk::accessible::Property::Label(accessible)]);
    link.connect_clicked(move |_| clicked());
    tail.append(&link);
    if !after.is_empty() {
        tail.append(&self::label(after, class));
    }
    InlineTail::new(&text, &tail).upcast()
}

mod tail_imp {
    use gtk::glib;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;

    #[derive(Default)]
    pub struct InlineTail;

    #[glib::object_subclass]
    impl ObjectSubclass for InlineTail {
        const NAME: &'static str = "CapturesInlineTail";
        type Type = super::InlineTail;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for InlineTail {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for InlineTail {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let widget = self.obj();
            let (text, tail) = widget.parts();
            if orientation == gtk::Orientation::Horizontal {
                let (text_min, text_natural, _, _) = text.measure(orientation, -1);
                let (tail_min, tail_natural, _, _) = tail.measure(orientation, -1);
                return (
                    text_min.max(tail_min),
                    text_natural + widget.space() + tail_natural,
                    -1,
                    -1,
                );
            }
            let width = if for_size < 0 {
                widget.measure(gtk::Orientation::Horizontal, -1).1
            } else {
                for_size
            };
            let height = widget.arrange(width).2;
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let widget = self.obj();
            let (text, tail) = widget.parts();
            let (text_height, (x, y, tail_width, line), _) = widget.arrange(width);
            text.allocate(width, text_height, -1, None);
            let at = gtk::gsk::Transform::new()
                .translate(&gtk::graphene::Point::new(x as f32, y as f32));
            tail.allocate(tail_width, line, -1, Some(at));
        }
    }
}

glib::wrapper! {
    pub struct InlineTail(ObjectSubclass<tail_imp::InlineTail>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl InlineTail {
    fn new(text: &gtk::Label, tail: &impl IsA<gtk::Widget>) -> Self {
        let widget: Self = glib::Object::new();
        text.set_parent(&widget);
        tail.set_parent(&widget);
        widget
    }

    fn parts(&self) -> (gtk::Label, gtk::Widget) {
        let text = self
            .first_child()
            .and_downcast::<gtk::Label>()
            .expect("text");
        (text, self.last_child().expect("tail"))
    }

    /// The word space before the tail, in the text's font.
    fn space(&self) -> i32 {
        let text = self.parts().0;
        let with = text.create_pango_layout(Some("a a")).pixel_size().0;
        let without = text.create_pango_layout(Some("aa")).pixel_size().0;
        with - without
    }

    /// For `width`: the text's height, the tail's `(x, y, width, line)` and
    /// the total height. Lines share one height, so the last line starts at
    /// the text height less one line.
    fn arrange(&self, width: i32) -> (i32, (i32, i32, i32, i32), i32) {
        let (text, tail) = self.parts();
        let text_height = text.measure(gtk::Orientation::Vertical, width).1;
        let tail_width = tail.measure(gtk::Orientation::Horizontal, -1).1.min(width);
        let layout = text.create_pango_layout(Some(&text.text()));
        layout.set_width(width * gtk::pango::SCALE);
        layout.set_wrap(gtk::pango::WrapMode::WordChar);
        let lines = layout.line_count().max(1);
        let line = text_height / lines;
        let last = layout
            .line_readonly(lines - 1)
            .map_or(0, |last| last.extents().1.width() / gtk::pango::SCALE);
        let x = last + self.space();
        if x + tail_width <= width {
            (
                text_height,
                (x, text_height - line, tail_width, line),
                text_height,
            )
        } else {
            (
                text_height,
                (0, text_height, tail_width, line),
                text_height + line,
            )
        }
    }
}

/// `.update-spinner`: a three-quarter ring in `currentColor`, one turn per
/// 0.72 s. Only this small area redraws each frame.
fn spinner(side: i32) -> SnapshotArea {
    let area = SnapshotArea::new(|_, _, _| {});
    area.add_css_class("update-spinner");
    area.set_size_request(side, side);
    let weak = area.downgrade();
    area.set_draw(move |snapshot, w, h| {
        let Some(area) = weak.upgrade() else { return };
        #[allow(deprecated)] // `gtk_widget_get_color` needs GTK 4.10.
        let color = area.style_context().color();
        let cr = snapshot.append_cairo(&graphene::Rect::new(0., 0., w, h));
        let turn = if area.settings().is_gtk_enable_animations() {
            (glib::monotonic_time() as f64 / 720_000.).fract() * TAU
        } else {
            0.
        };
        cr.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );
        cr.set_line_width(2.);
        let radius = (f64::from(w.min(h)) - 2.) / 2.;
        cr.arc(
            f64::from(w) / 2.,
            f64::from(h) / 2.,
            radius,
            turn,
            turn + 0.75 * TAU,
        );
        let _ = cr.stroke();
    });
    let ticking = Rc::new(Cell::new(false));
    area.connect_map(move |area| {
        if !area.settings().is_gtk_enable_animations() || ticking.replace(true) {
            return;
        }
        let ticking = ticking.clone();
        area.add_tick_callback(move |area, _| {
            if !area.is_mapped() || !area.settings().is_gtk_enable_animations() {
                ticking.set(false);
                return glib::ControlFlow::Break;
            }
            area.queue_draw();
            glib::ControlFlow::Continue
        });
    });
    area
}

/// The New Capture keys the launch notice shows: none on Wayland, where the
/// GlobalShortcuts portal decides the real trigger (as the wgpu host).
pub fn startup_keys(settings: &captures_settings::AppSettings, wayland: bool) -> Vec<String> {
    if wayland {
        return Vec::new();
    }
    let shortcut = Some(settings.new_capture_shortcut.clone())
        .filter(|shortcut| !shortcut.trim().is_empty())
        .unwrap_or_else(captures_settings::default_new_capture_shortcut);
    captures_app::shortcuts::shortcut_display_tokens(
        &shortcut,
        captures_app::shortcuts::ShortcutPlatform::Linux,
    )
}
