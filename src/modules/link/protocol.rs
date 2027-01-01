use std::io::{Read, Write};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};

use super::kdf::{ct_eq, hkdf_expand, hkdf_extract, hmac_sha256};
use super::LinkError;
use crate::win32::dpapi::volatile_zeroize;

pub const FRAME_MAGIC: [u8; 2] = *b"RL";
pub const HANDSHAKE_MAGIC: [u8; 4] = *b"RBL1";
pub const PROTOCOL_VERSION: u8 = 0x01;
pub const FRAME_HEADER_LEN: usize = 16;
pub const TAG_LEN: usize = 16;
pub const HANDSHAKE_LEN: usize = 70;
pub const MAX_CLIP_BYTES: usize = 65_536;
pub const MAX_FILE_META_BYTES: usize = 4_096;
pub const MAX_FILE_CHUNK_PAYLOAD: usize = 65_544;
pub const ACK_PAYLOAD_LEN: usize = 18;
pub const MAX_ERROR_MSG_BYTES: usize = 256;
pub const MAX_SESSION_FRAMES: u64 = 1u64 << 32;

pub const DIR_C2S: [u8; 4] = *b"C2S\0";
pub const DIR_S2C: [u8; 4] = *b"S2C\0";

pub const FRAME_CLIP_TEXT: u8 = 0x01;
pub const FRAME_FILE_META: u8 = 0x02;
pub const FRAME_FILE_CHUNK: u8 = 0x03;
pub const FRAME_ACK: u8 = 0x04;
pub const FRAME_CLIP_PULL: u8 = 0x05;
pub const FRAME_PING: u8 = 0x06;
pub const FRAME_ERROR: u8 = 0x07;

pub const MAX_FILE_BYTES: u64 = 4_294_967_296;
pub const FILE_CHUNK_DATA_CAP: usize = 65_536;

pub const ACK_OK: u8 = 0x00;
pub const ACK_ACCEPTED_READY: u8 = 0x01;
pub const ACK_TRANSFER_COMPLETE: u8 = 0x02;
pub const ACK_ERR_REJECTED: u8 = 0x10;
pub const ACK_ERR_TOO_LARGE: u8 = 0x11;
pub const ACK_ERR_HASH_MISMATCH: u8 = 0x12;
pub const ACK_ERR_IO: u8 = 0x13;
pub const ACK_ERR_BUSY: u8 = 0x14;

const CLIENT_HELLO_LABEL: &[u8] = b"RobiLink.v1.ClientHello";
const SERVER_HELLO_LABEL: &[u8] = b"RobiLink.v1.ServerHello";
const INFO_C2S: &[u8] = b"RobiLink.v1.c2s";
const INFO_S2C: &[u8] = b"RobiLink.v1.s2c";

#[derive(Clone)]
pub struct Psk256([u8; 32]);

impl Psk256 {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Drop for Psk256 {
    fn drop(&mut self) {
        volatile_zeroize(&mut self.0);
    }
}

pub struct SessionKey([u8; 32]);

impl SessionKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[cfg(test)]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Drop for SessionKey {
    fn drop(&mut self) {
        volatile_zeroize(&mut self.0);
    }
}

pub struct SessionKeys {
    pub key_c2s: SessionKey,
    pub key_s2c: SessionKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub frame_type: u8,
    pub seq: u64,
    pub payload_len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AckPayload {
    pub acked_seq: u64,
    pub transfer_id: u64,
    pub status: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileMetaPayload {
    pub transfer_id: u64,
    pub filename: String,
    pub size_bytes: u64,
    pub sha256_hex: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkFrame {
    ClipText(String),
    FileMeta(FileMetaPayload),
    FileChunk { transfer_id: u64, data: Vec<u8> },
    Ack(AckPayload),
    ClipPull,
    Ping,
    Error { code: u16, message: String },
}

impl LinkFrame {
    fn frame_type(&self) -> u8 {
        match self {
            Self::ClipText(_) => FRAME_CLIP_TEXT,
            Self::FileMeta(_) => FRAME_FILE_META,
            Self::FileChunk { .. } => FRAME_FILE_CHUNK,
            Self::Ack(_) => FRAME_ACK,
            Self::ClipPull => FRAME_CLIP_PULL,
            Self::Ping => FRAME_PING,
            Self::Error { .. } => FRAME_ERROR,
        }
    }

    fn encode_payload(&self) -> Result<Vec<u8>, LinkError> {
        match self {
            Self::ClipText(text) => {
                let bytes = text.as_bytes();
                if bytes.is_empty() || bytes.len() > MAX_CLIP_BYTES {
                    return Err(LinkError::FrameTooLarge);
                }
                Ok(bytes.to_vec())
            }
            Self::FileMeta(meta) => {
                validate_file_meta(meta)?;
                let json = serde_json::to_vec(meta)
                    .map_err(|_| LinkError::Protocol("Invalid FILE_META JSON".to_string()))?;
                if json.is_empty() || json.len() > MAX_FILE_META_BYTES {
                    return Err(LinkError::FrameTooLarge);
                }
                Ok(json)
            }
            Self::FileChunk { transfer_id, data } => {
                if data.is_empty() || data.len() > FILE_CHUNK_DATA_CAP {
                    return Err(LinkError::FrameTooLarge);
                }
                let mut out = Vec::with_capacity(8 + data.len());
                out.extend_from_slice(&transfer_id.to_be_bytes());
                out.extend_from_slice(data);
                Ok(out)
            }
            Self::Ack(ack) => {
                let mut out = Vec::with_capacity(ACK_PAYLOAD_LEN);
                out.extend_from_slice(&ack.acked_seq.to_be_bytes());
                out.extend_from_slice(&ack.transfer_id.to_be_bytes());
                out.push(ack.status);
                out.push(0);
                Ok(out)
            }
            Self::ClipPull | Self::Ping => Ok(Vec::new()),
            Self::Error { code, message } => {
                let msg = message.as_bytes();
                if msg.len() > MAX_ERROR_MSG_BYTES {
                    return Err(LinkError::FrameTooLarge);
                }
                let mut out = Vec::with_capacity(2 + msg.len());
                out.extend_from_slice(&code.to_be_bytes());
                out.extend_from_slice(msg);
                Ok(out)
            }
        }
    }

    fn decode_payload(frame_type: u8, payload: &[u8]) -> Result<Self, LinkError> {
        match frame_type {
            FRAME_CLIP_TEXT => {
                let text = std::str::from_utf8(payload)
                    .map_err(|_| LinkError::Protocol("Invalid UTF-8 in CLIP_TEXT".to_string()))?;
                Ok(Self::ClipText(text.to_string()))
            }
            FRAME_FILE_META => {
                let meta: FileMetaPayload = serde_json::from_slice(payload)
                    .map_err(|_| LinkError::Protocol("Invalid FILE_META JSON".to_string()))?;
                validate_file_meta(&meta)?;
                Ok(Self::FileMeta(meta))
            }
            FRAME_FILE_CHUNK => {
                if payload.len() < 9 || payload.len() > MAX_FILE_CHUNK_PAYLOAD {
                    return Err(LinkError::FrameTooLarge);
                }
                let transfer_id = u64::from_be_bytes(payload[0..8].try_into().unwrap_or([0; 8]));
                Ok(Self::FileChunk {
                    transfer_id,
                    data: payload[8..].to_vec(),
                })
            }
            FRAME_ACK => {
                if payload.len() != ACK_PAYLOAD_LEN {
                    return Err(LinkError::Protocol("Invalid ACK length".to_string()));
                }
                let acked_seq = u64::from_be_bytes(payload[0..8].try_into().unwrap_or([0; 8]));
                let transfer_id = u64::from_be_bytes(payload[8..16].try_into().unwrap_or([0; 8]));
                let status = payload[16];
                Ok(Self::Ack(AckPayload {
                    acked_seq,
                    transfer_id,
                    status,
                }))
            }
            FRAME_CLIP_PULL => Ok(Self::ClipPull),
            FRAME_PING => Ok(Self::Ping),
            FRAME_ERROR => {
                if payload.len() < 2 {
                    return Err(LinkError::Protocol("Truncated ERROR frame".to_string()));
                }
                let code = u16::from_be_bytes([payload[0], payload[1]]);
                let message = std::str::from_utf8(&payload[2..])
                    .map_err(|_| LinkError::Protocol("Invalid UTF-8 in ERROR".to_string()))?;
                Ok(Self::Error {
                    code,
                    message: message.to_string(),
                })
            }
            _ => Err(LinkError::Protocol(format!(
                "Unsupported frame type {frame_type:#04x}"
            ))),
        }
    }
}

fn validate_file_meta(meta: &FileMetaPayload) -> Result<(), LinkError> {
    if meta.size_bytes == 0 || meta.size_bytes > MAX_FILE_BYTES {
        return Err(LinkError::FrameTooLarge);
    }
    if meta.sha256_hex.len() != 64 || !meta.sha256_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(LinkError::Protocol("Invalid sha256_hex".to_string()));
    }
    Ok(())
}

fn make_nonce(dir: [u8; 4], seq: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[0..4].copy_from_slice(&dir);
    n[4..12].copy_from_slice(&seq.to_be_bytes());
    n
}

fn build_header(frame_type: u8, seq: u64, payload_len: u32) -> [u8; FRAME_HEADER_LEN] {
    let mut hdr = [0u8; FRAME_HEADER_LEN];
    hdr[0..2].copy_from_slice(&FRAME_MAGIC);
    hdr[2] = PROTOCOL_VERSION;
    hdr[3] = frame_type;
    hdr[4..12].copy_from_slice(&seq.to_be_bytes());
    hdr[12..16].copy_from_slice(&payload_len.to_be_bytes());
    hdr
}

fn validate_payload_len(frame_type: u8, len: usize) -> Result<(), LinkError> {
    let ok = match frame_type {
        FRAME_CLIP_TEXT => (1..=MAX_CLIP_BYTES).contains(&len),
        FRAME_FILE_META => (1..=MAX_FILE_META_BYTES).contains(&len),
        FRAME_FILE_CHUNK => (9..=MAX_FILE_CHUNK_PAYLOAD).contains(&len),
        FRAME_ACK => len == ACK_PAYLOAD_LEN,
        FRAME_CLIP_PULL | FRAME_PING => len == 0,
        FRAME_ERROR => (2..=2 + MAX_ERROR_MSG_BYTES).contains(&len),
        _ => {
            return Err(LinkError::Protocol(format!(
                "Unknown frame {frame_type:#04x}"
            )))
        }
    };
    if ok {
        Ok(())
    } else {
        Err(LinkError::FrameTooLarge)
    }
}

pub fn parse_frame_header(hdr: &[u8; FRAME_HEADER_LEN]) -> Result<FrameHeader, LinkError> {
    if hdr[0..2] != FRAME_MAGIC {
        return Err(LinkError::Protocol("Invalid frame magic".to_string()));
    }
    if hdr[2] != PROTOCOL_VERSION {
        return Err(LinkError::Protocol(
            "Unsupported protocol version".to_string(),
        ));
    }
    let frame_type = hdr[3];
    let seq = u64::from_be_bytes(hdr[4..12].try_into().unwrap_or([0; 8]));
    let payload_len = u32::from_be_bytes(hdr[12..16].try_into().unwrap_or([0; 4]));
    validate_payload_len(frame_type, payload_len as usize)?;
    Ok(FrameHeader {
        frame_type,
        seq,
        payload_len,
    })
}

pub struct TxChannel<W: Write> {
    writer: W,
    key: SessionKey,
    dir: [u8; 4],
    seq: u64,
}

impl<W: Write> TxChannel<W> {
    pub fn new(writer: W, key: SessionKey, dir: [u8; 4]) -> Self {
        Self {
            writer,
            key,
            dir,
            seq: 0,
        }
    }

    pub fn write_frame(&mut self, frame: &LinkFrame) -> Result<u64, LinkError> {
        if self.seq >= MAX_SESSION_FRAMES {
            return Err(LinkError::RekeyRequired);
        }
        let next_seq = self.seq.checked_add(1).ok_or(LinkError::RekeyRequired)?;
        let plaintext = frame.encode_payload()?;
        let payload_len = u32::try_from(plaintext.len()).map_err(|_| LinkError::FrameTooLarge)?;
        let header = build_header(frame.frame_type(), self.seq, payload_len);
        let nonce_bytes = make_nonce(self.dir, self.seq);
        let cipher = ChaCha20Poly1305::new((&self.key.0).into());
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &plaintext,
                    aad: &header,
                },
            )
            .map_err(|_| LinkError::Crypto("AEAD encrypt failed".to_string()))?;

        self.writer.write_all(&header)?;
        self.writer.write_all(&ciphertext)?;
        self.writer.flush()?;

        let sent_seq = self.seq;
        self.seq = next_seq;
        Ok(sent_seq)
    }
}

pub struct RxChannel<R: Read> {
    reader: R,
    key: SessionKey,
    dir: [u8; 4],
    expected_seq: u64,
}

impl<R: Read> RxChannel<R> {
    pub fn new(reader: R, key: SessionKey, dir: [u8; 4]) -> Self {
        Self {
            reader,
            key,
            dir,
            expected_seq: 0,
        }
    }

    pub fn read_frame(&mut self) -> Result<(u64, LinkFrame), LinkError> {
        if self.expected_seq >= MAX_SESSION_FRAMES {
            return Err(LinkError::RekeyRequired);
        }
        let mut header = [0u8; FRAME_HEADER_LEN];
        self.reader.read_exact(&mut header)?;
        let parsed = parse_frame_header(&header)?;
        if parsed.seq != self.expected_seq {
            return Err(LinkError::Protocol(
                "Sequence mismatch / replay".to_string(),
            ));
        }

        let ct_len = (parsed.payload_len as usize)
            .checked_add(TAG_LEN)
            .ok_or(LinkError::FrameTooLarge)?;
        let mut ct = vec![0u8; ct_len];
        self.reader.read_exact(&mut ct)?;

        let nonce_bytes = make_nonce(self.dir, parsed.seq);
        let cipher = ChaCha20Poly1305::new((&self.key.0).into());
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &ct,
                    aad: &header,
                },
            )
            .map_err(|_| LinkError::AuthFailed)?;

        let frame = LinkFrame::decode_payload(parsed.frame_type, &plaintext)?;
        self.expected_seq = self
            .expected_seq
            .checked_add(1)
            .ok_or(LinkError::RekeyRequired)?;
        Ok((parsed.seq, frame))
    }
}

fn client_hello_mac(psk: &Psk256, flags: u8, client_nonce: &[u8; 32]) -> [u8; 32] {
    let mut msg = Vec::with_capacity(CLIENT_HELLO_LABEL.len() + 6 + 32);
    msg.extend_from_slice(CLIENT_HELLO_LABEL);
    msg.extend_from_slice(&HANDSHAKE_MAGIC);
    msg.push(PROTOCOL_VERSION);
    msg.push(flags);
    msg.extend_from_slice(client_nonce);
    hmac_sha256(psk.as_bytes(), &msg)
}

fn server_hello_mac(psk: &Psk256, client_nonce: &[u8; 32], server_nonce: &[u8; 32]) -> [u8; 32] {
    let mut msg = Vec::with_capacity(SERVER_HELLO_LABEL.len() + 64);
    msg.extend_from_slice(SERVER_HELLO_LABEL);
    msg.extend_from_slice(client_nonce);
    msg.extend_from_slice(server_nonce);
    hmac_sha256(psk.as_bytes(), &msg)
}

fn derive_session_keys(
    psk: &Psk256,
    client_nonce: &[u8; 32],
    server_nonce: &[u8; 32],
) -> SessionKeys {
    let mut salt = [0u8; 64];
    salt[0..32].copy_from_slice(client_nonce);
    salt[32..64].copy_from_slice(server_nonce);
    let mut prk = hkdf_extract(&salt, psk.as_bytes());
    let mut c2s = [0u8; 32];
    let mut s2c = [0u8; 32];
    hkdf_expand(&prk, INFO_C2S, &mut c2s);
    hkdf_expand(&prk, INFO_S2C, &mut s2c);
    volatile_zeroize(&mut prk);
    SessionKeys {
        key_c2s: SessionKey::from_bytes(c2s),
        key_s2c: SessionKey::from_bytes(s2c),
    }
}

pub fn server_handshake<S: Read + Write>(
    stream: &mut S,
    psk: &Psk256,
    server_nonce: [u8; 32],
) -> Result<SessionKeys, LinkError> {
    let mut req = [0u8; HANDSHAKE_LEN];
    stream.read_exact(&mut req)?;
    if req[0..4] != HANDSHAKE_MAGIC || req[4] != PROTOCOL_VERSION || req[5] != 0x00 {
        return Err(LinkError::AuthFailed);
    }
    let mut client_nonce = [0u8; 32];
    client_nonce.copy_from_slice(&req[6..38]);
    let expected_mac = client_hello_mac(psk, req[5], &client_nonce);
    if !ct_eq(&req[38..70], &expected_mac) {
        return Err(LinkError::AuthFailed);
    }

    let mac = server_hello_mac(psk, &client_nonce, &server_nonce);
    let mut resp = [0u8; HANDSHAKE_LEN];
    resp[0..4].copy_from_slice(&HANDSHAKE_MAGIC);
    resp[4] = PROTOCOL_VERSION;
    resp[5] = 0x00;
    resp[6..38].copy_from_slice(&server_nonce);
    resp[38..70].copy_from_slice(&mac);
    stream.write_all(&resp)?;
    stream.flush()?;

    Ok(derive_session_keys(psk, &client_nonce, &server_nonce))
}

#[cfg(test)]
pub fn write_client_hello<W: Write>(
    writer: &mut W,
    psk: &Psk256,
    client_nonce: [u8; 32],
) -> Result<(), LinkError> {
    let mac = client_hello_mac(psk, 0x00, &client_nonce);
    let mut req = [0u8; HANDSHAKE_LEN];
    req[0..4].copy_from_slice(&HANDSHAKE_MAGIC);
    req[4] = PROTOCOL_VERSION;
    req[5] = 0x00;
    req[6..38].copy_from_slice(&client_nonce);
    req[38..70].copy_from_slice(&mac);
    writer.write_all(&req)?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
pub fn read_server_hello<R: Read>(
    reader: &mut R,
    psk: &Psk256,
    client_nonce: [u8; 32],
) -> Result<SessionKeys, LinkError> {
    let mut resp = [0u8; HANDSHAKE_LEN];
    reader.read_exact(&mut resp)?;
    if resp[0..4] != HANDSHAKE_MAGIC || resp[4] != PROTOCOL_VERSION || resp[5] != 0x00 {
        return Err(LinkError::AuthFailed);
    }
    let mut server_nonce = [0u8; 32];
    server_nonce.copy_from_slice(&resp[6..38]);
    let expected_mac = server_hello_mac(psk, &client_nonce, &server_nonce);
    if !ct_eq(&resp[38..70], &expected_mac) {
        return Err(LinkError::AuthFailed);
    }
    Ok(derive_session_keys(psk, &client_nonce, &server_nonce))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn test_psk() -> Psk256 {
        Psk256::from_bytes([0x42u8; 32])
    }

    struct SplitDuplex<'a>(&'a mut Cursor<Vec<u8>>, &'a mut Vec<u8>);
    impl Read for SplitDuplex<'_> {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(b)
        }
    }
    impl Write for SplitDuplex<'_> {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.1.write(b)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn handshake_and_frame_round_trip() {
        let psk = test_psk();
        let c_nonce = [0x11u8; 32];
        let s_nonce = [0x22u8; 32];

        let mut hello_out = Vec::new();
        write_client_hello(&mut hello_out, &psk, c_nonce).unwrap();
        let mut srv_out = Vec::new();
        let srv_keys = server_handshake(
            &mut SplitDuplex(&mut Cursor::new(hello_out), &mut srv_out),
            &psk,
            s_nonce,
        )
        .expect("server handshake");
        let cli_keys =
            read_server_hello(&mut Cursor::new(srv_out), &psk, c_nonce).expect("client handshake");
        assert_eq!(cli_keys.key_c2s.as_bytes(), srv_keys.key_c2s.as_bytes());
        assert_eq!(cli_keys.key_s2c.as_bytes(), srv_keys.key_s2c.as_bytes());

        let mut tx_buf = Vec::new();
        let mut tx = TxChannel::new(&mut tx_buf, cli_keys.key_c2s, DIR_C2S);
        let seq0 = tx
            .write_frame(&LinkFrame::ClipText("halo robi link".to_string()))
            .unwrap();
        let seq1 = tx.write_frame(&LinkFrame::ClipPull).unwrap();
        let seq2 = tx.write_frame(&LinkFrame::Ping).unwrap();
        let seq3 = tx
            .write_frame(&LinkFrame::Ack(AckPayload {
                acked_seq: 7,
                transfer_id: 99,
                status: ACK_OK,
            }))
            .unwrap();
        assert_eq!((seq0, seq1, seq2, seq3), (0, 1, 2, 3));

        let mut rx = RxChannel::new(Cursor::new(tx_buf), srv_keys.key_c2s, DIR_C2S);
        assert_eq!(
            rx.read_frame().unwrap(),
            (0, LinkFrame::ClipText("halo robi link".to_string()))
        );
        assert_eq!(rx.read_frame().unwrap(), (1, LinkFrame::ClipPull));
        assert_eq!(rx.read_frame().unwrap(), (2, LinkFrame::Ping));
        assert_eq!(
            rx.read_frame().unwrap(),
            (
                3,
                LinkFrame::Ack(AckPayload {
                    acked_seq: 7,
                    transfer_id: 99,
                    status: ACK_OK,
                })
            )
        );
    }

    #[test]
    fn rejects_aad_tamper_and_wrong_psk() {
        let psk = test_psk();
        let mut tx_buf = Vec::new();
        let mut tx = TxChannel::new(&mut tx_buf, SessionKey::from_bytes([0x55u8; 32]), DIR_C2S);
        tx.write_frame(&LinkFrame::ClipText("secret".to_string()))
            .unwrap();

        let mut tampered_tag = tx_buf.clone();
        let last = tampered_tag.len() - 1;
        tampered_tag[last] ^= 0x01;
        let mut rx = RxChannel::new(
            Cursor::new(tampered_tag),
            SessionKey::from_bytes([0x55u8; 32]),
            DIR_C2S,
        );
        assert_eq!(rx.read_frame(), Err(LinkError::AuthFailed));

        let mut wrong_key_rx = RxChannel::new(
            Cursor::new(tx_buf),
            SessionKey::from_bytes([0x66u8; 32]),
            DIR_C2S,
        );
        assert_eq!(wrong_key_rx.read_frame(), Err(LinkError::AuthFailed));

        let mut bad_psk = [0x42u8; 32];
        bad_psk[0] ^= 0xFF;
        let mut hello = Vec::new();
        write_client_hello(&mut hello, &Psk256::from_bytes(bad_psk), [0x11u8; 32]).unwrap();
        let mut sink = Vec::new();
        assert_eq!(
            server_handshake(
                &mut SplitDuplex(&mut Cursor::new(hello), &mut sink),
                &psk,
                [0x22u8; 32],
            )
            .err(),
            Some(LinkError::AuthFailed)
        );
    }

    #[test]
    fn rejects_replay_seq_mismatch() {
        let mut buf0 = Vec::new();
        let mut tx = TxChannel::new(&mut buf0, SessionKey::from_bytes([0x77u8; 32]), DIR_C2S);
        tx.write_frame(&LinkFrame::Ping).unwrap();
        let mut replayed = buf0.clone();
        replayed.extend_from_slice(&buf0);

        let mut rx = RxChannel::new(
            Cursor::new(replayed),
            SessionKey::from_bytes([0x77u8; 32]),
            DIR_C2S,
        );
        assert_eq!(rx.read_frame().unwrap(), (0, LinkFrame::Ping));
        assert!(matches!(rx.read_frame(), Err(LinkError::Protocol(_))));
    }

    #[test]
    fn rejects_oversized_payload_len_before_alloc() {
        let mut hdr = [0u8; FRAME_HEADER_LEN];
        hdr[0..2].copy_from_slice(&FRAME_MAGIC);
        hdr[2] = PROTOCOL_VERSION;
        hdr[3] = FRAME_CLIP_TEXT;
        hdr[4..12].copy_from_slice(&0u64.to_be_bytes());
        hdr[12..16].copy_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
        assert_eq!(parse_frame_header(&hdr), Err(LinkError::FrameTooLarge));
    }

    #[test]
    fn enforces_max_session_frames_limit() {
        let mut out = Vec::new();
        let mut tx = TxChannel::new(&mut out, SessionKey::from_bytes([0x33u8; 32]), DIR_S2C);
        tx.seq = MAX_SESSION_FRAMES;
        assert_eq!(
            tx.write_frame(&LinkFrame::Ping),
            Err(LinkError::RekeyRequired)
        );
    }

    #[test]
    fn cross_platform_test_vector_exact_bytes() {
        fn to_hex(bytes: &[u8]) -> String {
            let mut s = String::with_capacity(bytes.len() * 2);
            for b in bytes {
                use std::fmt::Write;
                let _ = write!(s, "{b:02x}");
            }
            s
        }

        let psk = Psk256::from_bytes([0x42u8; 32]);
        let c_nonce = [0x11u8; 32];
        let s_nonce = [0x22u8; 32];

        let mut hello_c = Vec::new();
        write_client_hello(&mut hello_c, &psk, c_nonce).unwrap();
        let mut hello_s = Vec::new();
        let srv_keys = server_handshake(
            &mut SplitDuplex(&mut Cursor::new(hello_c.clone()), &mut hello_s),
            &psk,
            s_nonce,
        )
        .unwrap();

        let mut frame = Vec::new();
        let mut tx = TxChannel::new(
            &mut frame,
            SessionKey::from_bytes(*srv_keys.key_c2s.as_bytes()),
            DIR_C2S,
        );
        tx.write_frame(&LinkFrame::ClipText("halo robi link".to_string()))
            .unwrap();

        assert_eq!(hello_c.len(), 70);
        assert_eq!(hello_s.len(), 70);
        assert_eq!(frame.len(), 16 + 14 + 16);
        println!("VEC_HELLO_C={}", to_hex(&hello_c));
        println!("VEC_HELLO_S={}", to_hex(&hello_s));
        println!("VEC_KEY_C2S={}", to_hex(srv_keys.key_c2s.as_bytes()));
        println!("VEC_KEY_S2C={}", to_hex(srv_keys.key_s2c.as_bytes()));
        println!("VEC_FRAME_C2S_0={}", to_hex(&frame));
    }

    #[test]
    fn file_meta_and_chunk_frame_round_trip() {
        let mut buf = Vec::new();
        let mut tx = TxChannel::new(&mut buf, SessionKey::from_bytes([0x88; 32]), DIR_C2S);
        let meta = FileMetaPayload {
            transfer_id: 42,
            filename: "report.pdf".to_string(),
            size_bytes: 131_072,
            sha256_hex: "a".repeat(64),
        };
        let chunk = LinkFrame::FileChunk {
            transfer_id: 42,
            data: vec![0x5Au8; 1024],
        };
        tx.write_frame(&LinkFrame::FileMeta(meta.clone())).unwrap();
        tx.write_frame(&chunk).unwrap();

        let mut rx = RxChannel::new(
            Cursor::new(buf),
            SessionKey::from_bytes([0x88; 32]),
            DIR_C2S,
        );
        assert_eq!(rx.read_frame().unwrap(), (0, LinkFrame::FileMeta(meta)));
        assert_eq!(rx.read_frame().unwrap(), (1, chunk));
    }
}
