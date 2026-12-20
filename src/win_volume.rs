//! Volume du périphérique de lecture par défaut (celui de la barre des tâches).

use crate::config::VolumeMap;
use crate::mixer::db_to_scalar;
// Le macro `implement` référence le crate `windows_core`.
extern crate windows_core;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::core::{implement, GUID};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eConsole, eMultimedia, eRender, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE,
    EDataFlow, ERole,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};

/// Contexte COM de nos propres SetMasterVolume — ignoré dans le callback.
const EVENT_CONTEXT: GUID = GUID::from_u128(0x7c3e1a90_4b2f_4d11_9c8a_21f0b6e4d701);

#[derive(Debug, Clone, Copy)]
pub enum WinVolumeEvent {
    UserScalar(f32),
    DefaultDeviceChanged,
}

enum Command {
    SetDb(f32),
    Stop,
}

pub struct WinVolumeSync {
    tx: Sender<Command>,
    last_written: Arc<Mutex<Option<f32>>>,
    volume_map: Arc<Mutex<VolumeMap>>,
    thread: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

impl WinVolumeSync {
    pub fn start<F>(map: VolumeMap, on_event: F) -> Self
    where
        F: Fn(WinVolumeEvent) + Send + Sync + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let last_written = Arc::new(Mutex::new(None));
        let volume_map = Arc::new(Mutex::new(map));
        let stop = Arc::new(AtomicBool::new(false));
        let last_written_thread = last_written.clone();
        let volume_map_thread = volume_map.clone();
        let stop_thread = stop.clone();
        let thread = thread::spawn(move || {
            watcher_thread(
                rx,
                last_written_thread,
                volume_map_thread,
                stop_thread,
                on_event,
            );
        });
        Self {
            tx,
            last_written,
            volume_map,
            thread: Some(thread),
            stop,
        }
    }

    pub fn set_volume_map(&self, map: VolumeMap) {
        if let Ok(mut guard) = self.volume_map.lock() {
            *guard = map;
        }
    }

    /// Recopie un gain de bus (dB) vers le curseur Windows.
    pub fn mirror_db(&self, db: f32) {
        let map = self
            .volume_map
            .lock()
            .ok()
            .map(|g| *g)
            .unwrap_or_default();
        let scalar = db_to_scalar(db, map);
        if let Ok(mut last) = self.last_written.lock() {
            *last = Some(scalar);
        }
        let _ = self.tx.send(Command::SetDb(db));
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Command::Stop);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WinVolumeSync {
    fn drop(&mut self) {
        self.stop();
    }
}

fn watcher_thread<F>(
    rx: mpsc::Receiver<Command>,
    last_written: Arc<Mutex<Option<f32>>>,
    volume_map: Arc<Mutex<VolumeMap>>,
    stop: Arc<AtomicBool>,
    on_event: F,
) where
    F: Fn(WinVolumeEvent) + Send + Sync + 'static,
{
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let enumerator: IMMDeviceEnumerator = match unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    } {
        Ok(e) => e,
        Err(e) => {
            eprintln!("win_volume: MMDeviceEnumerator: {e}");
            return;
        }
    };

    let on_event = Arc::new(on_event);
    let rebind_flag = Arc::new(AtomicBool::new(false));
    let notify: IMMNotificationClient = DeviceNotify {
        rebind: rebind_flag.clone(),
        on_event: on_event.clone(),
    }
    .into();
    if let Err(e) = unsafe { enumerator.RegisterEndpointNotificationCallback(&notify) } {
        eprintln!("win_volume: RegisterEndpointNotificationCallback: {e}");
    }

    let mut session = VolumeSession::bind(&enumerator, last_written.clone(), on_event.clone());

    while !stop.load(Ordering::SeqCst) {
        if rebind_flag.swap(false, Ordering::SeqCst) {
            session = VolumeSession::bind(&enumerator, last_written.clone(), on_event.clone());
            on_event(WinVolumeEvent::DefaultDeviceChanged);
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Command::SetDb(db)) => {
                if let Some(session) = session.as_ref() {
                    let map = volume_map.lock().ok().map(|g| *g).unwrap_or_default();
                    session.set_db(db, map);
                }
            }
            Ok(Command::Stop) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    if let Some(session) = session.take() {
        session.unbind();
    }
    let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&notify) };
}

struct VolumeSession {
    endpoint: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl VolumeSession {
    fn bind<F>(
        enumerator: &IMMDeviceEnumerator,
        last_written: Arc<Mutex<Option<f32>>>,
        on_event: Arc<F>,
    ) -> Option<Self>
    where
        F: Fn(WinVolumeEvent) + Send + Sync + 'static,
    {
        let device = unsafe {
            enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
        };
        let device = match device {
            Ok(d) => d,
            Err(e) => {
                eprintln!("win_volume: périphérique par défaut: {e}");
                return None;
            }
        };
        let endpoint: IAudioEndpointVolume = match unsafe { device.Activate(CLSCTX_ALL, None) } {
            Ok(ep) => ep,
            Err(e) => {
                eprintln!("win_volume: Activate IAudioEndpointVolume: {e}");
                return None;
            }
        };
        let callback: IAudioEndpointVolumeCallback = VolumeCallback {
            last_written,
            on_event,
        }
        .into();
        if let Err(e) = unsafe { endpoint.RegisterControlChangeNotify(&callback) } {
            eprintln!("win_volume: RegisterControlChangeNotify: {e}");
            return None;
        }
        Some(Self { endpoint, callback })
    }

    fn set_db(&self, db: f32, map: VolumeMap) {
        let scalar = db_to_scalar(db, map);
        if let Err(e) =
            unsafe { self.endpoint.SetMasterVolumeLevelScalar(scalar, &EVENT_CONTEXT) }
        {
            eprintln!("win_volume: SetMasterVolumeLevelScalar: {e}");
        }
        // Le mute Windows ne doit pas rester actif : Mute sert au switch de bus.
        let _ = unsafe { self.endpoint.SetMute(false, &EVENT_CONTEXT) };
    }

    fn unbind(self) {
        let _ = unsafe { self.endpoint.UnregisterControlChangeNotify(&self.callback) };
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback<F>
where
    F: Fn(WinVolumeEvent) + Send + Sync + 'static,
{
    last_written: Arc<Mutex<Option<f32>>>,
    on_event: Arc<F>,
}

impl<F> IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl<F>
where
    F: Fn(WinVolumeEvent) + Send + Sync + 'static,
{
    fn OnNotify(
        &self,
        pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA,
    ) -> windows::core::Result<()> {
        if pnotify.is_null() {
            return Ok(());
        }
        let data = unsafe { &*pnotify };
        if data.guidEventContext == EVENT_CONTEXT {
            return Ok(());
        }
        let scalar = data.fMasterVolume.clamp(0.0, 1.0);
        if let Ok(mut last) = self.last_written.lock() {
            if let Some(prev) = *last {
                if (prev - scalar).abs() < 0.002 {
                    return Ok(());
                }
            }
            // Mémoriser le niveau utilisateur : sinon un retour à l'ancienne
            // valeur miroir (ex. 50 % → 100 %) serait ignoré.
            *last = Some(scalar);
        }
        (self.on_event)(WinVolumeEvent::UserScalar(scalar));
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceNotify<F>
where
    F: Fn(WinVolumeEvent) + Send + Sync + 'static,
{
    rebind: Arc<AtomicBool>,
    on_event: Arc<F>,
}

impl<F> IMMNotificationClient_Impl for DeviceNotify_Impl<F>
where
    F: Fn(WinVolumeEvent) + Send + Sync + 'static,
{
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &windows::core::PCWSTR,
        _dwnewstate: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &windows::core::PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &windows::core::PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _pwstrdefaultdeviceid: &windows::core::PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && (role == eMultimedia || role == eConsole) {
            self.rebind.store(true, Ordering::SeqCst);
            let _ = &self.on_event;
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _pwstrdeviceid: &windows::core::PCWSTR,
        _key: &windows::Win32::Foundation::PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Lecture ponctuelle (thread worker, COM déjà initialisé ou init locale).
#[allow(dead_code)]
pub fn current_scalar() -> Option<f32> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .ok()?;
        let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        endpoint.GetMasterVolumeLevelScalar().ok()
    }
}

#[allow(dead_code)]
pub fn current_db() -> Option<f32> {
    current_scalar().map(|s| crate::mixer::scalar_to_db(s, VolumeMap::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_default_endpoint_volume() {
        let scalar = current_scalar().expect("volume Windows lisible");
        assert!((0.0..=1.0).contains(&scalar));
    }
}
