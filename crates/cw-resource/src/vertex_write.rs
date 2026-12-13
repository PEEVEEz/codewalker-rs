//! Writing vertex declarations, vertex buffers and index buffers (the `Write` /
//! `GetReferences` side of `VertexDeclaration`, `VertexBuffer`, `IndexBuffer` and `VertexData` in
//! CodeWalker's `Drawable.cs`), plus the textual vertex component access used by the XML format
//! (`VertexData.GetString` / `SetString`).
//!
//! Like CodeWalker, the vertex and index data blocks are placed in the *system* segment.

use cw_core::glam::Vec4;
use cw_core::{Error, Result};
use half::f16;

use crate::builder::{BlockId, BlockWriter, ResWrite, ResourceBuilder, Segment};
use crate::vertex::{IndexBuffer, VertexBuffer, VertexComponentType, VertexDeclaration};
use crate::xml::{f32_str, parse_f32};

/// `VFT` of a `VertexBuffer` created from XML.
pub const VERTEX_BUFFER_VFT: u32 = 1080153080;
/// `VFT` of an `IndexBuffer` created from XML.
pub const INDEX_BUFFER_VFT: u32 = 1080152408;

impl VertexDeclaration {
    /// `VertexDeclaration.UpdateCountAndStride`: recompute [`Self::count`] and [`Self::stride`]
    /// from the flags and component types.
    pub fn update_count_and_stride(&mut self) {
        let mut cnt = 0u32;
        let mut stride = 0usize;
        for k in 0..16 {
            if (self.flags >> k) & 1 == 1 {
                stride += self.component_type(k).size_in_bytes();
                cnt += 1;
            }
        }
        self.count = cnt as u8;
        self.stride = stride as u16;
    }
}

impl ResWrite for VertexDeclaration {
    /// `VertexDeclaration.Write` (16 bytes).
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.u32(self.flags);
        w.u16(self.stride);
        w.u8(self.unknown_6h);
        w.u8(self.count);
        w.u64(self.types);
        Ok(())
    }
}

/// Blocks added for one [`VertexBuffer`].
#[derive(Clone, Copy, Debug)]
pub struct VertexBufferBlocks {
    /// The 128 byte `VertexBuffer` block.
    pub buffer: BlockId,
    /// The vertex data block (what `DrawableGeometry.VertexData` points to), if any.
    pub data: Option<BlockId>,
}

impl VertexBuffer {
    /// Add the vertex buffer block with its declaration and vertex data blocks
    /// (`VertexBuffer.Write` + `GetReferences`).
    ///
    /// `Data1` / `Data2` of CodeWalker share one block here: the parser keeps a single
    /// [`VertexBuffer::data`] and remembers in `data_pointer1/2` which of the two pointers were
    /// set (both are written when neither was, e.g. for buffers created from XML).
    pub fn write_blocks(&self, b: &mut ResourceBuilder) -> Result<VertexBufferBlocks> {
        if b.gen9 {
            let (buffer, data) = self.write_blocks_gen9(b)?;
            return Ok(VertexBufferBlocks { buffer, data });
        }
        if self.g9_info.is_some() {
            return Err(Error::unsupported("writing gen9 vertex buffers as legacy"));
        }
        let data = match &self.data {
            Some(d) => b.opt_bytes(Segment::System, d.bytes.clone()),
            None => None,
        };
        let info = match &self.info {
            Some(i) => Some(b.add_block(i)?),
            None => None,
        };
        let has1 = self.data_pointer1 != 0 || self.data_pointer2 == 0;
        let has2 = self.data_pointer2 != 0 || self.data_pointer1 == 0;
        let vertex_count = self.data.as_ref().map(|d| d.vertex_count).unwrap_or(0);

        let mut w = BlockWriter::with_capacity(128);
        w.u32(self.vft);
        w.u32(self.unknown_4h);
        w.u16(self.vertex_stride);
        w.u16(self.flags);
        w.u32(self.unknown_ch);
        w.ptr(if has1 { data } else { None });
        w.u32(vertex_count as u32);
        w.u32(self.unknown_1ch);
        w.ptr(if has2 { data } else { None });
        w.u64(self.unknown_28h);
        w.ptr(info);
        for u in &self.unknown_tail {
            w.u64(*u);
        }
        w.expect_len(128, "VertexBuffer")?;
        let buffer = b.add(Segment::System, w);
        Ok(VertexBufferBlocks { buffer, data })
    }
}

impl IndexBuffer {
    /// Add the index buffer block and its index data (`IndexBuffer.Write` + `GetReferences`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        if b.gen9 {
            return self.write_block_gen9(b);
        }
        let data = b.add_u16s(&self.indices);
        let mut w = BlockWriter::with_capacity(96);
        w.u32(self.vft);
        w.u32(self.unknown_4h);
        w.u32(self.indices.len() as u32);
        w.u32(self.unknown_ch);
        w.ptr(data);
        for u in &self.unknown_tail {
            w.u64(*u);
        }
        w.expect_len(96, "IndexBuffer")?;
        Ok(b.add(Segment::System, w))
    }
}

// ---------------------------------------------------------------------------------------------
// Textual component access (VertexData.GetString / SetString)
// ---------------------------------------------------------------------------------------------

fn rd4(bytes: &[u8], o: usize) -> Option<[u8; 4]> {
    bytes.get(o..o + 4).map(|s| [s[0], s[1], s[2], s[3]])
}

/// Text of component `c` of vertex `v` (`VertexData.GetString`): the component values joined with
/// `d`. Empty for components without a known format. Out of range data reads as zero.
pub fn vertex_component_string(
    decl: &VertexDeclaration,
    bytes: &[u8],
    v: usize,
    c: usize,
    d: &str,
) -> String {
    let ty = decl.component_type(c);
    let o = v * decl.stride as usize + decl.component_offset(c);
    let size = ty.size_in_bytes();
    let chunk = bytes.get(o..o + size).filter(|_| size > 0);
    let f32s = |n: usize| -> Vec<f32> {
        (0..n)
            .map(|i| {
                chunk
                    .and_then(|ch| rd4(ch, i * 4))
                    .map(f32::from_le_bytes)
                    .unwrap_or(0.0)
            })
            .collect()
    };
    let join = |vals: Vec<String>| vals.join(d);
    match ty {
        VertexComponentType::Float => join(f32s(1).into_iter().map(f32_str).collect()),
        VertexComponentType::Float2 => join(f32s(2).into_iter().map(f32_str).collect()),
        VertexComponentType::Float3 => join(f32s(3).into_iter().map(f32_str).collect()),
        VertexComponentType::Float4 => join(f32s(4).into_iter().map(f32_str).collect()),
        VertexComponentType::RGBA8SNorm => join(
            (0..4)
                .map(|i| {
                    let x = chunk.map(|ch| ch[i]).unwrap_or(0);
                    f32_str(x as i8 as f32 / 127.0)
                })
                .collect(),
        ),
        VertexComponentType::Half2 | VertexComponentType::Half4 => {
            let n = if ty == VertexComponentType::Half2 {
                2
            } else {
                4
            };
            join(
                (0..n)
                    .map(|i| {
                        let h = chunk
                            .map(|ch| u16::from_le_bytes([ch[i * 2], ch[i * 2 + 1]]))
                            .unwrap_or(0);
                        f32_str(f16::from_bits(h).to_f32())
                    })
                    .collect(),
            )
        }
        VertexComponentType::Colour | VertexComponentType::UByte4 => {
            // SharpDX Color: out of range reads give Color.Black (Colour) / zero (UByte4)
            let rgba = chunk.map(|ch| [ch[0], ch[1], ch[2], ch[3]]).unwrap_or(
                if ty == VertexComponentType::Colour {
                    [0, 0, 0, 255]
                } else {
                    [0; 4]
                },
            );
            join(rgba.iter().map(|x| x.to_string()).collect())
        }
        _ => String::new(),
    }
}

/// Set component `c` of vertex `v` from the tokens `strs[*sind..]` (`VertexData.SetString`),
/// advancing `sind` by the component's token count. Not enough tokens: nothing is written.
pub fn set_vertex_component(
    decl: &VertexDeclaration,
    bytes: &mut [u8],
    v: usize,
    c: usize,
    strs: &[&str],
    sind: &mut usize,
) {
    let ty = decl.component_type(c);
    let cc = ty.component_count();
    if *sind + cc > strs.len() {
        return;
    }
    let toks = &strs[*sind..*sind + cc];
    let f = |i: usize| parse_f32(toks[i].trim());
    let by = |i: usize| toks[i].trim().parse::<u8>().unwrap_or(0);
    let o = v * decl.stride as usize + decl.component_offset(c);
    let size = ty.size_in_bytes();
    if size > 0 && o + size <= bytes.len() {
        let dst = &mut bytes[o..o + size];
        match ty {
            VertexComponentType::Float
            | VertexComponentType::Float2
            | VertexComponentType::Float3
            | VertexComponentType::Float4 => {
                for i in 0..cc {
                    dst[i * 4..i * 4 + 4].copy_from_slice(&f(i).to_le_bytes());
                }
            }
            VertexComponentType::RGBA8SNorm => {
                for (i, d) in dst.iter_mut().enumerate().take(4) {
                    // (byte)Math.Max(-127f, Math.Min(val * 127f, 127f)) (unchecked, wraps)
                    let x = (f(i) * 127.0).clamp(-127.0, 127.0);
                    *d = (x as i32) as u8;
                }
            }
            VertexComponentType::Half2 | VertexComponentType::Half4 => {
                for i in 0..cc {
                    dst[i * 2..i * 2 + 2]
                        .copy_from_slice(&f16::from_f32(f(i)).to_bits().to_le_bytes());
                }
            }
            VertexComponentType::Colour | VertexComponentType::UByte4 => {
                for (i, d) in dst.iter_mut().enumerate().take(4) {
                    *d = by(i);
                }
            }
            _ => {}
        }
    }
    *sind += cc;
}

/// All four components of a `Vec4` helper for tests and tools: decode a component as floats.
pub fn vertex_component_vec4(decl: &VertexDeclaration, bytes: &[u8], v: usize, c: usize) -> Vec4 {
    let ty = decl.component_type(c);
    let o = v * decl.stride as usize + decl.component_offset(c);
    match bytes.get(o..o + ty.size_in_bytes()) {
        Some(ch) if ty.size_in_bytes() > 0 => crate::vertex::decode_component(ty, ch),
        _ => Vec4::ZERO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vertex::{VertexData, decl_types};

    fn decl(flags: u32) -> VertexDeclaration {
        let mut d = VertexDeclaration {
            flags,
            types: decl_types::GTAV1,
            ..Default::default()
        };
        d.update_count_and_stride();
        d
    }

    #[test]
    fn declaration_counts() {
        let d = decl(89);
        assert_eq!(d.stride, 12 + 12 + 4 + 8);
        assert_eq!(d.count, 4);
    }

    #[test]
    fn string_roundtrip() {
        let d = decl(89);
        let mut bytes = vec![0u8; d.stride as usize * 2];
        let toks = "1.5 -2 3 0 1 0 255 128 0 255 0.25 0.75";
        let strs: Vec<&str> = toks.split(' ').collect();
        let mut sind = 0;
        for k in 0..16 {
            if (d.flags >> k) & 1 == 1 {
                set_vertex_component(&d, &mut bytes, 1, k, &strs, &mut sind);
            }
        }
        assert_eq!(sind, 12);
        let mut row = String::new();
        for k in 0..16 {
            if (d.flags >> k) & 1 == 1 {
                if !row.is_empty() {
                    row.push_str("   ");
                }
                row.push_str(&vertex_component_string(&d, &bytes, 1, k, " "));
            }
        }
        assert_eq!(row, "1.5 -2 3   0 1 0   255 128 0 255   0.25 0.75");
    }

    #[test]
    fn snorm_and_half() {
        let mut d = VertexDeclaration {
            flags: 0b11,
            types: 0xA1,
            ..Default::default()
        };
        d.update_count_and_stride();
        assert_eq!(d.stride, 8);
        let mut bytes = vec![0u8; 8];
        let strs = ["0.5", "-2", "1", "0", "-1", "1"];
        let mut sind = 0;
        // semantic 0 = Half2 (nibble 1), semantic 1 = RGBA8SNorm (nibble 10)
        set_vertex_component(&d, &mut bytes, 0, 0, &strs, &mut sind);
        assert_eq!(sind, 2);
        set_vertex_component(&d, &mut bytes, 0, 1, &["1", "0", "-1", "0.5"], &mut 0);
        assert_eq!(bytes[4], 127);
        assert_eq!(bytes[6] as i8, -127);
        assert_eq!(
            vertex_component_string(&d, &bytes, 0, 0, ", "),
            "0.5, -2".to_string()
        );
    }

    #[test]
    fn buffers_write() {
        let mut b = ResourceBuilder::new();
        let vb = VertexBuffer {
            vft: VERTEX_BUFFER_VFT,
            unknown_4h: 1,
            vertex_stride: 8,
            info: Some(decl(0b11)),
            data: Some(VertexData {
                vertex_stride: 8,
                vertex_count: 2,
                bytes: vec![1; 16],
            }),
            ..Default::default()
        };
        let blocks = vb.write_blocks(&mut b).unwrap();
        assert!(blocks.data.is_some());
        let ib = IndexBuffer {
            vft: INDEX_BUFFER_VFT,
            unknown_4h: 1,
            indices: vec![0, 1, 0],
            ..Default::default()
        };
        ib.write_block(&mut b).unwrap();
        assert!(b.len() >= 5);
    }
}
