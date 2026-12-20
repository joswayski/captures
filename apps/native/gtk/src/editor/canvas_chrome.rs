//! Shipping's selection chrome over the screenshot canvas
//! (`ScreenshotEditor.tsx` `drawEditorOverlays`, `hitTestSelectedAnnotation`):
//! the dashed bounds with resize grips, the rotation handle, line/arrow curve
//! dots, the Expand canvas overflow tint, ghost and edge bloom, and the Trim
//! edges hover preview. Geometry comes from `captures_app::editor` /
//! `editor_canvas`; this module only hit tests in document space and paints
//! small Cairo nodes in screen space.
use std::f64::consts::{PI, TAU};

use captures_app::editor::{
    Element, Point, Rect as DocRect, ResizeHandle, TextMeasurer, rotation_angle, rotation_handle,
};
use captures_app::editor_canvas::{
    self, CanvasEdge, CanvasExpandPreview, CanvasTrimPreview, CurveHandle, DROP_EDGE_BAR,
    DROP_SLOT_BORDER_ALPHA, DROP_SLOT_BORDER_WIDTH, DROP_SLOT_FILL_ALPHA, DROP_SLOT_GAP,
    DROP_SLOT_PLUS_ALPHA, DROP_SLOT_PLUS_ARM, DROP_SLOT_PLUS_MIN_SIDE, DROP_SLOT_PLUS_STROKE,
    DROP_SLOT_RADIUS, DROP_TARGET_BORDER_ALPHA, DROP_TARGET_RADIUS, EDGE_BRACKET_ARM,
    EDGE_RAIL_OUTLINE_ALPHA, EDGE_RAIL_THICKNESS, EXPAND_DASH_ALPHA, EXPAND_DASH_ARMED_ALPHA,
    EXPAND_DASH_WIDTH, EXPAND_EXTENSION_ALPHA, EXPAND_EXTENSION_ARMED_ALPHA, EXPAND_GAP_ALPHA,
    TRIM_EDGE_BAR, TRIM_KEEP_ALPHA, TRIM_KEEP_RADIUS, TRIM_KEEP_WIDTH, TRIM_REGION_ALPHA, TRIM_RGB,
};
use captures_app::editor_session::{ImageDropGuide, ImportPlacement};
use gtk::prelude::*;
use gtk::{cairo, gdk, graphene, gsk};

/// Shipping's pointer slop for grips: 10 screen pixels.
pub(super) const HIT_PX: f64 = 10.;
/// Shipping's Shift stop for rotation (`SHAPE_ROTATION_SNAP_DEGREES`).
pub(super) const ROTATION_SNAP_DEGREES: f64 = 15.;

/// A grip under the pointer on the selected layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Hit {
    Rotate,
    Resize(ResizeHandle),
    Curve(CurveHandle),
}

fn is_corner(handle: ResizeHandle) -> bool {
    matches!(
        handle,
        ResizeHandle::Nw | ResizeHandle::Ne | ResizeHandle::Se | ResizeHandle::Sw
    )
}

fn curveable(element: &Element) -> Option<&captures_app::editor::ShapeElement> {
    match element {
        Element::Shape(shape) if editor_canvas::is_curveable(shape) => Some(shape),
        _ => None,
    }
}

/// Shipping `hitTestSelectedAnnotation`: the rotation grip, then corner
/// grips (so shrinking an arrow scales its head too), then curve dots, then
/// edge grips. Locked and hidden layers have no grips.
pub(super) fn hit(
    element: &Element,
    outline: [Point; 4],
    point: Point,
    scale: f64,
    canvas: (f64, f64),
    measure: &mut TextMeasurer<'_>,
) -> Option<Hit> {
    let base = element.base();
    if base.locked || !base.visible {
        return None;
    }
    let radius = HIT_PX / scale;
    if let Some(grip) = rotation_handle(outline, base.rotation(), scale, canvas.0, canvas.1)
        && (point.x - grip.handle.x).hypot(point.y - grip.handle.y) <= grip.hit_radius
    {
        return Some(Hit::Rotate);
    }
    let handle = element
        .resize_handle_at_with(point, radius, measure)
        .ok()
        .flatten();
    if let Some(handle) = handle.filter(|handle| is_corner(*handle)) {
        return Some(Hit::Resize(handle));
    }
    if let Some(shape) = curveable(element)
        && let Some(handle) = editor_canvas::hit_test_curve_handle(shape, point, radius)
    {
        return Some(Hit::Curve(handle));
    }
    // Lines and arrows show corner grips only; their edges belong to the dots.
    handle
        .filter(|_| curveable(element).is_none())
        .map(Hit::Resize)
}

/// Shipping `resizeCursor`: the handle's direction turned with the layer.
pub(super) fn cursor(hit: Hit, rotation: f64) -> &'static str {
    match hit {
        Hit::Rotate => "grab",
        Hit::Curve(CurveHandle::Start | CurveHandle::End) => "move",
        Hit::Curve(_) => "grab",
        Hit::Resize(handle) => {
            let steps = (rotation / (PI / 4.)).round() as i64;
            match (handle as i64 + steps).rem_euclid(8) {
                0 | 4 => "nwse-resize",
                1 | 5 => "ns-resize",
                2 | 6 => "nesw-resize",
                _ => "ew-resize",
            }
        }
    }
}

/// Shipping's hover tips over grips and line/arrow paths.
pub(super) fn hint(
    element: &Element,
    hit: Option<Hit>,
    point: Point,
    scale: f64,
) -> Option<String> {
    if hit == Some(Hit::Rotate) {
        return Some(format!(
            "Drag to rotate. Hold Shift to snap by {ROTATION_SNAP_DEGREES}°"
        ));
    }
    let shape = curveable(element)?;
    editor_canvas::curve_hover_hint(shape, point, HIT_PX / scale).map(str::to_owned)
}

/// The Shift-snapped rotation for a rotate drag, or `None` when unchanged.
pub(super) fn rotation(
    outline: [Point; 4],
    initial: f64,
    start: Point,
    current: Point,
    shift: bool,
) -> Option<f64> {
    let preview = captures_app::editor::preview_rotation(
        outline,
        initial,
        start,
        current,
        shift.then_some(ROTATION_SNAP_DEGREES),
    )?;
    rotation_angle(preview.radians, None)
}

fn cairo_for(snapshot: &gtk::Snapshot, points: &[(f64, f64)], pad: f64) -> Option<cairo::Context> {
    if points.is_empty() {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (x, y) in points {
        x0 = x0.min(*x);
        y0 = y0.min(*y);
        x1 = x1.max(*x);
        y1 = y1.max(*y);
    }
    Some(snapshot.append_cairo(&graphene::Rect::new(
        (x0 - pad) as f32,
        (y0 - pad) as f32,
        (x1 - x0 + 2. * pad) as f32,
        (y1 - y0 + 2. * pad) as f32,
    )))
}

fn source(cr: &cairo::Context, color: gdk::RGBA, alpha: f64) {
    cr.set_source_rgba(
        color.red().into(),
        color.green().into(),
        color.blue().into(),
        f64::from(color.alpha()) * alpha,
    );
}

/// An accent square grip with a white rim, turned with the layer.
fn grip(cr: &cairo::Context, (x, y): (f64, f64), angle: f64, accent: gdk::RGBA) {
    let size = 5.5;
    cr.save().ok();
    cr.translate(x, y);
    cr.rotate(angle);
    cr.rectangle(-size / 2., -size / 2., size, size);
    source(cr, accent, 0.88);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1., 1., 1., 0.9 * 0.88);
    cr.set_line_width(1.1);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn midpoint(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    ((a.0 + b.0) / 2., (a.1 + b.1) / 2.)
}

/// The selected layer's dashed bounds and, when `grips`, its resize grips
/// (corners only on lines and arrows). `outline` is in screen pixels.
pub(super) fn selection(
    snapshot: &gtk::Snapshot,
    outline: &[(f64, f64); 4],
    curve: bool,
    grips: bool,
    accent: gdk::RGBA,
) {
    let axis_aligned =
        (outline[0].1 - outline[1].1).abs() < 1e-3 && (outline[1].0 - outline[2].0).abs() < 1e-3;
    let width = if curve { 1.25 } else { 2. };
    let alpha = if curve { 0.55 } else { 0.9 };
    if axis_aligned {
        // Draw 4 thin edge strips instead of allocating one full-layer Cairo
        // surface (up to 17 MB at 4K/2x) on every frame.
        for index in 0..4 {
            let from = outline[index];
            let to = outline[(index + 1) % 4];
            if let Some(cr) = cairo_for(snapshot, &[from, to], width + 1.) {
                cr.move_to(from.0, from.1);
                cr.line_to(to.0, to.1);
                source(&cr, accent, alpha);
                cr.set_line_width(width);
                cr.set_dash(&[6., 4.], 0.);
                let _ = cr.stroke();
            }
        }
        if !grips {
            return;
        }
        let mut points: Vec<(f64, f64)> = outline.to_vec();
        if !curve {
            for index in 0..4 {
                points.push(midpoint(outline[index], outline[(index + 1) % 4]));
            }
        }
        let fill = gdk::RGBA::new(
            accent.red(),
            accent.green(),
            accent.blue(),
            accent.alpha() * 0.88,
        );
        let rim = gdk::RGBA::new(1., 1., 1., 0.9 * 0.88);
        let size = 5.5_f32;
        for (px, py) in points {
            let bounds =
                graphene::Rect::new(px as f32 - size / 2., py as f32 - size / 2., size, size);
            snapshot.append_color(&fill, &bounds);
            let rim_bounds = graphene::Rect::new(
                px as f32 - (size + 1.1) / 2.,
                py as f32 - (size + 1.1) / 2.,
                size + 1.1,
                size + 1.1,
            );
            snapshot.append_border(
                &gsk::RoundedRect::from_rect(rim_bounds, 0.),
                &[1.1; 4],
                &[rim; 4],
            );
        }
        return;
    }
    let Some(cr) = cairo_for(snapshot, outline, 8.) else {
        return;
    };
    cr.move_to(outline[0].0, outline[0].1);
    for point in &outline[1..] {
        cr.line_to(point.0, point.1);
    }
    cr.close_path();
    source(&cr, accent, alpha);
    cr.set_line_width(width);
    cr.set_dash(&[6., 4.], 0.);
    let _ = cr.stroke();
    cr.set_dash(&[], 0.);
    if !grips {
        return;
    }
    let angle = (outline[1].1 - outline[0].1).atan2(outline[1].0 - outline[0].0);
    let mut points: Vec<(f64, f64)> = outline.to_vec();
    if !curve {
        for index in 0..4 {
            points.push(midpoint(outline[index], outline[(index + 1) % 4]));
        }
    }
    for point in points {
        grip(&cr, point, angle, accent);
    }
}

/// Shipping `drawShapeRotationHandle`: a stem from the bounds to a tinted
/// ring with a small rotate glyph.
pub(super) fn rotation_grip(
    snapshot: &gtk::Snapshot,
    anchor: (f64, f64),
    handle: (f64, f64),
    accent: gdk::RGBA,
) {
    let Some(cr) = cairo_for(snapshot, &[anchor, handle], 12.) else {
        return;
    };
    let radius = 8.;
    let (x, y) = handle;
    cr.arc(x, y, radius, 0., TAU);
    source(&cr, accent, 0.22);
    let _ = cr.fill();
    source(&cr, accent, 1.);
    cr.set_line_width(1.6);
    cr.move_to(anchor.0, anchor.1);
    cr.line_to(x, y);
    let _ = cr.stroke();
    cr.arc(x, y, radius, 0., TAU);
    let _ = cr.stroke();
    cr.set_line_width(1.35);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    let glyph = 3.15;
    cr.arc(x, y, glyph, PI * 0.35, PI * 1.75);
    let _ = cr.stroke();
    let tip = PI * 1.75;
    let (tx, ty) = (x + tip.cos() * glyph, y + tip.sin() * glyph);
    let arrow = 2.15;
    cr.move_to(tx, ty);
    cr.line_to(tx - arrow * 0.85, ty - arrow * 0.15);
    cr.line_to(tx - arrow * 0.1, ty + arrow * 0.9);
    cr.close_path();
    let _ = cr.fill();
}

/// Shipping's line/arrow grips: square endpoints, round control dots (with
/// a dashed stem for a single bend), or three starter dots while straight.
/// Points are in screen pixels.
pub(super) fn curve(
    snapshot: &gtk::Snapshot,
    ends: [(f64, f64); 2],
    controls: &[(f64, f64)],
    starters: &[(f64, f64)],
    angle: f64,
    accent: gdk::RGBA,
) {
    let all: Vec<_> = ends
        .iter()
        .chain(controls)
        .chain(starters)
        .copied()
        .collect();
    let Some(cr) = cairo_for(snapshot, &all, 8.) else {
        return;
    };
    let dot = |point: (f64, f64)| {
        cr.arc(point.0, point.1, 4.5, 0., TAU);
        cr.set_source_rgba(1., 1., 1., 0.94 * 0.82);
        let _ = cr.fill_preserve();
        source(&cr, accent, 0.82);
        cr.set_line_width(1.15);
        let _ = cr.stroke();
    };
    if let [control] = controls {
        let from = midpoint(ends[0], ends[1]);
        source(&cr, accent, 0.45);
        cr.set_line_width(1.15);
        cr.set_dash(&[3., 3.], 0.);
        cr.move_to(from.0, from.1);
        cr.line_to(control.0, control.1);
        let _ = cr.stroke();
        cr.set_dash(&[], 0.);
    }
    for end in ends {
        grip(&cr, end, angle, accent);
    }
    for point in controls.iter().chain(starters) {
        dot(*point);
    }
}

/// The Expand canvas overflow, in screen pixels: a quiet wash over each
/// off-canvas gap and, when `armed` (hovering the action or live-dragging past
/// the edge), a subtle fill over only the newly added canvas strips, dashed
/// connectors on unchanged sides, and crisp bracketed edge rails on crossed
/// sides. `hovered_ms` gently breathes opacity while the action is hovered.
#[allow(clippy::too_many_arguments)]
pub(super) fn expand(
    snapshot: &gtk::Snapshot,
    preview: &CanvasExpandPreview,
    canvas: Option<DocRect>,
    to_screen: &dyn Fn(Point) -> Option<(f64, f64)>,
    armed: bool,
    hovered_ms: Option<f64>,
    accent: gdk::RGBA,
) {
    let rect = |r: DocRect| {
        let a = to_screen(Point { x: r.x, y: r.y })?;
        let b = to_screen(Point {
            x: r.x + r.width,
            y: r.y + r.height,
        })?;
        Some((a.0, a.1, b.0 - a.0, b.1 - a.1))
    };
    let mut gap_wash = accent;
    gap_wash.set_alpha(EXPAND_GAP_ALPHA as f32);
    for gap in preview.gaps.iter().filter_map(|gap| rect(*gap)) {
        let bounds = graphene::Rect::new(gap.0 as f32, gap.1 as f32, gap.2 as f32, gap.3 as f32);
        snapshot.append_color(&gap_wash, &bounds);
    }
    if !armed {
        return;
    }
    let Some((x, y, w, h)) = rect(preview.rect) else {
        return;
    };
    // `expand_ghost_breathe`: calm 0.88 ↔ 1.0 over 1.7 s while hovering Expand.
    let breathe = hovered_ms.map_or(1., |t| 0.88 + 0.12 * (0.5 - 0.5 * (TAU * t / 1_700.).cos()));
    let action_armed = hovered_ms.is_some();
    snapshot.push_opacity(breathe);
    if let Some(canvas) = canvas {
        let mut strip_fill = accent;
        strip_fill.set_alpha(if action_armed {
            EXPAND_EXTENSION_ARMED_ALPHA as f32
        } else {
            EXPAND_EXTENSION_ALPHA as f32
        });
        for strip in editor_canvas::expand_extension_strips(preview.rect, canvas) {
            if let Some((sx, sy, sw, sh)) = rect(strip) {
                snapshot.append_color(
                    &strip_fill,
                    &graphene::Rect::new(sx as f32, sy as f32, sw as f32, sh as f32),
                );
            }
        }
    }
    let dash_alpha = if action_armed {
        EXPAND_DASH_ARMED_ALPHA
    } else {
        EXPAND_DASH_ALPHA
    };
    for (edge, from, to) in [
        (CanvasEdge::Top, (x, y), (x + w, y)),
        (CanvasEdge::Right, (x + w, y), (x + w, y + h)),
        (CanvasEdge::Bottom, (x + w, y + h), (x, y + h)),
        (CanvasEdge::Left, (x, y + h), (x, y)),
    ] {
        if preview.edges.contains(&edge) {
            continue;
        }
        let Some(cr) = cairo_for(snapshot, &[from, to], 4.) else {
            continue;
        };
        source(&cr, accent, dash_alpha);
        cr.set_line_width(EXPAND_DASH_WIDTH);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_dash(&[5., 4.], 0.);
        cr.move_to(from.0, from.1);
        cr.line_to(to.0, to.1);
        let _ = cr.stroke();
    }
    for edge in &preview.edges {
        edge_rail(
            snapshot,
            (x, y, w, h),
            *edge,
            accent,
            EDGE_RAIL_THICKNESS,
            EDGE_BRACKET_ARM,
            EDGE_RAIL_OUTLINE_ALPHA,
        );
    }
    snapshot.pop();
}

/// Crisp solid edge rail along `edge` of `(x, y, w, h)` with a subtle dark
/// contrast backing and optional inward L-corner brackets (`bracket_arm > 0`).
fn edge_rail(
    snapshot: &gtk::Snapshot,
    (x, y, w, h): (f64, f64, f64, f64),
    edge: CanvasEdge,
    color: gdk::RGBA,
    thickness: f64,
    bracket_arm: f64,
    outline_alpha: f64,
) {
    if w <= 0. || h <= 0. {
        return;
    }
    let pts: Vec<(f64, f64)> = match edge {
        CanvasEdge::Top => {
            let arm = if bracket_arm > 0. {
                editor_canvas::edge_bracket_arm(h).min(bracket_arm)
            } else {
                0.
            };
            if arm > 0. {
                vec![(x, y + arm), (x, y), (x + w, y), (x + w, y + arm)]
            } else {
                vec![(x, y), (x + w, y)]
            }
        }
        CanvasEdge::Bottom => {
            let arm = if bracket_arm > 0. {
                editor_canvas::edge_bracket_arm(h).min(bracket_arm)
            } else {
                0.
            };
            if arm > 0. {
                vec![
                    (x, y + h - arm),
                    (x, y + h),
                    (x + w, y + h),
                    (x + w, y + h - arm),
                ]
            } else {
                vec![(x, y + h), (x + w, y + h)]
            }
        }
        CanvasEdge::Left => {
            let arm = if bracket_arm > 0. {
                editor_canvas::edge_bracket_arm(w).min(bracket_arm)
            } else {
                0.
            };
            if arm > 0. {
                vec![(x + arm, y), (x, y), (x, y + h), (x + arm, y + h)]
            } else {
                vec![(x, y), (x, y + h)]
            }
        }
        CanvasEdge::Right => {
            let arm = if bracket_arm > 0. {
                editor_canvas::edge_bracket_arm(w).min(bracket_arm)
            } else {
                0.
            };
            if arm > 0. {
                vec![
                    (x + w - arm, y),
                    (x + w, y),
                    (x + w, y + h),
                    (x + w - arm, y + h),
                ]
            } else {
                vec![(x + w, y), (x + w, y + h)]
            }
        }
    };
    let Some(cr) = cairo_for(snapshot, &pts, thickness + 4.) else {
        return;
    };
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    let trace = |cr: &cairo::Context| {
        cr.move_to(pts[0].0, pts[0].1);
        for &(px, py) in &pts[1..] {
            cr.line_to(px, py);
        }
    };
    if outline_alpha > 0. {
        cr.set_source_rgba(0., 0., 0., outline_alpha * f64::from(color.alpha()));
        cr.set_line_width(thickness + 2.);
        trace(&cr);
        let _ = cr.stroke();
    }
    source(&cr, color, 1.);
    cr.set_line_width(thickness);
    trace(&cr);
    let _ = cr.stroke();
}

/// Trace a rounded rectangle into a Cairo context.
fn rounded_rect(cr: &cairo::Context, (x, y, w, h): (f64, f64, f64, f64), radius: f64) {
    let r = radius.clamp(0., w.min(h) / 2.);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2., 0.);
    cr.arc(x + w - r, y + h - r, r, 0., PI / 2.);
    cr.arc(x + r, y + h - r, r, PI / 2., PI);
    cr.arc(x + r, y + r, r, PI, 3. * PI / 2.);
    cr.close_path();
}

/// Trim edges hover preview, in screen pixels: clean red-tinted discarded
/// margins, a crisp dashed keep outline, and bracketed signal-red cut rails.
pub(super) fn trim(
    snapshot: &gtk::Snapshot,
    preview: &CanvasTrimPreview,
    to_screen: &dyn Fn(Point) -> Option<(f64, f64)>,
) {
    let rect = |r: DocRect| {
        let a = to_screen(Point { x: r.x, y: r.y })?;
        let b = to_screen(Point {
            x: r.x + r.width,
            y: r.y + r.height,
        })?;
        Some((a.0, a.1, b.0 - a.0, b.1 - a.1))
    };
    let [r, g, b] = TRIM_RGB.map(|c| f32::from(c) / 255.);
    let red = |alpha: f64| gdk::RGBA::new(r, g, b, alpha as f32);
    for (_, region) in &preview.regions {
        let Some((x, y, w, h)) = rect(*region) else {
            continue;
        };
        let bounds = graphene::Rect::new(x as f32, y as f32, w as f32, h as f32);
        snapshot.append_color(&red(TRIM_REGION_ALPHA), &bounds);
    }
    let Some((x, y, w, h)) = rect(preview.keep) else {
        return;
    };
    if w > TRIM_KEEP_WIDTH
        && h > TRIM_KEEP_WIDTH
        && let Some(cr) = cairo_for(snapshot, &[(x, y), (x + w, y + h)], 3.)
    {
        let inset = TRIM_KEEP_WIDTH / 2.;
        rounded_rect(
            &cr,
            (x + inset, y + inset, w - 2. * inset, h - 2. * inset),
            (TRIM_KEEP_RADIUS - inset).max(0.),
        );
        source(&cr, red(TRIM_KEEP_ALPHA), 1.);
        cr.set_line_width(TRIM_KEEP_WIDTH);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_dash(&[5., 4.], 0.);
        let _ = cr.stroke();
    }
    let rail_color = red(1.);
    for edge in &preview.edges {
        edge_rail(
            snapshot,
            (x, y, w, h),
            *edge,
            rail_color,
            TRIM_EDGE_BAR,
            EDGE_BRACKET_ARM,
            EDGE_RAIL_OUTLINE_ALPHA,
        );
    }
}

/// Image drop guide, in screen pixels: a subtle frame around the anchor target
/// (keeping screenshot pixels untinted), a crisp insertion rail on the snapped
/// edge, and a rounded dashed drop-zone slot peeking outward with a `+` cue —
/// or the stack light where a stacked image lands.
pub(super) fn drop_guide(
    snapshot: &gtk::Snapshot,
    guide: &ImageDropGuide,
    to_screen: &dyn Fn(Point) -> Option<(f64, f64)>,
    accent: gdk::RGBA,
    radius: f32,
) {
    let rect = |r: DocRect| {
        let a = to_screen(Point { x: r.x, y: r.y })?;
        let b = to_screen(Point {
            x: r.x + r.width,
            y: r.y + r.height,
        })?;
        Some(graphene::Rect::new(
            a.0 as f32,
            a.1 as f32,
            (b.0 - a.0) as f32,
            (b.1 - a.1) as f32,
        ))
    };
    let tint = |alpha: f32| {
        let mut color = accent;
        color.set_alpha(alpha);
        color
    };
    let edge = match guide.placement {
        ImportPlacement::Top => CanvasEdge::Top,
        ImportPlacement::Right => CanvasEdge::Right,
        ImportPlacement::Bottom => CanvasEdge::Bottom,
        ImportPlacement::Left => CanvasEdge::Left,
        ImportPlacement::Stack => {
            if let Some(focus) = rect(guide.focus) {
                stack_light(snapshot, focus, radius);
            }
            return;
        }
    };
    let Some(target) = rect(guide.target) else {
        return;
    };
    let outline = gsk::RoundedRect::from_rect(target, DROP_TARGET_RADIUS as f32);
    snapshot.append_border(
        &outline,
        &[1.; 4],
        &[tint(DROP_TARGET_BORDER_ALPHA as f32); 4],
    );

    let (tx, ty, tw, th) = (
        f64::from(target.x()),
        f64::from(target.y()),
        f64::from(target.width()),
        f64::from(target.height()),
    );
    edge_rail(
        snapshot,
        (tx, ty, tw, th),
        edge,
        accent,
        DROP_EDGE_BAR,
        0.,
        EDGE_RAIL_OUTLINE_ALPHA,
    );

    let across = match edge {
        CanvasEdge::Top | CanvasEdge::Bottom => th,
        CanvasEdge::Left | CanvasEdge::Right => tw,
    };
    let depth = editor_canvas::drop_slot_depth(across);
    if depth <= 0. {
        return;
    }
    let gap = DROP_SLOT_GAP;
    let (sx, sy, sw, sh) = match edge {
        CanvasEdge::Top => (tx, ty - gap - depth, tw, depth),
        CanvasEdge::Bottom => (tx, ty + th + gap, tw, depth),
        CanvasEdge::Left => (tx - gap - depth, ty, depth, th),
        CanvasEdge::Right => (tx + tw + gap, ty, depth, th),
    };
    if sw <= 1. || sh <= 1. {
        return;
    }
    let slot_radius = DROP_SLOT_RADIUS.min(sw.min(sh) / 2.);
    let slot_bounds = graphene::Rect::new(sx as f32, sy as f32, sw as f32, sh as f32);
    let slot_rounded = gsk::RoundedRect::from_rect(slot_bounds, slot_radius as f32);
    snapshot.push_rounded_clip(&slot_rounded);
    snapshot.append_color(&tint(DROP_SLOT_FILL_ALPHA as f32), &slot_bounds);
    snapshot.pop();

    if let Some(cr) = cairo_for(snapshot, &[(sx, sy), (sx + sw, sy + sh)], 3.) {
        let inset = DROP_SLOT_BORDER_WIDTH / 2.;
        if sw > DROP_SLOT_BORDER_WIDTH && sh > DROP_SLOT_BORDER_WIDTH {
            rounded_rect(
                &cr,
                (sx + inset, sy + inset, sw - 2. * inset, sh - 2. * inset),
                (slot_radius - inset).max(0.),
            );
            source(&cr, accent, DROP_SLOT_BORDER_ALPHA);
            cr.set_line_width(DROP_SLOT_BORDER_WIDTH);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_dash(&[5., 4.], 0.);
            let _ = cr.stroke();
        }
        if sw.min(sh) >= DROP_SLOT_PLUS_MIN_SIDE {
            let (cx, cy) = (sx + sw / 2., sy + sh / 2.);
            source(&cr, accent, DROP_SLOT_PLUS_ALPHA);
            cr.set_line_width(DROP_SLOT_PLUS_STROKE);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_dash(&[], 0.);
            cr.move_to(cx - DROP_SLOT_PLUS_ARM, cy);
            cr.line_to(cx + DROP_SLOT_PLUS_ARM, cy);
            cr.move_to(cx, cy - DROP_SLOT_PLUS_ARM);
            cr.line_to(cx, cy + DROP_SLOT_PLUS_ARM);
            let _ = cr.stroke();
        }
    }
}

/// `StackDropLight`: a warm pool, a contact shadow and a thin white rim on
/// the footprint a stacked image will cover.
fn stack_light(snapshot: &gtk::Snapshot, focus: graphene::Rect, radius: f32) {
    let (w, h) = (focus.width(), focus.height());
    // `.screenshot-drop-snap-stack-pool`: inset -48% -62% -72% -62%, an
    // ellipse at 50% 40% at .86 opacity.
    let pool = graphene::Rect::new(
        focus.x() - 0.62 * w,
        focus.y() - 0.48 * h,
        2.24 * w,
        2.2 * h,
    );
    let warm = |alpha: f32| gdk::RGBA::new(1., 0.957, 0.894, alpha * 0.86);
    snapshot.append_radial_gradient(
        &pool,
        &graphene::Point::new(pool.x() + pool.width() / 2., pool.y() + pool.height() * 0.4),
        pool.width() / 2. * std::f32::consts::SQRT_2,
        pool.height() / 2. * std::f32::consts::SQRT_2,
        0.,
        1.,
        &[
            gsk::ColorStop::new(0., gdk::RGBA::new(1., 0.98, 0.941, 0.3 * 0.86)),
            gsk::ColorStop::new(0.34, warm(0.14)),
            gsk::ColorStop::new(0.56, warm(0.05)),
            gsk::ColorStop::new(0.74, warm(0.)),
        ],
    );
    let plate = gsk::RoundedRect::from_rect(focus, radius);
    // `.screenshot-drop-snap-stack-shadow` at .94 opacity.
    for (y, blur, alpha) in [
        (2., 4., 0.2),
        (8., 18., 0.3),
        (18., 40., 0.24),
        (28., 56., 0.12),
    ] {
        let shadow = gdk::RGBA::new(0., 0., 0., alpha * 0.94);
        snapshot.append_outset_shadow(&plate, &shadow, 0., y, 0., blur);
    }
    // `.screenshot-drop-snap-stack-rim` at .9 opacity.
    let white = |alpha: f32| gdk::RGBA::new(1., 1., 1., alpha * 0.9);
    snapshot.append_outset_shadow(&plate, &white(0.1), 0., 0., 0., 10.);
    snapshot.append_outset_shadow(&plate, &white(0.36), 0., 0., 1., 0.);
    snapshot.append_inset_shadow(&plate, &white(0.08), 0., 0., 1., 0.);
}
