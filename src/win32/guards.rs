use std::ffi::c_void;
use std::sync::atomic::{compiler_fence, Ordering};

use windows::Win32::Devices::Bluetooth::{BluetoothFindDeviceClose, HBLUETOOTH_DEVICE_FIND};
use windows::Win32::Devices::Display::{DestroyPhysicalMonitors, PHYSICAL_MONITOR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, HANDLE, HGLOBAL, HLOCAL, HWND, S_FALSE, S_OK,
};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP, HBRUSH, HFONT};
use windows::Win32::NetworkManagement::WiFi::{WlanCloseHandle, WlanFreeMemory};
use windows::Win32::Networking::WinHttp::WinHttpCloseHandle;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, RemoveClipboardFormatListener,
};
use windows::Win32::System::Memory::GlobalUnlock;
use windows::Win32::System::Performance::{PdhCloseQuery, PDH_HQUERY};
use windows::Win32::System::Registry::{RegCloseKey, HKEY};
use windows::Win32::System::Variant::{VariantClear, VARIANT};
use windows::Win32::UI::Accessibility::{UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DestroyMenu, DestroyWindow, HICON, HMENU,
};

use super::RobiError;

pub struct OwnedHandle(HANDLE);

impl OwnedHandle {
    pub fn new(handle: HANDLE) -> Self {
        Self(handle)
    }

    pub fn raw(&self) -> HANDLE {
        self.0
    }

    pub fn is_invalid(&self) -> bool {
        self.0.is_invalid()
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: OwnedHandle exclusively owns this valid kernel handle.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

pub struct OwnedHwnd(HWND);

impl OwnedHwnd {
    pub fn new(hwnd: HWND) -> Self {
        Self(hwnd)
    }

    pub fn raw(&self) -> HWND {
        self.0
    }

    /// Disarms DestroyWindow after WM_DESTROY or explicit transfer.
    pub fn disarm(&mut self) {
        self.0 = HWND::default();
    }
}

impl Drop for OwnedHwnd {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: OwnedHwnd owns this window on the UI thread unless disarmed.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }
}

pub struct OwnedHicon(HICON);

impl OwnedHicon {
    pub fn new(icon: HICON) -> Self {
        Self(icon)
    }

    pub fn raw(&self) -> HICON {
        self.0
    }
}

impl Drop for OwnedHicon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: OwnedHicon exclusively owns this non-shared HICON created in this process.
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }
}

pub struct OwnedHmenu(HMENU);

impl OwnedHmenu {
    pub fn new(menu: HMENU) -> Self {
        Self(menu)
    }

    pub fn raw(&self) -> HMENU {
        self.0
    }

    /// Disarms DestroyMenu after transferring ownership to a parent menu via MF_POPUP.
    pub fn disarm(&mut self) {
        self.0 = HMENU::default();
    }
}

impl Drop for OwnedHmenu {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: OwnedHmenu exclusively owns this unattached popup HMENU.
            let _ = unsafe { DestroyMenu(self.0) };
        }
    }
}

pub struct OwnedHbitmap(HBITMAP);

impl OwnedHbitmap {
    pub fn new(bmp: HBITMAP) -> Self {
        Self(bmp)
    }

    pub fn raw(&self) -> HBITMAP {
        self.0
    }
}

impl Drop for OwnedHbitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: OwnedHbitmap exclusively owns this unselected GDI bitmap.
            let _ = unsafe { DeleteObject(self.0.into()) };
        }
    }
}

pub struct OwnedWinEventHook(HWINEVENTHOOK);

impl OwnedWinEventHook {
    pub fn new(hook: HWINEVENTHOOK) -> Self {
        Self(hook)
    }
}

impl Drop for OwnedWinEventHook {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: OwnedWinEventHook was installed on this UI thread via SetWinEventHook.
            let _ = unsafe { UnhookWinEvent(self.0) };
        }
    }
}

pub struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub fn init_mta() -> Result<Self, RobiError> {
        // SAFETY: Initializes COM MTA apartment on the current dedicated worker thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self {
                should_uninit: true,
            })
        } else {
            Err(RobiError::HResult {
                context: "CoInitializeEx(MTA)",
                code: hr.0,
            })
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Pairs with the successful CoInitializeEx call on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

pub struct PhysicalMonitorsGuard(pub Vec<PHYSICAL_MONITOR>);

impl Drop for PhysicalMonitorsGuard {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            // SAFETY: Array was populated by GetPhysicalMonitorsFromHMONITOR.
            let _ = unsafe { DestroyPhysicalMonitors(&self.0) };
        }
    }
}

pub struct OwnedVariant(pub VARIANT);

impl Drop for OwnedVariant {
    fn drop(&mut self) {
        // SAFETY: Releases any owned BSTR/interface stored in the VARIANT.
        let _ = unsafe { VariantClear(&mut self.0) };
    }
}

pub struct PdhQueryGuard(PDH_HQUERY);

impl PdhQueryGuard {
    pub fn new(query: PDH_HQUERY) -> Self {
        Self(query)
    }

    pub fn raw(&self) -> PDH_HQUERY {
        self.0
    }
}

impl Drop for PdhQueryGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes the PDH query handle exclusively owned by this guard.
            let _ = unsafe { PdhCloseQuery(self.0) };
        }
    }
}

pub struct WinHttpHandle(*mut c_void);

impl WinHttpHandle {
    pub fn new(handle: *mut c_void) -> Option<Self> {
        (!handle.is_null()).then_some(Self(handle))
    }

    pub fn raw(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Exclusively owns this valid WinHTTP session/connect/request handle.
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// Owns a DPAPI-allocated buffer; volatile-zeroizes bytes before calling LocalFree.
pub struct DpapiBlob {
    ptr: *mut u8,
    len: usize,
}

impl DpapiBlob {
    pub fn from_raw(ptr: *mut u8, len: usize) -> Self {
        Self { ptr, len }
    }

    pub fn as_bytes(&self) -> &[u8] {
        if self.ptr.is_null() || self.len == 0 {
            &[]
        } else {
            // SAFETY: ptr/len came directly from CryptProtectData/CryptUnprotectData.
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }
}

impl Drop for DpapiBlob {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            for i in 0..self.len {
                // SAFETY: Volatile zero prevents compiler dead-store elimination of secrets.
                unsafe { std::ptr::write_volatile(self.ptr.add(i), 0) };
            }
            compiler_fence(Ordering::SeqCst);
            // SAFETY: Frees memory allocated by Windows DPAPI with LocalFree.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.ptr.cast()))) };
            self.ptr = std::ptr::null_mut();
            self.len = 0;
        }
    }
}

pub struct OwnedHfont(HFONT);

impl OwnedHfont {
    pub fn new(font: HFONT) -> Self {
        Self(font)
    }

    pub fn raw(&self) -> HFONT {
        self.0
    }
}

impl Drop for OwnedHfont {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Deletes GDI font exclusively owned by this guard.
            let _ = unsafe { DeleteObject(self.0.into()) };
        }
    }
}

pub struct OwnedHbrush(HBRUSH);

impl OwnedHbrush {
    pub fn new(brush: HBRUSH) -> Self {
        Self(brush)
    }

    pub fn raw(&self) -> HBRUSH {
        self.0
    }
}

impl Drop for OwnedHbrush {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Deletes GDI brush exclusively owned by this guard.
            let _ = unsafe { DeleteObject(self.0.into()) };
        }
    }
}

pub struct OwnedHkey(HKEY);

impl OwnedHkey {
    pub fn new(key: HKEY) -> Self {
        Self(key)
    }

    pub fn raw(&self) -> HKEY {
        self.0
    }
}

impl Drop for OwnedHkey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes registry key handle exclusively owned by this guard.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

pub struct WlanHandleGuard(HANDLE);

impl WlanHandleGuard {
    pub fn new(handle: HANDLE) -> Self {
        Self(handle)
    }

    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for WlanHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes WLAN client handle exclusively owned by this guard.
            let _ = unsafe { WlanCloseHandle(self.0, None) };
        }
    }
}

pub struct WlanMemoryGuard(*mut c_void);

impl WlanMemoryGuard {
    pub fn new(ptr: *mut c_void) -> Self {
        Self(ptr)
    }
}

impl Drop for WlanMemoryGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Frees memory allocated by WlanEnumInterfaces/WlanQueryInterface.
            unsafe { WlanFreeMemory(self.0) };
            self.0 = std::ptr::null_mut();
        }
    }
}

pub struct BtFindGuard(HBLUETOOTH_DEVICE_FIND);

impl BtFindGuard {
    pub fn new(handle: HBLUETOOTH_DEVICE_FIND) -> Self {
        Self(handle)
    }

    pub fn raw(&self) -> HBLUETOOTH_DEVICE_FIND {
        self.0
    }
}

impl Drop for BtFindGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes valid Bluetooth find handle returned by BluetoothFindFirstDevice.
            let _ = unsafe { BluetoothFindDeviceClose(self.0) };
        }
    }
}

pub struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: Always paired with a successful OpenClipboard on the same thread.
        let _ = unsafe { CloseClipboard() };
    }
}

pub struct GlobalLockGuard(HGLOBAL);

impl GlobalLockGuard {
    pub fn new(hmem: HGLOBAL) -> Self {
        Self(hmem)
    }
}

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Pairs with a successful GlobalLock on this valid HGLOBAL.
            let _ = unsafe { GlobalUnlock(self.0) };
        }
    }
}

pub struct ClipboardListenerGuard(HWND);

impl ClipboardListenerGuard {
    pub fn register(hwnd: HWND) -> Result<Self, RobiError> {
        // SAFETY: hwnd is a valid UI-thread window owned by this process.
        unsafe { AddClipboardFormatListener(hwnd) }
            .map_err(|_| RobiError::last_win32("AddClipboardFormatListener"))?;
        Ok(Self(hwnd))
    }
}

impl Drop for ClipboardListenerGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Removes the clipboard listener registered for this HWND.
            let _ = unsafe { RemoveClipboardFormatListener(self.0) };
        }
    }
}
