//! The screenshot editor, shipping `ScreenshotEditor.tsx` with the
//! `styles/editor-image.css` rules, as one Win32 window per History artifact.
//! Copy, tools, viewport math, layers and the export plan come from the
//! shared `captures_app::editor_*` modules, as in the GTK4 and AppKit hosts.
//!
//! One worker thread owns the `EditorSession`: rendering, undo, drafts,
//! export and clipboard encoding never run on the UI thread. The worker also
//! converts the session's pixels to premultiplied BGRA and reports the
//! rectangle that changed.
//!
//! The canvas is three retained composition layers inside the viewport:
//! - the page (shadow, border, background or checkerboard), redrawn only when
//!   its on-screen size changes;
//! - the image, one surface at document resolution, uploaded only where an
//!   edit changed pixels; zoom and pan are a compositor transform on its
//!   visual, so they never redraw it;
//! - the overlay (selection outline, in-progress shape or stroke), redrawn
//!   only inside the union of what it showed and what it shows now.
//!
//! Chrome follows the Preferences and History nodes: hover layers, focus
//! rings and the zoom thumb move on the compositor, and nothing redraws at
//! idle.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Weak};
use std::time::Instant;

use captures_app::editor::{
    AlignmentGuide, ClosedShapeCreate, ClosedShapeKind, CropDrag, Document, ElementStyle,
    FreehandPathCreate, GuideOrientation, LayerEdit, OpenShapeCreate, OpenShapeKind, Point,
    Rect as DocRect, ResizeHandle,
};
use captures_app::editor_canvas::CurveHandle;
use captures_app::editor_chrome::{self, RAIL_TOOLS, SHAPE_TOOLS, header};
use captures_app::editor_export::{self, ExportSource, ExportTarget, SavePlan};
use captures_app::editor_output::SavedExport;
use captures_app::editor_session::{
    DraftAutosave, EditorSession, ExportFormat, ExportOptions, ExportQuality, ExportSize,
    OpenRequest, PngOptions, PreviewDamage, Request,
};
use captures_app::editor_viewport::{self, Viewport};
use captures_app::motion::CubicBezier;
use captures_capture::CaptureMode;
use image::RgbaImage;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::gfx::{self, Gfx, Style, Text, rect};
use crate::scene::Rect;
use crate::tokens::Tokens;
use crate::{Options, appearance};

mod background;
mod canvas_hint;
mod crop;
mod curve;
pub use crop::ASPECT_LABEL;
mod compare;
mod eraser;
mod export;
mod fields;
mod import;
mod layer_menu;
mod menu;
mod props;
mod quick_bar;
mod rotate;
mod rows;
mod text;
mod text_section;
mod tips;
pub use compare::Part as ComparePart;
pub use export::Ex;
pub use layer_menu::Act;
pub use menu::MenuKind;
pub use props::{
    CUSTOM, Check, Field, Note, Num, Prop, Range, Row, bounds as range_bounds, range_text,
};
pub use quick_bar::{PARTS as QUICK_PARTS, Quick};

/// `.screenshot-editor { min-width: 860px; min-height: 600px }`; GTK's default.
pub const SIZE: (f32, f32) = (1280., 840.);
const MIN_SIZE: (f32, f32) = (860., 600.);
/// Shipping Fit: `(clientWidth - 56) / width`, 28 px a side.
const FIT_INSET: f64 = 28.;
/// `.screenshot-editor-header` plus its bottom border.
const HEADER_H: f32 = editor_chrome::HEADER_HEIGHT as f32 + 1.;
/// `.screenshot-export-bar`: 8 px padding around a 60 px row, top border.
const BAR_H: f32 = 77.;
const RAIL_W: f32 = editor_chrome::RAIL_WIDTH as f32;
const RAIL_BUTTON: f32 = editor_chrome::RAIL_BUTTON as f32;
const CONTROL_H: f32 = editor_chrome::HEADER_CONTROL as f32;
const ZOOM_BUTTON: f32 = editor_chrome::ZOOM_BUTTON as f32;
const CANVAS_FIELD: f32 = editor_chrome::CANVAS_FIELD as f32;
/// Shipping `sidebarMinWidth` and the 480 px cap.
const SIDEBAR_MIN: f32 = 280.;
const SIDEBAR_MAX: f32 = 480.;
/// `.screenshot-sidebar-resize { width: var(--s-4) }`, centred on the edge.
const DIVIDER_W: f32 = 8.;
/// `.screenshot-layers-heading { min-height: 48px }`.
const HEADING_H: f32 = 48.;
/// A layer row (`min-height: 54px` plus its border) and its 2 px margins.
const ROW_H: f32 = 56.;
const ROW_GAP: f32 = 4.;
/// `screenshot-cta-pulse`: 5 px spread over 2.4 s.
const PULSE_SPREAD: f32 = 5.;
const PULSE_SECONDS: f32 = 2.4;
/// `.screenshot-layer-quick-actions > button`.
const QUICK: (f32, f32) = (25., 28.);
/// `.screenshot-make-copy` switch.
const SWITCH: (f32, f32) = (28., 16.);
/// `--shadow-lg` reach around the page.
const PAGE_BLEED: f32 = 72.;
/// The checkerboard's 16 px period (`background-size: 16px 16px`).
const CHECKER: f32 = 16.;
const KEYBOARD_ZOOM: f64 = 1.25;
const ZOOM_MIN: f64 = 5.;
const ZOOM_MAX: f64 = 800.;
/// A gesture shorter than this many screen DIPs is a click.
const DRAG_MIN: f64 = 3.;
const SEGMENTS: usize = 16;

const WM_APP_OUTCOME: u32 = WM_APP + 21;
pub(crate) const WM_APP_WAKE: u32 = WM_APP + 22;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_AUTOSAVE: usize = 2;
const TIMER_PREVIEW: usize = 3;
const TIMER_CLOSE: usize = 4;
/// After `release_surfaces`: frees what the compositor still held then.
const TIMER_RELEASE: usize = 6;
/// Ends Copy image's "Copied" confirmation.
const TIMER_COPIED: usize = 7;
/// Clears a saved notice.
const TIMER_NOTICE: usize = 8;
/// How long the saved notice stays, as shipping's 4 s success timer.
const CONFIRM_MS: u32 = 4000;
/// How long Copy image shows Copied before it flips back.
const COPIED_MS: u32 = 1500;
/// The compositor lets go of released surfaces only after its next frames,
/// so the device frees them only on a flush after that.
pub(crate) const RELEASE_SETTLE_MS: u32 = 1000;
/// How long a closed editor's hidden window waits for its draft flush before
/// it is destroyed anyway, as shipping's `SCREENSHOT_EDITOR_DRAFT_CLOSE_FLUSH_MS`.
/// The worker keeps going after that (see `wait_for_workers`).
const CLOSE_FLUSH_MS: u32 = 400;
/// The most quitting, logging off or reopening an artifact waits for a
/// closed editor's worker to finish its queue, so a slow disk cannot hang it.
const WORKER_EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// Gesture previews render incrementally on the worker (only the moved or
/// newly drawn layer's dirty region); cap dispatch at ~60 Hz while `preview_busy`
/// keeps at most one preview in flight.
const PREVIEW_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);

thread_local! {
    static EDITORS: RefCell<Vec<Editor>> = const { RefCell::new(Vec::new()) };
    /// Every editor worker by artifact ID, including closed editors' workers
    /// still finishing their queue.
    static WORKERS: RefCell<Vec<(String, std::thread::JoinHandle<()>)>> =
        const { RefCell::new(Vec::new()) };
}

/// Wait, at most until `deadline`, for `workers` to finish.
fn join_until(workers: Vec<std::thread::JoinHandle<()>>, deadline: Instant) {
    for worker in workers {
        while !worker.is_finished() && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if worker.is_finished() {
            let _ = worker.join();
        }
    }
}

/// Before the process exits: let closed editors' workers finish committing
/// open labels and writing drafts, for at most `WORKER_EXIT_WAIT`.
pub fn wait_for_workers() {
    let workers: Vec<_> = WORKERS.with(|w| w.borrow_mut().drain(..).map(|(_, w)| w).collect());
    join_until(workers, Instant::now() + WORKER_EXIT_WAIT);
}

/// Run `f` on the editor window `hwnd` unless it is borrowed or closed;
/// whatever `f` leaves dirty is guaranteed a frame (see `host::with_host`).
pub fn with_editor<R>(hwnd: HWND, f: impl FnOnce(&mut Editor) -> R) -> Option<R> {
    EDITORS.with(|e| {
        let mut e = e.try_borrow_mut().ok()?;
        let editor = e.iter_mut().find(|editor| editor.hwnd == hwnd)?;
        let result = f(editor);
        editor.wake();
        editor.tell_presence();
        Some(result)
    })
}

/// Paint one editor window if due and raise any UIA events; used by
/// `DropTarget` and `drag::service_during_drag` while OLE's modal `DoDragDrop`
/// blocks the main host loop.
pub fn service_window(hwnd: HWND) -> bool {
    let serviced = with_editor(hwnd, |e| {
        e.woken = false;
        let (again, events) = e.service();
        (again, crate::editor_uia::describe(e, events))
    });
    if let Some((again, events)) = serviced {
        if !events.is_empty() {
            crate::editor_uia::raise(hwnd, &events);
        }
        return again;
    }
    false
}

/// Paint every open editor window that has pending work.
pub fn service_all() {
    for hwnd in windows() {
        service_window(hwnd);
    }
}

/// Every open editor window.
pub fn windows() -> Vec<HWND> {
    EDITORS.with(|e| {
        e.try_borrow()
            .map(|e| e.iter().map(|editor| editor.hwnd).collect())
            .unwrap_or_default()
    })
}

pub fn exists() -> bool {
    EDITORS.with(|e| e.try_borrow().map_or(true, |e| !e.is_empty()))
}

/// Every capture an open screenshot editor shows (shipping
/// `collectEditorSourceArtifactIds`, macOS `presentArtifactIDs`): the opened
/// capture while its image layer remains, plus captures dragged in as
/// layers. Mini previews show these "In editor".
pub fn ids() -> Vec<String> {
    EDITORS.with(|e| {
        e.try_borrow()
            .map(|e| {
                e.iter()
                    .filter(|editor| !editor.closing)
                    .flat_map(Editor::present_ids)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Each open screenshot editor's artifact and window, for an update restart.
pub fn handles() -> Vec<(String, HWND)> {
    EDITORS.with(|e| {
        e.try_borrow()
            .map(|e| {
                e.iter()
                    .filter(|editor| !editor.closing)
                    .map(|editor| (editor.artifact_id.clone(), editor.hwnd))
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Something that takes focus or a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The restored-draft banner's Dismiss.
    Dismiss,
    /// The Canvas group's Trim edges.
    Trim,
    Undo,
    Redo,
    Fit,
    ZoomOut,
    Slider,
    ZoomIn,
    /// A rail tool, in `RAIL_TOOLS` order (Shapes opens the flyout).
    Tool(usize),
    /// A Shapes flyout item, in `SHAPE_TOOLS` order.
    Shape(usize),
    /// `.screenshot-sidebar-resize`.
    Divider,
    /// A Layers row (top layer first), its visibility and lock toggles.
    Layer(usize),
    Eye(usize),
    Lock(usize),
    Copy,
    SaveAsNew,
    Save,
    /// A Tool properties control.
    Prop(Prop),
    /// The Canvas group's Background color trigger.
    Background,
    /// The header's Add images and the Layers heading's Add image layer.
    AddImages,
    AddLayer,
    /// The save row's Export settings disclosure and Change save location.
    ExportSettings,
    Change,
    /// A Layers row's ⋯, which opens its settings card.
    More(usize),
    /// A button of the open layer settings card.
    LayerAct(layer_menu::Act),
    /// A control of the compression comparison over the canvas.
    Compare(compare::Part),
    /// `.screenshot-canvas-expand-action` beside a layer past the canvas.
    Expand,
}

/// Accessibility notifications, raised after the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Focus(Target),
    /// A toggle's pressed or checked state changed.
    Toggled(Target),
    /// A slider's or separator's value changed.
    Value(Target),
    /// Which elements exist changed (layers, the flyout, the banner).
    Structure,
    /// The export notice changed (`role="status"`).
    Notice,
    /// A confirmation for screen readers only (shipping's live region).
    Announce(&'static str),
    /// The inline text field took focus.
    InlineFocus,
    /// The inline text field's value changed.
    InlineText,
    /// A popup trigger opened or closed (ExpandCollapse state).
    Expanded(Target),
    /// The open popup's highlighted row moved.
    MenuActive(usize),
    /// The Properties body scrolled.
    Scrolled,
    /// The rename input opened (focus moves into it).
    RenameFocus,
    /// The rename input's value changed.
    RenameText,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer {
    Base,
    Lit,
    Ring,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Group,
    /// `.screenshot-editor-draft-banner`.
    Banner,
    /// `.screenshot-editor-header` with the Canvas toolbar.
    Header,
    /// `.screenshot-tool-rail`.
    Rail,
    /// `.screenshot-canvas-viewport`'s well; clips the canvas layers.
    Well,
    Page,
    Image,
    Overlay,
    /// The Expand canvas glow around the grown canvas, breathed and
    /// sprinkled with particles on the compositor.
    ExpandGlow,
    /// The inline text caret, blinking on the compositor.
    Caret,
    /// The quick format bar over a selected label.
    QuickBar,
    /// `.screenshot-sidebar` background, borders and section rule.
    Sidebar,
    /// `.screenshot-layers-heading`.
    LayersHeading,
    /// The layer list's clip.
    List,
    /// `.screenshot-properties-heading`.
    Properties,
    /// The Properties section under the heading: legends and its rule.
    PropsBody,
    /// `.screenshot-export-bar`.
    Bar,
    /// The zoom group's frame, the disabled preset readout and Add images.
    Zoom,
    /// `.screenshot-editor-zoom-slider`'s thumb, moved on the compositor.
    Thumb,
    /// `.screenshot-tool-flyout`.
    Flyout,
    /// `.screenshot-canvas-bg-menu`.
    BgMenu,
    /// `.screenshot-layer-menu-panel` and its scrolling sections.
    LayerCard,
    LayerScroll,
    /// `.compression-preview-frame` over the canvas.
    Compare,
    /// The Text style menu or the Font list, and its highlighted row.
    Menu,
    MenuLit,
    /// A focused property input's caret, blinking on the compositor.
    FieldCaret,
    /// The Properties scrollbar thumb (`base.css` `::-webkit-scrollbar`),
    /// moved on the compositor while scrolling.
    PropsThumb,
    /// The Layers drop line while a row is dragged.
    DropLine,
    /// Apply crop's `screenshot-cta-pulse` ring, grown and faded on the
    /// compositor.
    Pulse,
    /// The tooltip or rail label above everything, faded on the compositor.
    Tip,
    Ctl(Target, Layer),
}

struct Node {
    parent: Option<usize>,
    kind: Kind,
    rect: Rect,
    bleed: f32,
    opacity: f32,
    visible: bool,
    clip: bool,
    dirty: bool,
    props: bool,
}

struct Motion {
    node: usize,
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

#[derive(Clone, Copy)]
struct Layered {
    base: usize,
    lit: usize,
    ring: usize,
}

/// One Layers row, top layer first.
pub struct LayerItem {
    pub id: String,
    pub name: String,
    pub kind: &'static str,
    pub icon: &'static str,
    pub is_image: bool,
    pub visible: bool,
    pub locked: bool,
    pub visibility_label: String,
    pub lock_label: String,
    pub menu_label: String,
    /// The session's row thumbnail (`refresh_layer_thumbnails`), if any.
    pub thumb: Option<Arc<Thumb>>,
}

/// A layer row thumbnail as premultiplied BGRA, converted once on the
/// worker when the session renders a new one.
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Thumb {
    fn from_rgba(image: &RgbaImage) -> Self {
        let mut bgra = Vec::with_capacity(image.as_raw().len());
        for px in image.pixels() {
            let [r, g, b, a] = px.0;
            let p = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
            bgra.extend_from_slice(&[p(b), p(g), p(r), a]);
        }
        Thumb {
            width: image.width(),
            height: image.height(),
            bgra,
        }
    }
}

/// Changed document pixels as premultiplied BGRA: only the `damage`
/// rectangle `(x, y, w, h)`, packed row by row, or with no damage the whole
/// `width`×`height` image. Only the changed area crosses threads and gets
/// converted; the UI patches it into its own `Image`.
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub damage: Option<(u32, u32, u32, u32)>,
}

/// The UI's copy of the document's pixels as premultiplied BGRA, owned by
/// the UI alone so a patch never copies the whole image.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// What the worker publishes after every edit.
pub struct Presented {
    pub document: Document,
    pub layers: Vec<LayerItem>,
    pub outlines: BTreeMap<String, [Point; 4]>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub style: ElementStyle,
    pub arrow_stroke_width: f64,
    pub has_draft: bool,
    /// Shipping `canTrimEdges`.
    pub can_trim: bool,
    /// What Trim edges would cut, for its hover preview.
    pub trim_preview: Option<captures_app::editor_canvas::CanvasTrimPreview>,
    /// Each layer hanging past the canvas, for Expand canvas.
    pub canvas_expand: BTreeMap<String, captures_app::editor_canvas::CanvasExpandPreview>,
    /// The layer card's Merge down, Merge visible and Flatten states.
    pub merge_down_ids: Vec<String>,
    pub can_merge_visible: bool,
    pub can_flatten: bool,
    /// The session's active inline text input.
    pub active_input: Option<text::ActiveInput>,
    /// Font family keys to the bundled family names.
    pub font_families: BTreeMap<String, String>,
    /// Shipping's initial text size for new labels.
    pub text_size: f64,
    /// Resolved shape and path controls per layer ID.
    pub controls: BTreeMap<String, props::Values>,
    pub source: Option<ExportSource>,
    /// New pixels, when they changed.
    pub pixels: Option<Pixels>,
    /// The committed frame itself, shared with the session (no copy): it
    /// rebuilds the image surface after the window released it.
    pub frame: Arc<RgbaImage>,
}

enum Job {
    Apply(Request),
    Save {
        plan: SavePlan,
        options: ExportOptions,
        mode: CaptureMode,
    },
    /// Encode the image to copy; `dib` also builds `CF_DIB` up front, when
    /// no resident app can render it on paste.
    Copy {
        dib: bool,
    },
    Autosave,
    /// Closing: write the draft, then report `Outcome::Flushed`.
    Flush,
    /// Render an uncommitted gesture without touching history; when `card` is
    /// true, forward the already-rendered frame to the mini preview thumbnail
    /// thread without a second render.
    Preview {
        request: Request,
        card: bool,
    },
    /// Publish the session's pixels again (a cancelled preview).
    Refresh,
    /// Restore the capture's mini preview card to the committed canvas pixels
    /// when a drawing gesture ends without committing.
    CardReset,
    /// Decode images and add them as one undoable edit.
    Import {
        source: import::Source,
        selected: Option<String>,
        point: Option<Point>,
    },
    /// Encode the document as Save would, for Est. size.
    Estimate {
        options: ExportOptions,
        /// Also decode the encode for the before/after comparison.
        compare: bool,
    },
}

/// A preview's changed pixels and selection outlines.
type Previewed = (
    Option<Pixels>,
    BTreeMap<String, [Point; 4]>,
    Vec<AlignmentGuide>,
);

enum Outcome {
    Presented(Box<Presented>),
    Preview(std::result::Result<Previewed, String>),
    Saved(std::result::Result<(SavePlan, SavedExport), String>),
    Copied(std::result::Result<(Vec<u8>, Option<Vec<u8>>), String>),
    Failed(String),
    /// `Job::Autosave` wrote the draft to disk.
    DraftSaved,
    /// `Job::Flush` finished.
    Flushed,
    /// `Job::Import` added layers; the last one's ID.
    Imported(Box<Presented>, String),
    /// `Job::Estimate`'s encode.
    Estimated(
        std::result::Result<editor_export::ExportEstimate, String>,
        Option<Image>,
    ),
    /// The canvas at mini preview size.
    Thumbnail(RgbaImage),
}

#[derive(Clone, Debug, PartialEq)]
enum Gesture {
    /// Staging a crop rectangle.
    Crop(CropDrag),
    /// Drawing a shape, line or arrow.
    Shape {
        tool: &'static str,
        start: Point,
        end: Point,
    },
    Freehand(Vec<Point>),
    /// Moving the selected layer by the pointer's document delta.
    Move {
        id: String,
        start: Point,
        end: Point,
    },
    /// An Erase or Restore brush stroke.
    Brush(Vec<Point>),
    /// Dragging a selection grip.
    Resize {
        id: String,
        handle: ResizeHandle,
        start: Point,
        end: Point,
    },
    /// Dragging a selected line's or arrow's endpoint or curve dot.
    Curve {
        id: String,
        handle: CurveHandle,
        start: Point,
        end: Point,
    },
    /// Turning the selected layer by its rotate handle, from the outline
    /// and rotation it had at the press.
    Rotate {
        id: String,
        outline: [Point; 4],
        initial: f64,
        start: Point,
        end: Point,
    },
    /// Panning from the viewport it started with, from a client point.
    Pan {
        from: Viewport,
        x: f32,
        y: f32,
    },
}

/// Laid-out regions in client DIPs.
#[derive(Clone, Copy, Default)]
pub struct Layout {
    pub banner: Rect,
    pub header: Rect,
    pub rail: Rect,
    pub well: Rect,
    pub sidebar: Rect,
    pub layers: Rect,
    pub list: Rect,
    pub properties: Rect,
    pub bar: Rect,
    pub canvas_group: Rect,
    pub width_box: Rect,
    pub height_box: Rect,
    pub trim: Rect,
    pub background: Rect,
    pub zoom: Rect,
    pub preset: Rect,
    pub add_images: Rect,
    pub add_layer: Rect,
    pub flyout: Rect,
    pub export_settings: Rect,
    /// The open .screenshot-export-settings panel and its items, in
    /// `export::ITEMS` order (empty when hidden).
    pub panel: Rect,
    pub items: [Rect; export::ITEMS.len()],
    pub filename: Rect,
    pub suffix: Rect,
    pub change: Rect,
    pub folder: Rect,
    pub hint: Rect,
    pub notice_line: Rect,
    pub hint_line: Rect,
    pub switch_label: Rect,
    pub buttons: [Rect; SLOTS],
    compact: bool,
}

pub struct Editor {
    pub hwnd: HWND,
    pub g: Gfx,
    pub t: Tokens,
    pub artifact_id: String,
    settings_file: PathBuf,
    appearance: Option<String>,
    /// The settings' save folder, for screenshots without a source file;
    /// empty when the settings file exists but can't be read.
    output_directory: PathBuf,
    /// Why `output_directory` is empty: Save reports it rather than
    /// quietly targeting the default Captures folder.
    settings_error: Option<String>,
    default_stem: String,
    mode: CaptureMode,
    pub scale: f32,
    reduced_motion: bool,
    jobs: Sender<Job>,
    outcomes: Receiver<Outcome>,
    pub presented: Option<Presented>,
    /// The offscreen renderer's pixels. A window keeps no copy: its image
    /// surface holds them, rebuilt from `Presented::frame` when needed.
    image: Option<Image>,
    /// The document's size in pixels, once the worker sent them.
    image_size: Option<(u32, u32)>,
    /// Pixels still to upload to the image surface, oldest first.
    uploads: Vec<Pixels>,
    /// Minimized or hidden: the composition surfaces are released until
    /// the window shows again.
    released: bool,
    pub viewport: Viewport,
    pub tool: &'static str,
    pub last_shape: usize,
    pub selected: Option<String>,
    gesture: Option<Gesture>,
    target: Option<ExportTarget>,
    options: ExportOptions,
    export: export::ExportUi,
    /// Change…'s folder picker, opened once the window is released.
    pick_folder: bool,
    pub notice: Option<(String, bool)>,
    /// An edit is with the worker; live edits queue behind it. It greys
    /// nothing: like shipping, only Save's export bar waits (`saving`).
    busy: bool,
    /// A Save is with the worker (shipping `busy === "saving"`): only the
    /// export bar's save inputs are disabled, and another Save is refused.
    saving: bool,
    /// Copy image shows Copied with a check until `TIMER_COPIED`.
    copied: bool,
    pub banner: bool,
    /// Shipping `preferredSidebarWidth`: window-local, never in the document.
    sidebar_pref: Option<f32>,
    divider_drag: Option<(f32, f32)>,
    slider_drag: bool,
    pub flyout: bool,
    pub list_scroll: f32,
    /// New-tool defaults, adopted once from the session.
    defaults: Option<props::Defaults>,
    props: Vec<props::Laid>,
    props_height: f32,
    pub props_scroll: f32,
    props_clip: usize,
    props_body: usize,
    props_thumb: usize,
    /// A thumb drag: the pointer y and the scroll it started from.
    thumb_drag: Option<(f32, f32)>,
    thumb_hover: bool,
    /// A slider drag in progress and its value.
    range_drag: Option<(Range, f64)>,
    /// The latest live edit waiting for the one in flight.
    pending: Option<Request>,
    /// A layer a request in flight creates (a duplicate, paste or import),
    /// selected once a reply contains it.
    select_after: Option<String>,
    /// The clipboard sequence number of this editor's layer Copy marker.
    layer_marker: Option<u32>,
    /// Files are being dragged over the window, and where they would land.
    drop_active: bool,
    drop_guide: Option<captures_app::editor_session::ImageDropGuide>,
    /// Numbers each label Size or Text change, so none fold into another.
    edit_seq: u64,
    /// A custom color to ask for once the window is released.
    pick_color: Option<Field>,
    /// Add images' file picker, opened once the window is released.
    pick_images: bool,
    /// Eraser mode and settings, window-local like shipping's.
    pub eraser: props::Eraser,
    /// The staged crop rectangle (shipping `cropSelection`).
    pub crop: Option<DocRect>,
    /// The Aspect ratio select's choice, in `crop::ASPECTS` order.
    pub crop_aspect: usize,
    /// Shipping's window-local `rotationSnapDegrees`.
    pub rotation_snap: f64,
    /// The Text tool's open label.
    inline: Option<text::Inline>,
    /// The open Text style menu or Font list.
    menu: Option<menu::Menu>,
    menu_node: usize,
    menu_lit: usize,
    /// The menu row under a press, chosen on release.
    menu_press: Option<usize>,
    /// The focused property input and its caret.
    field: Option<fields::FieldEdit>,
    /// An image layer's open inline rename, and its caret over the list.
    rename: Option<rows::Rename>,
    rename_caret: usize,
    /// A pressed or dragged Layers row, its drop line, and a layer moved by
    /// keyboard whose row keeps focus once the reply arrives.
    row_drag: Option<rows::RowDrag>,
    drop_line: usize,
    row_follow: Option<String>,
    field_caret: usize,
    /// The caret of a focused Canvas W or H, in the header.
    header_caret: usize,
    /// The caret of the focused filename or export field, in the bar.
    bar_caret: usize,
    /// Shipping `defaultTextStyle` and `defaultFontSize`: window-local; the
    /// size starts at the session's `text_size`.
    text_preset: &'static str,
    text_size: Option<f64>,
    input_counter: u32,
    caret: usize,
    caret_blink: bool,
    caret_color: Option<[u32; 4]>,
    high_surrogate: Option<u16>,
    /// The IME is enabled (only while a label is open).
    ime: bool,
    /// Selecting text with the pointer.
    text_drag: bool,
    /// A drawing gesture forwarded a preview frame to the capture's mini
    /// preview card; reset it if the gesture cancels without committing.
    card_previewed: bool,
    /// A gesture preview is with the worker; another is due after it.
    preview_busy: bool,
    preview_dirty: bool,
    /// When the last preview went to the worker and whether a timer will send
    /// the next once `PREVIEW_INTERVAL` elapses.
    preview_sent: Option<Instant>,
    preview_timer: bool,
    /// The resized layer's outline from the latest preview.
    preview_outline: Option<[Point; 4]>,
    /// A released move, resize or rotate's outline, kept until the committed
    /// result replaces it so the selection doesn't snap back meanwhile.
    held_outline: Option<(String, [Point; 4])>,
    /// Shipping's alignment snap guides from the latest move or grip preview.
    guides: Vec<AlignmentGuide>,
    autosave: DraftAutosave,
    pub w: f32,
    pub h: f32,
    pub l: Layout,
    pub hover: Option<Target>,
    pub focus: Option<Target>,
    focus_visible: bool,
    pressed: Option<Target>,
    pointer: Option<(f32, f32)>,
    tracking: bool,
    nodes: Vec<Node>,
    children: Vec<Vec<usize>>,
    well: usize,
    page: usize,
    image_node: usize,
    overlay: usize,
    layers_heading: usize,
    list: usize,
    /// Above the rows (created later): the rename caret and drop line.
    list_over: usize,
    /// Apply crop's pulse ring, and whether its new visual needs the animation.
    pulse: usize,
    pulse_fresh: bool,
    /// The tooltip's node and state.
    tip_node: usize,
    tips: tips::Tips,
    properties: usize,
    bar: usize,
    header: usize,
    banner_node: usize,
    zoom: usize,
    thumb: usize,
    flyout_node: usize,
    /// The Background color card, whether it's open, and shipping's
    /// `lastSolid`.
    bg_menu: usize,
    bg_open: bool,
    /// The open layer settings card's layer and its scroll, and its frame,
    /// scroll clip and scrolling body.
    layer_card: Option<String>,
    card_scroll: f32,
    card_node: usize,
    card_clip: usize,
    card_body: usize,
    /// The compression comparison and its frame.
    compare: compare::CompareUi,
    compare_node: usize,
    last_solid: String,
    controls: Vec<(Target, Layered)>,
    /// Layer rows built so far; rows past the layer count are hidden.
    rows: usize,
    /// Where the page was last drawn relative to the image, for its redraw.
    page_key: (f32, f32, f32, f32),
    page_solid_edges_outside: Option<String>,
    /// The overlay's last drawn box, well-relative DIPs.
    overlay_drawn: (Option<Rect>, Option<Rect>),
    /// The overlay surface was just created and has never been drawn:
    /// DirectComposition rejects a partial `BeginDraw` on it (E_INVALIDARG).
    overlay_fresh: bool,
    /// Something other than the brush ring changed since the last overlay
    /// draw (a staged crop can change inside the same bounds).
    overlay_rest_dirty: bool,
    /// The Expand canvas glow layer, what it last drew, and its pending
    /// compositor work: restart its breathing, rebuild its particles.
    glow_node: usize,
    glow_key: Option<canvas_hint::GlowKey>,
    glow_breathe: bool,
    glow_particles_dirty: bool,
    glow_particles: Vec<IDCompositionVisual3>,
    /// The particles' shared dot surface and its pixel size.
    glow_dot: Option<(IDCompositionSurface, u32)>,
    /// Whether the overlay last drew the Trim edges preview.
    trim_shown: bool,
    /// The Expand canvas preview and armed state the overlay last drew.
    expand_shown: Option<(captures_app::editor_canvas::CanvasExpandPreview, bool)>,
    /// The quick format bar's card and the text size it last drew.
    quick_node: usize,
    /// What the quick bar card last drew: its kind and readout.
    quick_drawn: Option<(u8, f64)>,
    /// The layer bar's opacity while its slider is dragged.
    quick_opacity_drag: Option<f64>,
    motions: Vec<Motion>,
    dcomp: Option<IDCompositionDesktopDevice>,
    _target: Option<IDCompositionTarget>,
    visuals: Vec<Option<IDCompositionVisual3>>,
    surfaces: Vec<Option<(IDCompositionSurface, (u32, u32))>>,
    offsets: Vec<(f32, f32)>,
    pub need: bool,
    relayout: bool,
    /// A `WM_APP_WAKE` was posted since the loop last checked `need`.
    pub(crate) woken: bool,
    pub events: Vec<Event>,
    /// Close was requested: the window is hidden while the worker commits
    /// an open label and flushes the draft.
    closing: bool,
    /// The flush finished or timed out; `wndproc` destroys the window.
    close_ready: bool,
    /// [`Editor::presence_digest`] as the mini previews were last told.
    presence_told: u64,
}

fn closed_kind(tool: &str) -> Option<ClosedShapeKind> {
    Some(match tool {
        "rectangle" => ClosedShapeKind::Rectangle,
        "ellipse" => ClosedShapeKind::Ellipse,
        "triangle" => ClosedShapeKind::Triangle,
        "diamond" => ClosedShapeKind::Diamond,
        "star" => ClosedShapeKind::Star,
        _ => return None,
    })
}

fn open_kind(tool: &str) -> Option<OpenShapeKind> {
    Some(match tool {
        "line" => OpenShapeKind::Line,
        "a" => OpenShapeKind::Arrow,
        _ => return None,
    })
}

/// The rail index of the grouped Shapes button.
fn shapes_index() -> usize {
    RAIL_TOOLS
        .iter()
        .position(|tool| tool.key == editor_chrome::SHAPES_KEY)
        .expect("shapes")
}

fn post(hwnd: isize, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
    }
}

/// Straight RGBA inside `(x, y, w, h)` as packed premultiplied BGRA.
fn convert(src: &RgbaImage, (x, y, w, h): (u32, u32, u32, u32)) -> Vec<u8> {
    let width = src.width() as usize;
    let raw = src.as_raw();
    let row_bytes = w as usize * 4;
    let mut out = vec![0; row_bytes * h as usize];
    let rows = |first: usize, out: &mut [u8]| {
        for (i, dst) in out.chunks_exact_mut(row_bytes).enumerate() {
            let start = ((y as usize + first + i) * width + x as usize) * 4;
            for (d, s) in dst
                .chunks_exact_mut(4)
                .zip(raw[start..start + row_bytes].chunks_exact(4))
            {
                match s[3] {
                    255 => d.copy_from_slice(&[s[2], s[1], s[0], 255]),
                    0 => d.copy_from_slice(&[0, 0, 0, 0]),
                    alpha => {
                        let a = u32::from(alpha);
                        let pm = |c: u8| ((u32::from(c) * a + 127) / 255) as u8;
                        d.copy_from_slice(&[pm(s[2]), pm(s[1]), pm(s[0]), alpha]);
                    }
                }
            }
        }
    };
    // A whole 4K frame took 25-39 ms on one thread, before the editor's
    // first image could show; small damage stays on this one.
    let bands = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    if out.len() < 4 << 20 || bands == 1 {
        if !out.is_empty() {
            rows(0, &mut out);
        }
        return out;
    }
    let band_rows = (h as usize).div_ceil(bands);
    std::thread::scope(|scope| {
        for (band, out) in out.chunks_mut(band_rows * row_bytes).enumerate() {
            scope.spawn(move || rows(band * band_rows, out));
        }
    });
    out
}

/// The rectangle where two equally sized images differ, if any.
fn diff(old: &RgbaImage, new: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let width = new.width() as usize;
    let height = new.height() as usize;
    if width == 0 || height == 0 {
        return None;
    }
    let stride = width * 4;
    let (a, b) = (old.as_raw(), new.as_raw());
    let top = (0..height).find(|&row| {
        let span = row * stride..(row + 1) * stride;
        a[span.clone()] != b[span]
    })?;
    let bottom = (top..height)
        .rev()
        .find(|&row| {
            let span = row * stride..(row + 1) * stride;
            a[span.clone()] != b[span]
        })
        .unwrap_or(top);
    let (mut left, mut right) = (width, 0);
    for row in top..=bottom {
        if left == 0 && right + 1 == width {
            break;
        }
        let span = row * stride..(row + 1) * stride;
        let (la, lb) = (&a[span.clone()], &b[span]);
        if left > 0
            && la[..left * 4] != lb[..left * 4]
            && let Some(first) = (0..left).find(|&x| la[x * 4..x * 4 + 4] != lb[x * 4..x * 4 + 4])
        {
            left = first;
            right = right.max(first);
        }
        let r_start = right + 1;
        if r_start < width
            && la[r_start * 4..] != lb[r_start * 4..]
            && let Some(last) = (r_start..width)
                .rev()
                .find(|&x| la[x * 4..x * 4 + 4] != lb[x * 4..x * 4 + 4])
        {
            right = last;
            left = left.min(last);
        }
    }
    Some((
        left as u32,
        top as u32,
        (right + 1 - left) as u32,
        (bottom + 1 - top) as u32,
    ))
}

/// What the worker last published. `base` is the last frame published
/// without preview damage, which the next diff compares with. While a brush
/// stroke reports its damage, `chain` holds only the identity of the frame on
/// screen and the union of everything it changed since `base`: keeping it
/// weak lets the shared session reuse that frame for the next preview
/// instead of copying it.
#[derive(Default)]
struct Published {
    base: Option<Arc<RgbaImage>>,
    chain: Option<(Weak<RgbaImage>, PixelRect)>,
    /// The thumbnails last sent, by layer ID, with the session image each
    /// came from: an unchanged layer reuses its conversion.
    thumbs: BTreeMap<String, (Arc<RgbaImage>, Arc<Thumb>)>,
    /// Takes each new frame for the capture's mini preview (`live_thumbnail`).
    canvas: Option<Sender<Arc<RgbaImage>>>,
    /// Artifact ID gated on `previews::has_card` before queuing a thumbnail.
    /// `None` in direct unit tests that instantiate `Published::default()`.
    card_id: Option<String>,
}

/// `(x, y, width, height)` in canvas pixels.
type PixelRect = (u32, u32, u32, u32);

impl Published {
    /// Whether `frame` is the live frame currently on screen.
    fn shows(&self, frame: *const RgbaImage) -> bool {
        match &self.chain {
            Some((shown, _)) => shown.strong_count() > 0 && std::ptr::eq(shown.as_ptr(), frame),
            None => self
                .base
                .as_ref()
                .is_some_and(|base| std::ptr::eq(Arc::as_ptr(base), frame)),
        }
    }

    /// Whether `since` identifies the frame on screen, even after
    /// `Arc::try_unwrap` dropped its strong count to 0 while reusing the
    /// buffer in place (`Weak::ptr_eq` remains ABA-safe while both weaks live).
    fn shows_since(&self, since: &Weak<RgbaImage>) -> bool {
        match &self.chain {
            Some((shown, _)) => shown.ptr_eq(since),
            None => self
                .base
                .as_ref()
                .is_some_and(|base| std::ptr::eq(Arc::as_ptr(base), since.as_ptr())),
        }
    }

    fn send_canvas(&self, frame: &Arc<RgbaImage>) {
        if let Some(canvas) = &self.canvas
            && self
                .card_id
                .as_deref()
                .is_none_or(crate::previews::has_card)
        {
            let _ = canvas.send(frame.clone());
        }
    }
}

/// New pixels against the ones on screen: the changed rectangle as
/// premultiplied BGRA (all of it after a resize), or `None` when nothing
/// changed. A preview's own damage replaces the full-image diff when it is
/// relative to the frame on screen.
fn publish(
    rgba: Arc<RgbaImage>,
    damage: Option<PreviewDamage>,
    published: &mut Published,
) -> Option<Pixels> {
    let size = rgba.dimensions();
    if published.shows(Arc::as_ptr(&rgba)) {
        if damage.is_none() {
            // A committed edit adopted the preview frame already on screen:
            // refresh the mini preview card and promote `base` so the stale
            // pre-drag buffer is released.
            published.send_canvas(&rgba);
            published.base = Some(rgba);
            published.chain = None;
        }
        return None;
    }
    if damage.is_none() {
        published.send_canvas(&rgba);
    }
    let pixels = |rect: Option<(u32, u32, u32, u32)>| Pixels {
        width: size.0,
        height: size.1,
        bgra: convert(&rgba, rect.unwrap_or((0, 0, size.0, size.1))),
        damage: rect,
    };
    if let Some(damage) = damage
        && published.shows_since(&damage.since)
        && published
            .base
            .as_ref()
            .is_some_and(|b| b.dimensions() == size)
    {
        let shown = published
            .chain
            .as_ref()
            .map_or(damage.rect, |(_, u)| union(*u, damage.rect));
        published.chain = Some((Arc::downgrade(&rgba), shown));
        return (!empty(damage.rect)).then(|| pixels(Some(damage.rect)));
    }
    // Everything the chain showed differs from `base` too.
    let chained = published.chain.take().map(|(_, shown)| shown);
    let changed = match &published.base {
        Some(old) if old.dimensions() == size => {
            match (diff(old, &rgba), chained.filter(|r| !empty(*r))) {
                (Some(a), Some(b)) => Some(Some(union(a, b))),
                (Some(r), None) | (None, Some(r)) => Some(Some(r)),
                (None, None) => None,
            }
        }
        _ => Some(None),
    };
    published.base = Some(rgba.clone());
    changed.map(pixels)
}

fn empty((_, _, w, h): (u32, u32, u32, u32)) -> bool {
    w == 0 || h == 0
}

/// The rectangle covering both `a` and `b`; an empty one adds nothing.
fn union(a: (u32, u32, u32, u32), b: (u32, u32, u32, u32)) -> (u32, u32, u32, u32) {
    if empty(a) {
        return b;
    }
    if empty(b) {
        return a;
    }
    let (x0, y0) = (a.0.min(b.0), a.1.min(b.1));
    let (x1, y1) = ((a.0 + a.2).max(b.0 + b.2), (a.1 + a.3).max(b.1 + b.3));
    (x0, y0, x1 - x0, y1 - y0)
}

fn present(session: &mut EditorSession, artifact_id: &str, published: &mut Published) -> Presented {
    // Only layers whose preview changed re-render (at most 64 px).
    session.refresh_layer_thumbnails();
    let snapshot = session.snapshot_without_thumbnail_urls();
    let mut thumbs = BTreeMap::new();
    for element in &snapshot.document.elements {
        let id = &element.base().id;
        let Some(image) = session.layer_thumbnail(id) else {
            continue;
        };
        let thumb = match published.thumbs.get(id) {
            Some((source, thumb)) if Arc::ptr_eq(source, &image) => thumb.clone(),
            _ => Arc::new(Thumb::from_rgba(&image)),
        };
        thumbs.insert(id.clone(), (image, thumb));
    }
    published.thumbs = thumbs;
    let layers = snapshot
        .document
        .elements
        .iter()
        .rev()
        .map(|element| {
            let base = element.base();
            let row = snapshot.layer_rows.get(base.id.as_str());
            LayerItem {
                id: base.id.clone(),
                name: row.map_or_else(|| editor_chrome::layer_name(element), |r| r.name.clone()),
                kind: row.map_or(editor_chrome::layer_kind(element), |r| r.kind),
                icon: row.map_or(editor_chrome::layer_icon(element), |r| r.icon),
                is_image: matches!(element, captures_app::editor::Element::Image(_)),
                visible: base.visible,
                locked: base.locked,
                visibility_label: editor_chrome::visibility_label(element),
                lock_label: editor_chrome::lock_label(element),
                menu_label: editor_chrome::menu_label(element),
                thumb: published.thumbs.get(&base.id).map(|(_, t)| t.clone()),
            }
        })
        .collect();
    let frame = session.pixels();
    let pixels = publish(frame.clone(), None, published);
    Presented {
        frame,
        document: snapshot.document.clone(),
        layers,
        outlines: snapshot
            .selection_outlines
            .iter()
            .map(|(id, outline)| ((*id).to_owned(), *outline))
            .collect(),
        can_undo: snapshot.can_undo,
        can_redo: snapshot.can_redo,
        style: snapshot.initial_annotation_style.clone(),
        arrow_stroke_width: snapshot.initial_arrow_stroke_width,
        has_draft: snapshot.has_draft,
        can_trim: snapshot.can_trim,
        trim_preview: snapshot.trim_preview.clone(),
        canvas_expand: snapshot
            .canvas_expand
            .iter()
            .map(|(id, preview)| ((*id).to_owned(), preview.clone()))
            .collect(),
        merge_down_ids: snapshot
            .merge_down_ids
            .iter()
            .map(|id| (*id).to_owned())
            .collect(),
        can_merge_visible: snapshot.can_merge_visible,
        can_flatten: snapshot.can_flatten,
        active_input: snapshot
            .active_text_input
            .as_ref()
            .map(|active| text::ActiveInput {
                input_id: active.input_id.to_owned(),
                layer_id: active.layer_id.to_owned(),
                layout: active.layout.clone(),
            }),
        font_families: snapshot.font_families.cloned().unwrap_or_default(),
        text_size: snapshot.initial_text_size,
        controls: snapshot
            .annotation_controls
            .iter()
            .map(|(id, controls)| {
                let opacity = snapshot
                    .document
                    .elements
                    .iter()
                    .find(|e| e.base().id == *id)
                    .map_or(100., |e| e.base().opacity);
                let mut values = props::Values::from_controls(controls, opacity);
                values.curve = snapshot.curve_handles.get(id).map(|c| props::Curve {
                    bend: c.bend_percent,
                    slider: c.slider,
                    straighten: c.straighten_label,
                });
                ((*id).to_owned(), values)
            })
            .collect(),
        source: snapshot.original_export_path.map(|path| ExportSource {
            artifact_id: snapshot
                .source_artifact_id
                .unwrap_or(artifact_id)
                .to_owned(),
            path: path.to_owned(),
        }),
        pixels,
    }
}

fn open_request(root: &std::path::Path, id: &str) -> OpenRequest {
    OpenRequest {
        drafts_root: root.with_file_name("editor-drafts"),
        history_root: root.to_owned(),
        artifact_id: id.to_owned(),
        source_artifact_id: None,
    }
}

/// `CF_DIB`: a bottom-up 32 bpp BGRA bitmap.
pub(crate) fn dib(image: &RgbaImage) -> Vec<u8> {
    let (w, h) = image.dimensions();
    let row_bytes = (w as usize) * 4;
    let mut out = vec![0u8; 40 + row_bytes * (h as usize)];
    out[0..4].copy_from_slice(&40u32.to_le_bytes());
    out[4..8].copy_from_slice(&w.to_le_bytes());
    out[8..12].copy_from_slice(&h.to_le_bytes());
    out[12..14].copy_from_slice(&1u16.to_le_bytes());
    out[14..16].copy_from_slice(&32u16.to_le_bytes());
    out[20..24].copy_from_slice(&(w * h * 4).to_le_bytes());
    if row_bytes > 0 {
        for (dst_row, src_row) in out[40..]
            .chunks_exact_mut(row_bytes)
            .zip(image.as_raw().chunks_exact(row_bytes).rev())
        {
            for (dst, px) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                dst[0] = px[2];
                dst[1] = px[1];
                dst[2] = px[0];
                dst[3] = px[3];
            }
        }
    }
    out
}

fn spawn_worker(
    root: PathBuf,
    id: String,
    inbox: Receiver<Job>,
    results: Sender<Outcome>,
    hwnd: isize,
    previous: Vec<std::thread::JoinHandle<()>>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("captures-editor".into())
        .spawn(move || {
            // A just-closed editor for this artifact may still be committing
            // its label and writing the draft this session restores.
            join_until(previous, Instant::now() + WORKER_EXIT_WAIT);
            // The capture's mini preview follows the canvas, drawing previews
            // included. Scaling only the newest frame keeps it from lagging.
            let (canvas, frames) = std::sync::mpsc::channel::<Arc<RgbaImage>>();
            let thumbnails = results.clone();
            std::thread::Builder::new()
                .name("captures-editor-thumbnail".into())
                .spawn(move || {
                    while let Ok(mut frame) = frames.recv() {
                        while let Ok(newer) = frames.try_recv() {
                            frame = newer;
                        }
                        let thumbnail = captures_history::live_thumbnail(&frame);
                        if thumbnails.send(Outcome::Thumbnail(thumbnail)).is_err() {
                            return;
                        }
                        post(hwnd, WM_APP_OUTCOME);
                    }
                })
                .expect("editor thumbnail worker");
            let mut published = Published {
                canvas: Some(canvas),
                card_id: Some(id.clone()),
                ..Published::default()
            };
            // The History entry's size: Preserve's Est. size baseline.
            let mut original_bytes = editor_export::original_size_bytes(&root, &id);
            let send = |outcome| {
                let sent = results.send(outcome).is_ok();
                post(hwnd, WM_APP_OUTCOME);
                sent
            };
            let mut session = match EditorSession::open_with_fonts(
                open_request(&root, &id),
                Some(captures_app::editor_fonts::bundled()),
            ) {
                Ok(opened) => {
                    let mut opened = opened;
                    let first = present(&mut opened, &id, &mut published);
                    if !send(Outcome::Presented(Box::new(first))) {
                        return;
                    }
                    opened
                }
                Err(error) => {
                    send(Outcome::Failed(error));
                    return;
                }
            };
            while let Ok(job) = inbox.recv() {
                let session = &mut session;
                let outcome = match job {
                    Job::Apply(request) => match session.execute(request) {
                        Ok(()) => {
                            Outcome::Presented(Box::new(present(session, &id, &mut published)))
                        }
                        Err(error) => Outcome::Failed(error),
                    },
                    Job::Save {
                        plan,
                        options,
                        mode,
                    } => {
                        let result =
                            editor_export::publish(&root, &session.pixels(), &plan, options, mode);
                        if let Ok(saved) = &result {
                            let path = match saved {
                                SavedExport::Saved { path, .. }
                                | SavedExport::SavedWithoutHistory { path, .. } => path,
                            };
                            if let Ok(meta) = std::fs::metadata(path) {
                                original_bytes = Some(meta.len());
                            }
                        }
                        Outcome::Saved(result.map(|saved| (plan, saved)))
                    }
                    Job::Preview { request, card } => Outcome::Preview(
                        session.preview_drawing_with_geometry(request).map(|frame| {
                            if card && frame.damage.is_some() {
                                published.send_canvas(&frame.pixels);
                            }
                            (
                                publish(frame.pixels, frame.damage, &mut published),
                                frame.selection_outlines,
                                frame.guides,
                            )
                        }),
                    ),
                    // Sent when a previewed gesture ends without an edit.
                    Job::Refresh => {
                        session.end_preview();
                        Outcome::Presented(Box::new(present(session, &id, &mut published)))
                    }
                    Job::CardReset => {
                        published.send_canvas(&session.pixels());
                        continue;
                    }
                    Job::Import {
                        source,
                        selected,
                        point,
                    } => match source
                        .decode()
                        .and_then(|images| session.import_sourced_images(images, selected, point))
                    {
                        Ok(layer) => Outcome::Imported(
                            Box::new(present(session, &id, &mut published)),
                            layer,
                        ),
                        Err(error) => Outcome::Failed(error),
                    },
                    // Encoded beside the session so edits keep going.
                    Job::Estimate {
                        options,
                        compare: comparing,
                    } => {
                        let pixels = session.pixels();
                        let results = results.clone();
                        let original = original_bytes;
                        std::thread::spawn(move || {
                            let (estimate, after) =
                                compare::estimate_arc(&pixels, options, original, comparing);
                            if results.send(Outcome::Estimated(estimate, after)).is_ok() {
                                post(hwnd, WM_APP_OUTCOME);
                            }
                        });
                        continue;
                    }
                    Job::Copy { dib: with_dib } => {
                        let pixels = session.pixels();
                        Outcome::Copied(
                            captures_history::encode_png(&pixels)
                                .map(|png| (png, with_dib.then(|| dib(&pixels))))
                                .map_err(|error| error.to_string()),
                        )
                    }
                    Job::Autosave => {
                        match session.execute(Request::AutosaveDraft {
                            updated_at_ms: now_ms(),
                        }) {
                            Ok(_) => Outcome::DraftSaved,
                            Err(error) => {
                                eprintln!("draft autosave failed: {error}");
                                continue;
                            }
                        }
                    }
                    Job::Flush => {
                        if let Err(error) = session.execute(Request::AutosaveDraft {
                            updated_at_ms: now_ms(),
                        }) {
                            eprintln!("draft flush on close failed: {error}");
                        }
                        Outcome::Flushed
                    }
                };
                // A closed window no longer takes results, but the jobs
                // queued before it closed (its open label's Finish and the
                // draft flush) still run; the loop ends once they are done.
                send(outcome);
            }
        })
        .expect("editor worker")
}

/// The worker's job queue and its replies.
type Worker = (Sender<Job>, Receiver<Outcome>);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl Editor {
    #[allow(clippy::too_many_arguments)]
    fn new(
        hwnd: HWND,
        g: Gfx,
        t: Tokens,
        options: &Options,
        artifact_id: String,
        created_at: &str,
        mode: CaptureMode,
        worker: Option<Worker>,
    ) -> Editor {
        // Only a missing settings file means defaults (see History's Save
        // file): an unreadable one leaves no folder and says why.
        let (output_directory, settings_error) =
            match captures_settings::load(&options.settings_file) {
                Ok(settings) => (settings.output_directory.into(), None),
                Err(error) => (
                    PathBuf::new(),
                    Some(format!("Couldn’t read settings: {error}")),
                ),
            };
        let (jobs, outcomes) = worker.unwrap_or_else(|| {
            let (jobs, _) = channel();
            let (_, outcomes) = channel();
            (jobs, outcomes)
        });
        let mut editor = Editor {
            hwnd,
            g,
            t,
            artifact_id,
            settings_file: options.settings_file.clone(),
            appearance: options.appearance.clone(),
            output_directory,
            settings_error,
            default_stem: captures_app::recording_editor_ui::timestamp_stem(created_at),
            mode,
            scale: 1.,
            reduced_motion: false,
            jobs,
            outcomes,
            presented: None,
            image: None,
            image_size: None,
            uploads: Vec::new(),
            released: false,
            viewport: Viewport::default(),
            tool: "v",
            last_shape: 0,
            selected: None,
            gesture: None,
            target: None,
            options: ExportOptions {
                format: ExportFormat::Png,
                quality: ExportQuality::Preserve,
                quality_value: 98,
                max_size_bytes: None,
                png: PngOptions::default(),
                size: ExportSize::Original,
            },
            notice: None,
            busy: true,
            saving: false,
            copied: false,
            banner: false,
            sidebar_pref: None,
            divider_drag: None,
            slider_drag: false,
            flyout: false,
            list_scroll: 0.,
            defaults: None,
            props: Vec::new(),
            props_height: 0.,
            props_scroll: 0.,
            props_clip: 0,
            props_body: 0,
            props_thumb: 0,
            thumb_drag: None,
            thumb_hover: false,
            range_drag: None,
            pending: None,
            select_after: None,
            layer_marker: None,
            drop_active: false,
            drop_guide: None,
            edit_seq: 0,
            pick_color: None,
            pick_images: false,
            pick_folder: false,
            export: export::ExportUi::default(),
            eraser: props::Eraser::default(),
            crop: None,
            crop_aspect: 0,
            rotation_snap: captures_app::editor::DEFAULT_ROTATION_SNAP_DEGREES,
            inline: None,
            menu: None,
            menu_node: 0,
            menu_lit: 0,
            menu_press: None,
            field: None,
            rename: None,
            rename_caret: 0,
            row_drag: None,
            drop_line: 0,
            row_follow: None,
            field_caret: 0,
            header_caret: 0,
            bar_caret: 0,
            text_preset: text::NEW_TEXT_PRESET,
            text_size: None,
            input_counter: 0,
            caret: 0,
            caret_blink: false,
            caret_color: None,
            high_surrogate: None,
            ime: true,
            text_drag: false,
            card_previewed: false,
            preview_busy: false,
            preview_dirty: false,
            preview_sent: None,
            preview_timer: false,
            preview_outline: None,
            held_outline: None,
            guides: Vec::new(),
            autosave: DraftAutosave::default(),
            w: SIZE.0,
            h: SIZE.1,
            l: Layout::default(),
            hover: None,
            focus: None,
            focus_visible: false,
            pressed: None,
            pointer: None,
            tracking: false,
            nodes: Vec::new(),
            children: Vec::new(),
            well: 0,
            page: 0,
            image_node: 0,
            overlay: 0,
            layers_heading: 0,
            list: 0,
            list_over: 0,
            pulse: 0,
            pulse_fresh: false,
            properties: 0,
            bar: 0,
            header: 0,
            banner_node: 0,
            zoom: 0,
            thumb: 0,
            flyout_node: 0,
            bg_menu: 0,
            bg_open: false,
            layer_card: None,
            card_scroll: 0.,
            card_node: 0,
            card_clip: 0,
            card_body: 0,
            compare: compare::CompareUi::default(),
            compare_node: 0,
            last_solid: editor_chrome::colors::DEFAULT_CANVAS_BACKGROUND.into(),
            controls: Vec::new(),
            rows: 0,
            page_key: (0., 0., 0., 0.),
            page_solid_edges_outside: None,
            overlay_drawn: (None, None),
            overlay_fresh: true,
            overlay_rest_dirty: true,
            glow_node: 0,
            glow_key: None,
            glow_breathe: false,
            glow_particles_dirty: false,
            glow_particles: Vec::new(),
            glow_dot: None,
            trim_shown: false,
            tip_node: 0,
            tips: tips::Tips::default(),
            expand_shown: None,
            quick_node: 0,
            quick_drawn: None,
            quick_opacity_drag: None,
            motions: Vec::new(),
            dcomp: None,
            _target: None,
            visuals: Vec::new(),
            surfaces: Vec::new(),
            offsets: Vec::new(),
            need: true,
            relayout: true,
            woken: false,
            events: Vec::new(),
            closing: false,
            close_ready: false,
            presence_told: 0,
        };
        editor.build();
        editor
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
            clip: false,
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

    fn control(&mut self, parent: usize, target: Target, bleed: f32) -> Layered {
        let base = self.add(Some(parent), Kind::Ctl(target, Layer::Base), bleed);
        let lit = self.add(Some(base), Kind::Ctl(target, Layer::Lit), 0.);
        let ring = self.add(Some(base), Kind::Ctl(target, Layer::Ring), 4.);
        self.nodes[lit].opacity = 0.;
        self.nodes[ring].visible = false;
        let layered = Layered { base, lit, ring };
        self.controls.push((target, layered));
        layered
    }

    fn build(&mut self) {
        let root = self.add(None, Kind::Group, 0.);
        self.well = self.add(Some(root), Kind::Well, 0.);
        self.nodes[self.well].clip = true;
        self.page = self.add(Some(self.well), Kind::Page, PAGE_BLEED);
        self.image_node = self.add(Some(self.well), Kind::Image, 0.);
        // Under the overlay, so the selection and its grips stay on top.
        self.glow_node = self.add(Some(self.well), Kind::ExpandGlow, 0.);
        self.nodes[self.glow_node].visible = false;
        self.overlay = self.add(Some(self.well), Kind::Overlay, 0.);
        self.control(self.well, Target::Expand, 0.);
        self.compare_node = self.add(Some(self.well), Kind::Compare, 0.);
        self.nodes[self.compare_node].visible = false;
        for part in compare::PARTS {
            self.control(self.compare_node, Target::Compare(part), compare::BLEED);
        }
        self.caret = self.add(Some(self.well), Kind::Caret, 0.);
        self.nodes[self.caret].visible = false;
        // Above the canvas layers and the comparison it floats over.
        self.quick_node = self.add(Some(self.well), Kind::QuickBar, quick_bar::BLEED);
        self.nodes[self.quick_node].visible = false;
        self.control(
            self.quick_node,
            Target::Prop(Prop::Number(props::Num::QuickSize)),
            0.,
        );
        for part in quick_bar::PARTS {
            self.control(self.quick_node, Target::Prop(Prop::Quick(part)), 0.);
        }
        let rail = self.add(Some(root), Kind::Rail, 0.);
        for i in 0..RAIL_TOOLS.len() {
            self.control(rail, Target::Tool(i), 0.);
        }
        let sidebar = self.add(Some(root), Kind::Sidebar, 0.);
        self.layers_heading = self.add(Some(sidebar), Kind::LayersHeading, 0.);
        self.list = self.add(Some(sidebar), Kind::List, 0.);
        self.nodes[self.list].clip = true;
        self.list_over = self.add(Some(sidebar), Kind::Group, 0.);
        self.nodes[self.list_over].clip = true;
        self.rename_caret = self.add(Some(self.list_over), Kind::FieldCaret, 0.);
        self.nodes[self.rename_caret].visible = false;
        self.drop_line = self.add(Some(self.list_over), Kind::DropLine, rows::DROP_LINE_GLOW);
        self.control(self.layers_heading, Target::AddLayer, 0.);
        self.nodes[self.drop_line].visible = false;
        self.properties = self.add(Some(sidebar), Kind::Properties, 0.);
        self.props_clip = self.add(Some(self.properties), Kind::Group, 0.);
        self.nodes[self.props_clip].clip = true;
        self.props_body = self.add(Some(self.props_clip), Kind::PropsBody, 0.);
        // Under Apply crop, like its `box-shadow`; at rest (the keyframes'
        // 0%) it shows nothing.
        self.pulse = self.add(Some(self.props_body), Kind::Pulse, PULSE_SPREAD + 1.);
        self.nodes[self.pulse].visible = false;
        self.nodes[self.pulse].opacity = 0.;
        for prop in props::all() {
            let bleed = if matches!(prop, Prop::Swatch(..)) {
                4.
            } else {
                0.
            };
            let base = self
                .control(self.props_body, Target::Prop(prop), bleed)
                .base;
            // A number field's steppers sit inside it.
            if let Prop::Number(num) = prop {
                for up in [true, false] {
                    self.control(base, Target::Prop(Prop::Step(num, up)), 0.);
                }
            }
        }
        self.field_caret = self.add(Some(self.props_body), Kind::FieldCaret, 0.);
        self.nodes[self.field_caret].visible = false;
        self.props_thumb = self.add(Some(self.properties), Kind::PropsThumb, 0.);
        self.nodes[self.props_thumb].visible = false;
        self.control(root, Target::Divider, 0.);
        self.header = self.add(Some(root), Kind::Header, 0.);
        // DOM order: Canvas W and H (with their steppers), then Trim edges.
        for num in [Num::CanvasWidth, Num::CanvasHeight] {
            let base = self
                .control(self.header, Target::Prop(Prop::Number(num)), 0.)
                .base;
            for up in [true, false] {
                self.control(base, Target::Prop(Prop::Step(num, up)), 0.);
            }
        }
        self.header_caret = self.add(Some(self.header), Kind::FieldCaret, 0.);
        self.nodes[self.header_caret].visible = false;
        self.control(self.header, Target::Trim, 0.);
        self.control(self.header, Target::Background, 0.);
        self.banner_node = self.add(Some(root), Kind::Banner, 0.);
        self.control(self.banner_node, Target::Dismiss, 0.);
        for target in [Target::Undo, Target::Redo] {
            self.control(self.header, target, 0.);
        }
        self.zoom = self.add(Some(self.header), Kind::Zoom, 0.);
        for target in [
            Target::Fit,
            Target::ZoomOut,
            Target::Slider,
            Target::ZoomIn,
            Target::Prop(Prop::Preset),
        ] {
            self.control(self.zoom, target, 0.);
        }
        self.control(self.header, Target::AddImages, 0.);
        let slider = self.layered(Target::Slider).base;
        self.thumb = self.add(Some(slider), Kind::Thumb, 2.);
        self.bar = self.add(Some(root), Kind::Bar, 0.);
        for target in [Target::Copy, Target::SaveAsNew, Target::Save] {
            self.control(self.bar, target, 0.);
        }
        // The export panel's controls and the save row's, in DOM order.
        for prop in props::bar_props() {
            let base = self.control(self.bar, Target::Prop(prop), 0.).base;
            if let Prop::Number(num) = prop {
                for up in [true, false] {
                    self.control(base, Target::Prop(Prop::Step(num, up)), 0.);
                }
            }
        }
        for target in [Target::ExportSettings, Target::Change] {
            self.control(self.bar, target, 0.);
        }
        self.bar_caret = self.add(Some(self.bar), Kind::FieldCaret, 0.);
        self.nodes[self.bar_caret].visible = false;
        // The flyout floats above the canvas and the sidebar.
        self.flyout_node = self.add(Some(root), Kind::Flyout, menu::MENU_BLEED);
        self.nodes[self.flyout_node].visible = false;
        for i in 0..SHAPE_TOOLS.len() {
            self.control(self.flyout_node, Target::Shape(i), 0.);
        }
        // The Background color card, portalled after the page content.
        self.bg_menu = self.add(Some(root), Kind::BgMenu, menu::MENU_BLEED);
        self.nodes[self.bg_menu].visible = false;
        for prop in Self::bg_menu_props() {
            let bleed = if matches!(prop, Prop::Swatch(..)) {
                4.
            } else {
                0.
            };
            self.control(self.bg_menu, Target::Prop(prop), bleed);
        }
        // The layer settings card, portalled after the page content.
        self.card_node = self.add(Some(root), Kind::LayerCard, menu::MENU_BLEED);
        self.nodes[self.card_node].visible = false;
        self.control(self.card_node, Target::Prop(Prop::Blend), 0.);
        self.control(
            self.card_node,
            Target::Prop(Prop::Range(props::Range::LayerOpacity)),
            0.,
        );
        self.card_clip = self.add(Some(self.card_node), Kind::Group, 0.);
        self.nodes[self.card_clip].clip = true;
        self.card_body = self.add(Some(self.card_clip), Kind::LayerScroll, 0.);
        for act in layer_menu::ACTS {
            let parent = if matches!(act, Act::Duplicate | Act::Delete) {
                self.card_node
            } else {
                self.card_body
            };
            self.control(parent, Target::LayerAct(act), 0.);
        }
        // Property popups float above everything.
        self.menu_node = self.add(Some(root), Kind::Menu, menu::MENU_BLEED);
        self.nodes[self.menu_node].visible = false;
        self.menu_lit = self.add(Some(self.menu_node), Kind::MenuLit, 0.);
        self.nodes[self.menu_lit].visible = false;
        self.tip_node = self.add(Some(root), Kind::Tip, tips::TIP_BLEED);
        self.nodes[self.tip_node].visible = false;
        self.nodes[self.tip_node].opacity = 0.;
    }

    /// Rows for `count` layers.
    fn ensure_rows(&mut self, count: usize) {
        while self.rows < count {
            let i = self.rows;
            let row = self.control(self.list, Target::Layer(i), 0.);
            self.control(row.base, Target::Eye(i), 0.);
            self.control(row.base, Target::Lock(i), 0.);
            self.control(row.base, Target::More(i), 0.);
            self.rows += 1;
        }
    }

    fn layered(&self, target: Target) -> Layered {
        self.controls
            .iter()
            .find(|(t, _)| *t == target)
            .map(|(_, layered)| *layered)
            .expect("control")
    }

    fn wake(&mut self) {
        if self.need && !self.woken && !self.hwnd.is_invalid() {
            self.woken = true;
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_APP_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }

    // ---- state ----

    pub fn layer_count(&self) -> usize {
        self.presented.as_ref().map_or(0, |p| p.layers.len())
    }

    /// The captures this editor shows: its image layers' sources once the
    /// document is up, else the capture it is opening.
    fn present_ids(&self) -> impl Iterator<Item = &str> + '_ {
        let opening = self
            .presented
            .is_none()
            .then_some(self.artifact_id.as_str());
        let layers = self.presented.iter().flat_map(|p| {
            p.document
                .elements
                .iter()
                .filter_map(|element| match element {
                    captures_app::editor::Element::Image(image) => {
                        image.source_artifact_id.as_deref()
                    }
                    _ => None,
                })
        });
        opening.into_iter().chain(layers)
    }

    /// A digest of what [`ids`] reads from this editor: nothing once it is
    /// closing, else [`Editor::present_ids`].
    fn presence_digest(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.closing.hash(&mut hasher);
        if !self.closing {
            match &self.presented {
                None => self.artifact_id.hash(&mut hasher),
                Some(p) => {
                    for element in &p.document.elements {
                        if let captures_app::editor::Element::Image(image) = element
                            && let Some(id) = &image.source_artifact_id
                        {
                            id.hash(&mut hasher);
                        }
                    }
                }
            }
        }
        hasher.finish()
    }

    /// Tell the mini previews when the captures this editor shows changed
    /// (opened, a layer dragged in, removed or undone, closing), for their
    /// "In editor" pills.
    fn tell_presence(&mut self) {
        let digest = self.presence_digest();
        if std::mem::replace(&mut self.presence_told, digest) != digest {
            crate::previews::sync_presence();
        }
    }

    pub fn layer(&self, index: usize) -> Option<&LayerItem> {
        self.presented.as_ref()?.layers.get(index)
    }

    pub fn exists(&self, target: Target) -> bool {
        match target {
            Target::Dismiss => self.banner,
            Target::Undo | Target::Redo => !self.l.compact,
            Target::Shape(_) => self.flyout,
            Target::Layer(i) | Target::Eye(i) | Target::Lock(i) | Target::More(i) => {
                i < self.layer_count()
            }
            Target::LayerAct(act) => self.card_act_exists(act),
            Target::Compare(part) => self.compare_part_exists(part),
            Target::Expand => self.expand_target().is_some(),
            // Shipping hides the toggle when the format can only save a copy.
            Target::SaveAsNew => self.export_view().is_some_and(|v| !v.format_requires_copy),
            Target::Prop(prop) => self.prop_exists(prop),
            _ => true,
        }
    }

    pub fn enabled(&self, target: Target) -> bool {
        let p = self.presented.as_ref();
        let percent = self.zoom_percent().unwrap_or(100.);
        match target {
            Target::Undo => p.is_some_and(|p| p.can_undo),
            // Edits and saves queue on the worker in order (a repeated trim is
            // a no-op), so neither greys anything outside Save's export bar.
            Target::Trim => p.is_some_and(|p| p.can_trim),
            Target::Redo => p.is_some_and(|p| p.can_redo),
            Target::ZoomOut => p.is_some() && percent > ZOOM_MIN + 0.05,
            Target::ZoomIn => p.is_some() && percent < ZOOM_MAX - 0.05,
            Target::Fit | Target::Slider | Target::Background => p.is_some(),
            Target::AddImages | Target::AddLayer => p.is_some(),
            Target::LayerAct(act) => self.card_act_enabled(act),
            Target::Compare(part) => self.compare_part_enabled(part),
            Target::Tool(_) => true,
            Target::Save => {
                self.export_view()
                    .is_some_and(|v| v.plan.is_some() && v.error.is_none())
                    && !self.saving
            }
            Target::SaveAsNew => self.exists(target) && !self.saving,
            Target::Copy => self.image_size.is_some(),
            Target::Change | Target::Prop(Prop::Filename | Prop::Export(export::Ex::Format)) => {
                self.presented.is_some() && !self.saving
            }
            Target::Prop(Prop::Step(num, up)) => {
                self.exists(target) && !self.step_disabled(num, up)
            }
            Target::Prop(Prop::Number(num)) => self.exists(target) && !self.num_disabled(num),
            Target::Prop(Prop::Quick(part)) => self.quick_enabled(part),
            _ => self.exists(target),
        }
    }

    /// Shipping `aria-pressed` / `aria-checked` state.
    pub fn pressed(&self, target: Target) -> Option<bool> {
        Some(match target {
            Target::Tool(i) => self.tool_active(i),
            Target::Shape(i) => SHAPE_TOOLS[i].key == SHAPE_TOOLS[self.last_shape].key,
            Target::Eye(i) => !self.layer(i)?.visible,
            Target::Lock(i) => self.layer(i)?.locked,
            Target::SaveAsNew => self.export_view().is_some_and(|v| v.saving_copy),
            Target::Prop(prop) => return self.prop_pressed(prop),
            _ => return None,
        })
    }

    fn tool_active(&self, index: usize) -> bool {
        let key = RAIL_TOOLS[index].key;
        key == self.tool
            || (key == editor_chrome::SHAPES_KEY && SHAPE_TOOLS.iter().any(|s| s.key == self.tool))
    }

    /// Accessible name, from shipping's `aria-label`s.
    pub fn name(&self, target: Target) -> String {
        match target {
            Target::Dismiss => header::DRAFT_DISMISS_LABEL.into(),
            Target::Trim => header::TRIM.into(),
            Target::Undo => header::UNDO.into(),
            Target::Redo => header::REDO.into(),
            Target::Fit => header::FIT.into(),
            Target::ZoomOut => header::ZOOM_OUT.into(),
            Target::Slider => header::ZOOM_SLIDER.into(),
            Target::ZoomIn => header::ZOOM_IN.into(),
            Target::Tool(i) if RAIL_TOOLS[i].key == editor_chrome::SHAPES_KEY => {
                editor_chrome::SHAPES_LABEL.into()
            }
            Target::Tool(i) => RAIL_TOOLS[i].name(),
            Target::Shape(i) => SHAPE_TOOLS[i].name(),
            Target::Divider => "Resize properties panel".into(),
            Target::Layer(i) => self
                .layer(i)
                .map(|l| format!("{}, {}", l.name, l.kind))
                .unwrap_or_default(),
            Target::Eye(i) => self
                .layer(i)
                .map(|l| l.visibility_label.clone())
                .unwrap_or_default(),
            Target::Lock(i) => self
                .layer(i)
                .map(|l| l.lock_label.clone())
                .unwrap_or_default(),
            Target::Copy if self.copied => "Copied".into(),
            Target::Copy => "Copy image".into(),
            Target::SaveAsNew => "Save as new file".into(),
            Target::Save => "Save".into(),
            Target::Prop(prop) => self.prop_name(prop),
            Target::Background => self.background_label(),
            Target::AddImages => header::ADD_IMAGES.into(),
            Target::AddLayer => editor_chrome::layers::ADD.into(),
            Target::ExportSettings => "Export settings".into(),
            Target::Change => "Change save location".into(),
            Target::More(i) => self
                .layer(i)
                .map(|l| l.menu_label.clone())
                .unwrap_or_default(),
            Target::LayerAct(act) => act.name().into(),
            Target::Compare(part) => Self::compare_part_name(part).into(),
            Target::Expand => captures_app::editor_canvas::EXPAND_CANVAS.into(),
        }
    }

    /// Shipping `title` tooltips, as UI Automation help text.
    pub fn help(&self, target: Target) -> String {
        match target {
            Target::Fit => header::FIT_TOOLTIP.into(),
            Target::Trim => header::TRIM_TOOLTIP.into(),
            Target::Undo => "Undo (Command/Ctrl+Z)".into(),
            Target::Redo => "Redo (Command/Ctrl+Shift+Z or Ctrl+Y)".into(),
            Target::ZoomOut => "Zoom out (Command/Ctrl+\u{2212})".into(),
            Target::ZoomIn => "Zoom in (Command/Ctrl++)".into(),
            Target::Shape(i) => SHAPE_TOOLS[i].name(),
            Target::Eye(i) => match self.layer(i) {
                Some(l) if l.visible => "Hide layer".into(),
                Some(_) => "Show layer".into(),
                None => String::new(),
            },
            Target::Lock(i) => match self.layer(i) {
                Some(l) if l.locked => "Unlock layer".into(),
                Some(_) => "Lock layer".into(),
                None => String::new(),
            },
            Target::Background => editor_chrome::colors::BACKGROUND_TOOLTIP.into(),
            Target::Slider => header::ZOOM_SLIDER_TOOLTIP.into(),
            Target::Tool(i) if RAIL_TOOLS[i].key == editor_chrome::SHAPES_KEY => {
                editor_chrome::shapes_tooltip(SHAPE_TOOLS[self.last_shape].key)
            }
            Target::AddLayer => editor_chrome::layers::ADD.into(),
            Target::Divider => "Drag to resize · Double-click to reset".into(),
            Target::SaveAsNew => "Save as a new file and leave the original untouched".into(),
            Target::Save => self.export_view().map(|v| v.hint).unwrap_or_default(),
            Target::Copy => "Copy the edited image to the clipboard. Does not save a file.".into(),
            Target::ExportSettings => self.export_view().map(|v| v.summary).unwrap_or_default(),
            Target::Change => self.save_location(),
            Target::More(_) => "Layer settings and actions".into(),
            Target::LayerAct(act) => act.tip().into(),
            Target::Prop(prop) => self.prop_help(prop),
            _ => String::new(),
        }
    }

    pub fn export_view(&self) -> Option<editor_export::ExportBarView> {
        let (p, target) = (self.presented.as_ref()?, self.target.as_ref()?);
        Some(editor_export::present(
            target,
            self.options,
            (
                p.document.width.round() as u32,
                p.document.height.round() as u32,
            ),
            p.document.background.is_none(),
            self.export.estimate,
        ))
    }

    pub fn filename(&self) -> String {
        self.target
            .as_ref()
            .map_or_else(|| self.default_stem.clone(), |t| t.stem.clone())
    }

    /// Shipping `destinationDirectory`.
    pub fn save_location(&self) -> String {
        self.target.as_ref().map_or_else(
            || self.output_directory.display().to_string(),
            |t| t.directory.display().to_string(),
        )
    }

    /// The footer's warning line; routine save copy stays on Save's tooltip.
    pub fn hint_text(&self) -> String {
        self.export_view()
            .map(|v| v.status_hint)
            .unwrap_or_default()
    }

    /// The notice line: export problems first, then the last action's.
    pub fn notice_text(&self) -> Option<(String, bool)> {
        let no_folder = self
            .target
            .as_ref()
            .is_some_and(|t| t.directory.as_os_str().is_empty());
        if let Some(error) = self.settings_error.as_ref().filter(|_| no_folder) {
            return Some((error.clone(), true));
        }
        match self.export_view().and_then(|v| v.error) {
            Some(error) => Some((error, true)),
            None => self.notice.clone(),
        }
    }

    // ---- viewport ----

    fn document_size(&self) -> Option<(f64, f64)> {
        self.presented
            .as_ref()
            .map(|p| (p.document.width, p.document.height))
    }

    /// `commitCanvasSize`: Canvas W or H, rounded and clamped by the
    /// field, as its own undo step (the session drops a no-op).
    pub(super) fn resize_canvas(&mut self, num: Num, value: f64) {
        let Some((width, height)) = self.document_size() else {
            return;
        };
        let (width, height) = match num {
            Num::CanvasWidth => (value, height),
            _ => (width, value),
        };
        if (width, height) == (self.document_size().unwrap_or_default()) {
            return;
        }
        self.notice = None;
        self.submit(Request::ResizeCanvas { width, height });
    }

    /// The fitted rect inside the well (shipping Fit), well-relative.
    fn fit(&self) -> Option<(DocRect, f64, f64)> {
        let (dw, dh) = self.document_size()?;
        let (width, height) = (f64::from(self.l.well.w), f64::from(self.l.well.h));
        let scale = ((width - 2. * FIT_INSET) / dw)
            .max(0.02)
            .min(((height - 2. * FIT_INSET) / dh).max(0.02))
            .min(1.);
        Some((
            DocRect {
                x: (width - dw * scale) / 2.,
                y: (height - dh * scale) / 2.,
                width: dw * scale,
                height: dh * scale,
            },
            dw,
            dh,
        ))
    }

    /// Where the document lands, well-relative DIPs.
    pub fn image_rect(&self) -> Option<DocRect> {
        let (fit, dw, dh) = self.fit()?;
        self.viewport.rect(fit, dw, dh)
    }

    fn to_document(&self, x: f32, y: f32) -> Option<Point> {
        let r = self.image_rect()?;
        let (dw, dh) = self.document_size()?;
        let (x, y) = (f64::from(x - self.l.well.x), f64::from(y - self.l.well.y));
        Some(Point {
            x: (x - r.x) / r.width * dw,
            y: (y - r.y) / r.height * dh,
        })
    }

    /// A document point in well-relative DIPs.
    fn to_well(&self, point: Point) -> Option<(f32, f32)> {
        let r = self.image_rect()?;
        let (dw, dh) = self.document_size()?;
        Some((
            (r.x + point.x / dw * r.width) as f32,
            (r.y + point.y / dh * r.height) as f32,
        ))
    }

    /// Displayed percent of image pixels.
    pub fn zoom_percent(&self) -> Option<f64> {
        let r = self.image_rect()?;
        let (dw, _) = self.document_size()?;
        Some(r.width / dw * 100.)
    }

    pub fn fit_mode(&self) -> bool {
        self.viewport.zoom_percent == 0.
    }

    /// The preset readout: Fit, or the manual zoom.
    pub fn zoom_text(&self) -> String {
        if self.fit_mode() {
            "Fit".into()
        } else {
            editor_chrome::zoom_label(self.viewport.zoom_percent)
        }
    }

    /// Shipping's slider `aria-valuetext`.
    pub fn slider_text(&self) -> String {
        let percent = self.zoom_percent().unwrap_or(100.);
        if self.fit_mode() {
            format!(
                "Fit ({})",
                editor_chrome::zoom_label((percent * 10.).round() / 10.)
            )
        } else {
            editor_chrome::zoom_label(self.viewport.zoom_percent)
        }
    }

    pub fn slider_value(&self) -> f64 {
        let percent = if self.fit_mode() {
            self.zoom_percent().unwrap_or(100.)
        } else {
            self.viewport.zoom_percent
        };
        (percent.clamp(ZOOM_MIN, ZOOM_MAX) * 10.).round() / 10.
    }

    fn set_viewport(&mut self, viewport: Viewport) {
        if viewport == self.viewport {
            return;
        }
        let zoom_changed = viewport.zoom_percent != self.viewport.zoom_percent;
        self.viewport = viewport;
        self.place_canvas();
        if zoom_changed {
            self.events.push(Event::Value(Target::Slider));
            for target in [Target::Fit, Target::ZoomOut, Target::ZoomIn] {
                let base = self.layered(target).base;
                self.nodes[base].dirty = true;
            }
            self.nodes[self.zoom].dirty = true;
            self.prop_dirty(Prop::Preset);
            self.events.push(Event::Value(Target::Prop(Prop::Preset)));
            self.refresh(false);
        }
        self.need = true;
    }

    pub fn zoom_to(&mut self, percent: f64, anchor: Option<(f32, f32)>) {
        let Some((fit, dw, dh)) = self.fit() else {
            return;
        };
        let (x, y) = anchor.map_or(
            (f64::from(self.l.well.w) / 2., f64::from(self.l.well.h) / 2.),
            |(x, y)| (f64::from(x - self.l.well.x), f64::from(y - self.l.well.y)),
        );
        let mut viewport = self.viewport;
        if viewport.zoom_percent == 0. {
            viewport.zoom_percent = fit.width / dw * 100.;
        }
        if let Some(next) = viewport.zoom_at(fit, dw, dh, percent, Point { x, y }) {
            self.set_viewport(next);
        }
    }

    fn zoom_by(&mut self, factor: f64) {
        if let Some(percent) = self.zoom_percent() {
            self.zoom_to(percent * factor, None);
        }
    }

    pub fn set_slider(&mut self, position: f64) {
        if let Some(percent) = editor_viewport::zoom_from_slider(position) {
            self.zoom_to(percent, None);
        }
    }

    // ---- sidebar ----

    pub fn sidebar_bounds(&self) -> (f32, f32) {
        let max = SIDEBAR_MIN.max(SIDEBAR_MAX.min(self.w - RAIL_W - 360.));
        (SIDEBAR_MIN, max)
    }

    pub fn sidebar_width(&self) -> f32 {
        let (min, max) = self.sidebar_bounds();
        let default = if self.w <= editor_chrome::COMPACT_WIDTH as f32 {
            280.
        } else {
            320.
        };
        self.sidebar_pref.unwrap_or(default).clamp(min, max)
    }

    /// Shipping `resizeSidebar`, or `None` to reset.
    pub fn resize_sidebar(&mut self, width: Option<f32>) {
        let (min, max) = self.sidebar_bounds();
        let next = width.map(|w| w.clamp(min, max).round());
        if next == self.sidebar_pref {
            return;
        }
        let before = self.sidebar_width();
        self.sidebar_pref = next;
        if self.sidebar_width() != before {
            self.relayout = true;
            self.events.push(Event::Value(Target::Divider));
        }
        self.need = true;
    }

    // ---- tools ----

    pub fn select_tool(&mut self, key: &'static str) {
        if let Some(i) = SHAPE_TOOLS.iter().position(|s| s.key == key) {
            self.last_shape = i;
            let shapes = self.layered(Target::Tool(shapes_index()));
            self.nodes[shapes.base].dirty = true;
            self.nodes[shapes.lit].dirty = true;
        }
        if key == self.tool {
            return;
        }
        if self.inline.is_some() {
            self.finish_text_for_tool();
        }
        self.tool = key;
        self.gesture = None;
        self.settle_card();
        if key != "c" {
            self.crop = None;
        }
        for i in 0..RAIL_TOOLS.len() {
            let tool = self.layered(Target::Tool(i));
            self.nodes[tool.base].dirty = true;
            self.nodes[tool.lit].dirty = true;
            self.events.push(Event::Toggled(Target::Tool(i)));
        }
        for i in 0..SHAPE_TOOLS.len() {
            let shape = self.layered(Target::Shape(i));
            self.nodes[shape.base].dirty = true;
            self.nodes[shape.lit].dirty = true;
        }
        self.range_drag = None;
        // `.screenshot-properties` stays mounted, so like its `scrollTop`
        // the scroll stays, clamped by the next layout.
        self.props_changed();
        self.overlay_changed();
        self.refresh(false);
        self.need = true;
    }

    /// `--tool KEY`: start with a rail tool or a grouped shape.
    fn start_tool(&mut self, options: &Options) {
        if let Some(id) = options.select.as_ref().filter(|s| {
            !s.starts_with("drop")
                && !s.starts_with("export")
                && !s.starts_with("tip")
                && !matches!(
                    s.as_str(),
                    "layer-menu"
                        | "text"
                        | "arrow"
                        | "arrow-bent"
                        | "rect"
                        | "rotate"
                        | "trim"
                        | "expand"
                        | "expand-armed"
                        | "erase"
                        | "restore"
                )
        }) {
            if self.layer_count() > 0
                && (0..self.layer_count()).any(|i| self.layer(i).is_some_and(|l| l.id == *id))
            {
                self.set_selected(Some(id.clone()));
            } else {
                eprintln!("--select {id}: no such layer");
            }
        }
        let Some(key) = options.tool.as_deref() else {
            return;
        };
        let rail = RAIL_TOOLS
            .iter()
            .enumerate()
            .find(|(_, t)| t.key == key)
            .map(|(_, t)| t.key);
        let shape = SHAPE_TOOLS.iter().find(|t| t.key == key).map(|t| t.key);
        match rail.or(shape) {
            Some(key) => self.select_tool(key),
            None => eprintln!("--tool {key}: not an editor tool here"),
        }
    }

    pub fn set_flyout(&mut self, open: bool) {
        if open == self.flyout {
            return;
        }
        self.flyout = open;
        if open {
            self.dismiss_tip();
        }
        self.nodes[self.flyout_node].visible = open;
        self.nodes[self.flyout_node].props = true;
        if !open && matches!(self.focus, Some(Target::Shape(_))) {
            self.set_focus(Some(Target::Tool(shapes_index())), true);
        }
        if open {
            // Shipping focuses the checked item.
            self.set_focus(Some(Target::Shape(self.last_shape)), self.focus_visible);
        }
        self.events.push(Event::Structure);
        self.refresh(false);
        self.need = true;
    }

    // ---- actions ----

    fn submit(&mut self, request: Request) {
        if matches!(
            request,
            Request::Undo | Request::Redo | Request::TrimCanvas | Request::ResizeCanvas { .. }
        ) {
            self.set_crop(None);
        }
        if matches!(
            request,
            Request::Undo
                | Request::Redo
                | Request::Layer {
                    edit: LayerEdit::Delete | LayerEdit::Duplicate { .. },
                    ..
                }
        ) {
            self.gesture = None;
            self.settle_card();
        }
        self.busy = true;
        let _ = self.jobs.send(Job::Apply(request));
    }

    pub fn activate(&mut self, target: Target) {
        if !self.enabled(target) {
            return;
        }
        if self.rename.is_some() {
            self.finish_rename(true);
        }
        match target {
            Target::Dismiss => {
                self.banner = false;
                self.relayout = true;
                self.events.push(Event::Structure);
                if self.focus == Some(Target::Dismiss) {
                    self.focus = None;
                }
            }
            Target::Trim => {
                self.notice = None;
                // Trims what is on screen, after the newest queued live edit.
                if let Some(next) = self.pending.take() {
                    self.submit(next);
                }
                self.submit(Request::TrimCanvas);
            }
            Target::Background => self.set_bg_menu(!self.bg_open),
            Target::AddImages | Target::AddLayer => self.pick_images = true,
            Target::ExportSettings => self.toggle_export_settings(),
            Target::More(i) => self.toggle_layer_card(i),
            Target::LayerAct(act) => self.layer_action(act),
            Target::Compare(part) => self.activate_compare(part),
            Target::Expand => self.expand_canvas(),
            Target::Change => self.pick_folder = true,
            Target::Undo => {
                self.set_crop(None);
                self.submit(Request::Undo)
            }
            Target::Redo => {
                self.set_crop(None);
                self.submit(Request::Redo)
            }
            Target::Fit => self.set_viewport(Viewport::default()),
            Target::ZoomOut => self.zoom_by(1. / KEYBOARD_ZOOM),
            Target::ZoomIn => self.zoom_by(KEYBOARD_ZOOM),
            Target::Slider => {}
            Target::Tool(i) if i == shapes_index() => {
                // Shipping: a grouped shape toggles the flyout; another tool
                // activates the last shape and opens it.
                if SHAPE_TOOLS.iter().any(|s| s.key == self.tool) {
                    self.set_flyout(!self.flyout);
                } else {
                    self.select_tool(SHAPE_TOOLS[self.last_shape].key);
                    self.set_flyout(true);
                }
            }
            Target::Tool(i) => {
                self.set_flyout(false);
                self.select_tool(RAIL_TOOLS[i].key);
            }
            Target::Shape(i) => {
                self.select_tool(SHAPE_TOOLS[i].key);
                self.set_flyout(false);
            }
            Target::Divider => self.resize_sidebar(None),
            Target::Layer(i) => {
                let id = self.layer(i).map(|l| l.id.clone());
                self.set_selected(id);
            }
            Target::Eye(i) => {
                if let Some(layer) = self.layer(i) {
                    let (id, visible) = (layer.id.clone(), layer.visible);
                    self.submit(Request::Layer {
                        id,
                        edit: LayerEdit::Visibility { visible: !visible },
                    });
                }
            }
            Target::Lock(i) => {
                if let Some(layer) = self.layer(i) {
                    let (id, locked) = (layer.id.clone(), layer.locked);
                    self.submit(Request::Layer {
                        id,
                        edit: LayerEdit::Lock { locked: !locked },
                    });
                }
            }
            Target::Copy => {
                if self.inline.is_some() {
                    self.queue_text_commit();
                }
                // Like Save, copy the newest queued live edit too.
                if let Some(next) = self.pending.take() {
                    self.submit(next);
                }
                let _ = self.jobs.send(Job::Copy {
                    dib: !crate::live::can_defer_copy(),
                });
            }
            Target::SaveAsNew => {
                let on = !self.pressed(Target::SaveAsNew).unwrap_or(false);
                let format = self.options.format;
                if let Some(target) = self.target.as_mut() {
                    target.set_save_as_new(on, format);
                }
                self.export_changed();
                self.events.push(Event::Toggled(Target::SaveAsNew));
            }
            Target::Save => self.save(),
            Target::Prop(prop) => self.activate_prop(prop),
        }
        self.need = true;
    }

    fn save(&mut self) {
        if self.saving {
            return;
        }
        let Some(plan) = self
            .export_view()
            .filter(|v| v.error.is_none())
            .and_then(|v| v.plan)
        else {
            return;
        };
        if self.inline.is_some() {
            self.queue_text_commit();
        }
        // Save doesn't wait out an edit in flight; the worker takes it after
        // every accepted edit, so send the newest queued live edit first.
        if let Some(next) = self.pending.take() {
            self.submit(next);
        }
        self.saving = true;
        self.set_notice(Some(("Saving…".into(), false)));
        let _ = self.jobs.send(Job::Save {
            plan,
            options: self.options,
            mode: self.mode,
        });
    }

    fn set_notice(&mut self, notice: Option<(String, bool)>) {
        self.notice = notice;
        self.events.push(Event::Notice);
        self.export_changed();
    }

    /// The export bar and the controls that read its state.
    fn export_changed(&mut self) {
        self.relayout = true;
        self.nodes[self.bar].dirty = true;
        // Export settings shows the format · size · estimate summary.
        for target in [
            Target::Save,
            Target::SaveAsNew,
            Target::Copy,
            Target::ExportSettings,
        ] {
            let base = self.layered(target).base;
            self.nodes[base].dirty = true;
        }
        self.refresh(false);
        self.need = true;
    }

    /// Whether a Select press at client `(x, y)` grabs an unlocked layer.
    fn hover_layer(&self, x: f32, y: f32) -> bool {
        let (Some(point), Some(presented)) = (self.to_document(x, y), self.presented.as_ref())
        else {
            return false;
        };
        let scale = self.zoom_percent().unwrap_or(100.) / 100.;
        presented
            .document
            .hit_test(point, 4. / scale)
            .ok()
            .flatten()
            .is_some_and(|element| !element.base().locked)
    }

    /// The selected layer as the session last presented it.
    fn selected_element(&self) -> Option<captures_app::editor::Element> {
        let id = self.selected.as_deref()?;
        self.presented
            .as_ref()?
            .document
            .elements
            .iter()
            .find(|e| e.base().id == id)
            .cloned()
    }

    fn set_selected(&mut self, id: Option<String>) {
        if id == self.selected {
            return;
        }
        self.selected = id;
        // A property input shows the new selection's values; nothing it
        // held is pending (valid entries apply as they are typed). Canvas W
        // and H don't depend on the selection and keep their draft.
        if self
            .field
            .take_if(|e| !matches!(e.prop, Prop::Number(n) if n.is_canvas()))
            .is_some()
        {
            self.hide_field_carets();
            if matches!(self.focus, Some(Target::Prop(_))) {
                self.focus = None;
            }
        }
        self.close_menu();
        for i in 0..self.rows {
            let base = self.layered(Target::Layer(i)).base;
            self.nodes[base].dirty = true;
        }
        self.range_drag = None;
        // `.screenshot-properties` stays mounted, so like its `scrollTop`
        // the scroll stays, clamped by the next layout.
        self.props_changed();
        self.overlay_changed();
        self.need = true;
    }

    fn delete_selected(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let locked = self
            .presented
            .as_ref()
            .is_some_and(|p| p.layers.iter().any(|l| l.id == id && l.locked));
        if !locked {
            self.submit(Request::Layer {
                id,
                edit: LayerEdit::Delete,
            });
        }
    }

    fn receive(&mut self, outcome: Outcome) {
        // Shipping selects the last imported image and returns to Select.
        let outcome = match outcome {
            Outcome::Imported(presented, layer) => {
                self.select_after = Some(layer);
                self.select_tool("v");
                Outcome::Presented(presented)
            }
            outcome => outcome,
        };
        match outcome {
            Outcome::Presented(mut presented) => {
                self.busy = false;
                self.held_outline = None;
                let first = self.presented.is_none();
                if self.defaults.is_none() {
                    self.defaults = Some(props::Defaults {
                        style: presented.style.clone(),
                        arrow_stroke_width: presented.arrow_stroke_width,
                        opacity: 100.,
                    });
                }
                let shown = self.values();
                // Label formatting (Bold, alignment, Style, Font, Size, text)
                // is not in `values`; any change to the selected layer
                // redraws the panel, as after an undo or redo.
                let shown_layer = self.selected_element();
                let old_count = self.layer_count();
                let repainted = presented.pixels.is_some();
                if let Some(pixels) = presented.pixels.take() {
                    self.take_pixels(pixels);
                }
                if first {
                    self.banner = presented.has_draft;
                    self.target = Some(ExportTarget::new(
                        presented.source.clone(),
                        &self.output_directory,
                        &self.default_stem,
                    ));
                } else {
                    self.autosave.edited(Instant::now());
                    self.arm_autosave();
                }
                let count = presented.layers.len();
                let wanted = self
                    .select_after
                    .take_if(|id| presented.layers.iter().any(|l| l.id == *id));
                let selected = if wanted.is_some() {
                    wanted
                } else if !first && count > old_count {
                    // A new layer is on top; select it, as shipping does.
                    presented.layers.first().map(|l| l.id.clone())
                } else {
                    self.selected
                        .clone()
                        .filter(|id| presented.layers.iter().any(|l| l.id == *id))
                };
                let size_changed = self.presented.as_ref().is_none_or(|old| {
                    (old.document.width, old.document.height)
                        != (presented.document.width, presented.document.height)
                });
                let background_changed = self
                    .presented
                    .as_ref()
                    .is_none_or(|old| old.document.background != presented.document.background);
                self.presented = Some(*presented);
                self.selected = selected;
                self.ensure_rows(count);
                if count != old_count {
                    self.events.push(Event::Structure);
                }
                for node in &mut self.nodes {
                    if matches!(
                        node.kind,
                        Kind::Ctl(
                            Target::Layer(_)
                                | Target::Eye(_)
                                | Target::Lock(_)
                                | Target::Undo
                                | Target::Redo,
                            _
                        ) | Kind::LayersHeading
                            | Kind::Bar
                    ) {
                        node.dirty = true;
                    }
                }
                if size_changed {
                    // A crop or first frame: the fit and every canvas layer move.
                    self.nodes[self.header].dirty = true;
                    self.relayout = true;
                    for num in [Num::CanvasWidth, Num::CanvasHeight] {
                        self.prop_dirty(Prop::Number(num));
                        for up in [true, false] {
                            self.prop_dirty(Prop::Step(num, up));
                        }
                    }
                    if self.pending.is_none() {
                        self.sync_field();
                    }
                }
                if background_changed {
                    self.follow_background();
                    self.bg_dirty();
                    self.nodes[self.page].dirty = true;
                    self.events
                        .push(Event::Toggled(Target::Prop(Prop::Check(Check::Solid))));
                }
                self.keep_drag();
                if first || self.values() != shown || self.selected_element() != shown_layer {
                    self.props_changed();
                    // A reply that a queued edit already supersedes must not
                    // reset the text being typed.
                    if self.pending.is_none() {
                        self.sync_field();
                    }
                }
                self.overlay_changed();
                self.events.push(Event::Toggled(Target::Undo));
                self.relayout = true;
                if let Some(next) = self.pending.take() {
                    self.submit(next);
                }
                self.sync_rename();
                self.sync_layer_card();
                self.follow_row();
                self.received_text();
                if repainted || first {
                    self.schedule_estimate();
                }
            }
            Outcome::Estimated(result, after) => self.receive_estimate(result, after),
            Outcome::Thumbnail(image) => {
                crate::previews::show_edited(&self.artifact_id, &image);
                return;
            }
            Outcome::Preview(result) => {
                self.preview_busy = false;
                let layer = match &self.gesture {
                    Some(
                        Gesture::Resize { id, .. }
                        | Gesture::Move { id, .. }
                        | Gesture::Rotate { id, .. }
                        | Gesture::Curve { id, .. },
                    ) => Some(id.clone()),
                    _ => None,
                };
                let drawing = matches!(
                    self.gesture,
                    Some(Gesture::Shape { .. } | Gesture::Freehand(_))
                );
                let previewing =
                    layer.is_some() || drawing || matches!(self.gesture, Some(Gesture::Brush(_)));
                match result {
                    // Only a drag still in progress shows its preview; the
                    // committed result replaces it once the worker publishes.
                    Ok((pixels, outlines, guides)) => {
                        if let Some(pixels) = pixels {
                            self.take_pixels(pixels);
                        }
                        if let Some(id) = layer {
                            self.preview_outline = outlines.get(&id).copied();
                            self.guides = guides;
                            self.overlay_changed();
                        }
                    }
                    // A shape still flat in one direction can't be drawn
                    // yet; the drag keeps going.
                    Err(_) if drawing => {}
                    Err(error) => self.set_notice(Some((error, true))),
                }
                if self.preview_dirty && previewing {
                    self.preview_gesture();
                }
                self.need = true;
                return;
            }
            Outcome::Saved(result) => {
                self.saving = false;
                match result {
                    Ok((plan, saved)) => {
                        let text = editor_export::saved_notice(&plan, &saved);
                        if let Some(target) = self.target.as_mut() {
                            target.record_saved(&saved);
                        }
                        self.export.estimate_dirty = true;
                        crate::previews::refresh_drag(&self.artifact_id);
                        self.set_notice(Some((text, false)));
                        self.arm(TIMER_NOTICE);
                    }
                    Err(error) => self.set_notice(Some((error, true))),
                }
            }
            Outcome::Copied(result) => {
                match result.and_then(|(png, dib)| copy(self.hwnd, png, dib)) {
                    // Shipping confirms on the button itself, not the footer.
                    Ok(()) => {
                        self.copied = true;
                        self.arm(TIMER_COPIED);
                        self.events.push(Event::Announce("Copied to clipboard"));
                        // An earlier error or result no longer applies.
                        if !self.saving && self.notice.is_some() {
                            self.set_notice(None);
                        }
                    }
                    Err(error) => {
                        self.copied = false;
                        self.set_notice(Some((format!("Couldn’t copy: {error}"), true)));
                    }
                }
            }
            Outcome::DraftSaved => {
                crate::previews::refresh_drag(&self.artifact_id);
                return;
            }
            Outcome::Flushed => {
                crate::previews::refresh_drag(&self.artifact_id);
                self.close_ready = self.closing;
            }
            Outcome::Imported(..) => unreachable!("mapped to Presented above"),
            Outcome::Failed(error) => {
                self.busy = false;
                if self.held_outline.take().is_some() {
                    self.overlay_changed();
                }
                self.select_after = None;
                self.set_notice(Some((error, true)));
                if let Some(next) = self.pending.take() {
                    self.submit(next);
                }
                self.text_failed();
            }
        }
        self.export_changed();
        self.need = true;
    }

    /// Queue new pixels for the image surface; the offscreen renderer
    /// patches them into `image` instead.
    fn take_pixels(&mut self, pixels: Pixels) {
        self.need = true;
        let size = (pixels.width, pixels.height);
        if self.dcomp.is_none() {
            patch(&mut self.image, pixels);
        } else if pixels.damage.is_some() && self.image_size == Some(size) {
            self.uploads.push(pixels);
        } else {
            // Whole pixels replace everything queued before them.
            self.uploads = vec![pixels];
        }
        self.image_size = Some(size);
    }

    /// Start (or restart) a confirmation timer: `COPIED_MS` for Copied,
    /// `CONFIRM_MS` otherwise.
    fn arm(&self, timer: usize) {
        if !self.hwnd.is_invalid() {
            let ms = if timer == TIMER_COPIED {
                COPIED_MS
            } else {
                CONFIRM_MS
            };
            unsafe { SetTimer(Some(self.hwnd), timer, ms, None) };
        }
    }

    fn arm_autosave(&mut self) {
        if let Some(due) = self.autosave.deadline()
            && !self.hwnd.is_invalid()
            && !self.closing
        {
            let ms = due.saturating_duration_since(Instant::now()).as_millis() as u32;
            unsafe { SetTimer(Some(self.hwnd), TIMER_AUTOSAVE, ms.max(1), None) };
        }
    }

    /// The close button, Alt+F4 or the system menu. Shipping commits an
    /// open label and flushes the draft before the window goes; the window
    /// hides at once and is destroyed when the flush reports back, or after
    /// `CLOSE_FLUSH_MS` (the worker still finishes the queue then).
    fn request_close(&mut self) {
        if self.closing {
            return;
        }
        self.queue_close();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            SetTimer(Some(self.hwnd), TIMER_CLOSE, CLOSE_FLUSH_MS, None);
        }
    }

    /// Queue, behind every accepted edit, the open label's commit and the
    /// final draft flush. Autosave skips while a label is open, so without
    /// the commit a label typed just before closing would be lost.
    fn queue_close(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.gesture = None;
        self.settle_card();
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_AUTOSAVE);
            }
        }
        // The newest coalesced live edit, then the label, then the draft.
        if let Some(next) = self.pending.take() {
            let _ = self.jobs.send(Job::Apply(next));
        }
        self.queue_text_close();
        let _ = self.jobs.send(Job::Flush);
    }

    /// `WM_ENDSESSION`: the process may end once this returns, so wait,
    /// bounded, for the flush here.
    fn flush_now(&mut self) {
        self.queue_close();
        let deadline = Instant::now() + WORKER_EXIT_WAIT;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match self.outcomes.recv_timeout(left) {
                Ok(Outcome::Flushed) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }

    // ---- gestures ----

    fn begin(&mut self, x: f32, y: f32, double: bool) {
        if self.inline.is_some() {
            // Inside the label places the caret; anywhere else commits it.
            if self.in_text(x, y) {
                self.text_click(x, y, double, self.shift_down());
            } else {
                self.finish_text();
            }
            return;
        }
        let Some(point) = self.to_document(x, y) else {
            return;
        };
        if double && self.edit_curve_at(point) {
            return;
        }
        // Shipping hit-tests the rotate grip before the resize grips.
        if let Some((id, outline, initial)) = self.rotate_hit(point) {
            self.gesture = Some(Gesture::Rotate {
                id,
                outline,
                initial,
                start: point,
                end: point,
            });
            self.preview_outline = None;
            self.overlay_changed();
            return;
        }
        if let Some(handle) = self.handle_at(point)
            && let Some(id) = self.selected.clone()
        {
            self.gesture = Some(Gesture::Resize {
                id,
                handle,
                start: point,
                end: point,
            });
            self.preview_outline = None;
            self.overlay_changed();
            return;
        }
        // A line's or arrow's dots, after its corner grips.
        if let Some((id, handle)) = self.curve_hit(point) {
            self.gesture = Some(Gesture::Curve {
                id,
                handle,
                start: point,
                end: point,
            });
            self.preview_outline = None;
            self.overlay_changed();
            return;
        }
        if let Some(id) = self.shape_body_hit(point) {
            self.gesture = Some(Gesture::Move {
                id,
                start: point,
                end: point,
            });
            self.preview_outline = None;
            self.guides.clear();
            self.overlay_changed();
            return;
        }
        let tool = self.tool;
        if tool == "t" {
            self.begin_text(point);
            return;
        }
        if tool == "b" {
            self.begin_eraser(point);
            return;
        }
        if tool == "c" {
            self.begin_crop(point);
            self.overlay_changed();
            return;
        }
        if tool == "v" && double && self.edit_text_at(point) {
            return;
        }
        let gesture = match tool {
            "v" => {
                let scale = self.zoom_percent().unwrap_or(100.) / 100.;
                let hit = self.presented.as_ref().and_then(|p| {
                    p.document
                        .hit_test(point, 4. / scale)
                        .ok()
                        .flatten()
                        .filter(|element| !element.base().locked)
                        .map(|element| element.base().id.clone())
                });
                self.set_selected(hit.clone());
                match hit {
                    Some(id) => Gesture::Move {
                        id,
                        start: point,
                        end: point,
                    },
                    None => Gesture::Pan {
                        from: self.viewport,
                        x,
                        y,
                    },
                }
            }
            "p" => Gesture::Freehand(vec![point]),
            "a" => Gesture::Shape {
                tool,
                start: point,
                end: point,
            },
            key if SHAPE_TOOLS.iter().any(|s| s.key == key) => Gesture::Shape {
                tool: key,
                start: point,
                end: point,
            },
            _ => return,
        };
        self.preview_outline = None;
        self.guides.clear();
        self.gesture = Some(gesture);
        self.overlay_changed();
    }

    fn update(&mut self, x: f32, y: f32) {
        let point = self.to_document(x, y);
        match self.gesture.as_mut() {
            Some(Gesture::Pan { from, x: x0, y: y0 }) => {
                let mut viewport = *from;
                viewport.pan_x += f64::from(x - *x0);
                viewport.pan_y += f64::from(y - *y0);
                self.set_viewport(viewport);
                return;
            }
            Some(Gesture::Crop(_)) => {
                if let Some(point) = point {
                    self.update_crop(point);
                }
            }
            Some(Gesture::Shape { start, end, .. }) => {
                if let Some(point) = point {
                    *end = point;
                }
                // A click under the drag threshold creates nothing.
                let distance = (end.x - start.x).hypot(end.y - start.y);
                let scale = self.zoom_percent().unwrap_or(100.) / 100.;
                if distance * scale >= DRAG_MIN {
                    self.preview_gesture();
                }
            }
            Some(Gesture::Move { start, end, .. }) => {
                if let Some(point) = point {
                    *end = point;
                }
                // A click selects without moving (shipping's `didMove`).
                let distance = (end.x - start.x).hypot(end.y - start.y);
                let scale = self.zoom_percent().unwrap_or(100.) / 100.;
                if distance * scale >= DRAG_MIN || self.preview_outline.is_some() {
                    self.preview_gesture();
                }
            }
            Some(
                Gesture::Resize { end, .. }
                | Gesture::Rotate { end, .. }
                | Gesture::Curve { end, .. },
            ) => {
                if let Some(point) = point {
                    *end = point;
                }
                self.preview_gesture();
            }
            Some(Gesture::Brush(points)) => {
                if let Some(point) = point {
                    points.push(point);
                }
                self.preview_gesture();
            }
            Some(Gesture::Freehand(points)) => {
                if let Some(point) = point {
                    points.push(point);
                }
                self.preview_gesture();
            }
            None => return,
        }
        self.overlay_changed();
    }

    /// The new shape or stroke being drawn, as its commit would create it.
    fn drawing_request(&self, gesture: &Gesture) -> Option<Request> {
        let tool = match gesture {
            Gesture::Shape { tool, .. } => *tool,
            _ => "",
        };
        let (style, opacity) = self
            .defaults
            .as_ref()
            .map(|d| (d.style_for(tool), d.opacity))
            .unwrap_or_else(|| {
                let mut style = ElementStyle::default();
                if tool == "a" {
                    style.stroke_width = captures_app::editor::DEFAULT_ARROW_STROKE_WIDTH;
                }
                (style, 100.)
            });
        match gesture {
            Gesture::Freehand(points) if points.len() >= 2 => Some(Request::CreateFreehandPath {
                create: FreehandPathCreate {
                    points: points.clone(),
                    style,
                    opacity,
                },
            }),
            Gesture::Shape { tool, start, end } => match closed_kind(tool) {
                Some(shape) => Some(Request::CreateClosedShape {
                    create: ClosedShapeCreate {
                        shape,
                        start: *start,
                        end: *end,
                        style,
                        opacity,
                    },
                }),
                None => open_kind(tool).map(|shape| Request::CreateOpenShape {
                    create: OpenShapeCreate {
                        shape,
                        start: *start,
                        end: *end,
                        style,
                        opacity,
                    },
                }),
            },
            _ => None,
        }
    }

    /// The drawing ended without an edit: the card shows the canvas again.
    fn settle_card(&mut self) {
        if std::mem::take(&mut self.card_previewed) {
            let _ = self.jobs.send(Job::CardReset);
        }
    }

    fn finish(&mut self) {
        let rotation = self.rotate_request();
        // The outline on screen at release, a pending move's offset included.
        let shown = self.selection_outline().map(|outline| {
            let (dx, dy) = self.move_offset();
            outline.map(|p| Point {
                x: p.x + dx,
                y: p.y + dy,
            })
        });
        let Some(gesture) = self.gesture.take() else {
            return;
        };
        let transformed = match &gesture {
            Gesture::Resize { id, .. }
            | Gesture::Move { id, .. }
            | Gesture::Rotate { id, .. }
            | Gesture::Curve { id, .. } => Some(id.clone()),
            _ => None,
        };
        self.guides.clear();
        let scale = self.zoom_percent().unwrap_or(100.) / 100.;
        let moved = |a: Point, b: Point| (b.x - a.x).hypot(b.y - a.y) * scale >= DRAG_MIN;
        let lock = self.shift_down();
        let request = match gesture {
            Gesture::Pan { .. } => None,
            Gesture::Rotate { .. } => {
                if rotation.is_none() && self.preview_outline.take().is_some() {
                    let _ = self.jobs.send(Job::Refresh);
                }
                rotation
            }
            Gesture::Resize {
                id,
                handle,
                start,
                end,
            } => {
                if moved(start, end) {
                    Some(self.resize_request(&id, handle, end, lock))
                } else {
                    if self.preview_outline.take().is_some() {
                        let _ = self.jobs.send(Job::Refresh);
                    }
                    None
                }
            }
            Gesture::Curve {
                id,
                handle,
                start,
                end,
            } => {
                if moved(start, end) {
                    Some(Self::curve_request(&id, handle, end))
                } else {
                    if self.preview_outline.take().is_some() {
                        let _ = self.jobs.send(Job::Refresh);
                    }
                    None
                }
            }
            // Commit what the preview showed: shipping's snapped move.
            Gesture::Move { id, start, end } if moved(start, end) => Some(Request::Layer {
                id,
                edit: LayerEdit::DragMove {
                    delta_x: end.x - start.x,
                    delta_y: end.y - start.y,
                    display_scale: scale,
                },
            }),
            Gesture::Move { .. } => {
                // Back under the click threshold: drop any preview.
                if self.preview_outline.take().is_some() {
                    let _ = self.jobs.send(Job::Refresh);
                }
                None
            }
            gesture @ Gesture::Freehand(_) => self.drawing_request(&gesture),
            Gesture::Brush(points) => self.brush_request(points),
            Gesture::Shape { start, end, .. } if !moved(start, end) => {
                // Back under the click threshold: drop any preview.
                let _ = self.jobs.send(Job::Refresh);
                None
            }
            // The rectangle stays staged for Apply crop.
            Gesture::Crop(_) => None,
            gesture @ Gesture::Shape { .. } => self.drawing_request(&gesture),
        };
        self.preview_outline = None;
        self.preview_dirty = false;
        // The commit's frame replaces a card preview; nothing else does.
        if request.is_some() {
            self.card_previewed = false;
        } else {
            self.settle_card();
        }
        if let Some(request) = request {
            self.held_outline = transformed
                .filter(|id| self.selected.as_ref() == Some(id))
                .zip(shown);
            self.notice = None;
            self.submit(request);
        }
        self.overlay_changed();
    }

    fn overlay_changed(&mut self) {
        self.overlay_rest_dirty = true;
        self.ring_changed();
    }

    /// Only the brush ring moved: the overlay redraws just its old and new
    /// boxes.
    fn ring_changed(&mut self) {
        self.nodes[self.overlay].dirty = true;
        if self.inline.is_some() {
            self.place_caret();
        }
        self.need = true;
    }

    fn shift_down(&self) -> bool {
        !self.hwnd.is_invalid() && unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0
    }

    /// Drop a gesture; a resize that previewed restores the real pixels.
    fn cancel_gesture(&mut self) -> bool {
        let Some(gesture) = self.gesture.take() else {
            return false;
        };
        self.settle_card();
        self.guides.clear();
        if matches!(
            gesture,
            Gesture::Resize { .. }
                | Gesture::Rotate { .. }
                | Gesture::Curve { .. }
                | Gesture::Brush(_)
                | Gesture::Move { .. }
                | Gesture::Shape { .. }
                | Gesture::Freehand(_)
        ) {
            self.preview_outline = None;
            let _ = self.jobs.send(Job::Refresh);
        }
        self.overlay_changed();
        true
    }

    // ---- layout ----

    pub fn layout(&mut self, w: f32, h: f32) -> Result<()> {
        self.w = w;
        self.h = h;
        let t = self.t.clone();
        let g = self.g.clone();
        let n = |name: &str| t.n(name);
        let (s2, s3, s4, s5) = (n("s-2"), n("s-3"), n("s-4"), n("s-5"));
        let mut l = Layout {
            compact: w <= editor_chrome::COMPACT_WIDTH as f32,
            ..Layout::default()
        };
        let header_layout = editor_chrome::header_layout(f64::from(w));

        // `.screenshot-editor-draft-banner`.
        let banner_h = if self.banner {
            let text = g.text(&t, Style::Button, header::DRAFT_RESTORED, 1e4)?;
            (2. * s3 + text.height.max(n("h-sm")) + 1.).round()
        } else {
            0.
        };
        l.banner = Rect::new(0., 0., w, banner_h);
        l.header = Rect::new(0., banner_h, w, HEADER_H);
        let body = banner_h + HEADER_H;
        let sidebar_w = self.sidebar_width();

        // Size the footer's flexible columns before measuring wrapped status.
        let copy = g.text(&t, Style::Button, "Copy image", 1e4)?;
        let copy_w = 2. + 2. * s5 + 15. + s3 + copy.width;
        let save = g.text(&t, Style::Strong, "Save", 1e4)?;
        let save_w = (2. + 2. * n("s-8") + 15. + s3 + save.width).max(106.);
        let as_new = g.text(&t, Style::Status, "Save as new file", 1e4)?;
        let switch_w = SWITCH.0 + s3 + as_new.width;
        let actions_w = save_w
            + if self.exists(Target::SaveAsNew) {
                2. * s5 + 1. + switch_w
            } else {
                0.
            };
        let gap = if l.compact { s4 } else { s5 };
        let available =
            w - 2. * s5 - copy_w - actions_w - if l.compact { 3. * gap } else { 4. * gap + 120. };
        let (min_settings, max_settings, min_filename) = if l.compact {
            (170., 200., 230.)
        } else {
            (178., 210., 240.)
        };
        let settings_w = (available - min_filename).clamp(min_settings, max_settings);
        let filename_w = (available - settings_w).max(min_filename);
        let filename_w = if l.compact {
            filename_w
        } else {
            filename_w.min(390.)
        };
        let fx = s5 + settings_w + gap;
        let sx = w - s5 - actions_w;
        let copy_end = fx + filename_w + gap + copy_w + gap;

        // Shipping moves status below the controls at the same breakpoint
        // as the compact header. Reserve the idle notice line too, so a
        // notice never moves the canvas under the pointer.
        let status_w = if l.compact {
            w - 2. * s5
        } else {
            sx - gap - copy_end
        };
        let hint = self.hint_text();
        let (notice, error) = self.notice_text().unwrap_or_else(|| (" ".into(), false));
        let notice_h = g.text(&t, Style::Note, &notice, status_w)?.height;
        let status_h = if error {
            (notice_h + n("s-1")).max(20.)
        } else if hint.is_empty() {
            notice_h + 2. * n("s-1")
        } else {
            notice_h + g.text(&t, Style::Note, &hint, status_w)?.height + 2. * n("s-1")
        };
        let row_h = if l.compact { 60. } else { status_h.max(60.) };
        // `.screenshot-export-options.is-open` stacks above the save row.
        let (panel_h, items) = if self.export.open {
            self.export_panel(w, l.compact)?
        } else {
            (0., Vec::new())
        };
        let panel_extra = if self.export.open { panel_h + s4 } else { 0. };
        let bar_h =
            BAR_H + row_h + panel_extra + if l.compact { s4 + status_h - 60. } else { -60. };
        l.bar = Rect::new(0., (h - bar_h).max(body), w, bar_h);
        if self.export.open {
            let panel = Rect::new(s5, l.bar.y + 1. + s4, w - 2. * s5, panel_h);
            l.panel = panel;
            for (item, r) in items {
                if let Some(i) = export::ITEMS.iter().position(|x| *x == item) {
                    l.items[i] = Rect::new(panel.x + r.x, panel.y + r.y, r.w, r.h);
                }
            }
        }
        let body_h = (l.bar.y - body).max(0.);
        l.rail = Rect::new(0., body, RAIL_W, body_h);
        l.sidebar = Rect::new(w - sidebar_w, body, sidebar_w, body_h);
        l.well = Rect::new(RAIL_W, body, (w - RAIL_W - sidebar_w).max(0.), body_h);
        let layers_h = (body_h * 0.4).max(188.).min(body_h);
        l.layers = Rect::new(l.sidebar.x, body, sidebar_w, layers_h);
        l.properties = Rect::new(l.sidebar.x, body + layers_h, sidebar_w, body_h - layers_h);
        l.list = Rect::new(
            l.sidebar.x + 1. + s4,
            body + HEADING_H + s3,
            sidebar_w - 1. - 2. * s4,
            (layers_h - HEADING_H - s3 - s5).max(0.),
        );
        l.add_layer = Rect::new(w - s4 - 30., body + (HEADING_H - 30.) / 2., 30., 30.);

        let mid = banner_h + (editor_chrome::HEADER_HEIGHT as f32 - CONTROL_H) / 2.;
        let mut buttons = [Rect::default(); SLOTS];
        let mut set = |target: Target, r: Rect| buttons[button_slot(target)] = r;

        // Header left: `.screenshot-canvas-toolbar`.
        let label = g.text(&t, Style::Status, header::CANVAS, 1e4)?;
        let dim = g.text(&t, Style::Status, "W", 1e4)?;
        let times = g.text(&t, Style::Small, "×", 1e4)?;
        let trim = g.text(&t, Style::Button, header::TRIM, 1e4)?;
        let background = g.text(&t, Style::Button, editor_chrome::colors::BACKGROUND, 1e4)?;
        let mut x = s5 + 1. + 3.;
        x += s4 + label.width + s3 + 2.;
        let dim_w = dim.width + s2 + CANVAS_FIELD;
        l.width_box = Rect::new(x + dim.width + s2, mid + 4., CANVAS_FIELD, 28.);
        x += dim_w + 2. + times.width + 2.;
        l.height_box = Rect::new(x + dim.width + s2, mid + 4., CANVAS_FIELD, 28.);
        x += dim_w + 2. + s2 + 1. + s2 + 2.;
        l.trim = Rect::new(x, mid + 4., 2. + 2. * s4 + 13. + s3 + trim.width, 28.);
        set(Target::Trim, l.trim);
        x += l.trim.w + 2.;
        l.background = Rect::new(
            x,
            mid + 4.,
            2. + s4 + 14. + s3 + background.width + s3 + 11. + s3,
            28.,
        );
        set(Target::Background, l.background);
        x += l.background.w + 3. + 1.;
        l.canvas_group = Rect::new(s5, mid, x - s5, CONTROL_H);

        // Header right: undo/redo, zoom group, Add images.
        let add = g.text(&t, Style::Button, header::ADD_IMAGES, 1e4)?;
        let add_w = 2. + 2. * s5 + 16. + s3 + add.width;
        l.add_images = Rect::new(w - s5 - add_w, mid, add_w, CONTROL_H);
        set(Target::AddImages, l.add_images);
        set(Target::AddLayer, l.add_layer);
        let slider_w = header_layout.zoom_slider_width as f32;
        let preset_w = header_layout.zoom_preset_width as f32;
        let zoom_w = 2. + 3. * ZOOM_BUTTON + slider_w + preset_w;
        l.zoom = Rect::new(l.add_images.x - s2 - s2 - zoom_w, mid, zoom_w, CONTROL_H);
        let mut zx = 1.;
        for (target, width) in [
            (Target::Fit, ZOOM_BUTTON),
            (Target::ZoomOut, ZOOM_BUTTON),
            (Target::Slider, slider_w),
            (Target::ZoomIn, ZOOM_BUTTON),
        ] {
            set(target, Rect::new(zx, 1., width, CONTROL_H - 2.));
            zx += width;
        }
        l.preset = Rect::new(l.zoom.x + zx, mid + 1., preset_w, CONTROL_H - 2.);
        let redo_x = l.zoom.x - s2 - s2 - CONTROL_H;
        set(Target::Redo, Rect::new(redo_x, mid, CONTROL_H, CONTROL_H));
        set(
            Target::Undo,
            Rect::new(redo_x - s2 - CONTROL_H, mid, CONTROL_H, CONTROL_H),
        );
        l.compact = !header_layout.show_history;

        // Banner Dismiss.
        let dismiss = g.text(&t, Style::Button, header::DRAFT_DISMISS, 1e4)?;
        let dismiss_w = 2. + 2. * s4 + dismiss.width;
        set(
            Target::Dismiss,
            Rect::new(
                w - s5 - dismiss_w,
                ((banner_h - 1. - n("h-sm")) / 2.).round(),
                dismiss_w,
                n("h-sm"),
            ),
        );

        // Rail.
        let rail_x = ((RAIL_W - 1. - RAIL_BUTTON) / 2.).round();
        for i in 0..RAIL_TOOLS.len() {
            set(
                Target::Tool(i),
                Rect::new(
                    rail_x,
                    body + s4 + i as f32 * (RAIL_BUTTON + n("s-1")),
                    RAIL_BUTTON,
                    RAIL_BUTTON,
                ),
            );
        }
        // Flyout: right of the Shapes button, its first row level with it.
        let shapes = Rect::new(
            rail_x,
            body + s4 + shapes_index() as f32 * (RAIL_BUTTON + n("s-1")),
            RAIL_BUTTON,
            RAIL_BUTTON,
        );
        let cell = editor_chrome::SHAPE_FLYOUT_BUTTON as f32;
        let columns = editor_chrome::SHAPE_FLYOUT_COLUMNS;
        let rows = SHAPE_TOOLS.len().div_ceil(columns);
        let fw = 2. + 2. * s3 + columns as f32 * cell + (columns - 1) as f32 * s2;
        let fh = 2. + 2. * s3 + rows as f32 * cell + (rows - 1) as f32 * s2;
        l.flyout = Rect::new(shapes.x + shapes.w + 10., shapes.y - s3 - 1., fw, fh);

        // Divider over the sidebar edge.
        set(
            Target::Divider,
            Rect::new(l.sidebar.x - DIVIDER_W / 2., body, DIVIDER_W, body_h),
        );

        // Export bar: `.screenshot-export-main`.
        let top = l.bar.y + 1. + s4 + panel_extra + row_h - 60.;
        l.export_settings = Rect::new(s5, top + 16., settings_w, 44.);
        set(Target::ExportSettings, l.export_settings);
        l.filename = Rect::new(fx, top + 24., filename_w, 36.);
        l.suffix = Rect::new(fx + filename_w - 62., top + 25., 61., 34.);
        let change = g.text(&t, Style::Tiny, "Change…", 1e4)?;
        l.change = Rect::new(
            fx + filename_w - change.width - 2. * s3,
            top,
            change.width + 2. * s3,
            20.,
        );
        l.folder = Rect::new(fx, top, filename_w, 20.);
        set(Target::Change, l.change);
        set(
            Target::Copy,
            Rect::new(fx + filename_w + gap, top + 24., copy_w, 36.),
        );
        set(
            Target::Save,
            Rect::new(w - s5 - save_w, top + 24., save_w, 36.),
        );
        set(
            Target::SaveAsNew,
            Rect::new(sx - s2, top + 24., switch_w + 2. * s2, 36.),
        );
        l.switch_label = Rect::new(sx + SWITCH.0 + s3, top + 24., as_new.width, 36.);
        l.hint = if l.compact {
            Rect::new(s5, top + 60. + s4, status_w, status_h)
        } else {
            Rect::new(copy_end, l.bar.y + 1. + s4 + panel_extra, status_w, row_h)
        };

        // Painting and UIA use each text line's own bounds, not the entire
        // status column (which can contain both success feedback and a hint).
        let notice_h = if self.notice_text().is_some() || l.compact {
            notice_h
        } else {
            0.
        };
        let hint_h = if error || hint.is_empty() {
            0.
        } else {
            g.text(&t, Style::Note, &hint, status_w)?.height
        };
        let total = notice_h + hint_h;
        let y = if l.compact {
            l.hint.y + 1.
        } else {
            l.hint.y + (l.hint.h - total) / 2. + (s4 / 2.).min((l.hint.h - total) / 2.)
        };
        l.notice_line = Rect::new(l.hint.x, y, status_w, notice_h);
        l.hint_line = Rect::new(
            l.hint.x,
            y + notice_h + if l.compact { n("s-1") } else { 0. },
            status_w,
            hint_h,
        );

        l.buttons = buttons;
        self.l = l;
        self.layout_props(l.properties.w);
        self.place();
        Ok(())
    }

    /// Put every node at its laid-out place.
    fn place(&mut self) {
        let l = self.l;
        let root_rects = [
            (self.banner_node, l.banner, self.banner),
            (self.header, l.header, true),
            (self.well, l.well, true),
            (self.bar, l.bar, true),
        ];
        for (node, r, visible) in root_rects {
            self.set_rect(node, r);
            self.set_visible(node, visible);
        }
        let rail = self.nodes[self.layered(Target::Tool(0)).base]
            .parent
            .expect("rail");
        self.set_rect(rail, l.rail);
        let sidebar = self.nodes[self.layers_heading].parent.expect("sidebar");
        self.set_rect(sidebar, l.sidebar);
        let local = |r: Rect, o: Rect| Rect::new(r.x - o.x, r.y - o.y, r.w, r.h);
        self.set_rect(
            self.layers_heading,
            Rect::new(0., 0., l.sidebar.w, HEADING_H),
        );
        self.set_rect(self.list, local(l.list, l.sidebar));
        self.set_rect(self.list_over, local(l.list, l.sidebar));
        self.relayout_rename();
        self.place_rename_caret();
        self.place_drop_line();
        self.set_rect(self.properties, local(l.properties, l.sidebar));
        let view = self.props_view();
        self.props_scroll = self
            .props_scroll
            .min((self.props_height - view.h).max(0.))
            .max(0.);
        self.set_rect(
            self.props_clip,
            Rect::new(0., view.y - l.properties.y, view.w, view.h),
        );
        self.set_rect(
            self.props_body,
            Rect::new(0., -self.props_scroll, view.w, self.props_height.max(1.)),
        );
        let has_props = !self.props.is_empty();
        self.set_visible(self.props_body, has_props);
        self.place_props_thumb();
        match self.prop_rect(Prop::CropAction(true)) {
            Some(apply) => {
                // The scale animation depends on the button's size.
                let size = (self.nodes[self.pulse].rect.w, self.nodes[self.pulse].rect.h);
                if size != (apply.w, apply.h) && self.visuals[self.pulse].is_some() {
                    self.pulse_fresh = true;
                }
                self.set_rect(self.pulse, apply);
                self.set_visible(self.pulse, has_props);
            }
            None => self.set_visible(self.pulse, false),
        }
        self.set_rect(self.zoom, local(l.zoom, l.header));
        self.set_rect(self.flyout_node, l.flyout);
        let bg_menu = self.bg_menu_rect();
        self.set_rect(self.bg_menu, bg_menu);
        self.place_layer_card();
        for (target, layered) in self.controls.clone() {
            let parent = self.nodes[layered.base].parent.expect("parent");
            let origin = match self.nodes[parent].kind {
                Kind::Rail => l.rail,
                Kind::Header => l.header,
                Kind::Banner => l.banner,
                Kind::Bar => l.bar,
                Kind::Flyout => l.flyout,
                Kind::BgMenu | Kind::LayerCard | Kind::LayerScroll => Rect::default(),
                Kind::LayersHeading => l.sidebar,
                Kind::Zoom | Kind::List | Kind::Ctl(..) => Rect::default(),
                _ => Rect::default(),
            };
            let r = match target {
                Target::Layer(_) | Target::Eye(_) | Target::Lock(_) | Target::More(_) => {
                    self.row_part(target)
                }
                Target::LayerAct(act) => self.card_act_rect(act).unwrap_or_default(),
                Target::Compare(part) => self.compare_part_rect(part),
                Target::Expand => self.expand_rect().unwrap_or_default(),
                Target::Shape(i) => {
                    let (s2, s3) = (self.t.n("s-2"), self.t.n("s-3"));
                    let cell = editor_chrome::SHAPE_FLYOUT_BUTTON as f32;
                    let columns = editor_chrome::SHAPE_FLYOUT_COLUMNS;
                    Rect::new(
                        1. + s3 + (i % columns) as f32 * (cell + s2),
                        1. + s3 + (i / columns) as f32 * (cell + s2),
                        cell,
                        cell,
                    )
                }
                Target::Fit | Target::ZoomOut | Target::Slider | Target::ZoomIn => {
                    l.buttons[button_slot(target)]
                }
                Target::Prop(prop) => self.prop_rect(prop).unwrap_or_default(),
                _ => local(l.buttons[button_slot(target)], origin),
            };
            self.set_rect(layered.base, r);
            let inner = Rect::new(0., 0., r.w, r.h);
            self.set_rect(layered.lit, inner);
            self.set_rect(layered.ring, inner);
            let shown = self.exists(target);
            self.set_visible(layered.base, shown);
        }
        self.place_thumb();
        self.place_canvas();
        // A focused input whose control went away (another section) ends.
        if let Some(prop) = self.field.as_ref().map(|e| e.prop)
            && !self.prop_exists(prop)
        {
            self.field = None;
            self.hide_field_carets();
        }
        self.field_relayout();
        self.place_menu();
    }

    /// A Layers row (list-relative, scrolled) or its toggle (row-relative).
    fn row_part(&self, target: Target) -> Rect {
        let w = self.l.list.w - 4.;
        let s3 = self.t.n("s-3");
        match target {
            Target::Layer(i) => Rect::new(
                2.,
                2. + i as f32 * (ROW_H + ROW_GAP) - self.list_scroll,
                w,
                ROW_H,
            ),
            Target::Eye(_) => Rect::new(
                w - s3 - 3. * QUICK.0 - 4.,
                (ROW_H - QUICK.1) / 2.,
                QUICK.0,
                QUICK.1,
            ),
            Target::Lock(_) => Rect::new(
                w - s3 - 2. * QUICK.0 - 2.,
                (ROW_H - QUICK.1) / 2.,
                QUICK.0,
                QUICK.1,
            ),
            Target::More(_) => {
                Rect::new(w - s3 - QUICK.0, (ROW_H - QUICK.1) / 2., QUICK.0, QUICK.1)
            }
            _ => Rect::default(),
        }
    }

    fn place_thumb(&mut self) {
        let slider = self.l.buttons[button_slot(Target::Slider)];
        let s4 = self.t.n("s-4");
        let position =
            editor_viewport::zoom_slider_position(self.slider_value()).unwrap_or(0.) as f32;
        let track = (slider.w - 2. * s4 - 12.).max(0.);
        let r = Rect::new(s4 + track * position, (slider.h - 12.) / 2., 12., 12.);
        self.set_rect(self.thumb, r);
    }

    /// The page, image and overlay for the current viewport.
    fn place_canvas(&mut self) {
        let well = Rect::new(0., 0., self.l.well.w, self.l.well.h);
        self.set_rect(self.overlay, well);
        self.set_rect(self.glow_node, well);
        self.place_thumb();
        self.place_compare();
        let Some(r) = self.image_rect() else {
            self.set_visible(self.page, false);
            self.set_visible(self.image_node, false);
            return;
        };
        let image = Rect::new(r.x as f32, r.y as f32, r.width as f32, r.height as f32);
        self.set_visible(self.image_node, true);
        self.set_visible(self.page, true);
        let n = &mut self.nodes[self.image_node];
        n.rect = image;
        n.props = true;
        // The page covers the visible part of the image (its surface stays
        // window-sized at any zoom); it redraws only when that part changes
        // shape relative to the image.
        let (x0, y0) = (image.x.max(-PAGE_BLEED), image.y.max(-PAGE_BLEED));
        let (x1, y1) = (
            (image.x + image.w).min(well.w + PAGE_BLEED),
            (image.y + image.h).min(well.h + PAGE_BLEED),
        );
        let page = Rect::new(x0, y0, (x1 - x0).max(1.), (y1 - y0).max(1.));
        let (ox, oy) = (x0 - image.x, y0 - image.y);
        let key = (ox, oy, page.w, page.h);
        // Match `draw_page`'s page-local bounds check: when all four edges lie
        // past `PAGE_BLEED` outside the page surface on a solid background, no
        // shadow or border ring is drawn, so panning within that region keeps
        // the existing solid surface without redrawing.
        let all_edges_outside = -ox <= -PAGE_BLEED
            && -oy <= -PAGE_BLEED
            && -ox + image.w >= page.w + PAGE_BLEED
            && -oy + image.h >= page.h + PAGE_BLEED;
        let solid_outside = all_edges_outside
            .then(|| {
                self.presented
                    .as_ref()
                    .and_then(|p| p.document.background.clone())
            })
            .flatten();
        let skip_redraw = solid_outside.is_some()
            && self.page_solid_edges_outside == solid_outside
            && self.page_key.2 == page.w
            && self.page_key.3 == page.h;
        let n = &mut self.nodes[self.page];
        n.rect = page;
        n.props = true;
        if key != self.page_key {
            self.page_key = key;
            if !skip_redraw {
                n.dirty = true;
            }
        }
        self.page_solid_edges_outside = solid_outside;
        self.overlay_changed();
        self.need = true;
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

    fn set_visible(&mut self, node: usize, visible: bool) {
        let n = &mut self.nodes[node];
        if n.visible != visible {
            n.visible = visible;
            n.props = true;
            n.dirty = true;
        }
    }

    /// A target's rect in client DIPs.
    pub fn target_rect(&self, target: Target) -> Rect {
        let Some((_, layered)) = self.controls.iter().find(|(t, _)| *t == target) else {
            return Rect::default();
        };
        self.absolute(layered.base)
    }

    pub fn absolute(&self, node: usize) -> Rect {
        let mut r = self.nodes[node].rect;
        let mut parent = self.nodes[node].parent;
        while let Some(p) = parent {
            r.x += self.nodes[p].rect.x;
            r.y += self.nodes[p].rect.y;
            parent = self.nodes[p].parent;
        }
        r
    }

    // ---- interaction ----

    fn curve(&self) -> CubicBezier {
        let [x1, y1, x2, y2] = self.t.easing("ease-standard");
        CubicBezier::new(x1, y1, x2, y2).unwrap_or(CubicBezier::LINEAR)
    }

    fn fade(&mut self, node: usize, to: f32) {
        self.fade_over(node, to, self.t.n("dur-2") / 1000.);
    }

    fn fade_over(&mut self, node: usize, to: f32, seconds: f32) {
        let now = Instant::now();
        let from = self
            .motions
            .iter()
            .find(|m| m.node == node)
            .map_or(self.nodes[node].opacity, |m| m.value_at(m.progress(now)));
        self.motions.retain(|m| m.node != node);
        self.nodes[node].opacity = to;
        self.nodes[node].props = true;
        if self.reduced_motion || (from - to).abs() < 1e-4 || self.hwnd.is_invalid() {
            return;
        }
        let curve = self.curve();
        self.motions.push(Motion {
            node,
            from,
            to,
            start: now,
            seconds,
            curve,
            applied: false,
            fresh: true,
        });
    }

    /// Hover layers, focus rings and disabled fades for the current state.
    fn refresh(&mut self, animate: bool) {
        for (target, layered) in self.controls.clone() {
            let enabled = self.enabled(target);
            let dragging = target == Target::Divider && self.divider_drag.is_some();
            let active_skip_hover = match target {
                Target::Tool(i) => self.tool_active(i),
                Target::Shape(i) => i == self.last_shape,
                // Copied keeps its look under the pointer that clicked it.
                Target::Copy => self.copied,
                _ => false,
            };
            let lit = enabled
                && !active_skip_hover
                && (self.hover == Some(target)
                    || dragging
                    || (target == Target::Divider
                        && self.focus_visible
                        && self.focus == Some(target)));
            let to = f32::from(lit);
            if animate {
                if (self.nodes[layered.lit].opacity - to).abs() > 1e-4 {
                    self.fade(layered.lit, to);
                }
            } else if self.nodes[layered.lit].opacity != to {
                self.motions.retain(|m| m.node != layered.lit);
                self.nodes[layered.lit].opacity = to;
                self.nodes[layered.lit].props = true;
            }
            // Inputs and selects show their focus ring for any focus
            // (`:focus`, `:focus-within`), other controls for keyboard focus.
            let input = matches!(
                target,
                Target::Prop(
                    Prop::Font
                        | Prop::Quick(Quick::Font)
                        | Prop::Aspect
                        | Prop::Blend
                        | Prop::Number(_)
                        | Prop::Textarea
                )
            );
            let ring = (self.focus_visible || input)
                && self.focus == Some(target)
                && target != Target::Divider;
            if self.nodes[layered.ring].visible != ring {
                self.nodes[layered.ring].visible = ring;
                self.nodes[layered.ring].props = true;
            }
            let faded = match target {
                Target::Undo | Target::Redo | Target::Fit | Target::ZoomOut | Target::ZoomIn => {
                    0.32
                }
                Target::Tool(_) | Target::LayerAct(_) => 0.4,
                // A stepper draws its own disabled ink.
                Target::Prop(Prop::Step(..)) => 1.,
                _ => 0.45,
            };
            // Pointer/selection refreshes must preserve the drag fade, not
            // overwrite it with the enabled row's resting opacity.
            let row_dragging = matches!(target, Target::Layer(i)
                if self.row_drag.as_ref().is_some_and(|d| d.active && d.from == i));
            let opacity = if row_dragging {
                rows::DRAGGING_OPACITY
            } else if enabled {
                1.
            } else {
                faded
            };
            if self.nodes[layered.base].opacity != opacity {
                self.nodes[layered.base].opacity = opacity;
                self.nodes[layered.base].props = true;
            }
        }
        let trim = self.trim_hint().is_some();
        if trim != self.trim_shown {
            self.trim_shown = trim;
            self.overlay_changed();
        }
    }

    /// The control under a client point.
    pub fn hit(&self, x: f32, y: f32) -> Option<Target> {
        let inside =
            |target: Target| self.exists(target) && self.target_rect(target).contains(x, y);
        if self.flyout {
            if let Some(i) = (0..SHAPE_TOOLS.len()).find(|&i| inside(Target::Shape(i))) {
                return Some(Target::Shape(i));
            }
            if self.l.flyout.contains(x, y) {
                return None;
            }
        }
        // The open layer card takes the points over it.
        if let Some(hit) = self.card_hit(x, y) {
            return hit;
        }
        // The open Background card takes the points over it.
        if self.bg_open && self.bg_menu_rect().contains(x, y) {
            return Self::bg_menu_props().map(Target::Prop).find(|&t| inside(t));
        }
        // The quick format bar takes the points over it from the canvas and
        // the comparison under it.
        if self.quick_contains(x, y) {
            return quick_bar::tab_order().into_iter().find(|&t| inside(t));
        }
        // The comparison's controls sit over the canvas; its range yields to
        // a drawing tool (`is-draw-locked`).
        for part in [
            compare::Part::Hide,
            compare::Part::Handle,
            compare::Part::Range,
        ] {
            let target = Target::Compare(part);
            if inside(target) && (part != compare::Part::Range || self.enabled(target)) {
                return Some(target);
            }
        }
        if inside(Target::Divider) {
            return Some(Target::Divider);
        }
        if self.l.list.contains(x, y) {
            for i in 0..self.layer_count() {
                for target in [
                    Target::Eye(i),
                    Target::Lock(i),
                    Target::More(i),
                    Target::Layer(i),
                ] {
                    if inside(target) {
                        return Some(target);
                    }
                }
            }
            return None;
        }
        let in_props = self.props_view().contains(x, y);
        let header_prop = |t: Target| match t {
            Target::Prop(Prop::Number(n) | Prop::Step(n, _)) => n.is_canvas() || n.in_bar(),
            Target::Prop(prop) => Self::outside_props(prop),
            _ => false,
        };
        // Steppers sit inside their number field.
        let step = self
            .controls
            .iter()
            .filter(|(t, _)| matches!(t, Target::Prop(Prop::Step(..))))
            .find(|&&(t, layered)| {
                (in_props || header_prop(t))
                    && self.exists(t)
                    && self.absolute(layered.base).contains(x, y)
            })
            .map(|&(t, _)| t);
        if step.is_some() {
            return step;
        }
        self.controls
            .iter()
            .filter(|(t, _)| {
                !matches!(
                    t,
                    Target::Layer(_) | Target::Eye(_) | Target::Lock(_) | Target::Compare(_)
                )
            })
            .filter(|&&(t, _)| in_props || header_prop(t) || !matches!(t, Target::Prop(_)))
            .find(|&&(t, layered)| self.exists(t) && self.absolute(layered.base).contains(x, y))
            .map(|&(t, _)| t)
    }

    fn set_pointer(&mut self, pointer: Option<(f32, f32)>) {
        self.pointer = pointer;
        let hover = pointer.and_then(|(x, y)| self.hit(x, y));
        if hover != self.hover {
            self.hover = hover;
            self.refresh(true);
            self.need = true;
        }
        let dragging = self.gesture.is_some() || self.pressed.is_some() || self.row_drag.is_some();
        let tip = pointer
            .filter(|_| !dragging)
            .and_then(|(x, y)| self.tip_at(x, y));
        self.hover_tip(tip);
    }

    /// Tab order, in DOM order, skipping disabled controls.
    pub fn focusable(&self) -> Vec<Target> {
        let mut list = Vec::new();
        if self.flyout {
            list.extend((0..SHAPE_TOOLS.len()).map(Target::Shape));
            return list;
        }
        if self.banner {
            list.push(Target::Dismiss);
        }
        list.extend([
            Target::Prop(Prop::Number(Num::CanvasWidth)),
            Target::Prop(Prop::Number(Num::CanvasHeight)),
            Target::Trim,
            Target::Background,
            Target::Undo,
            Target::Redo,
            Target::Fit,
            Target::ZoomOut,
            Target::Slider,
            Target::ZoomIn,
            Target::Prop(Prop::Preset),
            Target::AddImages,
        ]);
        list.extend((0..RAIL_TOOLS.len()).map(Target::Tool));
        // The canvas stage's Expand canvas action, then
        // `.compression-preview-frame`, follow the canvas in the viewport.
        list.push(Target::Expand);
        list.extend(quick_bar::tab_order());
        list.extend(compare::PARTS.map(Target::Compare));
        list.push(Target::Divider);
        list.push(Target::AddLayer);
        for i in 0..self.layer_count() {
            // A row being renamed is `tabIndex=-1`; its input has focus.
            if self.renaming() != Some(i) {
                list.push(Target::Layer(i));
            }
            list.extend([Target::Eye(i), Target::Lock(i), Target::More(i)]);
        }
        list.extend(self.prop_order().into_iter().map(Target::Prop));
        list.extend(self.export_props().into_iter().map(Target::Prop));
        list.extend([
            Target::ExportSettings,
            Target::Change,
            Target::Prop(Prop::Filename),
            Target::Prop(Prop::Export(export::Ex::Format)),
            Target::Copy,
            Target::SaveAsNew,
            Target::Save,
        ]);
        // Shipping portals the open card to the end of `body`.
        if self.bg_open {
            list.extend(Self::bg_menu_props().map(Target::Prop));
        }
        if self.layer_card.is_some() {
            list.extend(self.card_targets());
        }
        list.retain(|&t| self.exists(t) && self.enabled(t));
        list
    }

    pub fn set_focus(&mut self, focus: Option<Target>, visible: bool) {
        if focus == self.focus && visible == self.focus_visible {
            return;
        }
        let changed = focus != self.focus;
        // Focus moving to a control blurs the rename input, which commits.
        if focus.is_some() && self.rename.is_some() {
            self.finish_rename(true);
        }
        // Inputs and the select draw their focus as an accent border.
        for target in [self.focus, focus].into_iter().flatten() {
            if let Target::Prop(
                prop @ (Prop::Font
                | Prop::Quick(Quick::Font)
                | Prop::Aspect
                | Prop::Blend
                | Prop::Number(_)
                | Prop::Textarea
                | Prop::Export(_)
                | Prop::Filename),
            ) = target
            {
                self.prop_dirty(prop);
            }
            if target == Target::Prop(Prop::Filename) {
                self.nodes[self.bar].dirty = true;
            }
        }
        self.focus = focus;
        self.focus_visible = visible;
        if self
            .menu
            .is_some_and(|m| focus != Some(Target::Prop(m.kind.trigger())))
        {
            self.close_menu();
        }
        self.field_focus(focus, visible);
        if let (Some(Target::Layer(i) | Target::Eye(i) | Target::Lock(i)), true) = (focus, visible)
        {
            self.reveal_row(i);
        }
        if let (Some(Target::Prop(prop)), true) = (focus, visible) {
            self.reveal_prop(prop);
        }
        if changed && let Some(target) = focus {
            self.events.push(Event::Focus(target));
        }
        self.focus_tip();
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

    fn reveal_row(&mut self, i: usize) {
        let top = 2. + i as f32 * (ROW_H + ROW_GAP);
        let h = self.l.list.h;
        let scroll = if top < self.list_scroll {
            top - 2.
        } else if top + ROW_H > self.list_scroll + h {
            top + ROW_H + 2. - h
        } else {
            return;
        };
        self.scroll_list(scroll - self.list_scroll);
    }

    fn scroll_list(&mut self, delta: f32) {
        let content = self.layer_count() as f32 * (ROW_H + ROW_GAP);
        let max = (content - self.l.list.h).max(0.);
        let next = (self.list_scroll + delta).clamp(0., max);
        if next != self.list_scroll {
            self.list_scroll = next;
            self.place();
            self.need = true;
        }
    }

    /// Editor shortcuts and focused-control keys; true when consumed.
    fn key(&mut self, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> bool {
        // `closeOnEscape` runs before anything else sees the key.
        if self.bg_open && vk == VK_ESCAPE {
            self.set_bg_menu(false);
            return true;
        }
        // The layer card's Escape, unless its Blend list is open.
        if self.layer_card.is_some() && self.menu.is_none() && vk == VK_ESCAPE {
            self.close_layer_card();
            return true;
        }
        if let Some(Target::Prop(Prop::Range(range))) = self.focus
            && !ctrl
            && self.range_key(range, vk.0)
        {
            return true;
        }
        if self.focus == Some(Target::Prop(Prop::Quick(Quick::Opacity)))
            && !ctrl
            && self.quick_opacity_key(vk.0)
        {
            return true;
        }
        // The separator keeps every key but Tab (shipping `stopPropagation`).
        if self.focus == Some(Target::Divider) && vk != VK_TAB {
            let step = if shift { 40. } else { 10. };
            let (min, max) = self.sidebar_bounds();
            let width = self.sidebar_width();
            match vk {
                VK_LEFT => self.resize_sidebar(Some(width + step)),
                VK_RIGHT => self.resize_sidebar(Some(width - step)),
                VK_HOME => self.resize_sidebar(Some(min)),
                VK_END => self.resize_sidebar(Some(max)),
                VK_RETURN => self.resize_sidebar(None),
                _ => {}
            }
            return true;
        }
        if self.focus == Some(Target::Slider) && !ctrl {
            let position = editor_viewport::zoom_slider_position(self.slider_value()).unwrap_or(0.);
            let next = match vk {
                VK_LEFT | VK_DOWN => Some(position - 0.01),
                VK_RIGHT | VK_UP => Some(position + 0.01),
                VK_PRIOR => Some(position + 0.1),
                VK_NEXT => Some(position - 0.1),
                VK_HOME => Some(0.),
                VK_END => Some(1.),
                _ => None,
            };
            if let Some(next) = next {
                self.set_slider(next);
                return true;
            }
        }
        if self.compare_key(vk) {
            return true;
        }
        if self.flyout {
            let columns = editor_chrome::SHAPE_FLYOUT_COLUMNS as isize;
            let count = SHAPE_TOOLS.len() as isize;
            let current = match self.focus {
                Some(Target::Shape(i)) => i as isize,
                _ => self.last_shape as isize,
            };
            let next = match vk {
                VK_ESCAPE | VK_TAB => {
                    self.set_flyout(false);
                    return true;
                }
                VK_RIGHT => current + 1,
                VK_LEFT => current - 1,
                VK_DOWN => current + columns,
                VK_UP => current - columns,
                VK_HOME => 0,
                VK_END => count - 1,
                VK_RETURN | VK_SPACE => {
                    if let Some(target) = self.focus {
                        self.activate(target);
                    }
                    return true;
                }
                _ => return false,
            };
            let next = next.rem_euclid(count) as usize;
            self.set_focus(Some(Target::Shape(next)), true);
            return true;
        }
        // Arrows on the Shapes button open its flyout.
        if self.focus == Some(Target::Tool(shapes_index()))
            && matches!(vk, VK_DOWN | VK_UP | VK_LEFT | VK_RIGHT)
        {
            self.activate(Target::Tool(shapes_index()));
            return true;
        }
        let letter = |key: VIRTUAL_KEY| vk == key;
        match vk {
            VK_TAB => self.focus_step(!shift),
            // Enter confirms a drawn crop, as Escape cancels it. A focused
            // control keeps Enter, except the rail Crop was picked from.
            VK_RETURN
                if !ctrl
                    && self.tool == "c"
                    && self.crop.is_some()
                    && matches!(self.focus, None | Some(Target::Tool(_))) =>
            {
                self.apply_crop()
            }
            VK_SPACE | VK_RETURN if self.focus.is_some() => {
                if let Some(focus) = self.focus {
                    self.set_focus(Some(focus), true);
                    self.activate(focus);
                }
            }
            _ if ctrl && letter(VK_Z) && shift => self.activate(Target::Redo),
            _ if ctrl && letter(VK_Z) => self.activate(Target::Undo),
            _ if ctrl && letter(VK_Y) => self.activate(Target::Redo),
            _ if ctrl && shift && letter(VK_C) => self.activate(Target::Copy),
            // Shipping copies the selected layer; with nothing selected
            // this host keeps copying the image.
            _ if ctrl && letter(VK_C) => {
                if !self.copy_layer() {
                    self.activate(Target::Copy);
                }
            }
            _ if ctrl && letter(VK_V) => self.paste(),
            _ if ctrl && letter(VK_D) => self.duplicate_selected(),
            _ if ctrl && letter(VK_S) => self.activate(Target::Save),
            _ if ctrl && (letter(VK_0) || letter(VK_NUMPAD0)) => self.activate(Target::Fit),
            _ if ctrl && matches!(vk, VK_OEM_PLUS | VK_ADD) => self.zoom_by(KEYBOARD_ZOOM),
            _ if ctrl && matches!(vk, VK_OEM_MINUS | VK_SUBTRACT) => {
                self.zoom_by(1. / KEYBOARD_ZOOM)
            }
            _ if ctrl => return false,
            VK_DELETE | VK_BACK => self.delete_selected(),
            VK_ESCAPE => {
                if !self.cancel_gesture() {
                    self.set_selected(None);
                }
                self.set_crop(None);
                self.overlay_changed();
            }
            // Shipping `nudgeSelected`: 1 px, 10 with Shift.
            VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => {
                let step = if shift { 10. } else { 1. };
                let (dx, dy) = match vk {
                    VK_LEFT => (-step, 0.),
                    VK_RIGHT => (step, 0.),
                    VK_UP => (0., -step),
                    _ => (0., step),
                };
                self.nudge_selected(dx, dy);
            }
            _ => {
                let ch = char::from_u32(u32::from(vk.0)).map(|c| c.to_ascii_lowercase());
                let Some(ch) = ch.filter(char::is_ascii_alphabetic) else {
                    return false;
                };
                let key = ch.to_string();
                if let Some(i) = RAIL_TOOLS
                    .iter()
                    .position(|t| t.key == key && t.key != editor_chrome::SHAPES_KEY)
                {
                    self.activate(Target::Tool(i));
                } else if let Some(i) = SHAPE_TOOLS
                    .iter()
                    .position(|t| t.shortcut.is_some_and(|s| s.eq_ignore_ascii_case(&key)))
                {
                    self.set_flyout(false);
                    self.select_tool(SHAPE_TOOLS[i].key);
                } else {
                    return false;
                }
            }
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
        let (s2, s3, s5) = (t.n("s-2"), t.n("s-3"), t.n("s-5"));
        match n.kind {
            Kind::Group | Kind::List | Kind::Image => {}
            Kind::Banner => {
                // `--caution-surface` is translucent over the header's
                // surface; the window itself has no redirection bitmap.
                gfx::fill(dc, all, c("surface-raised"))?;
                gfx::fill(dc, all, c("caution-surface"))?;
                gfx::fill(dc, rect(0., h - 1., w, h), c("border-subtle"))?;
                let text = g.text(t, Style::Button, header::DRAFT_RESTORED, 1e4)?;
                // Never under Dismiss (`gap: var(--s-5)`) in a narrow window.
                let dismiss = self.l.buttons[button_slot(Target::Dismiss)];
                g.ellipsis(&text, (dismiss.x - 2. * s5).max(1.))?;
                gfx::text(
                    dc,
                    &text,
                    s5,
                    ((h - 1. - text.height) / 2.).round(),
                    c("caution-text"),
                )?;
            }
            Kind::Header => self.draw_header(dc, (w, h))?,
            Kind::Rail => {
                gfx::fill(dc, all, c("surface-canvas"))?;
                gfx::fill(dc, rect(w - 1., 0., w, h), c("border-subtle"))?;
            }
            Kind::Well => {
                let light = t.appearance == "light";
                gfx::fill(dc, all, c(if light { "n-5" } else { "n-1" }))?;
            }
            Kind::Page => self.draw_page(dc, (w, h))?,
            Kind::Overlay => self.draw_overlay(dc)?,
            Kind::ExpandGlow => self.draw_expand_glow(dc)?,
            Kind::Caret => gfx::fill(dc, all, self.caret_fill())?,
            Kind::FieldCaret => gfx::fill(dc, all, c("text"))?,
            Kind::DropLine => self.draw_drop_line(dc, w)?,
            // `box-shadow: 0 0 0 5px rgba(accent, 0.22)` at the 50% keyframe,
            // as a plate under the opaque button: scaling it down to the
            // button's size shrinks the visible ring to nothing.
            Kind::Pulse => gfx::fill_round(
                dc,
                rect(
                    -PULSE_SPREAD,
                    -PULSE_SPREAD,
                    w + PULSE_SPREAD,
                    h + PULSE_SPREAD,
                ),
                t.n("r-md") + PULSE_SPREAD,
                t.color_alpha("theme-accent", 0.22),
            )?,
            Kind::Menu => self.draw_menu(dc, (w, h))?,
            Kind::MenuLit => self.draw_menu_lit(dc, (w, h))?,
            Kind::Sidebar => {
                gfx::fill(dc, all, c("surface-raised"))?;
                gfx::fill(dc, rect(0., 0., 1., h), c("border-subtle"))?;
                let rule = self.l.properties.y - self.l.sidebar.y;
                gfx::fill(dc, rect(1., rule, w, rule + 1.), c("border-subtle"))?;
            }
            Kind::LayersHeading => {
                gfx::fill(dc, all, c("surface-raised"))?;
                gfx::fill(dc, rect(0., 0., 1., h), c("border-subtle"))?;
                gfx::fill(dc, rect(1., h - 1., w, h), c("border-subtle"))?;
                let title = g.text(t, Style::Brand, editor_chrome::layers::TITLE, 1e4)?;
                let x = 1. + s5;
                gfx::text(
                    dc,
                    &title,
                    x,
                    ((h - 1. - title.height) / 2.).round(),
                    c("text"),
                )?;
                let count = g.text(t, Style::Kbd, &self.layer_count().to_string(), 1e4)?;
                let pill_w = (count.width + 2. * s2).max(19.);
                let px = x + title.width + s3;
                let py = ((h - 1. - 19.) / 2.).round();
                let pill = rect(px, py, px + pill_w, py + 19.);
                gfx::fill_round(dc, pill, 9.5, c("surface-sunken"))?;
                gfx::text(
                    dc,
                    &count,
                    px + (pill_w - count.width) / 2.,
                    py + (19. - count.height) / 2.,
                    c("text-subtle"),
                )?;
            }
            Kind::Properties => {
                gfx::fill(dc, rect(0., 0., 1., h), c("border-subtle"))?;
                // Shipping shows the heading only for a selection or a tool
                // other than Select, which the rail already names.
                if self.selected.is_none() && self.tool == "v" {
                    return Ok(());
                }
                gfx::fill(dc, rect(1., 0., w, HEADING_H), c("surface-raised"))?;
                gfx::fill(
                    dc,
                    rect(1., HEADING_H - 1., w, HEADING_H),
                    c("border-subtle"),
                )?;
                let heading = g.text(t, Style::Brand, &self.properties_title(), 1e4)?;
                gfx::text(
                    dc,
                    &heading,
                    1. + s5,
                    ((HEADING_H - 1. - heading.height) / 2.).round(),
                    c("text"),
                )?;
            }
            Kind::Bar => self.draw_bar(dc, (w, h))?,
            Kind::PropsBody => self.draw_props_body(dc, w)?,
            Kind::PropsThumb => {
                // A 10 px gutter; the thumb's 3 px transparent border leaves
                // a 4 px pill.
                let pill = rect(3., 3., (w - 3.).max(3.), (h - 3.).max(3.));
                let color = if self.thumb_hover || self.thumb_drag.is_some() {
                    c("text-faint")
                } else {
                    c("border-strong")
                };
                gfx::fill_round(dc, pill, ((w - 6.) / 2.).max(0.), color)?;
            }
            Kind::Zoom => {
                let radius = t.n("r-lg");
                gfx::fill_round(dc, all, radius, c("surface-sunken"))?;
                gfx::border(dc, all, radius, 1., c("border-subtle"))?;
                // Separators after Fit, Zoom out, the slider and Zoom in.
                let b = &self.l.buttons;
                for target in [Target::Fit, Target::ZoomOut, Target::Slider, Target::ZoomIn] {
                    let r = b[button_slot(target)];
                    gfx::fill(
                        dc,
                        rect(r.x + r.w - 1., 1., r.x + r.w, h - 1.),
                        c("border-subtle"),
                    )?;
                }
            }
            Kind::Thumb => {
                gfx::shadow(dc, all, w / 2., t.shadow("shadow-xs"))?;
                gfx::fill_round(dc, all, w / 2., c("surface-raised"))?;
                gfx::border(dc, all, w / 2., 1., c("border-strong"))?;
            }
            Kind::Flyout => {
                let radius = t.n("r-lg");
                gfx::shadow(dc, all, radius, t.shadow("shadow-lg"))?;
                gfx::fill_round(dc, all, radius, c("surface-overlay"))?;
                gfx::border(dc, all, radius, 1., c("border-subtle"))?;
            }
            Kind::Ctl(target, layer) => self.draw_control(dc, target, layer, (w, h))?,
            Kind::BgMenu => self.draw_bg_menu(dc, (w, h))?,
            Kind::LayerCard => self.draw_layer_card(dc, (w, h))?,
            Kind::Compare => self.draw_compare(dc, (w, h))?,
            Kind::QuickBar => self.draw_quick_bar(dc, (w, h))?,
            Kind::Tip => self.draw_tip(dc, (w, h))?,
            Kind::LayerScroll => self.draw_layer_scroll(dc, (w, h))?,
        }
        Ok(())
    }

    /// Shipping `propertiesTitle`: the selected layer only under a tool that
    /// shows transform chrome (`toolShowsTransformChrome`: Select, a grouped
    /// shape or Arrow); other tools, such as Eraser, show their own label.
    fn properties_title(&self) -> String {
        let transform =
            self.tool == "v" || closed_kind(self.tool).is_some() || open_kind(self.tool).is_some();
        let selection = self.selected.as_ref().filter(|_| transform).and_then(|id| {
            self.presented.as_ref().and_then(|p| {
                p.document
                    .elements
                    .iter()
                    .find(|element| element.base().id == *id)
                    .map(editor_chrome::element_label)
            })
        });
        selection.unwrap_or_else(|| editor_chrome::tool_label(self.tool).into())
    }

    fn draw_header(&self, dc: &ID2D1DeviceContext, (w, h): (f32, f32)) -> Result<()> {
        let t = &self.t;
        let g = &self.g;
        let c = |name: &str| t.color(name);
        let (s2, s4) = (t.n("s-2"), t.n("s-4"));
        gfx::fill(dc, rect(0., 0., w, h), c("surface-raised"))?;
        gfx::fill(dc, rect(0., h - 1., w, h), c("border-subtle"))?;
        let l = &self.l;
        let y0 = l.header.y;
        let local = |r: Rect| rect(r.x, r.y - y0, r.x + r.w, r.y - y0 + r.h);
        let group = local(l.canvas_group);
        let radius = t.n("r-lg");
        gfx::fill_round(dc, group, radius, c("surface-sunken"))?;
        gfx::border(dc, group, radius, 1., c("border-subtle"))?;
        let cy = |text: &Text| ((group.top + group.bottom - text.height) / 2.).round();
        let label = g.text(t, Style::Status, header::CANVAS, 1e4)?;
        gfx::text(
            dc,
            &label,
            group.left + 4. + s4,
            cy(&label),
            c("text-subtle"),
        )?;
        // The W and H captions; their fields are controls of their own.
        for (letter, field) in [("W", l.width_box), ("H", l.height_box)] {
            let dim = g.text(t, Style::Status, letter, 1e4)?;
            let field = local(field);
            gfx::text(
                dc,
                &dim,
                field.left - s2 - dim.width,
                cy(&dim),
                c("text-subtle"),
            )?;
        }
        let times = g.text(t, Style::Small, "×", 1e4)?;
        let tx = local(l.width_box).right + 2.;
        gfx::text(dc, &times, tx, cy(&times), c("text-subtle"))?;
        let split = local(l.trim).left - 2. - s2 - 1.;
        gfx::fill(
            dc,
            rect(split, group.top + 9., split + 1., group.top + 25.),
            c("border"),
        )?;
        Ok(())
    }

    /// `.screenshot-canvas-surface`: shadow, background or checkerboard,
    /// and the 1 px `--border` ring, for the visible part of the page.
    fn draw_page(&self, dc: &ID2D1DeviceContext, (w, h): (f32, f32)) -> Result<()> {
        let t = &self.t;
        let (ox, oy, _, _) = self.page_key;
        let Some(r) = self.image_rect() else {
            return Ok(());
        };
        // The image box in page coordinates (it may reach past the page).
        let image = rect(-ox, -oy, -ox + r.width as f32, -oy + r.height as f32);
        let all_edges_outside = image.left <= -PAGE_BLEED
            && image.top <= -PAGE_BLEED
            && image.right >= w + PAGE_BLEED
            && image.bottom >= h + PAGE_BLEED;
        if !all_edges_outside {
            let visible = rect(
                image.left.max(-PAGE_BLEED),
                image.top.max(-PAGE_BLEED),
                image.right.min(w + PAGE_BLEED),
                image.bottom.min(h + PAGE_BLEED),
            );
            gfx::shadow(dc, visible, 0., t.shadow("shadow-lg"))?;
        }
        let inner = rect(
            image.left.max(0.),
            image.top.max(0.),
            image.right.min(w),
            image.bottom.min(h),
        );
        match self
            .presented
            .as_ref()
            .map(|p| p.document.background.clone())
        {
            Some(Some(hex)) => gfx::fill(dc, inner, hex_color(&hex))?,
            Some(None) => {
                let brush = gfx::checkerboard_brush(
                    dc,
                    image.left,
                    image.top,
                    CHECKER / 2.,
                    t.color("canvas-checker-a"),
                    t.color("canvas-checker-b"),
                )?;
                unsafe { dc.FillRectangle(&inner, &brush) };
            }
            None => {}
        }
        // `box-shadow: 0 0 0 1px var(--border)` outside the page.
        if !all_edges_outside {
            gfx::ring(dc, image, 0., 0., 1., t.color("border"))?;
        }
        Ok(())
    }

    /// Selection outline and the in-progress gesture, well-relative.
    /// The overlay's content box without the brush ring, and the ring's:
    /// a ring that moves alone redraws only where it was and is.
    fn overlay_parts(&self) -> (Option<Rect>, Option<Rect>) {
        let ring = self
            .brush_ring()
            .map(|(x, y, r)| Rect::new(x - r - 13., y - r - 13., 2. * r + 26., 2. * r + 26.));
        (self.overlay_rest(), ring)
    }

    fn overlay_rest(&self) -> Option<Rect> {
        let mut bounds: Option<Rect> = None;
        let mut include = |r: Rect| {
            bounds = Some(match bounds {
                Some(prev) => cover(prev, r),
                None => r,
            });
        };
        let mut points: Vec<(f32, f32)> = Vec::new();
        let offset = self.move_offset();
        if !self.guides.is_empty()
            && let Some(r) = self.image_rect()
        {
            // Guides span the canvas, with room for their glow.
            include(Rect::new(
                r.x as f32 - 12.,
                r.y as f32 - 12.,
                r.width as f32 + 24.,
                r.height as f32 + 24.,
            ));
        }
        if let Some(r) = self.trim_hint_bounds() {
            include(r);
        }
        if let Some(r) = self.expand_hint_bounds() {
            include(r);
        }
        if let Some(outline) = self.selection_outline() {
            points.extend(outline.iter().filter_map(|p| {
                self.to_well(Point {
                    x: p.x + offset.0,
                    y: p.y + offset.1,
                })
            }));
        }
        if let Some(grip) = self.rotate_grip() {
            if let Some((ax, ay)) = self.to_well(grip.anchor) {
                include(Rect::new(ax - 4., ay - 4., 8., 8.));
            }
            if let Some((hx, hy)) = self.to_well(grip.handle) {
                // 8 px radius disc + 1.6 px rim + margin.
                include(Rect::new(hx - 12., hy - 12., 24., 24.));
            }
        }
        if let Some(r) = self.curve_handles_bounds() {
            include(r);
        }
        points.extend(self.text_corners());
        if let Some(crop) = self.crop {
            if let Some(r) = self.image_rect() {
                // The dim covers the canvas.
                include(Rect::new(
                    r.x as f32 - 2.,
                    r.y as f32 - 2.,
                    r.width as f32 + 4.,
                    r.height as f32 + 4.,
                ));
            }
            if let Some(r) = self.doc_rect(crop) {
                // Covers the 2 px dashed border and the W × H tag below crop.top.
                let tag_w = 120f32.max(r.w);
                let cx = r.x + r.w / 2.;
                include(Rect::new(
                    (r.x - 4.).min(cx - tag_w / 2. - 4.),
                    r.y - 4.,
                    (r.w + 8.).max(tag_w + 8.),
                    (r.h + 8.).max(40.),
                ));
            }
        }
        if let Some(r) = self.drop_bounds() {
            include(r);
        }
        if !points.is_empty() {
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for (x, y) in &points {
                x0 = x0.min(*x);
                y0 = y0.min(*y);
                x1 = x1.max(*x);
                y1 = y1.max(*y);
            }
            // Room for the stroke and the selection grips (7 px outer radius).
            let pad = 10.;
            include(Rect::new(
                x0 - pad,
                y0 - pad,
                x1 - x0 + 2. * pad,
                y1 - y0 + 2. * pad,
            ));
        }
        bounds
    }

    /// How far to shift the selection outline: a move not previewed yet
    /// follows the pointer once past the drag threshold; a previewed one has
    /// its snapped outline.
    fn move_offset(&self) -> (f64, f64) {
        match &self.gesture {
            Some(Gesture::Move { start, end, .. }) if self.preview_outline.is_none() => {
                let scale = self.zoom_percent().unwrap_or(100.) / 100.;
                if (end.x - start.x).hypot(end.y - start.y) * scale >= DRAG_MIN {
                    (end.x - start.x, end.y - start.y)
                } else {
                    (0., 0.)
                }
            }
            _ => (0., 0.),
        }
    }

    fn selection_outline(&self) -> Option<[Point; 4]> {
        if matches!(
            self.gesture,
            Some(
                Gesture::Resize { .. }
                    | Gesture::Move { .. }
                    | Gesture::Rotate { .. }
                    | Gesture::Curve { .. }
            )
        ) && let Some(outline) = self.preview_outline
        {
            return Some(outline);
        }
        let id = self.selected.as_ref()?;
        if self.gesture.is_none()
            && let Some((held, outline)) = &self.held_outline
            && held == id
        {
            return Some(*outline);
        }
        self.presented.as_ref()?.outlines.get(id).copied()
    }

    /// `.screenshot-align-snap-guide`: a 2 px accent line across the
    /// canvas, centred on the snapped edge, with a 10 px accent glow
    /// (`box-shadow: 0 0 10px rgba(accent, 0.75)`, approximated by wider,
    /// fainter strokes).
    fn draw_guides(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let (Some(r), Some((dw, dh))) = (self.image_rect(), self.document_size()) else {
            return Ok(());
        };
        let (x0, y0) = (r.x as f32, r.y as f32);
        let (x1, y1) = ((r.x + r.width) as f32, (r.y + r.height) as f32);
        for guide in &self.guides {
            let line = match guide.orientation {
                GuideOrientation::Vertical => {
                    let x = (r.x + guide.position / dw * r.width) as f32;
                    [(x, y0), (x, y1)]
                }
                GuideOrientation::Horizontal => {
                    let y = (r.y + guide.position / dh * r.height) as f32;
                    [(x0, y), (x1, y)]
                }
            };
            for (width, alpha) in [(14., 0.12), (8., 0.22), (4., 0.4)] {
                let glow = self.t.color_alpha("theme-accent", alpha);
                polyline(dc, &self.g, &line, false, glow, width)?;
            }
            polyline(dc, &self.g, &line, false, self.t.color("theme-accent"), 2.)?;
        }
        Ok(())
    }

    fn draw_overlay(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let t = &self.t;
        let accent = t.color("theme-accent");
        let offset = self.move_offset();
        self.draw_trim_hint(dc)?;
        self.draw_expand_hint(dc)?;
        self.draw_guides(dc)?;
        if let Some(outline) = self.selection_outline() {
            let screen: Vec<(f32, f32)> = outline
                .iter()
                .filter_map(|p| {
                    self.to_well(Point {
                        x: p.x + offset.0,
                        y: p.y + offset.1,
                    })
                })
                .collect();
            polyline(dc, &self.g, &screen, true, accent, 1.5)?;
        }
        // A new shape or stroke draws in the canvas pixels the worker
        // previews (`preview_gesture`), not here.
        self.draw_crop(dc)?;
        self.draw_grips(dc)?;
        self.draw_curve_handles(dc)?;
        self.draw_rotate_handle(dc)?;
        self.draw_brush_ring(dc)?;
        self.draw_text(dc)?;
        self.draw_drop(dc)
    }

    fn draw_bar(&self, dc: &ID2D1DeviceContext, (w, h): (f32, f32)) -> Result<()> {
        let t = &self.t;
        let g = &self.g;
        let c = |name: &str| t.color(name);
        let (s3, s5) = (t.n("s-3"), t.n("s-5"));
        gfx::fill(dc, rect(0., 0., w, h), c("surface-raised"))?;
        gfx::fill(dc, rect(0., 0., w, 1.), c("border-subtle"))?;
        let l = &self.l;
        let y0 = l.bar.y;
        let local = |r: Rect| rect(r.x, r.y - y0, r.x + r.w, r.y - y0 + r.h);
        let radius = t.n("r-md");
        let dim = |name: &str| t.color_alpha(name, 0.45);

        self.draw_export_panel(dc)?;

        // Filename and its folder line.
        let folder = local(l.folder);
        let label = g.text(t, Style::Status, "Filename", 1e4)?;
        gfx::text(dc, &label, folder.left, folder.top + 2., c("text-muted"))?;
        let change = local(l.change);
        let directory = self.save_location();
        let path = g.text(t, Style::MonoTiny, &directory, 1e4)?;
        let saving = g.text(t, Style::Tiny, "Saving to", 1e4)?;
        let room =
            (change.left - s3 - (folder.left + label.width + s5) - saving.width - 4.).max(20.);
        if path.width > room {
            g.ellipsis(&path, room)?;
        }
        let path_w = path.width.min(room);
        let px = change.left - s3 - path_w;
        gfx::text(dc, &path, px, folder.top + 3., c("text-subtle"))?;
        gfx::text(
            dc,
            &saving,
            px - 4. - saving.width,
            folder.top + 3.,
            c("text-subtle"),
        )?;

        // The filename field's frame; its input and format select are
        // controls over it. `:focus-within` shows the accent border.
        let field = local(l.filename);
        gfx::fill_round(dc, field, radius, c("surface-field"))?;
        let focused = self.focus == Some(Target::Prop(Prop::Filename));
        gfx::border(
            dc,
            field,
            radius,
            1.,
            c(if focused {
                "theme-accent"
            } else {
                "control-border"
            }),
        )?;
        let suffix = local(l.suffix);
        gfx::fill(
            dc,
            rect(
                suffix.left - 1.,
                field.top + 1.,
                suffix.left,
                field.bottom - 1.,
            ),
            c("border-subtle"),
        )?;

        // Compact status spans the second row; wide status precedes the switch.
        let hint = local(l.hint);
        let width = (hint.right - hint.left).max(1.);
        let mut lines = Vec::new();
        let notice = self.notice_text();
        let has_error = notice.as_ref().is_some_and(|(_, error)| *error);
        if let Some((text, error)) = notice {
            let color = if error {
                "danger-text"
            } else {
                "positive-text"
            };
            lines.push((
                g.text(t, Style::Note, &text, width)?,
                c(color),
                l.notice_line,
            ));
        }
        let hint_text = self.hint_text();
        if !hint_text.is_empty() && !has_error {
            lines.push((
                g.text(t, Style::Note, &hint_text, width)?,
                c("caution-text"),
                l.hint_line,
            ));
        }
        for (text, color, bounds) in lines {
            unsafe {
                text.layout.SetMaxWidth(width)?;
                text.layout.SetTextAlignment(if l.compact {
                    DWRITE_TEXT_ALIGNMENT_LEADING
                } else {
                    DWRITE_TEXT_ALIGNMENT_TRAILING
                })?;
            }
            gfx::text(dc, &text, bounds.x, bounds.y - y0, color)?;
        }

        // Save as new file's label and the separator before Save.
        let switch = local(l.switch_label);
        let label = g.text(t, Style::Status, "Save as new file", 1e4)?;
        let enabled = self.enabled(Target::SaveAsNew);
        if self.exists(Target::SaveAsNew) {
            gfx::text(
                dc,
                &label,
                switch.left,
                ((switch.top + switch.bottom - label.height) / 2.).round(),
                if enabled {
                    c("text-muted")
                } else {
                    dim("text-muted")
                },
            )?;
            // `.screenshot-make-copy { border-right }`, gone with the toggle.
            let save = local(l.buttons[button_slot(Target::Save)]);
            let sep = (save.left - s5 - 1. + (s5 - 1.) / 2.).round();
            gfx::fill(
                dc,
                rect(sep, save.top, sep + 1., save.bottom),
                c("border-subtle"),
            )?;
        }
        Ok(())
    }

    fn draw_control(
        &self,
        dc: &ID2D1DeviceContext,
        target: Target,
        layer: Layer,
        (w, h): (f32, f32),
    ) -> Result<()> {
        if let Target::Prop(prop) = target {
            return self.draw_prop(dc, prop, layer, (w, h));
        }
        if let Target::LayerAct(act) = target {
            return self.draw_layer_act(dc, act, layer, (w, h));
        }
        if let Target::Compare(part) = target {
            return self.draw_compare_part(dc, part, layer, (w, h));
        }
        if target == Target::Expand {
            return self.draw_expand_action(dc, layer, (w, h));
        }
        let t = &self.t;
        let g = &self.g;
        let c = |name: &str| t.color(name);
        let all = rect(0., 0., w, h);
        let (s3, s4, s5) = (t.n("s-3"), t.n("s-4"), t.n("s-5"));
        let r_md = t.n("r-md");
        let lit = layer == Layer::Lit;
        let radius = match target {
            Target::Save => h / 2.,
            Target::Fit | Target::ZoomOut | Target::ZoomIn | Target::Slider => 0.,
            // `.screenshot-tool-rail button`: `--r-lg`, like the flyout's squares.
            Target::Tool(_) | Target::Layer(_) => t.n("r-lg"),
            Target::Eye(_) | Target::Lock(_) | Target::More(_) => t.n("r-sm"),
            _ => r_md,
        };
        if layer == Layer::Ring {
            // `outline: 2px solid var(--theme-accent); outline-offset: 2px`,
            // inset for the layer row's `box-shadow`.
            return match target {
                Target::Layer(_) => {
                    gfx::ring(dc, all, radius, -2., 0., t.color_alpha("theme-accent", 0.5))
                }
                Target::Fit | Target::ZoomOut | Target::ZoomIn | Target::Slider => {
                    gfx::ring(dc, all, 0., -2., 0., c("theme-accent"))
                }
                _ => gfx::ring(dc, all, radius, 2., 4., c("theme-accent")),
            };
        }
        let icon = |name: &str, side: f32, stroke: f32, color: D2D1_COLOR_F| {
            gfx::icon(
                dc,
                &g.factory,
                name,
                &[],
                ((w - side) / 2., (h - side) / 2., side),
                stroke,
                color,
            )
        };
        match target {
            Target::Dismiss => {
                if lit {
                    gfx::fill_round(dc, all, r_md, t.color_alpha("text", 0.08))?;
                }
                let text = g.text(t, Style::Button, header::DRAFT_DISMISS, 1e4)?;
                gfx::text(
                    dc,
                    &text,
                    (w - text.width) / 2.,
                    (h - text.height) / 2.,
                    c("caution-text"),
                )?;
            }
            Target::Trim => {
                if lit {
                    gfx::fill_round(dc, all, r_md, c("surface-hover"))?;
                }
                let ink = c(if lit { "text" } else { "text-muted" });
                gfx::icon(
                    dc,
                    &g.factory,
                    "trim",
                    &[],
                    (1. + s4, (h - 13.) / 2., 13.),
                    1.8,
                    ink,
                )?;
                let text = g.text(t, Style::Button, header::TRIM, 1e4)?;
                gfx::text(
                    dc,
                    &text,
                    1. + s4 + 13. + s3,
                    ((h - text.height) / 2.).round(),
                    ink,
                )?;
            }
            Target::Background => self.draw_bg_trigger(dc, lit, (w, h))?,
            // `.screenshot-add-image`: a control-surface button.
            Target::AddImages => {
                let (bg, edge) = if lit {
                    ("control-hover", "border-strong")
                } else {
                    ("control", "control-border")
                };
                gfx::fill_round(dc, all, r_md, c(bg))?;
                gfx::border(dc, all, r_md, 1., c(edge))?;
                let text = g.text(t, Style::Button, header::ADD_IMAGES, 1e4)?;
                let x = 1. + s5;
                gfx::icon(
                    dc,
                    &g.factory,
                    "image",
                    &[],
                    (x, (h - 16.) / 2., 16.),
                    1.8,
                    c("text"),
                )?;
                gfx::text(
                    dc,
                    &text,
                    x + 16. + s3,
                    ((h - text.height) / 2.).round(),
                    c("text"),
                )?;
            }
            // `.screenshot-export-disclosure`: title, summary and a chevron
            // that turns over while the panel is open.
            Target::ExportSettings => {
                let (bg, edge, ink) = if lit {
                    ("control-hover", "border-strong", "text")
                } else {
                    ("control", "control-border", "text-muted")
                };
                gfx::fill_round(dc, all, r_md, c(bg))?;
                gfx::border(dc, all, r_md, 1., c(edge))?;
                let title = g.text(t, Style::Button, "Export settings", 1e4)?;
                let summary = self.export_view().map(|v| v.summary).unwrap_or_default();
                let summary = g.text(t, Style::MonoTiny, &summary, 1e4)?;
                let room = (w - 1. - s5 - 15. - 2. * s4).max(1.);
                g.ellipsis(&title, room)?;
                g.ellipsis(&summary, room)?;
                let top = ((h - title.height - 2. - summary.height - 2.) / 2.).round();
                gfx::text(dc, &title, 1. + s5, top, c(ink))?;
                gfx::text(
                    dc,
                    &summary,
                    1. + s5,
                    top + title.height + 3.,
                    c("text-subtle"),
                )?;
                let chevron = if self.export.open {
                    "chevron-up"
                } else {
                    "chevron-down"
                };
                gfx::icon(
                    dc,
                    &g.factory,
                    chevron,
                    &[],
                    (w - 1. - s4 - 15., (h - 15.) / 2., 15.),
                    1.8,
                    c(ink),
                )?;
            }
            // `.recording-destination button`.
            Target::Change => {
                let enabled = self.enabled(target);
                let ink = if !enabled {
                    t.color_alpha("text-muted", 0.45)
                } else if lit {
                    c("text")
                } else {
                    c("text-muted")
                };
                let text = g.text(t, Style::Tiny, "Change…", 1e4)?;
                gfx::text(dc, &text, s3, ((h - text.height) / 2.).round(), ink)?;
            }
            // `.screenshot-layers-heading button`.
            Target::AddLayer => {
                if lit {
                    gfx::fill_round(dc, all, r_md, c("surface-hover"))?;
                }
                icon("plus", 16., 1.8, c(if lit { "text" } else { "text-muted" }))?;
            }
            Target::Undo | Target::Redo => {
                if lit {
                    gfx::fill_round(dc, all, r_md, c("surface-hover"))?;
                }
                let name = if target == Target::Undo {
                    "undo"
                } else {
                    "redo"
                };
                icon(name, 16., 1.8, c(if lit { "text" } else { "text-muted" }))?;
            }
            Target::Fit | Target::ZoomOut | Target::ZoomIn => {
                let active = target == Target::Fit && self.fit_mode();
                let (bg, ink) = match (lit, active) {
                    (true, _) => (Some("surface-hover"), "text"),
                    (false, true) => (
                        Some("surface-selected"),
                        if t.appearance == "dark" {
                            "theme-accent-text"
                        } else {
                            "theme-accent-readable"
                        },
                    ),
                    (false, false) => (None, "text-muted"),
                };
                if let Some(bg) = bg {
                    gfx::fill(dc, all, c(bg))?;
                }
                let name = match target {
                    Target::Fit => "fit",
                    Target::ZoomOut => "minus",
                    _ => "plus",
                };
                icon(name, 14., 1.8, c(ink))?;
            }
            Target::Slider => {
                if !lit {
                    let track = rect(s4, (h - 3.) / 2., w - s4, (h + 3.) / 2.);
                    gfx::fill_round(dc, track, 1.5, c("n-6"))?;
                }
            }
            Target::Tool(i) => {
                let active = self.tool_active(i);
                if lit && active {
                    return Ok(());
                }
                let ink = if active {
                    gfx::fill_round(dc, all, radius, c("theme-accent"))?;
                    c("theme-accent-ink")
                } else if lit {
                    gfx::fill_round(dc, all, radius, c("surface-hover"))?;
                    c("text")
                } else {
                    c("text-muted")
                };
                let name = if i == shapes_index() && SHAPE_TOOLS.iter().any(|s| s.key == self.tool)
                {
                    SHAPE_TOOLS[self.last_shape].icon
                } else {
                    RAIL_TOOLS[i].icon
                };
                icon(name, 18., 1.75, ink)?;
                if i == shapes_index() {
                    // The corner caret (`::after`).
                    let caret = D2D1_COLOR_F {
                        a: ink.a * 0.72,
                        ..ink
                    };
                    let (x, y) = (w - 5., h - 5.);
                    unsafe {
                        let path = g.factory.CreatePathGeometry()?;
                        let sink = path.Open()?;
                        sink.BeginFigure(Vector2 { X: x, Y: y - 7. }, D2D1_FIGURE_BEGIN_FILLED);
                        sink.AddLines(&[Vector2 { X: x, Y: y }, Vector2 { X: x - 7., Y: y }]);
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        sink.Close()?;
                        dc.FillGeometry(&path, &gfx::brush(dc, caret)?, None);
                    }
                }
            }
            Target::Shape(i) => {
                let active = i == self.last_shape;
                if lit && active {
                    return Ok(());
                }
                let ink = if active {
                    gfx::fill_round(dc, all, r_md, c("theme-accent"))?;
                    c("theme-accent-ink")
                } else if lit {
                    gfx::fill_round(dc, all, r_md, c("surface-hover"))?;
                    c("text")
                } else {
                    c("text-muted")
                };
                icon(SHAPE_TOOLS[i].icon, 22., 1.75, ink)?;
            }
            Target::Divider => {
                if lit {
                    let x = (w - t.n("s-1")) / 2.;
                    gfx::fill(dc, rect(x, 0., x + t.n("s-1"), h), c("theme-accent"))?;
                }
            }
            Target::Layer(i) => {
                let Some(layer) = self.layer(i) else {
                    return Ok(());
                };
                let selected = self.selected.as_deref() == Some(layer.id.as_str());
                if lit {
                    if !selected {
                        gfx::fill_round(dc, all, radius, c("surface-hover"))?;
                    }
                    return Ok(());
                }
                if selected {
                    gfx::fill_round(dc, all, radius, c("surface-selected"))?;
                    gfx::border(dc, all, radius, 1., t.color_alpha("theme-accent", 0.4))?;
                }
                // Grip, preview, copy; then the dimmed layer menu (stub).
                let grip = if layer.locked { 0.35 } else { 0.5 };
                gfx::icon(
                    dc,
                    &g.factory,
                    "grip",
                    &[],
                    (1. + s3, (h - 18.) / 2., 18.),
                    1.6,
                    t.color_alpha("text-subtle", grip),
                )?;
                let px = 1. + s3 + 12. + s4;
                let preview = rect(px, (h - 32.) / 2., px + 44., (h + 32.) / 2.);
                let fade = if layer.visible { 1. } else { 0.42 };
                draw_thumb_well(dc, t, preview, fade)?;
                match &layer.thumb {
                    Some(thumb) => {
                        draw_thumb(dc, thumb, preview, t.n("r-sm"), layer.is_image, fade)?
                    }
                    None => gfx::icon(
                        dc,
                        &g.factory,
                        layer.icon,
                        &[],
                        (px + 13., (h - 18.) / 2., 18.),
                        1.7,
                        t.color_alpha("text-muted", fade),
                    )?,
                }
                gfx::border(dc, preview, t.n("r-sm"), 1., t.color_alpha("border", fade))?;
                let cx = px + 44. + s4;
                let room = (w - cx - s3 - 3. * QUICK.0 - 4. - s3).max(1.);
                let name = g.text(t, Style::Button, &layer.name, 1e4)?;
                g.ellipsis(&name, room)?;
                let kind = g.text(t, Style::Small, layer.kind, 1e4)?;
                g.ellipsis(&kind, room)?;
                let block = name.height + 2. + kind.height;
                let y = ((h - block) / 2.).round();
                let kind_y = if self.renaming() == Some(i) {
                    self.draw_rename(dc, (w, h))?;
                    self.rename_kind_y(w, h)
                } else {
                    gfx::text(dc, &name, cx, y, t.color_alpha("text", fade))?;
                    y + name.height + 2.
                };
                gfx::text(dc, &kind, cx, kind_y, t.color_alpha("text-subtle", fade))?;
            }
            Target::More(i) => self.draw_more(dc, i, lit, (w, h))?,
            Target::Eye(i) | Target::Lock(i) => {
                let Some(layer) = self.layer(i) else {
                    return Ok(());
                };
                let on = match target {
                    Target::Eye(_) => !layer.visible,
                    _ => layer.locked,
                };
                if lit {
                    gfx::fill_round(dc, all, radius, c("surface-hover"))?;
                    return Ok(());
                }
                // `.screenshot-layer-quick-actions > button.active`: hidden
                // or locked.
                let ink = if on {
                    gfx::fill_round(dc, all, radius, c("surface-selected"))?;
                    c(if t.appearance == "dark" {
                        "theme-accent-text"
                    } else {
                        "theme-accent-readable"
                    })
                } else {
                    t.color_alpha("text-subtle", if on { 1. } else { 0.5 })
                };
                let name = match (target, layer.visible, layer.locked) {
                    (Target::Eye(_), true, _) => "eye",
                    (Target::Eye(_), false, _) => "eye-off",
                    (_, _, true) => "lock",
                    _ => "unlock",
                };
                icon(name, 15., 1.8, ink)?;
            }
            Target::Copy => {
                // `.screenshot-export-secondary > button.success`: Copied
                // drops the border for the positive surface and ink.
                let (icon_name, label, ink) = if self.copied {
                    gfx::fill_round(dc, all, r_md, c("positive-surface"))?;
                    ("check", "Copied", c("positive-text"))
                } else {
                    let (bg, edge) = if lit {
                        ("control-hover", "border-strong")
                    } else {
                        gfx::shadow(dc, all, r_md, t.shadow("shadow-btn"))?;
                        ("control", "control-border")
                    };
                    gfx::fill_round(dc, all, r_md, c(bg))?;
                    gfx::tactile_finish(dc, &g.factory, (all, r_md), t, false, lit, 1.)?;
                    gfx::border(dc, all, r_md, 1., c(edge))?;
                    ("copy", "Copy image", c("text"))
                };
                let text = g.text(t, Style::Button, label, 1e4)?;
                let x = (w - 15. - s3 - text.width) / 2.;
                gfx::icon(
                    dc,
                    &g.factory,
                    icon_name,
                    &[],
                    (x, (h - 15.) / 2., 15.),
                    1.7,
                    ink,
                )?;
                gfx::text(dc, &text, x + 15. + s3, (h - text.height) / 2., ink)?;
            }
            Target::SaveAsNew => {
                let on = self.pressed(target).unwrap_or(false);
                let x = t.n("s-2");
                let y = ((h - SWITCH.1) / 2.).round();
                let track = rect(x, y, x + SWITCH.0, y + SWITCH.1);
                let pill = SWITCH.1 / 2.;
                if lit {
                    gfx::border(dc, track, pill, 1., c("border-strong"))?;
                    return Ok(());
                }
                if on {
                    gfx::fill_round(dc, track, pill, c("theme-accent"))?;
                } else {
                    gfx::fill_round(dc, track, pill, c("n-4"))?;
                    gfx::border(dc, track, pill, 1., c("border"))?;
                }
                let knob = SWITCH.1 - 6.;
                let kx = if on { track.right - 3. - knob } else { x + 3. };
                let k = rect(kx, y + 3., kx + knob, y + 3. + knob);
                gfx::fill_round(
                    dc,
                    k,
                    knob / 2.,
                    if on {
                        c("theme-accent-ink")
                    } else {
                        c("text-subtle")
                    },
                )?;
            }
            Target::Save => {
                if !lit {
                    gfx::shadow(dc, all, radius, t.shadow("shadow-btn-primary"))?;
                }
                let bg = if lit { "solid-hover" } else { "solid" };
                gfx::fill_round(dc, all, radius, c(bg))?;
                gfx::tactile_finish(dc, &g.factory, (all, radius), t, false, lit, 1.)?;
                gfx::border(
                    dc,
                    all,
                    radius,
                    1.,
                    D2D1_COLOR_F {
                        r: 0.,
                        g: 0.,
                        b: 0.,
                        a: 0.1,
                    },
                )?;
                let text = g.text(t, Style::Strong, "Save", 1e4)?;
                let x = (w - 15. - s3 - text.width) / 2.;
                let ink = c("solid-ink");
                gfx::icon(
                    dc,
                    &g.factory,
                    "save",
                    &[],
                    (x, (h - 15.) / 2., 15.),
                    1.7,
                    ink,
                )?;
                gfx::text(dc, &text, x + 15. + s3, (h - text.height) / 2., ink)?;
                let _ = s5;
            }
            Target::Prop(_) | Target::LayerAct(_) | Target::Compare(_) | Target::Expand => {}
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
            if n.clip {
                dc.PushAxisAlignedClip(
                    &rect(
                        x * scale,
                        y * scale,
                        (x + n.rect.w) * scale,
                        (y + n.rect.h) * scale,
                    ),
                    D2D1_ANTIALIAS_MODE_ALIASED,
                );
            }
            if n.kind == Kind::Image {
                self.paint_image(dc, scale, (x, y))?;
            } else if n.kind != Kind::Group {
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
            if n.clip {
                dc.PopAxisAlignedClip();
            }
            if layer {
                dc.PopLayer();
            }
        }
        Ok(())
    }

    /// The image scaled into its rect, as the compositor would show it.
    fn paint_image(&self, dc: &ID2D1DeviceContext, scale: f32, (x, y): (f32, f32)) -> Result<()> {
        let Some(r) = self.image_rect() else {
            return Ok(());
        };
        let dest = rect(
            (x * scale).round(),
            (y * scale).round(),
            (x * scale).round() + r.width as f32 * scale,
            (y * scale).round() + r.height as f32 * scale,
        );
        unsafe {
            let bitmap = match (&self.image, &self.presented) {
                (Some(pixels), _) => bitmap(dc, &pixels.bgra, (pixels.width, pixels.height))?,
                // A window keeps no copy (its taskbar thumbnail): the
                // committed frame, first shrunk to the size it shows at.
                (None, Some(p)) => {
                    let (fw, fh) = p.frame.dimensions();
                    let w = ((dest.right - dest.left).ceil() as u32).clamp(1, fw);
                    let h = ((dest.bottom - dest.top).ceil() as u32).clamp(1, fh);
                    let small;
                    let frame = if (w, h) == (fw, fh) {
                        &*p.frame
                    } else {
                        small = image::imageops::thumbnail(&*p.frame, w, h);
                        &small
                    };
                    bitmap(dc, &convert(frame, (0, 0, w, h)), (w, h))?
                }
                (None, None) => return Ok(()),
            };
            let target: &ID2D1RenderTarget = dc;
            target.DrawBitmap(
                &bitmap,
                Some(&dest),
                1.,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        Ok(())
    }

    // ---- composition ----

    fn client_dips(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        (rc.right as f32 / self.scale, rc.bottom as f32 / self.scale)
    }

    pub fn prepare(&mut self) -> Result<()> {
        if std::mem::take(&mut self.relayout) {
            let (w, h) = if self.hwnd.is_invalid() {
                (self.w, self.h)
            } else {
                self.client_dips()
            };
            self.layout(w, h)?;
            for node in &mut self.nodes {
                node.props = true;
            }
            self.refresh(false);
        }
        self.place_expand();
        self.place_quick();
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
        let count = self.nodes.len();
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
                    if self.nodes[i].kind == Kind::Pulse {
                        visual.SetOpacity2(0.)?;
                        self.pulse_fresh = true;
                    }
                    if self.nodes[i].kind == Kind::Image {
                        visual.SetBitmapInterpolationMode(
                            DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR,
                        )?;
                    }
                    self.visuals[i] = Some(visual);
                }
                let visual = self.visuals[i].as_ref().expect("visual").clone();
                let node = &mut self.nodes[i];
                if node.props {
                    node.props = false;
                    let parent = node.parent.map_or((0., 0.), |p| origin[p]);
                    if node.kind == Kind::Image {
                        // Zoom and pan: a transform on the document-sized surface.
                        if let Some((width, height)) = self.image_size {
                            let (sx, sy) =
                                (snapped[i].0 / width as f32, snapped[i].1 / height as f32);
                            visual.SetOffsetX2(0.)?;
                            visual.SetOffsetY2(0.)?;
                            // IDCompositionVisual's 2D overload, not Visual3's 4×4 one.
                            let flat: &IDCompositionVisual = &visual;
                            flat.SetTransform2(&Matrix3x2 {
                                M11: sx,
                                M12: 0.,
                                M21: 0.,
                                M22: sy,
                                M31: origin[i].0 - parent.0,
                                M32: origin[i].1 - parent.1,
                            })?;
                        }
                    } else {
                        let offset = (origin[i].0 - parent.0, origin[i].1 - parent.1);
                        self.offsets[i] = offset;
                        visual.SetOffsetX2(offset.0)?;
                        visual.SetOffsetY2(offset.1)?;
                    }
                    // The caret's opacity belongs to its blink animation: a
                    // static value here would replace it after any relayout.
                    if !matches!(
                        node.kind,
                        Kind::Caret | Kind::FieldCaret | Kind::Pulse | Kind::ExpandGlow
                    ) {
                        visual.SetOpacity2(node.opacity)?;
                    }
                    visual.SetVisible(node.visible)?;
                    if node.clip {
                        let bleed = (node.bleed * s).round();
                        visual.SetClip2(&rect(
                            bleed,
                            bleed,
                            bleed + snapped[i].0,
                            bleed + snapped[i].1,
                        ))?;
                    }
                }
                if matches!(node.kind, Kind::Group | Kind::List) || !shown[i] {
                    continue;
                }
                if node.kind == Kind::Image {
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
                    if node.kind == Kind::Overlay {
                        self.overlay_drawn = (None, None);
                        self.overlay_fresh = true;
                    }
                }
                if node.dirty {
                    node.dirty = false;
                    draws.push(i);
                }
            }
        }
        self.upload_image()?;
        // A failed draw keeps its node dirty and does not skip the others or
        // the commit, so one bad surface cannot freeze the rest of the window.
        let mut failed = None;
        for i in draws {
            let (surface, size) = self.surfaces[i].as_ref().expect("surface").clone();
            let node = &self.nodes[i];
            let bleed = (node.bleed * s).round();
            let axis = |px: f32, dips: f32| if dips > 0. { px / dips } else { s };
            let scale = (
                axis(snapped[i].0, node.rect.w),
                axis(snapped[i].1, node.rect.h),
            );
            let drawn = if node.kind == Kind::Overlay {
                self.draw_overlay_region(&surface, size, scale)
            } else {
                gfx::draw_surface(&surface, size, scale, bleed, |dc| self.draw(dc, i))
            };
            if let Err(error) = drawn {
                self.nodes[i].dirty = true;
                if self.nodes[i].kind == Kind::Overlay {
                    self.overlay_fresh = true;
                }
                failed.get_or_insert(error);
            }
        }
        self.start_motions(&dcomp)?;
        self.glow_motion(&dcomp)?;
        if std::mem::take(&mut self.pulse_fresh) {
            self.pulse_crop(&dcomp)?;
        }
        if std::mem::take(&mut self.caret_blink) {
            self.blink_caret(&dcomp)?;
        }
        unsafe { dcomp.Commit()? };
        failed.map_or(Ok(()), Err)
    }

    /// Redraw only the union of the overlay's old and new content.
    fn draw_overlay_region(
        &mut self,
        surface: &IDCompositionSurface,
        size: (u32, u32),
        scale: (f32, f32),
    ) -> Result<()> {
        let now = self.overlay_parts();
        let fresh = std::mem::take(&mut self.overlay_fresh);
        let rest_changed = std::mem::take(&mut self.overlay_rest_dirty);
        let full = Rect::new(0., 0., size.0 as f32 / scale.0, size.1 as f32 / scale.1);
        let region = overlay_region(fresh, rest_changed, self.overlay_drawn, now, full);
        self.overlay_drawn = now;
        let Some(region) = region else {
            return Ok(());
        };
        let px = RECT {
            left: ((region.x * scale.0).floor() as i32).clamp(0, size.0 as i32),
            top: ((region.y * scale.1).floor() as i32).clamp(0, size.1 as i32),
            right: (((region.x + region.w) * scale.0).ceil() as i32).clamp(0, size.0 as i32),
            bottom: (((region.y + region.h) * scale.1).ceil() as i32).clamp(0, size.1 as i32),
        };
        if px.right <= px.left || px.bottom <= px.top {
            return Ok(());
        }
        unsafe {
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = surface.BeginDraw(Some(&px), &mut offset)?;
            dc.SetDpi(96., 96.);
            let (ox, oy) = ((offset.x - px.left) as f32, (offset.y - px.top) as f32);
            dc.SetTransform(&Matrix3x2::translation(ox, oy));
            dc.PushAxisAlignedClip(
                &rect(
                    px.left as f32,
                    px.top as f32,
                    px.right as f32,
                    px.bottom as f32,
                ),
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
            dc.Clear(Some(&D2D1_COLOR_F::default()));
            dc.SetTransform(&Matrix3x2 {
                M11: scale.0,
                M12: 0.,
                M21: 0.,
                M22: scale.1,
                M31: ox,
                M32: oy,
            });
            let result = self.draw_overlay(&dc);
            dc.PopAxisAlignedClip();
            surface.EndDraw()?;
            result
        }
    }

    /// Upload queued pixels: a new surface when there is none or the size
    /// changed, else only each changed rectangle. A new surface without
    /// whole pixels queued is rebuilt from the committed frame.
    fn upload_image(&mut self) -> Result<()> {
        let i = self.image_node;
        let (Some(size), Some(visual)) = (self.image_size, self.visuals[i].clone()) else {
            return Ok(());
        };
        let fresh = self.surfaces[i]
            .as_ref()
            .is_none_or(|(_, have)| *have != size);
        if !fresh && self.uploads.is_empty() {
            return Ok(());
        }
        let mut uploads = std::mem::take(&mut self.uploads);
        let mut opaque_restore = None;
        if fresh && uploads.first().is_none_or(|first| first.damage.is_some()) {
            // Damage alone can't fill a new surface; the committed frame
            // already holds every committed change.
            let Some(presented) = self
                .presented
                .as_ref()
                .filter(|p| p.frame.dimensions() == size)
            else {
                self.uploads = uploads;
                return Ok(());
            };
            if captures_app::editor_render::has_opaque_background(&presented.document) {
                // Opaque RGBA frames upload directly via DXGI_FORMAT_R8G8B8A8_UNORM
                // with D2D1_ALPHA_MODE_IGNORE, skipping a 33 MB CPU swizzle on
                // the UI thread when restoring a 4K editor.
                opaque_restore = Some(std::sync::Arc::clone(&presented.frame));
                uploads.clear();
            } else {
                uploads = vec![Pixels {
                    width: size.0,
                    height: size.1,
                    bgra: convert(&presented.frame, (0, 0, size.0, size.1)),
                    damage: None,
                }];
            }
        }
        if fresh {
            // A plain surface: partial updates to a tiled virtual surface left
            // a stale 1 px seam along old update edges on hardware (pass 14).
            let surface = self.g.surface(size.0, size.1)?;
            unsafe { visual.SetContent(&surface)? };
            self.surfaces[i] = Some((surface, size));
            self.nodes[i].props = true;
            self.need = true;
        }
        let surface = self.surfaces[i].as_ref().expect("surface").0.clone();
        if let Some(frame) = opaque_restore {
            let (w, h) = size;
            if w > 0 && h > 0 {
                unsafe {
                    let update = RECT {
                        left: 0,
                        top: 0,
                        right: w as i32,
                        bottom: h as i32,
                    };
                    let mut offset = POINT::default();
                    let dc: ID2D1DeviceContext = surface.BeginDraw(Some(&update), &mut offset)?;
                    dc.SetDpi(96., 96.);
                    dc.SetTransform(&Matrix3x2::identity());
                    let (ox, oy) = (offset.x as f32, offset.y as f32);
                    let area = rect(ox, oy, ox + w as f32, oy + h as f32);
                    dc.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
                    let result = bitmap_opaque_rgba(&dc, frame.as_raw(), (w, h)).map(|bitmap| {
                        let target: &ID2D1RenderTarget = &dc;
                        target.DrawBitmap(
                            &bitmap,
                            Some(&area),
                            1.,
                            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                            None,
                        );
                    });
                    dc.PopAxisAlignedClip();
                    surface.EndDraw()?;
                    result?;
                }
            }
        }
        for pixels in &uploads {
            let (x, y, w, h) = pixels.damage.unwrap_or((0, 0, size.0, size.1));
            if w == 0 || h == 0 {
                continue;
            }
            unsafe {
                let update = RECT {
                    left: x as i32,
                    top: y as i32,
                    right: (x + w) as i32,
                    bottom: (y + h) as i32,
                };
                let mut offset = POINT::default();
                let dc: ID2D1DeviceContext = surface.BeginDraw(Some(&update), &mut offset)?;
                dc.SetDpi(96., 96.);
                dc.SetTransform(&Matrix3x2::identity());
                let (ox, oy) = (offset.x as f32, offset.y as f32);
                let area = rect(ox, oy, ox + w as f32, oy + h as f32);
                dc.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
                dc.Clear(Some(&D2D1_COLOR_F::default()));
                let result = bitmap(&dc, &pixels.bgra, (w, h)).map(|bitmap| {
                    let target: &ID2D1RenderTarget = &dc;
                    target.DrawBitmap(
                        &bitmap,
                        Some(&area),
                        1.,
                        D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                        None,
                    );
                });
                dc.PopAxisAlignedClip();
                surface.EndDraw()?;
                result?;
            }
        }
        Ok(())
    }

    /// Minimized or hidden: let go of every composition surface, the image
    /// surface included, and the memory the device kept for them. Nothing
    /// is lost: `frame` redraws them all when the window shows again.
    pub(crate) fn release_surfaces(&mut self) {
        if self.released || self.dcomp.is_none() {
            return;
        }
        self.released = true;
        crate::thumbnail::set_iconic(self.hwnd, true);
        for (i, slot) in self.surfaces.iter_mut().enumerate() {
            if slot.take().is_some() {
                if let Some(visual) = &self.visuals[i] {
                    let _ = unsafe { visual.SetContent(None) };
                }
                self.nodes[i].dirty = true;
            }
        }
        // Drop the GPU comparison After bitmap too (up to 33 MB VRAM at 4K);
        // `restore_surfaces` re-populates it from the cached export bytes.
        if self.compare.bitmap.take().is_some() {
            self.export.compare_sent = false;
            self.nodes[self.compare_node].dirty = true;
        }
        // The rebuilt image surface starts from the committed frame.
        self.uploads.clear();
        self.g.release_unused();
        unsafe { SetTimer(Some(self.hwnd), TIMER_RELEASE, RELEASE_SETTLE_MS, None) };
    }

    /// Shown again: redraw now, before the compositor shows the window. A
    /// window shown while minimized waits for its restore.
    pub(crate) fn restore_surfaces(&mut self) {
        if self.released && !unsafe { IsIconic(self.hwnd) }.as_bool() {
            self.released = false;
            crate::thumbnail::set_iconic(self.hwnd, false);
            if self.compare_visible()
                && self.compare.bitmap.is_none()
                && !self.export.estimating
                && !self.export.compare_sent
            {
                self.schedule_estimate();
            }
            self.relayout = true;
            self.present();
        }
    }

    fn start_motions(&mut self, dcomp: &IDCompositionDesktopDevice) -> Result<()> {
        let now = Instant::now();
        self.motions.retain(|m| !m.applied || m.progress(now) < 1.);
        for motion in self.motions.iter_mut().filter(|m| !m.applied) {
            motion.applied = true;
            if motion.fresh {
                motion.fresh = false;
                motion.start = now;
            }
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
                    let (v0, v1) = (motion.value_at(p0), motion.value_at(p1));
                    animation.AddCubic(f64::from(step * k as f32), v0, (v1 - v0) / step, 0., 0.)?;
                }
                animation.End(f64::from(remaining), motion.value_at(1.))?;
                visual.SetOpacity(&animation)?;
            }
        }
        Ok(())
    }

    /// Restart the caret's blink, solid first, as a repeating compositor
    /// animation at the system rate (no timer, no redraw); the IME windows
    /// follow the caret.
    fn blink_caret(&mut self, dcomp: &IDCompositionDesktopDevice) -> Result<()> {
        // The label's caret, or a focused property input's.
        let node = if self.rename.is_some() {
            self.rename_caret
        } else if self.field.is_some() {
            self.field_caret_node()
        } else {
            self.caret
        };
        let Some(visual) = self.visuals[node].clone() else {
            return Ok(());
        };
        unsafe {
            let blink = GetCaretBlinkTime();
            if blink == 0 || blink == u32::MAX {
                visual.SetOpacity2(1.)?;
            } else {
                let on = f64::from(blink) / 1000.;
                let animation = dcomp.CreateAnimation()?;
                animation.AddCubic(0., 1., 0., 0., 0.)?;
                animation.AddCubic(on, 0., 0., 0., 0.)?;
                animation.AddRepeat(2. * on, 2. * on)?;
                visual.SetOpacity(&animation)?;
            }
        }
        if let Some(rect) = self
            .rename_ime_rect()
            .or_else(|| self.field_ime_rect())
            .or_else(|| self.ime_rect())
        {
            crate::textfield::ime_position(self.hwnd, rect);
        }
        Ok(())
    }

    /// `screenshot-cta-pulse 2.4s ease-in-out infinite`: the ring grows from
    /// nothing to 5 px as its alpha rises to 22 %, then shrinks and fades,
    /// set once on its visual (no timer, no redraw). The plate scales from
    /// the button's size to its 5 px outset about the button's centre.
    /// Reduced motion shows no ring, as shipping's 0.01 ms single run ends
    /// on the transparent 0 % keyframe.
    fn pulse_crop(&mut self, dcomp: &IDCompositionDesktopDevice) -> Result<()> {
        let Some(visual) = self.visuals[self.pulse].clone() else {
            return Ok(());
        };
        if self.reduced_motion {
            unsafe {
                visual.SetOpacity2(0.)?;
                let flat: &IDCompositionVisual = &visual;
                flat.SetTransform(None::<&IDCompositionTransform>)?;
            }
            return Ok(());
        }
        let half = f64::from(PULSE_SECONDS) / 2.;
        // Smoothstep halves: 3u² − 2u³ up, then its mirror down.
        let (q, c) = (3. / (half * half), -2. / (half * half * half));
        // `from` at rest, 1 at the 50 % keyframe.
        let wave = |from: f32| -> Result<IDCompositionAnimation> {
            let d = 1. - from;
            unsafe {
                let animation = dcomp.CreateAnimation()?;
                animation.AddCubic(0., from, 0., d * q as f32, d * c as f32)?;
                animation.AddCubic(half, 1., 0., -d * q as f32, -d * c as f32)?;
                animation.AddRepeat(2. * half, 2. * half)?;
                Ok(animation)
            }
        };
        let n = &self.nodes[self.pulse];
        let s = self.scale;
        let (w, h) = (n.rect.w.max(1.), n.rect.h.max(1.));
        let bleed = (n.bleed * s).round();
        unsafe {
            visual.SetOpacity(&wave(0.)?)?;
            let scale = dcomp.CreateScaleTransform()?;
            scale.SetCenterX2(bleed + w * s / 2.)?;
            scale.SetCenterY2(bleed + h * s / 2.)?;
            scale.SetScaleX(&wave(w / (w + 2. * PULSE_SPREAD))?)?;
            scale.SetScaleY(&wave(h / (h + 2. * PULSE_SPREAD))?)?;
            // IDCompositionVisual's 2D overload, not Visual3's 4×4 one.
            let flat: &IDCompositionVisual = &visual;
            flat.SetTransform(&scale)?;
        }
        Ok(())
    }

    /// Draw and commit now, waiting for the compositor (resize).
    fn present(&mut self) {
        self.need = false;
        if let Err(error) = self.frame() {
            eprintln!("editor frame failed: {error:?}");
        }
        if let Some(dcomp) = &self.dcomp {
            unsafe {
                let _ = dcomp.WaitForCommitCompletion();
            }
        }
    }

    /// One frame if due; the run loop calls this after clearing `woken`.
    pub fn service(&mut self) -> (bool, Vec<Event>) {
        // The IME is on only while a label is open or a property input has
        // focus, like a focused textarea.
        let text = self.inline.is_some() || self.field.is_some() || self.rename.is_some();
        if text != self.ime && !self.hwnd.is_invalid() {
            crate::textfield::ime_enable(self.hwnd, text);
            self.ime = text;
        }
        if self.need {
            self.need = false;
            if let Err(error) = self.frame() {
                eprintln!("editor frame failed: {error:?}");
            }
        }
        (self.need, std::mem::take(&mut self.events))
    }

    fn retheme(&mut self) {
        let settings = captures_settings::load(&self.settings_file).unwrap_or_default();
        let tokens = appearance::tokens(self.appearance.as_deref(), &settings);
        if !tokens.same_look(&self.t) {
            appearance::title_bar(self.hwnd, &tokens);
            self.t = tokens;
            for node in &mut self.nodes {
                node.dirty = true;
            }
            self.page_key = (f32::NAN, 0., 0., 0.);
            self.page_solid_edges_outside = None;
            // The particles' dot carries the accent.
            self.glow_dot = None;
            self.glow_particles_dirty = true;
            self.relayout = true;
            self.need = true;
        }
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let s = self.scale;
        let x = (lp.0 & 0xffff) as i16 as f32 / s;
        let y = ((lp.0 >> 16) & 0xffff) as i16 as f32 / s;
        let key_down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) } < 0;
        match msg {
            // No menu bar: lone Alt/F10 must not enter a modal menu loop.
            // Alt+Space carries a character in lParam and still reaches Windows.
            WM_SYSCOMMAND if wp.0 & 0xfff0 == SC_KEYMENU as usize && lp.0 == 0 => {
                return Some(LRESULT(0));
            }
            WM_SIZE if wp.0 == SIZE_MINIMIZED as usize => self.release_surfaces(),
            WM_SIZE => {
                if lp.0 & 0xffff != 0 && (lp.0 >> 16) & 0xffff != 0 {
                    // A restore redraws what minimizing released.
                    if std::mem::take(&mut self.released) {
                        crate::thumbnail::set_iconic(self.hwnd, false);
                    }
                    self.relayout = true;
                    self.present();
                }
            }
            // Hidden (closing, or by another app): as minimized.
            WM_SHOWWINDOW if wp.0 == 0 => self.release_surfaces(),
            WM_SHOWWINDOW => self.restore_surfaces(),
            // Released for being covered: redraw before coming to the front
            // or showing, and when the occlusion watch sees it uncovered.
            WM_WINDOWPOSCHANGING => {
                let pos = unsafe { &*(lp.0 as *const WINDOWPOS) };
                let flags = pos.flags.0;
                if flags & SWP_HIDEWINDOW.0 == 0
                    && (flags & SWP_NOZORDER.0 == 0 || flags & SWP_SHOWWINDOW.0 != 0)
                    && crate::occlusion::take(self.hwnd)
                {
                    self.restore_surfaces();
                }
                return None;
            }
            crate::occlusion::WM_UNCOVERED => {
                if unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
                    self.restore_surfaces();
                }
            }
            // Released: the taskbar's thumbnail and Peek, painted offscreen.
            crate::thumbnail::WM_DWMSENDICONICTHUMBNAIL
            | crate::thumbnail::WM_DWMSENDICONICLIVEPREVIEWBITMAP => {
                let clear = self.t.color("surface-canvas");
                let sent = crate::thumbnail::send(
                    self.hwnd,
                    msg,
                    lp,
                    &self.g,
                    (self.w, self.h),
                    self.scale,
                    clear,
                    |dc| self.paint(dc, self.scale),
                );
                if let Err(error) = sent {
                    eprintln!("editor thumbnail: {error}");
                }
                if self.released {
                    self.g.release_unused();
                }
                return Some(LRESULT(0));
            }
            // Only the run loop clears `woken`.
            WM_APP_WAKE => {}
            WM_APP_OUTCOME => {
                let outcomes: Vec<Outcome> = self.outcomes.try_iter().collect();
                for outcome in outcomes {
                    self.receive(outcome);
                }
            }
            WM_TIMER if wp.0 == TIMER_RELEASE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_RELEASE);
                }
                if self.released {
                    self.g.release_unused();
                }
            }
            WM_TIMER if wp.0 == TIMER_COPIED => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_COPIED);
                }
                self.copied = false;
                self.export_changed();
            }
            WM_TIMER if wp.0 == TIMER_NOTICE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_NOTICE);
                }
                // Errors and Saving… stay until something replaces them.
                if !self.saving && self.notice.as_ref().is_some_and(|(_, error)| !error) {
                    self.set_notice(None);
                }
            }
            WM_TIMER if wp.0 == TIMER_CLOSE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_CLOSE);
                }
                self.close_ready = true;
            }
            WM_TIMER if wp.0 == TIMER_AUTOSAVE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_AUTOSAVE);
                }
                // The session refuses drafts while a label is open; closing
                // it arms the save again (`DraftAutosave::take_due`).
                if self.inline.is_none() {
                    if self.autosave.take_due(Instant::now()) {
                        let _ = self.jobs.send(Job::Autosave);
                    } else {
                        self.arm_autosave();
                    }
                }
            }
            WM_TIMER if wp.0 == TIMER_PREVIEW => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_PREVIEW);
                }
                self.preview_timer = false;
                if self.preview_dirty {
                    self.preview_gesture();
                }
            }
            WM_TIMER if wp.0 == tips::TIP_TIMER => self.tip_due(),
            WM_SETTINGCHANGE => {
                appearance::invalidate_cache();
                let reduced = appearance::reduced_motion();
                if reduced != self.reduced_motion {
                    self.reduced_motion = reduced;
                    self.pulse_fresh = true;
                    self.glow_breathe = self.glow_key.is_some();
                    self.glow_particles_dirty = true;
                    self.need = true;
                }
                self.retheme();
            }
            WM_CAPTURECHANGED if lp.0 == self.hwnd.0 as isize => return None,
            WM_KILLFOCUS | WM_CAPTURECHANGED => {
                self.pressed = None;
                if let Some(value) = self.quick_opacity_drag {
                    self.set_quick_opacity(value, false);
                }
                if let Some((range, value)) = self.range_drag {
                    self.set_range(range, value, false);
                }
                self.divider_drag = None;
                self.thumb_drag = None;
                self.slider_drag = false;
                self.compare.dragging = false;
                self.text_drag = false;
                self.cancel_row_drag();
                self.cancel_gesture();
                self.refresh(true);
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
                if self.compare.dragging {
                    self.drag_compare(x);
                } else if let Some((y0, from)) = self.thumb_drag {
                    self.drag_props_thumb(y - y0, from);
                } else if let Some((x0, w0)) = self.divider_drag {
                    self.resize_sidebar(Some(w0 + x0 - x));
                } else if let Some((range, _)) = self.range_drag {
                    let value = self.range_at(range, x);
                    self.set_range(range, value, true);
                } else if self.slider_drag {
                    self.slide_to(x);
                } else if self.quick_opacity_drag.is_some() {
                    self.quick_opacity_at(x);
                } else if self.text_drag && self.rename.is_some() {
                    self.rename_point(x, false, true);
                } else if self.row_drag.is_some() {
                    self.drag_row_to(x, y);
                } else if self.text_drag && self.field.is_some() {
                    self.field_point(x, y, false, true);
                } else if self.text_drag {
                    self.text_drag_to(x, y);
                } else if self.gesture.is_some() {
                    self.update(x, y);
                    self.pointer = Some((x, y));
                    if self.brush_mode().is_some() {
                        self.ring_changed();
                    }
                    return Some(LRESULT(0));
                }
                if self.menu.is_some_and(|m| m.rect.contains(x, y)) {
                    let row = self.menu_item_at(x, y);
                    if row.is_some() {
                        self.set_menu_active(row);
                    }
                }
                self.set_pointer(Some((x, y)));
                self.hover_props_thumb(Some((x, y)));
                self.compare_pointer_moved();
                // The brush ring follows the pointer in the overlay.
                if self.brush_mode().is_some() {
                    self.ring_changed();
                }
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.set_pointer(None);
                self.hover_props_thumb(None);
                self.compare_pointer_moved();
                if self.brush_mode().is_some() {
                    self.ring_changed();
                }
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_MBUTTONDOWN => {
                self.dismiss_tip();
                unsafe { SetCapture(self.hwnd) };
                let hit = self.hit(x, y);
                if self.flyout
                    && !self.l.flyout.contains(x, y)
                    && hit != Some(Target::Tool(shapes_index()))
                {
                    self.set_flyout(false);
                }
                // `closeOutside`: a press outside the card and its trigger.
                if self.bg_open
                    && !self.bg_menu_rect().contains(x, y)
                    && hit != Some(Target::Background)
                {
                    self.set_bg_menu(false);
                }
                // Shipping's outside press closes the layer card; its own ⋯
                // toggles it, and its Blend list keeps it.
                if let Some(row) = self.card_row()
                    && self.card_hit(x, y).is_none()
                    && hit != Some(Target::More(row))
                    && !self.menu.is_some_and(|m| m.rect.contains(x, y))
                {
                    self.close_layer_card();
                }
                // An open popup takes presses inside it; one outside closes
                // it (its trigger toggles it instead).
                if let Some(menu) = self.menu {
                    if menu.rect.contains(x, y) {
                        self.menu_press = self.menu_item_at(x, y);
                        return Some(LRESULT(0));
                    }
                    if hit != Some(Target::Prop(menu.kind.trigger())) {
                        self.close_menu();
                    }
                }
                if msg != WM_MBUTTONDOWN && self.press_props_scrollbar(x, y) {
                    return Some(LRESULT(0));
                }
                if msg == WM_MBUTTONDOWN {
                    if self.l.well.contains(x, y) {
                        self.gesture = Some(Gesture::Pan {
                            from: self.viewport,
                            x,
                            y,
                        });
                    }
                    return Some(LRESULT(0));
                }
                // A control takes focus from an open label: commit it.
                if self.inline.is_some() && hit.is_some() {
                    self.finish_text();
                }
                // A press in the rename input edits it; anywhere else blurs
                // it, which commits (`onBlur={finishLayerRename}`).
                if self.rename.is_some() {
                    if self.rename_rect().is_some_and(|r| r.contains(x, y)) {
                        self.rename_point(x, msg == WM_LBUTTONDBLCLK, key_down(VK_SHIFT));
                        self.need = true;
                        return Some(LRESULT(0));
                    }
                    self.finish_rename(true);
                }
                match hit {
                    Some(Target::Divider) => {
                        if msg == WM_LBUTTONDBLCLK {
                            self.resize_sidebar(None);
                        } else {
                            // Pointer resizing keeps focus where it is.
                            self.divider_drag = Some((x, self.sidebar_width()));
                            self.refresh(true);
                        }
                    }
                    Some(Target::Slider) => {
                        self.set_focus(Some(Target::Slider), false);
                        self.slider_drag = true;
                        self.slide_to(x);
                    }
                    Some(target @ Target::Prop(Prop::Quick(Quick::Opacity)))
                        if self.enabled(target) =>
                    {
                        self.set_focus(Some(target), false);
                        self.quick_opacity_at(x);
                    }
                    Some(target @ Target::Prop(Prop::Range(range))) => {
                        self.set_focus(Some(target), false);
                        // The caption is part of the label; only the slider drags.
                        if y >= self.target_rect(target).y + props::SLIDER_TOP {
                            let value = self.range_at(range, x);
                            self.set_range(range, value, true);
                        }
                    }
                    Some(target @ Target::Prop(prop))
                        if Self::is_field(prop) && self.enabled(target) =>
                    {
                        // The filename's first press keeps its select-all
                        // (shipping's `onMouseDown`).
                        let first = prop == Prop::Filename && self.focus != Some(target);
                        self.set_focus(Some(target), false);
                        if !first {
                            self.field_point(x, y, msg == WM_LBUTTONDBLCLK, key_down(VK_SHIFT));
                        }
                    }
                    // Double-clicking an image layer's row renames it.
                    Some(Target::Layer(i)) if msg == WM_LBUTTONDBLCLK && self.can_rename(i) => {
                        self.begin_rename(i);
                    }
                    Some(target @ Target::Layer(i)) if self.enabled(target) => {
                        self.pressed = Some(target);
                        self.set_focus(Some(target), false);
                        self.press_row(i, x, y);
                    }
                    // Steppers (`tabIndex=-1`) leave focus where it is.
                    Some(target @ Target::Prop(Prop::Step(..))) if self.enabled(target) => {
                        self.pressed = Some(target);
                        self.refresh(true);
                    }
                    Some(
                        target @ Target::Compare(
                            part @ (compare::Part::Handle | compare::Part::Range),
                        ),
                    ) if self.enabled(target) => self.press_compare(part, x),
                    Some(target) if self.enabled(target) => {
                        self.pressed = Some(target);
                        self.set_focus(Some(target), false);
                    }
                    Some(_) => {}
                    // The processing veil takes presses (`cursor: wait`).
                    None if self.l.well.contains(x, y)
                        && !self.flyout
                        && !self.quick_contains(x, y)
                        && !self.compare_blocks(x, y) =>
                    {
                        self.set_focus(None, false);
                        self.begin(x, y, msg == WM_LBUTTONDBLCLK);
                        self.sync_compare();
                    }
                    None => {}
                }
                self.need = true;
            }
            WM_LBUTTONUP | WM_MBUTTONUP => {
                self.text_drag = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
                if let Some(row) = self.menu_press.take() {
                    if self.menu_item_at(x, y) == Some(row) {
                        self.choose_menu(row);
                    }
                    self.need = true;
                    return Some(LRESULT(0));
                }
                if self.divider_drag.take().is_some() {
                    self.refresh(true);
                }
                if self.thumb_drag.take().is_some() {
                    self.nodes[self.props_thumb].dirty = true;
                    self.hover_props_thumb(Some((x, y)));
                }
                self.slider_drag = false;
                self.compare.dragging = false;
                if let Some((range, value)) = self.range_drag {
                    self.set_range(range, value, false);
                }
                if let Some(value) = self.quick_opacity_drag {
                    self.set_quick_opacity(value, false);
                }
                if self.gesture.is_some() {
                    self.finish();
                    self.sync_compare();
                }
                let hit = self.hit(x, y);
                if self.drop_row(x, y) {
                    self.pressed = None;
                }
                if let Some(pressed) = self.pressed.take()
                    && hit == Some(pressed)
                {
                    self.activate(pressed);
                }
                self.need = true;
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let delta = ((wp.0 >> 16) & 0xffff) as i16 as f32 / 120.;
                let mut point = POINT {
                    x: (lp.0 & 0xffff) as i16 as i32,
                    y: ((lp.0 >> 16) & 0xffff) as i16 as i32,
                };
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut point);
                }
                let (px, py) = (point.x as f32 / s, point.y as f32 / s);
                let pixels = delta * appearance::wheel_lines() * 100. / 3.;
                if self.menu.is_some_and(|m| m.rect.contains(px, py)) {
                    return Some(LRESULT(0));
                }
                if msg == WM_MOUSEWHEEL && self.wheel_card(px, py, pixels) {
                    self.set_pointer(Some((px, py)));
                    return Some(LRESULT(0));
                }
                if self.l.list.contains(px, py) && msg == WM_MOUSEWHEEL {
                    self.scroll_list(-pixels);
                } else if self.props_view().contains(px, py) && msg == WM_MOUSEWHEEL {
                    self.scroll_props(-pixels);
                } else if self.l.well.contains(px, py) {
                    if msg == WM_MOUSEWHEEL && key_down(VK_CONTROL) {
                        if let (Some(factor), Some(percent)) = (
                            editor_viewport::wheel_zoom_factor(f64::from(-pixels)),
                            self.zoom_percent(),
                        ) {
                            self.zoom_to(percent * factor, Some((px, py)));
                        }
                    } else {
                        let mut viewport = self.viewport;
                        let horizontal = msg == WM_MOUSEHWHEEL || key_down(VK_SHIFT);
                        if horizontal {
                            // WM_MOUSEHWHEEL is positive to the right.
                            let sign = if msg == WM_MOUSEHWHEEL { -1. } else { 1. };
                            viewport.pan_x += f64::from(sign * pixels);
                        } else {
                            viewport.pan_y += f64::from(pixels);
                        }
                        self.set_viewport(viewport);
                    }
                }
                self.set_pointer(Some((px, py)));
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xffff) as u32 != HTCLIENT {
                    return None;
                }
                if let Some((x, y)) = self.pointer
                    && self.tool == "b"
                    && self.divider_drag.is_none()
                    && self.l.well.contains(x, y)
                    && self.hit(x, y).is_none()
                {
                    // `None` hides the system cursor under the brush ring.
                    let shape = self.eraser_cursor(x, y);
                    unsafe {
                        SetCursor(shape.and_then(|c| LoadCursorW(None, c).ok()));
                    }
                    return Some(LRESULT(1));
                }
                let resize = |handle: ResizeHandle| match handle {
                    ResizeHandle::N | ResizeHandle::S => IDC_SIZENS,
                    ResizeHandle::E | ResizeHandle::W => IDC_SIZEWE,
                    ResizeHandle::Nw | ResizeHandle::Se => IDC_SIZENWSE,
                    _ => IDC_SIZENESW,
                };
                let cursor = match self.pointer {
                    _ if self.divider_drag.is_some() => IDC_SIZEWE,
                    // A drag keeps its cursor wherever the pointer goes.
                    _ if matches!(self.gesture, Some(Gesture::Move { .. })) => IDC_SIZEALL,
                    _ if let Some(Gesture::Resize { handle, .. }) = &self.gesture => {
                        resize(*handle)
                    }
                    _ if matches!(
                        self.gesture,
                        Some(Gesture::Rotate { .. } | Gesture::Curve { .. })
                    ) =>
                    {
                        IDC_HAND
                    }
                    Some((x, y)) if self.menu.is_some_and(|m| m.rect.contains(x, y)) => IDC_HAND,
                    Some((x, y)) => match self.hit(x, y) {
                        Some(Target::Divider) => IDC_SIZEWE,
                        Some(Target::Prop(prop)) if Self::is_field(prop) => IDC_IBEAM,
                        Some(Target::Layer(_))
                            if self.rename_rect().is_some_and(|r| r.contains(x, y)) =>
                        {
                            IDC_IBEAM
                        }
                        Some(target) if self.enabled(target) => IDC_HAND,
                        Some(_) => IDC_ARROW,
                        None if self.quick_contains(x, y) => IDC_ARROW,
                        None if self.in_text(x, y) => IDC_IBEAM,
                        // Windows has no grab cursor; the hand reads as one.
                        None if self.l.well.contains(x, y)
                            && (matches!(self.gesture, Some(Gesture::Rotate { .. }))
                                || self
                                    .to_document(x, y)
                                    .and_then(|p| self.rotate_hit(p))
                                    .is_some()) =>
                        {
                            IDC_HAND
                        }
                        None if self.l.well.contains(x, y)
                            && let Some((_, handle)) =
                                self.to_document(x, y).and_then(|p| self.curve_hit(p))
                            && self
                                .to_document(x, y)
                                .and_then(|p| self.handle_at(p))
                                .is_none() =>
                        {
                            match handle {
                                CurveHandle::Start | CurveHandle::End => IDC_SIZEALL,
                                _ => IDC_HAND,
                            }
                        }
                        None if self.l.well.contains(x, y)
                            && self.to_document(x, y).is_some_and(|p| {
                                self.handle_at(p).is_none() && self.shape_body_hit(p).is_some()
                            }) =>
                        {
                            IDC_SIZEALL
                        }
                        None if self.l.well.contains(x, y) => {
                            match self.to_document(x, y).and_then(|p| self.handle_at(p)) {
                                Some(handle) => resize(handle),
                                None if self.tool == "t" => IDC_IBEAM,
                                None if self.tool != "v" => IDC_CROSS,
                                // Shipping: Select shows `move` over a layer it can drag.
                                None if self.hover_layer(x, y) => IDC_SIZEALL,
                                None => IDC_ARROW,
                            }
                        }
                        None => IDC_ARROW,
                    },
                    None => IDC_ARROW,
                };
                unsafe {
                    SetCursor(LoadCursorW(None, cursor).ok());
                }
                return Some(LRESULT(1));
            }
            WM_KEYDOWN => {
                self.dismiss_tip();
                let vk = VIRTUAL_KEY(wp.0 as u16);
                let (ctrl, shift) = (key_down(VK_CONTROL), key_down(VK_SHIFT));
                if (vk == VK_ESCAPE && self.cancel_row_drag()) || self.rename_key(vk, ctrl, shift) {
                    self.need = true;
                    return Some(LRESULT(0));
                }
                if self.menu_key(vk) {
                    self.need = true;
                    return Some(LRESULT(0));
                }
                // Shipping skips its editor shortcuts while an input,
                // textarea or select has focus: only Tab and the Ctrl zoom
                // keys pass.
                if self.field.is_some()
                    || matches!(self.focus, Some(Target::Prop(Prop::Font | Prop::Aspect)))
                {
                    let zoom = ctrl
                        && matches!(
                            vk,
                            VK_OEM_PLUS | VK_ADD | VK_OEM_MINUS | VK_SUBTRACT | VK_0 | VK_NUMPAD0
                        );
                    let save = ctrl && !shift && vk == VK_S;
                    if save {
                        self.end_field();
                    }
                    let consumed = !save && self.field.is_some() && self.field_key(vk, ctrl, shift);
                    if !consumed && !((vk == VK_TAB || zoom || save) && self.key(vk, ctrl, shift)) {
                        return None;
                    }
                    self.need = true;
                    return Some(LRESULT(0));
                }
                let consumed = self.inline.is_some() && self.text_key(vk, ctrl, shift);
                if !consumed && !self.key(vk, ctrl, shift) {
                    return None;
                }
                self.need = true;
            }
            // Alt chords arrive as system keys; Alt+F4, Alt+Space and the
            // rest stay with DefWindowProc.
            WM_SYSKEYDOWN => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                if self.rename.is_some() || !(self.reorder_key(vk) || self.menu_alt_key(vk)) {
                    return None;
                }
                self.need = true;
            }
            WM_CHAR if self.rename.is_some() => self.rename_char(wp.0 as u16),
            WM_IME_STARTCOMPOSITION if self.rename.is_some() => {
                if let Some(rect) = self.rename_ime_rect() {
                    crate::textfield::ime_position(self.hwnd, rect);
                }
            }
            WM_IME_COMPOSITION if self.rename.is_some() => self.rename_ime(lp.0 as u32),
            WM_IME_ENDCOMPOSITION if self.rename.is_some() => self.rename_ime_end(),
            WM_CHAR if self.field.is_some() => self.field_char(wp.0 as u16),
            WM_IME_STARTCOMPOSITION if self.field.is_some() => {
                if let Some(rect) = self.field_ime_rect() {
                    crate::textfield::ime_position(self.hwnd, rect);
                }
            }
            WM_IME_COMPOSITION if self.field.is_some() => self.field_ime(lp.0 as u32),
            WM_IME_ENDCOMPOSITION if self.field.is_some() => self.field_ime_end(),
            WM_CHAR if self.inline.is_some() => self.text_char(wp.0 as u16),
            WM_IME_STARTCOMPOSITION if self.inline.is_some() => {
                // The composition draws inline; no system composition window.
                if let Some(rect) = self.ime_rect() {
                    crate::textfield::ime_position(self.hwnd, rect);
                }
            }
            WM_IME_COMPOSITION if self.inline.is_some() => {
                self.ime_composition(self.hwnd, lp.0 as u32);
            }
            WM_IME_ENDCOMPOSITION if self.inline.is_some() => self.ime_end(),
            WM_GETMINMAXINFO => {
                let size = crate::host::window_size(self.hwnd, MIN_SIZE.0, MIN_SIZE.1);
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

    /// Move the zoom thumb to a client x.
    fn slide_to(&mut self, x: f32) {
        let slider = self.target_rect(Target::Slider);
        let s4 = self.t.n("s-4");
        let track = (slider.w - 2. * s4 - 12.).max(1.);
        let position = (x - slider.x - s4 - 6.) / track;
        self.set_slider(f64::from(position.clamp(0., 1.)));
    }
}

/// `Layout::buttons`: twelve fixed controls, the rail, and a spare.
const SLOTS: usize = 17 + RAIL_TOOLS.len() + 1;

/// Where each button's rect lives in `Layout::buttons`.
fn button_slot(target: Target) -> usize {
    match target {
        Target::Dismiss => 0,
        Target::Undo => 1,
        Target::Redo => 2,
        Target::Fit => 3,
        Target::ZoomOut => 4,
        Target::Slider => 5,
        Target::ZoomIn => 6,
        Target::Divider => 7,
        Target::Copy => 8,
        Target::SaveAsNew => 9,
        Target::Save => 10,
        Target::Trim => 11,
        // One slot per rail tool.
        Target::Tool(i) => 12 + i,
        Target::Background => 12 + RAIL_TOOLS.len(),
        Target::AddImages => 13 + RAIL_TOOLS.len(),
        Target::AddLayer => 14 + RAIL_TOOLS.len(),
        Target::ExportSettings => 15 + RAIL_TOOLS.len(),
        Target::Change => 16 + RAIL_TOOLS.len(),
        // Laid out from their own rects, never through `Layout::buttons`.
        Target::Shape(_)
        | Target::Layer(_)
        | Target::Eye(_)
        | Target::Lock(_)
        | Target::More(_)
        | Target::LayerAct(_)
        | Target::Compare(_)
        | Target::Expand
        | Target::Prop(_) => SLOTS - 1,
    }
}

/// A D2D bitmap of `pixels` inside `(x, y, w, h)`.
/// Patch published pixels into the UI's copy and return the rectangle that
/// changed (all of it when the image is new or resized).
fn patch(image: &mut Option<Image>, pixels: Pixels) -> PixelRect {
    if let (Some(image), Some(damage)) = (image.as_mut(), pixels.damage)
        && (image.width, image.height) == (pixels.width, pixels.height)
    {
        let (x, y, w, _) = damage;
        let row = w as usize * 4;
        for (r, from) in pixels.bgra.chunks_exact(row).enumerate() {
            let to = ((y as usize + r) * image.width as usize + x as usize) * 4;
            image.bgra[to..to + row].copy_from_slice(from);
        }
        return damage;
    }
    let full = (0, 0, pixels.width, pixels.height);
    *image = Some(Image {
        width: pixels.width,
        height: pixels.height,
        bgra: pixels.bgra,
    });
    full
}

/// The part of the overlay to redraw: the whole surface the first time;
/// only the brush ring's old and new boxes when nothing else changed (pass
/// 13); else everything drawn before and now. `(rest, ring)` bounds.
fn overlay_region(
    fresh: bool,
    rest_changed: bool,
    was: (Option<Rect>, Option<Rect>),
    now: (Option<Rect>, Option<Rect>),
    full: Rect,
) -> Option<Rect> {
    let either = |a: Option<Rect>, b: Option<Rect>| match (a, b) {
        (Some(a), Some(b)) => Some(cover(a, b)),
        (a, b) => a.or(b),
    };
    if fresh {
        Some(full)
    } else if !rest_changed && was.0 == now.0 {
        either(was.1, now.1)
    } else {
        either(either(was.0, was.1), either(now.0, now.1))
    }
}

/// The rectangle covering both.
fn cover(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
    let (x1, y1) = ((a.x + a.w).max(b.x + b.w), (a.y + a.h).max(b.y + b.h));
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// Packed opaque RGBA rows uploaded directly without CPU BGRA swizzling.
fn bitmap_opaque_rgba(
    dc: &ID2D1DeviceContext,
    rgba: &[u8],
    (w, h): (u32, u32),
) -> Result<ID2D1Bitmap1> {
    debug_assert_eq!(rgba.len(), w as usize * h as usize * 4);
    unsafe {
        dc.CreateBitmap(
            D2D_SIZE_U {
                width: w,
                height: h,
            },
            Some(rgba.as_ptr() as *const _),
            w * 4,
            &D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.,
                dpiY: 96.,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            },
        )
    }
}

/// Packed premultiplied BGRA rows as a bitmap.
fn bitmap(dc: &ID2D1DeviceContext, bgra: &[u8], (w, h): (u32, u32)) -> Result<ID2D1Bitmap1> {
    debug_assert_eq!(bgra.len(), w as usize * h as usize * 4);
    unsafe {
        dc.CreateBitmap(
            D2D_SIZE_U {
                width: w,
                height: h,
            },
            Some(bgra.as_ptr() as *const _),
            w * 4,
            &D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.,
                dpiY: 96.,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            },
        )
    }
}

/// `.screenshot-layer-preview`: 5 DIP squares, fixed to the well rather than
/// scaled with the image. Clip the rounded fill to each cell so the two colors
/// never overlap (hidden layers fade both colors by the same amount).
fn draw_thumb_well(dc: &ID2D1DeviceContext, t: &Tokens, well: D2D_RECT_F, fade: f32) -> Result<()> {
    let brush = gfx::checkerboard_brush(
        dc,
        well.left,
        well.top,
        5.,
        t.color_alpha("canvas-checker-a", fade),
        t.color_alpha("canvas-checker-b", fade),
    )?;
    let rounded = D2D1_ROUNDED_RECT {
        rect: well,
        radiusX: t.n("r-sm"),
        radiusY: t.n("r-sm"),
    };
    unsafe { dc.FillRoundedRectangle(&rounded, &brush) };
    Ok(())
}

/// `.screenshot-layer-preview img { object-fit: cover }`, clipped to the
/// well's rounded corners and faded with a hidden layer.
fn draw_thumb(
    dc: &ID2D1DeviceContext,
    thumb: &Thumb,
    well: D2D_RECT_F,
    radius: f32,
    cover: bool,
    opacity: f32,
) -> Result<()> {
    if thumb.width == 0 || thumb.height == 0 {
        return Ok(());
    }
    let bitmap = unsafe {
        dc.CreateBitmap(
            D2D_SIZE_U {
                width: thumb.width,
                height: thumb.height,
            },
            Some(thumb.bgra.as_ptr() as *const _),
            thumb.width * 4,
            &D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.,
                dpiY: 96.,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            },
        )?
    };
    let (ww, wh) = (well.right - well.left, well.bottom - well.top);
    let (tw, th) = (thumb.width as f32, thumb.height as f32);
    let (dw, dh) = if cover {
        let scale = (ww / tw).max(wh / th);
        (tw * scale, th * scale)
    } else {
        // The shared annotation canvas already contains its 3px inset.
        // Like the CSS canvas, fill the well; do not fit/pad it a second time.
        (ww, wh)
    };
    let x = well.left + (ww - dw) / 2.;
    let y = well.top + (wh - dh) / 2.;
    let factory = unsafe { dc.GetFactory()? };
    let clip = unsafe {
        factory.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT {
            rect: well,
            radiusX: radius,
            radiusY: radius,
        })?
    };
    let mut layer = D2D1_LAYER_PARAMETERS1 {
        contentBounds: well,
        geometricMask: std::mem::ManuallyDrop::new(Some(clip.cast()?)),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.,
        ..Default::default()
    };
    unsafe {
        dc.PushAxisAlignedClip(&well, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.PushLayer(&layer, None::<&ID2D1Layer>);
        dc.DrawBitmap(
            &bitmap,
            Some(&rect(x, y, x + dw, y + dh)),
            opacity,
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
            None,
            None,
        );
        dc.PopLayer();
        dc.PopAxisAlignedClip();
        // Release the mask reference the parameters own.
        std::mem::ManuallyDrop::drop(&mut layer.geometricMask);
    }
    Ok(())
}

/// A round-capped, round-joined polyline.
fn polyline(
    dc: &ID2D1DeviceContext,
    g: &Gfx,
    points: &[(f32, f32)],
    close: bool,
    color: D2D1_COLOR_F,
    width: f32,
) -> Result<()> {
    if points.len() < 2 {
        return Ok(());
    }
    let v = |(x, y): (f32, f32)| Vector2 { X: x, Y: y };
    let style = gfx::round_stroke_style(&g.factory)?;
    let brush = gfx::brush(dc, color)?;
    if points.len() == 2 && !close {
        unsafe { dc.DrawLine(v(points[0]), v(points[1]), &brush, width, &style) };
        return Ok(());
    }
    unsafe {
        let geometry = g.factory.CreatePathGeometry()?;
        let sink = geometry.Open()?;
        sink.BeginFigure(v(points[0]), D2D1_FIGURE_BEGIN_HOLLOW);
        let rest: Vec<Vector2> = points[1..].iter().map(|p| v(*p)).collect();
        sink.AddLines(&rest);
        sink.EndFigure(if close {
            D2D1_FIGURE_END_CLOSED
        } else {
            D2D1_FIGURE_END_OPEN
        });
        sink.Close()?;
        dc.DrawGeometry(&geometry, &brush, width, &style);
    }
    Ok(())
}

/// A `#rrggbb` document color (shipping's `#f7f7f5` when unreadable).
fn hex_color(value: &str) -> D2D1_COLOR_F {
    let hex = value.trim_start_matches('#');
    let channel = |i: usize| {
        hex.get(i..i + 2)
            .and_then(|v| u8::from_str_radix(v, 16).ok())
            .map_or(0.97, |v| f32::from(v) / 255.)
    };
    if hex.len() < 6 {
        return D2D1_COLOR_F {
            r: 0.969,
            g: 0.969,
            b: 0.961,
            a: 1.,
        };
    }
    let alpha = if hex.len() >= 8 { channel(6) } else { 1. };
    D2D1_COLOR_F {
        r: channel(0),
        g: channel(2),
        b: channel(4),
        a: alpha,
    }
}

/// Copy an encoded image. Without `dib`, the resident app's clipboard window
/// offers it and renders `PNG` and `CF_DIB` only when an app pastes, so a 4K
/// copy no longer holds a 33 MB DIB in this process until another app takes
/// the clipboard; with `dib` (no resident app), both go on the clipboard now.
pub(crate) fn copy(
    hwnd: HWND,
    png: Vec<u8>,
    dib: Option<Vec<u8>>,
) -> std::result::Result<(), String> {
    match dib {
        Some(dib) => set_clipboard(hwnd, &png, &dib).map_err(|e| e.message().to_string()),
        None => crate::live::copy_png_bytes(png),
    }
}

/// Put the image on the clipboard as `PNG` and `CF_DIB`.
fn set_clipboard(hwnd: HWND, png: &[u8], dib: &[u8]) -> Result<()> {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    const CF_DIB: u32 = 8;
    unsafe {
        OpenClipboard(Some(hwnd))?;
        let result = (|| {
            EmptyClipboard()?;
            let png_format = RegisterClipboardFormatW(w!("PNG"));
            for (format, bytes) in [(png_format, png), (CF_DIB, dib)] {
                let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
                let target = GlobalLock(memory) as *mut u8;
                if target.is_null() {
                    let _ = GlobalFree(Some(memory));
                    return Err(Error::from_thread());
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
                let _ = GlobalUnlock(memory);
                if let Err(error) = SetClipboardData(format, Some(HANDLE(memory.0))) {
                    let _ = GlobalFree(Some(memory));
                    return Err(error);
                }
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

fn find_entry(
    root: &std::path::Path,
    id: &str,
) -> std::result::Result<captures_history::HistoryEntry, String> {
    // Only this entry's metadata, not every History entry, on the UI thread.
    captures_history::load_entry(root, id, chrono::Utc::now())
        .ok()
        .flatten()
        .filter(|entry| !entry.kind.is_recording())
        .ok_or_else(|| format!("No screenshot {id} in Capture History"))
}

fn root_of(options: &Options) -> PathBuf {
    options
        .history_root
        .clone()
        .unwrap_or_else(captures_app::default_history_root)
}

/// Open the editor for a History screenshot, or bring its window forward.
pub fn open(options: &Options, artifact_id: &str) -> Result<()> {
    // A capture an editor already shows, opened or dragged in as a layer,
    // is "In editor": reveal that window, as macOS does.
    let existing = EDITORS.with(|e| {
        e.try_borrow().ok().and_then(|e| {
            let open = e.iter().filter(|x| !x.closing);
            let mut showing = open
                .clone()
                .filter(|x| x.present_ids().any(|id| id == artifact_id));
            open.clone()
                .find(|x| x.artifact_id == artifact_id)
                .or_else(|| showing.next())
                .map(|x| x.hwnd)
        })
    });
    if let Some(hwnd) = existing {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        return Ok(());
    }
    let root = root_of(options);
    let entry = find_entry(&root, artifact_id).map_err(|e| Error::new(E_FAIL, e))?;
    let settings = captures_settings::load(&options.settings_file).unwrap_or_default();
    let tokens = appearance::tokens(options.appearance.as_deref(), &settings);
    let g = Gfx::shared(&tokens)?;
    unsafe {
        let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?;
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            w!("CapturesEditor"),
            &HSTRING::from(captures_app::app_windows::SCREENSHOT_EDITOR_TITLE),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            SIZE.0 as i32,
            SIZE.1 as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let (w, h) = options
            .size
            .filter(|_| options.scene == crate::Scene::Editor)
            .map_or(SIZE, |(w, h)| (w as f32, h as f32));
        let (ww, wh) = crate::host::window_size(hwnd, w, h);
        crate::host::center(hwnd, ww, wh);
        let (jobs, inbox) = channel();
        let (results, outcomes) = channel();
        let previous = WORKERS.with(|w| {
            let mut w = w.borrow_mut();
            w.retain(|(_, worker)| !worker.is_finished());
            let (same, others): (Vec<_>, Vec<_>) = std::mem::take(&mut *w)
                .into_iter()
                .partition(|(id, _)| id == artifact_id);
            *w = others;
            same.into_iter().map(|(_, worker)| worker).collect()
        });
        let worker = spawn_worker(
            root,
            artifact_id.to_owned(),
            inbox,
            results,
            hwnd.0 as isize,
            previous,
        );
        WORKERS.with(|w| w.borrow_mut().push((artifact_id.to_owned(), worker)));
        let mode = entry.mode.unwrap_or(CaptureMode::Region);
        let mut editor = Editor::new(
            hwnd,
            g,
            tokens,
            options,
            artifact_id.to_owned(),
            &entry.created_at,
            mode,
            Some((jobs, outcomes)),
        );
        editor.scale = GetDpiForWindow(hwnd) as f32 / 96.;
        editor.reduced_motion = appearance::reduced_motion();
        let dcomp = editor.g.dcomp.clone().ok_or_else(Error::empty)?;
        editor._target = Some(dcomp.CreateTargetForHwnd(hwnd, true)?);
        editor.dcomp = Some(dcomp);
        // No IME until a label is open, like Chromium.
        crate::textfield::ime_enable(hwnd, false);
        editor.ime = false;
        appearance::title_bar(hwnd, &editor.t);
        if options.scene == crate::Scene::Editor {
            editor.start_tool(options);
        }
        editor.presence_told = editor.presence_digest();
        EDITORS.with(|e| e.borrow_mut().push(editor));
        crate::previews::sync_presence();
        import::register_drop(hwnd);
        crate::live::show_opened(hwnd);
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
            lpszClassName: w!("CapturesEditor"),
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
                        &crate::editor_uia::node(hwnd, crate::editor_uia::Id::Root),
                    );
                }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_DESTROY => {
                crate::occlusion::take(hwnd);
                let _ = UiaReturnRawElementProvider(hwnd, WPARAM(0), LPARAM(0), None);
                import::revoke_drop(hwnd);
                WORKERS.with(|w| {
                    if let Ok(mut w) = w.try_borrow_mut() {
                        w.retain(|(_, worker)| !worker.is_finished());
                    }
                });
                let closed = EDITORS.with(|e| {
                    let mut e = e.try_borrow_mut().ok()?;
                    let index = e.iter().position(|editor| editor.hwnd == hwnd)?;
                    Some(e.remove(index))
                });
                // Any other teardown still commits the label and writes the
                // draft; the worker finishes its queue after this window.
                if let Some(mut editor) = closed {
                    editor.queue_close();
                    crate::previews::sync_presence();
                }
                if !crate::host::exists()
                    && !crate::history::exists()
                    && !exists()
                    && !crate::recording::exists()
                    && !crate::setup::exists()
                    && !crate::feedback::exists()
                    && !crate::live::resident()
                {
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            WM_CLOSE => {
                // Commit an open composition with the editor released, so
                // its result string reaches the label before it is finished.
                if with_editor(hwnd, |e| e.composing()) == Some(true) {
                    crate::textfield::ime_complete(hwnd);
                }
                with_editor(hwnd, |e| e.request_close());
                return LRESULT(0);
            }
            WM_ENDSESSION if wp.0 != 0 => {
                if with_editor(hwnd, |e| e.composing()) == Some(true) {
                    crate::textfield::ime_complete(hwnd);
                }
                with_editor(hwnd, |e| e.flush_now());
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_IME_SETCONTEXT => {
                // Labels draw the composition inline.
                let lp = LPARAM(
                    lp.0 & !(windows::Win32::UI::Input::Ime::ISC_SHOWUICOMPOSITIONWINDOW as isize),
                );
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_PAINT => {
                let _ = windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xffff) as f32;
                with_editor(hwnd, |e| {
                    e.scale = dpi / 96.;
                    e.relayout = true;
                    for node in &mut e.nodes {
                        node.dirty = true;
                    }
                    e.need = true;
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
        let handled = with_editor(hwnd, |e| e.handle(msg, wp, lp));
        // The custom color picker runs its own loop: ask with the window
        // released. Shadow colors have their own Opacity, so no opacity track.
        if let Some(Some((field, seed, tokens))) = with_editor(hwnd, |e| {
            e.pick_color
                .take()
                .map(|f| (f, e.color_seed(f), e.t.clone()))
        }) {
            let alpha = field != Field::Shadow;
            let picked = crate::color_picker::pick(
                hwnd,
                &tokens,
                editor_chrome::colors::CUSTOM_COLOR,
                &seed,
                alpha,
                |hex| {
                    with_editor(hwnd, |e| e.set_color(field, hex));
                },
            );
            if let Err(error) = picked {
                eprintln!("color picker failed: {error}");
            }
        }
        // So is the Add images picker.
        if with_editor(hwnd, |e| std::mem::take(&mut e.pick_images)) == Some(true) {
            match crate::dialog::pick_images(hwnd, header::ADD_IMAGES) {
                Ok(paths) if !paths.is_empty() => {
                    with_editor(hwnd, |e| e.add_images(paths));
                }
                Ok(_) => {}
                Err(error) => {
                    let text = format!("Images could not be added: {}", error.message());
                    with_editor(hwnd, |e| e.set_notice(Some((text, true))));
                }
            }
        }
        // And Change…'s folder picker.
        if let Some(Some(current)) = with_editor(hwnd, |e| {
            std::mem::take(&mut e.pick_folder).then(|| e.save_location())
        }) {
            match crate::dialog::pick_folder(hwnd, "Choose save location", &current) {
                Ok(Some(folder)) => {
                    with_editor(hwnd, |e| e.set_save_directory(folder.into()));
                }
                Ok(None) => {}
                Err(error) => {
                    let text = format!("Couldn’t choose a folder: {}", error.message());
                    with_editor(hwnd, |e| e.set_notice(Some((text, true))));
                }
            }
        }
        // Destroyed outside `with_editor`, so `WM_DESTROY` can remove it.
        // Taken, not read: DestroyWindow sends messages back into this
        // wndproc (WM_UAHDESTROYWINDOW), which must not destroy again or the
        // editor's WM_DESTROY never runs and the process never quits. A late
        // flush outcome must not re-arm it either, so `closing` ends too.
        let ready = with_editor(hwnd, |e| {
            let ready = std::mem::take(&mut e.close_ready);
            if ready {
                e.closing = false;
            }
            ready
        });
        if ready == Some(true) {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        if let Some(Some(result)) = handled {
            return result;
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// `--screenshot --scene editor`: open the session on this thread and paint
/// one frame without a window.
pub fn render_offscreen(
    options: &Options,
    g: Gfx,
    tokens: Tokens,
    (w, h): (f32, f32),
) -> Result<Editor> {
    let root = root_of(options);
    let id = options.artifact.clone().unwrap_or_default();
    let fail = |e: String| Error::new(E_FAIL, e);
    let entry = find_entry(&root, &id).map_err(fail)?;
    let session = EditorSession::open_with_fonts(
        open_request(&root, &id),
        Some(captures_app::editor_fonts::bundled()),
    )
    .map_err(fail)?;
    let mut session = session;
    // `--select rotate`: an image layer placed in memory and selected, with
    // its grips and rotate handle (the fixture's background is locked).
    // `trim`: the same layer over a hidden background, with Trim edges
    // hovered. `expand`: the layer moved past the left and bottom edges,
    // with its Expand canvas action (`expand-armed`: hovered).
    let select = options.select.as_deref();
    let expanding = matches!(select, Some("expand" | "expand-armed"));
    let placed = (matches!(select, Some("rotate" | "trim")) || expanding)
        .then(|| {
            let image = RgbaImage::from_pixel(420, 240, image::Rgba([232, 96, 64, 255]));
            session.import_images([("rotate.png".to_owned(), image)], None, None)
        })
        .and_then(std::result::Result::ok);
    if let (true, Some(layer)) = (expanding, &placed) {
        let bounds = session.snapshot().document.elements[1]
            .painted_bounds()
            .map_err(fail)?;
        session
            .execute(Request::Layer {
                id: layer.clone(),
                edit: LayerEdit::Translate {
                    delta_x: -bounds.x - 100.,
                    delta_y: 60.,
                },
            })
            .map_err(fail)?;
    }
    if select == Some("trim") {
        let background = session.snapshot().document.elements[0].base().id.clone();
        session
            .execute(Request::Layer {
                id: background,
                edit: LayerEdit::Visibility { visible: false },
            })
            .map_err(fail)?;
    }
    // `--select text`: a label placed in memory and selected under Select,
    // with its quick format bar.
    let label = if select == Some("text") {
        let snapshot = session.snapshot();
        let create = captures_app::editor_session::TextCreate {
            point: Point {
                x: snapshot.document.width / 2.,
                y: snapshot.document.height / 2.,
            },
            text: "Quick format".into(),
            font_size: 32.,
            font_family: "sans".into(),
            color: snapshot.initial_annotation_style.color.clone(),
            style_preset: Some(text::NEW_TEXT_PRESET.into()),
            drop_shadow: None,
            drop_shadow_style: None,
        };
        session
            .execute(Request::CreateText { create })
            .map_err(fail)?;
        session
            .snapshot()
            .document
            .elements
            .last()
            .map(|e| e.base().id.clone())
    } else {
        None
    };
    // `--select arrow`: an arrow placed in memory and selected, with its
    // corner grips and starter dots (`arrow-bent`: bent by one curve dot);
    // `rect`: a rectangle with its eight grips. Pair with the shape's
    // `--tool` to show them under the tool that placed it.
    let shape = match select {
        Some(kind @ ("arrow" | "arrow-bent" | "rect")) => {
            let snapshot = session.snapshot();
            let (w, h) = (snapshot.document.width, snapshot.document.height);
            let start = Point {
                x: w * 0.25,
                y: h * 0.65,
            };
            let end = Point {
                x: w * 0.7,
                y: h * 0.3,
            };
            let mut style = snapshot.initial_annotation_style.clone();
            if kind != "rect" {
                style.stroke_width = snapshot.initial_arrow_stroke_width;
            }
            let request = if kind == "rect" {
                Request::CreateClosedShape {
                    create: ClosedShapeCreate {
                        shape: ClosedShapeKind::Rectangle,
                        start,
                        end,
                        style,
                        opacity: 100.,
                    },
                }
            } else {
                Request::CreateOpenShape {
                    create: OpenShapeCreate {
                        shape: OpenShapeKind::Arrow,
                        start,
                        end,
                        style,
                        opacity: 100.,
                    },
                }
            };
            session.execute(request).map_err(fail)?;
            let layer = session
                .snapshot()
                .document
                .elements
                .last()
                .map(|e| e.base().id.clone());
            if let (Some(layer), "arrow-bent") = (&layer, kind) {
                session
                    .execute(Request::Layer {
                        id: layer.clone(),
                        edit: LayerEdit::Curve {
                            edit: captures_app::editor_canvas::CurveEdit::Bend { bend: 0.35 },
                        },
                    })
                    .map_err(fail)?;
            }
            layer
        }
        _ => None,
    };
    let presented = present(&mut session, &id, &mut Published::default());
    let mode = entry.mode.unwrap_or(CaptureMode::Region);
    let mut editor = Editor::new(
        HWND::default(),
        g,
        tokens,
        options,
        id,
        &entry.created_at,
        mode,
        None,
    );
    editor.w = w;
    editor.h = h;
    editor.receive(Outcome::Presented(Box::new(presented)));
    if let Some(layer) = placed
        .filter(|_| select != Some("trim"))
        .or(label)
        .or(shape)
    {
        editor.set_selected(Some(layer));
    }
    // `--select export`: the Export settings panel open, with the
    // estimate a window would get from its worker.
    // `export-custom` and `export-maximum` also pick that size or mode.
    if let Some(select) = options
        .select
        .as_deref()
        .filter(|s| s.starts_with("export"))
    {
        editor.export.open = true;
        match select {
            "export-custom" => editor.apply_export_choice(export::Ex::Size, 3),
            "export-maximum" => editor.apply_export_choice(export::Ex::Quality, 2),
            "export-compress" | "export-compare-hidden" => {
                editor.apply_export_choice(export::Ex::Quality, 1)
            }
            _ => {}
        }
    }
    if options.select.as_deref() == Some("export-compare-hidden") {
        editor.compare.dismissed = true;
    }
    editor.export.estimating = false;
    editor.export.estimate_dirty = false;
    let (estimate, after) = compare::estimate_arc(
        &session.pixels(),
        editor.options,
        editor_export::original_size_bytes(&root, &editor.artifact_id),
        editor.compare_visible(),
    );
    editor.export.compare_sent = editor.compare_visible();
    editor.receive_estimate(estimate, after);
    editor.start_tool(options);
    // `--tool b --select erase|restore`: the Eraser in that brush mode.
    let brush = match select {
        Some("erase") => Some(captures_app::editor_image_background::BrushMode::Erase),
        Some("restore") => Some(captures_app::editor_image_background::BrushMode::Restore),
        _ => None,
    };
    if let Some(mode) = brush {
        editor.eraser.mode = props::EraserMode::Brush(mode);
        editor.props_changed();
    }
    editor.layout(w, h)?;
    // `--select drop`: files dragged in with the default guide;
    // `drop-stack`: the pointer over the middle of the image.
    match options.select.as_deref() {
        // The Save quality list, with its descriptions.
        Some("export-menu") => {
            editor.place();
            editor.open_menu(menu::MenuKind::Export(export::Ex::Quality), Some(1));
        }
        // Tooltips at rest: Undo's, the first rail tool's label, the bottom
        // layer's drag handle, the save row's folder and (with Export
        // settings open) the size estimate.
        Some(tip @ ("tip-undo" | "tip-rail" | "tip-grip" | "tip-save" | "export-tip")) => {
            editor.place();
            editor.settle_tip(match tip {
                "tip-undo" => tips::Tip::Control(Target::Undo),
                "tip-rail" => tips::Tip::Rail(0),
                "tip-grip" => tips::Tip::Grip(0),
                "tip-save" => tips::Tip::Location,
                _ => tips::Tip::Estimate,
            });
        }
        // The bottom layer's ⋯ card.
        Some("layer-menu") => {
            editor.place();
            editor.toggle_layer_card(0);
        }
        Some("trim") => {
            editor.hover = Some(Target::Trim);
            editor.refresh(false);
        }
        // Zoomed out so the overflow and the action fit in the well.
        Some("expand") => editor.zoom_by(0.7),
        Some("expand-armed") => {
            editor.zoom_by(0.7);
            editor.prepare()?;
            editor.hover = Some(Target::Expand);
            editor.refresh(false);
        }
        Some("drop") => editor.drag_enter(None),
        Some("drop-stack") => {
            let w = editor.l.well;
            editor.drag_enter(Some((w.x + w.w / 2., w.y + w.h / 2.)));
        }
        _ => {}
    }
    if let Some([x, y, width, height]) = options.crop {
        editor.select_tool("c");
        editor.set_crop(Some(DocRect {
            x,
            y,
            width,
            height,
        }));
    }
    editor.prepare()?;
    Ok(editor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use captures_app::editor_image_background::BrushMode;
    use image::Rgba;

    #[test]
    fn large_damage_converts_to_premultiplied_bgra_across_threads() {
        // Over the 4 MiB threshold, so it splits into row bands, offset from
        // the origin so each band must find its own source rows.
        let image = RgbaImage::from_fn(1100, 1000, |x, y| {
            Rgba([x as u8, y as u8, (x ^ y) as u8, (x * 7 + y * 3) as u8])
        });
        let (x, y, w, h) = (3, 5, 1090, 990);
        let got = convert(&image, (x, y, w, h));
        assert_eq!(got.len(), (w * h * 4) as usize);
        for (i, px) in got.chunks_exact(4).enumerate() {
            let (px_x, px_y) = (x + i as u32 % w, y + i as u32 / w);
            let [r, g, b, a] = image.get_pixel(px_x, px_y).0;
            let pm = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
            assert_eq!(px, [pm(b), pm(g), pm(r), a], "pixel ({px_x}, {px_y})");
        }
    }

    #[test]
    fn footer_keeps_status_and_actions_readable_across_the_compact_breakpoint() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-footer-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut editor = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            MIN_SIZE,
        )
        .unwrap();
        let source = data.join("source.png");
        RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255]))
            .save(&source)
            .unwrap();
        for (width, has_source) in [860., 1040., 1041., 1280.]
            .into_iter()
            .flat_map(|width| [false, true].map(|has_source| (width, has_source)))
        {
            editor.target.as_mut().unwrap().source = has_source.then(|| ExportSource {
                artifact_id: editor.artifact_id.clone(),
                path: source.clone(),
            });
            assert_eq!(editor.exists(Target::SaveAsNew), has_source);
            for notice in [
                None,
                Some(("Image copied.".into(), false)),
                Some((
                    "Unable to save this image. Choose another folder and try again.".into(),
                    true,
                )),
            ] {
                editor.w = width;
                editor.set_notice(notice);
                editor.prepare().unwrap();
                let hint = editor.l.hint;
                let copy = editor.target_rect(Target::Copy);
                let save = editor.target_rect(Target::Save);
                assert!(copy.x + copy.w <= save.x, "{width}: Copy overlaps Save");
                if has_source {
                    let toggle = editor.target_rect(Target::SaveAsNew);
                    assert!(copy.x + copy.w <= toggle.x, "{width}: Copy overlaps toggle");
                    assert!(toggle.x + toggle.w <= save.x);
                }
                assert!(editor.l.filename.x + editor.l.filename.w <= copy.x);
                assert!(
                    editor.l.filename.w >= 230.,
                    "filename lost its minimum width"
                );
                assert!(hint.w >= 120., "{width}: status collapsed to {}", hint.w);
                assert!(hint.y >= copy.y + copy.h || hint.x >= copy.x + copy.w);
                assert!(hint.x >= 0. && hint.x + hint.w <= width);
                assert!(hint.y >= editor.l.bar.y && hint.y + hint.h <= editor.h);
                let notice = editor.l.notice_line;
                let hint_line = editor.l.hint_line;
                assert!(notice.y + notice.h <= hint_line.y);
                assert!(hint_line.y + hint_line.h <= hint.y + hint.h);
                let hint_height = if editor.notice_text().is_some_and(|(_, error)| error)
                    || editor.hint_text().is_empty()
                {
                    0.
                } else {
                    editor
                        .g
                        .text(&editor.t, Style::Note, &editor.hint_text(), hint.w)
                        .unwrap()
                        .height
                };
                let text_height = hint_height
                    + editor.notice_text().map_or(0., |(text, _)| {
                        editor
                            .g
                            .text(&editor.t, Style::Note, &text, hint.w)
                            .unwrap()
                            .height
                    });
                assert!(
                    text_height <= hint.h,
                    "{width}, source={has_source}, notice={:?}: {text_height} exceeds {}, width={}",
                    editor.notice_text(),
                    hint.h,
                    hint.w
                );
            }
        }
        drop(editor);
        std::fs::remove_dir_all(data).unwrap();
        unsafe { CoUninitialize() };
    }

    /// Windows Chromium keeps pointer highlight separate from the provisional
    /// keyboard value, and applies the document change only when closing.
    #[test]
    fn html_selects_commit_keyboard_choices_but_not_hover_on_dismissal() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-select-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        assert_eq!(
            e.handle(WM_SYSCOMMAND, WPARAM((SC_KEYMENU | 3) as usize), LPARAM(0)),
            Some(LRESULT(0)),
            "lone Alt must not enter the system menu loop"
        );
        assert_eq!(
            e.handle(WM_SYSCOMMAND, WPARAM(SC_KEYMENU as usize), LPARAM(32)),
            None,
            "Alt+Space still belongs to Windows"
        );
        assert_eq!(
            e.handle(WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0)),
            None
        );
        let key = |e: &mut Editor, vk: VIRTUAL_KEY| {
            e.handle(WM_KEYDOWN, WPARAM(vk.0 as usize), LPARAM(0));
        };
        let hover = |e: &mut Editor, index| {
            let r = e.menu_item_rect(index);
            let (x, y) = ((r.x + r.w / 2.) as u32, (r.y + r.h / 2.) as u32);
            e.handle(WM_MOUSEMOVE, WPARAM(0), LPARAM((x | (y << 16)) as isize));
        };
        e.select_tool("c");
        e.prepare().unwrap();
        e.set_focus(Some(Target::Prop(Prop::Aspect)), true);
        e.set_menu(MenuKind::Aspect, true);
        assert!(e.menu_open(MenuKind::Aspect));
        hover(&mut e, 2);
        assert_eq!(e.menu_displayed(MenuKind::Aspect), Some(0));
        key(&mut e, VK_ESCAPE);
        assert_eq!(e.crop_aspect, 0, "hover-only Escape keeps Free");

        e.set_menu(MenuKind::Aspect, true);
        key(&mut e, VK_DOWN);
        key(&mut e, VK_DOWN);
        assert_eq!(e.menu_displayed(MenuKind::Aspect), Some(2));
        assert_eq!(e.crop_aspect, 0, "open navigation does not change the crop");
        hover(&mut e, 3);
        key(&mut e, VK_ESCAPE);
        assert_eq!(e.crop_aspect, 2, "Escape keeps keyboard, not later hover");

        e.set_menu(MenuKind::Aspect, true);
        hover(&mut e, 3);
        key(&mut e, VK_TAB);
        assert_eq!(e.crop_aspect, 3, "Tab accepts even a hover-only choice");
        assert_eq!(e.focus, Some(Target::Prop(Prop::Aspect)));
        assert!(!e.menu_open(MenuKind::Aspect));
        e.set_menu(MenuKind::Aspect, true);
        key(&mut e, VK_HOME);
        key(&mut e, VK_UP);
        assert_eq!(e.menu_displayed(MenuKind::Aspect), Some(0), "no wrapping");
        e.set_focus(Some(Target::Fit), true);
        assert_eq!(e.crop_aspect, 0, "outside focus commits keyboard choice");
        drop(e);
        std::fs::remove_dir_all(data).unwrap();
        unsafe { CoUninitialize() };
    }

    /// Shipping's editor shortcuts that act on the selection or the crop:
    /// arrows nudge (Shift ×10, one undo key, adding up while busy),
    /// Ctrl+D duplicates and selects the copy, Enter applies a staged crop
    /// unless another control has focus.
    #[test]
    fn layer_shortcuts_reach_the_session() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-keys-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let (jobs, inbox) = channel();
        e.jobs = jobs;
        let sent = |inbox: &Receiver<Job>| -> Vec<Request> {
            inbox
                .try_iter()
                .filter_map(|job| match job {
                    Job::Apply(request) => Some(request),
                    _ => None,
                })
                .collect()
        };
        let id = e.layer(0).unwrap().id.clone();
        e.set_selected(Some(id.clone()));

        // The locked background doesn't move.
        e.key(VK_RIGHT, false, false);
        assert!(sent(&inbox).is_empty());
        e.presented.as_mut().unwrap().layers[0].locked = false;
        e.key(VK_RIGHT, false, false);
        let nudge = |requests: &[Request]| match requests {
            [Request::Live { key, request }] => match request.as_ref() {
                Request::Layer {
                    edit: LayerEdit::Translate { delta_x, delta_y },
                    ..
                } => (key.clone(), *delta_x, *delta_y),
                other => panic!("not a nudge: {other:?}"),
            },
            other => panic!("expected one live edit, got {other:?}"),
        };
        assert_eq!(nudge(&sent(&inbox)), (format!("nudge:{id}"), 1., 0.));
        // Busy: Shift+Up then Left wait as one queued nudge.
        e.key(VK_UP, false, true);
        e.key(VK_LEFT, false, false);
        assert!(sent(&inbox).is_empty());
        // An edit in flight greys nothing; only a Save disables the bar.
        assert!(e.busy && e.enabled(Target::Change) && e.enabled(Target::Prop(Prop::Filename)));
        let queued = e.pending.take().into_iter().collect::<Vec<_>>();
        assert_eq!(nudge(&queued), (format!("nudge:{id}"), -1., -10.));
        e.busy = false;

        // Ctrl+D duplicates and selects the copy once the session has it.
        e.select_tool("p");
        e.key(VK_D, true, false);
        let requests = sent(&inbox);
        let [
            Request::Layer {
                id: from,
                edit: LayerEdit::Duplicate { new_id },
            },
        ] = requests.as_slice()
        else {
            panic!("expected a duplicate, got {requests:?}");
        };
        assert_eq!(from, &id);
        assert_eq!(e.select_after.as_ref(), Some(new_id));
        assert_eq!(e.tool, "v");
        e.busy = false;

        // Enter applies a staged crop, but not while Save has focus.
        e.select_tool("c");
        let rect = DocRect {
            x: 10.,
            y: 20.,
            width: 300.,
            height: 200.,
        };
        e.set_crop(Some(rect));
        e.set_focus(Some(Target::Save), true);
        e.key(VK_RETURN, false, false);
        assert!(
            !sent(&inbox)
                .iter()
                .any(|r| matches!(r, Request::Crop { .. })),
            "a focused button keeps Enter"
        );
        e.busy = false;
        e.set_focus(None, false);
        e.key(VK_RETURN, false, false);
        let requests = sent(&inbox);
        assert!(
            matches!(requests.as_slice(), [Request::Crop { rect: r }] if *r == rect),
            "{requests:?}"
        );
        assert_eq!((e.tool, e.crop), ("v", None));
        e.busy = false;

        // The ⋯ card: the locked lone background can't move, merge or be
        // deleted, but can be duplicated, faded and flattened.
        e.presented.as_mut().unwrap().layers[0].locked = true;
        e.activate(Target::More(0));
        assert_eq!(e.card_row(), Some(0));
        for (act, on) in [
            (Act::Front, false),
            (Act::MergeDown, false),
            (Act::MergeVisible, false),
            (Act::Delete, false),
            (Act::Duplicate, true),
        ] {
            assert_eq!(e.enabled(Target::LayerAct(act)), on, "{act:?}");
        }
        e.set_range(Range::LayerOpacity, 40., true);
        let requests = sent(&inbox);
        let [Request::Live { key, request }] = requests.as_slice() else {
            panic!("expected a live opacity edit, got {requests:?}");
        };
        assert_eq!(key, &format!("{id}:layer-opacity"));
        assert!(matches!(
            request.as_ref(),
            Request::Layer { edit: LayerEdit::Opacity { opacity }, .. } if *opacity == 40.
        ));
        e.busy = false;
        e.range_drag = None;
        e.activate(Target::LayerAct(Act::Duplicate));
        let requests = sent(&inbox);
        assert!(
            matches!(requests.as_slice(), [Request::Layer { id: from, edit: LayerEdit::Duplicate { .. } }] if *from == id),
            "{requests:?}"
        );
        assert_eq!(e.card_row(), None, "an action closes the card");
        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }

    /// Dropped, pasted and picked files go through the worker as one
    /// import; the editor selects the new layer under Select, and rejects
    /// files the decoders can't read without asking the worker. A capture
    /// dragged in from History or a mini preview stays "In editor" through
    /// its layer; any other file names no capture.
    #[test]
    fn imported_files_become_the_selected_layer() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-import-{}", std::process::id()));
        let root = data.join("history");
        let capture = captures_app::persist_screenshot(
            &root,
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let png = data.join("drop.png");
        RgbaImage::from_pixel(120, 80, Rgba([200, 30, 30, 255]))
            .save(&png)
            .unwrap();
        let dragged = captures_app::persist_screenshot(
            &root,
            &RgbaImage::from_pixel(90, 60, Rgba([30, 200, 30, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let drag = crate::drag::prepare(&root, &dragged.entry.id).unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id.clone(),
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let (jobs, inbox) = channel();
        let (results, outcomes) = channel();
        let opened = capture.entry.id.clone();
        let worker = spawn_worker(root, capture.entry.id, inbox, results, 0, Vec::new());
        e.jobs = jobs;
        e.select_tool("p");

        e.add_images(vec![data.join("notes.txt")]);
        assert_eq!(
            e.notice_text(),
            Some((captures_app::editor_session::DROP_UNSUPPORTED.into(), true))
        );
        e.add_images(vec![png, drag.path]);
        assert!(e.busy);
        // The worker's first reply is the opened session; the mini preview's
        // thumbnail frames arrive between replies from their own thread.
        let mut replies = outcomes
            .iter()
            .filter(|outcome| !matches!(outcome, Outcome::Thumbnail(_)));
        let _opened = replies.next().unwrap();
        let outcome = replies.next().unwrap();
        assert!(matches!(outcome, Outcome::Imported(..)));
        let before = e.presence_digest();
        e.receive(outcome);
        // The dragged capture's card is told it is "In editor" now.
        assert_ne!(e.presence_digest(), before);
        assert_eq!(e.layer_count(), 3);
        let top = e.layer(0).unwrap();
        assert!(top.is_image && !top.locked);
        assert_eq!(e.selected.as_deref(), Some(top.id.as_str()));
        assert_eq!(e.tool, "v");
        let mut shown: Vec<String> = e.present_ids().map(str::to_owned).collect();
        shown.sort();
        let mut expected = vec![opened, dragged.entry.id];
        expected.sort();
        assert_eq!(shown, expected);
        drop(e);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }

    /// Pass 15: a staged crop dims the whole canvas, so its overlay bounds
    /// stay the same while the rectangle changes; it must still redraw.
    #[test]
    fn overlay_redraws_content_that_changes_inside_the_same_bounds() {
        let canvas = Some(Rect::new(10., 10., 640., 360.));
        let full = Rect::new(0., 0., 800., 600.);
        let crop_moved = overlay_region(false, true, (canvas, None), (canvas, None), full);
        assert_eq!(crop_moved, canvas);
        // Only the ring moved: just its two boxes.
        let (a, b) = (
            Rect::new(100., 100., 40., 40.),
            Rect::new(120., 100., 40., 40.),
        );
        let ring = overlay_region(false, false, (canvas, Some(a)), (canvas, Some(b)), full);
        assert_eq!(ring, Some(cover(a, b)));
        assert_eq!(
            overlay_region(false, false, (canvas, None), (canvas, None), full),
            None
        );
        assert_eq!(
            overlay_region(true, false, (None, None), (None, None), full),
            Some(full)
        );
    }

    /// Hardware pass 14: after two Erase strokes and two undos a row at the
    /// edge of stroke 1's damage stayed on screen. Drive the worker's
    /// `publish` and the UI's `patch` exactly as the editor does and check the
    /// UI's copy against the session after every step.
    #[test]
    fn ui_pixels_follow_brush_previews_commits_and_undos() {
        let data = std::env::temp_dir().join(format!("captures-win-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let root = data.join("history");
        let source = RgbaImage::from_fn(640, 360, |x, y| {
            Rgba([(x * 3 % 256) as u8, (y * 5 % 256) as u8, 90, 255])
        });
        let capture =
            captures_app::persist_screenshot(&root, &source, CaptureMode::Region).unwrap();
        let mut session = EditorSession::open_with_fonts(
            open_request(&root, &capture.entry.id),
            Some(captures_app::editor_fonts::bundled()),
        )
        .unwrap();
        let mut published = Published::default();
        let mut ui: Option<Image> = None;
        let check = |session: &EditorSession, ui: &Option<Image>, step: &str| {
            let want = convert(&session.pixels(), (0, 0, 640, 360));
            let have = &ui.as_ref().unwrap().bgra;
            if let Some(i) = (0..want.len()).find(|&i| want[i] != have[i]) {
                let px = i / 4;
                panic!(
                    "{step}: UI pixel ({}, {}) is {:?}, session has {:?}",
                    px % 640,
                    px / 640,
                    &have[px * 4..px * 4 + 4],
                    &want[px * 4..px * 4 + 4]
                );
            }
        };
        let show = |pixels: Option<Pixels>, ui: &mut Option<Image>| {
            if let Some(pixels) = pixels {
                patch(ui, pixels);
            }
        };
        show(publish(session.pixels(), None, &mut published), &mut ui);
        check(&session, &ui, "open");
        let strokes: [Vec<Point>; 2] = [
            (0..40)
                .map(|i| Point {
                    x: 150. + f64::from(i) * 9.,
                    y: 120. + f64::from(i % 5) * 3.,
                })
                .collect(),
            (0..40)
                .map(|i| Point {
                    x: 160. + f64::from(i) * 9.,
                    y: 150. + f64::from(i % 7) * 2.5,
                })
                .collect(),
        ];
        let brush = |points: &[Point]| Request::PaintImageBackground {
            points: points.to_vec(),
            size: 28.,
            softness: 18.,
            mode: BrushMode::Erase,
        };
        for (s, stroke) in strokes.iter().enumerate() {
            for n in 1..=stroke.len() {
                let frame = session
                    .preview_drawing_with_geometry(brush(&stroke[..n]))
                    .unwrap();
                show(
                    publish(frame.pixels.clone(), frame.damage, &mut published),
                    &mut ui,
                );
                let want = convert(&frame.pixels, (0, 0, 640, 360));
                assert!(
                    want == ui.as_ref().unwrap().bgra,
                    "stroke {s} preview {n} differs from the UI"
                );
            }
            session.execute(brush(stroke)).unwrap();
            show(publish(session.pixels(), None, &mut published), &mut ui);
            check(&session, &ui, &format!("stroke {s} committed"));
        }
        for u in 1..=2 {
            session.execute(Request::Undo).unwrap();
            show(publish(session.pixels(), None, &mut published), &mut ui);
            check(&session, &ui, &format!("undo {u}"));
        }
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn export_settings_choose_size_quality_format_and_filename() {
        use captures_app::editor_session::ExportSize;
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-export-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let size = Target::Prop(Prop::Export(Ex::Size));
        assert!(!e.exists(size) && !e.focusable().contains(&size));
        e.activate(Target::ExportSettings);
        e.layout(1280., 840.).unwrap();
        assert!(e.exists(size) && e.focusable().contains(&size));
        assert!(
            e.l.panel.y + e.l.panel.h < e.l.export_settings.y,
            "panel above the save row"
        );
        // Custom starts from the document and the lock keeps its aspect.
        e.open_menu(menu::MenuKind::Export(Ex::Size), None);
        e.choose_menu(3);
        assert_eq!(
            e.options.size,
            ExportSize::Custom {
                width: 640,
                height: 360
            }
        );
        e.set_field_value(Prop::Number(Num::OutputWidth), "320");
        assert_eq!(
            e.options.size,
            ExportSize::Custom {
                width: 320,
                height: 180
            }
        );
        e.toggle_lock();
        e.set_field_value(Prop::Number(Num::OutputHeight), "100");
        assert_eq!(
            e.options.size,
            ExportSize::Custom {
                width: 320,
                height: 100
            }
        );
        // Maximum file size: switching the unit keeps the byte limit.
        e.apply_export_choice(Ex::Quality, 2);
        assert_eq!(e.options.max_size_bytes, Some(10_485_760));
        e.apply_export_choice(Ex::Unit, 0);
        assert_eq!(e.field_text(Prop::Number(Num::MaxSize)), "10240");
        assert_eq!(e.options.max_size_bytes, Some(10_485_760));
        e.nudge(Num::MaxSize, true);
        assert_eq!(e.options.max_size_bytes, Some(10_486_784));
        // Format and filename.
        e.open_menu(menu::MenuKind::Export(Ex::Format), None);
        e.choose_menu(1);
        assert_eq!(e.export_view().unwrap().suffix, ".jpg");
        e.set_field_value(Prop::Filename, "renamed shot");
        assert_eq!(e.filename(), "renamed shot");
        assert!(
            e.export_view()
                .unwrap()
                .plan
                .unwrap()
                .path()
                .ends_with("renamed shot.jpg")
        );
        // Closing the panel moves focus off its controls.
        e.set_focus(Some(size), true);
        e.activate(Target::ExportSettings);
        assert_eq!(e.focus, Some(Target::ExportSettings));
        let _ = std::fs::remove_dir_all(&data);
    }
    /// Shipping's rotate handle: a drag a quarter turn round the layer's
    /// centre commits `LayerEdit::Rotate` by π/2; a locked layer has none.
    #[test]
    fn rotate_handle_turns_the_selected_layer() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-rotate-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
                "--select".into(),
                "rotate".into(),
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let (jobs, inbox) = channel();
        e.jobs = jobs;
        let id = e.selected.clone().expect("the placed layer");
        let grip = e.rotate_grip().expect("a rotate handle");
        let outline = e.selection_outline().unwrap();
        let centre = Point {
            x: (outline[0].x + outline[2].x) / 2.,
            y: (outline[0].y + outline[2].y) / 2.,
        };
        let radius = (grip.handle.x - centre.x).hypot(grip.handle.y - centre.y);
        let client = |e: &Editor, p: Point| {
            let (x, y) = e.to_well(p).unwrap();
            let (x, y) = (
                ((x + e.l.well.x) * e.scale).round() as u32,
                ((y + e.l.well.y) * e.scale).round() as u32,
            );
            LPARAM((x | (y << 16)) as isize)
        };
        let press = client(&e, grip.handle);
        e.handle(WM_LBUTTONDOWN, WPARAM(0), press);
        assert!(matches!(e.gesture, Some(Gesture::Rotate { .. })));
        // The handle sits above the centre; right of it is a quarter turn.
        let quarter = client(
            &e,
            Point {
                x: centre.x + radius,
                y: centre.y,
            },
        );
        e.handle(WM_MOUSEMOVE, WPARAM(0), quarter);
        // The worker's preview of the turned layer, then release.
        let turned = outline.map(|p| Point {
            x: centre.x - (p.y - centre.y),
            y: centre.y + (p.x - centre.x),
        });
        e.receive(Outcome::Preview(Ok((
            None,
            BTreeMap::from([(id.clone(), turned)]),
            Vec::new(),
        ))));
        assert_eq!(e.selection_outline(), Some(turned));
        e.handle(WM_LBUTTONUP, WPARAM(0), quarter);
        // Until the commit lands, the released outline stays (without grips)
        // instead of snapping back to the old angle.
        assert!(e.gesture.is_none());
        assert_eq!(e.selection_outline(), Some(turned));
        assert!(e.rotate_grip().is_none() && e.grips().is_empty());
        let rotations: Vec<f64> = inbox
            .try_iter()
            .filter_map(|job| match job {
                Job::Apply(Request::Layer {
                    id: layer,
                    edit: LayerEdit::Rotate { radians },
                }) if layer == id => Some(radians),
                _ => None,
            })
            .collect();
        assert_eq!(rotations.len(), 1, "{rotations:?}");
        assert!(
            (rotations[0] - std::f64::consts::FRAC_PI_2).abs() < 0.02,
            "{rotations:?}"
        );
        // A failed commit shows the layer as it still is.
        e.receive(Outcome::Failed("rotate failed".into()));
        assert_eq!(e.selection_outline(), Some(outline));
        assert!(e.rotate_grip().is_some());
        // The locked background shows none.
        let background = e.layer(1).unwrap().id.clone();
        e.set_selected(Some(background));
        assert!(e.rotate_grip().is_none());
        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }
    /// The shape a shape tool just placed keeps its grips: an arrow's
    /// corners and curve dots under the Arrow tool (a starter dot dragged
    /// off the chord commits `CurveEdit::Move`), and a rectangle's eight
    /// grips under the Rectangle tool, whose body press moves it.
    #[test]
    fn shape_tools_keep_grips_and_curve_dots() {
        use captures_app::editor_canvas::CurveEdit;
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-curve-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let open = |select: &str, tool: &str| {
            let profile = data.to_string_lossy().into_owned();
            let args = [
                "test",
                "--profile",
                &profile,
                "--scene",
                "editor",
                "--artifact",
                &capture.entry.id,
                "--select",
                select,
                "--tool",
                tool,
            ];
            let options = crate::parse(args.into_iter().map(str::to_owned)).unwrap();
            let tokens = crate::appearance::tokens(Some("light"), &Default::default());
            render_offscreen(
                &options,
                Gfx::new(&tokens, false).unwrap(),
                tokens,
                (1280., 840.),
            )
            .unwrap()
        };
        let client = |e: &Editor, p: Point| {
            let (x, y) = e.to_well(p).unwrap();
            let (x, y) = (
                ((x + e.l.well.x) * e.scale).round() as u32,
                ((y + e.l.well.y) * e.scale).round() as u32,
            );
            LPARAM((x | (y << 16)) as isize)
        };

        let mut e = open("arrow", "a");
        let (jobs, inbox) = channel();
        e.jobs = jobs;
        assert_eq!(e.tool, "a");
        let id = e.selected.clone().expect("the placed arrow");
        // Corner grips only: a line's edges belong to its dots.
        assert_eq!(e.grips().len(), 4);
        let Some(captures_app::editor::Element::Shape(arrow)) = e
            .presented
            .as_ref()
            .and_then(|p| p.document.elements.iter().find(|el| el.base().id == id))
            .cloned()
        else {
            panic!("an arrow");
        };
        let middle = captures_app::editor_canvas::starter_controls(&arrow)[1];
        assert!(matches!(
            e.curve_hit(middle),
            Some((_, CurveHandle::StarterControl { index: 1 }))
        ));
        e.handle(WM_LBUTTONDOWN, WPARAM(0), client(&e, middle));
        assert!(matches!(e.gesture, Some(Gesture::Curve { .. })));
        let bent = Point {
            x: middle.x + 20.,
            y: middle.y + 60.,
        };
        e.handle(WM_MOUSEMOVE, WPARAM(0), client(&e, bent));
        e.handle(WM_LBUTTONUP, WPARAM(0), client(&e, bent));
        assert!(e.gesture.is_none());
        let moves: Vec<_> = inbox
            .try_iter()
            .filter_map(|job| match job {
                Job::Apply(Request::Layer {
                    id: layer,
                    edit:
                        LayerEdit::Curve {
                            edit: CurveEdit::Move { handle, .. },
                        },
                }) if layer == id => Some(handle),
                _ => None,
            })
            .collect();
        assert_eq!(moves, [CurveHandle::StarterControl { index: 1 }]);
        drop(e);

        let mut e = open("rect", "rectangle");
        let (jobs, _inbox) = channel();
        e.jobs = jobs;
        assert_eq!(e.tool, "rectangle");
        assert_eq!(e.grips().len(), 8);
        let outline = e.selection_outline().unwrap();
        let centre = Point {
            x: (outline[0].x + outline[2].x) / 2.,
            y: (outline[0].y + outline[2].y) / 2.,
        };
        e.handle(WM_LBUTTONDOWN, WPARAM(0), client(&e, centre));
        assert!(matches!(e.gesture, Some(Gesture::Move { .. })));
        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }
    /// Shipping's Trim edges preview: shown only while the enabled button is
    /// hovered or focused, outlining the visible layer it keeps.
    #[test]
    fn trim_preview_follows_hover_and_focus() {
        use captures_app::editor_canvas::CanvasEdge;
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-trim-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
                "--select".into(),
                "trim".into(),
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let (jobs, inbox) = channel();
        e.jobs = jobs;
        let move_to = |e: &mut Editor, x: f32, y: f32| {
            let (x, y) = ((x * e.scale) as u32, (y * e.scale) as u32);
            e.handle(WM_MOUSEMOVE, WPARAM(0), LPARAM((x | (y << 16)) as isize));
        };
        move_to(&mut e, 4., 300.);
        assert!(e.trim_hint().is_none() && !e.trim_shown);
        let trim = e.l.trim;
        move_to(&mut e, trim.x + trim.w / 2., trim.y + trim.h / 2.);
        // The 420 × 240 layer is the only visible content on 640 × 360.
        let preview = e.trim_hint().expect("hovered Trim previews").clone();
        assert!(e.trim_shown);
        assert_eq!((preview.keep.width, preview.keep.height), (420., 240.));
        for (edge, margin) in [
            (CanvasEdge::Top, preview.margins.top),
            (CanvasEdge::Right, preview.margins.right),
            (CanvasEdge::Bottom, preview.margins.bottom),
            (CanvasEdge::Left, preview.margins.left),
        ] {
            assert_eq!(preview.edges.contains(&edge), margin > 0., "{edge:?}");
        }
        move_to(&mut e, 4., 300.);
        assert!(e.trim_hint().is_none() && !e.trim_shown);
        e.set_focus(Some(Target::Trim), true);
        assert!(e.trim_hint().is_some());
        e.activate(Target::Trim);
        assert!(
            inbox
                .try_iter()
                .any(|job| matches!(job, Job::Apply(Request::TrimCanvas)))
        );
        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }
    /// Shipping `title` tooltips wait the hover delay, switch at once while
    /// one shows and hide on a press until the pointer leaves; the rail's
    /// label shows at once on hover and on keyboard focus.
    #[test]
    fn tooltips_wait_switch_dismiss_and_label_the_rail() {
        use tips::Tip;
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-tips-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let at = |e: &Editor, target: Target| {
            let r = e.target_rect(target);
            let (x, y) = (r.x + r.w / 2., r.y + r.h / 2.);
            LPARAM((((x * e.scale) as u32) | (((y * e.scale) as u32) << 16)) as isize)
        };
        let shown = |e: &Editor| (e.tips.shown, e.nodes[e.tip_node].opacity);
        let fit = at(&e, Target::Fit);
        e.handle(WM_MOUSEMOVE, WPARAM(0), fit);
        assert_eq!(shown(&e), (None, 0.), "waits the hover delay");
        e.handle(WM_TIMER, WPARAM(tips::TIP_TIMER), LPARAM(0));
        assert_eq!(shown(&e), (Some(Tip::Control(Target::Fit)), 1.));
        assert_eq!(
            e.tip_text(Tip::Control(Target::Fit)).as_deref(),
            Some(header::FIT_TOOLTIP)
        );
        let zoom_in = at(&e, Target::ZoomIn);
        e.handle(WM_MOUSEMOVE, WPARAM(0), zoom_in);
        assert_eq!(shown(&e).0, Some(Tip::Control(Target::ZoomIn)));
        assert_eq!(
            e.tip_text(Tip::Control(Target::ZoomIn)).as_deref(),
            Some("Zoom in (Command/Ctrl++)")
        );
        e.handle(WM_LBUTTONDOWN, WPARAM(0), zoom_in);
        e.handle(WM_LBUTTONUP, WPARAM(0), zoom_in);
        e.handle(WM_MOUSEMOVE, WPARAM(0), zoom_in);
        e.handle(WM_TIMER, WPARAM(tips::TIP_TIMER), LPARAM(0));
        assert_eq!(
            shown(&e),
            (None, 0.),
            "a press hides it until the pointer leaves"
        );
        let rail = at(&e, Target::Tool(1));
        e.handle(WM_MOUSEMOVE, WPARAM(0), rail);
        assert_eq!(
            shown(&e),
            (Some(Tip::Rail(1)), 1.),
            "the rail label shows at once"
        );
        e.handle(WM_MOUSELEAVE, WPARAM(0), LPARAM(0));
        assert_eq!(shown(&e), (None, 0.));
        e.set_focus(Some(Target::Tool(2)), true);
        assert_eq!(
            shown(&e).0,
            Some(Tip::Rail(2)),
            "focus-visible shows the label"
        );
        e.set_focus(Some(Target::Fit), true);
        assert_eq!(shown(&e).0, None);
        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }

    /// Shipping's Eraser section: the help paragraphs around Wand's controls,
    /// and Erase and Restore's brush preview above Size, which takes no focus.
    #[test]
    fn eraser_rows_show_help_and_the_brush_preview() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-brush-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
                "--tool".into(),
                "b".into(),
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let rows = e.prop_rows_shown();
        assert_eq!(rows.first(), Some(&Row::Note(Note::Intro)));
        assert_eq!(rows.last(), Some(&Row::Note(Note::Hint)));
        assert!(!rows.contains(&Row::BrushPreview));
        let order = e.prop_order();
        e.activate(Target::Prop(Prop::Mode(1)));
        e.prepare().unwrap();
        let rows = e.prop_rows_shown();
        let preview = rows.iter().position(|r| *r == Row::BrushPreview).unwrap();
        assert_eq!(rows[preview + 1], Row::Range(Range::BrushSize));
        assert!(e.row_client_rect(Row::BrushPreview).h >= 88.);
        assert_eq!(
            e.note_text(Note::Hint),
            captures_app::editor_chrome::eraser::ERASE_HINT
        );
        // The preview is not a control: the order only swaps Wand's controls.
        assert_eq!(e.prop_order().len(), order.len());
        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }
    /// Shipping's Expand canvas action: shown beside the selected layer
    /// while it hangs past the canvas, armed by hover, and one layer edit.
    #[test]
    fn expand_canvas_action_follows_the_hanging_selection() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-expand-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
                "--select".into(),
                "expand".into(),
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let (jobs, inbox) = channel();
        e.jobs = jobs;
        let id = e.selected.clone().expect("the placed layer");
        assert!(e.exists(Target::Expand) && e.focusable().contains(&Target::Expand));
        // Past the left edge by 100 and the bottom by 60: the action sits
        // below the canvas, centred on the wider bottom gap.
        let (_, preview) = e.expand_target().unwrap();
        assert_eq!(preview.edges.len(), 2);
        let action = e.target_rect(Target::Expand);
        let canvas = e.image_rect().unwrap();
        assert!(f64::from(action.y) > canvas.y + canvas.height - 1. + f64::from(e.l.well.y));
        assert!(!e.expand_armed());
        let (x, y) = (
            ((action.x + action.w / 2.) * e.scale) as u32,
            ((action.y + action.h / 2.) * e.scale) as u32,
        );
        let at = LPARAM((x | (y << 16)) as isize);
        e.handle(WM_MOUSEMOVE, WPARAM(0), at);
        assert_eq!(e.hover, Some(Target::Expand));
        e.prepare().unwrap();
        assert!(e.expand_armed() && e.expand_shown.as_ref().is_some_and(|(_, armed)| *armed));
        // A click on it is the action's, not a canvas gesture.
        e.handle(WM_LBUTTONDOWN, WPARAM(0), at);
        assert!(e.gesture.is_none());
        e.handle(WM_LBUTTONUP, WPARAM(0), at);
        assert!(inbox.try_iter().any(|job| matches!(
            job,
            Job::Apply(Request::Layer { id: layer, edit: LayerEdit::ExpandCanvas }) if layer == id
        )));
        // The background fits the canvas: no action.
        let background = e.layer(1).unwrap().id.clone();
        e.set_selected(Some(background));
        e.prepare().unwrap();
        assert!(!e.exists(Target::Expand) && e.expand_shown.is_none());
        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }

    /// The quick format bar floats over a selected label under Select,
    /// takes presses from the canvas under it, edits through the
    /// inspector's path and hides under other tools.
    #[test]
    fn quick_format_bar_edits_the_selected_label() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-quick-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
                "--select".into(),
                "text".into(),
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let (jobs, inbox) = channel();
        e.jobs = jobs;
        let id = e.selected.clone().expect("the placed label");
        let font = Target::Prop(Prop::Quick(Quick::Font));
        assert!(e.exists(font) && e.focusable().contains(&font));
        // Inside the viewport, above the label's selection box.
        let card = e.quick_client_rect().unwrap();
        let well = e.l.well;
        assert!(card.x >= well.x && card.x + card.w <= well.x + well.w);
        assert!(card.y >= well.y && card.y + card.h <= well.y + well.h);
        let top = e
            .selection_outline()
            .unwrap()
            .iter()
            .filter_map(|p| e.to_well(*p))
            .fold(f32::MAX, |top, (_, y)| top.min(y));
        assert!(card.y + card.h <= well.y + top);
        let click = |e: &mut Editor, target: Target| {
            let r = e.target_rect(target);
            let (x, y) = (
                ((r.x + r.w / 2.) * e.scale) as u32,
                ((r.y + r.h / 2.) * e.scale) as u32,
            );
            let at = LPARAM((x | (y << 16)) as isize);
            assert_eq!(e.hit(r.x + r.w / 2., r.y + r.h / 2.), Some(target));
            e.handle(WM_LBUTTONDOWN, WPARAM(0), at);
            assert!(e.gesture.is_none(), "{target:?} started a canvas gesture");
            e.handle(WM_LBUTTONUP, WPARAM(0), at);
        };
        // Bold toggles through the session as the inspector's label edit
        // (new labels start bold, so this turns it off).
        let bold = e.selected_text().unwrap().bold;
        click(&mut e, Target::Prop(Prop::Quick(Quick::Format(0))));
        assert_eq!(e.selected_text().unwrap().bold, !bold);
        assert_eq!(e.format_on(0), !bold);
        assert!(inbox.try_iter().any(|job| matches!(
            job,
            Job::Apply(Request::EditText { id: layer, patch })
                if layer == id && patch.bold == Some(!bold)
        )));
        // Larger steps the size ladder: 32 to 36.
        click(&mut e, Target::Prop(Prop::Quick(Quick::Larger)));
        assert_eq!(e.selected_text().unwrap().font_size, 36.);
        assert_eq!(e.number_value(Num::TextSize), 36.);
        // The gaps between controls still keep presses off the canvas.
        assert_eq!(e.hit(card.x + 1., card.y + 1.), None);
        assert!(e.quick_contains(card.x + 1., card.y + 1.));
        // Another tool hides it.
        e.select_tool("a");
        e.prepare().unwrap();
        assert!(!e.exists(font) && e.quick_client_rect().is_none());
        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }

    /// Committing a label switches to Select with it selected, ready to
    /// drag; ending it by choosing another tool keeps that tool.
    #[test]
    fn committed_text_switches_to_select_with_the_label_selected() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-commit-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let artifact = capture.entry.id.clone();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        // A session of its own stands in for the worker.
        let mut session = EditorSession::open_with_fonts(
            open_request(&root_of(&options), &artifact),
            Some(captures_app::editor_fonts::bundled()),
        )
        .unwrap();
        let mut published = Published::default();
        let (jobs, inbox) = channel();
        e.jobs = jobs;
        let mut pump = |e: &mut Editor| {
            while let Ok(job) = inbox.try_recv() {
                if let Job::Apply(request) = job {
                    session.execute(request).unwrap();
                    let presented = present(&mut session, &artifact, &mut published);
                    e.receive(Outcome::Presented(Box::new(presented)));
                }
            }
        };
        let (w, h) = e.document_size().unwrap();
        e.select_tool("t");
        e.begin_text(Point {
            x: w / 2.,
            y: h / 2.,
        });
        pump(&mut e);
        assert!(e.text_active());
        for unit in "Hi".encode_utf16() {
            e.text_char(unit);
        }
        pump(&mut e);
        e.finish_text();
        pump(&mut e);
        assert!(!e.text_active());
        assert_eq!(e.tool, "v");
        assert_eq!(e.selected_text().map(|t| t.text.as_str()), Some("Hi"));
        e.prepare().unwrap();
        assert!(e.quick_client_rect().is_some());
        // Choosing another tool to end a label keeps that tool.
        e.select_tool("t");
        e.begin_text(Point {
            x: w / 4.,
            y: h / 4.,
        });
        pump(&mut e);
        e.text_char(u16::from(b'A'));
        e.select_tool("a");
        pump(&mut e);
        assert!(!e.text_active());
        assert_eq!(e.tool, "a");
        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }
    /// Shipping `CompressionPreview` over the canvas: shown while Compress
    /// or Maximum is chosen with Export settings open, its After side from
    /// the estimate's own encode; Hide keeps it away until the quality mode
    /// changes or Show before / after brings it back.
    #[test]
    fn compression_comparison_follows_quality_and_hide() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data = std::env::temp_dir().join(format!("captures-compare-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("light"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let (jobs, inbox) = channel();
        e.jobs = jobs;
        let estimates = |inbox: &Receiver<Job>| -> Vec<bool> {
            inbox
                .try_iter()
                .filter_map(|job| match job {
                    Job::Estimate { compare, .. } => Some(compare),
                    _ => None,
                })
                .collect()
        };
        let hide = Target::Compare(ComparePart::Hide);
        let range = Target::Compare(ComparePart::Range);
        let show = Target::Prop(Prop::Export(Ex::Compare));

        // Preserve never compares; Compress with the panel closed neither.
        e.activate(Target::ExportSettings);
        assert!(!e.compare_visible());
        e.apply_export_choice(Ex::Quality, 1);
        assert!(e.compare_visible() && e.exists(hide) && !e.exists(range));
        assert_eq!(estimates(&inbox), [true], "one encode serves both");
        let (estimate, after) = compare::estimate(
            &RgbaImage::from_pixel(64, 36, Rgba([20, 50, 80, 255])),
            e.options,
            None,
            true,
        );
        assert!(estimate.unwrap().baseline_bytes.is_some());
        e.receive_estimate(
            Ok(editor_export::ExportEstimate {
                bytes: 10,
                baseline_bytes: Some(40),
            }),
            after,
        );
        assert!(e.exists(range) && e.enabled(range));
        // A drawing tool keeps the canvas: only the handle moves the split.
        e.select_tool("p");
        assert!(!e.enabled(range) && e.enabled(Target::Compare(ComparePart::Handle)));
        e.select_tool("v");
        e.set_focus(Some(range), true);
        e.key(VK_END, false, false);
        assert_eq!(
            e.compare_split(),
            captures_app::compression_compare::MAX_SPLIT
        );

        // Hide, then Show before / after in the panel.
        e.activate(hide);
        e.prepare().unwrap();
        assert!(!e.compare_visible() && e.exists(show));
        assert!(e.export_props().contains(&Prop::Export(Ex::Compare)));
        e.activate(show);
        e.prepare().unwrap();
        assert!(e.compare_visible() && !e.exists(show));
        assert_eq!(estimates(&inbox), [true], "shown again, it asks anew");

        // A new quality mode brings a hidden comparison back.
        e.activate(hide);
        e.export.estimating = false;
        e.apply_export_choice(Ex::Quality, 2);
        assert!(e.compare_visible());
        e.apply_export_choice(Ex::Quality, 0);
        e.prepare().unwrap();
        assert!(!e.compare_visible() && !e.exists(show));
        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }

    /// Arrow starts at 14 px while shapes/lines/pen keep 8 px, and editing one
    /// tool's default stroke width does not overwrite the other's.
    #[test]
    fn arrow_defaults_to_fourteen_pixels_independently_of_shapes() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data =
            std::env::temp_dir().join(format!("captures-arrow-width-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("dark"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();

        e.select_tool("rectangle");
        assert_eq!(e.values().unwrap().width, 8.);
        let rect_req = e.drawing_request(&Gesture::Shape {
            tool: "rectangle",
            start: Point { x: 10., y: 10. },
            end: Point { x: 100., y: 80. },
        });
        assert!(matches!(
            rect_req,
            Some(Request::CreateClosedShape { create }) if create.style.stroke_width == 8.
        ));

        e.select_tool("a");
        assert_eq!(
            e.values().unwrap().width,
            captures_app::editor::DEFAULT_ARROW_STROKE_WIDTH
        );
        let arrow_req = e.drawing_request(&Gesture::Shape {
            tool: "a",
            start: Point { x: 10., y: 10. },
            end: Point { x: 120., y: 80. },
        });
        assert!(matches!(
            arrow_req,
            Some(Request::CreateOpenShape { create })
                if create.style.stroke_width == captures_app::editor::DEFAULT_ARROW_STROKE_WIDTH
        ));

        // Adjusting Arrow's stroke width leaves shapes at 8 px, and vice versa.
        e.apply(props::Change::Range(props::Range::Width, 20.));
        assert_eq!(e.values().unwrap().width, 20.);
        e.select_tool("rectangle");
        assert_eq!(e.values().unwrap().width, 8.);
        e.apply(props::Change::Range(props::Range::Width, 5.));
        assert_eq!(e.values().unwrap().width, 5.);
        e.select_tool("a");
        assert_eq!(e.values().unwrap().width, 20.);

        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }

    /// Selecting a grouped shape dirties both base and hover layers on the rail
    /// and flyout and suppresses hover opacity while the active tool or shape
    /// is hovered, preventing stale misaligned icons from showing over it.
    #[test]
    fn active_shapes_rail_and_flyout_suppress_stale_hover_layer() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data =
            std::env::temp_dir().join(format!("captures-shapes-hover-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("dark"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();
        let shapes_target = Target::Tool(shapes_index());
        let ellipse_index = SHAPE_TOOLS
            .iter()
            .position(|s| s.key == "ellipse")
            .expect("ellipse");
        let ellipse_target = Target::Shape(ellipse_index);
        let rect_target = Target::Shape(0);

        // Hover Shapes while inactive: its hover layer lights up.
        e.hover = Some(shapes_target);
        e.refresh(false);
        assert_eq!(e.nodes[e.layered(shapes_target).lit].opacity, 1.);

        // Clear dirty flags as a commit would, then choose Ellipse.
        for node in &mut e.nodes {
            node.dirty = false;
        }
        e.select_tool("ellipse");
        assert!(e.nodes[e.layered(shapes_target).base].dirty);
        assert!(e.nodes[e.layered(shapes_target).lit].dirty);
        assert!(e.nodes[e.layered(ellipse_target).base].dirty);
        assert!(e.nodes[e.layered(ellipse_target).lit].dirty);
        assert_eq!(
            e.nodes[e.layered(shapes_target).lit].opacity,
            0.,
            "hovering the active Shapes rail button must not light its hover layer"
        );

        // Open the flyout and hover the already-selected Ellipse vs unselected Rectangle.
        e.set_flyout(true);
        e.hover = Some(ellipse_target);
        e.refresh(false);
        assert_eq!(
            e.nodes[e.layered(ellipse_target).lit].opacity,
            0.,
            "hovering the active flyout shape must not light its hover layer"
        );
        e.hover = Some(rect_target);
        e.refresh(false);
        assert_eq!(
            e.nodes[e.layered(rect_target).lit].opacity,
            1.,
            "hovering an unselected flyout shape still highlights it"
        );

        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }

    /// The overlay dirty-region bounds must cover every visual element painted
    /// by `draw_overlay` (expand hint blooms/ghost, trim hint, rotate handle,
    /// curve control dots, and drop guide + toast shadow) so moving or
    /// dismissing them never clips or leaves trails on the DirectComposition
    /// surface.
    #[test]
    fn overlay_bounds_cover_expand_trim_rotate_and_curve_handles() {
        use windows::Win32::System::Com::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let data =
            std::env::temp_dir().join(format!("captures-overlay-bounds-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let options = crate::parse(
            [
                "test".into(),
                "--profile".into(),
                data.to_string_lossy().into_owned(),
                "--scene".into(),
                "editor".into(),
                "--artifact".into(),
                capture.entry.id,
            ]
            .into_iter(),
        )
        .unwrap();
        let tokens = crate::appearance::tokens(Some("dark"), &Default::default());
        let mut e = render_offscreen(
            &options,
            Gfx::new(&tokens, false).unwrap(),
            tokens,
            (1280., 840.),
        )
        .unwrap();

        let contains = |outer: Rect, inner: Rect| -> bool {
            outer.x <= inner.x + 0.5
                && outer.y <= inner.y + 0.5
                && outer.x + outer.w >= inner.x + inner.w - 0.5
                && outer.y + outer.h >= inner.y + inner.h - 0.5
        };

        // 1. Add a rectangle and verify overlay_rest covers its rotate grip.
        let mut session = EditorSession::open_with_fonts(
            open_request(&data.join("history"), &e.artifact_id),
            Some(captures_app::editor_fonts::bundled()),
        )
        .unwrap();
        session
            .execute(Request::CreateClosedShape {
                create: ClosedShapeCreate {
                    shape: ClosedShapeKind::Rectangle,
                    start: Point { x: 400., y: 120. },
                    end: Point { x: 600., y: 220. },
                    style: ElementStyle::default(),
                    opacity: 100.,
                },
            })
            .unwrap();
        let mut published = Published::default();
        e.receive(Outcome::Presented(Box::new(present(
            &mut session,
            &e.artifact_id,
            &mut published,
        ))));
        let rect_id = e.selected.clone().expect("new shape selected");
        let rest = e.overlay_rest().expect("selection overlay bounds");
        let grip = e.rotate_grip().expect("rotate grip");
        let (hx, hy) = e.to_well(grip.handle).expect("handle in well");
        assert!(
            contains(rest, Rect::new(hx - 10., hy - 10., 20., 20.)),
            "overlay_rest {rest:?} must cover rotate handle at ({hx}, {hy})"
        );

        // 2. Drag the rectangle past the right canvas edge -> live_expand's
        //    overflow tint must be inside overlay_rest; the grown canvas
        //    glows on its own layer, without particles while dragging.
        e.gesture = Some(Gesture::Move {
            id: rect_id.clone(),
            start: Point { x: 500., y: 170. },
            end: Point { x: 620., y: 170. },
        });
        let expand = e.expand_hint_bounds().expect("live expand bounds");
        let rest = e.overlay_rest().expect("live drag overlay bounds");
        assert!(
            contains(rest, expand),
            "overlay_rest {rest:?} must cover live expand hint {expand:?}"
        );
        let (glow, particles) = e.expand_glow().expect("live glow");
        assert!(
            glow.edges
                .contains(&captures_app::editor_canvas::CanvasEdge::Right)
                && !particles
        );
        e.gesture = None;

        // 3. Add a curved arrow with a far-out control point -> overlay_rest
        //    must cover its curve handles.
        session
            .execute(Request::CreateOpenShape {
                create: OpenShapeCreate {
                    shape: OpenShapeKind::Arrow,
                    start: Point { x: 100., y: 180. },
                    end: Point { x: 300., y: 180. },
                    style: ElementStyle::default(),
                    opacity: 100.,
                },
            })
            .unwrap();
        let arrow_id = session
            .snapshot()
            .document
            .elements
            .last()
            .unwrap()
            .base()
            .id
            .clone();
        session
            .execute(Request::Layer {
                id: arrow_id.clone(),
                edit: LayerEdit::Curve {
                    edit: captures_app::editor_canvas::CurveEdit::Move {
                        handle: CurveHandle::StarterControl { index: 1 },
                        point: Point { x: 200., y: 40. },
                    },
                },
            })
            .unwrap();
        e.receive(Outcome::Presented(Box::new(present(
            &mut session,
            &e.artifact_id,
            &mut published,
        ))));
        let curve = e.curve_handles_bounds().expect("curve handle bounds");
        let rest = e.overlay_rest().expect("arrow overlay bounds");
        assert!(
            contains(rest, curve),
            "overlay_rest {rest:?} must cover curve handles {curve:?}"
        );

        // 4. Dragging a file over the editor -> drop_bounds includes toast
        //    shadow bleed and edge glow inside overlay_rest.
        e.drag_enter(Some((e.l.well.x + 10., e.l.well.y + e.l.well.h / 2.)));
        let drop_box = e.drop_bounds().expect("drop bounds");
        let rest = e.overlay_rest().expect("drop overlay bounds");
        assert!(
            contains(rest, drop_box),
            "overlay_rest {rest:?} must cover drop guide and toast {drop_box:?}"
        );

        drop(e);
        let _ = std::fs::remove_dir_all(data);
        unsafe { CoUninitialize() };
    }

    /// `publish` must honor `PreviewDamage` across consecutive frames even
    /// after `Arc::try_unwrap` drops the previous frame's strong count to 0.
    #[test]
    fn publish_uses_incremental_damage_after_arc_try_unwrap() {
        let data =
            std::env::temp_dir().join(format!("captures-publish-damage-{}", std::process::id()));
        let capture = captures_app::persist_screenshot(
            &data.join("history"),
            &RgbaImage::from_pixel(640, 360, Rgba([20, 50, 80, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let mut session = EditorSession::open_with_fonts(
            open_request(&data.join("history"), &capture.entry.id),
            Some(captures_app::editor_fonts::bundled()),
        )
        .unwrap();
        session
            .execute(Request::CreateClosedShape {
                create: ClosedShapeCreate {
                    shape: ClosedShapeKind::Rectangle,
                    start: Point { x: 40., y: 40. },
                    end: Point { x: 140., y: 100. },
                    style: ElementStyle::default(),
                    opacity: 100.,
                },
            })
            .unwrap();
        let shape_id = session.snapshot().document.elements[1].base().id.clone();

        let mut published = Published::default();
        let mut ui: Option<Image> = None;
        if let Some(pixels) = publish(session.pixels(), None, &mut published) {
            patch(&mut ui, pixels);
        }

        for step in 1..=4 {
            let req = Request::Layer {
                id: shape_id.clone(),
                edit: LayerEdit::DragMove {
                    delta_x: f64::from(step * 25),
                    delta_y: f64::from(step * 10),
                    display_scale: 1.,
                },
            };
            let frame = session.preview_drawing_with_geometry(req).unwrap();
            let want = convert(&frame.pixels, (0, 0, 640, 360));
            let update = publish(frame.pixels, frame.damage, &mut published)
                .expect("moved shape must publish pixels");
            let damage = update
                .damage
                .expect("incremental drag move must publish partial damage");
            assert!(
                damage.2 < 640 && damage.3 < 360,
                "step {step} damage {damage:?} should stay local"
            );
            patch(&mut ui, update);
            assert_eq!(ui.as_ref().unwrap().bgra, want, "step {step} patched image");
        }

        let _ = std::fs::remove_dir_all(data);
    }
}
