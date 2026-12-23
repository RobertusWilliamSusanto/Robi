# Implementation Roadmap: Robi

Robi follows a 5-phase build order that proves `0.0%` idle CPU and click-through safety in Phase 1 before adding feature modules. Do not advance to the next phase until every exit verification step passes.

Related specifications: [PRD.md](./PRD.md), [DESIGN.md](./DESIGN.md), [ARCHITECTURE.md](./ARCHITECTURE.md), [WINDOWS_API_SPEC.md](./WINDOWS_API_SPEC.md), and [AGENTS.md](../AGENTS.md).

## Phase 1: Core Shell, Tray, Hotkey, Fullscreen Hook, and 0% Idle Proof

### Scope
- Initialize `Cargo.toml` with minimal dependencies (`windows` `0.101` with Phase 1 feature flags only, `serde`, `serde_json` with `raw_value`), plus static CRT config on MSVC (`+crt-static`).
- Implement single-instance mutex (`CreateMutexW`), `PerMonitorV2` DPI manifest + startup call, and blocking `GetMessageW` event loop.
- Build RAII guards (`src/win32/guards.rs`) and `RobiError`.
- Build low-power Direct3D 11 (`DXGI_GPU_PREFERENCE_MINIMUM_POWER` + WARP fallback) -> Direct2D -> DirectWrite -> DirectComposition renderer with unified anti-aliased rounded dark glass (`rgba(16, 16, 20, 0.90)` + `1px` specular stroke `rgba(255, 255, 255, 0.14)`), fixed expanded swap chain, and device-lost recovery.
- Implement `WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW` main window (no `SetWindowRgn`, no `DWMSBT_TRANSIENTWINDOW`, no `DWMWCP_ROUND`). Keep `WS_EX_NOACTIVATE` when collapsed; clear `WS_EX_NOACTIVATE` and call `SetForegroundWindow` when expanding via hotkey or explicit click so `Esc`, `1` to `5`, and `Tab` work reliably.
- Add System Tray icon (`Shell_NotifyIconW`) with context menu (Expand/Collapse, Disable/Sleep, Exit), Global Hotkeys (`RegisterHotKey`), and `Disabled` sleep state (`ShowWindow(SW_HIDE)`, kill all timers).
- Add event-driven fullscreen auto-hide (`SetWinEventHook` + `SHQueryUserNotificationState` + borderless rect check).
- Add cubic-out expand/collapse animation driven by `IDCompositionRectangleClip` (zero `SetWindowPos`/`ResizeBuffers` per tick) with temporary `SetTimer` and mandatory `KillTimer` cutoff, shrinking `HWND` once to `180 x 28` DIP on collapse settle (plus `SPI_GETCLIENTAREAANIMATION` reduced-motion instant snap).

### Exit Verification
1. **Idle CPU proof:** Run `robi.exe` collapsed for 60 seconds. Confirm **Process Explorer** reports `0.00%` average CPU (0 context-switch churn while idle).
2. **Idle GPU proof:** Confirm Windows Task Manager GPU Engine (or PresentMon) reports `0%` GPU and `0` Present calls/sec while collapsed.
3. **Click-through proof:** Maximize Chrome/Edge. Click directly on browser tabs, tab close buttons, and window caption controls adjacent to the rounded pill corners; confirm every click lands on the browser.
4. **Fullscreen auto-hide proof:** Enter fullscreen YouTube in a browser AND a borderless fullscreen app/game; confirm the pill hides within `200 ms` and reappears on exit.
5. **Instant sleep/wake proof:** Press `Ctrl+Alt+Shift+R`; confirm the pill disappears immediately, zero active timers remain, and pressing again restores the pill instantly with the same PID.
6. **Build gates:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass cleanly.

## Phase 2: Pomodoro Focus Timer and Dual-Backend Brightness Control

### Scope
- Implement `Instant`-based Pomodoro state machine (Focus / Short Break / Long Break, Start / Pause / Reset, presets `25/5`, `50/10`, `15/3`).
- Arm a single wake timer for completion while collapsed (zero 1-second repaints); arm `IDT_POMODORO_UI` (1x/sec) only while Expanded on Tab 1 and kill it on exit.
- Add completion notification (`Shell_NotifyIconW` balloon), optional `PlaySoundW` chime, and 8-second auto-expand (suppressed in `Disabled` and `Fullscreen-Hidden`).
- Handle `WM_POWERBROADCAST` resume events to recompute remaining time accurately after laptop sleep.
- Implement `QueryDisplayConfig` + `DisplayConfigGetDeviceInfo(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME)` monitor output detection mapping `MONITORINFOEXW.szDevice` (`INTERNAL`/`EMBEDDED`/`LVDS` -> WMI; external -> DDC/CI).
- Build reusable COM MTA brightness worker thread with `65 ms` drag debounce, `ROOT\WMI` (`WmiMonitorBrightness`, `WmiSetBrightness` via `ExecMethod` on instance `__RELPATH`), and DXVA2 (`GetMonitorBrightness`, `SetMonitorBrightness`, `PhysicalMonitorsGuard`).
- Implement multi-monitor cycle chip and graceful error banner for non-DDC displays.

### Exit Verification
1. **Collapsed Pomodoro idle check:** Start a 25-minute session and collapse the pill. Verify `0.0%` CPU in Process Explorer over 60 seconds (zero 1-second repaints).
2. **Sleep/resume accuracy:** Start a 5-minute timer, put Windows to sleep for 60 seconds, wake, and confirm remaining time reflects wall-clock elapsed time.
3. **Dual-backend brightness check:** Drag the slider on an internal laptop panel (verifying `WMI` badge and smooth luminance change) and on an external HDMI/DP monitor (verifying `DDC` badge). Confirm UI animations/clicks never freeze during slow DDC writes.
4. **Unsupported display check:** Test on a monitor with DDC/CI disabled (or virtual/RDP display) and verify the slider disables with the inline guidance message instead of crashing.
5. **Timer teardown check:** Confirm `IDT_POMODORO_UI` is killed immediately on tab switch and collapse.

## Phase 3: Hybrid-GPU-Safe Hardware Monitor (Mini Task Manager)

### Scope
- Implement Tab 2 lifecycle: start `IDT_HW_POLL` (1x/sec) and open PDH query strictly on tab entry; kill timer, signal worker cancel, and drop `PdhQueryGuard` (`PdhCloseQuery`) immediately on tab exit, collapse, fullscreen hide, or sleep.
- Implement CPU % (`GetSystemTimes` delta), RAM (`GlobalMemoryStatusEx`), passive PDH GPU % (`\GPU Engine(*)\Utilization Percentage` with mandatory 2-sample warm-up, `PDH_MORE_DATA` dynamic buffer resize, and safe per-LUID/engine aggregation), optional Battery (`GetSystemPowerStatus`), and best-effort NPU PDH counter.
- Implement Top 5 processes list (`CreateToolhelp32Snapshot` + `GetProcessTimes` + `K32GetProcessMemoryInfo`) with CPU / RAM sort toggle.
- Implement safe **End Task** with 2-step **End** -> **Confirm?** (3-second timeout), PID `0`/`4`/self exclusion, hard-blocked critical process list, and `IsProcessCritical` check.

### Exit Verification
1. **Hybrid-GPU dGPU sleep test:** On a hybrid laptop in Eco / iGPU-only mode (confirming dGPU is in D3cold via HWiNFO or Task Manager/Power state), run `robi.exe` collapsed AND open the Hardware tab for 60 seconds. Confirm `0` dGPU wakes occur. (Do NOT launch `nvidia-smi` repeatedly during the check itself, since `nvidia-smi` can wake the dGPU on some drivers; inspect OS/ACPI power state or vendor Eco-mode indicator.)
2. **Teardown & handle leak test:** Open and close the Hardware tab 20 times in a row. Check **Process Explorer** handle count and confirm handles return to baseline (confirming `PdhCloseQuery` and `CloseHandle` execute on every exit).
3. **Zero background sampling proof:** Switch from Hardware tab to Pomodoro tab and confirm Process Explorer shows `0.0%` idle CPU again after collapsing.
4. **Safe End Task guardrail test:** Attempt to terminate `explorer.exe` and `csrss.exe` (buttons must stay disabled). Launch `notepad.exe`, click **End** once (turns to **Confirm?**; wait 4 seconds to verify revert), then click **End** -> **Confirm?** and verify `notepad.exe` closes cleanly.

## Phase 4: Frankfurter v2 Currency, Quick Translate, and Gemini Free Tier Q&A

### Scope
- Implement native `WinHTTP` client (`src/win32/http_winhttp.rs`) with explicit timeouts and cancellation check.
- Build Currency Converter (`src/modules/currency.rs`) using Frankfurter API v2 (`https://api.frankfurter.dev/v2/rates`, `/v2/rate/{base}/{quote}`, `/v2/currencies`) with `serde_json::value::RawValue` exact fixed-point `i128` parsing (no `f64` rounding drift), 60-minute disk cache (`rates_cache.json`), atomic `MoveFileExW` writes, 5-second manual Refresh cooldown, exact `date` display, and offline fallback badge.
- Build dark-styled native Win32 `EDIT` inside a lightweight owned popup `HWND` (`WS_POPUP`, owner = main `HWND`, never attached directly to `WS_EX_NOREDIRECTIONBITMAP`) with clipboard shortcuts, undo stack, and IME composition support.
- Build DPAPI secret storage (`src/win32/dpapi.rs`) encrypting Gemini API keys with `CryptProtectData` (`CRYPTPROTECT_UI_FORBIDDEN` + entropy `"Robi.GeminiKey.v1"`) into Base64 in `config.json`.
- Build Quick Translate & AI Q&A (`src/modules/ai_translate.rs`) with 3-layer quota protection (`EM_SETLIMITTEXT` 300/800 chars + 3s cooldown + local code-fence block, anti-trap `system_instruction` with `<text_to_translate>` tags, and `maxOutputTokens` 160/260):
  - Primary BYOK backend: Google Gemini API Free Tier (`gemini-3.5-flash-lite` default, `gemini-3.8-flash` optional, warning against paid-only models like `gemini-4-argon`, `gemini-4-carbon`, `gemini-4-neon`), key sent in `x-goog-api-key` header only.
  - HTTP `429` inline banner with zero retry storms.
  - Optional local Ollama / OpenAI-compatible backend (`http://localhost:11434/v1/chat/completions`).
- Unit tests for fixed-point decimal conversion, TTL cache expiry, JSON response parsing (Frankfurter v2, Gemini, Ollama), DPAPI round-trip, and hotkey string parsing.

### Exit Verification
1. **Zero idle network traffic:** Capture traffic in Wireshark or Windows Resource Monitor for 60 seconds at idle and on non-network tabs; confirm `0` packets emitted by `robi.exe`.
2. **Cache TTL verification:** Open Currency tab (1 HTTPS request to `api.frankfurter.dev/v2`), close and reopen within 60 minutes (confirm `0` HTTPS requests), verify exact `date` matches API payload.
3. **Offline fallback test:** Enable Airplane Mode or disconnect Wi-Fi, reopen Currency tab after expiring `fetched_at_unix` in `rates_cache.json`, and verify cached rates display with the **Offline (cached)** badge.
4. **DPAPI security audit:** Save a test Gemini key, inspect `config.json`, confirm no plaintext key substring exists anywhere on disk, and verify HTTP request sends `x-goog-api-key` header (not `?key=` query string).
5. **Rate-limit handling test:** Simulate HTTP `429` (mock response test or rapid hits) and verify clean inline banner with zero retry loops.
6. **Input & IME check:** Verify `Ctrl+C`, `Ctrl+V`, `Ctrl+A`, `Ctrl+Z`, and Windows IME composition (Japanese/Chinese/emoji) work inside the `EDIT` control.
7. **Ollama offline test:** Switch provider to `ollama` with local server running and confirm Q&A works offline with no API key.

## Phase 5: Polish, Memory/Power Profiling, and GitHub Release `.exe`

### Scope
- Finalize OLED-safe idle modes (`compact`, `hairline`, `auto_hide`) and optional horizontal pixel shift.
- Add portable mode detection (`robi.portable` marker file switching to `./data/`).
- Tune Cargo release profile for minimal binary size (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`).
- Add optional `autostart_enabled` writing to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (never requiring Administrator elevation).
- Set up `.github/workflows/ci.yml` running `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and tagged GitHub Release build producing `robi.exe` + `robi-x86_64-windows-sha256.txt`.
- Write concise end-user `README.md` with SmartScreen first-run instructions ("More info" -> "Run anyway"), SHA-256 verification command, and `$0` Gemini AI Studio key setup steps.

### Exit Verification
1. **Binary size check:** Confirm `target\release\robi.exe` is `< 5 MB` (target `1.5 MB` to `3.0 MB`).
2. **RAM footprint check:** Measure Working Set across 30 minutes of mixed use and return to `Collapsed`; confirm `15 MB` to `35 MB`.
3. **Power impact check:** Confirm Windows Task Manager Power Usage column reports **Very low** while collapsed and run `powercfg /energy` verifying no timer resolution requests (`timeBeginPeriod`) are held by `robi.exe`.
4. **Clean-machine SmartScreen test:** Download the unsigned release `robi.exe` from GitHub Releases onto a clean Windows 10 (2004+) or Windows 11 VM/account. Verify SHA-256 checksum matches, confirm SmartScreen prompt appears as documented, complete **More info** -> **Run anyway**, and verify startup without missing DLL errors (no MSVC runtime surprises; verify static CRT linkage if needed).
