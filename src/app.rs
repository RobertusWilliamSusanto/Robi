use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetWindowRect, KillTimer, PostQuitMessage, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, HTCLIENT, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, WA_INACTIVE, WM_ACTIVATE,
    WM_CAPTURECHANGED, WM_COMMAND, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_HOTKEY,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCHITTEST, WM_PAINT, WM_POWERBROADCAST, WM_RBUTTONUP, WM_TIMER,
};

use crate::modules::ai_translate::{AiMode, AI_STUDIO_URL};
use crate::modules::currency::now_unix_secs;
use crate::modules::pomodoro::{now_utc_secs, PomodoroEyeCue};
use crate::modules::{UiNotifier, WorkerEventQueue};
use crate::render::animation::{
    AnimFrame, MorphAnim, AUTOHIDE_HOTZONE_H_DIP, AUTOHIDE_HOTZONE_W_DIP, AUTOHIDE_TOP_DIP,
    COLLAPSED_H_DIP, COLLAPSED_TOP_DIP, COLLAPSED_W_DIP, EXPANDED_H_DIP, EXPANDED_TOP_DIP,
    EXPANDED_W_DIP, HAIRLINE_H_DIP, HAIRLINE_TOP_DIP, HAIRLINE_W_DIP,
};
use crate::render::eyes::{
    oled_idle_target, should_arm_oled_idle, CollapsedVisualState, EyeController, EyeTimerOps,
    IdleStyle, EYE_BLINK_DELAY_MS, EYE_SLEEP_DELAY_MS,
};
use crate::render::views::ai_translate::AiAction;
use crate::render::views::brightness::BrightnessAction;
use crate::render::views::currency::CurrencyAction;
use crate::render::views::hardware::HardwareAction;
use crate::render::views::pomodoro::PomodoroAction;
use crate::render::views::DipRect;
use crate::render::Renderer;
use crate::state::{AppMode, AppState, HoverTarget, Tab};
use crate::storage::config;
use crate::win32::audio::play_notification_chime;
use crate::win32::autostart;
use crate::win32::edit_ctrl::{EditMode, EditPopup};
use crate::win32::fullscreen::{is_fullscreen_active, FullscreenHook};
use crate::win32::hotkey::{HotkeyAction, HotkeyManager};
use crate::win32::tray::{
    TrayIcon, IDM_EXIT, IDM_IDLE_AUTOHIDE, IDM_IDLE_COMPACT, IDM_IDLE_HAIRLINE,
    IDM_TOGGLE_AUTOSTART, IDM_TOGGLE_EXPAND, IDM_TOGGLE_SLEEP,
};
use crate::win32::window::{
    animations_enabled, capture_mouse, compute_pill_rect, compute_pill_rect_shifted,
    copy_text_to_clipboard, monitor_bounds_for_window, open_external_url, release_mouse,
    set_no_activate, IDT_ALERT_AUTOCOLLAPSE, IDT_ANIMATION, IDT_BRIGHTNESS_DEBOUNCE,
    IDT_EYE_BLINK_DELAY, IDT_EYE_SLEEP, IDT_HW_POLL, IDT_IDLE_STYLE, IDT_POMODORO_UI,
    IDT_POMODORO_WAKE, WM_APP_EDIT_CHANGED, WM_APP_EDIT_ESCAPE, WM_APP_EDIT_FOCUS_LOST,
    WM_APP_EDIT_SUBMIT, WM_APP_FULLSCREEN_CHECK, WM_APP_TRAY, WM_APP_WORKER_EVENT,
};
use crate::win32::RobiError;

const BRIGHTNESS_DEBOUNCE_MS: u32 = 65;
const ALERT_AUTOCOLLAPSE_MS: u32 = 8_000;
const USER_TIMER_MAX_MS: u64 = 0x7FFF_FFFF;

pub struct App {
    hwnd: HWND,
    state: AppState,
    renderer: Renderer,
    tray: TrayIcon,
    _hotkeys: HotkeyManager,
    _fullscreen_hook: FullscreenHook,
    edit_popup: EditPopup,
    eyes: EyeController,
    anim: Option<MorphAnim>,
    worker_queue: WorkerEventQueue,
    tracking_mouse: bool,
    collapsed_hovered: bool,
    focus_edit_on_settle: bool,
    last_eye_cue: PomodoroEyeCue,
    taskbar_created_msg: u32,
}

impl App {
    pub fn new(hwnd: HWND) -> Result<Self, RobiError> {
        let layout = monitor_bounds_for_window(hwnd);
        let hotkeys = HotkeyManager::register_defaults(hwnd);
        let state = AppState::new(layout, hotkeys.conflicts());
        let renderer = Renderer::new(hwnd, layout.dpi_scale)?;
        let tooltip = build_tooltip(&state);
        let tray = TrayIcon::new(hwnd, &tooltip)?;
        let fullscreen_hook = FullscreenHook::install(hwnd);
        let edit_popup = EditPopup::new(hwnd, layout.dpi_scale)?;
        let taskbar_created_msg = TrayIcon::taskbar_created_message();

        let mut app = Self {
            hwnd,
            state,
            renderer,
            tray,
            _hotkeys: hotkeys,
            _fullscreen_hook: fullscreen_hook,
            edit_popup,
            eyes: EyeController::default(),
            anim: None,
            worker_queue: WorkerEventQueue::default(),
            tracking_mouse: false,
            collapsed_hovered: false,
            focus_edit_on_settle: false,
            last_eye_cue: PomodoroEyeCue::None,
            taskbar_created_msg,
        };
        app.paint_now();
        app.sync_fullscreen();
        if app.state.mode == AppMode::Collapsed {
            app.arm_collapsed_idle_timers(Instant::now());
        }
        Ok(app)
    }

    pub fn handle_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == self.taskbar_created_msg && msg != 0 {
            let _ = self.tray.add(&build_tooltip(&self.state));
            return LRESULT(0);
        }

        match msg {
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            WM_PAINT => {
                // SAFETY: Clears the invalid region so Windows does not spin WM_PAINT forever.
                let _ = unsafe { ValidateRect(Some(self.hwnd), None) };
                if self.state.is_dirty {
                    self.paint_now();
                }
                LRESULT(0)
            }
            WM_TIMER => {
                self.on_timer(wparam.0);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                self.ensure_mouse_tracking();
                let (x, y) = unpack_dip_coords(lparam, self.state.layout.dpi_scale);
                self.on_mouse_move(x, y);
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                self.tracking_mouse = false;
                let was_collapsed_hover = self.collapsed_hovered;
                self.collapsed_hovered = false;
                let dirty = self.state.set_hover(HoverTarget::None);
                if was_collapsed_hover && self.state.mode == AppMode::Collapsed {
                    self.arm_collapsed_idle_timers(Instant::now());
                } else if dirty {
                    self.paint_now();
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                if self.state.mode == AppMode::Expanded
                    && self.state.active_tab == Tab::Ask
                    && !self.state.ai.needs_onboarding()
                    && !self.state.ai.settings_open
                {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                    let step = -(delta / 120.0) * 28.0;
                    let max_scroll =
                        ((self.state.ai.response_text.len() / 42) as f32 * 18.0).max(0.0);
                    let next = (self.state.ai.scroll_y_dip + step).clamp(0.0, max_scroll);
                    if (next - self.state.ai.scroll_y_dip).abs() > 0.1 {
                        self.state.ai.scroll_y_dip = next;
                        self.paint_now();
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if self.state.mode == AppMode::Expanded && self.state.active_tab == Tab::Bright {
                    let (x, y) = unpack_dip_coords(lparam, self.state.layout.dpi_scale);
                    let can_cycle = self.state.brightness.monitors.len() > 1;
                    if self
                        .renderer
                        .hit_zones()
                        .brightness
                        .hit_test(x, y, can_cycle)
                        == Some(BrightnessAction::Slider)
                    {
                        let pct = self.renderer.hit_zones().brightness.pct_from_x(x);
                        self.state.brightness.dragging = true;
                        capture_mouse(self.hwnd);
                        if self.state.brightness.set_slider_live(pct) {
                            self.arm_brightness_debounce();
                            self.paint_now();
                        }
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if self.state.brightness.dragging {
                    self.state.brightness.dragging = false;
                    release_mouse();
                    self.paint_now();
                    return LRESULT(0);
                }
                let (x, y) = unpack_dip_coords(lparam, self.state.layout.dpi_scale);
                self.on_left_click_up(x, y);
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                if self.state.brightness.dragging {
                    self.state.brightness.dragging = false;
                    self.paint_now();
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                self.open_tray_menu();
                LRESULT(0)
            }
            WM_KEYDOWN => {
                self.on_key_down(wparam.0 as u16);
                LRESULT(0)
            }
            WM_ACTIVATE => {
                let active_state = (wparam.0 & 0xFFFF) as u32;
                if active_state == WA_INACTIVE
                    && matches!(
                        self.state.mode,
                        AppMode::Expanded | AppMode::AnimatingExpand
                    )
                {
                    let gaining = HWND(lparam.0 as *mut std::ffi::c_void);
                    // CRITICAL: Do NOT collapse when focus transfers into our owned popup EDIT!
                    if !self.edit_popup.is_own_hwnd(gaining) {
                        self.collapse();
                    }
                }
                LRESULT(0)
            }
            WM_APP_EDIT_SUBMIT => {
                self.on_edit_submit();
                LRESULT(0)
            }
            WM_APP_EDIT_ESCAPE | WM_APP_EDIT_FOCUS_LOST => {
                if matches!(
                    self.state.mode,
                    AppMode::Expanded | AppMode::AnimatingExpand
                ) {
                    self.collapse();
                }
                LRESULT(0)
            }
            WM_APP_EDIT_CHANGED => {
                if self.state.active_tab == Tab::Fx
                    && self.edit_popup.current_mode() == Some(EditMode::CurrencyAmount)
                {
                    let txt = self.edit_popup.text();
                    self.state.currency.set_amount_text(&txt);
                    self.paint_now();
                }
                LRESULT(0)
            }
            WM_HOTKEY => {
                if let Some(action) = HotkeyAction::from_id(wparam.0 as i32) {
                    self.handle_hotkey(action);
                }
                LRESULT(0)
            }
            WM_POWERBROADCAST => {
                let ev = wparam.0 as u32;
                if ev == PBT_APMRESUMEAUTOMATIC || ev == PBT_APMRESUMESUSPEND {
                    self.on_system_resume();
                }
                LRESULT(1)
            }
            WM_APP_WORKER_EVENT => {
                let now = Instant::now();
                let mut repaint = false;
                for event in self.worker_queue.drain() {
                    if self.state.brightness.apply_event(event.clone()) {
                        if self.state.mode == AppMode::Expanded
                            && self.state.active_tab == Tab::Bright
                        {
                            repaint = true;
                        }
                    } else if self.state.hardware.apply_event(event.clone(), now) {
                        if self.state.mode == AppMode::Expanded
                            && self.state.active_tab == Tab::Hardware
                        {
                            repaint = true;
                        }
                    } else if self.state.currency.apply_event(event.clone()) {
                        if self.state.mode == AppMode::Expanded && self.state.active_tab == Tab::Fx
                        {
                            repaint = true;
                        }
                    } else if self.state.ai.apply_event(event)
                        && self.state.mode == AppMode::Expanded
                        && self.state.active_tab == Tab::Ask
                    {
                        repaint = true;
                    }
                }
                if repaint {
                    self.paint_now();
                }
                LRESULT(0)
            }
            WM_APP_TRAY => {
                let ev = (lparam.0 & 0xFFFF) as u32;
                if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                    if self.state.mode == AppMode::Disabled {
                        self.wake_from_disabled();
                    } else if self.state.is_expanded_or_expanding() {
                        self.collapse();
                    } else {
                        self.expand(None, true, false);
                    }
                } else if ev == WM_RBUTTONUP {
                    self.open_tray_menu();
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                self.handle_menu_command((wparam.0 & 0xFFFF) as u32);
                LRESULT(0)
            }
            WM_APP_FULLSCREEN_CHECK | WM_DISPLAYCHANGE => {
                if msg == WM_DISPLAYCHANGE {
                    self.state.layout = monitor_bounds_for_window(self.hwnd);
                    let _ = self.renderer.resize_for_dpi(self.state.layout.dpi_scale);
                    self.edit_popup.update_dpi(self.state.layout.dpi_scale);
                    self.reposition_for_current_mode();
                    self.sync_edit_popup(false);
                    self.paint_now();
                }
                self.sync_fullscreen();
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let new_dpi = ((wparam.0 >> 16) & 0xFFFF) as f32;
                if new_dpi > 0.0 {
                    self.state.layout = monitor_bounds_for_window(self.hwnd);
                    self.state.layout.dpi_scale = (new_dpi / 96.0).max(1.0);
                    let _ = self.renderer.resize_for_dpi(self.state.layout.dpi_scale);
                    self.edit_popup.update_dpi(self.state.layout.dpi_scale);
                    self.reposition_for_current_mode();
                    self.sync_edit_popup(false);
                    self.paint_now();
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                self.edit_popup.hide();
                self.kill_all_timers();
                self.state.brightness.close_tab();
                self.state.hardware.close_tab();
                self.state.currency.cancel_inflight();
                self.state.ai.cancel_inflight();
                // SAFETY: Posts WM_QUIT to exit the blocking GetMessageW loop cleanly.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            // SAFETY: Unhandled messages delegate directly to DefWindowProcW.
            _ => unsafe { DefWindowProcW(self.hwnd, msg, wparam, lparam) },
        }
    }

    fn on_timer(&mut self, id: usize) {
        let now = Instant::now();
        match id {
            IDT_ANIMATION => self.on_animation_tick(now),
            IDT_EYE_BLINK_DELAY => {
                self.kill_timer(IDT_EYE_BLINK_DELAY);
                let cue = self.state.pomodoro.eye_cue(now);
                let ops = self.eyes.on_blink_delay_fired(
                    now,
                    animations_enabled(),
                    self.state.idle_style,
                    cue,
                );
                self.apply_eye_ops(ops);
            }
            IDT_EYE_SLEEP => {
                self.kill_timer(IDT_EYE_SLEEP);
                let cue = self.state.pomodoro.eye_cue(now);
                let ops = self.eyes.on_sleep_fired(self.state.idle_style, cue);
                self.apply_eye_ops(ops);
            }
            IDT_POMODORO_WAKE => {
                self.kill_timer(IDT_POMODORO_WAKE);
                if self.state.pomodoro.check_completed(now) {
                    self.on_pomodoro_completed(now);
                } else {
                    self.sync_pomodoro_timers(now);
                }
            }
            IDT_POMODORO_UI => {
                if self.state.pomodoro.check_completed(now) {
                    self.on_pomodoro_completed(now);
                } else if self.state.mode == AppMode::Expanded
                    && self.state.active_tab == Tab::Focus
                {
                    self.paint_now();
                } else {
                    self.kill_timer(IDT_POMODORO_UI);
                }
            }
            IDT_ALERT_AUTOCOLLAPSE => {
                self.kill_timer(IDT_ALERT_AUTOCOLLAPSE);
                let expired = self.state.pomodoro.clear_expired_alert(now);
                if self.state.mode == AppMode::Expanded {
                    self.collapse();
                } else if expired {
                    self.sync_eye_cue_transition(now);
                }
            }
            IDT_BRIGHTNESS_DEBOUNCE => {
                self.kill_timer(IDT_BRIGHTNESS_DEBOUNCE);
                self.state.brightness.flush_debounced();
                if self.state.mode == AppMode::Expanded && self.state.active_tab == Tab::Bright {
                    self.paint_now();
                }
            }
            IDT_HW_POLL => {
                if self.state.mode == AppMode::Expanded && self.state.active_tab == Tab::Hardware {
                    if self.state.hardware.expire_pending(now) {
                        self.paint_now();
                    }
                    self.state.hardware.request_sample();
                } else {
                    self.stop_hardware_poll();
                }
            }
            IDT_IDLE_STYLE => {
                // Strictly one-shot: kill immediately on first tick.
                self.kill_timer(IDT_IDLE_STYLE);
                let cue = self.state.pomodoro.eye_cue(now);
                if self.state.mode == AppMode::Collapsed {
                    if let Some(target) =
                        oled_idle_target(self.state.idle_style, self.collapsed_hovered, cue)
                    {
                        self.enter_collapsed_visual(target);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_mouse_move(&mut self, x: f32, y: f32) {
        if self.state.brightness.dragging {
            let pct = self.renderer.hit_zones().brightness.pct_from_x(x);
            if self.state.brightness.set_slider_live(pct) {
                self.arm_brightness_debounce();
                self.paint_now();
            }
            return;
        }

        let now = Instant::now();
        let hit = match self.state.mode {
            AppMode::Collapsed => HoverTarget::CollapsedPill,
            AppMode::Expanded => self.renderer.hit_zones().hit_test(&self.state, x, y),
            _ => HoverTarget::None,
        };

        if self.state.mode == AppMode::Collapsed && !self.collapsed_hovered {
            self.kill_timer(IDT_IDLE_STYLE);
            if self.state.collapsed_visual != CollapsedVisualState::Compact {
                self.enter_collapsed_visual(CollapsedVisualState::Compact);
            }
            self.collapsed_hovered = true;
            let cue = self.state.pomodoro.eye_cue(now);
            let ops = self
                .eyes
                .on_hover_enter(now, animations_enabled(), IdleStyle::Compact, cue);
            let _ = self.state.set_hover(hit);
            self.apply_eye_ops(ops);
            return;
        }

        if self.state.set_hover(hit) {
            self.paint_now();
        }
    }

    fn on_left_click_up(&mut self, x: f32, y: f32) {
        match self.state.mode {
            AppMode::Collapsed => self.expand(None, true, false),
            AppMode::Expanded => {
                let target = self.renderer.hit_zones().hit_test(&self.state, x, y);
                match target {
                    HoverTarget::Tab(tab) => self.switch_tab(tab),
                    HoverTarget::SleepBtn => self.enter_disabled(),
                    HoverTarget::CollapseBtn => self.collapse(),
                    HoverTarget::Pomodoro(action) => self.on_pomodoro_action(action),
                    HoverTarget::Hardware(action) => self.on_hardware_action(action),
                    HoverTarget::Brightness(action) => self.on_brightness_action(action),
                    HoverTarget::Currency(action) => self.on_currency_action(action),
                    HoverTarget::Ai(action) => self.on_ai_action(action),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn on_key_down(&mut self, vk: u16) {
        if self.state.mode != AppMode::Expanded {
            return;
        }
        if vk == VK_ESCAPE.0 {
            self.collapse();
        } else if vk == VK_TAB.0 {
            // SAFETY: Checks MSB for Shift key down state.
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            let next = if shift {
                self.state.active_tab.prev()
            } else {
                self.state.active_tab.next()
            };
            self.switch_tab(next);
        } else if (b'1' as u16..=b'5' as u16).contains(&vk) {
            if let Some(tab) = Tab::from_digit((vk - b'0' as u16) as u8) {
                self.switch_tab(tab);
            }
        }
    }

    fn switch_tab(&mut self, next: Tab) {
        let prev = self.state.active_tab;
        if !self.state.set_tab(next) {
            return;
        }
        if prev == Tab::Bright {
            self.kill_timer(IDT_BRIGHTNESS_DEBOUNCE);
            self.state.brightness.close_tab();
        }
        if prev == Tab::Hardware {
            self.stop_hardware_poll();
        }
        if prev == Tab::Focus {
            self.kill_timer(IDT_POMODORO_UI);
        }
        if next == Tab::Bright {
            self.state
                .brightness
                .open_tab(UiNotifier(self.hwnd.0 as isize), self.worker_queue.clone());
        }
        if next == Tab::Hardware {
            self.start_hardware_poll();
        }
        if next == Tab::Fx {
            self.state.currency.open_tab(
                self.state.storage_dir.clone(),
                UiNotifier(self.hwnd.0 as isize),
                self.worker_queue.clone(),
                now_unix_secs(),
            );
        }
        self.sync_pomodoro_timers(Instant::now());
        self.sync_edit_popup(false);
        self.paint_now();
    }

    fn on_pomodoro_action(&mut self, action: PomodoroAction) {
        let now = Instant::now();
        let utc = now_utc_secs();
        self.kill_timer(IDT_ALERT_AUTOCOLLAPSE);

        match action {
            PomodoroAction::Phase(phase) => self.state.pomodoro.select_phase(phase),
            PomodoroAction::StartPause => self.state.pomodoro.start_or_pause(now, utc),
            PomodoroAction::Reset => self.state.pomodoro.reset(),
            PomodoroAction::Preset(idx) => self.state.pomodoro.select_preset(idx),
        }
        self.sync_pomodoro_timers(now);
        self.sync_eye_cue_transition(now);
        self.paint_now();
    }

    fn on_hardware_action(&mut self, action: HardwareAction) {
        let now = Instant::now();
        match action {
            HardwareAction::Sort(sort) => {
                self.state.hardware.set_sort(sort);
                self.paint_now();
            }
            HardwareAction::EndRow(idx) => {
                if self.state.hardware.on_end_click(idx, now) {
                    self.paint_now();
                }
            }
        }
    }

    fn on_currency_action(&mut self, action: CurrencyAction) {
        let notifier = UiNotifier(self.hwnd.0 as isize);
        let dir = self.state.storage_dir.clone();
        let unix = now_unix_secs();
        match action {
            CurrencyAction::FocusAmount => self.edit_popup.focus_input(),
            CurrencyAction::CycleBase => {
                self.state
                    .currency
                    .cycle_base(dir, notifier, self.worker_queue.clone(), unix);
            }
            CurrencyAction::Swap => {
                self.state
                    .currency
                    .swap_currencies(dir, notifier, self.worker_queue.clone(), unix);
            }
            CurrencyAction::CycleQuote => {
                self.state
                    .currency
                    .cycle_quote(dir, notifier, self.worker_queue.clone(), unix);
            }
            CurrencyAction::CopyResult => {
                let text = self.state.currency.converted_display();
                if text != "--" && copy_text_to_clipboard(self.hwnd, &text) {
                    self.state.currency.status_msg = Some("Copied.".to_string());
                }
            }
            CurrencyAction::Refresh => {
                let _ = self.state.currency.manual_refresh(
                    dir,
                    notifier,
                    self.worker_queue.clone(),
                    Instant::now(),
                    unix,
                );
            }
        }
        self.paint_now();
    }

    fn on_ai_action(&mut self, action: AiAction) {
        let dir = self.state.storage_dir.clone();
        match action {
            AiAction::Mode(m) => {
                self.state.ai.mode = m;
                self.state.ai.status_msg = None;
                self.state.ai.is_rate_limited = false;
                self.sync_edit_popup(true);
            }
            AiAction::CycleLang => {
                self.state
                    .ai
                    .cycle_target_lang(&dir, &mut self.state.config);
            }
            AiAction::ToggleSettings => {
                self.state.ai.settings_open = !self.state.ai.settings_open;
                self.state.ai.status_msg = None;
                if !self.state.ai.settings_open {
                    // Wipe any unsaved key text immediately when cancelling settings.
                    self.edit_popup.set_text("");
                }
                self.sync_edit_popup(self.state.ai.settings_open);
            }
            AiAction::FocusInput => self.edit_popup.focus_input(),
            AiAction::Send => self.submit_ai_from_edit(),
            AiAction::CopyResponse => {
                if !self.state.ai.response_text.is_empty()
                    && copy_text_to_clipboard(self.hwnd, &self.state.ai.response_text)
                {
                    self.state.ai.status_msg = Some("Copied.".to_string());
                    self.state.ai.is_rate_limited = false;
                }
            }
            AiAction::OpenAiStudio => {
                let _ = open_external_url(AI_STUDIO_URL);
            }
            AiAction::SaveKey => self.save_key_from_edit(),
            AiAction::SwitchToOllama => {
                self.state.ai.set_provider(
                    crate::modules::ai_translate::AiProvider::Ollama,
                    &dir,
                    &mut self.state.config,
                );
                self.sync_edit_popup(true);
            }
            AiAction::SetProvider(prov) => {
                self.state
                    .ai
                    .set_provider(prov, &dir, &mut self.state.config);
                self.sync_edit_popup(true);
            }
            AiAction::ToggleModel => {
                self.state
                    .ai
                    .toggle_gemini_model(&dir, &mut self.state.config);
            }
            AiAction::ClearKey => {
                self.state.ai.clear_api_key(&dir, &mut self.state.config);
                self.sync_edit_popup(false);
            }
        }
        self.paint_now();
    }

    fn on_edit_submit(&mut self) {
        match self.state.active_tab {
            Tab::Fx => {
                let txt = self.edit_popup.text();
                self.state.currency.set_amount_text(&txt);
                self.paint_now();
            }
            Tab::Ask => {
                if self.state.ai.needs_onboarding() || self.state.ai.settings_open {
                    self.save_key_from_edit();
                } else {
                    self.submit_ai_from_edit();
                }
                self.paint_now();
            }
            _ => {}
        }
    }

    fn submit_ai_from_edit(&mut self) {
        let input = self.edit_popup.text();
        self.state.ai.submit(
            &input,
            Instant::now(),
            UiNotifier(self.hwnd.0 as isize),
            self.worker_queue.clone(),
        );
    }

    fn save_key_from_edit(&mut self) {
        let raw = self.edit_popup.text();
        self.edit_popup.set_text("");
        let dir = self.state.storage_dir.clone();
        match self
            .state
            .ai
            .save_api_key(&raw, &dir, &mut self.state.config)
        {
            Ok(()) => {
                self.sync_edit_popup(true);
            }
            Err(msg) => {
                self.state.ai.status_msg = Some(msg);
            }
        }
    }

    fn sync_edit_popup(&mut self, focus: bool) {
        if self.state.mode != AppMode::Expanded {
            self.edit_popup.hide();
            return;
        }
        let (well_dip, mode, text_override) = match self.state.active_tab {
            Tab::Fx => (
                self.renderer.hit_zones().currency.amount_well,
                EditMode::CurrencyAmount,
                Some(self.state.currency.amount_text.as_str()),
            ),
            Tab::Ask => {
                let well = self
                    .renderer
                    .hit_zones()
                    .ai
                    .active_edit_well(&self.state.ai);
                let em = if self.state.ai.needs_onboarding() || self.state.ai.settings_open {
                    EditMode::ApiKeyMasked
                } else if self.state.ai.mode == AiMode::Ask {
                    EditMode::AiPrompt
                } else {
                    EditMode::TranslatePrompt
                };
                let text = if em.is_masked() {
                    Some("")
                } else if self.edit_popup.current_mode() == Some(EditMode::CurrencyAmount)
                    || self.edit_popup.current_mode() == Some(EditMode::ApiKeyMasked)
                {
                    Some(self.state.ai.prompt_text.as_str())
                } else {
                    None
                };
                (well, em, text)
            }
            _ => {
                self.edit_popup.hide();
                return;
            }
        };

        let mut win_rect = RECT::default();
        // SAFETY: Reads main window screen origin for exact owned-popup placement.
        if unsafe { GetWindowRect(self.hwnd, &mut win_rect) }.is_err() {
            return;
        }
        let s = self.state.layout.dpi_scale;
        let screen_rect = dip_to_screen(win_rect, well_dip, s);
        self.edit_popup
            .show_at(screen_rect, mode, text_override, focus);
    }

    fn start_hardware_poll(&mut self) {
        self.state
            .hardware
            .open_tab(UiNotifier(self.hwnd.0 as isize), self.worker_queue.clone());
        // SAFETY: 1000ms poll runs strictly while Expanded on Tab::Hardware.
        unsafe { SetTimer(Some(self.hwnd), IDT_HW_POLL, 1_000, None) };
    }

    fn stop_hardware_poll(&mut self) {
        self.kill_timer(IDT_HW_POLL);
        self.state.hardware.close_tab();
    }

    fn on_brightness_action(&mut self, action: BrightnessAction) {
        match action {
            BrightnessAction::CycleMonitor => {
                self.kill_timer(IDT_BRIGHTNESS_DEBOUNCE);
                self.state.brightness.cycle_monitor();
                self.paint_now();
            }
            BrightnessAction::Preset(pct) => {
                if self.state.brightness.set_slider_live(pct) {
                    self.arm_brightness_debounce();
                    self.paint_now();
                }
            }
            BrightnessAction::Slider => {}
        }
    }

    fn on_pomodoro_completed(&mut self, now: Instant) {
        self.kill_timer(IDT_POMODORO_UI);
        self.kill_timer(IDT_POMODORO_WAKE);

        if matches!(
            self.state.mode,
            AppMode::Disabled | AppMode::FullscreenHidden
        ) {
            return;
        }
        let body = format!("{} session finished.", self.state.pomodoro.phase.label());
        self.tray.show_balloon("Robi Focus", &body);
        play_notification_chime();

        if self.state.mode == AppMode::Collapsed {
            self.expand(Some(Tab::Focus), false, false);
        } else {
            self.state.active_tab = Tab::Focus;
            self.sync_edit_popup(false);
            self.paint_now();
        }
        self.sync_eye_cue_transition(now);
        // SAFETY: One-shot 8s auto-collapse timer cleared on first tick.
        unsafe {
            SetTimer(
                Some(self.hwnd),
                IDT_ALERT_AUTOCOLLAPSE,
                ALERT_AUTOCOLLAPSE_MS,
                None,
            )
        };
    }

    fn on_system_resume(&mut self) {
        let now = Instant::now();
        let completed = self
            .state
            .pomodoro
            .reconcile_after_resume(now, now_utc_secs());
        if completed {
            self.on_pomodoro_completed(now);
        } else {
            self.sync_pomodoro_timers(now);
            self.sync_eye_cue_transition(now);
            if self.state.mode == AppMode::Expanded && self.state.active_tab == Tab::Focus {
                self.paint_now();
            }
        }
    }

    fn sync_pomodoro_timers(&mut self, now: Instant) {
        if !self.state.pomodoro.is_running() {
            self.kill_timer(IDT_POMODORO_UI);
            self.kill_timer(IDT_POMODORO_WAKE);
            return;
        }
        if self.state.mode == AppMode::Expanded && self.state.active_tab == Tab::Focus {
            self.kill_timer(IDT_POMODORO_WAKE);
            // SAFETY: 1s UI repaint runs strictly while Expanded on Tab::Focus.
            unsafe { SetTimer(Some(self.hwnd), IDT_POMODORO_UI, 1_000, None) };
        } else {
            self.kill_timer(IDT_POMODORO_UI);
            let wait_ms = self
                .state
                .pomodoro
                .remaining_ms(now)
                .clamp(100, USER_TIMER_MAX_MS) as u32;
            // SAFETY: Single one-shot completion timer; zero 1s repaints while collapsed.
            unsafe { SetTimer(Some(self.hwnd), IDT_POMODORO_WAKE, wait_ms, None) };
        }
    }

    fn sync_eye_cue_transition(&mut self, now: Instant) {
        let cue = self.state.pomodoro.eye_cue(now);
        let prev = self.last_eye_cue;
        self.last_eye_cue = cue;
        if prev != PomodoroEyeCue::None
            && cue == PomodoroEyeCue::None
            && self.state.mode == AppMode::Collapsed
            && !self.collapsed_hovered
        {
            self.arm_collapsed_idle_timers(now);
        } else if prev != cue && self.state.mode == AppMode::Collapsed {
            self.paint_now();
        }
    }

    fn handle_hotkey(&mut self, action: HotkeyAction) {
        match action {
            HotkeyAction::ToggleExpand => match self.state.mode {
                AppMode::Disabled => self.wake_from_disabled(),
                AppMode::FullscreenHidden => {}
                AppMode::Collapsed | AppMode::AnimatingCollapse => self.expand(None, true, false),
                AppMode::Expanded | AppMode::AnimatingExpand => self.collapse(),
            },
            HotkeyAction::ToggleSleep => {
                if self.state.mode == AppMode::Disabled {
                    self.wake_from_disabled();
                } else {
                    self.enter_disabled();
                }
            }
            HotkeyAction::QuickAsk => {
                if self.state.mode == AppMode::Disabled {
                    self.wake_from_disabled();
                }
                if self.state.mode != AppMode::FullscreenHidden {
                    self.expand(Some(Tab::Ask), true, true);
                }
            }
        }
    }

    fn handle_menu_command(&mut self, cmd: u32) {
        match cmd {
            IDM_TOGGLE_EXPAND => {
                if self.state.mode == AppMode::Disabled {
                    self.wake_from_disabled();
                } else if self.state.is_expanded_or_expanding() {
                    self.collapse();
                } else {
                    self.expand(None, true, false);
                }
            }
            IDM_TOGGLE_SLEEP => {
                if self.state.mode == AppMode::Disabled {
                    self.wake_from_disabled();
                } else {
                    self.enter_disabled();
                }
            }
            IDM_IDLE_COMPACT => self.set_idle_style(IdleStyle::Compact),
            IDM_IDLE_HAIRLINE => self.set_idle_style(IdleStyle::Hairline),
            IDM_IDLE_AUTOHIDE => self.set_idle_style(IdleStyle::AutoHide),
            IDM_TOGGLE_AUTOSTART => self.toggle_autostart(),
            IDM_EXIT => {
                self.edit_popup.hide();
                self.kill_all_timers();
                self.state.brightness.close_tab();
                self.state.hardware.close_tab();
                self.state.currency.cancel_inflight();
                self.state.ai.cancel_inflight();
                // SAFETY: Destroys our main HWND on the UI thread, triggering WM_DESTROY.
                let _ = unsafe { DestroyWindow(self.hwnd) };
            }
            _ => {}
        }
    }

    fn open_tray_menu(&mut self) {
        let cmd = self.tray.show_context_menu(
            self.state.mode == AppMode::Disabled,
            self.state.is_expanded_or_expanding(),
            self.state.idle_style,
            self.state.autostart_enabled,
        );
        if cmd != 0 {
            self.handle_menu_command(cmd);
        }
    }

    fn set_idle_style(&mut self, style: IdleStyle) {
        self.state.idle_style = style;
        self.state.config.general.idle_style = style.as_config_str().to_string();
        let _ = config::save(&self.state.storage_dir, &self.state.config);
        self.kill_timer(IDT_IDLE_STYLE);
        if self.state.mode == AppMode::Collapsed {
            self.enter_collapsed_visual(CollapsedVisualState::Compact);
            self.arm_collapsed_idle_timers(Instant::now());
        }
    }

    fn toggle_autostart(&mut self) {
        let next = !self.state.autostart_enabled;
        if autostart::set_autostart_enabled(next).is_ok() {
            self.state.autostart_enabled = next;
            self.state.config.general.autostart_enabled = next;
            let _ = config::save(&self.state.storage_dir, &self.state.config);
        }
    }

    fn arm_collapsed_idle_timers(&mut self, now: Instant) {
        self.kill_timer(IDT_IDLE_STYLE);
        let cue = self.state.pomodoro.eye_cue(now);
        self.last_eye_cue = cue;
        if should_arm_oled_idle(self.state.idle_style, self.collapsed_hovered, cue) {
            let eye_ops = self.eyes.cancel_all();
            self.apply_eye_ops(eye_ops);
            let wait_ms = self.state.config.general.idle_timeout_secs.max(3) * 1_000;
            // SAFETY: One-shot timer killed on first tick; transitions to Hairline or AutoHidden.
            unsafe { SetTimer(Some(self.hwnd), IDT_IDLE_STYLE, wait_ms, None) };
            return;
        }
        let ops = self
            .eyes
            .on_collapsed_idle(self.state.idle_style, cue, animations_enabled());
        self.apply_eye_ops(ops);
    }

    fn enter_collapsed_visual(&mut self, target: CollapsedVisualState) {
        let now = Instant::now();
        self.state.collapsed_visual = target;
        let shift = if target == CollapsedVisualState::Compact {
            self.state.pixel_shift_px
        } else {
            0
        };
        let (w, h, top) = match target {
            CollapsedVisualState::Compact => (COLLAPSED_W_DIP, COLLAPSED_H_DIP, COLLAPSED_TOP_DIP),
            CollapsedVisualState::Hairline => (HAIRLINE_W_DIP, HAIRLINE_H_DIP, HAIRLINE_TOP_DIP),
            CollapsedVisualState::AutoHidden => (
                AUTOHIDE_HOTZONE_W_DIP,
                AUTOHIDE_HOTZONE_H_DIP,
                AUTOHIDE_TOP_DIP,
            ),
        };
        if target != CollapsedVisualState::Compact {
            let ops = self.eyes.cancel_all();
            self.apply_eye_ops(ops);
            self.anim = None;
            self.stop_anim_timer_if_idle();
        }
        let rect = compute_pill_rect_shifted(self.state.layout, w, h, top, shift);
        set_window_rect(self.hwnd, rect, false);
        self.paint_frame(AnimFrame::COLLAPSED, now);
    }

    fn expand(&mut self, tab: Option<Tab>, activate: bool, focus_edit: bool) {
        let prev_tab = self.state.active_tab;
        if let Some(t) = tab {
            self.state.active_tab = t;
        }
        self.focus_edit_on_settle = focus_edit;
        self.state.hover = HoverTarget::None;
        self.state.collapsed_visual = CollapsedVisualState::Compact;
        self.collapsed_hovered = false;
        self.kill_timer(IDT_IDLE_STYLE);
        self.edit_popup.hide();
        let eye_ops = self.eyes.cancel_all();
        self.apply_eye_ops(eye_ops);

        if prev_tab == Tab::Bright && self.state.active_tab != Tab::Bright {
            self.state.brightness.close_tab();
        }
        if prev_tab == Tab::Hardware && self.state.active_tab != Tab::Hardware {
            self.stop_hardware_poll();
        }
        if self.state.active_tab == Tab::Bright {
            self.state
                .brightness
                .open_tab(UiNotifier(self.hwnd.0 as isize), self.worker_queue.clone());
        }
        if self.state.active_tab == Tab::Hardware {
            self.start_hardware_poll();
        }
        if self.state.active_tab == Tab::Fx {
            self.state.currency.open_tab(
                self.state.storage_dir.clone(),
                UiNotifier(self.hwnd.0 as isize),
                self.worker_queue.clone(),
                now_unix_secs(),
            );
        }

        let expanded_rect = compute_pill_rect(
            self.state.layout,
            EXPANDED_W_DIP,
            EXPANDED_H_DIP,
            EXPANDED_TOP_DIP,
        );
        set_window_rect(self.hwnd, expanded_rect, activate);

        if activate {
            set_no_activate(self.hwnd, false);
            // SAFETY: Explicit click/hotkey grants foreground focus for Esc/1-5/Tab.
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOW) };
            // SAFETY: Brings expanded card to foreground so local shortcuts fire reliably.
            let _ = unsafe { SetForegroundWindow(self.hwnd) };
        } else {
            set_no_activate(self.hwnd, true);
            // SAFETY: Non-activating alert expand preserves active app focus.
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        }

        if !animations_enabled() {
            self.anim = None;
            self.state.mode = AppMode::Expanded;
            self.state.mark_dirty();
            self.stop_anim_timer_if_idle();
            self.sync_pomodoro_timers(Instant::now());
            self.paint_frame(AnimFrame::EXPANDED, Instant::now());
            let want_focus = self.focus_edit_on_settle;
            self.focus_edit_on_settle = false;
            self.sync_edit_popup(want_focus);
            return;
        }

        let from = self
            .anim
            .as_ref()
            .map(MorphAnim::current)
            .unwrap_or(AnimFrame::COLLAPSED);
        self.anim = Some(MorphAnim::start(
            Instant::now(),
            from,
            AnimFrame::EXPANDED,
            true,
        ));
        self.state.mode = AppMode::AnimatingExpand;
        self.state.mark_dirty();
        self.paint_frame(from, Instant::now());
        self.start_animation_timer();
    }

    fn collapse(&mut self) {
        self.focus_edit_on_settle = false;
        self.edit_popup.hide();
        self.state.hover = HoverTarget::None;
        self.kill_timer(IDT_POMODORO_UI);
        self.kill_timer(IDT_BRIGHTNESS_DEBOUNCE);
        self.kill_timer(IDT_ALERT_AUTOCOLLAPSE);
        self.stop_hardware_poll();
        self.state.brightness.close_tab();

        if !animations_enabled() {
            self.finish_collapse();
            return;
        }

        let from = self
            .anim
            .as_ref()
            .map(MorphAnim::current)
            .unwrap_or(AnimFrame::EXPANDED);
        self.anim = Some(MorphAnim::start(
            Instant::now(),
            from,
            AnimFrame::COLLAPSED,
            false,
        ));
        self.state.mode = AppMode::AnimatingCollapse;
        self.state.mark_dirty();
        self.paint_frame(from, Instant::now());
        self.start_animation_timer();
    }

    fn finish_collapse(&mut self) {
        let now = Instant::now();
        self.edit_popup.hide();
        self.anim = None;
        self.state.mode = AppMode::Collapsed;
        self.state.collapsed_visual = CollapsedVisualState::Compact;
        self.state.hover = HoverTarget::None;
        self.collapsed_hovered = false;
        self.state.mark_dirty();

        // Discrete OLED pixel shift on return to Collapsed (zero periodic timers).
        self.state.pixel_shift_px = self
            .state
            .pixel_shift
            .next_offset_px(self.state.config.general.oled_pixel_shift);

        self.paint_frame(AnimFrame::COLLAPSED, now);
        set_no_activate(self.hwnd, true);
        let collapsed_rect = compute_pill_rect_shifted(
            self.state.layout,
            COLLAPSED_W_DIP,
            COLLAPSED_H_DIP,
            COLLAPSED_TOP_DIP,
            self.state.pixel_shift_px,
        );
        set_window_rect(self.hwnd, collapsed_rect, false);

        self.sync_pomodoro_timers(now);
        self.arm_collapsed_idle_timers(now);
        self.stop_anim_timer_if_idle();
    }

    fn enter_disabled(&mut self) {
        self.focus_edit_on_settle = false;
        self.edit_popup.hide();
        self.kill_all_timers();
        self.anim = None;
        self.collapsed_hovered = false;
        let _ = self.eyes.cancel_all();
        self.stop_hardware_poll();
        self.state.brightness.close_tab();
        self.state.currency.cancel_inflight();
        self.state.ai.cancel_inflight();
        self.state.mode = AppMode::Disabled;
        self.state.hover = HoverTarget::None;
        set_no_activate(self.hwnd, true);
        // SAFETY: Hides window completely while parked on blocking GetMessageW.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.tray.update_tooltip(&build_tooltip(&self.state));
    }

    fn wake_from_disabled(&mut self) {
        let now = Instant::now();
        self.state.mode = AppMode::Collapsed;
        self.state.layout = monitor_bounds_for_window(self.hwnd);
        let rect = compute_pill_rect(
            self.state.layout,
            COLLAPSED_W_DIP,
            COLLAPSED_H_DIP,
            COLLAPSED_TOP_DIP,
        );
        set_no_activate(self.hwnd, true);
        set_window_rect(self.hwnd, rect, false);
        self.paint_frame(AnimFrame::COLLAPSED, now);
        // SAFETY: Restores collapsed pill without stealing focus.
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        self.tray.update_tooltip(&build_tooltip(&self.state));
        self.sync_fullscreen();
        if self.state.mode == AppMode::Collapsed {
            self.sync_pomodoro_timers(now);
            self.arm_collapsed_idle_timers(now);
        }
    }

    fn sync_fullscreen(&mut self) {
        if self.state.mode == AppMode::Disabled {
            return;
        }
        let fs = is_fullscreen_active(self.hwnd);
        if fs && self.state.mode != AppMode::FullscreenHidden {
            self.edit_popup.hide();
            self.kill_timer(IDT_POMODORO_UI);
            self.kill_timer(IDT_BRIGHTNESS_DEBOUNCE);
            self.kill_timer(IDT_ALERT_AUTOCOLLAPSE);
            let eye_ops = self.eyes.cancel_all();
            self.apply_eye_ops(eye_ops);
            self.anim = None;
            self.stop_anim_timer_if_idle();
            self.stop_hardware_poll();
            self.state.brightness.close_tab();
            self.state.mode = AppMode::FullscreenHidden;
            set_no_activate(self.hwnd, true);
            // SAFETY: Auto-hides pill during fullscreen apps/videos/games.
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.sync_pomodoro_timers(Instant::now());
        } else if !fs && self.state.mode == AppMode::FullscreenHidden {
            let now = Instant::now();
            self.state.mode = AppMode::Collapsed;
            self.state.collapsed_visual = CollapsedVisualState::Compact;
            self.state.pixel_shift_px = self
                .state
                .pixel_shift
                .next_offset_px(self.state.config.general.oled_pixel_shift);
            let rect = compute_pill_rect_shifted(
                self.state.layout,
                COLLAPSED_W_DIP,
                COLLAPSED_H_DIP,
                COLLAPSED_TOP_DIP,
                self.state.pixel_shift_px,
            );
            set_window_rect(self.hwnd, rect, false);
            self.paint_frame(AnimFrame::COLLAPSED, now);
            // SAFETY: Restores collapsed pill after exiting fullscreen without stealing focus.
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
            self.arm_collapsed_idle_timers(now);
        }
    }

    fn on_animation_tick(&mut self, now: Instant) {
        let mut needs_paint = false;

        if self.eyes.is_blinking() {
            let _ = self.eyes.tick_blink(now);
            needs_paint = true;
        }

        if let Some(anim) = self.anim.as_mut() {
            let (frame, settled) = anim.sample(now);
            if settled {
                match self.state.mode {
                    AppMode::AnimatingExpand => {
                        self.anim = None;
                        self.state.mode = AppMode::Expanded;
                        self.sync_pomodoro_timers(now);
                        self.paint_frame(AnimFrame::EXPANDED, now);
                        let want_focus = self.focus_edit_on_settle;
                        self.focus_edit_on_settle = false;
                        self.sync_edit_popup(want_focus);
                        needs_paint = false;
                    }
                    AppMode::AnimatingCollapse => {
                        self.finish_collapse();
                        needs_paint = false;
                    }
                    _ => self.anim = None,
                }
            } else {
                self.paint_frame(frame, now);
                needs_paint = false;
            }
        }

        if needs_paint {
            self.paint_now();
        }
        self.stop_anim_timer_if_idle();
    }

    fn apply_eye_ops(&mut self, ops: EyeTimerOps) {
        if ops.cancel_idle_timers {
            self.kill_timer(IDT_EYE_BLINK_DELAY);
            self.kill_timer(IDT_EYE_SLEEP);
        }
        if ops.arm_blink_delay_4s {
            // SAFETY: One-shot 4s blink timer; killed on first tick.
            unsafe {
                SetTimer(
                    Some(self.hwnd),
                    IDT_EYE_BLINK_DELAY,
                    EYE_BLINK_DELAY_MS,
                    None,
                )
            };
        }
        if ops.arm_sleep_10s {
            // SAFETY: One-shot 10s sleep timer; killed on first tick.
            unsafe { SetTimer(Some(self.hwnd), IDT_EYE_SLEEP, EYE_SLEEP_DELAY_MS, None) };
        }
        if ops.start_blink_anim {
            self.start_animation_timer();
        }
        if ops.repaint {
            self.paint_now();
        }
        if ops.stop_blink_anim {
            self.stop_anim_timer_if_idle();
        }
    }

    fn any_animation_active(&self) -> bool {
        self.anim.is_some() || self.eyes.is_blinking()
    }

    fn start_animation_timer(&self) {
        // SAFETY: Temporary 16ms (~60Hz) timer strictly killed when any_animation_active() is false.
        unsafe { SetTimer(Some(self.hwnd), IDT_ANIMATION, 16, None) };
    }

    fn stop_anim_timer_if_idle(&self) {
        if !self.any_animation_active() {
            self.kill_timer(IDT_ANIMATION);
        }
    }

    fn arm_brightness_debounce(&self) {
        // SAFETY: Resets one-shot 65ms debounce timer on each slider drag update.
        unsafe {
            SetTimer(
                Some(self.hwnd),
                IDT_BRIGHTNESS_DEBOUNCE,
                BRIGHTNESS_DEBOUNCE_MS,
                None,
            )
        };
    }

    fn kill_timer(&self, id: usize) {
        // SAFETY: Harmlessly clears timer even if not currently active.
        let _ = unsafe { KillTimer(Some(self.hwnd), id) };
    }

    fn kill_all_timers(&self) {
        for id in [
            IDT_ANIMATION,
            IDT_EYE_BLINK_DELAY,
            IDT_EYE_SLEEP,
            IDT_POMODORO_WAKE,
            IDT_POMODORO_UI,
            IDT_ALERT_AUTOCOLLAPSE,
            IDT_BRIGHTNESS_DEBOUNCE,
            IDT_HW_POLL,
            IDT_IDLE_STYLE,
        ] {
            self.kill_timer(id);
        }
    }

    fn paint_now(&mut self) {
        let frame = self.current_frame();
        self.paint_frame(frame, Instant::now());
    }

    fn paint_frame(&mut self, frame: AnimFrame, now: Instant) {
        let cue = self.state.pomodoro.eye_cue(now);
        let eye_vis = if self.state.mode == AppMode::Collapsed
            && self.state.collapsed_visual != CollapsedVisualState::Compact
        {
            None
        } else {
            self.eyes.visual(now, IdleStyle::Compact, cue)
        };
        if self
            .renderer
            .render(&self.state, frame, eye_vis, now)
            .is_ok()
        {
            self.state.is_dirty = false;
        }
    }

    fn current_frame(&self) -> AnimFrame {
        if let Some(anim) = &self.anim {
            return anim.current();
        }
        match self.state.mode {
            AppMode::Expanded => AnimFrame::EXPANDED,
            _ => AnimFrame::COLLAPSED,
        }
    }

    fn reposition_for_current_mode(&self) {
        let (w, h, top) = if self.state.is_expanded_or_expanding()
            || self.state.mode == AppMode::AnimatingCollapse
        {
            (EXPANDED_W_DIP, EXPANDED_H_DIP, EXPANDED_TOP_DIP)
        } else {
            (COLLAPSED_W_DIP, COLLAPSED_H_DIP, COLLAPSED_TOP_DIP)
        };
        let rect = compute_pill_rect(self.state.layout, w, h, top);
        set_window_rect(self.hwnd, rect, false);
    }

    fn ensure_mouse_tracking(&mut self) {
        if self.tracking_mouse {
            return;
        }
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: cbSize initialized and tme lives on the stack.
        if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
            self.tracking_mouse = true;
        }
    }
}

fn dip_to_screen(win_rect: RECT, well: DipRect, scale: f32) -> RECT {
    let inset = 2.0;
    let left = win_rect.left + ((well.left + inset) * scale).round() as i32;
    let top = win_rect.top + ((well.top + inset) * scale).round() as i32;
    let right = win_rect.left + ((well.right - inset) * scale).round() as i32;
    let bottom = win_rect.top + ((well.bottom - inset) * scale).round() as i32;
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn set_window_rect(hwnd: HWND, rect: RECT, activate: bool) {
    let mut flags = SWP_NOZORDER;
    if !activate {
        flags |= SWP_NOACTIVATE;
    }
    // SAFETY: Moves/resizes our own top-level HWND on the UI thread.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            flags,
        )
    };
}

fn unpack_dip_coords(lparam: LPARAM, dpi_scale: f32) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x / dpi_scale, y / dpi_scale)
}

fn build_tooltip(state: &AppState) -> String {
    let status = if state.mode == AppMode::Disabled {
        "Robi (Sleeping)"
    } else {
        "Robi"
    };
    if state.hotkey_conflicts.is_empty() {
        status.to_string()
    } else {
        format!("{status} - Hotkey conflict: {}", state.hotkey_conflicts)
    }
}
