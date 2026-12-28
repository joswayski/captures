//! Capture History, shipping `CaptureHistory` and `HistoryCard`
//! (`apps/desktop/ui/src/App.tsx`) with the `.history-*` rules in
//! `styles/windows.css` and `styles/primitives.css`, as its own Win32 window
//! beside Preferences. Copy, card actions, dates and grid geometry come from
//! `captures_app::history_view`; entries from `captures_history`.
//!
//! Retained like Preferences: one DirectComposition visual and surface per
//! node, redrawn only when its `dirty` flag is set. Hover layers, focus rings
//! and the card lift are compositor animations. The grid is virtualised:
//! card slots exist only for rows inside the viewport, and a card that
//! scrolls out releases every surface it had. Thumbnails decode through WIC on
//! one worker thread at display size, with a small cache for scrolling back.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use captures_app::history_view::{self, Card, CardAction, Grid, RowExtras};
use captures_app::motion::CubicBezier;
use captures_history::{ArtifactKind, HistoryEntry};
use captures_recording_platform::{RecordingRecovery, RecoveryDraft};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::gfx::{self, Gfx, Style, Text, rect};
use crate::scene::Rect;
use crate::tokens::Tokens;
use crate::{Options, appearance};

mod tips;

/// `.history-shell { max-width: 1180px }`.
const SHELL_MAX: f32 = 1180.;
/// Shipping `@media (max-width: 720px)`.
const COMPACT_MAX: f32 = 720.;
/// A classic scrollbar's width, as in Preferences.
const SCROLLBAR: f32 = 10.;
/// `.ui-btn svg` and `.history-clear-all svg`.
const ICON: f32 = 15.;
/// `.history-image-wrap > .history-delete svg`.
const DELETE_ICON: f32 = 16.;
/// `.history-empty-icon`, its svg, and `.history-empty { min-height }`.
const EMPTY_BOX: f32 = 52.;
const EMPTY_ICON: f32 = 26.;
const EMPTY_MIN: f32 = 320.;
/// `.history-card:hover { transform: translateY(-2px) }`.
const LIFT: f32 = 2.;
/// Decoded thumbnails kept for scrolling back; about two screens of cards.
const THUMB_CACHE: usize = 36;
/// Shipping's filtered-empty copy (`history_view::COPY` has an older line).
pub const FILTERED_TITLE: &str = "No captures in this filter";
pub const FILTERED_BODY: &str = "Choose All to see your other captures.";

const WM_APP_DONE: u32 = WM_APP + 11;
const WM_APP_THUMB: u32 = WM_APP + 12;
pub(crate) const WM_APP_WAKE: u32 = WM_APP + 13;
/// Run the prepared file drag, outside the window's borrow (see `crate::drag`).
const WM_APP_DRAG: u32 = WM_APP + 14;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The nearest two-step delete deadline.
const TIMER_CONFIRM: usize = 2;
/// After `release_surfaces`: frees what the compositor still held then.
const TIMER_RELEASE: usize = 4;
const SEGMENTS: usize = 16;

thread_local! {
    static HISTORY: RefCell<Option<History>> = const { RefCell::new(None) };
}

/// Run `f` on the History window unless it is borrowed or closed; whatever
/// `f` leaves dirty is guaranteed a frame (see `host::with_host`).
pub fn with_history<R>(f: impl FnOnce(&mut History) -> R) -> Option<R> {
    HISTORY.with(|h| {
        let mut h = h.try_borrow_mut().ok()?;
        let history = h.as_mut()?;
        let result = f(history);
        history.wake();
        Some(result)
    })
}

pub fn exists() -> bool {
    HISTORY.with(|h| h.try_borrow().map_or(true, |h| h.is_some()))
}

/// Shipping `HISTORY_FILTERS`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Screenshots,
    Video,
    Gif,
}

pub const FILTERS: [Filter; 4] = [Filter::All, Filter::Screenshots, Filter::Video, Filter::Gif];

impl Filter {
    pub fn label(self) -> &'static str {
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

/// Something that takes focus or a click. Cards are named by their serial,
/// which survives reloads, filtering and scrolling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Back,
    Cancel,
    DeleteAll,
    Filter(usize),
    /// A card's thumbnail (`.history-image-open`): click opens the editor,
    /// a drag carries the capture's file out.
    Open(u32),
    /// A card's trash button.
    Delete(u32),
    /// A card's action button, by index into `Card::actions`.
    Action(u32, usize),
    /// An interrupted recording's Recover button, by draft serial.
    Recover(u32),
    /// An interrupted recording's two-step Discard button.
    Discard(u32),
}

impl Target {
    pub fn serial(self) -> Option<u32> {
        match self {
            Target::Open(serial) | Target::Delete(serial) | Target::Action(serial, _) => {
                Some(serial)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    Deleting,
    Action(CardAction),
}

pub struct Item {
    pub serial: u32,
    pub entry: HistoryEntry,
    pub card: Card,
    /// The second Delete click arms until this deadline.
    pub confirm: Option<Instant>,
    /// Copy or Restore succeeded: its button shows its done state until this deadline.
    pub done: Option<(CardAction, Instant)>,
    pub busy: Option<Busy>,
    pub error: Option<String>,
}

impl Item {
    /// Every card and context-menu command waits while the card is busy;
    /// a missing recording keeps only Delete.
    pub fn action_enabled(&self, action: CardAction) -> bool {
        self.busy.is_none()
            && match action {
                CardAction::SaveFile | CardAction::ShowInFolder => true,
                CardAction::Edit
                | CardAction::Restore
                | CardAction::Copy
                | CardAction::CopyFile
                | CardAction::SaveImage => !self.card.missing,
            }
    }

    pub fn action_label(&self, action: CardAction) -> &'static str {
        if let (Some(done), Some((done_action, _))) = (action.done_label(), self.done)
            && done_action == action
        {
            done
        } else if self.busy == Some(Busy::Action(action)) {
            action.busy_label()
        } else {
            action.label()
        }
    }

    pub fn delete_label(&self) -> &'static str {
        if self.confirm.is_some() {
            self.card.delete_confirm_label
        } else {
            self.card.delete_label
        }
    }
}

/// A shipping `RecordingRecovery` row; `serial` names it across reloads.
pub struct Draft {
    pub serial: u32,
    pub draft: RecoveryDraft,
    pub row: history_view::RecoveryRow,
}

impl Draft {
    /// Only an intact interrupted bundle offers Recover and Discard; the
    /// shared recovery needs its identity to act on it.
    pub fn actionable(&self) -> bool {
        self.draft.status == "recoverable" && self.draft.identity.is_some()
    }

    /// The `small.warning` line: why the take stopped, or why an
    /// unreadable bundle cannot be recovered.
    pub fn reason(&self) -> Option<String> {
        if self.actionable() {
            return self
                .draft
                .last_error
                .as_deref()
                .map(history_view::recording_error_message);
        }
        Some(
            self.draft
                .reason
                .clone()
                .unwrap_or_else(|| history_view::RECOVERY_UNAVAILABLE.into()),
        )
    }
}

/// The laid-out section, in content coordinates.
struct RecoveryLayout {
    section: Rect,
    title: Text,
    help: Text,
    help_y: f32,
    /// Each row: serial, top border y, title, detail, reason, Recover and
    /// Discard rects.
    rows: Vec<RowLayout>,
    error: Option<(Text, f32)>,
}

struct RowLayout {
    serial: u32,
    rule_y: f32,
    text_y: f32,
    title: Text,
    detail: Text,
    reason: Option<Text>,
    /// `reason` is this row's Recover/Discard error, not a warning.
    row_error: bool,
    recover: Option<Rect>,
    discard: Option<Rect>,
}

/// Accessibility notifications, raised after the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Focus(Target),
    /// A control's name changed (two-step deletes, busy labels).
    Name(Target),
    /// A filter's `aria-pressed` changed.
    Pressed(usize, bool),
    /// Which elements exist changed (loads, filters, deletes).
    Structure,
    /// A `role="alert"` error appeared; the card's serial, or the page's.
    Alert(Option<u32>),
    /// A Recover/Discard error appeared under its row (`Some(serial)`) or,
    /// once that row is gone, under the section.
    RecoveryAlert(Option<u32>),
}

/// A text part of the interrupted-recordings section, for UI Automation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryPart {
    Section,
    /// `h2`.
    Title,
    /// `p.help-text`.
    Help,
    /// A row's `strong`.
    RowTitle(u32),
    /// A row's date and recovered duration.
    Detail(u32),
    /// A row's error (`role="alert"`) or warning.
    Reason(u32),
    /// The section's error once its row is gone.
    Error,
}

enum Done {
    Loaded(std::result::Result<Vec<(HistoryEntry, bool)>, String>),
    Deleted(u32, std::result::Result<(), String>),
    Cleared(std::result::Result<(), String>),
    Saved(u32, std::result::Result<String, String>),
    Shown(u32, std::result::Result<(), String>),
    Drafts(std::result::Result<Vec<RecoveryDraft>, String>),
    /// A recovery finished: its draft serial and any warning.
    Recovered(u32, std::result::Result<Option<String>, String>),
    Discarded(u32, std::result::Result<(), String>),
    /// Copy image read the capture's PNG, and built `CF_DIB` when no
    /// resident app renders it on paste.
    Copied(u32, std::result::Result<(Vec<u8>, Option<Vec<u8>>), String>),
    /// A recording's Copy resolved the file to put on the clipboard.
    FileReady(u32, std::result::Result<PathBuf, String>),
    /// A thumbnail drag's file and image are ready.
    DragReady(u32, std::result::Result<crate::drag::Payload, String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer {
    Base,
    Lit,
    Ring,
}

/// A button; card controls name their slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ctl {
    Back,
    Cancel,
    DeleteAll,
    Filter(usize),
    Delete(usize),
    Action(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Group,
    /// `.capture-history`'s canvas.
    Canvas,
    /// `h1` and the lede.
    Heading,
    Control(Ctl, Layer),
    /// `.history-toolbar`'s bottom border.
    Rule,
    /// `.history-error`.
    Error,
    /// `.history-empty`: loading, empty or filtered-empty.
    Empty,
    Scrollbar,
    /// A card slot's group; it lifts on hover.
    Slot(usize),
    /// `--shadow-md` under a hovered card.
    Shadow(usize),
    /// The card: shadow, fill, border and body copy.
    CardBase(usize),
    /// `--border-strong` over a hovered card.
    Outline(usize),
    /// `.history-image-wrap`: thumbnail, divider and "File missing".
    Image(usize),
    /// `.recording-recovery-section`, its rows and buttons.
    Recovery,
    /// A card control's tooltip, above everything.
    Tip,
}

struct Node {
    parent: Option<usize>,
    kind: Kind,
    rect: Rect,
    bleed: f32,
    opacity: f32,
    visible: bool,
    dirty: bool,
    props: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Prop {
    Opacity,
    OffsetY,
}

struct Motion {
    node: usize,
    prop: Prop,
    from: f32,
    to: f32,
    start: Instant,
    seconds: f32,
    curve: CubicBezier,
    applied: bool,
    fresh: bool,
}

impl Motion {
    fn value_at(&self, progress: f32) -> f32 {
        self.from + (self.to - self.from) * self.curve.ease(f64::from(progress)) as f32
    }

    fn progress(&self, now: Instant) -> f32 {
        (now.duration_since(self.start).as_secs_f32() / self.seconds).clamp(0., 1.)
    }
}

/// One card's nodes, bound to whichever card it shows.
struct Slot {
    serial: Option<u32>,
    group: usize,
    shadow: usize,
    base: usize,
    outline: usize,
    image: usize,
    delete: [usize; 3],
    actions: [[usize; 3]; history_view::MAX_CARD_ACTIONS],
}

impl Slot {
    fn nodes(&self) -> Vec<usize> {
        let mut nodes = vec![self.shadow, self.base, self.outline, self.image];
        nodes.extend(self.delete);
        nodes.extend(self.actions.iter().flatten());
        nodes
    }
}

#[derive(Clone, Copy)]
struct Layered {
    base: usize,
    lit: usize,
    ring: usize,
}

/// Decoded premultiplied BGRA at display size with a lazily uploaded GPU bitmap.
struct Thumb {
    w: u32,
    h: u32,
    pixels: Vec<u8>,
    bitmap: std::cell::RefCell<Option<(usize, ID2D1Bitmap1)>>,
}

/// A thumbnail request: card serial, entry id, grayscale, pixel size.
type ThumbRequest = (u32, String, bool, (u32, u32));

/// A card's context menu: its serial, each command with whether it is
/// enabled, the Delete item `(label, enabled)`, and the screen point to open at.
pub(crate) type ContextMenu = (u32, Vec<(CardAction, bool)>, (&'static str, bool), POINT);

type ThumbResult = (u32, (u32, u32), std::result::Result<Thumb, String>);

struct Thumbs {
    cache: VecDeque<(u32, Thumb)>,
    /// Bound cards and the pixel size they want; the worker skips the rest.
    wanted: Arc<Mutex<HashMap<u32, (u32, u32)>>>,
    pending: HashSet<u32>,
    failed: HashSet<u32>,
    requests: Option<Sender<ThumbRequest>>,
    results: Receiver<ThumbResult>,
    sender: Sender<ThumbResult>,
}

/// Laid-out positions in content coordinates (before scrolling).
#[derive(Default)]
pub struct Layout {
    pub shell: Rect,
    pub back: Rect,
    pub heading: Rect,
    pub title_h: f32,
    pub cancel: Rect,
    pub delete_all: Rect,
    pub filters: [Rect; 4],
    pub toolbar: Rect,
    pub error: Rect,
    pub empty: Rect,
    pub grid_y: f32,
}

#[derive(Default)]
struct Texts {
    back: Option<Text>,
    title: Option<Text>,
    lede: Option<Text>,
    cancel: Option<Text>,
    delete_all: Option<Text>,
    filters: Vec<(Text, Text)>,
    error: Option<Text>,
    empty: Option<(Text, Option<Text>)>,
    recovery: Option<RecoveryLayout>,
}

pub struct History {
    pub hwnd: HWND,
    pub g: Gfx,
    pub t: Tokens,
    root: PathBuf,
    settings_file: PathBuf,
    appearance: Option<String>,
    pub scale: f32,
    reduced_motion: bool,
    pub loading: bool,
    pub items: Vec<Item>,
    /// Indices into `items` that pass the filter, in display order.
    pub shown: Vec<usize>,
    pub filter: Filter,
    pub error: Option<String>,
    /// Interrupted recordings, newest first.
    pub drafts: Vec<Draft>,
    /// The row whose Discard reads "Discard permanently?".
    pub discard_armed: Option<u32>,
    /// An armed Discard disarms at this deadline, like the other
    /// History confirmations (shipping's 4 s timer).
    discard_deadline: Option<Instant>,
    /// The row being recovered or discarded; every row waits for it.
    pub recovery_busy: Option<u32>,
    /// The busy row is discarding ("Discarding…"), not recovering.
    recovery_discarding: bool,
    /// A Recover or Discard error (or recovery warning) with the row it
    /// belongs to. It shows under that row (`role="alert"`), or under the
    /// section once the row is gone or for a list failure.
    pub recovery_error: Option<String>,
    recovery_error_row: Option<u32>,
    /// Delete all arms until this deadline.
    pub confirm_all: Option<Instant>,
    pub deleting_all: bool,
    next_serial: u32,
    pub w: f32,
    pub h: f32,
    pub compact: bool,
    pub scroll: f32,
    content_h: f32,
    pub grid: Grid,
    extras: RowExtras,
    pub l: Layout,
    texts: Texts,
    pub hover: Option<Target>,
    hover_card: Option<u32>,
    pub focus: Option<Target>,
    focus_visible: bool,
    pressed: Option<Target>,
    /// Where a press on a thumbnail went down (screen pixels), until the
    /// pointer moves far enough to drag it or the button comes up.
    drag_press: Option<(u32, POINT)>,
    /// The card whose file drag is being prepared or carried; its buttons
    /// wait, like shipping's `busy = "dragging"`.
    pub dragging: Option<u32>,
    /// A prepared drag for the window procedure to run outside the borrow.
    drag_ready: Option<crate::drag::Payload>,
    pointer: Option<(f32, f32)>,
    tracking: bool,
    nodes: Vec<Node>,
    children: Vec<Vec<usize>>,
    canvas: usize,
    content: usize,
    heading: usize,
    back: Layered,
    cancel: Layered,
    delete_all: Layered,
    filters: Vec<Layered>,
    rule: usize,
    error_node: usize,
    recovery_node: usize,
    empty: usize,
    grid_node: usize,
    scrollbar: usize,
    /// The tooltip's node and state.
    tip_node: usize,
    tips: tips::Tips,
    slots: Vec<Slot>,
    /// Nodes whose surfaces go back to the compositor this frame.
    release: Vec<usize>,
    motions: Vec<Motion>,
    dcomp: Option<IDCompositionDesktopDevice>,
    _target: Option<IDCompositionTarget>,
    visuals: Vec<Option<IDCompositionVisual3>>,
    surfaces: Vec<Option<(IDCompositionSurface, (u32, u32))>>,
    offsets: Vec<(f32, f32)>,
    thumbs: Thumbs,
    done: Receiver<Done>,
    sender: Sender<Done>,
    pub need: bool,
    relayout: bool,
    /// A `WM_APP_WAKE` was posted since the loop last checked `need`.
    pub(crate) woken: bool,
    /// Minimized or hidden: the node surfaces are released until the window
    /// shows again. Decoded thumbnails stay cached for the redraw.
    released: bool,
    pub events: Vec<Event>,
    /// Back to Preferences was activated; the loop opens it.
    pub open_preferences: bool,
    /// Edit was chosen: the run loop opens this artifact's editor.
    pub open_editor: Option<(String, ArtifactKind)>,
    /// Restore was chosen: the run loop shows this capture's mini preview.
    pub restore: Option<HistoryEntry>,
}

impl History {
    fn new(
        hwnd: HWND,
        g: Gfx,
        options: &Options,
        tokens: Tokens,
        root: PathBuf,
    ) -> Result<History> {
        let (sender, done) = channel();
        let (thumb_sender, thumb_results) = channel();
        let mut history = History {
            hwnd,
            g,
            t: tokens,
            root,
            settings_file: options.settings_file.clone(),
            appearance: options.appearance.clone(),
            scale: 1.,
            reduced_motion: false,
            loading: true,
            items: Vec::new(),
            shown: Vec::new(),
            filter: Filter::All,
            error: None,
            drafts: Vec::new(),
            discard_armed: None,
            discard_deadline: None,
            recovery_busy: None,
            recovery_discarding: false,
            recovery_error: None,
            recovery_error_row: None,
            confirm_all: None,
            deleting_all: false,
            next_serial: 1,
            w: 0.,
            h: 0.,
            compact: false,
            scroll: 0.,
            content_h: 0.,
            grid: history_view::grid(0.),
            extras: RowExtras::default(),
            l: Layout::default(),
            texts: Texts::default(),
            hover: None,
            hover_card: None,
            focus: None,
            focus_visible: false,
            pressed: None,
            drag_press: None,
            dragging: None,
            drag_ready: None,
            pointer: None,
            tracking: false,
            nodes: Vec::new(),
            children: Vec::new(),
            canvas: 0,
            content: 0,
            heading: 0,
            back: Layered {
                base: 0,
                lit: 0,
                ring: 0,
            },
            cancel: Layered {
                base: 0,
                lit: 0,
                ring: 0,
            },
            delete_all: Layered {
                base: 0,
                lit: 0,
                ring: 0,
            },
            filters: Vec::new(),
            rule: 0,
            error_node: 0,
            recovery_node: 0,
            empty: 0,
            grid_node: 0,
            scrollbar: 0,
            tip_node: 0,
            tips: tips::Tips::default(),
            slots: Vec::new(),
            release: Vec::new(),
            motions: Vec::new(),
            dcomp: None,
            _target: None,
            visuals: Vec::new(),
            surfaces: Vec::new(),
            offsets: Vec::new(),
            thumbs: Thumbs {
                cache: VecDeque::new(),
                wanted: Arc::default(),
                pending: HashSet::new(),
                failed: HashSet::new(),
                requests: None,
                results: thumb_results,
                sender: thumb_sender,
            },
            done,
            sender,
            need: true,
            relayout: true,
            woken: false,
            released: false,
            events: Vec::new(),
            open_preferences: false,
            open_editor: None,
            restore: None,
        };
        history.build();
        Ok(history)
    }

    fn add(&mut self, parent: Option<usize>, kind: Kind, bleed: f32) -> usize {
        let index = self.nodes.len();
        self.nodes.push(Node {
            parent,
            kind,
            rect: Rect::default(),
            bleed,
            opacity: 1.,
            visible: true,
            dirty: true,
            props: true,
        });
        self.children.push(Vec::new());
        self.visuals.push(None);
        self.surfaces.push(None);
        self.offsets.push((0., 0.));
        if let Some(parent) = parent {
            self.children[parent].push(index);
        }
        index
    }

    fn layered(&mut self, parent: usize, ctl: Ctl, bleed: f32) -> Layered {
        let base = self.add(Some(parent), Kind::Control(ctl, Layer::Base), bleed);
        let lit = self.add(Some(base), Kind::Control(ctl, Layer::Lit), 0.);
        let ring = self.add(Some(base), Kind::Control(ctl, Layer::Ring), 4.);
        self.nodes[lit].opacity = 0.;
        self.nodes[ring].visible = false;
        Layered { base, lit, ring }
    }

    fn build(&mut self) {
        let root = self.add(None, Kind::Group, 0.);
        self.canvas = self.add(Some(root), Kind::Canvas, 0.);
        self.content = self.add(Some(root), Kind::Group, 0.);
        let content = self.content;
        self.heading = self.add(Some(content), Kind::Heading, 0.);
        self.back = self.layered(content, Ctl::Back, 0.);
        self.cancel = self.layered(content, Ctl::Cancel, 0.);
        self.delete_all = self.layered(content, Ctl::DeleteAll, 0.);
        self.rule = self.add(Some(content), Kind::Rule, 0.);
        self.filters = (0..FILTERS.len())
            .map(|i| self.layered(content, Ctl::Filter(i), 2.))
            .collect();
        self.error_node = self.add(Some(content), Kind::Error, 0.);
        // Room for `--shadow-sm` and the buttons' focus rings.
        self.recovery_node = self.add(Some(content), Kind::Recovery, 8.);
        self.empty = self.add(Some(content), Kind::Empty, 0.);
        self.grid_node = self.add(Some(content), Kind::Group, 0.);
        self.scrollbar = self.add(Some(root), Kind::Scrollbar, 0.);
        self.tip_node = self.add(Some(root), Kind::Tip, 0.);
        self.nodes[self.tip_node].visible = false;
        self.nodes[self.tip_node].opacity = 0.;
    }

    fn add_slot(&mut self) -> usize {
        let index = self.slots.len();
        let group = self.add(Some(self.grid_node), Kind::Slot(index), 0.);
        let shadow = self.add(Some(group), Kind::Shadow(index), 39.);
        let base = self.add(Some(group), Kind::CardBase(index), 6.);
        let outline = self.add(Some(group), Kind::Outline(index), 0.);
        let image = self.add(Some(group), Kind::Image(index), 0.);
        let delete = self.layered(group, Ctl::Delete(index), 6.);
        let actions = std::array::from_fn(|i| self.layered(group, Ctl::Action(index, i), 13.));
        self.nodes[shadow].opacity = 0.;
        self.nodes[outline].opacity = 0.;
        self.slots.push(Slot {
            serial: None,
            group,
            shadow,
            base,
            outline,
            image,
            delete: [delete.base, delete.lit, delete.ring],
            actions: actions.map(|a| [a.base, a.lit, a.ring]),
        });
        index
    }

    /// Queue a wake message when a frame is due and none is queued.
    fn wake(&mut self) {
        if self.need && !self.woken && !self.hwnd.is_invalid() {
            self.woken = true;
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_APP_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }

    // ---- data ----

    pub fn item(&self, serial: u32) -> Option<&Item> {
        self.items.iter().find(|item| item.serial == serial)
    }

    fn item_mut(&mut self, serial: u32) -> Option<&mut Item> {
        self.items.iter_mut().find(|item| item.serial == serial)
    }

    /// Position of a card in the shown list.
    pub fn shown_index(&self, serial: u32) -> Option<usize> {
        self.shown
            .iter()
            .position(|&i| self.items[i].serial == serial)
    }

    pub fn count(&self, filter: Filter) -> usize {
        self.items
            .iter()
            .filter(|item| filter.matches(item.entry.kind))
            .count()
    }

    /// Shipping disables an empty filter other than All.
    pub fn filter_enabled(&self, index: usize) -> bool {
        index == 0 || self.count(FILTERS[index]) > 0
    }

    /// The header actions and filters show once entries have loaded.
    pub fn has_entries(&self) -> bool {
        !self.loading && !self.items.is_empty()
    }

    /// Load entries off the UI thread; shipping's `refresh`.
    pub(crate) fn reload(&mut self) {
        let (root, sender, hwnd) = (self.root.clone(), self.sender.clone(), self.hwnd.0 as isize);
        // A take in progress holds the recovery lease and is not interrupted;
        // keep the rows already shown until it ends.
        let drafts = !crate::recorder::active();
        std::thread::spawn(move || {
            let _ = sender.send(Done::Loaded(load(&root)));
            if drafts {
                let recovery = RecordingRecovery::new(root, crate::recording::toolchain());
                let _ = sender.send(Done::Drafts(recovery.list()));
            }
            post(hwnd, WM_APP_DONE);
        });
    }

    fn set_drafts(&mut self, drafts: Vec<RecoveryDraft>) {
        let mut old: HashMap<String, u32> = self
            .drafts
            .drain(..)
            .map(|d| (d.draft.session_id.clone(), d.serial))
            .collect();
        for draft in drafts {
            let serial = old.remove(&draft.session_id).unwrap_or_else(|| {
                self.next_serial += 1;
                self.next_serial - 1
            });
            let row = history_view::recovery_row(
                draft.kind,
                draft.created_at_ms,
                draft.completed_duration_ms,
            );
            self.drafts.push(Draft { serial, draft, row });
        }
        if self
            .discard_armed
            .is_some_and(|serial| self.draft(serial).is_none())
        {
            self.discard_armed = None;
        }
        self.refilter();
    }

    pub fn draft(&self, serial: u32) -> Option<&Draft> {
        self.drafts.iter().find(|d| d.serial == serial)
    }

    /// Shipping `run("recover_recording_draft")` and the two-step Discard.
    fn recovery_step(&mut self, serial: u32, discard: bool) {
        let Some(draft) = self.draft(serial) else {
            return;
        };
        let (id, identity) = (
            draft.draft.session_id.clone(),
            draft.draft.identity.clone().unwrap_or_default(),
        );
        if discard && self.discard_armed != Some(serial) {
            let old = self.discard_armed.replace(serial);
            for serial in old.into_iter().chain([serial]) {
                self.events.push(Event::Name(Target::Discard(serial)));
            }
            self.discard_deadline =
                Some(Instant::now() + Duration::from_millis(history_view::CONFIRM_TIMEOUT_MS));
            self.arm_timer();
            self.relayout = true;
            return;
        }
        self.discard_deadline = None;
        self.recovery_busy = Some(serial);
        self.recovery_discarding = discard;
        self.recovery_error = None;
        self.recovery_error_row = None;
        self.relayout = true;
        self.events.push(Event::Name(if discard {
            Target::Discard(serial)
        } else {
            Target::Recover(serial)
        }));
        let (root, sender, hwnd) = (self.root.clone(), self.sender.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let recovery = RecordingRecovery::new(root, crate::recording::toolchain());
            let done = if discard {
                Done::Discarded(serial, recovery.discard(&id, &identity).map(|_| ()))
            } else {
                let cancel = captures_media::CancelToken::default();
                Done::Recovered(
                    serial,
                    recovery
                        .recover(&id, &identity, &cancel, |_| {})
                        .map(|outcome| outcome.warning),
                )
            };
            let _ = sender.send(done);
            post(hwnd, WM_APP_DONE);
        });
    }

    fn set_entries(&mut self, entries: Vec<(HistoryEntry, bool)>) {
        let mut old: HashMap<String, Item> = std::mem::take(&mut self.items)
            .into_iter()
            .map(|item| (item.entry.id.clone(), item))
            .collect();
        for (entry, missing) in entries {
            let card = history_view::card(&entry, missing);
            let item = match old.remove(&entry.id) {
                Some(mut item) => {
                    if item.card != card {
                        // A changed card (say, now saved) drops its stale thumbnail.
                        if item.card.missing != card.missing {
                            self.forget_thumb(item.serial);
                        }
                        item.card = card;
                    }
                    item.entry = entry;
                    item
                }
                None => {
                    let serial = self.next_serial;
                    self.next_serial += 1;
                    Item {
                        serial,
                        entry,
                        card,
                        confirm: None,
                        done: None,
                        busy: None,
                        error: None,
                    }
                }
            };
            self.items.push(item);
        }
        for item in old.values() {
            self.forget_thumb(item.serial);
        }
        self.loading = false;
        self.refilter();
    }

    fn refilter(&mut self) {
        let filter = self.filter;
        self.shown = (0..self.items.len())
            .filter(|&i| filter.matches(self.items[i].entry.kind))
            .collect();
        if self.items.is_empty() {
            self.confirm_all = None;
        }
        // A removed control drops focus, like a removed DOM node.
        if let Some(focus) = self.focus
            && !self.target_exists(focus)
        {
            self.focus = None;
        }
        if self.hover.is_some_and(|t| !self.target_exists(t)) {
            self.hover = None;
        }
        self.events.push(Event::Structure);
        self.relayout = true;
        self.need = true;
    }

    fn target_exists(&self, target: Target) -> bool {
        match target {
            Target::Back => true,
            Target::Cancel => self.has_entries() && self.confirm_all.is_some(),
            Target::DeleteAll | Target::Filter(_) => self.has_entries(),
            Target::Open(serial) | Target::Delete(serial) => self.shown_index(serial).is_some(),
            Target::Action(serial, i) => self
                .shown_index(serial)
                .is_some_and(|_| i < self.item(serial).map_or(0, |it| it.card.actions.len())),
            Target::Recover(serial) | Target::Discard(serial) => {
                self.draft(serial).is_some_and(Draft::actionable)
            }
        }
    }

    pub fn enabled(&self, target: Target) -> bool {
        match target {
            Target::Back => true,
            Target::Cancel | Target::DeleteAll => !self.deleting_all,
            Target::Filter(i) => self.filter_enabled(i),
            // Shipping disables the thumbnail while busy and for a missing
            // recording.
            Target::Open(serial) => {
                self.dragging != Some(serial)
                    && self
                        .item(serial)
                        .is_some_and(|item| item.busy.is_none() && !item.card.missing)
            }
            Target::Delete(serial) => {
                self.dragging != Some(serial)
                    && self.item(serial).is_some_and(|item| item.busy.is_none())
            }
            Target::Action(serial, i) => {
                self.dragging != Some(serial)
                    && self.item(serial).is_some_and(|item| {
                        item.card
                            .actions
                            .get(i)
                            .is_some_and(|&action| item.action_enabled(action))
                    })
            }
            // Every row waits while one recovers or discards, and a take in
            // progress holds the recovery lease.
            Target::Recover(_) | Target::Discard(_) => {
                self.recovery_busy.is_none() && !crate::recorder::active()
            }
        }
    }

    /// Accessible and visible name of a control.
    pub fn name(&self, target: Target) -> String {
        let copy = history_view::copy();
        match target {
            Target::Back => copy.back_to_preferences.into(),
            Target::Cancel => copy.cancel_label.into(),
            Target::DeleteAll if self.confirm_all.is_some() => copy.delete_all_confirm_label.into(),
            Target::DeleteAll => copy.delete_all_label.into(),
            Target::Filter(i) => FILTERS[i].label().into(),
            Target::Open(serial) => self
                .item(serial)
                .and_then(|item| item.card.open_label)
                .unwrap_or_default()
                .into(),
            Target::Delete(serial) => self
                .item(serial)
                .map_or_else(String::new, |item| item.delete_label().into()),
            Target::Action(serial, i) => self
                .item(serial)
                .and_then(|item| Some(item.action_label(*item.card.actions.get(i)?).into()))
                .unwrap_or_default(),
            Target::Recover(serial)
                if !self.recovery_discarding && self.recovery_busy == Some(serial) =>
            {
                history_view::RECOVERING.into()
            }
            Target::Recover(_) => history_view::RECOVER.into(),
            Target::Discard(serial)
                if self.recovery_discarding && self.recovery_busy == Some(serial) =>
            {
                history_view::DISCARDING.into()
            }
            Target::Discard(serial) if self.discard_armed == Some(serial) => {
                history_view::DISCARD_CONFIRM.into()
            }
            Target::Discard(_) => history_view::DISCARD.into(),
        }
    }

    fn delete_all_label(&self) -> &'static str {
        let copy = history_view::copy();
        if self.deleting_all {
            copy.delete_all_busy
        } else if self.confirm_all.is_some() {
            copy.delete_all_confirm
        } else {
            copy.delete_all
        }
    }

    // ---- actions ----

    pub fn activate(&mut self, target: Target) {
        if !self.enabled(target) {
            return;
        }
        match target {
            Target::Back => self.open_preferences = true,
            Target::Cancel => self.disarm_all(),
            Target::DeleteAll => self.delete_all_step(),
            Target::Filter(i) => {
                if FILTERS[i] != self.filter {
                    let old = FILTERS.iter().position(|&f| f == self.filter).unwrap_or(0);
                    self.filter = FILTERS[i];
                    self.events.push(Event::Pressed(old, false));
                    self.events.push(Event::Pressed(i, true));
                    for filter in [old, i] {
                        self.nodes[self.filters[filter].base].dirty = true;
                        self.nodes[self.filters[filter].lit].dirty = true;
                    }
                    self.set_scroll(0.);
                    self.refilter();
                }
            }
            // Shipping `openCapture`: the screenshot or recording editor.
            Target::Open(serial) => self.run_action(serial, CardAction::Edit),
            Target::Delete(serial) => self.delete_step(serial),
            Target::Action(serial, i) => {
                let Some(action) = self
                    .item(serial)
                    .and_then(|it| it.card.actions.get(i).copied())
                else {
                    return;
                };
                self.run_action(serial, action);
            }
            Target::Recover(serial) => self.recovery_step(serial, false),
            Target::Discard(serial) => self.recovery_step(serial, true),
        }
        self.need = true;
    }

    /// Shipping `deleteFromHistory`: arm, then delete; a missing recording
    /// goes at once.
    fn delete_step(&mut self, serial: u32) {
        let Some(item) = self.item_mut(serial) else {
            return;
        };
        if item.card.delete_requires_confirmation && item.confirm.is_none() {
            item.confirm =
                Some(Instant::now() + Duration::from_millis(history_view::CONFIRM_TIMEOUT_MS));
            self.events.push(Event::Name(Target::Delete(serial)));
            self.restyle(serial);
            self.arm_timer();
            return;
        }
        item.busy = Some(Busy::Deleting);
        let cleared_error = item.error.take().is_some();
        let id = item.entry.id.clone();
        if cleared_error {
            self.relayout = true;
        }
        self.restyle(serial);
        let (root, sender, hwnd) = (self.root.clone(), self.sender.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let result = captures_app::execute(captures_app::Request::Delete { root, id })
                .map(|_| ())
                .map_err(|e| e.to_string());
            let _ = sender.send(Done::Deleted(serial, result));
            post(hwnd, WM_APP_DONE);
        });
    }

    /// Shipping `clearAllHistory`.
    /// Leave the Delete all confirmation. Cancel disappears with it, so focus
    /// on Cancel moves to Delete all instead of pointing at a removed control.
    fn disarm_all(&mut self) {
        self.confirm_all = None;
        if self.focus == Some(Target::Cancel) {
            self.set_focus(Some(Target::DeleteAll), self.focus_visible);
        }
        self.events.push(Event::Name(Target::DeleteAll));
        self.events.push(Event::Structure);
        self.relayout = true;
    }

    fn delete_all_step(&mut self) {
        if self.items.is_empty() {
            return;
        }
        if self.confirm_all.is_none() {
            self.confirm_all =
                Some(Instant::now() + Duration::from_millis(history_view::CONFIRM_TIMEOUT_MS));
            self.events.push(Event::Name(Target::DeleteAll));
            self.events.push(Event::Structure);
            self.arm_timer();
            self.relayout = true;
            return;
        }
        self.deleting_all = true;
        self.error = None;
        self.relayout = true;
        self.events.push(Event::Name(Target::DeleteAll));
        let (root, sender, hwnd) = (self.root.clone(), self.sender.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let result = captures_app::execute(captures_app::Request::ClearHistory { root })
                .map(|_| ())
                .map_err(|e| e.to_string());
            let _ = sender.send(Done::Cleared(result));
            post(hwnd, WM_APP_DONE);
        });
    }

    fn run_action(&mut self, serial: u32, action: CardAction) {
        if action == CardAction::Edit {
            // One window per artifact; the run loop opens or raises it.
            self.open_editor = self
                .item(serial)
                .map(|item| (item.entry.id.clone(), item.entry.kind));
            return;
        }
        if action == CardAction::Restore {
            let enabled = captures_settings::load(&self.settings_file)
                .map(|s| s.show_mini_previews)
                .unwrap_or(true);
            if !enabled {
                if let Some(item) = self.item_mut(serial) {
                    item.error = Some("Mini previews are turned off in Preferences.".into());
                }
                self.relayout = true;
                self.restyle(serial);
                self.events.push(Event::Structure);
                self.events.push(Event::Alert(Some(serial)));
                self.need = true;
                return;
            }
            let Some(entry) = self.item(serial).map(|item| item.entry.clone()) else {
                return;
            };
            self.restore = Some(entry);
            let Some(item) = self.item_mut(serial) else {
                return;
            };
            let cleared_error = item.error.take().is_some();
            item.done = Some((
                CardAction::Restore,
                Instant::now() + Duration::from_millis(history_view::ACTION_FEEDBACK_MS),
            ));
            let i = item
                .card
                .actions
                .iter()
                .position(|&a| a == action)
                .unwrap_or(0);
            if cleared_error {
                self.relayout = true;
            }
            self.events.push(Event::Name(Target::Action(serial, i)));
            self.restyle(serial);
            self.arm_timer();
            self.need = true;
            return;
        }
        let saving = matches!(action, CardAction::SaveFile | CardAction::SaveImage);
        // A settings file that exists but can't be read must not send Save
        // file to the default Captures folder; only a missing file means
        // defaults.
        let destination = captures_settings::load(&self.settings_file)
            .map(|settings| {
                (
                    PathBuf::from(settings.output_directory),
                    settings.screenshot_format,
                )
            })
            .map_err(|error| format!("Couldn’t read settings: {error}"));
        let Some(item) = self.item_mut(serial) else {
            return;
        };
        let (directory, format) = match destination {
            Ok(destination) => destination,
            Err(error) if saving => {
                item.error = Some(error);
                // As a failed save: an error grows the card's row.
                self.relayout = true;
                self.restyle(serial);
                self.events.push(Event::Structure);
                self.events.push(Event::Alert(Some(serial)));
                return;
            }
            Err(_) => (PathBuf::new(), Default::default()),
        };
        item.busy = Some(Busy::Action(action));
        item.done = None;
        let cleared_error = item.error.take().is_some();
        let (id, saved) = (item.entry.id.clone(), item.entry.saved_path.clone());
        if cleared_error {
            self.relayout = true;
        }
        self.restyle(serial);
        let i = self
            .item(serial)
            .and_then(|it| it.card.actions.iter().position(|&a| a == action))
            .unwrap_or(0);
        self.events.push(Event::Name(Target::Action(serial, i)));
        let (root, sender, hwnd) = (self.root.clone(), self.sender.clone(), self.hwnd.0 as isize);
        let dib = !crate::live::can_defer_copy();
        std::thread::spawn(move || {
            let done = match action {
                // Shipping `save_recording_artifact`: a permanent copy in the
                // Captures folder.
                CardAction::SaveFile => {
                    let request = captures_app::Request::SaveRecording {
                        root,
                        id,
                        directory,
                    };
                    Done::Saved(
                        serial,
                        match captures_app::execute(request) {
                            Ok(captures_app::Response::Saved { path, .. }) => {
                                Ok(path.to_string_lossy().into_owned())
                            }
                            Ok(_) => Err("unexpected response".into()),
                            Err(error) => Err(error.to_string()),
                        },
                    )
                }
                // macOS and mini previews' Save file for a screenshot: the
                // Captures folder, in the screenshot format setting.
                CardAction::SaveImage => {
                    let request = captures_app::Request::SaveScreenshot {
                        root,
                        id,
                        directory,
                        format,
                    };
                    Done::Saved(
                        serial,
                        match captures_app::execute(request) {
                            Ok(captures_app::Response::Saved { path, .. }) => {
                                Ok(path.to_string_lossy().into_owned())
                            }
                            Ok(_) => Err("unexpected response".into()),
                            Err(error) => Err(format!("Couldn’t save image: {error}")),
                        },
                    )
                }
                // The full-size capture, like the mini preview's Copy; the UI
                // thread puts it on the clipboard.
                CardAction::Copy => Done::Copied(serial, clipboard_image(&root, &id, dib)),
                // The saved export, or a History copy that outlives the
                // entry; the UI thread puts the file on the clipboard.
                CardAction::CopyFile => Done::FileReady(
                    serial,
                    captures_app::preview_drag::prepare(&root, &id)
                        .map_err(|error| format!("Couldn’t copy the recording: {error}")),
                ),
                _ => Done::Shown(
                    serial,
                    match saved {
                        Some(path) => reveal(&path),
                        None => Err(captures_app::Error::Missing.to_string()),
                    },
                ),
            };
            let _ = sender.send(done);
            post(hwnd, WM_APP_DONE);
        });
    }

    /// A card's secondary-click commands (`Card::menu`, as GTK's popover and
    /// macOS's `NSMenu`) for `WM_CONTEXTMENU` at `lp`, with where to show
    /// them. From the keyboard (Shift+F10, the Menu key) it is the focused
    /// card's menu, under its thumbnail.
    pub(crate) fn context_menu(&mut self, lp: LPARAM) -> Option<ContextMenu> {
        use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
        let s = self.scale;
        let (serial, point) = if lp.0 == -1 {
            let serial = self.focus.and_then(Target::serial)?;
            let r = self.target_rect(Target::Open(serial));
            let mut point = POINT {
                x: ((r.x + r.w / 2.) * s) as i32,
                y: ((r.y + r.h / 2.) * s) as i32,
            };
            unsafe {
                let _ = ClientToScreen(self.hwnd, &mut point);
            }
            (serial, point)
        } else {
            let point = POINT {
                x: (lp.0 & 0xffff) as i16 as i32,
                y: ((lp.0 >> 16) & 0xffff) as i16 as i32,
            };
            let mut client = point;
            unsafe {
                let _ = ScreenToClient(self.hwnd, &mut client);
            }
            let (_, card) = self.hit(client.x as f32 / s, client.y as f32 / s);
            (card?, point)
        };
        let item = self.item(serial)?;
        let busy = self.dragging == Some(serial);
        let commands: Vec<_> = item
            .card
            .menu
            .iter()
            .map(|&action| (action, !busy && item.action_enabled(action)))
            .collect();
        let delete_label = item.delete_label();
        let delete_enabled = !busy && !self.deleting_all && item.busy.is_none();
        Some((serial, commands, (delete_label, delete_enabled), point))
    }

    /// A context-menu command was chosen.
    /// A Copy (image) or recording Copy (file) finished: "✓ Copied" on its
    /// button, or the card's error.
    fn copy_done(
        &mut self,
        serial: u32,
        action: CardAction,
        copied: std::result::Result<(), String>,
    ) {
        let error = copied.err();
        let failed = error.is_some();
        let copy_slot = if let Some(item) = self.item_mut(serial) {
            item.busy = None;
            item.error = error;
            if !failed {
                item.done = Some((
                    action,
                    Instant::now() + Duration::from_millis(history_view::ACTION_FEEDBACK_MS),
                ));
            }
            item.card.actions.iter().position(|&a| a == action)
        } else {
            None
        };
        if let Some(i) = copy_slot {
            self.events.push(Event::Name(Target::Action(serial, i)));
        }
        if failed {
            self.relayout = true;
            self.events.push(Event::Structure);
            self.events.push(Event::Alert(Some(serial)));
        } else {
            self.arm_timer();
        }
        self.restyle(serial);
    }

    pub(crate) fn menu_action(&mut self, serial: u32, action: CardAction) {
        let enabled = self.dragging != Some(serial)
            && self.item(serial).is_some_and(|item| {
                item.card.menu.contains(&action) && item.action_enabled(action)
            });
        if enabled {
            self.run_action(serial, action);
            self.need = true;
        }
    }

    /// Shipping `beginFileDrag`: the press on a thumbnail moved far enough.
    /// The file is prepared on a worker; the drag starts if the button is
    /// still down when it is ready (`Done::DragReady`).
    fn begin_drag(&mut self, serial: u32) {
        let Some(id) = self.item(serial).map(|item| item.entry.id.clone()) else {
            return;
        };
        self.drag_press = None;
        self.pressed = None;
        unsafe {
            let _ = ReleaseCapture();
        }
        self.dragging = Some(serial);
        if let Some(item) = self.item_mut(serial)
            && item.error.take().is_some()
        {
            self.relayout = true;
        }
        self.restyle(serial);
        self.refresh(true);
        self.need = true;
        let (root, sender, hwnd) = (self.root.clone(), self.sender.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let _ = sender.send(Done::DragReady(serial, crate::drag::prepare(&root, &id)));
            post(hwnd, WM_APP_DONE);
        });
    }

    /// The drag ended or failed; History keeps the capture either way.
    pub(crate) fn end_drag(&mut self, serial: u32, error: Option<String>) {
        if self.dragging == Some(serial) {
            self.dragging = None;
        }
        if let Some(error) = error
            && let Some(item) = self.item_mut(serial)
        {
            item.error = Some(format!("Couldn’t drag capture: {error}"));
            self.relayout = true;
            self.events.push(Event::Structure);
            self.events.push(Event::Alert(Some(serial)));
        }
        self.restyle(serial);
        self.refresh(true);
        self.need = true;
    }

    fn finish(&mut self, done: Done) {
        match done {
            Done::Loaded(Ok(entries)) => {
                self.error = None;
                self.set_entries(entries);
            }
            Done::Loaded(Err(error)) => {
                self.loading = false;
                self.error = Some(history_view::load_error(&error));
                self.events.push(Event::Alert(None));
                self.refilter();
            }
            Done::Deleted(serial, Ok(())) => {
                let id = self.item(serial).map(|item| item.entry.id.clone());
                self.forget_thumb(serial);
                self.items.retain(|item| item.serial != serial);
                self.refilter();
                if let Some(id) = id {
                    crate::previews::remove_by_id(&id);
                }
            }
            Done::Cleared(Ok(())) => {
                self.deleting_all = false;
                self.confirm_all = None;
                for serial in self.items.iter().map(|i| i.serial).collect::<Vec<_>>() {
                    self.forget_thumb(serial);
                }
                self.items.clear();
                self.refilter();
                crate::previews::clear_from_history();
            }
            Done::Cleared(Err(error)) => {
                self.deleting_all = false;
                self.error = Some(history_view::clear_error(&error));
                self.events.push(Event::Alert(None));
                self.disarm_all();
            }
            Done::Saved(serial, Ok(path)) => {
                let saved = if let Some(item) = self.item_mut(serial) {
                    item.busy = None;
                    item.entry.saved_path = Some(path.clone());
                    item.card = history_view::card(&item.entry, item.card.missing);
                    Some(item.entry.id.clone())
                } else {
                    None
                };
                self.restyle(serial);
                self.events.push(Event::Structure);
                if let Some(id) = saved {
                    crate::previews::update_saved_path(&id, &path);
                }
            }
            Done::Shown(serial, Ok(())) => {
                let slot = if let Some(item) = self.item_mut(serial) {
                    item.busy = None;
                    item.card
                        .actions
                        .iter()
                        .position(|&a| a == CardAction::ShowInFolder)
                } else {
                    None
                };
                self.restyle(serial);
                if let Some(slot) = slot {
                    self.events.push(Event::Name(Target::Action(serial, slot)));
                }
            }
            Done::Drafts(Ok(drafts)) => {
                if self.recovery_busy.is_none() {
                    self.set_drafts(drafts);
                }
            }
            Done::Drafts(Err(error)) => {
                self.recovery_error = Some(error);
                self.recovery_error_row = None;
                self.events.push(Event::Structure);
                self.relayout = true;
            }
            Done::Recovered(serial, result) => self.recovery_done(serial, result),
            Done::Discarded(serial, result) => self.recovery_done(serial, result.map(|()| None)),
            Done::Copied(serial, result) => {
                let copied = result.and_then(|(png, dib)| {
                    crate::editor::copy(self.hwnd, png, dib)
                        .map_err(|e| format!("Couldn’t copy the image: {e}"))
                });
                self.copy_done(serial, CardAction::Copy, copied);
            }
            Done::FileReady(serial, result) => {
                let copied = result.and_then(|path| {
                    crate::drag::copy_to_clipboard(&path)
                        .map_err(|e| format!("Couldn’t copy the recording: {}", e.message()))
                });
                self.copy_done(serial, CardAction::CopyFile, copied);
            }
            Done::DragReady(serial, result) => {
                // Shipping drops a drag released before its file was ready.
                if self.dragging != Some(serial) {
                    return;
                }
                match result {
                    Ok(payload) if crate::drag::button_down() => {
                        self.drag_ready = Some(payload);
                        post(self.hwnd.0 as isize, WM_APP_DRAG);
                    }
                    Ok(_) => self.end_drag(serial, None),
                    Err(error) => self.end_drag(serial, Some(error)),
                }
            }
            Done::Deleted(serial, Err(error))
            | Done::Saved(serial, Err(error))
            | Done::Shown(serial, Err(error)) => {
                if let Some(item) = self.item_mut(serial) {
                    item.busy = None;
                    item.confirm = None;
                    item.error = Some(error);
                }
                // An error grows the card's row.
                self.relayout = true;
                self.restyle(serial);
                self.events.push(Event::Structure);
                self.events.push(Event::Alert(Some(serial)));
            }
        }
        self.need = true;
    }

    /// A recovery or discard ended: refresh History and the rows like
    /// shipping, keeping an error (or a recovery warning) under the rows.
    fn recovery_done(&mut self, serial: u32, result: std::result::Result<Option<String>, String>) {
        self.recovery_busy = None;
        self.recovery_discarding = false;
        self.discard_armed = None;
        self.discard_deadline = None;
        self.recovery_error_row = Some(serial);
        match result {
            Ok(warning) => self.recovery_error = warning,
            Err(error) => {
                self.recovery_error = Some(error);
                self.events.push(Event::RecoveryAlert(Some(serial)));
            }
        }
        self.events.push(Event::Name(Target::Recover(serial)));
        self.events.push(Event::Name(Target::Discard(serial)));
        self.events.push(Event::Structure);
        self.relayout = true;
        self.reload();
    }

    /// Disarm every pending two-step confirmation at once, as `expire` does
    /// when they time out; false when none was armed.
    fn cancel_confirmations(&mut self) -> bool {
        let mut any = false;
        if self.confirm_all.is_some() {
            self.disarm_all();
            any = true;
        }
        self.discard_deadline = None;
        if let Some(serial) = self.discard_armed.take() {
            self.events.push(Event::Name(Target::Discard(serial)));
            self.relayout = true;
            any = true;
        }
        let armed: Vec<u32> = self
            .items
            .iter()
            .filter(|item| item.confirm.is_some())
            .map(|item| item.serial)
            .collect();
        for serial in armed {
            if let Some(item) = self.item_mut(serial) {
                item.confirm = None;
            }
            self.events.push(Event::Name(Target::Delete(serial)));
            self.restyle(serial);
            any = true;
        }
        any
    }

    /// Expire two-step deletes and re-arm the timer for the next deadline.
    fn expire(&mut self) {
        let now = Instant::now();
        if self.confirm_all.is_some_and(|at| at <= now) {
            self.disarm_all();
        }
        if self.discard_deadline.is_some_and(|at| at <= now) {
            self.discard_deadline = None;
            if let Some(serial) = self.discard_armed.take() {
                self.events.push(Event::Name(Target::Discard(serial)));
                self.relayout = true;
            }
        }
        let expired: Vec<u32> = self
            .items
            .iter()
            .filter(|item| item.confirm.is_some_and(|at| at <= now))
            .map(|item| item.serial)
            .collect();
        for serial in expired {
            if let Some(item) = self.item_mut(serial) {
                item.confirm = None;
            }
            self.events.push(Event::Name(Target::Delete(serial)));
            self.restyle(serial);
        }
        let done_expired: Vec<(u32, Option<usize>)> = self
            .items
            .iter()
            .filter_map(|item| {
                let (action, at) = item.done?;
                (at <= now).then(|| {
                    let slot = item.card.actions.iter().position(|&a| a == action);
                    (item.serial, slot)
                })
            })
            .collect();
        for (serial, slot) in done_expired {
            if let Some(item) = self.item_mut(serial) {
                item.done = None;
            }
            if let Some(i) = slot {
                self.events.push(Event::Name(Target::Action(serial, i)));
            }
            self.restyle(serial);
        }
        self.arm_timer();
        self.need = true;
    }

    fn arm_timer(&mut self) {
        let next = self
            .items
            .iter()
            .flat_map(|item| item.confirm.into_iter().chain(item.done.map(|(_, at)| at)))
            .chain(self.confirm_all)
            .chain(self.discard_deadline)
            .min();
        unsafe {
            match next {
                Some(at) if !self.hwnd.is_invalid() => {
                    let ms = at.saturating_duration_since(Instant::now()).as_millis() as u32;
                    SetTimer(Some(self.hwnd), TIMER_CONFIRM, ms.max(1), None);
                }
                _ if !self.hwnd.is_invalid() => {
                    let _ = KillTimer(Some(self.hwnd), TIMER_CONFIRM);
                }
                _ => {}
            }
        }
    }

    /// Redraw the card showing `serial`, if it is bound.
    fn restyle(&mut self, serial: u32) {
        if let Some(slot) = self.slots.iter().find(|s| s.serial == Some(serial)) {
            for node in slot.nodes() {
                self.nodes[node].dirty = true;
            }
        }
        self.refresh(false);
        self.need = true;
    }

    fn forget_thumb(&mut self, serial: u32) {
        self.thumbs.cache.retain(|(s, _)| *s != serial);
        self.thumbs.failed.remove(&serial);
    }

    // ---- layout ----

    pub fn layout(&mut self, w: f32, h: f32) -> Result<()> {
        self.w = w;
        self.h = h;
        self.compact = w <= COMPACT_MAX;
        self.measure(w)?;
        if self.content_h > h {
            // A classic scrollbar takes its 10 px out of the page.
            self.measure(w - SCROLLBAR)?;
        }
        self.nodes[self.canvas].rect = Rect::new(0., 0., w, h);
        let scroll = self.scroll;
        self.scroll = -1.;
        self.set_scroll(scroll);
        for node in &mut self.nodes {
            node.dirty = true;
            node.props = true;
        }
        self.motions.clear();
        self.sync_slots();
        self.refresh(false);
        Ok(())
    }

    fn measure(&mut self, avail: f32) -> Result<()> {
        let t = self.t.clone();
        let g = self.g.clone();
        let n = |name: &str| t.n(name);
        let (s3, s5, s6, s8) = (n("s-3"), n("s-5"), n("s-6"), n("s-8"));
        let h_md = n("h-md");
        let copy = history_view::copy();
        let inner = (avail - 2. * s8).max(0.);
        let shell_w = inner.min(SHELL_MAX);
        let shell_x = s8 + (inner - shell_w) / 2.;
        let mut y = n("s-9");
        self.l.shell = Rect::new(shell_x, y, shell_w, 0.);

        // `.history-heading`: Back (`.ui-btn` ghost), h1, lede.
        let back = g.text(&t, Style::Control, copy.back_to_preferences, 1e4)?;
        self.l.back = Rect::new(shell_x, y, 2. + 2. * s5 + ICON + s3 + back.width, h_md);
        self.texts.back = Some(back);
        let actions = self.has_entries();
        let delete_label = g.text(&t, Style::Button, self.delete_all_label(), 1e4)?;
        let delete_w = 2. + 2. * s5 + ICON + s3 + delete_label.width;
        let cancel = g.text(&t, Style::Button, copy.cancel, 1e4)?;
        let cancel_w = 2. + 2. * s5 + cancel.width;
        let confirming = actions && self.confirm_all.is_some();
        let actions_w = if confirming {
            cancel_w + s3 + delete_w
        } else {
            delete_w
        };
        let heading_w = if self.compact || !actions {
            shell_w
        } else {
            (shell_w - actions_w - s8).max(0.)
        };
        let title = g.text(&t, Style::Heading, copy.title, 1e4)?;
        let ch = g.ch(&t, Style::Lede)?;
        let lede = g.text(&t, Style::Lede, copy.lede, (60. * ch).min(heading_w))?;
        let title_y = y + h_md + s3;
        self.l.title_h = title.height;
        self.l.heading = Rect::new(shell_x, title_y, heading_w, title.height + s3 + lede.height);
        let heading_bottom = title_y + title.height + s3 + lede.height;
        let actions_y = if self.compact {
            heading_bottom + s5
        } else {
            heading_bottom - h_md
        };
        let actions_x = if self.compact {
            shell_x
        } else {
            shell_x + shell_w - actions_w
        };
        self.l.cancel = Rect::new(actions_x, actions_y, cancel_w, h_md);
        self.l.delete_all = Rect::new(
            actions_x + if confirming { cancel_w + s3 } else { 0. },
            actions_y,
            delete_w,
            h_md,
        );
        y = if self.compact && actions {
            actions_y + h_md
        } else {
            heading_bottom
        };
        self.texts.title = Some(title);
        self.texts.lede = Some(lede);
        self.texts.cancel = Some(cancel);
        self.texts.delete_all = Some(delete_label);

        // `.history-toolbar`: pills with counts in a unified segmented track, then pad and rule.
        let mut filters = Vec::new();
        let track_pad = 3.;
        let mut x = shell_x + track_pad;
        if actions {
            y += s6;
        }
        for (i, filter) in FILTERS.iter().enumerate() {
            let label = g.text(&t, Style::Button, filter.label(), 1e4)?;
            let count = g.text(&t, Style::Button, &self.count(*filter).to_string(), 1e4)?;
            let w = 2. + 2. * n("s-4") + label.width + s3 + count.width;
            self.l.filters[i] = Rect::new(x, y + track_pad, w, n("h-sm"));
            x += w + if i + 1 < FILTERS.len() { 2. } else { 0. };
            filters.push((label, count));
        }
        self.texts.filters = filters;
        self.l.toolbar = Rect::new(shell_x, y, shell_w, n("h-sm") + 2. * track_pad + s5 + 1.);
        if actions {
            y += self.l.toolbar.h;
        }

        // `.history-error`.
        self.texts.error = None;
        if let Some(error) = &self.error {
            let text = g.text(&t, Style::Error, error, (shell_w - 2. * s5).max(1.))?;
            y += s6;
            self.l.error = Rect::new(shell_x, y, shell_w, 2. * n("s-4") + text.height);
            y += self.l.error.h;
            self.texts.error = Some(text);
        }

        // `RecordingRecovery`: shipping renders it between the error and the
        // grid, only while interrupted recordings or a recovery error exist.
        self.texts.recovery = None;
        if !self.drafts.is_empty() || self.recovery_error.is_some() {
            y += s6;
            let section = self.measure_recovery(shell_x, y, shell_w)?;
            y += section.section.h;
            self.texts.recovery = Some(section);
        }

        // The grid, or the loading, empty and filtered-empty sections.
        y += s6;
        self.grid = history_view::grid_in_window(f64::from(shell_w), self.compact);
        self.extras = RowExtras::default();
        let empty = if self.loading {
            Some((copy.loading, None))
        } else if self.items.is_empty() {
            Some((copy.empty_title, Some(copy.empty_body)))
        } else if self.shown.is_empty() {
            Some((FILTERED_TITLE, Some(FILTERED_BODY)))
        } else {
            None
        };
        self.texts.empty = None;
        if let Some((title, body)) = empty {
            let title = g.text(&t, Style::CardTitle, title, 1e4)?;
            let body = body
                .map(|body| g.text(&t, Style::Body, body, 1e4))
                .transpose()?;
            let block = EMPTY_BOX + s5 + title.height + body.as_ref().map_or(0., |b| s3 + b.height);
            self.l.empty = Rect::new(shell_x, y, shell_w, block.max(EMPTY_MIN));
            y += self.l.empty.h;
            self.texts.empty = Some((title, body));
            self.l.grid_y = y;
        } else {
            let card_w = self.grid.card_width as f32;
            for (k, &i) in self.shown.iter().enumerate() {
                let item = &self.items[i];
                let mut extra = if item.card.warning.is_some() {
                    history_view::CARD_WARNING_EXTRA
                } else {
                    0.
                };
                if let Some(error) = &item.error {
                    let text = g.text(
                        &t,
                        Style::Note,
                        error,
                        (card_w - 2. * s5 - 2. - 16.).max(1.),
                    )?;
                    extra += history_view::card_error_extra(f64::from(text.height));
                }
                self.extras.grow(k / self.grid.columns, extra);
            }
            self.l.grid_y = y;
            y += self
                .grid
                .content_height_with(self.shown.len(), &self.extras) as f32;
        }
        self.content_h = y + n("s-11");
        Ok(())
    }

    /// `.recording-recovery-section` at `(x, y)`, `width` wide: `--s-6`
    /// padding, `--s-4` gaps, rows split by `--border-subtle` with Recover and
    /// Discard (`.ui-btn` metrics) on the right.
    fn measure_recovery(&self, x: f32, y: f32, width: f32) -> Result<RecoveryLayout> {
        let (t, g) = (&self.t, &self.g);
        let n = |name: &str| t.n(name);
        let (s3, s4, s5, s6, h_md) = (n("s-3"), n("s-4"), n("s-5"), n("s-6"), n("h-md"));
        let copy = history_view::copy();
        let inner_x = x + 1. + s6;
        let inner_w = (width - 2. - 2. * s6).max(1.);
        let mut cy = y + 1. + s6;
        let title = g.text_sized(
            t,
            copy.recovery_title,
            n("text-lg"),
            "weight-semibold",
            Some("tracking-tight"),
        )?;
        cy += title.height + s4;
        let help = g.text(t, Style::Error, copy.recovery_help, inner_w)?;
        let help_y = cy;
        cy += help.height;
        let button = |label: &str| -> Result<f32> {
            Ok(2. + 2. * s5 + g.text(t, Style::Control, label, 1e4)?.width)
        };
        let mut rows = Vec::new();
        for draft in &self.drafts {
            cy += s4;
            let rule_y = cy;
            cy += 1. + s4;
            let buttons = if draft.actionable() {
                let busy = self.recovery_busy == Some(draft.serial);
                let recover = if busy && !self.recovery_discarding {
                    history_view::RECOVERING
                } else {
                    history_view::RECOVER
                };
                let discard = if busy && self.recovery_discarding {
                    history_view::DISCARDING
                } else if self.discard_armed == Some(draft.serial) {
                    history_view::DISCARD_CONFIRM
                } else {
                    history_view::DISCARD
                };
                Some((button(recover)?, button(discard)?))
            } else {
                None
            };
            let buttons_w = buttons.map_or(0., |(a, b)| a + s3 + b + s6);
            let text_w = (inner_w - buttons_w).max(1.);
            let row_title =
                g.text_sized(t, &draft.row.title, n("text-md"), "weight-medium", None)?;
            let detail = g.text(t, Style::Error, &draft.row.detail, text_w)?;
            // Shipping shows this row's Recover/Discard error in place of
            // its warning.
            let row_error = self.recovery_error_row == Some(draft.serial);
            let reason = (if row_error {
                self.recovery_error.clone()
            } else {
                None
            })
            .or_else(|| draft.reason())
            .map(|reason| g.text(t, Style::Error, &reason, text_w))
            .transpose()?;
            let text_h = row_title.height
                + 2.
                + detail.height
                + reason.as_ref().map_or(0., |r| 2. + r.height);
            let row_h = text_h.max(if buttons.is_some() { h_md } else { 0. });
            let text_y = cy + (row_h - text_h) / 2.;
            let by = cy + (row_h - h_md) / 2.;
            let (recover, discard) = match buttons {
                Some((rw, dw)) => {
                    let right = inner_x + inner_w;
                    (
                        Some(Rect::new(right - dw - s3 - rw, by, rw, h_md)),
                        Some(Rect::new(right - dw, by, dw, h_md)),
                    )
                }
                None => (None, None),
            };
            rows.push(RowLayout {
                serial: draft.serial,
                rule_y,
                text_y,
                title: row_title,
                detail,
                reason,
                row_error: row_error && self.recovery_error.is_some(),
                recover,
                discard,
            });
            cy += row_h;
        }
        let orphaned = self
            .recovery_error_row
            .is_none_or(|serial| self.draft(serial).is_none());
        let error = match self.recovery_error.as_ref().filter(|_| orphaned) {
            Some(error) => {
                cy += s4;
                let text = g.text(t, Style::Error, error, inner_w)?;
                let at = cy;
                cy += text.height;
                Some((text, at))
            }
            None => None,
        };
        cy += s6 + 1.;
        Ok(RecoveryLayout {
            section: Rect::new(x, y, width, cy - y),
            title,
            help,
            help_y,
            rows,
            error,
        })
    }

    /// Whether the section is shown.
    pub fn recovery_shown(&self) -> bool {
        self.texts.recovery.is_some()
    }

    /// The row's error, shown in place of its warning, and whether it is
    /// that error (`role="alert"`) rather than the warning.
    pub fn recovery_reason(&self, serial: u32) -> Option<(String, bool)> {
        let error = self
            .recovery_error
            .clone()
            .filter(|_| self.recovery_error_row == Some(serial));
        match error {
            Some(error) => Some((error, true)),
            None => self.draft(serial)?.reason().map(|reason| (reason, false)),
        }
    }

    /// The section's own error: a Recover/Discard error whose row is gone.
    pub fn recovery_orphaned_error(&self) -> Option<String> {
        let orphaned = self
            .recovery_error_row
            .is_none_or(|serial| self.draft(serial).is_none());
        self.recovery_error.clone().filter(|_| orphaned)
    }

    /// A section part's laid-out rect in client coordinates.
    pub fn recovery_part_rect(&self, part: RecoveryPart) -> Option<Rect> {
        let l = self.texts.recovery.as_ref()?;
        let s6 = self.t.n("s-6");
        let x = l.section.x + 1. + s6;
        let at = |text: &Text, y: f32| Some(self.client(Rect::new(x, y, text.width, text.height)));
        let row = |serial: u32| l.rows.iter().find(|row| row.serial == serial);
        match part {
            RecoveryPart::Section => Some(self.client(l.section)),
            RecoveryPart::Title => at(&l.title, l.section.y + 1. + s6),
            RecoveryPart::Help => at(&l.help, l.help_y),
            RecoveryPart::RowTitle(serial) => {
                let row = row(serial)?;
                at(&row.title, row.text_y)
            }
            RecoveryPart::Detail(serial) => {
                let row = row(serial)?;
                at(&row.detail, row.text_y + row.title.height + 2.)
            }
            RecoveryPart::Reason(serial) => {
                let row = row(serial)?;
                let y = row.text_y + row.title.height + 2. + row.detail.height + 2.;
                at(row.reason.as_ref()?, y)
            }
            RecoveryPart::Error => {
                let (text, y) = l.error.as_ref()?;
                at(text, *y)
            }
        }
    }

    /// A Recover or Discard button's rect in content coordinates.
    fn recovery_rect(&self, target: Target) -> Option<Rect> {
        let layout = self.texts.recovery.as_ref()?;
        layout.rows.iter().find_map(|row| match target {
            Target::Recover(serial) if serial == row.serial => row.recover,
            Target::Discard(serial) if serial == row.serial => row.discard,
            _ => None,
        })
    }

    /// A card's rect in content coordinates.
    pub fn card_rect(&self, k: usize) -> Rect {
        let (x, y) = self.grid.origin_with(k, &self.extras);
        let row = k / self.grid.columns;
        Rect::new(
            self.l.shell.x + x as f32,
            self.l.grid_y + y as f32,
            self.grid.card_width as f32,
            self.grid.row_card_height(row, &self.extras) as f32,
        )
    }

    /// The card-relative `.history-image-wrap` (the thumbnail button).
    fn card_image(card: Rect) -> Rect {
        Rect::new(1., 1., card.w - 2., history_view::CARD_IMAGE_HEIGHT as f32)
    }

    /// Card-relative rects of the trash button and the card's action buttons.
    pub fn card_parts(&self, k: usize) -> (Rect, [Rect; history_view::MAX_CARD_ACTIONS]) {
        let t = &self.t;
        let (s3, s5, h_md) = (t.n("s-3"), t.n("s-5"), t.n("h-md"));
        let w = self.grid.card_width as f32;
        let delete = Rect::new(w - 1. - s3 - h_md, 1. + s3, h_md, h_md);
        let card = &self.items[self.shown[k]].card;
        let warning = card.warning.is_some();
        let top = history_view::CARD_ACTIONS_TOP as f32
            + if warning {
                history_view::CARD_WARNING_EXTRA as f32
            } else {
                0.
            };
        let inner = (w - 2. - 2. * s5).max(0.);
        let widths = history_view::action_widths(
            &card.actions,
            f64::from(inner),
            f64::from(s3),
            f64::from(h_md),
        );
        let mut actions = [Rect::new(1. + s5, top, 0., h_md); history_view::MAX_CARD_ACTIONS];
        let mut x = 1. + s5;
        for (i, bw) in widths
            .into_iter()
            .take(history_view::MAX_CARD_ACTIONS)
            .enumerate()
        {
            let bw = bw as f32;
            actions[i] = Rect::new(x, top, bw, h_md);
            x += bw + s3;
        }
        (delete, actions)
    }

    /// A target's rect in client coordinates.
    pub fn target_rect(&self, target: Target) -> Rect {
        let r = match target {
            Target::Back => self.l.back,
            Target::Cancel => self.l.cancel,
            Target::DeleteAll => self.l.delete_all,
            Target::Filter(i) => self.l.filters[i],
            Target::Recover(_) | Target::Discard(_) => {
                self.recovery_rect(target).unwrap_or_default()
            }
            Target::Open(serial) | Target::Delete(serial) | Target::Action(serial, _) => {
                let Some(k) = self.shown_index(serial) else {
                    return Rect::default();
                };
                let card = self.card_rect(k);
                let (delete, actions) = self.card_parts(k);
                let part = match target {
                    Target::Action(_, i) => actions[i.min(history_view::MAX_CARD_ACTIONS - 1)],
                    Target::Open(_) => Self::card_image(card),
                    _ => delete,
                };
                Rect::new(card.x + part.x, card.y + part.y, part.w, part.h)
            }
        };
        self.client(r)
    }

    /// Content coordinates to client coordinates.
    pub fn client(&self, r: Rect) -> Rect {
        Rect::new(r.x, r.y - self.scroll, r.w, r.h)
    }

    pub fn max_scroll(&self) -> f32 {
        (self.content_h - self.h).max(0.)
    }

    pub fn set_scroll(&mut self, value: f32) {
        let target = (value.clamp(0., self.max_scroll()) * self.scale).round() / self.scale;
        if target == self.scroll {
            return;
        }
        self.scroll = target;
        self.nodes[self.content].rect.y = -target;
        self.nodes[self.content].props = true;
        let max = self.max_scroll();
        let track = self.h - 6.;
        let bar_h = (self.h * self.h / self.content_h.max(1.) - 6.)
            .max(18.)
            .min(track);
        let bar_y = 3.
            + if max > 0. {
                (track - bar_h) * target / max
            } else {
                0.
            };
        let bar = &mut self.nodes[self.scrollbar];
        if bar.rect.h != bar_h {
            bar.dirty = true;
        }
        bar.rect = Rect::new(self.w - SCROLLBAR + 3., bar_y, 4., bar_h);
        bar.visible = max > 0.;
        bar.props = true;
        self.need = true;
    }

    pub fn scroll_by(&mut self, delta: f32) {
        self.set_scroll(self.scroll + delta);
        if let Some((x, y)) = self.pointer {
            self.set_pointer(Some((x, y)));
        }
    }

    /// Scroll the least distance that shows `r` (content coordinates).
    fn reveal(&mut self, r: Rect) {
        let margin = self.t.n("s-6");
        if r.y - margin < self.scroll {
            self.set_scroll(r.y - margin);
        } else if r.y + r.h + margin > self.scroll + self.h {
            self.set_scroll(r.y + r.h + margin - self.h);
        }
    }

    /// Bind card slots to the cards in the viewport and release the rest.
    fn sync_slots(&mut self) {
        let mut needed: Vec<(usize, u32)> = Vec::new();
        if self.texts.empty.is_none() {
            let mut top = self.scroll - self.l.grid_y;
            let mut height = self.h;
            if top < 0. {
                height += top;
                top = 0.;
            }
            if height > 0. {
                let rows = self.grid.visible_rows_with(
                    self.shown.len(),
                    f64::from(top),
                    f64::from(height),
                    &self.extras,
                );
                let columns = self.grid.columns;
                for k in rows.start * columns..(rows.end * columns).min(self.shown.len()) {
                    needed.push((k, self.items[self.shown[k]].serial));
                }
            }
        }
        let keep: HashSet<u32> = needed.iter().map(|&(_, s)| s).collect();
        for index in 0..self.slots.len() {
            if let Some(serial) = self.slots[index].serial
                && !keep.contains(&serial)
            {
                self.unbind(index);
            }
        }
        for (k, serial) in needed {
            let slot = match self.slots.iter().position(|s| s.serial == Some(serial)) {
                Some(slot) => slot,
                None => {
                    let slot = self
                        .slots
                        .iter()
                        .position(|s| s.serial.is_none())
                        .unwrap_or_else(|| self.add_slot());
                    self.bind(slot, serial);
                    slot
                }
            };
            self.place_slot(slot, k);
        }
        let s = self.scale;
        let wanted: HashMap<u32, (u32, u32)> = self
            .slots
            .iter()
            .filter_map(|slot| slot.serial)
            .map(|serial| (serial, self.thumb_size(s)))
            .collect();
        *self.thumbs.wanted.lock().expect("wanted") = wanted;
    }

    /// Thumbnail pixel size: `object-fit: contain` inside the image wrap.
    fn thumb_size(&self, s: f32) -> (u32, u32) {
        let w = (self.grid.card_width as f32 - 2.).max(1.);
        let h = history_view::CARD_IMAGE_HEIGHT as f32 - 1.;
        (
            ((w * s).round() as u32).max(1),
            ((h * s).round() as u32).max(1),
        )
    }

    fn bind(&mut self, slot: usize, serial: u32) {
        self.slots[slot].serial = Some(serial);
        let group = self.slots[slot].group;
        self.nodes[group].visible = true;
        self.nodes[group].props = true;
        for node in self.slots[slot].nodes() {
            self.nodes[node].dirty = true;
            self.nodes[node].props = true;
        }
        self.request_thumb(serial);
    }

    fn unbind(&mut self, slot: usize) {
        self.slots[slot].serial = None;
        let group = self.slots[slot].group;
        self.nodes[group].visible = false;
        self.nodes[group].props = true;
        let nodes = self.slots[slot].nodes();
        for node in nodes {
            self.release.push(node);
        }
        // Motions on released nodes end with them.
        let slot_nodes: HashSet<usize> = self.slots[slot]
            .nodes()
            .into_iter()
            .chain([group])
            .collect();
        self.motions.retain(|m| !slot_nodes.contains(&m.node));
    }

    fn set_rect(&mut self, node: usize, r: Rect) {
        let n = &mut self.nodes[node];
        if n.rect != r {
            if (n.rect.w, n.rect.h) != (r.w, r.h) {
                n.dirty = true;
            }
            n.rect = r;
            n.props = true;
        }
    }

    fn place_slot(&mut self, slot: usize, k: usize) {
        let card = self.card_rect(k);
        let serial = self.slots[slot].serial;
        let lifted = serial.is_some() && self.hover_card == serial;
        let lift = if lifted { LIFT } else { 0. };
        let moving = self
            .motions
            .iter()
            .any(|m| m.node == self.slots[slot].group && m.prop == Prop::OffsetY);
        let group = self.slots[slot].group;
        let r = Rect::new(card.x, card.y - lift, card.w, card.h);
        if !moving {
            self.set_rect(group, r);
        } else {
            // A running lift keeps going; only the size may change.
            let n = &mut self.nodes[group];
            n.rect.x = r.x;
            n.rect.w = r.w;
            n.rect.h = r.h;
        }
        let whole = Rect::new(0., 0., card.w, card.h);
        let (delete, actions) = self.card_parts(k);
        let s = &self.slots[slot];
        let (shadow, base, outline, image, del, acts) =
            (s.shadow, s.base, s.outline, s.image, s.delete, s.actions);
        for node in [shadow, base, outline] {
            self.set_rect(node, whole);
        }
        self.set_rect(
            image,
            Rect::new(1., 1., card.w - 2., history_view::CARD_IMAGE_HEIGHT as f32),
        );
        self.set_rect(del[0], delete);
        self.set_rect(del[1], Rect::new(0., 0., delete.w, delete.h));
        self.set_rect(del[2], Rect::new(0., 0., delete.w, delete.h));
        let count = serial
            .and_then(|s| self.item(s))
            .map_or(0, |it| it.card.actions.len());
        for (i, a) in acts.iter().enumerate() {
            self.set_rect(a[0], actions[i]);
            self.set_rect(a[1], Rect::new(0., 0., actions[i].w, actions[i].h));
            self.set_rect(a[2], Rect::new(0., 0., actions[i].w, actions[i].h));
            let shown = i < count;
            if self.nodes[a[0]].visible != shown {
                self.nodes[a[0]].visible = shown;
                self.nodes[a[0]].props = true;
            }
        }
    }

    // ---- thumbnails ----

    fn request_thumb(&mut self, serial: u32) {
        // The offscreen renderer decodes its visible cards itself.
        if self.hwnd.is_invalid() {
            return;
        }
        let s = self.scale;
        let size = self.thumb_size(s);
        if let Some(position) = self.thumbs.cache.iter().position(|(c, _)| *c == serial) {
            // Most recently used last.
            let entry = self.thumbs.cache.remove(position).expect("cached");
            let fits = (entry.1.w, entry.1.h) == fit(size, (entry.1.w, entry.1.h));
            self.thumbs.cache.push_back(entry);
            if fits {
                return;
            }
        }
        if self.thumbs.failed.contains(&serial) || !self.thumbs.pending.insert(serial) {
            return;
        }
        let Some(item) = self.item(serial) else {
            return;
        };
        let (id, gray) = (item.entry.id.clone(), item.card.missing);
        // Wanted before it is queued, so the worker never skips it.
        if let Ok(mut wanted) = self.thumbs.wanted.lock() {
            wanted.insert(serial, size);
        }
        if self.thumbs.requests.is_none() {
            let (requests, queue) = channel();
            let (root, wanted, results, hwnd) = (
                self.root.clone(),
                self.thumbs.wanted.clone(),
                self.thumbs.sender.clone(),
                self.hwnd.0 as isize,
            );
            std::thread::spawn(move || thumb_worker(root, queue, wanted, results, hwnd));
            self.thumbs.requests = Some(requests);
        }
        if let Some(requests) = &self.thumbs.requests {
            let _ = requests.send((serial, id, gray, size));
        }
    }

    fn thumbs_ready(&mut self) {
        let results: Vec<ThumbResult> = self.thumbs.results.try_iter().collect();
        for (serial, _size, result) in results {
            self.thumbs.pending.remove(&serial);
            match result {
                Ok(thumb) => {
                    self.thumbs.cache.retain(|(s, _)| *s != serial);
                    self.thumbs.cache.push_back((serial, thumb));
                    while self.thumbs.cache.len() > THUMB_CACHE {
                        self.thumbs.cache.pop_front();
                    }
                }
                // Skipped (scrolled away): asked again when bound again.
                Err(skipped) if skipped.is_empty() => {}
                Err(error) => {
                    eprintln!("thumbnail failed: {error}");
                    self.thumbs.failed.insert(serial);
                }
            }
            if let Some(slot) = self.slots.iter().find(|s| s.serial == Some(serial)) {
                self.nodes[slot.image].dirty = true;
                self.need = true;
            }
        }
    }

    // ---- interaction ----

    fn curve(&self, name: &str) -> CubicBezier {
        let [x1, y1, x2, y2] = self.t.easing(name);
        CubicBezier::new(x1, y1, x2, y2).unwrap_or(CubicBezier::LINEAR)
    }

    fn animate(&mut self, node: usize, prop: Prop, to: f32, duration: &str) {
        let now = Instant::now();
        let current = |n: &Node| match prop {
            Prop::Opacity => n.opacity,
            Prop::OffsetY => n.rect.y,
        };
        let from = self
            .motions
            .iter()
            .find(|m| m.node == node && m.prop == prop)
            .map_or_else(
                || current(&self.nodes[node]),
                |m| m.value_at(m.progress(now)),
            );
        self.motions.retain(|m| !(m.node == node && m.prop == prop));
        let n = &mut self.nodes[node];
        match prop {
            Prop::Opacity => n.opacity = to,
            Prop::OffsetY => n.rect.y = to,
        }
        n.props = true;
        if self.reduced_motion || (from - to).abs() < 1e-4 || self.hwnd.is_invalid() {
            return;
        }
        let seconds = self.t.n(duration) / 1000.;
        let curve = self.curve("ease-standard");
        self.motions.push(Motion {
            node,
            prop,
            from,
            to,
            start: now,
            seconds,
            curve,
            applied: false,
            fresh: true,
        });
    }

    fn ctl_target(&self, ctl: Ctl) -> Option<Target> {
        let card = |slot: usize| self.slots.get(slot).and_then(|s| s.serial);
        Some(match ctl {
            Ctl::Back => Target::Back,
            Ctl::Cancel => Target::Cancel,
            Ctl::DeleteAll => Target::DeleteAll,
            Ctl::Filter(i) => Target::Filter(i),
            Ctl::Delete(slot) => Target::Delete(card(slot)?),
            Ctl::Action(slot, i) => Target::Action(card(slot)?, i),
        })
    }

    /// Bring hover layers, rings, disabled fades and card lifts to the
    /// current state, on the compositor when `animate`.
    fn refresh(&mut self, animate: bool) {
        for node in 0..self.nodes.len() {
            let (to, duration) = match self.nodes[node].kind {
                Kind::Control(ctl, layer) => {
                    let Some(target) = self.ctl_target(ctl) else {
                        continue;
                    };
                    let enabled = self.enabled(target);
                    match layer {
                        Layer::Ring => {
                            let shown = self.focus_visible && self.focus == Some(target);
                            if self.nodes[node].visible != shown {
                                self.nodes[node].visible = shown;
                                self.nodes[node].props = true;
                            }
                            continue;
                        }
                        Layer::Base => {
                            // `:disabled` opacity, per rule.
                            let faded = match ctl {
                                Ctl::Filter(_) => 0.4,
                                Ctl::Cancel | Ctl::DeleteAll => 0.6,
                                _ => 0.45,
                            };
                            let to = if enabled { 1. } else { faded };
                            if self.nodes[node].opacity != to {
                                self.nodes[node].opacity = to;
                                self.nodes[node].props = true;
                            }
                            continue;
                        }
                        Layer::Lit => {
                            let active =
                                matches!(target, Target::Filter(i) if FILTERS[i] == self.filter);
                            let lit = enabled && !active && self.hover == Some(target);
                            (f32::from(lit), "dur-2")
                        }
                    }
                }
                Kind::Shadow(slot) | Kind::Outline(slot) => {
                    let lit = self.slots[slot].serial.is_some()
                        && self.slots[slot].serial == self.hover_card;
                    (f32::from(lit), "dur-3")
                }
                _ => continue,
            };
            if animate {
                if (self.nodes[node].opacity - to).abs() > 1e-4 {
                    self.animate(node, Prop::Opacity, to, duration);
                }
            } else if self.nodes[node].opacity != to {
                self.nodes[node].opacity = to;
                self.nodes[node].props = true;
            }
        }
    }

    /// The control and card under a client point.
    pub fn hit(&self, x: f32, y: f32) -> (Option<Target>, Option<u32>) {
        let cy = y + self.scroll;
        let inside = |r: Rect| r.contains(x, cy);
        if inside(self.l.back) {
            return (Some(Target::Back), None);
        }
        if self.has_entries() {
            if self.confirm_all.is_some() && inside(self.l.cancel) {
                return (Some(Target::Cancel), None);
            }
            if inside(self.l.delete_all) {
                return (Some(Target::DeleteAll), None);
            }
            for i in 0..FILTERS.len() {
                if inside(self.l.filters[i]) {
                    return (Some(Target::Filter(i)), None);
                }
            }
        }
        if let Some(l) = &self.texts.recovery {
            for row in &l.rows {
                for (target, r) in [
                    (Target::Recover(row.serial), row.recover),
                    (Target::Discard(row.serial), row.discard),
                ] {
                    if r.is_some_and(inside) {
                        return (Some(target), None);
                    }
                }
            }
        }
        if self.texts.empty.is_some() {
            return (None, None);
        }
        for slot in &self.slots {
            let Some(serial) = slot.serial else { continue };
            let Some(k) = self.shown_index(serial) else {
                continue;
            };
            let card = self.card_rect(k);
            if !inside(card) {
                continue;
            }
            let (delete, actions) = self.card_parts(k);
            let (lx, ly) = (x - card.x, cy - card.y);
            if delete.contains(lx, ly) {
                return (Some(Target::Delete(serial)), Some(serial));
            }
            let count = self.item(serial).map_or(0, |it| it.card.actions.len());
            for (i, r) in actions.iter().enumerate().take(count) {
                if r.contains(lx, ly) {
                    return (Some(Target::Action(serial, i)), Some(serial));
                }
            }
            if Self::card_image(card).contains(lx, ly) {
                return (Some(Target::Open(serial)), Some(serial));
            }
            return (None, Some(serial));
        }
        (None, None)
    }

    fn set_pointer(&mut self, pointer: Option<(f32, f32)>) {
        self.pointer = pointer;
        let (hover, card) = pointer.map_or((None, None), |(x, y)| self.hit(x, y));
        if hover == self.hover && card == self.hover_card {
            return;
        }
        let recovery =
            |t: Option<Target>| matches!(t, Some(Target::Recover(_) | Target::Discard(_)));
        if recovery(hover) || recovery(self.hover) {
            self.nodes[self.recovery_node].dirty = true;
        }
        self.dirty_image(hover);
        self.dirty_image(self.hover);
        self.hover = hover;
        if card != self.hover_card {
            let old = std::mem::replace(&mut self.hover_card, card);
            for serial in [old, card].into_iter().flatten() {
                self.lift(serial);
            }
        }
        self.refresh(true);
        self.hover_tip();
        self.need = true;
    }

    /// Redraw a thumbnail whose hover fill or focus ring may change.
    fn dirty_image(&mut self, target: Option<Target>) {
        if let Some(Target::Open(serial)) = target
            && let Some(slot) = self.slots.iter().find(|s| s.serial == Some(serial))
        {
            self.nodes[slot.image].dirty = true;
        }
    }

    /// Animate a card toward its hovered or resting height.
    fn lift(&mut self, serial: u32) {
        let (Some(slot), Some(k)) = (
            self.slots.iter().position(|s| s.serial == Some(serial)),
            self.shown_index(serial),
        ) else {
            return;
        };
        let rest = self.card_rect(k).y;
        let to = if self.hover_card == Some(serial) {
            rest - LIFT
        } else {
            rest
        };
        self.animate(self.slots[slot].group, Prop::OffsetY, to, "dur-3");
    }

    /// Tab order: Back, the header actions, filters, then each card's trash
    /// and actions in DOM order; disabled controls are skipped.
    pub fn focusable(&self) -> Vec<Target> {
        let mut list = vec![Target::Back];
        if self.has_entries() {
            if self.confirm_all.is_some() {
                list.push(Target::Cancel);
            }
            list.push(Target::DeleteAll);
            list.extend((0..FILTERS.len()).map(Target::Filter));
        }
        for draft in self.drafts.iter().filter(|d| d.actionable()) {
            list.extend([Target::Recover(draft.serial), Target::Discard(draft.serial)]);
        }
        for &i in &self.shown {
            let item = &self.items[i];
            list.push(Target::Open(item.serial));
            list.push(Target::Delete(item.serial));
            list.extend((0..item.card.actions.len()).map(|a| Target::Action(item.serial, a)));
        }
        list.retain(|&t| self.enabled(t));
        list
    }

    pub fn set_focus(&mut self, focus: Option<Target>, visible: bool) {
        if focus == self.focus && visible == self.focus_visible {
            return;
        }
        let changed = focus != self.focus;
        self.dirty_image(focus);
        self.dirty_image(self.focus);
        self.focus = focus;
        self.focus_visible = visible;
        self.nodes[self.recovery_node].dirty = true;
        if let Some(target) = focus {
            if visible {
                let r = self.target_rect(target);
                let content = match target.serial().and_then(|s| self.shown_index(s)) {
                    Some(k) => self.card_rect(k),
                    None => Rect::new(r.x, r.y + self.scroll, r.w, r.h),
                };
                self.reveal(content);
            }
            if changed {
                self.events.push(Event::Focus(target));
            }
        }
        self.refresh(true);
        self.need = true;
    }

    fn focus_step(&mut self, forward: bool) {
        let list = self.focusable();
        if list.is_empty() {
            return;
        }
        let next = match self.focus.and_then(|f| list.iter().position(|&t| t == f)) {
            Some(i) if forward => list[(i + 1) % list.len()],
            Some(i) => list[(i + list.len() - 1) % list.len()],
            None if forward => list[0],
            None => list[list.len() - 1],
        };
        self.set_focus(Some(next), true);
    }

    /// Arrow keys between cards (`Grid::step`), keeping the focused part.
    fn grid_step(&mut self, columns: isize, rows: isize) -> bool {
        let Some(focus) = self.focus else {
            return false;
        };
        let Some(k) = focus.serial().and_then(|s| self.shown_index(s)) else {
            return false;
        };
        let next = self.grid.step(k, self.shown.len(), columns, rows);
        let serial = self.items[self.shown[next]].serial;
        let same = match focus {
            Target::Action(_, i) => Target::Action(serial, i),
            Target::Open(_) => Target::Open(serial),
            _ => Target::Delete(serial),
        };
        let target = [same, Target::Delete(serial)]
            .into_iter()
            .find(|&t| self.target_exists(t) && self.enabled(t));
        if let Some(target) = target {
            self.set_focus(Some(target), true);
        }
        true
    }

    // ---- drawing ----

    fn draw(&self, dc: &ID2D1DeviceContext, node: usize) -> Result<()> {
        let n = &self.nodes[node];
        let t = &self.t;
        let g = &self.g;
        let c = |name: &str| t.color(name);
        let (w, h) = (n.rect.w, n.rect.h);
        let all = rect(0., 0., w, h);
        let (s3, s5) = (t.n("s-3"), t.n("s-5"));
        let r_md = t.n("r-md");
        let centered = |text: &Text| (h - text.height) / 2.;
        match n.kind {
            Kind::Group | Kind::Slot(_) => {}
            Kind::Canvas => gfx::fill(dc, all, c("surface-canvas"))?,
            Kind::Heading => {
                if let Some(title) = &self.texts.title {
                    gfx::text(dc, title, 0., 0., c("text"))?;
                }
                if let Some(lede) = &self.texts.lede {
                    gfx::text(dc, lede, 0., self.l.title_h + s3, c("text-subtle"))?;
                }
            }
            Kind::Rule => {
                if let Some(last) = self.l.filters.last() {
                    let track_w = (last.x + last.w - self.l.toolbar.x + 3.).max(0.);
                    let track_h = t.n("h-sm") + 6.;
                    let track = rect(0., 0., track_w, track_h);
                    gfx::fill_round(dc, track, track_h / 2., c("surface-sunken"))?;
                    gfx::border(dc, track, track_h / 2., 1., c("border-subtle"))?;
                }
                gfx::fill(dc, rect(0., h - 1., w, h), c("border-subtle"))?;
            }
            Kind::Error => {
                gfx::fill_round(dc, all, r_md, c("danger-surface"))?;
                if let Some(text) = &self.texts.error {
                    gfx::text(dc, text, s5, t.n("s-4"), c("danger-text"))?;
                }
            }
            Kind::Empty => {
                if let Some((title, body)) = &self.texts.empty {
                    let block =
                        EMPTY_BOX + s5 + title.height + body.as_ref().map_or(0., |b| s3 + b.height);
                    let top = ((h - block) / 2.).round();
                    let x = ((w - EMPTY_BOX) / 2.).round();
                    let r = rect(x, top, x + EMPTY_BOX, top + EMPTY_BOX);
                    let radius = t.n("r-xl");
                    gfx::fill_round(dc, r, radius, c("surface-raised"))?;
                    gfx::border(dc, r, radius, 1., c("border"))?;
                    let inset = (EMPTY_BOX - EMPTY_ICON) / 2.;
                    gfx::icon(
                        dc,
                        &g.factory,
                        "history",
                        &[],
                        (x + inset, top + inset, EMPTY_ICON),
                        1.6,
                        c("text-subtle"),
                    )?;
                    let y = top + EMPTY_BOX + s5;
                    gfx::text(dc, title, (w - title.width) / 2., y, c("text"))?;
                    if let Some(body) = body {
                        let y = y + title.height + s3;
                        gfx::text(dc, body, (w - body.width) / 2., y, c("text-subtle"))?;
                    }
                }
            }
            Kind::Scrollbar => gfx::fill_round(dc, all, w / 2., c("border-strong"))?,
            Kind::Control(ctl, layer) => self.draw_control(dc, ctl, layer, (w, h), centered)?,
            Kind::Shadow(_) => gfx::shadow(dc, all, t.n("r-xl"), t.shadow("shadow-md"))?,
            Kind::Outline(_) => gfx::border(dc, all, t.n("r-xl"), 1., c("border-strong"))?,
            Kind::CardBase(slot) => self.draw_card(dc, slot, (w, h))?,
            Kind::Image(slot) => self.draw_image(dc, slot, (w, h))?,
            Kind::Recovery => self.draw_recovery(dc)?,
            Kind::Tip => self.draw_tip(dc, (w, h))?,
        }
        Ok(())
    }

    /// `.recording-recovery-section`, drawn in its node's coordinates.
    fn draw_recovery(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let Some(l) = &self.texts.recovery else {
            return Ok(());
        };
        let t = &self.t;
        let g = &self.g;
        let c = |name: &str| t.color(name);
        let (ox, oy) = (l.section.x, l.section.y);
        let local = |r: Rect| rect(r.x - ox, r.y - oy, r.x - ox + r.w, r.y - oy + r.h);
        let all = rect(0., 0., l.section.w, l.section.h);
        let radius = t.n("r-xl");
        let s6 = t.n("s-6");
        gfx::shadow(dc, all, radius, t.shadow("shadow-sm"))?;
        gfx::fill_round(dc, all, radius, c("surface-raised"))?;
        gfx::border(dc, all, radius, 1., c("caution-surface"))?;
        let x = 1. + s6;
        gfx::text(dc, &l.title, x, 1. + s6, c("text"))?;
        gfx::text(dc, &l.help, x, l.help_y - oy, c("text-subtle"))?;
        let inner_w = l.section.w - 2. - 2. * s6;
        for row in &l.rows {
            gfx::fill(
                dc,
                rect(x, row.rule_y - oy, x + inner_w, row.rule_y - oy + 1.),
                c("border-subtle"),
            )?;
            let mut y = row.text_y - oy;
            gfx::text(dc, &row.title, x, y, c("text"))?;
            y += row.title.height + 2.;
            gfx::text(dc, &row.detail, x, y, c("text-subtle"))?;
            if let Some(reason) = &row.reason {
                y += row.detail.height + 2.;
                let ink = if row.row_error {
                    "danger-text"
                } else {
                    "caution-text"
                };
                gfx::text(dc, reason, x, y, c(ink))?;
            }
            for (target, r) in [
                (Target::Recover(row.serial), row.recover),
                (Target::Discard(row.serial), row.discard),
            ] {
                let Some(r) = r else { continue };
                let b = local(r);
                let enabled = self.enabled(target);
                let hovered = enabled && self.hover == Some(target);
                // Shipping adds `.danger` only to the armed Discard.
                let danger = matches!(target, Target::Discard(s) if self.discard_armed == Some(s));
                // `.ui-btn`; the armed Discard is the loud signal button
                // (`.recording-recovery-row button.danger`).
                let ink = if danger {
                    let bg = if hovered {
                        "theme-signal-deep"
                    } else {
                        "theme-signal-strong"
                    };
                    gfx::fill_round(dc, b, t.n("r-md"), c(bg))?;
                    D2D1_COLOR_F {
                        r: 1.,
                        g: 1.,
                        b: 1.,
                        a: 1.,
                    }
                } else {
                    gfx::shadow(dc, b, t.n("r-md"), t.shadow("shadow-xs"))?;
                    let (bg, edge) = if hovered {
                        ("control-hover", "border-strong")
                    } else {
                        ("control", "control-border")
                    };
                    gfx::fill_round(dc, b, t.n("r-md"), c(bg))?;
                    gfx::border(dc, b, t.n("r-md"), 1., c(edge))?;
                    c("text")
                };
                let ink = if enabled {
                    ink
                } else {
                    D2D1_COLOR_F {
                        a: ink.a * 0.45,
                        ..ink
                    }
                };
                let label = g.text(t, Style::Control, &self.name(target), 1e4)?;
                let lx = b.left + (b.right - b.left - label.width) / 2.;
                let ly = b.top + (b.bottom - b.top - label.height) / 2.;
                gfx::text(dc, &label, lx, ly, ink)?;
                if self.focus_visible && self.focus == Some(target) {
                    gfx::ring(dc, b, t.n("r-md"), 0., 2., c("surface-canvas"))?;
                    gfx::ring(
                        dc,
                        b,
                        t.n("r-md"),
                        2.,
                        4.,
                        t.color_alpha("theme-accent", 0.55),
                    )?;
                }
            }
        }
        if let Some((text, at)) = &l.error {
            gfx::text(dc, text, x, at - oy, c("danger-text"))?;
        }
        Ok(())
    }

    fn draw_control(
        &self,
        dc: &ID2D1DeviceContext,
        ctl: Ctl,
        layer: Layer,
        (w, h): (f32, f32),
        centered: impl Fn(&Text) -> f32,
    ) -> Result<()> {
        let t = &self.t;
        let g = &self.g;
        let c = |name: &str| t.color(name);
        let all = rect(0., 0., w, h);
        let (s3, s5) = (t.n("s-3"), t.n("s-5"));
        let r_md = t.n("r-md");
        let white = D2D1_COLOR_F {
            r: 1.,
            g: 1.,
            b: 1.,
            a: 1.,
        };
        let lit = layer == Layer::Lit;
        if layer == Layer::Ring {
            let radius = match ctl {
                Ctl::Filter(_) => h / 2.,
                _ => r_md,
            };
            gfx::ring(dc, all, radius, 0., 2., c("surface-canvas"))?;
            return gfx::ring(dc, all, radius, 2., 4., t.color_alpha("theme-accent", 0.55));
        }
        // An icon then a label, from `x`.
        let icon_label =
            |name: &str, label: &Text, x: f32, size: f32, color: D2D1_COLOR_F| -> Result<()> {
                gfx::icon(
                    dc,
                    &g.factory,
                    name,
                    &[],
                    (x, (h - size) / 2., size),
                    1.7,
                    color,
                )?;
                gfx::text(dc, label, x + size + s3, centered(label), color)
            };
        match ctl {
            Ctl::Back => {
                if lit {
                    gfx::fill_round(dc, all, r_md, c("surface-hover"))?;
                }
                let color = c(if lit { "text" } else { "text-muted" });
                if let Some(label) = &self.texts.back {
                    icon_label("chevron-left", label, 1. + s5, ICON, color)?;
                }
            }
            Ctl::Cancel => {
                if lit {
                    gfx::fill_round(dc, all, r_md, c("surface-hover"))?;
                }
                if let Some(label) = &self.texts.cancel {
                    let color = c(if lit { "text" } else { "text-muted" });
                    gfx::text(dc, label, 1. + s5, centered(label), color)?;
                }
            }
            Ctl::DeleteAll => {
                let confirm = self.confirm_all.is_some() && !self.deleting_all;
                let (bg, ink) = match (confirm, lit) {
                    (true, false) => (Some(c("theme-signal-strong")), white),
                    (true, true) => (Some(c("theme-signal-deep")), white),
                    (false, true) => (Some(c("danger-surface")), c("danger-text")),
                    (false, false) => (None, c("text-subtle")),
                };
                if let Some(bg) = bg {
                    gfx::fill_round(dc, all, r_md, bg)?;
                }
                if let Some(label) = &self.texts.delete_all {
                    icon_label("trash", label, 1. + s5, ICON, ink)?;
                }
            }
            Ctl::Filter(i) => {
                let active = FILTERS[i] == self.filter;
                let pill = h / 2.;
                if active && !lit {
                    gfx::shadow(dc, all, pill, t.shadow("shadow-xs"))?;
                    gfx::fill_round(dc, all, pill, c("surface-raised"))?;
                    gfx::border(dc, all, pill, 1., c("border"))?;
                } else if lit {
                    gfx::fill_round(dc, all, pill, c("surface-hover"))?;
                }
                if let Some((label, count)) = self.texts.filters.get(i) {
                    let color = c(if active || lit { "text" } else { "text-subtle" });
                    let x = 1. + t.n("s-4");
                    gfx::text(dc, label, x, centered(label), color)?;
                    let x = x + label.width + s3;
                    gfx::text(dc, count, x, centered(count), c("text-faint"))?;
                }
            }
            Ctl::Delete(slot) => {
                let Some(item) = self.slots[slot].serial.and_then(|s| self.item(s)) else {
                    return Ok(());
                };
                let pill = h / 2.;
                let ink = if lit {
                    gfx::fill_round(dc, all, pill, c("theme-signal"))?;
                    white
                } else {
                    gfx::shadow(dc, all, pill, t.shadow("shadow-sm"))?;
                    if item.confirm.is_some() {
                        gfx::fill_round(dc, all, pill, c("theme-signal-strong"))?;
                        white
                    } else {
                        gfx::fill_round(dc, all, pill, c("glass-strong"))?;
                        gfx::border(dc, all, pill, 1., c("glass-border"))?;
                        c("glass-text")
                    }
                };
                let inset = (w - DELETE_ICON) / 2.;
                gfx::icon(
                    dc,
                    &g.factory,
                    "trash",
                    &[],
                    (inset, (h - DELETE_ICON) / 2., DELETE_ICON),
                    1.7,
                    ink,
                )?;
            }
            Ctl::Action(slot, i) => {
                let Some(item) = self.slots[slot].serial.and_then(|s| self.item(s)) else {
                    return Ok(());
                };
                let Some(&action) = item.card.actions.get(i) else {
                    return Ok(());
                };
                let primary = action == CardAction::Edit;
                let ink = if primary {
                    if !lit {
                        gfx::shadow(dc, all, r_md, t.shadow("shadow-btn-primary"))?;
                    }
                    let bg = if lit { "solid-hover" } else { "solid" };
                    gfx::fill_round(dc, all, r_md, c(bg))?;
                    gfx::tactile_finish(dc, &g.factory, (all, r_md), t, false, lit, 1.)?;
                    gfx::border(
                        dc,
                        all,
                        r_md,
                        1.,
                        D2D1_COLOR_F {
                            r: 0.,
                            g: 0.,
                            b: 0.,
                            a: 0.1,
                        },
                    )?;
                    c("solid-ink")
                } else {
                    if !lit {
                        gfx::shadow(dc, all, r_md, t.shadow("shadow-btn"))?;
                    }
                    let (bg, edge) = if lit {
                        ("control-hover", "border-strong")
                    } else {
                        ("control", "control-border")
                    };
                    gfx::fill_round(dc, all, r_md, c(bg))?;
                    gfx::tactile_finish(dc, &g.factory, (all, r_md), t, false, lit, 1.)?;
                    gfx::border(dc, all, r_md, 1., c(edge))?;
                    c("text")
                };
                let busy = item.busy == Some(Busy::Action(action));
                let done =
                    item.done.is_some_and(|(a, _)| a == action) && action.done_label().is_some();
                // Drop the save icon while saving and show a check on Copy /
                // Restore success.
                let icon = if done {
                    Some("check")
                } else {
                    action
                        .icon()
                        .filter(|_| !(busy && action == CardAction::SaveFile))
                };
                if action.icon_only() {
                    if let Some(name) = icon {
                        gfx::icon(
                            dc,
                            &g.factory,
                            name,
                            &[],
                            ((w - ICON) / 2., (h - ICON) / 2., ICON),
                            1.7,
                            ink,
                        )?;
                    }
                } else {
                    let label = item.action_label(action);
                    let style = if primary {
                        Style::Strong
                    } else {
                        Style::Control
                    };
                    let text = g.text(t, style, label, 1e4)?;
                    let pad = 1. + t.n("s-4");
                    let icon_w = icon.map_or(0., |_| ICON + s3);
                    let room = (w - 2. * pad - icon_w).max(1.);
                    if text.width > room {
                        g.ellipsis(&text, room)?;
                    }
                    let content = icon_w + text.width.min(room);
                    let x = ((w - content) / 2.).max(pad);
                    match icon {
                        Some(name) => icon_label(name, &text, x, ICON, ink)?,
                        None => gfx::text(dc, &text, x, centered(&text), ink)?,
                    }
                }
            }
        }
        Ok(())
    }

    fn draw_card(&self, dc: &ID2D1DeviceContext, slot: usize, (w, h): (f32, f32)) -> Result<()> {
        let Some(item) = self.slots[slot].serial.and_then(|s| self.item(s)) else {
            return Ok(());
        };
        let t = &self.t;
        let g = &self.g;
        let c = |name: &str| t.color(name);
        let all = rect(0., 0., w, h);
        let radius = t.n("r-xl");
        let (s3, s5) = (t.n("s-3"), t.n("s-5"));
        gfx::fill_round(dc, all, radius, c("surface-raised"))?;
        gfx::border(dc, all, radius, 1., c("border-subtle"))?;
        let x = 1. + s5;
        let width = (w - 2. * x).max(1.);
        let mut y = (history_view::CARD_IMAGE_HEIGHT + history_view::CARD_DIVIDER) as f32 + s5;
        let date = g.text(t, Style::Date, &item.card.date, 1e4)?;
        if date.width > width {
            g.ellipsis(&date, width)?;
        }
        gfx::text(dc, &date, x, y + 1., c("text"))?;
        y += history_view::CARD_DATE_HEIGHT as f32 + t.n("s-2");
        let details = g.text(t, Style::Subtitle, &item.card.details, 1e4)?;
        gfx::text(dc, &details, x, y, c("text-subtle"))?;
        if let Some(warning) = &item.card.warning {
            y += history_view::CARD_LINE_HEIGHT as f32 + t.n("s-2");
            let warning = g.text(t, Style::Subtitle, warning, 1e4)?;
            gfx::text(dc, &warning, x, y, c("caution-text"))?;
        }
        if let Some(error) = &item.error {
            let k = self.shown_index(item.serial).unwrap_or(0);
            let top = self.card_parts(k).1[0].y + t.n("h-md") + s3;
            let pad_x = history_view::CARD_ERROR_PADDING_X as f32;
            let pad_y = history_view::CARD_ERROR_PADDING_Y as f32;
            let text = g.text(t, Style::Note, error, (width - 2. * pad_x).max(1.))?;
            let r = rect(x, top, x + width, top + 2. * pad_y + text.height);
            gfx::fill_round(dc, r, t.n("r-sm"), c("danger-surface"))?;
            gfx::text(dc, &text, x + pad_x, top + pad_y, c("danger-text"))?;
        }
        Ok(())
    }

    fn draw_image(&self, dc: &ID2D1DeviceContext, slot: usize, (w, h): (f32, f32)) -> Result<()> {
        let Some(item) = self.slots[slot].serial.and_then(|s| self.item(s)) else {
            return Ok(());
        };
        let t = &self.t;
        let g = &self.g;
        let c = |name: &str| t.color(name);
        let area = rect(0., 0., w, h - 1.);
        let wrap = rounded_top(&g.factory, area, t.n("r-xl") - 1.)?;
        // `.history-image-open:not(:disabled):hover`: the sunken fill mixed
        // 12% toward the accent.
        let open = Target::Open(item.serial);
        let fill = if self.hover == Some(open) && self.enabled(open) {
            let (a, b) = (c("surface-sunken"), c("theme-accent"));
            let mix = |x: f32, y: f32| x * 0.88 + y * 0.12;
            D2D1_COLOR_F {
                r: mix(a.r, b.r),
                g: mix(a.g, b.g),
                b: mix(a.b, b.b),
                a: mix(a.a, b.a),
            }
        } else {
            c("surface-sunken")
        };
        unsafe {
            dc.FillGeometry(&wrap, &gfx::brush(dc, fill)?, None);
        }
        let thumb = self
            .thumbs
            .cache
            .iter()
            .find(|(s, _)| Some(*s) == self.slots[slot].serial)
            .map(|(_, thumb)| thumb);
        if let Some(thumb) = thumb {
            self.draw_thumb(dc, thumb, area, item.card.missing)?;
        }
        gfx::fill(dc, rect(0., h - 1., w, h), c("border-subtle"))?;
        if item.card.missing {
            // `.history-missing-label`.
            let label = g.text(t, Style::Button, history_view::copy().missing, 1e4)?;
            let (px, py) = (t.n("s-4"), t.n("s-3"));
            let (lw, lh) = (label.width + 2. * px + 2., label.height + 2. * py + 2.);
            let (x, y) = (((w - lw) / 2.).round(), ((h - 1. - lh) / 2.).round());
            let r = rect(x, y, x + lw, y + lh);
            gfx::fill_round(dc, r, t.n("r-md"), c("surface-raised"))?;
            gfx::border(dc, r, t.n("r-md"), 1., c("border"))?;
            gfx::text(dc, &label, x + 1. + px, y + 1. + py, c("text-muted"))?;
        }
        // `.history-image-open:focus-visible`: `inset var(--focus-ring)`.
        if self.focus_visible && self.focus == Some(open) {
            let radius = t.n("r-xl") - 1.;
            gfx::ring(dc, area, radius, -2., 0., c("surface-canvas"))?;
            gfx::ring(
                dc,
                area,
                radius,
                -4.,
                -2.,
                t.color_alpha("theme-accent", 0.55),
            )?;
        }
        Ok(())
    }

    /// `object-fit: contain`, clipped to the wrap's rounded top corners;
    /// missing recordings at 30% (shipping `.history-image-missing img`).
    fn draw_thumb(
        &self,
        dc: &ID2D1DeviceContext,
        thumb: &Thumb,
        area: D2D_RECT_F,
        missing: bool,
    ) -> Result<()> {
        if thumb.w == 0 || thumb.h == 0 {
            return Ok(());
        }
        let (aw, ah) = (area.right - area.left, area.bottom - area.top);
        let fit = (aw / thumb.w as f32).min(ah / thumb.h as f32);
        let (dw, dh) = (thumb.w as f32 * fit, thumb.h as f32 * fit);
        let (dx, dy) = (area.left + (aw - dw) / 2., area.top + (ah - dh) / 2.);
        unsafe {
            let device_key = dc.GetDevice().map_or(0, |d| d.as_raw() as usize);
            let mut cached = thumb.bitmap.borrow_mut();
            if cached.as_ref().is_none_or(|(dev, _)| *dev != device_key) {
                let bitmap = dc.CreateBitmap(
                    D2D_SIZE_U {
                        width: thumb.w,
                        height: thumb.h,
                    },
                    Some(thumb.pixels.as_ptr() as *const _),
                    thumb.w * 4,
                    &D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format:
                                windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.,
                        dpiY: 96.,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                        colorContext: std::mem::ManuallyDrop::new(None),
                    },
                )?;
                *cached = Some((device_key, bitmap));
            }
            let bitmap = &cached.as_ref().expect("created thumb bitmap").1;
            let brush = dc.CreateBitmapBrush(
                bitmap,
                Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                }),
                None,
            )?;
            brush.SetTransform(&Matrix3x2 {
                M11: fit,
                M12: 0.,
                M21: 0.,
                M22: fit,
                M31: dx,
                M32: dy,
            });
            if missing {
                brush.SetOpacity(0.3);
            }
            // The wrap's rounded top corners clip an image that reaches them;
            // no geometry combine, which Wine lacks too.
            let image = rect(dx, dy, dx + dw, dy + dh);
            let radius = self.t.n("r-xl") - 1.;
            if dy - area.top < 0.5 && dx - area.left < radius {
                let clipped = rounded_top(&self.g.factory, image, radius)?;
                dc.FillGeometry(&clipped, &brush, None);
            } else {
                dc.FillRectangle(&image, &brush);
            }
        }
        Ok(())
    }

    /// Paint every visible node into `dc` (the `--screenshot` renderer).
    pub fn paint(&self, dc: &ID2D1DeviceContext, scale: f32) -> Result<()> {
        self.paint_node(dc, scale, 0, (0., 0.))
    }

    fn paint_node(
        &self,
        dc: &ID2D1DeviceContext,
        scale: f32,
        node: usize,
        origin: (f32, f32),
    ) -> Result<()> {
        let n = &self.nodes[node];
        if !n.visible || n.opacity <= 0. {
            return Ok(());
        }
        let (x, y) = (origin.0 + n.rect.x, origin.1 + n.rect.y);
        let layer = n.opacity < 1.;
        unsafe {
            dc.SetTransform(&Matrix3x2::identity());
            if layer {
                dc.PushLayer(
                    &D2D1_LAYER_PARAMETERS1 {
                        contentBounds: rect(-1e6, -1e6, 1e6, 1e6),
                        opacity: n.opacity,
                        maskTransform: Matrix3x2::identity(),
                        ..Default::default()
                    },
                    None::<&ID2D1Layer>,
                );
            }
            if n.kind != Kind::Group {
                dc.SetTransform(&Matrix3x2 {
                    M11: scale,
                    M12: 0.,
                    M21: 0.,
                    M22: scale,
                    M31: (x * scale).round(),
                    M32: (y * scale).round(),
                });
                self.draw(dc, node)?;
            }
            for &child in &self.children[node] {
                self.paint_node(dc, scale, child, (x, y))?;
            }
            dc.SetTransform(&Matrix3x2::identity());
            if layer {
                dc.PopLayer();
            }
        }
        Ok(())
    }

    // ---- composition ----

    fn client_dips(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(self.hwnd, &mut rc);
        }
        (rc.right as f32 / self.scale, rc.bottom as f32 / self.scale)
    }

    /// Fixed nodes follow the page state: what shows, and where.
    fn place_fixed(&mut self) {
        let actions = self.has_entries();
        let confirming = actions && self.confirm_all.is_some();
        let l = &self.l;
        let mut set = vec![
            (self.heading, l.heading, true),
            (self.back.base, l.back, true),
            (self.cancel.base, l.cancel, confirming),
            (self.delete_all.base, l.delete_all, actions),
            (self.rule, l.toolbar, actions),
            (self.error_node, l.error, self.error.is_some()),
            (self.empty, l.empty, self.texts.empty.is_some()),
            (
                self.recovery_node,
                self.texts
                    .recovery
                    .as_ref()
                    .map_or_else(Rect::default, |r| r.section),
                self.texts.recovery.is_some(),
            ),
        ];
        for (i, f) in self.filters.iter().enumerate() {
            set.push((f.base, l.filters[i], actions));
        }
        let layered: Vec<Layered> = [self.back, self.cancel, self.delete_all]
            .into_iter()
            .chain(self.filters.iter().copied())
            .collect();
        for (node, r, visible) in set {
            self.set_rect(node, r);
            if self.nodes[node].visible != visible {
                self.nodes[node].visible = visible;
                self.nodes[node].props = true;
                self.nodes[node].dirty = true;
            }
        }
        for layer in layered {
            let r = self.nodes[layer.base].rect;
            let local = Rect::new(0., 0., r.w, r.h);
            self.set_rect(layer.lit, local);
            self.set_rect(layer.ring, local);
        }
        let grid = self.texts.empty.is_none();
        if self.nodes[self.grid_node].visible != grid {
            self.nodes[self.grid_node].visible = grid;
            self.nodes[self.grid_node].props = true;
        }
    }

    pub fn prepare(&mut self) -> Result<()> {
        if std::mem::take(&mut self.relayout) {
            let (w, h) = if self.hwnd.is_invalid() {
                (self.w, self.h)
            } else {
                self.client_dips()
            };
            self.layout(w, h)?;
        }
        self.place_fixed();
        self.sync_slots();
        self.place_tip();
        Ok(())
    }

    fn frame(&mut self) -> Result<()> {
        // Nothing draws while released; `restore_surfaces` redraws it all.
        if self.released {
            return Ok(());
        }
        self.prepare()?;
        let Some(dcomp) = self.dcomp.clone() else {
            return Ok(());
        };
        let s = self.scale;
        unsafe {
            for node in std::mem::take(&mut self.release) {
                if self.surfaces[node].take().is_some()
                    && let Some(visual) = &self.visuals[node]
                {
                    visual.SetContent(None::<&IUnknown>)?;
                }
            }
        }
        let count = self.nodes.len();
        // Snap edges to device pixels, as Preferences does.
        let mut abs = vec![(0f32, 0f32); count];
        let mut origin = vec![(0f32, 0f32); count];
        let mut snapped = vec![(0f32, 0f32); count];
        let mut shown = vec![true; count];
        for i in 0..count {
            let node = &self.nodes[i];
            let base = node.parent.map_or((0., 0.), |p| abs[p]);
            shown[i] = node.visible && node.parent.is_none_or(|p| shown[p]);
            abs[i] = (base.0 + node.rect.x, base.1 + node.rect.y);
            let bleed = (node.bleed * s).round();
            let (left, top) = ((abs[i].0 * s).round(), (abs[i].1 * s).round());
            snapped[i] = (
                ((abs[i].0 + node.rect.w) * s).round() - left,
                ((abs[i].1 + node.rect.h) * s).round() - top,
            );
            origin[i] = (left - bleed, top - bleed);
        }
        let mut draws = Vec::new();
        unsafe {
            for i in 0..count {
                if self.visuals[i].is_none() {
                    let visual: IDCompositionVisual3 = dcomp.CreateVisual()?.cast()?;
                    match self.nodes[i].parent {
                        // Nodes are created in paint order; with no reference,
                        // `insertAbove = false` puts each above its siblings.
                        Some(parent) => self.visuals[parent]
                            .as_ref()
                            .expect("parent visual")
                            .AddVisual(&visual, false, None::<&IDCompositionVisual>)?,
                        None => self._target.as_ref().expect("target").SetRoot(&visual)?,
                    }
                    self.visuals[i] = Some(visual);
                }
                let visual = self.visuals[i].as_ref().expect("visual");
                let node = &mut self.nodes[i];
                if node.props {
                    node.props = false;
                    let parent = node.parent.map_or((0., 0.), |p| origin[p]);
                    let offset = (origin[i].0 - parent.0, origin[i].1 - parent.1);
                    self.offsets[i] = offset;
                    visual.SetOffsetX2(offset.0)?;
                    visual.SetOffsetY2(offset.1)?;
                    visual.SetOpacity2(node.opacity)?;
                    visual.SetVisible(node.visible)?;
                }
                if matches!(node.kind, Kind::Group | Kind::Slot(_)) || !shown[i] {
                    continue;
                }
                let bleed = 2. * (node.bleed * s).round();
                let size = (
                    (snapped[i].0 + bleed).max(1.) as u32,
                    (snapped[i].1 + bleed).max(1.) as u32,
                );
                if self.surfaces[i]
                    .as_ref()
                    .is_none_or(|(_, have)| *have != size)
                {
                    let surface = self.g.surface(size.0, size.1)?;
                    visual.SetContent(&surface)?;
                    self.surfaces[i] = Some((surface, size));
                    node.dirty = true;
                }
                if node.dirty {
                    node.dirty = false;
                    draws.push(i);
                }
            }
        }
        for i in draws {
            let (surface, size) = self.surfaces[i].as_ref().expect("surface");
            let node = &self.nodes[i];
            let bleed = (node.bleed * s).round();
            let axis = |px: f32, dips: f32| if dips > 0. { px / dips } else { s };
            let scale = (
                axis(snapped[i].0, node.rect.w),
                axis(snapped[i].1, node.rect.h),
            );
            gfx::draw_surface(surface, *size, scale, bleed, |dc| self.draw(dc, i))?;
        }
        self.start_motions(&dcomp)?;
        unsafe { dcomp.Commit()? };
        Ok(())
    }

    fn start_motions(&mut self, dcomp: &IDCompositionDesktopDevice) -> Result<()> {
        let s = self.scale;
        let now = Instant::now();
        self.motions.retain(|m| !m.applied || m.progress(now) < 1.);
        for motion in self.motions.iter_mut().filter(|m| !m.applied) {
            motion.applied = true;
            if motion.fresh {
                motion.fresh = false;
                motion.start = now;
            }
            let (base, mul) = match motion.prop {
                Prop::Opacity => (0., 1.),
                Prop::OffsetY => (self.offsets[motion.node].1 - motion.to * s, s),
            };
            let value = |p: f32| base + motion.value_at(p) * mul;
            let elapsed = motion.start.elapsed().as_secs_f32().min(motion.seconds);
            let remaining = (motion.seconds - elapsed).max(0.001);
            let start = elapsed / motion.seconds;
            let Some(visual) = &self.visuals[motion.node] else {
                continue;
            };
            unsafe {
                let animation = dcomp.CreateAnimation()?;
                let step = remaining / SEGMENTS as f32;
                for k in 0..SEGMENTS {
                    let (p0, p1) = (
                        start + (1. - start) * k as f32 / SEGMENTS as f32,
                        start + (1. - start) * (k + 1) as f32 / SEGMENTS as f32,
                    );
                    let (v0, v1) = (value(p0), value(p1));
                    animation.AddCubic(f64::from(step * k as f32), v0, (v1 - v0) / step, 0., 0.)?;
                }
                animation.End(f64::from(remaining), value(1.))?;
                match motion.prop {
                    Prop::Opacity => visual.SetOpacity(&animation)?,
                    Prop::OffsetY => visual.SetOffsetY(&animation)?,
                }
            }
        }
        Ok(())
    }

    /// Minimized or hidden: let go of every node surface and the memory the
    /// device kept for them. The thumbnail cache stays, so `frame` redraws
    /// every card complete when the window shows again.
    fn release_surfaces(&mut self) {
        let Some(dcomp) = self.dcomp.clone() else {
            return;
        };
        if self.released {
            return;
        }
        self.released = true;
        for (surface, visual) in self.surfaces.iter_mut().zip(&self.visuals) {
            if surface.take().is_some()
                && let Some(visual) = visual
            {
                let _ = unsafe { visual.SetContent(None::<&IUnknown>) };
            }
        }
        for (_, thumb) in &self.thumbs.cache {
            thumb.bitmap.borrow_mut().take();
        }
        let _ = unsafe { dcomp.Commit() };
        self.g.release_unused();
        unsafe {
            SetTimer(
                Some(self.hwnd),
                TIMER_RELEASE,
                crate::editor::RELEASE_SETTLE_MS,
                None,
            )
        };
    }

    /// Shown again: redraw now, before the compositor shows the window. A
    /// window shown while minimized waits for its restore.
    fn restore_surfaces(&mut self) {
        if self.released && !unsafe { IsIconic(self.hwnd) }.as_bool() {
            self.released = false;
            self.relayout = true;
            self.present();
        }
    }

    /// Draw and commit now, waiting for the compositor (resize).
    fn present(&mut self) {
        self.need = false;
        if let Err(error) = self.frame() {
            eprintln!("history frame failed: {error:?}");
        }
        if let Some(dcomp) = &self.dcomp {
            unsafe {
                let _ = dcomp.WaitForCommitCompletion();
            }
        }
    }

    /// One frame if due; the run loop calls this and clears `woken` first.
    /// Returns whether another frame is due, the accessibility events, and
    /// whether Preferences or an editor (by artifact id) should open.
    pub fn service(&mut self) -> (bool, Vec<Event>, bool, Option<(String, ArtifactKind)>) {
        if self.need {
            self.need = false;
            if let Err(error) = self.frame() {
                eprintln!("history frame failed: {error:?}");
            }
        }
        (
            self.need,
            std::mem::take(&mut self.events),
            std::mem::take(&mut self.open_preferences),
            self.open_editor.take(),
        )
    }

    /// Settings or the system appearance changed: re-theme every surface.
    pub fn retheme(&mut self) {
        let settings = captures_settings::load(&self.settings_file).unwrap_or_default();
        let tokens = appearance::tokens(self.appearance.as_deref(), &settings);
        appearance::title_bar(self.hwnd, &tokens);
        self.t = tokens;
        self.relayout = true;
        self.need = true;
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let s = self.scale;
        let x = (lp.0 & 0xffff) as i16 as f32 / s;
        let y = ((lp.0 >> 16) & 0xffff) as i16 as f32 / s;
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        match msg {
            // No menu bar: suppress lone Alt/F10, not Alt+Space or other chords.
            WM_SYSCOMMAND if wp.0 & 0xfff0 == SC_KEYMENU as usize && lp.0 == 0 => {
                return Some(LRESULT(0));
            }
            WM_SIZE if wp.0 == SIZE_MINIMIZED as usize => self.release_surfaces(),
            WM_SIZE => {
                if lp.0 & 0xffff != 0 && (lp.0 >> 16) & 0xffff != 0 {
                    // A restore redraws what minimizing released.
                    self.released = false;
                    self.relayout = true;
                    self.present();
                }
            }
            // Hidden (by another app): as minimized.
            WM_SHOWWINDOW if wp.0 == 0 => self.release_surfaces(),
            WM_SHOWWINDOW => self.restore_surfaces(),
            WM_TIMER if wp.0 == TIMER_RELEASE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_RELEASE);
                }
                if self.released {
                    self.g.release_unused();
                }
            }
            // Only the run loop clears `woken`.
            WM_APP_WAKE => {}
            WM_APP_DONE => {
                let done: Vec<Done> = self.done.try_iter().collect();
                for done in done {
                    self.finish(done);
                }
            }
            WM_APP_THUMB => self.thumbs_ready(),
            WM_TIMER if wp.0 == TIMER_CONFIRM => self.expire(),
            WM_TIMER if wp.0 == tips::TIP_TIMER => self.tip_due(),
            WM_SETTINGCHANGE => {
                appearance::invalidate_cache();
                self.reduced_motion = appearance::reduced_motion();
                let settings = captures_settings::load(&self.settings_file).unwrap_or_default();
                let tokens = appearance::tokens(self.appearance.as_deref(), &settings);
                if !tokens.same_look(&self.t) {
                    self.retheme();
                }
            }
            WM_KILLFOCUS => {
                self.pressed = None;
                self.drag_press = None;
                return None;
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut track);
                    }
                    self.tracking = true;
                }
                self.set_pointer(Some((x, y)));
                if let Some((serial, press)) = self.drag_press {
                    let mut now = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut now);
                    }
                    if crate::drag::beyond_threshold(press, now) {
                        self.begin_drag(serial);
                    }
                }
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.set_pointer(None);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                unsafe { SetCapture(self.hwnd) };
                self.dismiss_tip();
                let (hit, card) = self.hit(x, y);
                self.pressed = hit.filter(|&t| self.enabled(t));
                // A press on a thumbnail may become a file drag.
                self.drag_press = match self.pressed {
                    Some(Target::Open(serial)) => {
                        let mut press = POINT::default();
                        unsafe {
                            let _ = GetCursorPos(&mut press);
                        }
                        Some((serial, press))
                    }
                    _ => None,
                };
                // A click focuses the button (or the clicked card's open target)
                // without showing the focus ring so Ctrl+C and arrow keys work.
                let focus = self.pressed.or_else(|| {
                    card.filter(|&serial| self.enabled(Target::Open(serial)))
                        .map(Target::Open)
                });
                self.set_focus(focus, false);
            }
            WM_LBUTTONUP => {
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.drag_press = None;
                // Released before the file was ready: no drag, no click.
                if let Some(serial) = self.dragging {
                    self.drag_ready = None;
                    self.end_drag(serial, None);
                }
                let (hit, _) = self.hit(x, y);
                if let Some(pressed) = self.pressed.take()
                    && hit == Some(pressed)
                {
                    self.activate(pressed);
                }
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xffff) as i16 as f32 / 120.;
                // Chromium's 100 px per notch at the default three lines.
                self.scroll_by(-delta * appearance::wheel_lines() * 100. / 3.);
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xffff) as u32 != HTCLIENT {
                    return None;
                }
                let hand = self.hover.is_some_and(|t| self.enabled(t));
                unsafe {
                    SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok());
                }
                return Some(LRESULT(1));
            }
            WM_KEYDOWN => {
                self.dismiss_tip();
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
                let alt = unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
                let vk = VIRTUAL_KEY(wp.0 as u16);
                let page = self.h * 0.875;
                match vk {
                    // Shipping's `cancelOnEscape` while a drag is prepared.
                    VK_ESCAPE if self.dragging.is_some() && self.drag_ready.is_none() => {
                        if let Some(serial) = self.dragging {
                            self.end_drag(serial, None);
                        }
                    }
                    // Escape backs out of an armed Delete, Delete all or
                    // recovery Discard, as the macOS History does.
                    VK_ESCAPE if self.cancel_confirmations() => {}
                    VK_C if ctrl && !alt => {
                        if let Some(serial) = self.focus.and_then(Target::serial) {
                            // A screenshot copies its image, a recording its file.
                            let copy = self
                                .item(serial)
                                .filter(|item| item.entry.kind.is_recording())
                                .map_or(CardAction::Copy, |_| CardAction::CopyFile);
                            self.menu_action(serial, copy);
                        } else {
                            return None;
                        }
                    }
                    VK_TAB => self.focus_step(!shift),
                    VK_SPACE | VK_RETURN => {
                        if let Some(focus) = self.focus {
                            self.set_focus(Some(focus), true);
                            self.activate(focus);
                        }
                    }
                    VK_LEFT if self.grid_step(-1, 0) => {}
                    VK_RIGHT if self.grid_step(1, 0) => {}
                    VK_UP if self.grid_step(0, -1) => {}
                    VK_DOWN if self.grid_step(0, 1) => {}
                    VK_UP => self.scroll_by(-40.),
                    VK_DOWN => self.scroll_by(40.),
                    VK_PRIOR => self.scroll_by(-page),
                    VK_NEXT => self.scroll_by(page),
                    VK_HOME => self.set_scroll(0.),
                    VK_END => self.set_scroll(f32::MAX),
                    _ => return None,
                }
                self.need = true;
            }
            WM_GETMINMAXINFO => {
                let spec = captures_app::app_windows::HISTORY;
                let size = crate::host::window_size(self.hwnd, spec.min_width, spec.min_height);
                let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize = POINT {
                    x: size.0,
                    y: size.1,
                };
                return Some(LRESULT(0));
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

fn post(hwnd: isize, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
    }
}

/// A screenshot's full-size PNG, with its `CF_DIB` when `dib` (off the UI
/// thread).
fn clipboard_image(
    root: &std::path::Path,
    id: &str,
    dib: bool,
) -> std::result::Result<(Vec<u8>, Option<Vec<u8>>), String> {
    let png = captures_history::entry_directory(root, id)
        .and_then(|dir| {
            let fallback = dir.join(captures_history::HISTORY_IMAGE_FILE);
            let path = captures_app::screenshot_media_path(root, id, &fallback);
            Ok(std::fs::read(path)?)
        })
        .map_err(|error| format!("Couldn’t copy the image: {error}"))?;
    if !dib {
        return Ok((png, None));
    }
    let image = image::load_from_memory(&png)
        .map_err(|error| format!("Couldn’t copy the image: {error}"))?
        .into_rgba8();
    Ok((png, Some(crate::editor::dib(&image))))
}

/// Entries with whether their media is missing (I/O, off the UI thread).
fn load(root: &std::path::Path) -> std::result::Result<history_view::Listing, String> {
    history_view::load_listing(root).map_err(|e| e.to_string())
}

struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Shipping `reveal_recording_artifact`: select the file in Explorer.
pub(crate) fn reveal(path: &str) -> std::result::Result<(), String> {
    use windows::Win32::UI::Shell::{ILFree, SHOpenFolderAndSelectItems, SHParseDisplayName};
    if !std::path::Path::new(path).exists() {
        return Err(captures_app::Error::Missing.to_string());
    }
    unsafe {
        let _com = ComGuard(CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok());
        let mut pidl = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(path), None, &mut pidl, 0, None)
            .map_err(|e| e.message())?;
        let result = SHOpenFolderAndSelectItems(pidl, None, 0).map_err(|e| e.message());
        ILFree(Some(pidl));
        result
    }
}

/// The size `src` takes inside `bounds` with `object-fit: contain`.
fn fit(bounds: (u32, u32), src: (u32, u32)) -> (u32, u32) {
    if src.0 == 0 || src.1 == 0 {
        return (0, 0);
    }
    let scale = (bounds.0 as f32 / src.0 as f32).min(bounds.1 as f32 / src.1 as f32);
    (
        ((src.0 as f32 * scale).round() as u32).max(1),
        ((src.1 as f32 * scale).round() as u32).max(1),
    )
}

/// Decode `preview.png` (the screenshot thumbnail or recording poster) at
/// `object-fit: contain` size, grayscale for a missing recording.
fn decode(wic: &IWICImagingFactory, bytes: &[u8], bounds: (u32, u32), gray: bool) -> Result<Thumb> {
    unsafe {
        let stream = wic.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder =
            wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut iw, mut ih) = (0, 0);
        frame.GetSize(&mut iw, &mut ih)?;
        let (w, h) = fit(bounds, (iw, ih));
        if w == 0 {
            return Err(Error::new(E_FAIL, "empty image"));
        }
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
        let converter = wic.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        converter.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
        if gray {
            // `filter: grayscale(1)`: Rec. 709 luma.
            for px in pixels.chunks_exact_mut(4) {
                let y = 0.0722 * f32::from(px[0])
                    + 0.7152 * f32::from(px[1])
                    + 0.2126 * f32::from(px[2]);
                let y = y.round() as u8;
                px[0] = y;
                px[1] = y;
                px[2] = y;
            }
        }
        Ok(Thumb {
            w,
            h,
            pixels,
            bitmap: std::cell::RefCell::new(None),
        })
    }
}

fn thumb_worker(
    root: PathBuf,
    queue: Receiver<ThumbRequest>,
    wanted: Arc<Mutex<HashMap<u32, (u32, u32)>>>,
    results: Sender<ThumbResult>,
    hwnd: isize,
) {
    let _com = ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() });
    // Declared after `_com` so the WIC factory drops before `CoUninitialize`.
    let wic: Option<IWICImagingFactory> =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() };
    for (serial, id, gray, size) in queue {
        let still = wanted.lock().is_ok_and(|w| w.get(&serial) == Some(&size));
        let result = if !still {
            Err(String::new())
        } else {
            match (&wic, captures_history::read_image(&root, &id, true)) {
                (Some(wic), Ok(bytes)) => {
                    decode(wic, &bytes, size, gray).map_err(|e| e.to_string())
                }
                (None, _) => Err("WIC is unavailable".into()),
                (_, Err(error)) => Err(error.to_string()),
            }
        };
        if results.send((serial, size, result)).is_err() {
            return;
        }
        post(hwnd, WM_APP_THUMB);
    }
}

/// A rounded rectangle with only its top corners rounded.
fn rounded_top(factory: &ID2D1Factory1, r: D2D_RECT_F, radius: f32) -> Result<ID2D1PathGeometry1> {
    let point = |x, y| Vector2 { X: x, Y: y };
    unsafe {
        let geometry = factory.CreatePathGeometry()?;
        let sink = geometry.Open()?;
        sink.BeginFigure(point(r.left, r.bottom), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(point(r.left, r.top + radius));
        let arc = |x, y| D2D1_ARC_SEGMENT {
            point: point(x, y),
            size: D2D_SIZE_F {
                width: radius,
                height: radius,
            },
            rotationAngle: 0.,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        };
        sink.AddArc(&arc(r.left + radius, r.top));
        sink.AddLine(point(r.right - radius, r.top));
        sink.AddArc(&arc(r.right, r.top + radius));
        sink.AddLine(point(r.right, r.bottom));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(geometry)
    }
}

fn root_of(options: &Options) -> PathBuf {
    options
        .history_root
        .clone()
        .unwrap_or_else(captures_app::default_history_root)
}

/// Open History, or bring it forward when it is already open.
pub fn open(options: &Options, size: Option<(u32, u32)>) -> Result<()> {
    if let Some(hwnd) = with_history(|h| h.hwnd) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        // Shipping reloads on `capture-history-changed`; reopening refreshes.
        with_history(|h| h.reload());
        return Ok(());
    }
    let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
    let tokens = appearance::tokens(options.appearance.as_deref(), &settings);
    let g = Gfx::shared(&tokens)?;
    unsafe {
        let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?;
        let spec = captures_app::app_windows::HISTORY;
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            w!("CapturesHistory"),
            &HSTRING::from(spec.title),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            spec.width as i32,
            spec.height as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let (w, h) = size.map_or((spec.width, spec.height), |(w, h)| (w as f32, h as f32));
        let (ww, wh) = crate::host::window_size(hwnd, w, h);
        crate::host::center(hwnd, ww, wh);
        let mut history = History::new(hwnd, g, options, tokens, root_of(options))?;
        history.scale = GetDpiForWindow(hwnd) as f32 / 96.;
        history.reduced_motion = appearance::reduced_motion();
        let dcomp = history.g.dcomp.clone().ok_or_else(Error::empty)?;
        history._target = Some(dcomp.CreateTargetForHwnd(hwnd, true)?);
        history.dcomp = Some(dcomp);
        appearance::title_bar(hwnd, &history.t);
        // The last listing shows at once; the reload then corrects it.
        if let Some(entries) = history_view::cached_listing(&history.root) {
            history.set_entries(entries);
        }
        history.reload();
        HISTORY.with(|h| *h.borrow_mut() = Some(history));
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    Ok(())
}

pub fn register(instance: HINSTANCE) -> Result<()> {
    unsafe {
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("CapturesHistory"),
            ..Default::default()
        };
        RegisterClassW(&class);
    }
    Ok(())
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows::Win32::UI::Accessibility::{UiaReturnRawElementProvider, UiaRootObjectId};
    unsafe {
        match msg {
            WM_GETOBJECT => {
                if lp.0 as i32 == UiaRootObjectId {
                    return UiaReturnRawElementProvider(
                        hwnd,
                        wp,
                        lp,
                        &crate::history_uia::node(crate::history_uia::Id::Root),
                    );
                }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_DESTROY => {
                let _ = UiaReturnRawElementProvider(hwnd, WPARAM(0), LPARAM(0), None);
                HISTORY.with(|h| {
                    if let Ok(mut h) = h.try_borrow_mut()
                        && let Some(history) = h.take()
                        && !history.loading
                    {
                        // Deletes since the last load show on the next open.
                        let listing = history.items.iter();
                        history_view::remember_listing(
                            &history.root,
                            listing.map(|i| (i.entry.clone(), i.card.missing)).collect(),
                        );
                    }
                });
                if !crate::host::exists()
                    && !crate::editor::exists()
                    && !crate::recording::exists()
                    && !crate::setup::exists()
                    && !crate::feedback::exists()
                    && !crate::live::resident()
                {
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let _ = windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            // The OLE drag loop dispatches this window's messages, so it runs
            // without the borrow. History keeps the capture whatever the
            // drop did (shipping retains History entries for every outcome).
            WM_APP_DRAG => {
                let ready = with_history(|h| h.drag_ready.take().zip(h.dragging)).flatten();
                if let Some((payload, serial)) = ready {
                    let error = if crate::drag::button_down() {
                        crate::drag::run(&payload)
                            .err()
                            .map(|e| e.message().to_string())
                    } else {
                        None
                    };
                    with_history(|h| h.end_drag(serial, error));
                }
                return LRESULT(0);
            }
            // The native popup menu runs its own loop, outside the borrow.
            WM_CONTEXTMENU => {
                if let Some(Some((serial, commands, (delete_label, delete_enabled), point))) =
                    with_history(|h| h.context_menu(lp))
                    && let Ok(menu) = CreatePopupMenu()
                {
                    for (i, (action, enabled)) in commands.iter().enumerate() {
                        let flags = if *enabled {
                            MF_STRING
                        } else {
                            MF_STRING | MF_GRAYED
                        };
                        let _ = AppendMenuW(menu, flags, i + 1, &HSTRING::from(action.label()));
                    }
                    if !commands.is_empty() {
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                    }
                    let delete_id = commands.len() + 1;
                    let delete_flags = if delete_enabled {
                        MF_STRING
                    } else {
                        MF_STRING | MF_GRAYED
                    };
                    let _ =
                        AppendMenuW(menu, delete_flags, delete_id, &HSTRING::from(delete_label));
                    let chosen = TrackPopupMenuEx(
                        menu,
                        (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                        point.x,
                        point.y,
                        hwnd,
                        None,
                    );
                    let _ = DestroyMenu(menu);
                    let chosen_id = chosen.0 as usize;
                    if chosen_id == delete_id {
                        with_history(|h| {
                            if h.dragging != Some(serial)
                                && !h.deleting_all
                                && h.item(serial).is_some_and(|item| item.busy.is_none())
                            {
                                h.delete_step(serial);
                                h.need = true;
                            }
                        });
                    } else if let Some(&(action, _)) =
                        chosen_id.checked_sub(1).and_then(|i| commands.get(i))
                    {
                        with_history(|h| h.menu_action(serial, action));
                    }
                }
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xffff) as f32;
                with_history(|h| {
                    h.scale = dpi / 96.;
                    h.relayout = true;
                    h.need = true;
                });
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return LRESULT(0);
            }
            _ => {}
        }
        if let Some(Some(result)) = with_history(|h| h.handle(msg, wp, lp)) {
            return result;
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// `--screenshot --scene history`: load, decode the visible thumbnails and
/// paint one frame without a window.
pub fn render_offscreen(
    options: &Options,
    g: Gfx,
    tokens: Tokens,
    (w, h): (f32, f32),
) -> Result<History> {
    let root = root_of(options);
    let mut history = History::new(HWND::default(), g, options, tokens, root.clone())?;
    match load(&root) {
        Ok(entries) => history.set_entries(entries),
        Err(error) => {
            history.loading = false;
            history.error = Some(history_view::load_error(&error));
        }
    }
    // `--select recovery` adds two interrupted recordings (one armed to
    // discard) and an unreadable bundle; otherwise the real drafts.
    let drafts = if options.select.as_deref() == Some("recovery") {
        use captures_recording::RecordingKind;
        let draft = |id: &str, kind, created, ms, ok: bool| RecoveryDraft {
            session_id: id.into(),
            status: if ok { "recoverable" } else { "unavailable" },
            kind,
            created_at_ms: created,
            completed_duration_ms: ms,
            identity: ok.then(|| id.into()),
            reason: (!ok).then(|| "Recording manifest is unreadable".into()),
            last_error: (id == "a").then(|| "Error: the display went to sleep.".into()),
        };
        Ok(vec![
            draft(
                "a",
                Some(RecordingKind::Video),
                Some(1_790_434_245_000),
                83_000,
                true,
            ),
            draft(
                "b",
                Some(RecordingKind::Gif),
                Some(1_790_430_000_000),
                12_400,
                true,
            ),
            draft("c", None, None, 0, false),
        ])
    } else {
        RecordingRecovery::new(root.clone(), crate::recording::toolchain()).list()
    };
    match drafts {
        Ok(drafts) => history.set_drafts(drafts),
        Err(error) => history.recovery_error = Some(error),
    }
    if options.select.as_deref() == Some("recovery") {
        history.discard_armed = history.drafts.get(1).map(|d| d.serial);
        // A failed Recover reports under its own row, replacing its warning.
        history.recovery_error_row = history.drafts.first().map(|d| d.serial);
        history.recovery_error = Some("No playable segments could be recovered".into());
    }
    history.layout(w, h)?;
    history.relayout = false;
    history.place_fixed();
    // `--select tip-open|tip-delete|tip-delete-armed|tip-restore`: the
    // first card's tooltip at rest.
    if let Some(name) = options
        .select
        .as_deref()
        .and_then(|s| s.strip_prefix("tip-"))
        && let Some(&i) = history.shown.first()
    {
        let serial = history.items[i].serial;
        let restore = history.items[i]
            .card
            .actions
            .iter()
            .position(|&a| a == CardAction::Restore);
        let tip = match name {
            "open" => Some(Target::Open(serial)),
            "delete" => Some(Target::Delete(serial)),
            "delete-armed" => {
                history.items[i].confirm = Some(Instant::now() + Duration::from_secs(4));
                Some(Target::Delete(serial))
            }
            "restore" => restore.map(|a| Target::Action(serial, a)),
            _ => None,
        };
        if let Some(tip) = tip {
            history.settle_tip(tip);
        }
    }
    let wic: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
    let size = history.thumb_size(1.);
    let bound: Vec<(u32, String, bool)> = history
        .slots
        .iter()
        .filter_map(|slot| slot.serial)
        .filter_map(|serial| {
            let item = history.item(serial)?;
            Some((serial, item.entry.id.clone(), item.card.missing))
        })
        .collect();
    for (serial, id, gray) in bound {
        match captures_history::read_image(&root, &id, true)
            .map_err(|e| Error::new(E_FAIL, e.to_string()))
            .and_then(|bytes| decode(&wic, &bytes, size, gray))
        {
            Ok(thumb) => history.thumbs.cache.push_back((serial, thumb)),
            Err(error) => eprintln!("thumbnail failed: {error}"),
        }
    }
    Ok(history)
}
