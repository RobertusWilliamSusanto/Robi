use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

use super::kdf::{ct_eq, Sha256Hasher};
use super::LinkError;
use crate::win32::dpapi::fill_csprng;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const MAX_FILENAME_BYTES: usize = 128;
const MAX_COLLISION_INDEX: u32 = 999;

const RESERVED_STEMS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_bidi_or_control(ch: char) -> bool {
    let cp = ch as u32;
    cp <= 0x1F
        || cp == 0x7F
        || (0x202A..=0x202E).contains(&cp)
        || (0x2066..=0x2069).contains(&cp)
        || cp == 0x200E
        || cp == 0x200F
}

pub fn sanitize_incoming_filename(raw: &str) -> Result<String, LinkError> {
    if raw.is_empty() || raw.len() > MAX_FILENAME_BYTES {
        return Err(LinkError::Protocol("Invalid filename length".to_string()));
    }
    if raw == "." || raw.contains("..") || raw.ends_with('.') || raw.ends_with(' ') {
        return Err(LinkError::Protocol("Unsafe filename pattern".to_string()));
    }
    for ch in raw.chars() {
        if is_bidi_or_control(ch)
            || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        {
            return Err(LinkError::Protocol(
                "Forbidden filename character".to_string(),
            ));
        }
    }
    let stem = raw.split('.').next().unwrap_or(raw).trim_end();
    if RESERVED_STEMS
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
    {
        return Err(LinkError::Protocol(
            "Reserved Windows device name".to_string(),
        ));
    }
    Ok(raw.to_string())
}

pub fn ensure_safe_receive_dir(dir: &Path) -> Result<PathBuf, LinkError> {
    if !dir.exists() {
        fs::create_dir_all(dir)?;
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(LinkError::Protocol(
            "Receive directory cannot be a symlink or reparse point".to_string(),
        ));
    }
    Ok(dir.to_path_buf())
}

pub fn resolve_downloads_link_dir() -> Result<PathBuf, LinkError> {
    // SAFETY: SHGetKnownFolderPath allocates PWSTR freed unconditionally with CoTaskMemFree below.
    let pwstr = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }
        .map_err(|e| LinkError::Io(format!("Downloads folder lookup failed: {e}")))?;
    // SAFETY: pwstr is a valid null-terminated UTF-16 string returned by SHGetKnownFolderPath.
    let path_str = unsafe { pwstr.to_string() }
        .map_err(|_| LinkError::Io("Invalid Downloads folder path".to_string()));
    // SAFETY: Frees memory allocated by SHGetKnownFolderPath.
    unsafe { CoTaskMemFree(Some(pwstr.0 as *const std::ffi::c_void)) };
    let base = PathBuf::from(path_str?);
    ensure_safe_receive_dir(&base.join("RobiLink"))
}

pub fn pick_unique_path(dir: &Path, clean_name: &str) -> Result<PathBuf, LinkError> {
    let first = dir.join(clean_name);
    if !first.exists() {
        return Ok(first);
    }
    let (stem, ext) = match clean_name.rfind('.') {
        Some(idx) if idx > 0 => (&clean_name[..idx], &clean_name[idx..]),
        _ => (clean_name, ""),
    };
    for n in 1..=MAX_COLLISION_INDEX {
        let candidate = dir.join(format!("{stem} ({n}){ext}"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(LinkError::Io("Too many colliding filenames".to_string()))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub struct StreamingFileWriter {
    dir: PathBuf,
    part_path: PathBuf,
    clean_name: String,
    expected_size: u64,
    expected_sha256_lower: String,
    file: Option<File>,
    hasher: Option<Sha256Hasher>,
    written: u64,
    committed: bool,
}

impl StreamingFileWriter {
    pub fn create(
        dir: &Path,
        clean_name: &str,
        expected_size: u64,
        expected_sha256_hex: &str,
    ) -> Result<Self, LinkError> {
        let safe_dir = ensure_safe_receive_dir(dir)?;
        let safe_name = sanitize_incoming_filename(clean_name)?;
        if expected_size == 0 {
            return Err(LinkError::Protocol("File size cannot be zero".to_string()));
        }
        if expected_sha256_hex.len() != 64
            || !expected_sha256_hex.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(LinkError::Protocol("Invalid expected SHA-256".to_string()));
        }

        let mut rand = [0u8; 8];
        fill_csprng(&mut rand).map_err(|e| LinkError::Crypto(e.to_string()))?;
        let part_path = safe_dir.join(format!(".tmp-{}.part", hex_encode(&rand)));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part_path)?;

        Ok(Self {
            dir: safe_dir,
            part_path,
            clean_name: safe_name,
            expected_size,
            expected_sha256_lower: expected_sha256_hex.to_ascii_lowercase(),
            file: Some(file),
            hasher: Some(Sha256Hasher::new()),
            written: 0,
            committed: false,
        })
    }

    pub fn write_chunk(&mut self, data: &[u8]) -> Result<(), LinkError> {
        let next = self
            .written
            .checked_add(data.len() as u64)
            .ok_or(LinkError::FrameTooLarge)?;
        if next > self.expected_size {
            return Err(LinkError::Protocol(
                "Received more bytes than FILE_META".to_string(),
            ));
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| LinkError::Io("File writer already closed".to_string()))?;
        file.write_all(data)?;
        if let Some(ref mut hasher) = self.hasher {
            hasher.update(data);
        }
        self.written = next;
        Ok(())
    }

    pub fn is_complete(&self) -> bool {
        self.written == self.expected_size
    }

    pub fn finalize(mut self) -> Result<PathBuf, LinkError> {
        if self.written != self.expected_size {
            return Err(LinkError::Protocol("Incomplete file transfer".to_string()));
        }
        if let Some(mut file) = self.file.take() {
            file.flush()?;
        }
        let digest = self
            .hasher
            .take()
            .ok_or_else(|| LinkError::Crypto("Missing hasher state".to_string()))?
            .finalize();
        let actual_hex = hex_encode(&digest);
        if !ct_eq(actual_hex.as_bytes(), self.expected_sha256_lower.as_bytes()) {
            return Err(LinkError::AuthFailed);
        }

        ensure_safe_receive_dir(&self.dir)?;
        let dst = pick_unique_path(&self.dir, &self.clean_name)?;
        fs::rename(&self.part_path, &dst)?;
        self.committed = true;
        Ok(dst)
    }
}

impl Drop for StreamingFileWriter {
    fn drop(&mut self) {
        self.file.take();
        if !self.committed {
            let _ = fs::remove_file(&self.part_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::link::kdf::sha256;

    #[test]
    fn rejects_path_traversal_bidi_and_reserved_names() {
        let long = format!("{}.txt", "a".repeat(126));
        for bad in [
            "",
            ".",
            "..",
            "../a.txt",
            "a\\b.txt",
            "C:x.txt",
            "CON",
            "prn",
            "AUX.log",
            "nul.txt",
            "com1.log",
            "LPT9",
            "evil\u{202E}gpj.exe",
            "bad\u{2066}name.txt",
            "bad\u{200E}name.txt",
            "bad\0name.txt",
            "dot.",
            "space ",
            "a*b.txt",
            "a?b.txt",
            "a|b.txt",
            long.as_str(),
        ] {
            assert!(
                sanitize_incoming_filename(bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
    }

    #[test]
    fn accepts_normal_and_unicode_filenames() {
        assert_eq!(
            sanitize_incoming_filename("laporan-2027.pdf").unwrap(),
            "laporan-2027.pdf"
        );
        assert_eq!(
            sanitize_incoming_filename("foto catatan.png").unwrap(),
            "foto catatan.png"
        );
    }

    #[test]
    fn streaming_writer_commits_on_valid_sha256_and_renames_collision() {
        let dir = std::env::temp_dir().join("robi_link_sanitize_commit_test");
        let _ = fs::remove_dir_all(&dir);
        let payload = b"streaming-payload-64kb-check";
        let hash_hex = hex_encode(&sha256(payload));

        let mut w1 =
            StreamingFileWriter::create(&dir, "sample.bin", payload.len() as u64, &hash_hex)
                .unwrap();
        w1.write_chunk(&payload[..10]).unwrap();
        assert!(!w1.is_complete());
        w1.write_chunk(&payload[10..]).unwrap();
        assert!(w1.is_complete());
        let p1 = w1.finalize().unwrap();
        assert_eq!(p1.file_name().unwrap(), "sample.bin");
        assert_eq!(fs::read(&p1).unwrap(), payload);

        let mut w2 =
            StreamingFileWriter::create(&dir, "sample.bin", payload.len() as u64, &hash_hex)
                .unwrap();
        w2.write_chunk(payload).unwrap();
        let p2 = w2.finalize().unwrap();
        assert_eq!(p2.file_name().unwrap(), "sample (1).bin");
        assert_eq!(fs::read(&p2).unwrap(), payload);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn streaming_writer_deletes_part_on_drop_and_hash_mismatch() {
        let dir = std::env::temp_dir().join("robi_link_sanitize_abort_test");
        let _ = fs::remove_dir_all(&dir);
        let payload = b"some-bytes";
        let wrong_hash = "0".repeat(64);

        {
            let mut w =
                StreamingFileWriter::create(&dir, "abort.bin", payload.len() as u64, &wrong_hash)
                    .unwrap();
            w.write_chunk(&payload[..4]).unwrap();
        }
        assert!(fs::read_dir(&dir).unwrap().next().is_none());

        let mut w2 =
            StreamingFileWriter::create(&dir, "badhash.bin", payload.len() as u64, &wrong_hash)
                .unwrap();
        w2.write_chunk(payload).unwrap();
        assert!(w2.finalize().is_err());
        assert!(fs::read_dir(&dir).unwrap().next().is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
