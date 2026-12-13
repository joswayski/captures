//! Shipping's canvas size hints over the page: the Trim edges hover preview
//! (`.screenshot-canvas-trim-hint`), shown while Trim edges is hovered or
//! focused, and the Expand canvas action for a selected layer hanging past
//! the canvas, with its overflow tint and, while the action is hovered, the
//! dashed ghost of the grown canvas and its edge blooms. The shared
//! `trim_preview` and `canvas_expand_preview` own the geometry and the
//! `TRIM_*` / `SNAP_*` constants the look, as for GTK and AppKit, which also
//! tint the overflow rather than repainting the layer's off-canvas pixels.
//! The grown canvas's glow is its own composition layer, breathed and
//! sprinkled with particles by the compositor (`glow_motion`).
use captures_app::editor::{LayerEdit, Point, Rect as DocRect};
use captures_app::editor_canvas::{
    self as editor_canvas, CanvasEdge, CanvasExpandPreview, CanvasTrimPreview, EXPAND_CANVAS,
    EXPAND_GLOW_ALPHA, EXPAND_GLOW_BAR, EXPAND_GLOW_DEPTH, EXPAND_GLOW_HALO, EXPAND_PARTICLE_ALPHA,
    SNAP_BLOOM_STOPS, TRIM_BLOOM, TRIM_BLOOM_STOPS, TRIM_EDGE_BAR, TRIM_KEEP_ALPHA,
    TRIM_KEEP_GLOW_ALPHA, TRIM_KEEP_RADIUS, TRIM_KEEP_WIDTH, TRIM_REGION_ALPHA, TRIM_RGB,
};
use captures_app::editor_session::Request;
use captures_app::motion::{SNAP_BLOOM_REST_OPACITY, SNAP_PARTICLES, SnapParticlePose};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::*;

use super::import::hint_bloom;
use super::{Editor, Gesture, Layer, SEGMENTS, Target};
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

/// A CSS `box-shadow: inset 0 0 <blur> <color>` on a square box, as 2 px
/// bands inside it following the Gaussian tail, like `gfx::glow` outside.
fn inset_glow(
    dc: &ID2D1DeviceContext,
    r: D2D_RECT_F,
    blur: f32,
    color: D2D1_COLOR_F,
) -> Result<()> {
    let room = ((r.right - r.left).min(r.bottom - r.top) / 2.).max(0.);
    let sigma = (blur / 2.).max(0.5);
    let band = 2.;
    let mut d = 0.;
    while d < blur.min(room) {
        let z = (d + band / 2.) / sigma / std::f32::consts::SQRT_2;
        let a = 0.147;
        let z2 = z * z;
        let erf = (1. - (-z2 * (4. / std::f32::consts::PI + a * z2) / (1. + a * z2)).exp()).sqrt();
        let alpha = color.a * 0.5 * (1. - erf);
        let to = (d + band).min(room);
        gfx::ring(dc, r, 0., -to, -d, D2D1_COLOR_F { a: alpha, ..color })?;
        d += band;
    }
    Ok(())
}

/// An edge light's look: shipping's `-expand-edge` (accent) and
/// `-trim-edge` (red) share its shape.
#[derive(Clone, Copy)]
pub(super) struct Light<'a> {
    pub color: D2D1_COLOR_F,
    /// The pill's thickness and the bloom's depth.
    pub bar: f32,
    pub depth: f32,
    pub stops: [(f64, f64); 4],
    /// The pill's `box-shadow` glows: blur and alpha.
    pub halo: &'a [(f32, f32)],
}

/// The pill straddling `edge` of `b` (1 px past each end) with its glows,
/// and the bloom outward from it.
pub(super) fn edge_light(
    dc: &ID2D1DeviceContext,
    b: D2D_RECT_F,
    edge: CanvasEdge,
    light: &Light<'_>,
) -> Result<()> {
    let Light {
        color,
        bar,
        depth,
        stops,
        halo,
    } = *light;
    // Shipping offsets each `::after` 2 px out from the edge.
    let (pill, bloom, angle) = match edge {
        CanvasEdge::Top => (
            rect(b.left - 1., b.top - 2., b.right + 1., b.top - 2. + bar),
            rect(b.left, b.top - depth, b.right, b.top),
            0.,
        ),
        CanvasEdge::Bottom => (
            rect(
                b.left - 1.,
                b.bottom + 2. - bar,
                b.right + 1.,
                b.bottom + 2.,
            ),
            rect(b.left, b.bottom, b.right, b.bottom + depth),
            180.,
        ),
        CanvasEdge::Left => (
            rect(b.left - 2., b.top - 1., b.left - 2. + bar, b.bottom + 1.),
            rect(b.left - depth, b.top, b.left, b.bottom),
            270.,
        ),
        CanvasEdge::Right => (
            rect(b.right + 2. - bar, b.top - 1., b.right + 2., b.bottom + 1.),
            rect(b.right, b.top, b.right + depth, b.bottom),
            90.,
        ),
    };
    hint_bloom(dc, color, bloom, angle, stops)?;
    for &(blur, alpha) in halo.iter().rev() {
        gfx::glow(
            dc,
            pill,
            bar / 2.,
            blur,
            D2D1_COLOR_F {
                a: color.a * alpha,
                ..color
            },
        )?;
    }
    gfx::fill_round(dc, pill, bar / 2., color)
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

    /// `.screenshot-canvas-trim-hint`: the discarded margins tinted red, the
    /// dashed rectangle that stays, and a red pill with an outward bloom on
    /// each cut edge.
    pub(super) fn draw_trim_hint(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let Some(preview) = self.trim_hint() else {
            return Ok(());
        };
        for (_, region) in &preview.regions {
            let Some(r) = self.well_rect(*region) else {
                continue;
            };
            gfx::fill(dc, r, trim_red(TRIM_REGION_ALPHA))?;
            inset_glow(dc, r, 24., trim_red(0.12))?;
        }
        let Some(keep) = self.well_rect(preview.keep) else {
            return Ok(());
        };
        let radius = TRIM_KEEP_RADIUS as f32;
        // `0 0 0 1px .1, 0 0 22px .18` and the 1.5 px dashed border.
        gfx::glow(dc, keep, radius, 22., trim_red(TRIM_KEEP_GLOW_ALPHA))?;
        gfx::ring(dc, keep, radius, 0., 1., trim_red(0.1))?;
        let width = TRIM_KEEP_WIDTH as f32;
        let inset = width / 2.;
        unsafe {
            // A CSS dashed border's dashes are about three widths long.
            let style = self.g.factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    dashStyle: D2D1_DASH_STYLE_CUSTOM,
                    miterLimit: 10.,
                    ..Default::default()
                },
                Some(&[3., 3.]),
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
        for edge in &preview.edges {
            edge_light(
                dc,
                keep,
                *edge,
                &Light {
                    color: trim_red(1.),
                    bar: TRIM_EDGE_BAR as f32,
                    depth: TRIM_BLOOM as f32,
                    stops: TRIM_BLOOM_STOPS,
                    halo: &[(8., 0.95), (20., 0.55), (32., 0.32)],
                },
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
            // Covers TRIM_BLOOM (32 px), 32 px edge halo, 22 px keep glow and
            // the 2 px outward edge bar.
            let pad = (TRIM_BLOOM as f32).max(36.) + 4.;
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

    /// The overflow tint over each off-canvas gap; the glow layer draws the
    /// rest (`draw_expand_glow`).
    pub(super) fn draw_expand_hint(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let live = self.live_expand();
        let Some(preview) = live
            .as_ref()
            .or_else(|| self.expand_target().map(|(_, preview)| preview))
        else {
            return Ok(());
        };
        let accent = self.t.color("theme-accent");
        let tint = |a: f32| D2D1_COLOR_F {
            a: accent.a * a,
            ..accent
        };
        for gap in &preview.gaps {
            let Some(r) = self.well_rect(*gap) else {
                continue;
            };
            gfx::fill(dc, r, tint(0.16))?;
            gfx::border(dc, r, 0., 1., tint(0.5))?;
        }
        Ok(())
    }

    /// What the glow layer shows: the grown canvas while a layer is dragged
    /// past the edge or the action is hovered, with particles only for the
    /// hovered action (shipping's armed hint).
    pub(super) fn expand_glow(&self) -> Option<(CanvasExpandPreview, bool)> {
        if let Some(live) = self.live_expand() {
            return Some((live, false));
        }
        self.expand_armed()
            .then(|| self.expand_target().map(|(_, p)| (p.clone(), true)))
            .flatten()
    }

    /// The glow's ghost in well DIPs.
    pub(super) fn expand_ghost(&self, preview: &CanvasExpandPreview) -> Option<D2D_RECT_F> {
        self.well_rect(preview.rect)
    }

    /// The glow layer: an accent bloom and bar outside every crossed edge
    /// of the grown canvas and its dashed outline. The compositor breathes
    /// the whole layer and moves the particles, so none of it redraws
    /// while it animates.
    pub(super) fn draw_expand_glow(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let Some((preview, _)) = self.expand_glow() else {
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
        let halo = EXPAND_GLOW_HALO.map(|(blur, alpha)| (blur as f32, alpha as f32));
        let light = Light {
            color: accent,
            bar: EXPAND_GLOW_BAR as f32,
            depth: EXPAND_GLOW_DEPTH as f32,
            stops: SNAP_BLOOM_STOPS.map(|(at, alpha)| (at, alpha * EXPAND_GLOW_ALPHA)),
            halo: &halo,
        };
        for edge in &preview.edges {
            edge_light(dc, ghost, *edge, &light)?;
        }
        // `.screenshot-canvas-expand-ghost`: `0 0 0 1px .08` and a 1.5 px
        // dashed border at .42, 2 px at .82 on the crossed sides.
        gfx::ring(dc, ghost, 3., 0., 1., tint(0.08))?;
        unsafe {
            let style = self.g.factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    dashStyle: D2D1_DASH_STYLE_CUSTOM,
                    miterLimit: 10.,
                    ..Default::default()
                },
                Some(&[3., 3.]),
            )?;
            let at = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
            let (l, t, r, b) = (ghost.left, ghost.top, ghost.right, ghost.bottom);
            for (edge, from, to) in [
                (CanvasEdge::Top, (l, t), (r, t)),
                (CanvasEdge::Right, (r, t), (r, b)),
                (CanvasEdge::Bottom, (r, b), (l, b)),
                (CanvasEdge::Left, (l, b), (l, t)),
            ] {
                let crossed = preview.edges.contains(&edge);
                let width = if crossed { 2. } else { 1.5 };
                // Inside the border box, as CSS draws a border.
                let inset = width / 2.;
                let (dx, dy) = match edge {
                    CanvasEdge::Top => (0., inset),
                    CanvasEdge::Right => (-inset, 0.),
                    CanvasEdge::Bottom => (0., -inset),
                    CanvasEdge::Left => (inset, 0.),
                };
                dc.DrawLine(
                    at(from.0 + dx, from.1 + dy),
                    at(to.0 + dx, to.1 + dy),
                    &gfx::brush(dc, tint(if crossed { 0.82 } else { 0.42 }))?,
                    width,
                    &style,
                );
            }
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

/// What the glow layer last drew: its edges, its ghost in quarter pixels
/// and whether it sheds particles.
#[derive(Clone, PartialEq)]
pub(super) struct GlowKey {
    edges: Vec<CanvasEdge>,
    ghost: [i32; 4],
    particles: bool,
}

/// The particle dot's size in DIPs: a 4 DIP core in a soft 8 DIP halo,
/// scaled to each seed's diameter.
const DOT: f32 = 8.;
const DOT_CORE: f32 = 4.;

/// A repeating compositor animation through `values` sampled evenly over
/// `period` seconds after holding `values[0]` for `delay`, as straight
/// segments.
fn looped(
    dcomp: &IDCompositionDesktopDevice,
    delay: f32,
    period: f32,
    values: &[f32],
) -> Result<IDCompositionAnimation> {
    let step = period / (values.len() - 1) as f32;
    unsafe {
        let animation = dcomp.CreateAnimation()?;
        if delay > 0. {
            animation.AddCubic(0., values[0], 0., 0., 0.)?;
        }
        for (k, pair) in values.windows(2).enumerate() {
            let at = delay + step * k as f32;
            animation.AddCubic(f64::from(at), pair[0], (pair[1] - pair[0]) / step, 0., 0.)?;
        }
        animation.AddRepeat(f64::from(delay + period), f64::from(period))?;
        Ok(animation)
    }
}

impl Editor {
    /// Show, hide and redraw the glow layer when what it shows changed;
    /// runs before every frame with `place_expand`.
    fn sync_glow(&mut self) {
        let key = self.expand_glow().and_then(|(preview, particles)| {
            let g = self.expand_ghost(&preview)?;
            let q = |v: f32| (v * self.scale * 4.).round() as i32;
            Some(GlowKey {
                edges: preview.edges,
                ghost: [q(g.left), q(g.top), q(g.right), q(g.bottom)],
                particles,
            })
        });
        if key == self.glow_key {
            return;
        }
        let shown = key.is_some();
        if shown != self.glow_key.is_some() {
            // A newly shown glow starts breathing from its dim end.
            self.glow_breathe = shown;
        }
        let particles = |k: &Option<GlowKey>| k.as_ref().is_some_and(|k| k.particles);
        if particles(&key) || particles(&self.glow_key) {
            self.glow_particles_dirty = true;
        }
        self.glow_key = key;
        let node = self.glow_node;
        self.set_visible(node, shown);
        self.nodes[node].dirty = shown;
        self.need = true;
    }

    /// Start the glow's breathing and (re)build its particles on the
    /// compositor: no redraw, no timer.
    pub(super) fn glow_motion(&mut self, dcomp: &IDCompositionDesktopDevice) -> Result<()> {
        let Some(visual) = self.visuals[self.glow_node].clone() else {
            return Ok(());
        };
        if std::mem::take(&mut self.glow_breathe) {
            unsafe {
                if self.reduced_motion {
                    visual.SetOpacity2(SNAP_BLOOM_REST_OPACITY as f32)?;
                } else {
                    // `drop-snap-bloom-breathe`: 0.82 ↔ 1 over 1.6 s, eased.
                    let half = 0.8;
                    let (q, c) = (3. / (half * half), -2. / (half * half * half));
                    let d = 1. - 0.82;
                    let animation = dcomp.CreateAnimation()?;
                    animation.AddCubic(0., 0.82, 0., d * q, d * c)?;
                    animation.AddCubic(f64::from(half), 1., 0., -d * q, -d * c)?;
                    animation.AddRepeat(f64::from(2. * half), f64::from(2. * half))?;
                    visual.SetOpacity(&animation)?;
                }
            }
        }
        if !std::mem::take(&mut self.glow_particles_dirty) {
            return Ok(());
        }
        for particle in self.glow_particles.drain(..) {
            unsafe { visual.RemoveVisual(&particle)? };
        }
        let Some(key) = self.glow_key.clone().filter(|k| k.particles) else {
            return Ok(());
        };
        if self.reduced_motion {
            return Ok(());
        }
        let s = self.scale;
        let px = (DOT * s).ceil().max(1.) as u32;
        if self.glow_dot.as_ref().is_none_or(|(_, size)| *size != px) {
            let surface = self.g.surface(px, px)?;
            let accent = self.t.color("theme-accent");
            let at = |a: f32| D2D1_COLOR_F {
                a: accent.a * a,
                ..accent
            };
            gfx::draw_surface(&surface, (px, px), (s, s), 0., |dc| {
                let ring = |d: f32, a: f32| {
                    let o = (DOT - d) / 2.;
                    gfx::fill_round(dc, rect(o, o, o + d, o + d), d / 2., at(a))
                };
                ring(DOT, 0.12)?;
                ring(DOT * 0.75, 0.25)?;
                ring(DOT_CORE, 1.)
            })?;
            self.glow_dot = Some((surface, px));
        }
        let dot = self.glow_dot.as_ref().expect("dot").0.clone();
        let [l, t, r, b] = key.ghost.map(|v| v as f32 / 4.);
        let half = px as f32 / 2.;
        const SAMPLES: usize = SEGMENTS;
        for edge in &key.edges {
            for seed in SNAP_PARTICLES {
                let (base, dir) = match edge {
                    CanvasEdge::Top => ((l + (r - l) * seed.along as f32, t), (0., -1.)),
                    CanvasEdge::Bottom => ((l + (r - l) * seed.along as f32, b), (0., 1.)),
                    CanvasEdge::Left => ((l, t + (b - t) * seed.along as f32), (-1., 0.)),
                    CanvasEdge::Right => ((r, t + (b - t) * seed.along as f32), (1., 0.)),
                };
                let poses: Vec<_> = (0..=SAMPLES)
                    .map(|k| {
                        let p = (k as f64 / SAMPLES as f64).min(0.9999);
                        seed.pose(seed.delay_ms + p * seed.duration_ms, false)
                    })
                    .collect();
                let track = |f: &dyn Fn(Option<&SnapParticlePose>) -> f32| -> Vec<f32> {
                    poses.iter().map(|p| f(p.as_ref())).collect()
                };
                let outward = |p: Option<&SnapParticlePose>| p.map_or(0., |p| p.outward as f32) * s;
                let xs = track(&|p| base.0 - half + dir.0 * outward(p));
                let ys = track(&|p| base.1 - half + dir.1 * outward(p));
                let scales =
                    track(&|p| p.map_or(0.2, |p| p.scale as f32) * seed.size as f32 / DOT_CORE);
                let alphas =
                    track(&|p| p.map_or(0., |p| p.opacity as f32) * EXPAND_PARTICLE_ALPHA as f32);
                let (delay, period) = (
                    (seed.delay_ms / 1000.) as f32,
                    (seed.duration_ms / 1000.) as f32,
                );
                unsafe {
                    let particle: IDCompositionVisual3 = dcomp.CreateVisual()?.cast()?;
                    particle.SetContent(&dot)?;
                    particle.SetOffsetX(&looped(dcomp, delay, period, &xs)?)?;
                    particle.SetOffsetY(&looped(dcomp, delay, period, &ys)?)?;
                    particle.SetOpacity(&looped(dcomp, delay, period, &alphas)?)?;
                    let scale = dcomp.CreateScaleTransform()?;
                    scale.SetCenterX2(half)?;
                    scale.SetCenterY2(half)?;
                    let grow = looped(dcomp, delay, period, &scales)?;
                    scale.SetScaleX(&grow)?;
                    scale.SetScaleY(&grow)?;
                    // IDCompositionVisual's 2D overload, not Visual3's 4×4 one.
                    let flat: &IDCompositionVisual = &particle;
                    flat.SetTransform(&scale)?;
                    visual.AddVisual(&particle, true, None::<&IDCompositionVisual>)?;
                    self.glow_particles.push(particle);
                }
            }
        }
        Ok(())
    }
}
