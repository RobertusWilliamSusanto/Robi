pub mod config;
pub mod notes;
pub mod rates_cache;

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::win32::window::atomic_replace_file;

pub const PORTABLE_MARKER: &str = "robi.portable";

/// Portable mode (`<exe_dir>\data\`) activates if `robi.portable` sits beside `robi.exe`.
pub fn resolve_storage_dir(exe_dir: &Path, appdata: Option<&Path>) -> PathBuf {
    if exe_dir.join(PORTABLE_MARKER).exists() {
        exe_dir.join("data")
    } else {
        appdata.unwrap_or(exe_dir).join("Robi")
    }
}

pub fn default_storage_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    resolve_storage_dir(&exe_dir, appdata.as_deref())
}

/// Lazily creates parent directory, writes `<path>.tmp`, flushes, and replaces atomically.
pub fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Create dir failed: {e}"))?;
    }
    let tmp_path = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| format!("JSON encode failed: {e}"))?;

    let write_res = (|| -> Result<(), String> {
        let mut f = File::create(&tmp_path).map_err(|e| format!("Create temp failed: {e}"))?;
        f.write_all(&bytes)
            .map_err(|e| format!("Write temp failed: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("Flush temp failed: {e}"))?;
        drop(f);
        atomic_replace_file(&tmp_path, path).map_err(|e| e.to_string())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}
