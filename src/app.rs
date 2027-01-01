use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetWindowRect, KillTimer, PostQuitMessage, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, HTCLIENT, HWND_TOPMOST, PBT_APMPOWERSTATUSCHANGE,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, SWP_NOACTIVATE, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, WA_INACTIVE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_COMMAND, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_POWERBROADCAST,
    WM_RBUTTONUP, WM_TIMER,
};

use crate::modules::ai_translate::{AiMode, StatusTone, AI_STUDIO_URL};
use crate::modules::currency::now_unix_secs;
use crate::modules::gaming::{GamingEventOutcome, HudPosition};
use crate::modules::link::protocol::{Psk256, MAX_CLIP_BYTES};
use crate::modules::link::server::{LinkServerHandle, PAIR_TIMEOUT_MS};
use crate::modules::link::{build_pairing_uri, discover_lan_ipv4, encode_qr_matrix};
use crate::modules::lyrics::now_unix_ms;
use crate::modules::pomodoro::{now_utc_secs, PomodoroEyeCue};
use crate::modules::updater::{self, UpdateAction, UpdateCheckOutcome};
use crate::modules::{UiNotifier, WorkerEvent, WorkerEventQueue};
use crate::render::animation::{
    AnimFrame, AnimKind, MorphAnim, ANIM_TICK_MS, AUTOHIDE_HOTZONE_H_DIP, AUTOHIDE_HOTZONE_W_DIP,
    AUTOHIDE_TOP_DIP, COLLAPSED_H_DIP, COLLAPSED_IDLE_W_DIP, COLLAPSED_LYRICS_W_DIP,
    COLLAPSED_POMO_W_DIP, COLLAPSED_TOP_DIP, EXPANDED_H_DIP, EXPANDED_TOP_DIP, EXPANDED_W_DIP,
    HAIRLINE_H_DIP, HAIRLINE_TOP_DIP, HAIRLINE_W_DIP, HOVER_LEAVE_DEBOUNCE_MS,
    HOVER_PEEK_WIN_W_DIP, HOVER_PEEK_W_DIP, SWAP_H_DIP, SWAP_W_DIP,
};
use crate::render::dwrite::FONT_PRESETS;
use crate::render::eyes::{
    oled_idle_target, should_arm_oled_idle, CollapsedVisualState, EyeController, EyeTimerOps,
    IdleStyle, EYE_BLINK_DELAY_MS, EYE_SLEEP_DELAY_MS,
};
use crate::render::views::ai_translate::AiAction;
use crate::render::views::currency::CurrencyAction;
use crate::render::views::gaming_hud::{GAMING_HUD_H_DIP, GAMING_HUD_TOP_DIP, GAMING_HUD_W_DIP};
use crate::render::views::hardware::HardwareAction;
use crate::render::views::notes::NotesAction;
use crate::render::views::pomodoro::PomodoroAction;
use crate::render::views::quick_controls::QuickAction;
use crate::render::views::DipRect;
use crate::render::Renderer;
use crate::state::{AppMode, AppState, HoverTarget, LinkModalAction, PairingModalData, Tab};
use crate::storage::config;
use crate::win32::audio::play_notification_chime;
use crate::win32::autostart;
use crate::win32::clipboard::{
    clipboard_sequence_number, read_text_from_clipboard, should_ignore_clipboard_update,
    should_skip_sensitive_clipboard,
};
use crate::win32::dpapi::{
    fill_csprng, unprotect_secret_b64_with_entropy, volatile_zeroize, LINK_DPAPI_ENTROPY,
};
use crate::win32::edit_ctrl::{EditMode, EditPopup};
use crate::win32::fullscreen::{
    clear_fullscreen_check_pending, is_fullscreen_active, FullscreenHook,
};
use crate::win32::guards::ClipboardListenerGuard;
use crate::win32::hotkey::{HotkeyAction, HotkeyManager};
use crate::win32::tray::{
    TrayIcon, TrayMenuState, IDM_CHECK_UPDATES, IDM_EXIT, IDM_FONT_PRESET_BASE, IDM_IDLE_AUTOHIDE,
    IDM_IDLE_COMPACT, IDM_IDLE_HAIRLINE, IDM_LINK_AUTO_PUSH, IDM_LINK_PAIR, IDM_LINK_PUSH_CLIP,
    IDM_LINK_SEND_FILE, IDM_LINK_TOGGLE, IDM_LINK_UNPAIR, IDM_OPEN_NOTIFY_SETTINGS,
    IDM_OPEN_UPDATE, IDM_TOGGLE_AUTOSTART, IDM_TOGGLE_EXPAND, IDM_TOGGLE_GAMING,
    IDM_TOGGLE_GAMING_POS, IDM_TOGGLE_HIDE_FULLSCREEN, IDM_TOGGLE_LYRICS, IDM_TOGGLE_SLEEP,
};
use crate::win32::window::{
    animations_enabled, assert_topmost, capture_mouse, compute_gaming_hud_rect,
    compute_pill_rect_shifted, copy_text_to_clipboard, monitor_bounds_for_window,
    open_external_url, open_settings_uri, pick_file_for_link, release_mouse, set_click_through,
    set_no_activate, IDT_ALERT_AUTOCOLLAPSE, IDT_ANIMATION, IDT_BRIGHTNESS_DEBOUNCE,
    IDT_EYE_BLINK_DELAY, IDT_EYE_SLEEP, IDT_GAMING_NOTIF_REVERT, IDT_HOVER_LEAVE, IDT_HW_POLL,
    IDT_IDLE_STYLE, IDT_LINK_PAIR_TIMEOUT, IDT_LYRICS_DEBOUNCE, IDT_LYRICS_TICK,
    IDT_NOTES_AUTOSAVE, IDT_POMODORO_UI, IDT_POMODORO_WAKE, WM_APP_EDIT_CHANGED,
    WM_APP_EDIT_ESCAPE, WM_APP_EDIT_FOCUS_LOST, WM_APP_EDIT_SUBMIT, WM_APP_FULLSCREEN_CHECK,
    WM_APP_TRAY, WM_APP_WORKER_EVENT,
};
use crate::win32::RobiError;

const BRIGHTNESS_DEBOUNCE_MS: u32 = 65;
const NOTES_AUTOSAVE_DEBOUNCE_MS: u32 = 800;
const LYRICS_DEBOUNCE_MS: u32 = 500;
const LYRICS_TICK_MS: u32 = 250;
const ALERT_AUTOCOLLAPSE_MS: u32 = 8_000;
const GAMING_NOTIF_REVERT_MS: u32 = 3_500;
const USER_TIMER_MAX_MS: u64 = 0x7FFF_FFFF;
const WM_CLIPBOARDUPDATE: u32 = 0x031D;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CollapsedPeekState {
    Idle,
    Expanding,
    Peeking,
    Shrinking,
}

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
    peek_state: CollapsedPeekState,
    current_win_w_dip: f32,
    current_win_h_dip: f32,
    focus_edit_on_settle: bool,
    last_eye_cue: PomodoroEyeCue,
    taskbar_created_msg: u32,
    link_server: Option<LinkServerHandle>,
    clip_listener: Option<ClipboardListenerGuard>,
}

impl App {
    pub fn new(hwnd: HWND) -> Result<Self, RobiError> {
        let layout = monitor_bounds_for_window(hwnd);
        let hotkeys = HotkeyManager::register_defaults(hwnd);
        let state = AppState::new(layout, hotkeys.conflicts());
        let renderer = Renderer::new(hwnd, layout.dpi_scale, &state.config.general.font_family)?;
        let tooltip = build_tooltip(&state);
        let tray = TrayIcon::new(hwnd, &tooltip)?;
        let fullscreen_hook = FullscreenHook::install(hwnd);
        let edit_popup = EditPopup::new(hwnd, layout.dpi_scale, renderer.resolved_font())?;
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
            peek_state: CollapsedPeekState::Idle,
            current_win_w_dip: COLLAPSED_IDLE_W_DIP,
            current_win_h_dip: COLLAPSED_H_DIP,
            focus_edit_on_settle: false,
            last_eye_cue: PomodoroEyeCue::None,
            taskbar_created_msg,
            link_server: None,
            clip_listener: None,
        };
        app.paint_now();
        app.sync_fullscreen();
        if app.state.mode == AppMode::Collapsed {
            app.arm_collapsed_idle_timers(Instant::now());
        }
        if app.state.mode != AppMode::Disabled && !std::env::args().any(|a| a == "--sleep") {
            if app.state.config.lyrics.enabled {
                app.start_lyrics_smtc();
            }
            if app.state.config.link.enabled {
                app.start_link_server_saved();
            }
            if updater::should_auto_check(&app.state.config.updates, now_unix_secs()) {
                app.start_update_check(false);
            }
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
                if self.state.mode == AppMode::Collapsed
                    && matches!(
                        self.peek_state,
                        CollapsedPeekState::Expanding | CollapsedPeekState::Peeking
                    )
                {
                    self.collapsed_hovered = false;
                    let _ = self.state.set_hover(HoverTarget::None);
                    // Anti-flicker 120ms one-shot debounce before shrinking back to 56 DIP.
                    self.arm_hover_leave_timer();
                    return LRESULT(0);
                }
                let was_collapsed_hover = self.collapsed_hovered;
                self.collapsed_hovered = false;
                let dirty = self.state.set_hover(HoverTarget::None);
                if was_collapsed_hover && self.state.mode == AppMode::Collapsed {
                    self.arm_collapsed_idle_timers(Instant::now());
                    if dirty && self.is_collapsed_lyrics_active() {
                        self.paint_now();
                    }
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
                } else if self.state.mode == AppMode::Expanded
                    && self.state.active_tab == Tab::Notes
                    && self.state.notes.show_summary_pane()
                {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                    let step = -(delta / 120.0) * 24.0;
                    let text_h = ((self.state.notes.active_note().summary.len() / 46 + 5) as f32
                        * 16.0)
                        .max(55.0);
                    let max_scroll = (text_h - 55.0).max(0.0);
                    let next =
                        (self.state.notes.summary_scroll_y_dip + step).clamp(0.0, max_scroll);
                    if (next - self.state.notes.summary_scroll_y_dip).abs() > 0.1 {
                        self.state.notes.summary_scroll_y_dip = next;
                        self.paint_now();
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if self.state.mode == AppMode::Expanded && self.state.active_tab == Tab::Quick {
                    let (x, y) = unpack_dip_coords(lparam, self.state.layout.dpi_scale);
                    let can_cycle = self.state.brightness.monitors.len() > 1;
                    match self.renderer.hit_zones().quick.hit_test(x, y, can_cycle) {
                        Some(QuickAction::BrightnessSlider) => {
                            let pct = self.renderer.hit_zones().quick.brightness_pct_from_x(x);
                            self.state.brightness.dragging = true;
                            capture_mouse(self.hwnd);
                            if self.state.brightness.set_slider_live(pct) {
                                self.arm_brightness_debounce();
                                self.paint_now();
                            }
                        }
                        Some(QuickAction::VolumeSlider) => {
                            let pct = self.renderer.hit_zones().quick.volume_pct_from_x(x);
                            self.state.quick.volume_dragging = true;
                            capture_mouse(self.hwnd);
                            if self.state.quick.set_volume_live(pct) {
                                self.paint_now();
                            }
                        }
                        _ => {}
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if self.state.brightness.dragging || self.state.quick.volume_dragging {
                    self.state.brightness.dragging = false;
                    self.state.quick.volume_dragging = false;
                    release_mouse();
                    self.paint_now();
                    return LRESULT(0);
                }
                let (x, y) = unpack_dip_coords(lparam, self.state.layout.dpi_scale);
                self.on_left_click_up(x, y);
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                if self.state.brightness.dragging || self.state.quick.volume_dragging {
                    self.state.brightness.dragging = false;
                    self.state.quick.volume_dragging = false;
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
                } else if self.state.active_tab == Tab::Notes
                    && self.edit_popup.current_mode() == Some(EditMode::NoteBody)
                {
                    let txt = self.edit_popup.text();
                    if self.state.notes.on_body_edited(&txt, now_unix_secs()) {
                        self.arm_notes_autosave();
                        self.paint_now();
                    }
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
                if ev == PBT_APMSUSPEND {
                    self.kill_timer(IDT_LYRICS_TICK);
                    self.kill_timer(IDT_LYRICS_DEBOUNCE);
                    self.state.lyrics.stop_smtc();
                    self.stop_link_server();
                    if self.state.mode == AppMode::GamingHud {
                        self.kill_timer(IDT_GAMING_NOTIF_REVERT);
                        self.stop_hardware_poll();
                        self.state.gaming.stop_notifications();
                    }
                } else if ev == PBT_APMRESUMEAUTOMATIC || ev == PBT_APMRESUMESUSPEND {
                    self.on_system_resume();
                } else if ev == PBT_APMPOWERSTATUSCHANGE
                    && self.state.mode == AppMode::Expanded
                    && self.state.active_tab == Tab::Quick
                {
                    self.state.quick.refresh_power_status();
                    self.paint_now();
                }
                LRESULT(1)
            }
            WM_APP_WORKER_EVENT => {
                let now = Instant::now();
                let mut repaint = false;
                for event in self.worker_queue.drain() {
                    match self
                        .state
                        .gaming
                        .apply_event(event.clone(), self.state.hardware.generation)
                    {
                        GamingEventOutcome::Repaint => {
                            if self.state.mode == AppMode::GamingHud {
                                repaint = true;
                            }
                            continue;
                        }
                        GamingEventOutcome::ShowPeek => {
                            if self.state.mode == AppMode::GamingHud {
                                // SAFETY: One-shot 3500ms revert timer; killed on fire or GamingHud exit.
                                unsafe {
                                    SetTimer(
                                        Some(self.hwnd),
                                        IDT_GAMING_NOTIF_REVERT,
                                        GAMING_NOTIF_REVERT_MS,
                                        None,
                                    )
                                };
                                repaint = true;
                            } else {
                                let _ = self.state.gaming.clear_peek();
                            }
                            continue;
                        }
                        GamingEventOutcome::StatusChanged => {
                            self.tray.update_tooltip(&build_tooltip(&self.state));
                            if self.state.mode == AppMode::Expanded
                                && self.state.active_tab == Tab::Hardware
                            {
                                repaint = true;
                            }
                            continue;
                        }
                        GamingEventOutcome::Ignored => {}
                    }
                    if self.state.brightness.apply_event(event.clone())
                        || self.state.quick.apply_event(event.clone())
                    {
                        if self.state.mode == AppMode::Expanded
                            && self.state.active_tab == Tab::Quick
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
                    } else if self.state.ai.apply_event(event.clone()) {
                        if self.state.mode == AppMode::Expanded && self.state.active_tab == Tab::Ask
                        {
                            repaint = true;
                        }
                    } else if self.state.notes.apply_event(
                        event.clone(),
                        &self.state.storage_dir,
                        now_unix_secs(),
                    ) {
                        if self.state.mode == AppMode::Expanded
                            && self.state.active_tab == Tab::Notes
                        {
                            self.sync_edit_popup(false);
                            repaint = true;
                        }
                    } else if let WorkerEvent::MediaUpdate {
                        generation,
                        snapshot,
                    } = event
                    {
                        let was_active = self.is_collapsed_lyrics_active();
                        let effect = self.state.lyrics.apply_media_update(
                            generation,
                            snapshot,
                            now,
                            now_unix_ms(),
                        );
                        if effect.needs_debounce {
                            self.arm_lyrics_debounce();
                        }
                        if was_active != self.is_collapsed_lyrics_active() {
                            self.sync_lyrics_collapsed_window();
                        } else if effect.needs_repaint && self.state.mode == AppMode::Collapsed {
                            repaint = true;
                        }
                        self.sync_lyrics_timer();
                    } else if let WorkerEvent::LinkPaired {
                        generation,
                        encrypted_psk_b64,
                        fingerprint,
                    } = event
                    {
                        if generation == self.state.link.generation {
                            self.kill_timer(IDT_LINK_PAIR_TIMEOUT);
                            self.state.link.pairing_modal = None;
                            self.state.config.link.encrypted_psk_b64 = encrypted_psk_b64;
                            self.state.config.link.enabled = true;
                            let _ = config::save(&self.state.storage_dir, &self.state.config);
                            self.sync_clipboard_listener();
                            self.sync_edit_popup(false);
                            self.tray.show_balloon(
                                "Robi Link paired",
                                &format!("Android paired (key FP: {fingerprint})."),
                            );
                            repaint = true;
                        }
                    } else if let WorkerEvent::LinkPeerConnected {
                        generation,
                        peer_ip,
                    } = event
                    {
                        if generation == self.state.link.generation {
                            self.state.link.peer_connected = true;
                            self.state.link.peer_ip = peer_ip;
                        }
                    } else if let WorkerEvent::LinkPeerDisconnected { generation } = event {
                        if generation == self.state.link.generation {
                            self.state.link.peer_connected = false;
                            self.state.link.peer_ip.clear();
                        }
                    } else if let WorkerEvent::LinkClipboardReceived { generation, text } = event {
                        if generation == self.state.link.generation
                            && copy_text_to_clipboard(self.hwnd, &text)
                        {
                            self.state.link.last_written_clip_seq =
                                Some(clipboard_sequence_number());
                            self.tray
                                .show_balloon("Robi Link", "Clipboard updated from Android.");
                        }
                    } else if let WorkerEvent::LinkTransferCompleted {
                        generation,
                        filename,
                        outbound,
                        result,
                    } = event
                    {
                        if generation == self.state.link.generation {
                            match result {
                                Ok(_) if outbound => self
                                    .tray
                                    .show_balloon("Robi Link", &format!("Sent {filename}.")),
                                Ok(_) => self.tray.show_balloon(
                                    "Robi Link",
                                    &format!("Saved {filename} to Downloads\\RobiLink."),
                                ),
                                Err(err) => self.tray.show_balloon(
                                    "Robi Link transfer failed",
                                    &format!("{filename}: {err}"),
                                ),
                            }
                        }
                    } else if let WorkerEvent::LinkError {
                        generation,
                        message,
                    } = event
                    {
                        if generation == self.state.link.generation {
                            self.tray.show_balloon("Robi Link error", &message);
                        }
                    } else if let WorkerEvent::LyricsFetched {
                        generation,
                        track_key,
                        result,
                    } = event
                    {
                        if self.state.lyrics.apply_lyrics_fetched(
                            generation,
                            track_key,
                            result,
                            &self.state.storage_dir,
                            now,
                        ) {
                            self.sync_lyrics_timer();
                            if self.state.mode == AppMode::Collapsed {
                                repaint = true;
                            }
                        }
                    } else if let Some((manual, outcome)) = self.state.updater.apply_event(event) {
                        match outcome {
                            UpdateCheckOutcome::Available(info) => {
                                if manual
                                    && self.state.config.updates.dismissed_version == info.tag_name
                                {
                                    self.state.config.updates.dismissed_version.clear();
                                }
                                self.state.config.updates.last_checked_unix = now_unix_secs();
                                let _ = config::save(&self.state.storage_dir, &self.state.config);
                                if manual {
                                    self.tray.show_balloon(
                                        "Robi Updates",
                                        &format!("Update {} is available.", info.tag_name),
                                    );
                                }
                                if self.state.mode == AppMode::Expanded {
                                    repaint = true;
                                }
                            }
                            UpdateCheckOutcome::UpToDate => {
                                self.state.config.updates.last_checked_unix = now_unix_secs();
                                let _ = config::save(&self.state.storage_dir, &self.state.config);
                                if manual {
                                    self.tray.show_balloon(
                                        "Robi Updates",
                                        &format!(
                                            "Robi v{} is up to date.",
                                            updater::CURRENT_VERSION
                                        ),
                                    );
                                }
                                if self.state.mode == AppMode::Expanded {
                                    repaint = true;
                                }
                            }
                            UpdateCheckOutcome::NotFound => {
                                self.state.config.updates.last_checked_unix = now_unix_secs();
                                let _ = config::save(&self.state.storage_dir, &self.state.config);
                                if manual {
                                    self.tray.show_balloon(
                                        "Robi Updates",
                                        "No published releases found.",
                                    );
                                }
                            }
                            UpdateCheckOutcome::RateLimited => {
                                self.state.config.updates.last_checked_unix = now_unix_secs();
                                let _ = config::save(&self.state.storage_dir, &self.state.config);
                                if manual {
                                    self.tray.show_balloon(
                                        "Robi Updates",
                                        "Update check rate-limited. Try again later.",
                                    );
                                }
                            }
                            UpdateCheckOutcome::OfflineOrError => {
                                if manual {
                                    self.tray.show_balloon(
                                        "Robi Updates",
                                        "Unable to check for updates (offline).",
                                    );
                                }
                            }
                        }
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
                    } else if self.state.mode == AppMode::GamingHud {
                        self.teardown_gaming_hud();
                        self.tray.update_tooltip(&build_tooltip(&self.state));
                        self.expand(None, true, false);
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
                if msg == WM_APP_FULLSCREEN_CHECK {
                    clear_fullscreen_check_pending();
                }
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
            WM_CLIPBOARDUPDATE => {
                self.on_clipboard_update();
                LRESULT(0)
            }
            WM_DESTROY => {
                self.flush_notes_now();
                self.edit_popup.hide();
                self.kill_all_timers();
                self.stop_link_server();
                set_click_through(self.hwnd, false);
                self.state.brightness.close_tab();
                self.state.quick.close_tab();
                self.state.hardware.close_tab();
                self.state.gaming.stop_notifications();
                self.state.currency.cancel_inflight();
                self.state.ai.cancel_inflight();
                self.state.notes.cancel_inflight();
                self.state.lyrics.stop_smtc();
                self.state.updater.cancel_inflight();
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
            IDT_LINK_PAIR_TIMEOUT => {
                self.kill_timer(IDT_LINK_PAIR_TIMEOUT);
                self.cancel_link_pairing();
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
                if self.state.mode == AppMode::Expanded && self.state.active_tab == Tab::Quick {
                    self.paint_now();
                }
            }
            IDT_HOVER_LEAVE => {
                // Strictly one-shot anti-flicker debounce: kill immediately on first tick.
                self.kill_timer(IDT_HOVER_LEAVE);
                if self.state.mode == AppMode::Collapsed && !self.collapsed_hovered {
                    self.start_peek_shrink(now);
                }
            }
            IDT_HW_POLL => {
                if self.state.mode == AppMode::Expanded && self.state.active_tab == Tab::Hardware {
                    if self.state.hardware.expire_pending(now) {
                        self.paint_now();
                    }
                    self.state.hardware.request_sample();
                } else if self.state.mode == AppMode::GamingHud {
                    self.state.hardware.request_gaming_sample();
                } else {
                    self.stop_hardware_poll();
                }
            }
            IDT_GAMING_NOTIF_REVERT => {
                self.kill_timer(IDT_GAMING_NOTIF_REVERT);
                if self.state.gaming.clear_peek() && self.state.mode == AppMode::GamingHud {
                    self.paint_now();
                }
            }
            IDT_NOTES_AUTOSAVE => {
                // Strictly one-shot debounced auto-save: kill immediately on fire.
                self.kill_timer(IDT_NOTES_AUTOSAVE);
                let _ = self.state.notes.flush_if_dirty(&self.state.storage_dir);
            }
            IDT_LYRICS_DEBOUNCE => {
                self.kill_timer(IDT_LYRICS_DEBOUNCE);
                let hit_cache = self.state.lyrics.trigger_pending_fetch(
                    &self.state.storage_dir,
                    UiNotifier(self.hwnd.0 as isize),
                    self.worker_queue.clone(),
                );
                if hit_cache {
                    self.sync_lyrics_timer();
                    if self.state.mode == AppMode::Collapsed {
                        self.paint_now();
                    }
                }
            }
            IDT_LYRICS_TICK => {
                if self.state.mode != AppMode::Collapsed
                    || !self.is_collapsed_lyrics_active()
                    || !self.state.lyrics.has_synced_lines()
                {
                    self.kill_timer(IDT_LYRICS_TICK);
                } else if self.state.lyrics.advance_tick(now) {
                    // Only repaint on actual lyric line crossing; never resize HWND per tick.
                    self.state.mark_dirty();
                    self.paint_now();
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
            let pct = self.renderer.hit_zones().quick.brightness_pct_from_x(x);
            if self.state.brightness.set_slider_live(pct) {
                self.arm_brightness_debounce();
                self.paint_now();
            }
            return;
        }
        if self.state.quick.volume_dragging {
            let pct = self.renderer.hit_zones().quick.volume_pct_from_x(x);
            if self.state.quick.set_volume_live(pct) {
                self.paint_now();
            }
            return;
        }

        let now = Instant::now();
        if self.state.mode == AppMode::Collapsed {
            // Keep fixed-width 320x28 lyrics pill steady on hover (no hover-peek resize/flicker).
            if self.is_collapsed_lyrics_active() {
                if !self.collapsed_hovered {
                    self.collapsed_hovered = true;
                    if self.state.set_hover(HoverTarget::CollapsedPill) {
                        self.paint_now();
                    }
                }
                return;
            }
            // Direct geometric pill-rect check avoids flicker inside 196 DIP morph margins.
            let inside_live_pill = if self.state.collapsed_visual != CollapsedVisualState::Compact {
                true
            } else {
                let live_w = self.current_frame().width_dip;
                let live_left = ((self.current_win_w_dip - live_w) * 0.5).max(0.0);
                x >= live_left && x <= live_left + live_w
            };

            if inside_live_pill {
                self.kill_timer(IDT_HOVER_LEAVE);
                self.kill_timer(IDT_IDLE_STYLE);
                if self.state.collapsed_visual != CollapsedVisualState::Compact {
                    self.enter_collapsed_visual(CollapsedVisualState::Compact);
                }
                let entering = !self.collapsed_hovered;
                self.collapsed_hovered = true;
                let _ = self.state.set_hover(HoverTarget::CollapsedPill);
                if entering || self.peek_state == CollapsedPeekState::Shrinking {
                    let cue = self.state.pomodoro.eye_cue(now);
                    let ops = self.eyes.on_hover_enter(
                        now,
                        animations_enabled(),
                        IdleStyle::Compact,
                        cue,
                    );
                    self.start_peek_expand(now);
                    self.apply_eye_ops(ops);
                }
            } else if matches!(
                self.peek_state,
                CollapsedPeekState::Expanding | CollapsedPeekState::Peeking
            ) {
                self.collapsed_hovered = false;
                let _ = self.state.set_hover(HoverTarget::None);
                self.arm_hover_leave_timer();
            }
            return;
        }

        let hit = match self.state.mode {
            AppMode::Expanded => self.renderer.hit_zones().hit_test(&self.state, x, y),
            _ => HoverTarget::None,
        };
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
                    HoverTarget::Quick(action) => self.on_quick_action(action),
                    HoverTarget::Currency(action) => self.on_currency_action(action),
                    HoverTarget::Ai(action) => self.on_ai_action(action),
                    HoverTarget::Notes(action) => self.on_notes_action(action),
                    HoverTarget::Update(UpdateAction::Open) => self.open_available_update(),
                    HoverTarget::Update(UpdateAction::Dismiss) => self.dismiss_available_update(),
                    HoverTarget::LinkModal(LinkModalAction::CopyUri) => {
                        if let Some(ref modal) = self.state.link.pairing_modal {
                            if copy_text_to_clipboard(self.hwnd, &modal.uri) {
                                self.state.link.last_written_clip_seq =
                                    Some(clipboard_sequence_number());
                                self.tray
                                    .show_balloon("Robi Link", "Pairing URI copied to clipboard.");
                            }
                        }
                    }
                    HoverTarget::LinkModal(LinkModalAction::Cancel) => self.cancel_link_pairing(),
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
            if self.state.link.pairing_modal.is_some() {
                self.cancel_link_pairing();
            } else {
                self.collapse();
            }
        } else if vk == VK_TAB.0 {
            // SAFETY: Checks MSB for Shift key down state.
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            let next = if shift {
                self.state.active_tab.prev()
            } else {
                self.state.active_tab.next()
            };
            self.switch_tab(next);
        } else if (b'1' as u16..=b'6' as u16).contains(&vk) {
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
        if prev == Tab::Quick {
            self.kill_timer(IDT_BRIGHTNESS_DEBOUNCE);
            self.state.brightness.close_tab();
            self.state.quick.close_tab();
        }
        if prev == Tab::Hardware {
            self.stop_hardware_poll();
        }
        if prev == Tab::Focus {
            self.kill_timer(IDT_POMODORO_UI);
        }
        if prev == Tab::Notes {
            self.flush_notes_now();
        }
        if next == Tab::Quick {
            let notifier = UiNotifier(self.hwnd.0 as isize);
            self.state
                .brightness
                .open_tab(notifier, self.worker_queue.clone());
            self.state
                .quick
                .open_tab(notifier, self.worker_queue.clone());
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
            HardwareAction::ToggleGaming => self.toggle_gaming_mode(),
            HardwareAction::OpenNotifySettings => {
                let _ = open_settings_uri("ms-settings:privacy-notifications");
            }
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
                self.state.ai.clear_status();
                self.sync_edit_popup(true);
            }
            AiAction::CycleLang => {
                self.state
                    .ai
                    .cycle_target_lang(&dir, &mut self.state.config);
            }
            AiAction::ToggleSettings => {
                self.state.ai.settings_open = !self.state.ai.settings_open;
                self.state.ai.clear_status();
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
                    self.state.ai.set_status(StatusTone::Success, "Copied.");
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

    fn on_notes_action(&mut self, action: NotesAction) {
        match action {
            NotesAction::SelectNote(id) => {
                self.kill_timer(IDT_NOTES_AUTOSAVE);
                if self.state.notes.select_note(id, &self.state.storage_dir) {
                    let body = self.state.notes.active_note().body.clone();
                    self.sync_edit_popup(true);
                    self.edit_popup.set_text(&body);
                }
            }
            NotesAction::FocusEditor => {
                self.edit_popup.focus_input();
            }
            NotesAction::CopyNote => {
                let text = self.state.notes.active_note().body.clone();
                if !text.is_empty() && copy_text_to_clipboard(self.hwnd, &text) {
                    self.state.notes.set_status(StatusTone::Success, "Copied.");
                }
            }
            NotesAction::Summarize => {
                self.flush_notes_now();
                self.state.notes.summarize(
                    &mut self.state.ai,
                    Instant::now(),
                    UiNotifier(self.hwnd.0 as isize),
                    self.worker_queue.clone(),
                );
            }
            NotesAction::ToggleSummary => {
                self.state.notes.toggle_summary();
                self.sync_edit_popup(false);
            }
            NotesAction::CopySummary => {
                let text = self.state.notes.active_note().summary.clone();
                if !text.is_empty() && copy_text_to_clipboard(self.hwnd, &text) {
                    self.state
                        .notes
                        .set_status(StatusTone::Success, "Summary copied.");
                }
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
        let mut raw = self.edit_popup.text();
        self.edit_popup.set_text("");
        let dir = self.state.storage_dir.clone();
        let res = self
            .state
            .ai
            .save_api_key(&raw, &dir, &mut self.state.config);
        crate::win32::dpapi::volatile_zeroize_string(&mut raw);
        match res {
            Ok(()) => {
                self.sync_edit_popup(true);
            }
            Err(msg) => {
                self.state.ai.set_status(StatusTone::Error, msg);
            }
        }
    }

    fn sync_edit_popup(&mut self, focus: bool) {
        if self.state.mode != AppMode::Expanded || self.state.link.pairing_modal.is_some() {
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
                    || self.edit_popup.current_mode() == Some(EditMode::NoteBody)
                {
                    Some(self.state.ai.prompt_text.as_str())
                } else {
                    None
                };
                (well, em, text)
            }
            Tab::Notes => {
                let well = self
                    .renderer
                    .hit_zones()
                    .notes
                    .editor_well(&self.state.notes);
                let text = if self.edit_popup.current_mode() != Some(EditMode::NoteBody) {
                    Some(self.state.notes.active_note().body.as_str())
                } else {
                    None
                };
                (well, EditMode::NoteBody, text)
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

    fn start_gaming_hardware_poll(&mut self) {
        self.stop_hardware_poll();
        self.state
            .hardware
            .open_gaming(UiNotifier(self.hwnd.0 as isize), self.worker_queue.clone());
        // SAFETY: 1000ms lightweight PDH-only poll runs strictly while in AppMode::GamingHud.
        unsafe { SetTimer(Some(self.hwnd), IDT_HW_POLL, 1_000, None) };
    }

    fn stop_hardware_poll(&mut self) {
        self.kill_timer(IDT_HW_POLL);
        self.state.hardware.close_tab();
    }

    fn on_quick_action(&mut self, action: QuickAction) {
        let notifier = UiNotifier(self.hwnd.0 as isize);
        match action {
            QuickAction::ToggleWifi => {
                if self
                    .state
                    .quick
                    .toggle_wifi(notifier, self.worker_queue.clone())
                {
                    self.paint_now();
                }
            }
            QuickAction::OpenWifiSettings => {
                let _ = open_settings_uri("ms-settings:network-wifi");
            }
            QuickAction::ToggleBluetooth => {
                if self
                    .state
                    .quick
                    .toggle_bluetooth(notifier, self.worker_queue.clone())
                {
                    self.paint_now();
                }
            }
            QuickAction::OpenBluetoothSettings => {
                let _ = open_settings_uri("ms-settings:bluetooth");
            }
            QuickAction::OpenAirplaneSettings => {
                let _ = open_settings_uri("ms-settings:network-airplanemode");
            }
            QuickAction::OpenEnergySaverSettings => {
                let _ = open_settings_uri("ms-settings:batterysaver");
            }
            QuickAction::OpenAccessibilitySettings => {
                let _ = open_settings_uri("ms-settings:easeofaccess");
            }
            QuickAction::OpenStudioEffectsSettings => {
                let _ = open_settings_uri("ms-settings:camera");
            }
            QuickAction::CycleMonitor => {
                self.kill_timer(IDT_BRIGHTNESS_DEBOUNCE);
                self.state.brightness.cycle_monitor();
                if let Some(m) = self.state.brightness.current_monitor() {
                    self.state.quick.status_msg =
                        Some(format!("{} ({})", m.friendly_name, m.backend.badge()));
                }
                self.paint_now();
            }
            QuickAction::ToggleMute => {
                self.state.quick.toggle_mute();
            }
            QuickAction::OpenVolumeMixer => {
                if !open_settings_uri("ms-settings:apps-volume") {
                    let _ = open_settings_uri("ms-settings:sound");
                }
            }
            QuickAction::OpenSystemSettings => {
                let _ = open_settings_uri("ms-settings:");
            }
            QuickAction::BrightnessSlider | QuickAction::VolumeSlider => {}
        }
    }

    fn on_pomodoro_completed(&mut self, now: Instant) {
        self.kill_timer(IDT_POMODORO_UI);
        self.kill_timer(IDT_POMODORO_WAKE);

        if matches!(
            self.state.mode,
            AppMode::Disabled | AppMode::FullscreenHidden | AppMode::GamingHud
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
        self.sync_fullscreen();
        // If still in GamingHud after wake/resume and workers were paused on suspend, restart both.
        if self.state.mode == AppMode::GamingHud {
            self.start_gaming_hardware_poll();
            self.state
                .gaming
                .start_notifications(UiNotifier(self.hwnd.0 as isize), self.worker_queue.clone());
        }
        if self.state.mode != AppMode::Disabled && self.state.config.lyrics.enabled {
            self.start_lyrics_smtc();
        }
        if self.state.mode != AppMode::Disabled && self.state.config.link.enabled {
            self.start_link_server_saved();
        }
        self.sync_lyrics_timer();
        self.reassert_topmost_if_visible();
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
                AppMode::GamingHud => {
                    self.teardown_gaming_hud();
                    self.tray.update_tooltip(&build_tooltip(&self.state));
                    self.expand(None, true, false);
                }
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
                } else if self.state.mode == AppMode::GamingHud {
                    self.teardown_gaming_hud();
                    self.tray.update_tooltip(&build_tooltip(&self.state));
                }
                if self.state.mode != AppMode::FullscreenHidden {
                    self.expand(Some(Tab::Ask), true, true);
                }
            }
            HotkeyAction::ToggleGaming => self.toggle_gaming_mode(),
        }
    }

    fn handle_menu_command(&mut self, cmd: u32) {
        match cmd {
            IDM_TOGGLE_EXPAND => {
                if self.state.mode == AppMode::Disabled {
                    self.wake_from_disabled();
                } else if self.state.mode == AppMode::GamingHud {
                    self.teardown_gaming_hud();
                    self.tray.update_tooltip(&build_tooltip(&self.state));
                    self.expand(None, true, false);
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
            IDM_TOGGLE_HIDE_FULLSCREEN => self.toggle_hide_in_fullscreen(),
            IDM_TOGGLE_GAMING => self.toggle_gaming_mode(),
            IDM_TOGGLE_GAMING_POS => self.toggle_gaming_position(),
            IDM_OPEN_NOTIFY_SETTINGS => {
                let _ = open_settings_uri("ms-settings:privacy-notifications");
            }
            IDM_TOGGLE_AUTOSTART => self.toggle_autostart(),
            IDM_TOGGLE_LYRICS => self.toggle_lyrics(),
            IDM_LINK_TOGGLE => self.toggle_link_enabled(),
            IDM_LINK_PAIR => self.start_link_pairing(),
            IDM_LINK_PUSH_CLIP => self.push_clipboard_to_link(),
            IDM_LINK_SEND_FILE => self.send_file_to_link(),
            IDM_LINK_AUTO_PUSH => self.toggle_link_auto_push(),
            IDM_LINK_UNPAIR => self.unpair_link(),
            IDM_CHECK_UPDATES => self.start_update_check(true),
            IDM_OPEN_UPDATE => self.open_available_update(),
            IDM_EXIT => {
                self.flush_notes_now();
                self.edit_popup.hide();
                self.kill_all_timers();
                self.stop_link_server();
                set_click_through(self.hwnd, false);
                self.state.brightness.close_tab();
                self.state.quick.close_tab();
                self.state.hardware.close_tab();
                self.state.gaming.stop_notifications();
                self.state.currency.cancel_inflight();
                self.state.ai.cancel_inflight();
                self.state.notes.cancel_inflight();
                self.state.lyrics.stop_smtc();
                self.state.updater.cancel_inflight();
                // SAFETY: Destroys our main HWND on the UI thread, triggering WM_DESTROY.
                let _ = unsafe { DestroyWindow(self.hwnd) };
            }
            id if id >= IDM_FONT_PRESET_BASE
                && ((id - IDM_FONT_PRESET_BASE) as usize) < FONT_PRESETS.len() =>
            {
                let preset = FONT_PRESETS[(id - IDM_FONT_PRESET_BASE) as usize];
                self.set_font_family(preset);
            }
            _ => {}
        }
    }

    fn open_tray_menu(&mut self) {
        let cmd = self.tray.show_context_menu(TrayMenuState {
            is_disabled: self.state.mode == AppMode::Disabled,
            is_expanded: self.state.is_expanded_or_expanding(),
            idle_style: self.state.idle_style,
            hide_in_fullscreen: self.state.config.general.hide_in_fullscreen,
            gaming_enabled: self.state.mode == AppMode::GamingHud,
            gaming_top_right: self.state.gaming.hud_position == HudPosition::TopRight,
            gaming_notify_denied: self.state.gaming.notify_denied,
            lyrics_enabled: self.state.config.lyrics.enabled,
            autostart_enabled: self.state.autostart_enabled,
            active_font: &self.state.config.general.font_family,
            available_update_tag: self
                .state
                .updater
                .visible_update(&self.state.config.updates.dismissed_version)
                .map(|r| r.tag_name.as_str()),
            link_enabled: self.state.config.link.enabled,
            link_paired: !self.state.config.link.encrypted_psk_b64.is_empty(),
            link_auto_push: self.state.config.link.auto_push_clipboard,
            link_peer_connected: self.state.link.peer_connected,
        });
        if cmd != 0 {
            self.handle_menu_command(cmd);
        }
    }

    fn start_update_check(&mut self, manual: bool) {
        self.state.updater.start_check(
            manual,
            UiNotifier(self.hwnd.0 as isize),
            self.worker_queue.clone(),
        );
    }

    fn open_available_update(&self) {
        if let Some(rel) = self
            .state
            .updater
            .visible_update(&self.state.config.updates.dismissed_version)
        {
            if updater::is_valid_release_url(&rel.html_url) {
                let _ = open_external_url(&rel.html_url);
            }
        }
    }

    fn dismiss_available_update(&mut self) {
        let Some(tag) = self
            .state
            .updater
            .visible_update(&self.state.config.updates.dismissed_version)
            .map(|r| r.tag_name.clone())
        else {
            return;
        };
        self.state.config.updates.dismissed_version = tag;
        let _ = config::save(&self.state.storage_dir, &self.state.config);
        self.state.hover = HoverTarget::None;
        self.state.mark_dirty();
        self.paint_now();
    }

    fn toggle_gaming_mode(&mut self) {
        if self.state.mode == AppMode::GamingHud {
            self.exit_gaming_hud();
        } else {
            // Direct manual Mini HUD: works on desktop, Windowed, and Borderless Fullscreen.
            // Intentionally not persisted so startup always lands in Collapsed at 0.0% idle CPU.
            self.enter_gaming_hud();
        }
    }

    fn toggle_gaming_position(&mut self) {
        let next = self.state.gaming.hud_position.toggle();
        self.state.gaming.hud_position = next;
        self.state.config.gaming.hud_position = next.as_config_str().to_string();
        let _ = config::save(&self.state.storage_dir, &self.state.config);
        if self.state.mode == AppMode::GamingHud {
            self.reposition_for_current_mode();
            self.paint_now();
        }
    }

    fn toggle_hide_in_fullscreen(&mut self) {
        self.state.config.general.hide_in_fullscreen =
            !self.state.config.general.hide_in_fullscreen;
        let _ = config::save(&self.state.storage_dir, &self.state.config);
        self.sync_fullscreen();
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

    fn set_font_family(&mut self, font_family: &str) {
        self.state.config.general.font_family = font_family.to_string();
        let _ = config::save(&self.state.storage_dir, &self.state.config);
        if self.renderer.set_font_family(font_family).is_ok() {
            self.edit_popup
                .set_font(self.state.layout.dpi_scale, self.renderer.resolved_font());
            self.state.mark_dirty();
            self.paint_now();
        }
    }

    fn toggle_lyrics(&mut self) {
        let next = !self.state.config.lyrics.enabled;
        self.state.config.lyrics.enabled = next;
        let _ = config::save(&self.state.storage_dir, &self.state.config);
        if next {
            if self.state.mode != AppMode::Disabled {
                self.start_lyrics_smtc();
            }
        } else {
            self.kill_timer(IDT_LYRICS_DEBOUNCE);
            self.kill_timer(IDT_LYRICS_TICK);
            self.state.lyrics.stop_smtc();
        }
        self.sync_lyrics_collapsed_window();
        self.sync_lyrics_timer();
    }

    fn start_lyrics_smtc(&mut self) {
        self.state
            .lyrics
            .start_smtc(UiNotifier(self.hwnd.0 as isize), self.worker_queue.clone());
    }

    fn is_collapsed_lyrics_active(&self) -> bool {
        self.state.config.lyrics.enabled && self.state.lyrics.is_playing()
    }

    fn sync_lyrics_timer(&self) {
        if self.state.mode == AppMode::Collapsed
            && self.is_collapsed_lyrics_active()
            && self.state.lyrics.has_synced_lines()
        {
            // SAFETY: Lightweight 250ms tick active strictly while Collapsed + Playing + synced lines loaded.
            unsafe { SetTimer(Some(self.hwnd), IDT_LYRICS_TICK, LYRICS_TICK_MS, None) };
        } else {
            self.kill_timer(IDT_LYRICS_TICK);
        }
    }

    /// Resizes collapsed pill strictly on Playing <-> Paused/Stopped/Toggle transitions (zero per-line resize).
    fn sync_lyrics_collapsed_window(&mut self) {
        if self.state.mode != AppMode::Collapsed {
            return;
        }
        let now = Instant::now();
        let active = self.is_collapsed_lyrics_active();
        if active {
            self.kill_timer(IDT_IDLE_STYLE);
            self.kill_timer(IDT_HOVER_LEAVE);
            self.anim = None;
            self.peek_state = CollapsedPeekState::Idle;
            self.state.collapsed_visual = CollapsedVisualState::Compact;
        }
        let target_w = self.idle_collapsed_w(now);
        if (self.current_win_w_dip - target_w).abs() > 0.5 {
            set_no_activate(self.hwnd, true);
            self.set_pill_window(
                target_w,
                COLLAPSED_H_DIP,
                COLLAPSED_TOP_DIP,
                self.state.pixel_shift_px,
                false,
            );
        }
        self.paint_frame(self.idle_collapsed_frame(now), now);
        if !active {
            self.arm_collapsed_idle_timers(now);
        }
    }

    fn arm_collapsed_idle_timers(&mut self, now: Instant) {
        self.kill_timer(IDT_IDLE_STYLE);
        if self.is_collapsed_lyrics_active() {
            let ops = self
                .eyes
                .on_collapsed_idle(IdleStyle::Compact, PomodoroEyeCue::None, false);
            self.apply_eye_ops(ops);
            return;
        }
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

    fn idle_collapsed_w(&self, now: Instant) -> f32 {
        if self.is_collapsed_lyrics_active() {
            return COLLAPSED_LYRICS_W_DIP;
        }
        if self.state.config.general.show_pomodoro_minutes_collapsed
            && self.state.pomodoro.is_running()
        {
            let _ = now;
            COLLAPSED_POMO_W_DIP
        } else {
            COLLAPSED_IDLE_W_DIP
        }
    }

    fn idle_collapsed_frame(&self, now: Instant) -> AnimFrame {
        if self.is_collapsed_lyrics_active() {
            return AnimFrame::lyrics_collapsed();
        }
        let show_pomo = self.state.config.general.show_pomodoro_minutes_collapsed
            && self.state.pomodoro.is_running();
        let _ = now;
        AnimFrame::idle_collapsed(show_pomo)
    }

    fn start_peek_expand(&mut self, now: Instant) {
        self.kill_timer(IDT_HOVER_LEAVE);
        if !animations_enabled() {
            self.anim = None;
            self.peek_state = CollapsedPeekState::Peeking;
            self.set_pill_window(
                HOVER_PEEK_W_DIP,
                COLLAPSED_H_DIP,
                COLLAPSED_TOP_DIP,
                self.state.pixel_shift_px,
                false,
            );
            self.paint_frame(AnimFrame::HOVER_PEEK, now);
            return;
        }
        let from = self
            .anim
            .as_ref()
            .map(MorphAnim::current)
            .unwrap_or_else(|| self.idle_collapsed_frame(now));
        self.peek_state = CollapsedPeekState::Expanding;
        self.set_pill_window(
            HOVER_PEEK_WIN_W_DIP,
            COLLAPSED_H_DIP,
            COLLAPSED_TOP_DIP,
            self.state.pixel_shift_px,
            false,
        );
        self.anim = Some(MorphAnim::start(
            now,
            AnimKind::PeekExpand,
            from,
            AnimFrame::HOVER_PEEK,
        ));
        self.paint_frame(from, now);
        self.start_animation_timer();
    }

    fn start_peek_shrink(&mut self, now: Instant) {
        let target = self.idle_collapsed_frame(now);
        if !animations_enabled() {
            self.finish_peek_shrink(now);
            return;
        }
        let from = self
            .anim
            .as_ref()
            .map(MorphAnim::current)
            .unwrap_or(AnimFrame::HOVER_PEEK);
        self.peek_state = CollapsedPeekState::Shrinking;
        self.set_pill_window(
            HOVER_PEEK_WIN_W_DIP,
            COLLAPSED_H_DIP,
            COLLAPSED_TOP_DIP,
            self.state.pixel_shift_px,
            false,
        );
        self.anim = Some(MorphAnim::start(now, AnimKind::PeekShrink, from, target));
        self.paint_frame(from, now);
        self.start_animation_timer();
    }

    fn finish_peek_shrink(&mut self, now: Instant) {
        let idle = self.idle_collapsed_frame(now);
        self.anim = None;
        self.peek_state = CollapsedPeekState::Idle;
        self.collapsed_hovered = false;
        let _ = self.state.set_hover(HoverTarget::None);
        self.set_pill_window(
            idle.width_dip,
            COLLAPSED_H_DIP,
            COLLAPSED_TOP_DIP,
            self.state.pixel_shift_px,
            false,
        );
        self.paint_frame(idle, now);
        self.arm_collapsed_idle_timers(now);
        self.stop_anim_timer_if_idle();
    }

    fn set_pill_window(
        &mut self,
        w_dip: f32,
        h_dip: f32,
        top_dip: f32,
        shift_px: i32,
        activate: bool,
    ) {
        self.current_win_w_dip = w_dip;
        self.current_win_h_dip = h_dip;
        let rect = compute_pill_rect_shifted(self.state.layout, w_dip, h_dip, top_dip, shift_px);
        set_window_rect(self.hwnd, rect, activate);
    }

    fn enter_collapsed_visual(&mut self, target: CollapsedVisualState) {
        let now = Instant::now();
        self.state.collapsed_visual = target;
        let shift = self.state.pixel_shift_px;
        let (w, h, top) = match target {
            CollapsedVisualState::Compact => (
                self.idle_collapsed_w(now),
                COLLAPSED_H_DIP,
                COLLAPSED_TOP_DIP,
            ),
            CollapsedVisualState::Hairline => (HAIRLINE_W_DIP, HAIRLINE_H_DIP, HAIRLINE_TOP_DIP),
            CollapsedVisualState::AutoHidden => (
                AUTOHIDE_HOTZONE_W_DIP,
                AUTOHIDE_HOTZONE_H_DIP,
                AUTOHIDE_TOP_DIP,
            ),
        };
        if target != CollapsedVisualState::Compact {
            self.kill_timer(IDT_HOVER_LEAVE);
            let ops = self.eyes.cancel_all();
            self.apply_eye_ops(ops);
            self.anim = None;
            self.peek_state = CollapsedPeekState::Idle;
            self.stop_anim_timer_if_idle();
        }
        self.set_pill_window(w, h, top, shift, false);
        let frame = self.idle_collapsed_frame(now);
        self.paint_frame(frame, now);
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
        self.peek_state = CollapsedPeekState::Idle;
        self.kill_timer(IDT_IDLE_STYLE);
        self.kill_timer(IDT_HOVER_LEAVE);
        self.kill_timer(IDT_LYRICS_TICK);
        self.edit_popup.hide();
        let eye_ops = self.eyes.cancel_all();
        self.apply_eye_ops(eye_ops);

        if prev_tab == Tab::Quick && self.state.active_tab != Tab::Quick {
            self.state.brightness.close_tab();
            self.state.quick.close_tab();
        }
        if prev_tab == Tab::Hardware && self.state.active_tab != Tab::Hardware {
            self.stop_hardware_poll();
        }
        if self.state.active_tab == Tab::Quick {
            let notifier = UiNotifier(self.hwnd.0 as isize);
            self.state
                .brightness
                .open_tab(notifier, self.worker_queue.clone());
            self.state
                .quick
                .open_tab(notifier, self.worker_queue.clone());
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

        if activate {
            set_no_activate(self.hwnd, false);
        } else {
            set_no_activate(self.hwnd, true);
        }

        if !animations_enabled() {
            self.anim = None;
            self.state.mode = AppMode::Expanded;
            self.state.mark_dirty();
            self.set_pill_window(
                EXPANDED_W_DIP,
                EXPANDED_H_DIP,
                EXPANDED_TOP_DIP,
                0,
                activate,
            );
            if activate {
                // SAFETY: Explicit click/hotkey grants foreground focus for Esc/1-5/Tab.
                let _ = unsafe { ShowWindow(self.hwnd, SW_SHOW) };
                // SAFETY: Brings expanded card to foreground so local shortcuts fire reliably.
                let _ = unsafe { SetForegroundWindow(self.hwnd) };
            } else {
                // SAFETY: Non-activating alert expand preserves active app focus.
                let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
            }
            self.stop_anim_timer_if_idle();
            self.sync_pomodoro_timers(Instant::now());
            self.paint_frame(AnimFrame::EXPANDED, Instant::now());
            let want_focus = self.focus_edit_on_settle;
            self.focus_edit_on_settle = false;
            self.sync_edit_popup(want_focus);
            return;
        }

        let now = Instant::now();
        let from = self
            .anim
            .as_ref()
            .map(MorphAnim::current)
            .unwrap_or_else(|| self.idle_collapsed_frame(now));
        // Size HWND once to 444x316 DIP during morph so spring overshoot never clips specular border.
        self.set_pill_window(SWAP_W_DIP, SWAP_H_DIP, EXPANDED_TOP_DIP, 0, activate);
        if activate {
            // SAFETY: Explicit click/hotkey grants foreground focus for Esc/1-5/Tab.
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOW) };
            // SAFETY: Brings expanded card to foreground so local shortcuts fire reliably.
            let _ = unsafe { SetForegroundWindow(self.hwnd) };
        } else {
            // SAFETY: Non-activating alert expand preserves active app focus.
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        }
        self.anim = Some(MorphAnim::start(
            now,
            AnimKind::CardExpand,
            from,
            AnimFrame::EXPANDED,
        ));
        self.state.mode = AppMode::AnimatingExpand;
        self.state.mark_dirty();
        self.paint_frame(from, now);
        self.start_animation_timer();
    }

    fn collapse(&mut self) {
        self.flush_notes_now();
        self.focus_edit_on_settle = false;
        self.edit_popup.hide();
        self.state.hover = HoverTarget::None;
        self.kill_timer(IDT_POMODORO_UI);
        self.kill_timer(IDT_BRIGHTNESS_DEBOUNCE);
        self.kill_timer(IDT_ALERT_AUTOCOLLAPSE);
        self.kill_timer(IDT_HOVER_LEAVE);
        self.stop_hardware_poll();
        self.state.brightness.close_tab();
        self.state.quick.close_tab();

        if !animations_enabled() {
            self.finish_collapse();
            return;
        }

        let now = Instant::now();
        let from = self
            .anim
            .as_ref()
            .map(MorphAnim::current)
            .unwrap_or(AnimFrame::EXPANDED);
        let target = self.idle_collapsed_frame(now);
        self.set_pill_window(SWAP_W_DIP, SWAP_H_DIP, EXPANDED_TOP_DIP, 0, false);
        self.anim = Some(MorphAnim::start(now, AnimKind::CardCollapse, from, target));
        self.state.mode = AppMode::AnimatingCollapse;
        self.state.mark_dirty();
        self.paint_frame(from, now);
        self.start_animation_timer();
    }

    fn finish_collapse(&mut self) {
        let now = Instant::now();
        self.edit_popup.hide();
        self.anim = None;
        self.state.mode = AppMode::Collapsed;
        self.state.collapsed_visual = CollapsedVisualState::Compact;
        self.peek_state = CollapsedPeekState::Idle;
        self.state.hover = HoverTarget::None;
        self.collapsed_hovered = false;
        self.state.mark_dirty();

        // Discrete OLED pixel shift on return to Collapsed (zero periodic timers).
        self.state.pixel_shift_px = self
            .state
            .pixel_shift
            .next_offset_px(self.state.config.general.oled_pixel_shift);

        let idle = self.idle_collapsed_frame(now);
        set_no_activate(self.hwnd, true);
        self.set_pill_window(
            idle.width_dip,
            COLLAPSED_H_DIP,
            COLLAPSED_TOP_DIP,
            self.state.pixel_shift_px,
            false,
        );
        self.paint_frame(idle, now);

        self.sync_pomodoro_timers(now);
        self.arm_collapsed_idle_timers(now);
        self.sync_lyrics_timer();
        self.stop_anim_timer_if_idle();
    }

    fn enter_disabled(&mut self) {
        self.flush_notes_now();
        self.focus_edit_on_settle = false;
        self.edit_popup.hide();
        self.kill_all_timers();
        self.anim = None;
        self.peek_state = CollapsedPeekState::Idle;
        self.collapsed_hovered = false;
        let _ = self.eyes.cancel_all();
        if self.state.mode == AppMode::GamingHud {
            self.teardown_gaming_hud();
        } else {
            self.stop_hardware_poll();
            self.state.gaming.stop_notifications();
            set_click_through(self.hwnd, false);
        }
        self.state.brightness.close_tab();
        self.state.quick.close_tab();
        self.state.currency.cancel_inflight();
        self.state.ai.cancel_inflight();
        self.state.notes.cancel_inflight();
        self.state.lyrics.stop_smtc();
        self.stop_link_server();
        self.state.updater.cancel_inflight();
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
        self.peek_state = CollapsedPeekState::Idle;
        self.state.layout = monitor_bounds_for_window(self.hwnd);
        let idle = self.idle_collapsed_frame(now);
        set_no_activate(self.hwnd, true);
        self.set_pill_window(
            idle.width_dip,
            COLLAPSED_H_DIP,
            COLLAPSED_TOP_DIP,
            self.state.pixel_shift_px,
            false,
        );
        self.paint_frame(idle, now);
        // SAFETY: Restores collapsed pill without stealing focus.
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        self.tray.update_tooltip(&build_tooltip(&self.state));
        self.sync_fullscreen();
        if self.state.mode == AppMode::Collapsed {
            if self.state.config.lyrics.enabled {
                self.start_lyrics_smtc();
            }
            if self.state.config.link.enabled {
                self.start_link_server_saved();
            }
            self.sync_pomodoro_timers(now);
            self.arm_collapsed_idle_timers(now);
            self.sync_lyrics_timer();
        }
    }

    fn reassert_topmost_if_visible(&self) {
        let hidden_by_mode = matches!(
            self.state.mode,
            AppMode::Disabled | AppMode::FullscreenHidden
        );
        let hidden_by_autohide = self.state.mode == AppMode::Collapsed
            && self.state.collapsed_visual == CollapsedVisualState::AutoHidden;
        if !hidden_by_mode && !hidden_by_autohide {
            assert_topmost(self.hwnd);
        }
    }

    fn enter_gaming_hud(&mut self) {
        self.flush_notes_now();
        self.focus_edit_on_settle = false;
        self.edit_popup.hide();
        for id in [
            IDT_ANIMATION,
            IDT_EYE_BLINK_DELAY,
            IDT_EYE_SLEEP,
            IDT_POMODORO_UI,
            IDT_ALERT_AUTOCOLLAPSE,
            IDT_BRIGHTNESS_DEBOUNCE,
            IDT_HOVER_LEAVE,
            IDT_IDLE_STYLE,
            IDT_GAMING_NOTIF_REVERT,
            IDT_LYRICS_TICK,
        ] {
            self.kill_timer(id);
        }
        let eye_ops = self.eyes.cancel_all();
        self.apply_eye_ops(eye_ops);
        self.anim = None;
        self.peek_state = CollapsedPeekState::Idle;
        self.collapsed_hovered = false;
        self.state.brightness.close_tab();
        self.state.quick.close_tab();
        self.state.gaming.enabled = true;
        self.state.gaming.reset_metrics();
        self.state.layout = monitor_bounds_for_window(self.hwnd);

        self.start_gaming_hardware_poll();
        self.state
            .gaming
            .start_notifications(UiNotifier(self.hwnd.0 as isize), self.worker_queue.clone());
        self.state.mode = AppMode::GamingHud;
        self.state.hover = HoverTarget::None;
        set_no_activate(self.hwnd, true);
        set_click_through(self.hwnd, true);

        let top_right = self.state.gaming.hud_position == HudPosition::TopRight;
        self.current_win_w_dip = GAMING_HUD_W_DIP;
        self.current_win_h_dip = GAMING_HUD_H_DIP;
        let rect = compute_gaming_hud_rect(
            self.state.layout,
            GAMING_HUD_W_DIP,
            GAMING_HUD_H_DIP,
            GAMING_HUD_TOP_DIP,
            top_right,
        );
        set_window_rect(self.hwnd, rect, false);
        self.paint_now();
        // SAFETY: Shows static click-through GamingHud without stealing game focus.
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        assert_topmost(self.hwnd);
        self.sync_pomodoro_timers(Instant::now());
        self.tray.update_tooltip(&build_tooltip(&self.state));
    }

    fn teardown_gaming_hud(&mut self) {
        self.state.gaming.enabled = false;
        self.kill_timer(IDT_GAMING_NOTIF_REVERT);
        self.stop_hardware_poll();
        self.state.gaming.stop_notifications();
        set_click_through(self.hwnd, false);
        self.state.gaming.reset_metrics();
    }

    fn exit_gaming_hud(&mut self) {
        self.teardown_gaming_hud();
        let now = Instant::now();
        if self.state.config.general.hide_in_fullscreen && is_fullscreen_active(self.hwnd) {
            self.state.mode = AppMode::FullscreenHidden;
            set_no_activate(self.hwnd, true);
            // SAFETY: Returns straight to FullscreenHidden when toggling HUD off over fullscreen.
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.sync_pomodoro_timers(now);
            self.tray.update_tooltip(&build_tooltip(&self.state));
            return;
        }
        self.state.mode = AppMode::Collapsed;
        self.state.collapsed_visual = CollapsedVisualState::Compact;
        self.peek_state = CollapsedPeekState::Idle;
        self.state.pixel_shift_px = self
            .state
            .pixel_shift
            .next_offset_px(self.state.config.general.oled_pixel_shift);
        let idle = self.idle_collapsed_frame(now);
        set_no_activate(self.hwnd, true);
        self.set_pill_window(
            idle.width_dip,
            COLLAPSED_H_DIP,
            COLLAPSED_TOP_DIP,
            self.state.pixel_shift_px,
            false,
        );
        self.paint_frame(idle, now);
        // SAFETY: Restores collapsed pill after exiting GamingHud without stealing focus.
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        self.reassert_topmost_if_visible();
        self.sync_pomodoro_timers(now);
        self.arm_collapsed_idle_timers(now);
        self.sync_lyrics_timer();
        self.tray.update_tooltip(&build_tooltip(&self.state));
    }

    fn sync_fullscreen(&mut self) {
        if self.state.mode == AppMode::Disabled {
            return;
        }
        if self.state.mode == AppMode::GamingHud {
            // Manual Mini HUD stays pinned over borderless fullscreen apps.
            self.reassert_topmost_if_visible();
            return;
        }
        let fs = self.state.config.general.hide_in_fullscreen && is_fullscreen_active(self.hwnd);
        if fs && self.state.mode != AppMode::FullscreenHidden {
            self.flush_notes_now();
            self.edit_popup.hide();
            self.kill_timer(IDT_POMODORO_UI);
            self.kill_timer(IDT_BRIGHTNESS_DEBOUNCE);
            self.kill_timer(IDT_ALERT_AUTOCOLLAPSE);
            self.kill_timer(IDT_HOVER_LEAVE);
            self.kill_timer(IDT_LYRICS_TICK);
            let eye_ops = self.eyes.cancel_all();
            self.apply_eye_ops(eye_ops);
            self.anim = None;
            self.peek_state = CollapsedPeekState::Idle;
            self.stop_anim_timer_if_idle();
            self.stop_hardware_poll();
            self.state.brightness.close_tab();
            self.state.quick.close_tab();
            self.state.mode = AppMode::FullscreenHidden;
            set_no_activate(self.hwnd, true);
            // SAFETY: Auto-hides pill during fullscreen apps/videos/games.
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.sync_pomodoro_timers(Instant::now());
            self.tray.update_tooltip(&build_tooltip(&self.state));
        } else if !fs && self.state.mode == AppMode::FullscreenHidden {
            let now = Instant::now();
            self.state.mode = AppMode::Collapsed;
            self.state.collapsed_visual = CollapsedVisualState::Compact;
            self.peek_state = CollapsedPeekState::Idle;
            self.state.pixel_shift_px = self
                .state
                .pixel_shift
                .next_offset_px(self.state.config.general.oled_pixel_shift);
            let idle = self.idle_collapsed_frame(now);
            self.set_pill_window(
                idle.width_dip,
                COLLAPSED_H_DIP,
                COLLAPSED_TOP_DIP,
                self.state.pixel_shift_px,
                false,
            );
            self.paint_frame(idle, now);
            // SAFETY: Restores collapsed pill after exiting fullscreen without stealing focus.
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
            self.reassert_topmost_if_visible();
            self.arm_collapsed_idle_timers(now);
            self.sync_lyrics_timer();
            self.tray.update_tooltip(&build_tooltip(&self.state));
        } else if !fs {
            self.reassert_topmost_if_visible();
        }
    }

    fn on_animation_tick(&mut self, now: Instant) {
        let mut needs_paint = false;

        if self.eyes.is_blinking() {
            let _ = self.eyes.tick_blink(now);
            needs_paint = true;
        }

        if let Some(anim) = self.anim.as_mut() {
            let kind = anim.kind();
            let (frame, settled) = anim.sample(now);
            if settled {
                match kind {
                    AnimKind::CardExpand => {
                        self.anim = None;
                        self.state.mode = AppMode::Expanded;
                        // Shrink HWND once to exact 420x296 DIP on settle.
                        self.set_pill_window(
                            EXPANDED_W_DIP,
                            EXPANDED_H_DIP,
                            EXPANDED_TOP_DIP,
                            0,
                            false,
                        );
                        self.sync_pomodoro_timers(now);
                        self.paint_frame(AnimFrame::EXPANDED, now);
                        let want_focus = self.focus_edit_on_settle;
                        self.focus_edit_on_settle = false;
                        self.sync_edit_popup(want_focus);
                        needs_paint = false;
                    }
                    AnimKind::CardCollapse => {
                        self.finish_collapse();
                        needs_paint = false;
                    }
                    AnimKind::PeekExpand => {
                        self.anim = None;
                        self.peek_state = CollapsedPeekState::Peeking;
                        // Shrink HWND once to exact 180x28 DIP on hover-peek settle.
                        self.set_pill_window(
                            HOVER_PEEK_W_DIP,
                            COLLAPSED_H_DIP,
                            COLLAPSED_TOP_DIP,
                            self.state.pixel_shift_px,
                            false,
                        );
                        self.paint_frame(AnimFrame::HOVER_PEEK, now);
                        needs_paint = false;
                    }
                    AnimKind::PeekShrink => {
                        self.finish_peek_shrink(now);
                        needs_paint = false;
                    }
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
        // SAFETY: Temporary 10ms timer strictly killed when any_animation_active() is false (no timeBeginPeriod).
        unsafe { SetTimer(Some(self.hwnd), IDT_ANIMATION, ANIM_TICK_MS, None) };
    }

    fn arm_hover_leave_timer(&self) {
        // SAFETY: One-shot 120ms anti-flicker hover leave timer; killed on first tick or re-enter.
        unsafe {
            SetTimer(
                Some(self.hwnd),
                IDT_HOVER_LEAVE,
                HOVER_LEAVE_DEBOUNCE_MS,
                None,
            )
        };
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

    fn arm_notes_autosave(&self) {
        // SAFETY: Resets one-shot 800ms debounce timer on each note edit.
        unsafe {
            SetTimer(
                Some(self.hwnd),
                IDT_NOTES_AUTOSAVE,
                NOTES_AUTOSAVE_DEBOUNCE_MS,
                None,
            )
        };
    }

    fn arm_lyrics_debounce(&self) {
        // SAFETY: Resets one-shot 500ms debounce timer on track change.
        unsafe {
            SetTimer(
                Some(self.hwnd),
                IDT_LYRICS_DEBOUNCE,
                LYRICS_DEBOUNCE_MS,
                None,
            )
        };
    }

    fn flush_notes_now(&mut self) {
        self.kill_timer(IDT_NOTES_AUTOSAVE);
        let _ = self.state.notes.flush_if_dirty(&self.state.storage_dir);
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
            IDT_HOVER_LEAVE,
            IDT_GAMING_NOTIF_REVERT,
            IDT_NOTES_AUTOSAVE,
            IDT_LYRICS_DEBOUNCE,
            IDT_LYRICS_TICK,
            IDT_LINK_PAIR_TIMEOUT,
        ] {
            self.kill_timer(id);
        }
    }

    fn stop_link_server(&mut self) {
        self.kill_timer(IDT_LINK_PAIR_TIMEOUT);
        self.clip_listener = None;
        if let Some(handle) = self.link_server.take() {
            handle.shutdown_and_join();
        }
        self.state.link.reset_session();
    }

    fn load_saved_link_psk(&self) -> Option<Psk256> {
        let b64 = self.state.config.link.encrypted_psk_b64.trim();
        if b64.is_empty() {
            return None;
        }
        let blob = unprotect_secret_b64_with_entropy(b64, LINK_DPAPI_ENTROPY).ok()?;
        let bytes: [u8; 32] = blob.as_bytes().try_into().ok()?;
        Some(Psk256::from_bytes(bytes))
    }

    fn start_link_server_saved(&mut self) {
        self.stop_link_server();
        let saved_psk = self.load_saved_link_psk();
        if saved_psk.is_none() {
            return;
        }
        let port = self.state.config.link.port.max(1024);
        match LinkServerHandle::start(
            port,
            saved_psk,
            None,
            self.worker_queue.clone(),
            UiNotifier(self.hwnd.0 as isize),
            self.state.link.generation,
        ) {
            Ok(handle) => {
                self.link_server = Some(handle);
                self.sync_clipboard_listener();
            }
            Err(err) => {
                self.tray.show_balloon("Robi Link error", &err.to_string());
            }
        }
    }

    fn sync_clipboard_listener(&mut self) {
        let want = self.state.config.link.enabled
            && self.state.config.link.auto_push_clipboard
            && self.link_server.is_some()
            && self.state.mode != AppMode::Disabled;
        if want && self.clip_listener.is_none() {
            self.clip_listener = ClipboardListenerGuard::register(self.hwnd).ok();
        } else if !want {
            self.clip_listener = None;
        }
    }

    fn toggle_link_enabled(&mut self) {
        if !self.state.config.link.enabled {
            if self.state.config.link.encrypted_psk_b64.is_empty() {
                // Keep link.enabled = false until QR pairing actually succeeds.
                self.start_link_pairing();
                return;
            }
            self.state.config.link.enabled = true;
            let _ = config::save(&self.state.storage_dir, &self.state.config);
            if self.state.mode != AppMode::Disabled {
                self.start_link_server_saved();
            }
        } else {
            self.state.config.link.enabled = false;
            let _ = config::save(&self.state.storage_dir, &self.state.config);
            self.stop_link_server();
        }
    }

    fn toggle_link_auto_push(&mut self) {
        self.state.config.link.auto_push_clipboard = !self.state.config.link.auto_push_clipboard;
        let _ = config::save(&self.state.storage_dir, &self.state.config);
        self.sync_clipboard_listener();
    }

    fn start_link_pairing(&mut self) {
        let lan_ip = match discover_lan_ipv4(&self.state.config.link.bind_ip_override) {
            Ok(ip) => ip,
            Err(err) => {
                self.tray
                    .show_balloon("Robi Link pairing", &err.to_string());
                return;
            }
        };
        let mut psk_bytes = [0u8; 32];
        if fill_csprng(&mut psk_bytes).is_err() {
            self.tray
                .show_balloon("Robi Link pairing", "CSPRNG unavailable.");
            return;
        }
        let pairing_psk = Psk256::from_bytes(psk_bytes);
        volatile_zeroize(&mut psk_bytes);

        let port = self.state.config.link.port.max(1024);
        let pc_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Robi-PC".to_string());
        let (uri, fp) = build_pairing_uri(lan_ip, port, &pairing_psk, &pc_name);
        let Ok((qr_size, qr_modules)) = encode_qr_matrix(&uri) else {
            self.tray
                .show_balloon("Robi Link pairing", "Failed to encode QR code.");
            return;
        };

        if self.state.mode == AppMode::Disabled {
            self.wake_from_disabled();
        }
        self.stop_link_server();
        let saved_psk = self.load_saved_link_psk();
        match LinkServerHandle::start(
            port,
            saved_psk,
            Some(pairing_psk),
            self.worker_queue.clone(),
            UiNotifier(self.hwnd.0 as isize),
            self.state.link.generation,
        ) {
            Ok(handle) => {
                let bound = handle.bound_port();
                self.link_server = Some(handle);
                self.edit_popup.hide();
                self.state.link.pairing_modal = Some(PairingModalData {
                    uri,
                    qr_size,
                    qr_modules,
                    fingerprint: fp,
                    endpoint: format!("{lan_ip}:{bound}"),
                });
                // SAFETY: One-shot 120s pairing window timer; killed on pair, cancel, or teardown.
                unsafe {
                    SetTimer(
                        Some(self.hwnd),
                        IDT_LINK_PAIR_TIMEOUT,
                        PAIR_TIMEOUT_MS,
                        None,
                    )
                };
                if !self.state.is_expanded_or_expanding() {
                    self.expand(None, true, false);
                } else {
                    self.paint_now();
                }
            }
            Err(err) => {
                self.tray.show_balloon("Robi Link error", &err.to_string());
            }
        }
    }

    fn cancel_link_pairing(&mut self) {
        self.kill_timer(IDT_LINK_PAIR_TIMEOUT);
        self.state.link.pairing_modal = None;
        let (keep_running, cfg_changed) =
            reconcile_link_config_on_pair_cancel(&mut self.state.config.link);
        if cfg_changed {
            let _ = config::save(&self.state.storage_dir, &self.state.config);
        }
        if keep_running && self.state.mode != AppMode::Disabled {
            self.start_link_server_saved();
        } else {
            self.stop_link_server();
        }
        self.sync_edit_popup(false);
        self.paint_now();
    }

    fn unpair_link(&mut self) {
        self.stop_link_server();
        self.state.config.link.encrypted_psk_b64.clear();
        self.state.config.link.paired_device_name.clear();
        self.state.config.link.enabled = false;
        let _ = config::save(&self.state.storage_dir, &self.state.config);
        self.tray
            .show_balloon("Robi Link", "Phone unpaired and key cleared.");
        self.paint_now();
    }

    fn push_clipboard_to_link(&mut self) {
        if should_skip_sensitive_clipboard() {
            self.tray
                .show_balloon("Robi Link", "Skipped sensitive clipboard content.");
            return;
        }
        let Some(ref server) = self.link_server else {
            self.tray
                .show_balloon("Robi Link", "Enable Robi Link first.");
            return;
        };
        match read_text_from_clipboard(self.hwnd, MAX_CLIP_BYTES) {
            Ok(Some(text)) if !text.is_empty() => match server.push_or_stage_clipboard(text) {
                Ok(true) => self.tray.show_balloon("Robi Link", "Clipboard sent live."),
                Ok(false) => self
                    .tray
                    .show_balloon("Robi Link", "Clipboard staged for Android Pull."),
                Err(err) => self.tray.show_balloon("Robi Link", &err.to_string()),
            },
            Ok(_) => self
                .tray
                .show_balloon("Robi Link", "Clipboard has no text."),
            Err(err) => self.tray.show_balloon("Robi Link", &err.to_string()),
        }
    }

    fn send_file_to_link(&mut self) {
        let Some(ref server) = self.link_server else {
            self.tray
                .show_balloon("Robi Link", "Enable Robi Link first.");
            return;
        };
        if !self.state.link.peer_connected {
            self.tray
                .show_balloon("Robi Link", "Enable Live Link on Android first.");
            return;
        }
        if let Some(path) = pick_file_for_link(self.hwnd) {
            if let Err(err) = server.send_file(path) {
                self.tray.show_balloon("Robi Link", &err.to_string());
            }
        }
    }

    fn on_clipboard_update(&mut self) {
        if !self.state.config.link.enabled || !self.state.config.link.auto_push_clipboard {
            return;
        }
        let seq = clipboard_sequence_number();
        if should_ignore_clipboard_update(seq, self.state.link.last_written_clip_seq) {
            return;
        }
        if should_skip_sensitive_clipboard() {
            return;
        }
        let Some(ref server) = self.link_server else {
            return;
        };
        if let Ok(Some(text)) = read_text_from_clipboard(self.hwnd, MAX_CLIP_BYTES) {
            if !text.is_empty() {
                let _ = server.push_or_stage_clipboard(text);
            }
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
            .render(
                &self.state,
                frame,
                self.current_win_w_dip,
                self.current_win_h_dip,
                eye_vis,
                now,
            )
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
            AppMode::Collapsed if self.peek_state == CollapsedPeekState::Peeking => {
                AnimFrame::HOVER_PEEK
            }
            _ => self.idle_collapsed_frame(Instant::now()),
        }
    }

    fn reposition_for_current_mode(&mut self) {
        if self.state.mode == AppMode::GamingHud {
            let top_right = self.state.gaming.hud_position == HudPosition::TopRight;
            self.current_win_w_dip = GAMING_HUD_W_DIP;
            self.current_win_h_dip = GAMING_HUD_H_DIP;
            let rect = compute_gaming_hud_rect(
                self.state.layout,
                GAMING_HUD_W_DIP,
                GAMING_HUD_H_DIP,
                GAMING_HUD_TOP_DIP,
                top_right,
            );
            set_window_rect(self.hwnd, rect, false);
            return;
        }
        let now = Instant::now();
        let (w, h, top, shift) = if self.state.mode == AppMode::AnimatingExpand
            || self.state.mode == AppMode::AnimatingCollapse
        {
            (SWAP_W_DIP, SWAP_H_DIP, EXPANDED_TOP_DIP, 0)
        } else if self.state.mode == AppMode::Expanded {
            (EXPANDED_W_DIP, EXPANDED_H_DIP, EXPANDED_TOP_DIP, 0)
        } else if self.peek_state == CollapsedPeekState::Peeking {
            (
                HOVER_PEEK_W_DIP,
                COLLAPSED_H_DIP,
                COLLAPSED_TOP_DIP,
                self.state.pixel_shift_px,
            )
        } else {
            (
                self.idle_collapsed_w(now),
                COLLAPSED_H_DIP,
                COLLAPSED_TOP_DIP,
                self.state.pixel_shift_px,
            )
        };
        self.set_pill_window(w, h, top, shift, false);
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
    let flags = if activate {
        Default::default()
    } else {
        SWP_NOACTIVATE
    };
    // SAFETY: Moves/resizes our own top-level HWND while preserving HWND_TOPMOST Z-order.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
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

fn reconcile_link_config_on_pair_cancel(cfg: &mut config::LinkConfig) -> (bool, bool) {
    if cfg.encrypted_psk_b64.trim().is_empty() {
        let changed = cfg.enabled;
        cfg.enabled = false;
        (false, changed)
    } else {
        (cfg.enabled, false)
    }
}

fn build_tooltip(state: &AppState) -> String {
    let status = if state.mode == AppMode::Disabled {
        "Robi (Sleeping)"
    } else if state.mode == AppMode::GamingHud {
        "Robi (Gaming HUD)"
    } else {
        "Robi"
    };
    if state.hotkey_conflicts.is_empty() {
        status.to_string()
    } else {
        format!("{status} - Hotkey conflict: {}", state.hotkey_conflicts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_cancel_disables_unpaired_and_preserves_paired_config() {
        let mut unpaired = config::LinkConfig {
            enabled: true,
            ..Default::default()
        };
        let (keep, changed) = reconcile_link_config_on_pair_cancel(&mut unpaired);
        assert!(!keep);
        assert!(changed);
        assert!(!unpaired.enabled);

        let mut paired = config::LinkConfig {
            enabled: true,
            encrypted_psk_b64: "ALREADY_PAIRED".to_string(),
            ..Default::default()
        };
        let (keep_p, changed_p) = reconcile_link_config_on_pair_cancel(&mut paired);
        assert!(keep_p);
        assert!(!changed_p);
        assert!(paired.enabled);
    }
}
