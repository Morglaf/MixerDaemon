#![windows_subsystem = "windows"]

mod actions;
mod actions_exec;
mod app_icon;
mod app_watcher;
mod config;
mod gui;
mod hotkeys;
mod i18n;
mod mini_keyboard;
mod mixer;
mod mixercraft;
mod scene_manager;
mod scenes;
mod tray;
mod tray_mini_keyboard;
mod tray_scenes;
mod vm;
mod win_volume;

use app_watcher::{AppWatcher, ForegroundInfo};
use config::{BackendPreference, Config};
use global_hotkey::GlobalHotKeyEvent;
use gui::{create_config_window, ConfigGui, GuiCommand};
use hotkeys::{HotkeyAction, HotkeyRegistry};
use mini_keyboard::notify::{show_error_toast, show_info_toast, show_scene_toast};
use mini_keyboard::{raw_filter, MiniKeyboardEvent, MiniKeyboardListener};
use mixer::{scalar_to_db, MixerHub};
use scene_manager::SceneManager;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tray::{
    command_from_menu_id, refresh_menu, refresh_tooltip_only, TrayCommand, TrayHandle,
};
use tray_mini_keyboard::MiniKeyboardTrayCommand;
use tray_scenes::SceneTrayCommand;
use win_volume::{WinVolumeEvent, WinVolumeSync};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

#[derive(Debug)]
pub enum UserEvent {
    Tray(tray_icon::TrayIconEvent),
    Menu(tray_icon::menu::MenuEvent),
    Hotkey(GlobalHotKeyEvent),
    MiniKeyboard(MiniKeyboardEvent),
    ForegroundApp(ForegroundInfo),
    /// Connexion mixer OK (travail déjà fait hors thread UI).
    MixerReady,
    MixerError(String),
    /// Config mutée par un worker (hotkey / menu).
    ConfigSynced {
        config: Config,
        rebuild_menu: bool,
    },
    /// Tooltip cache rafraîchi, pas de changement de config.
    MixerUiRefresh,
    /// Liste HID mise à jour — reconstruire le menu tray.
    TrayMenuRefresh,
    /// Fin de reprogrammation du knob CH57x.
    FixKnobDone(Result<(), String>),
    /// Volume Windows modifié par l'utilisateur (scalaire 0..1).
    WindowsVolume(f32),
    /// Mute média avalé : switch de bus.
    BusSwitch,
    /// Le périphérique de lecture par défaut a changé.
    DefaultDeviceChanged,
    /// Recopier un gain de bus (dB) vers le curseur Windows.
    MirrorWindows(f32),
}

const SWITCH_DEBOUNCE: Duration = Duration::from_millis(300);

struct App {
    config: Config,
    mixer: Arc<MixerHub>,
    hotkeys: HotkeyRegistry,
    tray: Option<TrayHandle>,
    window: Option<Arc<Window>>,
    gui: Option<ConfigGui>,
    event_proxy: EventLoopProxy<UserEvent>,
    last_switch: Option<Instant>,
    scene_manager: SceneManager,
    mini_keyboard: Option<MiniKeyboardListener>,
    app_watcher: Option<AppWatcher>,
    win_volume: Option<WinVolumeSync>,
    shared_config: Arc<Mutex<Config>>,
    last_applied_db: Arc<Mutex<Option<f32>>>,
}

impl App {
    fn dispatch_hotkey_action(&mut self, action: HotkeyAction) {
        if action == HotkeyAction::Switch {
            let now = Instant::now();
            if let Some(last) = self.last_switch {
                if now.duration_since(last) < SWITCH_DEBOUNCE {
                    return;
                }
            }
            self.last_switch = Some(now);
        }
        self.spawn_mixer_hotkey(action);
    }

    fn restart_mini_keyboard(&mut self) {
        if let Some(mut listener) = self.mini_keyboard.take() {
            listener.stop();
        }

        let mk = &self.config.mini_keyboard;
        raw_filter::configure(mk.device.vid, mk.device.pid, mk.enabled);

        if !mk.enabled {
            return;
        }

        match MiniKeyboardListener::start(
            mk.clone(),
            self.scene_manager.shared(),
            self.event_proxy.clone(),
        ) {
            Ok(listener) => self.mini_keyboard = Some(listener),
            Err(e) => eprintln!("mini-clavier: {e}"),
        }
    }

    /// Stoppe le listener HID, reprogramme le knob en molette, puis relance.
    fn spawn_fix_knob(&mut self) {
        if let Some(mut listener) = self.mini_keyboard.take() {
            listener.stop();
        }
        show_info_toast(&i18n::t("toast.knob_start"));
        let vid = self.config.mini_keyboard.device.vid;
        let pid = self.config.mini_keyboard.device.pid;
        let proxy = self.event_proxy.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(400));
            let result = mini_keyboard::ch57x_program::remap_knobs_to_mouse_wheel(vid, pid)
                .map_err(|e| e.to_string());
            let _ = proxy.send_event(UserEvent::FixKnobDone(result));
        });
    }

    fn restart_app_watcher(&mut self) {
        if let Some(mut watcher) = self.app_watcher.take() {
            watcher.stop();
        }
        let proxy = self.event_proxy.clone();
        self.app_watcher = Some(AppWatcher::start(
            self.config.scenes.auto_switch,
            move |info| {
                let _ = proxy.send_event(UserEvent::ForegroundApp(info));
            },
        ));
    }

    fn sync_scenes_to_manager(&mut self) {
        self.scene_manager.sync_from_config(&self.config.scenes);
    }

    fn store_shared_config(&self) {
        if let Ok(mut guard) = self.shared_config.lock() {
            *guard = self.config.clone();
        }
    }

    fn activate_scene(&mut self, scene_id: &str, show_toast: bool) {
        if !self.config.scenes.activate(scene_id) {
            return;
        }
        self.sync_scenes_to_manager();
        let _ = self.config.save();
        self.store_shared_config();
        if show_toast {
            show_scene_toast(self.config.scenes.active_scene_name());
        }
        self.refresh_tray_menu();
    }

    fn apply_auto_scene(&mut self, info: &ForegroundInfo) {
        if !self.config.scenes.auto_switch {
            return;
        }
        let matched = self
            .config
            .scenes
            .match_foreground(&info.process_exe, &info.window_title);
        let target = matched.unwrap_or_else(|| self.config.scenes.default_scene_id.clone());
        if target != self.config.scenes.active_id {
            self.activate_scene(&target, true);
        }
    }

    fn refresh_tooltip(&self) {
        if let Some(tray) = &self.tray {
            refresh_tooltip_only(&tray.tray, &self.mixer, &self.config);
        }
    }

    fn refresh_tray_menu(&self) {
        if let Some(tray) = &self.tray {
            refresh_tooltip_only(&tray.tray, &self.mixer, &self.config);
            refresh_menu(&tray.tray, &self.config, &self.mixer);
        }
    }

    fn save_config_from_gui(&mut self) {
        self.config.clamp_values();
        i18n::set_language(self.config.language);
        if let Some(window) = &self.window {
            window.set_title(&i18n::t("app.window_title"));
            app_icon::apply_window_icon(window, self.config.icon);
        }
        if let Some(tray) = &self.tray {
            app_icon::apply_tray_icon(&tray.tray, self.config.icon);
        }
        if let Err(e) = self.hotkeys.reregister(&self.config) {
            show_error_toast(&e.to_string());
        }
        raw_filter::set_mute_switch_enabled(hotkeys::is_media_mute(&self.config.hotkeys.switch));
        if self.mixer.preference() != self.config.backend {
            self.spawn_mixer_menu_bus(BusMenuOp::SetBackend(self.config.backend));
        } else {
            self.spawn_apply_gui_mixer();
        }
        if let Some(sync) = &self.win_volume {
            sync.set_volume_map(self.config.volume_map());
        }
        self.sync_scenes_to_manager();
        let _ = self.config.save();
        self.store_shared_config();
        self.restart_app_watcher();
        self.restart_mini_keyboard();
        self.refresh_tray_menu();
        self.mirror_active_bus_to_windows();
    }

    fn spawn_apply_gui_mixer(&self) {
        let mixer = self.mixer.clone();
        let config = self.config.clone();
        let last = self.last_applied_db.clone();
        let proxy = self.event_proxy.clone();
        thread::spawn(move || {
            if mixer.try_connect().is_err() {
                return;
            }
            if let Err(e) = actions::apply_active_bus(&mixer, &config) {
                let _ = proxy.send_event(UserEvent::MixerError(format!("{e}")));
                return;
            }
            mixer.refresh_tooltip_cache(&config);
            if let Ok(gain) = mixer.get_gain(config.active_bus) {
                if let Ok(mut g) = last.lock() {
                    *g = Some(gain);
                }
                let _ = proxy.send_event(UserEvent::MirrorWindows(gain));
            }
            let _ = proxy.send_event(UserEvent::MixerUiRefresh);
        });
    }

    fn handle_gui_commands(&mut self, commands: Vec<GuiCommand>) {
        for cmd in commands {
            match cmd {
                GuiCommand::Reconnect => {
                    self.spawn_mixer_menu_bus(BusMenuOp::Reconnect);
                }
                GuiCommand::SetBackend(pref) => {
                    self.config.backend = pref;
                    let _ = self.config.save();
                    self.store_shared_config();
                    self.spawn_mixer_menu_bus(BusMenuOp::SetBackend(pref));
                }
                GuiCommand::SetActiveBus(bus) => {
                    self.config.set_active_bus(bus);
                    self.spawn_apply_gui_mixer();
                }
                GuiCommand::ToggleSwitchBus(bus) => {
                    // La GUI a déjà mis à jour `switch_buses`.
                    debug_assert!(bus < crate::config::MAX_BUS_COUNT);
                    self.spawn_apply_gui_mixer();
                }
                GuiCommand::RefreshDevices => {
                    show_info_toast(&i18n::t("toast.search_devices"));
                    self.spawn_device_list_refresh();
                }
                GuiCommand::FixKnob => {
                    self.spawn_fix_knob();
                }
            }
        }
    }

    fn ensure_gui(&mut self) -> bool {
        if self.gui.is_some() {
            return true;
        }
        let Some(window) = self.window.as_ref() else {
            return false;
        };
        match ConfigGui::new(window, &self.config) {
            Ok(gui) => {
                self.gui = Some(gui);
                true
            }
            Err(e) => {
                show_error_toast(&i18n::tf("toast.config_window", &[("error", &e)]));
                false
            }
        }
    }

    fn on_mixer_ready(&mut self) {
        let kind = self
            .mixer
            .active_kind()
            .map(|k| k.label())
            .unwrap_or("Mixer");
        show_info_toast(&i18n::tf("toast.connected", &[("kind", kind)]));
        self.refresh_tooltip();
        self.mirror_active_bus_to_windows();
    }

    fn spawn_device_list_refresh(&self) {
        let vid = self.config.mini_keyboard.device.vid;
        let pid = self.config.mini_keyboard.device.pid;
        let proxy = self.event_proxy.clone();
        tray_mini_keyboard::refresh_devices_async(vid, pid, move || {
            let _ = proxy.send_event(UserEvent::TrayMenuRefresh);
        });
    }

    fn current_shared_config(&self) -> Config {
        self.shared_config
            .lock()
            .ok()
            .map(|g| g.clone())
            .unwrap_or_else(|| self.config.clone())
    }

    fn mirror_active_bus_to_windows(&self) {
        let mixer = self.mixer.clone();
        let config = self.current_shared_config();
        let last = self.last_applied_db.clone();
        let proxy = self.event_proxy.clone();
        thread::spawn(move || {
            if mixer.try_connect().is_err() {
                return;
            }
            if let Ok(gain) = mixer.get_gain(config.active_bus) {
                if let Ok(mut g) = last.lock() {
                    *g = Some(gain);
                }
                let _ = proxy.send_event(UserEvent::MirrorWindows(gain));
            }
        });
    }

    fn spawn_windows_volume(&self, scalar: f32) {
        let mixer = self.mixer.clone();
        let config = self.current_shared_config();
        let last = self.last_applied_db.clone();
        let shared = self.shared_config.clone();
        let proxy = self.event_proxy.clone();
        thread::spawn(move || {
            if let Err(e) = mixer.try_connect() {
                eprintln!("volume Windows ignoré (mixer pas prêt): {e}");
                return;
            }
            let config = shared
                .lock()
                .ok()
                .map(|g| g.clone())
                .unwrap_or(config);
            let db = scalar_to_db(scalar, config.volume_map());
            match actions::apply_windows_gain(&mixer, &config, db) {
                Ok(()) => {
                    if let Ok(mut g) = last.lock() {
                        *g = Some(db);
                    }
                    mixer.refresh_tooltip_cache(&config);
                    let _ = proxy.send_event(UserEvent::MixerUiRefresh);
                }
                Err(e) => {
                    let _ = proxy.send_event(UserEvent::MixerError(format!("volume Windows: {e}")));
                }
            }
        });
    }

    fn spawn_mixer_hotkey(&self, action: HotkeyAction) {
        let mixer = self.mixer.clone();
        let mut config = self.config.clone();
        let proxy = self.event_proxy.clone();
        let last = self.last_applied_db.clone();
        thread::spawn(move || {
            if let Err(e) = mixer.try_connect() {
                eprintln!("hotkey ignoré (mixer pas prêt): {e}");
                return;
            }
            let result = match action {
                HotkeyAction::Switch => actions::switch_next(&mixer, &mut config).map(|_| None),
                HotkeyAction::VolumeUp => {
                    actions::adjust_volume(&mixer, &config, 1.0).map(Some)
                }
                HotkeyAction::VolumeDown => {
                    actions::adjust_volume(&mixer, &config, -1.0).map(Some)
                }
            };
            match result {
                Ok(maybe_gain) => {
                    mixer.refresh_tooltip_cache(&config);
                    if action == HotkeyAction::Switch {
                        if let Ok(gain) = mixer.get_gain(config.active_bus) {
                            if let Ok(mut g) = last.lock() {
                                *g = Some(gain);
                            }
                            let _ = proxy.send_event(UserEvent::MirrorWindows(gain));
                        }
                        let _ = proxy.send_event(UserEvent::ConfigSynced {
                            config,
                            rebuild_menu: true,
                        });
                    } else {
                        if let Some(gain) = maybe_gain {
                            if let Ok(mut g) = last.lock() {
                                *g = Some(gain);
                            }
                            let _ = proxy.send_event(UserEvent::MirrorWindows(gain));
                        }
                        let _ = proxy.send_event(UserEvent::MixerUiRefresh);
                    }
                }
                Err(e) => {
                    let _ = proxy.send_event(UserEvent::MixerError(format!("action hotkey: {e}")));
                }
            }
        });
    }

    fn spawn_mixer_menu_bus(&self, kind: BusMenuOp) {
        let mixer = self.mixer.clone();
        let mut config = self.config.clone();
        let proxy = self.event_proxy.clone();
        let last = self.last_applied_db.clone();
        thread::spawn(move || {
            let result = match kind {
                BusMenuOp::Reconnect => mixer
                    .reconnect()
                    .and_then(|_| {
                        let _ = mixer.sanitize_config_buses(&mut config);
                        actions::apply_active_bus(&mixer, &config)
                    })
                    .map(|_| true),
                BusMenuOp::SetActive(bus) => {
                    actions::set_active_bus(&mixer, &mut config, bus).map(|_| true)
                }
                BusMenuOp::ToggleSwitch(bus) => actions::toggle_switch_bus(&mixer, &mut config, bus),
                BusMenuOp::SetBackend(pref) => {
                    config.backend = pref;
                    mixer.set_preference(pref);
                    mixer
                        .try_connect()
                        .and_then(|_| {
                            let _ = mixer.sanitize_config_buses(&mut config);
                            let _ = config.save();
                            actions::apply_active_bus(&mixer, &config)
                        })
                        .map(|_| true)
                }
            };
            match result {
                Ok(true) => {
                    mixer.refresh_tooltip_cache(&config);
                    if matches!(kind, BusMenuOp::Reconnect | BusMenuOp::SetBackend(_)) {
                        let label = mixer
                            .active_kind()
                            .map(|k| k.label())
                            .unwrap_or("Mixer");
                        show_info_toast(&i18n::tf("toast.reconnected", &[("kind", label)]));
                    }
                    if let Ok(gain) = mixer.get_gain(config.active_bus) {
                        if let Ok(mut g) = last.lock() {
                            *g = Some(gain);
                        }
                        let _ = proxy.send_event(UserEvent::MirrorWindows(gain));
                    }
                    let _ = proxy.send_event(UserEvent::ConfigSynced {
                        config,
                        rebuild_menu: true,
                    });
                }
                Ok(false) => {
                    let _ = proxy.send_event(UserEvent::MixerError(i18n::t("toast.min_buses")));
                }
                Err(e) => {
                    let _ = proxy.send_event(UserEvent::MixerError(format!("{e}")));
                }
            }
        });
    }
}

#[derive(Clone, Copy)]
enum BusMenuOp {
    Reconnect,
    SetActive(usize),
    ToggleSwitch(usize),
    SetBackend(BackendPreference),
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.tray.is_some() {
            return;
        }

        let window = create_config_window(event_loop);
        app_icon::apply_window_icon(&window, self.config.icon);

        let proxy = self.event_proxy.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event| {
            let _ = proxy.send_event(UserEvent::Hotkey(event));
        }));

        let tray = tray::build_tray(&self.config, &self.mixer, self.event_proxy.clone())
            .expect("icône tray");

        self.tray = Some(tray);
        self.window = Some(window);
        self.sync_scenes_to_manager();
        raw_filter::start();
        raw_filter::set_mute_switch_enabled(hotkeys::is_media_mute(&self.config.hotkeys.switch));
        let proxy_mute = self.event_proxy.clone();
        raw_filter::set_mute_switch_handler(move || {
            let _ = proxy_mute.send_event(UserEvent::BusSwitch);
        });
        self.restart_mini_keyboard();
        self.restart_app_watcher();
        self.spawn_device_list_refresh();
        spawn_mixer_connect_retry(
            self.mixer.clone(),
            self.config.clone(),
            self.event_proxy.clone(),
        );
        spawn_mixer_gain_poll(
            self.mixer.clone(),
            self.shared_config.clone(),
            self.last_applied_db.clone(),
            self.event_proxy.clone(),
        );

        let proxy_vol = self.event_proxy.clone();
        self.win_volume = Some(WinVolumeSync::start(self.config.volume_map(), move |event| match event {
            WinVolumeEvent::UserScalar(scalar) => {
                let _ = proxy_vol.send_event(UserEvent::WindowsVolume(scalar));
            }
            WinVolumeEvent::DefaultDeviceChanged => {
                let _ = proxy_vol.send_event(UserEvent::DefaultDeviceChanged);
            }
        }));
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Hotkey(hotkey_event) => {
                if let Some(action) = self.hotkeys.action_for_event(&hotkey_event) {
                    if matches!(
                        action,
                        HotkeyAction::Switch | HotkeyAction::VolumeUp | HotkeyAction::VolumeDown
                    ) && raw_filter::should_ignore_media_hotkey()
                    {
                        return;
                    }
                    self.dispatch_hotkey_action(action);
                }
            }
            UserEvent::BusSwitch => {
                if raw_filter::should_ignore_media_hotkey() {
                    return;
                }
                self.dispatch_hotkey_action(HotkeyAction::Switch);
            }
            UserEvent::WindowsVolume(scalar) => {
                self.spawn_windows_volume(scalar);
            }
            UserEvent::DefaultDeviceChanged => {
                self.mirror_active_bus_to_windows();
            }
            UserEvent::MirrorWindows(db) => {
                if let Some(sync) = &self.win_volume {
                    sync.mirror_db(db);
                }
            }
            UserEvent::Menu(menu_event) => {
                if let Some(cmd) = command_from_menu_id(&menu_event.id, &self.config, &self.mixer) {
                    match cmd {
                        TrayCommand::Quit => {
                            let _ = self.config.save();
                            if let Some(mut listener) = self.mini_keyboard.take() {
                                listener.stop();
                            }
                            raw_filter::configure(0, 0, false);
                            if let Some(mut watcher) = self.app_watcher.take() {
                                watcher.stop();
                            }
                            if let Some(mut sync) = self.win_volume.take() {
                                sync.stop();
                            }
                            self.mixer.shutdown();
                            event_loop.exit();
                        }
                        TrayCommand::Reconnect => {
                            self.spawn_mixer_menu_bus(BusMenuOp::Reconnect);
                        }
                        TrayCommand::SetActiveBus(bus) => {
                            self.spawn_mixer_menu_bus(BusMenuOp::SetActive(bus));
                        }
                        TrayCommand::ToggleSwitchBus(bus) => {
                            self.spawn_mixer_menu_bus(BusMenuOp::ToggleSwitch(bus));
                        }
                        TrayCommand::SetIncrement(inc) => {
                            self.config.volume_increment = inc;
                            let _ = self.config.save();
                            self.store_shared_config();
                            self.refresh_tray_menu();
                        }
                        TrayCommand::SetBackend(pref) => {
                            self.config.backend = pref;
                            let _ = self.config.save();
                            self.store_shared_config();
                            self.spawn_mixer_menu_bus(BusMenuOp::SetBackend(pref));
                        }
                        TrayCommand::MiniKeyboard(mk_cmd) => {
                            handle_mini_keyboard_tray(self, mk_cmd);
                        }
                        TrayCommand::Scene(scene_cmd) => {
                            handle_scene_tray(self, scene_cmd);
                        }
                    }
                }
            }
            UserEvent::MiniKeyboard(mk_event) => match mk_event {
                MiniKeyboardEvent::SceneChanged {
                    scene_id,
                    scene_name: _,
                } => {
                    self.config.scenes.active_id = scene_id;
                    let _ = self.config.save();
                    self.store_shared_config();
                    self.refresh_tray_menu();
                }
                MiniKeyboardEvent::ActionError(msg) => {
                    eprintln!("mini-clavier action: {msg}");
                }
                MiniKeyboardEvent::DeviceConnected(label) => {
                    eprintln!("mini-clavier connecté: {label}");
                    self.refresh_tooltip();
                }
                MiniKeyboardEvent::DeviceDisconnected => {
                    eprintln!("mini-clavier déconnecté, retry...");
                }
                MiniKeyboardEvent::Error(msg) => {
                    eprintln!("mini-clavier: {msg}");
                }
            },
            UserEvent::ForegroundApp(info) => {
                self.apply_auto_scene(&info);
            }
            UserEvent::MixerReady => {
                self.on_mixer_ready();
            }
            UserEvent::MixerError(msg) => {
                eprintln!("{msg}");
                show_error_toast(&msg);
            }
            UserEvent::ConfigSynced {
                config,
                rebuild_menu,
            } => {
                self.config = config;
                self.store_shared_config();
                self.sync_scenes_to_manager();
                if rebuild_menu {
                    self.refresh_tray_menu();
                } else {
                    self.refresh_tooltip();
                }
            }
            UserEvent::MixerUiRefresh => {
                self.refresh_tooltip();
            }
            UserEvent::TrayMenuRefresh => {
                self.refresh_tray_menu();
            }
            UserEvent::FixKnobDone(result) => {
                match result {
                    Ok(()) => {
                        show_info_toast(&i18n::t("toast.knob_ok"));
                    }
                    Err(e) => {
                        show_error_toast(&i18n::tf("toast.knob_err", &[("error", &e)]));
                    }
                }
                self.restart_mini_keyboard();
                self.spawn_device_list_refresh();
            }
            UserEvent::Tray(_) => {}
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        if window.id() != window_id {
            return;
        }

        if let Some(gui) = self.gui.as_mut() {
            if let WindowEvent::KeyboardInput { event, .. } = &event {
                if gui.on_winit_key(event) {
                    return;
                }
            }
            let response = gui.handle_window_event(window, &event);
            if response.consumed {
                return;
            }
        }

        match event {
            WindowEvent::CloseRequested => {
                if let Some(gui) = self.gui.as_mut() {
                    gui.hide(window);
                }
            }
            WindowEvent::RedrawRequested => {
                if self.gui.is_some() {
                    let view = gui::gui_view(&self.mixer, &self.config);
                    if let Some(gui) = self.gui.as_mut() {
                        gui.render(window, &mut self.config, view);
                    }
                    let commands = self
                        .gui
                        .as_mut()
                        .map(|gui| gui.take_commands())
                        .unwrap_or_default();
                    self.handle_gui_commands(commands);
                    if self.gui.as_mut().map(|gui| gui.take_pending_save()).unwrap_or(false) {
                        self.save_config_from_gui();
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(gui) = self.gui.as_mut() {
                    gui.on_resize(size.width, size.height);
                }
            }
            _ => {}
        }

        let _ = event_loop;
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {}
}

fn handle_mini_keyboard_tray(app: &mut App, cmd: MiniKeyboardTrayCommand) {
    match cmd {
        MiniKeyboardTrayCommand::ToggleEnabled => {
            app.config.mini_keyboard.enabled = !app.config.mini_keyboard.enabled;
            let _ = app.config.save();
            app.store_shared_config();
            app.restart_mini_keyboard();
            app.refresh_tray_menu();
            if app.config.mini_keyboard.enabled {
                app.spawn_device_list_refresh();
            }
        }
        MiniKeyboardTrayCommand::RefreshDevices => {
            show_info_toast(&i18n::t("toast.search_devices"));
            app.spawn_device_list_refresh();
        }
        MiniKeyboardTrayCommand::FixKnob => {
            app.spawn_fix_knob();
        }
        MiniKeyboardTrayCommand::SelectDevice { path, vid, pid } => {
            app.config.mini_keyboard.device.path = path;
            app.config.mini_keyboard.device.vid = vid;
            app.config.mini_keyboard.device.pid = pid;
            let _ = app.config.save();
            app.store_shared_config();
            app.restart_mini_keyboard();
            app.refresh_tray_menu();
        }
    }
}

fn handle_scene_tray(app: &mut App, cmd: SceneTrayCommand) {
    match cmd {
        SceneTrayCommand::ActivateScene(id) => {
            app.activate_scene(&id, true);
        }
        SceneTrayCommand::OpenConfig => {
            if !app.ensure_gui() {
                return;
            }
            if let (Some(window), Some(gui)) = (&app.window, &mut app.gui) {
                gui.show(window);
            }
        }
        SceneTrayCommand::ToggleAutoSwitch => {
            app.config.scenes.auto_switch = !app.config.scenes.auto_switch;
            let _ = app.config.save();
            app.store_shared_config();
            app.restart_app_watcher();
            app.refresh_tray_menu();
        }
    }
}

fn try_sync_mixer(mixer: &Arc<MixerHub>, config: &mut Config) -> Result<(), mixer::MixerError> {
    mixer.try_connect()?;
    if mixer.sanitize_config_buses(config) {
        let _ = config.save();
    }
    actions::apply_active_bus(mixer, config)
}

fn spawn_mixer_connect_retry(
    mixer: Arc<MixerHub>,
    mut config: Config,
    proxy: EventLoopProxy<UserEvent>,
) {
    thread::spawn(move || {
        let mut delay = Duration::ZERO;
        let max_delay = Duration::from_secs(5);
        let mut waiting_toast = false;
        loop {
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            if try_sync_mixer(&mixer, &mut config).is_ok() {
                mixer.refresh_tooltip_cache(&config);
                let _ = proxy.send_event(UserEvent::ConfigSynced {
                    config: config.clone(),
                    rebuild_menu: true,
                });
                let _ = proxy.send_event(UserEvent::MixerReady);
                break;
            }
            if !waiting_toast {
                show_info_toast(&i18n::t("toast.waiting_mixer"));
                waiting_toast = true;
            }
            delay = if delay.is_zero() {
                Duration::from_millis(500)
            } else {
                (delay * 2).min(max_delay)
            };
        }
    });
}

/// Si le fader bouge dans Voicemeeter / MixerCraft, recopier vers Windows.
fn spawn_mixer_gain_poll(
    mixer: Arc<MixerHub>,
    config: Arc<Mutex<Config>>,
    last_applied: Arc<Mutex<Option<f32>>>,
    proxy: EventLoopProxy<UserEvent>,
) {
    thread::spawn(move || loop {
        thread::sleep(Duration::from_millis(400));
        let cfg = match config.lock() {
            Ok(g) => g.clone(),
            Err(_) => continue,
        };
        if mixer.try_connect().is_err() {
            continue;
        }
        let Ok(gain) = mixer.get_gain(cfg.active_bus) else {
            continue;
        };
        let changed = last_applied
            .lock()
            .ok()
            .map(|g| g.map(|prev| (prev - gain).abs() > 0.15).unwrap_or(true))
            .unwrap_or(false);
        if changed {
            if let Ok(mut g) = last_applied.lock() {
                *g = Some(gain);
            }
            mixer.refresh_tooltip_cache(&cfg);
            let _ = proxy.send_event(UserEvent::MirrorWindows(gain));
            let _ = proxy.send_event(UserEvent::MixerUiRefresh);
        }
    });
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load()?;
    i18n::init(config.language);
    let mixer = MixerHub::new(config.backend);
    let hotkeys = HotkeyRegistry::register(&config)?;
    let scene_manager = SceneManager::new(&config.scenes);
    let shared_config = Arc::new(Mutex::new(config.clone()));

    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let event_proxy = event_loop.create_proxy();

    let mut app = App {
        config,
        mixer,
        hotkeys,
        tray: None,
        window: None,
        gui: None,
        event_proxy,
        last_switch: None,
        scene_manager,
        mini_keyboard: None,
        app_watcher: None,
        win_volume: None,
        shared_config,
        last_applied_db: Arc::new(Mutex::new(None)),
    };

    event_loop.run_app(&mut app)?;

    Ok(())
}
