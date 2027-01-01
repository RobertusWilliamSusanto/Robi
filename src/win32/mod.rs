pub mod audio;
pub mod audio_ctrl;
pub mod autostart;
pub mod clipboard;
pub mod display;
pub mod dpapi;
pub mod edit_ctrl;
pub mod fullscreen;
pub mod guards;
pub mod hardware;
pub mod hotkey;
pub mod http_winhttp;
pub mod media_smtc;
pub mod notifications;
pub mod radios;
pub mod tray;
pub mod window;

use std::fmt;

#[derive(Debug)]
pub enum RobiError {
    Win32 { context: &'static str, code: u32 },
    HResult { context: &'static str, code: i32 },
    AlreadyRunning,
    Init(&'static str),
}

impl fmt::Display for RobiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Win32 { context, code } => {
                write!(f, "{context} failed (Win32 error {code:#010x})")
            }
            Self::HResult { context, code } => {
                write!(f, "{context} failed (HRESULT {code:#010x})")
            }
            Self::AlreadyRunning => write!(f, "Robi is already running"),
            Self::Init(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for RobiError {}

impl RobiError {
    pub fn from_hr(context: &'static str, err: windows::core::Error) -> Self {
        Self::HResult {
            context,
            code: err.code().0,
        }
    }

    pub fn last_win32(context: &'static str) -> Self {
        // SAFETY: GetLastError has no preconditions and reads thread-local error state.
        let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
        Self::Win32 { context, code }
    }
}

pub fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
