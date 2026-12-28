//! Floating mini previews (`?view=thumbnail`): History's Restore brings a
//! capture back as a card in one undecorated stack window. Cards follow
//! `styles/mini-preview.css`: a cover thumbnail with its size chip, and on
//! hover or keyboard focus a dimmed, blurred image under Close, Delete, Edit,
//! Copy and Save file (Show in Folder once saved). Membership and copy come
//! from `captures_app::preview`; only the hovered card redraws. A card's
//! image drags its file out, its slot posed in the chosen
//! `preview_drag_style`; a mostly vertical drag reorders the stack.
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use captures_app::preview::{self, PreviewDropLanding, PreviewStack};
use captures_app::preview_chrome::{self, EditorPresence};
use captures_app::preview_drag_style::{self as drag_style, DragEnd, DragStyle, PressIntent};
use captures_app::preview_motion::ExitKind;
use captures_history::HistoryEntry;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, graphene};

use crate::history::{drag_path, media_path, reveal};
use crate::tokens::Tokens;
use crate::widgets::{Icon, Thumbnail, icon_button};

pub(crate) mod pile;
pub(crate) use pile::draw_imprint;
use pile::{Imprint, Pile, PileCard};
#[cfg(feature = "layer-shell")]
pub(crate) mod layer_shell;
#[cfg(feature = "x11")]
pub(crate) mod x11;

pub const TITLE: &str = "Captures Previews";
/// Shipping's eight-point radial threshold before a press on the collapsed
/// pile carries it instead of expanding it.
const STACK_DRAG_THRESHOLD: f64 = 8.;

pub struct Actions {
    pub edit: Box<dyn Fn(&HistoryEntry)>,
    /// A preview's Delete removed a History entry from disk.
    pub changed: Box<dyn Fn()>,
    /// Whether an editor window is open on this artifact.
    pub editing: Box<dyn Fn(&str) -> bool>,
    /// The stack emptied and all exit animations finished, so the host can
    /// destroy the hidden preview window and release its renderer surface.
    pub empty: Rc<dyn Fn()>,
}

pub struct Previews {
    pub window: gtk::ApplicationWindow,
    state: Rc<State>,
}

struct Card {
    entry: HistoryEntry,
    /// The exported file once Save file wrote one (it is also recorded in
    /// History), so the primary action becomes Show in Folder.
    saved_path: RefCell<Option<String>>,
    /// Save file, or Show in Folder once saved.
    primary: gtk::Button,
    top: gtk::Box,
    close: gtk::Button,
    delete_btn: gtk::Button,
    deleting: Cell<bool>,
    root: gtk::Overlay,
    dim: gtk::Box,
    image: Thumbnail,
    /// Shipping `.clipboard-confirmation` (check and "Copied to
    /// clipboard") while the clipboard holds this capture, or a brief
    /// error.
    chip: gtk::Box,
    chip_icon: Icon,
    chip_label: gtk::Label,
    /// The newest brief error on the chip; 0 when none shows.
    toast: Cell<u64>,
    /// `.thumbnail-meta .warning` beside the size (`card_warning`).
    warning: gtk::Label,
    /// The clipboard holds this capture: Copy hides behind the chip.
    clipboard: Cell<bool>,
    /// The last copy of this capture failed ("Clipboard unavailable").
    copy_failed: Cell<bool>,
    copy: Option<gtk::Button>,
    /// Hover-only controls; untargetable while hidden, as shipping's
    /// `pointer-events: none` overlays.
    controls: Vec<gtk::Button>,
    /// Shipping's `.thumbnail-editor-control` (opens or focuses the screenshot
    /// or recording editor).
    edit: EditControl,
    hovered: Cell<bool>,
    focused: Cell<bool>,
    /// Shipping's stale-pointer hover lock: a card that appears, or settles
    /// after a Close or Delete, under a resting pointer stays at rest until
    /// the pointer really moves.
    lock_origin: Cell<Option<(f64, f64)>>,
    hover_unlocked: Cell<bool>,
    /// Playing its exit: the look stays as it was when the exit began.
    exiting: Cell<bool>,
    /// Its file is out of the stack until the drag's end has played.
    held: Cell<bool>,
    /// A card is carried within the stack: no card shows hover chrome.
    quiet: Rc<Cell<bool>>,
    imprint: Imprint,
}

struct State {
    history_root: PathBuf,
    /// Save file writes to the configured folder and format, as shipping.
    settings_file: PathBuf,
    window: gtk::ApplicationWindow,
    stack: RefCell<PreviewStack>,
    cards: RefCell<Vec<Rc<Card>>>,
    pile: Pile,
    controls: gtk::Box,
    clear: gtk::Button,
    minimize: gtk::Button,
    actions: Actions,
    /// The current file drag landed on this stack, at this pile y.
    self_drop: Cell<Option<f64>>,
    placement: Cell<captures_settings::MiniPreviewPlacement>,
    /// A carried pile's origin and the corner it now expands from, until
    /// the stack empties (shipping's session-only dragged origin).
    dragged: Cell<
        Option<(
            preview::ThumbnailStackOrigin,
            captures_settings::MiniPreviewPlacement,
        )>,
    >,
    #[cfg(feature = "x11")]
    placer: Option<Rc<x11::Placer>>,
    /// The window is a wlr-layer-shell surface (wlroots, KDE).
    #[cfg(feature = "layer-shell")]
    layered: bool,
    /// For each card's drag imprint (the fixed glass palette).
    tokens: Tokens,
    /// Shared with every card: a reorder is running.
    quiet: Rc<Cell<bool>>,
    /// The capture whose copy holds the clipboard, and that copy's id.
    clipboard: RefCell<Option<(String, u64)>>,
    /// A file drag a reorder handed off, kept alive until it ends.
    handed_off: RefCell<Option<gdk::Drag>>,
}

fn icon_control(icon: &str, label: &str, classes: &[&str]) -> gtk::Button {
    let button = gtk::Button::new();
    // Shipping `button { cursor: pointer }`.
    button.set_cursor_from_name(Some("pointer"));
    for class in classes {
        button.add_css_class(class);
    }
    button.set_child(Some(&Icon::new(icon, 16).with_stroke(1.8)));
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}

pub fn build(
    app: &gtk::Application,
    tokens: &Tokens,
    placement: captures_settings::MiniPreviewPlacement,
    history_root: PathBuf,
    settings_file: PathBuf,
    actions: Actions,
) -> Previews {
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title(TITLE)
        .decorated(false)
        .resizable(false)
        .build();
    window.add_css_class("captures");
    window.add_css_class("preview-stack-window");
    #[cfg(feature = "layer-shell")]
    let layered = layer_shell::init(&window);

    // The shared control gutter beside the stack's anchored edge.
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let clear = icon_control(
        "close",
        preview::STACK_CLEAR_ALL_LABEL,
        &["preview-stack-control"],
    );
    clear.set_tooltip_text(Some(preview::STACK_CLEAR_ALL_TOOLTIP));
    let minimize = icon_control(
        "preview-stack",
        preview::STACK_MINIMIZE_LABEL,
        &["preview-stack-control"],
    );
    for button in [&clear, &minimize] {
        button.set_valign(gtk::Align::Center);
        controls.append(button);
    }
    let pile = Pile::new(tokens, &controls);
    pile.update_property(&[gtk::accessible::Property::Label("Previews")]);
    pile.set_top_anchor(placement.is_top());
    pile.set_right_anchor(placement.is_right());
    window.set_child(Some(&pile));

    let state = Rc::new(State {
        history_root,
        settings_file,
        window: window.clone(),
        stack: RefCell::default(),
        cards: RefCell::default(),
        pile: pile.clone(),
        controls: controls.clone(),
        clear: clear.clone(),
        minimize: minimize.clone(),
        actions,
        self_drop: Cell::new(None),
        placement: Cell::new(placement),
        dragged: Cell::new(None),
        #[cfg(feature = "x11")]
        placer: x11::Placer::new(&gtk::prelude::WidgetExt::display(&window)).map(Rc::new),
        #[cfg(feature = "layer-shell")]
        layered,
        tokens: tokens.clone(),
        quiet: Rc::default(),
        clipboard: RefCell::default(),
        handed_off: RefCell::default(),
    });
    state.sync_anchors();
    let weak = Rc::downgrade(&state);
    crate::capture::watch_clipboard(move |copy| {
        if let Some(state) = weak.upgrade() {
            state.clipboard_replaced(copy);
        }
    });
    #[cfg(feature = "x11")]
    place_on_x11(&state);
    carry_pile(&state);
    reorder_cards(&state);
    let weak = Rc::downgrade(&state);
    pile.connect_dropped(move |id| {
        if let Some(state) = weak.upgrade() {
            // The slot has closed: the card leaves without a streak, and
            // the stack shrinks in this frame with nothing moving.
            state.leave(id, None);
        }
    });
    let weak = Rc::downgrade(&state);
    pile.connect_returned(move |id| {
        if let Some(state) = weak.upgrade()
            && let Some(card) = state.card_by_id(id)
        {
            card.held.set(false);
            card.refresh();
        }
    });
    let weak = Rc::downgrade(&state);
    pile.connect_reordered(move |id, to| {
        if let Some(state) = weak.upgrade() {
            state.stack.borrow_mut().move_card(id, to);
            state.quiet.set(false);
            for card in state.cards.borrow().iter() {
                if !state.pile.is_dragging(&card.entry.id) {
                    card.held.set(false);
                }
                card.refresh();
            }
        }
    });
    let weak = Rc::downgrade(&state);
    pile.connect_reorder_abandoned(move || {
        if let Some(state) = weak.upgrade() {
            state.quiet.set(false);
            for card in state.cards.borrow().iter() {
                card.image.set_cursor_from_name(Some("grab"));
                if !state.pile.is_dragging(&card.entry.id) {
                    card.held.set(false);
                }
                card.refresh();
            }
        }
    });
    let weak = Rc::downgrade(&state);
    clear.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            state.clear_all();
        }
    });
    let weak = Rc::downgrade(&state);
    pile.connect_exited(move || {
        if let Some(state) = weak.upgrade() {
            state.relayout();
        }
    });
    // A card's file back over the stack shows the card in the slot under
    // the pointer, and dropped there moves it to that slot. Only accept
    // drags started from this preview stack (not History or other windows).
    let drop = gtk::DropTargetAsync::new(None, gdk::DragAction::COPY);
    let weak = Rc::downgrade(&state);
    drop.connect_accept(move |_, drop| {
        drop.drag().is_some()
            && weak
                .upgrade()
                .is_some_and(|state| state.pile.has_active_drag())
    });
    let weak = Rc::downgrade(&state);
    let over = move |_: &gtk::DropTargetAsync, _: &gdk::Drop, _: f64, y: f64| {
        if let Some(state) = weak.upgrade() {
            state.pile.drag_out_hover(Some(y));
        }
        gdk::DragAction::COPY
    };
    drop.connect_drag_enter(over.clone());
    drop.connect_drag_motion(over);
    let weak = Rc::downgrade(&state);
    drop.connect_drag_leave(move |_, _| {
        if let Some(state) = weak.upgrade() {
            state.pile.drag_out_hover(None);
        }
    });
    let weak = Rc::downgrade(&state);
    drop.connect_drop(move |_, drop, _, y| {
        if let Some(state) = weak.upgrade() {
            state.self_drop.set(Some(y));
        }
        drop.finish(gdk::DragAction::empty());
        true
    });
    pile.add_controller(drop);
    let weak = Rc::downgrade(&state);
    pile.connect_expand(move || {
        if let Some(state) = weak.upgrade()
            && state.stack.borrow().is_collapsed()
        {
            state.toggle_collapsed();
        }
    });
    let weak = Rc::downgrade(&state);
    minimize.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            state.toggle_collapsed();
        }
    });
    let keys = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(&state);
    keys.connect_key_pressed(move |_, key, _, _| {
        let Some(state) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        if key == gdk::Key::Escape {
            if state.pile.is_direct_reordering() {
                state.pile.reorder_cancel();
                return glib::Propagation::Stop;
            }
            if !state.stack.borrow().is_collapsed() {
                state.toggle_collapsed();
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    let weak = Rc::downgrade(&state);
    window.connect_focus_visible_notify(move |_| {
        if let Some(state) = weak.upgrade() {
            for card in state.cards.borrow().iter() {
                card.refresh();
            }
        }
    });
    Previews { window, state }
}

/// Shipping's stack placement on X11: skip the taskbar and pager before the
/// first map, pin above once the window manager takes the window on, and
/// keep the anchored edge put as the window resizes.
#[cfg(feature = "x11")]
fn place_on_x11(state: &Rc<State>) {
    if state.placer.is_none() {
        return;
    }
    let weak = Rc::downgrade(state);
    state.window.connect_realize(move |window| {
        let Some(surface) = window.surface().and_downcast::<gdk4_x11::X11Surface>() else {
            return;
        };
        surface.set_skip_taskbar_hint(true);
        surface.set_skip_pager_hint(true);
        let Some(state) = weak.upgrade() else {
            return;
        };
        state.place(&surface, true);
        let weak = Rc::downgrade(&state);
        surface.connect_notify_local(Some("mapped"), move |surface, _| {
            if let Some(state) = weak.upgrade()
                && surface.is_mapped()
            {
                state.place(surface, true);
            }
        });
        let (weak, pinned) = (Rc::downgrade(&state), surface.downgrade());
        if let Some(placer) = state.placer.as_ref() {
            placer.watch_managed(&surface, move |placer| {
                if let (Some(state), Some(surface)) = (weak.upgrade(), pinned.upgrade()) {
                    placer.pin(&surface);
                    // The window manager may have placed it on its own.
                    state.place(&surface, false);
                }
            });
        }
        let weak = Rc::downgrade(&state);
        surface.connect_height_notify(move |surface| {
            if let Some(state) = weak.upgrade() {
                state.place(surface, false);
            }
        });
    });
}

/// Shipping's collapsed-pile carry: past an 8 px threshold a press on the
/// pile moves the window instead of expanding it. On X11 the stack follows
/// the pointer through `move_collapsed_stack`, re-anchoring to the nearest
/// corner, while the rear cards lean with `DragSway`; elsewhere the
/// compositor moves the window.
fn carry_pile(state: &Rc<State>) {
    let drag = gtk::GestureDrag::new();
    // Ahead of the button's own click, which a carry cancels.
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    // The press in window coordinates, and whether it became a carry.
    let grab = Rc::new(Cell::new(None::<((f64, f64), bool)>));
    let (weak, at) = (Rc::downgrade(state), grab.clone());
    drag.connect_drag_begin(move |gesture, x, y| {
        let Some(state) = weak.upgrade() else { return };
        let point = gesture.widget().and_then(|widget| {
            widget.compute_point(&state.window, &graphene::Point::new(x as f32, y as f32))
        });
        at.set(point.map(|point| ((f64::from(point.x()), f64::from(point.y())), false)));
    });
    let (weak, at) = (Rc::downgrade(state), grab.clone());
    drag.connect_drag_update(move |gesture, dx, dy| {
        let (Some(state), Some((press, carrying))) = (weak.upgrade(), at.get()) else {
            return;
        };
        if !carrying {
            if dx.hypot(dy) < STACK_DRAG_THRESHOLD {
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if !state.can_carry() {
                at.set(None);
                state.begin_move(gesture, press);
                return;
            }
            state.pile.carry_start();
            state
                .pile
                .expand_button()
                .set_cursor_from_name(Some("grabbing"));
        }
        let current = gesture
            .start_point()
            .and_then(|(sx, sy)| {
                gesture.widget().and_then(|widget| {
                    widget.compute_point(
                        &state.window,
                        &graphene::Point::new((sx + dx) as f32, (sy + dy) as f32),
                    )
                })
            })
            .map_or((press.0 + dx, press.1 + dy), |point| {
                (f64::from(point.x()), f64::from(point.y()))
            });
        at.set(Some((press, true)));
        state.carry_to(press, current);
    });
    let weak = Rc::downgrade(state);
    drag.connect_drag_end(move |_, _, _| {
        if let (Some(state), Some((_, true))) = (weak.upgrade(), grab.take()) {
            state
                .pile
                .expand_button()
                .set_cursor_from_name(Some("pointer"));
            state.pile.carry_end();
        }
    });
    state.pile.expand_button().add_controller(drag);
}

/// A press on a card, until the pile's gesture knows what it is.
struct Press {
    card: Rc<Card>,
    /// Where it landed in the pile and in the card.
    at: (f64, f64),
    in_card: (f64, f64),
    reordering: bool,
    /// Decided: a reorder, or left to the card's file drag.
    decided: bool,
}

/// Reordering: a mostly vertical press on a card of an expanded stack
/// carries it up or down (`preview_drag_style::press_intent`); a mostly
/// horizontal one, or any press on a lone card, is left to the card's own
/// `DragSource`, which drags the file out as before. The gesture sits on
/// the pile, which never moves, in the capture phase, so it decides at
/// `REORDER_THRESHOLD` before the drag source's larger threshold; only a
/// reorder claims the press, which denies the drag source and any button's
/// click. A carried pointer that leaves the column (`reorder_escapes`) gives
/// the reorder up (everything glides home) and the same press becomes the
/// file drag through `gdk::Drag::begin`.
fn reorder_cards(state: &Rc<State>) {
    let drag = gtk::GestureDrag::new();
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    let press = Rc::new(RefCell::new(None::<Press>));
    let (weak, held) = (Rc::downgrade(state), press.clone());
    drag.connect_drag_begin(move |_, x, y| {
        let Some(state) = weak.upgrade() else { return };
        *held.borrow_mut() = state.card_at(x, y).and_then(|card| {
            let point = state
                .pile
                .compute_point(&card.root, &graphene::Point::new(x as f32, y as f32))?;
            Some(Press {
                card,
                at: (x, y),
                in_card: (f64::from(point.x()), f64::from(point.y())),
                reordering: false,
                decided: false,
            })
        });
    });
    let (weak, held) = (Rc::downgrade(state), press.clone());
    drag.connect_drag_update(move |gesture, dx, dy| {
        let Some(state) = weak.upgrade() else { return };
        let mut press = held.borrow_mut();
        let Some(current) = press.as_mut() else {
            return;
        };
        if !current.decided {
            let count = state.stack.borrow().ids().len();
            match drag_style::press_intent(dx, dy, count) {
                None => return,
                Some(PressIntent::Reorder) if state.pile.reorder_begin(&current.card.entry.id) => {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    current.reordering = true;
                    current.card.held.set(true);
                    current.card.image.set_cursor_from_name(Some("grabbing"));
                    state.quiet.set(true);
                    for card in state.cards.borrow().iter() {
                        card.refresh();
                    }
                }
                Some(_) => {}
            }
            current.decided = true;
        }
        if !current.reordering {
            return;
        }
        if !state.pile.is_direct_reordering() {
            current.reordering = false;
            current.card.image.set_cursor_from_name(Some("grab"));
            return;
        }
        state.pile.reorder_pointer(dy);
        let (x, y) = (current.at.0 + dx, current.at.1 + dy);
        if state.pile.reorder_escapes(x, y) {
            current.reordering = false;
            current.card.image.set_cursor_from_name(Some("grab"));
            state.pile.reorder_cancel();
            let (card, hot) = (current.card.clone(), current.in_card);
            let over = (0.0..=f64::from(state.pile.width())).contains(&x)
                && (0.0..=f64::from(state.pile.height())).contains(&y);
            drop(press);
            state.hand_off(gesture, &card, hot, (dx, dy), over.then_some(y));
        }
    });
    let weak = Rc::downgrade(state);
    drag.connect_drag_end(move |_, _, _| {
        if let (Some(state), Some(press)) = (weak.upgrade(), press.take())
            && press.reordering
        {
            press.card.image.set_cursor_from_name(Some("grab"));
            state.pile.reorder_drop();
        }
    });
    state.pile.add_controller(drag);
}

/// The card's file as a drag's `text/uri-list`.
fn file_content(path: &std::path::Path) -> gdk::ContentProvider {
    let uri = gio::File::for_path(path).uri();
    gdk::ContentProvider::for_bytes(
        "text/uri-list",
        &glib::Bytes::from_owned(format!("{uri}\r\n").into_bytes()),
    )
}

impl Previews {
    /// History's Restore: add `entry` as the newest card and expand the stack.
    pub fn restore(&self, entry: HistoryEntry) {
        self.state.add(entry, true);
    }

    /// New capture: add `entry` without expanding a collapsed stack.
    pub fn add(&self, entry: HistoryEntry) {
        self.state.add(entry, false);
    }

    pub fn toggle_collapsed(&self) {
        self.state.toggle_collapsed();
    }

    /// Shipping's `save_settings` for the stack: turning previews off hides
    /// it (its cards stay for when they come back) and forgets a carried
    /// origin; a new placement moves it to that corner now.
    pub fn apply_settings(&self, settings: &captures_settings::AppSettings) {
        let state = &self.state;
        let show = settings.show_mini_previews;
        let moved = state.placement.replace(settings.mini_preview_placement)
            != settings.mini_preview_placement;
        if moved || !show {
            state.forget_carry();
        }
        if !show {
            state.window.set_visible(false);
            return;
        }
        if state.stack.borrow().ids().is_empty() {
            return;
        }
        state.relayout();
        if !state.window.is_visible() {
            state.window.set_visible(true);
        } else if moved {
            #[cfg(feature = "x11")]
            if let Some(surface) = state
                .window
                .surface()
                .and_downcast::<gdk4_x11::X11Surface>()
            {
                state.place(&surface, false);
            }
        }
    }

    /// The cards' History artifacts in stack order, for an update restart.
    pub fn ids(&self) -> Vec<String> {
        self.state.stack.borrow().ids().to_vec()
    }

    /// Snapshot lightweight card metadata and collapsed state before tearing
    /// down the window when mini previews are turned off.
    pub fn snapshot_entries(&self) -> (Vec<HistoryEntry>, bool) {
        let stack = self.state.stack.borrow();
        let cards = self.state.cards.borrow();
        let entries = stack
            .ids()
            .iter()
            .filter_map(|id| {
                cards.iter().find(|card| card.entry.id == *id).map(|card| {
                    let mut entry = card.entry.clone();
                    entry.saved_path = card.saved_path.borrow().clone();
                    entry
                })
            })
            .collect();
        (entries, stack.is_collapsed())
    }

    /// Remove a card whose capture was deleted in Capture History.
    pub fn remove_by_id(&self, id: &str) {
        self.state.leave(id, None);
    }

    /// Clear all cards after Capture History's Delete all succeeded.
    pub fn clear_from_history(&self) {
        let ids = self.state.stack.borrow().ids().to_vec();
        for id in ids {
            self.state.leave(&id, None);
        }
    }

    /// Sync a capture's exported path when saved from Capture History.
    pub fn update_saved_path(&self, id: &str, path: &str) {
        if let Some(card) = self.state.card_by_id(id) {
            card.mark_saved(path.to_owned());
        }
    }

    /// Destroy the preview window when Show mini previews is turned off so its
    /// GSK renderer, textures, and X11 placer socket are freed at idle.
    pub fn close_for_hide(&self) {
        crate::live::file_drag(false);
        self.state.forget_carry();
        self.window.destroy();
    }

    /// Auto-copy finished for a capture's card: its clipboard chip.
    pub fn copied(&self, id: &str, result: Result<Option<u64>, String>) {
        self.state.copied(id, result);
    }

    /// An open screenshot editor's canvas for this capture: its card shows
    /// the edit as it happens.
    pub fn show_edited(&self, id: &str, texture: &gdk::Texture) {
        if let Some(card) = self
            .state
            .cards
            .borrow()
            .iter()
            .find(|card| card.entry.id == id)
        {
            card.image.set_texture(Some(texture.clone()));
        }
    }

    /// Shipping's `thumbnail-editor-active` ring follows the editor windows.
    pub fn sync_editing(&self) {
        self.state.sync_editing();
    }

    /// `--drag KIND`: hold the stack in one frame of a drag for offscreen
    /// renders. `frosted`, `dock` and `well` show the middle card's file
    /// out of the stack in that style, `dock-close` the dock's slot halfway
    /// closed, `close` a frosted drop closing its slot (toward the stack's
    /// anchored edge), and `reorder` the oldest card carried one slot on.
    pub fn drag_fixture(&self, kind: &str) {
        let state = &self.state;
        let ids = state.stack.borrow().ids().to_vec();
        let pile = &state.pile;
        if kind == "reorder" {
            let down = if pile.is_top_anchor() { -1. } else { 1. };
            state.quiet.set(true);
            for card in state.cards.borrow().iter() {
                card.refresh();
            }
            pile.reorder_fixture(0, down * 1.45 * drag_style::SLOT_PITCH, 400.);
            return;
        }
        let Some(card) = ids.get(ids.len() / 2).and_then(|id| state.card_by_id(id)) else {
            return;
        };
        let (style, at) = match kind {
            "frosted" => (DragStyle::Frosted, 1_000.),
            "dock" => (DragStyle::Dock, 1_000.),
            "well" => (DragStyle::Well, 1_000.),
            "dock-close" => (DragStyle::Dock, 210.),
            _ => (DragStyle::Frosted, 1_000.),
        };
        pile.set_drag_clock(Some(0.));
        card.held.set(true);
        card.refresh();
        pile.drag_out_begin(&card.entry.id, style, false, None);
        pile.set_drag_clock(Some(at));
        if kind == "close" {
            pile.drag_out_end(&card.entry.id, DragEnd::Dropped);
            pile.set_drag_clock(Some(at + 140. + 120.));
        }
    }
}

impl State {
    fn card_by_id(&self, id: &str) -> Option<Rc<Card>> {
        self.cards
            .borrow()
            .iter()
            .find(|card| card.entry.id == id)
            .cloned()
    }

    /// The live card under `(x, y)` in the pile, if the stack is expanded
    /// and the pointer is on the card surface rather than an action button.
    fn card_at(&self, x: f64, y: f64) -> Option<Rc<Card>> {
        if self.stack.borrow().is_collapsed() {
            return None;
        }
        let mut widget = self.pile.pick(x, y, gtk::PickFlags::DEFAULT);
        while let Some(current) = widget {
            if current.is::<gtk::Button>() {
                return None;
            }
            if let Some(card) = self
                .cards
                .borrow()
                .iter()
                .find(|card| card.root.upcast_ref::<gtk::Widget>() == &current)
            {
                return Some(card.clone());
            }
            widget = current.parent();
        }
        None
    }

    /// A card's file left the stack: its slot shows the drag style from
    /// the settings saved now, so a Preferences change applies to the
    /// next drag. `departing` is the pointer's pile y when the drag began
    /// over the stack.
    fn file_drag_began(&self, card: &Rc<Card>, departing: Option<f64>) {
        crate::live::file_drag(true);
        self.self_drop.set(None);
        let style = captures_settings::load(&self.settings_file)
            .unwrap_or_default()
            .mini_preview_drag_style;
        let hovered = card.root.has_css_class("hover");
        // The arrival ring is one-shot: the imprint would restart it.
        card.root.remove_css_class("capture-highlight");
        card.held.set(true);
        card.refresh();
        self.pile
            .drag_out_begin(&card.entry.id, style, hovered, departing);
    }

    /// An accepted copy elsewhere lets the card go once its slot has
    /// closed; anything else brings it back, and a drop on the stack itself
    /// brings it back into the slot under the pointer.
    fn file_drag_ended(&self, card: &Rc<Card>, accepted: bool) {
        crate::live::file_drag(false);
        let self_drop = self.self_drop.take();
        let app_drop = crate::live::take_app_drop();
        let landing = if self_drop.is_some() {
            PreviewDropLanding::PreviewStack
        } else if app_drop {
            PreviewDropLanding::AppWindow
        } else {
            PreviewDropLanding::External
        };
        let id = &card.entry.id;
        let outcome = preview::preview_drag_outcome(accepted, landing);
        let end = if outcome == preview::PreviewDragOutcome::Dismiss {
            DragEnd::Dropped
        } else {
            DragEnd::Returned
        };
        let shown = match self_drop {
            Some(y) => self.pile.drag_out_land(id, y),
            None => self.pile.drag_out_end(id, end),
        };
        // A collapsed pile shows no drag: the outcome applies at once.
        if !shown {
            if end == DragEnd::Dropped {
                self.leave(id, None);
                return;
            }
            card.held.set(false);
            card.refresh();
        }
    }

    /// A reorder escaped the column: start the file drag from the same
    /// press, as the card's `DragSource` would have.
    fn hand_off(
        self: &Rc<Self>,
        gesture: &gtk::GestureDrag,
        card: &Rc<Card>,
        (hot_x, hot_y): (f64, f64),
        (dx, dy): (f64, f64),
        departing: Option<f64>,
    ) {
        let (Some(surface), Some(device)) = (self.window.surface(), gesture.device()) else {
            return;
        };
        let content = file_content(&drag_path(&self.history_root, &card.entry));
        // GTK's own drag source passes the pointer's offset from the press.
        let Some(drag) =
            gdk::Drag::begin(&surface, &device, &content, gdk::DragAction::COPY, dx, dy)
        else {
            return;
        };
        let still = gtk::WidgetPaintable::new(Some(&card.image)).current_image();
        let (hx, hy) = (hot_x as i32, hot_y as i32);
        gtk::DragIcon::set_from_paintable(&drag, &still, hx, hy);
        let (w, h) = (
            f64::from(still.intrinsic_width()),
            f64::from(still.intrinsic_height()),
        );
        crate::live::set_file_drag_preview((w > 2. && h > 2.).then_some(
            crate::live::DragPreviewGeometry {
                width: w,
                height: h,
                hot_x: f64::from(hx),
                hot_y: f64::from(hy),
            },
        ));
        self.file_drag_began(card, departing);
        let done = Rc::new(Cell::new(false));
        let (weak, weak_card, ended) = (Rc::downgrade(self), Rc::downgrade(card), done.clone());
        drag.connect_dnd_finished(move |drag| {
            if !ended.replace(true) {
                drag.drop_done(true);
                let state = weak.upgrade();
                if let Some(state) = &state {
                    state.handed_off.borrow_mut().take();
                }
                if let (Some(state), Some(card)) = (state, weak_card.upgrade()) {
                    state.file_drag_ended(&card, true);
                } else {
                    crate::live::file_drag(false);
                }
            }
        });
        let (weak, weak_card) = (Rc::downgrade(self), Rc::downgrade(card));
        drag.connect_cancel(move |drag, _| {
            if !done.replace(true) {
                drag.drop_done(false);
                let state = weak.upgrade();
                if let Some(state) = &state {
                    state.handed_off.borrow_mut().take();
                }
                if let (Some(state), Some(card)) = (state, weak_card.upgrade()) {
                    state.file_drag_ended(&card, false);
                } else {
                    crate::live::file_drag(false);
                }
            }
        });
        *self.handed_off.borrow_mut() = Some(drag);
    }

    fn add(self: &Rc<Self>, entry: HistoryEntry, expand: bool) {
        if self.stack.borrow_mut().insert(entry.id.clone()) {
            let card = self.card(entry);
            self.pile.add_card(PileCard {
                id: card.entry.id.clone(),
                root: card.root.clone().upcast(),
                dim: card.dim.clone().upcast(),
                image: card.image.clone(),
                imprint: card.imprint.clone(),
            });
            self.cards.borrow_mut().push(card);
        }
        self.sync_editing();
        if expand && self.stack.borrow().is_collapsed() {
            self.stack.borrow_mut().set_collapsed(false);
            self.lock_card_hover();
        }
        self.relayout();
        // Shipping's stack is `focusable(false).focused(false)`: show it
        // without `present()`, which asks the window manager (or
        // xdg-activation) to activate it and takes focus from the app the
        // user is working in.
        if !self.window.is_visible() {
            self.window.set_visible(true);
        }
    }

    fn sync_editing(self: &Rc<Self>) {
        let reduced = !self.window.settings().is_gtk_enable_animations();
        for card in self.cards.borrow().iter() {
            let editing = (self.actions.editing)(&card.entry.id);
            if editing {
                card.root.add_css_class("editor-active");
            } else {
                card.root.remove_css_class("editor-active");
            }
            let edit = &card.edit;
            let mut presence = edit.presence.get();
            let now = now_ms();
            presence.set_active(editing, now, reduced);
            edit.presence.set(presence);
            edit.apply();
            card.refresh();
            // One wake for the next Leaving → Lingering → Idle step.
            if let Some(source) = edit.wake.borrow_mut().take() {
                source.remove();
            }
            if let Some(delay) = presence.next_change_in_ms(now, reduced) {
                let (weak, card_weak) = (Rc::downgrade(self), Rc::downgrade(card));
                *edit.wake.borrow_mut() = Some(glib::timeout_add_local_once(
                    std::time::Duration::from_millis(delay.ceil() as u64 + 1),
                    move || {
                        if let Some(card) = card_weak.upgrade() {
                            card.edit.wake.borrow_mut().take();
                        }
                        if let Some(state) = weak.upgrade() {
                            state.sync_editing();
                        }
                    },
                ));
            }
        }
    }

    /// Close or Delete: play the card's exit in its slot, then it leaves.
    /// The card keeps its locked hover look, as shipping's exit lock.
    fn leave(&self, id: &str, kind: Option<ExitKind>) {
        if !self.stack.borrow_mut().remove(id) {
            return;
        }
        let card = self
            .cards
            .borrow()
            .iter()
            .find(|card| card.entry.id == id)
            .cloned();
        self.cards.borrow_mut().retain(|card| card.entry.id != id);
        // Older cards settle under the pointer that pressed Close or Delete.
        for card in self.cards.borrow().iter() {
            card.hover_unlocked.set(false);
            card.lock_origin.set(None);
            card.hovered.set(false);
            card.refresh();
        }
        let playing = card.zip(kind).is_some_and(|(card, kind)| {
            card.exiting.set(true);
            card.image.set_dimmed(true);
            self.pile
                .begin_exit(id, kind, 0., true, card.saved_path.borrow().is_some())
        });
        if !playing {
            self.pile.remove_card(id);
        }
        self.relayout();
    }

    /// Clear all: every card streaks out as it looks now, the bottom card
    /// first, without the survivors settling.
    fn clear_all(&self) {
        self.pile.toolbar_clear();
        let ids = self.stack.borrow().ids().to_vec();
        self.stack.borrow_mut().remove_all(&ids);
        let top = self.pile.is_top_anchor();
        let cards: Vec<_> = self.cards.borrow_mut().drain(..).collect();
        for card in cards {
            let index = ids.iter().position(|id| *id == card.entry.id).unwrap_or(0);
            card.exiting.set(true);
            let delay = captures_app::preview_motion::clear_delay_ms(ids.len(), index, top);
            let saved = card.saved_path.borrow().is_some();
            if !self
                .pile
                .begin_exit(&card.entry.id, ExitKind::Dismiss, delay, false, saved)
            {
                self.pile.remove_card(&card.entry.id);
            }
        }
        self.relayout();
    }

    #[cfg(feature = "x11")]
    fn place(&self, surface: &gdk4_x11::X11Surface, follow_pointer: bool) {
        let stack = self.stack.borrow();
        if let Some(placer) = self.placer.as_ref() {
            let dragged = self.dragged.get();
            placer.place(
                surface,
                self.pile.display_count().max(stack.ids().len()),
                stack.is_collapsed(),
                (
                    dragged.map_or(self.placement.get(), |(_, placement)| placement),
                    dragged.map(|(origin, _)| origin),
                ),
                follow_pointer,
            );
        }
    }

    /// The expanded stack's room on its monitor (`thumbnail_geometry`'s
    /// `available_height`): the X11 work area, or on other backends the
    /// monitor less the same gaps.
    fn available_height(&self) -> Option<f64> {
        #[cfg(feature = "layer-shell")]
        if self.layered {
            let work = preview::work_area(layer_shell::bounds(&self.window)?);
            return Some((work.height - work.bottom_gap - preview::THUMBNAIL_PADDING).max(1.));
        }
        let surface = self.window.surface()?;
        #[cfg(feature = "x11")]
        if let (Some(placer), Ok(surface)) = (
            self.placer.as_ref(),
            surface.clone().downcast::<gdk4_x11::X11Surface>(),
        ) {
            let work = preview::work_area(placer.bounds(&surface, false)?);
            return Some((work.height - work.bottom_gap - preview::THUMBNAIL_PADDING).max(1.));
        }
        let monitor =
            gtk::prelude::WidgetExt::display(&self.window).monitor_at_surface(&surface)?;
        let height = f64::from(monitor.geometry().height());
        Some(
            (height - 2. * preview::THUMBNAIL_SYSTEM_CHROME_GAP - preview::THUMBNAIL_PADDING)
                .max(1.),
        )
    }

    /// Whether this host can carry the pile itself (X11 with a placer, or
    /// a layer surface).
    fn can_carry(&self) -> bool {
        #[cfg(feature = "x11")]
        if self.placer.is_some() {
            return true;
        }
        #[cfg(feature = "layer-shell")]
        if self.layered {
            return true;
        }
        false
    }

    /// Anchor a layer surface to its corner or carried origin.
    #[cfg(feature = "layer-shell")]
    fn place_layer(&self) {
        if !self.layered {
            return;
        }
        let stack = self.stack.borrow();
        let dragged = self.dragged.get();
        layer_shell::place(
            &self.window,
            self.pile.display_count().max(stack.ids().len()),
            stack.is_collapsed(),
            (
                dragged.map_or(self.placement.get(), |(_, placement)| placement),
                dragged.map(|(origin, _)| origin),
            ),
        );
    }

    /// Hand the press to the compositor's own window move (Wayland).
    fn begin_move(&self, gesture: &gtk::GestureDrag, (x, y): (f64, f64)) {
        let (Some(surface), Some(device)) = (self.window.surface(), gesture.device()) else {
            return;
        };
        if let Ok(toplevel) = surface.downcast::<gdk::Toplevel>() {
            toplevel.begin_move(
                &device,
                gesture.current_button() as i32,
                x,
                y,
                gesture.current_event_time(),
            );
        }
    }

    /// Move the carried pile so the press stays under the pointer.
    /// `current` is the pointer in window coordinates; a layer surface
    /// places it on the output through its own margins, as Wayland gives
    /// clients no global pointer.
    fn carry_to(&self, (press_x, press_y): (f64, f64), current: (f64, f64)) {
        #[cfg(feature = "layer-shell")]
        if self.layered {
            let (Some((left, top)), Some(bounds)) = (
                layer_shell::origin(&self.window),
                layer_shell::bounds(&self.window),
            ) else {
                return;
            };
            let (x, y) = (left + current.0, top + current.1);
            self.carry_with(bounds, (x, y), (press_x, press_y));
            self.place_layer();
            return;
        }
        let _ = current;
        #[cfg(feature = "x11")]
        {
            let Some(placer) = self.placer.as_ref() else {
                return;
            };
            let Some(surface) = self.window.surface().and_downcast::<gdk4_x11::X11Surface>() else {
                return;
            };
            let Some(((x, y), bounds)) = placer.pointer_and_bounds(&surface) else {
                return;
            };
            self.carry_with(bounds, (x, y), (press_x, press_y));
            let stack = self.stack.borrow();
            let dragged = self.dragged.get();
            placer.place_in_bounds(
                &surface,
                bounds,
                self.pile.display_count().max(stack.ids().len()),
                stack.is_collapsed(),
                (
                    dragged.map_or(self.placement.get(), |(_, placement)| placement),
                    dragged.map(|(origin, _)| origin),
                ),
            );
        }
        #[cfg(not(feature = "x11"))]
        let _ = (press_x, press_y);
    }

    /// Shipping's carry from the pointer on the desktop: re-anchor to the
    /// nearest corner and lean the rear cards.
    #[cfg(any(feature = "x11", feature = "layer-shell"))]
    fn carry_with(
        &self,
        bounds: preview::ThumbnailMonitorBounds,
        (x, y): (f64, f64),
        (press_x, press_y): (f64, f64),
    ) {
        {
            self.pile.carry_pointer(x, y);
            let count = self.stack.borrow().ids().len();
            let current = self
                .dragged
                .get()
                .map_or(self.placement.get(), |(_, placement)| placement);
            let (origin, next) =
                preview::move_collapsed_stack(bounds, count, x - press_x, y - press_y, current);
            self.dragged.set(Some((origin, next)));
            self.sync_anchors();
            self.pile.set_gravity(Some(preview::collapsed_stack_gravity(
                bounds,
                count,
                Some(origin),
                next,
            )));
        }
    }

    /// Back to the configured corner: shipping's `reset_session_placement`.
    fn forget_carry(&self) {
        self.dragged.set(None);
        self.sync_anchors();
        self.pile.set_gravity(None);
    }

    fn effective_placement(&self) -> captures_settings::MiniPreviewPlacement {
        self.dragged
            .get()
            .map_or(self.placement.get(), |(_, placement)| placement)
    }

    /// Keep the pile orientation, toolbar alignment/order, and every card's
    /// corner controls mirrored to the active corner placement.
    fn sync_anchors(&self) {
        let placement = self.effective_placement();
        let top = placement.is_top();
        let right = placement.is_right();
        self.pile.set_top_anchor(top);
        self.pile.set_right_anchor(right);
        if right {
            self.controls.set_halign(gtk::Align::End);
            self.controls
                .reorder_child_after(&self.clear, Some(&self.minimize));
        } else {
            self.controls.set_halign(gtk::Align::Start);
            self.controls
                .reorder_child_after(&self.minimize, Some(&self.clear));
        }
        for card in self.cards.borrow().iter() {
            card.set_right_anchor(right);
        }
    }

    /// Hold card hover off until the pointer moves (`CardHoverLock`).
    fn lock_card_hover(&self) {
        for card in self.cards.borrow().iter() {
            card.hover_unlocked.set(false);
            card.lock_origin.set(None);
            card.hovered.set(false);
            card.refresh();
        }
    }

    fn toggle_collapsed(&self) {
        let collapsed = !self.stack.borrow().is_collapsed();
        self.stack.borrow_mut().set_collapsed(collapsed);
        if collapsed {
            for card in self.cards.borrow().iter() {
                card.hovered.set(false);
                card.focused.set(false);
                card.refresh();
            }
        } else {
            self.lock_card_hover();
        }
        self.relayout();
    }

    /// The pile flies between the list and the collapsed 3D pose; the
    /// non-resizable window follows its height.
    fn relayout(&self) {
        let stack = self.stack.borrow();
        if stack.ids().is_empty() {
            // Exiting cards finish first; an empty stack forgets its carry.
            if self.pile.is_empty() {
                self.window.set_visible(false);
                self.forget_carry();
                let empty = self.actions.empty.clone();
                glib::idle_add_local_once(move || empty());
            }
            return;
        }
        let collapsed = stack.is_collapsed();
        self.pile.set_collapsed(collapsed);
        let label = if collapsed {
            "Expand previews"
        } else {
            preview::STACK_MINIMIZE_LABEL
        };
        self.minimize.set_tooltip_text(Some(if collapsed {
            "Show all"
        } else {
            preview::STACK_MINIMIZE_HOVER_LABEL
        }));
        self.minimize
            .update_property(&[gtk::accessible::Property::Label(label)]);
        self.pile.set_max_height(self.available_height());
        #[cfg(feature = "layer-shell")]
        self.place_layer();
        // Undecorated, non-resizable: let the window shrink to the stack.
        self.window.set_default_size(-1, -1);
    }

    fn card(self: &Rc<Self>, entry: HistoryEntry) -> Rc<Card> {
        let image = Thumbnail::default();
        image.set_cover(true);
        image.set_size_request(
            pile::CARD_WIDTH as i32,
            preview::THUMBNAIL_CARD_HEIGHT as i32,
        );
        let recording = entry.kind.is_recording();
        image.update_property(&[gtk::accessible::Property::Label(if recording {
            "Recording preview"
        } else {
            "Screenshot preview"
        })]);
        let root = gtk::Overlay::new();
        root.add_css_class("preview-card");
        root.set_overflow(gtk::Overflow::Hidden);
        root.set_child(Some(&image));
        // The collapsed pile's depth shade, under every control.
        let dim = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dim.add_css_class("preview-card-dim");
        dim.set_can_target(false);
        dim.set_opacity(0.);
        root.add_overlay(&dim);
        // What a file drag leaves in the slot, under the chrome.
        let imprint = Imprint::new(&self.tokens);
        root.add_overlay(&imprint.area);

        // `.thumbnail-bottom-bar`: size chip and the clipboard status chip.
        let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bottom.set_valign(gtk::Align::End);
        bottom.set_margin_start(8);
        bottom.set_margin_end(8);
        bottom.set_margin_bottom(8);
        bottom.set_can_target(false);
        let meta = gtk::Label::new(Some(&preview::card_metadata(entry.size_bytes)));
        meta.add_css_class("preview-meta");
        let warning = gtk::Label::new(None);
        warning.add_css_class("preview-meta");
        warning.add_css_class("warning");
        warning.set_visible(false);
        // The warning sits beside the size, as shipping's `.thumbnail-meta`.
        let left = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        left.set_hexpand(true);
        left.set_halign(gtk::Align::Start);
        // A live region stays in the tree and only its text changes: newer
        // GTK does not announce a status node that appears already filled.
        let chip = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        chip.add_css_class("preview-chip");
        chip.set_opacity(0.);
        let chip_icon = Icon::new("check", 12).with_stroke(2.4);
        chip_icon.set_valign(gtk::Align::Center);
        chip_icon.set_visible(false);
        let chip_label = gtk::Label::new(None);
        chip_label.set_accessible_role(gtk::AccessibleRole::Status);
        chip.append(&chip_icon);
        chip.append(&chip_label);
        left.append(&meta);
        left.append(&warning);
        bottom.append(&left);
        bottom.append(&chip);
        root.add_overlay(&bottom);

        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        top.add_css_class("preview-overlay");
        top.set_halign(gtk::Align::Start);
        top.set_valign(gtk::Align::Start);
        top.set_margin_start(8);
        top.set_margin_top(8);
        let close = icon_control("close", "Close", &["preview-icon-button"]);
        close.set_visible(entry.saved_path.is_some());
        let delete = icon_control("trash", "Delete", &["preview-icon-button", "delete"]);
        top.append(&close);
        top.append(&delete);
        root.add_overlay(&top);

        let mut controls = vec![close.clone(), delete.clone()];
        let edit_control = EditControl::new((self.actions.editing)(&entry.id));
        root.add_overlay(&edit_control.button);
        edit_control.apply();
        let edit = edit_control.button.clone();

        // `.thumbnail-main-actions`: a centered 140 px column.
        let main = gtk::Box::new(gtk::Orientation::Vertical, 6);
        main.add_css_class("preview-overlay");
        main.set_size_request(140, -1);
        main.set_halign(gtk::Align::Center);
        main.set_valign(gtk::Align::Center);
        let copy = (!recording).then(|| {
            let (copy, _, _) = icon_button("copy", "Copy", &["preview-main-button"]);
            copy.set_cursor_from_name(Some("pointer"));
            main.append(&copy);
            controls.push(copy.clone());
            copy
        });
        let clipboard = self
            .clipboard
            .borrow()
            .as_ref()
            .is_some_and(|(id, _)| *id == entry.id);
        let saved = entry.saved_path.clone();
        let second = primary_button(saved.is_some());
        main.append(&second);
        controls.push(second.clone());
        root.add_overlay(&main);

        let card = Rc::new(Card {
            entry,
            saved_path: RefCell::new(saved),
            primary: second.clone(),
            top,
            close: close.clone(),
            delete_btn: delete.clone(),
            deleting: Cell::new(false),
            root,
            dim,
            image,
            chip,
            chip_icon,
            chip_label,
            toast: Cell::new(0),
            warning,
            clipboard: Cell::new(clipboard),
            copy_failed: Cell::new(false),
            copy: copy.clone(),
            controls,
            edit: edit_control,
            hovered: Cell::new(false),
            focused: Cell::new(false),
            lock_origin: Cell::new(None),
            hover_unlocked: Cell::new(false),
            exiting: Cell::new(false),
            held: Cell::new(false),
            quiet: self.quiet.clone(),
            imprint,
        });
        card.set_right_anchor(self.effective_placement().is_right());
        card.refresh();
        card.show_status();
        self.load_thumbnail(&card);

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(&card);
        motion.connect_enter(move |_, x, y| {
            let Some(card) = weak.upgrade() else { return };
            if card.hover_unlocked.get() {
                card.hovered.set(true);
                card.refresh();
            } else {
                card.lock_origin.set(Some((x, y)));
            }
        });
        let weak = Rc::downgrade(&card);
        motion.connect_motion(move |_, x, y| {
            let Some(card) = weak.upgrade() else { return };
            if card.hover_unlocked.get() {
                if !card.hovered.get() {
                    card.hovered.set(true);
                    card.refresh();
                }
                return;
            }
            let (ox, oy) = card.lock_origin.get().unwrap_or((x, y));
            card.lock_origin.set(Some((ox, oy)));
            if (x - ox).hypot(y - oy) > captures_app::preview_chrome::CARD_HOVER_LOCK_SLOP {
                card.hover_unlocked.set(true);
                card.hovered.set(true);
                card.refresh();
            }
        });
        let weak = Rc::downgrade(&card);
        motion.connect_leave(move |_| {
            if let Some(card) = weak.upgrade() {
                card.hovered.set(false);
                card.refresh();
            }
        });
        card.root.add_controller(motion);
        let focus = gtk::EventControllerFocus::new();
        let (weak, pile) = (Rc::downgrade(&card), self.pile.downgrade());
        focus.connect_enter(move |_| {
            if let Some(card) = weak.upgrade() {
                card.focused.set(true);
                card.refresh();
                // Keyboard focus scrolls an overflowing stack to the card.
                if let Some(pile) = pile.upgrade() {
                    pile.reveal(&card.entry.id);
                }
            }
        });
        let weak = Rc::downgrade(&card);
        focus.connect_leave(move |_| {
            if let Some(card) = weak.upgrade() {
                card.focused.set(false);
                card.refresh();
            }
        });
        card.root.add_controller(focus);

        // File drag out, as History's cards: the card's slot shows the
        // chosen drag style (`preview_drag_style`) until the drag ends; an
        // accepted copy elsewhere lets the card go once its slot has
        // closed, a drop back on the stack shakes it. A mostly vertical
        // press is a reorder instead (`reorder_cards`), which denies this.
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::COPY);
        let (root, entry) = (self.history_root.clone(), card.entry.clone());
        let grab = Rc::new(Cell::new((0., 0.)));
        let at = grab.clone();
        drag.connect_prepare(move |_, x, y| {
            at.set((x, y));
            Some(file_content(&drag_path(&root, &entry)))
        });
        let (weak, weak_card) = (Rc::downgrade(self), Rc::downgrade(&card));
        drag.connect_drag_begin(move |source, _| {
            let (Some(state), Some(card)) = (weak.upgrade(), weak_card.upgrade()) else {
                crate::live::file_drag(true);
                return;
            };
            let still = gtk::WidgetPaintable::new(Some(&card.image)).current_image();
            let (x, y) = grab.get();
            let (hx, hy) = (x as i32, y as i32);
            source.set_icon(Some(&still), hx, hy);
            let (w, h) = (
                f64::from(still.intrinsic_width()),
                f64::from(still.intrinsic_height()),
            );
            crate::live::set_file_drag_preview((w > 2. && h > 2.).then_some(
                crate::live::DragPreviewGeometry {
                    width: w,
                    height: h,
                    hot_x: f64::from(hx),
                    hot_y: f64::from(hy),
                },
            ));
            // The press was on the card: the drag departs from its slot.
            let departing = card
                .image
                .compute_point(&state.pile, &graphene::Point::new(x as f32, y as f32))
                .map(|point| f64::from(point.y()));
            state.file_drag_began(&card, departing);
        });
        let cancelled = Rc::new(Cell::new(false));
        let flag = cancelled.clone();
        drag.connect_drag_cancel(move |_, _, _| {
            flag.set(true);
            false
        });
        let (weak, weak_card) = (Rc::downgrade(self), Rc::downgrade(&card));
        drag.connect_drag_end(move |_, _, _| {
            let accepted = !cancelled.replace(false);
            let (Some(state), Some(card)) = (weak.upgrade(), weak_card.upgrade()) else {
                crate::live::file_drag(false);
                return;
            };
            state.file_drag_ended(&card, accepted);
        });
        card.image.add_controller(drag);
        // Shipping's `cursor: grab` over a card's draggable image (controls
        // keep the pointer); a carry shows `grabbing` until it drops.
        card.image.set_cursor_from_name(Some("grab"));

        let id = card.entry.id.clone();
        let weak = Rc::downgrade(self);
        close.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.leave(&id, Some(ExitKind::Dismiss));
            }
        });
        let weak = Rc::downgrade(self);
        let weak_card = Rc::downgrade(&card);
        delete.connect_clicked(move |_| {
            if let (Some(state), Some(card)) = (weak.upgrade(), weak_card.upgrade()) {
                state.delete(&card);
            }
        });
        {
            let weak = Rc::downgrade(self);
            let weak_card = Rc::downgrade(&card);
            let entry = card.entry.clone();
            edit.connect_clicked(move |_| {
                if let Some(card) = weak_card.upgrade() {
                    card.edit.mark_just_opened();
                }
                if let Some(state) = weak.upgrade() {
                    (state.actions.edit)(&entry);
                }
            });
        }
        if let Some(copy) = copy {
            let weak = Rc::downgrade(self);
            let weak_card = Rc::downgrade(&card);
            copy.connect_clicked(move |_| {
                if let (Some(state), Some(card)) = (weak.upgrade(), weak_card.upgrade()) {
                    state.copy(&card);
                }
            });
        }
        let weak = Rc::downgrade(self);
        let weak_card = Rc::downgrade(&card);
        second.connect_clicked(move |_| {
            let (Some(state), Some(card)) = (weak.upgrade(), weak_card.upgrade()) else {
                return;
            };
            let saved = card.saved_path.borrow().clone();
            match saved {
                Some(path) => reveal(std::path::Path::new(&path)),
                None => state.save(&card),
            }
        });
        card
    }

    /// Decode the card's cover thumbnail off the UI thread (`568 × 320` max):
    /// uses `preview.png` when it already covers the 2× card box, and reads
    /// `capture.png` when History's `contain`-fitted preview would upscale.
    fn load_thumbnail(&self, card: &Rc<Card>) {
        let directory = self.history_root.join(&card.entry.id);
        let original = matches!(card.entry.kind, captures_history::ArtifactKind::Screenshot)
            .then(|| directory.join(captures_history::HISTORY_IMAGE_FILE));
        let weak = Rc::downgrade(card);
        glib::spawn_future_local(async move {
            let loaded = gio::spawn_blocking(move || {
                let image = captures_history::load_mini_preview_image(
                    &directory.join(captures_history::HISTORY_PREVIEW_FILE),
                    original.as_deref(),
                )
                .ok()?;
                let opaque = captures_history::is_opaque(image.as_raw());
                Some((image, opaque))
            })
            .await
            .ok()
            .flatten();
            if let (Some(card), Some((image, opaque))) = (weak.upgrade(), loaded) {
                let (width, height) = image.dimensions();
                let format = if opaque {
                    gdk::MemoryFormat::R8g8b8a8Premultiplied
                } else {
                    gdk::MemoryFormat::R8g8b8a8
                };
                let texture = gdk::MemoryTexture::new(
                    width as i32,
                    height as i32,
                    format,
                    &glib::Bytes::from_owned(image.into_raw()),
                    width as usize * 4,
                )
                .upcast::<gdk::Texture>();
                card.image.set_texture(Some(texture));
                // Shipping `thumbnail-capture-highlight` once the image shows.
                card.root.add_css_class("capture-highlight");
            }
        });
    }

    fn copy(self: &Rc<Self>, card: &Rc<Card>) {
        let fallback = media_path(&self.history_root, &card.entry);
        let path = if card.entry.kind.is_recording() {
            fallback
        } else {
            captures_app::screenshot_media_path(&self.history_root, &card.entry.id, &fallback)
        };
        let (weak, id) = (Rc::downgrade(self), card.entry.id.clone());
        glib::spawn_future_local(async move {
            let result = crate::capture::copy_image(path).await;
            if let Some(state) = weak.upgrade() {
                state.copied(&id, result);
            }
        });
    }

    /// A copy of a capture finished: while it holds the clipboard that card
    /// shows "Copied to clipboard" with Copy hidden, and a failure warns
    /// "Clipboard unavailable" until a copy works, as shipping.
    fn copied(&self, id: &str, result: Result<Option<u64>, String>) {
        let card = self.card_by_id(id);
        if let Some(card) = &card {
            card.copy_failed.set(result.is_err());
        }
        match result {
            Ok(Some(copy)) => self.set_clipboard(Some((id.to_owned(), copy))),
            Ok(None) => {}
            Err(error) => {
                if let Some(card) = &card {
                    card.notify(&format!("Couldn’t copy: {error}"), true);
                }
            }
        }
        if let Some(card) = card {
            card.show_status();
        }
    }

    /// Another app copied, or a newer copy replaced this one.
    fn clipboard_replaced(&self, copy: u64) {
        let current = self.clipboard.borrow().as_ref().map(|(_, held)| *held);
        if current == Some(copy) {
            self.set_clipboard(None);
        }
    }

    fn set_clipboard(&self, owner: Option<(String, u64)>) {
        for card in self.cards.borrow().iter() {
            let current = owner.as_ref().is_some_and(|(id, _)| *id == card.entry.id);
            if card.clipboard.replace(current) != current {
                card.show_status();
            }
        }
        *self.clipboard.borrow_mut() = owner;
    }

    /// Save file: export to the configured folder through the shared save,
    /// which also records the saved path in History, so reopening the capture
    /// offers the file instead of writing a duplicate.
    fn save(self: &Rc<Self>, card: &Rc<Card>) {
        if !card.primary.is_sensitive() {
            return;
        }
        card.primary.set_sensitive(false);
        let settings = captures_settings::load(&self.settings_file).unwrap_or_default();
        let root = self.history_root.clone();
        let id = card.entry.id.clone();
        let directory = PathBuf::from(settings.output_directory);
        let request = if card.entry.kind.is_recording() {
            captures_app::Request::SaveRecording {
                root,
                id,
                directory,
            }
        } else {
            captures_app::Request::SaveScreenshot {
                root,
                id,
                directory,
                format: settings.screenshot_format,
            }
        };
        let weak = Rc::downgrade(self);
        let weak_card = Rc::downgrade(card);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || match captures_app::execute(request) {
                Ok(captures_app::Response::Saved { path, .. }) => {
                    Ok(path.to_string_lossy().into_owned())
                }
                Ok(_) => Err("unexpected response".to_owned()),
                Err(error) => Err(error.to_string()),
            })
            .await
            .unwrap_or_else(|_| Err("the save worker stopped".into()));
            let Some(card) = weak_card.upgrade() else {
                return;
            };
            card.primary.set_sensitive(true);
            match result {
                Ok(path) => {
                    card.mark_saved(path);
                    if let Some(state) = weak.upgrade() {
                        (state.actions.changed)();
                    }
                }
                Err(error) => card.notify(&format!("Couldn’t save: {error}"), true),
            }
        });
    }

    /// Match macOS and Windows: unsaved captures only dismiss with dust; a
    /// saved export goes to the OS Trash first while History stays intact.
    fn delete(self: &Rc<Self>, card: &Rc<Card>) {
        if card.deleting.get() {
            return;
        }
        let id = card.entry.id.clone();
        let saved_path = card.saved_path.borrow().clone();
        if saved_path.is_none() {
            self.leave(&id, Some(ExitKind::Dust));
            return;
        }
        card.deleting.set(true);
        card.delete_btn.set_sensitive(false);
        let root = self.history_root.clone();
        let weak = Rc::downgrade(self);
        let weak_card = Rc::downgrade(card);
        glib::spawn_future_local(async move {
            let request = captures_app::Request::TrashPreview {
                root,
                id: id.clone(),
                saved_path: saved_path.map(PathBuf::from),
            };
            let result = gio::spawn_blocking(move || {
                captures_app::execute(request)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            })
            .await
            .unwrap_or_else(|_| Err("couldn’t move the file to Trash".into()));
            if let Some(card) = weak_card.upgrade() {
                card.deleting.set(false);
                card.delete_btn.set_sensitive(true);
            }
            let Some(state) = weak.upgrade() else { return };
            match result {
                Ok(()) => {
                    state.leave(&id, Some(ExitKind::Dust));
                    (state.actions.changed)();
                }
                Err(error) => {
                    if let Some(card) = weak_card.upgrade() {
                        card.notify(&format!("Couldn’t delete: {error}"), true);
                    }
                }
            }
        });
    }
}

/// The card's primary action: Save file, or Show in Folder once saved.
fn primary_button(saved: bool) -> gtk::Button {
    let (button, _, _) = if saved {
        icon_button(
            "folder",
            "Show in Folder",
            &["preview-main-button", "primary"],
        )
    } else {
        icon_button("save", "Save file", &["preview-main-button", "primary"])
    };
    button.set_cursor_from_name(Some("pointer"));
    button
}

/// The Edit icon that becomes the "In editor" pill while an editor shows
/// the capture, and stays pinned while it leaves and lingers.
struct EditControl {
    button: gtk::Button,
    compact: Icon,
    /// The pill's icon and "In editor" at rest, its icon and "Show in
    /// editor" on hover or keyboard focus, sharing one cell so the pill never
    /// changes width; the shorter one centres in it, as on macOS and Windows.
    label: gtk::Stack,
    presence: Cell<EditorPresence>,
    /// `data-editor-just-opened`: hold the passive "In editor" pill until
    /// pointer and focus leave after clicking Edit to open the editor.
    just_opened: Rc<Cell<bool>>,
    wake: RefCell<Option<glib::SourceId>>,
}

impl Drop for EditControl {
    fn drop(&mut self) {
        if let Some(source) = self.wake.get_mut().take() {
            source.remove();
        }
    }
}

impl EditControl {
    fn new(active: bool) -> Self {
        let button = gtk::Button::new();
        button.set_cursor_from_name(Some("pointer"));
        button.add_css_class("preview-editor-control");
        button.set_halign(gtk::Align::End);
        button.set_valign(gtk::Align::Start);
        button.set_margin_end(8);
        button.set_margin_top(8);
        let face = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        face.add_css_class("preview-editor-face");
        let compact = Icon::new("edit", 16).with_stroke(1.8);
        compact.set_valign(gtk::Align::Center);
        face.append(&compact);
        let label = gtk::Stack::builder()
            .hhomogeneous(true)
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(160)
            .build();
        label.add_css_class("preview-editor-label");
        for (name, text) in [
            ("rest", preview_chrome::EDITOR_PRESENT_LABEL),
            ("hover", preview_chrome::EDITOR_SHOW_LABEL),
        ] {
            let group = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            group.set_halign(gtk::Align::Center);
            let icon = Icon::new("edit", 11).with_stroke(2.2);
            icon.set_valign(gtk::Align::Center);
            group.append(&icon);
            group.append(&gtk::Label::new(Some(text)));
            label.add_named(&group, Some(name));
        }
        face.append(&label);
        button.set_child(Some(&face));
        let just_opened = Rc::new(Cell::new(false));
        let pointer_over = Rc::new(Cell::new(false));
        let control = Self {
            button,
            compact,
            label,
            presence: Cell::new(EditorPresence::new(active, now_ms())),
            just_opened: just_opened.clone(),
            wake: RefCell::default(),
        };
        // Hover and keyboard focus show the action on a present pill, unless
        // its own click just opened the editor.
        let motion = gtk::EventControllerMotion::new();
        let (stack, opened, over) = (
            control.label.downgrade(),
            just_opened.clone(),
            pointer_over.clone(),
        );
        motion.connect_enter(move |_, _, _| {
            over.set(true);
            if !opened.get()
                && let Some(stack) = stack.upgrade()
            {
                stack.set_visible_child_name("hover");
            }
        });
        let (stack, button, opened, over) = (
            control.label.downgrade(),
            control.button.downgrade(),
            just_opened.clone(),
            pointer_over.clone(),
        );
        motion.connect_leave(move |_| {
            over.set(false);
            if let (Some(stack), Some(button)) = (stack.upgrade(), button.upgrade())
                && !button.has_visible_focus()
            {
                opened.set(false);
                button.remove_css_class("just-opened");
                stack.set_visible_child_name("rest");
            }
        });
        control.button.add_controller(motion);
        let focus = gtk::EventControllerFocus::new();
        let (stack, button, opened) = (
            control.label.downgrade(),
            control.button.downgrade(),
            just_opened.clone(),
        );
        focus.connect_enter(move |_| {
            if let (Some(stack), Some(button)) = (stack.upgrade(), button.upgrade())
                && button.has_visible_focus()
                && !opened.get()
            {
                stack.set_visible_child_name("hover");
            }
        });
        let (stack, button, opened, over) = (
            control.label.downgrade(),
            control.button.downgrade(),
            just_opened,
            pointer_over,
        );
        focus.connect_leave(move |_| {
            if !over.get() {
                opened.set(false);
                if let Some(button) = button.upgrade() {
                    button.remove_css_class("just-opened");
                }
            }
            if let Some(stack) = stack.upgrade() {
                stack.set_visible_child_name("rest");
            }
        });
        control.button.add_controller(focus);
        control
    }

    fn mark_just_opened(&self) {
        if !self.presence.get().phase().present() {
            self.just_opened.set(true);
            self.button.add_css_class("just-opened");
            self.label.set_visible_child_name("rest");
        }
    }

    /// Show the presence's phase on the control.
    fn apply(&self) {
        let phase = self.presence.get().phase();
        let present = phase.present();
        if !present {
            self.just_opened.set(false);
            self.button.remove_css_class("just-opened");
            self.label.set_visible_child_name("rest");
        }
        for (class, on) in [
            ("is-present", present),
            ("pinned", phase.pinned()),
            ("leaving", phase == preview_chrome::EditorPhase::Leaving),
        ] {
            if on {
                self.button.add_css_class(class);
            } else {
                self.button.remove_css_class(class);
            }
        }
        self.compact.set_visible(!present);
        self.label.set_visible(present);
        self.button.set_tooltip_text(phase.tooltip());
        self.button
            .update_property(&[gtk::accessible::Property::Label(phase.accessible_label())]);
        // Shipping `aria-pressed` while present.
        self.button
            .update_state(&[gtk::accessible::State::Pressed(if present {
                gtk::AccessibleTristate::True
            } else {
                gtk::AccessibleTristate::False
            })]);
    }
}

fn now_ms() -> f64 {
    glib::monotonic_time() as f64 / 1000.
}

impl Card {
    fn set_right_anchor(&self, right: bool) {
        if right {
            self.top.set_halign(gtk::Align::End);
            self.top.set_margin_start(0);
            self.top.set_margin_end(8);
            self.top
                .reorder_child_after(&self.close, Some(&self.delete_btn));
            self.edit.button.set_halign(gtk::Align::Start);
            self.edit.button.set_margin_start(8);
            self.edit.button.set_margin_end(0);
        } else {
            self.top.set_halign(gtk::Align::Start);
            self.top.set_margin_start(8);
            self.top.set_margin_end(0);
            self.top
                .reorder_child_after(&self.delete_btn, Some(&self.close));
            self.edit.button.set_halign(gtk::Align::End);
            self.edit.button.set_margin_start(0);
            self.edit.button.set_margin_end(8);
        }
    }

    fn mark_saved(&self, path: String) {
        *self.saved_path.borrow_mut() = Some(path);
        self.close.set_visible(true);
        let shown = primary_button(true);
        let content = shown.child();
        shown.set_child(None::<&gtk::Widget>);
        self.primary.set_child(content.as_ref());
        self.primary
            .update_property(&[gtk::accessible::Property::Label("Show in Folder")]);
    }

    /// Hover or focus shows the controls over a dimmed image; only this
    /// card's nodes change.
    fn refresh(&self) {
        if self.exiting.get() {
            return;
        }
        let collapsed = self.root.has_css_class("collapsed");
        // Keyboard focus only (`:focus-visible`): the window's initial focus
        // must not reveal the first card's controls.
        let keyboard = self
            .root
            .root()
            .and_downcast::<gtk::Window>()
            .is_some_and(|window| window.gets_focus_visible());
        // A card whose file is out, or any card while one is carried or
        // collapsed, shows no hover chrome.
        let active = !collapsed
            && !self.held.get()
            && !self.quiet.get()
            && (self.hovered.get() || (self.focused.get() && keyboard));
        if active {
            self.root.add_css_class("hover");
        } else {
            self.root.remove_css_class("hover");
        }
        self.image.set_dimmed(active);
        for button in &self.controls {
            button.set_can_target(active);
        }
        let edit = &self.edit;
        let phase = edit.presence.get().phase();
        if active {
            edit.button.add_css_class("revealed");
        } else {
            edit.button.remove_css_class("revealed");
        }
        edit.button
            .set_can_target((active || phase.pinned()) && phase.interactive());
    }

    /// A brief error on the chip; then it shows the clipboard state again.
    fn notify(self: &Rc<Self>, text: &str, error: bool) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let toast = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.toast.set(toast);
        self.set_chip(Some(text), error);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(2_500), move || {
            if let Some(card) = weak.upgrade()
                && card.toast.get() == toast
            {
                card.toast.set(0);
                card.show_status();
            }
        });
    }

    /// The chip, Copy and the warning follow whether the clipboard holds
    /// this capture and whether its last copy failed.
    fn show_status(&self) {
        let current = self.clipboard.get();
        if let Some(copy) = &self.copy {
            copy.set_visible(!current);
        }
        if self.toast.get() == 0 {
            self.set_chip(current.then_some("Copied to clipboard"), false);
        }
        // Every History-backed card is in History.
        let warning = preview_chrome::card_warning(current, true, self.copy_failed.get());
        self.warning.set_label(warning.unwrap_or(""));
        self.warning.set_visible(warning.is_some());
    }

    fn set_chip(&self, text: Option<&str>, error: bool) {
        let text = text.unwrap_or("");
        self.chip_label.set_label(text);
        self.chip_label
            .update_property(&[gtk::accessible::Property::Label(text)]);
        if error {
            self.chip.add_css_class("error");
        } else {
            self.chip.remove_css_class("error");
        }
        self.chip_icon.set_visible(!text.is_empty() && !error);
        self.chip.set_opacity(if text.is_empty() { 0. } else { 1. });
    }
}
