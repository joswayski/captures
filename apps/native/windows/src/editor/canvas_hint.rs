//! Canvas size hints over the editor page: the Trim edges hover preview and
//! the Expand canvas overflow preview for a selected layer hanging past the
//! canvas. Both share the Interstellar photon-horizon optical edge system
//! (layered elliptical coronas, incandescent core filament, and radial-gradient
//! accretion embers) from `captures_app::editor_canvas`.
use captures_app::editor::{LayerEdit, Point, Rect as DocRect};
use captures_app::editor_canvas::{
    self as editor_canvas, CanvasEdge, CanvasExpandPreview, CanvasTrimPreview, EXPAND_CANVAS,
    EXPAND_DASH_ALPHA, EXPAND_DASH_ARMED_ALPHA, EXPAND_DASH_WIDTH, EXPAND_EXTENSION_ALPHA,
    EXPAND_EXTENSION_ARMED_ALPHA, EXPAND_GAP_ALPHA, HORIZON_EXPAND_DEPTH, HORIZON_PARTICLE_COUNT,
    HORIZON_TRIM_DEPTH, TRIM_KEEP_ALPHA, TRIM_KEEP_RADIUS, TRIM_KEEP_WIDTH, TRIM_REGION_ALPHA,
    TRIM_RGB,
};
use captures_app::editor_session::Request;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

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

fn rgba(rgb: [f64; 3], alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: rgb[0] as f32,
        g: rgb[1] as f32,
        b: rgb[2] as f32,
        a: alpha.clamp(0., 1.),
    }
}

fn stop(position: f32, rgb: [f64; 3], alpha: f32) -> D2D1_GRADIENT_STOP {
    D2D1_GRADIENT_STOP {
        position,
        color: rgba(rgb, alpha),
    }
}

/// Interstellar photon-horizon edge effect: layered elliptical optical coronas,
/// tapered silky plasma sheath, razor-hot incandescent core filament, and fine
/// radial-gradient accretion embers drifting outward from `edge` of `b`.
#[allow(clippy::too_many_arguments)]
pub(super) fn horizon_edge(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    b: D2D_RECT_F,
    edge: CanvasEdge,
    accent: D2D1_COLOR_F,
    depth: f32,
    intensity: f32,
    elapsed_s: f64,
    dark: bool,
    reduced_motion: bool,
    particles: bool,
) -> Result<()> {
    let (w, h) = (b.right - b.left, b.bottom - b.top);
    let len = match edge {
        CanvasEdge::Top | CanvasEdge::Bottom => w,
        CanvasEdge::Left | CanvasEdge::Right => h,
    };
    if len <= 1. || depth <= 1. || intensity <= 0.001 {
        return Ok(());
    }
    let pal = editor_canvas::horizon_palette(
        [
            f64::from(accent.r),
            f64::from(accent.g),
            f64::from(accent.b),
        ],
        dark,
    );
    let breathe = if reduced_motion {
        1.
    } else {
        (0.92 + 0.08 * (elapsed_s * std::f64::consts::TAU / 2.2).sin()) as f32
    };
    let strength = (intensity * breathe).clamp(0., 1.);
    let half = len * 0.5;
    let alpha_scale = if dark { 1.0_f32 } else { 0.88_f32 };
    let (cx, cy) = (b.left + w * 0.5, b.top + h * 0.5);
    // Transform into edge-local space where the edge spans [-half, +half] on X
    // and outward points along +Y.
    let local = match edge {
        CanvasEdge::Top => Matrix3x2 {
            M11: 1.,
            M12: 0.,
            M21: 0.,
            M22: -1.,
            M31: cx,
            M32: b.top,
        },
        CanvasEdge::Bottom => Matrix3x2::translation(cx, b.bottom),
        CanvasEdge::Right => Matrix3x2 {
            M11: 0.,
            M12: -1.,
            M21: 1.,
            M22: 0.,
            M31: b.right,
            M32: cy,
        },
        CanvasEdge::Left => Matrix3x2 {
            M11: 0.,
            M12: 1.,
            M21: -1.,
            M22: 0.,
            M31: b.left,
            M32: cy,
        },
    };
    let target: &ID2D1RenderTarget = dc;
    let draw_ellipse =
        |rx: f32, ry: f32, offset_y: f32, stops: &[D2D1_GRADIENT_STOP]| -> Result<()> {
            if rx <= 0.5 || ry <= 0.5 {
                return Ok(());
            }
            unsafe {
                let collection = target.CreateGradientStopCollection(
                    stops,
                    D2D1_GAMMA_2_2,
                    D2D1_EXTEND_MODE_CLAMP,
                )?;
                let center = Vector2 { X: 0., Y: offset_y };
                let brush = target.CreateRadialGradientBrush(
                    &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center,
                        gradientOriginOffset: Vector2::default(),
                        radiusX: rx,
                        radiusY: ry,
                    },
                    None,
                    &collection,
                )?;
                dc.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: center,
                        radiusX: rx,
                        radiusY: ry,
                    },
                    &brush,
                );
            }
            Ok(())
        };
    let linear = |stops: &[D2D1_GRADIENT_STOP],
                  from: Vector2,
                  to: Vector2|
     -> Result<ID2D1LinearGradientBrush> {
        unsafe {
            let collection = target.CreateGradientStopCollection(
                stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: from,
                    endPoint: to,
                },
                None,
                &collection,
            )
        }
    };

    let mut prev = Matrix3x2::default();
    unsafe {
        dc.GetTransform(&mut prev);
        dc.SetTransform(&(local * prev));
    }
    let result = (|| -> Result<()> {
        // 1-3. Layered elliptical optical coronas clipped to the outward half-plane.
        let clip = rect(-half * 1.22, -3., half * 1.22, depth * 1.25);
        unsafe { dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        let coronas = (|| -> Result<()> {
            draw_ellipse(
                half * 1.15,
                depth * 1.15,
                0.,
                &[
                    stop(0.00, pal.bright, 0.36 * strength * alpha_scale),
                    stop(0.22, pal.mid, 0.22 * strength * alpha_scale),
                    stop(0.48, pal.mid, 0.095 * strength * alpha_scale),
                    stop(0.74, pal.deep, 0.03 * strength * alpha_scale),
                    stop(1.00, pal.deep, 0.),
                ],
            )?;
            draw_ellipse(
                half * 1.02,
                depth * 0.44,
                0.,
                &[
                    stop(0.00, pal.hot, 0.46 * strength * alpha_scale),
                    stop(0.25, pal.bright, 0.28 * strength * alpha_scale),
                    stop(0.58, pal.mid, 0.08 * strength * alpha_scale),
                    stop(1.00, pal.mid, 0.),
                ],
            )?;
            draw_ellipse(
                half * 0.88,
                depth * 0.16,
                2.,
                &[
                    stop(0.00, pal.hot, 0.55 * strength * alpha_scale),
                    stop(0.35, pal.bright, 0.22 * strength * alpha_scale),
                    stop(0.72, pal.mid, 0.05 * strength * alpha_scale),
                    stop(1.00, pal.mid, 0.),
                ],
            )
        })();
        unsafe { dc.PopAxisAlignedClip() };
        coronas?;

        // 4. Tapered optical sheath + razor-hot incandescent core filament.
        let sheath_rect = rect(-half, -5., half, 8.);
        let sheath = linear(
            &[
                stop(0.00, pal.mid, 0.),
                stop(0.34, pal.bright, 0.42 * strength),
                stop(0.44, pal.hot, 0.72 * strength),
                stop(0.58, pal.bright, 0.32 * strength),
                stop(1.00, pal.mid, 0.),
            ],
            Vector2 { X: 0., Y: -5. },
            Vector2 { X: 0., Y: 8. },
        )?;
        let taper = linear(
            &[
                stop(0.00, [0., 0., 0.], 0.),
                stop(0.08, [0., 0., 0.], 0.65),
                stop(0.25, [0., 0., 0.], 1.),
                stop(0.75, [0., 0., 0.], 1.),
                stop(0.92, [0., 0., 0.], 0.65),
                stop(1.00, [0., 0., 0.], 0.),
            ],
            Vector2 { X: -half, Y: 0. },
            Vector2 { X: half, Y: 0. },
        )?;
        let mask: ID2D1Brush = taper.cast()?;
        unsafe {
            let mut layer = D2D1_LAYER_PARAMETERS1 {
                contentBounds: sheath_rect,
                opacity: 1.,
                opacityBrush: std::mem::ManuallyDrop::new(Some(mask)),
                maskTransform: Matrix3x2::identity(),
                ..Default::default()
            };
            dc.PushLayer(&layer, None);
            dc.FillRectangle(&sheath_rect, &sheath);
            dc.PopLayer();
            std::mem::ManuallyDrop::drop(&mut layer.opacityBrush);
        }

        let round = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            ..Default::default()
        };
        let style = unsafe { factory.CreateStrokeStyle(&round, None)? };
        if !dark {
            let rim = linear(
                &[
                    stop(0.00, pal.deep, 0.),
                    stop(0.10, pal.deep, 0.45 * strength),
                    stop(0.90, pal.deep, 0.45 * strength),
                    stop(1.00, pal.deep, 0.),
                ],
                Vector2 { X: -half, Y: 0. },
                Vector2 { X: half, Y: 0. },
            )?;
            unsafe {
                dc.DrawLine(
                    Vector2 { X: -half, Y: 0. },
                    Vector2 { X: half, Y: 0. },
                    &rim,
                    3.,
                    &style,
                );
            }
        }
        let core = linear(
            &[
                stop(0.00, pal.mid, 0.),
                stop(0.07, pal.bright, 0.85 * strength),
                stop(0.28, pal.hot, 0.98 * strength),
                stop(0.50, [1., 0.995, 0.98], strength),
                stop(0.72, pal.hot, 0.98 * strength),
                stop(0.93, pal.bright, 0.85 * strength),
                stop(1.00, pal.mid, 0.),
            ],
            Vector2 { X: -half, Y: 0. },
            Vector2 { X: half, Y: 0. },
        )?;
        unsafe {
            dc.DrawLine(
                Vector2 { X: -half, Y: 0. },
                Vector2 { X: half, Y: 0. },
                &core,
                1.8,
                &style,
            );
        }

        // 5. Fine glowing accretion embers drifting outward along curved paths.
        if particles && !reduced_motion {
            for index in 0..HORIZON_PARTICLE_COUNT {
                let Some(pose) = editor_canvas::horizon_particle_pose(
                    index,
                    elapsed_s,
                    f64::from(len),
                    f64::from(depth),
                    f64::from(intensity),
                    dark,
                ) else {
                    continue;
                };
                let a = pose.alpha as f32;
                let r = pose.radius as f32;
                let mote_stops = if dark {
                    [
                        stop(0.00, [1., 0.995, 0.97], a),
                        stop(0.24, pal.hot, a * 0.75),
                        stop(0.52, pal.mid, a * 0.26),
                        stop(1.00, pal.mid, 0.),
                    ]
                } else {
                    [
                        stop(0.00, pal.hot, a),
                        stop(0.28, pal.mid, a * 0.82),
                        stop(0.58, pal.deep, a * 0.26),
                        stop(1.00, pal.mid, 0.),
                    ]
                };
                let center = Vector2 {
                    X: pose.along as f32,
                    Y: pose.outward as f32,
                };
                unsafe {
                    let collection = target.CreateGradientStopCollection(
                        &mote_stops,
                        D2D1_GAMMA_2_2,
                        D2D1_EXTEND_MODE_CLAMP,
                    )?;
                    let brush = target.CreateRadialGradientBrush(
                        &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                            center,
                            gradientOriginOffset: Vector2::default(),
                            radiusX: r,
                            radiusY: r,
                        },
                        None,
                        &collection,
                    )?;
                    dc.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: center,
                            radiusX: r,
                            radiusY: r,
                        },
                        &brush,
                    );
                }
            }
        }
        Ok(())
    })();
    unsafe { dc.SetTransform(&prev) };
    result
}

/// Redesigned "Place on top" landing frame: crystal-clear interior with an
/// outside-only feathered shadow and photon corona, luminous contrast-backed
/// perimeter border, four incandescent corner brackets, and drifting
/// perimeter accretion embers.
#[allow(clippy::too_many_arguments)]
pub(super) fn stack_landing(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    focus: D2D_RECT_F,
    accent: D2D1_COLOR_F,
    elapsed_s: f64,
    dark: bool,
    reduced_motion: bool,
    hugging_drag: bool,
) -> Result<()> {
    let (fw, fh) = (focus.right - focus.left, focus.bottom - focus.top);
    if fw <= 2. || fh <= 2. {
        return Ok(());
    }
    let pal = editor_canvas::horizon_palette(
        [
            f64::from(accent.r),
            f64::from(accent.g),
            f64::from(accent.b),
        ],
        dark,
    );
    let breathe = if reduced_motion {
        1.
    } else {
        (0.94 + 0.06 * (elapsed_s * std::f64::consts::TAU / 2.2).sin()) as f32
    };
    let max_r = if hugging_drag { 2.0_f32 } else { 10.0_f32 };
    let r = (fw.min(fh) * 0.25).min(max_r);
    let (cx, cy) = (focus.left + fw * 0.5, focus.top + fh * 0.5);
    let pad = 56.0_f32;
    let outer = rect(
        focus.left - pad,
        focus.top - pad,
        focus.right + pad,
        focus.bottom + pad,
    );
    let target: &ID2D1RenderTarget = dc;
    let draw_ellipse =
        |ex: f32, ey: f32, rx: f32, ry: f32, stops: &[D2D1_GRADIENT_STOP]| -> Result<()> {
            if rx <= 0.5 || ry <= 0.5 {
                return Ok(());
            }
            unsafe {
                let collection = target.CreateGradientStopCollection(
                    stops,
                    D2D1_GAMMA_2_2,
                    D2D1_EXTEND_MODE_CLAMP,
                )?;
                let center = Vector2 { X: ex, Y: ey };
                let brush = target.CreateRadialGradientBrush(
                    &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center,
                        gradientOriginOffset: Vector2::default(),
                        radiusX: rx,
                        radiusY: ry,
                    },
                    None,
                    &collection,
                )?;
                dc.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: center,
                        radiusX: rx,
                        radiusY: ry,
                    },
                    &brush,
                );
            }
            Ok(())
        };

    // 1-2. Outside-only feathered shadow + layered photon corona (even-odd cutout).
    unsafe {
        let frame_geo: ID2D1Geometry = factory.CreateRectangleGeometry(&outer)?.cast()?;
        let card_geo: ID2D1Geometry = factory
            .CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT {
                rect: focus,
                radiusX: r,
                radiusY: r,
            })?
            .cast()?;
        let hole = factory
            .CreateGeometryGroup(D2D1_FILL_MODE_ALTERNATE, &[Some(frame_geo), Some(card_geo)])?;
        let mut layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: outer,
            geometricMask: std::mem::ManuallyDrop::new(Some(hole.cast()?)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.,
            ..Default::default()
        };
        dc.PushLayer(&layer, None::<&ID2D1Layer>);
        let outer_paint = (|| -> Result<()> {
            draw_ellipse(
                cx,
                cy + 5.,
                fw * 0.62 + 24.,
                fh * 0.62 + 24.,
                &[
                    stop(0.35, [0., 0., 0.], if dark { 0.22 } else { 0.16 }),
                    stop(0.65, [0., 0., 0.], if dark { 0.10 } else { 0.07 }),
                    stop(1.00, [0., 0., 0.], 0.),
                ],
            )?;
            draw_ellipse(
                cx,
                cy,
                fw * 0.62 + 34.,
                fh * 0.62 + 34.,
                &[
                    stop(0.45, pal.bright, 0.34 * breathe),
                    stop(0.65, pal.mid, 0.18 * breathe),
                    stop(0.85, pal.mid, 0.05 * breathe),
                    stop(1.00, pal.mid, 0.),
                ],
            )?;
            draw_ellipse(
                cx,
                cy,
                fw * 0.55 + 14.,
                fh * 0.55 + 14.,
                &[
                    stop(0.45, pal.hot, 0.38 * breathe),
                    stop(0.72, pal.bright, 0.24 * breathe),
                    stop(0.90, pal.mid, 0.06 * breathe),
                    stop(1.00, pal.mid, 0.),
                ],
            )
        })();
        dc.PopLayer();
        std::mem::ManuallyDrop::drop(&mut layer.geometricMask);
        outer_paint?;
    }

    // 3. Whisper-clean translucent landing surface inside fallback focus only
    // (when hugging a live dragged thumbnail, the thumbnail itself fills the interior).
    if !hugging_drag {
        unsafe {
            let veil_stops = [
                stop(0.00, pal.hot, if dark { 0.09 } else { 0.07 }),
                stop(0.40, pal.mid, if dark { 0.03 } else { 0.04 }),
                stop(1.00, pal.mid, 0.06),
            ];
            let collection = target.CreateGradientStopCollection(
                &veil_stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            let veil = target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 {
                        X: focus.left,
                        Y: focus.top,
                    },
                    endPoint: Vector2 {
                        X: focus.left,
                        Y: focus.bottom,
                    },
                },
                None,
                &collection,
            )?;
            dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: focus,
                    radiusX: r,
                    radiusY: r,
                },
                &veil,
            );
        }
    }

    // 4. Sleek contrast-backed luminous perimeter frame (outset when hugging a live drag image
    // so the floating OS drag preview never covers the glowing border or corner brackets).
    let stroke_rect = if hugging_drag {
        rect(
            focus.left - 1.,
            focus.top - 1.,
            focus.right + 1.,
            focus.bottom + 1.,
        )
    } else {
        rect(
            focus.left + 0.5,
            focus.top + 0.5,
            focus.right - 0.5,
            focus.bottom - 0.5,
        )
    };
    let (sw, sh) = (
        stroke_rect.right - stroke_rect.left,
        stroke_rect.bottom - stroke_rect.top,
    );
    let stroke_r = if hugging_drag {
        (r + 1.).min(sw.min(sh) * 0.25)
    } else {
        (r - 0.5).max(0.)
    };
    let rr = D2D1_ROUNDED_RECT {
        rect: stroke_rect,
        radiusX: stroke_r,
        radiusY: stroke_r,
    };
    unsafe {
        let shadow_brush = gfx::brush(dc, rgba([0., 0., 0.], 0.16))?;
        dc.DrawRoundedRectangle(
            &rr,
            &shadow_brush,
            if hugging_drag { 2.6 } else { 2.4 },
            None,
        );
        let dark_mid = [pal.mid[0] * 0.82, pal.mid[1] * 0.82, pal.mid[2] * 0.82];
        let border_stops = if dark {
            vec![
                stop(0.00, pal.hot, 0.95 * breathe),
                stop(0.45, pal.bright, 0.82 * breathe),
                stop(1.00, pal.mid, 0.72 * breathe),
            ]
        } else {
            vec![
                stop(0.00, pal.mid, 0.92 * breathe),
                stop(1.00, dark_mid, 0.85 * breathe),
            ]
        };
        let collection = target.CreateGradientStopCollection(
            &border_stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        )?;
        let border_brush = target.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 {
                    X: stroke_rect.left,
                    Y: stroke_rect.top,
                },
                endPoint: Vector2 {
                    X: stroke_rect.left,
                    Y: stroke_rect.bottom,
                },
            },
            None,
            &collection,
        )?;
        dc.DrawRoundedRectangle(
            &rr,
            &border_brush,
            if hugging_drag { 1.6 } else { 1.5 },
            None,
        );
    }

    // 5. Four crisp illuminated corner brackets.
    let arm = (sw.min(sh) * 0.25).min(14.);
    let bracket_rgb = if dark {
        pal.hot
    } else {
        [pal.mid[0] * 0.78, pal.mid[1] * 0.78, pal.mid[2] * 0.78]
    };
    let round = D2D1_STROKE_STYLE_PROPERTIES1 {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        lineJoin: D2D1_LINE_JOIN_ROUND,
        ..Default::default()
    };
    let style = unsafe { factory.CreateStrokeStyle(&round, None)? };
    let bracket_brush = gfx::brush(dc, rgba(bracket_rgb, 0.98 * breathe))?;
    let (l, t, ri, b) = (
        stroke_rect.left,
        stroke_rect.top,
        stroke_rect.right,
        stroke_rect.bottom,
    );
    let arc_size = D2D_SIZE_F {
        width: stroke_r,
        height: stroke_r,
    };
    for (p0, p1, p2, p3) in [
        (
            Vector2 { X: l, Y: t + arm },
            Vector2 {
                X: l,
                Y: t + stroke_r,
            },
            Vector2 {
                X: l + stroke_r,
                Y: t,
            },
            Vector2 { X: l + arm, Y: t },
        ),
        (
            Vector2 { X: ri - arm, Y: t },
            Vector2 {
                X: ri - stroke_r,
                Y: t,
            },
            Vector2 {
                X: ri,
                Y: t + stroke_r,
            },
            Vector2 { X: ri, Y: t + arm },
        ),
        (
            Vector2 { X: ri, Y: b - arm },
            Vector2 {
                X: ri,
                Y: b - stroke_r,
            },
            Vector2 {
                X: ri - stroke_r,
                Y: b,
            },
            Vector2 { X: ri - arm, Y: b },
        ),
        (
            Vector2 { X: l + arm, Y: b },
            Vector2 {
                X: l + stroke_r,
                Y: b,
            },
            Vector2 {
                X: l,
                Y: b - stroke_r,
            },
            Vector2 { X: l, Y: b - arm },
        ),
    ] {
        unsafe {
            let geo = factory.CreatePathGeometry()?;
            let sink = geo.Open()?;
            sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLine(p1);
            if stroke_r > 0.5 {
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: p2,
                    size: arc_size,
                    rotationAngle: 0.,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
            }
            sink.AddLine(p3);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            dc.DrawGeometry(
                &geo,
                &bracket_brush,
                if hugging_drag { 2.4 } else { 2.2 },
                &style,
            );
        }
    }

    // 6. Drifting perimeter accretion embers.
    if !reduced_motion {
        let doc_focus = DocRect {
            x: f64::from(focus.left),
            y: f64::from(focus.top),
            width: f64::from(fw),
            height: f64::from(fh),
        };
        for index in 0..editor_canvas::HORIZON_STACK_PARTICLE_COUNT {
            let Some(pose) =
                editor_canvas::horizon_stack_particle_pose(index, elapsed_s, doc_focus, dark)
            else {
                continue;
            };
            let a = pose.alpha as f32;
            let pr = pose.radius as f32;
            let stops = if dark {
                [
                    stop(0.00, [1., 0.995, 0.97], a),
                    stop(0.28, pal.hot, a * 0.75),
                    stop(0.60, pal.mid, a * 0.25),
                    stop(1.00, pal.mid, 0.),
                ]
            } else {
                [
                    stop(0.00, pal.hot, a),
                    stop(0.32, pal.mid, a * 0.82),
                    stop(0.65, pal.deep, a * 0.24),
                    stop(1.00, pal.mid, 0.),
                ]
            };
            draw_ellipse(pose.x as f32, pose.y as f32, pr, pr, &stops)?;
        }
    }
    Ok(())
}

impl Editor {
    /// True when the editor is currently using a dark appearance.
    pub(super) fn is_dark_theme(&self) -> bool {
        self.t.color("text").r > 0.5
    }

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
    /// dashed keep outline, and crimson photon-horizon light on trimmed edges.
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
        let dark = self.is_dark_theme();
        for edge in &preview.edges {
            horizon_edge(
                dc,
                &self.g.factory,
                keep,
                *edge,
                trim_red(1.),
                HORIZON_TRIM_DEPTH as f32,
                0.95,
                1.35,
                dark,
                self.reduced_motion,
                true,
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

    fn expand_scale(&self) -> f32 {
        let Some((_, preview)) = self.expand_target() else {
            return 1.;
        };
        let Some(zoom) = self.zoom_percent() else {
            return 1.;
        };
        editor_canvas::expand_action_scale(preview, zoom / 100.) as f32
    }

    /// `.screenshot-canvas-expand-action`'s label, as a semibold `text-xs`
    /// layout scaled subtly when zoomed out.
    fn expand_label(&self, ui_scale: f32) -> Option<gfx::Text> {
        let text = self
            .g
            .text(&self.t, Style::Status, EXPAND_CANVAS, 1e4)
            .ok()?;
        let all = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: EXPAND_CANVAS.encode_utf16().count() as u32,
        };
        unsafe {
            text.layout
                .SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, all)
                .ok()?;
            if ui_scale < 0.999 {
                let size = (self.t.n("text-xs") * ui_scale * 2.).round() / 2.;
                text.layout.SetFontSize(size, all).ok()?;
            }
        }
        Some(text)
    }

    /// The action in well DIPs: `padding: s-2 s-4` around the label, centred
    /// `EXPAND_ACTION_GAP` screen pixels past the layer beside its largest gap.
    pub(super) fn expand_rect(&self) -> Option<Rect> {
        let (_, preview) = self.expand_target()?;
        let scale = self.zoom_percent()? / 100.;
        let ui_scale = editor_canvas::expand_action_scale(preview, scale) as f32;
        let label = self.expand_label(ui_scale)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { label.layout.GetMetrics(&mut metrics) }.ok()?;
        let t = &self.t;
        let w = (metrics.widthIncludingTrailingWhitespace + 2. * t.n("s-4") * ui_scale).ceil();
        let h = ((t.n("text-xs") * ui_scale * t.n("leading-tight")) + 2. * t.n("s-2") * ui_scale)
            .ceil();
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
            // Covers the outward elliptical photon corona and accretion embers.
            let pad = (HORIZON_TRIM_DEPTH as f32 * 1.25).ceil() + 12.;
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
    /// added canvas strips, dashed connectors, and photon-horizon edge light.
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
    /// crisp dashed perimeter on non-expanded sides, and photon-horizon light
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
            let at = |x: f32, y: f32| Vector2 { X: x, Y: y };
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
        let dark = self.is_dark_theme();
        for edge in &preview.edges {
            horizon_edge(
                dc,
                &self.g.factory,
                ghost,
                *edge,
                accent,
                HORIZON_EXPAND_DEPTH as f32,
                if armed { 1. } else { 0.92 },
                1.35,
                dark,
                self.reduced_motion,
                true,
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
        let ui_scale = self.expand_scale();
        let radius = t.n("r-sm") * ui_scale;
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
                let Some(label) = self.expand_label(ui_scale) else {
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
