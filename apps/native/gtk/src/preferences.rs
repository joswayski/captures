//! The Preferences window on GTK4, following shipping `.preferences`
//! (`styles/windows.css`, `PreferencesSections` in `App.tsx`) and the shared
//! copy in `captures_app::preferences`.
//!
//! GTK owns layout, text, input and AT-SPI; every surface, control and colour
//! comes from the Captures tokens. Widgets are retained, so a hover or a switch
//! tween redraws only the widget that changed. Each control writes one setting
//! by its persisted path (`recording.gif_fps`) and saves immediately.
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use captures_app::capture_menu::{PREFERENCE_HIGHLIGHT, PreferenceTarget};
use captures_app::preferences::{self, SECTIONS};
use captures_app::shortcuts::{
    ShortcutKeyEvent, ShortcutPlatform, ShortcutRecording, record_shortcut, shortcut_display_tokens,
};
use captures_settings::AppSettings;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use serde_json::Value;

use crate::editor::controls::{Choice, pressed};
use crate::switch::TokenSwitch;
use crate::tokens::Tokens;
use crate::widgets::{Icon, MaxWidth, SnapshotArea, WidthWatch};

mod drag_styles;
mod find;
mod updates;

const PLATFORM: ShortcutPlatform = ShortcutPlatform::Linux;

/// Restyle the app for new look settings; see [`Options::on_look`].
pub type OnLook = Box<dyn Fn(&AppSettings, bool) -> Rc<Tokens>>;
type Listener = Box<dyn Fn(&AppSettings)>;
/// Scroll a section's card into view; false before it has a layout.
type Jump = Rc<dyn Fn(&str) -> bool>;
/// Scroll to a capture-menu link's row and highlight it; false before layout.
type Reveal = Rc<dyn Fn(PreferenceTarget) -> bool>;
/// Shipping `.preference-target-highlight`.
const TARGET_HIGHLIGHT: &str = "preference-target-highlight";

pub struct Options {
    pub settings_file: PathBuf,
    pub history_root: Option<PathBuf>,
    /// Restyle the app for new appearance or accent settings (and whether the
    /// user picked the appearance itself), returning the new tokens.
    pub on_look: OnLook,
    /// Open Find with this query (`--find`, for parity screenshots).
    pub find: Option<String>,
    /// About's Send feedback.
    pub open_feedback: Box<dyn Fn()>,
}

/// The page's settings and the widgets that follow them.
struct Prefs {
    tokens: RefCell<Rc<Tokens>>,
    appearance: RefCell<String>,
    settings: RefCell<AppSettings>,
    settings_file: PathBuf,
    on_look: OnLook,
    open_feedback: Box<dyn Fn()>,
    /// Called after every save with the settings as written.
    listeners: RefCell<Vec<Listener>>,
    /// Token-drawn widgets that restyle with the look.
    switches: RefCell<Vec<TokenSwitch>>,
    swatches: RefCell<Vec<SnapshotArea>>,
    /// Selects stay alive with the page (their triggers hold weak refs).
    choices: RefCell<Vec<Rc<Choice>>>,
    status: gtk::Box,
    status_label: gtk::Label,
    /// The Updates card, while the page is open.
    updates: RefCell<Option<Rc<updates::Updates>>>,
    /// Scroll a section's card into view; false before it has a layout.
    jump: RefCell<Option<Jump>>,
    reveal: RefCell<Option<Reveal>>,
    /// Switch rows by setting path, for [`reveal`].
    rows: RefCell<Vec<(&'static str, gtk::Box, TokenSwitch)>>,
    /// Each shortcut recorder's "used by another app" note, by setting path.
    conflict_notes: RefCell<Vec<ConflictMark>>,
    /// The paths whose chord another app holds.
    conflicts: RefCell<Vec<String>>,
    /// The open capture-folder chooser; GtkNativeDialog does not keep itself alive.
    #[allow(deprecated)]
    chooser: RefCell<Option<gtk::FileChooserNative>>,
    /// Pending debounced theme edits (for live color-picker drags).
    deferred_updates: RefCell<Vec<(String, Value)>>,
    deferred_timer: RefCell<Option<glib::SourceId>>,
}

/// A setting's value at a dotted path, as JSON.
fn setting(settings: &AppSettings, path: &str) -> Value {
    let json = serde_json::to_value(settings).unwrap_or_default();
    json.pointer(&pointer(path)).cloned().unwrap_or(Value::Null)
}

impl Prefs {
    /// The persisted value at a dotted path, as JSON.
    fn get(&self, path: &str) -> Value {
        setting(&self.settings.borrow(), path)
    }

    /// Write one setting, save, then refresh the look and dependent rows.
    fn set(&self, path: &str, value: Value) {
        self.flush_deferred();
        let Some(next) = with_setting(&self.settings.borrow(), path, value) else {
            return;
        };
        let saved = match captures_settings::save(&self.settings_file, &next) {
            Ok(saved) => {
                self.show_error(None);
                saved
            }
            // Like Tauri a18afc62, a refused save rolls back to the stored
            // settings; the listeners below put the rows back.
            Err(error) => {
                self.show_error(Some(&preferences::save_error(&error.to_string())));
                self.settings.borrow().clone()
            }
        };
        *self.settings.borrow_mut() = saved.clone();
        if matches!(
            path.split('.').next(),
            Some("appearance" | "theme" | "custom_theme")
        ) {
            let tokens = (self.on_look)(&saved, path == "appearance");
            self.restyle(tokens);
        }
        for listener in self.listeners.borrow().iter() {
            listener(&saved);
        }
    }

    /// Coalesce rapid updates (e.g. custom-theme color-picker drags) into one
    /// settings save and CSS reload after a short quiet window.
    fn set_debounced(self: &Rc<Self>, path: &str, value: Value) {
        {
            let mut updates = self.deferred_updates.borrow_mut();
            if let Some((_, slot)) = updates.iter_mut().find(|(known, _)| known == path) {
                *slot = value;
            } else {
                updates.push((path.to_owned(), value));
            }
        }
        if let Some(timer) = self.deferred_timer.borrow_mut().take() {
            timer.remove();
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
            let Some(prefs) = weak.upgrade() else { return };
            prefs.deferred_timer.borrow_mut().take();
            prefs.flush_deferred();
        });
        *self.deferred_timer.borrow_mut() = Some(timer);
    }

    /// Persist any coalesced debounced setting updates now.
    fn flush_deferred(&self) {
        if let Some(timer) = self.deferred_timer.borrow_mut().take() {
            timer.remove();
        }
        let updates = std::mem::take(&mut *self.deferred_updates.borrow_mut());
        if updates.is_empty() {
            return;
        }
        let mut next = self.settings.borrow().clone();
        let mut changed = false;
        let mut look_changed = false;
        let mut appearance_changed = false;
        for (path, value) in updates {
            if let Some(updated) = with_setting(&next, &path, value) {
                next = updated;
                changed = true;
                if matches!(
                    path.split('.').next(),
                    Some("appearance" | "theme" | "custom_theme")
                ) {
                    look_changed = true;
                    if path == "appearance" {
                        appearance_changed = true;
                    }
                }
            }
        }
        if !changed {
            return;
        }
        let saved = match captures_settings::save(&self.settings_file, &next) {
            Ok(saved) => {
                self.show_error(None);
                saved
            }
            Err(error) => {
                self.show_error(Some(&preferences::save_error(&error.to_string())));
                self.settings.borrow().clone()
            }
        };
        *self.settings.borrow_mut() = saved.clone();
        if look_changed {
            let tokens = (self.on_look)(&saved, appearance_changed);
            self.restyle(tokens);
        }
        for listener in self.listeners.borrow().iter() {
            listener(&saved);
        }
    }

    /// Token-drawn widgets follow a new look.
    fn restyle(&self, tokens: Rc<Tokens>) {
        // Dark tokens have light text.
        *self.appearance.borrow_mut() = if tokens.rgba("text").red() < 0.5 {
            "light"
        } else {
            "dark"
        }
        .into();
        for switch in self.switches.borrow().iter() {
            switch.set_tokens(tokens.clone());
        }
        for swatch in self.swatches.borrow().iter() {
            swatch.queue_draw();
        }
        *self.tokens.borrow_mut() = tokens;
    }

    fn listen(&self, f: impl Fn(&AppSettings) + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    /// Shipping `.preferences-save-status`: changes apply as they are made,
    /// so only a failed save shows, until the next save succeeds.
    fn show_error(&self, message: Option<&str>) {
        self.status_label.set_label(message.unwrap_or_default());
        self.status.set_visible(message.is_some());
    }
}

/// `settings` with the value at a dotted path replaced; `None` when the
/// path is unknown, the value is already there, or it does not parse.
fn with_setting(settings: &AppSettings, path: &str, value: Value) -> Option<AppSettings> {
    let mut json = serde_json::to_value(settings).ok()?;
    let slot = json.pointer_mut(&pointer(path))?;
    if *slot == value {
        return None;
    }
    *slot = value;
    serde_json::from_value(json).ok()
}

fn pointer(path: &str) -> String {
    format!("/{}", path.replace('.', "/"))
}

pub(crate) fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class(class);
    label.set_xalign(0.);
    label
}

/// Wrapping secondary copy.
pub(crate) fn description(text: &str, class: &str) -> gtk::Label {
    let label = label(text, class);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_width_chars(1);
    label
}

/// Make the page copy under `root` selectable, as macOS (NSTextView) and
/// Windows Preferences and update notice: every label outside a control
/// (buttons, fields, switches and other focusable widgets keep their own
/// clicks). A drag selects, a double-click a word, a triple-click the line,
/// and the context menu copies. Copy stays out of the Tab order; with
/// `copy_selection` on an ancestor, a label holding a selection takes focus
/// so Ctrl+C copies it, and leaves the order again when focus moves on.
pub(crate) fn selectable_copy(root: &impl IsA<gtk::Widget>) {
    fn mark(widget: &gtk::Widget) {
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            if !label.is_selectable()
                && label.accessible_role() != gtk::AccessibleRole::Presentation
            {
                label.set_selectable(true);
                label.set_focusable(false);
                let focus = gtk::EventControllerFocus::new();
                focus.connect_leave(|focus| {
                    if let Some(label) = focus.widget() {
                        label.set_focusable(false);
                    }
                });
                label.add_controller(focus);
            }
            return;
        }
        // Scrollers hold copy (the notice's notes); other focusable
        // widgets are controls.
        if widget.is_focusable()
            && !widget.is::<gtk::ScrolledWindow>()
            && !widget.is::<gtk::Viewport>()
        {
            return;
        }
        children(widget);
    }
    fn children(widget: &gtk::Widget) {
        let mut child = widget.first_child();
        while let Some(widget) = child {
            mark(&widget);
            child = widget.next_sibling();
        }
    }
    children(root.as_ref());
}

/// When a press in `area` leaves a `selectable_copy` label holding a
/// selection, focus that label (activating its window) so Ctrl+C copies
/// the selection. Focus-in would select the whole label, so the dragged
/// range is put back.
pub(crate) fn copy_selection(area: &impl IsA<gtk::Widget>) {
    let press = gtk::GestureClick::new();
    // Capture: the label claims its own press and release.
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    press.connect_released(|press, _, x, y| {
        let Some(label) = press
            .widget()
            .and_then(|area| area.pick(x, y, gtk::PickFlags::DEFAULT))
            .and_then(|widget| widget.ancestor(gtk::Label::static_type()))
            .and_downcast::<gtk::Label>()
        else {
            return;
        };
        let Some((start, end)) = label.selection_bounds() else {
            return;
        };
        if !label.is_selectable() || label.has_focus() {
            return;
        }
        if let Some(window) = label.root().and_downcast::<gtk::Window>()
            && !window.is_active()
        {
            window.present();
        }
        label.set_focusable(true);
        label.grab_focus();
        label.select_region(start, end);
    });
    area.add_controller(press);
}

/// GTK's labels each select only their own text, and a label's selection
/// clears when another label takes the primary selection, so a drag leaving
/// one label stops at its edge. In `area` (focusable), a drag from
/// `selectable_copy` that leaves its label carries the selection through the
/// copy after (or before) it, as on macOS and Windows: it draws in the
/// labels' selection colours, and Ctrl+C copies it, a line per label.
pub(crate) fn select_across_copy(area: &impl IsA<gtk::Widget>) {
    // The pressed label, the press's position in it, and whether the drag
    // has left it (from then on this selects, not the label).
    let drag: Rc<RefCell<Option<(gtk::Label, i32, bool)>>> = Rc::default();
    let span: Rc<RefCell<Span>> = Rc::default();
    let events = gtk::EventControllerLegacy::new();
    // Capture: ahead of the pressed label's own drag, which holds the
    // pointer and would otherwise clamp the selection to its last line.
    events.set_propagation_phase(gtk::PropagationPhase::Capture);
    let held = span.clone();
    events.connect_event(move |events, event| {
        let Some(area) = events.widget() else {
            return glib::Propagation::Proceed;
        };
        let point = event.position().and_then(|(x, y)| {
            let native = area.native()?;
            let (sx, sy) = native.surface_transform();
            let at = graphene::Point::new((x - sx) as f32, (y - sy) as f32);
            native.compute_point(&area, &at)
        });
        match event.event_type() {
            gdk::EventType::ButtonPress => {
                held.borrow_mut().clear();
                let labels = copy_labels(&area);
                let primary = event
                    .downcast_ref::<gdk::ButtonEvent>()
                    .is_some_and(|b| b.button() == gdk::BUTTON_PRIMARY);
                let pressed = point
                    .and_then(|p| area.pick(p.x().into(), p.y().into(), gtk::PickFlags::DEFAULT))
                    .and_then(|w| w.ancestor(gtk::Label::static_type()))
                    .and_downcast::<gtk::Label>()
                    .filter(|label| labels.contains(label));
                // A new press drops the selection in other copy.
                for label in labels.iter().filter(|l| pressed.as_ref() != Some(*l)) {
                    if label.selection_bounds().is_some() {
                        label.select_region(0, 0);
                    }
                }
                *drag.borrow_mut() = pressed.zip(point).filter(|_| primary).map(|(label, p)| {
                    let anchor = char_at(&label, &area, &p);
                    (label, anchor, false)
                });
            }
            gdk::EventType::MotionNotify
                if event
                    .modifier_state()
                    .contains(gdk::ModifierType::BUTTON1_MASK) =>
            {
                let mut drag = drag.borrow_mut();
                let (Some((label, anchor, left)), Some(p)) = (drag.as_mut(), point) else {
                    return glib::Propagation::Proceed;
                };
                let labels = copy_labels(&area);
                if !*left {
                    let inside = shown_bounds(label, &area).is_some_and(|b| b.contains_point(&p));
                    if inside {
                        return glib::Propagation::Proceed;
                    }
                    *left = true;
                    // From here the span draws the selection, the label's own
                    // drag included.
                    label.select_region(0, 0);
                }
                let (Some(start), Some(caret)) = (
                    labels.iter().position(|l| l == label),
                    copy_near(&labels, &area, &p),
                ) else {
                    return glib::Propagation::Proceed;
                };
                held.borrow_mut().paint(&labels, (start, *anchor), caret);
                return glib::Propagation::Stop;
            }
            gdk::EventType::ButtonRelease => {
                let Some((_, _, true)) = drag.borrow_mut().take() else {
                    return glib::Propagation::Proceed;
                };
                let Some(text) = held.borrow().text() else {
                    return glib::Propagation::Proceed;
                };
                // Take focus (activating the window) so Ctrl+C reaches the
                // span, and offer it as the primary selection, as a label's.
                if let Some(window) = area.root().and_downcast::<gtk::Window>()
                    && !window.is_active()
                {
                    window.present();
                }
                area.grab_focus();
                area.primary_clipboard().set_text(&text);
            }
            _ => {}
        }
        glib::Propagation::Proceed
    });
    area.add_controller(events);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |keys, key, _, state| {
        let copy = state.contains(gdk::ModifierType::CONTROL_MASK)
            && matches!(key, gdk::Key::c | gdk::Key::C | gdk::Key::Insert);
        let text = span.borrow().text().filter(|_| copy);
        let (Some(area), Some(text)) = (keys.widget(), text) else {
            return glib::Propagation::Proceed;
        };
        area.clipboard().set_text(&text);
        glib::Propagation::Stop
    });
    area.add_controller(keys);
}

/// A selection drawn across labels: each label it covers, its index in
/// reading order, the character range covered, and the attributes the label had before.
#[derive(Default)]
struct Span(Vec<Covered>);

struct Covered {
    label: gtk::Label,
    index: usize,
    range: (i32, i32),
    original: Option<gtk::pango::AttrList>,
}

impl Span {
    /// Draw from `anchor` to `caret`, each a label's index in `labels` and a
    /// character in it, in place of what was drawn before.
    fn paint(
        &mut self,
        labels: &[gtk::Label],
        (start, anchor): (usize, i32),
        (end, caret): (usize, i32),
    ) {
        let (fill, ink) = labels.first().map_or_else(Default::default, |label| {
            let style = label.style_context();
            (
                style.lookup_color("copy_selection_bg"),
                style.lookup_color("copy_selection_fg"),
            )
        });
        for (index, label) in labels.iter().enumerate() {
            let len = label.text().chars().count() as i32;
            let forward = start <= end;
            let (a, b) = if index < start.min(end) || index > start.max(end) {
                (0, 0)
            } else if start == end {
                (anchor, caret)
            } else if index == start {
                (anchor, if forward { len } else { 0 })
            } else if index == end {
                (if forward { 0 } else { len }, caret)
            } else {
                (0, len)
            };
            let range = (a.min(b).clamp(0, len), a.max(b).clamp(0, len));
            let at = self.0.iter().position(|c| &c.label == label);
            if at.is_some_and(|at| self.0[at].range == range) {
                continue;
            }
            let original = match at {
                Some(at) => self.0.remove(at).original,
                None => label.attributes(),
            };
            if range.0 == range.1 {
                label.set_attributes(original.as_ref());
                continue;
            }
            let attrs = original.as_ref().and_then(|a| a.copy()).unwrap_or_default();
            let text = label.text();
            let byte = |c: i32| {
                text.char_indices()
                    .nth(c as usize)
                    .map_or(text.len(), |(i, _)| i) as u32
            };
            let channel = |v: f32| (v.clamp(0., 1.) * 65535.) as u16;
            let mut colors = Vec::new();
            if let Some(c) = fill {
                colors.push(gtk::pango::AttrColor::new_background(
                    channel(c.red()),
                    channel(c.green()),
                    channel(c.blue()),
                ));
            }
            if let Some(c) = ink {
                colors.push(gtk::pango::AttrColor::new_foreground(
                    channel(c.red()),
                    channel(c.green()),
                    channel(c.blue()),
                ));
            }
            for mut color in colors {
                color.set_start_index(byte(range.0));
                color.set_end_index(byte(range.1));
                attrs.insert(color);
            }
            label.set_attributes(Some(&attrs));
            self.0.push(Covered {
                label: label.clone(),
                index,
                range,
                original,
            });
        }
    }

    /// The selected copy, a line per label in reading order.
    fn text(&self) -> Option<String> {
        let mut parts: Vec<_> = self.0.iter().collect();
        parts.sort_by_key(|c| c.index);
        let text = parts
            .iter()
            .map(
                |Covered {
                     label,
                     range: (a, b),
                     ..
                 }| {
                    label
                        .text()
                        .chars()
                        .skip(*a as usize)
                        .take((b - a) as usize)
                        .collect::<String>()
                },
            )
            .collect::<Vec<_>>()
            .join("\n");
        (!text.trim().is_empty()).then_some(text)
    }

    /// Put back each label as it was.
    fn clear(&mut self) {
        for covered in self.0.drain(..) {
            covered.label.set_attributes(covered.original.as_ref());
        }
    }
}

/// The `selectable_copy` labels drawn in `area`, in reading order.
fn copy_labels(area: &gtk::Widget) -> Vec<gtk::Label> {
    fn walk(widget: &gtk::Widget, labels: &mut Vec<gtk::Label>) {
        let mut child = widget.first_child();
        while let Some(widget) = child {
            match widget.downcast_ref::<gtk::Label>() {
                Some(label) if label.is_selectable() && label.is_drawable() => {
                    labels.push(label.clone());
                }
                Some(_) => {}
                None => walk(&widget, labels),
            }
            child = widget.next_sibling();
        }
    }
    let mut labels = Vec::new();
    walk(area, &mut labels);
    labels
}

/// `label`'s bounds in `area`, cut to the scrollers that clip it.
fn shown_bounds(label: &gtk::Label, area: &gtk::Widget) -> Option<graphene::Rect> {
    let mut bounds = label.compute_bounds(area)?;
    let mut parent = label.parent();
    while let Some(widget) = parent.filter(|w| w != area) {
        if widget.is::<gtk::ScrolledWindow>() {
            bounds = bounds.intersection(&widget.compute_bounds(area)?)?;
        }
        parent = widget.parent();
    }
    Some(bounds)
}

/// The character in `label` nearest `point` (in `area`).
fn char_at(label: &gtk::Label, area: &gtk::Widget, point: &graphene::Point) -> i32 {
    let Some(p) = area.compute_point(label, point) else {
        return 0;
    };
    let (lx, ly) = label.layout_offsets();
    let layout = label.layout();
    let scale = gtk::pango::SCALE as f32;
    let (_, index, trailing) = layout.xy_to_index(
        ((p.x() - lx as f32) * scale) as i32,
        ((p.y() - ly as f32) * scale) as i32,
    );
    let text = layout.text();
    let before = text
        .get(..index.max(0) as usize)
        .map_or(0, |s| s.chars().count());
    (before as i32 + trailing).min(label.text().chars().count() as i32)
}

/// Where a drag at `point` reaches in `labels`: on a label's lines, its
/// character there (the nearest label when beside several); below copy, in
/// a gap or past a scroller's edge, the end of the label above; above all
/// copy, the first label's start.
fn copy_near(
    labels: &[gtk::Label],
    area: &gtk::Widget,
    point: &graphene::Point,
) -> Option<(usize, i32)> {
    let (mut on, mut above, mut first) = (
        None::<(f32, usize)>,
        None::<(f32, usize)>,
        None::<(f32, usize)>,
    );
    let (x, y) = (point.x(), point.y());
    for (index, label) in labels.iter().enumerate() {
        let Some(b) = shown_bounds(label, area) else {
            continue;
        };
        let (top, bottom) = (b.y(), b.y() + b.height());
        if (top..bottom).contains(&y) {
            let dx = (b.x() - x).max(x - b.x() - b.width()).max(0.);
            if on.is_none_or(|(d, _)| dx < d) {
                on = Some((dx, index));
            }
        } else if bottom <= y && above.is_none_or(|(b, _)| bottom >= b) {
            above = Some((bottom, index));
        }
        if first.is_none_or(|(t, _)| top < t) {
            first = Some((top, index));
        }
    }
    if let Some((_, index)) = on {
        Some((index, char_at(&labels[index], area, point)))
    } else if let Some((_, index)) = above {
        Some((index, labels[index].text().chars().count() as i32))
    } else {
        first.map(|(_, index)| (index, 0))
    }
}

/// Whether a press at `x`, `y` in `row` selected copy or landed on one of
/// its controls, which a whole-row click must leave alone.
fn row_press_taken(row: &gtk::Widget, x: f64, y: f64) -> bool {
    let mut widget = row.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(current) = widget {
        if &current == row {
            return false;
        }
        if let Some(label) = current.downcast_ref::<gtk::Label>() {
            if label.selection_bounds().is_some() {
                return true;
            }
        } else if current.is_focusable() {
            return true;
        }
        widget = current.parent();
    }
    false
}

thread_local! {
    /// CSS `1ch` at `--text-sm`: the width of "0" in the UI font.
    static CH: Cell<f32> = const { Cell::new(7.) };
    /// The open Preferences page, for looks that change outside it.
    static OPEN: RefCell<std::rc::Weak<Prefs>> = const { RefCell::new(std::rc::Weak::new()) };
}

/// Restyle an open Preferences window's token-drawn widgets for a look the
/// page did not pick (the desktop's light or dark for System).
pub fn restyle(tokens: Rc<Tokens>) {
    if let Some(prefs) = OPEN.with(|open| open.borrow().upgrade()) {
        prefs.restyle(tokens);
    }
}

/// A shortcut row's conflict marks: the red recorder (`.shortcut-conflict`),
/// its warning icon and the note under it.
struct ConflictMark {
    path: String,
    recorder: gtk::Button,
    icon: Icon,
    note: gtk::Label,
}

impl ConflictMark {
    fn show(&self, conflict: bool) {
        if conflict {
            self.recorder.add_css_class("shortcut-conflict");
        } else {
            self.recorder.remove_css_class("shortcut-conflict");
        }
        self.icon.set_visible(conflict);
        self.note.set_visible(conflict);
    }
}

/// Mark the shortcut recorders whose chord another app holds, by setting
/// path (`new_capture_shortcut`, `recording.video_shortcut`).
pub fn set_shortcut_conflicts(paths: Vec<String>) {
    if let Some(prefs) = OPEN.with(|open| open.borrow().upgrade()) {
        for mark in prefs.conflict_notes.borrow().iter() {
            mark.show(paths.contains(&mark.path));
        }
        prefs.conflicts.replace(paths);
    }
}

/// The resident app's update state changed: redraw an open Updates card.
pub fn refresh_updates() {
    updates::refresh_open();
}

/// Bring an open page's section into view (the tray's Check for Updates),
/// once a newly opened window has laid out.
pub fn show_section(section: &'static str) {
    let mut tries = 0;
    glib::timeout_add_local(Duration::from_millis(50), move || {
        tries += 1;
        let jump = OPEN.with(|open| open.borrow().upgrade()?.jump.borrow().clone());
        match jump {
            Some(jump) if jump(section) => glib::ControlFlow::Break,
            _ if tries >= 40 => glib::ControlFlow::Break,
            _ => glib::ControlFlow::Continue,
        }
    });
}

/// Shipping `requestedPreferenceTarget`: once an open page has laid out,
/// scroll the target's row to the centre under the Capture entry, focus its
/// switch and highlight the row for [`PREFERENCE_HIGHLIGHT`].
pub fn reveal(target: PreferenceTarget) {
    let mut tries = 0;
    glib::timeout_add_local(Duration::from_millis(50), move || {
        tries += 1;
        let reveal = OPEN.with(|open| open.borrow().upgrade()?.reveal.borrow().clone());
        match reveal {
            Some(reveal) if reveal(target) => glib::ControlFlow::Break,
            _ if tries >= 40 => glib::ControlFlow::Break,
            _ => glib::ControlFlow::Continue,
        }
    });
}

/// Measure `1ch` for [`capped`] once the stylesheet is installed.
pub(crate) fn measure_ch(tokens: &Tokens) {
    let layout = gtk::Label::new(None).create_pango_layout(Some("0"));
    let mut font = layout.context().font_description().unwrap_or_default();
    // Measured at 100× and scaled back: hinted metrics round each advance
    // to a whole pixel, and a rounded 8 px widens a 56ch cap by 20 px.
    let size = f64::from(tokens.number("text-sm")) * 100.;
    font.set_absolute_size(size * f64::from(gtk::pango::SCALE));
    layout.set_font_description(Some(&font));
    CH.set(layout.size().0 as f32 / gtk::pango::SCALE as f32 / 100.);
}

/// Shipping `max-width: {chars}ch` around wrapping copy. GTK's
/// `max-width-chars` measures with the default font, not the label's.
pub(crate) fn capped(label: &gtk::Label, chars: f32) -> MaxWidth {
    MaxWidth::new(label, (chars * CH.get()).round() as i32)
}

pub fn build(
    app: &gtk::Application,
    tokens: Rc<Tokens>,
    options: Options,
    open_history: impl Fn() + 'static,
) -> gtk::ApplicationWindow {
    let spec = captures_app::app_windows::PREFERENCES;
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title(spec.title)
        .default_width(spec.width as i32)
        .default_height(spec.height as i32)
        .build();
    window.add_css_class("captures");
    window.set_size_request(spec.min_width as i32, spec.min_height as i32);

    measure_ch(&tokens);
    let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
    let status = gtk::Box::new(gtk::Orientation::Horizontal, tokens.number("s-3") as i32);
    status.add_css_class("preferences-save-status");
    status.add_css_class("error");
    status.set_valign(gtk::Align::Center);
    status.set_visible(false);
    status.set_accessible_role(gtk::AccessibleRole::Status);
    let mark = label("!", "preferences-save-mark");
    mark.set_xalign(0.5);
    mark.set_size_request(13, 13);
    mark.set_valign(gtk::Align::Center);
    mark.set_accessible_role(gtk::AccessibleRole::Presentation);
    status.append(&mark);
    let status_label = label("", "preferences-save-text");
    status_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.append(&status_label);
    let prefs = Rc::new(Prefs {
        appearance: RefCell::new(
            if tokens.rgba("text").red() < 0.5 {
                "light"
            } else {
                "dark"
            }
            .into(),
        ),
        tokens: RefCell::new(tokens.clone()),
        settings: RefCell::new(settings),
        settings_file: options.settings_file,
        on_look: options.on_look,
        open_feedback: options.open_feedback,
        listeners: RefCell::default(),
        switches: RefCell::default(),
        swatches: RefCell::default(),
        choices: RefCell::default(),
        status,
        status_label,
        updates: RefCell::default(),
        jump: RefCell::default(),
        reveal: RefCell::default(),
        rows: RefCell::default(),
        conflict_notes: RefCell::default(),
        conflicts: RefCell::default(),
        chooser: RefCell::default(),
        deferred_updates: RefCell::default(),
        deferred_timer: RefCell::default(),
    });
    OPEN.with(|open| *open.borrow_mut() = Rc::downgrade(&prefs));
    {
        let weak = Rc::downgrade(&prefs);
        window.connect_close_request(move |_| {
            if let Some(prefs) = weak.upgrade() {
                prefs.flush_deferred();
            }
            glib::Propagation::Proceed
        });
    }

    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    // Shipping's `@media (max-width: 720px)` layout, applied after allocation.
    let compact_now: Rc<Cell<Option<bool>>> = Rc::default();
    let root_for_realize = root.clone();
    let watch = WidthWatch::new(&root, {
        let (root, compact_now) = (root.clone(), compact_now.clone());
        move |width| {
            let compact = captures_app::app_windows::compact(width as f32);
            if compact_now.replace(Some(compact)) != Some(compact) {
                let root = root.clone();
                glib::idle_add_local_once(move || apply_compact(root.upcast_ref(), compact));
            }
        }
    });
    window.set_child(Some(&watch));
    window.connect_realize(|w| crate::capture_bar::point_at_buttons(w.upcast_ref()));
    // Also decide from the requested width before layout: the wide layout's
    // minimum (nav plus page) would otherwise hold a narrow window wider.
    let from_default = move |window: &gtk::ApplicationWindow| {
        let compact = captures_app::app_windows::compact(window.default_width() as f32);
        if compact_now.replace(Some(compact)) != Some(compact) {
            apply_compact(root_for_realize.upcast_ref(), compact);
        }
    };
    let from_default = Rc::new(from_default);
    window.connect_realize({
        let from_default = from_default.clone();
        move |window| from_default(window)
    });
    window.connect_default_width_notify(move |window| from_default(window));

    // `.preferences-nav`: brand, then the section list.
    let nav = gtk::Box::new(gtk::Orientation::Vertical, tokens.number("s-6") as i32);
    nav.set_widget_name("preferences-nav");
    nav.add_css_class("preferences-nav");
    nav.set_size_request(196, -1);
    let brand = gtk::Box::new(gtk::Orientation::Horizontal, tokens.number("s-4") as i32);
    brand.add_css_class("preferences-nav-brand");
    let mark = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    mark.add_css_class("brand-mark");
    mark.set_valign(gtk::Align::Center);
    let glyph = Icon::new("capture", 16);
    glyph.set_halign(gtk::Align::Center);
    glyph.set_valign(gtk::Align::Center);
    glyph.set_size_request(26, 26);
    mark.append(&glyph);
    brand.append(&mark);
    brand.append(&label("Captures", "brand-title"));
    nav.append(&brand);
    let list = gtk::Box::new(gtk::Orientation::Vertical, 1);
    list.update_property(&[gtk::accessible::Property::Label("Preferences sections")]);
    nav.append(&list);
    root.append(&nav);

    // `.preferences-body`: header over the scrolling cards.
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.add_css_class("preferences-body");
    body.set_hexpand(true);
    // `.preferences-header`: title and autosave note, then the History action
    // and the save status.
    // Find opens as a second row (`.preferences-find { grid-column: 1 / -1 }`).
    let header = gtk::Box::new(gtk::Orientation::Vertical, 0);
    header.add_css_class("preferences-header");
    let header_inner = gtk::Box::new(gtk::Orientation::Vertical, tokens.number("s-6") as i32);
    header_inner.add_css_class("preferences-header-inner");
    let top = gtk::Box::new(gtk::Orientation::Horizontal, tokens.number("s-6") as i32);
    header_inner.append(&top);
    let heading = gtk::Box::new(gtk::Orientation::Vertical, 0);
    heading.set_hexpand(true);
    heading.set_valign(gtk::Align::Center);
    heading.append(&label(preferences::TITLE, "header-title"));
    heading.append(&label(preferences::SUBTITLE, "header-description"));
    top.append(&heading);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, tokens.number("s-4") as i32);
    actions.set_valign(gtk::Align::Center);
    let history = gtk::Button::with_label(preferences::HISTORY_ACTION);
    history.add_css_class("preferences-history-button");
    history.set_valign(gtk::Align::Center);
    history.connect_clicked(move |_| open_history());
    actions.append(&history);
    actions.append(&prefs.status);
    top.append(&actions);
    header.append(&MaxWidth::centered(&header_inner, 720));
    body.append(&header);

    let sections = gtk::Box::new(gtk::Orientation::Vertical, tokens.number("s-6") as i32);
    sections.add_css_class("preferences-sections");
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&MaxWidth::centered(&sections, 720))
        .build();
    body.append(&scroller);
    root.append(&body);
    let find = find::build(&window, &sections, &scroller, tokens.number("s-3") as i32);
    header_inner.append(&find.bar);

    let margin = tokens.number("s-6");
    let general = card(&tokens, 0, None);
    add(&general, &login_item_row(&prefs, options.history_root));
    let cards = Rc::new(vec![
        ("general", general),
        ("appearance", appearance_card(&prefs)),
        ("capture", capture_card(&prefs, &window)),
        ("shortcuts", shortcuts_card(&prefs)),
        ("recording", recording_card(&prefs)),
        ("gif", gif_card(&prefs)),
        ("updates", updates_card(&prefs)),
        ("about", about_card(&prefs)),
    ]);
    for (_, card) in cards.iter() {
        sections.append(card);
    }
    selectable_copy(&header_inner);
    selectable_copy(&sections);
    copy_selection(&root);

    // Shipping scrolls the card to `scroll-margin-top: var(--s-6)`.
    let jump: Jump = {
        let (cards, scroller) = (cards.clone(), scroller.clone());
        Rc::new(move |section: &str| {
            let Some((_, card)) = cards.iter().find(|(id, _)| *id == section) else {
                return false;
            };
            let Some(bounds) = card.compute_bounds(&content(&scroller)) else {
                return false;
            };
            if card.height() == 0 {
                return false;
            }
            let adjustment = scroller.vadjustment();
            adjustment.set_value(f64::from(bounds.y()) - f64::from(margin));
            true
        })
    };
    *prefs.jump.borrow_mut() = Some(jump.clone());
    // Tauri a18afc62: a section chosen from the sidebar stays highlighted
    // through the scroll it starts, and until the user scrolls or presses a
    // key, since the last sections cannot reach the top.
    let pinned = Rc::new(Cell::new(false));
    let highlight = {
        let list = list.clone();
        move |active: usize| {
            let mut child = list.first_child();
            let mut index = 0;
            while let Some(widget) = child {
                if index == active {
                    widget.add_css_class("active");
                } else {
                    widget.remove_css_class("active");
                }
                index += 1;
                child = widget.next_sibling();
            }
        }
    };
    for (index, section) in SECTIONS.iter().enumerate() {
        let button = gtk::Button::with_label(section.title);
        button.add_css_class("nav-item");
        if let Some(child) = button.child().and_downcast::<gtk::Label>() {
            child.set_xalign(0.);
        }
        if index == 0 {
            button.add_css_class("active");
        }
        button.update_property(&[gtk::accessible::Property::Label(section.title)]);
        let (jump, pinned, highlight) = (jump.clone(), pinned.clone(), highlight.clone());
        button.connect_clicked(move |_| {
            pinned.set(true);
            highlight(index);
            jump(section.id);
        });
        list.append(&button);
    }
    let (reveal_pinned, reveal_highlight) = (pinned.clone(), highlight.clone());
    // The section whose card has passed the reading line is the active entry.
    let follow = {
        let (scroller, cards, pinned) = (scroller.clone(), cards.clone(), pinned.clone());
        move || {
            if pinned.get() {
                return;
            }
            let content = content(&scroller);
            let adjustment = scroller.vadjustment();
            // Cards in shipping order, as (section index, top).
            let shown: Vec<(usize, f32)> = SECTIONS
                .iter()
                .enumerate()
                .filter_map(|(index, section)| {
                    let (_, card) = cards.iter().find(|(id, _)| *id == section.id)?;
                    Some((index, card.compute_bounds(&content)?.y()))
                })
                .collect();
            let tops: Vec<f32> = shown.iter().map(|(_, top)| *top).collect();
            let page = adjustment.page_size() as f32;
            let line = preferences::reading_line(
                adjustment.value() as f32,
                (adjustment.upper() - adjustment.page_size()) as f32,
                page,
            );
            highlight(shown[preferences::visible_section(&tops, line, false)].0);
        }
    };
    // Shipping unpins on pointerdown in the page, wheel, touch and keys.
    let unpin = |pinned: &Rc<Cell<bool>>| {
        let pinned = pinned.clone();
        move || pinned.set(false)
    };
    let press = gtk::GestureClick::new();
    press.set_button(0);
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    let f = unpin(&pinned);
    press.connect_pressed(move |_, _, _, _| f());
    scroller.add_controller(press);
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
    wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
    let f = unpin(&pinned);
    wheel.connect_scroll_begin(move |_| f());
    let f = unpin(&pinned);
    wheel.connect_scroll(move |_, _, _| {
        f();
        glib::Propagation::Proceed
    });
    scroller.add_controller(wheel);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let f = unpin(&pinned);
    keys.connect_key_pressed(move |_, _, _, _| {
        f();
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    let reveal: Reveal = {
        let (prefs, find, window) = (Rc::downgrade(&prefs), find.clone(), window.downgrade());
        let (pinned, highlight) = (reveal_pinned, reveal_highlight);
        let capture = SECTIONS
            .iter()
            .position(|section| section.id == "capture")
            .expect("a Capture section");
        let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        Rc::new(move |target: PreferenceTarget| {
            let Some(prefs) = prefs.upgrade() else {
                return false;
            };
            let rows = prefs.rows.borrow();
            let Some((_, row, switch)) = rows
                .iter()
                .find(|(path, _, _)| *path == target.setting_key())
            else {
                return false;
            };
            if row.height() == 0 {
                return false;
            }
            pinned.set(true);
            highlight(capture);
            find.scroll_to(row.upcast_ref());
            // `focus({ preventScroll: true })` after a pointer click: no ring.
            switch.grab_focus();
            if let Some(window) = window.upgrade() {
                window.set_focus_visible(false);
            }
            for (_, other, _) in rows.iter() {
                if other != row {
                    other.remove_css_class(TARGET_HIGHLIGHT);
                }
            }
            row.add_css_class(TARGET_HIGHLIGHT);
            // A newer link restarts the timer; the highlight then drops at once.
            if let Some(source) = timer.borrow_mut().take() {
                source.remove();
            }
            let (row, fired) = (row.clone(), timer.clone());
            *timer.borrow_mut() = Some(glib::timeout_add_local_once(
                PREFERENCE_HIGHLIGHT,
                move || {
                    fired.borrow_mut().take();
                    row.remove_css_class(TARGET_HIGHLIGHT);
                },
            ));
            true
        })
    };
    *prefs.reveal.borrow_mut() = Some(reveal);
    scroller
        .vadjustment()
        .connect_value_changed(move |_| follow());
    if let Some(query) = options.find {
        find.open_with(&query);
    }
    // The window owns the page state until it closes; controls hold weak refs.
    let keep = RefCell::new(Some((prefs, find)));
    window.connect_close_request(move |_| {
        if let Some((prefs, _)) = keep.borrow_mut().take() {
            prefs.jump.borrow_mut().take();
            prefs.reveal.borrow_mut().take();
        }
        glib::Propagation::Proceed
    });
    window
}

/// Shipping's compact rules (`windows.css`, `@media (max-width: 720px)`):
/// the nav hides, inline rows stack with stretched controls (the corner
/// picker stays at the end), three-select grids and accent chips use two
/// columns, and segmented controls share the track equally. Switch,
/// shortcut and utility rows are not inline rows, so they never stack.
fn apply_compact(widget: &gtk::Widget, compact: bool) {
    if widget.widget_name() == "preferences-nav" {
        widget.set_visible(!compact);
        return;
    }
    if widget.has_css_class("setting-row-inline")
        && let Some(row) = widget.downcast_ref::<gtk::Box>()
    {
        row.set_orientation(if compact {
            gtk::Orientation::Vertical
        } else {
            gtk::Orientation::Horizontal
        });
        // `gap: var(--s-4) var(--s-6)`.
        row.set_spacing(if compact { 8 } else { 24 });
        if let Some(control) = row.last_child() {
            control.set_halign(if compact && !control.has_css_class("keep-end") {
                gtk::Align::Fill
            } else {
                gtk::Align::End
            });
        }
    }
    if widget.has_css_class("ui-segmented")
        && let Some(segments) = widget.downcast_ref::<gtk::Box>()
    {
        segments.set_homogeneous(compact);
    }
    let columns = if widget.has_css_class("setting-grid-three") {
        Some(if compact { 2 } else { 3 })
    } else if widget.has_css_class("theme-options") {
        Some(preferences::theme_columns(compact))
    } else {
        None
    };
    if let (Some(columns), Some(grid)) = (columns, widget.downcast_ref::<gtk::Grid>()) {
        let mut children = Vec::new();
        let mut child = grid.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            children.push(widget);
        }
        for (index, child) in children.iter().enumerate() {
            grid.remove(child);
            grid.attach(
                child,
                (index % columns) as i32,
                (index / columns) as i32,
                1,
                1,
            );
        }
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        apply_compact(&widget, compact);
        child = widget.next_sibling();
    }
}

/// The scrolled page inside the viewport, whose coordinates do not move
/// with the scroll offset.
fn content(scroller: &gtk::ScrolledWindow) -> gtk::Widget {
    let viewport = scroller.child().expect("viewport");
    viewport.first_child().unwrap_or(viewport)
}

/// `.settings-card` with its `.settings-card-header`.
fn card(tokens: &Tokens, section: usize, detail: Option<&str>) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, tokens.number("s-5") as i32);
    card.add_css_class("settings-card");
    let header = gtk::Box::new(gtk::Orientation::Vertical, tokens.number("s-2") as i32);
    header.add_css_class("settings-card-header");
    header.append(&label(SECTIONS[section].title, "card-title"));
    header.append(&capped(
        &description(
            detail.unwrap_or(SECTIONS[section].description),
            "card-description",
        ),
        52.,
    ));
    card.append(&header);
    card.update_property(&[gtk::accessible::Property::Label(SECTIONS[section].title)]);
    card
}

/// Append a card row: shipping `.settings-card > * + *` draws a rule above
/// every row except the one right under the header.
fn add(card: &gtk::Box, row: &impl IsA<gtk::Widget>) {
    let row = row.as_ref();
    row.add_css_class("setting-row");
    if card.first_child() == card.last_child() {
        row.add_css_class("first");
    }
    card.append(row);
}

/// `.setting-copy`: title over an optional description.
/// `cap` applies shipping's 52ch measure (`.setting-copy small`); switch
/// rows (`.check-row small`) run the full width.
fn copy(title: &str, detail: &str, cap: bool) -> (gtk::Box, gtk::Label) {
    let copy = gtk::Box::new(gtk::Orientation::Vertical, 3);
    copy.add_css_class("setting-copy");
    copy.set_hexpand(true);
    copy.set_valign(gtk::Align::Center);
    copy.append(&label(title, "setting-title"));
    let detail_label = description(detail, "setting-description");
    detail_label.set_visible(!detail.is_empty());
    if cap {
        // The wrapper follows the description, so a hidden one adds no gap.
        let capped = capped(&detail_label, 52.);
        detail_label
            .bind_property("visible", &capped, "visible")
            .sync_create()
            .build();
        copy.append(&capped);
    } else {
        copy.append(&detail_label);
    }
    (copy, detail_label)
}

/// `.setting-row-inline`: copy on the left, the control on the right.
fn inline_row(title: &str, detail: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    // `.setting-row` column gap: `var(--s-6)`.
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    row.add_css_class("setting-row-inline");
    row.append(&copy(title, detail, true).0);
    let control = control.as_ref();
    control.add_css_class("setting-control");
    control.set_valign(gtk::Align::Center);
    control.set_halign(gtk::Align::End);
    row.append(control);
    row
}

/// `.setting-row-stack`: the title over a full-width control.
fn stack_row(title: &str, detail: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    // `.setting-row` row gap: `var(--s-4)`.
    let row = gtk::Box::new(gtk::Orientation::Vertical, 8);
    row.append(&copy(title, detail, true).0);
    row.append(control);
    row
}

/// `.check-row.switch-row`: copy on the left, the switch on the right, and the
/// whole row toggles.
fn switch_row(
    tokens: &Rc<Tokens>,
    title: &str,
    detail: &str,
    on: bool,
) -> (gtk::Box, TokenSwitch, gtk::Label) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, tokens.number("s-6") as i32);
    let (copy, detail_label) = copy(title, detail, false);
    row.append(&copy);
    let switch = TokenSwitch::new(tokens.clone(), on);
    switch.update_property(&[
        gtk::accessible::Property::Label(title),
        gtk::accessible::Property::Description(detail),
    ]);
    row.append(&switch);
    // A plain click anywhere on the row toggles; the switch toggles itself,
    // and a drag that selects the row's copy does not. Capture, because
    // the selectable copy claims its own press.
    let click = gtk::GestureClick::new();
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let target = switch.clone();
    click.connect_released(move |gesture, _, x, y| {
        if gesture
            .widget()
            .is_none_or(|row| row_press_taken(&row, x, y))
        {
            return;
        }
        gesture.set_state(gtk::EventSequenceState::Claimed);
        target.activate_toggle();
        target.grab_focus();
    });
    row.add_controller(click);
    row.set_cursor_from_name(Some("pointer"));
    (row, switch, detail_label)
}

/// A switch row bound to a boolean setting.
fn setting_switch(
    prefs: &Rc<Prefs>,
    card: &gtk::Box,
    path: &'static str,
    detail: &str,
) -> (gtk::Box, TokenSwitch, gtk::Label) {
    let copy = preferences::row(path);
    let on = prefs.get(path).as_bool().unwrap_or_default();
    let detail = if detail.is_empty() {
        copy.description
    } else {
        detail
    };
    let (row, switch, detail_label) = switch_row(&prefs.tokens.borrow(), copy.title, detail, on);
    let weak = Rc::downgrade(prefs);
    switch.connect_toggled(move |on| {
        if let Some(prefs) = weak.upgrade() {
            prefs.set(path, Value::Bool(on));
        }
    });
    let shown = switch.downgrade();
    prefs.listen(move |settings| {
        let on = setting(settings, path).as_bool().unwrap_or_default();
        if let Some(switch) = shown.upgrade().filter(|switch| switch.is_on() != on) {
            switch.activate_toggle_quietly(on);
        }
    });
    prefs.switches.borrow_mut().push(switch.clone());
    prefs
        .rows
        .borrow_mut()
        .push((path, row.clone(), switch.clone()));
    add(card, &row);
    (row, switch, detail_label)
}

/// A shipping `CustomSelect` bound to a setting. Numeric settings store the
/// chosen option as a number; `off` stores null (Default microphone).
fn select(prefs: &Rc<Prefs>, path: &'static str, options: Vec<(String, String)>) -> Rc<Choice> {
    let choice_value = |value: Value| match value {
        Value::Null => "off".into(),
        Value::String(value) => value,
        other => other.to_string(),
    };
    let current = choice_value(prefs.get(path));
    let numeric = prefs.get(path).is_number();
    let weak = Rc::downgrade(prefs);
    let choice = Choice::new(
        None,
        preferences::select_accessibility_label(path),
        false,
        move |value| {
            let Some(prefs) = weak.upgrade() else { return };
            let value = if numeric {
                value.parse::<u64>().map_or(Value::Null, Value::from)
            } else if value == "off" {
                Value::Null
            } else {
                Value::String(value)
            };
            prefs.set(path, value);
        },
    );
    choice.set_options(options);
    choice.set(&current);
    let shown = Rc::downgrade(&choice);
    prefs.listen(move |settings| {
        if let Some(choice) = shown.upgrade() {
            choice.set(&choice_value(setting(settings, path)));
        }
    });
    prefs.choices.borrow_mut().push(choice.clone());
    choice
}

fn options<T: ToString>(
    values: impl IntoIterator<Item = T>,
    label: impl Fn(&T) -> String,
) -> Vec<(String, String)> {
    values
        .into_iter()
        .map(|value| (value.to_string(), label(&value)))
        .collect()
}

fn pairs(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(id, name)| ((*id).to_owned(), (*name).to_owned()))
        .collect()
}

/// An inline select row (`minmax(160px, max-content)` control).
fn select_row(
    prefs: &Rc<Prefs>,
    card: &gtk::Box,
    path: &'static str,
    options: Vec<(String, String)>,
) {
    let choice = select(prefs, path, options);
    choice.root.set_size_request(160, -1);
    let copy = preferences::row(path);
    add(
        card,
        &inline_row(copy.title, copy.description, &choice.root),
    );
}

/// `.setting-grid`: stacked selects in equal columns.
fn select_grid(
    prefs: &Rc<Prefs>,
    card: &gtk::Box,
    fields: Vec<(&'static str, Vec<(String, String)>)>,
) {
    let grid = gtk::Grid::new();
    grid.add_css_class("setting-grid");
    // `.setting-grid-three` drops to two columns in a compact window.
    if fields.len() == 3 {
        grid.add_css_class("setting-grid-three");
    }
    grid.set_column_homogeneous(true);
    // `.setting-grid { gap: var(--s-5) }`.
    let gap = prefs.tokens.borrow().number("s-5") as u32;
    grid.set_column_spacing(gap);
    grid.set_row_spacing(gap);
    let columns = fields.len() as i32;
    for (index, (path, options)) in fields.into_iter().enumerate() {
        let choice = select(prefs, path, options);
        let field = stack_row(preferences::row(path).title, "", &choice.root);
        // `.setting-grid .setting-row { gap: var(--s-3) }`.
        field.set_spacing(prefs.tokens.borrow().number("s-3") as i32);
        grid.attach(&field, index as i32 % columns, index as i32 / columns, 1, 1);
    }
    add(card, &grid);
}

/// `.settings-utility-row`: title and body, then an action button.
fn utility_row(title: &str, body: &str, action: &str) -> (gtk::Box, gtk::Button) {
    // A label child, not `with_label`: GTK 4.14 names a label-mode button
    // after its text and drops the accessible label, so both rows read "Open".
    let button = gtk::Button::new();
    button.set_child(Some(&gtk::Label::new(Some(action))));
    button.add_css_class("ui-btn");
    button.update_property(&[gtk::accessible::Property::Label(&format!(
        "{action}: {title}"
    ))]);
    // Shipping's utility rows are their own grid and never stack.
    let row = inline_row(title, body, &button);
    row.remove_css_class("setting-row-inline");
    row.add_css_class("settings-utility-row");
    (row, button)
}

/// A button with a construct-time accessible role (radio choices).
pub(crate) fn role_button(role: gtk::AccessibleRole) -> gtk::Button {
    glib::Object::builder::<gtk::Button>()
        .property("accessible-role", role)
        .build()
}

pub(crate) fn checked(widget: &impl IsA<gtk::Widget>, on: bool) {
    let widget = widget.as_ref();
    if on {
        widget.add_css_class("active");
    } else {
        widget.remove_css_class("active");
    }
    widget.update_state(&[gtk::accessible::State::Checked(if on {
        gtk::AccessibleTristate::True
    } else {
        gtk::AccessibleTristate::False
    })]);
}

fn theme_id(settings: &AppSettings) -> String {
    serde_json::to_value(settings.theme)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "mustard".into())
}

fn appearance_id(settings: &AppSettings) -> String {
    serde_json::to_value(settings.appearance)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "system".into())
}

fn rgba(hex: &str) -> Option<gdk::RGBA> {
    gdk::RGBA::parse(hex).ok()
}

/// Appearance: the Interface theme segments, the accent chips and, for
/// Custom, the colour editor.
fn appearance_card(prefs: &Rc<Prefs>) -> gtk::Box {
    let tokens = prefs.tokens.borrow().clone();
    let card = card(&tokens, 1, None);

    // `.ui-segmented.appearance-switch`.
    let segments = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    segments.add_css_class("ui-segmented");
    segments.set_accessible_role(gtk::AccessibleRole::Group);
    segments.update_property(&[gtk::accessible::Property::Label(
        preferences::row("appearance").title,
    )]);
    let current = appearance_id(&prefs.settings.borrow());
    let mut buttons = Vec::new();
    for (id, name) in preferences::APPEARANCE_MODES {
        let button = gtk::Button::with_label(name);
        button.add_css_class("segment");
        pressed(&button, current == id);
        let weak = Rc::downgrade(prefs);
        button.connect_clicked(move |_| {
            if let Some(prefs) = weak.upgrade() {
                prefs.set("appearance", Value::String(id.into()));
            }
        });
        segments.append(&button);
        buttons.push((id, button));
    }
    prefs.listen(move |settings| {
        let current = appearance_id(settings);
        for (id, button) in &buttons {
            pressed(button, current == *id);
        }
    });
    let row = preferences::row("appearance");
    add(&card, &inline_row(row.title, row.description, &segments));

    // `.theme-options`: a radio group of chips, five per row.
    let grid = glib::Object::builder::<gtk::Grid>()
        .property("accessible-role", gtk::AccessibleRole::RadioGroup)
        .build();
    grid.add_css_class("theme-options");
    grid.set_column_homogeneous(true);
    grid.set_column_spacing(tokens.number("s-2") as u32);
    grid.set_row_spacing(tokens.number("s-2") as u32);
    grid.update_property(&[gtk::accessible::Property::Label(
        preferences::row("theme").title,
    )]);
    let current = theme_id(&prefs.settings.borrow());
    let mut chips = Vec::new();
    let columns = preferences::theme_columns(false);
    for (index, theme) in preferences::THEMES.iter().enumerate() {
        let button = role_button(gtk::AccessibleRole::Radio);
        button.add_css_class("theme-option");
        button.set_tooltip_text(Some(theme.description));
        button.update_property(&[gtk::accessible::Property::Label(
            &preferences::theme_accessibility_label(theme),
        )]);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, tokens.number("s-3") as i32);
        let swatch = theme_swatch(prefs, theme.id);
        content.append(&swatch);
        let name = label(theme.name, "theme-option-name");
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        content.append(&name);
        let check = label("✓", "theme-option-check");
        check.set_size_request(10, -1);
        content.append(&check);
        button.set_child(Some(&content));
        checked(&button, current == theme.id);
        let (weak, id) = (Rc::downgrade(prefs), theme.id);
        button.connect_clicked(move |_| {
            if let Some(prefs) = weak.upgrade() {
                prefs.set("theme", Value::String(id.into()));
            }
        });
        grid.attach(
            &button,
            (index % columns) as i32,
            (index / columns) as i32,
            1,
            1,
        );
        chips.push((theme.id, button));
    }
    let row = preferences::row("theme");
    add(&card, &stack_row(row.title, row.description, &grid));

    let editor = custom_theme_editor(prefs);
    editor.set_visible(current == "custom");
    // Not a separated row: shipping nests the editor under the chips.
    card.append(&editor);
    prefs.listen(move |settings| {
        let current = theme_id(settings);
        for (id, button) in &chips {
            checked(button, current == *id);
        }
        editor.set_visible(current == "custom");
    });
    card
}

/// `.theme-option-preview`: the accent with the signal hue as a corner
/// wedge, or Custom's rainbow.
fn theme_swatch(prefs: &Rc<Prefs>, id: &'static str) -> SnapshotArea {
    let weak = Rc::downgrade(prefs);
    let swatch = SnapshotArea::new(move |snapshot, w, h| {
        let Some(prefs) = weak.upgrade() else { return };
        let cr = snapshot.append_cairo(&graphene::Rect::new(0., 0., w, h));
        let (w, h) = (f64::from(w), f64::from(h));
        let radius = w.min(h) / 2.;
        rounded(&cr, 0., 0., w, h, radius);
        cr.clip();
        if id == "custom" {
            // 120deg: towards the lower right.
            let gradient = gtk::cairo::LinearGradient::new(0., h * 0.2, w, h * 0.8);
            for (stop, [r, g, b]) in [
                (0., [1., 0.282, 0.392]),
                (0.18, [1., 0.6, 0.24]),
                (0.34, [0.957, 0.902, 0.306]),
                (0.5, [0.31, 0.875, 0.533]),
                (0.66, [0.282, 0.808, 0.937]),
                (0.84, [0.722, 0.337, 0.957]),
                (1., [1., 0.32, 0.68]),
            ] {
                gradient.add_color_stop_rgb(stop, r, g, b);
            }
            let _ = cr.set_source(&gradient);
            let _ = cr.paint();
        } else {
            let tokens = Tokens::shared(&prefs.appearance.borrow(), id);
            let fill = |name: &str| {
                let c = tokens.rgba(name);
                cr.set_source_rgba(
                    f64::from(c.red()),
                    f64::from(c.green()),
                    f64::from(c.blue()),
                    f64::from(c.alpha()),
                );
            };
            fill("theme-accent");
            let _ = cr.paint();
            fill("theme-signal");
            cr.move_to(w, 0.);
            cr.line_to(w, h);
            cr.line_to(w / 2., h);
            cr.close_path();
            let _ = cr.fill();
        }
        rounded(&cr, 0.5, 0.5, w - 1., h - 1., radius - 0.5);
        cr.set_source_rgba(0., 0., 0., 0.16);
        cr.set_line_width(1.);
        let _ = cr.stroke();
    });
    swatch.set_size_request(18, 18);
    swatch.set_valign(gtk::Align::Center);
    prefs.swatches.borrow_mut().push(swatch.clone());
    swatch
}

fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.);
    cr.arc(x + w - r, y + h - r, r, 0., FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

/// Shipping `.custom-theme-editor`: Accent and Recording signal, each an RGB
/// picker plus a hex field, and Reset colors.
fn custom_theme_editor(prefs: &Rc<Prefs>) -> gtk::Box {
    let copy = &preferences::CUSTOM_THEME;
    let editor = gtk::Box::new(gtk::Orientation::Vertical, 20);
    editor.add_css_class("custom-theme-editor");
    editor.set_accessible_role(gtk::AccessibleRole::Group);
    editor.update_property(&[gtk::accessible::Property::Label("Custom theme colors")]);
    let heading = gtk::Box::new(gtk::Orientation::Horizontal, 24);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 3);
    text.set_hexpand(true);
    text.append(&label(copy.title, "setting-title"));
    text.append(&capped(
        &description(copy.description, "setting-description"),
        44.,
    ));
    heading.append(&text);
    let reset = gtk::Button::with_label(copy.reset);
    reset.add_css_class("ui-btn");
    reset.set_valign(gtk::Align::Start);
    let weak = Rc::downgrade(prefs);
    reset.connect_clicked(move |_| {
        if let Some(prefs) = weak.upgrade() {
            let defaults = captures_settings::CustomThemeSettings::default();
            prefs.set(
                "custom_theme",
                serde_json::to_value(defaults).unwrap_or_default(),
            );
        }
    });
    heading.append(&reset);
    editor.append(&heading);

    let fields = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    fields.set_homogeneous(true);
    for (key, name, detail) in copy.fields {
        let path: &'static str = if key == "accent" {
            "custom_theme.accent"
        } else {
            "custom_theme.signal"
        };
        let field = gtk::Box::new(gtk::Orientation::Vertical, 0);
        field.add_css_class("custom-theme-field");
        field.set_valign(gtk::Align::Start);
        field.append(&label(name, "custom-theme-label"));
        let control = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        control.add_css_class("custom-theme-color-control");
        let value = prefs.get(path).as_str().unwrap_or_default().to_uppercase();
        let entry = gtk::Entry::new();
        entry.add_css_class("custom-theme-hex");
        entry.set_hexpand(true);
        entry.set_max_length(7);
        entry.set_text(&value);
        entry.update_property(&[gtk::accessible::Property::Label(&format!(
            "{name} hex value"
        ))]);
        let picker = gtk::Button::new();
        picker.add_css_class("custom-theme-picker");
        picker.update_property(&[gtk::accessible::Property::Label(&format!(
            "{name} color picker"
        ))]);
        let sample = {
            let entry = entry.downgrade();
            SnapshotArea::new(move |snapshot, w, h| {
                if let Some(entry) = entry.upgrade()
                    && let Some(color) = rgba(entry.text().as_str())
                {
                    let rect = graphene::Rect::new(0., 0., w, h);
                    let rounded = gtk::gsk::RoundedRect::from_rect(rect, 3.);
                    snapshot.push_rounded_clip(&rounded);
                    snapshot.append_color(&color, &rect);
                    snapshot.pop();
                }
            })
        };
        // `input[type=color]`: 36 × 32 with a 3 px inset swatch.
        sample.set_size_request(28, 24);
        picker.set_valign(gtk::Align::Center);
        picker.set_child(Some(&sample));
        control.append(&picker);
        control.append(&entry);
        field.append(&control);
        let help = description(detail, "custom-theme-help");
        field.append(&help);
        fields.append(&field);

        let weak = Rc::downgrade(prefs);
        let redraw = sample.downgrade();
        entry.connect_changed(move |entry| {
            if let Some(redraw) = redraw.upgrade() {
                redraw.queue_draw();
            }
            let Some(prefs) = weak.upgrade() else { return };
            if let Ok(hex) = captures_settings::theme::normalize_hex_color(entry.text().as_str()) {
                prefs.set_debounced(path, Value::String(hex));
            }
        });
        let target = entry.clone();
        prefs.listen(move |settings| {
            let hex = if key == "accent" {
                &settings.custom_theme.accent
            } else {
                &settings.custom_theme.signal
            };
            let shown = captures_settings::theme::normalize_hex_color(target.text().as_str());
            if shown.as_deref().ok() != Some(hex.as_str()) && !target.has_focus() {
                target.set_text(&hex.to_uppercase());
            }
        });
        let entry = entry.downgrade();
        let weak = Rc::downgrade(prefs);
        picker.connect_clicked(move |picker| {
            let (Some(prefs), Some(entry)) = (weak.upgrade(), entry.upgrade()) else {
                return;
            };
            let tokens = crate::tokens::LiveTokens::new(prefs.tokens.borrow().clone());
            let target = entry.downgrade();
            // Theme colors stay opaque: no opacity track.
            crate::editor::color_picker::open(
                picker,
                &tokens,
                name,
                entry.text().as_str(),
                false,
                move |hex| {
                    if let Some(entry) = target.upgrade() {
                        entry.set_text(&hex.to_uppercase());
                    }
                },
            );
        });
    }
    editor.append(&fields);
    editor
}

/// Capture: the save folder, switches, the preview corner and the
/// screenshot selects.
fn capture_card(prefs: &Rc<Prefs>, window: &gtk::ApplicationWindow) -> gtk::Box {
    let tokens = prefs.tokens.borrow().clone();
    let card = card(&tokens, 2, None);

    // `.directory-input`: the path field and Choose….
    let field = gtk::Box::new(gtk::Orientation::Horizontal, tokens.number("s-4") as i32);
    field.add_css_class("directory-input");
    let entry = gtk::Entry::new();
    entry.add_css_class("directory-entry");
    entry.set_hexpand(true);
    entry.set_text(prefs.get("output_directory").as_str().unwrap_or_default());
    let title = preferences::row("output_directory").title;
    entry.update_property(&[gtk::accessible::Property::Label(title)]);
    // Like shipping, an empty path is not saved: it would save as the default
    // folder mid-retype. Leaving the field shows the stored folder again.
    let weak = Rc::downgrade(prefs);
    entry.connect_changed(move |entry| {
        if let Some(prefs) = weak.upgrade()
            && !entry.text().trim().is_empty()
        {
            prefs.set("output_directory", Value::String(entry.text().into()));
        }
    });
    let focus = gtk::EventControllerFocus::new();
    let (weak, shown) = (Rc::downgrade(prefs), entry.downgrade());
    focus.connect_leave(move |_| {
        if let (Some(prefs), Some(entry)) = (weak.upgrade(), shown.upgrade()) {
            let stored = prefs.get("output_directory");
            let stored = stored.as_str().unwrap_or_default();
            if entry.text() != stored {
                entry.set_text(stored);
            }
        }
    });
    entry.add_controller(focus);
    field.append(&entry);
    let choose = gtk::Button::with_label("Choose…");
    choose.add_css_class("ui-btn");
    let (target, window, prefs_weak) = (entry.clone(), window.downgrade(), Rc::downgrade(prefs));
    #[allow(deprecated)] // `GtkFileDialog` needs GTK 4.10.
    choose.connect_clicked(move |_| {
        let Some(prefs) = prefs_weak.upgrade() else {
            return;
        };
        let window = window.upgrade();
        let chooser = gtk::FileChooserNative::new(
            Some("Choose capture folder"),
            window.as_ref(),
            gtk::FileChooserAction::SelectFolder,
            Some("Select"),
            Some("Cancel"),
        );
        let _ = chooser.set_current_folder(Some(&gio::File::for_path(target.text().as_str())));
        let (target, prefs_weak) = (target.clone(), Rc::downgrade(&prefs));
        chooser.connect_response(move |chooser, response| {
            if response == gtk::ResponseType::Accept
                && let Some(path) = chooser.file().and_then(|file| file.path())
            {
                target.set_text(&path.to_string_lossy());
            }
            chooser.destroy();
            if let Some(prefs) = prefs_weak.upgrade() {
                prefs.chooser.borrow_mut().take();
            }
        });
        chooser.show();
        *prefs.chooser.borrow_mut() = Some(chooser);
    });
    field.append(&choose);
    add(&card, &stack_row(title, "", &field));

    setting_switch(prefs, &card, "auto_copy_to_clipboard", "");
    setting_switch(prefs, &card, "auto_start_on_selection", "");
    setting_switch(prefs, &card, "show_mini_previews", "");

    // `.mini-preview-placement`: four corners on a little screen.
    let picker = gtk::Box::new(gtk::Orientation::Vertical, tokens.number("s-2") as i32);
    picker.add_css_class("mini-preview-placement");
    let screen = glib::Object::builder::<gtk::Grid>()
        .property("accessible-role", gtk::AccessibleRole::RadioGroup)
        .build();
    screen.add_css_class("mini-preview-placement-screen");
    screen.set_size_request(108, 72);
    screen.set_halign(gtk::Align::End);
    screen.set_row_homogeneous(true);
    screen.set_column_homogeneous(true);
    screen.update_property(&[gtk::accessible::Property::Label(
        preferences::MINI_PREVIEW_POSITION_LABEL,
    )]);
    let placement = gtk::Label::new(None);
    placement.add_css_class("setting-description");
    placement.set_xalign(1.);
    let current = prefs
        .get("mini_preview_placement")
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mut corners = Vec::new();
    for (index, (id, name)) in preferences::MINI_PREVIEW_PLACEMENTS.iter().enumerate() {
        let corner = role_button(gtk::AccessibleRole::Radio);
        corner.add_css_class("mini-preview-placement-corner");
        corner.set_size_request(22, 22);
        corner.set_halign(if index % 2 == 0 {
            gtk::Align::Start
        } else {
            gtk::Align::End
        });
        corner.set_valign(if index < 2 {
            gtk::Align::Start
        } else {
            gtk::Align::End
        });
        corner.update_property(&[gtk::accessible::Property::Label(name)]);
        checked(&corner, current == *id);
        let (weak, id) = (Rc::downgrade(prefs), *id);
        corner.connect_clicked(move |_| {
            if let Some(prefs) = weak.upgrade() {
                prefs.set("mini_preview_placement", Value::String(id.into()));
            }
        });
        screen.attach(&corner, (index % 2) as i32, (index / 2) as i32, 1, 1);
        corners.push((id, corner));
    }
    placement.set_label(preferences::mini_preview_placement_name(&current));
    picker.append(&screen);
    picker.append(&placement);
    let row = preferences::row("mini_preview_placement");
    // `.mini-preview-placement { justify-items: end }`, even when stacked.
    picker.add_css_class("keep-end");
    let placement_row = inline_row(row.title, row.description, &picker);
    add(&card, &placement_row);
    let (styles_row, styles) = drag_styles::row(prefs);
    add(&card, &styles_row);

    let show = prefs.settings.borrow().show_mini_previews;
    let include = prefs.settings.borrow().include_mini_previews_in_captures;
    let (include_row, include_switch, include_detail) = setting_switch(
        prefs,
        &card,
        "include_mini_previews_in_captures",
        preferences::mini_previews_in_captures_description(show, include),
    );
    // Recording controls cannot be kept out of Linux captures (shipping
    // `canExcludeRecordingControls` is false here).
    let (controls_row, controls_switch, controls_detail) =
        setting_switch(prefs, &card, "include_recording_controls_in_captures", " ");
    controls_switch.set_sensitive(false);
    controls_row.add_css_class("disabled");
    let controls_copy = |include: bool| {
        let copy = preferences::recording_controls_description(false, include);
        let escape = |text: &str| glib::markup_escape_text(text).to_string();
        let markup = if copy.emphasis.is_empty() {
            escape(copy.lead)
        } else {
            format!(
                "{}<b>{}</b>{}",
                escape(copy.lead),
                escape(copy.emphasis),
                escape(copy.trail)
            )
        };
        (markup, copy.text())
    };
    let sync_controls = move |include: bool| {
        let (markup, text) = controls_copy(include);
        controls_detail.set_markup(&markup);
        controls_switch.update_property(&[gtk::accessible::Property::Description(&text)]);
    };
    sync_controls(
        prefs
            .settings
            .borrow()
            .include_recording_controls_in_captures,
    );

    let sync_previews = move |settings: &AppSettings| {
        let show = settings.show_mini_previews;
        let current = serde_json::to_value(settings.mini_preview_placement)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        for (id, corner) in &corners {
            checked(corner, current == *id);
            corner.set_sensitive(show);
        }
        let style = drag_styles::drag_style_id(settings);
        for (id, tile) in &styles.tiles {
            checked(tile, style == *id);
            tile.set_sensitive(show);
        }
        if show {
            styles.group.remove_css_class("disabled");
        } else {
            styles.group.add_css_class("disabled");
        }
        placement.set_label(preferences::mini_preview_placement_name(&current));
        if show {
            picker.remove_css_class("disabled");
            include_row.remove_css_class("disabled");
        } else {
            picker.add_css_class("disabled");
            include_row.add_css_class("disabled");
        }
        include_switch.set_sensitive(show);
        let detail = preferences::mini_previews_in_captures_description(
            show,
            settings.include_mini_previews_in_captures,
        );
        include_detail.set_label(detail);
        include_switch.update_property(&[gtk::accessible::Property::Description(detail)]);
    };
    sync_previews(&prefs.settings.borrow());
    prefs.listen(move |settings| {
        sync_previews(settings);
        sync_controls(settings.include_recording_controls_in_captures);
    });

    setting_switch(prefs, &card, "freeze_screen", "");
    setting_switch(prefs, &card, "recording.show_cursor", "");
    select_row(
        prefs,
        &card,
        "screenshot_format",
        pairs(&preferences::SCREENSHOT_FORMATS),
    );
    select_row(
        prefs,
        &card,
        "screenshot_countdown_seconds",
        options(preferences::COUNTDOWN_SECONDS, |s| {
            preferences::countdown_label(*s)
        }),
    );
    card
}

/// Shortcuts: the system-keys utility row and the seven recorders.
fn shortcuts_card(prefs: &Rc<Prefs>) -> gtk::Box {
    let tokens = prefs.tokens.borrow().clone();
    let help = preferences::shortcut_help(PLATFORM);
    let intro = format!("{} {}", SECTIONS[3].description, help.intro);
    let card = card(&tokens, 3, Some(&intro));
    let (row, open) = utility_row(help.system_title, help.system_body, help.system_action);
    open.set_child(Some(&crate::widgets::trailing_icon_content(
        help.system_action,
        help.system_action_icon,
    )));
    open.connect_clicked(|button| {
        if let Err(error) = preferences::open_keyboard_settings(PLATFORM) {
            button.set_tooltip_text(Some(&error));
        }
    });
    add(&card, &row);
    let list = gtk::Box::new(gtk::Orientation::Vertical, tokens.number("s-2") as i32);
    list.add_css_class("shortcut-list");
    for (title, path) in preferences::SHORTCUT_ROWS {
        list.append(&shortcut_row(prefs, title, path.join(".")));
    }
    add(&card, &list);
    card
}

/// Shipping `ShortcutInput`: click, then press the combination; Esc or
/// leaving the recorder cancels.
fn shortcut_row(prefs: &Rc<Prefs>, title: &'static str, path: String) -> gtk::Box {
    // `.shortcut-row`: `gap: var(--s-6)`.
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    row.add_css_class("shortcut-row");
    let name = label(title, "shortcut-label");
    name.set_hexpand(true);
    row.append(&name);
    let control = gtk::Box::new(gtk::Orientation::Vertical, 0);
    control.set_size_request(260, -1);
    let recorder = gtk::Button::new();
    recorder.add_css_class("shortcut-recorder");
    recorder.update_relation(&[gtk::accessible::Relation::LabelledBy(&[name.upcast_ref()])]);
    // `.shortcut-recorder`: `gap: var(--s-3)` between key caps, and the
    // trailing warning icon while another app holds the chord.
    let keys = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    keys.set_hexpand(true);
    let warning = Icon::new("warning", 14).with_stroke(2.);
    warning.add_css_class("shortcut-conflict-icon");
    let inner = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    inner.append(&keys);
    inner.append(&warning);
    recorder.set_child(Some(&inner));
    control.append(&recorder);
    let note = label(captures_app::shortcuts::CONFLICT_NOTE, "shortcut-error");
    note.set_xalign(0.);
    note.set_wrap(true);
    note.set_accessible_role(gtk::AccessibleRole::Status);
    control.append(&note);
    let mark = ConflictMark {
        path: path.clone(),
        recorder: recorder.clone(),
        icon: warning,
        note,
    };
    mark.show(prefs.conflicts.borrow().contains(&path));
    prefs.conflict_notes.borrow_mut().push(mark);
    let error = label("", "shortcut-error");
    error.set_wrap(true);
    error.set_visible(false);
    error.set_accessible_role(gtk::AccessibleRole::Status);
    control.append(&error);
    row.append(&control);

    let show = {
        let (keys, recorder) = (keys.downgrade(), recorder.downgrade());
        move |tokens: &[String]| {
            let (Some(keys), Some(recorder)) = (keys.upgrade(), recorder.upgrade()) else {
                return;
            };
            while let Some(child) = keys.first_child() {
                keys.remove(&child);
            }
            if tokens.is_empty() {
                keys.append(&label(preferences::SHORTCUT_PROMPT, "shortcut-prompt"));
            }
            for token in tokens {
                let cap = label(token, "kbd");
                cap.set_xalign(0.5);
                keys.append(&cap);
            }
            recorder.update_property(&[gtk::accessible::Property::Description(&tokens.join("+"))]);
        }
    };
    let saved = {
        let (weak, path) = (Rc::downgrade(prefs), path.clone());
        move || {
            weak.upgrade()
                .and_then(|prefs| prefs.get(&path).as_str().map(str::to_owned))
                .map(|value| shortcut_display_tokens(&value, PLATFORM))
                .unwrap_or_default()
        }
    };
    show(&saved());
    let recording = Rc::new(Cell::new(false));
    let stop = Rc::new({
        let (recording, recorder, error, show, saved) = (
            recording.clone(),
            recorder.downgrade(),
            error.downgrade(),
            show.clone(),
            saved.clone(),
        );
        move || {
            if recording.replace(false) {
                crate::live::suspend_shortcuts(false);
            }
            if let Some(recorder) = recorder.upgrade() {
                recorder.remove_css_class("shortcut-recording");
                pressed(&recorder, false);
            }
            if let Some(error) = error.upgrade() {
                error.set_visible(false);
            }
            show(&saved());
        }
    });
    {
        let (recording, error, show) = (recording.clone(), error.clone(), show.clone());
        recorder.connect_clicked(move |recorder| {
            if !recording.replace(true) {
                crate::live::suspend_shortcuts(true);
            }
            recorder.add_css_class("shortcut-recording");
            pressed(recorder, true);
            error.set_visible(false);
            show(&[]);
            recorder.grab_focus();
        });
    }
    let keyboard = gtk::EventControllerKey::new();
    keyboard.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let (recording, stop, error, show) =
            (recording.clone(), stop.clone(), error.clone(), show.clone());
        let weak = Rc::downgrade(prefs);
        keyboard.connect_key_pressed(move |controller, keyval, keycode, state| {
            if !recording.get() {
                return glib::Propagation::Proceed;
            }
            // `KeyboardEvent.code` is the unshifted key, as shipping records.
            let base = controller
                .widget()
                .map_or_else(
                    || gdk::Display::default().expect("a display"),
                    |w| w.display(),
                )
                .translate_key(keycode, gdk::ModifierType::empty(), 0)
                .map_or(keyval, |(key, ..)| key);
            let Some(code) = dom_code(base) else {
                return glib::Propagation::Stop;
            };
            // GTK's modifier mask reflects state *before* this key press, so
            // include a newly pressed modifier immediately for the live preview.
            let event = ShortcutKeyEvent {
                ctrl_key: state.contains(gdk::ModifierType::CONTROL_MASK)
                    || matches!(code.as_str(), "ControlLeft" | "ControlRight"),
                shift_key: state.contains(gdk::ModifierType::SHIFT_MASK)
                    || matches!(code.as_str(), "ShiftLeft" | "ShiftRight"),
                alt_key: state.contains(gdk::ModifierType::ALT_MASK)
                    || matches!(code.as_str(), "AltLeft" | "AltRight"),
                meta_key: state
                    .intersects(gdk::ModifierType::SUPER_MASK | gdk::ModifierType::META_MASK)
                    || matches!(code.as_str(), "MetaLeft" | "MetaRight"),
                code,
            };
            match record_shortcut(&event, PLATFORM) {
                ShortcutRecording::Cancel => stop(),
                ShortcutRecording::Waiting { keys } => {
                    error.set_visible(false);
                    show(&keys);
                }
                ShortcutRecording::Invalid { keys, message } => {
                    show(&keys);
                    error.set_label(&message);
                    error.set_visible(true);
                }
                ShortcutRecording::Complete { shortcut, .. } => {
                    if let Some(prefs) = weak.upgrade() {
                        prefs.set(&path, Value::String(shortcut));
                    }
                    stop();
                }
            }
            glib::Propagation::Stop
        });
    }
    {
        let (recording, show) = (recording.clone(), show.clone());
        keyboard.connect_key_released(move |controller, keyval, keycode, state| {
            if !recording.get() {
                return;
            }
            let base = controller
                .widget()
                .map_or_else(
                    || gdk::Display::default().expect("a display"),
                    |w| w.display(),
                )
                .translate_key(keycode, gdk::ModifierType::empty(), 0)
                .map_or(keyval, |(key, ..)| key);
            let Some(code) = dom_code(base) else {
                return;
            };
            if !matches!(
                code.as_str(),
                "ControlLeft"
                    | "ControlRight"
                    | "ShiftLeft"
                    | "ShiftRight"
                    | "AltLeft"
                    | "AltRight"
                    | "MetaLeft"
                    | "MetaRight"
            ) {
                return;
            }
            // Clear the released modifier from GTK's pre-release mask and
            // refresh the waiting chips.
            let event = ShortcutKeyEvent {
                ctrl_key: state.contains(gdk::ModifierType::CONTROL_MASK)
                    && !matches!(code.as_str(), "ControlLeft" | "ControlRight"),
                shift_key: state.contains(gdk::ModifierType::SHIFT_MASK)
                    && !matches!(code.as_str(), "ShiftLeft" | "ShiftRight"),
                alt_key: state.contains(gdk::ModifierType::ALT_MASK)
                    && !matches!(code.as_str(), "AltLeft" | "AltRight"),
                meta_key: state
                    .intersects(gdk::ModifierType::SUPER_MASK | gdk::ModifierType::META_MASK)
                    && !matches!(code.as_str(), "MetaLeft" | "MetaRight"),
                code,
            };
            if let ShortcutRecording::Waiting { keys } = record_shortcut(&event, PLATFORM) {
                show(&keys);
            }
        });
    }
    recorder.add_controller(keyboard);
    let focus = gtk::EventControllerFocus::new();
    {
        let (recording, stop) = (recording.clone(), stop.clone());
        focus.connect_leave(move |_| {
            if recording.get() {
                stop();
            }
        });
    }
    recorder.add_controller(focus);
    {
        let recording = recording.clone();
        recorder.connect_unrealize(move |_| {
            if recording.replace(false) {
                crate::live::suspend_shortcuts(false);
            }
        });
    }
    row
}

/// A GDK key as the DOM `KeyboardEvent.code` shipping records shortcuts in.
fn dom_code(key: gdk::Key) -> Option<String> {
    let name = key.name()?.to_string();
    if let Some(c) = key.to_unicode().filter(char::is_ascii_alphanumeric) {
        return Some(if c.is_ascii_digit() {
            format!("Digit{c}")
        } else {
            format!("Key{}", c.to_ascii_uppercase())
        });
    }
    if let Some(digit) = name.strip_prefix("KP_").filter(|d| d.len() == 1) {
        return Some(format!("Numpad{digit}"));
    }
    if name.len() > 1 && name.starts_with('F') && name[1..].parse::<u8>().is_ok() {
        return Some(name);
    }
    Some(
        match name.as_str() {
            "Control_L" => "ControlLeft",
            "Control_R" => "ControlRight",
            "Shift_L" => "ShiftLeft",
            "Shift_R" => "ShiftRight",
            "Alt_L" => "AltLeft",
            "Alt_R" | "ISO_Level3_Shift" => "AltRight",
            "Super_L" | "Meta_L" => "MetaLeft",
            "Super_R" | "Meta_R" => "MetaRight",
            "Escape" => "Escape",
            "Print" | "Sys_Req" => "PrintScreen",
            "space" => "Space",
            "Return" => "Enter",
            "KP_Enter" => "NumpadEnter",
            "Tab" | "ISO_Left_Tab" => "Tab",
            "BackSpace" => "Backspace",
            "Delete" => "Delete",
            "Insert" => "Insert",
            "Home" => "Home",
            "End" => "End",
            "Page_Up" | "Prior" => "PageUp",
            "Page_Down" | "Next" => "PageDown",
            "Up" => "ArrowUp",
            "Down" => "ArrowDown",
            "Left" => "ArrowLeft",
            "Right" => "ArrowRight",
            "minus" => "Minus",
            "equal" => "Equal",
            "bracketleft" => "BracketLeft",
            "bracketright" => "BracketRight",
            "backslash" => "Backslash",
            "semicolon" => "Semicolon",
            "apostrophe" => "Quote",
            "grave" => "Backquote",
            "comma" => "Comma",
            "period" => "Period",
            "slash" => "Slash",
            "Caps_Lock" => "CapsLock",
            "Num_Lock" => "NumLock",
            "Scroll_Lock" => "ScrollLock",
            "Pause" => "Pause",
            "KP_Add" => "NumpadAdd",
            "KP_Subtract" => "NumpadSubtract",
            "KP_Multiply" => "NumpadMultiply",
            "KP_Divide" => "NumpadDivide",
            "KP_Decimal" => "NumpadDecimal",
            "KP_Equal" => "NumpadEqual",
            "XF86AudioLowerVolume" => "AudioVolumeDown",
            "XF86AudioRaiseVolume" => "AudioVolumeUp",
            "XF86AudioMute" => "AudioVolumeMute",
            "XF86AudioPlay" => "MediaPlayPause",
            "XF86AudioStop" => "MediaStop",
            "XF86AudioNext" => "MediaTrackNext",
            "XF86AudioPrev" => "MediaTrackPrevious",
            _ => return None,
        }
        .to_owned(),
    )
}

/// Recording: format, rate and size, countdown, microphone and the toggles.
fn recording_card(prefs: &Rc<Prefs>) -> gtk::Box {
    let card = card(&prefs.tokens.borrow(), 4, None);
    select_row(
        prefs,
        &card,
        "recording.video_format",
        pairs(&preferences::RECORDING_FORMATS),
    );
    select_grid(
        prefs,
        &card,
        vec![
            (
                "recording.video_fps",
                options(preferences::RECORDING_FPS, |fps| {
                    preferences::fps_label(*fps)
                }),
            ),
            (
                "recording.video_max_resolution",
                pairs(&preferences::RESOLUTIONS),
            ),
        ],
    );
    select_row(
        prefs,
        &card,
        "recording.countdown_seconds",
        options(preferences::COUNTDOWN_SECONDS, |s| {
            preferences::countdown_label(*s)
        }),
    );
    // Off and the saved device until the shared engine's enumeration (cpal's
    // ALSA host, which PipeWire desktops serve through pipewire-alsa) returns
    // off the main thread, as shipping lists `list_recording_audio_devices`.
    let saved = prefs
        .get("recording.microphone_device_id")
        .as_str()
        .map(|id| {
            (
                id.to_owned(),
                id.strip_prefix("microphone:").unwrap_or(id).to_owned(),
            )
        });
    let microphones = move |devices: Vec<(String, String)>| {
        let mut list = vec![("off".to_owned(), preferences::MICROPHONE_OFF.to_owned())];
        list.extend(devices);
        if let Some(saved) = &saved
            && !list.iter().any(|(id, _)| *id == saved.0)
        {
            list.push(saved.clone());
        }
        list
    };
    let microphone = select(
        prefs,
        "recording.microphone_device_id",
        microphones(Vec::new()),
    );
    microphone.root.set_size_request(160, -1);
    let copy = preferences::row("recording.microphone_device_id");
    add(
        &card,
        &inline_row(copy.title, copy.description, &microphone.root),
    );
    let weak = Rc::downgrade(&microphone);
    glib::spawn_future_local(async move {
        let Ok(devices) = gio::spawn_blocking(|| {
            captures_recording_platform::microphone_devices()
                .into_iter()
                .map(|device| (device.id, device.name))
                .collect::<Vec<_>>()
        })
        .await
        else {
            return;
        };
        if let Some(choice) = weak.upgrade() {
            choice.set_options(microphones(devices));
        }
    });
    for key in preferences::RECORDING_TOGGLES {
        let path: &'static str = match key {
            "capture_system_audio" => "recording.capture_system_audio",
            "mono_audio" => "recording.mono_audio",
            "highlight_clicks" => "recording.highlight_clicks",
            _ => "recording.open_editor_after_recording",
        };
        setting_switch(prefs, &card, path, "");
    }
    card
}

/// GIF export: three selects side by side.
fn gif_card(prefs: &Rc<Prefs>) -> gtk::Box {
    let card = card(&prefs.tokens.borrow(), 5, None);
    select_grid(
        prefs,
        &card,
        vec![
            (
                "recording.gif_fps",
                options(preferences::GIF_FPS, |fps| preferences::fps_label(*fps)),
            ),
            (
                "recording.gif_max_width",
                options(preferences::GIF_MAX_WIDTHS, |w| {
                    preferences::width_label(*w)
                }),
            ),
            (
                "recording.gif_max_colors",
                options(preferences::GIF_PALETTE_COLORS, u16::to_string),
            ),
        ],
    );
    card
}

/// Updates: shipping's `UpdatePreferences`. Build identity beside the action
/// and its status, the install progress under them, then the open-captures
/// warning, the error, the captur.es fallback and the changelog switch.
/// Development builds show the disabled Check Now and "Updates unavailable".
fn updates_card(prefs: &Rc<Prefs>) -> gtk::Box {
    let tokens = prefs.tokens.borrow().clone();
    let s = |name: &str| tokens.number(name) as i32;
    let preview = crate::updates::current().is_some();
    let card = card(&tokens, 6, preview.then_some(updates::HEADER));
    // `.update-settings-row`: two equal columns, then the progress bar
    // spanning both (`grid-row: 2`, `--s-6` below).
    let outer = gtk::Box::new(gtk::Orientation::Vertical, s("s-6"));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, s("s-6"));
    row.set_homogeneous(true);
    row.add_css_class("update-settings-row");
    let (identity, channel) = copy(
        preferences::updates_version(),
        preferences::UPDATES_CHANNEL,
        false,
    );
    let version = identity
        .first_child()
        .and_downcast::<gtk::Label>()
        .expect("setting title");
    identity.set_valign(gtk::Align::Start);
    identity.set_margin_top(s("s-3"));
    row.append(&identity);
    // `.update-settings-actions`: right-aligned, `--s-3` apart.
    let actions = gtk::Box::new(gtk::Orientation::Vertical, s("s-3"));
    actions.set_halign(gtk::Align::End);
    // A label child, not `with_label`: GTK 4.14 drops a label-mode button's
    // accessible label.
    let button = gtk::Button::new();
    button.set_child(Some(&gtk::Label::new(Some(preferences::UPDATES_ACTION))));
    button.add_css_class("ui-btn");
    button.set_size_request(
        if preview {
            2 * s("s-12")
        } else {
            preferences::UPDATES_ACTION_WIDTH as i32
        },
        -1,
    );
    button.set_halign(gtk::Align::End);
    actions.append(&button);
    // `.update-settings-status` (`role="status"`): heading, then `small`.
    let status = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(s("s-1"))
        .accessible_role(gtk::AccessibleRole::Status)
        .build();
    status.update_property(&[gtk::accessible::Property::Label("Update status")]);
    let heading = description(preferences::UPDATES_TITLE, "update-settings-status");
    let detail = description("", "update-settings-status");
    for line in [&heading, &detail] {
        line.set_xalign(1.);
        line.set_justify(gtk::Justification::Right);
        status.append(line);
    }
    actions.append(&status);
    row.append(&actions);
    outer.append(&row);
    let progress = gtk::ProgressBar::new();
    progress.add_css_class("update-settings-progress");
    progress.set_pulse_step(0.05);
    progress.update_property(&[
        gtk::accessible::Property::Label("Installing update"),
        gtk::accessible::Property::ValueMin(0.),
        gtk::accessible::Property::ValueMax(100.),
    ]);
    progress.set_visible(false);
    outer.append(&progress);
    add(&card, &outer);
    let warning = description("", "update-settings-warning");
    warning.set_visible(false);
    add(&card, &warning);
    let error = description("", "update-settings-error");
    error.set_accessible_role(gtk::AccessibleRole::Alert);
    error.set_visible(false);
    add(&card, &error);
    // Shipping's Linux fallback: "download from captur.es" is a real button
    // inline after the first sentence; the Debian/AppImage guidance follows
    // on the next line, since an inline tail cannot wrap a long sentence.
    let fallback = gtk::Box::new(gtk::Orientation::Vertical, 0);
    fallback.append(&crate::notices::inline(
        crate::updates::FALLBACK_BEFORE,
        Some((
            crate::updates::FALLBACK_LINK,
            crate::updates::FALLBACK_LINK,
            Box::new(|| {
                if let Err(error) = gio::AppInfo::launch_default_for_uri(
                    crate::updates::DOWNLOAD_PAGE_URL,
                    gio::AppLaunchContext::NONE,
                ) {
                    eprintln!("Could not open captur.es: {error}");
                }
            }),
        )),
        ".",
        "update-download-fallback",
    ));
    fallback.append(&description(
        crate::updates::FALLBACK_AFTER,
        "update-download-fallback",
    ));
    fallback.add_css_class("update-download-fallback-row");
    fallback.set_visible(false);
    add(&card, &fallback);
    *prefs.updates.borrow_mut() = Some(updates::connect(updates::Widgets {
        version,
        channel,
        button,
        heading,
        detail,
        progress,
        warning,
        error,
        fallback: fallback.upcast(),
    }));
    setting_switch(prefs, &card, "show_update_changelog", "");
    setting_switch(prefs, &card, "hide_update_notices", "");
    card
}

/// About: Send feedback.
fn about_card(prefs: &Rc<Prefs>) -> gtk::Box {
    let card = card(&prefs.tokens.borrow(), 7, None);
    let (row, open) = utility_row(
        preferences::FEEDBACK_TITLE,
        preferences::FEEDBACK_DETAIL,
        preferences::FEEDBACK_ACTION,
    );
    let prefs = Rc::downgrade(prefs);
    open.connect_clicked(move |_| {
        if let Some(prefs) = prefs.upgrade() {
            (prefs.open_feedback)();
        }
    });
    add(&card, &row);
    card
}

/// General: Start Captures on login, queried and changed off the UI thread.
fn login_item_row(prefs: &Rc<Prefs>, history_root: Option<PathBuf>) -> gtk::Box {
    let (detail, available) = match &history_root {
        Some(_) => (preferences::LOGIN_ITEM_DETAIL, true),
        None => (preferences::login_item_unavailable(PLATFORM), false),
    };
    let tokens = prefs.tokens.borrow().clone();
    let (row, switch, detail_label) =
        switch_row(&tokens, preferences::LOGIN_ITEM_TITLE, detail, false);
    prefs.switches.borrow_mut().push(switch.clone());
    switch.set_sensitive(false);
    if !available {
        row.add_css_class("disabled");
        return row;
    }
    let root = history_root.expect("checked above");
    let settings_file = prefs.settings_file.clone();
    let request = Rc::new({
        let (switch, detail_label) = (switch.downgrade(), detail_label.downgrade());
        move |enabled: Option<bool>| {
            let Some(live_switch) = switch.upgrade() else {
                return;
            };
            live_switch.set_sensitive(false);
            let (root, settings_file) = (root.clone(), settings_file.clone());
            let (switch, detail_label) = (switch.clone(), detail_label.clone());
            glib::spawn_future_local(async move {
                let result = gtk::gio::spawn_blocking(move || {
                    captures_app::login_item::configure(&root, &settings_file, enabled)
                })
                .await
                .unwrap_or_else(|_| Err("Login item service stopped.".into()));
                let (Some(switch), Some(detail_label)) = (switch.upgrade(), detail_label.upgrade())
                else {
                    return;
                };
                match result {
                    Ok(on) => {
                        if switch.is_on() != on {
                            switch.activate_toggle_quietly(on);
                        }
                        detail_label.set_label(preferences::LOGIN_ITEM_DETAIL);
                        switch.set_sensitive(true);
                    }
                    Err(error) => {
                        if let Some(requested) = enabled {
                            switch.activate_toggle_quietly(!requested);
                        }
                        detail_label.set_label(&preferences::login_item_error(&error));
                        switch.set_sensitive(true);
                    }
                }
            });
        }
    });
    let toggle = request.clone();
    switch.connect_toggled(move |on| toggle(Some(on)));
    request(None);
    row
}
