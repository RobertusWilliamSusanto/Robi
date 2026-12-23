use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_READ, KEY_SET_VALUE, REG_SZ,
};

use super::guards::OwnedHkey;
use super::{wide_null, RobiError};

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "Robi";

/// Wraps an executable path in double quotes so Windows parses paths with spaces safely.
pub fn quote_exe_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        trimmed.to_string()
    } else {
        format!("\"{trimmed}\"")
    }
}

fn current_exe_path() -> Result<String, RobiError> {
    let mut cap = 260usize;
    loop {
        let mut buf = vec![0u16; cap];
        // SAFETY: Queries current executable path into writable UTF-16 slice.
        let len = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
        if len == 0 {
            return Err(RobiError::last_win32("GetModuleFileNameW"));
        }
        if len < cap {
            return Ok(String::from_utf16_lossy(&buf[..len]));
        }
        if cap >= 32_768 {
            return Err(RobiError::Init("Executable path exceeds maximum length"));
        }
        cap *= 2;
    }
}

pub fn is_autostart_enabled() -> bool {
    let subkey_w = wide_null(RUN_SUBKEY);
    let mut raw_key = HKEY::default();
    // SAFETY: Opens HKCU\...\Run read-only (never requires Administrator elevation).
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            KEY_READ,
            &mut raw_key,
        )
    };
    if rc != ERROR_SUCCESS || raw_key.is_invalid() {
        return false;
    }
    let key = OwnedHkey::new(raw_key);
    let name_w = wide_null(VALUE_NAME);
    // SAFETY: Probes existence of "Robi" value inside our open HKCU Run key.
    let qrc =
        unsafe { RegQueryValueExW(key.raw(), PCWSTR(name_w.as_ptr()), None, None, None, None) };
    qrc == ERROR_SUCCESS
}

pub fn set_autostart_enabled(enabled: bool) -> Result<(), RobiError> {
    let subkey_w = wide_null(RUN_SUBKEY);
    let mut raw_key = HKEY::default();
    // SAFETY: Opens HKCU\...\Run with KEY_SET_VALUE (non-admin per-user hive).
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            KEY_SET_VALUE,
            &mut raw_key,
        )
    };
    if rc != ERROR_SUCCESS || raw_key.is_invalid() {
        return Err(RobiError::Win32 {
            context: "RegOpenKeyExW(HKCU\\...\\Run)",
            code: rc.0,
        });
    }
    let key = OwnedHkey::new(raw_key);
    let name_w = wide_null(VALUE_NAME);

    if enabled {
        let exe = current_exe_path()?;
        let quoted = quote_exe_path(&exe);
        let value_w = wide_null(&quoted);
        let bytes_len = value_w.len() * std::mem::size_of::<u16>();
        // SAFETY: value_w is null-terminated UTF-16 valid for bytes_len bytes.
        let bytes = unsafe { std::slice::from_raw_parts(value_w.as_ptr() as *const u8, bytes_len) };
        // SAFETY: Writes REG_SZ quoted executable path to HKCU\...\Run\Robi.
        let wrc = unsafe {
            RegSetValueExW(
                key.raw(),
                PCWSTR(name_w.as_ptr()),
                Some(0),
                REG_SZ,
                Some(bytes),
            )
        };
        if wrc != ERROR_SUCCESS {
            return Err(RobiError::Win32 {
                context: "RegSetValueExW",
                code: wrc.0,
            });
        }
    } else {
        // SAFETY: Deletes "Robi" value if present; ERROR_FILE_NOT_FOUND is treated as success.
        let drc = unsafe { RegDeleteValueW(key.raw(), PCWSTR(name_w.as_ptr())) };
        if drc != ERROR_SUCCESS && drc != ERROR_FILE_NOT_FOUND {
            return Err(RobiError::Win32 {
                context: "RegDeleteValueW",
                code: drc.0,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_autostart_paths_with_spaces() {
        assert_eq!(
            quote_exe_path(r"C:\Program Files\Robi\robi.exe"),
            r#""C:\Program Files\Robi\robi.exe""#
        );
        assert_eq!(
            quote_exe_path(r#"  "C:\Tools\Robi\robi.exe"  "#),
            r#""C:\Tools\Robi\robi.exe""#
        );
    }
}
