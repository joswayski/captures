//! Shipping's `RecordingRegionIndicator` for the length of a Region take, as
//! macOS's `RecordingRegionPanel` and GTK's `region_guide` draw it: a
//! `--glass-veil` over the rest of the display and a `--s-1` accent ring
//! just outside the recorded rectangle, which stays genuinely transparent
//! (rounded outward to device pixels, so no guide pixel enters the take).
//!
//! The window is topmost, never activated, click-through (layered +
//! transparent), hidden from UI Automation's tab of windows (a tool window)
//! and kept out of every capture (`WDA_EXCLUDEFROMCAPTURE`), so screenshots
//! beside the take and recordings that include the controls never show it.
//! The recorder opens it before the controls, which stack above it.
//!
//! Each colour is one 8 × 8 surface stretched over its rectangles by a
//! nearest-neighbour visual transform, rather than a display-sized surface
//! held for the whole take (33 MB at 4K).
use captures_capture::DisplayDescriptor;
use captures_recording::CaptureRect;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::Matrix3x2;

use crate::gfx::{self, Gfx};
use crate::tokens::Tokens;

const SWATCH: u32 = 8;

thread_local! {
    static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

pub struct RegionGuide {
    hwnd: HWND,
    _target: IDCompositionTarget,
    _visuals: Vec<IDCompositionVisual2>,
    _surfaces: Vec<IDCompositionSurface>,
}

impl Drop for RegionGuide {
    fn drop(&mut self) {
        unsafe {
            let _ = SetWindowDisplayAffinity(self.hwnd, WDA_NONE);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl RegionGuide {
    /// Show the guide over `display` around `region` (the overlay's
    /// display-local DIPs, as the recording target holds it).
    pub fn open(
        g: &Gfx,
        t: &Tokens,
        display: &DisplayDescriptor,
        region: CaptureRect,
    ) -> Result<Self> {
        let dcomp = g.dcomp.clone().ok_or_else(Error::empty)?;
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            if !REGISTERED.get() {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    hInstance: instance,
                    lpszClassName: w!("CapturesRecordingRegion"),
                    ..Default::default()
                });
                REGISTERED.set(true);
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                w!("CapturesRecordingRegion"),
                w!("Captures Recording Region"),
                WS_POPUP,
                display.x,
                display.y,
                display.width as i32,
                display.height as i32,
                None,
                None,
                Some(instance),
                None,
            )?;
            // Build the guide; a failure destroys the window.
            let built = (|| -> Result<Self> {
                SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
                // The capture overlay's scale on this display.
                let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.;
                let frame = (t.n("s-1") * scale).round() as i32;
                let size = (display.width as i32, display.height as i32);
                let (veil, ring) = rects(size, hole(region, scale), frame);
                let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
                let root = dcomp.CreateVisual()?;
                target.SetRoot(&root)?;
                let mut visuals = vec![root.clone()];
                let mut surfaces = Vec::new();
                for (token, rects) in [("glass-veil", veil), ("theme-accent", ring)] {
                    let surface = g.surface(SWATCH, SWATCH)?;
                    let side = SWATCH as f32;
                    gfx::draw_surface(&surface, (SWATCH, SWATCH), (1., 1.), 0., |dc| {
                        gfx::fill(dc, gfx::rect(0., 0., side, side), t.color(token))
                    })?;
                    for r in rects {
                        let visual = dcomp.CreateVisual()?;
                        visual.SetContent(&surface)?;
                        visual.SetBitmapInterpolationMode(
                            DCOMPOSITION_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                        )?;
                        visual.SetBorderMode(DCOMPOSITION_BORDER_MODE_HARD)?;
                        // IDCompositionVisual's 2D overload.
                        let flat: &IDCompositionVisual = &visual;
                        flat.SetTransform2(&Matrix3x2 {
                            M11: (r.right - r.left) as f32 / side,
                            M12: 0.,
                            M21: 0.,
                            M22: (r.bottom - r.top) as f32 / side,
                            M31: r.left as f32,
                            M32: r.top as f32,
                        })?;
                        root.AddVisual(&visual, false, None::<&IDCompositionVisual>)?;
                        visuals.push(visual);
                    }
                    surfaces.push(surface);
                }
                dcomp.Commit()?;
                Ok(Self {
                    hwnd,
                    _target: target,
                    _visuals: visuals,
                    _surfaces: surfaces,
                })
            })();
            match built {
                Ok(guide) => {
                    let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    Ok(guide)
                }
                Err(error) => {
                    let _ = DestroyWindow(hwnd);
                    Err(error)
                }
            }
        }
    }
}

/// The guide drawn at 100% into `dc` (`--scene capture --tool
/// region-guide`), from the same rectangles as the live window.
pub fn paint(
    dc: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    t: &Tokens,
    size: (u32, u32),
    region: CaptureRect,
) -> Result<()> {
    let frame = t.n("s-1").round() as i32;
    let (veil, ring) = rects((size.0 as i32, size.1 as i32), hole(region, 1.), frame);
    for (token, rects) in [("glass-veil", veil), ("theme-accent", ring)] {
        for r in rects {
            let r = gfx::rect(r.left as f32, r.top as f32, r.right as f32, r.bottom as f32);
            gfx::fill(dc, r, t.color(token))?;
        }
    }
    Ok(())
}

/// The recorded rectangle in window pixels, rounded outward.
fn hole(region: CaptureRect, scale: f32) -> RECT {
    let (x, y) = (region.x as f32 * scale, region.y as f32 * scale);
    RECT {
        left: x.floor() as i32,
        top: y.floor() as i32,
        right: (x + region.width as f32 * scale).ceil() as i32,
        bottom: (y + region.height as f32 * scale).ceil() as i32,
    }
}

fn intersect(a: RECT, b: RECT) -> Option<RECT> {
    let r = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (r.left < r.right && r.top < r.bottom).then_some(r)
}

/// `outer` without `hole` (inside it): above, below, left and right bands.
fn outside(outer: RECT, hole: RECT) -> Vec<RECT> {
    [
        RECT {
            bottom: hole.top,
            ..outer
        },
        RECT {
            top: hole.bottom,
            ..outer
        },
        RECT {
            top: hole.top,
            right: hole.left,
            bottom: hole.bottom,
            ..outer
        },
        RECT {
            left: hole.right,
            top: hole.top,
            bottom: hole.bottom,
            ..outer
        },
    ]
    .into_iter()
    .filter(|r| r.left < r.right && r.top < r.bottom)
    .collect()
}

/// The veil and ring rectangles for a `size` window, none inside `hole`.
fn rects(size: (i32, i32), hole: RECT, frame: i32) -> (Vec<RECT>, Vec<RECT>) {
    let bounds = RECT {
        left: 0,
        top: 0,
        right: size.0,
        bottom: size.1,
    };
    let Some(hole) = intersect(hole, bounds) else {
        return (vec![bounds], Vec::new());
    };
    let ring = RECT {
        left: hole.left - frame,
        top: hole.top - frame,
        right: hole.right + frame,
        bottom: hole.bottom + frame,
    };
    let ring = intersect(ring, bounds).unwrap_or(hole);
    (outside(bounds, hole), outside(ring, hole))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(rects: &[RECT]) -> i64 {
        rects
            .iter()
            .map(|r| i64::from(r.right - r.left) * i64::from(r.bottom - r.top))
            .sum()
    }

    #[test]
    fn the_hole_rounds_outward_and_no_guide_pixel_enters_it() {
        // 150%: half-pixel edges round out, never in.
        let region = CaptureRect {
            x: 2,
            y: 20,
            width: 101,
            height: 51,
        };
        let hole = hole(region, 1.5);
        assert_eq!(
            (hole.left, hole.top, hole.right, hole.bottom),
            (3, 30, 155, 107)
        );
        let size = (1920, 1080);
        let (veil, ring) = rects(size, hole, 6);
        for r in veil.iter().chain(&ring) {
            assert!(intersect(*r, hole).is_none(), "{r:?} enters the hole");
        }
        // The veil covers everything else exactly once.
        let hole_area = i64::from(hole.right - hole.left) * i64::from(hole.bottom - hole.top);
        assert_eq!(area(&veil) + hole_area, 1920 * 1080);
        // The ring is the 6 px band around it, clipped at the left edge
        // where only 3 px remain.
        let outer = (155 + 6) * (107 + 6 - 24);
        assert_eq!(area(&ring) + hole_area, i64::from(outer));
        assert!(ring.iter().all(|r| r.left >= 0));
    }

    #[test]
    fn a_region_at_or_past_the_edges_leaves_no_empty_or_stray_rects() {
        let full = RECT {
            left: 0,
            top: 0,
            right: 800,
            bottom: 600,
        };
        // The whole display: nothing to veil or ring.
        assert_eq!(rects((800, 600), full, 4), (vec![], vec![]));
        // Touching the top-left corner: two veil and two ring bands.
        let corner = RECT {
            right: 100,
            bottom: 50,
            ..full
        };
        let (veil, ring) = rects((800, 600), corner, 4);
        assert_eq!((veil.len(), ring.len()), (2, 2));
        // Entirely off the display: the whole display is veiled.
        let off = RECT {
            left: 900,
            top: 0,
            right: 1000,
            bottom: 100,
        };
        assert_eq!(rects((800, 600), off, 4), (vec![full], vec![]));
    }
}
