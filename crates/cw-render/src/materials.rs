//! GTA shader specific material parameters and the GPU side of the material variants.
//!
//! CodeWalker picks a shader per drawable geometry from the shader (`.sps`) name: regular
//! `BasicShader` geometry, `TerrainShader` for the `terrain_cb_w_4lyr*` blends, water, trees and
//! so on. The regular renderer path covers diffuse + normal map with an optional alpha test; a
//! [`MaterialExt`] attached to a [`MaterialInput`](crate::MaterialInput) selects the material
//! variant pipeline (`shaders/materials.wgsl`) that adds:
//!
//! * terrain 4 layer blending with a lookup (mask) texture or the second vertex colour,
//! * tint palettes (row picked by the entity tint value, column by a vertex colour channel),
//! * specular maps (`SpecSampler` with `specMapIntMask` and `specularIntensityMult`),
//! * emissive shaders and decals (alpha from vertex colour, depth bias),
//! * a livery layer over the paint (`vehicle_paint3`, see [`MaterialExt::livery`]),
//! * a second diffuse layer (`DiffuseSampler2` / `DiffuseExtraSampler`, see
//!   [`MaterialExt::diffuse2`]),
//! * `water_*` shaders: the geometry is drawn by the water pass instead (see [`WaterExt`]).

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;

use crate::input::{MaterialInput, TextureInput};
use crate::texture::GpuTexture;

/// Kind of GTA shader a material was created for (derived from the shader name).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MaterialKind {
    /// Regular `default`, `normal_*`, `spec_*` shaders.
    #[default]
    Standard,
    /// `terrain_cb_w_4lyr*`: four layers blended by a lookup texture / vertex colours.
    Terrain,
    /// `trees_*`: alpha tested foliage with tint palettes.
    Tree,
    /// `grass*`: grass blades.
    Grass,
    /// `decal*`, `*_decal`: alpha blended on top of other geometry.
    Decal,
    /// `glass*` and `*_glass`.
    Glass,
    /// `emissive*` and `*_emissive*`.
    Emissive,
    /// `cable`, `cutout` etc. are handled by the alpha modes; water geometry:
    Water,
    /// Shader names we have no special handling for.
    Other,
}

impl MaterialKind {
    /// Classify a shader name (`.sps` suffix and case ignored), as the renderer manager of
    /// CodeWalker does with the shader file hash.
    pub fn from_shader_name(name: &str) -> Self {
        let n = name.to_ascii_lowercase();
        let n = n.trim_end_matches(".sps");
        if n.contains("terrain_cb_w_4lyr") {
            Self::Terrain
        } else if n.starts_with("water") {
            Self::Water
        } else if n.starts_with("trees") {
            Self::Tree
        } else if n.contains("grass") {
            Self::Grass
        } else if n.contains("decal") {
            Self::Decal
        } else if n.contains("glass") {
            Self::Glass
        } else if n.contains("emissive") {
            Self::Emissive
        } else {
            Self::Standard
        }
    }
}

/// Where the tint palette column comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TintSource {
    /// No tinting.
    #[default]
    None,
    /// Vertex colour (blue channel) selects the palette column (`*_tnt` shaders).
    VertexColour,
    /// The diffuse alpha selects the palette column (`weapon_*_palette`).
    DiffuseAlpha,
}

/// How vertex colour 0 is used. It never tints the albedo (CodeWalker `BasicPS`): it is baked
/// ambient occlusion for the lighting (`GlobalLighting`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VertexColourMode {
    /// Red scales the natural ambient light, green the artificial ambient light.
    #[default]
    Ambient,
    /// Same lighting as [`VertexColourMode::Ambient`]; the shader's blue channel carries the tint
    /// palette column.
    AmbientOcclusion,
    /// Ignore the vertex colour (lit as white).
    Ignore,
}

/// Extra, GTA shader specific parts of a material.
#[derive(Clone, Debug)]
pub struct MaterialExt {
    /// Kind of shader.
    pub kind: MaterialKind,
    /// `SpecSampler`.
    pub specular: Option<TextureInput>,
    /// `TintPaletteSampler`.
    pub tint_palette: Option<TextureInput>,
    /// Where the palette column comes from.
    pub tint_source: TintSource,
    /// `TextureSampler_layer0..3` (sRGB).
    pub layers: [Option<TextureInput>; 4],
    /// `BumpSampler_layer0..3`.
    pub layer_normals: [Option<TextureInput>; 4],
    /// `lookupSampler` blend mask (terrain).
    pub lookup: Option<TextureInput>,
    /// The terrain shader samples the mask directly (`terrain_cb_w_4lyr_cm*`).
    pub lookup_only: bool,
    /// `specularIntensityMult`.
    pub specular_intensity: f32,
    /// `specularFalloffMult`.
    pub specular_falloff: f32,
    /// `specMapIntMask`.
    pub specular_mask: [f32; 3],
    /// `bumpiness`.
    pub bumpiness: f32,
    /// Emissive shader: the albedo is added to the lit colour.
    pub emissive: bool,
    /// Emissive only glows at night (`*emissivenight*`).
    pub emissive_night_only: bool,
    /// Strength of the emissive contribution.
    pub emissive_strength: f32,
    /// Decal: alpha is multiplied with the vertex colour alpha, drawn with a depth bias.
    pub decal: bool,
    /// `BasicPS` decal mode of a decal shader: 3 for `decal_normal_only`, `mirror_decal` and
    /// `reflect_decal` (the deferred renderer only writes the normals), 4 for `decal_spec_only`
    /// and `spec_decal` (only the specular), 0 for the other shaders. Forward shading draws them
    /// as plain decals, without the vertex colour alpha.
    pub decal_mode: u8,
    /// `decal_dirt` (CodeWalker BasicPS decal mode 2): `DirtDecalMask` selects the channels of the
    /// diffuse texture that make the alpha, the colour is black and the vertex colour alpha is not
    /// used.
    pub dirt_mask: Option<[f32; 4]>,
    /// Vertex colour handling.
    pub vertex_colour: VertexColourMode,
    /// `trees_lod2` billboard: the vertex position is the base point and the normal holds the
    /// baked screen offset `(side, up)` in metres; the mesh is expanded facing the camera
    /// (CodeWalker `TreesLodVS`, see [`crate::trees`]).
    pub billboard: bool,
    /// `treeLod2Params.xy` (billboard width and height in metres).
    pub billboard_params: [f32; 2],
    /// `treeLod2Normal.xyz`: the up axis of the billboard (world Z when the shader has none).
    pub billboard_up: [f32; 3],
    /// Livery sampler of `vehicle_paint3`: layered over the paint colour (the tint) by its
    /// alpha, like the game; the diffuse texture of the material is not used for it.
    pub livery: Option<TextureInput>,
    /// `DiffuseSampler2` / `DiffuseExtraSampler` (sRGB): CodeWalker's `BasicPS` puts it over the
    /// diffuse texture by its alpha (`c = c2.a * c2 + (1 - c2.a) * c`), sampled with the second
    /// texture coordinates ([`MeshInput::uvs1`](crate::MeshInput::uvs1); a mesh without them uses
    /// (0.5, 0.5) like CodeWalker's vertex shaders).
    pub diffuse2: Option<TextureInput>,
    /// `water_*` shaders: drawn by the water shader (`WaterPS`) with these parameters.
    pub water: Option<WaterExt>,
}

/// Shader parameters of a `water_*` geometry (see `shaders/water_geom.wgsl`, CodeWalker
/// `WaterShader.SetGeomVars`). The diffuse and normal textures of the material are the
/// `DiffuseSampler` and `BumpSampler`.
#[derive(Clone, Debug)]
pub struct WaterExt {
    /// `ShaderMode`: 0 water surface, 1 river foam / water decal, 2 terrain foam.
    pub mode: u32,
    /// `FoamSampler`.
    pub foam: Option<TextureInput>,
    /// `FlowSampler` (river flow direction, sampled by the vertex shader).
    pub flow: Option<TextureInput>,
    /// `RippleSpeed`.
    pub ripple_speed: f32,
    /// `RippleScale`.
    pub ripple_scale: f32,
    /// `RippleBumpiness`.
    pub ripple_bumpiness: f32,
    /// `WaveOffset`, `WaterHeight`, `WaveMovement`, `HeightOpacity` (terrain foam).
    pub wave: [f32; 4],
}

impl Default for WaterExt {
    fn default() -> Self {
        Self {
            mode: 0,
            foam: None,
            flow: None,
            ripple_speed: 1.0,
            ripple_scale: 1.0,
            ripple_bumpiness: 1.0,
            wave: [0.0; 4],
        }
    }
}

impl WaterExt {
    /// `ShaderMode` of a water shader name (`water_riverfoam` / `water_decal` 1,
    /// `water_terrainfoam` 2, everything else 0).
    pub fn mode_for_shader(name: &str) -> u32 {
        let n = name.to_ascii_lowercase();
        let n = n.trim_end_matches(".sps");
        match n {
            "water_riverfoam" | "water_decal" => 1,
            "water_terrainfoam" => 2,
            _ => 0,
        }
    }

    /// Does this shader draw on top of the water surface (CodeWalker's second water pass:
    /// `water_poolenv`, `water_riverfoam`, `water_terrainfoam`, `water_decal`)?
    pub fn is_overlay_shader(name: &str) -> bool {
        let n = name.to_ascii_lowercase();
        matches!(
            n.trim_end_matches(".sps"),
            "water_poolenv" | "water_riverfoam" | "water_terrainfoam" | "water_decal"
        )
    }
}

impl Default for MaterialExt {
    fn default() -> Self {
        Self {
            kind: MaterialKind::Standard,
            specular: None,
            tint_palette: None,
            tint_source: TintSource::None,
            layers: Default::default(),
            layer_normals: Default::default(),
            lookup: None,
            lookup_only: false,
            specular_intensity: 0.0,
            specular_falloff: 0.0,
            specular_mask: [0.0; 3],
            bumpiness: 1.0,
            emissive: false,
            emissive_night_only: false,
            emissive_strength: 1.0,
            decal: false,
            decal_mode: 0,
            dirt_mask: None,
            vertex_colour: VertexColourMode::Ambient,
            billboard: false,
            billboard_params: [1.0; 2],
            billboard_up: [0.0, 0.0, 1.0],
            livery: None,
            diffuse2: None,
            water: None,
        }
    }
}

impl MaterialExt {
    /// Terrain material (needs the second vertex colour / texture coordinate set).
    pub fn is_terrain(&self) -> bool {
        self.kind == MaterialKind::Terrain
    }

    /// Does the material need the second texture coordinates (terrain, second diffuse layer)?
    pub fn needs_uv1(&self) -> bool {
        self.is_terrain() || self.diffuse2.is_some()
    }

    /// Does this material need the variant pipeline? Plain specular alone does not: the regular
    /// path is used so those meshes keep following the main shader's lighting.
    pub fn needs_variant(&self) -> bool {
        self.is_terrain()
            || self.tint_source != TintSource::None && self.tint_palette.is_some()
            || self.emissive
            || self.decal
            || self.dirt_mask.is_some()
            || self.billboard
            || self.livery.is_some()
            || self.diffuse2.is_some()
            || self.water.is_some()
    }

    pub(crate) fn feature_bits(&self, have: &ExtTextures) -> u32 {
        let mut f = 0;
        if self.specular.is_some() && self.specular_intensity > 0.0 {
            f |= F_SPEC;
        }
        if self.tint_source != TintSource::None && have.palette_rows > 0.0 {
            f |= F_TINT;
        }
        if self.emissive {
            f |= F_EMISSIVE;
        }
        if self.emissive_night_only {
            f |= F_EMISSIVE_NIGHT;
        }
        if self.decal {
            f |= F_DECAL;
        }
        if self.decal_mode >= 3 {
            f |= F_DECAL_ALT;
        }
        if self.dirt_mask.is_some() {
            f |= F_DIRT;
        }
        if self.is_terrain() {
            f |= F_TERRAIN;
        }
        if have.layer_normals {
            f |= F_LAYER_NORMALS;
        }
        if have.lookup {
            f |= F_LOOKUP;
        }
        for (i, l) in have.layers.iter().enumerate() {
            if *l {
                f |= F_LAYER0 << i;
            }
        }
        if have.livery {
            f |= F_LIVERY;
        }
        if have.diffuse2 {
            f |= F_DIFFUSE2;
        }
        if self.billboard {
            f |= F_BILLBOARD;
        }
        f
    }
}

const F_SPEC: u32 = 1;
const F_TINT: u32 = 2;
const F_EMISSIVE: u32 = 4;
const F_DECAL: u32 = 8;
const F_DIRT: u32 = 8192;
const F_TERRAIN: u32 = 16;
const F_LAYER_NORMALS: u32 = 32;
const F_LOOKUP: u32 = 64;
const F_EMISSIVE_NIGHT: u32 = 128;
const F_LAYER0: u32 = 256;
// F_LAYER1..3 are 512, 1024 and 2048
const F_LIVERY: u32 = 4096;
const F_DIFFUSE2: u32 = 16384;
const F_BILLBOARD: u32 = 32768;
const F_DECAL_ALT: u32 = 65536;

/// Which optional textures were actually resolved.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ExtTextures {
    pub palette_rows: f32,
    pub layer_normals: bool,
    pub lookup: bool,
    pub layers: [bool; 4],
    pub livery: bool,
    pub diffuse2: bool,
}

/// GPU copy of [`MaterialExt`] (`Ext` in `materials.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct ExtUniform {
    pub flags: [u32; 4],
    pub spec: [f32; 4],
    pub spec_mask: [f32; 4],
    pub misc: [f32; 4],
    /// `DirtDecalMask` of `decal_dirt` (zero otherwise).
    pub dirt_mask: [f32; 4],
}

impl ExtUniform {
    pub(crate) fn new(ext: &MaterialExt, have: &ExtTextures) -> Self {
        let tint_source = match ext.tint_source {
            TintSource::None => 0,
            TintSource::VertexColour => 1,
            TintSource::DiffuseAlpha => 2,
        };
        let vc = match ext.vertex_colour {
            VertexColourMode::Ambient => 0,
            VertexColourMode::AmbientOcclusion => 1,
            VertexColourMode::Ignore => 2,
        };
        let kind = match (ext.is_terrain(), ext.lookup_only) {
            (true, true) => 2,
            (true, false) => 1,
            _ => 0,
        };
        Self {
            flags: [ext.feature_bits(have), tint_source, vc, kind],
            spec: [
                ext.specular_intensity,
                ext.specular_falloff,
                ext.bumpiness,
                ext.emissive_strength,
            ],
            spec_mask: [
                ext.specular_mask[0],
                ext.specular_mask[1],
                ext.specular_mask[2],
                0.0,
            ],
            misc: [
                have.palette_rows,
                ext.billboard_up[0],
                ext.billboard_up[1],
                ext.billboard_up[2],
            ],
            dirt_mask: ext.dirt_mask.unwrap_or_default(),
        }
    }
}

/// Put `livery` over the paint of a `vehicle_paint3` material: the livery becomes its own
/// sampler layer ([`MaterialExt::livery`], mixed over the tint colour by its alpha) and the
/// diffuse texture is cleared, so the paint colour (the instance tint) shows where the livery
/// is transparent. Creates the [`MaterialExt`] when the material has none.
pub fn set_livery_layer(material: &mut MaterialInput, livery: TextureInput) {
    let ext = material
        .ext
        .get_or_insert_with(|| Box::new(MaterialExt::default()));
    ext.livery = Some(livery);
    material.diffuse = None;
}

/// Per-mesh GPU data of a mesh drawn with the material variant pipeline.
pub struct VariantMesh {
    pub(crate) ext_bg: wgpu::BindGroup,
    /// Needs the extra vertex stream (colour 1, texture coordinates 1): terrain meshes and the
    /// meshes with a second diffuse layer (drawn with the terrain vertex shader).
    pub(crate) terrain: bool,
    pub(crate) decal: bool,
    /// See [`MaterialExt::decal_mode`].
    pub(crate) decal_mode: u8,
    pub(crate) billboard: bool,
    /// `water_*` geometry: drawn by the water pass with this data.
    pub(crate) water: Option<crate::water::WaterMesh>,
    pub(crate) extra_vb: Option<wgpu::Buffer>,
    pub(crate) _textures: Vec<Arc<GpuTexture>>,
}

/// Extra vertex stream of terrain meshes: second colour and second texture coordinates.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct ExtraVertex {
    pub colour1: [u8; 4],
    pub uv1: [f32; 2],
}

pub(crate) fn extra_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![10 => Unorm8x4, 11 => Float32x2];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<ExtraVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

/// The last texture binding of the material extension group (bindings 2..= are textures).
pub(crate) const EXT_LAST_BINDING: u32 = 14;

/// Bind group layout of the material extension (group 2 of `materials.wgsl`).
pub(crate) fn ext_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let uniform = |binding, vis| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let tex = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    // binding 0 is also read by the billboard vertex shader (up axis); 2..=12 are spec, palette,
    // 4 terrain layers, lookup and 4 layer normals, 13 is the livery, 14 the second diffuse
    let mut entries = vec![
        uniform(0, wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT),
        uniform(1, wgpu::ShaderStages::FRAGMENT),
    ];
    entries.extend((2..=EXT_LAST_BINDING).map(tex));
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("cw material ext layout"),
        entries: &entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify() {
        assert_eq!(
            MaterialKind::from_shader_name("terrain_cb_w_4lyr_2tex_blend"),
            MaterialKind::Terrain
        );
        assert_eq!(
            MaterialKind::from_shader_name("trees_normal_spec_tnt"),
            MaterialKind::Tree
        );
        assert_eq!(
            MaterialKind::from_shader_name("decal_spec_only"),
            MaterialKind::Decal
        );
        assert_eq!(
            MaterialKind::from_shader_name("normal_spec_emissive"),
            MaterialKind::Emissive
        );
        assert_eq!(
            MaterialKind::from_shader_name("normal_spec"),
            MaterialKind::Standard
        );
        assert_eq!(
            MaterialKind::from_shader_name("water_fountain.sps"),
            MaterialKind::Water
        );
    }

    #[allow(clippy::field_reassign_with_default)] // test setup
    #[test]
    fn variant_selection() {
        let mut e = MaterialExt::default();
        assert!(!e.needs_variant());
        e.specular = Some(TextureInput::rgba8(None, 1, 1, vec![0; 4]));
        e.specular_intensity = 1.0;
        assert!(!e.needs_variant());
        e.emissive = true;
        assert!(e.needs_variant());
        let mut t = MaterialExt::default();
        t.kind = MaterialKind::Terrain;
        assert!(t.needs_variant());
        let u = ExtUniform::new(
            &t,
            &ExtTextures {
                lookup: true,
                layers: [true; 4],
                ..Default::default()
            },
        );
        assert!(u.flags[0] & F_TERRAIN != 0 && u.flags[0] & F_LOOKUP != 0);
        assert_eq!(u.flags[0] >> 8 & 0xF, 0xF);
    }

    #[test]
    fn livery_and_water_need_the_variant_pipeline() {
        let mut e = MaterialExt::default();
        assert!(!e.needs_variant());
        e.livery = Some(TextureInput::rgba8(None, 1, 1, vec![255; 4]));
        assert!(e.needs_variant());
        let u = ExtUniform::new(
            &e,
            &ExtTextures {
                livery: true,
                ..Default::default()
            },
        );
        assert!(u.flags[0] & F_LIVERY != 0);
        assert_eq!(std::mem::size_of::<ExtUniform>(), 80);
        let w = MaterialExt {
            water: Some(WaterExt::default()),
            ..Default::default()
        };
        assert!(w.needs_variant());
    }

    #[test]
    fn diffuse2_and_billboard_bits() {
        let mut e = MaterialExt::default();
        assert!(!e.needs_variant() && !e.needs_uv1());
        e.diffuse2 = Some(TextureInput::rgba8(None, 1, 1, vec![255; 4]));
        assert!(e.needs_variant() && e.needs_uv1());
        let have = ExtTextures {
            diffuse2: true,
            ..Default::default()
        };
        assert!(ExtUniform::new(&e, &have).flags[0] & F_DIFFUSE2 != 0);
        // the texture failed to resolve: no layer
        assert!(ExtUniform::new(&e, &ExtTextures::default()).flags[0] & F_DIFFUSE2 == 0);
        let b = MaterialExt {
            billboard: true,
            ..Default::default()
        };
        assert!(ExtUniform::new(&b, &ExtTextures::default()).flags[0] & F_BILLBOARD != 0);
    }

    #[test]
    fn water_shader_modes() {
        assert_eq!(WaterExt::mode_for_shader("water_river.sps"), 0);
        assert_eq!(WaterExt::mode_for_shader("water_riverfoam"), 1);
        assert_eq!(WaterExt::mode_for_shader("water_decal"), 1);
        assert_eq!(WaterExt::mode_for_shader("water_terrainfoam.sps"), 2);
        assert!(WaterExt::is_overlay_shader("water_poolenv"));
        assert!(!WaterExt::is_overlay_shader("water_shallow"));
    }
}
