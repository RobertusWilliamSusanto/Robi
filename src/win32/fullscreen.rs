use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, IsIconic, IsZoomed,
    PostMessageW, CHILDID_SELF, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MOVESIZEEND, GWL_STYLE, OBJID_WINDOW,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_CAPTION, WS_THICKFRAME,
};

use super::guards::OwnedWinEventHook;
use super::window::WM_APP_FULLSCREEN_CHECK;

static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static CHECK_PENDING: AtomicBool = AtomicBool::new(false);

pub fn clear_fullscreen_check_pending() {
    CHECK_PENDING.store(false, Ordering::Release);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QunsState {
    Other,
    Busy,
    RunningD3dFullScreen,
    PresentationMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FullscreenCandidate {
    pub quns: QunsState,
    pub same_monitor: bool,
    pub is_own_or_invalid: bool,
    pub is_iconic: bool,
    pub is_cloaked: bool,
    pub is_ignored_shell_class: bool,
    pub is_zoomed: bool,
    pub has_standard_frame: bool,
    pub visible_rect: RECT,
    pub monitor_rect: RECT,
}

pub struct FullscreenHook {
    _fg_hook: Option<OwnedWinEventHook>,
    _move_hook: Option<OwnedWinEventHook>,
    _min_hook: Option<OwnedWinEventHook>,
    _loc_hook: Option<OwnedWinEventHook>,
}

impl FullscreenHook {
    pub fn install(hwnd: HWND) -> Self {
        TARGET_HWND.store(hwnd.0 as isize, Ordering::Release);
        CHECK_PENDING.store(false, Ordering::Release);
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
        // SAFETY: Same contract for minimize-restore events to re-assert topmost Z-order.
        let min_end = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_MINIMIZEEND,
                EVENT_SYSTEM_MINIMIZEEND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            )
        };
        // SAFETY: Catches same-window F11 transitions on the foreground window (filtered inside callback).
        let loc = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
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
            _min_hook: (!min_end.is_invalid()).then(|| OwnedWinEventHook::new(min_end)),
            _loc_hook: (!loc.is_invalid()).then(|| OwnedWinEventHook::new(loc)),
        }
    }
}

impl Drop for FullscreenHook {
    fn drop(&mut self) {
        TARGET_HWND.store(0, Ordering::Release);
        CHECK_PENDING.store(false, Ordering::Release);
    }
}

pub fn should_handle_win_event(
    event: u32,
    id_object: i32,
    id_child: i32,
    is_foreground: bool,
) -> bool {
    if event == EVENT_OBJECT_LOCATIONCHANGE {
        id_object == OBJID_WINDOW.0 && id_child == CHILDID_SELF as i32 && is_foreground
    } else {
        true
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event == EVENT_OBJECT_LOCATIONCHANGE {
        if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid() {
            return;
        }
        // SAFETY: Compares HWND token without dereferencing.
        if GetForegroundWindow() != hwnd {
            return;
        }
    } else if !should_handle_win_event(event, id_object, id_child, true) {
        return;
    }

    let raw = TARGET_HWND.load(Ordering::Acquire);
    if raw != 0 && !CHECK_PENDING.swap(true, Ordering::AcqRel) {
        let target = HWND(raw as *mut c_void);
        // SAFETY: TARGET_HWND is cleared before window destruction; PostMessageW fails harmlessly if gone.
        let _ = PostMessageW(Some(target), WM_APP_FULLSCREEN_CHECK, WPARAM(0), LPARAM(0));
    }
}

/// Pure fullscreen classifier; never hides Robi for maximized normal/Chromium/Electron apps.
pub fn classify_fullscreen(c: FullscreenCandidate) -> bool {
    if c.is_own_or_invalid
        || c.is_iconic
        || c.is_cloaked
        || c.is_ignored_shell_class
        || !c.same_monitor
    {
        return false;
    }
    if matches!(
        c.quns,
        QunsState::RunningD3dFullScreen | QunsState::PresentationMode
    ) {
        return true;
    }
    // Normal maximized windows keep standard framing (WS_CAPTION | WS_THICKFRAME) or respect rcWork.
    // Borderless windows dropping framing and covering 100% of rcMonitor qualify as fullscreen
    // even when IsZoomed(fg) == TRUE (such as Chrome/Edge F11 from a maximized state).
    if c.has_standard_frame {
        return false;
    }
    if !rect_covers_monitor(c.visible_rect, c.monitor_rect) {
        return false;
    }
    true
}

pub fn is_fullscreen_active(own_hwnd: HWND) -> bool {
    // SAFETY: Returns foreground HWND or null; never dereferenced.
    let fg = unsafe { GetForegroundWindow() };
    let is_own_or_invalid = fg.is_invalid() || fg == own_hwnd;
    if is_own_or_invalid {
        return false;
    }

    // SAFETY: Queries iconic (minimized) state of live HWND.
    let is_iconic = unsafe { IsIconic(fg) }.as_bool();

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
    let is_cloaked = cloak_res.is_ok() && cloaked != 0;

    let mut class_buf = [0u16; 64];
    // SAFETY: class_buf has fixed length matching the buffer count argument.
    let len = unsafe { GetClassNameW(fg, &mut class_buf) };
    let ignored_shell = if len > 0 {
        let cls = String::from_utf16_lossy(&class_buf[..len as usize]);
        is_ignored_shell_class(&cls)
    } else {
        false
    };

    // SAFETY: Queries monitor hosting own_hwnd and fg.
    let own_mon = unsafe { MonitorFromWindow(own_hwnd, MONITOR_DEFAULTTONEAREST) };
    // SAFETY: Queries monitor hosting fg.
    let fg_mon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    let same_monitor = own_mon == fg_mon;

    let mut mon_info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: cbSize initialized properly.
    if !unsafe { GetMonitorInfoW(own_mon, &mut mon_info) }.as_bool() {
        return false;
    }

    // SAFETY: Queries maximized state of live foreground HWND.
    let is_zoomed = unsafe { IsZoomed(fg) }.as_bool();
    // SAFETY: Reads standard style bitmask of live foreground HWND.
    let style = unsafe { GetWindowLongW(fg, GWL_STYLE) } as u32;
    let has_standard_frame = (style & (WS_CAPTION.0 | WS_THICKFRAME.0)) != 0;

    // Prefer visible DWM extended frame bounds so ~8px invisible resize borders do not trigger false positives.
    let mut visible_rect = RECT::default();
    // SAFETY: DWMWA_EXTENDED_FRAME_BOUNDS writes a RECT into stack local.
    let dwm_rect_res = unsafe {
        DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut visible_rect as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if dwm_rect_res.is_err() {
        // SAFETY: Fallback to GetWindowRect only when DWM extended bounds are unavailable.
        if unsafe { GetWindowRect(fg, &mut visible_rect) }.is_err() {
            return false;
        }
    }

    // SAFETY: Queries global shell state with no borrowed buffers.
    let quns = match unsafe { SHQueryUserNotificationState() } {
        Ok(s) if s == QUNS_RUNNING_D3D_FULL_SCREEN => QunsState::RunningD3dFullScreen,
        Ok(s) if s == QUNS_PRESENTATION_MODE => QunsState::PresentationMode,
        Ok(s) if s == QUNS_BUSY => QunsState::Busy,
        _ => QunsState::Other,
    };

    classify_fullscreen(FullscreenCandidate {
        quns,
        same_monitor,
        is_own_or_invalid,
        is_iconic,
        is_cloaked,
        is_ignored_shell_class: ignored_shell,
        is_zoomed,
        has_standard_frame,
        visible_rect,
        monitor_rect: mon_info.rcMonitor,
    })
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

    fn base_candidate() -> FullscreenCandidate {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        FullscreenCandidate {
            quns: QunsState::Other,
            same_monitor: true,
            is_own_or_invalid: false,
            is_iconic: false,
            is_cloaked: false,
            is_ignored_shell_class: false,
            is_zoomed: false,
            has_standard_frame: false,
            visible_rect: mon,
            monitor_rect: mon,
        }
    }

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

    #[test]
    fn maximized_chromium_or_electron_is_not_fullscreen() {
        let mut framed = base_candidate();
        framed.is_zoomed = true;
        framed.has_standard_frame = true;
        assert!(!classify_fullscreen(framed));

        let mut work_area = base_candidate();
        work_area.is_zoomed = true;
        work_area.has_standard_frame = false;
        work_area.visible_rect = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert!(!classify_fullscreen(work_area));
    }

    #[test]
    fn zoomed_borderless_f11_covering_monitor_hides_robi() {
        let mut c = base_candidate();
        c.is_zoomed = true;
        c.has_standard_frame = false;
        assert!(classify_fullscreen(c));
    }

    #[test]
    fn normal_window_with_smaller_dwm_bounds_is_not_fullscreen() {
        let mut c = base_candidate();
        // Simulates visible DWM bounds inset from raw ~8px invisible shadow border.
        c.visible_rect = RECT {
            left: 8,
            top: 0,
            right: 1912,
            bottom: 1032,
        };
        c.has_standard_frame = true;
        assert!(!classify_fullscreen(c));
    }

    #[test]
    fn quns_busy_with_zoomed_or_framed_window_is_not_fullscreen() {
        let mut zoomed = base_candidate();
        zoomed.quns = QunsState::Busy;
        zoomed.is_zoomed = true;
        zoomed.visible_rect = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert!(!classify_fullscreen(zoomed));

        let mut framed = base_candidate();
        framed.quns = QunsState::Busy;
        framed.has_standard_frame = true;
        assert!(!classify_fullscreen(framed));
    }

    #[test]
    fn location_change_filter_accepts_only_foreground_window_self() {
        assert!(!should_handle_win_event(
            EVENT_OBJECT_LOCATIONCHANGE,
            OBJID_WINDOW.0 + 1,
            CHILDID_SELF as i32,
            true,
        ));
        assert!(!should_handle_win_event(
            EVENT_OBJECT_LOCATIONCHANGE,
            OBJID_WINDOW.0,
            1,
            true,
        ));
        assert!(!should_handle_win_event(
            EVENT_OBJECT_LOCATIONCHANGE,
            OBJID_WINDOW.0,
            CHILDID_SELF as i32,
            false,
        ));
        assert!(should_handle_win_event(
            EVENT_OBJECT_LOCATIONCHANGE,
            OBJID_WINDOW.0,
            CHILDID_SELF as i32,
            true,
        ));
        assert!(should_handle_win_event(
            EVENT_SYSTEM_FOREGROUND,
            0,
            0,
            false,
        ));
    }

    #[test]
    fn true_unzoomed_f11_fullscreen_on_same_monitor_hides_robi() {
        let c = base_candidate();
        assert!(classify_fullscreen(c));
    }

    #[test]
    fn fullscreen_on_other_monitor_does_not_hide_robi() {
        let mut c = base_candidate();
        c.same_monitor = false;
        assert!(!classify_fullscreen(c));

        c.quns = QunsState::RunningD3dFullScreen;
        assert!(!classify_fullscreen(c));
    }

    #[test]
    fn d3d_fullscreen_on_same_monitor_hides_robi() {
        let mut c = base_candidate();
        c.quns = QunsState::RunningD3dFullScreen;
        c.is_zoomed = true;
        assert!(classify_fullscreen(c));
    }
}
