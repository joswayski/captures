//! PNG export packing and palette quantization shared by every native host.

use image::{
    RgbImage, RgbaImage,
    codecs::png::{CompressionType, FilterType},
};
use quantette::{
    ImageBuf, PaletteSize, Pipeline,
    color_space::{oklab_to_srgb8, srgb8_to_oklab},
    deps::palette::{Oklab, Srgb},
    dither::FloydSteinberg,
    wu::{BinnerF32x3, WuF32x3},
};

fn encode_png_with_filter(image: &RgbaImage, filter: FilterType) -> Result<Vec<u8>, String> {
    encode_png_with_quality(image, CompressionType::Fast, filter)
}

fn encode_png_with_quality(
    image: &RgbaImage,
    compression: CompressionType,
    filter: FilterType,
) -> Result<Vec<u8>, String> {
    captures_history::encode_png_with_quality(image, compression, filter).map_err(|error| {
        match error {
            captures_history::Error::Image(message) => message,
            other => other.to_string(),
        }
    })
}

/// Encode a PNG for user export.
///
/// - Preserve (`compact = false`): fast lossless packing, identical pixels.
/// - Compact without a color budget: stronger lossless packing only.
/// - Compact with `max_colors`: lossy **dithered** color quantization, then an
///   indexed PNG (1 byte/pixel) with optional `tRNS` for alpha. Window shadows
///   and transparent canvas padding stay palettized instead of falling back to
///   32-bit RGBA. Files are tagged sRGB so the compressed preview does not pick
///   up a gamma wash on color-managed displays.
pub fn encode_png_export(
    image: &RgbaImage,
    compact: bool,
    max_colors: Option<u16>,
) -> Result<Vec<u8>, String> {
    encode_png_export_dithered(image, compact, max_colors, true)
}

/// Same as [`encode_png_export`], with control over Floyd–Steinberg dithering.
/// Maximum-size search tries the undithered variant when dither noise inflates
/// the deflate stream past the lossless encode.
pub fn encode_png_export_dithered(
    image: &RgbaImage,
    compact: bool,
    max_colors: Option<u16>,
    dither: bool,
) -> Result<Vec<u8>, String> {
    encode_png_export_with(image, compact, max_colors, dither, None)
}

pub(crate) fn encode_png_quantized_fresh(
    image: &RgbaImage,
    max_colors: u16,
    dither: bool,
) -> Result<Vec<u8>, String> {
    encode_png_quantized(image, max_colors, dither, &mut PngQuantizeCache::new(&[]))
}

/// [`encode_png_export_dithered`], given `image`'s Preserve PNG when the
/// caller already has it (`captures_history::encode_png`, the same encode).
pub(crate) fn encode_png_export_with(
    image: &RgbaImage,
    compact: bool,
    max_colors: Option<u16>,
    dither: bool,
    lossless: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    if let Some(colors) = max_colors.filter(|count| *count > 0) {
        // Quantization is not guaranteed to shrink already-efficient images
        // (flat UI screenshots often deflate better as full RGBA than as a
        // dithered palette). Never let Compress produce a bigger file than the
        // Preserve encode of the same pixels, encoding it alongside unless the
        // caller has it.
        let quantize =
            || encode_png_quantized(image, colors, dither, &mut PngQuantizeCache::new(&[]));
        let (quantized, lossless) = match lossless {
            Some(lossless) => (quantize(), Ok(std::borrow::Cow::Borrowed(lossless))),
            None => std::thread::scope(|scope| {
                let lossless_handle =
                    scope.spawn(|| encode_png_with_filter(image, FilterType::Sub));
                let quantized = quantize();
                let lossless = lossless_handle
                    .join()
                    .unwrap_or_else(|_| Err("lossless PNG comparison panicked".to_owned()));
                (quantized, lossless.map(std::borrow::Cow::Owned))
            }),
        };
        let quantized = quantized?;
        let lossless = lossless?;
        return Ok(if lossless.len() < quantized.len() {
            lossless.into_owned()
        } else {
            quantized
        });
    }
    if compact {
        encode_png_with_quality(image, CompressionType::Best, FilterType::Adaptive)
    } else if let Some(lossless) = lossless {
        Ok(lossless.to_vec())
    } else {
        encode_png_with_filter(image, FilterType::Sub)
    }
}

/// Map the shared compress quality notch (also used for JPEG) to a PNG palette size.
/// Higher quality → more colors kept → larger file. `None` means compact lossless
/// packing only (Highest): same pixels, no color quantization.
pub fn png_palette_colors_for_quality(quality: u8) -> Option<u16> {
    match quality {
        0..=59 => Some(32),   // Tiny (~55)
        60..=77 => Some(64),  // Smaller (~70)
        78..=88 => Some(128), // Balanced (~85)
        89..=94 => Some(256), // High (~92)
        _ => None,            // Highest (~98): tighter packing, no palette
    }
}

/// Palette sizes tried when a hard maximum file size is requested for PNG.
pub const PNG_MAXIMUM_COLOR_STEPS: [u16; 10] = [256, 192, 128, 96, 64, 48, 32, 24, 16, 8];

#[derive(Clone, Copy, Eq, PartialEq)]
enum AlphaKind {
    Opaque,
    BinaryAlpha,
    PartialAlpha,
}

fn classify_alpha(image: &RgbaImage) -> AlphaKind {
    const ALPHA_MASK: u64 = 0xff00_0000_ff00_0000;
    let raw = image.as_raw();
    let (blocks, tail) = raw.as_chunks::<32>();
    let mut has_zero = false;
    for block in blocks {
        let w0 = u64::from_le_bytes(block[0..8].try_into().unwrap());
        let w1 = u64::from_le_bytes(block[8..16].try_into().unwrap());
        let w2 = u64::from_le_bytes(block[16..24].try_into().unwrap());
        let w3 = u64::from_le_bytes(block[24..32].try_into().unwrap());
        if (w0 & w1 & w2 & w3 & ALPHA_MASK) == ALPHA_MASK {
            continue;
        }
        for pixel in block.chunks_exact(4) {
            let alpha = pixel[3];
            if alpha > 0 && alpha < 255 {
                return AlphaKind::PartialAlpha;
            }
            if alpha == 0 {
                has_zero = true;
            }
        }
    }
    for pixel in tail.chunks_exact(4) {
        let alpha = pixel[3];
        if alpha > 0 && alpha < 255 {
            return AlphaKind::PartialAlpha;
        }
        if alpha == 0 {
            has_zero = true;
        }
    }
    if has_zero {
        AlphaKind::BinaryAlpha
    } else {
        AlphaKind::Opaque
    }
}

fn build_quantette_pool() -> Option<rayon::ThreadPool> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    (threads > 1)
        .then(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .thread_name(|index| format!("captures-png-{index}"))
                .build()
                .ok()
        })
        .flatten()
}

struct QuantettePrepared {
    oklab: ImageBuf<Oklab>,
    wu: WuF32x3<Oklab, 32, 16, 16>,
}

impl QuantettePrepared {
    fn from_image(image: &RgbaImage, pool: Option<&rayon::ThreadPool>) -> Result<Self, String> {
        // Convert RGBA directly into `ImageBuf<Oklab>` without allocating an
        // intermediate 24-bit RGB buffer (~25 MB at 4K).
        let (width, height) = image.dimensions();
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| "PNG quantization image dimensions overflowed".to_owned())?;
        let (rgba_pixels, _) = image.as_raw().as_chunks::<4>();
        let rgba_pixels = rgba_pixels
            .get(..pixel_count)
            .ok_or_else(|| "PNG quantization image buffer is shorter than dimensions".to_owned())?;
        let mut oklab_vec = vec![Oklab::new(0.0, 0.0, 0.0); pixel_count];
        let convert_chunk = |dst: &mut [Oklab], src: &[[u8; 4]]| {
            const TILE: usize = 2048;
            let mut rgb_tile = [Srgb::new(0_u8, 0, 0); TILE];
            for (dst_tile, src_tile) in dst.chunks_mut(TILE).zip(src.chunks(TILE)) {
                for (rgb, px) in rgb_tile.iter_mut().zip(src_tile) {
                    *rgb = Srgb::new(px[0], px[1], px[2]);
                }
                let converted = srgb8_to_oklab(&rgb_tile[..src_tile.len()]);
                dst_tile.copy_from_slice(&converted);
            }
        };
        let (oklab, wu) = match pool {
            Some(pool) => pool.install(|| {
                use rayon::prelude::*;
                oklab_vec
                    .par_chunks_mut(16_384)
                    .zip(rgba_pixels.par_chunks(16_384))
                    .for_each(|(dst, src)| convert_chunk(dst, src));
                let oklab =
                    ImageBuf::new(width, height, oklab_vec).map_err(|error| error.to_string())?;
                let wu = WuF32x3::run_image_par(oklab.as_ref(), BinnerF32x3::oklab_from_srgb8());
                Ok::<_, String>((oklab, wu))
            })?,
            None => {
                convert_chunk(&mut oklab_vec, rgba_pixels);
                let oklab =
                    ImageBuf::new(width, height, oklab_vec).map_err(|error| error.to_string())?;
                let wu = WuF32x3::run_image(oklab.as_ref(), BinnerF32x3::oklab_from_srgb8());
                (oklab, wu)
            }
        };
        let wu = wu.ok_or_else(|| "PNG color quantization produced an empty palette".to_owned())?;
        Ok(Self { oklab, wu })
    }

    fn quantize(
        &self,
        max_colors: u16,
        dither: bool,
        pool: Option<&rayon::ThreadPool>,
    ) -> Result<(Vec<[u8; 4]>, Vec<u8>), String> {
        let k = PaletteSize::from_u16_clamped(max_colors.clamp(2, 256));
        let indexed = match pool {
            Some(pool) => pool.install(|| {
                let color_map = self.wu.parallel_color_map(k);
                if dither {
                    let ditherer = FloydSteinberg::with_error_diffusion(1.0).unwrap_or_default();
                    ditherer.dither_image_to_indexed_par(self.oklab.as_ref(), color_map)
                } else {
                    self.oklab.as_ref().map_to_indexed(color_map)
                }
            }),
            None => {
                let color_map = self.wu.color_map(k);
                if dither {
                    let ditherer = FloydSteinberg::with_error_diffusion(1.0).unwrap_or_default();
                    ditherer.dither_image_to_indexed(self.oklab.as_ref(), color_map)
                } else {
                    self.oklab.as_ref().map_to_indexed(color_map)
                }
            }
        };
        let (oklab_palette, indices) = indexed.into_parts();
        if oklab_palette.is_empty() || indices.is_empty() {
            return Err("PNG color quantization produced an empty palette".to_owned());
        }
        let palette = oklab_to_srgb8(&oklab_palette)
            .into_iter()
            .map(|color| [color.red, color.green, color.blue, 255])
            .collect();
        Ok((palette, indices))
    }

    fn quantize_binary_alpha(
        &self,
        image: &RgbaImage,
        max_colors: u16,
        dither: bool,
        pool: Option<&rayon::ThreadPool>,
    ) -> Result<(Vec<[u8; 4]>, Vec<u8>), String> {
        let budget = max_colors.saturating_sub(1).clamp(2, 255);
        let (rgb_palette, mut indices) = self.quantize(budget, dither, pool)?;
        let mut palette = Vec::with_capacity(rgb_palette.len() + 1);
        palette.push([0, 0, 0, 0]);
        palette.extend(rgb_palette);
        let (pixels, _) = image.as_raw().as_chunks::<4>();
        for (pixel, index) in pixels.iter().zip(&mut indices) {
            if pixel[3] == 0 {
                *index = 0;
            } else {
                *index = index.saturating_add(1);
            }
        }
        Ok((palette, indices))
    }
}

/// Shared quantization work across PNG max-size search steps: alpha
/// classification, exact-palette failure bound, Oklab + Wu 3D histogram
/// for quantette, and median-cut palettes computed once to the largest size.
pub(crate) struct PngQuantizeCache<'a> {
    sizes: &'a [u16],
    alpha_kind: Option<AlphaKind>,
    exact_failed_at: u16,
    rgb_image: Option<ImageBuf<quantette::deps::palette::Srgb<u8>>>,
    quantette: Option<QuantettePrepared>,
    palettes: Option<Vec<Vec<[u8; 4]>>>,
    /// Temporary Rayon pool scoped to one export call so quantette never
    /// initializes Rayon's permanent global thread pool.
    pool: Option<rayon::ThreadPool>,
    pool_initialized: bool,
}

impl<'a> PngQuantizeCache<'a> {
    pub(crate) const fn new(sizes: &'a [u16]) -> Self {
        Self {
            sizes,
            alpha_kind: None,
            exact_failed_at: 0,
            rgb_image: None,
            quantette: None,
            palettes: None,
            pool: None,
            pool_initialized: false,
        }
    }

    fn ensure_pool(&mut self) -> Option<&rayon::ThreadPool> {
        if !self.pool_initialized {
            self.pool = build_quantette_pool();
            self.pool_initialized = true;
        }
        self.pool.as_ref()
    }

    pub(crate) fn is_partial_alpha(&self) -> bool {
        self.alpha_kind == Some(AlphaKind::PartialAlpha)
    }

    /// Precompute immutable search state once so max-size search batches can
    /// evaluate `(colors, dither)` candidates concurrently via `&Self`.
    pub(crate) fn prepare_for_search(&mut self, image: &RgbaImage) {
        if image.width() == 0 || image.height() == 0 {
            return;
        }
        let alpha_kind = *self.alpha_kind.get_or_insert_with(|| classify_alpha(image));
        let max_target = self
            .sizes
            .iter()
            .copied()
            .max()
            .unwrap_or(256)
            .clamp(2, 256);
        if self.exact_failed_at < max_target && !has_at_most_colors(image, max_target) {
            self.exact_failed_at = max_target;
            match alpha_kind {
                AlphaKind::PartialAlpha => {
                    self.palettes
                        .get_or_insert_with(|| median_cut_palettes(image, self.sizes));
                }
                AlphaKind::Opaque | AlphaKind::BinaryAlpha => {
                    if self.quantette.is_none() {
                        let pool = self.ensure_pool();
                        if let Ok(prepared) = QuantettePrepared::from_image(image, pool) {
                            self.quantette = Some(prepared);
                        }
                    }
                }
            }
        }
    }

    fn alpha_kind(&mut self, image: &RgbaImage) -> AlphaKind {
        *self.alpha_kind.get_or_insert_with(|| classify_alpha(image))
    }

    fn palette_mut(&mut self, image: &RgbaImage, max_colors: u16) -> Vec<[u8; 4]> {
        let Some(position) = self.sizes.iter().position(|&size| size == max_colors) else {
            return median_cut_palettes(image, &[max_colors]).remove(0);
        };
        self.palettes
            .get_or_insert_with(|| median_cut_palettes(image, self.sizes))[position]
            .clone()
    }

    fn palette_ref(&self, image: &RgbaImage, max_colors: u16) -> Vec<[u8; 4]> {
        if let Some(palettes) = &self.palettes
            && let Some(position) = self.sizes.iter().position(|&size| size == max_colors)
        {
            return palettes[position].clone();
        }
        median_cut_palettes(image, &[max_colors]).remove(0)
    }
}

pub(crate) fn encode_png_quantized(
    image: &RgbaImage,
    max_colors: u16,
    dither: bool,
    cache: &mut PngQuantizeCache<'_>,
) -> Result<Vec<u8>, String> {
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return encode_png_with_quality(image, CompressionType::Best, FilterType::Adaptive);
    }

    let colors = max_colors.clamp(2, 256);
    let (palette, indices) = match index_image(image, colors, dither, cache) {
        Ok(indexed) => indexed,
        Err(_) => {
            return encode_png_with_quality(image, CompressionType::Best, FilterType::Adaptive);
        }
    };
    if palette.is_empty() || indices.len() != (width as usize) * (height as usize) {
        return encode_png_with_quality(image, CompressionType::Best, FilterType::Adaptive);
    }
    encode_indexed_png(width, height, &palette, &indices)
}

/// Concurrent-safe variant using a pre-populated [`PngQuantizeCache`].
pub(crate) fn encode_png_quantized_shared(
    image: &RgbaImage,
    max_colors: u16,
    dither: bool,
    cache: &PngQuantizeCache<'_>,
    workers: usize,
) -> Result<Vec<u8>, String> {
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return encode_png_with_quality(image, CompressionType::Best, FilterType::Adaptive);
    }

    let colors = max_colors.clamp(2, 256);
    let (palette, indices) = match index_image_shared(image, colors, dither, cache, workers) {
        Ok(indexed) => indexed,
        Err(_) => {
            return encode_png_with_quality(image, CompressionType::Best, FilterType::Adaptive);
        }
    };
    if palette.is_empty() || indices.len() != (width as usize) * (height as usize) {
        return encode_png_with_quality(image, CompressionType::Best, FilterType::Adaptive);
    }
    encode_indexed_png(width, height, &palette, &indices)
}

fn index_image(
    image: &RgbaImage,
    max_colors: u16,
    dither: bool,
    cache: &mut PngQuantizeCache<'_>,
) -> Result<(Vec<[u8; 4]>, Vec<u8>), String> {
    if max_colors > cache.exact_failed_at {
        if let Some(exact) = exact_indexed_rgba(image, max_colors) {
            return Ok(exact);
        }
        cache.exact_failed_at = cache.exact_failed_at.max(max_colors);
    }

    match cache.alpha_kind(image) {
        AlphaKind::Opaque => {
            if cache.rgb_image.is_none() {
                cache.rgb_image = Some(prepare_quantette_rgb_image(image)?);
            }
            let _ = cache.ensure_pool();
            let rgb = cache.rgb_image.as_ref().expect("rgb image prepared");
            quantette_rgb_indexed_from(rgb, max_colors, dither, cache.pool.as_ref())
        }
        AlphaKind::PartialAlpha => {
            let palette = cache.palette_mut(image, max_colors);
            Ok(remap_rgba(image, palette, dither, default_remap_workers()))
        }
        AlphaKind::BinaryAlpha => {
            if cache.rgb_image.is_none() {
                cache.rgb_image = Some(prepare_quantette_rgb_image(image)?);
            }
            let _ = cache.ensure_pool();
            let rgb = cache.rgb_image.as_ref().expect("rgb image prepared");
            quantette_rgb_binary_alpha_from(image, rgb, max_colors, dither, cache.pool.as_ref())
        }
    }
}

fn index_image_shared(
    image: &RgbaImage,
    max_colors: u16,
    dither: bool,
    cache: &PngQuantizeCache<'_>,
    workers: usize,
) -> Result<(Vec<[u8; 4]>, Vec<u8>), String> {
    if max_colors > cache.exact_failed_at
        && let Some(exact) = exact_indexed_rgba(image, max_colors)
    {
        return Ok(exact);
    }

    let pool = (workers > 1).then_some(cache.pool.as_ref()).flatten();
    let alpha_kind = cache.alpha_kind.unwrap_or_else(|| classify_alpha(image));
    match alpha_kind {
        AlphaKind::Opaque => {
            if let Some(prepared) = &cache.quantette {
                return prepared.quantize(max_colors, dither, pool);
            }
            match &cache.rgb_image {
                Some(rgb) => quantette_rgb_indexed_from(rgb, max_colors, dither, pool),
                None => {
                    let rgb = prepare_quantette_rgb_image(image)?;
                    quantette_rgb_indexed_from(&rgb, max_colors, dither, pool)
                }
            }
        }
        AlphaKind::PartialAlpha => {
            let palette = cache.palette_ref(image, max_colors);
            Ok(remap_rgba(image, palette, dither, workers))
        }
        AlphaKind::BinaryAlpha => {
            if let Some(prepared) = &cache.quantette {
                return prepared.quantize_binary_alpha(image, max_colors, dither, pool);
            }
            match &cache.rgb_image {
                Some(rgb) => quantette_rgb_binary_alpha_from(image, rgb, max_colors, dither, pool),
                None => {
                    let rgb = prepare_quantette_rgb_image(image)?;
                    quantette_rgb_binary_alpha_from(image, &rgb, max_colors, dither, pool)
                }
            }
        }
    }
}

/// Stack-allocated 512-slot open-addressed table for exact indexed palettes
/// (`<= 256` unique RGBA colors, load factor <= 0.5). Avoids SipHash `HashMap`
/// overhead and heap allocations on flat-UI screenshots.
struct SmallColorTable {
    slots: [u64; 512],
    len: usize,
}

impl SmallColorTable {
    const MASK: usize = 511;

    #[inline]
    fn new() -> Self {
        Self {
            slots: [u64::MAX; 512],
            len: 0,
        }
    }

    #[inline]
    fn get_or_insert(&mut self, pixel: [u8; 4], limit: usize) -> Option<(u8, bool)> {
        let key = u32::from_ne_bytes(pixel);
        let mut slot = ((key.wrapping_mul(0x9e37_79b1)) >> 23) as usize & Self::MASK;
        loop {
            let entry = self.slots[slot];
            if entry == u64::MAX {
                if self.len >= limit {
                    return None;
                }
                let index = u8::try_from(self.len).ok()?;
                self.slots[slot] = (u64::from(key) << 8) | u64::from(index);
                self.len += 1;
                return Some((index, true));
            }
            if (entry >> 8) == u64::from(key) {
                return Some((entry as u8, false));
            }
            slot = (slot + 1) & Self::MASK;
        }
    }
}

/// Fast check without allocating the full-frame indices vector when an image
/// exceeds `max_colors` (the common case for photographic/anti-aliased captures).
fn has_at_most_colors(image: &RgbaImage, max_colors: u16) -> bool {
    let limit = usize::from(max_colors).min(256);
    let (pixels, _) = image.as_raw().as_chunks::<4>();
    let mut seen = SmallColorTable::new();
    let mut last: Option<[u8; 4]> = None;
    for &pixel in pixels {
        if last == Some(pixel) {
            continue;
        }
        last = Some(pixel);
        if seen.get_or_insert(pixel, limit).is_none() {
            return false;
        }
    }
    true
}

fn exact_indexed_rgba(image: &RgbaImage, max_colors: u16) -> Option<(Vec<[u8; 4]>, Vec<u8>)> {
    let limit = usize::from(max_colors).min(256);
    let (pixels, _) = image.as_raw().as_chunks::<4>();
    let mut table = SmallColorTable::new();
    let mut palette = Vec::with_capacity(limit);
    let mut last_pixel: Option<[u8; 4]> = None;
    let mut last_index = 0_u8;

    // Buffer the first 4096 pixel indices on the stack so photographic /
    // anti-aliased images that exceed `max_colors` early reject with zero
    // full-frame heap allocation, while flat-UI captures finish in a single pass.
    const PREFIX_LEN: usize = 4096;
    let prefix_len = pixels.len().min(PREFIX_LEN);
    let mut prefix = [0_u8; PREFIX_LEN];
    for (out, &pixel) in prefix[..prefix_len].iter_mut().zip(&pixels[..prefix_len]) {
        if last_pixel == Some(pixel) {
            *out = last_index;
            continue;
        }
        let (index, inserted) = table.get_or_insert(pixel, limit)?;
        if inserted {
            palette.push(pixel);
        }
        last_pixel = Some(pixel);
        last_index = index;
        *out = index;
    }

    let mut indices = Vec::with_capacity(pixels.len());
    indices.extend_from_slice(&prefix[..prefix_len]);
    for &pixel in &pixels[prefix_len..] {
        // Flat screenshot regions repeat colors: reuse the previous index
        // without hashing, while retaining first-seen palette order.
        if last_pixel == Some(pixel) {
            indices.push(last_index);
            continue;
        }
        let (index, inserted) = table.get_or_insert(pixel, limit)?;
        if inserted {
            palette.push(pixel);
        }
        last_pixel = Some(pixel);
        last_index = index;
        indices.push(index);
    }
    Some((palette, indices))
}

fn quantette_rgb_indexed_from(
    quant_image: &ImageBuf<quantette::deps::palette::Srgb<u8>>,
    max_colors: u16,
    dither: bool,
    pool: Option<&rayon::ThreadPool>,
) -> Result<(Vec<[u8; 4]>, Vec<u8>), String> {
    let indexed = quantette_rgb_from(quant_image, max_colors, dither, pool)?;
    let (raw_palette, indices) = indexed.into_parts();
    let palette = raw_palette
        .into_iter()
        .map(|color| [color.red, color.green, color.blue, 255])
        .collect();
    Ok((palette, indices))
}

fn quantette_rgb_binary_alpha_from(
    image: &RgbaImage,
    quant_image: &ImageBuf<quantette::deps::palette::Srgb<u8>>,
    max_colors: u16,
    dither: bool,
    pool: Option<&rayon::ThreadPool>,
) -> Result<(Vec<[u8; 4]>, Vec<u8>), String> {
    let budget = max_colors.saturating_sub(1).clamp(2, 255);
    let indexed = quantette_rgb_from(quant_image, budget, dither, pool)?;
    let (raw_palette, mut indices) = indexed.into_parts();
    let mut palette = Vec::with_capacity(raw_palette.len() + 1);
    palette.push([0, 0, 0, 0]);
    palette.extend(
        raw_palette
            .into_iter()
            .map(|color| [color.red, color.green, color.blue, 255]),
    );
    let (pixels, _) = image.as_raw().as_chunks::<4>();
    let workers = if pool.is_some() && pixels.len() >= 262_144 {
        default_remap_workers()
    } else {
        1
    };
    if workers <= 1 {
        for (pixel, index) in pixels.iter().zip(&mut indices) {
            if pixel[3] == 0 {
                *index = 0;
            } else {
                *index = index.saturating_add(1);
            }
        }
    } else {
        let chunk_size = pixels.len().div_ceil(workers);
        std::thread::scope(|scope| {
            for (px_chunk, idx_chunk) in pixels
                .chunks(chunk_size)
                .zip(indices.chunks_mut(chunk_size))
            {
                scope.spawn(move || {
                    for (pixel, index) in px_chunk.iter().zip(idx_chunk) {
                        if pixel[3] == 0 {
                            *index = 0;
                        } else {
                            *index = index.saturating_add(1);
                        }
                    }
                });
            }
        });
    }
    Ok((palette, indices))
}

fn prepare_quantette_rgb_image(
    image: &RgbaImage,
) -> Result<ImageBuf<quantette::deps::palette::Srgb<u8>>, String> {
    let pixel_count = image.as_raw().len() / 4;
    let mut raw = vec![0_u8; pixel_count * 3];
    let src_raw = image.as_raw();
    let workers = if pixel_count >= 262_144 {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get().min(8))
            .min(pixel_count / 65_536)
            .max(1)
    } else {
        1
    };
    let strip_band = |dst_bytes: &mut [u8], src_bytes: &[u8]| {
        let (src_pixels, _) = src_bytes.as_chunks::<4>();
        let (dst_pixels, _) = dst_bytes.as_chunks_mut::<3>();
        for (dst, src) in dst_pixels.iter_mut().zip(src_pixels) {
            dst[0] = src[0];
            dst[1] = src[1];
            dst[2] = src[2];
        }
    };
    if workers <= 1 {
        strip_band(&mut raw, src_raw);
    } else {
        let px_per_band = pixel_count.div_ceil(workers);
        std::thread::scope(|scope| {
            let mut iter = raw
                .chunks_mut(px_per_band * 3)
                .zip(src_raw.chunks(px_per_band * 4));
            let first = iter.next();
            for (dst_band, src_band) in iter {
                scope.spawn(move || strip_band(dst_band, src_band));
            }
            if let Some((dst_band, src_band)) = first {
                strip_band(dst_band, src_band);
            }
        });
    }
    let rgb = RgbImage::from_raw(image.width(), image.height(), raw)
        .ok_or("could not prepare image for PNG compression")?;
    ImageBuf::try_from(rgb)
        .map_err(|error| format!("could not prepare image for PNG compression: {error}"))
}

fn quantette_rgb_from(
    quant_image: &ImageBuf<quantette::deps::palette::Srgb<u8>>,
    max_colors: u16,
    dither: bool,
    pool: Option<&rayon::ThreadPool>,
) -> Result<quantette::IndexedImage<quantette::deps::palette::Srgb<u8>>, String> {
    let pipeline = Pipeline::new()
        .palette_size(PaletteSize::from_u16_clamped(max_colors.clamp(2, 256)))
        .parallel(pool.is_some());
    // Full error diffusion: optical mixing keeps hues closer to the original
    // while the leftover error reads as speckle / pixelation instead of a
    // global wash. Disable dedup — it fights dithering on busy screenshots.
    let pipeline = if dither {
        let ditherer = FloydSteinberg::with_error_diffusion(1.0).unwrap_or_default();
        pipeline.ditherer(ditherer).dedup(false)
    } else {
        pipeline.ditherer(None)
    };
    let run = || {
        pipeline
            .input_image(quant_image.as_ref())
            .output_srgb8_indexed_image()
    };
    let indexed = match pool {
        Some(pool) => pool.install(run),
        None => run(),
    };
    if indexed.palette().is_empty() || indexed.indices().is_empty() {
        return Err("PNG color quantization produced an empty palette".to_owned());
    }
    Ok(indexed)
}

#[cfg(test)]
fn rgba_pixel_count(image: &RgbaImage) -> usize {
    usize::try_from(u64::from(image.width()).saturating_mul(u64::from(image.height())))
        .unwrap_or(usize::MAX)
}

#[cfg(test)]
fn median_cut_rgba(image: &RgbaImage, max_colors: u16, dither: bool) -> (Vec<[u8; 4]>, Vec<u8>) {
    let palette = PngQuantizeCache::new(&[]).palette_mut(image, max_colors);
    remap_rgba(image, palette, dither, default_remap_workers())
}

fn remap_rgba(
    image: &RgbaImage,
    palette: Vec<[u8; 4]>,
    dither: bool,
    workers: usize,
) -> (Vec<[u8; 4]>, Vec<u8>) {
    let indices = if dither {
        dither_rgba_indices(image, &palette)
    } else {
        nearest_rgba_indices(image, &palette, workers)
    };
    (palette, indices)
}

/// One median-cut palette per entry of `sizes`, in the same order.
fn median_cut_palettes(image: &RgbaImage, sizes: &[u16]) -> Vec<Vec<[u8; 4]>> {
    let (pixels, _) = image.as_raw().as_chunks::<4>();
    let pixel_count = pixels.len();
    let targets: Vec<usize> = sizes
        .iter()
        .map(|&size| usize::from(size).clamp(2, 256).min(pixel_count.max(1)))
        .collect();
    let target = targets.iter().copied().max().unwrap_or(1);
    let mut palettes: Vec<Option<Vec<[u8; 4]>>> = vec![None; sizes.len()];
    let mut storage = pixels.to_vec();
    let mut boxes = vec![ColorBox {
        range: 0..storage.len(),
        bounds: None,
        representative: None,
    }];
    let snapshot = |storage: &[[u8; 4]], boxes: &mut [ColorBox]| {
        let missing_pixels: usize = boxes
            .iter()
            .filter(|b| b.representative.is_none())
            .map(|b| b.range.len())
            .sum();
        let workers = if missing_pixels >= 262_144 && boxes.len() >= 2 {
            default_remap_workers().min(boxes.len())
        } else {
            1
        };
        if workers > 1 {
            let chunk_size = boxes.len().div_ceil(workers);
            std::thread::scope(|scope| {
                for box_chunk in boxes.chunks_mut(chunk_size) {
                    scope.spawn(move || {
                        for color_box in box_chunk {
                            color_box.representative.get_or_insert_with(|| {
                                box_representative(&storage[color_box.range.clone()])
                            });
                        }
                    });
                }
            });
        }
        let mut palette: Vec<_> = boxes
            .iter_mut()
            .map(|color_box| {
                *color_box
                    .representative
                    .get_or_insert_with(|| box_representative(&storage[color_box.range.clone()]))
            })
            .collect();
        if palette.is_empty() {
            palette.push([0, 0, 0, 255]);
        }
        palette
    };

    loop {
        for (palette, &size) in palettes.iter_mut().zip(&targets) {
            if palette.is_none() && boxes.len() >= size {
                *palette = Some(snapshot(&storage, &mut boxes));
            }
        }
        if boxes.len() >= target {
            break;
        }
        let Some((split_at, channel)) = next_split(&storage, &mut boxes) else {
            break;
        };
        let range = boxes[split_at].range.clone();
        let len = range.len();
        let mid = len / 2;
        if mid == 0 || mid == len {
            break;
        }
        storage[range.clone()].sort_unstable_by_key(|pixel| pixel[channel]);
        let split_point = range.start + mid;
        boxes[split_at].range = range.start..split_point;
        boxes[split_at].bounds = None;
        boxes[split_at].representative = None;
        boxes.push(ColorBox {
            range: split_point..range.end,
            bounds: None,
            representative: None,
        });
    }
    // Sizes the boxes never reached (no box left to split) get the final cut.
    palettes
        .into_iter()
        .map(|palette| palette.unwrap_or_else(|| snapshot(&storage, &mut boxes)))
        .collect()
}

struct ColorBox {
    /// Range into the shared packed RGBA pixel buffer so splits partition in
    /// place without allocating or retaining excess Vec capacities.
    range: std::ops::Range<usize>,
    // Only a split changes these bounds/representative. Compute lazily so the
    // final split and unchanged boxes across checkpoints avoid redundant scans.
    bounds: Option<([u8; 4], [u8; 4])>,
    representative: Option<[u8; 4]>,
}

fn next_split(storage: &[[u8; 4]], boxes: &mut [ColorBox]) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize, u8)> = None;
    for (box_index, color_box) in boxes.iter_mut().enumerate() {
        if color_box.range.len() < 2 {
            continue;
        }
        let (min, max) = *color_box
            .bounds
            .get_or_insert_with(|| box_bounds(&storage[color_box.range.clone()]));
        let channel = (0..4)
            .max_by_key(|&channel| max[channel].saturating_sub(min[channel]))
            .unwrap_or(0);
        let range = max[channel].saturating_sub(min[channel]);
        if range == 0 {
            continue;
        }
        if best.is_none_or(|(_, _, best_range)| range > best_range) {
            best = Some((box_index, channel, range));
        }
    }
    best.map(|(box_index, channel, _)| (box_index, channel))
}

fn box_bounds_serial(members: &[[u8; 4]]) -> ([u8; 4], [u8; 4]) {
    let mut min = [255_u8; 4];
    let mut max = [0_u8; 4];
    for &pixel in members {
        min[0] = min[0].min(pixel[0]);
        min[1] = min[1].min(pixel[1]);
        min[2] = min[2].min(pixel[2]);
        min[3] = min[3].min(pixel[3]);
        max[0] = max[0].max(pixel[0]);
        max[1] = max[1].max(pixel[1]);
        max[2] = max[2].max(pixel[2]);
        max[3] = max[3].max(pixel[3]);
    }
    (min, max)
}

fn box_bounds(members: &[[u8; 4]]) -> ([u8; 4], [u8; 4]) {
    if members.len() < 262_144 {
        return box_bounds_serial(members);
    }
    let workers = default_remap_workers();
    if workers <= 1 {
        return box_bounds_serial(members);
    }
    let chunk_size = members.len().div_ceil(workers);
    let partials = std::thread::scope(|scope| {
        let handles: Vec<_> = members
            .chunks(chunk_size)
            .map(|chunk| scope.spawn(move || box_bounds_serial(chunk)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or(([255; 4], [0; 4])))
            .collect::<Vec<_>>()
    });
    let mut min = [255_u8; 4];
    let mut max = [0_u8; 4];
    for (pmin, pmax) in partials {
        for c in 0..4 {
            min[c] = min[c].min(pmin[c]);
            max[c] = max[c].max(pmax[c]);
        }
    }
    (min, max)
}

fn box_centroid(members: &[[u8; 4]]) -> [u8; 4] {
    if members.is_empty() {
        return [0, 0, 0, 255];
    }
    // Chunk into 65,536-pixel blocks so inner sums stay in `u32` (max 16.7M)
    // for wider SIMD accumulation before folding into `u64`.
    let mut sum = [0_u64; 4];
    for chunk in members.chunks(65_536) {
        let mut block = [0_u32; 4];
        for &pixel in chunk {
            block[0] += u32::from(pixel[0]);
            block[1] += u32::from(pixel[1]);
            block[2] += u32::from(pixel[2]);
            block[3] += u32::from(pixel[3]);
        }
        sum[0] += u64::from(block[0]);
        sum[1] += u64::from(block[1]);
        sum[2] += u64::from(block[2]);
        sum[3] += u64::from(block[3]);
    }
    let count = u64::try_from(members.len()).unwrap_or(1);
    [
        (sum[0] / count) as u8,
        (sum[1] / count) as u8,
        (sum[2] / count) as u8,
        (sum[3] / count) as u8,
    ]
}

/// Prefer a real pixel from the box over the RGB mean. Averages of saturated
/// colors drift toward gray; a medoid keeps the original hue.
fn box_representative(members: &[[u8; 4]]) -> [u8; 4] {
    if members.is_empty() {
        return [0, 0, 0, 255];
    }
    let centroid = box_centroid(members);
    let mut best = members[0];
    let mut best_dist = u32::MAX;
    for &member in members {
        let dist = rgba_dist2(member, centroid);
        if dist < best_dist {
            best_dist = dist;
            best = member;
            if dist == 0 {
                break;
            }
        }
    }
    best
}

#[inline]
fn rgba_dist2(left: [u8; 4], right: [u8; 4]) -> u32 {
    let dr = i32::from(left[0]) - i32::from(right[0]);
    let dg = i32::from(left[1]) - i32::from(right[1]);
    let db = i32::from(left[2]) - i32::from(right[2]);
    let da = i32::from(left[3]) - i32::from(right[3]);
    (dr * dr + dg * dg + db * db + da * da) as u32
}

/// Nearest palette lookup. Linear scan is enough for tiny palettes; a 4D k-d
/// tree keeps High (256 colors) from doing a full scan on every pixel.
struct PaletteIndex<'a> {
    colors: &'a [[u8; 4]],
    nodes: Vec<KdNode>,
}

const KD_NONE: u16 = u16::MAX;

struct KdNode {
    color: [u8; 4],
    color_index: u8,
    axis: u8,
    left: u16,
    right: u16,
}

impl<'a> PaletteIndex<'a> {
    fn new(colors: &'a [[u8; 4]]) -> Self {
        let mut nodes = Vec::with_capacity(colors.len());
        if !colors.is_empty() {
            let mut order: Vec<u8> = (0..colors.len())
                .filter_map(|index| u8::try_from(index).ok())
                .collect();
            build_kd_node(colors, &mut order, 0, &mut nodes);
        }
        Self { colors, nodes }
    }

    #[inline]
    fn nearest(&self, query: [u8; 4]) -> u8 {
        if self.colors.is_empty() {
            return 0;
        }
        if self.colors.len() <= 16 || self.nodes.is_empty() {
            return nearest_linear(self.colors, query);
        }
        search_kd(&self.nodes, query)
    }
}

/// Direct-mapped 16384-entry L2-resident cache over [`PaletteIndex::nearest`].
/// Repeated UI/gradient RGBA colors resolve in one lookup with identical results.
struct NearestCache {
    entries: Vec<u64>,
}

impl NearestCache {
    const SLOTS: usize = 16_384;

    fn new() -> Self {
        Self {
            entries: vec![u64::MAX; Self::SLOTS],
        }
    }

    #[inline]
    fn nearest(&mut self, index: &PaletteIndex<'_>, query: [u8; 4]) -> u8 {
        let key = u32::from_ne_bytes(query);
        let slot = ((key.wrapping_mul(0x9e37_79b1)) >> 18) as usize;
        let entry = self.entries[slot];
        if (entry >> 8) == u64::from(key) {
            return entry as u8;
        }
        let best = index.nearest(query);
        self.entries[slot] = (u64::from(key) << 8) | u64::from(best);
        best
    }
}

fn nearest_linear(colors: &[[u8; 4]], query: [u8; 4]) -> u8 {
    let mut best_index = 0_u8;
    let mut best_dist = u32::MAX;
    for (palette_index, &candidate) in colors.iter().enumerate() {
        let dist = rgba_dist2(query, candidate);
        if dist < best_dist {
            best_dist = dist;
            best_index = palette_index as u8;
            if dist == 0 {
                break;
            }
        }
    }
    best_index
}

fn build_kd_node(
    colors: &[[u8; 4]],
    order: &mut [u8],
    depth: usize,
    nodes: &mut Vec<KdNode>,
) -> u16 {
    if order.is_empty() {
        return KD_NONE;
    }
    let axis = u8::try_from(depth % 4).unwrap_or(0);
    order.sort_unstable_by_key(|&index| colors[usize::from(index)][usize::from(axis)]);
    let mid = order.len() / 2;
    let Ok(node_id) = u16::try_from(nodes.len()) else {
        return KD_NONE;
    };
    if node_id == KD_NONE {
        return KD_NONE;
    }
    let color_index = order[mid];
    nodes.push(KdNode {
        color: colors[usize::from(color_index)],
        color_index,
        axis,
        left: KD_NONE,
        right: KD_NONE,
    });
    let left = build_kd_node(colors, &mut order[..mid], depth.saturating_add(1), nodes);
    let right = build_kd_node(
        colors,
        &mut order[mid.saturating_add(1)..],
        depth.saturating_add(1),
        nodes,
    );
    if let Some(node) = nodes.get_mut(usize::from(node_id)) {
        node.left = left;
        node.right = right;
    }
    node_id
}

#[inline]
fn search_kd(nodes: &[KdNode], query: [u8; 4]) -> u8 {
    let root = &nodes[0];
    let mut best_index = root.color_index;
    let mut best_dist = rgba_dist2(query, root.color);
    if best_dist == 0 {
        return best_index;
    }
    let mut stack = [(0_u16, 0_u32); 32];
    let mut sp = 1_usize;
    while sp > 0 {
        sp -= 1;
        let (node_id, min_plane_dist) = stack[sp];
        if min_plane_dist >= best_dist {
            continue;
        }
        let node = &nodes[usize::from(node_id)];
        let color = node.color;
        if node_id != 0 {
            let dist = rgba_dist2(query, color);
            if dist < best_dist {
                best_dist = dist;
                best_index = node.color_index;
                if dist == 0 {
                    return best_index;
                }
            }
        }
        let axis = usize::from(node.axis);
        let delta = i32::from(query[axis]) - i32::from(color[axis]);
        let (near, far) = if delta <= 0 {
            (node.left, node.right)
        } else {
            (node.right, node.left)
        };
        let plane = (delta * delta) as u32;
        if far != KD_NONE && plane < best_dist && sp < stack.len() {
            stack[sp] = (far, plane);
            sp += 1;
        }
        if near != KD_NONE && sp < stack.len() {
            stack[sp] = (near, 0);
            sp += 1;
        }
    }
    best_index
}
fn default_remap_workers() -> usize {
    static WORKERS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *WORKERS.get_or_init(|| {
        std::thread::available_parallelism().map_or(1, |threads| threads.get().min(8))
    })
}

fn nearest_rgba_indices(image: &RgbaImage, palette: &[[u8; 4]], max_workers: usize) -> Vec<u8> {
    let lookup = PaletteIndex::new(palette);
    let (pixels, _) = image.as_raw().as_chunks::<4>();
    let mut indices = vec![0_u8; pixels.len()];
    let workers = if pixels.len() >= 65_536 {
        max_workers.max(1)
    } else {
        1
    };
    if workers <= 1 {
        let mut cache = NearestCache::new();
        for (out, &pixel) in indices.iter_mut().zip(pixels) {
            *out = cache.nearest(&lookup, pixel);
        }
        return indices;
    }
    let chunk_size = pixels.len().div_ceil(workers);
    let lookup_ref = &lookup;
    std::thread::scope(|scope| {
        for (out_chunk, in_chunk) in indices
            .chunks_mut(chunk_size)
            .zip(pixels.chunks(chunk_size))
        {
            scope.spawn(move || {
                let mut cache = NearestCache::new();
                for (out, &pixel) in out_chunk.iter_mut().zip(in_chunk) {
                    *out = cache.nearest(lookup_ref, pixel);
                }
            });
        }
    });
    indices
}

/// Floyd–Steinberg remap so partial-alpha screenshots get speckle instead of a
/// flat, desaturated nearest-color assignment. Only the current and next rows
/// of diffusion error are kept, so a 4K window capture does not allocate an
/// 800 MB error plane.
fn dither_rgba_indices(image: &RgbaImage, palette: &[[u8; 4]]) -> Vec<u8> {
    let width = usize::try_from(image.width()).unwrap_or(0);
    let height = usize::try_from(image.height()).unwrap_or(0);
    let pixel_count = width.saturating_mul(height);
    let mut indices = vec![0_u8; pixel_count];
    if palette.is_empty() || width == 0 || height == 0 {
        return indices;
    }
    let lookup = PaletteIndex::new(palette);
    let mut cache = NearestCache::new();
    let mut last_query: Option<[u8; 4]> = None;
    let mut last_index: u8 = 0;
    let (pixels, _) = image.as_raw().as_chunks::<4>();
    // Keep right-neighbor (7/16) and sliding next-row (3/16, 5/16, 1/16)
    // errors in local registers so each pixel does 1 error read + 1 error write
    // instead of 4 read-modify-writes, with bit-identical saturating_add order.
    let mut current_error = vec![[0_i16; 4]; width + 2];
    let mut next_error = vec![[0_i16; 4]; width + 2];
    for (row_pixels, row_indices) in pixels
        .chunks_exact(width)
        .zip(indices.chunks_exact_mut(width))
    {
        let mut right_err = [0_i16; 4];
        let mut next_prev = [0_i16; 4];
        let mut next_cur = [0_i16; 4];
        for (x, (&pixel, out_index)) in row_pixels.iter().zip(row_indices.iter_mut()).enumerate() {
            let slot = x + 1;
            let row_err = current_error[slot];
            // Quantization errors stay within [-255, 255], so diffused sums are
            // bounded by [-252, 252] and can never overflow `i16`.
            let c0 = (i16::from(pixel[0]) + row_err[0] + right_err[0]).clamp(0, 255);
            let c1 = (i16::from(pixel[1]) + row_err[1] + right_err[1]).clamp(0, 255);
            let c2 = (i16::from(pixel[2]) + row_err[2] + right_err[2]).clamp(0, 255);
            let c3 = (i16::from(pixel[3]) + row_err[3] + right_err[3]).clamp(0, 255);
            let query = [c0 as u8, c1 as u8, c2 as u8, c3 as u8];
            let best_index = if last_query == Some(query) {
                last_index
            } else {
                let index = cache.nearest(&lookup, query);
                last_query = Some(query);
                last_index = index;
                index
            };
            *out_index = best_index;
            let chosen = palette[usize::from(best_index)];
            let q0 = c0 - i16::from(chosen[0]);
            let q1 = c1 - i16::from(chosen[1]);
            let q2 = c2 - i16::from(chosen[2]);
            let q3 = c3 - i16::from(chosen[3]);
            if (q0 | q1 | q2 | q3) == 0 {
                next_error[slot - 1] = next_prev;
                next_prev = next_cur;
                next_cur = [0; 4];
                right_err = [0; 4];
                continue;
            }
            next_error[slot - 1] = [
                next_prev[0] + (q0 * 3) / 16,
                next_prev[1] + (q1 * 3) / 16,
                next_prev[2] + (q2 * 3) / 16,
                next_prev[3] + (q3 * 3) / 16,
            ];
            next_prev = [
                next_cur[0] + (q0 * 5) / 16,
                next_cur[1] + (q1 * 5) / 16,
                next_cur[2] + (q2 * 5) / 16,
                next_cur[3] + (q3 * 5) / 16,
            ];
            next_cur = [q0 / 16, q1 / 16, q2 / 16, q3 / 16];
            right_err = [(q0 * 7) / 16, (q1 * 7) / 16, (q2 * 7) / 16, (q3 * 7) / 16];
        }
        next_error[width] = next_prev;
        std::mem::swap(&mut current_error, &mut next_error);
    }
    indices
}

#[cfg(test)]
fn rgba_at(image: &RgbaImage, index: u32) -> [u8; 4] {
    // Quantizer members are already row-major indices into packed RGBA8 pixels.
    let (pixels, _) = image.as_raw().as_chunks::<4>();
    pixels[index as usize]
}

/// Tag PNG output as sRGB with matching gAMA/cHRM. Untagged PNGs are treated as
/// generic RGB (gamma 1.8) on macOS ColorSync, so the compressed `<img>` preview
/// looks washed out next to the sRGB canvas even when the pixels did not change.
fn mark_png_as_srgb(encoder: &mut png::Encoder<&mut Vec<u8>>) {
    captures_history::mark_png_as_srgb(encoder);
}

fn encode_indexed_png(
    width: u32,
    height: u32,
    palette_colors: &[[u8; 4]],
    indices: &[u8],
) -> Result<Vec<u8>, String> {
    let mut palette = Vec::with_capacity(palette_colors.len().max(1) * 3);
    let mut trns = Vec::with_capacity(palette_colors.len());
    let mut has_transparency = false;
    for color in palette_colors {
        palette.push(color[0]);
        palette.push(color[1]);
        palette.push(color[2]);
        trns.push(color[3]);
        has_transparency |= color[3] < 255;
    }
    // png crate requires a non-empty palette for indexed images.
    if palette.is_empty() {
        palette.extend_from_slice(&[0, 0, 0]);
        trns.push(255);
    }
    let depth = match palette_colors.len() {
        0..=2 => png::BitDepth::One,
        3..=4 => png::BitDepth::Two,
        5..=16 => png::BitDepth::Four,
        _ => png::BitDepth::Eight,
    };

    let capacity =
        ((width as usize).saturating_mul(height as usize) / 4).clamp(4 * 1024, 2 * 1024 * 1024);
    let mut bytes = Vec::with_capacity(capacity);
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(depth);
        encoder.set_compression(png::Compression::High);
        // Palette indices are categorical, not intensities: byte-difference
        // filters like Paeth add noise and inflate the deflate stream, which
        // could make a "compressed" PNG larger than the original.
        encoder.set_filter(png::Filter::NoFilter);
        mark_png_as_srgb(&mut encoder);
        encoder.set_palette(palette);
        if has_transparency {
            encoder.set_trns(trns);
        }
        let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
        // PNG stores sub-byte samples most-significant first, padding each row
        // independently. Keep the palette (including alpha) and indices exact.
        let packed;
        let data = if depth == png::BitDepth::Eight {
            indices
        } else {
            let bits = depth as usize;
            let per_byte = 8 / bits;
            let row_bytes = (width as usize).div_ceil(per_byte);
            let mut buffer = Vec::with_capacity(row_bytes * height as usize);
            for row in indices.chunks(width as usize) {
                for chunk in row.chunks(per_byte) {
                    let mut byte = 0_u8;
                    for (offset, &index) in chunk.iter().enumerate() {
                        byte |= index << (8 - bits * (offset + 1));
                    }
                    buffer.push(byte);
                }
            }
            packed = buffer;
            packed.as_slice()
        };
        writer
            .write_image_data(data)
            .map_err(|error| error.to_string())?;
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;

    #[test]
    fn indexed_png_packing_preserves_pixels_alpha_and_row_boundaries() {
        for (colors, depth) in [
            (1, png::BitDepth::One),
            (2, png::BitDepth::One),
            (3, png::BitDepth::Two),
            (4, png::BitDepth::Two),
            (5, png::BitDepth::Four),
            (16, png::BitDepth::Four),
            (17, png::BitDepth::Eight),
            (256, png::BitDepth::Eight),
        ] {
            let palette: Vec<[u8; 4]> = (0..colors)
                .map(|index| {
                    let value = index as u8;
                    [value, 255 - value, value / 2, value]
                })
                .collect();
            for width in [1_u32, 2, 3, 7, 8, 9, 17] {
                let height = 19;
                let indices: Vec<u8> = (0..width * height)
                    .map(|index| (index % colors) as u8)
                    .collect();
                let bytes = encode_indexed_png(width, height, &palette, &indices)
                    .expect("indexed PNG encoded");
                let reader = png::Decoder::new(std::io::Cursor::new(&bytes))
                    .read_info()
                    .expect("PNG header");
                assert_eq!(reader.info().bit_depth, depth);
                assert_eq!(reader.info().color_type, png::ColorType::Indexed);
                assert_eq!(
                    reader.info().srgb,
                    Some(png::SrgbRenderingIntent::Perceptual)
                );
                let decoded = image::load_from_memory(&bytes)
                    .expect("packed PNG decodes")
                    .to_rgba8();
                assert_eq!(decoded.dimensions(), (width, height));
                let expected: Vec<u8> = indices
                    .iter()
                    .flat_map(|&index| palette[usize::from(index)])
                    .collect();
                assert_eq!(
                    decoded.as_raw(),
                    &expected,
                    "{colors} colors, width {width}"
                );
            }
        }
    }

    #[test]
    fn exact_palette_preserves_runs_revisited_colors_and_alpha() {
        let palette = vec![[0, 0, 0, 0], [0, 0, 0, 255], [7, 13, 19, 127]];
        let indices = vec![0, 0, 1, 1, 0, 0, 2, 2, 0, 1, 2, 2];
        let image = RgbaImage::from_fn(6, 2, |x, y| {
            Rgba(palette[usize::from(indices[(y * 6 + x) as usize])])
        });
        assert_eq!(exact_indexed_rgba(&image, 0), None);
        assert_eq!(exact_indexed_rgba(&image, 2), None);
        assert_eq!(exact_indexed_rgba(&image, 3), Some((palette, indices)));
        assert_eq!(
            exact_indexed_rgba(&RgbaImage::new(0, 0), 0),
            Some((vec![], vec![]))
        );

        for colors in [256, 257] {
            let image = RgbaImage::from_fn(colors * 2, 1, |x, _| {
                Rgba([(x / 2) as u8, (x / 512) as u8, 3, 255])
            });
            let expected = (colors == 256).then(|| {
                (
                    (0..256).map(|i| [i as u8, 0, 3, 255]).collect(),
                    (0..512).map(|i| (i / 2) as u8).collect(),
                )
            });
            assert_eq!(exact_indexed_rgba(&image, 256), expected);
        }
    }

    #[test]
    fn flat_rgba_lookup_matches_coordinate_access_across_rows() {
        for width in [1, 3, 17, 257] {
            for height in [1, 2, 11] {
                let image = RgbaImage::from_fn(width, height, |x, y| {
                    Rgba([
                        (x * 37) as u8,
                        (y * 71) as u8,
                        (x / 256 + y * 17) as u8,
                        (x + y * 11) as u8,
                    ])
                });
                for y in 0..height {
                    for x in 0..width {
                        assert_eq!(
                            rgba_at(&image, y * width + x),
                            image.get_pixel(x, y).0,
                            "{width}x{height}, pixel ({x}, {y})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn lossless_png_errors_keep_the_shipping_message_without_history_prefix() {
        let image = RgbaImage::new(0, 1);
        let expected = match captures_history::encode_png_with_quality(
            &image,
            CompressionType::Fast,
            FilterType::Sub,
        )
        .unwrap_err()
        {
            captures_history::Error::Image(message) => message,
            other => panic!("expected the history image error, got {other}"),
        };
        let actual = encode_png_export(&image, false, None).unwrap_err();
        assert_eq!(actual, expected);
        assert!(!actual.starts_with("image encoding failed:"));
    }

    // Regression oracle for the bounds-cache optimization: deliberately
    // recompute every box bound independently from the implementation.
    fn uncached_median_cut(
        image: &RgbaImage,
        colors: u16,
        dither: bool,
    ) -> (Vec<[u8; 4]>, Vec<u8>) {
        let count = rgba_pixel_count(image);
        let target = usize::from(colors).clamp(2, 256).min(count.max(1));
        let mut boxes: Vec<Vec<u32>> = vec![(0..count as u32).collect()];
        let to_pixels = |members: &[u32]| -> Vec<[u8; 4]> {
            members.iter().map(|&index| rgba_at(image, index)).collect()
        };
        while boxes.len() < target {
            let mut best: Option<(usize, usize, u8)> = None;
            for (index, members) in boxes.iter().enumerate() {
                if members.len() < 2 {
                    continue;
                }
                let pixels = to_pixels(members);
                let (min, max) = box_bounds(&pixels);
                let channel = (0..4)
                    .max_by_key(|&channel| max[channel] - min[channel])
                    .unwrap();
                let range = max[channel] - min[channel];
                if range > 0 && best.is_none_or(|(_, _, previous)| range > previous) {
                    best = Some((index, channel, range));
                }
            }
            let Some((index, channel, _)) = best else {
                break;
            };
            boxes[index].sort_unstable_by_key(|&pixel| rgba_at(image, pixel)[channel]);
            let mid = boxes[index].len() / 2;
            let right = boxes[index].split_off(mid);
            boxes.push(right);
        }
        let palette: Vec<_> = boxes
            .iter()
            .map(|members| box_representative(&to_pixels(members)))
            .collect();
        let indices = if dither {
            dither_rgba_indices(image, &palette)
        } else {
            nearest_rgba_indices(image, &palette, 1)
        };
        (palette, indices)
    }

    #[test]
    fn median_cut_matches_uncached_palette_order_indices_and_png_bytes() {
        let fixtures = [
            RgbaImage::new(0, 0),
            RgbaImage::from_pixel(1, 1, Rgba([13, 47, 99, 128])),
            RgbaImage::from_pixel(9, 7, Rgba([13, 47, 99, 128])),
            // Equal ranges exercise last-channel and first-box tie breaking.
            RgbaImage::from_fn(9, 9, |x, y| {
                Rgba([
                    (x * 17) as u8,
                    (y * 17) as u8,
                    (255 - x * 17) as u8,
                    (255 - y * 17) as u8,
                ])
            }),
            RgbaImage::from_fn(23, 17, |x, y| {
                Rgba([
                    (x * 11) as u8,
                    (y * 13) as u8,
                    (x * 37 + y * 71) as u8,
                    (x * 7 + y * 3) as u8,
                ])
            }),
        ];
        for image in &fixtures {
            for colors in [0, 1, 2, 3, 16, 64, 256, 300] {
                for dither in [false, true] {
                    let expected = uncached_median_cut(image, colors, dither);
                    assert_eq!(
                        median_cut_rgba(image, colors, dither),
                        expected,
                        "{:?}, {colors} colors, dither={dither}",
                        image.dimensions()
                    );
                    // This fixture always exceeds the palette budget and has
                    // partial alpha, so the shipping export must use median cut.
                    if image.dimensions() == (23, 17) {
                        let indexed = encode_indexed_png(23, 17, &expected.0, &expected.1).unwrap();
                        let lossless = captures_history::encode_png(image).unwrap();
                        let expected_png = if lossless.len() < indexed.len() {
                            lossless
                        } else {
                            indexed
                        };
                        assert_eq!(
                            encode_png_export_dithered(
                                image,
                                true,
                                Some(colors.clamp(2, 256)),
                                dither
                            )
                            .unwrap(),
                            expected_png
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn palette_kd_tree_finds_the_same_nearest_distance_as_linear_search() {
        let palette: Vec<[u8; 4]> = (0..32_u8)
            .map(|index| {
                [
                    index.wrapping_mul(7),
                    index.wrapping_mul(11),
                    index.wrapping_mul(3),
                    255 - index,
                ]
            })
            .collect();
        let lookup = PaletteIndex::new(&palette);
        for red in (0..=255).step_by(19) {
            for green in (0..=255).step_by(23) {
                for blue in (0..=255).step_by(29) {
                    let query = [red, green, blue, 200];
                    let kd = lookup.nearest(query);
                    let linear = nearest_linear(&palette, query);
                    assert_eq!(
                        rgba_dist2(query, palette[usize::from(kd)]),
                        rgba_dist2(query, palette[usize::from(linear)])
                    );
                }
            }
        }
    }

    #[test]
    fn partial_alpha_palette_output_is_deterministic_and_srgb() {
        let image = RgbaImage::from_fn(23, 17, |x, y| {
            Rgba([
                (x * 11) as u8,
                (y * 13) as u8,
                (x * 37 + y * 71) as u8,
                (x * 7 + y * 3) as u8,
            ])
        });
        let first = encode_png_export_dithered(&image, true, Some(16), true).unwrap();
        let second = encode_png_export_dithered(&image, true, Some(16), true).unwrap();
        assert_eq!(first, second);
        let reader = png::Decoder::new(std::io::Cursor::new(&first))
            .read_info()
            .unwrap();
        assert_eq!(reader.info().color_type, png::ColorType::Indexed);
        assert_eq!(
            reader.info().srgb,
            Some(png::SrgbRenderingIntent::Perceptual)
        );
    }
}
