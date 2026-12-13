//! Model view for drawable files (`WorldForm.RenderSingleItem`).
//!
//! When the model name is neither an archetype nor a ymap, CodeWalker looks for a `.ydr` and then a
//! `.yft` of that name and renders the drawable directly (`RenderDrawable` / `RenderFragment`).
//! This module builds the [`VisibleEntity`] values for that case; a `.ydd` shows every drawable
//! of the dictionary side by side. The entities use `ymap_hash` 0 and the drawable index as
//! `entity_index`, so selection and the info panel treat them like any other entity.

use std::sync::Arc;

use cw_world::{Archetype, DrawableRef, GameFileCache, LodLevel, VisibleEntity};
use glam::{Mat4, Vec3};

/// Entities of a standalone drawable named by `hash`, or `None` when the name is an archetype or a
/// ymap (the world handles those) or no drawable file has this name. An empty list means the
/// file is still loading.
pub fn standalone_entities(
    cache: &Arc<GameFileCache>,
    hash: u32,
    cam: Vec3,
) -> Option<Vec<VisibleEntity>> {
    if hash == 0 || cache.archetype(hash).is_some() || cache.ymap_entry(hash).is_some() {
        return None;
    }
    // same order as CodeWalker: ydr, then yft; a ydd is the extension
    let items: Vec<(u32, DrawableRef)> = if cache.ydr_entry(hash).is_some() {
        match cache.request_ydr(hash).loaded() {
            Some(d) => vec![(hash, DrawableRef::Drawable(d))],
            None => Vec::new(),
        }
    } else if cache.yft_entry(hash).is_some() {
        match cache.request_yft(hash).loaded() {
            Some(f) if f.drawable.is_some() => vec![(hash, DrawableRef::Frag(f))],
            _ => Vec::new(),
        }
    } else if cache.ydd_entry(hash).is_some() {
        match cache.request_ydd(hash).loaded() {
            Some(d) => (0..d.drawables.len())
                .map(|i| {
                    let h = d.hashes.get(i).copied().unwrap_or(hash);
                    (h, DrawableRef::Dict(d.clone(), i))
                })
                .collect(),
            None => Vec::new(),
        }
    } else {
        return None;
    };
    Some(layout(items, hash, cam))
}

/// Place the drawables in a row along X (one drawable stays at the origin).
fn layout(items: Vec<(u32, DrawableRef)>, txd: u32, cam: Vec3) -> Vec<VisibleEntity> {
    let mut out = Vec::with_capacity(items.len());
    let mut x = 0.0f32;
    for (i, (h, dr)) in items.into_iter().enumerate() {
        let Some(b) = dr.base() else { continue };
        let (centre, radius) = (b.bounding_center, b.bounding_sphere_radius.max(0.01));
        let (bb_min, bb_max) = (b.bounding_box_min, b.bounding_box_max);
        let mut def = cw_meta::ytyp::Archetype {
            kind: cw_meta::ytyp::ArchetypeKind::Base,
            base: Default::default(),
            time_flags: 0,
            mlo: None,
            extensions: Vec::new(),
        };
        def.base.name = h;
        def.base.asset_name = h;
        def.base.texture_dictionary = txd;
        def.base.bb_min = bb_min;
        def.base.bb_max = bb_max;
        def.base.bs_centre = centre;
        def.base.bs_radius = radius;
        def.base.lod_dist = 100_000.0;
        let arch = Arc::new(Archetype::new(def, 0));
        if i > 0 {
            x += radius;
        }
        let m = Mat4::from_translation(Vec3::new(x - centre.x, 0.0, 0.0));
        x += radius * 1.1;
        out.push(VisibleEntity {
            archetype_hash: h,
            archetype: arch,
            world_matrix: m,
            lod_level: LodLevel::Hd,
            drawable: Some(dr),
            drawable_pending: false,
            ymap_hash: 0,
            entity_index: i,
            interior_index: None,
            distance: cam.length(),
            bs_center: m.transform_point3(centre),
            bs_radius: radius,
        });
    }
    out
}

/// Strip a directory and a known game file extension from a model view name
/// (`"x64a\\adder.yft"` gives `"adder"`).
pub fn strip_model_name(name: &str) -> &str {
    let n = name.trim();
    let n = n.rsplit(['/', '\\']).next().unwrap_or(n);
    let lower = n.to_ascii_lowercase();
    for ext in [".ydr", ".yft", ".ydd", ".ymap", ".ytd"] {
        if lower.ends_with(ext) {
            return &n[..n.len() - ext.len()];
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_names_lose_directory_and_extension() {
        assert_eq!(strip_model_name(" prop_a.YDR "), "prop_a");
        assert_eq!(strip_model_name("x64a.rpf\\vehicles\\adder.yft"), "adder");
        assert_eq!(strip_model_name("dt1_lod.ymap"), "dt1_lod");
        assert_eq!(strip_model_name("some_ydr_name"), "some_ydr_name");
        assert_eq!(strip_model_name("3735928559"), "3735928559");
    }

    fn manager() -> Option<cw_rpf::RpfManager> {
        let game = std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string());
        if !std::path::Path::new(&game).is_dir() {
            return None;
        }
        let cache = std::path::PathBuf::from(std::env::var("APPDATA").ok()?)
            .join("codewalker-rs")
            .join("keys.bin");
        let keys =
            cw_crypto::GtaKeys::load_for_game(std::path::Path::new(&game), false, Some(&cache))
                .ok()?;
        let opts = cw_rpf::RpfManagerOptions {
            keys: Some(keys),
            key_cache: Some(cache),
            ..Default::default()
        };
        cw_rpf::RpfManager::init(&game, &opts).ok()
    }

    /// Standalone drawable names (no archetype of that name) give entities once loaded.
    #[test]
    #[ignore = "needs the game"]
    fn real_standalone_ydr_yft_ydd() {
        let Some(mgr) = manager() else {
            eprintln!("no game; skipping");
            return;
        };
        let cache = Arc::new(GameFileCache::new(
            Arc::new(mgr),
            cw_world::CacheOptions::default(),
        ));
        cache.init(|_| {});
        let idx = cache.index();
        let pick = |d: &cw_world::index::EntryDict| {
            let mut v: Vec<u32> = d
                .keys()
                .copied()
                .filter(|h| cache.archetype(*h).is_none() && cache.ymap_entry(*h).is_none())
                .collect();
            v.sort_unstable();
            v.into_iter().take(6).collect::<Vec<_>>()
        };
        let mut found = [0usize; 3];
        for (n, d) in [&idx.global.ydr, &idx.global.yft, &idx.global.ydd]
            .into_iter()
            .enumerate()
        {
            for h in pick(d) {
                let t0 = std::time::Instant::now();
                loop {
                    let r = standalone_entities(&cache, h, Vec3::ZERO)
                        .expect("a drawable file name resolves");
                    if !r.is_empty() {
                        assert!(r.iter().all(|e| e.drawable.is_some() && e.bs_radius > 0.0));
                        found[n] += 1;
                        break;
                    }
                    if t0.elapsed().as_secs() > 20 {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
        }
        eprintln!("standalone ydr / yft / ydd that loaded: {found:?}");
        assert!(found.iter().all(|n| *n > 0), "{found:?}");
        // an archetype name is left to the world
        let arch = cache
            .index()
            .archetypes
            .keys()
            .next()
            .copied()
            .expect("archetypes");
        assert!(standalone_entities(&cache, arch, Vec3::ZERO).is_none());
    }
}
