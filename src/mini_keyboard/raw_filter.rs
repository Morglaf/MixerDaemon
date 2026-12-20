//! Filtre Raw Input : identifie le périphérique (VID/PID) qui envoie Mute/Vol.
//! - Ignore les hotkeys globaux du mini-clavier
//! - Mange les VK média OS du mini-clavier (volume Windows) via WH_KEYBOARD_LL
//! sans bloquer le clavier principal.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU16, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, RegisterRawInputDevices, HRAWINPUT, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RIDI_DEVICENAME, RID_INPUT, RIM_TYPEHID,
    RIM_TYPEKEYBOARD,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, CW_USEDEFAULT, HC_ACTION, HHOOK,
    HWND_MESSAGE, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT,
    WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

const MATCH_WINDOW_MS: u64 = 600;

static FILTER_ENABLED: AtomicBool = AtomicBool::new(false);
static TARGET_VID: AtomicU16 = AtomicU16::new(0);
static TARGET_PID: AtomicU16 = AtomicU16::new(0);
/// Deadline epoch-ms : pendant cette fenêtre on mange les VK Vol/Mute OS.
static SUPPRESS_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
static LL_HOOK: AtomicIsize = AtomicIsize::new(0);
static MUTE_HELD: AtomicBool = AtomicBool::new(false);
static MUTE_SWITCH_ENABLED: AtomicBool = AtomicBool::new(true);
static MUTE_SWITCH_CB: OnceLock<Mutex<Option<Box<dyn Fn() + Send + Sync>>>> = OnceLock::new();

const VK_VOLUME_MUTE: u16 = 0xAD;

/// Démarre le hook média (Mute avalé) même si le mini-clavier est désactivé.
pub fn start() {
    ensure_started();
}

/// Si vrai, un appui Mute (hors mini-clavier) déclenche le switch de bus.
pub fn set_mute_switch_enabled(enabled: bool) {
    MUTE_SWITCH_ENABLED.store(enabled, Ordering::SeqCst);
}

pub fn set_mute_switch_handler(handler: impl Fn() + Send + Sync + 'static) {
    let slot = MUTE_SWITCH_CB.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(Box::new(handler));
    }
}

/// Configure le filtre (vid/pid du mini-clavier). `enabled=false` désactive le filtrage.
pub fn configure(vid: u16, pid: u16, enabled: bool) {
    TARGET_VID.store(vid, Ordering::SeqCst);
    TARGET_PID.store(pid, Ordering::SeqCst);
    FILTER_ENABLED.store(enabled, Ordering::SeqCst);
    if !enabled {
        SUPPRESS_UNTIL_MS.store(0, Ordering::SeqCst);
    }
    if enabled {
        ensure_started();
    }
}

/// True si un Mute/Vol vient d'arriver depuis le mini-clavier (VID/PID / HID).
pub fn should_ignore_media_hotkey() -> bool {
    suppress_armed()
}

/// Arme la suppression OS (comme avant) : à appeler dès le report HID volume, avant le VK.
pub fn note_mini_keyboard_media() {
    if FILTER_ENABLED.load(Ordering::Relaxed) {
        SUPPRESS_UNTIL_MS.store(
            now_ms().saturating_add(MATCH_WINDOW_MS),
            Ordering::SeqCst,
        );
    }
}

fn suppress_armed() -> bool {
    if !FILTER_ENABLED.load(Ordering::Relaxed) {
        return false;
    }
    let until = SUPPRESS_UNTIL_MS.load(Ordering::SeqCst);
    until != 0 && now_ms() < until
}

fn ensure_started() {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::spawn(raw_input_thread);
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: Option<
        unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    >,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: HINSTANCE,
    h_icon: isize,
    h_cursor: isize,
    hbr_background: isize,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(lpwndclass: *const WndClassW) -> u16;
}

fn raw_input_thread() {
    unsafe {
        let class_name: Vec<u16> = "MixerDaemonRawFilter\0".encode_utf16().collect();
        let wc = WndClassW {
            style: 0,
            lpfn_wnd_proc: Some(wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: HINSTANCE::default(),
            h_icon: 0,
            h_cursor: 0,
            hbr_background: 0,
            lpsz_menu_name: std::ptr::null(),
            lpsz_class_name: class_name.as_ptr(),
        };
        if RegisterClassW(&wc) == 0 {
            eprintln!("raw_filter: RegisterClassW échoué");
            STARTED.store(false, Ordering::SeqCst);
            return;
        }

        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE::default(),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("raw_filter: CreateWindowExW échoué: {e}");
                STARTED.store(false, Ordering::SeqCst);
                return;
            }
        };

        let devices = [
            RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x06, // Keyboard
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
            RAWINPUTDEVICE {
                usUsagePage: 0x0C,
                usUsage: 0x01, // Consumer Control
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
        ];
        if let Err(e) =
            RegisterRawInputDevices(&devices, std::mem::size_of::<RAWINPUTDEVICE>() as u32)
        {
            eprintln!("raw_filter: RegisterRawInputDevices échoué: {e}");
            STARTED.store(false, Ordering::SeqCst);
            return;
        }

        // Hook LL sur ce thread (pompe GetMessage) : mange Mute/Vol du MK uniquement.
        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_hook_proc), None, 0) {
            Ok(hook) => {
                LL_HOOK.store(hook.0 as isize, Ordering::SeqCst);
                eprintln!("raw_filter: hook LL média MK actif");
            }
            Err(e) => eprintln!("raw_filter: SetWindowsHookExW échoué: {e}"),
        }

        eprintln!("raw_filter: écoute Raw Input par VID/PID démarrée");

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let hook_raw = LL_HOOK.swap(0, Ordering::SeqCst);
        if hook_raw != 0 {
            let _ = UnhookWindowsHookEx(HHOOK(hook_raw as _));
        }
    }
}

unsafe extern "system" fn ll_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let msg = wparam.0 as u32;
        if matches!(msg, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP) {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            const LLKHF_INJECTED: u32 = 0x0000_0010;
            let vk = kb.vkCode as u16;
            // Mute : toujours avalé (même injecté), sinon Windows mute le périphérique
            // et le switch de bus ne part pas.
            if vk == VK_VOLUME_MUTE {
                let down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
                if down {
                    let first = !MUTE_HELD.swap(true, Ordering::SeqCst);
                    if first
                        && MUTE_SWITCH_ENABLED.load(Ordering::Relaxed)
                        && !suppress_armed()
                    {
                        fire_mute_switch();
                    }
                } else {
                    MUTE_HELD.store(false, Ordering::SeqCst);
                }
                return LRESULT(1);
            }
            if FILTER_ENABLED.load(Ordering::Relaxed)
                && kb.flags.0 & LLKHF_INJECTED == 0
                && is_media_vk(vk)
                && suppress_armed()
            {
                // Empêche le volume Windows + les hotkeys globaux pour le mini-clavier.
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(ll_hook_handle(), code, wparam, lparam)
}

fn fire_mute_switch() {
    if let Some(slot) = MUTE_SWITCH_CB.get() {
        if let Ok(guard) = slot.lock() {
            if let Some(cb) = guard.as_ref() {
                cb();
            }
        }
    }
}

fn ll_hook_handle() -> Option<HHOOK> {
    let raw = LL_HOOK.load(Ordering::Relaxed);
    if raw == 0 {
        None
    } else {
        Some(HHOOK(raw as _))
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_INPUT {
        handle_wm_input(lparam);
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe fn handle_wm_input(lparam: LPARAM) {
    if !FILTER_ENABLED.load(Ordering::Relaxed) {
        return;
    }

    let hraw = HRAWINPUT(lparam.0 as _);
    let mut size = 0u32;
    let _ = GetRawInputData(
        hraw,
        RID_INPUT,
        None,
        &mut size,
        std::mem::size_of::<RAWINPUTHEADER>() as u32,
    );
    if size == 0 || size > 4096 {
        return;
    }

    let mut buf = vec![0u8; size as usize];
    let written = GetRawInputData(
        hraw,
        RID_INPUT,
        Some(buf.as_mut_ptr().cast()),
        &mut size,
        std::mem::size_of::<RAWINPUTHEADER>() as u32,
    );
    if written == u32::MAX || written == 0 {
        return;
    }

    let raw = &*(buf.as_ptr() as *const RAWINPUT);
    let Some((vid, pid)) = device_vid_pid(raw.header.hDevice) else {
        return;
    };
    if vid != TARGET_VID.load(Ordering::Relaxed) || pid != TARGET_PID.load(Ordering::Relaxed) {
        return;
    }

    if raw.header.dwType == RIM_TYPEKEYBOARD.0 {
        let vk = raw.data.keyboard.VKey;
        if is_media_vk(vk) {
            note_mini_keyboard_media();
        }
    } else if raw.header.dwType == RIM_TYPEHID.0 {
        // Consumer control (knob) du mini-clavier.
        note_mini_keyboard_media();
    }
}

unsafe fn device_vid_pid(device: windows::Win32::Foundation::HANDLE) -> Option<(u16, u16)> {
    if device.0.is_null() {
        return None;
    }
    let mut size = 0u32;
    let _ = GetRawInputDeviceInfoW(Some(device), RIDI_DEVICENAME, None, &mut size);
    if size == 0 || size > 1024 {
        return None;
    }
    let mut name_buf = vec![0u16; size as usize];
    let result = GetRawInputDeviceInfoW(
        Some(device),
        RIDI_DEVICENAME,
        Some(name_buf.as_mut_ptr().cast()),
        &mut size,
    );
    if result == u32::MAX {
        return None;
    }
    let name = String::from_utf16_lossy(&name_buf);
    parse_vid_pid_from_path(&name)
}

fn parse_vid_pid_from_path(name: &str) -> Option<(u16, u16)> {
    let upper = name.to_ascii_uppercase();
    let vid = extract_hex_after(&upper, "VID_")?;
    let pid = extract_hex_after(&upper, "PID_")?;
    Some((vid, pid))
}

fn extract_hex_after(s: &str, marker: &str) -> Option<u16> {
    let idx = s.find(marker)?;
    let start = idx + marker.len();
    let hex: String = s[start..]
        .chars()
        .take(4)
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    u16::from_str_radix(&hex, 16).ok()
}

fn is_media_vk(vk: u16) -> bool {
    matches!(vk, 0xAD | 0xAE | 0xAF | 0xB0 | 0xB1 | 0xB2 | 0xB3)
}
