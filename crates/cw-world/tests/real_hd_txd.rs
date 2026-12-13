//! Real data check of the HD texture dictionary bindings used by the world view
//! (`GTA_FOLDER` environment variable; run with `-- --ignored --nocapture`).

use std::sync::Arc;

use cw_world::{CacheOptions, GameFileCache, LoadState};

fn cache() -> Option<Arc<GameFileCache>> {
    let folder = std::env::var("GTA_FOLDER").ok()?;
    cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
    let opts = cw_rpf::manager::RpfManagerOptions::default();
    let rpf = Arc::new(
        cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf init"),
    );
    let cache = Arc::new(GameFileCache::new(rpf, CacheOptions::default()));
    cache.init(|_| {});
    Some(cache)
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn hd_txd_bindings_resolve_to_larger_textures() {
    let Some(cache) = cache() else { return };
    let idx = cache.index();
    let n = idx.hd_txd_lookup.len();
    println!("{n} HD txd bindings");
    assert!(n > 1000, "expected many HD bindings, got {n}");
    // compare a sample of bindings: the HD dictionary should hold bigger textures
    let (mut checked, mut bigger) = (0, 0);
    let pairs: Vec<(u32, u32)> = idx.hd_txd_lookup.iter().map(|(a, b)| (*a, *b)).collect();
    drop(idx);
    for (lo, hi) in pairs.iter().take(400) {
        let (LoadState::Loaded(l), LoadState::Loaded(h)) =
            (cache.load_ytd(*lo), cache.load_ytd(*hi))
        else {
            continue;
        };
        for (i, hash) in h.hashes.iter().enumerate() {
            if let Some(j) = l.hashes.iter().position(|x| x == hash) {
                checked += 1;
                if h.textures[i].width > l.textures[j].width {
                    bigger += 1;
                }
            }
        }
    }
    println!("{checked} textures in both dictionaries, {bigger} bigger in the HD one");
    assert!(
        bigger * 2 > checked,
        "HD dictionaries should mostly be larger"
    );
}
