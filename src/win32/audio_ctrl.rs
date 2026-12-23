use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{fence, AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;

use windows::core::{IUnknown, IUnknown_Vtbl, Interface, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Vtbl,
};
use windows::Win32::Media::Audio::{
    eConsole, eRender, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Vtbl, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use super::guards::ComGuard;
use crate::modules::{UiNotifier, WorkerEvent, WorkerEventQueue};

pub fn scalar_to_percent(scalar: f32) -> u8 {
    (scalar.clamp(0.0, 1.0) * 100.0).round() as u8
}

pub fn percent_to_scalar(pct: u8) -> f32 {
    (pct.min(100) as f32 / 100.0).clamp(0.0, 1.0)
}

pub fn should_dispatch_audio_notify(
    active: &AtomicBool,
    current_gen: &AtomicU64,
    cb_gen: u64,
) -> bool {
    active.load(Ordering::Acquire) && current_gen.load(Ordering::Acquire) == cb_gen
}

enum AudioCmd {
    SetVolume(u8),
    ToggleMute,
    RebindDefault,
}

// Manual COM vtable avoids adding `windows-core` as a direct Cargo.toml dependency.
#[repr(C)]
struct VolumeCallbackObj {
    vtbl: &'static IAudioEndpointVolumeCallback_Vtbl,
    refs: AtomicU32,
    active: Arc<AtomicBool>,
    generation: u64,
    shared_gen: Arc<AtomicU64>,
    notifier: UiNotifier,
    queue: WorkerEventQueue,
}

static VOLUME_CB_VTBL: IAudioEndpointVolumeCallback_Vtbl = IAudioEndpointVolumeCallback_Vtbl {
    base__: IUnknown_Vtbl {
        QueryInterface: volume_qi,
        AddRef: volume_add_ref,
        Release: volume_release,
    },
    OnNotify: volume_on_notify,
};

unsafe extern "system" fn volume_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    *ppv = ptr::null_mut();
    if riid.is_null() {
        return E_POINTER;
    }
    let iid = *riid;
    if iid == IUnknown::IID || iid == IAudioEndpointVolumeCallback::IID {
        volume_add_ref(this);
        *ppv = this;
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn volume_add_ref(this: *mut c_void) -> u32 {
    let obj = &*this.cast::<VolumeCallbackObj>();
    obj.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn volume_release(this: *mut c_void) -> u32 {
    let obj = &*this.cast::<VolumeCallbackObj>();
    let prev = obj.refs.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        fence(Ordering::Acquire);
        drop(Box::from_raw(this.cast::<VolumeCallbackObj>()));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn volume_on_notify(
    this: *mut c_void,
    pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA,
) -> HRESULT {
    if this.is_null() || pnotify.is_null() {
        return S_OK;
    }
    let obj = &*this.cast::<VolumeCallbackObj>();
    if !should_dispatch_audio_notify(&obj.active, &obj.shared_gen, obj.generation) {
        return S_OK;
    }
    let data = &*pnotify;
    let volume_pct = scalar_to_percent(data.fMasterVolume);
    let muted = data.bMuted.as_bool();
    // Non-blocking try_push only; never call back into Core Audio or SendMessage here.
    if obj.queue.try_push(WorkerEvent::AudioSnapshot {
        generation: obj.generation,
        volume_pct: Some(volume_pct),
        muted,
    }) {
        obj.notifier.notify_worker_event();
    }
    S_OK
}

impl VolumeCallbackObj {
    fn into_interface(self) -> IAudioEndpointVolumeCallback {
        let raw = Box::into_raw(Box::new(self)).cast::<c_void>();
        // SAFETY: raw owns initial refcount=1 and starts with IAudioEndpointVolumeCallback_Vtbl pointer.
        unsafe { IAudioEndpointVolumeCallback::from_raw(raw) }
    }
}

#[repr(C)]
struct DeviceChangeObj {
    vtbl: &'static IMMNotificationClient_Vtbl,
    refs: AtomicU32,
    active: Arc<AtomicBool>,
    cmd_tx: Sender<AudioCmd>,
}

static DEVICE_CB_VTBL: IMMNotificationClient_Vtbl = IMMNotificationClient_Vtbl {
    base__: IUnknown_Vtbl {
        QueryInterface: dev_qi,
        AddRef: dev_add_ref,
        Release: dev_release,
    },
    OnDeviceStateChanged: dev_noop_state,
    OnDeviceAdded: dev_noop_id,
    OnDeviceRemoved: dev_noop_id,
    OnDefaultDeviceChanged: dev_default_changed,
    OnPropertyValueChanged: dev_noop_prop,
};

unsafe extern "system" fn dev_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    *ppv = ptr::null_mut();
    if riid.is_null() {
        return E_POINTER;
    }
    let iid = *riid;
    if iid == IUnknown::IID || iid == IMMNotificationClient::IID {
        dev_add_ref(this);
        *ppv = this;
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn dev_add_ref(this: *mut c_void) -> u32 {
    let obj = &*this.cast::<DeviceChangeObj>();
    obj.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn dev_release(this: *mut c_void) -> u32 {
    let obj = &*this.cast::<DeviceChangeObj>();
    let prev = obj.refs.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        fence(Ordering::Acquire);
        drop(Box::from_raw(this.cast::<DeviceChangeObj>()));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn dev_noop_state(_: *mut c_void, _: PCWSTR, _: DEVICE_STATE) -> HRESULT {
    S_OK
}

unsafe extern "system" fn dev_noop_id(_: *mut c_void, _: PCWSTR) -> HRESULT {
    S_OK
}

unsafe extern "system" fn dev_noop_prop(_: *mut c_void, _: PCWSTR, _: PROPERTYKEY) -> HRESULT {
    S_OK
}

unsafe extern "system" fn dev_default_changed(
    this: *mut c_void,
    flow: EDataFlow,
    role: ERole,
    _: PCWSTR,
) -> HRESULT {
    if this.is_null() {
        return S_OK;
    }
    let obj = &*this.cast::<DeviceChangeObj>();
    if flow == eRender && role == eConsole && obj.active.load(Ordering::Acquire) {
        let _ = obj.cmd_tx.send(AudioCmd::RebindDefault);
    }
    S_OK
}

impl DeviceChangeObj {
    fn into_interface(self) -> IMMNotificationClient {
        let raw = Box::into_raw(Box::new(self)).cast::<c_void>();
        // SAFETY: raw owns initial refcount=1 and starts with IMMNotificationClient_Vtbl pointer.
        unsafe { IMMNotificationClient::from_raw(raw) }
    }
}

struct EndpointCallbackGuard {
    endpoint: IAudioEndpointVolume,
    cb: IAudioEndpointVolumeCallback,
}

impl Drop for EndpointCallbackGuard {
    fn drop(&mut self) {
        // SAFETY: Unregisters callback registered on this endpoint while COM is still initialized.
        let _ = unsafe { self.endpoint.UnregisterControlChangeNotify(&self.cb) };
    }
}

struct DeviceNotifyGuard {
    enumerator: IMMDeviceEnumerator,
    cb: IMMNotificationClient,
}

impl Drop for DeviceNotifyGuard {
    fn drop(&mut self) {
        // SAFETY: Unregisters device change callback while COM is still initialized.
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.cb)
        };
    }
}

pub struct AudioWorkerHandle {
    active: Arc<AtomicBool>,
    tx: Option<Sender<AudioCmd>>,
}

impl AudioWorkerHandle {
    pub fn spawn(
        generation: u64,
        shared_gen: Arc<AtomicU64>,
        notifier: UiNotifier,
        queue: WorkerEventQueue,
    ) -> Self {
        let active = Arc::new(AtomicBool::new(true));
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let worker_active = Arc::clone(&active);
        let cb_tx = tx.clone();

        thread::spawn(move || {
            audio_worker_loop(
                rx,
                cb_tx,
                worker_active,
                generation,
                shared_gen,
                notifier,
                queue,
            );
        });

        Self {
            active,
            tx: Some(tx),
        }
    }

    pub fn set_volume(&self, pct: u8) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(AudioCmd::SetVolume(pct.min(100)));
        }
    }

    pub fn toggle_mute(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(AudioCmd::ToggleMute);
        }
    }

    /// Disables callbacks immediately and drops sender so worker unregisters before CoUninitialize.
    pub fn stop(&mut self) {
        self.active.store(false, Ordering::Release);
        self.tx = None;
    }
}

impl Drop for AudioWorkerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn bind_default_endpoint(
    enumerator: &IMMDeviceEnumerator,
    active: &Arc<AtomicBool>,
    generation: u64,
    shared_gen: &Arc<AtomicU64>,
    notifier: UiNotifier,
    queue: &WorkerEventQueue,
) -> Option<(IAudioEndpointVolume, EndpointCallbackGuard)> {
    // SAFETY: Enumerator is valid on this initialized MTA worker thread.
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }.ok()?;
    // SAFETY: Activates IAudioEndpointVolume on the default render console endpoint.
    let endpoint: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }.ok()?;

    let cb = VolumeCallbackObj {
        vtbl: &VOLUME_CB_VTBL,
        refs: AtomicU32::new(1),
        active: Arc::clone(active),
        generation,
        shared_gen: Arc::clone(shared_gen),
        notifier,
        queue: queue.clone(),
    }
    .into_interface();

    // SAFETY: Registers callback wrapped immediately in EndpointCallbackGuard.
    unsafe { endpoint.RegisterControlChangeNotify(&cb) }.ok()?;
    let guard = EndpointCallbackGuard {
        endpoint: endpoint.clone(),
        cb,
    };
    Some((endpoint, guard))
}

fn publish_endpoint_state(
    endpoint: Option<&IAudioEndpointVolume>,
    generation: u64,
    active: &AtomicBool,
    notifier: UiNotifier,
    queue: &WorkerEventQueue,
) {
    if !active.load(Ordering::Acquire) {
        return;
    }
    let (volume_pct, muted) = match endpoint {
        Some(ep) => {
            // SAFETY: Valid endpoint proxy on this MTA worker thread.
            let vol = unsafe { ep.GetMasterVolumeLevelScalar() }
                .ok()
                .map(scalar_to_percent);
            // SAFETY: Valid endpoint proxy on this MTA worker thread.
            let m = unsafe { ep.GetMute() }.ok().is_some_and(|b| b.as_bool());
            (vol, m)
        }
        None => (None, false),
    };
    queue.push(WorkerEvent::AudioSnapshot {
        generation,
        volume_pct,
        muted,
    });
    notifier.notify_worker_event();
}

#[allow(clippy::too_many_arguments)]
fn audio_worker_loop(
    rx: Receiver<AudioCmd>,
    cb_tx: Sender<AudioCmd>,
    active: Arc<AtomicBool>,
    generation: u64,
    shared_gen: Arc<AtomicU64>,
    notifier: UiNotifier,
    queue: WorkerEventQueue,
) {
    // Strictly ordered: ComGuard lives OUTSIDE inner block so every COM object and callback guard
    // drops BEFORE CoUninitialize runs.
    let Ok(_com) = ComGuard::init_mta() else {
        publish_endpoint_state(None, generation, &active, notifier, &queue);
        return;
    };

    {
        // SAFETY: Creates MMDeviceEnumerator inside initialized MTA apartment.
        let enumerator: Option<IMMDeviceEnumerator> =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();

        let _dev_notify_guard = enumerator.as_ref().and_then(|en| {
            let client = DeviceChangeObj {
                vtbl: &DEVICE_CB_VTBL,
                refs: AtomicU32::new(1),
                active: Arc::clone(&active),
                cmd_tx: cb_tx,
            }
            .into_interface();
            // SAFETY: Registers device notification callback paired with DeviceNotifyGuard.
            unsafe { en.RegisterEndpointNotificationCallback(&client) }.ok()?;
            Some(DeviceNotifyGuard {
                enumerator: en.clone(),
                cb: client,
            })
        });

        let mut bound = enumerator.as_ref().and_then(|en| {
            bind_default_endpoint(en, &active, generation, &shared_gen, notifier, &queue)
        });
        publish_endpoint_state(
            bound.as_ref().map(|(ep, _)| ep),
            generation,
            &active,
            notifier,
            &queue,
        );

        // Blocks at 0.0% CPU until volume command, device change, or Tab 3 close.
        while let Ok(first) = rx.recv() {
            if !active.load(Ordering::Acquire) {
                break;
            }
            let mut pending_vol: Option<u8> = None;
            let mut toggle_mute = false;
            let mut rebind = false;

            let mut apply_cmd = |cmd: AudioCmd| match cmd {
                AudioCmd::SetVolume(v) => pending_vol = Some(v),
                AudioCmd::ToggleMute => toggle_mute = !toggle_mute,
                AudioCmd::RebindDefault => rebind = true,
            };
            apply_cmd(first);
            loop {
                match rx.try_recv() {
                    Ok(next) => apply_cmd(next),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        active.store(false, Ordering::Release);
                        break;
                    }
                }
            }
            if !active.load(Ordering::Acquire) {
                break;
            }

            if rebind {
                bound = None;
                if let Some(en) = enumerator.as_ref() {
                    bound = bind_default_endpoint(
                        en,
                        &active,
                        generation,
                        &shared_gen,
                        notifier,
                        &queue,
                    );
                }
                publish_endpoint_state(
                    bound.as_ref().map(|(ep, _)| ep),
                    generation,
                    &active,
                    notifier,
                    &queue,
                );
            }

            if let Some((ep, _)) = bound.as_ref() {
                if let Some(pct) = pending_vol {
                    let scalar = percent_to_scalar(pct);
                    // SAFETY: Valid endpoint proxy on this MTA worker thread.
                    let _ = unsafe { ep.SetMasterVolumeLevelScalar(scalar, ptr::null()) };
                }
                if toggle_mute {
                    // SAFETY: Valid endpoint proxy on this MTA worker thread.
                    if let Ok(cur) = unsafe { ep.GetMute() } {
                        // SAFETY: Valid endpoint proxy on this MTA worker thread.
                        let _ = unsafe { ep.SetMute(!cur.as_bool(), ptr::null()) };
                    }
                    publish_endpoint_state(Some(ep), generation, &active, notifier, &queue);
                }
            }
        }
        // Inner block ends here: EndpointCallbackGuard, IAudioEndpointVolume, DeviceNotifyGuard,
        // and IMMDeviceEnumerator all drop strictly BEFORE `_com` (`CoUninitialize`).
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_scalar_percent_clamping() {
        assert_eq!(scalar_to_percent(-0.5), 0);
        assert_eq!(scalar_to_percent(0.0), 0);
        assert_eq!(scalar_to_percent(0.5), 50);
        assert_eq!(scalar_to_percent(0.746), 75);
        assert_eq!(scalar_to_percent(1.0), 100);
        assert_eq!(scalar_to_percent(1.8), 100);

        assert!((percent_to_scalar(0) - 0.0).abs() < 1e-6);
        assert!((percent_to_scalar(50) - 0.5).abs() < 1e-6);
        assert!((percent_to_scalar(100) - 1.0).abs() < 1e-6);
        assert!((percent_to_scalar(250) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn notify_active_flag_and_generation_gate() {
        let active = AtomicBool::new(true);
        let gen = AtomicU64::new(3);
        assert!(should_dispatch_audio_notify(&active, &gen, 3));
        assert!(!should_dispatch_audio_notify(&active, &gen, 2));
        active.store(false, Ordering::Release);
        assert!(!should_dispatch_audio_notify(&active, &gen, 3));
    }
}
