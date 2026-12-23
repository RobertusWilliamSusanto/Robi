# AGENTS.md: Robi Engineering Manual

Robi (`robi.exe`) is a native Rust Dynamic Island utility for Windows 10 (2004+) and Windows 11 x64. Prioritize `$0` budget compliance, `0.0%` idle CPU, battery preservation, and minimal binary size (`< 5 MB`) on every change.

## 1. Authoritative Documentation Map

Read the relevant spec before changing code:
- [docs/PRD.md](./docs/PRD.md): Scope, non-goals, UX states, keyboard shortcuts, and acceptance metrics.
- [docs/DESIGN.md](./docs/DESIGN.md): Visual tokens, Win11 Acrylic / Win10 fallback, OLED idle modes, dimensions, motion curves, and wireframes.
- [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md): Layering, thread model, state machine, DirectComposition pipeline, `EDIT` input design, JSON schemas, DPAPI flow, and `src/` layout.
- [docs/WINDOWS_API_SPEC.md](./docs/WINDOWS_API_SPEC.md): Exact Win32/COM/WMI/DXVA2 APIs, `windows` crate feature flags, click-through rules, hybrid-GPU rules, Frankfurter v2, Gemini Free Tier, and Ollama endpoints.
- [docs/ROADMAP.md](./docs/ROADMAP.md): 5-phase build plan and exact verification steps.

## 2. Standard Commands (PowerShell)

Run these commands from the repository root once `Cargo.toml` is created in Phase 1:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
Get-Item target\release\robi.exe | Select-Object Name, Length
```

Verify `target\release\robi.exe` stays strictly under `5,242,880` bytes (5 MB).

## 3. `unsafe` Win32 Wrapper and RAII Conventions

- **Isolate FFI:** Put every `unsafe` Win32/COM/WMI/DXVA2 call inside `src/win32/` wrappers. Every `unsafe` block requires a `// SAFETY:` comment explaining pointer validity, thread apartment, and lifetime invariants.
- **No panics across FFI:** Never call `.unwrap()`, `.expect()`, or `panic!()` inside `extern "system" fn wndproc`, `win_event_proc`, or worker threads handling OS errors. Return `Result<T, RobiError>` and degrade gracefully.
- **Mandatory RAII guards (`src/win32/guards.rs`):** Wrap every raw handle immediately upon creation:
  - `OwnedHandle` -> `CloseHandle`
  - `OwnedHwnd` -> `DestroyWindow`
  - `OwnedHicon` -> `DestroyIcon`
  - `OwnedHmenu` -> `DestroyMenu`
  - `OwnedHkey` -> `RegCloseKey`
  - `OwnedHfont` / `OwnedHbrush` / `OwnedHbitmap` -> `DeleteObject`
  - `OwnedWinEventHook` -> `UnhookWinEvent`
  - `OwnedVariant` -> `VariantClear`
  - `PhysicalMonitorsGuard` -> `DestroyPhysicalMonitors`
  - `PdhQueryGuard` -> `PdhCloseQuery`
  - `WinHttpHandle` -> `WinHttpCloseHandle`
  - `WlanHandleGuard` -> `WlanCloseHandle`
  - `WlanMemoryGuard` -> `WlanFreeMemory`
  - `BtFindGuard` -> `BluetoothFindDeviceClose`
  - `DpapiBlob` -> volatile zeroize bytes + `LocalFree`
  - `ComGuard` -> `CoUninitialize`
- **DirectComposition window rules:** Use `WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`. Do NOT use `SetWindowRgn`, `DWMSBT_TRANSIENTWINDOW`, or `DWMWCP_ROUND`. Host Win32 `EDIT` controls inside an owned `WS_POPUP` window (never as a direct child of `WS_EX_NOREDIRECTIONBITMAP`). Animate via `IDCompositionRectangleClip` without resizing the swap chain per tick; shrink `HWND` once on collapse settle.

## 4. Non-Negotiable Invariants

- **Zero-idle CPU:** Main UI thread runs a blocking `GetMessageW` loop. Call `KillTimer` immediately when animations settle (`|current - target| < 0.5 DIP` or `t >= duration`) and when exiting active tabs.
- **Zero background polling:** Hardware Monitor (`GetSystemTimes`, `GlobalMemoryStatusEx`, PDH, `CreateToolhelp32Snapshot`) runs ONLY while Tab 2 is actively visible. Quick Controls radios/WLAN/Core Audio callbacks run ONLY while Tab 3 is actively visible (zero periodic timers). Currency fetches only on tab open past 60m TTL or manual Refresh. AI/Translate fetches only on `Enter`/Send.
- **Hybrid-GPU safety:** Create D3D11 with `DXGI_GPU_PREFERENCE_MINIMUM_POWER` (fallback `D3D_DRIVER_TYPE_WARP`). Query GPU utilization exclusively via passive PDH counters (`\GPU Engine(*)\Utilization Percentage`).
- **Quick Controls & dual-backend brightness:** Route internal laptop panels to `ROOT\WMI` (`WmiSetBrightness`) and external monitors to DXVA2 (`SetMonitorBrightness`), always debounced (`65 ms`) on an off-UI worker thread. Use official WinRT `Windows.Devices.Radios.Radio`, WLAN API, and Core Audio (`IAudioEndpointVolume`) with exact-allowlisted `ms-settings:` URIs and zero undocumented APIs.
- **Zero-budget APIs & quota guardrails:** Use Frankfurter API v2 (`https://api.frankfurter.dev/v2`) parsed via `serde_json::value::RawValue` for currency, Gemini API Free Tier (`gemini-3.5-flash-lite` default) via `x-goog-api-key` header with 3-layer quota/anti-trap guardrails for AI/Translate, and optional local Ollama (`http://localhost:11434/v1/chat/completions`).
- **Binary & CRT safety:** Keep release profile (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`) with static CRT on MSVC (`+crt-static`) and zero panics across `extern "system"` boundaries.
- **Security:** Encrypt API keys via Windows DPAPI (`CRYPTPROTECT_UI_FORBIDDEN`). Block critical system PIDs/processes (`IsProcessCritical` + hard blocklist) and require 2-step confirmation for End Task.

## 5. Three-Tier Boundaries

### Always
- Wrap new OS handles in RAII guards with `// SAFETY:` comments.
- Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` before completing any coding task.
- Update [docs/WINDOWS_API_SPEC.md](./docs/WINDOWS_API_SPEC.md) whenever adding or removing `windows` crate feature flags.
- Verify timer teardown and `0.0%` idle CPU after modifying window, animation, or module code.

### Ask First
- Adding any crate dependency beyond `windows`, `serde`, and `serde_json`.
- Making breaking changes to `config.json` or `rates_cache.json` schemas.
- Changing default global hotkeys or the default Gemini model.
- Adding modules beyond the 5 scoped modules (Pomodoro, Hardware, Quick Controls, Currency, Translate/AI).

### Never
- Introduce Electron, Tauri, WebView2, Chromium, `tokio`, `reqwest`, `rustls`, or `openssl`.
- Use a `PeekMessageW` busy loop or continuous 60 FPS render loop.
- Initialize NVML, CUDA, or high-performance DXGI adapters that wake sleeping dGPUs.
- Store plaintext API keys on disk, in logs, or in URL query strings.
- Call deprecated Frankfurter `/v1/latest`.
- Default the AI model to paid-only models (`gemini-4-argon`, `gemini-4-carbon`, `gemini-4-neon`).
- Bypass End Task critical process protections.
- Leave unresolved placeholder markers in documentation.
