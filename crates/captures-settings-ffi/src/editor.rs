//! Serialized-worker editor handles and independently retained immutable frames.

use super::region::{RegionPixels, response, text};
use captures_app::{
    editor::{
        ClosedShapeKind, CropDrag, DEFAULT_ROTATION_SNAP_DEGREES, Document, Element, ElementBase,
        ElementStyle, GuideOrientation, MoveDrag, Point, ResizeDrag, ShapeElement, TextBounds,
        arrow_fill_polygon, preview_rotation, rotation_handle, smooth_path_centerline,
    },
    editor_canvas as canvas,
    editor_render::{MAX_RENDER_DIMENSION, MAX_RENDER_PIXELS},
    editor_session::{
        CopiedLayer, EditorSession, ExportOptions, ImportImage, OpenRequest, Request,
        image_drop_guide,
    },
    editor_viewport::{Viewport, wheel_zoom_factor, zoom_from_slider, zoom_slider_position},
    selection::Point as AbiPoint,
};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    ffi::c_char,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    ptr,
    sync::{Arc, Mutex},
};

pub struct DrawGeometry(Vec<AbiPoint>);

/// Resolve new-annotation shadow defaults without a document, rendering or I/O.
/// Returns owned JSON; free with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub extern "C" fn captures_editor_default_shadow_v1(stroke_width: f64) -> *mut c_char {
    crate::ffi_catch(std::ptr::null_mut(), || {
        if !stroke_width.is_finite() || !(2. ..=40.).contains(&stroke_width) {
            return response(json!({"ok":false,"error":"Stroke width must be from 2 to 40."}));
        }
        let style = ElementStyle {
            stroke_width,
            ..ElementStyle::default()
        };
        response(json!({"ok":true,"result":style.resolved_drop_shadow_style()}))
    })
}

/// Owns crop preview geometry on the UI thread, independent of any document.
/// Aspect zero means freeform; Shift latches the shared live aspect.
#[unsafe(no_mangle)]
pub extern "C" fn captures_editor_crop_begin_v1(
    origin: AbiPoint,
    canvas: captures_app::selection::Bounds,
    aspect: f64,
    shift: bool,
) -> *mut CropDrag {
    crate::ffi_catch(std::ptr::null_mut(), || {
        if ![origin.x, origin.y, canvas.width, canvas.height, aspect]
            .into_iter()
            .all(f64::is_finite)
            || canvas.width < 1.
            || canvas.height < 1.
            || aspect < 0.
        {
            return ptr::null_mut();
        }
        Box::into_raw(Box::new(CropDrag::new(
            Point {
                x: origin.x,
                y: origin.y,
            },
            captures_app::editor::Rect {
                x: 0.,
                y: 0.,
                width: canvas.width,
                height: canvas.height,
            },
            (aspect > 0.).then_some(aspect),
            shift,
        )))
    })
}

/// # Safety
/// Drag is null or a live exclusive owner from crop_begin_v1. Output is null or
/// writable aligned rectangle storage, disjoint from the drag. No concurrent calls.
/// Invalid input leaves both the drag and output unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_crop_update_v1(
    drag: *mut CropDrag,
    current: AbiPoint,
    aspect: f64,
    shift: bool,
    output: *mut captures_app::selection::Rect,
) -> bool {
    crate::ffi_catch(false, || {
        if drag.is_null()
            || output.is_null()
            || ![current.x, current.y, aspect]
                .into_iter()
                .all(f64::is_finite)
            || aspect < 0.
        {
            return false;
        }
        // SAFETY: caller supplies exclusive live geometry and separate writable output.
        let rect = unsafe { &mut *drag }.update(
            Point {
                x: current.x,
                y: current.y,
            },
            (aspect > 0.).then_some(aspect),
            shift,
        );
        unsafe {
            output.write(captures_app::selection::Rect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            })
        };
        true
    })
}

/// # Safety
/// Null or a live crop owner from begin, freed exactly once after all updates finish.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_crop_free_v1(drag: *mut CropDrag) {
    crate::ffi_catch((), || {
        if !drag.is_null() {
            // SAFETY: caller transfers unique ownership.
            drop(unsafe { Box::from_raw(drag) });
        }
    })
}

/// Ephemeral viewport geometry; inputs are copied and no document is accessed.
/// # Safety
/// Output is null or writable storage for one rectangle. False leaves it untouched.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_viewport_rect_v1(
    viewport: Viewport,
    fit: captures_app::selection::Rect,
    canvas: captures_app::selection::Bounds,
    output: *mut captures_app::selection::Rect,
) -> bool {
    crate::ffi_catch(false, || {
        if output.is_null() {
            return false;
        }
        let Some(rect) = viewport.rect(
            captures_app::editor::Rect {
                x: fit.x,
                y: fit.y,
                width: fit.width,
                height: fit.height,
            },
            canvas.width,
            canvas.height,
        ) else {
            return false;
        };
        // SAFETY: caller supplies writable output; copied geometry only.
        unsafe {
            output.write(captures_app::selection::Rect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            })
        };
        true
    })
}

/// # Safety
/// Output is null or writable storage for one viewport. False leaves it untouched.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_viewport_zoom_v1(
    viewport: Viewport,
    fit: captures_app::selection::Rect,
    canvas: captures_app::selection::Bounds,
    percent: f64,
    anchor: AbiPoint,
    output: *mut Viewport,
) -> bool {
    crate::ffi_catch(false, || {
        if output.is_null() {
            return false;
        }
        let Some(next) = viewport.zoom_at(
            captures_app::editor::Rect {
                x: fit.x,
                y: fit.y,
                width: fit.width,
                height: fit.height,
            },
            canvas.width,
            canvas.height,
            percent,
            Point {
                x: anchor.x,
                y: anchor.y,
            },
        ) else {
            return false;
        };
        // SAFETY: caller supplies writable output; copied state only.
        unsafe { output.write(next) };
        true
    })
}

/// Returns zero for invalid delta; otherwise the shared positive zoom factor.
#[unsafe(no_mangle)]
pub extern "C" fn captures_editor_viewport_wheel_factor_v1(delta_pixels: f64) -> f64 {
    crate::ffi_catch(0.0, || wheel_zoom_factor(delta_pixels).unwrap_or(0.))
}

/// Map displayed percent to the logarithmic 0–1 slider; NaN for invalid input.
#[unsafe(no_mangle)]
pub extern "C" fn captures_editor_viewport_slider_position_v1(percent: f64) -> f64 {
    crate::ffi_catch(0.0, || zoom_slider_position(percent).unwrap_or(f64::NAN))
}

/// Map logarithmic 0–1 slider to rounded 5–800 percent; NaN for invalid input.
#[unsafe(no_mangle)]
pub extern "C" fn captures_editor_viewport_slider_zoom_v1(position: f64) -> f64 {
    crate::ffi_catch(0.0, || zoom_from_slider(position).unwrap_or(f64::NAN))
}

#[repr(C)]
pub struct RotationHandle {
    pub anchor: AbiPoint,
    pub handle: AbiPoint,
    pub hit_radius: f64,
}

#[repr(C)]
pub struct RotationPreview {
    pub radians: f64,
    pub outline: [AbiPoint; 4],
}

#[derive(Clone, Copy)]
#[repr(C)]
pub struct AlignmentGuide {
    pub orientation: u32,
    pub position: f64,
}

#[repr(C)]
pub struct ResizePreview {
    pub outline: [AbiPoint; 4],
    pub guides: [AlignmentGuide; 4],
    pub guide_count: usize,
}

impl ResizePreview {
    fn geometry(outline: [Point; 4], source: &[captures_app::editor::AlignmentGuide]) -> Self {
        let mut guides = [AlignmentGuide {
            orientation: 0,
            position: 0.,
        }; 4];
        for (destination, source) in guides.iter_mut().zip(source) {
            *destination = AlignmentGuide {
                orientation: match source.orientation {
                    GuideOrientation::Vertical => 0,
                    GuideOrientation::Horizontal => 1,
                },
                position: source.position,
            };
        }
        Self {
            outline: outline.map(|point| AbiPoint {
                x: point.x,
                y: point.y,
            }),
            guides,
            guide_count: source.len(),
        }
    }
}

/// Retain an immutable move gesture from the published document, independently
/// of its worker session. Returns the usual owned success/error JSON response.
/// # Safety
/// Strings are readable NUL-terminated UTF-8; output is writable pointer storage.
/// Free the response with captures_settings_free_v1 and the drag with move_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_move_begin_v1(
    document_json: *const c_char,
    layer_id: *const c_char,
    display_scale: f64,
    output: *mut *mut MoveDrag,
) -> *mut c_char {
    crate::ffi_catch(std::ptr::null_mut(), || {
        // SAFETY: forwards the caller's input and output contracts; null selects legacy geometry.
        unsafe {
            captures_editor_move_begin_v2(
                document_json,
                ptr::null(),
                layer_id,
                display_scale,
                output,
            )
        }
    })
}

/// Begin a move using published, ephemeral text bounds. Null bounds retain v1 behavior.
/// # Safety
/// Strings are readable NUL-terminated UTF-8; output is writable. Free as for v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_move_begin_v2(
    document_json: *const c_char,
    text_bounds_json: *const c_char,
    layer_id: *const c_char,
    display_scale: f64,
    output: *mut *mut MoveDrag,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if output.is_null() {
            return Err("Missing move output.".into());
        }
        // SAFETY: caller supplies writable pointer storage.
        unsafe { output.write(ptr::null_mut()) };
        // SAFETY: input strings remain readable during this call.
        let document: Document = serde_json::from_str(unsafe { text(document_json) }?)
            .map_err(|error| error.to_string())?;
        let id = unsafe { text(layer_id) }?;
        let element = document
            .elements
            .iter()
            .find(|element| element.base().id == id)
            .ok_or("The selected layer no longer exists.")?;
        if element.base().locked || !element.base().visible {
            return Err("The selected layer is hidden or locked.".into());
        }
        let drag = if text_bounds_json.is_null() {
            MoveDrag::new(&document, id, display_scale)?
        } else {
            // SAFETY: caller retains the readable snapshot JSON for this call.
            let bounds: TextBounds = serde_json::from_str(unsafe { text(text_bounds_json) }?)
                .map_err(|error| error.to_string())?;
            MoveDrag::new_with(&document, id, display_scale, &mut |text| {
                bounds.bounds(text)
            })?
        };
        // SAFETY: caller takes unique ownership of copied geometry and snap lines.
        unsafe { output.write(Box::into_raw(Box::new(drag))) };
        Ok::<_, String>(json!({}))
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    response(match result {
        Ok(result) => json!({"ok":true,"result":result}),
        Err(error) => json!({"ok":false,"error":error}),
    })
}

/// Copy a move preview into the same outline/guide layout as resize.
/// # Safety
/// Drag remains live for this call; output is writable. False leaves output
/// untouched. Delta is relative to the original press, never the previous preview.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_move_preview_v1(
    drag: *const MoveDrag,
    delta: AbiPoint,
    output: *mut ResizePreview,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: forwards the v1 input/output contracts.
        unsafe { captures_editor_move_preview_v2(drag, ptr::null(), delta, output) }
    })
}

const MAX_CACHED_DOCUMENT_JSON_BYTES: usize = 4 * 1024 * 1024;

static LAST_PARSED_DOCUMENT: Mutex<Option<(String, Arc<Document>)>> = Mutex::new(None);
static LAST_PARSED_TEXT_BOUNDS: Mutex<Option<(String, Arc<TextBounds>)>> = Mutex::new(None);

fn parse_cached_document(raw: &str) -> Result<Arc<Document>, String> {
    if raw.len() <= MAX_CACHED_DOCUMENT_JSON_BYTES
        && let Ok(guard) = LAST_PARSED_DOCUMENT.lock()
        && let Some((cached_raw, doc)) = guard.as_ref()
        && cached_raw.as_str() == raw
    {
        return Ok(Arc::clone(doc));
    }
    let parsed = Arc::new(serde_json::from_str::<Document>(raw).map_err(|e| e.to_string())?);
    if raw.len() <= MAX_CACHED_DOCUMENT_JSON_BYTES
        && let Ok(mut guard) = LAST_PARSED_DOCUMENT.lock()
    {
        *guard = Some((raw.to_owned(), Arc::clone(&parsed)));
    }
    Ok(parsed)
}

fn parse_cached_text_bounds(raw: &str) -> Result<Arc<TextBounds>, String> {
    if raw.len() <= MAX_CACHED_DOCUMENT_JSON_BYTES
        && let Ok(guard) = LAST_PARSED_TEXT_BOUNDS.lock()
        && let Some((cached_raw, bounds)) = guard.as_ref()
        && cached_raw.as_str() == raw
    {
        return Ok(Arc::clone(bounds));
    }
    let parsed = Arc::new(serde_json::from_str::<TextBounds>(raw).map_err(|e| e.to_string())?);
    if raw.len() <= MAX_CACHED_DOCUMENT_JSON_BYTES
        && let Ok(mut guard) = LAST_PARSED_TEXT_BOUNDS.lock()
    {
        *guard = Some((raw.to_owned(), Arc::clone(&parsed)));
    }
    Ok(parsed)
}

thread_local! {
    static LAST_MOVE_TEXT_BOUNDS: std::cell::RefCell<Option<(String, TextBounds)>> =
        const { std::cell::RefCell::new(None) };
}

fn clear_move_text_bounds_cache() {
    LAST_MOVE_TEXT_BOUNDS.with(|cell| {
        *cell.borrow_mut() = None;
    });
    if let Ok(mut guard) = LAST_PARSED_DOCUMENT.lock() {
        *guard = None;
    }
    if let Ok(mut guard) = LAST_PARSED_TEXT_BOUNDS.lock() {
        *guard = None;
    }
}

/// Move preview using the same snapshot bounds as begin_v2. Moving does not reflow text.
/// # Safety
/// Drag is live, bounds JSON is null or readable UTF-8, output is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_move_preview_v2(
    drag: *const MoveDrag,
    text_bounds_json: *const c_char,
    delta: AbiPoint,
    output: *mut ResizePreview,
) -> bool {
    if drag.is_null() || output.is_null() {
        return false;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains the immutable owner for this call.
        let drag = unsafe { &*drag };
        let delta = Point {
            x: delta.x,
            y: delta.y,
        };
        let result = if text_bounds_json.is_null() {
            drag.preview(delta)
        } else {
            // SAFETY: caller retains readable input for this call.
            unsafe { text(text_bounds_json) }.and_then(|json| {
                LAST_MOVE_TEXT_BOUNDS.with(|cell| {
                    let mut cached = cell.borrow_mut();
                    let needs_parse = cached.as_ref().is_none_or(|(raw, _)| raw.as_str() != json);
                    if needs_parse {
                        let parsed = serde_json::from_str::<TextBounds>(json)
                            .map_err(|error| error.to_string())?;
                        *cached = Some((json.to_owned(), parsed));
                    }
                    let (_, bounds) = cached.as_ref().expect("cached text bounds");
                    drag.preview_with(delta, &mut |text| bounds.bounds(text))
                })
            })
        };
        let Ok(preview) = result else {
            return false;
        };
        // SAFETY: caller supplies writable descriptor storage; all values copied.
        unsafe { output.write(ResizePreview::geometry(preview.outline, &preview.guides)) };
        true
    }))
    .unwrap_or(false)
}

/// # Safety
/// Null or a live move drag, released once after all preview calls complete.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_move_free_v1(drag: *mut MoveDrag) {
    crate::ffi_catch((), || {
        if !drag.is_null() {
            // SAFETY: caller transfers unique ownership.
            drop(unsafe { Box::from_raw(drag) });
        }
    })
}

/// Hit-test the selected layer and retain an independent immutable resize drag.
/// The owned response contains a nullable handle index (NW,N,NE,E,SE,S,SW,W).
/// # Safety
/// Strings are readable NUL-terminated UTF-8 for this call; output is writable.
/// Free response with captures_settings_free_v1 and drag with resize_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_resize_begin_v1(
    document_json: *const c_char,
    layer_id: *const c_char,
    point: AbiPoint,
    display_scale: f64,
    output: *mut *mut ResizeDrag,
) -> *mut c_char {
    crate::ffi_catch(std::ptr::null_mut(), || {
        // SAFETY: forwards the v1 contracts; null selects legacy geometry.
        unsafe {
            captures_editor_resize_begin_v2(
                document_json,
                ptr::null(),
                layer_id,
                point,
                display_scale,
                output,
            )
        }
    })
}

/// Pick a measured resize grip. Text candidates must use worker drawing previews,
/// not resize_preview_v1: resizing changes font size/wrapping and invalidates the map.
/// # Safety
/// Strings are readable NUL-terminated UTF-8; output is writable. Free as for v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_resize_begin_v2(
    document_json: *const c_char,
    text_bounds_json: *const c_char,
    layer_id: *const c_char,
    point: AbiPoint,
    display_scale: f64,
    output: *mut *mut ResizeDrag,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if output.is_null() {
            return Err("Missing resize output.".into());
        }
        // SAFETY: caller supplies writable pointer storage.
        unsafe { output.write(ptr::null_mut()) };
        if !display_scale.is_finite() || display_scale <= 0. {
            return Err("Resize display scale must be positive and finite.".into());
        }
        // SAFETY: both input strings remain readable during this call.
        let document: Document = serde_json::from_str(unsafe { text(document_json) }?)
            .map_err(|error| error.to_string())?;
        let id = unsafe { text(layer_id) }?;
        let element = document
            .elements
            .iter()
            .find(|element| element.base().id == id)
            .ok_or("The selected layer no longer exists.")?;
        if element.base().locked || !element.base().visible {
            return Ok(json!({"handle": null}));
        }
        let bounds: Option<TextBounds> = if text_bounds_json.is_null() {
            None
        } else {
            // SAFETY: caller retains readable snapshot JSON.
            Some(
                serde_json::from_str(unsafe { text(text_bounds_json) }?)
                    .map_err(|error| error.to_string())?,
            )
        };
        let point = Point {
            x: point.x,
            y: point.y,
        };
        let handle = if let Some(bounds) = &bounds {
            element
                .resize_handle_at_with(point, 8. / display_scale, &mut |text| bounds.bounds(text))?
        } else {
            element.resize_handle_at(point, 8. / display_scale)?
        };
        let Some(handle) = handle else {
            return Ok(json!({"handle": null}));
        };
        let drag = if let Some(bounds) = &bounds {
            ResizeDrag::new_with(&document, id, handle, display_scale, &mut |text| {
                bounds.bounds(text)
            })?
        } else {
            ResizeDrag::new(&document, id, handle, display_scale)?
        };
        let result = json!({"handle": handle as u32});
        // SAFETY: the caller takes ownership independently of the parsed document.
        unsafe { output.write(Box::into_raw(Box::new(drag))) };
        Ok::<_, String>(result)
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    response(match result {
        Ok(result) => json!({"ok":true,"result":result}),
        Err(error) => json!({"ok":false,"error":error}),
    })
}

/// Preview using the retained original geometry; no JSON, session or I/O.
/// # Safety
/// Drag is live from resize_begin_v1, output is writable for one descriptor.
/// False leaves output untouched. Guide count never exceeds four.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_resize_preview_v1(
    drag: *const ResizeDrag,
    current: AbiPoint,
    lock_aspect: bool,
    output: *mut ResizePreview,
) -> bool {
    if drag.is_null() || output.is_null() {
        return false;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains a live immutable drag for this call.
        let Ok(preview) = unsafe { &*drag }.preview(
            Point {
                x: current.x,
                y: current.y,
            },
            lock_aspect,
        ) else {
            return false;
        };
        // SAFETY: output is writable; all returned geometry is copied by value.
        unsafe { output.write(ResizePreview::geometry(preview.outline, &preview.guides)) };
        true
    }))
    .unwrap_or(false)
}

/// # Safety
/// Null or a live resize drag returned by begin, released exactly once after use.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_resize_free_v1(drag: *mut ResizeDrag) {
    crate::ffi_catch((), || {
        if !drag.is_null() {
            // SAFETY: caller transfers ownership after all preview calls complete.
            drop(unsafe { Box::from_raw(drag) });
        }
    })
}

/// Shared rotation grip. False leaves output untouched, including when no grip fits.
/// # Safety
/// Non-null outline is aligned/readable for four points; output is aligned/writable
/// for one descriptor. Both are borrowed only for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_rotation_handle_v1(
    outline: *const AbiPoint,
    radians: f64,
    display_scale: f64,
    canvas: captures_app::selection::Bounds,
    output: *mut RotationHandle,
) -> bool {
    crate::ffi_catch(false, || {
        if outline.is_null() || output.is_null() {
            return false;
        }
        // SAFETY: caller provides four readable points for this call.
        let outline = unsafe { *outline.cast::<[AbiPoint; 4]>() }.map(|point| Point {
            x: point.x,
            y: point.y,
        });
        let Some(value) =
            rotation_handle(outline, radians, display_scale, canvas.width, canvas.height)
        else {
            return false;
        };
        // SAFETY: caller provides writable output, with no retained pointer.
        unsafe {
            output.write(RotationHandle {
                anchor: AbiPoint {
                    x: value.anchor.x,
                    y: value.anchor.y,
                },
                handle: AbiPoint {
                    x: value.handle.x,
                    y: value.handle.y,
                },
                hit_radius: value.hit_radius,
            })
        };
        true
    })
}

/// Shared rotation gesture from the original press state, with optional Shift snap.
/// # Safety
/// Non-null outline is aligned/readable for four points; output is aligned/writable
/// for one descriptor. False leaves output untouched; no pointers are retained.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_rotation_preview_v1(
    outline: *const AbiPoint,
    initial: f64,
    start: AbiPoint,
    current: AbiPoint,
    snap: bool,
    output: *mut RotationPreview,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: v2 has the same pointer ownership and lifetime contract as v1.
        unsafe {
            captures_editor_rotation_preview_v2(
                outline,
                initial,
                start,
                current,
                snap,
                DEFAULT_ROTATION_SNAP_DEGREES,
                output,
            )
        }
    })
}

/// Configurable Shift snapping; finite increments clamp to 1–180 degrees,
/// nonfinite increments fall back to the shipping 15-degree default.
/// # Safety
/// Same borrowed input/output contract as captures_editor_rotation_preview_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_rotation_preview_v2(
    outline: *const AbiPoint,
    initial: f64,
    start: AbiPoint,
    current: AbiPoint,
    snap: bool,
    snap_degrees: f64,
    output: *mut RotationPreview,
) -> bool {
    crate::ffi_catch(false, || {
        if outline.is_null() || output.is_null() {
            return false;
        }
        // SAFETY: caller provides four readable points for this call.
        let outline = unsafe { *outline.cast::<[AbiPoint; 4]>() }.map(|point| Point {
            x: point.x,
            y: point.y,
        });
        let Some(value) = preview_rotation(
            outline,
            initial,
            Point {
                x: start.x,
                y: start.y,
            },
            Point {
                x: current.x,
                y: current.y,
            },
            snap.then_some(snap_degrees),
        ) else {
            return false;
        };
        // SAFETY: caller provides writable output, with no retained pointer.
        unsafe {
            output.write(RotationPreview {
                radians: value.radians,
                outline: value.outline.map(|point| AbiPoint {
                    x: point.x,
                    y: point.y,
                }),
            })
        };
        true
    })
}

/// Pick from an immutable published document, without borrowing a worker-owned
/// editor session. Call once on pointer press, not per frame/movement. Geometry
/// only: no asset decode, render, filesystem access, or document mutation.
///
/// # Safety
/// Input is readable NUL-terminated UTF-8 for the call. The owned JSON response
/// must be freed with captures_settings_free_v1. Null/malformed input is an error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_hit_test_document_v1(
    document_json: *const c_char,
    x: f64,
    y: f64,
    tolerance: f64,
) -> *mut c_char {
    crate::ffi_catch(std::ptr::null_mut(), || {
        // SAFETY: forwards the v1 readable-input contract.
        unsafe { captures_editor_hit_test_document_v2(document_json, ptr::null(), x, y, tolerance) }
    })
}

/// Pick any layer using bounds published with the document, without accessing fonts.
/// # Safety
/// Strings are readable NUL-terminated UTF-8. Null bounds retain v1 behavior.
/// Free the response with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_hit_test_document_v2(
    document_json: *const c_char,
    text_bounds_json: *const c_char,
    x: f64,
    y: f64,
    tolerance: f64,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains readable input during this call.
        let document = parse_cached_document(unsafe { text(document_json) }?)?;
        let hit = if text_bounds_json.is_null() {
            document.hit_test(Point { x, y }, tolerance)?
        } else {
            // SAFETY: caller retains readable snapshot JSON for this call.
            let bounds = parse_cached_text_bounds(unsafe { text(text_bounds_json) }?)?;
            document.hit_test_with(Point { x, y }, tolerance, &mut |text| bounds.bounds(text))?
        };
        Ok::<_, String>(json!({"hit": hit.map(|element| element.base().id.as_str())}))
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    response(match result {
        Ok(result) => json!({"ok":true,"result":result}),
        Err(error) => json!({"ok":false,"error":error}),
    })
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum CanvasQuery {
    DropGuide {
        selected_id: Option<String>,
        point: Option<Point>,
    },
    ShapeBody {
        id: String,
        shape: String,
        point: Point,
        radius: f64,
    },
    Curve {
        id: String,
        point: Point,
        radius: f64,
    },
    CurvePreview {
        id: String,
        handle: canvas::CurveHandle,
        point: Point,
    },
}

/// Canvas-interaction geometry from an immutable published document: the
/// image-drop placement guide under a pointer sample, and line/arrow curve
/// handle hits and hover hints. Geometry only; no session, render or I/O.
///
/// # Safety
/// Inputs are readable NUL-terminated UTF-8 for the call. Free the owned JSON
/// response with captures_settings_free_v1. Null/malformed input is an error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_canvas_query_v1(
    document_json: *const c_char,
    request_json: *const c_char,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains readable inputs during this call.
        let document = parse_cached_document(unsafe { text(document_json) }?)?;
        let query: CanvasQuery = serde_json::from_str(unsafe { text(request_json) }?)
            .map_err(|error| error.to_string())?;
        match query {
            CanvasQuery::DropGuide { selected_id, point } => {
                if point.is_some_and(|point| !point.x.is_finite() || !point.y.is_finite()) {
                    return Err("Image drop coordinates must be finite.".into());
                }
                Ok::<_, String>(json!(image_drop_guide(
                    &document,
                    selected_id.as_deref(),
                    point
                )))
            }
            CanvasQuery::ShapeBody {
                id,
                shape,
                point,
                radius,
            } => {
                if !point.x.is_finite()
                    || !point.y.is_finite()
                    || !radius.is_finite()
                    || radius < 0.
                {
                    return Err(
                        "Shape hit testing requires finite input and a nonnegative radius.".into(),
                    );
                }
                let hit = document
                    .elements
                    .iter()
                    .find(|element| element.base().id == id)
                    .map(|element| canvas::selected_shape_body_hit(element, &shape, point, radius))
                    .transpose()?
                    .unwrap_or(false);
                Ok(json!({"hit": hit}))
            }
            CanvasQuery::Curve { id, point, radius } => {
                if !point.x.is_finite() || !point.y.is_finite() || !radius.is_finite() {
                    return Err("Curve hit testing requires finite input.".into());
                }
                let shape = document.elements.iter().find_map(|element| match element {
                    Element::Shape(shape) if shape.base.id == id => Some(shape),
                    _ => None,
                });
                let Some(shape) = shape.filter(|shape| canvas::is_curveable(shape)) else {
                    return Ok(
                        json!({"handle": null, "hint": null, "on_path": false, "closest": null}),
                    );
                };
                // Compute handle and closest-point once instead of re-sampling
                // the 96-segment curve inside `curve_hover_hint`.
                let handle = canvas::hit_test_curve_handle(shape, point, radius);
                let (closest, _, distance) = canvas::closest_point_on_curve(shape, point);
                let on_path = distance <= canvas::curve_path_hit_radius(shape, radius);
                let hint = if shape.base.locked {
                    None
                } else {
                    match handle {
                        Some(canvas::CurveHandle::Control { .. }) => {
                            Some("Double-click to remove curve point")
                        }
                        Some(canvas::CurveHandle::StarterControl { .. }) => {
                            Some("Drag a dot to curve · Double-click the path to add points")
                        }
                        Some(canvas::CurveHandle::Start | canvas::CurveHandle::End) => {
                            Some("Drag to move endpoint")
                        }
                        None => on_path.then_some("Double-click to add a curve point"),
                    }
                };
                Ok(json!({
                    "handle": handle,
                    "hint": hint,
                    "on_path": on_path,
                    "closest": closest,
                }))
            }
            CanvasQuery::CurvePreview { id, handle, point } => {
                let mut shape = document
                    .elements
                    .iter()
                    .find_map(|element| match element {
                        Element::Shape(shape) if shape.base.id == id => Some(shape.clone()),
                        _ => None,
                    })
                    .ok_or("The selected layer no longer exists.")?;
                canvas::apply_curve_edit(&mut shape, canvas::CurveEdit::Move { handle, point })?;
                Ok(json!(canvas::curve_handles(&shape)))
            }
        }
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    response(match result {
        Ok(result) => json!({"ok":true,"result":result}),
        Err(error) => json!({"ok":false,"error":error}),
    })
}

#[repr(C)]
pub struct DrawPoints {
    pub data: *const AbiPoint,
    pub length: usize,
    pub stroke_width: f64,
}

/// Shared transient geometry, independent of editor sessions. Kind 0 returns
/// an arrow outline from exactly two endpoints; kind 1 smooths accepted Pen
/// samples (one point is a dot, two points are also a straight Line preview).
/// Kinds 2/3/4 return Triangle/Diamond/Star vertices from exactly two endpoints.
/// A too-short arrow succeeds with an empty outline. No JSON or pixel rendering.
///
/// # Safety
/// Non-null input is aligned and readable for `length` initialized points for
/// this call. Non-null output is writable aligned descriptor storage. Returned
/// points are immutable and live until the returned handle is freed. Nulls,
/// invalid kinds/counts/coordinates or panic return null and leave output intact.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_draw_geometry_v1(
    kind: u32,
    input: *const AbiPoint,
    length: usize,
    output: *mut DrawPoints,
) -> *mut DrawGeometry {
    crate::ffi_catch(std::ptr::null_mut(), || {
        // SAFETY: v1 has the same pointer contract and keeps its original default width.
        unsafe {
            captures_editor_draw_geometry_v2(
                kind,
                input,
                length,
                ElementStyle::default().stroke_width,
                output,
            )
        }
    })
}

/// Like v1, with an explicit finite positive stroke width for new drawing controls.
/// # Safety
/// The input/output ownership and lifetime contract is identical to v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_draw_geometry_v2(
    kind: u32,
    input: *const AbiPoint,
    length: usize,
    stroke_width: f64,
    output: *mut DrawPoints,
) -> *mut DrawGeometry {
    if input.is_null()
        || output.is_null()
        || length == 0
        || length > isize::MAX as usize / (24 * size_of::<AbiPoint>())
        || kind > 4
        || (kind != 1 && length != 2)
        || !(stroke_width as f32).is_finite()
        || stroke_width <= 0.
    {
        return ptr::null_mut();
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains readable initialized points; length is bounded above.
        let input = unsafe { std::slice::from_raw_parts(input, length) };
        if !input
            .iter()
            .all(|point| (point.x as f32).is_finite() && (point.y as f32).is_finite())
        {
            return None;
        }
        let style = ElementStyle {
            stroke_width,
            ..ElementStyle::default()
        };
        let width = style.stroke_width;
        let points = if kind == 0 {
            arrow_fill_polygon(&ShapeElement {
                base: ElementBase {
                    id: String::new(),
                    x: input[0].x,
                    y: input[0].y,
                    rotation: None,
                    locked: false,
                    visible: true,
                    opacity: 100.,
                    blend_mode: "source-over".into(),
                },
                shape: "arrow".into(),
                end_x: input[1].x,
                end_y: input[1].y,
                controls: Vec::new(),
                style,
                extra: Default::default(),
            })
        } else if kind == 1 {
            smooth_path_centerline(
                &input
                    .iter()
                    .map(|point| Point {
                        x: point.x,
                        y: point.y,
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            let shape = match kind {
                2 => ClosedShapeKind::Triangle,
                3 => ClosedShapeKind::Diamond,
                _ => ClosedShapeKind::Star,
            };
            let points = shape
                .polygon(
                    Point {
                        x: input[0].x,
                        y: input[0].y,
                    },
                    Point {
                        x: input[1].x,
                        y: input[1].y,
                    },
                )
                .expect("polygon kind");
            if !points
                .iter()
                .all(|point| point.x.is_finite() && point.y.is_finite())
            {
                return None;
            }
            points
        };
        let geometry = Box::new(DrawGeometry(
            points
                .into_iter()
                .map(|point| AbiPoint {
                    x: point.x,
                    y: point.y,
                })
                .collect(),
        ));
        Some((geometry, width))
    }));
    let Ok(Some((geometry, width))) = result else {
        return ptr::null_mut();
    };
    // SAFETY: caller retains writable descriptor storage; handle owns point storage.
    unsafe {
        output.write(DrawPoints {
            data: geometry.0.as_ptr(),
            length: geometry.0.len(),
            stroke_width: width,
        })
    };
    Box::into_raw(geometry)
}

/// # Safety
/// Free a live geometry handle exactly once, after all point borrows end. Null is allowed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_draw_geometry_free_v1(handle: *mut DrawGeometry) {
    crate::ffi_catch((), || {
        if !handle.is_null() {
            // SAFETY: caller transfers the uniquely owned live handle.
            drop(unsafe { Box::from_raw(handle) });
        }
    })
}

/// Open from isolated native History/draft roots on a host worker.
///
/// # Safety
/// Input is readable NUL-terminated UTF-8 during the call. Non-null output is
/// aligned writable pointer storage; free its JSON with captures_settings_free_v1.
/// Serialize all returned session calls, including free, on one worker.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_open_v1(
    request_json: *const c_char,
    output: *mut *mut c_char,
) -> *mut EditorSession {
    if output.is_null() {
        return ptr::null_mut();
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains readable input throughout this call.
        let request = serde_json::from_str::<OpenRequest>(unsafe { text(request_json) }?)
            .map_err(|error| error.to_string())?;
        EditorSession::open_with_fonts(request, Some(captures_app::editor_fonts::bundled()))
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    let (handle, json_ptr) = match result {
        Ok(mut session) => {
            session.refresh_layer_thumbnails();
            let json_ptr = crate::region::ok_response(&session.snapshot());
            (Box::into_raw(Box::new(session)), json_ptr)
        }
        Err(error) => (ptr::null_mut(), crate::region::err_response(&error)),
    };
    // SAFETY: caller supplies aligned writable pointer storage.
    unsafe { output.write(json_ptr) };
    handle
}

#[derive(Deserialize)]
struct SaveNewRequest {
    history_root: PathBuf,
    destination: PathBuf,
    options: ExportOptions,
    mode: captures_capture::CaptureMode,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveOriginalRequest {
    destination: PathBuf,
    options: ExportOptions,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportImageRequest {
    name: String,
    selected_id: Option<String>,
    point: Option<Point>,
}

/// Import one host-decoded image and return its stable layer ID plus snapshot.
/// The pixel descriptor and rows are borrowed only for this call; successful
/// validation copies them into storage owned by the serialized editor session.
///
/// # Safety
/// Non-null session is live and exclusively owned for the call. Non-null pixels
/// points to a readable descriptor whose actual top-down straight-alpha sRGB
/// RGBA8 bytes in each row are initialized and readable through the call. Row
/// padding need not be initialized and is never read. Input JSON is readable,
/// NUL-terminated UTF-8. Free the owned response with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_import_image_v1(
    session: *mut EditorSession,
    pixels: *const RegionPixels,
    request_json: *const c_char,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains readable JSON and pixel metadata for this call.
        let request = serde_json::from_str::<ImportImageRequest>(unsafe { text(request_json) }?)
            .map_err(|error| error.to_string())?;
        let session = unsafe { session.as_mut() }.ok_or("editor handle is null")?;
        let pixels = unsafe { pixels.as_ref() }.ok_or("editor import pixels are null")?;
        // SAFETY: validated layout bounds every byte read from caller storage.
        let pixels = unsafe { copy_import_pixels(pixels) }?;
        let layer_id = session.import_image(ImportImage {
            pixels,
            name: request.name,
            selected_id: request.selected_id,
            point: request.point,
        })?;
        session.refresh_layer_thumbnails();
        #[derive(Serialize)]
        struct Imported<S> {
            layer_id: String,
            snapshot: S,
        }
        Ok::<_, String>(crate::region::ok_response(&Imported {
            layer_id,
            snapshot: session.snapshot(),
        }))
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    match result {
        Ok(json_ptr) => json_ptr,
        Err(error) => response(json!({"ok":false,"error":error})),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportImagesRequest {
    names: Vec<String>,
    /// The capture each image came from, when it was a prepared drag.
    #[serde(default)]
    source_artifact_ids: Vec<Option<String>>,
    selected_id: Option<String>,
    point: Option<Point>,
}

/// Import a decoded batch as one atomic edit, returning the last layer ID.
///
/// # Safety
/// The session is live and exclusively owned. `pixels` points to `count` aligned,
/// initialized readable descriptors, each with the same borrowed RGBA row contract
/// as `captures_editor_import_image_v1`. All buffers and NUL-terminated request JSON
/// remain live through this call. Free the response with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_import_images_v1(
    session: *mut EditorSession,
    pixels: *const RegionPixels,
    count: usize,
    request_json: *const c_char,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains readable JSON and a serialized live session.
        let request = serde_json::from_str::<ImportImagesRequest>(unsafe { text(request_json) }?)
            .map_err(|error| error.to_string())?;
        let session = unsafe { session.as_mut() }.ok_or("editor handle is null")?;
        if count == 0
            || count != request.names.len()
            || pixels.is_null()
            || count > isize::MAX as usize / std::mem::size_of::<RegionPixels>()
        {
            return Err("Invalid editor image batch descriptors.".into());
        }
        // SAFETY: descriptor span was checked and caller provides readable storage.
        let pixels = unsafe { std::slice::from_raw_parts(pixels, count) };
        let mut total = 0_u64;
        // Bound the aggregate allocation before copying any caller pixels.
        for image in pixels {
            let size = u64::from(image.width) * u64::from(image.height);
            if size > MAX_RENDER_PIXELS.saturating_sub(total) {
                return Err("Editor images exceed the total decoded-pixel limit.".into());
            }
            total += size;
        }
        let mut sources = request.source_artifact_ids.into_iter();
        let images = pixels
            .iter()
            .zip(request.names)
            .map(|(pixels, name)| {
                let source = sources.next().flatten();
                // SAFETY: the single-image validator checks each row layout before copying.
                unsafe { copy_import_pixels(pixels) }.map(|pixels| (name, pixels, source))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let layer_id = session.import_sourced_images(images, request.selected_id, request.point)?;
        session.refresh_layer_thumbnails();
        #[derive(Serialize)]
        struct Imported<S> {
            layer_id: String,
            snapshot: S,
        }
        Ok::<_, String>(crate::region::ok_response(&Imported {
            layer_id,
            snapshot: session.snapshot(),
        }))
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    match result {
        Ok(json_ptr) => json_ptr,
        Err(error) => response(json!({"ok":false,"error":error})),
    }
}

unsafe fn copy_import_pixels(pixels: &RegionPixels) -> Result<RgbaImage, String> {
    let width = pixels.width;
    let height = pixels.height;
    let pixel_count = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > MAX_RENDER_DIMENSION
        || height > MAX_RENDER_DIMENSION
        || pixel_count > MAX_RENDER_PIXELS
    {
        return Err("Editor images exceed the dimension or total decoded-pixel limit.".into());
    }
    let tight_row = usize::try_from(width)
        .ok()
        .and_then(|width| width.checked_mul(4))
        .ok_or("editor import dimensions overflow")?;
    if pixels.bytes_per_row < tight_row {
        return Err("editor import row stride is too small".into());
    }
    let last_row = usize::try_from(height - 1)
        .ok()
        .and_then(|height| height.checked_mul(pixels.bytes_per_row))
        .ok_or("editor import layout overflows")?;
    let required = last_row
        .checked_add(tight_row)
        .filter(|required| *required <= isize::MAX as usize)
        .ok_or("editor import layout overflows")?;
    if pixels.length < required {
        return Err("editor import pixel buffer is too short".into());
    }
    if pixels.data.is_null() {
        return Err("editor import pixel data is null".into());
    }
    let owned_length = usize::try_from(pixel_count)
        .ok()
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or("editor import dimensions overflow")?;
    let mut owned = Vec::with_capacity(owned_length);
    for row in 0..height as usize {
        let start = row
            .checked_mul(pixels.bytes_per_row)
            .ok_or("editor import layout overflows")?;
        // SAFETY: required was checked against the declared length and pointer
        // arithmetic bounds. The caller initializes each tight RGBA row; this
        // slice deliberately excludes possibly uninitialized row padding.
        let source = unsafe { std::slice::from_raw_parts(pixels.data.add(start), tight_row) };
        owned.extend_from_slice(source);
    }
    RgbaImage::from_raw(width, height, owned).ok_or_else(|| "invalid editor image layout".into())
}

/// Publish the edited frame as a new file and distinct History artifact.
/// Does not mutate the session or save its draft. Run on the session worker.
///
/// # Safety
/// Non-null session is live and not accessed/freed concurrently. Input is
/// readable NUL-terminated UTF-8. Free owned JSON with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_save_new_v1(
    session: *const EditorSession,
    request_json: *const c_char,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains readable input and a live serialized session.
        let request = serde_json::from_str::<SaveNewRequest>(unsafe { text(request_json) }?)
            .map_err(|error| error.to_string())?;
        let session = unsafe { session.as_ref() }.ok_or("editor handle is null")?;
        if session.has_active_text_input() {
            return Err("Finish or cancel the active text input before continuing.".into());
        }
        captures_app::editor_output::save_new_export(
            &request.history_root,
            &session.pixels(),
            &request.destination,
            request.options,
            request.mode,
        )
        .map_err(|error| error.to_string())
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    response(match result {
        Ok(saved) => json!({"ok":true,"result":saved}),
        Err(error) => json!({"ok":false,"error":error}),
    })
}

/// Replace the original saved screenshot and its existing History item without
/// mutating editor or draft state. Run on the serialized session worker.
///
/// # Safety
/// Non-null session is live and not accessed/freed concurrently. Input is
/// readable NUL-terminated UTF-8. Free owned JSON with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_save_original_v1(
    session: *const EditorSession,
    request_json: *const c_char,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let request = serde_json::from_str::<SaveOriginalRequest>(unsafe { text(request_json) }?)
            .map_err(|error| error.to_string())?;
        let session = unsafe { session.as_ref() }.ok_or("editor handle is null")?;
        session.save_original_export(&request.destination, request.options)
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    response(match result {
        Ok(saved) => json!({"ok":true,"result":saved}),
        Err(error) => json!({"ok":false,"error":error}),
    })
}

/// Apply one command and return a snapshot, never image bytes.
///
/// # Safety
/// Non-null handle is live and exclusively owned for the call. Input is readable
/// NUL-terminated UTF-8. Free the owned JSON with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_request_v1(
    handle: *mut EditorSession,
    request_json: *const c_char,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains valid input and exclusive handle ownership.
        let request = serde_json::from_str::<Request>(unsafe { text(request_json) }?)
            .map_err(|error| error.to_string())?;
        let session = unsafe { handle.as_mut() }.ok_or("editor handle is null")?;
        let skip_thumbnails = matches!(request, Request::AutosaveDraft { .. });
        session.execute(request)?;
        if !skip_thumbnails {
            session.refresh_layer_thumbnails();
        }
        Ok::<_, String>(crate::region::ok_response(&session.snapshot()))
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    match result {
        Ok(ptr) => ptr,
        Err(error) => crate::region::err_response(&error),
    }
}

/// Retain the current copied contents independently of subsequent Copy commands.
/// Null means no copied layer. The retained handle may outlive the session, but
/// can only be pasted into that same, non-reset session.
///
/// # Safety
/// Non-null session is live and not accessed/freed concurrently. Release the
/// returned handle exactly once with captures_editor_layer_clipboard_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_layer_clipboard_v1(
    session: *const EditorSession,
) -> *const CopiedLayer {
    crate::ffi_catch(std::ptr::null(), || {
        // SAFETY: caller retains a live serialized session.
        unsafe { session.as_ref() }
            .and_then(EditorSession::copied_layer)
            .map_or(ptr::null(), Arc::into_raw)
    })
}

/// # Safety
/// Null or a live owned handle returned by captures_editor_layer_clipboard_v1.
/// Release exactly once, after all calls using it finish, on any thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_layer_clipboard_free_v1(clipboard: *const CopiedLayer) {
    crate::ffi_catch((), || {
        if !clipboard.is_null() {
            // SAFETY: caller transfers one retained strong reference.
            drop(unsafe { Arc::from_raw(clipboard) });
        }
    })
}

/// Paste retained contents, without consulting the current clipboard. Request
/// JSON contains new_id and optional after_id; returns the usual snapshot JSON.
///
/// # Safety
/// Session is live and exclusively owned for the call. Clipboard is a live
/// retained handle; neither handle may be freed concurrently. Input is readable
/// NUL-terminated UTF-8. Free the returned JSON with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_paste_layer_v1(
    session: *mut EditorSession,
    clipboard: *const CopiedLayer,
    request_json: *const c_char,
) -> *mut c_char {
    #[derive(Deserialize)]
    struct Paste {
        new_id: String,
        after_id: Option<String>,
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains readable input and exclusive session ownership.
        let request = serde_json::from_str::<Paste>(unsafe { text(request_json) }?)
            .map_err(|error| error.to_string())?;
        let session = unsafe { session.as_mut() }.ok_or("editor handle is null")?;
        if clipboard.is_null() {
            return Err("copied layer handle is null".into());
        }
        // SAFETY: retain a separate reference to the caller's live Arc handle.
        let clipboard = unsafe {
            Arc::increment_strong_count(clipboard);
            Arc::from_raw(clipboard)
        };
        session.execute(Request::PasteRetainedLayer {
            clipboard,
            new_id: request.new_id,
            after_id: request.after_id,
        })?;
        session.refresh_layer_thumbnails();
        Ok::<_, String>(crate::region::ok_response(&session.snapshot()))
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    match result {
        Ok(ptr) => ptr,
        Err(error) => crate::region::err_response(&error),
    }
}

/// Encode on the session worker without changing editor state or doing I/O.
/// Returns independently owned bytes and an owned metadata/error JSON response.
///
/// # Safety
/// Non-null session is live and not accessed/freed concurrently. Input is readable
/// NUL-terminated UTF-8. Non-null output is aligned writable pointer storage; free
/// its JSON with captures_settings_free_v1. Null output refuses the operation.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_encode_v1(
    session: *const EditorSession,
    options_json: *const c_char,
    output: *mut *mut c_char,
) -> *mut Vec<u8> {
    if output.is_null() {
        return ptr::null_mut();
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains readable input and a live serialized session.
        let options = serde_json::from_str::<ExportOptions>(unsafe { text(options_json) }?)
            .map_err(|error| error.to_string())?;
        let session = unsafe { session.as_ref() }.ok_or("editor handle is null")?;
        session.encode_export(options)
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    let (handle, value) = match result {
        Ok(bytes) => {
            let value = json!({"ok":true,"result":{"length":bytes.len()}});
            (Box::into_raw(Box::new(bytes)), value)
        }
        Err(error) => (ptr::null_mut(), json!({"ok":false,"error":error})),
    };
    // SAFETY: caller supplies aligned writable pointer storage.
    unsafe { output.write(response(value)) };
    handle
}

#[repr(C)]
pub struct EditorBytes {
    pub data: *const u8,
    pub length: usize,
}

/// Borrow encoded bytes; false leaves output unchanged.
///
/// # Safety
/// Non-null export is a live handle from captures_editor_encode_v1, retained
/// throughout all reads. Non-null output is aligned writable EditorBytes storage.
/// Never mutate/free the data pointer. The handle may outlive the editor session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_export_bytes_v1(
    export: *const Vec<u8>,
    output: *mut EditorBytes,
) -> bool {
    crate::ffi_catch(false, || {
        if export.is_null() || output.is_null() {
            return false;
        }
        // SAFETY: caller retains live export storage and aligned writable output.
        let bytes = unsafe { &*export };
        unsafe {
            output.write(EditorBytes {
                data: bytes.as_ptr(),
                length: bytes.len(),
            })
        };
        true
    })
}

/// # Safety
/// Null or a live export from captures_editor_encode_v1, released exactly once
/// after all byte borrows end. May run on a different thread from the session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_export_free_v1(export: *mut Vec<u8>) {
    crate::ffi_catch((), || {
        if !export.is_null() {
            // SAFETY: caller transfers unique ownership after all reads finish.
            drop(unsafe { Box::from_raw(export) });
        }
    })
}

/// A previewed gesture ended without an edit: free the frames its previews
/// kept. The next preview builds them again.
/// # Safety
/// Null, or a live session not accessed concurrently.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_end_preview_v1(session: *mut EditorSession) {
    crate::ffi_catch((), || {
        // SAFETY: caller retains a live serialized session or passes null.
        if let Some(session) = unsafe { session.as_mut() } {
            session.end_preview();
        }
    })
}

/// Render drawing pixels without publishing an edit or writing a draft.
/// # Safety
/// Session is live and serialized, JSON is readable NUL-terminated UTF-8, and
/// non-null output is writable pointer storage. Free its JSON with
/// captures_settings_free_v1 and the independent frame with frame_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_preview_drawing_v1(
    session: *mut EditorSession,
    request_json: *const c_char,
    output: *mut *mut c_char,
) -> *mut Arc<RgbaImage> {
    if output.is_null() {
        return ptr::null_mut();
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains a live serialized session and readable JSON.
        let request = serde_json::from_str::<Request>(unsafe { text(request_json) }?)
            .map_err(|error| error.to_string())?;
        let session = unsafe { session.as_mut() }.ok_or("editor handle is null")?;
        session.preview_drawing_with_geometry(request)
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    let (frame, json_ptr) = match result {
        Ok(preview) => {
            #[derive(Serialize)]
            struct PreviewResult<'a, O, G> {
                text_bounds: &'a TextBounds,
                selection_outlines: &'a O,
                guides: &'a [G],
            }
            let json_ptr = crate::region::ok_response(&PreviewResult {
                text_bounds: &preview.text_bounds,
                selection_outlines: &preview.selection_outlines,
                guides: &preview.guides,
            });
            (Box::into_raw(Box::new(preview.pixels)), json_ptr)
        }
        Err(error) => (ptr::null_mut(), response(json!({"ok":false,"error":error}))),
    };
    // SAFETY: caller supplies writable pointer storage.
    unsafe { output.write(json_ptr) };
    frame
}

/// Remove-background wand colour loupe at document point (`x`, `y`): the
/// magnified natural pixels and label of the image a wand click there would
/// edit (`captures_app::editor_image_background::WandLoupe`: pixel, color,
/// tiles, extent, text, transparent, accessible_label), or `null` when the
/// point is off every visible image. Read-only; no render or I/O.
///
/// # Safety
/// Non-null handle is live and is not mutated/freed concurrently. Returns owned
/// success/error JSON; free with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_wand_loupe_v1(
    handle: *const EditorSession,
    x: f64,
    y: f64,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if !x.is_finite() || !y.is_finite() {
            return Err("Wand loupe coordinates must be finite.".to_owned());
        }
        // SAFETY: caller retains a live session without concurrent mutations.
        let session = unsafe { handle.as_ref() }.ok_or("editor handle is null")?;
        Ok(crate::region::ok_response(
            &session.wand_loupe(Point { x, y }),
        ))
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    match result {
        Ok(json_ptr) => json_ptr,
        Err(error) => response(json!({"ok":false,"error":error})),
    }
}

/// Decode an imported file on a host's decode worker into an independent frame.
/// Does not access a session, publish an edit, write files or resolve resources.
///
/// # Safety
/// Path is readable NUL-terminated UTF-8. Non-null output is aligned writable
/// pointer storage. Null output refuses decoding. Free response JSON with
/// settings_free_v1 and pixels with frame_free_v1 after all borrows finish.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_decode_image_v1(
    path: *const c_char,
    output: *mut *mut c_char,
) -> *mut Arc<RgbaImage> {
    if output.is_null() {
        return ptr::null_mut();
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller retains readable UTF-8 path storage for this call.
        let path = PathBuf::from(unsafe { text(path) }?);
        captures_app::editor_image_decode::decode_import(&path)
    }))
    .unwrap_or_else(|_| Err("internal panic".into()));
    let (frame, value) = match result {
        Ok(pixels) => (
            Box::into_raw(Box::new(Arc::new(pixels))),
            json!({"ok":true,"result":{}}),
        ),
        Err(error) => (ptr::null_mut(), json!({"ok":false,"error":error})),
    };
    // SAFETY: caller supplies writable output pointer storage.
    unsafe { output.write(response(value)) };
    frame
}

/// Retain the current frame without copying pixels; null input returns null.
///
/// # Safety
/// Non-null handle is live and is not accessed/freed concurrently. Release the
/// returned frame once with captures_editor_frame_free_v1. It outlives edits and
/// session destruction and may be transferred to the UI thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_frame_v1(
    handle: *const EditorSession,
) -> *mut Arc<RgbaImage> {
    crate::ffi_catch(std::ptr::null_mut(), || {
        // SAFETY: caller retains a live session without concurrent mutations.
        unsafe { handle.as_ref() }
            .map(|session| Box::into_raw(Box::new(session.pixels())))
            .unwrap_or(ptr::null_mut())
    })
}

/// Borrow top-down straight-alpha sRGB RGBA8. False leaves output unchanged.
///
/// # Safety
/// Non-null frame is live and remains so throughout every pixel read. Non-null
/// output is aligned writable RegionPixels storage. Never modify/free data.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_frame_pixels_v1(
    frame: *const Arc<RgbaImage>,
    output: *mut RegionPixels,
) -> bool {
    crate::ffi_catch(false, || {
        if frame.is_null() || output.is_null() {
            return false;
        }
        // SAFETY: caller retains a valid immutable frame through all pixel reads.
        let image = unsafe { &*frame };
        let pixels = RegionPixels {
            data: image.as_ptr(),
            length: image.len(),
            width: image.width(),
            height: image.height(),
            bytes_per_row: image.width() as usize * 4,
        };
        // SAFETY: output is aligned writable storage.
        unsafe { output.write(pixels) };
        true
    })
}

/// # Safety
/// Null or a live frame from captures_editor_frame_v1, released exactly once
/// after every borrow has ended. May run on the UI thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_frame_free_v1(frame: *mut Arc<RgbaImage>) {
    crate::ffi_catch((), || {
        if !frame.is_null() {
            // SAFETY: caller transfers unique box ownership; shared pixels use Arc.
            drop(unsafe { Box::from_raw(frame) });
        }
    })
}

/// No implicit save on close. Hosts explicitly flush drafts before freeing.
///
/// # Safety
/// Null or live exclusive session from open, released once on its owner worker.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_editor_free_v1(handle: *mut EditorSession) {
    crate::ffi_catch((), || {
        clear_move_text_bounds_cache();
        if !handle.is_null() {
            // SAFETY: caller transfers unique ownership after all calls complete.
            drop(unsafe { Box::from_raw(handle) });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::{CStr, CString},
        mem::MaybeUninit,
    };

    #[test]
    fn crop_abi_latches_shift_clamps_and_rejects_invalid_input_without_mutation() {
        let origin = AbiPoint { x: 20., y: 30. };
        let canvas = captures_app::selection::Bounds {
            width: 300.,
            height: 180.,
        };
        let drag = captures_editor_crop_begin_v1(origin, canvas, 0., false);
        assert!(!drag.is_null());
        let mut output = captures_app::selection::Rect {
            x: 9.,
            y: 8.,
            width: 7.,
            height: 6.,
        };
        // SAFETY: one live exclusive owner, writable separate descriptor, freed once below.
        unsafe {
            assert!(captures_editor_crop_update_v1(
                drag,
                AbiPoint { x: 140., y: 70. },
                0.,
                false,
                &mut output
            ));
            assert_eq!(
                (output.x, output.y, output.width, output.height),
                (20., 30., 120., 40.)
            );
            assert!(captures_editor_crop_update_v1(
                drag,
                AbiPoint { x: 260., y: 90. },
                0.,
                true,
                &mut output
            ));
            assert_eq!(
                (output.width, output.height),
                (240., 80.),
                "Shift retains 3:1, not square"
            );
            assert!(!captures_editor_crop_update_v1(
                drag,
                AbiPoint { x: f64::NAN, y: 1. },
                0.,
                false,
                &mut output
            ));
            assert!(!captures_editor_crop_update_v1(
                drag,
                origin,
                -1.,
                false,
                &mut output
            ));
            assert!(!captures_editor_crop_update_v1(
                drag,
                origin,
                0.,
                false,
                ptr::null_mut()
            ));
            assert_eq!((output.width, output.height), (240., 80.));
            assert!(captures_editor_crop_update_v1(
                drag,
                AbiPoint { x: 260., y: 120. },
                0.,
                true,
                &mut output
            ));
            assert_eq!(
                (output.width, output.height),
                (270., 90.),
                "invalid calls did not clear the latch"
            );
            assert!(captures_editor_crop_update_v1(
                drag,
                AbiPoint { x: 260., y: 90. },
                0.,
                false,
                &mut output
            ));
            assert_eq!((output.width, output.height), (240., 60.));
            assert!(captures_editor_crop_update_v1(
                drag,
                AbiPoint { x: 260., y: 90. },
                1.,
                true,
                &mut output
            ));
            assert_eq!(
                (output.width, output.height),
                (150., 150.),
                "preset wins and clamps to bottom"
            );
            assert!(captures_editor_crop_update_v1(
                drag,
                AbiPoint { x: -20., y: 400. },
                0.,
                false,
                &mut output
            ));
            assert_eq!(
                (output.x, output.y, output.width, output.height),
                (0., 30., 20., 150.)
            );
            assert!(!captures_editor_crop_update_v1(
                ptr::null_mut(),
                origin,
                0.,
                false,
                &mut output
            ));
            captures_editor_crop_free_v1(drag);
            captures_editor_crop_free_v1(ptr::null_mut());
        }
        assert!(captures_editor_crop_begin_v1(origin, canvas, f64::NAN, false).is_null());
        assert!(
            captures_editor_crop_begin_v1(
                origin,
                captures_app::selection::Bounds {
                    width: 0.,
                    height: 180.
                },
                0.,
                false
            )
            .is_null()
        );
    }

    #[test]
    fn viewport_abi_copies_geometry_and_leaves_invalid_outputs_untouched() {
        let fit = captures_app::selection::Rect {
            x: 30.,
            y: 80.,
            width: 400.,
            height: 150.,
        };
        let canvas = captures_app::selection::Bounds {
            width: 800.,
            height: 300.,
        };
        let mut viewport = Viewport::default();
        let mut rect = fit;
        // SAFETY: descriptors are live and writable; null outputs are supported.
        unsafe {
            assert!(captures_editor_viewport_zoom_v1(
                viewport,
                fit,
                canvas,
                125.,
                AbiPoint { x: 130., y: 120. },
                &mut viewport
            ));
            assert!(captures_editor_viewport_rect_v1(
                viewport, fit, canvas, &mut rect
            ));
            assert_eq!(
                (rect.x, rect.y, rect.width, rect.height),
                (-120., 20., 1000., 375.)
            );
            let before = viewport;
            assert!(!captures_editor_viewport_zoom_v1(
                viewport,
                fit,
                canvas,
                f64::NAN,
                AbiPoint { x: 0., y: 0. },
                &mut viewport
            ));
            assert_eq!(viewport, before);
            assert!(!captures_editor_viewport_rect_v1(
                viewport,
                fit,
                captures_app::selection::Bounds {
                    width: 0.,
                    height: 1.
                },
                &mut rect
            ));
            assert_eq!(rect.x, -120.);
            assert!(!captures_editor_viewport_rect_v1(
                viewport,
                fit,
                canvas,
                ptr::null_mut()
            ));
            assert!(!captures_editor_viewport_zoom_v1(
                viewport,
                fit,
                canvas,
                100.,
                AbiPoint { x: 0., y: 0. },
                ptr::null_mut()
            ));
        }
        assert_eq!(captures_editor_viewport_wheel_factor_v1(f64::NAN), 0.);
        assert!(captures_editor_viewport_wheel_factor_v1(-80.) > 1.);
    }

    #[test]
    fn move_abi_retains_original_geometry_and_rejects_invalid_output() {
        let (_data, request, _) = editor_fixture();
        // SAFETY: strings and descriptors are live for each call. Each owner is
        // freed once; neither the input JSON nor session outlives construction.
        unsafe {
            let session = open_editor(&request);
            let snapshot = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"snapshot\"}".as_ptr(),
            ));
            let mut document = snapshot["result"]["document"].clone();
            document["width"] = json!(240);
            document["height"] = json!(200);
            let image = &mut document["elements"][0];
            image["locked"] = json!(false);
            image["x"] = json!(40);
            image["y"] = json!(50);
            image["width"] = json!(80);
            image["height"] = json!(40);
            let input = CString::new(document.to_string()).unwrap();
            let mut drag = ptr::null_mut();
            let rejected = take_json(captures_editor_move_begin_v1(
                input.as_ptr(),
                c"missing".as_ptr(),
                1.,
                &mut drag,
            ));
            assert_eq!(rejected["ok"], false);
            assert!(drag.is_null());
            let created = take_json(captures_editor_move_begin_v1(
                input.as_ptr(),
                c"capture-background".as_ptr(),
                1.,
                &mut drag,
            ));
            assert_eq!(created["ok"], true);
            assert!(!drag.is_null());
            drop(input);
            drop(document);
            captures_editor_free_v1(session);
            let mut output = MaybeUninit::<ResizePreview>::uninit();
            assert!(captures_editor_move_preview_v1(
                drag,
                AbiPoint { x: -31., y: -27. },
                output.as_mut_ptr(),
            ));
            let mut output = output.assume_init();
            assert_eq!((output.outline[0].x, output.outline[0].y), (0., 23.));
            assert_eq!(output.guide_count, 1);
            assert_eq!(
                (output.guides[0].orientation, output.guides[0].position),
                (0, 0.)
            );
            assert!(!captures_editor_move_preview_v1(
                drag,
                AbiPoint { x: f64::NAN, y: 0. },
                &mut output,
            ));
            assert_eq!(output.outline[0].y, 23.);
            assert!(captures_editor_move_preview_v1(
                drag,
                AbiPoint { x: 12., y: 17. },
                &mut output,
            ));
            assert_eq!((output.outline[0].x, output.outline[0].y), (52., 67.));
            assert_eq!(output.guide_count, 0);
            assert!(!captures_editor_move_preview_v1(
                drag,
                AbiPoint { x: 0., y: 0. },
                ptr::null_mut()
            ));
            assert!(!captures_editor_move_preview_v1(
                ptr::null(),
                AbiPoint { x: 0., y: 0. },
                &mut output
            ));
            captures_editor_move_free_v1(drag);
            captures_editor_move_free_v1(ptr::null_mut());
        }
    }

    #[test]
    fn resize_abi_retains_original_geometry_and_rejects_invalid_output() {
        let (_data, request, _) = editor_fixture();
        // SAFETY: strings and descriptors are live for each call; each owner is
        // freed exactly once. The session and input strings die before preview.
        unsafe {
            let session = open_editor(&request);
            let snapshot = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"snapshot\"}".as_ptr(),
            ));
            let mut document = snapshot["result"]["document"].clone();
            document["width"] = json!(240);
            document["height"] = json!(200);
            let image = &mut document["elements"][0];
            image["locked"] = json!(false);
            image["x"] = json!(40);
            image["y"] = json!(50);
            image["width"] = json!(80);
            image["height"] = json!(40);
            let input = CString::new(document.to_string()).unwrap();
            let mut drag = ptr::null_mut();
            let miss = take_json(captures_editor_resize_begin_v1(
                input.as_ptr(),
                c"capture-background".as_ptr(),
                AbiPoint { x: 80., y: 70. },
                1.,
                &mut drag,
            ));
            assert_eq!(miss["result"]["handle"], json!(null));
            assert!(drag.is_null());
            let hit = take_json(captures_editor_resize_begin_v1(
                input.as_ptr(),
                c"capture-background".as_ptr(),
                AbiPoint { x: 120., y: 70. },
                1.,
                &mut drag,
            ));
            assert_eq!(hit["result"]["handle"], json!(3));
            assert!(!drag.is_null());
            drop(input);
            drop(document);
            captures_editor_free_v1(session);
            let mut output = MaybeUninit::<ResizePreview>::uninit();
            assert!(captures_editor_resize_preview_v1(
                drag,
                AbiPoint { x: 159., y: 75. },
                true,
                output.as_mut_ptr()
            ));
            let mut output = output.assume_init();
            assert_eq!((output.outline[0].x, output.outline[0].y), (40., 50.));
            assert_eq!((output.outline[2].x, output.outline[2].y), (159., 90.));
            assert_eq!(output.guide_count, 0);
            assert!(!captures_editor_resize_preview_v1(
                drag,
                AbiPoint { x: f64::NAN, y: 1. },
                false,
                &mut output
            ));
            assert_eq!(output.outline[2].x, 159.);
            assert!(captures_editor_resize_preview_v1(
                drag,
                AbiPoint { x: 231., y: 75. },
                false,
                &mut output
            ));
            assert_eq!(output.outline[2].x, 240.);
            assert_eq!(output.guide_count, 1);
            assert_eq!(
                (output.guides[0].orientation, output.guides[0].position),
                (0, 240.)
            );
            assert!(!captures_editor_resize_preview_v1(
                drag,
                AbiPoint { x: 159., y: 75. },
                false,
                ptr::null_mut()
            ));
            captures_editor_resize_free_v1(drag);
            captures_editor_resize_free_v1(ptr::null_mut());
        }
    }

    #[test]
    fn configurable_rotation_abi_preserves_v1_default_and_v2_bounds() {
        let outline = [
            AbiPoint { x: 20., y: 30. },
            AbiPoint { x: 100., y: 30. },
            AbiPoint { x: 100., y: 70. },
            AbiPoint { x: 20., y: 70. },
        ];
        let start = AbiPoint { x: 60., y: 2. };
        let current = AbiPoint { x: 84., y: 14. }; // 33.69°, not a default or custom stop.
        let mut output = MaybeUninit::<RotationPreview>::uninit();
        // SAFETY: live four-point input and writable output; no pointers retained.
        unsafe {
            assert!(captures_editor_rotation_preview_v1(
                outline.as_ptr(),
                0.,
                start,
                current,
                true,
                output.as_mut_ptr()
            ));
            let mut output = output.assume_init();
            assert!((output.radians - std::f64::consts::PI / 6.).abs() < 1e-12);
            for (degrees, expected) in [(37., 37.), (0., 34.), (181., 0.), (f64::NAN, 30.)] {
                assert!(captures_editor_rotation_preview_v2(
                    outline.as_ptr(),
                    0.,
                    start,
                    current,
                    true,
                    degrees,
                    &mut output
                ));
                assert!((output.radians - expected * std::f64::consts::PI / 180.).abs() < 1e-12);
            }
            assert!(captures_editor_rotation_preview_v2(
                outline.as_ptr(),
                0.,
                start,
                current,
                false,
                37.,
                &mut output
            ));
            assert!((output.radians - 24_f64.atan2(36.)).abs() < 1e-12);
            let before = output.radians;
            assert!(!captures_editor_rotation_preview_v2(
                ptr::null(),
                0.,
                start,
                current,
                true,
                37.,
                &mut output
            ));
            assert_eq!(output.radians, before);
        }
    }

    #[test]
    fn rotation_abi_copies_geometry_and_leaves_failed_outputs_untouched() {
        let mut outline = [
            AbiPoint { x: 20., y: 30. },
            AbiPoint { x: 100., y: 30. },
            AbiPoint { x: 100., y: 70. },
            AbiPoint { x: 20., y: 70. },
        ];
        let canvas = captures_app::selection::Bounds {
            width: 200.,
            height: 150.,
        };
        let mut handle = MaybeUninit::<RotationHandle>::uninit();
        let mut preview = MaybeUninit::<RotationPreview>::uninit();
        // SAFETY: initialized four-point input, aligned descriptor outputs; only
        // assume initialized after successful calls. No pointers are retained.
        unsafe {
            assert!(captures_editor_rotation_handle_v1(
                outline.as_ptr(),
                0.,
                1.,
                canvas,
                handle.as_mut_ptr()
            ));
            let mut handle = handle.assume_init();
            assert_eq!(
                (
                    handle.anchor.x,
                    handle.anchor.y,
                    handle.handle.x,
                    handle.handle.y
                ),
                (60., 70., 60., 98.)
            );
            assert!(captures_editor_rotation_handle_v1(
                outline.as_ptr(),
                0.,
                2.,
                canvas,
                &mut handle
            ));
            assert_eq!(
                (handle.handle.x, handle.handle.y, handle.hit_radius),
                (60., 16., 6.25)
            );
            assert!(captures_editor_rotation_preview_v1(
                outline.as_ptr(),
                0.,
                AbiPoint { x: 60., y: 2. },
                AbiPoint { x: 108., y: 50. },
                true,
                preview.as_mut_ptr()
            ));
            let mut preview = preview.assume_init();
            assert!((preview.radians - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
            for (actual, (x, y)) in
                preview
                    .outline
                    .iter()
                    .zip([(80., 10.), (80., 90.), (40., 90.), (40., 10.)])
            {
                assert!((actual.x - x).abs() < 1e-12 && (actual.y - y).abs() < 1e-12);
            }
            outline[0].x = f64::NAN;
            assert!(!captures_editor_rotation_handle_v1(
                outline.as_ptr(),
                0.,
                1.,
                canvas,
                &mut handle
            ));
            assert_eq!(handle.hit_radius, 6.25);
            assert!(!captures_editor_rotation_preview_v1(
                outline.as_ptr(),
                0.,
                AbiPoint { x: 0., y: 0. },
                AbiPoint { x: 0., y: 0. },
                false,
                &mut preview
            ));
            assert!((preview.outline[0].x - 80.).abs() < 1e-12);
            assert!(!captures_editor_rotation_handle_v1(
                ptr::null(),
                0.,
                1.,
                canvas,
                &mut handle
            ));
            assert!(!captures_editor_rotation_preview_v1(
                outline.as_ptr(),
                0.,
                AbiPoint { x: 0., y: 0. },
                AbiPoint { x: 0., y: 0. },
                false,
                ptr::null_mut()
            ));
        }
    }

    #[test]
    fn drawing_shadow_defaults_follow_width_and_reject_invalid_input() {
        // SAFETY: each returned allocation is consumed/freed exactly once.
        unsafe {
            for (width, blur, y) in [(2., 6., 2.), (13., 11.05, 4.), (40., 34., 13.)] {
                let result = take_json(captures_editor_default_shadow_v1(width));
                assert_eq!(result["ok"], true);
                assert_eq!(
                    result["result"],
                    json!({"color":"#000000", "opacity":45.,
                    "blur":blur, "offsetX":0., "offsetY":y})
                );
            }
            for width in [1.99, 40.01, f64::NAN, f64::INFINITY] {
                assert_eq!(
                    take_json(captures_editor_default_shadow_v1(width))["ok"],
                    false
                );
            }
        }
    }

    #[test]
    fn wand_loupe_samples_natural_pixels_and_snapshots_carry_trim_state() {
        let (_data, request, original) = editor_fixture();
        // SAFETY: all inputs are retained C strings; responses/session freed once.
        unsafe {
            let session = open_editor(&request);
            let loupe = take_json(captures_editor_wand_loupe_v1(session, 2.5, 1.5));
            assert_eq!(loupe["ok"], true);
            assert_eq!(loupe["result"]["pixel"], json!([2, 1]));
            let [r, g, b, _] = original.get_pixel(2, 1).0;
            assert_eq!(loupe["result"]["text"], format!("#{r:02x}{g:02x}{b:02x}"));
            assert_eq!(loupe["result"]["tiles"].as_array().unwrap().len(), 121);
            let off = take_json(captures_editor_wand_loupe_v1(session, 50., 1.));
            assert_eq!(off["result"], serde_json::Value::Null);
            let invalid = take_json(captures_editor_wand_loupe_v1(session, f64::NAN, 1.));
            assert_eq!(invalid["ok"], false);
            assert_eq!(
                take_json(captures_editor_wand_loupe_v1(ptr::null(), 1., 1.))["ok"],
                false
            );

            let resized = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"resize_canvas\",\"width\":10,\"height\":3}".as_ptr(),
            ));
            let snapshot = &resized["result"];
            assert_eq!(snapshot["can_trim"], true);
            assert_eq!(snapshot["trim_preview"]["edges"], json!(["right"]));
            assert_eq!(
                snapshot["trim_preview"]["keep"],
                json!({"x": 0., "y": 0., "width": 7., "height": 3.})
            );
            let trimmed = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"trim_canvas\"}".as_ptr(),
            ));
            assert_eq!(trimmed["result"]["can_trim"], false);
            assert_eq!(trimmed["result"]["trim_preview"], serde_json::Value::Null);
            captures_editor_free_v1(session);
        }
    }

    #[test]
    fn canvas_queries_return_drop_guides_and_curve_hints() {
        let (_data, request, _) = editor_fixture();
        // SAFETY: all inputs are retained C strings; responses/session freed once.
        unsafe {
            let session = open_editor(&request);
            let created = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"create_open_shape\",\"shape\":\"arrow\",\"start\":{\"x\":1,\"y\":1},\"end\":{\"x\":20,\"y\":1}}".as_ptr(),
            ));
            let snapshot = &created["result"];
            let line = snapshot["document"]["elements"][1]["id"]
                .as_str()
                .unwrap()
                .to_owned();
            assert_eq!(
                snapshot["curve_handles"][&line]["straighten_label"],
                "Straighten arrow"
            );
            assert_eq!(snapshot["canvas_expand"][&line]["anchor_edge"], "right");
            let document = CString::new(snapshot["document"].to_string()).unwrap();
            let guide = take_json(captures_editor_canvas_query_v1(
                document.as_ptr(),
                c"{\"operation\":\"drop_guide\",\"selected_id\":null,\"point\":{\"x\":6.9,\"y\":1.5}}".as_ptr(),
            ));
            assert_eq!(guide["result"]["placement"], "right");
            assert_eq!(guide["result"]["label"], "Place right");
            let query = CString::new(
                json!({"operation": "curve", "id": line, "point": {"x": 1., "y": 1.}, "radius": 6.})
                    .to_string(),
            )
            .unwrap();
            let hit = take_json(captures_editor_canvas_query_v1(
                document.as_ptr(),
                query.as_ptr(),
            ));
            assert_eq!(hit["result"]["handle"], json!({"kind": "start"}));
            assert_eq!(hit["result"]["hint"], "Drag to move endpoint");
            for (id, shape, y, radius, expected) in [
                (line.as_str(), "arrow", 1., 0., true),
                (line.as_str(), "arrow", 100., 6., false),
                (line.as_str(), "line", 1., 6., false),
                ("capture-background", "arrow", 1., 6., false),
                ("missing", "arrow", 1., 6., false),
            ] {
                let query = CString::new(
                    json!({"operation": "shape_body", "id": id,
                    "shape": shape, "point": {"x": 10., "y": y}, "radius": radius})
                    .to_string(),
                )
                .unwrap();
                let hit = take_json(captures_editor_canvas_query_v1(
                    document.as_ptr(),
                    query.as_ptr(),
                ));
                assert_eq!(hit, json!({"ok": true, "result": {"hit": expected}}));
            }
            let invalid_radius = take_json(captures_editor_canvas_query_v1(document.as_ptr(),
                c"{\"operation\":\"shape_body\",\"id\":\"missing\",\"shape\":\"arrow\",\"point\":{\"x\":1,\"y\":1},\"radius\":-1}".as_ptr()));
            assert_eq!(invalid_radius["ok"], false);
            let preview = CString::new(
                json!({"operation": "curve_preview", "id": line,
                       "handle": {"kind": "starter_control", "index": 1},
                       "point": {"x": 10., "y": 9.}})
                .to_string(),
            )
            .unwrap();
            let moved = take_json(captures_editor_canvas_query_v1(
                document.as_ptr(),
                preview.as_ptr(),
            ));
            assert_eq!(moved["result"]["controls"][1], json!({"x": 10., "y": 9.}));
            assert_eq!(moved["result"]["slider"], false);
            let invalid = take_json(captures_editor_canvas_query_v1(
                document.as_ptr(),
                c"{\"operation\":\"unknown\"}".as_ptr(),
            ));
            assert_eq!(invalid["ok"], false);
            captures_editor_free_v1(session);
        }
    }

    #[test]
    fn published_document_picking_is_independent_and_reports_errors() {
        let (_data, request, _) = editor_fixture();
        // SAFETY: all inputs are retained C strings; responses/session freed once.
        unsafe {
            let session = open_editor(&request);
            let before = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"snapshot\"}".as_ptr(),
            ));
            assert_eq!(
                before["result"]["selection_outlines"]["capture-background"],
                json!([
                    {"x":0.,"y":0.},{"x":7.,"y":0.},{"x":7.,"y":3.},{"x":0.,"y":3.}
                ])
            );
            let mut document = before["result"]["document"].clone();
            let locked = CString::new(document.to_string()).unwrap();
            assert_eq!(
                take_json(captures_editor_hit_test_document_v1(
                    locked.as_ptr(),
                    2.,
                    1.,
                    0.
                ))["result"]["hit"],
                json!(null)
            );
            document["elements"][0]["locked"] = json!(false);
            let input = CString::new(document.to_string()).unwrap();
            assert_eq!(
                take_json(captures_editor_request_v1(
                    session,
                    c"{\"operation\":\"snapshot\"}".as_ptr()
                )),
                before
            );
            captures_editor_free_v1(session);
            assert_eq!(
                take_json(captures_editor_hit_test_document_v1(
                    input.as_ptr(),
                    2.,
                    1.,
                    0.
                )),
                json!({"ok":true,"result":{"hit":"capture-background"}})
            );
            assert_eq!(
                take_json(captures_editor_hit_test_document_v1(
                    input.as_ptr(),
                    -1.,
                    1.,
                    0.
                )),
                json!({"ok":true,"result":{"hit":null}})
            );
            for (input, x, tolerance) in [
                (ptr::null(), 1., 0.),
                (c"{}".as_ptr(), 1., 0.),
                (input.as_ptr(), f64::NAN, 0.),
                (input.as_ptr(), 1., -1.),
            ] {
                assert_eq!(
                    take_json(captures_editor_hit_test_document_v1(
                        input, x, 1., tolerance
                    ))["ok"],
                    false
                );
            }
            document["elements"][0] = json!({"kind":"shape","id":"unsupported","x":0.,"y":0.,"endX":1.,"endY":1.,"controls":[],"shape":"future-shape","locked":false,"visible":true,"opacity":100.,"blendMode":"source-over","style":{"color":"#ffffff","fill":null,"strokeWidth":1.}});
            let unsupported = CString::new(document.to_string()).unwrap();
            assert_eq!(
                take_json(captures_editor_hit_test_document_v1(
                    unsupported.as_ptr(),
                    0.,
                    0.,
                    0.
                ))["ok"],
                false
            );
        }
    }

    #[test]
    fn drawing_geometry_is_owned_and_uses_shared_quadratics_and_arrow_outline() {
        let mut input = [
            AbiPoint { x: 2., y: 3. },
            AbiPoint { x: 10., y: 19. },
            AbiPoint { x: 26., y: 7. },
        ];
        let mut output = MaybeUninit::uninit();
        // SAFETY: all buffers are initialized/live; borrows end before their owner is freed.
        unsafe {
            let pen = captures_editor_draw_geometry_v1(
                1,
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
            );
            assert!(!pen.is_null());
            let output = output.assume_init();
            input[0].x = 99.;
            let points = std::slice::from_raw_parts(output.data, output.length);
            assert_eq!(output.stroke_width, 8.);
            assert_eq!(points.len(), 26);
            assert_ne!(points[0].x, input[0].x, "geometry owns a copy of its input");
            assert_eq!((points[0].x, points[0].y), (2., 3.));
            // Quadratic at t=.5, control (10,19), midpoint endpoint (18,13).
            assert_eq!((points[12].x, points[12].y), (10., 13.5));
            assert_eq!((points[25].x, points[25].y), (26., 7.));
            captures_editor_draw_geometry_free_v1(pen);

            let endpoints = [AbiPoint { x: 5., y: 9. }, AbiPoint { x: 85., y: 9. }];
            let mut output = MaybeUninit::uninit();
            let arrow =
                captures_editor_draw_geometry_v1(0, endpoints.as_ptr(), 2, output.as_mut_ptr());
            assert!(!arrow.is_null());
            let output = output.assume_init();
            let points = std::slice::from_raw_parts(output.data, output.length);
            assert!(
                points.len() > 6,
                "tapered outline includes the rounded tail, not a triangle"
            );
            assert!(points.iter().any(|point| point.x == 85. && point.y == 9.));
            assert!(points.iter().any(|point| point.y > 9.));
            assert!(points.iter().any(|point| point.y < 9.));
            captures_editor_draw_geometry_free_v1(arrow);
        }
    }

    #[test]
    fn explicit_drawing_width_changes_arrow_geometry_and_rejects_invalid_widths() {
        let endpoints = [AbiPoint { x: 5., y: 9. }, AbiPoint { x: 205., y: 9. }];
        let mut heights = Vec::new();
        // SAFETY: buffers remain live, and every successful owner is freed after reading.
        unsafe {
            for width in [8., 13.] {
                let mut output = MaybeUninit::uninit();
                let owner = captures_editor_draw_geometry_v2(
                    0,
                    endpoints.as_ptr(),
                    2,
                    width,
                    output.as_mut_ptr(),
                );
                assert!(!owner.is_null());
                let output = output.assume_init();
                assert_eq!(output.stroke_width, width);
                let points = std::slice::from_raw_parts(output.data, output.length);
                heights.push(points.iter().map(|p| (p.y - 9.).abs()).fold(0., f64::max));
                assert!(points.iter().any(|p| p.x == 205. && p.y == 9.));
                captures_editor_draw_geometry_free_v1(owner);
            }
            assert!(
                heights[1] > heights[0] + 1.,
                "the configured width must reach the arrow outline, not just its descriptor"
            );
            for width in [0., -1., f64::NAN, f64::INFINITY, f64::MAX] {
                let mut output = DrawPoints {
                    data: ptr::null(),
                    length: 123,
                    stroke_width: 456.,
                };
                assert!(
                    captures_editor_draw_geometry_v2(0, endpoints.as_ptr(), 2, width, &mut output)
                        .is_null()
                );
                assert!(output.data.is_null());
                assert_eq!((output.length, output.stroke_width), (123, 456.));
            }
        }
    }

    #[test]
    fn polygon_geometry_normalizes_reverse_endpoints_and_keeps_star_concavity() {
        let input = [AbiPoint { x: 90., y: 70. }, AbiPoint { x: 10., y: 20. }];
        // SAFETY: initialized input and writable output live through each call;
        // each immutable borrow ends before its owner is freed.
        unsafe {
            for (kind, count) in [(2, 3), (3, 4), (4, 10)] {
                let mut output = MaybeUninit::uninit();
                let handle =
                    captures_editor_draw_geometry_v1(kind, input.as_ptr(), 2, output.as_mut_ptr());
                assert!(!handle.is_null());
                let output = output.assume_init();
                let points = std::slice::from_raw_parts(output.data, output.length);
                assert_eq!(points.len(), count);
                assert!((points[0].x - 50.).abs() < 0.00001);
                assert_eq!(points[0].y, 20.);
                if kind == 2 {
                    assert_eq!((points[1].x, points[1].y), (90., 70.));
                    assert_eq!((points[2].x, points[2].y), (10., 70.));
                } else if kind == 3 {
                    assert_eq!((points[1].x, points[1].y), (90., 45.));
                    assert_eq!((points[3].x, points[3].y), (10., 45.));
                } else {
                    for (index, point) in points.iter().enumerate() {
                        let radius = ((point.x - 50.) / 40.).hypot((point.y - 45.) / 25.);
                        assert!((radius - if index % 2 == 0 { 1. } else { 0.39 }).abs() < 0.00001);
                    }
                }
                captures_editor_draw_geometry_free_v1(handle);
            }
        }
    }

    #[test]
    fn drawing_geometry_rejects_invalid_inputs_and_retains_dots_and_minimum_arrows() {
        let input = [AbiPoint { x: 7., y: 11. }, AbiPoint { x: 8.49, y: 11. }];
        let mut output = DrawPoints {
            data: ptr::null(),
            length: 123,
            stroke_width: -1.,
        };
        // SAFETY: invalid metadata is rejected before dereference; all other buffers are live.
        unsafe {
            for (kind, points, count) in [
                (5, input.as_ptr(), 2),
                (2, input.as_ptr(), 1),
                (3, input.as_ptr(), 1),
                (4, input.as_ptr(), 1),
                (0, input.as_ptr(), 1),
                (1, ptr::null(), 1),
                (1, input.as_ptr(), 0),
                (1, input.as_ptr(), usize::MAX),
            ] {
                assert!(
                    captures_editor_draw_geometry_v1(kind, points, count, &mut output).is_null()
                );
                assert_eq!(output.length, 123);
                assert_eq!(output.stroke_width, -1.);
                assert!(output.data.is_null());
            }
            assert!(
                captures_editor_draw_geometry_v1(1, input.as_ptr(), 1, ptr::null_mut()).is_null()
            );
            let invalid = [AbiPoint {
                x: f64::INFINITY,
                y: 0.,
            }];
            assert!(
                captures_editor_draw_geometry_v1(1, invalid.as_ptr(), 1, &mut output).is_null()
            );
            assert_eq!(output.length, 123);
            let dot = captures_editor_draw_geometry_v1(1, input.as_ptr(), 1, &mut output);
            assert!(!dot.is_null());
            assert_eq!(output.length, 1);
            assert_eq!(((*output.data).x, (*output.data).y), (7., 11.));
            captures_editor_draw_geometry_free_v1(dot);
            for (length, empty) in [(1.49, true), (1.5, false)] {
                let endpoints = [
                    input[0],
                    AbiPoint {
                        x: 7. + length,
                        y: 11.,
                    },
                ];
                let arrow = captures_editor_draw_geometry_v1(0, endpoints.as_ptr(), 2, &mut output);
                assert!(!arrow.is_null());
                assert_eq!(output.length == 0, empty);
                captures_editor_draw_geometry_free_v1(arrow);
            }
            captures_editor_draw_geometry_free_v1(ptr::null_mut());
        }
    }

    unsafe fn take_json(value: *mut c_char) -> serde_json::Value {
        // SAFETY: tests pass only live Rust-owned response strings.
        let json = serde_json::from_slice(unsafe { CStr::from_ptr(value) }.to_bytes()).unwrap();
        unsafe { crate::captures_settings_free_v1(value) };
        json
    }

    fn editor_fixture() -> (tempfile::TempDir, CString, RgbaImage) {
        let data = tempfile::tempdir().unwrap();
        let original = RgbaImage::from_fn(7, 3, |x, y| {
            image::Rgba([19 + x as u8 * 29, 31 + y as u8 * 67, 83, 255])
        });
        let capture = captures_app::persist_screenshot(
            &data.path().join("history"),
            &original,
            captures_capture::CaptureMode::Region,
        )
        .unwrap();
        let request = CString::new(
            json!({
                "history_root":data.path().join("history"),
                "drafts_root":data.path().join("drafts"),
                "artifact_id":capture.entry.id,
            })
            .to_string(),
        )
        .unwrap();
        (data, request, original)
    }

    unsafe fn open_editor(request: &CString) -> *mut EditorSession {
        let mut output = ptr::null_mut();
        // SAFETY: request and output remain readable/writable for the call.
        let session = unsafe { captures_editor_open_v1(request.as_ptr(), &mut output) };
        assert!(!session.is_null());
        assert_eq!(unsafe { take_json(output) }["ok"], true);
        session
    }

    #[test]
    fn measured_text_picking_dragging_and_preview_geometry_use_the_session_frame() {
        let (_data, request, _) = editor_fixture();
        // SAFETY: all JSON strings and owners remain live; each returned allocation is freed once.
        unsafe {
            let session = open_editor(&request);
            (&mut *session)
                .execute(Request::ResizeCanvas {
                    width: 640.,
                    height: 480.,
                })
                .unwrap();
            (&mut *session)
                .execute(
                    serde_json::from_value(json!({
                        "operation": "create_text", "point": {"x": 80., "y": 80.},
                        "text": "WWW iii WWW iii WWW iii", "fontSize": 32.,
                        "fontFamily": "sans", "color": "#111111", "dropShadow": false,
                    }))
                    .unwrap(),
                )
                .unwrap();
            let id = (&*session)
                .snapshot()
                .document
                .elements
                .last()
                .unwrap()
                .base()
                .id
                .clone();
            let id_c = CString::new(id.clone()).unwrap();
            (&mut *session).execute(serde_json::from_value(json!({
                "operation": "layer", "id": id, "edit": {"action": "resize", "handle": "e",
                    "current": {"x": 210., "y": 100.}, "display_scale": 1., "lock_aspect": false}
            })).unwrap()).unwrap();
            for edit in [
                json!({"action": "drag_move", "delta_x": 23., "delta_y": 31., "display_scale": 1.}),
                json!({"action": "resize", "handle": "se", "current": {"x": 310., "y": 390.},
                    "display_scale": 1., "lock_aspect": false}),
                json!({"action": "rotate", "radians": 0.6}),
            ] {
                let before = json!((&*session).snapshot());
                let document = CString::new(before["document"].to_string()).unwrap();
                let bounds = CString::new(before["text_bounds"].to_string()).unwrap();
                let outline: [Point; 4] =
                    serde_json::from_value(before["selection_outlines"][&id].clone()).unwrap();
                let center = Point {
                    x: (outline[0].x + outline[2].x) / 2.,
                    y: (outline[0].y + outline[2].y) / 2.,
                };
                let hit = take_json(captures_editor_hit_test_document_v2(
                    document.as_ptr(),
                    bounds.as_ptr(),
                    center.x,
                    center.y,
                    0.,
                ));
                assert_eq!(hit["result"]["hit"], id);
                let missing = take_json(captures_editor_hit_test_document_v2(
                    document.as_ptr(),
                    c"{}".as_ptr(),
                    center.x,
                    center.y,
                    0.,
                ));
                assert_eq!(
                    missing["ok"], false,
                    "no fontless fallback for missing measured text"
                );
                let mut resize = ptr::null_mut();
                let grip = take_json(captures_editor_resize_begin_v2(
                    document.as_ptr(),
                    bounds.as_ptr(),
                    id_c.as_ptr(),
                    AbiPoint {
                        x: outline[2].x,
                        y: outline[2].y,
                    },
                    1.,
                    &mut resize,
                ));
                assert_eq!(grip["result"]["handle"], 4);
                captures_editor_resize_free_v1(resize);
                let request =
                    CString::new(json!({"operation": "layer", "id": id, "edit": edit}).to_string())
                        .unwrap();
                let mut output = ptr::null_mut();
                let frame =
                    captures_editor_preview_drawing_v1(session, request.as_ptr(), &mut output);
                let result = take_json(output);
                assert_eq!(result["ok"], true, "{result}");
                assert!(!frame.is_null());
                assert_eq!(
                    json!((&*session).snapshot()),
                    before,
                    "preview is ephemeral"
                );
                if edit["action"] == "drag_move" {
                    let mut drag = ptr::null_mut();
                    assert_eq!(
                        take_json(captures_editor_move_begin_v2(
                            document.as_ptr(),
                            bounds.as_ptr(),
                            id_c.as_ptr(),
                            1.,
                            &mut drag
                        ))["ok"],
                        true
                    );
                    let mut geometry = MaybeUninit::uninit();
                    assert!(captures_editor_move_preview_v2(
                        drag,
                        bounds.as_ptr(),
                        AbiPoint { x: 23., y: 31. },
                        geometry.as_mut_ptr()
                    ));
                    let geometry = geometry.assume_init();
                    for (actual, expected) in geometry.outline.iter().zip(
                        result["result"]["selection_outlines"][&id]
                            .as_array()
                            .unwrap(),
                    ) {
                        assert_eq!(actual.x, expected["x"].as_f64().unwrap());
                        assert_eq!(actual.y, expected["y"].as_f64().unwrap());
                    }
                    captures_editor_move_free_v1(drag);
                }
                let committed = take_json(captures_editor_request_v1(session, request.as_ptr()));
                assert_eq!(committed["ok"], true, "{committed}");
                assert_eq!(
                    result["result"]["selection_outlines"],
                    committed["result"]["selection_outlines"]
                );
                assert_eq!(
                    result["result"]["text_bounds"],
                    committed["result"]["text_bounds"]
                );
                assert_eq!(*(*frame), *(&*session).pixels());
                assert!(committed["result"]["document"].get("text_bounds").is_none());
                captures_editor_frame_free_v1(frame);
            }
            captures_editor_free_v1(session);
        }
    }

    #[test]
    fn drawing_preview_owns_pixels_and_errors_without_mutating_session() {
        let (data, request, original) = editor_fixture();
        // SAFETY: live serialized session and retained C strings; all returned
        // owners are freed exactly once, after reading their borrowed pixels.
        unsafe {
            let session = open_editor(&request);
            let before = (&*session).snapshot();
            let drawing = c"{\"operation\":\"create_open_shape\",\"shape\":\"line\",\"start\":{\"x\":1,\"y\":1},\"end\":{\"x\":6,\"y\":1},\"style\":{\"color\":\"#123456\",\"strokeWidth\":2,\"dropShadow\":false}}";
            assert!(
                captures_editor_preview_drawing_v1(session, drawing.as_ptr(), ptr::null_mut())
                    .is_null()
            );
            let mut output = ptr::null_mut();
            for invalid in [
                ptr::null(),
                c"{broken".as_ptr(),
                c"{\"operation\":\"undo\"}".as_ptr(),
            ] {
                assert!(
                    captures_editor_preview_drawing_v1(session, invalid, &mut output).is_null()
                );
                assert_eq!(take_json(output)["ok"], false);
            }
            assert!(
                captures_editor_preview_drawing_v1(ptr::null_mut(), drawing.as_ptr(), &mut output)
                    .is_null()
            );
            assert_eq!(take_json(output)["ok"], false);
            let frame = captures_editor_preview_drawing_v1(session, drawing.as_ptr(), &mut output);
            assert!(!frame.is_null());
            assert_eq!(take_json(output)["ok"], true);
            let brush = c"{\"operation\":\"paint_image_background\",\"points\":[{\"x\":2.5,\"y\":1.5}],\"size\":2,\"softness\":0,\"mode\":\"erase\"}";
            let brush_frame =
                captures_editor_preview_drawing_v1(session, brush.as_ptr(), &mut output);
            assert!(!brush_frame.is_null());
            assert_eq!(take_json(output)["ok"], true);
            assert_eq!(
                serde_json::to_value((&*session).snapshot()).unwrap(),
                serde_json::to_value(before).unwrap()
            );
            assert_eq!(*(&*session).pixels(), original);
            assert!(!data.path().join("drafts").exists());
            captures_editor_free_v1(session);
            let mut pixels = MaybeUninit::uninit();
            assert!(captures_editor_frame_pixels_v1(frame, pixels.as_mut_ptr()));
            let pixels = pixels.assume_init();
            assert_eq!((pixels.width, pixels.height), (7, 3));
            let bytes = std::slice::from_raw_parts(pixels.data, pixels.length);
            assert_eq!(&bytes[(7 + 3) * 4..(7 + 4) * 4], &[18, 52, 86, 255]);
            captures_editor_frame_free_v1(frame);
            let mut pixels = MaybeUninit::uninit();
            assert!(captures_editor_frame_pixels_v1(
                brush_frame,
                pixels.as_mut_ptr()
            ));
            let pixels = pixels.assume_init();
            let bytes = std::slice::from_raw_parts(pixels.data, pixels.length);
            assert_eq!(&bytes[(7 + 2) * 4..(7 + 3) * 4], &[0; 4]);
            captures_editor_frame_free_v1(brush_frame);
        }
    }

    unsafe fn import_response(
        session: *mut EditorSession,
        pixels: *const RegionPixels,
        request: *const c_char,
    ) -> serde_json::Value {
        // SAFETY: each caller documents live handle/input storage or intentional nulls.
        unsafe { take_json(captures_editor_import_image_v1(session, pixels, request)) }
    }

    #[test]
    fn combine_request_uses_shared_snapshot_capabilities_and_dispatch() {
        let (_data, open_request, _) = editor_fixture();
        unsafe {
            let session = open_editor(&open_request);
            let snapshot = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"snapshot\"}".as_ptr(),
            ));
            let id = snapshot["result"]["document"]["elements"][0]["id"]
                .as_str()
                .unwrap();
            let unlock = CString::new(
                json!({"operation":"layer","id":id,"edit":{"action":"lock","locked":false}})
                    .to_string(),
            )
            .unwrap();
            assert_eq!(
                take_json(captures_editor_request_v1(session, unlock.as_ptr()))["ok"],
                true
            );
            let duplicate = CString::new(
                json!({
                    "operation":"layer","id":id,
                    "edit":{"action":"duplicate","new_id":"copy"}
                })
                .to_string(),
            )
            .unwrap();
            let duplicated = take_json(captures_editor_request_v1(session, duplicate.as_ptr()));
            assert_eq!(duplicated["result"]["merge_down_ids"], json!(["copy"]));
            assert_eq!(duplicated["result"]["can_merge_visible"], true);
            assert_eq!(duplicated["result"]["can_flatten"], true);
            let merged = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"merge_down\",\"id\":\"copy\",\"new_id\":\"merged\"}".as_ptr(),
            ));
            assert_eq!(merged["ok"], true);
            assert_eq!(merged["result"]["document"]["elements"][0]["id"], "merged");
            assert_eq!(merged["result"]["can_undo"], true);
            captures_editor_free_v1(session);
        }
    }

    #[test]
    fn import_copies_padded_pixels_and_round_trips_undo_redo_and_draft() {
        let (data, open_request, original) = editor_fixture();
        let imported = RgbaImage::from_raw(
            3,
            2,
            vec![
                201, 17, 91, 255, 33, 149, 207, 255, 117, 61, 5, 255, 8, 222, 47, 255, 173, 99,
                211, 255, 64, 13, 159, 255,
            ],
        )
        .unwrap();
        let mut caller = [MaybeUninit::<u8>::uninit(); 32];
        for (output, input) in caller[..12].iter_mut().zip(&imported.as_raw()[..12]) {
            output.write(*input);
        }
        for (output, input) in caller[16..28].iter_mut().zip(&imported.as_raw()[12..]) {
            output.write(*input);
        }
        let pixels = RegionPixels {
            data: caller.as_ptr().cast(),
            length: caller.len(),
            width: 3,
            height: 2,
            bytes_per_row: 16,
        };

        // SAFETY: all C inputs and handles remain live and serialized; owned JSON is freed.
        unsafe {
            let session = open_editor(&open_request);
            let initial = (&*session).pixels();
            assert_eq!(initial.as_ref(), &original);
            let response = import_response(
                session,
                &pixels,
                c"{\"name\":\"asymmetric.png\",\"selected_id\":\"capture-background\"}".as_ptr(),
            );
            assert_eq!(response["ok"], true);
            let layer_id = response["result"]["layer_id"].as_str().unwrap().to_owned();
            assert!(!layer_id.is_empty());
            assert_eq!(response["result"]["snapshot"]["document"]["width"], 7.);
            assert_eq!(response["result"]["snapshot"]["document"]["height"], 5.);
            assert_eq!(
                response["result"]["snapshot"]["document"]["elements"][1]["id"],
                layer_id
            );
            let imported_frame = (&*session).pixels();
            for y in 0..2 {
                for x in 0..3 {
                    assert_eq!(
                        imported_frame.get_pixel(x + 2, y + 3),
                        imported.get_pixel(x, y)
                    );
                }
            }

            caller.fill(MaybeUninit::new(0));
            assert_eq!((&*session).pixels(), imported_frame);
            let undo = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"undo\"}".as_ptr(),
            ));
            assert_eq!(undo["ok"], true);
            assert_eq!((&*session).pixels().as_ref(), &original);
            assert_eq!(undo["result"]["can_redo"], true);
            let redo = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"redo\"}".as_ptr(),
            ));
            assert_eq!(redo["result"]["document"]["elements"][1]["id"], layer_id);
            assert_eq!((&*session).pixels(), imported_frame);
            let saved = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"save_draft\",\"updated_at_ms\":91}".as_ptr(),
            ));
            assert_eq!(saved["ok"], true);
            captures_editor_free_v1(session);

            let reopened = open_editor(&open_request);
            let snapshot = take_json(captures_editor_request_v1(
                reopened,
                c"{\"operation\":\"snapshot\"}".as_ptr(),
            ));
            assert_eq!(
                snapshot["result"]["document"]["elements"][1]["id"],
                layer_id
            );
            assert_eq!(snapshot["result"]["has_draft"], true);
            assert_eq!((&*reopened).pixels(), imported_frame);
            captures_editor_free_v1(reopened);
        }
        assert!(data.path().join("drafts").exists());
    }

    #[test]
    fn batch_import_copies_all_buffers_and_preserves_history_on_late_failure() {
        let (_data, open_request, original) = editor_fixture();
        let mut first = [17, 91, 203, 255, 39, 119, 7, 255, 81, 23, 169, 255];
        let mut second = [53, 127, 19, 255, 0, 0, 0, 0, 81, 93, 211, 255];
        let images = [
            RegionPixels {
                data: first.as_ptr(),
                length: first.len(),
                width: 3,
                height: 1,
                bytes_per_row: 12,
            },
            RegionPixels {
                data: second.as_ptr(),
                length: second.len(),
                width: 1,
                height: 2,
                bytes_per_row: 8,
            },
        ];
        let request =
            c"{\"names\":[\"first.png\",\"second.png\"],\"selected_id\":\"capture-background\"}";
        // SAFETY: descriptors and buffers remain live through each serialized call.
        // Invalid layouts are rejected before reading their declared pixels.
        unsafe {
            let session = open_editor(&open_request);
            let imported = take_json(captures_editor_import_images_v1(
                session,
                images.as_ptr(),
                2,
                request.as_ptr(),
            ));
            assert_eq!(imported["ok"], true, "{imported}");
            let snapshot = imported["result"]["snapshot"].clone();
            assert_eq!(
                snapshot["document"]["elements"].as_array().unwrap().len(),
                3
            );
            assert_eq!(snapshot["document"]["height"], 6.);
            assert_eq!(
                imported["result"]["layer_id"],
                snapshot["document"]["elements"][2]["id"]
            );
            let frame = (&*session).pixels();
            assert_eq!(frame.get_pixel(2, 3).0, [17, 91, 203, 255]);
            assert_eq!(frame.get_pixel(3, 4).0, [53, 127, 19, 255]);
            assert_eq!(frame.get_pixel(3, 5).0, [81, 93, 211, 255]);
            first.fill(0);
            second.fill(0);
            let undo = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"undo\"}".as_ptr(),
            ));
            assert_eq!(
                undo["result"]["document"]["elements"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!((&*session).pixels().as_ref(), &original);
            assert_eq!(undo["result"]["can_redo"], true);
            let mut invalid = images;
            invalid[1].length = 3;
            let failed = take_json(captures_editor_import_images_v1(
                session,
                invalid.as_ptr(),
                2,
                request.as_ptr(),
            ));
            assert_eq!(failed["ok"], false);
            assert!(failed["error"].as_str().unwrap().contains("too short"));
            let mismatch = take_json(captures_editor_import_images_v1(
                session,
                images.as_ptr(),
                1,
                request.as_ptr(),
            ));
            assert_eq!(mismatch["ok"], false);
            // Individually valid dimensions exceed the aggregate budget by
            // one pixel. Reject the batch before reading any caller buffer.
            let mut oversized = images;
            oversized[0] = RegionPixels {
                data: std::ptr::null(),
                length: 0,
                width: 10_000,
                height: 10_000,
                bytes_per_row: 40_000,
            };
            oversized[1].height = 1;
            let over_budget = take_json(captures_editor_import_images_v1(
                session,
                oversized.as_ptr(),
                2,
                request.as_ptr(),
            ));
            assert_eq!(over_budget["ok"], false);
            assert!(
                over_budget["error"]
                    .as_str()
                    .unwrap()
                    .contains("total decoded-pixel limit")
            );
            let after = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"snapshot\"}".as_ptr(),
            ));
            assert_eq!(after["result"], undo["result"]);
            let redo = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"redo\"}".as_ptr(),
            ));
            assert_eq!(redo["result"]["document"], snapshot["document"]);
            assert_eq!(
                (&*session).pixels(),
                frame,
                "Redo uses owned copies, not caller buffers"
            );
            captures_editor_free_v1(session);
        }
    }

    #[test]
    fn malformed_imports_preserve_frame_document_redo_assets_and_files() {
        let (data, open_request, _) = editor_fixture();
        let bytes = [17, 91, 203, 255];
        let valid = RegionPixels {
            data: bytes.as_ptr(),
            length: bytes.len(),
            width: 1,
            height: 1,
            bytes_per_row: 4,
        };
        let request = c"{\"name\":\"one.png\"}";

        // SAFETY: valid buffers remain live; fake pointers are paired only with
        // metadata that must be rejected before any pixel read.
        unsafe {
            let session = open_editor(&open_request);
            assert_eq!(
                import_response(session, &valid, request.as_ptr())["ok"],
                true
            );
            assert_eq!(
                take_json(captures_editor_request_v1(
                    session,
                    c"{\"operation\":\"undo\"}".as_ptr()
                ))["result"]["can_redo"],
                true
            );
            let before = json!((&*session).snapshot());
            let frame = (&*session).pixels();
            let dangling = ptr::NonNull::<u8>::dangling().as_ptr();
            let invalid = [
                RegionPixels {
                    data: ptr::null(),
                    ..valid
                },
                RegionPixels { width: 0, ..valid },
                RegionPixels { length: 3, ..valid },
                RegionPixels {
                    bytes_per_row: 3,
                    ..valid
                },
                RegionPixels {
                    data: dangling,
                    length: usize::MAX,
                    width: 1,
                    height: 2,
                    bytes_per_row: usize::MAX,
                },
                RegionPixels {
                    data: dangling,
                    length: usize::MAX,
                    width: MAX_RENDER_DIMENSION + 1,
                    height: 1,
                    bytes_per_row: 0,
                },
            ];
            assert_eq!(
                import_response(session, ptr::null(), request.as_ptr())["ok"],
                false
            );
            for pixels in &invalid {
                assert_eq!(
                    import_response(session, pixels, request.as_ptr())["ok"],
                    false
                );
            }
            for metadata in [
                ptr::null(),
                c"{bad".as_ptr(),
                c"{\"name\":\"one.png\",\"src\":\"file:///tmp/not-owned\"}".as_ptr(),
                c"{\"name\":\"one.png\",\"pixels\":[1,2,3,4]}".as_ptr(),
            ] {
                assert_eq!(import_response(session, &valid, metadata)["ok"], false);
            }
            assert_eq!(
                import_response(ptr::null_mut(), &valid, request.as_ptr())["ok"],
                false
            );
            assert_eq!(json!((&*session).snapshot()), before);
            assert!((&*session).snapshot().can_redo);
            assert!(Arc::ptr_eq(&frame, &(&*session).pixels()));
            assert!(!data.path().join("drafts").exists());
            assert_eq!(
                take_json(captures_editor_request_v1(
                    session,
                    c"{\"operation\":\"redo\"}".as_ptr()
                ))["ok"],
                true
            );
            assert_eq!((&*session).pixels().get_pixel(3, 3).0, bytes);
            captures_editor_free_v1(session);
        }
    }

    #[test]
    fn save_new_reports_publication_collision_and_partial_success_without_changing_session() {
        let data = tempfile::tempdir().unwrap();
        let root = data.path().join("history");
        let mut capture = captures_app::persist_screenshot(
            &root,
            &RgbaImage::from_fn(7, 3, |x, y| {
                image::Rgba([x as u8 * 31, y as u8 * 71, 9, 255])
            }),
            captures_capture::CaptureMode::Window,
        )
        .unwrap();
        let original_export = data.path().join("original.png");
        std::fs::copy(&capture.image_path, &original_export).unwrap();
        capture.entry.saved_path = Some(original_export.to_string_lossy().into_owned());
        captures_history::update_metadata(&root, &capture.entry).unwrap();
        let mut session = EditorSession::open(OpenRequest {
            history_root: root.clone(),
            drafts_root: data.path().join("drafts"),
            artifact_id: capture.entry.id,
            source_artifact_id: None,
        })
        .unwrap();
        session
            .execute(Request::Crop {
                rect: captures_app::editor::Rect {
                    x: 2.,
                    y: 1.,
                    width: 4.,
                    height: 2.,
                },
            })
            .unwrap();
        let before = json!(session.snapshot());
        let pixels = session.pixels();
        let destination = data.path().join("copy.png");
        let mut request = json!({"history_root":root,"destination":destination,"mode":"window","options":{"format":"png","quality":"preserve","quality_value":80,"png":{}}});
        let input = CString::new(request.to_string()).unwrap();
        // SAFETY: stack session and C strings remain live and serialized; every owned response is freed.
        unsafe {
            assert_eq!(
                take_json(captures_editor_save_new_v1(ptr::null(), input.as_ptr()))["ok"],
                false
            );
            assert_eq!(
                take_json(captures_editor_save_new_v1(&session, ptr::null()))["ok"],
                false
            );
            assert_eq!(
                take_json(captures_editor_save_new_v1(&session, c"{}".as_ptr()))["ok"],
                false
            );
            assert!(!destination.exists());
            let saved = take_json(captures_editor_save_new_v1(&session, input.as_ptr()));
            assert_eq!(saved["ok"], true);
            assert_eq!(saved["result"]["status"], "saved");
            assert_eq!(saved["result"]["path"], json!(destination));
            assert_eq!(saved["result"]["artifact"]["entry"]["mode"], "window");
            let bytes = std::fs::read(&destination).unwrap();
            let decoded = image::load_from_memory(&bytes).unwrap().into_rgba8();
            assert_eq!(decoded.dimensions(), (4, 2));
            assert_eq!(decoded.get_pixel(0, 0).0, [62, 71, 9, 255]);
            assert_eq!(
                take_json(captures_editor_save_new_v1(&session, input.as_ptr()))["ok"],
                false
            );
            assert_eq!(std::fs::read(&destination).unwrap(), bytes);

            let blocked = data.path().join("blocked-history");
            std::fs::write(&blocked, b"blocked").unwrap();
            request["history_root"] = json!(blocked);
            request["destination"] = json!(data.path().join("recovered.png"));
            let input = CString::new(request.to_string()).unwrap();
            let saved = take_json(captures_editor_save_new_v1(&session, input.as_ptr()));
            assert_eq!(saved["ok"], true);
            assert_eq!(saved["result"]["status"], "saved_without_history");
            assert!(!saved["result"]["warning"].as_str().unwrap().is_empty());
            assert_eq!(
                std::fs::read(data.path().join("recovered.png")).unwrap(),
                bytes
            );
        }
        assert_eq!(json!(session.snapshot()), before);
        assert!(Arc::ptr_eq(&pixels, &session.pixels()));
        assert!(!data.path().join("drafts").exists());

        let overwrite = json!({
            "destination": original_export,
            "options":{"format":"png","quality":"preserve","quality_value":80,"png":{}}
        });
        let input = CString::new(overwrite.to_string()).unwrap();
        let wrong = CString::new(
            json!({
                "destination": data.path().join("wrong.png"),
                "options":{"format":"png","quality":"preserve","quality_value":80,"png":{}}
            })
            .to_string(),
        )
        .unwrap();
        // SAFETY: session and strings remain live and calls are serialized.
        unsafe {
            assert_eq!(
                take_json(captures_editor_save_original_v1(
                    ptr::null(),
                    input.as_ptr()
                ))["ok"],
                false
            );
            assert_eq!(
                take_json(captures_editor_save_original_v1(&session, ptr::null()))["ok"],
                false
            );
            assert_eq!(
                take_json(captures_editor_save_original_v1(&session, c"{}".as_ptr()))["ok"],
                false
            );
            assert_eq!(
                take_json(captures_editor_save_original_v1(&session, wrong.as_ptr()))["ok"],
                false
            );
            let saved = take_json(captures_editor_save_original_v1(&session, input.as_ptr()));
            assert_eq!(saved["ok"], true);
            assert_eq!(saved["result"]["status"], "saved");
        }
        assert_eq!(json!(session.snapshot()), before);
        assert!(Arc::ptr_eq(&pixels, &session.pixels()));
        assert!(!data.path().join("drafts").exists());
    }

    #[test]
    fn decode_import_abi_owns_pixels_after_source_removal_and_returns_errors() {
        let data = tempfile::tempdir().unwrap();
        let file = data.path().join("vector é.SVG");
        std::fs::write(
            &file,
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="3">
            <rect x="1" y="0" width="1" height="1" fill="#0b49d3"/>
        </svg>"##,
        )
        .unwrap();
        let path = CString::new(file.to_str().unwrap()).unwrap();
        // SAFETY: readable retained path, separate writable outputs; each
        // returned JSON/frame is freed once after all pixel borrows end.
        unsafe {
            assert!(captures_editor_decode_image_v1(path.as_ptr(), ptr::null_mut()).is_null());
            let mut response = ptr::null_mut();
            let frame = captures_editor_decode_image_v1(path.as_ptr(), &mut response);
            assert_eq!(take_json(response)["ok"], true);
            assert!(!frame.is_null());
            std::fs::remove_file(&file).unwrap();
            let mut pixels = MaybeUninit::uninit();
            assert!(captures_editor_frame_pixels_v1(frame, pixels.as_mut_ptr()));
            let pixels = pixels.assume_init();
            assert_eq!(
                (
                    pixels.width,
                    pixels.height,
                    pixels.bytes_per_row,
                    pixels.length
                ),
                (2, 3, 8, 24)
            );
            assert_eq!(
                std::slice::from_raw_parts(pixels.data, pixels.length),
                [
                    0, 0, 0, 0, 11, 73, 211, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
                ]
            );
            captures_editor_frame_free_v1(frame);
            for invalid in [ptr::null(), path.as_ptr()] {
                assert!(captures_editor_decode_image_v1(invalid, &mut response).is_null());
                assert_eq!(take_json(response)["ok"], false);
            }
            std::fs::write(&file, "<svg broken").unwrap();
            assert!(captures_editor_decode_image_v1(path.as_ptr(), &mut response).is_null());
            assert_eq!(
                take_json(response)["error"],
                "vector é.SVG could not be loaded."
            );
            captures_editor_frame_free_v1(ptr::null_mut());
        }
    }

    #[test]
    fn frames_survive_edit_and_close_and_failed_requests_preserve_state() {
        let data = tempfile::tempdir().unwrap();
        let original = RgbaImage::from_fn(3, 2, |x, y| {
            image::Rgba([x as u8 * 40, y as u8 * 80, 9, 255])
        });
        let capture = captures_app::persist_screenshot(
            &data.path().join("history"),
            &original,
            captures_capture::CaptureMode::Region,
        )
        .unwrap();
        let request = CString::new(
            json!({
                "history_root":data.path().join("history"),
                "drafts_root":data.path().join("drafts"),
                "artifact_id":capture.entry.id,
            })
            .to_string(),
        )
        .unwrap();
        // SAFETY: test retains all input, handle, frame and response ownership.
        unsafe {
            let mut output = ptr::null_mut();
            let session = captures_editor_open_v1(request.as_ptr(), &mut output);
            assert!(!session.is_null());
            let opened = take_json(output);
            assert_eq!(opened["ok"], true);
            let copy = CString::new(
                json!({
                    "operation": "copy_layer",
                    "id": opened["result"]["document"]["elements"][0]["id"],
                })
                .to_string(),
            )
            .unwrap();
            assert_eq!(
                take_json(captures_editor_request_v1(session, copy.as_ptr()))["ok"],
                true
            );
            let clipboard = captures_editor_layer_clipboard_v1(session);
            assert!(!clipboard.is_null());
            let old = captures_editor_frame_v1(session);
            let request =
                c"{\"operation\":\"crop\",\"rect\":{\"x\":1,\"y\":0,\"width\":2,\"height\":1}}";
            assert_eq!(
                take_json(captures_editor_request_v1(session, request.as_ptr()))["result"]["document"]
                    ["width"],
                2.
            );
            assert_eq!(
                take_json(captures_editor_request_v1(session, c"{bad".as_ptr()))["ok"],
                false
            );
            let current = captures_editor_frame_v1(session);
            let options =
                c"{\"format\":\"png\",\"quality\":\"preserve\",\"quality_value\":100,\"png\":{}}";
            let exported = captures_editor_encode_v1(session, options.as_ptr(), &mut output);
            assert!(!exported.is_null());
            let encoded_response = take_json(output);
            assert_eq!(encoded_response["ok"], true);
            assert_eq!(encoded_response["result"].as_object().unwrap().len(), 1);
            let before = take_json(captures_editor_request_v1(
                session,
                c"{\"operation\":\"snapshot\"}".as_ptr(),
            ));
            for invalid in [
                c"{bad",
                c"{\"format\":\"gif\",\"quality\":\"preserve\",\"quality_value\":100,\"png\":{}}",
                c"{\"format\":\"png\",\"quality\":\"unknown\",\"quality_value\":100,\"png\":{}}",
                c"{\"format\":\"png\",\"quality\":\"preserve\",\"quality_value\":256,\"png\":{}}",
                c"{\"format\":\"png\",\"quality\":\"maximum\",\"quality_value\":100,\"max_size_bytes\":0,\"png\":{}}",
            ] {
                assert!(captures_editor_encode_v1(session, invalid.as_ptr(), &mut output).is_null());
                assert_eq!(take_json(output)["ok"], false);
                assert_eq!(take_json(captures_editor_request_v1(session, c"{\"operation\":\"snapshot\"}".as_ptr())), before);
            }
            let pasted = take_json(captures_editor_paste_layer_v1(
                session,
                clipboard,
                c"{\"new_id\":\"retained\"}".as_ptr(),
            ));
            assert_eq!(pasted["ok"], true);
            assert_eq!(
                pasted["result"]["document"]["elements"][1]["id"],
                "retained"
            );
            assert_eq!(pasted["result"]["document"]["elements"][1]["x"], 24.);
            assert_eq!(
                take_json(captures_editor_request_v1(
                    session,
                    c"{\"operation\":\"undo\"}".as_ptr(),
                ))["result"]["document"],
                before["result"]["document"]
            );
            assert_eq!(
                take_json(captures_editor_request_v1(
                    session,
                    c"{\"operation\":\"undo\"}".as_ptr()
                ))["ok"],
                true
            );
            captures_editor_free_v1(session);
            captures_editor_layer_clipboard_free_v1(clipboard);
            let mut bytes = EditorBytes {
                data: ptr::null(),
                length: 0,
            };
            assert!(!captures_editor_export_bytes_v1(exported, ptr::null_mut()));
            assert!(captures_editor_export_bytes_v1(exported, &mut bytes));
            assert_eq!(encoded_response["result"]["length"], bytes.length);
            let decoded =
                image::load_from_memory(std::slice::from_raw_parts(bytes.data, bytes.length))
                    .unwrap()
                    .into_rgba8();
            assert_eq!(decoded.dimensions(), (2, 1));
            assert_eq!(decoded.as_raw(), &[40, 0, 9, 255, 80, 0, 9, 255]);
            captures_editor_export_free_v1(exported);
            let mut pixels = RegionPixels {
                data: ptr::null(),
                length: 0,
                width: 0,
                height: 0,
                bytes_per_row: 0,
            };
            assert!(captures_editor_frame_pixels_v1(old, &mut pixels));
            assert_eq!(
                (pixels.width, pixels.height, pixels.bytes_per_row),
                (3, 2, 12)
            );
            assert_eq!(
                std::slice::from_raw_parts(pixels.data, pixels.length),
                original.as_raw()
            );
            assert!(captures_editor_frame_pixels_v1(current, &mut pixels));
            assert_eq!((pixels.width, pixels.height), (2, 1));
            assert_eq!(
                std::slice::from_raw_parts(pixels.data, pixels.length),
                &[40, 0, 9, 255, 80, 0, 9, 255]
            );
            captures_editor_frame_free_v1(old);
            captures_editor_frame_free_v1(current);
        }
    }

    #[test]
    fn null_handles_and_bad_open_have_owned_errors_and_leave_pixel_output_unchanged() {
        // SAFETY: null pointers are explicitly accepted; output lives throughout.
        unsafe {
            assert!(captures_editor_layer_clipboard_v1(ptr::null()).is_null());
            captures_editor_layer_clipboard_free_v1(ptr::null());
            assert_eq!(
                take_json(captures_editor_paste_layer_v1(
                    ptr::null_mut(),
                    ptr::null(),
                    c"{\"new_id\":\"paste\"}".as_ptr(),
                ))["ok"],
                false
            );
            assert!(captures_editor_open_v1(ptr::null(), ptr::null_mut()).is_null());
            let mut output = ptr::null_mut();
            assert!(captures_editor_encode_v1(ptr::null(), ptr::null(), ptr::null_mut()).is_null());
            for options in [
                ptr::null(),
                c"{\"format\":\"png\",\"quality\":\"preserve\",\"quality_value\":100,\"png\":{}}"
                    .as_ptr(),
            ] {
                assert!(captures_editor_encode_v1(ptr::null(), options, &mut output).is_null());
                assert_eq!(take_json(output)["ok"], false);
            }
            let mut bytes = EditorBytes {
                data: ptr::null(),
                length: 91,
            };
            assert!(!captures_editor_export_bytes_v1(ptr::null(), &mut bytes));
            assert_eq!(bytes.length, 91);
            assert!(bytes.data.is_null());
            captures_editor_export_free_v1(ptr::null_mut());
            assert!(captures_editor_open_v1(ptr::null(), &mut output).is_null());
            assert_eq!(take_json(output)["ok"], false);
            assert_eq!(
                take_json(captures_editor_request_v1(
                    ptr::null_mut(),
                    c"{\"operation\":\"snapshot\"}".as_ptr()
                ))["ok"],
                false
            );
            assert!(captures_editor_frame_v1(ptr::null()).is_null());
            let mut pixels = RegionPixels {
                data: ptr::null(),
                length: 91,
                width: 7,
                height: 13,
                bytes_per_row: 28,
            };
            assert!(!captures_editor_frame_pixels_v1(ptr::null(), &mut pixels));
            assert_eq!((pixels.length, pixels.width, pixels.height), (91, 7, 13));
            captures_editor_frame_free_v1(ptr::null_mut());
            captures_editor_free_v1(ptr::null_mut());
        }
    }
}
