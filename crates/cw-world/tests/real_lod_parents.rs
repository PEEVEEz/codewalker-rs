//! Real data check of the LOD swap downtown (`GTA_FOLDER`; run with `-- --ignored --nocapture`):
//! low detail parents must not stay drawn while their HD children are in range, and must stay
//! drawn while the children are not drawable yet.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cw_core::glam::Vec3;
use cw_world::{CacheOptions, GameFileCache, VisibilityOptions, VisibleEntity, World};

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

fn settle(cache: &GameFileCache, world: &mut World, cam: Vec3, opts: &VisibilityOptions) {
    let mut quiet = 0;
    for _ in 0..1200 {
        cache.begin_frame();
        world.update(cam);
        let v = world.visible_entities(cam, opts);
        let pending = v.iter().filter(|e| e.drawable_pending).count();
        if pending == 0 && cache.stats().pending == 0 {
            quiet += 1;
            if quiet > 10 {
                break;
            }
        } else {
            quiet = 0;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn downtown_lod_parents_swap_to_children() {
    let Some(cache) = cache() else { return };
    let opts = VisibilityOptions::default();
    let mut bad = 0;
    for cam in [
        Vec3::new(195.0, -935.0, 110.0),
        Vec3::new(160.0, -1000.0, 60.0),
        Vec3::new(240.0, -880.0, 45.0),
    ] {
        let mut world = World::new(cache.clone());
        settle(&cache, &mut world, cam, &opts);
        let r = world.lod_report(cam, &opts);
        println!("camera {cam}: {r:#?}");
        // Parents whose missing children live in ymaps the camera is outside the streaming
        // extents of stay drawn in CodeWalker too (`parents_children_in_range` counts them).
        // Everything else must have swapped to the children once loading is done.
        bad += r.parents_within_child_dist
            + r.waiting_parents
            + r.child_ymaps_not_loaded_in_extents
            + r.unlinked_entities;
    }
    assert_eq!(
        bad, 0,
        "LOD parents drawn while their children are in range"
    );
}

/// Counters of a simulated flight.
#[derive(Debug, Default)]
struct Flight {
    /// Selected entities with a LOD parent drawn neither themselves nor through the parent.
    holes: usize,
    /// Of those, the ones whose parent the renderer could have drawn (prepared already).
    avoidable_holes: usize,
    /// Drawn entities whose parent is drawn too (CodeWalker draws both while children load).
    overlaps: usize,
    /// Holes in the last frames, after hovering.
    final_holes: usize,
    /// Drawn entities.
    drawn: usize,
}

/// Hover high over Legion Square, descend to the street and hover again, with a renderer that needs `delay` frames (at most `jobs` at a time) to
/// prepare a loaded drawable before it can draw it, like the world view's conversion jobs.
fn fly(cache: &Arc<GameFileCache>, gpu_wait: bool, delay: usize, jobs: usize) -> Flight {
    let mut world = World::new(cache.clone());
    // drawable id -> frame its preparation finishes (usize::MAX: queued)
    let mut prep: HashMap<(usize, usize), usize> = HashMap::new();
    // (ymap, entity) -> drawable id last selected
    let mut ids: HashMap<(u32, usize), (usize, usize)> = HashMap::new();
    let mut st = Flight::default();
    let total: usize = 900;
    for frame in 0..total {
        let t = (frame.saturating_sub(250).min(200)) as f32 / 200.0;
        let cam = Vec3::new(195.0, -935.0, 600.0 - 560.0 * t);
        let opts = VisibilityOptions::default();
        cache.begin_frame();
        world.update(cam);
        let ready = |e: &VisibleEntity| {
            e.drawable
                .as_ref()
                .is_some_and(|d| prep.get(&d.id()).is_some_and(|&f| f <= frame))
        };
        let vis = if gpu_wait {
            world.visible_entities_with(cam, &opts, &ready)
        } else {
            world.visible_entities(cam, &opts)
        };
        let busy = prep.values().filter(|&&f| f > frame).count();
        let mut started = 0;
        let tree = world.lod_tree();
        let slot_of: HashMap<u32, usize> = world
            .loaded_ymaps()
            .iter()
            .enumerate()
            .map(|(i, (h, _))| (*h, i))
            .collect();
        let mut drawn = HashSet::new();
        let mut selected = Vec::new();
        let ymap_hashes: Vec<u32> = world.loaded_ymaps().iter().map(|(h, _)| *h).collect();
        // is the drawable of LOD node `p` prepared?
        type Ids = HashMap<(u32, usize), (usize, usize)>;
        let node_ready = |p: usize, ids: &Ids, prep: &HashMap<(usize, usize), usize>| {
            let Some(s) = (0..tree.ymap_base.len())
                .find(|&s| (tree.ymap_base[s]..tree.ymap_base[s] + tree.ymap_len[s]).contains(&p))
            else {
                return false;
            };
            ids.get(&(ymap_hashes[s], tree.nodes[p].entity_index))
                .and_then(|id| prep.get(id))
                .is_some_and(|&f| f <= frame)
        };
        for e in vis.iter().filter(|e| e.interior_index.is_none()) {
            let Some(&s) = slot_of.get(&e.ymap_hash) else {
                continue;
            };
            let base = tree.ymap_base[s];
            let Some(node) = (base..base + tree.ymap_len[s])
                .find(|&k| tree.nodes[k].entity_index == e.entity_index)
            else {
                continue;
            };
            let Some(d) = &e.drawable else { continue };
            selected.push(node);
            ids.insert((e.ymap_hash, e.entity_index), d.id());
            match prep.get(&d.id()) {
                Some(&f) if f <= frame => {
                    drawn.insert(node);
                }
                Some(_) => {}
                None if busy + started < jobs => {
                    prep.insert(d.id(), frame + delay);
                    started += 1;
                }
                None => {}
            }
        }
        let (mut holes, mut overlaps, mut avoidable) = (0, 0, 0);
        st.drawn += drawn.len();
        for &k in &selected {
            let Some(p) = tree.nodes[k].parent else {
                continue;
            };
            match (drawn.contains(&k), drawn.contains(&p)) {
                (true, true) => overlaps += 1,
                (false, false) => {
                    holes += 1;
                    if node_ready(p, &ids, &prep) {
                        avoidable += 1;
                    }
                }
                _ => {}
            }
        }
        st.holes += holes;
        st.avoidable_holes += avoidable;
        st.overlaps += overlaps;
        if frame >= total - 20 {
            st.final_holes += holes;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    st
}

/// "Wait for children to load" must keep a LOD parent drawn until the renderer can draw the
/// children, not only until their files are parsed: with the parsed-file check the parent
/// disappears while the children are still being prepared and the ground shows holes.
#[test]
#[ignore = "needs GTA_FOLDER"]
fn downtown_wait_for_children_covers_preparing_children() {
    let Some(cache) = cache() else { return };
    let old = fly(&cache, false, 5, 48);
    println!("parsed-file wait: {old:?}");
    let new = fly(&cache, true, 5, 48);
    println!("renderer wait:    {new:?}");
    assert!(
        old.avoidable_holes > 0,
        "the parsed-file wait should leave holes the parents could cover"
    );
    assert_eq!(
        new.avoidable_holes, 0,
        "holes a drawable parent could cover"
    );
    assert_eq!(new.final_holes, 0);
}
