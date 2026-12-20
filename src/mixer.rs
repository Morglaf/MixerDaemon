use crate::config::{BackendPreference, Config};
use crate::mixercraft::MixerCraftController;
use crate::vm::VmController;
use std::sync::{Arc, Mutex};
use thiserror::Error;

pub const GAIN_MIN: f32 = -60.0;
pub const GAIN_MAX: f32 = 12.0;
pub const SILENCE_DB: f32 = -96.0;
/// Plafond Windows 100 % : 0 dB (pas +12).
pub const UNITY_DB: f32 = 0.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    Voicemeeter,
    MixerCraft,
}

impl BackendKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Voicemeeter => "Voicemeeter",
            Self::MixerCraft => "MixerCraft",
        }
    }
}

#[derive(Debug, Clone)]
pub struct BusInfo {
    pub index: usize,
    pub id: String,
    pub name: String,
}

impl BusInfo {
    pub fn label(&self) -> String {
        if self.name.is_empty() || self.name.eq_ignore_ascii_case(&self.id) {
            self.id.clone()
        } else {
            format!("{} {}", self.id, self.name)
        }
    }
}

#[derive(Error, Debug)]
pub enum MixerError {
    #[error("{0}")]
    Message(String),
    #[error("mixer non connecté")]
    NotConnected,
    #[error("paramètre bus {bus}: {message}")]
    Bus { bus: usize, message: String },
}

impl MixerError {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }
}

pub trait MixerBackend: Send + Sync {
    fn kind(&self) -> BackendKind;
    fn try_connect(&self) -> Result<(), MixerError>;
    fn reconnect(&self) -> Result<(), MixerError>;
    fn shutdown(&self);
    fn buses(&self) -> Result<Vec<BusInfo>, MixerError>;
    fn get_gain(&self, bus: usize) -> Result<f32, MixerError>;
    fn set_gain(&self, bus: usize, gain: f32) -> Result<(), MixerError>;
    fn set_mute(&self, bus: usize, muted: bool) -> Result<(), MixerError>;
    fn flush(&self) -> Result<(), MixerError>;
}

/// Façade Auto / Voicemeeter / MixerCraft. Toutes les I/O mixer passent ici.
pub struct MixerHub {
    preference: Mutex<BackendPreference>,
    active: Mutex<Option<BackendKind>>,
    vm: Arc<VmController>,
    mc: Arc<MixerCraftController>,
    tooltip_cache: Mutex<String>,
    bus_cache: Mutex<Vec<BusInfo>>,
}

impl MixerHub {
    pub fn new(preference: BackendPreference) -> Arc<Self> {
        Arc::new(Self {
            preference: Mutex::new(preference),
            active: Mutex::new(None),
            vm: VmController::new(),
            mc: MixerCraftController::new(),
            tooltip_cache: Mutex::new(crate::i18n::t("tooltip.disconnected")),
            bus_cache: Mutex::new(default_vm_buses()),
        })
    }

    pub fn preference(&self) -> BackendPreference {
        self.preference
            .lock()
            .ok()
            .map(|g| *g)
            .unwrap_or(BackendPreference::Auto)
    }

    pub fn set_preference(&self, preference: BackendPreference) {
        if let Ok(mut guard) = self.preference.lock() {
            *guard = preference;
        }
        self.shutdown_all();
    }

    pub fn active_kind(&self) -> Option<BackendKind> {
        self.active.lock().ok().and_then(|g| *g)
    }

    pub fn try_connect(&self) -> Result<BackendKind, MixerError> {
        let preference = self.preference();
        let kind = match preference {
            BackendPreference::MixerCraft => {
                MixerBackend::try_connect(self.mc.as_ref())?;
                // Ne pas logout Voicemeeter : le crate refuse un nouveau login après drop.
                BackendKind::MixerCraft
            }
            BackendPreference::Voicemeeter => {
                MixerBackend::try_connect(self.vm.as_ref())?;
                self.mc.shutdown();
                BackendKind::Voicemeeter
            }
            BackendPreference::Auto => {
                if MixerBackend::try_connect(self.mc.as_ref()).is_ok() {
                    BackendKind::MixerCraft
                } else {
                    self.mc.shutdown();
                    MixerBackend::try_connect(self.vm.as_ref())?;
                    BackendKind::Voicemeeter
                }
            }
        };
        if let Ok(mut guard) = self.active.lock() {
            *guard = Some(kind);
        }
        self.refresh_bus_cache()?;
        Ok(kind)
    }

    pub fn reconnect(&self) -> Result<BackendKind, MixerError> {
        self.shutdown_all();
        self.try_connect()
    }

    pub fn shutdown(&self) {
        self.vm.shutdown();
        self.mc.shutdown();
        if let Ok(mut guard) = self.active.lock() {
            *guard = None;
        }
        if let Ok(mut tip) = self.tooltip_cache.lock() {
            *tip = crate::i18n::t("tooltip.disconnected");
        }
    }

    fn shutdown_all(&self) {
        // Garder la session Voicemeeter ouverte jusqu'à la fin du process.
        self.mc.shutdown();
        if let Ok(mut guard) = self.active.lock() {
            *guard = None;
        }
    }

    fn backend(&self) -> Result<BackendRef<'_>, MixerError> {
        match self.active_kind() {
            Some(BackendKind::MixerCraft) => Ok(BackendRef::MixerCraft(&self.mc)),
            Some(BackendKind::Voicemeeter) => Ok(BackendRef::Voicemeeter(&self.vm)),
            None => Err(MixerError::NotConnected),
        }
    }

    fn refresh_bus_cache(&self) -> Result<Vec<BusInfo>, MixerError> {
        let buses = match self.backend()? {
            BackendRef::Voicemeeter(vm) => MixerBackend::buses(vm)?,
            BackendRef::MixerCraft(mc) => MixerBackend::buses(mc)?,
        };
        if let Ok(mut cache) = self.bus_cache.lock() {
            *cache = buses.clone();
        }
        Ok(buses)
    }

    pub fn buses_cached(&self) -> Vec<BusInfo> {
        self.bus_cache
            .lock()
            .ok()
            .map(|g| g.clone())
            .unwrap_or_else(default_vm_buses)
    }

    pub fn bus_label(&self, index: usize) -> String {
        self.buses_cached()
            .into_iter()
            .find(|b| b.index == index)
            .map(|b| b.label())
            .unwrap_or_else(|| Config::bus_label(index))
    }

    /// Adapte `switch_buses` / `active_bus` aux bus réellement présents.
    pub fn sanitize_config_buses(&self, config: &mut Config) -> bool {
        let buses = self.buses_cached();
        if buses.is_empty() {
            return false;
        }
        let count = buses.len();
        let before = (config.switch_buses.clone(), config.active_bus);
        config.switch_buses.retain(|&b| b < count);
        config.switch_buses.sort_unstable();
        config.switch_buses.dedup();
        if config.switch_buses.is_empty() {
            config.switch_buses = (0..count.min(2)).collect();
        } else if config.switch_buses.len() == 1 && count >= 2 {
            let extra = (0..count)
                .find(|b| !config.switch_buses.contains(b))
                .unwrap_or(0);
            if extra != config.switch_buses[0] {
                config.switch_buses.push(extra);
                config.switch_buses.sort_unstable();
            }
        }
        if !config.switch_buses.contains(&config.active_bus) {
            config.active_bus = config.switch_buses[0];
        }
        before != (config.switch_buses.clone(), config.active_bus)
    }

    pub fn get_gain(&self, bus: usize) -> Result<f32, MixerError> {
        match self.backend()? {
            BackendRef::Voicemeeter(vm) => MixerBackend::get_gain(vm, bus),
            BackendRef::MixerCraft(mc) => MixerBackend::get_gain(mc, bus),
        }
    }

    pub fn set_gain(&self, bus: usize, gain: f32) -> Result<(), MixerError> {
        match self.backend()? {
            BackendRef::Voicemeeter(vm) => MixerBackend::set_gain(vm, bus, gain),
            BackendRef::MixerCraft(mc) => MixerBackend::set_gain(mc, bus, gain),
        }
    }

    pub fn set_mute(&self, bus: usize, muted: bool) -> Result<(), MixerError> {
        match self.backend()? {
            BackendRef::Voicemeeter(vm) => MixerBackend::set_mute(vm, bus, muted),
            BackendRef::MixerCraft(mc) => MixerBackend::set_mute(mc, bus, muted),
        }
    }

    pub fn flush(&self) -> Result<(), MixerError> {
        match self.backend()? {
            BackendRef::Voicemeeter(vm) => MixerBackend::flush(vm),
            BackendRef::MixerCraft(mc) => MixerBackend::flush(mc),
        }
    }

    pub fn tooltip(&self, config: &Config) -> String {
        let base = self
            .tooltip_cache
            .lock()
            .ok()
            .map(|g| g.clone())
            .unwrap_or_else(|| crate::i18n::t("tooltip.disconnected"));
        format!(
            "{base} | {}",
            crate::i18n::tf("tooltip.scene", &[("name", config.scenes.active_scene_name())])
        )
    }

    pub fn refresh_tooltip_cache(&self, config: &Config) {
        let label = match self.try_connect() {
            Ok(kind) => {
                let bus = config.active_bus;
                let gain = self
                    .get_gain(bus)
                    .map(|g| format!("{:+.1} dB", g))
                    .unwrap_or_else(|_| "?".into());
                format!(
                    "{} | {} | {}",
                    kind.label(),
                    crate::i18n::tf("tooltip.bus", &[("bus", &self.bus_label(bus))]),
                    gain
                )
            }
            Err(_) => crate::i18n::t("tooltip.disconnected"),
        };
        if let Ok(mut tip) = self.tooltip_cache.lock() {
            *tip = label;
        }
    }
}

enum BackendRef<'a> {
    Voicemeeter(&'a VmController),
    MixerCraft(&'a MixerCraftController),
}

pub fn default_vm_buses() -> Vec<BusInfo> {
    (0..crate::config::MENU_BUS_COUNT)
        .map(|index| BusInfo {
            index,
            id: Config::bus_label(index),
            name: String::new(),
        })
        .collect()
}

/// Convertit le curseur Windows (0..1) en gain de bus selon la courbe configurée.
pub fn scalar_to_db(scalar: f32, map: crate::config::VolumeMap) -> f32 {
    let min = map.min_db;
    let max = map.max_db;
    if !scalar.is_finite() || scalar <= 0.000_01 {
        return min;
    }
    let scalar = scalar.clamp(0.0, 1.0);
    match map.curve {
        crate::config::VolumeCurve::Linear => min + scalar * (max - min),
        crate::config::VolumeCurve::Amplitude => {
            let cap = max.min(UNITY_DB).max(min);
            (20.0 * scalar.log10()).clamp(min, cap)
        }
    }
}

pub fn db_to_scalar(db: f32, map: crate::config::VolumeMap) -> f32 {
    let min = map.min_db;
    let max = map.max_db;
    if !db.is_finite() || db <= min {
        return 0.0;
    }
    match map.curve {
        crate::config::VolumeCurve::Linear => {
            let span = (max - min).max(0.001);
            ((db.min(max) - min) / span).clamp(0.0, 1.0)
        }
        crate::config::VolumeCurve::Amplitude => {
            let cap = max.min(UNITY_DB).max(min);
            10f32.powf(db.min(cap) / 20.0).clamp(0.0, 1.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_mapping_linear_default() {
        let map = crate::config::VolumeMap::default();
        assert!((scalar_to_db(0.0, map) + 60.0).abs() < 1e-4);
        assert!((scalar_to_db(1.0, map) - 12.0).abs() < 1e-4);
        assert!((scalar_to_db(0.5, map) + 24.0).abs() < 1e-4);
        assert_eq!(db_to_scalar(-60.0, map), 0.0);
        assert!((db_to_scalar(12.0, map) - 1.0).abs() < 1e-5);
        assert!((db_to_scalar(-24.0, map) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn volume_mapping_amplitude_bounds() {
        let map = crate::config::VolumeMap {
            min_db: -60.0,
            max_db: 12.0,
            curve: crate::config::VolumeCurve::Amplitude,
        };
        assert!((scalar_to_db(1.0, map) - 0.0).abs() < 1e-4);
        assert_eq!(scalar_to_db(0.0, map), -60.0);
        assert!((db_to_scalar(0.0, map) - 1.0).abs() < 1e-5);
        let mid = db_to_scalar(-20.0, map);
        assert!((scalar_to_db(mid, map) + 20.0).abs() < 0.05);
    }
}
