use std::fmt::Write as _;
use std::fs::File;
use std::io::Read;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::kdf::Sha256Hasher;
use super::protocol::{
    server_handshake, AckPayload, FileMetaPayload, LinkFrame, Psk256, RxChannel, TxChannel,
    ACK_ACCEPTED_READY, ACK_ERR_BUSY, ACK_ERR_HASH_MISMATCH, ACK_ERR_IO, ACK_ERR_REJECTED,
    ACK_ERR_TOO_LARGE, ACK_OK, ACK_TRANSFER_COMPLETE, DIR_C2S, DIR_S2C, FILE_CHUNK_DATA_CAP,
    MAX_CLIP_BYTES, MAX_FILE_BYTES,
};
use super::sanitize::{
    resolve_downloads_link_dir, sanitize_incoming_filename, StreamingFileWriter,
};
use super::{is_rfc1918_ipv4, psk_fingerprint_hex8, LinkError};
use crate::modules::{UiNotifier, WorkerEvent, WorkerEventQueue};
use crate::win32::dpapi::{
    fill_csprng, protect_secret_b64_with_entropy, volatile_zeroize_string, LINK_DPAPI_ENTROPY,
};

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
pub const SESSION_TIMEOUT: Duration = Duration::from_secs(10);
pub const PAIR_TIMEOUT_MS: u32 = 120_000;

struct OutboundAckWaiter {
    transfer_id: u64,
    ack: Option<AckPayload>,
}

struct SharedState {
    shutdown: AtomicBool,
    active_peer: Mutex<Option<TcpStream>>,
    active_tx: Mutex<Option<TxChannel<TcpStream>>>,
    staged_clipboard: Mutex<Option<String>>,
    saved_psk: Mutex<Option<Psk256>>,
    pairing_psk: Mutex<Option<Psk256>>,
    receive_dir_override: Option<PathBuf>,
    outbound_ack: (Mutex<Option<OutboundAckWaiter>>, Condvar),
}

impl SharedState {
    fn clear_staged_clipboard(&self) {
        if let Ok(mut guard) = self.staged_clipboard.lock() {
            if let Some(mut old) = guard.take() {
                volatile_zeroize_string(&mut old);
            }
        }
    }

    fn clear_keys(&self) {
        if let Ok(mut p) = self.pairing_psk.lock() {
            *p = None;
        }
        if let Ok(mut s) = self.saved_psk.lock() {
            *s = None;
        }
    }

    fn wake_outbound_waiter(&self, ack: Option<AckPayload>) {
        let (lock, cvar) = &self.outbound_ack;
        if let Ok(mut g) = lock.lock() {
            if let Some(ref mut waiter) = *g {
                if let Some(a) = ack {
                    if a.transfer_id == waiter.transfer_id {
                        waiter.ack = Some(a);
                        cvar.notify_all();
                    }
                } else {
                    cvar.notify_all();
                }
            }
        }
    }
}

pub struct LinkServerHandle {
    bound_port: u16,
    shared: Arc<SharedState>,
    queue: WorkerEventQueue,
    notifier: UiNotifier,
    generation: u64,
    join_handle: Option<JoinHandle<()>>,
}

impl LinkServerHandle {
    pub fn start(
        port: u16,
        saved_psk: Option<Psk256>,
        pairing_psk: Option<Psk256>,
        queue: WorkerEventQueue,
        notifier: UiNotifier,
        generation: u64,
    ) -> Result<Self, LinkError> {
        Self::start_inner(
            port,
            saved_psk,
            pairing_psk,
            queue,
            notifier,
            generation,
            false,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start_inner(
        port: u16,
        saved_psk: Option<Psk256>,
        pairing_psk: Option<Psk256>,
        queue: WorkerEventQueue,
        notifier: UiNotifier,
        generation: u64,
        allow_loopback: bool,
        receive_dir_override: Option<PathBuf>,
    ) -> Result<Self, LinkError> {
        let listener = TcpListener::bind(("0.0.0.0", port))?;
        let bound_port = listener.local_addr()?.port();
        listener.set_nonblocking(false)?;

        let shared = Arc::new(SharedState {
            shutdown: AtomicBool::new(false),
            active_peer: Mutex::new(None),
            active_tx: Mutex::new(None),
            staged_clipboard: Mutex::new(None),
            saved_psk: Mutex::new(saved_psk),
            pairing_psk: Mutex::new(pairing_psk),
            receive_dir_override,
            outbound_ack: (Mutex::new(None), Condvar::new()),
        });

        let thread_shared = Arc::clone(&shared);
        let thread_queue = queue.clone();
        let join_handle =
            thread::Builder::new()
                .name("robi-link".to_string())
                .spawn(move || {
                    accept_loop(
                        listener,
                        thread_shared,
                        thread_queue,
                        notifier,
                        generation,
                        allow_loopback,
                    );
                })?;

        Ok(Self {
            bound_port,
            shared,
            queue,
            notifier,
            generation,
            join_handle: Some(join_handle),
        })
    }

    pub fn bound_port(&self) -> u16 {
        self.bound_port
    }

    /// Sends clipboard text off the UI thread when a peer is connected, otherwise stages it in RAM for CLIP_PULL.
    /// Returns `Ok(true)` if dispatched live, `Ok(false)` if staged.
    pub fn push_or_stage_clipboard(&self, text: String) -> Result<bool, LinkError> {
        if text.is_empty() || text.len() > MAX_CLIP_BYTES {
            return Err(LinkError::FrameTooLarge);
        }
        let has_live_peer = self
            .shared
            .active_tx
            .lock()
            .ok()
            .is_some_and(|g| g.is_some());
        if has_live_peer {
            let shared = Arc::clone(&self.shared);
            thread::Builder::new()
                .name("robi-link-tx".to_string())
                .spawn(move || {
                    let sent_ok = send_frame_locked(&shared, &LinkFrame::ClipText(text.clone()));
                    if !sent_ok {
                        if let Ok(mut stage) = shared.staged_clipboard.lock() {
                            if let Some(mut old) = stage.replace(text) {
                                volatile_zeroize_string(&mut old);
                            }
                        }
                    } else {
                        let mut wipe = text;
                        volatile_zeroize_string(&mut wipe);
                    }
                })?;
            return Ok(true);
        }
        if let Ok(mut stage) = self.shared.staged_clipboard.lock() {
            if let Some(mut old) = stage.replace(text) {
                volatile_zeroize_string(&mut old);
            }
        }
        Ok(false)
    }

    /// Streams a local file in 64 KB chunks to an active Live Link peer (never buffers full file in RAM).
    pub fn send_file(&self, path: PathBuf) -> Result<(), LinkError> {
        let has_live_peer = self
            .shared
            .active_tx
            .lock()
            .ok()
            .is_some_and(|g| g.is_some());
        if !has_live_peer {
            return Err(LinkError::PairingUnavailable(
                "Connect Android Live Link first to send files.".to_string(),
            ));
        }

        let shared = Arc::clone(&self.shared);
        let queue = self.queue.clone();
        let notifier = self.notifier;
        let generation = self.generation;
        thread::Builder::new()
            .name("robi-link-file-tx".to_string())
            .spawn(move || {
                let filename = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file.bin")
                    .to_string();
                let res = stream_file_outbound(&shared, &path, &filename);
                queue.push(WorkerEvent::LinkTransferCompleted {
                    generation,
                    filename,
                    outbound: true,
                    result: res.map_err(|e| e.to_string()),
                });
                notifier.notify_worker_event();
            })?;
        Ok(())
    }

    pub fn shutdown_and_join(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.shared.wake_outbound_waiter(None);
        if let Ok(mut peer) = self.shared.active_peer.lock() {
            if let Some(stream) = peer.take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
        if let Ok(mut tx) = self.shared.active_tx.lock() {
            *tx = None;
        }
        // Loopback self-connect wakes blocking TcpListener::accept() immediately without polling.
        let addr = SocketAddr::from(([127, 0, 0, 1], self.bound_port));
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(200));

        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
        self.shared.clear_staged_clipboard();
        self.shared.clear_keys();
    }
}

impl Drop for LinkServerHandle {
    fn drop(&mut self) {
        if self.join_handle.is_some() {
            self.stop_inner();
        } else {
            self.shared.clear_staged_clipboard();
            self.shared.clear_keys();
        }
    }
}

fn send_frame_locked(shared: &SharedState, frame: &LinkFrame) -> bool {
    if let Ok(mut tx_guard) = shared.active_tx.lock() {
        if let Some(tx) = tx_guard.as_mut() {
            let ok = tx.write_frame(frame).is_ok();
            if !ok {
                *tx_guard = None;
            }
            return ok;
        }
    }
    false
}

fn wait_for_ack(
    shared: &SharedState,
    transfer_id: u64,
    timeout: Duration,
) -> Result<AckPayload, LinkError> {
    let (lock, cvar) = &shared.outbound_ack;
    let mut guard = lock
        .lock()
        .map_err(|_| LinkError::Io("ACK lock poisoned".to_string()))?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if shared.shutdown.load(Ordering::SeqCst) {
            *guard = None;
            return Err(LinkError::Io("Transfer cancelled".to_string()));
        }
        if let Some(ref waiter) = *guard {
            if waiter.transfer_id == transfer_id {
                if let Some(ack) = waiter.ack {
                    *guard = None;
                    return Ok(ack);
                }
            }
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            *guard = None;
            return Err(LinkError::Io("Timed out waiting for peer ACK".to_string()));
        }
        let (next, _) = cvar
            .wait_timeout(guard, deadline - now)
            .map_err(|_| LinkError::Io("ACK wait failed".to_string()))?;
        guard = next;
    }
}

fn stream_file_outbound(
    shared: &SharedState,
    path: &PathBuf,
    raw_name: &str,
) -> Result<String, LinkError> {
    let clean_name = sanitize_incoming_filename(raw_name)?;
    let meta = std::fs::metadata(path)?;
    let size_bytes = meta.len();
    if size_bytes == 0 || size_bytes > MAX_FILE_BYTES {
        return Err(LinkError::FrameTooLarge);
    }

    // Pass 1: incremental SHA-256 using fixed 64 KB stack/heap buffer (no full-file read).
    let mut buf = vec![0u8; FILE_CHUNK_DATA_CAP];
    let mut file = File::open(path)?;
    let mut hasher = Sha256Hasher::new();
    loop {
        if shared.shutdown.load(Ordering::SeqCst) {
            return Err(LinkError::Io("Transfer cancelled".to_string()));
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut sha256_hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(sha256_hex, "{b:02x}");
    }

    let mut id_bytes = [0u8; 8];
    fill_csprng(&mut id_bytes).map_err(|e| LinkError::Crypto(e.to_string()))?;
    let transfer_id = u64::from_be_bytes(id_bytes);

    {
        let (lock, _) = &shared.outbound_ack;
        if let Ok(mut g) = lock.lock() {
            *g = Some(OutboundAckWaiter {
                transfer_id,
                ack: None,
            });
        }
    }

    let meta_frame = LinkFrame::FileMeta(FileMetaPayload {
        transfer_id,
        filename: clean_name.clone(),
        size_bytes,
        sha256_hex,
    });
    if !send_frame_locked(shared, &meta_frame) {
        shared.wake_outbound_waiter(None);
        return Err(LinkError::Io("Failed to send FILE_META".to_string()));
    }

    let ready = wait_for_ack(shared, transfer_id, SESSION_TIMEOUT)?;
    if ready.status != ACK_ACCEPTED_READY {
        return Err(LinkError::Protocol(format!(
            "Peer rejected file (status {:#04x})",
            ready.status
        )));
    }

    // Re-arm waiter for final TRANSFER_COMPLETE ACK.
    {
        let (lock, _) = &shared.outbound_ack;
        if let Ok(mut g) = lock.lock() {
            *g = Some(OutboundAckWaiter {
                transfer_id,
                ack: None,
            });
        }
    }

    // Pass 2: stream 64 KB chunks straight from disk.
    let mut file = File::open(path)?;
    loop {
        if shared.shutdown.load(Ordering::SeqCst) {
            return Err(LinkError::Io("Transfer cancelled".to_string()));
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let chunk = LinkFrame::FileChunk {
            transfer_id,
            data: buf[..n].to_vec(),
        };
        if !send_frame_locked(shared, &chunk) {
            shared.wake_outbound_waiter(None);
            return Err(LinkError::Io("Connection lost mid-transfer".to_string()));
        }
    }

    let done = wait_for_ack(shared, transfer_id, Duration::from_secs(15))?;
    if done.status != ACK_TRANSFER_COMPLETE {
        return Err(LinkError::Protocol(format!(
            "Transfer failed on peer (status {:#04x})",
            done.status
        )));
    }
    Ok(clean_name)
}

fn accept_loop(
    listener: TcpListener,
    shared: Arc<SharedState>,
    queue: WorkerEventQueue,
    notifier: UiNotifier,
    generation: u64,
    allow_loopback: bool,
) {
    while let Ok((stream, addr)) = listener.accept() {
        if shared.shutdown.load(Ordering::SeqCst) {
            let _ = stream.shutdown(Shutdown::Both);
            break;
        }
        let is_allowed_ip =
            is_rfc1918_ipv4(addr.ip()) || (allow_loopback && addr.ip().is_loopback());
        if !is_allowed_ip {
            let _ = stream.shutdown(Shutdown::Both);
            continue;
        }
        handle_peer(stream, addr, &shared, &queue, notifier, generation);
    }
}

fn handle_peer(
    mut stream: TcpStream,
    addr: SocketAddr,
    shared: &Arc<SharedState>,
    queue: &WorkerEventQueue,
    notifier: UiNotifier,
    generation: u64,
) {
    let _ = stream.set_nodelay(true);
    // Strict 2s timeout before HELLO_CLIENT authentication to mitigate LAN slowloris.
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));

    if let Ok(clone) = stream.try_clone() {
        if let Ok(mut peer) = shared.active_peer.lock() {
            *peer = Some(clone);
        }
    }

    let (candidate_psk, is_pairing) = {
        let pairing = shared.pairing_psk.lock().ok().and_then(|g| g.clone());
        if let Some(p) = pairing {
            (p, true)
        } else {
            let saved = shared.saved_psk.lock().ok().and_then(|g| g.clone());
            match saved {
                Some(p) => (p, false),
                None => {
                    clear_active_handles(shared);
                    let _ = stream.shutdown(Shutdown::Both);
                    return;
                }
            }
        }
    };

    let mut server_nonce = [0u8; 32];
    if fill_csprng(&mut server_nonce).is_err() {
        clear_active_handles(shared);
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }

    let keys = match server_handshake(&mut stream, &candidate_psk, server_nonce) {
        Ok(k) => k,
        Err(_) => {
            clear_active_handles(shared);
            let _ = stream.shutdown(Shutdown::Both);
            return;
        }
    };

    if is_pairing {
        if let Ok(enc_b64) = protect_secret_b64_with_entropy(
            candidate_psk.as_bytes(),
            LINK_DPAPI_ENTROPY,
            "Robi Link PSK",
        ) {
            let fp = psk_fingerprint_hex8(&candidate_psk);
            if let Ok(mut s) = shared.saved_psk.lock() {
                *s = Some(candidate_psk.clone());
            }
            if let Ok(mut p) = shared.pairing_psk.lock() {
                *p = None;
            }
            queue.push(WorkerEvent::LinkPaired {
                generation,
                encrypted_psk_b64: enc_b64,
                fingerprint: fp,
            });
            notifier.notify_worker_event();
        }
    }

    // Upgrade to 10s operational timeout only after handshake succeeds.
    let _ = stream.set_read_timeout(Some(SESSION_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SESSION_TIMEOUT));

    let Ok(tx_stream) = stream.try_clone() else {
        clear_active_handles(shared);
        return;
    };
    let tx = TxChannel::new(tx_stream, keys.key_s2c, DIR_S2C);
    if let Ok(mut tx_guard) = shared.active_tx.lock() {
        *tx_guard = Some(tx);
    }
    let mut rx = RxChannel::new(stream, keys.key_c2s, DIR_C2S);
    // Scoped to this session: Drop automatically deletes unfinished .part on any exit/abort.
    let mut active_rx_file: Option<(u64, String, StreamingFileWriter)> = None;

    queue.push(WorkerEvent::LinkPeerConnected {
        generation,
        peer_ip: addr.ip().to_string(),
    });
    notifier.notify_worker_event();

    loop {
        if shared.shutdown.load(Ordering::SeqCst) {
            break;
        }
        let (seq, frame) = match rx.read_frame() {
            Ok(pair) => pair,
            Err(LinkError::Io(_)) => break,
            Err(err) => {
                queue.push(WorkerEvent::LinkError {
                    generation,
                    message: err.to_string(),
                });
                notifier.notify_worker_event();
                break;
            }
        };

        let reply = match frame {
            LinkFrame::ClipText(text) => {
                queue.push(WorkerEvent::LinkClipboardReceived { generation, text });
                notifier.notify_worker_event();
                Some(LinkFrame::Ack(AckPayload {
                    acked_seq: seq,
                    transfer_id: 0,
                    status: ACK_OK,
                }))
            }
            // CLIP_PULL contract: strictly clipboard-only (CLIP_TEXT if staged, ACK(OK) if empty).
            LinkFrame::ClipPull => {
                let staged = shared
                    .staged_clipboard
                    .lock()
                    .ok()
                    .and_then(|mut g| g.take());
                match staged {
                    Some(mut text) => {
                        let out = text.clone();
                        volatile_zeroize_string(&mut text);
                        Some(LinkFrame::ClipText(out))
                    }
                    None => Some(LinkFrame::Ack(AckPayload {
                        acked_seq: seq,
                        transfer_id: 0,
                        status: ACK_OK,
                    })),
                }
            }
            LinkFrame::FileMeta(meta) => {
                if active_rx_file.is_some() {
                    Some(LinkFrame::Ack(AckPayload {
                        acked_seq: seq,
                        transfer_id: meta.transfer_id,
                        status: ACK_ERR_BUSY,
                    }))
                } else if meta.size_bytes > MAX_FILE_BYTES {
                    Some(LinkFrame::Ack(AckPayload {
                        acked_seq: seq,
                        transfer_id: meta.transfer_id,
                        status: ACK_ERR_TOO_LARGE,
                    }))
                } else {
                    let target_dir = match shared.receive_dir_override {
                        Some(ref d) => Ok(d.clone()),
                        None => resolve_downloads_link_dir(),
                    };
                    match target_dir.and_then(|dir| {
                        let clean = sanitize_incoming_filename(&meta.filename)?;
                        let writer = StreamingFileWriter::create(
                            &dir,
                            &clean,
                            meta.size_bytes,
                            &meta.sha256_hex,
                        )?;
                        Ok((clean, writer))
                    }) {
                        Ok((clean, writer)) => {
                            active_rx_file = Some((meta.transfer_id, clean, writer));
                            Some(LinkFrame::Ack(AckPayload {
                                acked_seq: seq,
                                transfer_id: meta.transfer_id,
                                status: ACK_ACCEPTED_READY,
                            }))
                        }
                        Err(_) => Some(LinkFrame::Ack(AckPayload {
                            acked_seq: seq,
                            transfer_id: meta.transfer_id,
                            status: ACK_ERR_REJECTED,
                        })),
                    }
                }
            }
            LinkFrame::FileChunk { transfer_id, data } => {
                let matches = active_rx_file
                    .as_ref()
                    .is_some_and(|(id, _, _)| *id == transfer_id);
                if !matches {
                    active_rx_file = None;
                    Some(LinkFrame::Ack(AckPayload {
                        acked_seq: seq,
                        transfer_id,
                        status: ACK_ERR_REJECTED,
                    }))
                } else if let Some((_, _, ref mut writer)) = active_rx_file {
                    if writer.write_chunk(&data).is_err() {
                        active_rx_file = None;
                        Some(LinkFrame::Ack(AckPayload {
                            acked_seq: seq,
                            transfer_id,
                            status: ACK_ERR_IO,
                        }))
                    } else if writer.is_complete() {
                        let (_, fname, w) = active_rx_file.take().unwrap_or_else(|| unreachable!());
                        match w.finalize() {
                            Ok(saved_path) => {
                                queue.push(WorkerEvent::LinkTransferCompleted {
                                    generation,
                                    filename: saved_path
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or(&fname)
                                        .to_string(),
                                    outbound: false,
                                    result: Ok(saved_path.to_string_lossy().to_string()),
                                });
                                notifier.notify_worker_event();
                                Some(LinkFrame::Ack(AckPayload {
                                    acked_seq: seq,
                                    transfer_id,
                                    status: ACK_TRANSFER_COMPLETE,
                                }))
                            }
                            Err(LinkError::AuthFailed) => {
                                queue.push(WorkerEvent::LinkTransferCompleted {
                                    generation,
                                    filename: fname,
                                    outbound: false,
                                    result: Err("SHA-256 mismatch".to_string()),
                                });
                                notifier.notify_worker_event();
                                Some(LinkFrame::Ack(AckPayload {
                                    acked_seq: seq,
                                    transfer_id,
                                    status: ACK_ERR_HASH_MISMATCH,
                                }))
                            }
                            Err(err) => {
                                queue.push(WorkerEvent::LinkTransferCompleted {
                                    generation,
                                    filename: fname,
                                    outbound: false,
                                    result: Err(err.to_string()),
                                });
                                notifier.notify_worker_event();
                                Some(LinkFrame::Ack(AckPayload {
                                    acked_seq: seq,
                                    transfer_id,
                                    status: ACK_ERR_IO,
                                }))
                            }
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            LinkFrame::Ping => Some(LinkFrame::Ack(AckPayload {
                acked_seq: seq,
                transfer_id: 0,
                status: ACK_OK,
            })),
            LinkFrame::Ack(ack) => {
                shared.wake_outbound_waiter(Some(ack));
                None
            }
            LinkFrame::Error { .. } => None,
        };

        if let Some(frame_out) = reply {
            if !send_frame_locked(shared, &frame_out) {
                break;
            }
        }
    }

    drop(active_rx_file);
    shared.wake_outbound_waiter(None);
    clear_active_handles(shared);
    queue.push(WorkerEvent::LinkPeerDisconnected { generation });
    notifier.notify_worker_event();
}

fn clear_active_handles(shared: &SharedState) {
    if let Ok(mut tx) = shared.active_tx.lock() {
        *tx = None;
    }
    if let Ok(mut peer) = shared.active_peer.lock() {
        if let Some(stream) = peer.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn server_teardown_wakes_blocking_accept_quickly() {
        let queue = WorkerEventQueue::default();
        let server = LinkServerHandle::start(
            0,
            Some(Psk256::from_bytes([0x11; 32])),
            None,
            queue,
            UiNotifier(0),
            1,
        )
        .unwrap();
        let port = server.bound_port();
        assert_ne!(port, 0);

        let started = Instant::now();
        server.shutdown_and_join();
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "teardown took {:?}",
            started.elapsed()
        );
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    }

    #[test]
    fn handshake_timeout_drops_slowloris_peer() {
        let queue = WorkerEventQueue::default();
        let server = start_test_server(Some(Psk256::from_bytes([0x22; 32])), None, queue, 1);
        let mut client = TcpStream::connect(("127.0.0.1", server.bound_port())).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();

        let started = Instant::now();
        let mut buf = [0u8; 1];
        let n = std::io::Read::read(&mut client, &mut buf).unwrap_or(0);
        let elapsed = started.elapsed();
        assert_eq!(n, 0, "slowloris peer must be closed");
        assert!(
            elapsed < Duration::from_millis(3200),
            "handshake timeout too slow: {elapsed:?}"
        );
        server.shutdown_and_join();
    }

    #[test]
    fn clip_pull_returns_staged_text_or_ack_ok_when_empty() {
        use crate::modules::link::protocol::*;

        let psk = Psk256::from_bytes([0x33; 32]);
        let queue = WorkerEventQueue::default();
        let server = start_test_server(Some(psk.clone()), None, queue.clone(), 7);

        let mut stream = TcpStream::connect(("127.0.0.1", server.bound_port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let c_nonce = [0xAA; 32];
        write_client_hello(&mut stream, &psk, c_nonce).unwrap();
        let keys = read_server_hello(&mut stream, &psk, c_nonce).unwrap();

        let mut tx = TxChannel::new(stream.try_clone().unwrap(), keys.key_c2s, DIR_C2S);
        let mut rx = RxChannel::new(stream, keys.key_s2c, DIR_S2C);

        let seq0 = tx.write_frame(&LinkFrame::ClipPull).unwrap();
        let (_, resp0) = rx.read_frame().unwrap();
        assert_eq!(
            resp0,
            LinkFrame::Ack(AckPayload {
                acked_seq: seq0,
                transfer_id: 0,
                status: ACK_OK,
            })
        );

        let seq1 = tx
            .write_frame(&LinkFrame::ClipText("from-android".to_string()))
            .unwrap();
        let (_, resp1) = rx.read_frame().unwrap();
        assert_eq!(
            resp1,
            LinkFrame::Ack(AckPayload {
                acked_seq: seq1,
                transfer_id: 0,
                status: ACK_OK,
            })
        );
        let events = queue.drain();
        assert!(events.iter().any(|ev| matches!(
            ev,
            WorkerEvent::LinkClipboardReceived { generation: 7, text } if text == "from-android"
        )));

        drop(tx);
        drop(rx);
        server.shutdown_and_join();

        let queue2 = WorkerEventQueue::default();
        let server2 = start_test_server(Some(psk.clone()), None, queue2, 8);
        assert!(!server2
            .push_or_stage_clipboard("staged-pc".to_string())
            .unwrap());
        let mut s2 = TcpStream::connect(("127.0.0.1", server2.bound_port())).unwrap();
        s2.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        write_client_hello(&mut s2, &psk, [0xBB; 32]).unwrap();
        let k2 = read_server_hello(&mut s2, &psk, [0xBB; 32]).unwrap();
        let mut tx2 = TxChannel::new(s2.try_clone().unwrap(), k2.key_c2s, DIR_C2S);
        let mut rx2 = RxChannel::new(s2, k2.key_s2c, DIR_S2C);
        tx2.write_frame(&LinkFrame::ClipPull).unwrap();
        let (_, resp2) = rx2.read_frame().unwrap();
        assert_eq!(resp2, LinkFrame::ClipText("staged-pc".to_string()));
        server2.shutdown_and_join();
    }

    #[test]
    fn streams_multi_chunk_file_round_trip_and_verifies_sha256() {
        use crate::modules::link::kdf::sha256;
        use crate::modules::link::protocol::*;

        let recv_dir = std::env::temp_dir().join("robi_link_srv_recv_ok");
        let _ = std::fs::remove_dir_all(&recv_dir);
        let psk = Psk256::from_bytes([0x51; 32]);
        let queue = WorkerEventQueue::default();
        let server =
            start_test_server_with_dir(Some(psk.clone()), queue.clone(), 11, recv_dir.clone());

        let mut stream = TcpStream::connect(("127.0.0.1", server.bound_port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let c_nonce = [0xCC; 32];
        write_client_hello(&mut stream, &psk, c_nonce).unwrap();
        let keys = read_server_hello(&mut stream, &psk, c_nonce).unwrap();
        let mut tx = TxChannel::new(stream.try_clone().unwrap(), keys.key_c2s, DIR_C2S);
        let mut rx = RxChannel::new(stream, keys.key_s2c, DIR_S2C);

        let payload: Vec<u8> = (0..(256 * 1024)).map(|i| (i % 251) as u8).collect();
        let mut sha_hex = String::with_capacity(64);
        for b in sha256(&payload) {
            let _ = write!(sha_hex, "{b:02x}");
        }
        tx.write_frame(&LinkFrame::FileMeta(FileMetaPayload {
            transfer_id: 77,
            filename: "payload.bin".to_string(),
            size_bytes: payload.len() as u64,
            sha256_hex: sha_hex,
        }))
        .unwrap();
        let (_, r_ready) = rx.read_frame().unwrap();
        assert!(matches!(
            r_ready,
            LinkFrame::Ack(AckPayload {
                transfer_id: 77,
                status: ACK_ACCEPTED_READY,
                ..
            })
        ));

        for chunk in payload.chunks(FILE_CHUNK_DATA_CAP) {
            tx.write_frame(&LinkFrame::FileChunk {
                transfer_id: 77,
                data: chunk.to_vec(),
            })
            .unwrap();
        }
        let (_, r_done) = rx.read_frame().unwrap();
        assert!(matches!(
            r_done,
            LinkFrame::Ack(AckPayload {
                transfer_id: 77,
                status: ACK_TRANSFER_COMPLETE,
                ..
            })
        ));
        assert_eq!(
            std::fs::read(recv_dir.join("payload.bin")).unwrap(),
            payload
        );

        drop(tx);
        drop(rx);
        server.shutdown_and_join();
        let _ = std::fs::remove_dir_all(&recv_dir);
    }

    #[test]
    fn abort_mid_transfer_leaves_zero_part_files() {
        use crate::modules::link::protocol::*;

        let recv_dir = std::env::temp_dir().join("robi_link_srv_recv_abort");
        let _ = std::fs::remove_dir_all(&recv_dir);
        let psk = Psk256::from_bytes([0x61; 32]);
        let queue = WorkerEventQueue::default();
        let server = start_test_server_with_dir(Some(psk.clone()), queue, 12, recv_dir.clone());

        let mut stream = TcpStream::connect(("127.0.0.1", server.bound_port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let c_nonce = [0xDD; 32];
        write_client_hello(&mut stream, &psk, c_nonce).unwrap();
        let keys = read_server_hello(&mut stream, &psk, c_nonce).unwrap();
        let mut tx = TxChannel::new(stream.try_clone().unwrap(), keys.key_c2s, DIR_C2S);
        let mut rx = RxChannel::new(stream, keys.key_s2c, DIR_S2C);

        tx.write_frame(&LinkFrame::FileMeta(FileMetaPayload {
            transfer_id: 88,
            filename: "partial.bin".to_string(),
            size_bytes: (4 * 65_536) as u64,
            sha256_hex: "0".repeat(64),
        }))
        .unwrap();
        let _ = rx.read_frame().unwrap();
        tx.write_frame(&LinkFrame::FileChunk {
            transfer_id: 88,
            data: vec![0xAB; 65_536],
        })
        .unwrap();
        drop(tx);
        drop(rx);

        server.shutdown_and_join();
        let leftover = std::fs::read_dir(&recv_dir)
            .map(|it| it.count())
            .unwrap_or(0);
        assert_eq!(leftover, 0, "expected zero .part files after abort");
        let _ = std::fs::remove_dir_all(&recv_dir);
    }

    #[test]
    fn outbound_send_file_streams_64kb_chunks_to_live_peer() {
        use crate::modules::link::kdf::sha256;
        use crate::modules::link::protocol::*;

        let src_dir = std::env::temp_dir().join("robi_link_srv_send_out");
        let _ = std::fs::remove_dir_all(&src_dir);
        std::fs::create_dir_all(&src_dir).unwrap();
        let src_path = src_dir.join("out.bin");
        let payload: Vec<u8> = (0..(150 * 1024)).map(|i| (i % 199) as u8).collect();
        std::fs::write(&src_path, &payload).unwrap();
        let mut expected_hex = String::with_capacity(64);
        for b in sha256(&payload) {
            let _ = write!(expected_hex, "{b:02x}");
        }

        let psk = Psk256::from_bytes([0x71; 32]);
        let queue = WorkerEventQueue::default();
        let server = start_test_server_with_dir(Some(psk.clone()), queue, 13, src_dir.join("rx"));

        let mut stream = TcpStream::connect(("127.0.0.1", server.bound_port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let c_nonce = [0xEE; 32];
        write_client_hello(&mut stream, &psk, c_nonce).unwrap();
        let keys = read_server_hello(&mut stream, &psk, c_nonce).unwrap();
        let mut tx = TxChannel::new(stream.try_clone().unwrap(), keys.key_c2s, DIR_C2S);
        let mut rx = RxChannel::new(stream, keys.key_s2c, DIR_S2C);

        std::thread::sleep(Duration::from_millis(40));
        server.send_file(src_path).unwrap();

        let (meta_seq, meta_frame) = rx.read_frame().unwrap();
        let LinkFrame::FileMeta(meta) = meta_frame else {
            panic!("expected FileMeta");
        };
        assert_eq!(meta.filename, "out.bin");
        assert_eq!(meta.size_bytes, payload.len() as u64);
        assert_eq!(meta.sha256_hex, expected_hex);

        tx.write_frame(&LinkFrame::Ack(AckPayload {
            acked_seq: meta_seq,
            transfer_id: meta.transfer_id,
            status: ACK_ACCEPTED_READY,
        }))
        .unwrap();

        let mut received = Vec::with_capacity(payload.len());
        while received.len() < payload.len() {
            let (_, f) = rx.read_frame().unwrap();
            let LinkFrame::FileChunk { transfer_id, data } = f else {
                panic!("expected FileChunk");
            };
            assert_eq!(transfer_id, meta.transfer_id);
            assert!(data.len() <= FILE_CHUNK_DATA_CAP);
            received.extend_from_slice(&data);
        }
        assert_eq!(received, payload);
        tx.write_frame(&LinkFrame::Ack(AckPayload {
            acked_seq: meta_seq,
            transfer_id: meta.transfer_id,
            status: ACK_TRANSFER_COMPLETE,
        }))
        .unwrap();

        drop(tx);
        drop(rx);
        server.shutdown_and_join();
        let _ = std::fs::remove_dir_all(&src_dir);
    }

    fn start_test_server(
        saved_psk: Option<Psk256>,
        pairing_psk: Option<Psk256>,
        queue: WorkerEventQueue,
        generation: u64,
    ) -> LinkServerHandle {
        LinkServerHandle::start_inner(
            0,
            saved_psk,
            pairing_psk,
            queue,
            UiNotifier(0),
            generation,
            true,
            None,
        )
        .unwrap()
    }

    fn start_test_server_with_dir(
        saved_psk: Option<Psk256>,
        queue: WorkerEventQueue,
        generation: u64,
        recv_dir: PathBuf,
    ) -> LinkServerHandle {
        LinkServerHandle::start_inner(
            0,
            saved_psk,
            None,
            queue,
            UiNotifier(0),
            generation,
            true,
            Some(recv_dir),
        )
        .unwrap()
    }
}
