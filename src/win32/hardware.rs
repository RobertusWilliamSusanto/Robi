use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessTimes, GetSystemTimes, IsProcessCritical, OpenProcess,
    TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};

use super::guards::{OwnedHandle, PdhQueryGuard};
use super::wide_null;

const PDH_CSTATUS_VALID_DATA: u32 = 0;
const PDH_CSTATUS_NEW_DATA: u32 = 1;
const ERROR_SUCCESS_U32: u32 = 0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemTimesSample {
    pub idle: u64,
    pub kernel: u64,
    pub user: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RamInfo {
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub load_pct: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryInfo {
    pub percent: u8,
    pub on_ac: bool,
    pub energy_saver: bool,
}

#[derive(Clone, Debug)]
pub struct PdhEngineSample {
    pub instance_name: String,
    pub utilization_pct: f64,
}

#[derive(Clone, Debug)]
pub struct RawProcessSample {
    pub pid: u32,
    pub creation_time: u64,
    pub name: String,
    pub kernel_time: u64,
    pub user_time: u64,
    pub working_set_bytes: u64,
    pub critical_or_protected: bool,
}

pub fn current_pid() -> u32 {
    // SAFETY: GetCurrentProcessId has no preconditions.
    unsafe { GetCurrentProcessId() }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

pub fn read_system_times() -> Option<SystemTimesSample> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: Valid mutable stack out-parameters for GetSystemTimes.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    Some(SystemTimesSample {
        idle: filetime_to_u64(idle),
        kernel: filetime_to_u64(kernel),
        user: filetime_to_u64(user),
    })
}

pub fn read_ram_info() -> Option<RamInfo> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: dwLength initialized properly and status lives on the stack.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(RamInfo {
        used_bytes: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        total_bytes: status.ullTotalPhys,
        load_pct: status.dwMemoryLoad,
    })
}

pub fn read_power_state() -> (Option<BatteryInfo>, bool) {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: status is valid writable stack memory.
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return (None, false);
    }
    let energy_saver = status.SystemStatusFlag != 0;
    let battery = if (status.BatteryFlag & 128) != 0 || status.BatteryLifePercent == 255 {
        None
    } else {
        Some(BatteryInfo {
            percent: status.BatteryLifePercent.min(100),
            on_ac: status.ACLineStatus == 1,
            energy_saver,
        })
    };
    (battery, energy_saver)
}

pub fn read_battery_info() -> Option<BatteryInfo> {
    read_power_state().0
}

/// Passive OS-only PDH query for GPU, optional VRAM, and optional NPU utilization.
/// Never touches NVML, CUDA, or DXGI/D3D devices, so sleeping dGPUs stay in D3cold.
pub struct PdhSampleSet {
    pub gpu: Option<Vec<PdhEngineSample>>,
    pub npu: Option<Vec<PdhEngineSample>>,
    pub vram: Option<Vec<PdhEngineSample>>,
}

pub struct PdhHardwareQuery {
    query: PdhQueryGuard,
    gpu_counter: PDH_HCOUNTER,
    npu_counter: Option<PDH_HCOUNTER>,
    vram_counter: Option<PDH_HCOUNTER>,
}

impl PdhHardwareQuery {
    pub fn open() -> Option<Self> {
        let mut hquery = PDH_HQUERY::default();
        // SAFETY: Opens a real-time PDH query handle; wrapped immediately in PdhQueryGuard.
        if unsafe { PdhOpenQueryW(None, 0, &mut hquery) } != ERROR_SUCCESS_U32
            || hquery.is_invalid()
        {
            return None;
        }
        let query = PdhQueryGuard::new(hquery);

        let gpu_path = wide_null(r"\GPU Engine(*)\Utilization Percentage");
        let mut gpu_counter = PDH_HCOUNTER::default();
        // SAFETY: query handle is live and gpu_path is null-terminated UTF-16.
        let gpu_rc = unsafe {
            PdhAddEnglishCounterW(query.raw(), PCWSTR(gpu_path.as_ptr()), 0, &mut gpu_counter)
        };
        if gpu_rc != ERROR_SUCCESS_U32 {
            return None;
        }

        // Best-effort optional NPU counter: missing counter never breaks GPU query.
        let npu_path = wide_null(r"\NPU Engine(*)\Utilization Percentage");
        let mut npu_h = PDH_HCOUNTER::default();
        // SAFETY: Same live query handle; failure leaves npu_counter as None cleanly.
        let npu_rc =
            unsafe { PdhAddEnglishCounterW(query.raw(), PCWSTR(npu_path.as_ptr()), 0, &mut npu_h) };
        let npu_counter = (npu_rc == ERROR_SUCCESS_U32).then_some(npu_h);

        // Best-effort optional dedicated VRAM counter (bytes per adapter LUID, no dGPU wake).
        let vram_path = wide_null(r"\GPU Adapter Memory(*)\Dedicated Usage");
        let mut vram_h = PDH_HCOUNTER::default();
        // SAFETY: Same live query handle; failure leaves vram_counter as None cleanly.
        let vram_rc = unsafe {
            PdhAddEnglishCounterW(query.raw(), PCWSTR(vram_path.as_ptr()), 0, &mut vram_h)
        };
        let vram_counter = (vram_rc == ERROR_SUCCESS_U32).then_some(vram_h);

        // Non-blocking warm-up sample #1 (mandatory before reading formatted rates).
        // SAFETY: Collects baseline sample into our live query.
        let _ = unsafe { PdhCollectQueryData(query.raw()) };

        Some(Self {
            query,
            gpu_counter,
            npu_counter,
            vram_counter,
        })
    }

    pub fn collect(&mut self) -> PdhSampleSet {
        // SAFETY: query handle is exclusively owned by self on the hardware worker thread.
        if unsafe { PdhCollectQueryData(self.query.raw()) } != ERROR_SUCCESS_U32 {
            return PdhSampleSet {
                gpu: None,
                npu: None,
                vram: None,
            };
        }
        PdhSampleSet {
            gpu: read_counter_array(self.gpu_counter),
            npu: self.npu_counter.and_then(read_counter_array),
            vram: self.vram_counter.and_then(read_counter_array),
        }
    }

    pub fn collect_gaming(
        &mut self,
    ) -> (Option<Vec<PdhEngineSample>>, Option<Vec<PdhEngineSample>>) {
        // SAFETY: query handle is exclusively owned by self on the hardware worker thread.
        if unsafe { PdhCollectQueryData(self.query.raw()) } != ERROR_SUCCESS_U32 {
            return (None, None);
        }
        let gpu = read_counter_array(self.gpu_counter);
        let vram = self.vram_counter.and_then(read_counter_array);
        (gpu, vram)
    }
}

fn read_counter_array(counter: PDH_HCOUNTER) -> Option<Vec<PdhEngineSample>> {
    let mut buf_bytes = 0u32;
    let mut item_count = 0u32;
    // SAFETY: Passing None probes required byte size for PDH_FMT_COUNTERVALUE_ITEM_W array.
    let probe = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buf_bytes,
            &mut item_count,
            None,
        )
    };
    if probe != PDH_MORE_DATA || buf_bytes == 0 {
        return None;
    }

    // Retry up to 4 times handling dynamic PDH_MORE_DATA as processes spawn/exit.
    for _ in 0..4 {
        let words = (buf_bytes as usize).div_ceil(std::mem::size_of::<u64>());
        let mut backing = vec![0u64; words];
        let mut out_bytes = (backing.len() * std::mem::size_of::<u64>()) as u32;
        let mut out_count = 0u32;
        let ptr = backing.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;

        // SAFETY: backing is 8-byte aligned with exact byte capacity passed in out_bytes.
        let rc = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut out_bytes,
                &mut out_count,
                Some(ptr),
            )
        };
        if rc == PDH_MORE_DATA {
            buf_bytes = out_bytes.max(buf_bytes.saturating_mul(2));
            continue;
        }
        if rc != ERROR_SUCCESS_U32 {
            return None;
        }

        // SAFETY: PdhGetFormattedCounterArrayW succeeded and wrote out_count items into backing.
        let items = unsafe { std::slice::from_raw_parts(ptr, out_count as usize) };
        let mut samples = Vec::with_capacity(items.len());
        for item in items {
            let status = item.FmtValue.CStatus;
            if status != PDH_CSTATUS_VALID_DATA && status != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            if item.szName.is_null() {
                continue;
            }
            // SAFETY: szName points into backing and is null-terminated by PDH.
            let Ok(name) = (unsafe { item.szName.to_string() }) else {
                continue;
            };
            // SAFETY: PDH_FMT_DOUBLE guarantees Anonymous.doubleValue is the active field.
            let val = unsafe { item.FmtValue.Anonymous.doubleValue };
            if val.is_finite() && val >= 0.0 {
                samples.push(PdhEngineSample {
                    instance_name: name,
                    utilization_pct: val,
                });
            }
        }
        return Some(samples);
    }

    None
}

pub fn enumerate_processes(own_pid: u32) -> Vec<RawProcessSample> {
    // SAFETY: Creates a process snapshot wrapped immediately in OwnedHandle.
    let Ok(snap_raw) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let snap = OwnedHandle::new(snap_raw);
    if snap.is_invalid() {
        return Vec::new();
    }

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: dwSize is set and snap.raw() is a live ToolHelp snapshot.
    if unsafe { Process32FirstW(snap.raw(), &mut entry) }.is_err() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(128);
    loop {
        let pid = entry.th32ProcessID;
        if pid != 0 && pid != 4 {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);

            // SAFETY: OpenProcess uses least-privilege PROCESS_QUERY_LIMITED_INFORMATION.
            let sample = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            {
                Ok(hraw) => {
                    let h = OwnedHandle::new(hraw);
                    let mut creation = FILETIME::default();
                    let mut exit = FILETIME::default();
                    let mut kernel = FILETIME::default();
                    let mut user = FILETIME::default();
                    // SAFETY: Output FILETIMEs are valid stack locals; h is a valid process handle.
                    let times_ok = unsafe {
                        GetProcessTimes(h.raw(), &mut creation, &mut exit, &mut kernel, &mut user)
                    }
                    .is_ok();

                    let mut mem = PROCESS_MEMORY_COUNTERS {
                        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                        ..Default::default()
                    };
                    // SAFETY: mem.cb initialized properly; h is valid.
                    let ws_bytes = if unsafe { K32GetProcessMemoryInfo(h.raw(), &mut mem, mem.cb) }
                        .as_bool()
                    {
                        mem.WorkingSetSize as u64
                    } else {
                        0
                    };

                    let mut critical = BOOL(0);
                    // SAFETY: Queries OS critical-process flag safely via stack BOOL.
                    let crit_ok = unsafe { IsProcessCritical(h.raw(), &mut critical) }.is_ok();
                    let critical_or_protected = pid == own_pid || !crit_ok || critical.as_bool();

                    if times_ok {
                        Some(RawProcessSample {
                            pid,
                            creation_time: filetime_to_u64(creation),
                            name,
                            kernel_time: filetime_to_u64(kernel),
                            user_time: filetime_to_u64(user),
                            working_set_bytes: ws_bytes,
                            critical_or_protected,
                        })
                    } else {
                        None
                    }
                }
                Err(_) => {
                    // Protected/PPL or access-denied process: skip silently without aborting snapshot.
                    None
                }
            };

            if let Some(s) = sample {
                out.push(s);
            }
        }

        // SAFETY: Advances iteration within the same valid ToolHelp snapshot.
        if unsafe { Process32NextW(snap.raw(), &mut entry) }.is_err() {
            break;
        }
    }

    out
}

/// Re-validates all critical-process guardrails immediately before calling TerminateProcess.
pub fn terminate_process_checked(
    pid: u32,
    expected_creation_time: u64,
    image_name: &str,
    is_blocked_name: fn(&str) -> bool,
) -> Result<(), String> {
    if pid == 0 || pid == 4 || pid == current_pid() || is_blocked_name(image_name) {
        return Err("Critical OS process.".to_string());
    }

    // Re-open with query rights to verify PID was not reused and IsProcessCritical is false.
    // SAFETY: Least-privilege query handle wrapped in OwnedHandle.
    let qhandle_raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map_err(|e| map_process_error(e.code().0 as u32))?;
    let qhandle = OwnedHandle::new(qhandle_raw);

    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: Queries process creation time for PID-reuse verification.
    if unsafe {
        GetProcessTimes(
            qhandle.raw(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    }
    .is_err()
        || filetime_to_u64(creation) != expected_creation_time
    {
        return Err("Process already exited.".to_string());
    }

    let mut critical = BOOL(0);
    // SAFETY: Re-checks critical status immediately prior to termination.
    if unsafe { IsProcessCritical(qhandle.raw(), &mut critical) }.is_err() || critical.as_bool() {
        return Err("Critical OS process.".to_string());
    }

    // SAFETY: Opens target for termination after every guardrail passed; wrapped in OwnedHandle.
    let thandle_raw = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }
        .map_err(|e| map_process_error(e.code().0 as u32))?;
    let thandle = OwnedHandle::new(thandle_raw);

    // SAFETY: Terminates verified non-critical user process with exit code 1.
    unsafe { TerminateProcess(thandle.raw(), 1) }.map_err(|e| map_process_error(e.code().0 as u32))
}

fn map_process_error(hr_or_code: u32) -> String {
    let win32 = hr_or_code & 0xFFFF;
    if win32 == ERROR_ACCESS_DENIED.0 {
        "Access denied (elevated).".to_string()
    } else if win32 == ERROR_INVALID_PARAMETER.0 {
        "Process already exited.".to_string()
    } else {
        "Unable to end process.".to_string()
    }
}
