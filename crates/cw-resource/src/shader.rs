//! Shader groups, shader effects and their parameters (port of the shader
//! parts of `Drawable.cs` and `ShaderParams.cs`).
//!
//! Both the legacy (gen8) and the gen9 (Enhanced) shader layouts are supported.

mod param_names;

use cw_core::error::ResultExt;
use cw_core::glam::Vec4;
use cw_core::{JenkIndex, MetaHash, Result, joaat_lower};

use crate::reader::{ResCursor, ResRead, ResourceReader};

pub use param_names::SHADER_PARAM_NAMES;

/// Register all known shader parameter names in the global [`JenkIndex`] so
/// parameter hashes display as names.
pub fn register_shader_param_names() {
    let idx = JenkIndex::global();
    for (h, n) in SHADER_PARAM_NAMES {
        idx.insert(*h, n);
    }
}

/// Reference to a texture from a shader parameter (`TextureBase` in C#).
///
/// Only the identifying data is read; the pixel data lives in the embedded
/// texture dictionary of the [`ShaderGroup`] (looked up by [`Self::name_hash`])
/// or in an external texture dictionary (YTD) for non-embedded textures.
#[derive(Clone, Debug, Default)]
pub struct TextureRef {
    /// Virtual address of the `TextureBase` block.
    pub pointer: u64,
    /// Texture name.
    pub name: String,
    /// `joaat(lowercase name)`.
    pub name_hash: MetaHash,
    /// Texture usage bits (`UsageData` at 0x40).
    pub usage_data: u32,
    /// The complete 80 byte `TextureBase` as read (kept so the block can be written back
    /// losslessly; `None` for references created from XML).
    pub base: Option<Box<crate::texture::TextureBase>>,
}

impl TextureRef {
    /// Read the identifying fields of the `TextureBase` at `ptr`.
    pub fn read_at(r: &ResourceReader<'_>, ptr: u64) -> Result<Option<Self>> {
        if ptr == 0 {
            return Ok(None);
        }
        let mut c = r.at(ptr);
        c.skip(0x28);
        let name_ptr = c.u64()?;
        c.skip(0x40 - 0x30);
        let usage_data = c.u32()?;
        let name = r.string_at(name_ptr)?;
        let name_hash = if name.is_empty() {
            MetaHash(0)
        } else {
            MetaHash(JenkIndex::global().ensure(&name))
        };
        let base = if r.gen9 {
            None
        } else {
            r.read_at::<crate::texture::TextureBase>(ptr)
                .ok()
                .flatten()
                .map(Box::new)
        };
        Ok(Some(Self {
            pointer: ptr,
            name,
            name_hash,
            usage_data,
            base,
        }))
    }
}

/// Value of a shader parameter.
#[derive(Clone, Debug, Default)]
pub enum ShaderParamValue {
    /// No data (null pointer).
    #[default]
    None,
    /// Texture reference (data type 0).
    Texture(TextureRef),
    /// A single `Vec4` (data type 1).
    Vector(Vec4),
    /// An array of `Vec4` (data type > 1).
    Array(Vec<Vec4>),
}

/// One shader parameter header (`ShaderParameter`) plus its resolved value.
#[derive(Clone, Debug, Default)]
pub struct ShaderParameter {
    /// 0: texture, 1: vector4, n: array of n vector4.
    pub data_type: u8,
    /// Unknown byte at 0x01.
    pub unknown_1h: u8,
    /// Unknown at 0x02.
    pub unknown_2h: u16,
    /// Unknown at 0x04.
    pub unknown_4h: u32,
    /// Pointer to the data.
    pub data_pointer: u64,
    /// Resolved value.
    pub data: ShaderParamValue,
}

impl ShaderParameter {
    fn read_header(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            data_type: c.u8()?,
            unknown_1h: c.u8()?,
            unknown_2h: c.u16()?,
            unknown_4h: c.u32()?,
            data_pointer: c.u64()?,
            data: ShaderParamValue::None,
        })
    }
}

/// `ShaderParametersBlock`: parameters with their name hashes.
#[derive(Clone, Debug, Default)]
pub struct ShaderParametersBlock {
    /// The parameters in file order.
    pub parameters: Vec<ShaderParameter>,
    /// Name hash of each parameter (same order, `MetaName` in C#). For gen9 shaders these are
    /// the gen9 names (CodeWalker maps them to legacy names with data we do not have).
    pub hashes: Vec<MetaHash>,
    /// Gen9 constant buffer pointers (`NumBuffers * copies`), empty for legacy.
    pub g9_buffer_ptrs: Vec<u64>,
}

impl ShaderParametersBlock {
    /// Read `count` parameters from the block at `ptr` (legacy layout).
    pub fn read_at(r: &ResourceReader<'_>, ptr: u64, count: usize) -> Result<Self> {
        if ptr == 0 {
            return Ok(Self::default());
        }
        let mut c = r.at(ptr);
        let mut parameters = Vec::with_capacity(count);
        for _ in 0..count {
            parameters.push(ShaderParameter::read_header(&mut c)?);
        }
        let mut offset = 0u64;
        for p in &mut parameters {
            match p.data_type {
                0 => {
                    p.data = match TextureRef::read_at(r, p.data_pointer)? {
                        Some(t) => ShaderParamValue::Texture(t),
                        None => ShaderParamValue::None,
                    };
                }
                1 => {
                    offset += 16;
                    p.data = if p.data_pointer != 0 {
                        ShaderParamValue::Vector(r.read_req::<Vec4>(p.data_pointer)?)
                    } else {
                        ShaderParamValue::None
                    };
                }
                n => {
                    offset += 16 * n as u64;
                    p.data = if p.data_pointer != 0 {
                        ShaderParamValue::Array(r.read_array::<Vec4>(p.data_pointer, n as usize)?)
                    } else {
                        ShaderParamValue::None
                    };
                }
            }
        }
        // Vec4 data is embedded here as well (the pointers above reference it).
        c.skip(offset);
        let mut hashes = Vec::with_capacity(count);
        for _ in 0..count {
            hashes.push(MetaHash(c.u32()?));
        }
        Ok(Self {
            parameters,
            hashes,
            g9_buffer_ptrs: Vec::new(),
        })
    }

    /// Read a gen9 parameters block at `ptr` using the shader's parameter infos.
    fn read_gen9(
        r: &ResourceReader<'_>,
        ptr: u64,
        infos: &ShaderParamInfosG9,
        texture_refs_pointer: u64,
    ) -> Result<Self> {
        let mult = infos.unknown2 as usize;
        let bcnt = infos.num_buffers as usize;
        let buffer_ptrs = r.u64s(ptr, bcnt * mult)?;
        let tex_ptrs = r.u64s(texture_refs_pointer, infos.num_textures as usize * mult)?;
        let mut parameters = Vec::new();
        let mut hashes = Vec::new();
        for info in &infos.params {
            match info.param_type() {
                ShaderParamTypeG9::Texture => {
                    let dp = tex_ptrs
                        .get(info.texture_index() as usize)
                        .copied()
                        .unwrap_or(0);
                    let data = match TextureRef::read_at(r, dp)? {
                        Some(t) => ShaderParamValue::Texture(t),
                        None => ShaderParamValue::None,
                    };
                    parameters.push(ShaderParameter {
                        data_type: 0,
                        data_pointer: dp,
                        data,
                        ..Default::default()
                    });
                    hashes.push(info.name);
                }
                ShaderParamTypeG9::CBuffer => {
                    let len = info.param_length() as usize;
                    let fcnt = len / 4;
                    let arrsiz = len / 16;
                    let base = buffer_ptrs
                        .get(info.cbuffer_index() as usize)
                        .copied()
                        .unwrap_or(0);
                    let mut p = ShaderParameter {
                        data_type: arrsiz.clamp(1, 255) as u8,
                        ..Default::default()
                    };
                    if base != 0 {
                        let a = base + info.param_offset() as u64;
                        p.data_pointer = a;
                        p.data = match fcnt {
                            0 => ShaderParamValue::None,
                            1..=4 => {
                                let f = r.f32s(a, fcnt)?;
                                let mut v = [0f32; 4];
                                v[..fcnt].copy_from_slice(&f);
                                ShaderParamValue::Vector(Vec4::from_array(v))
                            }
                            _ => ShaderParamValue::Array(r.read_array::<Vec4>(a, arrsiz)?),
                        };
                    }
                    parameters.push(p);
                    hashes.push(info.name);
                }
                _ => {}
            }
        }
        Ok(Self {
            parameters,
            hashes,
            g9_buffer_ptrs: buffer_ptrs,
        })
    }

    /// Number of parameters.
    pub fn count(&self) -> usize {
        self.parameters.len()
    }

    /// Find a parameter by name hash.
    pub fn get(&self, hash: MetaHash) -> Option<&ShaderParameter> {
        let i = self.hashes.iter().position(|h| *h == hash)?;
        self.parameters.get(i)
    }

    /// Find a parameter by name (hashed lowercase).
    pub fn get_by_name(&self, name: &str) -> Option<&ShaderParameter> {
        self.get(MetaHash(joaat_lower(name)))
    }

    /// Texture referenced by the parameter with the given hash.
    pub fn texture(&self, hash: MetaHash) -> Option<&TextureRef> {
        match &self.get(hash)?.data {
            ShaderParamValue::Texture(t) => Some(t),
            _ => None,
        }
    }

    /// Texture referenced by the parameter with the given name (e.g. `"DiffuseSampler"`).
    pub fn texture_by_name(&self, name: &str) -> Option<&TextureRef> {
        self.texture(MetaHash(joaat_lower(name)))
    }

    /// Vector value of the parameter with the given hash.
    pub fn vector(&self, hash: MetaHash) -> Option<Vec4> {
        match &self.get(hash)?.data {
            ShaderParamValue::Vector(v) => Some(*v),
            ShaderParamValue::Array(a) => a.first().copied(),
            _ => None,
        }
    }

    /// Vector value of the parameter with the given name.
    pub fn vector_by_name(&self, name: &str) -> Option<Vec4> {
        self.vector(MetaHash(joaat_lower(name)))
    }

    /// Iterate `(hash, parameter)` pairs.
    pub fn iter(&self) -> impl Iterator<Item = (MetaHash, &ShaderParameter)> {
        self.hashes.iter().copied().zip(self.parameters.iter())
    }

    /// All texture references with their parameter hashes.
    pub fn textures(&self) -> impl Iterator<Item = (MetaHash, &TextureRef)> {
        self.iter().filter_map(|(h, p)| match &p.data {
            ShaderParamValue::Texture(t) => Some((h, t)),
            _ => None,
        })
    }
}

/// Gen9 shader parameter kind (`ShaderParamTypeG9`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderParamTypeG9 {
    /// Texture.
    Texture,
    /// Unknown.
    Unknown,
    /// Sampler.
    Sampler,
    /// Constant buffer value.
    CBuffer,
}

/// `ShaderParamInfoG9` (8 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShaderParamInfoG9 {
    /// Parameter name hash.
    pub name: MetaHash,
    /// Packed: type (bits 0..2), texture/sampler/cbuffer index, offset (8..20), length (20..32).
    pub data: u32,
}

impl ShaderParamInfoG9 {
    /// Parameter kind.
    pub fn param_type(&self) -> ShaderParamTypeG9 {
        match self.data & 3 {
            0 => ShaderParamTypeG9::Texture,
            1 => ShaderParamTypeG9::Unknown,
            2 => ShaderParamTypeG9::Sampler,
            _ => ShaderParamTypeG9::CBuffer,
        }
    }
    /// Texture index (Texture kind).
    pub fn texture_index(&self) -> u8 {
        ((self.data >> 2) & 0xFF) as u8
    }
    /// Sampler index (Sampler kind).
    pub fn sampler_index(&self) -> u8 {
        ((self.data >> 2) & 0xFF) as u8
    }
    /// Constant buffer index (CBuffer kind).
    pub fn cbuffer_index(&self) -> u8 {
        ((self.data >> 2) & 0x3F) as u8
    }
    /// Offset in bytes inside the constant buffer.
    pub fn param_offset(&self) -> u16 {
        ((self.data >> 8) & 0xFFF) as u16
    }
    /// Length in bytes inside the constant buffer.
    pub fn param_length(&self) -> u16 {
        ((self.data >> 20) & 0xFFF) as u16
    }
}

impl ResRead for ShaderParamInfoG9 {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            name: MetaHash(c.u32()?),
            data: c.u32()?,
        })
    }
}

/// `ShaderParamInfosG9`: layout of a gen9 shader's parameters.
#[derive(Clone, Debug, Default)]
pub struct ShaderParamInfosG9 {
    /// Number of constant buffers.
    pub num_buffers: u8,
    /// Number of textures.
    pub num_textures: u8,
    /// Number of unknowns.
    pub num_unknowns: u8,
    /// Number of samplers.
    pub num_samplers: u8,
    /// Number of parameters.
    pub num_params: u8,
    /// Unknown.
    pub unknown0: u8,
    /// Unknown.
    pub unknown1: u8,
    /// Buffer copy count (12).
    pub unknown2: u8,
    /// Parameter infos.
    pub params: Vec<ShaderParamInfoG9>,
}

impl ResRead for ShaderParamInfosG9 {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let num_buffers = c.u8()?;
        let num_textures = c.u8()?;
        let num_unknowns = c.u8()?;
        let num_samplers = c.u8()?;
        let num_params = c.u8()?;
        let unknown0 = c.u8()?;
        let unknown1 = c.u8()?;
        let unknown2 = c.u8()?;
        let mut params = Vec::with_capacity(num_params as usize);
        for _ in 0..num_params {
            params.push(c.read::<ShaderParamInfoG9>()?);
        }
        Ok(Self {
            num_buffers,
            num_textures,
            num_unknowns,
            num_samplers,
            num_params,
            unknown0,
            unknown1,
            unknown2,
            params,
        })
    }
}

/// `ShaderFX`: one shader with its parameters (48 bytes, legacy).
#[derive(Clone, Debug, Default)]
pub struct ShaderFx {
    /// Pointer to the parameters block.
    pub parameters_pointer: u64,
    /// Shader name hash (e.g. `normal_spec`).
    pub name: MetaHash,
    /// Unknown at 0x0C.
    pub unknown_ch: u32,
    /// Number of parameters.
    pub parameter_count: u8,
    /// Render bucket.
    pub render_bucket: u8,
    /// Unknown at 0x12 (usually 32768).
    pub unknown_12h: u16,
    /// Size of the parameters.
    pub parameter_size: u16,
    /// Size of the parameters data block.
    pub parameter_data_size: u16,
    /// Shader file name hash (e.g. `normal_spec.sps`).
    pub file_name: MetaHash,
    /// Unknown at 0x1C.
    pub unknown_1ch: u32,
    /// Render bucket mask, `(1 << bucket) | 0xFF00`.
    pub render_bucket_mask: u32,
    /// Unknown at 0x24.
    pub unknown_24h: u16,
    /// Unknown at 0x26.
    pub unknown_26h: u8,
    /// Number of texture parameters.
    pub texture_parameters_count: u8,
    /// Unknown at 0x28.
    pub unknown_28h: u64,
    /// The parameters.
    pub parameters_list: ShaderParametersBlock,
    /// Gen9 shader preset hash (`0x6D657461` = "meta").
    pub g9_preset: u32,
    /// Gen9 pointer to the texture references.
    pub g9_texture_refs_pointer: u64,
    /// Gen9 pointer to the unknown params.
    pub g9_unknown_params_pointer: u64,
    /// Gen9 pointer to the parameter infos.
    pub g9_param_infos_pointer: u64,
    /// Gen9 parameter infos.
    pub g9_param_infos: Option<ShaderParamInfosG9>,
}

impl ShaderFx {
    /// Shader name (e.g. `normal_spec`), if known, else `hash_XXXXXXXX`.
    pub fn name_string(&self) -> String {
        self.name.to_string()
    }

    /// Shader file name (e.g. `normal_spec.sps`), if known.
    pub fn file_name_string(&self) -> String {
        self.file_name.to_string()
    }
}

impl ResRead for ShaderFx {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        if c.r.gen9 {
            return Self::read_gen9(c);
        }
        let parameters_pointer = c.u64()?;
        let name = MetaHash(c.u32()?);
        let unknown_ch = c.u32()?;
        let parameter_count = c.u8()?;
        let render_bucket = c.u8()?;
        let unknown_12h = c.u16()?;
        let parameter_size = c.u16()?;
        let parameter_data_size = c.u16()?;
        let file_name = MetaHash(c.u32()?);
        let unknown_1ch = c.u32()?;
        let render_bucket_mask = c.u32()?;
        let unknown_24h = c.u16()?;
        let unknown_26h = c.u8()?;
        let texture_parameters_count = c.u8()?;
        let unknown_28h = c.u64()?;
        let parameters_list =
            ShaderParametersBlock::read_at(&c.r, parameters_pointer, parameter_count as usize)?;
        Ok(Self {
            parameters_pointer,
            name,
            unknown_ch,
            parameter_count,
            render_bucket,
            unknown_12h,
            parameter_size,
            parameter_data_size,
            file_name,
            unknown_1ch,
            render_bucket_mask,
            unknown_24h,
            unknown_26h,
            texture_parameters_count,
            unknown_28h,
            parameters_list,
            g9_preset: 0,
            g9_texture_refs_pointer: 0,
            g9_unknown_params_pointer: 0,
            g9_param_infos_pointer: 0,
            g9_param_infos: None,
        })
    }
}

impl ShaderFx {
    /// Gen9 layout (64 bytes).
    fn read_gen9(c: &mut ResCursor<'_>) -> Result<Self> {
        let name = MetaHash(c.u32()?);
        let g9_preset = c.u32()?;
        let parameters_pointer = c.u64()?;
        let g9_texture_refs_pointer = c.u64()?;
        let g9_unknown_params_pointer = c.u64()?;
        let g9_param_infos_pointer = c.u64()?;
        c.skip(16);
        c.skip(1);
        let render_bucket = c.u8()?;
        let parameter_data_size = c.u16()?;
        let render_bucket_mask = c.u32()?;
        let r = c.r;
        let g9_param_infos = r.read_at::<ShaderParamInfosG9>(g9_param_infos_pointer)?;
        let parameters_list = match (&g9_param_infos, parameters_pointer) {
            (Some(infos), p) if p != 0 => {
                ShaderParametersBlock::read_gen9(&r, p, infos, g9_texture_refs_pointer)?
            }
            _ => ShaderParametersBlock::default(),
        };
        let mut parameters_list = parameters_list;
        gen9_names::remap_to_legacy(name, &mut parameters_list.hashes);
        // TODO(gen9): the real mapping from preset to legacy file name is unknown; derive
        // `<name>.sps` when the name is known.
        let file_name = name
            .name()
            .map(|n| MetaHash(joaat_lower(&format!("{n}.sps"))))
            .unwrap_or_default();
        Ok(Self {
            name,
            render_bucket,
            parameter_data_size,
            file_name,
            render_bucket_mask,
            parameter_count: parameters_list.count().min(255) as u8,
            parameters_pointer,
            parameters_list,
            g9_preset,
            g9_texture_refs_pointer,
            g9_unknown_params_pointer,
            g9_param_infos_pointer,
            g9_param_infos,
            ..Default::default()
        })
    }
}

/// `ShaderGroup` (64 bytes): the shaders of a drawable plus its embedded texture dictionary.
#[derive(Clone, Debug, Default)]
pub struct ShaderGroup {
    /// Virtual function table pointer.
    pub vft: u32,
    /// Unknown at 0x04 (1).
    pub unknown_4h: u32,
    /// Pointer to the embedded `TextureDictionary` (0 if none).
    pub texture_dictionary_pointer: u64,
    /// Pointer to the shaders pointer array.
    pub shaders_pointer: u64,
    /// Shader count.
    pub shaders_count1: u16,
    /// Shader count (copy).
    pub shaders_count2: u16,
    /// Unknown at 0x1C.
    pub unknown_1ch: u32,
    /// Unknown at 0x20.
    pub unknown_20h: u64,
    /// Unknown at 0x28.
    pub unknown_28h: u64,
    /// Size of the shader group blocks divided by 16.
    pub shader_group_blocks_size: u32,
    /// Unknown at 0x34.
    pub unknown_34h: u32,
    /// Unknown at 0x38.
    pub unknown_38h: u64,
    /// The shaders (index = geometry shader id).
    pub shaders: Vec<ShaderFx>,
    /// Embedded texture dictionary (look textures up by `TextureRef::name_hash`).
    pub texture_dictionary: Option<crate::texture::TextureDictionary>,
}

impl ShaderGroup {
    /// Total number of parameters over all shaders.
    pub fn total_parameters(&self) -> usize {
        self.shaders.iter().map(|s| s.parameters_list.count()).sum()
    }
}

impl ResRead for ShaderGroup {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let vft = c.u32()?;
        let unknown_4h = c.u32()?;
        let texture_dictionary_pointer = c.u64()?;
        let shaders_pointer = c.u64()?;
        let shaders_count1 = c.u16()?;
        let shaders_count2 = c.u16()?;
        let unknown_1ch = c.u32()?;
        let unknown_20h = c.u64()?;
        let unknown_28h = c.u64()?;
        let shader_group_blocks_size = c.u32()?;
        let unknown_34h = c.u32()?;
        let unknown_38h = c.u64()?;
        let ptrs = c.r.u64s(shaders_pointer, shaders_count1 as usize)?;
        let mut shaders = Vec::with_capacity(ptrs.len());
        for p in ptrs {
            // keep indices stable: a null shader pointer becomes a default shader
            shaders.push(c.r.read_at::<ShaderFx>(p)?.unwrap_or_default());
        }
        let texture_dictionary =
            c.r.read_at::<crate::texture::TextureDictionary>(texture_dictionary_pointer)
                .context("reading embedded texture dictionary")?;
        Ok(Self {
            vft,
            unknown_4h,
            texture_dictionary_pointer,
            shaders_pointer,
            shaders_count1,
            shaders_count2,
            unknown_1ch,
            unknown_20h,
            unknown_28h,
            shader_group_blocks_size,
            unknown_34h,
            unknown_38h,
            shaders,
            texture_dictionary,
        })
    }
}

/// Gen9 → legacy shader parameter name mapping, from CodeWalker's
/// `ShadersGen9Conversion.xml` (`data/gen9_shader_params.txt`: `shader gen9name legacyname`).
///
/// Enhanced-edition shaders use new parameter names (e.g. `DiffuseTex`); remapping them to the
/// legacy names (`DiffuseSampler`) lets the same lookups work for both editions.
pub mod gen9_names {
    use std::collections::HashMap;
    use std::sync::OnceLock;

    use cw_core::{JenkIndex, MetaHash, joaat_lower};

    const TABLE: &str = include_str!("../../../data/gen9_shader_params.txt");

    /// (shader name hash, gen9 param hash) → legacy param hash.
    fn table() -> &'static HashMap<(u32, u32), u32> {
        static T: OnceLock<HashMap<(u32, u32), u32>> = OnceLock::new();
        T.get_or_init(|| {
            let idx = JenkIndex::global();
            let mut m = HashMap::new();
            for line in TABLE.lines() {
                let mut it = line.split_whitespace();
                let (Some(shader), Some(g9), Some(old)) = (it.next(), it.next(), it.next()) else {
                    continue;
                };
                let sh = idx.ensure(shader);
                idx.ensure(g9);
                let oh = idx.ensure(old);
                m.insert((sh, joaat_lower(g9)), oh);
            }
            m
        })
    }

    /// Legacy name hash for a gen9 parameter of the given shader, if known.
    pub fn legacy_param(shader: MetaHash, param: MetaHash) -> Option<MetaHash> {
        table().get(&(shader.0, param.0)).map(|&h| MetaHash(h))
    }

    /// Replace gen9 parameter hashes with their legacy equivalents in place.
    pub fn remap_to_legacy(shader: MetaHash, hashes: &mut [MetaHash]) {
        for h in hashes.iter_mut() {
            if let Some(old) = legacy_param(shader, *h) {
                *h = old;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn maps_diffuse() {
            let sh = MetaHash(joaat_lower("albedo_alpha"));
            let g9 = MetaHash(joaat_lower("DiffuseTex"));
            assert_eq!(
                legacy_param(sh, g9),
                Some(MetaHash(joaat_lower("DiffuseSampler")))
            );
        }
    }
}
