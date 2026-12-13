//! Particle effect files (YPT), port of the reading half of `Particle.cs` (`ParticleEffectsList`).
//!
//! A YPT holds a texture dictionary, the particle drawables (models), and three dictionaries of
//! rules: particle rules (`ptxParticleRule`: behaviours, shader variables, drawables), emitter
//! rules (`ptxEmitterRule`: domains and keyframe properties) and effect rules (`ptxEffectRule`:
//! the event emitters tying emitter rules and particle rules together).
//!
//! Behaviours are read generically (type + keyframe properties); the type specific tail data of
//! each behaviour class is not decoded.

use cw_core::error::ResultExt;
use cw_core::glam::{Vec3, Vec4};
use cw_core::{JenkIndex, MetaHash, RawResource, Result, joaat_lower};

use crate::base::{ListHeader, ResourceFileBase};
use crate::drawable::DrawableBase;
use crate::reader::{ResCursor, ResRead, ResourceReader};
use crate::texture::TextureDictionary;

/// Version of legacy YPT resources.
pub const YPT_VERSION: u32 = 68;
/// Version of gen9 YPT resources.
pub const YPT_VERSION_GEN9: u32 = 71;

/// Names of known keyframe properties (`ParticleKeyframeProp.GetName`).
const KEYFRAME_NAMES: &[(u32, &str)] = &[
    (0x30e327d4, "ptxu_Acceleration:m_xyzMinKFP"),
    (0x412a554c, "ptxu_Acceleration:m_xyzMaxKFP"),
    (0x1f641348, "ptxu_Size:m_whdMinKFP"),
    (0x3dc78098, "ptxu_Size:m_whdMaxKFP"),
    (0xa67a1155, "ptxu_Size:m_tblrScalarKFP"),
    (0xd5c0fce5, "ptxu_Size:m_tblrVelScalarKFP"),
    (0xe7af1a2c, "ptxu_MatrixWeight:m_mtxWeightKFP"),
    (0x7fae9df8, "ptxu_Colour:m_rgbaMinKFP"),
    (0x60500691, "ptxu_Colour:m_rgbaMaxKFP"),
    (0x8306b23a, "ptxu_Colour:m_emissiveIntensityKFP"),
    (0x1c256ba4, "ptxu_Rotation:m_initialAngleMinKFP"),
    (0x351ed852, "ptxu_Rotation:m_initialAngleMaxKFP"),
    (0xf0274f77, "ptxu_Rotation:m_angleMinKFP"),
    (0x687b4382, "ptxu_Rotation:m_angleMaxKFP"),
    (0x61532d47, "ptxu_Collision:m_bouncinessKFP"),
    (0x686f965f, "ptxu_Collision:m_bounceDirVarKFP"),
    (0x2946e76f, "ptxu_AnimateTexture:m_animRateKFP"),
    (0xd0ef73c5, "ptxu_Dampening:m_xyzMinKFP"),
    (0x64c7fc25, "ptxu_Dampening:m_xyzMaxKFP"),
    (0x0aadcbef, "ptxu_Wind:m_influenceKFP"),
    (0xfb8eb4e6, "ptxu_Decal:m_dimensionsKFP"),
    (0xa7228870, "ptxu_Decal:m_alphaKFP"),
    (0xe5480b3b, "ptxEffectRule:m_colourTintMinKFP"),
    (0xd7c1e22b, "ptxEffectRule:m_colourTintMaxKFP"),
    (0xce8e57a7, "ptxEffectRule:m_zoomScalarKFP"),
    (0x34d6ded7, "ptxEffectRule:m_dataSphereKFP"),
    (0xff864d6c, "ptxEffectRule:m_dataCapsuleKFP"),
    (0x61c50318, "ptxEmitterRule:m_spawnRateOverTimeKFP"),
    (0xe00e5025, "ptxEmitterRule:m_spawnRateOverDistKFP"),
    (0x9fc4652b, "ptxEmitterRule:m_particleLifeKFP"),
    (0x60855078, "ptxEmitterRule:m_playbackRateScalarKFP"),
    (0xc9fe6abb, "ptxEmitterRule:m_speedScalarKFP"),
    (0x4af0ffa1, "ptxEmitterRule:m_sizeScalarKFP"),
    (0xa83b53f0, "ptxEmitterRule:m_accnScalarKFP"),
    (0xdd18b4f2, "ptxEmitterRule:m_dampeningScalarKFP"),
    (0xe511bc23, "ptxEmitterRule:m_matrixWeightScalarKFP"),
    (0xd2df1fa0, "ptxEmitterRule:m_inheritVelocityKFP"),
    (0x45e377e9, "ptxCreationDomain:m_positionKFP"),
    (0x5e692d43, "ptxCreationDomain:m_rotationKFP"),
    (0x1104051e, "ptxCreationDomain:m_sizeOuterKFP"),
    (0x841ab3da, "ptxCreationDomain:m_sizeInnerKFP"),
    (0x41d49131, "ptxTargetDomain:m_positionKFP"),
    (0x64c6c696, "ptxTargetDomain:m_rotationKFP"),
    (0x13c0cac4, "ptxTargetDomain:m_sizeOuterKFP"),
    (0xe7d61ff7, "ptxTargetDomain:m_sizeInnerKFP"),
    (0xda8c99a6, "ptxu_Light:m_rgbMinKFP"),
    (0x12bbe65e, "ptxu_Light:m_rgbMaxKFP"),
    (0xef500a62, "ptxu_Light:m_intensityKFP"),
    (0x75990186, "ptxu_Light:m_rangeKFP"),
    (0xe364d5b2, "ptxu_Light:m_coronaRgbMinKFP"),
    (0xf8561886, "ptxu_Light:m_coronaRgbMaxKFP"),
    (0xe2c464a6, "ptxu_Light:m_coronaIntensityKFP"),
    (0xc35aaf9b, "ptxu_Light:m_coronaSizeKFP"),
    (0xb9410926, "ptxu_Light:m_coronaFlareKFP"),
    (0xce9adbfd, "ptxu_ZCull:m_heightKFP"),
    (0xea6afaba, "ptxu_ZCull:m_fadeDistKFP"),
    (0x2d0d70b5, "ptxu_Noise:m_posNoiseMinKFP"),
    (0xff31aaf3, "ptxu_Noise:m_posNoiseMaxKFP"),
    (0xf256e579, "ptxu_Noise:m_velNoiseMinKFP"),
    (0x513812a5, "ptxu_Noise:m_velNoiseMaxKFP"),
    (0xd1be590a, "ptxu_Acceleration:m_strengthKFP"),
    (0x72668c6f, "ptxd_Trail:m_texInfoKFP"),
    (0x3c599207, "ptxu_FogVolume:m_rgbTintMinKFP"),
    (0x23f55175, "ptxu_FogVolume:m_rgbTintMaxKFP"),
    (0x3ee8e85e, "ptxu_FogVolume:m_densityRangeKFP"),
    (0xdafe6982, "ptxu_FogVolume:m_scaleMinKFP"),
    (0x5473d2fe, "ptxu_FogVolume:m_scaleMaxKFP"),
    (0x9ef3ceec, "ptxu_FogVolume:m_rotationMinKFP"),
    (0x570dc9cd, "ptxu_FogVolume:m_rotationMaxKFP"),
    (0x68f00338, "ptxAttractorDomain:m_positionKFP"),
    (0x8ace32c2, "ptxAttractorDomain:m_rotationKFP"),
    (0xc248b5c9, "ptxAttractorDomain:m_sizeOuterKFP"),
    (0x851d3d14, "ptxAttractorDomain:m_sizeInnerKFP"),
];

/// Name of a keyframe property hash (known table, then the jenkins index, then hex).
pub fn keyframe_prop_name(hash: u32) -> String {
    if let Some((_, n)) = KEYFRAME_NAMES.iter().find(|(h, _)| *h == hash) {
        return (*n).to_string();
    }
    if hash == 0 {
        return String::new();
    }
    MetaHash(hash).to_string()
}

/// Read a fixed 32 byte, zero terminated string (`PsoChar32`).
fn char32(c: &mut ResCursor<'_>) -> Result<String> {
    let b = c.bytes(32)?;
    let end = b.iter().position(|&x| x == 0).unwrap_or(32);
    Ok(String::from_utf8_lossy(&b[..end]).into_owned())
}

fn ensure(name: &str) {
    if !name.is_empty() {
        JenkIndex::global().ensure(name);
    }
}

/// One keyframe of a property (`ParticleKeyframePropValue`).
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyframeValue {
    /// Time (x) and extra values.
    pub time: Vec4,
    /// Value.
    pub value: Vec4,
}

impl ResRead for KeyframeValue {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            time: c.vec4()?,
            value: c.vec4()?,
        })
    }
}

/// A keyframe property (`ParticleKeyframeProp`, 0x90 bytes).
#[derive(Clone, Debug, Default)]
pub struct KeyframeProp {
    /// Property name hash.
    pub name_hash: u32,
    /// Invert bias link flag.
    pub invert_bias_link: u8,
    /// Random index.
    pub random_index: u8,
    /// Keyframes.
    pub values: Vec<KeyframeValue>,
}

impl KeyframeProp {
    /// Readable property name.
    pub fn name(&self) -> String {
        keyframe_prop_name(self.name_hash)
    }
}

impl ResRead for KeyframeProp {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        c.skip(0x68);
        let name_hash = c.u32()?;
        let invert_bias_link = c.u8()?;
        let random_index = c.u8()?;
        c.skip(2);
        let list: ListHeader = c.read()?;
        c.skip(16);
        let values = list
            .items::<KeyframeValue>(&c.r)
            .context("keyframe values")?;
        Ok(Self {
            name_hash,
            invert_bias_link,
            random_index,
            values,
        })
    }
}

/// Behaviour type (`ParticleBehaviourType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BehaviourType(pub u32);

impl BehaviourType {
    /// Name of the behaviour type ("Age", "Colour", ...), or hex for unknown types.
    pub fn name(&self) -> String {
        match self.0 {
            0xF5B33BAA => "Age",
            0xD63D9F1B => "Acceleration",
            0x6C0719BC => "Velocity",
            0x1EE64552 => "Rotation",
            0x38B60240 => "Size",
            0x052B1293 => "Dampening",
            0x64E5D702 => "MatrixWeight",
            0x928A1C45 => "Collision",
            0xECA84C1E => "AnimateTexture",
            0x164AEA72 => "Colour",
            0x68FA73F5 => "Sprite",
            0x38B63978 => "Wind",
            0x0544C710 => "Light",
            0x6232E25A => "Model",
            0x8F3B6036 => "Decal",
            0xA35C721F => "ZCull",
            0xB77FED19 => "Noise",
            0x25AC9437 => "Attractor",
            0xC57377F8 => "Trail",
            0xA05DA63E => "FogVolume",
            0xD4594BEF => "River",
            0xA2D6DC3F => "DecalPool",
            0xDF229542 => "Liquid",
            h => return format!("0x{h:08X}"),
        }
        .to_string()
    }
}

/// A behaviour of a particle rule (`ParticleBehaviour`, base fields only).
#[derive(Clone, Debug)]
pub struct Behaviour {
    /// Behaviour type.
    pub kind: BehaviourType,
    /// Keyframe properties.
    pub keyframe_props: Vec<KeyframeProp>,
}

impl ResRead for Behaviour {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        c.skip(8);
        let kind = BehaviourType(c.u32()?);
        c.skip(4);
        let list: ListHeader = c.read()?;
        let keyframe_props = list
            .pointers::<KeyframeProp>(&c.r)
            .context("behaviour keyframes")?;
        Ok(Self {
            kind,
            keyframe_props,
        })
    }
}

/// A shader variable value (`ParticleShaderVar` subclasses).
#[derive(Clone, Debug)]
pub enum ShaderVarValue {
    /// Vector2 / Vector4 variable.
    Vector(Vec4),
    /// Texture reference (name hash and name).
    Texture {
        /// Hash of the texture name.
        hash: u32,
        /// Texture name.
        name: String,
    },
    /// Keyframed variable: (time, value, unknown) triples.
    Keyframe(Vec<[f32; 3]>),
    /// Unknown type.
    Unknown,
}

/// A shader variable of a particle rule.
#[derive(Clone, Debug)]
pub struct ShaderVar {
    /// Variable name hash.
    pub name_hash: u32,
    /// Variable type (2 = Vector2, 4 = Vector4, 6 = Texture, 7 = Keyframe).
    pub var_type: u8,
    /// Value.
    pub value: ShaderVarValue,
}

impl ShaderVar {
    /// Type name.
    pub fn type_name(&self) -> &'static str {
        match self.var_type {
            2 => "Vector2",
            4 => "Vector4",
            6 => "Texture",
            7 => "Keyframe",
            _ => "Unknown",
        }
    }
}

impl ResRead for ShaderVar {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        c.skip(16);
        let name_hash = c.u32()?;
        let var_type = c.u8()?;
        c.skip(3);
        // ShaderVarID, flags and padding
        c.skip(8);
        let value = match var_type {
            2 | 4 => {
                c.skip(16);
                ShaderVarValue::Vector(c.vec4()?)
            }
            6 => {
                c.skip(8);
                let _tex = c.u64()?;
                let name_ptr = c.u64()?;
                let hash = c.u32()?;
                ShaderVarValue::Texture {
                    hash,
                    name: r.string_at(name_ptr)?,
                }
            }
            7 => {
                c.skip(8);
                let list: ListHeader = c.read()?;
                let mut items = Vec::new();
                for i in 0..list.len() {
                    let mut ic = r.at(list.ptr + (i * 0x20) as u64);
                    let a = ic.f32()?;
                    let b = ic.f32()?;
                    ic.skip(8);
                    let d = ic.f32()?;
                    items.push([a, b, d]);
                }
                ShaderVarValue::Keyframe(items)
            }
            _ => ShaderVarValue::Unknown,
        };
        Ok(Self {
            name_hash,
            var_type,
            value,
        })
    }
}

/// A bias link of a particle rule (`ParticleRuleBiasLink`).
#[derive(Clone, Debug, Default)]
pub struct BiasLink {
    /// Link name.
    pub name: String,
    /// Keyframe property name hashes.
    pub keyframe_prop_ids: Vec<u32>,
    /// Random index.
    pub random_index: u8,
}

impl ResRead for BiasLink {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let name = char32(c)?;
        c.skip(32);
        let list: ListHeader = c.read()?;
        let random_index = c.u8()?;
        c.skip(7);
        Ok(Self {
            name,
            keyframe_prop_ids: list.u32s(&c.r)?,
            random_index,
        })
    }
}

/// An effect spawned by a particle rule (`ParticleEffectSpawner`).
#[derive(Clone, Debug, Default)]
pub struct EffectSpawner {
    /// Minimum duration scalar.
    pub duration_scalar_min: f32,
    /// Minimum playback rate scalar.
    pub playback_rate_scalar_min: f32,
    /// Minimum zoom scalar.
    pub zoom_scalar_min: f32,
    /// Maximum duration scalar.
    pub duration_scalar_max: f32,
    /// Maximum playback rate scalar.
    pub playback_rate_scalar_max: f32,
    /// Maximum zoom scalar.
    pub zoom_scalar_max: f32,
    /// Name of the spawned effect rule (empty = none).
    pub effect_rule_name: String,
    /// Trigger info.
    pub trigger_info: f32,
    /// Inherits point life.
    pub inherits_point_life: u8,
    /// Tracks point position.
    pub tracks_point_pos: u8,
    /// Tracks point direction.
    pub tracks_point_dir: u8,
    /// Tracks negative point direction.
    pub tracks_point_neg_dir: u8,
}

impl ResRead for EffectSpawner {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        c.skip(0x18);
        let duration_scalar_min = c.f32()?;
        let playback_rate_scalar_min = c.f32()?;
        c.skip(4);
        let zoom_scalar_min = c.f32()?;
        c.skip(16);
        let duration_scalar_max = c.f32()?;
        let playback_rate_scalar_max = c.f32()?;
        c.skip(4);
        let zoom_scalar_max = c.f32()?;
        c.skip(16);
        let _rule = c.u64()?;
        let name_ptr = c.u64()?;
        let trigger_info = c.f32()?;
        let inherits_point_life = c.u8()?;
        let tracks_point_pos = c.u8()?;
        let tracks_point_dir = c.u8()?;
        let tracks_point_neg_dir = c.u8()?;
        Ok(Self {
            duration_scalar_min,
            playback_rate_scalar_min,
            zoom_scalar_min,
            duration_scalar_max,
            playback_rate_scalar_max,
            zoom_scalar_max,
            effect_rule_name: c.r.string_at(name_ptr)?,
            trigger_info,
            inherits_point_life,
            tracks_point_pos,
            tracks_point_dir,
            tracks_point_neg_dir,
        })
    }
}

/// A drawable referenced by a particle rule (`ParticleDrawable`).
#[derive(Clone, Debug, Default)]
pub struct ParticleDrawable {
    /// Bound box width.
    pub bound_box_width: f32,
    /// Bound box height.
    pub bound_box_height: f32,
    /// Bound box depth.
    pub bound_box_depth: f32,
    /// Bounding sphere radius.
    pub bounding_sphere_radius: f32,
    /// Drawable name.
    pub name: String,
    /// Drawable name hash (key into the drawable dictionary).
    pub name_hash: u32,
}

impl ResRead for ParticleDrawable {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let bound_box_width = c.f32()?;
        let bound_box_height = c.f32()?;
        let bound_box_depth = c.f32()?;
        let bounding_sphere_radius = c.f32()?;
        let name_ptr = c.u64()?;
        let _drawable = c.u64()?;
        let name_hash = c.u32()?;
        c.skip(12);
        let name = c.r.string_at(name_ptr)?;
        ensure(&name);
        Ok(Self {
            bound_box_width,
            bound_box_height,
            bound_box_depth,
            bounding_sphere_radius,
            name,
            name_hash,
        })
    }
}

/// A particle rule (`ParticleRule`, `ptxParticleRule`).
#[derive(Clone, Debug, Default)]
pub struct ParticleRule {
    /// Rule name.
    pub name: String,
    /// Hash of the lowercase name.
    pub name_hash: u32,
    /// Reference count.
    pub ref_count: u32,
    /// Spawner at a ratio of the particle life.
    pub effect_spawner_at_ratio: EffectSpawner,
    /// Spawner on collision.
    pub effect_spawner_on_collision: EffectSpawner,
    /// Cull mode.
    pub cull_mode: i32,
    /// Blend set.
    pub blend_set: i32,
    /// Lighting mode.
    pub lighting_mode: i32,
    /// Depth write.
    pub depth_write: u8,
    /// Depth test.
    pub depth_test: u8,
    /// Alpha blend.
    pub alpha_blend: u8,
    /// File version.
    pub file_version: f32,
    /// First texture frame.
    pub tex_frame_id_min: u32,
    /// Last texture frame.
    pub tex_frame_id_max: u32,
    /// All behaviours.
    pub all_behaviours: Vec<Behaviour>,
    /// Init behaviours.
    pub init_behaviours: Vec<Behaviour>,
    /// Update behaviours.
    pub update_behaviours: Vec<Behaviour>,
    /// Update-finalize behaviours.
    pub update_finalize_behaviours: Vec<Behaviour>,
    /// Draw behaviours.
    pub draw_behaviours: Vec<Behaviour>,
    /// Bias links.
    pub bias_links: Vec<BiasLink>,
    /// Shader file name.
    pub shader_file: String,
    /// Shader technique name.
    pub shader_technique: String,
    /// Shader template technique id.
    pub shader_template_technique_id: u32,
    /// Diffuse mode.
    pub diffuse_mode: u32,
    /// Projection mode.
    pub projection_mode: u32,
    /// Is lit.
    pub is_lit: u8,
    /// Is soft.
    pub is_soft: u8,
    /// Is screen space.
    pub is_screen_space: u8,
    /// Is refract.
    pub is_refract: u8,
    /// Is normal spec.
    pub is_normal_spec: u8,
    /// Shader variables.
    pub shader_vars: Vec<ShaderVar>,
    /// Hash of the shader template name.
    pub shader_template_hash_name: u32,
    /// Drawables.
    pub drawables: Vec<ParticleDrawable>,
    /// Sort type.
    pub sort_type: u8,
    /// Draw type.
    pub draw_type: u8,
    /// Flags.
    pub flags: u8,
    /// Runtime flags.
    pub runtime_flags: u8,
}

impl ResRead for ParticleRule {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        c.skip(16);
        let ref_count = c.u32()?;
        c.skip(4);
        c.skip(8); // UIData
        let effect_spawner_at_ratio: EffectSpawner = c.read().context("spawner at ratio")?;
        let effect_spawner_on_collision: EffectSpawner =
            c.read().context("spawner on collision")?;
        let cull_mode = c.i32()?;
        let blend_set = c.i32()?;
        let lighting_mode = c.i32()?;
        let depth_write = c.u8()?;
        let depth_test = c.u8()?;
        let alpha_blend = c.u8()?;
        c.skip(5);
        let file_version = c.f32()?;
        let tex_frame_id_min = c.u32()?;
        let tex_frame_id_max = c.u32()?;
        let name_ptr = c.u64()?;
        let mut lists = Vec::new();
        for _ in 0..5 {
            let h: ListHeader = c.read()?;
            lists.push(h.pointers::<Behaviour>(&r).context("behaviours")?);
        }
        c.skip(16); // ReleaseBehaviours
        let bias: ListHeader = c.read()?;
        c.skip(24); // PointPool, FuncTable x2
        c.skip(8); // VFT2
        let shader_file_ptr = c.u64()?;
        let shader_technique_ptr = c.u64()?;
        c.skip(8); // ShaderTemplate
        let shader_template_technique_id = c.u32()?;
        c.skip(4);
        c.skip(8); // VFT3
        let diffuse_mode = c.u32()?;
        let projection_mode = c.u32()?;
        let is_lit = c.u8()?;
        let is_soft = c.u8()?;
        let is_screen_space = c.u8()?;
        let is_refract = c.u8()?;
        let is_normal_spec = c.u8()?;
        c.skip(3);
        let vars: ListHeader = c.read()?;
        c.skip(8);
        let shader_template_hash_name = c.u32()?;
        c.skip(4);
        let drawables: ListHeader = c.read()?;
        let sort_type = c.u8()?;
        let draw_type = c.u8()?;
        let flags = c.u8()?;
        let runtime_flags = c.u8()?;

        let name = r.string_at(name_ptr)?;
        ensure(&name);
        let mut it = lists.into_iter();
        Ok(Self {
            name_hash: joaat_lower(&name),
            name,
            ref_count,
            effect_spawner_at_ratio,
            effect_spawner_on_collision,
            cull_mode,
            blend_set,
            lighting_mode,
            depth_write,
            depth_test,
            alpha_blend,
            file_version,
            tex_frame_id_min,
            tex_frame_id_max,
            all_behaviours: it.next().unwrap_or_default(),
            init_behaviours: it.next().unwrap_or_default(),
            update_behaviours: it.next().unwrap_or_default(),
            update_finalize_behaviours: it.next().unwrap_or_default(),
            draw_behaviours: it.next().unwrap_or_default(),
            bias_links: bias.items(&r).context("bias links")?,
            shader_file: r.string_at(shader_file_ptr)?,
            shader_technique: r.string_at(shader_technique_ptr)?,
            shader_template_technique_id,
            diffuse_mode,
            projection_mode,
            is_lit,
            is_soft,
            is_screen_space,
            is_refract,
            is_normal_spec,
            shader_vars: vars.pointers(&r).context("shader vars")?,
            shader_template_hash_name,
            drawables: drawables.items(&r).context("rule drawables")?,
            sort_type,
            draw_type,
            flags,
            runtime_flags,
        })
    }
}

/// One evolution's keyframes of an evolved property (`ParticleEvolvedKeyframes`).
#[derive(Clone, Debug, Default)]
pub struct EvolvedKeyframes {
    /// Index of the evolution (into the effect rule's evolution names).
    pub evolution_id: i32,
    /// This is the LOD evolution (driven by the camera distance).
    pub is_lod_evolution: bool,
    /// Keyframes over the same time axis as the base property (`time.x` is the life ratio).
    pub keyframes: Vec<KeyframeValue>,
}

impl ResRead for EvolvedKeyframes {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let list: ListHeader = c.read()?;
        c.skip(16);
        let evolution_id = c.i32()?;
        let is_lod_evolution = c.u8()? != 0;
        c.skip(3 + 8);
        Ok(Self {
            evolution_id,
            is_lod_evolution,
            keyframes: list.items(&c.r).context("evolved keyframes")?,
        })
    }
}

/// A keyframe property changed by evolutions (`ParticleEvolvedKeyframeProps`).
#[derive(Clone, Debug, Default)]
pub struct EvolvedProp {
    /// Hash of the keyframe property name (`ptxu_Size:m_whdMinKFP` and so on).
    pub name_hash: u32,
    /// Blend mode (0 = add, 1 = multiply, as the game's `ptxEvolvedKeyframeProp` modes).
    pub blend_mode: u32,
    /// Keyframes per evolution.
    pub evolved: Vec<EvolvedKeyframes>,
}

impl EvolvedProp {
    /// Readable property name.
    pub fn name(&self) -> String {
        keyframe_prop_name(self.name_hash)
    }
}

impl ResRead for EvolvedProp {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let list: ListHeader = c.read()?;
        let name_hash = c.u32()?;
        let blend_mode = c.u32()?;
        Ok(Self {
            name_hash,
            blend_mode,
            evolved: list.items(&c.r).context("evolved props")?,
        })
    }
}

/// Evolution names and the keyframe properties they change (`ParticleEvolutionList`).
#[derive(Clone, Debug, Default)]
pub struct EvolutionList {
    /// Evolution names.
    pub evolutions: Vec<String>,
    /// Number of evolved keyframe property sets.
    pub evolved_keyframe_props: usize,
    /// Number of evolved keyframe property map entries.
    pub evolved_keyframe_prop_map: usize,
    /// The evolved keyframe properties.
    pub props: Vec<EvolvedProp>,
}

impl ResRead for EvolutionList {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        let evo: ListHeader = c.read()?;
        let props: ListHeader = c.read()?;
        c.skip(8);
        let map: ListHeader = c.read()?;
        let mut evolutions = Vec::new();
        for i in 0..evo.len() {
            let p = r.u64s(evo.ptr + (i * 24) as u64, 1)?;
            evolutions.push(r.string_at(p.first().copied().unwrap_or(0))?);
        }
        let prop_list = props.items(&r).context("evolved key props")?;
        Ok(Self {
            evolutions,
            evolved_keyframe_props: props.len(),
            evolved_keyframe_prop_map: map.len(),
            props: prop_list,
        })
    }
}

/// An event emitter of an effect rule (`ParticleEventEmitter`).
#[derive(Clone, Debug, Default)]
pub struct EventEmitter {
    /// Index in the effect rule.
    pub index: u32,
    /// Event type (0 = emitter, 1 = effect).
    pub event_type: u32,
    /// Start ratio.
    pub start_ratio: f32,
    /// End ratio.
    pub end_ratio: f32,
    /// Emitter rule name.
    pub emitter_rule_name: String,
    /// Particle rule name.
    pub particle_rule_name: String,
    /// Minimum playback rate scalar.
    pub playback_rate_scalar_min: f32,
    /// Maximum playback rate scalar.
    pub playback_rate_scalar_max: f32,
    /// Minimum zoom scalar.
    pub zoom_scalar_min: f32,
    /// Maximum zoom scalar.
    pub zoom_scalar_max: f32,
    /// Minimum colour tint (ABGR).
    pub colour_tint_min: u32,
    /// Maximum colour tint (ABGR).
    pub colour_tint_max: u32,
    /// Evolutions.
    pub evolution_list: Option<EvolutionList>,
}

impl ResRead for EventEmitter {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        c.skip(8);
        let index = c.u32()?;
        let event_type = c.u32()?;
        let start_ratio = c.f32()?;
        let end_ratio = c.f32()?;
        let evo_ptr = c.u64()?;
        c.skip(16);
        let emitter_name_ptr = c.u64()?;
        let particle_name_ptr = c.u64()?;
        c.skip(16); // rule pointers
        let playback_rate_scalar_min = c.f32()?;
        let playback_rate_scalar_max = c.f32()?;
        let zoom_scalar_min = c.f32()?;
        let zoom_scalar_max = c.f32()?;
        let colour_tint_min = c.u32()?;
        let colour_tint_max = c.u32()?;
        let emitter_rule_name = r.string_at(emitter_name_ptr)?;
        let particle_rule_name = r.string_at(particle_name_ptr)?;
        ensure(&emitter_rule_name);
        ensure(&particle_rule_name);
        Ok(Self {
            index,
            event_type,
            start_ratio,
            end_ratio,
            emitter_rule_name,
            particle_rule_name,
            playback_rate_scalar_min,
            playback_rate_scalar_max,
            zoom_scalar_min,
            zoom_scalar_max,
            colour_tint_min,
            colour_tint_max,
            evolution_list: r.read_at(evo_ptr).context("event evolutions")?,
        })
    }
}

/// An effect rule (`ParticleEffectRule`, `ptxEffectRule`).
#[derive(Clone, Debug, Default)]
pub struct EffectRule {
    /// Rule name.
    pub name: String,
    /// Hash of the lowercase name.
    pub name_hash: u32,
    /// Reference count.
    pub ref_count: u64,
    /// File version.
    pub file_version: f32,
    /// Event emitters.
    pub event_emitters: Vec<EventEmitter>,
    /// Evolutions.
    pub evolution_list: Option<EvolutionList>,
    /// Number of loops.
    pub num_loops: i32,
    /// Sort events by distance.
    pub sort_events_by_distance: u8,
    /// Draw list id.
    pub draw_list_id: u8,
    /// Is short lived.
    pub is_short_lived: u8,
    /// Has no shadows.
    pub has_no_shadows: u8,
    /// Random offset position.
    pub random_offset_pos: Vec3,
    /// Pre-update time.
    pub pre_update_time: f32,
    /// Pre-update time interval.
    pub pre_update_time_interval: f32,
    /// Minimum duration.
    pub duration_min: f32,
    /// Maximum duration.
    pub duration_max: f32,
    /// Minimum playback rate scalar.
    pub playback_rate_scalar_min: f32,
    /// Maximum playback rate scalar.
    pub playback_rate_scalar_max: f32,
    /// Viewport culling mode.
    pub viewport_culling_mode: u8,
    /// Distance culling mode.
    pub distance_culling_mode: u8,
    /// Viewport culling sphere offset.
    pub viewport_culling_sphere_offset: Vec3,
    /// Viewport culling sphere radius.
    pub viewport_culling_sphere_radius: f32,
    /// Distance culling fade distance.
    pub distance_culling_fade_dist: f32,
    /// Distance culling cull distance.
    pub distance_culling_cull_dist: f32,
    /// LOD evolution distance min.
    pub lod_evo_distance_min: f32,
    /// LOD evolution distance max.
    pub lod_evo_distance_max: f32,
    /// Collision range.
    pub collision_range: f32,
    /// Collision probe distance.
    pub collision_probe_distance: f32,
    /// Collision type.
    pub collision_type: u8,
    /// Share entity collisions.
    pub share_entity_collisions: u8,
    /// Only use BVH collisions.
    pub only_use_bvh_collisions: u8,
    /// Game flags.
    pub game_flags: u8,
    /// Colour tint min, colour tint max, zoom scalar, data sphere, data capsule.
    pub keyframe_props: Vec<KeyframeProp>,
    /// Colour tint max enabled.
    pub colour_tint_max_enable: u8,
    /// Uses a data volume.
    pub use_data_volume: u8,
    /// Data volume type.
    pub data_volume_type: u8,
    /// Zoom level.
    pub zoom_level: f32,
}

impl ResRead for EffectRule {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        c.skip(8);
        c.skip(8);
        let ref_count = c.u64()?;
        let file_version = c.f32()?;
        c.skip(4);
        let name_ptr = c.u64()?;
        c.skip(8); // EffectList
        c.skip(8); // VFT2 + unused
        let emitters_ptr = c.u64()?;
        let emitters_count = c.u16()?;
        c.skip(2 + 4);
        let evo_ptr = c.u64()?;
        let num_loops = c.i32()?;
        let sort_events_by_distance = c.u8()?;
        let draw_list_id = c.u8()?;
        let is_short_lived = c.u8()?;
        let has_no_shadows = c.u8()?;
        c.skip(8);
        let random_offset_pos = c.vec3()?;
        c.skip(4);
        let pre_update_time = c.f32()?;
        let pre_update_time_interval = c.f32()?;
        let duration_min = c.f32()?;
        let duration_max = c.f32()?;
        let playback_rate_scalar_min = c.f32()?;
        let playback_rate_scalar_max = c.f32()?;
        let viewport_culling_mode = c.u8()?;
        c.skip(3);
        let distance_culling_mode = c.u8()?;
        c.skip(3);
        let viewport_culling_sphere_offset = c.vec3()?;
        c.skip(4);
        let viewport_culling_sphere_radius = c.f32()?;
        let distance_culling_fade_dist = c.f32()?;
        let distance_culling_cull_dist = c.f32()?;
        let lod_evo_distance_min = c.f32()?;
        let lod_evo_distance_max = c.f32()?;
        let collision_range = c.f32()?;
        let collision_probe_distance = c.f32()?;
        let collision_type = c.u8()?;
        let share_entity_collisions = c.u8()?;
        let only_use_bvh_collisions = c.u8()?;
        let game_flags = c.u8()?;
        let mut keyframe_props = Vec::new();
        for _ in 0..5 {
            keyframe_props.push(c.read::<KeyframeProp>().context("effect keyframe")?);
        }
        c.skip(8 + 2 + 2 + 4);
        let colour_tint_max_enable = c.u8()?;
        let use_data_volume = c.u8()?;
        let data_volume_type = c.u8()?;
        c.skip(1 + 4);
        let zoom_level = c.f32()?;
        let name = r.string_at(name_ptr)?;
        ensure(&name);
        let event_emitters = r
            .read_pointer_array::<EventEmitter>(emitters_ptr, emitters_count as usize)
            .context("event emitters")?;
        Ok(Self {
            name_hash: joaat_lower(&name),
            name,
            ref_count,
            file_version,
            event_emitters,
            evolution_list: r.read_at(evo_ptr).context("effect evolutions")?,
            num_loops,
            sort_events_by_distance,
            draw_list_id,
            is_short_lived,
            has_no_shadows,
            random_offset_pos,
            pre_update_time,
            pre_update_time_interval,
            duration_min,
            duration_max,
            playback_rate_scalar_min,
            playback_rate_scalar_max,
            viewport_culling_mode,
            distance_culling_mode,
            viewport_culling_sphere_offset,
            viewport_culling_sphere_radius,
            distance_culling_fade_dist,
            distance_culling_cull_dist,
            lod_evo_distance_min,
            lod_evo_distance_max,
            collision_range,
            collision_probe_distance,
            collision_type,
            share_entity_collisions,
            only_use_bvh_collisions,
            game_flags,
            keyframe_props,
            colour_tint_max_enable,
            use_data_volume,
            data_volume_type,
            zoom_level,
        })
    }
}

/// A particle domain (`ParticleDomain`, first fields only).
#[derive(Clone, Debug, Default)]
pub struct Domain {
    /// Index of this domain in the emitter rule.
    pub index: u32,
    /// 0 = Box, 1 = Sphere, 2 = Cylinder, 3 = Attractor.
    pub domain_type: u8,
    /// World space.
    pub is_world_space: u8,
    /// Point relative.
    pub is_point_relative: u8,
    /// Creation relative.
    pub is_creation_relative: u8,
    /// Target relative.
    pub is_target_relative: u8,
    /// Position, rotation, outer size and inner size keyframe properties.
    pub keyframe_props: Vec<KeyframeProp>,
}

impl Domain {
    /// Domain type name.
    pub fn type_name(&self) -> &'static str {
        match self.domain_type {
            0 => "Box",
            1 => "Sphere",
            2 => "Cylinder",
            3 => "Attractor",
            _ => "Unknown",
        }
    }
}

impl ResRead for Domain {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        c.skip(8);
        let index = c.u32()?;
        let domain_type = c.u8()?;
        c.skip(3);
        let is_world_space = c.u8()?;
        let is_point_relative = c.u8()?;
        let is_creation_relative = c.u8()?;
        let is_target_relative = c.u8()?;
        c.skip(4);
        let mut keyframe_props = Vec::new();
        for _ in 0..4 {
            keyframe_props.push(c.read::<KeyframeProp>().context("domain keyframe")?);
        }
        Ok(Self {
            index,
            domain_type,
            is_world_space,
            is_point_relative,
            is_creation_relative,
            is_target_relative,
            keyframe_props,
        })
    }
}

/// An emitter rule (`ParticleEmitterRule`, `ptxEmitterRule`).
#[derive(Clone, Debug, Default)]
pub struct EmitterRule {
    /// Rule name.
    pub name: String,
    /// Hash of the lowercase name.
    pub name_hash: u32,
    /// Reference count.
    pub ref_count: u32,
    /// File version.
    pub file_version: f32,
    /// Creation domain.
    pub creation_domain: Option<Domain>,
    /// Target domain.
    pub target_domain: Option<Domain>,
    /// Attractor domain.
    pub attractor_domain: Option<Domain>,
    /// The ten keyframe properties.
    pub keyframe_props: Vec<KeyframeProp>,
    /// One shot flag.
    pub is_one_shot: u8,
}

impl ResRead for EmitterRule {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        c.skip(16);
        let ref_count = c.u32()?;
        c.skip(4);
        let file_version = c.f32()?;
        c.skip(4);
        let name_ptr = c.u64()?;
        c.skip(16); // LastEvoList, UIData
        let creation = c.u64()?;
        c.skip(8);
        let target = c.u64()?;
        c.skip(8);
        let attractor = c.u64()?;
        c.skip(24);
        let mut keyframe_props = Vec::new();
        for _ in 0..10 {
            keyframe_props.push(c.read::<KeyframeProp>().context("emitter keyframe")?);
        }
        c.skip(8 + 2 + 2 + 4);
        let is_one_shot = c.u8()?;
        let name = r.string_at(name_ptr)?;
        ensure(&name);
        Ok(Self {
            name_hash: joaat_lower(&name),
            name,
            ref_count,
            file_version,
            creation_domain: r.read_at(creation).context("creation domain")?,
            target_domain: r.read_at(target).context("target domain")?,
            attractor_domain: r.read_at(attractor).context("attractor domain")?,
            keyframe_props,
            is_one_shot,
        })
    }
}

/// A particle effects list: the root block of a YPT (`ParticleEffectsList`).
#[derive(Clone, Debug, Default)]
pub struct ParticleEffectsList {
    /// List name.
    pub name: String,
    /// Embedded textures.
    pub texture_dictionary: Option<TextureDictionary>,
    /// Name hashes of the drawables.
    pub drawable_hashes: Vec<u32>,
    /// The particle drawables (same order as the hashes).
    pub drawables: Vec<Option<DrawableBase>>,
    /// Name hashes of the particle rules.
    pub particle_rule_hashes: Vec<u32>,
    /// Particle rules.
    pub particle_rules: Vec<ParticleRule>,
    /// Effect rules (sorted by name like `YptFile.AllEffects`).
    pub effect_rules: Vec<EffectRule>,
    /// Emitter rules.
    pub emitter_rules: Vec<EmitterRule>,
}

impl ParticleEffectsList {
    /// Parse a YPT resource.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let r = ResourceReader::new(res).with_gen9(res.version == YPT_VERSION_GEN9);
        r.root()
            .read::<ParticleEffectsList>()
            .context("reading particle effects list")
    }

    /// Effect rule by name (case-insensitive).
    pub fn effect(&self, name: &str) -> Option<&EffectRule> {
        let h = joaat_lower(name);
        self.effect_rules.iter().find(|e| e.name_hash == h)
    }

    /// Particle rule by name (case-insensitive).
    pub fn particle_rule(&self, name: &str) -> Option<&ParticleRule> {
        let h = joaat_lower(name);
        self.particle_rules.iter().find(|e| e.name_hash == h)
    }

    /// Emitter rule by name (case-insensitive).
    pub fn emitter_rule(&self, name: &str) -> Option<&EmitterRule> {
        let h = joaat_lower(name);
        self.emitter_rules.iter().find(|e| e.name_hash == h)
    }
}

/// Header of a rule dictionary (0x20 bytes) followed by the hash list and the rule pointer list.
fn read_rule_dict<T: ResRead>(r: &ResourceReader<'_>, ptr: u64) -> Result<(Vec<u32>, Vec<T>)> {
    if ptr == 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut c = r.at(ptr);
    c.skip(0x20);
    let hashes: ListHeader = c.read()?;
    let rules: ListHeader = c.read()?;
    Ok((hashes.u32s(r)?, rules.pointers::<T>(r)?))
}

impl ResRead for ParticleEffectsList {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        let _base: ResourceFileBase = c.read()?;
        let name_ptr = c.u64()?;
        c.skip(8);
        let texture_ptr = c.u64()?;
        c.skip(8);
        let drawable_ptr = c.u64()?;
        let particle_rule_ptr = c.u64()?;
        c.skip(8);
        // CodeWalker reads the effect rule dictionary from the first of these two pointers
        let effect_rule_ptr = c.u64()?;
        let emitter_rule_ptr = c.u64()?;

        let name = r.string_at(name_ptr)?;
        let texture_dictionary = r
            .read_at::<TextureDictionary>(texture_ptr)
            .context("particle textures")?;

        // DrawablePtfxDictionary
        let (mut drawable_hashes, mut drawables) = (Vec::new(), Vec::new());
        if drawable_ptr != 0 {
            let mut dc = r.at(drawable_ptr);
            dc.skip(0x10 + 0x10);
            let hashes_ptr = dc.u64()?;
            let hashes_count = dc.u16()?;
            dc.skip(6);
            let drawables_ptr = dc.u64()?;
            let drawables_count = dc.u16()?;
            drawable_hashes = r.u32s(hashes_ptr, hashes_count as usize)?;
            drawables = r
                .read_pointer_array_opt::<DrawableBase>(drawables_ptr, drawables_count as usize)
                .context("particle drawables")?;
        }

        let (particle_rule_hashes, particle_rules) =
            read_rule_dict::<ParticleRule>(&r, particle_rule_ptr).context("particle rules")?;
        let (_, mut effect_rules) =
            read_rule_dict::<EffectRule>(&r, effect_rule_ptr).context("effect rules")?;
        let (_, emitter_rules) =
            read_rule_dict::<EmitterRule>(&r, emitter_rule_ptr).context("emitter rules")?;
        effect_rules.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self {
            name,
            texture_dictionary,
            drawable_hashes,
            drawables,
            particle_rule_hashes,
            particle_rules,
            effect_rules,
            emitter_rules,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Preview simulation
// ---------------------------------------------------------------------------------------------

/// Evaluate a keyframe property at `t` (piecewise linear over the key times in `time.x`,
/// clamped at both ends). An empty property gives zero.
pub fn eval_keyframes(k: &KeyframeProp, t: f32) -> Vec4 {
    let v = &k.values;
    let (Some(first), Some(last)) = (v.first(), v.last()) else {
        return Vec4::ZERO;
    };
    if t <= first.time.x {
        return first.value;
    }
    if t >= last.time.x {
        return last.value;
    }
    for w in v.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if t >= a.time.x && t <= b.time.x {
            let span = (b.time.x - a.time.x).max(1e-6);
            return a.value.lerp(b.value, (t - a.time.x) / span);
        }
    }
    last.value
}

/// Evaluate `k` at `t` with the evolutions of `evo` applied (`ptxEvolvedKeyframeProp`). Evolution
/// `i` has the value `values[i]` (0..1); the LOD evolution takes `lod`. Blend mode 0 adds each
/// evolved curve scaled by its evolution value, any other mode blends from the base curve towards
/// the evolved curve by that value. An evolution at 0 leaves the base value. CodeWalker only
/// reads and shows this data; the blend is an approximation of the game's.
pub fn eval_evolved(
    k: &KeyframeProp,
    t: f32,
    evo: Option<&EvolutionList>,
    values: &[f32],
    lod: f32,
) -> Vec4 {
    let mut v = eval_keyframes(k, t);
    let Some(p) = evo.and_then(|e| e.props.iter().find(|p| p.name_hash == k.name_hash)) else {
        return v;
    };
    for ek in &p.evolved {
        let w = if ek.is_lod_evolution {
            lod
        } else {
            values
                .get(ek.evolution_id.max(0) as usize)
                .copied()
                .unwrap_or(0.0)
        }
        .clamp(0.0, 1.0);
        if w <= 0.0 || ek.keyframes.is_empty() {
            continue;
        }
        let e = eval_keyframes(
            &KeyframeProp {
                values: ek.keyframes.clone(),
                ..Default::default()
            },
            t,
        );
        v = if p.blend_mode == 0 {
            v + e * w
        } else {
            v.lerp(e, w)
        };
    }
    v
}

/// Keyframe property of a behaviour (or of any slice of behaviours) by its name hash.
fn find_kfp(behaviours: &[Behaviour], hash: u32) -> Option<&KeyframeProp> {
    behaviours
        .iter()
        .flat_map(|b| b.keyframe_props.iter())
        .find(|k| k.name_hash == hash)
}

/// A particle of the preview simulation.
#[derive(Clone, Copy, Debug)]
struct SimParticle {
    pos: Vec3,
    vel: Vec3,
    age: f32,
    life: f32,
    /// Random value in 0..1 picking between the min and max keyframe properties.
    rnd: f32,
    /// Particle rule index.
    rule: usize,
    /// Index of the event emitter that spawned it (for the evolutions that apply to it).
    event: usize,
    size_scalar: f32,
}

/// A billboard produced by [`ParticleSim::sprites`].
#[derive(Clone, Copy, Debug)]
pub struct SimSprite {
    /// Centre.
    pub pos: Vec3,
    /// Width and height.
    pub size: [f32; 2],
    /// Linear RGBA in 0..1.
    pub colour: [f32; 4],
    /// Particle rule index.
    pub rule: usize,
}

/// Small deterministic random number generator.
#[derive(Clone, Copy, Debug)]
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        ((self.0 >> 8) as f32) / 16_777_216.0
    }
    fn signed(&mut self) -> f32 {
        self.next() * 2.0 - 1.0
    }
}

/// A simple CPU simulation of an effect rule for previews: each event emitter spawns particles
/// from its creation domain at the emitter rule's spawn rate; particles move with the target
/// direction and speed, the acceleration and dampening behaviours, and take size and colour from
/// the size and colour behaviours over their life. It approximates the game (evolutions are blended by [`eval_evolved`]; no
/// collisions, wind, noise or matrix weights).
#[derive(Clone, Debug)]
pub struct ParticleSim {
    particles: Vec<SimParticle>,
    accum: Vec<f32>,
    /// Effect time in seconds.
    pub time: f32,
    /// Value (0..1) of each evolution of the effect, by the index in the effect's evolution
    /// names ([`evolution_names`]). Missing entries count as 0.
    pub evolutions: Vec<f32>,
    /// Value (0..1) of the LOD evolution (the game derives it from the camera distance between
    /// the effect's LOD evolution distances).
    pub lod_evolution: f32,
    rng: Rng,
}

/// Names of the evolutions of an effect: its own list, else the first event emitter list with
/// names.
pub fn evolution_names(effect: &EffectRule) -> Vec<String> {
    effect
        .evolution_list
        .iter()
        .chain(
            effect
                .event_emitters
                .iter()
                .filter_map(|e| e.evolution_list.as_ref()),
        )
        .find(|l| !l.evolutions.is_empty())
        .map(|l| l.evolutions.clone())
        .unwrap_or_default()
}

/// Cap on live particles in the preview.
const SIM_MAX: usize = 4000;

impl Default for ParticleSim {
    fn default() -> Self {
        Self::new()
    }
}

impl ParticleSim {
    /// Empty simulation.
    pub fn new() -> Self {
        Self {
            particles: Vec::new(),
            accum: Vec::new(),
            time: 0.0,
            evolutions: Vec::new(),
            lod_evolution: 0.0,
            rng: Rng(0x1234_5678),
        }
    }

    /// Remove all particles and restart the effect.
    pub fn reset(&mut self) {
        self.particles.clear();
        self.accum.clear();
        self.time = 0.0;
    }

    /// Number of live particles.
    pub fn len(&self) -> usize {
        self.particles.len()
    }

    /// No live particles.
    pub fn is_empty(&self) -> bool {
        self.particles.is_empty()
    }

    fn sample_domain(&mut self, d: &Option<Domain>, ratio: f32) -> (Vec3, Vec3) {
        let Some(d) = d else {
            return (Vec3::ZERO, Vec3::ZERO);
        };
        let get = |i: usize| {
            d.keyframe_props
                .get(i)
                .map_or(Vec4::ZERO, |k| eval_keyframes(k, ratio))
        };
        let pos = get(0).truncate();
        let size = get(2).truncate();
        let off = match d.domain_type {
            1 => {
                // sphere
                let dir = Vec3::new(self.rng.signed(), self.rng.signed(), self.rng.signed())
                    .normalize_or_zero();
                dir * size * 0.5 * self.rng.next().cbrt()
            }
            2 => {
                // cylinder (z axis)
                let a = self.rng.next() * std::f32::consts::TAU;
                let r = self.rng.next().sqrt();
                Vec3::new(
                    a.cos() * r * size.x * 0.5,
                    a.sin() * r * size.y * 0.5,
                    self.rng.signed() * size.z * 0.5,
                )
            }
            _ => Vec3::new(
                self.rng.signed() * size.x * 0.5,
                self.rng.signed() * size.y * 0.5,
                self.rng.signed() * size.z * 0.5,
            ),
        };
        (pos + off, pos)
    }

    /// Advance the effect by `dt` seconds.
    pub fn step(&mut self, list: &ParticleEffectsList, effect: &EffectRule, dt: f32) {
        let dt = dt.clamp(0.0, 0.1);
        let duration = if effect.duration_max > 0.0 {
            effect.duration_max
        } else if effect.duration_min > 0.0 {
            effect.duration_min
        } else {
            5.0
        };
        if self.accum.len() != effect.event_emitters.len() {
            self.accum = vec![0.0; effect.event_emitters.len()];
        }
        let evo_values = self.evolutions.clone();
        let lod_value = self.lod_evolution;
        let ratio_global = (self.time / duration).fract();
        for (ei, ev) in effect.event_emitters.iter().enumerate() {
            if ev.event_type != 0 || ratio_global < ev.start_ratio || ratio_global > ev.end_ratio {
                continue;
            }
            let Some(er) = list.emitter_rule(&ev.emitter_rule_name) else {
                continue;
            };
            let Some(ri) = list
                .particle_rules
                .iter()
                .position(|p| p.name_hash == joaat_lower(&ev.particle_rule_name))
            else {
                continue;
            };
            let span = (ev.end_ratio - ev.start_ratio).max(1e-4);
            let local = ((ratio_global - ev.start_ratio) / span).clamp(0.0, 1.0);
            let (evo, vals, lod) = (ev.evolution_list.as_ref(), &evo_values[..], lod_value);
            let kf = |i: usize, t: f32| {
                er.keyframe_props
                    .get(i)
                    .map_or(Vec4::ZERO, |k| eval_evolved(k, t, evo, vals, lod))
            };
            let rate = kf(0, local).x.max(0.0);
            self.accum[ei] += rate * dt;
            while self.accum[ei] >= 1.0 && self.particles.len() < SIM_MAX {
                self.accum[ei] -= 1.0;
                let (pos, centre) = self.sample_domain(&er.creation_domain, local);
                let speed = kf(4, local).x;
                let life = kf(2, local).x.max(0.05);
                let (target, _) = match &er.target_domain {
                    Some(_) => self.sample_domain(&er.target_domain, local),
                    None => (Vec3::ZERO, Vec3::ZERO),
                };
                let mut dir = (target - centre).normalize_or_zero();
                if er.target_domain.is_none() || dir == Vec3::ZERO {
                    dir = Vec3::Z;
                }
                let spread =
                    Vec3::new(self.rng.signed(), self.rng.signed(), self.rng.signed()) * 0.15;
                let rnd = self.rng.next();
                self.particles.push(SimParticle {
                    pos,
                    vel: (dir + spread).normalize_or_zero() * speed,
                    age: 0.0,
                    life,
                    rnd,
                    rule: ri,
                    event: ei,
                    size_scalar: kf(5, local).x.clamp(0.01, 100.0),
                });
            }
        }
        self.time += dt;
        if effect.num_loops > 0 && self.time > duration * effect.num_loops as f32 {
            // one-shot effect finished spawning: let live particles die, keep time bounded
            self.time = duration * effect.num_loops as f32;
        }
        let (vals, lod) = (&self.evolutions[..], self.lod_evolution);
        for p in &mut self.particles {
            let rule = &list.particle_rules[p.rule];
            let ratio = (p.age / p.life).clamp(0.0, 1.0);
            let beh = &rule.all_behaviours;
            let evo = effect
                .event_emitters
                .get(p.event)
                .and_then(|e| e.evolution_list.as_ref());
            let acc = |name: u32| {
                find_kfp(beh, name).map(|k| eval_evolved(k, ratio, evo, vals, lod).truncate())
            };
            let a = match (acc(0x30e327d4), acc(0x412a554c)) {
                (Some(lo), Some(hi)) => lo.lerp(hi, p.rnd),
                (Some(v), None) | (None, Some(v)) => v,
                _ => Vec3::ZERO,
            };
            p.vel += a * dt;
            let damp = match (acc(0xd0ef73c5), acc(0x64c7fc25)) {
                (Some(lo), Some(hi)) => lo.lerp(hi, p.rnd),
                (Some(v), None) | (None, Some(v)) => v,
                _ => Vec3::ZERO,
            };
            p.vel *= (Vec3::ONE - damp * dt).clamp(Vec3::ZERO, Vec3::ONE);
            p.pos += p.vel * dt;
            p.age += dt;
        }
        self.particles.retain(|p| p.age < p.life);
    }

    /// Billboards for the live particles.
    pub fn sprites(&self, list: &ParticleEffectsList, effect: &EffectRule) -> Vec<SimSprite> {
        let (vals, lod) = (&self.evolutions[..], self.lod_evolution);
        self.particles
            .iter()
            .map(|p| {
                let rule = &list.particle_rules[p.rule];
                let ratio = (p.age / p.life).clamp(0.0, 1.0);
                let beh = &rule.all_behaviours;
                let evo = effect
                    .event_emitters
                    .get(p.event)
                    .and_then(|e| e.evolution_list.as_ref());
                let ev = |k: &KeyframeProp| eval_evolved(k, ratio, evo, vals, lod);
                let pick = |lo: u32, hi: u32| -> Option<Vec4> {
                    match (find_kfp(beh, lo), find_kfp(beh, hi)) {
                        (Some(a), Some(b)) => Some(ev(a).lerp(ev(b), p.rnd)),
                        (Some(a), None) | (None, Some(a)) => Some(ev(a)),
                        _ => None,
                    }
                };
                let size = pick(0x1f641348, 0x3dc78098).unwrap_or(Vec4::splat(0.3));
                let col = pick(0x7fae9df8, 0x60500691).unwrap_or(Vec4::ONE);
                SimSprite {
                    pos: p.pos,
                    size: [
                        (size.x * p.size_scalar).max(0.01),
                        (size.y * p.size_scalar).max(0.01),
                    ],
                    colour: [col.x, col.y, col.z, col.w.clamp(0.0, 1.0)],
                    rule: p.rule,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod sim_tests {
    use super::*;

    fn kfp(hash: u32, vals: &[(f32, f32)]) -> KeyframeProp {
        KeyframeProp {
            name_hash: hash,
            values: vals
                .iter()
                .map(|&(t, v)| KeyframeValue {
                    time: Vec4::new(t, 0.0, 0.0, 0.0),
                    value: Vec4::splat(v),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn keyframes_interpolate_and_clamp() {
        let k = kfp(0, &[(0.0, 0.0), (1.0, 10.0)]);
        assert_eq!(eval_keyframes(&k, -1.0).x, 0.0);
        assert!((eval_keyframes(&k, 0.25).x - 2.5).abs() < 1e-5);
        assert_eq!(eval_keyframes(&k, 2.0).x, 10.0);
        assert_eq!(eval_keyframes(&KeyframeProp::default(), 0.5), Vec4::ZERO);
    }

    fn evo_list(mode: u32, id: i32, lod: bool) -> EvolutionList {
        EvolutionList {
            evolutions: vec!["speed".into()],
            props: vec![EvolvedProp {
                name_hash: 7,
                blend_mode: mode,
                evolved: vec![EvolvedKeyframes {
                    evolution_id: id,
                    is_lod_evolution: lod,
                    keyframes: vec![KeyframeValue {
                        time: Vec4::ZERO,
                        value: Vec4::splat(5.0),
                    }],
                }],
            }],
            ..Default::default()
        }
    }

    #[test]
    fn evolutions_blend_and_add() {
        let k = kfp(7, &[(0.0, 1.0)]);
        let other = kfp(8, &[(0.0, 1.0)]);
        let blend = evo_list(1, 0, false);
        let add = evo_list(0, 0, false);
        // evolution at 0 leaves the base value
        assert_eq!(eval_evolved(&k, 0.0, Some(&blend), &[0.0], 0.0).x, 1.0);
        assert!((eval_evolved(&k, 0.0, Some(&blend), &[0.5], 0.0).x - 3.0).abs() < 1e-5);
        assert!((eval_evolved(&k, 0.0, Some(&add), &[0.5], 0.0).x - 3.5).abs() < 1e-5);
        // other properties and missing lists are untouched
        assert_eq!(eval_evolved(&other, 0.0, Some(&blend), &[1.0], 0.0).x, 1.0);
        assert_eq!(eval_evolved(&k, 0.0, None, &[1.0], 0.0).x, 1.0);
        // the LOD evolution takes the LOD value, not the list
        let lod = evo_list(1, 0, true);
        assert_eq!(eval_evolved(&k, 0.0, Some(&lod), &[1.0], 0.0).x, 1.0);
        assert_eq!(eval_evolved(&k, 0.0, Some(&lod), &[0.0], 1.0).x, 5.0);
    }

    #[test]
    fn simulation_spawns_and_expires() {
        let mut list = ParticleEffectsList::default();
        let pr = ParticleRule {
            name: "p".into(),
            name_hash: joaat_lower("p"),
            ..Default::default()
        };
        list.particle_rules.push(pr);
        let mut er = EmitterRule {
            name: "e".into(),
            name_hash: joaat_lower("e"),
            ..Default::default()
        };
        er.keyframe_props = vec![
            kfp(0, &[(0.0, 100.0)]),
            kfp(0, &[(0.0, 0.0)]),
            kfp(0, &[(0.0, 0.5)]),
            kfp(0, &[(0.0, 1.0)]),
            kfp(0, &[(0.0, 2.0)]),
            kfp(0, &[(0.0, 1.0)]),
        ];
        list.emitter_rules.push(er);
        let ev = EventEmitter {
            end_ratio: 1.0,
            emitter_rule_name: "e".into(),
            particle_rule_name: "p".into(),
            ..Default::default()
        };
        let eff = EffectRule {
            duration_max: 10.0,
            event_emitters: vec![ev],
            ..Default::default()
        };
        let mut sim = ParticleSim::new();
        for _ in 0..10 {
            sim.step(&list, &eff, 0.05);
        }
        assert!(sim.len() > 10, "{}", sim.len());
        let sp = sim.sprites(&list, &eff);
        assert_eq!(sp.len(), sim.len());
        assert!(sp[0].pos.z > 0.0);
    }
}
