//! Typed writers: build a [`Meta`] from the typed fields of a [`YmapFile`] / [`YtypFile`]
//! (`YmapFile.Save`, `YtypFile.Save` and the `MetaWrapper.Save` methods of CodeWalker), using
//! [`MetaBuilder`].
//!
//! Structures that the typed model keeps only as raw references (entity / archetype extensions,
//! container LODs, prop instance lists, composite entity types, room attached objects, ...) are
//! deep-copied from the loaded [`Meta`] by [`MetaCopier`], guided by the structure schemas, so no
//! data is lost on a save.

use glam::{Vec3, Vec4};

use cw_core::Result;

use crate::meta::{
    ExtensionRef, Meta, MetaArray, MetaEnumInfo, MetaPointer, MetaStructureEntryDataType,
    MetaStructureEntryInfo, MetaStructureInfo, type_name,
};
use crate::meta_build::MetaBuilder;
use crate::names::mn;
use crate::schema;
use crate::xml_util::get_hash;
use crate::ymap::{
    BoxOccluder, CCarGen, CEntityDef, CMapData, CMloInstanceDef, CTimeCycleModifier, GrassBatch,
    GrassInstanceData, GrassInstanceListDef, OccludeModel, YmapFile,
};
use crate::ytyp::{
    Archetype, ArchetypeKind, CBaseArchetypeDef, CMapTypes, CMloEntitySet, CMloPortalDef,
    CMloRoomDef, CMloTimeCycleModifier, MloData, YtypFile,
};

// ---------------------------------------------------------------------------------------------
// Byte buffer helpers
// ---------------------------------------------------------------------------------------------

/// Little-endian fixed-size structure buffer.
pub(crate) struct Buf(pub Vec<u8>);

impl Buf {
    pub fn zeros(n: usize) -> Self {
        Buf(vec![0u8; n])
    }
    pub fn u8(&mut self, o: usize, v: u8) {
        self.0[o] = v;
    }
    pub fn u16(&mut self, o: usize, v: u16) {
        self.0[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    pub fn i16(&mut self, o: usize, v: i16) {
        self.0[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    pub fn u32(&mut self, o: usize, v: u32) {
        self.0[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    pub fn i32(&mut self, o: usize, v: i32) {
        self.0[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    pub fn f32(&mut self, o: usize, v: f32) {
        self.0[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    pub fn u64(&mut self, o: usize, v: u64) {
        self.0[o..o + 8].copy_from_slice(&v.to_le_bytes());
    }
    pub fn vec3(&mut self, o: usize, v: Vec3) {
        self.f32(o, v.x);
        self.f32(o + 4, v.y);
        self.f32(o + 8, v.z);
    }
    pub fn vec4(&mut self, o: usize, v: Vec4) {
        self.vec3(o, v.truncate());
        self.f32(o + 12, v.w);
    }
    pub fn arr(&mut self, o: usize, a: &MetaArray) {
        self.0[o..o + 16].copy_from_slice(&a.to_bytes());
    }
}

fn vec3_bytes(items: &[Vec3]) -> Vec<Vec<u8>> {
    items
        .iter()
        .map(|v| {
            let mut b = Buf::zeros(12);
            b.vec3(0, *v);
            b.0
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Schema driven deep copy between metas
// ---------------------------------------------------------------------------------------------

/// Copies structures (with everything they reference) from a loaded [`Meta`] into a
/// [`MetaBuilder`], relocating all pointers.
pub struct MetaCopier<'a> {
    src: &'a Meta,
}

impl<'a> MetaCopier<'a> {
    /// Copier reading from `src`.
    pub fn new(src: &'a Meta) -> Self {
        Self { src }
    }

    fn info(&self, name: u32) -> Option<&'a MetaStructureInfo> {
        self.src
            .structure_info(name)
            .or_else(|| schema::meta_structure_info(name))
    }

    fn enum_info(&self, name: u32) -> Option<&'a MetaEnumInfo> {
        self.src
            .enum_info(name)
            .or_else(|| schema::meta_enum_info(name))
    }

    /// Padded Vector3 array of the source meta (empty when unavailable).
    pub fn src_padded_vector3(&self, arr: &MetaArray) -> Vec<Vec4> {
        self.src.padded_vector3_array(arr).unwrap_or_default()
    }

    /// Copy the structure item a pointer refers to (its type is the name of its block) and
    /// return the new pointer value, `None` when it cannot be resolved.
    pub fn copy_item(&self, mb: &mut MetaBuilder, p: MetaPointer) -> Option<u64> {
        let block = self.src.block(p.block_id() as i32)?;
        let name = block.structure_name_hash;
        let size = self.info(name)?.structure_size.max(0) as usize;
        let off = p.offset() as usize;
        let bytes = block.data.get(off..off + size)?;
        let new = self.copy_struct(mb, name, bytes, 0, &[]).ok()?;
        Some(mb.add_item_ptr(name, &new))
    }

    /// Copy an array of structure pointers (`Array_StructurePointer`); unresolvable items are
    /// dropped.
    pub fn copy_pointer_array(&self, mb: &mut MetaBuilder, arr: &MetaArray) -> MetaArray {
        let Some(ptrs) = self.src.pointer_array(arr) else {
            return MetaArray::default();
        };
        let new: Vec<u64> = ptrs
            .into_iter()
            .filter_map(|p| {
                let r = self.copy_item(mb, p);
                if r.is_none() {
                    log::warn!("meta copy: dropped an unresolvable structure pointer");
                }
                r
            })
            .collect();
        mb.add_pointer_array(&new)
    }

    /// Copy extension references into a pointer array (`AddWrapperArrayPtr`).
    pub fn copy_extensions(&self, mb: &mut MetaBuilder, exts: &[ExtensionRef]) -> MetaArray {
        let new: Vec<u64> = exts
            .iter()
            .filter_map(|e| self.copy_item(mb, e.pointer))
            .collect();
        mb.add_pointer_array(&new)
    }

    /// Copy a primitive array (`Array_uint` and friends) keeping its block type.
    pub fn copy_raw_array(
        &self,
        mb: &mut MetaBuilder,
        arr: &MetaArray,
        item_size: usize,
    ) -> MetaArray {
        let count = arr.count1 as usize;
        if count == 0 {
            return MetaArray::default();
        }
        let Some(block) = self.src.block(arr.data_id() as i32) else {
            return MetaArray::default();
        };
        let off = arr.data_offset() as usize;
        let Some(data) = block.data.get(off..off + count * item_size) else {
            return MetaArray::default();
        };
        mb.add_item_array(block.structure_name_hash, data, count)
            .array()
    }

    fn copy_array(
        &self,
        mb: &mut MetaBuilder,
        arr: &MetaArray,
        item: &MetaStructureEntryInfo,
    ) -> MetaArray {
        use MetaStructureEntryDataType as T;
        if arr.count1 == 0 {
            return MetaArray::default();
        }
        let Some(t) = item.data_type() else {
            return MetaArray::default();
        };
        match t {
            T::StructurePointer => self.copy_pointer_array(mb, arr),
            T::Structure => {
                let Some(size) = self
                    .info(item.reference_key)
                    .map(|i| i.structure_size.max(0) as usize)
                else {
                    log::warn!(
                        "meta copy: unknown array item structure {:08X}",
                        item.reference_key
                    );
                    return MetaArray::default();
                };
                if size == 0 {
                    return MetaArray::default();
                }
                let Some(first) = self.src.block(arr.data_id() as i32) else {
                    return MetaArray::default();
                };
                let block_name = first.structure_name_hash;
                let mut bid = arr.data_id() as i32;
                let mut aoff = arr.data_offset() as usize;
                let mut items = Vec::with_capacity(arr.count1 as usize);
                for n in 0..arr.count1 {
                    let Some(blk) = self.src.block(bid) else {
                        break;
                    };
                    let Some(bytes) = blk.data.get(aoff..aoff + size) else {
                        break;
                    };
                    match self.copy_struct(mb, item.reference_key, bytes, 0, &[]) {
                        Ok(b) => items.push(b),
                        Err(_) => break,
                    }
                    aoff += size;
                    if n + 1 < arr.count1 && aoff >= blk.data_length.max(0) as usize {
                        aoff = 0;
                        bid += 1;
                    }
                }
                mb.add_item_array_ptr(block_name, &items)
            }
            T::Boolean | T::SignedByte | T::UnsignedByte => self.copy_raw_array(mb, arr, 1),
            T::SignedShort | T::UnsignedShort | T::ShortFlags => self.copy_raw_array(mb, arr, 2),
            T::SignedInt
            | T::UnsignedInt
            | T::Float
            | T::Hash
            | T::IntEnum
            | T::IntFlags1
            | T::IntFlags2 => self.copy_raw_array(mb, arr, 4),
            T::FloatXyz | T::FloatXyzw => self.copy_raw_array(mb, arr, 16),
            _ => MetaArray::default(),
        }
    }

    /// Copy the bytes of one structure of type `name`, relocating every array / string /
    /// pointer it contains into `mb` and registering the schemas. `base_off` is the offset of
    /// `bytes` inside the top-level structure; fields at the absolute offsets in `skip` are
    /// zeroed instead of copied (the caller fills them in).
    pub fn copy_struct(
        &self,
        mb: &mut MetaBuilder,
        name: u32,
        bytes: &[u8],
        base_off: usize,
        skip: &[usize],
    ) -> Result<Vec<u8>> {
        use MetaStructureEntryDataType as T;
        let mut out = bytes.to_vec();
        let Some(si) = self.info(name) else {
            return Ok(out);
        };
        mb.add_structure_info_raw(si);
        out.resize(out.len().max(si.structure_size.max(0) as usize), 0);
        let mut arr_entry = MetaStructureEntryInfo::default();
        for e in &si.entries {
            if e.entry_name_hash == type_name::ARRAYINFO {
                arr_entry = *e;
                continue;
            }
            let Some(t) = e.data_type() else { continue };
            if matches!(
                t,
                T::IntEnum | T::ByteEnum | T::IntFlags1 | T::IntFlags2 | T::ShortFlags
            ) && let Some(ei) = self.enum_info(e.reference_key)
            {
                mb.add_enum_info_raw(ei);
            }
            let off = e.data_offset.max(0) as usize;
            let skipped = skip.contains(&(base_off + off));
            let ai = if e.reference_type_index >= 0
                && let Some(x) = si.entries.get(e.reference_type_index as usize)
                && x.entry_name_hash == type_name::ARRAYINFO
            {
                *x
            } else {
                arr_entry
            };
            match t {
                T::Array | T::CharPointer => {
                    if off + 16 > out.len() {
                        continue;
                    }
                    let a = MetaArray::read(&mut cw_core::DataReader::new(&out[off..off + 16]))?;
                    let new = if skipped || a.count1 == 0 && a.pointer == 0 {
                        MetaArray::default()
                    } else if t == T::CharPointer {
                        match self.src.string(&a) {
                            Some(s) if !s.is_empty() => mb.add_string_ptr(&s),
                            _ => MetaArray::default(),
                        }
                    } else {
                        self.copy_array(mb, &a, &ai)
                    };
                    out[off..off + 16].copy_from_slice(&new.to_bytes());
                }
                T::DataBlockPointer => {
                    if off + 8 > out.len() {
                        continue;
                    }
                    let ptr = u64::from_le_bytes(out[off..off + 8].try_into().unwrap_or([0; 8]));
                    let new = if skipped || ptr == 0 {
                        0
                    } else if let Some(b) = self.src.block((ptr & 0xFFF) as i32) {
                        mb.add_data_block_ptr(&b.data, b.structure_name_hash)
                    } else {
                        0
                    };
                    out[off..off + 8].copy_from_slice(&new.to_le_bytes());
                }
                T::StructurePointer => {
                    if off + 8 > out.len() {
                        continue;
                    }
                    let ptr = u64::from_le_bytes(out[off..off + 8].try_into().unwrap_or([0; 8]));
                    let new = if skipped || ptr == 0 {
                        0
                    } else {
                        self.copy_item(mb, MetaPointer { pointer: ptr })
                            .unwrap_or(0)
                    };
                    out[off..off + 8].copy_from_slice(&new.to_le_bytes());
                }
                T::Structure => {
                    let Some(sub) = self.info(e.reference_key) else {
                        continue;
                    };
                    let size = sub.structure_size.max(0) as usize;
                    if off + size > out.len() {
                        continue;
                    }
                    let new = self.copy_struct(
                        mb,
                        e.reference_key,
                        &out[off..off + size],
                        base_off + off,
                        skip,
                    )?;
                    out[off..off + size].copy_from_slice(&new[..size]);
                }
                _ => {}
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------------------------
// Fixed structure writers (ymap)
// ---------------------------------------------------------------------------------------------

/// `CEntityDef` bytes (128) with the given extensions array.
pub fn entity_def_bytes(d: &CEntityDef, extensions: &MetaArray) -> Vec<u8> {
    let mut b = Buf::zeros(128);
    b.u32(8, d.archetype_name);
    b.u32(12, d.flags);
    b.u32(16, d.guid);
    b.vec3(32, d.position);
    b.vec4(48, d.rotation);
    b.f32(64, d.scale_xy);
    b.f32(68, d.scale_z);
    b.i32(72, d.parent_index);
    b.f32(76, d.lod_dist);
    b.f32(80, d.child_lod_dist);
    b.i32(84, d.lod_level);
    b.u32(88, d.num_children);
    b.i32(92, d.priority_level);
    b.arr(96, extensions);
    b.i32(112, d.ambient_occlusion_multiplier);
    b.i32(116, d.artificial_ambient_occlusion);
    b.u32(120, d.tint_value);
    b.0
}

/// `CMloInstanceDef` bytes (160).
pub fn mlo_instance_bytes(
    d: &CEntityDef,
    m: &CMloInstanceDef,
    extensions: &MetaArray,
    default_entity_sets: &MetaArray,
) -> Vec<u8> {
    let mut b = Buf(entity_def_bytes(d, extensions));
    b.0.resize(160, 0);
    b.u32(128, m.group_id);
    b.u32(132, m.floor_id);
    b.arr(136, default_entity_sets);
    b.u32(152, m.num_exit_portals);
    b.u32(156, m.mlo_inst_flags);
    b.0
}

/// `CCarGen` bytes (80).
pub fn car_gen_bytes(c: &CCarGen) -> Vec<u8> {
    let mut b = Buf::zeros(80);
    b.vec3(16, c.position);
    b.f32(32, c.orient_x);
    b.f32(36, c.orient_y);
    b.f32(40, c.perpendicular_length);
    b.u32(44, c.car_model);
    b.u32(48, c.flags);
    for (i, v) in c.body_color_remap.iter().enumerate() {
        b.i32(52 + i * 4, *v);
    }
    b.u32(68, c.pop_group);
    b.u8(72, c.livery as u8);
    b.0
}

/// `CTimeCycleModifier` bytes (64).
pub fn time_cycle_modifier_bytes(t: &CTimeCycleModifier) -> Vec<u8> {
    let mut b = Buf::zeros(64);
    b.u32(8, t.name);
    b.vec4(16, t.min_extents);
    b.vec4(32, t.max_extents);
    b.f32(48, t.percentage);
    b.f32(52, t.range);
    b.u32(56, t.start_hour);
    b.u32(60, t.end_hour);
    b.0
}

/// `BoxOccluder` bytes (16).
pub fn box_occluder_bytes(o: &BoxOccluder) -> Vec<u8> {
    let mut b = Buf::zeros(16);
    b.i16(0, o.i_center_x);
    b.i16(2, o.i_center_y);
    b.i16(4, o.i_center_z);
    b.i16(6, o.i_cos_z);
    b.i16(8, o.i_length);
    b.i16(10, o.i_width);
    b.i16(12, o.i_height);
    b.i16(14, o.i_sin_z);
    b.0
}

/// `OccludeModel` bytes (64) with the data block pointer `verts`.
pub fn occlude_model_bytes(o: &OccludeModel, verts: u64) -> Vec<u8> {
    let mut b = Buf::zeros(64);
    b.vec3(0, o.bmin);
    b.vec3(16, o.bmax);
    b.u32(32, o.data_size);
    b.u64(40, verts);
    b.u16(48, o.num_verts_in_bytes);
    b.u16(50, o.num_tris);
    b.u32(52, o.flags);
    b.0
}

/// `rage__fwGrassInstanceListDef` bytes (96).
pub fn grass_batch_bytes(g: &GrassInstanceListDef, instances: &MetaArray) -> Vec<u8> {
    let mut b = Buf::zeros(96);
    b.vec4(0, g.aabb_min);
    b.vec4(16, g.aabb_max);
    b.vec3(32, g.scale_range);
    b.u32(48, g.archetype_name);
    b.u32(52, g.lod_dist);
    b.f32(56, g.lod_fade_start_dist);
    b.f32(60, g.lod_inst_fade_range);
    b.f32(64, g.orient_to_terrain);
    b.arr(72, instances);
    b.0
}

/// `rage__fwGrassInstanceListDef__InstanceData` bytes (16).
pub fn grass_instance_bytes(i: &GrassInstanceData) -> Vec<u8> {
    let mut b = Buf::zeros(16);
    for (k, p) in i.position.iter().enumerate() {
        b.u16(k * 2, *p);
    }
    b.u8(6, i.normal_x);
    b.u8(7, i.normal_y);
    b.u8(8, i.color[0]);
    b.u8(9, i.color[1]);
    b.u8(10, i.color[2]);
    b.u8(11, i.scale);
    b.u8(12, i.ao);
    b.u8(13, i.pad[0]);
    b.u8(14, i.pad[1]);
    b.u8(15, i.pad[2]);
    b.0
}

// ---------------------------------------------------------------------------------------------
// Fixed structure writers (ytyp)
// ---------------------------------------------------------------------------------------------

/// `CBaseArchetypeDef` bytes (144) with the given extensions array.
pub fn base_archetype_bytes(a: &CBaseArchetypeDef, extensions: &MetaArray) -> Vec<u8> {
    let mut b = Buf::zeros(144);
    b.f32(8, a.lod_dist);
    b.u32(12, a.flags);
    b.u32(16, a.special_attribute);
    b.vec3(32, a.bb_min);
    b.vec3(48, a.bb_max);
    b.vec3(64, a.bs_centre);
    b.f32(80, a.bs_radius);
    b.f32(84, a.hd_texture_dist);
    b.u32(88, a.name);
    b.u32(92, a.texture_dictionary);
    b.u32(96, a.clip_dictionary);
    b.u32(100, a.drawable_dictionary);
    b.u32(104, a.physics_dictionary);
    b.i32(108, a.asset_type);
    b.u32(112, a.asset_name);
    b.arr(120, extensions);
    b.0
}

/// `CMloRoomDef` bytes (112).
pub fn mlo_room_bytes(r: &CMloRoomDef, name: &MetaArray, attached: &MetaArray) -> Vec<u8> {
    let mut b = Buf::zeros(112);
    b.arr(8, name);
    b.vec3(32, r.bb_min);
    b.vec3(48, r.bb_max);
    b.f32(64, r.blend);
    b.u32(68, r.timecycle_name);
    b.u32(72, r.secondary_timecycle_name);
    b.u32(76, r.flags);
    b.u32(80, r.portal_count);
    b.i32(84, r.floor_id);
    b.i32(88, r.exterior_visibility_depth);
    b.arr(96, attached);
    b.0
}

/// `CMloPortalDef` bytes (64).
pub fn mlo_portal_bytes(p: &CMloPortalDef, corners: &MetaArray, attached: &MetaArray) -> Vec<u8> {
    let mut b = Buf::zeros(64);
    b.u32(8, p.room_from);
    b.u32(12, p.room_to);
    b.u32(16, p.flags);
    b.u32(20, p.mirror_priority);
    b.u32(24, p.opacity);
    b.u32(28, p.audio_occlusion);
    b.arr(32, corners);
    b.arr(48, attached);
    b.0
}

/// `CMloEntitySet` bytes (48).
pub fn mlo_entity_set_bytes(
    s: &CMloEntitySet,
    locations: &MetaArray,
    entities: &MetaArray,
) -> Vec<u8> {
    let mut b = Buf::zeros(48);
    b.u32(8, s.name);
    b.arr(16, locations);
    b.arr(32, entities);
    b.0
}

/// `CMloTimeCycleModifier` bytes (48).
pub fn mlo_time_cycle_modifier_bytes(t: &CMloTimeCycleModifier) -> Vec<u8> {
    let mut b = Buf::zeros(48);
    b.u32(8, t.name);
    b.vec4(16, t.sphere);
    b.f32(32, t.percentage);
    b.f32(36, t.range);
    b.u32(40, t.start_hour);
    b.u32(44, t.end_hour);
    b.0
}

// ---------------------------------------------------------------------------------------------
// YMAP
// ---------------------------------------------------------------------------------------------

/// `DateTime.UtcNow.ToString("dd MMMM yyyy HH:mm")`.
fn utc_now_string() -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    // civil_from_days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{:02} {} {} {:02}:{:02}",
        d,
        MONTHS[(m - 1) as usize],
        y,
        sod / 3600,
        (sod % 3600) / 60
    )
}

/// Name -> hash for the name fields (`hash_XXXXXXXX` strings keep their value).
fn name_hash(s: &str) -> u32 {
    get_hash(s)
}

/// Build the [`Meta`] of a ymap from its typed fields (`YmapFile.Save` up to the resource
/// builder). The entity extensions (and anything else kept raw) are copied from `y.meta`.
pub fn build_ymap_meta(y: &YmapFile) -> Result<Meta> {
    let mut mb = MetaBuilder::new();
    mb.ensure_block(mn("CMapData"));
    let cp = MetaCopier::new(&y.meta);

    // Start from the loaded CMapData so unknown/raw parts (container LODs, prop instances, ...)
    // survive; every array that is rebuilt below is zeroed by the copy first.
    let mut skip: Vec<usize> = vec![96, 128, 144, 160, 176 + 32, 224, 240];
    skip.extend((0..8).map(|i| 256 + 8 + i * 16));
    skip.extend([392 + 8, 392 + 24, 440 + 8, 440 + 24, 440 + 40, 440 + 56]);
    let base: Vec<u8> = y
        .meta
        .find_block(mn("CMapData"))
        .and_then(|b| b.data.get(..512))
        .map(|d| d.to_vec())
        .unwrap_or_else(|| vec![0u8; 512]);
    let has_info = y.meta.structure_info(mn("CMapData")).is_some();
    let mut cm = Buf(if has_info {
        cp.copy_struct(&mut mb, mn("CMapData"), &base, 0, &skip)?
    } else {
        vec![0u8; 512]
    });
    cm.0.resize(512, 0);
    // zero what the typed model owns when no schema was available to do it
    for o in &skip {
        if !has_info {
            cm.0[*o..*o + 16].fill(0);
        }
    }

    let cd: &CMapData = &y.cmap_data;
    let name_h = if y.name.is_empty() {
        cd.name
    } else {
        name_hash(&y.name)
    };
    let parent_h = name_hash(&y.parent);
    cm.u32(8, name_h);
    cm.u32(12, parent_h);
    cm.u32(16, y.flags);
    cm.u32(20, y.content_flags);
    cm.vec3(32, y.streaming_extents_min);
    cm.vec3(48, y.streaming_extents_max);
    cm.vec3(64, y.entities_extents_min);
    cm.vec3(80, y.entities_extents_max);
    cm.u32(176 + 8, cd.instanced_imap_link);

    // Entities: extensions first, then the items, then the pointer array.
    if !y.all_entities.is_empty() {
        let exts: Vec<MetaArray> = y
            .all_entities
            .iter()
            .map(|e| cp.copy_extensions(&mut mb, &e.extensions))
            .collect();
        let mut ptrs = Vec::with_capacity(y.all_entities.len());
        for (e, ext) in y.all_entities.iter().zip(&exts) {
            if let Some(m) = &e.mlo {
                let sets = cp.copy_raw_array(&mut mb, &m.default_entity_sets, 4);
                let bytes = mlo_instance_bytes(&e.def, m, ext, &sets);
                ptrs.push(mb.add_item_ptr(mn("CMloInstanceDef"), &bytes));
            } else {
                ptrs.push(mb.add_item_ptr(mn("CEntityDef"), &entity_def_bytes(&e.def, ext)));
            }
        }
        cm.arr(96, &mb.add_pointer_array(&ptrs));
    }

    let tcm: Vec<Vec<u8>> = y
        .time_cycle_modifiers
        .iter()
        .map(time_cycle_modifier_bytes)
        .collect();
    cm.arr(224, &mb.add_item_array_ptr(mn("CTimeCycleModifier"), &tcm));
    cm.arr(160, &mb.add_hash_array_ptr(&y.physics_dictionaries));
    let cg: Vec<Vec<u8>> = y.car_generators.iter().map(car_gen_bytes).collect();
    cm.arr(240, &mb.add_item_array_ptr(mn("CCarGen"), &cg));

    // Grass.
    if !y.grass_batches.is_empty() {
        let mut batches = Vec::with_capacity(y.grass_batches.len());
        for g in &y.grass_batches {
            batches.push(grass_batch_bytes(&g.batch, &grass_instances(&mut mb, g)));
        }
        let arr = mb.add_item_array_ptr(mn("rage__fwGrassInstanceListDef"), &batches);
        cm.arr(176 + 32, &arr);
    }

    // LOD lights (SOA).
    if !y.lod_light_directions.is_empty() {
        let soa = [
            mb.add_item_array_ptr(mn("FloatXYZ"), &vec3_bytes(&y.lod_light_directions)),
            mb.add_float_array_ptr(&y.lod_light_falloff),
            mb.add_float_array_ptr(&y.lod_light_falloff_exponent),
            mb.add_uint_array_ptr(&y.lod_light_time_and_state_flags),
            mb.add_uint_array_ptr(&y.lod_light_hash),
            mb.add_byte_array_ptr(&y.lod_light_cone_inner_angle),
            mb.add_byte_array_ptr(&y.lod_light_cone_outer_angle_or_cap_ext),
            mb.add_byte_array_ptr(&y.lod_light_corona_intensity),
        ];
        for (i, a) in soa.iter().enumerate() {
            cm.arr(256 + 8 + i * 16, a);
        }
    }
    if !y.distant_lod_light_positions.is_empty() {
        let pos =
            mb.add_item_array_ptr(mn("FloatXYZ"), &vec3_bytes(&y.distant_lod_light_positions));
        cm.arr(392 + 8, &pos);
        cm.arr(392 + 24, &mb.add_uint_array_ptr(&y.distant_lod_light_rgbi));
    }
    cm.u16(392 + 40, cd.distant_lod_lights_num_street_lights);
    cm.u16(392 + 42, cd.distant_lod_lights_category);

    // Box occluders.
    let bo: Vec<Vec<u8>> = y.box_occluders.iter().map(box_occluder_bytes).collect();
    cm.arr(128, &mb.add_item_array_ptr(mn("BoxOccluder"), &bo));

    // Occlude models (the vertex / index data comes from the loaded meta).
    let mut models = Vec::new();
    for m in &y.occlude_models {
        let id = (m.verts_pointer & 0xFFF) as u32;
        let off = ((m.verts_pointer >> 12) & 0xFFFFF) as u32;
        let Some(data) = y.meta.byte_array_at(id.wrapping_sub(1), off, m.data_size) else {
            log::warn!("ymap save: occlude model data not available, model dropped");
            continue;
        };
        let ptr = mb.add_data_block_ptr(&data, type_name::BYTE);
        models.push(occlude_model_bytes(m, ptr));
    }
    cm.arr(144, &mb.add_item_array_ptr(mn("OccludeModel"), &models));

    // Block description.
    let stem = if y.name.is_empty() {
        y.block_name.as_str()
    } else {
        y.name.as_str()
    };
    let block = &y.cmap_data.block;
    cm.u32(440, block.version);
    cm.u32(444, block.flags);
    cm.arr(440 + 8, &mb.add_string_ptr(stem));
    cm.arr(440 + 24, &mb.add_string_ptr("CodeWalker"));
    if !y.block_owner.is_empty() {
        cm.arr(440 + 40, &mb.add_string_ptr(&y.block_owner));
    }
    cm.arr(440 + 56, &mb.add_string_ptr(&utc_now_string()));

    mb.add_item(mn("CMapData"), &cm.0);

    // Schemas (as `YmapFile.Save`).
    if !y.grass_batches.is_empty() {
        for n in [
            "rage__spdAABB",
            "rage__fwGrassInstanceListDef__InstanceData",
            "rage__fwGrassInstanceListDef",
        ] {
            mb.add_structure_info(mn(n));
        }
    }
    for n in [
        "rage__fwInstancedMapData",
        "CLODLight",
        "CDistantLODLight",
        "CBlockDesc",
        "CMapData",
    ] {
        mb.add_structure_info(mn(n));
    }
    if !y.all_entities.is_empty() {
        mb.add_structure_info(mn("CEntityDef"));
        mb.add_structure_info(mn("CMloInstanceDef"));
        mb.add_enum_info(mn("rage__eLodType"));
        mb.add_enum_info(mn("rage__ePriorityLevel"));
    }
    if !y.time_cycle_modifiers.is_empty() {
        mb.add_structure_info(mn("CTimeCycleModifier"));
    }
    if !y.car_generators.is_empty() {
        mb.add_structure_info(mn("CCarGen"));
    }
    if !y.lod_light_directions.is_empty() || !y.distant_lod_light_positions.is_empty() {
        mb.add_structure_info(mn("FloatXYZ"));
    }
    if !y.box_occluders.is_empty() {
        mb.add_structure_info(mn("BoxOccluder"));
    }
    if !models.is_empty() {
        mb.add_structure_info(mn("OccludeModel"));
    }
    Ok(mb.get_meta(""))
}

fn grass_instances(mb: &mut MetaBuilder, g: &GrassBatch) -> MetaArray {
    let items: Vec<Vec<u8>> = g.instances.iter().map(grass_instance_bytes).collect();
    mb.add_item_array_ptr(mn("rage__fwGrassInstanceListDef__InstanceData"), &items)
}

// ---------------------------------------------------------------------------------------------
// YTYP
// ---------------------------------------------------------------------------------------------

fn pointer_array_of_entities(
    cp: &MetaCopier<'_>,
    mb: &mut MetaBuilder,
    ents: &[CEntityDef],
) -> MetaArray {
    // Entities of MLO archetypes / entity sets are stored as an `Array_StructurePointer`.
    let ptrs: Vec<u64> = ents
        .iter()
        .map(|e| {
            let ext = cp.copy_pointer_array(mb, &e.extensions);
            mb.add_item_ptr(mn("CEntityDef"), &entity_def_bytes(e, &ext))
        })
        .collect();
    mb.add_pointer_array(&ptrs)
}

fn save_mlo(cp: &MetaCopier<'_>, mb: &mut MetaBuilder, m: &MloData, base: &[u8]) -> Vec<u8> {
    let mut b = Buf(base.to_vec());
    b.0.resize(240, 0);
    let d = &m.def;
    b.u32(144, d.mlo_flags);
    b.arr(152, &pointer_array_of_entities(cp, mb, &m.entities));

    let rooms: Vec<Vec<u8>> = m
        .rooms
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let name = m.room_names.get(i).map(|s| s.as_str()).unwrap_or("");
            let name = if name.is_empty() {
                MetaArray::default()
            } else {
                mb.add_string_ptr(name)
            };
            let att = cp.copy_raw_array(mb, &r.attached_objects, 4);
            mlo_room_bytes(r, &name, &att)
        })
        .collect();
    b.arr(168, &mb.add_item_array_ptr(mn("CMloRoomDef"), &rooms));

    let portals: Vec<Vec<u8>> = m
        .portals
        .iter()
        .map(|p| {
            // The padding component of the stored Vector4 is not part of the typed model: keep
            // the loaded values where the corner still exists.
            let old_w = cp.src_padded_vector3(&p.def.corners);
            let corners: Vec<[f32; 4]> = p
                .corners
                .iter()
                .enumerate()
                .map(|(i, c)| [c.x, c.y, c.z, old_w.get(i).map(|v| v.w).unwrap_or(0.0)])
                .collect();
            let corners = mb.add_padded_vector3_array_ptr(&corners);
            let att = mb.add_uint_array_ptr(&p.attached_objects);
            mlo_portal_bytes(&p.def, &corners, &att)
        })
        .collect();
    b.arr(184, &mb.add_item_array_ptr(mn("CMloPortalDef"), &portals));

    let sets: Vec<Vec<u8>> = m
        .entity_sets
        .iter()
        .map(|s| {
            let loc = mb.add_uint_array_ptr(&s.locations);
            let ents = pointer_array_of_entities(cp, mb, &s.entities);
            mlo_entity_set_bytes(&s.def, &loc, &ents)
        })
        .collect();
    b.arr(200, &mb.add_item_array_ptr(mn("CMloEntitySet"), &sets));

    let tcm: Vec<Vec<u8>> = m
        .time_cycle_modifiers
        .iter()
        .map(mlo_time_cycle_modifier_bytes)
        .collect();
    b.arr(
        216,
        &mb.add_item_array_ptr(mn("CMloTimeCycleModifier"), &tcm),
    );
    b.0
}

fn save_archetype(cp: &MetaCopier<'_>, mb: &mut MetaBuilder, a: &Archetype) -> u64 {
    let ext = if a.extensions.is_empty() {
        MetaArray::default()
    } else {
        cp.copy_extensions(mb, &a.extensions)
    };
    let base = base_archetype_bytes(&a.base, &ext);
    match a.kind {
        ArchetypeKind::Time => {
            let mut b = Buf(base);
            b.0.resize(160, 0);
            b.u32(144, a.time_flags);
            mb.add_item_ptr(mn("CTimeArchetypeDef"), &b.0)
        }
        ArchetypeKind::Mlo => {
            let bytes = match &a.mlo {
                Some(m) => save_mlo(cp, mb, m, &base),
                None => {
                    let mut b = base;
                    b.resize(240, 0);
                    b
                }
            };
            mb.add_item_ptr(mn("CMloArchetypeDef"), &bytes)
        }
        ArchetypeKind::Base => mb.add_item_ptr(mn("CBaseArchetypeDef"), &base),
    }
}

/// Build the [`Meta`] of a ytyp from its typed fields (`YtypFile.Save` up to the resource
/// builder). Extensions and composite entity types are copied from `y.meta`.
pub fn build_ytyp_meta(y: &YtypFile) -> Result<Meta> {
    let mut mb = MetaBuilder::new();
    mb.ensure_block(mn("CMapTypes"));
    let cp = MetaCopier::new(&y.meta);

    let types: &CMapTypes = &y.cmap_types;
    let _ = types;
    let skip = [8usize, 24, 48];
    let base: Vec<u8> = y
        .meta
        .find_block(mn("CMapTypes"))
        .and_then(|b| b.data.get(..80))
        .map(|d| d.to_vec())
        .unwrap_or_else(|| vec![0u8; 80]);
    let has_info = y.meta.structure_info(mn("CMapTypes")).is_some();
    let mut mt = Buf(if has_info {
        cp.copy_struct(&mut mb, mn("CMapTypes"), &base, 0, &skip)?
    } else {
        vec![0u8; 80]
    });
    mt.0.resize(80, 0);
    if !has_info {
        for o in skip {
            mt.0[o..o + 16].fill(0);
        }
        mt.0[64..80].fill(0);
    }

    mt.arr(8, &cp.copy_extensions(&mut mb, &y.extensions));
    let ptrs: Vec<u64> = y
        .archetypes
        .iter()
        .map(|a| save_archetype(&cp, &mut mb, a))
        .collect();
    mt.arr(24, &mb.add_pointer_array(&ptrs));
    mt.u32(40, y.name_hash);
    mt.arr(48, &mb.add_uint_array_ptr(&y.dependencies));

    mb.add_item(mn("CMapTypes"), &mt.0);

    mb.add_structure_info(mn("CMapTypes"));
    if !y.archetypes.is_empty() {
        mb.add_structure_info(mn("CBaseArchetypeDef"));
        mb.add_enum_info(mn("rage__fwArchetypeDef__eAssetType"));
    }
    if y.archetypes.iter().any(|a| a.kind == ArchetypeKind::Mlo) {
        for n in [
            "CMloArchetypeDef",
            "CMloRoomDef",
            "CMloPortalDef",
            "CMloEntitySet",
            "CMloTimeCycleModifier",
        ] {
            mb.add_structure_info(mn(n));
        }
    }
    if y.archetypes.iter().any(|a| {
        a.mlo.as_ref().is_some_and(|m| {
            !m.entities.is_empty() || m.entity_sets.iter().any(|s| !s.entities.is_empty())
        })
    }) {
        mb.add_structure_info(mn("CEntityDef"));
        mb.add_enum_info(mn("rage__eLodType"));
        mb.add_enum_info(mn("rage__ePriorityLevel"));
    }
    if y.archetypes.iter().any(|a| a.kind == ArchetypeKind::Time) {
        mb.add_structure_info(mn("CTimeArchetypeDef"));
    }
    Ok(mb.get_meta(""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ymap::{CEntityDef, YmapEntity};

    fn entity(pos_x: f32) -> YmapEntity {
        let mut def = CEntityDef {
            archetype_name: 0x1234_5678,
            scale_xy: 1.0,
            scale_z: 1.0,
            parent_index: -1,
            ..Default::default()
        };
        def.position.x = pos_x;
        def.rotation.w = 1.0;
        YmapEntity {
            def,
            mlo: None,
            extensions: Vec::new(),
            parent: None,
        }
    }

    /// Build a ymap from typed fields, save, reload, edit an entity position, save and reload.
    #[test]
    fn typed_ymap_edit_roundtrip() {
        let mut y = YmapFile::default();
        y.all_entities.push(entity(1.5));
        y.all_entities.push(entity(-7.0));
        let bytes = y.to_resource_bytes().expect("save");
        let mut y2 = YmapFile::from_bytes(&bytes).expect("reload");
        assert_eq!(y2.all_entities.len(), 2);
        assert_eq!(y2.all_entities[0].def.position.x, 1.5);
        assert_eq!(y2.all_entities[1].def.archetype_name, 0x1234_5678);
        y2.all_entities[1].def.position.x = 42.25;
        let bytes2 = y2.to_resource_bytes().expect("save 2");
        let y3 = YmapFile::from_bytes(&bytes2).expect("reload 2");
        assert_eq!(y3.all_entities[1].def.position.x, 42.25);
        assert_eq!(y3.all_entities[0].def.position.x, 1.5);
    }
}
