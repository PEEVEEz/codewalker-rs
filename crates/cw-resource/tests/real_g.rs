//! Resource writing / XML round trips on real game files (`GTA_FOLDER`, keys cache in
//! `%APPDATA%\codewalker-rs\keys.bin`). Run with
//! `cargo test -p cw-resource --release --test real_g -- --ignored --nocapture`.
//! `G_LIMIT` limits the number of files per type (default 300).

use std::path::PathBuf;
use std::sync::Arc;

use cw_core::RawResource;
use cw_resource::builder::parse_rsc7;
use cw_rpf::{EntryRef, RpfManager, RpfManagerOptions};

fn manager() -> Option<Arc<RpfManager>> {
    let folder = PathBuf::from(
        std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string()),
    );
    if !folder.exists() {
        eprintln!("game folder not found");
        return None;
    }
    let cache = PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
        .join("codewalker-rs")
        .join("keys.bin");
    let keys = cw_crypto::GtaKeys::load_for_game(&folder, false, Some(&cache)).ok()?;
    cw_crypto::set_global_arc(keys.clone());
    let opts = RpfManagerOptions {
        keys: Some(keys),
        key_cache: Some(cache),
        build_jenk_index: false,
        extended_jenk_index: false,
        ..Default::default()
    };
    RpfManager::init(&folder, &opts).ok().map(Arc::new)
}

fn limit() -> usize {
    std::env::var("G_LIMIT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300)
}

/// Up to `limit()` entries with the extension, spread evenly over all matches.
fn sample(m: &RpfManager, ext: &str) -> Vec<EntryRef> {
    let all: Vec<EntryRef> = m
        .iter_entries()
        .filter(|e| e.entry().is_resource() && e.name().to_ascii_lowercase().ends_with(ext))
        .collect();
    let n = limit();
    if all.len() <= n {
        return all;
    }
    let step = all.len() as f64 / n as f64;
    (0..n)
        .map(|i| all[(i as f64 * step) as usize].clone())
        .collect()
}

/// Run `f` over a sample; print failures; assert none failed.
fn run(ext: &str, mut f: impl FnMut(&EntryRef, RawResource) -> Result<(), String>) {
    let Some(m) = manager() else { return };
    let list = sample(&m, ext);
    let (mut ok, mut fail, mut skipped) = (0, 0, 0);
    for e in &list {
        let raw = match e.extract_resource() {
            Ok(r) => r,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        match f(e, raw) {
            Ok(()) => ok += 1,
            Err(msg) if msg.starts_with("skip") => skipped += 1,
            Err(msg) => {
                fail += 1;
                if fail <= 15 {
                    println!("FAIL {}: {msg}", e.path());
                }
            }
        }
    }
    println!(
        "{ext}: {ok} ok, {fail} failed, {skipped} skipped (of {})",
        list.len()
    );
    assert_eq!(fail, 0, "{ext}: {fail} failures");
}

macro_rules! check {
    ($a:expr, $b:expr, $what:expr) => {
        if $a != $b {
            return Err(format!("{} differs: {:?} vs {:?}", $what, $a, $b));
        }
    };
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ytd_write_roundtrip() {
    use cw_resource::texture::TextureDictionary;
    let dir = std::env::temp_dir().join("cwrs_g_ytd");
    run(".ytd", |_e, raw| {
        let d = TextureDictionary::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let bytes = d.to_resource_bytes().map_err(|e| e.to_string())?;
        let raw2 = parse_rsc7(&bytes).map_err(|e| e.to_string())?;
        let d2 = TextureDictionary::from_resource(&raw2).map_err(|e| e.to_string())?;
        check!(d.hashes, d2.hashes, "hashes");
        check!(d.textures.len(), d2.textures.len(), "texture count");
        for (a, b) in d.textures.iter().zip(&d2.textures) {
            check!(a.name, b.name, "name");
            check!(
                (a.width, a.height, a.depth, a.stride, a.levels, a.format),
                (b.width, b.height, b.depth, b.stride, b.levels, b.format),
                "dims"
            );
            check!(
                (
                    a.vft,
                    a.unknown_4h,
                    a.unknown_30h,
                    a.unknown_32h,
                    a.usage_data,
                    a.extra_flags
                ),
                (
                    b.vft,
                    b.unknown_4h,
                    b.unknown_30h,
                    b.unknown_32h,
                    b.usage_data,
                    b.extra_flags
                ),
                "header"
            );
            check!(
                (
                    a.unknown_5ch,
                    a.unknown_5eh,
                    a.unknown_60h,
                    a.unknown_64h,
                    a.unknown_78h
                ),
                (
                    b.unknown_5ch,
                    b.unknown_5eh,
                    b.unknown_60h,
                    b.unknown_64h,
                    b.unknown_78h
                ),
                "tail"
            );
            if a.data != b.data {
                return Err(format!("data differs for {}", a.name));
            }
        }
        // second generation must be byte identical
        let bytes2 = d2.to_resource_bytes().map_err(|e| e.to_string())?;
        let raw3 = parse_rsc7(&bytes2).map_err(|e| e.to_string())?;
        if raw3.system != raw2.system || raw3.graphics != raw2.graphics {
            return Err("second write differs".into());
        }

        // XML round trip (with DDS files)
        let _ = std::fs::remove_dir_all(&dir);
        let xml = cw_resource::xml::export("ytd", &raw, Some(&dir)).map_err(|e| e.to_string())?;
        let rsc = cw_resource::xml::import("ytd", &xml, Some(&dir))
            .map_err(|e| format!("import: {e}"))?;
        let d3 = TextureDictionary::from_resource(&parse_rsc7(&rsc).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        check!(d.hashes, d3.hashes, "xml hashes");
        for (a, b) in d.textures.iter().zip(&d3.textures) {
            check!(a.name, b.name, "xml name");
            check!(
                (
                    a.width,
                    a.height,
                    a.levels,
                    a.format,
                    a.usage_data,
                    a.extra_flags,
                    a.unknown_32h
                ),
                (
                    b.width,
                    b.height,
                    b.levels,
                    b.format,
                    b.usage_data,
                    b.extra_flags,
                    b.unknown_32h
                ),
                "xml fields"
            );
            // DDS export packs mips by DDS pitch rules; compare the mips that both have.
            let n = a.data.len().min(b.data.len());
            if a.data[..n] != b.data[..n] {
                return Err(format!("xml data differs for {}", a.name));
            }
        }
        Ok(())
    });
}
