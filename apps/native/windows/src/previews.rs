//! Floating mini previews (`?view=thumbnail`): each saved screenshot or
//! recording joins one topmost, non-activating stack window in the
//! configured corner of the display under the pointer. Cards follow
//! `styles/mini-preview.css`: the cover image with its size chip and the
//! clipboard confirmation, and on hover a blurred, dimmed image under Close
//! and Delete, Edit, and Copy and Save file (Show in Folder once saved). A
//! recording's card, like GTK's, has no Copy and saves its video; Edit opens
//! or focuses its recording editor. A
//! failed action shows `.thumbnail-message`. Membership, geometry and copy
//! come from `captures_app::preview` and `preview_chrome`.
//!
//! UI Automation lists each card as shipping's `<article>` with its buttons
//! (Invoke), size line and clipboard status, then Clear all previews
//! ([`Stack::uia_items`] through `panel_uia`). Buttons are exposed whether or
//! not the card is hovered, as they are in shipping's DOM.
//!
//! Cards rise in with shipping's `thumbnail-arrive`; Close streaks a card
//! out, Delete dissolves it into dust from the trash control and Clear all
//! streaks every card out bottom first, each holding its slot
//! (`preview_motion::StackExits`) while older cards settle into the hole, as
//! on GTK. Arriving cards rise out of shipping's 3 px blur (`blurred`);
//! a closing card's image stretches under the streak's stepped horizontal
//! blur, and Clear all keeps each card's own look. Clear all and Minimize
//! enter, dissolve and leave with the shared `StackToolbar` motions, and
//! Minimize grows into "Collapse" while hovered or focused.
//!
//! Dragging an expanded card's image drags its file out (`crate::drag`);
//! its slot keeps the Preferences drag style's imprint (Dock gap, Frosted
//! imprint or Quiet well, `preview_drag_style::DragOut`). An accepted drop
//! elsewhere fades the imprint and closes its slot before the card leaves,
//! and a drop back on the stack moves the card to the slot under the
//! pointer (`Stack::land_drag_out`). A
//! mostly vertical press instead carries the card up or down the stack to
//! reorder it (`preview_drag_style::Reorder`).
//!
//! Close, Delete, Edit and Clear all show shipping's preview tooltips on the
//! host's shared `tooltip::Fade`.
//!
//! Clicks never activate the window (shipping's `focusable(false)`), but
//! assistive tech can focus a button over UI Automation; Tab walks the
//! buttons, Enter and Space press one and Escape collapses the stack (GTK).
//!
//! A new card holds shipping's accent capture highlight for 1 s, then fades
//! it (`thumbnail-capture-highlight`).
//!
//! While an editor shows a card's capture, its Edit control is shipping's
//! "In editor" pill with the accent card ring
//! (`preview_chrome::EditorPresence`, read from `editor::ids` and
//! `recording::ids` whenever an editor reports a change); once the
//! editor closes the pill shrinks back and the Edit icon lingers for 3 s.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use captures_app::motion::{Animation, Motion, Pose, Transition, Tween};
use captures_app::preview::{self, CollapsedCardPose, PreviewStack};
use captures_app::preview_chrome::{self, CardHoverLock, EditorPhase, EditorPresence};
use captures_app::preview_drag_style::{
    self as drag_style, CardPose, DragEnd, DragOut, DragStyle, PressIntent, Reorder,
};
use captures_app::preview_motion::{
    self, DragSway, DustParticle, ExitKind, StackExits, StackFan, StackToolbar, ToolbarCause,
};
use captures_history::HistoryEntry;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ValidateRect,
};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{UiaReturnRawElementProvider, UiaRootObjectId};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VIRTUAL_KEY, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::Matrix3x2;

use crate::gfx::{self, Gfx, rect};
use crate::panel_uia::{self, Item, Role};
use crate::tokens::{Shadow, Tokens};
use crate::tooltip::Fade as Tip;
use captures_app::tray_notice::LogicalRect;

/// Not exported by the `windows` crate's `WindowsAndMessaging`.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Polls the pointer while empty areas let clicks through.
const POLL_TIMER: usize = 8;
/// Ends the cards' "In editor" leave and linger when due, and retries a
/// clipboard check the resident app could not answer. Editors report what
/// they show ([`sync_presence`]) and the clipboard its changes
/// (`WM_CLIPBOARDUPDATE`), so nothing polls while cards rest.
const PRESENCE_TIMER: usize = 9;
/// How soon a check the stack or the resident app was too busy for retries.
const CLIPBOARD_RETRY_MS: u32 = 250;
/// Posted by [`sync_presence`].
const WM_APP_PRESENCE: u32 = WM_APP + 34;
/// Posted when a worker finished a Save or Delete.
const WM_APP_PREVIEW_DONE: u32 = WM_APP + 31;
/// A card's file is ready: run the drag loop outside the borrow.
const WM_APP_PREVIEW_DRAG: u32 = WM_APP + 32;
/// [`FrameClock`]: the display refreshed; advance the stack's motion.
const WM_APP_PREVIEW_FRAME: u32 = WM_APP + 33;

type Rect = D2D_RECT_F;

/// The card width inside the stack window's side padding.
const CARD_W: f32 = (preview::THUMBNAIL_WIDTH - 2. * preview::THUMBNAIL_PADDING) as f32;
const CARD_H: f32 = preview::THUMBNAIL_CARD_HEIGHT as f32;
const PAD: f32 = preview::THUMBNAIL_PADDING as f32;
const GUTTER: f32 = preview::THUMBNAIL_CONTROL_GUTTER as f32;
/// `.icon-button` and `.thumbnail-stack-control`.
const CONTROL: f32 = 28.;
/// `.thumbnail-main-actions button`.
const ACTION_W: f32 = 140.;
const ACTION_H: f32 = 32.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Close(usize),
    Delete(usize),
    Edit(usize),
    Copy(usize),
    /// Save file, or Show in Folder once the card has a saved path.
    Save(usize),
    Card(usize),
    ClearAll,
    /// `.thumbnail-stack-minimize`: collapse into the pile.
    Minimize,
    /// `.thumbnail-collapsed-hit-target`: the pile's one button, which
    /// expands it.
    Expand,
    /// `.thumbnail-overflow-cue-older` / `-newer`: the chevrons at the
    /// window's top and bottom edge of a stack taller than its window.
    CueUp,
    CueDown,
}

impl Hit {
    fn card(self) -> Option<usize> {
        match self {
            Self::Close(i)
            | Self::Delete(i)
            | Self::Edit(i)
            | Self::Copy(i)
            | Self::Save(i)
            | Self::Card(i) => Some(i),
            Self::ClearAll | Self::Minimize | Self::Expand | Self::CueUp | Self::CueDown => None,
        }
    }

    fn map_card(self, map: impl FnOnce(usize) -> Option<usize>) -> Option<Self> {
        Some(match self {
            Self::Close(i) => Self::Close(map(i)?),
            Self::Delete(i) => Self::Delete(map(i)?),
            Self::Edit(i) => Self::Edit(map(i)?),
            Self::Copy(i) => Self::Copy(map(i)?),
            Self::Save(i) => Self::Save(map(i)?),
            Self::Card(i) => Self::Card(map(i)?),
            other => other,
        })
    }
}

pub struct Card {
    pub entry: HistoryEntry,
    image: Option<ID2D1Bitmap1>,
    /// This card's image is what the clipboard holds (`clipboardCurrent`).
    pub clipboard: bool,
    /// The last auto-copy or manual Copy of this card failed ("Clipboard unavailable").
    pub copy_failed: bool,
    /// A Save or Delete is running.
    busy: bool,
    /// Save finished: the primary action reads Saved until the pointer leaves.
    saved: bool,
    /// The last action's failure (shipping `.thumbnail-message`), cleared
    /// when the next action starts.
    error: Option<String>,
    /// Whether an editor shows this capture, and how its Edit control and
    /// ring follow (`.thumbnail-editor-active`, `-leaving`, `-lingering`).
    presence: EditorPresence,
}

impl Card {
    /// A recording's card offers no Copy, opens the recording editor, and saves
    /// the video (GTK).
    fn recording(&self) -> bool {
        self.entry.kind.is_recording()
    }
}

/// The stack's state and drawing, independent of its window so the
/// offscreen renderer can paint it.
pub struct Stack {
    pub cards: Vec<Card>,
    pub stack: PreviewStack,
    pub top: bool,
    pub right: bool,
    /// Window height in DIPs; the content scrolls to keep the newest card
    /// and the controls in view when it is taller.
    pub height: f32,
    /// Where the collapsed pile's frame starts in the window (DIPs), as
    /// placed: inside an expanded list's frame, the pile flies to and from
    /// the spot its own window takes, which a carried or screen-clamped
    /// stack moves off the list's anchored edge. `None` (offscreen
    /// fixtures) keeps the pile on that edge.
    pub pile_y: Option<f32>,
    pub hovered: Option<usize>,
    /// Holds card hover off after a Close or Delete settles older cards
    /// under the resting pointer, until it really moves or leaves.
    hover_lock: CardHoverLock,
    pub hot: Option<Hit>,
    pub pressed: Option<Hit>,
    /// The pointer is over the collapsed pile, which fans it.
    pub pile_hovered: bool,
    /// Shipping's `preview_stack_fly` and `preview_stack_fan` tweens; `None`
    /// (offscreen fixtures) lands every change at once.
    pub motion: Option<(Tween, Tween)>,
    pub reduced: bool,
    /// Collapse progress when the latest fly began, and when (ms).
    fly: (f64, f64),
    fan: StackFan,
    /// Shipping's card arrive and exit animations; `None` (offscreen
    /// fixtures) adds and removes cards at once.
    pub card_motion: Option<CardMotion>,
    /// Arrival start per card id.
    arrivals: HashMap<String, f64>,
    /// When each card's capture highlight began, by card id.
    highlights: HashMap<String, f64>,
    /// Each card's hover look easing in or out, by card id.
    hover_fades: HashMap<String, HoverFade>,
    /// `cards` is the display list: live cards plus exiting ones, which keep
    /// their slot here until their exit ends. `stack` holds only live ones.
    exits: StackExits,
    /// A Delete's dust chips, by card id.
    dust: HashMap<String, Dust>,
    /// How far an expanded stack taller than its window is scrolled away
    /// from its newest card (0 keeps the newest in view, as shipping's
    /// `scrollThumbnailStackToNewest`), in DIPs.
    scroll: f32,
    /// A cue's eased scroll: where it started and when (ms).
    scroll_from: Option<(f32, f64)>,
    /// When each overflow cue appeared (`thumbnail-overflow-cue-in`).
    cues_shown: (Option<f64>, Option<f64>),
    /// The pile's shared gravity: -1 peeks down at the top of the work
    /// area, 1 peeks up at the bottom, between them for a carried pile.
    pub gravity: f64,
    /// The carried pile's rear-card lean (`DragSway`), while it is carried
    /// and until it settles after.
    pub sway: Option<DragSway>,
    /// The card corner tooltips (Close, Delete, Edit: 120 ms `ease`) and the
    /// toolbar's Clear all tooltip (`--dur-1` `--ease-out`).
    pub tips: [Tip<Hit>; 2],
    /// The control with keyboard focus (`:focus-visible`), while the window
    /// has it.
    pub focus: Option<Hit>,
    /// Clear all and Minimize: shown or not, and the motion they enter or
    /// leave with.
    toolbar: StackToolbar,
    /// The tokens the toolbar's motions, Minimize's morph and the editor
    /// control's eases resolve against; `None` (offscreen fixtures) lands
    /// them at once.
    pub motion_tokens: Option<Tokens>,
    /// Minimize growing into "Collapse" while hovered or focused.
    minimize: Morph,
    /// The card whose Edit just opened its editor: its pill reads "In
    /// editor" until the pointer and focus leave it
    /// (`data-editor-just-opened`).
    just_opened: Option<String>,
    /// The "In editor" pill's width, as wide as its wider label
    /// (`preview_chrome::editor_pill_width`).
    pub pill_width: f32,
    /// Cards whose file is dragged out, or whose drag's end still plays:
    /// each keeps its slot under its drag style's pose until it finishes.
    imprints: Vec<Imprint>,
    /// A card carried up or down the stack to reorder it.
    carried: Option<Carried>,
}

/// One card's file drag out of the stack (`DragOut`), from its start until
/// its end has played.
struct Imprint {
    id: String,
    drag: DragOut,
    /// The slot under the pointer when the drag began over the stack: the
    /// one the file departs from while `drag` is departing.
    departure: Option<usize>,
    /// The frosted media's Gaussian, made once per drag (again only if the
    /// surface hands out another device context) and cached by Direct2D
    /// while its radius holds: the context it belongs to, and the effect
    /// (`None` where it is missing, as under Wine).
    blur: FrostCache,
    /// The radius last set on `blur`, in image pixels.
    blur_set: Cell<f32>,
}

type FrostCache = RefCell<Option<(usize, Option<ID2D1Effect>)>>;

impl Imprint {
    /// Still moving: easing into its style, or playing its end (finished
    /// ends wait for [`Stack::prune_imprints`]).
    fn running(&self, now: f64) -> bool {
        self.drag.ended().is_some() || self.drag.moving(now)
    }
}

/// A card carried up or down the stack (`Reorder`) and its last frame.
struct Carried {
    id: String,
    reorder: Reorder,
    /// Each card's y offset from its slot, by display index.
    offsets: Vec<f64>,
    lift: f64,
}

/// How a file drag that ended (with `outcome`, or `None` for an error or a
/// drag let go before it began) plays out: only a drop another app accepted
/// takes the card away; everything else brings it back.
fn drag_end(outcome: Option<preview::PreviewDragOutcome>) -> DragEnd {
    match outcome {
        Some(preview::PreviewDragOutcome::Dismiss) => DragEnd::Dropped,
        Some(preview::PreviewDragOutcome::Reject | preview::PreviewDragOutcome::Retain) | None => {
            DragEnd::Returned
        }
    }
}

/// A card's hover look easing toward `on` since `at`, from where each
/// channel was then: the image filter (`0.18s ease`), its zoom (`0.22s
/// ease`), the controls (`0.16s ease`) and the size chip's fade (`0.15s
/// ease`), as shipping's `.thumbnail-card:hover` transitions.
#[derive(Clone, Copy, Debug, PartialEq)]
struct HoverFade {
    on: bool,
    at: f64,
    from: [f32; 4],
}

const HOVER_MS: [f64; 4] = [180., 220., 160., 150.];

impl HoverFade {
    fn values(&self, now: f64) -> [f32; 4] {
        let ease = captures_app::motion::CubicBezier::new(0.25, 0.1, 0.25, 1.)
            .unwrap_or(captures_app::motion::CubicBezier::LINEAR);
        let target = f32::from(u8::from(self.on));
        std::array::from_fn(|i| {
            let p = ease.ease(((now - self.at) / HOVER_MS[i]).clamp(0., 1.)) as f32;
            self.from[i] + (target - self.from[i]) * p
        })
    }

    fn running(&self, now: f64) -> bool {
        now - self.at < HOVER_MS[1]
    }
}

/// Minimize's "Collapse" morph easing toward `open` since `at`, from where
/// it was then: its width (`--thumbnail-minimize-morph`, 240 ms) and the
/// icon-to-label swap (`--thumbnail-minimize-swap`, 180 ms), both
/// `--ease-out`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Morph {
    open: bool,
    at: f64,
    from: [f32; 2],
}

const MORPH_MS: [f64; 2] = [240., 180.];

/// The Edit control growing into or out of the "In editor" pill:
/// `max-width 0.28s var(--editor-control-ease)`.
const EDITOR_GROW_MS: f64 = 280.;
const EDITOR_EASE: [f64; 4] = [0.2, 0.8, 0.2, 1.];

impl Morph {
    fn values(&self, now: f64, ease: captures_app::motion::CubicBezier) -> [f32; 2] {
        let target = f32::from(u8::from(self.open));
        std::array::from_fn(|i| {
            let p = ease.ease(((now - self.at) / MORPH_MS[i]).clamp(0., 1.)) as f32;
            self.from[i] + (target - self.from[i]) * p
        })
    }

    fn running(&self, now: f64) -> bool {
        now - self.at < MORPH_MS[0]
    }
}

/// A dissolving card's chips: how each moves, and their filtered pixels,
/// rendered on the first frame that paints them.
struct Dust {
    particles: Vec<DustParticle>,
    /// The blurred chips' atlas and the card as it looked (controls
    /// included), which they are pieces of.
    chips: OnceCell<Option<(ID2D1Bitmap1, ID2D1Bitmap1)>>,
    /// Delete was hovered when clicked, so the button keeps its signal fill in
    /// the snapshot instead of flashing dark glass on frame 0.
    hot_delete: bool,
}

/// Transparent fringe around each chip for its blur, and the gap between
/// neighbouring chips' fringes in the atlas (macOS `DustTextures`).
const DUST_CHIP_PAD: f32 = 8.;
const DUST_CHIP_GUTTER: f32 = 16.;
/// `.thumbnail-dust { filter: blur(2px) }`.
const DUST_CHIP_BLUR: f32 = 2.;

/// `THUMBNAIL_STACK_SCROLL_DURATION_MS`: a cue's one-slot ease-out scroll.
const SCROLL_MS: f64 = 380.;
/// Chromium's wheel step: 100 DIPs per notch.
const WHEEL_STEP: f32 = 100.;
/// `.thumbnail-overflow-cue`: 46 × 22, 6 DIPs from the window edge.
const CUE_W: f32 = 46.;
const CUE_H: f32 = 22.;
const CUE_INSET: f32 = 6.;
/// `thumbnail-overflow-cue-in`: `var(--dur-3) var(--ease-out)`.
const CUE_IN_MS: f64 = 200.;

/// `thumbnail-arrive`, the Close exit (`thumbnail-dismiss`) and the Delete
/// fallback for a card without an image.
#[derive(Clone, Copy)]
pub struct CardMotion {
    arrive: Animation,
    dismiss: Animation,
    /// `thumbnail-dismiss-streak` on a closing card's image.
    streak: Animation,
    fallback: Animation,
    /// `thumbnail-capture-highlight`: the accent outline a new card holds for
    /// 1 s, then fades over 3.5 s.
    highlight: Animation,
}

impl CardMotion {
    pub fn resolve(tokens: &Tokens) -> Option<Self> {
        Some(Self {
            arrive: Motion::PreviewCardArrive.resolve(tokens)?,
            dismiss: Motion::PreviewDismiss.resolve(tokens)?,
            streak: Motion::PreviewDismissStreak.resolve(tokens)?,
            fallback: Motion::PreviewDeleteFallback.resolve(tokens)?,
            highlight: Motion::PreviewCaptureHighlight.resolve(tokens)?,
        })
    }
}

/// Opacities of a card's parts while it dissolves (all 1 otherwise): its
/// shadow and outline, its surface and image, and its chips and controls.
#[derive(Clone, Copy)]
struct Fade {
    frame: f32,
    source: f32,
    chrome: f32,
}

impl Fade {
    const NONE: Self = Self {
        frame: 1.,
        source: 1.,
        chrome: 1.,
    };
}

/// Paint `draw` at `opacity`: nothing when invisible, through a layer when
/// translucent.
pub(crate) fn faded(
    dc: &ID2D1DeviceContext,
    opacity: f32,
    draw: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if opacity <= 0. {
        return Ok(());
    }
    if opacity >= 1. {
        return draw();
    }
    unsafe {
        dc.PushLayer(
            &D2D1_LAYER_PARAMETERS1 {
                contentBounds: rect(-1e6, -1e6, 1e6, 1e6),
                opacity,
                maskTransform: Matrix3x2::identity(),
                ..Default::default()
            },
            None::<&ID2D1Layer>,
        );
    }
    let result = draw();
    unsafe { dc.PopLayer() };
    result
}

/// Paint `draw` through CSS `filter: blur(radius)`: a Gaussian of standard
/// deviation `radius`, scaled with the current transform as the filter is
/// with its element. It records on a context of our own, since the window's
/// is mid-draw with clips pushed. Without the effect (Wine) it draws sharp.
fn blurred(
    dc: &ID2D1DeviceContext,
    radius: f32,
    draw: impl Fn(&ID2D1DeviceContext) -> Result<()>,
) -> Result<()> {
    if radius < 0.05 {
        return draw(dc);
    }
    let mut transform = Matrix3x2::identity();
    unsafe { dc.GetTransform(&mut transform) };
    let image = || -> Result<ID2D1Image> {
        unsafe {
            let scratch = gfx::scratch_context(dc)?;
            let ctx = scratch.dc();
            let (mut dpi_x, mut dpi_y) = (96., 96.);
            dc.GetDpi(&mut dpi_x, &mut dpi_y);
            ctx.SetDpi(dpi_x, dpi_y);
            let list = ctx.CreateCommandList()?;
            ctx.SetTarget(&list);
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            ctx.BeginDraw();
            ctx.SetTransform(&transform);
            let drawn = draw(ctx);
            let ended = ctx.EndDraw(None, None);
            ctx.SetTarget(None);
            drawn?;
            ended?;
            list.Close()?;
            let effect = dc.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            effect.SetInput(0, &list, true);
            let deviation = radius * transform.M11.hypot(transform.M12);
            effect.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &deviation.to_le_bytes(),
            )?;
            effect.GetOutput()
        }
    };
    match image() {
        Ok(image) => unsafe {
            dc.SetTransform(&Matrix3x2::identity());
            dc.DrawImage(
                &image,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            dc.SetTransform(&transform);
            Ok(())
        },
        Err(_) => draw(dc),
    }
}

/// Milliseconds on a monotonic clock shared by every preview motion.
fn now_ms() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
        * 1000.
}

fn lerp(from: f64, to: f64, t: f64) -> f64 {
    from + (to - from) * t
}

/// A rear card between its rest and fanned poses.
fn mix(rest: CollapsedCardPose, fan: CollapsedCardPose, t: f64) -> CollapsedCardPose {
    CollapsedCardPose {
        dx: lerp(rest.dx, fan.dx, t),
        dy: lerp(rest.dy, fan.dy, t),
        rotation_deg: lerp(rest.rotation_deg, fan.rotation_deg, t),
        scale_x: lerp(rest.scale_x, fan.scale_x, t),
        scale_y: lerp(rest.scale_y, fan.scale_y, t),
        ..rest
    }
}

impl Stack {
    pub fn new(placement: captures_settings::MiniPreviewPlacement) -> Self {
        Self {
            cards: Vec::new(),
            stack: PreviewStack::default(),
            top: placement.is_top(),
            right: placement.is_right(),
            height: 0.,
            pile_y: None,
            hovered: None,
            hover_lock: CardHoverLock::default(),
            hot: None,
            pressed: None,
            pile_hovered: false,
            motion: None,
            reduced: false,
            fly: (0., 0.),
            fan: StackFan::default(),
            card_motion: None,
            arrivals: HashMap::new(),
            highlights: HashMap::new(),
            hover_fades: HashMap::new(),
            exits: StackExits::default(),
            dust: HashMap::new(),
            scroll: 0.,
            scroll_from: None,
            cues_shown: (None, None),
            gravity: if placement.is_top() { -1. } else { 1. },
            sway: None,
            tips: [
                Tip::timed(Transition::PreviewIconTooltip),
                Tip::timed(Transition::PreviewStackTooltip),
            ],
            focus: None,
            toolbar: StackToolbar::default(),
            motion_tokens: None,
            minimize: Morph::default(),
            just_opened: None,
            pill_width: preview_chrome::EDITOR_PILL_MAX_WIDTH as f32,
            imprints: Vec::new(),
            carried: None,
        }
    }

    // ---- file drags out and reorders ----

    fn imprint(&self, index: usize) -> Option<&Imprint> {
        let id = &self.cards.get(index)?.entry.id;
        self.imprints.iter().find(|imprint| &imprint.id == id)
    }

    /// The dragged card's pose now, or `None` for a card at rest.
    fn drag_pose(&self, index: usize, now: f64) -> Option<CardPose> {
        self.imprint(index).map(|imprint| imprint.drag.pose(now))
    }

    /// The card's file drag began: its slot eases into `style`'s imprint.
    /// The card takes no hover until its drag has ended and played out.
    pub fn begin_drag_out(&mut self, id: &str, style: DragStyle, now: f64) {
        self.imprints.retain(|imprint| imprint.id != id);
        self.imprints.push(Imprint {
            id: id.to_owned(),
            drag: DragOut::new(style, now, self.reduced),
            departure: None,
            blur: RefCell::new(None),
            blur_set: Cell::new(-1.),
        });
        if self
            .hovered
            .and_then(|i| self.cards.get(i))
            .is_some_and(|c| c.entry.id == id)
        {
            self.hovered = None;
        }
        self.hot = None;
        self.pressed = None;
    }

    /// Mark whether `id`'s file drag started with the pointer still over the
    /// stack, at window y `y` (DIPs), so initial drop-target enter/over
    /// events keep playing the style until the pointer leaves, or aims at a
    /// slot other than the one under it now: the card's own, or the one a
    /// reorder that escaped into this drag had carried it to.
    pub fn set_drag_out_departing(&mut self, id: &str, y: Option<f32>) {
        let (count, offset, top) = (self.cards.len(), self.offset(), self.top);
        if let Some(imprint) = self.imprints.iter_mut().find(|imprint| imprint.id == id) {
            imprint.departure =
                y.map(|y| drag_style::drop_index(count, f64::from(y - offset), top));
            imprint.drag.set_departing(y.is_some());
        }
    }

    /// The card's file drag ended: play `end` from the pose it has now.
    pub fn end_drag_out(&mut self, id: &str, end: DragEnd, now: f64) {
        if let Some(imprint) = self.imprints.iter_mut().find(|imprint| imprint.id == id) {
            imprint.drag.end(end, now);
        }
        // A slot it opened while hovering the stack closes again.
        if let Some(carried) = self.carried.as_mut().filter(|c| c.id == id) {
            carried.reorder.cancel(now);
        }
    }

    /// The card's file is over the stack at window y `y` (DIPs), or left it
    /// (`None`): the card eases back into view and the cards it would pass
    /// open the slot under the pointer (`Reorder::hovering`), or it eases
    /// back into its imprint and the stack closes up again. True when the
    /// look changes.
    pub fn hover_drag_out(&mut self, id: &str, y: Option<f32>, now: f64) -> bool {
        let count = self.cards.len();
        let from = self.cards.iter().position(|c| c.entry.id == id);
        let (offset, top) = (self.offset(), self.top);
        let Some(imprint) = self
            .imprints
            .iter_mut()
            .find(|imprint| imprint.id == id && imprint.drag.ended().is_none())
        else {
            return false;
        };
        // Still leaving, the file aims from the slot it departs from.
        let departure = imprint.departure.filter(|_| imprint.drag.departing());
        let current = departure
            .or_else(|| {
                self.carried
                    .as_ref()
                    .filter(|c| c.id == id && c.reorder.is_hovering())
                    .map(|c| c.reorder.to())
            })
            .or(from);
        let aimed = y
            .zip(current)
            .map(|(y, cur)| drag_style::hover_drop_index(count, cur, f64::from(y - offset), top));
        // Aiming at another slot is the file coming back, not still leaving:
        // open that slot now instead of after leaving the window.
        if departure.is_some() && aimed.is_some() && aimed != departure {
            imprint.drag.set_departing(false);
        }
        let was_hovering = imprint.drag.is_hovering();
        let hovering = imprint.drag.hover(y.is_some(), now);
        if !hovering && !was_hovering {
            return false;
        }
        let Some(from) = from else {
            return true;
        };
        let to = aimed.filter(|_| hovering).unwrap_or(from);
        let settled = !self.collapsed() && self.exits.is_empty() && count == self.stack.ids().len();
        if let Some(carried) = self.carried.as_mut().filter(|c| c.id == id) {
            if carried.reorder.is_hovering() {
                carried.reorder.aim(to);
            } else if settled && to != from {
                // Take over a cancelled direct carry still gliding home.
                carried.reorder.resume_hovering(to);
            }
        } else if self.carried.is_none() && settled && to != from {
            let reorder = Reorder::hovering(count, from, self.top, now, self.reduced);
            self.carry(id, reorder, now);
            if let Some(carried) = self.carried.as_mut().filter(|c| c.id == id) {
                carried.reorder.aim(to);
            }
        }
        true
    }

    /// Carry `id`'s card with `reorder` from now on. A card whose file is
    /// out hands its closing slot to the reorder ([`Reorder::set_slot`]),
    /// which starts every card where the slot holds it now, so the slot
    /// reopening and the cards making room never add up to a jump.
    fn carry(&mut self, id: &str, reorder: Reorder, now: f64) {
        self.carried = Some(Carried {
            id: id.to_owned(),
            reorder,
            offsets: vec![],
            lift: 0.,
        });
        self.reorder_frame(now);
    }

    /// How much of its slot `id`'s card takes while its file drag plays.
    fn slot_open(&self, id: &str, now: f64) -> f64 {
        self.imprints
            .iter()
            .find(|imprint| imprint.id == id)
            .map_or(1., |imprint| imprint.drag.pose(now).slot)
    }

    /// The card's file came back onto the stack at window y `y` (DIPs): it
    /// returns into the slot under the pointer. A dock whose gap has closed
    /// moves it there at once and reopens the gap there; otherwise the
    /// cards it passes glide out of its way while it returns. False when
    /// no drag of it was showing.
    pub fn land_drag_out(&mut self, id: &str, y: f32, now: f64) -> bool {
        let Some(imprint) = self
            .imprints
            .iter_mut()
            .find(|imprint| imprint.id == id && imprint.drag.ended().is_none())
        else {
            return false;
        };
        let closed = imprint.drag.slot_closed(now);
        imprint.drag.end(DragEnd::Returned, now);
        let count = self.cards.len();
        let Some(from) = self.cards.iter().position(|c| c.entry.id == id) else {
            return true;
        };
        let content_y = f64::from(y - self.offset());
        // Hovering, the stack already opened a slot: land there (or take over
        // a cancelled direct carry of the same card that is still gliding home).
        if let Some(carried) = self.carried.as_mut().filter(|c| c.id == id) {
            if carried.reorder.is_hovering() {
                let to =
                    drag_style::hover_drop_index(count, carried.reorder.to(), content_y, self.top);
                carried.reorder.aim(to);
            } else {
                let to = drag_style::drop_index(count, content_y, self.top);
                carried.reorder.resume_hovering(to);
            }
            carried.reorder.drop(now);
            return true;
        }
        let to = drag_style::drop_index(count, content_y, self.top);
        let settled = !self.collapsed()
            && self.exits.is_empty()
            && self.carried.is_none()
            && count == self.stack.ids().len();
        if !settled || to == from {
            return true;
        }
        if closed {
            self.commit_move(id, from, to);
        } else {
            let reorder = Reorder::landing(count, from, to, self.top, now, self.reduced);
            self.carry(id, reorder, now);
        }
        true
    }

    /// Commit the drags whose end has played: a returned card is at rest
    /// again, and a dropped one leaves the stack with its slot already
    /// closed, so the frame shrinks without anything moving. `Some(true)`
    /// when a card left (relayout), `Some(false)` when one came back (hover
    /// re-arms), `None` otherwise.
    fn prune_imprints(&mut self, now: f64) -> Option<bool> {
        let mut finished = None;
        let mut index = 0;
        while index < self.imprints.len() {
            let imprint = &self.imprints[index];
            let card = self.cards.iter().position(|c| c.entry.id == imprint.id);
            if card.is_some() && !imprint.drag.finished(now) {
                index += 1;
                continue;
            }
            let imprint = self.imprints.remove(index);
            match (card, imprint.drag.ended()) {
                (Some(card), Some(DragEnd::Dropped)) => {
                    self.remove(card);
                    // The window shrinks under a resting pointer.
                    self.hover_lock.resample_origin();
                    finished = Some(true);
                }
                _ => {
                    finished.get_or_insert(false);
                }
            }
        }
        finished
    }

    /// The display-index offset of a card older than closing slots: each
    /// slot a dragged card is giving up pulls it toward the anchored edge.
    /// A carried card's slot moves with its reorder instead.
    fn closing_shift(&self, index: usize, now: f64) -> f64 {
        let carried = self.carried.as_ref().map(|c| c.id.as_str());
        self.imprints
            .iter()
            .filter(|imprint| Some(imprint.id.as_str()) != carried)
            .filter_map(|imprint| {
                let dragged = self.cards.iter().position(|c| c.entry.id == imprint.id)?;
                (index < dragged)
                    .then(|| drag_style::closing_shift(imprint.drag.pose(now).slot, self.top))
            })
            .sum()
    }

    /// Whether a press can reorder: an expanded, settled stack of two or
    /// more cards with nothing leaving or being dragged out.
    fn can_reorder(&self) -> bool {
        !self.collapsed()
            && self.progress() <= 0.
            && self.exits.is_empty()
            && self.imprints.is_empty()
            && self.carried.is_none()
            && self.stack.ids().len() >= 2
            && self.cards.len() == self.stack.ids().len()
    }

    /// Pick up display `index` to carry it up or down the stack. Its hover
    /// controls ease away as it lifts, and no card or control takes the
    /// pointer or lights until it has landed.
    pub fn begin_reorder(&mut self, index: usize, now: f64) {
        let Some(card) = self.cards.get(index) else {
            return;
        };
        let (id, count) = (card.entry.id.clone(), self.cards.len());
        let reorder = Reorder::new(count, index, self.top, now, self.reduced);
        self.carry(&id, reorder, now);
        self.hovered = None;
        self.hot = None;
        self.pressed = None;
    }

    /// The pointer moved `dy` DIPs since the press that picked the card up.
    pub fn reorder_pointer(&mut self, dy: f64) {
        if let Some(carried) = self.carried.as_mut() {
            carried.reorder.pointer(dy);
        }
    }

    /// Let go: the carried card glides into its new slot.
    pub fn reorder_drop(&mut self, now: f64) {
        if let Some(carried) = self.carried.as_mut() {
            carried.reorder.drop(now);
        }
    }

    /// Give the carry up: every card glides home.
    pub fn reorder_cancel(&mut self, now: f64) {
        if let Some(carried) = self.carried.as_mut() {
            carried.reorder.cancel(now);
        }
    }

    /// Whether the pointer at `(x, y)` (window DIPs) has left the carried
    /// card's column, or gone past the stack's outermost slot, far enough
    /// to turn the carry into a file drag.
    fn reorder_escapes(&self, x: f32, y: f32) -> bool {
        if self.carried.is_none() {
            return false;
        }
        let count = self.cards.len();
        let dx = (PAD - x).max(x - (PAD + CARD_W)).max(0.);
        let tops = [0, count.saturating_sub(1)].map(|i| Reorder::slot_top(count, i, self.top));
        let offset = f64::from(self.offset());
        let mut first = tops[0].min(tops[1]) + offset;
        let mut last = tops[0].max(tops[1]) + offset + f64::from(CARD_H);
        if self.height > 0. {
            first = first.max(0.);
            last = last.min(f64::from(self.height));
        }
        let y = f64::from(y);
        drag_style::reorder_escapes(f64::from(dx), (first - y).max(y - last))
    }

    /// Advance the carry one frame; true when it landed and the stack's
    /// order changed (or stayed) for good.
    fn reorder_frame(&mut self, now: f64) -> bool {
        let Some(id) = self.carried.as_ref().map(|c| c.id.clone()) else {
            return false;
        };
        let open = self.slot_open(&id, now);
        let Some(carried) = self.carried.as_mut() else {
            return false;
        };
        carried.reorder.set_slot(open);
        let (offsets, lift) = carried.reorder.frame(now);
        carried.offsets = offsets;
        carried.lift = lift;
        if !carried.reorder.settled(now) {
            return false;
        }
        let Some(carried) = self.carried.take() else {
            return false;
        };
        let (from, to) = (carried.reorder.from(), carried.reorder.to());
        self.commit_move(&carried.id, from, to);
        // The pointer finds its card again; hover re-arms there.
        self.hovered = None;
        self.hot = None;
        self.pressed = None;
        true
    }

    /// Move display `from` to `to` in the membership and the cards for good.
    fn commit_move(&mut self, id: &str, _from: usize, to: usize) {
        let Some(from) = self.cards.iter().position(|c| c.entry.id == id) else {
            return;
        };
        if self.stack.move_card(id, to) {
            let card = self.cards.remove(from);
            self.cards.insert(to.min(self.cards.len()), card);
            // The display order follows the new membership.
            self.exits.sync(self.stack.ids());
            // Focus and fading tooltips follow their cards.
            let moved = |i: usize| {
                Some(if i == from {
                    to
                } else if from < to && i > from && i <= to {
                    i - 1
                } else if to < from && i >= to && i < from {
                    i + 1
                } else {
                    i
                })
            };
            self.focus = self.focus.and_then(|hit| hit.map_card(moved));
            for tip in &mut self.tips {
                tip.remap(|hit| hit.map_card(moved));
            }
            self.hovered = None;
            self.hot = None;
            self.pressed = None;
        }
    }

    /// The display index of the carried card.
    fn carried_index(&self) -> Option<usize> {
        let carried = self.carried.as_ref()?;
        self.cards.iter().position(|c| c.entry.id == carried.id)
    }

    /// A card's y offset from its slot while a carry runs.
    fn reorder_offset(&self, index: usize) -> f64 {
        self.carried
            .as_ref()
            .and_then(|carried| carried.offsets.get(index).copied())
            .unwrap_or(0.)
    }

    /// Size the "In editor" pill to its labels in this host's type.
    pub fn measure_pill(&mut self, g: &Gfx, t: &Tokens) {
        let width = |label| {
            g.text_sized(t, label, t.n("text-2xs"), "weight-semibold", None)
                .map_or(0., |text| f64::from(text.width))
        };
        self.pill_width = preview_chrome::editor_pill_width(
            width(preview_chrome::EDITOR_PRESENT_LABEL),
            width(preview_chrome::EDITOR_SHOW_LABEL),
        ) as f32;
    }

    /// Report the captures open editors show; true when a card's editor
    /// control changed phase (shipping `editorPresence`).
    pub fn sync_presence(&mut self, open: &[String], now: f64) -> bool {
        let reduced = self.reduced;
        let mut changed = false;
        for card in &mut self.cards {
            changed |= card
                .presence
                .set_active(open.contains(&card.entry.id), now, reduced);
        }
        self.sync_just_opened();
        changed
    }

    /// Forget the Edit control a click opened its editor from once the
    /// pointer and focus have left it, so hovering it again reads "Show in
    /// editor".
    fn sync_just_opened(&mut self) {
        if let Some(id) = &self.just_opened {
            let on = |hit: Option<Hit>| matches!(hit, Some(Hit::Edit(i)) if self.cards.get(i).is_some_and(|c| &c.entry.id == id));
            if !on(self.hot) && !on(self.focus) {
                self.just_opened = None;
            }
        }
    }

    /// Milliseconds until a card's "In editor" leave or linger ends.
    fn next_presence_change(&self, now: f64) -> Option<f64> {
        self.cards
            .iter()
            .filter_map(|card| card.presence.next_change_in_ms(now, self.reduced))
            .reduce(f64::min)
    }

    /// How far a card's Edit control has grown into the "In editor" pill (0
    /// the compact icon; `max-width 0.28s`), and its card's accent ring,
    /// which eases out over 0.55 s `--ease-standard` once the editor closes.
    fn editor_look(&self, index: usize) -> (f32, f32) {
        let presence = self.cards[index].presence;
        let elapsed = presence.phase_elapsed_ms(now_ms());
        let eased = |ms: f64, curve: Option<[f64; 4]>| -> f32 {
            match curve
                .and_then(|[x1, y1, x2, y2]| captures_app::motion::CubicBezier::new(x1, y1, x2, y2))
            {
                Some(curve) if !self.instant() => curve.ease((elapsed / ms).clamp(0., 1.)) as f32,
                _ => 1.,
            }
        };
        let standard = self
            .motion_tokens
            .as_ref()
            .and_then(|t| captures_app::motion::MotionTokens::easing(t, "ease-standard"));
        match presence.phase() {
            EditorPhase::Present => (eased(EDITOR_GROW_MS, Some(EDITOR_EASE)), 1.),
            EditorPhase::Leaving => (
                1. - eased(EDITOR_GROW_MS, Some(EDITOR_EASE)),
                1. - eased(preview_chrome::EDITOR_PRESENCE_LEAVE_MS, standard),
            ),
            EditorPhase::Idle | EditorPhase::Lingering => (0., 0.),
        }
    }

    /// The Edit control in the card's far corner, growing inward into the
    /// "In editor" pill.
    fn edit_rect(&self, index: usize, card: Rect) -> Rect {
        let w = CONTROL + (self.pill_width - CONTROL) * self.editor_look(index).0;
        let y = card.top + 8.;
        if self.right {
            rect(card.left + 8., y, card.left + 8. + w, y + CONTROL)
        } else {
            rect(card.right - 8. - w, y, card.right - 8., y + CONTROL)
        }
    }

    /// Grow Minimize into "Collapse" while it is hovered or focused and the
    /// toolbar is idle, or shrink it back, from where it is now.
    pub fn sync_minimize(&mut self, now: f64) {
        let open = self.toolbar()
            && (self.hot == Some(Hit::Minimize) || self.focus == Some(Hit::Minimize));
        if open != self.minimize.open {
            let from = self.morph_values(now);
            self.minimize = Morph {
                open,
                at: now,
                from,
            };
        }
    }

    fn morph_values(&self, now: f64) -> [f32; 2] {
        let ease = self
            .motion_tokens
            .as_ref()
            .and_then(|t| captures_app::motion::MotionTokens::easing(t, "ease-out"))
            .and_then(|[x1, y1, x2, y2]| captures_app::motion::CubicBezier::new(x1, y1, x2, y2));
        match ease {
            Some(ease) if !self.instant() => self.minimize.values(now, ease),
            _ => [f32::from(u8::from(self.minimize.open)); 2],
        }
    }

    /// Minimize's width and icon-to-label swap now (0 the icon, 1
    /// "Collapse"). Shipping keeps "Collapse" while the stack collapses and the
    /// icon while the toolbar enters or leaves otherwise.
    fn minimize_look(&self) -> [f32; 2] {
        let now = now_ms();
        let forced = self
            .motion_tokens
            .as_ref()
            .and_then(|t| self.toolbar.minimize_override(t, now, self.reduced));
        match forced {
            Some(open) => [f32::from(u8::from(open)); 2],
            None => self.morph_values(now),
        }
    }

    /// Shipping shows the toolbar (Clear all and Minimize) only for two or
    /// more cards, and never on the pile. `cause` picks how it enters or
    /// leaves when that changes.
    fn sync_toolbar(&mut self, cause: ToolbarCause) {
        let shown = !self.collapsed() && self.stack.ids().len() >= 2;
        self.toolbar.set(shown, cause, now_ms());
    }

    /// How the toolbar draws now, or `None` once it is gone.
    fn toolbar_pose(&self) -> Option<Pose> {
        match &self.motion_tokens {
            Some(tokens) => self.toolbar.pose(tokens, now_ms(), self.reduced),
            None => self.toolbar.shown().then_some(Pose::REST),
        }
    }

    fn toolbar_moving(&self) -> bool {
        self.motion_tokens
            .as_ref()
            .is_some_and(|tokens| self.toolbar.running(tokens, now_ms(), self.reduced))
    }

    /// The card shows its controls: hovered, or holding keyboard focus
    /// (`.thumbnail-card:focus-within`).
    fn shows_controls(&self, index: usize) -> bool {
        self.hovered == Some(index) || self.focus.and_then(Hit::card) == Some(index)
    }

    /// Ease each card's hover look toward whether it shows its controls now.
    pub fn sync_hover(&mut self, now: f64) {
        for index in 0..self.cards.len() {
            let on = self.shows_controls(index);
            let id = &self.cards[index].entry.id;
            let fade = self.hover_fades.get(id).copied();
            if fade.map_or(on, |f| f.on != on) {
                let from = fade.map_or([0.; 4], |f| f.values(now));
                self.hover_fades
                    .insert(id.clone(), HoverFade { on, at: now, from });
            }
        }
        let cards = &self.cards;
        self.hover_fades.retain(|id, fade| {
            (fade.on || fade.running(now)) && cards.iter().any(|c| &c.entry.id == id)
        });
    }

    /// A card's hover look now (0 resting, 1 hovered): image filter, zoom,
    /// controls and the size chip's fade. Instant under reduced motion and
    /// offscreen.
    fn hover_look(&self, index: usize) -> [f32; 4] {
        let on = f32::from(u8::from(self.shows_controls(index)));
        if self.instant() {
            return [on; 4];
        }
        self.hover_fades
            .get(&self.cards[index].entry.id)
            .map_or([on; 4], |fade| fade.values(now_ms()))
    }

    /// The buttons keyboard focus visits, in automation (DOM) order.
    fn focus_order(&self) -> Vec<Hit> {
        self.uia_items()
            .into_iter()
            .filter(|item| matches!(item.role, Role::Button) && item.enabled)
            .filter_map(|item| Self::uia_hit(item.key))
            .collect()
    }

    /// Tab (or Shift+Tab) to the next (previous) button, wrapping.
    fn move_focus(&mut self, back: bool) {
        let order = self.focus_order();
        if order.is_empty() {
            self.focus = None;
            return;
        }
        let at = self
            .focus
            .and_then(|hit| order.iter().position(|h| *h == hit));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(i), false) => (i + 1) % order.len(),
            (Some(i), true) => (i + order.len() - 1) % order.len(),
        };
        self.focus = Some(order[next]);
    }

    /// Focus on a control that left (its card closed, the stack collapsed)
    /// moves to the first one there is.
    fn sync_focus(&mut self) {
        if let Some(hit) = self.focus {
            let order = self.focus_order();
            if !order.contains(&hit) {
                self.focus = order.first().copied();
            }
        }
    }

    /// Where a control is drawn.
    fn control_rect(&self, hit: Hit) -> Option<Rect> {
        match hit {
            Hit::ClearAll => Some(self.clear_rect()),
            Hit::Minimize => Some(self.minimize_rect()),
            Hit::Expand => self.front_rect(),
            Hit::CueUp | Hit::CueDown => self
                .cues()
                .into_iter()
                .find(|(h, _)| *h == hit)
                .map(|(_, r)| r),
            Hit::Card(i) => self.card_rect(i),
            _ => {
                let i = hit.card()?;
                let card = self.card_rect(i)?;
                self.top_controls(i, card)
                    .into_iter()
                    .chain(self.main_actions(i, card))
                    .find(|(h, _)| *h == hit)
                    .map(|(_, r)| r)
            }
        }
    }

    /// `:focus-visible`: card controls take a 2 px ring of 70 % accent
    /// (`box-shadow: 0 0 0 2px`); toolbar controls, the pile and the cues a
    /// 2 px accent outline 2 px out.
    fn paint_focus(&self, dc: &ID2D1DeviceContext, t: &Tokens) -> Result<()> {
        // Nothing holds still mid-fly.
        let progress = self.progress();
        if progress > 0. && progress < 1. {
            return Ok(());
        }
        let Some((hit, r)) = self
            .focus
            .and_then(|hit| Some((hit, self.control_rect(hit)?)))
        else {
            return Ok(());
        };
        let mut accent = t.color("theme-accent");
        let (radius, from, to) = match hit {
            Hit::Expand => (t.n("thumbnail-card-radius"), 2., 4.),
            Hit::ClearAll | Hit::Minimize | Hit::CueUp | Hit::CueDown => (t.n("r-md"), 2., 4.),
            _ => {
                accent.a *= 0.7;
                (t.n("r-md"), 0., 2.)
            }
        };
        gfx::ring(dc, r, radius, from, to, accent)
    }

    /// The tooltip the control under the pointer shows (`data-tooltip`):
    /// Close, Delete or Edit on a card showing its controls, or Clear all.
    /// Copy, Save file and Minimize carry their own text. Keyboard focus
    /// shows one too (`:focus-visible::after`) when the pointer names none.
    fn tip_targets(&self) -> [Option<Hit>; 2] {
        let tipped = |hit: &Hit| {
            matches!(
                hit,
                Hit::Close(_) | Hit::Delete(_) | Hit::Edit(_) | Hit::ClearAll
            )
        };
        match self.hot.filter(tipped).or(self.focus.filter(tipped)) {
            // The pill and its leave carry no tooltip.
            Some(Hit::Edit(i))
                if self
                    .cards
                    .get(i)
                    .is_none_or(|c| c.presence.phase().tooltip().is_none()) =>
            {
                [None, None]
            }
            Some(hit @ (Hit::Close(i) | Hit::Delete(i) | Hit::Edit(i)))
                if self.shows_controls(i) && !self.exiting(i) =>
            {
                [Some(hit), None]
            }
            Some(Hit::ClearAll) if self.toolbar() => [None, Some(Hit::ClearAll)],
            _ => [None, None],
        }
    }

    /// Fade the tooltips toward the control under the pointer.
    pub fn sync_tips(&mut self, t: &Tokens, now: f64) {
        let targets = self.tip_targets();
        for (fade, key) in self.tips.iter_mut().zip(targets) {
            fade.set(key, t, now);
        }
    }

    pub fn tips_animating(&self, t: &Tokens, now: f64) -> bool {
        self.tips.iter().any(|fade| fade.animating(t, now))
    }

    /// A tooltip's copy, its control and whether it opens above it.
    fn tip(&self, hit: Hit) -> Option<(&'static str, Rect, bool)> {
        let above = preview_chrome::icon_tooltip_above(self.top);
        match hit {
            Hit::Close(i) | Hit::Delete(i) | Hit::Edit(i) => {
                let card = self.card_rect(i)?;
                let (_, r) = self
                    .top_controls(i, card)
                    .into_iter()
                    .find(|(h, _)| *h == hit)?;
                let label = match hit {
                    Hit::Close(_) => "Close",
                    Hit::Delete(_) => "Delete",
                    _ => preview_chrome::EDIT_LABEL,
                };
                Some((label, r, above))
            }
            Hit::ClearAll => Some(("Clear all", self.clear_rect(), above)),
            _ => None,
        }
    }

    fn paint_tips(&self, dc: &ID2D1DeviceContext, g: &Gfx, t: &Tokens) -> Result<()> {
        let now = crate::tooltip::now_ms();
        for fade in &self.tips {
            for (hit, progress) in fade.frames(t, now) {
                if let Some((label, anchor, above)) = self.tip(hit) {
                    paint_tip(dc, g, t, label, anchor, above, progress)?;
                }
            }
        }
        Ok(())
    }

    /// Whether changes land at once.
    fn instant(&self) -> bool {
        self.reduced || self.motion.is_none()
    }

    /// Eased collapse progress: 0 is the list, 1 the pile.
    pub fn progress(&self) -> f64 {
        let target = if self.collapsed() { 1. } else { 0. };
        match &self.motion {
            Some((fly, _)) => fly.value(self.fly.0, target, now_ms() - self.fly.1, self.reduced),
            None => target,
        }
    }

    /// The fly, the fan, an arrival or an exit is still moving, or a finished
    /// exit still waits for [`Self::prune_exits`].
    pub fn animating(&self) -> bool {
        let now = now_ms();
        let pile = self.motion.is_some_and(|(fly, fan)| {
            fly.running(now - self.fly.1, self.reduced)
                || self
                    .fan
                    .running(self.cards.len().saturating_sub(1), now, &fan, self.reduced)
        });
        let arriving = self.card_motion.is_some_and(|m| {
            self.arrivals
                .values()
                .any(|start| m.arrive.running(now - start, self.reduced))
                || self
                    .highlights
                    .values()
                    .any(|start| m.highlight.running(now - start, self.reduced))
        });
        let scrolling = self
            .scroll_from
            .is_some_and(|(_, start)| !self.reduced && now - start < SCROLL_MS);
        let cues = [self.cues_shown.0, self.cues_shown.1]
            .into_iter()
            .flatten()
            .any(|start| !self.reduced && now - start < CUE_IN_MS);
        let easing = !self.instant() && self.hover_fades.values().any(|fade| fade.running(now));
        let presence = !self.instant()
            && self.cards.iter().any(|card| {
                matches!(
                    card.presence.phase(),
                    EditorPhase::Present | EditorPhase::Leaving
                ) && card.presence.phase_elapsed_ms(now) < preview_chrome::EDITOR_PRESENCE_LEAVE_MS
            });
        let dragging = self.carried.as_ref().is_some_and(|c| c.reorder.moving())
            || self.imprints.iter().any(|imprint| imprint.running(now));
        pile || arriving
            || dragging
            || presence
            || self.toolbar_moving()
            || (!self.instant() && self.minimize.running(now))
            || !self.exits.is_empty()
            || scrolling
            || cues
            || self.sway.is_some()
            || easing
    }

    /// The largest [`Self::scroll`]: how much of the content the window
    /// cannot show.
    fn max_scroll(&self) -> f32 {
        if self.collapsed() {
            0.
        } else {
            (self.content_height() - self.height).max(0.)
        }
    }

    /// The scroll now, part way through a cue's eased scroll.
    fn scroll_now(&self) -> f32 {
        let target = self.scroll.clamp(0., self.max_scroll());
        match self.scroll_from {
            Some((from, start)) if !self.reduced => {
                let t = ((now_ms() - start) / SCROLL_MS).clamp(0., 1.);
                // `easeOutCubic`
                let eased = 1. - (1. - t).powi(3);
                from + (target - from) * eased as f32
            }
            _ => target,
        }
    }

    /// Shipping's `scrollTop`: 0 shows the top of the content.
    fn scroll_top(&self) -> f32 {
        let max = self.max_scroll();
        if self.top {
            self.scroll_now().clamp(0., max)
        } else {
            (max - self.scroll_now()).clamp(0., max)
        }
    }

    /// Scroll to shipping `scrollTop` `top`, eased like a cue or at once
    /// like the wheel.
    fn scroll_to(&mut self, top: f32, eased: bool) {
        let max = self.max_scroll();
        let top = top.clamp(0., max);
        let from = self.scroll_now();
        self.scroll = if self.top { top } else { max - top };
        self.scroll_from =
            (eased && !self.reduced && from != self.scroll).then(|| (from, now_ms()));
        // Cards moved under a resting pointer; the next sample finds them.
        self.hovered = None;
        self.hot = None;
    }

    /// An overflow cue: one card slot up (`-1`) or down (`1`), eased.
    fn scroll_slots(&mut self, slots: i32) {
        let top = preview::stack_scroll_target(
            f64::from(self.scroll_top()),
            f64::from(self.content_height()),
            f64::from(self.height),
            slots,
        );
        self.scroll_to(top as f32, true);
    }

    /// The wheel over the stack, `delta` DIPs down.
    pub fn wheel(&mut self, delta: f32) -> bool {
        if self.collapsed() || self.progress() > 0. || self.max_scroll() <= 0. {
            return false;
        }
        let before = self.scroll_top();
        self.scroll_to(before + delta, false);
        self.scroll_top() != before
    }

    /// Which edges hide cards; none while the pile is out or Clear all runs.
    fn overflow(&self) -> preview::StackOverflow {
        if self.collapsed() || self.progress() > 0. || self.stack.ids().is_empty() {
            return preview::StackOverflow::default();
        }
        preview::stack_overflow(
            f64::from(self.scroll_top()),
            f64::from(self.content_height()),
            f64::from(self.height),
        )
    }

    /// Note when each cue appears, for its pop-in; true when one changed.
    fn sync_cues(&mut self) -> bool {
        let overflow = self.overflow();
        // Fixtures (no card motion) show them already in.
        let now = now_ms()
            - if self.card_motion.is_none() {
                CUE_IN_MS
            } else {
                0.
            };
        let before = self.cues_shown;
        let track = |shown: bool, since: Option<f64>| match (shown, since) {
            (true, None) => Some(now),
            (true, since) => since,
            (false, _) => None,
        };
        self.cues_shown = (
            track(overflow.above, self.cues_shown.0),
            track(overflow.below, self.cues_shown.1),
        );
        before.0.is_some() != self.cues_shown.0.is_some()
            || before.1.is_some() != self.cues_shown.1.is_some()
    }

    /// The overflow cues showing now, with their rects.
    fn cues(&self) -> Vec<(Hit, Rect)> {
        let overflow = self.overflow();
        let cx = PAD + CARD_W / 2.;
        let mut cues = Vec::new();
        if overflow.above {
            cues.push((
                Hit::CueUp,
                rect(
                    cx - CUE_W / 2.,
                    CUE_INSET,
                    cx + CUE_W / 2.,
                    CUE_INSET + CUE_H,
                ),
            ));
        }
        if overflow.below {
            let bottom = self.height - CUE_INSET;
            cues.push((
                Hit::CueDown,
                rect(cx - CUE_W / 2., bottom - CUE_H, cx + CUE_W / 2., bottom),
            ));
        }
        cues
    }

    /// The card at display `index` is playing its exit.
    fn exiting(&self, index: usize) -> bool {
        self.cards
            .get(index)
            .is_some_and(|card| self.exits.exiting(&card.entry.id).is_some())
    }

    /// Play the card's shipping exit while it keeps its slot, or drop it at
    /// once (reduced motion, fixtures, a collapsed or flying pile). Older
    /// cards settle into the slot when `settles`.
    fn leave(&mut self, id: &str, kind: ExitKind, delay_ms: f64, settles: bool) {
        let Some(index) = self.cards.iter().position(|c| c.entry.id == id) else {
            return;
        };
        // Older cards settle under the pointer that pressed Close or Delete.
        self.hover_lock.lock();
        // A carry in progress glides home instead of reordering around it,
        // and a card leaving now takes its imprint with it.
        self.reorder_cancel(now_ms());
        self.imprints.retain(|imprint| imprint.id != id);
        let progress = self.progress();
        let playing = !self.reduced
            && self.card_motion.is_some()
            && !self.collapsed()
            && progress <= 0.
            && self.stack.ids().iter().any(|live| live == id);
        let image = self.cards[index].image.as_ref().map(|image| {
            let size = unsafe { image.GetSize() };
            (f64::from(size.width), f64::from(size.height))
        });
        let kind = match (kind, image) {
            (ExitKind::Dust, None) => ExitKind::DeleteFallback,
            _ => kind,
        };
        let begun = playing
            && self.exits.begin(
                self.stack.ids(),
                id,
                kind,
                now_ms(),
                delay_ms,
                settles,
                &preview_motion::settle_tween(),
            );
        if !begun {
            self.remove(index);
            return;
        }
        if let (ExitKind::Dust, Some(size)) = (kind, image) {
            let saved = self.cards[index].entry.saved_path.is_some();
            let origin = preview_motion::delete_origin_x(f64::from(CARD_W), saved, self.right);
            // FNV-1a of the id, as GTK, so a card always crumbles the same way.
            let seed = id.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
                (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
            });
            let particles = preview_motion::dust_particles(
                f64::from(CARD_W),
                f64::from(CARD_H),
                size,
                (origin, preview_motion::DELETE_ORIGIN_Y),
                seed,
            );
            let hot_delete =
                self.hot == Some(Hit::Delete(index)) || self.pressed == Some(Hit::Delete(index));
            self.dust.insert(
                id.to_owned(),
                Dust {
                    particles,
                    chips: OnceCell::new(),
                    hot_delete,
                },
            );
        }
        self.stack.remove(id);
        self.arrivals.remove(id);
        self.highlights.remove(id);
        // A Close or Delete that leaves one card takes the toolbar with the
        // card's exit; Clear all takes it once every card has gone.
        if settles {
            self.sync_toolbar(ToolbarCause::Exit);
        }
        self.hovered = None;
        self.hot = None;
        self.pressed = None;
    }

    /// Clear all: every card streaks out as it looks now, the bottom card
    /// first, without the survivors settling. History keeps them.
    fn clear_all(&mut self) {
        let ids = self.stack.ids().to_vec();
        for (index, id) in ids.iter().enumerate() {
            let delay = preview_motion::clear_delay_ms(ids.len(), index, self.top);
            self.leave(id, ExitKind::Dismiss, delay, false);
        }
        self.sync_toolbar(ToolbarCause::Clear);
    }

    /// Drop the cards whose exit has ended; true when any left, so the
    /// window shrinks to the smaller stack where the settle ended.
    fn prune_exits(&mut self) -> bool {
        self.prune_exits_at(now_ms())
    }

    fn prune_exits_at(&mut self, now: f64) -> bool {
        if !self
            .exits
            .prune(now, self.reduced, &preview_motion::settle_tween())
        {
            return false;
        }
        let before_scroll = self.scroll_now();
        let display = self.exits.display_ids().to_vec();
        let mut next = 0usize;
        let map: Vec<Option<usize>> = self
            .cards
            .iter()
            .map(|card| {
                if display.contains(&card.entry.id) {
                    let index = next;
                    next += 1;
                    Some(index)
                } else {
                    None
                }
            })
            .collect();
        self.cards.retain(|card| display.contains(&card.entry.id));
        self.dust.retain(|id, _| display.contains(id));
        // Display count shifted under any cancelled carry still gliding home.
        self.carried = None;
        // Keep hover, press, focus and fading tooltips on the same cards as
        // display indices shift, instead of flashing hover off or dropping a
        // click in progress.
        let remap = |i: usize| map.get(i).copied().flatten();
        self.hovered = self.hovered.and_then(remap);
        self.hot = self.hot.and_then(|hit| hit.map_card(remap));
        self.pressed = self.pressed.and_then(|hit| hit.map_card(remap));
        self.focus = self.focus.and_then(|hit| hit.map_card(remap));
        for tip in &mut self.tips {
            tip.remap(|hit| hit.map_card(remap));
        }
        // If scrolled past the smaller stack's oldest limit, ease back from the
        // old scroll so visible cards glide instead of teleporting, and clamp
        // `self.scroll` so the next wheel tick responds immediately.
        let max = self.max_scroll();
        if self.scroll > max || before_scroll > max {
            self.scroll = self.scroll.clamp(0., max);
            self.scroll_from =
                (!self.reduced && before_scroll > max).then_some((before_scroll, now));
        }
        // The window shrinks under a resting pointer: its window-relative
        // position jumps without moving.
        self.hover_lock.resample_origin();
        true
    }

    /// Collapse into the pile or expand it, flying from wherever the cards
    /// are now.
    pub fn set_collapsed(&mut self, collapsed: bool) {
        // The pile has no exits: cards still leaving go at once.
        if !self.exits.is_empty() {
            self.exits.clear();
            let display = self.exits.display_ids().to_vec();
            let mut next = 0usize;
            let map: Vec<Option<usize>> = self
                .cards
                .iter()
                .map(|card| {
                    if display.contains(&card.entry.id) {
                        let index = next;
                        next += 1;
                        Some(index)
                    } else {
                        None
                    }
                })
                .collect();
            self.cards.retain(|card| display.contains(&card.entry.id));
            self.dust.clear();
            let remap = |i: usize| map.get(i).copied().flatten();
            self.focus = self.focus.and_then(|hit| hit.map_card(remap));
            for tip in &mut self.tips {
                tip.remap(|hit| hit.map_card(remap));
            }
        }
        // Nor closing slots: a dropped card still playing its end goes now.
        let dropped: Vec<String> = self
            .imprints
            .iter()
            .filter(|imprint| imprint.drag.ended() == Some(DragEnd::Dropped))
            .map(|imprint| imprint.id.clone())
            .collect();
        for id in dropped {
            if let Some(index) = self.cards.iter().position(|c| c.entry.id == id) {
                self.remove(index);
            }
        }
        self.carried = None;
        let from = self.progress();
        self.stack.set_collapsed(collapsed);
        self.fly = (from, now_ms());
        // The list flies back out to its newest card; expanding under a
        // resting pointer waits for it to move before showing hover chrome.
        if !collapsed {
            self.scroll = 0.;
            self.hover_lock.lock();
        }
        self.scroll_from = None;
        self.hovered = None;
        self.hot = None;
        self.pile_hovered = false;
        self.set_fan(false);
        self.sync_toolbar(if collapsed {
            ToolbarCause::Collapse
        } else {
            ToolbarCause::Expand
        });
    }

    fn set_fan(&mut self, open: bool) {
        let count = self.cards.len();
        let cards: Vec<(&str, usize)> = self
            .cards
            .iter()
            .enumerate()
            .map(|(i, c)| (c.entry.id.as_str(), count - 1 - i))
            .collect();
        let tween = self.motion.map_or(
            Tween {
                duration_ms: 0.,
                easing: captures_app::motion::CubicBezier::LINEAR,
            },
            |(_, fan)| fan,
        );
        let instant = self.instant();
        self.fan.set(open, now_ms(), &cards, &tween, instant);
    }

    pub fn push(&mut self, g: &Gfx, entry: HistoryEntry, image: Option<&image::RgbaImage>) {
        // A card restored while it is still leaving comes back as a new one.
        if let Some(index) = self
            .cards
            .iter()
            .position(|c| c.entry.id == entry.id && self.exits.exiting(&c.entry.id).is_some())
        {
            self.remove(index);
        }
        if !self.stack.insert(entry.id.clone()) {
            return;
        }
        let image = image.and_then(|image| card_bitmap(g, image).ok());
        if self.card_motion.is_some() && !self.reduced {
            self.arrivals.insert(entry.id.clone(), now_ms());
            // Shipping highlights a card once its image is ready.
            if image.is_some() {
                self.highlights.insert(entry.id.clone(), now_ms());
            }
        }
        self.cards.push(Card {
            entry,
            image,
            clipboard: false,
            copy_failed: false,
            busy: false,
            saved: false,
            error: None,
            presence: EditorPresence::default(),
        });
        // Card count and top-anchored visual slots shifted under any carry.
        self.carried = None;
        self.exits.sync(self.stack.ids());
        self.sync_toolbar(ToolbarCause::Other);
        // A new capture brings the newest card back into view.
        self.scroll = 0.;
        self.scroll_from = None;
    }

    fn remove(&mut self, index: usize) {
        if index < self.cards.len() {
            let card = self.cards.remove(index);
            let id = &card.entry.id;
            self.stack.remove(id);
            self.arrivals.remove(id);
            self.highlights.remove(id);
            self.dust.remove(id);
            self.exits.release(id, false);
            self.exits.sync(self.stack.ids());
            self.imprints.retain(|imprint| &imprint.id != id);
            // Display indices moved under a carry, focus and fading tooltips.
            self.carried = None;
            let remap = |i: usize| {
                if i == index {
                    None
                } else if i > index {
                    Some(i - 1)
                } else {
                    Some(i)
                }
            };
            self.focus = self.focus.and_then(|hit| hit.map_card(remap));
            for tip in &mut self.tips {
                tip.remap(|hit| hit.map_card(remap));
            }
            let max = self.max_scroll();
            if self.scroll > max {
                self.scroll = max;
                self.scroll_from = None;
            }
        }
        self.sync_toolbar(ToolbarCause::Other);
        self.hovered = None;
        self.hot = None;
        self.pressed = None;
    }

    /// The live and exiting cards' height: an exiting card keeps its slot.
    fn content_height(&self) -> f32 {
        let count = self.cards.len();
        if count == 0 {
            0.
        } else if self.collapsed() {
            preview::collapsed_frame_height(count) as f32
        } else {
            preview::stack_height(count) as f32
        }
    }

    /// The collapsed pile's frame top in the window: where it was placed,
    /// else on the anchored edge.
    fn pile_top(&self) -> f32 {
        self.pile_y.unwrap_or_else(|| {
            if self.top {
                0.
            } else {
                self.height - preview::collapsed_frame_height(self.cards.len()) as f32
            }
        })
    }

    /// Content offset: the anchored end (the newest card) in view, less the
    /// scroll toward older cards; the pile's frame while collapsed.
    fn offset(&self) -> f32 {
        if self.collapsed() {
            self.pile_top()
        } else if self.top {
            -self.scroll_now()
        } else {
            self.height - self.content_height() + self.scroll_now()
        }
    }

    /// Display `index`'s slot, slid toward the anchor while it settles into
    /// an exiting card's hole or a dragged card's closing slot, and moved
    /// by a carry.
    fn card_rect(&self, index: usize) -> Option<Rect> {
        let id = &self.cards.get(index)?.entry.id;
        let layout =
            preview::card_layout_in(self.cards.len(), index, self.collapsed(), self.top, false)?;
        let now = now_ms();
        let mut shift = self.exits.shift_px(
            id,
            now,
            self.reduced,
            &preview_motion::settle_tween(),
            self.top,
        );
        if !self.collapsed() {
            shift += self.closing_shift(index, now) + self.reorder_offset(index);
        }
        let y = (layout.y + shift) as f32 + self.offset();
        Some(rect(PAD, y, PAD + CARD_W, y + CARD_H))
    }

    pub fn collapsed(&self) -> bool {
        self.stack.is_collapsed()
    }

    /// The toolbar takes the pointer, focus and automation: shown, at rest
    /// and over a list that has landed (shipping's `pointer-events: none`
    /// while it enters or leaves).
    fn toolbar(&self) -> bool {
        self.toolbar.shown() && !self.toolbar_moving() && self.progress() <= 0.
    }

    /// The front card of the collapsed pile.
    fn front_rect(&self) -> Option<Rect> {
        self.card_rect(self.cards.len().checked_sub(1)?)
    }

    /// The collapsed pile's hit target: the front card plus the vertical reach
    /// of its peeking rear cards (`collapsed_hit_target_extents`), so hovering,
    /// dragging or clicking any peeking card reaches the pile without leaving
    /// it when it fans open.
    fn pile_hit_rect(&self) -> Option<Rect> {
        let front = self.front_rect()?;
        let (above, below) = preview::collapsed_hit_target_extents(
            self.cards.len(),
            self.pile_hovered,
            self.gravity,
            self.top,
        );
        Some(rect(
            front.left,
            front.top - above as f32,
            front.right,
            front.bottom + below as f32,
        ))
    }

    /// Minimize sits beside Clear all, `gap: var(--s-1)`; the right anchor's
    /// `row-reverse` puts it inside Clear all. As "Collapse" it grows
    /// inward, away from Clear all, to 92 DIPs.
    fn minimize_rect(&self) -> Rect {
        let clear = self.clear_rect();
        let step = CONTROL + 2.;
        let width = CONTROL
            + (preview::STACK_MINIMIZE_HOVER_WIDTH as f32 - CONTROL) * self.minimize_look()[0];
        if self.right {
            let right = clear.left - 2.;
            rect(right - width, clear.top, right, clear.bottom)
        } else {
            let x = clear.left + step;
            rect(x, clear.top, x + width, clear.bottom)
        }
    }

    fn clear_rect(&self) -> Rect {
        // 8 DIPs from the nearest card, inside the control gutter; the
        // toolbar stays at the window's edge while the cards scroll.
        let y = if self.top {
            GUTTER - 8. - CONTROL
        } else {
            self.height - GUTTER + 8.
        };
        let x = if self.right {
            PAD + CARD_W - CONTROL
        } else {
            PAD
        };
        rect(x, y, x + CONTROL, y + CONTROL)
    }

    /// Close and Delete (top-left, top-right on the right), then Edit in the
    /// opposite corner. Unsaved captures show Delete only, which dismisses.
    fn top_controls(&self, index: usize, card: Rect) -> Vec<(Hit, Rect)> {
        let saved = self.cards[index].entry.saved_path.is_some();
        let y = card.top + 8.;
        let at = |x: f32| rect(x, y, x + CONTROL, y + CONTROL);
        let mut controls = Vec::new();
        let order: Vec<Hit> = if saved {
            vec![Hit::Close(index), Hit::Delete(index)]
        } else {
            vec![Hit::Delete(index)]
        };
        let gap = 6.;
        let total = order.len() as f32 * CONTROL + (order.len() as f32 - 1.) * gap;
        let start = if self.right {
            card.right - 8. - total
        } else {
            card.left + 8.
        };
        for (i, hit) in order.into_iter().enumerate() {
            controls.push((hit, at(start + i as f32 * (CONTROL + gap))));
        }
        controls.push((Hit::Edit(index), self.edit_rect(index, card)));
        controls
    }

    /// Copy (unless the clipboard already holds this card), then the
    /// accent Save file / Show in Folder, centred.
    fn main_actions(&self, index: usize, card: Rect) -> Vec<(Hit, Rect)> {
        let mut hits = Vec::new();
        let shown = &self.cards[index];
        if !shown.clipboard && !shown.recording() {
            hits.push(Hit::Copy(index));
        }
        hits.push(Hit::Save(index));
        let gap = 6.;
        let total = hits.len() as f32 * ACTION_H + (hits.len() as f32 - 1.) * gap;
        let x = (card.left + card.right - ACTION_W) / 2.;
        let mut y = (card.top + card.bottom - total) / 2.;
        hits.into_iter()
            .map(|hit| {
                let r = rect(x, y, x + ACTION_W, y + ACTION_H);
                y += ACTION_H + gap;
                (hit, r)
            })
            .collect()
    }

    /// The pointer is over a card, the toolbar or the pile, or the stack is
    /// mid-fly; elsewhere clicks reach the window underneath, like shipping's
    /// polled `set_thumbnail_ignore_cursor_events`.
    pub fn solid(&self, x: f32, y: f32) -> bool {
        let progress = self.progress();
        (progress > 0. && progress < 1.)
            || self.pressed.is_some()
            || self.carried.is_some()
            || self.hit(x, y).is_some()
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let inside = |r: &Rect| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        // Nothing takes the pointer mid-fly or while a card is carried.
        let progress = self.progress();
        if (progress > 0. && progress < 1.) || self.carried.is_some() {
            return None;
        }
        if self.collapsed() {
            return self
                .pile_hit_rect()
                .filter(|r| inside(r))
                .map(|_| Hit::Expand);
        }
        if let Some((hit, _)) = self.cues().into_iter().find(|(_, r)| inside(r)) {
            return Some(hit);
        }
        if self.toolbar() {
            if inside(&self.clear_rect()) {
                return Some(Hit::ClearAll);
            }
            if inside(&self.minimize_rect()) {
                return Some(Hit::Minimize);
            }
        }
        for index in 0..self.cards.len() {
            let Some(card) = self.card_rect(index) else {
                continue;
            };
            // A leaving card no longer takes the pointer (shipping's
            // `pointer-events: none`), nor does a dragged card's imprint.
            if !inside(&card) || self.exiting(index) || self.imprint(index).is_some() {
                continue;
            }
            // Controls are only targets while the card shows them.
            // An editor's pill and the lingering Edit stay without hover;
            // a leaving one takes no pointer.
            let phase = self.cards[index].presence.phase();
            for (hit, r) in self
                .top_controls(index, card)
                .into_iter()
                .chain(self.main_actions(index, card))
            {
                let edit = matches!(hit, Hit::Edit(_));
                let shown = self.hovered == Some(index) || (edit && phase.pinned());
                if shown && (!edit || phase.interactive()) && inside(&r) {
                    return Some(hit);
                }
            }
            return Some(Hit::Card(index));
        }
        None
    }

    /// Pointer at `(x, y)` DIPs, or `None` when it left; true when the look
    /// changed.
    pub fn pointer(&mut self, at: Option<(f32, f32)>) -> bool {
        // A carried card keeps its hover look until it lands; nothing else
        // lights under it.
        if self.carried.is_some() {
            return false;
        }
        let locked = self
            .hover_lock
            .pointer(at.map(|(x, y)| (f64::from(x), f64::from(y))));
        if self.collapsed() {
            let before = (self.pile_hovered, self.hot);
            self.hovered = None;
            self.hot = at.and_then(|(x, y)| self.hit(x, y));
            self.pile_hovered = self.hot == Some(Hit::Expand);
            if self.pile_hovered != before.0 {
                self.set_fan(self.pile_hovered);
            }
            return (self.pile_hovered, self.hot) != before;
        }
        self.pile_hovered = false;
        // Hover follows the card under the pointer, then targets its
        // controls; the toolbar and cues float above scrolled cards.
        let over_stack_control = at.and_then(|(x, y)| self.hit(x, y)).is_some_and(|hit| {
            matches!(
                hit,
                Hit::ClearAll | Hit::Minimize | Hit::CueUp | Hit::CueDown
            )
        });
        let card = at
            .filter(|_| !over_stack_control && !locked)
            .and_then(|(x, y)| {
                (0..self.cards.len()).find(|&i| {
                    !self.exiting(i)
                        && self.imprint(i).is_none()
                        && self.card_rect(i).is_some_and(|r| {
                            x >= r.left && x < r.right && y >= r.top && y < r.bottom
                        })
                })
            });
        let before = (self.hovered, self.hot);
        if self.hovered != card {
            if let Some(old) = self.hovered.and_then(|i| self.cards.get_mut(i)) {
                old.saved = false;
            }
            self.hovered = card;
        }
        self.hot = at.and_then(|(x, y)| self.hit(x, y));
        (self.hovered, self.hot) != before
    }

    /// Automation key of a button, unique per card position.
    fn uia_key(hit: Hit) -> u32 {
        let base = |i: usize| 100 * (i as u32 + 1);
        match hit {
            Hit::ClearAll => 1,
            Hit::Minimize => 2,
            Hit::Expand => 3,
            Hit::CueUp => 4,
            Hit::CueDown => 5,
            Hit::Card(i) => base(i),
            Hit::Close(i) => base(i) + 1,
            Hit::Delete(i) => base(i) + 2,
            Hit::Edit(i) => base(i) + 3,
            Hit::Copy(i) => base(i) + 4,
            Hit::Save(i) => base(i) + 5,
        }
    }

    fn uia_hit(key: u32) -> Option<Hit> {
        match key {
            1 => return Some(Hit::ClearAll),
            2 => return Some(Hit::Minimize),
            3 => return Some(Hit::Expand),
            4 => return Some(Hit::CueUp),
            5 => return Some(Hit::CueDown),
            _ => {}
        }
        let i = (key / 100).checked_sub(1)? as usize;
        Some(match key % 100 {
            0 => Hit::Card(i),
            1 => Hit::Close(i),
            2 => Hit::Delete(i),
            3 => Hit::Edit(i),
            4 => Hit::Copy(i),
            5 => Hit::Save(i),
            _ => return None,
        })
    }

    /// The stack's parts in shipping's DOM order: each `<article>` with its
    /// Close/Delete, Edit, Copy and Save file / Show in Folder buttons, its
    /// size line and the `role="status"` clipboard confirmation, then Clear
    /// all previews.
    pub fn uia_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        // The pile is one button; its cards leave the tree.
        if self.collapsed() {
            if let Some(target) = self.pile_hit_rect() {
                let count = self.cards.len();
                let name = if count == 1 {
                    "Expand preview".to_owned()
                } else {
                    format!("Expand {count} previews")
                };
                items.push(Item::new(
                    Self::uia_key(Hit::Expand),
                    Role::Button,
                    name,
                    target,
                ));
            }
            return items;
        }
        for (index, card) in self.cards.iter().enumerate() {
            // A leaving card has left shipping's tree, as has one another app
            // accepted while its slot closes.
            let dropped = self
                .imprint(index)
                .is_some_and(|imprint| imprint.drag.ended() == Some(DragEnd::Dropped));
            let Some(r) = self
                .card_rect(index)
                .filter(|_| !self.exiting(index) && !dropped)
            else {
                continue;
            };
            let group = Self::uia_key(Hit::Card(index));
            let name = if card.recording() {
                "Recording preview"
            } else {
                "Screenshot preview"
            };
            items.push(Item::new(group, Role::Group, name, r));
            let mut child = |hit: Hit, role: Role, name: &str, rect: Rect| {
                let mut item = Item::new(Self::uia_key(hit), role, name, rect);
                item.parent = Some(group);
                item.enabled = !card.busy;
                items.push(item);
            };
            for (hit, rect) in self
                .top_controls(index, r)
                .into_iter()
                .chain(self.main_actions(index, r))
            {
                let name = match hit {
                    Hit::Close(_) => "Close",
                    Hit::Delete(_) => "Delete",
                    Hit::Edit(_) => card.presence.phase().accessible_label(),
                    Hit::Copy(_) => "Copy",
                    _ if card.saved => "Saved",
                    _ if card.entry.saved_path.is_some() => "Show in Folder",
                    _ => "Save file",
                };
                child(hit, Role::Button, name, rect);
            }
            let bar = rect(r.left + 8., r.bottom - 30., r.right - 8., r.bottom - 8.);
            let meta = preview::card_metadata(card.entry.size_bytes);
            let mut text = Item::new(group + 6, Role::Text, meta, bar);
            text.parent = Some(group);
            items.push(text);
            if card.clipboard {
                let mut status = Item::new(group + 7, Role::Status, "Copied to clipboard", bar);
                status.parent = Some(group);
                items.push(status);
            }
            if let Some(error) = &card.error {
                let mut message = Item::new(group + 8, Role::Text, error.clone(), bar);
                message.parent = Some(group);
                items.push(message);
            }
        }
        if self.toolbar() {
            items.push(Item::new(
                Self::uia_key(Hit::ClearAll),
                Role::Button,
                preview::STACK_CLEAR_ALL_LABEL,
                self.clear_rect(),
            ));
            items.push(Item::new(
                Self::uia_key(Hit::Minimize),
                Role::Button,
                preview::STACK_MINIMIZE_LABEL,
                self.minimize_rect(),
            ));
        }
        for (hit, r) in self.cues() {
            let label = preview::overflow_cue_label(hit == Hit::CueUp, self.top);
            items.push(Item::new(Self::uia_key(hit), Role::Button, label, r));
        }
        items
    }

    /// The stack inside its window's bounds, as the window clips it (the
    /// offscreen renderer has no window).
    pub fn paint(&self, dc: &ID2D1DeviceContext, g: &Gfx, t: &Tokens) -> Result<()> {
        let window = rect(0., 0., preview::THUMBNAIL_WIDTH as f32, self.height);
        unsafe { dc.PushAxisAlignedClip(&window, D2D1_ANTIALIAS_MODE_ALIASED) };
        let result = self.paint_stack(dc, g, t);
        unsafe { dc.PopAxisAlignedClip() };
        result
    }

    fn paint_stack(&self, dc: &ID2D1DeviceContext, g: &Gfx, t: &Tokens) -> Result<()> {
        if self.collapsed() || self.progress() > 0. {
            self.paint_pile(dc, g, t)?;
            // The toolbar enters while the pile fans out and dissolves while
            // it gathers.
            self.paint_toolbar(dc, g, t)?;
            return self.paint_focus(dc, t);
        }
        // Exiting cards (and their dust) paint above live cards, as on macOS,
        // and a carried card rides above everything else.
        let carried = self.carried_index();
        for index in (0..self.cards.len())
            .filter(|&i| Some(i) != carried && !self.exiting(i))
            .chain((0..self.cards.len()).filter(|&i| Some(i) != carried && self.exiting(i)))
            .chain(carried)
        {
            if let Some(card) = self.card_rect(index) {
                self.paint_listed(dc, g, t, index, card)?;
            }
        }
        self.paint_toolbar(dc, g, t)?;
        self.paint_cues(dc, g, t)?;
        self.paint_focus(dc, t)?;
        self.paint_tips(dc, g, t)
    }

    /// `.thumbnail-stack-toolbar` under its enter or leave pose: faded,
    /// lowered and shrunk about its centre (`translateY(6px) scale(0.9)`),
    /// or dissolving through `blur(var(--blur-dissolve))` as the stack
    /// collapses.
    fn paint_toolbar(&self, dc: &ID2D1DeviceContext, g: &Gfx, t: &Tokens) -> Result<()> {
        let Some(pose) = self.toolbar_pose() else {
            return Ok(());
        };
        let (clear, minimize) = (self.clear_rect(), self.minimize_rect());
        let cx = (clear.left.min(minimize.left) + clear.right.max(minimize.right)) / 2.;
        let cy = (clear.top + clear.bottom) / 2.;
        let s = pose.scale as f32;
        let mut base = Matrix3x2::identity();
        unsafe { dc.GetTransform(&mut base) };
        let posed = Matrix3x2 {
            M11: s,
            M12: 0.,
            M21: 0.,
            M22: s,
            M31: cx - s * cx + pose.translate_x as f32,
            M32: cy - s * cy + pose.translate_y as f32,
        } * base;
        unsafe { dc.SetTransform(&posed) };
        let result = faded(dc, pose.opacity as f32, || {
            blurred(dc, pose.blur as f32, |dc| {
                for (hit, r) in [(Hit::ClearAll, clear), (Hit::Minimize, minimize)] {
                    self.paint_toolbar_control(dc, g, t, hit, r)?;
                }
                Ok(())
            })
        });
        unsafe { dc.SetTransform(&base) };
        result
    }

    /// `.thumbnail-stack-control`: Clear all's `close` or Minimize's
    /// `preview-stack` on a glass chip.
    fn paint_toolbar_control(
        &self,
        dc: &ID2D1DeviceContext,
        g: &Gfx,
        t: &Tokens,
        hit: Hit,
        r: Rect,
    ) -> Result<()> {
        // Minimize's hover is the "Collapse" morph, on the resting glass.
        let hot = self.hot == Some(hit) && hit == Hit::ClearAll;
        gfx::shadow(dc, r, t.n("r-md"), t.shadow("thumbnail-control-shadow"))?;
        let fill = if hot {
            "glass-raised-solid"
        } else {
            "glass-strong-solid"
        };
        gfx::fill_round(dc, r, t.n("r-md"), t.color(fill))?;
        let edge = if hot {
            "glass-border-strong"
        } else {
            "glass-border"
        };
        gfx::border(dc, r, t.n("r-md"), 1., t.color(edge))?;
        let (icon, stroke, swap) = if hit == Hit::ClearAll {
            ("close", 1.8, 0.)
        } else {
            ("preview-stack", 1.4, self.minimize_look()[1])
        };
        // `--thumbnail-minimize-slide`: away from the pile's screen edge.
        let slide = if self.right { -1. } else { 1. };
        let (cx, cy) = ((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
        unsafe { dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        let result = (|| {
            // The icon fades, slides back 8 DIPs and shrinks to 0.8 ...
            let mut base = Matrix3x2::identity();
            unsafe { dc.GetTransform(&mut base) };
            let s = 1. - 0.2 * swap;
            let posed = Matrix3x2 {
                M11: s,
                M12: 0.,
                M21: 0.,
                M22: s,
                M31: cx - s * cx - slide * 8. * swap,
                M32: cy - s * cy,
            } * base;
            unsafe { dc.SetTransform(&posed) };
            let drawn = faded(dc, 1. - swap, || {
                gfx::icon(
                    dc,
                    &g.factory,
                    icon,
                    &[],
                    (cx - 8., cy - 8., 16.),
                    stroke,
                    t.color("glass-text"),
                )
            });
            unsafe { dc.SetTransform(&base) };
            drawn?;
            if swap <= 0. {
                return Ok(());
            }
            // ... as "Collapse" fades in from 4 DIPs the other way.
            let label = g.text_sized(
                t,
                preview::STACK_MINIMIZE_HOVER_LABEL,
                t.n("text-2xs"),
                "weight-semibold",
                None,
            )?;
            faded(dc, swap, || {
                gfx::text(
                    dc,
                    &label,
                    cx - label.width / 2. + slide * 4. * (1. - swap),
                    cy - label.height / 2.,
                    t.color("glass-text"),
                )
            })
        })();
        unsafe { dc.PopAxisAlignedClip() };
        result
    }

    /// `.thumbnail-overflow-cue`: a glass tab flush with its window edge,
    /// rounded away from it, popping in (`thumbnail-overflow-cue-in`), a
    /// little larger while hovered and smaller while pressed. The backdrop
    /// blur is drawn as the solid glass, like the toolbar.
    fn paint_cues(&self, dc: &ID2D1DeviceContext, g: &Gfx, t: &Tokens) -> Result<()> {
        let now = now_ms();
        let ease = captures_app::motion::CubicBezier::new(0.16, 1., 0.3, 1.)
            .unwrap_or(captures_app::motion::CubicBezier::LINEAR);
        for (hit, r) in self.cues() {
            let up = hit == Hit::CueUp;
            let since = if up {
                self.cues_shown.0
            } else {
                self.cues_shown.1
            };
            let t_in = match since {
                Some(start) if !self.reduced => ((now - start) / CUE_IN_MS).clamp(0., 1.),
                _ => 1.,
            };
            let arrive = ease.ease(t_in) as f32;
            let hot = self.hot == Some(hit);
            let scale = (0.86 + 0.14 * arrive)
                * if hot && self.pressed == Some(hit) {
                    0.95
                } else if hot {
                    1.05
                } else {
                    1.
                };
            let mut base = Matrix3x2::identity();
            unsafe { dc.GetTransform(&mut base) };
            let (cx, cy) = ((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
            let posed = Matrix3x2 {
                M11: scale,
                M12: 0.,
                M21: 0.,
                M22: scale,
                M31: cx - scale * cx,
                M32: cy - scale * cy,
            } * base;
            unsafe { dc.SetTransform(&posed) };
            let result = faded(dc, arrive, || {
                let radius = t.n("r-lg");
                // `--shadow-md` keeps the small edge tab's shadow inside the
                // stack window's padding.
                gfx::shadow(dc, r, radius, t.shadow("shadow-md"))?;
                // Square on the window edge: draw the rounded shape past it
                // and clip it there, then close the flat side's border.
                let grown = if up {
                    rect(r.left, r.top - radius, r.right, r.bottom)
                } else {
                    rect(r.left, r.top, r.right, r.bottom + radius)
                };
                unsafe { dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
                let fill = if hot {
                    "glass-raised-solid"
                } else {
                    "glass-strong-solid"
                };
                let drawn = gfx::fill_round(dc, grown, radius, t.color(fill))
                    .and_then(|()| gfx::border(dc, grown, radius, 1., t.color("glass-border")));
                unsafe { dc.PopAxisAlignedClip() };
                drawn?;
                let edge = if up {
                    rect(r.left, r.top, r.right, r.top + 1.)
                } else {
                    rect(r.left, r.bottom - 1., r.right, r.bottom)
                };
                gfx::fill(dc, edge, t.color("glass-border"))?;
                // A 16-unit chevron at 16 px, stroke 2.
                let icon = if up {
                    "preview-overflow-up"
                } else {
                    "preview-overflow-down"
                };
                gfx::icon(
                    dc,
                    &g.factory,
                    icon,
                    &[],
                    (cx - 8., cy - 8., 16.),
                    2.,
                    t.color("glass-text"),
                )
            });
            unsafe { dc.SetTransform(&base) };
            result?;
        }
        Ok(())
    }

    /// The collapsed pile, and the fly between it and the list: oldest
    /// card first so the newest paints on top, each card moving from its list
    /// slot to its shared `collapsed_card_pose` (blended toward the fanned
    /// pose by its staggered fan progress) under its `collapsed_dim_opacity`
    /// shade, like the GTK host. The pose is drawn as its flattened affine;
    /// the keystone and rear-card media blur are not.
    fn paint_pile(&self, dc: &ID2D1DeviceContext, g: &Gfx, t: &Tokens) -> Result<()> {
        let count = self.cards.len();
        let progress = self.progress();
        let now = now_ms();
        let instant = self.instant();
        let fan_tween = self.motion.map(|(_, fan)| fan);
        let top = self.top;
        let gravity = self.gravity;
        // From the list where it was scrolled to the pile at rest, where
        // the collapsed window will put it.
        let pile = f64::from(self.pile_top());
        let scrolled = f64::from(self.scroll).clamp(
            0.,
            (preview::stack_height(count) - f64::from(self.height)).max(0.),
        );
        let list = if top {
            -scrolled
        } else {
            f64::from(self.height) - preview::stack_height(count) + scrolled
        };
        let offset = lerp(list, pile, progress);
        let front = preview::collapsed_padding(count);
        let half = (f64::from(CARD_W) / 2., f64::from(CARD_H) / 2.);
        let local = rect(-CARD_W / 2., -CARD_H / 2., CARD_W / 2., CARD_H / 2.);
        let mut base = Matrix3x2::identity();
        unsafe { dc.GetTransform(&mut base) };
        for index in 0..count {
            let depth = count - 1 - index;
            let id = &self.cards[index].entry.id;
            let expanded =
                preview::card_layout_in(count, index, false, top, false).map_or(0., |l| l.y);
            let rest = preview::collapsed_card_pose(id, depth, false, gravity, top);
            let fanned = preview::collapsed_card_pose(id, depth, true, gravity, top);
            let fan = match &fan_tween {
                Some(tween) => self.fan.progress(id, depth, now, tween, instant).0,
                None => f64::from(u8::from(self.fan.open())),
            };
            // A carried pile stays fanned and its rear cards lean with the
            // carry (`thumbnail-stack-drag-sway`).
            let pose = match &self.sway {
                Some(sway) => {
                    preview::collapsed_card_sway_pose(id, depth, gravity, top, sway.offset())
                }
                None => mix(rest, fanned, fan),
            };
            let cx = f64::from(PAD) + half.0 + pose.dx * progress;
            let cy = offset + lerp(expanded + half.1, front + half.1 + pose.dy, progress);
            let (sin, cos) = ((pose.rotation_deg * progress) as f32)
                .to_radians()
                .sin_cos();
            let (sx, sy) = (
                lerp(1., pose.scale_x, progress) as f32,
                lerp(1., pose.scale_y, progress) as f32,
            );
            // Row vectors: scale, rotate clockwise, then move to the centre.
            let m = Matrix3x2 {
                M11: sx * cos,
                M12: sx * sin,
                M21: -sy * sin,
                M22: sy * cos,
                M31: cx as f32,
                M32: cy as f32,
            } * base;
            unsafe { dc.SetTransform(&m) };
            let result = glow(dc, t, local, (fan * progress) as f32)
                .and_then(|()| self.paint_card(dc, g, t, index, local, Fade::NONE))
                .and_then(|()| {
                    let dim = (preview::collapsed_dim_opacity(depth) * progress * (1. - 0.35 * fan))
                        as f32;
                    if dim > 0. {
                        let mut shade = t.color("glass-strong-solid");
                        shade.a *= dim;
                        gfx::fill_round(dc, local, t.n("thumbnail-card-radius"), shade)?;
                    }
                    Ok(())
                });
            unsafe { dc.SetTransform(&base) };
            result?;
        }
        Ok(())
    }

    /// A listed card under its arrival or exit pose, then a dissolving
    /// card's dust above it.
    fn paint_listed(
        &self,
        dc: &ID2D1DeviceContext,
        g: &Gfx,
        t: &Tokens,
        index: usize,
        r: Rect,
    ) -> Result<()> {
        let id = &self.cards[index].entry.id;
        let now = now_ms();
        let (mut opacity, mut dx, mut dy, mut scale) = (1., 0., 0., 1.);
        let mut blur = 0.;
        let mut fade = Fade::NONE;
        let mut dust = None;
        if let Some(m) = &self.card_motion {
            if let Some(start) = self.arrivals.get(id) {
                let pose = m.arrive.pose_at(now - start, self.reduced);
                opacity *= pose.opacity;
                dy += pose.translate_y;
                scale *= pose.scale;
                // `thumbnail-arrive` rises in from `blur(3px)`.
                blur = pose.blur as f32;
            }
            match self.exits.exiting(id) {
                Some(exit) if exit.kind == ExitKind::Dust => {
                    let elapsed = exit.elapsed_ms(now).max(0.);
                    let frame = preview_motion::dust_frame(elapsed, self.reduced);
                    // The chips are the card, controls included, from the
                    // start; only its shadow and outline fade.
                    fade = Fade {
                        frame: preview_motion::delete_frame_opacity(t, elapsed, self.reduced)
                            as f32,
                        source: 0.,
                        chrome: 0.,
                    };
                    dust = Some((elapsed, frame));
                }
                Some(exit) => {
                    let animation = if exit.kind == ExitKind::Dismiss {
                        m.dismiss
                    } else {
                        m.fallback
                    };
                    let pose = animation.pose_at(exit.elapsed_ms(now).max(0.), self.reduced);
                    let mirror = if self.right { -1. } else { 1. };
                    dx += pose.translate_x * mirror;
                    opacity *= pose.opacity;
                    scale *= pose.scale;
                }
                None => {}
            }
        }
        // A file drag's imprint: the whole card fades and scales.
        let pose = self.drag_pose(index, now);
        if let Some(pose) = pose {
            opacity *= pose.opacity;
            scale *= pose.scale;
        }
        // A carried card grows as it lifts, over a deeper shadow.
        let lift = match &self.carried {
            Some(carried) if carried.id == *id => carried.lift,
            _ => 0.,
        };
        scale *= 1. + (drag_style::REORDER_LIFT_SCALE - 1.) * lift;
        let mut base = Matrix3x2::identity();
        unsafe { dc.GetTransform(&mut base) };
        // Scale about the card's centre, then move it.
        let (cx, cy) = ((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
        let s = scale as f32;
        let posed = Matrix3x2 {
            M11: s,
            M12: 0.,
            M21: 0.,
            M22: s,
            M31: cx + dx as f32 - s * cx,
            M32: cy + dy as f32 - s * cy,
        } * base;
        unsafe { dc.SetTransform(&posed) };
        let result = faded(dc, opacity as f32, || {
            if lift > 0. {
                let radius = t.n("thumbnail-card-radius");
                let deep = Shadow {
                    x: 0.,
                    y: 12.,
                    blur: 24.,
                    spread: 0.,
                    color: [0., 0., 0., 0.35 * lift as f32],
                };
                outside(dc, (r, radius), || gfx::shadow(dc, r, radius, &[deep]))?;
            }
            blurred(dc, blur, |dc| self.paint_card(dc, g, t, index, r, fade))
        });
        unsafe { dc.SetTransform(&base) };
        result?;
        match dust {
            Some((elapsed, frame)) => self.paint_dust(dc, g, t, index, r, elapsed, frame),
            None => Ok(()),
        }
    }

    /// A dissolving card's chips (`thumbnail-dust-layer`): each a piece of
    /// the card as it looked, controls included, that rises, turns and
    /// fades from the trash control, under a clip that opens from the
    /// card's rounded rect past the card (`thumbnail-dust-clip`).
    #[allow(clippy::too_many_arguments)]
    fn paint_dust(
        &self,
        dc: &ID2D1DeviceContext,
        g: &Gfx,
        t: &Tokens,
        index: usize,
        r: Rect,
        elapsed: f64,
        frame: preview_motion::DustFrame,
    ) -> Result<()> {
        let card = &self.cards[index];
        let (Some(dust), Some(_)) = (self.dust.get(&card.entry.id), &card.image) else {
            return Ok(());
        };
        if frame.layer_opacity <= 0. {
            return Ok(());
        }
        let radius = t.n("thumbnail-card-radius");
        let mut base = Matrix3x2::identity();
        unsafe { dc.GetTransform(&mut base) };
        let Some(chips) = dust.chips.get_or_init(|| {
            let scale = base.M11.hypot(base.M12).max(1.);
            let surface = self.dust_surface(dc, g, t, index, radius, scale).ok()?;
            let card = (CARD_W, CARD_H, radius);
            let chips = dust_chips(dc, &surface, &dust.particles, card, 0., scale).ok()?;
            Some((chips, surface))
        }) else {
            return Ok(());
        };
        draw_dust(
            dc,
            (&chips.0, &chips.1),
            &dust.particles,
            r,
            (elapsed, frame),
            radius,
        )
    }

    /// Card `index` as it looks at its Delete (its hover look and
    /// controls), painted at `scale` into its own card-sized bitmap and cut
    /// to its rounded rect: what its dust chips are pieces of, so the
    /// controls break apart with the card instead of fading over it.
    fn dust_surface(
        &self,
        dc: &ID2D1DeviceContext,
        g: &Gfx,
        t: &Tokens,
        index: usize,
        radius: f32,
        scale: f32,
    ) -> Result<ID2D1Bitmap1> {
        let px = D2D_SIZE_U {
            width: (CARD_W * scale).ceil() as u32,
            height: (CARD_H * scale).ceil() as u32,
        };
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96. * scale,
            dpiY: 96. * scale,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        unsafe {
            // A context of our own: the window's is mid-draw on its surface.
            // Keep 96 DPI and carry display scaling in the world transform, as
            // `gfx::paint_clipped` does: Direct2D blur effects do not DPI-
            // compensate 96-DPI input bitmaps, so setting `96 * scale` DPI
            // shrinks the blurred thumbnail by `1 / scale` into the top-left
            // corner and exposes solid black over the rest of the card.
            let ctx = dc
                .GetDevice()?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let scale_m = Matrix3x2::scale(scale, scale);
            let painted = ctx.CreateBitmap(px, None, 0, &props)?;
            ctx.SetTarget(&painted);
            ctx.SetDpi(96., 96.);
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            ctx.BeginDraw();
            ctx.Clear(Some(&D2D1_COLOR_F::default()));
            ctx.SetTransform(&scale_m);
            let result =
                self.paint_card(&ctx, g, t, index, rect(0., 0., CARD_W, CARD_H), Fade::NONE);
            ctx.EndDraw(None, None)?;
            result?;
            // Only the card's rounded rect: its shadow would square the
            // corners.
            let rounded = ctx.CreateBitmap(px, None, 0, &props)?;
            ctx.SetTarget(&rounded);
            ctx.BeginDraw();
            ctx.Clear(Some(&D2D1_COLOR_F::default()));
            ctx.SetTransform(&scale_m);
            let brush = ctx.CreateBitmapBrush(&painted, None, None)?;
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: rect(0., 0., CARD_W, CARD_H),
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
            ctx.EndDraw(None, None)?;
            ctx.SetTarget(None);
            Ok(rounded)
        }
    }

    fn paint_card(
        &self,
        dc: &ID2D1DeviceContext,
        g: &Gfx,
        t: &Tokens,
        index: usize,
        r: Rect,
        fade: Fade,
    ) -> Result<()> {
        let card = &self.cards[index];
        // The pile has no imprints.
        let pose = self
            .drag_pose(index, now_ms())
            .filter(|_| !self.collapsed())
            .unwrap_or(CardPose::REST);
        // A file drag's imprint fades the chrome (shadow, rings, chips and
        // controls) and the glass fill, and softens the media.
        let chrome = pose.chrome_opacity as f32;
        let fade = Fade {
            frame: fade.frame * chrome,
            source: fade.source,
            chrome: fade.chrome * chrome,
        };
        // A leaving card keeps the dimmed hover look it had when it went; a
        // dissolving one also keeps its controls while they fade.
        let [mut filter, mut zoom, mut controls, mut meta] = self.hover_look(index);
        // A Close locks the hover look it was pressed in; Clear all keeps
        // each card's own (`--thumbnail-clear-image-filter`).
        let exit = self.exits.exiting(&card.entry.id);
        if exit.is_some_and(|exit| exit.settles) {
            (filter, zoom, meta) = (1., 1., 1.);
        }
        let mut streak = (1., 0.);
        if let (Some(exit), Some(m)) = (exit, &self.card_motion)
            && exit.kind == ExitKind::Dismiss
        {
            let pose = m
                .streak
                .pose_at(exit.elapsed_ms(now_ms()).max(0.), self.reduced);
            // The uniform hover zoom eases into the horizontal stretch.
            zoom *=
                ((pose.scale - 1.) / (preview_chrome::HOVER_MEDIA_SCALE - 1.)).clamp(0., 1.) as f32;
            let sigma = streak_blur(pose.blur);
            if sigma > 0. && exit.settles {
                filter = 0.;
            }
            streak = (pose.scale_x as f32, sigma);
        }
        if self.dust.contains_key(&card.entry.id) {
            controls = 1.;
        }
        let radius = t.n("thumbnail-card-radius");
        let (fill, media_opacity) = (pose.fill_opacity as f32, pose.media_opacity as f32);
        // `--thumbnail-card-shadow` and the 1 px white ring. Under a
        // translucent imprint the shadow only shows around the card.
        faded(dc, fade.frame, || {
            let shadow = || gfx::shadow(dc, r, radius, t.shadow("thumbnail-card-shadow"));
            if fill < 1. || media_opacity < 1. {
                outside(dc, (r, radius), shadow)
            } else {
                shadow()
            }
        })?;
        let white = |a: f32| D2D1_COLOR_F {
            r: 1.,
            g: 1.,
            b: 1.,
            a,
        };
        let imprint = self.imprint(index);
        faded(dc, fade.source, || {
            if fill > 0. {
                gfx::fill_round(dc, r, radius, t.color_alpha("glass-strong-solid", fill))?;
            }
            if media_opacity <= 0. {
                return Ok(());
            }
            if let Some(image) = &card.image {
                let media = Media {
                    blur: pose.media_blur as f32,
                    opacity: media_opacity,
                    scale: pose.media_scale as f32,
                    cached: imprint.map(|imprint| (&imprint.blur, &imprint.blur_set)),
                };
                cover(dc, image, (r, radius), (filter, zoom), streak, media)?;
            }
            if filter > 0. {
                // `brightness(.5)` on the opaque image.
                gfx::fill_round(
                    dc,
                    r,
                    radius,
                    D2D1_COLOR_F {
                        r: 0.,
                        g: 0.,
                        b: 0.,
                        a: (1. - preview_chrome::HOVER_MEDIA_BRIGHTNESS as f32)
                            * filter
                            * media_opacity,
                    },
                )?;
            }
            Ok(())
        })?;
        paint_well(dc, t, (r, radius), pose)?;
        // Collapsed pile cards stay clean (no size chips, clipboard pills,
        // "In editor" pills/rings, or error banners peeking from rear cards).
        let expanded_chrome = if self.collapsed() {
            0.
        } else {
            (1. - self.progress() as f32).clamp(0., 1.)
        };
        faded(dc, fade.frame, || {
            gfx::ring(dc, r, radius, 0., 1., white(0.08))?;
            if expanded_chrome > 0. {
                faded(dc, expanded_chrome, || {
                    self.paint_editor_ring(dc, t, index, (r, radius))
                })?;
            }
            self.paint_highlight(dc, t, index, (r, radius))
        })?;
        if expanded_chrome > 0. {
            faded(dc, fade.chrome * expanded_chrome, || {
                self.paint_chrome(dc, g, t, index, r, (1. - meta, controls))?;
                paint_message(dc, g, t, card.error.as_deref(), r)
            })?;
        }
        paint_glyph(dc, g, t, r, pose, 1.)
    }

    /// `.thumbnail-capture-highlight::after`: a 1 px ring of 85 % accent and
    /// an 18 px glow of 24 % accent around a new card, held, then faded
    /// (`thumbnail-capture-highlight`). A Delete fades it with the frame.
    fn paint_highlight(
        &self,
        dc: &ID2D1DeviceContext,
        t: &Tokens,
        index: usize,
        (r, radius): (Rect, f32),
    ) -> Result<()> {
        let (Some(m), Some(start)) = (
            &self.card_motion,
            self.highlights.get(&self.cards[index].entry.id),
        ) else {
            return Ok(());
        };
        let opacity = m.highlight.pose_at(now_ms() - start, self.reduced).opacity as f32;
        if opacity <= 0. {
            return Ok(());
        }
        let accent = t.color("theme-accent");
        let glow = Shadow {
            x: 0.,
            y: 0.,
            blur: 18.,
            spread: 0.,
            color: [accent.r, accent.g, accent.b, 0.24 * opacity],
        };
        outside(dc, (r, radius), || gfx::shadow(dc, r, radius, &[glow]))?;
        gfx::ring(
            dc,
            r,
            radius,
            0.,
            1.,
            D2D1_COLOR_F {
                a: 0.85 * opacity,
                ..accent
            },
        )
    }

    /// The bottom bar's chips and, while `controls`, the hover controls.
    fn paint_chrome(
        &self,
        dc: &ID2D1DeviceContext,
        g: &Gfx,
        t: &Tokens,
        index: usize,
        r: Rect,
        (meta, controls): (f32, f32),
    ) -> Result<()> {
        let card = &self.cards[index];
        // `.thumbnail-bottom-bar`: the meta chip (fading out on hover) and
        // the clipboard confirmation.
        let bottom = r.bottom - 8.;
        faded(dc, meta, || {
            if meta <= 0. {
                return Ok(());
            }
            let meta = preview::card_metadata(card.entry.size_bytes);
            let text = g.text_sized(t, &meta, t.n("text-2xs"), "weight-regular", None)?;
            let h = t.n("text-2xs") * 1.3 + 6.;
            let chip = rect(
                r.left + 8.,
                bottom - h,
                r.left + 8. + text.width + 2. * t.n("s-3"),
                bottom,
            );
            gfx::fill_round(
                dc,
                chip,
                t.n("r-xs"),
                D2D1_COLOR_F {
                    r: 10. / 255.,
                    g: 10. / 255.,
                    b: 14. / 255.,
                    a: 0.66,
                },
            )?;
            gfx::text(
                dc,
                &text,
                chip.left + t.n("s-3"),
                chip.top + (h - text.height) / 2.,
                t.color("glass-text"),
            )?;
            if let Some(warning) =
                preview_chrome::card_warning(card.clipboard, true, card.copy_failed)
            {
                let warn_text =
                    g.text_sized(t, warning, t.n("text-2xs"), "weight-regular", None)?;
                let warn_left = chip.right + 6.;
                let warn_right = (warn_left + warn_text.width + 2. * t.n("s-3")).min(r.right - 8.);
                if warn_right > warn_left + 2. * t.n("s-3") {
                    let warn_chip = rect(warn_left, bottom - h, warn_right, bottom);
                    gfx::fill_round(
                        dc,
                        warn_chip,
                        t.n("r-xs"),
                        D2D1_COLOR_F {
                            r: 10. / 255.,
                            g: 10. / 255.,
                            b: 14. / 255.,
                            a: 0.66,
                        },
                    )?;
                    gfx::text(
                        dc,
                        &warn_text,
                        warn_chip.left + t.n("s-3"),
                        warn_chip.top + (h - warn_text.height) / 2.,
                        t.color("theme-accent-text"),
                    )?;
                }
            }
            Ok(())
        })?;
        if card.clipboard {
            let label = g.text_sized(
                t,
                "Copied to clipboard",
                t.n("text-2xs"),
                "weight-semibold",
                None,
            )?;
            let h = t.n("text-2xs") * 1.3 + 8.;
            let w = 2. * t.n("s-4") + 12. + t.n("s-2") + label.width;
            let chip = rect(r.right - 8. - w, bottom - h, r.right - 8., bottom);
            gfx::fill_round(
                dc,
                chip,
                h / 2.,
                D2D1_COLOR_F {
                    r: 10. / 255.,
                    g: 22. / 255.,
                    b: 15. / 255.,
                    a: 0.9,
                },
            )?;
            gfx::border(dc, chip, h / 2., 1., t.color_alpha("positive", 0.55))?;
            gfx::icon(
                dc,
                &g.factory,
                "check",
                &[],
                (chip.left + t.n("s-4"), chip.top + (h - 12.) / 2., 12.),
                2.4,
                t.color("positive-text"),
            )?;
            gfx::text(
                dc,
                &label,
                chip.left + t.n("s-4") + 12. + t.n("s-2"),
                chip.top + (h - label.height) / 2.,
                D2D1_COLOR_F {
                    r: 234. / 255.,
                    g: 1.,
                    b: 240. / 255.,
                    a: 1.,
                },
            )?;
        }
        // An editor's pill and the lingering Edit show without hover.
        if card.presence.phase().pinned() {
            self.paint_edit(dc, g, t, index, self.edit_rect(index, r))?;
        }
        if controls <= 0. {
            return Ok(());
        }
        faded(dc, controls, || {
            self.paint_controls(dc, g, t, index, r, controls)
        })
    }

    /// `.thumbnail-editor-control` pinned by an editor: the compact Edit
    /// icon, or as it grows the `.is-present` pill, an accent-outlined
    /// `--r-pill` chip reading "In editor" in accent type, filled with
    /// accent and reading "Show in editor" while hovered or focused (not
    /// right after its own click opened the editor).
    fn paint_edit(
        &self,
        dc: &ID2D1DeviceContext,
        g: &Gfx,
        t: &Tokens,
        index: usize,
        b: Rect,
    ) -> Result<()> {
        let card = &self.cards[index];
        let (grown, _) = self.editor_look(index);
        let phase = card.presence.phase();
        let pointed = phase.interactive()
            && (self.hot == Some(Hit::Edit(index)) || self.focus == Some(Hit::Edit(index)));
        let just_opened = self.just_opened.as_deref() == Some(card.entry.id.as_str());
        let filled = phase.present() && pointed && !just_opened;
        let lerp = |a: D2D1_COLOR_F, b: D2D1_COLOR_F| D2D1_COLOR_F {
            r: a.r + (b.r - a.r) * grown,
            g: a.g + (b.g - a.g) * grown,
            b: a.b + (b.b - a.b) * grown,
            a: a.a + (b.a - a.a) * grown,
        };
        let accent = t.color("theme-accent");
        // `.thumbnail-editor-control:hover` lifts the compact face 1 DIP.
        let lift = if pointed && grown <= 0. { -1. } else { 0. };
        let b = rect(b.left, b.top + lift, b.right, b.bottom + lift);
        let radius = t.n("r-md") + (CONTROL / 2. - t.n("r-md")) * grown;
        gfx::shadow(dc, b, radius, t.shadow("shadow-sm"))?;
        let glow = Shadow {
            x: 0.,
            y: 0.,
            blur: 14.,
            spread: 0.,
            color: [accent.r, accent.g, accent.b, 0.2 * grown],
        };
        gfx::shadow(dc, b, radius, &[glow])?;
        // The pill sits over the thumbnail without the hover veil, so it
        // grows into the solid glass fill to keep the image from showing
        // through it.
        let fill = if filled {
            accent
        } else if pointed {
            lerp(t.color("glass-raised"), t.color("glass-raised-solid"))
        } else {
            lerp(t.color("glass-strong"), t.color("glass-strong-solid"))
        };
        gfx::fill_round(dc, b, radius, fill)?;
        if !filled {
            let edge = lerp(t.color("glass-border"), D2D1_COLOR_F { a: 0.72, ..accent });
            gfx::border(dc, b, radius, 1., edge)?;
        }
        let ink = if filled {
            t.color("theme-accent-ink")
        } else {
            lerp(t.color("glass-text"), t.color("theme-accent-text"))
        };
        // The 16 px icon shrinks to 11 px (stroke 2.2) at the pill's
        // 7 px padding inside its 1 px border. The pill fits "Show in
        // editor", so the shorter "In editor" centres with its icon instead
        // of leaving a gap on the right, as on macOS.
        let side = 16. - 5. * grown;
        let label = preview_chrome::editor_pill_label(pointed, just_opened);
        let text = if grown > 0. {
            Some(g.text_sized(t, label, t.n("text-2xs"), "weight-semibold", None)?)
        } else {
            None
        };
        let start = b.left + 6. + 2. * grown;
        let centred = text.as_ref().map_or(start, |text| {
            let group = side + preview_chrome::EDITOR_PILL_GAP as f32 + text.width.ceil();
            start.max((b.left + (b.right - b.left - group) / 2.).floor())
        });
        let x = start + (centred - start) * grown;
        let cy = (b.top + b.bottom) / 2.;
        unsafe { dc.PushAxisAlignedClip(&b, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        let result = gfx::icon(
            dc,
            &g.factory,
            "edit",
            &[],
            (x, cy - side / 2., side),
            1.8 + 0.4 * grown,
            ink,
        )
        .and_then(|()| {
            let Some(text) = text else {
                return Ok(());
            };
            faded(dc, grown, || {
                gfx::text(
                    dc,
                    &text,
                    x + side + preview_chrome::EDITOR_PILL_GAP as f32,
                    cy - text.height / 2.,
                    ink,
                )
            })
        });
        unsafe { dc.PopAxisAlignedClip() };
        result
    }

    /// `.thumbnail-editor-active`: a 2 px ring of 90 % accent and a 14 px
    /// glow of 28 % accent around a card its editor shows, eased out as the
    /// editor closes.
    fn paint_editor_ring(
        &self,
        dc: &ID2D1DeviceContext,
        t: &Tokens,
        index: usize,
        (r, radius): (Rect, f32),
    ) -> Result<()> {
        let (_, strength) = self.editor_look(index);
        if strength <= 0. {
            return Ok(());
        }
        let accent = t.color("theme-accent");
        let glow = Shadow {
            x: 0.,
            y: 0.,
            blur: 14.,
            spread: 0.,
            color: [accent.r, accent.g, accent.b, 0.28 * strength],
        };
        outside(dc, (r, radius), || gfx::shadow(dc, r, radius, &[glow]))?;
        gfx::ring(
            dc,
            r,
            radius,
            0.,
            2.,
            D2D1_COLOR_F {
                a: 0.9 * strength,
                ..accent
            },
        )
    }

    /// The hover controls at fade `progress`: the top row slides down 3 DIPs
    /// as it fades in (`.thumbnail-top-actions`).
    fn paint_controls(
        &self,
        dc: &ID2D1DeviceContext,
        g: &Gfx,
        t: &Tokens,
        index: usize,
        r: Rect,
        progress: f32,
    ) -> Result<()> {
        let card = &self.cards[index];
        let white = |a: f32| D2D1_COLOR_F {
            r: 1.,
            g: 1.,
            b: 1.,
            a,
        };
        let slide = -3. * (1. - progress);
        let dust = self.dust.get(&card.entry.id);
        for (hit, b) in self.top_controls(index, r) {
            // A pinned Edit draws on its own, at full strength.
            if matches!(hit, Hit::Edit(_)) && card.presence.phase().pinned() {
                continue;
            }
            let delete = matches!(hit, Hit::Delete(_));
            let hot = (self.hot == Some(hit) && !card.busy)
                || (delete && dust.is_some_and(|dust| dust.hot_delete));
            let lift = slide + if hot { -1. } else { 0. };
            let b = rect(b.left, b.top + lift, b.right, b.bottom + lift);
            let fill = if hot && delete {
                t.color("theme-signal")
            } else if hot {
                t.color("glass-raised")
            } else {
                t.color("glass-strong")
            };
            gfx::shadow(dc, b, t.n("r-md"), t.shadow("shadow-sm"))?;
            gfx::fill_round(dc, b, t.n("r-md"), fill)?;
            gfx::border(dc, b, t.n("r-md"), 1., t.color("glass-border"))?;
            let (name, ink) = match hit {
                Hit::Close(_) => ("close", t.color("glass-text")),
                Hit::Delete(_) if hot => ("trash", white(1.)),
                Hit::Delete(_) => ("trash", t.color("theme-signal-text")),
                _ => ("edit", t.color("glass-text")),
            };
            gfx::icon(
                dc,
                &g.factory,
                name,
                &[],
                (b.left + 6., b.top + 6., 16.),
                1.8,
                ink,
            )?;
        }
        let busy = card.busy && dust.is_none();
        for (hit, b) in self.main_actions(index, r) {
            let hot = self.hot == Some(hit);
            let feedback = preview_chrome::main_action_feedback(
                hot && !busy,
                self.pressed == Some(hit) && hot,
                !busy,
            );
            let lift = feedback.translate_y as f32;
            let b = rect(b.left, b.top + lift, b.right, b.bottom + lift);
            let primary = matches!(hit, Hit::Save(_));
            let (mut fill, mut ink) = if primary {
                (t.color("theme-accent"), t.color("theme-accent-ink"))
            } else {
                (t.color("glass-strong"), t.color("glass-text"))
            };
            let k = feedback.brightness as f32;
            fill.r = (fill.r * k).min(1.);
            fill.g = (fill.g * k).min(1.);
            fill.b = (fill.b * k).min(1.);
            fill.a *= feedback.opacity as f32;
            ink.a *= feedback.opacity as f32;
            gfx::shadow(dc, b, t.n("r-md"), t.shadow("shadow-md"))?;
            gfx::fill_round(dc, b, t.n("r-md"), fill)?;
            if !primary {
                gfx::border(dc, b, t.n("r-md"), 1., t.color("glass-border-strong"))?;
            }
            let (icon, label) = match hit {
                Hit::Copy(_) => ("copy", "Copy"),
                _ if card.saved => ("check", "Saved"),
                _ if card.entry.saved_path.is_some() => ("folder", "Show in Folder"),
                _ => ("save", "Save file"),
            };
            let text = g.text_sized(t, label, t.n("text-xs"), "weight-semibold", None)?;
            let content = 16. + t.n("s-3") + text.width;
            let x = (b.left + b.right - content) / 2.;
            let cy = (b.top + b.bottom) / 2.;
            gfx::icon(dc, &g.factory, icon, &[], (x, cy - 8., 16.), 1.8, ink)?;
            gfx::text(dc, &text, x + 16. + t.n("s-3"), cy - text.height / 2., ink)?;
        }
        Ok(())
    }
}

/// `.thumbnail-message`: the last action's error on one ellipsized line over
/// the bottom bar, in the signal text colour.
fn paint_message(
    dc: &ID2D1DeviceContext,
    g: &Gfx,
    t: &Tokens,
    error: Option<&str>,
    r: Rect,
) -> Result<()> {
    let Some(error) = error else {
        return Ok(());
    };
    let (pad_x, pad_y) = (t.n("s-4"), t.n("s-2"));
    let text = g.text_sized(t, error, t.n("text-2xs"), "weight-regular", None)?;
    let width = r.right - r.left - 16. - 2. * pad_x;
    g.ellipsis(&text, width)?;
    let h = text.height + 2. * pad_y;
    let bar = rect(r.left + 8., r.bottom - 8. - h, r.right - 8., r.bottom - 8.);
    gfx::fill_round(dc, bar, t.n("r-xs"), t.color("glass-strong"))?;
    gfx::text(
        dc,
        &text,
        bar.left + pad_x,
        bar.top + pad_y,
        t.color("theme-signal-text"),
    )
}

/// The hovered pile's accent glow behind each card, eased in with its fan
/// (the hovered `.thumbnail-stack-minimized > .thumbnail-card` box-shadow
/// `0 0 0 1px` accent at 0.55 and `0 0 22px` accent at 0.28, after the
/// card shadow that `paint_card` draws).
fn glow(dc: &ID2D1DeviceContext, t: &Tokens, card: Rect, amount: f32) -> Result<()> {
    if amount <= 0. {
        return Ok(());
    }
    let accent = t.color("theme-accent");
    let layer = |blur: f32, spread: f32, alpha: f32| crate::tokens::Shadow {
        x: 0.,
        y: 0.,
        blur,
        spread,
        color: [accent.r, accent.g, accent.b, accent.a * alpha * amount],
    };
    gfx::shadow(
        dc,
        card,
        t.n("thumbnail-card-radius"),
        &[layer(0., 1., 0.55), layer(22., 0., 0.28)],
    )
}

/// `--scene capture --tool previews`: shipping's `?view=thumbnail&mock=1`
/// pair, a saved 1600×1000 capture on the clipboard above an unsaved
/// 1200×900 one, both showing `image`; `hovered` hovers the first.
pub fn fixture(g: &Gfx, image: &image::RgbaImage, select: Option<&str>) -> Stack {
    use captures_settings::MiniPreviewPlacement as P;
    let placement = if matches!(select, Some("pile-top" | "drag-close-top")) {
        P::TopLeft
    } else {
        P::BottomLeft
    };
    let mut stack = Stack::new(placement);
    let pile = matches!(select, Some("pile" | "pile-hover" | "pile-top"));
    let overflow = select == Some("overflow");
    let three = matches!(select, Some("drag-close-top" | "reorder"));
    let mut cards = vec![
        ("first", (1600, 1000, 842_000), true),
        ("second", (1200, 900, 432_000), false),
    ];
    if pile || overflow || three {
        cards.insert(0, ("zeroth", (1920, 1080, 1_204_000), false));
    }
    if overflow {
        cards.insert(0, ("older", (1280, 800, 610_000), false));
    }
    for (id, (w, h, size), saved) in cards {
        let entry = serde_json::from_value(serde_json::json!({
            "id": id,
            "preview_url": "",
            "full_url": "",
            "width": w,
            "height": h,
            "size_bytes": size,
            "created_at": "2026-11-09T00:00:00Z",
            "saved_path": saved.then_some("C:\\Captures\\first.png"),
        }))
        .expect("fixture entry");
        stack.push(g, entry, Some(image));
    }
    let last = stack.cards.len() - 1;
    stack.cards[last - 1].clipboard = !pile;
    stack.stack.set_collapsed(pile);
    stack.sync_toolbar(ToolbarCause::Other);
    stack.height = stack.content_height();
    match select {
        // The toolbar 400 ms into entering with an expanding stack, or 90 ms
        // into dissolving (on the list, to show its blur).
        Some(select @ ("toolbar-in" | "toolbar-out")) => {
            stack.motion_tokens = Some(Tokens::variant("dark", "mustard"));
            let now = now_ms();
            if select == "toolbar-in" {
                stack.toolbar = StackToolbar::default();
                stack.toolbar.set(true, ToolbarCause::Expand, now - 400.);
            } else {
                stack.toolbar.set(false, ToolbarCause::Collapse, now - 90.);
            }
        }
        Some("pile-hover") => {
            let front = stack.front_rect().expect("front card");
            stack.pointer(Some((front.left + 40., front.top + 40.)));
        }
        // A hovered saved recording above an unsaved card whose Save failed.
        Some("recording") => {
            stack.cards[0].entry.kind = captures_history::ArtifactKind::Video;
            stack.cards[0].clipboard = false;
            stack.cards[1].error =
                Some("Could not save: the Captures folder is not writable".into());
            stack.pointer(Some((150., 90.)));
        }
        // A recording card currently open in its editor: "In editor" pill and
        // ring, or "Show in editor" while the pointer sits on the pill.
        Some(select @ ("recording-in-editor" | "recording-show-in-editor")) => {
            stack.measure_pill(g, &Tokens::variant("dark", "mustard"));
            stack.cards[0].entry.kind = captures_history::ArtifactKind::Video;
            stack.cards[0].clipboard = false;
            stack.cards[0].presence = EditorPresence::new(true, now_ms());
            if select == "recording-show-in-editor" {
                let card = stack.card_rect(0).expect("card");
                let pill = stack.edit_rect(0, card);
                stack.pointer(Some((pill.left + 20., pill.top + 10.)));
            }
        }
        // Four cards in a 560 DIP window, scrolled one slot from the newest:
        // both cues show.
        Some("overflow") => {
            stack.height = 560.;
            stack.scroll = preview::THUMBNAIL_CARD_SLOT as f32;
        }
        // The pointer on the hovered card's Delete, or on Clear all: their
        // tooltips at rest.
        Some(select @ ("tooltip" | "clear-tip")) => {
            stack.pointer(Some((150., 90.)));
            let at = if select == "tooltip" {
                let hovered = stack.hovered.expect("a hovered card");
                let card = stack.card_rect(hovered).expect("card");
                stack
                    .top_controls(hovered, card)
                    .into_iter()
                    .find(|(hit, _)| matches!(hit, Hit::Delete(_)))
                    .map(|(_, r)| r)
                    .expect("Delete")
            } else {
                stack.clear_rect()
            };
            stack.pointer(Some((at.left + 4., at.top + 4.)));
            stack.tips = stack.tip_targets().map(Tip::settled);
        }
        // An editor shows the saved card: its "In editor" pill and ring, or
        // with the pointer on the pill, "Show in editor".
        Some(select @ ("in-editor" | "show-in-editor")) => {
            stack.measure_pill(g, &Tokens::variant("dark", "mustard"));
            stack.cards[0].presence = EditorPresence::new(true, now_ms());
            if select == "show-in-editor" {
                let card = stack.card_rect(0).expect("card");
                let pill = stack.edit_rect(0, card);
                stack.pointer(Some((pill.left + 20., pill.top + 10.)));
            }
        }
        // The pointer on Minimize, which reads "Collapse".
        Some("show-less") => {
            let at = stack.minimize_rect();
            stack.pointer(Some((at.left + 4., at.top + 4.)));
        }
        // The hovered newest card 160 ms into its Close: sliding and fading
        // out while its image streaks.
        Some("streak") => {
            stack.card_motion = CardMotion::resolve(&Tokens::variant("dark", "mustard"));
            let newest = stack.cards[last].entry.id.clone();
            stack.leave(&newest, ExitKind::Dismiss, 0., true);
            // Exits cannot start in the past.
            std::thread::sleep(std::time::Duration::from_millis(160));
        }
        // The newest card 90 ms into `thumbnail-arrive`: faded, lowered and
        // blurred.
        Some("arrive") => {
            stack.card_motion = CardMotion::resolve(&Tokens::variant("dark", "mustard"));
            let newest = stack.cards[last].entry.id.clone();
            stack.arrivals.insert(newest, now_ms() - 90.);
        }
        // The newest card inside its capture highlight's 1 s hold.
        Some("highlight") => {
            stack.card_motion = CardMotion::resolve(&Tokens::variant("dark", "mustard"));
            let newest = stack.cards[last].entry.id.clone();
            stack.highlights.insert(newest, now_ms());
        }
        // Keyboard focus on the first card's Edit, with no pointer: the card
        // shows its controls, the focus ring and Edit's tooltip.
        Some("focus") => {
            stack.focus = Some(Hit::Edit(0));
            stack.tips = stack.tip_targets().map(Tip::settled);
        }
        // Keyboard focus on the pile's Expand.
        Some("pile-focus") => {
            stack.stack.set_collapsed(true);
            stack.focus = Some(Hit::Expand);
        }
        // The newest card's file is out of the stack in each drag style:
        // the full frosted imprint, the dock fading out as its gap starts
        // to close (the older card sliding down) and the quiet well. The
        // frame paints about 100 ms after the fixture is built.
        Some(select @ ("file-drag" | "file-drag-dock" | "file-drag-well")) => {
            let (style, ago) = match select {
                "file-drag-dock" => (DragStyle::Dock, 200.),
                "file-drag-well" => (DragStyle::Well, 1_000.),
                _ => (DragStyle::Frosted, 1_000.),
            };
            let newest = stack.cards[last].entry.id.clone();
            stack.begin_drag_out(&newest, style, now_ms() - ago);
        }
        // A top-left stack whose middle card another app accepted, its
        // slot half closed: the older card below rises toward the top.
        Some("drag-close-top") => {
            let middle = stack.cards[1].entry.id.clone();
            let now = now_ms();
            stack.begin_drag_out(&middle, DragStyle::Frosted, now - 2_000.);
            stack.end_drag_out(&middle, DragEnd::Dropped, now - 230.);
        }
        // The oldest card carried 1.4 slots down a three-card stack: lifted
        // and above the card it passed, which has glided up.
        Some("reorder") => {
            let start = now_ms() - 600.;
            stack.begin_reorder(0, start);
            stack.reorder_pointer(1.4 * drag_style::SLOT_PITCH);
            for frame in 1..=37 {
                stack.reorder_frame(start + f64::from(frame) * 16.);
            }
            stack.reorder_frame(now_ms());
        }
        Some("pile" | "pile-top") | None => {}
        Some(_) => {
            stack.pointer(Some((150., 90.)));
        }
    }
    stack.sync_minimize(now_ms());
    stack.sync_cues();
    stack
}

/// `.icon-button::after` and `.thumbnail-stack-control[data-tooltip]::after`:
/// a `--glass-strong` chip with `--shadow-sm`, `--r-xs` corners and 4 × 7
/// padding around `--text-2xs` medium copy, 6 DIPs from its control, sliding
/// 2 DIPs toward it as it fades in (`preview_chrome::icon_tooltip_frame`).
fn paint_tip(
    dc: &ID2D1DeviceContext,
    g: &Gfx,
    t: &Tokens,
    label: &str,
    anchor: Rect,
    above: bool,
    progress: f32,
) -> Result<()> {
    let text = g.text_sized(t, label, t.n("text-2xs"), "weight-medium", None)?;
    let f = preview_chrome::icon_tooltip_frame(
        LogicalRect::new(
            anchor.left.into(),
            anchor.top.into(),
            (anchor.right - anchor.left).into(),
            (anchor.bottom - anchor.top).into(),
        ),
        text.width.into(),
        text.height.into(),
        above,
        progress.into(),
    );
    let r = rect(
        f.x as f32,
        f.y as f32,
        (f.x + f.width) as f32,
        (f.y + f.height) as f32,
    );
    let radius = t.n("r-xs");
    faded(dc, progress, || {
        gfx::shadow(dc, r, radius, t.shadow("shadow-sm"))?;
        gfx::fill_round(dc, r, radius, t.color("glass-strong"))?;
        gfx::text(
            dc,
            &text,
            r.left + preview_chrome::ICON_TOOLTIP_PADDING_X as f32,
            r.top + preview_chrome::ICON_TOOLTIP_PADDING_Y as f32,
            t.color("glass-text"),
        )
    })
}

/// Run `paint` masked to outside the rounded `r`, so a hollow card's shadow
/// only shows around it, as a CSS `box-shadow` does.
fn outside(
    dc: &ID2D1DeviceContext,
    (r, radius): (Rect, f32),
    paint: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let pad = 64.;
    let bounds = rect(r.left - pad, r.top - pad, r.right + pad, r.bottom + pad);
    unsafe {
        let factory = dc.GetFactory()?;
        let frame: ID2D1Geometry = factory.CreateRectangleGeometry(&bounds)?.cast()?;
        let card: ID2D1Geometry = factory
            .CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: radius,
                radiusY: radius,
            })?
            .cast()?;
        let hole =
            factory.CreateGeometryGroup(D2D1_FILL_MODE_ALTERNATE, &[Some(frame), Some(card)])?;
        let mut layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: bounds,
            geometricMask: std::mem::ManuallyDrop::new(Some(hole.cast()?)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.,
            ..Default::default()
        };
        dc.PushLayer(&layer, None::<&ID2D1Layer>);
        let result = paint();
        dc.PopLayer();
        // Release the mask reference the parameters own.
        std::mem::ManuallyDrop::drop(&mut layer.geometricMask);
        result
    }
}

/// The horizontal blur a Close streak shows for its pose's `blur`: shipping
/// steps through `#thumbnail-motion-blur-a/b/c` (`stdDeviation` 3.5, 8 and
/// 14 on x), each swapping in at its keyframe's midpoint as CSS does for
/// filters it cannot interpolate (GTK's `streak_step`). 0 before the first.
fn streak_blur(blur: f64) -> f32 {
    let mut previous = preview_chrome::HOVER_MEDIA_BLUR;
    let mut shown = 0.;
    for sigma in [3.5, 8., 14.] {
        if blur >= (previous + sigma) / 2. {
            shown = sigma;
        }
        previous = sigma;
    }
    shown as f32
}

/// `object-fit: cover` into the rounded `r`; hovered cards scale by 1.015
/// and blur by 2 px (`.thumbnail-card:hover img`), `filter` and `zoom` of
/// the way there. A Close streak stretches it by `stretch` about its centre
/// under a horizontal blur of standard deviation `streak` (shipping's
/// `feGaussianBlur stdDeviation="N 0"`), in place of the hover blur.
/// Without the blur effects (Wine) the image is drawn sharp.
fn cover(
    dc: &ID2D1DeviceContext,
    image: &ID2D1Bitmap1,
    (r, radius): (Rect, f32),
    (filter, zoom): (f32, f32),
    (stretch, streak): (f32, f32),
    media: Media,
) -> Result<()> {
    let size = unsafe { image.GetSize() };
    if size.width <= 0. || size.height <= 0. {
        return Ok(());
    }
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let mut k = (w / size.width).max(h / size.height);
    k *= (1. + (preview_chrome::HOVER_MEDIA_SCALE as f32 - 1.) * zoom) * media.scale;
    let kx = k * stretch;
    // A file drag's frost: one Gaussian per drag, its radius set only when
    // it changes, so Direct2D keeps the blurred image between frames.
    let frost = (media.blur > 0.05 && streak <= 0.)
        .then_some(media.cached)
        .flatten()
        .and_then(|(cell, set)| {
            let context = dc.as_raw() as usize;
            let mut cache = cell.borrow_mut();
            if cache.as_ref().is_none_or(|(owner, _)| *owner != context) {
                let effect = unsafe {
                    dc.CreateEffect(&CLSID_D2D1GaussianBlur)
                        .ok()
                        .inspect(|effect| {
                            effect.SetInput(0, image, true);
                            let _ = effect.SetValue(
                                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                                D2D1_PROPERTY_TYPE_ENUM,
                                &(D2D1_BORDER_MODE_HARD.0 as u32).to_le_bytes(),
                            );
                            let _ = effect.SetValue(
                                D2D1_PROPERTY_CACHED.0 as u32,
                                D2D1_PROPERTY_TYPE_BOOL,
                                &1u32.to_le_bytes(),
                            );
                        })
                };
                *cache = Some((context, effect));
                set.set(-1.);
            }
            Some((cache.as_ref()?.1.clone()?, set))
        });
    if let Some((effect, set)) = frost {
        // Image pixels: the brush scales the effect's output; the hover
        // blur, easing out, adds to the frost.
        let deviation = (media.blur + preview_chrome::HOVER_MEDIA_BLUR as f32 * filter) / k;
        let deviation = (deviation * 4.).round() / 4.;
        unsafe {
            if set.get() != deviation {
                effect.SetValue(
                    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                    D2D1_PROPERTY_TYPE_FLOAT,
                    &deviation.to_le_bytes(),
                )?;
                set.set(deviation);
            }
            let placed = Matrix3x2 {
                M11: k,
                M12: 0.,
                M21: 0.,
                M22: k,
                M31: r.left + (w - size.width * k) / 2.,
                M32: r.top + (h - size.height * k) / 2.,
            };
            let brush = dc.CreateImageBrush(
                &effect.cast::<ID2D1Image>()?,
                &D2D1_IMAGE_BRUSH_PROPERTIES {
                    sourceRectangle: rect(0., 0., size.width, size.height),
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                },
                Some(&D2D1_BRUSH_PROPERTIES {
                    opacity: media.opacity,
                    transform: placed,
                }),
            )?;
            dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
        }
        return Ok(());
    }
    let hovered = filter > 0. || streak > 0.;
    let placed = Matrix3x2 {
        M11: kx,
        M12: 0.,
        M21: 0.,
        M22: k,
        M31: r.left + (w - size.width * kx) / 2.,
        M32: r.top + (h - size.height * k) / 2.,
    };
    let shape = D2D1_ROUNDED_RECT {
        rect: r,
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        let blurred = hovered.then(|| -> Result<ID2D1Brush> {
            // Image pixels: the brush scales the effect's output.
            let (effect, deviation, border) = if streak > 0. {
                (
                    dc.CreateEffect(&CLSID_D2D1DirectionalBlur)?,
                    streak / kx,
                    D2D1_DIRECTIONALBLUR_PROP_BORDER_MODE.0,
                )
            } else {
                (
                    dc.CreateEffect(&CLSID_D2D1GaussianBlur)?,
                    preview_chrome::HOVER_MEDIA_BLUR as f32 * filter / k,
                    D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0,
                )
            };
            effect.SetInput(0, image, true);
            // Both effects' standard deviation is property 0.
            effect.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &deviation.to_le_bytes(),
            )?;
            effect.SetValue(
                border as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &(D2D1_BORDER_MODE_HARD.0 as u32).to_le_bytes(),
            )?;
            let brush = dc.CreateImageBrush(
                &effect.cast::<ID2D1Image>()?,
                &D2D1_IMAGE_BRUSH_PROPERTIES {
                    sourceRectangle: rect(0., 0., size.width, size.height),
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                },
                Some(&D2D1_BRUSH_PROPERTIES {
                    opacity: 1.,
                    transform: placed,
                }),
            )?;
            brush.cast()
        });
        let brush = match blurred {
            Some(Ok(brush)) => brush,
            _ => {
                let brush = dc.CreateBitmapBrush(
                    image,
                    Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    }),
                    None,
                )?;
                brush.SetTransform(&placed);
                brush.cast()?
            }
        };
        brush.SetOpacity(media.opacity);
        dc.FillRoundedRectangle(&shape, &brush);
    }
    Ok(())
}

/// How a card's media draws under a file drag's pose: its frost radius in DIPs (with the drag's cached effect),
/// opacity and scale about its centre.
#[derive(Clone, Copy)]
struct Media<'a> {
    blur: f32,
    opacity: f32,
    scale: f32,
    cached: Option<(&'a FrostCache, &'a Cell<f32>)>,
}

/// The imprint's recess and edge: the well's `--glass-veil` fill with its
/// inner shadow, then the 1 DIP hairline inside the edge.
pub(crate) fn paint_well(
    dc: &ID2D1DeviceContext,
    t: &Tokens,
    (r, radius): (Rect, f32),
    pose: CardPose,
) -> Result<()> {
    let well = pose.well as f32;
    if well > 0. {
        let veil = |a: f32| D2D1_COLOR_F {
            r: 10. / 255.,
            g: 10. / 255.,
            b: 14. / 255.,
            a,
        };
        gfx::fill_round(
            dc,
            r,
            radius,
            veil(drag_style::WELL_FILL_OPACITY as f32 * well),
        )?;
        // `inset 0 0 3px`: bands inside the edge fading inward.
        let blur = drag_style::WELL_INNER_SHADOW_BLUR as f32;
        let steps = blur.ceil().max(1.) as usize;
        let total = drag_style::WELL_INNER_SHADOW_OPACITY as f32 * well;
        for step in 0..steps {
            let falloff = 1. - step as f32 / steps as f32;
            let alpha = total * falloff * 2. / (steps as f32 + 1.);
            let band = blur / steps as f32;
            let from = -band * (step as f32 + 1.);
            gfx::ring(
                dc,
                r,
                radius,
                from,
                from + band,
                D2D1_COLOR_F {
                    r: 0.,
                    g: 0.,
                    b: 0.,
                    a: alpha,
                },
            )?;
        }
    }
    let hairline = pose.hairline as f32;
    if hairline > 0. {
        let width = drag_style::HAIRLINE_WIDTH as f32;
        let color = t.color_alpha("glass-text", drag_style::HAIRLINE_OPACITY as f32 * hairline);
        gfx::ring(dc, r, radius, -width, 0., color)?;
    }
    Ok(())
}

/// The well's "out" glyph: a faint white disc with the arrow stroked in
/// `--glass-text`, centred and scaled by the pose and `size` (1 on a card;
/// Preferences' demo cards draw it smaller).
pub(crate) fn paint_glyph(
    dc: &ID2D1DeviceContext,
    g: &Gfx,
    t: &Tokens,
    r: Rect,
    pose: CardPose,
    size: f32,
) -> Result<()> {
    let glyph = pose.glyph as f32;
    if glyph <= 0. {
        return Ok(());
    }
    let s = pose.glyph_scale as f32 * size;
    let (cx, cy) = ((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
    let d = drag_style::GLYPH_DIAMETER as f32 * s / 2.;
    gfx::fill_round(
        dc,
        rect(cx - d, cy - d, cx + d, cy + d),
        d,
        D2D1_COLOR_F {
            r: 1.,
            g: 1.,
            b: 1.,
            a: drag_style::GLYPH_DISC_OPACITY as f32 * glyph,
        },
    )?;
    let side = drag_style::GLYPH_SIZE as f32 * s;
    let scale = side / 24.;
    gfx::path(
        dc,
        &g.factory,
        drag_style::GLYPH_PATH,
        false,
        (cx - side / 2., cy - side / 2., scale),
        drag_style::GLYPH_STROKE as f32 * scale,
        t.color_alpha("glass-text", drag_style::GLYPH_OPACITY as f32 * glyph),
    )
}

/// Dust chips over card `r` (`thumbnail-dust-layer`), from the atlas
/// [`dust_chips`] built: each rises, turns and fades from the dust origin
/// under a clip that opens from the card's `radius`-rounded rect past the
/// card (`thumbnail-dust-clip`). A chip is a sharp piece of `surface` (the
/// card as it looked, card-sized in DIPs) until the ash front reaches it, so
/// the card breaks apart only there, then turns into its blurred chip as it
/// flies (`DustVisual::ash`). The update notice's restart exit crumbles the
/// same way.
pub(crate) fn draw_dust(
    dc: &ID2D1DeviceContext,
    (chips, surface): (&ID2D1Bitmap1, &ID2D1Bitmap1),
    particles: &[DustParticle],
    r: Rect,
    (elapsed, frame): (f64, preview_motion::DustFrame),
    radius: f32,
) -> Result<()> {
    if frame.layer_opacity <= 0. {
        return Ok(());
    }
    let mut base = Matrix3x2::identity();
    unsafe { dc.GetTransform(&mut base) };
    let columns = dust_columns(particles.len());
    let cell = dust_cell(particles);
    let pad = preview_motion::DUST_LAYER_PAD as f32;
    let open = pad * frame.clip_open as f32;
    let corner = radius * (1. - frame.clip_open as f32);
    let clip = rect(r.left - open, r.top - open, r.right + open, r.bottom + open);
    // Open, the clip is a plain rectangle (from 70 %, while survivors
    // slide): a scissor clip draws the same without the mask layer's
    // offscreen pass each frame.
    let mut layer = (frame.clip_open < 1.).then(|| D2D1_LAYER_PARAMETERS1 {
        contentBounds: clip,
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.,
        ..Default::default()
    });
    unsafe {
        if let Some(layer) = layer.as_mut() {
            let mask = dc
                .GetFactory()?
                .CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT {
                    rect: clip,
                    radiusX: corner,
                    radiusY: corner,
                })?;
            layer.geometricMask = std::mem::ManuallyDrop::new(Some(mask.cast()?));
            dc.PushLayer(layer, None::<&ID2D1Layer>);
        } else {
            dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        // The card's pixels for pieces drawn through rounded corners.
        let pieces = dc
            .CreateBitmapBrush(
                surface,
                Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                }),
                None,
            )
            .ok();
        // Gooey necks between pieces breaking off, under the pieces.
        for pair in preview_motion::dust_neighbours(particles) {
            let Some(neck) = preview_motion::dust_bridge_at(particles, pair, elapsed) else {
                continue;
            };
            let (sw, sh) = (neck.source_width as f32, neck.source_height as f32);
            let (sx, sy) = (neck.width as f32 / sw, neck.height as f32 / sh);
            let (sin, cos) = (neck.rotate as f32).to_radians().sin_cos();
            // Stretch, rotate clockwise, then move to the neck's centre.
            let m = Matrix3x2 {
                M11: sx * cos,
                M12: sx * sin,
                M21: -sy * sin,
                M22: sy * cos,
                M31: r.left + neck.x as f32 - pad,
                M32: r.top + neck.y as f32 - pad,
            } * base;
            dc.SetTransform(&m);
            let (l, t) = (neck.source_left as f32, neck.source_top as f32);
            dc.DrawBitmap(
                surface,
                Some(&rect(-sw / 2., -sh / 2., sw / 2., sh / 2.)),
                (neck.opacity * frame.layer_opacity) as f32,
                D2D1_INTERPOLATION_MODE_LINEAR,
                Some(&rect(l, t, l + sw, t + sh)),
                None,
            );
        }
        for (i, particle) in particles.iter().enumerate() {
            let visual = preview_motion::dust_visual_at(particle, elapsed);
            let alpha = (visual.opacity * frame.layer_opacity) as f32;
            if alpha <= 0. {
                continue;
            }
            let (w, h) = (particle.width as f32, particle.height as f32);
            let (sin, cos) = (visual.rotate as f32).to_radians().sin_cos();
            let s = visual.scale as f32;
            // Scale, rotate clockwise, then move to the chip's centre.
            let m = Matrix3x2 {
                M11: s * cos,
                M12: s * sin,
                M21: -s * sin,
                M22: s * cos,
                M31: r.left + (particle.left + visual.dx) as f32 - pad + w / 2.,
                M32: r.top + (particle.top + visual.dy) as f32 - pad + h / 2.,
            } * base;
            dc.SetTransform(&m);
            let (x, y) = dust_chip_origin(i, columns, cell);
            let (fw, fh) = (w + 2. * DUST_CHIP_PAD, h + 2. * DUST_CHIP_PAD);
            let ash = visual.ash as f32;
            let blurred = alpha * (2. * ash).min(1.);
            if blurred > 0. {
                dc.DrawBitmap(
                    chips,
                    Some(&rect(-fw / 2., -fh / 2., fw / 2., fh / 2.)),
                    blurred,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    Some(&rect(x, y, x + fw, y + fh)),
                    None,
                );
            }
            let sharp = alpha * (2. * (1. - ash)).min(1.);
            if sharp > 0. {
                // Past the cell (inside the card), so resting pieces leave
                // no seams between them.
                let bleed = preview_motion::DUST_PIECE_BLEED as f32;
                let size = surface.GetSize();
                let (sx, sy) = (particle.source_left as f32, particle.source_top as f32);
                let (l, t) = ((sx - bleed).max(0.), (sy - bleed).max(0.));
                let (r2, b2) = (
                    (sx + w + bleed).min(size.width),
                    (sy + h + bleed).min(size.height),
                );
                if r2 > l && b2 > t {
                    let piece = rect(
                        l - sx - w / 2.,
                        t - sy - h / 2.,
                        r2 - sx - w / 2.,
                        b2 - sy - h / 2.,
                    );
                    let round = visual.round as f32 * w.min(h) / 2.;
                    if round <= 0. {
                        dc.DrawBitmap(
                            surface,
                            Some(&piece),
                            sharp,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            Some(&rect(l, t, r2, b2)),
                            None,
                        );
                    } else if let Some(brush) = &pieces {
                        // Breaking away, its corners round off: the card's
                        // pixels at this piece, through a rounded rect.
                        brush.SetOpacity(sharp);
                        brush.SetTransform(&Matrix3x2::translation(-sx - w / 2., -sy - h / 2.));
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: piece,
                                radiusX: round,
                                radiusY: round,
                            },
                            brush,
                        );
                    }
                }
            }
        }
        dc.SetTransform(&base);
        if let Some(layer) = layer.as_mut() {
            dc.PopLayer();
            // Release the mask reference the parameters own.
            std::mem::ManuallyDrop::drop(&mut layer.geometricMask);
        } else {
            dc.PopAxisAlignedClip();
        }
    }
    Ok(())
}

/// Columns of the square-ish chip atlas.
fn dust_columns(count: usize) -> usize {
    ((count as f64).sqrt().ceil() as usize).max(1)
}

/// One atlas cell: the largest chip, its blur fringe and the gutter.
fn dust_cell(particles: &[DustParticle]) -> (f32, f32) {
    let largest =
        |side: fn(&DustParticle) -> f64| particles.iter().map(side).fold(0., f64::max) as f32;
    let extra = 2. * DUST_CHIP_PAD + DUST_CHIP_GUTTER;
    (largest(|p| p.width) + extra, largest(|p| p.height) + extra)
}

/// The top left of chip `index`'s fringe in the atlas, in DIPs.
fn dust_chip_origin(index: usize, columns: usize, (w, h): (f32, f32)) -> (f32, f32) {
    let half = DUST_CHIP_GUTTER / 2.;
    (
        (index % columns) as f32 * w + half,
        (index / columns) as f32 * h + half,
    )
}

/// Every chip of a dissolving card, filtered once into one bitmap at
/// `scale` (macOS `DustTextures`): its slice of the `card`-sized card's
/// `object-fit: cover`, `radius`-rounded image under a black `shade` (a
/// preview's hover `brightness(.5)`), then `blur(2px)` into a transparent
/// fringe. Slices are cut before the blur, so each chip gets soft edges of
/// its own. Without the blur effect (Wine) the chips stay sharp.
pub(crate) fn dust_chips(
    dc: &ID2D1DeviceContext,
    image: &ID2D1Bitmap1,
    particles: &[DustParticle],
    (card_w, card_h, radius): (f32, f32, f32),
    shade: f32,
    scale: f32,
) -> Result<ID2D1Bitmap1> {
    let size = unsafe { image.GetSize() };
    if particles.is_empty() || size.width <= 0. || size.height <= 0. {
        return Err(Error::empty());
    }
    let columns = dust_columns(particles.len());
    let cell = dust_cell(particles);
    let rows = particles.len().div_ceil(columns);
    let px = D2D_SIZE_U {
        width: (columns as f32 * cell.0 * scale).ceil() as u32,
        height: (rows as f32 * cell.1 * scale).ceil() as u32,
    };
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96. * scale,
        dpiY: 96. * scale,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
        colorContext: std::mem::ManuallyDrop::new(None),
    };
    let k = (card_w / size.width).max(card_h / size.height);
    let placed = Matrix3x2 {
        M11: k,
        M12: 0.,
        M21: 0.,
        M22: k,
        M31: (card_w - size.width * k) / 2.,
        M32: (card_h - size.height * k) / 2.,
    };
    let card = D2D1_ROUNDED_RECT {
        rect: rect(0., 0., card_w, card_h),
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        // A context of our own: the window's is mid-draw on its surface.
        // Keep 96 DPI and carry display scaling in the world transform, as
        // `gfx::paint_clipped` does.
        let ctx = dc
            .GetDevice()?
            .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        let scale_m = Matrix3x2::scale(scale, scale);
        let slices = ctx.CreateBitmap(px, None, 0, &props)?;
        ctx.SetTarget(&slices);
        ctx.SetDpi(96., 96.);
        let brush = ctx.CreateBitmapBrush(
            image,
            Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
            }),
            None,
        )?;
        brush.SetTransform(&placed);
        let shade = ctx.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 0.,
                g: 0.,
                b: 0.,
                a: shade,
            },
            None,
        )?;
        ctx.BeginDraw();
        ctx.Clear(Some(&D2D1_COLOR_F::default()));
        for (i, p) in particles.iter().enumerate() {
            let (x, y) = dust_chip_origin(i, columns, cell);
            let (left, top) = (p.source_left as f32, p.source_top as f32);
            // Card coordinates, moved so this slice lands inside its fringe.
            ctx.SetTransform(
                &(Matrix3x2::translation(x + DUST_CHIP_PAD - left, y + DUST_CHIP_PAD - top)
                    * scale_m),
            );
            ctx.PushAxisAlignedClip(
                &rect(left, top, left + p.width as f32, top + p.height as f32),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
            ctx.FillRoundedRectangle(&card, &brush);
            ctx.FillRoundedRectangle(&card, &shade);
            ctx.PopAxisAlignedClip();
        }
        ctx.EndDraw(None, None)?;
        let blurred = (|| -> Result<ID2D1Bitmap1> {
            let effect = ctx.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            effect.SetInput(0, &slices, true);
            // `slices` is already at `scale` pixels per DIP and `ctx` is at
            // 96 DPI, so the blur kernel radius is in target pixels.
            let deviation = DUST_CHIP_BLUR * scale;
            effect.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &deviation.to_le_bytes(),
            )?;
            let chips = ctx.CreateBitmap(px, None, 0, &props)?;
            ctx.SetTarget(&chips);
            ctx.BeginDraw();
            ctx.Clear(Some(&D2D1_COLOR_F::default()));
            ctx.SetTransform(&Matrix3x2::identity());
            ctx.DrawImage(
                &effect.cast::<ID2D1Image>()?,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            ctx.EndDraw(None, None)?;
            Ok(chips)
        })();
        ctx.SetTarget(None);
        Ok(blurred.unwrap_or(slices))
    }
}

enum Done {
    Saved(String, std::result::Result<String, String>),
    Deleted(String, std::result::Result<(), String>),
    DragPrepared(
        String,
        u64,
        std::result::Result<crate::drag::Payload, String>,
    ),
}

struct Previews {
    hwnd: HWND,
    stack: Stack,
    g: Gfx,
    tokens: Tokens,
    scale: f32,
    px: (u32, u32),
    /// Where `place_window` put the window (x, y, width, height in
    /// pixels): it moves there with the next committed frame.
    moving: Option<(i32, i32, i32, i32)>,
    target: Option<(
        IDCompositionTarget,
        IDCompositionVisual2,
        IDCompositionSurface,
    )>,
    options: crate::Options,
    root: PathBuf,
    sender: Sender<Done>,
    results: Receiver<Done>,
    tracking: bool,
    /// Ticks [`Self::motion_tick`] once per display refresh while the stack
    /// moves.
    clock: FrameClock,
    /// `WS_EX_TRANSPARENT` is set: clicks pass through and `POLL_TIMER` runs.
    passthrough: bool,
    /// The display the stack sits on, chosen when a card arrives.
    monitor: windows::Win32::Graphics::Gdi::HMONITOR,
    /// Hidden while New Capture or a countdown is open.
    suppressed: bool,
    /// The stack's display, for carrying the pile on it.
    bounds: Option<preview::ThumbnailMonitorBounds>,
    /// Where the pile was carried this session, and the corner it now
    /// opens toward; forgotten once the stack empties (shipping's
    /// session-only dragged origin).
    dragged: Option<(
        preview::ThumbnailStackOrigin,
        captures_settings::MiniPreviewPlacement,
    )>,
    /// Cached Preferences placement, so placement changes immediately move an
    /// open stack and clear any session-dragged origin.
    placement: captures_settings::MiniPreviewPlacement,
    /// Cached Include mini previews in captures setting.
    include_in_captures: bool,
    /// Cached Preferences drag style, kept up to date via `settings_changed`
    /// so drag start avoids reading settings from disk.
    drag_style: DragStyle,
    /// Monotonic generation for pre-prepared drag exports per card.
    drag_serial: u64,
    /// Pre-prepared file export + drag icon per live card id (`None` while
    /// preparation is in flight), so drags start immediately without blocking
    /// on file copy or PNG decode.
    prepared: HashMap<String, (u64, Option<Arc<crate::drag::Payload>>)>,
    /// A press on the pile: where in the window (DIPs) and on the screen
    /// (px), and whether it moved far enough to carry instead of expand.
    carry: Option<Carry>,
    /// A press on an expanded card's image: its id and where on the screen
    /// (px), until it moves far enough to reorder the card or drag its file,
    /// or lets go.
    drag_press: Option<(String, POINT)>,
    /// The card being carried to reorder it, and where the press was on the
    /// screen (px).
    reorder_press: Option<(String, POINT)>,
    /// The card whose file drag is preparing or running.
    dragging: Option<String>,
    /// The prepared file, waiting for the drag loop outside the borrow.
    drag_ready: Option<Arc<crate::drag::Payload>>,
    /// `live::copies()` when a card's capture was copied, so a later copy
    /// from an editor or History ends its "Copied to clipboard".
    copy: u64,
    /// Whether `AddClipboardFormatListener` is currently registered on `hwnd`
    /// (only while at least one card shows "Copied to clipboard").
    clipboard_listening: bool,
    /// Show mini previews is off: the stack stays hidden, keeping its cards
    /// for when previews come back, without a surface or timers.
    off: bool,
}

#[derive(Clone, Copy)]
struct Carry {
    press: (f64, f64),
    screen: POINT,
    carrying: bool,
    /// The last pointer sample (px) and its time, for the lean.
    last: (POINT, f64),
}

/// Shipping `THUMBNAIL_STACK_DRAG_THRESHOLD_PX`: past it a press on the pile
/// carries it instead of expanding.
const CARRY_THRESHOLD: f64 = 8.;

static HAS_ACTIVE_CARDS: AtomicBool = AtomicBool::new(false);
static ACTIVE_CARDS: std::sync::LazyLock<Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

/// Whether a live mini preview card currently exists for `id`. Safe to call
/// from background editor workers to skip scaling frames with no visible card.
pub fn has_card(id: &str) -> bool {
    if !HAS_ACTIVE_CARDS.load(Ordering::Relaxed) {
        return false;
    }
    ACTIVE_CARDS.lock().is_ok_and(|cards| cards.contains(id))
}

fn set_active_cards<'a>(ids: impl IntoIterator<Item = &'a str>) {
    if let Ok(mut cards) = ACTIVE_CARDS.lock() {
        cards.clear();
        for id in ids {
            cards.insert(id.to_owned());
        }
        HAS_ACTIVE_CARDS.store(!cards.is_empty(), Ordering::Relaxed);
    }
}

thread_local! {
    static PREVIEWS: RefCell<Option<Previews>> = const { RefCell::new(None) };
}

/// The cards' History artifacts in stack order, for an update restart.
pub fn ids() -> Vec<String> {
    PREVIEWS.with(|p| {
        p.try_borrow()
            .ok()
            .and_then(|p| p.as_ref().map(|p| p.stack.stack.ids().to_vec()))
            .unwrap_or_default()
    })
}

/// Close the stack's window and keep its captures, for reopening its cards
/// on a new renderer (`live` after a lost device).
pub fn close() {
    set_active_cards(std::iter::empty());
    let previews = PREVIEWS.with(|p| p.try_borrow_mut().ok()?.take());
    if let Some(previews) = previews {
        PRESENCE_WINDOW.set(0);
        unsafe {
            let _ = UiaReturnRawElementProvider(previews.hwnd, WPARAM(0), LPARAM(0), None);
            if previews.clipboard_listening {
                let _ = RemoveClipboardFormatListener(previews.hwnd);
            }
            crate::drag::revoke_target(previews.hwnd);
            let _ = DestroyWindow(previews.hwnd);
        }
    }
}

/// A file drag is over the stack at screen `point` (px), or left it: true
/// when it is one of the stack's own cards, which the stack takes back as a
/// drop and shows in the slot under the pointer meanwhile. The OLE loop
/// calls this while the stack is not borrowed.
fn drag_over(point: Option<POINT>) -> bool {
    PREVIEWS.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else {
            return false;
        };
        p.as_mut().is_some_and(|p| p.drag_over(point))
    })
}

/// Close the stack's window once its last card has gone and nothing moves,
/// so it stops holding the shared renderer and the idle tray can release
/// the device (with the stack holding it, one saved capture kept it, ~70 MB
/// private and ~65 wakeups/s, for the rest of the session). An emptied stack
/// already forgets its collapse and carried position; the next card opens a
/// new window, as the first one did.
pub fn close_if_empty() {
    let empty = PREVIEWS.with(|p| {
        p.try_borrow().ok().is_some_and(|p| {
            p.as_ref()
                .is_some_and(|p| p.stack.cards.is_empty() && !p.moving() && p.dragging.is_none())
        })
    });
    if empty && !crate::capture::active() && !crate::recorder::active() {
        close();
    }
}

/// History Restore: bring a screenshot back as a card, expanding a collapsed
/// stack so the restored capture is immediately visible.
pub fn restore(options: &crate::Options, entry: &HistoryEntry) {
    let root = options
        .history_root
        .clone()
        .unwrap_or_else(captures_app::default_history_root);
    let dir = root.join(&entry.id);
    let preview = dir.join(captures_history::HISTORY_PREVIEW_FILE);
    let original = matches!(entry.kind, captures_history::ArtifactKind::Screenshot)
        .then(|| dir.join(captures_history::HISTORY_IMAGE_FILE));
    show(options, entry, &preview, original.as_deref(), false, false);
    PREVIEWS.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else {
            return;
        };
        let Some(previews) = p.as_mut() else { return };
        if previews.stack.collapsed() && !previews.stack.cards.is_empty() {
            previews.stack.reduced = crate::appearance::reduced_motion();
            previews.stack.set_collapsed(false);
            let _ = previews.relayout();
            previews.animate();
        }
    });
}

/// Remove a card whose capture was deleted in Capture History.
pub fn remove_by_id(id: &str) {
    PREVIEWS.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else {
            return;
        };
        let Some(previews) = p.as_mut() else { return };
        let Some(index) = previews.stack.cards.iter().position(|c| c.entry.id == id) else {
            return;
        };
        previews.stack.remove(index);
        previews.prune_prepared();
        let _ = previews.relayout();
        previews.animate();
    });
}

/// Clear all cards after Capture History's Delete all succeeded.
pub fn clear_from_history() {
    PREVIEWS.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else {
            return;
        };
        let Some(previews) = p.as_mut() else { return };
        if previews.stack.cards.is_empty() {
            return;
        }
        while !previews.stack.cards.is_empty() {
            previews.stack.remove(0);
        }
        previews.prune_prepared();
        let _ = previews.relayout();
    });
}

/// Sync a capture's exported path when saved from Capture History.
pub fn update_saved_path(id: &str, path: &str) {
    PREVIEWS.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else {
            return;
        };
        let Some(previews) = p.as_mut() else { return };
        let Some(card) = previews.stack.cards.iter_mut().find(|c| c.entry.id == id) else {
            return;
        };
        card.entry.saved_path = Some(path.to_owned());
        previews.prepare_card_drag(id.to_owned(), None);
        let _ = previews.render();
    });
}

/// Add a saved screenshot's card. `clipboard` is whether auto-copy put it
/// on the clipboard; `copy_failed` is whether auto-copy failed. Does nothing
/// when mini previews are off.
pub fn show(
    options: &crate::Options,
    entry: &HistoryEntry,
    preview: &std::path::Path,
    original: Option<&std::path::Path>,
    clipboard: bool,
    copy_failed: bool,
) {
    let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
    if !settings.show_mini_previews {
        return;
    }
    let before = panel_uia::watch(panel_uia::Window::Previews);
    let result = PREVIEWS.with(|p| -> Result<()> {
        let mut p = p.borrow_mut();
        if p.is_none() {
            *p = Some(Previews::new(options, &settings)?);
        }
        let previews = p.as_mut().ok_or_else(Error::empty)?;
        let image = captures_history::load_mini_preview_image(preview, original).ok();
        let g = previews.g.clone();
        previews.stack.reduced = crate::appearance::reduced_motion();
        previews.stack.push(&g, entry.clone(), image.as_ref());
        // A card arriving under a resting pointer waits for it to move before
        // showing hover chrome (`CardHoverLock`).
        previews.stack.hover_lock.lock();
        if let Some(card) = previews
            .stack
            .cards
            .iter_mut()
            .find(|c| c.entry.id == entry.id)
        {
            card.copy_failed = copy_failed && !clipboard;
        }
        set_active_cards(previews.stack.cards.iter().map(|c| c.entry.id.as_str()));
        previews.sync_presence();
        if previews.stack.carried.is_none() && previews.reorder_press.take().is_some() {
            let _ = unsafe { ReleaseCapture() };
        }
        previews.prepare_card_drag(entry.id.clone(), image);
        previews.prune_prepared();
        if clipboard {
            previews.set_clipboard(&entry.id);
        }
        // Previews are on (checked above), even before `settings_changed`
        // hears it.
        previews.off = false;
        previews.place_on_pointer_monitor()?;
        previews.animate();
        Ok(())
    });
    if let Err(error) = result {
        eprintln!("Could not show the mini preview: {error}");
    }
    panel_uia::raise(panel_uia::Window::Previews, before);
}

/// Every capture an open screenshot or recording editor currently shows.
fn open_editor_ids() -> Vec<String> {
    let mut ids = crate::editor::ids();
    ids.extend(crate::recording::ids());
    ids
}

/// An editor opened, closed or changed which captures it shows: refresh the
/// cards' "In editor" pills once the caller returns. Editors call this with
/// their windows borrowed, when `editor::ids` and `recording::ids` read
/// nothing, so the stack reads them from its own message.
pub fn sync_presence() {
    let hwnd = PRESENCE_WINDOW.get();
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as _)), WM_APP_PRESENCE, WPARAM(0), LPARAM(0));
        }
    }
}

thread_local! {
    /// The stack's window while it exists, for [`sync_presence`] to post to
    /// whether or not the stack is borrowed.
    static PRESENCE_WINDOW: Cell<isize> = const { Cell::new(0) };
}

/// The stack's parts for UI Automation, while it exists.
pub fn uia_snapshot() -> Option<panel_uia::Snapshot> {
    PREVIEWS.with(|p| {
        let p = p.try_borrow().ok()?;
        let previews = p.as_ref()?;
        Some(panel_uia::Snapshot {
            hwnd: previews.hwnd,
            scale: previews.scale,
            size: (CARD_W + 2. * PAD, previews.stack.height),
            name: "Captures Previews",
            // Clicks never take focus (shipping's `focusable(false)` window);
            // assistive tech can still move keyboard focus here.
            focusable: true,
            items: {
                let focused = previews.stack.focus.map(Stack::uia_key);
                let mut items = previews.stack.uia_items();
                for item in &mut items {
                    item.focused = Some(item.key) == focused;
                }
                items
            },
        })
    })
}

/// Invoke a card button or Clear all through the click path, or move
/// keyboard focus to one.
pub fn uia_act(key: u32, act: panel_uia::Act) -> Option<()> {
    let hwnd = PREVIEWS.with(|p| {
        let mut p = p.try_borrow_mut().ok()?;
        let previews = p.as_mut()?;
        let Some(hit) = Stack::uia_hit(key) else {
            return Some(None);
        };
        Some(match act {
            panel_uia::Act::Invoke => {
                previews.run(hit);
                None
            }
            panel_uia::Act::Focus => {
                previews.stack.focus = Some(hit);
                let _ = previews.render();
                previews.animate();
                Some(previews.hwnd)
            }
            _ => None,
        })
    })?;
    // Outside the borrow: activating sends WM_SETFOCUS here.
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(hwnd));
        }
    }
    Some(())
}

/// Hide the stack while capture UI is open, unless shipping's Include mini
/// previews in captures keeps it.
pub fn set_suppressed(suppressed: bool) {
    PREVIEWS.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else {
            return;
        };
        let Some(previews) = p.as_mut() else { return };
        if previews.suppressed == suppressed {
            return;
        }
        previews.suppressed = suppressed;
        previews.sync_visibility();
    });
}

/// Upload a mini preview card's bitmap, cover-cropping images larger than the
/// 2× card box (568 × 320) so 4K captures do not pin 33 MB VRAM each or blur
/// at 4K on hover/drag, while tall and wide captures keep full sharpness.
fn card_bitmap(g: &Gfx, image: &image::RgbaImage) -> Result<ID2D1Bitmap1> {
    let (w, h) = image.dimensions();
    if w > captures_history::MINI_PREVIEW_WIDTH || h > captures_history::MINI_PREVIEW_HEIGHT {
        let covered = captures_history::cover_thumbnail(
            image,
            captures_history::MINI_PREVIEW_WIDTH,
            captures_history::MINI_PREVIEW_HEIGHT,
        );
        crate::capture::bitmap(g, &covered)
    } else {
        crate::capture::bitmap(g, image)
    }
}

/// An open screenshot editor's canvas for this capture: its card shows the
/// edit as it happens.
pub fn show_edited(id: &str, image: &image::RgbaImage) {
    PREVIEWS.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else {
            return;
        };
        let Some(previews) = p.as_mut() else { return };
        let Some(index) = previews.stack.cards.iter().position(|c| c.entry.id == id) else {
            return;
        };
        let Ok(bitmap) = card_bitmap(&previews.g, image) else {
            return;
        };
        previews.stack.cards[index].image = Some(bitmap);
        if let Err(error) = previews.render() {
            eprintln!("Could not redraw the mini previews: {error}");
        }
    });
}

/// The editor saved a draft or export for `id`: refresh its pre-prepared drag
/// export in the background so the next drag carries the latest edits.
pub fn refresh_drag(id: &str) {
    PREVIEWS.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else {
            return;
        };
        let Some(previews) = p.as_mut() else { return };
        if previews.stack.cards.iter().any(|c| c.entry.id == id) {
            previews.prepare_card_drag(id.to_owned(), None);
        }
    });
}

/// Settings changed elsewhere: redraw the stack in the saved appearance and
/// accent. Turning Show mini previews off hides it now, as GTK does; its
/// cards stay for when previews come back, but the hidden stack gives up its
/// surface and stops its pointer poll and frame clock.
pub fn settings_changed(settings: &captures_settings::AppSettings) {
    PREVIEWS.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else {
            return;
        };
        let Some(previews) = p.as_mut() else { return };
        previews.drag_style = settings.mini_preview_drag_style;
        previews.tokens =
            crate::appearance::tokens(previews.options.appearance.as_deref(), settings);
        let off = !settings.show_mini_previews;
        let toggled = off != previews.off;
        let placement_changed = settings.mini_preview_placement != previews.placement;
        let include_changed =
            settings.include_mini_previews_in_captures != previews.include_in_captures;
        previews.placement = settings.mini_preview_placement;
        previews.include_in_captures = settings.include_mini_previews_in_captures;
        if off || placement_changed {
            previews.dragged = None;
        }
        if toggled {
            previews.off = off;
            if off {
                previews.set_passthrough(false);
                previews.clock.stop();
                previews.target = None;
            } else if !previews.stack.cards.is_empty()
                && let Err(error) = previews.place_window()
            {
                eprintln!("Could not show the mini previews again: {error}");
            }
        } else if placement_changed
            && !previews.off
            && !previews.stack.cards.is_empty()
            && let Err(error) = previews.place_window()
        {
            eprintln!("Could not move the mini previews: {error}");
        }
        if let Err(error) = previews.render() {
            eprintln!("Could not restyle the mini previews: {error}");
        }
        // Shown again only once drawn where it belongs.
        if toggled || include_changed {
            previews.sync_visibility();
        }
        previews.animate();
    });
}

impl Previews {
    fn new(options: &crate::Options, settings: &captures_settings::AppSettings) -> Result<Self> {
        let tokens = crate::appearance::tokens(options.appearance.as_deref(), settings);
        let g = Gfx::shared(&tokens)?;
        let hwnd = unsafe { window()? };
        crate::drag::register_target(hwnd, drag_over);
        PRESENCE_WINDOW.set(hwnd.0 as isize);
        let (sender, results) = channel();
        Ok(Self {
            hwnd,
            stack: {
                let mut stack = Stack::new(settings.mini_preview_placement);
                stack.motion = Transition::PreviewStackFly
                    .resolve(&tokens)
                    .zip(Transition::PreviewStackFan.resolve(&tokens));
                stack.card_motion = CardMotion::resolve(&tokens);
                stack.motion_tokens = Some(tokens.clone());
                stack.measure_pill(&g, &tokens);
                stack.reduced = crate::appearance::reduced_motion();
                stack
            },
            g,
            tokens,
            scale: 1.,
            px: (0, 0),
            moving: None,
            target: None,
            options: options.clone(),
            root: options
                .history_root
                .clone()
                .unwrap_or_else(captures_app::default_history_root),
            sender,
            results,
            tracking: false,
            clock: FrameClock::new(hwnd),
            passthrough: false,
            monitor: Default::default(),
            suppressed: false,
            bounds: None,
            dragged: None,
            placement: settings.mini_preview_placement,
            include_in_captures: settings.include_mini_previews_in_captures,
            drag_style: settings.mini_preview_drag_style,
            drag_serial: 0,
            prepared: HashMap::new(),
            carry: None,
            drag_press: None,
            reorder_press: None,
            dragging: None,
            drag_ready: None,
            copy: 0,
            clipboard_listening: false,
            off: !settings.show_mini_previews,
        })
    }

    fn set_clipboard_listening(&mut self, active: bool) {
        if active == self.clipboard_listening {
            return;
        }
        if active {
            self.clipboard_listening = unsafe { AddClipboardFormatListener(self.hwnd) }.is_ok();
        } else {
            let _ = unsafe { RemoveClipboardFormatListener(self.hwnd) };
            self.clipboard_listening = false;
        }
    }

    fn set_clipboard(&mut self, id: &str) {
        self.copy = crate::live::copies();
        let mut any = false;
        for card in &mut self.stack.cards {
            card.clipboard = card.entry.id == id;
            if card.clipboard {
                card.copy_failed = false;
            }
            any |= card.clipboard;
        }
        self.set_clipboard_listening(any);
    }

    /// Move the stack to the display under the pointer, where the capture
    /// was taken.
    fn place_on_pointer_monitor(&mut self) -> Result<()> {
        // A carried pile stays where it was put for the session.
        if self.dragged.is_none() || self.monitor.is_invalid() {
            unsafe {
                let mut cursor = POINT::default();
                let _ = GetCursorPos(&mut cursor);
                self.monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            }
        }
        self.place()
    }

    /// Size and place the window with `thumbnail_geometry` on its display,
    /// draw it there, then show or hide it, so a stack shown again never
    /// flashes its previous frame.
    fn place(&mut self) -> Result<()> {
        self.place_window()?;
        let drawn = self.render();
        self.sync_visibility();
        drawn
    }

    /// Size the window and its surface for `thumbnail_geometry` without
    /// re-deciding visibility, which reads the settings file: a carried
    /// pile moves on every pointer move and stays shown. The window moves
    /// with the next [`Self::render`], right before its frame is committed:
    /// moving it first showed the previous frame in the moved window, so a
    /// bottom-anchored stack that shrank (a card dropped into another app
    /// or closed) jumped down a slot, cutting off its newest card, for a
    /// frame.
    fn monitor_bounds(
        monitor: windows::Win32::Graphics::Gdi::HMONITOR,
    ) -> (preview::ThumbnailMonitorBounds, f64) {
        unsafe {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let scale = dx.max(96) as f64 / 96.;
            let (work, full) = (info.rcWork, info.rcMonitor);
            (
                preview::ThumbnailMonitorBounds {
                    work_x: work.left,
                    work_y: work.top,
                    work_width: (work.right - work.left) as u32,
                    work_height: (work.bottom - work.top) as u32,
                    full_x: full.left,
                    full_y: full.top,
                    full_width: (full.right - full.left) as u32,
                    full_height: (full.bottom - full.top) as u32,
                    scale_factor: scale,
                },
                scale,
            )
        }
    }

    fn place_window(&mut self) -> Result<()> {
        unsafe {
            let (bounds, scale) = Self::monitor_bounds(self.monitor);
            // A carried pile opens toward the corner it was carried to.
            let placement = match self.dragged {
                Some((_, placement)) => placement,
                None => {
                    captures_settings::load(&self.options.settings_file)
                        .unwrap_or_default()
                        .mini_preview_placement
                }
            };
            let origin = self.dragged.map(|(origin, _)| origin);
            let count = self.stack.cards.len();
            let geometry = preview::thumbnail_geometry(
                bounds,
                count,
                self.stack.collapsed(),
                origin,
                placement,
            );
            self.bounds = Some(bounds);
            // The collapsed frame reports a bottom anchor; the pile still
            // peeks and opens toward its corner.
            self.stack.top = placement.is_top();
            self.stack.right = placement.is_right();
            self.stack.gravity = preview::collapsed_stack_gravity(bounds, count, origin, placement);
            self.stack.height = geometry.height as f32;
            self.scale = scale as f32;
            let px = (
                (preview::THUMBNAIL_WIDTH * scale).round() as u32,
                (geometry.height * scale).round() as u32,
            );
            // Where the pile's own window sits, so the fly inside a list's
            // taller frame starts and lands there.
            let pile = preview::thumbnail_geometry(bounds, count, true, origin, placement);
            self.stack.pile_y =
                Some(((pile.y * scale).round() - (geometry.y * scale).round()) as f32 / self.scale);
            self.moving = Some((
                (geometry.x * scale).round() as i32,
                (geometry.y * scale).round() as i32,
                px.0 as i32,
                px.1 as i32,
            ));
            if (px != self.px || self.target.is_none()) && !self.off {
                let dcomp = self.g.dcomp.clone().ok_or_else(Error::empty)?;
                let surface = self.g.surface(px.0, px.1)?;
                let (target, visual) = match self.target.take() {
                    Some((target, visual, _)) => (target, visual),
                    None => {
                        let target = dcomp.CreateTargetForHwnd(self.hwnd, true)?;
                        let visual = dcomp.CreateVisual()?;
                        target.SetRoot(&visual)?;
                        (target, visual)
                    }
                };
                visual.SetContent(&surface)?;
                self.target = Some((target, visual, surface));
                self.px = px;
            }
        }
        // Turned off, nothing draws: move the hidden window now.
        if self.target.is_none() {
            self.position()?;
        }
        Ok(())
    }

    /// Move the window where `place_window` put it.
    fn position(&mut self) -> Result<()> {
        let Some((x, y, w, h)) = self.moving.take() else {
            return Ok(());
        };
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w,
                h,
                // Capture UI is open: a stack Include mini previews in
                // captures keeps on screen moves under the topmost overlay
                // rather than re-raising above it (a hover's collapse
                // relayouts as the overlay takes the pointer).
                if self.suppressed {
                    SWP_NOACTIVATE | SWP_NOREDRAW | SWP_NOZORDER
                } else {
                    SWP_NOACTIVATE | SWP_NOREDRAW
                },
            )
        }
    }

    fn sync_visibility(&mut self) {
        let settings = captures_settings::load(&self.options.settings_file).unwrap_or_default();
        let visible = preview::stack_should_be_visible(
            self.stack.cards.len(),
            self.suppressed,
            settings.show_mini_previews,
            settings.include_mini_previews_in_captures,
        );
        if !visible {
            self.set_passthrough(false);
            unsafe {
                let _ = KillTimer(Some(self.hwnd), PRESENCE_TIMER);
            }
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        if visible {
            self.sync_presence();
        }
    }

    fn render(&mut self) -> Result<()> {
        if self.target.is_none() {
            return Ok(());
        }
        self.stack.sync_cues();
        self.stack.sync_focus();
        self.stack.sync_just_opened();
        self.stack.sync_hover(now_ms());
        self.stack.sync_minimize(now_ms());
        self.stack.sync_tips(&self.tokens, crate::tooltip::now_ms());
        let Some((_, _, surface)) = &self.target else {
            return Ok(());
        };
        let (stack, g, t) = (&self.stack, &self.g, &self.tokens);
        let drawn = gfx::draw_surface(surface, self.px, (self.scale, self.scale), 0., |dc| {
            stack.paint(dc, g, t)
        });
        // The window moves with the frame drawn for it; one that failed to
        // draw still moves.
        let moved = self.position();
        drawn?;
        moved?;
        unsafe { self.g.dcomp.as_ref().ok_or_else(Error::empty)?.Commit() }
    }

    /// The stack changed size: refit, or hide once it is empty.
    fn relayout(&mut self) -> Result<()> {
        set_active_cards(self.stack.cards.iter().map(|c| c.entry.id.as_str()));
        if self.stack.cards.is_empty() {
            // An emptied stack forgets where its pile was carried.
            self.dragged = None;
            // Nothing is left to click through to: stop the pointer poll.
            self.set_passthrough(false);
            self.sync_visibility();
            // Release the hidden composition surface until a new capture arrives.
            if let Some((_, visual, _)) = self.target.take() {
                let _ = unsafe { visual.SetContent(None) };
                if let Some(dcomp) = &self.g.dcomp {
                    let _ = unsafe { dcomp.Commit() };
                }
                self.g.release_unused();
            }
            return Ok(());
        }
        self.place()
    }

    fn run(&mut self, hit: Hit) {
        if matches!(hit, Hit::CueUp | Hit::CueDown) {
            self.stack.reduced = crate::appearance::reduced_motion();
            self.stack
                .scroll_slots(if hit == Hit::CueUp { -1 } else { 1 });
            let _ = self.render();
            self.animate();
            return;
        }
        if matches!(hit, Hit::Minimize | Hit::Expand) {
            self.stack.reduced = crate::appearance::reduced_motion();
            self.stack.set_collapsed(hit == Hit::Minimize);
            // Expanding grows the frame first; collapsing keeps it until the
            // pile lands, then shrinks to the pile (`motion_tick`).
            if hit == Hit::Expand || !self.stack.animating() {
                let _ = self.relayout();
            } else {
                let _ = self.render();
            }
            self.animate();
            return;
        }
        self.stack.reduced = crate::appearance::reduced_motion();
        let Some(index) = hit.card() else {
            // Clear all: dismiss every card; History keeps them.
            self.stack.clear_all();
            let _ = self.relayout();
            self.animate();
            return;
        };
        let Some(card) = self.stack.cards.get(index) else {
            return;
        };
        if card.busy {
            return;
        }
        let (id, saved_path) = (card.entry.id.clone(), card.entry.saved_path.clone());
        let recording = card.recording();
        // Each action starts without the last one's message (`setError("")`).
        self.stack.cards[index].error = None;
        match hit {
            Hit::Close(_) => {
                self.stack.leave(&id, ExitKind::Dismiss, 0., true);
                let _ = self.relayout();
                self.animate();
                return;
            }
            // Unsaved captures only dismiss, as dust like any Delete; a saved
            // file goes to the Recycle Bin first (shipping `trash_artifact`).
            // History keeps both.
            Hit::Delete(_) if saved_path.is_none() => {
                self.stack.leave(&id, ExitKind::Dust, 0., true);
                let _ = self.relayout();
                self.animate();
                return;
            }
            Hit::Delete(_) => {
                self.stack.cards[index].busy = true;
                let (root, sender, hwnd) = (self.root.clone(), self.sender.clone(), self.hwnd);
                let hwnd = hwnd.0 as isize;
                std::thread::spawn(move || {
                    let result = captures_app::execute(captures_app::Request::TrashPreview {
                        root,
                        id: id.clone(),
                        saved_path: saved_path.map(PathBuf::from),
                    })
                    .map(drop)
                    .map_err(|e| e.to_string());
                    let _ = sender.send(Done::Deleted(id, result));
                    post(hwnd);
                });
            }
            // While present, the pill brings that editor forward.
            Hit::Edit(_) => {
                let opened = if recording {
                    crate::recording::open(&self.options, &id)
                } else {
                    crate::editor::open(&self.options, &id)
                };
                match opened {
                    Ok(()) => {
                        if !self.stack.cards[index].presence.phase().present() {
                            self.stack.just_opened = Some(id.clone());
                        }
                        self.sync_presence();
                        self.animate();
                    }
                    Err(error) => self.stack.cards[index].error = Some(error.message()),
                }
            }
            Hit::Copy(_) if !recording => {
                let fallback = self
                    .root
                    .join(&id)
                    .join(captures_history::HISTORY_IMAGE_FILE);
                let path = captures_app::screenshot_media_path(&self.root, &id, &fallback);
                match crate::live::copy_png(&path) {
                    Ok(()) => {
                        self.set_clipboard(&id);
                        self.stack.hot = None;
                    }
                    Err(error) => {
                        self.stack.cards[index].copy_failed = true;
                        self.stack.cards[index].error = Some(error);
                    }
                }
            }
            Hit::Save(_) if saved_path.is_some() => {
                if let Err(error) = crate::history::reveal(saved_path.as_deref().unwrap_or("")) {
                    self.stack.cards[index].error = Some(error);
                }
            }
            Hit::Save(_) => {
                let settings =
                    captures_settings::load(&self.options.settings_file).unwrap_or_default();
                self.stack.cards[index].busy = true;
                let (root, sender) = (self.root.clone(), self.sender.clone());
                let hwnd = self.hwnd.0 as isize;
                let directory = PathBuf::from(settings.output_directory);
                // A recording saves its video, a screenshot its image in
                // the chosen format.
                let request = if recording {
                    captures_app::Request::SaveRecording {
                        root,
                        id: id.clone(),
                        directory,
                    }
                } else {
                    captures_app::Request::SaveScreenshot {
                        root,
                        id: id.clone(),
                        directory,
                        format: settings.screenshot_format,
                    }
                };
                std::thread::spawn(move || {
                    let result = captures_app::execute(request);
                    let result = match result {
                        Ok(captures_app::Response::Saved { path, .. }) => {
                            Ok(path.to_string_lossy().into_owned())
                        }
                        Ok(_) => Err("unexpected response".into()),
                        Err(error) => Err(error.to_string()),
                    };
                    let _ = sender.send(Done::Saved(id, result));
                    post(hwnd);
                });
            }
            Hit::Copy(_)
            | Hit::Card(_)
            | Hit::ClearAll
            | Hit::Minimize
            | Hit::Expand
            | Hit::CueUp
            | Hit::CueDown => {}
        }
        let _ = self.render();
    }

    /// Let clicks through the window, polling the pointer until it is back
    /// over the stack, or take them again.
    fn set_passthrough(&mut self, on: bool) {
        // A card's drag keeps the window solid so its file can come back:
        // the imprint takes no pointer, and a click-through window is no
        // drop target.
        let on = on && self.dragging.is_none();
        if self.passthrough == on {
            return;
        }
        self.passthrough = on;
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let flag = WS_EX_TRANSPARENT.0 as isize;
            SetWindowLongPtrW(
                self.hwnd,
                GWL_EXSTYLE,
                if on { style | flag } else { style & !flag },
            );
            if on {
                SetTimer(Some(self.hwnd), POLL_TIMER, 50, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), POLL_TIMER);
            }
        }
    }

    /// The pointer in client DIPs, or `None` outside the window.
    fn cursor(&self) -> Option<(f32, f32)> {
        let mut p = POINT::default();
        let mut client = RECT::default();
        unsafe {
            GetCursorPos(&mut p).ok()?;
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut p);
            GetClientRect(self.hwnd, &mut client).ok()?;
        }
        (p.x >= client.left && p.x < client.right && p.y >= client.top && p.y < client.bottom)
            .then(|| (p.x as f32 / self.scale, p.y as f32 / self.scale))
    }

    fn poll(&mut self) {
        match self.cursor() {
            Some((x, y)) if !self.stack.solid(x, y) => {}
            // Back over the stack, or gone: Windows sends mouse input again.
            at => {
                self.set_passthrough(false);
                if self.stack.pointer(at) {
                    let _ = self.render();
                    self.animate();
                }
            }
        }
    }

    /// Follow the open editors: a card's pill grows when one shows it and
    /// shrinks, then lingers as the Edit icon, when it closes. Runs when an
    /// editor reports a change, the clipboard changes, or a leave, linger or
    /// clipboard retry falls due.
    fn sync_presence(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), PRESENCE_TIMER);
        }
        if self.stack.cards.is_empty() {
            self.set_clipboard_listening(false);
            return;
        }
        self.stack.reduced = crate::appearance::reduced_motion();
        let now = now_ms();
        let mut changed = self.stack.sync_presence(&open_editor_ids(), now);
        // Another copy, here or in another app, replaced the copied
        // capture: drop "Copied to clipboard" and bring Copy back.
        let copied = self.stack.cards.iter().any(|card| card.clipboard);
        let owned = copied
            .then(|| crate::live::owns_clipboard(self.copy))
            .flatten();
        if owned == Some(false) {
            for card in &mut self.stack.cards {
                card.clipboard = false;
            }
            changed = true;
        }
        self.set_clipboard_listening(self.stack.cards.iter().any(|card| card.clipboard));
        // Wake once the next leave or linger ends; ask the clipboard again
        // shortly when the resident app was busy.
        let retry =
            (copied && owned.is_none() && crate::live::resident()).then_some(CLIPBOARD_RETRY_MS);
        let due = self
            .stack
            .next_presence_change(now)
            .map(|ms| ms.ceil() as u32 + 1);
        if let Some(ms) = due.into_iter().chain(retry).min() {
            unsafe { SetTimer(Some(self.hwnd), PRESENCE_TIMER, ms, None) };
        }
        if changed {
            let _ = self.render();
            self.animate();
        }
    }

    /// The stack's motion or a tooltip fade still runs.
    fn moving(&self) -> bool {
        self.stack.animating()
            || self
                .stack
                .tips_animating(&self.tokens, crate::tooltip::now_ms())
    }

    /// Tick the frame clock while anything moves. Calls on every mouse move
    /// (a carry, a reorder, a file over the stack) only keep it running;
    /// frames come at the display's pace, not the pointer's.
    fn animate(&self) {
        if self.moving() && !self.off {
            self.clock.start(self.monitor);
        }
    }

    /// The pointer moved while the pile is pressed: past the threshold the
    /// press carries the pile so it stays under the pointer, re-anchoring
    /// to the nearest corner (`move_collapsed_stack`) while the rear cards
    /// lean with the carry.
    fn carry_move(&mut self) {
        let Some(mut carry) = self.carry else {
            return;
        };
        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        let under = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        let (bounds, scale) = if !under.is_invalid() && under != self.monitor {
            self.monitor = under;
            let (bounds, scale) = Self::monitor_bounds(under);
            self.bounds = Some(bounds);
            (bounds, scale)
        } else if let Some(bounds) = self.bounds {
            (bounds, f64::from(self.scale))
        } else {
            return;
        };
        let travel = f64::from(cursor.x - carry.screen.x)
            .hypot(f64::from(cursor.y - carry.screen.y))
            / scale;
        if !carry.carrying {
            if travel < CARRY_THRESHOLD {
                return;
            }
            carry.carrying = true;
            self.stack.reduced = crate::appearance::reduced_motion();
            self.stack.sway = Some(DragSway::default());
        }
        let now = now_ms();
        let (last, at) = carry.last;
        if let Some(sway) = self.stack.sway.as_mut() {
            let dt = if now > at {
                now - at
            } else {
                preview_motion::DRAG_SWAY_DEFAULT_DT_MS
            };
            sway.tick(
                f64::from(cursor.x - last.x) / scale,
                f64::from(cursor.y - last.y) / scale,
                dt,
                self.stack.reduced,
            );
        }
        carry.last = (cursor, now);
        self.carry = Some(carry);
        let placement = self.dragged.map_or_else(
            || {
                captures_settings::load(&self.options.settings_file)
                    .unwrap_or_default()
                    .mini_preview_placement
            },
            |(_, placement)| placement,
        );
        let (x, y) = (f64::from(cursor.x) / scale, f64::from(cursor.y) / scale);
        let moved = preview::move_collapsed_stack(
            bounds,
            self.stack.cards.len(),
            x - carry.press.0,
            y - carry.press.1,
            placement,
        );
        self.dragged = Some(moved);
        // Only the window follows each pointer sample; the pile's lean
        // repaints once per frame on the frame clock, not on every mouse
        // move as well.
        let _ = self.place_window();
        self.animate();
    }

    /// The press on the pile ended: a carry keeps the pile where it was
    /// put (no expand); its lean settles on the frame timer.
    fn carry_end(&mut self) -> bool {
        let carried = self.carry.take().is_some_and(|carry| carry.carrying);
        if carried {
            self.animate();
        }
        carried
    }

    fn motion_tick(&mut self) {
        // Non-activating preview windows do not take keyboard focus during a
        // direct reorder carry, so poll Escape while carrying.
        if self.reorder_press.is_some() && unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) } < 0 {
            self.reorder_press = None;
            self.stack.reorder_cancel(now_ms());
            let _ = unsafe { ReleaseCapture() };
            self.stack.pressed = None;
            let _ = self.render();
            self.animate();
            return;
        }
        // The carried pile's lean eases back when the pointer holds still
        // or lets go.
        if let Some(sway) = self.stack.sway.as_mut() {
            let now = now_ms();
            let at = self.carry.map_or(now - 16., |carry| carry.last.1);
            if now - at >= 16. {
                sway.tick(0., 0., (now - at).min(48.), self.stack.reduced);
                if let Some(carry) = self.carry.as_mut() {
                    carry.last.1 = now;
                }
            }
            if self.carry.is_none() && sway.settled() {
                self.stack.sway = None;
            }
        }
        // Finished exits leave and the window shrinks to the smaller stack;
        // the pointer and click-through follow the new layout.
        if self.stack.prune_exits() {
            self.prune_prepared();
            if self.stack.carried.is_none() && self.reorder_press.take().is_some() {
                let _ = unsafe { ReleaseCapture() };
            }
            let _ = self.relayout();
            self.rearm();
        }
        let now = now_ms();
        // A landed carry commits the new order; hover re-arms where the
        // pointer is.
        if self.stack.reorder_frame(now) {
            self.rearm();
        }
        // A file drag's end has played: a dropped card leaves with its slot
        // already closed, so the window shrinks without anything moving.
        match self.stack.prune_imprints(now) {
            Some(true) => {
                self.prune_prepared();
                let _ = self.relayout();
                self.rearm();
            }
            Some(false) => self.rearm(),
            None => {}
        }
        // Shrink a landed collapse back to the pile's own frame as soon as the
        // fly settles, instead of waiting out unrelated animations (like the
        // 4.5 s capture highlight), so dragging the pile uses collapsed coordinates.
        if self.carry.is_none()
            && self.stack.collapsed()
            && self.stack.progress() >= 1.
            && self.stack.pile_y.is_some_and(|y| y.abs() > 0.5)
        {
            let _ = self.relayout();
        }
        let _ = self.render();
        if self.moving() {
            return;
        }
        self.clock.stop();
        // A landed pile shrinks its frame to the pile.
        if self.stack.collapsed() {
            let _ = self.relayout();
        }
    }

    /// Pre-prepare `id`'s file export and drag image off the UI thread so
    /// starting a drag does not wait on disk copy or PNG decoding.
    fn prepare_card_drag(&mut self, id: String, preview: Option<image::RgbaImage>) {
        self.drag_serial = self.drag_serial.wrapping_add(1);
        let serial = self.drag_serial;
        self.prepared.insert(id.clone(), (serial, None));
        let (root, sender, hwnd) = (self.root.clone(), self.sender.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let _ = sender.send(Done::DragPrepared(
                id.clone(),
                serial,
                crate::drag::prepare_with_image(&root, &id, preview),
            ));
            post(hwnd);
        });
    }

    fn prune_prepared(&mut self) {
        self.prepared
            .retain(|id, _| self.stack.cards.iter().any(|c| c.entry.id == *id));
    }

    fn post_drag(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_APP_PREVIEW_DRAG, WPARAM(0), LPARAM(0));
        }
    }

    fn finish(&mut self) {
        let mut layout_dirty = false;
        while let Ok(done) = self.results.try_recv() {
            match done {
                Done::Saved(id, result) => {
                    layout_dirty = true;
                    let mut saved = false;
                    if let Some(card) = self.stack.cards.iter_mut().find(|c| c.entry.id == id) {
                        card.busy = false;
                        match result {
                            Ok(path) => {
                                card.entry.saved_path = Some(path);
                                card.saved = true;
                                saved = true;
                            }
                            Err(error) => card.error = Some(error),
                        }
                    }
                    if saved {
                        self.prepare_card_drag(id, None);
                    }
                    crate::history::with_history(|h| h.reload());
                }
                Done::Deleted(id, result) => {
                    layout_dirty = true;
                    let index = self.stack.cards.iter().position(|c| c.entry.id == id);
                    match (index, result) {
                        (Some(index), Ok(())) => {
                            self.stack.cards[index].busy = false;
                            if self.reorder_press.take().is_some() {
                                let _ = unsafe { ReleaseCapture() };
                            }
                            if self.stack.stack.ids().contains(&id) && !self.stack.exiting(index) {
                                self.stack.leave(&id, ExitKind::Dust, 0., true);
                            }
                        }
                        (Some(index), Err(error)) => {
                            self.stack.cards[index].busy = false;
                            self.stack.cards[index].error = Some(error);
                        }
                        (None, _) => {}
                    }
                    crate::history::with_history(|h| h.reload());
                }
                Done::DragPrepared(id, serial, result) => {
                    if self
                        .prepared
                        .get(&id)
                        .is_none_or(|(current, _)| *current != serial)
                    {
                        continue;
                    }
                    let active = self.dragging.as_deref() == Some(id.as_str());
                    match result {
                        Ok(payload) => {
                            let payload = Arc::new(payload);
                            self.prepared.insert(id, (serial, Some(payload.clone())));
                            if active && self.drag_ready.is_none() {
                                if crate::drag::button_down() {
                                    self.drag_ready = Some(payload);
                                    self.post_drag();
                                } else {
                                    self.end_drag(None);
                                }
                            }
                        }
                        Err(error) => {
                            self.prepared.remove(&id);
                            if active {
                                self.end_drag(Some(Err(error)));
                            }
                        }
                    }
                }
            }
        }
        if layout_dirty {
            let _ = self.relayout();
            self.animate();
        }
    }

    /// Hover and click-through follow the pointer again.
    fn rearm(&mut self) {
        let at = self.cursor();
        self.stack.pointer(at);
        self.set_passthrough(!at.is_some_and(|(x, y)| self.stack.solid(x, y)));
    }

    /// The press on a card's image moved past the drag threshold: its slot
    /// eases into the Preferences drag style's imprint and the OLE drag
    /// starts immediately when the pre-prepared file is ready (or as soon
    /// as the in-flight preparation completes). A drag that begins over the
    /// stack departs from the slot under the pointer.
    fn begin_drag(&mut self, id: String) {
        self.drag_press = None;
        self.reorder_press = None;
        self.stack.pressed = None;
        // The OLE drag loop takes the mouse itself.
        let _ = unsafe { ReleaseCapture() };
        let Some(card) = self.stack.cards.iter_mut().find(|c| c.entry.id == id) else {
            return;
        };
        card.error = None;
        self.dragging = Some(id.clone());
        // The drag finds the stack's drop target only while the window
        // takes the pointer.
        self.set_passthrough(false);
        self.stack.reduced = crate::appearance::reduced_motion();
        self.stack.begin_drag_out(&id, self.drag_style, now_ms());
        let departing = self.cursor().map(|(_, y)| y);
        self.stack.set_drag_out_departing(&id, departing);
        let _ = self.render();
        self.animate();
        match self.prepared.get(&id).and_then(|(_, ready)| ready.clone()) {
            Some(payload) => {
                self.drag_ready = Some(payload);
                self.post_drag();
            }
            None if self.prepared.contains_key(&id) => {}
            None => self.prepare_card_drag(id, None),
        }
    }

    /// A card's file drag is over the stack at screen `point`, or left it
    /// (`None`): the card shows again in the slot it would land in.
    fn drag_over(&mut self, point: Option<POINT>) -> bool {
        let Some(id) = self.dragging.clone() else {
            return false;
        };
        let y = point.map(|mut p| {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut p);
            }
            p.y as f32 / self.scale
        });
        // The frame clock draws the change at the display's next refresh;
        // OLE calls this on every pointer move and every few milliseconds
        // while it holds still.
        if self.stack.hover_drag_out(&id, y, now_ms()) {
            self.animate();
        }
        true
    }

    /// The file drag ended (`Some(Ok)`), failed (`Some(Err)`) or was let
    /// go before it began (`None`). A drop another app accepted fades the
    /// imprint and closes its slot, then the card leaves (`motion_tick`);
    /// any other end brings the card back, and a drop back on this stack
    /// brings it back into the slot under the pointer. Click-through re-arms
    /// now; hover once the card is back at rest.
    fn end_drag(&mut self, result: Option<std::result::Result<crate::drag::Outcome, String>>) {
        let Some(id) = self.dragging.take() else {
            return;
        };
        self.drag_ready = None;
        if let (Some(card), Some(Err(error))) = (
            self.stack.cards.iter_mut().find(|c| c.entry.id == id),
            &result,
        ) {
            card.error = Some(error.clone());
        }
        self.stack.reduced = crate::appearance::reduced_motion();
        // A card already leaving keeps its exit.
        let live = self.stack.stack.ids().contains(&id);
        // The stack's own drop target taking the drop is a drop on the
        // stack, even if the pointer left it before the drag returned.
        let (accepted, result_point) = match &result {
            Some(Ok(outcome)) => (
                outcome.accepted,
                Some(outcome.own_drop.unwrap_or(outcome.point)),
            ),
            _ => (false, None),
        };
        let outcome = match result {
            Some(Ok(outcome)) if live => {
                let landing = match outcome.own_drop {
                    Some(_) => preview::PreviewDropLanding::PreviewStack,
                    None => crate::drag::landing(outcome.point, Some(self.hwnd)),
                };
                Some(preview::preview_drag_outcome(outcome.accepted, landing))
            }
            _ => None,
        };
        // A drop back on this stack (not an Esc/right-click cancel while
        // hovering it) moves the card to the slot under the pointer, as a
        // reorder would.
        let landed = accepted
            && outcome == Some(preview::PreviewDragOutcome::Reject)
            && result_point.is_some_and(|mut p| {
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut p);
                }
                let y = p.y as f32 / self.scale;
                self.stack.land_drag_out(&id, y, now_ms())
            });
        if !landed {
            self.stack.end_drag_out(&id, drag_end(outcome), now_ms());
        }
        self.rearm();
        let _ = self.render();
        self.animate();
    }

    fn handle(&mut self, msg: u32, _wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let point = |lp: LPARAM, scale: f32| {
            (
                (lp.0 & 0xffff) as i16 as f32 / scale,
                ((lp.0 >> 16) & 0xffff) as i16 as f32 / scale,
            )
        };
        match msg {
            WM_PAINT => unsafe {
                let _ = ValidateRect(Some(self.hwnd), None);
            },
            WM_ERASEBKGND => return Some(LRESULT(1)),
            // Clicks never take focus from the app the user is in.
            WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_MOUSEMOVE => {
                if !self.tracking {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    self.tracking = unsafe { TrackMouseEvent(&mut track) }.is_ok();
                }
                let mut cursor = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut cursor);
                }
                let since = |press: POINT, scale: f32| {
                    (
                        f64::from(cursor.x - press.x) / f64::from(scale),
                        f64::from(cursor.y - press.y) / f64::from(scale),
                    )
                };
                // A carried card follows the pointer up and down; leaving
                // its column hands the gesture to the file drag.
                if let Some((id, press)) = self.reorder_press.clone() {
                    if self.stack.carried.is_none() {
                        self.reorder_press = None;
                        let _ = unsafe { ReleaseCapture() };
                    } else if unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) } < 0 {
                        self.reorder_press = None;
                        self.stack.reorder_cancel(now_ms());
                        let _ = unsafe { ReleaseCapture() };
                        self.stack.pressed = None;
                        let _ = self.render();
                        self.animate();
                        return Some(LRESULT(0));
                    } else {
                        let (x, y) = point(lp, self.scale);
                        if self.stack.reorder_escapes(x, y) {
                            self.stack.reorder_cancel(now_ms());
                            self.begin_drag(id);
                        } else {
                            // The carry moves on the frame timer (`reorder_frame`);
                            // a paint per mouse move would only repeat the last one.
                            self.stack.reorder_pointer(since(press, self.scale).1);
                            self.animate();
                        }
                        return Some(LRESULT(0));
                    }
                }
                // A mostly vertical press reorders; otherwise past the system
                // drag threshold it drags the file.
                if let Some((id, press)) = self.drag_press.clone() {
                    let (dx, dy) = since(press, self.scale);
                    let count = self.stack.stack.ids().len();
                    match drag_style::press_intent(dx, dy, count) {
                        Some(PressIntent::Reorder) if self.stack.can_reorder() => {
                            if let Some(index) =
                                self.stack.cards.iter().position(|c| c.entry.id == id)
                            {
                                let now = now_ms();
                                self.drag_press = None;
                                self.stack.reduced = crate::appearance::reduced_motion();
                                self.stack.begin_reorder(index, now);
                                self.stack.reorder_pointer(dy);
                                self.stack.reorder_frame(now);
                                self.reorder_press = Some((id, press));
                                let _ = self.render();
                                self.animate();
                                return Some(LRESULT(0));
                            }
                            self.drag_press = None;
                        }
                        Some(_) if crate::drag::beyond_threshold(press, cursor) => {
                            self.begin_drag(id);
                            return Some(LRESULT(0));
                        }
                        _ => {}
                    }
                }
                if self.carry.is_some() {
                    self.carry_move();
                    if self.carry.is_some_and(|carry| carry.carrying) {
                        return Some(LRESULT(0));
                    }
                }
                let (x, y) = point(lp, self.scale);
                if self.stack.pointer(Some((x, y))) {
                    let _ = self.render();
                    self.animate();
                }
                if !self.stack.solid(x, y) {
                    self.set_passthrough(true);
                }
            }
            // The wheel scrolls a stack taller than its window, like
            // shipping's scrolling `<main>`. Ignore while carrying a card so
            // slots do not slide out from under the pointer.
            WM_MOUSEWHEEL => {
                if self.reorder_press.is_some() {
                    return Some(LRESULT(0));
                }
                let notches = f32::from((_wp.0 >> 16) as u16 as i16) / 120.;
                self.stack.reduced = crate::appearance::reduced_motion();
                if self.stack.wheel(-notches * WHEEL_STEP) {
                    self.stack.pointer(self.cursor());
                    let _ = self.render();
                    self.animate();
                }
            }
            // Another window took the mouse mid-press (a carry ends where
            // it is).
            WM_CAPTURECHANGED => {
                self.drag_press = None;
                // A carry cut short glides home.
                if self.reorder_press.take().is_some() {
                    self.stack.reorder_cancel(now_ms());
                    self.animate();
                }
                let _ = self.carry_end();
                self.stack.pressed = None;
                self.rearm();
                let _ = self.render();
            }
            WM_RBUTTONDOWN => {
                if self.reorder_press.take().is_some() {
                    self.stack.reorder_cancel(now_ms());
                    let _ = unsafe { ReleaseCapture() };
                    self.stack.pressed = None;
                    let _ = self.render();
                    self.animate();
                    return Some(LRESULT(0));
                }
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.stack.pressed = None;
                if self.stack.pointer(None) {
                    let _ = self.render();
                    self.animate();
                }
            }
            WM_SETCURSOR => {
                // Windows sends this before the WM_MOUSEMOVE that updates
                // `hot`, so hit-test where the pointer is now.
                let mut p = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut p);
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut p);
                }
                let at = (p.x as f32 / self.scale, p.y as f32 / self.scale);
                // The first event over the pile starts its fan.
                if self.stack.pointer(Some(at)) {
                    let _ = self.render();
                    self.animate();
                }
                // Shipping's `cursor: grab` over a card's draggable image, as
                // on macOS and GTK; Windows has no grab cursor, so the hand
                // stands in, as in the editor. Capture keeps it for a carry.
                let grab = |i: usize| self.stack.cards.get(i).is_some_and(|c| !c.busy);
                let cursor = match self.stack.hot {
                    None => IDC_ARROW,
                    Some(Hit::Card(i)) if !grab(i) => IDC_ARROW,
                    Some(_) => IDC_HAND,
                };
                unsafe {
                    SetCursor(LoadCursorW(None, cursor).ok());
                }
                return Some(LRESULT(1));
            }
            WM_LBUTTONDOWN => {
                let (x, y) = point(lp, self.scale);
                self.stack.pressed = self.stack.hit(x, y);
                let mut screen = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut screen);
                }
                // An expanded card's image is the file drag source.
                if let Some(Hit::Card(index)) = self.stack.pressed
                    && let Some(card) = self.stack.cards.get(index)
                    && !card.busy
                    && self.dragging.is_none()
                {
                    self.drag_press = Some((card.entry.id.clone(), screen));
                }
                if self.stack.pressed == Some(Hit::Expand) {
                    // Store press relative to the collapsed pile's own frame
                    // top so dragging before the expanded frame shrinks never
                    // jumps upward by `pile_top()`.
                    let press_y = (f64::from(y) - f64::from(self.stack.pile_top())).max(0.);
                    self.carry = Some(Carry {
                        press: (f64::from(x), press_y),
                        screen,
                        carrying: false,
                        last: (screen, now_ms()),
                    });
                }
                unsafe { SetCapture(self.hwnd) };
                let _ = self.render();
            }
            WM_LBUTTONUP => {
                let (x, y) = point(lp, self.scale);
                self.drag_press = None;
                // Letting a carried card go glides it into its new slot; the
                // order commits once it lands (`motion_tick`).
                if self.reorder_press.take().is_some() {
                    self.stack.reorder_drop(now_ms());
                    let _ = unsafe { ReleaseCapture() };
                    self.stack.pressed = None;
                    let _ = self.render();
                    self.animate();
                    return Some(LRESULT(0));
                }
                // Clear the carry before releasing capture, whose
                // WM_CAPTURECHANGED would otherwise end it too.
                let carried = self.carry_end();
                let _ = unsafe { ReleaseCapture() };
                let pressed = self.stack.pressed.take();
                let hit = self.stack.hit(x, y);
                if carried {
                    // A carry is not a click: the pile stays collapsed.
                    self.stack.pointer(Some((x, y)));
                    let _ = self.render();
                } else if pressed.is_some() && pressed == hit {
                    self.run(hit.unwrap_or(Hit::ClearAll));
                } else {
                    let _ = self.render();
                }
            }
            // Keyboard focus only arrives through assistive tech (clicks never
            // activate this window): Tab walks the buttons, Enter and Space
            // press the focused one, and Escape collapses an expanded stack
            // (GTK).
            WM_KEYDOWN => {
                let key = VIRTUAL_KEY(_wp.0 as u16);
                if key == VK_TAB {
                    let back = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
                    self.stack.move_focus(back);
                    let _ = self.render();
                    self.animate();
                } else if key == VK_RETURN || key == VK_SPACE {
                    if let Some(hit) = self.stack.focus {
                        self.run(hit);
                    }
                } else if key == VK_ESCAPE && self.reorder_press.take().is_some() {
                    self.stack.reorder_cancel(now_ms());
                    let _ = unsafe { ReleaseCapture() };
                    self.stack.pressed = None;
                    let _ = self.render();
                    self.animate();
                } else if key == VK_ESCAPE && !self.stack.collapsed() {
                    self.run(Hit::Minimize);
                } else {
                    return None;
                }
            }
            WM_SETFOCUS => {
                if self.stack.focus.is_none() {
                    self.stack.move_focus(false);
                }
                let _ = self.render();
                self.animate();
            }
            WM_KILLFOCUS => {
                self.stack.focus = None;
                let _ = self.render();
                self.animate();
            }
            WM_APP_PREVIEW_DONE => self.finish(),
            WM_APP_PREVIEW_FRAME => self.motion_tick(),
            WM_TIMER if _wp.0 == POLL_TIMER => self.poll(),
            WM_TIMER if _wp.0 == PRESENCE_TIMER => self.sync_presence(),
            WM_APP_PRESENCE | WM_CLIPBOARDUPDATE => self.sync_presence(),
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

thread_local! {
    /// The active [`FrameClock`]'s in-flight message flag on the UI thread:
    /// refreshes that pass before `WM_APP_PREVIEW_FRAME` runs post no more,
    /// while closing and reopening previews gets a fresh flag so animations
    /// can never stall.
    static FRAME_POSTED: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

/// Paces the stack's motion to its display. A 16 ms `SetTimer` rounds up to
/// the 15.6 ms system tick, so it fired every ~31 ms (32 fps) and never in
/// step with the screen; `WM_TIMER` also waits behind every mouse message.
/// While started, a thread waits for each vertical blank of the stack's
/// monitor (`IDXGIOutput::WaitForVBlank`, ~16 ms where that is missing, as
/// under Wine) and posts one [`WM_APP_PREVIEW_FRAME`], which the OLE drag
/// loop dispatches like any window message.
struct FrameClock {
    hwnd: isize,
    shared: Arc<(Mutex<Clock>, Condvar)>,
    posted: Arc<AtomicBool>,
}

#[derive(Default)]
struct Clock {
    running: bool,
    quit: bool,
    alive: bool,
    /// The `HMONITOR` whose refresh paces the frames.
    monitor: isize,
}

/// Never post faster than this (~166 Hz), even if a vblank wait returns early.
const FRAME_MIN_GAP: Duration = Duration::from_millis(6);
/// The pace without a vblank to wait for.
const FRAME_FALLBACK: Duration = Duration::from_micros(16_667);
/// How long an idle frame clock thread waits before exiting to save OS thread
/// and DXGI output resources at rest.
const FRAME_CLOCK_IDLE_EXIT: Duration = Duration::from_secs(5);

impl FrameClock {
    fn new(hwnd: HWND) -> Self {
        let shared = Arc::new((Mutex::new(Clock::default()), Condvar::new()));
        let posted = Arc::new(AtomicBool::new(false));
        FRAME_POSTED.with(|slot| *slot.borrow_mut() = Some(posted.clone()));
        Self {
            hwnd: hwnd.0 as isize,
            shared,
            posted,
        }
    }

    fn start(&self, monitor: windows::Win32::Graphics::Gdi::HMONITOR) {
        let (state, wake) = &*self.shared;
        let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
        state.monitor = monitor.0 as isize;
        let need_spawn = !state.alive && !state.quit;
        if need_spawn {
            state.alive = true;
        }
        if !state.running {
            state.running = true;
            wake.notify_one();
        }
        drop(state);
        if need_spawn {
            let (thread, posted_thread, hwnd) =
                (self.shared.clone(), self.posted.clone(), self.hwnd);
            let spawned = std::thread::Builder::new()
                .name("previews-frame-clock".into())
                .spawn(move || Self::run(&thread, &posted_thread, hwnd));
            if let Err(error) = spawned {
                let mut state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
                state.alive = false;
                eprintln!("mini preview frame clock: {error}");
            }
        }
    }

    fn stop(&self) {
        let (state, wake) = &*self.shared;
        let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
        if state.running {
            state.running = false;
            wake.notify_one();
        }
    }

    fn run(shared: &(Mutex<Clock>, Condvar), posted: &AtomicBool, hwnd: isize) {
        let (state, wake) = shared;
        let mut output: Option<(isize, Option<windows::Win32::Graphics::Dxgi::IDXGIOutput>)> = None;
        let mut last = Instant::now();
        loop {
            let monitor = {
                let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                if !state.running && !state.quit {
                    // Release the DXGI output handle immediately while idle.
                    output = None;
                    let idle_start = Instant::now();
                    while !state.running && !state.quit {
                        let Some(remaining) =
                            FRAME_CLOCK_IDLE_EXIT.checked_sub(idle_start.elapsed())
                        else {
                            state.alive = false;
                            return;
                        };
                        let (next, _) = wake
                            .wait_timeout(state, remaining)
                            .unwrap_or_else(|e| e.into_inner());
                        state = next;
                    }
                }
                if state.quit {
                    state.alive = false;
                    return;
                }
                state.monitor
            };
            if output.as_ref().is_none_or(|(m, _)| *m != monitor) {
                output = Some((monitor, vblank_output(monitor)));
            }
            let waited = output
                .as_ref()
                .and_then(|(_, output)| output.as_ref())
                .is_some_and(|output| unsafe { output.WaitForVBlank() }.is_ok());
            let pace = if waited {
                FRAME_MIN_GAP
            } else {
                FRAME_FALLBACK
            };
            if let Some(rest) = pace.checked_sub(last.elapsed()) {
                std::thread::sleep(rest);
            }
            last = Instant::now();
            {
                let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                if state.quit {
                    state.alive = false;
                    return;
                }
                if !state.running {
                    continue;
                }
            }
            if !posted.swap(true, Ordering::AcqRel) {
                let sent = unsafe {
                    PostMessageW(
                        Some(HWND(hwnd as *mut _)),
                        WM_APP_PREVIEW_FRAME,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
                if sent.is_err() {
                    posted.store(false, Ordering::Release);
                }
            }
        }
    }
}

impl Drop for FrameClock {
    fn drop(&mut self) {
        let (state, wake) = &*self.shared;
        {
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            state.running = false;
            state.quit = true;
        }
        wake.notify_one();
        FRAME_POSTED.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &self.posted))
            {
                *slot = None;
            }
        });
    }
}

/// The DXGI output showing `monitor`, or the first one.
fn vblank_output(monitor: isize) -> Option<windows::Win32::Graphics::Dxgi::IDXGIOutput> {
    use windows::Win32::Graphics::Dxgi::*;
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    let mut first = None;
    for adapter in (0..).map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok()) {
        for output in (0..).map_while(|i| unsafe { adapter.EnumOutputs(i) }.ok()) {
            if unsafe { output.GetDesc() }.is_ok_and(|desc| desc.Monitor.0 as isize == monitor) {
                return Some(output);
            }
            first.get_or_insert(output);
        }
    }
    first
}

fn post(hwnd: isize) {
    unsafe {
        let _ = PostMessageW(
            Some(HWND(hwnd as *mut _)),
            WM_APP_PREVIEW_DONE,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_GETOBJECT && lp.0 as i32 == UiaRootObjectId {
        return unsafe {
            UiaReturnRawElementProvider(
                hwnd,
                wp,
                lp,
                &panel_uia::node(panel_uia::Window::Previews, None),
            )
        };
    }
    if msg == WM_APP_PREVIEW_FRAME {
        // The next refresh may post again, even if this one finds the stack
        // borrowed.
        FRAME_POSTED.with(|slot| {
            if let Some(posted) = slot.borrow().as_ref() {
                posted.store(false, Ordering::Release);
            }
        });
    }
    let before = if msg == WM_APP_PREVIEW_FRAME {
        None
    } else {
        panel_uia::watch_msg(panel_uia::Window::Previews, msg)
    };
    // The OLE drag loop dispatches this window's messages, so it runs
    // without the borrow.
    if msg == WM_APP_PREVIEW_DRAG {
        let with = |f: &mut dyn FnMut(&mut Previews)| {
            PREVIEWS.with(|p| {
                if let Ok(mut p) = p.try_borrow_mut()
                    && let Some(previews) = p.as_mut()
                {
                    f(previews);
                }
            })
        };
        let mut ready = None;
        with(&mut |p| {
            ready = p.drag_ready.take();
            if ready.is_some()
                && p.cursor().is_none()
                && let Some(id) = p.dragging.clone()
            {
                p.stack.set_drag_out_departing(&id, None);
            }
        });
        if let Some(payload) = ready {
            let mut result = crate::drag::button_down()
                .then(|| crate::drag::run(&payload).map_err(|e| e.message().to_string()));
            with(&mut |p| p.end_drag(result.take()));
        }
        panel_uia::raise(panel_uia::Window::Previews, before);
        return LRESULT(0);
    }
    let handled = PREVIEWS.with(|p| {
        let mut p = p.try_borrow_mut().ok()?;
        let previews = p.as_mut()?;
        (previews.hwnd == hwnd)
            .then(|| previews.handle(msg, wp, lp))
            .flatten()
    });
    if handled.is_some() {
        panel_uia::raise(panel_uia::Window::Previews, before);
    } else if matches!(msg, WM_APP_PRESENCE | WM_CLIPBOARDUPDATE) {
        // The stack was busy: check again shortly rather than miss it.
        unsafe { SetTimer(Some(hwnd), PRESENCE_TIMER, CLIPBOARD_RETRY_MS, None) };
        return LRESULT(0);
    }
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
}

/// The stack's topmost, non-activating tool window (`Captures Previews`).
unsafe fn window() -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = w!("CapturesPreviews");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        });
        let hwnd = CreateWindowExW(
            // Layered so `WS_EX_TRANSPARENT` lets clicks reach other apps.
            WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_NOREDIRECTIONBITMAP
                | WS_EX_LAYERED,
            class,
            w!("Captures Previews"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        Ok(hwnd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(placement: captures_settings::MiniPreviewPlacement, saved: &[bool]) -> Stack {
        let mut stack = Stack::new(placement);
        for (i, &saved) in saved.iter().enumerate() {
            let id = format!("a{i}");
            stack.stack.insert(id.clone());
            stack.cards.push(Card {
                entry: HistoryEntry {
                    id,
                    saved_path: saved.then(|| format!("C:\\out\\{i}.png")),
                    ..fixture_entry()
                },
                image: None,
                clipboard: false,
                copy_failed: false,
                busy: false,
                saved: false,
                error: None,
                presence: EditorPresence::default(),
            });
        }
        stack.sync_toolbar(ToolbarCause::Other);
        stack.height = stack.content_height();
        stack
    }

    #[test]
    fn an_open_editor_pins_the_in_editor_pill_then_lingers_as_edit() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[true, false]);
        s.pill_width = 100.;
        let card = s.card_rect(0).unwrap();
        let compact = s.edit_rect(0, card);
        assert_eq!(compact.right - compact.left, CONTROL);
        // No editor: Edit is only a target on a hovered card.
        assert_eq!(
            s.hit(compact.left + 4., compact.top + 4.),
            Some(Hit::Card(0))
        );
        let open = ["a0".to_owned()];
        assert!(s.sync_presence(&open, 0.));
        // The pill grows inward from the card's far corner and takes the
        // pointer without hover, with no tooltip and the action as its name.
        let pill = s.edit_rect(0, card);
        assert_eq!((pill.right, pill.right - pill.left), (compact.right, 100.));
        assert_eq!(s.hit(pill.left + 4., pill.top + 4.), Some(Hit::Edit(0)));
        assert!(s.pointer(Some((pill.left + 4., pill.top + 4.))));
        assert_eq!(s.tip_targets(), [None, None]);
        let name = |s: &Stack| {
            s.uia_items()
                .into_iter()
                .find(|i| Stack::uia_hit(i.key) == Some(Hit::Edit(0)))
                .map(|i| i.name)
        };
        assert_eq!(name(&s).as_deref(), Some("Show in editor"));
        // The editor closes: under reduced motion the leave is instant and
        // the plain Edit lingers, a target without hover, for 3 s.
        s.pointer(None);
        s.reduced = true;
        assert!(s.sync_presence(&[], 10.));
        assert_eq!(s.cards[0].presence.phase(), EditorPhase::Lingering);
        assert_eq!(s.edit_rect(0, card), compact);
        assert_eq!(
            s.hit(compact.left + 4., compact.top + 4.),
            Some(Hit::Edit(0))
        );
        assert_eq!(name(&s).as_deref(), Some("Edit"));
        assert!(s.sync_presence(&[], 3_010.));
        assert_eq!(s.cards[0].presence.phase(), EditorPhase::Idle);
        assert_eq!(
            s.hit(compact.left + 4., compact.top + 4.),
            Some(Hit::Card(0))
        );
    }

    #[test]
    fn a_card_settling_under_the_resting_pointer_waits_for_it_to_move() {
        use captures_settings::MiniPreviewPlacement as P;
        for placement in [P::BottomRight, P::TopLeft] {
            let mut s = stack(placement, &[false, true, false]);
            let pressed = s.card_rect(2).unwrap();
            let at = (pressed.left + 40., pressed.top + 40.);
            assert!(s.pointer(Some(at)));
            assert_eq!(s.hovered, Some(2));
            s.leave("a2", ExitKind::Dismiss, 0., true);
            s.height = s.content_height();
            // The older card now under the same resting point stays at rest.
            let under = s.card_rect(1).unwrap();
            let at = (under.left + 40., under.top + 40.);
            s.pointer(Some(at));
            assert_eq!(s.hovered, None);
            s.pointer(Some((at.0 + 2., at.1 + 2.)));
            assert_eq!(s.hovered, None, "sub-slop jitter keeps hover idle");
            assert!(s.pointer(Some((at.0, at.1 + 5.))));
            assert_eq!(s.hovered, Some(1));
        }
    }

    #[test]
    fn minimize_grows_inward_into_show_less_while_hovered() {
        use captures_settings::MiniPreviewPlacement as P;
        for placement in [P::BottomLeft, P::BottomRight] {
            let mut s = stack(placement, &[false, false]);
            let clear = s.clear_rect();
            let rest = s.minimize_rect();
            s.pointer(Some((rest.left + 4., rest.top + 4.)));
            s.sync_minimize(now_ms());
            let open = s.minimize_rect();
            assert_eq!(open.right - open.left, 92., "{placement:?}");
            // It grows away from Clear all, which stays put.
            if s.right {
                assert_eq!((open.right, open.left), (rest.right, rest.right - 92.));
            } else {
                assert_eq!(open.left, rest.left);
            }
            assert_eq!(s.clear_rect().left, clear.left);
            // The grown pill keeps the pointer it grew under.
            let far = if s.right {
                open.left + 4.
            } else {
                open.right - 4.
            };
            assert_eq!(s.hit(far, open.top + 4.), Some(Hit::Minimize));
            // Leaving shrinks it back.
            s.pointer(None);
            s.sync_minimize(now_ms());
            assert_eq!(s.minimize_rect(), rest);
        }
        // While the toolbar enters it keeps its icon.
        let mut s = stack(P::BottomLeft, &[false, false]);
        s.motion_tokens = Some(Tokens::variant("light", "mustard"));
        s.focus = Some(Hit::Minimize);
        s.sync_minimize(now_ms());
        s.toolbar = StackToolbar::default();
        s.toolbar.set(true, ToolbarCause::Expand, now_ms());
        assert_eq!(s.minimize_look(), [0., 0.]);
    }

    #[test]
    fn the_close_streak_swaps_blurs_at_keyframe_midpoints() {
        // From the 2 px hover blur to 3.5, 8 and 14 on x, each swapping in
        // halfway to it, as CSS does with `url()` filters.
        for (blur, want) in [
            (2., 0.),
            (2.74, 0.),
            (2.75, 3.5),
            (5.74, 3.5),
            (5.75, 8.),
            (10.99, 8.),
            (11., 14.),
            (14., 14.),
        ] {
            assert_eq!(streak_blur(blur), want, "{blur}");
        }
    }

    #[test]
    fn the_toolbar_enters_and_leaves_without_taking_the_pointer() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[true, false, false]);
        s.motion_tokens = Some(Tokens::variant("light", "mustard"));
        let clear = s.clear_rect();
        let (x, y) = (clear.left + 4., clear.top + 4.);
        // A stack that appears with two cards shows it at rest.
        assert_eq!(s.toolbar_pose(), Some(Pose::REST));
        assert_eq!(s.hit(x, y), Some(Hit::ClearAll));
        // Collapsing dissolves it through a blur, untouchable.
        s.set_collapsed(true);
        let out = s.toolbar_pose().expect("still drawn while it leaves");
        assert!(out.opacity > 0.9 && out.blur < 1., "{out:?}");
        assert!(!s.toolbar() && s.animating());
        // Expanding brings it back faded, lowered and smaller for its first
        // 35 %, and it only takes the pointer once at rest.
        s.set_collapsed(false);
        let entering = s.toolbar_pose().expect("entering");
        assert_eq!(
            (entering.opacity, entering.translate_y, entering.scale),
            (0., 6., 0.9)
        );
        assert_eq!(s.hit(x, y), None);
        // Closing down to one card holds it, then lets it go; Clear all
        // leaves at once. Neither plays under reduced motion.
        s.toolbar = StackToolbar::default();
        s.sync_toolbar(ToolbarCause::Other);
        s.card_motion = CardMotion::resolve(&Tokens::variant("light", "mustard"));
        s.leave("a2", ExitKind::Dismiss, 0., true);
        assert_eq!(s.toolbar_pose(), Some(Pose::REST));
        s.leave("a1", ExitKind::Dismiss, 0., true);
        assert_eq!(
            s.toolbar.motion().map(|(m, _)| m),
            Some(Motion::PreviewToolbarExit)
        );
        assert!(s.toolbar_pose().is_some() && !s.toolbar());
        let mut c = stack(P::BottomLeft, &[false, false]);
        c.motion_tokens = Some(Tokens::variant("light", "mustard"));
        c.card_motion = CardMotion::resolve(&Tokens::variant("light", "mustard"));
        c.clear_all();
        assert_eq!(
            c.toolbar.motion().map(|(m, _)| m),
            Some(Motion::PreviewToolbarClear)
        );
        c.reduced = true;
        assert_eq!(c.toolbar_pose(), None);
    }

    #[test]
    fn a_stack_taller_than_its_window_scrolls_by_wheel_and_cues() {
        use captures_settings::MiniPreviewPlacement as P;
        // Four cards (768 DIPs of content) in a 560 DIP window: 208 to scroll.
        let mut s = stack(P::BottomLeft, &[false, false, false, false]);
        s.height = 560.;
        s.reduced = true;
        let cue = |s: &Stack| -> Vec<(Hit, f32, String)> {
            s.uia_items()
                .into_iter()
                .filter(|i| i.key == 4 || i.key == 5)
                .map(|i| (Stack::uia_hit(i.key).unwrap(), i.rect.top, i.name))
                .collect()
        };
        // Newest in view at the bottom: only the upper cue, for older cards.
        assert_eq!(s.card_rect(3).map(|r| r.bottom), Some(560. - GUTTER));
        assert_eq!(
            cue(&s),
            [(Hit::CueUp, 6., "Show older captures".to_owned())]
        );
        assert_eq!(s.hit(170., 10.), Some(Hit::CueUp));
        // Already at the newest end: wheeling down does nothing.
        assert!(!s.wheel(100.));
        // One notch up scrolls 100 DIPs; both cues show and the toolbar
        // stays at the window's bottom edge.
        assert!(s.wheel(-100.));
        assert_eq!(s.card_rect(3).map(|r| r.bottom), Some(560. - GUTTER + 100.));
        assert_eq!(cue(&s).len(), 2);
        assert_eq!(s.clear_rect().top, 560. - GUTTER + 8.);
        // The cue moves one 176 DIP slot, clamped at the oldest card.
        s.scroll_slots(-1);
        assert_eq!(s.card_rect(0).map(|r| r.top), Some(PAD));
        assert_eq!(
            cue(&s),
            [(
                Hit::CueDown,
                560. - 6. - 22.,
                "Show newer captures".to_owned()
            )]
        );
        // A collapsed pile never scrolls.
        s.stack.set_collapsed(true);
        assert!(!s.wheel(-100.) && cue(&s).is_empty());
    }

    #[test]
    fn a_recording_card_offers_edit_and_in_editor_pill_without_copy() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[false]);
        s.pill_width = 100.;
        s.cards[0].entry.kind = captures_history::ArtifactKind::Video;
        s.cards[0].error = Some("disk full".into());
        let card = s.card_rect(0).unwrap();
        let compact = s.edit_rect(0, card);
        // Without an open editor or hover, Edit's corner hits the card itself.
        assert_eq!(
            s.hit(compact.left + 4., compact.top + 4.),
            Some(Hit::Card(0))
        );
        assert!(s.pointer(Some((card.left + 30., card.top + 30.))));
        // Hovered recording card offers Edit (no Copy) and Save file.
        assert_eq!(
            s.hit(compact.left + 4., compact.top + 4.),
            Some(Hit::Edit(0))
        );
        let items = s.uia_items();
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Recording preview",
                "Delete",
                "Edit",
                "Save file",
                "822 KB",
                "disk full"
            ]
        );
        // When the recording is open in its editor, the pill pins without hover
        // and exposes "Show in editor".
        s.pointer(None);
        let open = ["a0".to_owned()];
        assert!(s.sync_presence(&open, 0.));
        let pill = s.edit_rect(0, card);
        assert_eq!((pill.right, pill.right - pill.left), (compact.right, 100.));
        assert_eq!(s.hit(pill.left + 4., pill.top + 4.), Some(Hit::Edit(0)));
        let edit_name = s
            .uia_items()
            .into_iter()
            .find(|i| Stack::uia_hit(i.key) == Some(Hit::Edit(0)))
            .map(|i| i.name);
        assert_eq!(edit_name.as_deref(), Some("Show in editor"));
        // Closing the recording editor drops back to lingering Edit, then Idle.
        s.reduced = true;
        assert!(s.sync_presence(&[], 10.));
        assert_eq!(s.cards[0].presence.phase(), EditorPhase::Lingering);
        assert_eq!(
            s.hit(compact.left + 4., compact.top + 4.),
            Some(Hit::Edit(0))
        );
        assert!(s.sync_presence(&[], 3_010.));
        assert_eq!(s.cards[0].presence.phase(), EditorPhase::Idle);
    }

    fn fixture_entry() -> HistoryEntry {
        serde_json::from_value(serde_json::json!({
            "id": "x",
            "preview_url": "",
            "full_url": "",
            "width": 1600,
            "height": 1000,
            "size_bytes": 842_000,
            "created_at": "2026-11-09T00:00:00Z",
        }))
        .unwrap()
    }

    #[test]
    fn bottom_left_stack_matches_the_shipping_layout() {
        use captures_settings::MiniPreviewPlacement as P;
        // Shipping layout with the tighter 16 DIP stack gap: cards at y 28 and
        // 204 in a 416 DIP window, Clear all 8 DIPs under the last card.
        let mut s = stack(P::BottomLeft, &[true, false]);
        assert_eq!(s.card_rect(0).map(|r| (r.left, r.top)), Some((28., 28.)));
        assert_eq!(s.card_rect(1).map(|r| (r.left, r.top)), Some((28., 204.)));
        assert_eq!((s.clear_rect().left, s.clear_rect().top), (28., 372.));
        // Controls exist only on the hovered card: a saved card offers
        // Close and Delete, an unsaved one Delete (dismiss) only.
        assert_eq!(s.hit(50., 50.), Some(Hit::Card(0)));
        assert!(s.pointer(Some((50., 50.))));
        assert_eq!(s.hit(50., 50.), Some(Hit::Close(0)));
        assert_eq!(s.hit(84., 50.), Some(Hit::Delete(0)));
        assert_eq!(s.hit(290., 50.), Some(Hit::Edit(0)));
        // Saved: Copy above Show in Folder, centred like shipping (100,63).
        assert_eq!(s.hit(110., 75.), Some(Hit::Copy(0)));
        assert!(s.pointer(Some((50., 226.))));
        assert_eq!(s.hit(50., 226.), Some(Hit::Delete(1)));
        assert_eq!(s.hit(84., 226.), Some(Hit::Card(1)));
        assert_eq!(s.hit(40., 382.), Some(Hit::ClearAll));
        // Clicks reach the window underneath everywhere else: above the top
        // card, in the side margin, between cards and beside the toolbar.
        assert!(s.solid(50., 50.) && s.solid(40., 382.));
        for (x, y) in [(50., 10.), (10., 100.), (50., 196.), (300., 382.)] {
            assert!(!s.solid(x, y), "({x}, {y}) should pass through");
        }
    }

    #[test]
    fn automation_lists_every_cards_buttons_without_hover() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[true, false]);
        s.cards[1].clipboard = true;
        s.cards[1].busy = true;
        let items = s.uia_items();
        let names = |group: u32| {
            items
                .iter()
                .filter(|i| i.parent == Some(group))
                .map(|i| (i.name.as_str(), i.enabled))
                .collect::<Vec<_>>()
        };
        // Saved card: Close, Delete, Edit, Copy, Show in Folder and its size.
        assert_eq!(
            names(100),
            vec![
                ("Close", true),
                ("Delete", true),
                ("Edit", true),
                ("Copy", true),
                ("Show in Folder", true),
                ("822 KB", true),
            ]
        );
        // Unsaved, on the clipboard and busy: no Close or Copy, buttons off,
        // and the clipboard status.
        let second = names(200);
        assert_eq!(
            &second[..3],
            &[("Delete", false), ("Edit", false), ("Save file", false)]
        );
        assert_eq!(second.last(), Some(&("Copied to clipboard", true)));
        let toolbar: Vec<_> = items[items.len() - 2..]
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(toolbar, ["Clear all previews", "Collapse previews"]);
        // Keys round-trip to the click targets.
        for hit in [Hit::ClearAll, Hit::Close(0), Hit::Save(1), Hit::Edit(3)] {
            assert_eq!(Stack::uia_hit(Stack::uia_key(hit)), Some(hit));
        }
    }

    #[test]
    fn the_pile_is_one_expand_target_and_the_toolbar_needs_two_cards() {
        use captures_settings::MiniPreviewPlacement as P;
        // One card: no Clear all or Minimize (it has its own Close/Delete).
        let single = stack(P::BottomLeft, &[false]);
        assert!(single.uia_items().iter().all(|i| i.key > 3));
        // Two cards: Minimize sits 2 DIPs beside Clear all, inside it on
        // the right (`row-reverse`).
        let mut s = stack(P::BottomLeft, &[true, false]);
        assert_eq!((s.minimize_rect().left, s.minimize_rect().top), (58., 372.));
        assert_eq!(s.hit(70., 382.), Some(Hit::Minimize));
        let right = stack(P::BottomRight, &[true, false]);
        assert_eq!(right.minimize_rect().right, right.clear_rect().left - 2.);
        // Collapsed: the front card and its peeking rear cards answer as
        // Expand, and the tree is that one button.
        s.stack.set_collapsed(true);
        s.height = s.content_height();
        let front = s.front_rect().expect("front card");
        let (rest_up, _) = preview::collapsed_hit_target_extents(2, false, 1., false);
        let (fan_up, _) = preview::collapsed_hit_target_extents(2, true, 1., false);
        // Hovering the peeking rear card triggers the fan, then moving up into
        // the fanned rear card keeps hover without dropping it.
        let peek_y = front.top - (rest_up as f32) * 0.5;
        let fanned_y = front.top - ((rest_up + fan_up) as f32) * 0.5;
        assert_eq!(s.hit(front.left + 10., fanned_y), None);
        assert_eq!(s.hit(front.left + 10., peek_y), Some(Hit::Expand));
        assert!(s.pointer(Some((front.left + 10., peek_y))));
        assert!(s.pile_hovered && s.hovered.is_none());
        assert_eq!(s.hit(front.left + 10., fanned_y), Some(Hit::Expand));
        assert_eq!(s.hit(40., front.top - 30.), None);
        let items = s.uia_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Expand 2 previews");
        assert_eq!(Stack::uia_hit(items[0].key), Some(Hit::Expand));

        // Top-anchored piles mirror the peeking hit area downward.
        let mut top = stack(P::TopLeft, &[true, false, true, false]);
        top.stack.set_collapsed(true);
        top.height = top.content_height();
        let top_front = top.front_rect().expect("top front card");
        let (_, top_rest_down) = preview::collapsed_hit_target_extents(4, false, -1., true);
        let top_peek_y = top_front.bottom + (top_rest_down as f32) * 0.5;
        assert_eq!(top.hit(top_front.left + 10., top_peek_y), Some(Hit::Expand));
        assert!(top.pointer(Some((top_front.left + 10., top_peek_y))));
        assert!(top.pile_hovered);
    }

    #[test]
    fn a_pile_in_the_lists_frame_sits_where_its_window_was_placed() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[true, false]);
        s.stack.set_collapsed(true);
        let padding = preview::collapsed_padding(2) as f32;
        let edge = s.height - preview::collapsed_frame_height(2) as f32;
        assert_eq!(s.front_rect().unwrap().top, edge + padding);
        // A carried pile whose list the screen edge pushed down: the pile
        // flies to its own window's spot, 32 DIPs above the frame's edge.
        s.pile_y = Some(edge - 32.);
        assert_eq!(s.front_rect().unwrap().top, edge - 32. + padding);
    }

    #[test]
    fn nothing_takes_the_pointer_while_the_pile_flies() {
        use captures_settings::MiniPreviewPlacement as P;
        let slow = Tween {
            duration_ms: 60_000.,
            easing: captures_app::motion::CubicBezier::LINEAR,
        };
        let mut s = stack(P::BottomLeft, &[true, false]);
        s.motion = Some((slow, slow));
        s.set_collapsed(true);
        s.stack.set_collapsed(true);
        assert!(s.animating());
        let progress = s.progress();
        assert!((0. ..0.01).contains(&progress), "{progress}");
        // Mid-fly: no toolbar, no card, no Expand target anywhere.
        assert_eq!(s.hit(40., 390.), None);
        assert_eq!(s.hit(150., 100.), None);
        // Reduced motion lands at once.
        s.reduced = true;
        assert_eq!(s.progress(), 1.);
        assert!(!s.animating());
    }

    #[test]
    fn a_closed_card_holds_its_slot_while_it_streaks_out() {
        use captures_settings::MiniPreviewPlacement as P;
        let tokens = Tokens::variant("light", "mustard");
        let mut s = stack(P::BottomLeft, &[true, false]);
        s.card_motion = CardMotion::resolve(&tokens);
        assert!(s.card_motion.is_some(), "shipping motions resolve");
        let newest = s.card_rect(1).unwrap();
        s.leave("a1", ExitKind::Dismiss, 0., true);
        // Still drawn in its slot and sizing the window, but no longer live,
        // hit or listed; the toolbar leaves with the second live card.
        assert_eq!(s.cards.len(), 2);
        assert_eq!(s.stack.ids(), ["a0"]);
        assert_eq!(s.content_height(), preview::stack_height(2) as f32);
        assert_eq!(s.card_rect(1).map(|r| r.top), Some(newest.top));
        assert_eq!(s.hit(newest.left + 10., newest.top + 10.), None);
        assert!(!s.toolbar());
        assert!(s.uia_items().iter().all(|i| i.key < 200 || i.key >= 300));
        assert!(s.animating());
        // Reduced motion removes the next card at once.
        s.reduced = true;
        s.leave("a0", ExitKind::Dust, 0., true);
        assert!(s.stack.ids().is_empty());
        assert!(s.cards.iter().all(|c| c.entry.id != "a0"));
    }

    #[test]
    fn only_icon_controls_and_clear_all_show_tooltips() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[true, false]);
        let card = s.card_rect(0).unwrap();
        s.pointer(Some((card.left + 40., card.top + 60.)));
        let controls = s.top_controls(0, card);
        let at = |r: Rect| Some((r.left + 4., r.top + 4.));
        // Close, Delete and Edit name themselves; the card body, Copy and
        // Save file carry no tooltip.
        for (hit, r) in &controls {
            s.pointer(at(*r));
            assert_eq!(s.tip_targets(), [Some(*hit), None], "{hit:?}");
        }
        let (copy, _) = s.main_actions(0, card)[0];
        assert_eq!(copy, Hit::Copy(0));
        s.pointer(at(s.main_actions(0, card)[0].1));
        assert_eq!(s.tip_targets(), [None, None]);
        s.pointer(at(s.clear_rect()));
        assert_eq!(s.tip_targets(), [None, Some(Hit::ClearAll)]);
        assert_eq!(
            s.tip(Hit::ClearAll).map(|(label, ..)| label),
            Some("Clear all")
        );
        // Bottom stacks open tips above their control, top stacks below.
        let (label, anchor, above) = s.tip(controls[1].0).unwrap();
        assert_eq!((label, above), ("Delete", true));
        assert_eq!(anchor, controls[1].1);
        assert!(!stack(P::TopRight, &[true]).tip(Hit::Close(0)).unwrap().2);
    }

    #[test]
    fn the_hover_look_eases_each_channel_and_reverses_from_where_it_is() {
        use captures_settings::MiniPreviewPlacement as P;
        let fade = HoverFade {
            on: true,
            at: 0.,
            from: [0.; 4],
        };
        // At 160 ms the controls (0.16 s) and chip (0.15 s) are in, the
        // filter (0.18 s) nearly and the zoom (0.22 s) not yet.
        let [filter, zoom, controls, chip] = fade.values(160.);
        assert_eq!((controls, chip), (1., 1.));
        assert!(filter > 0.95 && filter < 1., "{filter}");
        assert!(zoom > 0.8 && zoom < filter, "{zoom}");
        assert_eq!(fade.values(220.), [1.; 4]);
        assert!(fade.running(200.) && !fade.running(220.));

        let mut s = stack(P::BottomLeft, &[true, false]);
        s.motion = Some((
            Tween {
                duration_ms: 1.,
                easing: captures_app::motion::CubicBezier::LINEAR,
            },
            Tween {
                duration_ms: 1.,
                easing: captures_app::motion::CubicBezier::LINEAR,
            },
        ));
        let card = s.card_rect(0).unwrap();
        s.pointer(Some((card.left + 40., card.top + 60.)));
        s.sync_hover(1_000.);
        assert!(s.hover_fades["a0"].on);
        // Leaving 90 ms in reverses from the partial look, not from rest.
        s.pointer(None);
        s.sync_hover(1_090.);
        let leaving = s.hover_fades["a0"];
        assert!(!leaving.on);
        assert!(
            leaving.from[0] > 0.3 && leaving.from[0] < 0.9,
            "{:?}",
            leaving.from
        );
        assert_eq!(leaving.values(1_090.), leaving.from);
        // Settled out, it is forgotten.
        s.sync_hover(1_400.);
        assert!(s.hover_fades.is_empty());
    }

    #[test]
    fn the_capture_highlight_holds_then_fades_and_keeps_the_frame_timer() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[true]);
        s.card_motion = CardMotion::resolve(&Tokens::variant("light", "mustard"));
        let m = s.card_motion.unwrap();
        // Held through 1 s, half gone at the fade's midpoint, gone at 4.5 s.
        assert_eq!(m.highlight.pose_at(900., false).opacity, 1.);
        let mid = m.highlight.pose_at(2_750., false).opacity;
        assert!((mid - 0.5).abs() < 0.01, "{mid}");
        assert_eq!(m.highlight.pose_at(4_500., false).opacity, 0.);
        s.highlights.insert("a0".into(), now_ms() - 4_000.);
        assert!(s.animating(), "still fading");
        s.highlights.insert("a0".into(), now_ms() - 4_600.);
        assert!(!s.animating());
    }

    #[test]
    fn keyboard_focus_walks_the_buttons_and_follows_a_collapse() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[true, false]);
        // DOM order: the saved card's five buttons, the unsaved card's four
        // (Delete alone in its corner), then the toolbar.
        let order = s.focus_order();
        assert_eq!(
            order,
            [
                Hit::Close(0),
                Hit::Delete(0),
                Hit::Edit(0),
                Hit::Copy(0),
                Hit::Save(0),
                Hit::Delete(1),
                Hit::Edit(1),
                Hit::Copy(1),
                Hit::Save(1),
                Hit::ClearAll,
                Hit::Minimize,
            ]
        );
        s.move_focus(true);
        assert_eq!(s.focus, Some(Hit::Minimize), "Shift+Tab from nothing");
        s.move_focus(false);
        assert_eq!(s.focus, Some(Hit::Close(0)), "Tab wraps");
        s.move_focus(false);
        s.move_focus(false);
        assert_eq!(s.focus, Some(Hit::Edit(0)));
        // A focused control shows its card's controls and its tooltip
        // without the pointer (`:focus-within`, `:focus-visible::after`).
        assert!(s.shows_controls(0) && !s.shows_controls(1));
        assert_eq!(s.tip_targets(), [Some(Hit::Edit(0)), None]);
        assert_eq!(
            s.control_rect(Hit::Edit(0)),
            Some(s.top_controls(0, s.card_rect(0).unwrap())[2].1)
        );
        // Escape's collapse leaves the pile's Expand as the one button.
        s.stack.set_collapsed(true);
        s.sync_focus();
        assert_eq!(s.focus, Some(Hit::Expand));
        assert_eq!(s.tip_targets(), [None, None]);
    }

    #[test]
    fn toolbar_shadow_fades_inside_the_window() {
        use captures_settings::MiniPreviewPlacement as P;
        let tokens = crate::appearance::tokens(Some("dark"), &Default::default());
        let bleed = gfx::shadow_bleed(tokens.shadow("thumbnail-control-shadow"));
        for placement in [P::BottomLeft, P::BottomRight, P::TopLeft, P::TopRight] {
            let s = stack(placement, &[false, false]);
            for r in [s.clear_rect(), s.minimize_rect()] {
                assert!(r.top - bleed >= 0., "{placement:?} clips above");
                assert!(r.bottom + bleed <= s.height, "{placement:?} clips below");
            }
        }
    }

    #[test]
    fn right_and_top_placements_mirror_the_controls() {
        use captures_settings::MiniPreviewPlacement as P;
        // Shipping top-right: Clear all at the top edge-aligned (284, 16),
        // the newest card first under the gutter, Delete at the card's
        // right and Edit at its left.
        let mut s = stack(P::TopRight, &[false, false]);
        assert_eq!((s.clear_rect().left, s.clear_rect().top), (284., 16.));
        assert_eq!(s.card_rect(1).map(|r| r.top), Some(52.));
        assert_eq!(s.card_rect(0).map(|r| r.top), Some(228.));
        assert!(s.pointer(Some((100., 100.))));
        assert_eq!(s.hit(290., 70.), Some(Hit::Delete(1)));
        assert_eq!(s.hit(45., 70.), Some(Hit::Edit(1)));
    }

    #[test]
    fn only_an_accepted_drop_takes_the_dragged_card_away() {
        use preview::PreviewDragOutcome as O;
        assert_eq!(drag_end(Some(O::Dismiss)), DragEnd::Dropped);
        // Refused, kept, failed or let go before it began: it comes back.
        for outcome in [Some(O::Reject), Some(O::Retain), None] {
            assert_eq!(drag_end(outcome), DragEnd::Returned, "{outcome:?}");
        }
    }

    #[test]
    fn a_dropped_card_keeps_its_slot_until_it_closes_then_leaves_without_a_jump() {
        use captures_settings::MiniPreviewPlacement as P;
        let pitch = drag_style::SLOT_PITCH as f32;
        for placement in [P::BottomLeft, P::TopLeft] {
            let mut s = stack(placement, &[false, true, false]);
            let rest: Vec<Rect> = (0..3).map(|i| s.card_rect(i).unwrap()).collect();
            let now = now_ms();
            s.begin_drag_out("a1", DragStyle::Frosted, now - 2_000.);
            // While the file is out the imprint keeps its slot, takes no
            // pointer and leaves the automation tree only once dropped.
            assert_eq!(s.card_rect(0), Some(rest[0]), "{placement:?}");
            let inside = (rest[1].left + 40., rest[1].top + 60.);
            assert_eq!(s.hit(inside.0, inside.1), None);
            s.pointer(Some(inside));
            assert_ne!(s.hovered, Some(1));
            assert!(s.uia_items().iter().any(|i| i.key == 200));
            // Halfway through closing: still a member, the older card
            // (index 0) moved part way toward the anchored edge and the
            // newer one (index 2) stays put.
            s.end_drag_out("a1", DragEnd::Dropped, now - 350.);
            assert_eq!(s.stack.ids(), ["a0", "a1", "a2"]);
            assert_eq!(s.prune_imprints(now_ms()), None);
            assert!(s.uia_items().iter().all(|i| i.key != 200));
            let older = s.card_rect(0).unwrap().top - rest[0].top;
            let toward = if placement.is_top() { -1. } else { 1. };
            assert!(
                older * toward > 1. && older * toward < pitch - 1.,
                "{placement:?}: {older}"
            );
            assert_eq!(s.card_rect(2), Some(rest[2]));
            // Closed: the older card has moved the whole slot.
            s.imprints[0].drag = {
                let mut drag = DragOut::new(DragStyle::Frosted, now - 5_000., false);
                drag.end(DragEnd::Dropped, now - 4_000.);
                drag
            };
            let closed = s.card_rect(0).unwrap();
            assert_eq!(closed.top, rest[0].top + toward * pitch);
            let newest = s.card_rect(2).unwrap();
            // Then it leaves and the window shrinks by the slot: a bottom
            // stack's window top moves down by it, a top stack's stays, so
            // on screen nothing moves.
            assert_eq!(s.prune_imprints(now_ms()), Some(true));
            assert_eq!(s.stack.ids(), ["a0", "a2"]);
            s.height = s.content_height();
            let window_drop = if placement.is_top() { 0. } else { pitch };
            assert_eq!(s.card_rect(0).unwrap().top + window_drop, closed.top);
            assert_eq!(s.card_rect(1).unwrap().top + window_drop, newest.top);
        }
    }

    #[test]
    fn a_returned_card_comes_back_and_hovers_again() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[false, false]);
        s.reduced = true;
        s.begin_drag_out("a1", DragStyle::Well, now_ms());
        let card = s.card_rect(1).unwrap();
        let at = (card.left + 40., card.top + 60.);
        s.pointer(Some(at));
        assert_eq!(s.hovered, None);
        s.end_drag_out("a1", DragEnd::Returned, now_ms());
        assert_eq!(s.prune_imprints(now_ms()), Some(false));
        assert_eq!(s.stack.ids(), ["a0", "a1"]);
        assert!(s.pointer(Some(at)));
        assert_eq!(s.hovered, Some(1));
    }

    #[test]
    fn carrying_a_card_reorders_the_stack_once_it_lands() {
        use captures_settings::MiniPreviewPlacement as P;
        let pitch = drag_style::SLOT_PITCH;
        for (placement, dy, want) in [
            // Bottom stacks list oldest first from the top: carry the oldest
            // down two slots to make it the newest.
            (P::BottomLeft, 2. * pitch, ["a1", "a2", "a0"]),
            // Top stacks list newest first: the oldest sits at the bottom, so
            // carrying it up two slots makes it the newest.
            (P::TopRight, -2. * pitch, ["a1", "a2", "a0"]),
        ] {
            let mut s = stack(placement, &[true, false, false]);
            s.focus = Some(Hit::Edit(0));
            assert!(s.can_reorder());
            let now = now_ms();
            s.begin_reorder(0, now);
            // The carried card drops its hover controls; nothing takes the
            // pointer or lights until it lands.
            assert_eq!(s.hovered, None);
            assert_eq!(s.hit(150., 100.), None);
            assert!(!s.pointer(Some((150., 300.))));
            s.reorder_pointer(dy);
            let mut t = now;
            for _ in 0..20 {
                t += 16.;
                assert!(!s.reorder_frame(t), "nothing commits before the drop");
            }
            s.reorder_drop(t);
            while !s.reorder_frame(t) {
                t += 16.;
                assert!(t < now + 3_000., "{placement:?} never landed");
            }
            assert_eq!(s.stack.ids(), want, "{placement:?}");
            let order: Vec<&str> = s.cards.iter().map(|c| c.entry.id.as_str()).collect();
            assert_eq!(order, want);
            // Focus followed its card to the newest slot; hover re-arms.
            assert_eq!(s.focus, Some(Hit::Edit(2)));
            assert_eq!(s.hovered, None);
            let newest = s.card_rect(2).unwrap();
            assert!(s.pointer(Some((newest.left + 40., newest.top + 60.))));
            assert_eq!(s.hovered, Some(2));
        }
        // A lone card never reorders.
        assert!(!stack(P::BottomLeft, &[false]).can_reorder());
    }

    #[test]
    fn leaving_the_column_mid_carry_escapes_to_a_file_drag() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[false, false]);
        s.begin_reorder(1, now_ms());
        let card = s.card_rect(1).unwrap();
        assert!(!s.reorder_escapes(card.right + 10., card.top));
        assert!(s.reorder_escapes(card.right + 30., card.top));
        assert!(s.reorder_escapes(card.left, card.bottom + 30.));
        // Cancelling glides everything home without reordering.
        s.reorder_pointer(-drag_style::SLOT_PITCH);
        let mut t = now_ms();
        s.reorder_cancel(t);
        while !s.reorder_frame(t) {
            t += 16.;
        }
        assert_eq!(s.stack.ids(), ["a0", "a1"]);
        assert!(s.carried.is_none());
    }

    #[test]
    fn a_taller_stack_than_the_window_keeps_the_newest_card_in_view() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomRight, &[false, false, false]);
        s.height = 300.;
        // The newest (last) card sits just above the gutter at the bottom.
        let newest = s.card_rect(2).unwrap();
        assert_eq!(newest.bottom, 300. - GUTTER);
        assert_eq!(s.clear_rect().top, 300. - GUTTER + 8.);
    }

    #[test]
    fn departing_drag_ignores_initial_stack_hover_until_leaving_and_returning() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[false, false]);
        let now = now_ms();
        let (first, own) = (s.card_rect(0).unwrap(), s.card_rect(1).unwrap());
        let y = (first.top + first.bottom) / 2.;
        let own_y = (own.top + own.bottom) / 2.;
        s.begin_drag_out("a1", DragStyle::Well, now);
        s.set_drag_out_departing("a1", Some(own_y));
        // Initial OLE DragEnter/DragOver while still over the card's own
        // slot must neither reverse the imprint nor open a reorder slot.
        assert!(!s.hover_drag_out("a1", Some(own_y), now + 16.));
        assert!(s.carried.is_none());
        assert!(s.drag_pose(1, now + 80.).unwrap().well > 0.5);
        // DragLeave clears departure without restarting the style.
        assert!(!s.hover_drag_out("a1", None, now + 100.));
        assert!(s.drag_pose(1, now + 100.).unwrap().well > 0.7);
        // Re-entering over another slot now shows the card and opens the slot.
        assert!(s.hover_drag_out("a1", Some(y), now + 300.));
        assert!(s.carried.is_some());
        assert!(s.hover_drag_out("a1", None, now + 600.));
    }

    #[test]
    fn a_departing_drag_opens_another_slot_without_leaving_the_stack() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[false, false]);
        let now = now_ms();
        let (first, own) = (s.card_rect(0).unwrap(), s.card_rect(1).unwrap());
        s.begin_drag_out("a1", DragStyle::Well, now);
        s.set_drag_out_departing("a1", Some(own.top + 20.));
        // Brushing the gap or bottom edge of the neighbour must not flip
        // slots prematurely.
        assert!(!s.hover_drag_out("a1", Some(first.bottom - 4.), now + 16.));
        assert!(s.carried.is_none());
        // Dragged clearly into the other card, never leaving the window:
        // its slot opens there smoothly.
        assert!(s.hover_drag_out("a1", Some(first.top + 4.), now + 32.));
        assert!(s.carried.as_ref().is_some_and(|c| c.reorder.to() == 0));
    }

    #[test]
    fn file_drag_hover_does_not_flip_at_the_top_edge_of_the_neighbour() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[false, false]);
        let now = now_ms();
        s.begin_drag_out("a0", DragStyle::Dock, now);
        let second = s.card_rect(1).unwrap();
        // Crossing the gap or hovering the top edge of the lower card holds
        // slot 0 instead of snapping immediately.
        assert!(s.hover_drag_out("a0", Some(second.top - 4.), now + 16.));
        assert!(s.carried.is_none());
        assert!(s.hover_drag_out("a0", Some(second.top + 8.), now + 32.));
        assert!(s.carried.is_none());
        // Entering the middle of the lower card opens slot 1.
        let mid = (second.top + second.bottom) / 2.;
        assert!(s.hover_drag_out("a0", Some(mid), now + 48.));
        assert!(s.carried.as_ref().is_some_and(|c| c.reorder.to() == 1));
        // Nudging back to the top edge of slot 1 holds slot 1 without
        // oscillating.
        assert!(s.hover_drag_out("a0", Some(second.top), now + 64.));
        assert!(s.carried.as_ref().is_some_and(|c| c.reorder.to() == 1));
    }

    #[test]
    fn a_carry_escaping_into_a_file_drag_plays_its_style_then_can_land_back() {
        use captures_settings::MiniPreviewPlacement as P;
        let mut s = stack(P::BottomLeft, &[false, false]);
        let second = s.card_rect(1).unwrap();
        let mid = (second.top + second.bottom) / 2.;
        let now = now_ms();
        s.begin_reorder(0, now);
        s.reorder_pointer(drag_style::SLOT_PITCH);
        s.reorder_frame(now + 32.);
        // Escape into a file drag beside the slot the card was carried to,
        // while the cancelled carry is still gliding home.
        s.reorder_cancel(now + 48.);
        s.begin_drag_out("a0", DragStyle::Frosted, now + 48.);
        s.set_drag_out_departing("a0", Some(mid));
        // The stack's own drop target hears the file there first: it is
        // still leaving, so the card frosts at once instead of showing at
        // rest until the pointer leaves the window.
        assert!(!s.hover_drag_out("a0", Some(mid), now + 64.));
        assert!(!s.hover_drag_out("a0", Some(mid), now + 200.));
        assert!(s.carried.as_ref().is_some_and(|c| !c.reorder.is_hovering()));
        let frosted = s.drag_pose(0, now + 400.).unwrap();
        assert_eq!(frosted.media_blur, drag_style::FROST_BLUR);
        // Left and brought back over that slot, the file opens it.
        assert!(!s.hover_drag_out("a0", None, now + 400.));
        assert!(s.hover_drag_out("a0", Some(mid), now + 500.));
        assert!(
            s.carried
                .as_ref()
                .is_some_and(|c| c.reorder.is_hovering() && c.reorder.to() == 1)
        );
        assert!(s.land_drag_out("a0", mid, now + 520.));
        let mut t = now + 520.;
        while !s.reorder_frame(t) {
            t += 16.;
            assert!(t < now + 3_000., "takeover reorder never settled");
        }
        assert_eq!(s.stack.ids(), ["a1", "a0"]);
    }

    #[test]
    fn middle_card_prune_preserves_survivor_interaction_and_eases_overflow_scroll() {
        use captures_settings::MiniPreviewPlacement as P;
        let tokens = crate::appearance::tokens(Some("dark"), &Default::default());
        let mut s = stack(P::BottomRight, &[false, false, false]);
        s.card_motion = CardMotion::resolve(&tokens);
        s.exits.sync(s.stack.ids());
        s.leave("a1", ExitKind::Dismiss, 0., true);
        // Simulate hovering/pressing/focusing the newer survivor (`a2` at index 2)
        // while `a1` is still occupying slot 1.
        s.hovered = Some(2);
        s.hot = Some(Hit::Copy(2));
        s.pressed = Some(Hit::Copy(2));
        s.focus = Some(Hit::Edit(2));
        s.tips[0] = crate::tooltip::Fade::settled(Some(Hit::Close(2)));
        assert!(s.prune_exits_at(now_ms() + 10_000.));
        assert_eq!(s.cards.len(), 2);
        assert_eq!(s.hovered, Some(1));
        assert_eq!(s.hot, Some(Hit::Copy(1)));
        assert_eq!(s.pressed, Some(Hit::Copy(1)));
        assert_eq!(s.focus, Some(Hit::Edit(1)));
        assert_eq!(
            s.tips[0].frames(&tokens, 0.),
            vec![(Hit::Close(1), 1.)],
            "fading tooltip must stay anchored to the same surviving card"
        );

        // Overflowing stack scrolled to the oldest card: pruning a middle card
        // clamps `scroll` to the new max and starts a smooth ease from the old
        // scroll instead of snapping by a full card slot.
        let mut s = stack(P::BottomRight, &[false; 6]);
        s.card_motion = CardMotion::resolve(&tokens);
        s.exits.sync(s.stack.ids());
        s.height = 500.;
        let old_max = s.max_scroll();
        assert!(old_max > drag_style::SLOT_PITCH as f32);
        s.scroll = old_max;
        s.leave("a2", ExitKind::Dismiss, 0., true);
        let done = now_ms() + 10_000.;
        assert!(s.prune_exits_at(done));
        let new_max = s.max_scroll();
        assert!(new_max < old_max);
        assert_eq!(s.scroll, new_max);
        assert_eq!(s.scroll_from, Some((old_max, done)));
        assert_eq!(s.scroll_top(), 0.);
    }

    #[test]
    fn dust_surface_fills_the_full_card_at_hidpi_and_keeps_delete_hot() {
        use captures_settings::MiniPreviewPlacement as P;
        let tokens = crate::appearance::tokens(Some("dark"), &Default::default());
        let g = Gfx::new(&tokens, false).unwrap();
        let (img_w, img_h) = (284u32, 160u32);
        let bgra = vec![255u8; (img_w * img_h * 4) as usize];
        let img = unsafe {
            g.dc.CreateBitmap(
                D2D_SIZE_U {
                    width: img_w,
                    height: img_h,
                },
                Some(bgra.as_ptr().cast()),
                img_w * 4,
                &D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.,
                    dpiY: 96.,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    colorContext: std::mem::ManuallyDrop::new(None),
                },
            )
            .unwrap()
        };
        let mut s = stack(P::BottomRight, &[false, false]);
        s.card_motion = CardMotion::resolve(&tokens);
        s.exits.sync(s.stack.ids());
        s.cards[0].image = Some(img);
        s.hovered = Some(0);
        s.hot = Some(Hit::Delete(0));
        s.leave("a0", ExitKind::Dust, 0., true);
        assert!(s.dust["a0"].hot_delete);

        let read_pixels = |bitmap: &ID2D1Bitmap1| -> (u32, u32, Vec<u8>) {
            unsafe {
                let px = bitmap.GetPixelSize();
                let read = g
                    .dc
                    .CreateBitmap(
                        px,
                        None,
                        0,
                        &D2D1_BITMAP_PROPERTIES1 {
                            pixelFormat: D2D1_PIXEL_FORMAT {
                                format:
                                    windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                            },
                            dpiX: 96.,
                            dpiY: 96.,
                            bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ
                                | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                            colorContext: std::mem::ManuallyDrop::new(None),
                        },
                    )
                    .unwrap();
                read.CopyFromBitmap(None, bitmap, None).unwrap();
                let mapped = read.Map(D2D1_MAP_OPTIONS_READ).unwrap();
                let mut out = vec![0u8; (px.width * px.height * 4) as usize];
                for y in 0..px.height as usize {
                    let src = std::slice::from_raw_parts(
                        mapped.bits.add(y * mapped.pitch as usize),
                        px.width as usize * 4,
                    );
                    out[y * px.width as usize * 4..(y + 1) * px.width as usize * 4]
                        .copy_from_slice(src);
                }
                read.Unmap().unwrap();
                (px.width, px.height, out)
            }
        };

        let radius = tokens.n("thumbnail-card-radius");
        let delete_btn = s
            .top_controls(0, rect(0., 0., CARD_W, CARD_H))
            .into_iter()
            .find_map(|(hit, r)| matches!(hit, Hit::Delete(0)).then_some(r))
            .unwrap();
        let delete_sample = (
            delete_btn.left + 4.,
            (delete_btn.top + delete_btn.bottom) / 2.,
        );

        for scale in [1.0_f32, 1.5, 2.0] {
            let surface = s
                .dust_surface(&g.dc, &g, &tokens, 0, radius, scale)
                .unwrap();
            let (w, h, pixels) = read_pixels(&surface);
            assert_eq!(w, (CARD_W * scale).ceil() as u32);
            assert_eq!(h, (CARD_H * scale).ceil() as u32);
            let at = |x_dip: f32, y_dip: f32| -> [u8; 4] {
                let x = ((x_dip * scale).round() as u32).min(w - 1) as usize;
                let y = ((y_dip * scale).round() as u32).min(h - 1) as usize;
                let i = (y * w as usize + x) * 4;
                [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
            };
            // Bottom-right interior (outside 1/scale at 150% and 200% DPI): must
            // still contain the dimmed white thumbnail (~128), never solid black
            // `(7, 7, 9)` from `glass-strong-solid`.
            let br = at(CARD_W - 24., CARD_H - 24.);
            assert!(
                br[0] > 80 && br[1] > 80 && br[2] > 80 && br[3] == 255,
                "scale {scale}: bottom-right pixel {br:?} should show dimmed thumbnail, not black"
            );
            // Delete button stays signal-red in the dissolve snapshot.
            let del = at(delete_sample.0, delete_sample.1);
            assert!(
                del[2] > del[0] + 40,
                "scale {scale}: Delete button pixel {del:?} should keep signal-red fill"
            );
            // Blurred chip atlas must also populate the last cell (not shrunk by 1/scale).
            let particles = &s.dust["a0"].particles;
            let chips = dust_chips(
                &g.dc,
                &surface,
                particles,
                (CARD_W, CARD_H, radius),
                0.,
                scale,
            )
            .unwrap();
            let (aw, ah, atlas) = read_pixels(&chips);
            let cols = dust_columns(particles.len());
            let cell = dust_cell(particles);
            let last = particles.len() - 1;
            let (cx, cy) = dust_chip_origin(last, cols, cell);
            let p = &particles[last];
            let sx = (((cx + DUST_CHIP_PAD + p.width as f32 / 2.) * scale).round() as u32)
                .min(aw - 1) as usize;
            let sy = (((cy + DUST_CHIP_PAD + p.height as f32 / 2.) * scale).round() as u32)
                .min(ah - 1) as usize;
            let i = (sy * aw as usize + sx) * 4;
            let chip_px = [atlas[i], atlas[i + 1], atlas[i + 2], atlas[i + 3]];
            assert!(
                chip_px[3] > 100 && chip_px[0] > 40,
                "scale {scale}: last blurred dust chip pixel {chip_px:?} must be populated"
            );
        }
    }
}
