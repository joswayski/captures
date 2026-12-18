use std::{cell::Cell, ffi::c_void, ptr, thread, time::Instant};

use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, RECT},
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            RemoteDesktop::{
                WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSActive, WTSConnectState,
                WTSFreeMemory, WTSQuerySessionInformationW,
            },
            StationsAndDesktops::{
                CloseDesktop, DESKTOP_READOBJECTS, GetUserObjectInformationW, OpenInputDesktop,
                UOI_NAME,
            },
            Threading::{
                OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_ESCAPE,
            },
            WindowsAndMessaging::{
                EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
            },
        },
    },
    core::{BOOL, GUID},
};

use crate::shell_ui::{
    SHELL_UI_FADE_SETTLE, SHELL_UI_POLL_INTERVAL, process_is_transient_shell_host_utf16,
    shell_ui_dismiss_timed_out, should_send_second_escape, window_qualifies_as_shell_flyout,
};

const CLSID_APP_VISIBILITY: GUID = GUID {
    data1: 0x7E5FE3D9,
    data2: 0x985F,
    data3: 0x4908,
    data4: [0x91, 0xF9, 0xEE, 0x19, 0xF9, 0xFD, 0x15, 0x14],
};
const IID_IAPP_VISIBILITY: GUID = GUID {
    data1: 0x2246EA2D,
    data2: 0xCAEA,
    data3: 0x4441,
    data4: [0xA3, 0xC8, 0x6F, 0x41, 0xFF, 0xDD, 0xF3, 0xB7],
};

#[repr(C)]
struct IAppVisibility {
    vtable: *const IAppVisibilityVtbl,
}

#[repr(C)]
#[allow(dead_code)]
struct IAppVisibilityVtbl {
    query_interface: unsafe extern "system" fn(
        this: *mut IAppVisibility,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> i32,
    add_ref: unsafe extern "system" fn(this: *mut IAppVisibility) -> u32,
    release: unsafe extern "system" fn(this: *mut IAppVisibility) -> u32,
    get_app_visibility_on_monitor: unsafe extern "system" fn(
        this: *mut IAppVisibility,
        monitor: *mut c_void,
        value: *mut i32,
    ) -> i32,
    is_launcher_visible:
        unsafe extern "system" fn(this: *mut IAppVisibility, visible: *mut BOOL) -> i32,
    advise: unsafe extern "system" fn(
        this: *mut IAppVisibility,
        events: *mut c_void,
        cookie: *mut u32,
    ) -> i32,
    unadvise: unsafe extern "system" fn(this: *mut IAppVisibility, cookie: u32) -> i32,
}

struct ComGuard {
    initialized: Cell<bool>,
    should_uninit: Cell<bool>,
    app_visibility: Cell<*mut IAppVisibility>,
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        let cached = self.app_visibility.replace(ptr::null_mut());
        if !cached.is_null() {
            // SAFETY: `cached` is a live COM pointer from CoCreateInstance on
            // this thread; release it before CoUninitialize tears down the STA.
            unsafe {
                let vtable = (*cached).vtable;
                ((*vtable).release)(cached);
            }
        }
        if self.should_uninit.get() {
            // SAFETY: balances the matching successful CoInitializeEx on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

thread_local! {
    static COM_GUARD: ComGuard = const {
        ComGuard {
            initialized: Cell::new(false),
            should_uninit: Cell::new(false),
            app_visibility: Cell::new(ptr::null_mut()),
        }
    };
}

pub(super) fn capture_session_available() -> bool {
    let active = current_session_is_active();
    let default_desktop = input_desktop_is_default();
    session_allows_capture(active, default_desktop)
}

fn current_session_is_active() -> Option<bool> {
    let mut buffer = ptr::null_mut();
    let mut bytes = 0;
    let queried = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSConnectState,
            &mut buffer,
            &mut bytes,
        )
    };
    if queried == 0 || buffer.is_null() || bytes < size_of::<i32>() as u32 {
        if !buffer.is_null() {
            unsafe { WTSFreeMemory(buffer.cast::<c_void>()) };
        }
        return None;
    }

    let state = unsafe { buffer.cast::<i32>().read_unaligned() };
    unsafe { WTSFreeMemory(buffer.cast::<c_void>()) };
    Some(state == WTSActive)
}

fn input_desktop_is_default() -> bool {
    let desktop = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    if desktop.is_null() {
        return false;
    }

    // Fast single-syscall stack path for the common `"Default"` desktop name
    // (called at 4 Hz during capture/recording), avoiding 2 syscalls + 2 heap allocs.
    let mut stack = [0_u16; 64];
    let mut required_bytes = 0;
    let stack_bytes = (stack.len() * size_of::<u16>()) as u32;
    let read_stack = unsafe {
        GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            stack.as_mut_ptr().cast::<c_void>(),
            stack_bytes,
            &mut required_bytes,
        )
    } != 0;
    let mut heap = Vec::new();
    let units: &[u16] = if read_stack {
        let len = (required_bytes as usize / size_of::<u16>()).min(stack.len());
        &stack[..len]
    } else if required_bytes > stack_bytes {
        heap.resize((required_bytes as usize).div_ceil(size_of::<u16>()), 0);
        let ok = unsafe {
            GetUserObjectInformationW(
                desktop,
                UOI_NAME,
                heap.as_mut_ptr().cast::<c_void>(),
                required_bytes,
                &mut required_bytes,
            )
        } != 0;
        if !ok {
            unsafe { CloseDesktop(desktop) };
            return false;
        }
        &heap
    } else {
        unsafe { CloseDesktop(desktop) };
        return false;
    };
    unsafe { CloseDesktop(desktop) };

    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    let name = &units[..end];
    const DEFAULT: &[u8] = b"Default";
    name.len() == DEFAULT.len()
        && name.iter().zip(DEFAULT).all(|(&unit, &expected)| {
            u8::try_from(unit).is_ok_and(|b| b.eq_ignore_ascii_case(&expected))
        })
}

fn session_allows_capture(active: Option<bool>, default_desktop: bool) -> bool {
    active == Some(true) && default_desktop
}

pub(super) fn dismiss_transient_shell_ui_before_capture() {
    let mut state = ShellFlyoutEnumState {
        found: ptr::null_mut(),
        checked_pids: std::collections::HashMap::new(),
    };
    if !transient_shell_ui_is_visible(&mut state) {
        return;
    }

    send_escape();
    let started = Instant::now();
    let mut resent = false;
    while transient_shell_ui_is_visible(&mut state)
        && !shell_ui_dismiss_timed_out(started.elapsed())
    {
        if should_send_second_escape(started.elapsed(), resent) {
            send_escape();
            resent = true;
        }
        thread::sleep(SHELL_UI_POLL_INTERVAL);
    }
    // IsLauncherVisible / cloaked state can flip before the fade finishes.
    thread::sleep(SHELL_UI_FADE_SETTLE);
}

fn transient_shell_ui_is_visible(state: &mut ShellFlyoutEnumState) -> bool {
    launcher_visible_via_com() == Some(true) || shell_host_flyout_is_visible(state)
}

fn launcher_visible_via_com() -> Option<bool> {
    ensure_com();
    COM_GUARD.with(|guard| {
        let can_cache = guard.should_uninit.get();
        let mut visibility = if can_cache {
            guard.app_visibility.get()
        } else {
            ptr::null_mut()
        };
        if visibility.is_null() {
            // SAFETY: `visibility` is a valid out-pointer for the COM instance.
            // The class and interface IDs match IAppVisibility in shobjidl_core.h.
            let created = unsafe {
                CoCreateInstance(
                    &CLSID_APP_VISIBILITY,
                    ptr::null_mut(),
                    CLSCTX_INPROC_SERVER,
                    &IID_IAPP_VISIBILITY,
                    ptr::from_mut(&mut visibility).cast(),
                )
            };
            if created < 0 || visibility.is_null() {
                return None;
            }
            if can_cache {
                guard.app_visibility.set(visibility);
            }
        }

        let mut visible: BOOL = 0;
        // SAFETY: `visibility` is a live IAppVisibility proxy on this thread.
        let queried = unsafe {
            let vtable = (*visibility).vtable;
            ((*vtable).is_launcher_visible)(visibility, &mut visible)
        };
        if !can_cache || queried < 0 {
            if can_cache {
                // Explorer may have restarted; drop the stale proxy so the next
                // check creates a fresh one.
                guard.app_visibility.set(ptr::null_mut());
            }
            // SAFETY: balances the AddRef from CoCreateInstance.
            unsafe {
                let vtable = (*visibility).vtable;
                ((*vtable).release)(visibility);
            }
            if queried < 0 {
                return None;
            }
        }
        Some(visible != 0)
    })
}

fn ensure_com() {
    COM_GUARD.with(|guard| {
        if guard.initialized.get() {
            return;
        }
        // SAFETY: first COM init on this thread; S_OK / S_FALSE (>= 0) must be
        // balanced by CoUninitialize when the thread exits.
        let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        guard.initialized.set(true);
        if hr >= 0 {
            guard.should_uninit.set(true);
        }
    });
}

struct ShellFlyoutEnumState {
    found: HWND,
    checked_pids: std::collections::HashMap<u32, bool>,
}

fn shell_host_flyout_is_visible(state: &mut ShellFlyoutEnumState) -> bool {
    if !state.found.is_null() {
        if window_is_visible_shell_flyout(state.found, &mut state.checked_pids) {
            return true;
        }
        state.found = ptr::null_mut();
    }
    // SAFETY: `enum_shell_flyout` is a valid EnumWindows callback and `state`
    // outlives the synchronous EnumWindows call.
    unsafe {
        EnumWindows(Some(enum_shell_flyout), ptr::from_mut(state) as LPARAM);
    }
    !state.found.is_null()
}

unsafe extern "system" fn enum_shell_flyout(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lparam as *mut ShellFlyoutEnumState) };
    if window_is_visible_shell_flyout(hwnd, &mut state.checked_pids) {
        state.found = hwnd;
        return 0;
    }
    1
}

fn window_is_visible_shell_flyout(
    hwnd: HWND,
    checked_pids: &mut std::collections::HashMap<u32, bool>,
) -> bool {
    // SAFETY: `hwnd` is a top-level window from EnumWindows. Check cheap
    // visibility and iconic flags before querying rects, DWM, or process paths.
    unsafe {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return false;
        }
    }
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let sized = unsafe { GetWindowRect(hwnd, &mut rect) } != 0;
    let width = if sized {
        rect.right.saturating_sub(rect.left)
    } else {
        0
    };
    let height = if sized {
        rect.bottom.saturating_sub(rect.top)
    } else {
        0
    };
    if !window_qualifies_as_shell_flyout(true, false, width, height) {
        return false;
    }
    if window_is_cloaked(hwnd) {
        return false;
    }
    let mut pid = 0_u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 {
        return false;
    }
    *checked_pids
        .entry(pid)
        .or_insert_with(|| process_pid_is_transient_shell_host(pid))
}

fn window_is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0_u32;
    // SAFETY: `cloaked` is a DWORD out-buffer for DWMWA_CLOAKED.
    let queried = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            ptr::from_mut(&mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    queried >= 0 && cloaked != 0
}

fn process_pid_is_transient_shell_host(pid: u32) -> bool {
    // SAFETY: the handle is either null or a process handle we close below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut buffer = [0_u16; 512];
    let mut size = buffer.len() as u32;
    // SAFETY: `buffer` and `size` are valid for QueryFullProcessImageNameW, and
    // `handle` remains open until CloseHandle.
    let read = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) };
    unsafe { CloseHandle(handle) };
    if read == 0 || size == 0 {
        return false;
    }
    process_is_transient_shell_host_utf16(&buffer[..size as usize])
}

fn send_escape() {
    let key_down = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_ESCAPE,
                wScan: 0,
                dwFlags: 0,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let key_up = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_ESCAPE,
                wScan: 0,
                dwFlags: KEYEVENTF_KEYUP,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [key_down, key_up];
    // SAFETY: `inputs` is a live two-element keyboard down/up pair.
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::session_allows_capture;

    #[test]
    fn capture_requires_an_active_accessible_input_desktop() {
        assert!(session_allows_capture(Some(true), true));
        assert!(!session_allows_capture(Some(true), false));
        assert!(!session_allows_capture(Some(false), true));
        assert!(!session_allows_capture(None, true));
    }
}
