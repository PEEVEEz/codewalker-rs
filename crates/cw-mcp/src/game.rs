//! The loaded game: archives, the world file cache and an entity placement index. Everything is
//! opened once, on first use, and kept for the life of the server.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use cw_cli::ctx::Ctx;
use cw_meta::YmapFile;
use cw_rpf::{EntryRef, RpfManager};
use cw_world::{CacheOptions, FileKind, GameFileCache};
use glam::{EulerRot, Quat, Vec3};
use parking_lot::Mutex;
use rayon::prelude::*;
use tokio::sync::OnceCell;

/// Server settings for the game.
#[derive(Clone)]
pub struct GameConfig {
    /// Game folder, keys and gen9 flag.
    pub ctx: Ctx,
    /// World cache options (DLC level, mods).
    pub cache: CacheOptions,
}

/// The game, opened lazily.
pub struct Game {
    cfg: GameConfig,
    loaded: OnceCell<Arc<Loaded>>,
    entities: OnceCell<Arc<EntityIndex>>,
    /// Last progress message while loading.
    pub status: Arc<Mutex<String>>,
}

/// An opened game.
pub struct Loaded {
    /// All archives.
    pub mgr: Arc<RpfManager>,
    /// DLC-aware index and parsed file cache.
    pub cache: Arc<GameFileCache>,
    /// Seconds it took to open.
    pub load_secs: f32,
}

impl Game {
    /// A game that is not opened yet.
    pub fn new(cfg: GameConfig) -> Self {
        Self {
            cfg,
            loaded: OnceCell::new(),
            entities: OnceCell::new(),
            status: Arc::new(Mutex::new("not loaded".into())),
        }
    }

    /// Settings.
    pub fn config(&self) -> &GameConfig {
        &self.cfg
    }

    /// The opened game; opens it on the first call (archive scan, keys, ytyps). Failures are
    /// not cached, so a later call retries.
    pub async fn get(&self) -> Result<Arc<Loaded>> {
        self.loaded
            .get_or_try_init(|| async {
                let cfg = self.cfg.clone();
                let status = self.status.clone();
                tokio::task::spawn_blocking(move || open(&cfg, &status))
                    .await
                    .map_err(|e| anyhow!("loader panicked: {e}"))?
            })
            .await
            .cloned()
    }

    /// The entity placement index; built on the first call by parsing every active ymap.
    pub async fn entities(&self) -> Result<Arc<EntityIndex>> {
        let g = self.get().await?;
        self.entities
            .get_or_try_init(|| async {
                let status = self.status.clone();
                tokio::task::spawn_blocking(move || {
                    *status.lock() = "indexing ymap entities".into();
                    let t = std::time::Instant::now();
                    let idx = EntityIndex::build(&g.cache);
                    *status.lock() = format!(
                        "ready ({} placements from {} ymaps indexed in {:.1}s, {} ymaps failed)",
                        idx.items.len(),
                        idx.ymaps.len(),
                        t.elapsed().as_secs_f32(),
                        idx.failed
                    );
                    Ok(Arc::new(idx))
                })
                .await
                .map_err(|e| anyhow!("indexer panicked: {e}"))?
            })
            .await
            .cloned()
    }

    /// True once the entity index exists.
    pub fn entities_ready(&self) -> Option<usize> {
        self.entities.get().map(|e| e.items.len())
    }
}

fn open(cfg: &GameConfig, status: &Mutex<String>) -> Result<Arc<Loaded>> {
    let t = std::time::Instant::now();
    let set = |s: &str| {
        log::info!("{s}");
        *status.lock() = s.to_string();
    };
    set("loading keys and scanning archives");
    cw_cli::tools::register_known_names();
    let mgr = cfg.ctx.open_manager(true, &|s| set(s))?;
    if mgr.all_rpfs.is_empty() {
        bail!(
            "no .rpf archives found in {} ({} errors): is this the GTA V folder (the one with \
             GTA5.exe and x64a.rpf)?",
            cfg.ctx
                .game
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            mgr.errors.len()
        );
    }
    let mgr = Arc::new(mgr);
    let cache = Arc::new(GameFileCache::new(mgr.clone(), cfg.cache.clone()));
    cache.init(|s| set(s));
    let load_secs = t.elapsed().as_secs_f32();
    set(&format!(
        "ready: {} archives, {} entries, {} archetypes in {load_secs:.1}s",
        mgr.all_rpfs.len(),
        mgr.entry_count(),
        cache.index().archetypes.len()
    ));
    Ok(Arc::new(Loaded {
        mgr,
        cache,
        load_secs,
    }))
}

/// The file kind of an extension, for name lookups that follow the game's DLC overrides.
pub fn kind_of_ext(ext: &str) -> Option<FileKind> {
    Some(match ext {
        "ydr" => FileKind::Ydr,
        "ydd" => FileKind::Ydd,
        "ytd" => FileKind::Ytd,
        "yft" => FileKind::Yft,
        "ybn" => FileKind::Ybn,
        "ymap" => FileKind::Ymap,
        "ynd" => FileKind::Ynd,
        "ynv" => FileKind::Ynv,
        _ => return None,
    })
}

impl Loaded {
    /// Resolve a full archive path (`x64a.rpf\...`), or a bare file name (`prop_atm_01.ydr`). For
    /// bare names of streamed types the entry the game would use (DLC overrides) is preferred.
    pub fn resolve(&self, spec: &str) -> Result<EntryRef> {
        let spec = spec.trim();
        if let Some(e) = self.mgr.find_entry(spec) {
            return Ok(e);
        }
        if spec.contains(['\\', '/']) {
            bail!("{spec}: no such path in the game archives (use find_files to search)");
        }
        let lower = spec.to_lowercase();
        if let Some((stem, ext)) = lower.rsplit_once('.')
            && let Some(kind) = kind_of_ext(ext)
            && let Some(e) = self.cache.index().entry(kind, cw_core::joaat_lower(stem))
        {
            return Ok(e.clone());
        }
        let all = self.mgr.entries_by_name_hash(cw_core::joaat_lower(&lower));
        all.into_iter()
            .next()
            .ok_or_else(|| anyhow!("{spec}: no file with that name (use find_files to search)"))
    }
}

/// One placed entity.
#[derive(Clone, Copy)]
pub struct Placement {
    /// Archetype name hash.
    pub archetype: u32,
    /// World position.
    pub position: Vec3,
    /// World orientation.
    pub orientation: Quat,
    /// Index into [`EntityIndex::ymaps`].
    pub ymap: u32,
    /// Entity index in the ymap (for interior children: the MLO instance's index).
    pub index: u32,
    /// For entities inside an interior: the MLO archetype hash.
    pub interior: Option<u32>,
    /// For entities of an interior entity set: the set name hash.
    pub entity_set: Option<u32>,
    /// LOD level (`LODTYPES_DEPTH_*`, 0 = HD).
    pub lod_level: i32,
}

impl Placement {
    /// GTA heading in degrees (0..360, yaw around +Z), as `SetEntityHeading` uses it.
    pub fn heading(&self) -> f32 {
        let (yaw, _, _) = self.orientation.to_euler(EulerRot::ZYX);
        yaw.to_degrees().rem_euclid(360.0)
    }
}

/// Every entity placed by the active ymaps (and the interiors they instance), by archetype.
pub struct EntityIndex {
    /// Ymap archive paths.
    pub ymaps: Vec<String>,
    /// All placements.
    pub items: Vec<Placement>,
    /// Archetype hash -> indices into `items`.
    pub by_archetype: HashMap<u32, Vec<u32>>,
    /// Ymaps that failed to parse.
    pub failed: usize,
}

impl EntityIndex {
    fn build(cache: &GameFileCache) -> Self {
        let index = cache.index();
        let mut entries: Vec<&EntryRef> = index.all_ymaps.values().collect();
        entries.sort_by(|a, b| a.path().cmp(b.path()));
        let parsed: Vec<Option<Vec<Placement>>> = entries
            .par_iter()
            .enumerate()
            .map(|(yi, e)| {
                let y = cw_world::index::read_ymap(e).ok()?;
                Some(ymap_placements(cache, &y, yi as u32))
            })
            .collect();
        let mut out = EntityIndex {
            ymaps: entries.iter().map(|e| e.path().to_string()).collect(),
            items: Vec::new(),
            by_archetype: HashMap::new(),
            failed: 0,
        };
        for p in parsed {
            match p {
                Some(v) => out.items.extend(v),
                None => out.failed += 1,
            }
        }
        for (i, p) in out.items.iter().enumerate() {
            out.by_archetype
                .entry(p.archetype)
                .or_default()
                .push(i as u32);
        }
        out
    }
}

/// Placements of one ymap, with the children of the interiors it instances.
fn ymap_placements(cache: &GameFileCache, y: &YmapFile, yi: u32) -> Vec<Placement> {
    let mut out = Vec::with_capacity(y.all_entities.len());
    for (i, e) in y.all_entities.iter().enumerate() {
        let d = &e.def;
        let raw = Quat::from_xyzw(d.rotation.x, d.rotation.y, d.rotation.z, d.rotation.w);
        out.push(Placement {
            archetype: d.archetype_name,
            position: d.position,
            orientation: if e.mlo.is_some() {
                raw
            } else {
                d.orientation()
            },
            ymap: yi,
            index: i as u32,
            interior: None,
            entity_set: None,
            lod_level: d.lod_level,
        });
        if e.mlo.is_none() {
            continue;
        }
        let Some(arch) = cache.archetype(d.archetype_name) else {
            continue;
        };
        let Some(mlo) = arch.mlo() else {
            continue;
        };
        let children = mlo.entities.iter().map(|c| (c, None)).chain(
            mlo.entity_sets
                .iter()
                .flat_map(|s| s.entities.iter().map(move |c| (c, Some(s.def.name)))),
        );
        for (c, set) in children {
            out.push(Placement {
                archetype: c.archetype_name,
                position: d.position + raw * c.position,
                orientation: raw * c.orientation(),
                ymap: yi,
                index: i as u32,
                interior: Some(d.archetype_name),
                entity_set: set,
                lod_level: c.lod_level,
            });
        }
    }
    out
}
