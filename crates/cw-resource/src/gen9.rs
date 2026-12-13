//! Gen9 (GTA V Enhanced) support shared by the writers: the `ShadersGen9Conversion.xml` data
//! (shader parameter layouts), the global "write gen9" switch used by the XML import and texture
//! writing (`Texture.Write` / `TextureBase.EnsureGen9` in CodeWalker's `Texture.cs`).
//!
//! The per-type conversions live in [`crate::gen9_shader`], [`crate::gen9_vertex`] and
//! [`crate::gen9_convert`].

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use cw_core::{JenkIndex, Result, joaat_lower};

use crate::builder::{BlockId, BlockWriter, ResourceBuilder, Segment};
use crate::shader::ShaderParamInfoG9;
use crate::texture::{ShaderResourceViewG9, Texture, TextureBase, TextureFormatG9, dimension_g9};

static OUTPUT_GEN9: AtomicBool = AtomicBool::new(false);

/// Set whether resources built from XML (`xml::import`) and saved by the app use the gen9
/// layouts (`RpfManager.IsGen9`). Follows the "GTA V Enhanced" game setting.
pub fn set_output_gen9(gen9: bool) {
    OUTPUT_GEN9.store(gen9, Ordering::Relaxed);
}

/// See [`set_output_gen9`].
pub fn output_gen9() -> bool {
    OUTPUT_GEN9.load(Ordering::Relaxed)
}

/// Resource version of gen9 `.ytd` files.
pub const YTD_VERSION_G9: u32 = 5;
/// Resource version of gen9 `.ydr` / `.ydd` files written by CodeWalker.
pub const YDR_VERSION_G9: u32 = 159;
/// Resource version of gen9 `.yft` files.
pub const YFT_VERSION_G9: u32 = 171;

/// `ShaderParamTypeG9` numeric values (bits 0..2 of [`ShaderParamInfoG9::data`]).
const T_TEXTURE: u32 = 0;
const T_UNKNOWN: u32 = 1;
const T_SAMPLER: u32 = 2;
const T_CBUFFER: u32 = 3;

/// Gen9 layout of one shader (`ShaderGen9XmlDataCollection`).
#[derive(Clone, Debug, Default)]
pub struct ShaderConversion {
    /// Sizes in bytes of the constant buffers.
    pub buffer_sizes: Vec<u32>,
    /// Sampler values (indexed by sampler index).
    pub sampler_values: Vec<u8>,
    /// The parameter infos in order.
    pub params: Vec<ShaderParamInfoG9>,
    /// Legacy parameter name hash -> gen9 name hash.
    pub legacy_to_g9: HashMap<u32, u32>,
    /// Gen9 parameter name hash -> legacy name hash.
    pub g9_to_legacy: HashMap<u32, u32>,
}

const CONVERSION_XML: &str = include_str!("../../../data/ShadersGen9Conversion.xml");

fn parse_conversion() -> HashMap<u32, ShaderConversion> {
    let mut out = HashMap::new();
    let Ok(doc) = roxmltree::Document::parse(CONVERSION_XML) else {
        return out;
    };
    let idx = JenkIndex::global();
    for shader in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("Item"))
    {
        let name = shader
            .children()
            .find(|n| n.has_tag_name("Name"))
            .and_then(|n| n.text())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        let hash = joaat_lower(&name);
        let mut sc = ShaderConversion::default();
        if let Some(bs) = shader.children().find(|n| n.has_tag_name("BufferSizes"))
            && let Some(t) = bs.text()
        {
            sc.buffer_sizes = t
                .split_whitespace()
                .filter_map(|s| s.parse::<u32>().ok())
                .collect();
        }
        let mut samplers: HashMap<u8, u8> = HashMap::new();
        if let Some(ps) = shader.children().find(|n| n.has_tag_name("Parameters")) {
            for p in ps.children().filter(|n| n.has_tag_name("Item")) {
                let ptype = p.attribute("type").unwrap_or("");
                let pname = p.attribute("name").unwrap_or("").to_ascii_lowercase();
                let pold = p.attribute("old").unwrap_or("").to_ascii_lowercase();
                let mut phash = if pname.is_empty() {
                    0
                } else {
                    joaat_lower(&pname)
                };
                let phold = if pold.is_empty() {
                    0
                } else {
                    joaat_lower(&pold)
                };
                if phash != 0 {
                    if let Some(h) = pname.strip_prefix("hash_") {
                        phash = u32::from_str_radix(h, 16).unwrap_or(phash);
                    } else {
                        idx.ensure(&pname);
                    }
                }
                let geti =
                    |a: &str| -> u32 { p.attribute(a).and_then(|v| v.parse().ok()).unwrap_or(0) };
                let data = match ptype {
                    "Texture" => T_TEXTURE | ((geti("index") & 0xFF) << 2),
                    "Unknown" => T_UNKNOWN | ((geti("index") & 0xFF) << 2),
                    "Sampler" => {
                        samplers.insert(geti("index") as u8, geti("sampler") as u8);
                        T_SAMPLER | ((geti("index") & 0xFF) << 2)
                    }
                    "CBuffer" => {
                        T_CBUFFER
                            | ((geti("buffer") & 0x3F) << 2)
                            | ((geti("offset") & 0xFFF) << 8)
                            | ((geti("length") & 0xFFF) << 20)
                    }
                    _ => T_TEXTURE,
                };
                sc.params.push(ShaderParamInfoG9 {
                    name: cw_core::MetaHash(phash),
                    data,
                });
                if phash != 0 && phold != 0 {
                    sc.legacy_to_g9.insert(phold, phash);
                    sc.g9_to_legacy.insert(phash, phold);
                }
            }
        }
        let n = samplers.keys().map(|k| *k as usize + 1).max().unwrap_or(0);
        sc.sampler_values = vec![0; n];
        for (k, v) in samplers {
            sc.sampler_values[k as usize] = v;
        }
        out.insert(hash, sc);
    }
    out
}

/// Gen9 conversion data of the shader with the given name hash (`ShadersGen9ConversionData`).
pub fn shader_conversion(shader_name: u32) -> Option<&'static ShaderConversion> {
    static DATA: OnceLock<HashMap<u32, ShaderConversion>> = OnceLock::new();
    DATA.get_or_init(parse_conversion).get(&shader_name)
}

/// Number of shaders with gen9 conversion data.
pub fn shader_conversion_count() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| parse_conversion().len())
}

// ---------------------------------------------------------------------------------------------
// Textures
// ---------------------------------------------------------------------------------------------

/// `TextureBase.GetBlockCount`.
pub fn block_count(f: TextureFormatG9, width: u32, height: u32, depth: u32, mips: u32) -> u32 {
    if f == TextureFormatG9::UNKNOWN {
        return 0;
    }
    let bp = f.block_pixel_count().max(1);
    let (mut bw, mut bh, bd) = (width, height, depth);
    let mut bd = bd;
    if mips > 1 {
        bw = width.max(1).next_power_of_two();
        bh = height.max(1).next_power_of_two();
        bd = depth.max(1).next_power_of_two();
    }
    let mut bc = 0u32;
    for _ in 0..mips {
        let bx = bw.div_ceil(bp).max(1);
        let by = bh.div_ceil(bp).max(1);
        bc = bc.wrapping_add(bx * by * bd);
        bw /= 2;
        bh /= 2;
    }
    bc
}

/// Write the 80 byte gen9 `TextureBase` (`TextureBase.Write` with `IsGen9`) into `w`.
/// `name` / `data` are the already added blocks, `srv` the SRV pointer target (block, offset).
fn write_base_g9(
    t: &TextureBase,
    w: &mut BlockWriter,
    name: Option<BlockId>,
    srv: Option<(BlockId, u64)>,
    data: Option<BlockId>,
) {
    let mut fmt = t.g9_format;
    if fmt == TextureFormatG9::UNKNOWN {
        fmt = t.format.to_g9();
    }
    let dim = if t.g9_dimension == 0 {
        dimension_g9::TEXTURE_2D
    } else {
        t.g9_dimension
    };
    let tile = if t.g9_tile_mode == 0 {
        crate::texture::tile_mode_g9::AUTO
    } else {
        t.g9_tile_mode
    };
    let bc = block_count(
        fmt,
        t.width as u32,
        t.height as u32,
        t.depth as u32,
        t.levels as u32,
    );
    let bs = fmt.block_stride();
    let usage = (t.g9_usage_data & !0x1F) | (t.usage_data & 0x1F);
    let start = w.pos();
    w.u32(t.vft);
    w.u32(t.unknown_4h);
    w.u32(bc);
    w.u32(bs);
    w.u32(t.g9_flags);
    w.u32(t.unknown_14h);
    w.u16(t.width);
    w.u16(t.height);
    w.u16(t.depth);
    w.u8(dim);
    w.u8(fmt.0 as u8);
    w.u8(tile);
    w.u8(t.g9_anti_alias_type);
    w.u8(t.levels);
    w.u8(t.g9_unknown_23h);
    w.u8(t.unknown_24h as u8);
    w.u8(t.g9_unknown_25h);
    w.u16(t.g9_usage_count);
    w.ptr(name);
    match srv {
        Some((id, off)) => w.ptr_off(id, off),
        None => w.u64(0),
    }
    w.ptr(data);
    w.u32(usage);
    w.u32(t.unknown_44h);
    w.u64(t.g9_unknown_48h);
    debug_assert_eq!(w.pos() - start, 80);
}

/// `TextureBase.EnsureGen9`.
fn ensure_base_g9(t: &mut TextureBase, is_texture: bool) {
    t.vft = 0;
    t.unknown_4h = 1;
    t.unknown_44h = if is_texture { 2 } else { 0 };
    if t.g9_flags == 0 {
        t.g9_flags = 0x0026_0208;
        if t.name.to_ascii_lowercase().starts_with("script_rt_") {
            t.g9_flags = 0x0026_0228;
        }
    }
    if t.g9_unknown_23h == 0 && is_texture {
        t.g9_unknown_23h = 0x28;
    }
    if t.g9_srv.is_none() {
        let mut srv = ShaderResourceViewG9::default();
        if t.depth > 1 {
            srv.dimension = 0x61;
        }
        t.g9_srv = Some(srv);
    }
}

/// Write an SRV (32 bytes).
pub(crate) fn write_srv(w: &mut BlockWriter, s: &ShaderResourceViewG9) {
    w.u64(s.vft);
    w.u64(s.unknown_08h);
    w.u16(s.dimension);
    w.u16(s.unknown_12h);
    w.u32(s.unknown_14h);
    w.u64(s.unknown_18h);
}

/// Add the SRV of a vertex or index buffer (`ShaderResourceViewDimensionG9.Buffer`).
pub(crate) fn add_buffer_srv(b: &mut ResourceBuilder) -> BlockId {
    let srv = ShaderResourceViewG9 {
        dimension: 0x14,
        ..Default::default()
    };
    let mut w = BlockWriter::with_capacity(32);
    write_srv(&mut w, &srv);
    b.add(Segment::System, w)
}

impl Texture {
    /// Add the 128 byte gen9 texture block (`Texture.Write` with `IsGen9` after `EnsureGen9`):
    /// the base, the pixel data (graphics segment) and the embedded SRV at offset 88.
    pub fn write_block_gen9(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut t = self.base.clone();
        ensure_base_g9(&mut t, true);
        // the pixel data must have exactly the size the gen9 reader expects
        let mut fmt = t.g9_format;
        if fmt == TextureFormatG9::UNKNOWN {
            fmt = t.format.to_g9();
        }
        let mut data = std::mem::take(&mut t.data);
        let want = {
            let mut probe = t.clone();
            probe.format = fmt.to_legacy();
            probe.calc_data_size()
        };
        if want != 0 && data.len() != want {
            data.resize(want, 0);
        }
        let name = b.opt_string(&t.name);
        let data = b.opt_bytes(Segment::Graphics, data);
        let id = b.reserve(Segment::System);
        let mut w = BlockWriter::with_capacity(128);
        write_base_g9(&t, &mut w, name, Some((id, 88)), data);
        w.u64(0);
        write_srv(
            &mut w,
            t.g9_srv
                .as_ref()
                .unwrap_or(&ShaderResourceViewG9::default()),
        );
        w.u64(0);
        w.expect_len(128, "gen9 Texture")?;
        b.fill(id, w);
        Ok(id)
    }
}

/// Add a standalone 80 byte gen9 `TextureBase` (a shader parameter texture reference), as
/// `ShaderFX.EnsureGen9` creates them: name, dimension, flags `0x00260000`, no data and no SRV.
pub fn write_param_texture(
    b: &mut ResourceBuilder,
    name: &str,
    dimension: u8,
    usage_data: u32,
    g9_flags: u32,
) -> Result<BlockId> {
    let mut t = TextureBase {
        name: name.to_string(),
        g9_dimension: dimension,
        usage_data,
        g9_flags: if g9_flags == 0 { 0x0026_0000 } else { g9_flags },
        ..Default::default()
    };
    t.vft = 0;
    t.unknown_4h = 1;
    t.unknown_44h = 0;
    let nm = b.opt_string(name);
    let mut w = BlockWriter::with_capacity(80);
    write_base_g9(&t, &mut w, nm, None, None);
    w.expect_len(80, "gen9 TextureBase")?;
    Ok(b.add(Segment::System, w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_data_loads() {
        assert!(shader_conversion_count() > 100);
        let sc = shader_conversion(joaat_lower("blend_2lyr")).unwrap();
        assert_eq!(sc.buffer_sizes, vec![16]);
        assert!(sc.params.len() >= 10);
        assert_eq!(sc.sampler_values.len(), 2);
        let g9 = joaat_lower("DiffuseTexture_layer0");
        let old = joaat_lower("TextureSampler_layer0");
        assert_eq!(sc.legacy_to_g9.get(&old), Some(&g9));
    }

    #[test]
    fn block_counts() {
        // 16x16 BC1 with 2 mips: 4*4 + 2*2 blocks
        assert_eq!(block_count(TextureFormatG9::BC1_UNORM, 16, 16, 1, 2), 20);
        assert_eq!(block_count(TextureFormatG9::UNKNOWN, 16, 16, 1, 2), 0);
    }
}
