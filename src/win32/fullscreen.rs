use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowRect, IsIconic, PostMessageW,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MOVESIZEEND, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS,
};

use super::guards::OwnedWinEventHook;
use super::window::WM_APP_FULLSCREEN_CHECK;

static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);

pub struct FullscreenHook {
    _fg_hook: Option<OwnedWinEventHook>,
    _move_hook: Option<OwnedWinEventHook>,
}

impl FullscreenHook {
    pub fn install(hwnd: HWND) -> Self {
        TARGET_HWND.store(hwnd.0 as isize, Ordering::Release);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        // SAFETY: Out-of-context hook invokes win_event_proc on the UI thread message pump.
        let fg = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            )
        };
        // SAFETY: Same contract for move/size end events (catches borderless window switches).
        let mv = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_MOVESIZEEND,
                EVENT_SYSTEM_MOVESIZEEND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            )
        };
        Self {
            _fg_hook: (!fg.is_invalid()).then(|| OwnedWinEventHook::new(fg)),
            _move_hook: (!mv.is_invalid()).then(|| OwnedWinEventHook::new(mv)),
        }
    }
}

impl Drop for FullscreenHook {
    fn drop(&mut self) {
        TARGET_HWND.store(0, Ordering::Release);
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    let raw = TARGET_HWND.load(Ordering::Acquire);
    if raw != 0 {
        let target = HWND(raw as *mut c_void);
        // SAFETY: TARGET_HWND is cleared before window destruction; PostMessageW fails harmlessly if gone.
        let _ = PostMessageW(Some(target), WM_APP_FULLSCREEN_CHECK, WPARAM(0), LPARAM(0));
    }
}

pub fn is_fullscreen_active(own_hwnd: HWND) -> bool {
    // Stage 1: OS notification state (exclusive D3D fullscreen, presentation mode, busy).
    // SAFETY: Queries global shell state with no borrowed buffers.
    if let Ok(state) = unsafe { SHQueryUserNotificationState() } {
        if state == QUNS_BUSY
            || state == QUNS_RUNNING_D3D_FULL_SCREEN
            || state == QUNS_PRESENTATION_MODE
        {
            return true;
        }
    }

    // Stage 2: Borderless fullscreen geometry check on the same monitor hosting Robi.
    // SAFETY: Returns foreground HWND or null; never dereferenced.
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() || fg == own_hwnd {
        return false;
    }
    // SAFETY: Queries iconic (minimized) state of live HWND.
    if unsafe { IsIconic(fg) }.as_bool() {
        return false;
    }

    let mut cloaked: u32 = 0;
    // SAFETY: DWMWA_CLOAKED writes a 4-byte BOOL/u32 into stack local.
    let cloak_res = unsafe {
        DwmGetWindowAttribute(
            fg,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    if cloak_res.is_ok() && cloaked != 0 {
        return false;
    }

    let mut class_buf = [0u16; 64];
    // SAFETY: class_buf has fixed length matching the buffer count argument.
    let len = unsafe { GetClassNameW(fg, &mut class_buf) };
    if len > 0 {
        let cls = String::from_utf16_lossy(&class_buf[..len as usize]);
        if is_ignored_shell_class(&cls) {
            return false;
        }
    }

    // SAFETY: Queries monitor hosting own_hwnd and fg.
    let own_mon = unsafe { MonitorFromWindow(own_hwnd, MONITOR_DEFAULTTONEAREST) };
    // SAFETY: Queries monitor hosting fg.
    let fg_mon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    if own_mon != fg_mon {
        return false;
    }

    let mut mon_info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: cbSize initialized properly.
    if !unsafe { GetMonitorInfoW(own_mon, &mut mon_info) }.as_bool() {
        return false;
    }
    let mut fg_rect = RECT::default();
    // SAFETY: fg_rect is valid writable stack storage.
    if unsafe { GetWindowRect(fg, &mut fg_rect) }.is_err() {
        return false;
    }

    rect_covers_monitor(fg_rect, mon_info.rcMonitor)
}

fn is_ignored_shell_class(cls: &str) -> bool {
    matches!(
        cls,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
    )
}

pub fn rect_covers_monitor(fg: RECT, mon: RECT) -> bool {
    // Allow 1px tolerance for borderless scaling rounding on fractional DPI displays.
    fg.left <= mon.left + 1
        && fg.top <= mon.top + 1
        && fg.right >= mon.right - 1
        && fg.bottom >= mon.bottom - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_borderless_fullscreen_rect() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(rect_covers_monitor(mon, mon));
        assert!(rect_covers_monitor(
            RECT {
                left: 1,
                top: 0,
                right: 1919,
                bottom: 1080
            },
            mon
        ));
        assert!(!rect_covers_monitor(
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040
            },
            mon
        ));
    }

    #[test]
    fn ignores_shell_classes() {
        assert!(is_ignored_shell_class("Progman"));
        assert!(is_ignored_shell_class("WorkerW"));
        assert!(!is_ignored_shell_class("Chrome_WidgetWin_1"));
    }
}
