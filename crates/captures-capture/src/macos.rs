use core_foundation::{
    base::{CFType, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use core_graphics::{
    base::{kCGBitmapByteOrder32Big, kCGImageAlphaPremultipliedLast},
    color_space::CGColorSpace,
    display::CGDisplay,
    geometry::{CGPoint, CGRect},
    image::CGImage,
    window::{
        copy_window_info, kCGNullWindowID, kCGWindowBounds, kCGWindowImageDefault,
        kCGWindowIsOnscreen, kCGWindowListExcludeDesktopElements, kCGWindowListOptionAll,
        kCGWindowListOptionOnScreenOnly, kCGWindowName, kCGWindowNumber, kCGWindowOwnerName,
        kCGWindowSharingState,
    },
};
use foreign_types::ForeignType;
use image::RgbaImage;
use std::{convert::Infallible, ffi::c_void, ptr};

use crate::{CaptureError, CaptureResult};

pub(crate) fn capture_display(id: u32) -> CaptureResult<RgbaImage> {
    // Match xcap's composite and resolution, but retain the CGImage's profile
    // until color conversion. xcap copies its bytes and discards that profile.
    let source = CGDisplay::screenshot(
        CGDisplay::new(id).bounds(),
        kCGWindowListOptionAll,
        0,
        kCGWindowImageDefault,
    )
    .ok_or(CaptureError::SessionUnavailable)?;
    image_to_srgb(&source)
}

/// `vImage_CGImageFormat` (Accelerate/vImage/vImage_Utilities.h).
#[repr(C)]
struct VImageCGImageFormat {
    bits_per_component: u32,
    bits_per_pixel: u32,
    color_space: *const c_void,
    bitmap_info: u32,
    version: u32,
    decode: *const f64,
    rendering_intent: i32,
}

/// `vImage_Buffer` (Accelerate/vImage/vImage_Types.h).
#[repr(C)]
struct VImageBuffer {
    data: *mut c_void,
    height: usize,
    width: usize,
    row_bytes: usize,
}

/// `kvImageNoAllocate`: write into the caller's `vImage_Buffer` storage.
const K_VIMAGE_NO_ALLOCATE: u32 = 512;

#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    fn vImageBuffer_InitWithCGImage(
        buffer: *mut VImageBuffer,
        format: *mut VImageCGImageFormat,
        background_color: *const f64,
        image: *const c_void,
        flags: u32,
    ) -> isize;
}

#[repr(C)]
struct CVTime {
    time_value: i64,
    time_scale: i32,
    flags: i32,
}

const K_CV_TIME_IS_INDEFINITE: i32 = 1;

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVDisplayLinkCreateWithCGDisplay(display: u32, link: *mut *mut c_void) -> i32;
    fn CVDisplayLinkGetNominalOutputVideoRefreshPeriod(link: *mut c_void) -> CVTime;
    fn CVDisplayLinkRelease(link: *mut c_void);
}

/// The display's refresh rate from Core Video's nominal refresh period, for
/// panels whose display mode reports 0 Hz.
pub(crate) fn nominal_refresh_rate(display: u32) -> Option<f64> {
    let mut link = ptr::null_mut();
    // SAFETY: on success Core Video stores a retained display link in `link`,
    // read once here and released exactly once below.
    let period = unsafe {
        if CVDisplayLinkCreateWithCGDisplay(display, &mut link) != 0 || link.is_null() {
            return None;
        }
        let period = CVDisplayLinkGetNominalOutputVideoRefreshPeriod(link);
        CVDisplayLinkRelease(link);
        period
    };
    (period.flags & K_CV_TIME_IS_INDEFINITE == 0 && period.time_value > 0)
        .then(|| f64::from(period.time_scale) / period.time_value as f64)
}

fn image_to_srgb(source: &CGImage) -> CaptureResult<RgbaImage> {
    // Both the frozen preview and its final crop use sRGB-tagged PNGs.
    // Converting while the source profile is attached transforms the pixels,
    // rather than relabeling display-native RGB values as sRGB.
    //
    // vImage, not CGContextDrawImage: drawing a CGWindowListCreateImage frame
    // makes Core Graphics decode a full-size copy into its process-wide image
    // cache, which outlives the frame. That left one ~30 MB copy of a Retina
    // display per capture resident until the process quit. vImage produces
    // byte-identical premultiplied sRGB without that cache.
    let name = CFString::new("kCGColorSpaceSRGB");
    let srgb = CGColorSpace::create_with_name(name.as_concrete_TypeRef())
        .ok_or_else(|| CaptureError::Image("sRGB color space is unavailable".into()))?;
    let width = source.width();
    let height = source.height();
    let mut format = VImageCGImageFormat {
        bits_per_component: 8,
        bits_per_pixel: 32,
        color_space: srgb.as_ptr().cast(),
        bitmap_info: kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big,
        version: 0,
        decode: ptr::null(),
        rendering_intent: 0, // kCGRenderingIntentDefault
    };
    // vImage writes straight into the storage the RgbaImage keeps, so a
    // capture holds one frame-sized buffer instead of converting and copying.
    // Avoid zero-filling 30-81 MB before vImage overwrites every pixel.
    let row = width * 4;
    let byte_len = row
        .checked_mul(height)
        .ok_or_else(|| CaptureError::Image("sRGB capture dimensions overflow".into()))?;
    let mut pixels: Vec<u8> = Vec::with_capacity(byte_len);
    let mut buffer = VImageBuffer {
        data: pixels.as_mut_ptr().cast(),
        height,
        width,
        row_bytes: row,
    };
    // SAFETY: `buffer` describes `pixels` (`byte_len` writable bytes of spare
    // capacity), which outlives the call, as do `format`, `source` and `srgb`.
    let error = unsafe {
        vImageBuffer_InitWithCGImage(
            &mut buffer,
            &mut format,
            ptr::null(),
            source.as_ptr().cast(),
            K_VIMAGE_NO_ALLOCATE,
        )
    };
    if error != 0 {
        return Err(CaptureError::Image(format!(
            "sRGB conversion failed (vImage error {error})"
        )));
    }
    // SAFETY: `vImageBuffer_InitWithCGImage` returned `kvImageNoError` (0) and
    // initialized all `height` rows of `row` bytes (`byte_len` bytes total).
    unsafe {
        pixels.set_len(byte_len);
    }
    // image::RgbaImage uses straight alpha; the conversion above produces
    // premultiplied alpha. Skip the full-frame scan when the source CGImage
    // carries no alpha channel (the normal full display composite case).
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGImageGetAlphaInfo(image: *const c_void) -> u32;
    }
    const K_CG_IMAGE_ALPHA_NONE: u32 = 0;
    const K_CG_IMAGE_ALPHA_NONE_SKIP_LAST: u32 = 5;
    const K_CG_IMAGE_ALPHA_NONE_SKIP_FIRST: u32 = 6;
    // SAFETY: `source` is a valid CGImageRef for the duration of this call.
    let alpha_info = unsafe { CGImageGetAlphaInfo(source.as_ptr().cast()) };
    if !matches!(
        alpha_info,
        K_CG_IMAGE_ALPHA_NONE | K_CG_IMAGE_ALPHA_NONE_SKIP_LAST | K_CG_IMAGE_ALPHA_NONE_SKIP_FIRST
    ) {
        // Exact 16-bit fixed-point reciprocal table matching
        // `((c * 255 + alpha / 2) / alpha).min(255)` for every `(alpha, c)` pair.
        const RECIP: [u32; 256] = {
            let mut table = [0_u32; 256];
            let mut a = 1_usize;
            while a < 256 {
                table[a] = ((255_u32 << 16) + (a as u32) - 1) / (a as u32);
                a += 1;
            }
            table
        };
        let (px_chunks, _) = pixels.as_chunks_mut::<4>();
        for pixel in px_chunks {
            let alpha = pixel[3];
            if alpha > 0 && alpha < 255 {
                let scale = RECIP[usize::from(alpha)];
                for channel in &mut pixel[..3] {
                    *channel = ((u32::from(*channel) * scale + 0x8000) >> 16).min(255) as u8;
                }
            }
        }
    }
    RgbaImage::from_raw(width as u32, height as u32, pixels)
        .ok_or_else(|| CaptureError::Image("invalid sRGB capture dimensions".into()))
}

/// One on-screen window as xcap 0.9's `Window` reports it, read from a single
/// `CGWindowListCopyWindowInfo` snapshot. xcap copies the whole window list
/// again in every accessor, so listing 58 windows made about 500 copies and
/// took 0.3–1.6 s before each window selection appeared.
pub(crate) struct WindowRecord {
    id: u32,
    title: String,
    app_name: String,
    bounds: CGRect,
    z: i32,
    minimized: bool,
}

/// The accessors return `Result` like xcap's, so callers stay unchanged.
impl WindowRecord {
    pub(crate) fn id(&self) -> Result<u32, Infallible> {
        Ok(self.id)
    }
    pub(crate) fn title(&self) -> Result<String, Infallible> {
        Ok(self.title.clone())
    }
    pub(crate) fn app_name(&self) -> Result<String, Infallible> {
        Ok(self.app_name.clone())
    }
    pub(crate) fn x(&self) -> Result<i32, Infallible> {
        Ok(self.bounds.origin.x as i32)
    }
    pub(crate) fn y(&self) -> Result<i32, Infallible> {
        Ok(self.bounds.origin.y as i32)
    }
    pub(crate) fn width(&self) -> Result<u32, Infallible> {
        Ok(self.bounds.size.width as u32)
    }
    pub(crate) fn height(&self) -> Result<u32, Infallible> {
        Ok(self.bounds.size.height as u32)
    }
    pub(crate) fn z(&self) -> Result<i32, Infallible> {
        Ok(self.z)
    }
    pub(crate) fn is_minimized(&self) -> Result<bool, Infallible> {
        Ok(self.minimized)
    }
}

/// xcap 0.9.8's `Window::all()` and accessors, applied to one snapshot:
/// the same list options, the same skipped entries (no name or owner name,
/// the Window Server's StatusIndicator, sharing state 0, no on-screen flag or
/// bounds), z counted from the bottom of the unfiltered list, and "minimized"
/// meaning off screen and smaller than the display holding its centre.
pub(crate) fn windows() -> Vec<WindowRecord> {
    let Some(list) = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    ) else {
        return Vec::new();
    };
    // xcap drops every window when the display list fails.
    let Ok(displays) = CGDisplay::active_displays() else {
        return Vec::new();
    };
    let displays: Vec<CGRect> = displays
        .into_iter()
        .map(|id| CGDisplay::new(id).bounds())
        .collect();
    let main = CGDisplay::main().bounds();
    let entries = list.get_all_values();
    let count = entries.len();
    entries
        .into_iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            if entry.is_null() {
                return None;
            }
            // SAFETY: CGWindowListCopyWindowInfo returns an array of
            // dictionaries that `list` keeps alive for this closure.
            let entry: CFDictionary<CFString, CFType> =
                unsafe { CFDictionary::wrap_under_get_rule(entry as CFDictionaryRef) };
            // SAFETY: the window info keys are immutable CFString constants.
            let value =
                |key: CFStringRef| entry.find(unsafe { CFString::wrap_under_get_rule(key) });
            let text = |key| {
                value(key)?
                    .downcast::<CFString>()
                    .map(|text| text.to_string())
            };
            let number = |key| value(key)?.downcast::<CFNumber>()?.to_i32();
            let title = text(unsafe { kCGWindowName })?;
            let app_name = text(unsafe { kCGWindowOwnerName })?;
            if title == "StatusIndicator" && app_name == "Window Server" {
                return None;
            }
            if number(unsafe { kCGWindowSharingState })? == 0 {
                return None;
            }
            let id = number(unsafe { kCGWindowNumber })? as u32;
            let on_screen =
                bool::from(value(unsafe { kCGWindowIsOnscreen })?.downcast::<CFBoolean>()?);
            let bounds = value(unsafe { kCGWindowBounds })?.downcast::<CFDictionary>()?;
            let bounds = CGRect::from_dict_representation(&bounds)?;
            let center = CGPoint::new(
                bounds.origin.x + bounds.size.width / 2.,
                bounds.origin.y + bounds.size.height / 2.,
            );
            let display = displays
                .iter()
                .find(|display| display.contains(&center) || display.is_intersects(&bounds))
                .unwrap_or(&main);
            let maximized = bounds.size.width as u32 >= display.size.width as u32
                && bounds.size.height as u32 >= display.size.height as u32;
            Some(WindowRecord {
                id,
                title,
                app_name,
                bounds,
                z: (count - 1 - index) as i32,
                minimized: !on_screen && !maximized,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_graphics::{base::kCGRenderingIntentDefault, data_provider::CGDataProvider};
    use std::sync::Arc;

    fn fixture(space: &str, pixels: Vec<u8>, width: usize, height: usize) -> CGImage {
        let name = CFString::new(space);
        let space = CGColorSpace::create_with_name(name.as_concrete_TypeRef()).unwrap();
        CGImage::new(
            width,
            height,
            8,
            32,
            width * 4,
            &space,
            kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big,
            &CGDataProvider::from_buffer(Arc::new(pixels)),
            false,
            kCGRenderingIntentDefault,
        )
    }

    #[test]
    fn srgb_capture_preserves_channels_and_row_orientation() {
        let pixels = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 64, 64, 64, 255,
        ];
        let source = fixture("kCGColorSpaceSRGB", pixels.clone(), 2, 2);
        let image = image_to_srgb(&source).unwrap();
        assert_eq!(image.dimensions(), (2, 2));
        assert_eq!(image.into_raw(), pixels);
    }

    #[test]
    fn display_p3_pixels_are_converted_not_relabelled_as_srgb() {
        // In-gamut Display P3 (180, 100, 80) maps to approximately sRGB
        // (193, 95, 74), not the unchanged, less saturated source triplet.
        let source = fixture("kCGColorSpaceDisplayP3", vec![180, 100, 80, 255], 1, 1);
        let image = image_to_srgb(&source).unwrap();
        let actual = image.get_pixel(0, 0).0;
        for (channel, expected) in actual.into_iter().zip([193_u8, 95, 74, 255]) {
            assert!(
                channel.abs_diff(expected) <= 3,
                "converted pixel: {actual:?}"
            );
        }
    }

    #[test]
    fn capture_returns_straight_alpha() {
        let source = fixture("kCGColorSpaceSRGB", vec![64, 32, 16, 128], 1, 1);
        let image = image_to_srgb(&source).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [128, 64, 32, 128]);
    }
}
