//! Writing shader groups, shader effects and their parameter blocks (the `Write` /
//! `GetReferences` / `GetParts` side of `ShaderGroup`, `ShaderFX` and `ShaderParametersBlock` in
//! CodeWalker's `Drawable.cs`). Legacy layouts only.

use std::collections::HashMap;

use cw_core::glam::Vec4;
use cw_core::{Error, Result};

use crate::builder::{BlockId, BlockWriter, ResourceBuilder, Segment};
use crate::shader::{ShaderFx, ShaderGroup, ShaderParamValue, ShaderParametersBlock, TextureRef};
use crate::texture::{TextureBase, TextureDictionary};

/// `VFT` of a `ShaderGroup` created from XML.
pub const SHADER_GROUP_VFT: u32 = 1080113136;

/// State shared while writing the shaders of one shader group: which texture blocks belong to
/// the embedded texture dictionary (shader parameters reference those blocks directly, like
/// CodeWalker's shared `TextureBase` objects) and the external `TextureBase` blocks already added.
#[derive(Clone, Debug, Default)]
pub struct ShaderWriteCtx {
    /// Name hash -> block of the embedded dictionary texture.
    pub dict_textures: HashMap<u32, BlockId>,
    /// Source pointer -> block of an external texture reference.
    ext_textures: HashMap<u64, BlockId>,
    /// Gen9: name hash -> `TextureDimensionG9` of the embedded dictionary textures.
    pub dict_dims: HashMap<u32, u8>,
}

impl ShaderWriteCtx {
    /// Block of the `TextureBase` for a shader parameter texture.
    fn texture_block(&mut self, b: &mut ResourceBuilder, t: &TextureRef) -> Result<BlockId> {
        if t.name_hash.0 != 0
            && let Some(id) = self.dict_textures.get(&t.name_hash.0)
        {
            return Ok(*id);
        }
        if t.pointer != 0
            && let Some(id) = self.ext_textures.get(&t.pointer)
        {
            return Ok(*id);
        }
        let mut base = match &t.base {
            Some(base) => (**base).clone(),
            None => TextureBase {
                usage_data: t.usage_data,
                ..Default::default()
            },
        };
        base.name = t.name.clone();
        base.name_hash = t.name_hash.0;
        let id = b.add_block(&base)?;
        if t.pointer != 0 {
            self.ext_textures.insert(t.pointer, id);
        }
        Ok(id)
    }
}

impl ShaderParametersBlock {
    /// `ShaderParametersBlock.BaseSize`: 32 + all parameter headers and vector data + hashes.
    pub fn base_size(&self) -> u64 {
        let mut offset = 32u64;
        for p in &self.parameters {
            offset += 16 + 16 * p.data_type as u64;
        }
        offset + self.parameters.len() as u64 * 4
    }

    /// `ShaderParametersBlock.ParametersSize` (`ShaderFX.ParameterSize`).
    pub fn parameters_size(&self) -> u16 {
        let mut size = (self.parameters.len() * 16) as u16;
        for p in &self.parameters {
            size = size.wrapping_add(16 * p.data_type as u16);
        }
        size
    }

    /// `ShaderParametersBlock.ParametersDataSize` (`ShaderFX.ParameterDataSize`): the base size
    /// rounded up to 16.
    pub fn parameters_data_size(&self) -> u16 {
        let size = self.base_size();
        (size + (16 - size % 16) % 16) as u16
    }

    /// `ShaderParametersBlock.TextureParamsCount`.
    pub fn texture_params_count(&self) -> u8 {
        self.parameters.iter().filter(|p| p.data_type == 0).count() as u8
    }

    /// Add the block (`ShaderParametersBlock.Write` + `GetParts`): parameter headers, the vector
    /// data, the name hashes and the trailing zero padding, all in one system block.
    pub fn write_block(
        &self,
        b: &mut ResourceBuilder,
        ctx: &mut ShaderWriteCtx,
    ) -> Result<BlockId> {
        if b.gen9 || !self.g9_buffer_ptrs.is_empty() {
            // TODO(gen9): constant buffer layout from the shader's ShaderParamInfosG9.
            return Err(Error::unsupported("writing gen9 shader parameters"));
        }
        let n = self.parameters.len();
        let id = b.reserve(Segment::System);
        let mut w = BlockWriter::with_capacity(
            self.base_size() as usize + 4 * self.parameters_data_size() as usize,
        );
        let mut voff = (n * 16) as u64;
        for p in &self.parameters {
            w.u8(p.data_type);
            w.u8(p.unknown_1h);
            w.u16(p.unknown_2h);
            w.u32(p.unknown_4h);
            if p.data_type == 0 {
                match &p.data {
                    ShaderParamValue::Texture(t) => {
                        let tb = ctx.texture_block(b, t)?;
                        w.ptr(Some(tb));
                    }
                    _ => w.u64(0),
                }
            } else {
                if matches!(p.data, ShaderParamValue::None) {
                    w.u64(0);
                } else {
                    w.ptr_off(id, voff);
                }
                voff += 16 * p.data_type as u64;
            }
        }
        for p in &self.parameters {
            if p.data_type == 0 {
                continue;
            }
            let mut vals: Vec<Vec4> = match &p.data {
                ShaderParamValue::Vector(v) => vec![*v],
                ShaderParamValue::Array(a) => a.clone(),
                _ => Vec::new(),
            };
            vals.resize(p.data_type as usize, Vec4::ZERO);
            for v in vals {
                w.vec4(v);
            }
        }
        for i in 0..n {
            w.u32(self.hashes.get(i).map(|h| h.0).unwrap_or(0));
        }
        w.zeros(32 + self.parameters_data_size() as usize * 4);
        w.expect_len(
            self.base_size() as usize + self.parameters_data_size() as usize * 4,
            "ShaderParametersBlock",
        )?;
        b.fill(id, w);
        Ok(id)
    }
}

impl ShaderFx {
    /// `true` for the placeholder the parser creates for a null shader pointer.
    fn is_null_placeholder(&self) -> bool {
        self.parameters_pointer == 0
            && self.name.0 == 0
            && self.file_name.0 == 0
            && self.render_bucket_mask == 0
            && self.parameters_list.parameters.is_empty()
    }

    /// Add the shader block (48 bytes) and its parameter block (`ShaderFX.Write`).
    pub fn write_block(
        &self,
        b: &mut ResourceBuilder,
        ctx: &mut ShaderWriteCtx,
    ) -> Result<BlockId> {
        if b.gen9 {
            return self.write_block_gen9(b, ctx);
        }
        let params = if self.parameters_list.parameters.is_empty() && self.parameters_pointer == 0 {
            None
        } else {
            Some(self.parameters_list.write_block(b, ctx)?)
        };
        let mut w = BlockWriter::with_capacity(48);
        w.ptr(params);
        w.u32(self.name.0);
        w.u32(self.unknown_ch);
        w.u8(self.parameters_list.parameters.len() as u8);
        w.u8(self.render_bucket);
        w.u16(self.unknown_12h);
        w.u16(self.parameter_size);
        w.u16(self.parameter_data_size);
        w.u32(self.file_name.0);
        w.u32(self.unknown_1ch);
        w.u32(self.render_bucket_mask);
        w.u16(self.unknown_24h);
        w.u8(self.unknown_26h);
        w.u8(self.texture_parameters_count);
        w.u64(self.unknown_28h);
        w.expect_len(48, "ShaderFX")?;
        Ok(b.add(Segment::System, w))
    }
}

/// Add an embedded texture dictionary (`TextureDictionary.Write` with a null pages-info pointer)
/// and report the block of each texture by name hash.
fn write_embedded_dict(
    d: &TextureDictionary,
    b: &mut ResourceBuilder,
    ctx: &mut ShaderWriteCtx,
) -> Result<BlockId> {
    let hashes = b.add_u32s(&d.hashes);
    let mut ptrs = Vec::with_capacity(d.textures.len());
    for (i, t) in d.textures.iter().enumerate() {
        let id = if b.gen9 {
            ctx.dict_dims.insert(t.name_hash, t.g9_dimension);
            t.write_block_gen9(b)?
        } else {
            t.write_block(b)?
        };
        if let Some(h) = d.hashes.get(i) {
            ctx.dict_textures.entry(*h).or_insert(id);
        }
        if t.name_hash != 0 {
            ctx.dict_textures.entry(t.name_hash).or_insert(id);
        }
        ptrs.push(Some(id));
    }
    let texs = b.add_pointer_array(&ptrs);
    let mut w = BlockWriter::with_capacity(64);
    // `TextureDictionary.EnsureGen9`: FileVFT = 0, FileUnknown = 1
    w.u32(if b.gen9 { 0 } else { d.header.base.vft });
    w.u32(if b.gen9 { 1 } else { d.header.base.unknown });
    w.u64(0);
    w.u32(d.header.unknown_10h);
    w.u32(d.header.unknown_14h);
    w.u32(d.header.unknown_18h);
    w.u32(d.header.unknown_1ch);
    w.list(hashes, d.hashes.len());
    w.list(texs, d.textures.len());
    w.expect_len(64, "TextureDictionary")?;
    Ok(b.add(Segment::System, w))
}

impl ShaderGroup {
    /// Add the shader group block with its texture dictionary and shaders (`ShaderGroup.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut ctx = ShaderWriteCtx::default();
        let dict = match &self.texture_dictionary {
            Some(d) => Some(write_embedded_dict(d, b, &mut ctx)?),
            None => None,
        };
        let mut ptrs = Vec::with_capacity(self.shaders.len());
        for s in &self.shaders {
            if s.is_null_placeholder() {
                ptrs.push(None);
            } else {
                ptrs.push(Some(s.write_block(b, &mut ctx)?));
            }
        }
        let shaders = b.add_pointer_array(&ptrs);
        let mut w = BlockWriter::with_capacity(64);
        // `DrawableBase.EnsureGen9`: the group gets the standard VFT; the blocks size is unused
        w.u32(if b.gen9 { 1080113136 } else { self.vft });
        w.u32(if b.gen9 { 1 } else { self.unknown_4h });
        w.ptr(dict);
        w.ptr(shaders);
        w.u16(self.shaders.len() as u16);
        w.u16(self.shaders.len() as u16);
        w.u32(self.unknown_1ch);
        w.u64(self.unknown_20h);
        w.u64(self.unknown_28h);
        w.u32(if b.gen9 { 0 } else { 64 / 16 });
        w.u32(self.unknown_34h);
        w.u64(self.unknown_38h);
        w.expect_len(64, "ShaderGroup")?;
        Ok(b.add(Segment::System, w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::{build_rsc7, parse_rsc7};
    use crate::reader::ResourceReader;
    use crate::shader::{ShaderParameter, TextureRef};
    use cw_core::MetaHash;

    pub(crate) fn sample_group() -> ShaderGroup {
        let mut params = ShaderParametersBlock::default();
        params.parameters.push(ShaderParameter {
            data_type: 0,
            unknown_1h: 2,
            data: ShaderParamValue::Texture(TextureRef {
                name: "tex_a".into(),
                name_hash: MetaHash(cw_core::joaat_lower("tex_a")),
                ..Default::default()
            }),
            ..Default::default()
        });
        params.parameters.push(ShaderParameter {
            data_type: 1,
            unknown_1h: 160,
            data: ShaderParamValue::Vector(Vec4::new(1.0, 2.0, 3.0, 4.0)),
            ..Default::default()
        });
        params.parameters.push(ShaderParameter {
            data_type: 2,
            unknown_1h: 161,
            data: ShaderParamValue::Array(vec![Vec4::splat(5.0), Vec4::splat(6.0)]),
            ..Default::default()
        });
        params.hashes = vec![MetaHash(11), MetaHash(22), MetaHash(33)];
        let fx = ShaderFx {
            name: MetaHash(0x1234),
            file_name: MetaHash(0x5678),
            render_bucket: 2,
            render_bucket_mask: (1 << 2) | 0xFF00,
            unknown_12h: 32768,
            parameter_size: params.parameters_size(),
            parameter_data_size: params.parameters_data_size(),
            texture_parameters_count: params.texture_params_count(),
            parameters_list: params,
            ..Default::default()
        };
        ShaderGroup {
            vft: SHADER_GROUP_VFT,
            unknown_4h: 1,
            shaders: vec![fx],
            ..Default::default()
        }
    }

    #[test]
    fn shader_group_roundtrip() {
        let g = sample_group();
        let mut b = ResourceBuilder::new();
        let root = g.write_block(&mut b).unwrap();
        let bytes = build_rsc7(b, root, 165).unwrap();
        let raw = parse_rsc7(&bytes).unwrap();
        let r = ResourceReader::new(&raw);
        let g2 = r.root().read::<ShaderGroup>().unwrap();
        assert_eq!(g2.shaders.len(), 1);
        let s = &g2.shaders[0];
        assert_eq!(s.name.0, 0x1234);
        assert_eq!(s.parameter_count, 3);
        assert_eq!(s.parameters_list.hashes.len(), 3);
        assert_eq!(s.parameters_list.hashes[2].0, 33);
        match &s.parameters_list.parameters[1].data {
            ShaderParamValue::Vector(v) => assert_eq!(*v, Vec4::new(1.0, 2.0, 3.0, 4.0)),
            o => panic!("{o:?}"),
        }
        match &s.parameters_list.parameters[2].data {
            ShaderParamValue::Array(a) => assert_eq!(a.len(), 2),
            o => panic!("{o:?}"),
        }
        match &s.parameters_list.parameters[0].data {
            ShaderParamValue::Texture(t) => assert_eq!(t.name, "tex_a"),
            o => panic!("{o:?}"),
        }
        assert_eq!(s.parameter_size, g.shaders[0].parameter_size);
        assert_eq!(g2.shader_group_blocks_size, 4);
    }
}
