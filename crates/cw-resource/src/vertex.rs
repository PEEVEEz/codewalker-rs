//! Vertex declarations, vertex buffers, index buffers and mesh decoding
//! (port of `VertexType.cs` and the buffer parts of `Drawable.cs`).
//!
//! The renderer-facing API is [`decode_vertices`] / [`MeshData`]; the geometry
//! level wrapper is `DrawableGeometry::decode_mesh` in [`crate::drawable`].
//!
//! Legacy and gen9 buffer layouts are read; gen9 vertex data is re-packed into the
//! legacy interleaved layout so [`decode_vertices`] handles both.

use cw_core::glam::{Vec2, Vec3, Vec4};
use cw_core::{Error, Result};
use half::f16;

use crate::reader::{ResCursor, ResRead, ResourceReader};

/// Format of one vertex component (one nibble of [`VertexDeclaration::types`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VertexComponentType {
    /// Component absent.
    Nothing,
    /// 2 x f16.
    Half2,
    /// 1 x f32.
    Float,
    /// 4 x f16.
    Half4,
    /// Unknown float format (size 0).
    FloatUnk,
    /// 2 x f32.
    Float2,
    /// 3 x f32.
    Float3,
    /// 4 x f32.
    Float4,
    /// 4 x u8, not normalised (blend indices).
    UByte4,
    /// 4 x u8, normalised RGBA (colours, blend weights).
    Colour,
    /// 4 x i8, signed normalised (`/127`).
    RGBA8SNorm,
    /// Unknown formats 11..=15.
    Unknown(u8),
}

impl VertexComponentType {
    /// Decode a 4-bit type code.
    pub fn from_nibble(n: u8) -> Self {
        match n & 0xF {
            0 => Self::Nothing,
            1 => Self::Half2,
            2 => Self::Float,
            3 => Self::Half4,
            4 => Self::FloatUnk,
            5 => Self::Float2,
            6 => Self::Float3,
            7 => Self::Float4,
            8 => Self::UByte4,
            9 => Self::Colour,
            10 => Self::RGBA8SNorm,
            n => Self::Unknown(n),
        }
    }

    /// Size of the component in bytes (`GetSizeInBytes`).
    pub fn size_in_bytes(self) -> usize {
        match self {
            Self::Half2 | Self::Float | Self::UByte4 | Self::Colour | Self::RGBA8SNorm => 4,
            Self::Half4 | Self::Float2 => 8,
            Self::Float3 => 12,
            Self::Float4 => 16,
            Self::Nothing | Self::FloatUnk | Self::Unknown(_) => 0,
        }
    }

    /// Number of scalar elements (`GetComponentCount`).
    pub fn component_count(self) -> usize {
        match self {
            Self::Float => 1,
            Self::Half2 | Self::Float2 => 2,
            Self::Float3 => 3,
            Self::Half4 | Self::Float4 | Self::UByte4 | Self::Colour | Self::RGBA8SNorm => 4,
            Self::Nothing | Self::FloatUnk | Self::Unknown(_) => 0,
        }
    }
}

/// Well-known `VertexDeclaration::types` values (`VertexDeclarationTypes`).
pub mod decl_types {
    /// Used by most drawables.
    pub const GTAV1: u64 = 0x7755_5555_5599_6996;
    /// Used on cloth (YFT), normals as RGBA8SNorm.
    pub const GTAV2: u64 = 0x0300_0000_0199_A006;
    /// Used on cloth (YFT).
    pub const GTAV3: u64 = 0x0300_0000_0199_6006;
    /// Used by `FragGlassWindow`.
    pub const GTAV4: u64 = 0x7655_5555_5599_6996;
}

/// Vertex semantic = bit index in [`VertexDeclaration::flags`] (`VertexSemantics`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VertexSemantic {
    /// Position.
    Position = 0,
    /// Blend weights.
    BlendWeights = 1,
    /// Blend indices.
    BlendIndices = 2,
    /// Normal.
    Normal = 3,
    /// Colour 0.
    Colour0 = 4,
    /// Colour 1.
    Colour1 = 5,
    /// Texcoord 0.
    TexCoord0 = 6,
    /// Texcoord 1.
    TexCoord1 = 7,
    /// Texcoord 2.
    TexCoord2 = 8,
    /// Texcoord 3.
    TexCoord3 = 9,
    /// Texcoord 4.
    TexCoord4 = 10,
    /// Texcoord 5.
    TexCoord5 = 11,
    /// Texcoord 6.
    TexCoord6 = 12,
    /// Texcoord 7.
    TexCoord7 = 13,
    /// Tangent.
    Tangent = 14,
    /// Binormal.
    Binormal = 15,
}

/// `VertexType` flags value (the declaration `flags`, e.g. `PNCT = 89`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VertexType(pub u32);

#[allow(missing_docs)]
impl VertexType {
    pub const DEFAULT: Self = Self(89); // PNCT
    pub const DEFAULT_EX: Self = Self(16473); // PNCTX
    pub const PNCCT: Self = Self(121);
    pub const PNCCTTTT: Self = Self(1017);
    pub const PBBNCCTTX: Self = Self(16639);
    pub const PBBNCCT: Self = Self(127);
    pub const PNCTTTX: Self = Self(16857);
    pub const PNCTTX: Self = Self(16601);
    pub const PNCTTTX_2: Self = Self(19545);
    pub const PNCTTTX_3: Self = Self(17113);
    pub const PNCCTTX: Self = Self(16633);
    pub const PNCCTTX_2: Self = Self(17017);
    pub const PNCCTTTX: Self = Self(17145);
    pub const PBBNCCTX: Self = Self(16511);
    pub const PBBNCTX: Self = Self(16479);
    pub const PBBNCT: Self = Self(95);
    pub const PNCCTT: Self = Self(249);
    pub const PNCCTX: Self = Self(16505);
    pub const PCT: Self = Self(81);
    pub const PT: Self = Self(65);
    pub const PTT: Self = Self(193);
    pub const PNC: Self = Self(25);
    pub const PC: Self = Self(17);
    pub const PCC: Self = Self(7);
    pub const PCCH2H4: Self = Self(0x8000_4059);
    pub const PNCH2: Self = Self(0x8000_0059);
    pub const PNCTTTTX: Self = Self(19673);
    pub const PNCTTTT: Self = Self(985);
    pub const PBBNCCTT: Self = Self(255);
    pub const PCTT: Self = Self(209);
    pub const PBBCCT: Self = Self(119);
    pub const PBBNC: Self = Self(31);
    pub const PBBNCTT: Self = Self(223);
    pub const PBBNCTTX: Self = Self(16607);
    pub const PBBNCTTT: Self = Self(479);
    pub const PNCTT: Self = Self(217);
    pub const PNCTTT: Self = Self(473);
    pub const PBBNCTTTX: Self = Self(16863);

    /// Name of a known vertex type.
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::DEFAULT => "Default",
            Self::DEFAULT_EX => "DefaultEx",
            Self::PNCCT => "PNCCT",
            Self::PNCCTTTT => "PNCCTTTT",
            Self::PBBNCCTTX => "PBBNCCTTX",
            Self::PBBNCCT => "PBBNCCT",
            Self::PNCTTTX => "PNCTTTX",
            Self::PNCTTX => "PNCTTX",
            Self::PNCTTTX_2 => "PNCTTTX_2",
            Self::PNCTTTX_3 => "PNCTTTX_3",
            Self::PNCCTTX => "PNCCTTX",
            Self::PNCCTTX_2 => "PNCCTTX_2",
            Self::PNCCTTTX => "PNCCTTTX",
            Self::PBBNCCTX => "PBBNCCTX",
            Self::PBBNCTX => "PBBNCTX",
            Self::PBBNCT => "PBBNCT",
            Self::PNCCTT => "PNCCTT",
            Self::PNCCTX => "PNCCTX",
            Self::PCT => "PCT",
            Self::PT => "PT",
            Self::PTT => "PTT",
            Self::PNC => "PNC",
            Self::PC => "PC",
            Self::PCC => "PCC",
            Self::PCCH2H4 => "PCCH2H4",
            Self::PNCH2 => "PNCH2",
            Self::PNCTTTTX => "PNCTTTTX",
            Self::PNCTTTT => "PNCTTTT",
            Self::PBBNCCTT => "PBBNCCTT",
            Self::PCTT => "PCTT",
            Self::PBBCCT => "PBBCCT",
            Self::PBBNC => "PBBNC",
            Self::PBBNCTT => "PBBNCTT",
            Self::PBBNCTTX => "PBBNCTTX",
            Self::PBBNCTTT => "PBBNCTTT",
            Self::PNCTT => "PNCTT",
            Self::PNCTTT => "PNCTTT",
            Self::PBBNCTTTX => "PBBNCTTTX",
            _ => return None,
        })
    }
}

/// `VertexDeclaration` (16 bytes): which components a vertex has and their formats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VertexDeclaration {
    /// Bit i set = semantic i (see [`VertexSemantic`]) is present.
    pub flags: u32,
    /// Vertex stride in bytes.
    pub stride: u16,
    /// Unknown at 0x06.
    pub unknown_6h: u8,
    /// Number of components.
    pub count: u8,
    /// 4 bits per semantic: the [`VertexComponentType`].
    pub types: u64,
    /// Bit i set = semantic i holds a packed `R10G10B10A2` value (gen9 only; its
    /// `types` nibble is `Colour`, i.e. 4 bytes). Always 0 for legacy declarations.
    pub packed_dec3n_mask: u16,
}

impl ResRead for VertexDeclaration {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            flags: c.u32()?,
            stride: c.u16()?,
            unknown_6h: c.u8()?,
            count: c.u8()?,
            types: c.u64()?,
            packed_dec3n_mask: 0,
        })
    }
}

impl VertexDeclaration {
    /// Is the semantic present in the vertex?
    pub fn has(&self, semantic: VertexSemantic) -> bool {
        (self.flags >> semantic as u32) & 1 == 1
    }

    /// Component format of semantic index `index` (regardless of flags).
    pub fn component_type(&self, index: usize) -> VertexComponentType {
        VertexComponentType::from_nibble(((self.types >> (index * 4)) & 0xF) as u8)
    }

    /// Byte offset of component `index` within a vertex (sum of sizes of present earlier components).
    pub fn component_offset(&self, index: usize) -> usize {
        (0..index.min(16))
            .filter(|k| (self.flags >> k) & 1 == 1)
            .map(|k| self.component_type(k).size_in_bytes())
            .sum()
    }

    /// Identifier of the layout: the type nibbles of the present components.
    pub fn declaration_id(&self) -> u64 {
        let mut res = 0u64;
        for i in 0..16 {
            if (self.flags >> i) & 1 == 1 {
                res = res.wrapping_add(self.types & (0xFu64 << (i * 4)));
            }
        }
        res
    }

    /// The [`VertexType`] (flags; with the YFT cloth overrides applied like `VertexData.Read`).
    pub fn vertex_type(&self) -> VertexType {
        match (self.types, self.flags) {
            (decl_types::GTAV2, 16473) => VertexType::PCCH2H4,
            (decl_types::GTAV3, 89) => VertexType::PNCH2,
            _ => VertexType(self.flags),
        }
    }

    /// Stride computed from the flags and types (`UpdateCountAndStride`).
    pub fn computed_stride(&self) -> usize {
        (0..16)
            .filter(|k| (self.flags >> k) & 1 == 1)
            .map(|k| self.component_type(k).size_in_bytes())
            .sum()
    }
}

/// Gen9 vertex element formats (`VertexDeclarationG9ElementFormat`).
pub mod g9_format {
    /// No element.
    pub const NONE: u8 = 0;
    /// 4 x f32.
    pub const R32G32B32A32_FLOAT: u8 = 2;
    /// 3 x f32.
    pub const R32G32B32_FLOAT: u8 = 6;
    /// 4 x f16.
    pub const R16G16B16A16_FLOAT: u8 = 10;
    /// 2 x f32.
    pub const R32G32_TYPELESS: u8 = 16;
    /// Packed 10:10:10:2.
    pub const D3DX_R10G10B10A2: u8 = 24;
    /// 4 x unorm8.
    pub const R8G8B8A8_UNORM: u8 = 28;
    /// 4 x u8.
    pub const R8G8B8A8_UINT: u8 = 30;
    /// 2 x f16.
    pub const R16G16_FLOAT: u8 = 34;
}

/// Maps a gen9 element slot (RAGE semantic order, 0..52) to the legacy semantic index
/// (`VertexSemantic`), if there is one (`GetLegacyComponentIndex`).
pub fn legacy_component_index(slot: usize) -> Option<usize> {
    Some(match slot {
        0 => 0,
        4 => 3,
        8 => 14,
        16 => 1,
        20 => 2,
        24 => 4,
        25 => 5,
        28 => 6,
        29 => 7,
        30 => 8,
        31 => 9,
        32 => 10,
        33 => 11,
        _ => return None,
    })
}

/// `VertexDeclarationG9` (320 bytes): per-slot offset, stride and format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VertexDeclarationG9 {
    /// Byte offset of each slot within a vertex.
    pub offsets: [u32; 52],
    /// Per-slot vertex stride (equals the vertex size).
    pub sizes: [u8; 52],
    /// Per-slot element format ([`g9_format`]).
    pub types: [u8; 52],
    /// Packed data: vertex size (bits 2..10) and vertex count (bits 10..32).
    pub data: u64,
}

impl Default for VertexDeclarationG9 {
    fn default() -> Self {
        Self {
            offsets: [0; 52],
            sizes: [0; 52],
            types: [0; 52],
            data: 0,
        }
    }
}

impl ResRead for VertexDeclarationG9 {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let mut d = Self::default();
        for o in &mut d.offsets {
            *o = c.u32()?;
        }
        d.sizes.copy_from_slice(c.bytes(52)?);
        d.types.copy_from_slice(c.bytes(52)?);
        d.data = c.u64()?;
        Ok(d)
    }
}

impl VertexDeclarationG9 {
    /// Vertex size in bytes.
    pub fn vertex_size(&self) -> u8 {
        ((self.data >> 2) & 0xFF) as u8
    }
    /// Vertex count stored in the declaration (usually 0).
    pub fn vertex_count(&self) -> u32 {
        ((self.data >> 10) & 0x3F_FFFF) as u32
    }
    /// Number of used elements.
    pub fn element_count(&self) -> usize {
        self.types.iter().filter(|&&t| t != 0).count()
    }

    /// Legacy component nibble for a gen9 format. R10G10B10A2 maps to `Colour` (4 bytes) and
    /// is flagged in `packed_dec3n_mask`.
    fn legacy_nibble(format: u8) -> Option<u64> {
        Some(match format {
            g9_format::R32G32B32A32_FLOAT => 7,
            g9_format::R32G32B32_FLOAT => 6,
            g9_format::R16G16B16A16_FLOAT => 3,
            g9_format::R32G32_TYPELESS => 5,
            g9_format::D3DX_R10G10B10A2 => 9,
            g9_format::R8G8B8A8_UNORM => 9,
            g9_format::R8G8B8A8_UINT => 8,
            g9_format::R16G16_FLOAT => 1,
            _ => return None,
        })
    }

    /// Legacy declaration equivalent to this gen9 declaration (components without a legacy
    /// semantic or with an unknown format are dropped). The type nibbles are derived from the
    /// actual element formats.
    pub fn to_legacy_declaration(&self) -> VertexDeclaration {
        let mut flags = 0u32;
        let mut types = 0u64;
        let mut dec3n = 0u16;
        for (i, &t) in self.types.iter().enumerate() {
            if t == 0 {
                continue;
            }
            let Some(lci) = legacy_component_index(i) else {
                continue;
            };
            let Some(nibble) = Self::legacy_nibble(t) else {
                continue;
            };
            flags |= 1 << lci;
            types |= nibble << (lci * 4);
            if t == g9_format::D3DX_R10G10B10A2 {
                dec3n |= 1 << lci;
            }
        }
        let mut d = VertexDeclaration {
            flags,
            stride: 0,
            unknown_6h: 0,
            count: 0,
            types,
            packed_dec3n_mask: dec3n,
        };
        d.stride = d.computed_stride() as u16;
        d.count = flags.count_ones() as u8;
        d
    }

    /// Re-pack gen9 vertex bytes (`src`, `count` vertices of `src_stride` bytes) into the
    /// interleaved layout of `legacy` (as returned by [`Self::to_legacy_declaration`]).
    pub fn repack_to_legacy(
        &self,
        legacy: &VertexDeclaration,
        src: &[u8],
        src_stride: usize,
        count: usize,
    ) -> Result<Vec<u8>> {
        let dst_stride = legacy.stride as usize;
        let mut out = vec![0u8; dst_stride * count];
        for (i, &t) in self.types.iter().enumerate() {
            if t == 0 {
                continue;
            }
            let Some(lci) = legacy_component_index(i) else {
                continue;
            };
            if (legacy.flags >> lci) & 1 == 0 {
                continue;
            }
            let size = legacy.component_type(lci).size_in_bytes();
            let dst_off = legacy.component_offset(lci);
            let slot_stride = if self.sizes[i] != 0 {
                self.sizes[i] as usize
            } else {
                src_stride
            };
            let src_off = self.offsets[i] as usize;
            for v in 0..count {
                let s = src_off + slot_stride * v;
                let chunk = src.get(s..s + size).ok_or_else(|| {
                    Error::invalid(format!("gen9 vertex element {i} out of range"))
                })?;
                out[v * dst_stride + dst_off..v * dst_stride + dst_off + size]
                    .copy_from_slice(chunk);
            }
        }
        Ok(out)
    }
}

/// Vertex data bytes with their layout (`VertexData`).
#[derive(Clone, Debug, Default)]
pub struct VertexData {
    /// Stride in bytes (from the buffer).
    pub vertex_stride: usize,
    /// Number of vertices.
    pub vertex_count: usize,
    /// Raw vertex bytes (`vertex_count * vertex_stride`).
    pub bytes: Vec<u8>,
}

impl VertexData {
    fn read_at(
        r: &ResourceReader<'_>,
        ptr: u64,
        stride: usize,
        count: usize,
    ) -> Result<Option<Self>> {
        if ptr == 0 {
            return Ok(None);
        }
        let len = stride
            .checked_mul(count)
            .ok_or_else(|| Error::invalid("vertex data size overflow"))?;
        Ok(Some(Self {
            vertex_stride: stride,
            vertex_count: count,
            bytes: r.slice(ptr, len)?.to_vec(),
        }))
    }
}

/// `VertexBuffer` (128 bytes, legacy).
#[derive(Clone, Debug, Default)]
pub struct VertexBuffer {
    /// Virtual function table pointer.
    pub vft: u32,
    /// Unknown at 0x04.
    pub unknown_4h: u32,
    /// Vertex stride.
    pub vertex_stride: u16,
    /// Flags (0 or 1024).
    pub flags: u16,
    /// Unknown at 0x0C.
    pub unknown_ch: u32,
    /// Pointer to vertex data.
    pub data_pointer1: u64,
    /// Vertex count.
    pub vertex_count: u32,
    /// Unknown at 0x1C.
    pub unknown_1ch: u32,
    /// Second pointer to vertex data (usually same data or 0).
    pub data_pointer2: u64,
    /// Unknown at 0x28.
    pub unknown_28h: u64,
    /// Pointer to the [`VertexDeclaration`].
    pub info_pointer: u64,
    /// Vertex declaration.
    pub info: Option<VertexDeclaration>,
    /// Vertex data (from `data_pointer1`, else `data_pointer2`). For gen9 buffers the
    /// data is re-packed into the legacy interleaved layout described by `info`.
    pub data: Option<VertexData>,
    /// Gen9 vertex declaration (`None` for legacy buffers).
    pub g9_info: Option<VertexDeclarationG9>,
    /// The nine unknown words at 0x38..0x80 of the legacy block (normally 0).
    pub unknown_tail: [u64; 9],
}

impl ResRead for VertexBuffer {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        if c.r.gen9 {
            return Self::read_gen9(c);
        }
        let vft = c.u32()?;
        let unknown_4h = c.u32()?;
        let vertex_stride = c.u16()?;
        let flags = c.u16()?;
        let unknown_ch = c.u32()?;
        let data_pointer1 = c.u64()?;
        let vertex_count = c.u32()?;
        let unknown_1ch = c.u32()?;
        let data_pointer2 = c.u64()?;
        let unknown_28h = c.u64()?;
        let info_pointer = c.u64()?;
        let mut unknown_tail = [0u64; 9];
        for u in &mut unknown_tail {
            *u = c.u64()?;
        }
        let info = c.r.read_at::<VertexDeclaration>(info_pointer)?;
        let stride = vertex_stride as usize;
        let count = vertex_count as usize;
        let data = match VertexData::read_at(&c.r, data_pointer1, stride, count)? {
            Some(d) => Some(d),
            None => VertexData::read_at(&c.r, data_pointer2, stride, count)?,
        };
        Ok(Self {
            vft,
            unknown_4h,
            vertex_stride,
            flags,
            unknown_ch,
            data_pointer1,
            vertex_count,
            unknown_1ch,
            data_pointer2,
            unknown_28h,
            info_pointer,
            info,
            data,
            g9_info: None,
            unknown_tail,
        })
    }
}

impl VertexBuffer {
    /// Gen9 layout (64 bytes). Vertex data is converted to the legacy layout so that
    /// [`decode_vertices`] works unchanged.
    fn read_gen9(c: &mut ResCursor<'_>) -> Result<Self> {
        let vft = c.u32()?;
        let unknown_4h = c.u32()?;
        let vertex_count = c.u32()?;
        let vertex_stride = c.u16()?;
        c.skip(2 + 4 + 4); // unknown 0x0E, bind flags, unknown 0x14
        let data_pointer1 = c.u64()?;
        c.skip(8);
        let unknown_28h = c.u64()?;
        c.skip(8); // SRV pointer
        let info_pointer = c.u64()?;
        let g9_info = c.r.read_at::<VertexDeclarationG9>(info_pointer)?;
        let mut info = None;
        let mut data = None;
        if let Some(g9) = &g9_info {
            let decl = g9.to_legacy_declaration();
            let count = vertex_count as usize;
            let src_stride = vertex_stride as usize;
            let len = count
                .checked_mul(src_stride)
                .ok_or_else(|| Error::invalid("vertex data size overflow"))?;
            if data_pointer1 != 0 {
                let src = c.r.slice(data_pointer1, len)?;
                let bytes = g9.repack_to_legacy(&decl, src, src_stride, count)?;
                data = Some(VertexData {
                    vertex_stride: decl.stride as usize,
                    vertex_count: count,
                    bytes,
                });
            }
            info = Some(decl);
        }
        Ok(Self {
            vft,
            unknown_4h,
            vertex_stride,
            flags: 0,
            unknown_ch: 0,
            data_pointer1,
            vertex_count,
            unknown_1ch: 0,
            data_pointer2: data_pointer1,
            unknown_28h,
            info_pointer,
            info,
            data,
            g9_info,
            unknown_tail: [0; 9],
        })
    }
}

/// `IndexBuffer` (96 bytes, legacy): 16-bit triangle list indices.
#[derive(Clone, Debug, Default)]
pub struct IndexBuffer {
    /// Virtual function table pointer.
    pub vft: u32,
    /// Unknown at 0x04.
    pub unknown_4h: u32,
    /// Number of indices.
    pub indices_count: u32,
    /// Unknown at 0x0C.
    pub unknown_ch: u32,
    /// Pointer to the indices.
    pub indices_pointer: u64,
    /// The indices.
    pub indices: Vec<u16>,
    /// The nine unknown words at 0x18..0x60 of the legacy block (normally 0).
    pub unknown_tail: [u64; 9],
}

impl ResRead for IndexBuffer {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        if c.r.gen9 {
            // gen9: 64 bytes; index size u16 at 0x0C, bind flags 0x10, indices pointer 0x18
            let vft = c.u32()?;
            let unknown_4h = c.u32()?;
            let indices_count = c.u32()?;
            let index_size = c.u16()?;
            c.skip(2 + 4 + 4);
            let indices_pointer = c.u64()?;
            c.skip(8 * 5);
            if index_size != 2 {
                return Err(Error::unsupported(format!("gen9 index size {index_size}")));
            }
            let indices = c.r.u16s(indices_pointer, indices_count as usize)?;
            return Ok(Self {
                vft,
                unknown_4h,
                indices_count,
                unknown_ch: 0,
                indices_pointer,
                indices,
                unknown_tail: [0; 9],
            });
        }
        let vft = c.u32()?;
        let unknown_4h = c.u32()?;
        let indices_count = c.u32()?;
        let unknown_ch = c.u32()?;
        let indices_pointer = c.u64()?;
        let mut unknown_tail = [0u64; 9];
        for u in &mut unknown_tail {
            *u = c.u64()?;
        }
        let indices = c.r.u16s(indices_pointer, indices_count as usize)?;
        Ok(Self {
            vft,
            unknown_4h,
            indices_count,
            unknown_ch,
            indices_pointer,
            indices,
            unknown_tail,
        })
    }
}

/// Decoded, renderer-friendly vertex data. Attribute vectors are empty when
/// the declaration does not contain the attribute; otherwise they have one
/// entry per vertex.
#[derive(Clone, Debug, Default)]
pub struct MeshData {
    /// Vertex positions.
    pub positions: Vec<Vec3>,
    /// Vertex normals.
    pub normals: Vec<Vec3>,
    /// Vertex colour 0, RGBA bytes (memory order).
    pub colours0: Vec<[u8; 4]>,
    /// Vertex colour 1, RGBA bytes.
    pub colours1: Vec<[u8; 4]>,
    /// Texture coordinate sets 0..=7.
    pub texcoords: [Vec<Vec2>; 8],
    /// Tangents (xyz + handedness w).
    pub tangents: Vec<Vec4>,
    /// Binormals.
    pub binormals: Vec<Vec4>,
    /// Skinning weights, normalised 0..1.
    pub blend_weights: Vec<Vec4>,
    /// Skinning bone indices (index into the geometry's `bone_ids`, or the skeleton for peds).
    pub blend_indices: Vec<[u8; 4]>,
    /// Triangle list indices (u32).
    pub indices: Vec<u32>,
}

impl MeshData {
    /// Number of vertices.
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }
    /// Texture coordinate set 0.
    pub fn uv0(&self) -> &[Vec2] {
        &self.texcoords[0]
    }
    /// Texture coordinate set 1.
    pub fn uv1(&self) -> &[Vec2] {
        &self.texcoords[1]
    }
    /// Does the mesh have skinning data?
    pub fn is_skinned(&self) -> bool {
        !self.blend_weights.is_empty() && !self.blend_indices.is_empty()
    }
}

#[inline]
fn f32_at(b: &[u8], o: usize) -> f32 {
    f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

#[inline]
fn f16_at(b: &[u8], o: usize) -> f32 {
    f16::from_bits(u16::from_le_bytes([b[o], b[o + 1]])).to_f32()
}

/// Decode one component to a `Vec4` (missing elements are 0). `UByte4` yields
/// raw byte values, `Colour` unsigned-normalised, `RGBA8SNorm` signed-normalised.
/// `b` must contain at least `ty.size_in_bytes()` bytes from offset 0.
pub fn decode_component(ty: VertexComponentType, b: &[u8]) -> Vec4 {
    match ty {
        VertexComponentType::Float => Vec4::new(f32_at(b, 0), 0.0, 0.0, 0.0),
        VertexComponentType::Float2 => Vec4::new(f32_at(b, 0), f32_at(b, 4), 0.0, 0.0),
        VertexComponentType::Float3 => Vec4::new(f32_at(b, 0), f32_at(b, 4), f32_at(b, 8), 0.0),
        VertexComponentType::Float4 => {
            Vec4::new(f32_at(b, 0), f32_at(b, 4), f32_at(b, 8), f32_at(b, 12))
        }
        VertexComponentType::Half2 => Vec4::new(f16_at(b, 0), f16_at(b, 2), 0.0, 0.0),
        VertexComponentType::Half4 => {
            Vec4::new(f16_at(b, 0), f16_at(b, 2), f16_at(b, 4), f16_at(b, 6))
        }
        VertexComponentType::Colour => {
            Vec4::new(b[0] as f32, b[1] as f32, b[2] as f32, b[3] as f32) / 255.0
        }
        VertexComponentType::UByte4 => {
            Vec4::new(b[0] as f32, b[1] as f32, b[2] as f32, b[3] as f32)
        }
        VertexComponentType::RGBA8SNorm => Vec4::new(
            (b[0] as i8 as f32 / 127.0).max(-1.0),
            (b[1] as i8 as f32 / 127.0).max(-1.0),
            (b[2] as i8 as f32 / 127.0).max(-1.0),
            (b[3] as i8 as f32 / 127.0).max(-1.0),
        ),
        VertexComponentType::Nothing
        | VertexComponentType::FloatUnk
        | VertexComponentType::Unknown(_) => Vec4::ZERO,
    }
}

/// Decode a packed `R10G10B10A2` value to a signed vector (`x*2-1` per 10-bit channel,
/// `w` is the 2-bit channel divided by 3).
pub fn decode_dec3n(v: u32) -> Vec4 {
    let f = |s: u32| ((v >> s) & 0x3FF) as f32 / 1023.0 * 2.0 - 1.0;
    Vec4::new(f(0), f(10), f(20), (v >> 30) as f32 / 3.0)
}

/// Decode a component to RGBA bytes (colour semantics).
fn decode_rgba8(ty: VertexComponentType, b: &[u8]) -> [u8; 4] {
    match ty {
        VertexComponentType::Colour
        | VertexComponentType::UByte4
        | VertexComponentType::RGBA8SNorm => [b[0], b[1], b[2], b[3]],
        _ => {
            let v = decode_component(ty, b).clamp(Vec4::ZERO, Vec4::ONE) * 255.0 + Vec4::splat(0.5);
            [v.x as u8, v.y as u8, v.z as u8, v.w as u8]
        }
    }
}

/// Decode vertices described by `decl` from `bytes` (`count` vertices of
/// `stride` bytes) into a [`MeshData`]. `indices` are copied to `MeshData::indices`.
///
/// Returns an error if the buffer is too small for `count * stride` or a
/// present component does not fit inside the stride. Components with unknown
/// formats (size 0) are skipped.
pub fn decode_vertices(
    decl: &VertexDeclaration,
    bytes: &[u8],
    stride: usize,
    count: usize,
    indices: &[u16],
) -> Result<MeshData> {
    let needed = stride
        .checked_mul(count)
        .ok_or_else(|| Error::invalid("vertex data size overflow"))?;
    if bytes.len() < needed {
        return Err(Error::Eof {
            offset: 0,
            needed,
            len: bytes.len(),
        });
    }
    let mut mesh = MeshData {
        indices: indices.iter().map(|&i| i as u32).collect(),
        ..Default::default()
    };

    // (semantic index, type, offset) of present, decodable components
    let mut comps: Vec<(usize, VertexComponentType, usize)> = Vec::new();
    let mut off = 0usize;
    for k in 0..16 {
        if (decl.flags >> k) & 1 == 0 {
            continue;
        }
        let ty = decl.component_type(k);
        let size = ty.size_in_bytes();
        if size == 0 {
            continue;
        }
        if off + size > stride {
            return Err(Error::invalid(format!(
                "vertex component {k} ({ty:?}) at offset {off} exceeds stride {stride}"
            )));
        }
        comps.push((k, ty, off));
        off += size;
    }

    for &(k, _, _) in &comps {
        match k {
            0 => mesh.positions.reserve(count),
            1 => mesh.blend_weights.reserve(count),
            2 => mesh.blend_indices.reserve(count),
            3 => mesh.normals.reserve(count),
            4 => mesh.colours0.reserve(count),
            5 => mesh.colours1.reserve(count),
            6..=13 => mesh.texcoords[k - 6].reserve(count),
            14 => mesh.tangents.reserve(count),
            _ => mesh.binormals.reserve(count),
        }
    }

    let mask = decl.packed_dec3n_mask;
    let dc = |k: usize, ty: VertexComponentType, cb: &[u8]| -> Vec4 {
        if (mask >> k) & 1 == 1 && ty.size_in_bytes() == 4 {
            decode_dec3n(u32::from_le_bytes([cb[0], cb[1], cb[2], cb[3]]))
        } else {
            decode_component(ty, cb)
        }
    };
    for v in 0..count {
        let vb = &bytes[v * stride..(v + 1) * stride];
        for &(k, ty, o) in &comps {
            let cb = &vb[o..o + ty.size_in_bytes()];
            match k {
                0 => {
                    let d = dc(k, ty, cb);
                    mesh.positions.push(Vec3::new(d.x, d.y, d.z));
                }
                1 => mesh.blend_weights.push(dc(k, ty, cb)),
                2 => {
                    let d = decode_rgba8(ty, cb);
                    mesh.blend_indices.push(d);
                }
                3 => {
                    let d = dc(k, ty, cb);
                    mesh.normals.push(Vec3::new(d.x, d.y, d.z));
                }
                4 => mesh.colours0.push(decode_rgba8(ty, cb)),
                5 => mesh.colours1.push(decode_rgba8(ty, cb)),
                6..=13 => {
                    let d = dc(k, ty, cb);
                    mesh.texcoords[k - 6].push(Vec2::new(d.x, d.y));
                }
                14 => mesh.tangents.push(dc(k, ty, cb)),
                _ => mesh.binormals.push(dc(k, ty, cb)),
            }
        }
    }
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gtav1_decl(flags: u32) -> VertexDeclaration {
        let mut d = VertexDeclaration {
            flags,
            stride: 0,
            unknown_6h: 0,
            count: 0,
            types: decl_types::GTAV1,
            packed_dec3n_mask: 0,
        };
        d.stride = d.computed_stride() as u16;
        d.count = flags.count_ones() as u8;
        d
    }

    #[test]
    fn declaration_layout() {
        // PNCT: position(float3) normal(float3) colour0(colour) texcoord0(float2)
        let d = gtav1_decl(89);
        assert_eq!(d.stride, 12 + 12 + 4 + 8);
        assert_eq!(d.component_offset(0), 0);
        assert_eq!(d.component_offset(3), 12);
        assert_eq!(d.component_offset(4), 24);
        assert_eq!(d.component_offset(6), 28);
        assert_eq!(d.vertex_type(), VertexType::DEFAULT);
        assert_eq!(d.vertex_type().name(), Some("Default"));
        assert_eq!(d.component_type(14), VertexComponentType::Float4);
        assert_eq!(d.declaration_id(), 0x0509_6006);
    }

    #[test]
    fn component_decoding() {
        let h = |f: f32| f16::from_f32(f).to_bits().to_le_bytes();
        // half2
        let mut b = Vec::new();
        b.extend_from_slice(&h(1.5));
        b.extend_from_slice(&h(-2.0));
        let v = decode_component(VertexComponentType::Half2, &b);
        assert_eq!((v.x, v.y), (1.5, -2.0));
        // half4
        let mut b = Vec::new();
        for f in [0.25, 0.5, 1.0, -1.0] {
            b.extend_from_slice(&h(f));
        }
        assert_eq!(
            decode_component(VertexComponentType::Half4, &b),
            Vec4::new(0.25, 0.5, 1.0, -1.0)
        );
        // snorm
        let v = decode_component(VertexComponentType::RGBA8SNorm, &[127, 0x81, 0, 64]);
        assert_eq!(v.x, 1.0);
        assert_eq!(v.y, -1.0);
        assert!((v.w - 64.0 / 127.0).abs() < 1e-6);
        // colour is normalised, ubyte4 is not
        assert_eq!(
            decode_component(VertexComponentType::Colour, &[255, 0, 51, 255]).z,
            0.2
        );
        assert_eq!(
            decode_component(VertexComponentType::UByte4, &[1, 2, 3, 4]),
            Vec4::new(1.0, 2.0, 3.0, 4.0)
        );
    }

    #[test]
    fn decode_pnct_vertices() {
        let d = gtav1_decl(89);
        let mut w = cw_core::DataWriter::new();
        for i in 0..2u8 {
            w.vec3(Vec3::new(i as f32, 1.0, 2.0));
            w.vec3(Vec3::new(0.0, 0.0, 1.0));
            w.bytes(&[10 + i, 20, 30, 255]);
            w.f32(0.5 * i as f32);
            w.f32(1.0);
        }
        let m = decode_vertices(&d, &w.buf, d.stride as usize, 2, &[0, 1, 0]).unwrap();
        assert_eq!(
            m.positions,
            vec![Vec3::new(0.0, 1.0, 2.0), Vec3::new(1.0, 1.0, 2.0)]
        );
        assert_eq!(m.normals[1], Vec3::Z);
        assert_eq!(m.colours0, vec![[10, 20, 30, 255], [11, 20, 30, 255]]);
        assert_eq!(m.uv0(), &[Vec2::new(0.0, 1.0), Vec2::new(0.5, 1.0)]);
        assert!(m.uv1().is_empty() && m.tangents.is_empty() && !m.is_skinned());
        assert_eq!(m.indices, vec![0, 1, 0]);
    }

    #[test]
    fn decode_cloth_vertices_gtav2() {
        // GTAV2: position float3, normal RGBA8SNorm, colour0, colour1, texcoord0 half2, tangent half4
        let d = VertexDeclaration {
            flags: 1 | 8 | 16 | 32 | 64 | (1 << 14),
            stride: 12 + 4 + 4 + 4 + 4 + 8,
            unknown_6h: 0,
            count: 6,
            types: decl_types::GTAV2,
            packed_dec3n_mask: 0,
        };
        assert_eq!(d.computed_stride(), d.stride as usize);
        let mut w = cw_core::DataWriter::new();
        w.vec3(Vec3::new(1.0, 2.0, 3.0));
        w.bytes(&[0, 127, 0, 0]);
        w.bytes(&[1, 2, 3, 4]);
        w.bytes(&[5, 6, 7, 8]);
        w.u16(f16::from_f32(0.5).to_bits());
        w.u16(f16::from_f32(0.25).to_bits());
        for f in [1.0, 0.0, 0.0, 1.0] {
            w.u16(f16::from_f32(f).to_bits());
        }
        let m = decode_vertices(&d, &w.buf, d.stride as usize, 1, &[]).unwrap();
        assert_eq!(m.positions[0], Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(m.normals[0], Vec3::Y);
        assert_eq!(m.colours1[0], [5, 6, 7, 8]);
        assert_eq!(m.uv0()[0], Vec2::new(0.5, 0.25));
        assert_eq!(m.tangents[0], Vec4::new(1.0, 0.0, 0.0, 1.0));
    }

    #[test]
    fn decode_skinned_and_errors() {
        // P B B N: position, weights (colour), indices (colour), normal
        let d = gtav1_decl(1 | 2 | 4 | 8);
        let mut w = cw_core::DataWriter::new();
        w.vec3(Vec3::ZERO);
        w.bytes(&[255, 0, 0, 0]);
        w.bytes(&[3, 0, 0, 0]);
        w.vec3(Vec3::X);
        let m = decode_vertices(&d, &w.buf, d.stride as usize, 1, &[]).unwrap();
        assert_eq!(m.blend_weights[0], Vec4::new(1.0, 0.0, 0.0, 0.0));
        assert_eq!(m.blend_indices[0], [3, 0, 0, 0]);
        assert!(m.is_skinned());
        // truncated buffer
        assert!(decode_vertices(&d, &w.buf[..10], d.stride as usize, 1, &[]).is_err());
        // stride too small
        assert!(decode_vertices(&d, &w.buf, 8, 1, &[]).is_err());
    }

    #[test]
    fn gen9_declaration_conversion_and_dec3n() {
        let mut g9 = VertexDeclarationG9::default();
        // slot 0 position f32x3 @0, slot 4 normal R10G10B10A2 @12, slot 24 colour @16, stride 20
        for (slot, off, fmt) in [
            (0usize, 0u32, g9_format::R32G32B32_FLOAT),
            (4, 12, g9_format::D3DX_R10G10B10A2),
            (24, 16, g9_format::R8G8B8A8_UNORM),
        ] {
            g9.offsets[slot] = off;
            g9.sizes[slot] = 20;
            g9.types[slot] = fmt;
        }
        g9.data = 20 << 2;
        assert_eq!(g9.vertex_size(), 20);
        assert_eq!(g9.element_count(), 3);
        let d = g9.to_legacy_declaration();
        assert_eq!(d.flags, 1 | 8 | 16);
        assert_eq!(d.stride, 20);
        assert_eq!(d.packed_dec3n_mask, 8);
        let mut w = cw_core::DataWriter::new();
        w.vec3(Vec3::new(1.0, 2.0, 3.0));
        w.u32(1023 | (512 << 10)); // x=1, y~0, z=-1
        w.bytes(&[9, 8, 7, 6]);
        let bytes = g9.repack_to_legacy(&d, &w.buf, 20, 1).unwrap();
        let m = decode_vertices(&d, &bytes, d.stride as usize, 1, &[0]).unwrap();
        assert_eq!(m.positions[0], Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(m.normals[0].x, 1.0);
        assert!(m.normals[0].y.abs() < 0.01);
        assert_eq!(m.normals[0].z, -1.0);
        assert_eq!(m.colours0[0], [9, 8, 7, 6]);
        assert!(g9.repack_to_legacy(&d, &w.buf[..10], 20, 1).is_err());
    }
}
