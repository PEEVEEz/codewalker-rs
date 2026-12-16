//! Tools menu windows: hash generator (`JenkGenForm`), key status / re-extraction and the
//! settings window.

use std::path::PathBuf;

use cw_core::{JenkIndex, joaat};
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

/// Input encoding of the hash generator (`JenkHashInputEncoding`).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum HashEncoding {
    /// UTF-8 bytes (default).
    #[default]
    Utf8,
    /// ASCII bytes; characters outside ASCII become `?` like .NET's `ASCIIEncoding`.
    Ascii,
}

/// Hash generator state (`JenkGenForm`).
#[derive(Default)]
pub struct HashGen {
    /// Window open.
    pub open: bool,
    input: String,
    encoding: HashEncoding,
}

/// `JenkHash.GenHash(text, encoding)`: joaat of the encoded bytes, never lowercased.
pub fn hash_with_encoding(text: &str, enc: HashEncoding) -> u32 {
    match enc {
        HashEncoding::Utf8 => joaat(text),
        HashEncoding::Ascii => {
            let bytes: Vec<u8> = text
                .chars()
                .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
                .collect();
            cw_core::joaat_bytes(&bytes)
        }
    }
}

/// joaat as (hex, unsigned, signed); hex is `0x` + upper case hex without padding (`JenkHash.HashHex`).
pub fn hash_strings(text: &str, enc: HashEncoding) -> (String, u32, i32) {
    let h = hash_with_encoding(text, enc);
    (format!("0x{h:X}"), h, h as i32)
}

impl HashGen {
    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Jenkins Hash Generator")
            .open(&mut open)
            .default_width(420.0)
            .min_size([260.0, 140.0])
            .resizable(true)
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .id_salt("hashgen_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.label("Input:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.input)
                                .desired_width(f32::INFINITY),
                        );
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.encoding, HashEncoding::Utf8, "UTF-8");
                            ui.radio_value(&mut self.encoding, HashEncoding::Ascii, "ASCII");
                        });
                        let (hex, u, i) = hash_strings(&self.input, self.encoding);
                        ui.label("Hash:");
                        egui::Grid::new("hashes").num_columns(2).show(ui, |ui| {
                            for (label, v) in [
                                ("Hex", hex),
                                ("Signed", i.to_string()),
                                ("Unsigned", u.to_string()),
                            ] {
                                ui.label(label);
                                ui.add(
                                    egui::TextEdit::singleline(&mut v.as_str())
                                        .desired_width(f32::INFINITY),
                                );
                                ui.end_row();
                            }
                        });
                    });
            });
        self.open = open;
    }
}

/// Jenkins hash lookup state (`JenkIndForm`).
pub struct JenkInd {
    /// Window open.
    pub open: bool,
    hash: String,
    mode: HashInput,
    touched: bool,
    extra: std::collections::HashMap<u32, String>,
    message: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HashInput {
    Hex,
    Unsigned,
    Signed,
}

impl Default for JenkInd {
    fn default() -> Self {
        Self {
            open: false,
            hash: String::new(),
            mode: HashInput::Hex,
            touched: false,
            extra: Default::default(),
            message: None,
        }
    }
}

/// `FindHash`: (status label text, match text) for the entered hash. `extra` holds the strings
/// imported with "Load strings...".
fn find_hash(
    text: &str,
    mode: HashInput,
    extra: &std::collections::HashMap<u32, String>,
) -> (String, String) {
    let parsed = match mode {
        // Convert.ToUInt32(s, 16) accepts an optional 0x prefix
        HashInput::Hex => {
            let t = text
                .strip_prefix("0x")
                .or_else(|| text.strip_prefix("0X"))
                .unwrap_or(text);
            u32::from_str_radix(t, 16).map_err(|_| "Invalid hex value!")
        }
        HashInput::Unsigned => text
            .trim()
            .parse::<u32>()
            .map_err(|_| "Invalid unsigned int value!"),
        HashInput::Signed => text
            .trim()
            .parse::<i32>()
            .map(|v| v as u32)
            .map_err(|_| "Invalid signed int value!"),
    };
    let hash = match parsed {
        Ok(h) => h,
        Err(e) => return (e.into(), String::new()),
    };
    let status = format!("{hash:08X}");
    let str = JenkIndex::global().get(hash).filter(|s| !s.is_empty());
    let ext = extra.get(&hash).filter(|s| !s.is_empty());
    // GlobalText / StatsNames are not indexed by this app, so only the JenkIndex and the
    // imported strings can match.
    let m = if let Some(s) = str {
        s
    } else if let Some(e) = ext {
        format!("Extra strings match:\r\n{e}")
    } else {
        "[No match found]".into()
    };
    (status, m)
}

impl JenkInd {
    /// Draw the window.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Jenkins Hash Lookup")
            .open(&mut open)
            .default_width(420.0)
            .min_size([300.0, 220.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Hash:");
                    if ui
                        .add(egui::TextEdit::singleline(&mut self.hash).desired_width(220.0))
                        .changed()
                    {
                        self.touched = true;
                    }
                });
                ui.horizontal(|ui| {
                    let before = self.mode;
                    ui.radio_value(&mut self.mode, HashInput::Hex, "Hex");
                    ui.radio_value(&mut self.mode, HashInput::Unsigned, "Unsigned");
                    ui.radio_value(&mut self.mode, HashInput::Signed, "Signed");
                    if before != self.mode {
                        self.touched = true;
                    }
                });
                // the lookup follows every text / radio change, so recompute each frame
                let (status, mut matched) = if !self.touched {
                    ("-".to_string(), String::new())
                } else {
                    find_hash(&self.hash, self.mode, &self.extra)
                };
                ui.label("Text:");
                ui.add(
                    egui::TextEdit::multiline(&mut matched)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
                ui.label(status);
                ui.horizontal(|ui| {
                    if ui.button("Load strings...").clicked()
                        && let Some(p) = rfd::FileDialog::new()
                            .add_filter("Text files", &["txt"])
                            .add_filter("All files", &["*"])
                            .pick_file()
                    {
                        self.message = Some(match std::fs::read_to_string(&p) {
                            Ok(txt) => {
                                let lines: Vec<&str> = txt.split('\n').collect();
                                for line in &lines {
                                    let mut s = line.trim();
                                    let b = s.as_bytes();
                                    if b.len() > 2 && b[0] == b'"' && b[b.len() - 1] == b'"' {
                                        s = &s[1..s.len() - 1];
                                    }
                                    self.extra.insert(joaat(s), s.to_string());
                                }
                                format!("{} strings imported successfully.", lines.len())
                            }
                            Err(_) => "Error reading file.".into(),
                        });
                    }
                    if ui.button("Save strings...").clicked()
                        && let Some(p) = rfd::FileDialog::new()
                            .add_filter("Text files", &["txt"])
                            .add_filter("All files", &["*"])
                            .save_file()
                    {
                        let lines: Vec<String> = JenkIndex::global()
                            .entries()
                            .into_iter()
                            .map(|(_, s)| s)
                            .collect();
                        let mut out = lines.join("\r\n");
                        out.push_str("\r\n");
                        self.message = Some(match std::fs::write(&p, out) {
                            Ok(()) => format!("{} strings exported successfully.", lines.len()),
                            Err(_) => "Error saving strings file.".into(),
                        });
                    }
                });
            });
        let mut dismiss = false;
        if let Some(m) = &self.message {
            egui::Window::new("Jenkins Hash Lookup message")
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(m);
                    if ui.button("OK").clicked() {
                        dismiss = true;
                    }
                });
        }
        if dismiss {
            self.message = None;
        }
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
        let (hex, u, i) = hash_strings("ABC", HashEncoding::Utf8);
        assert_eq!(u, joaat("ABC"));
        assert_eq!(hex, format!("0x{:X}", joaat("ABC")));
        assert_eq!(i, joaat("ABC") as i32);
        // no zero padding
        assert!(hash_strings("", HashEncoding::Utf8).0 == "0x0");
        // ASCII turns non-ASCII characters into ?
        assert_eq!(
            hash_with_encoding("\u{e9}", HashEncoding::Ascii),
            joaat("?")
        );
        let m = Default::default();
        assert_eq!(find_hash("zz", HashInput::Hex, &m).0, "Invalid hex value!");
        assert_eq!(find_hash("-1", HashInput::Signed, &m).0, "FFFFFFFF");
    }
}
