//! Capture History on GTK4, following shipping `CaptureHistory`
//! (`App.tsx`, `styles/windows.css`) and the shared card model in
//! `captures_app::history_view`.
//!
//! The page is one virtualized `GtkListView`: the header and filters are its
//! first rows, then one row per line of cards, so the whole page scrolls like
//! shipping's `.capture-history` while only the rows on screen exist. Rows
//! are recycled and rebound, never rebuilt per scroll. GtkListView keeps up to
//! 200 rows alive however few are on screen, so only rows within a screen of
//! the viewport hold cards (from a shared pool) and thumbnails. Thumbnails are
//! decoded off the UI thread at their displayed size from the History
//! preview, never the full-resolution capture, with a small cache for
//! scrolling back.
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};

use captures_app::history_view::{self, Card, CardAction};
use captures_history::{ArtifactKind, HistoryEntry};
use captures_recording_platform::{RecordingRecovery, RecoveryDraft};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::tokens::Tokens;
use crate::widgets::{Icon, MaxWidth, Thumbnail, icon_button};

/// Shipping `.history-shell { max-width: 1180px }`.
const SHELL_MAX_WIDTH: i32 = 1180;
/// Decoded thumbnails kept for scrolling back; about two screens of cards.
const THUMBNAIL_CACHE: usize = 36;

type RestoreAction = Box<dyn Fn(&HistoryEntry) -> Result<(), String>>;
type DestinationAction = Box<dyn Fn() -> (PathBuf, captures_settings::ScreenshotFormat)>;
type SavedAction = Box<dyn Fn(&str, &str)>;

/// What History asks the rest of the app to do.
pub struct Actions {
    pub open_preferences: Box<dyn Fn()>,
    pub edit: Box<dyn Fn(&HistoryEntry)>,
    pub restore: RestoreAction,
    /// The Captures folder and screenshot format from settings, where Save
    /// file and Save image publish.
    pub destination: DestinationAction,
    /// A History entry was deleted from disk: remove its open mini preview.
    pub on_deleted: Box<dyn Fn(&str)>,
    /// History Delete all completed: clear open mini previews.
    pub on_cleared: Box<dyn Fn()>,
    /// A History entry was exported to `path`: update its open mini preview.
    pub on_saved: SavedAction,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Screenshots,
    Video,
    Gif,
}

impl Filter {
    const ALL: [Self; 4] = [Self::All, Self::Screenshots, Self::Video, Self::Gif];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Screenshots => "Screenshots",
            Self::Video => "Video",
            Self::Gif => "GIF",
        }
    }

    fn matches(self, kind: ArtifactKind) -> bool {
        matches!(
            (self, kind),
            (Self::All, _)
                | (Self::Screenshots, ArtifactKind::Screenshot)
                | (Self::Video, ArtifactKind::Video)
                | (Self::Gif, ArtifactKind::Gif)
        )
    }
}

struct Item {
    entry: HistoryEntry,
    card: Card,
}

pub struct History {
    pub window: gtk::ApplicationWindow,
    state: Rc<State>,
}

struct State {
    root: PathBuf,
    tokens: Rc<Tokens>,
    actions: Actions,
    items: RefCell<Vec<Item>>,
    /// Indices into `items` that pass the filter, in display order.
    shown: RefCell<Vec<usize>>,
    loading: Cell<bool>,
    filter: Cell<Filter>,
    columns: Cell<usize>,
    compact: Cell<bool>,
    /// Width of one card column, for thumbnail decode size.
    column_width: Cell<f64>,
    error: RefCell<Option<String>>,
    /// The card awaiting its second Delete click, with its timeout.
    confirming: RefCell<Option<(String, glib::SourceId)>>,
    confirming_all: RefCell<Option<glib::SourceId>>,
    deleting_all: Cell<bool>,
    card_errors: RefCell<HashMap<String, String>>,
    card_busy: RefCell<HashMap<String, CardAction>>,
    card_done: RefCell<HashMap<String, (CardAction, glib::SourceId)>>,
    selected: RefCell<Option<String>>,
    model: gtk::StringList,
    header: Header,
    toolbar: Toolbar,
    thumbnails: Rc<Thumbnails>,
    /// Bound card views, so state changes restyle cards in place.
    cards: RefCell<Vec<Weak<CardView>>>,
    /// Every list row and the idle cards they share.
    slots: RefCell<Vec<Weak<Slot>>>,
    pool: RefCell<Vec<Rc<CardView>>>,
    list: RefCell<Option<gtk::ListView>>,
    visibility_queued: Cell<bool>,
    /// Frames spent waiting for rows the list has not laid out yet.
    layout_waits: Cell<u32>,
    /// Shipping `RecordingRecovery`: interrupted takes above the cards.
    recovery: Recovery,
    drafts: RefCell<Vec<RecoveryDraft>>,
    /// The draft being recovered (true) or discarded (false); every row waits.
    recovery_busy: RefCell<Option<(String, bool)>>,
    /// The draft whose Discard awaits its second click, with its timeout.
    discard_armed: RefCell<Option<(String, glib::SourceId)>>,
    /// The last Recover/Discard error and the draft it came from.
    recovery_error: RefCell<Option<(String, String)>>,
    /// Generation counter so stale async reloads do not overwrite newer results.
    reload_generation: Cell<u64>,
}

pub fn build(
    app: &gtk::Application,
    tokens: Rc<Tokens>,
    root: PathBuf,
    actions: Actions,
) -> History {
    let spec = captures_app::app_windows::HISTORY;
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title(spec.title)
        .default_width(spec.width as i32)
        .default_height(spec.height as i32)
        .build();
    window.add_css_class("captures");
    window.set_size_request(spec.min_width as i32, spec.min_height as i32);

    let model = gtk::StringList::new(&[]);
    let state = Rc::new(State {
        root,
        tokens: tokens.clone(),
        actions,
        items: RefCell::default(),
        shown: RefCell::default(),
        loading: Cell::new(true),
        filter: Cell::default(),
        columns: Cell::new(1),
        compact: Cell::new(false),
        column_width: Cell::new(400.),
        error: RefCell::default(),
        confirming: RefCell::default(),
        confirming_all: RefCell::default(),
        deleting_all: Cell::new(false),
        card_errors: RefCell::default(),
        card_busy: RefCell::default(),
        card_done: RefCell::default(),
        selected: RefCell::default(),
        model: model.clone(),
        header: Header::new(),
        toolbar: Toolbar::new(),
        thumbnails: Rc::new(Thumbnails::default()),
        cards: RefCell::default(),
        slots: RefCell::default(),
        pool: RefCell::default(),
        list: RefCell::default(),
        visibility_queued: Cell::new(false),
        layout_waits: Cell::new(0),
        recovery: Recovery::new(&tokens),
        drafts: RefCell::default(),
        recovery_busy: RefCell::default(),
        discard_armed: RefCell::default(),
        recovery_error: RefCell::default(),
        reload_generation: Cell::new(0),
    });
    state.connect_chrome();

    let factory = gtk::SignalListItemFactory::new();
    let weak = Rc::downgrade(&state);
    factory.connect_setup(move |_, item| {
        let Some(state) = weak.upgrade() else { return };
        let item = item.downcast_ref::<gtk::ListItem>().expect("list item");
        item.set_activatable(false);
        item.set_selectable(false);
        let slot = Rc::new(Slot::new());
        item.set_child(Some(&slot.outer));
        state.slots.borrow_mut().push(Rc::downgrade(&slot));
        let weak_state = Rc::downgrade(&state);
        item.connect_notify_local(Some("item"), move |item, _| {
            let Some(state) = weak_state.upgrade() else {
                return;
            };
            let key = item
                .item()
                .and_downcast::<gtk::StringObject>()
                .map(|object| object.string().to_string());
            slot.bind(&state, key.as_deref());
        });
    });
    let selection = gtk::NoSelection::new(Some(model));
    let list = gtk::ListView::new(Some(selection), Some(factory));
    list.add_css_class("history-list");
    list.update_property(&[gtk::accessible::Property::Label(
        history_view::copy().grid_label,
    )]);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&list)
        .build();
    scroller.add_css_class("history-page");
    *state.list.borrow_mut() = Some(list.clone());
    let weak = Rc::downgrade(&state);
    scroller.vadjustment().connect_value_changed(move |_| {
        if let Some(state) = weak.upgrade() {
            state.rows_moved();
        }
    });
    // Columns follow the shell width, like `repeat(auto-fill, minmax(252px, 1fr))`.
    let weak = Rc::downgrade(&state);
    let watch = crate::widgets::WidthWatch::new(&scroller, move |width| {
        let Some(state) = weak.upgrade() else { return };
        let padding = 2. * f64::from(state.tokens.number("s-8"));
        let shell = (f64::from(width) - padding).min(f64::from(SHELL_MAX_WIDTH));
        let compact = width <= 720;
        let grid = history_view::grid_in_window(shell, compact);
        let columns = grid.columns;
        state.column_width.set(grid.card_width);
        if state.compact.replace(compact) != compact {
            let state = state.clone();
            glib::idle_add_local_once(move || {
                let gap = state.tokens.number("s-5") as i32;
                state.header.set_compact(compact, gap);
            });
        }
        if columns != state.columns.get() {
            state.columns.set(columns);
            // Never change the model during allocation.
            let state = state.clone();
            glib::idle_add_local_once(move || state.rebuild());
        }
    });
    window.set_child(Some(&watch));
    window.connect_realize(|w| crate::capture_bar::point_at_buttons(w.upcast_ref()));
    // Escape backs out of an armed Delete, Delete all or recovery Discard
    // before its four seconds run out, as the macOS History does.
    // Ctrl+C copies the focused or selected screenshot card.
    let keys = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(&state);
    let weak_window = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        let disallowed = gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK;
        if key == gdk::Key::Escape
            && !modifiers.intersects(
                gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK | disallowed,
            )
        {
            return match weak.upgrade() {
                Some(state) if state.cancel_confirmations() => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            };
        }
        if (key == gdk::Key::c || key == gdk::Key::C)
            && modifiers.contains(gdk::ModifierType::CONTROL_MASK)
            && !modifiers.intersects(disallowed)
            && let (Some(state), Some(window)) = (weak.upgrade(), weak_window.upgrade())
            && state.copy_selected(&window)
        {
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);

    // Drop cached thumbnail textures while minimized; visible cards still keep
    // their painted textures or re-decode lazily on restore.
    let weak = Rc::downgrade(&state);
    window.connect_realize(move |window| {
        if let Some(surface) = window.surface()
            && let Ok(toplevel) = surface.downcast::<gdk::Toplevel>()
        {
            let weak = weak.clone();
            let was_minimized = Cell::new(false);
            toplevel.connect_state_notify(move |toplevel| {
                let minimized = toplevel.state().contains(gdk::ToplevelState::MINIMIZED);
                if minimized == was_minimized.replace(minimized) {
                    return;
                }
                if minimized && let Some(state) = weak.upgrade() {
                    state.thumbnails.clear();
                }
            });
        }
    });

    // The last listing shows at once; the reload then corrects it.
    if let Some(entries) = history_view::cached_listing(&state.root) {
        state.set_entries(entries);
        state.loading.set(false);
    }
    state.rebuild();
    state.reload();
    History { window, state }
}

impl History {
    /// Keep what this window shows (deletes since the last load included)
    /// for the next one to show while it loads.
    pub fn remember(&self) {
        if self.state.loading.get() {
            return;
        }
        let items = self.state.items.borrow();
        history_view::remember_listing(
            &self.state.root,
            items
                .iter()
                .map(|item| (item.entry.clone(), item.card.missing))
                .collect(),
        );
    }

    /// Load History again from disk (after a capture or an edit).
    pub fn reload(&self) {
        self.state.reload();
    }

    /// Scroll to the top or the end, for the profile exercise.
    pub fn scroll_to_end(&self, end: bool) {
        let Some(scroller) = self
            .window
            .child()
            .and_then(|watch| watch.first_child())
            .and_downcast::<gtk::ScrolledWindow>()
        else {
            return;
        };
        let adjustment = scroller.vadjustment();
        adjustment.set_value(if end { adjustment.upper() } else { 0. });
    }
}

impl State {
    fn reload(self: &Rc<Self>) {
        let generation = self.reload_generation.get().wrapping_add(1);
        self.reload_generation.set(generation);
        let root = self.root.clone();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let loaded = gio::spawn_blocking(move || {
                // A take in progress holds the recovery lease, so listing
                // fails until it ends; the rows already shown stay.
                let drafts =
                    RecordingRecovery::new(root.clone(), crate::recording::toolchain()).list();
                history_view::load_listing(&root).map(|entries| (entries, drafts))
            })
            .await;
            let Some(state) = weak.upgrade() else { return };
            if state.reload_generation.get() != generation {
                return;
            }
            state.loading.set(false);
            let loaded = loaded.map(|loaded| {
                loaded.map(|(entries, drafts)| {
                    if let Ok(drafts) = drafts {
                        *state.drafts.borrow_mut() = drafts;
                    }
                    entries
                })
            });
            match loaded {
                Ok(Ok(entries)) => {
                    state.set_entries(entries);
                    *state.error.borrow_mut() = None;
                }
                Ok(Err(error)) => {
                    *state.error.borrow_mut() = Some(history_view::load_error(&error.to_string()));
                }
                Err(_) => {
                    *state.error.borrow_mut() =
                        Some(history_view::load_error("the loader stopped"));
                }
            }
            state.rebuild();
        });
    }

    fn set_entries(&self, entries: history_view::Listing) {
        *self.items.borrow_mut() = entries
            .into_iter()
            .map(|(entry, missing)| Item {
                card: history_view::card(&entry, missing),
                entry,
            })
            .collect();
    }

    /// Recompute the rows; the list rebinds only the rows on screen.
    fn rebuild(self: &Rc<Self>) {
        let items = self.items.borrow();
        let filter = self.filter.get();
        let shown: Vec<usize> = (0..items.len())
            .filter(|&index| filter.matches(items[index].entry.kind))
            .collect();
        let mut keys: Vec<String> = vec!["header".into()];
        if !self.loading.get() && !items.is_empty() {
            keys.push("toolbar".into());
        }
        if self.error.borrow().is_some() {
            keys.push("error".into());
        }
        self.render_recovery();
        if !self.drafts.borrow().is_empty() || self.recovery_error.borrow().is_some() {
            keys.push("recovery".into());
        }
        if self.loading.get() {
            keys.push("loading".into());
        } else if items.is_empty() {
            keys.push("empty".into());
        } else if shown.is_empty() {
            keys.push("filtered-empty".into());
        } else {
            let rows = shown.len().div_ceil(self.columns.get());
            keys.extend((0..rows).map(|row| format!("row:{row}")));
        }
        drop(items);
        *self.shown.borrow_mut() = shown;
        self.update_chrome();
        let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        self.model.splice(0, self.model.n_items(), &refs);
    }

    fn connect_chrome(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.header.back.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                (state.actions.open_preferences)();
            }
        });
        let weak = Rc::downgrade(self);
        self.header.delete_all.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.delete_all();
            }
        });
        let weak = Rc::downgrade(self);
        self.header.cancel.connect_clicked(move |_| {
            let Some(state) = weak.upgrade() else { return };
            if let Some(timer) = state.confirming_all.borrow_mut().take() {
                timer.remove();
            }
            state.update_chrome();
        });
        for (filter, button) in Filter::ALL.into_iter().zip(&self.toolbar.buttons) {
            let weak = Rc::downgrade(self);
            button.0.connect_clicked(move |_| {
                let Some(state) = weak.upgrade() else { return };
                if state.filter.replace(filter) != filter {
                    state.rebuild();
                }
            });
        }
    }

    /// Header and filter state that changes without new rows.
    fn update_chrome(&self) {
        let copy = history_view::copy();
        let items = self.items.borrow();
        let confirming = self.confirming_all.borrow().is_some();
        let busy = self.deleting_all.get();
        let header = &self.header;
        header
            .actions
            .set_visible(!self.loading.get() && !items.is_empty());
        header.cancel.set_visible(confirming);
        header.cancel.set_sensitive(!busy);
        header.delete_all.set_sensitive(!busy);
        header.delete_all_label.set_label(if busy {
            copy.delete_all_busy
        } else if confirming {
            copy.delete_all_confirm
        } else {
            copy.delete_all
        });
        set_class(&header.delete_all, "confirm", confirming);
        header
            .delete_all
            .update_property(&[gtk::accessible::Property::Label(if confirming {
                copy.delete_all_confirm_label
            } else {
                copy.delete_all_label
            })]);
        let filter = self.filter.get();
        for (option, (button, count)) in Filter::ALL.into_iter().zip(&self.toolbar.buttons) {
            let n = items
                .iter()
                .filter(|i| option.matches(i.entry.kind))
                .count();
            count.set_label(&n.to_string());
            button.set_sensitive(option == Filter::All || n > 0);
            set_class(button, "active", option == filter);
            button.update_state(&[gtk::accessible::State::Pressed(if option == filter {
                gtk::AccessibleTristate::True
            } else {
                gtk::AccessibleTristate::False
            })]);
            button.update_property(&[gtk::accessible::Property::Label(&format!(
                "{} {n}",
                option.label()
            ))]);
        }
        if let Some(error) = self.error.borrow().as_deref() {
            self.header.error.set_label(error);
        }
    }

    fn entry(&self, id: &str) -> Option<HistoryEntry> {
        self.items
            .borrow()
            .iter()
            .find(|item| item.entry.id == id)
            .map(|item| item.entry.clone())
    }

    /// Rows were rebound or scrolled: re-place cards, waiting a few frames
    /// again for rows the list has yet to lay out. (Rows far off screen are
    /// never laid out, so the wait is bounded rather than until all are.)
    fn rows_moved(self: &Rc<Self>) {
        self.layout_waits.set(0);
        self.queue_visibility();
    }

    /// Give cards to rows within a screen of the viewport and take them
    /// from the rest, once per frame at most.
    fn queue_visibility(self: &Rc<Self>) {
        let Some(list) = self.list.borrow().clone() else {
            return;
        };
        if self.visibility_queued.replace(true) {
            return;
        }
        // On the next frame, before its layout: rows have this frame's layout.
        let weak = Rc::downgrade(self);
        list.add_tick_callback(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.visibility_queued.set(false);
                state.update_visibility();
            }
            glib::ControlFlow::Break
        });
    }

    fn update_visibility(self: &Rc<Self>) {
        let Some(list) = self.list.borrow().clone() else {
            return;
        };
        let Some(adjustment) = list.vadjustment() else {
            return;
        };
        // `compute_bounds` against the list is in viewport coordinates.
        let page = adjustment.page_size() as f32;
        let (low, high) = (-page, 2. * page);
        let slots: Vec<Rc<Slot>> = {
            let mut entries = self.slots.borrow_mut();
            entries.retain(|slot| slot.strong_count() > 0);
            entries.iter().filter_map(Weak::upgrade).collect()
        };
        let mut unlaid = false;
        let (near, far): (Vec<_>, Vec<_>) = slots
            .into_iter()
            .filter(|slot| slot.row.get().is_some())
            .partition(|slot| {
                if slot.outer.parent().is_none() {
                    return false;
                }
                match slot.outer.compute_bounds(&list) {
                    // Rows the list has not laid out yet have no height.
                    Some(b) if b.height() > 0. => b.y() + b.height() >= low && b.y() <= high,
                    _ => {
                        unlaid = true;
                        false
                    }
                }
            });
        // Release first so near rows reuse those cards.
        let mut changed = false;
        for slot in far {
            changed |= slot.depopulate(self);
        }
        for slot in near {
            changed |= slot.populate(self);
        }
        // New cards move rows; look again once the list has laid them out,
        // and wait a few frames at most for rows it has not laid out yet.
        let waits = if unlaid {
            self.layout_waits.get() + 1
        } else {
            0
        };
        self.layout_waits.set(waits);
        if changed || (unlaid && waits < 10) {
            self.queue_visibility();
        }
    }

    fn restyle_cards(&self) {
        self.cards.borrow_mut().retain(|card| {
            let Some(card) = card.upgrade() else {
                return false;
            };
            card.restyle(self);
            true
        });
    }

    fn clear_card_done(&self, id: &str) {
        if let Some((_, timer)) = self.card_done.borrow_mut().remove(id) {
            timer.remove();
        }
    }

    fn set_card_done(self: &Rc<Self>, id: &str, action: CardAction) {
        self.clear_card_done(id);
        let key = id.to_owned();
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(
            std::time::Duration::from_millis(history_view::ACTION_FEEDBACK_MS),
            move || {
                if let Some(state) = weak.upgrade() {
                    state.card_done.borrow_mut().remove(&key);
                    state.restyle_cards();
                }
            },
        );
        self.card_done
            .borrow_mut()
            .insert(id.to_owned(), (action, timer));
        self.restyle_cards();
    }

    /// Copy the focused or last-selected screenshot card (Ctrl+C).
    fn copy_selected(self: &Rc<Self>, window: &gtk::ApplicationWindow) -> bool {
        let focused_id = gtk::prelude::GtkWindowExt::focus(window).and_then(|focus| {
            self.cards.borrow().iter().find_map(|weak| {
                let card = weak.upgrade()?;
                let id = card.id.borrow();
                (!id.is_empty() && (focus == card.root || focus.is_ancestor(&card.root)))
                    .then(|| id.clone())
            })
        });
        let id = focused_id.or_else(|| {
            let selected = self.selected.borrow().clone()?;
            let items = self.items.borrow();
            let shown = self.shown.borrow();
            shown
                .iter()
                .any(|&i| items[i].entry.id == selected)
                .then_some(selected)
        });
        let Some(id) = id else {
            return false;
        };
        // A screenshot copies its image, a recording its file.
        let target = self
            .items
            .borrow()
            .iter()
            .find(|item| item.entry.id == id)
            .and_then(|item| {
                [CardAction::Copy, CardAction::CopyFile]
                    .into_iter()
                    .find(|action| item.card.menu.contains(action))
                    .map(|action| (item.entry.clone(), action))
            });
        let Some((entry, action)) = target else {
            return false;
        };
        if self.card_busy.borrow().contains_key(&entry.id) {
            return true;
        }
        run_action(self, &entry, action);
        true
    }

    /// Disarm every pending two-step confirmation; false when none was armed.
    fn cancel_confirmations(self: &Rc<Self>) -> bool {
        let item = self.confirming.borrow_mut().take();
        let all = self.confirming_all.borrow_mut().take();
        let discard = self.discard_armed.borrow_mut().take();
        let any = item.is_some() || all.is_some() || discard.is_some();
        if let Some((_, timer)) = item {
            timer.remove();
            self.restyle_cards();
        }
        if let Some(timer) = all {
            timer.remove();
            self.update_chrome();
        }
        if let Some((_, timer)) = discard {
            timer.remove();
            self.render_recovery();
        }
        any
    }

    /// Shipping's two-step Delete: arm for four seconds, delete on the
    /// second click. Missing recordings are removed at once.
    fn delete(self: &Rc<Self>, id: &str) {
        let Some(confirm) = self
            .items
            .borrow()
            .iter()
            .find(|item| item.entry.id == id)
            .map(|item| item.card.delete_requires_confirmation)
        else {
            return;
        };
        let armed = self
            .confirming
            .borrow()
            .as_ref()
            .is_some_and(|(armed, _)| armed == id);
        if confirm && !armed {
            if let Some((_, timer)) = self.confirming.borrow_mut().take() {
                timer.remove();
            }
            let weak = Rc::downgrade(self);
            let timer = glib::timeout_add_local_once(
                std::time::Duration::from_millis(history_view::CONFIRM_TIMEOUT_MS),
                move || {
                    if let Some(state) = weak.upgrade() {
                        state.confirming.borrow_mut().take();
                        state.restyle_cards();
                    }
                },
            );
            *self.confirming.borrow_mut() = Some((id.to_owned(), timer));
            self.restyle_cards();
            return;
        }
        if let Some((_, timer)) = self.confirming.borrow_mut().take() {
            timer.remove();
        }
        let (root, id) = (self.root.clone(), id.to_owned());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let target = id.clone();
            let result = gio::spawn_blocking(move || captures_history::delete(&root, &target))
                .await
                .unwrap_or(Err(captures_history::Error::HistoryUnavailable));
            let Some(state) = weak.upgrade() else { return };
            match result {
                Ok(()) => {
                    state.items.borrow_mut().retain(|item| item.entry.id != id);
                    state.thumbnails.forget(&id);
                    state.rebuild();
                    (state.actions.on_deleted)(&id);
                }
                Err(error) => {
                    state.card_errors.borrow_mut().insert(id, error.to_string());
                    state.restyle_cards();
                }
            }
        });
    }

    fn delete_all(self: &Rc<Self>) {
        if self.deleting_all.get() {
            return;
        }
        if self.confirming_all.borrow().is_none() {
            let weak = Rc::downgrade(self);
            let timer = glib::timeout_add_local_once(
                std::time::Duration::from_millis(history_view::CONFIRM_TIMEOUT_MS),
                move || {
                    if let Some(state) = weak.upgrade() {
                        state.confirming_all.borrow_mut().take();
                        state.update_chrome();
                    }
                },
            );
            *self.confirming_all.borrow_mut() = Some(timer);
            self.update_chrome();
            return;
        }
        if let Some(timer) = self.confirming_all.borrow_mut().take() {
            timer.remove();
        }
        self.deleting_all.set(true);
        self.update_chrome();
        let root = self.root.clone();
        let ids: Vec<String> = self
            .items
            .borrow()
            .iter()
            .map(|item| item.entry.id.clone())
            .collect();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // Keep going past an entry that cannot be deleted; the reload
            // below then lists exactly the entries that remain.
            let result =
                gio::spawn_blocking(move || match captures_history::delete_each(&root, ids) {
                    (_, Some(error)) => Err(error.to_string()),
                    (_, None) => Ok(()),
                })
                .await
                .unwrap_or_else(|_| Err("the delete worker stopped".into()));
            let Some(state) = weak.upgrade() else { return };
            state.deleting_all.set(false);
            if let Err(error) = result {
                *state.error.borrow_mut() = Some(history_view::clear_error(&error));
            } else {
                (state.actions.on_cleared)();
            }
            state.thumbnails.clear();
            state.reload();
        });
    }
}

impl State {
    /// Rebuild the interrupted-recording rows, keeping keyboard focus on
    /// the same button.
    fn render_recovery(self: &Rc<Self>) {
        let section = &self.recovery;
        let focused = section
            .root
            .root()
            .and_then(|root| root.focus())
            .filter(|focus| focus.is_ancestor(&section.rows))
            .map(|focus| focus.widget_name());
        while let Some(child) = section.rows.first_child() {
            section.rows.remove(&child);
        }
        let drafts = self.drafts.borrow();
        let busy = self.recovery_busy.borrow().clone();
        let armed = self
            .discard_armed
            .borrow()
            .as_ref()
            .map(|(id, _)| id.clone());
        let error = self.recovery_error.borrow().clone();
        let gap = self.tokens.number("s-3") as i32;
        for draft in drafts.iter() {
            let copy = history_view::recovery_row(
                draft.kind,
                draft.created_at_ms,
                draft.completed_duration_ms,
            );
            let row = gtk::Box::new(
                gtk::Orientation::Horizontal,
                self.tokens.number("s-6") as i32,
            );
            row.add_css_class("recording-recovery-row");
            let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
            text.set_hexpand(true);
            text.set_valign(gtk::Align::Center);
            text.append(&label(&copy.title, "recording-recovery-name"));
            let detail = label(&copy.detail, "recording-recovery-detail");
            detail.set_wrap(true);
            text.append(&detail);
            let actionable = draft.status == "recoverable" && draft.identity.is_some();
            // A failed action reports under its own row, in place of the
            // reason the take stopped.
            let row_error = error
                .as_ref()
                .filter(|(id, _)| *id == draft.session_id)
                .map(|(_, message)| message.clone());
            let reason = if actionable {
                draft
                    .last_error
                    .as_deref()
                    .map(history_view::recording_error_message)
            } else {
                Some(
                    draft
                        .reason
                        .clone()
                        .unwrap_or_else(|| history_view::RECOVERY_UNAVAILABLE.into()),
                )
            };
            if let Some(message) = &row_error {
                let line = label(message, "recording-recovery-detail");
                line.add_css_class("settings-error");
                line.set_wrap(true);
                line.set_accessible_role(gtk::AccessibleRole::Alert);
                text.append(&line);
            } else if let Some(reason) = reason {
                let line = label(&reason, "recording-recovery-detail");
                line.add_css_class("warning");
                line.set_wrap(true);
                text.append(&line);
            }
            row.append(&text);
            if actionable {
                let actions = gtk::Box::new(gtk::Orientation::Horizontal, gap);
                actions.set_valign(gtk::Align::Center);
                let this_busy = busy.as_ref().filter(|(id, _)| *id == draft.session_id);
                let recover = gtk::Button::with_label(if this_busy.is_some_and(|(_, r)| *r) {
                    history_view::RECOVERING
                } else {
                    history_view::RECOVER
                });
                let confirming = armed.as_deref() == Some(draft.session_id.as_str());
                let discard = gtk::Button::with_label(if this_busy.is_some_and(|(_, r)| !*r) {
                    history_view::DISCARDING
                } else if confirming {
                    history_view::DISCARD_CONFIRM
                } else {
                    history_view::DISCARD
                });
                set_class(&discard, "confirm", confirming);
                let description = format!("{}, {}", copy.title, copy.detail);
                for (button, name, discarding) in
                    [(&recover, "recover", false), (&discard, "discard", true)]
                {
                    button.add_css_class("ui-btn");
                    button.add_css_class("recovery-action");
                    button.set_widget_name(&format!("{name}:{}", draft.session_id));
                    button.set_sensitive(busy.is_none());
                    button.update_property(&[gtk::accessible::Property::Description(&description)]);
                    let weak = Rc::downgrade(self);
                    let id = draft.session_id.clone();
                    let identity = draft.identity.clone().unwrap_or_default();
                    button.connect_clicked(move |_| {
                        if let Some(state) = weak.upgrade() {
                            state.recovery_step(&id, identity.clone(), discarding);
                        }
                    });
                    actions.append(button);
                }
                row.append(&actions);
            }
            section.rows.append(&row);
        }
        // The section carries the message only when its row is gone.
        let orphaned = error
            .filter(|(id, _)| !drafts.iter().any(|draft| draft.session_id == *id))
            .map(|(_, message)| message);
        section
            .error
            .set_label(orphaned.as_deref().unwrap_or_default());
        section.error.set_visible(orphaned.is_some());
        drop(drafts);
        if let Some(name) = focused {
            let mut child = section.rows.first_child();
            while let Some(row) = child {
                let mut found = None;
                let mut stack = vec![row.clone()];
                while let Some(widget) = stack.pop() {
                    if widget.widget_name() == name {
                        found = Some(widget);
                        break;
                    }
                    let mut inner = widget.first_child();
                    while let Some(next) = inner {
                        inner = next.next_sibling();
                        stack.push(next);
                    }
                }
                if let Some(widget) = found {
                    widget.grab_focus();
                    break;
                }
                child = row.next_sibling();
            }
        }
    }

    /// Shipping `RecordingRecovery.run`: Recover at once; Discard arms
    /// "Discard permanently?" for four seconds first.
    fn recovery_step(self: &Rc<Self>, id: &str, identity: String, discard: bool) {
        if self.recovery_busy.borrow().is_some() {
            return;
        }
        let armed = self
            .discard_armed
            .borrow()
            .as_ref()
            .is_some_and(|(armed, _)| armed == id);
        if let Some((_, timer)) = self.discard_armed.borrow_mut().take() {
            timer.remove();
        }
        if discard && !armed {
            let weak = Rc::downgrade(self);
            let timer = glib::timeout_add_local_once(
                std::time::Duration::from_millis(history_view::CONFIRM_TIMEOUT_MS),
                move || {
                    if let Some(state) = weak.upgrade() {
                        state.discard_armed.borrow_mut().take();
                        state.render_recovery();
                    }
                },
            );
            *self.discard_armed.borrow_mut() = Some((id.to_owned(), timer));
            self.render_recovery();
            return;
        }
        *self.recovery_busy.borrow_mut() = Some((id.to_owned(), !discard));
        *self.recovery_error.borrow_mut() = None;
        self.render_recovery();
        let (root, id) = (self.root.clone(), id.to_owned());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let target = id.clone();
            let result = gio::spawn_blocking(move || {
                let recovery = RecordingRecovery::new(root, crate::recording::toolchain());
                if discard {
                    recovery.discard(&target, &identity).map(|_| ())
                } else {
                    let cancel = captures_media::CancelToken::default();
                    recovery
                        .recover(&target, &identity, &cancel, |_| {})
                        .map(|_| ())
                }
            })
            .await
            .unwrap_or_else(|_| Err("the recovery worker stopped".into()));
            let Some(state) = weak.upgrade() else { return };
            *state.recovery_busy.borrow_mut() = None;
            if let Err(error) = result {
                *state.recovery_error.borrow_mut() =
                    Some((id, history_view::recording_error_message(&error)));
            }
            // A recovered take joins History; either way the row changes.
            state.reload();
        });
    }
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class(class);
    label.set_xalign(0.);
    label
}

/// `.history-header`: Back to Preferences, title and lede, Delete all.
struct Header {
    root: gtk::Box,
    /// Title copy beside the actions; a column in a compact window.
    row: gtk::Box,
    back: gtk::Button,
    actions: gtk::Box,
    cancel: gtk::Button,
    delete_all: gtk::Button,
    delete_all_label: gtk::Label,
    error: gtk::Label,
}

impl Header {
    fn new() -> Header {
        let copy = history_view::copy();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("history-header-row");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 24);
        let heading = gtk::Box::new(gtk::Orientation::Vertical, 0);
        heading.set_hexpand(true);
        let (back, _, _) = icon_button(
            "chevron-left",
            copy.back_to_preferences,
            &["ui-btn", "ghost"],
        );
        back.set_halign(gtk::Align::Start);
        heading.append(&back);
        let title = label(copy.title, "history-title");
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        heading.append(&title);
        let lede = label(copy.lede, "history-lede");
        lede.set_wrap(true);
        lede.set_max_width_chars(60);
        lede.set_width_chars(1);
        // `max-width: 60ch`: the label's 60-char natural width caps it.
        heading.append(&MaxWidth::new(&lede, MaxWidth::NATURAL));
        row.append(&heading);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.set_valign(gtk::Align::End);
        let cancel = gtk::Button::with_label(copy.cancel);
        cancel.add_css_class("ui-btn");
        cancel.add_css_class("ghost");
        cancel.update_property(&[gtk::accessible::Property::Label(copy.cancel_label)]);
        let (delete_all, _, delete_all_label) =
            icon_button("trash", copy.delete_all, &["ui-btn", "danger"]);
        actions.append(&cancel);
        actions.append(&delete_all);
        row.append(&actions);
        root.append(&row);
        let error = label("", "history-error");
        error.set_wrap(true);
        error.set_accessible_role(gtk::AccessibleRole::Alert);
        Header {
            root,
            row,
            back,
            actions,
            cancel,
            delete_all,
            delete_all_label,
            error,
        }
    }
}

impl Header {
    /// `@media (max-width: 720px) .history-header`: a column, actions at
    /// the start, `gap: var(--s-5)`.
    fn set_compact(&self, compact: bool, gap: i32) {
        self.row.set_orientation(if compact {
            gtk::Orientation::Vertical
        } else {
            gtk::Orientation::Horizontal
        });
        self.row.set_spacing(if compact { gap } else { 24 });
        self.actions.set_halign(if compact {
            gtk::Align::Start
        } else {
            gtk::Align::Fill
        });
    }
}

/// Shipping `.recording-recovery-section`: heading, help, one row per
/// interrupted take, and an error whose row is gone.
struct Recovery {
    root: gtk::Box,
    rows: gtk::Box,
    error: gtk::Label,
}

impl Recovery {
    fn new(tokens: &Tokens) -> Recovery {
        let copy = history_view::copy();
        let gap = tokens.number("s-4") as i32;
        let root = gtk::Box::new(gtk::Orientation::Vertical, gap);
        root.add_css_class("recording-recovery-section");
        root.set_hexpand(true);
        let title = label(copy.recovery_title, "recording-recovery-title");
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        root.append(&title);
        let help = label(copy.recovery_help, "recording-recovery-help");
        help.set_wrap(true);
        root.append(&help);
        let rows = gtk::Box::new(gtk::Orientation::Vertical, gap);
        root.append(&rows);
        let error = label("", "settings-error");
        error.set_wrap(true);
        error.set_accessible_role(gtk::AccessibleRole::Alert);
        error.set_visible(false);
        root.append(&error);
        Recovery { root, rows, error }
    }
}

/// `.history-toolbar` filter pills with counts.
struct Toolbar {
    root: gtk::Box,
    buttons: Vec<(gtk::Button, gtk::Label)>,
}

impl Toolbar {
    fn new() -> Toolbar {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("history-toolbar");
        root.update_property(&[gtk::accessible::Property::Label(
            history_view::copy().filter_group_label,
        )]);
        let group = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        group.add_css_class("history-filter-group");
        group.set_halign(gtk::Align::Start);
        let buttons = Filter::ALL
            .into_iter()
            .map(|filter| {
                let button = gtk::Button::new();
                button.add_css_class("history-filter");
                let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                content.append(&gtk::Label::new(Some(filter.label())));
                let count = gtk::Label::new(Some("0"));
                count.add_css_class("count");
                content.append(&count);
                button.set_child(Some(&content));
                group.append(&button);
                (button, count)
            })
            .collect();
        root.append(&group);
        Toolbar { root, buttons }
    }
}

/// One recycled list row: the shared header/toolbar, a message, or a line
/// of cards. A card line holds cards only while it is within a screen of the
/// viewport; farther rows keep their height and hand their cards back to a
/// shared pool, so widget and texture counts follow the viewport, not the
/// list's retained rows.
struct Slot {
    outer: MaxWidth,
    inner: gtk::Box,
    row: Cell<Option<usize>>,
    cards: RefCell<Vec<Rc<CardView>>>,
    spacers: RefCell<Vec<gtk::Box>>,
}

impl Slot {
    fn new() -> Slot {
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        inner.set_homogeneous(true);
        Slot {
            outer: MaxWidth::centered(&inner, SHELL_MAX_WIDTH),
            inner,
            row: Cell::new(None),
            cards: RefCell::default(),
            spacers: RefCell::default(),
        }
    }

    fn clear(&self, state: &State) {
        self.depopulate(state);
        self.row.set(None);
        while let Some(child) = self.inner.first_child() {
            self.inner.remove(&child);
        }
        for class in ["history-grid-row", "last"] {
            self.inner.remove_css_class(class);
        }
        self.inner.set_spacing(0);
        self.inner.set_size_request(-1, -1);
    }

    fn bind(&self, state: &Rc<State>, key: Option<&str>) {
        self.clear(state);
        let Some(key) = key else { return };
        match key {
            "header" => reparent(&state.header.root, &self.inner),
            "toolbar" => reparent(&state.toolbar.root, &self.inner),
            "error" => reparent(&state.header.error, &self.inner),
            "recovery" => reparent(&state.recovery.root, &self.inner),
            "loading" | "empty" | "filtered-empty" => {
                self.inner.append(&empty_state(key));
            }
            row => {
                let row: usize = row
                    .strip_prefix("row:")
                    .and_then(|n| n.parse().ok())
                    .expect("row key");
                self.row.set(Some(row));
                self.inner.add_css_class("history-grid-row");
                if (row + 1) * state.columns.get() >= state.shown.borrow().len() {
                    self.inner.add_css_class("last");
                }
                self.inner
                    .set_spacing(history_view::GRID_GAP.round() as i32);
                // An empty row keeps a card's height until it is populated.
                self.inner
                    .set_size_request(-1, history_view::CARD_HEIGHT.round() as i32);
                state.rows_moved();
            }
        }
    }

    /// Attach cards for this row's entries, from the shared pool. Returns
    /// whether anything changed.
    fn populate(&self, state: &Rc<State>) -> bool {
        let Some(row) = self.row.get() else {
            return false;
        };
        if !self.cards.borrow().is_empty() {
            return false;
        }
        let columns = state.columns.get();
        let shown = state.shown.borrow();
        let start = (row * columns).min(shown.len());
        let end = (start + columns).min(shown.len());
        let items = state.items.borrow();
        let mut cards = self.cards.borrow_mut();
        for &index in &shown[start..end] {
            let card = state.pool.borrow_mut().pop().unwrap_or_else(|| {
                let card = CardView::new(state);
                state.cards.borrow_mut().push(Rc::downgrade(&card));
                card
            });
            card.bind(state, &items[index]);
            card.show_thumbnail(state);
            self.inner.append(&card.root);
            cards.push(card);
        }
        let mut spacers = self.spacers.borrow_mut();
        for slot in 0..columns - (end - start) {
            if spacers.len() <= slot {
                spacers.push(gtk::Box::new(gtk::Orientation::Vertical, 0));
            }
            // A spacer may still be here from an earlier pass.
            reparent(&spacers[slot], &self.inner);
        }
        true
    }

    /// Return this row's cards (and their thumbnails) to the pool. Returns
    /// whether anything changed.
    fn depopulate(&self, state: &State) -> bool {
        let changed = !self.cards.borrow().is_empty();
        for card in self.cards.borrow_mut().drain(..) {
            self.inner.remove(&card.root);
            card.unbind(state);
            state.pool.borrow_mut().push(card);
        }
        for spacer in self.spacers.borrow().iter() {
            if spacer.parent().is_some() {
                self.inner.remove(spacer);
            }
        }
        changed
    }
}

fn reparent(widget: &impl IsA<gtk::Widget>, parent: &gtk::Box) {
    if let Some(old) = widget.parent().and_downcast::<gtk::Box>() {
        old.remove(widget);
    }
    parent.append(widget);
}

/// `.history-empty`: icon, title and body.
fn empty_state(kind: &str) -> gtk::Box {
    let copy = history_view::copy();
    let (title, body) = match kind {
        "loading" => (copy.loading, None),
        "empty" => (copy.empty_title, Some(copy.empty_body)),
        _ => (
            "No captures in this filter",
            Some("Choose All to see your other captures."),
        ),
    };
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("history-empty");
    root.set_hexpand(true);
    root.set_valign(gtk::Align::Center);
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 0);
    inner.set_halign(gtk::Align::Center);
    inner.set_valign(gtk::Align::Center);
    inner.set_vexpand(true);
    let icon_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    icon_box.add_css_class("history-empty-icon");
    icon_box.set_halign(gtk::Align::Center);
    let icon = Icon::new("history", 26).with_stroke(1.6);
    icon.set_halign(gtk::Align::Center);
    icon.set_valign(gtk::Align::Center);
    icon.set_vexpand(true);
    icon_box.append(&icon);
    inner.append(&icon_box);
    let heading = gtk::Label::new(Some(title));
    heading.add_css_class("history-empty-title");
    heading.set_accessible_role(gtk::AccessibleRole::Heading);
    inner.append(&heading);
    if let Some(body) = body {
        let body = gtk::Label::new(Some(body));
        body.add_css_class("history-empty-body");
        inner.append(&body);
    }
    root.append(&inner);
    root
}

type CardCommand<'a> = dyn Fn(&Rc<State>, &Rc<CardView>, HistoryEntry) + 'a;

/// One `.history-card`, rebound to whichever entry its row shows.
struct CardView {
    id: RefCell<String>,
    root: gtk::Box,
    wrap: gtk::Overlay,
    open: gtk::Button,
    thumbnail: Thumbnail,
    delete: gtk::Button,
    missing: gtk::Label,
    date: gtk::Label,
    details: gtk::Label,
    warning: gtk::Label,
    actions: [(gtk::Button, Icon, gtk::Label); history_view::MAX_CARD_ACTIONS],
    action_size_group: gtk::SizeGroup,
    action_kinds: RefCell<Vec<CardAction>>,
    error: gtk::Label,
    /// A thumbnail request is in flight.
    loading: Cell<bool>,
}

impl CardView {
    fn new(state: &Rc<State>) -> Rc<CardView> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("history-card");
        root.set_overflow(gtk::Overflow::Hidden);
        root.set_hexpand(true);

        let wrap = glib::Object::builder::<gtk::Overlay>()
            .property("accessible-role", gtk::AccessibleRole::Group)
            .build();
        wrap.add_css_class("history-image-wrap");
        let open = gtk::Button::new();
        open.add_css_class("history-image-open");
        let thumbnail = Thumbnail::default();
        thumbnail.set_fill_width(true);
        thumbnail.set_hexpand(true);
        thumbnail.set_vexpand(true);
        open.set_child(Some(&thumbnail));
        open.set_tooltip_text(Some("Drag this capture into an editor or another app"));
        wrap.set_child(Some(&open));
        let missing = gtk::Label::new(Some(history_view::copy().missing));
        missing.add_css_class("history-missing-label");
        missing.set_halign(gtk::Align::Center);
        missing.set_valign(gtk::Align::Center);
        missing.set_can_target(false);
        wrap.add_overlay(&missing);
        let delete = gtk::Button::new();
        delete.add_css_class("history-delete");
        let trash = Icon::new("trash", 16).with_stroke(1.7);
        delete.set_child(Some(&trash));
        delete.set_halign(gtk::Align::End);
        delete.set_valign(gtk::Align::Start);
        wrap.add_overlay(&delete);
        thumbnail.set_frost(Some(&delete));
        root.append(&wrap);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 4);
        body.add_css_class("history-card-body");
        let date = label("", "history-date");
        date.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let details = label("", "history-details");
        let warning = label("", "history-warning");
        let actions_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions_box.add_css_class("history-actions");
        let action_size_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let actions = [
            icon_button("edit", "Edit", &["ui-btn", "primary"]),
            icon_button("copy", "Copy", &["ui-btn"]),
            icon_button("restore", "Restore", &["ui-btn"]),
        ];
        for (button, _, text) in &actions {
            text.set_ellipsize(gtk::pango::EllipsizeMode::End);
            actions_box.append(button);
        }
        let error = label("", "history-card-error");
        error.set_wrap(true);
        error.set_accessible_role(gtk::AccessibleRole::Alert);
        body.append(&date);
        body.append(&details);
        body.append(&warning);
        body.append(&actions_box);
        body.append(&error);
        root.append(&body);

        let card = Rc::new(CardView {
            id: RefCell::default(),
            root,
            wrap,
            open,
            thumbnail,
            delete,
            missing,
            date,
            details,
            warning,
            actions,
            action_size_group,
            action_kinds: RefCell::default(),
            error,
            loading: Cell::new(false),
        });
        card.connect(state);
        card
    }

    fn connect(self: &Rc<Self>, state: &Rc<State>) {
        let (weak_card, weak_state) = (Rc::downgrade(self), Rc::downgrade(state));
        let with = move |f: &CardCommand<'_>| {
            let (Some(state), Some(card)) = (weak_state.upgrade(), weak_card.upgrade()) else {
                return;
            };
            let id = card.id.borrow().clone();
            if let Some(entry) = state.entry(&id) {
                f(&state, &card, entry);
            }
        };
        let with = Rc::new(with);
        // Track the last interacted card so Ctrl+C works even after clicking
        // the card body rather than focusing a button.
        let select = gtk::GestureClick::new();
        select.set_propagation_phase(gtk::PropagationPhase::Capture);
        let on_select = with.clone();
        select.connect_pressed(move |_, _, _, _| {
            on_select(&|state, _, entry| {
                *state.selected.borrow_mut() = Some(entry.id);
            });
        });
        self.root.add_controller(select);
        for (slot, (button, _, _)) in self.actions.iter().enumerate() {
            let with = with.clone();
            button.connect_clicked(move |_| {
                with(&|state, card, entry| {
                    let action = card.action_kinds.borrow().get(slot).copied();
                    if let Some(action) = action {
                        run_action(state, &entry, action);
                    }
                });
            });
        }
        let open = with.clone();
        self.open.connect_clicked(move |_| {
            open(&|state, card, entry| {
                if !card.action_kinds.borrow().is_empty() {
                    run_action(state, &entry, CardAction::Edit);
                }
            });
        });
        let delete = with.clone();
        self.delete.connect_clicked(move |_| {
            delete(&|state, _, entry| state.delete(&entry.id));
        });
        // Secondary click: the card's shipping command menu.
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_SECONDARY);
        let menu = with.clone();
        click.connect_pressed(move |gesture, _, x, y| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            menu(&|state, card, entry| card.show_menu(state, &entry, x, y));
        });
        self.root.add_controller(click);
        // Drag the capture's file out, like shipping's OS file drag.
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::COPY);
        let source = with.clone();
        let grab = Rc::new(Cell::new((0., 0.)));
        let at = grab.clone();
        drag.connect_prepare(move |_, x, y| {
            at.set((x, y));
            let file = RefCell::new(None);
            source(&|state, card, entry| {
                if card.action_kinds.borrow().is_empty() {
                    return;
                }
                let path = drag_path(&state.root, &entry);
                *file.borrow_mut() = Some(gio::File::for_path(path));
            });
            let uri = file.into_inner()?.uri();
            Some(gdk::ContentProvider::for_bytes(
                "text/uri-list",
                &glib::Bytes::from_owned(format!("{uri}\r\n").into_bytes()),
            ))
        });
        // Shipping drags the capture's own image (its 284 × 160 drag
        // preview), not a generic file icon.
        let weak_card = Rc::downgrade(self);
        drag.connect_drag_begin(move |source, _| {
            crate::live::file_drag(true);
            let Some(card) = weak_card.upgrade() else {
                return;
            };
            if !card.thumbnail.has_texture() {
                return;
            }
            let still = gtk::WidgetPaintable::new(Some(&card.thumbnail)).current_image();
            let (width, height) = (
                f64::from(still.intrinsic_width().max(1)),
                f64::from(still.intrinsic_height().max(1)),
            );
            let scale = (284. / width).min(160. / height).min(1.);
            let snapshot = gtk::Snapshot::new();
            still.snapshot(&snapshot, width * scale, height * scale);
            let icon = snapshot.to_paintable(None);
            let (x, y) = grab.get();
            let (hot_x, hot_y) = ((x * scale) as i32, (y * scale) as i32);
            source.set_icon(icon.as_ref(), hot_x, hot_y);
            crate::live::set_file_drag_preview(Some(crate::live::DragPreviewGeometry {
                width: width * scale,
                height: height * scale,
                hot_x: f64::from(hot_x),
                hot_y: f64::from(hot_y),
            }));
        });
        drag.connect_drag_end(|_, _, _| crate::live::file_drag(false));
        self.open.add_controller(drag);
    }

    fn set_in_size_group(&self, button: &gtk::Button, grouped: bool) {
        let present = self
            .action_size_group
            .widgets()
            .iter()
            .any(|widget| widget == button.upcast_ref::<gtk::Widget>());
        if grouped && !present {
            self.action_size_group.add_widget(button);
        } else if !grouped && present {
            self.action_size_group.remove_widget(button);
        }
    }

    fn bind(self: &Rc<Self>, state: &Rc<State>, item: &Item) {
        let card = &item.card;
        let previous = self.id.replace(item.entry.id.clone());
        if previous != item.entry.id {
            state.thumbnails.release(&previous);
            self.thumbnail.set_texture(None);
            self.loading.set(false);
        }
        self.date.set_label(&card.date);
        self.details.set_label(&card.details);
        self.warning.set_visible(card.warning.is_some());
        self.warning
            .set_label(card.warning.as_deref().unwrap_or_default());
        self.missing.set_visible(card.missing);
        set_class(&self.wrap, "history-image-missing", card.missing);
        self.thumbnail
            .update_property(&[gtk::accessible::Property::Label(card.image_label)]);
        self.open
            .update_property(&[gtk::accessible::Property::Label(
                card.open_label.unwrap_or(card.image_label),
            )]);
        *self.action_kinds.borrow_mut() = card.actions.clone();
        let actions_box = self.actions[0].0.parent().expect("actions box");
        actions_box.set_visible(!card.actions.is_empty());
        for (slot, (button, _, text)) in self.actions.iter().enumerate() {
            let Some(&action) = card.actions.get(slot) else {
                button.set_visible(false);
                self.set_in_size_group(button, false);
                continue;
            };
            button.set_visible(true);
            let icon_only = action.icon_only();
            button.set_hexpand(!icon_only);
            set_class(button, "icon-only", icon_only);
            text.set_visible(!icon_only);
            self.set_in_size_group(button, !icon_only);
            button.set_tooltip_text(action.tooltip());
            set_class(button, "primary", action == CardAction::Edit);
        }
        self.restyle_with_card(state, &item.entry.id, card);
    }

    fn unbind(&self, state: &State) {
        let id = self.id.take();
        state.thumbnails.release(&id);
        self.thumbnail.set_texture(None);
        self.loading.set(false);
    }

    /// Load this card's thumbnail (it is near the viewport).
    fn show_thumbnail(self: &Rc<Self>, state: &Rc<State>) {
        if self.thumbnail.has_texture() || self.loading.get() {
            return;
        }
        self.loading.set(true);
        let weak = Rc::downgrade(self);
        let id = self.id.borrow().clone();
        let scale = self.root.scale_factor().max(1);
        let width = state.column_width.get().ceil() as i32;
        // Decoded at the card's width, capping height to 3× width so ultra-tall
        // portrait captures don't allocate ~11 MB per clipped card viewport.
        let width = width.max(1) * scale;
        let size = (width, width * 3);
        let key = id.clone();
        state
            .thumbnails
            .request(&state.root, &key, size, move |texture| {
                if let Some(card) = weak.upgrade()
                    && *card.id.borrow() == id
                {
                    card.loading.set(false);
                    if let Some(texture) = texture {
                        card.thumbnail.set_texture(Some(texture));
                    }
                }
            });
    }

    /// Busy/done action feedback, delete confirmation, and inline errors.
    fn restyle(&self, state: &State) {
        let id = self.id.borrow();
        let items = state.items.borrow();
        let Some(item) = items.iter().find(|item| item.entry.id == *id) else {
            return;
        };
        self.restyle_with_card(state, &id, &item.card);
    }

    fn restyle_with_card(&self, state: &State, id: &str, card: &Card) {
        let busy = state.card_busy.borrow().get(id).copied();
        let done = state.card_done.borrow().get(id).map(|(action, _)| *action);
        let idle = busy.is_none();
        self.open.set_sensitive(idle && card.open_label.is_some());
        self.delete.set_sensitive(idle);
        for (slot, (button, icon, text)) in self.actions.iter().enumerate() {
            let Some(&action) = card.actions.get(slot) else {
                continue;
            };
            let is_done = done == Some(action) && action.done_label().is_some();
            let is_busy = busy == Some(action);
            let label = if is_done {
                action.done_label().unwrap()
            } else if is_busy {
                action.busy_label()
            } else {
                action.label()
            };
            let icon_name = if is_done {
                Some("check")
            } else {
                action
                    .icon()
                    .filter(|_| !(is_busy && action == CardAction::SaveFile))
            };
            icon.set_visible(icon_name.is_some());
            if let Some(name) = icon_name {
                icon.set_name(name);
            }
            if !action.icon_only() {
                text.set_label(label);
            }
            button.update_property(&[gtk::accessible::Property::Label(label)]);
            button.set_sensitive(idle);
        }
        let confirming = state
            .confirming
            .borrow()
            .as_ref()
            .is_some_and(|(armed, _)| *armed == *id);
        set_class(&self.delete, "confirm", confirming);
        let (label, title) = if confirming {
            (card.delete_confirm_label, card.delete_confirm_title)
        } else {
            (card.delete_label, card.delete_label)
        };
        self.delete
            .update_property(&[gtk::accessible::Property::Label(label)]);
        self.delete.set_tooltip_text(Some(title));
        let error = state.card_errors.borrow().get(id).cloned();
        self.error.set_visible(error.is_some());
        self.error.set_label(error.as_deref().unwrap_or_default());
    }

    fn show_menu(self: &Rc<Self>, state: &Rc<State>, entry: &HistoryEntry, x: f64, y: f64) {
        let card = state
            .items
            .borrow()
            .iter()
            .find(|item| item.entry.id == entry.id)
            .map(|item| item.card.clone());
        let Some(card) = card else { return };
        let busy = state.deleting_all.get() || state.card_busy.borrow().contains_key(&entry.id);
        let menu = gtk::Popover::new();
        menu.add_css_class("captures-menu");
        menu.set_has_arrow(false);
        let menu_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        menu.set_child(Some(&menu_box));
        menu.set_parent(&self.root);
        // A fresh popover per menu, removed once it closes.
        menu.connect_closed(|menu| {
            let menu = menu.clone();
            glib::idle_add_local_once(move || menu.unparent());
        });
        let had_actions = !card.menu.is_empty();
        for action in card.menu {
            let button = gtk::Button::with_label(action.label());
            button.add_css_class("menu-item");
            button.set_sensitive(!busy);
            if let Some(label) = button.child().and_downcast::<gtk::Label>() {
                label.set_xalign(0.);
            }
            let weak_state = Rc::downgrade(state);
            let entry = entry.clone();
            let popover = menu.downgrade();
            button.connect_clicked(move |_| {
                if let Some(menu) = popover.upgrade() {
                    menu.popdown();
                }
                let Some(state) = weak_state.upgrade() else {
                    return;
                };
                run_action(&state, &entry, action);
            });
            menu_box.append(&button);
        }
        if had_actions {
            let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
            sep.add_css_class("menu-separator");
            menu_box.append(&sep);
        }
        let delete_label = if state
            .confirming
            .borrow()
            .as_ref()
            .is_some_and(|(armed, _)| armed == &entry.id)
        {
            card.delete_confirm_label
        } else {
            card.delete_label
        };
        let delete_button = gtk::Button::with_label(delete_label);
        delete_button.add_css_class("menu-item");
        delete_button.set_sensitive(!busy);
        if let Some(label) = delete_button.child().and_downcast::<gtk::Label>() {
            label.set_xalign(0.);
        }
        let weak_state = Rc::downgrade(state);
        let id = entry.id.clone();
        let popover = menu.downgrade();
        delete_button.connect_clicked(move |_| {
            if let Some(menu) = popover.upgrade() {
                menu.popdown();
            }
            if let Some(state) = weak_state.upgrade() {
                state.delete(&id);
            }
        });
        menu_box.append(&delete_button);
        menu.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        menu.popup();
    }
}

/// Files handed to drags, by capture (shipping `prepared_drag_artifact_id`,
/// macOS `PreparedDrags`, Windows `drag::prepared_artifact`), so a capture
/// dropped into an editor as a layer keeps its "In editor" presence. Keyed by
/// canonical path; the editor's import worker reads it.
static PREPARED: std::sync::Mutex<Vec<(PathBuf, String)>> = std::sync::Mutex::new(Vec::new());

/// The capture a dropped file was prepared from, if Captures dragged it.
pub fn prepared_artifact(path: &Path) -> Option<String> {
    let path = std::fs::canonicalize(path).ok()?;
    let prepared = PREPARED.lock().ok()?;
    prepared
        .iter()
        .rev()
        .find(|(prepared, _)| *prepared == path)
        .map(|(_, id)| id.clone())
}

/// The file a drag out of History or a mini preview offers: a screenshot's
/// unsaved editor edits, exported by `preview_drag::prepare`, when its draft
/// has them; otherwise the capture itself. Either is recorded as that
/// capture's (`prepared_artifact`).
pub fn drag_path(root: &Path, entry: &HistoryEntry) -> PathBuf {
    let drafts = root.with_file_name("editor-drafts");
    let path = if !entry.kind.is_recording()
        && captures_history::editor_draft::render_path(&drafts, &entry.id).is_some()
        && let Ok(path) = captures_app::preview_drag::prepare(root, &entry.id)
    {
        path
    } else {
        media_path(root, entry)
    };
    if let (Ok(canonical), Ok(mut prepared)) = (std::fs::canonicalize(&path), PREPARED.lock()) {
        prepared.retain(|(known, _)| *known != canonical);
        prepared.push((canonical, entry.id.clone()));
        const MAX_PREPARED: usize = 64;
        if prepared.len() > MAX_PREPARED {
            let overflow = prepared.len() - MAX_PREPARED;
            prepared.drain(..overflow);
        }
    }
    path
}

pub fn media_path(root: &Path, entry: &HistoryEntry) -> PathBuf {
    if entry.kind.is_recording() {
        entry
            .recording_media_path(root)
            .unwrap_or_else(|| root.join(&entry.id))
    } else {
        root.join(&entry.id).join("capture.png")
    }
}

fn run_action(state: &Rc<State>, entry: &HistoryEntry, action: CardAction) {
    if state.card_busy.borrow().contains_key(&entry.id) {
        return;
    }
    *state.selected.borrow_mut() = Some(entry.id.clone());
    state.card_errors.borrow_mut().remove(&entry.id);
    state.restyle_cards();
    match action {
        CardAction::Edit => (state.actions.edit)(entry),
        CardAction::Restore => match (state.actions.restore)(entry) {
            Ok(()) => state.set_card_done(&entry.id, CardAction::Restore),
            Err(error) => {
                state
                    .card_errors
                    .borrow_mut()
                    .insert(entry.id.clone(), error);
                state.restyle_cards();
            }
        },
        CardAction::Copy => {
            let fallback = media_path(&state.root, entry);
            let path = if entry.kind.is_recording() {
                fallback
            } else {
                captures_app::screenshot_media_path(&state.root, &entry.id, &fallback)
            };
            let id = entry.id.clone();
            state.clear_card_done(&id);
            state.card_busy.borrow_mut().insert(id.clone(), action);
            state.restyle_cards();
            let weak_state = Rc::downgrade(state);
            glib::spawn_future_local(async move {
                // Prefer the shared arboard path (works on X11 and wlroots
                // Wayland without an input serial and updates the preview
                // stack's clipboard chip), falling back to GDK's clipboard on
                // compositors without wlr-data-control.
                let copied = match crate::capture::copy_image(path.clone()).await {
                    Ok(_) => Ok(()),
                    Err(arboard_error) => {
                        let texture = gio::spawn_blocking(move || {
                            gdk::Texture::from_filename(&path).map_err(|e| e.to_string())
                        })
                        .await
                        .unwrap_or_else(|_| Err("the copy worker stopped".into()));
                        match (texture, gdk::Display::default()) {
                            (Ok(texture), Some(display)) => {
                                display.clipboard().set_texture(&texture);
                                Ok(())
                            }
                            (Err(error), _) => Err(error),
                            (Ok(_), None) => Err(arboard_error),
                        }
                    }
                };
                let Some(state) = weak_state.upgrade() else {
                    return;
                };
                state.card_busy.borrow_mut().remove(&id);
                match copied {
                    Ok(()) => state.set_card_done(&id, CardAction::Copy),
                    Err(error) => {
                        state
                            .card_errors
                            .borrow_mut()
                            .insert(id, format!("Couldn’t copy the image: {error}"));
                        state.restyle_cards();
                    }
                }
            });
        }
        CardAction::CopyFile => {
            let (root, id) = (state.root.clone(), entry.id.clone());
            state.clear_card_done(&id);
            state.card_busy.borrow_mut().insert(id.clone(), action);
            state.restyle_cards();
            let weak_state = Rc::downgrade(state);
            glib::spawn_future_local(async move {
                // The saved export, or a History copy that outlives the entry.
                let prepared = gio::spawn_blocking({
                    let id = id.clone();
                    move || {
                        captures_app::preview_drag::prepare(&root, &id).map_err(|e| e.to_string())
                    }
                })
                .await
                .unwrap_or_else(|_| Err("the copy worker stopped".into()));
                let Some(state) = weak_state.upgrade() else {
                    return;
                };
                state.card_busy.borrow_mut().remove(&id);
                match prepared.and_then(|path| copy_file(&path)) {
                    Ok(()) => state.set_card_done(&id, CardAction::CopyFile),
                    Err(error) => {
                        state
                            .card_errors
                            .borrow_mut()
                            .insert(id, format!("Couldn’t copy the recording: {error}"));
                        state.restyle_cards();
                    }
                }
            });
        }
        // Shipping `save_recording_artifact`, and for a screenshot the
        // shared save macOS, Windows and the previews' Save file use:
        // publish into the Captures folder (screenshots in the format
        // setting), after which the card offers Show in Folder.
        CardAction::SaveFile | CardAction::SaveImage => {
            let (directory, format) = (state.actions.destination)();
            let (root, id) = (state.root.clone(), entry.id.clone());
            let request = if action == CardAction::SaveImage {
                captures_app::Request::SaveScreenshot {
                    root,
                    id: id.clone(),
                    directory,
                    format,
                }
            } else {
                captures_app::Request::SaveRecording {
                    root,
                    id: id.clone(),
                    directory,
                }
            };
            state.clear_card_done(&id);
            state.card_busy.borrow_mut().insert(id.clone(), action);
            state.restyle_cards();
            let weak_state = Rc::downgrade(state);
            glib::spawn_future_local(async move {
                let result = gio::spawn_blocking(move || captures_app::execute(request))
                    .await
                    .map_err(|_| "the save worker stopped".to_owned())
                    .and_then(|result| result.map_err(|error| error.to_string()));
                let Some(state) = weak_state.upgrade() else {
                    return;
                };
                state.card_busy.borrow_mut().remove(&id);
                match result {
                    Ok(captures_app::Response::Saved { path, .. }) => {
                        (state.actions.on_saved)(&id, &path.to_string_lossy());
                        state.reload();
                    }
                    Ok(_) => state.reload(),
                    Err(error) => {
                        state
                            .card_errors
                            .borrow_mut()
                            .insert(id, format!("Couldn’t save: {error}"));
                        state.restyle_cards();
                    }
                }
            });
        }
        CardAction::ShowInFolder => {
            let path = entry
                .saved_path
                .as_ref()
                .map(PathBuf::from)
                .unwrap_or_else(|| media_path(&state.root, entry));
            reveal(&path);
        }
    }
}

/// Put a file itself on the clipboard, as a file manager's Copy does:
/// `text/uri-list` for most apps and KDE, and GNOME Files'
/// `x-special/gnome-copied-files`, which GTK does not offer on its own.
pub fn copy_file(path: &Path) -> Result<(), String> {
    let display = gdk::Display::default().ok_or("no display")?;
    let uri = gio::File::for_path(path).uri();
    let provider = gdk::ContentProvider::new_union(&[
        gdk::ContentProvider::for_bytes(
            "text/uri-list",
            &glib::Bytes::from_owned(format!("{uri}\r\n").into_bytes()),
        ),
        gdk::ContentProvider::for_bytes(
            "x-special/gnome-copied-files",
            &glib::Bytes::from_owned(format!("copy\n{uri}").into_bytes()),
        ),
    ]);
    display
        .clipboard()
        .set_content(Some(&provider))
        .map_err(|e| e.to_string())
}

/// Select the file in the desktop's file manager
/// (`org.freedesktop.FileManager1.ShowItems`), or open its folder.
pub fn reveal(path: &Path) {
    let uri = gio::File::for_path(path).uri();
    let folder = path
        .parent()
        .map(|parent| gio::File::for_path(parent).uri());
    gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
        let open_folder = move || {
            if let Some(folder) = folder {
                let _ = gio::AppInfo::launch_default_for_uri(&folder, gio::AppLaunchContext::NONE);
            }
        };
        let Ok(bus) = bus else {
            open_folder();
            return;
        };
        bus.call(
            Some("org.freedesktop.FileManager1"),
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1",
            "ShowItems",
            Some(&(vec![uri.to_string()], "").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            2_000,
            gio::Cancellable::NONE,
            move |result| {
                if result.is_err() {
                    open_folder();
                }
            },
        );
    });
}

type Ready = Box<dyn FnOnce(Option<gdk::Texture>)>;

/// Thumbnail textures decoded off the UI thread at display size, with a
/// small LRU so scrolling back does not decode again.
#[derive(Default)]
struct Thumbnails {
    cache: RefCell<VecDeque<(String, gdk::Texture)>>,
    /// Ids a bound card still shows; workers skip anything scrolled away.
    wanted: Arc<Mutex<HashSet<String>>>,
    waiting: RefCell<HashMap<String, (u64, Vec<Ready>)>>,
    generation: Cell<u64>,
}

impl Thumbnails {
    fn request(
        self: &Rc<Self>,
        root: &Path,
        id: &str,
        (width, height): (i32, i32),
        ready: impl FnOnce(Option<gdk::Texture>) + 'static,
    ) {
        let id = id.to_owned();
        {
            let mut cache = self.cache.borrow_mut();
            if let Some(index) = cache.iter().position(|(key, _)| *key == id) {
                let hit = cache.remove(index).expect("indexed");
                ready(Some(hit.1.clone()));
                cache.push_front(hit);
                return;
            }
        }
        self.wanted.lock().expect("wanted").insert(id.clone());
        let mut waiting = self.waiting.borrow_mut();
        if let Some((_, callbacks)) = waiting.get_mut(&id) {
            callbacks.push(Box::new(ready));
            return;
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        waiting.insert(id.clone(), (generation, vec![Box::new(ready)]));
        drop(waiting);
        let path = root.join(&id).join("preview.png");
        let wanted = self.wanted.clone();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let key = id.clone();
            let decoded = gio::spawn_blocking(move || {
                if !wanted.lock().expect("wanted").contains(&key) {
                    return None;
                }
                let pixbuf =
                    gdk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, width, height, true).ok()?;
                Some(gdk::Texture::for_pixbuf(&pixbuf))
            })
            .await
            .ok()
            .flatten();
            let Some(thumbnails) = weak.upgrade() else {
                return;
            };
            let callbacks = {
                let mut waiting = thumbnails.waiting.borrow_mut();
                if waiting
                    .get(&id)
                    .is_some_and(|(active, _)| *active == generation)
                {
                    waiting.remove(&id).map(|(_, callbacks)| callbacks)
                } else {
                    None
                }
            };
            if let Some(texture) = decoded {
                let mut cache = thumbnails.cache.borrow_mut();
                if let Some(pos) = cache.iter().position(|(key, _)| *key == id) {
                    cache.remove(pos);
                }
                cache.push_front((id, texture.clone()));
                cache.truncate(THUMBNAIL_CACHE);
                drop(cache);
                for ready in callbacks.into_iter().flatten() {
                    ready(Some(texture.clone()));
                }
            } else {
                for ready in callbacks.into_iter().flatten() {
                    ready(None);
                }
            }
        });
    }

    fn release(&self, id: &str) {
        if !id.is_empty() {
            self.wanted.lock().expect("wanted").remove(id);
            self.waiting.borrow_mut().remove(id);
        }
    }

    fn forget(&self, id: &str) {
        self.release(id);
        self.cache.borrow_mut().retain(|(key, _)| key != id);
    }

    fn clear(&self) {
        self.cache.borrow_mut().clear();
    }
}
