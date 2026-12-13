//! Tests on a real GTA V installation (`GTA_FOLDER` environment variable). Run with
//! `cargo test -p cw-world -- --ignored --nocapture`.

use std::sync::Arc;

use cw_core::glam::Vec3;
use cw_world::{CacheOptions, GameFileCache, VisibilityOptions, World};

#[test]
#[ignore = "needs GTA_FOLDER"]
fn real_game_init() {
    let Ok(folder) = std::env::var("GTA_FOLDER") else {
        eprintln!("GTA_FOLDER not set");
        return;
    };
    cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
    let opts = cw_rpf::manager::RpfManagerOptions::default();
    let rpf = Arc::new(
        cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|s| eprintln!("{s}"))
            .expect("rpf init"),
    );
    let cache = Arc::new(GameFileCache::new(rpf, CacheOptions::default()));
    let t = std::time::Instant::now();
    cache.init(|s| eprintln!("{s}"));
    let idx = cache.index();
    println!(
        "init {:?}: {} archetypes, {} ymaps, {} ytyps, dlc {:?} selected {}",
        t.elapsed(),
        idx.archetypes.len(),
        idx.ymap.len(),
        idx.ytyps.len(),
        idx.dlc_name_list.len(),
        idx.selected_dlc
    );
    let mut world = World::new(cache.clone());
    let cam = Vec3::new(-75.0, -819.0, 326.0);
    for _ in 0..200 {
        cache.begin_frame();
        world.update(cam);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let v = world.visible_entities(cam, &VisibilityOptions::default());
    println!(
        "{} visible entities, {} ymaps",
        v.len(),
        world.loaded_ymaps().len()
    );
}
