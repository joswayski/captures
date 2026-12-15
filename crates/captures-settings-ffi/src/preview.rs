//! Native hosts borrow the shipping placement and capture-visibility policy.
use captures_app::preview::{
    self, ThumbnailMonitorBounds, ThumbnailStackAnchor, ThumbnailStackOrigin, ThumbnailVisibility,
};
use captures_app::preview_chrome::{self, CardHoverLock, EditorPhase, EditorPresence};
use captures_app::preview_drag_style::{
    self, CardPose, DragEnd, DragOut, DragStyle, PressIntent, Reorder,
};
use captures_app::preview_motion;
use captures_app::tray_notice::LogicalRect;
use captures_settings::MiniPreviewPlacement;
use std::ffi::{CStr, CString, c_char};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CapturesPreviewMonitor {
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: u32,
    pub work_height: u32,
    pub full_x: i32,
    pub full_y: i32,
    pub full_width: u32,
    pub full_height: u32,
    pub scale_factor: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CapturesPreviewOrigin {
    pub x: f64,
    pub edge: f64,
    pub anchor: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesPreviewGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub card_height: f64,
    pub padding: f64,
    pub control_gutter: f64,
    pub anchor: u32,
}

/// Allocation-free physical-monitor to logical-window placement. See the header
/// for placement/anchor values and the top-left desktop coordinate convention.
///
/// # Safety
/// Non-null origin/output point to aligned readable/writable storage respectively.
/// Pointers are borrowed only during this call. False leaves output unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_geometry_v1(
    monitor: CapturesPreviewMonitor,
    count: usize,
    collapsed: bool,
    origin: *const CapturesPreviewOrigin,
    placement: u32,
    output: *mut CapturesPreviewGeometry,
) -> bool {
    crate::ffi_catch(false, || {
        if output.is_null()
            || !monitor.scale_factor.is_finite()
            || monitor.scale_factor <= 0.
            || monitor.work_width == 0
            || monitor.work_height == 0
            || monitor.full_width == 0
            || monitor.full_height == 0
        {
            return false;
        }
        let placement = match placement {
            0 => MiniPreviewPlacement::BottomLeft,
            1 => MiniPreviewPlacement::BottomRight,
            2 => MiniPreviewPlacement::TopLeft,
            3 => MiniPreviewPlacement::TopRight,
            _ => return false,
        };
        // SAFETY: The caller guarantees a readable aligned origin or null.
        let origin = match unsafe { origin.as_ref() } {
            None => None,
            Some(origin) => {
                if !origin.x.is_finite() || !origin.edge.is_finite() {
                    return false;
                }
                let anchor = match origin.anchor {
                    0 => ThumbnailStackAnchor::Bottom,
                    1 => ThumbnailStackAnchor::Top,
                    _ => return false,
                };
                Some(ThumbnailStackOrigin {
                    x: origin.x,
                    edge: origin.edge,
                    anchor,
                })
            }
        };
        let geometry = preview::thumbnail_geometry(
            ThumbnailMonitorBounds {
                work_x: monitor.work_x,
                work_y: monitor.work_y,
                work_width: monitor.work_width,
                work_height: monitor.work_height,
                full_x: monitor.full_x,
                full_y: monitor.full_y,
                full_width: monitor.full_width,
                full_height: monitor.full_height,
                scale_factor: monitor.scale_factor,
            },
            count,
            collapsed,
            origin,
            placement,
        );
        // SAFETY: Validated non-null output is writable for one value.
        unsafe {
            output.write(CapturesPreviewGeometry {
                x: geometry.x,
                y: geometry.y,
                width: preview::THUMBNAIL_WIDTH,
                height: geometry.height,
                card_height: preview::THUMBNAIL_CARD_HEIGHT,
                padding: preview::THUMBNAIL_PADDING,
                control_gutter: preview::THUMBNAIL_CONTROL_GUTTER,
                anchor: u32::from(geometry.anchor.is_top()),
            });
        }
        true
    })
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesPreviewPilePose {
    pub dx: f64,
    pub dy: f64,
    pub slot_dy: f64,
    pub rotation_deg: f64,
    pub scale_x: f64,
    pub scale_y: f64,
}

/// Shipping collapsed-pile gravity (-1 top … 1 bottom) for the same inputs
/// as `captures_preview_geometry_v1`. NaN for invalid input.
///
/// # Safety
/// A non-null origin points to aligned readable storage during this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_gravity_v1(
    monitor: CapturesPreviewMonitor,
    count: usize,
    origin: *const CapturesPreviewOrigin,
    placement: u32,
) -> f64 {
    crate::ffi_catch(0.0, || {
        let mut geometry = CapturesPreviewGeometry::default();
        // SAFETY: Same origin contract; the output is a local.
        if !unsafe {
            captures_preview_geometry_v1(monitor, count, true, origin, placement, &mut geometry)
        } {
            return f64::NAN;
        }
        let placement = match placement {
            0 => MiniPreviewPlacement::BottomLeft,
            1 => MiniPreviewPlacement::BottomRight,
            2 => MiniPreviewPlacement::TopLeft,
            _ => MiniPreviewPlacement::TopRight,
        };
        // SAFETY: Validated above by the geometry call.
        let origin = unsafe { origin.as_ref() }.map(|origin| ThumbnailStackOrigin {
            x: origin.x,
            edge: origin.edge,
            anchor: if origin.anchor == 1 {
                ThumbnailStackAnchor::Top
            } else {
                ThumbnailStackAnchor::Bottom
            },
        });
        preview::collapsed_stack_gravity(
            ThumbnailMonitorBounds {
                work_x: monitor.work_x,
                work_y: monitor.work_y,
                work_width: monitor.work_width,
                work_height: monitor.work_height,
                full_x: monitor.full_x,
                full_y: monitor.full_y,
                full_width: monitor.full_width,
                full_height: monitor.full_height,
                scale_factor: monitor.scale_factor,
            },
            count,
            origin,
            placement,
        )
    })
}

/// Move a compact native frame and choose its session-only expansion corner.
///
/// # Safety
/// Outputs point to aligned writable storage during this call. False leaves
/// both outputs untouched. Monitor coordinates are physical; x/y are logical.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_move_v1(
    monitor: CapturesPreviewMonitor,
    count: usize,
    x: f64,
    y: f64,
    placement: u32,
    origin: *mut CapturesPreviewOrigin,
    next_placement: *mut u32,
) -> bool {
    crate::ffi_catch(false, || {
        let mut geometry = CapturesPreviewGeometry::default();
        if origin.is_null() || next_placement.is_null() || !x.is_finite() || !y.is_finite()
        // SAFETY: Local output; null origin is allowed. Validate monitor/code.
        || !unsafe { captures_preview_geometry_v1(monitor, count, true, std::ptr::null(), placement, &mut geometry) }
        {
            return false;
        }
        let placement = match placement {
            0 => MiniPreviewPlacement::BottomLeft,
            1 => MiniPreviewPlacement::BottomRight,
            2 => MiniPreviewPlacement::TopLeft,
            _ => MiniPreviewPlacement::TopRight,
        };
        let (moved, next) = preview::move_collapsed_stack(
            ThumbnailMonitorBounds {
                work_x: monitor.work_x,
                work_y: monitor.work_y,
                work_width: monitor.work_width,
                work_height: monitor.work_height,
                full_x: monitor.full_x,
                full_y: monitor.full_y,
                full_width: monitor.full_width,
                full_height: monitor.full_height,
                scale_factor: monitor.scale_factor,
            },
            count,
            x,
            y,
            placement,
        );
        // SAFETY: Validated non-null outputs are writable for one value each.
        unsafe {
            origin.write(CapturesPreviewOrigin {
                x: moved.x,
                edge: moved.edge,
                anchor: u32::from(moved.anchor.is_top()),
            });
            next_placement.write(match next {
                MiniPreviewPlacement::BottomLeft => 0,
                MiniPreviewPlacement::BottomRight => 1,
                MiniPreviewPlacement::TopLeft => 2,
                MiniPreviewPlacement::TopRight => 3,
            });
        }
        true
    })
}

/// Shipping rear-card pile pose (spin, recession, jitter, tilt) in 2D.
///
/// # Safety
/// `id` is a readable NUL-terminated UTF-8 string and `output` aligned
/// writable storage during this call. False leaves output unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_pile_pose_v1(
    id: *const c_char,
    depth: usize,
    hovered: bool,
    gravity: f64,
    top_anchor: bool,
    output: *mut CapturesPreviewPilePose,
) -> bool {
    crate::ffi_catch(false, || {
        if id.is_null() || output.is_null() {
            return false;
        }
        // SAFETY: Caller guarantees a readable terminated string.
        let Ok(id) = unsafe { CStr::from_ptr(id) }.to_str() else {
            return false;
        };
        let pose = preview::collapsed_card_pose(id, depth, hovered, gravity, top_anchor);
        // SAFETY: Validated writable output.
        unsafe {
            output.write(CapturesPreviewPilePose {
                dx: pose.dx,
                dy: pose.dy,
                slot_dy: pose.slot_dy,
                rotation_deg: pose.rotation_deg,
                scale_x: pose.scale_x,
                scale_y: pose.scale_y,
            });
        }
        true
    })
}

/// The rear card's full shipping 3D pose as a row-major 3×3 projective map
/// from card points (relative to the card centre, y down) to offsets from
/// the posed centre (`dx`, `dy`), keystone included. The front card is the
/// identity.
///
/// # Safety
/// `id` is a readable NUL-terminated UTF-8 string and `output` aligned
/// writable storage for nine doubles during this call. False leaves output
/// unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_pile_projection_v1(
    id: *const c_char,
    depth: usize,
    hovered: bool,
    gravity: f64,
    top_anchor: bool,
    output: *mut [f64; 9],
) -> bool {
    crate::ffi_catch(false, || {
        if id.is_null() || output.is_null() {
            return false;
        }
        // SAFETY: Caller guarantees a readable terminated string.
        let Ok(id) = unsafe { CStr::from_ptr(id) }.to_str() else {
            return false;
        };
        let pose = preview::collapsed_card_pose(id, depth, hovered, gravity, top_anchor);
        // SAFETY: Validated writable output.
        unsafe { output.write(pose.projection) };
        true
    })
}

/// A carried pile's rear-card pose with shipping's drag lean
/// (`.thumbnail-stack-drag-sway`): the fanned pose, `sway` points of lean
/// (see `captures_preview_drag_sway_tick_v1`). Writes the flattened pose and
/// the projective map like `captures_preview_pile_pose_v1` and
/// `captures_preview_pile_projection_v1`.
///
/// # Safety
/// `id` is a readable NUL-terminated UTF-8 string, `pose` aligned writable
/// storage and `projection` aligned writable storage for nine doubles during
/// this call. False leaves both unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_pile_sway_pose_v1(
    id: *const c_char,
    depth: usize,
    gravity: f64,
    top_anchor: bool,
    sway_x: f64,
    sway_y: f64,
    pose: *mut CapturesPreviewPilePose,
    projection: *mut [f64; 9],
) -> bool {
    crate::ffi_catch(false, || {
        if id.is_null() || pose.is_null() || projection.is_null() {
            return false;
        }
        // SAFETY: Caller guarantees a readable terminated string.
        let Ok(id) = unsafe { CStr::from_ptr(id) }.to_str() else {
            return false;
        };
        let swayed =
            preview::collapsed_card_sway_pose(id, depth, gravity, top_anchor, (sway_x, sway_y));
        // SAFETY: Validated writable outputs.
        unsafe {
            pose.write(CapturesPreviewPilePose {
                dx: swayed.dx,
                dy: swayed.dy,
                slot_dy: swayed.slot_dy,
                rotation_deg: swayed.rotation_deg,
                scale_x: swayed.scale_x,
                scale_y: swayed.scale_y,
            });
            projection.write(swayed.projection);
        }
        true
    })
}

/// Shipping's carried-pile lean state: position (the lean in points),
/// velocity and drive per axis. Zeroed is at rest.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesDragSway {
    pub position_x: f64,
    pub position_y: f64,
    pub velocity_x: f64,
    pub velocity_y: f64,
    pub drive_x: f64,
    pub drive_y: f64,
}

/// Advance a carried pile's lean by a pointer step of `(dx, dy)` points
/// (y down) over `dt_ms`. Returns whether it has settled (then zeroed).
///
/// # Safety
/// `sway` is null or aligned readable/writable storage during this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_drag_sway_tick_v1(
    sway: *mut CapturesDragSway,
    dx: f64,
    dy: f64,
    dt_ms: f64,
    reduced_motion: bool,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Caller guarantees null or exclusive aligned storage.
        let Some(sway) = (unsafe { sway.as_mut() }) else {
            return true;
        };
        let mut state = preview_motion::DragSway::from_state([
            sway.position_x,
            sway.position_y,
            sway.velocity_x,
            sway.velocity_y,
            sway.drive_x,
            sway.drive_y,
        ]);
        state.tick(dx, dy, dt_ms, reduced_motion);
        let [
            position_x,
            position_y,
            velocity_x,
            velocity_y,
            drive_x,
            drive_y,
        ] = state.state();
        *sway = CapturesDragSway {
            position_x,
            position_y,
            velocity_x,
            velocity_y,
            drive_x,
            drive_y,
        };
        state.settled()
    })
}

/// Shipping rear-card media blur radius in points (`pose * 1.15px`, or
/// `* 0.75px` while the pile fans on hover). Zero for the front card.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_pile_media_blur_v1(depth: usize, hovered: bool) -> f64 {
    crate::ffi_catch(0.0, || preview::collapsed_media_blur(depth, hovered))
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesPreviewPileHitExtents {
    pub above: f64,
    pub below: f64,
}

/// Vertical extensions `(above, below)` past the front card for the collapsed
/// pile's hit target, in logical points.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_pile_hit_extents_v1(
    count: usize,
    hovered: bool,
    gravity: f64,
    top_anchor: bool,
) -> CapturesPreviewPileHitExtents {
    let (above, below) = preview::collapsed_hit_target_extents(count, hovered, gravity, top_anchor);
    CapturesPreviewPileHitExtents { above, below }
}

/// Shipping hover-fan transition delay in milliseconds for a pile card at
/// `depth`: 16 ms per pose depth for its transform, shade and glow, or per
/// slot depth for its media blur (`media`).
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_fan_delay_ms_v1(depth: usize, media: bool) -> f64 {
    crate::ffi_catch(0.0, || {
        if media {
            captures_app::preview_motion::fan_media_delay_ms(depth)
        } else {
            captures_app::preview_motion::fan_delay_ms(depth)
        }
    })
}

/// Opaque, single-owner policy. Calls on one handle must never overlap.
pub struct CapturesPreviewVisibility(ThumbnailVisibility);

#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_visibility_new_v1() -> *mut CapturesPreviewVisibility {
    crate::ffi_catch(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(CapturesPreviewVisibility(
            ThumbnailVisibility::default(),
        )))
    })
}

/// # Safety
/// A non-null handle must be live, uniquely owned and freed exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_visibility_free_v1(
    handle: *mut CapturesPreviewVisibility,
) {
    crate::ffi_catch((), || {
        if !handle.is_null() {
            // SAFETY: The caller transfers the Box allocated by new, once.
            drop(unsafe { Box::from_raw(handle) });
        }
    })
}

/// Begin suppression. Refuses a second capture until the first waits for pixels.
/// # Safety
/// Handle is live/exclusive or null. Output is writable/aligned or null.
/// False leaves output unchanged, including when output is null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_begin_v1(
    handle: *mut CapturesPreviewVisibility,
    output: *mut u64,
) -> bool {
    crate::ffi_catch(false, || {
        if output.is_null() {
            return false;
        }
        // SAFETY: A non-null handle is live and exclusively borrowed for this call.
        let Some(handle) = (unsafe { handle.as_mut() }) else {
            return false;
        };
        let Some(generation) = handle.0.begin_capture() else {
            return false;
        };
        // SAFETY: Validated non-null writable output.
        unsafe {
            output.write(generation);
        }
        true
    })
}

/// Wait for the named artifact's decoded pixels; stale generations do nothing.
/// # Safety
/// Handle is live/exclusive or null. Artifact is null or a readable UTF-8,
/// NUL-terminated string for this call; Rust copies it, never retains the pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_wait_v1(
    handle: *mut CapturesPreviewVisibility,
    generation: u64,
    artifact: *const c_char,
) -> bool {
    crate::ffi_catch(false, || {
        if artifact.is_null() {
            return false;
        }
        // SAFETY: Non-null arguments obey the documented handle/string contracts.
        let Some(handle) = (unsafe { handle.as_mut() }) else {
            return false;
        };
        let Ok(artifact) = (unsafe { CStr::from_ptr(artifact) }).to_str() else {
            return false;
        };
        handle.0.wait_for_artifact(generation, artifact.to_owned())
    })
}

/// Release capture suppression only for the pending artifact.
/// # Safety
/// Same handle/string contracts as captures_preview_wait_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_ready_v1(
    handle: *mut CapturesPreviewVisibility,
    artifact: *const c_char,
) -> bool {
    crate::ffi_catch(false, || {
        if artifact.is_null() {
            return false;
        }
        // SAFETY: Non-null arguments obey the documented handle/string contracts.
        let Some(handle) = (unsafe { handle.as_mut() }) else {
            return false;
        };
        let Ok(artifact) = (unsafe { CStr::from_ptr(artifact) }).to_str() else {
            return false;
        };
        handle.0.mark_artifact_ready(artifact)
    })
}

/// Restore after cancellation/error; stale generations cannot restore newer work.
/// # Safety
/// Handle is live and exclusively borrowed for the call, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_restore_v1(
    handle: *mut CapturesPreviewVisibility,
    generation: u64,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Non-null handle is live and exclusively borrowed.
        unsafe { handle.as_mut() }.is_some_and(|handle| handle.0.restore_capture(generation))
    })
}

/// Clear a pending artifact wait after decode failure/dismissal, not an active capture.
/// # Safety
/// Handle is live and exclusively borrowed for the call, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stop_waiting_v1(
    handle: *mut CapturesPreviewVisibility,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Non-null handle is live and exclusively borrowed.
        unsafe { handle.as_mut() }.is_some_and(|handle| handle.0.stop_waiting_for_artifact())
    })
}

/// Independently suppress while capture UI is present; false for a null handle.
/// # Safety
/// Handle is live and exclusively borrowed for the call, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_capture_ui_v1(
    handle: *mut CapturesPreviewVisibility,
    suppressed: bool,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Non-null handle is live and exclusively borrowed.
        let Some(handle) = (unsafe { handle.as_mut() }) else {
            return false;
        };
        if suppressed {
            handle.0.suppress_for_capture_ui();
        } else {
            handle.0.restore_capture_ui();
        }
        true
    })
}

/// Query shared visibility policy. A null handle is never visible.
/// # Safety
/// Handle is live and not concurrently mutated/freed, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_visible_v1(
    handle: *const CapturesPreviewVisibility,
    count: usize,
    enabled: bool,
    include_in_captures: bool,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Non-null handle is live and immutable for this call.
        unsafe { handle.as_ref() }.is_some_and(|handle| {
            preview::stack_should_be_visible(
                count,
                handle.0.is_suppressed(),
                enabled,
                include_in_captures,
            )
        })
    })
}

/// Owned chronological membership and compact/expanded presentation policy.
pub struct CapturesPreviewStack(preview::PreviewStack);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesPreviewCardLayout {
    pub y: f64,
    pub depth: usize,
    pub interactive: bool,
}

#[repr(C)]
pub struct CapturesPreviewID {
    pub data: *const u8,
    pub length: usize,
}

#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_stack_new_v1() -> *mut CapturesPreviewStack {
    crate::ffi_catch(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(CapturesPreviewStack(
            preview::PreviewStack::default(),
        )))
    })
}

/// # Safety
/// Handle is null or a live, uniquely owned handle freed exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_free_v1(handle: *mut CapturesPreviewStack) {
    crate::ffi_catch((), || {
        if !handle.is_null() {
            // SAFETY: Caller transfers exclusive ownership of this live allocation.
            drop(unsafe { Box::from_raw(handle) });
        }
    })
}

/// Append a nonempty ID; duplicates do not reorder or expand the pile.
/// # Safety
/// Handle is null or live/exclusive. ID is null or readable NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_insert_v1(
    handle: *mut CapturesPreviewStack,
    id: *const c_char,
) -> bool {
    crate::ffi_catch(false, || {
        if id.is_null() {
            return false;
        }
        // SAFETY: Non-null pointers satisfy the documented handle/string contract.
        let Some(handle) = (unsafe { handle.as_mut() }) else {
            return false;
        };
        let Ok(id) = (unsafe { CStr::from_ptr(id) }).to_str() else {
            return false;
        };
        handle.0.insert(id.to_owned())
    })
}

/// Put a removed ID back at `index` (clamped), as a failed exit action does.
/// False for a present/invalid ID.
/// # Safety
/// Same handle/string contract as captures_preview_stack_insert_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_restore_v1(
    handle: *mut CapturesPreviewStack,
    id: *const c_char,
    index: usize,
) -> bool {
    crate::ffi_catch(false, || {
        if id.is_null() {
            return false;
        }
        // SAFETY: Non-null pointers satisfy the documented handle/string contract.
        let Some(handle) = (unsafe { handle.as_mut() }) else {
            return false;
        };
        let Ok(id) = (unsafe { CStr::from_ptr(id) }).to_str() else {
            return false;
        };
        handle.0.restore(id.to_owned(), index)
    })
}

/// Remove membership only, never files/history. False for an absent/invalid ID.
/// # Safety
/// Same handle/string contract as captures_preview_stack_insert_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_remove_v1(
    handle: *mut CapturesPreviewStack,
    id: *const c_char,
) -> bool {
    crate::ffi_catch(false, || {
        if id.is_null() {
            return false;
        }
        // SAFETY: Non-null pointers satisfy the documented handle/string contract.
        let Some(handle) = (unsafe { handle.as_mut() }) else {
            return false;
        };
        let Ok(id) = (unsafe { CStr::from_ptr(id) }).to_str() else {
            return false;
        };
        handle.0.remove(id)
    })
}

/// Move a card to chronological `index` (clamped), as a drag within the
/// stack reorders it. False when it is absent or already there.
/// # Safety
/// Same handle/string contract as captures_preview_stack_insert_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_move_v1(
    handle: *mut CapturesPreviewStack,
    id: *const c_char,
    index: usize,
) -> bool {
    crate::ffi_catch(false, || {
        if id.is_null() {
            return false;
        }
        // SAFETY: Non-null pointers satisfy the documented handle/string contract.
        let Some(handle) = (unsafe { handle.as_mut() }) else {
            return false;
        };
        let Ok(id) = (unsafe { CStr::from_ptr(id) }).to_str() else {
            return false;
        };
        handle.0.move_card(id, index)
    })
}

/// # Safety
/// Handle is null or live and not concurrently mutated/freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_count_v1(
    handle: *const CapturesPreviewStack,
) -> usize {
    crate::ffi_catch(0, || {
        // SAFETY: Caller guarantees shared access to a live handle or null.
        unsafe { handle.as_ref() }.map_or(0, |handle| handle.0.ids().len())
    })
}

/// Unclamped logical content height, including the control gutter; zero if empty.
/// # Safety
/// Handle is null or live and not concurrently mutated/freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_height_v1(
    handle: *const CapturesPreviewStack,
) -> f64 {
    crate::ffi_catch(0.0, || {
        // SAFETY: Caller guarantees shared access to a live handle or null.
        unsafe { handle.as_ref() }.map_or(0., |handle| handle.0.content_height())
    })
}

/// Borrow an ID until the next mutation/free. Output is unchanged on failure.
/// # Safety
/// Handle is null or live without concurrent mutation/free. Output is null or
/// aligned writable storage. Never free the returned bytes; copy before mutation.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_id_v1(
    handle: *const CapturesPreviewStack,
    index: usize,
    output: *mut CapturesPreviewID,
) -> bool {
    crate::ffi_catch(false, || {
        if output.is_null() {
            return false;
        }
        // SAFETY: Caller guarantees shared access to live handle or null.
        let Some(id) = (unsafe { handle.as_ref() }).and_then(|handle| handle.0.ids().get(index))
        else {
            return false;
        };
        // SAFETY: Validated writable output; bytes stay owned by the live handle.
        unsafe {
            output.write(CapturesPreviewID {
                data: id.as_ptr(),
                length: id.len(),
            });
        }
        true
    })
}

/// # Safety
/// Handle is null or live and exclusively borrowed for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_set_collapsed_v1(
    handle: *mut CapturesPreviewStack,
    collapsed: bool,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Caller guarantees exclusive access to live handle or null.
        let Some(handle) = (unsafe { handle.as_mut() }) else {
            return false;
        };
        handle.0.set_collapsed(collapsed);
        true
    })
}

/// # Safety
/// Handle is null or live without concurrent mutation/free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_collapsed_v1(
    handle: *const CapturesPreviewStack,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Caller guarantees shared access to live handle or null.
        unsafe { handle.as_ref() }.is_some_and(|handle| handle.0.is_collapsed())
    })
}

/// Pure compact-card shade policy. Depth zero is the undimmed front image.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_dim_opacity_v1(depth: usize) -> f64 {
    crate::ffi_catch(0.0, || preview::collapsed_dim_opacity(depth))
}

/// Allocation-free card pose for a chronological index, in unscrolled content.
/// # Safety
/// Handle is null or live without concurrent mutation/free. Output is null or
/// aligned writable storage. False leaves output unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_card_v1(
    handle: *const CapturesPreviewStack,
    index: usize,
    top_anchor: bool,
    output: *mut CapturesPreviewCardLayout,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: v2 has identical ownership/output requirements; v1 is the rest pose.
        unsafe { captures_preview_stack_card_v2(handle, index, top_anchor, false, output) }
    })
}

/// Hover-aware card pose. This extends, rather than changes, the v1 ABI.
/// # Safety
/// The requirements are identical to `captures_preview_stack_card_v1`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_stack_card_v2(
    handle: *const CapturesPreviewStack,
    index: usize,
    top_anchor: bool,
    hovered: bool,
    output: *mut CapturesPreviewCardLayout,
) -> bool {
    crate::ffi_catch(false, || {
        if output.is_null() {
            return false;
        }
        // SAFETY: Caller guarantees shared access to live handle or null.
        let Some(card) = (unsafe { handle.as_ref() })
            .and_then(|handle| handle.0.card_layout_hovered(index, top_anchor, hovered))
        else {
            return false;
        };
        // SAFETY: Validated writable output.
        unsafe {
            output.write(CapturesPreviewCardLayout {
                y: card.y,
                depth: card.depth,
                interactive: card.interactive,
            });
        }
        true
    })
}

/// Idle mini-preview metadata (the file size). Returns owned UTF-8; free
/// with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_card_metadata_v1(size_bytes: u64) -> *mut c_char {
    crate::ffi_catch(std::ptr::null_mut(), || {
        CString::new(preview::card_metadata(size_bytes))
            .map_or(std::ptr::null_mut(), CString::into_raw)
    })
}

/// Overflow-cue edges for an expanded stack: bit 0 = cards hidden above the
/// viewport, bit 1 = cards hidden below. Uses the shipping 1 px tolerance.
pub const CAPTURES_PREVIEW_OVERFLOW_ABOVE: u32 = 1;
pub const CAPTURES_PREVIEW_OVERFLOW_BELOW: u32 = 2;

#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_overflow_v1(
    scroll_top: f64,
    content_height: f64,
    viewport_height: f64,
) -> u32 {
    crate::ffi_catch(0, || {
        let overflow = preview::stack_overflow(scroll_top, content_height, viewport_height);
        u32::from(overflow.above) * CAPTURES_PREVIEW_OVERFLOW_ABOVE
            + u32::from(overflow.below) * CAPTURES_PREVIEW_OVERFLOW_BELOW
    })
}

/// Scroll offset after an overflow cue moves `slots` whole cards (negative is
/// up), clamped to the scrollable range.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_scroll_target_v1(
    scroll_top: f64,
    content_height: f64,
    viewport_height: f64,
    slots: i32,
) -> f64 {
    crate::ffi_catch(0.0, || {
        preview::stack_scroll_target(scroll_top, content_height, viewport_height, slots)
    })
}

/// Shipping overflow-cue name ("Show older captures"/"Show newer captures").
/// Returns static UTF-8; never free it.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_overflow_label_v1(
    above: bool,
    top_anchor: bool,
) -> *const c_char {
    crate::ffi_catch(std::ptr::null(), || {
        match preview::overflow_cue_label(above, top_anchor) {
            "Show older captures" => c"Show older captures".as_ptr(),
            _ => c"Show newer captures".as_ptr(),
        }
    })
}

/// Editor presence phases (`captures_app::preview_chrome::EditorPhase`).
pub const CAPTURES_EDITOR_PHASE_IDLE: u32 = 0;
pub const CAPTURES_EDITOR_PHASE_PRESENT: u32 = 1;
pub const CAPTURES_EDITOR_PHASE_LEAVING: u32 = 2;
pub const CAPTURES_EDITOR_PHASE_LINGERING: u32 = 3;

/// Plain-field editor presence a host stores per card.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesEditorPresence {
    pub active: bool,
    pub phase: u32,
    pub since_ms: f64,
}

fn editor_phase(raw: u32) -> EditorPhase {
    match raw {
        CAPTURES_EDITOR_PHASE_PRESENT => EditorPhase::Present,
        CAPTURES_EDITOR_PHASE_LEAVING => EditorPhase::Leaving,
        CAPTURES_EDITOR_PHASE_LINGERING => EditorPhase::Lingering,
        _ => EditorPhase::Idle,
    }
}

fn raw_editor_phase(phase: EditorPhase) -> u32 {
    match phase {
        EditorPhase::Idle => CAPTURES_EDITOR_PHASE_IDLE,
        EditorPhase::Present => CAPTURES_EDITOR_PHASE_PRESENT,
        EditorPhase::Leaving => CAPTURES_EDITOR_PHASE_LEAVING,
        EditorPhase::Lingering => CAPTURES_EDITOR_PHASE_LINGERING,
    }
}

/// Report whether an editor window shows this card's capture at `now_ms`
/// (any monotonic millisecond clock) and advance the leave/linger timers.
/// Returns whether the phase changed. Null is ignored.
///
/// # Safety
/// Non-null `presence` points to aligned, writable storage for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_editor_presence_update_v1(
    presence: *mut CapturesEditorPresence,
    active: bool,
    now_ms: f64,
    reduced_motion: bool,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: The caller guarantees a valid, exclusive pointer when non-null.
        let Some(raw) = (unsafe { presence.as_mut() }) else {
            return false;
        };
        let mut state =
            EditorPresence::from_parts(raw.active, editor_phase(raw.phase), raw.since_ms);
        let changed = state.set_active(active, now_ms, reduced_motion);
        *raw = CapturesEditorPresence {
            active: state.active(),
            phase: raw_editor_phase(state.phase()),
            since_ms: state.since_ms(),
        };
        changed
    })
}

/// Milliseconds until the presence phase next changes, or -1 when nothing is
/// pending (idle or present).
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_editor_presence_next_v1(
    presence: CapturesEditorPresence,
    now_ms: f64,
    reduced_motion: bool,
) -> f64 {
    crate::ffi_catch(0.0, || {
        EditorPresence::from_parts(
            presence.active,
            editor_phase(presence.phase),
            presence.since_ms,
        )
        .next_change_in_ms(now_ms, reduced_motion)
        .unwrap_or(-1.)
    })
}

/// Editor control copy. A present control returns its pill label ("In editor",
/// or "Show in editor" on hover/focus unless just opened); other phases return
/// "Edit". Returns static UTF-8; never free it.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_editor_label_v1(
    phase: u32,
    hovered_or_focused: bool,
    just_opened: bool,
) -> *const c_char {
    crate::ffi_catch(std::ptr::null(), || {
        let label = if editor_phase(phase).present() {
            preview_chrome::editor_pill_label(hovered_or_focused, just_opened)
        } else {
            preview_chrome::EDIT_LABEL
        };
        match label {
            preview_chrome::EDITOR_PRESENT_LABEL => c"In editor".as_ptr(),
            preview_chrome::EDITOR_SHOW_LABEL => c"Show in editor".as_ptr(),
            _ => c"Edit".as_ptr(),
        }
    })
}

/// Width of the present pill for measured label widths (both labels share one
/// cell, so it never jumps on hover).
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_editor_pill_width_v1(
    rest_label_width: f64,
    hover_label_width: f64,
) -> f64 {
    crate::ffi_catch(0.0, || {
        preview_chrome::editor_pill_width(rest_label_width, hover_label_width)
    })
}

/// Stale-pointer hover lock a host stores for its stack.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesCardHoverLock {
    pub locked: bool,
    pub has_origin: bool,
    pub origin_x: f64,
    pub origin_y: f64,
}

fn hover_lock(raw: &CapturesCardHoverLock) -> CardHoverLock {
    CardHoverLock::from_parts(
        raw.locked,
        raw.has_origin.then_some((raw.origin_x, raw.origin_y)),
    )
}

fn store_hover_lock(raw: &mut CapturesCardHoverLock, lock: CardHoverLock) {
    let origin = lock.origin();
    *raw = CapturesCardHoverLock {
        locked: lock.locked(),
        has_origin: origin.is_some(),
        origin_x: origin.map_or(0., |(x, _)| x),
        origin_y: origin.map_or(0., |(_, y)| y),
    };
}

/// Hover-lock commands for `captures_preview_hover_lock_v1`.
pub const CAPTURES_HOVER_LOCK_LOCK: u32 = 0;
pub const CAPTURES_HOVER_LOCK_POINTER: u32 = 1;
pub const CAPTURES_HOVER_LOCK_POINTER_OUTSIDE: u32 = 2;
pub const CAPTURES_HOVER_LOCK_RESAMPLE: u32 = 3;
pub const CAPTURES_HOVER_LOCK_UNLOCK: u32 = 4;

/// Apply one command to a stack's hover lock: lock after an expand or a new
/// capture, feed a pointer sample at window point (`x`, `y`) or outside the
/// window, re-sample after the window moved, or unlock. Returns whether hover
/// stays locked. Null returns false.
///
/// # Safety
/// Non-null `lock` points to aligned, writable storage for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_hover_lock_v1(
    lock: *mut CapturesCardHoverLock,
    command: u32,
    x: f64,
    y: f64,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: The caller guarantees a valid, exclusive pointer when non-null.
        let Some(raw) = (unsafe { lock.as_mut() }) else {
            return false;
        };
        let mut state = hover_lock(raw);
        match command {
            CAPTURES_HOVER_LOCK_LOCK => state.lock(),
            CAPTURES_HOVER_LOCK_POINTER => {
                state.pointer(Some((x, y)));
            }
            CAPTURES_HOVER_LOCK_POINTER_OUTSIDE => {
                state.pointer(None);
            }
            CAPTURES_HOVER_LOCK_RESAMPLE => state.resample_origin(),
            CAPTURES_HOVER_LOCK_UNLOCK => state.unlock(),
            _ => {}
        }
        store_hover_lock(raw, state);
        state.locked()
    })
}

/// Card and stack icon tooltip frame (y-down): centered on `anchor`, opening
/// above or below it and nudging while `progress` runs 0→1.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_icon_tooltip_frame_v1(
    anchor: crate::tray_notice::CapturesTrayNoticeRect,
    text_width: f64,
    text_height: f64,
    above: bool,
    progress: f64,
) -> crate::tray_notice::CapturesTrayNoticeRect {
    let frame = preview_chrome::icon_tooltip_frame(
        LogicalRect::new(anchor.x, anchor.y, anchor.width, anchor.height),
        text_width,
        text_height,
        above,
        progress,
    );
    crate::tray_notice::CapturesTrayNoticeRect {
        x: frame.x,
        y: frame.y,
        width: frame.width,
        height: frame.height,
    }
}

/// Hover media treatment (`blur(2px) brightness(.5) scale(1.015)`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesPreviewHoverMedia {
    pub blur: f64,
    pub brightness: f64,
    pub scale: f64,
}

#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_hover_media_v1() -> CapturesPreviewHoverMedia {
    CapturesPreviewHoverMedia {
        blur: preview_chrome::HOVER_MEDIA_BLUR,
        brightness: preview_chrome::HOVER_MEDIA_BRIGHTNESS,
        scale: preview_chrome::HOVER_MEDIA_SCALE,
    }
}

/// Main-action presentation targets; translation is in y-down logical points.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapturesPreviewMainActionFeedback {
    pub translate_y: f64,
    pub scale: f64,
    pub brightness: f64,
    pub opacity: f64,
}

#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_main_action_feedback_v1(
    hovered: bool,
    pressed: bool,
    enabled: bool,
) -> CapturesPreviewMainActionFeedback {
    let feedback = preview_chrome::main_action_feedback(hovered, pressed, enabled);
    CapturesPreviewMainActionFeedback {
        translate_y: feedback.translate_y,
        scale: feedback.scale,
        brightness: feedback.brightness,
        opacity: feedback.opacity,
    }
}

/// Shipping card warning beside the metadata ("Not in History", then
/// "Clipboard unavailable"), or null. Static UTF-8; never free it.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_card_warning_v1(
    clipboard_current: bool,
    history_saved: bool,
    copy_failed: bool,
) -> *const c_char {
    crate::ffi_catch(std::ptr::null(), || {
        match preview_chrome::card_warning(clipboard_current, history_saved, copy_failed) {
            Some(preview_chrome::WARNING_NOT_IN_HISTORY) => c"Not in History".as_ptr(),
            Some(_) => c"Clipboard unavailable".as_ptr(),
            None => std::ptr::null(),
        }
    })
}

/// Dust chips for a Delete as a JSON array of `DustParticle` objects
/// (camelCase keys). Owned UTF-8; free with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_dust_particles_v1(
    card_width: f64,
    card_height: f64,
    image_width: f64,
    image_height: f64,
    origin_x: f64,
    origin_y: f64,
    seed: u32,
) -> *mut c_char {
    crate::ffi_catch(std::ptr::null_mut(), || {
        let finite = [
            card_width,
            card_height,
            image_width,
            image_height,
            origin_x,
            origin_y,
        ]
        .iter()
        .all(|value| value.is_finite());
        if !finite {
            return std::ptr::null_mut();
        }
        let particles = preview_motion::dust_particles(
            card_width,
            card_height,
            (image_width, image_height),
            (origin_x, origin_y),
            seed,
        );
        serde_json::to_string(&particles)
            .ok()
            .and_then(|json| CString::new(json).ok())
            .map_or(std::ptr::null_mut(), CString::into_raw)
    })
}

/// Exit holds and settle delays and the Clear all stagger:
/// `{exits:{dismiss:{hold_ms,settle_delay_ms},dust,delete_fallback,
/// clear_stagger_ms,clear_stagger_max_ms,dust_pad,delete_origin:{first_x,
/// after_close_x,y}}}`. Owned UTF-8; free with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_motion_tables_v1() -> *mut c_char {
    crate::ffi_catch(std::ptr::null_mut(), || {
        let tables = serde_json::json!({
            "exits": preview_motion::exit_catalog(),
        });
        CString::new(tables.to_string()).map_or(std::ptr::null_mut(), CString::into_raw)
    })
}

/// Clear all's start delay for chronological `index` of `count` cards.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_clear_delay_ms_v1(
    count: usize,
    index: usize,
    top_anchor: bool,
) -> f64 {
    crate::ffi_catch(0.0, || {
        preview_motion::clear_delay_ms(count, index, top_anchor)
    })
}

/// When an expanded card from pile `depth` starts easing its labels in.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_label_reveal_delay_ms_v1(depth: usize) -> f64 {
    crate::ffi_catch(0.0, || preview_motion::label_reveal_delay_ms(depth))
}

/// The dragged card's pose (see `preview_drag_style::CardPose`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesPreviewDragPose {
    pub opacity: f64,
    pub scale: f64,
    pub media_blur: f64,
    pub media_opacity: f64,
    pub media_scale: f64,
    pub fill_opacity: f64,
    pub chrome_opacity: f64,
    pub hairline: f64,
    pub well: f64,
    pub glyph: f64,
    pub glyph_scale: f64,
    pub slot: f64,
}

impl From<CardPose> for CapturesPreviewDragPose {
    fn from(p: CardPose) -> Self {
        Self {
            opacity: p.opacity,
            scale: p.scale,
            media_blur: p.media_blur,
            media_opacity: p.media_opacity,
            media_scale: p.media_scale,
            fill_opacity: p.fill_opacity,
            chrome_opacity: p.chrome_opacity,
            hairline: p.hairline,
            well: p.well,
            glyph: p.glyph,
            glyph_scale: p.glyph_scale,
            slot: p.slot,
        }
    }
}

/// `mini_preview_drag_style` as a number: 0 frosted, 1 dock (and anything unknown),
/// 1 dock, 2 well.
fn drag_style(style: u32) -> DragStyle {
    match style {
        0 => DragStyle::Frosted,
        2 => DragStyle::Well,
        _ => DragStyle::Dock,
    }
}

/// Opaque, single-owner file drag of one card. Calls must never overlap.
pub struct CapturesPreviewDragOut(DragOut);

#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_drag_out_new_v1(
    style: u32,
    now_ms: f64,
    reduced_motion: bool,
) -> *mut CapturesPreviewDragOut {
    crate::ffi_catch(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(CapturesPreviewDragOut(DragOut::new(
            drag_style(style),
            now_ms,
            reduced_motion,
        ))))
    })
}

/// # Safety
/// A non-null handle must be live, uniquely owned and freed exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_drag_out_free_v1(handle: *mut CapturesPreviewDragOut) {
    crate::ffi_catch((), || {
        if !handle.is_null() {
            // SAFETY: The caller transfers the Box allocated by new, once.
            drop(unsafe { Box::from_raw(handle) });
        }
    })
}

/// The drag ended: `dropped` when another app took the file. First end counts.
/// # Safety
/// Handle is live and exclusive, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_drag_out_end_v1(
    handle: *mut CapturesPreviewDragOut,
    dropped: bool,
    now_ms: f64,
) {
    crate::ffi_catch((), || {
        // SAFETY: Caller guarantees null or exclusive live storage.
        if let Some(handle) = unsafe { handle.as_mut() } {
            let end = if dropped {
                DragEnd::Dropped
            } else {
                DragEnd::Returned
            };
            handle.0.end(end, now_ms);
        }
    })
}

/// Mark whether the drag started with the pointer still over its own stack
/// (see `DragOut::set_departing`).
/// # Safety
/// Handle is live and exclusive, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_drag_out_set_departing_v1(
    handle: *mut CapturesPreviewDragOut,
    departing: bool,
) {
    crate::ffi_catch((), || {
        // SAFETY: Caller guarantees null or exclusive live storage.
        if let Some(handle) = unsafe { handle.as_mut() } {
            handle.0.set_departing(departing);
        }
    })
}

/// The file came back over its own stack (`over`) or left it again (see
/// `DragOut::hover`). Returns whether the card is now hovering back over
/// its own stack.
/// # Safety
/// Handle is live and exclusive, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_drag_out_hover_v1(
    handle: *mut CapturesPreviewDragOut,
    over: bool,
    now_ms: f64,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Caller guarantees null or exclusive live storage.
        unsafe { handle.as_mut() }.is_some_and(|handle| handle.0.hover(over, now_ms))
    })
}

/// The pose at `now_ms`; returns whether the end has finished playing (the
/// card is back at rest, or gone with its slot closed). Null output or
/// handle returns true and writes nothing.
/// # Safety
/// Handle is live or null; output is writable or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_drag_out_pose_v1(
    handle: *const CapturesPreviewDragOut,
    now_ms: f64,
    output: *mut CapturesPreviewDragPose,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Caller guarantees null or live storage.
        let Some(handle) = (unsafe { handle.as_ref() }) else {
            return true;
        };
        if output.is_null() {
            return true;
        }
        // SAFETY: Validated writable output.
        unsafe { output.write(handle.0.pose(now_ms).into()) };
        handle.0.finished(now_ms)
    })
}

/// Whether the pose still changes at `now_ms` (see `DragOut::moving`).
/// Hosts may stop ticking while it holds, until hover_v1 or end_v1. Null
/// returns false.
/// # Safety
/// Handle is live or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_drag_out_moving_v1(
    handle: *const CapturesPreviewDragOut,
    now_ms: f64,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Caller guarantees null or live storage.
        unsafe { handle.as_ref() }.is_some_and(|handle| handle.0.moving(now_ms))
    })
}

/// How far a card older than a closing slot moves toward the anchored edge
/// (points, y down) for that slot's `slot` value.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_closing_shift_v1(slot: f64, top_anchor: bool) -> f64 {
    crate::ffi_catch(0.0, || preview_drag_style::closing_shift(slot, top_anchor))
}

/// A press that moved (dx, dy) points: 0 undecided, 1 reorder, 2 file drag.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_press_intent_v1(dx: f64, dy: f64, count: usize) -> u32 {
    crate::ffi_catch(0, || {
        match preview_drag_style::press_intent(dx, dy, count) {
            None => 0,
            Some(PressIntent::Reorder) => 1,
            Some(PressIntent::FileDrag) => 2,
        }
    })
}

/// Whether a reorder hands off to a file drag (see `reorder_escapes`).
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_reorder_escapes_v1(dx_outside: f64, beyond: f64) -> bool {
    crate::ffi_catch(false, || {
        preview_drag_style::reorder_escapes(dx_outside, beyond)
    })
}

/// Chronological slot nearest `pointer_y` in stack content (`drop_index`).
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_drop_index_v1(
    count: usize,
    pointer_y: f64,
    top_anchor: bool,
) -> usize {
    crate::ffi_catch(0, || {
        preview_drag_style::drop_index(count, pointer_y, top_anchor)
    })
}

/// Chronological slot a hovering file aims at relative to `current`
/// (`hover_drop_index`), with hysteresis so crossing the gap at the top of a
/// neighbouring card never flips slots prematurely.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_hover_drop_index_v1(
    count: usize,
    current: usize,
    pointer_y: f64,
    top_anchor: bool,
) -> usize {
    crate::ffi_catch(0, || {
        preview_drag_style::hover_drop_index(count, current, pointer_y, top_anchor)
    })
}

/// Opaque, single-owner reorder of one card. Calls must never overlap.
pub struct CapturesPreviewReorder(Reorder);

#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_reorder_new_v1(
    count: usize,
    from: usize,
    top_anchor: bool,
    now_ms: f64,
    reduced_motion: bool,
) -> *mut CapturesPreviewReorder {
    crate::ffi_catch(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(CapturesPreviewReorder(Reorder::new(
            count,
            from,
            top_anchor,
            now_ms,
            reduced_motion,
        ))))
    })
}

/// A card whose file was dropped back on its stack, already let go at `to`
/// (see `Reorder::landing`); free it like a reorder.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_reorder_landing_v1(
    count: usize,
    from: usize,
    to: usize,
    top_anchor: bool,
    now_ms: f64,
    reduced_motion: bool,
) -> *mut CapturesPreviewReorder {
    crate::ffi_catch(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(CapturesPreviewReorder(Reorder::landing(
            count,
            from,
            to,
            top_anchor,
            now_ms,
            reduced_motion,
        ))))
    })
}

/// A card whose file is back over its own stack, opening the slot it is
/// aimed at (see `Reorder::hovering`); free it like a reorder.
#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_reorder_hovering_v1(
    count: usize,
    from: usize,
    top_anchor: bool,
    now_ms: f64,
    reduced_motion: bool,
) -> *mut CapturesPreviewReorder {
    crate::ffi_catch(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(CapturesPreviewReorder(Reorder::hovering(
            count,
            from,
            top_anchor,
            now_ms,
            reduced_motion,
        ))))
    })
}

/// Where a hovering card would land now; its home slot once the file left
/// the stack (see `Reorder::aim`).
/// # Safety
/// Handle is live and exclusive, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_reorder_aim_v1(
    handle: *mut CapturesPreviewReorder,
    to: usize,
) {
    crate::ffi_catch((), || {
        // SAFETY: Caller guarantees null or exclusive live storage.
        if let Some(handle) = unsafe { handle.as_mut() } {
            handle.0.aim(to);
        }
    })
}

/// Take over an in-flight reorder (such as a cancelled direct carry still
/// gliding home) as a hovering file aimed at `to` without jumping cards
/// (see `Reorder::resume_hovering`).
/// # Safety
/// Handle is live and exclusive, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_reorder_resume_hover_v1(
    handle: *mut CapturesPreviewReorder,
    to: usize,
) {
    crate::ffi_catch((), || {
        // SAFETY: Caller guarantees null or exclusive live storage.
        if let Some(handle) = unsafe { handle.as_mut() } {
            handle.0.resume_hovering(to);
        }
    })
}

/// Current aimed chronological index (`Reorder::to`). Null returns 0.
/// # Safety
/// Handle is live or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_reorder_to_v1(
    handle: *const CapturesPreviewReorder,
) -> usize {
    crate::ffi_catch(0, || {
        // SAFETY: Caller guarantees null or live storage.
        unsafe { handle.as_ref() }.map_or(0, |handle| handle.0.to())
    })
}

/// Whether the reorder is an active file-drag hover (`Reorder::is_hovering`).
/// Null returns false.
/// # Safety
/// Handle is live or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_reorder_is_hovering_v1(
    handle: *const CapturesPreviewReorder,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Caller guarantees null or live storage.
        unsafe { handle.as_ref() }.is_some_and(|handle| handle.0.is_hovering())
    })
}

/// How much of its slot the carried card takes now (its drag-out pose's
/// `slot`, 1 for a plain carry), before each frame; the reorder then moves
/// the cards beyond that slot, so leave it out of `closing_shift_v1` while
/// the reorder runs (see `Reorder::set_slot`).
/// # Safety
/// Handle is live and exclusive, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_reorder_set_slot_v1(
    handle: *mut CapturesPreviewReorder,
    open: f64,
) {
    crate::ffi_catch((), || {
        // SAFETY: Caller guarantees null or exclusive live storage.
        if let Some(handle) = unsafe { handle.as_mut() } {
            handle.0.set_slot(open);
        }
    })
}

/// # Safety
/// A non-null handle must be live, uniquely owned and freed exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_reorder_free_v1(handle: *mut CapturesPreviewReorder) {
    crate::ffi_catch((), || {
        if !handle.is_null() {
            // SAFETY: The caller transfers the Box allocated by new, once.
            drop(unsafe { Box::from_raw(handle) });
        }
    })
}

/// The pointer moved `dy` points (y down) since the press.
/// # Safety
/// Handle is live and exclusive, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_reorder_pointer_v1(
    handle: *mut CapturesPreviewReorder,
    dy: f64,
) {
    crate::ffi_catch((), || {
        // SAFETY: Caller guarantees null or exclusive live storage.
        if let Some(handle) = unsafe { handle.as_mut() } {
            handle.0.pointer(dy);
        }
    })
}

/// Let go (`cancel` false) or give up (`cancel` true, as a hand-off to a
/// file drag does).
/// # Safety
/// Handle is live and exclusive, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_reorder_release_v1(
    handle: *mut CapturesPreviewReorder,
    cancel: bool,
    now_ms: f64,
) {
    crate::ffi_catch((), || {
        // SAFETY: Caller guarantees null or exclusive live storage.
        if let Some(handle) = unsafe { handle.as_mut() } {
            if cancel {
                handle.0.cancel(now_ms);
            } else {
                handle.0.drop(now_ms);
            }
        }
    })
}

/// Advance to `now_ms`: writes up to `capacity` visual y offsets (points,
/// chronological) and the carried card's lift (0…1), and returns whether
/// the reorder has settled; then commit `from → to` with
/// `captures_preview_stack_move_v1` and drop the offsets.
/// # Safety
/// Handle is live and exclusive or null; offsets is null or writable for
/// `capacity` doubles; the rest are null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_reorder_frame_v1(
    handle: *mut CapturesPreviewReorder,
    now_ms: f64,
    offsets: *mut f64,
    capacity: usize,
    lift: *mut f64,
    from: *mut usize,
    to: *mut usize,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Caller guarantees null or exclusive live storage.
        let Some(handle) = (unsafe { handle.as_mut() }) else {
            return true;
        };
        let (values, raised) = handle.0.frame(now_ms);
        // SAFETY: Caller guarantees each output is null or writable.
        unsafe {
            if !offsets.is_null() {
                for (i, value) in values.iter().take(capacity).enumerate() {
                    offsets.add(i).write(*value);
                }
            }
            if !lift.is_null() {
                lift.write(raised);
            }
            if !from.is_null() {
                from.write(handle.0.from());
            }
            if !to.is_null() {
                to.write(handle.0.to());
            }
        }
        handle.0.settled(now_ms)
    })
}

/// Whether a frame would still move anything (see `Reorder::moving`): only
/// a hovering reorder that has opened its slot holds still, until aim_v1,
/// set_slot_v1 or release_v1. Null returns false.
/// # Safety
/// Handle is live or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_preview_reorder_moving_v1(
    handle: *const CapturesPreviewReorder,
) -> bool {
    crate::ffi_catch(false, || {
        // SAFETY: Caller guarantees null or live storage.
        unsafe { handle.as_ref() }.is_some_and(|handle| handle.0.moving())
    })
}

/// Preferences' looping preview of a style (see `preview_drag_style::demo`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesPreviewDragDemo {
    pub card_tops: [f64; 3],
    pub card_left: f64,
    pub pose: CapturesPreviewDragPose,
    pub ghost_x: f64,
    pub ghost_y: f64,
    pub ghost_opacity: f64,
}

#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_drag_demo_v1(
    style: u32,
    elapsed_ms: f64,
    reduced_motion: bool,
) -> CapturesPreviewDragDemo {
    let demo = preview_drag_style::demo(drag_style(style), elapsed_ms, reduced_motion);
    CapturesPreviewDragDemo {
        card_tops: demo.card_tops,
        card_left: preview_drag_style::demo_card_left(),
        pose: demo.pose.into(),
        ghost_x: demo.ghost.0,
        ghost_y: demo.ghost.1,
        ghost_opacity: demo.ghost_opacity,
    }
}

/// The drag styles' drawing constants.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CapturesPreviewDragStyleMetrics {
    pub hairline_width: f64,
    pub hairline_opacity: f64,
    pub well_fill_opacity: f64,
    pub well_inner_shadow_blur: f64,
    pub well_inner_shadow_opacity: f64,
    pub glyph_diameter: f64,
    pub glyph_disc_opacity: f64,
    pub glyph_size: f64,
    pub glyph_stroke: f64,
    pub glyph_opacity: f64,
    pub reorder_lift_scale: f64,
    pub demo_width: f64,
    pub demo_height: f64,
    pub demo_card_width: f64,
    pub demo_card_height: f64,
    pub demo_loop_ms: f64,
}

#[unsafe(no_mangle)]
pub extern "C" fn captures_preview_drag_style_metrics_v1() -> CapturesPreviewDragStyleMetrics {
    use preview_drag_style as d;
    CapturesPreviewDragStyleMetrics {
        hairline_width: d::HAIRLINE_WIDTH,
        hairline_opacity: d::HAIRLINE_OPACITY,
        well_fill_opacity: d::WELL_FILL_OPACITY,
        well_inner_shadow_blur: d::WELL_INNER_SHADOW_BLUR,
        well_inner_shadow_opacity: d::WELL_INNER_SHADOW_OPACITY,
        glyph_diameter: d::GLYPH_DIAMETER,
        glyph_disc_opacity: d::GLYPH_DISC_OPACITY,
        glyph_size: d::GLYPH_SIZE,
        glyph_stroke: d::GLYPH_STROKE,
        glyph_opacity: d::GLYPH_OPACITY,
        reorder_lift_scale: d::REORDER_LIFT_SCALE,
        demo_width: d::DEMO_SIZE.0,
        demo_height: d::DEMO_SIZE.1,
        demo_card_width: d::DEMO_CARD.0,
        demo_card_height: d::DEMO_CARD.1,
        demo_loop_ms: d::DEMO_LOOP_MS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};

    #[test]
    fn warnings_dust_and_motion_tables_cross_the_abi() {
        // SAFETY: Static and owned NUL-terminated strings returned above.
        unsafe {
            assert!(captures_preview_card_warning_v1(false, true, false).is_null());
            assert_eq!(
                CStr::from_ptr(captures_preview_card_warning_v1(false, false, true)).to_str(),
                Ok("Not in History")
            );
            assert_eq!(
                CStr::from_ptr(captures_preview_card_warning_v1(false, true, true)).to_str(),
                Ok("Clipboard unavailable")
            );
            assert!(captures_preview_card_warning_v1(true, false, true).is_null());
            assert!(
                captures_preview_dust_particles_v1(f64::NAN, 160., 1., 1., 0., 0., 1).is_null()
            );
            let dust = captures_preview_dust_particles_v1(284., 160., 800., 600., 22.5, 22.5, 3);
            let parsed: serde_json::Value =
                serde_json::from_str(CStr::from_ptr(dust).to_str().unwrap()).unwrap();
            crate::captures_settings_free_v1(dust);
            assert_eq!(parsed.as_array().unwrap().len(), 198);
            assert!(parsed[0]["sourceLeft"].is_number() && parsed[0]["delayMs"].is_number());
            let tables = captures_preview_motion_tables_v1();
            let parsed: serde_json::Value =
                serde_json::from_str(CStr::from_ptr(tables).to_str().unwrap()).unwrap();
            crate::captures_settings_free_v1(tables);
            assert_eq!(parsed["exits"]["dismiss"]["hold_ms"], 1_030.);
        }
        assert_eq!(captures_preview_clear_delay_ms_v1(3, 0, false), 72.);
        assert_eq!(captures_preview_label_reveal_delay_ms_v1(1), 45.);
    }

    #[test]
    fn pile_pose_and_gravity_cross_the_abi() {
        let monitor = CapturesPreviewMonitor {
            work_x: 0,
            work_y: 25,
            work_width: 1440,
            work_height: 875,
            full_x: 0,
            full_y: 0,
            full_width: 1440,
            full_height: 900,
            scale_factor: 1.,
        };
        // SAFETY: Null or local aligned storage; the id is a static C string.
        unsafe {
            assert_eq!(captures_preview_gravity_v1(monitor, 3, null(), 0), 1.);
            assert_eq!(captures_preview_gravity_v1(monitor, 3, null(), 3), -1.);
            assert!(captures_preview_gravity_v1(monitor, 3, null(), 9).is_nan());
            let mut moved = CapturesPreviewOrigin {
                x: -7.,
                edge: -8.,
                anchor: 0,
            };
            let mut placement = 0;
            assert!(captures_preview_move_v1(
                monitor,
                2,
                9000.,
                -9000.,
                0,
                &mut moved,
                &mut placement
            ));
            assert_eq!(
                (moved.x, moved.edge, moved.anchor, placement),
                (1100., 25., 1, 3)
            );
            assert!(!captures_preview_move_v1(
                monitor,
                2,
                0.,
                0.,
                0,
                &mut moved,
                null_mut()
            ));
            assert!(!captures_preview_move_v1(
                monitor,
                2,
                f64::NAN,
                0.,
                0,
                &mut moved,
                &mut placement
            ));
            assert!(!captures_preview_move_v1(
                monitor,
                2,
                0.,
                0.,
                9,
                &mut moved,
                &mut placement
            ));
            assert_eq!(
                (moved.x, moved.edge, moved.anchor, placement),
                (1100., 25., 1, 3)
            );
            let low = CapturesPreviewOrigin {
                x: 0.,
                edge: 5_000.,
                anchor: 0,
            };
            assert_eq!(captures_preview_gravity_v1(monitor, 3, &low, 0), 1.);

            let mut pose = CapturesPreviewPilePose::default();
            assert!(!captures_preview_pile_pose_v1(
                null(),
                1,
                false,
                1.,
                false,
                &mut pose
            ));
            assert!(!captures_preview_pile_pose_v1(
                c"a".as_ptr(),
                1,
                false,
                1.,
                false,
                null_mut()
            ));
            assert!(captures_preview_pile_pose_v1(
                c"capture-1".as_ptr(),
                1,
                false,
                0.,
                false,
                &mut pose
            ));
            let expected = preview::collapsed_card_pose("capture-1", 1, false, 0., false);
            assert_eq!(pose.rotation_deg, expected.rotation_deg);
            assert_eq!(
                (pose.dx, pose.dy, pose.slot_dy),
                (expected.dx, expected.dy, expected.slot_dy)
            );
            assert_eq!(
                (pose.scale_x, pose.scale_y),
                (expected.scale_x, expected.scale_y)
            );
            let mut projection = [0.0; 9];
            assert!(!captures_preview_pile_projection_v1(
                null(),
                1,
                false,
                0.,
                false,
                &mut projection
            ));
            assert!(!captures_preview_pile_projection_v1(
                c"a".as_ptr(),
                1,
                false,
                0.,
                false,
                null_mut()
            ));
            assert!(captures_preview_pile_projection_v1(
                c"capture-1".as_ptr(),
                1,
                false,
                0.,
                false,
                &mut projection
            ));
            assert_eq!(projection, expected.projection);
            assert_eq!(
                captures_preview_pile_media_blur_v1(3, true),
                preview::collapsed_media_blur(3, true)
            );
            let extents = captures_preview_pile_hit_extents_v1(6, true, 1., false);
            assert_eq!(
                (extents.above, extents.below),
                preview::collapsed_hit_target_extents(6, true, 1., false)
            );
            assert_eq!(captures_preview_fan_delay_ms_v1(0, false), 0.);
            assert_eq!(
                captures_preview_fan_delay_ms_v1(2, false),
                preview::stack_pose_depth(2.) * 16.
            );
            assert_eq!(captures_preview_fan_delay_ms_v1(2, true), 32.);
            let mut sway = CapturesDragSway::default();
            assert!(!captures_preview_drag_sway_tick_v1(
                &mut sway, 40., 0., 16., false
            ));
            assert!(sway.drive_x < 0.);
            assert!(captures_preview_drag_sway_tick_v1(
                null_mut(),
                1.,
                1.,
                16.,
                false
            ));
            let mut leaned = CapturesPreviewPilePose::default();
            let mut projection = [0.; 9];
            assert!(captures_preview_pile_sway_pose_v1(
                c"capture-1".as_ptr(),
                2,
                1.,
                false,
                -3.,
                1.,
                &mut leaned,
                &mut projection
            ));
            let expected = preview::collapsed_card_sway_pose("capture-1", 2, 1., false, (-3., 1.));
            assert_eq!((leaned.dx, leaned.slot_dy), (expected.dx, expected.slot_dy));
            assert_eq!(projection, expected.projection);
        }
    }

    #[test]
    fn overflow_cues_cross_the_abi() {
        assert_eq!(captures_preview_overflow_v1(0., 500., 600.), 0);
        assert_eq!(
            captures_preview_overflow_v1(0., 1_000., 600.),
            CAPTURES_PREVIEW_OVERFLOW_BELOW
        );
        assert_eq!(
            captures_preview_overflow_v1(200., 1_000., 600.),
            CAPTURES_PREVIEW_OVERFLOW_ABOVE | CAPTURES_PREVIEW_OVERFLOW_BELOW
        );
        assert_eq!(
            captures_preview_scroll_target_v1(400., 1_000., 600., -1),
            224.
        );
        // SAFETY: The export returns static NUL-terminated UTF-8.
        unsafe {
            for (above, top, expected) in [
                (true, false, "Show older captures"),
                (false, false, "Show newer captures"),
                (true, true, "Show newer captures"),
                (false, true, "Show older captures"),
            ] {
                let label = captures_preview_overflow_label_v1(above, top);
                assert_eq!(CStr::from_ptr(label).to_str(), Ok(expected));
            }
        }
    }

    #[test]
    fn editor_presence_and_copy_cross_the_abi() {
        let mut presence = CapturesEditorPresence::default();
        // SAFETY: A local, aligned, exclusive value; null is documented as ignored.
        unsafe {
            assert!(!captures_preview_editor_presence_update_v1(
                std::ptr::null_mut(),
                true,
                0.,
                false
            ));
            assert!(captures_preview_editor_presence_update_v1(
                &mut presence,
                true,
                10.,
                false
            ));
            assert_eq!(presence.phase, CAPTURES_EDITOR_PHASE_PRESENT);
            assert_eq!(
                captures_preview_editor_presence_next_v1(presence, 20., false),
                -1.
            );
            assert!(captures_preview_editor_presence_update_v1(
                &mut presence,
                false,
                100.,
                false
            ));
            assert_eq!(presence.phase, CAPTURES_EDITOR_PHASE_LEAVING);
            assert_eq!(
                captures_preview_editor_presence_next_v1(presence, 200., false),
                450.
            );
            assert!(captures_preview_editor_presence_update_v1(
                &mut presence,
                false,
                650.,
                false
            ));
            assert_eq!(presence.phase, CAPTURES_EDITOR_PHASE_LINGERING);
            assert_eq!(presence.since_ms, 650.);
        }
        // SAFETY: The export returns static NUL-terminated UTF-8.
        unsafe {
            for (phase, hovered, just_opened, expected) in [
                (CAPTURES_EDITOR_PHASE_IDLE, true, false, "Edit"),
                (CAPTURES_EDITOR_PHASE_LINGERING, false, false, "Edit"),
                (CAPTURES_EDITOR_PHASE_PRESENT, false, false, "In editor"),
                (CAPTURES_EDITOR_PHASE_PRESENT, true, false, "Show in editor"),
                (CAPTURES_EDITOR_PHASE_PRESENT, true, true, "In editor"),
            ] {
                let label = captures_preview_editor_label_v1(phase, hovered, just_opened);
                assert_eq!(CStr::from_ptr(label).to_str(), Ok(expected));
            }
        }
        assert_eq!(captures_preview_editor_pill_width_v1(40., 60.), 94.);
    }

    #[test]
    fn hover_lock_tooltips_and_media_cross_the_abi() {
        let mut lock = CapturesCardHoverLock::default();
        // SAFETY: A local, aligned, exclusive value.
        unsafe {
            assert!(captures_preview_hover_lock_v1(
                &mut lock,
                CAPTURES_HOVER_LOCK_LOCK,
                0.,
                0.
            ));
            assert!(captures_preview_hover_lock_v1(
                &mut lock,
                CAPTURES_HOVER_LOCK_POINTER,
                30.,
                40.
            ));
            assert!(lock.has_origin && lock.origin_x == 30. && lock.origin_y == 40.);
            assert!(captures_preview_hover_lock_v1(
                &mut lock,
                CAPTURES_HOVER_LOCK_POINTER,
                32.,
                40.
            ));
            assert!(!captures_preview_hover_lock_v1(
                &mut lock,
                CAPTURES_HOVER_LOCK_POINTER,
                34.,
                40.
            ));
            assert_eq!(lock, CapturesCardHoverLock::default());
            captures_preview_hover_lock_v1(&mut lock, CAPTURES_HOVER_LOCK_LOCK, 0., 0.);
            assert!(!captures_preview_hover_lock_v1(
                &mut lock,
                CAPTURES_HOVER_LOCK_POINTER_OUTSIDE,
                0.,
                0.
            ));
        }
        let frame = captures_preview_icon_tooltip_frame_v1(
            crate::tray_notice::CapturesTrayNoticeRect {
                x: 8.,
                y: 8.,
                width: 28.,
                height: 28.,
            },
            30.,
            12.,
            false,
            1.,
        );
        assert_eq!(
            (frame.x, frame.y, frame.width, frame.height),
            (0., 42., 44., 20.)
        );
        let media = captures_preview_hover_media_v1();
        assert_eq!(
            (media.blur, media.brightness, media.scale),
            (2., 0.5, 1.015)
        );
        for (hovered, pressed, y, scale, brightness) in [
            (false, false, 0., 1., 1.),
            (true, false, -1., 1., 1.12),
            (true, true, 1., 0.97, 1.12),
            (false, true, 1., 0.97, 1.),
        ] {
            for enabled in [true, false] {
                let feedback = captures_preview_main_action_feedback_v1(hovered, pressed, enabled);
                assert_eq!(
                    (
                        feedback.translate_y,
                        feedback.scale,
                        feedback.brightness,
                        feedback.opacity
                    ),
                    (y, scale, brightness, if enabled { 1. } else { 0.7 })
                );
            }
        }
    }

    #[test]
    fn card_metadata_crosses_the_abi_as_owned_utf8() {
        let value = captures_preview_card_metadata_v1(245_760);
        assert!(!value.is_null());
        // SAFETY: The export returns an owned NUL-terminated string that is
        // read, then freed exactly once through the documented free function.
        unsafe {
            assert_eq!(
                CStr::from_ptr(value).to_str(),
                Ok(if cfg!(target_os = "windows") {
                    "240 KB"
                } else {
                    "246 KB"
                })
            );
            crate::captures_settings_free_v1(value);
        }
    }

    #[test]
    fn stack_membership_poses_and_borrowed_utf8_cross_the_abi() {
        let stack = captures_preview_stack_new_v1();
        // SAFETY: Sequential access to one owned handle, valid C strings/local
        // outputs; borrowed bytes are copied before membership is mutated.
        unsafe {
            assert!(!captures_preview_stack_insert_v1(stack, null()));
            assert!(!captures_preview_stack_insert_v1(stack, c"\xff".as_ptr()));
            assert!(!captures_preview_stack_insert_v1(stack, c"".as_ptr()));
            assert!(captures_preview_stack_insert_v1(stack, c"古い".as_ptr()));
            assert!(captures_preview_stack_insert_v1(stack, c"new".as_ptr()));
            assert!(!captures_preview_stack_insert_v1(stack, c"古い".as_ptr()));
            assert!(captures_preview_stack_remove_v1(stack, c"古い".as_ptr()));
            assert!(captures_preview_stack_restore_v1(
                stack,
                c"古い".as_ptr(),
                0
            ));
            assert!(!captures_preview_stack_restore_v1(
                stack,
                c"古い".as_ptr(),
                0
            ));
            assert!(!captures_preview_stack_restore_v1(stack, null(), 0));
            assert_eq!(captures_preview_stack_count_v1(stack), 2);
            assert_eq!(captures_preview_stack_height_v1(stack), 416.);
            let mut id = CapturesPreviewID {
                data: null(),
                length: 0,
            };
            assert!(captures_preview_stack_id_v1(stack, 0, &mut id));
            assert_eq!(
                std::slice::from_raw_parts(id.data, id.length),
                "古い".as_bytes()
            );
            let copied = std::slice::from_raw_parts(id.data, id.length).to_vec();
            let mut card = CapturesPreviewCardLayout::default();
            assert!(captures_preview_stack_card_v1(stack, 0, true, &mut card));
            assert_eq!(
                card,
                CapturesPreviewCardLayout {
                    y: 228.,
                    depth: 1,
                    interactive: true
                }
            );
            assert!(captures_preview_stack_set_collapsed_v1(stack, true));
            assert!(captures_preview_stack_collapsed_v1(stack));
            assert!(captures_preview_stack_card_v1(stack, 0, false, &mut card));
            assert!(!card.interactive);
            let rest_y = card.y;
            assert!(captures_preview_stack_card_v2(
                stack, 0, false, true, &mut card
            ));
            assert!(card.y < rest_y);
            assert!(!card.interactive);
            assert!(captures_preview_stack_insert_v1(
                stack,
                c"incoming".as_ptr()
            ));
            assert!(captures_preview_stack_collapsed_v1(stack));
            assert!(captures_preview_stack_remove_v1(stack, c"古い".as_ptr()));
            assert!(captures_preview_stack_remove_v1(stack, c"new".as_ptr()));
            assert!(!captures_preview_stack_remove_v1(stack, c"new".as_ptr()));
            assert_eq!(copied, "古い".as_bytes());
            assert_eq!(captures_preview_stack_count_v1(stack), 1);
            assert!(captures_preview_stack_remove_v1(
                stack,
                c"incoming".as_ptr()
            ));
            assert!(!captures_preview_stack_collapsed_v1(stack));
            captures_preview_stack_free_v1(stack);
        }
    }

    #[test]
    fn invalid_stack_queries_preserve_outputs() {
        let stack = captures_preview_stack_new_v1();
        let sentinel = CapturesPreviewCardLayout {
            y: 999.,
            depth: 7,
            interactive: true,
        };
        let mut card = sentinel;
        let mut id = CapturesPreviewID {
            data: null(),
            length: 42,
        };
        // SAFETY: Nulls are explicitly permitted; locals and owned handle valid.
        unsafe {
            assert!(!captures_preview_stack_card_v1(stack, 0, false, &mut card));
            assert!(!captures_preview_stack_card_v1(null(), 0, false, &mut card));
            assert!(!captures_preview_stack_card_v1(stack, 0, false, null_mut()));
            assert_eq!(card, sentinel);
            assert!(!captures_preview_stack_id_v1(stack, 0, &mut id));
            assert!(!captures_preview_stack_id_v1(null(), 0, &mut id));
            assert_eq!(id.length, 42);
            assert!(id.data.is_null());
            assert!(!captures_preview_stack_set_collapsed_v1(null_mut(), true));
            assert!(!captures_preview_stack_collapsed_v1(null()));
            assert_eq!(captures_preview_stack_count_v1(null()), 0);
            captures_preview_stack_free_v1(stack);
            captures_preview_stack_free_v1(null_mut());
        }
    }

    fn monitor() -> CapturesPreviewMonitor {
        CapturesPreviewMonitor {
            work_x: -2400,
            work_y: 120,
            work_width: 2400,
            work_height: 1500,
            full_x: -2400,
            full_y: 40,
            full_width: 2400,
            full_height: 1660,
            scale_factor: 2.,
        }
    }

    #[test]
    fn asymmetric_monitor_corners_and_dragged_origin_cross_the_abi() {
        let mut out = CapturesPreviewGeometry::default();
        // Independent expectations: work rect (-1200,60,1200,750), 12 gap, 240 high.
        for (placement, x, y, anchor) in [
            (0, -1200., 558., 0),
            (1, -340., 558., 0),
            (2, -1200., 72., 1),
            (3, -340., 72., 1),
        ] {
            // SAFETY: Output is local aligned writable storage; origin is null.
            assert!(unsafe {
                captures_preview_geometry_v1(monitor(), 1, false, null(), placement, &mut out)
            });
            assert_eq!(
                out,
                CapturesPreviewGeometry {
                    x,
                    y,
                    width: 340.,
                    height: 240.,
                    card_height: 160.,
                    padding: 28.,
                    control_gutter: 52.,
                    anchor
                }
            );
        }
        let origin = CapturesPreviewOrigin {
            x: -700.,
            edge: 480.,
            anchor: 0,
        };
        // SAFETY: Both pointers refer to valid local values.
        assert!(unsafe { captures_preview_geometry_v1(monitor(), 1, false, &origin, 2, &mut out) });
        assert_eq!((out.x, out.y, out.anchor), (-700., 240., 0));
        for (collapsed, height, anchor) in [(false, 416., 1), (true, 264., 0)] {
            // SAFETY: Output is valid, origin is null. Two cards distinguish
            // count forwarding; a collapsed frame has its own bottom anchor.
            assert!(unsafe {
                captures_preview_geometry_v1(monitor(), 2, collapsed, null(), 3, &mut out)
            });
            assert_eq!(
                (out.x, out.y, out.height, out.anchor),
                (-340., 72., height, anchor)
            );
        }
        // Same rect with no reserved bottom triggers the shared auto-hide reserve (48).
        let monitor = CapturesPreviewMonitor {
            full_height: 1580,
            ..monitor()
        };
        // SAFETY: Output is valid, origin is null.
        assert!(unsafe { captures_preview_geometry_v1(monitor, 1, false, null(), 0, &mut out) });
        assert_eq!(out.y, 510.);
    }

    #[test]
    fn invalid_geometry_leaves_output_unchanged() {
        let sentinel = CapturesPreviewGeometry {
            x: 917.,
            ..Default::default()
        };
        let mut out = sentinel;
        for monitor in [
            CapturesPreviewMonitor {
                scale_factor: f64::NAN,
                ..monitor()
            },
            CapturesPreviewMonitor {
                scale_factor: 0.,
                ..monitor()
            },
            CapturesPreviewMonitor {
                work_height: 0,
                ..monitor()
            },
        ] {
            // SAFETY: Local output is writable and origin is null.
            assert!(!unsafe {
                captures_preview_geometry_v1(monitor, 1, false, null(), 0, &mut out)
            });
            assert_eq!(out, sentinel);
        }
        for origin in [
            CapturesPreviewOrigin {
                x: 1.,
                edge: 2.,
                anchor: 2,
            },
            CapturesPreviewOrigin {
                x: f64::INFINITY,
                edge: 2.,
                anchor: 0,
            },
        ] {
            // SAFETY: Both pointers are valid locals.
            assert!(!unsafe {
                captures_preview_geometry_v1(monitor(), 1, false, &origin, 0, &mut out)
            });
            assert_eq!(out, sentinel);
        }
        // SAFETY: Null output is rejected; other output is valid local storage.
        unsafe {
            assert!(!captures_preview_geometry_v1(
                monitor(),
                1,
                false,
                null(),
                0,
                null_mut()
            ));
            assert!(!captures_preview_geometry_v1(
                monitor(),
                1,
                false,
                null(),
                4,
                &mut out
            ));
        }
        assert_eq!(out, sentinel);
    }

    #[test]
    fn stale_artifacts_and_cancellation_cannot_restore_a_newer_capture() {
        let handle = captures_preview_visibility_new_v1();
        // SAFETY: A single owner uses the live handle sequentially and frees once;
        // string literals and output locals remain valid through every call.
        unsafe {
            let mut first = 99;
            assert!(!captures_preview_begin_v1(handle, null_mut()));
            assert!(captures_preview_visible_v1(handle, 1, true, false));
            assert!(captures_preview_begin_v1(handle, &mut first));
            assert_eq!(first, 1);
            let mut second = 123;
            assert!(!captures_preview_begin_v1(handle, &mut second));
            assert_eq!(second, 123);
            assert!(!captures_preview_visible_v1(handle, 1, true, false));
            assert!(captures_preview_visible_v1(handle, 1, true, true));
            assert!(!captures_preview_visible_v1(handle, 1, false, true));
            assert!(!captures_preview_visible_v1(handle, 0, true, true));
            assert!(!captures_preview_wait_v1(handle, first, null()));
            assert!(!captures_preview_wait_v1(handle, first, c"\xff".as_ptr()));
            assert!(captures_preview_wait_v1(handle, first, c"old".as_ptr()));
            assert!(captures_preview_begin_v1(handle, &mut second));
            assert!(!captures_preview_restore_v1(handle, first));
            assert!(!captures_preview_wait_v1(handle, first, c"old".as_ptr()));
            assert!(!captures_preview_ready_v1(handle, c"old".as_ptr()));
            assert!(!captures_preview_stop_waiting_v1(handle));
            assert!(captures_preview_wait_v1(handle, second, c"new".as_ptr()));
            assert!(captures_preview_capture_ui_v1(handle, true));
            assert!(captures_preview_ready_v1(handle, c"new".as_ptr()));
            assert!(!captures_preview_visible_v1(handle, 1, true, false));
            assert!(captures_preview_capture_ui_v1(handle, false));
            assert!(captures_preview_visible_v1(handle, 1, true, false));
            assert!(captures_preview_begin_v1(handle, &mut second));
            assert!(captures_preview_restore_v1(handle, second));
            assert!(!captures_preview_restore_v1(handle, second));
            assert!(captures_preview_begin_v1(handle, &mut second));
            assert!(captures_preview_wait_v1(
                handle,
                second,
                c"bad-decode".as_ptr()
            ));
            assert!(captures_preview_stop_waiting_v1(handle));
            assert!(!captures_preview_ready_v1(handle, c"bad-decode".as_ptr()));
            assert!(captures_preview_visible_v1(handle, 1, true, false));
            captures_preview_visibility_free_v1(handle);
            captures_preview_visibility_free_v1(null_mut());
            assert!(!captures_preview_visible_v1(null(), 1, true, true));
            assert!(!captures_preview_begin_v1(null_mut(), &mut second));
        }
    }

    #[test]
    fn drag_styles_and_reorders_round_trip_through_the_abi() {
        unsafe {
            // Dock (1): away, then a return plays out and finishes at rest.
            let drag = captures_preview_drag_out_new_v1(1, 0., false);
            captures_preview_drag_out_set_departing_v1(drag, true);
            assert!(!captures_preview_drag_out_hover_v1(drag, true, 20.));
            assert!(!captures_preview_drag_out_hover_v1(drag, false, 60.));
            let mut pose = CapturesPreviewDragPose::default();
            // It moves while it leaves, holds once away, and moves again
            // once it ends.
            assert!(captures_preview_drag_out_moving_v1(drag, 100.));
            assert!(!captures_preview_drag_out_pose_v1(drag, 1_000., &mut pose));
            assert_eq!((pose.opacity, pose.slot), (0., 0.));
            assert!(!captures_preview_drag_out_moving_v1(drag, 1_000.));
            assert!(captures_preview_drag_out_hover_v1(drag, true, 1_000.));
            assert!(!captures_preview_drag_out_hover_v1(drag, false, 2_000.));
            captures_preview_drag_out_end_v1(drag, false, 3_000.);
            assert!(captures_preview_drag_out_moving_v1(drag, 3_000.));
            assert!(!captures_preview_drag_out_moving_v1(null(), 3_000.));
            assert!(captures_preview_drag_out_pose_v1(drag, 7_000., &mut pose));
            assert_eq!(pose, CardPose::REST.into());
            captures_preview_drag_out_free_v1(drag);
            captures_preview_drag_out_set_departing_v1(null_mut(), true);
            assert!(!captures_preview_drag_out_hover_v1(null_mut(), true, 0.));
            // Unknown styles are the dock, the default.
            let unknown = captures_preview_drag_out_new_v1(99, 0., true);
            captures_preview_drag_out_pose_v1(unknown, 0., &mut pose);
            assert!(pose.media_blur == 0. && pose.slot == 0.);
            captures_preview_drag_out_free_v1(unknown);
            // A file dropped back on the stack lands at 2 without a lift.
            let landing = captures_preview_reorder_landing_v1(3, 0, 2, false, 0., true);
            let (mut offsets, mut lift, mut from, mut to) = ([9.; 3], 9., 9, 9);
            assert!(captures_preview_reorder_frame_v1(
                landing,
                0.,
                offsets.as_mut_ptr(),
                3,
                &mut lift,
                &mut from,
                &mut to,
            ));
            assert_eq!((lift, from, to), (0., 0, 2));
            assert_eq!(offsets[1], -preview_drag_style::SLOT_PITCH);
            captures_preview_reorder_free_v1(landing);
            assert!(captures_preview_drag_out_pose_v1(null_mut(), 0., &mut pose));

            let reorder = captures_preview_reorder_new_v1(3, 0, false, 0., true);
            captures_preview_reorder_pointer_v1(reorder, 400.);
            let (mut offsets, mut lift, mut from, mut to) = ([9.; 3], 0., 9, 9);
            assert!(!captures_preview_reorder_frame_v1(
                reorder,
                16.,
                offsets.as_mut_ptr(),
                3,
                &mut lift,
                &mut from,
                &mut to
            ));
            assert_eq!((from, to, lift), (0, 2, 1.));
            assert_eq!(offsets[1], -preview_drag_style::SLOT_PITCH);
            assert!(captures_preview_reorder_moving_v1(reorder));
            assert!(!captures_preview_reorder_is_hovering_v1(reorder));
            assert_eq!(captures_preview_reorder_to_v1(reorder), 2);
            captures_preview_reorder_release_v1(reorder, true, 32.);
            captures_preview_reorder_resume_hover_v1(reorder, 1);
            assert!(captures_preview_reorder_is_hovering_v1(reorder));
            assert_eq!(captures_preview_reorder_to_v1(reorder), 1);
            captures_preview_reorder_release_v1(reorder, false, 32.);
            assert!(captures_preview_reorder_frame_v1(
                reorder,
                32.,
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut()
            ));
            captures_preview_reorder_free_v1(reorder);
            assert!(!captures_preview_reorder_is_hovering_v1(null()));
            assert_eq!(captures_preview_reorder_to_v1(null()), 0);
        }
        assert_eq!(captures_preview_drop_index_v1(2, 284., false), 1);
        assert_eq!(captures_preview_hover_drop_index_v1(2, 0, 204., false), 0);
        assert_eq!(captures_preview_hover_drop_index_v1(2, 0, 284., false), 1);
        assert_eq!(captures_preview_press_intent_v1(0., 8., 3), 1);
        assert_eq!(captures_preview_press_intent_v1(8., 0., 3), 2);
        assert_eq!(captures_preview_press_intent_v1(1., 1., 3), 0);
        assert_eq!(
            captures_preview_closing_shift_v1(0., true),
            -preview_drag_style::SLOT_PITCH
        );
        let demo = captures_preview_drag_demo_v1(2, 1_000., false);
        assert!(demo.ghost_opacity > 0. && demo.pose.glyph > 0.);
        assert!(captures_preview_drag_style_metrics_v1().demo_loop_ms > 0.);
    }
}
