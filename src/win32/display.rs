use std::ffi::c_void;
use std::time::Duration;

use windows::core::{BSTR, HRESULT};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, GetMonitorBrightness,
    GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR, QueryDisplayConfig,
    SetMonitorBrightness, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY, PHYSICAL_MONITOR, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{LPARAM, RECT, RPC_E_TOO_LATE};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeSecurity, CoSetProxyBlanket, CLSCTX_INPROC_SERVER, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_I4, VT_UI1};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE,
};

use super::guards::{ComGuard, OwnedVariant, PhysicalMonitorsGuard};
use super::RobiError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrightnessBackend {
    Wmi,
    DdcCi,
    Unsupported,
}

impl BrightnessBackend {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Wmi => "WMI",
            Self::DdcCi => "DDC",
            Self::Unsupported => "N/A",
        }
    }
}

/// Safe `Send` wrapper for `!Send` `HMONITOR` across thread boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorId(pub isize);

impl MonitorId {
    fn as_hmonitor(self) -> HMONITOR {
        HMONITOR(self.0 as *mut c_void)
    }
}

#[derive(Clone, Debug)]
pub struct DisplayMonitorInfo {
    pub id: MonitorId,
    pub friendly_name: String,
    pub backend: BrightnessBackend,
    pub is_primary: bool,
}

pub fn classify_output_technology(
    tech: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY,
) -> BrightnessBackend {
    if tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
        || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
        || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
    {
        BrightnessBackend::Wmi
    } else if tech.0 == -1 {
        BrightnessBackend::Unsupported
    } else {
        BrightnessBackend::DdcCi
    }
}

/// Safely normalizes DDC/CI raw brightness into `0..=100`, guarding `max <= min`.
pub fn normalize_ddc_brightness(min: u32, cur: u32, max: u32) -> u8 {
    if max <= min {
        return if cur > 0 { 100 } else { 0 };
    }
    let clamped = cur.clamp(min, max);
    (((clamped - min) as f64 / (max - min) as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}

pub fn denormalize_ddc_brightness(min: u32, max: u32, pct: u8) -> u32 {
    if max <= min {
        return min;
    }
    let ratio = pct.min(100) as f64 / 100.0;
    (min as f64 + (max - min) as f64 * ratio).round() as u32
}

struct EnumEntry {
    id: MonitorId,
    gdi_name: String,
    is_primary: bool,
}

unsafe extern "system" fn enum_monitor_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> windows::core::BOOL {
    // SAFETY: lparam points to a live Vec<EnumEntry> owned by enumerate_monitors on this stack.
    let list = &mut *(lparam.0 as *mut Vec<EnumEntry>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmon, &mut info.monitorInfo).as_bool() {
        let end = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let gdi_name = String::from_utf16_lossy(&info.szDevice[..end]);
        let is_primary = (info.monitorInfo.dwFlags & 1) != 0; // MONITORINFOF_PRIMARY
        list.push(EnumEntry {
            id: MonitorId(hmon.0 as isize),
            gdi_name,
            is_primary,
        });
    }
    true.into()
}

pub fn enumerate_monitors() -> Vec<DisplayMonitorInfo> {
    let mut raw: Vec<EnumEntry> = Vec::new();
    // SAFETY: Passing stack pointer to Vec<EnumEntry> for synchronous EnumDisplayMonitors walk.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM(&mut raw as *mut Vec<EnumEntry> as isize),
        )
    };

    let paths = query_active_display_paths();
    let mut out = Vec::with_capacity(raw.len());

    for entry in raw {
        let mut backend = BrightnessBackend::DdcCi;
        let mut friendly_name = entry.gdi_name.clone();

        for p in &paths {
            if let Some(src_name) = get_source_gdi_name(p) {
                if src_name.eq_ignore_ascii_case(&entry.gdi_name) {
                    backend = classify_output_technology(p.targetInfo.outputTechnology);
                    if let Some(tgt_name) = get_target_friendly_name(p) {
                        if !tgt_name.is_empty() {
                            friendly_name = tgt_name;
                        }
                    } else if backend == BrightnessBackend::Wmi {
                        friendly_name = "Internal Display".to_string();
                    }
                    break;
                }
            }
        }

        if backend == BrightnessBackend::Wmi && friendly_name == entry.gdi_name {
            friendly_name = "Internal Display".to_string();
        }

        out.push(DisplayMonitorInfo {
            id: entry.id,
            friendly_name,
            backend,
            is_primary: entry.is_primary,
        });
    }

    // Put primary monitor first for predictable default selection.
    out.sort_by_key(|m| !m.is_primary);
    out
}

fn query_active_display_paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    let mut path_count = 0u32;
    let mut mode_count = 0u32;
    // SAFETY: Queries required buffer counts into valid stack locals.
    if unsafe {
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
    }
    .0 != 0
        || path_count == 0
    {
        return Vec::new();
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
    // SAFETY: Buffers match queried counts and remain alive across QueryDisplayConfig.
    let rc = unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
    };
    if rc.0 != 0 {
        return Vec::new();
    }
    paths.truncate(path_count as usize);
    paths
}

fn get_source_gdi_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut req = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        },
        viewGdiDeviceName: [0; 32],
    };
    // SAFETY: Header type, size, adapterId, and id match DISPLAYCONFIG_SOURCE_DEVICE_NAME.
    if unsafe { DisplayConfigGetDeviceInfo(&mut req.header) } != 0 {
        return None;
    }
    Some(utf16_z_to_string(&req.viewGdiDeviceName))
}

fn get_target_friendly_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut req = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    // SAFETY: Header type, size, adapterId, and id match DISPLAYCONFIG_TARGET_DEVICE_NAME.
    if unsafe { DisplayConfigGetDeviceInfo(&mut req.header) } != 0 {
        return None;
    }
    let name = utf16_z_to_string(&req.monitorFriendlyDeviceName);
    (!name.trim().is_empty()).then(|| name.trim().to_string())
}

fn utf16_z_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub struct WmiBrightnessSession {
    _com: ComGuard,
    services: IWbemServices,
}

impl WmiBrightnessSession {
    pub fn connect() -> Result<Self, RobiError> {
        let com = ComGuard::init_mta()?;

        // SAFETY: Sets process-wide COM security; RPC_E_TOO_LATE is expected if already initialized.
        let sec_res = unsafe {
            CoInitializeSecurity(
                None,
                -1,
                None,
                None,
                RPC_C_AUTHN_LEVEL_DEFAULT,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
                None,
            )
        };
        if let Err(e) = sec_res {
            if e.code() != HRESULT(RPC_E_TOO_LATE.0) {
                return Err(RobiError::from_hr("CoInitializeSecurity", e));
            }
        }

        // SAFETY: Creates WbemLocator inside our initialized MTA apartment.
        let locator: IWbemLocator =
            unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| RobiError::from_hr("CoCreateInstance(WbemLocator)", e))?;

        let ns = BSTR::from("ROOT\\WMI");
        // SAFETY: Connects to local ROOT\WMI namespace with default current-user credentials.
        let services = unsafe {
            locator.ConnectServer(
                &ns,
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )
        }
        .map_err(|e| RobiError::from_hr("IWbemLocator::ConnectServer(ROOT\\WMI)", e))?;

        // SAFETY: Sets impersonation blanket on IWbemServices proxy per WMI requirements.
        unsafe {
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
        }
        .map_err(|e| RobiError::from_hr("CoSetProxyBlanket", e))?;

        Ok(Self {
            _com: com,
            services,
        })
    }

    pub fn read_percent(&self) -> Result<u8, RobiError> {
        let lang = BSTR::from("WQL");
        let query =
            BSTR::from("SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active = TRUE");
        // SAFETY: Executes forward-only WQL query against connected ROOT\WMI services.
        let enumerator = unsafe {
            self.services.ExecQuery(
                &lang,
                &query,
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        }
        .map_err(|e| RobiError::from_hr("WMI ExecQuery(WmiMonitorBrightness)", e))?;

        let mut objs: [Option<IWbemClassObject>; 1] = [None];
        let mut returned = 0u32;
        // SAFETY: objs holds 1 slot matching count=1.
        unsafe { enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned) }
            .ok()
            .map_err(|e| RobiError::from_hr("WMI Next(WmiMonitorBrightness)", e))?;

        let Some(obj) = objs[0].take() else {
            return Err(RobiError::Init("No active internal WMI monitor found"));
        };

        let mut val = VARIANT::default();
        let prop = BSTR::from("CurrentBrightness");
        // SAFETY: Reads CurrentBrightness property into stack VARIANT cleaned by OwnedVariant.
        unsafe { obj.Get(&prop, 0, &mut val, None, None) }
            .map_err(|e| RobiError::from_hr("WMI Get(CurrentBrightness)", e))?;
        let val = OwnedVariant(val);

        // SAFETY: Accessing VARIANT union fields matched strictly against vt discriminant.
        let pct = unsafe {
            let vt = val.0.Anonymous.Anonymous.vt;
            if vt == VT_UI1 {
                val.0.Anonymous.Anonymous.Anonymous.bVal
            } else if vt == VT_I4 {
                val.0.Anonymous.Anonymous.Anonymous.lVal.clamp(0, 100) as u8
            } else {
                return Err(RobiError::Init("Unexpected WMI CurrentBrightness type"));
            }
        };
        Ok(pct.min(100))
    }

    pub fn write_percent(&self, pct: u8) -> Result<(), RobiError> {
        let lang = BSTR::from("WQL");
        let query =
            BSTR::from("SELECT __RELPATH FROM WmiMonitorBrightnessMethods WHERE Active = TRUE");
        // SAFETY: Retrieves active instance __RELPATH for ExecMethod.
        let enumerator = unsafe {
            self.services.ExecQuery(
                &lang,
                &query,
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        }
        .map_err(|e| RobiError::from_hr("WMI ExecQuery(WmiMonitorBrightnessMethods)", e))?;

        let mut objs: [Option<IWbemClassObject>; 1] = [None];
        let mut returned = 0u32;
        // SAFETY: objs holds 1 slot matching count=1.
        unsafe { enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned) }
            .ok()
            .map_err(|e| RobiError::from_hr("WMI Next(WmiMonitorBrightnessMethods)", e))?;

        let Some(inst) = objs[0].take() else {
            return Err(RobiError::Init(
                "No active WmiMonitorBrightnessMethods instance",
            ));
        };

        let mut path_var = VARIANT::default();
        let rel_prop = BSTR::from("__RELPATH");
        // SAFETY: Reads instance __RELPATH BSTR cleaned by OwnedVariant.
        unsafe { inst.Get(&rel_prop, 0, &mut path_var, None, None) }
            .map_err(|e| RobiError::from_hr("WMI Get(__RELPATH)", e))?;
        let path_var = OwnedVariant(path_var);

        // SAFETY: Checks VT_BSTR before cloning BSTR value from VARIANT.
        let relpath: BSTR = unsafe {
            if path_var.0.Anonymous.Anonymous.vt != VT_BSTR {
                return Err(RobiError::Init("WMI __RELPATH is not a BSTR"));
            }
            (*path_var.0.Anonymous.Anonymous.Anonymous.bstrVal).clone()
        };

        let class_name = BSTR::from("WmiMonitorBrightnessMethods");
        let method_name = BSTR::from("WmiSetBrightness");
        let mut class_obj = None;
        // SAFETY: Fetches class definition to spawn WmiSetBrightness in-params instance.
        unsafe {
            self.services.GetObject(
                &class_name,
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut class_obj),
                None,
            )
        }
        .map_err(|e| RobiError::from_hr("WMI GetObject(WmiMonitorBrightnessMethods)", e))?;

        let Some(cls) = class_obj else {
            return Err(RobiError::Init("WmiMonitorBrightnessMethods class missing"));
        };

        let mut in_sig = None;
        // SAFETY: Queries input parameter signature object for WmiSetBrightness.
        unsafe { cls.GetMethod(&method_name, 0, &mut in_sig, std::ptr::null_mut()) }
            .map_err(|e| RobiError::from_hr("WMI GetMethod(WmiSetBrightness)", e))?;
        let Some(sig) = in_sig else {
            return Err(RobiError::Init(
                "WmiSetBrightness parameter signature missing",
            ));
        };

        // SAFETY: Spawns mutable in-params object owned by COM smart pointer.
        let in_params = unsafe { sig.SpawnInstance(0) }
            .map_err(|e| RobiError::from_hr("WMI SpawnInstance", e))?;

        let timeout_var = OwnedVariant(variant_i4(1));
        let bright_var = OwnedVariant(variant_ui1(pct.min(100)));
        let timeout_name = BSTR::from("Timeout");
        let bright_name = BSTR::from("Brightness");

        // SAFETY: Passes explicit VT_I4 Timeout=1 and VT_UI1 Brightness=pct.
        unsafe {
            in_params
                .Put(&timeout_name, 0, &timeout_var.0, 0)
                .map_err(|e| RobiError::from_hr("WMI Put(Timeout)", e))?;
            in_params
                .Put(&bright_name, 0, &bright_var.0, 0)
                .map_err(|e| RobiError::from_hr("WMI Put(Brightness)", e))?;
            // Invokes method strictly on the instance __RELPATH (not the class name).
            self.services
                .ExecMethod(
                    &relpath,
                    &method_name,
                    WBEM_GENERIC_FLAG_TYPE(0),
                    None,
                    &in_params,
                    None,
                    None,
                )
                .map_err(|e| RobiError::from_hr("WMI ExecMethod(WmiSetBrightness)", e))?;
        }
        Ok(())
    }
}

fn variant_i4(v: i32) -> VARIANT {
    let mut var = VARIANT::default();
    // SAFETY: Initializing primitive VT_I4 VARIANT without heap allocation.
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = v;
    }
    var
}

fn variant_ui1(v: u8) -> VARIANT {
    let mut var = VARIANT::default();
    // SAFETY: Initializing primitive VT_UI1 VARIANT without heap allocation.
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_UI1;
        inner.Anonymous.bVal = v;
    }
    var
}

fn open_physical_monitors(id: MonitorId) -> Result<PhysicalMonitorsGuard, RobiError> {
    let hmon = id.as_hmonitor();
    let mut count = 0u32;
    // SAFETY: Queries physical monitor count for valid HMONITOR.
    unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) }
        .map_err(|e| RobiError::from_hr("GetNumberOfPhysicalMonitorsFromHMONITOR", e))?;
    if count == 0 {
        return Err(RobiError::Init("No physical monitor handle exposed"));
    }
    let mut list = vec![PHYSICAL_MONITOR::default(); count as usize];
    // SAFETY: list capacity matches returned count; wrapped immediately in PhysicalMonitorsGuard.
    unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, &mut list) }
        .map_err(|e| RobiError::from_hr("GetPhysicalMonitorsFromHMONITOR", e))?;
    Ok(PhysicalMonitorsGuard(list))
}

pub fn ddc_read_percent(id: MonitorId) -> Result<u8, RobiError> {
    let guard = open_physical_monitors(id)?;
    let handle = guard.0[0].hPhysicalMonitor;
    let mut min = 0u32;
    let mut cur = 0u32;
    let mut max = 0u32;
    // SAFETY: handle is owned by guard and output pointers are valid stack locals.
    let ok = unsafe { GetMonitorBrightness(handle, &mut min, &mut cur, &mut max) } != 0;
    if !ok {
        return Err(RobiError::Init("Enable DDC/CI in monitor OSD."));
    }
    Ok(normalize_ddc_brightness(min, cur, max))
}

pub fn ddc_write_percent(id: MonitorId, pct: u8) -> Result<(), RobiError> {
    let guard = open_physical_monitors(id)?;
    let handle = guard.0[0].hPhysicalMonitor;
    let mut min = 0u32;
    let mut cur = 0u32;
    let mut max = 0u32;
    // SAFETY: Queries valid [min, max] range before writing DDC/CI brightness.
    let got = unsafe { GetMonitorBrightness(handle, &mut min, &mut cur, &mut max) } != 0;
    if !got {
        return Err(RobiError::Init("Enable DDC/CI in monitor OSD."));
    }
    let raw = denormalize_ddc_brightness(min, max, pct);
    // SAFETY: Attempts SetMonitorBrightness with 1 retry after 100ms for flaky DDC buses.
    if unsafe { SetMonitorBrightness(handle, raw) } != 0 {
        return Ok(());
    }
    std::thread::sleep(Duration::from_millis(100));
    // SAFETY: Retry on the same live physical monitor handle inside guard.
    if unsafe { SetMonitorBrightness(handle, raw) } != 0 {
        Ok(())
    } else {
        Err(RobiError::Init("Enable DDC/CI in monitor OSD."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI,
    };

    #[test]
    fn routes_display_backends_correctly() {
        assert_eq!(
            classify_output_technology(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL),
            BrightnessBackend::Wmi
        );
        assert_eq!(
            classify_output_technology(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED),
            BrightnessBackend::Wmi
        );
        assert_eq!(
            classify_output_technology(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS),
            BrightnessBackend::Wmi
        );
        assert_eq!(
            classify_output_technology(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI),
            BrightnessBackend::DdcCi
        );
        assert_eq!(
            classify_output_technology(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL),
            BrightnessBackend::DdcCi
        );
    }

    #[test]
    fn ddc_normalization_guards_zero_range() {
        assert_eq!(normalize_ddc_brightness(0, 50, 100), 50);
        assert_eq!(normalize_ddc_brightness(10, 55, 100), 50);
        // Zero-range guard (max == min): never divides by zero.
        assert_eq!(normalize_ddc_brightness(50, 50, 50), 100);
        assert_eq!(normalize_ddc_brightness(0, 0, 0), 0);
        assert_eq!(denormalize_ddc_brightness(50, 50, 80), 50);
        assert_eq!(denormalize_ddc_brightness(0, 100, 75), 75);
    }
}
