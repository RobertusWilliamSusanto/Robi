use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;

use crate::win32::audio_ctrl::AudioWorkerHandle;
use crate::win32::hardware::{read_power_state, BatteryInfo};
use crate::win32::radios::{query_radios_mta, toggle_radio_mta, RadioKindTarget, RadioStatus};

use super::{UiNotifier, WorkerEvent, WorkerEventQueue};

pub fn try_begin_radio_toggle(busy: &AtomicBool) -> bool {
    busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

struct BusyResetGuard(Arc<AtomicBool>);

impl Drop for BusyResetGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct QuickControlsState {
    pub wifi: RadioStatus,
    pub bluetooth: RadioStatus,
    pub wifi_busy: Arc<AtomicBool>,
    pub bt_busy: Arc<AtomicBool>,
    pub radios_loading: bool,
    pub battery: Option<BatteryInfo>,
    pub energy_saver: bool,
    pub volume_pct: Option<u8>,
    pub muted: bool,
    pub volume_dragging: bool,
    pub status_msg: Option<String>,
    pub generation: u64,
    shared_gen: Arc<AtomicU64>,
    audio_worker: Option<AudioWorkerHandle>,
}

impl Default for QuickControlsState {
    fn default() -> Self {
        Self {
            wifi: RadioStatus::default(),
            bluetooth: RadioStatus::default(),
            wifi_busy: Arc::new(AtomicBool::new(false)),
            bt_busy: Arc::new(AtomicBool::new(false)),
            radios_loading: false,
            battery: None,
            energy_saver: false,
            volume_pct: None,
            muted: false,
            volume_dragging: false,
            status_msg: None,
            generation: 0,
            shared_gen: Arc::new(AtomicU64::new(0)),
            audio_worker: None,
        }
    }
}

impl QuickControlsState {
    pub fn open_tab(&mut self, notifier: UiNotifier, queue: WorkerEventQueue) {
        if self.audio_worker.is_some() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        self.shared_gen.store(gen, Ordering::Release);
        self.status_msg = None;
        self.radios_loading = true;
        self.refresh_power_status();

        // Separate MTA audio worker so slow radio calls never stall volume drags.
        self.audio_worker = Some(AudioWorkerHandle::spawn(
            gen,
            Arc::clone(&self.shared_gen),
            notifier,
            queue.clone(),
        ));

        thread::spawn(move || {
            let snapshot = query_radios_mta();
            queue.push(WorkerEvent::RadiosSnapshot {
                generation: gen,
                snapshot,
            });
            notifier.notify_worker_event();
        });
    }

    pub fn close_tab(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.shared_gen.store(self.generation, Ordering::Release);
        self.volume_dragging = false;
        self.radios_loading = false;
        if let Some(mut worker) = self.audio_worker.take() {
            worker.stop();
        }
    }

    pub fn refresh_power_status(&mut self) {
        let (battery, energy_saver) = read_power_state();
        self.battery = battery;
        self.energy_saver = energy_saver;
    }

    pub fn toggle_wifi(&mut self, notifier: UiNotifier, queue: WorkerEventQueue) -> bool {
        if !try_begin_radio_toggle(&self.wifi_busy) {
            return false;
        }
        let desired_on = !self.wifi.on;
        let busy = Arc::clone(&self.wifi_busy);
        let gen = self.generation;
        self.status_msg = None;
        thread::spawn(move || {
            let _reset = BusyResetGuard(busy);
            let snapshot = toggle_radio_mta(RadioKindTarget::WiFi, desired_on);
            queue.push(WorkerEvent::RadiosSnapshot {
                generation: gen,
                snapshot,
            });
            notifier.notify_worker_event();
        });
        true
    }

    pub fn toggle_bluetooth(&mut self, notifier: UiNotifier, queue: WorkerEventQueue) -> bool {
        if !try_begin_radio_toggle(&self.bt_busy) {
            return false;
        }
        let desired_on = !self.bluetooth.on;
        let busy = Arc::clone(&self.bt_busy);
        let gen = self.generation;
        self.status_msg = None;
        thread::spawn(move || {
            let _reset = BusyResetGuard(busy);
            let snapshot = toggle_radio_mta(RadioKindTarget::Bluetooth, desired_on);
            queue.push(WorkerEvent::RadiosSnapshot {
                generation: gen,
                snapshot,
            });
            notifier.notify_worker_event();
        });
        true
    }

    pub fn is_wifi_busy(&self) -> bool {
        self.wifi_busy.load(Ordering::Acquire)
    }

    pub fn is_bt_busy(&self) -> bool {
        self.bt_busy.load(Ordering::Acquire)
    }

    pub fn set_volume_live(&mut self, pct: u8) -> bool {
        let clamped = pct.min(100);
        let changed = self.volume_pct != Some(clamped);
        self.volume_pct = Some(clamped);
        if let Some(worker) = &self.audio_worker {
            worker.set_volume(clamped);
        }
        changed
    }

    pub fn toggle_mute(&mut self) {
        if let Some(worker) = &self.audio_worker {
            worker.toggle_mute();
        }
    }

    pub fn apply_event(&mut self, event: WorkerEvent) -> bool {
        match event {
            WorkerEvent::RadiosSnapshot {
                generation,
                snapshot,
            } => {
                if generation != self.generation {
                    return false;
                }
                self.radios_loading = false;
                self.wifi = snapshot.wifi;
                self.bluetooth = snapshot.bluetooth;
                if snapshot.status_note.is_some() {
                    self.status_msg = snapshot.status_note;
                }
                true
            }
            WorkerEvent::AudioSnapshot {
                generation,
                volume_pct,
                muted,
            } => {
                if generation != self.generation {
                    return false;
                }
                if !self.volume_dragging {
                    self.volume_pct = volume_pct;
                }
                self.muted = muted;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radio_busy_flag_coalesces_duplicate_clicks() {
        let busy = AtomicBool::new(false);
        assert!(try_begin_radio_toggle(&busy));
        assert!(!try_begin_radio_toggle(&busy));
        busy.store(false, Ordering::Release);
        assert!(try_begin_radio_toggle(&busy));
    }

    #[test]
    fn generation_discards_stale_events() {
        let mut st = QuickControlsState {
            generation: 5,
            ..Default::default()
        };
        let stale = WorkerEvent::AudioSnapshot {
            generation: 4,
            volume_pct: Some(20),
            muted: true,
        };
        assert!(!st.apply_event(stale));
        assert_eq!(st.volume_pct, None);

        let fresh = WorkerEvent::AudioSnapshot {
            generation: 5,
            volume_pct: Some(64),
            muted: false,
        };
        assert!(st.apply_event(fresh));
        assert_eq!(st.volume_pct, Some(64));
    }
}
