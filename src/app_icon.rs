//! Icônes embarquées (noire / blanche) pour le tray et la fenêtre.

use crate::config::IconPreference;
use std::io::Cursor;
use tray_icon::Icon as TrayIconImage;
use winit::window::{Icon as WindowIcon, Window};

const ICON_BLACK: &[u8] = include_bytes!("../assets/icon.ico");
const ICON_WHITE: &[u8] = include_bytes!("../assets/iconblanc.ico");

pub struct RgbaIcon {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub fn decode(preference: IconPreference) -> Result<RgbaIcon, Box<dyn std::error::Error>> {
    let bytes = match preference {
        IconPreference::Black => ICON_BLACK,
        IconPreference::White => ICON_WHITE,
    };
    let dir = ico::IconDir::read(Cursor::new(bytes))?;
    let entry = dir
        .entries()
        .iter()
        .max_by_key(|e| e.width())
        .ok_or("fichier .ico vide")?;
    let image = entry.decode()?;
    Ok(RgbaIcon {
        rgba: image.rgba_data().to_vec(),
        width: image.width(),
        height: image.height(),
    })
}

pub fn tray_icon(preference: IconPreference) -> Result<TrayIconImage, Box<dyn std::error::Error>> {
    let decoded = decode(preference)?;
    Ok(TrayIconImage::from_rgba(
        decoded.rgba,
        decoded.width,
        decoded.height,
    )?)
}

pub fn window_icon(preference: IconPreference) -> Result<WindowIcon, Box<dyn std::error::Error>> {
    let decoded = decode(preference)?;
    Ok(WindowIcon::from_rgba(
        decoded.rgba,
        decoded.width,
        decoded.height,
    )?)
}

pub fn apply_window_icon(window: &Window, preference: IconPreference) {
    match window_icon(preference) {
        Ok(icon) => {
            window.set_window_icon(Some(icon.clone()));
            #[cfg(windows)]
            {
                use winit::platform::windows::WindowExtWindows;
                window.set_taskbar_icon(Some(icon));
            }
        }
        Err(e) => eprintln!("icône fenêtre: {e}"),
    }
}

pub fn apply_tray_icon(tray: &tray_icon::TrayIcon, preference: IconPreference) {
    match tray_icon(preference) {
        Ok(icon) => {
            if let Err(e) = tray.set_icon(Some(icon)) {
                eprintln!("icône tray: {e}");
            }
        }
        Err(e) => eprintln!("icône tray: {e}"),
    }
}
