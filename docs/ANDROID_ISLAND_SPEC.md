# Spesifikasi Teknis: Robi Dynamic Island (Android Phase 1)

Robi Dynamic Island menambahkan overlay pill opt-in di sekitar lubang kamera depan pada APK Android native Kotlin (`robi-link.apk`). Fitur ini mati secara default (`enabled = false`), menjaga kompatibilitas penuh dengan seluruh protokol Robi Link, dan mematuhi disiplin zero-idle saat layar mati atau tidak ada media maupun timer aktif.

Spesifikasi terkait: [DESIGN.md](./DESIGN.md), [LINK_SPEC.md](./LINK_SPEC.md), dan [PRD.md](./PRD.md).

---

## 1. Arsitektur Overlay & Sistem Visual

- **Komponen:** `IslandOverlayService` (`android.app.Service`, `foregroundServiceType="specialUse"` untuk Android 14/15 `targetSdk = 35`). Tanpa `AccessibilityService`.
- **WindowManager Flags:** `TYPE_APPLICATION_OVERLAY`, `FLAG_NOT_FOCUSABLE | FLAG_LAYOUT_IN_SCREEN | FLAG_LAYOUT_NO_LIMITS | FLAG_WATCH_OUTSIDE_TOUCH`, dan `LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES`.
- **Penjangkaran Kamera:** Membaca `WindowInsets.displayCutout.boundingRectTop` (API 29+) lalu menerapkan kalibrasi pengguna (`offsetXdp`, `offsetYdp`, `scalePct`) dari `SharedPreferences`.
- **Token Visual (`DESIGN.md`):**
  - Isi pill: `#EB101014` (`rgba(16, 16, 20, 0.92)`) saat collapsed/lirik, `#F2101014` (`0.95`) saat expanded.
  - Stroke specular: `1dp` `#24FFFFFF` (`rgba(255, 255, 255, 0.14)`).
  - Radius sudut: `14dp` (collapsed / lyrics pill), `20dp` (expanded card).
  - Animasi morph: `ValueAnimator` (`185 ms`, `DecelerateInterpolator`), dibatalkan seketika saat settle atau view detached.
- **Robi Eyes (`Canvas` Native):** 5 state mengikuti `DESIGN.md`: `Open` (`#F4F4F6`), `Blink` (`200 ms`), `Focus` (`#F97316` saat Pomodoro Focus berjalan), `Happy` (`#22C55E` kurva Bezier `^ ^` saat istirahat/selesai), dan `Sleepy` (`#6E6E78` garis miring setelah `10 s` idle).
- **3 Mode Tampilan:**
  1. `Collapsed`: pill ringkas membungkus kamera depan dengan Robi Eyes.
  2. `LyricsPill`: melebar halus menampilkan satu baris lirik tersinkronisasi (ellipsis) + Robi Eyes saat media diputar.
  3. `Expanded`: kartu kontrol cepat (`Prev`, `Play/Pause`, `Next`, Robi Link `Push Clip` / `Pull Clip`, dan Pomodoro mini `MM:SS` + `Start/Pause` + `Reset` + tombol tutup).

## 2. Pipeline Synced Lyrics (`MediaSession` + LRCLIB)

- **`RobiNotificationListenerService`:** Hanya dipakai sebagai token untuk `MediaSessionManager.getActiveSessions()`. Metode `onNotificationPosted` dan `onNotificationRemoved` kosong; aplikasi tidak membaca, menyimpan, atau mengirim isi notifikasi chat.
- **`MediaMonitor`:** Mendaftarkan `OnActiveSessionsChangedListener` dan `MediaController.Callback` untuk membaca judul, artis, durasi, state `STATE_PLAYING`/`STATE_PAUSED`, serta menghitung posisi playback secara monotonik (`positionMs + (elapsedRealtime - anchorMs)`).
- **`LrclibClient`:** Memakai `java.net.HttpURLConnection` bawaan JDK (tanpa OkHttp/Retrofit). Memanggil `https://lrclib.net/api/get` lebih dulu, lalu fallback ke `/api/search` dengan pembersihan tag YouTube Music (`- Topic`, `(Official Video)`, `[Lyrics]`, tag versi/kolaborasi) dan batas selisih durasi `20_000 ms`. Timeout `5s` connect / `8s` read dan batas ukuran respons `256 KiB`.
- **`LyricsCache`:** Menyimpan maksimal `50` lagu secara atomik di `filesDir/lyrics_cache.json` (`.tmp` + rename). Lagu tanpa lirik disimpan hanya di memori sesi (`sessionMisses`) dan tidak pernah ditulis ke disk.

## 3. Zero-Idle, Kepatuhan Android 14/15 & Izin

- **Zero-idle:** Saat `enabled = false`, `0` service berjalan. Saat `enabled = true` dan idle (tidak ada media `STATE_PLAYING`, tidak ada Pomodoro berjalan, atau `ACTION_SCREEN_OFF`), semua callback `Handler` (tick lirik `250 ms`, tick UI Pomodoro `1 s`, timer sleepy `10 s`) dihentikan.
- **Izin baru di `AndroidManifest.xml`:**
  - `android.permission.SYSTEM_ALERT_WINDOW` (overlay Dynamic Island, opt-in manual oleh pengguna).
  - `android.permission.FOREGROUND_SERVICE_SPECIAL_USE` (wajib Android 14/15 untuk overlay service bersama `<property android:name="android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE" />`).
  - `android.permission.BIND_NOTIFICATION_LISTENER_SERVICE` pada `RobiNotificationListenerService` (akses `MediaSession` saja).
- **UI Pengaturan (`MainActivity`):** Kartu **Dynamic Island** (SDK Views murni) berisi toggle ON/OFF, status izin *Display over other apps* dan *Notification access* dengan tombol ke layar Settings sistem, serta slider kalibrasi `Offset X` (`-80..80 dp`), `Offset Y` (`-20..60 dp`), dan `Scale` (`80..140%`).

## 4. Rencana Implementasi Phase 1

**Goal:** Menambahkan overlay Dynamic Island opsional beserta synced lyrics LRCLIB dan kartu pengaturan ke APK Android `dev.robi.link` tanpa mengubah kode Rust atau protokol Robi Link.

**Architecture:** Logika murni (`LrcParser.kt`, `LyricsCache.kt`, `LrclibClient.kt`) terpisah dari kelas Android agar dapat diuji di JVM JUnit. Layer overlay (`IslandCanvasView.kt`, `IslandOverlayService.kt`, `MediaMonitor.kt`) berhenti bersih pada `ACTION_SCREEN_OFF` dan `onDestroy`.

**Tech Stack:** Kotlin native (`minSdk = 29`, `targetSdk = 35`), Android `WindowManager` + `Canvas` + `MediaSessionManager`, JDK `HttpURLConnection`, JUnit 4.

- **Task 1 (`LrcParser.kt`, `LyricsCache.kt`, `IslandLyricsTest.kt`):** Parser LRC multi-timestamp, pembersih metadata YouTube Music, `stripVersionTags`/`extractPrimaryArtist`, dan cache atomik 50 lagu dengan TDD.
- **Task 2 (`LrclibClient.kt`, `IslandPrefs.kt`, `RobiNotificationListenerService.kt`, `MediaMonitor.kt`):** Fetcher HTTPS LRCLIB + fallback `/api/search`, preferensi kalibrasi X/Y/Scale, token listener kosong, dan controller `MediaSession`.
- **Task 3 (`IslandCanvasView.kt`, `IslandOverlayService.kt`):** Rendering `#101014`, border specular, Robi Eyes 5 state, morph `ValueAnimator`, kontrol Expanded, anchor `DisplayCutout`, dan zero-idle `ACTION_SCREEN_OFF`.
- **Task 4 (`AndroidManifest.xml`, `proguard-rules.pro`, `MainActivity.kt`):** Registrasi izin/service Android 14/15, keep rules R8, dan kartu pengaturan Dynamic Island di `MainActivity`.

### Perintah Verifikasi
```powershell
Set-Location d:\Robi\android
.\gradlew.bat testDebugUnitTest assembleRelease --no-daemon
Get-Item app\build\outputs\apk\release\app-release*.apk | Select-Object Name, Length
```
```powershell
Set-Location d:\Robi
cargo test
```
Batas rilis APK: wajib `< 3,145,728` bytes (target `< 500 KB`).
