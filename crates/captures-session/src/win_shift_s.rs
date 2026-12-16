use std::{
    ffi::c_void,
    mem::size_of,
    ptr,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            SendInput, VK_LSHIFT, VK_LWIN, VK_RSHIFT, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG, PM_NOREMOVE,
            PeekMessageW, PostQuitMessage, PostThreadMessageW, SetWindowsHookExW,
            UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN,
            WM_SYSKEYUP,
        },
    },
};

const VK_S: u32 = 0x53;
/// Auto-repeat resends S's key-down while it is held, first after the
/// keyboard delay (at most 1 s in Windows' settings), then every ~33 ms.
const REPEAT_WINDOW_MS: u32 = 1_500;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WinShiftSPhase {
    Pressed,
    Released,
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static SWALLOWED_S: AtomicBool = AtomicBool::new(false);
static LAST_S_DOWN_MS: AtomicU32 = AtomicU32::new(0);
static HOOK: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static INSTALL: Mutex<Option<HookThread>> = Mutex::new(None);
type WinShiftSCallback = fn(WinShiftSPhase);
type WinShiftSHandlerSlot = Mutex<Option<WinShiftSCallback>>;
static HANDLER: OnceLock<WinShiftSHandlerSlot> = OnceLock::new();

struct HookThread {
    tid: u32,
    join: JoinHandle<()>,
}

fn stop_thread(thread: HookThread) {
    // SAFETY: `tid` belongs to the hook thread whose message queue was created
    // before it reported readiness.
    unsafe {
        let _ = PostThreadMessageW(thread.tid, WM_QUIT, 0, 0);
    }
    let _ = thread.join.join();
}

fn handler_slot() -> &'static WinShiftSHandlerSlot {
    HANDLER.get_or_init(|| Mutex::new(None))
}

pub fn set_handler(handler: Option<WinShiftSCallback>) {
    if let Ok(mut slot) = handler_slot().lock() {
        *slot = handler;
    }
}

pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Release);
    if !enabled && !SWALLOWED_S.load(Ordering::Acquire) {
        uninstall_hook();
    }
}

pub fn ensure_hook() -> Result<(), String> {
    let mut slot = INSTALL
        .lock()
        .map_err(|_| "Windows screenshot takeover hook is poisoned".to_owned())?;
    if !HOOK.load(Ordering::Acquire).is_null() {
        return Ok(());
    }
    if let Some(previous) = slot.take() {
        stop_thread(previous);
    }
    let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();
    // Host WH_KEYBOARD_LL on a dedicated minimal message thread so system-wide
    // keystrokes in other apps never wake the resident UI loop.
    let join = thread::Builder::new()
        .name("captures-win-shift-s".into())
        .spawn(move || {
            let mut msg = MSG::default();
            unsafe {
                PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);
            }
            let installed = unsafe {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(win_shift_s_proc), ptr::null_mut(), 0)
            };
            if installed.is_null() {
                let _ = ready_tx.send(Err(
                    "could not install a keyboard hook for Win+Shift+S".to_owned()
                ));
                return;
            }
            HOOK.store(installed, Ordering::Release);
            let tid = unsafe { GetCurrentThreadId() };
            let _ = ready_tx.send(Ok(tid));
            while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {}
            let hook = HOOK.swap(ptr::null_mut(), Ordering::AcqRel);
            if !hook.is_null() {
                unsafe { UnhookWindowsHookEx(hook) };
            }
        })
        .map_err(|error| format!("could not start Win+Shift+S hook thread: {error}"))?;
    match ready_rx.recv() {
        Ok(Ok(tid)) => {
            *slot = Some(HookThread { tid, join });
            Ok(())
        }
        Ok(Err(error)) => {
            let _ = join.join();
            Err(error)
        }
        Err(_) => {
            let _ = join.join();
            Err("Win+Shift+S hook thread exited before installing".to_owned())
        }
    }
}

pub fn uninstall_hook() {
    let Ok(mut slot) = INSTALL.lock() else {
        return;
    };
    if ENABLED.load(Ordering::Acquire) || SWALLOWED_S.load(Ordering::Acquire) {
        return;
    }
    if let Some(thread) = slot.take() {
        stop_thread(thread);
    } else {
        let hook = HOOK.swap(ptr::null_mut(), Ordering::AcqRel);
        if !hook.is_null() {
            unsafe { UnhookWindowsHookEx(hook) };
        }
    }
}

extern "system" fn win_shift_s_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && should_swallow(wparam, lparam) {
        return 1;
    }
    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

fn should_swallow(wparam: WPARAM, lparam: LPARAM) -> bool {
    if lparam == 0 {
        return false;
    }
    let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
    if info.flags & LLKHF_INJECTED != 0 || info.vkCode != VK_S {
        return false;
    }
    let wparam = wparam as u32;
    let is_down = matches!(wparam, WM_KEYDOWN | WM_SYSKEYDOWN);
    let is_up = matches!(wparam, WM_KEYUP | WM_SYSKEYUP);
    if !is_down && !is_up {
        return false;
    }
    if is_down {
        if !ENABLED.load(Ordering::Acquire) || !win_and_shift_are_down() {
            return false;
        }
        // OS key-repeat sends repeated WM_KEYDOWN events while S stays held;
        // swallow them without re-sending synthetic keys or re-launching capture.
        // A key-up the hook never saw (a secure desktop took it) must not make
        // a later, fresh press look like a repeat.
        let previous = LAST_S_DOWN_MS.swap(info.time, Ordering::AcqRel);
        if SWALLOWED_S.swap(true, Ordering::AcqRel)
            && info.time.wrapping_sub(previous) < REPEAT_WINDOW_MS
        {
            return true;
        }
        suppress_win_key_start_menu();
        dispatch(WinShiftSPhase::Pressed);
        return true;
    }
    // Always swallow the matching key-up for a swallowed press even if the hook
    // was disabled mid-hold so no orphan WM_KEYUP leaks to the foreground app.
    if SWALLOWED_S.swap(false, Ordering::AcqRel) {
        if ENABLED.load(Ordering::Acquire) {
            dispatch(WinShiftSPhase::Released);
        } else {
            unsafe { PostQuitMessage(0) };
        }
        return true;
    }
    false
}

fn win_and_shift_are_down() -> bool {
    let win = key_is_down(VK_LWIN as i32) || key_is_down(VK_RWIN as i32);
    let shift = key_is_down(VK_SHIFT as i32)
        || key_is_down(VK_LSHIFT as i32)
        || key_is_down(VK_RSHIFT as i32);
    win && shift
}

fn key_is_down(vk: i32) -> bool {
    (unsafe { GetAsyncKeyState(vk) } as u16) & 0x8000 != 0
}

fn dispatch(phase: WinShiftSPhase) {
    let handler = handler_slot().try_lock().ok().and_then(|slot| *slot);
    if let Some(handler) = handler {
        handler(phase);
    }
}

/// Swallowing Win+Shift+S leaves Explorer thinking Win was unused, so releasing
/// it would open Start. A discarded injected key marks the Win press as a chord.
fn suppress_win_key_start_menu() {
    const VK_UNUSED: u16 = 0xE8;
    let key_down = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_UNUSED,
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
                wVk: VK_UNUSED,
                wScan: 0,
                dwFlags: KEYEVENTF_KEYUP,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [key_down, key_up];
    // SAFETY: `inputs` is a live two-element keyboard down/up pair. Injected
    // events are ignored by this hook via LLKHF_INJECTED.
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
    use super::{HOOK, WinShiftSPhase, win_and_shift_are_down};
    use std::sync::atomic::Ordering;

    #[test]
    fn hook_starts_uninstalled() {
        assert!(HOOK.load(Ordering::Relaxed).is_null());
        assert_ne!(WinShiftSPhase::Pressed, WinShiftSPhase::Released);
        let _ = win_and_shift_are_down();
    }
}
