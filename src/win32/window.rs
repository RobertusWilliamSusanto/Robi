use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GlobalFree, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetSystemMetrics, GetWindowLongPtrW, LoadCursorW, LoadImageW,
    RegisterClassExW, SetWindowLongPtrW, SetWindowPos, SystemParametersInfoW, GWL_EXSTYLE, HICON,
    HWND_TOPMOST, IDC_ARROW, IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED, SM_CXICON, SM_CXSMICON,
    SM_CYICON, SM_CYSMICON, SPI_GETCLIENTAREAANIMATION, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::guards::{OwnedHicon, OwnedHwnd};
use super::{wide_null, RobiError};

pub const IDI_APP_ICON: u16 = 101;

pub const WM_APP_TRAY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;
pub const WM_APP_FULLSCREEN_CHECK: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;
pub const WM_APP_WORKER_EVENT: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 3;
pub const WM_APP_EDIT_SUBMIT: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 4;
pub const WM_APP_EDIT_ESCAPE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 5;
pub const WM_APP_EDIT_CHANGED: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 6;
pub const WM_APP_EDIT_FOCUS_LOST: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 7;

pub const IDT_ANIMATION: usize = 1;
pub const IDT_EYE_BLINK_DELAY: usize = 2;
pub const IDT_EYE_SLEEP: usize = 3;
pub const IDT_POMODORO_WAKE: usize = 4;
pub const IDT_POMODORO_UI: usize = 5;
pub const IDT_ALERT_AUTOCOLLAPSE: usize = 6;
pub const IDT_BRIGHTNESS_DEBOUNCE: usize = 7;
pub const IDT_HW_POLL: usize = 8;
pub const IDT_IDLE_STYLE: usize = 9;
pub const IDT_HOVER_LEAVE: usize = 10;
pub const IDT_GAMING_NOTIF_REVERT: usize = 11;
pub const IDT_NOTES_AUTOSAVE: usize = 12;
pub const IDT_LYRICS_DEBOUNCE: usize = 13;
pub const IDT_LYRICS_TICK: usize = 14;
pub const IDT_LINK_PAIR_TIMEOUT: usize = 15;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorLayout {
    pub rc_monitor: RECT,
    pub rc_work: RECT,
    pub dpi_scale: f32,
}

impl Default for MonitorLayout {
    fn default() -> Self {
        Self {
            rc_monitor: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            rc_work: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            dpi_scale: 1.0,
        }
    }
}

pub fn init_dpi_awareness() {
    // SAFETY: Called once before any HWND exists; harmlessly returns Err if manifest already set it.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

pub fn animations_enabled() -> bool {
    let mut enabled: i32 = 1;
    // SAFETY: Passing valid pointer to stack i32 matching SPI_GETCLIENTAREAANIMATION contract.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut i32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && enabled != 0
}

pub fn primary_monitor_bounds() -> MonitorLayout {
    // SAFETY: MonitorFromPoint queries OS display topology with no borrowed pointers.
    let hmon = unsafe {
        MonitorFromPoint(
            windows::Win32::Foundation::POINT { x: 0, y: 0 },
            MONITOR_DEFAULTTONEAREST,
        )
    };
    monitor_layout_from_hmonitor(hmon, None)
}

pub fn monitor_bounds_for_window(hwnd: HWND) -> MonitorLayout {
    // SAFETY: hwnd is a live top-level window on the UI thread.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    monitor_layout_from_hmonitor(hmon, Some(hwnd))
}

pub fn window_dpi(hwnd: HWND) -> u32 {
    // SAFETY: hwnd is a live top-level window on the UI thread; returns 0 on failure.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi > 0 {
        dpi
    } else {
        96
    }
}

pub fn small_icon_size_for_dpi(dpi: u32) -> (i32, i32) {
    // SAFETY: Queries DPI-aware small icon dimensions (used by tray and title bar).
    let cx = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) };
    let cy = unsafe { GetSystemMetricsForDpi(SM_CYSMICON, dpi) };
    if cx > 0 && cy > 0 {
        (cx, cy)
    } else {
        // SAFETY: Fallback to standard system metrics when DPI call returns 0.
        let sx = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
        let sy = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);
        (sx, sy)
    }
}

pub fn load_app_icon(width: i32, height: i32) -> Option<OwnedHicon> {
    // SAFETY: NULL module name retrieves the current executable HMODULE.
    let hmod = unsafe { GetModuleHandleW(None) }.ok()?;
    let hinst: HINSTANCE = hmod.into();
    // SAFETY: Loads integer resource IDI_APP_ICON (101) as a private non-shared icon handle.
    let handle = unsafe {
        LoadImageW(
            Some(hinst),
            PCWSTR(IDI_APP_ICON as usize as *const u16),
            IMAGE_ICON,
            width,
            height,
            LR_DEFAULTCOLOR,
        )
    }
    .ok()?;
    let icon = HICON(handle.0);
    (!icon.is_invalid()).then(|| OwnedHicon::new(icon))
}

fn load_shared_class_icon(hinst: HINSTANCE, cx: i32, cy: i32) -> HICON {
    // SAFETY: LR_SHARED icon is owned by Windows for the lifetime of the module.
    unsafe {
        LoadImageW(
            Some(hinst),
            PCWSTR(IDI_APP_ICON as usize as *const u16),
            IMAGE_ICON,
            cx,
            cy,
            LR_SHARED | LR_DEFAULTCOLOR,
        )
    }
    .map(|h| HICON(h.0))
    .unwrap_or_default()
}

pub fn capture_mouse(hwnd: HWND) {
    // SAFETY: Captures pointer input to our UI-thread window during slider drag.
    unsafe { SetCapture(hwnd) };
}

pub fn release_mouse() {
    // SAFETY: Releases pointer capture acquired by capture_mouse on the UI thread.
    let _ = unsafe { ReleaseCapture() };
}

pub fn copy_text_to_clipboard(hwnd: HWND, text: &str) -> bool {
    let utf16 = wide_null(text);
    let byte_len = utf16.len() * std::mem::size_of::<u16>();

    // SAFETY: Opens clipboard for this window; always paired with CloseClipboard below.
    if unsafe { OpenClipboard(Some(hwnd)) }.is_err() {
        return false;
    }
    // SAFETY: Clears previous clipboard contents while open.
    let _ = unsafe { EmptyClipboard() };

    let ok = (|| {
        // SAFETY: Allocates moveable global memory required by CF_UNICODETEXT.
        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) }.ok()?;
        // SAFETY: Locks global memory block for writing.
        let dst = unsafe { GlobalLock(hmem) } as *mut u16;
        if dst.is_null() {
            // SAFETY: Allocation succeeded but lock failed; free immediately.
            let _ = unsafe { GlobalFree(Some(hmem)) };
            return None;
        }
        // SAFETY: dst points to byte_len writable bytes matching utf16.
        unsafe {
            std::ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
            let _ = GlobalUnlock(hmem);
        }
        let handle = windows::Win32::Foundation::HANDLE(hmem.0);
        // SAFETY: On success, Windows takes ownership of hmem; free only on error.
        if unsafe { SetClipboardData(CF_UNICODETEXT.0 as u32, Some(handle)) }.is_err() {
            let _ = unsafe { GlobalFree(Some(hmem)) };
            return None;
        }
        Some(())
    })()
    .is_some();

    // SAFETY: Pairs with OpenClipboard above.
    let _ = unsafe { CloseClipboard() };
    ok
}

/// Exact-string allowlist for Windows Settings URIs.
pub fn is_allowed_settings_uri(uri: &str) -> bool {
    matches!(
        uri,
        "ms-settings:"
            | "ms-settings:network-wifi"
            | "ms-settings:bluetooth"
            | "ms-settings:network-airplanemode"
            | "ms-settings:batterysaver"
            | "ms-settings:easeofaccess"
            | "ms-settings:camera"
            | "ms-settings:apps-volume"
            | "ms-settings:sound"
            | "ms-settings:privacy-notifications"
    )
}

/// Launches an allowlisted `ms-settings:` URI via ShellExecuteW.
pub fn open_settings_uri(uri: &str) -> bool {
    if !is_allowed_settings_uri(uri) {
        return false;
    }
    let op = wide_null("open");
    let target = wide_null(uri);
    // SAFETY: ShellExecuteW receives an exact-allowlisted null-terminated ms-settings: URI.
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    (res.0 as isize) > 32
}

/// Launches an external browser URL strictly allowing `https://` targets without control chars.
pub fn open_external_url(url: &str) -> bool {
    if !url.starts_with("https://") || url.chars().any(char::is_control) {
        return false;
    }
    let op = wide_null("open");
    let target = wide_null(url);
    // SAFETY: ShellExecuteW receives validated null-terminated https:// URL.
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    (res.0 as isize) > 32
}

pub fn atomic_replace_file(src: &Path, dst: &Path) -> Result<(), RobiError> {
    let src_w = wide_null(&src.to_string_lossy());
    let dst_w = wide_null(&dst.to_string_lossy());
    // SAFETY: Replaces target atomically using valid null-terminated UTF-16 paths.
    unsafe {
        MoveFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| RobiError::from_hr("MoveFileExW", e))
}

/// Opens the native Windows file picker via IFileOpenDialog (STA UI thread).
pub fn pick_file_for_link(hwnd: HWND) -> Option<std::path::PathBuf> {
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST,
        SIGDN_FILESYSPATH,
    };

    // SAFETY: Main UI thread is initialized as COM STA; dialog object is released on drop.
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;
    // SAFETY: Sets standard file-must-exist flags without modifying process CWD.
    unsafe {
        let _ = dialog.SetOptions(FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR);
        dialog.Show(Some(hwnd)).ok()?;
    }
    // SAFETY: Retrieves selected shell item and allocates display path freed by CoTaskMemFree.
    let item = unsafe { dialog.GetResult() }.ok()?;
    let pwstr = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
    let path_res = unsafe { pwstr.to_string() };
    unsafe { CoTaskMemFree(Some(pwstr.0 as *const std::ffi::c_void)) };
    path_res.ok().map(std::path::PathBuf::from)
}

fn monitor_layout_from_hmonitor(
    hmon: windows::Win32::Graphics::Gdi::HMONITOR,
    hwnd: Option<HWND>,
) -> MonitorLayout {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: cbSize is initialized properly and info lives on the stack for the duration of the call.
    let got_info = unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool();
    if !got_info {
        return MonitorLayout::default();
    }

    let dpi = if let Some(w) = hwnd {
        window_dpi(w)
    } else {
        let mut dx = 96u32;
        let mut dy = 96u32;
        // SAFETY: hmon is valid and out pointers are valid stack locals.
        let res = unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
        if res.is_ok() && dx > 0 {
            dx
        } else {
            96
        }
    };

    MonitorLayout {
        rc_monitor: info.rcMonitor,
        rc_work: info.rcWork,
        dpi_scale: (dpi as f32 / 96.0).max(1.0),
    }
}

/// Centers a DIP rectangle horizontally along the top edge, clearing a top-docked taskbar.
pub fn compute_pill_rect(
    layout: MonitorLayout,
    width_dip: f32,
    height_dip: f32,
    top_offset_dip: f32,
) -> RECT {
    compute_pill_rect_shifted(layout, width_dip, height_dip, top_offset_dip, 0)
}

/// Same as `compute_pill_rect` with an optional discrete horizontal OLED pixel shift (`-2/0/+2`).
pub fn compute_pill_rect_shifted(
    layout: MonitorLayout,
    width_dip: f32,
    height_dip: f32,
    top_offset_dip: f32,
    x_shift_px: i32,
) -> RECT {
    let w = (width_dip * layout.dpi_scale).round() as i32;
    let h = (height_dip * layout.dpi_scale).round() as i32;
    let top_gap = (top_offset_dip * layout.dpi_scale).round() as i32;

    let base_top = if layout.rc_work.top > layout.rc_monitor.top {
        layout.rc_work.top
    } else {
        layout.rc_monitor.top
    };
    let mon_w = layout.rc_monitor.right - layout.rc_monitor.left;
    let left = layout.rc_monitor.left + (mon_w - w) / 2 + x_shift_px;
    let top = base_top + top_gap;

    RECT {
        left,
        top,
        right: left + w,
        bottom: top + h,
    }
}

/// Positions the static `GamingHud` pill at top-center or top-right of the active monitor.
pub fn compute_gaming_hud_rect(
    layout: MonitorLayout,
    width_dip: f32,
    height_dip: f32,
    top_offset_dip: f32,
    top_right: bool,
) -> RECT {
    if !top_right {
        return compute_pill_rect(layout, width_dip, height_dip, top_offset_dip);
    }
    let w = (width_dip * layout.dpi_scale).round() as i32;
    let h = (height_dip * layout.dpi_scale).round() as i32;
    let top_gap = (top_offset_dip * layout.dpi_scale).round() as i32;
    let right_margin = (12.0 * layout.dpi_scale).round() as i32;
    let base_top = if layout.rc_work.top > layout.rc_monitor.top {
        layout.rc_work.top
    } else {
        layout.rc_monitor.top
    };
    let right = layout.rc_monitor.right - right_margin;
    let left = right - w;
    let top = base_top + top_gap;
    RECT {
        left,
        top,
        right,
        bottom: top + h,
    }
}

/// Re-asserts topmost Z-order without moving, resizing, or activating the window.
pub fn assert_topmost(hwnd: HWND) {
    // SAFETY: Re-asserts HWND_TOPMOST on our own live UI-thread window without stealing focus.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
}

pub fn set_no_activate(hwnd: HWND, no_activate: bool) {
    // SAFETY: hwnd is a valid window owned by this thread.
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    let flag = WS_EX_NOACTIVATE.0 as isize;
    let next = if no_activate { ex | flag } else { ex & !flag };
    if next != ex {
        // SAFETY: Setting WS_EX_NOACTIVATE on our own top-level HWND is valid on the UI thread.
        unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next) };
    }
}

/// Toggles `WS_EX_TRANSPARENT` and flushes frame state via `SWP_FRAMECHANGED` for cross-process click-through.
pub fn set_click_through(hwnd: HWND, click_through: bool) {
    // SAFETY: hwnd is a valid window owned by this thread.
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    let flag = WS_EX_TRANSPARENT.0 as isize;
    let next = if click_through { ex | flag } else { ex & !flag };
    if next != ex {
        // SAFETY: Updating extended style and flushing SWP_FRAMECHANGED on our UI-thread HWND.
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

pub fn register_and_create_main_window(
    class_name: &str,
    wndproc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    initial_rect: RECT,
) -> Result<OwnedHwnd, RobiError> {
    // SAFETY: NULL module name retrieves the current executable HMODULE.
    let hmod =
        unsafe { GetModuleHandleW(None) }.map_err(|e| RobiError::from_hr("GetModuleHandleW", e))?;
    let hinst: HINSTANCE = hmod.into();
    let cls_w = wide_null(class_name);
    let title_w = wide_null("Robi");

    // SAFETY: Loading a stock system cursor with null HINSTANCE is always valid.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    // SAFETY: Querying standard icon metric sizes.
    let icon_big = load_shared_class_icon(hinst, unsafe { GetSystemMetrics(SM_CXICON) }, unsafe {
        GetSystemMetrics(SM_CYICON)
    });
    // SAFETY: Querying standard small icon metric sizes.
    let icon_sm = load_shared_class_icon(hinst, unsafe { GetSystemMetrics(SM_CXSMICON) }, unsafe {
        GetSystemMetrics(SM_CYSMICON)
    });

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        hIcon: icon_big,
        hIconSm: icon_sm,
        hCursor: cursor,
        lpszClassName: PCWSTR(cls_w.as_ptr()),
        ..Default::default()
    };

    // SAFETY: cls_w remains pinned on stack throughout RegisterClassExW.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        return Err(RobiError::last_win32("RegisterClassExW"));
    }

    let ex_style = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let w = initial_rect.right - initial_rect.left;
    let h = initial_rect.bottom - initial_rect.top;

    // SAFETY: Class is registered above, title/class pointers live for the call, no parent window.
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(cls_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_POPUP,
            initial_rect.left,
            initial_rect.top,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        )
    }
    .map_err(|e| RobiError::from_hr("CreateWindowExW", e))?;

    Ok(OwnedHwnd::new(hwnd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centers_pill_at_100_and_150_dpi() {
        let layout_100 = MonitorLayout {
            rc_monitor: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            rc_work: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            dpi_scale: 1.0,
        };
        let r1 = compute_pill_rect(layout_100, 180.0, 28.0, 6.0);
        assert_eq!((r1.left, r1.top, r1.right, r1.bottom), (870, 6, 1050, 34));

        let layout_top_bar = MonitorLayout {
            rc_monitor: RECT {
                left: 1920,
                top: 0,
                right: 3840,
                bottom: 1080,
            },
            rc_work: RECT {
                left: 1920,
                top: 40,
                right: 3840,
                bottom: 1080,
            },
            dpi_scale: 1.5,
        };
        let r2 = compute_pill_rect(layout_top_bar, 180.0, 28.0, 6.0);
        assert_eq!(r2.right - r2.left, 270);
        assert_eq!(r2.bottom - r2.top, 42);
        assert_eq!(r2.top, 49);
        assert_eq!(r2.left, 1920 + (1920 - 270) / 2);
    }

    #[test]
    fn positions_gaming_hud_center_and_top_right() {
        let l100 = MonitorLayout::default();
        let center = compute_gaming_hud_rect(l100, 304.0, 26.0, 6.0, false);
        assert_eq!(
            (center.left, center.top, center.right, center.bottom),
            (808, 6, 1112, 32)
        );
        let right = compute_gaming_hud_rect(l100, 304.0, 26.0, 6.0, true);
        assert_eq!(
            (right.left, right.top, right.right, right.bottom),
            (1604, 6, 1908, 32)
        );

        let l150 = MonitorLayout {
            rc_monitor: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            rc_work: RECT {
                left: 0,
                top: 40,
                right: 1920,
                bottom: 1080,
            },
            dpi_scale: 1.5,
        };
        let r150 = compute_gaming_hud_rect(l150, 304.0, 26.0, 6.0, true);
        assert_eq!(r150.right, 1920 - 18);
        assert_eq!(r150.right - r150.left, 456);
        assert_eq!(r150.bottom - r150.top, 39);
        assert_eq!(r150.top, 49);
    }

    #[test]
    fn settings_uri_allowlist_is_exact() {
        let allowed = [
            "ms-settings:",
            "ms-settings:network-wifi",
            "ms-settings:bluetooth",
            "ms-settings:network-airplanemode",
            "ms-settings:batterysaver",
            "ms-settings:easeofaccess",
            "ms-settings:camera",
            "ms-settings:apps-volume",
            "ms-settings:sound",
            "ms-settings:privacy-notifications",
        ];
        for uri in allowed {
            assert!(is_allowed_settings_uri(uri), "expected allowed: {uri}");
        }
        let rejected = [
            "",
            "ms-settings:network-wifi&foo=1",
            "ms-settings:network-wifi\n",
            "ms-settings:privacy",
            "cmd.exe",
            "javascript:alert(1)",
            "http://example.com",
            "https://example.com",
            "ms-settings:sound ",
        ];
        for uri in rejected {
            assert!(!is_allowed_settings_uri(uri), "expected rejected: {uri}");
        }
    }
}
