# Spesifikasi Teknis & Rencana Implementasi: Robi Link

Robi Link adalah fitur pendamping LAN opsional antara `robi.exe` di Windows 10/11 x64 dan APK Android native Kotlin. Modul ini menyediakan dua fungsi inti: sinkronisasi clipboard dua arah dan transfer file TCP *chunked* 64 KB langsung ke disk. Seluruh lalu lintas berjalan 100% di jaringan lokal (Rp 0 / `$0`, tanpa cloud, tanpa relay), mati secara default saat startup, dan menjaga idle CPU Windows tetap `0.0%`.

Spesifikasi terkait: [PRD.md](./PRD.md), [ARCHITECTURE.md](./ARCHITECTURE.md), [WINDOWS_API_SPEC.md](./WINDOWS_API_SPEC.md), dan [AGENTS.md](../AGENTS.md).

---

## 1. Wire Protocol Framing & Desain Kriptografi (`sharp-edges`)

Prinsip *pit of success*: penggunaan aman adalah satu-satunya jalur di API. Tidak ada field pemilihan algoritma, tidak ada mode plaintext, dan setiap input jaringan divalidasi sebelum alokasi memori atau akses disk.

### 1.1 Transport & Pembatasan Jaringan
- **Peran:** Windows (`robi.exe`) bertindak sebagai TCP server (`std::net::TcpListener`, default port `52841`, rentang valid `1024..=65535`). Android APK bertindak sebagai TCP client.
- **Filter LAN RFC 1918:** Windows menolak koneksi masuk di `accept()` jika IP peer berada di luar `10.0.0.0/8`, `172.16.0.0/12`, atau `192.168.0.0/16` (loopback `127.0.0.1` hanya diizinkan secara internal untuk mekanisme wake-up teardown). Android memvalidasi IP target terhadap rentang yang sama sebelum memanggil `Socket.connect()`.
- **Timeout & Socket Option:** Koneksi peer baru memakai `handshake_timeout = 2s` sebelum `HELLO_CLIENT` terautentikasi (mitigasi slowloris LAN). Setelah handshake berhasil, timeout dinaikkan ke `read_timeout = 10s` dan `write_timeout = 10s` dengan `TCP_NODELAY = true`. Windows hanya melayani 1 peer aktif pada satu waktu.

### 1.2 Cipher Tunggal & Handshake Saling Autentikasi (Anti-Replay)
- **Cipher tetap:** `ChaCha20-Poly1305` (RFC 8439: kunci 256-bit, nonce 96-bit, tag Poly1305 128-bit). Tidak ada field `alg`, tidak ada fallback cipher lemah, dan byte versi protokol wajib `0x01` (nilai lain langsung menutup socket).
- **Handshake 2-pesan (tahan replay & bebas ketergantungan clock skew):**
  - `HELLO_CLIENT` (70 byte, Android -> Windows):
    `magic[4] = "RBL1"` | `ver[1] = 0x01` | `flags[1] = 0x00` | `client_nonce[32]` (`SecureRandom`) | `client_mac[32]`
    dengan `client_mac = HMAC-SHA256(psk, "RobiLink.v1.ClientHello" || magic || ver || flags || client_nonce)`.
  - Windows memverifikasi `client_mac` secara *constant-time*. Jika gagal, Windows langsung menutup socket tanpa mengirim balasan error.
  - `HELLO_SERVER` (70 byte, Windows -> Android):
    `magic[4] = "RBL1"` | `ver[1] = 0x01` | `flags[1] = 0x00` | `server_nonce[32]` (`BCryptGenRandom`) | `server_mac[32]`
    dengan `server_mac = HMAC-SHA256(psk, "RobiLink.v1.ServerHello" || client_nonce || server_nonce)`.
  - Android memverifikasi `server_mac` secara *constant-time*. Jika gagal, Android langsung menutup socket.

### 1.3 Derivasi Kunci Sesi Terarah (HKDF-SHA256)
Implementasi HKDF-SHA256 di Windows ditulis sebagai modul pure Rust kecil (~90 baris di `src/modules/link/kdf.rs`) tanpa menambah crate kripto baru. Android menggunakan JCA bawaan `javax.crypto.Mac("HmacSHA256")`.

```text
prk     = HKDF-Extract(salt = client_nonce || server_nonce, ikm = psk)
key_c2s = HKDF-Expand(prk, info = "RobiLink.v1.c2s", len = 32)   # Android -> Windows
key_s2c = HKDF-Expand(prk, info = "RobiLink.v1.s2c", len = 32)   # Windows -> Android
```

### 1.4 Konstruksi Nonce & Mitigasi Nonce Reuse
- **Format nonce 12 byte:** `direction_tag[4] || seq.to_be_bytes()[8]`.
  - `direction_tag` bernilai `b"C2S\0"` untuk `key_c2s` dan `b"S2C\0"` untuk `key_s2c`.
  - `seq: u64` dimulai dari `0` pada setiap koneksi TCP baru.
- **Tiga lapis perlindungan nonce:**
  1. Kunci terarah terpisah (`key_c2s` vs `key_s2c`) mencegah pantulan frame dan tabrakan keystream lintas arah.
  2. Dua nonce 256-bit segar per handshake menghasilkan kunci sesi berbeda pada setiap koneksi ulang maupun setelah perangkat restart.
  3. `TxChannel` menaikkan `seq` memakai `checked_add(1)` dan menerapkan batas keras `MAX_SESSION_FRAMES = 1u64 << 32`. Setelah mencapai batas tersebut, `TxChannel` mengembalikan `LinkError::RekeyRequired` dan menutup koneksi sebelum `seq` berputar.
- **Tipe semantik Rust (`sharp-edges`):** `Psk256`, `SessionKey`, `TxChannel`, dan `RxChannel` membungkus byte kunci sebagai tipe berbeda, menghapus memori dengan `volatile_zeroize` saat `Drop`, dan tidak pernah mengekspos fungsi `encrypt(raw_key, raw_nonce, data)` ke pemanggil di luar modul protokol.

### 1.5 Format Frame Length-Prefixed Terenkripsi
Setiap frame diawali header tetap 16 byte (tidak terenkripsi, tetapi diautentikasi verbatim sebagai **AAD** pada `ChaCha20-Poly1305`):

```text
+---------------+---------+------------+------------------+-------------------+--------------------+-------------+
| magic (2 B)   | ver (1) | type (1 B) | seq (8 B, BE)    | payload_len (4 B) | ciphertext (N B)   | tag (16 B)  |
| 0x52, 0x4C    | 0x01    | frame_type | monotonic u64    | big-endian u32    | encrypted payload  | Poly1305    |
+---------------+---------+------------+------------------+-------------------+--------------------+-------------+
```

Header `[0..16]` wajib cocok dengan aturan berikut **sebelum** alokasi buffer ciphertext (mencegah OOM DoS):

| Kode | Nama | Arah | Batas `payload_len` | Struktur Plaintext Payload |
| --- | --- | --- | --- | --- |
| `0x01` | `CLIP_TEXT` | Dua arah | `1..=65_536` | Teks UTF-8 mentah (maks 64 KiB) |
| `0x02` | `FILE_META` | Dua arah | `1..=4_096` | JSON UTF-8: `{"transfer_id":u64,"filename":str,"size_bytes":u64,"sha256_hex":str}`; `size_bytes` wajib `1..=4_294_967_296` (4 GiB) |
| `0x03` | `FILE_CHUNK` | Dua arah | `9..=65_544` | `transfer_id: u64` (BE) + `1..=65_536` byte data mentah (64 KB streaming) |
| `0x04` | `ACK` | Dua arah | tepat `18` | `acked_seq: u64` (BE) + `transfer_id: u64` (BE) + `status: u8` + `reserved: u8 = 0` |
| `0x05` | `CLIP_PULL` | Android -> Windows | tepat `0` | Kosong; khusus clipboard (balas `CLIP_TEXT` jika ter-stage di RAM, atau `ACK(OK)` jika kosong) |
| `0x06` | `PING` | Dua arah | tepat `0` | Kosong; uji koneksi manual saja (tanpa timer periodik) |
| `0x07` | `ERROR` | Dua arah | `2..=258` | `code: u16` (BE) + pesan UTF-8 (maks 256 byte) |

Kode `status` pada frame `ACK`:
- `0x00` `OK`
- `0x01` `ACCEPTED_READY` (penerima siap menerima stream `FILE_CHUNK`)
- `0x02` `TRANSFER_COMPLETE` (ukuran total & SHA-256 cocok, file sudah final di disk)
- `0x10` `ERR_REJECTED`
- `0x11` `ERR_TOO_LARGE`
- `0x12` `ERR_HASH_MISMATCH`
- `0x13` `ERR_IO`
- `0x14` `ERR_BUSY`

**Mitigasi replay & tampering:** `RxChannel` menolak frame jika `seq != expected_rx_seq` atau tag Poly1305 gagal diverifikasi. Koneksi langsung ditutup tanpa memproses payload.

### 1.6 Mitigasi Path Traversal & Integritas File Masuk
Windows memvalidasi `FILE_META.filename` melalui fungsi murni `sanitize_incoming_filename(raw: &str) -> Result<String, LinkError>` dan menolak nama file yang:
- Kosong atau lebih dari `128` byte UTF-8.
- Mengandung `\0`, karakter kontrol ASCII (`0x00..=0x1F`, `0x7F`), atau karakter override BiDi Unicode (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E`, `U+200F`).
- Mengandung `/`, `\`, `:`, `..`, `*`, `?`, `"`, `<`, `>`, atau `|`.
- Berakhir dengan `.` atau spasi.
- Memiliki stem yang cocok (case-insensitive) dengan nama perangkat reserved Windows: `CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9`, `LPT1`..`LPT9`.

**Aturan penulisan disk Windows (nol buffering penuh di RAM):**
1. Pastikan folder tujuan `<Downloads>\RobiLink\` bukan symlink/reparse point sebelum membuka file sementara.
2. Buka file sementara `<Downloads>\RobiLink\.tmp-<random_hex_16>.part` memakai `OpenOptions::new().write(true).create_new(true)` agar tidak menimpa target symlink.
3. Tulis setiap payload `FILE_CHUNK` (maks 64 KB) langsung ke disk dan perbarui state SHA-256 secara inkremental.
4. Setelah selesai, verifikasi `bytes_written == size_bytes` dan digest SHA-256 cocok secara *constant-time* dengan `FILE_META.sha256_hex`.
5. Tutup file sementara, pilih nama akhir bebas tabrakan (`name.ext`, `name (1).ext`, ..., `name (999).ext`), lalu pindahkan file secara atomik. Jika ada file lama di nama tujuan, jangan ditimpa.
6. Pada error, timeout, hash mismatch, atau teardown di tengah transfer, segera hapus file `.part`.

**Aturan penulisan disk Android:**
Gunakan `MediaStore.Downloads` dengan `RELATIVE_PATH = "Download/RobiLink"` dan `IS_PENDING = 1` selama streaming. Ubah `IS_PENDING = 0` hanya setelah ukuran dan SHA-256 cocok; hapus entry `MediaStore` jika transfer gagal atau dibatalkan.

---

## 2. Alur QR Pairing & Manajemen Kunci (DPAPI + Android Keystore)

### 2.1 Skema URI Pairing
```text
robilink://v1?ip=<ipv4>&port=<u16>&psk=<base64url_nopad_32B>&fp=<sha256_8hex>&name=<urlencoded_pc_name>
```
- `ip`: alamat IPv4 LAN privat (RFC 1918).
- `port`: port listener TCP (`1024..=65535`, default `52841`).
- `psk`: kunci 256-bit (32 byte) dalam format Base64URL tanpa padding (43 karakter).
- `fp`: 8 karakter hex pertama dari `SHA-256(psk)` untuk verifikasi visual manusia.
- `name`: nama PC ter-encode URL (maks 32 karakter).

### 2.2 Penemuan IP LAN di Windows (Zero Extra FFI)
1. Jika pengguna mengisi `link.bind_ip_override` yang valid (RFC 1918) di `config.json`, gunakan nilai tersebut (berguna untuk mesin multi-NIC atau VPN).
2. Jika kosong, buka `UdpSocket::bind("0.0.0.0:0")`, panggil `connect("192.0.2.1:80")` (hanya membaca tabel routing OS, 0 paket keluar), lalu baca `local_addr().ip()`.
3. Validasi hasilnya terhadap rentang RFC 1918. Jika gagal, tampilkan pesan agar pengguna memilih IP LAN manual.

### 2.3 Jendela Pairing Efemeral 120 Detik
1. Pengguna memilih menu Tray **Pair Phone** (`IDM_LINK_PAIR`).
2. Windows membangkitkan `Psk256` 32 byte memakai `BCryptGenRandom` (dari fitur `Win32_Security_Cryptography` yang sudah ada di `Cargo.toml`) dan mengaktifkan timer one-shot `IDT_LINK_PAIR_TIMEOUT` (`120_000 ms`).
3. UI merender QR code langsung via Direct2D (`ID2D1DeviceContext::FillRectangle` di atas quiet zone putih solid) dalam kartu modal ringkas di bawah island.
4. `Psk256` hanya hidup di RAM selama jendela 120 detik. Tidak ada kunci sementara yang ditulis ke disk sebelum pairing terkonfirmasi.
5. Android memindai QR, memvalidasi IP privat + panjang PSK 32 byte, lalu melakukan handshake langsung (`HELLO_CLIENT` -> `HELLO_SERVER` -> `ACK` atas `PING`).
6. Saat handshake berhasil:
   - Windows mengenkripsi `Psk256` dengan entropy khusus `b"Robi.LinkPsk.v1"` (terpisah dari `b"Robi.GeminiKey.v1"` milik Gemini) via `CryptProtectData(..., CRYPTPROTECT_UI_FORBIDDEN, ...)`, lalu menyimpannya sebagai Base64 di `config.json` (`link.encrypted_psk_b64`).
   - Windows menghentikan `IDT_LINK_PAIR_TIMEOUT`, menghapus buffer RAM pending dengan `volatile_zeroize`, dan mengirim `WorkerEvent::LinkPaired`.
7. Jika timer 120 detik habis, pengguna membatalkan, atau Robi masuk `Disabled`: hapus pending `Psk256` dari RAM dengan `volatile_zeroize` tanpa menulis apa pun ke disk.

### 2.4 Penyimpanan Kunci di Android Keystore
- Android membuat master key simetris `AES/GCM/NoPadding` 256-bit yang non-exportable dengan alias `robi_link_master_v1` di `AndroidKeyStore` (utamakan StrongBox jika perangkat mendukung, fallback ke TEE).
- PSK 32 byte dibungkus menjadi `iv[12] || ciphertext[32] || tag[16]` dan disimpan di `context.noBackupFilesDir/link_cred.bin`.
- `AndroidManifest.xml` menetapkan `android:allowBackup="false"` dan `res/xml/data_extraction_rules.xml` mengecualikan seluruh direktori kredensial dari backup cloud maupun transfer ADB.

### 2.5 Unpair, Re-pair & Firewall
- Aksi **Unpair** di Windows menghapus `link.encrypted_psk_b64`, menonaktifkan listener, dan mereset status UI. Di Android, **Unpair** menghapus `link_cred.bin` dan entry `robi_link_master_v1` dari Keystore.
- Pairing ulang selalu menimpa kunci lama dengan `Psk256` baru.
- `robi.exe` tidak meminta elevasi Admin/UAC. Windows Defender Firewall menampilkan satu prompt izin jaringan Private saat pengguna pertama kali mengaktifkan Robi Link.

---

## 3. Siklus Hidup Thread Windows, Win32 Clipboard API & Jaminan Teardown

### 3.1 Invarian Zero-Idle & Mati secara Default
- Nilai default `config.link.enabled` adalah `false`. Saat startup normal maupun `--sleep`, Robi membuka `0` socket dan menjalankan `0` thread Robi Link (`0.0%` CPU).
- Saat pengguna mengaktifkan Robi Link (dan mode aplikasi bukan `Disabled`), Robi men-spawn tepat **1 thread terisolasi** bernama `robi-link` yang menjalankan loop `TcpListener::accept()` secara *blocking* (`set_nonblocking(false)`).
- Tidak ada `PeekMessageW`, tidak ada non-blocking poll loop, dan tidak ada timer keepalive periodik.
- **Mekanisme PC -> HP:**
  - Jika sesi Live Link sedang aktif, pengirim mengambil handle `Arc<Mutex<Option<TxChannel>>>` (membungkus clone `TcpStream` dan `TxCipher` agar urutan wire dan `tx_seq` selalu terurut) di thread one-shot yang langsung keluar setelah kirim selesai.
  - Jika tidak ada koneksi Live Link aktif, teks clipboard di-stage di RAM (`staged_pc_clipboard`, maks 64 KB, tidak pernah ditulis ke disk) untuk diambil satu ketukan lewat `CLIP_PULL` (`CLIP_TEXT` jika ada, `ACK(OK)` jika kosong). Pengiriman file PC -> HP hanya berjalan melalui sesi Live Link aktif.

### 3.2 Kontrak IPC (`WorkerEvent` + `PostMessageW`)
Thread `robi-link` tidak pernah menyentuh state UI secara langsung. Semua peristiwa masuk ke `WorkerEventQueue` lalu memanggil `UiNotifier::notify_worker_event()` (`PostMessageW(hwnd, WM_APP_WORKER_EVENT, 0, 0)`). UI thread membuang event dengan `generation` lama.

Varian `WorkerEvent` baru di `src/modules/mod.rs`:
- `LinkPaired { generation: u64, peer_name: String, fingerprint: String }`
- `LinkPeerConnected { generation: u64, peer_ip: String }`
- `LinkPeerDisconnected { generation: u64, reason: String }`
- `LinkClipboardReceived { generation: u64, text: String }`
- `LinkTransferProgress { generation: u64, transfer_id: u64, filename: String, sent_bytes: u64, total_bytes: u64, outbound: bool }`
- `LinkTransferCompleted { generation: u64, transfer_id: u64, filename: String, outbound: bool, result: Result<String, String> }`
- `LinkError { generation: u64, message: String }`

### 3.3 Win32 Clipboard API & Guard RAII (`src/win32/clipboard.rs`, `src/win32/guards.rs`)
- **HP -> PC:** gunakan ulang `copy_text_to_clipboard(hwnd, text)` yang sudah ada di `src/win32/window.rs`, lalu simpan nilai `GetClipboardSequenceNumber()` ke `last_written_clip_seq: u32` agar teks yang baru ditulis tidak memicu echo balik ke HP.
- **PC -> HP:** tambahkan `read_text_from_clipboard(hwnd)` menggunakan `OpenClipboard` -> `GetClipboardData(CF_UNICODETEXT)` -> `GlobalLock` -> decode UTF-16 (tolak jika hasil UTF-8 melebihi `65_536` byte) -> `GlobalUnlock` -> `CloseClipboard`.
- **Guard RAII baru di `src/win32/guards.rs`:**
  - `ClipboardGuard`: memanggil `CloseClipboard()` saat `Drop`.
  - `GlobalLockGuard`: memanggil `GlobalUnlock(hmem)` saat `Drop`.
  - `ClipboardListenerGuard`: memanggil `RemoveClipboardFormatListener(hwnd)` saat `Drop`.
- **Proteksi Password Manager (`sharp-edges`):** Fitur auto-push saat `WM_CLIPBOARDUPDATE` bersifat opt-in (`config.link.auto_push_clipboard = false` default). `AddClipboardFormatListener(hwnd)` hanya dipasang ketika `link.enabled && link.auto_push_clipboard && mode != Disabled`. Sebelum membaca teks, periksa `IsClipboardFormatAvailable` terhadap format terdaftar `ExcludeClipboardContentFromMonitorProcessing` dan `Clipboard Viewer Ignore`; jika salah satu ada, lewati push tanpa error.

### 3.4 Jaminan Teardown Deterministik
Dieksekusi saat masuk `AppMode::Disabled`, `link.enabled` diubah ke `false`, `WM_POWERBROADCAST(PBT_APMSUSPEND)`, atau `WM_DESTROY`:
1. Set `shutdown: Arc<AtomicBool>` menjadi `true` dan naikkan `link_generation`.
2. Panggil `shutdown(Shutdown::Both)` pada handle `TcpStream` peer aktif untuk membuka blokir `read`/`write` seketika dan memicu penghapusan file `.part`.
3. Lakukan *loopback self-connect* ke `127.0.0.1:<bound_port>` (connect timeout 200 ms) agar panggilan *blocking* `TcpListener::accept()` langsung bangkit dalam `< 1 ms` tanpa polling.
4. Panggil `join()` pada handle thread `robi-link`.
5. Lepaskan `ClipboardListenerGuard` (`RemoveClipboardFormatListener`), matikan `IDT_LINK_PAIR_TIMEOUT`, hapus `pending_psk` dan `staged_pc_clipboard` dari RAM dengan `volatile_zeroize`.

Hasil akhir setelah teardown: `0` thread Robi Link, `0` socket terbuka, `0` clipboard listener terdaftar, `0.0%` idle CPU.

### 3.5 Fitur Crate `windows`
Tidak ada tambahan feature flag baru pada `windows = "0.101"`. Seluruh API Win32 yang dibutuhkan (`Win32_System_DataExchange`, `Win32_Security_Cryptography`, `Win32_UI_Shell`, `Win32_System_Com`, `Win32_Storage_FileSystem`) sudah aktif di `Cargo.toml`. Dialog pilih file PC -> HP menggunakan `IFileOpenDialog` dari `Win32_UI_Shell`.

---

## 4. Arsitektur Komponen Android Native Kotlin (`android/`)

### 4.1 Stack & Anggaran Ukuran APK (`< 3 MB`)
- Pure native Kotlin (`minSdk = 29`, `targetSdk = 35`), Android SDK Views dan layout XML. `minSdk = 29` menjamin dukungan penuh `MediaStore.Downloads` + `IS_PENDING` tanpa fallback legacy storage.
- Dilarang memakai Compose, Material3 penuh, Flutter, React Native, Rust UI, OkHttp, Retrofit, atau model ML Kit bundled.
- Kriptografi memakai JCA bawaan: `Cipher.getInstance("ChaCha20-Poly1305")` (tersedia sejak API 28) dan `Mac.getInstance("HmacSHA256")`.
- Pemindaian QR memakai `Camera2` (membaca Y-plane grayscale langsung) + `com.google.zxing:core` + input tempel URI manual sebagai cadangan.
- Build release mengaktifkan `isMinifyEnabled = true`, `isShrinkResources = true`, dan `proguard-rules.pro`. Target ukuran APK `< 3 MB` (perkiraan `1.0` hingga `1.5 MB`).

### 4.2 Kepatuhan Clipboard Android 10+ & Ketahanan Battery Killer HyperOS/MIUI
Android 10+ melarang aplikasi tanpa fokus jendela membaca clipboard di background. HyperOS/MIUI juga agresif menghentikan service background tanpa notifikasi foreground. Desain ini menghindari daemon background persisten:
- **Mode Default (On-Demand, `0%` baterai idle):** Tidak ada service berjalan di belakang layar. Semua aksi berjalan singkat lalu proses boleh ditutup OS tanpa kehilangan state.
- **`QuickClipTileService` (`android.service.quicksettings.TileService`):**
  - Tile **"Push Clip to PC"**: memanggil `startActivityAndCollapse(PendingIntent)` menuju `ClipboardBridgeActivity` transparan (`Theme.Translucent.NoTitleBar`). Saat `onWindowFocusChanged(true)`, aktivitas ini secara sah membaca `ClipboardManager.primaryClip`, mengirim `CLIP_TEXT` melalui koneksi singkat `LinkClient`, menampilkan toast status, lalu memanggil `finish()`.
  - Tile **"Pull PC Clip"** (atau aksi sekunder): membuka socket on-demand, mengirim `CLIP_PULL`, menerima `CLIP_TEXT`, menulis `ClipboardManager.setPrimaryClip()`, menampilkan toast, dan menutup socket.
- **`ShareReceiveActivity` (`ACTION_SEND` & `ACTION_SEND_MULTIPLE`):**
  - Jika MIME type `text/plain`, kirim teks sebagai `CLIP_TEXT` lewat worker singkat lalu `finish()`.
  - Jika berupa URI file biner (`*/*`), kirim daftar URI ke `TransferForegroundService` agar OS tidak membunuh proses di tengah pengiriman file besar.
- **`TransferForegroundService` (`FOREGROUND_SERVICE_TYPE_DATA_SYNC`):**
  - Menangani streaming file dua arah memakai satu buffer tetap `ByteArray(65_544)` (tanpa alokasi array sebesar ukuran file).
  - HP -> PC: baca `ContentResolver.openInputStream(uri)` dalam potongan 64 KB, hitung SHA-256 pada pass pertama (atau stream dari file temp privat jika stream tidak *seekable*), kirim `FILE_META`, tunggu `ACK(ACCEPTED_READY)`, lalu kirim `FILE_CHUNK` sampai `ACK(TRANSFER_COMPLETE)`.
  - PC -> HP: tulis chunk langsung ke `MediaStore.Downloads` (`IS_PENDING = 1` -> `0`).
  - Menyediakan notifikasi progres hidup dan tombol **Cancel** agar pengguna selalu memiliki kendali dan patuh syarat Android 14+.
  - Mendukung mode **Live Link** opsional (mati secara default) yang diaktifkan manual dari aplikasi agar push PC -> HP masuk seketika selama sesi kerja di meja. Berhenti bersih saat pengguna menekan **Disconnect** di notifikasi.
- **Panduan Khusus HyperOS/MIUI:** Hanya saat `Build.MANUFACTURER` cocok dengan `Xiaomi`/`Redmi`/`POCO` dan pengguna mengaktifkan mode Live Link, `MainActivity` menampilkan satu banner ringkas berisi tombol ke pengaturan baterai aplikasi (`ACTION_APPLICATION_DETAILS_SETTINGS`). Tidak membutuhkan izin Accessibility maupun Autostart paksa.

### 4.3 Lapisan Jaringan & Kriptografi Android
- `LinkCrypto.kt`: implementasi HMAC-SHA256, HKDF-SHA256, `ChaCha20-Poly1305` (AAD 16 byte header, nonce `dir[4] || seq[8]`), dan fungsi perbandingan *constant-time* `MessageDigest.isEqual`.
- `KeystoreVault.kt`: manajemen alias `robi_link_master_v1` di `AndroidKeyStore`, pembungkusan/pembukaan `link_cred.bin` di `noBackupFilesDir`, dan pembersihan array byte sensitif (`Arrays.fill(..., 0)`).
- `LinkProtocol.kt`: codec header 16 byte, handshake `RBL1`, validasi `payload_len` sebelum alokasi `ByteArray`, batas `MAX_SESSION_FRAMES`.
- **Client Jaringan:** `LinkClient.kt`: validasi RFC 1918 sebelum `Socket.connect(addr, 5_000)`, `soTimeout = 10_000` (setelah handshake; server menerapkan `handshake_timeout = 2_000` sebelum autentikasi), `tcpNoDelay = true`, pembatalan bersih via `AtomicBoolean` + `socket.close()`.

---

## 5. Rencana Implementasi Multi-Berkas (Phase 1 & Phase 2)

> **Catatan eksekusi:** Jangan mengedit kode sumber apa pun (`src/`, `Cargo.toml`, `android/`, atau dokumen lain) sebelum pengguna menyetujui spesifikasi ini, menyetujui keputusan *Ask First*, dan memilih metode eksekusi (**Subagent-driven** atau **Native**).

**Goal:** Membangun fitur pendamping LAN opsional Robi Link antara `robi.exe` (Windows) dan APK Android native Kotlin dengan pairing QR terenkripsi `ChaCha20-Poly1305`, sinkronisasi clipboard dua arah, dan streaming file 64 KB langsung ke disk.

**Architecture:** Windows menjalankan 1 thread `std::thread` terisolasi (`TcpListener::accept()` blocking) yang berkomunikasi ke UI lewat `WorkerEvent` + `PostMessageW(WM_APP_WORKER_EVENT)`. Android memakai `QuickClipTileService` + `ClipboardBridgeActivity` transparan (patuh Android 10+) dan `TransferForegroundService` (`DATA_SYNC`) tanpa daemon background default.

**Tech Stack:** Rust (`windows = "0.101"`, `serde`, `serde_json`, `chacha20poly1305`, `qrcodegen`), Kotlin native (`minSdk = 29`, `targetSdk = 35`, Android SDK Views, JCA `ChaCha20-Poly1305`, `zxing:core`).

**Spec:** `docs/LINK_SPEC.md` (dokumen ini).

### Global Constraints
- Anggaran `$0` / Rp 0: 100% LAN lokal, tanpa cloud, tanpa relay, distribusi via GitHub Releases.
- Ukuran release `robi.exe` wajib `< 5,242,880` bytes (5 MB); ukuran release APK wajib `< 3,145,728` bytes (3 MB).
- `0.0%` idle CPU Windows; `config.link.enabled` default `false`; dilarang menambah `tokio`, `reqwest`, `openssl`, `rustls`, atau WebView.
- Batas frame: `CLIP_TEXT` maks `65_536` B, `FILE_CHUNK` maks `65_536` B, `FILE_META` maks `4_096` B, `size_bytes` maks `4_294_967_296` B (4 GiB).
- Pairing window `120_000 ms`, `handshake_timeout = 2_000 ms` sebelum `HELLO_CLIENT` valid, socket read/write timeout `10_000 ms` pasca-handshake, connect timeout `5_000 ms`, filter IP privat RFC 1918.
- Semua komunikasi kripto memakai `ChaCha20-Poly1305` dengan HKDF-SHA256 per koneksi; semua rahasia di Windows DPAPI (`b"Robi.LinkPsk.v1"`) dan Android Keystore (`robi_link_master_v1`).

### Keputusan Ask First (Wajib Dikonfirmasi Sebelum Eksekusi)
1. **Dependency Rust baru:** Menambah `chacha20poly1305 = { version = "0.10", default-features = false, features = ["alloc"] }` (diwajibkan prompt) dan `qrcodegen = "1.8"` (encoder QR tanpa dependency, sekitar ~8 KB). Alternatif untuk QR: menulis encoder QR Version 5-6 mandiri di `src/modules/link/` tanpa crate tambahan.
2. **Skema `config.json`:** Menambah field opsional `link: LinkConfig` (`#[serde(default)]`, `enabled: false`, backward-compatible dengan `config.json` lama).
3. **Cakupan modul:** Menambah modul pendamping opsional Robi Link melalui menu Tray dan kartu modal QR ringkas (tidak menambah tab ke-7 pada island).

### Review Focus (5 Failure Mode Kritis)
1. **Koneksi Wi-Fi terputus setengah jalan (half-open TCP) saat transfer file:** timeout `10s` dan teardown `Shutdown::Both` wajib memutus socket, menghapus `.part` (Windows) atau row `IS_PENDING=1` (Android), dan mengirim `LinkTransferCompleted(Err)` tanpa hang. (Di-pin pada Task 7 & Task 9.)
2. **Echo loop clipboard atau kebocoran password manager:** teks hasil tulis HP -> PC tidak boleh dipantulkan ulang, dan clipboard dengan format `ExcludeClipboardContentFromMonitorProcessing` / `Clipboard Viewer Ignore` wajib dilewati. (Di-pin pada Task 2.)
3. **Payload wire berbahaya (`payload_len = 0xFFFFFFFF`, replay `seq`, filename traversal `..\..\cmd.exe`, BiDi override, `CON.txt`):** wajib ditolak sebelum alokasi buffer besar atau pembuatan file. (Di-pin pada Task 1 & Task 7.)
4. **HyperOS/MIUI mematikan proses saat share file besar:** `TransferForegroundService` wajib menjalankan transfer dengan tipe `FOREGROUND_SERVICE_TYPE_DATA_SYNC` dan membersihkan `IS_PENDING` saat dibatalkan. (Di-pin pada Task 9.)
5. **Teardown saat `Disabled` atau `PBT_APMSUSPEND` ketika `accept()` sedang blocking:** loopback self-connect wajib membangunkan thread dalam `< 250 ms` dan menyisakan 0 thread serta 0 socket. (Di-pin pada Task 3.)

### Peta Struktur Berkas

**Windows (Rust):**
- Modify: `Cargo.toml` (tambah `chacha20poly1305` dan `qrcodegen` setelah persetujuan)
- Modify: `docs/WINDOWS_API_SPEC.md` (catat modul Robi Link dan konfirmasi tidak ada feature flag `windows` baru)
- Modify: `src/win32/dpapi.rs` (tambah `protect_secret_b64_with_entropy` & `unprotect_secret_b64_with_entropy` sebagai fungsi publik)
- Modify: `src/win32/guards.rs` (tambah `ClipboardGuard`, `GlobalLockGuard`, `ClipboardListenerGuard`)
- Create: `src/win32/clipboard.rs` (pembacaan `CF_UNICODETEXT`, cek format pengecualian password manager, `GetClipboardSequenceNumber`)
- Modify: `src/win32/window.rs` (konstanta timer `IDT_LINK_PAIR_TIMEOUT = 15`)
- Modify: `src/win32/tray.rs` (menu submenu/item Robi Link: Enable/Disable, Pair Phone, Send File, Unpair)
- Modify: `src/storage/config.rs` (tambah struct `LinkConfig` dengan default aman)
- Modify: `src/modules/mod.rs` (deklarasi `pub mod link;` dan varian `WorkerEvent::Link*`)
- Create: `src/modules/link/mod.rs` (tipe `LinkError`, konstanta protokol, helper RFC 1918 & LAN IP)
- Create: `src/modules/link/kdf.rs` (SHA-256, HMAC-SHA256, HKDF-SHA256 pure Rust, constant-time compare)
- Create: `src/modules/link/protocol.rs` (tipe `Psk256`, `TxChannel`, `RxChannel`, handshake `RBL1`, frame codec)
- Create: `src/modules/link/sanitize.rs` (sanitasi nama file, collision-safe naming, writer streaming `.part` + SHA-256)
- Create: `src/modules/link/server.rs` (thread `robi-link`, state pairing 120s, loopback wakeup teardown, handler clipboard & file)
- Modify: `src/state.rs` (field `link: LinkUiState`)
- Modify: `src/app.rs` (routing menu tray, `WM_CLIPBOARDUPDATE`, `IDT_LINK_PAIR_TIMEOUT`, teardown di `Disabled`/`PBT_APMSUSPEND`/`WM_DESTROY`, render QR modal)

**Android (Kotlin Native):**
- Create: `android/settings.gradle.kts`, `android/build.gradle.kts`, `android/app/build.gradle.kts`, `android/app/proguard-rules.pro`
- Create: `android/app/src/main/AndroidManifest.xml`, `android/app/src/main/res/xml/data_extraction_rules.xml`
- Create: `android/app/src/main/java/dev/robi/link/crypto/LinkCrypto.kt`
- Create: `android/app/src/main/java/dev/robi/link/crypto/KeystoreVault.kt`
- Create: `android/app/src/main/java/dev/robi/link/net/LinkProtocol.kt`
- Create: `android/app/src/main/java/dev/robi/link/net/LinkClient.kt`
- Create: `android/app/src/main/java/dev/robi/link/ui/MainActivity.kt`
- Create: `android/app/src/main/java/dev/robi/link/ui/QrScanActivity.kt`
- Create: `android/app/src/main/java/dev/robi/link/ui/ClipboardBridgeActivity.kt`
- Create: `android/app/src/main/java/dev/robi/link/ui/ShareReceiveActivity.kt`
- Create: `android/app/src/main/java/dev/robi/link/service/QuickClipTileService.kt`
- Create: `android/app/src/main/java/dev/robi/link/service/TransferForegroundService.kt`
- Create: `android/app/src/test/java/dev/robi/link/LinkCryptoProtocolTest.kt`

---

### Phase 1: QR Pairing + Bidirectional Clipboard Sync

#### Task 1: Core Kriptografi & Wire Protocol Rust
**Files:**
- Modify: `Cargo.toml`
- Create: `src/modules/link/mod.rs`
- Create: `src/modules/link/kdf.rs`
- Create: `src/modules/link/protocol.rs`

**Interfaces:**
- Consumes: `crate::win32::dpapi::volatile_zeroize`
- Produces:
  - `pub struct Psk256([u8; 32]);` (zeroize on `Drop`)
  - `pub fn sha256(data: &[u8]) -> [u8; 32]` + `pub struct Sha256Hasher`
  - `pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32]`
  - `pub fn hkdf_sha256(salt: &[u8], ikm: &[u8], info: &[u8]) -> [u8; 32]`
  - `pub fn ct_eq(a: &[u8], b: &[u8]) -> bool`
  - `pub fn server_handshake<S: Read + Write>(stream: &mut S, psk: &Psk256, server_nonce: [u8; 32]) -> Result<(TxChannel<S>, RxChannel<S>), LinkError>`
  - `pub fn client_handshake<S: Read + Write>(stream: &mut S, psk: &Psk256, client_nonce: [u8; 32]) -> Result<(TxChannel<S>, RxChannel<S>), LinkError>`
  - `pub fn parse_frame_header(hdr: &[u8; 16]) -> Result<FrameHeader, LinkError>`
  - `pub enum LinkFrame { ClipText(String), FileMeta(FileMetaPayload), FileChunk { transfer_id: u64, data: Vec<u8> }, Ack(AckPayload), ClipPull, Ping, Error { code: u16, message: String } }`

- [ ] **Step 1: Tulis unit test yang gagal** di `kdf.rs` dan `protocol.rs`:
  - `hkdf_rfc5869_test_case_1`: cocokkan output `hkdf_sha256` terhadap vektor RFC 5869 Test Case 1.
  - `handshake_and_frame_round_trip`: verifikasi dua arah `ClipText` dan `Ping` menggunakan `std::io::Cursor`/duplex memory stream.
  - `rejects_aad_tamper_and_wrong_psk`: ubah 1 bit pada header `seq` atau tag Poly1305, pastikan `read_frame` mengembalikan `Err(LinkError::AuthFailed)`.
  - `rejects_replay_seq_mismatch`: kirim frame dengan `seq` berulang, pastikan ditolak.
  - `rejects_oversized_payload_len_before_alloc`: header `CLIP_TEXT` dengan `payload_len = 0xFFFF_FFFF` wajib mengembalikan `Err(LinkError::FrameTooLarge)` tanpa alokasi.
  - `enforces_max_session_frames_limit`: set `tx_seq = MAX_SESSION_FRAMES`, pastikan kirim berikutnya mengembalikan `Err(LinkError::RekeyRequired)`.
- [ ] **Step 2: Jalankan test untuk memastikan gagal**
  Run: `cargo test modules::link::`
  Expected: FAIL (modul belum ada).
- [ ] **Step 3: Implementasikan `kdf.rs` dan `protocol.rs`** sesuai format header 16 byte, AAD, nonce terarah, dan batas payload Bagian 1.
- [ ] **Step 4: Jalankan test hingga lulus**
  Run: `cargo test modules::link::`
  Expected: PASS.
- [ ] **Step 5: Commit lokal (setelah persetujuan)** `feat(link): add hkdf and chacha20poly1305 wire protocol`.

#### Task 2: DPAPI Entropy, `LinkConfig` Schema & Win32 Clipboard RAII
**Files:**
- Modify: `src/win32/dpapi.rs`
- Modify: `src/win32/guards.rs`
- Create: `src/win32/clipboard.rs`
- Modify: `src/storage/config.rs`

**Interfaces:**
- Consumes: `crate::storage::config::AppConfig`, `crate::win32::guards::*`
- Produces:
  - `pub const LINK_DPAPI_ENTROPY: &[u8] = b"Robi.LinkPsk.v1";`
  - `pub fn protect_secret_b64_with_entropy(plaintext: &[u8], entropy: &[u8], descr: &str) -> Result<String, RobiError>`
  - `pub fn unprotect_secret_b64_with_entropy(b64: &str, entropy: &[u8]) -> Result<DpapiBlob, RobiError>`
  - `pub struct ClipboardGuard`, `pub struct GlobalLockGuard`, `pub struct ClipboardListenerGuard`
  - `pub fn read_text_from_clipboard(hwnd: HWND, max_utf8_bytes: usize) -> Result<Option<String>, ClipboardError>`
  - `pub fn should_skip_sensitive_clipboard() -> bool`
  - `pub fn clipboard_sequence_number() -> u32`
  - `pub struct LinkConfig { pub enabled: bool, pub port: u16, pub bind_ip_override: String, pub auto_push_clipboard: bool, pub encrypted_psk_b64: String, pub paired_device_name: String }`

- [ ] **Step 1: Tulis unit test yang gagal:**
  - `link_config_defaults_disabled_and_backward_compatible`: JSON `config.json` lama tanpa field `link` harus memuat `enabled = false`, `port = 52841`, `auto_push_clipboard = false`.
  - `dpapi_link_entropy_isolated_from_gemini_entropy`: secret yang dienkripsi dengan `LINK_DPAPI_ENTROPY` wajib gagal dibuka dengan entropy Gemini.
  - `echo_guard_skips_matching_sequence_number`: helper filter mengabaikan `WM_CLIPBOARDUPDATE` saat `current_seq == last_written_clip_seq`.
  - `sensitive_format_names_match_windows_conventions`: cek daftar nama format pengecualian (`ExcludeClipboardContentFromMonitorProcessing`, `Clipboard Viewer Ignore`).
- [ ] **Step 2: Jalankan test** (`cargo test dpapi::` dan `cargo test storage::config::` dan `cargo test win32::clipboard::`). Expected: FAIL.
- [ ] **Step 3: Implementasikan perubahan pada keempat file** dengan `// SAFETY:` di setiap blok `unsafe` dan tanpa `.unwrap()` di jalur FFI.
- [ ] **Step 4: Jalankan test hingga lulus.** Expected: PASS.
- [ ] **Step 5: Commit lokal** `feat(link): add config schema, dpapi entropy, and clipboard guards`.

#### Task 3: Thread `robi-link` Terisolasi, Pairing 120s & Teardown Loopback
**Files:**
- Modify: `src/modules/mod.rs`
- Modify: `src/win32/window.rs`
- Modify: `src/modules/link/mod.rs`
- Create: `src/modules/link/server.rs`

**Interfaces:**
- Consumes: `server_handshake`, `LinkFrame`, `UiNotifier`, `WorkerEventQueue`, `Psk256`
- Produces:
  - `pub const IDT_LINK_PAIR_TIMEOUT: usize = 15;`
  - `pub struct LinkServerHandle` dengan metode:
    - `pub fn start(port: u16, psk: Option<Psk256>, pairing: Option<PendingPairing>, queue: WorkerEventQueue, notifier: UiNotifier, generation: u64) -> Result<Self, LinkError>`
    - `pub fn send_clipboard_text(&self, text: &str) -> Result<(), LinkError>` (push live jika ada peer, atau stage di RAM jika tidak ada peer)
    - `pub fn shutdown_and_join(self)`
  - `pub fn is_rfc1918_ipv4(ip: IpAddr) -> bool`
  - `pub fn discover_lan_ipv4(override_ip: &str) -> Result<Ipv4Addr, LinkError>`

- [ ] **Step 1: Tulis unit test yang gagal:**
  - `rfc1918_filter_accepts_private_and_rejects_public`: uji `10.0.0.1`, `172.16.5.4`, `192.168.1.2` (terima) dan `8.8.8.8`, `172.32.0.1`, `169.254.1.1` (tolak).
  - `server_teardown_wakes_blocking_accept_quickly`: start server di port ephemeral `0`, pastikan `shutdown_and_join()` selesai dalam `< 250 ms` dan tidak ada thread menggantung.
  - `pairing_uri_format_and_expiry_zeroizes_psk`: verifikasi format URI `robilink://v1?...` dan `PendingPairing::cancel()` tidak menulis file apa pun.
  - `clip_pull_returns_staged_text_or_ack_ok_when_empty`: client lokal tersambung dengan PSK valid mengirim `CLIP_PULL`; menerima `CLIP_TEXT` saat ada teks ter-stage, dan `ACK(OK)` saat kosong.
  - `handshake_timeout_drops_slowloris_peer`: koneksi tanpa byte ditutup server setelah `handshake_timeout = 2s`.
- [ ] **Step 2: Jalankan test** (`cargo test modules::link::server::`). Expected: FAIL.
- [ ] **Step 3: Implementasikan `server.rs` dan varian `WorkerEvent::Link*`.** Pastikan *shutdown* memanggil `Shutdown::Both` pada peer lalu loopback self-connect ke `127.0.0.1:<bound_port>`.
- [ ] **Step 4: Jalankan test hingga lulus.** Expected: PASS.
- [ ] **Step 5: Commit lokal** `feat(link): add isolated blocking tcp server and deterministic teardown`.

#### Task 4: Integrasi UI Windows (Tray Menu, Modal QR Direct2D & Lifecycle)
**Files:**
- Modify: `src/win32/tray.rs`
- Modify: `src/state.rs`
- Modify: `src/app.rs`

**Interfaces:**
- Consumes: `LinkServerHandle`, `WorkerEvent::Link*`, `clipboard::*`, `dpapi::*`
- Produces:
  - ID menu tray: `IDM_LINK_TOGGLE = 1030`, `IDM_LINK_PAIR = 1031`, `IDM_LINK_SEND_FILE = 1032`, `IDM_LINK_UNPAIR = 1033`, `IDM_LINK_AUTO_PUSH = 1034`
  - Handler `WM_CLIPBOARDUPDATE`, `IDT_LINK_PAIR_TIMEOUT`, dan hook teardown di `enter_disabled()`, `PBT_APMSUSPEND`, dan `WM_DESTROY`.

- [ ] **Step 1: Tulis unit test untuk state transisi** `link_ui_state_resets_on_disabled_and_unpair` di `src/state.rs`.
- [ ] **Step 2: Jalankan test** (`cargo test state::`). Expected: FAIL.
- [ ] **Step 3: Hubungkan Tray menu, render QR Direct2D (menggunakan modul QR + `FillRectangle` pada quiet zone putih), serta teardown total pada `Disabled` dan `PBT_APMSUSPEND`.**
- [ ] **Step 4: Jalankan verifikasi Rust**
  Run: `cargo fmt --check; cargo clippy --all-targets -- -D warnings; cargo test`
  Expected: semua PASS dengan 0 warning.
- [ ] **Step 5: Commit lokal** `feat(link): wire tray menu, d2d qr pairing view, and lifecycle teardown`.

#### Task 5: Kerangka Proyek Android, `LinkCrypto`, `KeystoreVault` & `LinkProtocol`
**Files:**
- Create: `android/settings.gradle.kts`, `android/build.gradle.kts`, `android/app/build.gradle.kts`, `android/app/proguard-rules.pro`
- Create: `android/app/src/main/AndroidManifest.xml`, `android/app/src/main/res/xml/data_extraction_rules.xml`
- Create: `android/app/src/main/java/dev/robi/link/crypto/LinkCrypto.kt`
- Create: `android/app/src/main/java/dev/robi/link/crypto/KeystoreVault.kt`
- Create: `android/app/src/main/java/dev/robi/link/net/LinkProtocol.kt`
- Create: `android/app/src/main/java/dev/robi/link/net/LinkClient.kt`
- Test: `android/app/src/test/java/dev/robi/link/LinkCryptoProtocolTest.kt`

**Interfaces:**
- Produces:
  - `LinkCrypto.hkdfSha256(salt: ByteArray, ikm: ByteArray, info: ByteArray): ByteArray`
  - `KeystoreVault.savePsk(context: Context, psk: ByteArray)` / `loadPsk(context: Context): ByteArray?` / `clear(context: Context)`
  - `LinkClient.pushClipboard(cfg: PairingInfo, text: String): Result<Unit>`
  - `LinkClient.pullClipboard(cfg: PairingInfo): Result<String>`
  - `LinkClient.verifyPairing(cfg: PairingInfo): Result<Unit>`

- [ ] **Step 1: Tulis unit test JUnit** di `LinkCryptoProtocolTest.kt`:
  - `hkdfMatchesRfc5869Vector1` (sama persis dengan test Rust Task 1).
  - `chacha20FrameMatchesRustTestVector` (header 16B, AAD, dan ciphertext kompatibel byte-for-byte dengan Rust).
  - `rejectsNonRfc1918HostBeforeConnect`.
  - `rejectsOversizedPayloadLenHeader`.
- [ ] **Step 2: Jalankan test Gradle** (`.\gradlew.bat testDebugUnitTest`). Expected: FAIL.
- [ ] **Step 3: Implementasikan skeleton Gradle (R8 + `isShrinkResources = true`), `LinkCrypto`, `KeystoreVault`, `LinkProtocol`, dan `LinkClient`.**
- [ ] **Step 4: Jalankan test Gradle hingga lulus.** Expected: PASS.
- [ ] **Step 5: Commit lokal** `feat(android): scaffold native kotlin app with crypto and protocol`.

#### Task 6: Android QR Scanner, `QuickClipTileService`, `ClipboardBridgeActivity` & Text Share
**Files:**
- Create: `android/app/src/main/java/dev/robi/link/ui/MainActivity.kt`
- Create: `android/app/src/main/java/dev/robi/link/ui/QrScanActivity.kt`
- Create: `android/app/src/main/java/dev/robi/link/ui/ClipboardBridgeActivity.kt`
- Create: `android/app/src/main/java/dev/robi/link/ui/ShareReceiveActivity.kt`
- Create: `android/app/src/main/java/dev/robi/link/service/QuickClipTileService.kt`

- [ ] **Step 1: Tulis unit test parser URI pairing** (`parseValidUri`, `rejectsBadScheme`, `rejectsPublicIp`, `rejectsShortPsk`).
- [ ] **Step 2: Jalankan test** (`.\gradlew.bat testDebugUnitTest`). Expected: FAIL.
- [ ] **Step 3: Implementasikan QR scan (`Camera2` + `zxing:core` + manual paste), `QuickClipTileService` + `ClipboardBridgeActivity` transparan (`onWindowFocusChanged(true)`), dan `ShareReceiveActivity` untuk `text/plain`.**
- [ ] **Step 4: Jalankan build & uji pairing + clipboard dua arah di perangkat nyata.**
- [ ] **Step 5: Commit lokal** `feat(android): add qr pairing, quick settings tile, and text share`.

---

### Phase 2: Streaming File Transfer 64 KB (Zero Full-File RAM Buffering)

#### Task 7: Sanitasi Nama File & Streaming Atomik `.part` + SHA-256 (Rust)
**Files:**
- Create: `src/modules/link/sanitize.rs`
- Modify: `src/modules/link/mod.rs`

**Interfaces:**
- Consumes: `crate::modules::link::kdf::Sha256Hasher`
- Produces:
  - `pub fn sanitize_incoming_filename(raw: &str) -> Result<String, LinkError>`
  - `pub fn pick_unique_path(dir: &Path, clean_name: &str) -> Result<PathBuf, LinkError>`
  - `pub struct StreamingFileWriter` (`create(dir, clean_name, expected_size, expected_sha256_hex)`, `write_chunk(&mut self, data: &[u8])`, `finalize(self) -> Result<PathBuf, LinkError>`, `Drop` otomatis menghapus `.part` jika belum di-finalize)

- [ ] **Step 1: Tulis unit test yang gagal:**
  - `rejects_path_traversal_and_reserved_names`: tolak `../a.txt`, `a\\b.txt`, `C:x.txt`, `CON`, `nul.txt`, `com1.log`, `evil\u{202E}gpj.exe`, `dot.`, `space `, string kosong, dan nama `> 128` byte.
  - `accepts_normal_and_unicode_filenames`: terima `laporan-2027.pdf`, `foto catatan.png`.
  - `streaming_writer_commits_on_valid_sha256_and_renames_collision`: dua file bernama sama tersimpan sebagai `a.bin` dan `a (1).bin`.
  - `streaming_writer_deletes_part_on_drop_and_hash_mismatch`: simulasikan koneksi putus di tengah chunk dan hash salah; pastikan tidak ada file `.part` tersisa di direktori.
- [ ] **Step 2: Jalankan test** (`cargo test modules::link::sanitize::`). Expected: FAIL.
- [ ] **Step 3: Implementasikan `sanitize.rs`** (cek reparse point/symlink Windows memakai `FILE_ATTRIBUTE_REPARSE_POINT`, buka `.part` dengan `create_new(true)`).
- [ ] **Step 4: Jalankan test hingga lulus.** Expected: PASS.
- [ ] **Step 5: Commit lokal** `feat(link): add filename sanitizer and atomic 64kb streaming writer`.

#### Task 8: Integrasi Transfer File Dua Arah di Windows
**Files:**
- Modify: `src/modules/link/server.rs`
- Modify: `src/app.rs`
- Modify: `src/win32/tray.rs`

**Interfaces:**
- Consumes: `StreamingFileWriter`, `Sha256Hasher`, `LinkFrame::{FileMeta, FileChunk, Ack}`, `IFileOpenDialog`
- Produces:
  - `LinkServerHandle::send_file(&self, path: PathBuf) -> Result<(), LinkError>` (streaming 64 KB langsung dari `File`, tanpa `std::fs::read`)
  - Penerimaan `FILE_META` -> `ACK(ACCEPTED_READY)` -> loop `FILE_CHUNK` -> `ACK(TRANSFER_COMPLETE)` + emit `LinkTransferProgress`/`LinkTransferCompleted`.

- [ ] **Step 1: Tulis integration test loopback** di `src/modules/link/server.rs`:
  - `streams_multi_chunk_file_round_trip_and_verifies_sha256`: kirim buffer file `256 KiB` (4 chunk x 64 KB) lewat socket loopback dan verifikasi SHA-256 akhir identik.
  - `abort_mid_transfer_leaves_zero_part_files`: putus socket setelah chunk ke-2 dan pastikan folder tujuan kosong dari `.part`.
- [ ] **Step 2: Jalankan test** (`cargo test modules::link::server::`). Expected: FAIL.
- [ ] **Step 3: Implementasikan streaming dua arah di `server.rs` dan dialog pilih file `IFileOpenDialog` pada menu tray `IDM_LINK_SEND_FILE`.**
- [ ] **Step 4: Jalankan test Rust penuh** (`cargo fmt --check; cargo clippy --all-targets -- -D warnings; cargo test`). Expected: PASS.
- [ ] **Step 5: Commit lokal** `feat(link): add bidirectional 64kb chunked file transfer on windows`.

#### Task 9: Android `TransferForegroundService`, Binary Share & `MediaStore` Streaming
**Files:**
- Create: `android/app/src/main/java/dev/robi/link/service/TransferForegroundService.kt`
- Modify: `android/app/src/main/java/dev/robi/link/ui/ShareReceiveActivity.kt`
- Modify: `android/app/src/main/java/dev/robi/link/net/LinkClient.kt`
- Modify: `android/app/src/main/java/dev/robi/link/ui/MainActivity.kt`

- [ ] **Step 1: Tulis unit test streaming chunk** di `LinkCryptoProtocolTest.kt` (`splitsPayloadInto64KbChunksWithExactSha256`, `cancelsAndAbortsOnHashMismatch`).
- [ ] **Step 2: Jalankan test** (`.\gradlew.bat testDebugUnitTest`). Expected: FAIL.
- [ ] **Step 3: Implementasikan `TransferForegroundService` (`FOREGROUND_SERVICE_TYPE_DATA_SYNC`), notifikasi progres + Cancel, `MediaStore.Downloads` (`IS_PENDING = 1 -> 0`, hapus row saat abort), dan routing `ShareReceiveActivity` untuk file biner. Sertakan banner edukasi baterai khusus perangkat Xiaomi/Redmi/POCO saat mode Live Link diaktifkan.**
- [ ] **Step 4: Jalankan unit test & build release Android.**
- [ ] **Step 5: Commit lokal** `feat(android): add foreground streaming file transfer with mediastore`.

#### Task 10: Verifikasi End-to-End, Audit Ukuran Biner & Sinkronisasi Dokumen
**Files:**
- Modify: `docs/WINDOWS_API_SPEC.md` (catat integrasi Robi Link & konfirmasi 0 tambahan feature flag `windows`)

- [ ] **Step 1: Jalankan suite verifikasi Windows dan Android** (bagian 5.1 di bawah).
- [ ] **Step 2: Verifikasi kriteria penerimaan manual:**
  - Startup default (`link.enabled = false`): `0.0%` idle CPU, 0 socket listening (`Get-NetTCPConnection -OwningProcess <pid>`).
  - Pairing QR + handshake valid; pairing ulang mengganti kunci; expired 120 detik tidak menulis `config.json`.
  - Push clipboard PC -> HP dan HP -> PC (Quick Tile + Share Sheet); teks password manager dilewati.
  - Transfer file 100 MB dua arah: kenaikan RAM Windows dan Android tetap datar (< 10 MB delta), SHA-256 cocok 100%.
  - Putus Wi-Fi di tengah transfer: `.part` Windows dan `IS_PENDING` Android hilang bersih.
  - Toggle `Disabled` saat listener aktif: socket tertutup `< 250 ms`, 0 thread `robi-link`.
- [ ] **Step 3: Periksa ukuran biner release:** `robi.exe < 5,242,880` bytes dan `app-release.apk < 3,145,728` bytes.
- [ ] **Step 4: Commit lokal** `docs(link): document robi link api spec verification`.

---

### 5.1 Daftar Perintah Verifikasi

**Windows (PowerShell, jalankan dari root repo `d:\Robi`):**
```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
Get-Item target\release\robi.exe | Select-Object Name, Length
```
Batas lulus: `Length` wajib kurang dari `5242880` bytes (5 MB).

**Android (PowerShell / Bash, jalankan dari `d:\Robi\android`):**
```powershell
.\gradlew.bat testDebugUnitTest assembleRelease
Get-Item app\build\outputs\apk\release\app-release*.apk | Select-Object Name, Length
```
```bash
./gradlew testDebugUnitTest assembleRelease
```
Batas lulus: `Length` APK wajib kurang dari `3145728` bytes (3 MB).
