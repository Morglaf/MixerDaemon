use crate::config::{
    BackendPreference, Config, IconPreference, LanguagePreference, VolumeCurve, INCREMENT_OPTIONS,
};
use crate::i18n::{self, t, tf};
use crate::mini_keyboard::hid::HidDeviceInfo;
use crate::mini_keyboard::key_capture::{
    begin_capture, cancel_capture, format_captured, poll_capture, try_egui_key, CapturedKeys,
};
use crate::mini_keyboard::mapping::{MappedAction, PhysicalKey};
use crate::mixer::{BusInfo, MixerHub};
use crate::scenes::{Scene, SceneTrigger, TitleMatcher};
use egui_wgpu::ScreenDescriptor;
use egui_winit::egui::{self, Color32, FontId, Margin, RichText, Rounding, Stroke, Vec2};
use std::sync::Arc;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

const BG: Color32 = Color32::from_rgb(18, 20, 26);
const SIDEBAR: Color32 = Color32::from_rgb(14, 16, 21);
const CARD: Color32 = Color32::from_rgb(28, 32, 40);
const ACCENT: Color32 = Color32::from_rgb(61, 139, 253);
const TEXT: Color32 = Color32::from_rgb(232, 234, 237);
const MUTED: Color32 = Color32::from_rgb(154, 162, 174);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Mixer,
    Volume,
    Hotkeys,
    Scenes,
    MiniKeyboard,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActionKind {
    None,
    KeyCombo,
    SimpleKey,
    MouseWheelUp,
    MouseWheelDown,
    ArrowLeft,
    ArrowRight,
    LaunchProgram,
    RunCommand,
    SwitchScene,
    CycleScene,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeyField {
    Switch,
    VolumeUp,
    VolumeDown,
}

#[derive(Debug, Clone)]
pub enum GuiCommand {
    Reconnect,
    SetBackend(BackendPreference),
    SetActiveBus(usize),
    ToggleSwitchBus(usize),
    RefreshDevices,
    FixKnob,
}

pub struct GuiView {
    pub connected: bool,
    pub kind_label: String,
    pub buses: Vec<BusInfo>,
    pub devices: Vec<HidDeviceInfo>,
}

pub struct ConfigGui {
    context: egui::Context,
    egui_state: egui_winit::State,
    renderer: egui_wgpu::Renderer,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    visible: bool,
    pending_save: bool,
    pending_commands: Vec<GuiCommand>,
    editor: GuiEditor,
}

struct GuiEditor {
    page: Page,
    selected_scene_id: String,
    selected_key: PhysicalKey,
    action_kind: ActionKind,
    capturing: bool,
    capturing_hotkey: Option<HotkeyField>,
    new_scene_name: String,
    edit_process: String,
    edit_title: String,
    edit_title_is_regex: bool,
    edit_priority: i32,
    edit_launch_path: String,
    edit_launch_args: String,
    edit_command: String,
    edit_use_shell: bool,
    edit_switch_scene_id: String,
    captured_keys: Option<CapturedKeys>,
}

impl ConfigGui {
    pub fn new(window: &Arc<Window>, config: &Config) -> Result<Self, String> {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..Default::default()
        });
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| format!("surface wgpu: {e}"))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or_else(|| "adaptateur wgpu introuvable".to_string())?;

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("vm-controller-gpu"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::default(),
            },
            None,
        ))
        .map_err(|e| format!("device wgpu: {e}"))?;

        let surface_caps = surface.get_capabilities(&adapter);
        let format = surface_caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(surface_caps.formats[0]);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let context = egui::Context::default();
        apply_theme(&context);
        let egui_state = egui_winit::State::new(
            context.clone(),
            egui::viewport::ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        let renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);

        let selected_scene_id = config.scenes.active_id.clone();
        let mut editor = GuiEditor::new(selected_scene_id);
        editor.load_key_editor(config);

        Ok(Self {
            context,
            egui_state,
            renderer,
            surface,
            surface_config,
            device,
            queue,
            visible: false,
            pending_save: false,
            pending_commands: Vec::new(),
            editor,
        })
    }

    pub fn show(&mut self, window: &Window) {
        self.visible = true;
        window.set_title(&t("app.window_title"));
        window.set_visible(true);
        let _ = window.focus_window();
        window.request_redraw();
    }

    pub fn hide(&mut self, window: &Window) {
        self.visible = false;
        window.set_visible(false);
    }

    pub fn take_pending_save(&mut self) -> bool {
        let v = self.pending_save;
        self.pending_save = false;
        v
    }

    pub fn take_commands(&mut self) -> Vec<GuiCommand> {
        std::mem::take(&mut self.pending_commands)
    }

    pub fn on_winit_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if !self.editor.capturing && self.editor.capturing_hotkey.is_none() {
            return false;
        }
        if let Some(keys) = crate::mini_keyboard::key_capture::try_winit_key(event) {
            self.editor.captured_keys = Some(keys);
            self.editor.capturing = false;
            cancel_capture();
            return true;
        }
        false
    }

    pub fn handle_window_event(
        &mut self,
        window: &Window,
        event: &WindowEvent,
    ) -> egui_winit::EventResponse {
        self.egui_state.on_window_event(window, event)
    }

    pub fn on_resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }

    pub fn render(&mut self, window: &Window, config: &mut Config, view: GuiView) {
        if !self.visible {
            return;
        }

        if let Some(keys) = poll_capture() {
            self.editor.captured_keys = Some(keys.clone());
            if let Some(field) = self.editor.capturing_hotkey.take() {
                apply_hotkey_capture(config, field, &keys);
                self.pending_save = true;
            }
            self.editor.capturing = false;
        }

        let raw_input = self.egui_state.take_egui_input(window);
        let context = &self.context;
        let editor = &mut self.editor;
        let mut save = false;
        let mut commands = Vec::new();
        let full_output = context.run(raw_input, |ctx| {
            let (s, cmds) = editor.draw(ctx, config, &view);
            save = s;
            commands = cmds;
        });
        if save {
            self.pending_save = true;
        }
        self.pending_commands.extend(commands);
        self.egui_state
            .handle_platform_output(window, full_output.platform_output);

        let pixels_per_point = window.scale_factor() as f32;
        let width = self.surface_config.width;
        let height = self.surface_config.height;
        let screen_desc = ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point,
        };

        let output = self
            .context
            .tessellate(full_output.shapes, pixels_per_point);

        for (id, delta) in &full_output.textures_delta.set {
            self.renderer
                .update_texture(&self.device, &self.queue, *id, delta);
        }

        let surface_texture = match self.surface.get_current_texture() {
            Ok(tex) => tex,
            Err(wgpu::SurfaceError::Lost) => {
                self.surface.configure(&self.device, &self.surface_config);
                return;
            }
            Err(wgpu::SurfaceError::OutOfMemory) => {
                eprintln!("GPU: mémoire insuffisante");
                return;
            }
            Err(_) => return,
        };

        let view_tex = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("egui"),
            });

        self.renderer.update_buffers(
            &self.device,
            &self.queue,
            &mut encoder,
            &output,
            &screen_desc,
        );

        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view_tex,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.07,
                                g: 0.08,
                                b: 0.10,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                })
                .forget_lifetime();
            self.renderer
                .render(&mut pass, &output, &screen_desc);
        }

        self.queue.submit(Some(encoder.finish()));
        surface_texture.present();

        for id in &full_output.textures_delta.free {
            self.renderer.free_texture(id);
        }

        window.request_redraw();
    }
}

impl GuiEditor {
    fn new(selected_scene_id: String) -> Self {
        Self {
            page: Page::Mixer,
            selected_scene_id,
            selected_key: PhysicalKey::Prev,
            action_kind: ActionKind::None,
            capturing: false,
            capturing_hotkey: None,
            new_scene_name: String::new(),
            edit_process: String::new(),
            edit_title: String::new(),
            edit_title_is_regex: false,
            edit_priority: 0,
            edit_launch_path: String::new(),
            edit_launch_args: String::new(),
            edit_command: String::new(),
            edit_use_shell: true,
            edit_switch_scene_id: String::new(),
            captured_keys: None,
        }
    }

    fn draw(
        &mut self,
        ctx: &egui::Context,
        config: &mut Config,
        view: &GuiView,
    ) -> (bool, Vec<GuiCommand>) {
        let mut pending_save = false;
        let mut commands = Vec::new();

        if self.capturing || self.capturing_hotkey.is_some() {
            self.try_capture_egui(ctx, config, &mut pending_save);
        }

        egui::SidePanel::left("nav")
            .exact_width(208.0)
            .frame(
                egui::Frame::none()
                    .fill(SIDEBAR)
                    .inner_margin(Margin::symmetric(14.0, 18.0)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(t("app.name"))
                        .font(FontId::proportional(16.0))
                        .color(TEXT)
                        .strong(),
                );
                ui.add_space(16.0);
                for (page, key) in [
                    (Page::Mixer, "nav.mixer"),
                    (Page::Volume, "nav.volume"),
                    (Page::Hotkeys, "nav.hotkeys"),
                    (Page::Scenes, "nav.scenes"),
                    (Page::MiniKeyboard, "nav.minikeyboard"),
                    (Page::Settings, "nav.settings"),
                ] {
                    let selected = self.page == page;
                    let fill = if selected {
                        ACCENT.gamma_multiply(0.28)
                    } else {
                        Color32::TRANSPARENT
                    };
                    let response = ui.add(
                        egui::Button::new(RichText::new(t(key)).color(if selected {
                            TEXT
                        } else {
                            MUTED
                        }))
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .min_size(Vec2::new(ui.available_width(), 32.0)),
                    );
                    if response.clicked() {
                        self.page = page;
                    }
                    ui.add_space(4.0);
                }
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(22.0, 18.0)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| match self.page {
                    Page::Mixer => self.draw_mixer(ui, config, view, &mut pending_save, &mut commands),
                    Page::Volume => self.draw_volume(ui, config, &mut pending_save),
                    Page::Hotkeys => self.draw_hotkeys(ui, config, &mut pending_save),
                    Page::Scenes => self.draw_scenes(ui, config, &mut pending_save),
                    Page::MiniKeyboard => {
                        self.draw_mini_keyboard(ui, config, view, &mut pending_save, &mut commands)
                    }
                    Page::Settings => self.draw_settings(ui, config, &mut pending_save),
                });
            });

        (pending_save, commands)
    }

    fn draw_mixer(
        &mut self,
        ui: &mut egui::Ui,
        config: &mut Config,
        view: &GuiView,
        pending_save: &mut bool,
        commands: &mut Vec<GuiCommand>,
    ) {
        page_title(ui, &t("mixer.title"));
        card(ui, |ui| {
            ui.label(RichText::new(t("mixer.backend")).color(MUTED));
            ui.horizontal(|ui| {
                for pref in [
                    BackendPreference::Auto,
                    BackendPreference::Voicemeeter,
                    BackendPreference::MixerCraft,
                ] {
                    if ui
                        .selectable_label(config.backend == pref, pref.label())
                        .clicked()
                        && config.backend != pref
                    {
                        config.backend = pref;
                        commands.push(GuiCommand::SetBackend(pref));
                        *pending_save = true;
                    }
                }
            });
            ui.add_space(8.0);
            let status = if view.connected {
                format!("{} — {}", t("mixer.connected"), view.kind_label)
            } else {
                t("mixer.disconnected")
            };
            ui.label(format!("{} : {status}", t("mixer.status")));
            if ui.button(t("mixer.reconnect")).clicked() {
                commands.push(GuiCommand::Reconnect);
            }
        });
        card(ui, |ui| {
            ui.label(RichText::new(t("mixer.switch_buses")).color(MUTED));
            for bus in &view.buses {
                let mut on = config.is_switch_bus(bus.index);
                if ui
                    .checkbox(&mut on, tf("mixer.include", &[("bus", &bus.label())]))
                    .changed()
                {
                    if config.toggle_switch_bus(bus.index) {
                        commands.push(GuiCommand::ToggleSwitchBus(bus.index));
                        *pending_save = true;
                    }
                }
            }
        });
        card(ui, |ui| {
            ui.label(RichText::new(t("mixer.active_bus")).color(MUTED));
            let switch_buses = config.switch_buses.clone();
            for bus in switch_buses {
                let label = view
                    .buses
                    .iter()
                    .find(|b| b.index == bus)
                    .map(|b| b.label())
                    .unwrap_or_else(|| Config::bus_label(bus));
                if ui
                    .selectable_label(config.active_bus == bus, label)
                    .clicked()
                    && config.active_bus != bus
                {
                    config.set_active_bus(bus);
                    commands.push(GuiCommand::SetActiveBus(bus));
                    *pending_save = true;
                }
            }
        });
    }

    fn draw_volume(&mut self, ui: &mut egui::Ui, config: &mut Config, pending_save: &mut bool) {
        page_title(ui, &t("volume.title"));
        card(ui, |ui| {
            ui.label(RichText::new(t("volume.hint")).color(MUTED));
            ui.add_space(8.0);
            ui.label(t("volume.curve"));
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(
                        config.volume_curve == VolumeCurve::Linear,
                        t("volume.curve.linear"),
                    )
                    .clicked()
                {
                    config.volume_curve = VolumeCurve::Linear;
                    *pending_save = true;
                }
                if ui
                    .selectable_label(
                        config.volume_curve == VolumeCurve::Amplitude,
                        t("volume.curve.amplitude"),
                    )
                    .clicked()
                {
                    config.volume_curve = VolumeCurve::Amplitude;
                    *pending_save = true;
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(t("volume.min"));
                if ui
                    .add(egui::DragValue::new(&mut config.volume_min_db).range(-96.0..=12.0).speed(0.5))
                    .changed()
                {
                    *pending_save = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label(t("volume.max"));
                if ui
                    .add(egui::DragValue::new(&mut config.volume_max_db).range(-96.0..=12.0).speed(0.5))
                    .changed()
                {
                    *pending_save = true;
                }
            });
            ui.add_space(8.0);
            ui.label(t("volume.increment"));
            ui.horizontal(|ui| {
                for inc in INCREMENT_OPTIONS {
                    if ui
                        .selectable_label(
                            (config.volume_increment - inc).abs() < f32::EPSILON,
                            format!("{inc} dB"),
                        )
                        .clicked()
                    {
                        config.volume_increment = inc;
                        *pending_save = true;
                    }
                }
            });
        });
    }

    fn draw_hotkeys(&mut self, ui: &mut egui::Ui, config: &mut Config, pending_save: &mut bool) {
        page_title(ui, &t("hotkeys.title"));
        card(ui, |ui| {
            ui.label(RichText::new(t("hotkeys.hint")).color(MUTED));
            ui.add_space(8.0);
            if hotkey_row(
                ui,
                &t("hotkeys.switch"),
                &config.hotkeys.switch,
                self.capturing_hotkey == Some(HotkeyField::Switch),
            ) {
                begin_capture();
                self.capturing_hotkey = Some(HotkeyField::Switch);
            }
            ui.horizontal(|ui| {
                if ui.button(t("hotkeys.media_mute")).clicked() {
                    config.hotkeys.switch = "AudioVolumeMute".into();
                    *pending_save = true;
                }
            });
            if hotkey_row(
                ui,
                &t("hotkeys.volume_up"),
                &config.hotkeys.volume_up,
                self.capturing_hotkey == Some(HotkeyField::VolumeUp),
            ) {
                begin_capture();
                self.capturing_hotkey = Some(HotkeyField::VolumeUp);
            }
            if ui.button(t("hotkeys.media_up")).clicked() {
                config.hotkeys.volume_up = "AudioVolumeUp".into();
                *pending_save = true;
            }
            if hotkey_row(
                ui,
                &t("hotkeys.volume_down"),
                &config.hotkeys.volume_down,
                self.capturing_hotkey == Some(HotkeyField::VolumeDown),
            ) {
                begin_capture();
                self.capturing_hotkey = Some(HotkeyField::VolumeDown);
            }
            if ui.button(t("hotkeys.media_down")).clicked() {
                config.hotkeys.volume_down = "AudioVolumeDown".into();
                *pending_save = true;
            }
        });
    }

    fn draw_scenes(&mut self, ui: &mut egui::Ui, config: &mut Config, pending_save: &mut bool) {
        page_title(ui, &t("scenes.title"));
        ui.label(RichText::new(t("scenes.vk_hint")).color(MUTED).small());
        if ui
            .checkbox(&mut config.scenes.auto_switch, t("scenes.auto_switch"))
            .changed()
        {
            *pending_save = true;
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_min_width(180.0);
                for scene in &config.scenes.items {
                    let selected = scene.id == self.selected_scene_id;
                    if ui.selectable_label(selected, &scene.name).clicked() {
                        self.selected_scene_id = scene.id.clone();
                        self.load_key_editor(config);
                    }
                }
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut self.new_scene_name);
                    if ui.button(t("scenes.new")).clicked() && !self.new_scene_name.trim().is_empty()
                    {
                        let scene = Scene::new(self.new_scene_name.trim());
                        self.selected_scene_id = scene.id.clone();
                        config.scenes.items.push(scene);
                        self.new_scene_name.clear();
                        *pending_save = true;
                        self.load_key_editor(config);
                    }
                });
                if ui.button(t("scenes.delete")).clicked() && config.scenes.items.len() > 1 {
                    config.scenes.items.retain(|s| s.id != self.selected_scene_id);
                    config.scenes.ensure_valid();
                    self.selected_scene_id = config.scenes.active_id.clone();
                    *pending_save = true;
                    self.load_key_editor(config);
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                self.draw_scene_editor(ui, config, pending_save);
            });
        });
    }

    fn draw_scene_editor(
        &mut self,
        ui: &mut egui::Ui,
        config: &mut Config,
        pending_save: &mut bool,
    ) {
        let Some(scene_idx) = config
            .scenes
            .items
            .iter()
            .position(|s| s.id == self.selected_scene_id)
        else {
            ui.label(t("scenes.select"));
            return;
        };

        let scene_name = config.scenes.items[scene_idx].name.clone();
        ui.heading(tf("scenes.mapping", &[("name", &scene_name)]));
        ui.separator();
        ui.label(t("scenes.key"));
        ui.horizontal_wrapped(|ui| {
            for key in PhysicalKey::ALL {
                if ui
                    .selectable_label(self.selected_key == key, key.label())
                    .clicked()
                {
                    self.selected_key = key;
                    self.load_key_editor(config);
                }
            }
        });
        ui.separator();
        ui.label(t("scenes.action_kind"));
        egui::ComboBox::from_id_salt("action_kind")
            .selected_text(action_kind_label(self.action_kind))
            .show_ui(ui, |ui| {
                for kind in ACTION_KINDS {
                    ui.selectable_value(&mut self.action_kind, kind, action_kind_label(kind));
                }
            });

        match self.action_kind {
            ActionKind::None => {}
            ActionKind::KeyCombo | ActionKind::SimpleKey => {
                if ui.button(t("scenes.capture")).clicked() {
                    begin_capture();
                    self.capturing = true;
                    self.capturing_hotkey = None;
                }
                if self.capturing {
                    ui.colored_label(Color32::YELLOW, t("scenes.press_key"));
                } else if let Some(keys) = &self.captured_keys {
                    ui.label(tf("scenes.captured", &[("keys", &format_captured(keys))]));
                }
            }
            ActionKind::LaunchProgram => {
                ui.horizontal(|ui| {
                    ui.label(t("scenes.path"));
                    ui.text_edit_singleline(&mut self.edit_launch_path);
                    if ui.button(t("scenes.browse")).clicked() {
                        if let Some(path) = rfd::FileDialog::new().pick_file() {
                            self.edit_launch_path = path.display().to_string();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(t("scenes.args"));
                    ui.text_edit_singleline(&mut self.edit_launch_args);
                });
            }
            ActionKind::RunCommand => {
                ui.label(t("scenes.command"));
                ui.text_edit_multiline(&mut self.edit_command);
                ui.checkbox(&mut self.edit_use_shell, t("scenes.use_shell"));
            }
            ActionKind::SwitchScene => {
                egui::ComboBox::from_id_salt("switch_scene")
                    .selected_text(
                        config
                            .scenes
                            .items
                            .iter()
                            .find(|s| s.id == self.edit_switch_scene_id)
                            .map(|s| s.name.as_str())
                            .unwrap_or(""),
                    )
                    .show_ui(ui, |ui| {
                        for scene in &config.scenes.items {
                            ui.selectable_value(
                                &mut self.edit_switch_scene_id,
                                scene.id.clone(),
                                &scene.name,
                            );
                        }
                    });
            }
            ActionKind::CycleScene => {
                ui.label(t("scenes.cycle_hint"));
            }
            ActionKind::MouseWheelUp | ActionKind::MouseWheelDown => {
                ui.label(t("scenes.wheel_hint"));
            }
            ActionKind::ArrowLeft | ActionKind::ArrowRight => {}
        }

        if ui.button(t("scenes.apply")).clicked() {
            let action = self.build_action();
            config.scenes.items[scene_idx].set_mapping(self.selected_key, action);
            *pending_save = true;
        }

        let current = config.scenes.items[scene_idx].mapping_for(self.selected_key);
        ui.separator();
        ui.label(tf("scenes.current", &[("action", &current.label())]));

        ui.add_space(12.0);
        ui.heading(t("scenes.triggers"));
        ui.label(t("scenes.triggers_hint"));
        ui.horizontal(|ui| {
            ui.label(t("scenes.process"));
            ui.text_edit_singleline(&mut self.edit_process)
                .on_hover_text(t("scenes.process_hint"));
        });
        ui.horizontal(|ui| {
            ui.label(t("scenes.window_title"));
            ui.text_edit_singleline(&mut self.edit_title);
            ui.checkbox(&mut self.edit_title_is_regex, t("scenes.regex"));
        });
        ui.horizontal(|ui| {
            ui.label(t("scenes.priority"));
            ui.add(egui::DragValue::new(&mut self.edit_priority));
        });
        if ui.button(t("scenes.save_trigger")).clicked() {
            let trigger = SceneTrigger {
                process: if self.edit_process.trim().is_empty() {
                    None
                } else {
                    Some(self.edit_process.trim().to_string())
                },
                window_title: if self.edit_title.trim().is_empty() {
                    None
                } else if self.edit_title_is_regex {
                    Some(TitleMatcher::Regex(self.edit_title.trim().to_string()))
                } else {
                    Some(TitleMatcher::Contains(self.edit_title.trim().to_string()))
                },
            };
            if trigger.process.is_some() || trigger.window_title.is_some() {
                config.scenes.items[scene_idx].priority = self.edit_priority;
                config.scenes.items[scene_idx].triggers.push(trigger);
                self.edit_process.clear();
                self.edit_title.clear();
                *pending_save = true;
            }
        }
        let triggers: Vec<SceneTrigger> = config.scenes.items[scene_idx].triggers.clone();
        let mut remove_idx = None;
        for (i, trigger) in triggers.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(trigger_summary(trigger));
                if ui.button("✕").clicked() {
                    remove_idx = Some(i);
                }
            });
        }
        if let Some(i) = remove_idx {
            config.scenes.items[scene_idx].triggers.remove(i);
            *pending_save = true;
        }
    }

    fn draw_mini_keyboard(
        &mut self,
        ui: &mut egui::Ui,
        config: &mut Config,
        view: &GuiView,
        pending_save: &mut bool,
        commands: &mut Vec<GuiCommand>,
    ) {
        page_title(ui, &t("mk.title"));
        card(ui, |ui| {
            if ui
                .checkbox(&mut config.mini_keyboard.enabled, t("mk.enable"))
                .changed()
            {
                *pending_save = true;
            }
            ui.label(tf(
                "mk.active_scene",
                &[("name", config.scenes.active_scene_name())],
            ));
            if ui.button(t("mk.fix_knob")).clicked() {
                commands.push(GuiCommand::FixKnob);
            }
        });
        card(ui, |ui| {
            ui.label(RichText::new(t("mk.device")).color(MUTED));
            if ui.button(t("mk.refresh")).clicked() {
                commands.push(GuiCommand::RefreshDevices);
            }
            let selected_path = config.mini_keyboard.device.path.clone();
            let vid = config.mini_keyboard.device.vid;
            let pid = config.mini_keyboard.device.pid;
            if view.devices.is_empty() {
                let msg = if selected_path.is_some() {
                    t("mk.no_cache")
                } else {
                    tf(
                        "mk.none",
                        &[("id", &format!("{vid:04X}:{pid:04X}"))],
                    )
                };
                ui.label(msg);
            } else {
                if ui
                    .selectable_label(selected_path.is_none(), t("mk.all_interfaces"))
                    .clicked()
                {
                    config.mini_keyboard.device.path = None;
                    *pending_save = true;
                }
                for dev in &view.devices {
                    let selected = selected_path.as_deref() == Some(dev.path.as_str());
                    if ui.selectable_label(selected, dev.label()).clicked() {
                        config.mini_keyboard.device.path = Some(dev.path.clone());
                        config.mini_keyboard.device.vid = dev.vid;
                        config.mini_keyboard.device.pid = dev.pid;
                        *pending_save = true;
                    }
                }
            }
        });
    }

    fn draw_settings(&mut self, ui: &mut egui::Ui, config: &mut Config, pending_save: &mut bool) {
        page_title(ui, &t("settings.title"));
        card(ui, |ui| {
            ui.label(t("settings.language"));
            for (pref, key) in [
                (LanguagePreference::Auto, "settings.language.auto"),
                (LanguagePreference::Fr, "settings.language.fr"),
                (LanguagePreference::En, "settings.language.en"),
                (LanguagePreference::Es, "settings.language.es"),
                (LanguagePreference::De, "settings.language.de"),
            ] {
                if ui
                    .selectable_label(config.language == pref, t(key))
                    .clicked()
                    && config.language != pref
                {
                    config.language = pref;
                    i18n::set_language(pref);
                    *pending_save = true;
                }
            }
        });
        ui.add_space(12.0);
        card(ui, |ui| {
            ui.label(t("settings.icon"));
            for (pref, key) in [
                (IconPreference::Black, "settings.icon.black"),
                (IconPreference::White, "settings.icon.white"),
            ] {
                if ui
                    .selectable_label(config.icon == pref, t(key))
                    .clicked()
                    && config.icon != pref
                {
                    config.icon = pref;
                    *pending_save = true;
                }
            }
        });
    }

    fn try_capture_egui(
        &mut self,
        ctx: &egui::Context,
        config: &mut Config,
        pending_save: &mut bool,
    ) {
        let mut found = None;
        ctx.input(|input| {
            for event in &input.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    physical_key,
                    ..
                } = event
                {
                    let lookup = physical_key.unwrap_or(*key);
                    if let Some(keys) = try_egui_key(lookup, *modifiers) {
                        found = Some(keys);
                        break;
                    }
                }
            }
        });
        if let Some(keys) = found {
            if let Some(field) = self.capturing_hotkey.take() {
                apply_hotkey_capture(config, field, &keys);
                *pending_save = true;
            }
            self.captured_keys = Some(keys);
            self.capturing = false;
            cancel_capture();
        }
    }

    fn load_key_editor(&mut self, config: &Config) {
        let action = config
            .scenes
            .scene_by_id(&self.selected_scene_id)
            .map(|s| s.mapping_for(self.selected_key))
            .unwrap_or(MappedAction::None);
        self.action_kind = action_to_kind(&action);
        self.captured_keys = None;
        match &action {
            MappedAction::KeyCombo {
                vk,
                ctrl,
                alt,
                shift,
            } => {
                self.captured_keys = Some(CapturedKeys {
                    vk: *vk,
                    ctrl: *ctrl,
                    alt: *alt,
                    shift: *shift,
                });
            }
            MappedAction::SimpleKey { vk } => {
                self.captured_keys = Some(CapturedKeys {
                    vk: *vk,
                    ctrl: false,
                    alt: false,
                    shift: false,
                });
            }
            MappedAction::LaunchProgram { path, args } => {
                self.edit_launch_path = path.clone();
                self.edit_launch_args = args.join(" ");
            }
            MappedAction::RunCommand { line, use_shell } => {
                self.edit_command = line.clone();
                self.edit_use_shell = *use_shell;
            }
            MappedAction::SwitchScene { scene_id } => {
                self.edit_switch_scene_id = scene_id.clone();
            }
            _ => {}
        }
        if let Some(scene) = config.scenes.scene_by_id(&self.selected_scene_id) {
            self.edit_priority = scene.priority;
        }
    }

    fn build_action(&self) -> MappedAction {
        match self.action_kind {
            ActionKind::None => MappedAction::None,
            ActionKind::KeyCombo => {
                let keys = self.captured_keys.clone().unwrap_or(CapturedKeys {
                    vk: 0x41,
                    ctrl: true,
                    alt: false,
                    shift: false,
                });
                MappedAction::KeyCombo {
                    vk: keys.vk,
                    ctrl: keys.ctrl,
                    alt: keys.alt,
                    shift: keys.shift,
                }
            }
            ActionKind::SimpleKey => {
                let vk = self.captured_keys.as_ref().map(|k| k.vk).unwrap_or(0x41);
                MappedAction::SimpleKey { vk }
            }
            ActionKind::MouseWheelUp => MappedAction::MouseWheel {
                delta: 120,
                ctrl: true,
            },
            ActionKind::MouseWheelDown => MappedAction::MouseWheel {
                delta: -120,
                ctrl: true,
            },
            ActionKind::ArrowLeft => MappedAction::ArrowLeft,
            ActionKind::ArrowRight => MappedAction::ArrowRight,
            ActionKind::LaunchProgram => MappedAction::LaunchProgram {
                path: self.edit_launch_path.clone(),
                args: self
                    .edit_launch_args
                    .split_whitespace()
                    .map(str::to_string)
                    .collect(),
            },
            ActionKind::RunCommand => MappedAction::RunCommand {
                line: self.edit_command.clone(),
                use_shell: self.edit_use_shell,
            },
            ActionKind::SwitchScene => MappedAction::SwitchScene {
                scene_id: self.edit_switch_scene_id.clone(),
            },
            ActionKind::CycleScene => MappedAction::CycleScene,
        }
    }
}

fn apply_hotkey_capture(config: &mut Config, field: HotkeyField, keys: &CapturedKeys) {
    let value = format_hotkey(keys);
    match field {
        HotkeyField::Switch => config.hotkeys.switch = value,
        HotkeyField::VolumeUp => config.hotkeys.volume_up = value,
        HotkeyField::VolumeDown => config.hotkeys.volume_down = value,
    }
}

fn format_hotkey(keys: &CapturedKeys) -> String {
    let mut parts = Vec::new();
    if keys.ctrl {
        parts.push("Ctrl".to_string());
    }
    if keys.alt {
        parts.push("Alt".to_string());
    }
    if keys.shift {
        parts.push("Shift".to_string());
    }
    parts.push(vk_to_hotkey_token(keys.vk));
    parts.join("+")
}

fn vk_to_hotkey_token(vk: u16) -> String {
    match vk {
        0xAD => "AudioVolumeMute".into(),
        0xAE => "AudioVolumeDown".into(),
        0xAF => "AudioVolumeUp".into(),
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        0x41..=0x5A => format!("Key{}", (vk as u8) as char),
        0x30..=0x39 => format!("Digit{}", (vk as u8) as char),
        other => format!("VK_{other:02X}"),
    }
}

fn hotkey_row(ui: &mut egui::Ui, label: &str, value: &str, capturing: bool) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(label);
        ui.monospace(value);
        if ui.button(t("hotkeys.capture")).clicked() {
            clicked = true;
        }
        if capturing {
            ui.colored_label(Color32::YELLOW, t("hotkeys.capturing"));
        }
    });
    clicked
}

fn page_title(ui: &mut egui::Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .font(FontId::proportional(24.0))
            .color(TEXT)
            .strong(),
    );
    ui.add_space(12.0);
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(CARD)
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::same(14.0))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 48, 60)))
        .show(ui, add);
    ui.add_space(12.0);
}

fn apply_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.window_fill = BG;
    style.visuals.panel_fill = BG;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(36, 41, 52);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 56, 70);
    style.visuals.selection.bg_fill = ACCENT.gamma_multiply(0.45);
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    ctx.set_style(style);
}

const ACTION_KINDS: [ActionKind; 11] = [
    ActionKind::None,
    ActionKind::KeyCombo,
    ActionKind::SimpleKey,
    ActionKind::MouseWheelUp,
    ActionKind::MouseWheelDown,
    ActionKind::ArrowLeft,
    ActionKind::ArrowRight,
    ActionKind::LaunchProgram,
    ActionKind::RunCommand,
    ActionKind::SwitchScene,
    ActionKind::CycleScene,
];

fn action_kind_label(kind: ActionKind) -> String {
    match kind {
        ActionKind::None => t("action.none"),
        ActionKind::KeyCombo => t("action.key_combo"),
        ActionKind::SimpleKey => t("action.simple_key"),
        ActionKind::MouseWheelUp => t("action.wheel_up"),
        ActionKind::MouseWheelDown => t("action.wheel_down"),
        ActionKind::ArrowLeft => t("action.arrow_left"),
        ActionKind::ArrowRight => t("action.arrow_right"),
        ActionKind::LaunchProgram => t("action.launch"),
        ActionKind::RunCommand => t("action.command"),
        ActionKind::SwitchScene => t("action.switch_scene"),
        ActionKind::CycleScene => t("action.cycle_scene"),
    }
}

fn action_to_kind(action: &MappedAction) -> ActionKind {
    match action {
        MappedAction::None => ActionKind::None,
        MappedAction::KeyCombo { .. } => ActionKind::KeyCombo,
        MappedAction::SimpleKey { .. } => ActionKind::SimpleKey,
        MappedAction::MouseWheel { delta, .. } if *delta > 0 => ActionKind::MouseWheelUp,
        MappedAction::MouseWheel { .. } => ActionKind::MouseWheelDown,
        MappedAction::ArrowLeft => ActionKind::ArrowLeft,
        MappedAction::ArrowRight => ActionKind::ArrowRight,
        MappedAction::LaunchProgram { .. } => ActionKind::LaunchProgram,
        MappedAction::RunCommand { .. } => ActionKind::RunCommand,
        MappedAction::SwitchScene { .. } => ActionKind::SwitchScene,
        MappedAction::ToggleMode | MappedAction::CycleScene => ActionKind::CycleScene,
    }
}

fn trigger_summary(trigger: &SceneTrigger) -> String {
    let mut parts = Vec::new();
    if let Some(p) = &trigger.process {
        parts.push(tf("scenes.trigger.process", &[("name", p)]));
    }
    if let Some(title) = &trigger.window_title {
        match title {
            TitleMatcher::Contains(s) => parts.push(tf("scenes.trigger.contains", &[("title", s)])),
            TitleMatcher::Regex(s) => parts.push(tf("scenes.trigger.regex", &[("pattern", s)])),
        }
    }
    parts.join(" + ")
}

pub fn gui_view(mixer: &MixerHub, config: &Config) -> GuiView {
    GuiView {
        connected: mixer.active_kind().is_some(),
        kind_label: mixer
            .active_kind()
            .map(|k| k.label().to_string())
            .unwrap_or_default(),
        buses: mixer.buses_cached(),
        devices: crate::tray_mini_keyboard::cached_devices(
            config.mini_keyboard.device.vid,
            config.mini_keyboard.device.pid,
        ),
    }
}

pub fn create_config_window(event_loop: &ActiveEventLoop) -> Arc<Window> {
    let attrs = Window::default_attributes()
        .with_title(t("app.window_title"))
        .with_inner_size(winit::dpi::LogicalSize::new(1040.0, 680.0))
        .with_visible(false);
    Arc::new(
        event_loop
            .create_window(attrs)
            .expect("fenêtre configuration"),
    )
}
