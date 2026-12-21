//! Screenshot-editor canvas interactions shared by the native hosts.
//!
//! Ports the shipping editor's (`apps/desktop/ui/src/lib/screenshotEditor.ts`)
//! "Expand canvas" overflow geometry and line/arrow curve editing. Hosts own
//! pointer state, hover chrome and painting; these functions own the geometry,
//! copy and document transactions so AppKit and wgpu cannot drift.

use serde::{Deserialize, Serialize};

use crate::editor::{
    Document, Element, Point, Rect, ShapeElement, TextMeasurer, rect_center, rotate_point,
    sample_controlled_path, shape_selection_bounds,
};

/// Shipping `.screenshot-canvas-expand-action` label.
pub const EXPAND_CANVAS: &str = "Expand canvas";
/// Screen-pixel distance of the Expand canvas action outside the canvas edge.
pub const EXPAND_ACTION_INSET: f64 = 22.;
/// Screen pixels between an overflowing layer's far side and the Expand
/// canvas action, so the action never covers the layer or its grips.
pub const EXPAND_ACTION_GAP: f64 = 12.;
/// Interstellar / photon-horizon canvas-edge light metrics shared by Expand
/// canvas, Image drop, and Trim edges: an incandescent white-tinted core
/// filament fading outward through layered elliptical optical coronas and
/// drifting accretion embers.
pub const HORIZON_DROP_DEPTH: f64 = 92.;
pub const HORIZON_DROP_MIN_DEPTH: f64 = 44.;
pub const HORIZON_DROP_FRACTION: f64 = 0.42;
pub const HORIZON_EXPAND_DEPTH: f64 = 68.;
pub const HORIZON_TRIM_DEPTH: f64 = 74.;
pub const HORIZON_PARTICLE_COUNT: usize = 34;

/// Translucent accent wash on the overflowing portion of a layer.
pub const EXPAND_GAP_ALPHA: f64 = 0.07;
/// Quiet accent fill inside the newly added canvas strips outside the
/// existing canvas (live drag vs. hovering the Expand canvas action).
pub const EXPAND_EXTENSION_ALPHA: f64 = 0.04;
pub const EXPAND_EXTENSION_ARMED_ALPHA: f64 = 0.075;
/// Dashed perimeter of the grown canvas on non-expanded sides.
pub const EXPAND_DASH_WIDTH: f64 = 1.25;
pub const EXPAND_DASH_ALPHA: f64 = 0.36;
pub const EXPAND_DASH_ARMED_ALPHA: f64 = 0.54;

/// Blackbody-inspired luminous color ramp derived from any theme accent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HorizonPalette {
    /// White-hot core filament.
    pub hot: [f64; 3],
    /// Vibrant inner plasma corona.
    pub bright: [f64; 3],
    /// True theme accent mid-glow.
    pub mid: [f64; 3],
    /// Atmospheric outer tail (deepened in dark mode, pure accent in light mode).
    pub deep: [f64; 3],
}

fn mix_rgb(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Build the incandescent photon-horizon palette from normalized sRGB `accent`.
#[must_use]
pub fn horizon_palette(accent: [f64; 3], dark: bool) -> HorizonPalette {
    let warm_white = [1., 0.99, 0.96];
    let soft_white = [1., 0.98, 0.94];
    HorizonPalette {
        hot: mix_rgb(accent, warm_white, if dark { 0.84 } else { 0.65 }),
        bright: mix_rgb(accent, soft_white, if dark { 0.36 } else { 0.16 }),
        mid: accent,
        deep: if dark {
            mix_rgb(accent, [0., 0., 0.], 0.24)
        } else {
            accent
        },
    }
}

/// One accretion ember's position and size in edge-local coordinates:
/// `along` is signed offset from the edge midpoint (`[-L/2, +L/2]`),
/// `outward` is perpendicular distance outward from the edge (`> 0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HorizonParticlePose {
    pub along: f64,
    pub outward: f64,
    pub radius: f64,
    pub alpha: f64,
}

fn horizon_hash(n: u32) -> f64 {
    let mut x = n.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    x = ((x >> ((x >> 28) + 4)) ^ x).wrapping_mul(277_803_737);
    x = (x >> 22) ^ x;
    f64::from(x) / 4_294_967_296.
}

/// Evaluate particle `index` (`0..HORIZON_PARTICLE_COUNT`) at `elapsed_s`
/// seconds for an edge of screen length `edge_len` and aura `depth`.
#[must_use]
pub fn horizon_particle_pose(
    index: usize,
    elapsed_s: f64,
    edge_len: f64,
    depth: f64,
    intensity: f64,
    dark: bool,
) -> Option<HorizonParticlePose> {
    if !elapsed_s.is_finite() || edge_len <= 1. || depth <= 1. || intensity <= 0.001 {
        return None;
    }
    let i = index as u32;
    let u1 = horizon_hash(i.wrapping_mul(17).wrapping_add(3));
    let u2 = horizon_hash(i.wrapping_mul(31).wrapping_add(7));
    // Triangular bell concentration toward the luminous center of the horizon.
    let centered = (u1 + u2 - 1.) * 0.94;
    let duration = 1.6 + horizon_hash(i.wrapping_mul(43).wrapping_add(11)) * 1.9;
    let phase = (elapsed_s.max(0.) + horizon_hash(i.wrapping_mul(59).wrapping_add(19)) * duration)
        .rem_euclid(duration)
        / duration;
    let moved = 1. - (1. - phase).powf(2.1);
    let edge_falloff = (centered * std::f64::consts::FRAC_PI_2).cos().max(0.35);
    let travel =
        depth * (0.45 + horizon_hash(i.wrapping_mul(71).wrapping_add(23)) * 0.72) * edge_falloff;
    let outward = 2. + travel * moved;
    let drift_dir = (if centered >= 0. { 1. } else { -1. }) * (0.4 + 0.6 * centered.abs());
    let sway = (phase * std::f64::consts::PI * 1.5
        + horizon_hash(i.wrapping_mul(89).wrapping_add(5)) * std::f64::consts::TAU)
        .sin()
        * 4.5;
    let along = centered * (edge_len * 0.5) + drift_dir * 16. * moved * moved + sway * moved;
    let fade_in = (phase / 0.14).min(1.);
    let fade_out = (1. - ((phase - 0.18) / 0.82).max(0.)).max(0.).powf(1.65);
    let twinkle = 0.72
        + 0.28
            * (elapsed_s * (4. + horizon_hash(i.wrapping_mul(97).wrapping_add(13)) * 5.)
                + f64::from(i) * 2.1)
                .sin();
    let alpha = fade_in * fade_out * twinkle * intensity * if dark { 0.95 } else { 0.85 };
    if alpha < 0.015 {
        return None;
    }
    let size_seed = horizon_hash(i.wrapping_mul(107).wrapping_add(29));
    let base_r = if size_seed > 0.80 {
        2.2 + (size_seed - 0.80) * 6.0
    } else {
        0.9 + size_seed * 1.3
    };
    let radius = (base_r * (2.6 - 0.8 * moved)).max(1.2);
    Some(HorizonParticlePose {
        along,
        outward,
        radius,
        alpha,
    })
}

/// Number of perimeter accretion embers orbiting a "Place on top" stack landing frame.
pub const HORIZON_STACK_PARTICLE_COUNT: usize = 18;

/// One accretion ember drifting outward around a "Place on top" focus rect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackParticlePose {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    pub alpha: f64,
}

/// Evaluate perimeter particle `index` (`0..HORIZON_STACK_PARTICLE_COUNT`) at
/// `elapsed_s` seconds around `focus` in screen pixels.
#[must_use]
pub fn horizon_stack_particle_pose(
    index: usize,
    elapsed_s: f64,
    focus: Rect,
    dark: bool,
) -> Option<StackParticlePose> {
    if !elapsed_s.is_finite() || focus.width <= 1. || focus.height <= 1. {
        return None;
    }
    let i = index as u32;
    let perim = 2. * (focus.width + focus.height);
    let pos = horizon_hash(i.wrapping_mul(19).wrapping_add(5)) * perim;
    let dur = 1.7 + horizon_hash(i.wrapping_mul(43).wrapping_add(11)) * 1.6;
    let phase = (elapsed_s.max(0.) + horizon_hash(i.wrapping_mul(59).wrapping_add(19)) * dur)
        .rem_euclid(dur)
        / dur;
    let moved = 1. - (1. - phase).powf(2.1);
    let dist = 4. + (22. + horizon_hash(i.wrapping_mul(71).wrapping_add(23)) * 20.) * moved;
    let sway = (phase * std::f64::consts::PI * 1.5
        + horizon_hash(i.wrapping_mul(89).wrapping_add(7)) * std::f64::consts::TAU)
        .sin()
        * 4.
        * moved;
    let (x, y) = if pos < focus.width {
        (focus.x + pos + sway, focus.y - dist)
    } else if pos < focus.width + focus.height {
        (
            focus.x + focus.width + dist,
            focus.y + (pos - focus.width) + sway,
        )
    } else if pos < 2. * focus.width + focus.height {
        (
            focus.x + focus.width - (pos - focus.width - focus.height) + sway,
            focus.y + focus.height + dist,
        )
    } else {
        (
            focus.x - dist,
            focus.y + focus.height - (pos - 2. * focus.width - focus.height) + sway,
        )
    };
    let fade_in = (phase / 0.16).min(1.);
    let fade_out = (1. - ((phase - 0.18) / 0.82).max(0.)).max(0.).powf(1.65);
    let twinkle = 0.72
        + 0.28
            * (elapsed_s * (4. + horizon_hash(i.wrapping_mul(97).wrapping_add(13)) * 4.5)
                + f64::from(i) * 2.1)
                .sin();
    let alpha = fade_in * fade_out * twinkle * if dark { 0.92 } else { 0.85 };
    if alpha < 0.02 {
        return None;
    }
    let radius = ((1.1 + horizon_hash(i.wrapping_mul(107).wrapping_add(29)) * 1.4)
        * (2.4 - 0.7 * moved))
        .max(1.4);
    Some(StackParticlePose {
        x,
        y,
        radius,
        alpha,
    })
}

/// Depth of the image-drop horizon aura on a target `across` points deep
/// perpendicular to the snapped edge.
#[must_use]
pub fn drop_horizon_depth(across: f64) -> f64 {
    if across <= 0. {
        return 0.;
    }
    (across * HORIZON_DROP_FRACTION).clamp(HORIZON_DROP_MIN_DEPTH, HORIZON_DROP_DEPTH)
}

/// Non-overlapping margin strips inside `grown` that lie outside `canvas`
/// (top, bottom, left, right), so only newly added canvas space is tinted.
#[must_use]
pub fn expand_extension_strips(grown: Rect, canvas: Rect) -> Vec<Rect> {
    let mut strips = Vec::with_capacity(4);
    let gx1 = grown.x + grown.width;
    let gy1 = grown.y + grown.height;
    let cx1 = canvas.x + canvas.width;
    let cy1 = canvas.y + canvas.height;
    if grown.y < canvas.y - OVERFLOW_EPSILON {
        strips.push(Rect {
            x: grown.x,
            y: grown.y,
            width: grown.width,
            height: canvas.y - grown.y,
        });
    }
    if gy1 > cy1 + OVERFLOW_EPSILON {
        strips.push(Rect {
            x: grown.x,
            y: cy1,
            width: grown.width,
            height: gy1 - cy1,
        });
    }
    let mid_top = grown.y.max(canvas.y);
    let mid_bottom = gy1.min(cy1);
    if mid_bottom > mid_top + OVERFLOW_EPSILON {
        if grown.x < canvas.x - OVERFLOW_EPSILON {
            strips.push(Rect {
                x: grown.x,
                y: mid_top,
                width: canvas.x - grown.x,
                height: mid_bottom - mid_top,
            });
        }
        if gx1 > cx1 + OVERFLOW_EPSILON {
            strips.push(Rect {
                x: cx1,
                y: mid_top,
                width: gx1 - cx1,
                height: mid_bottom - mid_top,
            });
        }
    }
    strips
}

/// Shipping Curve inspector copy.
pub const CURVE_LABEL: &str = "Curve";
pub const CURVE_MARKS: [(f64, &str); 3] = [(-100., "Left"), (0., "Straight"), (100., "Right")];
pub const CURVE_HELP: &str = "Drag the curve dots to reshape. Double-click the path to add more \
points; double-click a point to remove it.";
/// Discovery tip over an unselected line/arrow path.
pub const CURVE_UNSELECTED_HINT: &str = "Click to select · double-click path to add curve points";

/// Canvas borders in the shipping `canvasOverflowEdges` order.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CanvasEdge {
    Left,
    Top,
    Right,
    Bottom,
}

/// Idle overflow presentation for one layer that hangs past the canvas.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CanvasExpandPreview {
    /// Borders the layer crosses; these sides of the ghost glow.
    pub edges: Vec<CanvasEdge>,
    /// The post-expand canvas in current document coordinates (ghost outline).
    pub rect: Rect,
    /// Off-canvas remainder of the layer, one rectangle per crossed edge.
    pub gaps: Vec<Rect>,
    /// Painted layer bounds used for the preview.
    pub bounds: Rect,
    /// Expand canvas action center on the canvas border of the largest gap.
    /// Hosts push it [`EXPAND_ACTION_INSET`] screen pixels outward along
    /// `anchor_edge`, matching shipping's `22 / displayScale` inset.
    pub anchor: Point,
    pub anchor_edge: CanvasEdge,
}

const OVERFLOW_EPSILON: f64 = 0.5;

/// Which canvas borders a box crosses (partially outside the document).
#[must_use]
pub fn canvas_overflow_edges(bounds: Rect, width: f64, height: f64) -> Vec<CanvasEdge> {
    let mut edges = Vec::new();
    if bounds.x < -OVERFLOW_EPSILON {
        edges.push(CanvasEdge::Left);
    }
    if bounds.y < -OVERFLOW_EPSILON {
        edges.push(CanvasEdge::Top);
    }
    if bounds.x + bounds.width > width + OVERFLOW_EPSILON {
        edges.push(CanvasEdge::Right);
    }
    if bounds.y + bounds.height > height + OVERFLOW_EPSILON {
        edges.push(CanvasEdge::Bottom);
    }
    edges
}

/// Off-canvas remainder of `bounds`, one rectangle per overflowing edge.
#[must_use]
pub fn canvas_overflow_gaps(bounds: Rect, width: f64, height: f64) -> Vec<(CanvasEdge, Rect)> {
    canvas_overflow_edges(bounds, width, height)
        .into_iter()
        .filter_map(|edge| {
            let rect = match edge {
                CanvasEdge::Left => Rect {
                    width: bounds.width.min(-bounds.x),
                    ..bounds
                },
                CanvasEdge::Right => {
                    let x = bounds.x.max(width);
                    Rect {
                        x,
                        width: bounds.x + bounds.width - x,
                        ..bounds
                    }
                }
                CanvasEdge::Top => Rect {
                    height: bounds.height.min(-bounds.y),
                    ..bounds
                },
                CanvasEdge::Bottom => {
                    let y = bounds.y.max(height);
                    Rect {
                        y,
                        height: bounds.y + bounds.height - y,
                        ..bounds
                    }
                }
            };
            (rect.width > OVERFLOW_EPSILON && rect.height > OVERFLOW_EPSILON)
                .then_some((edge, rect))
        })
        .collect()
}

/// Canvas-border center of the largest overflow gap, before the screen inset.
#[must_use]
pub fn expand_action_anchor(bounds: Rect, width: f64, height: f64) -> Option<(Point, CanvasEdge)> {
    let gaps = canvas_overflow_gaps(bounds, width, height);
    expand_action_anchor_from_gaps(&gaps, width, height)
}

fn expand_action_anchor_from_gaps(
    gaps: &[(CanvasEdge, Rect)],
    width: f64,
    height: f64,
) -> Option<(Point, CanvasEdge)> {
    let &(edge, rect) = gaps.iter().reduce(|best, gap| {
        if gap.1.width * gap.1.height > best.1.width * best.1.height {
            gap
        } else {
            best
        }
    })?;
    let point = match edge {
        CanvasEdge::Left => Point {
            x: 0.,
            y: rect.y + rect.height / 2.,
        },
        CanvasEdge::Right => Point {
            x: width,
            y: rect.y + rect.height / 2.,
        },
        CanvasEdge::Top => Point {
            x: rect.x + rect.width / 2.,
            y: 0.,
        },
        CanvasEdge::Bottom => Point {
            x: rect.x + rect.width / 2.,
            y: height,
        },
    };
    Some((point, edge))
}

/// Offset an anchor outward from its canvas edge by a document distance.
#[must_use]
pub fn inset_anchor(anchor: Point, edge: CanvasEdge, inset: f64) -> Point {
    match edge {
        CanvasEdge::Left => Point {
            x: anchor.x - inset,
            ..anchor
        },
        CanvasEdge::Right => Point {
            x: anchor.x + inset,
            ..anchor
        },
        CanvasEdge::Top => Point {
            y: anchor.y - inset,
            ..anchor
        },
        CanvasEdge::Bottom => Point {
            y: anchor.y + inset,
            ..anchor
        },
    }
}

/// Shipping `previewExpandedCanvasRect`: the grown canvas in current document
/// coordinates, or `None` when `bounds` already fits.
#[must_use]
pub fn preview_expanded_canvas_rect(bounds: Rect, width: f64, height: f64) -> Option<Rect> {
    let shift_x = (-bounds.x).ceil().max(0.);
    let shift_y = (-bounds.y).ceil().max(0.);
    let grown_width = (width + shift_x).max((bounds.x + shift_x + bounds.width).ceil());
    let grown_height = (height + shift_y).max((bounds.y + shift_y + bounds.height).ceil());
    if shift_x == 0. && shift_y == 0. && grown_width == width && grown_height == height {
        return None;
    }
    Some(Rect {
        x: if shift_x == 0. { 0. } else { -shift_x },
        y: if shift_y == 0. { 0. } else { -shift_y },
        width: grown_width,
        height: grown_height,
    })
}

/// Idle overflow preview for a visible layer that crosses a canvas border.
pub fn canvas_expand_preview(
    element: &Element,
    width: f64,
    height: f64,
) -> Result<Option<CanvasExpandPreview>, String> {
    canvas_expand_preview_with(
        element,
        width,
        height,
        &mut crate::editor_text::selection_bounds,
    )
}

pub fn canvas_expand_preview_with(
    element: &Element,
    width: f64,
    height: f64,
    measure: &mut TextMeasurer<'_>,
) -> Result<Option<CanvasExpandPreview>, String> {
    if !element.base().visible {
        return Ok(None);
    }
    let bounds = element.painted_bounds_with(measure)?;
    Ok(canvas_expand_for_bounds(bounds, width, height))
}

/// The overflow preview for any bounds: a committed layer's, or the live
/// outline of one being moved, resized or rotated past the canvas edge.
#[must_use]
pub fn canvas_expand_for_bounds(
    bounds: Rect,
    width: f64,
    height: f64,
) -> Option<CanvasExpandPreview> {
    let edges = canvas_overflow_edges(bounds, width, height);
    if edges.is_empty() {
        return None;
    }
    let rect = preview_expanded_canvas_rect(bounds, width, height)?;
    let gaps = canvas_overflow_gaps(bounds, width, height);
    let (anchor, anchor_edge) = expand_action_anchor_from_gaps(&gaps, width, height)?;
    Some(CanvasExpandPreview {
        edges,
        rect,
        gaps: gaps.into_iter().map(|(_, rect)| rect).collect(),
        bounds,
        anchor,
        anchor_edge,
    })
}

/// The axis-aligned box around a selection outline.
#[must_use]
pub fn outline_bounds(outline: &[Point; 4]) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for point in outline {
        x0 = x0.min(point.x);
        y0 = y0.min(point.y);
        x1 = x1.max(point.x);
        y1 = y1.max(point.y);
    }
    Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

/// The Expand canvas action's centre, in document units: beside the largest
/// overflow gap, [`EXPAND_ACTION_GAP`] screen pixels past the grown canvas's
/// side there, so it sits clear of the layer. `size` is the action's screen
/// size; hosts still keep it inside their viewport.
#[must_use]
pub fn expand_action_center(
    preview: &CanvasExpandPreview,
    display_scale: f64,
    size: [f64; 2],
) -> Point {
    let scale = display_scale.max(0.01);
    let [w, h] = size;
    let (along_x, along_y) = (
        (EXPAND_ACTION_GAP + w / 2.) / scale,
        (EXPAND_ACTION_GAP + h / 2.) / scale,
    );
    let ghost = preview.rect;
    let anchor = preview.anchor;
    match preview.anchor_edge {
        CanvasEdge::Right => Point {
            x: ghost.x + ghost.width + along_x,
            ..anchor
        },
        CanvasEdge::Left => Point {
            x: ghost.x - along_x,
            ..anchor
        },
        CanvasEdge::Bottom => Point {
            y: ghost.y + ghost.height + along_y,
            ..anchor
        },
        CanvasEdge::Top => Point {
            y: ghost.y - along_y,
            ..anchor
        },
    }
}

/// Subtle scale factor (`0.78..=1.0`) for the Expand canvas pill when the
/// canvas is zoomed way out on screen. Keeps the pill full size at normal
/// screen sizes (`>= 280` screen px on the longest expanded side) and gently
/// shrinks it as the canvas gets small, without ever becoming tiny or hard to
/// click.
#[must_use]
pub fn expand_action_scale(preview: &CanvasExpandPreview, display_scale: f64) -> f64 {
    let scale = display_scale.max(0.01);
    let longest_screen = preview.rect.width.max(preview.rect.height) * scale;
    const FULL_AT: f64 = 280.;
    const MIN_AT: f64 = 80.;
    const MIN_SCALE: f64 = 0.78;
    let t = ((longest_screen - MIN_AT) / (FULL_AT - MIN_AT)).clamp(0., 1.);
    MIN_SCALE + (1. - MIN_SCALE) * t
}

impl Document {
    /// Shipping `expandCanvasToFitElement`: grow (never shrink) the canvas so
    /// one layer's painted bounds fit, shifting every layer for negative
    /// overflow. Hosts submit it as one layer edit, so it is one undo step.
    pub fn expand_canvas_to_fit(&mut self, id: &str) -> Result<(), String> {
        self.expand_canvas_to_fit_with(id, &mut crate::editor_text::selection_bounds)
    }

    pub fn expand_canvas_to_fit_with(
        &mut self,
        id: &str,
        measure: &mut TextMeasurer<'_>,
    ) -> Result<(), String> {
        let element = self
            .elements
            .iter()
            .find(|element| element.base().id == id)
            .ok_or("The selected layer no longer exists.")?;
        let bounds = element.painted_bounds_with(measure)?;
        let Some(rect) = preview_expanded_canvas_rect(bounds, self.width, self.height) else {
            return Ok(());
        };
        if rect.width > crate::editor::MAX_CANVAS_DIMENSION
            || rect.height > crate::editor::MAX_CANVAS_DIMENSION
        {
            return Err("The expanded canvas would exceed 32768 pixels.".into());
        }
        self.width = rect.width;
        self.height = rect.height;
        self.translate(-rect.x, -rect.y);
        Ok(())
    }
}

/// Signal-red palette for the Trim edges hover preview.
pub const TRIM_RGB: [u8; 3] = [255, 92, 106];
/// Translucent red fill over the discarded margin strips.
pub const TRIM_REGION_ALPHA: f64 = 0.12;
/// Dashed outline of the kept canvas area.
pub const TRIM_KEEP_ALPHA: f64 = 0.55;
pub const TRIM_KEEP_WIDTH: f64 = 1.25;
pub const TRIM_KEEP_RADIUS: f64 = 2.;

/// Subtle frame around the anchor target during an edge image drop —
/// keeps the existing screenshot pixels untinted.
pub const DROP_TARGET_BORDER_ALPHA: f64 = 0.34;
pub const DROP_TARGET_RADIUS: f64 = 3.;

/// Pixel strips Trim edges removes from each side of the current canvas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct TrimMargins {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

/// Shipping `canvasTrimMarginPreview`: what the Trim edges hover preview
/// tints and outlines, in current document coordinates.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CanvasTrimPreview {
    /// The part of the current canvas that stays after the trim.
    pub keep: Rect,
    pub margins: TrimMargins,
    /// Edges with a positive margin, in shipping's top/right/bottom/left order;
    /// these glow and stream particles.
    pub edges: Vec<CanvasEdge>,
    /// Discarded strips: full-width top/bottom, then left/right between them.
    pub regions: Vec<(CanvasEdge, Rect)>,
}

/// The integer canvas frame Trim edges fits to `bounds` (shipping
/// `trimDocumentToContent` with no padding), in current document coordinates.
#[must_use]
pub fn trim_frame(bounds: Rect) -> Rect {
    let x = bounds.x.floor();
    let y = bounds.y.floor();
    let right = (bounds.x + bounds.width).ceil();
    let bottom = (bounds.y + bounds.height).ceil();
    Rect {
        x,
        y,
        width: (right - x).max(1.),
        height: (bottom - y).max(1.),
    }
}

impl Document {
    /// Shipping `canTrimEdges`: visible layers leave empty margin on the
    /// canvas or overhang it, so Trim edges would change the document. Hosts
    /// disable the button otherwise.
    #[must_use]
    pub fn can_trim_to_content(&self) -> bool {
        self.can_trim_to_content_with(&mut crate::editor_text::selection_bounds)
    }

    pub fn can_trim_to_content_with(&self, measure: &mut TextMeasurer<'_>) -> bool {
        let Ok(Some(bounds)) = self.visible_content_bounds_with(measure) else {
            return false;
        };
        let frame = trim_frame(bounds);
        frame.x != 0. || frame.y != 0. || frame.width != self.width || frame.height != self.height
    }

    /// Shipping `canvasTrimMarginPreview`: the margins Trim edges would cut
    /// from the current canvas. Overhanging content grows the canvas rather
    /// than being removed, so only positive interior margins count; `None`
    /// when the trim is a no-op or cuts nothing on-canvas.
    #[must_use]
    pub fn trim_preview(&self) -> Option<CanvasTrimPreview> {
        self.trim_preview_with(&mut crate::editor_text::selection_bounds)
    }

    pub fn trim_preview_with(&self, measure: &mut TextMeasurer<'_>) -> Option<CanvasTrimPreview> {
        self.trim_state_with(measure).1
    }

    /// Computes `(can_trim_to_content, trim_preview)` from a single
    /// `visible_content_bounds_with` scan instead of three.
    pub fn trim_state_with(
        &self,
        measure: &mut TextMeasurer<'_>,
    ) -> (bool, Option<CanvasTrimPreview>) {
        let Ok(Some(bounds)) = self.visible_content_bounds_with(measure) else {
            return (false, None);
        };
        let frame = trim_frame(bounds);
        let can_trim = frame.x != 0.
            || frame.y != 0.
            || frame.width != self.width
            || frame.height != self.height;
        if !can_trim {
            return (false, None);
        }
        let left = frame.x.max(0.);
        let top = frame.y.max(0.);
        let right = (frame.x + frame.width).min(self.width);
        let bottom = (frame.y + frame.height).min(self.height);
        if right <= left || bottom <= top {
            return (true, None);
        }
        let margins = TrimMargins {
            top,
            right: (self.width - right).max(0.),
            bottom: (self.height - bottom).max(0.),
            left,
        };
        let mut edges = Vec::new();
        let mut regions = Vec::new();
        let middle = self.height - margins.top - margins.bottom;
        for (edge, margin, rect) in [
            (
                CanvasEdge::Top,
                margins.top,
                Rect {
                    x: 0.,
                    y: 0.,
                    width: self.width,
                    height: margins.top,
                },
            ),
            (
                CanvasEdge::Right,
                margins.right,
                Rect {
                    x: self.width - margins.right,
                    y: margins.top,
                    width: margins.right,
                    height: middle,
                },
            ),
            (
                CanvasEdge::Bottom,
                margins.bottom,
                Rect {
                    x: 0.,
                    y: self.height - margins.bottom,
                    width: self.width,
                    height: margins.bottom,
                },
            ),
            (
                CanvasEdge::Left,
                margins.left,
                Rect {
                    x: 0.,
                    y: margins.top,
                    width: margins.left,
                    height: middle,
                },
            ),
        ] {
            if margin > 0. {
                edges.push(edge);
                regions.push((edge, rect));
            }
        }
        if edges.is_empty() {
            return (true, None);
        }
        (
            true,
            Some(CanvasTrimPreview {
                keep: Rect {
                    x: left,
                    y: top,
                    width: right - left,
                    height: bottom - top,
                },
                margins,
                edges,
                regions,
            }),
        )
    }
}

/// Editable handle on a selected line/arrow.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CurveHandle {
    Start,
    End,
    Control {
        index: usize,
    },
    /// One of three virtual on-stroke dots shown while a stroke is straight.
    StarterControl {
        index: usize,
    },
}

/// Curve edits submitted through [`crate::editor::LayerEdit::Curve`].
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CurveEdit {
    /// Curve slider (−1…1). Near zero straightens.
    Bend { bend: f64 },
    /// Double-click on the path: add a control nearest `point` (world space).
    Insert { point: Point },
    /// Double-click on a control dot.
    Remove { index: usize },
    /// Release after dragging a handle to `point` (world space).
    Move { handle: CurveHandle, point: Point },
    /// Straighten arrow/line.
    Straighten,
}

/// World-space curve chrome for a selected line/arrow.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CurveHandles {
    pub start: Point,
    pub end: Point,
    pub controls: Vec<Point>,
    /// Virtual starter dots; empty once the stroke has free controls.
    pub starters: Vec<Point>,
    /// Curve slider value in percent (−100…100), shown when `slider`.
    pub bend_percent: f64,
    /// Straight and single-control strokes show the Curve slider; multi-point
    /// strokes show the Straighten action instead.
    pub slider: bool,
    pub straighten_label: &'static str,
    /// Sampled world-space centerline, for hosts' path hover/hit feedback.
    pub path: Vec<Point>,
}

#[must_use]
pub fn is_curveable(shape: &ShapeElement) -> bool {
    matches!(shape.shape.as_str(), "line" | "arrow")
}

#[must_use]
pub fn straighten_label(shape: &ShapeElement) -> &'static str {
    if shape.shape == "arrow" {
        "Straighten arrow"
    } else {
        "Straighten line"
    }
}

fn rotation_origin(shape: &ShapeElement) -> Point {
    shape_selection_bounds(shape).map_or(
        Point {
            x: shape.base.x,
            y: shape.base.y,
        },
        rect_center,
    )
}

fn world_point_mapper(shape: &ShapeElement) -> impl Fn(Point) -> Point + Copy {
    let rotation = shape.base.rotation();
    let transform = (rotation != 0.).then(|| {
        let origin = rotation_origin(shape);
        let (sin, cos) = rotation.sin_cos();
        (origin, sin, cos)
    });
    move |local: Point| match transform {
        Some((origin, sin, cos)) => {
            let dx = local.x - origin.x;
            let dy = local.y - origin.y;
            Point {
                x: origin.x + dx * cos - dy * sin,
                y: origin.y + dx * sin + dy * cos,
            }
        }
        None => local,
    }
}

fn local_point(shape: &ShapeElement, world: Point) -> Point {
    let rotation = shape.base.rotation();
    if rotation == 0. {
        return world;
    }
    rotate_point(world, rotation_origin(shape), -rotation)
}

fn world_point(shape: &ShapeElement, local: Point) -> Point {
    let rotation = shape.base.rotation();
    if rotation == 0. {
        return local;
    }
    rotate_point(local, rotation_origin(shape), rotation)
}

fn vertices(shape: &ShapeElement) -> Vec<Point> {
    std::iter::once(Point {
        x: shape.base.x,
        y: shape.base.y,
    })
    .chain(shape.controls.iter().copied())
    .chain(std::iter::once(Point {
        x: shape.end_x,
        y: shape.end_y,
    }))
    .collect()
}

/// Three evenly spaced virtual controls for a straight stroke (local space).
#[must_use]
pub fn starter_controls(shape: &ShapeElement) -> [Point; 3] {
    [0.25, 0.5, 0.75].map(|progress| Point {
        x: shape.base.x + (shape.end_x - shape.base.x) * progress,
        y: shape.base.y + (shape.end_y - shape.base.y) * progress,
    })
}

/// Closest sampled point on the path (world space), the control insert index
/// and the local-space distance, matching shipping `closestPointOnArrow`.
#[must_use]
pub fn closest_point_on_curve(shape: &ShapeElement, point: Point) -> (Point, usize, f64) {
    let local = local_point(shape, point);
    let samples = sample_controlled_path(&vertices(shape), 24);
    let mut best = (samples[0], 0_usize, f64::INFINITY);
    for (index, sample) in samples.iter().enumerate() {
        let distance = (local.x - sample.x).hypot(local.y - sample.y);
        if distance < best.2 {
            best = (*sample, index, distance);
        }
    }
    let progress = if samples.len() <= 1 {
        0.5
    } else {
        best.1 as f64 / (samples.len() - 1) as f64
    };
    let count = shape.controls.len();
    let insert = ((progress * (count + 1) as f64).floor() as usize).min(count);
    (world_point(shape, best.0), insert, best.2)
}

/// Hit-test curve handles: free controls, endpoints, then starter dots.
#[must_use]
pub fn hit_test_curve_handle(
    shape: &ShapeElement,
    point: Point,
    radius: f64,
) -> Option<CurveHandle> {
    if !is_curveable(shape) {
        return None;
    }
    let local = local_point(shape, point);
    let radius = radius.max(4.);
    let near =
        |target: Point, radius: f64| (local.x - target.x).hypot(local.y - target.y) <= radius;
    if let Some(index) = shape
        .controls
        .iter()
        .position(|control| near(*control, radius))
    {
        return Some(CurveHandle::Control { index });
    }
    if near(
        Point {
            x: shape.base.x,
            y: shape.base.y,
        },
        radius,
    ) {
        return Some(CurveHandle::Start);
    }
    if near(
        Point {
            x: shape.end_x,
            y: shape.end_y,
        },
        radius,
    ) {
        return Some(CurveHandle::End);
    }
    if shape.controls.is_empty() {
        return starter_controls(shape)
            .iter()
            .position(|starter| near(*starter, radius * 1.15))
            .map(|index| CurveHandle::StarterControl { index });
    }
    None
}

/// Path hit radius used for double-click insertion and hover tips.
#[must_use]
pub fn curve_path_hit_radius(shape: &ShapeElement, radius: f64) -> f64 {
    radius.max(shape.style.stroke_width * 2. + radius * 0.6)
}

/// Shipping `hitTestSelectedShapeBody`: a shape tool moves only its own selected
/// shape. Curved strokes use the path, not their potentially very large box.
pub fn selected_shape_body_hit(
    element: &Element,
    active_shape: &str,
    point: Point,
    radius: f64,
) -> Result<bool, String> {
    if !point.x.is_finite() || !point.y.is_finite() || !radius.is_finite() || radius < 0. {
        return Err("Shape hit testing requires finite input and a nonnegative radius.".into());
    }
    let Element::Shape(shape) = element else {
        return Ok(false);
    };
    if shape.shape != active_shape || !shape.base.visible || shape.base.locked {
        return Ok(false);
    }
    if is_curveable(shape) {
        let (_, _, distance) = closest_point_on_curve(shape, point);
        return Ok(distance <= curve_path_hit_radius(shape, radius));
    }
    element.hit_test(point, radius)
}

/// Shipping `curveStrokeHoverHint` for a selected, unlocked line/arrow.
#[must_use]
pub fn curve_hover_hint(shape: &ShapeElement, point: Point, radius: f64) -> Option<&'static str> {
    if !is_curveable(shape) || shape.base.locked {
        return None;
    }
    match hit_test_curve_handle(shape, point, radius) {
        Some(CurveHandle::Control { .. }) => return Some("Double-click to remove curve point"),
        Some(CurveHandle::StarterControl { .. }) => {
            return Some("Drag a dot to curve · Double-click the path to add points");
        }
        Some(CurveHandle::Start | CurveHandle::End) => return Some("Drag to move endpoint"),
        None => {}
    }
    let (_, _, distance) = closest_point_on_curve(shape, point);
    (distance <= curve_path_hit_radius(shape, radius))
        .then_some("Double-click to add a curve point")
}

/// Single-control bend for the Curve slider (−1…1); zero when straight or
/// multi-point.
#[must_use]
pub fn curve_bend_amount(shape: &ShapeElement) -> f64 {
    if !is_curveable(shape) || shape.controls.len() != 1 {
        return 0.;
    }
    let delta_x = shape.end_x - shape.base.x;
    let delta_y = shape.end_y - shape.base.y;
    let length_squared = delta_x * delta_x + delta_y * delta_y;
    if length_squared < 1. {
        return 0.;
    }
    let control = shape.controls[0];
    let mid_x = (shape.base.x + shape.end_x) / 2.;
    let mid_y = (shape.base.y + shape.end_y) / 2.;
    (((control.x - mid_x) * -delta_y + (control.y - mid_y) * delta_x) / length_squared)
        .clamp(-1., 1.)
}

#[must_use]
pub fn curve_handles(shape: &ShapeElement) -> Option<CurveHandles> {
    if !is_curveable(shape) {
        return None;
    }
    let world = world_point_mapper(shape);
    let bend = curve_bend_amount(shape);
    Some(CurveHandles {
        start: world(Point {
            x: shape.base.x,
            y: shape.base.y,
        }),
        end: world(Point {
            x: shape.end_x,
            y: shape.end_y,
        }),
        controls: shape.controls.iter().copied().map(world).collect(),
        starters: if shape.controls.is_empty() {
            starter_controls(shape).into_iter().map(world).collect()
        } else {
            Vec::new()
        },
        bend_percent: (bend * 100.).round(),
        slider: shape.controls.len() <= 1,
        straighten_label: straighten_label(shape),
        path: sample_controlled_path(&vertices(shape), 24)
            .into_iter()
            .map(world)
            .collect(),
    })
}

fn arrow_chord_length(shape: &ShapeElement) -> f64 {
    (shape.end_x - shape.base.x).hypot(shape.end_y - shape.base.y)
}

/// Shipping `scaleArrowStrokeForLength`: shortening an arrow thins its stroke.
fn scale_arrow_stroke_for_length(initial: &ShapeElement, next: &mut ShapeElement) {
    if initial.shape != "arrow" {
        return;
    }
    let initial_length = arrow_chord_length(initial).max(1.);
    let next_length = arrow_chord_length(next);
    if next_length >= initial_length - 0.5 {
        return;
    }
    next.style.stroke_width = (initial.style.stroke_width * (next_length / initial_length))
        .clamp(1., 80.)
        .round();
}

/// Shipping `preserveShapeWorldPoint`: keep `anchor` (local) fixed in world
/// space after an edit moves the rotation pivot.
fn preserve_world_point(initial: &ShapeElement, next: &mut ShapeElement, anchor: Point) {
    if next.base.rotation() == 0. && initial.base.rotation() == 0. {
        return;
    }
    let before = world_point(initial, anchor);
    let after = world_point(next, anchor);
    let delta_x = before.x - after.x;
    let delta_y = before.y - after.y;
    if delta_x.abs() < 1e-9 && delta_y.abs() < 1e-9 {
        return;
    }
    let mut element = Element::Shape(next.clone());
    element.translate(delta_x, delta_y);
    if let Element::Shape(shape) = element {
        *next = shape;
    }
}

fn finite(point: Point) -> bool {
    point.x.is_finite() && point.y.is_finite()
}

/// Apply one curve edit to a line/arrow. Non-curveable shapes are unchanged.
pub fn apply_curve_edit(shape: &mut ShapeElement, edit: CurveEdit) -> Result<(), String> {
    if !is_curveable(shape) {
        return Ok(());
    }
    let initial = shape.clone();
    let start_anchor = Point {
        x: initial.base.x,
        y: initial.base.y,
    };
    match edit {
        CurveEdit::Bend { bend } => {
            if !bend.is_finite() {
                return Err("Curve amount must be finite.".into());
            }
            let bend = bend.clamp(-1., 1.);
            if bend.abs() < 0.005 {
                shape.controls.clear();
            } else {
                let delta_x = shape.end_x - shape.base.x;
                let delta_y = shape.end_y - shape.base.y;
                shape.controls = vec![Point {
                    x: (shape.base.x + shape.end_x) / 2. - delta_y * bend,
                    y: (shape.base.y + shape.end_y) / 2. + delta_x * bend,
                }];
            }
            preserve_world_point(&initial, shape, start_anchor);
        }
        CurveEdit::Straighten => {
            shape.controls.clear();
            preserve_world_point(&initial, shape, start_anchor);
        }
        CurveEdit::Insert { point } => {
            if !finite(point) {
                return Err("Curve points must be finite.".into());
            }
            let (_, index, _) = closest_point_on_curve(shape, point);
            let local = local_point(shape, point);
            shape.controls.insert(index, local);
            preserve_world_point(&initial, shape, start_anchor);
        }
        CurveEdit::Remove { index } => {
            if index < shape.controls.len() {
                shape.controls.remove(index);
                preserve_world_point(&initial, shape, start_anchor);
            }
        }
        CurveEdit::Move { handle, point } => {
            if !finite(point) {
                return Err("Curve points must be finite.".into());
            }
            let local = local_point(&initial, point);
            match handle {
                CurveHandle::Start => {
                    shape.base.x = local.x;
                    shape.base.y = local.y;
                    scale_arrow_stroke_for_length(&initial, shape);
                    preserve_world_point(
                        &initial,
                        shape,
                        Point {
                            x: initial.end_x,
                            y: initial.end_y,
                        },
                    );
                }
                CurveHandle::End => {
                    shape.end_x = local.x;
                    shape.end_y = local.y;
                    scale_arrow_stroke_for_length(&initial, shape);
                    preserve_world_point(&initial, shape, start_anchor);
                }
                CurveHandle::StarterControl { index } => {
                    if !shape.controls.is_empty() || index >= 3 {
                        return Ok(());
                    }
                    let mut controls = starter_controls(shape).to_vec();
                    controls[index] = local;
                    shape.controls = controls;
                    preserve_world_point(&initial, shape, start_anchor);
                }
                CurveHandle::Control { index } => {
                    let Some(control) = shape.controls.get_mut(index) else {
                        return Ok(());
                    };
                    *control = local;
                    preserve_world_point(&initial, shape, start_anchor);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{ElementBase, ElementStyle, LayerEdit};

    fn line(shape: &str, controls: Vec<Point>) -> ShapeElement {
        ShapeElement {
            base: ElementBase {
                id: "line".into(),
                x: 10.,
                y: 20.,
                rotation: None,
                locked: false,
                visible: true,
                opacity: 100.,
                blend_mode: "source-over".into(),
            },
            shape: shape.into(),
            end_x: 110.,
            end_y: 20.,
            controls,
            style: ElementStyle::default(),
            extra: Default::default(),
        }
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn overflow_edges_gaps_and_anchor_match_shipping() {
        let bounds = rect(-20., 10., 60., 30.);
        assert_eq!(canvas_overflow_edges(bounds, 100., 80.), [CanvasEdge::Left]);
        assert_eq!(
            canvas_overflow_gaps(bounds, 100., 80.),
            [(CanvasEdge::Left, rect(-20., 10., 20., 30.))]
        );
        let (anchor, edge) = expand_action_anchor(bounds, 100., 80.).unwrap();
        assert_eq!((anchor, edge), (Point { x: 0., y: 25. }, CanvasEdge::Left));
        assert_eq!(inset_anchor(anchor, edge, 22.), Point { x: -22., y: 25. });
        // Epsilon: half a pixel of overhang is not overflow.
        assert!(canvas_overflow_edges(rect(-0.4, 0., 100.8, 80.), 100., 80.).is_empty());
        // Largest gap wins for the action.
        let corner = rect(90., 70., 40., 12.);
        assert_eq!(
            canvas_overflow_edges(corner, 100., 80.),
            [CanvasEdge::Right, CanvasEdge::Bottom]
        );
        assert_eq!(
            expand_action_anchor(corner, 100., 80.).unwrap(),
            (Point { x: 100., y: 76. }, CanvasEdge::Right)
        );
    }

    #[test]
    fn expand_action_sits_past_the_layer_on_its_largest_gap() {
        // 40 units hang past the right edge of a 100 × 80 canvas.
        let preview = canvas_expand_for_bounds(rect(60., 10., 80., 20.), 100., 80.).unwrap();
        assert_eq!(preview.rect, rect(0., 0., 140., 80.));
        // At 2× zoom a 100 × 28 action is 12 px past the layer, centred on the gap.
        let center = expand_action_center(&preview, 2., [100., 28.]);
        assert_eq!(
            center,
            Point {
                x: 140. + 31.,
                y: 20.
            }
        );
        // Overflow off the top puts it above the grown canvas instead.
        let top = canvas_expand_for_bounds(rect(10., -30., 20., 40.), 100., 80.).unwrap();
        assert_eq!(top.anchor_edge, CanvasEdge::Top);
        assert_eq!(
            expand_action_center(&top, 1., [100., 28.]),
            Point {
                x: 20.,
                y: -30. - 26.
            }
        );
        // Full size at normal screen extents, gently shrinking down to 0.78 when zoomed way out.
        assert!((expand_action_scale(&preview, 2.) - 1.).abs() < 1e-9);
        let mid = expand_action_scale(&preview, 180. / 140.);
        assert!(mid > 0.78 && mid < 1.0);
        assert!((expand_action_scale(&preview, 0.25) - 0.78).abs() < 1e-9);
        assert_eq!(
            canvas_expand_for_bounds(rect(10., 10., 20., 20.), 100., 80.),
            None
        );
        assert_eq!(
            outline_bounds(&[
                Point { x: 5., y: -2. },
                Point { x: 9., y: 1. },
                Point { x: 6., y: 7. },
                Point { x: 2., y: 4. },
            ]),
            rect(2., -2., 7., 9.)
        );
    }

    #[test]
    fn horizon_optics_particles_and_extension_strips() {
        assert_eq!(drop_horizon_depth(-4.), 0.);
        assert_eq!(drop_horizon_depth(0.), 0.);
        assert_eq!(drop_horizon_depth(50.), HORIZON_DROP_MIN_DEPTH);
        assert_eq!(drop_horizon_depth(150.), 63.);
        assert_eq!(drop_horizon_depth(1_000.), HORIZON_DROP_DEPTH);

        let dark = horizon_palette([0.7, 0.85, 0.25], true);
        assert!(dark.hot[0] > dark.bright[0] && dark.bright[0] > dark.mid[0]);
        assert!(dark.deep[0] < dark.mid[0]);
        let light = horizon_palette([1.0, 0.72, 0.0], false);
        assert_eq!(light.deep, light.mid, "light mode avoids muddy black fade");

        let active = (0..HORIZON_PARTICLE_COUNT)
            .filter_map(|i| horizon_particle_pose(i, 1.35, 480., 88., 1.0, true))
            .collect::<Vec<_>>();
        assert!(!active.is_empty());
        assert!(
            active
                .iter()
                .all(|p| p.outward > 0. && p.radius >= 1.2 && p.alpha > 0.)
        );
        assert_eq!(horizon_particle_pose(0, 1.0, 0., 88., 1.0, true), None);

        // Corner overflow (top + left) yields two non-overlapping strips outside canvas.
        let canvas = rect(0., 0., 100., 80.);
        let grown = rect(-20., -30., 120., 110.);
        assert_eq!(
            expand_extension_strips(grown, canvas),
            vec![rect(-20., -30., 120., 30.), rect(-20., 0., 20., 80.)]
        );
        assert!(expand_extension_strips(canvas, canvas).is_empty());
    }

    #[test]
    fn trim_rule_and_margin_preview_match_shipping() {
        let mut document = Document::new_capture("fixture:base", 100., 80., None);
        assert!(
            !document.can_trim_to_content(),
            "a tight canvas has nothing to trim"
        );
        assert_eq!(document.trim_preview(), None);

        document.resize_canvas(150., 100.);
        assert!(document.can_trim_to_content());
        let preview = document.trim_preview().unwrap();
        assert_eq!(preview.keep, rect(0., 0., 100., 80.));
        assert_eq!(
            preview.margins,
            TrimMargins {
                top: 0.,
                right: 50.,
                bottom: 20.,
                left: 0.,
            }
        );
        assert_eq!(preview.edges, [CanvasEdge::Right, CanvasEdge::Bottom]);
        assert_eq!(
            preview.regions,
            [
                (CanvasEdge::Right, rect(100., 0., 50., 80.)),
                (CanvasEdge::Bottom, rect(0., 80., 150., 20.)),
            ]
        );

        // Fractional content snaps outward, as the trim itself does.
        document.translate(10.4, 5.);
        let preview = document.trim_preview().unwrap();
        assert_eq!(preview.keep, rect(10., 5., 101., 80.));
        assert_eq!(
            preview.edges,
            [
                CanvasEdge::Top,
                CanvasEdge::Right,
                CanvasEdge::Bottom,
                CanvasEdge::Left
            ]
        );
        assert_eq!(
            preview.regions[0],
            (CanvasEdge::Top, rect(0., 0., 150., 5.))
        );
        assert_eq!(
            preview.regions[3],
            (CanvasEdge::Left, rect(0., 5., 10., 80.))
        );
        let mut trimmed = document.clone();
        trimmed.trim_to_content().unwrap();
        assert_eq!((trimmed.width, trimmed.height), (101., 80.));
        assert!(!trimmed.can_trim_to_content(), "trimming is idempotent");

        // Overhang only: the trim grows the canvas but cuts nothing on-canvas.
        document.translate(-10.4, -5.);
        document.resize_canvas(60., 40.);
        assert!(document.can_trim_to_content());
        assert_eq!(document.trim_preview(), None);

        // Hidden layers never hold the canvas open.
        document.resize_canvas(150., 100.);
        if let Element::Image(image) = &mut document.elements[0] {
            image.base.visible = false;
        }
        assert!(!document.can_trim_to_content());
        assert_eq!(document.trim_preview(), None);
    }

    #[test]
    fn expanded_rect_grows_without_shrinking_and_normalizes_zero() {
        assert_eq!(
            preview_expanded_canvas_rect(rect(10., 10., 20., 20.), 100., 80.),
            None
        );
        assert_eq!(
            preview_expanded_canvas_rect(rect(-10.5, 5., 40., 100.), 100., 80.),
            Some(rect(-11., 0., 111., 105.))
        );
        let preview = preview_expanded_canvas_rect(rect(50., 50., 80., 10.), 100., 80.).unwrap();
        assert_eq!(preview, rect(0., 0., 130., 80.));
        assert!(preview.x.is_sign_positive());
    }

    #[test]
    fn expand_canvas_to_fit_is_one_undoable_layer_edit() {
        let mut document = Document::new_capture("fixture:base", 100., 80., None);
        let mut shape = line("line", Vec::new());
        shape.base.x = -30.;
        shape.end_x = 50.;
        document.elements.push(Element::Shape(shape));
        let preview = canvas_expand_preview(&document.elements[1], 100., 80.)
            .unwrap()
            .unwrap();
        assert_eq!(preview.edges, [CanvasEdge::Left]);
        let before = document.clone();
        let mut history = crate::editor::DocumentHistory::new(document.clone());
        document
            .edit_layer("line", LayerEdit::ExpandCanvas)
            .unwrap();
        assert_eq!(document.width, 100. - preview.rect.x);
        assert!(
            canvas_expand_preview(&document.elements[1], document.width, document.height)
                .unwrap()
                .is_none()
        );
        // The base image moved with the shift, so nothing jumps on screen.
        assert_eq!(document.elements[0].base().x, -preview.rect.x);
        assert!(history.commit(document.clone()));
        assert!(history.undo());
        assert_eq!(history.current(), &before);
        // Fitting layers are a no-op; missing layers are an error.
        let mut fitted = document.clone();
        fitted.edit_layer("line", LayerEdit::ExpandCanvas).unwrap();
        assert_eq!(fitted, document);
        assert!(
            fitted
                .edit_layer("missing", LayerEdit::ExpandCanvas)
                .is_err()
        );
        // Hidden layers have no idle preview.
        let mut hidden = before.elements[1].clone();
        if let Element::Shape(shape) = &mut hidden {
            shape.base.visible = false;
        }
        assert!(canvas_expand_preview(&hidden, 100., 80.).unwrap().is_none());
    }

    #[test]
    fn selected_shape_body_uses_active_kind_rotated_bounds_and_path_distance() {
        let mut shape = line("rectangle", Vec::new());
        shape.end_y = 60.;
        shape.base.rotation = Some(std::f64::consts::FRAC_PI_2);
        let element = Element::Shape(shape.clone());
        // Center (60, 40): the original wide box becomes tall after rotation.
        assert!(
            selected_shape_body_hit(&element, "rectangle", Point { x: 60., y: 85. }, 0.).unwrap()
        );
        assert!(
            !selected_shape_body_hit(&element, "rectangle", Point { x: 100., y: 40. }, 0.).unwrap()
        );
        assert!(
            !selected_shape_body_hit(&element, "ellipse", Point { x: 60., y: 40. }, 10.).unwrap()
        );
        shape.base.locked = true;
        assert!(
            !selected_shape_body_hit(
                &Element::Shape(shape.clone()),
                "rectangle",
                Point { x: 60., y: 40. },
                10.
            )
            .unwrap()
        );
        shape.base.locked = false;
        shape.base.visible = false;
        assert!(
            !selected_shape_body_hit(
                &Element::Shape(shape),
                "rectangle",
                Point { x: 60., y: 40. },
                10.
            )
            .unwrap()
        );

        let mut shape = line("arrow", Vec::new());
        shape.end_y = 120.;
        shape.style.stroke_width = 2.;
        let element = Element::Shape(shape);
        assert!(
            element.hit_test(Point { x: 100., y: 25. }, 10.).unwrap(),
            "inside the box, far from the diagonal path"
        );
        assert!(
            !selected_shape_body_hit(&element, "arrow", Point { x: 100., y: 25. }, 10.).unwrap()
        );
        // (60, 70) is an independently known sample on the diagonal.
        assert!(
            selected_shape_body_hit(&element, "arrow", Point { x: 60., y: 79.9 }, 10.).unwrap()
        );
        assert!(
            !selected_shape_body_hit(&element, "arrow", Point { x: 60., y: 85. }, 10.).unwrap()
        );
        assert!(
            selected_shape_body_hit(
                &element,
                "arrow",
                Point {
                    x: f64::NAN,
                    y: 70.
                },
                10.
            )
            .is_err()
        );
        assert!(selected_shape_body_hit(&element, "arrow", Point { x: 60., y: 70. }, -1.).is_err());
        let document = Document::new_capture("fixture", 200., 100., None);
        assert!(
            !selected_shape_body_hit(
                &document.elements[0],
                "rectangle",
                Point { x: 60., y: 40. },
                10.
            )
            .unwrap()
        );
    }

    #[test]
    fn curve_slider_matches_shipping_bend_and_straightens_near_zero() {
        let mut shape = line("arrow", Vec::new());
        apply_curve_edit(&mut shape, CurveEdit::Bend { bend: 0.25 }).unwrap();
        assert_eq!(shape.controls, [Point { x: 60., y: 45. }]);
        assert!((curve_bend_amount(&shape) - 0.25).abs() < 1e-12);
        let handles = curve_handles(&shape).unwrap();
        assert_eq!(handles.bend_percent, 25.);
        assert!(handles.slider && handles.starters.is_empty());
        assert_eq!(handles.straighten_label, "Straighten arrow");
        apply_curve_edit(&mut shape, CurveEdit::Bend { bend: 0.004 }).unwrap();
        assert!(shape.controls.is_empty());
        assert_eq!(curve_handles(&shape).unwrap().starters.len(), 3);
        assert!(apply_curve_edit(&mut shape, CurveEdit::Bend { bend: f64::NAN }).is_err());
    }

    #[test]
    fn curve_points_insert_remove_move_and_straighten() {
        let mut shape = line("line", Vec::new());
        // Dragging a starter dot materializes all three starters.
        apply_curve_edit(
            &mut shape,
            CurveEdit::Move {
                handle: CurveHandle::StarterControl { index: 1 },
                point: Point { x: 60., y: 50. },
            },
        )
        .unwrap();
        assert_eq!(
            shape.controls,
            [
                Point { x: 35., y: 20. },
                Point { x: 60., y: 50. },
                Point { x: 85., y: 20. }
            ]
        );
        let handles = curve_handles(&shape).unwrap();
        assert!(!handles.slider);
        assert_eq!(curve_bend_amount(&shape), 0.);
        // Insert lands in path order near the requested point.
        let (on_path, index, _) = closest_point_on_curve(&shape, Point { x: 100., y: 20. });
        assert_eq!(index, 3);
        apply_curve_edit(&mut shape, CurveEdit::Insert { point: on_path }).unwrap();
        assert_eq!(shape.controls.len(), 4);
        assert_eq!(shape.controls[3], on_path);
        apply_curve_edit(&mut shape, CurveEdit::Remove { index: 0 }).unwrap();
        assert_eq!(shape.controls.len(), 3);
        apply_curve_edit(&mut shape, CurveEdit::Remove { index: 9 }).unwrap();
        assert_eq!(shape.controls.len(), 3);
        apply_curve_edit(
            &mut shape,
            CurveEdit::Move {
                handle: CurveHandle::Control { index: 0 },
                point: Point { x: 61., y: 70. },
            },
        )
        .unwrap();
        assert_eq!(shape.controls[0], Point { x: 61., y: 70. });
        apply_curve_edit(&mut shape, CurveEdit::Straighten).unwrap();
        assert!(shape.controls.is_empty());
        // Closed shapes ignore curve edits.
        let mut rectangle = line("rectangle", Vec::new());
        apply_curve_edit(&mut rectangle, CurveEdit::Bend { bend: 0.5 }).unwrap();
        assert!(rectangle.controls.is_empty());
        assert!(curve_handles(&rectangle).is_none());
    }

    #[test]
    fn shortening_an_arrow_thins_it_and_endpoints_move() {
        let mut shape = line("arrow", Vec::new());
        shape.style.stroke_width = 10.;
        apply_curve_edit(
            &mut shape,
            CurveEdit::Move {
                handle: CurveHandle::End,
                point: Point { x: 60., y: 20. },
            },
        )
        .unwrap();
        assert_eq!((shape.end_x, shape.end_y), (60., 20.));
        assert_eq!(shape.style.stroke_width, 5.);
        let mut plain = line("line", Vec::new());
        plain.style.stroke_width = 10.;
        apply_curve_edit(
            &mut plain,
            CurveEdit::Move {
                handle: CurveHandle::Start,
                point: Point { x: 100., y: 20. },
            },
        )
        .unwrap();
        assert_eq!((plain.base.x, plain.style.stroke_width), (100., 10.));
    }

    #[test]
    fn handle_hits_and_hints_follow_shipping_priority() {
        let shape = line("line", Vec::new());
        assert_eq!(
            hit_test_curve_handle(&shape, Point { x: 11., y: 21. }, 6.),
            Some(CurveHandle::Start)
        );
        assert_eq!(
            hit_test_curve_handle(&shape, Point { x: 60., y: 26. }, 6.),
            Some(CurveHandle::StarterControl { index: 1 })
        );
        assert_eq!(
            curve_hover_hint(&shape, Point { x: 60., y: 22. }, 6.),
            Some("Drag a dot to curve · Double-click the path to add points")
        );
        assert_eq!(
            curve_hover_hint(&shape, Point { x: 47., y: 22. }, 6.),
            Some("Double-click to add a curve point")
        );
        assert_eq!(
            curve_hover_hint(&shape, Point { x: 110., y: 20. }, 6.),
            Some("Drag to move endpoint")
        );
        assert_eq!(curve_hover_hint(&shape, Point { x: 60., y: 80. }, 6.), None);
        let curved = line("line", vec![Point { x: 60., y: 50. }]);
        assert_eq!(
            curve_hover_hint(&curved, Point { x: 60., y: 50. }, 6.),
            Some("Double-click to remove curve point")
        );
        let mut locked = curved.clone();
        locked.base.locked = true;
        assert_eq!(
            curve_hover_hint(&locked, Point { x: 60., y: 50. }, 6.),
            None
        );
    }

    #[test]
    fn rotated_curves_hit_in_local_space_and_keep_the_start_in_place() {
        let mut shape = line("line", Vec::new());
        shape.base.rotation = Some(std::f64::consts::FRAC_PI_2);
        let handles = curve_handles(&shape).unwrap();
        // The middle starter sits near the pivot; the ends swing vertical.
        assert!((handles.starters[1].x - 60.).abs() < 1.);
        assert!((handles.start.x - handles.end.x).abs() < 1e-9);
        assert!((handles.end.y - handles.start.y - 100.).abs() < 1e-9);
        assert_eq!(
            hit_test_curve_handle(&shape, handles.start, 4.),
            Some(CurveHandle::Start)
        );
        let start_before = handles.start;
        apply_curve_edit(&mut shape, CurveEdit::Bend { bend: 0.5 }).unwrap();
        let start_after = curve_handles(&shape).unwrap().start;
        assert!((start_before.x - start_after.x).abs() < 1e-6);
        assert!((start_before.y - start_after.y).abs() < 1e-6);
    }

    #[test]
    fn curved_line_round_trips_through_layer_edit_and_json() {
        let mut document = Document::new_capture("fixture:base", 200., 120., None);
        document
            .elements
            .push(Element::Shape(line("arrow", Vec::new())));
        document
            .edit_layer(
                "line",
                LayerEdit::Curve {
                    edit: CurveEdit::Bend { bend: -0.4 },
                },
            )
            .unwrap();
        let json = serde_json::to_string(&document).unwrap();
        assert!(json.contains("\"controls\":[{\"x\":60.0,\"y\":-20.0}]"));
        let reopened: Document = serde_json::from_str(&json).unwrap();
        assert_eq!(reopened, document);
        let edit: LayerEdit = serde_json::from_value(serde_json::json!({
            "action": "curve",
            "edit": {"kind": "move", "handle": {"kind": "starter_control", "index": 2},
                     "point": {"x": 1.0, "y": 2.0}}
        }))
        .unwrap();
        assert!(matches!(edit, LayerEdit::Curve { .. }));
        // Locked layers still reject canvas curve-dot drags.
        let mut locked = reopened.clone();
        locked
            .edit_layer("line", LayerEdit::Lock { locked: true })
            .unwrap();
        let before = locked.clone();
        locked
            .edit_layer(
                "line",
                LayerEdit::Curve {
                    edit: CurveEdit::Move {
                        handle: CurveHandle::Control { index: 0 },
                        point: Point { x: 70., y: 80. },
                    },
                },
            )
            .unwrap();
        assert_eq!(locked, before);
    }

    #[test]
    fn locked_curve_properties_edit_without_enabling_canvas_edits() {
        for shape in ["line", "arrow"] {
            for visible in [false, true] {
                let mut stroke = line(
                    shape,
                    vec![Point { x: 30., y: 40. }, Point { x: 80., y: 10. }],
                );
                stroke.base.locked = true;
                stroke.base.visible = visible;
                let mut document = Document::new_capture("fixture:base", 200., 120., None);
                document.elements.push(Element::Shape(stroke.clone()));
                let mut history = crate::editor::DocumentHistory::new(document);
                let mut bent = history.current().clone();
                bent.edit_layer(
                    "line",
                    LayerEdit::Curve {
                        edit: CurveEdit::Bend { bend: 0.25 },
                    },
                )
                .unwrap();
                let mut expected = stroke.clone();
                expected.controls = vec![Point { x: 60., y: 45. }];
                assert_eq!(bent.elements[1], Element::Shape(expected.clone()));
                history.commit(bent.clone());
                history.undo();
                assert_eq!(history.current().elements[1], Element::Shape(stroke));
                history.redo();
                assert_eq!(history.current(), &bent);
                for edit in [
                    CurveEdit::Insert {
                        point: Point { x: 70., y: 75. },
                    },
                    CurveEdit::Remove { index: 0 },
                    CurveEdit::Move {
                        handle: CurveHandle::Control { index: 0 },
                        point: Point { x: 70., y: 75. },
                    },
                ] {
                    bent.edit_layer("line", LayerEdit::Curve { edit }).unwrap();
                    assert_eq!(bent, *history.current(), "locked canvas edits are ignored");
                }
                bent.edit_layer(
                    "line",
                    LayerEdit::Curve {
                        edit: CurveEdit::Straighten,
                    },
                )
                .unwrap();
                expected.controls.clear();
                assert_eq!(bent.elements[1], Element::Shape(expected));
                let reopened: Document =
                    serde_json::from_str(&serde_json::to_string(&bent).unwrap()).unwrap();
                assert_eq!(reopened, bent, "lock and visibility survive the draft");
            }
        }
    }
}
