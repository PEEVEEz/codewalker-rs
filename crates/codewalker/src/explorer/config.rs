//! Persistent explorer options (`<config dir>/codewalker-rs/explorer.json`): the equivalents of
//! `Settings.Default.RPFExplorer*` (start in edit mode, start folder, extra folders) plus the
//! list view mode and theme.

use serde::{Deserialize, Serialize};

use crate::settings::config_dir;

/// List view mode (`System.Windows.Forms.View`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewKind {
    /// Large icons.
    LargeIcons,
    /// Small icons.
    SmallIcons,
    /// List.
    List,
    /// Details table.
    #[default]
    Details,
}

/// Explorer colour theme (View → Theme).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExplorerTheme {
    /// Follow the application (CodeWalker "Windows" theme).
    #[default]
    Windows,
    /// Dark blue.
    Blue,
    /// Light.
    Light,
    /// Dark.
    Dark,
}

/// Saved explorer options.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ExplorerConfig {
    /// Options → Start in Edit mode.
    pub start_in_edit_mode: bool,
    /// Options → Start in Folder (game relative path, empty = default).
    pub start_folder: String,
    /// Folders opened with File → Open Folder... (recent folders).
    pub extra_folders: Vec<String>,
    /// List view mode.
    pub view: ViewKind,
    /// Theme.
    pub theme: ExplorerTheme,
    /// Keep NG / AES archive encryption when editing instead of asking to convert to OPEN.
    pub keep_encryption: bool,
    /// Last folder used for extraction / import dialogs.
    pub last_folder: String,
}

impl Default for ExplorerConfig {
    fn default() -> Self {
        Self {
            start_in_edit_mode: false,
            start_folder: String::new(),
            extra_folders: Vec::new(),
            view: ViewKind::Details,
            theme: ExplorerTheme::Windows,
            keep_encryption: false,
            last_folder: String::new(),
        }
    }
}

impl ExplorerConfig {
    fn path() -> std::path::PathBuf {
        config_dir().join("explorer.json")
    }

    /// Load (defaults when missing or broken).
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Save (errors are only logged).
    pub fn save(&self) {
        let p = Self::path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        match serde_json::to_string_pretty(self) {
            Ok(s) => {
                if let Err(e) = std::fs::write(&p, s) {
                    log::warn!("could not save {}: {e}", p.display());
                }
            }
            Err(e) => log::warn!("could not serialize explorer options: {e}"),
        }
    }

    /// Remember an extra folder (most recent first, at most 10).
    pub fn add_folder(&mut self, f: &str) {
        self.extra_folders.retain(|x| !x.eq_ignore_ascii_case(f));
        self.extra_folders.insert(0, f.to_string());
        self.extra_folders.truncate(10);
    }
}
