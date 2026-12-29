use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::win32::hardware::{
    current_pid, enumerate_processes, read_battery_info, read_ram_info, read_system_times,
    terminate_process_checked, BatteryInfo, PdhEngineSample, PdhHardwareQuery, RawProcessSample,
    SystemTimesSample,
};

use super::{UiNotifier, WorkerEvent, WorkerEventQueue};

pub const CONFIRM_TIMEOUT_SECS: u64 = 3;
pub const TOP_PROCESS_COUNT: usize = 5;

const BLOCKED_CRITICAL_NAMES: &[&str] = &[
    "csrss.exe",
    "smss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "svchost.exe",
    "dwm.exe",
    "explorer.exe",
    "fontdrvhost.exe",
    "sihost.exe",
    "system",
    "registry",
    "memory compression",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProcessSort {
    #[default]
    Cpu,
    Ram,
}

#[derive(Clone, Debug)]
pub struct ProcessRow {
    pub pid: u32,
    pub creation_time: u64,
    pub name: String,
    pub cpu_pct: f32,
    pub working_set_bytes: u64,
    pub can_terminate: bool,
}

#[derive(Clone, Debug, Default)]
pub struct HardwareSnapshot {
    pub cpu_pct: Option<f32>,
    pub ram_used_bytes: u64,
    pub ram_total_bytes: u64,
    pub ram_load_pct: u32,
    pub gpu_pct: Option<f32>,
    pub npu_pct: Option<f32>,
    pub vram_used_bytes: Option<u64>,
    pub battery: Option<BatteryInfo>,
    pub top_processes: Vec<ProcessRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingTerminate {
    pub pid: u32,
    pub creation_time: u64,
    pub name: String,
    pub expires_at: Instant,
}

enum HardwareCmd {
    Sample {
        generation: u64,
        sort: ProcessSort,
    },
    GamingSample {
        generation: u64,
    },
    Terminate {
        generation: u64,
        pid: u32,
        creation_time: u64,
        name: String,
    },
}

#[derive(Default)]
pub struct HardwareState {
    pub snapshot: Option<HardwareSnapshot>,
    pub sort: ProcessSort,
    pub pending_terminate: Option<PendingTerminate>,
    pub status_msg: Option<String>,
    pub generation: u64,
    cancel: Option<Arc<AtomicBool>>,
    worker_tx: Option<Sender<HardwareCmd>>,
}

impl HardwareState {
    pub fn open_tab(&mut self, notifier: UiNotifier, queue: WorkerEventQueue) {
        if self.worker_tx.is_some() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        let sort = self.sort;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        self.cancel = Some(cancel);
        self.status_msg = None;
        self.pending_terminate = None;

        let (tx, rx) = mpsc::channel::<HardwareCmd>();
        self.worker_tx = Some(tx);

        thread::spawn(move || {
            worker_loop(rx, cancel_worker, notifier, queue, gen, sort, false);
        });
    }

    pub fn open_gaming(&mut self, notifier: UiNotifier, queue: WorkerEventQueue) {
        self.close_tab();
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        let sort = self.sort;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        self.cancel = Some(cancel);

        let (tx, rx) = mpsc::channel::<HardwareCmd>();
        self.worker_tx = Some(tx);

        thread::spawn(move || {
            worker_loop(rx, cancel_worker, notifier, queue, gen, sort, true);
        });
    }

    pub fn close_tab(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Release);
        }
        // Dropping sender terminates the worker thread so PdhQueryGuard closes PDH immediately.
        self.worker_tx = None;
        self.pending_terminate = None;
        self.status_msg = None;
    }

    pub fn request_sample(&self) {
        if let Some(tx) = &self.worker_tx {
            let _ = tx.send(HardwareCmd::Sample {
                generation: self.generation,
                sort: self.sort,
            });
        }
    }

    pub fn request_gaming_sample(&self) {
        if let Some(tx) = &self.worker_tx {
            let _ = tx.send(HardwareCmd::GamingSample {
                generation: self.generation,
            });
        }
    }

    pub fn set_sort(&mut self, sort: ProcessSort) {
        if self.sort == sort {
            return;
        }
        self.sort = sort;
        self.pending_terminate = None;
        self.request_sample();
    }

    pub fn is_confirming(&self, row: &ProcessRow, now: Instant) -> bool {
        matches!(
            &self.pending_terminate,
            Some(p) if p.pid == row.pid && p.creation_time == row.creation_time && now < p.expires_at
        )
    }

    /// Keyed strictly by `(pid, creation_time)` so row re-sorting never targets the wrong process.
    pub fn on_end_click(&mut self, row_idx: usize, now: Instant) -> bool {
        let Some(row) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.top_processes.get(row_idx))
            .cloned()
        else {
            return false;
        };
        if !row.can_terminate {
            return false;
        }

        if self.is_confirming(&row, now) {
            self.pending_terminate = None;
            if let Some(tx) = &self.worker_tx {
                let _ = tx.send(HardwareCmd::Terminate {
                    generation: self.generation,
                    pid: row.pid,
                    creation_time: row.creation_time,
                    name: row.name,
                });
            }
            self.status_msg = Some("Ending process...".to_string());
            true
        } else {
            self.pending_terminate = Some(PendingTerminate {
                pid: row.pid,
                creation_time: row.creation_time,
                name: row.name,
                expires_at: now + Duration::from_secs(CONFIRM_TIMEOUT_SECS),
            });
            self.status_msg = None;
            true
        }
    }

    /// Clears expired confirmation or missing target process without allocating extra timers.
    pub fn expire_pending(&mut self, now: Instant) -> bool {
        let Some(p) = &self.pending_terminate else {
            return false;
        };
        let still_present = self.snapshot.as_ref().is_some_and(|s| {
            s.top_processes
                .iter()
                .any(|r| r.pid == p.pid && r.creation_time == p.creation_time)
        });
        if now >= p.expires_at || !still_present {
            self.pending_terminate = None;
            true
        } else {
            false
        }
    }

    pub fn apply_event(&mut self, event: WorkerEvent, now: Instant) -> bool {
        match event {
            WorkerEvent::HardwareSnapshot {
                generation,
                snapshot,
            } => {
                if generation != self.generation {
                    return false;
                }
                self.snapshot = Some(snapshot);
                self.expire_pending(now);
                true
            }
            WorkerEvent::ProcessTerminated {
                generation,
                name,
                result,
            } => {
                if generation != self.generation {
                    return false;
                }
                match result {
                    Ok(()) => {
                        self.status_msg = Some(format!("Ended {name}."));
                        self.request_sample();
                    }
                    Err(msg) => {
                        self.status_msg = Some(msg);
                    }
                }
                true
            }
            _ => false,
        }
    }
}

/// Computes total system CPU %. Remember Win32 `kernel` time INCLUDES `idle` time.
pub fn compute_system_cpu_pct(prev: SystemTimesSample, curr: SystemTimesSample) -> Option<f32> {
    let d_idle = curr.idle.saturating_sub(prev.idle);
    let d_kernel = curr.kernel.saturating_sub(prev.kernel);
    let d_user = curr.user.saturating_sub(prev.user);
    let total = d_kernel.saturating_add(d_user);
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(d_idle);
    Some(((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
}

/// Strips leading `pid_<digits>_` prefix from PDH GPU/NPU instance names.
pub fn parse_pdh_engine_bucket(instance_name: &str) -> Option<&str> {
    let bytes = instance_name.as_bytes();
    if bytes.len() < 6 {
        return None;
    }
    if !bytes[..4].eq_ignore_ascii_case(b"pid_") {
        return None;
    }
    let mut i = 4;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 4 || i >= bytes.len() || bytes[i] != b'_' {
        return None;
    }
    let bucket = &instance_name[i + 1..];
    (!bucket.is_empty()).then_some(bucket)
}

/// Aggregates PDH engine samples matching Task Manager:
/// sum across PIDs sharing the same hardware engine bucket (clamped 100%),
/// then take the maximum across unrelated buckets (never summing past 100%).
pub fn aggregate_pdh_engine_pct(samples: &[PdhEngineSample]) -> Option<f32> {
    if samples.is_empty() {
        return None;
    }
    let mut buckets: HashMap<&str, f64> = HashMap::new();
    for s in samples {
        let key = parse_pdh_engine_bucket(&s.instance_name).unwrap_or(s.instance_name.as_str());
        let entry = buckets.entry(key).or_insert(0.0);
        *entry = (*entry + s.utilization_pct.max(0.0)).min(100.0);
    }
    buckets
        .into_values()
        .fold(None, |acc: Option<f64>, v| {
            Some(acc.map_or(v, |m| m.max(v)))
        })
        .map(|v| v.clamp(0.0, 100.0) as f32)
}

/// Picks the largest dedicated VRAM usage across adapter LUIDs so hybrid iGPU/dGPU never double-counts.
pub fn aggregate_pdh_vram_bytes(samples: &[PdhEngineSample]) -> Option<u64> {
    samples
        .iter()
        .filter(|s| s.utilization_pct.is_finite() && s.utilization_pct >= 0.0)
        .map(|s| s.utilization_pct as u64)
        .max()
}

pub fn compute_process_cpu_pct(delta_proc: u64, delta_sys_total: u64) -> f32 {
    if delta_sys_total == 0 {
        return 0.0;
    }
    ((delta_proc as f64 / delta_sys_total as f64) * 100.0).clamp(0.0, 100.0) as f32
}

pub fn is_blocked_critical_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    BLOCKED_CRITICAL_NAMES.contains(&lower.as_str())
}

pub fn is_process_terminable(
    pid: u32,
    own_pid: u32,
    name: &str,
    critical_or_protected: bool,
) -> bool {
    pid != 0
        && pid != 4
        && pid != own_pid
        && !critical_or_protected
        && !is_blocked_critical_name(name)
}

/// Computes per-process CPU deltas keyed by `(pid, creation_time)` and prunes exited PIDs.
pub fn update_process_deltas(
    prev_map: &mut HashMap<(u32, u64), u64>,
    raw: &[RawProcessSample],
    delta_sys_total: u64,
    own_pid: u32,
) -> Vec<ProcessRow> {
    let mut alive: HashSet<(u32, u64)> = HashSet::with_capacity(raw.len());
    let mut rows = Vec::with_capacity(raw.len());

    for proc in raw {
        let key = (proc.pid, proc.creation_time);
        alive.insert(key);
        let curr_time = proc.kernel_time.saturating_add(proc.user_time);
        let cpu_pct = if let Some(&prev_time) = prev_map.get(&key) {
            let delta_proc = curr_time.saturating_sub(prev_time);
            compute_process_cpu_pct(delta_proc, delta_sys_total)
        } else {
            0.0
        };
        prev_map.insert(key, curr_time);

        rows.push(ProcessRow {
            pid: proc.pid,
            creation_time: proc.creation_time,
            name: proc.name.clone(),
            cpu_pct,
            working_set_bytes: proc.working_set_bytes,
            can_terminate: is_process_terminable(
                proc.pid,
                own_pid,
                &proc.name,
                proc.critical_or_protected,
            ),
        });
    }

    // Prune exited processes immediately so memory stays bounded.
    prev_map.retain(|k, _| alive.contains(k));
    rows
}

pub fn select_top_processes(
    mut rows: Vec<ProcessRow>,
    sort: ProcessSort,
    limit: usize,
) -> Vec<ProcessRow> {
    match sort {
        ProcessSort::Cpu => rows.sort_by(|a, b| {
            b.cpu_pct
                .total_cmp(&a.cpu_pct)
                .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
        }),
        ProcessSort::Ram => rows.sort_by(|a, b| {
            b.working_set_bytes
                .cmp(&a.working_set_bytes)
                .then_with(|| b.cpu_pct.total_cmp(&a.cpu_pct))
        }),
    }
    rows.truncate(limit);
    rows
}

fn worker_loop(
    rx: Receiver<HardwareCmd>,
    cancel: Arc<AtomicBool>,
    notifier: UiNotifier,
    queue: WorkerEventQueue,
    initial_gen: u64,
    initial_sort: ProcessSort,
    gaming_only: bool,
) {
    let own_pid = current_pid();
    // PDH query lives strictly on this worker thread and closes via PdhQueryGuard on exit.
    let mut pdh = PdhHardwareQuery::open();
    let mut prev_sys = read_system_times();
    let mut prev_procs: HashMap<(u32, u64), u64> = HashMap::new();

    if gaming_only {
        // Dedicated Usage is instantaneous; CPU/GPU % stay None until tick #2 completes warm-up.
        let vram_used_bytes = pdh
            .as_mut()
            .and_then(|q| q.collect_gaming().1)
            .as_deref()
            .and_then(aggregate_pdh_vram_bytes);
        let ram = read_ram_info().unwrap_or_default();
        queue.push(WorkerEvent::GamingMetrics {
            generation: initial_gen,
            cpu_pct: None,
            gpu_pct: None,
            vram_used_bytes,
            ram_load_pct: ram.load_pct,
        });
        notifier.notify_worker_event();
    } else {
        // Baseline sample (CPU/GPU show --% until tick #2 completes warm-up without blocking UI).
        let raw_procs = enumerate_processes(own_pid);
        let rows = update_process_deltas(&mut prev_procs, &raw_procs, 0, own_pid);
        let ram = read_ram_info().unwrap_or_default();
        queue.push(WorkerEvent::HardwareSnapshot {
            generation: initial_gen,
            snapshot: HardwareSnapshot {
                cpu_pct: None,
                ram_used_bytes: ram.used_bytes,
                ram_total_bytes: ram.total_bytes,
                ram_load_pct: ram.load_pct,
                gpu_pct: None,
                npu_pct: None,
                vram_used_bytes: None,
                battery: read_battery_info(),
                top_processes: select_top_processes(rows, initial_sort, TOP_PROCESS_COUNT),
            },
        });
        notifier.notify_worker_event();
    }

    while let Ok(cmd) = rx.recv() {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        // Always drain stale Sample/GamingSample commands while preserving explicit Terminate.
        let mut active_cmd = cmd;
        if matches!(
            active_cmd,
            HardwareCmd::Sample { .. } | HardwareCmd::GamingSample { .. }
        ) {
            loop {
                match rx.try_recv() {
                    Ok(next @ HardwareCmd::Terminate { .. }) => {
                        active_cmd = next;
                        break;
                    }
                    Ok(next) => active_cmd = next,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
        }
        if cancel.load(Ordering::Acquire) {
            break;
        }

        match active_cmd {
            HardwareCmd::Sample { generation, sort } => {
                let curr_sys = read_system_times();
                let (cpu_pct, delta_sys_total) = match (prev_sys, curr_sys) {
                    (Some(p), Some(c)) => {
                        let d_k = c.kernel.saturating_sub(p.kernel);
                        let d_u = c.user.saturating_sub(p.user);
                        (compute_system_cpu_pct(p, c), d_k.saturating_add(d_u))
                    }
                    _ => (None, 0),
                };
                prev_sys = curr_sys;

                let (gpu_pct, npu_pct, vram_used_bytes) = pdh
                    .as_mut()
                    .map(|q| {
                        let s = q.collect();
                        (
                            s.gpu.as_deref().and_then(aggregate_pdh_engine_pct),
                            s.npu.as_deref().and_then(aggregate_pdh_engine_pct),
                            s.vram.as_deref().and_then(aggregate_pdh_vram_bytes),
                        )
                    })
                    .unwrap_or((None, None, None));

                let ram = read_ram_info().unwrap_or_default();
                let raw_procs = enumerate_processes(own_pid);
                let rows =
                    update_process_deltas(&mut prev_procs, &raw_procs, delta_sys_total, own_pid);

                queue.push(WorkerEvent::HardwareSnapshot {
                    generation,
                    snapshot: HardwareSnapshot {
                        cpu_pct,
                        ram_used_bytes: ram.used_bytes,
                        ram_total_bytes: ram.total_bytes,
                        ram_load_pct: ram.load_pct,
                        gpu_pct,
                        npu_pct,
                        vram_used_bytes,
                        battery: read_battery_info(),
                        top_processes: select_top_processes(rows, sort, TOP_PROCESS_COUNT),
                    },
                });
                notifier.notify_worker_event();
            }
            HardwareCmd::GamingSample { generation } => {
                let curr_sys = read_system_times();
                let cpu_pct = prev_sys
                    .zip(curr_sys)
                    .and_then(|(p, c)| compute_system_cpu_pct(p, c));
                prev_sys = curr_sys;

                let (gpu_samples, vram_samples) = pdh
                    .as_mut()
                    .map(PdhHardwareQuery::collect_gaming)
                    .unwrap_or((None, None));
                let gpu_pct = gpu_samples.as_deref().and_then(aggregate_pdh_engine_pct);
                let vram_used_bytes = vram_samples.as_deref().and_then(aggregate_pdh_vram_bytes);
                let ram = read_ram_info().unwrap_or_default();

                queue.push(WorkerEvent::GamingMetrics {
                    generation,
                    cpu_pct,
                    gpu_pct,
                    vram_used_bytes,
                    ram_load_pct: ram.load_pct,
                });
                notifier.notify_worker_event();
            }
            HardwareCmd::Terminate {
                generation,
                pid,
                creation_time,
                name,
            } => {
                let result =
                    terminate_process_checked(pid, creation_time, &name, is_blocked_critical_name);
                queue.push(WorkerEvent::ProcessTerminated {
                    generation,
                    name,
                    result,
                });
                notifier.notify_worker_event();
            }
        }
    }
    // `pdh` drops here (calling PdhCloseQuery) and `prev_procs` is freed immediately.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_cpu_delta_accounts_for_idle_inside_kernel() {
        let prev = SystemTimesSample {
            idle: 100,
            kernel: 200,
            user: 100,
        };
        let curr = SystemTimesSample {
            idle: 175,
            kernel: 300,
            user: 200,
        };
        // d_kernel = 100, d_user = 100 => total = 200, d_idle = 75 => busy = 125 => 62.5%
        let pct = compute_system_cpu_pct(prev, curr).unwrap();
        assert!((pct - 62.5).abs() < 0.01);

        // Zero-delta guard returns None.
        assert_eq!(compute_system_cpu_pct(curr, curr), None);

        // Clamp guard when idle lags behind kernel.
        let weird = SystemTimesSample {
            idle: 100,
            kernel: 200,
            user: 200,
        };
        let prev_w = SystemTimesSample {
            idle: 200,
            kernel: 100,
            user: 100,
        };
        assert_eq!(compute_system_cpu_pct(prev_w, weird), Some(100.0));
    }

    #[test]
    fn pdh_bucket_parsing_and_aggregation_matches_task_manager() {
        assert_eq!(
            parse_pdh_engine_bucket("pid_1234_luid_0x0000_0x1234_phys_0_eng_0_engtype_3D"),
            Some("luid_0x0000_0x1234_phys_0_eng_0_engtype_3D")
        );
        assert_eq!(parse_pdh_engine_bucket("invalid"), None);
        assert_eq!(parse_pdh_engine_bucket("pid__luid_0"), None);

        let samples = vec![
            PdhEngineSample {
                instance_name: "pid_100_luid_0_0_phys_0_eng_0_engtype_3D".into(),
                utilization_pct: 40.0,
            },
            PdhEngineSample {
                instance_name: "pid_200_luid_0_0_phys_0_eng_0_engtype_3D".into(),
                utilization_pct: 35.0,
            },
            // Separate engine bucket: must NOT be summed with 3D past 100%!
            PdhEngineSample {
                instance_name: "pid_300_luid_0_0_phys_0_eng_1_engtype_VideoDecode".into(),
                utilization_pct: 50.0,
            },
        ];
        // 3D sums to 75%, VideoDecode sums to 50%, max is 75%.
        let gpu = aggregate_pdh_engine_pct(&samples).unwrap();
        assert!((gpu - 75.0).abs() < 0.01);

        // Single bucket exceeding 100% clamps cleanly to 100%.
        let over = vec![
            PdhEngineSample {
                instance_name: "pid_1_luid_0_0_phys_0_eng_0_engtype_3D".into(),
                utilization_pct: 70.0,
            },
            PdhEngineSample {
                instance_name: "pid_2_luid_0_0_phys_0_eng_0_engtype_3D".into(),
                utilization_pct: 60.0,
            },
        ];
        assert_eq!(aggregate_pdh_engine_pct(&over), Some(100.0));
        assert_eq!(aggregate_pdh_engine_pct(&[]), None);
    }

    #[test]
    fn vram_aggregation_picks_max_luid_and_ignores_invalid() {
        assert_eq!(aggregate_pdh_vram_bytes(&[]), None);
        let samples = vec![
            PdhEngineSample {
                instance_name: "luid_0x00000000_0x00011854_phys_0".into(),
                utilization_pct: 268_312_576.0,
            },
            PdhEngineSample {
                instance_name: "luid_0x00000000_0x00013897_phys_0".into(),
                utilization_pct: 4_294_967_296.0,
            },
            PdhEngineSample {
                instance_name: "bad_nan".into(),
                utilization_pct: f64::NAN,
            },
            PdhEngineSample {
                instance_name: "bad_neg".into(),
                utilization_pct: -10.0,
            },
        ];
        assert_eq!(aggregate_pdh_vram_bytes(&samples), Some(4_294_967_296));
        assert_eq!(
            aggregate_pdh_vram_bytes(&[PdhEngineSample {
                instance_name: "only_nan".into(),
                utilization_pct: f64::NAN,
            }]),
            None
        );
    }

    #[test]
    fn process_deltas_handle_pid_reuse_pruning_and_top_sort() {
        let mut prev = HashMap::new();
        prev.insert((500, 1000), 10);
        prev.insert((999, 2000), 50); // Exited process; must be pruned.

        let raw = vec![
            // Same PID 500, DIFFERENT creation time -> treated as brand new process (0%).
            RawProcessSample {
                pid: 500,
                creation_time: 5555,
                name: "reused.exe".into(),
                kernel_time: 90,
                user_time: 10,
                working_set_bytes: 50_000_000,
                critical_or_protected: false,
            },
            // Legit existing process tracked by matching (pid, creation_time).
            RawProcessSample {
                pid: 600,
                creation_time: 1001,
                name: "worker.exe".into(),
                kernel_time: 100,
                user_time: 50,
                working_set_bytes: 20_000_000,
                critical_or_protected: false,
            },
        ];
        prev.insert((600, 1001), 100);

        let rows = update_process_deltas(&mut prev, &raw, 200, 777);
        assert!(!prev.contains_key(&(999, 2000)));
        assert!(!prev.contains_key(&(500, 1000)));
        assert!(prev.contains_key(&(500, 5555)));

        let by_cpu = select_top_processes(rows.clone(), ProcessSort::Cpu, 5);
        assert_eq!(by_cpu[0].name, "worker.exe");
        assert!((by_cpu[0].cpu_pct - 25.0).abs() < 0.01); // 50 / 200 * 100

        let by_ram = select_top_processes(rows, ProcessSort::Ram, 5);
        assert_eq!(by_ram[0].name, "reused.exe");
        assert_eq!(by_ram[0].cpu_pct, 0.0);
    }

    #[test]
    fn critical_blocklist_and_row_reorder_safe_confirmation() {
        assert!(!is_process_terminable(0, 999, "Idle", false));
        assert!(!is_process_terminable(4, 999, "System", false));
        assert!(!is_process_terminable(999, 999, "robi.exe", false));
        assert!(!is_process_terminable(123, 999, "EXPLORER.EXE", false));
        assert!(!is_process_terminable(124, 999, "Csrss.exe", false));
        assert!(!is_process_terminable(125, 999, "app.exe", true));
        assert!(is_process_terminable(126, 999, "notepad.exe", false));

        let t0 = Instant::now();
        let mut st = HardwareState {
            snapshot: Some(HardwareSnapshot {
                top_processes: vec![
                    ProcessRow {
                        pid: 100,
                        creation_time: 10,
                        name: "notepad.exe".into(),
                        cpu_pct: 5.0,
                        working_set_bytes: 100,
                        can_terminate: true,
                    },
                    ProcessRow {
                        pid: 200,
                        creation_time: 20,
                        name: "calc.exe".into(),
                        cpu_pct: 4.0,
                        working_set_bytes: 90,
                        can_terminate: true,
                    },
                ],
                ..Default::default()
            }),
            ..Default::default()
        };

        // First click arms confirmation for notepad (pid 100, creation 10).
        assert!(st.on_end_click(0, t0));
        assert!(st.is_confirming(&st.snapshot.as_ref().unwrap().top_processes[0], t0));

        // Simulate Top 5 re-sorting so calc.exe moves into row 0!
        st.snapshot.as_mut().unwrap().top_processes.swap(0, 1);
        assert!(!st.is_confirming(&st.snapshot.as_ref().unwrap().top_processes[0], t0));

        // Clicking row 0 now does NOT confirm calc.exe; it switches confirmation to calc.exe.
        assert!(st.on_end_click(0, t0 + Duration::from_secs(1)));
        assert_eq!(st.pending_terminate.as_ref().unwrap().pid, 200);

        // Expires cleanly after 3 seconds.
        assert!(!st.expire_pending(t0 + Duration::from_secs(3)));
        assert!(st.expire_pending(t0 + Duration::from_secs(4)));
        assert!(st.pending_terminate.is_none());
    }
}
