use windows::core::PCWSTR;
use windows::Win32::Security::Cryptography::{
    BCryptGenRandom, CryptProtectData, CryptUnprotectData, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

use super::guards::DpapiBlob;
use super::{wide_null, RobiError};

const DPAPI_ENTROPY: &[u8] = b"Robi.GeminiKey.v1";
pub const LINK_DPAPI_ENTROPY: &[u8] = b"Robi.LinkPsk.v1";

pub fn protect_secret_b64(plaintext: &[u8]) -> Result<String, RobiError> {
    protect_secret_b64_with_entropy(plaintext, DPAPI_ENTROPY, "Robi API Key")
}

pub fn protect_secret_b64_with_entropy(
    plaintext: &[u8],
    entropy: &[u8],
    descr: &str,
) -> Result<String, RobiError> {
    let mut in_copy = plaintext.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: in_copy.len() as u32,
        pbData: in_copy.as_mut_ptr(),
    };
    let mut entropy_bytes = entropy.to_vec();
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    let descr_w = wide_null(descr);

    // SAFETY: Blobs reference valid stack-owned buffers for the duration of CryptProtectData.
    let res = unsafe {
        CryptProtectData(
            &in_blob,
            PCWSTR(descr_w.as_ptr()),
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    volatile_zeroize(&mut in_copy);
    volatile_zeroize(&mut entropy_bytes);
    res.map_err(|e| RobiError::from_hr("CryptProtectData", e))?;

    let guard = DpapiBlob::from_raw(out_blob.pbData, out_blob.cbData as usize);
    Ok(base64_encode(guard.as_bytes()))
}

pub fn fill_csprng(buf: &mut [u8]) -> Result<(), RobiError> {
    if buf.is_empty() {
        return Ok(());
    }
    // SAFETY: System-preferred RNG writes directly into valid mutable slice `buf`.
    unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(|e| RobiError::from_hr("BCryptGenRandom", e))
}

pub fn unprotect_secret_b64(b64: &str) -> Result<DpapiBlob, RobiError> {
    unprotect_secret_b64_with_entropy(b64, DPAPI_ENTROPY)
}

pub fn unprotect_secret_b64_with_entropy(
    b64: &str,
    entropy: &[u8],
) -> Result<DpapiBlob, RobiError> {
    let mut raw = base64_decode(b64).map_err(|_| RobiError::Init("Invalid encrypted key data"))?;
    if raw.is_empty() {
        return Err(RobiError::Init("Empty encrypted key data"));
    }
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: raw.len() as u32,
        pbData: raw.as_mut_ptr(),
    };
    let mut entropy_bytes = entropy.to_vec();
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    // SAFETY: Blobs reference valid buffers; output is immediately wrapped in DpapiBlob.
    let res = unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    volatile_zeroize(&mut raw);
    volatile_zeroize(&mut entropy_bytes);
    res.map_err(|e| RobiError::from_hr("CryptUnprotectData", e))?;

    Ok(DpapiBlob::from_raw(
        out_blob.pbData,
        out_blob.cbData as usize,
    ))
}

pub fn volatile_zeroize(buf: &mut [u8]) {
    for b in buf {
        // SAFETY: Volatile store prevents compiler dead-store elimination.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

pub fn volatile_zeroize_u16(buf: &mut [u16]) {
    for ch in buf {
        // SAFETY: Volatile store prevents compiler dead-store elimination.
        unsafe { std::ptr::write_volatile(ch, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

pub fn volatile_zeroize_string(s: &mut String) {
    // SAFETY: Filling underlying bytes with ASCII NUL (0x00) always preserves valid UTF-8.
    let bytes = unsafe { s.as_bytes_mut() };
    volatile_zeroize(bytes);
    s.clear();
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(B64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(input: &str) -> Result<Vec<u8>, &'static str> {
    let bytes = input.trim().as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return Err("Invalid base64 length");
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let c0 = decode_val(chunk[0])?;
        let c1 = decode_val(chunk[1])?;
        let p2 = chunk[2] == b'=';
        let p3 = chunk[3] == b'=';
        let c2 = if p2 { 0 } else { decode_val(chunk[2])? };
        let c3 = if p3 { 0 } else { decode_val(chunk[3])? };

        if p2 && !p3 {
            return Err("Invalid base64 padding");
        }
        let triple = ((c0 as u32) << 18) | ((c1 as u32) << 12) | ((c2 as u32) << 6) | (c3 as u32);
        out.push(((triple >> 16) & 0xFF) as u8);
        if !p2 {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if !p3 {
            out.push((triple & 0xFF) as u8);
        }
    }
    Ok(out)
}

fn decode_val(b: u8) -> Result<u8, &'static str> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err("Invalid base64 character"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip_and_rejects_bad_input() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_decode("Zg==").unwrap(), b"f");
        assert_eq!(base64_decode("Zm8=").unwrap(), b"fo");
        assert_eq!(base64_decode("Zm9v").unwrap(), b"foo");
        assert!(base64_decode("abc").is_err());
        assert!(base64_decode("ab=c").is_err());
        assert!(base64_decode("ab?=").is_err());
    }

    #[test]
    fn dpapi_round_trip_hides_plaintext() {
        let fake_secret = b"AQ.DUMMY_TEST_KEY_NOT_REAL";
        let encrypted = protect_secret_b64(fake_secret).unwrap();
        assert!(!encrypted.is_empty());
        assert!(!encrypted.contains("AQ."));
        assert!(!encrypted.contains("DUMMY_TEST_KEY"));

        let raw = base64_decode(&encrypted).unwrap();
        assert!(!raw.windows(3).any(|w| w == b"AQ."));
        assert!(!raw
            .windows(b"DUMMY_TEST_KEY".len())
            .any(|w| w == b"DUMMY_TEST_KEY"));

        let decrypted = unprotect_secret_b64(&encrypted).unwrap();
        assert_eq!(decrypted.as_bytes(), fake_secret);
    }

    #[test]
    fn dpapi_rejects_one_bit_tamper() {
        let fake_secret = b"AQ.DUMMY_TEST_KEY_NOT_REAL";
        let encrypted = protect_secret_b64(fake_secret).unwrap();
        let mut raw = base64_decode(&encrypted).unwrap();
        let mid = raw.len() / 2;
        raw[mid] ^= 0x01;
        let tampered = base64_encode(&raw);
        assert!(unprotect_secret_b64(&tampered).is_err());
    }

    #[test]
    fn dpapi_rejects_malformed_and_truncated_inputs() {
        assert!(unprotect_secret_b64("").is_err());
        assert!(unprotect_secret_b64("   ").is_err());
        assert!(unprotect_secret_b64("not!base64").is_err());

        let encrypted = protect_secret_b64(b"AQ.DUMMY_TEST_KEY_NOT_REAL").unwrap();
        let raw = base64_decode(&encrypted).unwrap();
        let truncated = base64_encode(&raw[..raw.len() / 2]);
        assert!(unprotect_secret_b64(&truncated).is_err());
    }

    #[test]
    fn dpapi_rejects_entropy_mismatch() {
        let encrypted = protect_secret_b64(b"AQ.DUMMY_TEST_KEY_NOT_REAL").unwrap();
        assert!(unprotect_secret_b64_with_entropy(&encrypted, b"Robi.WrongEntropy.v1").is_err());
    }

    #[test]
    fn dpapi_link_entropy_isolated_from_gemini_entropy() {
        let fake_psk = [0xA5u8; 32];
        let encrypted =
            protect_secret_b64_with_entropy(&fake_psk, LINK_DPAPI_ENTROPY, "Robi Link PSK")
                .unwrap();
        assert!(unprotect_secret_b64(&encrypted).is_err());
        let decrypted = unprotect_secret_b64_with_entropy(&encrypted, LINK_DPAPI_ENTROPY).unwrap();
        assert_eq!(decrypted.as_bytes(), &fake_psk);
    }

    #[test]
    fn csprng_fills_nonzero_bytes() {
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        fill_csprng(&mut a).unwrap();
        fill_csprng(&mut b).unwrap();
        assert_ne!(a, [0u8; 32]);
        assert_ne!(a, b);
    }
}
