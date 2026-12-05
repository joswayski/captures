use image::RgbaImage;
use xcap::{Monitor, Window};

use crate::{
    error::{CaptureError, CaptureResult},
    model::{DisplayDescriptor, DisplayFrame, WindowDescriptor},
};

#[derive(Default)]
pub struct XcapBackend;

impl XcapBackend {
    pub fn ensure_permission(&self, request_access: bool) -> CaptureResult<()> {
        #[cfg(target_os = "macos")]
        {
            let access = core_graphics::access::ScreenCaptureAccess;
            if !access.preflight() {
                if request_access {
                    if access.request() {
                        return Ok(());
                    }
                    return Err(CaptureError::PermissionRequestStarted);
                }
                return Err(CaptureError::PermissionDenied);
            }
        }

        #[cfg(not(target_os = "macos"))]
        let _ = request_access;

        Ok(())
    }

    pub fn displays(&self) -> CaptureResult<Vec<DisplayDescriptor>> {
        self.displays_with_refresh_rates()
            .map(|items| items.into_iter().map(|(display, _)| display).collect())
    }

    /// Enumerates displays and their refresh rates from a single `Monitor::all()`
    /// call so callers probing all displays avoid O(N²) monitor enumerations.
    pub fn displays_with_refresh_rates(
        &self,
    ) -> CaptureResult<Vec<(DisplayDescriptor, Option<f64>)>> {
        Monitor::all()
            .map_err(|error| CaptureError::Backend(error.to_string()))?
            .into_iter()
            .map(|monitor| {
                let refresh_rate_hz = Self::monitor_refresh_rate_hz(&monitor);
                let descriptor = DisplayDescriptor {
                    id: monitor
                        .id()
                        .map_err(|error| CaptureError::Backend(error.to_string()))?
                        .to_string(),
                    name: monitor
                        .friendly_name()
                        .map_err(|error| CaptureError::Backend(error.to_string()))?,
                    x: monitor
                        .x()
                        .map_err(|error| CaptureError::Backend(error.to_string()))?,
                    y: monitor
                        .y()
                        .map_err(|error| CaptureError::Backend(error.to_string()))?,
                    width: monitor
                        .width()
                        .map_err(|error| CaptureError::Backend(error.to_string()))?,
                    height: monitor
                        .height()
                        .map_err(|error| CaptureError::Backend(error.to_string()))?,
                    scale_factor: f64::from(
                        monitor
                            .scale_factor()
                            .map_err(|error| CaptureError::Backend(error.to_string()))?,
                    ),
                    is_primary: monitor
                        .is_primary()
                        .map_err(|error| CaptureError::Backend(error.to_string()))?,
                };
                Ok((descriptor, refresh_rate_hz))
            })
            .collect()
    }

    fn monitor_refresh_rate_hz(monitor: &Monitor) -> Option<f64> {
        let rate = monitor.frequency().ok().map(f64::from);
        #[cfg(target_os = "macos")]
        if rate.is_none_or(|hz| hz < 1.0) {
            return crate::macos::nominal_refresh_rate(monitor.id().ok()?);
        }
        rate.filter(|hz| *hz >= 1.0)
    }

    /// The display's current refresh rate in Hz, or `None` when the platform
    /// reports none. Some macOS built-in panels report 0 Hz through the
    /// display mode; Core Video's nominal period covers those.
    pub fn refresh_rate_hz(&self, id: &str) -> Option<f64> {
        Self::monitor_refresh_rate_hz(&Self::find_monitor(id).ok()?)
    }

    /// The fastest refresh rate among the displays, for sources such as a
    /// ScreenCast portal stream that do not say which display they show.
    pub fn max_refresh_rate_hz(&self) -> Option<f64> {
        Monitor::all()
            .ok()?
            .iter()
            .filter_map(Self::monitor_refresh_rate_hz)
            .reduce(f64::max)
    }

    pub fn capture_display(&self, id: &str) -> CaptureResult<DisplayFrame> {
        let monitor = Self::find_monitor(id)?;
        capture_monitor(&monitor)
    }

    /// The display under a desktop point from [`crate::pointer_position`],
    /// using the same monitor lookup as [`Self::capture_display_at_point`].
    /// Shortcut and tray captures start on this display, not a remembered one.
    pub fn display_id_at_point(&self, point: (i32, i32)) -> Option<String> {
        Monitor::from_point(point.0, point.1)
            .ok()?
            .id()
            .ok()
            .map(|id| id.to_string())
    }

    /// Capture the display containing `point` without enumerating every display first.
    /// Falls back to the primary display when the pointer position is unavailable.
    pub fn capture_display_at_point(
        &self,
        point: Option<(i32, i32)>,
    ) -> CaptureResult<DisplayFrame> {
        let monitor = point
            .and_then(|(x, y)| Monitor::from_point(x, y).ok())
            .map_or_else(Self::default_monitor, Ok)?;
        capture_monitor(&monitor)
    }

    pub fn windows(&self) -> CaptureResult<Vec<WindowDescriptor>> {
        #[cfg(target_os = "linux")]
        if wayland_without_x11() {
            return Err(CaptureError::Unsupported);
        }

        #[cfg(target_os = "linux")]
        let monitors: Vec<crate::x11::MonitorRecord> = Monitor::all()
            .map_err(|error| CaptureError::Backend(error.to_string()))?
            .iter()
            .filter_map(crate::x11::MonitorRecord::read)
            .collect();

        #[cfg(not(target_os = "linux"))]
        let monitor_bounds: Vec<(u32, i32, i32, i32, i32)> = Monitor::all()
            .ok()
            .map(|list| {
                list.iter()
                    .filter_map(|monitor| {
                        let id = monitor.id().ok()?;
                        let mx = monitor.x().ok()?;
                        let my = monitor.y().ok()?;
                        let mw = i32::try_from(monitor.width().ok()?).ok()?;
                        let mh = i32::try_from(monitor.height().ok()?).ok()?;
                        Some((id, mx, my, mx.saturating_add(mw), my.saturating_add(mh)))
                    })
                    .collect()
            })
            .unwrap_or_default();

        #[cfg(target_os = "macos")]
        let native_windows = crate::macos::windows();
        #[cfg(target_os = "linux")]
        let native_windows = crate::x11::windows().map_err(CaptureError::Backend)?;
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let native_windows =
            Window::all().map_err(|error| CaptureError::Backend(error.to_string()))?;
        let fallback_front = i32::try_from(native_windows.len()).unwrap_or(i32::MAX);
        let mut windows = native_windows
            .into_iter()
            .enumerate()
            .filter_map(|(index, window)| {
                let is_minimized = window.is_minimized().ok()?;
                if is_minimized {
                    return None;
                }

                let x = window.x().ok()?;
                let y = window.y().ok()?;
                let width = window.width().ok()?;
                let height = window.height().ok()?;
                if width == 0 || height == 0 {
                    return None;
                }

                #[cfg(target_os = "linux")]
                let (x, y, width, height, display_id) =
                    linux_window_geometry(&monitors, x, y, width, height)?;
                // The top-left corner names the display, as before. A window
                // whose top-left corner is off every display (dragged past the
                // left or top edge) falls back to its centre and then its other
                // corners, so its visible part stays a target.
                #[cfg(not(target_os = "linux"))]
                let display_id = {
                    let (w, h) = (
                        i32::try_from(width).unwrap_or(i32::MAX),
                        i32::try_from(height).unwrap_or(i32::MAX),
                    );
                    let (right, bottom) = (x.saturating_add(w - 1), y.saturating_add(h - 1));
                    let probes = [
                        (x, y),
                        (x.saturating_add(w / 2), y.saturating_add(h / 2)),
                        (right, y),
                        (x, bottom),
                        (right, bottom),
                    ];
                    if !monitor_bounds.is_empty() {
                        probes.into_iter().find_map(|(px, py)| {
                            monitor_bounds
                                .iter()
                                .find(|(_, mx, my, mr, mb)| {
                                    px >= *mx && px < *mr && py >= *my && py < *mb
                                })
                                .map(|(id, ..)| *id)
                        })?
                    } else {
                        probes
                            .into_iter()
                            .find_map(|(px, py)| Monitor::from_point(px, py).ok())?
                            .id()
                            .ok()?
                    }
                };

                let fallback_z =
                    fallback_front.saturating_sub(i32::try_from(index).unwrap_or(i32::MAX));
                Some(Ok(WindowDescriptor {
                    id: window.id().ok()?.to_string(),
                    title: window.title().ok()?,
                    app_name: window.app_name().ok(),
                    z_order: window.z().unwrap_or(fallback_z),
                    x,
                    y,
                    width,
                    height,
                    display_id: display_id.to_string(),
                    corner_radius: None,
                }))
            })
            .collect::<CaptureResult<Vec<_>>>()?;
        windows.sort_by_key(|window| std::cmp::Reverse(window.z_order));
        Ok(windows)
    }

    pub fn capture_window(&self, id: &str) -> CaptureResult<RgbaImage> {
        #[cfg(target_os = "linux")]
        if wayland_without_x11() {
            return Err(CaptureError::Unsupported);
        }

        #[cfg(target_os = "windows")]
        {
            crate::windows_grab::capture_window(id)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let window = Window::all()
                .map_err(|error| CaptureError::Backend(error.to_string()))?
                .into_iter()
                .find(|candidate| {
                    candidate
                        .id()
                        .map(|value| value.to_string() == id)
                        .unwrap_or(false)
                })
                .ok_or(CaptureError::TargetUnavailable)?;

            window
                .capture_image()
                .map_err(|error| CaptureError::Backend(error.to_string()))
        }
    }

    fn find_monitor(id: &str) -> CaptureResult<Monitor> {
        Monitor::all()
            .map_err(|error| CaptureError::Backend(error.to_string()))?
            .into_iter()
            .find(|monitor| {
                monitor
                    .id()
                    .map(|value| value.to_string() == id)
                    .unwrap_or(false)
            })
            .ok_or(CaptureError::TargetUnavailable)
    }

    fn default_monitor() -> CaptureResult<Monitor> {
        let mut monitors =
            Monitor::all().map_err(|error| CaptureError::Backend(error.to_string()))?;
        if monitors.is_empty() {
            return Err(CaptureError::TargetUnavailable);
        }
        let primary = monitors
            .iter()
            .position(|monitor| monitor.is_primary().unwrap_or(false))
            .unwrap_or(0);
        Ok(monitors.swap_remove(primary))
    }
}

fn capture_monitor(monitor: &Monitor) -> CaptureResult<DisplayFrame> {
    let descriptor = descriptor_for_monitor(monitor)?;
    #[cfg(target_os = "macos")]
    let image = crate::macos::capture_display(
        monitor
            .id()
            .map_err(|error| CaptureError::Backend(error.to_string()))?,
    )?;
    #[cfg(target_os = "windows")]
    let image = crate::windows_grab::capture_display(
        descriptor.x,
        descriptor.y,
        descriptor.width,
        descriptor.height,
    )?;
    #[cfg(target_os = "linux")]
    let image = monitor.id().ok().and_then(|output| {
        crate::x11::X11OutputGrabber::connect().and_then(|grabber| grabber.grab(output))
    });
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let image = None;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let image = match image {
        Some(image) => image,
        None => monitor
            .capture_image()
            .map_err(|error| CaptureError::Backend(error.to_string()))?,
    };
    Ok(DisplayFrame { descriptor, image })
}

#[cfg(target_os = "linux")]
fn wayland_without_x11() -> bool {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var_os("XDG_SESSION_TYPE")
            .is_some_and(|session| session.to_string_lossy().eq_ignore_ascii_case("wayland"));
    wayland && std::env::var_os("DISPLAY").is_none()
}

#[cfg(target_os = "linux")]
fn linux_window_geometry(
    monitors: &[crate::x11::MonitorRecord],
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> Option<(i32, i32, u32, u32, String)> {
    let monitor = monitors.iter().max_by(|left, right| {
        linux_window_monitor_overlap(left, x, y, width, height)
            .partial_cmp(&linux_window_monitor_overlap(right, x, y, width, height))
            .unwrap_or(std::cmp::Ordering::Equal)
    })?;
    if linux_window_monitor_overlap(monitor, x, y, width, height) <= 0.0 {
        return None;
    }
    let scale = f64::from(monitor.scale_factor).max(1.0);
    let display_id = monitor.id.clone();
    let (x, y, width, height) = logical_window_rect(x, y, width, height, scale);
    Some((x, y, width, height, display_id))
}

#[cfg(target_os = "linux")]
fn linux_window_monitor_overlap(
    monitor: &crate::x11::MonitorRecord,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> f64 {
    let scale = f64::from(monitor.scale_factor).max(1.0);
    let (monitor_x, monitor_y, monitor_width, monitor_height) =
        (monitor.x, monitor.y, monitor.width, monitor.height);
    let left = f64::from(x).max(f64::from(monitor_x) * scale);
    let top = f64::from(y).max(f64::from(monitor_y) * scale);
    let right = (f64::from(x) + f64::from(width))
        .min((f64::from(monitor_x) + f64::from(monitor_width)) * scale);
    let bottom = (f64::from(y) + f64::from(height))
        .min((f64::from(monitor_y) + f64::from(monitor_height)) * scale);
    (right - left).max(0.0) * (bottom - top).max(0.0)
}

#[cfg(any(target_os = "linux", test))]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]
fn logical_window_rect(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale_factor: f64,
) -> (i32, i32, u32, u32) {
    let scale = scale_factor.max(1.0);
    (
        (f64::from(x) / scale).round() as i32,
        (f64::from(y) / scale).round() as i32,
        (f64::from(width) / scale).round().max(1.0) as u32,
        (f64::from(height) / scale).round().max(1.0) as u32,
    )
}

fn descriptor_for_monitor(monitor: &Monitor) -> CaptureResult<DisplayDescriptor> {
    Ok(DisplayDescriptor {
        id: monitor
            .id()
            .map_err(|error| CaptureError::Backend(error.to_string()))?
            .to_string(),
        name: monitor
            .friendly_name()
            .map_err(|error| CaptureError::Backend(error.to_string()))?,
        x: monitor
            .x()
            .map_err(|error| CaptureError::Backend(error.to_string()))?,
        y: monitor
            .y()
            .map_err(|error| CaptureError::Backend(error.to_string()))?,
        width: monitor
            .width()
            .map_err(|error| CaptureError::Backend(error.to_string()))?,
        height: monitor
            .height()
            .map_err(|error| CaptureError::Backend(error.to_string()))?,
        scale_factor: f64::from(
            monitor
                .scale_factor()
                .map_err(|error| CaptureError::Backend(error.to_string()))?,
        ),
        is_primary: monitor
            .is_primary()
            .map_err(|error| CaptureError::Backend(error.to_string()))?,
    })
}

#[cfg(test)]
mod tests {
    use super::logical_window_rect;

    #[test]
    fn linux_hidpi_window_geometry_uses_logical_coordinates() {
        assert_eq!(
            logical_window_rect(4_320, 240, 1_600, 1_000, 2.0),
            (2_160, 120, 800, 500)
        );
        assert_eq!(
            logical_window_rect(-1_920, -120, 1_200, 900, 1.5),
            (-1_280, -80, 800, 600)
        );
    }
}
