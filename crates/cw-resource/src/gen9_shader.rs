//! Writing gen9 (Enhanced) shaders: `ShaderFX.EnsureGen9`, `ShaderFX.Write`,
//! `ShaderParametersBlock.Write` and `ShaderParamInfosG9.Write` of CodeWalker's `Drawable.cs`.
//!
//! The parameter layout of every shader comes from `ShadersGen9Conversion.xml`
//! ([`crate::gen9::shader_conversion`]); legacy parameter names are mapped to the gen9 names.

use std::collections::HashMap;

use cw_core::{Error, MetaHash, Result};

use crate::builder::{BlockId, BlockWriter, ResourceBuilder, Segment};
use crate::gen9::{shader_conversion, write_param_texture};
use crate::shader::{
    ShaderFx, ShaderParamInfoG9, ShaderParamInfosG9, ShaderParamTypeG9, ShaderParamValue,
    TextureRef,
};
use crate::shader_write::ShaderWriteCtx;

/// Default gen9 shader preset (`"meta"`).
const PRESET_META: u32 = 0x6D65_7461;

/// The gen9 layout used to write one shader.
struct Layout {
    infos: Vec<ShaderParamInfoG9>,
    buffer_sizes: Vec<u32>,
    samplers: Vec<u8>,
    legacy_to_g9: HashMap<u32, u32>,
}

fn layout_for(fx: &ShaderFx) -> Result<Layout> {
    if let Some(sc) = shader_conversion(fx.name.0) {
        return Ok(Layout {
            infos: sc.params.clone(),
            buffer_sizes: sc.buffer_sizes.clone(),
            samplers: sc.sampler_values.clone(),
            legacy_to_g9: sc.legacy_to_g9.clone(),
        });
    }
    // a shader that was read from a gen9 file keeps its own layout
    if let Some(infos) = &fx.g9_param_infos {
        let bcnt = infos.num_buffers as usize;
        let ptrs = &fx.parameters_list.g9_buffer_ptrs;
        let sizes = (0..bcnt)
            .map(|i| match (ptrs.get(i), ptrs.get(i + 1)) {
                (Some(a), Some(b)) => b.saturating_sub(*a) as u32,
                _ => 0,
            })
            .collect();
        return Ok(Layout {
            infos: infos.params.clone(),
            buffer_sizes: sizes,
            samplers: vec![0; infos.num_samplers as usize],
            legacy_to_g9: HashMap::new(),
        });
    }
    Err(Error::unsupported(format!(
        "no gen9 conversion data for shader {}",
        fx.name
    )))
}

/// Block of the gen9 `TextureBase` for a shader parameter texture (`ShaderFX.EnsureGen9`).
fn texture_block(b: &mut ResourceBuilder, ctx: &ShaderWriteCtx, t: &TextureRef) -> Result<BlockId> {
    let (dim, usage, flags) = if let Some(&d) = ctx.dict_dims.get(&t.name_hash.0) {
        (d, 0, 0)
    } else if let Some(base) = &t.base {
        (base.g9_dimension, base.usage_data, base.g9_flags)
    } else {
        (0, t.usage_data, 0)
    };
    write_param_texture(b, &t.name, dim, usage, flags)
}

fn put_f32s(buf: &mut [u8], off: usize, v: &[f32]) {
    for (i, f) in v.iter().enumerate() {
        if let Some(d) = buf.get_mut(off + i * 4..off + i * 4 + 4) {
            d.copy_from_slice(&f.to_le_bytes());
        }
    }
}

impl ShaderFx {
    /// Add the 64 byte gen9 shader block with its parameter infos and parameters blocks.
    pub(crate) fn write_block_gen9(
        &self,
        b: &mut ResourceBuilder,
        ctx: &mut ShaderWriteCtx,
    ) -> Result<BlockId> {
        let lay = layout_for(self)?;
        let (mut tc, mut uc, mut sc) = (0usize, 0usize, 0usize);
        for p in &lay.infos {
            match p.param_type() {
                ShaderParamTypeG9::Texture => tc += 1,
                ShaderParamTypeG9::Unknown => uc += 1,
                ShaderParamTypeG9::Sampler => sc += 1,
                ShaderParamTypeG9::CBuffer => {}
            }
        }
        let mult = 12usize;
        let bcnt = lay.buffer_sizes.len();
        let bs: usize = lay.buffer_sizes.iter().map(|s| *s as usize).sum();
        let ptrs_len = bcnt * 8 * mult;
        let buf_len = bs * mult;
        let tex_len = tc * 8 * mult;
        let unk_len = uc * 8 * mult;
        let total = ptrs_len + buf_len + tex_len + unk_len + sc;
        let tex_off = ptrs_len + buf_len;
        let unk_off = tex_off + tex_len;

        // parameters by (gen9) name hash
        let mut by_name: HashMap<u32, usize> = HashMap::new();
        let pl = &self.parameters_list;
        for (i, h) in pl.hashes.iter().enumerate().take(pl.parameters.len()) {
            let g9 = lay.legacy_to_g9.get(&h.0).copied().unwrap_or(h.0);
            if g9 != 0 {
                by_name.insert(g9, i);
            }
        }

        let mut buf0 = vec![0u8; bs];
        let mut offs = Vec::with_capacity(bcnt);
        let mut acc = 0usize;
        for s in &lay.buffer_sizes {
            offs.push(acc);
            acc += *s as usize;
        }
        let mut tex_blocks: Vec<Option<BlockId>> = vec![None; tc];
        for info in &lay.infos {
            let exparam = by_name.get(&info.name.0).map(|&i| &pl.parameters[i]);
            match info.param_type() {
                ShaderParamTypeG9::Texture => {
                    if let Some(ShaderParamValue::Texture(t)) = exparam.map(|p| &p.data) {
                        let idx = info.texture_index() as usize;
                        if idx < tex_blocks.len() {
                            tex_blocks[idx] = Some(texture_block(b, ctx, t)?);
                        }
                    }
                }
                ShaderParamTypeG9::CBuffer => {
                    let len = info.param_length() as usize;
                    let fcnt = len / 4;
                    let base = offs
                        .get(info.cbuffer_index() as usize)
                        .copied()
                        .unwrap_or(0)
                        + info.param_offset() as usize;
                    let val = exparam.map(|p| &p.data);
                    match fcnt {
                        0 => {}
                        1..=4 => {
                            let v = match val {
                                Some(ShaderParamValue::Vector(v)) => v.to_array(),
                                Some(ShaderParamValue::Array(a)) if !a.is_empty() => {
                                    a[0].to_array()
                                }
                                _ => [0.0; 4],
                            };
                            put_f32s(&mut buf0, base, &v[..fcnt]);
                        }
                        _ => {
                            if let Some(ShaderParamValue::Array(a)) = val {
                                for (k, v) in a.iter().enumerate() {
                                    put_f32s(&mut buf0, base + k * 16, &v.to_array());
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        // the parameters block (all copies of the buffers, texture and unknown pointers, samplers)
        let params = if total > 0 {
            let id = b.reserve(Segment::System);
            let mut w = BlockWriter::with_capacity(total);
            let mut bptr = ptrs_len as u64;
            for _ in 0..mult {
                for s in &lay.buffer_sizes {
                    w.ptr_off(id, bptr);
                    bptr += *s as u64;
                }
            }
            for _ in 0..mult {
                w.bytes(&buf0);
            }
            for i in 0..tc * mult {
                match tex_blocks.get(i).copied().flatten() {
                    Some(t) => w.ptr(Some(t)),
                    None => w.u64(0),
                }
            }
            w.zeros(unk_len);
            let mut sv = lay.samplers.clone();
            sv.resize(sc, 0);
            w.bytes(&sv);
            w.expect_len(total, "gen9 ShaderParametersBlock")?;
            b.fill(id, w);
            Some(id)
        } else {
            None
        };

        // the infos block
        let mut iw = BlockWriter::with_capacity(8 + lay.infos.len() * 8);
        iw.u8(bcnt as u8);
        iw.u8(tc as u8);
        iw.u8(uc as u8);
        iw.u8(sc as u8);
        iw.u8(lay.infos.len() as u8);
        iw.u8(0);
        iw.u8(1);
        iw.u8(mult as u8);
        for p in &lay.infos {
            iw.u32(p.name.0);
            iw.u32(p.data);
        }
        let infos = b.add(Segment::System, iw);

        let preset = if self.g9_preset == 0 {
            PRESET_META
        } else {
            self.g9_preset
        };
        let mut w = BlockWriter::with_capacity(64);
        w.u32(self.name.0);
        w.u32(preset);
        w.ptr(params);
        match params {
            Some(p) => w.ptr_off(p, tex_off as u64),
            None => w.u64(0),
        }
        match params {
            Some(p) => w.ptr_off(p, unk_off as u64),
            None => w.u64(0),
        }
        w.ptr(Some(infos));
        w.u64(0);
        w.u64(0);
        w.u8(0);
        w.u8(self.render_bucket);
        w.u16(total as u16);
        w.u32(self.render_bucket_mask);
        w.expect_len(64, "gen9 ShaderFX")?;
        Ok(b.add(Segment::System, w))
    }
}

/// Parse helper kept for tests: gen9 infos block as written above.
#[allow(dead_code)]
pub(crate) fn infos_from(params: &[ShaderParamInfoG9]) -> ShaderParamInfosG9 {
    ShaderParamInfosG9 {
        num_params: params.len() as u8,
        params: params.to_vec(),
        ..Default::default()
    }
}

#[allow(dead_code)]
fn _unused(_: MetaHash) {}
