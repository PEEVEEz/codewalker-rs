//! Helpers for the `#[ignore]` real-data tests (`GTA_FOLDER`, keys cache in `%APPDATA%`).
#![allow(dead_code)]

use std::sync::Arc;

use cw_rpf::{RpfManager, RpfManagerOptions};

/// Open the game folder from `GTA_FOLDER` (or the default Epic path). `None` when unavailable.
pub fn open_game() -> Option<RpfManager> {
    let folder = std::env::var("GTA_FOLDER")
        .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string());
    if !std::path::Path::new(&folder).exists() {
        eprintln!("game folder not found: {folder}");
        return None;
    }
    let cache = dirs::config_dir()?.join("codewalker-rs").join("keys.bin");
    let keys = cw_crypto::GtaKeys::load_cache(&cache).ok()?;
    let keys = Arc::new(keys);
    cw_crypto::set_global_arc(keys.clone());
    let opts = RpfManagerOptions {
        keys: Some(keys),
        key_cache: Some(cache),
        ..Default::default()
    };
    RpfManager::init(&folder, &opts).ok()
}
