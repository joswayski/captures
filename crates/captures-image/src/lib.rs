//! Toolkit-independent annotation rendering in source-image pixel coordinates.
//! Layers are composited in document order, then the crop is applied. This crate
//! owns neither editor state nor file/clipboard operations.

mod encoding;
mod export;
mod png;
pub mod text;
pub use encoding::{composite_onto_white, encode_jpeg, encode_jpeg_rgba, encode_webp};
pub use export::{
    ExportFormat, ExportOptions, ExportQuality, ExportSize, PngOptions, encode_export,
    encode_export_with_lossless_png, encode_png_export_with_baseline, resize_for_export,
};
pub use png::{
    PNG_MAXIMUM_COLOR_STEPS, encode_png_export, encode_png_export_dithered,
    png_palette_colors_for_quality,
};

use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock, OnceLock},
};

use captures_history::is_opaque;
use fontdue::layout::{CoordinateSystem, Layout, LayoutSettings, TextStyle};
use image::{Pixel, Rgba, RgbaImage};
use tiny_skia::{
    FillRule, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, PathSegment, Pixmap, Stroke,
    Transform,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Bounds {
    fn center(self) -> Point {
        Point {
            x: self.x + self.width / 2.0,
            y: self.y + self.height / 2.0,
        }
    }

    fn from_points(points: impl IntoIterator<Item = Point>) -> Option<Self> {
        let mut points = points.into_iter();
        let first = points.next()?;
        let (mut left, mut top, mut right, mut bottom) = (first.x, first.y, first.x, first.y);
        for point in points {
            left = left.min(point.x);
            top = top.min(point.y);
            right = right.max(point.x);
            bottom = bottom.max(point.y);
        }
        Some(Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    fn corners(self) -> [Point; 4] {
        [
            Point {
                x: self.x,
                y: self.y,
            },
            Point {
                x: self.x + self.width,
                y: self.y,
            },
            Point {
                x: self.x + self.width,
                y: self.y + self.height,
            },
            Point {
                x: self.x,
                y: self.y + self.height,
            },
        ]
    }
}

#[derive(Clone, Debug)]
pub enum Shape {
    Freehand(Vec<Point>),
    /// Shipping freehand smoothing: midpoint quadratics followed by a final line.
    SmoothPath(Vec<Point>),
    /// Shipping line controls: straight, one quadratic, or midpoint quadratics
    /// with a final controlled segment into the endpoint.
    ControlledPath(Vec<Point>),
    /// A closed contour, including concave shapes such as stars. Uses nonzero winding.
    Polygon(Vec<Point>),
    /// Shipping tapered arrow polygon with a mitered hairline outline.
    TaperedArrow(Vec<Point>),
    Line {
        start: Point,
        end: Point,
    },
    Arrow {
        start: Point,
        end: Point,
    },
    Rectangle {
        origin: Point,
        width: f32,
        height: f32,
    },
    RoundedRectangle {
        origin: Point,
        width: f32,
        height: f32,
        radius: f32,
    },
    Ellipse {
        origin: Point,
        width: f32,
        height: f32,
    },
    /// Font bytes are explicit: rendering never consults host-installed fonts.
    Text {
        origin: Point,
        text: String,
        font_size: f32,
        font_data: Arc<[u8]>,
    },
    /// Straight-alpha pixels fitted to document-space bounds. Layer color's
    /// alpha controls opacity; its RGB, stroke width and fill are ignored.
    Image {
        origin: Point,
        width: f32,
        height: f32,
        pixels: Arc<RgbaImage>,
    },
}

/// The six compositing choices exposed by the shipping image editor.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
}

/// Maximum Canvas shadow blur accepted by the shipping editor renderer.
pub const DROP_SHADOW_BLUR_MAX: f32 = 100.0;
/// Maximum absolute Canvas shadow offset accepted by the shipping editor renderer.
pub const DROP_SHADOW_OFFSET_MAX: f32 = 500.0;

/// Canvas-style shadow applied independently to each fill and stroke paint.
/// Blur and offsets are measured in output pixels and are not transformed with
/// layer geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropShadow {
    pub color: [u8; 4],
    pub blur: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}

impl DropShadow {
    fn validate(self, layer_id: u64) -> Result<(), String> {
        if !self.blur.is_finite()
            || self.blur < 0.0
            || self.blur > DROP_SHADOW_BLUR_MAX
            || !self.offset_x.is_finite()
            || self.offset_x.abs() > DROP_SHADOW_OFFSET_MAX
            || !self.offset_y.is_finite()
            || self.offset_y.abs() > DROP_SHADOW_OFFSET_MAX
        {
            return Err(format!("Layer {layer_id} has invalid drop shadow"));
        }
        Ok(())
    }

    fn is_visible(self) -> bool {
        self.color[3] != 0 && (self.blur > 0.0 || self.offset_x != 0.0 || self.offset_y != 0.0)
    }

    /// Conservative padding used by the shipping editor's painted-bounds policy.
    pub fn painted_bounds_padding(self) -> f32 {
        if self.color[3] == 0 {
            0.0
        } else {
            (self.blur * 2.0 + self.offset_x.abs().max(self.offset_y.abs())).ceil()
        }
    }
}

impl BlendMode {
    fn raster(self) -> tiny_skia::BlendMode {
        match self {
            Self::Normal => tiny_skia::BlendMode::SourceOver,
            Self::Multiply => tiny_skia::BlendMode::Multiply,
            Self::Screen => tiny_skia::BlendMode::Screen,
            Self::Overlay => tiny_skia::BlendMode::Overlay,
            Self::Darken => tiny_skia::BlendMode::Darken,
            Self::Lighten => tiny_skia::BlendMode::Lighten,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub id: u64,
    pub shape: Shape,
    pub color: [u8; 4],
    pub stroke_width: f32,
    pub fill: Option<[u8; 4]>,
    /// Clockwise rotation around the unrotated geometry's center.
    pub rotation_degrees: f32,
    /// Overrides the geometry center when authored bounds exceed the painted path.
    pub rotation_origin: Option<Point>,
    pub blend_mode: BlendMode,
}

#[derive(Clone, Debug)]
pub struct Document {
    pub source: Arc<RgbaImage>,
    pub crop: Option<PixelRect>,
    pub layers: Vec<Layer>,
}

fn rotate(point: Point, center: Point, degrees: f32) -> Point {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Point {
        x: center.x + (point.x - center.x) * cos - (point.y - center.y) * sin,
        y: center.y + (point.x - center.x) * sin + (point.y - center.y) * cos,
    }
}

fn segment_distance(point: Point, start: Point, end: Point) -> f32 {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let length_squared = dx * dx + dy * dy;
    let t = if length_squared == 0.0 {
        0.0
    } else {
        (((point.x - start.x) * dx + (point.y - start.y) * dy) / length_squared).clamp(0.0, 1.0)
    };
    (point.x - start.x - t * dx).hypot(point.y - start.y - t * dy)
}

fn tapered_arrow_stroke(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Butt,
        line_join: LineJoin::Miter,
        miter_limit: 2.4,
        ..Stroke::default()
    }
}

fn tapered_arrow_outline(points: &[Point], width: f32) -> Option<Path> {
    if width <= 0.0 {
        return None;
    }
    let first = points.first()?;
    let mut builder = PathBuilder::new();
    builder.move_to(first.x, first.y);
    for point in &points[1..] {
        builder.line_to(point.x, point.y);
    }
    builder.close();
    builder.finish()?.stroke(&tapered_arrow_stroke(width), 1.0)
}

fn path_contains(path: &Path, point: Point) -> bool {
    let mut winding = 0;
    let mut previous = Point::default();
    let mut segments = path.segments();
    segments.set_auto_close(true);
    for segment in segments {
        match segment {
            PathSegment::MoveTo(to) => previous = Point { x: to.x, y: to.y },
            PathSegment::LineTo(to) => {
                let to = Point { x: to.x, y: to.y };
                let side = (to.x - previous.x) * (point.y - previous.y)
                    - (point.x - previous.x) * (to.y - previous.y);
                if previous.y <= point.y && to.y > point.y && side > 0.0 {
                    winding += 1;
                }
                if previous.y > point.y && to.y <= point.y && side < 0.0 {
                    winding -= 1;
                }
                previous = to;
            }
            PathSegment::Close => {}
            PathSegment::QuadTo(..) | PathSegment::CubicTo(..) => {
                debug_assert!(false, "polygon stroke unexpectedly produced a curve");
                return false;
            }
        }
    }
    winding != 0
}

fn polygon_contains(points: &[Point], point: Point) -> bool {
    let mut winding = 0;
    for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
        let side = (b.x - a.x) * (point.y - a.y) - (point.x - a.x) * (b.y - a.y);
        if a.y <= point.y && b.y > point.y && side > 0.0 {
            winding += 1;
        }
        if a.y > point.y && b.y <= point.y && side < 0.0 {
            winding -= 1;
        }
    }
    winding != 0
}

fn arrow_head(start: Point, end: Point, stroke: f32) -> [Point; 2] {
    let length = (end.x - start.x).hypot(end.y - start.y);
    if length == 0.0 {
        return [end, end];
    }
    let size = (stroke * 4.0).max(10.0).min(length * 0.4);
    let (dx, dy) = (
        (end.x - start.x) / length * size,
        (end.y - start.y) / length * size,
    );
    [
        Point {
            x: end.x - dx - dy * 0.5,
            y: end.y - dy + dx * 0.5,
        },
        Point {
            x: end.x - dx + dy * 0.5,
            y: end.y - dy - dx * 0.5,
        },
    ]
}

fn text_layout(
    origin: Point,
    text: &str,
    size: f32,
    bytes: &[u8],
) -> Result<(fontdue::Font, Layout), String> {
    let font = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default())
        .map_err(str::to_owned)?;
    let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
    layout.reset(&LayoutSettings {
        x: origin.x,
        y: origin.y,
        ..LayoutSettings::default()
    });
    layout.append(&[&font], &TextStyle::new(text, size, 0));
    Ok((font, layout))
}

impl Layer {
    fn validate(&self) -> Result<(), String> {
        let point_ok = |p: &Point| p.x.is_finite() && p.y.is_finite();
        let valid_shape = match &self.shape {
            Shape::Freehand(points) | Shape::SmoothPath(points) => points.iter().all(point_ok),
            Shape::ControlledPath(points) => points.len() >= 2 && points.iter().all(point_ok),
            Shape::Polygon(points) | Shape::TaperedArrow(points) => {
                points.len() >= 3 && points.iter().all(point_ok)
            }
            Shape::Line { start, end } | Shape::Arrow { start, end } => {
                point_ok(start) && point_ok(end)
            }
            Shape::Rectangle {
                origin,
                width,
                height,
            }
            | Shape::RoundedRectangle {
                origin,
                width,
                height,
                ..
            }
            | Shape::Ellipse {
                origin,
                width,
                height,
            } => {
                point_ok(origin)
                    && width.is_finite()
                    && height.is_finite()
                    && *width > 0.0
                    && *height > 0.0
            }
            Shape::Text {
                origin, font_size, ..
            } => point_ok(origin) && font_size.is_finite() && *font_size > 0.0,
            Shape::Image {
                origin,
                width,
                height,
                pixels,
            } => {
                point_ok(origin)
                    && width.is_finite()
                    && height.is_finite()
                    && *width > 0.0
                    && *height > 0.0
                    && pixels.width() > 0
                    && pixels.height() > 0
            }
        };
        if !valid_shape
            || !self.rotation_degrees.is_finite()
            || self.rotation_origin.is_some_and(|point| !point_ok(&point))
            || !self.stroke_width.is_finite()
            || self.stroke_width < 0.0
            || matches!(&self.shape, Shape::RoundedRectangle { radius, .. } if !radius.is_finite() || *radius < 0.0)
        {
            return Err(format!("Layer {} has invalid geometry", self.id));
        }
        Ok(())
    }

    fn geometry_bounds(&self) -> Result<Option<Bounds>, String> {
        self.validate()?;
        Ok(match &self.shape {
            Shape::Freehand(points) | Shape::Polygon(points) | Shape::TaperedArrow(points) => {
                Bounds::from_points(points.iter().copied())
            }
            Shape::SmoothPath(points) => Bounds::from_points(path_samples(points, false)),
            Shape::ControlledPath(points) => Bounds::from_points(path_samples(points, true)),
            Shape::Line { start, end } => Bounds::from_points([*start, *end]),
            Shape::Arrow { start, end } => {
                let [a, b] = arrow_head(*start, *end, self.stroke_width);
                Bounds::from_points([*start, *end, a, b])
            }
            Shape::Rectangle {
                origin,
                width,
                height,
            }
            | Shape::RoundedRectangle {
                origin,
                width,
                height,
                ..
            }
            | Shape::Ellipse {
                origin,
                width,
                height,
            }
            | Shape::Image {
                origin,
                width,
                height,
                ..
            } => Some(Bounds {
                x: origin.x,
                y: origin.y,
                width: *width,
                height: *height,
            }),
            Shape::Text {
                origin,
                text,
                font_size,
                font_data,
            } => {
                let (_, layout) = text_layout(*origin, text, *font_size, font_data)?;
                Bounds::from_points(
                    layout
                        .glyphs()
                        .iter()
                        .filter(|g| g.width > 0 && g.height > 0)
                        .flat_map(|g| {
                            [
                                Point { x: g.x, y: g.y },
                                Point {
                                    x: g.x + g.width as f32,
                                    y: g.y + g.height as f32,
                                },
                            ]
                        }),
                )
            }
        })
    }

    fn painted_bounds(&self, padding: f32) -> Option<Bounds> {
        let geometry_bounds = self.geometry_bounds().ok()??;
        let center = self
            .rotation_origin
            .unwrap_or_else(|| geometry_bounds.center());
        let mut painted_bounds = geometry_bounds;
        if let Shape::TaperedArrow(points) = &self.shape {
            if let Some(outline) = tapered_arrow_outline(points, self.stroke_width) {
                let bounds = outline.bounds();
                painted_bounds = Bounds {
                    x: bounds.x(),
                    y: bounds.y(),
                    width: bounds.width(),
                    height: bounds.height(),
                };
            }
        } else if !matches!(self.shape, Shape::Text { .. } | Shape::Image { .. }) {
            painted_bounds.x -= self.stroke_width / 2.0;
            painted_bounds.y -= self.stroke_width / 2.0;
            painted_bounds.width += self.stroke_width;
            painted_bounds.height += self.stroke_width;
        }
        painted_bounds.x -= padding;
        painted_bounds.y -= padding;
        painted_bounds.width += padding * 2.0;
        painted_bounds.height += padding * 2.0;
        Bounds::from_points(
            painted_bounds
                .corners()
                .map(|p| rotate(p, center, self.rotation_degrees)),
        )
    }

    /// Axis-aligned bounds after rotation, including the stroke. Empty or invalid
    /// geometry (including an invalid font) has no bounds.
    pub fn bounds(&self) -> Option<Bounds> {
        self.painted_bounds(0.0)
    }

    /// Conservative axis-aligned painted bounds for this layer and shadow.
    ///
    /// The existing geometric hit policy remains unchanged; callers that trim
    /// or clip rendered output can opt into these broader painted bounds.
    pub fn bounds_with_shadow(&self, shadow: DropShadow) -> Option<Bounds> {
        self.painted_bounds(shadow.painted_bounds_padding())
    }

    /// Hit testing uses source pixels. Unfilled shapes select their outline,
    /// not their empty interior; text and images select their bounding rectangle.
    pub fn hit_test(&self, point: Point, tolerance: f32) -> bool {
        if !point.x.is_finite() || !point.y.is_finite() || !tolerance.is_finite() || tolerance < 0.0
        {
            return false;
        }
        let sampled_path = match &self.shape {
            Shape::SmoothPath(points) => {
                if self.validate().is_err() {
                    return false;
                }
                Some(path_samples(points, false))
            }
            Shape::ControlledPath(points) => {
                if self.validate().is_err() {
                    return false;
                }
                Some(path_samples(points, true))
            }
            _ => None,
        };
        let Some(bounds) = (if let Some(samples) = sampled_path.as_deref() {
            Bounds::from_points(samples.iter().copied())
        } else {
            let Ok(bounds) = self.geometry_bounds() else {
                return false;
            };
            bounds
        }) else {
            return false;
        };
        let point = rotate(
            point,
            self.rotation_origin.unwrap_or_else(|| bounds.center()),
            -self.rotation_degrees,
        );
        let hit_radius = self.stroke_width / 2.0 + tolerance;
        let near = |a, b| segment_distance(point, a, b) <= hit_radius;
        match &self.shape {
            Shape::Freehand(points) => {
                points.windows(2).any(|p| near(p[0], p[1]))
                    || (points.len() == 1 && near(points[0], points[0]))
            }
            Shape::SmoothPath(_) => {
                let samples = sampled_path.as_deref().unwrap_or(&[]);
                samples.windows(2).any(|points| near(points[0], points[1]))
                    || (samples.len() == 1 && near(samples[0], samples[0]))
            }
            Shape::ControlledPath(_) => sampled_path
                .as_deref()
                .unwrap_or(&[])
                .windows(2)
                .any(|points| near(points[0], points[1])),
            Shape::Polygon(points) => {
                let mut winding = 0;
                for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
                    if near(a, b) {
                        return true;
                    }
                    let side = (b.x - a.x) * (point.y - a.y) - (point.x - a.x) * (b.y - a.y);
                    if a.y <= point.y && b.y > point.y && side > 0.0 {
                        winding += 1;
                    }
                    if a.y > point.y && b.y <= point.y && side < 0.0 {
                        winding -= 1;
                    }
                }
                self.fill.is_some() && winding != 0
            }
            Shape::TaperedArrow(points) => {
                let outline_hit =
                    tapered_arrow_outline(points, self.stroke_width + tolerance * 2.0)
                        .is_some_and(|outline| path_contains(&outline, point));
                outline_hit || (self.fill.is_some() && polygon_contains(points, point))
            }
            Shape::Line { start, end } => near(*start, *end),
            Shape::Arrow { start, end } => {
                let [a, b] = arrow_head(*start, *end, self.stroke_width);
                near(*start, *end) || near(a, *end) || near(b, *end)
            }
            Shape::Rectangle { .. } => {
                let [a, b, c, d] = bounds.corners();
                (self.fill.is_some()
                    && point.x >= a.x
                    && point.x <= c.x
                    && point.y >= a.y
                    && point.y <= c.y)
                    || near(a, b)
                    || near(b, c)
                    || near(c, d)
                    || near(d, a)
            }
            Shape::RoundedRectangle { radius, .. } => {
                let outer = Bounds {
                    x: bounds.x - hit_radius,
                    y: bounds.y - hit_radius,
                    width: bounds.width + hit_radius * 2.0,
                    height: bounds.height + hit_radius * 2.0,
                };
                let inside_outer = rounded_rectangle_contains(point, outer, *radius + hit_radius);
                let inner_width = bounds.width - hit_radius * 2.0;
                let inner_height = bounds.height - hit_radius * 2.0;
                let inside_inner = inner_width > 0.0
                    && inner_height > 0.0
                    && rounded_rectangle_contains(
                        point,
                        Bounds {
                            x: bounds.x + hit_radius,
                            y: bounds.y + hit_radius,
                            width: inner_width,
                            height: inner_height,
                        },
                        (*radius - hit_radius).max(0.0),
                    );
                inside_outer && (self.fill.is_some() || !inside_inner)
            }
            Shape::Ellipse { .. } => {
                let center = bounds.center();
                let (x, y) = (point.x - center.x, point.y - center.y);
                let (rx, ry) = (bounds.width / 2.0, bounds.height / 2.0);
                let outer =
                    (x / (rx + hit_radius)).powi(2) + (y / (ry + hit_radius)).powi(2) <= 1.0;
                outer
                    && (self.fill.is_some()
                        || rx <= hit_radius
                        || ry <= hit_radius
                        || (x / (rx - hit_radius)).powi(2) + (y / (ry - hit_radius)).powi(2) >= 1.0)
            }
            Shape::Text { .. } | Shape::Image { .. } => {
                point.x >= bounds.x - tolerance
                    && point.x <= bounds.x + bounds.width + tolerance
                    && point.y >= bounds.y - tolerance
                    && point.y <= bounds.y + bounds.height + tolerance
            }
        }
    }
}

fn rounded_rectangle_contains(point: Point, bounds: Bounds, radius: f32) -> bool {
    if point.x < bounds.x
        || point.x > bounds.x + bounds.width
        || point.y < bounds.y
        || point.y > bounds.y + bounds.height
    {
        return false;
    }
    let radius = radius.min(bounds.width / 2.0).min(bounds.height / 2.0);
    if radius == 0.0 {
        return true;
    }
    let center_x = point
        .x
        .clamp(bounds.x + radius, bounds.x + bounds.width - radius);
    let center_y = point
        .y
        .clamp(bounds.y + radius, bounds.y + bounds.height - radius);
    (point.x - center_x).hypot(point.y - center_y) <= radius
}

fn quadratic_point(from: Point, control: Point, to: Point, t: f32) -> Point {
    let inverse = 1.0 - t;
    Point {
        x: inverse * inverse * from.x + 2.0 * inverse * t * control.x + t * t * to.x,
        y: inverse * inverse * from.y + 2.0 * inverse * t * control.y + t * t * to.y,
    }
}

/// Sample the centerline painted by [`Shape::SmoothPath`]. Native previews use
/// this boundary so transient freehand strokes do not duplicate smoothing math.
#[must_use]
pub fn smooth_path_samples(points: &[Point]) -> Vec<Point> {
    path_samples(points, false)
}

fn path_samples(points: &[Point], controlled_end: bool) -> Vec<Point> {
    const STEPS: usize = 24;
    if points.len() < 2 {
        return points.to_vec();
    }
    if points.len() == 2 {
        return points.to_vec();
    }
    let last_control = if controlled_end {
        points.len() - 2
    } else {
        points.len() - 1
    };
    let segments = last_control.saturating_sub(1);
    let extra = if controlled_end { STEPS } else { 1 };
    let mut samples = Vec::with_capacity(1 + segments * STEPS + extra);
    samples.push(points[0]);
    for index in 1..last_control {
        let from = *samples.last().expect("path starts with one sample");
        let to = Point {
            x: (points[index].x + points[index + 1].x) / 2.0,
            y: (points[index].y + points[index + 1].y) / 2.0,
        };
        samples.extend(
            (1..=STEPS)
                .map(|step| quadratic_point(from, points[index], to, step as f32 / STEPS as f32)),
        );
    }
    if controlled_end {
        let from = *samples.last().expect("path starts with one sample");
        let control = points[points.len() - 2];
        let to = points[points.len() - 1];
        samples.extend(
            (1..=STEPS).map(|step| quadratic_point(from, control, to, step as f32 / STEPS as f32)),
        );
    } else {
        samples.push(points[points.len() - 1]);
    }
    samples
}

fn paint(color: [u8; 4], blend_mode: BlendMode) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint.anti_alias = true;
    paint.blend_mode = blend_mode.raster();
    paint
}

fn push_rounded_rectangle(path: &mut PathBuilder, rect: tiny_skia::Rect, radius: f32) {
    // Cubic quarter-circle approximation; error stays below 0.003 px at the
    // shipping editor's maximum 12 px corner radius.
    const KAPPA: f32 = 0.552_284_8;
    let radius = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let offset = radius * KAPPA;
    let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    path.move_to(left + radius, top);
    path.line_to(right - radius, top);
    path.cubic_to(
        right - radius + offset,
        top,
        right,
        top + radius - offset,
        right,
        top + radius,
    );
    path.line_to(right, bottom - radius);
    path.cubic_to(
        right,
        bottom - radius + offset,
        right - radius + offset,
        bottom,
        right - radius,
        bottom,
    );
    path.line_to(left + radius, bottom);
    path.cubic_to(
        left + radius - offset,
        bottom,
        left,
        bottom - radius + offset,
        left,
        bottom - radius,
    );
    path.line_to(left, top + radius);
    path.cubic_to(
        left,
        top + radius - offset,
        left + radius - offset,
        top,
        left + radius,
        top,
    );
    path.close();
}

#[derive(Clone, Copy)]
enum ShadowPaint<'a> {
    Fill(&'a Path),
    Bitmap(tiny_skia::PixmapRef<'a>),
}

fn expanded(bounds: Bounds, amount: f32) -> Bounds {
    Bounds {
        x: bounds.x - amount,
        y: bounds.y - amount,
        width: bounds.width + amount * 2.0,
        height: bounds.height + amount * 2.0,
    }
}

fn intersection(a: Bounds, b: Bounds) -> Option<Bounds> {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    (right > left && bottom > top).then_some(Bounds {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

#[inline]
fn blend_premultiplied_src_over(
    dst: tiny_skia::PremultipliedColorU8,
    src: tiny_skia::PremultipliedColorU8,
) -> tiny_skia::PremultipliedColorU8 {
    let sa = src.alpha();
    if sa == 255 || dst.alpha() == 0 {
        return src;
    }
    let inv_a = u16::from(255 - sa);
    let mul_div255 = |c: u8| -> u8 {
        let prod = u16::from(c) * inv_a + 128;
        ((prod + (prod >> 8)) >> 8) as u8
    };
    let r = src.red().saturating_add(mul_div255(dst.red()));
    let g = src.green().saturating_add(mul_div255(dst.green()));
    let b = src.blue().saturating_add(mul_div255(dst.blue()));
    let a = sa.saturating_add(mul_div255(dst.alpha()));
    tiny_skia::PremultipliedColorU8::from_rgba(r.min(a), g.min(a), b.min(a), a).unwrap_or(src)
}

/// `image::imageops::fast_blur` on one 8-bit channel, byte for byte: the same
/// three clamp-to-edge box passes, using exact 24-bit fixed-point division,
/// zero-row skipping, L1-tiled `u16` vertical accumulators, and scoped thread
/// bands on large shadow rasters.
#[cfg(test)]
fn fast_blur_gray(input: &[u8], width: usize, sigma: f32) -> Vec<u8> {
    if width == 0 || input.is_empty() {
        return input.to_vec();
    }
    let mut buf = input.to_vec();
    fast_blur_gray_in_place(&mut buf, width, sigma);
    buf
}

fn fast_blur_gray_in_place(buf: &mut [u8], width: usize, sigma: f32) {
    if width == 0 || buf.is_empty() {
        return;
    }
    let height = buf.len() / width;
    let boxes = fast_blur_radii(sigma);
    let mut transient = vec![0_u8; width * height];
    let mut row_nonzero = vec![false; height];
    static CPUS: LazyLock<usize> =
        LazyLock::new(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(8)));
    let workers = *CPUS;
    let parallel = width * height >= 131_072 && workers > 1;
    for radius in boxes {
        if parallel && height >= 64 {
            let h_workers = workers.min(height / 32).max(1);
            let h_rows_per = height.div_ceil(h_workers);
            std::thread::scope(|scope| {
                let mut iter = buf
                    .chunks(h_rows_per * width)
                    .zip(transient.chunks_mut(h_rows_per * width))
                    .zip(row_nonzero.chunks_mut(h_rows_per));
                let first = iter.next();
                for ((si, di), nz) in iter {
                    scope.spawn(move || shadow_blur_h_band(si, di, nz, width, radius));
                }
                if let Some(((si, di), nz)) = first {
                    shadow_blur_h_band(si, di, nz, width, radius);
                }
            });
            let v_workers = workers.min(height / 64).max(1);
            let v_rows_per = height.div_ceil(v_workers);
            let transient_ref = &transient;
            let row_nonzero_ref = &row_nonzero;
            std::thread::scope(|scope| {
                let mut iter = buf.chunks_mut(v_rows_per * width).enumerate();
                let first = iter.next();
                for (band_idx, dst_band) in iter {
                    let y0 = band_idx * v_rows_per;
                    let band_h = dst_band.len() / width;
                    scope.spawn(move || {
                        shadow_blur_v_row_band(
                            transient_ref,
                            row_nonzero_ref,
                            dst_band,
                            width,
                            height,
                            y0,
                            band_h,
                            radius,
                        );
                    });
                }
                if let Some((band_idx, dst_band)) = first {
                    let y0 = band_idx * v_rows_per;
                    let band_h = dst_band.len() / width;
                    shadow_blur_v_row_band(
                        transient_ref,
                        row_nonzero_ref,
                        dst_band,
                        width,
                        height,
                        y0,
                        band_h,
                        radius,
                    );
                }
            });
        } else {
            shadow_blur_h_band(buf, &mut transient, &mut row_nonzero, width, radius);
            shadow_blur_v_row_band(
                &transient,
                &row_nonzero,
                buf,
                width,
                height,
                0,
                height,
                radius,
            );
        }
    }
}

/// `image`'s `boxes_for_gauss(sigma, 3)`: the radius of each box pass.
fn fast_blur_radii(sigma: f32) -> [usize; 3] {
    let w_ideal = f32::sqrt((12.0 * sigma.powi(2) / 3.0) + 1.0);
    let mut w_l = w_ideal.floor();
    if w_l % 2.0 == 0.0 {
        w_l -= 1.0;
    }
    let w_u = w_l + 2.0;
    let m_ideal = 0.25 * 3.0 * (w_l + 3.0) - 3.0 * sigma.powi(2) * (w_l + 1.0).recip();
    let m = f32::round(m_ideal) as usize;
    std::array::from_fn(|i| {
        let radius = (if i < m { w_l } else { w_u } as usize).saturating_sub(1) / 2;
        radius | 1
    })
}

#[inline]
fn shadow_div_round_params(kernel_size: usize) -> (u32, u32) {
    let k = kernel_size as u64;
    let mult = ((1_u64 << 24) + k / 2) / k;
    (mult as u32, 1_u32 << 23)
}

#[inline]
fn shadow_div_round_u8(sum: u32, mult: u32, half: u32) -> u8 {
    ((sum * mult + half) >> 24) as u8
}

#[inline]
fn zero_alpha_row(row: &[u8]) -> bool {
    let (chunks, tail) = row.as_chunks::<8>();
    for chunk in chunks {
        if u64::from_ne_bytes(*chunk) != 0 {
            return false;
        }
    }
    tail.iter().all(|&b| b == 0)
}

fn shadow_blur_h_band(
    src: &[u8],
    dst: &mut [u8],
    row_nonzero: &mut [bool],
    width: usize,
    radius: usize,
) {
    let kernel_size = radius * 2 + 1;
    let (mult, half) = shadow_div_round_params(kernel_size);
    let width_bound = width - 1;
    let edge_count = (radius + 1) as u32;

    let mut prev_src_row: Option<&[u8]> = None;
    let mut prev_nz = false;
    for (row_idx, nz) in row_nonzero.iter_mut().enumerate().take(src.len() / width) {
        let row_start = row_idx * width;
        let src_row = &src[row_start..row_start + width];
        if let Some(prev) = prev_src_row
            && src_row == prev
        {
            dst.copy_within(row_start - width..row_start, row_start);
            *nz = prev_nz;
            continue;
        }
        prev_src_row = Some(src_row);
        let dst_row = &mut dst[row_start..row_start + width];
        if zero_alpha_row(src_row) {
            dst_row.fill(0);
            *nz = false;
            prev_nz = false;
            continue;
        }
        *nz = true;
        prev_nz = true;
        let mut acc = u32::from(src_row[0]) * edge_count;
        for x in 1..=radius {
            acc += u32::from(src_row[x.min(width_bound)]);
        }

        let lead = radius.min(width);
        for (x, out) in dst_row[..lead].iter_mut().enumerate() {
            *out = shadow_div_round_u8(acc, mult, half);
            let next = (x + radius + 1).min(width_bound);
            let prev = x.saturating_sub(radius);
            acc = acc + u32::from(src_row[next]) - u32::from(src_row[prev]);
        }

        let mid_end = width_bound.saturating_sub(radius + 1);
        let mut x = lead;
        if radius * 2 + 1 < width && mid_end > radius {
            let prev_slice = &src_row[..mid_end - radius];
            let next_slice = &src_row[radius * 2 + 1..radius * 2 + 1 + (mid_end - radius)];
            let dst_slice = &mut dst_row[radius..mid_end];
            for ((out, &prev), &next) in dst_slice.iter_mut().zip(prev_slice).zip(next_slice) {
                *out = shadow_div_round_u8(acc, mult, half);
                acc = acc + u32::from(next) - u32::from(prev);
            }
            x = mid_end;
        }

        for (offset, out) in dst_row[x..width].iter_mut().enumerate() {
            let xi = x + offset;
            *out = shadow_div_round_u8(acc, mult, half);
            let next = (xi + radius + 1).min(width_bound);
            let prev = xi.saturating_sub(radius);
            acc = acc + u32::from(src_row[next]) - u32::from(src_row[prev]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn shadow_blur_v_row_band(
    src: &[u8],
    row_nonzero: &[bool],
    dst_band: &mut [u8],
    width: usize,
    height: usize,
    y0: usize,
    band_h: usize,
    radius: usize,
) {
    if band_h == 0 {
        return;
    }
    let height_bound = height - 1;
    let src_min_y = y0.saturating_sub(radius);
    let src_max_y = (y0 + band_h - 1 + radius).min(height_bound);
    let Some(first_rel) = row_nonzero[src_min_y..=src_max_y].iter().position(|&nz| nz) else {
        dst_band.fill(0);
        return;
    };
    let last_rel = row_nonzero[src_min_y..=src_max_y]
        .iter()
        .rposition(|&nz| nz)
        .unwrap_or(first_rel);
    let first_nz = src_min_y + first_rel;
    let last_nz = src_min_y + last_rel;
    let active_y0 = first_nz.saturating_sub(radius).max(y0);
    let active_y1 = (last_nz + radius).min(y0 + band_h - 1);
    let local_start = active_y0 - y0;
    let local_end = active_y1 - y0 + 1;
    if local_start > 0 {
        dst_band[..local_start * width].fill(0);
    }
    if local_end < band_h {
        dst_band[local_end * width..].fill(0);
    }
    let active_h = local_end - local_start;
    let active_dst = &mut dst_band[local_start * width..local_end * width];

    let kernel_size = radius * 2 + 1;
    let (mult, half) = shadow_div_round_params(kernel_size);
    const TILE: usize = 256;

    // Pre-fold repeated clamped edge rows (`sy == 0` / `sy == height_bound`)
    // and skip known-zero rows during the initial window accumulation.
    let mut init_rows: Vec<(usize, u32)> = Vec::new();
    let mut dy = 0;
    while dy < kernel_size {
        let sy = (active_y0 + dy).saturating_sub(radius).min(height_bound);
        let mut count = 1_u32;
        while dy + 1 < kernel_size
            && (active_y0 + dy + 1)
                .saturating_sub(radius)
                .min(height_bound)
                == sy
        {
            dy += 1;
            count += 1;
        }
        if row_nonzero[sy] {
            init_rows.push((sy, count));
        }
        dy += 1;
    }

    if kernel_size <= 257 {
        // Max sum is 257 * 255 = 65,535 <= u16::MAX, so u16 accumulators
        // keep 16 lanes per AVX2 register and fit inside 512 bytes of L1.
        let mut acc = [0_u16; TILE];
        let mut x0 = 0;
        while x0 < width {
            let len = (width - x0).min(TILE);
            let acc_slice = &mut acc[..len];
            acc_slice.fill(0);
            let mut tile_nonzero = false;
            for &(sy, count) in &init_rows {
                let row = &src[sy * width + x0..][..len];
                if zero_alpha_row(row) {
                    continue;
                }
                tile_nonzero = true;
                if count == 1 {
                    for (a, &v) in acc_slice.iter_mut().zip(row) {
                        *a += u16::from(v);
                    }
                } else {
                    let mult_c = count as u16;
                    for (a, &v) in acc_slice.iter_mut().zip(row) {
                        *a += u16::from(v) * mult_c;
                    }
                }
            }
            let mut row_unchanged = false;
            for local_y in 0..active_h {
                let y = active_y0 + local_y;
                if row_unchanged {
                    let prev_off = (local_y - 1) * width + x0;
                    let cur_off = local_y * width + x0;
                    active_dst.copy_within(prev_off..prev_off + len, cur_off);
                } else {
                    let dst_row = &mut active_dst[local_y * width + x0..][..len];
                    if tile_nonzero {
                        for (out, &sum) in dst_row.iter_mut().zip(acc_slice.iter()) {
                            *out = shadow_div_round_u8(u32::from(sum), mult, half);
                        }
                    } else {
                        dst_row.fill(0);
                    }
                }
                if local_y + 1 < active_h {
                    let next_y = (y + radius + 1).min(height_bound);
                    let prev_y = y.saturating_sub(radius);
                    let next_nz = row_nonzero[next_y];
                    let prev_nz = row_nonzero[prev_y];
                    match (next_nz, prev_nz) {
                        (false, false) => {
                            row_unchanged = true;
                        }
                        (true, false) => {
                            let next_row = &src[next_y * width + x0..][..len];
                            if zero_alpha_row(next_row) {
                                row_unchanged = true;
                            } else {
                                tile_nonzero = true;
                                row_unchanged = false;
                                for (a, &n) in acc_slice.iter_mut().zip(next_row) {
                                    *a += u16::from(n);
                                }
                            }
                        }
                        (false, true) => {
                            if !tile_nonzero {
                                row_unchanged = true;
                            } else {
                                let prev_row = &src[prev_y * width + x0..][..len];
                                if zero_alpha_row(prev_row) {
                                    row_unchanged = true;
                                } else {
                                    let mut any = 0_u16;
                                    for (a, &p) in acc_slice.iter_mut().zip(prev_row) {
                                        *a -= u16::from(p);
                                        any |= *a;
                                    }
                                    tile_nonzero = any != 0;
                                    row_unchanged = false;
                                }
                            }
                        }
                        (true, true) => {
                            let next_row = &src[next_y * width + x0..][..len];
                            let prev_row = &src[prev_y * width + x0..][..len];
                            if next_y == prev_y
                                || next_row == prev_row
                                || (!tile_nonzero && zero_alpha_row(next_row))
                            {
                                row_unchanged = true;
                            } else {
                                let mut any = 0_u16;
                                for ((a, &n), &p) in
                                    acc_slice.iter_mut().zip(next_row).zip(prev_row)
                                {
                                    *a = *a + u16::from(n) - u16::from(p);
                                    any |= *a;
                                }
                                tile_nonzero = any != 0;
                                row_unchanged = false;
                            }
                        }
                    }
                }
            }
            x0 += len;
        }
    } else {
        let mut acc = [0_u32; TILE];
        let mut x0 = 0;
        while x0 < width {
            let len = (width - x0).min(TILE);
            let acc_slice = &mut acc[..len];
            acc_slice.fill(0);
            let mut tile_nonzero = false;
            for &(sy, count) in &init_rows {
                let row = &src[sy * width + x0..][..len];
                if zero_alpha_row(row) {
                    continue;
                }
                tile_nonzero = true;
                if count == 1 {
                    for (a, &v) in acc_slice.iter_mut().zip(row) {
                        *a += u32::from(v);
                    }
                } else {
                    for (a, &v) in acc_slice.iter_mut().zip(row) {
                        *a += u32::from(v) * count;
                    }
                }
            }
            let mut row_unchanged = false;
            for local_y in 0..active_h {
                let y = active_y0 + local_y;
                if row_unchanged {
                    let prev_off = (local_y - 1) * width + x0;
                    let cur_off = local_y * width + x0;
                    active_dst.copy_within(prev_off..prev_off + len, cur_off);
                } else {
                    let dst_row = &mut active_dst[local_y * width + x0..][..len];
                    if tile_nonzero {
                        for (out, &sum) in dst_row.iter_mut().zip(acc_slice.iter()) {
                            *out = shadow_div_round_u8(sum, mult, half);
                        }
                    } else {
                        dst_row.fill(0);
                    }
                }
                if local_y + 1 < active_h {
                    let next_y = (y + radius + 1).min(height_bound);
                    let prev_y = y.saturating_sub(radius);
                    let next_nz = row_nonzero[next_y];
                    let prev_nz = row_nonzero[prev_y];
                    match (next_nz, prev_nz) {
                        (false, false) => {
                            row_unchanged = true;
                        }
                        (true, false) => {
                            let next_row = &src[next_y * width + x0..][..len];
                            if zero_alpha_row(next_row) {
                                row_unchanged = true;
                            } else {
                                tile_nonzero = true;
                                row_unchanged = false;
                                for (a, &n) in acc_slice.iter_mut().zip(next_row) {
                                    *a += u32::from(n);
                                }
                            }
                        }
                        (false, true) => {
                            if !tile_nonzero {
                                row_unchanged = true;
                            } else {
                                let prev_row = &src[prev_y * width + x0..][..len];
                                if zero_alpha_row(prev_row) {
                                    row_unchanged = true;
                                } else {
                                    let mut any = 0_u32;
                                    for (a, &p) in acc_slice.iter_mut().zip(prev_row) {
                                        *a -= u32::from(p);
                                        any |= *a;
                                    }
                                    tile_nonzero = any != 0;
                                    row_unchanged = false;
                                }
                            }
                        }
                        (true, true) => {
                            let next_row = &src[next_y * width + x0..][..len];
                            let prev_row = &src[prev_y * width + x0..][..len];
                            if next_y == prev_y
                                || next_row == prev_row
                                || (!tile_nonzero && zero_alpha_row(next_row))
                            {
                                row_unchanged = true;
                            } else {
                                let mut any = 0_u32;
                                for ((a, &n), &p) in
                                    acc_slice.iter_mut().zip(next_row).zip(prev_row)
                                {
                                    *a = *a + u32::from(n) - u32::from(p);
                                    any |= *a;
                                }
                                tile_nonzero = any != 0;
                                row_unchanged = false;
                            }
                        }
                    }
                }
            }
            x0 += len;
        }
    }
}

fn draw_shadow(
    canvas: &mut Pixmap,
    layer: &Layer,
    source_bounds: Bounds,
    transform: Transform,
    operation: ShadowPaint<'_>,
    source_alpha: u8,
    shadow: DropShadow,
) -> Result<(), String> {
    if source_alpha == 0 || !shadow.is_visible() {
        return Ok(());
    }
    shadow.validate(layer.id)?;
    // Chromium interprets Canvas shadowBlur as a Gaussian with sigma blur / 2.
    // Twice the authored blur exceeds the finite three-sigma support used here,
    // and matches the shipping editor's conservative painted-bounds policy.
    let support = (shadow.blur * 2.0).ceil().max(1.0);
    let canvas_in_source_space = Bounds {
        x: -shadow.offset_x,
        y: -shadow.offset_y,
        width: canvas.width() as f32,
        height: canvas.height() as f32,
    };
    let Some(target) = intersection(expanded(source_bounds, support), canvas_in_source_space)
    else {
        return Ok(());
    };
    // Only raster source pixels that can influence the clipped output, and only
    // extend outside `target` where non-zero source pixels can exist (with a
    // 1 px zero guard so `fast_blur`'s edge clamping replicates zero). On
    // unclipped sides, `target` already includes `support` pixels of zeroes, so
    // skipping a second `support + 1` band cuts shadow raster & blur area 2-3x.
    let domain = if shadow.blur > 0.0 {
        let nonzero = expanded(source_bounds, 2.0);
        let min_x = (target.x - 1.0).min((nonzero.x - 1.0).max(target.x - support - 1.0));
        let min_y = (target.y - 1.0).min((nonzero.y - 1.0).max(target.y - support - 1.0));
        let max_x = (target.x + target.width + 1.0)
            .max((nonzero.x + nonzero.width + 1.0).min(target.x + target.width + support + 1.0));
        let max_y = (target.y + target.height + 1.0)
            .max((nonzero.y + nonzero.height + 1.0).min(target.y + target.height + support + 1.0));
        Bounds {
            x: min_x,
            y: min_y,
            width: max_x - min_x,
            height: max_y - min_y,
        }
    } else {
        expanded(target, 1.0)
    };
    let left = domain.x.floor();
    let top = domain.y.floor();
    let width = (domain.x + domain.width).ceil() - left;
    let height = (domain.y + domain.height).ceil() - top;
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0)
        || width > u32::MAX as f32
        || height > u32::MAX as f32
    {
        return Err("Drop shadow raster is too large".into());
    }
    let (width, height) = (width as u32, height as u32);
    let local_transform = transform.post_translate(-left, -top);
    let mut coverage_vec: Option<Vec<u8>> = None;
    let mut mask_slot: Option<Mask> = None;
    match operation {
        ShadowPaint::Fill(path) => {
            let mut mask = Mask::new(width, height).ok_or("Drop shadow raster is too large")?;
            mask.fill_path(path, FillRule::Winding, true, local_transform);
            mask_slot = Some(mask);
        }
        ShadowPaint::Bitmap(source) => {
            if local_transform.sx == 1.0
                && local_transform.sy == 1.0
                && local_transform.kx == 0.0
                && local_transform.ky == 0.0
                && local_transform.tx.is_finite()
                && local_transform.ty.is_finite()
                && local_transform.tx.fract() == 0.0
                && local_transform.ty.fract() == 0.0
            {
                // Pure integer translation: extract the 1-byte alpha channel
                // directly instead of allocating a 4-byte/px Pixmap and running
                // bilinear RGBA resampling.
                let domain_w = width as usize;
                let domain_h = height as usize;
                let mut alpha = vec![0_u8; domain_w * domain_h];
                let tx = local_transform.tx as i64;
                let ty = local_transform.ty as i64;
                let src_w = i64::from(source.width());
                let src_h = i64::from(source.height());
                let dst_x0 = tx.clamp(0, i64::from(width));
                let dst_y0 = ty.clamp(0, i64::from(height));
                let dst_x1 = (tx + src_w).clamp(dst_x0, i64::from(width));
                let dst_y1 = (ty + src_h).clamp(dst_y0, i64::from(height));
                let copy_w = (dst_x1 - dst_x0) as usize;
                let copy_h = (dst_y1 - dst_y0) as usize;
                if copy_w > 0 && copy_h > 0 {
                    let src_x0 = (dst_x0 - tx) as usize;
                    let src_y0 = (dst_y0 - ty) as usize;
                    let src_stride = source.width() as usize;
                    let src_pixels = source.pixels();
                    for row in 0..copy_h {
                        let srow = &src_pixels[(src_y0 + row) * src_stride + src_x0..][..copy_w];
                        let drow = &mut alpha
                            [(dst_y0 as usize + row) * domain_w + dst_x0 as usize..][..copy_w];
                        for (dst, px) in drow.iter_mut().zip(srow) {
                            *dst = px.alpha();
                        }
                    }
                }
                coverage_vec = Some(alpha);
            } else {
                let mut raster =
                    Pixmap::new(width, height).ok_or("Drop shadow raster is too large")?;
                raster.draw_pixmap(
                    0,
                    0,
                    source,
                    &tiny_skia::PixmapPaint {
                        quality: tiny_skia::FilterQuality::Bilinear,
                        ..Default::default()
                    },
                    local_transform,
                    None,
                );
                coverage_vec = Some(
                    raster
                        .pixels()
                        .iter()
                        .map(|pixel| pixel.alpha())
                        .collect::<Vec<u8>>(),
                );
            }
        }
    }
    if source_alpha < 255 {
        let bytes = if let Some(vec) = coverage_vec.as_mut() {
            vec.as_mut_slice()
        } else {
            mask_slot.as_mut().expect("mask present").data_mut()
        };
        let scale = u32::from(source_alpha);
        for coverage in bytes {
            let t = u32::from(*coverage) * scale + 128;
            *coverage = ((t + (t >> 8)) >> 8) as u8;
        }
    }
    if shadow.blur > 0.0 {
        let bytes = if let Some(vec) = coverage_vec.as_mut() {
            vec.as_mut_slice()
        } else {
            mask_slot.as_mut().expect("mask present").data_mut()
        };
        fast_blur_gray_in_place(bytes, width as usize, shadow.blur / 2.0);
    }
    let coverage_bytes: &[u8] = if let Some(vec) = coverage_vec.as_ref() {
        vec.as_slice()
    } else {
        mask_slot.as_ref().expect("mask present").data()
    };
    let lut: [tiny_skia::PremultipliedColorU8; 256] = std::array::from_fn(|coverage| {
        let alpha = ((coverage as u16 * u16::from(shadow.color[3]) + 127) / 255) as u8;
        tiny_skia::ColorU8::from_rgba(shadow.color[0], shadow.color[1], shadow.color[2], alpha)
            .premultiply()
    });
    let translate_x = left + shadow.offset_x;
    let translate_y = top + shadow.offset_y;
    let domain_w = width as usize;
    let domain_h = height as usize;
    if translate_x.fract() == 0.0
        && translate_y.fract() == 0.0
        && layer.blend_mode == BlendMode::Normal
    {
        let tx = translate_x as i64;
        let ty = translate_y as i64;
        let canvas_w = i64::from(canvas.width());
        let canvas_h = i64::from(canvas.height());
        let x0 = (target.x.floor() as i64 + shadow.offset_x as i64).clamp(0, canvas_w);
        let y0 = (target.y.floor() as i64 + shadow.offset_y as i64).clamp(0, canvas_h);
        let x1 =
            ((target.x + target.width).ceil() as i64 + shadow.offset_x as i64).clamp(x0, canvas_w);
        let y1 =
            ((target.y + target.height).ceil() as i64 + shadow.offset_y as i64).clamp(y0, canvas_h);
        let src_x0 = (x0 - tx).clamp(0, domain_w as i64) as usize;
        let src_y0 = (y0 - ty).clamp(0, domain_h as i64) as usize;
        let src_x1 = (x1 - tx).clamp(src_x0 as i64, domain_w as i64) as usize;
        let src_y1 = (y1 - ty).clamp(src_y0 as i64, domain_h as i64) as usize;
        let dst_x0 = (src_x0 as i64 + tx) as usize;
        let dst_y0 = (src_y0 as i64 + ty) as usize;
        let copy_w = src_x1 - src_x0;
        let copy_h = src_y1 - src_y0;
        if copy_w == 0 || copy_h == 0 {
            return Ok(());
        }
        let cw = canvas.width() as usize;
        let canvas_pixels = canvas.pixels_mut();
        let composite_rows = |dst_rows: &mut [tiny_skia::PremultipliedColorU8],
                              start_row: usize| {
            let band_h = dst_rows.len() / cw;
            for local_row in 0..band_h {
                let row = start_row + local_row;
                let src_row = &coverage_bytes[(src_y0 + row) * domain_w + src_x0..][..copy_w];
                let dst_row = &mut dst_rows[local_row * cw + dst_x0..][..copy_w];
                let (src_chunks, src_tail) = src_row.as_chunks::<8>();
                let (dst_chunks, dst_tail) = dst_row.as_chunks_mut::<8>();
                for (dst_chunk, src_chunk) in dst_chunks.iter_mut().zip(src_chunks) {
                    if u64::from_ne_bytes(*src_chunk) == 0 {
                        continue;
                    }
                    for (dst, &coverage) in dst_chunk.iter_mut().zip(src_chunk) {
                        if coverage != 0 {
                            let src = lut[usize::from(coverage)];
                            if src.alpha() != 0 {
                                *dst = blend_premultiplied_src_over(*dst, src);
                            }
                        }
                    }
                }
                for (dst, &coverage) in dst_tail.iter_mut().zip(src_tail) {
                    if coverage != 0 {
                        let src = lut[usize::from(coverage)];
                        if src.alpha() != 0 {
                            *dst = blend_premultiplied_src_over(*dst, src);
                        }
                    }
                }
            }
        };
        let target_rows = &mut canvas_pixels[dst_y0 * cw..(dst_y0 + copy_h) * cw];
        let workers = if copy_w * copy_h >= 131_072 && copy_h >= 64 {
            parallel_row_workers(copy_h)
        } else {
            1
        };
        if workers <= 1 {
            composite_rows(target_rows, 0);
        } else {
            let rows_per = copy_h.div_ceil(workers).max(1);
            std::thread::scope(|scope| {
                let mut iter = target_rows.chunks_mut(rows_per * cw).enumerate();
                let first = iter.next();
                for (band_idx, band) in iter {
                    let start_row = band_idx * rows_per;
                    scope.spawn(move || composite_rows(band, start_row));
                }
                if let Some((band_idx, band)) = first {
                    composite_rows(band, band_idx * rows_per);
                }
            });
        }
        return Ok(());
    }
    // Non-integer offset or non-Normal blend mode: slice to the clipped target
    // sub-rect (+1 px border for bilinear filtering) rather than allocating
    // the full `domain` including `support + 1` off-canvas padding.
    let sub_x0 = ((target.x.floor() - 1.0 - left).max(0.0) as usize).min(domain_w);
    let sub_y0 = ((target.y.floor() - 1.0 - top).max(0.0) as usize).min(domain_h);
    let sub_x1 =
        (((target.x + target.width).ceil() + 1.0 - left).max(0.0) as usize).clamp(sub_x0, domain_w);
    let sub_y1 =
        (((target.y + target.height).ceil() + 1.0 - top).max(0.0) as usize).clamp(sub_y0, domain_h);
    let sub_w = (sub_x1 - sub_x0) as u32;
    let sub_h = (sub_y1 - sub_y0) as u32;
    if sub_w == 0 || sub_h == 0 {
        return Ok(());
    }
    let mut pixels = Pixmap::new(sub_w, sub_h).ok_or("Drop shadow raster is too large")?;
    let sub_w_u = sub_w as usize;
    for (row, dst_row) in pixels.pixels_mut().chunks_exact_mut(sub_w_u).enumerate() {
        let src_row = &coverage_bytes[(sub_y0 + row) * domain_w + sub_x0..][..sub_w_u];
        for (pixel, &coverage) in dst_row.iter_mut().zip(src_row) {
            if coverage != 0 {
                *pixel = lut[usize::from(coverage)];
            }
        }
    }
    canvas.draw_pixmap(
        0,
        0,
        pixels.as_ref(),
        &tiny_skia::PixmapPaint {
            quality: tiny_skia::FilterQuality::Bilinear,
            blend_mode: layer.blend_mode.raster(),
            ..Default::default()
        },
        Transform::from_translate(translate_x + sub_x0 as f32, translate_y + sub_y0 as f32),
        None,
    );
    Ok(())
}

fn fill_path(
    canvas: &mut Pixmap,
    layer: &Layer,
    path: &Path,
    transform: Transform,
    color: [u8; 4],
) {
    canvas.fill_path(
        path,
        &paint(color, layer.blend_mode),
        FillRule::Winding,
        transform,
        None,
    );
}

fn stroke_path(
    canvas: &mut Pixmap,
    layer: &Layer,
    path: &Path,
    transform: Transform,
    stroke: &Stroke,
) {
    canvas.stroke_path(
        path,
        &paint(layer.color, layer.blend_mode),
        stroke,
        transform,
        None,
    );
}

/// Whether [`stroke_path`] paints exactly `fill_path` of
/// `path.stroke(stroke, 1.0)`. tiny-skia 0.11's `PixmapMut::stroke_path`
/// strokes at `PathStroker::compute_resolution_scale(&transform)` and then
/// fills with the same paint, `FillRule::Winding`, transform and no mask, except
/// for dashed strokes and for anti-aliased strokes at most 1 px wide on screen,
/// which `treat_as_hairline` draws as width-scaled hairlines instead. The
/// hairline test below repeats that private function for the editor's
/// anti-aliased paint.
fn stroke_path_fills_unit_outline(stroke: &Stroke, transform: Transform) -> bool {
    fn fast_len(point: tiny_skia::Point) -> f32 {
        let mut x = point.x.abs();
        let mut y = point.y.abs();
        if x < y {
            std::mem::swap(&mut x, &mut y);
        }
        x + y * 0.5
    }
    if stroke.dash.is_some()
        || stroke.width <= 0.0
        || tiny_skia::PathStroker::compute_resolution_scale(&transform) != 1.0
    {
        return false;
    }
    let mut linear = transform;
    linear.tx = 0.0;
    linear.ty = 0.0;
    let mut points = [
        tiny_skia::Point::from_xy(stroke.width, 0.0),
        tiny_skia::Point::from_xy(0.0, stroke.width),
    ];
    linear.map_points(&mut points);
    !(fast_len(points[0]) <= 1.0 && fast_len(points[1]) <= 1.0)
}

/// Whether every premultiplied RGBA pixel in `row` is fully transparent
/// (`[0, 0, 0, 0]`).
fn transparent_row(row: &[u8]) -> bool {
    let (blocks, tail) = row.as_chunks::<32>();
    for block in blocks {
        let w0 = u64::from_ne_bytes(block[0..8].try_into().unwrap());
        let w1 = u64::from_ne_bytes(block[8..16].try_into().unwrap());
        let w2 = u64::from_ne_bytes(block[16..24].try_into().unwrap());
        let w3 = u64::from_ne_bytes(block[24..32].try_into().unwrap());
        if (w0 | w1 | w2 | w3) != 0 {
            return false;
        }
    }
    tail.iter().all(|&b| b == 0)
}

fn parallel_row_workers(height: usize) -> usize {
    if height < 256 {
        return 1;
    }
    static CPUS: LazyLock<usize> = LazyLock::new(|| {
        std::thread::available_parallelism().map_or(1, |threads| threads.get().min(8))
    });
    (*CPUS).min(height / 64).max(1)
}

fn premultiply_rows(dst_band: &mut [u8], src_band: &[u8], stride: usize) {
    for (destination, source) in dst_band
        .chunks_exact_mut(stride)
        .zip(src_band.chunks_exact(stride))
    {
        if is_opaque(source) {
            destination.copy_from_slice(source);
            continue;
        }
        for (destination, source) in destination.chunks_exact_mut(4).zip(source.chunks_exact(4)) {
            match source[3] {
                255 => destination.copy_from_slice(source),
                0 => destination.copy_from_slice(&[0, 0, 0, 0]),
                a => {
                    let color = tiny_skia::ColorU8::from_rgba(source[0], source[1], source[2], a)
                        .premultiply();
                    destination.copy_from_slice(&[
                        color.red(),
                        color.green(),
                        color.blue(),
                        color.alpha(),
                    ]);
                }
            }
        }
    }
}

fn image_pixmap(pixels: &RgbaImage) -> Option<Pixmap> {
    let mut bitmap = Pixmap::new(pixels.width(), pixels.height())?;
    let stride = pixels.width() as usize * 4;
    let height = pixels.height() as usize;
    let total_pixels = pixels.width() as usize * height;
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    // Screenshots are mostly opaque: copy those rows as bytes and premultiply
    // only rows that carry partial alpha, parallelizing large frames in bands.
    if total_pixels >= 262_144 && height >= 64 && workers > 1 {
        let band_workers = workers.min(height / 32).max(1);
        let rows_per = height.div_ceil(band_workers);
        std::thread::scope(|scope| {
            for (dst_band, src_band) in bitmap
                .data_mut()
                .chunks_mut(rows_per * stride)
                .zip(pixels.as_raw().chunks(rows_per * stride))
            {
                scope.spawn(move || premultiply_rows(dst_band, src_band, stride));
            }
        });
    } else {
        premultiply_rows(bitmap.data_mut(), pixels.as_raw(), stride);
    }
    Some(bitmap)
}

fn draw_layer(
    canvas: &mut Pixmap,
    layer: &Layer,
    shadow: Option<&DropShadow>,
) -> Result<(), String> {
    let Some(bounds) = layer.geometry_bounds()? else {
        return Ok(());
    };
    let shadow_bounds = if let Some(shadow) = shadow {
        shadow.validate(layer.id)?;
        if matches!(layer.shape, Shape::Text { .. }) {
            return Err(format!("Layer {} cannot render a drop shadow", layer.id));
        }
        if shadow.is_visible() {
            Some(layer.bounds().ok_or("Invalid shadow source bounds")?)
        } else {
            None
        }
    } else {
        None
    };
    let center = layer.rotation_origin.unwrap_or_else(|| bounds.center());
    let transform = Transform::from_rotate_at(layer.rotation_degrees, center.x, center.y);
    if let Shape::Image {
        origin,
        width,
        height,
        pixels,
    } = &layer.shape
    {
        // An opaque image's premultiplied bytes are its own bytes: borrow
        // them instead of copying the whole image on every render.
        let opaque = is_opaque(pixels.as_raw());
        let owned;
        let bitmap = if opaque {
            tiny_skia::PixmapRef::from_bytes(pixels.as_raw(), pixels.width(), pixels.height())
        } else {
            owned = image_pixmap(pixels);
            owned.as_ref().map(Pixmap::as_ref)
        }
        .ok_or("Image layer is too large")?;
        let transform = Transform::from_scale(
            *width / pixels.width() as f32,
            *height / pixels.height() as f32,
        )
        .post_translate(origin.x, origin.y)
        .post_concat(transform);
        let integer_translation = transform.sx == 1.0
            && transform.sy == 1.0
            && transform.kx == 0.0
            && transform.ky == 0.0
            && transform.tx.is_finite()
            && transform.ty.is_finite()
            && transform.tx.fract() == 0.0
            && transform.ty.fract() == 0.0;
        if let (Some(shadow), Some(source_bounds)) = (shadow.copied(), shadow_bounds) {
            // An opaque image has uniform alpha = 255 across its rectangle, so
            // rasterizing its rectangle directly into an 8-bit Mask avoids
            // allocating a full 4-channel Pixmap and resampling RGB only to discard it.
            // Only at a pure integer translation: the bitmap mask has hard
            // (non-anti-aliased) edges, which an anti-aliased rect fill matches
            // only when those edges fall on pixel boundaries.
            let opaque_rect_path = (opaque && integer_translation)
                .then(|| {
                    tiny_skia::Rect::from_xywh(
                        0.0,
                        0.0,
                        pixels.width() as f32,
                        pixels.height() as f32,
                    )
                    .map(PathBuilder::from_rect)
                })
                .flatten();
            let shadow_paint = match opaque_rect_path.as_ref() {
                Some(path) => ShadowPaint::Fill(path),
                None => ShadowPaint::Bitmap(bitmap),
            };
            draw_shadow(
                canvas,
                layer,
                source_bounds,
                transform,
                shadow_paint,
                layer.color[3],
                shadow,
            )?;
        }
        if opaque
            && layer.color[3] == 255
            && layer.blend_mode == BlendMode::Normal
            && integer_translation
        {
            // Pure integer translation of an opaque 1:1 image with Normal blend:
            // bypass tiny-skia's float bilinear pipeline (which has no sprite blitter)
            // and copy rows directly, bit-exact and 15-20x faster.
            let tx = transform.tx as i64;
            let ty = transform.ty as i64;
            let cw = i64::from(canvas.width());
            let ch = i64::from(canvas.height());
            let dst_x0 = tx.clamp(0, cw);
            let dst_y0 = ty.clamp(0, ch);
            let dst_x1 = (tx + i64::from(pixels.width())).clamp(dst_x0, cw);
            let dst_y1 = (ty + i64::from(pixels.height())).clamp(dst_y0, ch);
            let copy_w = (dst_x1 - dst_x0) as usize;
            let copy_h = (dst_y1 - dst_y0) as usize;
            if copy_w > 0 && copy_h > 0 {
                let src_x0 = (dst_x0 - tx) as usize;
                let src_y0 = (dst_y0 - ty) as usize;
                let src_stride = pixels.width() as usize * 4;
                let dst_stride = canvas.width() as usize * 4;
                let row_bytes = copy_w * 4;
                let src_raw = pixels.as_raw();
                let dst_raw = canvas.data_mut();
                let dst_slice = &mut dst_raw
                    [dst_y0 as usize * dst_stride..(dst_y0 as usize + copy_h) * dst_stride];
                let copy_band = |band: &mut [u8], start_row: usize| {
                    for (local_row, drow) in band.chunks_exact_mut(dst_stride).enumerate() {
                        let s_off = (src_y0 + start_row + local_row) * src_stride + src_x0 * 4;
                        let d_off = dst_x0 as usize * 4;
                        drow[d_off..d_off + row_bytes]
                            .copy_from_slice(&src_raw[s_off..s_off + row_bytes]);
                    }
                };
                let workers = if copy_w * copy_h >= 262_144 && copy_h >= 64 {
                    parallel_row_workers(copy_h)
                } else {
                    1
                };
                if workers <= 1 {
                    copy_band(dst_slice, 0);
                } else {
                    let rows_per = copy_h.div_ceil(workers).max(1);
                    std::thread::scope(|scope| {
                        let mut iter = dst_slice.chunks_mut(rows_per * dst_stride).enumerate();
                        let first = iter.next();
                        for (band_idx, band) in iter {
                            let start_row = band_idx * rows_per;
                            scope.spawn(move || copy_band(band, start_row));
                        }
                        if let Some((band_idx, band)) = first {
                            copy_band(band, band_idx * rows_per);
                        }
                    });
                }
            }
            return Ok(());
        }
        canvas.draw_pixmap(
            0,
            0,
            bitmap,
            &tiny_skia::PixmapPaint {
                opacity: f32::from(layer.color[3]) / 255.0,
                quality: tiny_skia::FilterQuality::Bilinear,
                blend_mode: layer.blend_mode.raster(),
            },
            transform,
            None,
        );
        return Ok(());
    }
    if let Shape::Text {
        origin,
        text,
        font_size,
        font_data,
    } = &layer.shape
    {
        let (font, layout) = text_layout(*origin, text, *font_size, font_data)?;
        for glyph in layout
            .glyphs()
            .iter()
            .filter(|g| g.width > 0 && g.height > 0)
        {
            let (_, coverage) = font.rasterize_config(glyph.key);
            let mut pixels = Pixmap::new(glyph.width as u32, glyph.height as u32)
                .ok_or("Text glyph is too large")?;
            for (pixel, coverage) in pixels.pixels_mut().iter_mut().zip(coverage) {
                let alpha = ((u16::from(coverage) * u16::from(layer.color[3]) + 127) / 255) as u8;
                *pixel = tiny_skia::ColorU8::from_rgba(
                    layer.color[0],
                    layer.color[1],
                    layer.color[2],
                    alpha,
                )
                .premultiply();
            }
            canvas.draw_pixmap(
                0,
                0,
                pixels.as_ref(),
                &tiny_skia::PixmapPaint {
                    blend_mode: layer.blend_mode.raster(),
                    ..Default::default()
                },
                Transform::from_translate(glyph.x, glyph.y).post_concat(transform),
                None,
            );
        }
        return Ok(());
    }

    let mut path = PathBuilder::new();
    let mut closed = false;
    let mut point_dot = false;
    match &layer.shape {
        Shape::Freehand(points) | Shape::Polygon(points) | Shape::TaperedArrow(points) => {
            if points.len() == 1 {
                if layer.stroke_width > 0.0 {
                    path.push_circle(points[0].x, points[0].y, layer.stroke_width / 2.0);
                    point_dot = true;
                }
            } else {
                path.move_to(points[0].x, points[0].y);
                for point in &points[1..] {
                    path.line_to(point.x, point.y);
                }
                if matches!(layer.shape, Shape::Polygon(_) | Shape::TaperedArrow(_)) {
                    path.close();
                    closed = true;
                }
            }
        }
        Shape::SmoothPath(points) | Shape::ControlledPath(points) => {
            if points.is_empty() {
                return Ok(());
            }
            path.move_to(points[0].x, points[0].y);
            if points.len() == 1 {
                path.line_to(points[0].x + 0.01, points[0].y + 0.01);
            } else if points.len() == 2 {
                path.line_to(points[1].x, points[1].y);
            } else if matches!(layer.shape, Shape::ControlledPath(_)) && points.len() == 3 {
                path.quad_to(points[1].x, points[1].y, points[2].x, points[2].y);
            } else {
                let last_control = if matches!(layer.shape, Shape::ControlledPath(_)) {
                    points.len() - 2
                } else {
                    points.len() - 1
                };
                for index in 1..last_control {
                    path.quad_to(
                        points[index].x,
                        points[index].y,
                        (points[index].x + points[index + 1].x) / 2.0,
                        (points[index].y + points[index + 1].y) / 2.0,
                    );
                }
                if matches!(layer.shape, Shape::ControlledPath(_)) {
                    let control = points[points.len() - 2];
                    let end = points[points.len() - 1];
                    path.quad_to(control.x, control.y, end.x, end.y);
                } else {
                    let end = points[points.len() - 1];
                    path.line_to(end.x, end.y);
                }
            }
        }
        Shape::Line { start, end } | Shape::Arrow { start, end } => {
            path.move_to(start.x, start.y);
            path.line_to(end.x, end.y);
            if matches!(layer.shape, Shape::Arrow { .. }) {
                let [a, b] = arrow_head(*start, *end, layer.stroke_width);
                path.move_to(a.x, a.y);
                path.line_to(end.x, end.y);
                path.line_to(b.x, b.y);
            }
        }
        Shape::Rectangle {
            origin,
            width,
            height,
        }
        | Shape::RoundedRectangle {
            origin,
            width,
            height,
            ..
        }
        | Shape::Ellipse {
            origin,
            width,
            height,
        } => {
            let rect = tiny_skia::Rect::from_xywh(origin.x, origin.y, *width, *height)
                .ok_or("Invalid shape bounds")?;
            if matches!(layer.shape, Shape::Rectangle { .. }) {
                path.push_rect(rect);
            } else if let Shape::RoundedRectangle { radius, .. } = &layer.shape {
                push_rounded_rectangle(&mut path, rect, *radius);
            } else {
                path.push_oval(rect);
            }
            closed = true;
        }
        Shape::Text { .. } | Shape::Image { .. } => unreachable!(),
    }
    let Some(path) = path.finish() else {
        return Ok(());
    };
    if point_dot {
        if let Some(shadow) = shadow.copied() {
            if let Some(source_bounds) = shadow_bounds {
                draw_shadow(
                    canvas,
                    layer,
                    source_bounds,
                    transform,
                    ShadowPaint::Fill(&path),
                    layer.color[3],
                    shadow,
                )?;
            }
            fill_path(canvas, layer, &path, transform, layer.color);
        }
        fill_path(canvas, layer, &path, transform, layer.color);
        return Ok(());
    }
    let stroke = (layer.stroke_width > 0.0).then(|| {
        if matches!(layer.shape, Shape::TaperedArrow(_)) {
            tapered_arrow_stroke(layer.stroke_width)
        } else {
            Stroke {
                width: layer.stroke_width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            }
        }
    });
    // When a stroked layer has a drop shadow, expand the stroke outline once
    // instead of running `path.stroke` three times (shadow + shadow-pass + top).
    // The shadow mask always uses this outline; the visible passes reuse it only
    // when `Pixmap::stroke_path` would fill the same outline (see
    // `stroke_path_fills_unit_outline`), and otherwise call `stroke_path`.
    let mut precomputed_stroke_outline: Option<Path> = None;
    if let Some(shadow) = shadow.copied() {
        if closed && let Some(color) = layer.fill {
            if let Some(source_bounds) = shadow_bounds {
                draw_shadow(
                    canvas,
                    layer,
                    source_bounds,
                    transform,
                    ShadowPaint::Fill(&path),
                    color[3],
                    shadow,
                )?;
            }
            fill_path(canvas, layer, &path, transform, color);
        }
        if let Some(stroke) = stroke.as_ref() {
            if let Some(source_bounds) = shadow_bounds {
                let outline = path
                    .stroke(stroke, 1.0)
                    .ok_or("Drop shadow stroke is too large")?;
                draw_shadow(
                    canvas,
                    layer,
                    source_bounds,
                    transform,
                    ShadowPaint::Fill(&outline),
                    layer.color[3],
                    shadow,
                )?;
                if stroke_path_fills_unit_outline(stroke, transform) {
                    fill_path(canvas, layer, &outline, transform, layer.color);
                    precomputed_stroke_outline = Some(outline);
                } else {
                    stroke_path(canvas, layer, &path, transform, stroke);
                }
            } else {
                stroke_path(canvas, layer, &path, transform, stroke);
            }
        }
    }
    if closed && let Some(color) = layer.fill {
        fill_path(canvas, layer, &path, transform, color);
    }
    if let Some(outline) = precomputed_stroke_outline.as_ref() {
        fill_path(canvas, layer, outline, transform, layer.color);
    } else if let Some(stroke) = stroke.as_ref() {
        stroke_path(canvas, layer, &path, transform, stroke);
    }
    Ok(())
}

pub fn render(document: &Document) -> Result<RgbaImage, String> {
    render_with_shadows(document, &BTreeMap::new())
}

/// Render with optional Canvas-style shadows keyed by layer id.
///
/// Shadows are supported for vector shape/path layers. Each fill and stroke is
/// painted with its shadow and source first, then painted once more without the
/// shadow to preserve the shipping editor's operation order.
/// Bitmap layers support a single shadow/source pass, using transformed pixel
/// alpha and layer opacity. Callers composing text can append their crisp glyph
/// passes after all shadowed lines; the bitmap itself is not painted twice here.
/// Legacy `Shape::Text` remains unsupported for shadows.
pub fn render_with_shadows(
    document: &Document,
    shadows: &BTreeMap<u64, DropShadow>,
) -> Result<RgbaImage, String> {
    validate_render(document, shadows)?;
    if let Some(fast) =
        render_without_source_clone(&document.source, document.crop, &document.layers, shadows)?
    {
        return Ok(fast);
    }
    render_validated(
        (*document.source).clone(),
        document.crop,
        &document.layers,
        shadows,
    )
}

/// Consume a document, reusing its source allocation when uniquely owned.
/// Shared sources are cloned before painting so retained frames stay immutable.
/// Validation, compositing and cropping match [`render_with_shadows`].
pub fn render_with_shadows_owned(
    document: Document,
    shadows: &BTreeMap<u64, DropShadow>,
) -> Result<RgbaImage, String> {
    validate_render(&document, shadows)?;
    let output = match Arc::try_unwrap(document.source) {
        Ok(unique) => unique,
        Err(shared) => {
            if let Some(fast) =
                render_without_source_clone(&shared, document.crop, &document.layers, shadows)?
            {
                return Ok(fast);
            }
            (*shared).clone()
        }
    };
    render_validated(output, document.crop, &document.layers, shadows)
}

fn crop_rgba_rows(source: &RgbaImage, crop: PixelRect) -> RgbaImage {
    let src_stride = source.width() as usize * 4;
    let dst_stride = crop.width as usize * 4;
    let src_x = crop.x as usize * 4;
    let mut raw = vec![0_u8; dst_stride * crop.height as usize];
    let src = source.as_raw();
    for (row, dst_row) in raw.chunks_exact_mut(dst_stride).enumerate() {
        let offset = (crop.y as usize + row) * src_stride + src_x;
        dst_row.copy_from_slice(&src[offset..offset + dst_stride]);
    }
    RgbaImage::from_raw(crop.width, crop.height, raw)
        .expect("cropped RGBA row buffer matches target dimensions")
}

/// Exact `image::Rgba::blend` fast path when the destination pixel is opaque
/// (`dst[3] == 255`), avoiding per-pixel divisions by precomputing the exact
/// IEEE-754 `f32` alpha weights and `255.0 / (1.0 + fg_a - fg_a)` reciprocals.
struct OpaqueDstBlendLut {
    fg_a: [f32; 256],
    one_minus_fg_a: [f32; 256],
    scale: [f32; 256],
    alpha_out: [u8; 256],
}

static OPAQUE_DST_BLEND_LUT: LazyLock<OpaqueDstBlendLut> = LazyLock::new(|| {
    let mut fg_a = [0.0_f32; 256];
    let mut one_minus_fg_a = [0.0_f32; 256];
    let mut scale = [0.0_f32; 256];
    let mut alpha_out = [255_u8; 256];
    for a in 0..256 {
        let fa = a as f32 / 255.0;
        let bg_a = 1.0_f32 - fa;
        // Match `image::Rgba::blend`'s exact IEEE-754 evaluation order
        // (`bg_a + fg_a - bg_a * fg_a` at `bg_a == 1.0`) so output bytes stay
        // 100% bit-exact across all 16,646,144 `(a, dst, src)` combinations.
        let alpha_final = 1.0_f32 + fa - fa;
        fg_a[a] = fa;
        one_minus_fg_a[a] = bg_a;
        scale[a] = 255.0 / alpha_final;
        alpha_out[a] = (255.0 * alpha_final) as u8;
    }
    OpaqueDstBlendLut {
        fg_a,
        one_minus_fg_a,
        scale,
        alpha_out,
    }
});

#[inline]
fn blend_onto_pixel(source: &mut Rgba<u8>, src: Rgba<u8>, lut: &OpaqueDstBlendLut) {
    if source.0[3] == 255 {
        let a = src.0[3] as usize;
        let fa = lut.fg_a[a];
        let ba = lut.one_minus_fg_a[a];
        let scale = lut.scale[a];
        for c in 0..3 {
            let mixed = lut.fg_a[source.0[c] as usize] * ba + lut.fg_a[src.0[c] as usize] * fa;
            source.0[c] = (mixed * scale) as u8;
        }
        source.0[3] = lut.alpha_out[a];
    } else {
        source.blend(&src);
    }
}

/// Fast paths that never read `source` pixels, avoiding a 33 MB 4K clone when
/// `source` is borrowed or shared:
/// 1. Empty layer list with a crop: crop directly from `&source`.
/// 2. Full-canvas opaque 1:1 `Shape::Image` first layer (and exact-sized
///    source): start directly from a copy of that first layer's pixels.
fn render_without_source_clone(
    source: &RgbaImage,
    crop: Option<PixelRect>,
    layers: &[Layer],
    shadows: &BTreeMap<u64, DropShadow>,
) -> Result<Option<RgbaImage>, String> {
    if layers.is_empty() {
        if let Some(crop) = crop {
            return Ok(Some(crop_rgba_rows(source, crop)));
        }
        return Ok(None);
    }
    let (width, height) = source.dimensions();
    let byte_len = width as usize * height as usize * 4;
    if source.as_raw().len() != byte_len {
        return Ok(None);
    }
    let blend_source = layers
        .iter()
        .any(|layer| layer.blend_mode != BlendMode::Normal);
    if blend_source {
        return Ok(None);
    }
    let Some(pixels) = first_opaque_full_canvas_bitmap(layers, width, height, shadows) else {
        return Ok(None);
    };
    let raw = pixels.as_raw()[..byte_len].to_vec();
    let mut output = if layers.len() > 1 {
        let size = tiny_skia::IntSize::from_wh(width, height).ok_or("Source image is too large")?;
        let mut canvas = Pixmap::from_vec(raw, size).ok_or("Source image is too large")?;
        for layer in &layers[1..] {
            draw_layer(&mut canvas, layer, shadows.get(&layer.id))?;
        }
        RgbaImage::from_raw(width, height, canvas.take()).ok_or("Source image is too large")?
    } else {
        RgbaImage::from_raw(width, height, raw).ok_or("Source image is too large")?
    };
    if let Some(crop) = crop {
        output = crop_rgba_rows(&output, crop);
    }
    Ok(Some(output))
}

fn first_opaque_full_canvas_bitmap<'a>(
    layers: &'a [Layer],
    width: u32,
    height: u32,
    shadows: &BTreeMap<u64, DropShadow>,
) -> Option<&'a Arc<RgbaImage>> {
    let byte_len = width as usize * height as usize * 4;
    layers.first().and_then(|layer| match &layer.shape {
        Shape::Image {
            origin,
            width: w,
            height: h,
            pixels,
        } if origin.x == 0.
            && origin.y == 0.
            && *w == width as f32
            && *h == height as f32
            && pixels.dimensions() == (width, height)
            && layer.rotation_degrees == 0.
            && layer.color[3] == 255
            && !shadows.contains_key(&layer.id)
            && is_opaque(&pixels.as_raw()[..byte_len]) =>
        {
            Some(pixels)
        }
        _ => None,
    })
}

/// Whether a render of `layers` on a `width` by `height` source starts from
/// the first layer's opaque full-canvas bitmap and paints every other layer
/// onto it in turn. The pixels after any leading run of the layers are then
/// exactly what [`paint_over`] continues from.
pub fn paints_layer_by_layer(
    width: u32,
    height: u32,
    layers: &[Layer],
    shadows: &BTreeMap<u64, DropShadow>,
) -> bool {
    layers
        .iter()
        .all(|layer| layer.blend_mode == BlendMode::Normal)
        && first_opaque_full_canvas_bitmap(layers, width, height, shadows).is_some()
}

/// Paint `layers` in order onto `output`, the way a render that
/// [`paints_layer_by_layer`] paints them after the layers `output` already
/// holds. `output` must be fully opaque. Layers keep their canvas
/// coordinates, so their anti-aliasing, clipping and shadows are those of
/// the whole render.
pub fn paint_over(
    output: RgbaImage,
    layers: &[Layer],
    shadows: &BTreeMap<u64, DropShadow>,
) -> Result<RgbaImage, String> {
    for layer in layers {
        layer.validate()?;
        if layer.blend_mode != BlendMode::Normal {
            return Err(format!("Layer {} cannot be painted in place", layer.id));
        }
        if let Some(shadow) = shadows.get(&layer.id) {
            shadow.validate(layer.id)?;
            if matches!(layer.shape, Shape::Text { .. }) {
                return Err(format!("Layer {} cannot render a drop shadow", layer.id));
            }
        }
    }
    let (width, height) = output.dimensions();
    let size = tiny_skia::IntSize::from_wh(width, height).ok_or("Source image is empty")?;
    let mut canvas =
        Pixmap::from_vec(output.into_raw(), size).ok_or("Source image is too large")?;
    for layer in layers {
        draw_layer(&mut canvas, layer, shadows.get(&layer.id))?;
    }
    RgbaImage::from_raw(width, height, canvas.take())
        .ok_or_else(|| "Source image is too large".into())
}

fn validate_render(document: &Document, shadows: &BTreeMap<u64, DropShadow>) -> Result<(), String> {
    let (width, height) = document.source.dimensions();
    if width == 0 || height == 0 {
        return Err("Source image is empty".into());
    }
    if let Some(crop) = document.crop
        && (crop.width == 0
            || crop.height == 0
            || crop.x.checked_add(crop.width).is_none_or(|x| x > width)
            || crop.y.checked_add(crop.height).is_none_or(|y| y > height))
    {
        return Err("Crop must be nonempty and inside the source image".into());
    }
    for layer in &document.layers {
        layer.validate()?;
        if let Some(shadow) = shadows.get(&layer.id) {
            shadow.validate(layer.id)?;
            if matches!(layer.shape, Shape::Text { .. }) {
                return Err(format!("Layer {} cannot render a drop shadow", layer.id));
            }
        }
    }
    Ok(())
}

// Finite byte-domain cache of tiny-skia's exact f64 demultiplication, including
// its rounding. Do not replace this with integer division or fuse it with
// Pixel::blend: that would change the two separately quantized operations.
static DEMULTIPLY_CHANNELS: LazyLock<[u8; 256 * 256]> = LazyLock::new(|| {
    let mut channels = [0; 256 * 256];
    for alpha in 1..=254u8 {
        for channel in 0..=alpha {
            channels[(usize::from(alpha) << 8) | usize::from(channel)] =
                tiny_skia::PremultipliedColorU8::from_rgba(channel, channel, channel, alpha)
                    .unwrap()
                    .demultiply()
                    .red();
        }
    }
    channels
});

fn demultiply_cached(
    color: tiny_skia::PremultipliedColorU8,
    channels: &[u8; 256 * 256],
) -> Rgba<u8> {
    let alpha = color.alpha();
    if alpha == 0 || alpha == 255 {
        return Rgba([color.red(), color.green(), color.blue(), alpha]);
    }
    // PremultipliedColorU8 guarantees that each channel is <= alpha.
    let row = usize::from(alpha) << 8;
    Rgba([
        channels[row | usize::from(color.red())],
        channels[row | usize::from(color.green())],
        channels[row | usize::from(color.blue())],
        alpha,
    ])
}

// Native canvases and thumbnails usually start with one solid/transparent
// background. Cache both separately rounded operations for that exact pixel,
// without changing Pixel::blend's float math or transparent/opaque shortcuts.
// The finite table is 256 KiB and lives for this composition only.
struct BackdropCompositor {
    channels: Vec<Rgba<u8>>,
}

impl BackdropCompositor {
    fn new(background: Rgba<u8>, demultiply: &[u8; 256 * 256]) -> Self {
        let mut channels = vec![Rgba([0; 4]); 256 * 256];
        for alpha in 1..=254u8 {
            let row = usize::from(alpha) << 8;
            for channel in 0..=alpha {
                let straight = demultiply[row | usize::from(channel)];
                let mut output = background;
                output.blend(&Rgba([straight, straight, straight, alpha]));
                channels[row | usize::from(channel)] = output;
            }
        }
        Self { channels }
    }

    // Called only for partial-alpha pixels over the cached background.
    fn pixel(&self, rendered: tiny_skia::PremultipliedColorU8) -> Rgba<u8> {
        let row = usize::from(rendered.alpha()) << 8;
        let red = self.channels[row | usize::from(rendered.red())];
        let green = self.channels[row | usize::from(rendered.green())];
        let blue = self.channels[row | usize::from(rendered.blue())];
        Rgba([red[0], green[1], blue[2], red[3]])
    }
}

/// Compact 64 KiB cache for partial-alpha pixels over `[0, 0, 0, 0]`: all RGB
/// channels share the same transfer function, cutting cache footprint 4× vs a
/// 256 KiB `Vec<Rgba<u8>>` while preserving `Pixel::blend`'s exact rounding.
struct TransparentBackdrop {
    channels: Vec<u8>,
    alphas: [u8; 256],
}

impl TransparentBackdrop {
    fn new(demultiply: &[u8; 256 * 256]) -> Self {
        let mut channels = vec![0_u8; 256 * 256];
        let mut alphas = [0_u8; 256];
        for alpha in 1..=254u8 {
            let row = usize::from(alpha) << 8;
            for channel in 0..=alpha {
                let straight = demultiply[row | usize::from(channel)];
                let mut output = Rgba([0, 0, 0, 0]);
                output.blend(&Rgba([straight, straight, straight, alpha]));
                channels[row | usize::from(channel)] = output[0];
                if channel == 0 {
                    alphas[usize::from(alpha)] = output[3];
                }
            }
        }
        Self { channels, alphas }
    }

    #[inline]
    fn pixel(&self, rendered: tiny_skia::PremultipliedColorU8) -> Rgba<u8> {
        let alpha = usize::from(rendered.alpha());
        let row = alpha << 8;
        Rgba([
            self.channels[row | usize::from(rendered.red())],
            self.channels[row | usize::from(rendered.green())],
            self.channels[row | usize::from(rendered.blue())],
            self.alphas[alpha],
        ])
    }
}

static TRANSPARENT_BACKDROP: LazyLock<TransparentBackdrop> =
    LazyLock::new(|| TransparentBackdrop::new(&DEMULTIPLY_CHANNELS));

fn composite_normal(output: &mut RgbaImage, canvas: &Pixmap) {
    let channels = &*DEMULTIPLY_CHANNELS;
    let opaque_blend = &*OPAQUE_DST_BLEND_LUT;
    let first_bg = *output.get_pixel(0, 0);
    let large = canvas.pixels().len() > 256 * 256;
    let transparent_bg = first_bg == Rgba([0, 0, 0, 0]);
    let width = canvas.width() as usize;
    let height = canvas.height() as usize;
    let stride = width * 4;
    if large {
        let workers = parallel_row_workers(height);
        if transparent_bg {
            let transparent = &*TRANSPARENT_BACKDROP;
            let composite_band = |output_band: &mut [u8],
                                  rendered_pixels: &[tiny_skia::PremultipliedColorU8],
                                  rendered_bytes: &[u8]| {
                for ((output_row, rendered_row), rendered_byte_row) in output_band
                    .chunks_exact_mut(stride)
                    .zip(rendered_pixels.chunks_exact(width))
                    .zip(rendered_bytes.chunks_exact(stride))
                {
                    if transparent_row(rendered_byte_row) {
                        continue;
                    }
                    if is_opaque(rendered_byte_row) {
                        output_row.copy_from_slice(rendered_byte_row);
                        continue;
                    }
                    for (source, rendered) in output_row.chunks_exact_mut(4).zip(rendered_row) {
                        let source: &mut Rgba<u8> = Rgba::from_slice_mut(source);
                        match rendered.alpha() {
                            0 => {}
                            255 => {
                                *source =
                                    Rgba([rendered.red(), rendered.green(), rendered.blue(), 255])
                            }
                            _ => {
                                if *source == Rgba([0, 0, 0, 0]) {
                                    *source = transparent.pixel(*rendered);
                                } else {
                                    blend_onto_pixel(
                                        source,
                                        demultiply_cached(*rendered, channels),
                                        opaque_blend,
                                    );
                                }
                            }
                        }
                    }
                }
            };
            if workers <= 1 || stride == 0 {
                composite_band(output.as_mut(), canvas.pixels(), canvas.data());
            } else {
                let rows_per_band = height.div_ceil(workers).max(1);
                std::thread::scope(|scope| {
                    let mut iter = output
                        .as_mut()
                        .chunks_mut(rows_per_band * stride)
                        .zip(canvas.pixels().chunks(rows_per_band * width))
                        .zip(canvas.data().chunks(rows_per_band * stride));
                    let first = iter.next();
                    for ((out_band, px_band), byte_band) in iter {
                        scope.spawn(move || composite_band(out_band, px_band, byte_band));
                    }
                    if let Some(((out_band, px_band), byte_band)) = first {
                        composite_band(out_band, px_band, byte_band);
                    }
                });
            }
            return;
        }
        if workers > 1 && stride > 0 {
            let total_px = width * height;
            let step = (total_px / 16).max(1);
            let out_raw = output.as_raw();
            let mut sample_matches = 0_u32;
            for s in 0..16 {
                let idx = (s * step).min(total_px - 1) * 4;
                if out_raw[idx..idx + 4] == first_bg.0 {
                    sample_matches += 1;
                }
            }
            let custom_backdrop =
                (sample_matches >= 4).then(|| BackdropCompositor::new(first_bg, channels));
            let custom_ref = custom_backdrop.as_ref();
            let transparent = &*TRANSPARENT_BACKDROP;
            let composite_band = |output_band: &mut [u8],
                                  rendered_pixels: &[tiny_skia::PremultipliedColorU8],
                                  rendered_bytes: &[u8]| {
                for ((output_row, rendered_row), rendered_byte_row) in output_band
                    .chunks_exact_mut(stride)
                    .zip(rendered_pixels.chunks_exact(width))
                    .zip(rendered_bytes.chunks_exact(stride))
                {
                    if transparent_row(rendered_byte_row) {
                        continue;
                    }
                    if is_opaque(rendered_byte_row) {
                        output_row.copy_from_slice(rendered_byte_row);
                        continue;
                    }
                    for (source, rendered) in output_row.chunks_exact_mut(4).zip(rendered_row) {
                        let source: &mut Rgba<u8> = Rgba::from_slice_mut(source);
                        match rendered.alpha() {
                            0 => {}
                            255 => {
                                *source =
                                    Rgba([rendered.red(), rendered.green(), rendered.blue(), 255])
                            }
                            _ => {
                                if *source == Rgba([0, 0, 0, 0]) {
                                    *source = transparent.pixel(*rendered);
                                } else if *source == first_bg
                                    && let Some(backdrop) = custom_ref
                                {
                                    *source = backdrop.pixel(*rendered);
                                } else {
                                    blend_onto_pixel(
                                        source,
                                        demultiply_cached(*rendered, channels),
                                        opaque_blend,
                                    );
                                }
                            }
                        }
                    }
                }
            };
            let rows_per_band = height.div_ceil(workers).max(1);
            std::thread::scope(|scope| {
                let mut iter = output
                    .as_mut()
                    .chunks_mut(rows_per_band * stride)
                    .zip(canvas.pixels().chunks(rows_per_band * width))
                    .zip(canvas.data().chunks(rows_per_band * stride));
                let first = iter.next();
                for ((out_band, px_band), byte_band) in iter {
                    scope.spawn(move || composite_band(out_band, px_band, byte_band));
                }
                if let Some(((out_band, px_band), byte_band)) = first {
                    composite_band(out_band, px_band, byte_band);
                }
            });
            return;
        }
    }
    let custom_backdrop: OnceLock<BackdropCompositor> = OnceLock::new();
    let custom_backdrop_ref = &custom_backdrop;
    let composite_band = |output_band: &mut [u8],
                          rendered_pixels: &[tiny_skia::PremultipliedColorU8],
                          rendered_bytes: &[u8]| {
        let mut custom_hits = 0_u32;
        for ((output_row, rendered_row), rendered_byte_row) in output_band
            .chunks_exact_mut(stride)
            .zip(rendered_pixels.chunks_exact(width))
            .zip(rendered_bytes.chunks_exact(stride))
        {
            // Skip rows untouched by any annotation without reading or writing `output_row`.
            if transparent_row(rendered_byte_row) {
                continue;
            }
            // A fully opaque rendered row (an opaque screenshot under annotations)
            // replaces the output row; its premultiplied bytes are already straight.
            if is_opaque(rendered_byte_row) {
                output_row.copy_from_slice(rendered_byte_row);
                continue;
            }
            for (source, rendered) in output_row.chunks_exact_mut(4).zip(rendered_row) {
                let source: &mut Rgba<u8> = Rgba::from_slice_mut(source);
                match rendered.alpha() {
                    0 => {}
                    255 => *source = Rgba([rendered.red(), rendered.green(), rendered.blue(), 255]),
                    _ => {
                        if *source == Rgba([0, 0, 0, 0]) && large {
                            *source = TRANSPARENT_BACKDROP.pixel(*rendered);
                        } else if !transparent_bg && large && *source == first_bg {
                            if let Some(backdrop) = custom_backdrop_ref.get() {
                                *source = backdrop.pixel(*rendered);
                            } else {
                                custom_hits += 1;
                                if custom_hits >= 2_048 {
                                    let backdrop = custom_backdrop_ref.get_or_init(|| {
                                        BackdropCompositor::new(first_bg, channels)
                                    });
                                    *source = backdrop.pixel(*rendered);
                                } else {
                                    blend_onto_pixel(
                                        source,
                                        demultiply_cached(*rendered, channels),
                                        opaque_blend,
                                    );
                                }
                            }
                        } else {
                            blend_onto_pixel(
                                source,
                                demultiply_cached(*rendered, channels),
                                opaque_blend,
                            );
                        }
                    }
                }
            }
        }
    };
    let workers = if large && stride > 0 {
        parallel_row_workers(height)
    } else {
        1
    };
    if workers <= 1 || stride == 0 {
        composite_band(output.as_mut(), canvas.pixels(), canvas.data());
    } else {
        let rows_per_band = height.div_ceil(workers).max(1);
        std::thread::scope(|scope| {
            for ((out_band, px_band), byte_band) in output
                .as_mut()
                .chunks_mut(rows_per_band * stride)
                .zip(canvas.pixels().chunks(rows_per_band * width))
                .zip(canvas.data().chunks(rows_per_band * stride))
            {
                scope.spawn(move || composite_band(out_band, px_band, byte_band));
            }
        });
    }
}

fn render_validated(
    mut output: RgbaImage,
    crop: Option<PixelRect>,
    layers: &[Layer],
    shadows: &BTreeMap<u64, DropShadow>,
) -> Result<RgbaImage, String> {
    let (width, height) = output.dimensions();
    if !layers.is_empty() {
        let blend_source = layers
            .iter()
            .any(|layer| layer.blend_mode != BlendMode::Normal);
        let first_bitmap = layers.first().and_then(|layer| match &layer.shape {
            Shape::Image {
                origin,
                width: w,
                height: h,
                pixels,
            } if !blend_source
                && origin.x == 0.
                && origin.y == 0.
                && *w == width as f32
                && *h == height as f32
                && pixels.dimensions() == (width, height)
                && layer.rotation_degrees == 0.
                && layer.color[3] == 255
                && !shadows.contains_key(&layer.id) =>
            {
                Some(pixels)
            }
            _ => None,
        });
        let byte_len = width as usize * height as usize * 4;
        // Identity SourceOver onto an empty plane is exactly the premultiplied
        // bitmap. When that bitmap is fully opaque, premultiplied and straight
        // RGBA are byte-identical and every subsequent SourceOver layer keeps
        // alpha == 255, so we can draw directly into `output` with zero second
        // full-size plane and zero copy-back.
        let opaque_first = first_bitmap.filter(|pixels| is_opaque(&pixels.as_raw()[..byte_len]));
        if let Some(pixels) =
            opaque_first.filter(|_| layers.len() == 1 || output.as_raw().len() == byte_len)
        {
            output.as_mut()[..byte_len].copy_from_slice(&pixels.as_raw()[..byte_len]);
            if layers.len() > 1 {
                let size = tiny_skia::IntSize::from_wh(width, height)
                    .ok_or("Source image is too large")?;
                let mut canvas =
                    Pixmap::from_vec(output.into_raw(), size).ok_or("Source image is too large")?;
                for layer in &layers[1..] {
                    draw_layer(&mut canvas, layer, shadows.get(&layer.id))?;
                }
                output = RgbaImage::from_raw(width, height, canvas.take())
                    .ok_or("Source image is too large")?;
            }
        } else if blend_source
            && output.as_raw().len() == byte_len
            && is_opaque(&output.as_raw()[..byte_len])
        {
            // Every supported BlendMode is a separable Porter-Duff blend whose
            // result alpha stays 255 over an opaque backdrop, so premultiplied
            // bytes remain straight RGBA in place with zero copy or demultiply.
            let size =
                tiny_skia::IntSize::from_wh(width, height).ok_or("Source image is too large")?;
            let mut canvas =
                Pixmap::from_vec(output.into_raw(), size).ok_or("Source image is too large")?;
            for layer in layers {
                draw_layer(&mut canvas, layer, shadows.get(&layer.id))?;
            }
            output = RgbaImage::from_raw(width, height, canvas.take())
                .ok_or("Source image is too large")?;
        } else {
            let mut canvas = if let Some(pixels) = first_bitmap {
                image_pixmap(pixels)
            } else if blend_source {
                // Non-normal blending needs the source image as its backdrop,
                // not a transparent annotation plane composed over it afterward.
                image_pixmap(&output)
            } else {
                Pixmap::new(width, height)
            }
            .ok_or("Source image is too large")?;
            for layer in layers.iter().skip(usize::from(first_bitmap.is_some())) {
                draw_layer(&mut canvas, layer, shadows.get(&layer.id))?;
            }
            let channels = &*DEMULTIPLY_CHANNELS;
            if blend_source {
                let stride = width as usize * 4;
                let width_u = width as usize;
                let height_u = height as usize;
                let demul_band = |output_band: &mut [u8],
                                  rendered_pixels: &[tiny_skia::PremultipliedColorU8],
                                  rendered_bytes: &[u8]| {
                    for ((output_row, rendered_row), rendered_byte_row) in output_band
                        .chunks_exact_mut(stride)
                        .zip(rendered_pixels.chunks_exact(width_u))
                        .zip(rendered_bytes.chunks_exact(stride))
                    {
                        if is_opaque(output_row) && output_row == rendered_byte_row {
                            continue;
                        }
                        for (source, rendered) in output_row.chunks_exact_mut(4).zip(rendered_row) {
                            let unchanged = if source[3] == 255 {
                                rendered.alpha() == 255
                                    && rendered.red() == source[0]
                                    && rendered.green() == source[1]
                                    && rendered.blue() == source[2]
                            } else {
                                let original = tiny_skia::ColorU8::from_rgba(
                                    source[0], source[1], source[2], source[3],
                                )
                                .premultiply();
                                original == *rendered
                            };
                            // Keep untouched source pixels, including hidden RGB and low
                            // alpha, exact rather than round-tripping them through skia.
                            if !unchanged {
                                let demul = demultiply_cached(*rendered, channels);
                                source.copy_from_slice(&demul.0);
                            }
                        }
                    }
                };
                let workers = parallel_row_workers(height_u);
                if workers <= 1 || stride == 0 {
                    demul_band(output.as_mut(), canvas.pixels(), canvas.data());
                } else {
                    let rows_per_band = height_u.div_ceil(workers).max(1);
                    std::thread::scope(|scope| {
                        for ((out_band, px_band), byte_band) in output
                            .as_mut()
                            .chunks_mut(rows_per_band * stride)
                            .zip(canvas.pixels().chunks(rows_per_band * width_u))
                            .zip(canvas.data().chunks(rows_per_band * stride))
                        {
                            scope.spawn(move || demul_band(out_band, px_band, byte_band));
                        }
                    });
                }
            } else {
                // Match imageops::overlay's Pixel::blend operation without first
                // materializing a second full-size RgbaImage. Pixel::blend is a
                // no-op for transparent foreground pixels, so avoid demultiplying
                // and visiting the output for the common untouched case.
                composite_normal(&mut output, &canvas);
            }
        }
    }
    if let Some(crop) = crop {
        output = crop_rgba_rows(&output, crop);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use std::{hint::black_box, sync::Arc, time::Instant};

    use super::*;

    #[test]
    fn shadow_blur_matches_image_fast_blur_bytes() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        // Widths and heights below, at and above each box radius exercise
        // edge clamping; sigma 50 is the editor's maximum (blur 100 / 2).
        for (width, height) in [
            (1, 1),
            (1, 9),
            (9, 1),
            (3, 140),
            (140, 3),
            (61, 47),
            (233, 120),
        ] {
            for sigma in [0.25, 0.5, 1.0, 1.7, 4.0, 12.5, 31.0, 50.0] {
                for fill in ["noise", "full", "sparse"] {
                    let pixels: Vec<u8> = (0..width * height)
                        .map(|_| match fill {
                            "noise" => next() as u8,
                            "full" => 255,
                            _ => u8::from(next() % 7 == 0) * 255,
                        })
                        .collect();
                    let expected = image::imageops::fast_blur(
                        &image::GrayImage::from_raw(width, height, pixels.clone()).unwrap(),
                        sigma,
                    );
                    assert_eq!(
                        fast_blur_gray(&pixels, width as usize, sigma),
                        expected.into_raw(),
                        "{width}x{height} sigma {sigma} {fill}"
                    );
                }
            }
        }
    }

    fn legacy_render(document: &Document) -> RgbaImage {
        legacy_render_with_shadows(document, &BTreeMap::new())
    }

    fn legacy_render_with_shadows(
        document: &Document,
        shadows: &BTreeMap<u64, DropShadow>,
    ) -> RgbaImage {
        let (width, height) = document.source.dimensions();
        let mut output = (*document.source).clone();
        let mut canvas = Pixmap::new(width, height).unwrap();
        for layer in &document.layers {
            draw_layer(&mut canvas, layer, shadows.get(&layer.id)).unwrap();
        }
        let bytes = canvas
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let color = pixel.demultiply();
                [color.red(), color.green(), color.blue(), color.alpha()]
            })
            .collect();
        let overlay = RgbaImage::from_raw(width, height, bytes).unwrap();
        image::imageops::overlay(&mut output, &overlay, 0, 0);
        if let Some(crop) = document.crop {
            output = image::imageops::crop_imm(&output, crop.x, crop.y, crop.width, crop.height)
                .to_image();
        }
        output
    }

    fn normal_document(width: u32, height: u32, dense: bool) -> Document {
        let source = RgbaImage::from_fn(width, height, |x, y| {
            Rgba([
                (x.wrapping_mul(37).wrapping_add(y * 11)) as u8,
                (x.wrapping_mul(3).wrapping_add(y * 29)) as u8,
                (x ^ y).wrapping_add(91) as u8,
                (x * 17 + y * 13) as u8,
            ])
        });
        let count = if dense { 96 } else { 3 };
        let mut layers = Vec::with_capacity(count);
        for index in 0..count {
            let index = index as u32;
            let mut layer = Layer {
                id: u64::from(index),
                shape: if index.is_multiple_of(3) {
                    Shape::Ellipse {
                        origin: Point {
                            x: (index * 83 % width.saturating_sub(300).max(1)) as f32 + 0.35,
                            y: (index * 47 % height.saturating_sub(220).max(1)) as f32 + 0.7,
                        },
                        width: if dense { 900.5 } else { 180.5 },
                        height: if dense { 620.25 } else { 120.25 },
                    }
                } else {
                    Shape::Rectangle {
                        origin: Point {
                            x: (index * 101 % width.saturating_sub(400).max(1)) as f32 + 0.2,
                            y: (index * 61 % height.saturating_sub(300).max(1)) as f32 + 0.4,
                        },
                        width: if dense { 1200.75 } else { 240.75 },
                        height: if dense { 800.5 } else { 160.5 },
                    }
                },
                color: [17, 211, 93, 137],
                stroke_width: 5.25,
                fill: Some([231, 41, 167, 89]),
                rotation_degrees: index as f32 * 13.7 + 17.25,
                rotation_origin: None,
                blend_mode: BlendMode::Normal,
            };
            if index % 5 == 4 {
                layer.fill = None;
            }
            layers.push(layer);
        }
        Document {
            source: Arc::new(source),
            crop: None,
            layers,
        }
    }

    #[test]
    fn normal_compositing_is_byte_exact_with_legacy_overlay() {
        for dense in [false, true] {
            // Sparse includes untouched pixels and partial coverage; dense
            // saturates overlapping alpha. Test both before and after cropping.
            let mut document = normal_document(641, 479, dense);
            document.layers.truncate(16);
            assert_eq!(render(&document).unwrap(), legacy_render(&document));
            document.crop = Some(PixelRect {
                x: 19,
                y: 11,
                width: 537,
                height: 403,
            });
            assert_eq!(render(&document).unwrap(), legacy_render(&document));
        }
    }

    #[test]
    fn shadowed_thin_strokes_match_stroke_path() {
        let shadow = DropShadow {
            color: [0, 0, 0, 160],
            blur: 4.0,
            offset_x: 6.0,
            offset_y: 9.0,
        };
        let line = Shape::Line {
            start: Point { x: 10.0, y: 10.0 },
            end: Point { x: 140.0, y: 95.0 },
        };
        let rectangle = Shape::Rectangle {
            origin: Point { x: 20.5, y: 30.25 },
            width: 100.0,
            height: 60.0,
        };
        // Widths at most 1 px are tiny-skia hairlines; wider ones are filled
        // outlines. The rotation exercises a non-unit resolution scale.
        for width in [0.5_f32, 1.0, 1.5, 3.0] {
            for rotation in [0.0_f32, 17.25] {
                for shape in [&line, &rectangle] {
                    let layer = Layer {
                        id: 1,
                        shape: shape.clone(),
                        color: [250, 250, 0, 200],
                        stroke_width: width,
                        fill: None,
                        rotation_degrees: rotation,
                        rotation_origin: None,
                        blend_mode: BlendMode::Normal,
                    };
                    let mut actual = Pixmap::new(170, 130).unwrap();
                    draw_layer(&mut actual, &layer, Some(&shadow)).unwrap();

                    // The shadow from the stroke outline, then `stroke_path`
                    // for the shadow pass and the top pass.
                    let mut path = PathBuilder::new();
                    match shape {
                        Shape::Line { start, end } => {
                            path.move_to(start.x, start.y);
                            path.line_to(end.x, end.y);
                        }
                        Shape::Rectangle {
                            origin,
                            width,
                            height,
                        } => path.push_rect(
                            tiny_skia::Rect::from_xywh(origin.x, origin.y, *width, *height)
                                .unwrap(),
                        ),
                        _ => unreachable!(),
                    }
                    let path = path.finish().unwrap();
                    let stroke = Stroke {
                        width,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    };
                    let center = layer.geometry_bounds().unwrap().unwrap().center();
                    let transform = Transform::from_rotate_at(rotation, center.x, center.y);
                    let mut expected = Pixmap::new(170, 130).unwrap();
                    draw_shadow(
                        &mut expected,
                        &layer,
                        layer.bounds().unwrap(),
                        transform,
                        ShadowPaint::Fill(&path.stroke(&stroke, 1.0).unwrap()),
                        layer.color[3],
                        shadow,
                    )
                    .unwrap();
                    stroke_path(&mut expected, &layer, &path, transform, &stroke);
                    stroke_path(&mut expected, &layer, &path, transform, &stroke);

                    assert!(
                        actual.data() == expected.data(),
                        "width {width}, rotation {rotation}, {shape:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn opaque_image_shadow_matches_bitmap_mask_off_the_pixel_grid() {
        let shadow = DropShadow {
            color: [0, 0, 0, 160],
            blur: 3.0,
            offset_x: 4.0,
            offset_y: 5.0,
        };
        let pixels = Arc::new(RgbaImage::from_fn(31, 19, |x, y| {
            Rgba([(x * 8) as u8, (y * 13) as u8, (x ^ y) as u8 * 7, 255])
        }));
        // Fractional, scaled and rotated placements, plus the integer one that
        // keeps the rect-mask shortcut.
        for (origin, width, rotation) in [
            (Point { x: 10.5, y: 8.25 }, 31.0, 0.0),
            (Point { x: 12.0, y: 7.0 }, 40.0, 0.0),
            (Point { x: 12.0, y: 7.0 }, 31.0, 17.25),
            (Point { x: 12.0, y: 7.0 }, 31.0, 0.0),
        ] {
            let layer = Layer {
                id: 1,
                shape: Shape::Image {
                    origin,
                    width,
                    height: 19.0,
                    pixels: pixels.clone(),
                },
                color: [255, 255, 255, 255],
                stroke_width: 0.0,
                fill: None,
                rotation_degrees: rotation,
                rotation_origin: None,
                blend_mode: BlendMode::Normal,
            };
            let mut actual = Pixmap::new(80, 60).unwrap();
            draw_layer(&mut actual, &layer, Some(&shadow)).unwrap();

            // The shadow from the image's own (hard-edged) bitmap, then the image.
            let center = layer.geometry_bounds().unwrap().unwrap().center();
            let transform = Transform::from_scale(width / 31.0, 1.0)
                .post_translate(origin.x, origin.y)
                .post_concat(Transform::from_rotate_at(rotation, center.x, center.y));
            let bitmap =
                tiny_skia::PixmapRef::from_bytes(pixels.as_raw(), pixels.width(), pixels.height())
                    .unwrap();
            let mut expected = Pixmap::new(80, 60).unwrap();
            draw_shadow(
                &mut expected,
                &layer,
                layer.bounds().unwrap(),
                transform,
                ShadowPaint::Bitmap(bitmap),
                layer.color[3],
                shadow,
            )
            .unwrap();
            draw_layer(&mut expected, &layer, None).unwrap();

            assert!(
                actual.data() == expected.data(),
                "origin {origin:?}, width {width}, rotation {rotation}"
            );
        }
    }

    #[test]
    fn cached_demultiply_matches_every_valid_channel_alpha_pair() {
        for alpha in 0..=255u8 {
            for red in 0..=alpha {
                let green = alpha - red;
                let blue = (u16::from(red) * 53 % (u16::from(alpha) + 1)) as u8;
                let pixel =
                    tiny_skia::PremultipliedColorU8::from_rgba(red, green, blue, alpha).unwrap();
                let expected = pixel.demultiply();
                assert_eq!(
                    demultiply_cached(pixel, &DEMULTIPLY_CHANNELS).0,
                    [
                        expected.red(),
                        expected.green(),
                        expected.blue(),
                        expected.alpha()
                    ],
                    "premultiplied [{red}, {green}, {blue}, {alpha}]"
                );
            }
        }
    }

    #[test]
    fn backdrop_cache_matches_dependency_rounding_for_every_valid_channel_alpha_pair() {
        for background in [
            Rgba([19, 73, 211, 0]), // Hidden RGB must not leak into the result.
            Rgba([19, 73, 211, 1]),
            Rgba([19, 73, 211, 127]),
            Rgba([19, 73, 211, 254]),
            Rgba([19, 73, 211, 255]),
            Rgba([255; 4]),
            Rgba([0, 0, 0, 255]),
        ] {
            let compositor = BackdropCompositor::new(background, &DEMULTIPLY_CHANNELS);
            for alpha in 1..=254u8 {
                for red in 0..=alpha {
                    let green = alpha - red;
                    let blue = (u16::from(red) * 53 % (u16::from(alpha) + 1)) as u8;
                    let pixel = tiny_skia::PremultipliedColorU8::from_rgba(red, green, blue, alpha)
                        .unwrap();
                    // Independently use both dependency methods, not the cached
                    // demultiplication or any compositor-derived expectation.
                    let straight = pixel.demultiply();
                    let mut expected = background;
                    expected.blend(&Rgba([
                        straight.red(),
                        straight.green(),
                        straight.blue(),
                        straight.alpha(),
                    ]));
                    assert_eq!(
                        compositor.pixel(pixel),
                        expected,
                        "background {background:?}, foreground {pixel:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn backdrop_composition_matches_overlay_across_threshold_and_mixed_backgrounds() {
        for (width, height) in [(255, 257), (256, 256), (257, 256)] {
            for background in [
                Rgba([19, 73, 211, 0]),
                Rgba([17, 59, 131, 127]),
                Rgba([255; 4]),
            ] {
                for mixed in [false, true] {
                    let source = RgbaImage::from_fn(width, height, |x, y| {
                        if mixed && (x + y) % 3 == 1 {
                            Rgba([
                                (x * 37 + y * 11) as u8,
                                (x * 3 + y * 29) as u8,
                                (x ^ y) as u8,
                                x as u8,
                            ])
                        } else {
                            background
                        }
                    });
                    let mut canvas = Pixmap::new(width, height).unwrap();
                    for (index, pixel) in canvas.pixels_mut().iter_mut().enumerate() {
                        let alpha = index as u8;
                        let red = (index / 256 % (usize::from(alpha) + 1)) as u8;
                        let green = alpha - red;
                        let blue = (u16::from(red) * 53 % (u16::from(alpha) + 1)) as u8;
                        *pixel =
                            tiny_skia::PremultipliedColorU8::from_rgba(red, green, blue, alpha)
                                .unwrap();
                    }
                    let overlay = RgbaImage::from_fn(width, height, |x, y| {
                        let color = canvas.pixel(x, y).unwrap().demultiply();
                        Rgba([color.red(), color.green(), color.blue(), color.alpha()])
                    });
                    let mut expected = source.clone();
                    image::imageops::overlay(&mut expected, &overlay, 0, 0);
                    let mut output = source;
                    composite_normal(&mut output, &canvas);
                    assert_eq!(
                        output, expected,
                        "{width}x{height}, background {background:?}, mixed {mixed}"
                    );
                }
            }
        }
    }

    #[test]
    fn normal_compositing_matches_legacy_for_every_foreground_background_alpha_pair() {
        let source = RgbaImage::from_fn(256, 256, |x, y| {
            Rgba([
                (x * 37 + y * 11) as u8,
                (x * 3 + y * 29) as u8,
                (x ^ y) as u8,
                x as u8,
            ])
        });
        let pixels = RgbaImage::from_fn(256, 256, |x, y| {
            Rgba([x as u8, (x * 53 + y * 19) as u8, (255 - x) as u8, y as u8])
        });
        let document = Document {
            source: Arc::new(source),
            crop: None,
            layers: vec![Layer {
                id: 1,
                shape: Shape::Image {
                    origin: Point { x: 0., y: 0. },
                    width: 256.,
                    height: 256.,
                    pixels: Arc::new(pixels),
                },
                color: [0, 0, 0, 255],
                stroke_width: 0.,
                fill: None,
                rotation_degrees: 0.,
                rotation_origin: None,
                blend_mode: BlendMode::Normal,
            }],
        };
        let expected = legacy_render(&document);
        assert_eq!(render(&document).unwrap(), expected);
        assert_eq!(
            render_with_shadows_owned(document, &BTreeMap::new()).unwrap(),
            expected
        );
    }

    #[test]
    fn owned_render_reuses_unique_canvas_without_changing_pixels() {
        let document = normal_document(641, 479, false);
        let allocation = document.source.as_raw().as_ptr();
        let expected = legacy_render(&document);
        let output = render_with_shadows_owned(document, &BTreeMap::new()).unwrap();
        assert_eq!(output, expected);
        assert_eq!(output.as_raw().as_ptr(), allocation);
    }

    #[test]
    fn opaque_identity_image_copy_preserves_crop_ownership_and_late_alpha_fallback() {
        let (width, height) = (257, 19);
        for last_alpha in [255, 254, 0] {
            let pixels = Arc::new(RgbaImage::from_fn(width, height, |x, y| {
                Rgba([
                    x as u8,
                    (x * 53 + y * 19) as u8,
                    (x * 7 + y * 31) as u8,
                    if x == width - 1 && y == height - 1 {
                        last_alpha
                    } else {
                        255
                    },
                ])
            }));
            let image = Layer {
                id: 7,
                shape: Shape::Image {
                    origin: Point { x: 0., y: 0. },
                    width: width as f32,
                    height: height as f32,
                    pixels: pixels.clone(),
                },
                color: [0, 0, 0, 255],
                stroke_width: 0.,
                fill: None,
                rotation_degrees: 0.,
                rotation_origin: None,
                blend_mode: BlendMode::Normal,
            };
            for following_layers in [false, true] {
                for crop in [
                    None,
                    Some(PixelRect {
                        x: 11,
                        y: 3,
                        width: 243,
                        height: 15,
                    }),
                ] {
                    let mut document = normal_document(width, height, false);
                    if !following_layers {
                        document.layers.clear();
                    }
                    document.layers.insert(0, image.clone());
                    document.crop = crop;
                    let original_source = (*document.source).clone();
                    let original_pixels = (*pixels).clone();
                    let expected = legacy_render(&document);
                    if last_alpha == 255 && !following_layers && crop.is_none() {
                        assert_eq!(
                            expected, *pixels,
                            "opaque pixels replace every background byte"
                        );
                    }
                    assert_eq!(render(&document).unwrap(), expected);
                    assert_eq!(*document.source, original_source);
                    let shared = document.source.clone();
                    assert_eq!(
                        render_with_shadows_owned(document, &BTreeMap::new()).unwrap(),
                        expected
                    );
                    assert_eq!(*shared, original_source);
                    assert_eq!(*pixels, original_pixels);
                }
            }
        }
    }

    #[test]
    fn opaque_image_copy_accepts_oversized_image_buffers_without_overwriting_source_tail() {
        // ImageBuffer::from_raw accepts storage larger than its dimensions.
        // The raster path visits only the canvas pixels, retaining source tail.
        let mut bytes = [19, 73, 211, 255].repeat(6);
        bytes.extend_from_slice(&[1, 2, 3, 255]);
        let pixels = Arc::new(RgbaImage::from_raw(2, 3, bytes).unwrap());
        let image = Layer {
            id: 7,
            shape: Shape::Image {
                origin: Point { x: 0., y: 0. },
                width: 2.,
                height: 3.,
                pixels: pixels.clone(),
            },
            color: [0, 0, 0, 255],
            stroke_width: 0.,
            fill: None,
            rotation_degrees: 0.,
            rotation_origin: None,
            blend_mode: BlendMode::Normal,
        };
        let mut source = [91, 37, 5, 127].repeat(6);
        source.extend_from_slice(&[9, 8, 7, 6, 5, 4, 3, 2]);
        let document = Document {
            source: Arc::new(RgbaImage::from_raw(2, 3, source).unwrap()),
            layers: vec![image],
            crop: None,
        };
        let expected = legacy_render(&document);
        assert_eq!(&expected.as_raw()[..24], &pixels.as_raw()[..24]);
        assert_eq!(&expected.as_raw()[24..], &[9, 8, 7, 6, 5, 4, 3, 2]);
        assert_eq!(render(&document).unwrap(), expected);
        assert_eq!(
            render_with_shadows_owned(document, &BTreeMap::new()).unwrap(),
            expected
        );
    }

    #[test]
    fn first_bitmap_matches_raster_path_across_alpha_geometry_and_following_layers() {
        let width = 256;
        let height = 19;
        // Every alpha byte, asymmetric color channels and hidden RGB at alpha 0.
        let pixels = Arc::new(RgbaImage::from_fn(width, height, |x, y| {
            Rgba([x as u8, (x * 53 + y * 19) as u8, (255 - x) as u8, x as u8])
        }));
        let image = Layer {
            id: 7,
            shape: Shape::Image {
                origin: Point { x: 0., y: 0. },
                width: width as f32,
                height: height as f32,
                pixels: pixels.clone(),
            },
            color: [0, 0, 0, 255],
            stroke_width: 0.,
            fill: None,
            rotation_degrees: 0.,
            rotation_origin: None,
            blend_mode: BlendMode::Normal,
        };
        for variant in 0..8 {
            let mut layer = image.clone();
            if let Shape::Image {
                origin,
                width,
                height,
                pixels,
            } = &mut layer.shape
            {
                match variant {
                    1 => origin.x = -1.,
                    2 => origin.y = 0.75,
                    3 => *width -= 1.,
                    4 => *height += 3.,
                    7 => *pixels = normal_document(128, 17, false).source,
                    _ => {}
                }
            }
            if variant == 5 {
                layer.rotation_degrees = 13.25;
            } else if variant == 6 {
                layer.color[3] = 137;
            }
            for crop in [
                None,
                Some(PixelRect {
                    x: 7,
                    y: 3,
                    width: 241,
                    height: 13,
                }),
            ] {
                let mut document = normal_document(width, height, false);
                document.layers.insert(0, layer.clone());
                document.crop = crop;
                let original = (*pixels).clone();
                let expected = legacy_render(&document);
                assert_eq!(
                    render(&document).unwrap(),
                    expected,
                    "variant {variant}, {crop:?}"
                );
                assert_eq!(
                    render_with_shadows_owned(document, &BTreeMap::new()).unwrap(),
                    expected,
                    "owned variant {variant}, {crop:?}"
                );
                assert_eq!(*pixels, original);
            }
        }

        let mut document = normal_document(width, height, false);
        document.layers = vec![image];
        let shadows = BTreeMap::from([(
            7,
            DropShadow {
                color: [91, 37, 203, 153],
                blur: 2.5,
                offset_x: -7.25,
                offset_y: 11.5,
            },
        )]);
        assert_eq!(
            render_with_shadows(&document, &shadows).unwrap(),
            legacy_render_with_shadows(&document, &shadows)
        );
        assert_eq!(render(&document).unwrap(), legacy_render(&document));
    }

    #[test]
    fn full_canvas_bitmap_keeps_source_backdrop_for_its_own_and_later_blends() {
        let mut document = normal_document(8, 6, false);
        document.source = Arc::new(RgbaImage::from_pixel(8, 6, Rgba([200, 100, 50, 255])));
        let image = Layer {
            id: 7,
            shape: Shape::Image {
                origin: Point { x: 0., y: 0. },
                width: 8.,
                height: 6.,
                pixels: Arc::new(RgbaImage::from_pixel(8, 6, Rgba([100, 200, 80, 128]))),
            },
            color: [0, 0, 0, 255],
            stroke_width: 0.,
            fill: None,
            rotation_degrees: 0.,
            rotation_origin: None,
            blend_mode: BlendMode::Normal,
        };
        let mut multiply = image.clone();
        multiply.shape = Shape::Rectangle {
            origin: Point { x: 0., y: 0. },
            width: 8.,
            height: 6.,
        };
        multiply.fill = Some([128, 64, 192, 255]);
        multiply.blend_mode = BlendMode::Multiply;
        document.layers = vec![image.clone(), multiply];
        // SourceOver gives [150,150,65]; opaque Multiply rounds channel products /255.
        assert_eq!(
            render(&document).unwrap().get_pixel(3, 2).0,
            [75, 38, 49, 255]
        );
        let mut image = image;
        image.blend_mode = BlendMode::Multiply;
        document.layers = vec![image];
        // Partial-alpha Multiply: src_premul*dst/255 + dst*(255-alpha)/255.
        assert_eq!(
            render(&document).unwrap().get_pixel(3, 2).0,
            [139, 89, 33, 255]
        );
    }

    #[test]
    fn owned_render_preserves_shared_source_with_blends_shadows_and_crop() {
        let shadows = BTreeMap::from([(
            0,
            DropShadow {
                color: [91, 37, 203, 153],
                blur: 2.5,
                offset_x: -7.25,
                offset_y: 11.5,
            },
        )]);
        for crop in [
            None,
            Some(PixelRect {
                x: 13,
                y: 7,
                width: 79,
                height: 61,
            }),
        ] {
            for blend in [
                BlendMode::Normal,
                BlendMode::Multiply,
                BlendMode::Screen,
                BlendMode::Overlay,
                BlendMode::Darken,
                BlendMode::Lighten,
            ] {
                let mut document = normal_document(127, 83, false);
                document.crop = crop;
                document.layers[0].blend_mode = blend;
                let retained = document.source.clone();
                let original = (*retained).clone();
                let expected = render_with_shadows(&document, &shadows).unwrap();
                let output = render_with_shadows_owned(document, &shadows).unwrap();
                assert_eq!(output, expected, "{blend:?}, {crop:?}");
                assert_eq!(*retained, original, "retained pixels must not be painted");
                assert_ne!(output.as_raw().as_ptr(), retained.as_raw().as_ptr());
            }
        }
    }

    #[test]
    fn owned_render_keeps_validation_errors_and_order() {
        let mut document = normal_document(5, 3, false);
        document.crop = Some(PixelRect {
            x: u32::MAX,
            y: 0,
            width: 2,
            height: 1,
        });
        document.layers[0].stroke_width = f32::NAN;
        assert_eq!(
            render_with_shadows_owned(document, &BTreeMap::new()).unwrap_err(),
            "Crop must be nonempty and inside the source image"
        );
        assert_eq!(
            render_with_shadows_owned(normal_document(0, 3, false), &BTreeMap::new()).unwrap_err(),
            "Source image is empty"
        );
    }

    #[test]
    #[ignore = "manual cold-start release benchmark; run alone in a fresh process"]
    fn benchmark_demultiply_cache_initialization() {
        let started = Instant::now();
        black_box(LazyLock::force(&DEMULTIPLY_CHANNELS));
        eprintln!(
            "demultiply cache first initialization: {:.3} ms; {} bytes retained",
            started.elapsed().as_secs_f64() * 1000.,
            std::mem::size_of_val(&*DEMULTIPLY_CHANNELS)
        );
    }

    #[test]
    #[ignore = "manual release component profile; not end-to-end latency"]
    fn benchmark_native_compositing_phases_4k() {
        let (width, height) = (3840, 2160);
        let pixels = normal_document(width, height, false).source;
        let mut late_alpha = (*pixels).clone();
        for pixel in late_alpha.pixels_mut() {
            pixel[3] = 255;
        }
        late_alpha.get_pixel_mut(width - 1, height - 1)[3] = 254;
        LazyLock::force(&DEMULTIPLY_CHANNELS);
        let mut timings: [Vec<f64>; 8] = Default::default();
        for trial in 0..6 {
            let started = Instant::now();
            let canvas = image_pixmap(black_box(&pixels)).unwrap();
            let premultiply_ms = started.elapsed().as_secs_f64() * 1000.;
            if trial > 0 {
                timings[0].push(premultiply_ms);
            }
            for (index, background) in [
                Rgba([17, 23, 91, 0]),
                Rgba([17, 23, 91, 127]),
                Rgba([17, 23, 91, 255]),
            ]
            .into_iter()
            .enumerate()
            {
                // Preparation/fill is excluded from this phase profile only;
                // benchmark_native_canvas_4k includes it in each full render.
                let mut output = RgbaImage::from_pixel(width, height, background);
                let started = Instant::now();
                composite_normal(&mut output, &canvas);
                black_box(output);
                if trial > 0 {
                    timings[index + 1].push(started.elapsed().as_secs_f64() * 1000.);
                }
            }
            // Worst case: almost no source pixels match the cached background.
            // Alternate reference/cached order and independently compare bytes.
            let mut outputs = Vec::new();
            for implementation in [trial % 2, (trial + 1) % 2] {
                let mut output = (*pixels).clone();
                let started = Instant::now();
                if implementation == 0 {
                    for (source, rendered) in output.pixels_mut().zip(canvas.pixels()) {
                        if rendered.alpha() != 0 {
                            source.blend(&demultiply_cached(*rendered, &DEMULTIPLY_CHANNELS));
                        }
                    }
                } else {
                    composite_normal(&mut output, &canvas);
                }
                if trial > 0 {
                    timings[4 + implementation].push(started.elapsed().as_secs_f64() * 1000.);
                }
                outputs.push(output);
            }
            assert_eq!(outputs[0], outputs[1]);
            let started = Instant::now();
            black_box(BackdropCompositor::new(
                Rgba([17, 23, 91, 127]),
                &DEMULTIPLY_CHANNELS,
            ));
            if trial > 0 {
                timings[6].push(started.elapsed().as_secs_f64() * 1000.);
            }
            // A non-opaque final pixel forces the entire eligibility scan,
            // then the unmodified raster path. Measure that extra work alone.
            let started = Instant::now();
            assert!(!black_box(&late_alpha).pixels().all(|pixel| pixel[3] == 255));
            if trial > 0 {
                timings[7].push(started.elapsed().as_secs_f64() * 1000.);
            }
        }
        for (name, timings) in [
            "premultiply",
            "transparent",
            "partial",
            "opaque",
            "mixed-reference",
            "mixed-cached",
            "table-build",
            "late-alpha-scan",
        ]
        .into_iter()
        .zip(timings)
        {
            let mut sorted = timings.clone();
            sorted.sort_by(f64::total_cmp);
            eprintln!(
                "4k composite phase {name}: {:.3} ms; trials={timings:?}",
                sorted[sorted.len() / 2]
            );
        }
    }

    #[test]
    #[ignore = "manual release benchmark"]
    fn benchmark_native_canvas_4k() {
        let width = 3840;
        let height = 2160;
        let vector_layers = normal_document(width, height, false).layers;
        let bitmap_layers = vec![Layer {
            id: 7,
            shape: Shape::Image {
                origin: Point { x: 0., y: 0. },
                width: width as f32,
                height: height as f32,
                pixels: normal_document(width, height, false).source,
            },
            color: [0, 0, 0, 255],
            stroke_width: 0.,
            fill: None,
            rotation_degrees: 0.,
            rotation_origin: None,
            blend_mode: BlendMode::Normal,
        }];
        let mut opaque_bitmap_layers = bitmap_layers.clone();
        if let Shape::Image { pixels, .. } = &mut opaque_bitmap_layers[0].shape {
            for pixel in Arc::make_mut(pixels).pixels_mut() {
                pixel[3] = 255;
            }
        }
        // The editor's usual document: an opaque screenshot under annotations.
        let annotated_layers = [opaque_bitmap_layers.clone(), vector_layers.clone()].concat();
        for (name, layers) in [
            ("empty", Vec::new()),
            ("vectors", vector_layers),
            ("bitmap", bitmap_layers),
            ("opaque-bitmap", opaque_bitmap_layers),
            ("opaque-bitmap+vectors", annotated_layers),
        ] {
            let prepare = || Document {
                source: Arc::new(RgbaImage::from_pixel(
                    width,
                    height,
                    Rgba([17, 23, 91, 127]),
                )),
                crop: None,
                layers: layers.clone(),
            };
            assert_eq!(
                render_with_shadows(&prepare(), &BTreeMap::new()).unwrap(),
                render_with_shadows_owned(prepare(), &BTreeMap::new()).unwrap(),
                "benchmark paths must produce identical pixels"
            );
            let mut timings = [Vec::new(), Vec::new()];
            for trial in 0..6 {
                // Discard one warmup, then alternate order in five trials.
                for implementation in [trial % 2, (trial + 1) % 2] {
                    let started = Instant::now();
                    for _ in 0..3 {
                        // Include fresh canvas allocation/fill and painting,
                        // as native editor_render does, not only compositor time.
                        let document = black_box(prepare());
                        black_box(if implementation == 0 {
                            render_with_shadows(&document, &BTreeMap::new()).unwrap()
                        } else {
                            render_with_shadows_owned(document, &BTreeMap::new()).unwrap()
                        });
                    }
                    if trial > 0 {
                        timings[implementation].push(started.elapsed().as_secs_f64() * 1000. / 3.);
                    }
                }
            }
            for (implementation, timings) in ["borrowed", "owned"].into_iter().zip(timings) {
                let mut sorted = timings.clone();
                sorted.sort_by(f64::total_cmp);
                eprintln!(
                    "4k native canvas {name} {implementation}: {:.3} ms/render; trials={timings:?}",
                    sorted[sorted.len() / 2]
                );
            }
        }
    }

    #[test]
    #[ignore = "manual release benchmark"]
    fn benchmark_normal_compositing_4k() {
        for (name, dense) in [("sparse", false), ("dense", true)] {
            let document = normal_document(3840, 2160, dense);
            for (implementation, render_once) in [
                (
                    "direct",
                    render as fn(&Document) -> Result<RgbaImage, String>,
                ),
                ("legacy", |document: &Document| Ok(legacy_render(document))),
            ] {
                let started = Instant::now();
                for _ in 0..3 {
                    black_box(render_once(black_box(&document)).unwrap());
                }
                eprintln!(
                    "4k {name} {implementation}: {:.3} ms/render (3 renders)",
                    started.elapsed().as_secs_f64() * 1000.0 / 3.0
                );
            }
        }
    }
}
