use image::RgbaImage;

use crate::model::{DisplayDescriptor, WindowDescriptor};

#[derive(Clone, Debug)]
pub struct CursorImage {
    pub pixels: RgbaImage,
    /// Legacy Windows cursors use `(background AND mask) XOR pixels` instead
    /// of alpha blending. This also preserves inverting I-beams and pointers.
    pub and_mask: Option<image::GrayImage>,
    pub logical_width: f64,
    pub logical_height: f64,
    pub hot_spot_x: f64,
    pub hot_spot_y: f64,
}

impl CursorImage {
    /// Composite the native cursor onto RGB or RGBA capture pixels. Scale and
    /// hotspot use the same coordinate space as the pointer position.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn overlay<I: image::GenericImage>(
        &self,
        image: &mut I,
        position: (i32, i32),
        scale_x: f64,
        scale_y: f64,
    ) where
        I::Pixel: image::Pixel<Subpixel = u8>,
    {
        use image::Pixel;

        let width = (self.logical_width * scale_x).round().max(1.0) as u32;
        let height = (self.logical_height * scale_y).round().max(1.0) as u32;
        let pixels = if self.pixels.dimensions() == (width, height) {
            std::borrow::Cow::Borrowed(&self.pixels)
        } else {
            std::borrow::Cow::Owned(image::imageops::resize(
                &self.pixels,
                width,
                height,
                if self.and_mask.is_some() {
                    image::imageops::FilterType::Nearest
                } else {
                    image::imageops::FilterType::Lanczos3
                },
            ))
        };
        let mask = self.and_mask.as_ref().map(|mask| {
            if mask.dimensions() == (width, height) {
                std::borrow::Cow::Borrowed(mask)
            } else {
                std::borrow::Cow::Owned(image::imageops::resize(
                    mask,
                    width,
                    height,
                    image::imageops::FilterType::Nearest,
                ))
            }
        });
        let left = i64::from(position.0) - (self.hot_spot_x * scale_x).round() as i64;
        let top = i64::from(position.1) - (self.hot_spot_y * scale_y).round() as i64;
        let dst_w = i64::from(image.width());
        let dst_h = i64::from(image.height());
        let src_x0 = (-left).max(0) as u32;
        let src_y0 = (-top).max(0) as u32;
        let src_x1 = (dst_w - left).clamp(0, i64::from(width)) as u32;
        let src_y1 = (dst_h - top).clamp(0, i64::from(height)) as u32;
        if src_x0 >= src_x1 || src_y0 >= src_y1 {
            return;
        }
        let channels = usize::from(I::Pixel::CHANNEL_COUNT);
        if let Some(mask) = &mask {
            for y in src_y0..src_y1 {
                let target_y = (top + i64::from(y)) as u32;
                for x in src_x0..src_x1 {
                    let target_x = (left + i64::from(x)) as u32;
                    let foreground = pixels.get_pixel(x, y);
                    let and = mask.get_pixel(x, y)[0];
                    if and == 255 && foreground[0] == 0 && foreground[1] == 0 && foreground[2] == 0
                    {
                        continue;
                    }
                    let mut background = image.get_pixel(target_x, target_y).to_rgba();
                    for channel in 0..3 {
                        background[channel] = (background[channel] & and) ^ foreground[channel];
                    }
                    image.put_pixel(
                        target_x,
                        target_y,
                        *I::Pixel::from_slice(&background.0[..channels]),
                    );
                }
            }
        } else {
            for y in src_y0..src_y1 {
                let target_y = (top + i64::from(y)) as u32;
                for x in src_x0..src_x1 {
                    let foreground = pixels.get_pixel(x, y);
                    let fg_a = foreground[3];
                    if fg_a == 0 {
                        continue;
                    }
                    let target_x = (left + i64::from(x)) as u32;
                    if fg_a == 255 {
                        image.put_pixel(
                            target_x,
                            target_y,
                            *I::Pixel::from_slice(&foreground.0[..channels]),
                        );
                        continue;
                    }
                    let mut background = image.get_pixel(target_x, target_y).to_rgba();
                    let alpha = background[3];
                    if alpha == 255 {
                        blend_onto_opaque(&mut background, *foreground);
                    } else {
                        background.blend(foreground);
                        // Source-over cannot reduce destination opacity. Float blending
                        // can otherwise round an opaque alpha of 255 down to 254.
                        background[3] = background[3].max(alpha);
                    }
                    image.put_pixel(
                        target_x,
                        target_y,
                        *I::Pixel::from_slice(&background.0[..channels]),
                    );
                }
            }
        }
    }
}

/// `value / 255.0` for every channel byte, as `image::Rgba::blend` converts it.
const UNIT: [f32; 256] = {
    let mut unit = [0.0; 256];
    let mut value = 0;
    while value < 256 {
        unit[value] = value as f32 / 255.0;
        value += 1;
    }
    unit
};

/// Source-over of a partly transparent `foreground` (alpha 1..=254) onto an
/// opaque `background` (screenshots and recordings), byte-identical to
/// `image::Rgba::blend` followed by keeping alpha 255. It evaluates `blend`'s
/// own f32 expressions with `bg_a == 1.0` (so `bg * bg_a == bg`), with the
/// byte-to-float divisions looked up and the alpha terms computed once per pixel.
#[inline]
fn blend_onto_opaque(background: &mut image::Rgba<u8>, foreground: image::Rgba<u8>) {
    let fg_a = UNIT[usize::from(foreground[3])];
    let bg_weight = 1.0 - fg_a;
    let alpha_final = 1.0 + fg_a - fg_a;
    for channel in 0..3 {
        let mixed = UNIT[usize::from(foreground[channel])] * fg_a
            + UNIT[usize::from(background[channel])] * bg_weight;
        background[channel] = (255.0 * (mixed / alpha_final)) as u8;
    }
}

#[derive(Clone, Debug)]
pub struct PointerCursor {
    pub position: (i32, i32),
    pub image: Option<CursorImage>,
}

/// The frozen frame's original pixels under the cursor drawn into it, so
/// copies taken from the frame put them back before compositing the cursor
/// for their own crop.
#[derive(Clone, Debug)]
pub struct CursorPatch {
    x: u32,
    y: u32,
    pixels: RgbaImage,
}

impl CursorPatch {
    /// Restores the original pixels in `image`, a copy of the frame taken at
    /// `(crop_x, crop_y)`.
    pub fn restore(&self, image: &mut RgbaImage, crop_x: u32, crop_y: u32) {
        for (x, y, pixel) in self.pixels.enumerate_pixels() {
            let (Some(target_x), Some(target_y)) = (
                (self.x + x).checked_sub(crop_x),
                (self.y + y).checked_sub(crop_y),
            ) else {
                continue;
            };
            if target_x < image.width() && target_y < image.height() {
                image.put_pixel(target_x, target_y, *pixel);
            }
        }
    }
}

/// Draws the sampled cursor into the frozen frame where the capture will put
/// it, separately from the live selection pointer, so the selector shows
/// whether a selection includes it. Drawing in place instead of into a copy
/// saves a whole frame (29 MB at 3456x2234). Returns the pixels it covered;
/// crops must restore them and composite the cursor themselves, so a cursor
/// outside the crop cannot leave fragments or be blended twice. `None`, with
/// the frame unchanged, when the cursor is not on this display.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn draw_frozen_capture_cursor(
    image: &mut RgbaImage,
    display: &DisplayDescriptor,
    cursor: &PointerCursor,
) -> Option<CursorPatch> {
    let pointer_scale = screenshot_pointer_scale(display.scale_factor);
    let (x, y) = map_pointer_to_buffer(
        display.x,
        display.y,
        display.width,
        display.height,
        image.width(),
        image.height(),
        cursor.position,
        pointer_scale,
    )?;
    // A box around the hotspot that holds every pixel `draw_cursor` can touch:
    // the scaled native cursor, or the synthetic arrow (at most 21x27 at 2x).
    let scale = (f64::from(image.width()) / f64::from(display.width.max(1)))
        .max(f64::from(image.height()) / f64::from(display.height.max(1)))
        / pointer_scale.max(1.0);
    let extent = cursor.image.as_ref().map_or(64, |cursor| {
        let size = cursor
            .logical_width
            .max(cursor.logical_height)
            .max(cursor.hot_spot_x)
            .max(cursor.hot_spot_y);
        ((size * scale).ceil() as i64 + 2).max(64)
    });
    let clamp = |value: i64, limit: u32| value.clamp(0, i64::from(limit)) as u32;
    let (left, top) = (
        clamp(i64::from(x) - extent, image.width()),
        clamp(i64::from(y) - extent, image.height()),
    );
    let (right, bottom) = (
        clamp(i64::from(x) + extent + 1, image.width()),
        clamp(i64::from(y) + extent + 1, image.height()),
    );
    let pixels = image::imageops::crop_imm(image, left, top, right - left, bottom - top).to_image();
    overlay_pointer_cursor(image, display, cursor, pointer_scale);
    Some(CursorPatch {
        x: left,
        y: top,
        pixels,
    })
}

/// Snapshot before changing the host's cursor or opening a selector so the
/// result keeps whatever cursor the pointer showed, such as a resize or text
/// cursor. Without native pixels (Wayland), the synthetic arrow is drawn.
#[cfg(target_os = "macos")]
pub fn pointer_cursor() -> Option<PointerCursor> {
    Some(PointerCursor {
        position: pointer_position()?,
        image: native_cursor_image(),
    })
}

#[cfg(target_os = "linux")]
struct CachedX11Pointer {
    display: std::ffi::OsString,
    connection: x11rb::rust_connection::RustConnection,
    root: u32,
    xfixes_ready: bool,
}

#[cfg(target_os = "linux")]
fn with_x11_pointer<T>(
    f: impl Fn(&x11rb::rust_connection::RustConnection, u32, bool) -> Option<T>,
) -> Option<T> {
    use std::sync::{LazyLock, Mutex};
    use x11rb::{connection::Connection, protocol::xfixes::ConnectionExt as XfixesExt};

    static X11_POINTER: LazyLock<Mutex<Option<CachedX11Pointer>>> =
        LazyLock::new(|| Mutex::new(None));

    // A Wayland-only or disconnected X11 session must not enter mouse_position's
    // unchecked XOpenDisplay path. Coordinates are physical X11 root pixels.
    let display = std::env::var_os("DISPLAY")?;
    let mut guard = X11_POINTER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard
        .as_ref()
        .is_some_and(|cached| cached.display != display)
    {
        *guard = None;
    }
    for attempt in 0..2 {
        if guard.is_none() {
            let (connection, screen) = x11rb::connect(None).ok()?;
            let root = connection.setup().roots.get(screen)?.root;
            let xfixes_ready = connection
                .xfixes_query_version(4, 0)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some();
            *guard = Some(CachedX11Pointer {
                display: display.clone(),
                connection,
                root,
                xfixes_ready,
            });
        }
        let cached = guard.as_ref()?;
        if let Some(value) = f(&cached.connection, cached.root, cached.xfixes_ready) {
            return Some(value);
        }
        // Reconnect once if the cached X11 socket died.
        *guard = None;
        if attempt == 1 {
            return None;
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub fn pointer_cursor() -> Option<PointerCursor> {
    use x11rb::protocol::{xfixes::ConnectionExt as XfixesExt, xproto::ConnectionExt as XprotoExt};

    with_x11_pointer(|connection, root, xfixes_ready| {
        let pointer_cookie = connection.query_pointer(root).ok()?;
        let image_cookie = xfixes_ready
            .then(|| connection.xfixes_get_cursor_image().ok())
            .flatten();
        let pointer = pointer_cookie.reply().ok()?;
        if !pointer.same_screen {
            return Some(None);
        }
        let position = (i32::from(pointer.root_x), i32::from(pointer.root_y));
        let image = image_cookie
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| {
                cursor_from_premultiplied_argb(
                    u32::from(reply.width),
                    u32::from(reply.height),
                    &reply.cursor_image,
                    (reply.xhot, reply.yhot),
                )
            });
        Some(Some(PointerCursor { position, image }))
    })
    .flatten()
}

#[cfg(target_os = "windows")]
pub fn pointer_cursor() -> Option<PointerCursor> {
    crate::windows_cursor::pointer_cursor()
}

/// Drops the cursor images [`pointer_cursor_image`] cached, so a recording
/// shows a pointer size or color change made since the last one.
#[cfg(target_os = "windows")]
pub fn forget_pointer_cursor_images() {
    crate::windows_cursor::forget_cursor_images()
}

/// Returns the current OS cursor bitmap without deep-cloning cached cursor pixels.
pub fn pointer_cursor_image() -> Option<std::sync::Arc<CursorImage>> {
    #[cfg(target_os = "windows")]
    {
        crate::windows_cursor::pointer_cursor_image()
    }
    #[cfg(not(target_os = "windows"))]
    {
        pointer_cursor().and_then(|cursor| cursor.image.map(std::sync::Arc::new))
    }
}

#[cfg(not(target_os = "linux"))]
pub fn pointer_position() -> Option<(i32, i32)> {
    use mouse_position::mouse_position::Mouse;
    match Mouse::get_mouse_position() {
        Mouse::Position { x, y } => Some((x, y)),
        Mouse::Error => None,
    }
}

#[cfg(target_os = "linux")]
pub fn pointer_position() -> Option<(i32, i32)> {
    use x11rb::protocol::xproto::ConnectionExt;

    with_x11_pointer(|connection, root, _| {
        let pointer = connection.query_pointer(root).ok()?.reply().ok()?;
        Some(
            pointer
                .same_screen
                .then_some((i32::from(pointer.root_x), i32::from(pointer.root_y))),
        )
    })
    .flatten()
}

#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn native_cursor_image() -> Option<CursorImage> {
    // currentCursor describes only this app. The system-wide public accessor
    // preserves another application's cursor and hotspot for still captures.
    let cursor = objc2_app_kit::NSCursor::currentSystemCursor()?;
    let image = cursor.image();
    let size = image.size();
    let hot_spot = cursor.hotSpot();
    let tiff = image.TIFFRepresentation()?.to_vec();
    if tiff.is_empty() || size.width <= 0.0 || size.height <= 0.0 {
        return None;
    }
    Some(CursorImage {
        pixels: image::load_from_memory(&tiff).ok()?.to_rgba8(),
        and_mask: None,
        logical_width: size.width,
        logical_height: size.height,
        hot_spot_x: hot_spot.x,
        hot_spot_y: hot_spot.y,
    })
}

#[cfg(any(target_os = "linux", test))]
fn cursor_from_premultiplied_argb(
    width: u32,
    height: u32,
    argb: &[u32],
    hot_spot: (u16, u16),
) -> Option<CursorImage> {
    if width == 0 || height == 0 || argb.len() != (width * height) as usize {
        return None;
    }
    let mut pixels = RgbaImage::new(width, height);
    for (pixel, &value) in pixels.pixels_mut().zip(argb) {
        let [alpha, red, green, blue] = value.to_be_bytes();
        let unpremultiply = |channel: u8| {
            if alpha == 0 {
                0
            } else {
                u8::try_from((u32::from(channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha))
                    .unwrap_or(u8::MAX)
            }
        };
        *pixel = image::Rgba([
            unpremultiply(red),
            unpremultiply(green),
            unpremultiply(blue),
            alpha,
        ]);
    }
    Some(CursorImage {
        pixels,
        and_mask: None,
        logical_width: f64::from(width),
        logical_height: f64::from(height),
        hot_spot_x: f64::from(hot_spot.0),
        hot_spot_y: f64::from(hot_spot.1),
    })
}

const CURSOR_OUTLINE: [(i32, i32); 7] = [
    (0, 0),
    (0, 22),
    (6, 16),
    (11, 27),
    (16, 25),
    (11, 15),
    (21, 15),
];
const CURSOR_FILL: [(i32, i32); 7] = [
    (2, 4),
    (2, 18),
    (6, 13),
    (12, 23),
    (13, 22),
    (8, 12),
    (17, 12),
];

/// Scale that maps a platform pointer sample into display descriptor units.
///
/// Windows `GetCursorPos` and display geometry are physical. Linux X11 pointer
/// samples are physical while xcap reports logical monitor size. macOS
/// `CGEvent` locations already match the logical display origin.
#[must_use]
pub const fn screenshot_pointer_scale(display_scale_factor: f64) -> f64 {
    if cfg!(target_os = "linux") {
        display_scale_factor.max(1.0)
    } else {
        1.0
    }
}

/// Draw a captured pointer onto a full-display screenshot when its hotspot lands on it.
pub fn overlay_pointer_cursor(
    image: &mut RgbaImage,
    display: &DisplayDescriptor,
    cursor: &PointerCursor,
    pointer_scale: f64,
) {
    overlay_pointer_cursor_in_crop(
        image,
        display,
        0,
        0,
        image.width(),
        image.height(),
        cursor,
        pointer_scale,
    );
}

/// Draw a captured pointer onto a cropped screenshot when the hotspot is inside the crop.
///
/// `source_width` / `source_height` are the full display buffer that `crop_x` /
/// `crop_y` were taken from. The hotspot is tested against that crop, so a
/// pointer just outside the selected region does not leave a clipped arrow.
#[allow(clippy::too_many_arguments)]
pub fn overlay_pointer_cursor_in_crop(
    image: &mut RgbaImage,
    display: &DisplayDescriptor,
    crop_x: u32,
    crop_y: u32,
    source_width: u32,
    source_height: u32,
    cursor: &PointerCursor,
    pointer_scale: f64,
) {
    let Some((x, y)) = map_pointer_to_buffer(
        display.x,
        display.y,
        display.width,
        display.height,
        source_width,
        source_height,
        cursor.position,
        pointer_scale,
    ) else {
        return;
    };
    let Ok(crop_x) = i32::try_from(crop_x) else {
        return;
    };
    let Ok(crop_y) = i32::try_from(crop_y) else {
        return;
    };
    let local_x = x - crop_x;
    let local_y = y - crop_y;
    let Ok(image_width) = i32::try_from(image.width()) else {
        return;
    };
    let Ok(image_height) = i32::try_from(image.height()) else {
        return;
    };
    if local_x < 0 || local_y < 0 || local_x >= image_width || local_y >= image_height {
        return;
    }
    draw_cursor(
        image,
        (local_x, local_y),
        cursor.image.as_ref(),
        f64::from(source_width) / f64::from(display.width.max(1)),
        f64::from(source_height) / f64::from(display.height.max(1)),
        source_height,
        pointer_scale,
    );
}

/// Draw a captured pointer onto a window screenshot when its hotspot lands on it.
pub fn overlay_pointer_cursor_on_window(
    image: &mut RgbaImage,
    window: &WindowDescriptor,
    cursor: &PointerCursor,
    pointer_scale: f64,
) {
    let Some(position) = map_pointer_to_buffer(
        window.x,
        window.y,
        window.width,
        window.height,
        image.width(),
        image.height(),
        cursor.position,
        pointer_scale,
    ) else {
        return;
    };
    draw_cursor(
        image,
        position,
        cursor.image.as_ref(),
        f64::from(image.width()) / f64::from(window.width.max(1)),
        f64::from(image.height()) / f64::from(window.height.max(1)),
        image.height(),
        pointer_scale,
    );
}

#[allow(clippy::cast_possible_truncation, clippy::too_many_arguments)]
fn map_pointer_to_buffer(
    origin_x: i32,
    origin_y: i32,
    source_width: u32,
    source_height: u32,
    buffer_width: u32,
    buffer_height: u32,
    pointer: (i32, i32),
    pointer_scale: f64,
) -> Option<(i32, i32)> {
    let scale = pointer_scale.max(1.0);
    let x = f64::from(pointer.0) / scale - f64::from(origin_x);
    let y = f64::from(pointer.1) / scale - f64::from(origin_y);
    if x < 0.0 || y < 0.0 || x >= f64::from(source_width) || y >= f64::from(source_height) {
        return None;
    }
    Some((
        (x * f64::from(buffer_width) / f64::from(source_width.max(1))).round() as i32,
        (y * f64::from(buffer_height) / f64::from(source_height.max(1))).round() as i32,
    ))
}

#[allow(clippy::cast_possible_truncation)]
fn draw_cursor(
    image: &mut RgbaImage,
    position: (i32, i32),
    cursor: Option<&CursorImage>,
    scale_x: f64,
    scale_y: f64,
    source_height: u32,
    pointer_scale: f64,
) {
    if let Some(cursor) = cursor {
        // Cursor pixels share the pointer sample's space; map them to display units first.
        let pointer_scale = pointer_scale.max(1.0);
        cursor.overlay(
            image,
            position,
            scale_x / pointer_scale,
            scale_y / pointer_scale,
        );
        return;
    }

    let scale = (f64::from(source_height) / 1_080.0).round().clamp(1.0, 2.0) as i32;
    let (outline, fill) = cursor_colors(cfg!(target_os = "macos"));
    draw_polygon(image, position, &CURSOR_OUTLINE, scale, outline);
    draw_polygon(image, position, &CURSOR_FILL, scale, fill);
}

const fn cursor_colors(macos: bool) -> ([u8; 3], [u8; 3]) {
    if macos {
        // Match the standard macOS pointer. The inverse treatment disappears
        // against light content when a region becomes undimmed.
        ([248, 248, 248], [24, 24, 24])
    } else {
        ([24, 24, 24], [248, 248, 248])
    }
}

fn draw_polygon(
    image: &mut RgbaImage,
    origin: (i32, i32),
    polygon: &[(i32, i32)],
    scale: i32,
    color: [u8; 3],
) {
    let scaled = polygon
        .iter()
        .map(|(x, y)| (x * scale, y * scale))
        .collect::<Vec<_>>();
    let max_x = scaled.iter().map(|(x, _)| *x).max().unwrap_or_default();
    let max_y = scaled.iter().map(|(_, y)| *y).max().unwrap_or_default();
    for y in 0..=max_y {
        for x in 0..=max_x {
            if point_in_polygon(x, y, &scaled) {
                put_pixel(image, origin.0 + x, origin.1 + y, color);
            }
        }
    }
}

fn point_in_polygon(x: i32, y: i32, polygon: &[(i32, i32)]) -> bool {
    let mut inside = false;
    let mut previous = polygon.last().copied().unwrap_or_default();
    for &current in polygon {
        let crosses = (current.1 > y) != (previous.1 > y)
            && f64::from(x)
                < f64::from(previous.0 - current.0) * f64::from(y - current.1)
                    / f64::from(previous.1 - current.1)
                    + f64::from(current.0);
        if crosses {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

fn put_pixel(image: &mut RgbaImage, x: i32, y: i32, color: [u8; 3]) {
    let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
        return;
    };
    if x >= image.width() || y >= image.height() {
        return;
    }
    image.put_pixel(x, y, image::Rgba([color[0], color[1], color[2], 255]));
}

#[cfg(test)]
mod tests {
    use super::{
        CursorImage, PointerCursor, cursor_colors, map_pointer_to_buffer, overlay_pointer_cursor,
        overlay_pointer_cursor_in_crop, overlay_pointer_cursor_on_window, screenshot_pointer_scale,
    };
    use crate::model::{DisplayDescriptor, WindowDescriptor};

    #[cfg(target_os = "linux")]
    #[test]
    fn unavailable_x11_pointer_is_none_without_crashing() {
        if std::env::var_os("CAPTURES_POINTER_CHILD").is_some() {
            assert!(super::pointer_position().is_none());
            assert!(super::pointer_cursor().is_none());
            return;
        }
        // Subprocesses avoid mutating the environment of parallel Rust tests.
        for display in [None, Some(":4999")] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "cursor::tests::unavailable_x11_pointer_is_none_without_crashing",
                ])
                .env("CAPTURES_POINTER_CHILD", "1")
                .env_remove("DISPLAY");
            if let Some(display) = display {
                child.env("DISPLAY", display);
            }
            assert!(child.status().unwrap().success());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires X11 with pointer positioned at physical (423, 317)"]
    fn live_x11_pointer_preserves_physical_coordinates() {
        assert_eq!(super::pointer_position(), Some((423, 317)));
        let cursor = super::pointer_cursor().unwrap();
        assert_eq!(cursor.position, (423, 317));
        assert!(
            cursor.image.is_some(),
            "XFixes supplies the displayed cursor"
        );
    }

    fn display(x: i32, y: i32, width: u32, height: u32, scale_factor: f64) -> DisplayDescriptor {
        DisplayDescriptor {
            id: "1".into(),
            name: "Test".into(),
            x,
            y,
            width,
            height,
            scale_factor,
            is_primary: true,
        }
    }

    fn cursor(position: (i32, i32)) -> PointerCursor {
        PointerCursor {
            position,
            image: None,
        }
    }

    #[test]
    fn linux_physical_pointer_maps_onto_logical_display_buffer() {
        assert_eq!(
            map_pointer_to_buffer(100, 50, 800, 450, 1_600, 900, (800, 500), 2.0),
            Some((600, 400))
        );
    }

    #[test]
    fn windows_physical_pointer_stays_aligned_with_physical_display() {
        assert_eq!(
            map_pointer_to_buffer(100, 50, 3_840, 2_160, 1_920, 1_080, (900, 550), 1.0),
            Some((400, 250))
        );
    }

    #[test]
    fn macos_logical_pointer_scales_onto_retina_buffer() {
        assert_eq!(
            map_pointer_to_buffer(0, 0, 1_512, 982, 3_024, 1_964, (400, 200), 1.0),
            Some((800, 400))
        );
    }

    #[test]
    fn ignores_a_pointer_outside_the_source() {
        assert_eq!(
            map_pointer_to_buffer(0, 0, 800, 600, 800, 600, (-10, 20), 1.0),
            None
        );
    }

    #[test]
    fn paints_the_cursor_hotspot_on_a_display_capture() {
        let display = display(0, 0, 80, 60, 1.0);
        let mut image = image::RgbaImage::from_pixel(80, 60, image::Rgba([0, 0, 0, 255]));
        overlay_pointer_cursor(&mut image, &display, &cursor((10, 12)), 1.0);
        assert!(image.pixels().any(|pixel| pixel.0 == [24, 24, 24, 255]));
        assert!(image.pixels().any(|pixel| pixel.0 == [248, 248, 248, 255]));
    }

    #[test]
    fn macos_cursor_has_a_dark_fill_with_a_light_outline() {
        assert_eq!(cursor_colors(true), ([248, 248, 248], [24, 24, 24]));
        assert_eq!(cursor_colors(false), ([24, 24, 24], [248, 248, 248]));
    }

    #[test]
    fn paints_the_cursor_hotspot_on_a_window_capture() {
        let window = WindowDescriptor {
            id: "w".into(),
            title: "Window".into(),
            app_name: None,
            z_order: 1,
            x: 40,
            y: 30,
            width: 80,
            height: 60,
            display_id: "1".into(),
            corner_radius: None,
        };
        let mut image = image::RgbaImage::from_pixel(80, 60, image::Rgba([0, 0, 0, 255]));
        overlay_pointer_cursor_on_window(&mut image, &window, &cursor((50, 42)), 1.0);
        assert!(image.pixels().any(|pixel| pixel.0 == [24, 24, 24, 255]));
        assert!(image.pixels().any(|pixel| pixel.0 == [248, 248, 248, 255]));
    }

    #[test]
    fn linux_pointer_scale_uses_the_display_factor() {
        if cfg!(target_os = "linux") {
            assert!((screenshot_pointer_scale(2.0) - 2.0).abs() < f64::EPSILON);
        } else {
            assert!((screenshot_pointer_scale(2.0) - 1.0).abs() < f64::EPSILON);
        }
    }

    #[test]
    fn paints_the_cursor_when_the_hotspot_is_inside_a_crop() {
        let display = display(0, 0, 80, 60, 1.0);
        let mut image = image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
        overlay_pointer_cursor_in_crop(
            &mut image,
            &display,
            10,
            10,
            80,
            60,
            &cursor((14, 16)),
            1.0,
        );
        assert!(image.pixels().any(|pixel| pixel.0 == [24, 24, 24, 255]));
    }

    #[test]
    fn skips_the_cursor_when_the_hotspot_is_outside_the_crop() {
        let display = display(0, 0, 80, 60, 1.0);
        let mut image = image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
        overlay_pointer_cursor_in_crop(&mut image, &display, 10, 10, 80, 60, &cursor((8, 16)), 1.0);
        assert!(image.pixels().all(|pixel| pixel.0 == [0, 0, 0, 255]));
    }

    #[test]
    fn composites_native_cursor_pixels_relative_to_the_hotspot() {
        let display = display(0, 0, 20, 20, 1.0);
        let mut image = image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
        let cursor = PointerCursor {
            position: (10, 10),
            image: Some(CursorImage {
                pixels: image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 128])),
                and_mask: None,
                logical_width: 4.0,
                logical_height: 4.0,
                hot_spot_x: 1.0,
                hot_spot_y: 2.0,
            }),
        };

        overlay_pointer_cursor(&mut image, &display, &cursor, 1.0);

        assert_eq!(image.get_pixel(8, 8).0, [0, 0, 0, 255]);
        assert_eq!(&image.get_pixel(9, 8).0[..3], &[128, 0, 0]);
        assert_eq!(&image.get_pixel(12, 11).0[..3], &[128, 0, 0]);
        assert_eq!(image.get_pixel(13, 12).0, [0, 0, 0, 255]);
    }

    #[test]
    fn native_cursor_blending_preserves_opaque_and_transparent_backgrounds() {
        let cursor = CursorImage {
            pixels: image::RgbaImage::from_pixel(2, 1, image::Rgba([201, 19, 73, 128])),
            and_mask: None,
            logical_width: 2.,
            logical_height: 1.,
            hot_spot_x: 0.,
            hot_spot_y: 0.,
        };
        let mut image = image::RgbaImage::from_pixel(2, 1, image::Rgba([23, 61, 107, 255]));
        image.put_pixel(1, 0, image::Rgba([23, 61, 107, 0]));

        cursor.overlay(&mut image, (0, 0), 1., 1.);

        assert_eq!(image.get_pixel(0, 0).0, [112, 39, 89, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [201, 19, 73, 128]);
    }

    #[test]
    fn opaque_background_blending_matches_image_blend_for_every_alpha_and_byte() {
        use image::Pixel;

        // Column = source byte, row = alpha 1..=254. Channel c of pass p holds
        // destination byte 3p + c, so the 86 passes cover every
        // (alpha, destination, source) combination of the per-channel blend.
        let cursor = CursorImage {
            pixels: image::RgbaImage::from_fn(256, 254, |x, y| {
                image::Rgba([x as u8, x as u8, x as u8, (y + 1) as u8])
            }),
            and_mask: None,
            logical_width: 256.,
            logical_height: 254.,
            hot_spot_x: 0.,
            hot_spot_y: 0.,
        };
        for pass in 0..86_u32 {
            let destination = |channel: u32| ((pass * 3 + channel) % 256) as u8;
            let background = image::Rgba([destination(0), destination(1), destination(2), 255]);
            let mut image = image::RgbaImage::from_pixel(256, 254, background);

            cursor.overlay(&mut image, (0, 0), 1., 1.);

            for (x, y, pixel) in image.enumerate_pixels() {
                let mut expected = background;
                expected.blend(cursor.pixels.get_pixel(x, y));
                expected[3] = 255;
                assert_eq!(
                    *pixel,
                    expected,
                    "background {background:?}, cursor {:?}",
                    cursor.pixels.get_pixel(x, y)
                );
            }
        }
    }

    #[test]
    fn xfixes_premultiplied_argb_becomes_straight_rgba() {
        let cursor =
            super::cursor_from_premultiplied_argb(2, 1, &[0x8040_2000, 0x0000_0000], (1, 0))
                .unwrap();
        assert_eq!(cursor.pixels.get_pixel(0, 0).0, [128, 64, 0, 128]);
        assert_eq!(cursor.pixels.get_pixel(1, 0).0, [0, 0, 0, 0]);
        assert!((cursor.hot_spot_x - 1.).abs() < f64::EPSILON);
        assert!(super::cursor_from_premultiplied_argb(2, 2, &[0; 3], (0, 0)).is_none());
    }

    #[test]
    fn physical_cursor_pixels_stay_physical_on_a_scaled_logical_display() {
        // Linux X11: 100x80 logical display at 2x, physical buffer and pointer.
        let display = display(0, 0, 100, 80, 2.);
        let cursor = PointerCursor {
            position: (40, 40),
            image: Some(CursorImage {
                pixels: image::RgbaImage::from_pixel(4, 2, image::Rgba([203, 47, 89, 255])),
                and_mask: None,
                logical_width: 4.,
                logical_height: 2.,
                hot_spot_x: 0.,
                hot_spot_y: 0.,
            }),
        };
        let mut image = image::RgbaImage::new(200, 160);
        overlay_pointer_cursor(&mut image, &display, &cursor, 2.);
        assert_eq!(image.get_pixel(40, 40).0, [203, 47, 89, 255]);
        assert_eq!(image.get_pixel(43, 41).0, [203, 47, 89, 255]);
        assert_eq!(image.get_pixel(44, 40).0, [0; 4]);
        assert_eq!(image.get_pixel(40, 42).0, [0; 4]);
    }

    #[test]
    fn native_cursor_size_and_hotspot_follow_buffer_scale_not_monitor_dpi() {
        let display = display(-200, -50, 100, 80, 2.0);
        let cursor = PointerCursor {
            position: (-190, -32),
            image: Some(CursorImage {
                pixels: image::RgbaImage::from_pixel(4, 2, image::Rgba([203, 47, 89, 255])),
                and_mask: None,
                logical_width: 4.,
                logical_height: 2.,
                hot_spot_x: 2.,
                hot_spot_y: 0.,
            }),
        };
        for (width, height, left, top, cursor_width) in [(100, 80, 8, 18, 4), (50, 40, 4, 9, 2)] {
            let mut image = image::RgbaImage::new(width, height);
            overlay_pointer_cursor(&mut image, &display, &cursor, 1.);
            assert_eq!(image.get_pixel(left, top).0, [203, 47, 89, 255]);
            assert_eq!(
                image.get_pixel(left + cursor_width - 1, top).0,
                [203, 47, 89, 255]
            );
            assert_eq!(image.get_pixel(left - 1, top).0, [0; 4]);
            assert_eq!(image.get_pixel(left + cursor_width, top).0, [0; 4]);
        }
    }
}
