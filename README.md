<p align="center">
  <img src="assets/icon.svg" width="96" height="96" alt="Robi icon" />
</p>

# Robi

Robi (`robi.exe`) is a native Rust Dynamic Island utility for Windows 10 (2004+, build 19041+) and Windows 11 x64. It runs on a blocking `GetMessageW` event loop with Direct2D and DirectComposition so idle CPU stays at `0.0%` and idle GPU renders `0` frames.

## Highlights
- **Single native executable under 1 MB:** No Electron, Tauri, WebView2, Chromium, or async runtime.
- **Battery first:** Zero background polling, hybrid-GPU-safe PDH queries, and temporary `SetTimer`/`KillTimer` animations.
- **100% `$0` budget:** Free Frankfurter v2 exchange rates (no key), Google Gemini Free Tier BYOK (no credit card), optional offline Ollama, LRCLIB synced lyrics, and GitHub Releases update checks.
- **Fullscreen aware & click-through:** Auto-hides on fullscreen apps, games, and video using `SetWinEventHook` + `SHQueryUserNotificationState`. Shrinks to tight `56 x 28` DIP bounds when idle, `180 x 28` DIP on hover-peek, and `420 x 28` DIP while Synced Lyrics plays.

## Modules and Robi Eyes
1. **Focus (Pomodoro):** Monotonic `Instant` timer with UTC sleep/resume reconciliation, `25/5`, `50/10`, and `15/3` presets, tray balloon notification, and non-activating 8s alert.
2. **Hardware Monitor:** Active-tab-only CPU %, RAM (`used/total GB`), passive PDH GPU % (never wakes sleeping dGPUs), optional Battery/NPU chips, Top 5 processes (`CPU` | `RAM`), and safe 2-step **End Task** blocking critical OS processes.
3. **Quick Controls & Brightness (`Quick`):** Wi-Fi/Bluetooth toggles, Core Audio volume slider and mute, allowlisted `ms-settings:` launchers, plus internal laptop panel (`ROOT\WMI`) and external monitor (DXVA2 DDC/CI) brightness with `65 ms` debounced worker execution.
4. **Currency (`FX`):** Frankfurter API v2 (`https://api.frankfurter.dev/v2`) parsed with fixed-point `i128` decimals, 60-minute disk cache, exact fixing date, and offline fallback badge.
5. **Quick Translate & Ask AI (`Ask`):** On-demand only on `Enter`. Includes lazy inline onboarding, Windows DPAPI encrypted key storage, 3-layer quota and anti-trap guardrails, and optional local Ollama (`http://localhost:11434/v1/chat/completions`).
6. **Quick Notes (`Notes`):** 5 note slots stored atomically in `notes.json`, up to `8,000` chars per note in a multiline editor with `800 ms` debounced auto-save, on-demand AI summarization (3 to 5 plain-text bullets via Gemini Free Tier or local Ollama with `<note_content>` prompt-injection guardrails), and one-click `Copy summary`.
- **Robi Eyes:** Capsule mascot in the collapsed pill with 5 states (`Open`, `Blink`, `Happy` green arcs on break, `Focus` orange, `Sleepy` lines after 10s idle).

## Synced Lyrics
Toggle **Synced Lyrics** from the System Tray menu (off by default).
- **Zero-OAuth SMTC integration:** Reads playback state event-driven via WinRT `GlobalSystemMediaTransportControlsSessionManager` on an isolated COM MTA thread. Works with Spotify Desktop, YouTube Music (browser/PWA), and any Windows SMTC media player.
- **LRCLIB fetcher with fallback:** Calls `https://lrclib.net/api/get` first. On `404`, strips YouTube channel suffixes (`- Topic`) and video tags, splits `Artist - Title` or reversed `Title - Artist` titles, and queries `/api/search` with title and `20 s` duration-mismatch guards.
- **Caching:** Stores up to 50 resolved tracks atomically in `lyrics_cache.json`. Missing results stay in memory for the current session only.
- **Fixed-width pill & zero idle CPU:** Renders lines in a fixed `420 x 28` DIP collapsed pill with DirectWrite ellipsis trimming and zero per-line resize. `IDT_LYRICS_TICK` (`250 ms`) runs only when collapsed and playing synced lyrics, stopping immediately on Pause, Stop, Expanded, Fullscreen, Gaming HUD, Sleep, or suspend.

## Gaming Mode
Robi includes a direct manual **Mini HUD** toggled with `Ctrl+Alt+G`, the System Tray menu, or the compact `Gaming` chip inside Tab 2 (`Hardware`). You can switch its anchor between `top_center` and `top_right` from the tray menu or `config.json` (`gaming.hud_position`).
- **Static click-through HUD:** Shows `CPU xx% • GPU xx% • VRAM x.xG • RAM xx%` at 1x/second inside a `304 x 26` DIP pill (`WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST`) so clicks and camera aim pass straight through. Turning it off with `Ctrl+Alt+G`, the tray menu, or `Ctrl+Alt+Space` stops all polling and returns to `0.0%` idle CPU. Robi always launches in `Collapsed` mode.
- **Sender-only notification peek:** New toast notifications morph the pill for `3.5 s` to `● <App> • <Sender>` with zero message body, zero sound, zero focus steal, and optional `gaming.notify_app_allowlist` filtering. Requires Windows **Settings -> Privacy & security -> Notifications -> Notification access** turned ON; if denied, Robi disables only the peek and shows a Privacy Settings link in Tab 2/Tray while keeping metrics running.
- **Compatibility:** Works on Desktop, Windowed, and Borderless Fullscreen games (anti-cheat safe, zero DLL injection). Legacy DirectX 9 Exclusive Fullscreen bypasses DWM and requires switching the game to Windowed or Borderless mode.

## OLED-Safe Idle Modes and System Tray
Right-click the System Tray icon to switch:
- **Idle: Compact** (default `56 x 28` DIP pill with Robi Eyes, `180 x 28` DIP on hover-peek).
- **Idle: Hairline** (shrinks to `120 x 3` DIP bar at `30%` opacity after timeout; eyes hidden).
- **Idle: Auto-Hide** (stops rendering lit pixels; wakes on top-center hover or hotkey).
- **Synced Lyrics** (enables or disables SMTC listener and `420 x 28` DIP lyrics pill).
- **Font** submenu (`Hitmarker Text` default fallback chain, `Hitmarker`, `Bahnschrift`, `Segoe UI Variable`, `Consolas`, or a custom family edited in `config.json`). No `.ttf` files are bundled; font changes reload DirectWrite and the `EDIT` control live without restarting Robi.
- **Check for Updates** (manual one-shot check against GitHub Releases; startup checks run once every 24h unless disabled or launched with `--sleep`). When a newer release exists, a compact `Open | Dismiss` banner appears inside the Expanded card with strict release URL prefix validation and no auto-downloader.
- **Start with Windows** (non-admin `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).
- **Sleep / Wake up** (hides pill and kills all timers instantly without restarting).

## Download and SmartScreen First-Run Guide
`robi.exe` is distributed unsigned via GitHub Releases to keep the project `$0`. Before running, verify the SHA-256 checksum in PowerShell:

```powershell
Get-FileHash .\robi.exe -Algorithm SHA256
Get-Content .\robi-x86_64-windows-sha256.txt
```

If Windows Defender SmartScreen displays "Windows protected your PC" on first launch:
1. Click **More info**.
2. Confirm the publisher matches your verified download, then click **Run anyway**.

## Portable Mode
Config and caches default to `%APPDATA%\Robi\`. Place an empty file named `robi.portable` beside `robi.exe` to store `config.json`, `rates_cache.json`, `notes.json`, and `lyrics_cache.json` inside `.\data\` instead.

## `$0` Gemini AI Studio Setup (Optional)
Tabs 1 through 4 require no account or API key. To enable Tab 5 (`Ask`):
1. Open Tab 5 and click **Open AI Studio** (`https://aistudio.google.com/apikey`).
2. Create a free Gemini API key (no credit card required). Both `AQ.` and `AIza` formats are accepted.
3. Paste the key into the masked input and click **Save key**. Robi encrypts it locally with Windows DPAPI (`CRYPTPROTECT_UI_FORBIDDEN`) and sends it only in the `x-goog-api-key` header.
4. Default model is `gemini-3.5-flash-lite` (Free Tier). Avoid paid-only models (`gemini-4-argon`, `gemini-4-carbon`, `gemini-4-neon`).

To run 100% offline instead, click **Use local Ollama (offline)** with Ollama listening on `http://localhost:11434`.

## Robi Link (Optional LAN Companion)
Robi Link pairs `robi.exe` on Windows with a native Kotlin Android APK (`robi-link.apk`) over local Wi-Fi (RFC 1918 private networks only). It stays off by default (`0` sockets, `0.0%` idle CPU) and sends no data to any cloud or relay server.

- **Security:** Encrypts every frame with `ChaCha20-Poly1305` and per-connection `HKDF-SHA256` keys. Stores the 256-bit pairing key in Windows DPAPI and `AndroidKeyStore` (`allowBackup="false"`).
- **Clipboard sync:** PC to phone pushes live when Live Link is open or stages text in RAM for one-tap pull. Phone to PC works through the Android Share Sheet or the **Push Clip to PC** Quick Settings tile (obeys Android 10+ background clipboard restrictions).
- **File transfer:** Streams files in 64 KB chunks directly to disk (`Downloads\RobiLink` on Windows and `Download/RobiLink` on Android) with SHA-256 verification and automatic `.part` / `IS_PENDING` cleanup on abort.

### Sideload the Android APK (Android 10+)
1. Download `robi-link.apk` and `robi-link-android-sha256.txt` from GitHub Releases.
2. Verify the checksum on your PC (`Get-FileHash .\robi-link.apk -Algorithm SHA256`) or phone.
3. Open `robi-link.apk` on Android, allow **Install unknown apps** for your browser or file manager, and complete installation.
4. Pull down Android Quick Settings, edit tiles, and add **Push Clip to PC**.

### Pair Windows and Android
1. Right-click the Robi tray icon and select **Robi Link (LAN)** -> **Pair Phone (QR)**.
2. When Windows Defender Firewall prompts on first launch, check **Private networks** only and leave **Public networks** unchecked.
3. Open **Robi Link** on Android, tap **Scan QR from Robi** (or **Paste Pairing URI**), and scan the code within 120 seconds.
4. If your router assigns your PC a new DHCP address later, tap **Update IP (DHCP)** in the Android app instead of unpairing.

## Keyboard Shortcuts

| Scope | Shortcut | Action |
| --- | --- | --- |
| Global | `Ctrl+Alt+Space` | Expand or collapse pill |
| Global | `Ctrl+Alt+Shift+R` | Instant Sleep / Wake toggle |
| Global | `Ctrl+Alt+Q` | Expand directly to `Ask` and focus input |
| Global | `Ctrl+Alt+G` | Toggle Gaming Mode Mini HUD |
| Expanded | `Esc` | Collapse pill |
| Expanded | `1` to `6` | Switch tabs (outside text input) |
| Expanded | `Tab` / `Shift+Tab` | Cycle tabs |
| Text input | `Enter` / `Ctrl+A` | Submit (single-line) or newline (Notes) / Select all |

## Build From Source

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

## Documentation
- [PRD](docs/PRD.md)
- [Design System](docs/DESIGN.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Windows API Spec](docs/WINDOWS_API_SPEC.md)
- [Robi Link Spec](docs/LINK_SPEC.md)
- [Roadmap](docs/ROADMAP.md)
- [Engineering Manual](AGENTS.md)

## License
MIT. See [LICENSE](LICENSE).
