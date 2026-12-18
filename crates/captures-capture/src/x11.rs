//! X11 window listing and display grabs from one connection.
//!
//! xcap 0.9.8's Linux `Window` opens a new X connection for every atom
//! lookup and property read, and its `z()` lists every window again, so
//! listing N windows opened roughly 20 connections per window before the
//! window selection or New Capture could appear.

use std::convert::Infallible;

use image::RgbaImage;
use x11rb::{
    connection::Connection,
    cookie::Cookie,
    protocol::{
        randr::ConnectionExt as _,
        xproto::{
            Atom, AtomEnum, ConnectionExt, GetGeometryReply, GetPropertyReply, ImageFormat,
            ImageOrder, TranslateCoordinatesReply, Window,
        },
    },
    rust_connection::RustConnection,
};

/// One window as xcap 0.9.8's Linux `Window` reports it. Fields xcap would
/// fail to read are `None` and drop the window, as `windows()` did.
pub(crate) struct WindowRecord {
    id: u32,
    title: Option<String>,
    app_name: Option<String>,
    geometry: Option<(i32, i32, u32, u32)>,
    z: i32,
    minimized: Option<bool>,
}

/// The accessors return `Result` like xcap's, so callers stay unchanged.
impl WindowRecord {
    pub(crate) fn id(&self) -> Result<u32, Infallible> {
        Ok(self.id)
    }
    pub(crate) fn title(&self) -> Result<String, ()> {
        self.title.clone().ok_or(())
    }
    pub(crate) fn app_name(&self) -> Result<String, ()> {
        self.app_name.clone().ok_or(())
    }
    pub(crate) fn x(&self) -> Result<i32, ()> {
        self.geometry.map(|(x, ..)| x).ok_or(())
    }
    pub(crate) fn y(&self) -> Result<i32, ()> {
        self.geometry.map(|(_, y, ..)| y).ok_or(())
    }
    pub(crate) fn width(&self) -> Result<u32, ()> {
        self.geometry.map(|(.., width, _)| width).ok_or(())
    }
    pub(crate) fn height(&self) -> Result<u32, ()> {
        self.geometry.map(|(.., height)| height).ok_or(())
    }
    pub(crate) fn z(&self) -> Result<i32, Infallible> {
        Ok(self.z)
    }
    pub(crate) fn is_minimized(&self) -> Result<bool, ()> {
        self.minimized.ok_or(())
    }
}

/// xcap 0.9.8's `Window::all()` and accessors over one connection, with the
/// requests for every window pipelined: `_NET_CLIENT_LIST_STACKING` of each
/// screen the pointer is on, topmost first; z counted from the bottom of
/// that list; minimized as `_NET_WM_STATE_HIDDEN` among the first 12 state
/// atoms; the root position from `TranslateCoordinates`; the title from
/// `_NET_WM_NAME`, then `WM_NAME` as COMPOUND_TEXT, then the parent's; the
/// app name as `WM_CLASS`'s class part. An atom xcap requires that the
/// server does not know fails the fields that need it, as in xcap.
pub(crate) fn windows() -> Result<Vec<WindowRecord>, String> {
    let (conn, _) = x11rb::connect(None).map_err(|error| error.to_string())?;
    let atom_names: [&[u8]; 8] = [
        b"_NET_CLIENT_LIST_STACKING",
        b"_NET_WM_STATE",
        b"_NET_WM_STATE_HIDDEN",
        b"_NET_WM_STATE_MAXIMIZED_VERT",
        b"_NET_WM_STATE_MAXIMIZED_HORZ",
        b"_NET_WM_NAME",
        b"UTF8_STRING",
        b"COMPOUND_TEXT",
    ];
    let cookies = atom_names.map(|name| conn.intern_atom(true, name).ok());
    let [
        stacking,
        wm_state,
        wm_state_hidden,
        wm_state_max_v,
        wm_state_max_h,
        net_wm_name,
        utf8,
        compound_text,
    ] = cookies.map(|cookie| {
        let atom = cookie?.reply().ok()?.atom;
        (atom != u32::from(AtomEnum::NONE)).then_some(atom)
    });
    let stacking = stacking.ok_or_else(|| "_NET_CLIENT_LIST_STACKING not supported".to_owned())?;
    let state = [wm_state, wm_state_hidden, wm_state_max_v, wm_state_max_h];

    let mut ids: Vec<Window> = Vec::new();
    for screen in &conn.setup().roots {
        let Ok(pointer) = conn
            .query_pointer(screen.root)
            .map_err(drop)
            .and_then(|cookie| cookie.reply().map_err(drop))
        else {
            continue;
        };
        if !pointer.same_screen {
            continue;
        }
        let Ok(list) = property(&conn, screen.root, stacking, AtomEnum::NONE.into(), 1024)
            .and_then(|cookie| cookie.reply().map_err(drop))
        else {
            continue;
        };
        ids.extend(list.value32().into_iter().flatten());
    }
    ids.reverse();

    // Send every window's requests before reading any reply.
    let pending: Vec<_> = ids
        .iter()
        .map(|&window| {
            let geometry = conn.get_geometry(window).ok();
            let wm_state = match state {
                [Some(wm_state), Some(_), Some(_), Some(_)] => {
                    property(&conn, window, wm_state, AtomEnum::ATOM.into(), 12).ok()
                }
                _ => None,
            };
            let name = match (net_wm_name, utf8) {
                (Some(name), Some(utf8)) => property(&conn, window, name, utf8, 1024).ok(),
                _ => None,
            };
            let class = property(
                &conn,
                window,
                AtomEnum::WM_CLASS.into(),
                AtomEnum::STRING.into(),
                1024,
            )
            .ok();
            (geometry, wm_state, name, class)
        })
        .collect();

    // Positions need each geometry reply first; send those requests together too.
    let pending: Vec<_> = pending
        .into_iter()
        .zip(&ids)
        .map(|((geometry, wm_state, name, class), &window)| {
            let geometry = geometry
                .and_then(|cookie| cookie.reply().ok())
                .and_then(|geometry| {
                    let cookie = conn
                        .translate_coordinates(window, geometry.root, geometry.x, geometry.y)
                        .ok()?;
                    Some((geometry, cookie))
                });
            (geometry, wm_state, name, class)
        })
        .collect();

    let count = ids.len();
    let hidden = state[1];
    let records = ids
        .into_iter()
        .zip(pending)
        .enumerate()
        .map(|(index, (window, (geometry, wm_state, name, class)))| {
            let geometry = geometry.and_then(|(geometry, cookie)| {
                let translated = cookie.reply().ok()?;
                Some(root_position(&geometry, &translated))
            });
            let minimized = wm_state
                .and_then(|cookie| cookie.reply().ok())
                .map(|reply| {
                    reply
                        .value32()
                        .is_some_and(|mut atoms| atoms.any(|atom| Some(atom) == hidden))
                });
            let title = name
                .and_then(|cookie| cookie.reply().ok())
                .and_then(|reply| {
                    let title = String::from_utf8_lossy(&reply.value).into_owned();
                    if title.is_empty() {
                        fallback_title(&conn, window, compound_text, net_wm_name.zip(utf8))
                    } else {
                        Some(title)
                    }
                });
            let app_name = class.and_then(|cookie| cookie.reply().ok()).map(|reply| {
                String::from_utf8_lossy(&reply.value)
                    .split('\u{0}')
                    .nth(1)
                    .unwrap_or("")
                    .to_owned()
            });
            WindowRecord {
                id: window,
                title,
                app_name,
                geometry,
                z: i32::try_from(count - 1 - index).unwrap_or(i32::MAX),
                minimized,
            }
        })
        .collect();
    Ok(records)
}

fn property(
    conn: &RustConnection,
    window: Window,
    property: Atom,
    kind: Atom,
    long_length: u32,
) -> Result<Cookie<'_, RustConnection, GetPropertyReply>, ()> {
    conn.get_property(false, window, property, kind, 0, long_length)
        .map_err(drop)
}

/// xcap's position: the root coordinates of the window's own geometry
/// origin, minus that origin (the window's border-box offset in its parent).
fn root_position(
    geometry: &GetGeometryReply,
    translated: &TranslateCoordinatesReply,
) -> (i32, i32, u32, u32) {
    (
        i32::from(translated.dst_x) - i32::from(geometry.x),
        i32::from(translated.dst_y) - i32::from(geometry.y),
        u32::from(geometry.width),
        u32::from(geometry.height),
    )
}

/// xcap's title fallback for a window without `_NET_WM_NAME`: `WM_NAME`
/// read as COMPOUND_TEXT, then the parent's title, recursively.
fn fallback_title(
    conn: &RustConnection,
    window: Window,
    compound_text: Option<Atom>,
    net_wm_name: Option<(Atom, Atom)>,
) -> Option<String> {
    let reply = property(conn, window, AtomEnum::WM_NAME.into(), compound_text?, 1024)
        .ok()?
        .reply()
        .ok()?;
    let title = String::from_utf8_lossy(&reply.value).into_owned();
    if !title.is_empty() {
        return Some(title);
    }
    let parent = conn
        .query_tree(window)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|tree| tree.parent);
    match parent {
        Some(parent) if parent != 0 => {
            let (name, utf8) = net_wm_name?;
            let reply = property(conn, parent, name, utf8, 1024)
                .ok()?
                .reply()
                .ok()?;
            let title = String::from_utf8_lossy(&reply.value).into_owned();
            if title.is_empty() {
                fallback_title(conn, parent, compound_text, net_wm_name)
            } else {
                Some(title)
            }
        }
        _ => Some(title),
    }
}

/// The values of one xcap `Monitor`, read once per listing instead of once
/// per window and comparison (each read opened its own X connections).
pub(crate) struct MonitorRecord {
    pub(crate) id: String,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale_factor: f32,
}

impl MonitorRecord {
    /// `None` where any value fails, as the per-window reads then gave no
    /// overlap and no window could land on that monitor.
    pub(crate) fn read(monitor: &xcap::Monitor) -> Option<Self> {
        Some(Self {
            id: monitor.id().ok()?.to_string(),
            x: monitor.x().ok()?,
            y: monitor.y().ok()?,
            width: monitor.width().ok()?,
            height: monitor.height().ok()?,
            scale_factor: monitor.scale_factor().ok()?,
        })
    }
}

/// Grabs RandR outputs' pixels byte-identical to xcap 0.9.8's X11
/// `Monitor::capture_image`, over one connection kept for every grab. xcap
/// opens three connections per grab and converts each pixel through a
/// function pointer with bounds checks (about 14 ms at 1080p and 54 ms at
/// 4K under Xvfb); this reads the same `GetMonitors` rectangle and
/// `GetImage` and converts the reply in place.
type CachedMonitorRect = (u32, (i16, i16, u16, u16), std::time::Instant);

pub struct X11OutputGrabber {
    conn: RustConnection,
    root: Window,
    cached_monitor: std::sync::Mutex<Option<CachedMonitorRect>>,
}

impl X11OutputGrabber {
    /// `None` on sessions xcap treats as Wayland (where xcap grabs through
    /// Wayland instead) or without an X server; callers then use xcap.
    pub fn connect() -> Option<Self> {
        let wayland = std::env::var_os("XDG_SESSION_TYPE")
            .is_some_and(|session| session == "wayland")
            || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| {
                display.to_string_lossy().to_lowercase().contains("wayland")
            });
        if wayland {
            return None;
        }
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        Some(Self {
            conn,
            root,
            cached_monitor: std::sync::Mutex::new(None),
        })
    }

    fn monitor_rect(&self, output: u32, force_refresh: bool) -> Option<(i16, i16, u16, u16)> {
        const MONITOR_CACHE_TTL: std::time::Duration = std::time::Duration::from_millis(500);
        let now = std::time::Instant::now();
        if !force_refresh
            && let Ok(guard) = self.cached_monitor.lock()
            && let Some((cached_output, rect, cached_at)) = *guard
            && cached_output == output
            && now.saturating_duration_since(cached_at) < MONITOR_CACHE_TTL
        {
            return Some(rect);
        }
        let monitor = self
            .conn
            .randr_get_monitors(self.root, true)
            .ok()?
            .reply()
            .ok()?
            .monitors
            .into_iter()
            .find(|monitor| monitor.outputs.contains(&output))?;
        let rect = (monitor.x, monitor.y, monitor.width, monitor.height);
        if let Ok(mut guard) = self.cached_monitor.lock() {
            *guard = Some((output, rect, now));
        }
        Some(rect)
    }

    /// The output xcap identifies by `output` (its `Monitor::id`), or `None`
    /// for formats other than 32 bits per pixel and on any error.
    pub fn grab(&self, output: u32) -> Option<RgbaImage> {
        self.grab_subrect(output, None)
    }

    /// Grab `output` or a sub-rectangle `(x, y, width, height)` within it as
    /// RGBA, falling back to the full monitor when `subrect` no longer fits.
    pub fn grab_subrect(
        &self,
        output: u32,
        subrect: Option<(u32, u32, u32, u32)>,
    ) -> Option<RgbaImage> {
        let (width, height, packet, data_len, lsb_first) =
            self.grab_subrect_packet(output, subrect)?;
        // xcap reads the byte order from the bitmap bit order; keep it so the
        // pixels stay identical on every server. Fuse the 32-byte header shift
        // and BGRA->RGBA swizzle into one forward pass (source is always 32
        // bytes ahead of destination), halving 4K RAM traffic.
        let pixels = image_reply_rgba(packet, data_len, lsb_first);
        RgbaImage::from_raw(width, height, pixels)
    }

    /// Grab `output` or a sub-rectangle within it preserving native BGRA byte
    /// order on LSB-first servers (`is_bgra == true`), skipping the 8.3M-pixel
    /// BGRA->RGBA swizzle when feeding `encode_bgra_strided` directly.
    pub fn grab_subrect_native(
        &self,
        output: u32,
        subrect: Option<(u32, u32, u32, u32)>,
    ) -> Option<(RgbaImage, bool)> {
        let (width, height, mut packet, data_len, lsb_first) =
            self.grab_subrect_packet(output, subrect)?;
        let pixels = if lsb_first {
            let expected = width as usize * height as usize * 4;
            packet.copy_within(IMAGE_REPLY_HEADER..IMAGE_REPLY_HEADER + expected, 0);
            packet.truncate(expected);
            packet
        } else {
            image_reply_rgba(packet, data_len, false)
        };
        let image = RgbaImage::from_raw(width, height, pixels)?;
        Some((image, lsb_first))
    }

    fn grab_subrect_packet(
        &self,
        output: u32,
        subrect: Option<(u32, u32, u32, u32)>,
    ) -> Option<(u32, u32, Vec<u8>, usize, bool)> {
        let conn = &self.conn;
        let resolve = |rect: (i16, i16, u16, u16)| -> (i16, i16, u16, u16) {
            if let Some((sx, sy, sw, sh)) = subrect
                && sw > 0
                && sh > 0
                && sx.saturating_add(sw) <= u32::from(rect.2)
                && sy.saturating_add(sh) <= u32::from(rect.3)
                && let (Ok(dx), Ok(dy), Ok(w), Ok(h)) = (
                    i16::try_from(sx),
                    i16::try_from(sy),
                    u16::try_from(sw),
                    u16::try_from(sh),
                )
                && let (Some(x), Some(y)) = (rect.0.checked_add(dx), rect.1.checked_add(dy))
            {
                return (x, y, w, h);
            }
            rect
        };
        let mut rect = resolve(self.monitor_rect(output, false)?);
        // The raw reply, not the parsed one: parsing copies the pixels into
        // a second buffer, a fresh 33 MB allocation per 4K grab, up to 80
        // times a second while recording.
        let packet = match conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                rect.0,
                rect.1,
                rect.2,
                rect.3,
                u32::MAX,
            )
            .ok()
            .and_then(|cookie| cookie.raw_reply().ok())
        {
            Some(packet) => packet,
            None => {
                rect = resolve(self.monitor_rect(output, true)?);
                conn.get_image(
                    ImageFormat::Z_PIXMAP,
                    self.root,
                    rect.0,
                    rect.1,
                    rect.2,
                    rect.3,
                    u32::MAX,
                )
                .ok()?
                .raw_reply()
                .ok()?
            }
        };
        let (depth, data_len) = image_reply_header(&packet)?;
        let setup = conn.setup();
        let bits_per_pixel = setup
            .pixmap_formats
            .iter()
            .find(|format| format.depth == depth)?
            .bits_per_pixel;
        if !matches!(depth, 24 | 32) || bits_per_pixel != 32 {
            return None;
        }
        let expected = usize::from(rect.2) * usize::from(rect.3) * 4;
        if data_len < expected {
            return None;
        }
        Some((
            rect.2.into(),
            rect.3.into(),
            packet,
            data_len,
            setup.bitmap_format_bit_order == ImageOrder::LSB_FIRST,
        ))
    }
}

const IMAGE_REPLY_HEADER: usize = 32;

fn image_reply_header(packet: &[u8]) -> Option<(u8, usize)> {
    let header = packet.get(..IMAGE_REPLY_HEADER)?;
    if header[0] != 1 {
        return None;
    }
    let depth = header[1];
    let length = u32::from_ne_bytes(header[4..8].try_into().ok()?);
    let data = usize::try_from(length).ok()?.checked_mul(4)?;
    let end = IMAGE_REPLY_HEADER.checked_add(data)?;
    if packet.len() < end {
        return None;
    }
    Some((depth, data))
}

fn image_reply_rgba(mut packet: Vec<u8>, data_len: usize, lsb_first: bool) -> Vec<u8> {
    let pixel_count = data_len / 4;
    let src_end = IMAGE_REPLY_HEADER + pixel_count * 4;
    if lsb_first {
        // Process 8 pixels (32 bytes) per iteration via `split_at_mut(32)`:
        // `dst` is always 32 bytes behind `src`, so each 64-byte window splits
        // into two non-overlapping 32-byte slices that LLVM auto-vectorizes.
        let mut i = 0;
        let block_limit = pixel_count & !7;
        while i < block_limit {
            let dst = i * 4;
            let (dst_block, src_block) = packet[dst..dst + 64].split_at_mut(32);
            for (d, s) in dst_block.chunks_exact_mut(4).zip(src_block.chunks_exact(4)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
            i += 8;
        }
        while i < pixel_count {
            let src = IMAGE_REPLY_HEADER + i * 4;
            let dst = i * 4;
            let b = packet[src];
            let g = packet[src + 1];
            let r = packet[src + 2];
            packet[dst] = r;
            packet[dst + 1] = g;
            packet[dst + 2] = b;
            packet[dst + 3] = 255;
            i += 1;
        }
    } else {
        packet.copy_within(IMAGE_REPLY_HEADER..src_end, 0);
        for px in packet[..pixel_count * 4].chunks_exact_mut(4) {
            px[3] = 255;
        }
    }
    packet.truncate(data_len);
    packet
}

/// A raw `GetImage` reply's depth and pixel data, in the reply's own buffer:
/// the 32-byte header (type 1, depth, sequence, length in 4-byte units,
/// visual, padding) is shifted out instead of copying the data elsewhere.
#[cfg(test)]
fn image_reply_pixels(mut packet: Vec<u8>) -> Option<(u8, Vec<u8>)> {
    let (depth, data) = image_reply_header(&packet)?;
    let end = IMAGE_REPLY_HEADER + data;
    packet.copy_within(IMAGE_REPLY_HEADER..end, 0);
    packet.truncate(data);
    Some((depth, packet))
}

#[cfg(test)]
mod tests {
    use x11rb::{protocol::xproto::GetImageReply, x11_utils::TryParse};

    use super::image_reply_pixels;

    #[test]
    fn raw_image_replies_match_the_parsed_reply() {
        let data: Vec<u8> = (0..24_u8).map(|byte| byte.wrapping_mul(37)).collect();
        let mut packet = vec![1, 24, 7, 0];
        packet.extend_from_slice(&u32::try_from(data.len() / 4).unwrap().to_ne_bytes());
        packet.extend_from_slice(&[9; 24]);
        packet.extend_from_slice(&data);
        let (parsed, _) = GetImageReply::try_parse(&packet).unwrap();

        assert_eq!(
            image_reply_pixels(packet.clone()),
            Some((parsed.depth, parsed.data))
        );
        // Errors, truncated data and short headers are rejected, not read.
        let mut error = packet.clone();
        error[0] = 0;
        assert_eq!(image_reply_pixels(error), None);
        assert_eq!(
            image_reply_pixels(packet[..packet.len() - 4].to_vec()),
            None
        );
        assert_eq!(image_reply_pixels(packet[..31].to_vec()), None);
    }

    #[test]
    fn image_reply_rgba_swizzles_even_and_odd_pixel_counts() {
        // 3 pixels (tests both the 2-pixel u64 SWAR loop and the 1-pixel tail).
        let bgra: [u8; 12] = [10, 20, 30, 0, 40, 50, 60, 128, 70, 80, 90, 1];
        let mut packet = vec![0_u8; super::IMAGE_REPLY_HEADER];
        packet.extend_from_slice(&bgra);

        let lsb = super::image_reply_rgba(packet.clone(), bgra.len(), true);
        assert_eq!(lsb, vec![30, 20, 10, 255, 60, 50, 40, 255, 90, 80, 70, 255]);

        let msb = super::image_reply_rgba(packet, bgra.len(), false);
        assert_eq!(msb, vec![10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255]);
    }
}
