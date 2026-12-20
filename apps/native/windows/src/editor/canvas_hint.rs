//! Canvas size hints over the editor page: the Trim edges hover preview and
//! the Expand canvas overflow preview for a selected layer hanging past the
//! canvas. Both use the shared `editor_canvas` geometry and precision edge-rail
//! metrics (no neon blooms or particles). The grown canvas preview sits on its
//! own composition layer so armed breathing runs on the compositor.
use captures_app::editor::{LayerEdit, Point, Rect as DocRect};
use captures_app::editor_canvas::{
    self as editor_canvas, CanvasEdge, CanvasExpandPreview, CanvasTrimPreview, EDGE_BRACKET_ARM,
    EDGE_RAIL_OUTLINE_ALPHA, EDGE_RAIL_THICKNESS, EXPAND_CANVAS, EXPAND_DASH_ALPHA,
    EXPAND_DASH_ARMED_ALPHA, EXPAND_DASH_WIDTH, EXPAND_EXTENSION_ALPHA,
    EXPAND_EXTENSION_ARMED_ALPHA, EXPAND_GAP_ALPHA, TRIM_EDGE_BAR, TRIM_KEEP_ALPHA,
    TRIM_KEEP_RADIUS, TRIM_KEEP_WIDTH, TRIM_REGION_ALPHA, TRIM_RGB,
};
use captures_app::editor_session::Request;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::*;

use super::{Editor, Gesture, Layer, Target};
use crate::gfx::{self, Style, rect};
use crate::scene::Rect;

/// `--trim-rgb` at `alpha`.
fn trim_red(alpha: f64) -> D2D1_COLOR_F {
    let [r, g, b] = TRIM_RGB.map(|c| f32::from(c) / 255.);
    D2D1_COLOR_F {
        r,
        g,
        b,
        a: alpha as f32,
    }
}

/// Crisp solid edge rail along `edge` of `b` with a subtle dark contrast
/// backing and optional inward L-corner brackets (`bracket_arm > 0`).
#[allow(clippy::too_many_arguments)]
pub(super) fn edge_rail(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    b: D2D_RECT_F,
    edge: CanvasEdge,
    color: D2D1_COLOR_F,
    thickness: f32,
    bracket_arm: f32,
    outline_alpha: f32,
) -> Result<()> {
    let (w, h) = (b.right - b.left, b.bottom - b.top);
    if w <= 0. || h <= 0. || color.a <= 0.001 {
        return Ok(());
    }
    let at = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
    let pts: Vec<windows_numerics::Vector2> = match edge {
        CanvasEdge::Top => {
            let arm = if bracket_arm > 0. {
                (editor_canvas::edge_bracket_arm(f64::from(h)) as f32).min(bracket_arm)
            } else {
                0.
            };
            if arm > 0. {
                vec![
                    at(b.left, b.top + arm),
                    at(b.left, b.top),
                    at(b.right, b.top),
                    at(b.right, b.top + arm),
                ]
            } else {
                vec![at(b.left, b.top), at(b.right, b.top)]
            }
        }
        CanvasEdge::Bottom => {
            let arm = if bracket_arm > 0. {
                (editor_canvas::edge_bracket_arm(f64::from(h)) as f32).min(bracket_arm)
            } else {
                0.
            };
            if arm > 0. {
                vec![
                    at(b.left, b.bottom - arm),
                    at(b.left, b.bottom),
                    at(b.right, b.bottom),
                    at(b.right, b.bottom - arm),
                ]
            } else {
                vec![at(b.left, b.bottom), at(b.right, b.bottom)]
            }
        }
        CanvasEdge::Left => {
            let arm = if bracket_arm > 0. {
                (editor_canvas::edge_bracket_arm(f64::from(w)) as f32).min(bracket_arm)
            } else {
                0.
            };
            if arm > 0. {
                vec![
                    at(b.left + arm, b.top),
                    at(b.left, b.top),
                    at(b.left, b.bottom),
                    at(b.left + arm, b.bottom),
                ]
            } else {
                vec![at(b.left, b.top), at(b.left, b.bottom)]
            }
        }
        CanvasEdge::Right => {
            let arm = if bracket_arm > 0. {
                (editor_canvas::edge_bracket_arm(f64::from(w)) as f32).min(bracket_arm)
            } else {
                0.
            };
            if arm > 0. {
                vec![
                    at(b.right - arm, b.top),
                    at(b.right, b.top),
                    at(b.right, b.bottom),
                    at(b.right - arm, b.bottom),
                ]
            } else {
                vec![at(b.right, b.top), at(b.right, b.bottom)]
            }
        }
    };
    let round = D2D1_STROKE_STYLE_PROPERTIES1 {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        lineJoin: D2D1_LINE_JOIN_ROUND,
        ..Default::default()
    };
    unsafe {
        let style = factory.CreateStrokeStyle(&round, None)?;
        let geometry = factory.CreatePathGeometry()?;
        let sink = geometry.Open()?;
        sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
        for &pt in &pts[1..] {
            sink.AddLine(pt);
        }
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        if outline_alpha > 0. {
            let backing = D2D1_COLOR_F {
                r: 0.,
                g: 0.,
                b: 0.,
                a: outline_alpha * color.a,
            };
            dc.DrawGeometry(&geometry, &gfx::brush(dc, backing)?, thickness + 2., &style);
        }
        dc.DrawGeometry(&geometry, &gfx::brush(dc, color)?, thickness, &style);
    }
    Ok(())
}

impl Editor {
    /// The Trim edges preview to draw: while the enabled button is hovered
    /// or focused (shipping's `onPointerEnter` / `onFocus`).
    pub(super) fn trim_hint(&self) -> Option<&CanvasTrimPreview> {
        let on = self.hover == Some(Target::Trim) || self.focus == Some(Target::Trim);
        if !on || !self.enabled(Target::Trim) {
            return None;
        }
        self.presented.as_ref()?.trim_preview.as_ref()
    }

    /// A document rectangle in well DIPs.
    fn well_rect(&self, r: DocRect) -> Option<D2D_RECT_F> {
        let a = self.to_well(Point { x: r.x, y: r.y })?;
        let b = self.to_well(Point {
            x: r.x + r.width,
            y: r.y + r.height,
        })?;
        Some(rect(a.0, a.1, b.0, b.1))
    }

    /// Trim edges hover preview: translucent red discard margins, a crisp
    /// dashed keep outline, and bracketed signal-red cut rails on trimmed edges.
    pub(super) fn draw_trim_hint(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let Some(preview) = self.trim_hint() else {
            return Ok(());
        };
        for (_, region) in &preview.regions {
            let Some(r) = self.well_rect(*region) else {
                continue;
            };
            gfx::fill(dc, r, trim_red(TRIM_REGION_ALPHA))?;
        }
        let Some(keep) = self.well_rect(preview.keep) else {
            return Ok(());
        };
        let radius = TRIM_KEEP_RADIUS as f32;
        let width = TRIM_KEEP_WIDTH as f32;
        let inset = width / 2.;
        if keep.right - keep.left > width && keep.bottom - keep.top > width {
            unsafe {
                let style = self.g.factory.CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES1 {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        dashCap: D2D1_CAP_STYLE_ROUND,
                        dashStyle: D2D1_DASH_STYLE_CUSTOM,
                        miterLimit: 10.,
                        ..Default::default()
                    },
                    Some(&[5. / width, 4. / width]),
                )?;
                dc.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: rect(
                            keep.left + inset,
                            keep.top + inset,
                            keep.right - inset,
                            keep.bottom - inset,
                        ),
                        radiusX: (radius - inset).max(0.),
                        radiusY: (radius - inset).max(0.),
                    },
                    &gfx::brush(dc, trim_red(TRIM_KEEP_ALPHA))?,
                    width,
                    &style,
                );
            }
        }
        for edge in &preview.edges {
            edge_rail(
                dc,
                &self.g.factory,
                keep,
                *edge,
                trim_red(1.),
                TRIM_EDGE_BAR as f32,
                EDGE_BRACKET_ARM as f32,
                EDGE_RAIL_OUTLINE_ALPHA as f32,
            )?;
        }
        Ok(())
    }
}

impl Editor {
    /// The layer the Expand canvas action is for: the selected, visible
    /// layer while it hangs past the canvas, with no drag or open label.
    /// Like shipping's overflow hover, every tool but Crop and the Eraser
    /// offers it, so a label or stroke placed past the edge gets it too.
    pub(super) fn expand_target(&self) -> Option<(&String, &CanvasExpandPreview)> {
        if self.gesture.is_some()
            || self.held_outline.is_some()
            || self.inline.is_some()
            || self.tool == "c"
            || self.tool == "b"
        {
            return None;
        }
        let id = self.selected.as_ref()?;
        let preview = self.presented.as_ref()?.canvas_expand.get(id)?;
        Some((id, preview))
    }

    /// `.screenshot-canvas-expand-action`'s label, as a semibold `text-xs`
    /// layout.
    fn expand_label(&self) -> Option<gfx::Text> {
        let text = self
            .g
            .text(&self.t, Style::Status, EXPAND_CANVAS, 1e4)
            .ok()?;
        let all = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: EXPAND_CANVAS.encode_utf16().count() as u32,
        };
        unsafe { text.layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, all) }.ok()?;
        Some(text)
    }

    /// The action in well DIPs: `padding: s-2 s-4` around the label, centred
    /// `EXPAND_ACTION_GAP` screen pixels past the layer beside its largest gap.
    pub(super) fn expand_rect(&self) -> Option<Rect> {
        let (_, preview) = self.expand_target()?;
        let scale = self.zoom_percent()? / 100.;
        let label = self.expand_label()?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { label.layout.GetMetrics(&mut metrics) }.ok()?;
        let t = &self.t;
        let w = (metrics.widthIncludingTrailingWhitespace + 2. * t.n("s-4")).ceil();
        let h = (t.n("text-xs") * t.n("leading-tight") + 2. * t.n("s-2")).ceil();
        // Just past the overflowing layer, so it never covers it or its grips.
        let center =
            editor_canvas::expand_action_center(preview, scale, [f64::from(w), f64::from(h)]);
        let (x, y) = self.to_well(center)?;
        // Kept inside the canvas well.
        let (ww, wh) = (self.l.well.w, self.l.well.h);
        let left = (x - w / 2.).round().clamp(4., (ww - w - 4.).max(4.));
        let top = (y - h / 2.).round().clamp(4., (wh - h - 4.).max(4.));
        Some(Rect::new(left, top, w, h))
    }

    /// The overflow of a layer being moved, resized, rotated or curved past
    /// the canvas edge, shown live instead of only after release.
    pub(super) fn live_expand(&self) -> Option<CanvasExpandPreview> {
        if !matches!(
            self.gesture,
            Some(
                Gesture::Move { .. }
                    | Gesture::Resize { .. }
                    | Gesture::Rotate { .. }
                    | Gesture::Curve { .. }
            )
        ) {
            return None;
        }
        let (dx, dy) = self.move_offset();
        let outline = self.selection_outline()?.map(|p| Point {
            x: p.x + dx,
            y: p.y + dy,
        });
        let (width, height) = self.document_size()?;
        editor_canvas::canvas_expand_for_bounds(
            editor_canvas::outline_bounds(&outline),
            width,
            height,
        )
    }

    /// Bounding box of `draw_trim_hint` in well DIPs, for overlay dirty rects.
    pub(super) fn trim_hint_bounds(&self) -> Option<Rect> {
        let preview = self.trim_hint()?;
        let mut bounds: Option<Rect> = None;
        let include = |acc: &mut Option<Rect>, r: Rect| {
            *acc = Some(match *acc {
                Some(prev) => super::cover(prev, r),
                None => r,
            });
        };
        for (_, region) in &preview.regions {
            if let Some(r) = self.doc_rect(*region) {
                include(&mut bounds, r);
            }
        }
        if let Some(keep) = self.doc_rect(preview.keep) {
            // Covers the 2 px cut rail and its dark contrast backing.
            let pad = 6.;
            include(
                &mut bounds,
                Rect::new(
                    keep.x - pad,
                    keep.y - pad,
                    keep.w + 2. * pad,
                    keep.h + 2. * pad,
                ),
            );
        }
        bounds
    }

    /// Bounding box of `draw_expand_hint` in well DIPs, for overlay dirty rects.
    pub(super) fn expand_hint_bounds(&self) -> Option<Rect> {
        let live = self.live_expand();
        let preview = live
            .as_ref()
            .or_else(|| self.expand_target().map(|(_, preview)| preview))?;
        let mut bounds: Option<Rect> = None;
        let include = |acc: &mut Option<Rect>, r: Rect| {
            *acc = Some(match *acc {
                Some(prev) => super::cover(prev, r),
                None => r,
            });
        };
        for gap in &preview.gaps {
            if let Some(r) = self.doc_rect(*gap) {
                include(
                    &mut bounds,
                    Rect::new(r.x - 2., r.y - 2., r.w + 4., r.h + 4.),
                );
            }
        }
        bounds
    }

    /// Hovering the action arms the ghost (shipping's `expandButtonHover`).
    pub(super) fn expand_armed(&self) -> bool {
        self.hover == Some(Target::Expand) && self.expand_target().is_some()
    }

    /// Show and place the action, and redraw the overlay when its preview or
    /// armed state changed; runs before every frame.
    pub(super) fn place_expand(&mut self) {
        let Some((_, layered)) = self
            .controls
            .iter()
            .find(|(t, _)| *t == Target::Expand)
            .copied()
        else {
            return;
        };
        let rect = self.expand_rect();
        if let Some(r) = rect {
            self.set_rect(layered.base, r);
            let inner = Rect::new(0., 0., r.w, r.h);
            self.set_rect(layered.lit, inner);
            self.set_rect(layered.ring, inner);
        }
        self.set_visible(layered.base, rect.is_some());
        let shown = self
            .expand_target()
            .map(|(_, preview)| (preview.clone(), self.expand_armed()));
        if shown != self.expand_shown {
            if shown.is_none() && self.focus == Some(Target::Expand) {
                self.set_focus(None, false);
            }
            self.expand_shown = shown;
            self.overlay_changed();
        }
        self.sync_glow();
    }

    /// Shipping `expandCanvasToFitElement`: one layer edit, one undo step.
    pub(super) fn expand_canvas(&mut self) {
        let Some((id, _)) = self.expand_target() else {
            return;
        };
        let request = Request::Layer {
            id: id.clone(),
            edit: LayerEdit::ExpandCanvas,
        };
        self.submit(request);
    }

    /// Quiet overflow wash over each off-canvas gap; the expand layer draws the
    /// added canvas strips, dashed connectors, and bracketed rails (`draw_expand_glow`).
    pub(super) fn draw_expand_hint(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let live = self.live_expand();
        let Some(preview) = live
            .as_ref()
            .or_else(|| self.expand_target().map(|(_, preview)| preview))
        else {
            return Ok(());
        };
        let accent = self.t.color("theme-accent");
        let wash = D2D1_COLOR_F {
            a: accent.a * EXPAND_GAP_ALPHA as f32,
            ..accent
        };
        for gap in &preview.gaps {
            let Some(r) = self.well_rect(*gap) else {
                continue;
            };
            gfx::fill(dc, r, wash)?;
        }
        Ok(())
    }

    /// What the expand layer shows: the grown canvas while a layer is dragged
    /// past the edge or the action is hovered, plus whether the action is armed.
    pub(super) fn expand_glow(&self) -> Option<(CanvasExpandPreview, bool)> {
        if let Some(live) = self.live_expand() {
            return Some((live, false));
        }
        self.expand_armed()
            .then(|| self.expand_target().map(|(_, p)| (p.clone(), true)))
            .flatten()
    }

    /// The grown canvas ghost in well DIPs.
    pub(super) fn expand_ghost(&self, preview: &CanvasExpandPreview) -> Option<D2D_RECT_F> {
        self.well_rect(preview.rect)
    }

    /// The expand layer: subtle fill over only the newly added canvas strips,
    /// crisp dashed perimeter on non-expanded sides, and bracketed accent rails
    /// on every crossed side. When armed, the compositor breathes opacity gently.
    pub(super) fn draw_expand_glow(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let Some((preview, armed)) = self.expand_glow() else {
            return Ok(());
        };
        let Some(ghost) = self.expand_ghost(&preview) else {
            return Ok(());
        };
        let accent = self.t.color("theme-accent");
        let tint = |a: f32| D2D1_COLOR_F {
            a: accent.a * a,
            ..accent
        };
        if let Some((width, height)) = self.document_size() {
            let canvas = DocRect {
                x: 0.,
                y: 0.,
                width,
                height,
            };
            let fill = tint(if armed {
                EXPAND_EXTENSION_ARMED_ALPHA as f32
            } else {
                EXPAND_EXTENSION_ALPHA as f32
            });
            for strip in editor_canvas::expand_extension_strips(preview.rect, canvas) {
                if let Some(r) = self.well_rect(strip) {
                    gfx::fill(dc, r, fill)?;
                }
            }
        }
        let dash_width = EXPAND_DASH_WIDTH as f32;
        let dash_alpha = if armed {
            EXPAND_DASH_ARMED_ALPHA as f32
        } else {
            EXPAND_DASH_ALPHA as f32
        };
        unsafe {
            let style = self.g.factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    dashStyle: D2D1_DASH_STYLE_CUSTOM,
                    miterLimit: 10.,
                    ..Default::default()
                },
                Some(&[5. / dash_width, 4. / dash_width]),
            )?;
            let at = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
            let (l, t, r, b) = (ghost.left, ghost.top, ghost.right, ghost.bottom);
            let brush = gfx::brush(dc, tint(dash_alpha))?;
            for (edge, from, to) in [
                (CanvasEdge::Top, (l, t), (r, t)),
                (CanvasEdge::Right, (r, t), (r, b)),
                (CanvasEdge::Bottom, (r, b), (l, b)),
                (CanvasEdge::Left, (l, b), (l, t)),
            ] {
                if preview.edges.contains(&edge) {
                    continue;
                }
                dc.DrawLine(
                    at(from.0, from.1),
                    at(to.0, to.1),
                    &brush,
                    dash_width,
                    &style,
                );
            }
        }
        for edge in &preview.edges {
            edge_rail(
                dc,
                &self.g.factory,
                ghost,
                *edge,
                accent,
                EDGE_RAIL_THICKNESS as f32,
                EDGE_BRACKET_ARM as f32,
                EDGE_RAIL_OUTLINE_ALPHA as f32,
            )?;
        }
        Ok(())
    }

    /// `.screenshot-canvas-expand-action`: accent with `shadow-md`, the label
    /// in `theme-accent-ink`; hover and keyboard focus brighten it 8 %.
    pub(super) fn draw_expand_action(
        &self,
        dc: &ID2D1DeviceContext,
        layer: Layer,
        (w, h): (f32, f32),
    ) -> Result<()> {
        let t = &self.t;
        let all = rect(0., 0., w, h);
        let radius = t.n("r-sm");
        let accent = t.color("theme-accent");
        match layer {
            Layer::Ring => gfx::ring(dc, all, radius, 2., 4., accent),
            Layer::Base | Layer::Lit => {
                let fill = if layer == Layer::Lit {
                    let up = |c: f32| (c * 1.08).min(1.);
                    D2D1_COLOR_F {
                        r: up(accent.r),
                        g: up(accent.g),
                        b: up(accent.b),
                        a: accent.a,
                    }
                } else {
                    gfx::shadow(dc, all, radius, t.shadow("shadow-md"))?;
                    accent
                };
                gfx::fill_round(dc, all, radius, fill)?;
                let Some(label) = self.expand_label() else {
                    return Ok(());
                };
                let mut metrics = DWRITE_TEXT_METRICS::default();
                unsafe { label.layout.GetMetrics(&mut metrics)? };
                gfx::text(
                    dc,
                    &label,
                    ((w - metrics.widthIncludingTrailingWhitespace) / 2.).round(),
                    ((h - metrics.height) / 2.).round(),
                    t.color("theme-accent-ink"),
                )
            }
        }
    }
}

/// What the expand layer last drew: its crossed edges, its ghost in quarter
/// pixels, and whether the Expand canvas action is armed.
#[derive(Clone, PartialEq)]
pub(super) struct GlowKey {
    edges: Vec<CanvasEdge>,
    ghost: [i32; 4],
    armed: bool,
}

impl Editor {
    /// Show, hide and redraw the expand layer when what it shows changed;
    /// runs before every frame with `place_expand`.
    fn sync_glow(&mut self) {
        let key = self.expand_glow().and_then(|(preview, armed)| {
            let g = self.expand_ghost(&preview)?;
            let q = |v: f32| (v * self.scale * 4.).round() as i32;
            Some(GlowKey {
                edges: preview.edges,
                ghost: [q(g.left), q(g.top), q(g.right), q(g.bottom)],
                armed,
            })
        });
        if key == self.glow_key {
            return;
        }
        let shown = key.is_some();
        let was_armed = self.glow_key.as_ref().is_some_and(|k| k.armed);
        let is_armed = key.as_ref().is_some_and(|k| k.armed);
        if shown != self.glow_key.is_some() || is_armed != was_armed {
            self.glow_breathe = shown;
        }
        self.glow_key = key;
        let node = self.glow_node;
        self.set_visible(node, shown);
        self.nodes[node].dirty = shown;
        self.need = true;
    }

    /// Set the expand layer's compositor opacity: static 1.0 during live drag or
    /// reduced motion, and a calm 0.88 ↔ 1.0 breath when hovering Expand canvas.
    pub(super) fn glow_motion(&mut self, dcomp: &IDCompositionDesktopDevice) -> Result<()> {
        let Some(visual) = self.visuals[self.glow_node].clone() else {
            return Ok(());
        };
        if std::mem::take(&mut self.glow_breathe) {
            let armed = self.glow_key.as_ref().is_some_and(|k| k.armed);
            unsafe {
                if self.reduced_motion || !armed {
                    visual.SetOpacity2(1.)?;
                } else {
                    // `expand_ghost_breathe`: 0.88 ↔ 1.0 over 1.7 s, eased.
                    let half = 0.85_f32;
                    let (q, c) = (3. / (half * half), -2. / (half * half * half));
                    let d = 1. - 0.88;
                    let animation = dcomp.CreateAnimation()?;
                    animation.AddCubic(0., 0.88, 0., d * q, d * c)?;
                    animation.AddCubic(f64::from(half), 1., 0., -d * q, -d * c)?;
                    animation.AddRepeat(f64::from(2. * half), f64::from(2. * half))?;
                    visual.SetOpacity(&animation)?;
                }
            }
        }
        Ok(())
    }
}
