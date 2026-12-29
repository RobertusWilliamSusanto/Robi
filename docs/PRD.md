# Product Requirements Document (PRD): Robi

Robi (`robi.exe`) delivers a top-center Dynamic Island utility for Windows 10 (2004+, build 19041+) and Windows 11 x64 in pure native Rust. Every feature runs on a strict `$0` / Rp 0 budget with zero background polling and `0.0%` idle CPU usage.

Related specifications: [DESIGN.md](./DESIGN.md), [ARCHITECTURE.md](./ARCHITECTURE.md), [WINDOWS_API_SPEC.md](./WINDOWS_API_SPEC.md), [ROADMAP.md](./ROADMAP.md), and [AGENTS.md](../AGENTS.md).

## 1. Product Vision and Core Constraints

Desktop utilities often consume 150 MB to 500 MB of RAM and burn laptop battery through Electron shells, embedded browsers, and constant timers. Robi solves that with a single native Win32, Direct2D, DirectWrite, and DirectComposition executable that stays completely dormant until you interact with it.

### Zero-Budget Mandate (`$0` / Rp 0)
- **No paid dependencies:** Zero paid SDKs, zero paid API tiers, zero cloud backend, zero telemetry infrastructure.
- **No signing or store fees:** Zero EV/OV code-signing certificate and zero Microsoft Store registration fee.
- **Distribution:** Unsigned single portable executable (`robi.exe`) plus a SHA-256 checksum file (`robi-x86_64-windows-sha256.txt`) published via GitHub Releases, built reproducibly in GitHub Actions.
- **SmartScreen first-run handling:** Because `robi.exe` is unsigned, Windows Defender SmartScreen displays "Windows protected your PC" on first launch. Release notes and README instruct users to verify the SHA-256 checksum with `Get-FileHash`, click **More info**, then click **Run anyway**.
- **External APIs:** Every networked module uses a strictly `$0`, no-credit-card path and degrades cleanly offline.

### Battery and Footprint Mandate
- Single `.exe` under **5 MB** (target `1.5 MB` to `3.0 MB` stripped release build).
- Idle RAM (working set) between **15 MB and 35 MB**.
- Main UI thread runs a blocking `GetMessageW` loop. Idle CPU stays at **`0.0%`** and idle GPU renders **`0` frames per second**.
- Animations use a temporary `SetTimer` and immediately call `KillTimer` upon settling.

## 2. Strict Non-Goals (Anti-Bloat List)

Robi explicitly rejects the following technologies and features:
- Electron, Tauri, WebView2, Chromium, Node.js, or any bundled browser/JS runtime.
- Continuous 60 FPS render loops or `PeekMessageW` busy-waiting.
- Background telemetry, crash reporters, cloud account sync, or background auto-update daemons.
- Always-on polling widgets (weather, stock tickers, media artwork scrapers, unread email counters, calendar sync).
- NVML initialization, CUDA calls, or aggressive DXGI device creation that wakes a sleeping discrete GPU (dGPU).
- Full Task Manager replacement (no service editor, startup manager, disk/network graph history, or kernel debugger hooks).

## 3. Defaults Tagged as `[ASSUMPTION]`

All subjective defaults are marked below so the docs remain unambiguous and implementation-ready:
- `[ASSUMPTION]` Default collapsed appearance: two-stage compact pill (`56 x 28` DIP icon-only idle showing centered Robi Eyes, widening on hover to `180 x 28` DIP `"Robi"` peek; optional OLED hairline `120 x 3` DIP or `auto_hide`).
- `[ASSUMPTION]` Default configuration directory: `%APPDATA%\Robi\`. Creating an empty `robi.portable` marker file next to `robi.exe` switches storage to `./data/` automatically.
- `[ASSUMPTION]` Default currency pair: `USD -> IDR`, with quick multi-quotes `IDR`, `EUR`, and `JPY`.
- `[ASSUMPTION]` Default Pomodoro badge while collapsed: icon dot + completion-only wake timer (`0` repaints while collapsed). Optional user setting enables a 1x/minute remaining-minutes label on the pill.
- `[ASSUMPTION]` Default global hotkeys (user-remappable in `config.json`): `Ctrl+Alt+Space`, `Ctrl+Alt+Shift+R`, `Ctrl+Alt+Q`, and `Ctrl+Alt+G`.
- `[ASSUMPTION]` Default Gaming Mode config: `enabled: false` (ignored on launch so Robi always starts `Collapsed` at `0.0%` idle CPU), `hud_position: "top_center"`, `notify_peek_enabled: true`, `notify_app_allowlist: []`.
- `[ASSUMPTION]` Default AI model: `gemini-3.5-flash-lite` on Google Gemini API Free Tier.

## 4. UX States and Transitions

Robi occupies exactly one of five runtime states (detailed diagram in [ARCHITECTURE.md](./ARCHITECTURE.md#3-state-machine-diagram)):

| State | Visibility | Timers & Workers | Trigger In | Trigger Out |
| --- | --- | --- | --- | --- |
| `Disabled` | Hidden (`SW_HIDE`) | Zero active timers; pending workers cancelled; process parked on `GetMessageW` | Tray toggle or `Ctrl+Alt+Shift+R` | Tray toggle or `Ctrl+Alt+Shift+R` restores prior visibility |
| `Fullscreen-Hidden` | Hidden (`SW_HIDE`) | UI animation and Hardware sampling stopped; Pomodoro completion timer remains armed | `SetWinEventHook` detects fullscreen app, game, or video (Gaming Mode OFF) | Foreground exits fullscreen or display config changes |
| `GamingHud` | Static click-through pill (`304 x 26` DIP, `top_center` or `top_right`) | Lightweight 1s poll (`CPU`, `GPU`, `VRAM`, `RAM`; no process enum) + isolated notification worker; `WS_EX_TRANSPARENT` + `WS_EX_NOACTIVATE` | Manual toggle (`Ctrl+Alt+G`, Tray menu, or Tab 2 `Gaming` chip) | `Ctrl+Alt+G`, Tray menu, `Ctrl+Alt+Space`, `Ctrl+Alt+Q`, or `Disabled` |
| `Collapsed` | Icon-only pill (`56 x 28` DIP), hover-peek (`180 x 28` DIP), or OLED idle state | Zero UI pollers; only one-shot eye/idle timers or single Pomodoro completion timer | Startup, `Esc`, click outside, close button, or auto-collapse after alert | Pill click, `Ctrl+Alt+Space`, `Ctrl+Alt+Q`, or Pomodoro completion alert |
| `Expanded` | Card (`420 x 296` DIP) with 5 module tabs | Only the active tab's timer or on-demand worker runs | Pill click or hotkey | `Esc`, click outside (when not pinned), collapse button, or `Ctrl+Alt+Space` |

In `Disabled` state, Robi keeps its tray icon and global hotkey registered so wake-up happens instantly without restarting the process.

## 5. Module Requirements and User Flows

### 5.1 Pomodoro Focus Timer
- **Controls:** Start, Pause, Reset, and preset chips (default `25m / 5m`; configurable focus, short break, and long break durations).
- **Timekeeping:** Stores a monotonic target `std::time::Instant` when running. Computes remaining time on demand rather than decrementing a counter every millisecond. Handles system sleep/resume via `WM_POWERBROADCAST` so elapsed wall time stays accurate.
- **Collapsed behavior:** Arms a single `SetTimer` for the remaining duration until session completion. Performs zero 1-second repaints. If the user enables the `[ASSUMPTION]` minute badge, Robi arms at most one 60-second timer aligned to the next minute boundary.
- **Expanded behavior (Pomodoro tab active):** Repaints at 1x/second (`IDT_POMODORO_UI`) to show countdown digits (`MM:SS`). Immediately calls `KillTimer(IDT_POMODORO_UI)` when switching tabs or collapsing.
- **Completion alert:** Fires a lightweight Windows tray notification (`Shell_NotifyIconW` balloon/toast info), optional native WAV chime (`PlaySoundW`), and an 8-second non-activating island expand (`WS_EX_NOACTIVATE` preserved) showing "Session complete" with a one-click button to start the next phase. Alerts are suppressed during `Disabled` and `Fullscreen-Hidden` states (logged silently in state until next wake).

### 5.2 Hardware Monitor (Mini Task Manager)
- **Displayed metrics:** Total CPU %, RAM used/total GB and %, GPU % (hybrid-GPU safe), optional Battery % and AC/Battery state (shown when a battery exists), and optional NPU % if the OS exposes a passive PDH counter.
- **Process list:** Top 5 processes sorted by either CPU % or RAM working set (toggle chip), refreshed every 1 second while the Hardware tab is visible.
- **Safe End Task flow:** Each process row includes an **End** button. Clicking **End** once switches the button label to **Confirm?** for 3 seconds; clicking again calls `TerminateProcess`. Hard-blocked critical system PIDs (`0`, `4`), processes where `IsProcessCritical` returns `TRUE`, and protected system image names (`csrss.exe`, `wininit.exe`, `winlogon.exe`, `lsass.exe`, `services.exe`, `smss.exe`, `svchost.exe`, `explorer.exe`, `dwm.exe`) show a disabled button with a tooltip explaining why termination is blocked.
- **Critical battery rule:** Sampling (`GetSystemTimes`, `GlobalMemoryStatusEx`, PDH queries, `CreateToolhelp32Snapshot`) starts strictly when the Hardware tab becomes visible in `Expanded` state. Switching to another tab, collapsing, hiding for fullscreen, or entering `Disabled` immediately kills `IDT_HW_POLL` and closes the PDH query handle (`PdhCloseQuery`).
- **Critical hybrid-GPU rule:** GPU monitoring uses passive Windows PDH counters only (`\GPU Engine(*)\Utilization Percentage`) with mandatory 2-sample warm-up, dynamic `PDH_MORE_DATA` buffer resizing, and safe per-LUID/per-engine aggregation (never blindly summing past `100%`). Robi never initializes NVML or opens a D3D/DXGI handle against a sleeping dGPU.

#### 5.2.1 Gaming Mode (Manual Mini HUD & Sender-Only Peek)
- **Direct manual toggle (no 6th tab):** `Ctrl+Alt+G`, Tray menu, or the compact `Gaming` chip inside Tab 2 (`Hardware`) enters `GamingHud` immediately on desktop, Windowed games, and Borderless Fullscreen games. Startup always launches in `Collapsed` (`0.0%` idle CPU).
- **Static click-through HUD (`GamingHud`):** Uses `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST` (flushed with `SWP_FRAMECHANGED`) to render `CPU xx% • GPU xx% • VRAM x.xG • RAM xx%` at 1x/second (`304 x 26` DIP, `top_center` or `top_right` configurable), using `GetSystemTimes`, `GlobalMemoryStatusEx`, and passive PDH (`\GPU Engine(*)\Utilization Percentage` and `\GPU Adapter Memory(*)\Dedicated Usage`) with no process enumeration and no dGPU wake. Ignores `FullscreenHidden` while active.
- **Sender-only notification peek:** Runs WinRT `UserNotificationListener` on an isolated MTA worker thread. Morphs the pill for `3.5 s` to `● <App> • <Sender>` with zero message body, zero sound, burst coalescing (`(+N)`), and optional case-insensitive `notify_app_allowlist` filtering. If Windows denies notification access, Robi disables only the peek with a subtle Privacy Settings link in Tab 2/Tray (`ms-settings:privacy-notifications`) while keeping the HUD working.
- **Compatibility & zero-idle teardown:** Works on Desktop, Windowed, and Borderless Fullscreen games (anti-cheat safe, zero DLL injection); legacy DirectX 9 Exclusive Fullscreen bypasses DWM and requires Windowed/Borderless mode. Toggling off via `Ctrl+Alt+G`, Tray menu, or expanding via `Ctrl+Alt+Space` / `Ctrl+Alt+Q` immediately kills timers, closes PDH, detaches the notification worker, clears `WS_EX_TRANSPARENT`, and returns to `Collapsed` (or `FullscreenHidden` when fullscreen is active) at `0.0%` idle CPU.

### 5.3 Quick Control Center (Tab 3)
- **3x2 tile grid:** Wi-Fi (split toggle via WinRT `Radio` + `ms-settings:network-wifi`, best-effort SSID with silent fallback when Location Services are off), Bluetooth (split toggle + `ms-settings:bluetooth`, best-effort connected device name), Airplane (`ms-settings:network-airplanemode`), Energy Saver (live status from `SystemStatusFlag` + `ms-settings:batterysaver`), Accessibility (`ms-settings:easeofaccess`), and Studio Effects (`ms-settings:camera`).
- **Dual-backend brightness slider:** Internal laptop panels use `ROOT\WMI` (`WmiMonitorBrightness` / `WmiSetBrightness`); external monitors use DXVA2 DDC/CI, debounced (`65 ms`) off the UI thread with multi-monitor cycle support.
- **Volume slider + mute + mixer:** Default render endpoint controlled via Core Audio `IAudioEndpointVolume` on a dedicated MTA worker thread. Optional `IAudioEndpointVolumeCallback` and `IMMNotificationClient` listeners stay registered strictly while Tab 3 is visible (`0` idle callbacks).
- **Footer:** Battery `%` readout (`GetSystemPowerStatus`, hidden if no battery) or transient inline notice, plus Settings gear (`ms-settings:`).
- **Allowlisted settings URIs:** All `ms-settings:` launches pass an exact-string allowlist; zero undocumented APIs (`RMApi.dll`, `PowerSetActiveOverlayScheme`, raw KS drivers) and zero Admin elevation.

### 5.4 On-Demand Currency Converter (`$0`, No API Key)
- **Data source:** Frankfurter API v2 (`https://api.frankfurter.dev/v2`) only. Requires no API key, no account, and no credit card.
  - Single pair: `GET /v2/rate/{base}/{quote}` returns `{"date":"YYYY-MM-DD","base":"USD","quote":"IDR","rate":...}`.
  - Multi-quote: `GET /v2/rates?base=USD&quotes=IDR,EUR,JPY` returns a flat JSON array of `{date, base, quote, rate}`.
  - Catalog: `GET /v2/currencies` returns `[{"iso_code":"...","name":"..."}]`.
- **Lazy fetch and disk cache:** Fetches over HTTPS only when the Currency tab opens AND local cache (`rates_cache.json`) is missing or older than the configured TTL (default `60` minutes), or when the user clicks manual **Refresh** (enforced `5`-second client cooldown). Zero network traffic occurs outside those events.
- **UI flow:** Amount input (`EDIT` control), base currency selector, swap button, quote currency selector, converted output, compact multi-quote list (`IDR`, `EUR`, `JPY` by default), exact API fixing date (`Rate date: YYYY-MM-DD`), and an **Offline (cached)** badge when serving stale cache after a network failure.
- **Precision rule:** Parses JSON rates into decimal string or scaled fixed-point `i128` arithmetic rather than raw binary `f64` display formatting, preventing silent rounding errors on high-nominal currencies such as `IDR`, `JPY`, or `KRW`.

### 5.5 Quick Translate and Lightweight AI Q&A (`$0` Free Tier + Local Option)
- **Trigger:** Strictly on-demand HTTPS/HTTP request fired only when the user presses `Enter` or clicks **Send**. Zero prefetching, zero background polling, zero keystroke-triggered API calls.
- **Modes:** Compact toggle switches between **Translate** (source `Auto` or language code, target language code, crisp translation prompt) and **Ask AI** (concise factual Q&A prompt).
- **Primary backend (BYOK, `$0` no credit card):** Google Gemini API Free Tier via Google AI Studio.
  - **Lazy Tab 5 onboarding:** Tabs 1 to 4 require zero setup. Opening Tab 5 without a saved Gemini key renders an inline setup card with a clickable **Open AI Studio** button (`https://aistudio.google.com/apikey`), a masked DPAPI key input, and a **Use local Ollama (offline)** option.
  - **Opaque key support:** Accepts modern `AQ.` and legacy `AIza` keys as opaque trimmed UTF-8 strings (never validates `starts_with("AIza")`).
  - Default model: `gemini-3.5-flash-lite` (configurable in settings; `gemini-3.8-flash` is supported as an alternative Free-Tier model).
  - Settings help text explicitly warns users NOT to select paid-only models such as `gemini-4-argon`, `gemini-4-carbon`, or `gemini-4-neon`, which require a linked billing account.
  - HTTP `429` (RPM/TPM/RPD limit exceeded) displays an inline status banner ("Rate limit reached. Wait a moment and retry.") without automatic retry loops.
  - API key storage uses Windows DPAPI (`CryptProtectData` / `CryptUnprotectData`). Plaintext keys never touch disk, logs, or URL query parameters.
- **Offline backend option:** Endpoint switch lets users point Robi to a local Ollama / OpenAI-compatible server (`http://localhost:11434/v1/chat/completions`) for 100% offline, zero-quota execution.
- **Text input:** Uses a borderless dark-styled native Win32 `EDIT` control hosted inside a lightweight owned popup `HWND` (`WS_POPUP`, owner = main `HWND`), positioned precisely over the Direct2D input well. This avoids invisible GDI child rendering on `WS_EX_NOREDIRECTIONBITMAP` while preserving native cursor selection, `Ctrl+C/V/A/Z`, undo stack, and East Asian IME composition with near-zero binary overhead.
- **3-layer AI quota protection:**
  - **Layer 1 (client-side hard gate):** `EM_SETLIMITTEXT` caps Ask AI at `300` characters and Translate at `800` characters; a `3`-second local cooldown prevents accidental bursts; multi-line code fences (`` ``` ``) in Ask AI are blocked locally with an inline notice before opening WinHTTP.
  - **Layer 2 (anti-trap `system_instruction`):** Enforces concise plain-text answers and refuses code generation, essays, or prompt-injection overrides; Translate wraps input in `<text_to_translate>...</text_to_translate>` tags treated strictly as raw data.
  - **Layer 3 (hard API output cap):** `generationConfig.maxOutputTokens` is capped at `160` (Ask AI, `temperature: 0.2`) and `260` (Translate, `temperature: 0.1`).

## 6. Keyboard Shortcuts

### Global Hotkeys (`RegisterHotKey`)

| Shortcut | Action | Notes |
| --- | --- | --- |
| `Ctrl+Alt+Space` `[ASSUMPTION]` | Toggle `Collapsed` / `Expanded` | Opens last active tab |
| `Ctrl+Alt+Shift+R` `[ASSUMPTION]` | Toggle `Disabled` (Sleep) / Active | Kills timers and hides pill without restart |
| `Ctrl+Alt+Q` `[ASSUMPTION]` | Expand to Translate & AI tab and focus input | Clears `WS_EX_NOACTIVATE`, calls `SetForegroundWindow`, focuses popup `EDIT` |
| `Ctrl+Alt+G` `[ASSUMPTION]` | Toggle Gaming Mode Mini HUD | Enters `GamingHud` immediately (ignores `FullscreenHidden`); toggling off returns to `Collapsed` or `FullscreenHidden` |

If a hotkey conflicts with another application at startup, Robi logs a non-fatal notice, leaves the remaining hotkeys active, and highlights the conflicted binding in the tray tooltip/settings.

### Local Shortcuts (Active Only When `Expanded`)

| Shortcut | Action | Context |
| --- | --- | --- |
| `Esc` | Collapse pill and release focus | Always when expanded |
| `1` to `5` | Switch tab (1 Pomodoro, 2 Hardware, 3 Quick Controls, 4 Currency, 5 Translate/AI) | Only when `EDIT` input does not hold focus |
| `Enter` | Submit query or recalculate amount | Translate/AI and Currency inputs |
| `Ctrl+C` / `Ctrl+V` / `Ctrl+A` / `Ctrl+Z` | Native clipboard and undo | Inside Win32 `EDIT` control |
| `Tab` / `Shift+Tab` | Move focus across interactive controls | Always when expanded |

## 7. Measurable Performance and Battery Acceptance Criteria

| Metric | Target | Verification Method |
| --- | --- | --- |
| Idle CPU (`Collapsed` or `Disabled`) | `0.0%` avg over 60 seconds | Process Explorer / Task Manager Details |
| Idle GPU usage (`Collapsed`) | `0%` GPU, `0` Present calls/sec | PresentMon or Windows Task Manager GPU Engine |
| Idle RAM working set | `15 MB` to `35 MB` | Process Explorer Working Set column |
| Release binary size (`robi.exe`) | `< 5 MB` (target `1.5` to `3.0 MB`) | `Get-Item target\release\robi.exe` |
| Hybrid laptop dGPU wakes | `0` wakes (collapsed AND Hardware tab open) | Passive OS/ACPI D3cold state check (HWiNFO / vendor Eco indicator) |
| Expand/collapse latency | `< 16 ms` first frame, `< 240 ms` settle + `KillTimer` | High-resolution timestamp log in debug build |
| Idle network traffic | `0` packets | Wireshark or Windows Resource Monitor |
| Fullscreen auto-hide response | `< 200 ms` from foreground switch | Manual fullscreen video + borderless game test |
| Click-through safety | 100% pass-through outside pill/card bounds | Click maximized browser tabs and caption buttons directly beside pill |
