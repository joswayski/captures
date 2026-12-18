use std::time::{Duration, Instant};

use captures_recording::CaptureRect;

const CLICK_DURATION: Duration = Duration::from_millis(550);
const CLICK_COLOR: [u8; 3] = [255, 103, 64];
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PointerSample {
    pub x: i32,
    pub y: i32,
    pub primary_down: bool,
    pub secondary_down: bool,
}

#[derive(Clone, Copy)]
pub struct PointerLayout {
    display_x: i32,
    display_y: i32,
    source: CaptureRect,
    output_width: u32,
    output_height: u32,
    pointer_scale: f64,
}

#[derive(Clone, Copy)]
pub struct PointerCaptureSpace {
    pub display_x: i32,
    pub display_y: i32,
    pub scale_factor: f64,
    pub physical_display_geometry: bool,
    pub source: CaptureRect,
    pub source_is_overlay_space: bool,
}

impl PointerLayout {
    pub fn new(
        display_x: i32,
        display_y: i32,
        source: CaptureRect,
        output_width: u32,
        output_height: u32,
        pointer_scale: f64,
    ) -> Self {
        Self {
            display_x,
            display_y,
            source,
            output_width,
            output_height,
            pointer_scale: pointer_scale.max(1.0),
        }
    }

    /// Map a global pointer sample into the recorded output.
    ///
    /// Region targets are selected in overlay/CSS DIPs. Display/window geometry
    /// stays in the capture backend's native units (physical on Windows, logical
    /// on Linux). Pointer samples are physical on both Windows (`GetCursorPos`)
    /// and X11, so the scale applied here has to put origin, source, and sample
    /// into the same space.
    pub fn for_capture(space: PointerCaptureSpace, output_width: u32, output_height: u32) -> Self {
        let (origin_x, origin_y, pointer_scale) = pointer_origin_and_scale(space);
        Self::new(
            origin_x,
            origin_y,
            space.source,
            output_width,
            output_height,
            pointer_scale,
        )
    }

    fn map(self, sample: PointerSample) -> Option<(i32, i32)> {
        let display_x = f64::from(sample.x) / self.pointer_scale - f64::from(self.display_x);
        let display_y = f64::from(sample.y) / self.pointer_scale - f64::from(self.display_y);
        let source_x = display_x - f64::from(self.source.x);
        let source_y = display_y - f64::from(self.source.y);
        if source_x < 0.0
            || source_y < 0.0
            || source_x >= f64::from(self.source.width)
            || source_y >= f64::from(self.source.height)
        {
            return None;
        }
        Some((
            (source_x * f64::from(self.output_width) / f64::from(self.source.width)).round() as i32,
            (source_y * f64::from(self.output_height) / f64::from(self.source.height)).round()
                as i32,
        ))
    }
}

fn pointer_origin_and_scale(space: PointerCaptureSpace) -> (i32, i32, f64) {
    let scale = space.scale_factor.max(1.0);
    if space.source_is_overlay_space && space.physical_display_geometry {
        (
            (f64::from(space.display_x) / scale).round() as i32,
            (f64::from(space.display_y) / scale).round() as i32,
            scale,
        )
    } else if space.physical_display_geometry {
        (space.display_x, space.display_y, 1.0)
    } else {
        (space.display_x, space.display_y, scale)
    }
}

struct ClickAnimation {
    position: (i32, i32),
    started_at: Instant,
}

struct CachedScaledCursor {
    source_arc: Option<std::sync::Arc<captures_capture::CursorImage>>,
    source_dims: (u32, u32),
    source_raw: Vec<u8>,
    source_mask: Option<Vec<u8>>,
    target_dims: (u32, u32),
    scaled: captures_capture::CursorImage,
}

pub struct PointerOverlay {
    layout: PointerLayout,
    show_cursor: bool,
    highlight_clicks: bool,
    primary_down: bool,
    secondary_down: bool,
    clicks: Vec<ClickAnimation>,
    cached_cursor: Option<CachedScaledCursor>,
}

impl PointerOverlay {
    pub fn new(layout: PointerLayout, show_cursor: bool, highlight_clicks: bool) -> Self {
        Self {
            layout,
            show_cursor,
            highlight_clicks,
            primary_down: false,
            secondary_down: false,
            clicks: Vec::new(),
            cached_cursor: None,
        }
    }

    // Only the Windows/Linux recorder (segment.rs) reads this; macOS builds
    // overlay.rs for tests alone.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub fn shows_cursor(&self) -> bool {
        self.show_cursor
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub fn map_sample(&self, sample: Option<PointerSample>) -> Option<(i32, i32)> {
        sample.and_then(|sample| self.layout.map(sample))
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub fn sync_buttons(&mut self, sample: Option<PointerSample>) {
        if let Some(sample) = sample {
            self.primary_down = sample.primary_down;
            self.secondary_down = sample.secondary_down;
        }
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub fn has_active_clicks(&self, sample: Option<PointerSample>, now: Instant) -> bool {
        if !self.highlight_clicks {
            return false;
        }
        let new_click = sample.is_some_and(|sample| {
            self.layout.map(sample).is_some()
                && ((sample.primary_down && !self.primary_down)
                    || (sample.secondary_down && !self.secondary_down))
        });
        new_click
            || self
                .clicks
                .iter()
                .any(|click| now.saturating_duration_since(click.started_at) < CLICK_DURATION)
    }

    fn advance_clicks(
        &mut self,
        sample: Option<PointerSample>,
        mapped: Option<(i32, i32)>,
        now: Instant,
    ) {
        if self.highlight_clicks
            && let (Some(sample), Some(position)) = (sample, mapped)
            && ((sample.primary_down && !self.primary_down)
                || (sample.secondary_down && !self.secondary_down))
        {
            if self.clicks.len() == 6 {
                self.clicks.remove(0);
            }
            self.clicks.push(ClickAnimation {
                position,
                started_at: now,
            });
        }
        if let Some(sample) = sample {
            self.primary_down = sample.primary_down;
            self.secondary_down = sample.secondary_down;
        }
        self.clicks
            .retain(|click| now.saturating_duration_since(click.started_at) < CLICK_DURATION);
    }

    fn cursor_scale(&self) -> (f64, f64) {
        let scale_x = f64::from(self.layout.output_width)
            / f64::from(self.layout.source.width)
            / self.layout.pointer_scale;
        let scale_y = f64::from(self.layout.output_height)
            / f64::from(self.layout.source.height)
            / self.layout.pointer_scale;
        (scale_x, scale_y)
    }

    fn cached_scaled_cursor<'a>(
        &'a mut self,
        cursor: &'a captures_capture::CursorImage,
        cursor_arc: Option<&std::sync::Arc<captures_capture::CursorImage>>,
        scale_x: f64,
        scale_y: f64,
    ) -> &'a captures_capture::CursorImage {
        let width = (cursor.logical_width * scale_x).round().max(1.0) as u32;
        let height = (cursor.logical_height * scale_y).round().max(1.0) as u32;
        if cursor.pixels.dimensions() == (width, height)
            && cursor
                .and_mask
                .as_ref()
                .is_none_or(|mask| mask.dimensions() == (width, height))
        {
            return cursor;
        }
        let hit = self.cached_cursor.as_ref().is_some_and(|cached| {
            if cached.target_dims != (width, height) {
                return false;
            }
            if let (Some(cached_arc), Some(incoming_arc)) = (&cached.source_arc, cursor_arc)
                && std::sync::Arc::ptr_eq(cached_arc, incoming_arc)
            {
                return true;
            }
            cached.source_dims == cursor.pixels.dimensions()
                && cached.source_raw.as_slice() == cursor.pixels.as_raw().as_slice()
                && cached.source_mask.as_deref()
                    == cursor.and_mask.as_ref().map(|m| m.as_raw().as_slice())
        });
        if !hit {
            let pixels = image::imageops::resize(
                &cursor.pixels,
                width,
                height,
                if cursor.and_mask.is_some() {
                    image::imageops::FilterType::Nearest
                } else {
                    image::imageops::FilterType::Lanczos3
                },
            );
            let and_mask = cursor.and_mask.as_ref().map(|mask| {
                if mask.dimensions() == (width, height) {
                    mask.clone()
                } else {
                    image::imageops::resize(
                        mask,
                        width,
                        height,
                        image::imageops::FilterType::Nearest,
                    )
                }
            });
            self.cached_cursor = Some(CachedScaledCursor {
                source_arc: cursor_arc.cloned(),
                source_dims: cursor.pixels.dimensions(),
                source_raw: if cursor_arc.is_some() {
                    Vec::new()
                } else {
                    cursor.pixels.as_raw().clone()
                },
                source_mask: if cursor_arc.is_some() {
                    None
                } else {
                    cursor.and_mask.as_ref().map(|m| m.as_raw().clone())
                },
                target_dims: (width, height),
                scaled: captures_capture::CursorImage {
                    pixels,
                    and_mask,
                    logical_width: cursor.logical_width,
                    logical_height: cursor.logical_height,
                    hot_spot_x: cursor.hot_spot_x,
                    hot_spot_y: cursor.hot_spot_y,
                },
            });
        }
        &self.cached_cursor.as_ref().expect("just populated").scaled
    }

    /// Advances click animations and computes pairwise-disjoint clamped output
    /// rectangles `(left, top, right, bottom)` covering every pixel the overlay
    /// will touch for `(sample, cursor, now)`. Returning separate non-overlapping
    /// regions prevents a click in one corner and a cursor in another from
    /// expanding readback/upload to the entire frame. Pair with [`Self::draw_region`].
    #[cfg(any(target_os = "windows", test))]
    pub fn prepare_regions(
        &mut self,
        sample: Option<PointerSample>,
        cursor: Option<&captures_capture::CursorImage>,
        now: Instant,
    ) -> Vec<(u32, u32, u32, u32)> {
        let mapped = sample.and_then(|sample| self.layout.map(sample));
        self.advance_clicks(sample, mapped, now);

        let out_w = self.layout.output_width as i32;
        let out_h = self.layout.output_height as i32;
        let mut regions: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(self.clicks.len() + 1);
        let mut include = |x0: i32, y0: i32, x1: i32, y1: i32| {
            let x0 = x0.clamp(0, out_w);
            let y0 = y0.clamp(0, out_h);
            let x1 = x1.clamp(0, out_w);
            let y1 = y1.clamp(0, out_h);
            if x0 < x1 && y0 < y1 {
                let mut merged = (x0 as u32, y0 as u32, x1 as u32, y1 as u32);
                // Merge with any existing overlapping region so all returned
                // regions stay pairwise disjoint (pixel-exact with full-frame
                // compositing when `draw_region` runs on each region).
                loop {
                    let mut changed = false;
                    let mut i = 0;
                    while i < regions.len() {
                        let r = regions[i];
                        let overlaps =
                            merged.0 < r.2 && r.0 < merged.2 && merged.1 < r.3 && r.1 < merged.3;
                        if overlaps {
                            merged = (
                                merged.0.min(r.0),
                                merged.1.min(r.1),
                                merged.2.max(r.2),
                                merged.3.max(r.3),
                            );
                            regions.swap_remove(i);
                            changed = true;
                        } else {
                            i += 1;
                        }
                    }
                    if !changed {
                        break;
                    }
                }
                regions.push(merged);
            }
        };

        for click in &self.clicks {
            let elapsed = now.saturating_duration_since(click.started_at);
            let progress = (elapsed.as_secs_f64() / CLICK_DURATION.as_secs_f64()).clamp(0.0, 1.0);
            let radius = 7.0 + progress * 23.0;
            let boundary = radius.ceil() as i32 + 1;
            include(
                click.position.0 - boundary,
                click.position.1 - boundary,
                click.position.0 + boundary + 1,
                click.position.1 + boundary + 1,
            );
        }

        if self.show_cursor
            && let Some(position) = mapped
        {
            if let Some(cursor) = cursor {
                let (scale_x, scale_y) = self.cursor_scale();
                let c_left = position.0 - (cursor.hot_spot_x * scale_x).round() as i32;
                let c_top = position.1 - (cursor.hot_spot_y * scale_y).round() as i32;
                let c_right = c_left + (cursor.logical_width * scale_x).round().max(1.) as i32;
                let c_bottom = c_top + (cursor.logical_height * scale_y).round().max(1.) as i32;
                include(c_left, c_top, c_right, c_bottom);
            } else if !cfg!(target_os = "windows") {
                let scale = (f64::from(self.layout.output_height) / 1_080.0)
                    .round()
                    .clamp(1.0, 2.0) as i32;
                include(
                    position.0,
                    position.1,
                    position.0 + 21 * scale + 1,
                    position.1 + 27 * scale + 1,
                );
            }
        }

        regions
    }

    /// Advances click animations and computes the clamped output rectangle
    /// `(left, top, right, bottom)` enclosing every pixel the overlay will
    /// touch for `(sample, cursor, now)`, without needing a full-frame RGB
    /// buffer. Pair with [`Self::draw_region`].
    #[cfg(test)]
    pub fn prepare_bounds(
        &mut self,
        sample: Option<PointerSample>,
        cursor: Option<&captures_capture::CursorImage>,
        now: Instant,
    ) -> Option<(u32, u32, u32, u32)> {
        self.prepare_regions(sample, cursor, now)
            .into_iter()
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
    }

    /// Composites the already-prepared clicks and cursor onto a tight RGB
    /// sub-buffer covering `(left, top, right, bottom)`.
    #[cfg(test)]
    pub fn draw_region(
        &mut self,
        rgb: &mut [u8],
        bounds: (u32, u32, u32, u32),
        sample: Option<PointerSample>,
        cursor: Option<&captures_capture::CursorImage>,
        now: Instant,
    ) {
        let (left, top, right, bottom) = bounds;
        let width = right - left;
        let height = bottom - top;
        let origin = (left as i32, top as i32);
        let mapped = sample.and_then(|sample| self.layout.map(sample));

        for click in &self.clicks {
            let shifted = ClickAnimation {
                position: (click.position.0 - origin.0, click.position.1 - origin.1),
                started_at: click.started_at,
            };
            draw_click(rgb, width, height, &shifted, now, None);
        }
        if self.show_cursor
            && let Some(position) = mapped
        {
            let shifted = (position.0 - origin.0, position.1 - origin.1);
            if let Some(cursor) = cursor {
                let (scale_x, scale_y) = self.cursor_scale();
                let scaled = self.cached_scaled_cursor(cursor, None, scale_x, scale_y);
                if let Some(mut image) =
                    image::ImageBuffer::<image::Rgb<u8>, _>::from_raw(width, height, rgb)
                {
                    scaled.overlay(&mut image, shifted, scale_x, scale_y);
                }
            } else if !cfg!(target_os = "windows") {
                let scale = (f64::from(self.layout.output_height) / 1_080.0)
                    .round()
                    .clamp(1.0, 2.0) as i32;
                draw_cursor_with_scale(rgb, width, height, shifted, scale, None);
            }
        }
    }

    /// Composites the already-prepared clicks and cursor directly in place onto
    /// a tight 4-byte-per-pixel BGRA sub-buffer covering `(left, top, right, bottom)`,
    /// eliminating BGRA->RGB24->BGRA32 conversion loops on Windows hardware recording.
    #[cfg(any(target_os = "windows", test))]
    pub fn draw_region_bgra(
        &mut self,
        bgra: &mut [u8],
        bounds: (u32, u32, u32, u32),
        sample: Option<PointerSample>,
        cursor: Option<&std::sync::Arc<captures_capture::CursorImage>>,
        now: Instant,
    ) {
        let (left, top, right, bottom) = bounds;
        let width = right - left;
        let height = bottom - top;
        let stride = width as usize * 4;
        let origin = (left as i32, top as i32);
        let mapped = sample.and_then(|sample| self.layout.map(sample));

        for click in &self.clicks {
            let shifted = ClickAnimation {
                position: (click.position.0 - origin.0, click.position.1 - origin.1),
                started_at: click.started_at,
            };
            draw_click_strided(bgra, width, height, stride, 4, true, &shifted, now, None);
        }
        if self.show_cursor
            && let Some(position) = mapped
        {
            let shifted = (position.0 - origin.0, position.1 - origin.1);
            if let Some(cursor_arc) = cursor {
                let (scale_x, scale_y) = self.cursor_scale();
                let scaled =
                    self.cached_scaled_cursor(cursor_arc, Some(cursor_arc), scale_x, scale_y);
                let mut view = StridedRgbInRgbaView {
                    buf: bgra,
                    width,
                    height,
                    stride,
                    bgra: true,
                };
                scaled.overlay(&mut view, shifted, scale_x, scale_y);
            } else if !cfg!(target_os = "windows") {
                let scale = (f64::from(self.layout.output_height) / 1_080.0)
                    .round()
                    .clamp(1.0, 2.0) as i32;
                draw_cursor_with_scale_strided(
                    bgra, width, height, stride, 4, true, shifted, scale, None,
                );
            }
        }
    }

    #[cfg(test)]
    pub fn draw(
        &mut self,
        rgb: &mut [u8],
        sample: Option<PointerSample>,
        cursor: Option<&captures_capture::CursorImage>,
        now: Instant,
    ) -> OverlayPatch {
        let mut patch = OverlayPatch::default();
        let stride = self.layout.output_width as usize * 3;
        self.draw_strided_into(rgb, stride, 3, false, sample, cursor, None, now, &mut patch);
        patch
    }

    /// Composite clicks and cursor directly onto a strided RGBA or BGRA buffer,
    /// recording touched color bytes in `patch` (reusing its allocation across
    /// frames) so [`OverlayPatch::restore_in_place`] can undo them after encode.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_pixels_into(
        &mut self,
        buf: &mut [u8],
        stride: usize,
        bgra: bool,
        sample: Option<PointerSample>,
        cursor: Option<&std::sync::Arc<captures_capture::CursorImage>>,
        now: Instant,
        patch: &mut OverlayPatch,
    ) {
        self.draw_strided_into(
            buf,
            stride,
            4,
            bgra,
            sample,
            cursor.map(std::sync::Arc::as_ref),
            cursor,
            now,
            patch,
        );
    }

    #[cfg(test)]
    pub fn draw_rgba_into(
        &mut self,
        rgba: &mut [u8],
        stride: usize,
        sample: Option<PointerSample>,
        cursor: Option<&captures_capture::CursorImage>,
        now: Instant,
        patch: &mut OverlayPatch,
    ) {
        self.draw_strided_into(rgba, stride, 4, false, sample, cursor, None, now, patch);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_strided_into(
        &mut self,
        buf: &mut [u8],
        stride: usize,
        channels: usize,
        bgra: bool,
        sample: Option<PointerSample>,
        cursor: Option<&captures_capture::CursorImage>,
        cursor_arc: Option<&std::sync::Arc<captures_capture::CursorImage>>,
        now: Instant,
        patch: &mut OverlayPatch,
    ) {
        patch.pixels.clear();
        let mapped = sample.and_then(|sample| self.layout.map(sample));
        self.advance_clicks(sample, mapped, now);

        for click in &self.clicks {
            draw_click_strided(
                buf,
                self.layout.output_width,
                self.layout.output_height,
                stride,
                channels,
                bgra,
                click,
                now,
                Some(patch),
            );
        }
        if self.show_cursor
            && let Some(position) = mapped
        {
            if let Some(cursor) = cursor {
                self.draw_native_cursor_strided(
                    buf, stride, channels, bgra, position, cursor, cursor_arc, patch,
                );
            } else if !cfg!(target_os = "windows") {
                draw_cursor_strided(
                    buf,
                    self.layout.output_width,
                    self.layout.output_height,
                    stride,
                    channels,
                    bgra,
                    position,
                    Some(patch),
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_native_cursor_strided(
        &mut self,
        buf: &mut [u8],
        stride: usize,
        channels: usize,
        bgra: bool,
        position: (i32, i32),
        cursor: &captures_capture::CursorImage,
        cursor_arc: Option<&std::sync::Arc<captures_capture::CursorImage>>,
        patch: &mut OverlayPatch,
    ) {
        let width = self.layout.output_width;
        let height = self.layout.output_height;
        let (scale_x, scale_y) = self.cursor_scale();
        let left = position.0 - (cursor.hot_spot_x * scale_x).round() as i32;
        let top = position.1 - (cursor.hot_spot_y * scale_y).round() as i32;
        let scaled = self.cached_scaled_cursor(cursor, cursor_arc, scale_x, scale_y);
        let scaled_w = scaled.pixels.width() as i32;
        let scaled_h = scaled.pixels.height() as i32;
        let right = left + scaled_w;
        let bottom = top + scaled_h;
        // Retain the original pixels before compositing. Click highlights may
        // have saved some pixels already; keep those originals so restoring
        // removes both overlays. Skip transparent cursor pixels (typically >75%
        // of the bounding box) when no AND-mask is active.
        let y0 = top.max(0);
        let y1 = bottom.min(height as i32);
        let x0 = left.max(0);
        let x1 = right.min(width as i32);
        if x1 > x0 && y1 > y0 {
            if scaled.and_mask.is_some() {
                patch
                    .pixels
                    .reserve((x1 - x0) as usize * (y1 - y0) as usize);
                for y in y0..y1 {
                    let row_offset = y as usize * stride;
                    for x in x0..x1 {
                        let index = row_offset + x as usize * channels;
                        if let Some(px) = buf.get(index..index + 3) {
                            patch.pixels.push((index, [px[0], px[1], px[2]]));
                        }
                    }
                }
            } else {
                let cursor_raw = scaled.pixels.as_raw();
                let cursor_w = scaled.pixels.width() as usize;
                for y in y0..y1 {
                    let sy = (y - top) as usize;
                    let cursor_row = &cursor_raw[sy * cursor_w * 4..];
                    let row_offset = y as usize * stride;
                    for x in x0..x1 {
                        let sx = (x - left) as usize;
                        if cursor_row[sx * 4 + 3] == 0 {
                            continue;
                        }
                        let index = row_offset + x as usize * channels;
                        if let Some(px) = buf.get(index..index + 3) {
                            patch.pixels.push((index, [px[0], px[1], px[2]]));
                        }
                    }
                }
            }
        }
        if channels == 3 && !bgra && stride == width as usize * 3 {
            if let Some(mut image) =
                image::ImageBuffer::<image::Rgb<u8>, _>::from_raw(width, height, buf)
            {
                scaled.overlay(&mut image, position, scale_x, scale_y);
            }
        } else if channels == 4 {
            let mut view = StridedRgbInRgbaView {
                buf,
                width,
                height,
                stride,
                bgra,
            };
            scaled.overlay(&mut view, position, scale_x, scale_y);
        }
    }
}

/// View over a strided RGBA or BGRA buffer that reads/writes only the color
/// channels so `CursorImage::overlay` composites directly into a cropped/unscaled
/// frame without touching alpha or copying rows.
struct StridedRgbInRgbaView<'a> {
    buf: &'a mut [u8],
    width: u32,
    height: u32,
    stride: usize,
    bgra: bool,
}

impl image::GenericImageView for StridedRgbInRgbaView<'_> {
    type Pixel = image::Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let index = y as usize * self.stride + x as usize * 4;
        if self.bgra {
            image::Rgb([self.buf[index + 2], self.buf[index + 1], self.buf[index]])
        } else {
            image::Rgb([self.buf[index], self.buf[index + 1], self.buf[index + 2]])
        }
    }
}

impl image::GenericImage for StridedRgbInRgbaView<'_> {
    fn get_pixel_mut(&mut self, _x: u32, _y: u32) -> &mut Self::Pixel {
        unreachable!("CursorImage::overlay uses get_pixel and put_pixel")
    }

    fn put_pixel(&mut self, x: u32, y: u32, pixel: Self::Pixel) {
        let index = y as usize * self.stride + x as usize * 4;
        if self.bgra {
            self.buf[index] = pixel.0[2];
            self.buf[index + 1] = pixel.0[1];
            self.buf[index + 2] = pixel.0[0];
        } else {
            self.buf[index] = pixel.0[0];
            self.buf[index + 1] = pixel.0[1];
            self.buf[index + 2] = pixel.0[2];
        }
    }

    fn blend_pixel(&mut self, x: u32, y: u32, pixel: Self::Pixel) {
        self.put_pixel(x, y, pixel);
    }
}

/// The original value of every pixel this frame's overlay touched, in the
/// order they were saved. A pixel drawn twice is saved twice; restoring in
/// reverse writes its first (unmodified) value last. A map keyed by pixel
/// cost up to 2 ms per frame for a large cursor and two click ripples.
#[derive(Default)]
pub struct OverlayPatch {
    pixels: Vec<(usize, [u8; 3])>,
}

impl OverlayPatch {
    #[cfg(test)]
    pub fn restore(mut self, rgb: &mut [u8]) {
        self.restore_in_place(rgb);
    }

    /// Restore all saved RGB pixels in reverse order and clear the patch while
    /// retaining its heap capacity for the next frame.
    pub fn restore_in_place(&mut self, buf: &mut [u8]) {
        for &(index, pixel) in self.pixels.iter().rev() {
            if let Some(destination) = buf.get_mut(index..index.saturating_add(3)) {
                destination.copy_from_slice(&pixel);
            }
        }
        self.pixels.clear();
    }
}

#[cfg(test)]
fn draw_click(
    rgb: &mut [u8],
    width: u32,
    height: u32,
    click: &ClickAnimation,
    now: Instant,
    patch: Option<&mut OverlayPatch>,
) {
    draw_click_strided(
        rgb,
        width,
        height,
        width as usize * 3,
        3,
        false,
        click,
        now,
        patch,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_click_strided(
    buf: &mut [u8],
    width: u32,
    height: u32,
    stride: usize,
    channels: usize,
    bgra: bool,
    click: &ClickAnimation,
    now: Instant,
    mut patch: Option<&mut OverlayPatch>,
) {
    let elapsed = now.saturating_duration_since(click.started_at);
    let progress = (elapsed.as_secs_f64() / CLICK_DURATION.as_secs_f64()).clamp(0.0, 1.0);
    let radius = 7.0 + progress * 23.0;
    let thickness = 3.5;
    let alpha = (0.9 * (1.0 - progress)).max(0.0);
    let boundary = radius.ceil() as i32 + 1;
    let inner = (radius - thickness).max(0.0);
    let outer = radius + thickness;
    let inner_sq = inner * inner;
    let outer_sq = outer * outer;
    let color = if bgra {
        [CLICK_COLOR[2], CLICK_COLOR[1], CLICK_COLOR[0]]
    } else {
        CLICK_COLOR
    };
    let inv = 1.0 - alpha;
    let mut lut = [[0_u8; 256]; 3];
    for (c, channel_lut) in lut.iter_mut().enumerate() {
        let src_term = f64::from(color[c]) * alpha;
        for (d, slot) in channel_lut.iter_mut().enumerate() {
            *slot = (f64::from(d as u8) * inv + src_term)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    let y_min = (-boundary).max(-click.position.1);
    let y_max = boundary.min(height as i32 - 1 - click.position.1);
    if y_min > y_max {
        return;
    }
    if let Some(patch) = patch.as_deref_mut() {
        let approx_area = ((outer_sq - inner_sq) * std::f64::consts::PI).ceil() as usize;
        patch.pixels.reserve(approx_area);
    }
    let w_i32 = width as i32;
    let cx = click.position.0;
    let cy = click.position.1;
    for y in y_min..=y_max {
        let yy_f = f64::from(y * y);
        if yy_f > outer_sq {
            continue;
        }
        let max_x = ((outer_sq - yy_f).sqrt().floor() as i32).min(boundary);
        let row_offset = (cy + y) as usize * stride;
        let x_left = (-max_x).max(-cx);
        let x_right = max_x.min(w_i32 - 1 - cx);
        if x_left > x_right {
            continue;
        }
        let apply_span =
            |x_start: i32, x_end: i32, buf: &mut [u8], patch: &mut Option<&mut OverlayPatch>| {
                for x in x_start..=x_end {
                    let d2 = f64::from(x * x) + yy_f;
                    if d2 < inner_sq || d2 > outer_sq {
                        continue;
                    }
                    let index = row_offset + (cx + x) as usize * channels;
                    if let Some(dst) = buf.get_mut(index..index + 3) {
                        if let Some(patch) = patch.as_deref_mut() {
                            patch.pixels.push((index, [dst[0], dst[1], dst[2]]));
                        }
                        dst[0] = lut[0][usize::from(dst[0])];
                        dst[1] = lut[1][usize::from(dst[1])];
                        dst[2] = lut[2][usize::from(dst[2])];
                    }
                }
            };
        if yy_f < inner_sq {
            let hole = (inner_sq - yy_f).sqrt().floor() as i32;
            let left_end = x_right.min(-hole);
            if x_left <= left_end {
                apply_span(x_left, left_end, buf, &mut patch);
            }
            let right_start = x_left.max(hole.max(1));
            if right_start <= x_right {
                apply_span(right_start, x_right, buf, &mut patch);
            }
        } else {
            apply_span(x_left, x_right, buf, &mut patch);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cursor_strided(
    buf: &mut [u8],
    width: u32,
    height: u32,
    stride: usize,
    channels: usize,
    bgra: bool,
    position: (i32, i32),
    patch: Option<&mut OverlayPatch>,
) {
    let scale = (f64::from(height) / 1_080.0).round().clamp(1.0, 2.0) as i32;
    draw_cursor_with_scale_strided(
        buf, width, height, stride, channels, bgra, position, scale, patch,
    );
}

fn rasterize_cursor(scale: i32) -> Vec<(i32, i32, [u8; 3])> {
    let mut pixels = Vec::new();
    for (polygon, color) in [
        (&CURSOR_OUTLINE, [24, 24, 24]),
        (&CURSOR_FILL, [248, 248, 248]),
    ] {
        let scaled = polygon.map(|(x, y)| (x * scale, y * scale));
        let max_x = scaled.iter().map(|(x, _)| *x).max().unwrap_or_default();
        let max_y = scaled.iter().map(|(_, y)| *y).max().unwrap_or_default();
        for y in 0..=max_y {
            for x in 0..=max_x {
                if point_in_polygon(x, y, &scaled) {
                    pixels.push((x, y, color));
                }
            }
        }
    }
    pixels
}

fn cached_cursor_pixels(scale: i32) -> Option<&'static [(i32, i32, [u8; 3])]> {
    static SCALE_1: std::sync::OnceLock<Vec<(i32, i32, [u8; 3])>> = std::sync::OnceLock::new();
    static SCALE_2: std::sync::OnceLock<Vec<(i32, i32, [u8; 3])>> = std::sync::OnceLock::new();
    match scale {
        1 => Some(SCALE_1.get_or_init(|| rasterize_cursor(1))),
        2 => Some(SCALE_2.get_or_init(|| rasterize_cursor(2))),
        _ => None,
    }
}

#[cfg(test)]
fn draw_cursor_with_scale(
    rgb: &mut [u8],
    width: u32,
    height: u32,
    position: (i32, i32),
    scale: i32,
    patch: Option<&mut OverlayPatch>,
) {
    draw_cursor_with_scale_strided(
        rgb,
        width,
        height,
        width as usize * 3,
        3,
        false,
        position,
        scale,
        patch,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_cursor_with_scale_strided(
    buf: &mut [u8],
    width: u32,
    height: u32,
    stride: usize,
    channels: usize,
    bgra: bool,
    position: (i32, i32),
    scale: i32,
    mut patch: Option<&mut OverlayPatch>,
) {
    if let Some(pixels) = cached_cursor_pixels(scale) {
        for &(dx, dy, color) in pixels {
            let color = if bgra {
                [color[2], color[1], color[0]]
            } else {
                color
            };
            blend_pixel_strided(
                buf,
                width,
                height,
                stride,
                channels,
                position.0 + dx,
                position.1 + dy,
                color,
                1.0,
                patch.as_deref_mut(),
            );
        }
        return;
    }
    for (dx, dy, color) in rasterize_cursor(scale) {
        let color = if bgra {
            [color[2], color[1], color[0]]
        } else {
            color
        };
        blend_pixel_strided(
            buf,
            width,
            height,
            stride,
            channels,
            position.0 + dx,
            position.1 + dy,
            color,
            1.0,
            patch.as_deref_mut(),
        );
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

#[allow(clippy::too_many_arguments)]
fn blend_pixel_strided(
    buf: &mut [u8],
    width: u32,
    height: u32,
    stride: usize,
    channels: usize,
    x: i32,
    y: i32,
    color: [u8; 3],
    alpha: f64,
    patch: Option<&mut OverlayPatch>,
) {
    let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
        return;
    };
    if x >= width || y >= height {
        return;
    }
    let index = usize::try_from(y)
        .unwrap_or_default()
        .saturating_mul(stride)
        .saturating_add(
            usize::try_from(x)
                .unwrap_or_default()
                .saturating_mul(channels),
        );
    let Some(destination) = buf.get_mut(index..index.saturating_add(3)) else {
        return;
    };
    if let Some(patch) = patch {
        patch
            .pixels
            .push((index, [destination[0], destination[1], destination[2]]));
    }
    if alpha >= 1.0 {
        destination.copy_from_slice(&color);
        return;
    }
    let inv = 1.0 - alpha;
    for channel in 0..3 {
        destination[channel] =
            (f64::from(destination[channel]) * inv + f64::from(color[channel]) * alpha + 0.5)
                .clamp(0.0, 255.0) as u8;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use captures_recording::CaptureRect;

    use super::{PointerCaptureSpace, PointerLayout, PointerOverlay, PointerSample};

    fn layout() -> PointerLayout {
        PointerLayout::new(
            100,
            50,
            CaptureRect {
                x: 100,
                y: 50,
                width: 800,
                height: 450,
            },
            1_600,
            900,
            2.0,
        )
    }

    #[test]
    fn maps_scaled_global_pointer_into_recorded_region() {
        assert_eq!(
            layout().map(PointerSample {
                x: 800,
                y: 500,
                primary_down: false,
                secondary_down: false,
            }),
            Some((400, 300))
        );
    }

    #[test]
    fn windows_region_layout_converts_physical_cursor_into_overlay_space() {
        let layout = PointerLayout::for_capture(
            PointerCaptureSpace {
                display_x: 0,
                display_y: 0,
                scale_factor: 2.0,
                physical_display_geometry: true,
                source: CaptureRect {
                    x: 100,
                    y: 50,
                    width: 800,
                    height: 450,
                },
                source_is_overlay_space: true,
            },
            1_600,
            900,
        );
        // Physical (800, 500) → DIP (400, 250) → region-local (300, 200) → 1600×900.
        assert_eq!(
            layout.map(PointerSample {
                x: 800,
                y: 500,
                primary_down: false,
                secondary_down: false,
            }),
            Some((600, 400))
        );
    }

    #[test]
    fn windows_display_layout_keeps_physical_cursor_and_source_aligned() {
        let layout = PointerLayout::for_capture(
            PointerCaptureSpace {
                display_x: 100,
                display_y: 50,
                scale_factor: 2.0,
                physical_display_geometry: true,
                source: CaptureRect {
                    x: 0,
                    y: 0,
                    width: 3_840,
                    height: 2_160,
                },
                source_is_overlay_space: false,
            },
            1_920,
            1_080,
        );
        assert_eq!(
            layout.map(PointerSample {
                x: 900,
                y: 550,
                primary_down: false,
                secondary_down: false,
            }),
            Some((400, 250))
        );
    }

    #[test]
    fn linux_region_layout_divides_physical_pointer_samples() {
        let layout = PointerLayout::for_capture(
            PointerCaptureSpace {
                display_x: 100,
                display_y: 50,
                scale_factor: 2.0,
                physical_display_geometry: false,
                source: CaptureRect {
                    x: 100,
                    y: 50,
                    width: 800,
                    height: 450,
                },
                source_is_overlay_space: true,
            },
            1_600,
            900,
        );
        assert_eq!(
            layout.map(PointerSample {
                x: 800,
                y: 500,
                primary_down: false,
                secondary_down: false,
            }),
            Some((400, 300))
        );
    }

    #[test]
    fn cursor_overlay_restores_the_unmodified_frame() {
        let now = Instant::now();
        let mut overlay = PointerOverlay::new(layout(), true, false);
        let mut rgb = vec![32; 1_600 * 900 * 3];
        let original = rgb.clone();
        let patch = overlay.draw(
            &mut rgb,
            Some(PointerSample {
                x: 800,
                y: 500,
                primary_down: false,
                secondary_down: false,
            }),
            Some(&captures_capture::CursorImage {
                pixels: image::RgbaImage::from_pixel(3, 2, image::Rgba([180, 23, 61, 128])),
                and_mask: None,
                logical_width: 3.,
                logical_height: 2.,
                hot_spot_x: 1.,
                hot_spot_y: 0.,
            }),
            now,
        );
        // Physical cursor dimensions scale once: the output/source ratio is
        // 2, but the pointer sample is also physical (pointer_scale = 2).
        let pixel = |x: usize, y: usize| (y * 1_600 + x) * 3;
        assert_eq!(&rgb[pixel(399, 300)..pixel(399, 300) + 3], &[106, 27, 46]);
        assert_eq!(&rgb[pixel(401, 301)..pixel(401, 301) + 3], &[106, 27, 46]);
        assert_eq!(&rgb[pixel(398, 300)..pixel(398, 300) + 3], &[32; 3]);
        assert_eq!(&rgb[pixel(402, 301)..pixel(402, 301) + 3], &[32; 3]);
        patch.restore(&mut rgb);
        assert_eq!(rgb, original);
    }

    #[test]
    fn click_edge_draws_a_temporary_ripple() {
        let now = Instant::now();
        let mut overlay = PointerOverlay::new(layout(), false, true);
        let mut rgb = vec![0; 1_600 * 900 * 3];
        let patch = overlay.draw(
            &mut rgb,
            Some(PointerSample {
                x: 800,
                y: 500,
                primary_down: true,
                secondary_down: false,
            }),
            None,
            now + Duration::from_millis(100),
        );
        assert!(rgb.iter().any(|channel| *channel != 0));
        patch.restore(&mut rgb);
        assert!(rgb.iter().all(|channel| *channel == 0));

        // A second click 50 ms later draws a ripple over the first one, so
        // those pixels are blended twice; restoring must undo both.
        let original: Vec<u8> = (0..1_600 * 900 * 3)
            .map(|index| (index % 251) as u8)
            .collect();
        let mut rgb = original.clone();
        for (millis, down) in [(125, false), (150, true)] {
            let patch = overlay.draw(
                &mut rgb,
                Some(PointerSample {
                    x: 800,
                    y: 500,
                    primary_down: down,
                    secondary_down: false,
                }),
                None,
                now + Duration::from_millis(millis),
            );
            assert_ne!(rgb, original);
            patch.restore(&mut rgb);
            assert_eq!(rgb, original);
        }
    }

    #[test]
    fn draw_region_matches_full_frame_draw() {
        let now = Instant::now();
        let cursor = captures_capture::CursorImage {
            pixels: image::RgbaImage::from_pixel(5, 4, image::Rgba([180, 23, 61, 180])),
            and_mask: None,
            logical_width: 5.,
            logical_height: 4.,
            hot_spot_x: 2.,
            hot_spot_y: 1.,
        };
        let original: Vec<u8> = (0..1_600 * 900 * 3)
            .map(|index| ((index * 17) % 251) as u8)
            .collect();
        let sample = Some(PointerSample {
            x: 800,
            y: 500,
            primary_down: true,
            secondary_down: false,
        });
        let at = now + Duration::from_millis(80);

        let mut full_overlay = PointerOverlay::new(layout(), true, true);
        let mut full_rgb = original.clone();
        let _ = full_overlay.draw(&mut full_rgb, sample, Some(&cursor), at);

        let mut region_overlay = PointerOverlay::new(layout(), true, true);
        let bounds = region_overlay
            .prepare_bounds(sample, Some(&cursor), at)
            .expect("bounds for cursor and click");
        let (left, top, right, bottom) = bounds;
        let sub_w = (right - left) as usize;
        let sub_h = (bottom - top) as usize;
        let mut sub_rgb = vec![0u8; sub_w * sub_h * 3];
        for row in 0..sub_h {
            let src = ((top as usize + row) * 1_600 + left as usize) * 3;
            let dst = row * sub_w * 3;
            sub_rgb[dst..dst + sub_w * 3].copy_from_slice(&original[src..src + sub_w * 3]);
        }
        region_overlay.draw_region(&mut sub_rgb, bounds, sample, Some(&cursor), at);

        let mut patched = original.clone();
        for row in 0..sub_h {
            let src = row * sub_w * 3;
            let dst = ((top as usize + row) * 1_600 + left as usize) * 3;
            patched[dst..dst + sub_w * 3].copy_from_slice(&sub_rgb[src..src + sub_w * 3]);
        }
        assert_eq!(patched, full_rgb);
    }

    #[test]
    fn prepare_regions_splits_disjoint_cursor_and_click_and_matches_full_frame() {
        let now = Instant::now();
        let cursor = captures_capture::CursorImage {
            pixels: image::RgbaImage::from_pixel(5, 4, image::Rgba([180, 23, 61, 180])),
            and_mask: None,
            logical_width: 5.,
            logical_height: 4.,
            hot_spot_x: 2.,
            hot_spot_y: 1.,
        };
        let original: Vec<u8> = (0..1_600 * 900 * 3)
            .map(|index| ((index * 19) % 251) as u8)
            .collect();
        // Click near top-left of layout()'s region, then move cursor far away to bottom-right while the ripple is active.
        let click_sample = Some(PointerSample {
            x: 500,
            y: 300,
            primary_down: true,
            secondary_down: false,
        });
        let moved_sample = Some(PointerSample {
            x: 1_400,
            y: 780,
            primary_down: false,
            secondary_down: false,
        });
        let t0 = now;
        let t1 = now + Duration::from_millis(80);

        let mut full_overlay = PointerOverlay::new(layout(), true, true);
        let mut scratch = original.clone();
        let _ = full_overlay.draw(&mut scratch, click_sample, Some(&cursor), t0);
        let mut full_rgb = original.clone();
        let _ = full_overlay.draw(&mut full_rgb, moved_sample, Some(&cursor), t1);

        let mut region_overlay = PointerOverlay::new(layout(), true, true);
        let _ = region_overlay.prepare_regions(click_sample, Some(&cursor), t0);
        let regions = region_overlay.prepare_regions(moved_sample, Some(&cursor), t1);
        assert_eq!(
            regions.len(),
            2,
            "disjoint click and cursor should stay separate: {regions:?}"
        );

        let mut patched = original.clone();
        for bounds in regions {
            let (left, top, right, bottom) = bounds;
            let sub_w = (right - left) as usize;
            let sub_h = (bottom - top) as usize;
            let mut sub_rgb = vec![0u8; sub_w * sub_h * 3];
            for row in 0..sub_h {
                let src = ((top as usize + row) * 1_600 + left as usize) * 3;
                let dst = row * sub_w * 3;
                sub_rgb[dst..dst + sub_w * 3].copy_from_slice(&patched[src..src + sub_w * 3]);
            }
            region_overlay.draw_region(&mut sub_rgb, bounds, moved_sample, Some(&cursor), t1);
            for row in 0..sub_h {
                let src = row * sub_w * 3;
                let dst = ((top as usize + row) * 1_600 + left as usize) * 3;
                patched[dst..dst + sub_w * 3].copy_from_slice(&sub_rgb[src..src + sub_w * 3]);
            }
        }
        assert_eq!(patched, full_rgb);
    }

    #[test]
    fn draw_rgba_into_matches_draw_and_restores_strided_buffer() {
        let now = Instant::now();
        let cursor = captures_capture::CursorImage {
            pixels: image::RgbaImage::from_fn(24, 24, |x, y| {
                if x < 16 && y < 16 {
                    image::Rgba([255, 255, 255, 220])
                } else {
                    image::Rgba([0, 0, 0, 0])
                }
            }),
            and_mask: None,
            logical_width: 24.,
            logical_height: 24.,
            hot_spot_x: 3.,
            hot_spot_y: 4.,
        };
        let (width, height) = (1_600usize, 900usize);
        let stride = (width + 13) * 4; // padded row stride (e.g. cropped region)
        let original_rgb: Vec<u8> = (0..width * height * 3)
            .map(|i| ((i * 29 + 11) % 256) as u8)
            .collect();
        let mut rgba = vec![0x77_u8; stride * height];
        for y in 0..height {
            for x in 0..width {
                let src = (y * width + x) * 3;
                let dst = y * stride + x * 4;
                rgba[dst] = original_rgb[src];
                rgba[dst + 1] = original_rgb[src + 1];
                rgba[dst + 2] = original_rgb[src + 2];
                rgba[dst + 3] = 255;
            }
        }
        let original_rgba = rgba.clone();

        let sample = Some(PointerSample {
            x: 500,
            y: 300,
            primary_down: true,
            secondary_down: false,
        });
        let mut rgb_overlay = PointerOverlay::new(layout(), true, true);
        let mut expected_rgb = original_rgb.clone();
        let rgb_patch = rgb_overlay.draw(&mut expected_rgb, sample, Some(&cursor), now);

        let mut rgba_overlay = PointerOverlay::new(layout(), true, true);
        let mut reusable_patch = super::OverlayPatch::default();
        rgba_overlay.draw_rgba_into(
            &mut rgba,
            stride,
            sample,
            Some(&cursor),
            now,
            &mut reusable_patch,
        );

        for y in 0..height {
            for x in 0..width {
                let src = (y * width + x) * 3;
                let dst = y * stride + x * 4;
                assert_eq!(
                    &rgba[dst..dst + 3],
                    &expected_rgb[src..src + 3],
                    "RGB mismatch at ({x}, {y})"
                );
                assert_eq!(rgba[dst + 3], 255, "alpha changed at ({x}, {y})");
            }
        }

        rgb_patch.restore(&mut expected_rgb);
        assert_eq!(expected_rgb, original_rgb);
        reusable_patch.restore_in_place(&mut rgba);
        assert_eq!(rgba, original_rgba);
    }

    #[test]
    fn draw_region_bgra_and_pixels_bgra_match_rgb_bit_exact() {
        let now = Instant::now();
        let cursor = std::sync::Arc::new(captures_capture::CursorImage {
            pixels: image::RgbaImage::from_fn(24, 24, |x, y| {
                if x < 16 && y < 16 {
                    image::Rgba([240, 120, 40, 210])
                } else {
                    image::Rgba([0, 0, 0, 0])
                }
            }),
            and_mask: None,
            logical_width: 24.,
            logical_height: 24.,
            hot_spot_x: 3.,
            hot_spot_y: 4.,
        });
        let (width, height) = (1_600usize, 900usize);
        let original_rgb: Vec<u8> = (0..width * height * 3)
            .map(|i| ((i * 29 + 11) % 256) as u8)
            .collect();
        let mut bgra = vec![0_u8; width * height * 4];
        for (dst, src) in bgra.chunks_exact_mut(4).zip(original_rgb.chunks_exact(3)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }
        let original_bgra = bgra.clone();
        let sample = Some(PointerSample {
            x: 500,
            y: 300,
            primary_down: true,
            secondary_down: false,
        });

        let mut rgb_overlay = PointerOverlay::new(layout(), true, true);
        let mut expected_rgb = original_rgb.clone();
        let _ = rgb_overlay.draw(&mut expected_rgb, sample, Some(&cursor), now);

        let mut bgra_overlay = PointerOverlay::new(layout(), true, true);
        let mut patch = super::OverlayPatch::default();
        bgra_overlay.draw_pixels_into(
            &mut bgra,
            width * 4,
            true,
            sample,
            Some(&cursor),
            now,
            &mut patch,
        );
        for (idx, (px, exp)) in bgra
            .chunks_exact(4)
            .zip(expected_rgb.chunks_exact(3))
            .enumerate()
        {
            assert_eq!([px[2], px[1], px[0]], [exp[0], exp[1], exp[2]], "px {idx}");
            assert_eq!(px[3], 255);
        }
        patch.restore_in_place(&mut bgra);
        assert_eq!(bgra, original_bgra);

        let mut region_overlay = PointerOverlay::new(layout(), true, true);
        let regions = region_overlay.prepare_regions(sample, Some(&cursor), now);
        assert!(!regions.is_empty());
        for bounds in regions {
            let (left, top, right, bottom) = bounds;
            let sub_w = (right - left) as usize;
            let sub_h = (bottom - top) as usize;
            let mut sub_bgra = vec![0_u8; sub_w * sub_h * 4];
            for row in 0..sub_h {
                let src = ((top as usize + row) * width + left as usize) * 4;
                sub_bgra[row * sub_w * 4..(row + 1) * sub_w * 4]
                    .copy_from_slice(&bgra[src..src + sub_w * 4]);
            }
            region_overlay.draw_region_bgra(&mut sub_bgra, bounds, sample, Some(&cursor), now);
            for row in 0..sub_h {
                let dst = ((top as usize + row) * width + left as usize) * 4;
                bgra[dst..dst + sub_w * 4]
                    .copy_from_slice(&sub_bgra[row * sub_w * 4..(row + 1) * sub_w * 4]);
            }
        }
        for (idx, (px, exp)) in bgra
            .chunks_exact(4)
            .zip(expected_rgb.chunks_exact(3))
            .enumerate()
        {
            assert_eq!(
                [px[2], px[1], px[0]],
                [exp[0], exp[1], exp[2]],
                "region px {idx}"
            );
            assert_eq!(px[3], 255);
        }
    }
}
