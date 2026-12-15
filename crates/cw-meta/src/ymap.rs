//! YMAP files (`YmapFile.cs`): typed map data read from a meta resource.

use glam::{Mat4, Quat, Vec3, Vec4};

use cw_core::{DataReader, Error, JenkIndex, RawResource, Result};

use crate::meta::{
    ArrayStructure, ExtensionRef, Meta, MetaArray, MetaPointer, MetaStruct, type_name,
};
use crate::names::mn;

fn rd_arr(r: &mut DataReader<'_>, off: usize) -> Result<MetaArray> {
    r.set_position(off);
    MetaArray::read(r)
}

/// `CBlockDesc` (72 bytes).
#[derive(Clone, Debug, Default)]
pub struct CBlockDesc {
    pub version: u32,
    pub flags: u32,
    pub name: MetaArray,
    pub exported_by: MetaArray,
    pub owner: MetaArray,
    pub time: MetaArray,
}

impl CBlockDesc {
    fn read_at(r: &mut DataReader<'_>, off: usize) -> Result<Self> {
        r.set_position(off);
        let version = r.u32()?;
        let flags = r.u32()?;
        Ok(Self {
            version,
            flags,
            name: rd_arr(r, off + 8)?,
            exported_by: rd_arr(r, off + 24)?,
            owner: rd_arr(r, off + 40)?,
            time: rd_arr(r, off + 56)?,
        })
    }
}

/// `CMapData` (512 bytes): the root structure of a YMAP.
#[derive(Clone, Debug, Default)]
pub struct CMapData {
    pub name: u32,
    pub parent: u32,
    pub flags: u32,
    pub content_flags: u32,
    pub streaming_extents_min: Vec3,
    pub streaming_extents_max: Vec3,
    pub entities_extents_min: Vec3,
    pub entities_extents_max: Vec3,
    pub entities: MetaArray,
    pub container_lods: MetaArray,
    pub box_occluders: MetaArray,
    pub occlude_models: MetaArray,
    pub physics_dictionaries: MetaArray,
    /// `rage__fwInstancedMapData` import link hash (`ImapLink`).
    pub instanced_imap_link: u32,
    pub instanced_prop_instance_list: MetaArray,
    pub instanced_grass_instance_list: MetaArray,
    pub time_cycle_modifiers: MetaArray,
    pub car_generators: MetaArray,
    pub lod_lights_soa: [MetaArray; 8],
    pub distant_lod_lights_soa_position: MetaArray,
    pub distant_lod_lights_soa_rgbi: MetaArray,
    pub distant_lod_lights_num_street_lights: u16,
    pub distant_lod_lights_category: u16,
    pub block: CBlockDesc,
}

impl MetaStruct for CMapData {
    const SIZE: usize = 512;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        let mut m = CMapData::default();
        r.set_position(8);
        m.name = r.u32()?;
        m.parent = r.u32()?;
        m.flags = r.u32()?;
        m.content_flags = r.u32()?;
        r.set_position(32);
        m.streaming_extents_min = r.vec3()?;
        r.set_position(48);
        m.streaming_extents_max = r.vec3()?;
        r.set_position(64);
        m.entities_extents_min = r.vec3()?;
        r.set_position(80);
        m.entities_extents_max = r.vec3()?;
        m.entities = rd_arr(r, 96)?;
        m.container_lods = rd_arr(r, 112)?;
        m.box_occluders = rd_arr(r, 128)?;
        m.occlude_models = rd_arr(r, 144)?;
        m.physics_dictionaries = rd_arr(r, 160)?;
        r.set_position(176 + 8);
        m.instanced_imap_link = r.u32()?;
        m.instanced_prop_instance_list = rd_arr(r, 176 + 16)?;
        m.instanced_grass_instance_list = rd_arr(r, 176 + 32)?;
        m.time_cycle_modifiers = rd_arr(r, 224)?;
        m.car_generators = rd_arr(r, 240)?;
        // CLODLight (136 bytes): arrays at +8, +24, ... +120 (8 arrays of 16 bytes)
        for (i, soa) in m.lod_lights_soa.iter_mut().enumerate() {
            *soa = rd_arr(r, 256 + 8 + i * 16)?;
        }
        // CDistantLODLight (48 bytes) at 392: position@8, RGBI@24, numStreetLights@40, category@42
        m.distant_lod_lights_soa_position = rd_arr(r, 392 + 8)?;
        m.distant_lod_lights_soa_rgbi = rd_arr(r, 392 + 24)?;
        r.set_position(392 + 40);
        m.distant_lod_lights_num_street_lights = r.u16()?;
        m.distant_lod_lights_category = r.u16()?;
        m.block = CBlockDesc::read_at(r, 440)?;
        Ok(m)
    }
}

/// `CEntityDef` (128 bytes).
#[derive(Clone, Debug, Default)]
pub struct CEntityDef {
    pub archetype_name: u32,
    pub flags: u32,
    pub guid: u32,
    pub position: Vec3,
    /// Rotation quaternion as stored (x, y, z, w).
    pub rotation: Vec4,
    pub scale_xy: f32,
    pub scale_z: f32,
    pub parent_index: i32,
    pub lod_dist: f32,
    pub child_lod_dist: f32,
    /// `rage__eLodType`: 0 HD, 1 LOD, 2 SLOD1, 3 SLOD2, 4 SLOD3, 5 ORPHANHD, 6 SLOD4.
    pub lod_level: i32,
    pub num_children: u32,
    /// `rage__ePriorityLevel`.
    pub priority_level: i32,
    pub extensions: MetaArray,
    pub ambient_occlusion_multiplier: i32,
    pub artificial_ambient_occlusion: i32,
    pub tint_value: u32,
}

/// `rage__eLodType` value of ORPHAN_HD.
pub const LODTYPE_ORPHAN_HD: i32 = 5;

impl CEntityDef {
    fn read_at(r: &mut DataReader<'_>, base: usize) -> Result<Self> {
        r.set_position(base + 8);
        let archetype_name = r.u32()?;
        let flags = r.u32()?;
        let guid = r.u32()?;
        r.set_position(base + 32);
        let position = r.vec3()?;
        r.set_position(base + 48);
        let rotation = r.vec4()?;
        r.set_position(base + 64);
        let scale_xy = r.f32()?;
        let scale_z = r.f32()?;
        let parent_index = r.i32()?;
        let lod_dist = r.f32()?;
        let child_lod_dist = r.f32()?;
        let lod_level = r.i32()?;
        let num_children = r.u32()?;
        let priority_level = r.i32()?;
        let extensions = rd_arr(r, base + 96)?;
        r.set_position(base + 112);
        Ok(Self {
            archetype_name,
            flags,
            guid,
            position,
            rotation,
            scale_xy,
            scale_z,
            parent_index,
            lod_dist,
            child_lod_dist,
            lod_level,
            num_children,
            priority_level,
            extensions,
            ambient_occlusion_multiplier: r.i32()?,
            artificial_ambient_occlusion: r.i32()?,
            tint_value: r.u32()?,
        })
    }

    /// Entity scale (`Scale`): (scaleXY, scaleXY, scaleZ).
    pub fn scale(&self) -> Vec3 {
        Vec3::new(self.scale_xy, self.scale_xy, self.scale_z)
    }

    /// Orientation used by CodeWalker for a CEntityDef: the stored quaternion, inverted unless it
    /// is the identity (`YmapEntityDef.Orientation`). MLO instances use the raw quaternion.
    pub fn orientation(&self) -> Quat {
        quat_for_entity(self.rotation, true)
    }

    /// World matrix (`Matrix.Transformation(Zero, Identity, Scale, Zero, Orientation, Position)`).
    pub fn world_matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale(), self.orientation(), self.position)
    }

    /// Flag bit 3: the entity's parent is in another ymap (`LodInParentYmap`).
    pub fn lod_in_parent_ymap(&self) -> bool {
        (self.flags >> 3) & 1 == 1
    }
}

impl MetaStruct for CEntityDef {
    const SIZE: usize = 128;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        CEntityDef::read_at(r, 0)
    }
}

/// Convert a stored rotation to the orientation quaternion; `invert` inverts non-identity values
/// (SharpDX `Quaternion.Invert`: conjugate / lengthSquared).
fn quat_for_entity(rot: Vec4, invert: bool) -> Quat {
    let q = Quat::from_xyzw(rot.x, rot.y, rot.z, rot.w);
    if !invert || q == Quat::IDENTITY {
        return q;
    }
    let ls = q.length_squared();
    if ls == 0.0 {
        return q;
    }
    let inv = 1.0 / ls;
    Quat::from_xyzw(-q.x * inv, -q.y * inv, -q.z * inv, q.w * inv)
}

/// `CMloInstanceDef` (160 bytes): an entity plus MLO data.
#[derive(Clone, Debug, Default)]
pub struct CMloInstanceDef {
    pub entity: CEntityDef,
    pub group_id: u32,
    pub floor_id: u32,
    pub default_entity_sets: MetaArray,
    pub num_exit_portals: u32,
    pub mlo_inst_flags: u32,
}

impl CMloInstanceDef {
    /// World matrix: MLO instances use the raw (non-inverted) quaternion.
    pub fn world_matrix(&self) -> Mat4 {
        let q = quat_for_entity(self.entity.rotation, false);
        Mat4::from_scale_rotation_translation(self.entity.scale(), q, self.entity.position)
    }
}

impl MetaStruct for CMloInstanceDef {
    const SIZE: usize = 160;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        let entity = CEntityDef::read_at(r, 0)?;
        r.set_position(128);
        let group_id = r.u32()?;
        let floor_id = r.u32()?;
        let default_entity_sets = rd_arr(r, 136)?;
        r.set_position(152);
        Ok(Self {
            entity,
            group_id,
            floor_id,
            default_entity_sets,
            num_exit_portals: r.u32()?,
            mlo_inst_flags: r.u32()?,
        })
    }
}

/// `CCarGen` (80 bytes).
#[derive(Clone, Debug, Default)]
pub struct CCarGen {
    pub position: Vec3,
    pub orient_x: f32,
    pub orient_y: f32,
    pub perpendicular_length: f32,
    pub car_model: u32,
    pub flags: u32,
    pub body_color_remap: [i32; 4],
    pub pop_group: u32,
    pub livery: i8,
}

impl CCarGen {
    /// Orientation quaternion (`YmapCarGen.CCarGen` setup: yaw from atan2(orientY, orientX)).
    pub fn orientation(&self) -> Quat {
        let ang = self.orient_y.atan2(self.orient_x);
        Quat::from_rotation_z(ang)
    }
}

impl MetaStruct for CCarGen {
    const SIZE: usize = 80;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        r.set_position(16);
        let position = r.vec3()?;
        r.set_position(32);
        let orient_x = r.f32()?;
        let orient_y = r.f32()?;
        let perpendicular_length = r.f32()?;
        let car_model = r.u32()?;
        let flags = r.u32()?;
        let body_color_remap = [r.i32()?, r.i32()?, r.i32()?, r.i32()?];
        let pop_group = r.u32()?;
        let livery = r.i8()?;
        Ok(Self {
            position,
            orient_x,
            orient_y,
            perpendicular_length,
            car_model,
            flags,
            body_color_remap,
            pop_group,
            livery,
        })
    }
}

/// `CTimeCycleModifier` (64 bytes).
#[derive(Clone, Debug, Default)]
pub struct CTimeCycleModifier {
    pub name: u32,
    pub min_extents: Vec4,
    pub max_extents: Vec4,
    pub percentage: f32,
    pub range: f32,
    pub start_hour: u32,
    pub end_hour: u32,
}

impl MetaStruct for CTimeCycleModifier {
    const SIZE: usize = 64;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        r.set_position(8);
        let name = r.u32()?;
        r.set_position(16);
        let min_extents = r.vec4()?;
        let max_extents = r.vec4()?;
        Ok(Self {
            name,
            min_extents,
            max_extents,
            percentage: r.f32()?,
            range: r.f32()?,
            start_hour: r.u32()?,
            end_hour: r.u32()?,
        })
    }
}

/// `BoxOccluder` (16 bytes), raw fixed-point values.
#[derive(Clone, Copy, Debug, Default)]
pub struct BoxOccluder {
    pub i_center_x: i16,
    pub i_center_y: i16,
    pub i_center_z: i16,
    pub i_cos_z: i16,
    pub i_length: i16,
    pub i_width: i16,
    pub i_height: i16,
    pub i_sin_z: i16,
}

impl BoxOccluder {
    /// Center position (`iCenter / 4`).
    pub fn position(&self) -> Vec3 {
        Vec3::new(
            self.i_center_x as f32,
            self.i_center_y as f32,
            self.i_center_z as f32,
        ) * 0.25
    }
    /// Size (`(iLength, iWidth, iHeight) / 4`).
    pub fn size(&self) -> Vec3 {
        Vec3::new(
            self.i_length as f32,
            self.i_width as f32,
            self.i_height as f32,
        ) * 0.25
    }
    /// Rotation angle around Z.
    pub fn angle(&self) -> f32 {
        (self.i_cos_z as f32 / 32767.0).atan2(self.i_sin_z as f32 / 32767.0)
    }
}

impl MetaStruct for BoxOccluder {
    const SIZE: usize = 16;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        Ok(Self {
            i_center_x: r.i16()?,
            i_center_y: r.i16()?,
            i_center_z: r.i16()?,
            i_cos_z: r.i16()?,
            i_length: r.i16()?,
            i_width: r.i16()?,
            i_height: r.i16()?,
            i_sin_z: r.i16()?,
        })
    }
}

/// `OccludeModel` (64 bytes).
#[derive(Clone, Debug, Default)]
pub struct OccludeModel {
    pub bmin: Vec3,
    pub bmax: Vec3,
    pub data_size: u32,
    /// Raw `DataBlockPointer` value.
    pub verts_pointer: u64,
    pub num_verts_in_bytes: u16,
    pub num_tris: u16,
    pub flags: u32,
}

impl MetaStruct for OccludeModel {
    const SIZE: usize = 64;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        let bmin = r.vec3()?;
        r.set_position(16);
        let bmax = r.vec3()?;
        r.set_position(32);
        let data_size = r.u32()?;
        r.set_position(40);
        let verts_pointer = r.u64()?;
        r.set_position(48);
        Ok(Self {
            bmin,
            bmax,
            data_size,
            verts_pointer,
            num_verts_in_bytes: r.u16()?,
            num_tris: r.u16()?,
            flags: r.u32()?,
        })
    }
}

/// Decoded occlude model geometry (`YmapOccludeModel.Load`).
#[derive(Clone, Debug, Default)]
pub struct OccludeModelData {
    pub vertices: Vec<Vec3>,
    pub indices: Vec<u8>,
}

/// `rage__fwGrassInstanceListDef` (96 bytes).
#[derive(Clone, Debug, Default)]
pub struct GrassInstanceListDef {
    pub aabb_min: Vec4,
    pub aabb_max: Vec4,
    pub scale_range: Vec3,
    pub archetype_name: u32,
    pub lod_dist: u32,
    pub lod_fade_start_dist: f32,
    pub lod_inst_fade_range: f32,
    pub orient_to_terrain: f32,
    pub instance_list: MetaArray,
}

impl MetaStruct for GrassInstanceListDef {
    const SIZE: usize = 96;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        let aabb_min = r.vec4()?;
        let aabb_max = r.vec4()?;
        let scale_range = r.vec3()?;
        r.set_position(48);
        let archetype_name = r.u32()?;
        let lod_dist = r.u32()?;
        let lod_fade_start_dist = r.f32()?;
        let lod_inst_fade_range = r.f32()?;
        let orient_to_terrain = r.f32()?;
        let instance_list = rd_arr(r, 72)?;
        Ok(Self {
            aabb_min,
            aabb_max,
            scale_range,
            archetype_name,
            lod_dist,
            lod_fade_start_dist,
            lod_inst_fade_range,
            orient_to_terrain,
            instance_list,
        })
    }
}

/// `rage__fwGrassInstanceListDef__InstanceData` (16 bytes).
#[derive(Clone, Copy, Debug, Default)]
pub struct GrassInstanceData {
    pub position: [u16; 3],
    pub normal_x: u8,
    pub normal_y: u8,
    pub color: [u8; 3],
    pub scale: u8,
    pub ao: u8,
    pub pad: [u8; 3],
}

impl MetaStruct for GrassInstanceData {
    const SIZE: usize = 16;
    fn read(r: &mut DataReader<'_>) -> Result<Self> {
        Ok(Self {
            position: [r.u16()?, r.u16()?, r.u16()?],
            normal_x: r.u8()?,
            normal_y: r.u8()?,
            color: [r.u8()?, r.u8()?, r.u8()?],
            scale: r.u8()?,
            ao: r.u8()?,
            pad: [r.u8()?, r.u8()?, r.u8()?],
        })
    }
}

/// A grass batch with its instances.
#[derive(Clone, Debug, Default)]
pub struct GrassBatch {
    pub batch: GrassInstanceListDef,
    pub instances: Vec<GrassInstanceData>,
}

/// Entity with the extension references and children computed during load.
#[derive(Clone, Debug, Default)]
pub struct YmapEntity {
    /// The raw entity definition.
    pub def: CEntityDef,
    /// Present when the entity is an MLO instance.
    pub mlo: Option<CMloInstanceDef>,
    /// Extension references (content not decoded).
    pub extensions: Vec<ExtensionRef>,
    /// Index of the parent entity in `YmapFile::all_entities`, if in this ymap.
    pub parent: Option<usize>,
}

impl YmapEntity {
    /// World matrix following `YmapEntityDef` (MLO instances use the raw rotation).
    pub fn world_matrix(&self) -> Mat4 {
        match &self.mlo {
            Some(m) => m.world_matrix(),
            None => self.def.world_matrix(),
        }
    }
}

/// A parsed YMAP file.
#[derive(Clone, Debug, Default)]
pub struct YmapFile {
    /// The underlying meta.
    pub meta: Meta,
    /// Root `CMapData`.
    pub cmap_data: CMapData,
    /// Name string (resolved from the hash).
    pub name: String,
    pub parent: String,
    pub flags: u32,
    pub content_flags: u32,
    pub streaming_extents_min: Vec3,
    pub streaming_extents_max: Vec3,
    pub entities_extents_min: Vec3,
    pub entities_extents_max: Vec3,
    /// Entities (MLO instances and plain entities) in file order: pointer-array order.
    pub all_entities: Vec<YmapEntity>,
    /// Indices into `all_entities` of the root entities (no parent in this ymap).
    pub root_entities: Vec<usize>,
    pub physics_dictionaries: Vec<u32>,
    pub car_generators: Vec<CCarGen>,
    pub time_cycle_modifiers: Vec<CTimeCycleModifier>,
    pub box_occluders: Vec<BoxOccluder>,
    pub occlude_models: Vec<OccludeModel>,
    pub grass_batches: Vec<GrassBatch>,
    /// Raw LOD light SOA arrays (direction, falloff, falloffExponent, timeAndStateFlags, hash,
    /// coneInnerAngle, coneOuterAngleOrCapExt, coronaIntensity), as the array headers.
    pub lod_lights: [MetaArray; 8],
    pub lod_light_directions: Vec<Vec3>,
    pub lod_light_falloff: Vec<f32>,
    pub lod_light_falloff_exponent: Vec<f32>,
    pub lod_light_time_and_state_flags: Vec<u32>,
    pub lod_light_hash: Vec<u32>,
    pub lod_light_cone_inner_angle: Vec<u8>,
    pub lod_light_cone_outer_angle_or_cap_ext: Vec<u8>,
    pub lod_light_corona_intensity: Vec<u8>,
    pub distant_lod_light_positions: Vec<Vec3>,
    pub distant_lod_light_rgbi: Vec<u32>,
    pub block_name: String,
    pub block_exported_by: String,
    pub block_owner: String,
    pub block_time: String,
    /// The original PSO file when this ymap was loaded from PSO format (the typed data is then
    /// derived from a Meta converted from it); `None` for RSC7 meta ymaps.
    pub pso: Option<std::sync::Arc<crate::pso::PsoFile>>,
}

impl YmapFile {
    /// Parse a YMAP from a meta resource (RSC7).
    pub fn from_resource(res: &RawResource) -> Result<YmapFile> {
        Self::from_meta(Meta::from_resource(res)?)
    }

    /// Build the typed YMAP from an already parsed [`Meta`].
    pub fn from_meta(meta: Meta) -> Result<YmapFile> {
        let cmap: CMapData = meta.typed_data(mn("CMapData"))?;
        let idx = JenkIndex::global();
        if let Some(strs) = meta.strings() {
            for s in &strs {
                idx.ensure(s);
            }
        }
        let name_of = |h: u32| {
            if h == 0 {
                String::new()
            } else {
                idx.name_or_hex(h)
            }
        };
        let mut y = YmapFile {
            name: name_of(cmap.name),
            parent: name_of(cmap.parent),
            flags: cmap.flags,
            content_flags: cmap.content_flags,
            streaming_extents_min: cmap.streaming_extents_min,
            streaming_extents_max: cmap.streaming_extents_max,
            entities_extents_min: cmap.entities_extents_min,
            entities_extents_max: cmap.entities_extents_max,
            ..Default::default()
        };

        y.physics_dictionaries = meta
            .hash_array(&cmap.physics_dictionaries)
            .unwrap_or_default();

        // Entities
        if let Some(ptrs) = meta.pointer_array(&cmap.entities) {
            let mlos: Vec<CMloInstanceDef> = meta.typed_pointer_array(mn("CMloInstanceDef"), &ptrs);
            let ents: Vec<CEntityDef> = meta.typed_pointer_array(mn("CEntityDef"), &ptrs);
            // CodeWalker order: plain entities first, then MLO instances; parentIndex
            // values index into this combined list.
            for e in ents {
                let exts = meta.extension_refs(&e.extensions);
                y.all_entities.push(YmapEntity {
                    def: e,
                    mlo: None,
                    extensions: exts,
                    parent: None,
                });
            }
            for m in mlos {
                let exts = meta.extension_refs(&m.entity.extensions);
                y.all_entities.push(YmapEntity {
                    def: m.entity.clone(),
                    mlo: Some(m),
                    extensions: exts,
                    parent: None,
                });
            }
        }
        y.build_hierarchy();

        y.car_generators = meta
            .convert_data_array(mn("CCarGen"), &cmap.car_generators)
            .unwrap_or_default();
        y.time_cycle_modifiers = meta
            .convert_data_array(mn("CTimeCycleModifier"), &cmap.time_cycle_modifiers)
            .unwrap_or_default();
        y.box_occluders = meta
            .convert_data_array(mn("BoxOccluder"), &cmap.box_occluders)
            .unwrap_or_default();
        y.occlude_models = meta
            .convert_data_array(mn("OccludeModel"), &cmap.occlude_models)
            .unwrap_or_default();

        // Grass batches
        let batches: Vec<GrassInstanceListDef> = meta
            .convert_data_array(
                mn("rage__fwGrassInstanceListDef"),
                &cmap.instanced_grass_instance_list,
            )
            .unwrap_or_default();
        for b in batches {
            let instances = meta
                .convert_data_array(
                    mn("rage__fwGrassInstanceListDef__InstanceData"),
                    &b.instance_list,
                )
                .unwrap_or_default();
            y.grass_batches.push(GrassBatch {
                batch: b,
                instances,
            });
        }

        // LOD lights (SOA)
        y.lod_lights = cmap.lod_lights_soa;
        let l = &cmap.lod_lights_soa;
        let v3 = mn("FloatXYZ");
        y.lod_light_directions = meta
            .convert_data_array::<Vec3>(v3, &l[0])
            .unwrap_or_default();
        y.lod_light_falloff = meta.float_array(&l[1]).unwrap_or_default();
        y.lod_light_falloff_exponent = meta.float_array(&l[2]).unwrap_or_default();
        y.lod_light_time_and_state_flags = meta.uint_array(&l[3]).unwrap_or_default();
        y.lod_light_hash = meta.uint_array(&l[4]).unwrap_or_default();
        y.lod_light_cone_inner_angle = meta.byte_array(&l[5]).unwrap_or_default();
        y.lod_light_cone_outer_angle_or_cap_ext = meta.byte_array(&l[6]).unwrap_or_default();
        y.lod_light_corona_intensity = meta.byte_array(&l[7]).unwrap_or_default();

        y.distant_lod_light_positions = meta
            .convert_data_array::<Vec3>(v3, &cmap.distant_lod_lights_soa_position)
            .unwrap_or_default();
        y.distant_lod_light_rgbi = meta
            .uint_array(&cmap.distant_lod_lights_soa_rgbi)
            .unwrap_or_default();

        y.block_name = meta.string(&cmap.block.name).unwrap_or_default();
        y.block_exported_by = meta.string(&cmap.block.exported_by).unwrap_or_default();
        y.block_owner = meta.string(&cmap.block.owner).unwrap_or_default();
        y.block_time = meta.string(&cmap.block.time).unwrap_or_default();

        y.cmap_data = cmap;
        y.meta = meta;
        Ok(y)
    }

    /// Determine entity parents and roots (`BuildStructure` logic in YmapFile.Load); call after
    /// adding / removing entities or changing `parent_index` / `lod_level`.
    pub fn build_hierarchy(&mut self) {
        let n = self.all_entities.len();
        self.root_entities.clear();
        for i in 0..n {
            let pi = self.all_entities[i].def.parent_index;
            let child = &self.all_entities[i].def;
            let mut is_root = true;
            let mut parent = None;
            if pi >= 0 && (pi as usize) < n && !child.lod_in_parent_ymap() {
                let p = &self.all_entities[pi as usize].def;
                let orphan_rule =
                    p.lod_level == LODTYPE_ORPHAN_HD && child.lod_level != LODTYPE_ORPHAN_HD;
                if !(p.lod_level <= child.lod_level || orphan_rule) {
                    is_root = false;
                    parent = Some(pi as usize);
                }
            }
            self.all_entities[i].parent = parent;
            if is_root {
                self.root_entities.push(i);
            }
        }
    }

    /// `IsScripted` flag.
    pub fn is_scripted(&self) -> bool {
        self.flags & 1 != 0
    }

    /// Decode the geometry of an occlude model (`YmapOccludeModel.Load`).
    pub fn occlude_model_data(&self, m: &OccludeModel) -> Result<OccludeModelData> {
        let id = (m.verts_pointer & 0xFFF) as u32;
        let off = ((m.verts_pointer >> 12) & 0xFFFFF) as u32;
        let data = self
            .meta
            .byte_array_at(id.wrapping_sub(1), off, m.data_size)
            .ok_or_else(|| Error::invalid("occlude model data block out of range"))?;
        let ind_off = m.num_verts_in_bytes as usize;
        let vcount = ind_off / 12;
        let mut vertices = Vec::with_capacity(vcount);
        for i in 0..vcount {
            let o = i * 12;
            let f = |k: usize| {
                f32::from_le_bytes([
                    data[o + k],
                    data[o + k + 1],
                    data[o + k + 2],
                    data[o + k + 3],
                ])
            };
            if o + 12 > data.len() {
                break;
            }
            vertices.push(Vec3::new(f(0), f(4), f(8)));
        }
        let indices = data.get(ind_off..).unwrap_or(&[]).to_vec();
        Ok(OccludeModelData { vertices, indices })
    }

    /// Extension references of an entity pointer, exposed for callers who need `MetaPointer`.
    pub fn extension_pointer(&self, e: &YmapEntity, i: usize) -> Option<MetaPointer> {
        e.extensions.get(i).map(|x| x.pointer)
    }
}

#[allow(dead_code)]
fn _unused(_: ArrayStructure) {
    let _ = type_name::UINT;
}
