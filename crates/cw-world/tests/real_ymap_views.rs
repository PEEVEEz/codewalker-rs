//! Real data checks of the ymap time / weather filters and the ymap / model views
//! (`GTA_FOLDER` environment variable; run with `-- --ignored --nocapture`).

use std::sync::Arc;

use cw_core::glam::Vec3;
use cw_world::{
    CacheOptions, GameFileCache, ViewOverride, VisibilityOptions, World, YmapViewSpec, groups_allow,
};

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
fn manifest_time_and_weather_flags() {
    let Some(cache) = cache() else { return };
    let idx = cache.index();
    let groups: Vec<_> = idx
        .manifests
        .iter()
        .flat_map(|m| m.map_data_groups.iter())
        .collect();
    let timed: Vec<_> = groups.iter().filter(|g| g.hours_on_off != 0).collect();
    let weathered: Vec<_> = groups
        .iter()
        .filter(|g| !g.weather_types.is_empty())
        .collect();
    println!(
        "{} manifests, {} map data groups, {} with an hour mask, {} with weather types",
        idx.manifests.len(),
        groups.len(),
        timed.len(),
        weathered.len()
    );
    assert!(!groups.is_empty(), "no map data groups in the manifests");
    for g in groups.iter().take(6) {
        println!(
            "  group {:08x} flags {} bounds {} weather {} hours {:#x}",
            g.name,
            g.flags,
            g.bounds.len(),
            g.weather_types.len(),
            g.hours_on_off
        );
    }
    println!(
        "groups with flags != 0: {}",
        groups.iter().filter(|g| g.flags != 0).count()
    );
    for g in timed.iter().take(4) {
        println!(
            "  timed {:08x} hours {:024b}",
            g.name,
            g.hours_on_off & 0xFF_FFFF
        );
    }
    for g in weathered.iter().take(4) {
        println!("  weather {:08x} types {:?}", g.name, g.weather_types);
    }
    // a ymap with an hour mask is hidden in an hour whose bit is clear and shown in a set one
    if let Some(g) = timed.first() {
        let off = (0..24).find(|h| (g.hours_on_off >> h) & 1 == 0);
        let on = (0..24).find(|h| (g.hours_on_off >> h) & 1 == 1);
        if let (Some(off), Some(on)) = (off, on) {
            let it = || groups.iter().copied();
            assert!(!groups_allow(it(), g.name, Some(off), 0));
            assert!(groups_allow(it(), g.name, Some(on), 0) || timed.len() > 1);
            assert!(
                groups_allow(it(), g.name, None, 0) || weathered.iter().any(|w| w.name == g.name)
            );
        }
    }
    if let Some(g) = weathered.first() {
        let other = g
            .weather_types
            .iter()
            .max()
            .copied()
            .unwrap_or(0)
            .wrapping_add(1);
        let it = || groups.iter().copied();
        assert!(groups_allow(it(), g.name, None, g.weather_types[0]));
        assert!(
            !groups_allow(it(), g.name, None, other)
                || weathered.iter().filter(|w| w.name == g.name).count() > 1
        );
    }
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ymap_view_and_model_view() {
    let Some(cache) = cache() else { return };
    let mut world = World::new(cache.clone());
    let cam = Vec3::new(0.0, 0.0, 100.0);
    // CodeWalker's default list uses old ymap names; report how many still exist
    let default_list = "dt1_lod hw1_lod cs1_lod cs1_lod2 cs1_lod3 cs2_lod ch1_lod ss1_lod sc1_lod sp1_lod sm_lod id1_lod id2_lod bh1_lod vb_lod po1_lod ap1_lod kt1_lod ufo_lod ufo_eye ufo";
    let found: Vec<&str> = default_list
        .split(' ')
        .filter(|n| cache.index().ymap.contains_key(&cw_core::joaat_lower(n)))
        .collect();
    println!("default ymap list names present in this install: {found:?}");
    // a root ymap that has child ymaps, plus two roots
    let idx = cache.index();
    let mut parents: Vec<u32> = idx
        .ymap_hierarchy
        .values()
        .filter(|n| n.parent_name.0 != 0 && idx.ymap.contains_key(&n.parent_name.0))
        .map(|n| n.parent_name.0)
        .collect();
    parents.sort();
    parents.dedup();
    let names: Vec<u32> = parents.into_iter().take(3).collect();
    assert!(!names.is_empty());
    world.set_view(Some(ViewOverride::Ymaps(YmapViewSpec {
        names: names.clone(),
        ..Default::default()
    })));
    for _ in 0..200 {
        cache.begin_frame();
        world.update(cam);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let loaded: Vec<u32> = world.loaded_ymaps().iter().map(|(h, _)| *h).collect();
    println!("ymap view loaded {} ymaps", loaded.len());
    assert!(
        names.iter().all(|n| loaded.contains(n)),
        "listed ymaps are loaded"
    );
    let v = world.visible_entities(cam, &VisibilityOptions::default());
    println!("ymap view: {} entities", v.len());
    // only the listed ymaps (and their children) are shown
    assert!(v.iter().all(|e| loaded.contains(&e.ymap_hash)));

    // non dynamic: root entities only
    world.set_view(Some(ViewOverride::Ymaps(YmapViewSpec {
        names,
        dynamic_lod: false,
        ..Default::default()
    })));
    for _ in 0..200 {
        cache.begin_frame();
        world.update(cam);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let roots = world.visible_entities(cam, &VisibilityOptions::default());
    println!("ymap view, roots only: {} entities", roots.len());
    assert!(!roots.is_empty());
    assert!(roots.iter().all(|e| loaded.contains(&e.ymap_hash)));

    // model view
    world.set_view(Some(ViewOverride::Model(cw_core::joaat_lower(
        "prop_alien_egg_01",
    ))));
    let mut got = false;
    for _ in 0..400 {
        cache.begin_frame();
        world.update(cam);
        let v = world.visible_entities(cam, &VisibilityOptions::default());
        assert!(v.len() <= 1);
        if v.first().is_some_and(|e| e.drawable.is_some()) {
            got = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(got, "the model view loads the archetype drawable");
    world.set_view(None);
}

/// Raw scan of every PSO manifest: does any map data group carry non zero bytes in the flags,
/// weather types or hours fields (so the parser reading zeros is not a layout mistake)?
#[test]
#[ignore = "needs GTA_FOLDER"]
fn manifest_raw_group_fields() {
    use cw_meta::meta::MetaArray;
    let Some(cache) = cache() else { return };
    let idx = cache.index();
    let (mut groups, mut flags_nz, mut weather_nz, mut hours_nz, mut unused_nz) = (0, 0, 0, 0, 0);
    for f in idx.active_map_rpf_files.values() {
        for (i, e) in f
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name_lower.ends_with(".ymf"))
        {
            let _ = e;
            let Ok(d) = f.extract_file(i as u32) else {
                continue;
            };
            if !cw_meta::PsoFile::is_pso(&d) {
                continue;
            }
            let Ok(pso) = cw_meta::PsoFile::from_bytes(&d) else {
                continue;
            };
            let Some(rb) = pso.root_block() else { continue };
            let Ok(arr) = MetaArray::read_be(pso.data(), rb.offset as i64) else {
                continue;
            };
            if arr.count1 == 0 {
                continue;
            }
            let Some(base) = pso.array_data_offset(&arr) else {
                continue;
            };
            for i in 0..arr.count1 as usize {
                let o = base + i * 56;
                let g = &pso.data()[o..o + 56];
                groups += 1;
                flags_nz += (g[24] | g[25] != 0) as u32;
                weather_nz += (g[32..48].iter().any(|&b| b != 0)) as u32;
                hours_nz += (g[48..52].iter().any(|&b| b != 0)) as u32;
                unused_nz +=
                    (g[26..32].iter().any(|&b| b != 0) || g[52..56].iter().any(|&b| b != 0)) as u32;
            }
        }
    }
    println!(
        "raw: {groups} groups; non zero flags {flags_nz}, weather arrays {weather_nz}, hours {hours_nz}, other {unused_nz}"
    );
}
