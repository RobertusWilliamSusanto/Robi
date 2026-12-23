# Visual Design System: Robi

Robi renders a dark, compact, translucent pill anchored to the top center of the active monitor. Every visual choice favors low GPU work, high legibility over arbitrary desktop wallpapers, and OLED panel longevity.

Related specifications: [PRD.md](./PRD.md), [ARCHITECTURE.md](./ARCHITECTURE.md), and [WINDOWS_API_SPEC.md](./WINDOWS_API_SPEC.md).

## 1. Material System (Unified Direct2D + DirectComposition)

Robi renders smooth, anti-aliased rounded dark glass directly via Direct2D and DirectComposition on both Windows 10 (2004+, build 19041+) and Windows 11 x64. OS version detection (`RtlGetVersion`) selects font fallbacks only.

- **Unified material surface:** Premultiplied-alpha DirectComposition visual filled with `rgba(16, 16, 20, 0.92)` (collapsed) or `rgba(16, 16, 20, 0.95)` (expanded) and edged with a `1px` specular inner stroke `rgba(255, 255, 255, 0.14)` at `14 DIP` (collapsed) or `18 DIP` (expanded) corner radius.
- **No DWM backdrop or region conflicts:** Robi does NOT apply `SetWindowRgn`, `DWMSBT_TRANSIENTWINDOW`, or `DWMWCP_ROUND`. Those APIs produce aliased corners or clash with custom 14/18 DIP pill geometry. Direct2D anti-aliasing produces identical crisp edges across Windows 10 and Windows 11 with zero idle recomposition passes.

## 2. OLED-Safe Idle Mode

Static high-contrast pills risk uneven subpixel wear on OLED laptops and monitors. Robi offers three configurable idle modes in `config.json` (`idle_style`):

1. **`compact` (default `[ASSUMPTION]`):** Two-stage pill (`56 x 28` DIP icon-only idle showing centered Robi Eyes, widening to `180 x 28` DIP hover-peek with `"Robi"` wordmark and chevron). Eyes blink once at `4 s` and enter `Sleepy` (`#6E6E78`) after `10 s` idle with `0` timers and `0` Present calls.
2. **`hairline`:** Shrinks after 15 seconds idle to an ultra-thin `120 x 3` DIP indicator bar at `30%` opacity along the top edge. Hovering the bar or pressing `Ctrl+Alt+Space` wakes the pill.
3. **`auto_hide`:** Stops rendering after 15 seconds idle (`0` lit pixels), leaving a `4px`-tall invisible top-center hotzone trigger (or hotkey wake).

Optional **pixel shift** (`oled_pixel_shift: true`) nudges the collapsed pill horizontally by `-2 px`, `0 px`, or `+2 px` each time it re-enters `Collapsed` from `Expanded` or `Fullscreen-Hidden`, using zero periodic timers.

## 3. Color Tokens

Text contrast targets at least `4.5:1` against `#121216` (normal UI text) and `3.0:1` for large tabular display numbers or icon glyphs.

| Token | Value | Usage |
| --- | --- | --- |
| `surface.pill` | `rgba(16, 16, 20, 0.92)` / `0.95` | Collapsed pill (`0.92`) and expanded card (`0.95`) fill |
| `surface.pill_dim` | `#0E0E11` | OLED-dimmed collapsed pill |
| `surface.well` | `rgba(255, 255, 255, 0.06)` | Metric cards, input wells, segmented toggles |
| `surface.hover` | `rgba(255, 255, 255, 0.10)` | Button and tab hover highlight |
| `surface.active` | `rgba(255, 255, 255, 0.14)` | Selected tab pill and pressed button |
| `border.subtle` | `rgba(255, 255, 255, 0.14)` | Outer `1px` specular stroke and dividers |
| `border.focus` | `#4F9CF9` | Keyboard focus ring and active input border |
| `text.primary` | `#F4F4F6` | Main values, headings, active labels |
| `text.secondary` | `#A8A8B3` | Sublabels, fixing dates, process PIDs |
| `text.muted` | `#6E6E78` | Inactive icons, disabled End button, dimmed pill |
| `accent.primary` | `#4F9CF9` | Slider fill, Send button, selected tab indicator |
| `status.focus` | `#F97316` | Pomodoro work state dot and progress arc |
| `status.break` | `#22C55E` | Pomodoro break state dot and healthy status |
| `status.warn` | `#EAB308` | Offline cache badge, HTTP `429` rate limit banner |
| `status.danger` | `#EF4444` | End Task `Confirm?` state and error text |

## 4. Typography

- **Windows 11 primary:** `Segoe UI Variable Text` (labels, inputs, process list) and `Segoe UI Variable Display` (Pomodoro countdown and converted amount).
- **Windows 10 fallback:** `Segoe UI` (automatic check via `IDWriteFontCollection::FindFamilyName`; falls back cleanly without missing glyphs).
- **Monospace fallback (optional PIDs / error codes):** `Cascadia Mono`, falling back to `Consolas`.
- **Tabular numerals:** Enable OpenType `tnum` (`DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES`) on Pomodoro timers, Hardware percentages, brightness percentages, and Currency amounts so changing digits never shift horizontally.

| Role | Size (DIP) | Weight | Line Height | Notes |
| --- | --- | --- | --- | --- |
| Display Metric (Pomodoro) | `40` | SemiBold (`600`) | `44` | Tabular numerals |
| Primary Value (Currency output) | `22` | SemiBold (`600`) | `26` | Tabular numerals |
| Card Metric (CPU/RAM/GPU) | `18` | SemiBold (`600`) | `22` | Tabular numerals |
| Tab Label / Button | `12` | Medium (`500`) | `16` | Truncate with ellipsis |
| Body / Response Text | `12.5` | Regular (`400`) | `18` | Wrapped, scrollable in AI pane |
| Caption / Badge / Date | `10.5` | Medium (`500`) | `14` | `text.secondary` |

## 5. Dimensions, Spacing, and DPI Scaling

All layout constants are authored in **DIPs** (`96 DPI = 1.0x`) and scaled by the active monitor's `PerMonitorV2` factor (`dpi / 96.0`). Spacing follows a `4 DIP` base grid (`4`, `8`, `12`, `14`, `16`).

| Element | Dimensions (DIP) | Corner Radius (DIP) | Screen Offset |
| --- | --- | --- | --- |
| Collapsed Pill (Icon-Only Idle) | `56 x 28` | `14` | Centered horizontally, `y = 6` from monitor top |
| Collapsed Pill (Hover Peek) | `180 x 28` | `14` | Centered horizontally, `y = 6` |
| Collapsed Pill (Pomodoro badge optional) | `88 x 28` | `14` | Centered horizontally, `y = 6` |
| Collapsed Hairline (OLED idle) | `120 x 3` | `1.5` | Centered horizontally, `y = 2` |
| Expanded Card | `420 x 296` | `18` | Centered horizontally, `y = 8` |
| DComp Swap Chain (fixed max + overshoot) | `444 x 316` | N/A | `+12 DIP` L/R, `+20 DIP` bottom margin |
| Header Tab Strip | `392 x 34` | `10` | Inside `14 DIP` outer padding |
| Input Bar (Currency / AI) | Full inner width `x 34` | `10` | Native Win32 `EDIT` inset `10 DIP` L/R |
| Action Button | Auto width `x 28` | `8` | Minimum hit target `28 x 28` DIP |

Multi-monitor rule: the pill centers within `MONITORINFO.rcMonitor` (physical monitor top, not `rcWork`, because Windows has no top taskbar by default). If the user places the Windows taskbar at the top, `rcWork.top` is used instead so the pill never overlaps the taskbar.

## 6. Motion Curves and Timer Cutoff

Robi uses short, crisp morph transitions with zero lingering timers.

- **Hover-peek expand:** Analytical underdamped spring (`omega = 34`, `zeta = 0.78`, `~135 ms`, overshoot `<= 2.0%`), fading in `"Robi"` + chevron once width passes `110 DIP`.
- **Hover-peek shrink:** `120 ms` one-shot `IDT_HOVER_LEAVE` anti-flicker debounce, then critically damped shrink (`omega = 32`, `zeta = 1.0`, `~160 ms`, zero bounce), fading label out within the first `35%`.
- **Expand morph:** Analytical underdamped spring (`omega = 28`, `zeta = 0.80`, `~185 ms`, overshoot `<= 1.6%`, content opacity `0 -> 1` starting at `t = 0.25`).
- **Collapse morph:** Critically damped (`omega = 32`, `zeta = 1.0`, `~160 ms`, content fades out over the first `38%`).
- **Tab crossfade:** Instant content swap.
- **Timer lifecycle (zero swap-chain thrashing):**
  1. The composition swap chain stays allocated at `444 x 316` DIP scaled by DPI (overshoot margin prevents `1px` border clipping). Animation ticks never call `SetWindowPos` or `ResizeBuffers`.
  2. On state transition start, call `SetTimer(hwnd, IDT_ANIMATION, 10, None)` (no `timeBeginPeriod`).
  3. Each `WM_TIMER` tick computes elapsed time from `std::time::Instant`, updates interpolated pill bounds and corner radius on `IDCompositionRectangleClip`, and repaints.
  4. **Mandatory cutoff:** The instant `t >= duration` OR `|current - target| < 0.5 DIP`, snap to exact target values, render the final frame, and immediately call `KillTimer(hwnd, IDT_ANIMATION)` (if no eye blink runs). Shrink `HWND` once on settle (`56 x 28` idle, `180 x 28` peek, `420 x 296` expanded).
- **Reduced motion:** Query `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)` before animating. When disabled in Windows Settings, snap directly to target bounds in a single frame with zero timer allocation.

## 7. Compact Structural Wireframes

Wireframes below describe exact layout slots and hierarchy without padded box art.

### 7.1 Collapsed Pill and Robi Eyes
- **Stage 1 (`56 x 28` DIP Icon-Only Idle):** Centered `15 x 8` DIP Robi Eyes cluster (`5 x 8` DIP capsules, `rx = ry = 2.5` DIP, `5` DIP gap) with 5 states:
  1. `Open`: `#F4F4F6` capsules (default awake).
  2. `Blink`: `200 ms` `Instant`-based curve (`0..70 ms` close, `70..110 ms` hold at `1.5` DIP height, `110..200 ms` reopen); preserves Focus orange color when running.
  3. `Happy`: `^ ^` upward quadratic Bezier arcs (`1.8` DIP round caps, `#22C55E`) during Pomodoro Break or completion alert (never overridden by capsule blink).
  4. `Focus`: `#F97316` capsules while Pomodoro Focus is running (suppresses `Sleepy`).
  5. `Sleepy`: `~5.5` DIP drooped lines (`1.5` DIP round caps, `~6°` inward tilt, `#6E6E78`) after `10 s` idle with no Pomodoro active; `0` timers and `0` Present calls thereafter.
- Eyes are suppressed in `hairline` and `auto_hide` OLED idle states.
- **Stage 2 (`180 x 28` DIP Hover Peek):** Eyes glide smoothly to the left edge (`x = 14`), revealing the `"Robi"` wordmark and downward chevron once width passes `110 DIP`. Optional `show_pomodoro_minutes_collapsed` widens Stage 1 to `88 x 28` DIP to fit `MMm`.

### 7.1.1 App and Tray Icon Assets
- Source vector: [assets/icon.svg](../assets/icon.svg) (`512 x 512`, `#101014` pill, `#2E2E36` rim, `#F4F4F6` capsule eyes).
- Windows icon: `assets/robi.ico` (32-bit BGRA BMP DIB at `16/24/32/48` px plus PNG at `256` px), embedded as `IDI_APP_ICON` (`101`) via `assets/robi.rc` and loaded at DPI-aware `SM_CXSMICON` / `SM_CYSMICON` for the System Tray.

### 7.2 Expanded Shell (`420 x 296` DIP)
- Outer padding: `14 DIP` all sides. Inner usable frame: `392 x 268` DIP.
- **Header strip (`34 DIP` height):**
  - 5 equal-icon tab buttons: `[1] Focus` | `[2] Hardware` | `[3] Quick` | `[4] FX` | `[5] Ask`.
  - Right utility cluster: small `Sleep` (moon/power) icon button and `Collapse` chevron.
- **Divider:** `1px` `border.subtle` horizontal rule with `8 DIP` bottom margin.
- **Content viewport (`392 x 217` DIP):** Renders exactly one active module view below.

### 7.3 Tab 1: Pomodoro
- **Top row:** Mode pill toggle (`Focus` | `Short` | `Long`).
- **Center stage:** `40 DIP` tabular countdown (`25:00`) centered inside a subtle circular progress ring (`96 DIP` diameter) or linear progress bar.
- **Controls row:** Primary `Start` / `Pause` button (`accent.primary` or `status.focus`), secondary `Reset` button.
- **Bottom preset chips:** `25/5`, `50/10`, `15/3` compact selector pills.

### 7.4 Tab 2: Hardware Monitor
- **Top metric grid (3 equal columns, `8 DIP` gap, `56 DIP` height):**
  - Card 1: `CPU` label + large `%` value + thin horizontal bar.
  - Card 2: `RAM` label + large `%` value + `used/total GB` caption.
  - Card 3: `GPU` label + large `%` value + passive badge (`PDH`). Optional compact `BAT xx%` chip aligned in header sub-row when on battery.
- **Process list header:** `Top 5 Processes` label + segmented sort toggle (`CPU` | `RAM`).
- **5-row table (`24 DIP` row height):** `[Image name (flex)] [Metric % or MB (right, tabular)] [End / Confirm? button (58 DIP)]`.

### 7.5 Tab 3: Quick Control Center
- **3x2 horizontal compact tile grid (`y = 57..153`, `124 x 44` DIP tiles):**
  - Row 1: `Wi-Fi` (split `94 + 30`, toggle + `ms-settings:network-wifi`, best-effort SSID), `Bluetooth` (split `94 + 30`, toggle + `ms-settings:bluetooth`, best-effort device name), `Airplane` (`ms-settings:network-airplanemode`).
  - Row 2: `Energy` (active tint from `SystemStatusFlag` + `ms-settings:batterysaver`), `Access` (`ms-settings:easeofaccess`), `Studio` (`ms-settings:camera`).
- **Brightness row (`y = 161..193`, `32 DIP`):** Monitor icon/cycle button (`D1`/`D2` on multi-monitor rigs) + dual-backend slider (`65 ms` debounce) + tabular `%`.
- **Volume row (`y = 200..232`, `32 DIP`):** Mute button + Core Audio slider + tabular `%` + Mixer `>` (`ms-settings:apps-volume`, fallback `ms-settings:sound`).
- **Footer (`y = 254..282`, `28 DIP`):** Transient inline status/error notice (temporarily replaces battery chip to avoid overflow), else compact `BAT`/`AC xx%` chip (hidden on desktop without battery) + Settings gear (`ms-settings:`).

### 7.6 Tab 4: Currency Converter
- **Primary converter row:** Numeric amount `EDIT` input (`120 DIP`) + Base dropdown chip (`USD`) + Swap button (`⇄`) + Quote dropdown chip (`IDR`).
- **Result well:** Large `22 DIP` tabular converted value (for example `16,240.00 IDR`) + copy button.
- **Multi-quote strip (3 compact pills):** Secondary cached quotes from the same `/v2/rates` payload (`IDR`, `EUR`, `JPY`).
- **Footer bar:** `Rate date: YYYY-MM-DD` (exact API fixing date) + `Offline (cached)` warning pill if applicable + manual `Refresh` icon button (shows 5s cooldown state).

### 7.7 Tab 5: Quick Translate & AI Q&A
- **Mode header:** Segmented toggle (`Translate` | `Ask AI`) + language pair chips (`Auto -> EN` when in Translate mode) + backend/model pill (`Gemini Free` or `Ollama`).
- **Input row (`34 DIP` height):** Owned popup Win32 `EDIT` window positioned over the Direct2D input well + compact `Send` button (`Enter` triggers request).
- **Response pane (flex remaining height, vertical scrollbar on overflow):** Read-only wrapped DirectWrite text view + floating top-right `Copy` icon button.
- **Status / error bar (hidden unless active):** Inline banner for loading state ("Thinking..."), HTTP `429` cooldown message, missing API key prompt (opens inline DPAPI key input), or connection failure.
