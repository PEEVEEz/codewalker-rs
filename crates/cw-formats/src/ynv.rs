//! YNV navigation meshes (port of `YnvFile.cs` and `Resources/Nav.cs`).
//!
//! A YNV is an RSC7 resource (version 2) holding a `NavMesh`: quantised
//! vertices (relative to the sector tree AABB), indices, edges, polygons, a
//! sector tree with navigation points, and portals.

use cw_core::error::ResultExt;
use cw_core::glam::{Mat4, Vec3, Vec4};
use cw_core::{Error, RawResource, Result};
use cw_resource::{ResCursor, ResRead, ResourceFileBase, ResourceReader};

/// Maximum sector tree depth accepted while reading (guards against cycles).
const MAX_SECTOR_DEPTH: usize = 64;

/// `NavMeshFlags` content flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavMeshFlags(pub u32);

impl NavMeshFlags {
    pub const NONE: u32 = 0;
    pub const POLYGONS: u32 = 1;
    pub const PORTALS: u32 = 2;
    pub const VEHICLE: u32 = 4;
    pub const UNKNOWN8: u32 = 8;
    pub const UNKNOWN16: u32 = 16;
    /// Test a flag bit.
    pub fn has(self, flag: u32) -> bool {
        self.0 & flag != 0
    }
}

/// Fixed array of up to 32 adjacent area ids (C# `NavMeshUintArray`, 132 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavMeshUintArray {
    /// Number of valid values.
    pub count: u32,
    /// All 32 raw values.
    pub raw: [u32; 32],
}

impl ResRead for NavMeshUintArray {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let count = c.u32()?;
        let mut raw = [0u32; 32];
        for v in &mut raw {
            *v = c.u32()?;
        }
        Ok(Self { count, raw })
    }
}

impl NavMeshUintArray {
    /// Value at index `i` (C# `Get`; indices beyond 31 return `v00`).
    pub fn get(&self, i: u32) -> u32 {
        if i < 32 {
            self.raw[i as usize]
        } else {
            self.raw[0]
        }
    }
    /// The first `count` values.
    pub fn values(&self) -> Vec<u32> {
        self.raw
            .iter()
            .take(self.count.min(32) as usize)
            .copied()
            .collect()
    }
}

/// Quantised vertex (C# `NavMeshVertex`, 6 bytes): `u16 / 65535` of the AABB size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavMeshVertex {
    pub x: u16,
    pub y: u16,
    pub z: u16,
}

impl ResRead for NavMeshVertex {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            x: c.u16()?,
            y: c.u16()?,
            z: c.u16()?,
        })
    }
}

impl NavMeshVertex {
    /// Normalised position in `[0, 1]^3`.
    pub fn to_vec3(&self) -> Vec3 {
        const M: f32 = u16::MAX as f32;
        Vec3::new(self.x as f32 / M, self.y as f32 / M, self.z as f32 / M)
    }
    /// Quantise a normalised position.
    pub fn from_vec3(v: Vec3) -> Self {
        const M: f32 = u16::MAX as f32;
        Self {
            x: (v.x * M).round() as u16,
            y: (v.y * M).round() as u16,
            z: (v.z * M).round() as u16,
        }
    }
}

/// Quantised cell AABB (C# `NavMeshAABB`, 12 bytes); units of 1/4 world unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavMeshAabb {
    pub min_x: i16,
    pub max_x: i16,
    pub min_y: i16,
    pub max_y: i16,
    pub min_z: i16,
    pub max_z: i16,
}

impl ResRead for NavMeshAabb {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            min_x: c.i16()?,
            max_x: c.i16()?,
            min_y: c.i16()?,
            max_y: c.i16()?,
            min_z: c.i16()?,
            max_z: c.i16()?,
        })
    }
}

impl NavMeshAabb {
    /// Minimum corner in world units.
    pub fn min(&self) -> Vec3 {
        Vec3::new(
            self.min_x as f32 / 4.0,
            self.min_y as f32 / 4.0,
            self.min_z as f32 / 4.0,
        )
    }
    /// Maximum corner in world units.
    pub fn max(&self) -> Vec3 {
        Vec3::new(
            self.max_x as f32 / 4.0,
            self.max_y as f32 / 4.0,
            self.max_z as f32 / 4.0,
        )
    }
    /// Build from world-unit corners (floor for min, ceil for max, as C#).
    pub fn from_min_max(min: Vec3, max: Vec3) -> Self {
        let (a, b) = (min * 4.0, max * 4.0);
        Self {
            min_x: a.x.floor() as i16,
            min_y: a.y.floor() as i16,
            min_z: a.z.floor() as i16,
            max_x: b.x.ceil() as i16,
            max_y: b.y.ceil() as i16,
            max_z: b.z.ceil() as i16,
        }
    }
}

/// One half of an edge (C# `NavMeshEdgePart`): bit-packed polygon reference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavMeshEdgePart(pub u32);

impl NavMeshEdgePart {
    /// Index into the adjacent-area array (5 bits).
    pub fn area_id_ind(self) -> u32 {
        self.0 & 0x1F
    }
    /// Polygon id (14 bits); `0x3FFF` means none.
    pub fn poly_id(self) -> u32 {
        (self.0 >> 5) & 0x3FFF
    }
    /// Unknown 2 bits.
    pub fn unk2(self) -> u32 {
        (self.0 >> 19) & 0x3
    }
    /// Unknown 11 bits.
    pub fn unk3(self) -> u32 {
        (self.0 >> 21) & 0x7FF
    }
}

/// Polygon edge (C# `NavMeshEdge`, 8 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavMeshEdge {
    pub poly1: NavMeshEdgePart,
    pub poly2: NavMeshEdgePart,
}

impl ResRead for NavMeshEdge {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            poly1: NavMeshEdgePart(c.u32()?),
            poly2: NavMeshEdgePart(c.u32()?),
        })
    }
}

/// Polygon record (C# `NavMeshPoly`, 48 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavMeshPoly {
    pub poly_flags0: u16,
    /// Bits 5.. hold the index count.
    pub index_flags: u16,
    /// Start index into the indices array.
    pub index_id: u16,
    /// Always the current ynv's area id.
    pub area_id: u16,
    pub unused_08h: u32,
    pub unused_0ch: u32,
    pub unused_10h: u32,
    pub unused_14h: u32,
    pub cell_aabb: NavMeshAabb,
    pub poly_flags1: u32,
    pub poly_flags2: u32,
    pub part_flags: u32,
}

impl ResRead for NavMeshPoly {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            poly_flags0: c.u16()?,
            index_flags: c.u16()?,
            index_id: c.u16()?,
            area_id: c.u16()?,
            unused_08h: c.u32()?,
            unused_0ch: c.u32()?,
            unused_10h: c.u32()?,
            unused_14h: c.u32()?,
            cell_aabb: c.read()?,
            poly_flags1: c.u32()?,
            poly_flags2: c.u32()?,
            part_flags: c.u32()?,
        })
    }
}

impl NavMeshPoly {
    /// Number of indices/vertices of this polygon.
    pub fn index_count(&self) -> usize {
        (self.index_flags >> 5) as usize
    }
    /// Part id (`PartFlags >> 4 & 0xFF`).
    pub fn part_id(&self) -> u16 {
        ((self.part_flags >> 4) & 0xFF) as u16
    }
    /// Number of portal links (`PartFlags >> 12 & 7`).
    pub fn portal_link_count(&self) -> u8 {
        ((self.part_flags >> 12) & 0x7) as u8
    }
    /// First portal link id (`PartFlags >> 15 & 0x1FFFF`).
    pub fn portal_link_id(&self) -> u32 {
        (self.part_flags >> 15) & 0x1FFFF
    }
    /// `PolyFlags2 & 0xFF`.
    pub fn unk_x(&self) -> u8 {
        (self.poly_flags2 & 0xFF) as u8
    }
    /// `PolyFlags2 >> 8 & 0xFF`.
    pub fn unk_y(&self) -> u8 {
        ((self.poly_flags2 >> 8) & 0xFF) as u8
    }
    /// `PolyFlags0 & 0xFF`.
    pub fn flags1(&self) -> u8 {
        (self.poly_flags0 & 0xFF) as u8
    }
    /// `PolyFlags1 & 0xFF`.
    pub fn flags2(&self) -> u8 {
        (self.poly_flags1 & 0xFF) as u8
    }
    /// `PolyFlags1 >> 9 & 0xFF`.
    pub fn flags3(&self) -> u8 {
        ((self.poly_flags1 >> 9) & 0xFF) as u8
    }
    /// `PolyFlags2 >> 16 & 0xFF`.
    pub fn flags4(&self) -> u8 {
        ((self.poly_flags2 >> 16) & 0xFF) as u8
    }
    /// `PolyFlags1 >> 8 & 1`.
    pub fn flags5(&self) -> u8 {
        ((self.poly_flags1 >> 8) & 1) as u8
    }
    /// Polygon is a road (`PolyFlags1` bit 10).
    pub fn is_road(&self) -> bool {
        self.poly_flags1 & 1024 != 0
    }
    /// Polygon is on a cell edge (bit 11).
    pub fn is_cell_edge(&self) -> bool {
        self.poly_flags1 & 2048 != 0
    }
    /// Polygon is a train track (bit 12).
    pub fn is_train_track(&self) -> bool {
        self.poly_flags1 & 4096 != 0
    }
    /// Polygon is shallow water (bit 13).
    pub fn is_shallow_water(&self) -> bool {
        self.poly_flags1 & 8192 != 0
    }

    /// Display colour (RGBA, clamped to 0..1) following C# `YnvPoly.GetColour`.
    pub fn colour(&self) -> [f32; 4] {
        let (mut r, mut g, mut b) = (0.0f32, 0.0f32, 0.0f32);
        let u0 = self.poly_flags0;
        if u0 & 1 > 0 {
            r += 0.01;
        }
        if u0 & 2 > 0 {
            r += 0.01;
        }
        if u0 & 4 > 0 {
            g += 0.25;
        }
        if u0 & 8 > 0 {
            g += 0.02;
        }
        if u0 & 64 > 0 {
            r += 0.25;
        }
        if u0 & 128 > 0 {
            b += 0.25;
        }
        let u2 = self.poly_flags1;
        if u2 & 64 > 0 {
            b += 0.1;
        }
        if u2 & 512 > 0 {
            g += 0.1;
        }
        if u2 & 1024 > 0 {
            b += 0.03;
        }
        if u2 & 4096 > 0 {
            g += 0.75;
        }
        if u2 & 8192 > 0 {
            b += 0.75;
        }
        if u2 & 16384 > 0 {
            r += 0.2;
        }
        if u2 & 32768 > 0 {
            b += 0.2;
        }
        if u2 & 65536 > 0 {
            g = 0.2;
        }
        [
            r.clamp(0.0, 1.0),
            g.clamp(0.0, 1.0),
            b.clamp(0.0, 1.0),
            0.75,
        ]
    }
}

/// Navigation point stored in a sector (C# `NavMeshPoint`, 8 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavMeshPoint {
    pub x: u16,
    pub y: u16,
    pub z: u16,
    pub angle: u8,
    /// 0,1,2,3,4,5,128,171,254
    pub ty: u8,
}

impl ResRead for NavMeshPoint {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            x: c.u16()?,
            y: c.u16()?,
            z: c.u16()?,
            angle: c.u8()?,
            ty: c.u8()?,
        })
    }
}

impl NavMeshPoint {
    /// Normalised position in `[0, 1]^3`.
    pub fn position(&self) -> Vec3 {
        NavMeshVertex {
            x: self.x,
            y: self.y,
            z: self.z,
        }
        .to_vec3()
    }
}

/// Portal between navmeshes (C# `NavMeshPortal`, 28 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavMeshPortal {
    /// 1,2,3
    pub ty: u8,
    pub angle: u8,
    pub flags_unk: u16,
    pub position_from: NavMeshVertex,
    pub position_to: NavMeshVertex,
    pub poly_id_from1: u16,
    pub poly_id_from2: u16,
    pub poly_id_to1: u16,
    pub poly_id_to2: u16,
    pub area_flags: u32,
}

impl ResRead for NavMeshPortal {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            ty: c.u8()?,
            angle: c.u8()?,
            flags_unk: c.u16()?,
            position_from: c.read()?,
            position_to: c.read()?,
            poly_id_from1: c.u16()?,
            poly_id_from2: c.u16()?,
            poly_id_to1: c.u16()?,
            poly_id_to2: c.u16()?,
            area_flags: c.u32()?,
        })
    }
}

impl NavMeshPortal {
    /// Source area id (14 bits).
    pub fn area_id_from(&self) -> u16 {
        (self.area_flags & 0x3FFF) as u16
    }
    /// Destination area id (14 bits).
    pub fn area_id_to(&self) -> u16 {
        ((self.area_flags >> 14) & 0x3FFF) as u16
    }
    /// Unknown top 4 bits.
    pub fn area_unk(&self) -> u8 {
        ((self.area_flags >> 28) & 0xF) as u8
    }
}

/// `NavMeshList<T>`: a list stored as several parts (C# `NavMeshList<T>`),
/// flattened into `items`.
#[derive(Clone, Debug, Default)]
pub struct NavMeshList<T> {
    pub vft: u32,
    pub unknown_04h: u32,
    /// Total item count as stored in the header.
    pub item_count: u32,
    pub unknown_0ch: u32,
    pub list_parts_pointer: u64,
    pub list_offsets_pointer: u64,
    pub list_parts_count: u32,
    /// Start index of each part.
    pub list_offsets: Vec<u32>,
    /// All items of all parts concatenated (C# `GetFullList`).
    pub items: Vec<T>,
}

impl<T: ResRead> ResRead for NavMeshList<T> {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.reader();
        let mut l = NavMeshList {
            vft: c.u32()?,
            unknown_04h: c.u32()?,
            item_count: c.u32()?,
            unknown_0ch: c.u32()?,
            list_parts_pointer: c.u64()?,
            list_offsets_pointer: c.u64()?,
            list_parts_count: c.u32()?,
            list_offsets: Vec::new(),
            items: Vec::new(),
        };
        c.skip(12);
        l.list_offsets = r.u32s(l.list_offsets_pointer, l.list_parts_count as usize)?;
        if l.list_parts_pointer != 0 {
            let mut pc = r.at(l.list_parts_pointer);
            for _ in 0..l.list_parts_count {
                let ptr = pc.u64()?;
                let count = pc.u32()?;
                pc.skip(4);
                let part: Vec<T> = r.read_array(ptr, count as usize)?;
                l.items.extend(part);
            }
        }
        Ok(l)
    }
}

/// Sector data: polygon ids and points (C# `NavMeshSectorData`, 32 bytes).
#[derive(Clone, Debug, Default)]
pub struct NavMeshSectorData {
    pub points_start_id: u32,
    pub unused_04h: u32,
    pub poly_ids_pointer: u64,
    pub points_pointer: u64,
    pub poly_ids_count: u16,
    pub points_count: u16,
    pub unused_1ch: u32,
    pub poly_ids: Vec<u16>,
    pub points: Vec<NavMeshPoint>,
}

impl ResRead for NavMeshSectorData {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.reader();
        let mut d = NavMeshSectorData {
            points_start_id: c.u32()?,
            unused_04h: c.u32()?,
            poly_ids_pointer: c.u64()?,
            points_pointer: c.u64()?,
            poly_ids_count: c.u16()?,
            points_count: c.u16()?,
            unused_1ch: c.u32()?,
            ..Default::default()
        };
        d.poly_ids = r.u16s(d.poly_ids_pointer, d.poly_ids_count as usize)?;
        d.points = r.read_array(d.points_pointer, d.points_count as usize)?;
        Ok(d)
    }
}

/// Sector tree node (C# `NavMeshSector`, 96 bytes).
#[derive(Clone, Debug, Default)]
pub struct NavMeshSector {
    /// Min corner (`w` is NaN).
    pub aabb_min: Vec4,
    /// Max corner (`w` is NaN).
    pub aabb_max: Vec4,
    pub cell_aabb: NavMeshAabb,
    pub data_pointer: u64,
    pub sub_tree_pointers: [u64; 4],
    pub unused_54h: u32,
    pub unused_58h: u32,
    pub unused_5ch: u32,
    pub data: Option<NavMeshSectorData>,
    /// Up to four child sectors (C# `SubTree1..4`), `None` where null.
    pub sub_trees: [Option<Box<NavMeshSector>>; 4],
}

impl NavMeshSector {
    fn read_depth(c: &mut ResCursor<'_>, depth: usize) -> Result<Self> {
        if depth > MAX_SECTOR_DEPTH {
            return Err(Error::invalid("navmesh sector tree too deep"));
        }
        let r = c.reader();
        let mut s = NavMeshSector {
            aabb_min: c.vec4()?,
            aabb_max: c.vec4()?,
            cell_aabb: c.read()?,
            data_pointer: c.u64()?,
            ..Default::default()
        };
        for p in &mut s.sub_tree_pointers {
            *p = c.u64()?;
        }
        s.unused_54h = c.u32()?;
        s.unused_58h = c.u32()?;
        s.unused_5ch = c.u32()?;
        s.data = r.read_at(s.data_pointer)?;
        for i in 0..4 {
            let p = s.sub_tree_pointers[i];
            if p != 0 {
                let mut sc = r.at(p);
                s.sub_trees[i] = Some(Box::new(Self::read_depth(&mut sc, depth + 1)?));
            }
        }
        Ok(s)
    }
    /// Number of points in this sector's data.
    pub fn point_count(&self) -> usize {
        self.data
            .as_ref()
            .map(|d| d.points_count as usize)
            .unwrap_or(0)
    }
}

impl ResRead for NavMeshSector {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Self::read_depth(c, 0)
    }
}

/// The YNV resource root (C# `NavMesh`, 368 bytes).
#[derive(Clone, Debug, Default)]
pub struct NavMesh {
    pub base: ResourceFileBase,
    pub content_flags: NavMeshFlags,
    pub version_unk1: u32,
    pub unused_018h: u32,
    pub unused_01ch: u32,
    pub transform: Mat4,
    pub aabb_size: Vec3,
    pub aabb_unk: u32,
    pub vertices_pointer: u64,
    pub unused_078h: u32,
    pub unused_07ch: u32,
    pub indices_pointer: u64,
    pub edges_pointer: u64,
    pub edges_indices_count: u32,
    pub adj_area_ids: NavMeshUintArray,
    pub polys_pointer: u64,
    pub sector_tree_pointer: u64,
    pub portals_pointer: u64,
    pub portal_links_pointer: u64,
    pub vertices_count: u32,
    pub polys_count: u32,
    /// `X + Y * 100`.
    pub area_id: u32,
    pub total_bytes: u32,
    pub points_count: u32,
    pub portals_count: u32,
    pub portal_links_count: u32,
    pub unused_154h: u32,
    pub unused_158h: u32,
    pub unused_15ch: u32,
    /// `0x85CB3561` for grid ynv's, 0 for vehicle.
    pub version_unk2: u32,
    pub unused_164h: u32,
    pub unused_168h: u32,
    pub unused_16ch: u32,

    pub vertices: Option<NavMeshList<NavMeshVertex>>,
    pub indices: Option<NavMeshList<u16>>,
    pub edges: Option<NavMeshList<NavMeshEdge>>,
    pub polys: Option<NavMeshList<NavMeshPoly>>,
    pub sector_tree: Option<NavMeshSector>,
    pub portals: Vec<NavMeshPortal>,
    pub portal_links: Vec<u16>,
}

impl ResRead for NavMesh {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.reader();
        let mut n = NavMesh {
            base: c.read()?,
            ..Default::default()
        };
        n.content_flags = NavMeshFlags(c.u32()?);
        n.version_unk1 = c.u32()?;
        n.unused_018h = c.u32()?;
        n.unused_01ch = c.u32()?;
        n.transform = c.mat4()?;
        n.aabb_size = c.vec3()?;
        n.aabb_unk = c.u32()?;
        n.vertices_pointer = c.u64()?;
        n.unused_078h = c.u32()?;
        n.unused_07ch = c.u32()?;
        n.indices_pointer = c.u64()?;
        n.edges_pointer = c.u64()?;
        n.edges_indices_count = c.u32()?;
        n.adj_area_ids = c.read()?;
        n.polys_pointer = c.u64()?;
        n.sector_tree_pointer = c.u64()?;
        n.portals_pointer = c.u64()?;
        n.portal_links_pointer = c.u64()?;
        n.vertices_count = c.u32()?;
        n.polys_count = c.u32()?;
        n.area_id = c.u32()?;
        n.total_bytes = c.u32()?;
        n.points_count = c.u32()?;
        n.portals_count = c.u32()?;
        n.portal_links_count = c.u32()?;
        n.unused_154h = c.u32()?;
        n.unused_158h = c.u32()?;
        n.unused_15ch = c.u32()?;
        n.version_unk2 = c.u32()?;
        n.unused_164h = c.u32()?;
        n.unused_168h = c.u32()?;
        n.unused_16ch = c.u32()?;

        n.vertices = r.read_at(n.vertices_pointer).context("navmesh vertices")?;
        n.indices = r.read_at(n.indices_pointer).context("navmesh indices")?;
        n.edges = r.read_at(n.edges_pointer).context("navmesh edges")?;
        n.polys = r.read_at(n.polys_pointer).context("navmesh polys")?;
        n.sector_tree = r
            .read_at(n.sector_tree_pointer)
            .context("navmesh sector tree")?;
        n.portals = r.read_array(n.portals_pointer, n.portals_count as usize)?;
        n.portal_links = r.u16s(n.portal_links_pointer, n.portal_links_count as usize)?;
        Ok(n)
    }
}

impl NavMesh {
    /// Min corner of the mesh (sector tree AABB, else `-size/2`).
    pub fn aabb_min(&self) -> Vec3 {
        match &self.sector_tree {
            Some(s) => s.aabb_min.truncate(),
            None => self.aabb_size * -0.5,
        }
    }
    /// Max corner of the mesh (sector tree AABB, else `size/2`).
    pub fn aabb_max(&self) -> Vec3 {
        match &self.sector_tree {
            Some(s) => s.aabb_max.truncate(),
            None => self.aabb_size * 0.5,
        }
    }
}

/// Polygon edge with resolved neighbour area ids (C# `YnvEdge`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct YnvEdge {
    pub raw: NavMeshEdge,
    /// Area id of the first polygon (16383 if invalid).
    pub area_id1: u32,
    /// Area id of the second polygon (16383 if invalid).
    pub area_id2: u32,
}

impl YnvEdge {
    /// Polygon id of the first side.
    pub fn poly_id1(&self) -> u32 {
        self.raw.poly1.poly_id()
    }
    /// Polygon id of the second side.
    pub fn poly_id2(&self) -> u32 {
        self.raw.poly2.poly_id()
    }
}

/// A polygon with resolved vertices (C# `YnvPoly`).
#[derive(Clone, Debug, Default)]
pub struct YnvPoly {
    pub raw: NavMeshPoly,
    /// Index of this polygon in the file.
    pub index: usize,
    /// Centroid.
    pub position: Vec3,
    pub indices: Vec<u16>,
    pub vertices: Vec<Vec3>,
    pub edges: Vec<YnvEdge>,
    pub portal_links: Vec<u16>,
}

impl YnvPoly {
    /// Average of the vertices (C# `CalculatePosition`).
    pub fn centroid(&self) -> Vec3 {
        if self.vertices.is_empty() {
            return Vec3::ZERO;
        }
        self.vertices.iter().copied().sum::<Vec3>() / self.vertices.len() as f32
    }
}

/// A portal with world positions (C# `YnvPortal`).
#[derive(Clone, Copy, Debug, Default)]
pub struct YnvPortal {
    pub raw: NavMeshPortal,
    pub index: usize,
    pub position_from: Vec3,
    pub position_to: Vec3,
}

/// A navigation point with world position (C# `YnvPoint`).
#[derive(Clone, Copy, Debug, Default)]
pub struct YnvPoint {
    pub raw: NavMeshPoint,
    pub index: usize,
    pub position: Vec3,
}

/// One render triangle with a flat colour.
#[derive(Clone, Copy, Debug)]
pub struct YnvTriangle {
    /// Triangle corners in world space.
    pub vertices: [Vec3; 3],
    /// RGBA colour from [`NavMeshPoly::colour`].
    pub colour: [f32; 4],
    /// Index of the source polygon.
    pub poly_index: usize,
}

/// A loaded YNV file.
#[derive(Clone, Debug, Default)]
pub struct YnvFile {
    /// The raw resource root.
    pub nav: NavMesh,
    /// World-space vertices.
    pub vertices: Vec<Vec3>,
    /// Polygon vertex indices.
    pub indices: Vec<u16>,
    pub edges: Vec<YnvEdge>,
    pub polys: Vec<YnvPoly>,
    pub portals: Vec<YnvPortal>,
    pub points: Vec<YnvPoint>,
}

impl YnvFile {
    /// Parse a YNV resource.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let r = ResourceReader::new(res);
        let nav: NavMesh = r.root().read().context("reading NavMesh")?;
        Ok(Self::from_nav(nav))
    }

    /// Build the world-space lists from a nav mesh (C# `InitFromNav`).
    pub fn from_nav(nav: NavMesh) -> Self {
        let posoffset = nav
            .sector_tree
            .as_ref()
            .map(|s| s.aabb_min.truncate())
            .unwrap_or(Vec3::ZERO);
        let aabbsize = nav.aabb_size;
        let mut f = YnvFile::default();

        if let Some(v) = &nav.vertices {
            f.vertices = v
                .items
                .iter()
                .map(|v| posoffset + v.to_vec3() * aabbsize)
                .collect();
        }
        let has_vertices = nav.vertices.is_some();
        let has_indices = nav.indices.is_some();
        let has_edges = nav.edges.is_some();
        if let Some(i) = &nav.indices {
            f.indices = i.items.clone();
        }
        if let Some(e) = &nav.edges {
            f.edges = e
                .items
                .iter()
                .map(|e| {
                    let area = |ind: u32| {
                        if ind < nav.adj_area_ids.count {
                            nav.adj_area_ids.get(ind)
                        } else {
                            16383
                        }
                    };
                    YnvEdge {
                        raw: *e,
                        area_id1: area(e.poly1.area_id_ind()),
                        area_id2: area(e.poly2.area_id_ind()),
                    }
                })
                .collect();
        }
        if let Some(p) = &nav.polys {
            for (i, raw) in p.items.iter().enumerate() {
                let mut poly = YnvPoly {
                    raw: *raw,
                    index: i,
                    ..Default::default()
                };
                if has_vertices && has_indices && has_edges {
                    let start = raw.index_id as usize;
                    let end = start + raw.index_count();
                    if start < f.indices.len() && end <= f.indices.len() && end <= f.edges.len() {
                        for id in start..end {
                            let ind = f.indices[id];
                            poly.indices.push(ind);
                            poly.vertices
                                .push(f.vertices.get(ind as usize).copied().unwrap_or(Vec3::ZERO));
                            poly.edges.push(f.edges[id]);
                        }
                    }
                }
                let lc = raw.portal_link_count() as usize;
                if lc > 0 {
                    let off = raw.portal_link_id() as usize;
                    poly.portal_links = (0..lc)
                        .map(|k| nav.portal_links.get(off + k).copied().unwrap_or(0))
                        .collect();
                }
                poly.position = poly.centroid();
                f.polys.push(poly);
            }
        }
        f.portals = nav
            .portals
            .iter()
            .enumerate()
            .map(|(i, p)| YnvPortal {
                raw: *p,
                index: i,
                position_from: posoffset + p.position_from.to_vec3() * aabbsize,
                position_to: posoffset + p.position_to.to_vec3() * aabbsize,
            })
            .collect();

        // Points: depth-first with a stack, children pushed 1..4 so 4 is visited first (as C#).
        let mut stack: Vec<&NavMeshSector> = Vec::new();
        if let Some(s) = &nav.sector_tree {
            stack.push(s);
        }
        while let Some(sector) = stack.pop() {
            if let Some(d) = &sector.data {
                for p in &d.points {
                    let index = f.points.len();
                    f.points.push(YnvPoint {
                        raw: *p,
                        index,
                        position: posoffset + p.position() * aabbsize,
                    });
                }
            }
            for st in sector.sub_trees.iter().flatten() {
                stack.push(st);
            }
        }
        f.nav = nav;
        f
    }

    /// Area id (`X + Y * 100`).
    pub fn area_id(&self) -> u32 {
        self.nav.area_id
    }
    /// Cell X (`area % 100`).
    pub fn cell_x(&self) -> u32 {
        self.nav.area_id % 100
    }
    /// Cell Y (`area / 100`).
    pub fn cell_y(&self) -> u32 {
        self.nav.area_id / 100
    }

    /// Triangulate all polygons with at least 3 vertices as fans around vertex 0
    /// (C# `UpdateTriangleVertices`).
    pub fn triangles(&self) -> Vec<YnvTriangle> {
        let mut out = Vec::new();
        for poly in &self.polys {
            let v = &poly.vertices;
            if v.len() < 3 {
                continue;
            }
            let colour = poly.raw.colour();
            for t in 0..v.len() - 2 {
                out.push(YnvTriangle {
                    vertices: [v[0], v[t + 1], v[t + 2]],
                    colour,
                    poly_index: poly.index,
                });
            }
        }
        out
    }

    /// Flat triangle-list positions (3 per triangle) for rendering.
    pub fn triangle_positions(&self) -> Vec<Vec3> {
        self.triangles().iter().flat_map(|t| t.vertices).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::DataWriter;
    use cw_resource::test_resource;

    const S: u64 = 0x5000_0000;

    fn list_header(w: &mut DataWriter, count: u32, parts_ptr: u64, offsets_ptr: u64) {
        w.u32(0);
        w.u32(1);
        w.u32(count);
        w.u32(0);
        w.u64(parts_ptr);
        w.u64(offsets_ptr);
        w.u32(1);
        w.u32(0);
        w.u32(0);
        w.u32(0);
    }

    fn pad_to(w: &mut DataWriter, n: usize) {
        while w.len() < n {
            w.u8(0);
        }
    }

    /// One quad poly (4 verts) = 2 triangles, AABB min (100,200,0), size (10,20,30).
    fn build() -> RawResource {
        let mut w = DataWriter::new();
        // --- header (368 bytes) ---
        w.u32(0);
        w.u32(0);
        w.u64(0); // base
        w.u32(1 | 4); // content flags
        w.u32(0x00010011);
        w.u32(0);
        w.u32(0);
        for i in 0..16 {
            w.f32(if i % 5 == 0 { 1.0 } else { 0.0 });
        }
        w.f32(10.0);
        w.f32(20.0);
        w.f32(30.0);
        w.u32(0x7F800001);
        w.u64(S + 0x200); // vertices list
        w.u32(0);
        w.u32(0);
        w.u64(S + 0x300); // indices list
        w.u64(S + 0x400); // edges list
        w.u32(4);
        // adj area ids
        w.u32(2);
        w.u32(1234);
        w.u32(1235);
        for _ in 0..30 {
            w.u32(0);
        }
        w.u64(S + 0x500); // polys list
        w.u64(S + 0x600); // sector tree
        w.u64(0); // portals
        w.u64(0); // portal links
        w.u32(4); // verts
        w.u32(1); // polys
        w.u32(1234); // area id
        w.u32(0);
        w.u32(1); // points
        w.u32(0);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        w.u32(0x85CB3561);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        assert_eq!(w.len(), 368, "header size");

        pad_to(&mut w, 0x200);
        list_header(&mut w, 4, S + 0x240, S + 0x260);
        pad_to(&mut w, 0x240);
        w.u64(S + 0x270);
        w.u32(4);
        w.u32(0);
        pad_to(&mut w, 0x260);
        w.u32(0);
        pad_to(&mut w, 0x270);
        // verts: (0,0,0) (max,0,0) (max,max,0) (0,max,0)
        let m = u16::MAX;
        for (x, y) in [(0, 0), (m, 0), (m, m), (0, m)] {
            w.u16(x);
            w.u16(y);
            w.u16(0);
        }

        pad_to(&mut w, 0x300);
        list_header(&mut w, 4, S + 0x340, S + 0x360);
        pad_to(&mut w, 0x340);
        w.u64(S + 0x370);
        w.u32(4);
        w.u32(0);
        pad_to(&mut w, 0x360);
        w.u32(0);
        pad_to(&mut w, 0x370);
        for i in 0..4u16 {
            w.u16(i);
        }

        pad_to(&mut w, 0x400);
        list_header(&mut w, 4, S + 0x440, S + 0x460);
        pad_to(&mut w, 0x440);
        w.u64(S + 0x470);
        w.u32(4);
        w.u32(0);
        pad_to(&mut w, 0x460);
        w.u32(0);
        pad_to(&mut w, 0x470);
        // edge 0: poly1 areaInd=1 polyid=0x3FFF ; poly2 areaInd=31 polyid=7
        w.u32(1 | (0x3FFF << 5));
        w.u32(31 | (7 << 5));
        for _ in 0..3 {
            w.u32(0x3FFF << 5);
            w.u32(0x3FFF << 5);
        }

        pad_to(&mut w, 0x500);
        list_header(&mut w, 1, S + 0x540, S + 0x560);
        pad_to(&mut w, 0x540);
        w.u64(S + 0x570);
        w.u32(1);
        w.u32(0);
        pad_to(&mut w, 0x560);
        w.u32(0);
        pad_to(&mut w, 0x570);
        w.u16(4); // flags0: ped
        w.u16(4 << 5); // index count 4
        w.u16(0); // index id
        w.u16(1234);
        for _ in 0..4 {
            w.u32(0);
        }
        for _ in 0..6 {
            w.u16(0);
        }
        w.u32(1024); // road
        w.u32(0);
        w.u32(0);

        pad_to(&mut w, 0x600);
        // sector
        w.vec4(Vec4::new(100.0, 200.0, 0.0, f32::NAN));
        w.vec4(Vec4::new(110.0, 220.0, 30.0, f32::NAN));
        for _ in 0..6 {
            w.u16(0);
        }
        w.u64(S + 0x680); // data
        for _ in 0..4 {
            w.u64(0);
        }
        w.u32(0);
        w.u32(0);
        w.u32(0);
        pad_to(&mut w, 0x680);
        w.u32(0);
        w.u32(0);
        w.u64(0);
        w.u64(S + 0x6C0);
        w.u16(0);
        w.u16(1);
        w.u32(0);
        pad_to(&mut w, 0x6C0);
        w.u16(m / 2 + 1);
        w.u16(0);
        w.u16(m);
        w.u8(9);
        w.u8(128);

        test_resource(w.into_inner(), vec![], 2)
    }

    #[test]
    fn parse_quad() {
        let f = YnvFile::from_resource(&build()).unwrap();
        assert_eq!(f.area_id(), 1234);
        assert_eq!((f.cell_x(), f.cell_y()), (34, 12));
        assert_eq!(f.vertices.len(), 4);
        assert_eq!(f.vertices[0], Vec3::new(100.0, 200.0, 0.0));
        assert_eq!(f.vertices[2], Vec3::new(110.0, 220.0, 0.0));
        assert_eq!(f.indices, vec![0, 1, 2, 3]);
        assert_eq!(f.polys.len(), 1);
        let p = &f.polys[0];
        assert_eq!(p.vertices.len(), 4);
        assert_eq!(p.position, Vec3::new(105.0, 210.0, 0.0));
        assert!(p.raw.is_road());
        assert_eq!(p.edges[0].area_id1, 1235);
        assert_eq!(p.edges[0].area_id2, 16383); // index 31 >= count 2
        assert_eq!(p.edges[0].poly_id2(), 7);
        assert_eq!(f.nav.aabb_min(), Vec3::new(100.0, 200.0, 0.0));
        assert!(f.nav.content_flags.has(NavMeshFlags::VEHICLE));
        assert_eq!(f.points.len(), 1);
        assert_eq!(f.points[0].raw.ty, 128);
        assert!((f.points[0].position.z - 30.0).abs() < 0.01);
    }

    #[test]
    fn fan_triangulation() {
        let f = YnvFile::from_resource(&build()).unwrap();
        let tris = f.triangles();
        assert_eq!(tris.len(), 2);
        assert_eq!(
            tris[0].vertices,
            [f.vertices[0], f.vertices[1], f.vertices[2]]
        );
        assert_eq!(
            tris[1].vertices,
            [f.vertices[0], f.vertices[2], f.vertices[3]]
        );
        assert_eq!(f.triangle_positions().len(), 6);
        let c = tris[0].colour;
        assert!((c[1] - 0.25).abs() < 1e-6 && (c[2] - 0.03).abs() < 1e-6);
    }

    #[test]
    fn truncated_is_error() {
        let mut res = build();
        res.system.truncate(0x300);
        assert!(YnvFile::from_resource(&res).is_err());
    }

    #[test]
    fn poly_bit_accessors() {
        let p = NavMeshPoly {
            index_flags: 7 << 5,
            part_flags: (3 << 12) | (5 << 15) | (0xAB << 4),
            ..Default::default()
        };
        assert_eq!(p.index_count(), 7);
        assert_eq!(p.portal_link_count(), 3);
        assert_eq!(p.portal_link_id(), 5);
        assert_eq!(p.part_id(), 0xAB);
        let e = NavMeshEdgePart(5 | (100 << 5) | (2 << 19) | (3 << 21));
        assert_eq!(
            (e.area_id_ind(), e.poly_id(), e.unk2(), e.unk3()),
            (5, 100, 2, 3)
        );
        let v = NavMeshVertex::from_vec3(Vec3::new(0.5, 1.0, 0.0));
        assert_eq!((v.x, v.y, v.z), (32768, 65535, 0));
    }
}
