//! Archetypes: the model definitions of `.ytyp` files (`Archetype.cs`), wrapped for fast lookup.

use std::ops::Deref;

use cw_core::glam::Vec3;
use cw_meta::ytyp::{ArchetypeKind, MloData};

/// An archetype (`CBaseArchetypeDef`, `CTimeArchetypeDef` or `CMloArchetypeDef`) plus the name of
/// the ytyp it came from. Dereferences to the [`cw_meta::ytyp::Archetype`] data.
#[derive(Clone, Debug)]
pub struct Archetype {
    /// The parsed definition.
    pub def: cw_meta::ytyp::Archetype,
    /// Lookup hash: `assetName`, or `name` when the asset name is empty (`Archetype.Hash`).
    pub hash: u32,
    /// Name hash of the ytyp file (`YtypFile.NameHash`), 0 for archetypes created at runtime.
    pub ytyp_hash: u32,
}

impl Deref for Archetype {
    type Target = cw_meta::ytyp::Archetype;
    fn deref(&self) -> &Self::Target {
        &self.def
    }
}

impl Archetype {
    /// Wrap a parsed archetype.
    pub fn new(def: cw_meta::ytyp::Archetype, ytyp_hash: u32) -> Self {
        let hash = def.hash();
        Self {
            def,
            hash,
            ytyp_hash,
        }
    }

    /// The archetype kind (base / time / mlo).
    pub fn kind(&self) -> ArchetypeKind {
        self.def.kind
    }

    /// True for `CMloArchetypeDef`.
    pub fn is_mlo(&self) -> bool {
        self.def.kind == ArchetypeKind::Mlo
    }

    /// True for `CTimeArchetypeDef` (only visible in certain hours).
    pub fn is_time(&self) -> bool {
        self.def.kind == ArchetypeKind::Time
    }

    /// MLO interior data (entities, rooms, portals, entity sets).
    pub fn mlo(&self) -> Option<&MloData> {
        self.def.mlo.as_ref()
    }

    /// `TimeArchetype.IsActive(hour)`: hour is `0.0..24.0`; non time archetypes are always active.
    pub fn is_active_at(&self, hour: f32) -> bool {
        if self.def.kind != ArchetypeKind::Time {
            return true;
        }
        let h = (hour as i32) % 24;
        if !(0..=23).contains(&h) {
            return true;
        }
        (self.def.time_flags >> h) & 1 == 1
    }

    /// Drawable dictionary (`.ydd`) name hash, 0 if none.
    pub fn drawable_dict(&self) -> u32 {
        self.def.base.drawable_dictionary
    }

    /// Texture dictionary (`.ytd`) name hash, 0 if none.
    pub fn texture_dict(&self) -> u32 {
        self.def.base.texture_dictionary
    }

    /// Clip dictionary (`.ycd`) name hash, 0 if none.
    pub fn clip_dict(&self) -> u32 {
        self.def.base.clip_dictionary
    }

    /// Model name hash (`name`).
    pub fn name_hash(&self) -> u32 {
        self.def.base.name
    }

    /// Asset (drawable file) name hash (`assetName`).
    pub fn asset_hash(&self) -> u32 {
        self.def.base.asset_name
    }

    /// Bounding box minimum.
    pub fn bb_min(&self) -> Vec3 {
        self.def.base.bb_min
    }

    /// Bounding box maximum.
    pub fn bb_max(&self) -> Vec3 {
        self.def.base.bb_max
    }

    /// Bounding sphere centre.
    pub fn bs_centre(&self) -> Vec3 {
        self.def.base.bs_centre
    }

    /// Bounding sphere radius.
    pub fn bs_radius(&self) -> f32 {
        self.def.base.bs_radius
    }

    /// LOD distance (`lodDist`).
    pub fn lod_dist(&self) -> f32 {
        self.def.base.lod_dist
    }

    /// Archetype flags (`flags`); bit 11 (2048) marks shadow proxies.
    pub fn flags(&self) -> u32 {
        self.def.base.flags
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_meta::ytyp::{Archetype as MetaArchetype, CBaseArchetypeDef};

    fn make(kind: ArchetypeKind, time_flags: u32, name: u32, asset: u32) -> Archetype {
        Archetype::new(
            MetaArchetype {
                kind,
                base: CBaseArchetypeDef {
                    name,
                    asset_name: asset,
                    ..Default::default()
                },
                time_flags,
                mlo: None,
                extensions: Vec::new(),
            },
            7,
        )
    }

    #[test]
    fn hash_prefers_asset_name() {
        assert_eq!(make(ArchetypeKind::Base, 0, 5, 9).hash, 9);
        assert_eq!(make(ArchetypeKind::Base, 0, 5, 0).hash, 5);
    }

    #[test]
    fn time_archetype_hours() {
        let a = make(ArchetypeKind::Time, 0b1111_0000, 1, 0);
        assert!(!a.is_active_at(3.5));
        assert!(a.is_active_at(4.0));
        assert!(a.is_active_at(7.99));
        assert!(!a.is_active_at(8.0));
        let b = make(ArchetypeKind::Base, 0, 1, 0);
        assert!(b.is_active_at(3.0));
    }
}
