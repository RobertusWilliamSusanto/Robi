#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod modules;
mod render;
mod state;
mod storage;
mod win32;

use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DispatchMessageW, GetMessageW, ShowWindow, TranslateMessage, MSG,
    SW_SHOWNOACTIVATE, WM_NCDESTROY,
};

use app::App;
use render::animation::{COLLAPSED_H_DIP, COLLAPSED_IDLE_W_DIP, COLLAPSED_TOP_DIP};
use win32::guards::OwnedHandle;
use win32::window::{
    compute_pill_rect, init_dpi_awareness, primary_monitor_bounds, register_and_create_main_window,
};
use win32::{wide_null, RobiError};

static APP_PTR: AtomicPtr<App> = AtomicPtr::new(ptr::null_mut());

fn main() {
    if let Err(err) = run() {
        if matches!(err, RobiError::AlreadyRunning) {
            return;
        }
        eprintln!("Robi failed to start: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), RobiError> {
    let mutex_name = wide_null("Local\\RobiSingleInstanceMutex");
    // SAFETY: Creates a named single-instance mutex with default security and valid UTF-16 name.
    let mutex = OwnedHandle::new(
        unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) }
            .map_err(|e| RobiError::from_hr("CreateMutexW", e))?,
    );
    if mutex.is_invalid() {
        return Err(RobiError::last_win32("CreateMutexW"));
    }
    // SAFETY: Reads thread-local last error set by CreateMutexW.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err(RobiError::AlreadyRunning);
    }

    init_dpi_awareness();

    let layout = primary_monitor_bounds();
    let initial_rect = compute_pill_rect(
        layout,
        COLLAPSED_IDLE_W_DIP,
        COLLAPSED_H_DIP,
        COLLAPSED_TOP_DIP,
    );
    let mut hwnd = register_and_create_main_window("RobiNotchWindowClass", wndproc, initial_rect)?;

    let mut app = Box::new(App::new(hwnd.raw())?);
    APP_PTR.store(&mut *app, Ordering::Release);

    // SAFETY: Shows the collapsed pill without stealing focus from active apps.
    let _ = unsafe { ShowWindow(hwnd.raw(), SW_SHOWNOACTIVATE) };

    // Blocking event loop: 0.0% CPU and 0 GPU frames when collapsed/idle.
    let mut msg = MSG::default();
    loop {
        // SAFETY: msg is valid writable stack storage; returns 0 on WM_QUIT, -1 on error.
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: msg was populated by GetMessageW above.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    APP_PTR.store(ptr::null_mut(), Ordering::Release);
    hwnd.disarm();
    drop(app);
    drop(mutex);
    Ok(())
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = APP_PTR.load(Ordering::Acquire);
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let res = (*ptr).handle_message(msg, wparam, lparam);
    if msg == WM_NCDESTROY {
        APP_PTR.store(ptr::null_mut(), Ordering::Release);
    }
    res
}
