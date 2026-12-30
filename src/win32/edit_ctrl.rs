use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, SetBkColor, SetTextColor, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FF_SWISS, HDC, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    EM_LINESCROLL, EM_SETLIMITTEXT, EM_SETMARGINS, EM_SETPASSWORDCHAR, EM_SETSEL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, GetWindowTextLengthW, GetWindowTextW,
    PostMessageW, RegisterClassExW, SendMessageW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
    ShowWindow, EC_LEFTMARGIN, EC_RIGHTMARGIN, EN_CHANGE, ES_AUTOHSCROLL, ES_AUTOVSCROLL,
    ES_MULTILINE, ES_WANTRETURN, GWLP_WNDPROC, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE,
    SW_SHOW, SW_SHOWNOACTIVATE, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_KEYDOWN, WM_MOUSEWHEEL, WM_SETFONT, WNDCLASSEXW, WNDPROC, WS_CHILD, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use super::guards::{OwnedHbrush, OwnedHfont, OwnedHwnd};
use super::window::{
    WM_APP_EDIT_CHANGED, WM_APP_EDIT_ESCAPE, WM_APP_EDIT_FOCUS_LOST, WM_APP_EDIT_SUBMIT,
};
use super::{wide_null, RobiError};

const EDIT_BG_COLORREF: u32 = 0x0022_1C1C; // #1C1C22 in BGR COLORREF
const EDIT_TEXT_COLORREF: u32 = 0x00F6_F4F4; // #F4F4F6 in BGR COLORREF
const PASSWORD_BULLET: u16 = 0x2022; // '•'

static MAIN_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static HOST_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static EDIT_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static EDIT_MULTI_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static BG_BRUSH_RAW: AtomicIsize = AtomicIsize::new(0);
static ORIG_EDIT_PROC: AtomicIsize = AtomicIsize::new(0);
static ORIG_EDIT_MULTI_PROC: AtomicIsize = AtomicIsize::new(0);
static SUPPRESS_CHANGE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditMode {
    CurrencyAmount,
    ApiKeyMasked,
    AiPrompt,
    TranslatePrompt,
    NoteBody,
}

impl EditMode {
    pub fn max_chars(self) -> usize {
        match self {
            Self::CurrencyAmount => 24,
            Self::ApiKeyMasked => 256,
            Self::AiPrompt => 300,
            Self::TranslatePrompt => 800,
            Self::NoteBody => crate::storage::notes::NOTE_MAX_CHARS,
        }
    }

    pub fn is_masked(self) -> bool {
        matches!(self, Self::ApiKeyMasked)
    }

    pub fn is_multiline(self) -> bool {
        matches!(self, Self::NoteBody)
    }
}

/// Hosts dark-styled native Win32 EDIT controls inside a lightweight owned WS_POPUP window.
/// Never attaches directly as a child of WS_EX_NOREDIRECTIONBITMAP (which renders invisibly).
pub struct EditPopup {
    host: OwnedHwnd,
    edit_single: HWND,
    edit_multi: HWND,
    font: OwnedHfont,
    font_family: String,
    _brush: OwnedHbrush,
    current_mode: Option<EditMode>,
    visible: bool,
}

impl EditPopup {
    pub fn new(main_hwnd: HWND, dpi_scale: f32, resolved_font: &str) -> Result<Self, RobiError> {
        // SAFETY: NULL module name retrieves current exe HMODULE.
        let hmod = unsafe { GetModuleHandleW(None) }
            .map_err(|e| RobiError::from_hr("GetModuleHandleW", e))?;
        let hinst: HINSTANCE = hmod.into();

        // SAFETY: Creates solid dark background brush owned for popup lifetime.
        let brush = OwnedHbrush::new(unsafe { CreateSolidBrush(COLORREF(EDIT_BG_COLORREF)) });
        BG_BRUSH_RAW.store(brush.raw().0 as isize, Ordering::Release);
        MAIN_HWND_RAW.store(main_hwnd.0 as isize, Ordering::Release);

        let cls = wide_null("RobiEditPopupHost");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wndproc),
            hInstance: hinst,
            hbrBackground: brush.raw(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        // SAFETY: cls remains pinned across RegisterClassExW.
        let _ = unsafe { RegisterClassExW(&wc) };

        let empty = wide_null("");
        // SAFETY: Creates owned WS_POPUP host window (owner = main_hwnd).
        let host_raw = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(cls.as_ptr()),
                PCWSTR(empty.as_ptr()),
                WS_POPUP,
                0,
                0,
                120,
                28,
                Some(main_hwnd),
                None,
                Some(hinst),
                None,
            )
        }
        .map_err(|e| RobiError::from_hr("CreateWindowExW(EditPopup)", e))?;
        let host = OwnedHwnd::new(host_raw);
        HOST_HWND_RAW.store(host.raw().0 as isize, Ordering::Release);

        let edit_cls = wide_null("EDIT");
        let edit_style = WS_CHILD
            | WS_VISIBLE
            | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32);
        // SAFETY: Creates standard EDIT child inside the GDI-backed WS_POPUP host (NOT DComp main).
        let edit_single = unsafe {
            CreateWindowExW(
                Default::default(),
                PCWSTR(edit_cls.as_ptr()),
                PCWSTR(empty.as_ptr()),
                edit_style,
                0,
                0,
                120,
                28,
                Some(host.raw()),
                None,
                Some(hinst),
                None,
            )
        }
        .map_err(|e| RobiError::from_hr("CreateWindowExW(EDIT)", e))?;
        EDIT_HWND_RAW.store(edit_single.0 as isize, Ordering::Release);

        let multi_style = WS_CHILD
            | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32,
            );
        // SAFETY: Creates hidden multiline EDIT sibling because ES_MULTILINE cannot be toggled later.
        let edit_multi = unsafe {
            CreateWindowExW(
                Default::default(),
                PCWSTR(edit_cls.as_ptr()),
                PCWSTR(empty.as_ptr()),
                multi_style,
                0,
                0,
                120,
                90,
                Some(host.raw()),
                None,
                Some(hinst),
                None,
            )
        }
        .map_err(|e| RobiError::from_hr("CreateWindowExW(EDIT multi)", e))?;
        EDIT_MULTI_HWND_RAW.store(edit_multi.0 as isize, Ordering::Release);

        // Subclass both EDIT controls to handle Enter, Esc, Ctrl+A, and wheel scrolling.
        // SAFETY: Replaces WndProc on our own EDIT controls, storing originals for chaining.
        let prev = unsafe {
            SetWindowLongPtrW(
                edit_single,
                GWLP_WNDPROC,
                edit_subclass_proc as *const () as isize,
            )
        };
        ORIG_EDIT_PROC.store(prev, Ordering::Release);
        // SAFETY: Replaces WndProc on our multiline EDIT control, storing original for chaining.
        let prev_multi = unsafe {
            SetWindowLongPtrW(
                edit_multi,
                GWLP_WNDPROC,
                edit_subclass_proc as *const () as isize,
            )
        };
        ORIG_EDIT_MULTI_PROC.store(prev_multi, Ordering::Release);

        let font_family = truncate_gdi_face_name(resolved_font);
        let font = create_edit_font(dpi_scale, &font_family);
        apply_edit_font(edit_single, font.raw());
        apply_edit_font(edit_multi, font.raw());
        apply_edit_margins(edit_single, dpi_scale);
        apply_edit_margins(edit_multi, dpi_scale);

        // SAFETY: Pre-configure max chars on the multiline notes editor.
        unsafe {
            let _ = SendMessageW(
                edit_multi,
                EM_SETLIMITTEXT,
                Some(WPARAM(EditMode::NoteBody.max_chars())),
                Some(LPARAM(0)),
            );
        }

        Ok(Self {
            host,
            edit_single,
            edit_multi,
            font,
            font_family,
            _brush: brush,
            current_mode: None,
            visible: false,
        })
    }

    pub fn is_own_hwnd(&self, hwnd: HWND) -> bool {
        !hwnd.is_invalid()
            && (hwnd == self.host.raw() || hwnd == self.edit_single || hwnd == self.edit_multi)
    }

    pub fn current_mode(&self) -> Option<EditMode> {
        self.current_mode
    }

    fn active_edit(&self) -> HWND {
        if self.current_mode.is_some_and(EditMode::is_multiline) {
            self.edit_multi
        } else {
            self.edit_single
        }
    }

    pub fn show_at(
        &mut self,
        screen_rect: RECT,
        mode: EditMode,
        text_override: Option<&str>,
        focus: bool,
    ) {
        let mode_changed = self.current_mode != Some(mode);
        let leaving_masked = self.current_mode == Some(EditMode::ApiKeyMasked) && !mode.is_masked();
        self.current_mode = Some(mode);

        if leaving_masked {
            // Wipe masked key bytes from single-line EDIT buffer before clearing password mask.
            set_hwnd_text_suppressed(self.edit_single, "");
        }

        if mode_changed {
            if mode.is_multiline() {
                // SAFETY: Configures max text length on multiline EDIT control.
                unsafe {
                    let _ = SendMessageW(
                        self.edit_multi,
                        EM_SETLIMITTEXT,
                        Some(WPARAM(mode.max_chars())),
                        Some(LPARAM(0)),
                    );
                }
            } else {
                let pass_char = if mode.is_masked() { PASSWORD_BULLET } else { 0 };
                // SAFETY: Updates max text length and password masking dynamically on single-line EDIT.
                unsafe {
                    let _ = SendMessageW(
                        self.edit_single,
                        EM_SETPASSWORDCHAR,
                        Some(WPARAM(pass_char as usize)),
                        Some(LPARAM(0)),
                    );
                    let _ = SendMessageW(
                        self.edit_single,
                        EM_SETLIMITTEXT,
                        Some(WPARAM(mode.max_chars())),
                        Some(LPARAM(0)),
                    );
                }
            }
        }

        if let Some(txt) = text_override {
            self.set_text(txt);
        }

        let w = (screen_rect.right - screen_rect.left).max(16);
        let h = (screen_rect.bottom - screen_rect.top).max(16);
        let active = self.active_edit();
        let inactive = if mode.is_multiline() {
            self.edit_single
        } else {
            self.edit_multi
        };

        // SAFETY: Repositions owned popup host above browsers and sizes active EDIT cleanly.
        unsafe {
            let _ = SetWindowPos(
                self.host.raw(),
                Some(HWND_TOPMOST),
                screen_rect.left,
                screen_rect.top,
                w,
                h,
                if focus {
                    Default::default()
                } else {
                    SWP_NOACTIVATE
                },
            );
            let _ = ShowWindow(inactive, SW_HIDE);
            if mode.is_multiline() {
                let _ = SetWindowPos(
                    self.edit_multi,
                    None,
                    0,
                    4,
                    w,
                    (h - 8).max(16),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            } else {
                let pad_y = (h - 20).max(0) / 2;
                let top = pad_y.min(6);
                let _ = SetWindowPos(
                    self.edit_single,
                    None,
                    0,
                    top,
                    w,
                    (h - top).max(14),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let _ = ShowWindow(active, SW_SHOW);
            let _ = ShowWindow(
                self.host.raw(),
                if focus { SW_SHOW } else { SW_SHOWNOACTIVATE },
            );
            if focus {
                let _ = SetFocus(Some(active));
            }
        }
        self.visible = true;
    }

    pub fn focus_input(&self) {
        if self.visible {
            let active = self.active_edit();
            // SAFETY: Moves keyboard focus to our visible active EDIT window.
            unsafe {
                let _ = ShowWindow(self.host.raw(), SW_SHOW);
                let _ = SetFocus(Some(active));
            }
        }
    }

    pub fn hide(&mut self) {
        if self.current_mode == Some(EditMode::ApiKeyMasked) {
            // Wipe any unsaved plaintext key bytes when hiding/cancelling.
            set_hwnd_text_suppressed(self.edit_single, "");
        }
        if !self.visible {
            return;
        }
        // SAFETY: Hides popup EDIT host immediately on tab switch/collapse/animation.
        let _ = unsafe { ShowWindow(self.host.raw(), SW_HIDE) };
        self.visible = false;
    }

    pub fn text(&self) -> String {
        let hwnd = self.active_edit();
        // SAFETY: Queries UTF-16 length of our own EDIT control.
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        // SAFETY: buf capacity matches len + 1.
        let read = unsafe { GetWindowTextW(hwnd, &mut buf) };
        let mut out = if read > 0 {
            String::from_utf16_lossy(&buf[..read as usize])
        } else {
            String::new()
        };
        // Wipe temporary UTF-16 buffer promptly so masked API keys do not linger on the heap.
        super::dpapi::volatile_zeroize_u16(&mut buf);
        if self.current_mode.is_some_and(EditMode::is_multiline) {
            out = out.replace("\r\n", "\n").replace('\r', "\n");
        }
        out
    }

    pub fn set_text(&self, text: &str) {
        if self.current_mode.is_some_and(EditMode::is_multiline) {
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            let crlf = normalized.replace('\n', "\r\n");
            set_hwnd_text_suppressed(self.edit_multi, &crlf);
        } else {
            set_hwnd_text_suppressed(self.edit_single, text);
        }
    }

    pub fn set_font(&mut self, dpi_scale: f32, resolved_font: &str) {
        self.font_family = truncate_gdi_face_name(resolved_font);
        self.font = create_edit_font(dpi_scale, &self.font_family);
        apply_edit_font(self.edit_single, self.font.raw());
        apply_edit_font(self.edit_multi, self.font.raw());
    }

    pub fn update_dpi(&mut self, dpi_scale: f32) {
        self.font = create_edit_font(dpi_scale, &self.font_family);
        apply_edit_font(self.edit_single, self.font.raw());
        apply_edit_font(self.edit_multi, self.font.raw());
        apply_edit_margins(self.edit_single, dpi_scale);
        apply_edit_margins(self.edit_multi, dpi_scale);
    }
}

impl Drop for EditPopup {
    fn drop(&mut self) {
        HOST_HWND_RAW.store(0, Ordering::Release);
        EDIT_HWND_RAW.store(0, Ordering::Release);
        EDIT_MULTI_HWND_RAW.store(0, Ordering::Release);
        BG_BRUSH_RAW.store(0, Ordering::Release);
        MAIN_HWND_RAW.store(0, Ordering::Release);
        ORIG_EDIT_PROC.store(0, Ordering::Release);
        ORIG_EDIT_MULTI_PROC.store(0, Ordering::Release);
    }
}

fn set_hwnd_text_suppressed(hwnd: HWND, text: &str) {
    let w = wide_null(text);
    SUPPRESS_CHANGE.store(true, Ordering::Release);
    // SAFETY: Null-terminated UTF-16 buffer lives across SetWindowTextW.
    let _ = unsafe { SetWindowTextW(hwnd, PCWSTR(w.as_ptr())) };
    SUPPRESS_CHANGE.store(false, Ordering::Release);
}

fn apply_edit_margins(edit: HWND, dpi_scale: f32) {
    let margin_px = (6.0 * dpi_scale).round() as usize;
    let margins = (margin_px << 16) | margin_px;
    // SAFETY: Sets symmetric left/right inner text margins on our EDIT.
    unsafe {
        let _ = SendMessageW(
            edit,
            EM_SETMARGINS,
            Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)),
            Some(LPARAM(margins as isize)),
        );
    }
}

/// Truncates a font family name to at most 31 UTF-16 code units (`LF_FACESIZE - 1`).
pub fn truncate_gdi_face_name(family: &str) -> String {
    let trimmed = family.trim();
    if trimmed.is_empty() {
        return "Segoe UI".to_string();
    }
    let mut out = String::new();
    let mut units = 0usize;
    for ch in trimmed.chars() {
        let next = ch.len_utf16();
        if units + next > 31 {
            break;
        }
        out.push(ch);
        units += next;
    }
    if out.is_empty() {
        "Segoe UI".to_string()
    } else {
        out
    }
}

fn create_edit_font(dpi_scale: f32, face_name: &str) -> OwnedHfont {
    let px = -((12.5 * dpi_scale).round() as i32).max(11);
    let safe_name = truncate_gdi_face_name(face_name);
    let face = wide_null(&safe_name);
    // SAFETY: Creates crisp ClearType UI font wrapped in OwnedHfont.
    let font = unsafe {
        CreateFontW(
            px,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            PCWSTR(face.as_ptr()),
        )
    };
    OwnedHfont::new(font)
}

fn apply_edit_font(edit: HWND, font: windows::Win32::Graphics::Gdi::HFONT) {
    // SAFETY: Applies valid HFONT to our EDIT control and requests redraw.
    unsafe {
        let _ = SendMessageW(
            edit,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(1)),
        );
    }
}

unsafe extern "system" fn host_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut std::ffi::c_void);
            SetTextColor(hdc, COLORREF(EDIT_TEXT_COLORREF));
            SetBkColor(hdc, COLORREF(EDIT_BG_COLORREF));
            let brush = BG_BRUSH_RAW.load(Ordering::Acquire);
            LRESULT(brush)
        }
        WM_COMMAND => {
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if code == EN_CHANGE && !SUPPRESS_CHANGE.load(Ordering::Acquire) {
                post_to_main(WM_APP_EDIT_CHANGED);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32;
            if active == WA_INACTIVE {
                let gaining = HWND(lparam.0 as *mut std::ffi::c_void);
                let main = HWND(MAIN_HWND_RAW.load(Ordering::Acquire) as *mut std::ffi::c_void);
                let edit = HWND(EDIT_HWND_RAW.load(Ordering::Acquire) as *mut std::ffi::c_void);
                let edit_multi =
                    HWND(EDIT_MULTI_HWND_RAW.load(Ordering::Acquire) as *mut std::ffi::c_void);
                if gaining != main && gaining != edit && gaining != edit_multi {
                    post_to_main(WM_APP_EDIT_FOCUS_LOST);
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let is_multi = hwnd.0 as isize == EDIT_MULTI_HWND_RAW.load(Ordering::Acquire);
    if msg == WM_KEYDOWN {
        let vk = wparam.0 as u16;
        if vk == VK_RETURN.0 && !is_multi {
            post_to_main(WM_APP_EDIT_SUBMIT);
            return LRESULT(0);
        }
        if vk == VK_ESCAPE.0 {
            post_to_main(WM_APP_EDIT_ESCAPE);
            return LRESULT(0);
        }
        if vk == b'A' as u16 && GetKeyState(VK_CONTROL.0 as i32) < 0 {
            let _ = SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            return LRESULT(0);
        }
    } else if msg == WM_CHAR {
        // Suppress Windows beep for intercepted Enter (single-line only), Esc, and Ctrl+A.
        let ch = wparam.0 as u32;
        if (!is_multi && (ch == b'\r' as u32 || ch == b'\n' as u32)) || ch == 0x1B || ch == 0x01 {
            return LRESULT(0);
        }
    } else if msg == WM_MOUSEWHEEL && is_multi {
        let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
        let step = if delta > 0 {
            -((delta / 120).max(1) * 3)
        } else if delta < 0 {
            ((-delta) / 120).max(1) * 3
        } else {
            0
        };
        if step != 0 {
            let _ = SendMessageW(
                hwnd,
                EM_LINESCROLL,
                Some(WPARAM(0)),
                Some(LPARAM(step as isize)),
            );
        }
        return LRESULT(0);
    }

    let orig = if is_multi {
        ORIG_EDIT_MULTI_PROC.load(Ordering::Acquire)
    } else {
        ORIG_EDIT_PROC.load(Ordering::Acquire)
    };
    if orig != 0 {
        let proc_fn: WNDPROC = std::mem::transmute::<isize, WNDPROC>(orig);
        CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

fn post_to_main(msg: u32) {
    let raw = MAIN_HWND_RAW.load(Ordering::Acquire);
    if raw != 0 {
        let main = HWND(raw as *mut std::ffi::c_void);
        // SAFETY: Posts notification harmlessly if main window is shutting down.
        let _ = unsafe { PostMessageW(Some(main), msg, WPARAM(0), LPARAM(0)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_gdi_face_name_safely_within_31_utf16_units() {
        assert_eq!(truncate_gdi_face_name(""), "Segoe UI");
        assert_eq!(truncate_gdi_face_name("   "), "Segoe UI");
        assert_eq!(
            truncate_gdi_face_name("  Hitmarker Text "),
            "Hitmarker Text"
        );
        let long = "Very Long Custom System Font Family Name Example";
        let truncated = truncate_gdi_face_name(long);
        assert_eq!(truncated.encode_utf16().count(), 31);
    }
}
