//! Gen9 (Enhanced) vertex declarations, vertex buffers and index buffers: the writing side of
//! `VertexDeclarationG9`, `VertexBuffer` and `IndexBuffer` in CodeWalker's `Drawable.cs`
//! (`FromLegacyDeclaration`, `InitGen9DataFromVertexData`, `EnsureGen9`).

use cw_core::{Error, Result};

use crate::builder::{BlockId, BlockWriter, ResourceBuilder, Segment};
use crate::gen9::{add_buffer_srv, write_srv};
use crate::vertex::{
    IndexBuffer, VertexBuffer, VertexComponentType, VertexDeclaration, VertexDeclarationG9,
    decl_types, decode_dec3n, g9_format, legacy_component_index,
};

/// `GetGen9ComponentTypeGTAV1` / `GetGen9ComponentType`: gen9 element format of the legacy
/// component `lci`. Components flagged in `packed` hold `R10G10B10A2` data (read from gen9).
fn gen9_component_type(lci: usize, types: u64, packed: u16) -> u8 {
    if (packed >> lci) & 1 == 1 {
        return g9_format::D3DX_R10G10B10A2;
    }
    if types == decl_types::GTAV1 {
        return match lci {
            0 | 3 => g9_format::R32G32B32_FLOAT,
            1 | 4 | 5 => g9_format::R8G8B8A8_UNORM,
            2 => g9_format::R8G8B8A8_UINT,
            6..=13 => g9_format::R32G32_TYPELESS,
            _ => g9_format::R32G32B32A32_FLOAT,
        };
    }
    match lci {
        1 => return g9_format::R8G8B8A8_UNORM,
        2 => return g9_format::R8G8B8A8_UINT,
        _ => {}
    }
    match VertexComponentType::from_nibble(((types >> (lci * 4)) & 0xF) as u8) {
        VertexComponentType::Half2 => g9_format::R16G16_FLOAT,
        VertexComponentType::Half4 => g9_format::R16G16B16A16_FLOAT,
        VertexComponentType::Float2 => g9_format::R32G32_TYPELESS,
        VertexComponentType::Float3 => g9_format::R32G32B32_FLOAT,
        VertexComponentType::Float4 => g9_format::R32G32B32A32_FLOAT,
        VertexComponentType::UByte4 => g9_format::R8G8B8A8_UINT,
        VertexComponentType::Colour | VertexComponentType::RGBA8SNorm => g9_format::R8G8B8A8_UNORM,
        _ => g9_format::NONE,
    }
}

impl VertexDeclarationG9 {
    /// `VertexDeclarationG9.FromLegacyDeclaration`.
    pub fn from_legacy_declaration(vd: &VertexDeclaration) -> Self {
        let stride = vd.stride as u8;
        let mut d = Self::default();
        let mut offset = 0u32;
        for i in 0..52 {
            d.offsets[i] = offset;
            let Some(lci) = legacy_component_index(i) else {
                continue;
            };
            if (vd.flags >> lci) & 1 == 0 {
                continue;
            }
            offset += vd.component_type(lci).size_in_bytes() as u32;
            d.sizes[i] = stride;
            d.types[i] = gen9_component_type(lci, vd.types, vd.packed_dec3n_mask);
        }
        d.data = (stride as u64) << 2;
        d
    }

    /// Re-interleave legacy vertex bytes into this gen9 layout (`InitGen9DataFromVertexData`).
    pub fn repack_from_legacy(
        &self,
        legacy: &VertexDeclaration,
        src: &[u8],
        count: usize,
    ) -> Result<Vec<u8>> {
        let src_stride = legacy.stride as usize;
        let mut out = vec![0u8; src.len().max(src_stride * count)];
        let dst_stride = self.vertex_size() as usize;
        if dst_stride != src_stride {
            return Err(Error::invalid(
                "gen9 vertex stride differs from the legacy stride",
            ));
        }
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
            let src_off = legacy.component_offset(lci);
            let dst_off = self.offsets[i] as usize;
            let slot_stride = self.sizes[i] as usize;
            for v in 0..count {
                let s = src_off + src_stride * v;
                let d = dst_off + slot_stride * v;
                let chunk = src
                    .get(s..s + size)
                    .ok_or_else(|| Error::invalid(format!("vertex element {lci} out of range")))?;
                out.get_mut(d..d + size)
                    .ok_or_else(|| Error::invalid("gen9 vertex element out of range"))?
                    .copy_from_slice(chunk);
            }
        }
        Ok(out)
    }

    /// Write the 320 byte block.
    pub(crate) fn write_block(&self, w: &mut BlockWriter) {
        for o in &self.offsets {
            w.u32(*o);
        }
        w.bytes(&self.sizes);
        w.bytes(&self.types);
        w.u64(self.data);
    }
}

impl VertexBuffer {
    /// Add the 64 byte gen9 vertex buffer block with its declaration, SRV and re-interleaved
    /// vertex data. Returns the buffer block and the vertex data block.
    pub fn write_blocks_gen9(&self, b: &mut ResourceBuilder) -> Result<(BlockId, Option<BlockId>)> {
        let decl = self
            .info
            .as_ref()
            .ok_or_else(|| Error::invalid("vertex buffer without a vertex declaration"))?;
        let g9 = VertexDeclarationG9::from_legacy_declaration(decl);
        let (count, data) = match &self.data {
            Some(d) => {
                let count = d.vertex_count;
                (count, Some(g9.repack_from_legacy(decl, &d.bytes, count)?))
            }
            None => (0, None),
        };
        let data = match data {
            Some(d) => b.opt_bytes(Segment::System, d),
            None => None,
        };
        let srv = add_buffer_srv(b);
        let mut dw = BlockWriter::with_capacity(320);
        g9.write_block(&mut dw);
        let info = b.add(Segment::System, dw);

        let mut w = BlockWriter::with_capacity(64);
        w.u32(1080153080);
        w.u32(1);
        w.u32(count as u32);
        w.u16(decl.stride);
        w.u16(0);
        w.u32(0x0058_0409);
        w.u32(0);
        w.ptr(data);
        w.u64(0);
        w.u64(0);
        w.ptr(Some(srv));
        w.ptr(Some(info));
        w.expect_len(64, "gen9 VertexBuffer")?;
        Ok((b.add(Segment::System, w), data))
    }
}

impl IndexBuffer {
    /// Add the 64 byte gen9 index buffer block, its SRV and the 16 bit indices.
    pub fn write_block_gen9(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let data = b.add_u16s(&self.indices);
        let srv = add_buffer_srv(b);
        let mut w = BlockWriter::with_capacity(64);
        w.u32(1080152408);
        w.u32(1);
        w.u32(self.indices.len() as u32);
        w.u16(2);
        w.u16(0);
        w.u32(0x0058_020a);
        w.u32(0);
        w.ptr(data);
        w.u64(0);
        w.u64(0);
        w.ptr(Some(srv));
        w.u64(0);
        w.expect_len(64, "gen9 IndexBuffer")?;
        Ok(b.add(Segment::System, w))
    }
}

impl VertexBuffer {
    /// Convert packed `R10G10B10A2` components (flagged in the declaration's
    /// `packed_dec3n_mask`, found in gen9 buffers) to plain floats so the legacy XML layout can
    /// describe them: the normal becomes `Float3`, the tangent `Float4`.
    pub fn expand_packed_components(&mut self) {
        let (Some(decl), Some(data)) = (self.info, self.data.as_mut()) else {
            return;
        };
        if decl.packed_dec3n_mask == 0 {
            return;
        }
        let mut nd = decl;
        nd.packed_dec3n_mask = 0;
        for lci in 0..16 {
            if (decl.packed_dec3n_mask >> lci) & 1 == 1 {
                let nib = if lci == 14 { 7u64 } else { 6u64 };
                nd.types = (nd.types & !(0xFu64 << (lci * 4))) | (nib << (lci * 4));
            }
        }
        nd.update_count_and_stride();
        let count = data.vertex_count;
        let mut out = vec![0u8; count * nd.stride as usize];
        for v in 0..count {
            for lci in 0..16usize {
                if (decl.flags >> lci) & 1 == 0 {
                    continue;
                }
                let so = v * decl.stride as usize + decl.component_offset(lci);
                let dofs = v * nd.stride as usize + nd.component_offset(lci);
                let ssz = decl.component_type(lci).size_in_bytes();
                let dsz = nd.component_type(lci).size_in_bytes();
                let Some(src) = data.bytes.get(so..so + ssz) else {
                    continue;
                };
                if (decl.packed_dec3n_mask >> lci) & 1 == 1 {
                    let f = decode_dec3n(u32::from_le_bytes([src[0], src[1], src[2], src[3]]));
                    let vals = [f.x, f.y, f.z, f.w];
                    for k in 0..dsz / 4 {
                        out[dofs + k * 4..dofs + k * 4 + 4].copy_from_slice(&vals[k].to_le_bytes());
                    }
                } else {
                    out[dofs..dofs + dsz.min(ssz)].copy_from_slice(&src[..dsz.min(ssz)]);
                }
            }
        }
        data.bytes = out;
        data.vertex_stride = nd.stride as usize;
        self.vertex_stride = nd.stride;
        self.info = Some(nd);
    }
}

/// Write an SRV block (used by tests).
#[allow(dead_code)]
pub(crate) fn srv_bytes(dimension: u16) -> Vec<u8> {
    let mut w = BlockWriter::new();
    write_srv(
        &mut w,
        &crate::texture::ShaderResourceViewG9 {
            dimension,
            ..Default::default()
        },
    );
    w.data().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_to_gen9_declaration_roundtrip() {
        // P N C0 T0 (flags 0b1001001 = 1 + 8 + 16 + 64 = 89)
        let mut vd = VertexDeclaration {
            flags: 89,
            types: decl_types::GTAV1,
            ..Default::default()
        };
        vd.update_count_and_stride();
        assert_eq!(vd.stride, 12 + 12 + 4 + 8);
        let g9 = VertexDeclarationG9::from_legacy_declaration(&vd);
        assert_eq!(g9.vertex_size(), 36);
        assert_eq!(g9.element_count(), 4);
        // slot order: position 0, normal 4, colour 24, texcoord 28
        assert_eq!(g9.offsets[0], 0);
        assert_eq!(g9.offsets[4], 12);
        assert_eq!(g9.offsets[24], 24);
        assert_eq!(g9.offsets[28], 28);
        let legacy2 = g9.to_legacy_declaration();
        assert_eq!(legacy2.flags, 89);
        // bytes survive repacking in both directions
        let bytes: Vec<u8> = (0..72u8).collect();
        let packed = g9.repack_from_legacy(&vd, &bytes, 2).unwrap();
        let back = g9.repack_to_legacy(&legacy2, &packed, 36, 2).unwrap();
        assert_eq!(back, bytes);
    }
}
