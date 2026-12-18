//! Shared screenshot encoders. Preserve shipping chroma, alpha and quality behavior.
use image::{RgbImage, RgbaImage};

fn encode_jpeg_raw(
    raw: &[u8],
    width: u32,
    height: u32,
    color_type: jpeg_encoder::ColorType,
    quality: u8,
) -> Result<Vec<u8>, String> {
    let width = u16::try_from(width).map_err(|_| "JPEG width is too large to encode".to_owned())?;
    let height =
        u16::try_from(height).map_err(|_| "JPEG height is too large to encode".to_owned())?;
    let capacity = (usize::from(width).saturating_mul(usize::from(height)) / 4)
        .clamp(4 * 1024, 2 * 1024 * 1024);
    let mut bytes = Vec::with_capacity(capacity);
    let mut encoder = jpeg_encoder::Encoder::new(&mut bytes, quality.clamp(40, 100));
    // Preserve full-resolution chroma and matched luma/color quantization tables.
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
    encoder.set_quantization_tables(
        jpeg_encoder::QuantizationTableType::ImageMagick,
        jpeg_encoder::QuantizationTableType::ImageMagick,
    );
    encoder
        .encode(raw, width, height, color_type)
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

pub fn encode_jpeg(image: &RgbImage, quality: u8) -> Result<Vec<u8>, String> {
    encode_jpeg_raw(
        image.as_raw(),
        image.width(),
        image.height(),
        jpeg_encoder::ColorType::Rgb,
        quality,
    )
}

/// Encode an `RgbaImage` as JPEG without allocating a 3-byte RGB copy when
/// every pixel is opaque (verified byte-identical to `composite_onto_white` +
/// `ColorType::Rgb` on both AVX2 and scalar `jpeg-encoder` paths).
pub(crate) fn encode_jpeg_rgba(image: &RgbaImage, quality: u8) -> Result<Vec<u8>, String> {
    if captures_history::is_opaque(image.as_raw()) {
        encode_jpeg_raw(
            image.as_raw(),
            image.width(),
            image.height(),
            jpeg_encoder::ColorType::Rgba,
            quality,
        )
    } else {
        encode_jpeg(&composite_onto_white(image), quality)
    }
}

/// Encode an already-known-opaque `RgbaImage` directly via `ColorType::Rgba`.
pub(crate) fn encode_jpeg_opaque_rgba(image: &RgbaImage, quality: u8) -> Result<Vec<u8>, String> {
    encode_jpeg_raw(
        image.as_raw(),
        image.width(),
        image.height(),
        jpeg_encoder::ColorType::Rgba,
        quality,
    )
}

/// `None` quality is lossless; `Some(q)` is lossy at quality 1–100, preserving alpha.
pub fn encode_webp(image: &RgbaImage, quality: Option<u8>) -> Result<Vec<u8>, String> {
    if image.width() == 0 || image.height() == 0 {
        return Err("cannot encode an empty WebP image".to_owned());
    }
    let encoder = webp::Encoder::from_rgba(image.as_raw(), image.width(), image.height());
    let encoded = match quality {
        None => encoder
            .encode_simple(true, 100.0)
            .map_err(|error| format!("WebP lossless encode failed: {error:?}"))?,
        Some(q) => {
            let mut config = webp::WebPConfig::new()
                .map_err(|error| format!("WebP config failed: {error:?}"))?;
            config.lossless = 0;
            config.quality = f32::from(q.clamp(1, 100));
            config.use_sharp_yuv = 1;
            config.thread_level = 1;
            encoder
                .encode_advanced(&config)
                .map_err(|error| format!("WebP lossy encode failed: {error:?}"))?
        }
    };
    Ok(encoded.to_vec())
}

pub fn composite_onto_white(image: &RgbaImage) -> RgbImage {
    let width = image.width() as usize;
    let height = image.height() as usize;
    if width == 0 || height == 0 {
        return RgbImage::new(image.width(), image.height());
    }
    let src_stride = width * 4;
    let dst_stride = width * 3;
    let src_raw = image.as_raw();
    let mut dst_raw = vec![0_u8; dst_stride * height];

    let composite_band = |src_band: &[u8], dst_band: &mut [u8]| {
        for (src_row, dst_row) in src_band
            .chunks_exact(src_stride)
            .zip(dst_band.chunks_exact_mut(dst_stride))
        {
            let (src_px, _) = src_row.as_chunks::<4>();
            let (dst_px, _) = dst_row.as_chunks_mut::<3>();
            if captures_history::is_opaque(src_row) {
                for (pixel, destination) in src_px.iter().zip(dst_px.iter_mut()) {
                    destination[0] = pixel[0];
                    destination[1] = pixel[1];
                    destination[2] = pixel[2];
                }
                continue;
            }
            for (pixel, destination) in src_px.iter().zip(dst_px.iter_mut()) {
                match pixel[3] {
                    255 => {
                        destination[0] = pixel[0];
                        destination[1] = pixel[1];
                        destination[2] = pixel[2];
                    }
                    0 => {
                        destination[0] = 255;
                        destination[1] = 255;
                        destination[2] = 255;
                    }
                    a => {
                        let alpha = u16::from(a);
                        let inverse = 255 - alpha;
                        destination[0] =
                            ((u16::from(pixel[0]) * alpha + 255 * inverse) / 255) as u8;
                        destination[1] =
                            ((u16::from(pixel[1]) * alpha + 255 * inverse) / 255) as u8;
                        destination[2] =
                            ((u16::from(pixel[2]) * alpha + 255 * inverse) / 255) as u8;
                    }
                }
            }
        }
    };

    let workers = if height >= 256 && src_stride > 0 {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get().min(8))
            .min(height / 64)
            .max(1)
    } else {
        1
    };
    if workers <= 1 {
        composite_band(src_raw, &mut dst_raw);
    } else {
        let rows_per_band = height.div_ceil(workers).max(1);
        std::thread::scope(|scope| {
            for (src_band, dst_band) in src_raw
                .chunks(rows_per_band * src_stride)
                .zip(dst_raw.chunks_mut(rows_per_band * dst_stride))
            {
                scope.spawn(move || composite_band(src_band, dst_band));
            }
        });
    }
    RgbImage::from_raw(image.width(), image.height(), dst_raw).expect("exact RGB dimensions")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_alpha_flattens_on_white_not_black() {
        let pixels =
            RgbaImage::from_raw(3, 1, vec![12, 34, 56, 0, 12, 34, 56, 128, 12, 34, 56, 255])
                .unwrap();
        assert_eq!(
            composite_onto_white(&pixels).into_raw(),
            [255, 255, 255, 133, 144, 155, 12, 34, 56]
        );
    }

    #[test]
    fn lossless_webp_preserves_translucent_pixels() {
        let pixels = RgbaImage::from_fn(9, 5, |x, y| {
            image::Rgba([x as u8 * 21, y as u8 * 31, 87, 128])
        });
        let bytes = encode_webp(&pixels, None).unwrap();
        assert_eq!(
            image::guess_format(&bytes).unwrap(),
            image::ImageFormat::WebP
        );
        assert_eq!(
            image::load_from_memory(&bytes).unwrap().into_rgba8(),
            pixels
        );
    }
}
