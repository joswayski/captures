//! Shipping screenshot export policy, independent of host UI and filesystem I/O.

use std::borrow::Cow;

use image::RgbaImage;
use serde::{Deserialize, Serialize};

use crate::{
    PNG_MAXIMUM_COLOR_STEPS, composite_onto_white, encode_jpeg, encode_webp,
    encoding::{encode_jpeg_opaque_rgba, encode_jpeg_rgba},
    png::{PngQuantizeCache, encode_png_export_with, encode_png_quantized_shared},
    png_palette_colors_for_quality,
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Png,
    Jpeg,
    Webp,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportQuality {
    #[default]
    Preserve,
    Compress,
    Maximum,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct PngOptions {
    pub max_colors: Option<u16>,
}

/// Output-only dimensions. Percentage presets round width first, then derive
/// height from that width, matching the shipping editor's aspect-ratio policy.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ExportSize {
    #[default]
    Original,
    Percent {
        percent: u8,
    },
    Custom {
        width: u32,
        height: u32,
    },
}

impl ExportSize {
    pub fn dimensions(self, width: u32, height: u32) -> Result<(u32, u32), String> {
        let dimensions = match self {
            Self::Original => return Ok((width, height)),
            Self::Percent { percent } => {
                if !(1..=100).contains(&percent) || width == 0 || height == 0 {
                    return Err(
                        "Output percentage must be from 1 through 100 on a nonempty image.".into(),
                    );
                }
                let scaled_width = ((u64::from(width) * u64::from(percent) + 50) / 100).max(1);
                let scaled_height = ((scaled_width * u64::from(height) + u64::from(width) / 2)
                    / u64::from(width))
                .max(1);
                (scaled_width, scaled_height)
            }
            Self::Custom { width, height } => (u64::from(width), u64::from(height)),
        };
        if dimensions.0 == 0 || dimensions.1 == 0 || dimensions.0 > 16_384 || dimensions.1 > 16_384
        {
            return Err("Output dimensions must be from 1 through 16,384 pixels.".into());
        }
        if dimensions.0 * dimensions.1 > 100_000_000 {
            return Err("Output size is limited to 100 million pixels.".into());
        }
        Ok((dimensions.0 as u32, dimensions.1 as u32))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub quality: ExportQuality,
    pub quality_value: u8,
    pub max_size_bytes: Option<u64>,
    pub png: PngOptions,
    #[serde(default)]
    pub size: ExportSize,
}

/// Resize transient export pixels, never the document. Lanczos3 operates on
/// premultiplied sRGB channels so invisible RGB cannot bleed into visible edges.
/// This is deterministic across native hosts, not browser-kernel pixel parity.
/// Original/equal dimensions borrow the exact pixels, including transparent RGB.
pub fn resize_for_export(
    image: &RgbaImage,
    size: ExportSize,
) -> Result<Cow<'_, RgbaImage>, String> {
    let (width, height) = size.dimensions(image.width(), image.height())?;
    if (width, height) == image.dimensions() {
        return Ok(Cow::Borrowed(image));
    }
    if image.width() == 0 || image.height() == 0 {
        return Err("Cannot resize an empty image.".into());
    }
    if captures_history::is_opaque(image.as_raw()) {
        return Ok(Cow::Owned(resize_opaque_lanczos3(image, width, height)));
    }
    Ok(Cow::Owned(resize_premultiplied_lanczos3(
        image, width, height,
    )))
}

/// `value.round() as u8`, also equal to rounding `value.clamp(0.0, 255.0)`,
/// for every `f32` (checked over all bit patterns), without `round`: a libm
/// call per channel on baseline x86-64. Truncation and the remainder are exact
/// in this range.
#[inline]
fn round_to_u8(value: f32) -> u8 {
    let value = value.clamp(0.0, 255.0);
    let whole = value as u8;
    whole + u8::from(value - f32::from(whole) >= 0.5)
}

struct AxisKernel {
    starts: Vec<usize>,
    offsets: Vec<usize>,
    weights: Vec<f32>,
}

fn lanczos3_weight(x: f32) -> f32 {
    let ax = x.abs();
    if ax < 1e-6 {
        1.0
    } else if ax < 3.0 {
        let pi_x = std::f32::consts::PI * ax;
        let pi_x_3 = pi_x / 3.0;
        (pi_x.sin() / pi_x) * (pi_x_3.sin() / pi_x_3)
    } else {
        0.0
    }
}

fn build_lanczos3_kernel(src_len: usize, dst_len: usize) -> AxisKernel {
    let ratio = src_len as f32 / dst_len as f32;
    let filter_scale = ratio.max(1.0);
    let support = 3.0 * filter_scale;
    let inv_scale = 1.0 / filter_scale;

    let mut starts = Vec::with_capacity(dst_len);
    let mut offsets = Vec::with_capacity(dst_len + 1);
    let mut weights = Vec::with_capacity(dst_len * ((support.ceil() as usize) * 2 + 2));
    offsets.push(0);

    for out in 0..dst_len {
        let center = (out as f32 + 0.5) * ratio;
        let mut left = (center - support).floor().max(0.0) as usize;
        let right = (center + support)
            .ceil()
            .min(src_len as f32)
            .max((left + 1) as f32) as usize;
        let base = weights.len();
        let mut sum = 0.0_f32;
        for src in left..right {
            let w = lanczos3_weight(((src as f32 + 0.5) - center) * inv_scale);
            weights.push(w);
            sum += w;
        }
        // Trim exact zero endpoint taps (from floor/ceil padding at |x| >= 3.0)
        // so both passes skip dead multiply-adds with bit-identical results.
        let mut trim_head = 0_usize;
        while base + trim_head + 1 < weights.len() && weights[base + trim_head] == 0.0 {
            trim_head += 1;
        }
        if trim_head > 0 {
            weights.drain(base..base + trim_head);
            left += trim_head;
        }
        while weights.len() > base + 1 && weights[weights.len() - 1] == 0.0 {
            weights.pop();
        }
        starts.push(left);
        if sum != 0.0 {
            let inv_sum = 1.0 / sum;
            for w in &mut weights[base..] {
                *w *= inv_sum;
            }
        }
        offsets.push(weights.len());
    }
    AxisKernel {
        starts,
        offsets,
        weights,
    }
}

fn resize_workers(rows: usize) -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    if rows < 64 || cpus <= 1 {
        1
    } else {
        cpus.min(rows / 32).max(1)
    }
}

/// Two-pass separable opaque sRGB Lanczos3 resizer directly from `&[u8]` into
/// `RgbaImage`. Parallelizes both passes with scoped OS threads (avoiding
/// Rayon's permanent global thread pool) and flips the vertical pass so every
/// tap streams sequentially over contiguous row memory.
fn resize_opaque_lanczos3(image: &RgbaImage, dst_w: u32, dst_h: u32) -> RgbaImage {
    let src_w = image.width() as usize;
    let src_h = image.height() as usize;
    let dst_w_u = dst_w as usize;
    let dst_h_u = dst_h as usize;
    let h_kernel = build_lanczos3_kernel(src_w, dst_w_u);
    let v_kernel = build_lanczos3_kernel(src_h, dst_h_u);
    let src_raw = image.as_raw();
    let src_stride = src_w * 4;

    let horiz_stride = dst_w_u * 3;
    let mut horiz = vec![0.0_f32; src_h * horiz_stride];
    let h_workers = resize_workers(src_h);
    let h_rows_per_band = src_h.div_ceil(h_workers).max(1);
    let horiz_band = |start_y: usize, out_band: &mut [f32]| {
        for (offset, out_row) in out_band.chunks_exact_mut(horiz_stride).enumerate() {
            let y = start_y + offset;
            let src_row = &src_raw[y * src_stride..(y + 1) * src_stride];
            for (x, out_px) in out_row.chunks_exact_mut(3).enumerate() {
                let start = h_kernel.starts[x];
                let ws = &h_kernel.weights[h_kernel.offsets[x]..h_kernel.offsets[x + 1]];
                let mut r = 0.0_f32;
                let mut g = 0.0_f32;
                let mut b = 0.0_f32;
                let tap_pixels = &src_row[start * 4..(start + ws.len()) * 4];
                for (px, &w) in tap_pixels.chunks_exact(4).zip(ws) {
                    r += f32::from(px[0]) * w;
                    g += f32::from(px[1]) * w;
                    b += f32::from(px[2]) * w;
                }
                out_px[0] = r;
                out_px[1] = g;
                out_px[2] = b;
            }
        }
    };
    if h_workers <= 1 {
        horiz_band(0, &mut horiz);
    } else {
        std::thread::scope(|scope| {
            for (band_idx, out_band) in horiz.chunks_mut(h_rows_per_band * horiz_stride).enumerate()
            {
                let start_y = band_idx * h_rows_per_band;
                scope.spawn(move || horiz_band(start_y, out_band));
            }
        });
    }

    let mut output = vec![0_u8; dst_w_u * dst_h_u * 4];
    let dst_stride = dst_w_u * 4;
    const TILE: usize = 64;
    let v_workers = resize_workers(dst_h_u);
    let v_rows_per_band = dst_h_u.div_ceil(v_workers).max(1);
    let horiz_ref = &horiz;
    let vert_band = |start_y: usize, out_band: &mut [u8]| {
        let mut acc = [0.0_f32; TILE * 3];
        for (offset, out_row) in out_band.chunks_exact_mut(dst_stride).enumerate() {
            let y = start_y + offset;
            let start = v_kernel.starts[y];
            let ws = &v_kernel.weights[v_kernel.offsets[y]..v_kernel.offsets[y + 1]];
            let mut x0 = 0;
            while x0 < dst_w_u {
                let len = (dst_w_u - x0).min(TILE);
                let acc_slice = &mut acc[..len * 3];
                acc_slice.fill(0.0);
                for (i, &w) in ws.iter().enumerate() {
                    let row_slice = &horiz_ref[(start + i) * horiz_stride + x0 * 3..][..len * 3];
                    for (a, &p) in acc_slice.iter_mut().zip(row_slice) {
                        *a += p * w;
                    }
                }
                let out_tile = &mut out_row[x0 * 4..(x0 + len) * 4];
                for (out_px, a) in out_tile.chunks_exact_mut(4).zip(acc_slice.chunks_exact(3)) {
                    out_px[0] = round_to_u8(a[0]);
                    out_px[1] = round_to_u8(a[1]);
                    out_px[2] = round_to_u8(a[2]);
                    out_px[3] = 255;
                }
                x0 += len;
            }
        }
    };
    if v_workers <= 1 {
        vert_band(0, &mut output);
    } else {
        std::thread::scope(|scope| {
            for (band_idx, out_band) in output.chunks_mut(v_rows_per_band * dst_stride).enumerate()
            {
                let start_y = band_idx * v_rows_per_band;
                scope.spawn(move || vert_band(start_y, out_band));
            }
        });
    }

    RgbaImage::from_raw(dst_w, dst_h, output).expect("exact output dimensions")
}

/// Two-pass separable premultiplied sRGB Lanczos3 resizer directly from `&[u8]`
/// into `RgbaImage`, avoiding the full-size input and output `Rgba32FImage`
/// allocations (~260 MB saved at 4K) while running both passes across rows.
fn resize_premultiplied_lanczos3(image: &RgbaImage, dst_w: u32, dst_h: u32) -> RgbaImage {
    let src_w = image.width() as usize;
    let src_h = image.height() as usize;
    let dst_w_u = dst_w as usize;
    let dst_h_u = dst_h as usize;
    let h_kernel = build_lanczos3_kernel(src_w, dst_w_u);
    let v_kernel = build_lanczos3_kernel(src_h, dst_h_u);
    let src_raw = image.as_raw();
    let src_stride = src_w * 4;

    // Accumulate `pixel * alpha * w` and `alpha * w` directly in [0..255] units
    // into a flat SIMD-friendly buffer so the inner horizontal tap loop skips
    // `inv_255` multiplies while preserving full f32 precision for low-alpha pixels.
    let horiz_stride = dst_w_u * 4;
    let mut horiz = vec![0.0_f32; src_h * horiz_stride];
    let h_workers = resize_workers(src_h);
    let h_rows_per_band = src_h.div_ceil(h_workers).max(1);
    let horiz_band = |start_y: usize, out_band: &mut [f32]| {
        for (offset, out_row) in out_band.chunks_exact_mut(horiz_stride).enumerate() {
            let y = start_y + offset;
            let src_row = &src_raw[y * src_stride..(y + 1) * src_stride];
            for (x, out_px) in out_row.chunks_exact_mut(4).enumerate() {
                let start = h_kernel.starts[x];
                let ws = &h_kernel.weights[h_kernel.offsets[x]..h_kernel.offsets[x + 1]];
                let mut r = 0.0_f32;
                let mut g = 0.0_f32;
                let mut b = 0.0_f32;
                let mut a = 0.0_f32;
                let tap_pixels = &src_row[start * 4..(start + ws.len()) * 4];
                for (px, &w) in tap_pixels.chunks_exact(4).zip(ws) {
                    let wa = w * f32::from(px[3]);
                    r += f32::from(px[0]) * wa;
                    g += f32::from(px[1]) * wa;
                    b += f32::from(px[2]) * wa;
                    a += wa;
                }
                out_px[0] = r;
                out_px[1] = g;
                out_px[2] = b;
                out_px[3] = a;
            }
        }
    };
    if h_workers <= 1 {
        horiz_band(0, &mut horiz);
    } else {
        std::thread::scope(|scope| {
            for (band_idx, out_band) in horiz.chunks_mut(h_rows_per_band * horiz_stride).enumerate()
            {
                let start_y = band_idx * h_rows_per_band;
                scope.spawn(move || horiz_band(start_y, out_band));
            }
        });
    }

    let mut output = vec![0_u8; dst_w_u * dst_h_u * 4];
    let dst_stride = dst_w_u * 4;
    const TILE: usize = 64;
    let v_workers = resize_workers(dst_h_u);
    let v_rows_per_band = dst_h_u.div_ceil(v_workers).max(1);
    let horiz_ref = &horiz;
    let vert_band = |start_y: usize, out_band: &mut [u8]| {
        let mut acc = [0.0_f32; TILE * 4];
        for (offset, out_row) in out_band.chunks_exact_mut(dst_stride).enumerate() {
            let y = start_y + offset;
            let start = v_kernel.starts[y];
            let ws = &v_kernel.weights[v_kernel.offsets[y]..v_kernel.offsets[y + 1]];
            let mut x0 = 0;
            while x0 < dst_w_u {
                let len = (dst_w_u - x0).min(TILE);
                let acc_slice = &mut acc[..len * 4];
                acc_slice.fill(0.0);
                for (i, &w) in ws.iter().enumerate() {
                    let row_slice = &horiz_ref[(start + i) * horiz_stride + x0 * 4..][..len * 4];
                    for (sum, &p) in acc_slice.iter_mut().zip(row_slice) {
                        *sum += p * w;
                    }
                }
                let out_tile = &mut out_row[x0 * 4..(x0 + len) * 4];
                for (out_px, rgba) in out_tile.chunks_exact_mut(4).zip(acc_slice.chunks_exact(4)) {
                    let alpha = rgba[3].clamp(0.0, 255.0);
                    let alpha_byte = round_to_u8(alpha);
                    if alpha_byte == 0 {
                        out_px.copy_from_slice(&[0, 0, 0, 0]);
                    } else {
                        let inv_alpha = 1.0 / alpha;
                        out_px[0] = round_to_u8(rgba[0] * inv_alpha);
                        out_px[1] = round_to_u8(rgba[1] * inv_alpha);
                        out_px[2] = round_to_u8(rgba[2] * inv_alpha);
                        out_px[3] = alpha_byte;
                    }
                }
                x0 += len;
            }
        }
    };
    if v_workers <= 1 {
        vert_band(0, &mut output);
    } else {
        std::thread::scope(|scope| {
            for (band_idx, out_band) in output.chunks_mut(v_rows_per_band * dst_stride).enumerate()
            {
                let start_y = band_idx * v_rows_per_band;
                scope.spawn(move || vert_band(start_y, out_band));
            }
        });
    }

    RgbaImage::from_raw(dst_w, dst_h, output).expect("exact output dimensions")
}

pub fn encode_export(image: &RgbaImage, options: ExportOptions) -> Result<Vec<u8>, String> {
    encode_export_with(image, options, None)
}

/// [`encode_export`] for an image whose Preserve PNG the caller already has:
/// `lossless` must be `captures_history::encode_png(image)`. PNG exports at
/// the image's own size use it instead of encoding it again (Preserve, the
/// check that Compress is never larger, Maximum's first try), so the bytes
/// are the same as [`encode_export`]'s.
pub fn encode_export_with_lossless_png(
    image: &RgbaImage,
    options: ExportOptions,
    lossless: &[u8],
) -> Result<Vec<u8>, String> {
    encode_export_with(image, options, Some(lossless))
}

fn encode_export_with(
    image: &RgbaImage,
    options: ExportOptions,
    lossless: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let resized = resize_for_export(image, options.size)?;
    // `lossless` encodes the image at its own size only.
    let lossless = lossless.filter(|_| matches!(resized, Cow::Borrowed(_)));
    let image = resized.as_ref();
    let Some(maximum) = options.max_size_bytes else {
        return encode_without_limit(image, options, lossless);
    };

    let quality_ceiling = match options.quality {
        ExportQuality::Compress => options.quality_value,
        ExportQuality::Preserve | ExportQuality::Maximum => 100,
    };

    if options.format == ExportFormat::Jpeg {
        // Skip the 3-byte RGB copy completely when every pixel is opaque;
        // composite onto white once for translucent images.
        let flattened =
            (!captures_history::is_opaque(image.as_raw())).then(|| composite_onto_white(image));
        let encode_q = |quality: u8| match &flattened {
            Some(rgb) => encode_jpeg(rgb, quality),
            None => encode_jpeg_opaque_rgba(image, quality),
        };
        let preserve = encode_q(100)?;
        if encoded_len(&preserve) <= maximum {
            return Ok(preserve);
        }
        let maximum_quality = quality_ceiling.clamp(40, 100);
        let minimum = encode_q(40)?;
        if encoded_len(&minimum) > maximum {
            return Err(
                "JPEG cannot meet the requested maximum at the supported quality range; reduce the output size or raise the limit"
                    .to_owned(),
            );
        }

        let parallel_search = image.width() as usize * image.height() as usize >= 262_144;
        return binary_search_quality(
            minimum,
            41,
            maximum_quality.min(99),
            maximum,
            parallel_search,
            &encode_q,
        );
    }

    // Highest quality that still fits: start from an uncompressed/preserve
    // encode. A large cap must not keep a previous low-quality encode just
    // because it already fit.
    let preserve = encode_without_limit(
        image,
        ExportOptions {
            quality: ExportQuality::Preserve,
            quality_value: 100,
            max_size_bytes: None,
            png: PngOptions::default(),
            ..options
        },
        lossless,
    )?;
    if encoded_len(&preserve) <= maximum {
        return Ok(preserve);
    }

    match options.format {
        ExportFormat::Jpeg => unreachable!("handled above"),
        ExportFormat::Png => {
            let mut best: Option<Vec<u8>> = None;
            let mut cache = PngQuantizeCache::new(&PNG_MAXIMUM_COLOR_STEPS);
            cache.prepare_for_search(image);
            // Dither first (matches Compress), then posterize if diffusion
            // noise prevents an indexed image from meeting the hard cap.
            let steps: Vec<(u16, bool)> = PNG_MAXIMUM_COLOR_STEPS
                .into_iter()
                .flat_map(|colors| [(colors, true), (colors, false)])
                .collect();
            static MAX_BATCH_THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
            let cpus = *MAX_BATCH_THREADS.get_or_init(|| {
                std::thread::available_parallelism().map_or(1, |threads| threads.get())
            });
            let max_batch = if cache.is_partial_alpha() {
                cpus.min(4)
            } else {
                // Parallel batch steps run with single-threaded quantette (`workers = 1`),
                // so running up to 6 steps in parallel saturates cores during the
                // single-threaded `Compression::Best` deflate pass without oversubscribing.
                cpus.clamp(2, 6)
            };
            let mut cursor = 0;
            while cursor < steps.len() {
                // Start with a 2-step batch (256 dithered/undithered) so caps
                // that fit at 256 colors never do speculative smaller palettes.
                let batch_len = if cursor == 0 {
                    2.min(steps.len())
                } else {
                    max_batch.min(steps.len() - cursor)
                };
                let batch = &steps[cursor..cursor + batch_len];
                cursor += batch_len;
                let results: Vec<Result<Vec<u8>, String>> = if batch.len() == 1 {
                    let (colors, dither) = batch[0];
                    vec![encode_png_quantized_shared(
                        image, colors, dither, &cache, max_batch,
                    )]
                } else {
                    let cache_ref = &cache;
                    std::thread::scope(|scope| {
                        let handles: Vec<_> = batch
                            .iter()
                            .map(|&(colors, dither)| {
                                scope.spawn(move || {
                                    encode_png_quantized_shared(image, colors, dither, cache_ref, 1)
                                })
                            })
                            .collect();
                        handles
                            .into_iter()
                            .map(|handle| {
                                handle
                                    .join()
                                    .unwrap_or_else(|_| Err("PNG budget search panicked".into()))
                            })
                            .collect()
                    })
                };
                let mut found = false;
                for result in results {
                    let candidate = result?;
                    let fits = encoded_len(&candidate) <= maximum;
                    best = Some(candidate);
                    if fits {
                        found = true;
                        break;
                    }
                }
                if found {
                    break;
                }
            }
            let best = best.ok_or_else(|| {
                "PNG cannot meet the requested maximum; reduce the output size or raise the limit"
                    .to_owned()
            })?;
            if encoded_len(&best) <= maximum {
                Ok(best)
            } else {
                Err(
                    "the PNG is larger than the requested maximum even after reducing colors; reduce the output size, raise the limit, or switch to JPEG for more aggressive size control"
                        .to_owned(),
                )
            }
        }
        ExportFormat::Webp => {
            let minimum = encode_webp(image, Some(1))?;
            if encoded_len(&minimum) > maximum {
                return Err(
                    "WebP cannot meet the requested maximum at the supported quality range; reduce the output size or raise the limit"
                        .to_owned(),
                );
            }
            let parallel_search = image.width() as usize * image.height() as usize >= 65_536;
            binary_search_quality(
                minimum,
                2,
                quality_ceiling.clamp(1, 100),
                maximum,
                parallel_search,
                &|quality| encode_webp(image, Some(quality)),
            )
        }
    }
}

fn encode_without_limit(
    image: &RgbaImage,
    options: ExportOptions,
    lossless: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    match options.format {
        ExportFormat::Png => {
            let max_colors = match options.quality {
                ExportQuality::Preserve => None,
                ExportQuality::Compress => options
                    .png
                    .max_colors
                    .filter(|count| *count > 0)
                    .or_else(|| png_palette_colors_for_quality(options.quality_value)),
                ExportQuality::Maximum => Some(
                    options
                        .png
                        .max_colors
                        .filter(|count| *count > 0)
                        .unwrap_or(64),
                ),
            };
            encode_png_export_with(
                image,
                !matches!(options.quality, ExportQuality::Preserve),
                max_colors,
                true,
                lossless,
            )
        }
        ExportFormat::Jpeg => {
            let quality = if matches!(options.quality, ExportQuality::Preserve) {
                100
            } else {
                options.quality_value
            };
            encode_jpeg_rgba(image, quality)
        }
        ExportFormat::Webp => {
            let quality = match options.quality {
                ExportQuality::Preserve => None,
                ExportQuality::Compress => Some(options.quality_value.clamp(1, 100)),
                ExportQuality::Maximum => Some(options.quality_value.clamp(1, 100).min(80)),
            };
            encode_webp(image, quality)
        }
    }
}

/// Exact binary search for the highest quality in `low..=high` whose encoded
/// output fits within `maximum`. On large images, speculatively evaluates `mid`
/// alongside both next-level midpoints (`mid_low`, `mid_high`) in one scoped
/// thread round, resolving two binary-search levels per wall-clock step while
/// following the exact same branch sequence as sequential binary search.
fn binary_search_quality<F>(
    mut best: Vec<u8>,
    mut low: u8,
    mut high: u8,
    maximum: u64,
    parallel: bool,
    encode: &F,
) -> Result<Vec<u8>, String>
where
    F: Fn(u8) -> Result<Vec<u8>, String> + Sync,
{
    let allow_parallel =
        parallel && std::thread::available_parallelism().map_or(1, |n| n.get()) >= 3;
    while low <= high {
        let mid = low + (high - low) / 2;
        if allow_parallel && high - low >= 2 {
            let high_low = mid.saturating_add(1);
            let low_high = mid.saturating_sub(1);
            let next_high = (high_low <= high).then(|| high_low + (high - high_low) / 2);
            let next_low = (low <= low_high).then(|| low + (low_high - low) / 2);
            let (mid_res, low_res, high_res) = std::thread::scope(|scope| {
                let low_handle = next_low.map(|q| scope.spawn(move || encode(q)));
                let high_handle = next_high.map(|q| scope.spawn(move || encode(q)));
                let mid_res = encode(mid);
                let low_res = low_handle.map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err("export worker panicked".to_owned()))
                });
                let high_res = high_handle.map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err("export worker panicked".to_owned()))
                });
                (mid_res, low_res, high_res)
            });
            let mid_bytes = mid_res?;
            if encoded_len(&mid_bytes) <= maximum {
                best = mid_bytes;
                low = high_low;
                if let (Some(q), Some(res)) = (next_high, high_res) {
                    let bytes = res?;
                    if encoded_len(&bytes) <= maximum {
                        best = bytes;
                        low = q.saturating_add(1);
                    } else {
                        high = q - 1;
                    }
                }
            } else {
                high = low_high;
                if let (Some(q), Some(res)) = (next_low, low_res) {
                    let bytes = res?;
                    if encoded_len(&bytes) <= maximum {
                        best = bytes;
                        low = q.saturating_add(1);
                    } else {
                        high = q - 1;
                    }
                }
            }
        } else {
            let candidate = encode(mid)?;
            if encoded_len(&candidate) <= maximum {
                best = candidate;
                low = mid.saturating_add(1);
            } else {
                high = mid - 1;
            }
        }
    }
    Ok(best)
}

fn encoded_len(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;

    #[test]
    fn output_dimensions_round_width_first_and_enforce_both_limits() {
        assert_eq!(
            ExportSize::Percent { percent: 50 }.dimensions(5, 8),
            Ok((3, 5))
        );
        assert_eq!(
            ExportSize::Percent { percent: 75 }.dimensions(73, 41),
            Ok((55, 31))
        );
        assert_eq!(
            ExportSize::Percent { percent: 50 }.dimensions(1, 9),
            Ok((1, 9))
        );
        for percent in [0, 101, 255] {
            assert!(ExportSize::Percent { percent }.dimensions(5, 8).is_err());
        }
        for (width, height, accepted) in [
            (0, 1, false),
            (1, 0, false),
            (16_384, 1, true),
            (16_385, 1, false),
            (1, 16_385, false),
            (10_000, 10_000, true),
            (10_000, 10_001, false),
            (u32::MAX, u32::MAX, false),
        ] {
            assert_eq!(
                ExportSize::Custom { width, height }
                    .dimensions(5, 8)
                    .is_ok(),
                accepted
            );
        }
    }

    #[test]
    fn resize_borrows_unchanged_pixels_and_filters_premultiplied_alpha() {
        let mut image = RgbaImage::from_pixel(2, 1, Rgba([255, 0, 0, 255]));
        image.put_pixel(1, 0, Rgba([0, 0, 255, 0]));
        for size in [
            ExportSize::Original,
            ExportSize::Custom {
                width: 2,
                height: 1,
            },
        ] {
            assert!(matches!(
                resize_for_export(&image, size).unwrap(),
                Cow::Borrowed(_)
            ));
        }
        let small = resize_for_export(
            &image,
            ExportSize::Custom {
                width: 1,
                height: 1,
            },
        )
        .unwrap();
        assert_eq!(
            small.get_pixel(0, 0).0,
            [255, 0, 0, 128],
            "hidden blue must not bleed into red"
        );
        assert_eq!(
            image.get_pixel(1, 0).0,
            [0, 0, 255, 0],
            "input is untouched"
        );
        let faint = RgbaImage::from_pixel(3, 2, Rgba([17, 91, 203, 1]));
        let large = resize_for_export(
            &faint,
            ExportSize::Custom {
                width: 7,
                height: 5,
            },
        )
        .unwrap();
        assert!(
            large.pixels().all(|pixel| pixel.0 == [17, 91, 203, 1]),
            "premultiplication must retain low-alpha precision"
        );
    }

    #[test]
    fn every_encoder_uses_requested_size_and_enforces_the_byte_budget() {
        let image = RgbaImage::from_pixel(5, 8, Rgba([19, 71, 193, 255]));
        for format in [ExportFormat::Png, ExportFormat::Jpeg, ExportFormat::Webp] {
            let options = ExportOptions {
                format,
                quality: ExportQuality::Preserve,
                quality_value: 100,
                max_size_bytes: None,
                png: PngOptions::default(),
                size: ExportSize::Percent { percent: 50 },
            };
            let bytes = encode_export(&image, options).unwrap();
            let decoded = image::load_from_memory(&bytes).unwrap().into_rgba8();
            assert_eq!(decoded.dimensions(), (3, 5));
            if format != ExportFormat::Jpeg {
                assert!(decoded.pixels().all(|pixel| pixel.0 == [19, 71, 193, 255]));
            }
            assert!(
                encode_export(
                    &image,
                    ExportOptions {
                        max_size_bytes: Some(0),
                        ..options
                    }
                )
                .is_err()
            );
        }
    }

    fn fixture() -> RgbaImage {
        RgbaImage::from_fn(73, 41, |x, y| {
            Rgba([
                (x * 29 + y * 3) as u8,
                (x * 7 + y * 31) as u8,
                (x * y + 113) as u8,
                (x * 11 + y * 17) as u8,
            ])
        })
    }

    fn fingerprint(bytes: &[u8]) -> (usize, u64) {
        let hash = bytes.iter().fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        });
        (bytes.len(), hash)
    }

    #[test]
    fn outputs_match_shipping_encoder_fingerprints() {
        let image = fixture();
        let cases = [
            (
                ExportFormat::Png,
                ExportQuality::Preserve,
                100,
                None,
                (12_154, 0x38b1_a61a_97e0_d307),
            ),
            (
                ExportFormat::Png,
                ExportQuality::Compress,
                55,
                None,
                (1_977, 0xd67e_c8da_431a_2f20),
            ),
            (
                ExportFormat::Png,
                ExportQuality::Compress,
                92,
                Some(37),
                (2_059, 0xe260_7f36_508d_ebe5),
            ),
            (
                ExportFormat::Jpeg,
                ExportQuality::Preserve,
                40,
                None,
                (10_786, 0xe70d_ef09_c71f_5c99),
            ),
            (
                ExportFormat::Jpeg,
                ExportQuality::Compress,
                73,
                None,
                (3_413, 0xbd41_9905_762d_e4c5),
            ),
            (
                ExportFormat::Webp,
                ExportQuality::Preserve,
                1,
                None,
                (1_496, 0x6352_562b_03f2_f469),
            ),
            (
                ExportFormat::Webp,
                ExportQuality::Compress,
                67,
                None,
                (2_126, 0x01b8_e798_eef2_6a24),
            ),
            (
                ExportFormat::Webp,
                ExportQuality::Maximum,
                100,
                None,
                (2_426, 0x3f2e_122b_74f2_a922),
            ),
        ];
        for (format, quality, quality_value, max_colors, expected) in cases {
            let bytes = encode_export(
                &image,
                ExportOptions {
                    format,
                    quality,
                    quality_value,
                    max_size_bytes: None,
                    png: PngOptions { max_colors },
                    size: ExportSize::Original,
                },
            )
            .unwrap();
            assert_eq!(fingerprint(&bytes), expected, "{format:?} {quality:?}");
        }
    }

    #[test]
    fn png_budget_search_matches_the_original_compress_candidates_byte_for_byte() {
        let fixtures = [
            fixture(),
            RgbaImage::from_fn(73, 41, |x, y| {
                Rgba([(x * 29) as u8, (y * 31) as u8, (x * y) as u8, 255])
            }),
            RgbaImage::from_fn(73, 41, |x, y| {
                Rgba([
                    (x * 29) as u8,
                    (y * 31) as u8,
                    (x * y) as u8,
                    if x < 17 { 0 } else { 255 },
                ])
            }),
            RgbaImage::from_pixel(73, 41, Rgba([17, 91, 203, 128])),
            // Over 256 colors with partial alpha: every step shares one median cut.
            RgbaImage::from_fn(96, 64, |x, y| {
                Rgba([
                    (x * 2) as u8,
                    (y * 3) as u8,
                    ((x + y) * 5 / 4) as u8,
                    (64 + x + y) as u8,
                ])
            }),
        ];
        for image in fixtures {
            let preserve = captures_history::encode_png(&image).unwrap();
            // Use the unchanged public Compress encoder as the old search's
            // oracle, including its lossless-size comparison and fallback.
            let candidates: Vec<_> = PNG_MAXIMUM_COLOR_STEPS
                .into_iter()
                .flat_map(|colors| {
                    [true, false].map(|dither| {
                        crate::encode_png_export_dithered(&image, true, Some(colors), dither)
                            .unwrap()
                    })
                })
                .collect();
            let smallest = candidates.iter().map(Vec::len).min().unwrap();
            let caps = [preserve.len(), preserve.len() - 1, smallest - 1, 0];
            for maximum in caps.into_iter().chain(candidates.iter().map(Vec::len)) {
                let expected = if preserve.len() <= maximum {
                    Some(&preserve)
                } else {
                    candidates.iter().find(|bytes| bytes.len() <= maximum)
                };
                let actual = encode_export(
                    &image,
                    ExportOptions {
                        format: ExportFormat::Png,
                        quality: ExportQuality::Maximum,
                        quality_value: 100,
                        max_size_bytes: Some(maximum as u64),
                        png: PngOptions::default(),
                        size: ExportSize::Original,
                    },
                );
                match actual {
                    Ok(bytes) => assert_eq!(Some(&bytes), expected, "cap {maximum}"),
                    Err(error) => {
                        assert!(expected.is_none(), "cap {maximum}: {error}");
                        assert_eq!(
                            error,
                            "the PNG is larger than the requested maximum even after reducing colors; reduce the output size, raise the limit, or switch to JPEG for more aggressive size control"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_known_lossless_png_changes_no_png_export_byte() {
        // Rows of one color deflate smaller as RGBA than as a dithered
        // palette; hashed noise is the opposite.
        let gradient = RgbaImage::from_fn(64, 256, |_, y| Rgba([y as u8, 0, 90, 255]));
        let noise = RgbaImage::from_fn(96, 64, |x, y| {
            let hash = (x * 7_919 + y * 104_729) ^ (x * y * 31);
            Rgba([hash as u8, (hash >> 3) as u8, (hash >> 7) as u8, 255])
        });
        let png = |quality, quality_value, max_size_bytes, size| ExportOptions {
            format: ExportFormat::Png,
            quality,
            quality_value,
            max_size_bytes,
            png: PngOptions::default(),
            size,
        };
        let mut compress_kept_lossless = Vec::new();
        for image in [gradient, noise] {
            let lossless = captures_history::encode_png(&image).unwrap();
            let half = Some(lossless.len() as u64 / 2);
            let original = ExportSize::Original;
            let cases = [
                png(ExportQuality::Preserve, 100, None, original),
                png(ExportQuality::Compress, 55, None, original),
                png(ExportQuality::Compress, 85, None, original),
                // Highest packs losslessly without a palette, not as Preserve.
                png(ExportQuality::Compress, 98, None, original),
                png(ExportQuality::Maximum, 100, Some(u64::MAX), original),
                png(ExportQuality::Maximum, 100, half, original),
                png(ExportQuality::Maximum, 100, Some(1), original),
                // `lossless` is the full-size image's, never a resized one's.
                png(
                    ExportQuality::Preserve,
                    100,
                    None,
                    ExportSize::Percent { percent: 50 },
                ),
                png(
                    ExportQuality::Compress,
                    85,
                    None,
                    ExportSize::Percent { percent: 50 },
                ),
            ];
            for options in cases {
                let expected = encode_export(&image, options);
                let actual = encode_export_with_lossless_png(&image, options, &lossless);
                assert_eq!(actual, expected, "{options:?}");
            }
            let compressed = encode_export(&image, cases[2]).unwrap();
            compress_kept_lossless.push(compressed == lossless);
        }
        // Both sides of Compress's never-larger check ran above.
        assert_eq!(compress_kept_lossless, [true, false]);
    }

    #[test]
    fn hard_limits_choose_the_largest_supported_quality_that_fits() {
        let image = fixture();
        for (format, floor_quality) in [(ExportFormat::Jpeg, 40), (ExportFormat::Webp, 1)] {
            let floor = encode_export(
                &image,
                ExportOptions {
                    format,
                    quality: ExportQuality::Compress,
                    quality_value: floor_quality,
                    max_size_bytes: None,
                    png: PngOptions::default(),
                    size: ExportSize::Original,
                },
            )
            .unwrap();
            let preserve = encode_export(
                &image,
                ExportOptions {
                    format,
                    quality: ExportQuality::Preserve,
                    quality_value: 100,
                    max_size_bytes: None,
                    png: PngOptions::default(),
                    size: ExportSize::Original,
                },
            )
            .unwrap();
            let limit = u64::try_from((floor.len() + preserve.len()) / 2).unwrap();
            let limited = encode_export(
                &image,
                ExportOptions {
                    format,
                    quality: ExportQuality::Maximum,
                    quality_value: 100,
                    max_size_bytes: Some(limit),
                    png: PngOptions::default(),
                    size: ExportSize::Original,
                },
            )
            .unwrap();
            assert!(encoded_len(&limited) <= limit, "{format:?}");
            assert!(limited.len() > floor.len(), "{format:?}");
        }
    }
}
