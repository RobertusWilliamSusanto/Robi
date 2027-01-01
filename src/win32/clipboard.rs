use windows::core::PCWSTR;
use windows::Win32::Foundation::{HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize};
use windows::Win32::System::Ole::CF_UNICODETEXT;

use super::guards::{ClipboardGuard, GlobalLockGuard};
use super::{wide_null, RobiError};

pub const SENSITIVE_CLIPBOARD_FORMATS: [&str; 2] = [
    "ExcludeClipboardContentFromMonitorProcessing",
    "Clipboard Viewer Ignore",
];

pub fn clipboard_sequence_number() -> u32 {
    // SAFETY: GetClipboardSequenceNumber takes no parameters and has no preconditions.
    unsafe { GetClipboardSequenceNumber() }
}

pub fn should_ignore_clipboard_update(current_seq: u32, last_written_seq: Option<u32>) -> bool {
    last_written_seq == Some(current_seq)
}

pub fn should_skip_sensitive_clipboard() -> bool {
    for name in SENSITIVE_CLIPBOARD_FORMATS {
        let name_w = wide_null(name);
        // SAFETY: name_w is a valid null-terminated UTF-16 string for RegisterClipboardFormatW.
        let fmt = unsafe { RegisterClipboardFormatW(PCWSTR(name_w.as_ptr())) };
        if fmt != 0 {
            // SAFETY: Checks whether the registered clipboard format is currently present.
            if unsafe { IsClipboardFormatAvailable(fmt) }.is_ok() {
                return true;
            }
        }
    }
    false
}

pub fn read_text_from_clipboard(
    hwnd: HWND,
    max_utf8_bytes: usize,
) -> Result<Option<String>, RobiError> {
    // SAFETY: Checks if Unicode text is present before opening the clipboard.
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32) }.is_err() {
        return Ok(None);
    }
    // SAFETY: Opens clipboard for this window; ClipboardGuard closes it on every exit path.
    unsafe { OpenClipboard(Some(hwnd)) }.map_err(|_| RobiError::last_win32("OpenClipboard"))?;
    let _clip_guard = ClipboardGuard;

    // SAFETY: Clipboard is open and owned by this call; handle remains owned by the clipboard.
    let raw = unsafe { GetClipboardData(CF_UNICODETEXT.0 as u32) }
        .map_err(|_| RobiError::last_win32("GetClipboardData"))?;
    let hmem = HGLOBAL(raw.0);
    if hmem.is_invalid() {
        return Ok(None);
    }

    // SAFETY: Queries byte size of the valid clipboard global memory handle.
    let total_bytes = unsafe { GlobalSize(hmem) };
    if total_bytes < 2 {
        return Ok(None);
    }

    // SAFETY: Locks global memory block; GlobalLockGuard unlocks it on every exit path.
    let ptr = unsafe { GlobalLock(hmem) } as *const u16;
    if ptr.is_null() {
        return Err(RobiError::last_win32("GlobalLock"));
    }
    let _lock_guard = GlobalLockGuard::new(hmem);

    let max_u16 = total_bytes / std::mem::size_of::<u16>();
    // Cap scan length to prevent unbounded reads from huge clipboard payloads.
    let scan_cap = max_u16.min(max_utf8_bytes.saturating_add(1));
    // SAFETY: ptr is valid for at least max_u16 u16 elements while GlobalLockGuard is alive.
    let slice = unsafe { std::slice::from_raw_parts(ptr, scan_cap) };
    let nul_pos = slice.iter().position(|&c| c == 0);
    if nul_pos.is_none() && max_u16 > scan_cap {
        return Err(RobiError::Init("Clipboard text exceeds 64 KiB limit"));
    }
    let end = nul_pos.unwrap_or(slice.len());
    let text = String::from_utf16_lossy(&slice[..end]);
    if text.len() > max_utf8_bytes {
        return Err(RobiError::Init("Clipboard text exceeds 64 KiB limit"));
    }
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_guard_skips_matching_sequence_number() {
        assert!(should_ignore_clipboard_update(42, Some(42)));
        assert!(!should_ignore_clipboard_update(43, Some(42)));
        assert!(!should_ignore_clipboard_update(42, None));
    }

    #[test]
    fn sensitive_format_names_defined() {
        assert!(
            SENSITIVE_CLIPBOARD_FORMATS.contains(&"ExcludeClipboardContentFromMonitorProcessing")
        );
        assert!(SENSITIVE_CLIPBOARD_FORMATS.contains(&"Clipboard Viewer Ignore"));
    }
}
