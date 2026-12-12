//! Taskbar thumbnails and Peek for an editor that released its composition
//! surfaces (minimized, or covered long enough; see `occlusion`). DWM builds
//! those from the window's composition content, which is empty then, so the
//! taskbar showed blank editors. While released, the editor asks DWM for
//! "iconic" bitmaps instead and paints them with its offscreen painter, as
//! Chromium does for a dragged tab. Shown again, DWM's live content returns.

use image::imageops::{FilterType, resize};
use image::{ImageBuffer, Rgba};
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_MAP_OPTIONS_READ,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1DeviceContext,
};
use windows::Win32::Graphics::Dwm::{
    DWM_SIT_DISPLAYFRAME, DWMWA_FORCE_ICONIC_REPRESENTATION, DWMWA_HAS_ICONIC_BITMAP,
    DwmInvalidateIconicBitmaps, DwmSetIconicLivePreviewBitmap, DwmSetIconicThumbnail,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::core::{BOOL, Error, Result};

use crate::gfx::Gfx;

/// DWM wants the taskbar thumbnail; lParam holds the largest size it takes.
pub const WM_DWMSENDICONICTHUMBNAIL: u32 = 0x0323;
/// DWM wants Peek's full-size picture of the window.
pub const WM_DWMSENDICONICLIVEPREVIEWBITMAP: u32 = 0x0326;

/// Ask DWM for bitmaps (`true`, while the surfaces are released) or let it
/// show the window's own content again (`false`).
pub fn set_iconic(hwnd: HWND, on: bool) {
    if hwnd.is_invalid() {
        return;
    }
    let value = BOOL::from(on);
    unsafe {
        for attribute in [DWMWA_HAS_ICONIC_BITMAP, DWMWA_FORCE_ICONIC_REPRESENTATION] {
            let _ = DwmSetWindowAttribute(
                hwnd,
                attribute,
                (&raw const value).cast(),
                size_of::<BOOL>() as u32,
            );
        }
        if on {
            // A bitmap DWM kept from an earlier release is out of date.
            let _ = DwmInvalidateIconicBitmaps(hwnd);
        }
    }
}

/// Answer `msg`: `paint` draws the window's `size` (DIPs, as last laid out;
/// a minimized window's client area is empty) at `scale` pixels per DIP
/// over `clear`, and the result is fitted to what DWM asked for.
#[allow(clippy::too_many_arguments)]
pub fn send(
    hwnd: HWND,
    msg: u32,
    lp: LPARAM,
    g: &Gfx,
    (w, h): (f32, f32),
    scale: f32,
    clear: D2D1_COLOR_F,
    paint: impl FnOnce(&ID2D1DeviceContext) -> Result<()>,
) -> Result<()> {
    let drawn = (
        (w * scale).round().max(1.) as u32,
        (h * scale).round().max(1.) as u32,
    );
    let wanted = if msg == WM_DWMSENDICONICTHUMBNAIL {
        let max = ((lp.0 as u32 >> 16) & 0xffff, lp.0 as u32 & 0xffff);
        let fit = (max.0 as f32 / drawn.0 as f32)
            .min(max.1 as f32 / drawn.1 as f32)
            .min(1.);
        (
            ((drawn.0 as f32 * fit) as u32).clamp(1, max.0.max(1)),
            ((drawn.1 as f32 * fit) as u32).clamp(1, max.1.max(1)),
        )
    } else {
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.;
        (
            (w * dpi).round().max(1.) as u32,
            (h * dpi).round().max(1.) as u32,
        )
    };
    let mut pixels = render(g, drawn, clear, paint)?;
    if wanted != drawn {
        let image = ImageBuffer::<Rgba<u8>, _>::from_raw(drawn.0, drawn.1, pixels)
            .ok_or_else(|| Error::new(E_FAIL, "thumbnail pixels"))?;
        pixels = resize(&image, wanted.0, wanted.1, FilterType::Triangle).into_raw();
    }
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: wanted.0 as i32,
                // Top-down rows, as Direct2D wrote them.
                biHeight: -(wanted.1 as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
        let result = if msg == WM_DWMSENDICONICTHUMBNAIL {
            DwmSetIconicThumbnail(hwnd, bitmap, 0)
        } else {
            DwmSetIconicLivePreviewBitmap(hwnd, bitmap, None, DWM_SIT_DISPLAYFRAME)
        };
        let _ = DeleteObject(bitmap.into());
        result
    }
}

/// Paint into a bitmap of `size` pixels and read back its premultiplied
/// BGRA rows, as the `--screenshot` renderer does.
fn render(
    g: &Gfx,
    (w, h): (u32, u32),
    clear: D2D1_COLOR_F,
    paint: impl FnOnce(&ID2D1DeviceContext) -> Result<()>,
) -> Result<Vec<u8>> {
    let props = |options: D2D1_BITMAP_OPTIONS| D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.,
        dpiY: 96.,
        bitmapOptions: options,
        colorContext: std::mem::ManuallyDrop::new(None),
    };
    let size = D2D_SIZE_U {
        width: w,
        height: h,
    };
    unsafe {
        let target =
            g.dc.CreateBitmap(size, None, 0, &props(D2D1_BITMAP_OPTIONS_TARGET))?;
        g.dc.SetTarget(&target);
        g.dc.SetDpi(96., 96.);
        g.dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        g.dc.BeginDraw();
        g.dc.Clear(Some(&clear));
        let painted = paint(&g.dc);
        let ended = g.dc.EndDraw(None, None);
        g.dc.SetTarget(None);
        painted?;
        ended?;
        let read = g.dc.CreateBitmap(
            size,
            None,
            0,
            &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW),
        )?;
        read.CopyFromBitmap(None, &target, None)?;
        let mapped = read.Map(D2D1_MAP_OPTIONS_READ)?;
        let row = w as usize * 4;
        let mut out = Vec::with_capacity(row * h as usize);
        for y in 0..h as usize {
            let start = mapped.bits.add(y * mapped.pitch as usize);
            out.extend_from_slice(std::slice::from_raw_parts(start, row));
        }
        read.Unmap()?;
        Ok(out)
    }
}
