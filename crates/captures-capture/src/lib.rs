#![deny(unsafe_code)]

mod backend;
mod cursor;
mod error;
mod geometry;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos;
mod model;
#[cfg(target_os = "linux")]
mod portal;
mod window;
#[cfg(any(target_os = "windows", test))]
#[allow(unsafe_code)]
mod windows_cursor;
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod windows_grab;
#[cfg(target_os = "linux")]
mod x11;

pub use backend::XcapBackend;
#[cfg(target_os = "windows")]
pub use cursor::forget_pointer_cursor_images;
pub use cursor::{
    CursorImage, CursorPatch, PointerCursor, draw_frozen_capture_cursor, overlay_pointer_cursor,
    overlay_pointer_cursor_in_crop, overlay_pointer_cursor_on_window, pointer_cursor,
    pointer_cursor_image, pointer_position, screenshot_pointer_scale,
};
pub use error::{CaptureError, CaptureResult};
pub use geometry::{LogicalRect, PhysicalRect};
pub use model::{CaptureMode, DisplayDescriptor, DisplayFrame, WindowDescriptor};
#[cfg(target_os = "linux")]
pub use portal::portal_screenshot;
#[cfg(target_os = "macos")]
pub use window::macos_window_is_capture_overlay;
pub use window::{
    RECORDING_REGION_INDICATOR_TITLE, WindowPickRole, WindowSelectionTargets, capture_buffer_scale,
    classify_windows_for_display, image_is_effectively_blank,
    macos_window_corner_radius_for_major_version, mask_macos_window_corners,
    refine_window_chrome_from_snapshot, resolve_window_capture, window_display_crop_is_safe,
    window_is_capturable, window_physical_rect, window_pick_role,
    windows_window_is_capture_overlay,
};
#[cfg(target_os = "windows")]
pub use windows_grab::share_device;
#[cfg(target_os = "linux")]
pub use x11::X11OutputGrabber;
