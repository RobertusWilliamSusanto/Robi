pub mod kdf;
pub mod protocol;
pub mod sanitize;
pub mod server;

use std::fmt::{self, Write as _};
use std::net::{IpAddr, Ipv4Addr, UdpSocket};

use qrcodegen::{QrCode, QrCodeEcc};

use self::kdf::sha256;
use self::protocol::Psk256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    AuthFailed,
    Protocol(String),
    FrameTooLarge,
    RekeyRequired,
    InvalidAddress(String),
    Io(String),
    Crypto(String),
    PairingUnavailable(String),
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuthFailed => write!(f, "Authentication failed"),
            Self::Protocol(msg) => write!(f, "Protocol error: {msg}"),
            Self::FrameTooLarge => write!(f, "Frame payload exceeds limit"),
            Self::RekeyRequired => write!(f, "Session frame limit reached"),
            Self::InvalidAddress(msg) => write!(f, "Invalid LAN address: {msg}"),
            Self::Io(msg) => write!(f, "I/O error: {msg}"),
            Self::Crypto(msg) => write!(f, "Crypto error: {msg}"),
            Self::PairingUnavailable(msg) => write!(f, "{msg}"),
        }
    }
}

impl From<std::io::Error> for LinkError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

pub fn is_rfc1918_ipv4(ip: IpAddr) -> bool {
    let IpAddr::V4(v4) = ip else {
        return false;
    };
    let [a, b, _, _] = v4.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

pub fn discover_lan_ipv4(override_ip: &str) -> Result<Ipv4Addr, LinkError> {
    let trimmed = override_ip.trim();
    if !trimmed.is_empty() {
        let parsed: Ipv4Addr = trimmed
            .parse()
            .map_err(|_| LinkError::InvalidAddress(format!("'{trimmed}' is not a valid IPv4")))?;
        if !is_rfc1918_ipv4(IpAddr::V4(parsed)) {
            return Err(LinkError::InvalidAddress(format!(
                "'{trimmed}' is outside RFC 1918 private ranges"
            )));
        }
        return Ok(parsed);
    }

    // Pure OS routing-table lookup; UDP connect sends zero packets.
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    sock.connect("192.0.2.1:80")?;
    let IpAddr::V4(local) = sock.local_addr()?.ip() else {
        return Err(LinkError::PairingUnavailable(
            "No IPv4 LAN interface found. Set bind_ip_override in config.json.".to_string(),
        ));
    };
    if !is_rfc1918_ipv4(IpAddr::V4(local)) {
        return Err(LinkError::PairingUnavailable(
            "Detected IP is not private LAN (RFC 1918). Set bind_ip_override.".to_string(),
        ));
    }
    Ok(local)
}

const B64URL_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn base64url_encode_nopad(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64URL_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64URL_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64URL_TABLE[((triple >> 6) & 0x3F) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64URL_TABLE[(triple & 0x3F) as usize] as char);
        }
    }
    out
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes().iter().take(32) {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

pub fn psk_fingerprint_hex8(psk: &Psk256) -> String {
    let digest = sha256(psk.as_bytes());
    let mut fp = String::with_capacity(8);
    for b in &digest[..4] {
        let _ = write!(fp, "{b:02x}");
    }
    fp
}

pub fn build_pairing_uri(ip: Ipv4Addr, port: u16, psk: &Psk256, pc_name: &str) -> (String, String) {
    let psk_b64 = base64url_encode_nopad(psk.as_bytes());
    let fp = psk_fingerprint_hex8(psk);
    let safe_name = percent_encode(pc_name);
    let uri = format!("robilink://v1?ip={ip}&port={port}&psk={psk_b64}&fp={fp}&name={safe_name}");
    (uri, fp)
}

pub fn encode_qr_matrix(uri: &str) -> Result<(usize, Vec<bool>), LinkError> {
    let qr = QrCode::encode_text(uri, QrCodeEcc::Medium)
        .map_err(|_| LinkError::Crypto("Pairing URI too large for QR code".to_string()))?;
    let size = qr.size() as usize;
    let mut modules = Vec::with_capacity(size * size);
    for y in 0..size {
        for x in 0..size {
            modules.push(qr.get_module(x as i32, y as i32));
        }
    }
    Ok((size, modules))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc1918_filter_accepts_private_and_rejects_public() {
        for ip in ["10.0.0.1", "172.16.5.4", "172.31.255.254", "192.168.1.2"] {
            assert!(
                is_rfc1918_ipv4(ip.parse().unwrap()),
                "expected private: {ip}"
            );
        }
        for ip in [
            "8.8.8.8",
            "172.15.0.1",
            "172.32.0.1",
            "169.254.1.1",
            "127.0.0.1",
        ] {
            assert!(
                !is_rfc1918_ipv4(ip.parse().unwrap()),
                "expected rejected: {ip}"
            );
        }
    }

    #[test]
    fn pairing_uri_and_qr_matrix_valid() {
        let psk = Psk256::from_bytes([0xAB; 32]);
        let (uri, fp) = build_pairing_uri(Ipv4Addr::new(192, 168, 1, 10), 52841, &psk, "My PC");
        assert!(uri.starts_with("robilink://v1?ip=192.168.1.10&port=52841&psk="));
        assert!(uri.contains(&format!("&fp={fp}")));
        assert!(uri.contains("&name=My%20PC"));
        assert_eq!(fp.len(), 8);

        let (size, modules) = encode_qr_matrix(&uri).unwrap();
        assert!(size >= 21);
        assert_eq!(modules.len(), size * size);
    }
}
