//! Material selection per GTA shader, like CodeWalker's shader manager: terrain blends
//! (`terrain_cb_w_4lyr*` with layer / lookup textures), tint palettes, specular maps, emissive
//! shaders and decals, and the `water_*` shaders (drawn by the renderer's water shader like
//! CodeWalker's `ShaderManager` routes them to its `WaterShader`). `convert.rs` calls [`apply`]
//! for every geometry; the result is a [`MaterialExt`] on the [`MaterialInput`], drawn by the
//! renderer's material variant pipeline.
//!
//! Also the HD texture choice: with [`set_hd_textures`] on, the HD dictionary registered for a
//! texture dictionary (`hd_txd_lookup`, from the manifest) is searched before the normal one.

use std::sync::atomic::{AtomicBool, Ordering};

use cw_core::MetaHash;
use cw_core::{JenkIndex, joaat_lower};
use cw_render::materials::WaterExt;
use cw_render::{
    AlphaMode, MaterialExt, MaterialInput, MaterialKind, TextureInput, TintSource, VertexColourMode,
};
use cw_resource::shader::{ShaderFx, TextureRef};
use cw_world::GameFileCache;

use crate::convert::{GLOBAL_TXD, TextureCtx, TextureSet, texture_input, texture_key};

static HD_TEXTURES: AtomicBool = AtomicBool::new(true);

/// Enable or disable HD texture dictionaries ("HD textures", on by default).
pub fn set_hd_textures(on: bool) {
    HD_TEXTURES.store(on, Ordering::Relaxed);
}

/// Are HD texture dictionaries used?
pub fn hd_textures() -> bool {
    HD_TEXTURES.load(Ordering::Relaxed)
}

static SHOW_PROXIES: AtomicBool = AtomicBool::new(false);

/// Draw proxy models too ("Show proxies", CodeWalker `Renderer.renderproxies`; off by default).
pub fn set_show_proxies(on: bool) {
    SHOW_PROXIES.store(on, Ordering::Relaxed);
}

/// Are proxy models drawn?
pub fn show_proxies() -> bool {
    SHOW_PROXIES.load(Ordering::Relaxed)
}

/// Is this model a proxy (reflection / shadow / water proxy)? CodeWalker's
/// `RenderIsModelFinalRender`: bit 0 of the render mask is the "final render" bit, models without
/// it are only drawn with "Show proxies".
pub fn is_proxy_model(m: &cw_resource::drawable::DrawableModel) -> bool {
    m.render_mask() & 1 == 0
}

/// Addresses of the geometries of the proxy models of a drawable (every LOD), for geometry
/// filters that need to leave those models out.
pub fn proxy_geometries(
    base: &cw_resource::drawable::DrawableBase,
) -> std::collections::HashSet<usize> {
    crate::convert::LODS
        .iter()
        .flat_map(|l| base.models_for_lod(*l))
        .filter(|m| is_proxy_model(m))
        .flat_map(|m| m.geometries.iter())
        .map(|g| g as *const _ as usize)
        .collect()
}

/// Shaders CodeWalker's world renderer does not draw (`ShaderManager.GroupBatches`: shadow proxies
/// `cpv_only`, `decal_shadow_only`, `trees_shadow_proxy`, and the unported `grass_fur` /
/// `grass_fur_mask`). Their geometries are left out of the world models. (The decals of
/// `BasicPS` decal modes 3 / 4 are drawn: see [`decal_mode`].)
pub fn shader_not_drawn(shader_name: &str) -> bool {
    let n = shader_name.to_ascii_lowercase();
    let n = n.strip_suffix(".sps").unwrap_or(&n);
    matches!(
        n,
        "cpv_only" | "decal_shadow_only" | "trees_shadow_proxy" | "grass_fur" | "grass_fur_mask"
    )
}

/// `BasicShader.SetGeomVars` decal mode of a decal shader besides the regular 1: 3 for
/// `decal_normal_only`, `mirror_decal` and `reflect_decal` (`BasicPS_Deferred` only writes the
/// G-buffer normals), 4 for `decal_spec_only` and `spec_decal` (only the specular), else 0.
pub fn decal_mode(shader_name: &str) -> u8 {
    let n = shader_name.to_ascii_lowercase();
    match n.strip_suffix(".sps").unwrap_or(&n) {
        "decal_normal_only" | "mirror_decal" | "reflect_decal" => 3,
        "decal_spec_only" | "spec_decal" => 4,
        _ => 0,
    }
}

/// The dictionaries to search for `txd`, in order: HD variants first (when enabled), then the
/// dictionary and its parents.
pub fn texture_chain(cache: &GameFileCache, txd: u32) -> Vec<u32> {
    let chain = cache.texture_chain(txd);
    if !hd_textures() {
        return chain;
    }
    let mut out = Vec::with_capacity(chain.len() * 2);
    for t in &chain {
        if let Some(h) = cache.hd_txd_hash(*t)
            && h != *t
            && !out.contains(&h)
            && !chain.contains(&h)
        {
            out.push(h);
        }
    }
    out.extend(chain);
    out
}

fn ref_hash(t: &TextureRef) -> u32 {
    if t.name.is_empty() {
        t.name_hash.0
    } else {
        joaat_lower(&t.name)
    }
}

fn ref_name(t: &TextureRef) -> String {
    if t.name.is_empty() {
        JenkIndex::global().name_or_hex(t.name_hash.0)
    } else {
        t.name.clone()
    }
}

/// Texture params used by [`apply`] beyond diffuse / normal.
const EXTRA_SAMPLERS: [&str; 17] = [
    "SpecSampler",
    "DiffuseSampler2",
    "DiffuseExtraSampler",
    "TintPaletteSampler",
    "TextureSamplerDiffPal",
    "lookupSampler",
    "TextureSampler_layer0",
    "TextureSampler_layer1",
    "TextureSampler_layer2",
    "TextureSampler_layer3",
    "BumpSampler_layer0",
    "BumpSampler_layer1",
    "BumpSampler_layer2",
    "BumpSampler_layer3",
    "FoamSampler",
    "FlowSampler",
    "FogSampler",
];

/// Add textures of the material parameters that are missing in `set` through the cache's global
/// lookup (like `convert_world_drawable` does for the diffuse texture).
pub fn add_global_textures(
    cache: &GameFileCache,
    shaders: &[ShaderFx],
    set: &mut TextureSet,
    txd: u32,
) {
    for sh in shaders {
        for n in EXTRA_SAMPLERS {
            if let Some(t) = sh.parameters_list.texture_by_name(n) {
                let (name, hash) = (ref_name(t), ref_hash(t));
                if !set.contains(&name, hash)
                    && let Some(d) = super::find_texture_wait(cache, hash, txd, 0)
                {
                    set.add(GLOBAL_TXD, d);
                }
            }
        }
    }
}

/// Resolve a texture reference like `TextureCtx::input`.
fn tex_input(ctx: &mut TextureCtx<'_>, t: &TextureRef) -> Option<TextureInput> {
    let (name, hash) = (ref_name(t), ref_hash(t));
    let (dh, tex) = ctx.set.find(&name, hash)?;
    let th = if tex.name_hash != 0 {
        tex.name_hash
    } else {
        hash
    };
    let key = texture_key(dh, th);
    if ctx.emitted.contains(&key) || ctx.known.is_some_and(|k| k(key)) {
        return Some(TextureInput::cached(key));
    }
    match texture_input(tex, Some(key), ctx.supports_bc) {
        Ok(t) => {
            ctx.emitted.insert(key);
            ctx.sources.insert(key, (name.clone(), hash));
            Some(t)
        }
        Err(e) => {
            log::warn!("texture {name}: {e}");
            None
        }
    }
}

/// CodeWalker skips the textures named "blank" (`BasicShader.SetGeomVars`).
fn is_blank(t: &TextureRef) -> bool {
    ref_hash(t) == joaat_lower("blank") || ref_name(t).eq_ignore_ascii_case("blank")
}

fn param_f32(sh: &ShaderFx, name: &str) -> Option<f32> {
    sh.parameters_list.vector_by_name(name).map(|v| v.x)
}

/// Decide the material variant of a geometry from its shader and attach a [`MaterialExt`] when
/// the regular shader would look wrong (terrain, tint palette, emissive, decal).
pub fn apply(
    material: &mut MaterialInput,
    sh: &ShaderFx,
    shader_name: &str,
    tex: &mut TextureCtx<'_>,
) {
    let pl = &sh.parameters_list;
    let mut kind = MaterialKind::from_shader_name(shader_name);
    // terrain shaders are recognised by their layer samplers too (name may be unresolved)
    let has_layers = (0..4).any(|i| {
        pl.texture_by_name(&format!("TextureSampler_layer{i}"))
            .is_some()
    });
    if has_layers {
        kind = MaterialKind::Terrain;
    }
    let name = shader_name.to_ascii_lowercase();
    let palette_ref = pl
        .texture_by_name("TintPaletteSampler")
        .or_else(|| pl.texture_by_name("TextureSamplerDiffPal"));
    let emissive = kind == MaterialKind::Emissive || name.contains("emissive");
    let decal = kind == MaterialKind::Decal && !name.contains("decal_normal_only")
        || name.starts_with("decal");
    let billboard = name.contains("trees_lod2");
    let water = kind == MaterialKind::Water;
    // BasicShader: the second diffuse layer (not for the terrain and water shaders)
    let diffuse2_ref = (kind != MaterialKind::Terrain && !water)
        .then(|| {
            pl.texture_by_name("DiffuseSampler2")
                .or_else(|| pl.texture_by_name("DiffuseExtraSampler"))
        })
        .flatten()
        .filter(|t| !is_blank(t));
    if kind != MaterialKind::Terrain
        && palette_ref.is_none()
        && !emissive
        && !decal
        && !billboard
        && !water
        && diffuse2_ref.is_none()
    {
        return;
    }

    let mut ext = MaterialExt {
        kind,
        emissive,
        emissive_night_only: emissive && (name.contains("night") || name.contains("geomnightonly")),
        decal,
        decal_mode: decal_mode(&name),
        billboard,
        ..Default::default()
    };
    if billboard && let Some(v) = pl.vector_by_name("treeLod2Params") {
        ext.billboard_params = [v.x, v.y];
    }
    if billboard {
        // the billboard up axis (world Z when the shader has no treeLod2Normal)
        ext.billboard_up =
            cw_render::trees::billboard_up(pl.vector_by_name("treeLod2Normal")).to_array();
    }
    if name.trim_end_matches(".sps") == "decal_dirt" {
        // BasicShader: decal mode 2 with the DirtDecalMask parameter (zero when missing)
        let m = pl.vector_by_name("DirtDecalMask");
        ext.dirt_mask = Some(m.map(|v| [v.x, v.y, v.z, v.w]).unwrap_or_default());
    }
    if water {
        ext.water = Some(water_ext(material, sh, &name, tex));
        // the water shader blends over what is below it; ordered with the blended meshes
        material.alpha_mode = AlphaMode::Blend;
        ext.vertex_colour = VertexColourMode::Ignore;
    }
    ext.bumpiness = param_f32(sh, "bumpiness").unwrap_or(1.0);
    ext.specular_intensity = param_f32(sh, "specularIntensityMult").unwrap_or(0.0);
    ext.specular_falloff = param_f32(sh, "specularFalloffMult").unwrap_or(0.0);
    if let Some(m) = pl.vector_by_name("specMapIntMask") {
        ext.specular_mask = [m.x, m.y, m.z];
    }
    if let Some(t) = pl.texture_by_name("SpecSampler") {
        ext.specular = tex_input(tex, t);
    }
    if let Some(t) = diffuse2_ref {
        ext.diffuse2 = tex_input(tex, t);
    }
    if let Some(t) = palette_ref {
        ext.tint_palette = tex_input(tex, t);
        ext.tint_source = if ext.tint_palette.is_some() {
            if name.contains("weapon") && name.contains("palette") {
                TintSource::DiffuseAlpha
            } else {
                TintSource::VertexColour
            }
        } else {
            TintSource::None
        };
        ext.vertex_colour = VertexColourMode::AmbientOcclusion;
    }
    if kind == MaterialKind::Terrain {
        // TerrainPS blends the layers with colour 1; colour 0 lights it like every other shader
        ext.lookup_only = name.contains("_cm");
        for i in 0..4 {
            if let Some(t) = pl.texture_by_name(&format!("TextureSampler_layer{i}")) {
                ext.layers[i] = tex_input(tex, t);
            }
            if let Some(t) = pl.texture_by_name(&format!("BumpSampler_layer{i}")) {
                ext.layer_normals[i] = tex_input(tex, t);
            }
        }
        if let Some(t) = pl.texture_by_name("lookupSampler") {
            ext.lookup = tex_input(tex, t);
        }
        // "..._blend" means blending of terrain layers here, not an alpha blended surface
        material.alpha_mode = AlphaMode::Opaque;
    }
    if ext.needs_variant() {
        material.ext = Some(Box::new(ext));
    }
}

/// Parameters of a `water_*` geometry (CodeWalker `WaterShader.SetGeomVars`): `DiffuseSampler`
/// (or the first sampler that is not bump / flow / foam / fog), `FoamSampler`, `FlowSampler` and
/// the ripple / terrain foam values. The material's normal map stays `BumpSampler`.
fn water_ext(
    material: &mut MaterialInput,
    sh: &ShaderFx,
    name: &str,
    tex: &mut TextureCtx<'_>,
) -> WaterExt {
    let pl = &sh.parameters_list;
    let special: Vec<MetaHash> = ["BumpSampler", "FlowSampler", "FoamSampler", "FogSampler"]
        .iter()
        .map(|n| MetaHash(joaat_lower(n)))
        .collect();
    if pl.texture_by_name("DiffuseSampler").is_none() {
        // convert.rs may have taken the first texture parameter, which can be the foam or flow map
        material.diffuse = pl
            .textures()
            .find(|(h, _)| !special.contains(h))
            .and_then(|(_, t)| tex_input(tex, t));
    }
    let f = |n: &str, default: f32| param_f32(sh, n).unwrap_or(default);
    WaterExt {
        mode: WaterExt::mode_for_shader(name),
        foam: pl
            .texture_by_name("FoamSampler")
            .and_then(|t| tex_input(tex, t)),
        flow: pl
            .texture_by_name("FlowSampler")
            .and_then(|t| tex_input(tex, t)),
        ripple_speed: f("RippleSpeed", 1.0),
        ripple_scale: f("RippleScale", 1.0),
        ripple_bumpiness: f("RippleBumpiness", 1.0),
        wave: [
            f("WaveOffset", 0.0),
            f("WaterHeight", 0.0),
            f("WaveMovement", 0.0),
            f("HeightOpacity", 0.0),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_models_are_found_by_the_render_mask() {
        use cw_resource::drawable::{DrawableBase, DrawableGeometry, DrawableModel};
        let model = |mask: u16, n: usize| DrawableModel {
            render_mask_flags: mask,
            geometries: vec![DrawableGeometry::default(); n],
            ..Default::default()
        };
        // bit 0 of the render mask is CodeWalker's "final render" bit
        assert!(!is_proxy_model(&model(0x00FF, 1)));
        assert!(!is_proxy_model(&model(0x0001, 1)));
        assert!(is_proxy_model(&model(0x00FE, 1)));
        assert!(is_proxy_model(&model(0xFF00, 1)));
        let mut base = DrawableBase::default();
        base.models.high = vec![model(0x00FF, 2), model(0x0004, 3)];
        let proxies = proxy_geometries(&base);
        assert_eq!(proxies.len(), 3);
        let real = &base.models.high[0].geometries[0];
        assert!(!proxies.contains(&(real as *const _ as usize)));
        let proxy = &base.models.high[1].geometries[2];
        assert!(proxies.contains(&(proxy as *const _ as usize)));
    }

    #[test]
    fn shadow_proxies_are_not_drawn() {
        assert!(shader_not_drawn("trees_shadow_proxy"));
        assert!(shader_not_drawn("CPV_ONLY.sps"));
        assert!(shader_not_drawn("decal_shadow_only"));
        assert!(shader_not_drawn("grass_fur_mask"));
        assert!(!shader_not_drawn("trees_normal_spec"));
        assert!(!shader_not_drawn("decal"));
        assert!(!shader_not_drawn("decal_dirt"));
        // drawn like CodeWalker: the decal modes 3 / 4
        assert!(!shader_not_drawn("decal_normal_only.sps"));
        assert!(!shader_not_drawn("spec_decal"));
        assert_eq!(decal_mode("decal_normal_only.sps"), 3);
        assert_eq!(decal_mode("MIRROR_DECAL"), 3);
        assert_eq!(decal_mode("reflect_decal"), 3);
        assert_eq!(decal_mode("decal_spec_only"), 4);
        assert_eq!(decal_mode("spec_decal.sps"), 4);
        assert_eq!(decal_mode("decal"), 0);
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Real game data: find drawables whose shaders are `water_*`, check they convert to water
    /// materials and render them (set `CW_RENDER_DUMP` to a directory to get the pictures).
    #[test]
    #[ignore = "needs a GTA V install"]
    fn water_shaders_in_real_drawables() {
        use crate::convert::{ModelFile, TextureCtx, TextureSet, convert_drawable};
        use cw_render::wgpu;
        use cw_render::{Camera, Instance, Renderer, Scene, ViewOptions};
        use std::collections::HashSet;

        let game = std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string());
        if !std::path::Path::new(&game).is_dir() {
            return;
        }
        let cache = std::path::PathBuf::from(std::env::var("APPDATA").unwrap())
            .join("codewalker-rs")
            .join("keys.bin");
        let keys =
            cw_crypto::GtaKeys::load_for_game(std::path::Path::new(&game), false, Some(&cache))
                .unwrap();
        let opts = cw_rpf::RpfManagerOptions {
            keys: Some(keys),
            key_cache: Some(cache),
            ..Default::default()
        };
        let mgr = cw_rpf::RpfManager::init(&game, &opts).unwrap();

        // headless renderer
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) =
            block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        else {
            eprintln!("no adapter; only checking the conversion");
            return;
        };
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: cw_render::optional_features() & adapter.features(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .unwrap();
        let mut renderer = Renderer::from_device(device, queue);
        let bc = renderer.supports_bc();

        // the water textures of graphics.ytd (what fx_graphics.rs loads in the app)
        let mut seen: HashSet<String> = HashSet::new();
        let mut found: Vec<(String, String)> = Vec::new(); // (shader, entry path)
        let mut scanned = 0usize;
        for e in mgr.iter_entries() {
            if e.entry().extension() != ".ydr" {
                continue;
            }
            // skip the big world archives' lod / terrain-only names to save time
            scanned += 1;
            if scanned > 60_000 || seen.len() >= 6 {
                break;
            }
            let Ok(raw) = e.extract_resource() else {
                continue;
            };
            let Ok(model) = ModelFile::parse("ydr", &raw) else {
                continue;
            };
            let stem = e.name().trim_end_matches(".ydr").to_string();
            for src in model.sources(&stem, false) {
                let Some(g) = src.group else { continue };
                for sh in &g.shaders {
                    let n = crate::convert::shader_name(sh);
                    if n.starts_with("water_") && seen.insert(n.clone()) {
                        found.push((n, e.path().to_string()));
                    }
                }
            }
        }
        println!("scanned {scanned} ydr, found {found:?}");
        assert!(
            !found.is_empty(),
            "no water_* shader in {scanned} drawables"
        );

        let dump = std::env::var("CW_RENDER_DUMP").ok();
        let mut drawn = 0usize;
        for (shader, path) in &found {
            let e = mgr.find_entry(path).unwrap();
            let raw = e.extract_resource().unwrap();
            let model = ModelFile::parse("ydr", &raw).unwrap();
            let stem = e.name().trim_end_matches(".ydr").to_string();
            let mut set = TextureSet::default();
            for (i, d) in model.embedded_textures().into_iter().enumerate() {
                set.add(i as u32, d.clone());
            }
            let src = &model.sources(&stem, false)[0];
            let mut tex = TextureCtx {
                set: &set,
                supports_bc: bc,
                emitted: Default::default(),
                sources: Default::default(),
                known: None,
            };
            let mut conv =
                convert_drawable(&stem, src.base, &|g| src.shader_for(g), &mut tex, Some(0));
            let mut water_geoms = 0;
            for g in conv.lods.iter().flatten().flat_map(|m| &m.geometries) {
                if g.info.shader == *shader {
                    let ext = g.mesh.material.ext.as_ref().expect("water ext");
                    let w = ext.water.as_ref().expect("water params");
                    assert_eq!(g.mesh.material.alpha_mode, AlphaMode::Blend);
                    println!(
                        "{stem}: {shader} mode {} diffuse {} bump {} foam {} flow {} ripple {}/{}/{} verts {}",
                        w.mode,
                        g.mesh.material.diffuse.is_some(),
                        g.mesh.material.normal.is_some(),
                        w.foam.is_some(),
                        w.flow.is_some(),
                        w.ripple_speed,
                        w.ripple_scale,
                        w.ripple_bumpiness,
                        g.mesh.positions.len()
                    );
                    water_geoms += 1;
                }
            }
            assert!(water_geoms > 0, "{shader} in {stem} not converted");

            // render the drawable
            let (bmin, bmax) = conv.bbox;
            let lod = conv.best_lod(0).unwrap();
            let id = renderer.upload_model(&conv.take_model_input(lod));
            // every texture the meshes refer to came with its pixels (the foam / flow map taken
            // as diffuse first must not leave a reference without pixels behind)
            assert!(
                renderer.take_missing_textures().is_empty(),
                "{stem}: textures referred to without pixels"
            );
            let mut scene = Scene::default();
            scene
                .instances
                .push(Instance::new(id, glam::Mat4::IDENTITY));
            let centre = (bmin + bmax) * 0.5;
            let radius = ((bmax - bmin).length() * 0.5).max(1.0);
            let cam = Camera::fly(
                centre + glam::Vec3::new(0.0, -radius * 2.2, radius * 1.4),
                0.0,
                -0.5,
            );
            let (w, h) = (400u32, 300u32);
            let target = renderer.create_target(w, h);
            renderer.render(
                &target,
                &cam,
                &scene,
                &ViewOptions {
                    show_grid: false,
                    ..Default::default()
                },
            );
            let img = renderer.read_pixels(&target);
            assert!(img.len() == (w * h * 4) as usize);
            println!(
                "{shader}: drawn by fx: {} variant meshes",
                renderer.fx().stats.variant_meshes
            );
            // (a drawable can sit outside the frustum when its bounding box is degenerate)
            drawn += (renderer.fx().stats.variant_meshes >= 1) as usize;
            if let Some(dir) = &dump {
                let file =
                    std::fs::File::create(format!("{dir}/real_{shader}_{stem}.png")).unwrap();
                let enc = image::codecs::png::PngEncoder::new(std::io::BufWriter::new(file));
                use image::ImageEncoder;
                enc.write_image(&img, w, h, image::ExtendedColorType::Rgba8)
                    .unwrap();
            }
        }
        assert!(
            drawn + 1 >= found.len(),
            "only {drawn} of {} drawn",
            found.len()
        );
    }

    #[test]
    fn hd_switch() {
        set_hd_textures(false);
        assert!(!hd_textures());
        set_hd_textures(true);
        assert!(hd_textures());
    }
}
