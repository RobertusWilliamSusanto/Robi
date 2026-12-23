use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;

use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Win32::Devices::Bluetooth::{
    BluetoothFindFirstDevice, BluetoothFindNextDevice, BLUETOOTH_DEVICE_INFO,
    BLUETOOTH_DEVICE_SEARCH_PARAMS,
};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WiFi::{
    wlan_interface_state_connected, wlan_intf_opcode_current_connection, WlanEnumInterfaces,
    WlanOpenHandle, WlanQueryInterface, WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO,
    WLAN_INTERFACE_INFO_LIST,
};

use super::guards::{BtFindGuard, ComGuard, WlanHandleGuard, WlanMemoryGuard};

const DOT11_SSID_MAX_LEN: usize = 32;
const ERROR_SUCCESS_U32: u32 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioKindTarget {
    WiFi,
    Bluetooth,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RadioStatus {
    pub available: bool,
    pub on: bool,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RadiosSnapshot {
    pub wifi: RadioStatus,
    pub bluetooth: RadioStatus,
    pub status_note: Option<String>,
}

pub fn clamp_ssid_len(raw_len: u32) -> usize {
    (raw_len as usize).min(DOT11_SSID_MAX_LEN)
}

/// Queries Wi-Fi and Bluetooth radio states plus best-effort details on an MTA worker thread.
pub fn query_radios_mta() -> RadiosSnapshot {
    // ComGuard is declared FIRST so all WinRT objects drop strictly BEFORE CoUninitialize.
    let Ok(_com) = ComGuard::init_mta() else {
        return RadiosSnapshot {
            status_note: Some("Radio query unavailable.".to_string()),
            ..Default::default()
        };
    };
    query_radios_inner()
}

/// Requests access and toggles the target radio on an MTA worker thread, returning fresh state.
pub fn toggle_radio_mta(target: RadioKindTarget, desired_on: bool) -> RadiosSnapshot {
    // ComGuard is declared FIRST so all WinRT objects drop strictly BEFORE CoUninitialize.
    let Ok(_com) = ComGuard::init_mta() else {
        return RadiosSnapshot {
            status_note: Some("Radio control unavailable.".to_string()),
            ..Default::default()
        };
    };

    let toggle_res = (|| -> Result<(), String> {
        let access = Radio::RequestAccessAsync()
            .map_err(|_| "Radio access unavailable.".to_string())?
            .join()
            .map_err(|_| "Radio access check failed.".to_string())?;
        if access != RadioAccessStatus::Allowed {
            return Err(match access {
                RadioAccessStatus::DeniedByUser => "Radio permission denied.".to_string(),
                RadioAccessStatus::DeniedBySystem => "Radio disabled by system policy.".to_string(),
                _ => "Radio access unavailable.".to_string(),
            });
        }

        let radios = Radio::GetRadiosAsync()
            .map_err(|_| "Could not list radios.".to_string())?
            .join()
            .map_err(|_| "Could not list radios.".to_string())?;
        let wanted = match target {
            RadioKindTarget::WiFi => RadioKind::WiFi,
            RadioKindTarget::Bluetooth => RadioKind::Bluetooth,
        };
        let desired_state = if desired_on {
            RadioState::On
        } else {
            RadioState::Off
        };

        let count = radios.Size().unwrap_or(0);
        let mut found = false;
        for i in 0..count {
            let Ok(radio) = radios.GetAt(i) else {
                continue;
            };
            if radio.Kind().ok() != Some(wanted) {
                continue;
            }
            found = true;
            let status = radio
                .SetStateAsync(desired_state)
                .map_err(|_| "Radio toggle failed.".to_string())?
                .join()
                .map_err(|_| "Radio toggle failed.".to_string())?;
            if status != RadioAccessStatus::Allowed {
                return Err(match status {
                    RadioAccessStatus::DeniedByUser => "Radio toggle denied.".to_string(),
                    RadioAccessStatus::DeniedBySystem => {
                        "Radio controlled by hardware or policy.".to_string()
                    }
                    _ => "Radio toggle unavailable.".to_string(),
                });
            }
            break;
        }
        if !found {
            return Err(match target {
                RadioKindTarget::WiFi => "No Wi-Fi adapter found.".to_string(),
                RadioKindTarget::Bluetooth => "No Bluetooth adapter found.".to_string(),
            });
        }
        Ok(())
    })();

    let mut snap = query_radios_inner();
    if let Err(msg) = toggle_res {
        snap.status_note = Some(msg);
    }
    snap
}

fn query_radios_inner() -> RadiosSnapshot {
    let mut snap = RadiosSnapshot::default();
    let radios = match Radio::GetRadiosAsync().and_then(|op| op.join()) {
        Ok(list) => list,
        Err(_) => {
            snap.status_note = Some("Radio state unavailable.".to_string());
            return snap;
        }
    };

    let count = radios.Size().unwrap_or(0);
    for i in 0..count {
        let Ok(radio) = radios.GetAt(i) else {
            continue;
        };
        let Ok(kind) = radio.Kind() else {
            continue;
        };
        let is_on = radio.State().ok() == Some(RadioState::On);
        match kind {
            RadioKind::WiFi => {
                snap.wifi.available = true;
                snap.wifi.on = is_on;
            }
            RadioKind::Bluetooth => {
                snap.bluetooth.available = true;
                snap.bluetooth.on = is_on;
            }
            _ => {}
        }
    }

    if snap.wifi.available && snap.wifi.on {
        snap.wifi.detail = query_connected_ssid();
    }
    if snap.bluetooth.available && snap.bluetooth.on {
        snap.bluetooth.detail = query_connected_bt_name();
    }
    snap
}

/// Best-effort connected SSID lookup. Silently returns `None` on ERROR_ACCESS_DENIED
/// (Windows 11 24H2+ when Location Services are off).
fn query_connected_ssid() -> Option<String> {
    let mut negotiated = 0u32;
    let mut client = HANDLE::default();
    // SAFETY: Stack locals are valid out-params for WlanOpenHandle; wrapped immediately below.
    if unsafe { WlanOpenHandle(2, None, &mut negotiated, &mut client) } != ERROR_SUCCESS_U32
        || client.is_invalid()
    {
        return None;
    }
    // WlanHandleGuard declared FIRST so all WlanMemoryGuards drop strictly BEFORE WlanCloseHandle.
    let handle_guard = WlanHandleGuard::new(client);

    let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = ptr::null_mut();
    // SAFETY: handle_guard is live; returned buffer is wrapped immediately in WlanMemoryGuard.
    if unsafe { WlanEnumInterfaces(handle_guard.raw(), None, &mut list_ptr) } != ERROR_SUCCESS_U32
        || list_ptr.is_null()
    {
        return None;
    }
    let list_guard = WlanMemoryGuard::new(list_ptr.cast::<c_void>());

    // SAFETY: list_ptr is non-null and owned by list_guard for this scope.
    let count = unsafe { (*list_ptr).dwNumberOfItems } as usize;
    if count == 0 {
        return None;
    }
    // SAFETY: WLAN_INTERFACE_INFO_LIST has a trailing flexible array of dwNumberOfItems elements.
    let ifaces = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*list_ptr).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>(),
            count,
        )
    };

    for iface in ifaces {
        if iface.isState != wlan_interface_state_connected {
            continue;
        }
        let mut data_size = 0u32;
        let mut data_ptr: *mut c_void = ptr::null_mut();
        // SAFETY: Queries current connection attributes on a connected WLAN interface.
        let rc = unsafe {
            WlanQueryInterface(
                handle_guard.raw(),
                &iface.InterfaceGuid,
                wlan_intf_opcode_current_connection,
                None,
                &mut data_size,
                &mut data_ptr,
                None,
            )
        };
        let _data_guard = WlanMemoryGuard::new(data_ptr);
        if rc != ERROR_SUCCESS_U32
            || data_ptr.is_null()
            || (data_size as usize) < size_of::<WLAN_CONNECTION_ATTRIBUTES>()
        {
            continue;
        }
        // SAFETY: Verified non-null and at least WLAN_CONNECTION_ATTRIBUTES bytes before reading.
        let attrs = unsafe { &*data_ptr.cast::<WLAN_CONNECTION_ATTRIBUTES>() };
        let ssid = &attrs.wlanAssociationAttributes.dot11Ssid;
        let len = clamp_ssid_len(ssid.uSSIDLength);
        if len == 0 {
            continue;
        }
        let name = String::from_utf8_lossy(&ssid.ucSSID[..len])
            .trim()
            .to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }

    let _ = list_guard;
    None
}

/// Best-effort connected Bluetooth device name lookup with zero radio inquiry.
fn query_connected_bt_name() -> Option<String> {
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: false.into(),
        fReturnRemembered: false.into(),
        fReturnUnknown: false.into(),
        fReturnConnected: true.into(),
        fIssueInquiry: false.into(),
        cTimeoutMultiplier: 0,
        hRadio: HANDLE::default(),
    };
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };

    // SAFETY: Both structs have dwSize initialized and live on the stack; fIssueInquiry is FALSE.
    let first = unsafe { BluetoothFindFirstDevice(&params, &mut info) }.ok()?;
    if first.is_invalid() {
        return None;
    }
    let find_guard = BtFindGuard::new(first);

    loop {
        if info.fConnected.as_bool() {
            let end = info
                .szName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szName.len());
            let name = String::from_utf16_lossy(&info.szName[..end])
                .trim()
                .to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
        info.dwSize = size_of::<BLUETOOTH_DEVICE_INFO>() as u32;
        // SAFETY: find_guard owns a valid handle and info lives on the stack.
        if unsafe { BluetoothFindNextDevice(find_guard.raw(), &mut info) }.is_err() {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_ssid_len_caps_at_32() {
        assert_eq!(clamp_ssid_len(0), 0);
        assert_eq!(clamp_ssid_len(12), 12);
        assert_eq!(clamp_ssid_len(32), 32);
        assert_eq!(clamp_ssid_len(999), 32);
    }
}
