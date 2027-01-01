use std::ffi::c_void;
use std::ptr;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, GetCursorPos, RegisterWindowMessageW,
    SetForegroundWindow, TrackPopupMenu, ICONINFO, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON,
};

use super::guards::{OwnedHbitmap, OwnedHicon, OwnedHmenu};
use super::window::{load_app_icon, small_icon_size_for_dpi, window_dpi, WM_APP_TRAY};
use super::{wide_null, RobiError};
use crate::render::dwrite::FONT_PRESETS;
use crate::render::eyes::IdleStyle;
use crate::storage::config::DEFAULT_FONT_FAMILY;

pub const IDM_TOGGLE_EXPAND: u32 = 1001;
pub const IDM_TOGGLE_SLEEP: u32 = 1002;
pub const IDM_EXIT: u32 = 1003;
pub const IDM_IDLE_COMPACT: u32 = 1004;
pub const IDM_IDLE_HAIRLINE: u32 = 1005;
pub const IDM_IDLE_AUTOHIDE: u32 = 1006;
pub const IDM_TOGGLE_AUTOSTART: u32 = 1007;
pub const IDM_TOGGLE_HIDE_FULLSCREEN: u32 = 1008;
pub const IDM_TOGGLE_GAMING: u32 = 1009;
pub const IDM_TOGGLE_GAMING_POS: u32 = 1010;
pub const IDM_OPEN_NOTIFY_SETTINGS: u32 = 1011;
pub const IDM_CHECK_UPDATES: u32 = 1012;
pub const IDM_OPEN_UPDATE: u32 = 1013;
pub const IDM_TOGGLE_LYRICS: u32 = 1014;
pub const IDM_FONT_PRESET_BASE: u32 = 1020;
pub const IDM_FONT_CUSTOM_INFO: u32 = 1029;
pub const IDM_LINK_TOGGLE: u32 = 1030;
pub const IDM_LINK_PAIR: u32 = 1031;
pub const IDM_LINK_PUSH_CLIP: u32 = 1032;
pub const IDM_LINK_AUTO_PUSH: u32 = 1033;
pub const IDM_LINK_UNPAIR: u32 = 1034;
pub const IDM_LINK_SEND_FILE: u32 = 1035;

const TRAY_ICON_ID: u32 = 1;

pub struct TrayIcon {
    hwnd: HWND,
    icon: OwnedHicon,
    added: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct TrayMenuState<'a> {
    pub is_disabled: bool,
    pub is_expanded: bool,
    pub idle_style: IdleStyle,
    pub hide_in_fullscreen: bool,
    pub gaming_enabled: bool,
    pub gaming_top_right: bool,
    pub gaming_notify_denied: bool,
    pub lyrics_enabled: bool,
    pub autostart_enabled: bool,
    pub active_font: &'a str,
    pub available_update_tag: Option<&'a str>,
    pub link_enabled: bool,
    pub link_paired: bool,
    pub link_auto_push: bool,
    pub link_peer_connected: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, tooltip: &str) -> Result<Self, RobiError> {
        let dpi = window_dpi(hwnd);
        let (cx, cy) = small_icon_size_for_dpi(dpi);
        let icon = match load_app_icon(cx, cy) {
            Some(ico) => ico,
            None => create_pill_icon()?,
        };
        let mut tray = Self {
            hwnd,
            icon,
            added: false,
        };
        tray.add(tooltip)?;
        Ok(tray)
    }

    pub fn add(&mut self, tooltip: &str) -> Result<(), RobiError> {
        let data = self.base_data(tooltip);
        // SAFETY: data.cbSize is set and hWnd/hIcon remain valid for the duration of Shell_NotifyIconW.
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool();
        if !ok {
            // Re-adding after explorer restart may fail if already present; try modify.
            // SAFETY: Same valid NOTIFYICONDATAW struct.
            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
        }
        self.added = true;
        Ok(())
    }

    pub fn update_tooltip(&self, tooltip: &str) {
        if !self.added {
            return;
        }
        let data = self.base_data(tooltip);
        // SAFETY: data is fully initialized and owned on the UI thread.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    pub fn show_balloon(&self, title: &str, body: &str) {
        if !self.added {
            return;
        }
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        copy_utf16(&mut data.szInfoTitle, title);
        copy_utf16(&mut data.szInfo, body);
        // SAFETY: data is fully initialized with null-terminated UTF-16 buffers.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    pub fn taskbar_created_message() -> u32 {
        let name = wide_null("TaskbarCreated");
        // SAFETY: name is a valid null-terminated UTF-16 string.
        unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) }
    }

    pub fn show_context_menu(&self, st: TrayMenuState<'_>) -> u32 {
        // SAFETY: Creating an unattached popup menu has no preconditions.
        let menu_raw = match unsafe { CreatePopupMenu() } {
            Ok(m) => m,
            Err(_) => return 0,
        };
        let menu = OwnedHmenu::new(menu_raw);

        let expand_label = wide_null(if st.is_expanded { "Collapse" } else { "Expand" });
        let sleep_label = wide_null(if st.is_disabled { "Wake up" } else { "Sleep" });
        let compact_label = wide_null("Idle: Compact");
        let hairline_label = wide_null("Idle: Hairline");
        let autohide_label = wide_null("Idle: Auto-Hide");
        let hide_fs_label = wide_null("Hide in fullscreen");
        let gaming_label = wide_null("Gaming Mode (Ctrl+Alt+G)");
        let gaming_pos_label = wide_null("Gaming HUD: Top-Right");
        let notify_settings_label = wide_null("Notification Peek: Open Privacy Settings");
        let lyrics_label = wide_null("Synced Lyrics");
        let font_label = wide_null("Font");
        let link_label = wide_null("Robi Link (LAN)");
        let link_toggle_label = wide_null(if st.link_enabled {
            "Disable Robi Link"
        } else {
            "Enable Robi Link"
        });
        let link_pair_label = wide_null("Pair Phone (QR)");
        let link_push_label = wide_null("Push Clipboard to Phone");
        let link_send_file_label = wide_null("Send File to Phone...");
        let link_auto_label = wide_null("Auto-push Clipboard");
        let link_unpair_label = wide_null("Unpair Phone");
        let autostart_label = wide_null("Start with Windows");
        let update_open_label = st
            .available_update_tag
            .map(|tag| wide_null(&format!("Update {tag} available (Open)")));
        let check_updates_label = wide_null("Check for Updates");
        let exit_label = wide_null("Exit Robi");

        let chk = |cond: bool| MF_STRING | if cond { MF_CHECKED } else { MF_UNCHECKED };

        // SAFETY: menu.raw() is valid and UTF-16 buffers live through AppendMenuW.
        unsafe {
            let _ = AppendMenuW(
                menu.raw(),
                MF_STRING,
                IDM_TOGGLE_EXPAND as usize,
                PCWSTR(expand_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu.raw(),
                MF_STRING,
                IDM_TOGGLE_SLEEP as usize,
                PCWSTR(sleep_label.as_ptr()),
            );
            let _ = AppendMenuW(menu.raw(), MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu.raw(),
                chk(st.idle_style == IdleStyle::Compact),
                IDM_IDLE_COMPACT as usize,
                PCWSTR(compact_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu.raw(),
                chk(st.idle_style == IdleStyle::Hairline),
                IDM_IDLE_HAIRLINE as usize,
                PCWSTR(hairline_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu.raw(),
                chk(st.idle_style == IdleStyle::AutoHide),
                IDM_IDLE_AUTOHIDE as usize,
                PCWSTR(autohide_label.as_ptr()),
            );
            let _ = AppendMenuW(menu.raw(), MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu.raw(),
                chk(st.hide_in_fullscreen),
                IDM_TOGGLE_HIDE_FULLSCREEN as usize,
                PCWSTR(hide_fs_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu.raw(),
                chk(st.gaming_enabled),
                IDM_TOGGLE_GAMING as usize,
                PCWSTR(gaming_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu.raw(),
                chk(st.gaming_top_right),
                IDM_TOGGLE_GAMING_POS as usize,
                PCWSTR(gaming_pos_label.as_ptr()),
            );
            if st.gaming_notify_denied {
                let _ = AppendMenuW(
                    menu.raw(),
                    MF_STRING,
                    IDM_OPEN_NOTIFY_SETTINGS as usize,
                    PCWSTR(notify_settings_label.as_ptr()),
                );
            }
            let _ = AppendMenuW(
                menu.raw(),
                chk(st.lyrics_enabled),
                IDM_TOGGLE_LYRICS as usize,
                PCWSTR(lyrics_label.as_ptr()),
            );
            // Robi Link submenu; disarm only after AppendMenuW(MF_POPUP) succeeds.
            if let Ok(link_raw) = CreatePopupMenu() {
                let mut link_menu = OwnedHmenu::new(link_raw);
                let _ = AppendMenuW(
                    link_menu.raw(),
                    chk(st.link_enabled),
                    IDM_LINK_TOGGLE as usize,
                    PCWSTR(link_toggle_label.as_ptr()),
                );
                let _ = AppendMenuW(
                    link_menu.raw(),
                    MF_STRING,
                    IDM_LINK_PAIR as usize,
                    PCWSTR(link_pair_label.as_ptr()),
                );
                let push_flags = if st.link_enabled && st.link_paired {
                    MF_STRING
                } else {
                    MF_STRING | MF_GRAYED
                };
                let _ = AppendMenuW(
                    link_menu.raw(),
                    push_flags,
                    IDM_LINK_PUSH_CLIP as usize,
                    PCWSTR(link_push_label.as_ptr()),
                );
                let file_flags = if st.link_enabled && st.link_paired && st.link_peer_connected {
                    MF_STRING
                } else {
                    MF_STRING | MF_GRAYED
                };
                let _ = AppendMenuW(
                    link_menu.raw(),
                    file_flags,
                    IDM_LINK_SEND_FILE as usize,
                    PCWSTR(link_send_file_label.as_ptr()),
                );
                let _ = AppendMenuW(
                    link_menu.raw(),
                    chk(st.link_auto_push),
                    IDM_LINK_AUTO_PUSH as usize,
                    PCWSTR(link_auto_label.as_ptr()),
                );
                if st.link_paired {
                    let _ = AppendMenuW(link_menu.raw(), MF_SEPARATOR, 0, None);
                    let _ = AppendMenuW(
                        link_menu.raw(),
                        MF_STRING,
                        IDM_LINK_UNPAIR as usize,
                        PCWSTR(link_unpair_label.as_ptr()),
                    );
                }
                if AppendMenuW(
                    menu.raw(),
                    MF_POPUP,
                    link_menu.raw().0 as usize,
                    PCWSTR(link_label.as_ptr()),
                )
                .is_ok()
                {
                    link_menu.disarm();
                }
            }
            let _ = AppendMenuW(
                menu.raw(),
                chk(st.autostart_enabled),
                IDM_TOGGLE_AUTOSTART as usize,
                PCWSTR(autostart_label.as_ptr()),
            );
            // Build Font submenu; disarm only after AppendMenuW(MF_POPUP) succeeds.
            if let Ok(font_raw) = CreatePopupMenu() {
                let mut font_menu = OwnedHmenu::new(font_raw);
                let trimmed_font = st.active_font.trim();
                let effective_font = if trimmed_font.is_empty() {
                    DEFAULT_FONT_FAMILY
                } else {
                    trimmed_font
                };
                let mut matched_preset = false;
                let preset_labels: Vec<Vec<u16>> =
                    FONT_PRESETS.iter().map(|p| wide_null(p)).collect();
                for (i, (preset, label)) in
                    FONT_PRESETS.iter().zip(preset_labels.iter()).enumerate()
                {
                    let is_active = effective_font.eq_ignore_ascii_case(preset);
                    if is_active {
                        matched_preset = true;
                    }
                    let _ = AppendMenuW(
                        font_menu.raw(),
                        chk(is_active),
                        (IDM_FONT_PRESET_BASE + i as u32) as usize,
                        PCWSTR(label.as_ptr()),
                    );
                }
                if !trimmed_font.is_empty() && !matched_preset {
                    let custom_lbl = wide_null(&format!("{trimmed_font} (custom)"));
                    let _ = AppendMenuW(font_menu.raw(), MF_SEPARATOR, 0, None);
                    let _ = AppendMenuW(
                        font_menu.raw(),
                        MF_STRING | MF_CHECKED | MF_GRAYED,
                        IDM_FONT_CUSTOM_INFO as usize,
                        PCWSTR(custom_lbl.as_ptr()),
                    );
                }
                if AppendMenuW(
                    menu.raw(),
                    MF_POPUP,
                    font_menu.raw().0 as usize,
                    PCWSTR(font_label.as_ptr()),
                )
                .is_ok()
                {
                    font_menu.disarm();
                }
            }
            let _ = AppendMenuW(menu.raw(), MF_SEPARATOR, 0, None);
            if let Some(ref open_lbl) = update_open_label {
                let _ = AppendMenuW(
                    menu.raw(),
                    MF_STRING,
                    IDM_OPEN_UPDATE as usize,
                    PCWSTR(open_lbl.as_ptr()),
                );
            }
            let _ = AppendMenuW(
                menu.raw(),
                MF_STRING,
                IDM_CHECK_UPDATES as usize,
                PCWSTR(check_updates_label.as_ptr()),
            );
            let _ = AppendMenuW(menu.raw(), MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu.raw(),
                MF_STRING,
                IDM_EXIT as usize,
                PCWSTR(exit_label.as_ptr()),
            );
        }

        let mut pt = POINT::default();
        // SAFETY: pt is a valid mutable stack local.
        let _ = unsafe { GetCursorPos(&mut pt) };
        // Windows requires foreground activation so clicking outside dismisses the tray menu.
        // SAFETY: self.hwnd is our live window on the UI thread.
        let _ = unsafe { SetForegroundWindow(self.hwnd) };
        // SAFETY: menu.raw() and self.hwnd are valid; TPM_RETURNCMD returns chosen ID synchronously.
        let cmd = unsafe {
            TrackPopupMenu(
                menu.raw(),
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD,
                pt.x,
                pt.y,
                Some(0),
                self.hwnd,
                None,
            )
        };
        cmd.0.max(0) as u32
    }

    fn base_data(&self, tooltip: &str) -> NOTIFYICONDATAW {
        let mut tip = [0u16; 128];
        copy_utf16(&mut tip, tooltip);
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: self.icon.raw(),
            szTip: tip,
            ..Default::default()
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let data = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_ICON_ID,
                ..Default::default()
            };
            // SAFETY: Removes our tray icon during clean shutdown on the UI thread.
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
        }
    }
}

fn copy_utf16(dst: &mut [u16], text: &str) {
    if dst.is_empty() {
        return;
    }
    let limit = dst.len() - 1;
    for (slot, ch) in dst.iter_mut().take(limit).zip(text.encode_utf16()) {
        *slot = ch;
    }
    dst[limit] = 0;
}

/// Fallback procedural 16x16 dark pill icon if embedded IDI_APP_ICON fails to load.
fn create_pill_icon() -> Result<OwnedHicon, RobiError> {
    const SIZE: i32 = 16;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut c_void = ptr::null_mut();
    // SAFETY: Creating a top-down 32bpp DIB section with null HDC allocates memory safely.
    let color_raw = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) }
        .map_err(|e| RobiError::from_hr("CreateDIBSection", e))?;
    let color = OwnedHbitmap::new(color_raw);
    if bits_ptr.is_null() {
        return Err(RobiError::Init(
            "CreateDIBSection returned null pixel buffer",
        ));
    }

    // SAFETY: bits_ptr points to SIZE * SIZE * 4 writable BGRA bytes owned by color bitmap.
    let pixels =
        unsafe { std::slice::from_raw_parts_mut(bits_ptr as *mut u32, (SIZE * SIZE) as usize) };
    for y in 0..SIZE {
        for x in 0..SIZE {
            let corner = (x == 1 || x == 14) && (y == 3 || y == 12);
            let inside = (1..=14).contains(&x) && (3..=12).contains(&y) && !corner;
            let on_rim = y == 3 || y == 12 || x == 1 || x == 14;
            let on_eye = (6..=9).contains(&y) && (x == 5 || x == 6 || x == 9 || x == 10);
            let argb = if on_eye {
                0xFFF4_F4F6
            } else if inside && on_rim {
                0xFF2E_2E36
            } else if inside {
                0xFF10_1014
            } else {
                0x0000_0000
            };
            pixels[(y * SIZE + x) as usize] = argb;
        }
    }

    let mask_bytes = [0u8; (SIZE * SIZE / 8) as usize];
    // SAFETY: mask_bytes has exact size for a 16x16 1bpp monochrome mask bitmap.
    let mask = OwnedHbitmap::new(unsafe {
        CreateBitmap(SIZE, SIZE, 1, 1, Some(mask_bytes.as_ptr().cast()))
    });

    let info = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask.raw(),
        hbmColor: color.raw(),
    };
    // SAFETY: info references valid bitmaps kept alive by OwnedHbitmap through CreateIconIndirect.
    let icon = unsafe { CreateIconIndirect(&info) }
        .map_err(|e| RobiError::from_hr("CreateIconIndirect", e))?;
    Ok(OwnedHicon::new(icon))
}
