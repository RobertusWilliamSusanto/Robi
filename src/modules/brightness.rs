use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use crate::win32::display::{
    ddc_read_percent, ddc_write_percent, enumerate_monitors, BrightnessBackend, DisplayMonitorInfo,
    WmiBrightnessSession,
};

use super::{MonitorSnapshot, UiNotifier, WorkerEvent, WorkerEventQueue};

enum BrightnessCmd {
    Read {
        generation: u64,
        selected_idx: usize,
    },
    Set {
        generation: u64,
        monitor_idx: usize,
        percent: u8,
    },
}

#[derive(Default)]
pub struct BrightnessState {
    pub monitors: Vec<MonitorSnapshot>,
    pub selected_idx: usize,
    pub dragging: bool,
    pub pending_commit: Option<(usize, u8)>,
    pub status_msg: Option<String>,
    pub loading: bool,
    pub generation: u64,
    worker_tx: Option<Sender<BrightnessCmd>>,
}

impl BrightnessState {
    pub fn current_monitor(&self) -> Option<&MonitorSnapshot> {
        self.monitors.get(self.selected_idx)
    }

    pub fn open_tab(&mut self, notifier: UiNotifier, queue: WorkerEventQueue) {
        if self.worker_tx.is_some() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        self.loading = true;
        self.status_msg = None;
        let selected_idx = self.selected_idx;

        let (tx, rx) = mpsc::channel::<BrightnessCmd>();
        self.worker_tx = Some(tx);

        thread::spawn(move || {
            worker_loop(rx, notifier, queue, gen, selected_idx);
        });
    }

    pub fn close_tab(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.dragging = false;
        self.pending_commit = None;
        self.loading = false;
        // Dropping sender terminates the blocked MTA worker cleanly and frees ComGuard.
        self.worker_tx = None;
    }

    pub fn set_slider_live(&mut self, pct: u8) -> bool {
        let clamped = pct.min(100);
        let Some(mon) = self.monitors.get_mut(self.selected_idx) else {
            return false;
        };
        if mon.backend == BrightnessBackend::Unsupported {
            return false;
        }
        let changed = mon.percent != Some(clamped);
        mon.percent = Some(clamped);
        self.pending_commit = Some((self.selected_idx, clamped));
        self.status_msg = None;
        changed
    }

    pub fn flush_debounced(&mut self) -> bool {
        let Some((monitor_idx, percent)) = self.pending_commit.take() else {
            return false;
        };
        let Some(tx) = &self.worker_tx else {
            return false;
        };
        tx.send(BrightnessCmd::Set {
            generation: self.generation,
            monitor_idx,
            percent,
        })
        .is_ok()
    }

    pub fn cycle_monitor(&mut self) {
        if self.monitors.len() < 2 {
            return;
        }
        self.selected_idx = (self.selected_idx + 1) % self.monitors.len();
        self.pending_commit = None;
        self.status_msg = None;
        if let Some(tx) = &self.worker_tx {
            let _ = tx.send(BrightnessCmd::Read {
                generation: self.generation,
                selected_idx: self.selected_idx,
            });
        }
    }

    pub fn apply_event(&mut self, event: WorkerEvent) -> bool {
        match event {
            WorkerEvent::BrightnessSnapshot {
                generation,
                selected_idx,
                monitors,
            } => {
                if generation != self.generation {
                    return false;
                }
                self.loading = false;
                self.monitors = monitors;
                if !self.monitors.is_empty() {
                    self.selected_idx = selected_idx.min(self.monitors.len() - 1);
                }
                self.status_msg = self.current_monitor().and_then(|m| m.error.clone());
                true
            }
            WorkerEvent::BrightnessApplied {
                generation,
                monitor_idx,
                percent,
                result,
            } => {
                if generation != self.generation {
                    return false;
                }
                match result {
                    Ok(()) => {
                        if let Some(mon) = self.monitors.get_mut(monitor_idx) {
                            if !self.dragging && self.pending_commit.is_none() {
                                mon.percent = Some(percent);
                            }
                            mon.error = None;
                        }
                        self.status_msg = None;
                    }
                    Err(msg) => {
                        if let Some(mon) = self.monitors.get_mut(monitor_idx) {
                            mon.error = Some(msg.clone());
                        }
                        self.status_msg = Some(msg);
                    }
                }
                true
            }
            _ => false,
        }
    }
}

fn worker_loop(
    rx: Receiver<BrightnessCmd>,
    notifier: UiNotifier,
    queue: WorkerEventQueue,
    initial_gen: u64,
    initial_idx: usize,
) {
    let wmi = WmiBrightnessSession::connect().ok();
    let infos = enumerate_monitors();
    let initial_snaps = build_snapshots(&infos, wmi.as_ref());
    queue.push(WorkerEvent::BrightnessSnapshot {
        generation: initial_gen,
        selected_idx: initial_idx,
        monitors: initial_snaps,
    });
    notifier.notify_worker_event();

    // Blocks on rx.recv() with 0.0% CPU until Brightness tab sends a command or closes.
    while let Ok(first) = rx.recv() {
        let mut latest_cmd = first;
        // Latest-wins draining: skip intermediate slider commits queued during slow WMI/DDC writes.
        loop {
            match rx.try_recv() {
                Ok(next) => latest_cmd = next,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }

        match latest_cmd {
            BrightnessCmd::Read {
                generation,
                selected_idx,
            } => {
                let snaps = build_snapshots(&infos, wmi.as_ref());
                queue.push(WorkerEvent::BrightnessSnapshot {
                    generation,
                    selected_idx,
                    monitors: snaps,
                });
                notifier.notify_worker_event();
            }
            BrightnessCmd::Set {
                generation,
                monitor_idx,
                percent,
            } => {
                let result = match infos.get(monitor_idx) {
                    None => Err("Display not found.".to_string()),
                    Some(info) => match info.backend {
                        BrightnessBackend::Wmi => match &wmi {
                            Some(sess) => sess.write_percent(percent).map_err(|_| {
                                "Internal brightness control unavailable.".to_string()
                            }),
                            None => Err("Internal brightness control unavailable.".to_string()),
                        },
                        BrightnessBackend::DdcCi => {
                            ddc_write_percent(info.id, percent).map_err(|e| e.to_string())
                        }
                        BrightnessBackend::Unsupported => {
                            Err("Brightness unavailable on virtual display.".to_string())
                        }
                    },
                };
                queue.push(WorkerEvent::BrightnessApplied {
                    generation,
                    monitor_idx,
                    percent,
                    result,
                });
                notifier.notify_worker_event();
            }
        }
    }
}

fn build_snapshots(
    infos: &[DisplayMonitorInfo],
    wmi: Option<&WmiBrightnessSession>,
) -> Vec<MonitorSnapshot> {
    infos
        .iter()
        .map(|info| {
            let (percent, error) = match info.backend {
                BrightnessBackend::Wmi => match wmi.and_then(|s| s.read_percent().ok()) {
                    Some(p) => (Some(p), None),
                    None => (
                        None,
                        Some("Internal brightness control unavailable.".to_string()),
                    ),
                },
                BrightnessBackend::DdcCi => match ddc_read_percent(info.id) {
                    Ok(p) => (Some(p), None),
                    Err(_) => (None, Some("Enable DDC/CI in monitor OSD.".to_string())),
                },
                BrightnessBackend::Unsupported => (
                    None,
                    Some("Brightness unavailable on virtual display.".to_string()),
                ),
            };
            MonitorSnapshot {
                friendly_name: info.friendly_name.clone(),
                backend: info.backend,
                percent,
                error,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_wins_debounce_overwrites_pending() {
        let mut st = BrightnessState {
            monitors: vec![MonitorSnapshot {
                friendly_name: "Internal Display".into(),
                backend: BrightnessBackend::Wmi,
                percent: Some(50),
                error: None,
            }],
            ..Default::default()
        };
        assert!(st.set_slider_live(62));
        assert!(st.set_slider_live(78));
        assert_eq!(st.pending_commit, Some((0, 78)));
        assert_eq!(st.current_monitor().unwrap().percent, Some(78));
    }

    #[test]
    fn cycles_monitors_when_multiple_present() {
        let mut st = BrightnessState {
            monitors: vec![
                MonitorSnapshot {
                    friendly_name: "Internal".into(),
                    backend: BrightnessBackend::Wmi,
                    percent: Some(70),
                    error: None,
                },
                MonitorSnapshot {
                    friendly_name: "DELL U2723QE".into(),
                    backend: BrightnessBackend::DdcCi,
                    percent: Some(55),
                    error: None,
                },
            ],
            ..Default::default()
        };
        assert_eq!(st.selected_idx, 0);
        st.cycle_monitor();
        assert_eq!(st.selected_idx, 1);
        st.cycle_monitor();
        assert_eq!(st.selected_idx, 0);
    }
}
