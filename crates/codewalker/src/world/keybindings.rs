//! Key bindings and control settings (port of CodeWalker's `KeyBindings` class, the
//! `KeyBindings` / `CameraSensitivity` / `CameraSmoothing` / `MouseInvert` / `XInput*`
//! settings and the "Controls" tab of `SettingsForm`).
//!
//! Bindings are stored like CodeWalker's `Settings.Default.KeyBindings` string collection:
//! `"Move Forwards: W"`, with WinForms `Keys` names.

use cw_render::MoveKeys;
use cw_render::egui::{self, Key};
use serde::{Deserialize, Serialize};

/// A bindable action (CodeWalker's binding names, in `SettingsForm` order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Binding {
    /// "Move Forwards" (W).
    MoveForward,
    /// "Move Backwards" (S).
    MoveBackward,
    /// "Move Left" (A).
    MoveLeft,
    /// "Move Right" (D).
    MoveRight,
    /// "Move Up" (R).
    MoveUp,
    /// "Move Down" (F).
    MoveDown,
    /// "Move Slower / Zoom In" (Z).
    MoveSlowerZoomIn,
    /// "Move Faster / Zoom Out" (X).
    MoveFasterZoomOut,
    /// "Toggle Mouse Select" (C).
    ToggleMouseSelect,
    /// "Toggle Toolbar" (T).
    ToggleToolbar,
    /// "Exit Edit Mode" (Q).
    ExitEditMode,
    /// "Edit Position" (W).
    EditPosition,
    /// "Edit Rotation" (E).
    EditRotation,
    /// "Edit Scale" (R).
    EditScale,
    /// "First Person Mode" (P).
    FirstPerson,
}

impl Binding {
    /// All bindings in CodeWalker's list order.
    pub const ALL: [Binding; 15] = [
        Binding::MoveForward,
        Binding::MoveBackward,
        Binding::MoveLeft,
        Binding::MoveRight,
        Binding::MoveUp,
        Binding::MoveDown,
        Binding::MoveSlowerZoomIn,
        Binding::MoveFasterZoomOut,
        Binding::ToggleMouseSelect,
        Binding::ToggleToolbar,
        Binding::ExitEditMode,
        Binding::EditPosition,
        Binding::EditRotation,
        Binding::EditScale,
        Binding::FirstPerson,
    ];

    /// CodeWalker's display / settings name.
    pub fn name(self) -> &'static str {
        match self {
            Binding::MoveForward => "Move Forwards",
            Binding::MoveBackward => "Move Backwards",
            Binding::MoveLeft => "Move Left",
            Binding::MoveRight => "Move Right",
            Binding::MoveUp => "Move Up",
            Binding::MoveDown => "Move Down",
            Binding::MoveSlowerZoomIn => "Move Slower / Zoom In",
            Binding::MoveFasterZoomOut => "Move Faster / Zoom Out",
            Binding::ToggleMouseSelect => "Toggle Mouse Select",
            Binding::ToggleToolbar => "Toggle Toolbar",
            Binding::ExitEditMode => "Exit Edit Mode",
            Binding::EditPosition => "Edit Position",
            Binding::EditRotation => "Edit Rotation",
            Binding::EditScale => "Edit Scale",
            Binding::FirstPerson => "First Person Mode",
        }
    }

    /// Look up by CodeWalker name.
    pub fn from_name(s: &str) -> Option<Binding> {
        Self::ALL.into_iter().find(|b| b.name() == s.trim())
    }

    /// CodeWalker's default key.
    pub fn default_key(self) -> Key {
        match self {
            Binding::MoveForward => Key::W,
            Binding::MoveBackward => Key::S,
            Binding::MoveLeft => Key::A,
            Binding::MoveRight => Key::D,
            Binding::MoveUp => Key::R,
            Binding::MoveDown => Key::F,
            Binding::MoveSlowerZoomIn => Key::Z,
            Binding::MoveFasterZoomOut => Key::X,
            Binding::ToggleMouseSelect => Key::C,
            Binding::ToggleToolbar => Key::T,
            Binding::ExitEditMode => Key::Q,
            Binding::EditPosition => Key::W,
            Binding::EditRotation => Key::E,
            Binding::EditScale => Key::R,
            Binding::FirstPerson => Key::P,
        }
    }
}

/// Resolved key bindings (CodeWalker `KeyBindings`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBindings {
    keys: [Key; 15],
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self {
            keys: Binding::ALL.map(Binding::default_key),
        }
    }
}

impl KeyBindings {
    /// Parse CodeWalker's string collection (`"Move Forwards: W"`). Unknown names or keys
    /// keep their defaults.
    pub fn from_setting(lines: &[String]) -> Self {
        let mut kb = Self::default();
        for l in lines {
            let mut parts = l.split(':');
            if let (Some(n), Some(k), None) = (parts.next(), parts.next(), parts.next())
                && let (Some(b), Some(key)) = (Binding::from_name(n), key_from_winforms(k.trim()))
            {
                kb.set(b, key);
            }
        }
        kb
    }

    /// CodeWalker's string collection form (`GetSetting`).
    pub fn to_setting(&self) -> Vec<String> {
        Binding::ALL
            .iter()
            .map(|b| format!("{}: {}", b.name(), key_to_winforms(self.get(*b))))
            .collect()
    }

    /// Key of a binding.
    pub fn get(&self, b: Binding) -> Key {
        self.keys[b as usize]
    }

    /// Rebind.
    pub fn set(&mut self, b: Binding, k: Key) {
        self.keys[b as usize] = k;
    }

    /// The movement keys for the viewport.
    pub fn move_keys(&self) -> MoveKeys {
        MoveKeys {
            forward: self.get(Binding::MoveForward),
            backward: self.get(Binding::MoveBackward),
            left: self.get(Binding::MoveLeft),
            right: self.get(Binding::MoveRight),
            up: self.get(Binding::MoveUp),
            down: self.get(Binding::MoveDown),
            slower: self.get(Binding::MoveSlowerZoomIn),
            faster: self.get(Binding::MoveFasterZoomOut),
        }
    }
}

/// WinForms `Keys` name -> egui key (the subset egui can report).
pub fn key_from_winforms(name: &str) -> Option<Key> {
    let n = name.trim();
    if n.len() == 1 {
        let c = n.chars().next()?;
        if c.is_ascii_alphabetic() {
            return Key::from_name(&c.to_ascii_uppercase().to_string());
        }
    }
    if let Some(d) = n.strip_prefix("NumPad").or_else(|| n.strip_prefix("D"))
        && d.len() == 1
        && d.chars().all(|c| c.is_ascii_digit())
    {
        return Key::from_name(d);
    }
    if let Some(f) = n.strip_prefix('F')
        && !f.is_empty()
        && f.chars().all(|c| c.is_ascii_digit())
    {
        return Key::from_name(n);
    }
    Some(match n {
        "Space" => Key::Space,
        "Enter" | "Return" => Key::Enter,
        "Escape" => Key::Escape,
        "Tab" => Key::Tab,
        "Back" => Key::Backspace,
        "Insert" => Key::Insert,
        "Delete" => Key::Delete,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" | "Prior" => Key::PageUp,
        "PageDown" | "Next" => Key::PageDown,
        "Left" => Key::ArrowLeft,
        "Right" => Key::ArrowRight,
        "Up" => Key::ArrowUp,
        "Down" => Key::ArrowDown,
        "Oemcomma" => Key::Comma,
        "OemPeriod" | "Decimal" => Key::Period,
        "OemMinus" | "Subtract" => Key::Minus,
        "Oemplus" | "Add" => Key::Plus,
        "OemQuestion" | "Oem2" | "Divide" => Key::Slash,
        "OemSemicolon" | "Oem1" => Key::Semicolon,
        "OemOpenBrackets" | "Oem4" => Key::OpenBracket,
        "OemCloseBrackets" | "Oem6" => Key::CloseBracket,
        "OemPipe" | "Oem5" | "OemBackslash" | "Oem102" => Key::Backslash,
        "OemQuotes" | "Oem7" => Key::Quote,
        "Oemtilde" | "Oem3" => Key::Backtick,
        _ => return None,
    })
}

/// egui key -> WinForms `Keys` name (as CodeWalker writes it).
pub fn key_to_winforms(k: Key) -> String {
    let s = match k {
        Key::Space => "Space",
        Key::Enter => "Return",
        Key::Escape => "Escape",
        Key::Tab => "Tab",
        Key::Backspace => "Back",
        Key::Insert => "Insert",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "Next",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::Comma => "Oemcomma",
        Key::Period => "OemPeriod",
        Key::Minus => "OemMinus",
        Key::Plus | Key::Equals => "Oemplus",
        Key::Slash => "OemQuestion",
        Key::Semicolon => "OemSemicolon",
        Key::OpenBracket => "OemOpenBrackets",
        Key::CloseBracket => "OemCloseBrackets",
        Key::Backslash => "OemPipe",
        Key::Quote => "OemQuotes",
        Key::Backtick => "Oemtilde",
        Key::Num0 => "D0",
        Key::Num1 => "D1",
        Key::Num2 => "D2",
        Key::Num3 => "D3",
        Key::Num4 => "D4",
        Key::Num5 => "D5",
        Key::Num6 => "D6",
        Key::Num7 => "D7",
        Key::Num8 => "D8",
        Key::Num9 => "D9",
        other => return other.name().to_string(),
    };
    s.to_string()
}

/// Keys offered in the key combo box (CodeWalker lists every `Keys` value; we list what egui
/// can report).
pub fn bindable_keys() -> Vec<Key> {
    Key::ALL
        .iter()
        .copied()
        .filter(|k| key_from_winforms(&key_to_winforms(*k)) == Some(*k))
        .collect()
}

/// Control settings saved with the app settings (`Settings::controls`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlSettings {
    /// CodeWalker `KeyBindings` string collection.
    pub key_bindings: Vec<String>,
    /// CodeWalker `CameraSmoothing` (default 10).
    pub camera_smoothing: f32,
    /// CodeWalker `CameraSensitivity` (radians per pixel, default 0.005).
    pub camera_sensitivity: f32,
    /// CodeWalker `CameraFieldOfView` (radians, default 1).
    pub camera_field_of_view: f32,
    /// CodeWalker `MouseInvert`.
    pub mouse_invert: bool,
    /// CodeWalker `XInputLThumbInvert` (default true).
    pub xinput_lthumb_invert: bool,
    /// CodeWalker `XInputRThumbInvert` (default false).
    pub xinput_rthumb_invert: bool,
    /// CodeWalker `XInputLThumbSensitivity` (default 2).
    pub xinput_lthumb_sensitivity: f32,
    /// CodeWalker `XInputRThumbSensitivity` (default 2).
    pub xinput_rthumb_sensitivity: f32,
    /// CodeWalker `XInputZoomSpeed` (default 2).
    pub xinput_zoom_speed: f32,
    /// CodeWalker `XInputMoveSpeed` (default 15; unused by CodeWalker's free camera too).
    pub xinput_move_speed: f32,
    /// CodeWalker `SavePosition` ("Save position on exit", default true).
    pub save_position: bool,
    /// CodeWalker `SaveTimeOfDay` ("Save time of day on exit", default true).
    pub save_time_of_day: bool,
    /// Game hour saved with the settings when `save_time_of_day` is on.
    pub saved_hour: Option<f32>,
    /// CodeWalker "Camera mode" ("Perspective", "Orthographic", "2D Map").
    pub camera_mode: String,
    /// CodeWalker "Near Clip" (default 0.01).
    pub near_clip: f32,
    /// CodeWalker "Far Clip" (default 100000).
    pub far_clip: f32,
    /// CodeWalker "Map view detail" (default 1.0).
    pub map_view_detail: f32,
    /// Saved camera views (name, pivot, yaw, pitch, distance).
    pub saved_views: Vec<SavedView>,
}

impl Default for ControlSettings {
    fn default() -> Self {
        Self {
            key_bindings: KeyBindings::default().to_setting(),
            camera_smoothing: 10.0,
            camera_sensitivity: 0.005,
            camera_field_of_view: 1.0,
            mouse_invert: false,
            xinput_lthumb_invert: true,
            xinput_rthumb_invert: false,
            xinput_lthumb_sensitivity: 2.0,
            xinput_rthumb_sensitivity: 2.0,
            xinput_zoom_speed: 2.0,
            xinput_move_speed: 15.0,
            save_position: true,
            save_time_of_day: true,
            saved_hour: None,
            camera_mode: "Perspective".into(),
            near_clip: 0.01,
            far_clip: 100_000.0,
            map_view_detail: 1.0,
            saved_views: Vec::new(),
        }
    }
}

/// A saved camera view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedView {
    /// Display name.
    pub name: String,
    /// Camera pivot.
    pub pivot: [f32; 3],
    /// Heading (radians).
    pub yaw: f32,
    /// Elevation (radians).
    pub pitch: f32,
    /// Zoom distance.
    pub distance: f32,
}

impl ControlSettings {
    /// The parsed key bindings.
    pub fn bindings(&self) -> KeyBindings {
        KeyBindings::from_setting(&self.key_bindings)
    }
}

/// The "Controls" settings window (CodeWalker `SettingsForm`, Controls tab).
#[derive(Default)]
pub struct ControlsWindow {
    /// Window open.
    pub open: bool,
    selected: Option<Binding>,
    /// Waiting for a key press to bind (CodeWalker `KeyBindForm`).
    capturing: bool,
}

impl ControlsWindow {
    /// Show the window if open. Changes are written to `s` immediately (like CodeWalker,
    /// which applies them to the world view at once).
    pub fn show(&mut self, ctx: &egui::Context, s: &mut ControlSettings) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Controls")
            .id(egui::Id::unique("cw_controls_window"))
            .open(&mut open)
            .resizable(true)
            .default_size([380.0, 520.0])
            .min_size([240.0, 160.0])
            .constrain(true)
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .id_salt("controls_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.contents(ui, s));
            });
        self.open = open;
    }

    fn contents(&mut self, ui: &mut egui::Ui, s: &mut ControlSettings) {
        let mut kb = s.bindings();
        let mut changed = false;
        ui.group(|ui| {
            ui.strong("Key bindings");
            egui::Grid::new("cw_keybindings")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    ui.label("Action");
                    ui.label("Key");
                    ui.end_row();
                    for b in Binding::ALL {
                        let sel = self.selected == Some(b);
                        if ui.selectable_label(sel, b.name()).clicked() {
                            self.selected = Some(b);
                            self.capturing = false;
                        }
                        ui.label(key_to_winforms(kb.get(b)));
                        ui.end_row();
                    }
                });
            ui.separator();
            match self.selected {
                None => {
                    ui.label("(No binding selected)");
                }
                Some(b) => {
                    ui.label(b.name());
                    ui.horizontal(|ui| {
                        ui.label("Key:");
                        let mut k = kb.get(b);
                        egui::ComboBox::from_id_salt("cw_keybind_combo")
                            .selected_text(key_to_winforms(k))
                            .height(300.0)
                            .show_ui(ui, |ui| {
                                for key in bindable_keys() {
                                    ui.selectable_value(&mut k, key, key_to_winforms(key));
                                }
                            });
                        if k != kb.get(b) {
                            kb.set(b, k);
                            changed = true;
                        }
                        let label = if self.capturing {
                            "Press a key..."
                        } else {
                            "..."
                        };
                        if ui
                            .button(label)
                            .on_hover_text("Bind the next key pressed")
                            .clicked()
                        {
                            self.capturing = !self.capturing;
                        }
                    });
                    if self.capturing {
                        let pressed = ui.input(|i| {
                            i.events.iter().find_map(|e| match e {
                                egui::Event::Key {
                                    key, pressed: true, ..
                                } => Some(*key),
                                _ => None,
                            })
                        });
                        if let Some(key) = pressed {
                            if key != Key::Escape {
                                kb.set(b, key);
                                changed = true;
                            }
                            self.capturing = false;
                        }
                    }
                }
            }
        });
        if changed {
            s.key_bindings = kb.to_setting();
        }
        ui.group(|ui| {
            ui.strong("Mouse settings");
            ui.horizontal(|ui| {
                ui.label("Camera sensitivity:");
                // CodeWalker shows sensitivity × 1000
                let mut v = s.camera_sensitivity * 1000.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut v)
                            .speed(0.1)
                            .range(0.1..=100.0)
                            .fixed_decimals(1),
                    )
                    .changed()
                {
                    s.camera_sensitivity = v * 0.001;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Camera smoothing:");
                ui.add(
                    egui::DragValue::new(&mut s.camera_smoothing)
                        .speed(0.1)
                        .range(0.0..=100.0)
                        .fixed_decimals(1),
                );
            });
            ui.checkbox(&mut s.mouse_invert, "Invert mouse Y axis");
            ui.label("Change speed / zoom: Mouse wheel\nRotate camera: Left drag");
        });
        ui.collapsing("XInput controller", |ui| {
            ui.checkbox(&mut s.xinput_lthumb_invert, "Invert left thumbstick Y");
            ui.checkbox(&mut s.xinput_rthumb_invert, "Invert right thumbstick Y");
            ui.add(
                egui::Slider::new(&mut s.xinput_lthumb_sensitivity, 0.1..=10.0)
                    .text("Left thumb sensitivity"),
            );
            ui.add(
                egui::Slider::new(&mut s.xinput_rthumb_sensitivity, 0.1..=10.0)
                    .text("Right thumb sensitivity"),
            );
            ui.add(egui::Slider::new(&mut s.xinput_zoom_speed, 0.1..=10.0).text("Zoom speed"));
            ui.label(
                "Left stick: move, right stick: look, LT: boost, A/LB/RB: ×5, D-pad up/down: zoom",
            );
        });
        ui.horizontal(|ui| {
            if ui.button("Reset controls").clicked() {
                let views = std::mem::take(&mut s.saved_views);
                *s = ControlSettings::default();
                s.saved_views = views;
                self.selected = None;
                self.capturing = false;
            }
            if ui.button("Done").clicked() {
                self.open = false;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_codewalker_settings() {
        let s = KeyBindings::default().to_setting();
        assert_eq!(s[0], "Move Forwards: W");
        assert_eq!(s[4], "Move Up: R");
        assert_eq!(s[5], "Move Down: F");
        assert_eq!(s[6], "Move Slower / Zoom In: Z");
        assert_eq!(s[7], "Move Faster / Zoom Out: X");
        assert_eq!(s[8], "Toggle Mouse Select: C");
        assert_eq!(s[14], "First Person Mode: P");
        let mk = KeyBindings::default().move_keys();
        assert_eq!(mk, MoveKeys::default());
    }

    #[test]
    fn parse_codewalker_collection() {
        let lines = vec![
            "Move Forwards: Up".to_string(),
            "Move Up: Space".to_string(),
            "Toggle Mouse Select: D1".to_string(),
            "garbage".to_string(),
            "Unknown: W".to_string(),
            "Move Left: ShiftKey".to_string(), // not representable: default kept
        ];
        let kb = KeyBindings::from_setting(&lines);
        assert_eq!(kb.get(Binding::MoveForward), Key::ArrowUp);
        assert_eq!(kb.get(Binding::MoveUp), Key::Space);
        assert_eq!(kb.get(Binding::ToggleMouseSelect), Key::Num1);
        assert_eq!(kb.get(Binding::MoveLeft), Key::A);
        let back = KeyBindings::from_setting(&kb.to_setting());
        assert_eq!(back, kb);
    }

    #[test]
    fn winforms_names_roundtrip() {
        for k in bindable_keys() {
            assert_eq!(key_from_winforms(&key_to_winforms(k)), Some(k), "{k:?}");
        }
        assert!(bindable_keys().len() > 60);
        assert_eq!(key_from_winforms("NumPad5"), Some(Key::Num5));
        assert_eq!(key_from_winforms("F12"), Some(Key::F12));
        assert_eq!(key_from_winforms("w"), Some(Key::W));
    }

    #[test]
    fn control_settings_json_defaults() {
        let s: ControlSettings = serde_json::from_str("{\"mouse_invert\": true}").unwrap();
        assert!(s.mouse_invert);
        assert_eq!(s.camera_sensitivity, 0.005);
        assert_eq!(s.camera_smoothing, 10.0);
        assert!(s.save_position);
        assert_eq!(s.bindings(), KeyBindings::default());
    }
}
