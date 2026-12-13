//! Scenario and audio files of the open project in the world overlays
//! (`ProjectForm.GetVisibleScenarios` / `GetVisibleAudioFiles`).
//!
//! CodeWalker draws, picks and edits the project's scenario (`.ymt`) and audio (`.dat151.rel`)
//! files instead of the game's files of the same name. The project window builds a
//! [`ProjectWorldItems`] snapshot whenever it changes (also after every edit); the world
//! overlays merge it into the data of the game.
//!
//! The identity of a project region is the identity of the game region it replaces (the manifest
//! name), so a selection in the world and in the project window refers to the same item.

use std::collections::HashSet;
use std::sync::Arc;

use cw_core::joaat_lower;
use cw_rpf::RpfManager;
use cw_world::GameFileCache;
use cw_world::scenarios::{ScenarioRegion, ScenarioRegionDef, load_manifest};
use glam::Vec3;
use parking_lot::Mutex;

use super::audio::AudioZones;
use super::selection::region_hash;

/// What the project contributes to the world overlays.
#[derive(Clone, Default)]
pub struct ProjectWorldItems {
    /// Regions of the project's scenario files (they replace the game regions of the same name).
    pub scenarios: Vec<Arc<ScenarioRegion>>,
    /// Placements of the project's audio files.
    pub audio: Arc<AudioZones>,
    /// Name hashes of the project's audio files (the game placements of these files are hidden).
    pub audio_files: HashSet<u32>,
    /// The project's collision files (they replace the game's ybn of the same name).
    pub ybns: Vec<ProjectYbn>,
    /// The project's navmeshes by grid cell (they replace the game's cell).
    pub ynvs: Vec<((i32, i32), Arc<cw_formats::YnvFile>)>,
}

/// A collision file of the project as the world shows it.
#[derive(Clone)]
pub struct ProjectYbn {
    /// Name hash of the file (`joaat` of the lower case stem, like the world's bounds store).
    pub name: u32,
    /// The bounds; a new `Arc` after every change, so caches keyed by the pointer follow edits.
    pub bounds: Arc<cw_resource::bounds::Bounds>,
}

impl std::fmt::Debug for ProjectWorldItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectWorldItems")
            .field("scenarios", &self.scenarios.len())
            .field("audio_placements", &self.audio.placements.len())
            .field("ybns", &self.ybns.len())
            .field("ynvs", &self.ynvs.len())
            .finish()
    }
}

impl ProjectWorldItems {
    /// Merge the project's regions into the game regions near `cam` (`GetVisibleScenarios`: a
    /// project region replaces the game region of the same name; `hide_game` removes the game
    /// regions like "Render GTAV Map" off).
    pub fn merge_scenarios(
        &self,
        mut game: Vec<Arc<ScenarioRegion>>,
        cam: Vec3,
        margin: f32,
        hide_game: bool,
    ) -> Vec<Arc<ScenarioRegion>> {
        if hide_game {
            game.clear();
        }
        if self.scenarios.is_empty() {
            return game;
        }
        let ours: HashSet<u32> = self
            .scenarios
            .iter()
            .map(|r| region_hash(&r.def.name))
            .collect();
        game.retain(|r| !ours.contains(&region_hash(&r.def.name)));
        let m = Vec3::splat(margin);
        for r in &self.scenarios {
            let (lo, hi) = (r.def.min, r.def.max);
            let unbounded = lo == hi;
            if unbounded || (cam.cmpge(lo - m).all() && cam.cmple(hi + m).all()) {
                game.push(r.clone());
            }
        }
        game
    }
}

/// Hash of what the world draws of a bounds (transforms, vertices, polygons, materials).
fn bounds_fingerprint(b: &cw_resource::bounds::Bounds) -> u64 {
    use cw_resource::bounds::BoundsData;
    use std::hash::{Hash, Hasher};
    fn walk(b: &cw_resource::bounds::Bounds, h: &mut std::collections::hash_map::DefaultHasher) {
        for f in b.transform.to_cols_array() {
            f.to_bits().hash(h);
        }
        for f in b.box_min.to_array().into_iter().chain(b.box_max.to_array()) {
            f.to_bits().hash(h);
        }
        match &b.data {
            BoundsData::Composite(c) => {
                c.children.len().hash(h);
                for ch in c.children.iter().flatten() {
                    walk(ch, h);
                }
            }
            _ => {
                if let Some(g) = b.geometry() {
                    g.polygons.len().hash(h);
                    g.polygon_material_indices.hash(h);
                    for v in &g.vertices {
                        for f in v.to_array() {
                            f.to_bits().hash(h);
                        }
                    }
                    for f in g.center_geom.to_array() {
                        f.to_bits().hash(h);
                    }
                    for p in &g.polygons {
                        if let cw_resource::bounds::BoundPolygon::Triangle(t) = p {
                            t.tri_index.hash(h);
                        }
                    }
                }
            }
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    walk(b, &mut h);
    h.finish()
}

/// Hash of what the world draws of a navmesh (vertices, points, portals).
fn ynv_fingerprint(y: &cw_formats::YnvFile) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    y.polys.len().hash(&mut h);
    for p in &y.polys {
        p.vertices.len().hash(&mut h);
        for v in &p.vertices {
            for f in v.to_array() {
                f.to_bits().hash(&mut h);
            }
        }
    }
    for p in &y.points {
        for f in p.position.to_array() {
            f.to_bits().hash(&mut h);
        }
    }
    for p in &y.portals {
        p.raw.angle.hash(&mut h);
        for f in p
            .position_from
            .to_array()
            .into_iter()
            .chain(p.position_to.to_array())
        {
            f.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

type YbnSnap = (u32, u64, Arc<cw_resource::bounds::Bounds>);
type YnvSnap = ((i32, i32), u64, Arc<cw_formats::YnvFile>);
static YBN_SNAPS: Mutex<Vec<YbnSnap>> = Mutex::new(Vec::new());
static YNV_SNAPS: Mutex<Vec<YnvSnap>> = Mutex::new(Vec::new());

/// The collision files of the project as world items: an unchanged file keeps its `Arc`.
pub fn snapshot_ybns(files: &[(String, &cw_resource::bounds::Bounds)]) -> Vec<ProjectYbn> {
    let mut snaps = YBN_SNAPS.lock();
    let mut out = Vec::new();
    let mut next = Vec::new();
    for (stem, b) in files {
        let name = joaat_lower(stem);
        let fp = bounds_fingerprint(b);
        let arc = match snaps.iter().find(|(n, f, _)| *n == name && *f == fp) {
            Some((_, _, a)) => a.clone(),
            None => Arc::new((*b).clone()),
        };
        next.push((name, fp, arc.clone()));
        out.push(ProjectYbn { name, bounds: arc });
    }
    *snaps = next;
    out
}

/// The navmeshes of the project as world items: an unchanged file keeps its `Arc`.
pub fn snapshot_ynvs(
    files: &[((i32, i32), &cw_formats::YnvFile)],
) -> Vec<((i32, i32), Arc<cw_formats::YnvFile>)> {
    let mut snaps = YNV_SNAPS.lock();
    let mut out = Vec::new();
    let mut next = Vec::new();
    for (cell, y) in files {
        let fp = ynv_fingerprint(y);
        let arc = match snaps.iter().find(|(c, f, _)| c == cell && *f == fp) {
            Some((_, _, a)) => a.clone(),
            None => Arc::new((*y).clone()),
        };
        next.push((*cell, fp, arc.clone()));
        out.push((*cell, arc));
    }
    *snaps = next;
    out
}

/// Name hash of an audio file as used by the world's audio placements
/// (`AudioZones::load`: the lower case file name without `.rel`).
pub fn audio_file_hash(file_name: &str) -> u32 {
    let n = file_name.to_ascii_lowercase();
    joaat_lower(n.trim_end_matches(".rel"))
}

static GAME_TRAINS: Mutex<Option<Arc<cw_world::trains::Trains>>> = Mutex::new(None);

/// The overlays hand over the game's train tracks once they are loaded, so the project can copy
/// a track into itself when one of its nodes is moved or cloned in the world.
pub fn set_game_trains(t: Arc<cw_world::trains::Trains>) {
    let mut g = GAME_TRAINS.lock();
    if !g.as_ref().is_some_and(|x| Arc::ptr_eq(x, &t)) {
        *g = Some(t);
    }
}

/// The game's train tracks (as the world view numbers them).
pub fn game_trains() -> Option<Arc<cw_world::trains::Trains>> {
    GAME_TRAINS.lock().clone()
}

/// A navmesh with its grid cell.
type CellNav = ((i32, i32), Arc<cw_formats::YnvFile>);

static GAME_YNVS: Mutex<Vec<CellNav>> = Mutex::new(Vec::new());

/// The overlays hand over the navmeshes near the camera, so the project can copy one into itself
/// when one of its points is moved in the world.
pub fn set_game_ynvs(v: &[CellNav]) {
    let mut g = GAME_YNVS.lock();
    if v.is_empty() {
        return; // keep the last ones: the camera may just have left the cells
    }
    g.clear();
    g.extend_from_slice(v);
}

/// A game navmesh by its grid cell, if it was near the camera lately.
pub fn game_ynv(cell: (i32, i32)) -> Option<Arc<cw_formats::YnvFile>> {
    GAME_YNVS
        .lock()
        .iter()
        .find(|(c, _)| *c == cell)
        .map(|(_, f)| f.clone())
}

/// File name of a train track node file (`trains1.dat`).
pub fn train_file_name(game_path: &str) -> String {
    game_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(game_path)
        .to_ascii_lowercase()
}

static MANIFEST: Mutex<Option<Arc<Vec<ScenarioRegionDef>>>> = Mutex::new(None);

/// The scenario region list of `sp_manifest.ymt` (read once).
pub fn manifest(rpf: &RpfManager) -> Arc<Vec<ScenarioRegionDef>> {
    let mut m = MANIFEST.lock();
    if let Some(d) = &*m {
        return d.clone();
    }
    let d = Arc::new(load_manifest(rpf));
    *m = Some(d.clone());
    d
}

/// Forget the manifest (game reload).
#[allow(dead_code)]
pub fn reset_manifest() {
    *MANIFEST.lock() = None;
}

fn loaded_manifest() -> Option<Arc<Vec<ScenarioRegionDef>>> {
    MANIFEST.lock().clone()
}

/// Region definition of a project scenario file: the manifest entry of the same name, else a
/// definition named after the file.
pub fn region_def(stem: &str, extents: Option<(Vec3, Vec3)>) -> ScenarioRegionDef {
    if let Some(m) = loaded_manifest()
        && let Some(d) = m.iter().find(|d| d.name_last().eq_ignore_ascii_case(stem))
    {
        return d.clone();
    }
    let (min, max) = extents.unwrap_or_default();
    ScenarioRegionDef {
        name: stem.to_string(),
        min,
        max,
    }
}

/// Identity hash of the world region for a project scenario file named `stem`.
pub fn region_hash_for_stem(stem: &str) -> u32 {
    region_hash(&region_def(stem, None).name)
}

/// The manifest definition whose region hash is `hash` (a game region).
pub fn game_region_def(hash: u32) -> Option<ScenarioRegionDef> {
    loaded_manifest()?
        .iter()
        .find(|d| region_hash(&d.name) == hash)
        .cloned()
}

trait RegionName {
    fn name_last(&self) -> &str;
}

impl RegionName for ScenarioRegionDef {
    fn name_last(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or(&self.name)
    }
}

/// Build the snapshot from the project's files. `scenarios` are `(stem, file)` pairs, `audio`
/// are `(file name, file)` pairs.
pub fn build(
    scenarios: &[(String, &cw_world::scenarios::ScenarioYmt)],
    audio: &[(String, &cw_formats::rel::RelFile)],
    cache: Option<&GameFileCache>,
) -> ProjectWorldItems {
    if let Some(c) = cache {
        manifest(c.rpf());
    }
    let mut out = ProjectWorldItems::default();
    for (stem, y) in scenarios {
        let mut y = (*y).clone();
        let def = region_def(stem, y.extents());
        if let Some(r) = y.to_region(def) {
            out.scenarios.push(Arc::new(r));
        }
    }
    if !audio.is_empty() {
        let mut z = AudioZones::default();
        for (name, rel) in audio {
            let h = audio_file_hash(name);
            z.add_rel(rel, h);
            out.audio_files.insert(h);
        }
        out.audio = Arc::new(z);
    }
    out
}

/// The XML of a scenario region file of the game (`load_region` without parsing it).
pub fn game_region_xml(
    rpf: &RpfManager,
    def: &ScenarioRegionDef,
    enable_dlc: bool,
) -> Option<String> {
    let file = format!("{}.ymt", def.name);
    let base = file.replace("platform:", "x64a.rpf").replace('/', "\\");
    let upd = file
        .replace("platform:", "update\\update.rpf\\x64")
        .replace('/', "\\");
    let read = |path: &str| -> Option<String> {
        let e = rpf.find_entry(path)?;
        if e.entry().is_directory() {
            return None;
        }
        cw_meta::register_meta_names();
        if e.entry().is_resource() {
            let raw = e.extract_resource().ok()?;
            if cw_meta::PsoFile::is_pso(&raw.system) {
                let p = cw_meta::PsoFile::from_bytes(&raw.system).ok()?;
                return Some(cw_meta::pso_to_xml(&p));
            }
            let meta = cw_meta::Meta::from_resource(&raw).ok()?;
            return Some(cw_meta::meta_to_xml(&meta));
        }
        cw_world::scenarios::meta_file_to_xml(&e.extract_file().ok()?)
    };
    if enable_dlc {
        read(&upd).or_else(|| read(&base))
    } else {
        read(&base)
    }
}

/// The game's `*.dat151.rel` file with this name hash (a later archive replaces an earlier one,
/// like `AudioZones::load`): its name and raw bytes.
pub fn game_audio_file(rpf: &RpfManager, hash: u32, enable_dlc: bool) -> Option<(String, Vec<u8>)> {
    let mut best: Option<(u8, cw_rpf::EntryRef)> = None;
    for e in rpf.iter_entries() {
        let name = e.name().to_ascii_lowercase();
        if !name.ends_with(".dat151.rel") || audio_file_hash(&name) != hash {
            continue;
        }
        let path = e.path().to_ascii_lowercase();
        let prio = if path.contains("dlc") {
            2
        } else if path.starts_with("update") {
            1
        } else {
            0
        };
        if prio > 0 && !enable_dlc {
            continue;
        }
        if best.as_ref().is_none_or(|(p, _)| prio > *p) {
            best = Some((prio, e));
        }
    }
    let (_, e) = best?;
    let data = e.extract_file().ok()?;
    Some((e.name().to_string(), data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_world::scenarios::ScenarioYmt;

    fn region(name: &str, min: Vec3, max: Vec3) -> Arc<ScenarioRegion> {
        Arc::new(ScenarioRegion {
            def: ScenarioRegionDef {
                name: name.into(),
                min,
                max,
            },
            ..Default::default()
        })
    }

    #[test]
    fn audio_hash_ignores_case_and_rel_suffix() {
        assert_eq!(
            audio_file_hash("Game.DAT151.rel"),
            joaat_lower("game.dat151")
        );
    }

    #[test]
    fn project_region_replaces_the_game_region_of_the_same_name() {
        let game = vec![
            region(
                "platform:/levels/gta5/scenario/ALTA",
                Vec3::ZERO,
                Vec3::splat(100.0),
            ),
            region(
                "platform:/levels/gta5/scenario/OTHER",
                Vec3::ZERO,
                Vec3::splat(100.0),
            ),
        ];
        let items = ProjectWorldItems {
            scenarios: vec![region(
                "platform:/levels/gta5/scenario/ALTA",
                Vec3::ZERO,
                Vec3::splat(100.0),
            )],
            ..Default::default()
        };
        let m = items.merge_scenarios(game.clone(), Vec3::splat(50.0), 10.0, false);
        assert_eq!(m.len(), 2);
        // the project region is the one that is kept
        assert!(Arc::ptr_eq(m.last().unwrap(), &items.scenarios[0]));
        // game regions hidden: only the project's remain
        let m = items.merge_scenarios(game, Vec3::splat(50.0), 10.0, true);
        assert_eq!(m.len(), 1);
        // far away from the project region it is not offered
        let m = items.merge_scenarios(Vec::new(), Vec3::splat(5000.0), 10.0, false);
        assert!(m.is_empty());
    }

    #[test]
    fn build_turns_a_scenario_file_into_a_region() {
        let mut y = ScenarioYmt::new_empty();
        y.points
            .push(cw_world::scenarios::YmtScenarioPoint::new_at(Vec3::new(
                1.0, 2.0, 3.0,
            )));
        let items = build(&[("myregion".to_string(), &y)], &[], None);
        assert_eq!(items.scenarios.len(), 1);
        assert_eq!(items.scenarios[0].points.len(), 1);
        assert_eq!(
            items.scenarios[0].points[0].position,
            Vec3::new(1.0, 2.0, 3.0)
        );
        assert_eq!(
            region_hash(&items.scenarios[0].def.name),
            region_hash_for_stem("myregion")
        );
    }

    fn game_manager() -> Option<RpfManager> {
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
        RpfManager::init(&game, &opts).ok()
    }

    /// A game scenario region and a game audio file go through the project path: load the raw
    /// file, build the overlay snapshot, and get the same region identity as the game region.
    #[test]
    #[ignore = "needs the game"]
    fn real_game_files_become_project_items() {
        let Some(mgr) = game_manager() else {
            eprintln!("no game; skipping");
            return;
        };
        let defs = manifest(&mgr);
        assert!(!defs.is_empty());
        let mut ok = 0;
        for d in defs.iter().take(8) {
            let Some(xml) = game_region_xml(&mgr, d, true) else {
                continue;
            };
            let y = ScenarioYmt::from_xml(&xml).expect("scenario xml");
            let stem = d.name.rsplit('/').next().unwrap().to_ascii_lowercase();
            let items = build(&[(stem.clone(), &y)], &[], None);
            let r = &items.scenarios[0];
            // the project region is the game region: same identity and the same plain points
            assert_eq!(region_hash(&r.def.name), region_hash(&d.name), "{}", d.name);
            assert_eq!(region_hash_for_stem(&stem), region_hash(&d.name));
            let game = cw_world::scenarios::load_region(&mgr, d, true).expect("game region");
            assert!(r.points.len() >= y.points.len());
            assert_eq!(r.nodes.len(), game.nodes.len(), "{}", d.name);
            ok += 1;
        }
        assert!(ok > 0);

        // an audio file: found by the hash the world uses, parsed, and its placements built
        let mut found = 0;
        for e in mgr.iter_entries() {
            let n = e.name().to_ascii_lowercase();
            if !n.ends_with(".dat151.rel") {
                continue;
            }
            let h = audio_file_hash(&n);
            let Some((name, data)) = game_audio_file(&mgr, h, true) else {
                panic!("{n} not found by hash");
            };
            let rel = cw_formats::rel::RelFile::from_bytes(&data, &name).expect("rel");
            let items = build(&[], &[(name, &rel)], None);
            assert!(items.audio_files.contains(&h));
            found += items.audio.placements.len();
        }
        assert!(found > 0, "no audio placements in any dat151 file");
    }
}
