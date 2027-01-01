pub mod ai_translate;
pub mod brightness;
pub mod currency;
pub mod gaming;
pub mod hardware;
pub mod link;
pub mod lyrics;
pub mod notes;
pub mod pomodoro;
pub mod quick_controls;
pub mod updater;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use self::hardware::HardwareSnapshot;
use crate::storage::rates_cache::RatesCache;
use crate::win32::display::BrightnessBackend;
use crate::win32::radios::RadiosSnapshot;
use crate::win32::window::WM_APP_WORKER_EVENT;

#[derive(Clone, Debug)]
pub struct MonitorSnapshot {
    pub friendly_name: String,
    pub backend: BrightnessBackend,
    pub percent: Option<u8>,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub enum WorkerEvent {
    BrightnessSnapshot {
        generation: u64,
        selected_idx: usize,
        monitors: Vec<MonitorSnapshot>,
    },
    BrightnessApplied {
        generation: u64,
        monitor_idx: usize,
        percent: u8,
        result: Result<(), String>,
    },
    HardwareSnapshot {
        generation: u64,
        snapshot: HardwareSnapshot,
    },
    GamingMetrics {
        generation: u64,
        cpu_pct: Option<f32>,
        gpu_pct: Option<f32>,
        vram_used_bytes: Option<u64>,
        ram_load_pct: u32,
    },
    GamingNotification {
        generation: u64,
        app_name: String,
        sender: String,
        extra_count: usize,
    },
    GamingNotifyStatus {
        generation: u64,
        status: crate::win32::notifications::NotifyStatus,
    },
    ProcessTerminated {
        generation: u64,
        name: String,
        result: Result<(), String>,
    },
    CurrencyFetched {
        generation: u64,
        result: Result<RatesCache, String>,
    },
    AiResponse {
        generation: u64,
        result: Result<String, String>,
        status_tone: ai_translate::StatusTone,
    },
    NoteSummary {
        generation: u64,
        note_id: u32,
        result: Result<String, String>,
        status_tone: ai_translate::StatusTone,
    },
    RadiosSnapshot {
        generation: u64,
        snapshot: RadiosSnapshot,
    },
    AudioSnapshot {
        generation: u64,
        volume_pct: Option<u8>,
        muted: bool,
    },
    UpdateChecked {
        generation: u64,
        manual: bool,
        outcome: updater::UpdateCheckOutcome,
    },
    MediaUpdate {
        generation: u64,
        snapshot: Option<crate::win32::media_smtc::MediaSnapshot>,
    },
    LyricsFetched {
        generation: u64,
        track_key: String,
        result: Result<lyrics::LyricsContent, String>,
    },
    LinkPaired {
        generation: u64,
        encrypted_psk_b64: String,
        fingerprint: String,
    },
    LinkPeerConnected {
        generation: u64,
        peer_ip: String,
    },
    LinkPeerDisconnected {
        generation: u64,
    },
    LinkClipboardReceived {
        generation: u64,
        text: String,
    },
    LinkTransferCompleted {
        generation: u64,
        filename: String,
        outbound: bool,
        result: Result<String, String>,
    },
    LinkError {
        generation: u64,
        message: String,
    },
}

#[derive(Clone, Default)]
pub struct WorkerEventQueue {
    inner: Arc<Mutex<VecDeque<WorkerEvent>>>,
}

impl WorkerEventQueue {
    pub fn push(&self, event: WorkerEvent) {
        if let Ok(mut q) = self.inner.lock() {
            q.push_back(event);
        }
    }

    /// Non-blocking push for Core Audio callbacks (never blocks if UI holds mutex).
    pub fn try_push(&self, event: WorkerEvent) -> bool {
        let Ok(mut q) = self.inner.try_lock() else {
            return false;
        };
        q.push_back(event);
        true
    }

    pub fn drain(&self) -> Vec<WorkerEvent> {
        let Ok(mut q) = self.inner.lock() else {
            return Vec::new();
        };
        q.drain(..).collect()
    }
}

/// Safe wrapper to notify the UI thread from worker threads without exposing HWND directly.
#[derive(Clone, Copy)]
pub struct UiNotifier(pub isize);

impl UiNotifier {
    pub fn notify_worker_event(self) {
        use std::ffi::c_void;
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

        let hwnd = HWND(self.0 as *mut c_void);
        if !hwnd.is_invalid() {
            // SAFETY: PostMessageW fails harmlessly if the target HWND is already destroyed.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_APP_WORKER_EVENT, WPARAM(0), LPARAM(0)) };
        }
    }
}
