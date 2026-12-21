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
    self, CanvasEdge, CanvasExpandPreview, CanvasTrimPreview, CurveHandle,
    DROP_TARGET_BORDER_ALPHA, DROP_TARGET_RADIUS, EXPAND_DASH_ALPHA, EXPAND_DASH_ARMED_ALPHA,
    EXPAND_DASH_WIDTH, EXPAND_EXTENSION_ALPHA, EXPAND_EXTENSION_ARMED_ALPHA, EXPAND_GAP_ALPHA,
    HORIZON_EXPAND_DEPTH, HORIZON_PARTICLE_COUNT, HORIZON_TRIM_DEPTH, TRIM_KEEP_ALPHA,
    TRIM_KEEP_RADIUS, TRIM_KEEP_WIDTH, TRIM_REGION_ALPHA, TRIM_RGB,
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
/// connectors on unchanged sides, and Interstellar photon-horizon edge light
/// with glowing accretion embers on crossed sides.
#[allow(clippy::too_many_arguments)]
pub(super) fn expand(
    snapshot: &gtk::Snapshot,
    preview: &CanvasExpandPreview,
    canvas: Option<DocRect>,
    to_screen: &dyn Fn(Point) -> Option<(f64, f64)>,
    armed: bool,
    hovered_ms: Option<f64>,
    elapsed_s: f64,
    accent: gdk::RGBA,
    dark: bool,
    reduced_motion: bool,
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
        horizon_edge(
            snapshot,
            (x, y, w, h),
            *edge,
            accent,
            HORIZON_EXPAND_DEPTH,
            if action_armed { 1. } else { 0.92 },
            elapsed_s,
            dark,
            reduced_motion,
            true,
        );
    }
    snapshot.pop();
}

/// Interstellar photon-horizon optical edge effect: layered elliptical coronas
/// fading smoothly into the surrounding dark/light well, a tapered optical
/// plasma sheath, a razor-hot incandescent core filament, and fine
/// radial-gradient accretion embers drifting outward along curved trajectories.
#[allow(clippy::too_many_arguments)]
fn horizon_edge(
    snapshot: &gtk::Snapshot,
    (x, y, w, h): (f64, f64, f64, f64),
    edge: CanvasEdge,
    color: gdk::RGBA,
    depth: f64,
    intensity: f64,
    elapsed_s: f64,
    dark: bool,
    reduced_motion: bool,
    particles: bool,
) {
    let len = match edge {
        CanvasEdge::Top | CanvasEdge::Bottom => w,
        CanvasEdge::Left | CanvasEdge::Right => h,
    };
    if w <= 1. || h <= 1. || len <= 1. || depth <= 1. || intensity <= 0.001 {
        return;
    }
    let half = len * 0.5;
    let overhang = half * 0.25 + 12.;
    let out_pad = depth * 1.28 + 12.;
    let in_pad = 12.;
    let bounds = match edge {
        CanvasEdge::Top => graphene::Rect::new(
            (x - overhang) as f32,
            (y - out_pad) as f32,
            (w + 2. * overhang) as f32,
            (out_pad + in_pad) as f32,
        ),
        CanvasEdge::Bottom => graphene::Rect::new(
            (x - overhang) as f32,
            (y + h - in_pad) as f32,
            (w + 2. * overhang) as f32,
            (out_pad + in_pad) as f32,
        ),
        CanvasEdge::Left => graphene::Rect::new(
            (x - out_pad) as f32,
            (y - overhang) as f32,
            (out_pad + in_pad) as f32,
            (h + 2. * overhang) as f32,
        ),
        CanvasEdge::Right => graphene::Rect::new(
            (x + w - in_pad) as f32,
            (y - overhang) as f32,
            (out_pad + in_pad) as f32,
            (h + 2. * overhang) as f32,
        ),
    };
    let cr = snapshot.append_cairo(&bounds);
    let pal = editor_canvas::horizon_palette(
        [
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
        ],
        dark,
    );
    let breathe = if reduced_motion {
        1.
    } else {
        0.92 + 0.08 * (elapsed_s * TAU / 2.2).sin()
    };
    let strength = (intensity * breathe).clamp(0., 1.);
    let alpha_scale = if dark { 1. } else { 0.88 };

    // Transform into edge-local coordinates: edge spans [-half, +half] on X,
    // outward points along +Y.
    let _ = cr.save();
    match edge {
        CanvasEdge::Top => {
            cr.translate(x + w / 2., y);
            cr.scale(1., -1.);
        }
        CanvasEdge::Bottom => {
            cr.translate(x + w / 2., y + h);
        }
        CanvasEdge::Right => {
            cr.translate(x + w, y + h / 2.);
            cr.rotate(-PI / 2.);
        }
        CanvasEdge::Left => {
            cr.translate(x, y + h / 2.);
            cr.rotate(PI / 2.);
        }
    }

    let draw_ellipse = |rx: f64, ry: f64, offset_y: f64, stops: &[(f64, [f64; 3], f64)]| {
        if rx <= 0.5 || ry <= 0.5 {
            return;
        }
        let _ = cr.save();
        cr.translate(0., offset_y);
        cr.scale(rx, ry);
        let grad = cairo::RadialGradient::new(0., 0., 0., 0., 0., 1.);
        for &(pos, rgb, a) in stops {
            grad.add_color_stop_rgba(pos, rgb[0], rgb[1], rgb[2], a.clamp(0., 1.));
        }
        let _ = cr.set_source(&grad);
        cr.arc(0., 0., 1., 0., TAU);
        let _ = cr.fill();
        let _ = cr.restore();
    };

    // 1-3. Layered elliptical optical coronas clipped to the outward half-plane.
    let _ = cr.save();
    cr.rectangle(-half * 1.22, -3., len * 1.22, depth * 1.25 + 3.);
    cr.clip();
    cr.set_operator(if dark {
        cairo::Operator::Add
    } else {
        cairo::Operator::Over
    });
    draw_ellipse(
        half * 1.15,
        depth * 1.15,
        0.,
        &[
            (0.00, pal.bright, 0.36 * strength * alpha_scale),
            (0.22, pal.mid, 0.22 * strength * alpha_scale),
            (0.48, pal.mid, 0.095 * strength * alpha_scale),
            (0.74, pal.deep, 0.03 * strength * alpha_scale),
            (1.00, pal.deep, 0.),
        ],
    );
    draw_ellipse(
        half * 1.02,
        depth * 0.44,
        0.,
        &[
            (0.00, pal.hot, 0.46 * strength * alpha_scale),
            (0.25, pal.bright, 0.28 * strength * alpha_scale),
            (0.58, pal.mid, 0.08 * strength * alpha_scale),
            (1.00, pal.mid, 0.),
        ],
    );
    draw_ellipse(
        half * 0.88,
        depth * 0.16,
        2.,
        &[
            (0.00, pal.hot, 0.55 * strength * alpha_scale),
            (0.35, pal.bright, 0.22 * strength * alpha_scale),
            (0.72, pal.mid, 0.05 * strength * alpha_scale),
            (1.00, pal.mid, 0.),
        ],
    );
    let _ = cr.restore();

    // 4. Tapered optical sheath + razor-hot incandescent core filament.
    let _ = cr.save();
    cr.rectangle(-half, -5., len, 13.);
    cr.clip();
    cr.set_operator(if dark {
        cairo::Operator::Add
    } else {
        cairo::Operator::Over
    });
    let sheath = cairo::LinearGradient::new(0., -5., 0., 8.);
    sheath.add_color_stop_rgba(0.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.);
    sheath.add_color_stop_rgba(
        0.34,
        pal.bright[0],
        pal.bright[1],
        pal.bright[2],
        0.42 * strength,
    );
    sheath.add_color_stop_rgba(0.44, pal.hot[0], pal.hot[1], pal.hot[2], 0.72 * strength);
    sheath.add_color_stop_rgba(
        0.58,
        pal.bright[0],
        pal.bright[1],
        pal.bright[2],
        0.32 * strength,
    );
    sheath.add_color_stop_rgba(1.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.);

    let taper = cairo::LinearGradient::new(-half, 0., half, 0.);
    taper.add_color_stop_rgba(0.00, 0., 0., 0., 0.);
    taper.add_color_stop_rgba(0.08, 0., 0., 0., 0.65);
    taper.add_color_stop_rgba(0.25, 0., 0., 0., 1.);
    taper.add_color_stop_rgba(0.75, 0., 0., 0., 1.);
    taper.add_color_stop_rgba(0.92, 0., 0., 0., 0.65);
    taper.add_color_stop_rgba(1.00, 0., 0., 0., 0.);
    let _ = cr.set_source(&sheath);
    let _ = cr.mask(&taper);
    let _ = cr.restore();

    cr.set_operator(cairo::Operator::Over);
    cr.set_line_cap(cairo::LineCap::Round);
    if !dark {
        let rim = cairo::LinearGradient::new(-half, 0., half, 0.);
        rim.add_color_stop_rgba(0.00, pal.deep[0], pal.deep[1], pal.deep[2], 0.);
        rim.add_color_stop_rgba(0.10, pal.deep[0], pal.deep[1], pal.deep[2], 0.45 * strength);
        rim.add_color_stop_rgba(0.90, pal.deep[0], pal.deep[1], pal.deep[2], 0.45 * strength);
        rim.add_color_stop_rgba(1.00, pal.deep[0], pal.deep[1], pal.deep[2], 0.);
        let _ = cr.set_source(&rim);
        cr.set_line_width(3.);
        cr.move_to(-half, 0.);
        cr.line_to(half, 0.);
        let _ = cr.stroke();
    }
    let core = cairo::LinearGradient::new(-half, 0., half, 0.);
    core.add_color_stop_rgba(0.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.);
    core.add_color_stop_rgba(
        0.07,
        pal.bright[0],
        pal.bright[1],
        pal.bright[2],
        0.85 * strength,
    );
    core.add_color_stop_rgba(0.28, pal.hot[0], pal.hot[1], pal.hot[2], 0.98 * strength);
    core.add_color_stop_rgba(0.50, 1., 0.995, 0.98, strength);
    core.add_color_stop_rgba(0.72, pal.hot[0], pal.hot[1], pal.hot[2], 0.98 * strength);
    core.add_color_stop_rgba(
        0.93,
        pal.bright[0],
        pal.bright[1],
        pal.bright[2],
        0.85 * strength,
    );
    core.add_color_stop_rgba(1.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.);
    let _ = cr.set_source(&core);
    cr.set_line_width(1.8);
    cr.move_to(-half, 0.);
    cr.line_to(half, 0.);
    let _ = cr.stroke();

    // 5. Fine glowing accretion embers drifting outward along curved paths.
    if particles && !reduced_motion {
        cr.set_operator(if dark {
            cairo::Operator::Add
        } else {
            cairo::Operator::Over
        });
        for index in 0..HORIZON_PARTICLE_COUNT {
            let Some(pose) =
                editor_canvas::horizon_particle_pose(index, elapsed_s, len, depth, intensity, dark)
            else {
                continue;
            };
            let grad = cairo::RadialGradient::new(
                pose.along,
                pose.outward,
                0.,
                pose.along,
                pose.outward,
                pose.radius,
            );
            if dark {
                grad.add_color_stop_rgba(0.00, 1., 0.995, 0.97, pose.alpha);
                grad.add_color_stop_rgba(
                    0.24,
                    pal.hot[0],
                    pal.hot[1],
                    pal.hot[2],
                    pose.alpha * 0.75,
                );
                grad.add_color_stop_rgba(
                    0.52,
                    pal.mid[0],
                    pal.mid[1],
                    pal.mid[2],
                    pose.alpha * 0.26,
                );
                grad.add_color_stop_rgba(1.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.);
            } else {
                grad.add_color_stop_rgba(0.00, pal.hot[0], pal.hot[1], pal.hot[2], pose.alpha);
                grad.add_color_stop_rgba(
                    0.28,
                    pal.mid[0],
                    pal.mid[1],
                    pal.mid[2],
                    pose.alpha * 0.82,
                );
                grad.add_color_stop_rgba(
                    0.58,
                    pal.deep[0],
                    pal.deep[1],
                    pal.deep[2],
                    pose.alpha * 0.26,
                );
                grad.add_color_stop_rgba(1.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.);
            }
            let _ = cr.set_source(&grad);
            cr.arc(pose.along, pose.outward, pose.radius, 0., TAU);
            let _ = cr.fill();
        }
    }
    let _ = cr.restore();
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
/// margins, a crisp dashed keep outline, and crimson photon-horizon cut edges.
pub(super) fn trim(
    snapshot: &gtk::Snapshot,
    preview: &CanvasTrimPreview,
    to_screen: &dyn Fn(Point) -> Option<(f64, f64)>,
    elapsed_s: f64,
    dark: bool,
    reduced_motion: bool,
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
    let crimson = red(1.);
    for edge in &preview.edges {
        horizon_edge(
            snapshot,
            (x, y, w, h),
            *edge,
            crimson,
            HORIZON_TRIM_DEPTH,
            0.95,
            elapsed_s,
            dark,
            reduced_motion,
            true,
        );
    }
}

/// Image drop guide, in screen pixels: a subtle frame around the anchor target
/// (keeping screenshot pixels untinted) and an Interstellar photon-horizon edge
/// corona with glowing accretion embers radiating outward into the drop zone —
/// or the redesigned photon landing frame where a stacked image lands on top.
#[allow(clippy::too_many_arguments)]
pub(super) fn drop_guide(
    snapshot: &gtk::Snapshot,
    guide: &ImageDropGuide,
    drag_preview: Option<graphene::Rect>,
    to_screen: &dyn Fn(Point) -> Option<(f64, f64)>,
    accent: gdk::RGBA,
    elapsed_s: f64,
    dark: bool,
    reduced_motion: bool,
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
            if let Some(preview) = drag_preview.filter(|r| r.width() > 2. && r.height() > 2.) {
                stack_landing(
                    snapshot,
                    preview,
                    accent,
                    elapsed_s,
                    dark,
                    reduced_motion,
                    true,
                );
            } else if let Some(focus) = rect(guide.focus) {
                stack_landing(
                    snapshot,
                    focus,
                    accent,
                    elapsed_s,
                    dark,
                    reduced_motion,
                    false,
                );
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
    let across = match edge {
        CanvasEdge::Top | CanvasEdge::Bottom => th,
        CanvasEdge::Left | CanvasEdge::Right => tw,
    };
    let depth = editor_canvas::drop_horizon_depth(across);
    horizon_edge(
        snapshot,
        (tx, ty, tw, th),
        edge,
        accent,
        depth,
        1.,
        elapsed_s,
        dark,
        reduced_motion,
        true,
    );
}

/// Redesigned "Place on top" landing frame: crystal-clear interior with an
/// even-odd outside-only feathered shadow and photon corona, luminous
/// contrast-backed perimeter border, four incandescent corner brackets, and
/// fine drifting perimeter accretion embers. When `hugging_drag` is true,
/// `focus` is the live dragged preview rectangle itself, so the border and
/// corner brackets wrap tightly outside its perimeter without an interior veil.
fn stack_landing(
    snapshot: &gtk::Snapshot,
    focus: graphene::Rect,
    accent: gdk::RGBA,
    elapsed_s: f64,
    dark: bool,
    reduced_motion: bool,
    hugging_drag: bool,
) {
    let (fx, fy, fw, fh) = (
        f64::from(focus.x()),
        f64::from(focus.y()),
        f64::from(focus.width()),
        f64::from(focus.height()),
    );
    if fw <= 2. || fh <= 2. {
        return;
    }
    let pad = 64.;
    let bounds = graphene::Rect::new(
        (fx - pad) as f32,
        (fy - pad) as f32,
        (fw + 2. * pad) as f32,
        (fh + 2. * pad) as f32,
    );
    let cr = snapshot.append_cairo(&bounds);
    let pal = editor_canvas::horizon_palette(
        [
            f64::from(accent.red()),
            f64::from(accent.green()),
            f64::from(accent.blue()),
        ],
        dark,
    );
    let breathe = if reduced_motion {
        1.
    } else {
        0.94 + 0.06 * (elapsed_s * TAU / 2.2).sin()
    };
    let max_r = if hugging_drag { 2. } else { 10. };
    let r = (fw.min(fh) * 0.25).min(max_r);
    let (cx, cy) = (fx + fw / 2., fy + fh / 2.);

    // 1-2. Outside-only feathered shadow + dual photon coronas (even-odd cutout).
    let _ = cr.save();
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    cr.rectangle(fx - pad, fy - pad, fw + 2. * pad, fh + 2. * pad);
    rounded_rect(&cr, (fx, fy, fw, fh), r);
    cr.clip();
    cr.set_fill_rule(cairo::FillRule::Winding);

    let draw_ellipse = |ex: f64, ey: f64, rx: f64, ry: f64, stops: &[(f64, [f64; 3], f64)]| {
        if rx <= 0.5 || ry <= 0.5 {
            return;
        }
        let _ = cr.save();
        cr.translate(ex, ey);
        cr.scale(rx, ry);
        let grad = cairo::RadialGradient::new(0., 0., 0., 0., 0., 1.);
        for &(pos, rgb, a) in stops {
            grad.add_color_stop_rgba(pos, rgb[0], rgb[1], rgb[2], a.clamp(0., 1.));
        }
        let _ = cr.set_source(&grad);
        cr.arc(0., 0., 1., 0., TAU);
        let _ = cr.fill();
        let _ = cr.restore();
    };

    draw_ellipse(
        cx,
        cy + 5.,
        fw * 0.62 + 24.,
        fh * 0.62 + 24.,
        &[
            (0.35, [0., 0., 0.], if dark { 0.22 } else { 0.16 }),
            (0.65, [0., 0., 0.], if dark { 0.10 } else { 0.07 }),
            (1.00, [0., 0., 0.], 0.),
        ],
    );

    cr.set_operator(if dark {
        cairo::Operator::Add
    } else {
        cairo::Operator::Over
    });
    draw_ellipse(
        cx,
        cy,
        fw * 0.62 + 34.,
        fh * 0.62 + 34.,
        &[
            (0.45, pal.bright, 0.34 * breathe),
            (0.65, pal.mid, 0.18 * breathe),
            (0.85, pal.mid, 0.05 * breathe),
            (1.00, pal.mid, 0.),
        ],
    );
    draw_ellipse(
        cx,
        cy,
        fw * 0.55 + 14.,
        fh * 0.55 + 14.,
        &[
            (0.45, pal.hot, 0.38 * breathe),
            (0.72, pal.bright, 0.24 * breathe),
            (0.90, pal.mid, 0.06 * breathe),
            (1.00, pal.mid, 0.),
        ],
    );
    let _ = cr.restore();

    // 3. Whisper-clean translucent landing surface inside fallback focus only
    // (when hugging a live dragged thumbnail, the thumbnail itself fills the interior).
    if !hugging_drag {
        let _ = cr.save();
        rounded_rect(&cr, (fx, fy, fw, fh), r);
        let veil = cairo::LinearGradient::new(fx, fy, fx, fy + fh);
        veil.add_color_stop_rgba(
            0.00,
            pal.hot[0],
            pal.hot[1],
            pal.hot[2],
            if dark { 0.09 } else { 0.07 },
        );
        veil.add_color_stop_rgba(
            0.40,
            pal.mid[0],
            pal.mid[1],
            pal.mid[2],
            if dark { 0.03 } else { 0.04 },
        );
        veil.add_color_stop_rgba(1.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.06);
        let _ = cr.set_source(&veil);
        let _ = cr.fill();
        let _ = cr.restore();
    }

    // 4. Sleek contrast-backed luminous perimeter frame (outset when hugging a live drag image
    // so the floating OS drag preview never covers the glowing border or corner brackets).
    let (sx, sy, sw, sh) = if hugging_drag {
        (fx - 1., fy - 1., fw + 2., fh + 2.)
    } else {
        (fx + 0.5, fy + 0.5, fw - 1., fh - 1.)
    };
    let sr = if hugging_drag {
        (r + 1.).min(sw.min(sh) * 0.25)
    } else {
        (r - 0.5).max(0.)
    };
    let _ = cr.save();
    rounded_rect(&cr, (sx, sy, sw, sh), sr);
    cr.set_source_rgba(0., 0., 0., 0.16);
    cr.set_line_width(if hugging_drag { 2.6 } else { 2.4 });
    let _ = cr.stroke();
    rounded_rect(&cr, (sx, sy, sw, sh), sr);
    let border = cairo::LinearGradient::new(sx, sy, sx, sy + sh);
    if dark {
        border.add_color_stop_rgba(0.00, pal.hot[0], pal.hot[1], pal.hot[2], 0.95 * breathe);
        border.add_color_stop_rgba(
            0.45,
            pal.bright[0],
            pal.bright[1],
            pal.bright[2],
            0.82 * breathe,
        );
        border.add_color_stop_rgba(1.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.72 * breathe);
    } else {
        border.add_color_stop_rgba(0.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.92 * breathe);
        border.add_color_stop_rgba(
            1.00,
            pal.mid[0] * 0.82,
            pal.mid[1] * 0.82,
            pal.mid[2] * 0.82,
            0.85 * breathe,
        );
    }
    let _ = cr.set_source(&border);
    cr.set_line_width(if hugging_drag { 1.6 } else { 1.5 });
    let _ = cr.stroke();
    let _ = cr.restore();

    // 5. Four crisp illuminated corner brackets.
    let arm = (sw.min(sh) * 0.25).min(14.);
    let br = if dark {
        pal.hot
    } else {
        [pal.mid[0] * 0.78, pal.mid[1] * 0.78, pal.mid[2] * 0.78]
    };
    let _ = cr.save();
    cr.set_source_rgba(br[0], br[1], br[2], 0.98 * breathe);
    cr.set_line_width(if hugging_drag { 2.4 } else { 2.2 });
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    // Top-left
    cr.move_to(sx, sy + arm);
    cr.line_to(sx, sy + sr);
    cr.arc(sx + sr, sy + sr, sr, PI, 3. * PI / 2.);
    cr.line_to(sx + arm, sy);
    let _ = cr.stroke();
    // Top-right
    cr.move_to(sx + sw - arm, sy);
    cr.line_to(sx + sw - sr, sy);
    cr.arc(sx + sw - sr, sy + sr, sr, -PI / 2., 0.);
    cr.line_to(sx + sw, sy + arm);
    let _ = cr.stroke();
    // Bottom-right
    cr.move_to(sx + sw, sy + sh - arm);
    cr.line_to(sx + sw, sy + sh - sr);
    cr.arc(sx + sw - sr, sy + sh - sr, sr, 0., PI / 2.);
    cr.line_to(sx + sw - arm, sy + sh);
    let _ = cr.stroke();
    // Bottom-left
    cr.move_to(sx + arm, sy + sh);
    cr.line_to(sx + sr, sy + sh);
    cr.arc(sx + sr, sy + sh - sr, sr, PI / 2., PI);
    cr.line_to(sx, sy + sh - arm);
    let _ = cr.stroke();
    let _ = cr.restore();

    // 6. Drifting perimeter accretion embers.
    if !reduced_motion {
        let _ = cr.save();
        cr.set_operator(if dark {
            cairo::Operator::Add
        } else {
            cairo::Operator::Over
        });
        let doc_focus = DocRect {
            x: fx,
            y: fy,
            width: fw,
            height: fh,
        };
        for index in 0..editor_canvas::HORIZON_STACK_PARTICLE_COUNT {
            let Some(pose) =
                editor_canvas::horizon_stack_particle_pose(index, elapsed_s, doc_focus, dark)
            else {
                continue;
            };
            let grad = cairo::RadialGradient::new(pose.x, pose.y, 0., pose.x, pose.y, pose.radius);
            if dark {
                grad.add_color_stop_rgba(0.00, 1., 0.995, 0.97, pose.alpha);
                grad.add_color_stop_rgba(
                    0.28,
                    pal.hot[0],
                    pal.hot[1],
                    pal.hot[2],
                    pose.alpha * 0.75,
                );
                grad.add_color_stop_rgba(
                    0.60,
                    pal.mid[0],
                    pal.mid[1],
                    pal.mid[2],
                    pose.alpha * 0.25,
                );
                grad.add_color_stop_rgba(1.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.);
            } else {
                grad.add_color_stop_rgba(0.00, pal.hot[0], pal.hot[1], pal.hot[2], pose.alpha);
                grad.add_color_stop_rgba(
                    0.32,
                    pal.mid[0],
                    pal.mid[1],
                    pal.mid[2],
                    pose.alpha * 0.82,
                );
                grad.add_color_stop_rgba(
                    0.65,
                    pal.deep[0],
                    pal.deep[1],
                    pal.deep[2],
                    pose.alpha * 0.24,
                );
                grad.add_color_stop_rgba(1.00, pal.mid[0], pal.mid[1], pal.mid[2], 0.);
            }
            let _ = cr.set_source(&grad);
            cr.arc(pose.x, pose.y, pose.radius, 0., TAU);
            let _ = cr.fill();
        }
        let _ = cr.restore();
    }
}
