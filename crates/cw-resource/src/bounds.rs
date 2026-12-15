//! Collision bounds (YBN) - port of `Bounds.cs` and `YbnFile.cs`.
//!
//! [`Bounds::read`] dispatches on the bound type byte at offset 0x10 exactly like
//! C# `Bounds.GetType`, and reads the type specific data that follows the common
//! 112 byte header. Geometry vertices are stored as quantised `i16` triples and
//! are decoded with `vertex * quantum` (the geometry centre, `center_geom`, is
//! added when positions are queried, as in `BoundGeometry.GetVertexPos`).

use cw_core::glam::{Mat4, Vec3, Vec4};
use cw_core::{Error, RawResource, Result};

use crate::base::{Aabb, ListHeader, PgDictionaryHeader, ResourceFileBase};
use crate::reader::{ResCursor, ResRead, ResourceReader};

/// Bound type byte (`BoundsType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoundsType {
    /// Sphere (0).
    Sphere,
    /// Capsule (1).
    Capsule,
    /// Box (3).
    Box,
    /// Geometry (4).
    Geometry,
    /// Geometry with BVH (8).
    GeometryBvh,
    /// Composite (10).
    Composite,
    /// Disc (12).
    Disc,
    /// Cylinder (13).
    Cylinder,
    /// Cloth (15).
    Cloth,
}

impl BoundsType {
    /// Decode the type byte; `None` for unknown types.
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Sphere,
            1 => Self::Capsule,
            3 => Self::Box,
            4 => Self::Geometry,
            8 => Self::GeometryBvh,
            10 => Self::Composite,
            12 => Self::Disc,
            13 => Self::Cylinder,
            15 => Self::Cloth,
            _ => return None,
        })
    }
    /// The raw type byte.
    pub fn to_u8(self) -> u8 {
        match self {
            Self::Sphere => 0,
            Self::Capsule => 1,
            Self::Box => 3,
            Self::Geometry => 4,
            Self::GeometryBvh => 8,
            Self::Composite => 10,
            Self::Disc => 12,
            Self::Cylinder => 13,
            Self::Cloth => 15,
        }
    }
}

/// `EBoundCompositeFlags` bit values.
#[allow(missing_docs)]
pub mod composite_flags {
    pub const UNKNOWN: u32 = 1;
    pub const MAP_WEAPON: u32 = 1 << 1;
    pub const MAP_DYNAMIC: u32 = 1 << 2;
    pub const MAP_ANIMAL: u32 = 1 << 3;
    pub const MAP_COVER: u32 = 1 << 4;
    pub const MAP_VEHICLE: u32 = 1 << 5;
    pub const VEHICLE_NOT_BVH: u32 = 1 << 6;
    pub const VEHICLE_BVH: u32 = 1 << 7;
    pub const VEHICLE_BOX: u32 = 1 << 8;
    pub const PED: u32 = 1 << 9;
    pub const RAGDOLL: u32 = 1 << 10;
    pub const ANIMAL: u32 = 1 << 11;
    pub const ANIMAL_RAGDOLL: u32 = 1 << 12;
    pub const OBJECT: u32 = 1 << 13;
    pub const OBJECT_ENV_CLOTH: u32 = 1 << 14;
    pub const PLANT: u32 = 1 << 15;
    pub const PROJECTILE: u32 = 1 << 16;
    pub const EXPLOSION: u32 = 1 << 17;
    pub const PICKUP: u32 = 1 << 18;
    pub const FOLIAGE: u32 = 1 << 19;
    pub const FORKLIFT_FORKS: u32 = 1 << 20;
    pub const TEST_WEAPON: u32 = 1 << 21;
    pub const TEST_CAMERA: u32 = 1 << 22;
    pub const TEST_AI: u32 = 1 << 23;
    pub const TEST_SCRIPT: u32 = 1 << 24;
    pub const TEST_VEHICLE_WHEEL: u32 = 1 << 25;
    pub const GLASS: u32 = 1 << 26;
    pub const MAP_RIVER: u32 = 1 << 27;
    pub const SMOKE: u32 = 1 << 28;
    pub const UNSMASHED: u32 = 1 << 29;
    pub const MAP_STAIRS: u32 = 1 << 30;
    pub const MAP_DEEP_SURFACE: u32 = 1 << 31;
}

/// `BoundCompositeChildrenFlags` (8 bytes): two `EBoundCompositeFlags` words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoundCompositeChildrenFlags {
    /// First flags word (see [`composite_flags`]).
    pub flags1: u32,
    /// Second flags word (see [`composite_flags`]).
    pub flags2: u32,
}

impl ResRead for BoundCompositeChildrenFlags {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            flags1: c.u32()?,
            flags2: c.u32()?,
        })
    }
}

/// `Matrix4F_s` (64 bytes): four columns with a flag word after each.
#[derive(Clone, Copy, Debug, Default)]
#[allow(missing_docs)]
pub struct Matrix4F {
    pub column1: Vec3,
    pub flags1: u32,
    pub column2: Vec3,
    pub flags2: u32,
    pub column3: Vec3,
    pub flags3: u32,
    pub column4: Vec3,
    pub flags4: u32,
}

impl ResRead for Matrix4F {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            column1: c.vec3()?,
            flags1: c.u32()?,
            column2: c.vec3()?,
            flags2: c.u32()?,
            column3: c.vec3()?,
            flags3: c.u32()?,
            column4: c.vec3()?,
            flags4: c.u32()?,
        })
    }
}

impl Matrix4F {
    /// `Matrix4F_s.ToMatrix`: the SharpDX row layout (translation in row 4) stored as
    /// glam columns, so `m.transform_point3(v)` equals C# `Vector3.Transform(v, M)`.
    pub fn to_mat4(&self) -> Mat4 {
        Mat4::from_cols(
            self.column1.extend(0.0),
            self.column2.extend(0.0),
            self.column3.extend(0.0),
            self.column4.extend(1.0),
        )
    }
}

/// `BoundMaterial_s` (8 bytes) with its bitfield accessors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BoundMaterial {
    /// First data word.
    pub data1: u32,
    /// Second data word.
    pub data2: u32,
}

impl ResRead for BoundMaterial {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            data1: c.u32()?,
            data2: c.u32()?,
        })
    }
}

impl BoundMaterial {
    /// Material type index (into [`BoundsMaterialTypes`]), bits 0..8 of `data1`.
    pub fn material_type(&self) -> u8 {
        (self.data1 & 0xFF) as u8
    }
    /// Procedural id, bits 8..16 of `data1`.
    pub fn procedural_id(&self) -> u8 {
        ((self.data1 >> 8) & 0xFF) as u8
    }
    /// Room id, bits 16..21 of `data1`.
    pub fn room_id(&self) -> u8 {
        ((self.data1 >> 16) & 0x1F) as u8
    }
    /// Ped density, bits 21..24 of `data1`.
    pub fn ped_density(&self) -> u8 {
        ((self.data1 >> 21) & 0x7) as u8
    }
    /// `EBoundMaterialFlags`: bits 24..32 of `data1` plus the low byte of `data2` shifted by 8.
    pub fn flags(&self) -> u16 {
        (((self.data1 >> 24) & 0xFF) | ((self.data2 & 0xFF) << 8)) as u16
    }
    /// Material colour index, bits 8..16 of `data2`.
    pub fn material_color_index(&self) -> u8 {
        ((self.data2 >> 8) & 0xFF) as u8
    }
    /// `Unk4`, bits 16..32 of `data2`.
    pub fn unk4(&self) -> u16 {
        ((self.data2 >> 16) & 0xFFFF) as u16
    }
}

/// `BoundMaterialColour` (4 bytes RGBA).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct BoundMaterialColour {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ResRead for BoundMaterialColour {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            r: c.u8()?,
            g: c.u8()?,
            b: c.u8()?,
            a: c.u8()?,
        })
    }
}

/// `BVHNode_s` (16 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct BvhNode {
    pub min: [i16; 3],
    pub max: [i16; 3],
    pub item_id: i16,
    pub item_count: i16,
}

impl ResRead for BvhNode {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            min: [c.i16()?, c.i16()?, c.i16()?],
            max: [c.i16()?, c.i16()?, c.i16()?],
            item_id: c.i16()?,
            item_count: c.i16()?,
        })
    }
}

/// `BVHTreeInfo_s` (16 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct BvhTreeInfo {
    pub min: [i16; 3],
    pub max: [i16; 3],
    pub node_index1: i16,
    pub node_index2: i16,
}

impl ResRead for BvhTreeInfo {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            min: [c.i16()?, c.i16()?, c.i16()?],
            max: [c.i16()?, c.i16()?, c.i16()?],
            node_index1: c.i16()?,
            node_index2: c.i16()?,
        })
    }
}

/// `BVH` block (128 bytes).
#[derive(Clone, Debug, Default)]
#[allow(missing_docs)]
pub struct Bvh {
    /// Node list (`ResourceSimpleList64b_s`: all `capacity` entries are read, like C#).
    pub nodes: Vec<BvhNode>,
    /// Node count from the list header (`<= nodes.len()`).
    pub nodes_count: u32,
    pub unknown_10h: u32,
    pub unknown_14h: u32,
    pub unknown_18h: u32,
    pub unknown_1ch: u32,
    pub bounding_box_min: Vec4,
    pub bounding_box_max: Vec4,
    pub bounding_box_center: Vec4,
    pub quantum_inverse: Vec4,
    /// Bounding box dimension / 2^16.
    pub quantum: Vec4,
    pub trees: Vec<BvhTreeInfo>,
}

impl ResRead for Bvh {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let nodes_ptr = c.u64()?;
        let nodes_count = c.u32()?;
        let nodes_capacity = c.u32()?;
        let nodes =
            c.r.read_array::<BvhNode>(nodes_ptr, nodes_capacity as usize)?;
        let unknown_10h = c.u32()?;
        let unknown_14h = c.u32()?;
        let unknown_18h = c.u32()?;
        let unknown_1ch = c.u32()?;
        let bounding_box_min = c.vec4()?;
        let bounding_box_max = c.vec4()?;
        let bounding_box_center = c.vec4()?;
        let quantum_inverse = c.vec4()?;
        let quantum = c.vec4()?;
        let trees_header: ListHeader = c.read()?;
        let trees = trees_header.items(&c.r)?;
        Ok(Self {
            nodes,
            nodes_count,
            unknown_10h,
            unknown_14h,
            unknown_18h,
            unknown_1ch,
            bounding_box_min,
            bounding_box_max,
            bounding_box_center,
            quantum_inverse,
            quantum,
            trees,
        })
    }
}

/// `BoundGeomOctants`: 8 lists of polygon indices.
#[derive(Clone, Debug, Default)]
pub struct BoundGeomOctants {
    /// Item counts per octant.
    pub counts: [u32; 8],
    /// Polygon indices per octant.
    pub items: [Vec<u32>; 8],
}

impl BoundGeomOctants {
    fn read_at(r: &ResourceReader<'_>, octants_ptr: u64, items_ptr: u64) -> Result<Option<Self>> {
        if octants_ptr == 0 {
            return Ok(None);
        }
        let mut c = r.at(octants_ptr);
        let mut counts = [0u32; 8];
        for v in &mut counts {
            *v = c.u32()?;
        }
        let ptrs = r.u64s(items_ptr, 8)?;
        let mut items: [Vec<u32>; 8] = Default::default();
        for (i, item) in items.iter_mut().enumerate() {
            if let Some(&p) = ptrs.get(i) {
                *item = r.u32s(p, counts[i] as usize)?;
            }
        }
        Ok(Some(Self { counts, items }))
    }
}

/// Polygon type (`BoundPolygonType`, low 3 bits of the first polygon byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum BoundPolygonType {
    Triangle = 0,
    Sphere = 1,
    Capsule = 2,
    Box = 3,
    Cylinder = 4,
}

/// Triangle polygon (`BoundPolygonTriangle`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoundPolygonTriangle {
    /// Triangle area.
    pub tri_area: f32,
    /// Raw vertex indices; bit 15 is the vertex flag.
    pub tri_index: [u16; 3],
    /// Edge (neighbour) indices.
    pub edge_index: [u16; 3],
}

impl BoundPolygonTriangle {
    /// Vertex index `i` (0..3) without the flag bit.
    pub fn vert_index(&self, i: usize) -> usize {
        (self.tri_index[i] & 0x7FFF) as usize
    }
    /// Vertex flag `i` (bit 15 of the raw index).
    pub fn vert_flag(&self, i: usize) -> bool {
        self.tri_index[i] & 0x8000 != 0
    }
}

/// Sphere polygon (`BoundPolygonSphere`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct BoundPolygonSphere {
    pub sphere_type: u16,
    pub sphere_index: u16,
    pub sphere_radius: f32,
    pub unused0: u32,
    pub unused1: u32,
}

/// Capsule polygon (`BoundPolygonCapsule`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct BoundPolygonCapsule {
    pub capsule_type: u16,
    pub capsule_index1: u16,
    pub capsule_radius: f32,
    pub capsule_index2: u16,
    pub unused0: u16,
    pub unused1: u32,
}

/// Box polygon (`BoundPolygonBox`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct BoundPolygonBox {
    pub box_type: u32,
    pub box_index: [i16; 4],
    pub unused0: u32,
}

/// Cylinder polygon (`BoundPolygonCylinder`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct BoundPolygonCylinder {
    pub cylinder_type: u16,
    pub cylinder_index1: u16,
    pub cylinder_radius: f32,
    pub cylinder_index2: u16,
    pub unused0: u16,
    pub unused1: u32,
}

/// One 16 byte polygon record of a [`BoundGeometry`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub enum BoundPolygon {
    Triangle(BoundPolygonTriangle),
    Sphere(BoundPolygonSphere),
    Capsule(BoundPolygonCapsule),
    Box(BoundPolygonBox),
    Cylinder(BoundPolygonCylinder),
    /// Unknown polygon type (C# keeps a null entry); the raw record is preserved.
    Unknown([u8; 16]),
}

impl BoundPolygon {
    /// Decode a 16 byte polygon record exactly like the C# `Read(byte[], offset)` methods
    /// (the type is taken from the low 3 bits of byte 0, which are then masked off).
    pub fn parse(raw: &[u8; 16]) -> Self {
        let ty = raw[0] & 7;
        let mut b = *raw;
        b[0] &= 0xF8;
        let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let i16_at = |o: usize| i16::from_le_bytes([b[o], b[o + 1]]);
        let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let f32_at = |o: usize| f32::from_bits(u32_at(o));
        match ty {
            0 => Self::Triangle(BoundPolygonTriangle {
                tri_area: f32_at(0),
                tri_index: [u16_at(4), u16_at(6), u16_at(8)],
                edge_index: [u16_at(10), u16_at(12), u16_at(14)],
            }),
            1 => Self::Sphere(BoundPolygonSphere {
                sphere_type: u16_at(0),
                sphere_index: u16_at(2),
                sphere_radius: f32_at(4),
                unused0: u32_at(8),
                unused1: u32_at(12),
            }),
            2 => Self::Capsule(BoundPolygonCapsule {
                capsule_type: u16_at(0),
                capsule_index1: u16_at(2),
                capsule_radius: f32_at(4),
                capsule_index2: u16_at(8),
                unused0: u16_at(10),
                unused1: u32_at(12),
            }),
            3 => Self::Box(BoundPolygonBox {
                box_type: u32_at(0),
                box_index: [i16_at(4), i16_at(6), i16_at(8), i16_at(10)],
                unused0: u32_at(12),
            }),
            4 => Self::Cylinder(BoundPolygonCylinder {
                cylinder_type: u16_at(0),
                cylinder_index1: u16_at(2),
                cylinder_radius: f32_at(4),
                cylinder_index2: u16_at(8),
                unused0: u16_at(10),
                unused1: u32_at(12),
            }),
            _ => Self::Unknown(*raw),
        }
    }

    /// The polygon type, `None` for [`BoundPolygon::Unknown`].
    pub fn polygon_type(&self) -> Option<BoundPolygonType> {
        Some(match self {
            Self::Triangle(_) => BoundPolygonType::Triangle,
            Self::Sphere(_) => BoundPolygonType::Sphere,
            Self::Capsule(_) => BoundPolygonType::Capsule,
            Self::Box(_) => BoundPolygonType::Box,
            Self::Cylinder(_) => BoundPolygonType::Cylinder,
            Self::Unknown(_) => return None,
        })
    }

    /// Vertex indices referenced by this polygon (`VertexIndices`).
    pub fn vertex_indices(&self) -> Vec<i32> {
        match self {
            Self::Triangle(t) => (0..3).map(|i| t.vert_index(i) as i32).collect(),
            Self::Sphere(s) => vec![s.sphere_index as i32],
            Self::Capsule(p) => vec![p.capsule_index1 as i32, p.capsule_index2 as i32],
            Self::Box(b) => b.box_index.iter().map(|&i| i as i32).collect(),
            Self::Cylinder(p) => vec![p.cylinder_index1 as i32, p.cylinder_index2 as i32],
            Self::Unknown(_) => Vec::new(),
        }
    }
}

/// Fields shared by the 128 byte bounds (capsule, disc, cylinder): 4 unknown words at 0x70.
pub type BoundsExtra = [u32; 4];

/// `BoundGeometry` data (everything after the common [`Bounds`] header, 192 bytes).
#[derive(Clone, Debug, Default)]
#[allow(missing_docs)]
pub struct BoundGeometry {
    pub unknown_70h: u32,
    pub unknown_74h: u32,
    pub vertices_shrunk_pointer: u64,
    pub unknown_80h: u16,
    pub unknown_82h: u16,
    pub vertices_shrunk_count: u32,
    pub polygons_pointer: u64,
    pub quantum: Vec3,
    pub unknown_9ch: f32,
    pub center_geom: Vec3,
    pub unknown_ach: f32,
    pub vertices_pointer: u64,
    pub vertex_colours_pointer: u64,
    pub octants_pointer: u64,
    pub octant_items_pointer: u64,
    pub vertices_count: u32,
    pub polygons_count: u32,
    pub unknown_d8h: u32,
    pub unknown_dch: u32,
    pub unknown_e0h: u32,
    pub unknown_e4h: u32,
    pub unknown_e8h: u32,
    pub unknown_ech: u32,
    pub materials_pointer: u64,
    pub material_colours_pointer: u64,
    pub unknown_100h: u32,
    pub unknown_104h: u32,
    pub unknown_108h: u32,
    pub unknown_10ch: u32,
    pub unknown_110h: u32,
    pub unknown_114h: u32,
    pub polygon_material_indices_pointer: u64,
    pub materials_count: u8,
    pub material_colours_count: u8,
    pub unknown_122h: u16,
    pub unknown_124h: u32,
    pub unknown_128h: u32,
    pub unknown_12ch: u32,
    /// Shrunk vertices (`quantised * quantum`), only present in some YFT bounds.
    pub vertices_shrunk: Vec<Vec3>,
    /// Polygons in file order (index-aligned with `polygon_material_indices`).
    pub polygons: Vec<BoundPolygon>,
    /// Vertices (`quantised * quantum`, without `center_geom`).
    pub vertices: Vec<Vec3>,
    pub vertex_colours: Vec<BoundMaterialColour>,
    pub octants: Option<BoundGeomOctants>,
    pub materials: Vec<BoundMaterial>,
    pub material_colours: Vec<BoundMaterialColour>,
    pub polygon_material_indices: Vec<u8>,
}

impl BoundGeometry {
    fn read_body(c: &mut ResCursor<'_>) -> Result<Self> {
        let mut g = BoundGeometry {
            unknown_70h: c.u32()?,
            unknown_74h: c.u32()?,
            vertices_shrunk_pointer: c.u64()?,
            unknown_80h: c.u16()?,
            unknown_82h: c.u16()?,
            vertices_shrunk_count: c.u32()?,
            polygons_pointer: c.u64()?,
            quantum: c.vec3()?,
            unknown_9ch: c.f32()?,
            center_geom: c.vec3()?,
            unknown_ach: c.f32()?,
            vertices_pointer: c.u64()?,
            vertex_colours_pointer: c.u64()?,
            octants_pointer: c.u64()?,
            octant_items_pointer: c.u64()?,
            vertices_count: c.u32()?,
            polygons_count: c.u32()?,
            unknown_d8h: c.u32()?,
            unknown_dch: c.u32()?,
            unknown_e0h: c.u32()?,
            unknown_e4h: c.u32()?,
            unknown_e8h: c.u32()?,
            unknown_ech: c.u32()?,
            materials_pointer: c.u64()?,
            material_colours_pointer: c.u64()?,
            unknown_100h: c.u32()?,
            unknown_104h: c.u32()?,
            unknown_108h: c.u32()?,
            unknown_10ch: c.u32()?,
            unknown_110h: c.u32()?,
            unknown_114h: c.u32()?,
            polygon_material_indices_pointer: c.u64()?,
            materials_count: c.u8()?,
            material_colours_count: c.u8()?,
            unknown_122h: c.u16()?,
            unknown_124h: c.u32()?,
            unknown_128h: c.u32()?,
            unknown_12ch: c.u32()?,
            ..Default::default()
        };
        let r = c.r;
        let q = g.quantum;
        let dequant = |ptr: u64, count: u32| -> Result<Vec<Vec3>> {
            let raw = r.i16s(ptr, count as usize * 3)?;
            Ok(raw
                .as_chunks::<3>()
                .0
                .iter()
                .map(|v| Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32) * q)
                .collect())
        };
        g.vertices_shrunk = dequant(g.vertices_shrunk_pointer, g.vertices_shrunk_count)?;
        // ReadPolygons
        if g.polygons_count > 0 && g.polygons_pointer != 0 {
            let data = r.slice(g.polygons_pointer, g.polygons_count as usize * 16)?;
            g.polygons = data
                .as_chunks::<16>()
                .0
                .iter()
                .map(|ch| {
                    let mut raw = [0u8; 16];
                    raw.copy_from_slice(ch);
                    BoundPolygon::parse(&raw)
                })
                .collect();
        }
        g.vertices = dequant(g.vertices_pointer, g.vertices_count)?;
        g.vertex_colours = r.read_array(g.vertex_colours_pointer, g.vertices_count as usize)?;
        g.octants = BoundGeomOctants::read_at(&r, g.octants_pointer, g.octant_items_pointer)?;
        // C# pads the read to 4 materials and then trims back to MaterialsCount.
        g.materials = r.read_array(g.materials_pointer, g.materials_count as usize)?;
        g.material_colours = r.read_array(
            g.material_colours_pointer,
            g.material_colours_count as usize,
        )?;
        g.polygon_material_indices = r.bytes(
            g.polygon_material_indices_pointer,
            g.polygons_count as usize,
        )?;
        Ok(g)
    }

    /// `GetVertexPos` without the composite transform: `vertices[i] + center_geom`.
    pub fn vertex_pos(&self, index: i32) -> Vec3 {
        let v = usize::try_from(index)
            .ok()
            .and_then(|i| self.vertices.get(i).copied())
            .unwrap_or(Vec3::ZERO);
        v + self.center_geom
    }

    /// Index into [`Self::materials`] for a polygon (`GetMaterialIndex`).
    pub fn material_index(&self, poly_index: usize) -> usize {
        self.polygon_material_indices
            .get(poly_index)
            .copied()
            .unwrap_or(0) as usize
    }

    /// Material of a polygon (`GetMaterial`); default if missing.
    pub fn material(&self, poly_index: usize) -> BoundMaterial {
        self.materials
            .get(self.material_index(poly_index))
            .copied()
            .unwrap_or_default()
    }
}

/// `BoundBVH` data: geometry plus a BVH.
#[derive(Clone, Debug, Default)]
#[allow(missing_docs)]
pub struct BoundBvh {
    pub geometry: BoundGeometry,
    pub bvh_pointer: u64,
    pub unknown_138h: u32,
    pub unknown_13ch: u32,
    pub unknown_140h: u16,
    pub unknown_142h: u16,
    pub unknown_144h: u32,
    pub unknown_148h: u32,
    pub unknown_14ch: u32,
    pub bvh: Option<Bvh>,
}

/// `BoundComposite` data (everything after the common header, 64 bytes).
#[derive(Clone, Debug, Default)]
#[allow(missing_docs)]
pub struct BoundComposite {
    pub children_pointer: u64,
    pub children_transformation1_pointer: u64,
    pub children_transformation2_pointer: u64,
    pub children_bounding_boxes_pointer: u64,
    pub children_flags1_pointer: u64,
    pub children_flags2_pointer: u64,
    pub children_count1: u16,
    pub children_count2: u16,
    pub unknown_a4h: u32,
    pub bvh_pointer: u64,
    /// Child bounds in pointer array order (`None` for null pointers or unknown types).
    /// Each child has its `transform`, `transform_inv` and composite flags filled in.
    pub children: Vec<Option<Bounds>>,
    pub children_transformation1: Vec<Matrix4F>,
    pub children_transformation2: Vec<Matrix4F>,
    pub children_bounding_boxes: Vec<Aabb>,
    pub children_flags1: Vec<BoundCompositeChildrenFlags>,
    pub children_flags2: Vec<BoundCompositeChildrenFlags>,
    pub bvh: Option<Bvh>,
}

/// Type specific part of a [`Bounds`].
#[derive(Clone, Debug)]
pub enum BoundsData {
    /// `BoundSphere` (no extra data).
    Sphere,
    /// `BoundCapsule` (4 unknown words).
    Capsule(BoundsExtra),
    /// `BoundBox` (no extra data).
    Box,
    /// `BoundDisc` (4 unknown words).
    Disc(BoundsExtra),
    /// `BoundCylinder` (4 unknown words).
    Cylinder(BoundsExtra),
    /// `BoundCloth` (no extra data read, as in C#).
    Cloth,
    /// `BoundGeometry`.
    Geometry(Box<BoundGeometry>),
    /// `BoundBVH`.
    Bvh(Box<BoundBvh>),
    /// `BoundComposite`.
    Composite(Box<BoundComposite>),
}

/// A collision bound (`Bounds` base class plus its type specific data).
#[derive(Clone, Debug)]
#[allow(missing_docs)]
pub struct Bounds {
    pub base: ResourceFileBase,
    pub bounds_type: BoundsType,
    pub unknown_11h: u8,
    pub unknown_12h: u16,
    pub sphere_radius: f32,
    pub unknown_18h: u32,
    pub unknown_1ch: u32,
    pub box_max: Vec3,
    pub margin: f32,
    pub box_min: Vec3,
    pub unknown_3ch: u32,
    pub box_center: Vec3,
    pub material_index: u8,
    pub procedural_id: u8,
    /// 5 bits room id, 3 bits ped density.
    pub room_id_and_ped_density: u8,
    pub unk_flags: u8,
    pub sphere_center: Vec3,
    pub poly_flags: u8,
    pub material_color_index: u8,
    pub unknown_5eh: u16,
    /// Inertia (`Unknown_60h`).
    pub unknown_60h: Vec3,
    pub volume: f32,
    /// Transform within the parent composite (identity otherwise).
    pub transform: Mat4,
    /// Inverse of [`Self::transform`].
    pub transform_inv: Mat4,
    /// Flags from the parent composite (`CompositeFlags1`).
    pub composite_flags1: BoundCompositeChildrenFlags,
    /// Flags from the parent composite (`CompositeFlags2`).
    pub composite_flags2: BoundCompositeChildrenFlags,
    /// Type specific data.
    pub data: BoundsData,
}

impl ResRead for Bounds {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let ty_byte = c.r.slice(c.addr + 16, 1)?[0];
        let ty = BoundsType::from_u8(ty_byte)
            .ok_or_else(|| Error::invalid(format!("unknown bounds type {ty_byte}")))?;
        Self::read_typed(c, ty)
    }
}

impl Bounds {
    fn read_typed(c: &mut ResCursor<'_>, ty: BoundsType) -> Result<Self> {
        let base: ResourceFileBase = c.read()?;
        c.skip(1); // type byte, already known
        let mut b = Bounds {
            base,
            bounds_type: ty,
            unknown_11h: c.u8()?,
            unknown_12h: c.u16()?,
            sphere_radius: c.f32()?,
            unknown_18h: c.u32()?,
            unknown_1ch: c.u32()?,
            box_max: c.vec3()?,
            margin: c.f32()?,
            box_min: c.vec3()?,
            unknown_3ch: c.u32()?,
            box_center: c.vec3()?,
            material_index: c.u8()?,
            procedural_id: c.u8()?,
            room_id_and_ped_density: c.u8()?,
            unk_flags: c.u8()?,
            sphere_center: c.vec3()?,
            poly_flags: c.u8()?,
            material_color_index: c.u8()?,
            unknown_5eh: c.u16()?,
            unknown_60h: c.vec3()?,
            volume: c.f32()?,
            transform: Mat4::IDENTITY,
            transform_inv: Mat4::IDENTITY,
            composite_flags1: Default::default(),
            composite_flags2: Default::default(),
            data: BoundsData::Sphere,
        };
        let extra = |c: &mut ResCursor<'_>| -> Result<BoundsExtra> {
            Ok([c.u32()?, c.u32()?, c.u32()?, c.u32()?])
        };
        b.data = match ty {
            BoundsType::Sphere => BoundsData::Sphere,
            BoundsType::Box => BoundsData::Box,
            BoundsType::Cloth => BoundsData::Cloth,
            BoundsType::Capsule => BoundsData::Capsule(extra(c)?),
            BoundsType::Disc => BoundsData::Disc(extra(c)?),
            BoundsType::Cylinder => BoundsData::Cylinder(extra(c)?),
            BoundsType::Geometry => BoundsData::Geometry(Box::new(BoundGeometry::read_body(c)?)),
            BoundsType::GeometryBvh => {
                let geometry = BoundGeometry::read_body(c)?;
                let bvh_pointer = c.u64()?;
                let mut v = BoundBvh {
                    geometry,
                    bvh_pointer,
                    unknown_138h: c.u32()?,
                    unknown_13ch: c.u32()?,
                    unknown_140h: c.u16()?,
                    unknown_142h: c.u16()?,
                    unknown_144h: c.u32()?,
                    unknown_148h: c.u32()?,
                    unknown_14ch: c.u32()?,
                    bvh: None,
                };
                // Some YDR bounds have a junk pointer here.
                if v.bvh_pointer > 65535 {
                    v.bvh = c.r.read_at(v.bvh_pointer)?;
                }
                BoundsData::Bvh(Box::new(v))
            }
            BoundsType::Composite => BoundsData::Composite(Box::new(read_composite(c)?)),
        };
        Ok(b)
    }

    /// Read a child bound at `addr`; `None` for null pointers and unknown bound types.
    pub fn read_opt(r: &ResourceReader<'_>, addr: u64) -> Result<Option<Self>> {
        if addr == 0 {
            return Ok(None);
        }
        let ty_byte = r.slice(addr + 16, 1)?[0];
        match BoundsType::from_u8(ty_byte) {
            None => Ok(None),
            Some(ty) => Self::read_typed(&mut r.at(addr), ty).map(Some),
        }
    }

    /// Load the root bounds of a YBN resource (`YbnFile.Load`).
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let r = ResourceReader::new(res);
        r.root().read()
    }

    /// Room id (low 5 bits of `room_id_and_ped_density`).
    pub fn room_id(&self) -> u8 {
        self.room_id_and_ped_density & 0x1F
    }
    /// Ped density (high 3 bits of `room_id_and_ped_density`).
    pub fn ped_density(&self) -> u8 {
        self.room_id_and_ped_density >> 5
    }

    /// Geometry data if this is a geometry or BVH geometry bound.
    pub fn geometry(&self) -> Option<&BoundGeometry> {
        match &self.data {
            BoundsData::Geometry(g) => Some(g),
            BoundsData::Bvh(b) => Some(&b.geometry),
            _ => None,
        }
    }

    /// Composite data if this is a composite bound.
    pub fn composite(&self) -> Option<&BoundComposite> {
        match &self.data {
            BoundsData::Composite(c) => Some(c),
            _ => None,
        }
    }

    /// Axis aligned bounding box in the space of this bound's parent (the composite
    /// transform is applied, children are transformed recursively).
    pub fn aabb(&self) -> Option<(Vec3, Vec3)> {
        let local = self.local_aabb()?;
        Some(transform_aabb(&self.transform, local))
    }

    fn local_aabb(&self) -> Option<(Vec3, Vec3)> {
        if let BoundsData::Composite(comp) = &self.data {
            let mut acc: Option<(Vec3, Vec3)> = None;
            for ch in comp.children.iter().flatten() {
                if let Some((lo, hi)) = ch.aabb() {
                    acc = Some(match acc {
                        None => (lo, hi),
                        Some((a, b)) => (a.min(lo), b.max(hi)),
                    });
                }
            }
            if acc.is_some() {
                return acc;
            }
        }
        if self.box_min.cmple(self.box_max).all() {
            Some((self.box_min, self.box_max))
        } else {
            None
        }
    }

    /// Triangulated collision surface (for display): polygons of geometry bounds and
    /// approximated primitives, transformed through composite children.
    pub fn to_triangles(&self) -> Vec<[Vec3; 3]> {
        let mut out = Vec::new();
        self.collect_triangles(Mat4::IDENTITY, &mut out);
        out
    }

    fn collect_triangles(&self, m: Mat4, out: &mut Vec<[Vec3; 3]>) {
        let start = out.len();
        match &self.data {
            BoundsData::Sphere => sphere_tris(self.sphere_center, self.sphere_radius, out),
            BoundsData::Box => box_tris(self.box_min, self.box_max, out),
            BoundsData::Capsule(_) => {
                let ext = Vec3::new(0.0, self.sphere_radius - self.margin, 0.0);
                prism_tris(
                    self.sphere_center - ext,
                    self.sphere_center + ext,
                    self.margin,
                    true,
                    out,
                );
            }
            BoundsData::Cylinder(_) => {
                let e = (self.box_max - self.box_min).abs();
                let half = Vec3::new(0.0, e.y * 0.5, 0.0);
                prism_tris(
                    self.sphere_center - half,
                    self.sphere_center + half,
                    e.x * 0.5,
                    false,
                    out,
                );
            }
            BoundsData::Disc(_) => {
                let half = Vec3::new(0.0, self.margin, 0.0);
                prism_tris(
                    self.sphere_center - half,
                    self.sphere_center + half,
                    self.sphere_radius,
                    false,
                    out,
                );
            }
            BoundsData::Cloth => {}
            BoundsData::Geometry(g) => geometry_tris(g, out),
            BoundsData::Bvh(b) => geometry_tris(&b.geometry, out),
            BoundsData::Composite(comp) => {
                for ch in comp.children.iter().flatten() {
                    ch.collect_triangles(m * ch.transform, out);
                }
            }
        }
        if !matches!(self.data, BoundsData::Composite(_)) {
            for t in &mut out[start..] {
                for p in t.iter_mut() {
                    *p = m.transform_point3(*p);
                }
            }
        }
    }
}

fn read_composite(c: &mut ResCursor<'_>) -> Result<BoundComposite> {
    let mut comp = BoundComposite {
        children_pointer: c.u64()?,
        children_transformation1_pointer: c.u64()?,
        children_transformation2_pointer: c.u64()?,
        children_bounding_boxes_pointer: c.u64()?,
        children_flags1_pointer: c.u64()?,
        children_flags2_pointer: c.u64()?,
        children_count1: c.u16()?,
        children_count2: c.u16()?,
        unknown_a4h: c.u32()?,
        bvh_pointer: c.u64()?,
        ..Default::default()
    };
    let r = c.r;
    let n = comp.children_count1 as usize;
    let ptrs = r.u64s(comp.children_pointer, n)?;
    for p in ptrs {
        comp.children.push(Bounds::read_opt(&r, p)?);
    }
    comp.children_transformation1 = r.read_array(comp.children_transformation1_pointer, n)?;
    comp.children_transformation2 = r.read_array(comp.children_transformation2_pointer, n)?;
    comp.children_bounding_boxes = r.read_array(comp.children_bounding_boxes_pointer, n)?;
    comp.children_flags1 = r.read_array(comp.children_flags1_pointer, n)?;
    comp.children_flags2 = r.read_array(comp.children_flags2_pointer, n)?;
    comp.bvh = r.read_at(comp.bvh_pointer)?;
    let transforms = if comp.children_transformation1.is_empty() {
        &comp.children_transformation2
    } else {
        &comp.children_transformation1
    };
    for (i, ch) in comp.children.iter_mut().enumerate() {
        if let Some(ch) = ch {
            let xf = transforms
                .get(i)
                .map(Matrix4F::to_mat4)
                .unwrap_or(Mat4::IDENTITY);
            ch.transform = xf;
            ch.transform_inv = xf.inverse();
            ch.composite_flags1 = comp.children_flags1.get(i).copied().unwrap_or_default();
            ch.composite_flags2 = comp.children_flags2.get(i).copied().unwrap_or_default();
        }
    }
    Ok(comp)
}

/// `BoundsDictionary` (YBD): name hashes and bounds.
#[derive(Clone, Debug, Default)]
pub struct BoundsDictionary {
    /// Dictionary header.
    pub header: PgDictionaryHeader,
    /// Name hashes.
    pub hashes: Vec<u32>,
    /// Bounds (parallel to `hashes`).
    pub bounds: Vec<Option<Bounds>>,
}

impl ResRead for BoundsDictionary {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let header: PgDictionaryHeader = c.read()?;
        let r = c.r;
        let hashes = header.hashes.u32s(&r)?;
        let ptrs = r.u64s(header.items.ptr, header.items.len())?;
        let mut bounds = Vec::with_capacity(ptrs.len());
        for p in ptrs {
            bounds.push(Bounds::read_opt(&r, p)?);
        }
        Ok(Self {
            header,
            hashes,
            bounds,
        })
    }
}

impl BoundsDictionary {
    /// Load a bounds dictionary from a resource.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        ResourceReader::new(res).root().read()
    }
}

fn transform_aabb(m: &Mat4, (lo, hi): (Vec3, Vec3)) -> (Vec3, Vec3) {
    let mut mn = Vec3::splat(f32::MAX);
    let mut mx = Vec3::splat(f32::MIN);
    for i in 0..8 {
        let p = Vec3::new(
            if i & 1 == 0 { lo.x } else { hi.x },
            if i & 2 == 0 { lo.y } else { hi.y },
            if i & 4 == 0 { lo.z } else { hi.z },
        );
        let t = m.transform_point3(p);
        mn = mn.min(t);
        mx = mx.max(t);
    }
    (mn, mx)
}

fn geometry_tris(g: &BoundGeometry, out: &mut Vec<[Vec3; 3]>) {
    let has = |i: i32| usize::try_from(i).is_ok_and(|i| i < g.vertices.len());
    for poly in &g.polygons {
        match poly {
            BoundPolygon::Triangle(t) => {
                let idx = [
                    t.vert_index(0) as i32,
                    t.vert_index(1) as i32,
                    t.vert_index(2) as i32,
                ];
                if idx.iter().all(|&i| has(i)) {
                    out.push([
                        g.vertex_pos(idx[0]),
                        g.vertex_pos(idx[1]),
                        g.vertex_pos(idx[2]),
                    ]);
                }
            }
            BoundPolygon::Sphere(s) => {
                if has(s.sphere_index as i32) {
                    sphere_tris(g.vertex_pos(s.sphere_index as i32), s.sphere_radius, out);
                }
            }
            BoundPolygon::Capsule(p) => {
                if has(p.capsule_index1 as i32) && has(p.capsule_index2 as i32) {
                    let (a, b) = (
                        g.vertex_pos(p.capsule_index1 as i32),
                        g.vertex_pos(p.capsule_index2 as i32),
                    );
                    prism_tris(a, b, p.capsule_radius, true, out);
                }
            }
            BoundPolygon::Cylinder(p) => {
                if has(p.cylinder_index1 as i32) && has(p.cylinder_index2 as i32) {
                    let (a, b) = (
                        g.vertex_pos(p.cylinder_index1 as i32),
                        g.vertex_pos(p.cylinder_index2 as i32),
                    );
                    prism_tris(a, b, p.cylinder_radius, false, out);
                }
            }
            BoundPolygon::Box(b) => {
                if b.box_index.iter().all(|&i| has(i as i32)) {
                    let v: Vec<Vec3> = b
                        .box_index
                        .iter()
                        .map(|&i| g.vertex_pos(i as i32))
                        .collect();
                    // Same extents as C# BoundPolygonBox.BoxMin/BoxMax.
                    box_tris(
                        v[0].min(v[1]).min(v[2]).min(v[3]),
                        v[0].max(v[1]).max(v[2]).max(v[3]),
                        out,
                    );
                }
            }
            BoundPolygon::Unknown(_) => {}
        }
    }
}

fn box_tris(lo: Vec3, hi: Vec3, out: &mut Vec<[Vec3; 3]>) {
    let c = |i: usize| {
        Vec3::new(
            if i & 1 == 0 { lo.x } else { hi.x },
            if i & 2 == 0 { lo.y } else { hi.y },
            if i & 4 == 0 { lo.z } else { hi.z },
        )
    };
    const QUADS: [[usize; 4]; 6] = [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];
    for q in QUADS {
        out.push([c(q[0]), c(q[1]), c(q[2])]);
        out.push([c(q[0]), c(q[2]), c(q[3])]);
    }
}

/// Octahedron approximation of a sphere (8 triangles).
fn sphere_tris(center: Vec3, r: f32, out: &mut Vec<[Vec3; 3]>) {
    let p = [
        center + Vec3::X * r,
        center - Vec3::X * r,
        center + Vec3::Y * r,
        center - Vec3::Y * r,
        center + Vec3::Z * r,
        center - Vec3::Z * r,
    ];
    for &x in &[0usize, 1] {
        for &y in &[2usize, 3] {
            for &z in &[4usize, 5] {
                out.push([p[x], p[y], p[z]]);
            }
        }
    }
}

/// 8-sided prism from `a` to `b` (extended by `r` at both ends when `capsule`), with caps.
fn prism_tris(a: Vec3, b: Vec3, r: f32, capsule: bool, out: &mut Vec<[Vec3; 3]>) {
    const SIDES: usize = 8;
    let axis = b - a;
    let dir = if axis.length_squared() > 1e-12 {
        axis.normalize()
    } else {
        Vec3::Y
    };
    let (a, b) = if capsule {
        (a - dir * r, b + dir * r)
    } else {
        (a, b)
    };
    let helper = if dir.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    let u = dir.cross(helper).normalize();
    let v = dir.cross(u);
    let ring = |i: usize| {
        let t = i as f32 / SIDES as f32 * std::f32::consts::TAU;
        (u * t.cos() + v * t.sin()) * r
    };
    for i in 0..SIDES {
        let (p0, p1) = (ring(i), ring((i + 1) % SIDES));
        out.push([a + p0, a + p1, b + p1]);
        out.push([a + p0, b + p1, b + p0]);
        out.push([a, a + p1, a + p0]);
        out.push([b, b + p0, b + p1]);
    }
}

/// `BoundsMaterialData`: one row of `materials.dat`.
#[derive(Clone, Debug, Default)]
#[allow(missing_docs)]
pub struct BoundsMaterialData {
    pub name: String,
    pub filter: String,
    pub fx_group: String,
    pub vfx_disturbance_type: String,
    pub rumble_profile: String,
    pub react_weapon_type: String,
    pub friction: String,
    pub elasticity: String,
    pub density: String,
    pub tyre_grip: String,
    pub wet_grip: String,
    pub tyre_drag: String,
    pub top_speed_mult: String,
    pub softness: String,
    pub noisiness: String,
    pub penetration_resistance: String,
    pub see_thru: String,
    pub shoot_thru: String,
    pub shoot_thru_fx: String,
    pub no_decal: String,
    pub porous: String,
    pub heats_tyre: String,
    pub material: String,
    /// RGBA colour from `materialfx.dat` (default grey `0xCCCCCC`).
    pub colour: [u8; 4],
}

/// Table of collision material types, parsed from `common.rpf/data/materials/materials.dat`
/// (port of `BoundsMaterialTypes`; the names are not hardcoded in CodeWalker either).
#[derive(Clone, Debug, Default)]
pub struct BoundsMaterialTypes {
    /// Rows of the table; the material type index is the position.
    pub materials: Vec<BoundsMaterialData>,
}

impl BoundsMaterialTypes {
    /// Parse `materials.dat` text; `materialfx_dat` (optional) supplies colours per FX group.
    pub fn from_dat(materials_dat: &str, materialfx_dat: Option<&str>) -> Self {
        let colours = materialfx_dat.map(parse_materialfx).unwrap_or_default();
        let mut materials = Vec::new();
        for line in materials_dat.split('\n').skip(1) {
            if line.len() < 20 || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line
                .split(['\t', ' '])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if parts.len() < 10 {
                continue;
            }
            let g = |i: usize| parts.get(i).map(|s| s.to_string()).unwrap_or_default();
            let mut d = BoundsMaterialData {
                name: g(0),
                filter: g(1),
                fx_group: g(2),
                vfx_disturbance_type: g(3),
                rumble_profile: g(4),
                react_weapon_type: g(5),
                friction: g(6),
                elasticity: g(7),
                density: g(8),
                tyre_grip: g(9),
                wet_grip: g(10),
                tyre_drag: g(11),
                top_speed_mult: g(12),
                softness: g(13),
                noisiness: g(14),
                penetration_resistance: g(15),
                see_thru: g(16),
                shoot_thru: g(17),
                shoot_thru_fx: g(18),
                no_decal: g(19),
                porous: g(20),
                heats_tyre: g(21),
                material: g(22),
                colour: [0xCC, 0xCC, 0xCC, 0xFF],
            };
            if let Some(c) = colours.iter().find(|(k, _)| *k == d.fx_group) {
                d.colour = c.1;
            }
            materials.push(d);
        }
        Self { materials }
    }

    /// Material data for a type index.
    pub fn get(&self, index: u8) -> Option<&BoundsMaterialData> {
        self.materials.get(index as usize)
    }

    /// Material name for a type index (empty if unknown, like C#).
    pub fn name(&self, index: u8) -> &str {
        self.get(index).map(|m| m.name.as_str()).unwrap_or("")
    }

    /// RGBA colour for a type index (grey if unknown).
    pub fn colour(&self, index: u8) -> [u8; 4] {
        self.get(index)
            .map(|m| m.colour)
            .unwrap_or([0xCC, 0xCC, 0xCC, 0xFF])
    }
}

fn parse_materialfx(txt: &str) -> Vec<(String, [u8; 4])> {
    let mut out = Vec::new();
    for line in txt.split('\n').skip(1) {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') || line.starts_with("MTLFX_TABLE_START") {
            continue;
        }
        if line.starts_with("MTLFX_TABLE_END") {
            break;
        }
        let parts: Vec<&str> = line.split(['\t', ' ']).filter(|s| !s.is_empty()).collect();
        if parts.len() < 5 {
            continue;
        }
        let p = |i: usize| parts[i].trim().parse::<u8>().unwrap_or(0);
        out.push((parts[0].to_string(), [p(1), p(2), p(3), 0xFF]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::test_resource;
    use cw_core::DataWriter;

    const SYS: u64 = 0x5000_0000;

    fn write_base(w: &mut DataWriter, ty: u8, bmin: Vec3, bmax: Vec3) {
        let start = w.len();
        w.u32(0x1234); // vft
        w.u32(1);
        w.u64(0);
        w.u8(ty);
        w.u8(0);
        w.u16(0);
        w.f32(2.0); // sphere radius
        w.u32(0);
        w.u32(0);
        w.vec3(bmax);
        w.f32(0.04); // margin
        w.vec3(bmin);
        w.u32(1);
        w.vec3((bmin + bmax) * 0.5);
        w.u8(7); // material index
        w.u8(3); // procedural id
        w.u8(0x25); // room 5, density 1
        w.u8(0);
        w.vec3(Vec3::ZERO); // sphere center
        w.u8(0);
        w.u8(0);
        w.u16(0);
        w.vec3(Vec3::ONE); // inertia
        w.f32(9.0); // volume
        assert_eq!(w.len() - start, 112);
    }

    fn matrix(w: &mut DataWriter, translation: Vec3) {
        for c in [Vec3::X, Vec3::Y, Vec3::Z, translation] {
            w.vec3(c);
            w.u32(0);
        }
    }

    #[test]
    fn composite_box_and_geometry() {
        let mut w = DataWriter::new();
        // 0x000 composite
        write_base(&mut w, 10, Vec3::ZERO, Vec3::splat(11.0));
        w.u64(SYS + 0xB0); // children
        w.u64(SYS + 0xC0); // transforms 1
        w.u64(0); // transforms 2
        w.u64(0); // bounding boxes
        w.u64(SYS + 0x140); // flags 1
        w.u64(0);
        w.u16(2);
        w.u16(2);
        w.u32(0);
        w.u64(0); // bvh
        assert_eq!(w.len(), 0xB0);
        // 0x0B0 children pointers
        w.u64(SYS + 0x150);
        w.u64(SYS + 0x1C0);
        // 0x0C0 transforms
        matrix(&mut w, Vec3::ZERO);
        matrix(&mut w, Vec3::new(10.0, 0.0, 0.0));
        assert_eq!(w.len(), 0x140);
        // 0x140 flags
        w.u32(composite_flags::MAP_WEAPON);
        w.u32(composite_flags::PED);
        w.u32(2);
        w.u32(4);
        assert_eq!(w.len(), 0x150);
        // 0x150 box
        write_base(
            &mut w,
            3,
            Vec3::new(-1.0, -1.0, -1.0),
            Vec3::new(1.0, 1.0, 1.0),
        );
        assert_eq!(w.len(), 0x1C0);
        // 0x1C0 geometry (304 bytes)
        write_base(&mut w, 4, Vec3::ZERO, Vec3::ONE);
        w.u32(0);
        w.u32(0);
        w.u64(0); // shrunk
        w.u16(0);
        w.u16(0);
        w.u32(0);
        w.u64(SYS + 0x310); // polygons
        w.vec3(Vec3::splat(0.5)); // quantum
        w.f32(0.0);
        w.vec3(Vec3::new(0.0, 0.0, 1.0)); // center geom
        w.f32(0.0);
        w.u64(SYS + 0x2F0); // vertices
        w.u64(0); // colours
        w.u64(0); // octants
        w.u64(0);
        w.u32(4); // vertex count
        w.u32(2); // polygon count
        for _ in 0..6 {
            w.u32(0);
        }
        w.u64(SYS + 0x330); // materials
        w.u64(0);
        for _ in 0..6 {
            w.u32(0);
        }
        w.u64(SYS + 0x340); // polygon material indices
        w.u8(1); // materials count
        w.u8(0);
        w.u16(0);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        assert_eq!(w.len(), 0x1C0 + 304);
        // 0x2F0 vertices
        for v in [[0i16, 0, 0], [2, 0, 0], [0, 2, 0], [2, 2, 0]] {
            for x in v {
                w.i16(x);
            }
        }
        w.align(16);
        assert_eq!(w.len(), 0x310);
        // 0x310 polygons
        w.f32(0.5);
        for v in [0u16, 1, 2, 0, 0, 0] {
            w.u16(v);
        }
        w.f32(0.5);
        for v in [1u16 | 0x8000, 3, 2, 0, 0, 0] {
            w.u16(v);
        }
        // 0x330 material, 0x340 indices
        w.u32(0x0000_0203);
        w.u32(0);
        w.align(16);
        w.u8(0);
        w.u8(0);
        w.align(16);

        let res = test_resource(w.into_inner(), vec![], 43);
        let b = Bounds::from_resource(&res).unwrap();
        assert_eq!(b.bounds_type, BoundsType::Composite);
        let comp = b.composite().unwrap();
        assert_eq!(comp.children.len(), 2);
        let bx = comp.children[0].as_ref().unwrap();
        assert_eq!(bx.bounds_type, BoundsType::Box);
        assert_eq!(bx.material_index, 7);
        assert_eq!(bx.room_id(), 5);
        assert_eq!(bx.ped_density(), 1);
        assert_eq!(bx.composite_flags1.flags1, composite_flags::MAP_WEAPON);
        assert_eq!(bx.composite_flags1.flags2, composite_flags::PED);
        let geo = comp.children[1].as_ref().unwrap();
        assert_eq!(geo.composite_flags1.flags1, 2);
        let g = geo.geometry().unwrap();
        assert_eq!(
            g.vertices,
            vec![
                Vec3::ZERO,
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0)
            ]
        );
        assert_eq!(g.vertex_pos(3), Vec3::new(1.0, 1.0, 1.0));
        assert_eq!(g.polygons.len(), 2);
        match g.polygons[1] {
            BoundPolygon::Triangle(t) => {
                assert!(t.vert_flag(0));
                assert_eq!(t.vert_index(0), 1);
                assert_eq!(t.vert_index(1), 3);
            }
            _ => panic!("expected triangle"),
        }
        assert_eq!(g.materials.len(), 1);
        assert_eq!(g.materials[0].material_type(), 3);
        assert_eq!(g.materials[0].procedural_id(), 2);
        assert_eq!(g.polygon_material_indices, vec![0, 0]);

        let tris = b.to_triangles();
        assert_eq!(tris.len(), 12 + 2);
        // first geometry triangle: v0 + center + child translation
        assert_eq!(tris[12][0], Vec3::new(10.0, 0.0, 1.0));
        let (lo, hi) = b.aabb().unwrap();
        assert_eq!(lo, Vec3::new(-1.0, -1.0, -1.0));
        assert_eq!(hi, Vec3::new(11.0, 1.0, 1.0));
    }

    #[test]
    fn polygon_decoding() {
        // sphere polygon: type 1 in low bits
        let mut raw = [0u8; 16];
        raw[0] = 1 | 0x08;
        raw[2..4].copy_from_slice(&5u16.to_le_bytes());
        raw[4..8].copy_from_slice(&1.5f32.to_le_bytes());
        match BoundPolygon::parse(&raw) {
            BoundPolygon::Sphere(s) => {
                assert_eq!(s.sphere_type, 0x08);
                assert_eq!(s.sphere_index, 5);
                assert_eq!(s.sphere_radius, 1.5);
            }
            p => panic!("{p:?}"),
        }
        let mut raw = [0u8; 16];
        raw[0] = 3;
        raw[4..12].copy_from_slice(&[1, 0, 2, 0, 0xFF, 0xFF, 4, 0]);
        match BoundPolygon::parse(&raw) {
            BoundPolygon::Box(b) => assert_eq!(b.box_index, [1, 2, -1, 4]),
            p => panic!("{p:?}"),
        }
        let mut raw = [0u8; 16];
        raw[0] = 7;
        assert_eq!(BoundPolygon::parse(&raw).polygon_type(), None);
    }

    #[test]
    fn material_names() {
        let dat = "# header\nDEFAULT DEFAULT CONCRETE NONE NONE NONE 0.5 0.1 1.0 1.0 1.0 1.0 1.0 0.0 0.0 0.0 0 0 0 0 0 0 NONE\n";
        let fx = "MTLFX_TABLE_START\nCONCRETE 10 20 30 0\nMTLFX_TABLE_END\n";
        let t = BoundsMaterialTypes::from_dat(dat, Some(fx));
        assert_eq!(t.name(0), "DEFAULT");
        assert_eq!(t.colour(0), [10, 20, 30, 255]);
        assert_eq!(t.name(9), "");
    }
}
