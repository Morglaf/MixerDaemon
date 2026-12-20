use crate::mixer::{BusInfo, MixerBackend, MixerError, BackendKind, GAIN_MAX, GAIN_MIN};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, Mutex};

const PROTOCOL_VERSION: u32 = 1;
const CLIENT_NAME: &str = "mixerdaemon";

pub struct MixerCraftController {
    conn: Mutex<Option<PipeConn>>,
    bus_cache: Mutex<Vec<BusInfo>>,
}

struct PipeConn {
    reader: BufReader<std::fs::File>,
    writer: std::fs::File,
}

#[derive(Debug, Deserialize, Default)]
struct StatusBus {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    gain_db: f32,
    #[serde(default)]
    mute: bool,
}

impl MixerCraftController {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            conn: Mutex::new(None),
            bus_cache: Mutex::new(Vec::new()),
        })
    }

    pub fn pipe_available() -> bool {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(pipe_path())
            .is_ok()
    }

    fn ensure_connected(&self) -> Result<(), MixerError> {
        let mut guard = self.conn.lock().map_err(|_| MixerError::NotConnected)?;
        if guard.is_some() {
            return Ok(());
        }
        *guard = Some(Self::handshake()?);
        Ok(())
    }

    fn handshake() -> Result<PipeConn, MixerError> {
        let path = pipe_path();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| MixerError::msg(format!("MixerCraft IPC: {e}")))?;
        let writer = file
            .try_clone()
            .map_err(|e| MixerError::msg(format!("MixerCraft IPC clone: {e}")))?;
        let mut conn = PipeConn {
            reader: BufReader::new(file),
            writer,
        };
        let hello = conn.request(&json!({
            "type": "hello",
            "protocol": PROTOCOL_VERSION,
            "client": CLIENT_NAME,
        }))?;
        let protocol = hello.get("protocol").and_then(Value::as_u64).unwrap_or(0);
        if hello.get("type").and_then(Value::as_str) != Some("hello") || protocol != PROTOCOL_VERSION as u64
        {
            return Err(MixerError::msg(format!(
                "MixerCraft protocole incompatible: {hello}"
            )));
        }
        Ok(conn)
    }

    fn with_conn<F, T>(&self, f: F) -> Result<T, MixerError>
    where
        F: FnOnce(&mut PipeConn) -> Result<T, MixerError>,
    {
        self.ensure_connected()?;
        let mut guard = self.conn.lock().map_err(|_| MixerError::NotConnected)?;
        let conn = guard.as_mut().ok_or(MixerError::NotConnected)?;
        match f(conn) {
            Ok(v) => Ok(v),
            Err(e) => {
                *guard = None;
                Err(e)
            }
        }
    }

    fn status_buses(&self) -> Result<Vec<StatusBus>, MixerError> {
        self.with_conn(|conn| {
            let resp = conn.request(&json!({"type": "status"}))?;
            if resp.get("type").and_then(Value::as_str) != Some("status") {
                return Err(MixerError::msg(format!("réponse status inattendue: {resp}")));
            }
            let buses = resp
                .get("buses")
                .cloned()
                .unwrap_or(Value::Array(Vec::new()));
            serde_json::from_value(buses).map_err(|e| MixerError::msg(e.to_string()))
        })
    }

    fn bus_mut_request(&self, bus: usize, payload: Value) -> Result<(), MixerError> {
        self.with_conn(|conn| {
            let resp = conn.request(&payload)?;
            match resp.get("type").and_then(Value::as_str) {
                Some("ok") => Ok(()),
                Some("error") => Err(MixerError::Bus {
                    bus,
                    message: resp
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("erreur MixerCraft")
                        .to_string(),
                }),
                _ => Err(MixerError::Bus {
                    bus,
                    message: format!("réponse inattendue: {resp}"),
                }),
            }
        })
    }
}

impl MixerBackend for MixerCraftController {
    fn kind(&self) -> BackendKind {
        BackendKind::MixerCraft
    }

    fn try_connect(&self) -> Result<(), MixerError> {
        self.ensure_connected()?;
        let buses = self.status_buses()?;
        if buses.is_empty() {
            return Err(MixerError::msg("MixerCraft: aucun bus"));
        }
        if let Ok(mut cache) = self.bus_cache.lock() {
            *cache = buses
                .iter()
                .enumerate()
                .map(|(index, b)| BusInfo {
                    index,
                    id: if b.id.is_empty() {
                        format!("A{}", index + 1)
                    } else {
                        b.id.clone()
                    },
                    name: b.name.clone(),
                })
                .collect();
        }
        Ok(())
    }

    fn reconnect(&self) -> Result<(), MixerError> {
        self.shutdown();
        self.try_connect()
    }

    fn shutdown(&self) {
        if let Ok(mut guard) = self.conn.lock() {
            *guard = None;
        }
    }

    fn buses(&self) -> Result<Vec<BusInfo>, MixerError> {
        self.try_connect()?;
        self.bus_cache
            .lock()
            .map(|g| g.clone())
            .map_err(|_| MixerError::NotConnected)
    }

    fn get_gain(&self, bus: usize) -> Result<f32, MixerError> {
        let buses = self.status_buses()?;
        buses
            .get(bus)
            .map(|b| b.gain_db)
            .ok_or_else(|| MixerError::Bus {
                bus,
                message: "bus introuvable".into(),
            })
    }

    fn set_gain(&self, bus: usize, gain: f32) -> Result<(), MixerError> {
        let db = if gain <= GAIN_MIN {
            crate::mixer::SILENCE_DB
        } else {
            gain.clamp(GAIN_MIN, GAIN_MAX)
        };
        self.bus_mut_request(
            bus,
            json!({"type": "set_bus_gain", "bus": bus as u16, "db": db}),
        )
    }

    fn set_mute(&self, bus: usize, muted: bool) -> Result<(), MixerError> {
        // Évite un aller-retour si déjà dans l'état voulu.
        if let Ok(buses) = self.status_buses() {
            if buses.get(bus).map(|b| b.mute) == Some(muted) {
                return Ok(());
            }
        }
        self.bus_mut_request(
            bus,
            json!({"type": "set_bus_mute", "bus": bus as u16, "mute": muted}),
        )
    }

    fn flush(&self) -> Result<(), MixerError> {
        Ok(())
    }
}

impl PipeConn {
    fn request(&mut self, payload: &Value) -> Result<Value, MixerError> {
        let mut line = serde_json::to_string(payload).map_err(|e| MixerError::msg(e.to_string()))?;
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .map_err(|e| MixerError::msg(format!("écriture IPC: {e}")))?;
        self.writer
            .flush()
            .map_err(|e| MixerError::msg(format!("flush IPC: {e}")))?;
        let mut buf = String::new();
        let n = self
            .reader
            .read_line(&mut buf)
            .map_err(|e| MixerError::msg(format!("lecture IPC: {e}")))?;
        if n == 0 {
            return Err(MixerError::msg("MixerCraft IPC fermé"));
        }
        serde_json::from_str(buf.trim_end()).map_err(|e| MixerError::msg(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::MixerBackend;

    #[test]
    fn connect_and_read_buses_if_engine_running() {
        if !MixerCraftController::pipe_available() {
            return;
        }
        let mc = MixerCraftController::new();
        mc.try_connect().expect("connexion MixerCraft");
        let buses = mc.buses().expect("buses");
        assert!(!buses.is_empty());
        let gain = mc.get_gain(0).expect("gain bus 0");
        assert!(gain.is_finite());
    }
}

fn pipe_path() -> String {
    let user: String = std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    format!(r"\\.\pipe\mixercraft-engine-v1-{user}")
}
