//! Renderer input types. The app converts game data (drawables, textures) into these.

use glam::{Vec2, Vec3};

use crate::aabb::Aabb;

/// Pixel format of a [`TextureInput`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TexFormat {
    /// 8 bit RGBA, 4 bytes per pixel.
    Rgba8,
    /// BC1 (DXT1).
    Bc1,
    /// BC2 (DXT3).
    Bc2,
    /// BC3 (DXT5).
    Bc3,
    /// BC4 (ATI1), single channel.
    Bc4,
    /// BC5 (ATI2), two channels (typically normal maps).
    Bc5,
    /// BC7.
    Bc7,
}

impl TexFormat {
    /// True for the block compressed formats (BC1..BC7).
    pub fn is_compressed(self) -> bool {
        !matches!(self, TexFormat::Rgba8)
    }

    /// Bytes per 4x4 block (or per pixel for RGBA8).
    pub fn block_bytes(self) -> usize {
        match self {
            TexFormat::Rgba8 => 4,
            TexFormat::Bc1 | TexFormat::Bc4 => 8,
            TexFormat::Bc2 | TexFormat::Bc3 | TexFormat::Bc5 | TexFormat::Bc7 => 16,
        }
    }

    /// Byte size of one mip level of the given pixel dimensions.
    pub fn mip_size(self, width: u32, height: u32) -> usize {
        if self.is_compressed() {
            let bw = width.max(1).div_ceil(4) as usize;
            let bh = height.max(1).div_ceil(4) as usize;
            bw * bh * self.block_bytes()
        } else {
            width.max(1) as usize * height.max(1) as usize * 4
        }
    }
}

/// A texture to upload. Mip 0 is the full size image; further mips are optional.
#[derive(Clone, Debug)]
pub struct TextureInput {
    /// Cache key chosen by the caller (e.g. a texture name hash). Textures with the same key
    /// (and same usage) are uploaded only once and shared between models.
    /// `None` means the texture is private to the model and never cached.
    pub key: Option<u64>,
    /// Width in pixels of mip 0.
    pub width: u32,
    /// Height in pixels of mip 0.
    pub height: u32,
    /// Tightly packed data of each mip level, largest first. May be empty when only
    /// referring to an already cached texture (see [`TextureInput::cached`]).
    pub mips: Vec<Vec<u8>>,
    /// Pixel format.
    pub format: TexFormat,
}

impl TextureInput {
    /// Refer to a texture that was uploaded earlier under `key`, without providing pixel data.
    /// Falls back to the default texture when the key is unknown.
    pub fn cached(key: u64) -> Self {
        Self {
            key: Some(key),
            width: 0,
            height: 0,
            mips: Vec::new(),
            format: TexFormat::Rgba8,
        }
    }

    /// A single-mip RGBA8 texture.
    pub fn rgba8(key: Option<u64>, width: u32, height: u32, data: Vec<u8>) -> Self {
        Self {
            key,
            width,
            height,
            mips: vec![data],
            format: TexFormat::Rgba8,
        }
    }
}

/// How the alpha channel of the diffuse texture and tint is interpreted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum AlphaMode {
    /// Alpha is ignored.
    #[default]
    Opaque,
    /// Pixels below the cutoff (0.5) are discarded.
    Cutout,
    /// Alpha blended, drawn after opaque geometry sorted back to front per instance.
    Blend,
}

/// Material of a mesh.
#[derive(Clone, Debug)]
pub struct MaterialInput {
    /// Diffuse (albedo) texture, sRGB.
    pub diffuse: Option<TextureInput>,
    /// Tangent space normal map (linear). BC5 is decoded as XY with reconstructed Z.
    pub normal: Option<TextureInput>,
    /// Alpha handling.
    pub alpha_mode: AlphaMode,
    /// Linear RGBA multiplier applied to the diffuse colour.
    pub tint: [f32; 4],
    /// Never discard by the diffuse alpha: CodeWalker's `CablePS` has no alpha test (the alpha
    /// is 1 whatever the texture holds), unlike its `BasicPS` opaque / cutout buckets.
    pub no_alpha_test: bool,
    /// GTA shader specific parts (terrain layers, tint palette, specular, emissive, decals).
    /// `None` uses the regular mesh shader. See [`crate::materials`].
    pub ext: Option<Box<crate::materials::MaterialExt>>,
}

impl Default for MaterialInput {
    fn default() -> Self {
        Self {
            diffuse: None,
            normal: None,
            alpha_mode: AlphaMode::Opaque,
            tint: [1.0; 4],
            no_alpha_test: false,
            ext: None,
        }
    }
}

/// One mesh (one draw call): triangle list with a material.
#[derive(Clone, Debug, Default)]
pub struct MeshInput {
    /// Vertex positions (GTA space: Z up).
    pub positions: Vec<Vec3>,
    /// Vertex normals; if empty (or wrong length) smooth normals are generated.
    pub normals: Vec<Vec3>,
    /// Texture coordinates; if empty zeros are used.
    pub uvs: Vec<Vec2>,
    /// RGBA vertex colours; if empty white is used.
    pub colours: Vec<[u8; 4]>,
    /// Second RGBA vertex colour set (terrain blend weights).
    pub colours1: Vec<[u8; 4]>,
    /// Second texture coordinate set (terrain mask).
    pub uvs1: Vec<Vec2>,
    /// Triangle list indices. If empty, the vertices are drawn as a plain triangle list.
    pub indices: Vec<u32>,
    /// Material.
    pub material: MaterialInput,
    /// Skinning: blend weights per vertex (sum 1). Skinned only when both this and
    /// `blend_indices` have one entry per vertex; see [`crate::Renderer::set_skin_pose`].
    pub blend_weights: Vec<[f32; 4]>,
    /// Skinning: bone (palette) indices per vertex, local to the geometry (see `bone_ids`).
    pub blend_indices: Vec<[u8; 4]>,
    /// Geometry bone id table: palette index of local blend index `k` is `bone_ids[k]`.
    /// Empty means the blend indices already index the palette (skeleton bones) directly.
    pub bone_ids: Vec<u16>,
}

impl MeshInput {
    /// Bounding box of the positions.
    pub fn aabb(&self) -> Aabb {
        Aabb::from_points(self.positions.iter().copied())
    }
}

/// Extra vertex streams of a mesh for the world render modes ("Vertex tangents", "Vertex colour
/// 2", "Texture coord 2/3"); see [`crate::Renderer::upload_model_with_extras`]. Streams whose
/// length differs from the vertex count are ignored.
#[derive(Clone, Debug, Default)]
pub struct MeshExtras {
    /// Tangents (xyz + handedness).
    pub tangents: Vec<glam::Vec4>,
    /// Second RGBA vertex colour set.
    pub colours1: Vec<[u8; 4]>,
    /// Second texture coordinate set.
    pub uvs1: Vec<Vec2>,
    /// Third texture coordinate set.
    pub uvs2: Vec<Vec2>,
}

/// A model: a set of meshes sharing one local space.
#[derive(Clone, Debug, Default)]
pub struct ModelInput {
    /// The meshes.
    pub meshes: Vec<MeshInput>,
}
