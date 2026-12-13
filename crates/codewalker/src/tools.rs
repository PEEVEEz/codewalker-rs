//! Tools menu windows: hash generator (`JenkGenForm`), key status / re-extraction and the
//! settings window.

use std::path::PathBuf;

use cw_core::{JenkIndex, joaat, joaat_lower};
use cw_render::egui;

use crate::game::{Game, GameStatus, Pending, reextract_keys};
use crate::settings::{Settings, config_dir, detect_game_folders, validate_game_folder};
use crate::toasts::Toasts;

pub mod audio_explorer;
pub mod convert_assets;
pub mod extract;
pub mod import_fbx;

use extract::{ExtractTool, Kind};

/// The Tools menu windows of CodeWalker (Binary search, Extract raw files / textures / scripts / shaders).
pub struct ToolWindows {
    tools: Vec<(&'static str, ExtractTool)>,
    fbx: import_fbx::ImportFbxTool,
    convert: convert_assets::ConvertAssetsTool,
    audio: audio_explorer::AudioExplorerTool,
}

impl Default for ToolWindows {
    fn default() -> Self {
        Self {
            fbx: Default::default(),
            convert: Default::default(),
            audio: Default::default(),
            tools: vec![
                ("Binary search...", ExtractTool::new(Kind::Search)),
                ("Extract raw files...", ExtractTool::new(Kind::Raw)),
                ("Extract textures...", ExtractTool::new(Kind::Textures)),
                ("Extract scripts...", ExtractTool::new(Kind::Scripts)),
                ("Extract shaders...", ExtractTool::new(Kind::Shaders)),
            ],
        }
    }
}

impl ToolWindows {
    /// Menu entries.
    pub fn menu(&mut self, ui: &mut egui::Ui) {
        for (label, t) in &mut self.tools {
            if ui.button(*label).clicked() {
                t.open = true;
                ui.close();
            }
        }
        if ui.button("Audio Explorer...").clicked() {
            self.audio.open = true;
            ui.close();
        }
        if ui.button("Asset Converter...").clicked() {
            self.convert.open = true;
            ui.close();
        }
        if ui.button("Import FBX...").clicked() {
            self.fbx.open = true;
            ui.close();
        }
    }
    /// Draw open windows.
    pub fn show(&mut self, ctx: &egui::Context, game: &Game) {
        for (_, t) in &mut self.tools {
            t.show(ctx, game.manager.as_ref());
        }
        self.fbx.show(ctx);
        self.convert.show(ctx);
        self.audio.show(ctx, game);
    }
}

/// Hash generator state.
#[derive(Default)]
pub struct HashGen {
    /// Window open.
    pub open: bool,
    input: String,
    lowercase: bool,
    lookup: String,
}

/// joaat as (hex, unsigned, signed).
pub fn hash_strings(text: &str, lowercase: bool) -> (String, u32, i32) {
    let h = if lowercase {
        joaat_lower(text)
    } else {
        joaat(text)
    };
    (format!("0x{h:08X}"), h, h as i32)
}

/// Parse a hash given as hex (`0x...`), unsigned or signed decimal.
pub fn parse_hash_input(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u32::from_str_radix(h, 16).ok();
    }
    if let Ok(v) = t.parse::<u32>() {
        return Some(v);
    }
    if let Ok(v) = t.parse::<i32>() {
        return Some(v as u32);
    }
    if t.len() == 8 {
        return u32::from_str_radix(t, 16).ok();
    }
    None
}

impl HashGen {
    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Hash generator")
            .open(&mut open)
            .default_width(420.0)
            .min_size([260.0, 160.0])
            .resizable(true)
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .id_salt("hashgen_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.label("Input text:");
                        ui.text_edit_singleline(&mut self.input);
                        ui.checkbox(
                            &mut self.lowercase,
                            "Lowercase (most game names are hashed lowercase)",
                        );
                        let (hex, u, i) = hash_strings(&self.input, self.lowercase);
                        egui::Grid::new("hashes").num_columns(3).show(ui, |ui| {
                            for (label, v) in [
                                ("Hex", hex),
                                ("Unsigned", u.to_string()),
                                ("Signed", i.to_string()),
                            ] {
                                ui.label(label);
                                ui.monospace(&v);
                                if ui.small_button("Copy").clicked() {
                                    ui.ctx().copy_text(v);
                                }
                                ui.end_row();
                            }
                        });
                        ui.separator();
                        ui.label("Reverse lookup (hex / decimal hash):");
                        ui.text_edit_singleline(&mut self.lookup);
                        match parse_hash_input(&self.lookup) {
                            Some(h) => match JenkIndex::global().get(h) {
                                Some(n) => {
                                    ui.label(format!("0x{h:08X} = {n}"));
                                }
                                None => {
                                    ui.label(format!(
                                        "0x{h:08X}: not in the index ({} names known)",
                                        JenkIndex::global().len()
                                    ));
                                }
                            },
                            None if !self.lookup.is_empty() => {
                                ui.label("not a hash");
                            }
                            None => {}
                        }
                    });
            });
        self.open = open;
    }
}

/// Key status window.
#[derive(Default)]
pub struct KeyStatus {
    /// Window open.
    pub open: bool,
    job: Option<Pending<String>>,
}

impl KeyStatus {
    /// Draw the window.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        game: &Game,
        settings: &Settings,
        toasts: &mut Toasts,
    ) {
        if let Some(j) = &mut self.job
            && let Some(r) = j.poll()
        {
            self.job = None;
            toasts.result(r);
        }
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Keys")
            .open(&mut open)
            .default_width(460.0)
            .min_size([260.0, 140.0])
            .resizable(true)
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .id_salt("keys_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let k = cw_crypto::global();
                        ui.label(match &k {
                            Some(k) => format!(
                                "Keys loaded: AES key, {} NG keys, NG tables, hash LUT.",
                                k.ng_keys.len()
                            ),
                            None => "No keys loaded.".into(),
                        });
                        ui.label(&game.keys_info);
                        let cache = settings.key_cache_path();
                        ui.label(format!(
                            "Key cache: {} ({})",
                            cache.display(),
                            if cache.exists() { "exists" } else { "missing" }
                        ));
                        ui.label(format!(
                            "Executable: {}",
                            cw_crypto::exe_name(settings.gen9)
                        ));
                        ui.separator();
                        let can = settings.game_folder.is_some() && self.job.is_none();
                        if ui
                            .add_enabled(
                                can,
                                egui::Button::new("Re-extract keys from the game executable"),
                            )
                            .clicked()
                            && let Some(folder) = settings.game_folder.clone()
                        {
                            let gen9 = settings.gen9;
                            self.job =
                                Some(Pending::spawn_thread(ctx, "extracting keys", move || {
                                    reextract_keys(folder, gen9, cache)
                                }));
                        }
                        if self.job.is_some() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Extracting keys (this can take a minute)...");
                            });
                        }
                    });
            });
        self.open = open;
    }
}

/// Settings window state (edits a copy, applied on Save).
#[derive(Default)]
pub struct SettingsWindow {
    /// Window open.
    pub open: bool,
    draft: Option<Settings>,
    folder_text: String,
    detected: Option<Vec<(PathBuf, bool)>>,
    pick: Option<Pending<Option<PathBuf>>>,
}

/// What the settings window asks the app to do.
#[allow(clippy::large_enum_variant)] // short-lived UI result
pub enum SettingsResult {
    /// Nothing.
    None,
    /// Save these settings and reload the game.
    Apply(Settings),
}

impl SettingsWindow {
    /// Open with the current settings.
    pub fn open_with(&mut self, s: &Settings) {
        self.open = true;
        self.folder_text = s
            .game_folder
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.draft = Some(s.clone());
    }

    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context, dlc_names: &[String]) -> SettingsResult {
        if let Some(p) = &mut self.pick
            && let Some(r) = p.poll()
        {
            self.pick = None;
            if let Ok(Some(path)) = r {
                self.folder_text = path.display().to_string();
                if let (Some(d), Ok(info)) = (&mut self.draft, validate_game_folder(&path)) {
                    d.gen9 = info.gen9;
                }
            }
        }
        if !self.open {
            return SettingsResult::None;
        }
        let mut result = SettingsResult::None;
        let mut open = self.open;
        let mut close = false;
        egui::Window::new("Settings")
            .open(&mut open)
            .default_width(520.0)
            .min_size([300.0, 200.0])
            .resizable(true)
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .id_salt("settings_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let Some(d) = &mut self.draft else { return };
                        ui.label("GTA V folder:");
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.folder_text)
                                    .desired_width(360.0),
                            );
                            if ui
                                .add_enabled(self.pick.is_none(), egui::Button::new("Browse..."))
                                .clicked()
                            {
                                self.pick =
                                    Some(Pending::spawn_thread(ctx, "picking folder", || {
                                        Ok(rfd::FileDialog::new().pick_folder())
                                    }));
                            }
                            if ui.button("Detect").clicked() {
                                self.detected = Some(
                                    detect_game_folders()
                                        .into_iter()
                                        .map(|(p, i)| (p, i.gen9))
                                        .collect(),
                                );
                            }
                        });
                        if let Some(det) = &self.detected {
                            if det.is_empty() {
                                ui.label("No installation found in the common locations.");
                            }
                            for (p, g9) in det {
                                if ui
                                    .button(format!(
                                        "{}{}",
                                        p.display(),
                                        if *g9 { " (Enhanced)" } else { "" }
                                    ))
                                    .clicked()
                                {
                                    self.folder_text = p.display().to_string();
                                    d.gen9 = *g9;
                                }
                            }
                        }
                        let folder = PathBuf::from(self.folder_text.trim());
                        if !self.folder_text.trim().is_empty() {
                            match validate_game_folder(&folder) {
                                Ok(i) => ui.colored_label(
                                    egui::Color32::LIGHT_GREEN,
                                    format!(
                                        "OK: {} archives in the folder{}",
                                        i.root_rpfs,
                                        if i.gen9 {
                                            ", Enhanced edition detected"
                                        } else {
                                            ""
                                        }
                                    ),
                                ),
                                Err(e) => ui.colored_label(egui::Color32::LIGHT_RED, e),
                            };
                        }
                        ui.checkbox(&mut d.gen9, "GTA V Enhanced (gen9, GTA5_Enhanced.exe)");
                        ui.checkbox(&mut d.enable_mods, "Enable mods folder");
                        ui.horizontal(|ui| {
                            ui.label("DLC level:");
                            egui::ComboBox::from_id_salt("dlc_level")
                                .selected_text(if d.dlc_level.is_empty() {
                                    "(latest)"
                                } else {
                                    d.dlc_level.as_str()
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut d.dlc_level,
                                        String::new(),
                                        "(latest)",
                                    );
                                    for n in dlc_names {
                                        ui.selectable_value(&mut d.dlc_level, n.clone(), n);
                                    }
                                });
                            ui.text_edit_singleline(&mut d.dlc_level);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Key cache:");
                            let mut t = d
                                .key_cache
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default();
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut t)
                                        .hint_text("(default)")
                                        .desired_width(320.0),
                                )
                                .changed()
                            {
                                d.key_cache =
                                    (!t.trim().is_empty()).then(|| PathBuf::from(t.trim()));
                            }
                        });
                        // CodeWalker's Advanced tab: GPU cache time, GPU flush time, Geometry
                        // cache, Texture cache
                        ui.separator();
                        ui.strong("Advanced");
                        egui::Grid::new("settings_gpu_cache")
                            .num_columns(2)
                            .show(ui, |ui| {
                                ui.label("GPU cache time:");
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut d.gpu_cache_time)
                                            .range(0.1..=10.0)
                                            .speed(0.1)
                                            .fixed_decimals(1),
                                    );
                                    ui.label(
                                        "The minimum duration, in seconds, that resources will \
                                         remain loaded in graphics memory.",
                                    );
                                });
                                ui.end_row();
                                ui.label("GPU flush time:");
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut d.gpu_flush_time)
                                            .range(0.01..=10.0)
                                            .speed(0.01)
                                            .fixed_decimals(2),
                                    );
                                    ui.label(
                                        "The minimum duration, in seconds, between unloading \
                                         batches of resources from graphics memory.",
                                    );
                                });
                                ui.end_row();
                                ui.label("Geometry cache:");
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut d.gpu_geometry_cache_mb)
                                            .range(256..=4096)
                                            .speed(16.0),
                                    );
                                    ui.label("Maximum geometry graphics memory usage, in MB.");
                                });
                                ui.end_row();
                                ui.label("Texture cache:");
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut d.gpu_texture_cache_mb)
                                            .range(256..=8192)
                                            .speed(32.0),
                                    );
                                    ui.label("Maximum texture graphics memory usage, in MB.");
                                });
                                ui.end_row();
                            });
                        ui.label(format!("Settings are stored in {}", config_dir().display()));
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Save and reload game").clicked() {
                                let mut s = d.clone();
                                s.game_folder =
                                    (!self.folder_text.trim().is_empty()).then_some(folder.clone());
                                result = SettingsResult::Apply(s);
                                close = true;
                            }
                            if ui.button("Cancel").clicked() {
                                close = true;
                            }
                        });
                    });
            });
        self.open = open && !close;
        result
    }
}

/// Status line for the game.
pub fn game_status_text(game: &Game, settings: &Settings) -> String {
    match &game.status {
        GameStatus::Idle => match &settings.game_folder {
            Some(f) => format!("Game folder {} not loaded", f.display()),
            None => "No game folder set".into(),
        },
        GameStatus::Loading => game.status_line.lock().clone(),
        GameStatus::Ready => game.status_line.lock().clone(),
        GameStatus::Failed(e) => format!("Game load failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_parse_and_format() {
        assert_eq!(parse_hash_input("0x0000000A"), Some(10));
        assert_eq!(parse_hash_input("4294967295"), Some(u32::MAX));
        assert_eq!(parse_hash_input("-1"), Some(u32::MAX));
        assert_eq!(parse_hash_input("hello"), None);
        let (hex, u, i) = hash_strings("ABC", true);
        assert_eq!(u, joaat("abc"));
        assert_eq!(hex, format!("0x{:08X}", joaat("abc")));
        assert_eq!(i, joaat("abc") as i32);
    }
}
