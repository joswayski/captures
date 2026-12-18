//! Explicit-font, single-line shaping and CPU rasterization for editor labels.
//!
//! Hosts supply font bytes. A glyph the requested family lacks falls back to
//! the other supplied faces (in the caller's family order), then, only when no
//! supplied face covers it, to optional platform faces, like a browser falling
//! back to system fonts. Glyphs no face covers draw the requested font's
//! missing-glyph box. Paragraph wrapping, plates, shadows, document edits and
//! native input belong to the editor integration, not this primitive. The
//! legacy `Shape::Text` is unchanged.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use cosmic_text::{
    Align, Attrs, Buffer, CacheKey, CacheKeyFlags, Fallback, Family, FontSystem, Metrics,
    PlatformFallback, Shaping, Style, SwashCache, SwashContent, SwashImage, Weight, Wrap, fontdb,
};
use image::{Pixel, Rgba, RgbaImage};
use swash::zeno::{Format, Join, Mask, Origin, Stroke, Vector};
use unicode_script::Script;

use crate::Bounds;

const MAX_LINE_BYTES: usize = 4096;
const MAX_EXTENT: f32 = 16_384.;
const MAX_PIXELS: u64 = 16_777_216;
/// Fixed so shaping does not follow the machine's locale.
const LOCALE: &str = "en-US";

pub struct TextStyle<'a> {
    /// A family name embedded in one of the supplied fonts, not an OS generic.
    pub family: &'a str,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: [u8; 4],
}

pub struct TextLine {
    /// Logical advance, including spaces; distinct from painted ink bounds.
    pub advance: f32,
    /// Baseline in a line box whose height is 1.25 times the type size.
    pub baseline: f32,
    /// Pixel-aligned ink placement relative to the line box's top-left.
    pub bounds: Bounds,
    /// Straight-alpha RGBA. Whitespace-only lines have a zero-size bitmap.
    pub pixels: RgbaImage,
}

/// Cached variant of [`TextLine`] sharing its rendered bitmap across frames.
#[derive(Clone)]
pub struct SharedTextLine {
    pub advance: f32,
    pub baseline: f32,
    pub bounds: Bounds,
    pub pixels: Arc<RgbaImage>,
}

/// Faces consulted only for glyphs that no supplied face covers. They are never
/// requested by name, persisted or copied anywhere; results that use them depend
/// on the faces present, as shipping's browser fallback does.
#[derive(Clone, Default)]
pub enum PlatformFonts {
    /// Glyphs no supplied face covers draw the missing-glyph box.
    #[default]
    None,
    /// The installed system fonts, scanned once per process on first use.
    System,
    /// Explicit stand-ins for the installed fonts (tests use these).
    Fonts(Vec<Arc<[u8]>>),
}

/// Reuse within a serialized editor worker. Fonts and shaping scratch persist;
/// glyph images are retained only for the duration of each operation.
/// Font bytes must come from a trusted font source. Output budgets do not sandbox
/// the font parser or bound allocations inside the third-party glyph rasterizer.
pub struct TextRenderer {
    /// Supplied faces only, in fallback order, with no platform family lists,
    /// so text they cover shapes identically on every machine.
    fonts: FontSystem,
    raster: SwashCache,
    raster_len: usize,
    raster_bytes: usize,
    outline_cache: HashMap<(CacheKey, u32), Option<SwashImage>>,
    outline_bytes: usize,
    platform: PlatformFonts,
    /// Supplied plus platform faces, built the first time a line needs it.
    platform_fonts: Option<FontSystem>,
    /// Separate glyph cache for `platform_fonts` so `fontdb::ID` values from
    /// the two font systems can never collide.
    platform_raster: SwashCache,
    platform_raster_len: usize,
    platform_raster_bytes: usize,
    platform_outline_cache: HashMap<(CacheKey, u32), Option<SwashImage>>,
    platform_outline_bytes: usize,
    /// Exact supplied family names for O(1) lookup in `shape_line`.
    supplied_families: HashSet<String>,
    /// Reused single-line shaping scratch buffer (avoids per-line heap allocs).
    scratch_buffer: Buffer,
    /// [`TextRenderer::measure_line`] results grouped by style so cache hits
    /// look up `&str` without allocating. Wrapping measures every word and
    /// candidate line of every text layer on each editor frame, and the faces
    /// never change after construction, so an advance never changes.
    measured: Vec<(MeasureStyleKey, HashMap<String, f32>)>,
    measured_count: usize,
    /// Rendered line bitmaps grouped by style + color + outline so unchanged
    /// text layers reuse their `Arc<RgbaImage>` without re-shaping or blitting.
    rendered_lines: Vec<(LineCacheStyleKey, HashMap<String, SharedTextLine>)>,
    rendered_line_count: usize,
    rendered_line_bytes: usize,
}

/// Family, size bits, bold, italic: everything besides the text an advance depends on.
type MeasureStyleKey = (String, u32, bool, bool);
/// Family, size bits, bold, italic, RGBA color, optional outline width bits.
type LineCacheStyleKey = (String, u32, bool, bool, [u8; 4], Option<u32>);

/// Bounds the measurement cache; it is cleared, not evicted, when full.
const MAX_MEASURED: usize = 8192;
/// Bounds retained rendered line bitmaps; cleared when full.
const MAX_RENDERED_LINES: usize = 128;
const MAX_RENDERED_LINE_BYTES: usize = 8 << 20;
/// Bounds retained glyph raster masks per font system; cleared when full.
const MAX_RASTER_GLYPHS: usize = 1024;
/// Bounds the bytes of those masks too: a glyph at the 512 px maximum size
/// holds hundreds of KB, and every size and subpixel offset is its own entry.
const MAX_RASTER_BYTES: usize = 16 << 20;

/// No named fallbacks: after the requested family, cosmic-text tries every
/// face in database order, which [`TextRenderer::with_fallback`] controls.
struct SuppliedOnly;

impl Fallback for SuppliedOnly {
    fn common_fallback(&self) -> &[&'static str] {
        &[]
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        &[]
    }

    fn script_fallback(&self, _script: Script, _locale: &str) -> &[&'static str] {
        &[]
    }
}

/// Family names embedded in one font file (every face of a collection).
#[must_use]
pub fn font_family_names(
    bytes: &(impl AsRef<[u8]> + Clone + Send + Sync + 'static),
) -> Vec<String> {
    let mut db = fontdb::Database::new();
    db.load_font_source(fontdb::Source::Binary(Arc::new(bytes.clone())));
    let mut names = Vec::new();
    for face in db.faces() {
        for (name, _) in &face.families {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    names
}

impl TextRenderer {
    /// Font bytes are shared, not copied: pass `Arc<[u8]>`, `FontBytes` or any
    /// other cheaply cloned owner.
    pub fn new(
        fonts: impl IntoIterator<Item = impl AsRef<[u8]> + Send + Sync + 'static>,
    ) -> Result<Self, String> {
        Self::with_fallback(fonts, &[], PlatformFonts::None)
    }

    /// `fallback_families` orders the supplied faces a missing glyph tries after
    /// the requested family (unlisted families follow in load order). Platform
    /// faces are only used when no supplied face covers a glyph in the line.
    pub fn with_fallback(
        fonts: impl IntoIterator<Item = impl AsRef<[u8]> + Send + Sync + 'static>,
        fallback_families: &[&str],
        platform: PlatformFonts,
    ) -> Result<Self, String> {
        let mut loaded = fontdb::Database::new();
        for bytes in fonts {
            let before = loaded.faces().count();
            loaded.load_font_source(fontdb::Source::Binary(Arc::new(bytes)));
            if loaded.faces().count() == before {
                return Err("Invalid or unsupported text font.".into());
            }
        }
        if loaded.faces().next().is_none() {
            return Err("Text requires explicit font bytes.".into());
        }
        // Stable sort: listed families first, in order, then load order.
        let rank = |face: &fontdb::FaceInfo| {
            fallback_families
                .iter()
                .position(|family| face.families.iter().any(|(name, _)| name == family))
                .unwrap_or(fallback_families.len())
        };
        let mut faces = loaded.faces().cloned().collect::<Vec<_>>();
        faces.sort_by_key(rank);
        let mut supplied_families = HashSet::new();
        let mut db = fontdb::Database::new();
        for face in faces {
            for (name, _) in &face.families {
                supplied_families.insert(name.clone());
            }
            db.push_face_info(face);
        }
        let mut scratch_buffer = Buffer::new_empty(Metrics::new(16.0, 20.0));
        scratch_buffer.set_wrap(Wrap::None);
        scratch_buffer.set_size(None, None);
        Ok(Self {
            fonts: FontSystem::new_with_locale_and_db_and_fallback(LOCALE.into(), db, SuppliedOnly),
            raster: SwashCache::new(),
            raster_len: 0,
            raster_bytes: 0,
            outline_cache: HashMap::new(),
            outline_bytes: 0,
            platform,
            platform_fonts: None,
            platform_raster: SwashCache::new(),
            platform_raster_len: 0,
            platform_raster_bytes: 0,
            platform_outline_cache: HashMap::new(),
            platform_outline_bytes: 0,
            supplied_families,
            scratch_buffer,
            measured: Vec::new(),
            measured_count: 0,
            rendered_lines: Vec::new(),
            rendered_line_count: 0,
            rendered_line_bytes: 0,
        })
    }

    /// Supplied faces first (same order), then platform faces whose family
    /// names do not shadow a supplied family, with the platform's fallback lists.
    fn build_platform_fonts(&self) -> Option<FontSystem> {
        let mut extra = fontdb::Database::new();
        match &self.platform {
            PlatformFonts::None => return None,
            PlatformFonts::System => {
                // Load directly into a temporary database so it drops as soon as
                // its faces are copied into `platform_fonts`, leaving nothing
                // resident globally after the editor closes.
                extra.load_system_fonts();
            }
            PlatformFonts::Fonts(fonts) => {
                for bytes in fonts {
                    extra.load_font_source(fontdb::Source::Binary(Arc::new(bytes.clone())));
                }
            }
        }
        let supplied = self.fonts.db();
        let names = supplied
            .faces()
            .flat_map(|face| face.families.iter().map(|(name, _)| name.to_lowercase()))
            .collect::<HashSet<_>>();
        let mut db = fontdb::Database::new();
        for face in supplied.faces() {
            db.push_face_info(face.clone());
        }
        for face in extra.faces() {
            if !face
                .families
                .iter()
                .any(|(name, _)| names.contains(&name.to_lowercase()))
            {
                db.push_face_info(face.clone());
            }
        }
        Some(FontSystem::new_with_locale_and_db_and_fallback(
            LOCALE.into(),
            db,
            PlatformFallback,
        ))
    }

    pub fn render_line(&mut self, text: &str, style: &TextStyle<'_>) -> Result<TextLine, String> {
        self.render_line_inner(text, style, None)
    }

    /// Cached version of [`TextRenderer::render_line`] returning an `Arc<RgbaImage>`
    /// so unchanged text layers skip shaping and glyph blitting across frames.
    pub fn render_line_shared(
        &mut self,
        text: &str,
        style: &TextStyle<'_>,
    ) -> Result<SharedTextLine, String> {
        self.render_line_shared_inner(text, style, None)
    }

    /// Stroke actual glyph contours with round joins and no filled interior.
    /// The centered width is in raster pixels; advances and baseline stay unchanged.
    /// Color/bitmap glyphs are explicit errors rather than dilated or substituted.
    pub fn render_outline_line(
        &mut self,
        text: &str,
        style: &TextStyle<'_>,
        width: f32,
    ) -> Result<TextLine, String> {
        if !width.is_finite() || width <= 0. || width > 512. {
            return Err("Text outline width must be greater than zero and at most 512.".into());
        }
        self.render_line_inner(text, style, Some(width))
    }

    /// Cached version of [`TextRenderer::render_outline_line`] sharing its bitmap.
    pub fn render_outline_line_shared(
        &mut self,
        text: &str,
        style: &TextStyle<'_>,
        width: f32,
    ) -> Result<SharedTextLine, String> {
        if !width.is_finite() || width <= 0. || width > 512. {
            return Err("Text outline width must be greater than zero and at most 512.".into());
        }
        self.render_line_shared_inner(text, style, Some(width))
    }

    fn render_line_shared_inner(
        &mut self,
        text: &str,
        style: &TextStyle<'_>,
        outline_width: Option<f32>,
    ) -> Result<SharedTextLine, String> {
        let size_bits = style.size.to_bits();
        let outline_bits = outline_width.map(f32::to_bits);
        if let Some((_, bucket)) = self.rendered_lines.iter().find(|(key, _)| {
            key.0 == style.family
                && key.1 == size_bits
                && key.2 == style.bold
                && key.3 == style.italic
                && key.4 == style.color
                && key.5 == outline_bits
        }) && let Some(cached) = bucket.get(text)
        {
            return Ok(cached.clone());
        }
        let line = self.render_line_inner(text, style, outline_width)?;
        let pixel_bytes = line.pixels.as_raw().len();
        let shared = SharedTextLine {
            advance: line.advance,
            baseline: line.baseline,
            bounds: line.bounds,
            pixels: Arc::new(line.pixels),
        };
        if pixel_bytes <= MAX_RENDERED_LINE_BYTES / 2 {
            if self.rendered_line_count >= MAX_RENDERED_LINES
                || self.rendered_line_bytes.saturating_add(pixel_bytes) > MAX_RENDERED_LINE_BYTES
            {
                self.rendered_lines.clear();
                self.rendered_line_count = 0;
                self.rendered_line_bytes = 0;
            }
            let bucket = if let Some((_, bucket)) =
                self.rendered_lines.iter_mut().find(|(key, _)| {
                    key.0 == style.family
                        && key.1 == size_bits
                        && key.2 == style.bold
                        && key.3 == style.italic
                        && key.4 == style.color
                        && key.5 == outline_bits
                }) {
                bucket
            } else {
                self.rendered_lines.push((
                    (
                        style.family.to_owned(),
                        size_bits,
                        style.bold,
                        style.italic,
                        style.color,
                        outline_bits,
                    ),
                    HashMap::new(),
                ));
                &mut self.rendered_lines.last_mut().expect("just pushed").1
            };
            if bucket.insert(text.to_owned(), shared.clone()).is_none() {
                self.rendered_line_count += 1;
                self.rendered_line_bytes = self.rendered_line_bytes.saturating_add(pixel_bytes);
            }
        }
        Ok(shared)
    }

    /// Shape without allocating glyph bitmaps; wrapping measures many candidate lines.
    /// Advances may exceed the raster extent limit so callers can break long tokens.
    pub fn measure_line(&mut self, text: &str, style: &TextStyle<'_>) -> Result<f32, String> {
        let size_bits = style.size.to_bits();
        if let Some((_, bucket)) = self
            .measured
            .iter()
            .find(|((family, bits, bold, italic), _)| {
                family == style.family
                    && *bits == size_bits
                    && *bold == style.bold
                    && *italic == style.italic
            })
            && let Some(&advance) = bucket.get(text)
        {
            return Ok(advance);
        }
        self.shape_line(text, style)?;
        let advance = self
            .scratch_buffer
            .layout_runs()
            .next()
            .expect("validated line")
            .line_w;
        if self.measured_count >= MAX_MEASURED {
            self.measured.clear();
            self.measured_count = 0;
        }
        let bucket = if let Some((_, bucket)) =
            self.measured
                .iter_mut()
                .find(|((family, bits, bold, italic), _)| {
                    family == style.family
                        && *bits == size_bits
                        && *bold == style.bold
                        && *italic == style.italic
                }) {
            bucket
        } else {
            self.measured.push((
                (style.family.to_owned(), size_bits, style.bold, style.italic),
                HashMap::new(),
            ));
            &mut self.measured.last_mut().expect("just pushed").1
        };
        if bucket.insert(text.to_owned(), advance).is_none() {
            self.measured_count += 1;
        }
        Ok(advance)
    }

    /// Shapes with the supplied faces into `self.scratch_buffer`; only a line
    /// with a glyph none of them covers is reshaped with the platform faces.
    /// Returns whether the platform font system owns the buffer's font IDs.
    fn shape_line(&mut self, text: &str, style: &TextStyle<'_>) -> Result<bool, String> {
        if text.len() > MAX_LINE_BYTES
            || text.contains([
                '\r', '\n', '\u{000b}', '\u{000c}', '\u{0085}', '\u{2028}', '\u{2029}',
            ])
        {
            return Err("Text must be one line of at most 4096 UTF-8 bytes.".into());
        }
        if !style.size.is_finite() || style.size <= 0. || style.size > 512. {
            return Err("Text size must be greater than zero and at most 512.".into());
        }
        if !self.supplied_families.contains(style.family) {
            return Err("Requested text family was not supplied.".into());
        }
        shape_into(&mut self.scratch_buffer, &mut self.fonts, text, style)?;
        let covered = self
            .scratch_buffer
            .layout_runs()
            .next()
            .is_some_and(|run| run.glyphs.iter().all(|glyph| glyph.glyph_id != 0));
        if covered || matches!(self.platform, PlatformFonts::None) {
            return Ok(false);
        }
        if self.platform_fonts.is_none() {
            self.platform_fonts = self.build_platform_fonts();
        }
        let fonts = self
            .platform_fonts
            .as_mut()
            .expect("platform fonts were requested");
        shape_into(&mut self.scratch_buffer, fonts, text, style)?;
        Ok(true)
    }
    fn outline_image(
        raster: &mut SwashCache,
        fonts: &mut FontSystem,
        key: CacheKey,
        width: f32,
    ) -> Result<Option<SwashImage>, String> {
        let Some(fill) = raster.get_image(fonts, key) else {
            return Ok(None); // Nonpainting glyph, such as a space.
        };
        if fill.content != SwashContent::Mask
            || !matches!(fill.source, swash::scale::Source::Outline)
        {
            return Err("Text outlines require monochrome scalable glyphs.".into());
        }
        // cosmic-text retains the shaped face/weight, hinting and synthetic italic
        // in these paths. Match Swash's baseline-up placement and subpixel offset.
        let commands = raster
            .get_outline_commands(fonts, key)
            .ok_or("Text glyph has no scalable outline.")?;
        let mut offset = Vector::new(key.x_bin.as_float(), key.y_bin.as_float());
        if key.flags.contains(CacheKeyFlags::PIXEL_FONT) {
            offset = Vector::new(offset.x.round(), offset.y.round());
        }
        let mut stroke = Stroke::new(width);
        stroke.join(Join::Round);
        let mut mask = Mask::new(commands);
        mask.format(Format::Alpha)
            .origin(Origin::BottomLeft)
            .style(stroke)
            .offset(offset)
            .render_offset(offset);
        let mut within_budget = false;
        mask.inspect(|_, width, height| {
            within_budget = width <= MAX_EXTENT as u32
                && height <= MAX_EXTENT as u32
                && u64::from(width) * u64::from(height) <= MAX_PIXELS;
        });
        if !within_budget {
            return Err("Text outline exceeds the raster bounds limit.".into());
        }
        let (data, placement) = mask.render();
        Ok(Some(SwashImage {
            source: swash::scale::Source::Outline,
            content: SwashContent::Mask,
            placement,
            data,
        }))
    }

    fn render_line_inner(
        &mut self,
        text: &str,
        style: &TextStyle<'_>,
        outline_width: Option<f32>,
    ) -> Result<TextLine, String> {
        let platform = self.shape_line(text, style)?;
        let Self {
            fonts,
            raster,
            raster_len,
            raster_bytes,
            outline_cache,
            outline_bytes,
            platform_fonts,
            platform_raster,
            platform_raster_len,
            platform_raster_bytes,
            platform_outline_cache,
            platform_outline_bytes,
            scratch_buffer,
            ..
        } = self;
        let (fonts, raster, tracked_len, tracked_bytes, outlines, tracked_outline_bytes) =
            if platform {
                (
                    platform_fonts
                        .as_mut()
                        .expect("the line was shaped with platform fonts"),
                    platform_raster,
                    platform_raster_len,
                    platform_raster_bytes,
                    platform_outline_cache,
                    platform_outline_bytes,
                )
            } else {
                (
                    fonts,
                    raster,
                    raster_len,
                    raster_bytes,
                    outline_cache,
                    outline_bytes,
                )
            };
        if *tracked_len >= MAX_RASTER_GLYPHS || *tracked_bytes > MAX_RASTER_BYTES {
            raster.image_cache.clear();
            *tracked_len = 0;
            *tracked_bytes = 0;
        }
        if outline_width.is_some() {
            if raster.outline_command_cache.len() >= MAX_RASTER_GLYPHS {
                raster.outline_command_cache.clear();
            }
            if outlines.len() >= MAX_RASTER_GLYPHS || *tracked_outline_bytes > MAX_RASTER_BYTES {
                outlines.clear();
                *tracked_outline_bytes = 0;
            }
        }
        let run = scratch_buffer.layout_runs().next().expect("validated line");
        if run.line_w > MAX_EXTENT {
            return Err("Text line exceeds the raster bounds limit.".into());
        }
        let outline_bits = outline_width.map(f32::to_bits);
        let mut placements = Vec::new();
        let mut bounds: Option<(i32, i32, i32, i32)> = None;
        let mut glyph_pixels = 0_u64;
        for glyph in run.glyphs {
            let physical = glyph.physical((0., run.line_y), 1.);
            let image = if let (Some(width), Some(bits)) = (outline_width, outline_bits) {
                let outline_key = (physical.cache_key, bits);
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    outlines.entry(outline_key)
                {
                    let rendered = Self::outline_image(raster, fonts, physical.cache_key, width)?;
                    if let Some(ref img) = rendered {
                        *tracked_outline_bytes += img.data.len();
                    }
                    entry.insert(rendered);
                }
                &outlines[&outline_key]
            } else {
                let was_present = raster.image_cache.contains_key(&physical.cache_key);
                let img = raster.get_image(fonts, physical.cache_key);
                if !was_present {
                    *tracked_len = tracked_len.saturating_add(1);
                    if let Some(img) = img {
                        *tracked_bytes = tracked_bytes.saturating_add(img.data.len());
                    }
                }
                img
            };
            let Some(image) = image else {
                continue; // Spaces and other nonpainting glyphs still contribute advance.
            };
            if image.content == SwashContent::SubpixelMask {
                return Err("Subpixel text masks are unsupported.".into());
            }
            glyph_pixels += u64::from(image.placement.width) * u64::from(image.placement.height);
            if glyph_pixels > MAX_PIXELS {
                return Err("Text glyphs exceed the raster pixel budget.".into());
            }
            if image.placement.width == 0 || image.placement.height == 0 {
                continue;
            }
            let x = physical
                .x
                .checked_add(image.placement.left)
                .ok_or("Text bounds overflow.")?;
            let y = physical
                .y
                .checked_sub(image.placement.top)
                .ok_or("Text bounds overflow.")?;
            let right = x
                .checked_add(
                    i32::try_from(image.placement.width).map_err(|_| "Text bounds overflow.")?,
                )
                .ok_or("Text bounds overflow.")?;
            let bottom = y
                .checked_add(
                    i32::try_from(image.placement.height).map_err(|_| "Text bounds overflow.")?,
                )
                .ok_or("Text bounds overflow.")?;
            bounds = Some(match bounds {
                Some((l, t, r, b)) => (l.min(x), t.min(y), r.max(right), b.max(bottom)),
                None => (x, y, right, bottom),
            });
            placements.push((physical.cache_key, x, y));
        }
        let (left, top, right, bottom) = bounds.unwrap_or((0, 0, 0, 0));
        let width = i64::from(right) - i64::from(left);
        let height = i64::from(bottom) - i64::from(top);
        if width > MAX_EXTENT as i64
            || height > MAX_EXTENT as i64
            || width * height > MAX_PIXELS as i64
        {
            return Err("Text ink exceeds the raster bounds limit.".into());
        }
        let mut pixels = RgbaImage::new(width as u32, height as u32);
        let out_stride = width as usize * 4;
        let out_raw = pixels.as_mut();
        for (key, x, y) in placements {
            let image = if let Some(bits) = outline_bits {
                &outlines[&(key, bits)]
            } else {
                &raster.image_cache[&key]
            }
            .as_ref()
            .expect("rasterized above");
            let glyph_w = image.placement.width as usize;
            let glyph_h = image.placement.height as usize;
            let base_x = (x - left) as usize;
            let base_y = (y - top) as usize;
            let is_color_outline = matches!(image.source, swash::scale::Source::ColorOutline(_));
            for row in 0..glyph_h {
                let dst_row = &mut out_raw[(base_y + row) * out_stride + base_x * 4..];
                match image.content {
                    SwashContent::Mask => {
                        let mask_row = &image.data[row * glyph_w..(row + 1) * glyph_w];
                        for (column, &coverage) in mask_row.iter().enumerate() {
                            if coverage == 0 {
                                continue;
                            }
                            let dst =
                                Rgba::from_slice_mut(&mut dst_row[column * 4..column * 4 + 4]);
                            let rgba =
                                Rgba([style.color[0], style.color[1], style.color[2], coverage]);
                            if dst[3] == 0 {
                                *dst = rgba;
                            } else {
                                dst.blend(&rgba);
                            }
                        }
                    }
                    SwashContent::Color => {
                        let color_row = &image.data[row * glyph_w * 4..(row + 1) * glyph_w * 4];
                        for (column, color) in color_row.chunks_exact(4).enumerate() {
                            let alpha = color[3];
                            if alpha == 0 {
                                continue;
                            }
                            let mut rgba = [color[0], color[1], color[2], alpha];
                            // Swash COLR layers are flattened into premultiplied color;
                            // its embedded PNG glyphs are straight RGBA. Normalize only
                            // outlines before applying external opacity. Unpremultiplying
                            // cannot recover the alpha precision lost by COLR's /256 blitter.
                            if is_color_outline && alpha < 255 {
                                let a = u32::from(alpha);
                                for channel in &mut rgba[..3] {
                                    *channel =
                                        ((u32::from(*channel) * 255 + a / 2) / a).min(255) as u8;
                                }
                            }
                            let dst =
                                Rgba::from_slice_mut(&mut dst_row[column * 4..column * 4 + 4]);
                            let rgba = Rgba(rgba);
                            if dst[3] == 0 {
                                *dst = rgba;
                            } else {
                                dst.blend(&rgba);
                            }
                        }
                    }
                    SwashContent::SubpixelMask => unreachable!("rejected above"),
                }
            }
        }
        // Opacity belongs to the line, not to individual overlapping glyphs.
        if style.color[3] < 255 {
            let opacity = u16::from(style.color[3]);
            let alpha_lut: [u8; 256] =
                std::array::from_fn(|a| ((a as u16 * opacity + 127) / 255) as u8);
            for pixel in pixels.as_mut().chunks_exact_mut(4) {
                let a = pixel[3];
                if a != 0 {
                    pixel[3] = alpha_lut[a as usize];
                }
            }
        }
        Ok(TextLine {
            advance: run.line_w,
            baseline: run.line_y,
            bounds: Bounds {
                x: left as f32,
                y: top as f32,
                width: width as f32,
                height: height as f32,
            },
            pixels,
        })
    }
}

fn shape_into(
    buffer: &mut Buffer,
    fonts: &mut FontSystem,
    text: &str,
    style: &TextStyle<'_>,
) -> Result<(), String> {
    let attrs = Attrs::new()
        .family(Family::Name(style.family))
        .weight(if style.bold {
            Weight::BOLD
        } else {
            Weight::NORMAL
        })
        .style(if style.italic {
            Style::Italic
        } else {
            Style::Normal
        });
    buffer.set_metrics(Metrics::new(style.size, style.size * 1.25));
    buffer.set_text(text, &attrs, Shaping::Advanced, Some(Align::Left));
    buffer.shape_until_scroll(fonts, false);
    let run = buffer
        .layout_runs()
        .next()
        .ok_or("Text layout produced no line.")?;
    if !run.line_w.is_finite() || run.line_w < 0. {
        return Err("Text line has an invalid advance.".into());
    }
    Ok(())
}
