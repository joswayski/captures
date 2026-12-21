//! Editors nobody can see: open and not minimized, but fully covered by
//! other windows for [`COVERED_RELEASE`]. They release their composition
//! surfaces as if minimized; a forgotten 4K editor holds ~90 MB of GPU memory
//! otherwise. One on another virtual desktop keeps them: switching back
//! uncloaks it with no message to redraw in first, so it would show
//! see-through until the watch thread's redraw lands.
//!
//! Win32 reports no occlusion for ordinary windows, so [`seen`] computes it
//! as Chromium's `NativeWindowOcclusionTrackerWin` does: the window's frame
//! minus every opaque window above it. Anything that may let it show
//! through (layered, click-through, always-on-top, tool, shaped or acrylic
//! windows, and Captures' own overlays) does not count as covering, so a
//! visible editor is never released.
//!
//! While an editor is released this way, WinEvent hooks on a [`watch`]
//! thread look for whatever could uncover it and post [`WM_UNCOVERED`], and
//! bringing it to the front redraws it first ([`take`]). The hooks live off
//! the UI thread because they also see every cursor move.

use std::cell::{Cell, RefCell};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW, DWMWA_EXTENDED_FRAME_BOUNDS,
    DWMWA_SYSTEMBACKDROP_TYPE, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    COMPLEXREGION, CombineRgn, CreateRectRgn, DeleteObject, GetWindowRgn, HRGN, NULLREGION,
    RGN_DIFF, SIMPLEREGION,
};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId, INFINITE};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_OBJECT_REORDER, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND,
    EVENT_SYSTEM_MOVESIZESTART, GW_HWNDPREV, GW_OWNER, GWL_EXSTYLE, GetClassNameW,
    GetForegroundWindow, GetLayeredWindowAttributes, GetMessageW, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, KillTimer,
    LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, LWA_COLORKEY, MSG, OBJID_WINDOW, PM_NOREMOVE,
    PeekMessageW, PostMessageW, PostThreadMessageW, SetTimer, WINEVENT_OUTOFCONTEXT, WM_APP,
    WM_QUIT, WM_TIMER, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

/// Posted to a released editor that may be visible again; it redraws.
pub const WM_UNCOVERED: u32 = WM_APP + 70;
/// How long an editor stays covered before it lets go of its surfaces, so
/// a quick look at another app does not cost a redraw on return.
const COVERED_RELEASE: Duration = Duration::from_secs(30);
/// How often open editors are checked for being covered.
const CHECK_INTERVAL: Duration = Duration::from_secs(10);
/// Windows 11's corner radius at 96 DPI. DWM rounds a window's corners, so
/// what shows through an occluder's corner is the same corner of a window
/// exactly under it, which is rounded away too.
const CORNER_RADIUS: i32 = 8;
/// How long the watch thread waits after the last window uncloaks before it
/// looks again. Switching desktops uncloaks windows bottom-first (six stacked
/// editors over 7 ms on Windows 11), and until the top one shows, those under
/// it look uncovered; redrawing them all cost ~280 MB of GPU memory until
/// they were released again.
const UNCLOAK_SETTLE_MS: u32 = 100;
/// Short debounce for non-urgent WinEvents (window hide/destroy/reorder bursts)
/// so animations and tooltips do not trigger back-to-back DWM RPC sweeps.
const RECHECK_DEBOUNCE_MS: u32 = 50;
/// Captures windows that are opaque wherever they are shown. Other Captures
/// windows (capture overlay, previews, notices) may be see-through.
const OPAQUE_CLASSES: [&str; 4] = [
    "CapturesEditor",
    "CapturesRecordingEditor",
    "CapturesPreferences",
    "CapturesHistory",
];

/// Editors released because they were covered, shared with the [`watch`]
/// thread, which removes each one it posts [`WM_UNCOVERED`] to.
static RELEASED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

#[derive(Default)]
struct State {
    next_check: Option<Instant>,
    /// True while at least one editor is shown or covered and needs periodic
    /// occlusion checks; false lets the idle loop sleep without a 10 s timer.
    poll: bool,
    editor_count: usize,
    /// Since when each editor has been covered.
    covered: Vec<(isize, Instant)>,
    /// The hook thread's ID while editors are released.
    watch: Option<u32>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    /// The watch thread's [`UNCLOAK_SETTLE_MS`] timer, while windows uncloak.
    static SETTLING: Cell<usize> = const { Cell::new(0) };
    /// The watch thread's [`RECHECK_DEBOUNCE_MS`] timer for coalesced checks.
    static DEBOUNCE: Cell<usize> = const { Cell::new(0) };
}

/// How an open window shows on screen.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// Hidden or minimized: its own release path handles it.
    Hidden,
    /// Behind other windows.
    Covered,
    /// On another virtual desktop: kept as it is, released or not.
    Cloaked,
    Visible,
}

/// Release editors covered for [`COVERED_RELEASE`]; call from the host loop
/// outside any window borrow. Returns milliseconds until the next check,
/// for the loop's wait.
pub fn service() -> u32 {
    let editors: Vec<HWND> = crate::editor::windows()
        .into_iter()
        .chain(crate::recording::windows())
        .filter(|&hwnd| unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() })
        .collect();
    let Ok(mut state) = STATE.with(|cell| {
        cell.try_borrow_mut()
            .map(|mut state| std::mem::take(&mut *state))
    }) else {
        return INFINITE;
    };
    let now = Instant::now();
    if editors.is_empty() {
        state.covered.clear();
        lock().clear();
        state.next_check = None;
        state.poll = false;
        state.editor_count = 0;
    } else {
        let mut should_check =
            editors.len() != state.editor_count || state.next_check.is_none_or(|due| now >= due);
        if !should_check && !state.poll {
            let released = released();
            should_check = editors
                .iter()
                .any(|&hwnd| !released.contains(&(hwnd.0 as isize)));
        }
        if should_check {
            state.editor_count = editors.len();
            state.next_check = Some(now + CHECK_INTERVAL);
            state.poll = check(&mut state, &editors, now);
        }
    }
    sync_watch(&mut state);
    let wait = if state.poll {
        state.next_check.map_or(INFINITE, |due| {
            u32::try_from(due.saturating_duration_since(now).as_millis())
                .map_or(INFINITE - 1, |ms| ms + 1)
        })
    } else {
        INFINITE
    };
    STATE.with(|s| *s.borrow_mut() = state);
    wait
}

/// Returns `true` when at least one editor is shown or covered and needs
/// periodic occlusion checks.
fn check(state: &mut State, editors: &[HWND], now: Instant) -> bool {
    let released = released();
    state
        .covered
        .retain(|(hwnd, _)| editors.iter().any(|e| e.0 as isize == *hwnd));
    let mut needs_poll = false;
    for &hwnd in editors {
        let key = hwnd.0 as isize;
        let was_released = released.contains(&key);
        match seen(hwnd) {
            Seen::Covered if !was_released && !in_use(hwnd) => {
                let since = match state.covered.iter().find(|(h, _)| *h == key) {
                    Some(&(_, since)) => since,
                    None => {
                        state.covered.push((key, now));
                        now
                    }
                };
                if now.saturating_duration_since(since) >= COVERED_RELEASE && release(hwnd) {
                    lock().push(key);
                    // Once redrawn, it waits a whole COVERED_RELEASE again.
                    state.covered.retain(|(h, _)| *h != key);
                } else {
                    needs_poll = true;
                }
            }
            // Released or not, a covered editor keeps the safety-net poll:
            // a window it sits behind can restore or snap without an event.
            Seen::Covered => needs_poll = true,
            Seen::Cloaked => {
                state.covered.retain(|(h, _)| *h != key);
                if !was_released {
                    needs_poll = true;
                }
            }
            Seen::Visible => {
                state.covered.retain(|(h, _)| *h != key);
                // A missed uncovering event: redraw now.
                if was_released && take(hwnd) {
                    restore(hwnd);
                }
                needs_poll = true;
            }
            Seen::Hidden => {
                state.covered.retain(|(h, _)| *h != key);
                take(hwnd);
            }
        }
    }
    lock().retain(|hwnd| editors.iter().any(|e| e.0 as isize == *hwnd));
    needs_poll
}

/// The foreground window, or a window it belongs to (a dialog or color
/// picker over its editor), is in use even when covered.
fn in_use(hwnd: HWND) -> bool {
    let mut window = unsafe { GetForegroundWindow() };
    while !window.is_invalid() {
        if window == hwnd {
            return true;
        }
        window = unsafe { GetWindow(window, GW_OWNER) }.unwrap_or_default();
    }
    false
}

fn release(hwnd: HWND) -> bool {
    crate::editor::with_editor(hwnd, |e| e.release_surfaces())
        .or_else(|| crate::recording::with_recording(hwnd, |r| r.release_surfaces()))
        .is_some()
}

fn restore(hwnd: HWND) {
    if crate::editor::with_editor(hwnd, |e| e.restore_surfaces()).is_none() {
        crate::recording::with_recording(hwnd, |r| r.restore_surfaces());
    }
}

fn lock() -> std::sync::MutexGuard<'static, Vec<isize>> {
    RELEASED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn released() -> Vec<isize> {
    lock().clone()
}

/// Forget that `hwnd` was released for being covered; true if it was, so
/// the caller redraws it (an editor coming to the front, or [`WM_UNCOVERED`]).
pub fn take(hwnd: HWND) -> bool {
    let mut released = lock();
    let before = released.len();
    released.retain(|h| *h != hwnd.0 as isize);
    let removed = released.len() != before;
    drop(released);
    if removed {
        STATE.with(|cell| {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.next_check = None;
            }
        });
    }
    removed
}

/// Run the hook thread only while some editor is released.
fn sync_watch(state: &mut State) {
    let wanted = !lock().is_empty();
    match (wanted, state.watch) {
        (true, None) => state.watch = watch(),
        (false, Some(thread)) => {
            let _ = unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
            state.watch = None;
        }
        _ => {}
    }
}

/// Start the hook thread; its ID once its queue and hooks exist.
fn watch() -> Option<u32> {
    let (ready, started) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("captures-occlusion".into())
        .spawn(move || unsafe {
            let mut msg = MSG::default();
            // Create the queue before anyone posts WM_QUIT to it.
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let hooks: Vec<HWINEVENTHOOK> = [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
                (EVENT_OBJECT_DESTROY, EVENT_OBJECT_REORDER),
                // Un-maximizing, snapping or a program moving the window over
                // an editor only reports a location change; it is debounced
                // with the other noisy events below.
                (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
                (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
            ]
            .into_iter()
            .map(|(min, max)| {
                SetWinEventHook(min, max, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT)
            })
            .collect();
            let _ = ready.send(GetCurrentThreadId());
            // Something may have moved while the hooks were being set.
            recheck(None);
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message == WM_TIMER {
                    if msg.wParam.0 == SETTLING.get() {
                        let _ = KillTimer(None, SETTLING.replace(0));
                        if DEBOUNCE.get() != 0 {
                            let _ = KillTimer(None, DEBOUNCE.replace(0));
                        }
                        recheck(None);
                    } else if msg.wParam.0 == DEBOUNCE.get() {
                        let _ = KillTimer(None, DEBOUNCE.replace(0));
                        recheck(None);
                    }
                }
            }
            if SETTLING.get() != 0 {
                let _ = KillTimer(None, SETTLING.replace(0));
            }
            if DEBOUNCE.get() != 0 {
                let _ = KillTimer(None, DEBOUNCE.replace(0));
            }
            for hook in hooks {
                let _ = UnhookWinEvent(hook);
            }
        })
        .ok()?;
    started.recv().ok()
}

unsafe extern "system" fn on_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    // Location changes include every cursor and caret move.
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 || hwnd.is_invalid() {
        return;
    }
    // Look again once windows stop uncloaking; until then, coverage is
    // wrong, so every other event waits for that look too.
    if event == EVENT_OBJECT_UNCLOAKED {
        unsafe {
            if SETTLING.get() != 0 {
                let _ = KillTimer(None, SETTLING.get());
            }
            SETTLING.set(SetTimer(None, 0, UNCLOAK_SETTLE_MS, None));
        }
    }
    if SETTLING.get() != 0 {
        return;
    }
    // A window starting to move or minimize is about to uncover what it
    // covers; foreground changes may reveal an editor right away. Redraw those
    // immediately and coalesce noisier destroy/show/hide/reorder bursts.
    if matches!(
        event,
        EVENT_SYSTEM_FOREGROUND | EVENT_SYSTEM_MOVESIZESTART | EVENT_SYSTEM_MINIMIZESTART
    ) {
        if DEBOUNCE.get() != 0 {
            unsafe {
                let _ = KillTimer(None, DEBOUNCE.replace(0));
            }
        }
        let leaving = matches!(
            event,
            EVENT_SYSTEM_MOVESIZESTART | EVENT_SYSTEM_MINIMIZESTART
        )
        .then(|| frame(hwnd))
        .flatten();
        recheck(leaving);
    } else if DEBOUNCE.get() == 0 {
        unsafe {
            DEBOUNCE.set(SetTimer(None, 0, RECHECK_DEBOUNCE_MS, None));
        }
    }
}

/// Post [`WM_UNCOVERED`] to each released editor that shows again or that
/// `leaving` overlaps.
fn recheck(leaving: Option<RECT>) {
    let mut released = lock();
    released.retain(|&key| {
        let hwnd = HWND(key as *mut _);
        let seen = seen(hwnd);
        let overlapped = leaving
            .zip(frame(hwnd))
            .is_some_and(|(a, b)| intersects(a, b));
        if seen == Seen::Visible || (seen == Seen::Covered && overlapped) {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_UNCOVERED, WPARAM(0), LPARAM(0)) };
            return false;
        }
        // Hidden or minimized: its own restore path redraws it.
        matches!(seen, Seen::Covered | Seen::Cloaked)
    });
}

/// Whether `hwnd` shows on screen; see the module docs for what covers it.
fn seen(hwnd: HWND) -> Seen {
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
        {
            return Seen::Hidden;
        }
    }
    if crate::capture::cloaked(hwnd) {
        return Seen::Cloaked;
    }
    let Some(bounds) = frame(hwnd) else {
        return Seen::Visible;
    };
    let radius = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32 * CORNER_RADIUS / 96;
    let own = unsafe { GetCurrentProcessId() };
    unsafe {
        let region = Region::new();
        // The frame without its rounded-away corners.
        add_rounded(&region, bounds, radius);
        let mut above = GetWindow(hwnd, GW_HWNDPREV).unwrap_or_default();
        while !above.is_invalid() {
            if let Some(cover) = opaque_frame(above, own, bounds)
                && intersects(cover, bounds)
            {
                for band in rounded_bands(cover, radius) {
                    let band = Region::rect(band);
                    if CombineRgn(Some(region.0), Some(region.0), Some(band.0), RGN_DIFF)
                        == NULLREGION
                    {
                        return Seen::Covered;
                    }
                }
            }
            above = GetWindow(above, GW_HWNDPREV).unwrap_or_default();
        }
    }
    Seen::Visible
}

/// `window`'s frame if it overlaps `target` and nothing behind it can show through it.
fn opaque_frame(window: HWND, own: u32, target: RECT) -> Option<RECT> {
    unsafe {
        if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
            return None;
        }
        let ex = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        // Click-through overlays, the taskbar and other always-on-top
        // windows (often translucent), and floating tool windows.
        if ex & (WS_EX_TRANSPARENT.0 | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0) != 0 {
            return None;
        }
        // Reject non-overlapping windows via cheap GetWindowRect before paying
        // for 3 cross-process DWM RPCs (cloaked, backdrop, extended frame) and
        // GDI region allocations. Extended frame bounds are a subset of the
        // window rect, so disjoint window rects can never cover `target`.
        let mut rough = RECT::default();
        if GetWindowRect(window, &mut rough).is_ok() && !intersects(rough, target) {
            return None;
        }
        if crate::capture::cloaked(window) {
            return None;
        }
        if ex & WS_EX_LAYERED.0 != 0 {
            let mut alpha = 0u8;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            let mut key = COLORREF(0);
            // Fails for per-pixel alpha (UpdateLayeredWindow).
            if GetLayeredWindowAttributes(
                window,
                Some(&raw mut key),
                Some(&raw mut alpha),
                Some(&raw mut flags),
            )
            .is_err()
                || flags.0 & LWA_COLORKEY.0 != 0
                || (flags.0 & LWA_ALPHA.0 != 0 && alpha != 255)
            {
                return None;
            }
        }
        let mut backdrop = DWM_SYSTEMBACKDROP_TYPE(0);
        if DwmGetWindowAttribute(
            window,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw mut backdrop).cast(),
            size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        )
        .is_ok()
            && backdrop == DWMSBT_TRANSIENTWINDOW
        {
            return None; // Acrylic blurs what is behind it.
        }
        let shape = Region::new();
        if matches!(GetWindowRgn(window, shape.0), SIMPLEREGION | COMPLEXREGION) {
            return None;
        }
        let mut process = 0u32;
        GetWindowThreadProcessId(window, Some(&raw mut process));
        if process == own {
            let mut class = [0u16; 64];
            let len = GetClassNameW(window, &mut class).max(0) as usize;
            let class = String::from_utf16_lossy(&class[..len]);
            if !OPAQUE_CLASSES.contains(&class.as_str()) {
                return None;
            }
        }
        frame(window)
    }
}

/// The window's visible bounds, without the invisible resize borders.
fn frame(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .ok()?;
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}

fn intersects(a: RECT, b: RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// `rect` without its four `radius`-sized corner squares, as two bands.
fn rounded_bands(rect: RECT, radius: i32) -> [RECT; 2] {
    let r = radius
        .min((rect.right - rect.left) / 2)
        .min((rect.bottom - rect.top) / 2);
    [
        RECT {
            top: rect.top + r,
            bottom: rect.bottom - r,
            ..rect
        },
        RECT {
            left: rect.left + r,
            right: rect.right - r,
            ..rect
        },
    ]
}

unsafe fn add_rounded(region: &Region, rect: RECT, radius: i32) {
    for band in rounded_bands(rect, radius) {
        let band = Region::rect(band);
        unsafe {
            CombineRgn(
                Some(region.0),
                Some(region.0),
                Some(band.0),
                windows::Win32::Graphics::Gdi::RGN_OR,
            )
        };
    }
}

/// A GDI region, deleted on drop.
struct Region(HRGN);

impl Region {
    fn new() -> Self {
        Self(unsafe { CreateRectRgn(0, 0, 0, 0) })
    }

    fn rect(r: RECT) -> Self {
        Self(unsafe { CreateRectRgn(r.left, r.top, r.right, r.bottom) })
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}
