//! Conversion of game drawables into `cw_render` inputs.
//!
//! * One [`MeshInput`] per drawable geometry, built from [`MeshData`] (positions, normals, UV0,
//!   colour 0, indices).
//! * Diffuse texture: the shader parameter `DiffuseSampler` (then `TextureSampler`,
//!   `DiffuseTexture`, then the first texture parameter), looked up by name hash in the
//!   available texture dictionaries ([`TextureSet`]: embedded dictionary first, then YTDs found
//!   in the game / on disk). Normal map: `BumpSampler`.
//! * Texture upload: block compressed data (BC1/2/3/4/5/7) is passed straight to the GPU when
//!   the device supports BC and the mip 0 size is a multiple of 4; anything else is decoded to
//!   RGBA8 with [`decode_rgba8`].
//! * Texture cache key: `(joaat(txd name) << 32) | joaat(texture name)` ([`texture_key`]), so
//!   the same texture of the same dictionary is uploaded once and shared by all models.
//!
//! Alpha mode heuristics ([`alpha_mode_for`]), first match wins:
//! 1. shader name contains `cutout`, `grass`, `tree`, `cloth`, `hair`, `fence`, `leaves`,
//!    or `billboard` → [`AlphaMode::Cutout`] (alpha tested foliage / fabric / wires);
//! 2. shader name contains `glass`, `alpha`, `decal`, `water`, `blend` or `mirror`
//!    → [`AlphaMode::Blend`];
//! 3. otherwise by the shader's render bucket: 1 (alpha), 2 (decal), 6 (water), 7 (displacement
//!    alpha) → Blend, 3 (cutout) → Cutout, everything else → Opaque.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cw_core::RawResource;
use cw_core::{JenkIndex, joaat_lower};
use cw_render::{AlphaMode, MaterialInput, MeshInput, ModelInput, TexFormat, TextureInput};
use cw_resource::bounds::Bounds;
use cw_resource::dds::decode_rgba8;
use cw_resource::drawable::{Drawable, DrawableBase, DrawableDictionary, DrawableGeometry, Lod};
use cw_resource::frag::{FragDrawableSource, FragType};
use cw_resource::shader::{ShaderFx, ShaderGroup, ShaderParamValue};
use cw_resource::texture::{Texture, TextureDictionary, TextureFormat};
use cw_resource::vertex::MeshData;
use glam::{Mat4, Vec3, Vec4Swizzles};

/// The four LODs in order.
pub const LODS: [Lod; 4] = [Lod::High, Lod::Med, Lod::Low, Lod::VLow];

/// Common GTA V shader names, registered in the [`JenkIndex`] so shader hashes of loose files
/// display as names (and the alpha heuristics can use them) even without the game loaded.
const SHADER_NAMES: &[&str] = &[
    "default",
    "normal",
    "spec",
    "normal_spec",
    "normal_spec_detail",
    "normal_diffspec",
    "normal_diffspec_detail",
    "normal_spec_reflect",
    "normal_reflect",
    "spec_reflect",
    "emissive",
    "emissivenight",
    "emissivestrong",
    "emissive_alpha",
    "emissive_speclum",
    "emissive_additive_alpha",
    "emissivenight_geomnightonly",
    "emissive_clip",
    "normal_alpha",
    "normal_spec_alpha",
    "normal_spec_decal",
    "normal_decal",
    "decal",
    "decal_dirt",
    "decal_glue",
    "decal_normal_only",
    "decal_spec_only",
    "decal_emissive_only",
    "decal_emissivenight_only",
    "decal_tnt",
    "decal_shadow_only",
    "cutout",
    "cutout_fence",
    "cutout_fence_normal",
    "cutout_hard",
    "normal_cutout",
    "normal_spec_cutout",
    "normal_spec_cutout_tnt",
    "spec_alpha",
    "alpha",
    "glass",
    "glass_pv",
    "glass_pv_env",
    "glass_spec",
    "glass_emissive",
    "glass_emissivenight",
    "glass_env",
    "glass_reflect",
    "glass_normal_spec_reflect",
    "glass_breakable",
    "glass_breakable_screendooralpha",
    "glass_displacement",
    "trees",
    "trees_lod",
    "trees_lod2",
    "trees_lod_tnt",
    "trees_normal",
    "trees_normal_spec",
    "trees_normal_diffspec",
    "trees_tnt",
    "trees_shadow_proxy",
    "trees_camera_aligned",
    "trees_camera_facing",
    "trees_normal_spec_tnt",
    "trees_normal_diffspec_tnt",
    "grass",
    "grass_batch",
    "grass_fur",
    "grass_fur_mask",
    "cloth_default",
    "cloth_normal_spec",
    "cloth_normal_spec_alpha",
    "cloth_normal_spec_cutout",
    "cloth_normal_spec_tnt",
    "cloth_spec_alpha",
    "cloth_spec_cutout",
    "ped",
    "ped_alpha",
    "ped_cloth",
    "ped_cloth_enveff",
    "ped_decal",
    "ped_decal_decoration",
    "ped_decal_expensive",
    "ped_decal_nodiff",
    "ped_default",
    "ped_default_cloth",
    "ped_default_enveff",
    "ped_default_mp",
    "ped_default_palette",
    "ped_emissive",
    "ped_enveff",
    "ped_fur",
    "ped_hair_cutout_alpha",
    "ped_hair_spiked",
    "ped_nopeddamagedecals",
    "ped_palette",
    "ped_wrinkle",
    "ped_wrinkle_cloth",
    "ped_wrinkle_cloth_enveff",
    "ped_wrinkle_cs",
    "ped_wrinkle_enveff",
    "vehicle_paint1",
    "vehicle_paint1_enveff",
    "vehicle_paint2",
    "vehicle_paint2_enveff",
    "vehicle_paint3",
    "vehicle_paint3_enveff",
    "vehicle_paint3_lvr",
    "vehicle_paint4",
    "vehicle_paint4_emissive",
    "vehicle_paint4_enveff",
    "vehicle_paint5_enveff",
    "vehicle_paint6",
    "vehicle_paint6_enveff",
    "vehicle_paint7",
    "vehicle_paint7_enveff",
    "vehicle_paint8",
    "vehicle_paint9",
    "vehicle_basic",
    "vehicle_badges",
    "vehicle_blurredrotor",
    "vehicle_blurredrotor_emissive",
    "vehicle_cloth",
    "vehicle_cloth2",
    "vehicle_cutout",
    "vehicle_dash_emissive",
    "vehicle_dash_emissive_opaque",
    "vehicle_decal",
    "vehicle_decal2",
    "vehicle_detail",
    "vehicle_detail2",
    "vehicle_emissive_alpha",
    "vehicle_emissive_opaque",
    "vehicle_generic",
    "vehicle_interior",
    "vehicle_interior2",
    "vehicle_licenseplate",
    "vehicle_lights",
    "vehicle_lightsemissive",
    "vehicle_lightsemissive_siren",
    "vehicle_mesh",
    "vehicle_mesh2_enveff",
    "vehicle_mesh_enveff",
    "vehicle_nosplash",
    "vehicle_nowater",
    "vehicle_shuts",
    "vehicle_tire",
    "vehicle_tire_emissive",
    "vehicle_track",
    "vehicle_track2",
    "vehicle_track_ammo",
    "vehicle_vehglass",
    "vehicle_vehglass_inner",
    "terrain_cb_4lyr",
    "terrain_cb_4lyr_2tex",
    "terrain_cb_4lyr_2tex_blend",
    "terrain_cb_4lyr_2tex_blend_lod",
    "terrain_cb_4lyr_2tex_blend_pxm",
    "terrain_cb_4lyr_2tex_blend_pxm_spm",
    "terrain_cb_4lyr_2tex_pxm",
    "terrain_cb_4lyr_cm",
    "terrain_cb_4lyr_cm_pxm",
    "terrain_cb_4lyr_cm_pxm_tnt",
    "terrain_cb_4lyr_cm_tnt",
    "terrain_cb_4lyr_lod",
    "terrain_cb_4lyr_pxm",
    "terrain_cb_4lyr_pxm_spm",
    "terrain_cb_4lyr_spec",
    "terrain_cb_4lyr_spec_int",
    "terrain_cb_4lyr_spec_int_pxm",
    "terrain_cb_4lyr_spec_pxm",
    "terrain_cb_w_4lyr",
    "terrain_cb_w_4lyr_2tex",
    "terrain_cb_w_4lyr_2tex_blend",
    "terrain_cb_w_4lyr_2tex_blend_lod",
    "terrain_cb_w_4lyr_2tex_blend_pxm",
    "terrain_cb_w_4lyr_2tex_blend_pxm_spm",
    "terrain_cb_w_4lyr_2tex_pxm",
    "terrain_cb_w_4lyr_cm",
    "terrain_cb_w_4lyr_cm_pxm",
    "terrain_cb_w_4lyr_cm_pxm_tnt",
    "terrain_cb_w_4lyr_cm_tnt",
    "terrain_cb_w_4lyr_lod",
    "terrain_cb_w_4lyr_pxm",
    "terrain_cb_w_4lyr_pxm_spm",
    "terrain_cb_w_4lyr_spec",
    "terrain_cb_w_4lyr_spec_int",
    "terrain_cb_w_4lyr_spec_int_pxm",
    "terrain_cb_w_4lyr_spec_pxm",
    "water_decal",
    "water_foam",
    "water_fountain",
    "water_mesh",
    "water_poolenv",
    "water_river",
    "water_riverfoam",
    "water_riverlod",
    "water_riverocean",
    "water_rivershallow",
    "water_shallow",
    "water_terrainfoam",
    "cable",
    "parallax",
    "parallax_specmap",
    "parallax_steep",
    "mirror_crack",
    "mirror_decal",
    "mirror_default",
    "sky_system",
    "normal_tnt",
    "normal_tnt_alpha",
    "normal_spec_tnt",
    "normal_spec_detail_tnt",
    "normal_spec_detail_dpm",
    "normal_spec_detail_dpm_tnt",
    "normal_spec_detail_dpm_wrinkle",
    "normal_spec_dpm",
    "normal_spec_emissive",
    "normal_spec_pxm",
    "normal_spec_pxm_tnt",
    "normal_spec_reflect_decal",
    "normal_spec_reflect_emissivenight",
    "normal_spec_twiddle",
    "normal_spec_wrinkle",
    "normal_terrain_wet",
    "normal_um",
    "normal_um_tnt",
    "normal_pxm",
    "normal_pxm_tnt",
    "normal_screendooralpha",
    "normal_detail",
    "normal_detail_dpm",
    "normal_diffspec_tnt",
    "normal_diffspec_detail_tnt",
    "normal_diffspec_detail_dpm",
    "normal_diffspec_detail_dpm_tnt",
    "normal_cubemap_reflect",
    "spec_tnt",
    "spec_const",
    "spec_decal",
    "spec_reflect_alpha",
    "spec_reflect_decal",
    "spec_screendooralpha",
    "spec_twiddle_tnt",
    "default_tnt",
    "default_detail",
    "default_noedge",
    "default_spec",
    "default_terrain_wet",
    "default_um",
    "minimap",
    "radar",
    "reflect",
    "reflect_decal",
    "distance_map",
    "gta_default",
    "billboard_nobump",
    "ptfx_model",
    "weapon_emissive_tnt",
    "weapon_emissivestrong_alpha",
    "weapon_normal_spec_alpha",
    "weapon_normal_spec_cutout_palette",
    "weapon_normal_spec_detail_palette",
    "weapon_normal_spec_detail_tnt",
    "weapon_normal_spec_palette",
    "weapon_normal_spec_tnt",
    "clouds_altitude",
    "clouds_anim",
    "clouds_animsoft",
    "clouds_fast",
    "clouds_fog",
    "clouds_soft",
    "blend_2lyr",
    "leaves",
    "rmptfx_litsprite",
];

/// Register [`SHADER_NAMES`] (and their `.sps` file names) in the global [`JenkIndex`].
pub fn register_shader_names() {
    let idx = JenkIndex::global();
    for n in SHADER_NAMES {
        idx.ensure(n);
        idx.ensure(&format!("{n}.sps"));
    }
}

/// Texture cache key: `(joaat(txd) << 32) | texture name hash`.
pub fn texture_key(txd_hash: u32, tex_hash: u32) -> u64 {
    ((txd_hash as u64) << 32) | tex_hash as u64
}

/// Renderer format for a block compressed game format.
pub fn tex_format(f: TextureFormat) -> Option<TexFormat> {
    Some(match f {
        TextureFormat::Dxt1 => TexFormat::Bc1,
        TextureFormat::Dxt3 => TexFormat::Bc2,
        TextureFormat::Dxt5 => TexFormat::Bc3,
        TextureFormat::Ati1 => TexFormat::Bc4,
        TextureFormat::Ati2 => TexFormat::Bc5,
        TextureFormat::Bc7 => TexFormat::Bc7,
        _ => return None,
    })
}

/// Build a [`TextureInput`]: compressed mips when possible, otherwise RGBA8 mip 0.
pub fn texture_input(
    tex: &Texture,
    key: Option<u64>,
    supports_bc: bool,
) -> Result<TextureInput, String> {
    let (w, h) = (tex.width as u32, tex.height as u32);
    if w == 0 || h == 0 {
        return Err(format!("{}: empty texture", tex.name));
    }
    if let Some(fmt) = tex_format(tex.format)
        && supports_bc
        && w.is_multiple_of(4)
        && h.is_multiple_of(4)
    {
        let mut mips = Vec::new();
        for level in 0..(tex.levels.max(1) as usize) {
            let (mw, mh) = (tex.mip_width(level), tex.mip_height(level));
            let need = fmt.mip_size(mw, mh);
            let data = tex.mip_data(level);
            if data.len() < need {
                break;
            }
            mips.push(data[..need].to_vec());
        }
        if !mips.is_empty() {
            return Ok(TextureInput {
                key,
                width: w,
                height: h,
                mips,
                format: fmt,
            });
        }
    }
    let (dw, dh, rgba) = decode_rgba8(tex, 0).map_err(|e| format!("{}: {e}", tex.name))?;
    Ok(TextureInput::rgba8(key, dw, dh, rgba))
}

/// Alpha mode for a shader name and render bucket (see the module docs for the rules).
pub fn alpha_mode_for(shader_name: &str, render_bucket: u8) -> AlphaMode {
    let n = shader_name.to_ascii_lowercase();
    const CUTOUT: [&str; 8] = [
        "cutout",
        "grass",
        "tree",
        "cloth",
        "hair",
        "fence",
        "leaves",
        "billboard",
    ];
    const BLEND: [&str; 6] = ["glass", "alpha", "decal", "water", "blend", "mirror"];
    if CUTOUT.iter().any(|k| n.contains(k)) {
        return AlphaMode::Cutout;
    }
    if BLEND.iter().any(|k| n.contains(k)) {
        return AlphaMode::Blend;
    }
    match render_bucket {
        1 | 2 | 6 | 7 => AlphaMode::Blend,
        3 => AlphaMode::Cutout,
        _ => AlphaMode::Opaque,
    }
}

/// `true` for the geometries CodeWalker does not draw: `ped_hair_spiked` with `orderNumber.x > 0`
/// (`disableRendering` in `RenderableGeometry.Init`).
pub fn hair_shell_hidden(sh: &ShaderFx) -> bool {
    // 100720695 = ped_hair_spiked.sps (the shader file name)
    (sh.file_name.0 == 100720695 || sh.name_string().eq_ignore_ascii_case("ped_hair_spiked"))
        && sh
            .parameters_list
            .vector(cw_core::MetaHash(1617153586))
            .is_some_and(|v| v.x > 0.0)
}

/// Name of a shader (resolved through the [`JenkIndex`]).
pub fn shader_name(sh: &ShaderFx) -> String {
    sh.name_string()
}

/// `(parameter name, texture name, texture hash)` of every texture parameter of a shader.
pub fn shader_textures(sh: &ShaderFx) -> Vec<(String, String, u32)> {
    let p = &sh.parameters_list;
    p.hashes
        .iter()
        .zip(&p.parameters)
        .filter_map(|(h, prm)| match &prm.data {
            ShaderParamValue::Texture(t) => {
                let hash = if t.name.is_empty() {
                    t.name_hash.0
                } else {
                    joaat_lower(&t.name)
                };
                let name = if t.name.is_empty() {
                    JenkIndex::global().name_or_hex(t.name_hash.0)
                } else {
                    t.name.clone()
                };
                Some((JenkIndex::global().name_or_hex(h.0), name, hash))
            }
            _ => None,
        })
        .collect()
}

/// The diffuse texture `(name, hash)` of a shader: `DiffuseSampler`, `TextureSampler`,
/// `DiffuseTexture`, else the first texture parameter.
pub fn diffuse_texture(sh: &ShaderFx) -> Option<(String, u32)> {
    let tex = |t: &cw_resource::shader::TextureRef| {
        let hash = if t.name.is_empty() {
            t.name_hash.0
        } else {
            joaat_lower(&t.name)
        };
        (t.name.clone(), hash)
    };
    for n in ["DiffuseSampler", "TextureSampler", "DiffuseTexture"] {
        if let Some(t) = sh.parameters_list.texture_by_name(n) {
            return Some(tex(t));
        }
    }
    sh.parameters_list.textures().next().map(|(_, t)| tex(t))
}

/// The normal map `(name, hash)` of a shader (`BumpSampler`).
pub fn normal_texture(sh: &ShaderFx) -> Option<(String, u32)> {
    let t = sh.parameters_list.texture_by_name("BumpSampler")?;
    let hash = if t.name.is_empty() {
        t.name_hash.0
    } else {
        joaat_lower(&t.name)
    };
    Some((t.name.clone(), hash))
}

/// Dictionary key used for textures found through a global (name only) lookup.
pub const GLOBAL_TXD: u32 = 0xFFFF_FFFF;

/// Texture dictionaries available to a model, searched in order.
#[derive(Default)]
pub struct TextureSet {
    /// `(dictionary name hash, dictionary)`.
    pub dicts: Vec<(u32, Arc<TextureDictionary>)>,
}

impl TextureSet {
    /// Add a dictionary (ignored if one with the same name hash is already present, except for
    /// [`GLOBAL_TXD`]).
    pub fn add(&mut self, txd_hash: u32, d: impl Into<Arc<TextureDictionary>>) {
        let d = d.into();
        let dup = self
            .dicts
            .iter()
            .any(|(h, x)| Arc::ptr_eq(x, &d) || (*h == txd_hash && txd_hash != GLOBAL_TXD));
        if !dup {
            self.dicts.push((txd_hash, d));
        }
    }

    /// Find a texture by hash (or name): `(dictionary hash, texture)`.
    pub fn find(&self, name: &str, hash: u32) -> Option<(u32, &Texture)> {
        self.dicts.iter().find_map(|(dh, d)| {
            d.find(hash)
                .or_else(|| (!name.is_empty()).then(|| d.find_by_name(name)).flatten())
                .map(|t| (*dh, t))
        })
    }

    /// Does any dictionary contain this texture?
    pub fn contains(&self, name: &str, hash: u32) -> bool {
        self.find(name, hash).is_some()
    }

    /// Total textures.
    pub fn texture_count(&self) -> usize {
        self.dicts.iter().map(|(_, d)| d.textures.len()).sum()
    }
}

/// Turn decoded vertex data into a renderer mesh (attributes of the wrong length are dropped).
pub fn mesh_input(mesh: &MeshData, material: MaterialInput) -> MeshInput {
    let n = mesh.positions.len();
    let mut out = mesh_input_plain(mesh, material);
    // trees_lod2 billboards: bake the corner offset into the normal, diffuse uv is texcoord 1
    if let Some(ext) = out.material.ext.as_ref()
        && ext.billboard
        && mesh.texcoords[1].len() == n
    {
        let params = glam::Vec2::from(ext.billboard_params);
        out.normals = (0..n)
            .map(|i| {
                let uv0 = mesh.texcoords[0].get(i).copied().unwrap_or_default();
                let uv2 = mesh.texcoords[2].get(i).copied().unwrap_or(glam::Vec2::ONE);
                cw_render::trees::bake_offset(params, uv0, uv2)
            })
            .collect();
        out.uvs = mesh.texcoords[1].clone();
    }
    out
}

fn mesh_input_plain(mesh: &MeshData, material: MaterialInput) -> MeshInput {
    let n = mesh.positions.len();
    MeshInput {
        positions: mesh.positions.clone(),
        normals: if mesh.normals.len() == n {
            mesh.normals.clone()
        } else {
            Vec::new()
        },
        uvs: if mesh.texcoords[0].len() == n {
            mesh.texcoords[0].clone()
        } else {
            Vec::new()
        },
        colours: if mesh.colours0.len() == n {
            mesh.colours0.clone()
        } else {
            Vec::new()
        },
        indices: mesh.indices.clone(),
        blend_weights: if mesh.blend_weights.len() == n && mesh.blend_indices.len() == n {
            mesh.blend_weights.iter().map(|w| w.to_array()).collect()
        } else {
            Vec::new()
        },
        blend_indices: if mesh.blend_weights.len() == n && mesh.blend_indices.len() == n {
            mesh.blend_indices.clone()
        } else {
            Vec::new()
        },
        bone_ids: Vec::new(),
        colours1: if material.ext.as_ref().is_some_and(|e| e.is_terrain())
            && mesh.colours1.len() == n
        {
            mesh.colours1.clone()
        } else {
            Vec::new()
        },
        uvs1: if material.ext.as_ref().is_some_and(|e| e.needs_uv1())
            && mesh.texcoords[1].len() == n
        {
            mesh.texcoords[1].clone()
        } else {
            Vec::new()
        },
        material,
    }
}

/// Shared state of a conversion: which texture keys were already emitted with pixel data.
pub struct TextureCtx<'a> {
    /// Available dictionaries.
    pub set: &'a TextureSet,
    /// Upload compressed data directly.
    pub supports_bc: bool,
    /// Keys already emitted: later references are [`TextureInput::cached`].
    pub emitted: HashSet<u64>,
    /// Keys already resident on the GPU (also emitted as cached references).
    pub known: Option<&'a (dyn Fn(u64) -> bool + Sync)>,
    /// Name and hash each emitted key was found by, to emit its pixels again (see
    /// [`TextureCtx::restore_orphans`]).
    pub sources: HashMap<u64, (String, u32)>,
}

impl TextureCtx<'_> {
    fn input(&mut self, name: &str, hash: u32) -> (Option<TextureInput>, bool) {
        let Some((dh, tex)) = self.set.find(name, hash) else {
            return (None, false);
        };
        let th = if tex.name_hash != 0 {
            tex.name_hash
        } else {
            hash
        };
        let key = texture_key(dh, th);
        if self.emitted.contains(&key) || self.known.is_some_and(|k| k(key)) {
            return (Some(TextureInput::cached(key)), true);
        }
        match texture_input(tex, Some(key), self.supports_bc) {
            Ok(t) => {
                self.emitted.insert(key);
                self.sources.insert(key, (name.to_string(), hash));
                (Some(t), true)
            }
            Err(e) => {
                log::warn!("texture {name}: {e}");
                (None, true)
            }
        }
    }
}

impl TextureCtx<'_> {
    /// Give the pixels back to cached references whose pixels went into a texture slot that did
    /// not survive the conversion (a material slot replaced later, like the water shaders'
    /// first texture parameter taken as diffuse; a geometry that failed to decode). One upload
    /// must carry the pixels of every key it refers to that is not on the GPU yet, otherwise
    /// the renderer reports the key missing and the model is converted again, the same way.
    pub fn restore_orphans<'m>(&self, materials: impl IntoIterator<Item = &'m mut MaterialInput>) {
        let mut slots: Vec<&mut TextureInput> =
            materials.into_iter().flat_map(texture_slots).collect();
        let mut have: HashSet<u64> = slots
            .iter()
            .filter(|t| !t.mips.is_empty())
            .filter_map(|t| t.key)
            .collect();
        for t in slots.iter_mut() {
            let Some(key) = t.key else {
                continue;
            };
            if !t.mips.is_empty() || have.contains(&key) || self.known.is_some_and(|k| k(key)) {
                continue;
            }
            let Some((name, hash)) = self.sources.get(&key) else {
                continue;
            };
            let Some((_, tex)) = self.set.find(name, *hash) else {
                continue;
            };
            if let Ok(input) = texture_input(tex, Some(key), self.supports_bc) {
                **t = input;
                have.insert(key);
            }
        }
    }
}

/// Every texture of a material, in the order the renderer resolves them.
fn texture_slots(m: &mut MaterialInput) -> Vec<&mut TextureInput> {
    let mut v: Vec<&mut TextureInput> = Vec::new();
    v.extend(m.diffuse.as_mut());
    v.extend(m.normal.as_mut());
    if let Some(e) = m.ext.as_deref_mut() {
        v.extend(e.specular.as_mut());
        v.extend(e.tint_palette.as_mut());
        v.extend(e.layers.iter_mut().flatten());
        v.extend(e.layer_normals.iter_mut().flatten());
        v.extend(e.lookup.as_mut());
        v.extend(e.livery.as_mut());
        v.extend(e.diffuse2.as_mut());
        if let Some(w) = e.water.as_mut() {
            v.extend(w.foam.as_mut());
            v.extend(w.flow.as_mut());
        }
    }
    v
}

/// Per geometry information shown in the model viewer.
#[derive(Clone, Debug, Default)]
pub struct GeometryInfo {
    /// Shader name.
    pub shader: String,
    /// Render bucket.
    pub render_bucket: u8,
    /// `(parameter, texture, found)`.
    pub textures: Vec<(String, String, bool)>,
    /// Vertex count.
    pub vertices: usize,
    /// Triangle count.
    pub triangles: usize,
    /// Alpha mode chosen.
    pub alpha: AlphaMode,
    /// Bounding box.
    #[allow(dead_code)] // kept for diagnostics
    pub aabb: (Vec3, Vec3),
    /// Decode error.
    pub error: Option<String>,
}

/// A converted geometry.
pub struct ConvertedGeometry {
    /// Renderer mesh (empty on decode errors).
    pub mesh: MeshInput,
    /// Info.
    pub info: GeometryInfo,
    /// The geometry's shader (a copy; the model viewer edits it and rebuilds the material).
    pub shader: Option<ShaderFx>,
    /// Second texture coordinates of a `vehicle_paint*` geometry (empty otherwise): the
    /// channel a mod kit livery is mapped on (the Vehicles window swaps it in for a livery).
    pub paint_uv1: Vec<glam::Vec2>,
}

/// A converted model (one entry of a LOD list).
pub struct ConvertedModel {
    /// Geometries.
    pub geometries: Vec<ConvertedGeometry>,
    /// Render mask.
    #[allow(dead_code)] // kept for diagnostics
    pub render_mask: u8,
    /// Skeleton bone the model is bound to (`DrawableModel::bone_index`).
    pub bone_index: u8,
    /// The model is a skin mesh (skinned by the bone palette, not attached to one bone).
    pub is_skin: bool,
}

/// A converted drawable.
pub struct ConvertedDrawable {
    /// Display name.
    pub name: String,
    /// Models for High, Medium, Low, Very low.
    pub lods: [Vec<ConvertedModel>; 4],
    /// Bone lines (parent → child) in model space.
    pub skeleton_lines: Vec<(Vec3, Vec3)>,
    /// Bone count.
    #[allow(dead_code)] // kept for diagnostics
    pub bone_count: usize,
    /// Bounding box.
    pub bbox: (Vec3, Vec3),
    /// LOD distances.
    pub lod_dists: [f32; 4],
    /// The drawable's own skeleton, if it has one.
    pub skeleton: Option<cw_resource::drawable::Skeleton>,
}

impl ConvertedDrawable {
    /// Use a skeleton with `bone_count` bones for skinning: geometries whose bone id table has
    /// exactly that many entries index the skeleton directly (CodeWalker
    /// `UpdateBoneTransforms`), so their remap table is dropped. Call before uploading.
    pub fn bind_skeleton(&mut self, bone_count: usize) {
        for m in self.lods.iter_mut().flatten() {
            for g in &mut m.geometries {
                if g.mesh.bone_ids.len() == bone_count {
                    g.mesh.bone_ids.clear();
                }
            }
        }
    }

    /// First LOD with models at or after `want` (falls back to any LOD).
    pub fn best_lod(&self, want: usize) -> Option<usize> {
        (want..4).chain(0..want).find(|&i| !self.lods[i].is_empty())
    }

    /// Bake the model transforms of a LOD into its vertices (`RenderableModel.Transform` of
    /// CodeWalker's `Renderable.Init`): `per_model(is_skin, bone_index)` gives each model's
    /// matrix, identity matrices are skipped. For drawables drawn as one instance (the world view),
    /// whose rigid models sit at their bone (a parasol's pole and canopy, a portaloo door).
    pub fn bake_model_transforms(&mut self, lod: usize, per_model: &dyn Fn(bool, usize) -> Mat4) {
        for m in &mut self.lods[lod] {
            let t = per_model(m.is_skin, m.bone_index as usize);
            if t == Mat4::IDENTITY || !t.is_finite() {
                continue;
            }
            let n = glam::Mat3::from_mat4(t).inverse().transpose();
            for g in &mut m.geometries {
                for p in &mut g.mesh.positions {
                    *p = t.transform_point3(*p);
                }
                for v in &mut g.mesh.normals {
                    *v = (n * *v).normalize_or(*v);
                }
            }
        }
    }

    /// Move all meshes of a LOD into one [`ModelInput`].
    pub fn take_model_input(&mut self, lod: usize) -> ModelInput {
        ModelInput {
            meshes: self.lods[lod]
                .iter_mut()
                .flat_map(|m| m.geometries.iter_mut())
                .filter(|g| !g.mesh.positions.is_empty())
                .map(|g| std::mem::take(&mut g.mesh))
                .collect(),
        }
    }
}

/// Convert one geometry.
pub fn convert_geometry(
    g: &DrawableGeometry,
    shader: Option<&ShaderFx>,
    tex: &mut TextureCtx<'_>,
    with_textures: bool,
) -> ConvertedGeometry {
    let mut info = GeometryInfo {
        aabb: (g.aabb.min.xyz(), g.aabb.max.xyz()),
        ..Default::default()
    };
    let mut material = MaterialInput::default();
    if let Some(sh) = shader {
        info.shader = shader_name(sh);
        info.render_bucket = sh.render_bucket;
        info.alpha = alpha_mode_for(&info.shader, sh.render_bucket);
        for (p, t, h) in shader_textures(sh) {
            let found = tex.set.contains(&t, h);
            info.textures.push((p, t, found));
        }
        material = build_material(sh, tex, with_textures);
    }
    // CodeWalker (`RenderableGeometry.Init`): the extra shells of `ped_hair_spiked` hair
    // (`orderNumber` > 0) are not drawn; drawn without the game's fur pass they are solid sheets
    let hidden = shader.is_some_and(hair_shell_hidden);
    let mut paint_uv1 = Vec::new();
    let mesh = match g.decode_mesh() {
        Ok(md) => {
            if info.shader.starts_with("vehicle_paint")
                && md.texcoords[1].len() == md.positions.len()
            {
                paint_uv1 = md.texcoords[1].clone();
            }
            info.vertices = md.positions.len();
            info.triangles = md.indices.len() / 3;
            let mut mi = mesh_input(&md, material);
            if !mi.blend_weights.is_empty() {
                mi.bone_ids = g.bone_ids.clone();
            }
            if hidden { MeshInput::default() } else { mi }
        }
        Err(e) => {
            info.error = Some(e.to_string());
            MeshInput::default()
        }
    };
    ConvertedGeometry {
        mesh,
        info,
        shader: shader.cloned(),
        paint_uv1,
    }
}

/// Build the renderer material of a shader: alpha mode, diffuse / normal textures and the
/// GTA specific parts. Used by [`convert_geometry`] and to rebuild a material after the shader
/// parameters were edited.
pub fn build_material(
    sh: &ShaderFx,
    tex: &mut TextureCtx<'_>,
    with_textures: bool,
) -> MaterialInput {
    let name = shader_name(sh);
    let mut material = MaterialInput {
        alpha_mode: alpha_mode_for(&name, sh.render_bucket),
        ..Default::default()
    };
    if with_textures {
        if let Some((n, h)) = diffuse_texture(sh) {
            material.diffuse = tex.input(&n, h).0;
        }
        if let Some((n, h)) = normal_texture(sh) {
            material.normal = tex.input(&n, h).0;
        }
        crate::world::materials::apply(&mut material, sh, &name, tex);
    }
    // cable.sps (CableShader): opaque, plain grey (0.2) without a diffuse texture; CablePS has
    // no alpha test (BasicPS' discard is commented out there)
    if name.eq_ignore_ascii_case("cable") || name.eq_ignore_ascii_case("cable.sps") {
        material.alpha_mode = AlphaMode::Opaque;
        material.no_alpha_test = true;
        if material.diffuse.is_none() {
            material.tint = [0.2, 0.2, 0.2, 1.0];
        }
    }
    material
}

/// Convert a drawable: every LOD (or only the first available one at or after `only_lod`).
pub fn convert_drawable<'s>(
    name: &str,
    base: &'s DrawableBase,
    shader_for: &dyn Fn(&DrawableGeometry) -> Option<&'s ShaderFx>,
    tex: &mut TextureCtx<'_>,
    only_lod: Option<usize>,
) -> ConvertedDrawable {
    convert_drawable_filtered(name, base, shader_for, tex, only_lod, &|_| true)
}

/// [`convert_drawable`] leaving out the geometries `keep` rejects (before their materials are
/// built, so a texture they share with a kept geometry still comes with the kept one).
pub fn convert_drawable_filtered<'s>(
    name: &str,
    base: &'s DrawableBase,
    shader_for: &dyn Fn(&DrawableGeometry) -> Option<&'s ShaderFx>,
    tex: &mut TextureCtx<'_>,
    only_lod: Option<usize>,
    keep: &dyn Fn(&DrawableGeometry) -> bool,
) -> ConvertedDrawable {
    let mut lods: [Vec<ConvertedModel>; 4] = Default::default();
    let wanted: Vec<usize> = match only_lod {
        Some(want) => (want..4)
            .chain(0..want)
            .find(|&i| !base.models_for_lod(LODS[i]).is_empty())
            .into_iter()
            .collect(),
        None => (0..4).collect(),
    };
    for li in wanted {
        for m in base.models_for_lod(LODS[li]) {
            let geometries = m
                .geometries
                .iter()
                .filter(|g| keep(g))
                .map(|g| convert_geometry(g, shader_for(g), tex, true))
                .collect();
            lods[li].push(ConvertedModel {
                geometries,
                render_mask: m.render_mask(),
                bone_index: m.bone_index(),
                is_skin: m.has_skin() > 0,
            });
        }
    }
    let mut skeleton_lines = Vec::new();
    let mut bone_count = 0;
    if let Some(sk) = &base.skeleton {
        bone_count = sk.bones.len();
        let mats = sk.bind_pose_matrices();
        for i in 0..mats.len() {
            if let Some(p) = sk.parent_of(i)
                && p < mats.len()
            {
                skeleton_lines.push((mats[p].w_axis.xyz(), mats[i].w_axis.xyz()));
            }
        }
    }
    let skeleton = base.skeleton.clone();
    let mut out = ConvertedDrawable {
        name: name.to_string(),
        lods,
        skeleton_lines,
        bone_count,
        bbox: base.bounding_box(),
        lod_dists: [
            base.lod_dist_high,
            base.lod_dist_med,
            base.lod_dist_low,
            base.lod_dist_vlow,
        ],
        skeleton,
    };
    if bone_count > 0 {
        out.bind_skeleton(bone_count);
    }
    // each LOD is uploaded on its own: its meshes must carry every texture they refer to
    for lod in &mut out.lods {
        tex.restore_orphans(
            lod.iter_mut()
                .flat_map(|m| m.geometries.iter_mut())
                .filter(|g| !g.mesh.positions.is_empty())
                .map(|g| &mut g.mesh.material),
        );
    }
    out
}

/// Colour a collision triangle by its facing (for readability).
pub fn collision_colour(t: &[Vec3; 3], base: [u8; 4]) -> [u8; 4] {
    let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
    let k = 0.55 + 0.45 * n.z.abs();
    [
        (base[0] as f32 * k) as u8,
        (base[1] as f32 * k) as u8,
        (base[2] as f32 * k) as u8,
        base[3],
    ]
}

/// A parsed model file (YDR / YDD / YFT / YBN).
pub enum ModelFile {
    /// Drawable.
    Ydr(Box<Drawable>),
    /// Drawable dictionary.
    Ydd(Box<DrawableDictionary>),
    /// Fragment.
    Yft(Box<FragType>),
    /// Collision bounds.
    Ybn(Box<Bounds>),
}

/// One drawable of a [`ModelFile`] with the shader group its geometries index.
pub struct DrawableSource<'a> {
    /// Display name.
    pub name: String,
    /// The drawable.
    pub base: &'a DrawableBase,
    /// Shader group for `geometry.shader_id`.
    pub group: Option<&'a ShaderGroup>,
    /// Embedded collision.
    pub bound: Option<&'a Bounds>,
    /// Light attributes of the drawable (empty for fragments).
    pub lights: &'a [cw_resource::drawable::LightAttributes],
}

impl<'a> DrawableSource<'a> {
    /// Shader of a geometry.
    pub fn shader_for(&self, g: &DrawableGeometry) -> Option<&'a ShaderFx> {
        self.group?.shaders.get(g.shader_id as usize)
    }
}

/// Label of a fragment drawable.
pub fn frag_label(s: FragDrawableSource) -> String {
    match s {
        FragDrawableSource::Main => "main".into(),
        FragDrawableSource::Cloth => "cloth".into(),
        FragDrawableSource::Array(i) => format!("array {i}"),
        FragDrawableSource::Child { lod, child, slot } => {
            format!(
                "lod{lod} child {child}{}",
                if slot == 2 { " (damaged)" } else { "" }
            )
        }
    }
}

impl ModelFile {
    /// Parse a resource by extension (`ydr`, `ydd`, `yft`, `ybn`).
    pub fn parse(ext: &str, r: &RawResource) -> Result<ModelFile, String> {
        let e = |x: cw_core::Error| x.to_string();
        Ok(match ext {
            "ydr" => ModelFile::Ydr(Box::new(Drawable::from_resource(r).map_err(e)?)),
            "ydd" => ModelFile::Ydd(Box::new(DrawableDictionary::from_resource(r).map_err(e)?)),
            "yft" => ModelFile::Yft(Box::new(FragType::from_resource(r).map_err(e)?)),
            "ybn" => ModelFile::Ybn(Box::new(Bounds::from_resource(r).map_err(e)?)),
            x => return Err(format!("not a model file: .{x}")),
        })
    }

    /// Drawables of the file (none for YBN). Fragment physics children are skipped unless
    /// `with_children`.
    pub fn sources(&self, stem: &str, with_children: bool) -> Vec<DrawableSource<'_>> {
        match self {
            ModelFile::Ydr(d) => vec![DrawableSource {
                name: stem.to_string(),
                base: &d.base,
                group: d.base.shader_group.as_ref(),
                bound: d.bound.as_ref(),
                lights: &d.light_attributes,
            }],
            ModelFile::Ydd(d) => d
                .iter()
                .map(|(h, dr)| DrawableSource {
                    name: JenkIndex::global().name_or_hex(h),
                    base: &dr.base,
                    group: dr.base.shader_group.as_ref(),
                    bound: dr.bound.as_ref(),
                    lights: &dr.light_attributes,
                })
                .collect(),
            ModelFile::Yft(f) => f
                .all_drawables()
                .into_iter()
                .filter(|(src, _)| {
                    with_children || !matches!(src, FragDrawableSource::Child { .. })
                })
                .map(|(src, dr)| DrawableSource {
                    name: format!("{stem} {}", frag_label(src)),
                    base: &dr.base,
                    group: f.shader_group().or(dr.base.shader_group.as_ref()),
                    bound: dr.bound.as_ref(),
                    lights: &[],
                })
                .collect(),
            ModelFile::Ybn(_) => Vec::new(),
        }
    }

    /// Embedded texture dictionaries.
    pub fn embedded_textures(&self) -> Vec<&TextureDictionary> {
        let mut v: Vec<&TextureDictionary> = Vec::new();
        for s in self.sources("", true) {
            if let Some(t) = s.group.and_then(|g| g.texture_dictionary.as_ref())
                && !v.iter().any(|x| std::ptr::eq(*x, t))
            {
                v.push(t);
            }
        }
        v
    }

    /// Collision bounds (YBN root, or the first drawable's embedded bound).
    pub fn collision(&self) -> Vec<&Bounds> {
        match self {
            ModelFile::Ybn(b) => vec![b.as_ref()],
            _ => self
                .sources("", false)
                .iter()
                .filter_map(|s| s.bound)
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Vec2, Vec4};

    fn quad() -> MeshData {
        MeshData {
            positions: vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
            ],
            normals: vec![Vec3::Z; 4],
            colours0: vec![[255, 0, 0, 255]; 4],
            texcoords: [
                vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Default::default()
        }
    }

    #[test]
    fn mesh_data_to_mesh_input() {
        let md = quad();
        let m = mesh_input(
            &md,
            MaterialInput {
                alpha_mode: AlphaMode::Cutout,
                ..Default::default()
            },
        );
        assert_eq!(m.positions.len(), 4);
        assert_eq!(m.normals.len(), 4);
        assert_eq!(m.uvs[2], Vec2::ONE);
        assert_eq!(m.colours[0], [255, 0, 0, 255]);
        assert_eq!(m.indices, vec![0, 1, 2, 0, 2, 3]);
        assert_eq!(m.material.alpha_mode, AlphaMode::Cutout);
        let b = m.aabb();
        assert_eq!(b.max, Vec3::new(1.0, 1.0, 0.0));
    }

    #[test]
    fn mismatched_attributes_are_dropped() {
        let mut md = quad();
        md.normals.pop();
        md.colours0.clear();
        md.texcoords[0].truncate(1);
        let m = mesh_input(&md, MaterialInput::default());
        assert!(m.normals.is_empty());
        assert!(m.colours.is_empty());
        assert!(m.uvs.is_empty());
        assert_eq!(m.positions.len(), 4);
    }

    #[test]
    fn alpha_heuristics() {
        assert_eq!(alpha_mode_for("normal_spec", 0), AlphaMode::Opaque);
        assert_eq!(alpha_mode_for("normal_spec_alpha", 0), AlphaMode::Blend);
        assert_eq!(
            alpha_mode_for("ped_hair_cutout_alpha", 1),
            AlphaMode::Cutout
        );
        assert_eq!(alpha_mode_for("trees_lod", 0), AlphaMode::Cutout);
        assert_eq!(alpha_mode_for("vehicle_vehglass", 0), AlphaMode::Blend);
        assert_eq!(alpha_mode_for("decal_dirt", 0), AlphaMode::Blend);
        assert_eq!(alpha_mode_for("0x12345678", 3), AlphaMode::Cutout);
        assert_eq!(alpha_mode_for("0x12345678", 1), AlphaMode::Blend);
        assert_eq!(alpha_mode_for("0x12345678", 0), AlphaMode::Opaque);
    }

    #[test]
    fn texture_keys_and_inputs() {
        assert_eq!(texture_key(1, 2), (1u64 << 32) | 2);
        // 4x4 A8R8G8B8 texture decodes to RGBA8
        let mut t = Texture::default();
        t.base.name = "t".into();
        t.base.width = 4;
        t.base.height = 4;
        t.base.levels = 1;
        t.base.stride = 16;
        t.base.format = TextureFormat::A8R8G8B8;
        t.base.data = vec![0x80; 64];
        let ti = texture_input(&t, Some(7), true).unwrap();
        assert_eq!(ti.format, TexFormat::Rgba8);
        assert_eq!((ti.width, ti.height), (4, 4));
        assert_eq!(ti.mips[0].len(), 64);
        assert_eq!(ti.key, Some(7));
        // BC1 8x8 with 2 mips is passed through compressed
        let mut b = Texture::default();
        b.base.width = 8;
        b.base.height = 8;
        b.base.levels = 2;
        b.base.format = TextureFormat::Dxt1;
        b.base.data = vec![0; 32 + 8];
        let bi = texture_input(&b, None, true).unwrap();
        assert_eq!(bi.format, TexFormat::Bc1);
        assert_eq!(bi.mips.len(), 2);
        assert_eq!(bi.mips[0].len(), 32);
        // without BC support it is decoded
        let di = texture_input(&b, None, false).unwrap();
        assert_eq!(di.format, TexFormat::Rgba8);
        let _ = Vec4::ZERO;
    }
}

#[cfg(test)]
mod model_transform_tests {
    use super::*;

    fn model(bone: u8, skin: bool) -> ConvertedModel {
        ConvertedModel {
            geometries: vec![ConvertedGeometry {
                mesh: MeshInput {
                    positions: vec![Vec3::new(0.0, 0.0, -0.5)],
                    normals: vec![Vec3::X],
                    ..Default::default()
                },
                info: GeometryInfo::default(),
                shader: None,
                paint_uv1: Vec::new(),
            }],
            render_mask: 255,
            bone_index: bone,
            is_skin: skin,
        }
    }

    #[test]
    fn rigid_models_move_to_their_bone() {
        let mut d = ConvertedDrawable {
            name: String::new(),
            lods: [
                vec![model(0, false), model(1, false), model(1, true)],
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            skeleton_lines: Vec::new(),
            bone_count: 2,
            bbox: (Vec3::ZERO, Vec3::ZERO),
            lod_dists: [0.0; 4],
            skeleton: None,
        };
        // bone 1: the parasol pole, 1.07 up and turned 90° about Z
        let pole = Mat4::from_rotation_translation(
            glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            Vec3::new(0.0, 0.0, 1.072),
        );
        d.bake_model_transforms(0, &|skin, bi| {
            if skin || bi == 0 {
                Mat4::IDENTITY
            } else {
                pole
            }
        });
        let at = |m: usize| d.lods[0][m].geometries[0].mesh.positions[0];
        let nrm = |m: usize| d.lods[0][m].geometries[0].mesh.normals[0];
        assert_eq!(at(0), Vec3::new(0.0, 0.0, -0.5));
        assert!((at(1) - Vec3::new(0.0, 0.0, 0.572)).length() < 1e-5);
        assert!((nrm(1) - Vec3::Y).length() < 1e-5);
        // skin meshes stay in their bind pose
        assert_eq!(at(2), Vec3::new(0.0, 0.0, -0.5));
    }
}
