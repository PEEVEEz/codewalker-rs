//! Entity and archetype extensions for picking (`WorldForm.GetExtensionBox`): where an extension
//! sits (its `offsetPosition`) and how big its pick box is.
//!
//! The ymap keeps its meta, so entity extensions are read synchronously. The archetype
//! extensions live in the ytyp, which the cache does not keep: they are loaded once per ytyp on
//! a worker thread ([`ArchExtCache`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cw_meta::meta::ExtensionRef;
use cw_meta::names::mn;
use cw_meta::{Meta, YtypFile};
use cw_world::{Archetype, GameFileCache};
use glam::Vec3;
use parking_lot::Mutex;

/// One extension of an entity or archetype.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtInfo {
    /// Structure name hash (`CExtensionDefDoor`, ...).
    pub name_hash: u32,
    /// `offsetPosition` in the entity's local space.
    pub offset: Vec3,
    /// Half size of the pick box (0.5, or the radius of a spawn point override).
    pub size: f32,
}

fn f32_at(d: &[u8], o: usize) -> Option<f32> {
    d.get(o..o + 4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Read the position and pick size of an extension (`GetExtensionBox`).
pub fn ext_info(meta: &Meta, r: &ExtensionRef) -> Option<ExtInfo> {
    let block = meta.block(r.pointer.block_id() as i32)?;
    let base = r.pointer.offset() as usize;
    let d = &block.data;
    let offset = Vec3::new(
        f32_at(d, base + 16)?,
        f32_at(d, base + 20)?,
        f32_at(d, base + 24)?,
    );
    let mut size = 0.5;
    if r.name_hash == mn("CExtensionDefSpawnPointOverride")
        && let Some(rad) = f32_at(d, base + 56)
        && rad > 0.0
    {
        size = rad;
    }
    Some(ExtInfo {
        name_hash: r.name_hash,
        offset,
        size,
    })
}

/// All extensions of a list of references.
pub fn ext_infos(meta: &Meta, refs: &[ExtensionRef]) -> Vec<ExtInfo> {
    refs.iter()
        .map(|r| {
            ext_info(meta, r).unwrap_or(ExtInfo {
                name_hash: r.name_hash,
                offset: Vec3::ZERO,
                size: 0.5,
            })
        })
        .collect()
}

/// Archetype extensions by archetype hash, loaded per ytyp in the background.
#[derive(Default)]
pub struct ArchExtCache {
    by_arch: Arc<Mutex<HashMap<u32, Arc<Vec<ExtInfo>>>>>,
    requested: Mutex<HashSet<u32>>,
}

impl ArchExtCache {
    /// Forget everything (game reload).
    pub fn clear(&self) {
        self.by_arch.lock().clear();
        self.requested.lock().clear();
    }

    /// Extensions of the archetype, once its ytyp has been read (starts reading it otherwise).
    pub fn get(&self, cache: &Arc<GameFileCache>, arch: &Archetype) -> Option<Arc<Vec<ExtInfo>>> {
        if arch.extensions.is_empty() {
            return None;
        }
        if let Some(v) = self.by_arch.lock().get(&arch.hash) {
            return Some(v.clone());
        }
        if self.requested.lock().insert(arch.ytyp_hash) {
            let index = cache.index();
            let rpf = cache.rpf().clone();
            let store = self.by_arch.clone();
            let ytyp_hash = arch.ytyp_hash;
            rayon::spawn(move || {
                let Some(info) = index.ytyps.get(&ytyp_hash) else {
                    return;
                };
                let Some(Ok(data)) = rpf.get_file_data(&info.path) else {
                    return;
                };
                let Ok(y) = YtypFile::from_bytes(&data, &info.name) else {
                    return;
                };
                let mut out = Vec::new();
                for a in &y.archetypes {
                    if a.extensions.is_empty() {
                        continue;
                    }
                    out.push((a.hash(), Arc::new(ext_infos(&y.meta, &a.extensions))));
                }
                store.lock().extend(out);
            });
        }
        None
    }
}

/// Box of an extension at an entity: local box centred on the offset, placed by the entity
/// matrix (CodeWalker scales the box by the entity scale as well).
pub fn ext_box(e: &ExtInfo) -> (Vec3, Vec3) {
    (
        e.offset - Vec3::splat(e.size),
        e.offset + Vec3::splat(e.size),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_is_centred_on_the_offset() {
        let e = ExtInfo {
            name_hash: 0,
            offset: Vec3::new(1.0, 2.0, 3.0),
            size: 0.5,
        };
        let (lo, hi) = ext_box(&e);
        assert_eq!(lo, Vec3::new(0.5, 1.5, 2.5));
        assert_eq!(hi, Vec3::new(1.5, 2.5, 3.5));
    }

    #[test]
    fn reads_offset_and_radius_from_meta_block() {
        let mut meta = Meta::default();
        let mut data = vec![0u8; 64];
        for (i, v) in [4.0f32, 5.0, 6.0].iter().enumerate() {
            data[16 + i * 4..20 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        data[56..60].copy_from_slice(&2.5f32.to_le_bytes());
        meta.data_blocks.push(cw_meta::meta::MetaDataBlock {
            structure_name_hash: 0,
            data_length: 64,
            data_pointer: 0,
            data,
        });
        let r = ExtensionRef {
            name_hash: mn("CExtensionDefSpawnPointOverride"),
            pointer: cw_meta::MetaPointer::new(1, 0),
        };
        let i = ext_info(&meta, &r).unwrap();
        assert_eq!(i.offset, Vec3::new(4.0, 5.0, 6.0));
        assert_eq!(i.size, 2.5);
        let door = ExtensionRef { name_hash: 1, ..r };
        assert_eq!(ext_info(&meta, &door).unwrap().size, 0.5);
    }
}
