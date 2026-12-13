//! YTYP files (`YtypFile.cs`, `Archetype.cs`): archetype definitions read from a meta resource.

use glam::{Vec3, Vec4};

use cw_core::{DataReader, JenkIndex, RawResource, Result};

use crate::meta::{ExtensionRef, Meta, MetaArray, MetaStruct};
use crate::names::mn;
use crate::ymap::CEntityDef;

fn rd_arr(r: &mut DataReader<'_>, off: usize) -> Result<MetaArray> {
    r.set_position(off);
    MetaArray::read(r)
}

/// `CBaseArchetypeDef` (144 bytes). `CTimeArchetypeDef` and `CMloArchetypeDef` start with it.
#[derive(Clone, Debug, Default)]
pub struct CBaseArchetypeDef {
    pub lod_dist: f32,
    pub flags: u32,
    pub special_attribute: u32,
    pub bb_min: Vec3,
    pub bb_max: Vec3,
    pub bs_centre: Vec3,
    pub bs_radius: f32,
    pub hd_texture_dist: f32,
    pub name: u32,
    pub texture_dictionary: u32,
    pub clip_dictionary: u32,
    pub drawable_dictionary: u32,
    pub physics_dictionary: u32,
    /// `rage__fwArchetypeDef__eAssetType`.
    pub asset_type: i32,
    pub asset_name: u32,
    pub extensions: MetaArray,
}

impl MetaStruct for CBaseArchetypeDef {
    const SIZE: usize = 144;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        r.set_position(8);
        let lod_dist = r.f32()?;
        let flags = r.u32()?;
        let special_attribute = r.u32()?;
        r.set_position(32);
        let bb_min = r.vec3()?;
        r.set_position(48);
        let bb_max = r.vec3()?;
        r.set_position(64);
        let bs_centre = r.vec3()?;
        r.set_position(80);
        Ok(Self {
            lod_dist,
            flags,
            special_attribute,
            bb_min,
            bb_max,
            bs_centre,
            bs_radius: r.f32()?,
            hd_texture_dist: r.f32()?,
            name: r.u32()?,
            texture_dictionary: r.u32()?,
            clip_dictionary: r.u32()?,
            drawable_dictionary: r.u32()?,
            physics_dictionary: r.u32()?,
            asset_type: r.i32()?,
            asset_name: r.u32()?,
            extensions: rd_arr(r, 120)?,
        })
    }
}

/// `CTimeArchetypeDef` (160 bytes).
#[derive(Clone, Debug, Default)]
pub struct CTimeArchetypeDef {
    pub base: CBaseArchetypeDef,
    pub time_flags: u32,
}

impl MetaStruct for CTimeArchetypeDef {
    const SIZE: usize = 160;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        let base = CBaseArchetypeDef::read(r)?;
        r.set_position(144);
        Ok(Self {
            base,
            time_flags: r.u32()?,
        })
    }
}

/// `CMloArchetypeDef` (240 bytes).
#[derive(Clone, Debug, Default)]
pub struct CMloArchetypeDef {
    pub base: CBaseArchetypeDef,
    pub mlo_flags: u32,
    pub entities: MetaArray,
    pub rooms: MetaArray,
    pub portals: MetaArray,
    pub entity_sets: MetaArray,
    pub time_cycle_modifiers: MetaArray,
}

impl MetaStruct for CMloArchetypeDef {
    const SIZE: usize = 240;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        let base = CBaseArchetypeDef::read(r)?;
        r.set_position(144);
        let mlo_flags = r.u32()?;
        Ok(Self {
            base,
            mlo_flags,
            entities: rd_arr(r, 152)?,
            rooms: rd_arr(r, 168)?,
            portals: rd_arr(r, 184)?,
            entity_sets: rd_arr(r, 200)?,
            time_cycle_modifiers: rd_arr(r, 216)?,
        })
    }
}

/// `CMloRoomDef` (112 bytes).
#[derive(Clone, Debug, Default)]
pub struct CMloRoomDef {
    pub name: MetaArray,
    pub bb_min: Vec3,
    pub bb_max: Vec3,
    pub blend: f32,
    pub timecycle_name: u32,
    pub secondary_timecycle_name: u32,
    pub flags: u32,
    pub portal_count: u32,
    pub floor_id: i32,
    pub exterior_visibility_depth: i32,
    pub attached_objects: MetaArray,
}

impl MetaStruct for CMloRoomDef {
    const SIZE: usize = 112;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        let name = rd_arr(r, 8)?;
        r.set_position(32);
        let bb_min = r.vec3()?;
        r.set_position(48);
        let bb_max = r.vec3()?;
        r.set_position(64);
        Ok(Self {
            name,
            bb_min,
            bb_max,
            blend: r.f32()?,
            timecycle_name: r.u32()?,
            secondary_timecycle_name: r.u32()?,
            flags: r.u32()?,
            portal_count: r.u32()?,
            floor_id: r.i32()?,
            exterior_visibility_depth: r.i32()?,
            attached_objects: rd_arr(r, 96)?,
        })
    }
}

/// `CMloPortalDef` (64 bytes).
#[derive(Clone, Debug, Default)]
pub struct CMloPortalDef {
    pub room_from: u32,
    pub room_to: u32,
    pub flags: u32,
    pub mirror_priority: u32,
    pub opacity: u32,
    pub audio_occlusion: u32,
    pub corners: MetaArray,
    pub attached_objects: MetaArray,
}

impl MetaStruct for CMloPortalDef {
    const SIZE: usize = 64;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        r.set_position(8);
        Ok(Self {
            room_from: r.u32()?,
            room_to: r.u32()?,
            flags: r.u32()?,
            mirror_priority: r.u32()?,
            opacity: r.u32()?,
            audio_occlusion: r.u32()?,
            corners: rd_arr(r, 32)?,
            attached_objects: rd_arr(r, 48)?,
        })
    }
}

/// `CMloEntitySet` (48 bytes).
#[derive(Clone, Debug, Default)]
pub struct CMloEntitySet {
    pub name: u32,
    pub locations: MetaArray,
    pub entities: MetaArray,
}

impl MetaStruct for CMloEntitySet {
    const SIZE: usize = 48;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        r.set_position(8);
        let name = r.u32()?;
        Ok(Self {
            name,
            locations: rd_arr(r, 16)?,
            entities: rd_arr(r, 32)?,
        })
    }
}

/// `CMloTimeCycleModifier` (48 bytes).
#[derive(Clone, Debug, Default)]
pub struct CMloTimeCycleModifier {
    pub name: u32,
    pub sphere: Vec4,
    pub percentage: f32,
    pub range: f32,
    pub start_hour: u32,
    pub end_hour: u32,
}

impl MetaStruct for CMloTimeCycleModifier {
    const SIZE: usize = 48;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        r.set_position(8);
        let name = r.u32()?;
        r.set_position(16);
        let sphere = r.vec4()?;
        Ok(Self {
            name,
            sphere,
            percentage: r.f32()?,
            range: r.f32()?,
            start_hour: r.u32()?,
            end_hour: r.u32()?,
        })
    }
}

/// `CMapTypes` (80 bytes): root of a YTYP.
#[derive(Clone, Debug, Default)]
pub struct CMapTypes {
    pub extensions: MetaArray,
    pub archetypes: MetaArray,
    pub name: u32,
    pub dependencies: MetaArray,
    pub composite_entity_types: MetaArray,
}

impl MetaStruct for CMapTypes {
    const SIZE: usize = 80;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        let extensions = rd_arr(r, 8)?;
        let archetypes = rd_arr(r, 24)?;
        r.set_position(40);
        let name = r.u32()?;
        Ok(Self {
            extensions,
            archetypes,
            name,
            dependencies: rd_arr(r, 48)?,
            composite_entity_types: rd_arr(r, 64)?,
        })
    }
}

/// Which archetype structure an [`Archetype`] came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchetypeKind {
    /// `CBaseArchetypeDef`.
    Base,
    /// `CTimeArchetypeDef`.
    Time,
    /// `CMloArchetypeDef`.
    Mlo,
}

/// MLO-specific data (`MloArchetype.LoadChildren`).
#[derive(Clone, Debug, Default)]
pub struct MloData {
    pub def: CMloArchetypeDef,
    pub entities: Vec<CEntityDef>,
    pub rooms: Vec<CMloRoomDef>,
    pub room_names: Vec<String>,
    pub portals: Vec<MloPortal>,
    pub entity_sets: Vec<MloEntitySet>,
    pub time_cycle_modifiers: Vec<CMloTimeCycleModifier>,
}

/// A portal with its decoded arrays.
#[derive(Clone, Debug, Default)]
pub struct MloPortal {
    pub def: CMloPortalDef,
    /// Corner points (stored padded as Vector4 in the file; w is dropped).
    pub corners: Vec<Vec3>,
    pub attached_objects: Vec<u32>,
}

/// An entity set with its locations and entities.
#[derive(Clone, Debug, Default)]
pub struct MloEntitySet {
    pub def: CMloEntitySet,
    pub locations: Vec<u32>,
    pub entities: Vec<CEntityDef>,
}

/// One archetype of a YTYP.
#[derive(Clone, Debug)]
pub struct Archetype {
    pub kind: ArchetypeKind,
    pub base: CBaseArchetypeDef,
    /// `CTimeArchetypeDef.timeFlags` (Time archetypes only).
    pub time_flags: u32,
    /// MLO data (MLO archetypes only).
    pub mlo: Option<MloData>,
    /// Extension references (content not decoded).
    pub extensions: Vec<ExtensionRef>,
}

impl Archetype {
    /// Name hash used for lookups: `assetName`, or `name` when the asset name is zero.
    pub fn hash(&self) -> u32 {
        if self.base.asset_name == 0 {
            self.base.name
        } else {
            self.base.asset_name
        }
    }

    /// Hours during which a time archetype is active (bit i = hour i).
    pub fn active_hours(&self) -> u32 {
        self.time_flags & 0xFF_FFFF
    }

    /// `TimeArchetype.IsActive(hour)`.
    pub fn is_active(&self, hour: u32) -> bool {
        if self.kind != ArchetypeKind::Time {
            return true;
        }
        let h = hour % 24;
        (self.time_flags >> h) & 1 == 1
    }

    /// `TimeArchetype.ExtraFlag` (bit 24).
    pub fn extra_flag(&self) -> bool {
        (self.time_flags >> 24) & 1 == 1
    }
}

/// A parsed YTYP file.
#[derive(Clone, Debug, Default)]
pub struct YtypFile {
    pub meta: Meta,
    pub cmap_types: CMapTypes,
    /// `NameHash` (the CMapTypes name, or the caller-supplied fallback).
    pub name_hash: u32,
    pub name: String,
    pub archetypes: Vec<Archetype>,
    pub dependencies: Vec<u32>,
    pub extensions: Vec<ExtensionRef>,
    /// The original PSO file when loaded from PSO format; `None` for RSC7 meta ytyps.
    pub pso: Option<std::sync::Arc<crate::pso::PsoFile>>,
}

impl YtypFile {
    /// Parse a YTYP from a meta resource. `entry_name` (e.g. `"vehicles.ytyp"`) is used for the
    /// name hash when `CMapTypes.name` is zero.
    pub fn from_resource(res: &RawResource, entry_name: Option<&str>) -> Result<YtypFile> {
        Self::from_meta(Meta::from_resource(res)?, entry_name)
    }

    /// Build the typed YTYP from an already parsed [`Meta`].
    pub fn from_meta(meta: Meta, entry_name: Option<&str>) -> Result<YtypFile> {
        let types: CMapTypes = meta.typed_data(mn("CMapTypes"))?;
        let idx = JenkIndex::global();
        if let Some(strs) = meta.strings() {
            for s in &strs {
                idx.ensure(s);
            }
        }
        let mut f = YtypFile {
            name_hash: types.name,
            ..Default::default()
        };
        if f.name_hash == 0
            && let Some(n) = entry_name
        {
            let lower = n.to_ascii_lowercase();
            let stem = lower.strip_suffix(".ytyp").unwrap_or(&lower);
            f.name_hash = cw_core::joaat(stem);
            idx.ensure(stem);
        }
        if f.name_hash != 0 {
            f.name = idx.name_or_hex(f.name_hash);
        }
        f.dependencies = meta.uint_array(&types.dependencies).unwrap_or_default();
        f.extensions = meta.extension_refs(&types.extensions);

        if let Some(ptrs) = meta.pointer_array(&types.archetypes) {
            for p in ptrs {
                let Some(block) = meta.block(p.block_id() as i32) else {
                    continue;
                };
                let off = p.offset() as usize;
                let name = block.structure_name_hash;
                let arch = if name == mn("CBaseArchetypeDef") {
                    convert_at::<CBaseArchetypeDef>(&meta, p.block_id() as i32, off)
                        .map(|b| (ArchetypeKind::Base, b, 0u32, None))
                } else if name == mn("CTimeArchetypeDef") {
                    convert_at::<CTimeArchetypeDef>(&meta, p.block_id() as i32, off)
                        .map(|t| (ArchetypeKind::Time, t.base, t.time_flags, None))
                } else if name == mn("CMloArchetypeDef") {
                    convert_at::<CMloArchetypeDef>(&meta, p.block_id() as i32, off).map(|m| {
                        (
                            ArchetypeKind::Mlo,
                            m.base.clone(),
                            0u32,
                            Some(load_mlo(&meta, m)),
                        )
                    })
                } else {
                    None
                };
                if let Some((kind, base, time_flags, mlo)) = arch {
                    for h in [
                        base.name,
                        base.asset_name,
                        base.texture_dictionary,
                        base.clip_dictionary,
                    ] {
                        let _ = h;
                    }
                    let extensions = meta.extension_refs(&base.extensions);
                    f.archetypes.push(Archetype {
                        kind,
                        base,
                        time_flags,
                        mlo,
                        extensions,
                    });
                }
            }
        }
        f.cmap_types = types;
        f.meta = meta;
        Ok(f)
    }
}

fn convert_at<T: MetaStruct>(meta: &Meta, block_id: i32, off: usize) -> Option<T> {
    let b = meta.block(block_id)?;
    crate::meta::convert_data::<T>(&b.data, off).ok()
}

/// Items of an `Array_StructurePointer` (real files); falls back to a contiguous
/// `Array_Structure` layout (as produced by older writers / PSO conversion).
fn ptr_or_contig<T: MetaStruct>(meta: &Meta, name: u32, arr: &MetaArray) -> Vec<T> {
    meta.convert_pointer_data_array(name, arr)
        .or_else(|| meta.convert_data_array(name, arr))
        .unwrap_or_default()
}

fn load_mlo(meta: &Meta, def: CMloArchetypeDef) -> MloData {
    let mut d = MloData::default();
    // The entities array is a contiguous array of CEntityDef (or CMloInstanceDef-sized) items;
    // CodeWalker reads it as CEntityDef via ConvertDataArray.
    d.entities = ptr_or_contig(meta, mn("CEntityDef"), &def.entities);
    d.rooms = meta
        .convert_data_array(mn("CMloRoomDef"), &def.rooms)
        .unwrap_or_default();
    d.room_names = d
        .rooms
        .iter()
        .map(|r| meta.string(&r.name).unwrap_or_default())
        .collect();
    let portals: Vec<CMloPortalDef> = meta
        .convert_data_array(mn("CMloPortalDef"), &def.portals)
        .unwrap_or_default();
    for p in portals {
        let corners = meta
            .padded_vector3_array(&p.corners)
            .unwrap_or_default()
            .into_iter()
            .map(|v| Vec3::new(v.x, v.y, v.z))
            .collect();
        let attached_objects = meta.uint_array(&p.attached_objects).unwrap_or_default();
        d.portals.push(MloPortal {
            def: p,
            corners,
            attached_objects,
        });
    }
    let sets: Vec<CMloEntitySet> = meta
        .convert_data_array(mn("CMloEntitySet"), &def.entity_sets)
        .unwrap_or_default();
    for s in sets {
        let locations = meta.uint_array(&s.locations).unwrap_or_default();
        let entities = ptr_or_contig(meta, mn("CEntityDef"), &s.entities);
        d.entity_sets.push(MloEntitySet {
            def: s,
            locations,
            entities,
        });
    }
    d.time_cycle_modifiers = meta
        .convert_data_array(mn("CMloTimeCycleModifier"), &def.time_cycle_modifiers)
        .unwrap_or_default();
    d.def = def;
    d
}
