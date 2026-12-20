use crate::config::Config;
use crate::mixer::{MixerError, MixerHub};
use std::sync::Arc;

/// Applique l'état mute : seul le bus actif est audible, tous les autres switchables sont mutés.
pub fn apply_active_bus(mixer: &Arc<MixerHub>, config: &Config) -> Result<(), MixerError> {
    for &bus in &config.switch_buses {
        let muted = bus != config.active_bus;
        mixer.set_mute(bus, muted)?;
    }
    mixer.flush()?;
    Ok(())
}

/// Passe au bus suivant dans la liste switchable et mute les autres.
pub fn switch_next(mixer: &Arc<MixerHub>, config: &mut Config) -> Result<(), MixerError> {
    config.active_bus = config.next_switch_bus();
    apply_active_bus(mixer, config)?;
    config.save().map_err(|e| MixerError::Bus {
        bus: config.active_bus,
        message: e.to_string(),
    })?;
    Ok(())
}

/// Sélectionne un bus actif et mute les autres switchables.
pub fn set_active_bus(
    mixer: &Arc<MixerHub>,
    config: &mut Config,
    bus: usize,
) -> Result<(), MixerError> {
    config.set_active_bus(bus);
    if config.active_bus != bus {
        return Ok(());
    }
    apply_active_bus(mixer, config)?;
    config.save().map_err(|e| MixerError::Bus {
        bus: config.active_bus,
        message: e.to_string(),
    })?;
    Ok(())
}

/// Active/désactive un bus dans la liste switchable.
pub fn toggle_switch_bus(
    mixer: &Arc<MixerHub>,
    config: &mut Config,
    bus: usize,
) -> Result<bool, MixerError> {
    if !config.toggle_switch_bus(bus) {
        return Ok(false);
    }
    apply_active_bus(mixer, config)?;
    config.save().map_err(|e| MixerError::Bus {
        bus: config.active_bus,
        message: e.to_string(),
    })?;
    Ok(true)
}

pub fn adjust_volume(
    mixer: &Arc<MixerHub>,
    config: &Config,
    direction: f32,
) -> Result<f32, MixerError> {
    apply_active_bus(mixer, config)?;

    let bus = config.active_bus;
    let current = mixer.get_gain(bus)?;
    let delta = config.volume_increment * direction.signum();
    let next = current + delta;
    mixer.set_gain(bus, next)?;
    mixer.get_gain(bus)
}

/// Applique un niveau Windows (déjà converti en dB) au bus actif.
pub fn apply_windows_gain(
    mixer: &Arc<MixerHub>,
    config: &Config,
    db: f32,
) -> Result<(), MixerError> {
    apply_active_bus(mixer, config)?;
    mixer.set_gain(config.active_bus, db)?;
    Ok(())
}
