//! Cloth dictionaries (YLD, port of `YldFile.cs` / `Clothes.cs`, reading only).
//!
//! A cloth dictionary holds one `CharacterCloth` per name hash: simulation vertices, a collision
//! bound, and a controller with the verlet cloth simulations (vertex and constraint data).

use cw_core::error::ResultExt;
use cw_core::glam::{Mat4, Vec3, Vec4};
use cw_core::{JenkIndex, MetaHash, RawResource, Result, joaat_lower};
use cw_resource::base::{ListHeader, ResourceFileBase};
use cw_resource::bounds::Bounds;
use cw_resource::reader::{ResCursor, ResRead, ResourceReader};

/// Resource version of YLD files.
pub const YLD_VERSION: u32 = 8;

/// Vertex data of one verlet cloth simulation (`VerletCloth`).
#[derive(Clone, Debug, Default)]
pub struct VerletCloth {
    /// Bounding box minimum.
    pub bb_min: Vec3,
    /// Bounding box maximum.
    pub bb_max: Vec3,
    /// Original vertex positions.
    pub vertices2: Vec<Vec4>,
    /// Vertex positions.
    pub vertices: Vec<Vec4>,
    /// Constraint count.
    pub constraint_count: u32,
    /// Vertex count.
    pub vertex_count: u32,
    /// Collision bound, if any.
    pub bound: Option<Bounds>,
}

impl ResRead for VerletCloth {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        c.skip(0x18);
        let bound_ptr = c.u64()?;
        c.skip(0x10);
        let bb_min = c.vec3()?;
        c.skip(4);
        let bb_max = c.vec3()?;
        c.skip(4);
        c.skip(0x20); // f32, u32, 3 x u64
        let v2: ListHeader = c.read()?;
        let v: ListHeader = c.read()?;
        c.skip(0x18 + 8 + 7 * 8 + 4);
        let constraint_count = c.u32()?;
        let vertex_count = c.u32()?;
        Ok(Self {
            bb_min,
            bb_max,
            vertices2: v2.items(&r)?,
            vertices: v.items(&r)?,
            constraint_count,
            vertex_count,
            bound: r.read_at(bound_ptr).context("verlet cloth bound")?,
        })
    }
}

/// The cloth controller (`ClothController` / `CharacterClothController`).
#[derive(Clone, Debug, Default)]
pub struct ClothController {
    /// Controller type.
    pub kind: u32,
    /// Controller name.
    pub name: String,
    /// Vertex count of the bridge simulation graphics data, if present.
    pub bridge_vertex_count: Option<u32>,
    /// Whether a morph controller is present.
    pub has_morph_controller: bool,
    /// Up to three verlet cloths (LOD levels).
    pub verlet_cloths: Vec<VerletCloth>,
    /// Triangle indices (character cloth).
    pub indices: Vec<u16>,
    /// Vertices (character cloth).
    pub vertices: Vec<Vec4>,
    /// Bone weights and indices: weights and four indices per entry.
    pub bone_weights_inds: Vec<(Vec4, [u32; 4])>,
    /// Bone ids.
    pub bone_ids: Vec<u32>,
}

impl ResRead for ClothController {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        c.skip(0x10);
        let bridge = c.u64()?;
        let morph = c.u64()?;
        let mut verlet = Vec::new();
        for _ in 0..3 {
            verlet.push(c.u64()?);
        }
        c.skip(0x18);
        let kind = c.u32()?;
        c.skip(4);
        let name_bytes = c.bytes(32)?;
        let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(32);
        let name = String::from_utf8_lossy(&name_bytes[..end]).into_owned();
        if !name.is_empty() {
            JenkIndex::global().ensure(&name);
        }
        c.skip(8);
        // CharacterClothController fields
        let indices: ListHeader = c.read()?;
        let vertices: ListHeader = c.read()?;
        c.skip(16);
        let _b0: ListHeader = c.read()?;
        let bwi: ListHeader = c.read()?;
        c.skip(16);
        let bone_ids: ListHeader = c.read()?;

        let mut bwi_items = Vec::new();
        for i in 0..bwi.len() {
            let mut ic = r.at(bwi.ptr + (i * 32) as u64);
            let w = ic.vec4()?;
            bwi_items.push((w, [ic.u32()?, ic.u32()?, ic.u32()?, ic.u32()?]));
        }
        let bridge_vertex_count = if bridge != 0 {
            let mut bc = r.at(bridge);
            bc.skip(0x10);
            Some(bc.u32()?)
        } else {
            None
        };
        let mut verlet_cloths = Vec::new();
        for p in verlet {
            if let Some(v) = r.read_at::<VerletCloth>(p).context("verlet cloth")? {
                verlet_cloths.push(v);
            }
        }
        Ok(Self {
            kind,
            name,
            bridge_vertex_count,
            has_morph_controller: morph != 0,
            verlet_cloths,
            indices: indices.u16s(&r)?,
            vertices: vertices.items(&r)?,
            bone_weights_inds: bwi_items,
            bone_ids: bone_ids.u32s(&r)?,
        })
    }
}

/// A character cloth (`CharacterCloth`).
#[derive(Clone, Debug, Default)]
pub struct CharacterCloth {
    /// Name hash (key in the dictionary).
    pub name_hash: u32,
    /// Vertex data.
    pub vertices: Vec<Vec4>,
    /// The controller.
    pub controller: Option<ClothController>,
    /// Collision bound.
    pub bound: Option<Bounds>,
    /// Bone ids mapping to items of the bound's children.
    pub bone_ids: Vec<u32>,
    /// Transform.
    pub transform: Mat4,
    /// Unknown uint list at 0x90.
    pub unknown_90h: Vec<u32>,
}

impl CharacterCloth {
    /// Name of the cloth if the hash is known.
    pub fn name(&self) -> String {
        MetaHash(self.name_hash).to_string()
    }
}

impl ResRead for CharacterCloth {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        c.skip(0x10);
        let verts: ListHeader = c.read()?;
        let controller_ptr = c.u64()?;
        let bound_ptr = c.u64()?;
        let bone_ids: ListHeader = c.read()?;
        c.skip(16);
        let transform = c.mat4()?;
        let unk90: ListHeader = c.read()?;
        Ok(Self {
            name_hash: 0,
            vertices: verts.items(&r)?,
            controller: r.read_at(controller_ptr).context("cloth controller")?,
            bound: r.read_at(bound_ptr).context("cloth bound")?,
            bone_ids: bone_ids.u32s(&r)?,
            transform,
            unknown_90h: unk90.u32s(&r)?,
        })
    }
}

/// A cloth dictionary (`ClothDictionary`), the root block of a YLD.
#[derive(Clone, Debug, Default)]
pub struct ClothDictionary {
    /// Name hashes.
    pub hashes: Vec<u32>,
    /// The cloths (same order as `hashes`).
    pub cloths: Vec<CharacterCloth>,
}

impl ClothDictionary {
    /// Parse a YLD resource.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        ResourceReader::new(res)
            .root()
            .read::<ClothDictionary>()
            .context("reading cloth dictionary")
    }

    /// Cloth by name hash.
    pub fn get(&self, hash: u32) -> Option<&CharacterCloth> {
        self.cloths.iter().find(|c| c.name_hash == hash)
    }

    /// Cloth by name.
    pub fn get_by_name(&self, name: &str) -> Option<&CharacterCloth> {
        self.get(joaat_lower(name))
    }
}

impl ResRead for ClothDictionary {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        let _base: ResourceFileBase = c.read()?;
        c.skip(16);
        let hashes: ListHeader = c.read()?;
        let cloths: ListHeader = c.read()?;
        let hashes = hashes.u32s(&r)?;
        let mut cloths = cloths.pointers::<CharacterCloth>(&r)?;
        for (i, cl) in cloths.iter_mut().enumerate() {
            cl.name_hash = hashes.get(i).copied().unwrap_or(0);
        }
        Ok(Self { hashes, cloths })
    }
}
