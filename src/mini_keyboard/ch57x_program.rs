//! Reprogrammation ciblée du knob CH57x (1189:8890) via le protocole
//! de [ch57x-keyboard-tool](https://github.com/kriomant/ch57x-keyboard-tool) (MIT).
//!
//! Remplace Volume+/− par molette souris → plus de flash volume Windows.
//!
//! Chemin principal : écriture HID (hidapi) sur l'interface vendor — pas besoin d'USBDK.
//! Fallback : rusb (+ USBDK sous Windows si disponible).

use crate::mini_keyboard::hid::{self, HidDeviceInfo};
use rusb::{Context, Device, DeviceHandle, TransferType, UsbContext};
use std::ffi::CString;
use std::time::Duration;
use thiserror::Error;

const DEFAULT_VID: u16 = 0x1189;
const DEFAULT_PID: u16 = 0x8890;
const PREFERRED_ENDPOINT: u8 = 0x02;
const TIMEOUT: Duration = Duration::from_millis(300);
const LAYERS: u8 = 3;
const KNOBS: u8 = 3;

#[derive(Error, Debug)]
pub enum ProgramError {
    #[error("USB: {0}")]
    Usb(String),
    #[error("périphérique {vid:04X}:{pid:04X} introuvable — branche-le en USB")]
    NotFound { vid: u16, pid: u16 },
    #[error("aucune interface n'accepte l'écriture de config")]
    NoWritableInterface,
    #[error("écriture USB incomplète")]
    ShortWrite,
    #[error(
        "accès USB refusé. Ferme les autres apps qui utilisent le mini-clavier, \
         ou installe USBDK (https://github.com/daynix/UsbDk/releases) puis redémarre."
    )]
    AccessDenied,
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum KnobAction {
    Ccw = 0,
    Press = 1,
    Cw = 2,
}

/// Reprogramme tous les knobs (toutes les couches) en molette souris + clic molette.
pub fn remap_knobs_to_mouse_wheel(vid: u16, pid: u16) -> Result<(), ProgramError> {
    let vid = if vid == 0 { DEFAULT_VID } else { vid };
    let pid = if pid == 0 { DEFAULT_PID } else { pid };

    let mut output = Vec::new();
    for layer in 0..LAYERS {
        for knob in 0..KNOBS {
            bind_wheel(&mut output, layer, knob, KnobAction::Ccw, -1i8);
            bind_click_middle(&mut output, layer, knob, KnobAction::Press);
            bind_wheel(&mut output, layer, knob, KnobAction::Cw, 1i8);
        }
    }

    // 1) hidapi — marche sans USBDK sur Windows.
    match program_via_hidapi(vid, pid, &output) {
        Ok(()) => {
            eprintln!("ch57x: reprogrammation OK via hidapi");
            return Ok(());
        }
        Err(e) => eprintln!("ch57x: hidapi échoué ({e}), essai rusb…"),
    }

    // 2) rusb fallback.
    program_via_rusb(vid, pid, &output)
}

fn key_id(knob: u8, action: KnobAction) -> u8 {
    12 + 1 + 3 * knob + (action as u8)
}

fn push_msg(output: &mut Vec<u8>, msg: &[u8]) {
    let mut buf = [0u8; 64];
    buf[..msg.len()].copy_from_slice(msg);
    output.extend_from_slice(&buf);
}

fn bind_start(output: &mut Vec<u8>, layer: u8) {
    push_msg(output, &[0x03, 0xfe, layer + 1, 0x01, 0x01, 0, 0, 0, 0]);
}

fn bind_finish(output: &mut Vec<u8>) {
    push_msg(output, &[0x03, 0xaa, 0xaa, 0, 0, 0, 0, 0, 0]);
}

fn bind_wheel(output: &mut Vec<u8>, layer: u8, knob: u8, action: KnobAction, delta: i8) {
    let id = key_id(knob, action);
    let kind = ((layer + 1) << 4) | 0x03;
    bind_start(output, layer);
    push_msg(
        output,
        &[0x03, id, kind, 0, 0, 0, delta as u8, 0, 0],
    );
    bind_finish(output);
}

fn bind_click_middle(output: &mut Vec<u8>, layer: u8, knob: u8, action: KnobAction) {
    let id = key_id(knob, action);
    let kind = ((layer + 1) << 4) | 0x03;
    bind_start(output, layer);
    push_msg(output, &[0x03, id, kind, 0x04, 0, 0, 0, 0, 0]);
    bind_finish(output);
}

fn program_via_hidapi(vid: u16, pid: u16, data: &[u8]) -> Result<(), ProgramError> {
    let mut targets = hid::list_matching_devices(vid, pid);
    if targets.is_empty() {
        return Err(ProgramError::NotFound { vid, pid });
    }

    // Interface vendor (FF00) d'abord — c'est celle de config sur ces pads.
    targets.sort_by_key(|d| {
        let vendor = if d.is_vendor_interface() { 0 } else { 1 };
        let mi = if d.interface_number >= 0 {
            d.interface_number as u32
        } else {
            999
        };
        (vendor, mi)
    });

    let api = hidapi::HidApi::new().map_err(|e| ProgramError::Usb(e.to_string()))?;
    let mut last_err = None;

    for info in &targets {
        match try_hid_write(&api, info, data) {
            Ok(()) => return Ok(()),
            Err(e) => {
                eprintln!("ch57x: write HID échoué sur {} : {e}", info.label());
                last_err = Some(e);
            }
        }
    }

    Err(last_err.unwrap_or(ProgramError::NoWritableInterface))
}

fn try_hid_write(
    api: &hidapi::HidApi,
    info: &HidDeviceInfo,
    data: &[u8],
) -> Result<(), ProgramError> {
    let c_path = CString::new(info.path.as_str())
        .map_err(|e| ProgramError::Usb(e.to_string()))?;
    let device = api
        .open_path(&c_path)
        .map_err(|e| ProgramError::Usb(e.to_string()))?;

    // Paquet d'init (comme ch57x-keyboard-tool).
    write_hid_packet(&device, &[0u8; 64])?;
    std::thread::sleep(Duration::from_millis(20));

    for chunk in data.chunks(64) {
        write_hid_packet(&device, chunk)?;
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn write_hid_packet(device: &hidapi::HidDevice, packet: &[u8]) -> Result<(), ProgramError> {
    let mut buf = [0u8; 65];
    // Certains stacks Windows veulent un report-id leading 0 si déjà dans le payload.
    // On tente d'abord l'écriture directe 64 octets (report id = premier octet = 0x03).
    match device.write(packet) {
        Ok(n) if n == packet.len() || n == packet.len() + 1 => return Ok(()),
        Ok(_) => return Err(ProgramError::ShortWrite),
        Err(_) => {}
    }

    // Variante : préfixe 0x00 (report id explicite nul + payload).
    buf[1..1 + packet.len()].copy_from_slice(packet);
    match device.write(&buf[..1 + packet.len()]) {
        Ok(n) if n > 0 => Ok(()),
        Ok(_) => Err(ProgramError::ShortWrite),
        Err(e) => {
            let msg = e.to_string().to_ascii_lowercase();
            if msg.contains("access") || msg.contains("denied") || msg.contains("busy") {
                Err(ProgramError::AccessDenied)
            } else {
                Err(ProgramError::Usb(e.to_string()))
            }
        }
    }
}

fn program_via_rusb(vid: u16, pid: u16, data: &[u8]) -> Result<(), ProgramError> {
    let (handle, endpoint) = open_programmer_rusb(vid, pid)?;
    write_rusb_chunks(&handle, endpoint, &[0u8; 64])?;
    write_rusb_chunks(&handle, endpoint, data)?;
    eprintln!("ch57x: reprogrammation OK via rusb");
    Ok(())
}

fn open_programmer_rusb(vid: u16, pid: u16) -> Result<(DeviceHandle<Context>, u8), ProgramError> {
    // Essaie USBDK puis backend par défaut.
    let contexts: Vec<Result<Context, rusb::Error>> = {
        #[cfg(windows)]
        {
            vec![
                Context::with_options(&[rusb::UsbOption::use_usbdk()]),
                Context::new(),
            ]
        }
        #[cfg(not(windows))]
        {
            vec![Context::new()]
        }
    };

    let mut last = ProgramError::NotFound { vid, pid };
    for ctx in contexts.into_iter().flatten() {
        match open_with_context(&ctx, vid, pid) {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn open_with_context(
    ctx: &Context,
    vid: u16,
    pid: u16,
) -> Result<(DeviceHandle<Context>, u8), ProgramError> {
    let mut match_dev: Option<Device<Context>> = None;
    for device in ctx
        .devices()
        .map_err(|e| map_rusb(e))?
        .iter()
    {
        let desc = match device.device_descriptor() {
            Ok(d) => d,
            Err(_) => continue,
        };
        if desc.vendor_id() == vid && desc.product_id() == pid {
            match_dev = Some(device);
            break;
        }
    }
    let device = match_dev.ok_or(ProgramError::NotFound { vid, pid })?;
    let (intf_num, endpoint) = find_program_endpoint(&device)?;
    let handle = device.open().map_err(map_rusb)?;
    let _ = handle.set_auto_detach_kernel_driver(true);
    handle.claim_interface(intf_num).map_err(map_rusb)?;
    Ok((handle, endpoint))
}

fn map_rusb(e: rusb::Error) -> ProgramError {
    match e {
        rusb::Error::Access | rusb::Error::NotSupported | rusb::Error::NotFound => {
            ProgramError::AccessDenied
        }
        other => ProgramError::Usb(other.to_string()),
    }
}

fn find_program_endpoint(device: &Device<Context>) -> Result<(u8, u8), ProgramError> {
    let conf = device.config_descriptor(0).map_err(map_rusb)?;

    // Aligné sur ch57x-keyboard-tool : adresse 0x02 + HID vendor (03/00/00).
    for iface in conf.interfaces() {
        for desc in iface.descriptors() {
            if desc.class_code() != 0x03
                || desc.sub_class_code() != 0x00
                || desc.protocol_code() != 0x00
            {
                continue;
            }
            if let Some(ep) = desc.endpoint_descriptors().find(|ep| {
                ep.transfer_type() == TransferType::Interrupt && ep.address() == PREFERRED_ENDPOINT
            }) {
                return Ok((desc.interface_number(), ep.address()));
            }
        }
    }

    // Fallback : premier interrupt OUT HID vendor.
    for iface in conf.interfaces() {
        for desc in iface.descriptors() {
            if desc.class_code() != 0x03 {
                continue;
            }
            if let Some(ep) = desc.endpoint_descriptors().find(|ep| {
                ep.transfer_type() == TransferType::Interrupt
                    && ep.direction() == rusb::Direction::Out
            }) {
                return Ok((desc.interface_number(), ep.address()));
            }
        }
    }

    Err(ProgramError::NoWritableInterface)
}

fn write_rusb_chunks(
    handle: &DeviceHandle<Context>,
    endpoint: u8,
    data: &[u8],
) -> Result<(), ProgramError> {
    for chunk in data.chunks(64) {
        let written = handle
            .write_interrupt(endpoint, chunk, TIMEOUT)
            .map_err(map_rusb)?;
        if written != chunk.len() {
            return Err(ProgramError::ShortWrite);
        }
    }
    Ok(())
}
