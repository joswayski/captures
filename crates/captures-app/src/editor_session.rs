//! Worker-owned screenshot editing. Hosts serialize calls on one worker and
//! deliver immutable snapshots/pixel buffers to their UI. No window, clipboard,
//! network, or installed-app data is accessed here.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use captures_history::{ArtifactKind, HistoryEntry, editor_draft};
pub use captures_image::text::PlatformFonts;
use captures_image::text::TextRenderer;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::{
    editor::{
        AlignmentGuide, AnnotationStylePatch, ClosedShapeCreate, Document, DocumentHistory,
        DropShadowStyle, DropShadowStylePatch, Element, ElementBase, ElementStyle,
        FreehandPathCreate, ImageElement, LayerEdit, MoveDrag, OpenShapeCreate, OptionalNullable,
        Point, Rect, ResizeDrag, ResizeHandle, TextBounds, TextElement, image_bounds,
    },
    editor_image_background::{BrushMode, paint_stroke, paint_stroke_from},
    editor_render::{
        MAX_RENDER_DIMENSION, MAX_RENDER_PIXELS, drop_shadow_padding, measured_text_bounds,
        prepare_text_edit,
    },
};

const ASSET_PREFIX: &str = "draft-asset:";
const MAX_METADATA_BYTES: u64 = 8 * 1024 * 1024;

/// Shipping `SCREENSHOT_EDITOR_DRAFT_SAVE_MS`: the draft autosaves this long
/// after the latest edit.
pub const DRAFT_AUTOSAVE_MS: u64 = 700;

/// Shipping's debounced draft autosave, for hosts to drive from their event
/// loop. Every accepted edit restarts the timer; when it elapses the host
/// sends [`Request::AutosaveDraft`] on the session worker. Closing the editor
/// flushes a pending save at once instead of asking, as shipping does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DraftAutosave {
    due: Option<Instant>,
}

impl DraftAutosave {
    pub const DELAY: Duration = Duration::from_millis(DRAFT_AUTOSAVE_MS);

    /// An accepted edit left changes that are not in the draft yet.
    pub fn edited(&mut self, now: Instant) {
        self.due = Some(now + Self::DELAY);
    }

    /// Forget a pending save (the draft was discarded or already written).
    pub fn cancel(&mut self) {
        self.due = None;
    }

    /// When the pending save is due, for scheduling a wake-up.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.due
    }

    /// True once when the pending save is due; the host sends `SaveDraft`.
    /// A host that cannot save yet (another edit in flight, inline text
    /// open) simply asks again later.
    pub fn take_due(&mut self, now: Instant) -> bool {
        if self.due.is_some_and(|due| now >= due) {
            self.due = None;
            return true;
        }
        false
    }

    /// Closing: true when the draft must be written before the session is
    /// freed, because a save is pending or changes are still unsaved.
    pub fn take_flush(&mut self, unsaved_changes: bool) -> bool {
        self.due.take().is_some() || unsaved_changes
    }
}

pub use captures_image::{ExportFormat, ExportOptions, ExportQuality, ExportSize, PngOptions};

#[derive(Debug, Deserialize)]
pub struct OpenRequest {
    pub history_root: PathBuf,
    pub drafts_root: PathBuf,
    pub artifact_id: String,
    /// Adopted saved copy; the original artifact continues to own the draft.
    #[serde(default)]
    pub source_artifact_id: Option<String>,
}

/// One decoded image supplied by a native host. Hosts own file picking and
/// decoding; pixels never cross the JSON command boundary.
pub struct ImportImage {
    pub pixels: RgbaImage,
    pub name: String,
    /// Shipping falls back to the front-most visible image when this layer is
    /// missing, hidden, or not an image.
    pub selected_id: Option<String>,
    /// A document-space drag sample. Without one, shipping places the image
    /// below the selected/front-most visible image (or the canvas).
    pub point: Option<Point>,
}

/// Text placed with either the caller's explicit family or a shared named style.
/// Native hosts own composition/cancellation and submit accepted content, never
/// font bytes or an entire replacement document.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextCreate {
    pub point: Point,
    pub text: String,
    pub font_size: f64,
    pub font_family: String,
    pub color: String,
    #[serde(default)]
    pub style_preset: Option<String>,
    /// Shipping places new text with the drawing defaults' shadow toggle and
    /// any customized shadow (`createPlacedTextElement`).
    #[serde(default)]
    pub drop_shadow: Option<bool>,
    #[serde(default)]
    pub drop_shadow_style: Option<crate::editor::DropShadowStyle>,
}

/// The text layer edited by a transient inline-input transaction.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TextInputTarget {
    Existing { id: String },
    New { create: TextCreate },
}

/// Text property edits. Omitted fields preserve authored/unknown data;
/// a null background removes the plate. Paint-only changes do not refit text.
#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextPatch {
    pub text: Option<String>,
    pub font_size: Option<f64>,
    pub font_family: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub align: Option<String>,
    pub color: Option<String>,
    #[serde(default)]
    pub background: OptionalNullable<String>,
    pub rounded_background: Option<bool>,
    pub drop_shadow: Option<bool>,
    pub drop_shadow_style: Option<DropShadowStylePatch>,
    pub outlined: Option<bool>,
}

impl TextPatch {
    fn apply(self, element: &mut TextElement) -> Result<bool, String> {
        if self
            .font_size
            .is_some_and(|size| !(8. ..=512.).contains(&size))
        {
            return Err("Text property size must be between 8 and 512.".into());
        }
        let refit = self.text.is_some()
            || self.font_size.is_some()
            || self.font_family.is_some()
            || self.bold.is_some()
            || self.italic.is_some();
        if let Some(text) = self.text {
            element.text = text;
        }
        if let Some(size) = self.font_size {
            element.font_size = size;
        }
        if let Some(family) = self.font_family {
            if family != "rounded" {
                element.rounded_background = false;
            }
            element.font_family = family;
        }
        if let Some(bold) = self.bold {
            element.bold = bold;
        }
        if let Some(italic) = self.italic {
            element.italic = italic;
        }
        if let Some(align) = self.align {
            element.align = align;
        }
        if let Some(color) = self.color {
            element.color = color;
        }
        match self.background {
            OptionalNullable::Missing => {}
            OptionalNullable::Null => element.background = None,
            OptionalNullable::Value(color) => element.background = Some(color),
        }
        if let Some(rounded) = self.rounded_background {
            element.rounded_background = rounded;
        }
        if self.drop_shadow.is_some() || self.drop_shadow_style.is_some() {
            let mut style = crate::editor_text::shadow_style(element, element.font_size);
            AnnotationStylePatch {
                drop_shadow: self.drop_shadow,
                drop_shadow_style: self.drop_shadow_style,
                ..Default::default()
            }
            .apply(&mut style, false)?;
            element.drop_shadow = style.drop_shadow;
            element.drop_shadow_style = style.drop_shadow_style;
        }
        if let Some(outlined) = self.outlined {
            element.outlined = outlined;
        }
        Ok(refit)
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum Request {
    Snapshot,
    Crop {
        rect: Rect,
    },
    ResizeCanvas {
        width: f64,
        height: f64,
    },
    TrimCanvas,
    SetBackground {
        color: Option<String>,
    },
    RemoveImageBackground {
        point: Point,
        tolerance: f64,
        contiguous: bool,
    },
    PaintImageBackground {
        points: Vec<Point>,
        size: f64,
        softness: f64,
        mode: BrushMode,
    },
    CreateClosedShape {
        #[serde(flatten)]
        create: ClosedShapeCreate,
    },
    CreateOpenShape {
        #[serde(flatten)]
        create: OpenShapeCreate,
    },
    CreateFreehandPath {
        #[serde(flatten)]
        create: FreehandPathCreate,
    },
    CreateText {
        #[serde(flatten)]
        create: TextCreate,
    },
    EditText {
        id: String,
        patch: TextPatch,
    },
    BeginTextInput {
        input_id: String,
        target: TextInputTarget,
    },
    UpdateTextInput {
        input_id: String,
        text: String,
    },
    FinishTextInput {
        input_id: String,
        commit: bool,
    },
    Layer {
        id: String,
        edit: LayerEdit,
    },
    CopyLayer {
        id: String,
    },
    PasteLayer {
        new_id: String,
        after_id: Option<String>,
    },
    /// A host-retained copy, never arbitrary clipboard JSON or another session's layer.
    #[serde(skip)]
    PasteRetainedLayer {
        clipboard: Arc<CopiedLayer>,
        new_id: String,
        after_id: Option<String>,
    },
    MergeDown {
        id: String,
        new_id: String,
    },
    MergeVisible {
        new_id: String,
    },
    Flatten {
        new_id: String,
    },
    /// Asset references must already belong to this session. New image import
    /// will have a separate byte/file boundary, never pixels in command JSON.
    Commit {
        document: Document,
    },
    Undo,
    Redo,
    /// A live inspector edit (shipping NumberInput steps, typing, sliders).
    /// Consecutive live edits with the same `key` fold into one undo step
    /// until any other edit, undo or redo. Only `layer` and `edit_text`
    /// requests may be live; hosts put the field and focus session in `key`.
    Live {
        key: String,
        request: Box<Request>,
    },
    SaveDraft {
        updated_at_ms: u64,
    },
    /// Shipping's autosave and close flush (see [`DraftAutosave`]): like
    /// `SaveDraft`, except a document back at the unedited capture removes
    /// the draft instead of saving it.
    AutosaveDraft {
        updated_at_ms: u64,
    },
    DiscardDraft,
}

/// Resolved UI values, separate from the authored document. Reading legacy
/// defaults must not materialize fields in drafts or change undo/redo state.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationControls<'a> {
    pub closed: bool,
    pub color: &'a str,
    pub fill: Option<&'a str>,
    pub stroke_width: f64,
    pub stroke_enabled: bool,
    pub drop_shadow: bool,
    pub drop_shadow_style: DropShadowStyle,
}

/// One Layers-panel row: shipping name, muted kind line and preview icon.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct LayerRow {
    pub name: String,
    pub kind: &'static str,
    pub icon: &'static str,
}

/// One font menu row: the draft font key and its visible label.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FontFamilyOption {
    pub key: String,
    pub label: String,
}

#[derive(Debug, Serialize)]
pub struct Snapshot<'a> {
    pub artifact_id: &'a str,
    /// When present, initialize the export target with this History artifact,
    /// not the stable draft owner in `artifact_id`.
    pub source_artifact_id: Option<&'a str>,
    pub original_export_path: Option<&'a Path>,
    /// Shipping's initial placement size, pinned to the capture rather than the
    /// editable canvas. Hosts adopt it once and retain subsequent user choices.
    pub initial_text_size: f64,
    /// Initial local drawing controls, not document or draft state. Hosts adopt
    /// these once; selection, undo and later snapshots retain the user's choices.
    pub initial_annotation_style: ElementStyle,
    /// Initial stroke width for the Arrow tool, kept separate from shapes/lines/pen.
    pub initial_arrow_stroke_width: f64,
    /// Present while a host-owned inline input is active. Hosts must use this
    /// lifecycle marker rather than committed history or unsaved flags.
    pub active_text_input: Option<ActiveTextInput<'a>>,
    pub document: &'a Document,
    /// The session's pinned fonts plus the host families a reopened draft can
    /// still pin (an older Sans-only draft offers all four bundled families).
    /// Host defaults never replace a draft's pinned files; choosing an unpinned
    /// family pins its faces then.
    pub font_families: Option<&'a BTreeMap<String, String>>,
    /// Font menu rows for `font_families`: shipping order and labels
    /// (`editor_text::font_family_options`), never asset names for known keys.
    pub font_family_options: Vec<FontFamilyOption>,
    pub text_style_presets: Vec<crate::editor_text::TextStylePreset>,
    pub annotation_controls: BTreeMap<&'a str, AnnotationControls<'a>>,
    /// Resolved display defaults; reading them never authors custom shadow data.
    pub text_shadow_styles: BTreeMap<&'a str, DropShadowStyle>,
    pub text_bounds: &'a TextBounds,
    pub selection_outlines: BTreeMap<&'a str, [Point; 4]>,
    /// Curve dots, Curve slider state and centerline per line/arrow layer.
    pub curve_handles: BTreeMap<&'a str, crate::editor_canvas::CurveHandles>,
    /// Overflow ghost and Expand canvas action per visible layer that hangs
    /// past the canvas edge.
    pub canvas_expand: BTreeMap<&'a str, crate::editor_canvas::CanvasExpandPreview>,
    /// Shipping `canTrimEdges`: hosts disable Trim edges when it is false.
    pub can_trim: bool,
    /// Margins, kept area and cut edges the Trim edges hover/focus preview
    /// paints (`editor_canvas::CanvasTrimPreview`), or `None` when the trim
    /// cuts nothing on-canvas.
    pub trim_preview: Option<crate::editor_canvas::CanvasTrimPreview>,
    /// Shipping Layers-panel row copy per layer ID (`editor_chrome`).
    pub layer_rows: BTreeMap<&'a str, LayerRow>,
    /// Live row previews (`data:image/png;base64,…`) per layer ID, current as
    /// of the last [`EditorSession::refresh_layer_thumbnails`]. A missing
    /// entry means hosts show the row's kind icon. Encoded lazily on serialize
    /// so Win32/GTK hosts that read RGBA bitmaps directly never PNG-encode them.
    pub layer_thumbnails: LayerThumbnailsMap<'a>,
    /// Capabilities for committed document history. Transient text previews do
    /// not add or clear undo/redo entries.
    pub can_undo: bool,
    pub can_redo: bool,
    pub can_paste_layer: bool,
    pub merge_down_ids: Vec<&'a str>,
    pub can_merge_visible: bool,
    pub can_flatten: bool,
    /// Committed changes since the last successful draft save (or open), not
    /// transient text previews and not changes since capture.
    pub unsaved_changes: bool,
    pub has_draft: bool,
}

/// Borrowed view over `ThumbnailCache` that encodes PNG data URLs only when
/// serialized to JSON (e.g. for the macOS FFI bridge).
#[derive(Debug)]
pub struct LayerThumbnailsMap<'a>(Option<&'a crate::editor_layers::ThumbnailCache>);

impl Serialize for LayerThumbnailsMap<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        if let Some(cache) = self.0 {
            for (id, entry) in cache.iter() {
                let url = entry.data_url();
                if !url.is_empty() {
                    map.serialize_entry(id, url)?;
                }
            }
        }
        map.end()
    }
}

#[derive(Debug, Serialize)]
pub struct ActiveTextInput<'a> {
    pub input_id: &'a str,
    pub layer_id: &'a str,
    pub is_new: bool,
    /// Where the host draws the layer it is typing (shipping inline editor).
    /// The published preview omits this layer while the input is active, as
    /// shipping's canvas hides the text under its textarea.
    pub layout: Option<crate::editor_text::InlineEditorLayout>,
}

/// One worker result: pixels and their font-measured interaction geometry are
/// published/cancelled together. Geometry never enters the saved document.
#[derive(Clone, Debug)]
pub struct DrawingPreview {
    pub pixels: Arc<RgbaImage>,
    pub text_bounds: TextBounds,
    pub selection_outlines: BTreeMap<String, [Point; 4]>,
    pub guides: Vec<AlignmentGuide>,
    /// Where `pixels` can differ from an earlier frame, when the preview
    /// knows it (a growing background-brush stroke); `None` means anywhere.
    pub damage: Option<PreviewDamage>,
}

/// `DrawingPreview::pixels` equal the frame `since` points to everywhere
/// outside `rect`. A host that still shows that frame (compare with
/// `Weak::ptr_eq` or `Weak::as_ptr`) needs to update only `rect`. `since` is
/// weak, so a host that keeps only its identity lets the next preview reuse
/// the frame's pixels instead of copying them.
#[derive(Clone, Debug)]
pub struct PreviewDamage {
    pub since: std::sync::Weak<RgbaImage>,
    /// `(x, y, width, height)` in canvas pixels; may be empty.
    pub rect: (u32, u32, u32, u32),
}

pub struct EditorSession {
    artifact_id: String,
    history_root: PathBuf,
    drafts_root: PathBuf,
    original_export_path: Option<PathBuf>,
    source_artifact_id: Option<String>,
    initial_text_size: f64,
    history: DocumentHistory,
    original_path: PathBuf,
    persisted: Document,
    assets: BTreeMap<String, Arc<RgbaImage>>,
    /// Images only undo, redo, the saved draft or the clean baseline refer to,
    /// kept as their difference from an image in `assets` (see [`ColdAsset`]).
    cold: BTreeMap<String, ColdAsset>,
    fonts: Option<SessionFonts>,
    frame: DrawingPreview,
    has_draft: bool,
    /// The unedited document when it is known without decoding the original
    /// again (opened without a draft, or after Discard). Autosaving a document
    /// equal to it removes the draft instead, like shipping's clean check.
    baseline: Option<Document>,
    /// Image sources whose PNG the saved draft already holds. Sources are
    /// immutable, so later autosaves only write new images and the manifest.
    persisted_assets: BTreeSet<String>,
    /// Draft font IDs already verified on disk by this session, avoiding
    /// re-reading 6 MB of bundled TTF files byte-by-byte on every autosave.
    persisted_fonts: BTreeSet<String>,
    /// Asset source key corresponding to the unmodified `original_path` PNG on
    /// disk, so the first draft autosave can copy it without re-encoding 4K RGBA,
    /// with that file's stamp when it was decoded. An overwrite Save replaces
    /// the file, and then the asset must be encoded instead.
    original_source: Option<(String, FileStamp)>,
    /// Last rendered frame persisted to the draft's `render.png`, avoiding
    /// redundant 4K PNG re-encoding on metadata-only autosaves.
    persisted_render: Option<std::sync::Weak<RgbaImage>>,
    layer_clipboard: Option<Arc<CopiedLayer>>,
    clipboard_scope: Arc<()>,
    text_input: Option<TransientTextInput>,
    /// The key and resulting document of the last live inspector edit; the
    /// next live edit with the same key amends that undo step.
    live: Option<(String, Document)>,
    thumbnails: crate::editor_layers::ThumbnailCache,
    /// The background-brush preview in progress, if any.
    brush: Option<BrushStroke>,
    /// Cached base composite and working buffer for incremental drag/draw
    /// previews, avoiding full-canvas re-renders on every pointer move.
    gesture_preview: Option<GesturePreview>,
    /// Cached `MoveDrag`/`ResizeDrag` (precomputed alignment lines + bounds)
    /// reused across pointer moves of the same drag so 60-120 Hz previews do
    /// not re-scan every element and re-measure every text/curve layer.
    drag_cache: Option<CachedDrag>,
}

enum CachedDragKind {
    Move {
        id: String,
        display_scale_bits: u64,
        drag: MoveDrag,
    },
    Resize {
        id: String,
        handle: ResizeHandle,
        display_scale_bits: u64,
        drag: ResizeDrag,
    },
}

struct CachedDrag {
    base: Document,
    kind: CachedDragKind,
}

/// An image no shown document draws, kept as the rectangle where it differs
/// from `base`, a same-size image in the session's `assets`. Each row of the
/// rectangle is stored, zstd-compressed, as a mask of the pixels that differ
/// from `base` followed by those pixels. A brush stroke on a 4K capture keeps
/// a few KB for undo instead of another 33 MB copy, and so does a wand click
/// or long stroke whose rectangle spans most of the image; undo and redo
/// rebuild the image from `base`.
struct ColdAsset {
    base: String,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    compressed: Vec<u8>,
}

impl ColdAsset {
    /// `image` as the `rect` (from [`difference`]) where it differs from
    /// `base_pixels`, the decoded `base`.
    fn new(
        base: String,
        image: &RgbaImage,
        base_pixels: &RgbaImage,
        rect: Option<(u32, u32, u32, u32)>,
    ) -> std::io::Result<Self> {
        use std::io::Write;

        let (x, y, width, height) = rect.unwrap_or_default();
        let stride = image.width() as usize * 4;
        let columns = x as usize * 4..(x + width) as usize * 4;
        let zstd_encoder = zstd::stream::write::Encoder::new(Vec::new(), 1)?;
        let mut encoder = std::io::BufWriter::with_capacity(64 * 1024, zstd_encoder);
        let mut mask = vec![0_u8; width as usize];
        let mut changed = Vec::new();
        for line in y as usize..(y + height) as usize {
            let row = &image.as_raw()[line * stride..][columns.clone()];
            let base_row = &base_pixels.as_raw()[line * stride..][columns.clone()];
            if row == base_row {
                mask.fill(0);
                encoder.write_all(&mask)?;
                continue;
            }
            changed.clear();
            let (row_px, _) = row.as_chunks::<4>();
            let (base_px, _) = base_row.as_chunks::<4>();
            for ((pixel, base_pixel), differs) in row_px.iter().zip(base_px).zip(&mut mask) {
                let d = u8::from(pixel != base_pixel);
                *differs = d;
                if d != 0 {
                    changed.extend_from_slice(pixel);
                }
            }
            encoder.write_all(&mask)?;
            if !changed.is_empty() {
                encoder.write_all(&changed)?;
            }
        }
        let zstd_encoder = encoder.into_inner().map_err(|e| e.into_error())?;
        let mut compressed = zstd_encoder.finish()?;
        compressed.shrink_to_fit();
        Ok(Self {
            base,
            x,
            y,
            width,
            height,
            compressed,
        })
    }

    /// Paste the kept pixels over a copy of `base`'s pixels.
    fn rebuild(&self, mut image: RgbaImage) -> Option<RgbaImage> {
        use std::io::Read;

        let stride = image.width() as usize * 4;
        let columns = self.x as usize * 4..(self.x + self.width) as usize * 4;
        let zstd_decoder = zstd::stream::read::Decoder::new(&self.compressed[..]).ok()?;
        let mut decoder = std::io::BufReader::with_capacity(64 * 1024, zstd_decoder);
        let mut mask = vec![0_u8; self.width as usize];
        let mut changed = Vec::new();
        for line in self.y as usize..(self.y + self.height) as usize {
            decoder.read_exact(&mut mask).ok()?;
            let count = mask.iter().filter(|differs| **differs != 0).count();
            if count == 0 {
                continue;
            }
            changed.resize(count * 4, 0);
            decoder.read_exact(&mut changed).ok()?;
            let row = image
                .as_mut()
                .get_mut(line * stride..)?
                .get_mut(columns.clone())?;
            let (row_px, _) = row.as_chunks_mut::<4>();
            let (changed_px, _) = changed.as_chunks::<4>();
            let differing = row_px
                .iter_mut()
                .zip(&mask)
                .filter(|(_, differs)| **differs != 0);
            for ((pixel, _), &value) in differing.zip(changed_px) {
                *pixel = value;
            }
        }
        Some(image)
    }
}

/// The smallest rectangle `(x, y, width, height)` outside which two images of
/// the same size are equal, or `None` when they are identical.
fn difference(a: &RgbaImage, b: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let width = a.width() as usize;
    let rows = || {
        a.as_raw()
            .chunks_exact(width * 4)
            .zip(b.as_raw().chunks_exact(width * 4))
    };
    let top = rows().position(|(a, b)| a != b)?;
    let bottom = rows().rposition(|(a, b)| a != b)?;
    let (mut left, mut right) = (width, 0);
    for (a, b) in rows().take(bottom + 1).skip(top) {
        if a == b {
            continue;
        }
        let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
        // Only columns outside `left..right` can widen the rectangle.
        if let Some(x) = a[..left].iter().zip(&b[..left]).position(|(a, b)| a != b) {
            left = x;
        }
        let from = right.max(left);
        if let Some(x) = a[from..].iter().zip(&b[from..]).rposition(|(a, b)| a != b) {
            right = from + x + 1;
        }
        if left == 0 && right == width {
            break;
        }
    }
    Some((
        left as u32,
        top as u32,
        (right - left) as u32,
        (bottom + 1 - top) as u32,
    ))
}

/// A previous preview frame and the canvas rectangle `(x, y, w, h)` where it
/// is out of date (`None`: everywhere).
type SpareFrame = (Arc<RgbaImage>, Option<(u32, u32, u32, u32)>);

/// A buffer to paint the next preview into while the host still shows
/// `shown`: the spare frame once nothing else holds it, brought up to date
/// where it differs from `shown` (skipped when `overwrite`, as the caller
/// repaints all of it), or else a copy of `shown`.
fn reuse_spare(spare: Option<SpareFrame>, shown: &RgbaImage, overwrite: bool) -> RgbaImage {
    let reused = spare.and_then(|(buffer, stale)| {
        Arc::try_unwrap(buffer)
            .ok()
            .filter(|buffer| buffer.dimensions() == shown.dimensions())
            .map(|buffer| (buffer, stale))
    });
    match reused {
        Some((buffer, _)) if overwrite => buffer,
        Some((mut buffer, Some((x, y, width, height)))) => {
            let row_bytes = width as usize * 4;
            for row in y..y + height {
                let start = (row as usize * shown.width() as usize + x as usize) * 4;
                buffer.as_mut()[start..start + row_bytes]
                    .copy_from_slice(&shown.as_raw()[start..start + row_bytes]);
            }
            buffer
        }
        Some((mut buffer, None)) => {
            buffer.as_mut().copy_from_slice(shown.as_raw());
            buffer
        }
        None => shown.clone(),
    }
}

/// Retained state for incremental gesture previews (moving, resizing, rotating
/// or curving an existing layer, or drawing a new shape/stroke on top).
struct GesturePreview {
    /// Committed document this cache was built against.
    base: Document,
    /// `Some(index)` when transforming an existing layer at `index`; `None`
    /// when appending a new shape/stroke above all committed layers.
    layer_index: Option<usize>,
    /// Composite of all visible layers below `layer_index` (or the committed
    /// frame pixels when `layer_index` is `None`).
    below: Arc<RgbaImage>,
    /// Latest preview frame; reused in-place via `Arc::try_unwrap` across
    /// frames once the host drops its strong reference.
    pixels: Arc<RgbaImage>,
    /// The frame before `pixels` and the canvas rectangle where the two
    /// differ (`None`: anywhere). Hosts show `pixels` while they ask for the
    /// next frame, so that frame is painted into this one's buffer once they
    /// let go of it, instead of into a fresh full-canvas copy.
    spare: Option<SpareFrame>,
    /// Canvas-clamped pixel footprint of the active element in `pixels`, so
    /// the next frame only repaints `union(last_rect, next_rect)`.
    last_rect: Option<(u32, u32, u32, u32)>,
    /// Cached painted reaches of layers above `layer_index` plus whether any
    /// visible upper layer has unbounded reach, so drag frames check overlap
    /// without re-sampling arrows, curves, or text bounds on every pointer move.
    upper_reaches: (Vec<Option<Option<Rect>>>, bool),
    /// Document corresponding to `pixels`, allowing `execute()` on mouse-up to
    /// adopt `pixels` directly without re-rendering when the commit matches.
    last_document: Document,
    last_text_bounds: TextBounds,
    last_outlines: BTreeMap<String, [Point; 4]>,
}

impl Drop for EditorSession {
    fn drop(&mut self) {
        self.assets.clear();
        self.layer_clipboard = None;
        self.brush = None;
        self.gesture_preview = None;
        self.drag_cache = None;
        self.text_input = None;
        crate::editor_render::prune_oriented_asset_cache();
        crate::editor_export::release_encodes();
    }
}

/// A resolved background-brush request (see `EditorSession::brush_setup`).
struct BrushSetup {
    index: usize,
    /// The natural pixels of the request's points inside the image.
    samples: Vec<(u32, u32)>,
    current: Arc<RgbaImage>,
    original: Option<Arc<RgbaImage>>,
    radius: f64,
    hardness: f64,
}

/// A background-brush preview retained between pointer moves.
struct BrushStroke {
    /// The committed document the stroke started from.
    base: Document,
    index: usize,
    /// Brush size and softness bits and the mode.
    key: (u64, u64, BrushMode),
    /// Samples already stamped onto `image`.
    samples: Vec<(u32, u32)>,
    image: Arc<RgbaImage>,
    changed: u64,
    /// The candidate document, its image source pointing at `source`.
    document: Document,
    source: String,
    frame: Option<DrawingPreview>,
    /// The frame before `frame` and where the two differ, as for gesture
    /// previews; `None` whenever `frame` came from anything but
    /// `render_frame_region`.
    spare: Option<SpareFrame>,
    /// True when `frame` is bit-identical to `prepare_frame(&document)` (either
    /// from a full render or from exact integer 1:1 region patches).
    frame_exact: bool,
}

/// Immutable copied contents retained by an accepted Paste. Successful offsets
/// belong to this copy, even when a later Copy replaces the session clipboard.
/// The session owns its assets; discard/reset invalidates outstanding copies.
#[derive(Debug)]
pub struct CopiedLayer {
    scope: Arc<()>,
    element: Element,
    assets: BTreeMap<String, Arc<RgbaImage>>,
    paste_count: AtomicU32,
}

struct TransientTextInput {
    input_id: String,
    layer_id: String,
    is_new: bool,
    origin_shift: (f64, f64),
    expanded_on_begin: bool,
    document: Document,
    original_frame: DrawingPreview,
}

/// The text-input preview: `document` with the edited layer hidden, because
/// the host draws that layer in its inline editor (shipping `hiddenElementId`).
fn render_text_input_frame(
    document: &Document,
    layer_id: &str,
    assets: &BTreeMap<String, Arc<RgbaImage>>,
    mut fonts: Option<&mut SessionFonts>,
) -> Result<DrawingPreview, String> {
    let mut hidden = document.clone();
    for element in &mut hidden.elements {
        if element.base().id == layer_id {
            element.base_mut().visible = false;
        }
    }
    let pixels = render_frame(&hidden, assets, fonts.as_deref_mut())?;
    prepare_geometry(document, pixels, fonts)
}

struct SessionFonts {
    /// The pinned set: what renders, and what a text-bearing draft saves.
    assets: editor_draft::FontAssets,
    /// Lazily initialized for bundled fonts so opening a screenshot with zero
    /// text layers does not parse 6 MB of TrueType faces into `fontdb`.
    renderer: Option<TextRenderer>,
    /// Host defaults a reopened draft did not pin. Choosing one of their
    /// families pins its faces (see [`SessionFonts::pin`]).
    host: Option<editor_draft::FontAssets>,
    /// Pinned families plus the host families that can be pinned, so every
    /// session offers shipping's four families where the host bundles them.
    offered: BTreeMap<String, String>,
    platform: PlatformFonts,
}

/// Shipping's family order; a glyph the requested face lacks tries the other
/// pinned faces in this order before any platform font.
const FALLBACK_FAMILY_ORDER: [&str; 4] = ["sans", "serif", "mono", "rounded"];

impl SessionFonts {
    fn build_renderer(
        assets: &editor_draft::FontAssets,
        platform: &PlatformFonts,
    ) -> Result<TextRenderer, String> {
        let mut order = Vec::new();
        for key in FALLBACK_FAMILY_ORDER
            .iter()
            .copied()
            .chain(assets.families.keys().map(String::as_str))
        {
            if let Some(name) = assets.families.get(key)
                && !order.contains(&name.as_str())
            {
                order.push(name.as_str());
            }
        }
        TextRenderer::with_fallback(assets.files.values().cloned(), &order, platform.clone())
    }

    fn renderer_and_families(
        &mut self,
    ) -> Result<(&mut TextRenderer, &BTreeMap<String, String>), String> {
        if self.renderer.is_none() {
            self.renderer = Some(Self::build_renderer(&self.assets, &self.platform)?);
        }
        Ok((
            self.renderer.as_mut().expect("renderer initialized"),
            &self.assets.families,
        ))
    }

    fn bounds(&mut self, element: &TextElement) -> Result<Rect, String> {
        let (renderer, families) = self.renderer_and_families()?;
        measured_text_bounds(element, renderer, families)
    }

    fn new(
        assets: editor_draft::FontAssets,
        host: Option<editor_draft::FontAssets>,
        platform: PlatformFonts,
    ) -> Result<Self, String> {
        assets.validate().map_err(|error| error.to_string())?;
        // Bundled fonts are static and known-valid; defer parsing their 6 MB of
        // TTF tables until a text layer is actually measured or rendered.
        // Non-bundled (custom/reopened-draft) fonts still validate eagerly.
        let renderer = if crate::editor_fonts::is_bundled(&assets) {
            None
        } else {
            Some(Self::build_renderer(&assets, &platform)?)
        };
        let host =
            host.filter(|host| host.families != assets.families || host.files != assets.files);
        let mut offered = assets.families.clone();
        if let Some(host) = &host {
            // A family name the pinned files already embed would give the
            // renderer two faces of one name; such drafts keep their own.
            let pinned_names = assets
                .files
                .values()
                .flat_map(captures_image::text::font_family_names)
                .collect::<BTreeSet<_>>();
            for (key, name) in &host.families {
                if !offered.contains_key(key) && !pinned_names.contains(name) {
                    offered.insert(key.clone(), name.clone());
                }
            }
        }
        Ok(Self {
            assets,
            renderer,
            host,
            offered,
            platform,
        })
    }

    /// Shipping offers every family on every document. A reopened draft that
    /// lacks an offered host family (such as an older Sans-only draft) gains
    /// that family's host faces the first time text uses it, and later saves
    /// keep them, as new drafts keep the whole bundled set. Pinned families
    /// and their files never change; no OS font is ever pinned.
    fn pin(&mut self, key: &str) -> Result<(), String> {
        if self.assets.families.contains_key(key) || !self.offered.contains_key(key) {
            return Ok(());
        }
        let host = self
            .host
            .as_ref()
            .expect("offered unpinned families come from the host");
        let name = &host.families[key];
        let mut assets = self.assets.clone();
        let mut pinned_any = false;
        for (id, bytes) in &host.files {
            if !captures_image::text::font_family_names(bytes).contains(name) {
                continue;
            }
            match assets.files.get(id) {
                Some(existing) if existing != bytes => {
                    return Err("A draft font ID cannot change its bytes.".into());
                }
                _ => {
                    assets.files.insert(id.clone(), bytes.clone());
                    pinned_any = true;
                }
            }
        }
        if !pinned_any {
            return Err(format!("The {name} font files are unavailable."));
        }
        assets.families.insert(key.to_owned(), name.clone());
        if !assets.notices.contains(host.notices.as_str()) {
            assets.notices = if host.notices.contains(assets.notices.as_str()) {
                host.notices.clone()
            } else {
                format!("{}\n\n{}", assets.notices, host.notices)
            };
        }
        *self = Self::new(assets, self.host.clone(), self.platform.clone())?;
        Ok(())
    }
}

fn has_visible_text(document: &Document) -> bool {
    document
        .elements
        .iter()
        .any(|element| element.base().visible && matches!(element, Element::Text(_)))
}

fn render_frame(
    document: &Document,
    assets: &BTreeMap<String, Arc<RgbaImage>>,
    fonts: Option<&mut SessionFonts>,
) -> Result<Arc<RgbaImage>, String> {
    if !has_visible_text(document) {
        return crate::editor_render::render_arc(document, assets, None);
    }
    match fonts {
        Some(fonts) => {
            let (renderer, families) = fonts.renderer_and_families()?;
            crate::editor_render::render_arc(document, assets, Some((renderer, families)))
        }
        None => crate::editor_render::render_arc(document, assets, None),
    }
}

/// A frame with one region pasted in, and that canvas rectangle `(x, y, w, h)`.
type PastedRegion = (Arc<RgbaImage>, (u32, u32, u32, u32));

/// Render again only the canvas pixels that a background-brush change to
/// the image at `index` can reach, and paste them over `previous`, the full
/// frame before the change, with the pasted canvas rectangle `(x, y, w, h)`.
/// `previous` is reused in place when nothing else holds it, else copied.
/// `damage` is the changed natural-pixel rectangle `(x0, y0, x1, y1)`, end
/// exclusive.
///
/// The area is drawn as its own canvas, moved by whole device pixels, with
/// only the image on it. So it is used only where nothing else paints: other
/// layers are not exactly translation invariant in f32 (a rotated shape's
/// pivot, clipping and blur edges round differently), and would leave seams.
/// Moving by whole pixels keeps the image's sampling phase the same; only
/// the f32 rounding of a scaled image's bilinear weights can differ, by at
/// most one level. `None` means render the whole frame instead.
fn is_exact_region_image(document: &Document, index: usize) -> bool {
    let Some(Element::Image(image)) = document.elements.get(index) else {
        return false;
    };
    image.base.rotation() == 0.
        && image.resolved_orientation() == crate::editor::ImageOrientation::Normal
        && image.base.x.fract() == 0.
        && image.base.y.fract() == 0.
        && image.width == image.natural_width
        && image.height == image.natural_height
}

fn render_frame_region(
    document: &Document,
    index: usize,
    assets: &BTreeMap<String, Arc<RgbaImage>>,
    mut fonts: Option<&mut SessionFonts>,
    previous: Arc<RgbaImage>,
    damage: (u32, u32, u32, u32),
    spare: &mut Option<SpareFrame>,
) -> Result<Option<PastedRegion>, String> {
    let (width, height) = previous.dimensions();
    if document.width != f64::from(width) || document.height != f64::from(height) {
        return Ok(None);
    }
    let Some(Element::Image(image)) = document.elements.get(index) else {
        return Ok(None);
    };
    if image.base.rotation() != 0.
        || image.resolved_orientation() != crate::editor::ImageOrientation::Normal
        || image.natural_width < 1.
        || image.natural_height < 1.
    {
        return Ok(None);
    }
    // Canvas pixels sample their natural pixel and, filtered, its
    // neighbours; anti-aliasing of the image's own edge adds one more.
    let (scale_x, scale_y) = (
        image.width / image.natural_width,
        image.height / image.natural_height,
    );
    let span = |from: u32, to: u32, natural: f64, origin: f64, scale: f64, max: u32| {
        let start = origin + (f64::from(from) - 1.).max(0.) * scale;
        let end = origin + (f64::from(to) + 1.).min(natural) * scale;
        (
            (start.floor() - 1.).clamp(0., f64::from(max)) as u32,
            (end.ceil() + 1.).clamp(0., f64::from(max)) as u32,
        )
    };
    let (left, right) = span(
        damage.0,
        damage.2,
        image.natural_width,
        image.base.x,
        scale_x,
        width,
    );
    let (top, bottom) = span(
        damage.1,
        damage.3,
        image.natural_height,
        image.base.y,
        scale_y,
        height,
    );
    if right <= left || bottom <= top {
        return Ok(Some((previous, (left, top, 0, 0))));
    }
    // Past half the canvas a full render costs about the same.
    if u64::from(right - left) * u64::from(bottom - top) * 2 > u64::from(width) * u64::from(height)
    {
        return Ok(None);
    }
    let area = Rect {
        x: f64::from(left),
        y: f64::from(top),
        width: f64::from(right - left),
        height: f64::from(bottom - top),
    };
    for (other, element) in document.elements.iter().enumerate() {
        if other == index || !element.base().visible {
            continue;
        }
        let Some(reach) = paint_reach(element, fonts.as_deref_mut())? else {
            return Ok(None);
        };
        if reach.x < area.x + area.width
            && area.x < reach.x + reach.width
            && reach.y < area.y + area.height
            && area.y < reach.y + reach.height
        {
            return Ok(None);
        }
    }
    let mut moved = image.clone();
    moved.base.x -= area.x;
    moved.base.y -= area.y;
    let mut cropped_assets = BTreeMap::new();
    let render_assets = if is_exact_region_image(document, index)
        && let Some(source) = assets.get(&image.src)
        && f64::from(source.width()) == image.natural_width
        && f64::from(source.height()) == image.natural_height
    {
        let (nat_w, nat_h) = source.dimensions();
        let ix = image.base.x as i64;
        let iy = image.base.y as i64;
        let src_x0 = (i64::from(left) - ix).clamp(0, i64::from(nat_w)) as u32;
        let src_y0 = (i64::from(top) - iy).clamp(0, i64::from(nat_h)) as u32;
        let src_x1 = (i64::from(right) - ix).clamp(0, i64::from(nat_w)) as u32;
        let src_y1 = (i64::from(bottom) - iy).clamp(0, i64::from(nat_h)) as u32;
        if src_x1 > src_x0 && src_y1 > src_y0 {
            let crop_w = src_x1 - src_x0;
            let crop_h = src_y1 - src_y0;
            let patch = image::imageops::crop_imm(source.as_ref(), src_x0, src_y0, crop_w, crop_h)
                .to_image();
            moved.base.x = (ix + i64::from(src_x0)) as f64 - area.x;
            moved.base.y = (iy + i64::from(src_y0)) as f64 - area.y;
            moved.width = f64::from(crop_w);
            moved.height = f64::from(crop_h);
            moved.natural_width = f64::from(crop_w);
            moved.natural_height = f64::from(crop_h);
            cropped_assets.insert(image.src.clone(), Arc::new(patch));
        }
        &cropped_assets
    } else {
        assets
    };
    let elements = if std::ptr::eq(render_assets, &cropped_assets) && cropped_assets.is_empty() {
        Vec::new()
    } else {
        vec![Element::Image(moved)]
    };
    let sub = Document {
        width: area.width,
        height: area.height,
        background: document.background.clone(),
        elements,
        extra: document.extra.clone(),
    };
    let rendered = render_frame(&sub, render_assets, fonts)?;
    // Always a new allocation, so a host's `Weak` to `previous` never
    // matches the changed frame.
    // A host still showing `previous` keeps it shared: paint into the frame
    // before it instead, and keep `previous` as the next spare.
    let changed = (left, top, right - left, bottom - top);
    let mut pixels = match Arc::try_unwrap(previous) {
        Ok(pixels) => {
            *spare = None;
            pixels
        }
        Err(shown) => {
            let pixels = reuse_spare(spare.take(), &shown, false);
            *spare = Some((shown, Some(changed)));
            pixels
        }
    };
    let row = (right - left) as usize * 4;
    for (y, from) in (top..bottom).zip(rendered.as_raw().chunks_exact(row)) {
        let to = (y as usize * width as usize + left as usize) * 4;
        pixels.as_mut()[to..to + row].copy_from_slice(from);
    }
    Ok(Some((Arc::new(pixels), changed)))
}

/// A generous bound of everything `element` can paint, with its stroke,
/// arrow heads, outline and drop shadow; `None` when a label can't be
/// measured.
fn paint_reach(
    element: &Element,
    fonts: Option<&mut SessionFonts>,
) -> Result<Option<Rect>, String> {
    let shadow = |style: &crate::editor::ElementStyle| {
        if style.has_drop_shadow() {
            f64::from(drop_shadow_padding(style))
        } else {
            0.
        }
    };
    let (bounds, margin) = match element {
        Element::Image(image) => (image_bounds(image), 0.),
        Element::Shape(shape) => (
            element.painted_bounds()?,
            shape.style.stroke_width * 4. + shadow(&shape.style),
        ),
        Element::Path(path) => (
            element.painted_bounds()?,
            path.style.stroke_width * 4. + shadow(&path.style),
        ),
        Element::Text(text) => {
            let Some(fonts) = fonts else {
                return Ok(None);
            };
            let measured = fonts.bounds(text)?;
            // Any rotation and pivot stays within the full diagonal.
            let spin = if text.base.rotation() == 0. {
                0.
            } else {
                measured.width.hypot(measured.height)
            };
            let style = crate::editor_text::shadow_style(text, text.font_size);
            (measured, spin + text.font_size * 0.5 + shadow(&style))
        }
    };
    let margin = margin + 4.;
    Ok(Some(Rect {
        x: bounds.x - margin,
        y: bounds.y - margin,
        width: bounds.width + margin * 2.,
        height: bounds.height + margin * 2.,
    }))
}

fn clamp_rect_to_canvas(rect: Rect, width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    let x0 = rect.x.floor().clamp(0., f64::from(width)) as u32;
    let y0 = rect.y.floor().clamp(0., f64::from(height)) as u32;
    let x1 = (rect.x + rect.width).ceil().clamp(0., f64::from(width)) as u32;
    let y1 = (rect.y + rect.height).ceil().clamp(0., f64::from(height)) as u32;
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

fn union_opt_rect(
    a: Option<(u32, u32, u32, u32)>,
    b: Option<(u32, u32, u32, u32)>,
) -> Option<(u32, u32, u32, u32)> {
    match (a, b) {
        (Some(a), Some(b)) => {
            let x0 = a.0.min(b.0);
            let y0 = a.1.min(b.1);
            let x1 = (a.0 + a.2).max(b.0 + b.2);
            let y1 = (a.1 + a.3).max(b.1 + b.3);
            Some((x0, y0, x1 - x0, y1 - y0))
        }
        (a, b) => a.or(b),
    }
}

fn rects_intersect(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

fn prepare_frame(
    document: &Document,
    assets: &BTreeMap<String, Arc<RgbaImage>>,
    mut fonts: Option<&mut SessionFonts>,
) -> Result<DrawingPreview, String> {
    let pixels = render_frame(document, assets, fonts.as_deref_mut())?;
    prepare_geometry(document, pixels, fonts)
}

fn prepare_geometry(
    document: &Document,
    pixels: Arc<RgbaImage>,
    mut fonts: Option<&mut SessionFonts>,
) -> Result<DrawingPreview, String> {
    let mut text_bounds = TextBounds::default();
    for element in &document.elements {
        if let Element::Text(text) = element {
            let measured = fonts
                .as_deref_mut()
                .ok_or_else(|| "Text requires explicit font bytes.".to_owned())
                .and_then(|fonts| fonts.bounds(text));
            match measured {
                Ok(bounds) => {
                    text_bounds.0.insert(
                        text.base.id.clone(),
                        Rect {
                            x: bounds.x - text.base.x,
                            y: bounds.y - text.base.y,
                            ..bounds
                        },
                    );
                }
                Err(error) if text.base.visible => return Err(error),
                Err(_) => {} // Hidden unsupported layers remain round-trippable.
            }
        }
    }
    let selection_outlines = document
        .elements
        .iter()
        .filter_map(|element| {
            element
                .selection_outline_with(&mut |text| text_bounds.bounds(text))
                .ok()
                .map(|outline| (element.base().id.clone(), outline))
        })
        .collect();
    Ok(DrawingPreview {
        pixels,
        text_bounds,
        selection_outlines,
        guides: Vec::new(),
        damage: None,
    })
}

impl EditorSession {
    pub fn open(request: OpenRequest) -> Result<Self, String> {
        Self::open_with_fonts(request, None)
    }

    /// Hosts supply trusted, appropriately licensed font bytes, not paths or
    /// system generic families. A draft's persisted fonts take precedence over
    /// new host defaults, including after an OS/font update. No discovery occurs.
    ///
    /// A glyph no pinned face covers falls back to the installed system fonts,
    /// as shipping's browser does; they are read in place, never pinned.
    pub fn open_with_fonts(
        request: OpenRequest,
        fonts: Option<editor_draft::FontAssets>,
    ) -> Result<Self, String> {
        Self::open_with_font_fallback(request, fonts, PlatformFonts::System)
    }

    /// [`Self::open_with_fonts`] with explicit last-resort glyph fallback faces;
    /// `PlatformFonts::None` draws uncovered glyphs as the missing-glyph box.
    pub fn open_with_font_fallback(
        request: OpenRequest,
        mut fonts: Option<editor_draft::FontAssets>,
        platform: PlatformFonts,
    ) -> Result<Self, String> {
        let mut host = None;
        let source_id = request
            .source_artifact_id
            .as_deref()
            .unwrap_or(&request.artifact_id);
        let directory = captures_history::entry_directory(&request.history_root, source_id)
            .map_err(|error| error.to_string())?;
        let metadata = read_bounded(
            &directory.join(captures_history::HISTORY_METADATA_FILE),
            MAX_METADATA_BYTES,
        )?;
        let entry: HistoryEntry =
            serde_json::from_slice(&metadata).map_err(|error| error.to_string())?;
        if entry.id != source_id || entry.kind != ArtifactKind::Screenshot {
            return Err("Select a screenshot from History to edit.".into());
        }
        let original_export_path = entry.saved_path.as_deref().map(PathBuf::from);
        let mut remaining_pixels = MAX_RENDER_PIXELS;
        let original_path = directory.join(captures_history::HISTORY_IMAGE_FILE);
        // Stamped before decoding: a replacement in between only costs a re-encode.
        let original_stamp = file_stamp(&original_path);
        let mut assets = BTreeMap::new();
        let loaded = editor_draft::load(&request.drafts_root, &request.artifact_id, |_, id| {
            format!("{ASSET_PREFIX}{id}")
        })
        .map_err(|error| error.to_string())?;
        let has_draft = loaded.is_some();
        let document = match loaded {
            Some(draft) => {
                // The draft's own set wins; host defaults stay available to pin.
                if let Some(pinned) = draft.fonts {
                    host = fonts.take();
                    fonts = Some(pinned);
                }
                let document: Document =
                    serde_json::from_value(draft.document).map_err(|error| error.to_string())?;
                for source in sources(&document) {
                    let id = asset_id(source)?;
                    let image = decode_png(
                        &request
                            .drafts_root
                            .join(&request.artifact_id)
                            .join("assets")
                            .join(format!("{id}.png")),
                        &mut remaining_pixels,
                    )?;
                    assets.insert(source.to_owned(), Arc::new(image));
                }
                document
            }
            None => original_document(&original_path, source_id, &mut assets)?,
        };
        let original_source = (!has_draft)
            .then(|| sources(&document).into_iter().next().map(str::to_owned))
            .flatten()
            .zip(original_stamp);
        let mut fonts = fonts
            .map(|assets| SessionFonts::new(assets, host, platform))
            .transpose()?;
        let frame = prepare_frame(&document, &assets, fonts.as_mut())?;
        let persisted_assets = if has_draft {
            sources(&document).into_iter().map(str::to_owned).collect()
        } else {
            BTreeSet::new()
        };
        Ok(Self {
            artifact_id: request.artifact_id,
            history_root: request.history_root,
            drafts_root: request.drafts_root,
            original_export_path,
            source_artifact_id: request.source_artifact_id,
            initial_text_size: (f64::from(entry.width.min(entry.height)) * 0.055)
                .round()
                .clamp(24., 72.),
            history: DocumentHistory::new(document.clone()),
            original_path,
            baseline: (!has_draft).then(|| document.clone()),
            persisted: document,
            assets,
            cold: BTreeMap::new(),
            fonts,
            frame,
            has_draft,
            persisted_assets,
            persisted_fonts: BTreeSet::new(),
            original_source,
            persisted_render: None,
            layer_clipboard: None,
            clipboard_scope: Arc::new(()),
            text_input: None,
            live: None,
            thumbnails: crate::editor_layers::ThumbnailCache::default(),
            brush: None,
            gesture_preview: None,
            drag_cache: None,
        })
    }

    /// Re-render row thumbnails for layers that changed since the last call.
    /// Hosts call this before reading a snapshot or [`Self::layer_thumbnail`].
    pub fn refresh_layer_thumbnails(&mut self) {
        // Borrowed field by field rather than cloning the document per edit.
        let document = self
            .text_input
            .as_ref()
            .map_or_else(|| self.history.current(), |input| &input.document);
        let assets = &self.assets;
        let fonts = &mut self.fonts;
        self.thumbnails
            .refresh_with_assets(document, assets, |document, scale| {
                let text = if has_visible_text(document) {
                    fonts
                        .as_mut()
                        .map(SessionFonts::renderer_and_families)
                        .transpose()?
                } else {
                    None
                };
                crate::editor_render::render_thumbnail_frame(document, assets, text, scale)
            });
    }

    /// The cached row thumbnail for one layer.
    #[must_use]
    pub fn layer_thumbnail(&self, id: &str) -> Option<Arc<RgbaImage>> {
        self.thumbnails.get(id).map(|entry| entry.image.clone())
    }

    /// Whether an inline text edit is currently active.
    #[must_use]
    pub fn has_active_text_input(&self) -> bool {
        self.text_input.is_some()
    }

    /// The decoded image `source` refers to, rebuilt when only its
    /// difference was kept.
    fn decoded_asset(&self, source: &str) -> Option<Arc<RgbaImage>> {
        if let Some(image) = self.assets.get(source) {
            return Some(image.clone());
        }
        let cold = self.cold.get(source)?;
        let base = Arc::unwrap_or_clone(self.decoded_asset(&cold.base)?);
        cold.rebuild(base).map(Arc::new)
    }

    /// Drop decoded images no longer referenced by any undo/redo state,
    /// persisted draft, clean baseline, active text edit, or clipboard entry,
    /// and keep the ones only those refer to as their difference from a
    /// same-size image still shown. Prevents 4K brush/wand/merge buffers from
    /// piling up in RAM and tripping `MAX_RENDER_PIXELS`.
    fn prune_unreferenced_assets(&mut self) {
        // Common fast path: when there are no cold-stored diffs and every
        // decoded asset is already referenced by the current document (which is
        // in both `referenced` and `shown`), nothing can be pruned or demoted.
        if self.cold.is_empty() && !self.assets.is_empty() {
            let current = self.history.current();
            if self.assets.keys().all(|key| {
                current.elements.iter().any(|element| match element {
                    Element::Image(image) => image.src == *key,
                    _ => false,
                })
            }) {
                return;
            }
        }
        let mut referenced: BTreeSet<String> = BTreeSet::new();
        for doc in self.history.iter_documents() {
            for src in sources(doc) {
                referenced.insert(src.to_owned());
            }
        }
        for src in sources(&self.persisted) {
            referenced.insert(src.to_owned());
        }
        if let Some(baseline) = &self.baseline {
            for src in sources(baseline) {
                referenced.insert(src.to_owned());
            }
        }
        if let Some(text_input) = &self.text_input {
            for src in sources(&text_input.document) {
                referenced.insert(src.to_owned());
            }
        }
        if let Some(clipboard) = &self.layer_clipboard {
            for key in clipboard.assets.keys() {
                referenced.insert(key.clone());
            }
        }
        // The shown document and the clipboard keep their pixels decoded.
        let mut shown: BTreeSet<String> = sources(self.visible_document())
            .into_iter()
            .chain(sources(self.history.current()))
            .map(str::to_owned)
            .collect();
        if let Some(clipboard) = &self.layer_clipboard {
            shown.extend(clipboard.assets.keys().cloned());
        }
        // A rebuilt image needs no difference; a kept difference needs its base.
        self.cold.retain(|key, _| !self.assets.contains_key(key));
        let mut pending: Vec<String> = referenced.iter().cloned().collect();
        while let Some(key) = pending.pop() {
            if let Some(cold) = self.cold.get(&key)
                && referenced.insert(cold.base.clone())
            {
                pending.push(cold.base.clone());
            }
        }
        let before = self.assets.len();
        self.assets.retain(|key, _| referenced.contains(key));
        self.cold.retain(|key, _| referenced.contains(key));
        let hidden: Vec<String> = self
            .assets
            .keys()
            .filter(|key| !shown.contains(*key))
            .cloned()
            .collect();
        for key in hidden {
            let image = &self.assets[&key];
            let closest = shown
                .iter()
                .filter_map(|base| {
                    let pixels = self
                        .assets
                        .get(base)
                        .filter(|pixels| pixels.dimensions() == image.dimensions())?;
                    Some((base, pixels, difference(image, pixels)))
                })
                .min_by_key(|(_, _, rect)| {
                    rect.map_or(0, |(_, _, width, height)| {
                        u64::from(width) * u64::from(height)
                    })
                });
            if let Some((base, pixels, rect)) = closest
                && let Ok(cold) = ColdAsset::new(base.clone(), image, pixels, rect)
            {
                self.cold.insert(key.clone(), cold);
                self.assets.remove(&key);
            }
        }
        if self.assets.len() < before {
            crate::editor_render::prune_oriented_asset_cache();
        }
    }

    fn visible_document(&self) -> &Document {
        self.text_input
            .as_ref()
            .map_or_else(|| self.history.current(), |input| &input.document)
    }

    #[must_use]
    pub fn snapshot(&self) -> Snapshot<'_> {
        self.snapshot_with_thumbnails(true)
    }

    #[must_use]
    pub fn snapshot_without_thumbnail_urls(&self) -> Snapshot<'_> {
        self.snapshot_with_thumbnails(false)
    }

    fn snapshot_with_thumbnails(&self, include_thumbnail_urls: bool) -> Snapshot<'_> {
        let document = self.visible_document();
        let merge_down_ids = document
            .elements
            .windows(2)
            .filter(|pair| !pair[0].base().locked && !pair[1].base().locked)
            .map(|pair| pair[1].base().id.as_str())
            .collect();
        let visible_count = document
            .elements
            .iter()
            .filter(|element| element.base().visible)
            .count();
        let (can_trim, trim_preview) =
            document.trim_state_with(&mut |text| self.frame.text_bounds.bounds(text));
        Snapshot {
            artifact_id: &self.artifact_id,
            source_artifact_id: self.source_artifact_id.as_deref(),
            original_export_path: self.original_export_path.as_deref(),
            initial_text_size: self.initial_text_size,
            initial_annotation_style: ElementStyle::default(),
            initial_arrow_stroke_width: crate::editor::DEFAULT_ARROW_STROKE_WIDTH,
            active_text_input: self.text_input.as_ref().map(|input| ActiveTextInput {
                input_id: &input.input_id,
                layer_id: &input.layer_id,
                is_new: input.is_new,
                layout: document
                    .elements
                    .iter()
                    .find_map(|element| match element {
                        Element::Text(text) if text.base.id == input.layer_id => Some(text),
                        _ => None,
                    })
                    .and_then(|text| {
                        crate::editor_text::inline_editor_layout_with(text, &mut |text| {
                            self.frame.text_bounds.bounds(text)
                        })
                        .ok()
                    }),
            }),
            document,
            font_families: self.fonts.as_ref().map(|fonts| &fonts.offered),
            font_family_options: self.fonts.as_ref().map_or_else(Vec::new, |fonts| {
                crate::editor_text::font_family_options(&fonts.offered)
                    .into_iter()
                    .map(|(key, label)| FontFamilyOption { key, label })
                    .collect()
            }),
            text_style_presets: crate::editor_text::TEXT_STYLE_PRESETS
                .iter()
                .filter(|preset| {
                    self.fonts
                        .as_ref()
                        .is_some_and(|fonts| fonts.offered.contains_key(preset.font_family))
                })
                .copied()
                .collect(),
            text_shadow_styles: self
                .visible_document()
                .elements
                .iter()
                .filter_map(|element| match element {
                    Element::Text(text) => Some((
                        text.base.id.as_str(),
                        crate::editor_text::shadow_style(text, text.font_size)
                            .resolved_drop_shadow_style(),
                    )),
                    _ => None,
                })
                .collect(),
            text_bounds: &self.frame.text_bounds,
            selection_outlines: self
                .frame
                .selection_outlines
                .iter()
                .map(|(id, outline)| (id.as_str(), *outline))
                .collect(),
            curve_handles: document
                .elements
                .iter()
                .filter_map(|element| match element {
                    Element::Shape(shape) => crate::editor_canvas::curve_handles(shape)
                        .map(|handles| (shape.base.id.as_str(), handles)),
                    _ => None,
                })
                .collect(),
            canvas_expand: document
                .elements
                .iter()
                .filter_map(|element| {
                    crate::editor_canvas::canvas_expand_preview_with(
                        element,
                        document.width,
                        document.height,
                        &mut |text| self.frame.text_bounds.bounds(text),
                    )
                    .ok()
                    .flatten()
                    .map(|preview| (element.base().id.as_str(), preview))
                })
                .collect(),
            can_trim,
            trim_preview,
            layer_thumbnails: LayerThumbnailsMap(
                include_thumbnail_urls.then_some(&self.thumbnails),
            ),
            layer_rows: self
                .visible_document()
                .elements
                .iter()
                .map(|element| {
                    (
                        element.base().id.as_str(),
                        LayerRow {
                            name: crate::editor_chrome::layer_name(element),
                            kind: crate::editor_chrome::layer_kind(element),
                            icon: crate::editor_chrome::layer_icon(element),
                        },
                    )
                })
                .collect(),
            annotation_controls: self
                .visible_document()
                .elements
                .iter()
                .filter_map(|element| {
                    let (style, closed) = match element {
                        Element::Shape(shape) => (
                            &shape.style,
                            matches!(
                                shape.shape.as_str(),
                                "rectangle" | "ellipse" | "triangle" | "diamond" | "star"
                            ),
                        ),
                        Element::Path(path) => (&path.style, false),
                        _ => return None,
                    };
                    Some((
                        element.base().id.as_str(),
                        AnnotationControls {
                            closed,
                            color: &style.color,
                            fill: style.fill.as_deref(),
                            stroke_width: style.stroke_width,
                            stroke_enabled: style.has_stroke(),
                            drop_shadow: style.has_drop_shadow(),
                            drop_shadow_style: style.resolved_drop_shadow_style(),
                        },
                    ))
                })
                .collect(),
            can_undo: self.history.undo_len() > 0,
            can_redo: self.history.redo_len() > 0,
            can_paste_layer: self.layer_clipboard.is_some(),
            merge_down_ids,
            can_merge_visible: visible_count >= 2,
            can_flatten: document.elements.len() >= 2
                || (document.elements.len() == 1 && document.background.is_some()),
            unsaved_changes: self.history.current() != &self.persisted,
            has_draft: self.has_draft,
        }
    }

    /// Replace the file that was explicitly associated with this screenshot
    /// when the session opened, and update that same History artifact.
    pub fn save_original_export(
        &self,
        destination: &Path,
        options: ExportOptions,
    ) -> Result<crate::editor_output::SavedExport, String> {
        self.require_finished_text_input()?;
        let expected = self.original_export_path.as_deref().ok_or_else(|| {
            "This screenshot did not have an original saved file to replace.".to_owned()
        })?;
        if destination != expected {
            return Err(
                "The overwrite destination is not this screenshot's original saved file."
                    .to_owned(),
            );
        }
        crate::editor_output::save_original_export(
            &self.history_root,
            self.source_artifact_id
                .as_deref()
                .unwrap_or(&self.artifact_id),
            expected,
            &self.frame.pixels,
            options,
        )
        .map_err(|error| error.to_string())
    }

    /// The remove-background wand's colour loupe at a document point, from the
    /// same image layer and natural pixel a wand click would edit.
    #[must_use]
    pub fn wand_loupe(&self, point: Point) -> Option<crate::editor_image_background::WandLoupe> {
        crate::editor_image_background::wand_loupe(
            self.visible_document(),
            |src| self.assets.get(src).map(|asset| &**asset),
            point,
        )
    }

    /// Shared natural pixels of every visible image layer, by source, so a
    /// host can draw the wand loupe on its UI thread without the session.
    #[must_use]
    pub fn visible_image_assets(&self) -> BTreeMap<String, Arc<RgbaImage>> {
        self.visible_document()
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Image(image) if image.base.visible => self
                    .assets
                    .get(&image.src)
                    .map(|asset| (image.src.clone(), asset.clone())),
                _ => None,
            })
            .collect()
    }

    /// Cloning this Arc does not copy pixels; an old UI frame may safely outlive
    /// subsequent edits or even the session itself.
    #[must_use]
    pub fn pixels(&self) -> Arc<RgbaImage> {
        self.frame.pixels.clone()
    }

    /// Encode the current rendered frame on the session worker. The owned bytes
    /// outlive edits/close. This does not save a draft, change undo/redo, or write
    /// any files; hosts own file publication and clipboard operations.
    pub fn encode_export(&self, options: ExportOptions) -> Result<Vec<u8>, String> {
        self.require_finished_text_input()?;
        crate::editor_export::export_bytes(&self.frame.pixels, options)
    }

    /// Encode the current rendered frame on the session worker, sharing cached
    /// bytes without cloning on cache hits.
    pub fn encode_export_shared(&self, options: ExportOptions) -> Result<Arc<[u8]>, String> {
        self.require_finished_text_input()?;
        crate::editor_export::export_bytes_shared(&self.frame.pixels, options)
    }

    /// Import one decoded image as a single undoable edit. Asset ownership,
    /// document history, and rendered pixels are published atomically.
    pub fn import_image(&mut self, request: ImportImage) -> Result<String, String> {
        self.import_images(
            [(request.name, request.pixels)],
            request.selected_id,
            request.point,
        )
    }

    /// Import a decoded batch as one edit, returning the last layer ID. Later
    /// images keep the first placement edge relative to the previous import.
    /// Nothing is published until every image validates and the candidate renders.
    pub fn import_images(
        &mut self,
        images: impl IntoIterator<Item = (String, RgbaImage)>,
        selected_id: Option<String>,
        point: Option<Point>,
    ) -> Result<String, String> {
        self.import_sourced_images(
            images
                .into_iter()
                .map(|(name, pixels)| (name, pixels, None)),
            selected_id,
            point,
        )
    }

    /// `import_images` where each image may name the capture it came from
    /// (shipping `prepared_drag_artifact_id`), so its layer keeps that capture
    /// "In editor" for as long as the layer exists.
    pub fn import_sourced_images(
        &mut self,
        images: impl IntoIterator<Item = (String, RgbaImage, Option<String>)>,
        selected_id: Option<String>,
        point: Option<Point>,
    ) -> Result<String, String> {
        self.require_finished_text_input()?;
        self.gesture_preview = None;
        self.drag_cache = None;
        if point.is_some_and(|point| !point.x.is_finite() || !point.y.is_finite()) {
            return Err("Image drop coordinates must be finite.".into());
        }
        self.prune_unreferenced_assets();
        let mut document = self.history.current().clone();
        let (mut target, placement, mut position) =
            import_placement(&document, selected_id.as_deref(), point);
        let mut assets = self.assets.clone();
        let mut retained = retained_asset_pixels(&assets, &self.cold)?;
        let mut last_id = None;
        for (name, pixels, source_artifact_id) in images {
            let (width, height) = pixels.dimensions();
            validate_import_dimensions(width, height, retained)?;
            retained += u64::from(width) * u64::from(height);
            let layer_id = fresh_id(|id| {
                document
                    .elements
                    .iter()
                    .any(|element| element.base().id == id)
            });
            let asset_id = fresh_id(|id| {
                let source = format!("{ASSET_PREFIX}{id}");
                assets.contains_key(&source) || self.cold.contains_key(&source)
            });
            let source = format!("{ASSET_PREFIX}{asset_id}");
            let bounds = position_imported_image(
                width,
                height,
                document.width,
                document.height,
                target,
                placement,
                position,
            );
            let element = Element::Image(ImageElement {
                base: ElementBase {
                    id: layer_id.clone(),
                    x: bounds.x,
                    y: bounds.y,
                    rotation: None,
                    locked: false,
                    visible: true,
                    opacity: 100.,
                    blend_mode: "source-over".into(),
                },
                source: "imported".into(),
                src: source.clone(),
                original_src: OptionalNullable::Null,
                name,
                source_artifact_id,
                width: bounds.width,
                height: bounds.height,
                natural_width: f64::from(width),
                natural_height: f64::from(height),
                orientation: None,
                extra: Default::default(),
            });
            if fully_outside_canvas(bounds, document.width, document.height) {
                expand_document_for_element(
                    &mut document,
                    element,
                    if placement == ImportPlacement::Stack {
                        24.
                    } else {
                        0.
                    },
                );
            } else {
                document.elements.push(element);
            }
            // Expansion can translate the new layer. Continue from its accepted
            // bounds, retaining the original edge just like loadDroppedFiles.
            let Some(Element::Image(added)) = document.elements.last() else {
                unreachable!("import adds an image element")
            };
            target = image_bounds(added);
            position = Some(Point {
                x: target.x + target.width / 2.,
                y: target.y + target.height,
            });
            assets.insert(source, Arc::new(pixels));
            last_id = Some(layer_id);
        }
        let last_id = last_id.ok_or("No images to import.")?;
        let mut history = self.history.clone();
        history.commit(document);
        let frame = prepare_frame(history.current(), &assets, self.fonts.as_mut())?;

        self.history = history;
        self.assets = assets;
        self.frame = frame;
        Ok(last_id)
    }

    fn remove_image_background(
        &mut self,
        point: Point,
        tolerance: f64,
        contiguous: bool,
    ) -> Result<(), String> {
        if !point.x.is_finite() || !point.y.is_finite() || !tolerance.is_finite() {
            return Err("Background removal requires finite coordinates and tolerance.".into());
        }
        let (index, image, pixel) =
            crate::editor_image_background::wand_target(self.history.current(), point)
                .ok_or("Click inside a visible image layer to sample a color.")?;
        // Locked image layers remain editable, as in the shipping wand. Other
        // layer kinds and hidden images do not block image-background picking.
        let source = self
            .assets
            .get(&image.src)
            .ok_or("The editor image asset is unavailable.")?;
        let mut edited = (**source).clone();
        let changed = crate::editor_image_background::remove_color(
            &mut edited,
            pixel,
            tolerance.round().clamp(0., 255.) as u8,
            contiguous,
        );
        if changed == 0 {
            return Err("No matching pixels were found. Try a higher tolerance.".into());
        }
        self.publish_image_background_edit(index, edited)
    }

    fn paint_image_background(
        &mut self,
        points: Vec<Point>,
        size: f64,
        softness: f64,
        mode: BrushMode,
        retained_brush: Option<BrushStroke>,
    ) -> Result<(), String> {
        let setup = self.brush_setup(points, size, softness, mode)?;
        let current = self.history.current();
        if let Some(mut stroke) = retained_brush.filter(|stroke| {
            stroke.base == *current
                && stroke.index == setup.index
                && stroke.key == (size.to_bits(), softness.to_bits(), mode)
                && setup.samples.starts_with(&stroke.samples)
        }) {
            let painted = stroke.samples.len();
            let added = paint_stroke_from(
                Arc::make_mut(&mut stroke.image),
                setup.original.as_deref(),
                &setup.samples,
                painted,
                setup.radius,
                setup.hardness,
                mode,
            )?;
            stroke.changed += added;
            stroke.samples = setup.samples;
            if stroke.changed == 0 {
                return Ok(());
            }
            let mut assets = self.assets.clone();
            assets.insert(stroke.source.clone(), stroke.image.clone());
            let exact_region = is_exact_region_image(&stroke.document, stroke.index);
            let frame = match (stroke.frame.take(), added, stroke.frame_exact) {
                (Some(mut frame), 0, true) => {
                    frame.damage = None;
                    frame
                }
                (Some(frame), _, true) if exact_region => {
                    let reach = setup.radius.max(0.5).ceil() as u32 + 1;
                    let damage = stroke.samples[painted.saturating_sub(1)..].iter().fold(
                        None::<(u32, u32, u32, u32)>,
                        |bounds, &(x, y)| {
                            let (x0, y0, x1, y1) = bounds.unwrap_or((x, y, x, y));
                            Some((x0.min(x), y0.min(y), x1.max(x), y1.max(y)))
                        },
                    );
                    if let Some((x0, y0, x1, y1)) = damage {
                        let damage = (
                            x0.saturating_sub(reach),
                            y0.saturating_sub(reach),
                            x1.saturating_add(reach + 1),
                            y1.saturating_add(reach + 1),
                        );
                        let DrawingPreview {
                            pixels,
                            text_bounds,
                            selection_outlines,
                            guides,
                            ..
                        } = frame;
                        match render_frame_region(
                            &stroke.document,
                            stroke.index,
                            &assets,
                            self.fonts.as_mut(),
                            pixels,
                            damage,
                            &mut stroke.spare,
                        )? {
                            Some((pixels, _)) => DrawingPreview {
                                pixels,
                                text_bounds,
                                selection_outlines,
                                guides,
                                damage: None,
                            },
                            None => prepare_frame(&stroke.document, &assets, self.fonts.as_mut())?,
                        }
                    } else {
                        prepare_frame(&stroke.document, &assets, self.fonts.as_mut())?
                    }
                }
                _ => prepare_frame(&stroke.document, &assets, self.fonts.as_mut())?,
            };
            let mut history = self.history.clone();
            history.commit(stroke.document);
            self.assets = assets;
            self.history = history;
            self.frame = frame;
            self.prune_unreferenced_assets();
            return Ok(());
        }
        let mut edited = (*setup.current).clone();
        let changed = paint_stroke(
            &mut edited,
            setup.original.as_deref(),
            &setup.samples,
            setup.radius,
            setup.hardness,
            mode,
        )?;
        if changed > 0 {
            self.publish_image_background_edit(setup.index, edited)?;
        }
        Ok(())
    }

    /// Validate a background-brush request and resolve what it paints: the
    /// topmost visible image under its first point, the points inside that
    /// image with their natural pixels, and the brush in natural pixels.
    fn brush_setup(
        &self,
        points: Vec<Point>,
        size: f64,
        softness: f64,
        mode: BrushMode,
    ) -> Result<BrushSetup, String> {
        if points.is_empty()
            || points
                .iter()
                .any(|point| !point.x.is_finite() || !point.y.is_finite())
            || !size.is_finite()
            || size <= 0.
            || !softness.is_finite()
        {
            return Err(
                "Background brush requires finite sample coordinates, positive size, and finite softness."
                    .into(),
            );
        }
        let first = points[0];
        let (index, image) = self
            .history
            .current()
            .elements
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, element)| match element {
                Element::Image(image)
                    if image.base.visible && image.natural_pixel_at(first).is_some() =>
                {
                    Some((index, image))
                }
                _ => None,
            })
            .ok_or("Start the background brush inside a visible image layer.")?;
        let samples: Vec<_> = points
            .into_iter()
            .filter_map(|point| image.natural_pixel_at(point))
            .collect();
        let current = self
            .assets
            .get(&image.src)
            .ok_or("The editor image asset is unavailable.")?
            .clone();
        let original = match mode {
            BrushMode::Erase => None,
            BrushMode::Restore => {
                let OptionalNullable::Value(source) = &image.original_src else {
                    return Err("Restore requires a retained original image asset.".into());
                };
                Some(
                    self.assets
                        .get(source)
                        .ok_or("The retained original image asset is unavailable.")?
                        .clone(),
                )
            }
        };
        let displayed_natural_width = if image.resolved_orientation().matrix().a == 0 {
            image.natural_height
        } else {
            image.natural_width
        };
        let radius = (size * displayed_natural_width / image.width.max(1.) * 0.5).max(1.);
        Ok(BrushSetup {
            index,
            samples,
            current,
            original,
            radius,
            hardness: 1. - softness.clamp(0., 100.) / 100.,
        })
    }

    /// The background-brush preview, extended as the host's stroke grows:
    /// only the new segments are stamped onto the retained edited image, and
    /// only the document area they can reach is rendered again. A stroke that
    /// is not an extension of the retained one, or a changed document,
    /// starts over with a full render. The result equals
    /// `prepare_frame` of the whole stroke.
    fn preview_brush(
        &mut self,
        points: Vec<Point>,
        size: f64,
        softness: f64,
        mode: BrushMode,
    ) -> Result<DrawingPreview, String> {
        let setup = self.brush_setup(points, size, softness, mode)?;
        let current = self.history.current();
        let retained = self.brush.take().filter(|stroke| {
            stroke.base == *current
                && stroke.index == setup.index
                && stroke.key == (size.to_bits(), softness.to_bits(), mode)
                && setup.samples.starts_with(&stroke.samples)
        });
        let mut stroke = match retained {
            Some(stroke) => stroke,
            None => {
                validate_import_dimensions(
                    setup.current.width(),
                    setup.current.height(),
                    retained_asset_pixels(&self.assets, &self.cold)?,
                )?;
                let asset_id = fresh_id(|id| {
                    let source = format!("{ASSET_PREFIX}{id}");
                    self.assets.contains_key(&source) || self.cold.contains_key(&source)
                });
                let source = format!("{ASSET_PREFIX}{asset_id}");
                let mut document = current.clone();
                let Element::Image(image) = &mut document.elements[setup.index] else {
                    unreachable!()
                };
                if !matches!(image.original_src, OptionalNullable::Value(_)) {
                    image.original_src = OptionalNullable::Value(image.src.clone());
                }
                image.src = source.clone();
                document.background = None;
                BrushStroke {
                    base: current.clone(),
                    index: setup.index,
                    key: (size.to_bits(), softness.to_bits(), mode),
                    samples: Vec::new(),
                    image: setup.current.clone(),
                    changed: 0,
                    document,
                    source,
                    frame: None,
                    spare: None,
                    frame_exact: true,
                }
            }
        };
        let painted = stroke.samples.len();
        let added = paint_stroke_from(
            Arc::make_mut(&mut stroke.image),
            setup.original.as_deref(),
            &setup.samples,
            painted,
            setup.radius,
            setup.hardness,
            mode,
        )?;
        stroke.changed += added;
        stroke.samples = setup.samples;
        if stroke.changed == 0 {
            self.brush = Some(stroke);
            return Ok(self.frame.clone());
        }
        let mut assets = self.assets.clone();
        assets.insert(stroke.source.clone(), stroke.image.clone());
        // The natural pixels the new stamps can change (`stamp` covers
        // `floor(c - r)..=ceil(c + r)`), end exclusive.
        let reach = setup.radius.max(0.5).ceil() as u32 + 1;
        let damage = stroke.samples[painted.saturating_sub(1)..].iter().fold(
            None::<(u32, u32, u32, u32)>,
            |bounds, &(x, y)| {
                let (x0, y0, x1, y1) = bounds.unwrap_or((x, y, x, y));
                Some((x0.min(x), y0.min(y), x1.max(x), y1.max(y)))
            },
        );
        let exact_region = is_exact_region_image(&stroke.document, stroke.index);
        let (frame, frame_exact) = match (stroke.frame.take(), damage) {
            (Some(frame), _) if added == 0 => (frame, stroke.frame_exact),
            (Some(frame), Some((x0, y0, x1, y1))) => {
                let damage = (
                    x0.saturating_sub(reach),
                    y0.saturating_sub(reach),
                    x1.saturating_add(reach + 1),
                    y1.saturating_add(reach + 1),
                );
                let since = Arc::downgrade(&frame.pixels);
                let DrawingPreview {
                    pixels,
                    text_bounds,
                    selection_outlines,
                    guides,
                    ..
                } = frame;
                match render_frame_region(
                    &stroke.document,
                    stroke.index,
                    &assets,
                    self.fonts.as_mut(),
                    pixels,
                    damage,
                    &mut stroke.spare,
                )? {
                    Some((pixels, rect)) => (
                        DrawingPreview {
                            pixels,
                            text_bounds,
                            selection_outlines,
                            guides,
                            damage: Some(PreviewDamage { since, rect }),
                        },
                        stroke.frame_exact && exact_region,
                    ),
                    None => {
                        stroke.spare = None;
                        (
                            prepare_frame(&stroke.document, &assets, self.fonts.as_mut())?,
                            true,
                        )
                    }
                }
            }
            _ => {
                stroke.spare = None;
                (
                    prepare_frame(&stroke.document, &assets, self.fonts.as_mut())?,
                    true,
                )
            }
        };
        drop(assets);
        stroke.frame = Some(frame.clone());
        stroke.frame_exact = frame_exact;
        self.brush = Some(stroke);
        Ok(frame)
    }

    fn image_background_candidate(
        &self,
        index: usize,
        edited: RgbaImage,
    ) -> Result<(Document, BTreeMap<String, Arc<RgbaImage>>), String> {
        validate_import_dimensions(
            edited.width(),
            edited.height(),
            retained_asset_pixels(&self.assets, &self.cold)?,
        )?;
        let asset_id = fresh_id(|id| {
            let source = format!("{ASSET_PREFIX}{id}");
            self.assets.contains_key(&source) || self.cold.contains_key(&source)
        });
        let source = format!("{ASSET_PREFIX}{asset_id}");
        let mut document = self.history.current().clone();
        let Element::Image(image) = &mut document.elements[index] else {
            unreachable!()
        };
        if !matches!(image.original_src, OptionalNullable::Value(_)) {
            image.original_src = OptionalNullable::Value(image.src.clone());
        }
        image.src = source.clone();
        document.background = None;
        let mut assets = self.assets.clone();
        assets.insert(source, Arc::new(edited));
        Ok((document, assets))
    }

    fn publish_image_background_edit(
        &mut self,
        index: usize,
        edited: RgbaImage,
    ) -> Result<(), String> {
        self.prune_unreferenced_assets();
        let (document, assets) = self.image_background_candidate(index, edited)?;
        let frame = prepare_frame(&document, &assets, self.fonts.as_mut())?;
        // Assets, rendered frame and history change together. Failed/no-op
        // requests keep redo and the pre-edit source for a later restore brush.
        let mut history = self.history.clone();
        history.commit(document);
        self.assets = assets;
        self.history = history;
        self.frame = frame;
        self.prune_unreferenced_assets();
        Ok(())
    }

    fn require_finished_text_input(&self) -> Result<(), String> {
        if self.text_input.is_some() {
            Err("Finish or cancel the active text input before continuing.".into())
        } else {
            Ok(())
        }
    }

    fn combine_layers(&mut self, request: Request) -> Result<(), String> {
        self.prune_unreferenced_assets();
        let current = self.history.current();
        let (new_id, raster_document, insertion, name, flatten, merge_down) = match request {
            Request::MergeDown { id, new_id } => {
                let index = current
                    .elements
                    .iter()
                    .position(|element| element.base().id == id)
                    .ok_or("The selected layer no longer exists.")?;
                if index == 0
                    || current.elements[index].base().locked
                    || current.elements[index - 1].base().locked
                {
                    return Err("Merge Down requires two adjacent unlocked layers.".into());
                }
                let mut layers = current.elements[index - 1..=index].to_vec();
                for layer in &mut layers {
                    match layer {
                        Element::Image(element) => &mut element.base,
                        Element::Text(element) => &mut element.base,
                        Element::Shape(element) => &mut element.base,
                        Element::Path(element) => &mut element.base,
                    }
                    .visible = true;
                }
                let name = layers
                    .iter()
                    .find_map(|layer| match layer {
                        Element::Image(image) => Some(image.name.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| "Merged".into());
                let mut raster = current.clone();
                raster.background = None;
                raster.elements = layers;
                (new_id, Some(raster), index - 1, name, false, true)
            }
            Request::MergeVisible { new_id } => {
                let visible: Vec<_> = current
                    .elements
                    .iter()
                    .filter(|element| element.base().visible)
                    .cloned()
                    .collect();
                if visible.len() < 2 {
                    return Err("Merge Visible requires at least two visible layers.".into());
                }
                let insertion = current
                    .elements
                    .iter()
                    .position(|element| element.base().visible)
                    .expect("two visible layers have a first index");
                let mut raster = current.clone();
                raster.background = None;
                raster.elements = visible;
                (
                    new_id,
                    Some(raster),
                    insertion,
                    "Merged".into(),
                    false,
                    false,
                )
            }
            Request::Flatten { new_id } => {
                if current.elements.len() < 2
                    && !(current.elements.len() == 1 && current.background.is_some())
                {
                    return Err("Flatten requires layers or a background to combine.".into());
                }
                (new_id, None, 0, "Flattened".into(), true, false)
            }
            _ => unreachable!(),
        };
        if new_id.is_empty()
            || current
                .elements
                .iter()
                .any(|element| element.base().id == new_id)
        {
            return Err("A combined layer needs a new nonempty identifier.".into());
        }

        // Combining keeps the canvas dimensions. Bound the newly retained
        // asset before allocating a second full-canvas render.
        validate_import_dimensions(
            self.frame.pixels.width(),
            self.frame.pixels.height(),
            retained_asset_pixels(&self.assets, &self.cold)?,
        )?;
        // Flatten combines the entire visible document, which is already
        // rendered in `self.frame.pixels`. Reuse it directly instead of running
        // two full-canvas renders for the same pixels.
        let combined: Arc<RgbaImage> = match raster_document {
            Some(raster) => render_frame(&raster, &self.assets, self.fonts.as_mut())?,
            None => self.frame.pixels.clone(),
        };
        let asset_id = fresh_id(|id| {
            let source = format!("{ASSET_PREFIX}{id}");
            self.assets.contains_key(&source) || self.cold.contains_key(&source)
        });
        let source = format!("{ASSET_PREFIX}{asset_id}");
        let image = Element::Image(ImageElement {
            base: ElementBase {
                id: new_id,
                x: 0.,
                y: 0.,
                rotation: None,
                locked: flatten,
                visible: true,
                opacity: 100.,
                blend_mode: "source-over".into(),
            },
            source: if flatten { "background" } else { "imported" }.into(),
            src: source.clone(),
            original_src: OptionalNullable::Null,
            name,
            source_artifact_id: None,
            width: f64::from(combined.width()),
            height: f64::from(combined.height()),
            natural_width: f64::from(combined.width()),
            natural_height: f64::from(combined.height()),
            orientation: None,
            extra: Default::default(),
        });
        let mut document = current.clone();
        if flatten {
            document.background = None;
            document.elements = vec![image];
        } else if merge_down {
            document.elements.splice(insertion..insertion + 2, [image]);
        } else {
            document.elements.retain(|element| !element.base().visible);
            document.elements.insert(insertion, image);
        }
        let mut assets = self.assets.clone();
        assets.insert(source, combined.clone());
        let frame = if flatten {
            prepare_geometry(&document, combined, self.fonts.as_mut())?
        } else {
            prepare_frame(&document, &assets, self.fonts.as_mut())?
        };
        let mut history = self.history.clone();
        history.commit(document);
        self.assets = assets;
        self.history = history;
        self.frame = frame;
        self.prune_unreferenced_assets();
        Ok(())
    }

    fn begin_text_input(
        &mut self,
        input_id: String,
        target: TextInputTarget,
    ) -> Result<(), String> {
        if input_id.is_empty() {
            return Err("Text input requires a nonempty token.".into());
        }
        if self.text_input.is_some() {
            return Err("Finish or cancel the active text input before beginning another.".into());
        }

        let original_frame = self.frame.clone();
        let mut document = self.history.current().clone();
        let (layer_id, is_new, expanded_on_begin, origin_shift) = match target {
            TextInputTarget::Existing { id } => {
                let element = document
                    .elements
                    .iter()
                    .find(|element| element.base().id == id)
                    .ok_or("The selected layer no longer exists.")?;
                let Element::Text(text) = element else {
                    return Err("The selected layer is not text.".into());
                };
                if !text.base.visible || text.base.locked {
                    return Err("Inline text input requires a visible, unlocked text layer.".into());
                }
                (id, false, false, (0., 0.))
            }
            TextInputTarget::New { create } => {
                let (id, expanded, origin_shift) =
                    prepare_text_create(&mut document, create, self.fonts.as_mut())?;
                (id, true, expanded, origin_shift)
            }
        };
        let frame = if is_new && !expanded_on_begin {
            // The new layer is the only change and the preview hides it, so
            // the current frame already has the preview's pixels: share it
            // instead of compositing the whole canvas again and holding a
            // second full-size copy while the user types.
            prepare_geometry(&document, self.frame.pixels.clone(), self.fonts.as_mut())?
        } else {
            render_text_input_frame(&document, &layer_id, &self.assets, self.fonts.as_mut())?
        };
        self.text_input = Some(TransientTextInput {
            input_id,
            layer_id,
            is_new,
            origin_shift,
            expanded_on_begin,
            document,
            original_frame,
        });
        self.frame = frame;
        Ok(())
    }

    fn update_text_input(&mut self, input_id: &str, text: String) -> Result<(), String> {
        let input = self
            .text_input
            .as_ref()
            .filter(|input| input.input_id == input_id)
            .ok_or("The text input token is stale.")?;
        let layer_id = input.layer_id.clone();
        let mut document = input.document.clone();
        let element = document
            .elements
            .iter_mut()
            .find(|element| element.base().id == layer_id)
            .expect("active text input layer remains in its private document");
        let Element::Text(element) = element else {
            unreachable!("active text input layer remains text")
        };
        element.text = text;
        let fonts = self
            .fonts
            .as_mut()
            .ok_or("Text requires explicit font bytes.")?;
        let (renderer, families) = fonts.renderer_and_families()?;
        let (updated_text, bounds) = prepare_text_edit(element, true, renderer, families)?;
        let relative_bounds = Some(Rect {
            x: bounds.x - updated_text.base.x,
            y: bounds.y - updated_text.base.y,
            ..bounds
        });
        *element = updated_text;
        // Only the edited layer changed, and the preview hides it; every other
        // mutation waits for this input to finish. Update only this layer's
        // bounds and selection outline instead of re-shaping every text layer
        // in the document on every keystroke.
        let mut text_bounds = self.frame.text_bounds.clone();
        if let Some(bounds) = relative_bounds {
            text_bounds.0.insert(layer_id.clone(), bounds);
        } else {
            text_bounds.0.remove(&layer_id);
        }
        let mut selection_outlines = self.frame.selection_outlines.clone();
        if let Some(edited) = document
            .elements
            .iter()
            .find(|element| element.base().id == layer_id)
        {
            match edited.selection_outline_with(&mut |text| text_bounds.bounds(text)) {
                Ok(outline) => {
                    selection_outlines.insert(layer_id.clone(), outline);
                }
                Err(_) => {
                    selection_outlines.remove(&layer_id);
                }
            }
        }
        let frame = DrawingPreview {
            pixels: self.frame.pixels.clone(),
            text_bounds,
            selection_outlines,
            guides: Vec::new(),
            damage: None,
        };

        self.text_input
            .as_mut()
            .expect("validated active text input")
            .document = document;
        self.frame = frame;
        Ok(())
    }

    fn finish_text_input(&mut self, input_id: &str, commit: bool) -> Result<(), String> {
        let input = self
            .text_input
            .as_ref()
            .filter(|input| input.input_id == input_id)
            .ok_or("The text input token is stale.")?;
        if !commit {
            self.frame = input.original_frame.clone();
            self.text_input = None;
            return Ok(());
        }

        let is_new = input.is_new;
        let expanded_on_begin = input.expanded_on_begin;
        let origin_shift = input.origin_shift;
        let layer_id = input.layer_id.clone();
        let original_frame = input.original_frame.clone();
        let mut document = input.document.clone();
        let index = document
            .elements
            .iter()
            .position(|element| element.base().id == layer_id)
            .expect("active text input layer remains in its private document");
        let Element::Text(text) = &document.elements[index] else {
            unreachable!("active text input layer remains text")
        };
        let is_blank = crate::editor_text::is_blank(&text.text);
        if is_new && is_blank {
            self.frame = original_frame;
            self.text_input = None;
            return Ok(());
        }
        let mut canvas_rebuilt = false;
        if is_blank {
            document.elements.remove(index);
        } else if is_new {
            // Re-evaluate off-canvas expansion against the original canvas using
            // the committed text: an off-canvas label fits its final typed text
            // rather than the blank 8-em placeholder, and one whose placeholder
            // overlapped an edge still grows the canvas if typing shrank it
            // fully outside.
            let mut final_text = text.clone();
            if origin_shift.0 != 0. || origin_shift.1 != 0. {
                final_text.base.x -= origin_shift.0;
                final_text.base.y -= origin_shift.1;
            }
            let base_doc = self.history.current();
            let final_element = Element::Text(final_text);
            let final_bounds = {
                let fonts = self
                    .fonts
                    .as_mut()
                    .ok_or("Text requires explicit font bytes.")?;
                final_element.painted_bounds_with(&mut |t| fonts.bounds(t))?
            };
            if expanded_on_begin
                || fully_outside_canvas(final_bounds, base_doc.width, base_doc.height)
            {
                let mut rebuilt = base_doc.clone();
                rebuilt.elements.push(final_element);
                let fonts = self
                    .fonts
                    .as_mut()
                    .ok_or("Text requires explicit font bytes.")?;
                rebuilt.expand_canvas_to_fit_with(&layer_id, &mut |t| fonts.bounds(t))?;
                document = rebuilt;
                canvas_rebuilt = true;
            }
        }

        let frame = if &document == self.history.current() {
            original_frame
        } else {
            let can_incremental = is_new
                && !is_blank
                && !canvas_rebuilt
                && index + 1 == document.elements.len()
                && document.width == f64::from(self.frame.pixels.width())
                && document.height == f64::from(self.frame.pixels.height())
                && document.background == self.history.current().background
                && {
                    let text_ctx = self
                        .fonts
                        .as_mut()
                        .map(|fonts| fonts.renderer_and_families())
                        .transpose()?;
                    crate::editor_render::paints_layer_by_layer(&document, &self.assets, text_ctx)?
                };
            if can_incremental {
                // Newly placed text sits on top of the already-rendered frame;
                // paint just the new layer over the existing canvas pixels.
                let text_ctx = self
                    .fonts
                    .as_mut()
                    .map(|fonts| fonts.renderer_and_families())
                    .transpose()?;
                let pixels = crate::editor_render::paint_elements_over(
                    &document.elements[index..],
                    (*self.frame.pixels).clone(),
                    &self.assets,
                    text_ctx,
                )?;
                DrawingPreview {
                    pixels: Arc::new(pixels),
                    text_bounds: self.frame.text_bounds.clone(),
                    selection_outlines: self.frame.selection_outlines.clone(),
                    guides: Vec::new(),
                    damage: None,
                }
            } else {
                prepare_frame(&document, &self.assets, self.fonts.as_mut())?
            }
        };
        let mut history = self.history.clone();
        history.commit(document);
        self.history = history;
        self.frame = frame;
        self.text_input = None;
        Ok(())
    }

    /// Render an uncommitted drawing, canvas-layer or background-brush gesture
    /// on the serialized worker, starting from published assets. Only renderer
    /// caches may change: document, history, assets, published pixels and drafts
    /// remain untouched. The returned frame owns its pixels independently.
    pub fn preview_drawing(&mut self, request: Request) -> Result<Arc<RgbaImage>, String> {
        self.preview_drawing_with_geometry(request)
            .map(|frame| frame.pixels)
    }

    /// A drawing or layer gesture ended without an edit: free what its
    /// previews kept for the next one (up to three canvas-sized frames),
    /// which would otherwise stay until the next request.
    pub fn end_preview(&mut self) {
        self.brush = None;
        self.gesture_preview = None;
        self.drag_cache = None;
    }

    pub fn preview_drawing_with_geometry(
        &mut self,
        request: Request,
    ) -> Result<DrawingPreview, String> {
        self.require_finished_text_input()?;
        if let Request::PaintImageBackground {
            points,
            size,
            softness,
            mode,
        } = request
        {
            self.gesture_preview = None;
            return self.preview_brush(points, size, softness, mode);
        }
        self.brush = None;
        let current = self.history.current();
        let mut document = current.clone();
        let mut guides = Vec::new();
        let target_index: Option<usize>;
        match request {
            Request::CreateClosedShape { create } => {
                document.create_closed_shape(create)?;
                target_index = None;
            }
            Request::CreateOpenShape { create } => {
                document.create_open_shape(create)?;
                target_index = None;
            }
            Request::CreateFreehandPath { create } => {
                document.create_freehand_path(create)?;
                target_index = None;
            }
            Request::Layer {
                id,
                edit:
                    edit @ (LayerEdit::DragMove { .. }
                    | LayerEdit::Rotate { .. }
                    | LayerEdit::Resize { .. }),
            } => {
                let index = document
                    .elements
                    .iter()
                    .position(|element| element.base().id == id)
                    .ok_or("The selected layer no longer exists.")?;
                let preview = match edit {
                    LayerEdit::DragMove {
                        delta_x,
                        delta_y,
                        display_scale,
                    } => {
                        let scale_bits = display_scale.to_bits();
                        let cache_hit = matches!(
                            &self.drag_cache,
                            Some(CachedDrag {
                                base,
                                kind: CachedDragKind::Move {
                                    id: cached_id,
                                    display_scale_bits,
                                    ..
                                },
                            }) if base == &document
                                && cached_id == &id
                                && *display_scale_bits == scale_bits
                        );
                        if !cache_hit {
                            let drag =
                                MoveDrag::new_with(&document, &id, display_scale, &mut |text| {
                                    self.fonts
                                        .as_mut()
                                        .ok_or("Text requires explicit font bytes.")?
                                        .bounds(text)
                                })?;
                            self.drag_cache = Some(CachedDrag {
                                base: document.clone(),
                                kind: CachedDragKind::Move {
                                    id: id.clone(),
                                    display_scale_bits: scale_bits,
                                    drag,
                                },
                            });
                        }
                        let CachedDragKind::Move { drag, .. } =
                            &self.drag_cache.as_ref().expect("drag cache populated").kind
                        else {
                            unreachable!("move drag cached");
                        };
                        let moved = drag.preview_with(
                            Point {
                                x: delta_x,
                                y: delta_y,
                            },
                            &mut |text| {
                                self.fonts
                                    .as_mut()
                                    .ok_or("Text requires explicit font bytes.")?
                                    .bounds(text)
                            },
                        )?;
                        crate::editor::ResizePreview {
                            element: moved.element,
                            outline: moved.outline,
                            guides: moved.guides,
                        }
                    }
                    LayerEdit::Resize {
                        handle,
                        current,
                        display_scale,
                        lock_aspect,
                    } => {
                        let scale_bits = display_scale.to_bits();
                        let cache_hit = matches!(
                            &self.drag_cache,
                            Some(CachedDrag {
                                base,
                                kind: CachedDragKind::Resize {
                                    id: cached_id,
                                    handle: cached_handle,
                                    display_scale_bits,
                                    ..
                                },
                            }) if base == &document
                                && cached_id == &id
                                && *cached_handle == handle
                                && *display_scale_bits == scale_bits
                        );
                        if !cache_hit {
                            let drag = ResizeDrag::new_with(
                                &document,
                                &id,
                                handle,
                                display_scale,
                                &mut |text| {
                                    self.fonts
                                        .as_mut()
                                        .ok_or("Text requires explicit font bytes.")?
                                        .bounds(text)
                                },
                            )?;
                            self.drag_cache = Some(CachedDrag {
                                base: document.clone(),
                                kind: CachedDragKind::Resize {
                                    id: id.clone(),
                                    handle,
                                    display_scale_bits: scale_bits,
                                    drag,
                                },
                            });
                        }
                        let CachedDragKind::Resize { drag, .. } =
                            &self.drag_cache.as_ref().expect("drag cache populated").kind
                        else {
                            unreachable!("resize drag cached");
                        };
                        drag.preview_with(current, lock_aspect, &mut |text| {
                            self.fonts
                                .as_mut()
                                .ok_or("Text requires explicit font bytes.")?
                                .bounds(text)
                        })?
                    }
                    other => {
                        self.drag_cache = None;
                        document.preview_layer(&id, &other, &mut |text| {
                            self.fonts
                                .as_mut()
                                .ok_or("Text requires explicit font bytes.")?
                                .bounds(text)
                        })?
                    }
                };
                if !document.elements[index].base().locked {
                    document.elements[index] = preview.element;
                    guides = preview.guides;
                }
                target_index = Some(index);
            }
            Request::Layer {
                id,
                edit:
                    edit @ LayerEdit::Curve {
                        edit: crate::editor_canvas::CurveEdit::Move { .. },
                    },
            } => {
                let index = document
                    .elements
                    .iter()
                    .position(|element| element.base().id == id)
                    .ok_or("The selected layer no longer exists.")?;
                document.edit_layer_with_canvas_expansion(&id, edit, false)?;
                target_index = Some(index);
            }
            _ => {
                return Err(
                    "Only drawing, canvas layer gestures and background brush requests can be previewed."
                        .into(),
                );
            }
        }
        if let Some(frame) =
            self.preview_gesture_incremental(&document, target_index, guides.clone())?
        {
            return Ok(frame);
        }
        self.gesture_preview = None;
        let mut frame = prepare_frame(&document, &self.assets, self.fonts.as_mut())?;
        frame.guides = guides;
        Ok(frame)
    }

    /// Incrementally render a layer transform or new drawing preview: paint
    /// the changed element onto a cached composite of the layers below it,
    /// at canvas coordinates and canvas size, so every pixel is the one a
    /// whole render gives. `None` means render the whole frame instead.
    fn preview_gesture_incremental(
        &mut self,
        document: &Document,
        layer_index: Option<usize>,
        guides: Vec<AlignmentGuide>,
    ) -> Result<Option<DrawingPreview>, String> {
        let (canvas_w, canvas_h) = self.frame.pixels.dimensions();
        if document.width != f64::from(canvas_w) || document.height != f64::from(canvas_h) {
            return Ok(None);
        }
        let active_index = layer_index.unwrap_or_else(|| document.elements.len().saturating_sub(1));
        let Some(active_element) = document.elements.get(active_index) else {
            return Ok(None);
        };
        let Some(new_reach) = paint_reach(active_element, self.fonts.as_mut())? else {
            return Ok(None);
        };
        let new_rect = clamp_rect_to_canvas(new_reach, canvas_w, canvas_h);
        let current = self.history.current();

        let retained = self
            .gesture_preview
            .take()
            .filter(|cache| cache.base == *current && cache.layer_index == layer_index);
        let (below, working, mut spare, prev_rect, upper_reaches, is_first) = match retained {
            Some(cache) => (
                cache.below,
                cache.pixels,
                cache.spare,
                cache.last_rect,
                cache.upper_reaches,
                false,
            ),
            None => {
                // Continuing from the layers below is exact only when the
                // whole render paints layer by layer onto an opaque
                // full-canvas image, and that image is among those layers.
                if !document.elements[..active_index]
                    .iter()
                    .any(|element| element.base().visible)
                {
                    return Ok(None);
                }
                let text = if has_visible_text(document) {
                    match self.fonts.as_mut() {
                        Some(fonts) => Some(fonts.renderer_and_families()?),
                        None => return Ok(None),
                    }
                } else {
                    None
                };
                if !crate::editor_render::paints_layer_by_layer(document, &self.assets, text)? {
                    return Ok(None);
                }
                let (below, old_rect) = match layer_index {
                    None => {
                        // The committed frame is the layers below only when
                        // the drawing was added above every committed layer.
                        if document.elements[..active_index] != current.elements[..] {
                            return Ok(None);
                        }
                        (self.frame.pixels.clone(), None)
                    }
                    Some(index) => {
                        let old_element = &current.elements[index];
                        let Some(old_reach) = paint_reach(old_element, self.fonts.as_mut())? else {
                            return Ok(None);
                        };
                        let below_doc = Document {
                            width: current.width,
                            height: current.height,
                            background: current.background.clone(),
                            elements: current.elements[..index].to_vec(),
                            extra: current.extra.clone(),
                        };
                        let below = render_frame(&below_doc, &self.assets, self.fonts.as_mut())?;
                        (below, clamp_rect_to_canvas(old_reach, canvas_w, canvas_h))
                    }
                };
                if below.dimensions() != (canvas_w, canvas_h) {
                    return Ok(None);
                }
                let upper_slice = &document.elements[active_index + 1..];
                let mut upper_reaches_list = Vec::with_capacity(upper_slice.len());
                let mut any_unbounded = false;
                for upper in upper_slice {
                    if !upper.base().visible {
                        upper_reaches_list.push(None);
                        continue;
                    }
                    let reach = paint_reach(upper, self.fonts.as_mut())?;
                    if reach.is_none() {
                        any_unbounded = true;
                        break;
                    }
                    upper_reaches_list.push(Some(reach));
                }
                (
                    below,
                    self.frame.pixels.clone(),
                    None,
                    old_rect,
                    (upper_reaches_list, any_unbounded),
                    true,
                )
            }
        };

        let dirty = union_opt_rect(prev_rect, new_rect);

        // Compute updated geometry only for the changed/added element, reusing
        // all untouched text bounds and selection outlines from `self.frame`.
        let mut text_bounds = self.frame.text_bounds.clone();
        let mut selection_outlines = self.frame.selection_outlines.clone();
        if let Element::Text(text) = active_element {
            let measured = self
                .fonts
                .as_mut()
                .ok_or_else(|| "Text requires explicit font bytes.".to_owned())
                .and_then(|fonts| fonts.bounds(text));
            match measured {
                Ok(bounds) => {
                    text_bounds.0.insert(
                        text.base.id.clone(),
                        Rect {
                            x: bounds.x - text.base.x,
                            y: bounds.y - text.base.y,
                            ..bounds
                        },
                    );
                }
                Err(error) if text.base.visible => return Err(error),
                Err(_) => {}
            }
        }
        if let Ok(outline) =
            active_element.selection_outline_with(&mut |text| text_bounds.bounds(text))
        {
            selection_outlines.insert(active_element.base().id.clone(), outline);
        }

        let (next_pixels, damage) = match dirty {
            None => {
                let since = Arc::downgrade(&working);
                (
                    working,
                    Some(PreviewDamage {
                        since,
                        rect: (0, 0, 0, 0),
                    }),
                )
            }
            Some((dx, dy, dw, dh)) => {
                let dirty_f = Rect {
                    x: f64::from(dx),
                    y: f64::from(dy),
                    width: f64::from(dw),
                    height: f64::from(dh),
                };
                // Find upper layers whose paint reach intersects the dirty
                // area (transitively) using the cached gesture-start reaches.
                // When they cover < 50% of the canvas, restore only that union
                // rect from `below` and repaint only `[active] + overlapping_upper`.
                let upper_slice = &document.elements[active_index + 1..];
                let (ref upper_reaches_list, any_unbounded) = upper_reaches;
                let mut union_f = dirty_f;
                let mut selected_upper: Vec<bool> = vec![false; upper_slice.len()];
                let mut has_upper = false;
                if !any_unbounded {
                    loop {
                        let mut grew = false;
                        for (i, reach_opt) in upper_reaches_list.iter().enumerate() {
                            if selected_upper[i] {
                                continue;
                            }
                            if let Some(Some(reach)) = reach_opt
                                && rects_intersect(*reach, union_f)
                            {
                                selected_upper[i] = true;
                                has_upper = true;
                                let min_x = union_f.x.min(reach.x);
                                let min_y = union_f.y.min(reach.y);
                                let max_x = (union_f.x + union_f.width).max(reach.x + reach.width);
                                let max_y =
                                    (union_f.y + union_f.height).max(reach.y + reach.height);
                                union_f = crate::editor::Rect {
                                    x: min_x,
                                    y: min_y,
                                    width: max_x - min_x,
                                    height: max_y - min_y,
                                };
                                grew = true;
                            }
                        }
                        if !grew {
                            break;
                        }
                    }
                }
                let (ux, uy, uw, uh) = if !any_unbounded && has_upper {
                    let x0 = (union_f.x.floor() as i64).clamp(0, i64::from(canvas_w)) as u32;
                    let y0 = (union_f.y.floor() as i64).clamp(0, i64::from(canvas_h)) as u32;
                    let x1 = ((union_f.x + union_f.width).ceil() as i64)
                        .clamp(i64::from(x0), i64::from(canvas_w))
                        as u32;
                    let y1 = ((union_f.y + union_f.height).ceil() as i64)
                        .clamp(i64::from(y0), i64::from(canvas_h))
                        as u32;
                    (x0, y0, x1 - x0, y1 - y0)
                } else {
                    (dx, dy, dw, dh)
                };
                let full_restart = any_unbounded
                    || (has_upper
                        && u64::from(uw) * u64::from(uh) * 2
                            >= u64::from(canvas_w) * u64::from(canvas_h));
                let local_painted: Vec<Element>;
                let painted: &[Element] = if full_restart {
                    &document.elements[active_index..]
                } else if has_upper {
                    let mut list =
                        Vec::with_capacity(1 + selected_upper.iter().filter(|&&used| used).count());
                    list.push(active_element.clone());
                    for (upper, &used) in upper_slice.iter().zip(&selected_upper) {
                        if used {
                            list.push(upper.clone());
                        }
                    }
                    local_painted = list;
                    &local_painted
                } else {
                    std::slice::from_ref(active_element)
                };
                let text_ctx = if painted
                    .iter()
                    .any(|element| element.base().visible && matches!(element, Element::Text(_)))
                {
                    let fonts = self
                        .fonts
                        .as_mut()
                        .ok_or_else(|| "Text requires explicit font bytes.".to_owned())?;
                    Some(fonts.renderer_and_families()?)
                } else {
                    None
                };
                let since = Arc::downgrade(&working);
                let mut pixels = if is_first {
                    // The committed frame stays as it is.
                    (*if full_restart { &below } else { &working })
                        .as_ref()
                        .clone()
                } else {
                    match Arc::try_unwrap(working) {
                        // The host let go of the last frame: paint over it.
                        Ok(pixels) => {
                            spare = None;
                            pixels
                        }
                        // It still shows it: paint over the frame before,
                        // brought up to date, and keep this one as the next
                        // spare. A full restart starts from `below`.
                        Err(working) => {
                            let pixels = reuse_spare(spare.take(), &working, full_restart);
                            spare = Some((working, (!full_restart).then_some((ux, uy, uw, uh))));
                            pixels
                        }
                    }
                };
                if full_restart {
                    if !is_first {
                        pixels.as_mut().copy_from_slice(below.as_raw());
                    }
                } else {
                    // Restore only the affected rect from `below` and repaint
                    // the active layer (plus any transitively overlapping upper layers).
                    let row_bytes = uw as usize * 4;
                    for row in uy..uy + uh {
                        let start = (row as usize * canvas_w as usize + ux as usize) * 4;
                        pixels.as_mut()[start..start + row_bytes]
                            .copy_from_slice(&below.as_raw()[start..start + row_bytes]);
                    }
                }
                let pixels = crate::editor_render::paint_elements_over(
                    painted,
                    pixels,
                    &self.assets,
                    text_ctx,
                )?;
                (
                    Arc::new(pixels),
                    Some(PreviewDamage {
                        since,
                        rect: (ux, uy, uw, uh),
                    }),
                )
            }
        };

        self.gesture_preview = Some(GesturePreview {
            base: current.clone(),
            layer_index,
            below,
            pixels: next_pixels.clone(),
            spare,
            last_rect: new_rect,
            upper_reaches,
            last_document: document.clone(),
            last_text_bounds: text_bounds.clone(),
            last_outlines: selection_outlines.clone(),
        });

        Ok(Some(DrawingPreview {
            pixels: next_pixels,
            text_bounds,
            selection_outlines,
            guides,
            damage,
        }))
    }

    pub fn execute(&mut self, request: Request) -> Result<(), String> {
        // Any request ends a brush or gesture preview; PaintImageBackground can
        // reuse its incrementally painted stroke and frame on mouse-up, and
        // layer transforms whose commit matches the last preview adopt its frame.
        let retained_brush = self.brush.take();
        let retained_gesture = self.gesture_preview.take();
        self.drag_cache = None;
        if self.text_input.is_some() {
            match request {
                Request::Snapshot => return Ok(()),
                Request::UpdateTextInput { input_id, text } => {
                    return self.update_text_input(&input_id, text);
                }
                Request::FinishTextInput { input_id, commit } => {
                    return self.finish_text_input(&input_id, commit);
                }
                Request::BeginTextInput { .. } => {
                    return Err(
                        "Finish or cancel the active text input before beginning another.".into(),
                    );
                }
                _ => return self.require_finished_text_input(),
            }
        }
        let request = match request {
            Request::Snapshot => return Ok(()),
            Request::BeginTextInput { input_id, target } => {
                return self.begin_text_input(input_id, target);
            }
            Request::UpdateTextInput { .. } | Request::FinishTextInput { .. } => {
                return Err("The text input token is stale.".into());
            }
            Request::SaveDraft { updated_at_ms } => return self.save_draft(updated_at_ms),
            Request::AutosaveDraft { updated_at_ms } => return self.autosave_draft(updated_at_ms),
            Request::DiscardDraft => return self.discard_draft(),
            Request::CopyLayer { id } => {
                let element = self
                    .history
                    .current()
                    .elements
                    .iter()
                    .find(|element| element.base().id == id)
                    .ok_or("The selected layer no longer exists.")?;
                let mut copied_assets = BTreeMap::new();
                if let Element::Image(image) = element {
                    if let Some(pixels) = self.assets.get(&image.src) {
                        copied_assets.insert(image.src.clone(), pixels.clone());
                    }
                    if let OptionalNullable::Value(original) = &image.original_src
                        && let Some(pixels) = self.assets.get(original)
                    {
                        copied_assets.insert(original.clone(), pixels.clone());
                    }
                }
                self.layer_clipboard = Some(Arc::new(CopiedLayer {
                    scope: self.clipboard_scope.clone(),
                    element: element.clone(),
                    assets: copied_assets,
                    paste_count: AtomicU32::new(0),
                }));
                self.prune_unreferenced_assets();
                return Ok(());
            }
            Request::RemoveImageBackground {
                point,
                tolerance,
                contiguous,
            } => {
                return self.remove_image_background(point, tolerance, contiguous);
            }
            Request::PaintImageBackground {
                points,
                size,
                softness,
                mode,
            } => {
                return self.paint_image_background(points, size, softness, mode, retained_brush);
            }
            request @ (Request::MergeDown { .. }
            | Request::MergeVisible { .. }
            | Request::Flatten { .. }) => return self.combine_layers(request),
            edit => edit,
        };
        let (request, live_key) = match request {
            Request::Live { key, request } => {
                if !matches!(*request, Request::Layer { .. } | Request::EditText { .. }) {
                    return Err("Only layer and text edits can be live.".into());
                }
                (*request, Some(key))
            }
            request => (request, None),
        };
        let request = match request {
            Request::PasteLayer { new_id, after_id } => Request::PasteRetainedLayer {
                clipboard: self.copied_layer().ok_or("No copied layer is available.")?,
                new_id,
                after_id,
            },
            request => request,
        };
        let pasted_clipboard = match &request {
            Request::PasteRetainedLayer { clipboard, .. } => Some(clipboard.clone()),
            _ => None,
        };
        let metadata_only = matches!(
            &request,
            Request::Layer {
                edit: LayerEdit::Lock { .. } | LayerEdit::Rename { .. },
                ..
            }
        );
        enum HistoryAction {
            Undo,
            Redo,
            Commit(Document),
        }
        let action = match request {
            Request::Snapshot
            | Request::BeginTextInput { .. }
            | Request::UpdateTextInput { .. }
            | Request::FinishTextInput { .. }
            | Request::SaveDraft { .. }
            | Request::AutosaveDraft { .. }
            | Request::DiscardDraft
            | Request::RemoveImageBackground { .. }
            | Request::PaintImageBackground { .. }
            | Request::Live { .. } => unreachable!(),
            Request::Undo => {
                self.live = None;
                HistoryAction::Undo
            }
            Request::Redo => {
                self.live = None;
                HistoryAction::Redo
            }
            Request::Commit { document } => HistoryAction::Commit(document),
            Request::SetBackground { color } => {
                let mut document = self.history.current().clone();
                document.background = color;
                HistoryAction::Commit(document)
            }
            Request::CreateClosedShape { create } => {
                let mut document = self.history.current().clone();
                document.create_closed_shape(create)?;
                HistoryAction::Commit(document)
            }
            Request::CreateOpenShape { create } => {
                let mut document = self.history.current().clone();
                document.create_open_shape(create)?;
                HistoryAction::Commit(document)
            }
            Request::CreateFreehandPath { create } => {
                let mut document = self.history.current().clone();
                document.create_freehand_path(create)?;
                HistoryAction::Commit(document)
            }
            Request::CreateText { create } => {
                let mut document = self.history.current().clone();
                prepare_text_create(&mut document, create, self.fonts.as_mut())?;
                HistoryAction::Commit(document)
            }
            Request::EditText { id, patch } => {
                let mut document = self.history.current().clone();
                let element = document
                    .elements
                    .iter_mut()
                    .find(|e| e.base().id == id)
                    .ok_or("The selected layer no longer exists.")?;
                let Element::Text(element) = element else {
                    return Err("The selected layer is not text.".into());
                };
                // Shipping property edits apply even to hidden/locked layers.
                let refit = patch.apply(element)?;
                let fonts = self
                    .fonts
                    .as_mut()
                    .ok_or("Text requires explicit font bytes.")?;
                let prev_font_count = fonts.assets.files.len();
                fonts.pin(&element.font_family)?;
                if fonts.assets.files.len() != prev_font_count {
                    self.persisted_fonts.clear();
                }
                let (renderer, families) = fonts.renderer_and_families()?;
                let (fitted, _) = prepare_text_edit(element, refit, renderer, families)?;
                *element = fitted;
                HistoryAction::Commit(document)
            }
            Request::Layer { id, edit } => {
                let mut document = self.history.current().clone();
                document.edit_layer_with_geometry(&id, edit, true, &mut |text| {
                    self.fonts
                        .as_mut()
                        .ok_or("Text requires explicit font bytes.")?
                        .bounds(text)
                })?;
                HistoryAction::Commit(document)
            }
            Request::PasteRetainedLayer {
                clipboard,
                new_id,
                after_id,
            } => {
                if !Arc::ptr_eq(&clipboard.scope, &self.clipboard_scope) {
                    return Err("The copied layer belongs to a closed or reset editor.".into());
                }
                let mut document = self.history.current().clone();
                if new_id.is_empty()
                    || document
                        .elements
                        .iter()
                        .any(|element| element.base().id == new_id)
                {
                    return Err("A pasted layer needs a new nonempty identifier.".into());
                }
                let offset = 24. * f64::from(clipboard.paste_count.load(Ordering::Relaxed) + 1);
                let pasted = clipboard.element.copied_layer(new_id, offset)?;
                let insertion = after_id
                    .as_deref()
                    .and_then(|id| {
                        document
                            .elements
                            .iter()
                            .position(|element| element.base().id == id)
                    })
                    .map_or(document.elements.len(), |index| index + 1);
                document.elements.insert(insertion, pasted);
                HistoryAction::Commit(document)
            }
            Request::CopyLayer { .. } | Request::PasteLayer { .. } => unreachable!(),
            Request::MergeDown { .. } | Request::MergeVisible { .. } | Request::Flatten { .. } => {
                unreachable!()
            }
            Request::Crop { rect } => {
                if ![rect.x, rect.y, rect.width, rect.height]
                    .into_iter()
                    .all(f64::is_finite)
                    || rect.width <= 0.
                    || rect.height <= 0.
                {
                    return Err("Crop geometry must be finite with positive dimensions.".into());
                }
                let mut document = self.history.current().clone();
                document.crop(rect);
                HistoryAction::Commit(document)
            }
            Request::ResizeCanvas { width, height } => {
                if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
                    return Err("Canvas dimensions must be finite and positive.".into());
                }
                let mut document = self.history.current().clone();
                document.resize_canvas(width, height);
                HistoryAction::Commit(document)
            }
            Request::TrimCanvas => {
                let mut document = self.history.current().clone();
                document.trim_to_content_with(&mut |text| {
                    self.fonts
                        .as_mut()
                        .ok_or("Text requires explicit font bytes.")?
                        .bounds(text)
                })?;
                HistoryAction::Commit(document)
            }
        };
        let candidate: &Document = match &action {
            HistoryAction::Undo => match self.history.peek_undo() {
                Some(doc) => doc,
                None => return Ok(()),
            },
            HistoryAction::Redo => match self.history.peek_redo() {
                Some(doc) => doc,
                None => return Ok(()),
            },
            HistoryAction::Commit(doc) => doc,
        };
        if candidate == self.history.current() {
            return Ok(());
        }
        let amends = live_key.as_ref().is_some_and(|key| {
            self.history.undo_len() > 0
                && self.live.as_ref().is_some_and(|(live, document)| {
                    live == key && document == self.history.current()
                })
        });
        // Rebuild images that undo or redo shows again from their kept
        // difference. If a retained clipboard entry refers to an asset pruned
        // after its original layer fell out of undo/redo, restore it for this
        // paste.
        let mut restored_assets = None;
        if sources(candidate)
            .into_iter()
            .any(|source| !self.assets.contains_key(source))
        {
            let mut assets = self.assets.clone();
            if let Some(clipboard) = &pasted_clipboard {
                for (key, pixels) in &clipboard.assets {
                    assets.entry(key.clone()).or_insert_with(|| pixels.clone());
                }
            }
            for source in sources(candidate) {
                if !assets.contains_key(source)
                    && let Some(image) = self.decoded_asset(source)
                {
                    assets.insert(source.to_owned(), image);
                }
            }
            restored_assets = Some(assets);
        }
        let active_assets = restored_assets.as_ref().unwrap_or(&self.assets);
        // Check even hidden/original image references: a later save or unhide
        // must not turn a successful edit into a missing-asset draft.
        for source in sources(candidate) {
            if !active_assets.contains_key(source) {
                return Err(format!("The editor does not own image asset {source}."));
            }
        }
        // Lock and Rename change only metadata on an already validated frame.
        // Keep command validation, history and persistence on their normal path.
        let frame = if metadata_only {
            self.frame.clone()
        } else if let Some(cached) = retained_gesture
            && cached.last_document == *candidate
        {
            DrawingPreview {
                pixels: cached.pixels,
                text_bounds: cached.last_text_bounds,
                selection_outlines: cached.last_outlines,
                guides: Vec::new(),
                damage: None,
            }
        } else {
            prepare_frame(candidate, active_assets, self.fonts.as_mut())?
        };
        // Rendering/validation failure leaves both the undo stacks and frame
        // unchanged. Hosts never receive a half-applied edit.
        if let Some(assets) = restored_assets {
            self.assets = assets;
        }
        match action {
            HistoryAction::Undo => {
                self.history.undo();
            }
            HistoryAction::Redo => {
                self.history.redo();
            }
            HistoryAction::Commit(document) => {
                if amends {
                    self.history.amend(document);
                } else {
                    self.history.commit(document);
                }
            }
        }
        self.frame = frame;
        self.live = live_key.map(|key| (key, self.history.current().clone()));
        if let Some(clipboard) = pasted_clipboard {
            clipboard.paste_count.fetch_add(1, Ordering::Relaxed);
        }
        self.prune_unreferenced_assets();
        if !metadata_only {
            crate::editor_render::retain_oriented_assets_in_use(
                self.history.current(),
                &self.assets,
            );
        }
        Ok(())
    }

    /// Retain the published copied layer before another command can replace it.
    pub fn copied_layer(&self) -> Option<Arc<CopiedLayer>> {
        self.layer_clipboard.clone()
    }

    fn autosave_draft(&mut self, updated_at_ms: u64) -> Result<(), String> {
        let document = self.history.current();
        if self.baseline.as_ref() == Some(document) {
            // Back to the unedited capture: shipping keeps no draft for it.
            editor_draft::discard(&self.drafts_root, &self.artifact_id)
                .map_err(|error| error.to_string())?;
            self.persisted = document.clone();
            self.persisted_assets.clear();
            self.persisted_fonts.clear();
            self.persisted_render = None;
            self.has_draft = false;
            self.prune_unreferenced_assets();
            return Ok(());
        }
        self.save_draft(updated_at_ms)
    }

    fn save_draft(&mut self, updated_at_ms: u64) -> Result<(), String> {
        match self.write_draft(updated_at_ms) {
            // The draft folder changed underneath us: resend every image.
            Err(error) if error.contains(editor_draft::ASSET_MISSING) => {
                self.persisted_assets.clear();
                self.persisted_fonts.clear();
                self.persisted_render = None;
                self.write_draft(updated_at_ms)
            }
            result => result,
        }
    }

    fn write_draft(&mut self, updated_at_ms: u64) -> Result<(), String> {
        let document = self.history.current();
        let mut total = 0;
        let mut assets = Vec::new();
        for source in sources(document) {
            let png = if self.persisted_assets.contains(source) {
                None
            } else {
                // On the first autosave of an unedited capture, reuse the
                // original PNG bytes from disk instead of re-encoding 4K RGBA.
                let png = match &self.original_source {
                    Some((original, stamp))
                        if original == source
                            && file_stamp(&self.original_path).as_ref() == Some(stamp) =>
                    {
                        read_bounded(&self.original_path, editor_draft::MAX_IMAGE_BYTES as u64)
                            .ok()
                            .filter(|bytes| !bytes.is_empty())
                    }
                    _ => None,
                };
                let png = match png {
                    Some(bytes) => bytes,
                    None => captures_history::encode_png(&self.assets[source])
                        .map_err(|error| error.to_string())?,
                };
                total += png.len();
                if total > 80 * 1024 * 1024 {
                    return Err("Unsaved edits are too large to keep as a draft.".into());
                }
                Some(png)
            };
            assets.push(editor_draft::AssetInput {
                id: asset_id(source)?.into(),
                png,
            });
        }
        let draft_fonts = self
            .fonts
            .as_ref()
            .filter(|_| {
                document
                    .elements
                    .iter()
                    .any(|element| matches!(element, Element::Text(_)))
            })
            .map(|fonts| &fonts.assets);
        editor_draft::save_with_verified_fonts(
            &self.drafts_root,
            editor_draft::SaveRequest {
                artifact_id: self.artifact_id.clone(),
                document: serde_json::to_value(document).map_err(|error| error.to_string())?,
                assets,
                updated_at_ms,
            },
            draft_fonts,
            Some(&self.persisted_fonts),
        )
        .map_err(|error| error.to_string())?;
        if let Some(fonts) = draft_fonts {
            self.persisted_fonts = fonts.files.keys().cloned().collect();
        } else {
            self.persisted_fonts.clear();
        }
        // Mini preview and History drags export the edited image from here.
        let render_current = self
            .persisted_render
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .is_some_and(|saved| Arc::ptr_eq(&saved, &self.frame.pixels))
            && editor_draft::render_path(&self.drafts_root, &self.artifact_id).is_some();
        if !render_current {
            // The host's export estimate usually encoded this frame already.
            // Keep the slot populated so a subsequent Save/Copy or format toggle
            // on the same frame reuses it too.
            let png = match crate::editor_export::cached_lossless_png(&self.frame.pixels) {
                Some(png) => png,
                None => {
                    let png = captures_history::encode_png(&self.frame.pixels)
                        .map_err(|error| error.to_string())?;
                    crate::editor_export::store_lossless_png(&self.frame.pixels, png)
                }
            };
            editor_draft::save_render(&self.drafts_root, &self.artifact_id, &png)
                .map_err(|error| error.to_string())?;
            self.persisted_render = Some(Arc::downgrade(&self.frame.pixels));
        }
        self.persisted_assets = sources(document).into_iter().map(str::to_owned).collect();
        self.persisted = document.clone();
        self.has_draft = true;
        self.prune_unreferenced_assets();
        Ok(())
    }

    fn discard_draft(&mut self) -> Result<(), String> {
        // Do not retain a second full-size original alongside a restored draft.
        // Prepare the replacement before deleting anything; a missing original
        // must not destroy the only surviving draft.
        let mut assets = BTreeMap::new();
        let original_stamp = file_stamp(&self.original_path);
        let original = original_document(
            &self.original_path,
            self.source_artifact_id
                .as_deref()
                .unwrap_or(&self.artifact_id),
            &mut assets,
        )?;
        let original_source = sources(&original)
            .into_iter()
            .next()
            .map(str::to_owned)
            .zip(original_stamp);
        let frame = prepare_frame(&original, &assets, self.fonts.as_mut())?;
        editor_draft::discard(&self.drafts_root, &self.artifact_id)
            .map_err(|error| error.to_string())?;
        self.history = DocumentHistory::new(original.clone());
        self.baseline = Some(original.clone());
        self.persisted = original;
        self.persisted_assets.clear();
        self.persisted_fonts.clear();
        self.original_source = original_source;
        self.persisted_render = None;
        self.assets = assets;
        self.cold.clear();
        crate::editor_render::prune_oriented_asset_cache();
        self.frame = frame;
        self.has_draft = false;
        self.layer_clipboard = None;
        self.clipboard_scope = Arc::new(());
        Ok(())
    }
}

/// The unfitted layer a Text click creates: the size/preset rules, eight-em
/// composing width and centred Box placement. Hosts may use it to draw their
/// inline editor before the session accepts the input.
pub fn new_text_element(id: String, create: &TextCreate) -> Result<TextElement, String> {
    if !(8. ..=512.).contains(&create.font_size) {
        return Err("Text property size must be between 8 and 512.".into());
    }
    let preset = create
        .style_preset
        .as_deref()
        .map(|id| {
            crate::editor_text::TEXT_STYLE_PRESETS
                .iter()
                .find(|preset| preset.id == id)
                .copied()
                .ok_or_else(|| format!("Unknown text style preset: {id}"))
        })
        .transpose()?;
    let font_family = preset
        .map(|preset| preset.font_family)
        .unwrap_or(&create.font_family);
    let width = (create.font_size * 8.).round();
    let centered =
        preset.is_some_and(|preset| matches!(preset.id, "box" | "mono-box" | "rounded-box"));
    Ok(TextElement {
        base: ElementBase {
            id,
            x: create.point.x - if centered { width / 2. } else { 0. },
            y: create.point.y,
            rotation: None,
            locked: false,
            visible: true,
            opacity: 100.,
            blend_mode: "source-over".into(),
        },
        text: create.text.clone(),
        font_size: create.font_size,
        width,
        auto_width: Some(true),
        font_family: font_family.into(),
        bold: true,
        italic: false,
        align: if centered { "center" } else { "left" }.into(),
        color: if centered {
            "#ffffff".into()
        } else {
            create.color.clone()
        },
        background: centered.then(|| create.color.clone()),
        outlined: preset.is_some_and(|preset| preset.outlined),
        rounded_background: preset.is_some_and(|preset| preset.rounded_background),
        drop_shadow: create.drop_shadow,
        // Clamp a customized shadow through the shared resolver, as edits do.
        drop_shadow_style: create.drop_shadow_style.as_ref().map(|shadow| {
            ElementStyle {
                drop_shadow_style: Some(shadow.clone()),
                ..ElementStyle::default()
            }
            .resolved_drop_shadow_style()
        }),
        extra: Default::default(),
    })
}

fn prepare_text_create(
    document: &mut Document,
    create: TextCreate,
    fonts: Option<&mut SessionFonts>,
) -> Result<(String, bool, (f64, f64)), String> {
    let id = fresh_id(|id| {
        document
            .elements
            .iter()
            .any(|element| element.base().id == id)
    });
    let element = new_text_element(id.clone(), &create)?;
    let fonts = fonts.ok_or("Text requires explicit font bytes.")?;
    fonts.pin(&element.font_family)?;
    if create.style_preset.is_some() && !fonts.assets.families.contains_key(&element.font_family) {
        return Err(format!(
            "Text style requires unavailable font family: {}",
            element.font_family
        ));
    }
    let (renderer, families) = fonts.renderer_and_families()?;
    let (fitted, created_bounds) = prepare_text_edit(&element, true, renderer, families)?;
    let element = Element::Text(fitted);
    // Shipping: fully off-canvas text still grows the document so the label
    // is not lost, as new shapes, strokes and imports do.
    let bounds = element.painted_bounds_with(&mut |_| Ok(created_bounds))?;
    document.elements.push(element);
    let mut expanded = false;
    let mut origin_shift = (0., 0.);
    if fully_outside_canvas(bounds, document.width, document.height) {
        let before_size = (document.width, document.height);
        let before_origin = {
            let base = document.elements.last().expect("pushed text").base();
            (base.x, base.y)
        };
        document.expand_canvas_to_fit_with(&id, &mut |text| {
            if text.base.id == id {
                Ok(created_bounds)
            } else {
                fonts.bounds(text)
            }
        })?;
        let after = document.elements.last().expect("pushed text").base();
        origin_shift = (after.x - before_origin.0, after.y - before_origin.1);
        expanded = (document.width, document.height) != before_size || origin_shift != (0., 0.);
    }
    Ok((id, expanded, origin_shift))
}

/// Where an imported or dropped image lands relative to its target.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportPlacement {
    Top,
    Right,
    Bottom,
    Left,
    Stack,
}

impl ImportPlacement {
    /// Shipping `imageDropLabel`: short, similar-length toast copy.
    #[must_use]
    pub fn drop_label(self) -> &'static str {
        match self {
            Self::Stack => "Place on top",
            Self::Top => "Place above",
            Self::Right => "Place right",
            Self::Left => "Place left",
            Self::Bottom => "Place below",
        }
    }
}

/// Shipping drop toast before any placement is known.
pub const DROP_IMAGE: &str = "Drop image";
/// Error when a drop carries no image the native decoders accept.
pub const DROP_UNSUPPORTED: &str = "Drop PNG, JPEG, WebP, TIFF, GIF, BMP, or SVG image files.";

/// True for file names the native import decoders accept.
#[must_use]
pub fn is_supported_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "tif" | "tiff" | "gif" | "bmp" | "svg"
            )
        })
}

/// Live placement guide while an image file is dragged over the canvas.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ImageDropGuide {
    pub placement: ImportPlacement,
    pub label: &'static str,
    /// Image (or canvas) the drop snaps against, in document coordinates.
    pub target: Rect,
    /// The drop sample; without a pointer sample, the target's bottom center.
    pub point: Point,
    /// Stack snap-light footprint under the pointer.
    pub focus: Rect,
}

/// Shipping `imageDropGuideAtPoint` / `defaultImageDropGuide`. Passing the
/// same `point` to [`ImportImage`] places the image where the guide shows.
#[must_use]
pub fn image_drop_guide(
    document: &Document,
    selected_id: Option<&str>,
    point: Option<Point>,
) -> ImageDropGuide {
    let (target, placement, sample) = import_placement(document, selected_id, point);
    let point = sample.unwrap_or(Point {
        x: target.x + target.width / 2.,
        y: target.y + target.height,
    });
    ImageDropGuide {
        placement,
        label: placement.drop_label(),
        target,
        point,
        focus: stack_drop_light_focus(point, target),
    }
}

/// Shipping `stackDropLightFocusAtPoint`: the estimated drag-preview footprint.
fn stack_drop_light_focus(point: Point, target: Rect) -> Rect {
    let short_side = target.width.min(target.height).max(1.);
    let width = (short_side * 0.32)
        .min(target.width * 0.36)
        .clamp(72., 260.);
    let height = (width * 0.78).min(target.height * 0.36).clamp(54., 200.);
    let min_x = target.x - width * 0.2;
    let max_x = target.x + target.width - width * 0.8;
    let min_y = target.y - height * 0.2;
    let max_y = target.y + target.height - height * 0.8;
    Rect {
        x: if min_x <= max_x {
            (point.x - width / 2.).clamp(min_x, max_x)
        } else {
            target.x + (target.width - width) / 2.
        },
        y: if min_y <= max_y {
            (point.y - height / 2.).clamp(min_y, max_y)
        } else {
            target.y + (target.height - height) / 2.
        },
        width,
        height,
    }
}

fn fresh_id(mut exists: impl FnMut(&str) -> bool) -> String {
    loop {
        let id = uuid::Uuid::new_v4().to_string();
        if !exists(&id) {
            return id;
        }
    }
}

fn retained_asset_pixels(
    assets: &BTreeMap<String, Arc<RgbaImage>>,
    cold: &BTreeMap<String, ColdAsset>,
) -> Result<u64, String> {
    let images = assets
        .values()
        .map(|image| u64::from(image.width()) * u64::from(image.height()));
    // A kept difference counts its compressed bytes at four a pixel.
    let patches = cold
        .values()
        .map(|cold| (cold.compressed.len() as u64).div_ceil(4));
    images.chain(patches).try_fold(0_u64, |total, pixels| {
        total
            .checked_add(pixels)
            .ok_or_else(|| "Editor images exceed the total decoded-pixel limit.".into())
    })
}

fn validate_import_dimensions(width: u32, height: u32, retained: u64) -> Result<(), String> {
    let pixels = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > MAX_RENDER_DIMENSION
        || height > MAX_RENDER_DIMENSION
        || pixels > MAX_RENDER_PIXELS.saturating_sub(retained)
    {
        return Err("Editor images exceed the dimension or total decoded-pixel limit.".into());
    }
    Ok(())
}

fn import_placement(
    document: &Document,
    selected_id: Option<&str>,
    point: Option<Point>,
) -> (Rect, ImportPlacement, Option<Point>) {
    let target = resolve_import_target(document, selected_id, point);
    match point {
        Some(point) => (target, placement_at_point(point, target), Some(point)),
        None => (
            target,
            ImportPlacement::Bottom,
            Some(Point {
                x: target.x + target.width / 2.,
                y: target.y + target.height,
            }),
        ),
    }
}

fn resolve_import_target(
    document: &Document,
    selected_id: Option<&str>,
    point: Option<Point>,
) -> Rect {
    let canvas = Rect {
        x: 0.,
        y: 0.,
        width: document.width,
        height: document.height,
    };
    let visible_images = || {
        document.elements.iter().filter_map(|element| {
            let Element::Image(image) = element else {
                return None;
            };
            image.base.visible.then_some(image)
        })
    };
    if let Some(point) = point {
        if let Some(bounds) = visible_images().rev().find_map(|image| {
            let bounds = image_bounds(image);
            (point.x >= bounds.x
                && point.x <= bounds.x + bounds.width
                && point.y >= bounds.y
                && point.y <= bounds.y + bounds.height)
                .then_some(bounds)
        }) {
            return bounds;
        }
        return visible_images()
            .rev()
            .map(image_bounds)
            .min_by(|left, right| {
                distance_to_rect(point, *left).total_cmp(&distance_to_rect(point, *right))
            })
            .unwrap_or(canvas);
    }
    if let Some(selected_id) = selected_id
        && let Some(bounds) = visible_images()
            .find(|image| image.base.id == selected_id)
            .map(image_bounds)
    {
        return bounds;
    }
    visible_images().next_back().map_or(canvas, image_bounds)
}

fn distance_to_rect(point: Point, rect: Rect) -> f64 {
    let delta_x = if point.x < rect.x {
        rect.x - point.x
    } else if point.x > rect.x + rect.width {
        point.x - (rect.x + rect.width)
    } else {
        0.
    };
    let delta_y = if point.y < rect.y {
        rect.y - point.y
    } else if point.y > rect.y + rect.height {
        point.y - (rect.y + rect.height)
    } else {
        0.
    };
    delta_x.hypot(delta_y)
}

fn placement_at_point(point: Point, target: Rect) -> ImportPlacement {
    let relative_x = point.x - target.x;
    let relative_y = point.y - target.y;
    let inside = relative_x >= 0.
        && relative_y >= 0.
        && relative_x <= target.width
        && relative_y <= target.height;
    if inside && target.width > 0. && target.height > 0. {
        let edge_band_x = target.width * 0.22;
        let edge_band_y = target.height * 0.22;
        if edge_band_x * 2. < target.width
            && edge_band_y * 2. < target.height
            && relative_x >= edge_band_x
            && relative_x <= target.width - edge_band_x
            && relative_y >= edge_band_y
            && relative_y <= target.height - edge_band_y
        {
            return ImportPlacement::Stack;
        }
    }
    [
        (ImportPlacement::Top, (point.y - target.y).abs()),
        (
            ImportPlacement::Right,
            (point.x - (target.x + target.width)).abs(),
        ),
        (
            ImportPlacement::Bottom,
            (point.y - (target.y + target.height)).abs(),
        ),
        (ImportPlacement::Left, (point.x - target.x).abs()),
    ]
    .into_iter()
    .min_by(|left, right| left.1.total_cmp(&right.1))
    .expect("four image edges")
    .0
}

fn position_imported_image(
    natural_width: u32,
    natural_height: u32,
    document_width: f64,
    document_height: f64,
    target: Rect,
    placement: ImportPlacement,
    point: Option<Point>,
) -> Rect {
    let natural_width = f64::from(natural_width).max(1.);
    let natural_height = f64::from(natural_height).max(1.);
    let scale = if placement == ImportPlacement::Stack {
        ((document_width * 0.65).max(160.) / natural_width)
            .min((document_height * 0.65).max(120.) / natural_height)
            .min(1.)
    } else {
        1.
    };
    let width = js_round(natural_width * scale).max(1.);
    let height = js_round(natural_height * scale).max(1.);
    let center = point.unwrap_or(Point {
        x: target.x + target.width / 2.,
        y: target.y + target.height / 2.,
    });
    let mut rect = Rect {
        x: js_round(center.x - width / 2.).max(0.),
        y: js_round(center.y - height / 2.).max(0.),
        width,
        height,
    };
    match placement {
        ImportPlacement::Stack => {
            rect.x = js_round(center.x - width / 2.);
            rect.y = js_round(center.y - height / 2.);
        }
        ImportPlacement::Top => {
            rect.x = js_round(target.x + (target.width - width) / 2.);
            rect.y = js_round(target.y - height);
        }
        ImportPlacement::Right => {
            rect.x = js_round(target.x + target.width);
            rect.y = js_round(target.y + (target.height - height) / 2.);
        }
        ImportPlacement::Left => {
            rect.x = js_round(target.x - width);
            rect.y = js_round(target.y + (target.height - height) / 2.);
        }
        ImportPlacement::Bottom => {
            rect.x = js_round(target.x + (target.width - width) / 2.);
            rect.y = js_round(target.y + target.height);
        }
    }
    rect
}

fn js_round(value: f64) -> f64 {
    let lower = value.floor();
    if value - lower < 0.5 {
        lower
    } else {
        lower + 1.
    }
}

fn fully_outside_canvas(bounds: Rect, width: f64, height: f64) -> bool {
    const EPSILON: f64 = 0.5;
    !(bounds.x + bounds.width > EPSILON
        && width > bounds.x + EPSILON
        && bounds.y + bounds.height > EPSILON
        && height > bounds.y + EPSILON)
}

fn expand_document_for_element(document: &mut Document, mut element: Element, padding: f64) {
    let Element::Image(image) = &element else {
        unreachable!("image import creates an image element")
    };
    let bounds = image_bounds(image);
    let shift_x = (-bounds.x).ceil().max(0.);
    let shift_y = (-bounds.y).ceil().max(0.);
    element.translate(shift_x, shift_y);
    let Element::Image(shifted) = &element else {
        unreachable!("translated import remains an image")
    };
    let shifted_bounds = image_bounds(shifted);
    document.width =
        (document.width + shift_x).max((shifted_bounds.x + shifted_bounds.width + padding).ceil());
    document.height = (document.height + shift_y)
        .max((shifted_bounds.y + shifted_bounds.height + padding).ceil());
    document.translate(shift_x, shift_y);
    document.elements.push(element);
}

fn original_document(
    path: &Path,
    artifact_id: &str,
    assets: &mut BTreeMap<String, Arc<RgbaImage>>,
) -> Result<Document, String> {
    let mut remaining_pixels = MAX_RENDER_PIXELS;
    let image = decode_png(path, &mut remaining_pixels)?;
    let source = format!("{ASSET_PREFIX}{}", uuid::Uuid::new_v4());
    let document = Document::new_capture(
        &source,
        f64::from(image.width()),
        f64::from(image.height()),
        Some(artifact_id.into()),
    );
    assets.insert(source, Arc::new(image));
    Ok(document)
}

fn sources(document: &Document) -> BTreeSet<&str> {
    let mut sources = BTreeSet::new();
    for element in &document.elements {
        if let Element::Image(image) = element {
            sources.insert(image.src.as_str());
            if let OptionalNullable::Value(source) = &image.original_src {
                sources.insert(source.as_str());
            }
        }
    }
    sources
}

fn asset_id(source: &str) -> Result<&str, String> {
    source
        .strip_prefix(ASSET_PREFIX)
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 80
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
        .ok_or_else(|| "Draft images must refer to owned draft assets.".into())
}

/// A file's length and modification time, to notice it was replaced.
type FileStamp = (u64, std::time::SystemTime);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

fn read_bounded(path: &Path, maximum: u64) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let len = file.metadata().map_err(|error| error.to_string())?.len();
    if len > maximum {
        return Err("Editor input exceeds its size limit.".into());
    }
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    file.take(maximum + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > maximum {
        return Err("Editor input exceeds its size limit.".into());
    }
    Ok(bytes)
}

fn decode_png(path: &Path, remaining_pixels: &mut u64) -> Result<RgbaImage, String> {
    let bytes = read_bounded(path, editor_draft::MAX_IMAGE_BYTES as u64)?;
    let mut decoder = png::Decoder::new(Cursor::new(&bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    if let Ok(mut reader) = decoder.read_info() {
        let (width, height) = (reader.info().width, reader.info().height);
        let pixels = u64::from(width) * u64::from(height);
        if width == 0
            || height == 0
            || width > MAX_RENDER_DIMENSION
            || height > MAX_RENDER_DIMENSION
            || pixels > *remaining_pixels
        {
            return Err("Editor images exceed the dimension or total decoded-pixel limit.".into());
        }
        if reader.info().bit_depth == png::BitDepth::Eight
            && matches!(
                reader.info().color_type,
                png::ColorType::Rgb | png::ColorType::Rgba | png::ColorType::Indexed
            )
            && reader.output_color_type() == (png::ColorType::Rgba, png::BitDepth::Eight)
            && let Some(size) = reader.output_buffer_size()
        {
            let mut buf = vec![0_u8; size];
            let info = reader
                .next_frame(&mut buf)
                .map_err(|error| error.to_string())?;
            buf.truncate(info.buffer_size());
            let image = RgbaImage::from_raw(info.width, info.height, buf)
                .ok_or_else(|| "Editor PNG dimensions did not match decoded pixels.".to_owned())?;
            *remaining_pixels -= pixels;
            return Ok(image);
        }
    }
    let decoder = ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Png)
        .into_decoder()
        .map_err(|error| error.to_string())?;
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > MAX_RENDER_DIMENSION
        || height > MAX_RENDER_DIMENSION
        || pixels > *remaining_pixels
    {
        return Err("Editor images exceed the dimension or total decoded-pixel limit.".into());
    }
    let image = DynamicImage::from_decoder(decoder)
        .map_err(|error| error.to_string())?
        .into_rgba8();
    *remaining_pixels -= pixels;
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ImportFixture {
        name: String,
        document: Document,
        selected_id: Option<String>,
        point: Option<Point>,
        natural: FixtureSize,
        expected: FixtureExpected,
    }

    #[derive(Deserialize)]
    struct FixtureSize {
        width: u32,
        height: u32,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FixtureExpected {
        target: Rect,
        placement: String,
        position: Rect,
        fully_outside: bool,
        output: FixtureOutput,
    }

    #[derive(Deserialize)]
    struct FixtureOutput {
        width: f64,
        height: f64,
        elements: Vec<FixtureElement>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct FixtureElement {
        id: String,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    fn fixture_element(element: &Element) -> FixtureElement {
        let Element::Image(image) = element else {
            panic!("import fixture contains only image layers")
        };
        FixtureElement {
            id: image.base.id.clone(),
            x: image.base.x,
            y: image.base.y,
            width: image.width,
            height: image.height,
        }
    }

    fn assert_rect_close(actual: Rect, expected: Rect, context: &str) {
        for (actual, expected) in [
            (actual.x, expected.x),
            (actual.y, expected.y),
            (actual.width, expected.width),
            (actual.height, expected.height),
        ] {
            assert!(
                (actual - expected).abs() <= 1e-12,
                "{context}: expected {expected}, got {actual}"
            );
        }
    }

    #[test]
    fn placement_and_expansion_match_shipping_typescript_fixture() {
        let fixture: Vec<ImportFixture> =
            serde_json::from_str(include_str!("../tests/editor-import-golden.json")).unwrap();
        for case in fixture {
            let (target, placement, point) =
                import_placement(&case.document, case.selected_id.as_deref(), case.point);
            assert_rect_close(
                target,
                case.expected.target,
                &format!("{} target", case.name),
            );
            assert_eq!(
                placement,
                match case.expected.placement.as_str() {
                    "top" => ImportPlacement::Top,
                    "right" => ImportPlacement::Right,
                    "bottom" => ImportPlacement::Bottom,
                    "left" => ImportPlacement::Left,
                    "stack" => ImportPlacement::Stack,
                    other => panic!("unknown fixture placement {other}"),
                },
                "{} placement",
                case.name
            );
            let bounds = position_imported_image(
                case.natural.width,
                case.natural.height,
                case.document.width,
                case.document.height,
                target,
                placement,
                point,
            );
            assert_eq!(bounds, case.expected.position, "{} position", case.name);
            assert_eq!(
                fully_outside_canvas(bounds, case.document.width, case.document.height),
                case.expected.fully_outside,
                "{} outside",
                case.name
            );
            let mut output = case.document;
            let imported = Element::Image(ImageElement {
                base: ElementBase {
                    id: "new-import".into(),
                    x: bounds.x,
                    y: bounds.y,
                    rotation: None,
                    locked: false,
                    visible: true,
                    opacity: 100.,
                    blend_mode: "source-over".into(),
                },
                source: "imported".into(),
                src: "fixture:new-import".into(),
                original_src: OptionalNullable::Null,
                name: "new-import.png".into(),
                source_artifact_id: None,
                width: bounds.width,
                height: bounds.height,
                natural_width: f64::from(case.natural.width),
                natural_height: f64::from(case.natural.height),
                orientation: None,
                extra: Default::default(),
            });
            if case.expected.fully_outside {
                expand_document_for_element(
                    &mut output,
                    imported,
                    if placement == ImportPlacement::Stack {
                        24.
                    } else {
                        0.
                    },
                );
            } else {
                output.elements.push(imported);
            }
            assert_eq!(
                output.width, case.expected.output.width,
                "{} width",
                case.name
            );
            assert_eq!(
                output.height, case.expected.output.height,
                "{} height",
                case.name
            );
            assert_eq!(
                output
                    .elements
                    .iter()
                    .map(fixture_element)
                    .collect::<Vec<_>>(),
                case.expected.output.elements,
                "{} elements",
                case.name
            );
        }
    }

    #[test]
    fn retained_asset_budget_checks_the_boundary_without_allocating() {
        assert!(validate_import_dimensions(7, 3, MAX_RENDER_PIXELS - 21).is_ok());
        assert!(validate_import_dimensions(7, 3, MAX_RENDER_PIXELS - 20).is_err());
        assert!(validate_import_dimensions(0, 3, 0).is_err());
        assert!(validate_import_dimensions(MAX_RENDER_DIMENSION + 1, 1, 0).is_err());
    }

    #[test]
    fn decode_budget_counts_distinct_assets_and_only_debits_successful_reads() {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("image.png");
        std::fs::write(
            &path,
            captures_history::encode_png(&RgbaImage::new(7, 3)).unwrap(),
        )
        .unwrap();
        let mut budget = 42;
        assert_eq!(decode_png(&path, &mut budget).unwrap().dimensions(), (7, 3));
        assert_eq!(budget, 21);
        assert!(decode_png(&path, &mut budget).is_ok());
        assert_eq!(budget, 0);
        assert!(decode_png(&path, &mut budget).is_err());
        assert_eq!(budget, 0);
        let mut budget = 20;
        assert!(decode_png(&path, &mut budget).is_err());
        assert_eq!(budget, 20);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(read_bounded(&path, bytes.len() as u64).unwrap(), bytes);
        assert!(read_bounded(&path, bytes.len() as u64 - 1).is_err());
    }

    #[test]
    fn undo_keeps_brush_strokes_as_their_bounds_and_rebuilds_them_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let history_root = dir.path().join("history");
        let image = RgbaImage::from_fn(40, 30, |x, y| {
            image::Rgba([(x * 6) as u8, (y * 8) as u8, (x * y) as u8, 255])
        });
        let saved =
            crate::persist_screenshot(&history_root, &image, captures_capture::CaptureMode::Region)
                .unwrap();
        let mut editor = EditorSession::open(OpenRequest {
            history_root,
            drafts_root: dir.path().join("drafts"),
            artifact_id: saved.entry.id,
            source_artifact_id: None,
        })
        .unwrap();
        let mut frames = vec![(*editor.pixels()).clone()];
        // Corners and edges, so a rectangle one pixel short loses pixels.
        let strokes = [
            (39., 29., BrushMode::Erase),
            (0., 0., BrushMode::Erase),
            (20., 15., BrushMode::Erase),
            (1., 1., BrushMode::Restore),
            (0., 29., BrushMode::Erase),
            (39., 0., BrushMode::Erase),
        ];
        for (x, y, mode) in strokes {
            editor
                .execute(Request::PaintImageBackground {
                    points: vec![Point { x, y }],
                    size: 6.,
                    softness: 0.,
                    mode,
                })
                .unwrap();
            frames.push((*editor.pixels()).clone());
            // The original (kept for Restore) and the latest stroke stay decoded.
            assert_eq!(editor.assets.len(), 2);
        }
        let retained = retained_asset_pixels(&editor.assets, &editor.cold).unwrap();
        assert!(retained < 3 * 40 * 30, "{retained} pixels retained");
        for expected in frames.iter().rev().skip(1) {
            editor.execute(Request::Undo).unwrap();
            assert!(*editor.pixels() == *expected);
        }
        for expected in frames.iter().skip(1) {
            editor.execute(Request::Redo).unwrap();
            assert!(*editor.pixels() == *expected);
        }
        // A new edit after undoing drops the redone strokes entirely.
        for _ in 0..3 {
            editor.execute(Request::Undo).unwrap();
        }
        editor
            .execute(Request::SetBackground {
                color: Some("#ffffff".into()),
            })
            .unwrap();
        assert_eq!(editor.assets.len() + editor.cold.len(), 4);
    }

    #[test]
    fn undo_keeps_whole_image_wand_steps_small_and_rebuilds_them_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let history_root = dir.path().join("history");
        // Four colors spread across the whole image, so each wand click below
        // changes a rectangle as large as the image.
        let colors = [[200, 30, 40], [30, 200, 40], [40, 30, 200], [220, 220, 220]];
        let image = RgbaImage::from_fn(120, 80, |x, y| {
            let [red, green, blue] = colors[((x / 3 + y / 2) % 4) as usize];
            image::Rgba([red, green, blue, 255])
        });
        let saved =
            crate::persist_screenshot(&history_root, &image, captures_capture::CaptureMode::Region)
                .unwrap();
        let mut editor = EditorSession::open(OpenRequest {
            history_root,
            drafts_root: dir.path().join("drafts"),
            artifact_id: saved.entry.id,
            source_artifact_id: None,
        })
        .unwrap();
        let mut frames = vec![(*editor.pixels()).clone()];
        for color in 0..3 {
            editor
                .execute(Request::RemoveImageBackground {
                    point: Point {
                        x: f64::from(color * 3) + 0.5,
                        y: 0.5,
                    },
                    tolerance: 0.,
                    contiguous: false,
                })
                .unwrap();
            frames.push((*editor.pixels()).clone());
        }
        assert!(frames.windows(2).all(|pair| pair[0] != pair[1]));
        // Decoded: the current step and the original it started from. Two
        // whole-image steps kept as raw rectangles would add 2 x 9,600 pixels.
        let retained = retained_asset_pixels(&editor.assets, &editor.cold).unwrap();
        assert!(retained < 2 * 9_600 + 4_800, "{retained} pixels retained");
        for expected in frames.iter().rev().skip(1) {
            editor.execute(Request::Undo).unwrap();
            assert!(*editor.pixels() == *expected);
        }
        for expected in frames.iter().skip(1) {
            editor.execute(Request::Redo).unwrap();
            assert!(*editor.pixels() == *expected);
        }
    }

    #[test]
    fn pruned_assets_do_not_leak_and_copied_layer_still_pastes() {
        let dir = tempfile::tempdir().unwrap();
        let history_root = dir.path().join("history");
        let drafts_root = dir.path().join("drafts");
        let image = RgbaImage::from_pixel(32, 32, image::Rgba([10, 20, 30, 255]));
        let saved =
            crate::persist_screenshot(&history_root, &image, captures_capture::CaptureMode::Region)
                .unwrap();
        let mut editor = EditorSession::open(OpenRequest {
            history_root,
            drafts_root,
            artifact_id: saved.entry.id,
            source_artifact_id: None,
        })
        .unwrap();
        assert_eq!(editor.assets.len(), 1);
        let mut retained_copy = None;
        for step in 0..5_u32 {
            let x = 4. + f64::from(step) * 4.;
            editor
                .execute(Request::PaintImageBackground {
                    points: vec![Point { x, y: 8. }],
                    size: 4.,
                    softness: 0.,
                    mode: BrushMode::Erase,
                })
                .unwrap();
            // Original + current stroke (+ copied stroke 0 once copied); previous undone strokes are pruned.
            assert_eq!(editor.assets.len(), if step == 0 { 2 } else { 3 });
            if step == 0 {
                let image_id = editor.visible_document().elements[0].base().id.clone();
                editor.execute(Request::CopyLayer { id: image_id }).unwrap();
                retained_copy = editor.copied_layer();
            }
            editor.execute(Request::Undo).unwrap();
        }
        // Replacing the session clipboard drops stroke 0 from session.assets once a new commit clears redo.
        let image_id = editor.visible_document().elements[0].base().id.clone();
        editor.execute(Request::CopyLayer { id: image_id }).unwrap();
        editor
            .execute(Request::SetBackground { color: None })
            .unwrap();
        assert_eq!(editor.assets.len(), 1);
        // Pasting the earlier retained copy restores its pruned asset from CopiedLayer.
        editor
            .execute(Request::PasteRetainedLayer {
                clipboard: retained_copy.unwrap(),
                new_id: "pasted-after-prune".into(),
                after_id: None,
            })
            .unwrap();
        assert_eq!(editor.visible_document().elements.len(), 2);
        assert_eq!(editor.assets.len(), 2);
    }
}
