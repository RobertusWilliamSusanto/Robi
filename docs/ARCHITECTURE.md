# Architecture Specification: Robi

Robi is a single-process, native Rust desktop utility built directly on Win32, Direct2D, DirectWrite, DirectComposition, and WinHTTP. Zero browser engines, zero async runtimes, and zero background polling keep idle CPU at `0.0%` and release binary size below `5 MB`.

Related specifications: [PRD.md](./PRD.md), [DESIGN.md](./DESIGN.md), [WINDOWS_API_SPEC.md](./WINDOWS_API_SPEC.md), [ROADMAP.md](./ROADMAP.md), and [AGENTS.md](../AGENTS.md).

## 1. Component Architecture and Dependency Policy

Robi separates UI orchestration, GPU rendering, module logic, and OS integrations into four layers:

1. **UI Shell:** Top-level `HWND`, blocking `GetMessageW` event loop, system tray icon (`Shell_NotifyIconW`), global hotkeys (`RegisterHotKey`), event-driven fullscreen hook (`SetWinEventHook`), and spring/easing animation controller.
2. **Render Engine:** Low-power Direct3D 11 device, Direct2D device context, DirectWrite text/layout factory, DirectComposition visual tree, and theme token resolver (Win11 Acrylic / Win10 translucent fallback).
3. **Module Controllers:** Self-contained state machines for the 6 UI tabs (`pomodoro`, `hardware`, `quick_controls` + `brightness`, `currency`, `ai_translate`, `notes`) plus `gaming`, `lyrics`, and `updater`.
4. **Platform Services:** Native `WinHTTP` client, atomic disk storage (`config.json` and `rates_cache.json`), and Windows DPAPI secret encryption (`CryptProtectData` / `CryptUnprotectData`).

### Zero-Bloat Dependency Policy
Keep `Cargo.toml` minimal when Phase 1 begins:
- `windows`: Official Microsoft Win32/COM bindings (strictly feature-gated per [WINDOWS_API_SPEC.md](./WINDOWS_API_SPEC.md)).
- `serde` + `serde_json` (`features = ["raw_value"]`): Config, cache, Frankfurter v2 exact decimal parsing via `RawValue`, Gemini, and Ollama JSON serialization.

Banned dependencies: `tokio`, `reqwest`, `hyper`, `rustls`, `openssl`, `winit`, `egui`, `iced`, `tauri`, `webview2-com`, and `nvml-wrapper`. Native `WinHTTP` provides TLS 1.3 through Windows Schannel, respects system proxies, and adds roughly `0 KB` to `robi.exe`.

## 2. Thread Model and IPC Protocol

### Main UI Thread (COM STA)
- Runs a strict blocking message loop: `while GetMessageW(&mut msg, None, 0, 0).as_bool() { let _ = TranslateMessage(&msg); DispatchMessageW(&msg); }`.
- `PeekMessageW` busy loops are banned. When idle, the kernel suspends the UI thread with `0.0%` CPU usage.
- Owns the main `HWND` (`WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`), the decoupled owned popup `HWND` hosting `EDIT` (shown only on Tab 4/5), Direct2D/DirectComposition resources, all `SetTimer` handles, and `SetWinEventHook` callbacks.
- Never performs HTTP requests, WMI calls, DDC/CI writes, PDH queries, or process snapshots synchronously.

### On-Demand Worker Threads
- Spawned with `std::thread::spawn` strictly on user intent or visible-tab demand.
- Every worker receives a shared cancellation flag (`Arc<AtomicBool>`) and a monotonically increasing request `generation: u64` so stale responses are dropped cleanly after tab switches or `Disabled` mode entry.
- **Brightness worker (COM MTA):** Single reusable worker spawned when the Brightness tab opens and torn down on collapse (or after 30 seconds idle). Parks on an `std::sync::mpsc::Receiver` (`0.0%` CPU) so repeated debounced slider commits reuse the initialized `ROOT\WMI` connection without paying COM setup latency on each drag.
- **Hardware worker:** Active strictly while `Expanded` on the Hardware tab or during `GamingHud`. In Tab 2 it wakes on `IDT_HW_POLL` (1x/second) to run full snapshot collection off the UI thread. In `GamingHud` it runs a lightweight `GamingSample` mode (`GetSystemTimes` + PDH `GPU Engine` + `GPU Adapter Memory` + `GlobalMemoryStatusEx` only; skips `CreateToolhelp32Snapshot` process enumeration). It releases `PdhCloseQuery` immediately upon exit.
- **Gaming Notification worker (COM MTA):** Isolated dedicated MTA worker thread for `UserNotificationListener` (`NotificationChanged` first, falling back to `GetNotificationsAsync(Toast)` ID-diff on `0x80070490`) so notification RPCs never block the PDH hardware worker tick. Active strictly during `GamingHud`; torn down immediately on `GamingHud` exit, Gaming Mode OFF, `Disabled`, or `WM_POWERBROADCAST` suspend.
- **SMTC Media worker (COM MTA):** Isolated MTA worker running `GlobalSystemMediaTransportControlsSessionManager::RequestAsync()` with RAII unsubscription guards for `CurrentSessionChanged`, `MediaPropertiesChanged`, `PlaybackInfoChanged`, and `TimelinePropertiesChanged`. Parks on `mpsc::Receiver::recv()` (`0.0%` CPU) and tears down when Lyrics is OFF, `Disabled`, suspended, or exiting.
- **One-shot workers:** Currency, AI/Translate, Notes Summarize, LRCLIB Lyrics fetch (cancellation checked before each fallback HTTP request), and Update Checker (skipped under `--sleep` or `Disabled`). Each thread exits immediately after posting its result.

Additional timers:
- `IDT_GAMING_NOTIF_REVERT` (`11`, one-shot `3500 ms` to revert sender-only peek text).
- `IDT_NOTES_AUTOSAVE` (`12`, one-shot `800 ms` debounced note write, killed immediately on fire).
- `IDT_LYRICS_DEBOUNCE` (`13`, one-shot `500 ms` track-change debounce/dedup).
- `IDT_LYRICS_TICK` (`14`, `250 ms` line-advance tick active strictly while `Collapsed`, `Playing`, and synced lines are loaded).

### Worker-to-UI Communication
Workers never mutate UI state directly. They push typed `WorkerEvent` enums into a shared `Arc<Mutex<VecDeque<WorkerEvent>>>` and signal the UI thread with `PostMessageW(hwnd, WM_APP_WORKER_EVENT, 0, 0)`. The UI thread drains the queue inside `wndproc`, discards events with outdated `generation` IDs, marks `state.is_dirty = true`, and paints once.

| Custom Message | Constant | Purpose |
| --- | --- | --- |
| `WM_APP_TRAY` | `WM_APP + 1` | Tray icon click, double-click, and context menu callback |
| `WM_APP_FULLSCREEN_CHECK` | `WM_APP + 2` | Coalesced fullscreen re-evaluation from `SetWinEventHook` |
| `WM_APP_WORKER_EVENT` | `WM_APP + 3` | Wake main thread to drain `VecDeque<WorkerEvent>` |
| `WM_APP_EDIT_SUBMIT` | `WM_APP + 4` | Single-line `EDIT` Enter submit notification |
| `WM_APP_EDIT_ESCAPE` | `WM_APP + 5` | Owned `EDIT` Escape collapse notification |
| `WM_APP_EDIT_CHANGED` | `WM_APP + 6` | `EN_CHANGE` notification (suppressed during programmatic updates) |
| `WM_APP_EDIT_FOCUS_LOST` | `WM_APP + 7` | Owned popup `EDIT` focus lost outside main window |

## 3. State Machine Diagram

```mermaid
stateDiagram-v2
    [*] --> Collapsed : Startup (normal)
    [*] --> Disabled : Startup (--sleep flag)

    Collapsed --> AnimatingExpand : Pill click / Hotkey / Pomodoro alert
    AnimatingExpand --> Expanded : Easing settled (KillTimer)
    Expanded --> AnimatingCollapse : Esc / Outside click / Hotkey / Alert timeout
    AnimatingCollapse --> Collapsed : Easing settled (KillTimer)

    Collapsed --> FullscreenHidden : SetWinEventHook (fullscreen)
    Expanded --> FullscreenHidden : SetWinEventHook (fullscreen)
    AnimatingExpand --> FullscreenHidden : SetWinEventHook (fullscreen)
    FullscreenHidden --> Collapsed : Foreground exited fullscreen

    Collapsed --> GamingHud : Ctrl+Alt+G / Tray toggle
    Expanded --> GamingHud : Ctrl+Alt+G / Tray / Tab 2 Gaming chip
    FullscreenHidden --> GamingHud : Ctrl+Alt+G / Tray toggle
    Disabled --> GamingHud : Ctrl+Alt+G / Tray toggle
    GamingHud --> Collapsed : Ctrl+Alt+G / Tray (desktop)
    GamingHud --> FullscreenHidden : Ctrl+Alt+G / Tray (fullscreen)
    GamingHud --> Expanded : Ctrl+Alt+Space / Ctrl+Alt+Q / Tray click
    GamingHud --> Disabled : Tray Sleep / Ctrl+Alt+Shift+R

    Collapsed --> Disabled : Tray toggle / Ctrl+Alt+Shift+R
    Expanded --> Disabled : Tray toggle / Ctrl+Alt+Shift+R / Sleep icon
    FullscreenHidden --> Disabled : Tray toggle / Ctrl+Alt+Shift+R
    Disabled --> Collapsed : Tray toggle / Ctrl+Alt+Shift+R (instant wake)

    state Expanded {
        [*] --> Pomodoro
        Pomodoro --> Hardware : Tab 2 (open PDH + start 1s poll)
        Hardware --> Pomodoro : Tab 1 (close PDH + KillTimer)
        Hardware --> Brightness : Tab 3 (close PDH + KillTimer)
        Brightness --> Currency : Tab 4 (lazy cache check)
        Currency --> TranslateAI : Tab 5 (show EDIT)
        TranslateAI --> Notes : Tab 6 (show multiline EDIT)
        Notes --> Pomodoro : Tab 1 (flush & hide EDIT)
    }
```

Transition invariant: entering `Disabled` calls `ShowWindow(SW_HIDE)`, kills all active timers (`IDT_ANIMATION`, `IDT_HW_POLL`, `IDT_POMODORO_UI`, `IDT_BRIGHTNESS_DEBOUNCE`, `IDT_GAMING_NOTIF_REVERT`, `IDT_NOTES_AUTOSAVE`, `IDT_LYRICS_DEBOUNCE`, `IDT_LYRICS_TICK`), flushes dirty notes, closes PDH, detaches the notification and SMTC workers, clears `WS_EX_TRANSPARENT` with `SWP_FRAMECHANGED`, sets cancellation flags to `true`, and parks on `GetMessageW`. `GamingHud` ignores `FullscreenHidden` transitions while active, and startup always lands in `Collapsed` (`gaming.enabled` is not auto-activated on launch).

## 4. Direct2D + DirectWrite + DirectComposition Pipeline

### Low-Power Adapter Selection (Hybrid-GPU Safe)
Before creating any D3D11 device, enumerate adapters via `IDXGIFactory6::EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_MINIMUM_POWER)` so Robi binds strictly to the integrated GPU (iGPU) on hybrid laptops. If hardware creation fails (for example in an RDP session without a GPU), fall back to `D3D_DRIVER_TYPE_WARP`.

### Rendering Chain
1. `ID3D11Device` + `IDXGIDevice` (`D3D11_CREATE_DEVICE_BGRA_SUPPORT`).
2. `ID2D1Factory1` -> `ID2D1Device` -> `ID2D1DeviceContext`.
3. `IDWriteFactory` with `src/render/dwrite.rs` resolving `general.font_family` through `GetSystemFontCollection` + `FindFamilyName` using the deduplicated fallback chain `[configured, "Hitmarker Text", "Hitmarker", "Bahnschrift", "Segoe UI Variable", "Segoe UI Variable Text", "Segoe UI"]`. Cached `IDWriteTextFormat` objects rebuild live when the user picks a font from the Tray submenu without restarting Robi.
4. `IDXGISwapChain1` created with `CreateSwapChainForComposition` at `ceil(444 * dpi_scale) x ceil(316 * dpi_scale)` (includes overshoot margin for spring animations and fits the fixed `420 x 28` DIP Synced Lyrics pill without resizing), `DXGI_FORMAT_B8G8R8A8_UNORM`, `DXGI_ALPHA_MODE_PREMULTIPLIED`, `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL`, `BufferCount = 2`. Never resized during animation ticks.
5. `IDCompositionDevice` -> `IDCompositionTarget` (`CreateTargetForHwnd`) -> `IDCompositionVisual` (`SetContent(swap_chain)`) + `IDCompositionRectangleClip` (`visual.SetClip(clip)` for animated rounded bounds with zero swap-chain thrashing).
6. Direct2D target bitmap wraps the swap chain back buffer with the active monitor DPI (`SetDpi(dpi, dpi)`).
7. When hover-peek or collapse settles, `KillTimer` executes immediately and `SetWindowPos` shrinks the `HWND` bounds once to exact `56 x 28` DIP (idle), `180 x 28` DIP (peek), `420 x 28` DIP (active Synced Lyrics pill, zero per-line resize), or `420 x 296` DIP (expanded) for cross-process click-through safety.

### Dirty-Flag Drawing and Device-Lost Recovery
- Painting runs exclusively inside `WM_PAINT` (triggered by `InvalidateRect` when `state.is_dirty == true`).
- When collapsed and idle, Robi calls `Present(0, 0)` and `IDCompositionDevice::Commit()` zero times.
- If `EndDraw()` or `Present()` returns `DXGI_ERROR_DEVICE_REMOVED` or `DXGI_ERROR_DEVICE_RESET`, Robi drops device-dependent brushes, bitmaps, swap chain, and D3D device, then recreates them cleanly on the next paint event without crashing.

## 5. Text Input Evaluation and Decision

Robi requires text editing in Currency (amount box) and Translate/AI (prompt input and DPAPI key setup). Two designs were evaluated:

| Option | Pros | Cons | Decision |
| --- | --- | --- | --- |
| Borderless Win32 `EDIT` inside an **owned popup `HWND`** (`WS_POPUP`, owner = main `HWND`) | Avoids invisible GDI child rendering on `WS_EX_NOREDIRECTIONBITMAP`; keeps native cursor, selection, `Ctrl+C/V/A/Z`, undo, IME composition, accessibility, and `0 KB` binary overhead | Needs dark styling (`WM_CTLCOLOREDIT`), font sync on DPI/font change, and tight sync to input-well screen coords while Tab 4/5/6 is visible | **Selected** |
| Direct child `EDIT` on `WS_EX_NOREDIRECTIONBITMAP` | Single `HWND` | GDI child renders invisibly on `WS_EX_NOREDIRECTIONBITMAP` | Rejected |
| Custom DirectWrite + IMM32 editor | Single render surface with zero child `HWND` | High complexity for bidirectional text, IME candidate positioning, clipboard, selection math, and accessibility; bug-prone | Rejected |

**Dual child `EDIT` host:** Because Win32 ignores toggling `ES_MULTILINE` after window creation, the owned `WS_POPUP` hosts two sibling child `EDIT` controls:
- `edit_single` (`ES_AUTOHSCROLL`) for Currency amount, masked DPAPI API key, Translate, and Ask AI prompts.
- `edit_multi` (`ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN`, `EM_SETLIMITTEXT = 8000`, `EM_LINESCROLL` wheel scrolling) shown strictly on Tab 6 (`Notes`).
- A `SUPPRESS_CHANGE` guard wraps programmatic `SetWindowTextW` calls so tab/note switches never fire spurious `EN_CHANGE` events or disk writes.
- Both controls receive the DirectWrite-resolved font family truncated safely to `<= 31` UTF-16 code units (`LF_FACESIZE - 1`) for GDI `CreateFontW`.

**Focus protocol:**
- Main `HWND` uses `WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` while collapsed (never steals focus).
- Expanding via hotkey or explicit user click clears `WS_EX_NOACTIVATE` and calls `SetForegroundWindow(hwnd)` so local shortcuts (`Esc`, `1` to `6`, `Tab`) work reliably.
- In `WM_ACTIVATE(WA_INACTIVE)` on the main `HWND`, inspect `HWND(lparam)` and do NOT collapse when focus moves into the owned popup `EDIT` host or either child `EDIT` (`edit_single`, `edit_multi`). Conversely, the popup host triggers collapse on `WA_INACTIVE` only when focus moves outside the main `HWND`.
- Collapsing immediately restores `WS_EX_NOACTIVATE` and hides (`SW_HIDE`) the owned popup `EDIT` window.
- Entering `GamingHud` hides the popup `EDIT`, keeps `WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW`, sets `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST`, calls `SetWindowPos` with `SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE` on every `WS_EX_TRANSPARENT` toggle, and snaps the static pill (`304 x 26` DIP, `13 DIP` radius, `top_center` or `top_right`, `y = 6`) with zero animation timers.
- Pomodoro completion auto-expand alerts keep `WS_EX_NOACTIVATE` so alerts never yank focus from active games or editors.

## 6. Storage, Caching, and DPAPI Secret Schema

### Directory Resolution
1. If `robi.portable` exists next to `robi.exe`, resolve storage to `<exe_dir>\data\`.
2. Otherwise `[ASSUMPTION]`, resolve storage to `%APPDATA%\Robi\`.
3. Create the directory lazily on first write (zero disk writes during read-only idle launches).

### Atomic File Writes
Write JSON to `<file>.tmp`, flush to disk, and replace the target atomically via `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH` so sudden power loss never corrupts settings or cached rates.

### `config.json` Schema
```json
{
  "schema_version": 1,
  "general": {
    "idle_style": "compact",
    "idle_timeout_secs": 15,
    "oled_pixel_shift": true,
    "hide_in_fullscreen": true,
    "autostart_enabled": false,
    "show_pomodoro_minutes_collapsed": false,
    "font_family": "Hitmarker Text"
  },
  "hotkeys": {
    "toggle_expand": "Ctrl+Alt+Space",
    "toggle_sleep": "Ctrl+Alt+Shift+R",
    "quick_ask": "Ctrl+Alt+Q",
    "toggle_gaming": "Ctrl+Alt+G"
  },
  "gaming": {
    "enabled": false,
    "hud_position": "top_center",
    "notify_peek_enabled": true,
    "notify_app_allowlist": []
  },
  "pomodoro": {
    "focus_minutes": 25,
    "short_break_minutes": 5,
    "long_break_minutes": 15,
    "sound_enabled": true
  },
  "currency": {
    "base": "USD",
    "quote": "IDR",
    "pinned_quotes": ["IDR", "EUR", "JPY"],
    "cache_ttl_minutes": 60
  },
  "ai": {
    "provider": "gemini",
    "gemini_model": "gemini-3.5-flash-lite",
    "encrypted_gemini_key_b64": "",
    "ollama_endpoint": "http://localhost:11434/v1/chat/completions",
    "ollama_model": "gemma3:4b",
    "translate_target_lang": "English"
  },
  "updates": {
    "check_enabled": true,
    "last_checked_unix": 0,
    "dismissed_version": ""
  },
  "lyrics": {
    "enabled": false
  }
}
```

### `notes.json` Schema
```json
{
  "schema_version": 1,
  "active_id": 1,
  "notes": [
    {
      "id": 1,
      "title": "Note 1",
      "body": "",
      "summary": "",
      "updated_at_unix": 0
    }
  ]
}
```
Stores exactly 5 slots (`id = 1..=5`), clamping each `body` to `8,000` Unicode scalar values with LF line endings.

### `lyrics_cache.json` Schema
```json
{
  "schema_version": 1,
  "entries": [
    {
      "key": "artist\u001ftitle",
      "content": { "Synced": [[12340, "Example lyric line"]] }
    }
  ]
}
```
Caches up to 50 resolved tracks (`Synced` or `Plain`). `NotFound` results stay in memory (`session_misses`) and are never written to disk; legacy `NotFound` entries are stripped on load.

### `rates_cache.json` Schema
```json
{
  "schema_version": 1,
  "fetched_at_unix": 1798012800,
  "base": "USD",
  "rates": [
    { "date": "2026-12-22", "base": "USD", "quote": "IDR", "rate": "16240.00" },
    { "date": "2026-12-22", "base": "USD", "quote": "EUR", "rate": "0.9185" },
    { "date": "2026-12-22", "base": "USD", "quote": "JPY", "rate": "154.30" }
  ],
  "currencies": [
    { "iso_code": "USD", "name": "United States Dollar" },
    { "iso_code": "IDR", "name": "Indonesian Rupiah" }
  ]
}
```
Rates are stored as raw JSON decimal strings (parsed from Frankfurter v2 numeric tokens via exact decimal parsing) to avoid `f64` precision drift.

### DPAPI Secret Lifecycle
1. **Save key:** Pass UTF-8 API key bytes and static entropy `"Robi.GeminiKey.v1"` to `CryptProtectData` with `CRYPTPROTECT_UI_FORBIDDEN`. Base64-encode the ciphertext and store it in `encrypted_gemini_key_b64`. Zeroize the plaintext buffer immediately.
2. **Use key:** On `Enter` submit inside Translate/AI, decode Base64, call `CryptUnprotectData` into a `DpapiBlob` RAII guard, copy into the `x-goog-api-key` WinHTTP request header, and zeroize + `LocalFree` the buffer before the HTTP response returns.
3. **Never:** Write plaintext API keys to disk, logs, panic output, or URL query strings (`?key=...`).

Note: DPAPI protects secrets against other Windows user accounts and offline file extraction, binding the ciphertext to the current user profile.

## 7. `src/` Directory Layout

```text
src/
  main.rs                 # WinMain entry, single-instance mutex, DPI init, GetMessageW loop
  app.rs                  # Top-level App state, WndProc dispatch, worker event drain
  state.rs                # AppMode enum, Tab enum (1..6), HoverTarget, AppState
  win32/
    mod.rs                # Shared RobiError type, HRESULT/GetLastError helpers
    guards.rs             # RAII guards (Handle, Hwnd, Hmenu, GdiObj, PdhQuery, WinHttp, Dpapi, Com)
    window.rs             # Window class, WS_EX_NOREDIRECTIONBITMAP styles, timers, WM_DPICHANGED
    tray.rs               # Shell_NotifyIconW icon, tooltip, context menu, Font submenu, balloons
    hotkey.rs             # RegisterHotKey / UnregisterHotKey and string parser
    fullscreen.rs         # SetWinEventHook + SHQueryUserNotificationState detector
    hardware.rs           # GetSystemTimes, RAM, passive PDH GPU/NPU, ToolHelp, End Task
    display.rs            # QueryDisplayConfig, WMI (ROOT\WMI), and DXVA2 DDC/CI wrapper
    radios.rs             # WinRT Radios, WLAN SSID (bounded), Bluetooth connected name
    audio_ctrl.rs         # Core Audio IAudioEndpointVolume + callback guards (Tab 3 only)
    edit_ctrl.rs          # Owned popup HWND hosting edit_single and edit_multi Win32 EDIT
    http_winhttp.rs       # Synchronous WinHTTP HTTPS/HTTP GET/POST with timeouts
    dpapi.rs              # CryptProtectData / CryptUnprotectData + Base64 helper
    audio.rs              # Lightweight PlaySoundW (SND_ALIAS | SND_ASYNC | SND_NODEFAULT)
    autostart.rs          # Non-admin HKCU\...\Run registry helper with OwnedHkey
    notifications.rs      # Isolated MTA UserNotificationListener wrapper
    media_smtc.rs         # Isolated MTA WinRT SMTC event listener with RAII guards
  render/
    mod.rs                # Renderer struct, dirty-flag Present/Commit, device-lost rebuild
    dcomp.rs              # D3D11 low-power adapter + DXGI swap chain + DirectComposition
    eyes.rs               # Robi Eyes state machine, 200ms blink curve, Direct2D draw
    dwrite.rs             # System font fallback resolver, tnum & ellipsis TextFormats
    animation.rs          # Cubic/spring easing, SetTimer / mandatory KillTimer cutoff
    views/
      mod.rs              # Shared widget primitives (DipRect, draw_text, tabular layout)
      collapsed.rs        # Fixed 420x28 Synced Lyrics collapsed pill renderer
      gaming_hud.rs       # Static click-through GamingHud pill renderer
      pomodoro.rs         # Tab 1 layout and hit-testing
      hardware.rs         # Tab 2 metric cards and Top 5 process rows
      quick_controls.rs     # Tab 3 3x2 tiles, brightness + volume sliders, footer
      currency.rs         # Tab 4 converter controls, multi-quote strip, date footer
      ai_translate.rs     # Tab 5 mode toggle, response view, error banners
      notes.rs            # Tab 6 note slots, multiline editor well, summary preview
  modules/
    mod.rs                # WorkerEvent enum, WorkerEventQueue, UiNotifier
    gaming.rs             # Gaming Mode state, HUD formatting, allowlist & coalescing
    pomodoro.rs           # Instant-based state machine, sleep/resume math
    hardware.rs           # GetSystemTimes, GlobalMemoryStatusEx, PDH GPU, ToolHelp, End Task
    brightness.rs         # QueryDisplayConfig detector, WMI MTA worker, DXVA2 DDC/CI
    quick_controls.rs     # Tab 3 radio toggle coalesce, power status, audio worker handle
    currency.rs           # Frankfurter v2 client, decimal math, TTL cache check
    ai_translate.rs       # Shared Gemini Free Tier / Ollama client, 3-layer guardrails
    notes.rs              # 5-slot notes state, debounced auto-save, AI summarize worker
    lyrics.rs             # YouTube metadata cleanup, split fallback, LRC parser, 50-track cache
    updater.rs            # One-shot GitHub Releases SemVer checker and URL validator
  storage/
    mod.rs                # Portable vs %APPDATA% path resolver, atomic MoveFileExW writer
    config.rs             # config.json serde schema, validation, defaults
    rates_cache.rs        # rates_cache.json serde schema, TTL evaluation
    notes.rs              # notes.json serde schema, 8000-char clamp, slot normalization
```
