//! Archetype and entity search by name (port of the search code in
//! `CodeWalker/World/WorldSearchForm.cs`), shared by the World Search window and `cw-mcp`.

use cw_core::JenkIndex;
use cw_meta::YmapFile;
use glam::{Vec3, Vec4};

use crate::GameFileCache;

/// An archetype hit.
#[derive(Clone, Debug)]
pub struct ArchetypeResult {
    /// Archetype name.
    pub name: String,
    /// Asset name.
    pub asset_name: String,
    /// Lookup hash.
    pub hash: u32,
    /// Path of the ytyp holding it.
    pub ytyp: String,
}

/// An entity hit.
#[derive(Clone, Debug)]
pub struct EntityResult {
    /// Archetype name.
    pub name: String,
    /// Archetype hash.
    pub archetype: u32,
    /// Position.
    pub position: Vec3,
    /// Rotation quaternion (as stored).
    pub rotation: Vec4,
    /// Ymap path (or name for loaded ymaps).
    pub ymap: String,
    /// Index in the ymap.
    pub index: usize,
}

pub fn name_of(h: u32) -> String {
    JenkIndex::global().name_or_hex(h)
}

/// Archetypes whose name or asset name contains `needle` (lower case), sorted by name.
pub fn search_archetypes(cache: &GameFileCache, needle: &str) -> Vec<ArchetypeResult> {
    let index = cache.index();
    let mut out = Vec::new();
    for a in index.archetypes.values() {
        let name = name_of(a.def.base.name);
        let asset = name_of(a.def.base.asset_name);
        if name.to_lowercase().contains(needle) || asset.to_lowercase().contains(needle) {
            let ytyp = index
                .ytyps
                .get(&a.ytyp_hash)
                .map(|y| y.path.clone())
                .unwrap_or_default();
            out.push(ArchetypeResult {
                name,
                asset_name: asset,
                hash: a.hash,
                ytyp,
            });
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Entities of one ymap whose archetype name contains `needle`.
pub fn search_ymap(y: &YmapFile, ymap: &str, needle: &str, out: &mut Vec<EntityResult>) {
    for (i, e) in y.all_entities.iter().enumerate() {
        let name = name_of(e.def.archetype_name);
        if name.to_lowercase().contains(needle) {
            out.push(EntityResult {
                name,
                archetype: e.def.archetype_name,
                position: e.def.position,
                rotation: e.def.rotation,
                ymap: ymap.to_string(),
                index: i,
            });
        }
    }
}
