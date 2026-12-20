//! Persistent user settings (`<config dir>/codewalker-rs/settings.json`) and game folder
//! detection / validation.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Maximum number of remembered recent files.
const MAX_RECENT: usize = 12;

/// User settings, saved as JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// GTA V installation folder.
    pub game_folder: Option<PathBuf>,
    /// The installation is GTA V Enhanced (gen9, `gta5_enhanced.exe`).
    pub gen9: bool,
    /// Key cache file; `None` uses the default location next to the settings.
    pub key_cache: Option<PathBuf>,
    /// DLC level to load ("" = all / latest). Used by the world view.
    pub dlc_level: String,
    /// Prefer files from the `mods` folder.
    pub enable_mods: bool,
    /// Recently opened loose files.
    pub recent_files: Vec<PathBuf>,
    /// World view: last camera position.
    pub world_camera: Option<[f32; 3]>,
    /// World view: LOD distance multiplier.
    pub lod_multiplier: f32,
    /// World view: controls, camera and key bindings (CodeWalker control settings).
    pub controls: crate::world::keybindings::ControlSettings,
    /// World view: values of the tools panel (View / Options tabs).
    pub world_panel: crate::world::tool_panel::PanelSettings,
    /// World view: seconds a model stays on the GPU after it was last drawn before the cache
    /// limits may evict it (CodeWalker `GPUCacheTime`).
    pub gpu_cache_time: f32,
    /// World view: seconds between the passes that unload models over the cache limits
    /// (CodeWalker `GPUCacheFlushTime`).
    pub gpu_flush_time: f32,
    /// World view: geometry cache limit in MB (CodeWalker `GPUGeometryCacheSize`).
    pub gpu_geometry_cache_mb: u32,
    /// World view: texture cache limit in MB (CodeWalker `GPUTextureCacheSize`).
    pub gpu_texture_cache_mb: u32,
    /// Object browser: favourite archetypes (name hashes).
    pub favorite_objects: Vec<u32>,
    /// Object browser: favourite vehicles (model name hashes).
    pub favorite_vehicles: Vec<u32>,
    /// Object browser: favourite peds (name hashes).
    pub favorite_peds: Vec<u32>,
    /// Object browser: keep the pictures on disk.
    pub object_pictures_on_disk: bool,
}

/// Default geometry cache limit in MB. CodeWalker's is 512; ours also keeps a position only copy
/// of every opaque mesh for the shadow passes, so it is 1.5 times as large.
pub const DEFAULT_GEOMETRY_CACHE_MB: u32 = 768;
/// Default texture cache limit in MB (CodeWalker: 1024).
pub const DEFAULT_TEXTURE_CACHE_MB: u32 = 1024;

impl Default for Settings {
    fn default() -> Self {
        Self {
            game_folder: None,
            gen9: false,
            key_cache: None,
            dlc_level: String::new(),
            enable_mods: false,
            recent_files: Vec::new(),
            world_camera: None,
            lod_multiplier: 1.0,
            controls: Default::default(),
            world_panel: Default::default(),
            gpu_cache_time: 1.0,
            gpu_flush_time: 0.1,
            gpu_geometry_cache_mb: DEFAULT_GEOMETRY_CACHE_MB,
            gpu_texture_cache_mb: DEFAULT_TEXTURE_CACHE_MB,
            favorite_objects: Vec::new(),
            favorite_vehicles: Vec::new(),
            favorite_peds: Vec::new(),
            object_pictures_on_disk: true,
        }
    }
}

/// `<config dir>/codewalker-rs`.
pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("codewalker-rs")
}

impl Settings {
    /// Path of the settings file.
    pub fn path() -> PathBuf {
        config_dir().join("settings.json")
    }

    /// Load the settings; missing or broken files give the defaults (logged).
    pub fn load() -> Settings {
        let p = Self::path();
        match std::fs::read_to_string(&p) {
            Ok(s) => Self::from_json(&s).unwrap_or_else(|e| {
                log::warn!("ignoring broken settings file {}: {e}", p.display());
                Settings::default()
            }),
            Err(_) => Settings::default(),
        }
    }

    /// Parse settings JSON.
    pub fn from_json(s: &str) -> Result<Settings, String> {
        serde_json::from_str(s).map_err(|e| e.to_string())
    }

    /// Serialise to pretty JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }

    /// Write the settings file.
    pub fn save(&self) -> Result<(), String> {
        let p = Self::path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::write(&p, self.to_json()).map_err(|e| format!("{}: {e}", p.display()))
    }

    /// The effective key cache path.
    pub fn key_cache_path(&self) -> PathBuf {
        self.key_cache.clone().unwrap_or_else(|| {
            let name = if self.gen9 {
                "keys_gen9.bin"
            } else {
                "keys.bin"
            };
            config_dir().join(name)
        })
    }

    /// Remember a recent file (most recent first, no duplicates).
    pub fn add_recent(&mut self, p: &Path) {
        self.recent_files.retain(|x| x != p);
        self.recent_files.insert(0, p.to_path_buf());
        self.recent_files.truncate(MAX_RECENT);
    }
}

/// Result of checking a game folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameFolderInfo {
    /// Enhanced edition (`gta5_enhanced.exe` present).
    pub gen9: bool,
    /// Number of `.rpf` files directly in the folder.
    pub root_rpfs: usize,
}

/// Check that `p` looks like a GTA V installation: it needs the game executable
/// (`GTA5.exe` or `GTA5_Enhanced.exe`) and at least one archive.
pub fn validate_game_folder(p: &Path) -> Result<GameFolderInfo, String> {
    if !p.is_dir() {
        return Err(format!("{} is not a folder", p.display()));
    }
    let mut legacy_exe = false;
    let mut gen9_exe = false;
    let mut root_rpfs = 0;
    let rd = std::fs::read_dir(p).map_err(|e| format!("{}: {e}", p.display()))?;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_lowercase();
        match name.as_str() {
            "gta5.exe" => legacy_exe = true,
            "gta5_enhanced.exe" => gen9_exe = true,
            n if n.ends_with(".rpf") => root_rpfs += 1,
            _ => {}
        }
    }
    if !legacy_exe && !gen9_exe {
        return Err(format!(
            "{}: GTA5.exe / GTA5_Enhanced.exe not found (is the installation complete?)",
            p.display()
        ));
    }
    if root_rpfs == 0 {
        return Err(format!(
            "{}: no .rpf archives found (is the installation complete?)",
            p.display()
        ));
    }
    Ok(GameFolderInfo {
        gen9: gen9_exe && !legacy_exe,
        root_rpfs,
    })
}

/// Common install locations (Steam, Epic, Rockstar launcher) for both editions.
pub fn candidate_game_folders() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let roots = [
        r"C:\Program Files\Epic Games",
        r"D:\Program Files\Epic Games",
        r"C:\Program Files\Rockstar Games",
        r"D:\Program Files\Rockstar Games",
        r"C:\Program Files (x86)\Steam\steamapps\common",
        r"C:\Program Files\Steam\steamapps\common",
        r"D:\Steam\steamapps\common",
        r"D:\SteamLibrary\steamapps\common",
        r"E:\SteamLibrary\steamapps\common",
        r"D:\Games",
        r"E:\Games",
    ];
    let names = [
        "GTAV",
        "GTAV Enhanced",
        "GTAVEnhanced",
        "Grand Theft Auto V",
        "Grand Theft Auto V Enhanced",
    ];
    for r in roots {
        for n in names {
            out.push(Path::new(r).join(n));
        }
    }
    out
}

/// Candidate folders that pass [`validate_game_folder`].
pub fn detect_game_folders() -> Vec<(PathBuf, GameFolderInfo)> {
    candidate_game_folders()
        .into_iter()
        .filter_map(|p| validate_game_folder(&p).ok().map(|i| (p, i)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip() {
        let mut s = Settings {
            game_folder: Some(PathBuf::from(r"C:\Games\GTAV")),
            gen9: true,
            dlc_level: "mpchristmas3".into(),
            enable_mods: true,
            lod_multiplier: 2.5,
            world_camera: Some([1.0, 2.0, 3.0]),
            ..Default::default()
        };
        s.add_recent(Path::new("a.ydr"));
        s.add_recent(Path::new("b.ytd"));
        s.add_recent(Path::new("a.ydr"));
        assert_eq!(
            s.recent_files,
            vec![PathBuf::from("a.ydr"), PathBuf::from("b.ytd")]
        );
        let back = Settings::from_json(&s.to_json()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn settings_missing_fields_use_defaults() {
        let s = Settings::from_json(r#"{"gen9": true}"#).unwrap();
        assert!(s.gen9);
        assert_eq!(s.game_folder, None);
        assert_eq!(s.lod_multiplier, 1.0);
        assert!(Settings::from_json("not json").is_err());
    }

    #[test]
    fn validate_rejects_non_game_folder() {
        let dir = std::env::temp_dir().join("cw_app_test_not_a_game");
        let _ = std::fs::create_dir_all(&dir);
        assert!(validate_game_folder(&dir).is_err());
        std::fs::write(dir.join("GTA5_Enhanced.exe"), b"x").unwrap();
        assert!(validate_game_folder(&dir).is_err()); // no rpf yet
        std::fs::write(dir.join("common.rpf"), b"x").unwrap();
        let info = validate_game_folder(&dir).unwrap();
        assert!(info.gen9);
        assert_eq!(info.root_rpfs, 1);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(validate_game_folder(&dir).is_err());
    }
}
