use crate::mixer::{default_vm_buses, BusInfo, MixerBackend, MixerError, GAIN_MAX, GAIN_MIN};
use std::sync::{Arc, Mutex};
use thiserror::Error;
use voicemeeter::interface::InitializationError;
use voicemeeter::types::VoicemeeterApplication;
use voicemeeter::{get_voicemeeter_raw, VoicemeeterRemote};

#[derive(Error, Debug)]
pub enum VmError {
    #[error("Voicemeeter non disponible: {0}")]
    Init(#[from] InitializationError),
    #[error("paramètre bus {bus}: {message}")]
    Bus { bus: usize, message: String },
    #[error("Voicemeeter non connecté")]
    NotConnected,
}

pub struct VmController {
    /// Une fois obtenu, ce handle ne doit plus être droppé avant la fin du process :
    /// le crate `voicemeeter` refuse tout nouveau login après logout.
    remote: Mutex<Option<VoicemeeterRemote>>,
}

impl VmController {
    /// Démarre sans toucher à l'API Voicemeeter.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            remote: Mutex::new(None),
        })
    }

    pub fn is_logged_in(&self) -> bool {
        self.remote
            .lock()
            .ok()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    /// Login si besoin, puis vérifie que le serveur répond avec un type VM réel.
    /// Si la session est périmée (Voicemeeter relancé), relogin sans lâcher le process.
    pub fn try_connect(&self) -> Result<(), VmError> {
        if self.ensure_logged_in().is_ok() && self.ping_server().is_ok() {
            return Ok(());
        }
        self.relogin()
    }

    fn relogin(&self) -> Result<(), VmError> {
        let clear_stale = !self.is_logged_in();
        let remote = Self::create_remote(clear_stale)?;
        {
            let mut guard = self
                .remote
                .lock()
                .map_err(|_| VmError::NotConnected)?;
            *guard = Some(remote);
        }
        self.ping_server()
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.remote.lock() {
            *guard = None;
        }
    }

    fn ensure_logged_in(&self) -> Result<(), VmError> {
        if self.is_logged_in() {
            return Ok(());
        }
        let remote = Self::create_remote(true)?;
        let mut guard = self
            .remote
            .lock()
            .map_err(|_| VmError::NotConnected)?;
        if guard.is_none() {
            *guard = Some(remote);
        }
        Ok(())
    }

    fn create_remote(clear_stale: bool) -> Result<VoicemeeterRemote, VmError> {
        if clear_stale {
            if let Ok(raw) = get_voicemeeter_raw() {
                unsafe {
                    let _ = raw.VBVMR_Logout();
                }
            }
        }
        VoicemeeterRemote::new().map_err(VmError::from)
    }

    /// Rafraîchit le type VM (souvent `None` juste après le boot) puis ping dirty.
    fn ping_server(&self) -> Result<(), VmError> {
        self.with_remote_mut(|remote| {
            // Au redémarrage Windows, le login peut réussir avant que le type soit connu.
            // Sans update_program, `program` reste None → Bus(0) "not supported on None".
            remote
                .update_program()
                .map_err(|_| VmError::NotConnected)?;
            if matches!(
                remote.program,
                VoicemeeterApplication::None | VoicemeeterApplication::Other
            ) {
                return Err(VmError::NotConnected);
            }
            remote
                .is_parameters_dirty()
                .map(|_| ())
                .map_err(|_| VmError::NotConnected)
        })
    }

    fn with_remote<F, T>(&self, f: F) -> Result<T, VmError>
    where
        F: FnOnce(&VoicemeeterRemote) -> Result<T, VmError>,
    {
        let guard = self
            .remote
            .lock()
            .map_err(|_| VmError::NotConnected)?;
        let remote = guard.as_ref().ok_or(VmError::NotConnected)?;
        f(remote)
    }

    fn with_remote_mut<F, T>(&self, f: F) -> Result<T, VmError>
    where
        F: FnOnce(&mut VoicemeeterRemote) -> Result<T, VmError>,
    {
        let mut guard = self
            .remote
            .lock()
            .map_err(|_| VmError::NotConnected)?;
        let remote = guard.as_mut().ok_or(VmError::NotConnected)?;
        f(remote)
    }

    /// Garantit un type VM valide avant une opération bus.
    fn ensure_ready_for_bus(&self) -> Result<(), VmError> {
        self.with_remote_mut(|remote| {
            remote
                .update_program()
                .map_err(|_| VmError::NotConnected)?;
            if matches!(
                remote.program,
                VoicemeeterApplication::None | VoicemeeterApplication::Other
            ) {
                return Err(VmError::NotConnected);
            }
            Ok(())
        })
    }

    pub fn flush(&self) -> Result<(), VmError> {
        self.with_remote(|remote| {
            let _ = remote.is_parameters_dirty();
            Ok(())
        })
    }

    pub fn set_mute_inner(&self, bus: usize, muted: bool) -> Result<(), VmError> {
        self.ensure_ready_for_bus()?;
        self.with_remote(|remote| {
            remote
                .parameters()
                .bus(bus)
                .map_err(|e| VmError::Bus {
                    bus,
                    message: e.to_string(),
                })?
                .mute()
                .set(muted)
                .map_err(|e| VmError::Bus {
                    bus,
                    message: e.to_string(),
                })
        })
    }

    pub fn get_gain(&self, bus: usize) -> Result<f32, VmError> {
        self.ensure_ready_for_bus()?;
        self.with_remote(|remote| {
            remote
                .parameters()
                .bus(bus)
                .map_err(|e| VmError::Bus {
                    bus,
                    message: e.to_string(),
                })?
                .gain()
                .get()
                .map_err(|e| VmError::Bus {
                    bus,
                    message: e.to_string(),
                })
        })
    }

    pub fn set_gain(&self, bus: usize, gain: f32) -> Result<(), VmError> {
        self.ensure_ready_for_bus()?;
        let clamped = gain.clamp(GAIN_MIN, GAIN_MAX);
        self.with_remote(|remote| {
            remote
                .parameters()
                .bus(bus)
                .map_err(|e| VmError::Bus {
                    bus,
                    message: e.to_string(),
                })?
                .gain()
                .set(clamped)
                .map_err(|e| VmError::Bus {
                    bus,
                    message: e.to_string(),
                })
        })?;
        self.flush()
    }
}

impl From<VmError> for MixerError {
    fn from(value: VmError) -> Self {
        match value {
            VmError::NotConnected => MixerError::NotConnected,
            VmError::Bus { bus, message } => MixerError::Bus { bus, message },
            other => MixerError::Message(other.to_string()),
        }
    }
}

impl MixerBackend for VmController {
    fn try_connect(&self) -> Result<(), MixerError> {
        VmController::try_connect(self).map_err(MixerError::from)
    }

    fn shutdown(&self) {
        VmController::shutdown(self);
    }

    fn buses(&self) -> Result<Vec<BusInfo>, MixerError> {
        VmController::try_connect(self).map_err(MixerError::from)?;
        Ok(default_vm_buses())
    }

    fn get_gain(&self, bus: usize) -> Result<f32, MixerError> {
        VmController::get_gain(self, bus).map_err(MixerError::from)
    }

    fn set_gain(&self, bus: usize, gain: f32) -> Result<(), MixerError> {
        VmController::set_gain(self, bus, gain).map_err(MixerError::from)
    }

    fn set_mute(&self, bus: usize, muted: bool) -> Result<(), MixerError> {
        self.set_mute_inner(bus, muted).map_err(MixerError::from)
    }

    fn flush(&self) -> Result<(), MixerError> {
        VmController::flush(self).map_err(MixerError::from)
    }
}
