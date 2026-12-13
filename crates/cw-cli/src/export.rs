//! `cw tex` and `cw model`: texture and mesh export.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use clap::ValueEnum;
use cw_core::{JenkIndex, joaat_lower};
use cw_resource::dds::{decode_rgba8, to_dds};
use cw_resource::drawable::{Drawable, DrawableBase, DrawableDictionary, Lod};
use cw_resource::frag::{FragDrawableSource, FragType};
use cw_resource::shader::{ShaderFx, ShaderGroup, ShaderParamValue};
use cw_resource::texture::{Texture, TextureDictionary};

use crate::ctx::{Input, Session, find_sibling};
use crate::gltf::{Material, Mesh, Primitive, Scene, to_gltf_space, write_glb, write_obj};

fn e<T>(r: cw_core::Result<T>) -> Result<T> {
    r.map_err(|x| anyhow!("{x}"))
}

/// Texture export format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum TexFormat {
    /// DirectDraw Surface (all mips, original compression).
    Dds,
    /// PNG (mip 0, decoded to RGBA8).
    Png,
}

/// Requested level of detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum LodArg {
    /// High.
    High,
    /// Medium.
    Med,
    /// Low.
    Low,
    /// Very low.
    Vlow,
}

impl LodArg {
    fn lod(self) -> Lod {
        match self {
            LodArg::High => Lod::High,
            LodArg::Med => Lod::Med,
            LodArg::Low => Lod::Low,
            LodArg::Vlow => Lod::VLow,
        }
    }
}

/// All textures held by `input` (a YTD, or the embedded dictionaries of YDR / YDD / YFT).
pub fn collect_textures(input: &Input) -> Result<Vec<Texture>> {
    let r = input.resource()?;
    let mut out: Vec<Texture> = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut add = |d: &TextureDictionary| {
        for (h, t) in d.hashes.iter().zip(&d.textures) {
            if seen.insert(*h) {
                out.push(t.clone());
            }
        }
    };
    match input.ext.as_str() {
        "ytd" => add(&e(TextureDictionary::from_resource(r))?),
        "ydr" => {
            let d = e(Drawable::from_resource(r))?;
            if let Some(t) = d
                .base
                .shader_group
                .as_ref()
                .and_then(|g| g.texture_dictionary.as_ref())
            {
                add(t);
            }
        }
        "ydd" => {
            let d = e(DrawableDictionary::from_resource(r))?;
            for (_, dr) in d.iter() {
                if let Some(t) = dr
                    .base
                    .shader_group
                    .as_ref()
                    .and_then(|g| g.texture_dictionary.as_ref())
                {
                    add(t);
                }
            }
        }
        "yft" => {
            let f = e(FragType::from_resource(r))?;
            for (_, dr) in f.all_drawables() {
                if let Some(t) = dr
                    .base
                    .shader_group
                    .as_ref()
                    .and_then(|g| g.texture_dictionary.as_ref())
                {
                    add(t);
                }
            }
        }
        x => bail!("cannot read textures from .{x} files"),
    }
    Ok(out)
}

fn safe_file_stem(name: &str, hash: u32) -> String {
    let n: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '(' | ')') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if n.is_empty() {
        format!("{hash:08x}")
    } else {
        n
    }
}

/// Encode texture mip 0 as PNG bytes.
pub fn texture_png(t: &Texture) -> Result<Vec<u8>> {
    use image::ImageEncoder;
    let (w, h, rgba) = e(decode_rgba8(t, 0))?;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&rgba, w, h, image::ExtendedColorType::Rgba8)
        .context("encoding PNG")?;
    Ok(out)
}

/// Write textures into `dir`; returns (written, errors).
pub fn export_textures(
    textures: &[Texture],
    dir: &Path,
    fmt: TexFormat,
) -> Result<(usize, Vec<String>)> {
    std::fs::create_dir_all(dir)?;
    let mut used: HashMap<String, usize> = HashMap::new();
    let (mut ok, mut errs) = (0, Vec::new());
    for t in textures {
        let mut stem = safe_file_stem(&t.name, t.name_hash);
        let n = used.entry(stem.to_lowercase()).or_insert(0);
        *n += 1;
        if *n > 1 {
            stem = format!("{stem}_{n}");
        }
        let (ext, data) = match fmt {
            TexFormat::Dds => ("dds", e(to_dds(t))),
            TexFormat::Png => ("png", texture_png(t)),
        };
        match data {
            Ok(bytes) => {
                std::fs::write(dir.join(format!("{stem}.{ext}")), bytes)?;
                ok += 1;
            }
            Err(err) => errs.push(format!("{}: {err:#}", t.name)),
        }
    }
    Ok((ok, errs))
}

/// `cw tex` implementation.
pub fn tex_command(input: &Input, out: &Path, fmt: TexFormat) -> Result<()> {
    let textures = collect_textures(input)?;
    if textures.is_empty() {
        bail!("{} contains no textures", input.name);
    }
    let (ok, errs) = export_textures(&textures, out, fmt)?;
    println!(
        "exported {ok}/{} textures to {}",
        textures.len(),
        out.display()
    );
    for er in &errs {
        eprintln!("  failed: {er}");
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// models
// ---------------------------------------------------------------------------------------------

struct Source<'a> {
    name: String,
    base: &'a DrawableBase,
    group: Option<&'a ShaderGroup>,
}

fn frag_label(s: FragDrawableSource) -> String {
    match s {
        FragDrawableSource::Main => "main".into(),
        FragDrawableSource::Cloth => "cloth".into(),
        FragDrawableSource::Array(i) => format!("array{i}"),
        FragDrawableSource::Child { lod, child, slot } => format!("lod{lod}_child{child}_{slot}"),
    }
}

/// The diffuse texture reference of a shader: `DiffuseSampler`, else the first texture parameter.
fn diffuse_texture(sh: &ShaderFx) -> Option<(String, u32)> {
    let wanted = [
        joaat_lower("diffusesampler"),
        joaat_lower("texturesampler"),
        joaat_lower("diffusetexture"),
    ];
    let params = &sh.parameters_list;
    let tex_of = |i: usize| match &params.parameters.get(i)?.data {
        ShaderParamValue::Texture(t) => Some((t.name.clone(), t.name_hash.0)),
        _ => None,
    };
    for w in wanted {
        if let Some(i) = params.hashes.iter().position(|h| h.0 == w)
            && let Some(t) = tex_of(i)
        {
            return Some(t);
        }
    }
    (0..params.parameters.len()).find_map(tex_of)
}

struct TextureSource<'a> {
    embedded: Vec<&'a TextureDictionary>,
    sibling: Option<TextureDictionary>,
    tried_sibling: bool,
}

impl TextureSource<'_> {
    fn lookup_png(&self, name: &str, hash: u32) -> Option<Result<Vec<u8>>> {
        let find = |d: &TextureDictionary| {
            d.find(hash)
                .or_else(|| (!name.is_empty()).then(|| d.find_by_name(name)).flatten())
                .map(texture_png)
        };
        self.embedded
            .iter()
            .find_map(|d| find(d))
            .or_else(|| self.sibling.as_ref().and_then(find))
    }

    fn has(&self, name: &str, hash: u32) -> bool {
        let f = |d: &TextureDictionary| {
            d.find(hash).is_some() || (!name.is_empty() && d.find_by_name(name).is_some())
        };
        self.embedded.iter().any(|d| f(d)) || self.sibling.as_ref().is_some_and(f)
    }
}

/// Build the export scene for a YDR / YDD / YFT input.
pub fn build_scene(
    sess: &mut Session,
    input: &Input,
    lod: LodArg,
    with_textures: bool,
) -> Result<Scene> {
    let r = input.resource()?;
    enum Holder {
        Ydr(Box<Drawable>),
        Ydd(Box<DrawableDictionary>),
        Yft(Box<FragType>),
    }
    let holder = match input.ext.as_str() {
        "ydr" => Holder::Ydr(Box::new(e(Drawable::from_resource(r))?)),
        "ydd" => Holder::Ydd(Box::new(e(DrawableDictionary::from_resource(r))?)),
        "yft" => Holder::Yft(Box::new(e(FragType::from_resource(r))?)),
        x => bail!("cannot export models from .{x} files (expected ydr, ydd or yft)"),
    };
    let stem = input.stem().to_string();
    let mut sources: Vec<Source> = Vec::new();
    match &holder {
        Holder::Ydr(d) => sources.push(Source {
            name: stem.clone(),
            base: &d.base,
            group: d.base.shader_group.as_ref(),
        }),
        Holder::Ydd(d) => {
            for (h, dr) in d.iter() {
                sources.push(Source {
                    name: JenkIndex::global().name_or_hex(h),
                    base: &dr.base,
                    group: dr.base.shader_group.as_ref(),
                });
            }
        }
        Holder::Yft(f) => {
            for (src, dr) in f.all_drawables() {
                sources.push(Source {
                    name: format!("{stem}_{}", frag_label(src)),
                    base: &dr.base,
                    group: f.shader_group().or(dr.base.shader_group.as_ref()),
                });
            }
        }
    }

    let mut tex_src = TextureSource {
        embedded: sources
            .iter()
            .filter_map(|s| s.group.and_then(|g| g.texture_dictionary.as_ref()))
            .collect(),
        sibling: None,
        tried_sibling: false,
    };

    let order: Vec<Lod> = {
        let first = lod.lod();
        let mut v = vec![first];
        v.extend(
            [Lod::High, Lod::Med, Lod::Low, Lod::VLow]
                .into_iter()
                .filter(|l| *l != first),
        );
        v
    };

    let mut scene = Scene::default();
    let mut material_ids: HashMap<(String, String), usize> = HashMap::new();
    let mut png_cache: HashMap<u32, Option<Vec<u8>>> = HashMap::new();

    for src in &sources {
        let Some((used_lod, models)) = order
            .iter()
            .map(|l| (*l, src.base.models_for_lod(*l)))
            .find(|(_, m)| !m.is_empty())
        else {
            continue;
        };
        for (mi, model) in src.base.models_for_lod(used_lod).iter().enumerate() {
            let mut mesh = Mesh {
                name: format!("{}_{}", src.name, mi),
                primitives: Vec::new(),
            };
            let _ = models;
            for (gi, g) in model.geometries.iter().enumerate() {
                let md = match g.decode_mesh() {
                    Ok(m) => m,
                    Err(err) => {
                        log::warn!("{} model {mi} geometry {gi}: {err}", src.name);
                        continue;
                    }
                };
                let n = md.positions.len();
                let mut prim = Primitive {
                    positions: md
                        .positions
                        .iter()
                        .map(|p| to_gltf_space(p.to_array()))
                        .collect(),
                    indices: md.indices.clone(),
                    ..Default::default()
                };
                if md.normals.len() == n {
                    prim.normals = md
                        .normals
                        .iter()
                        .map(|p| to_gltf_space(p.to_array()))
                        .collect();
                }
                if md.texcoords[0].len() == n {
                    prim.uv0 = md.texcoords[0].iter().map(|p| p.to_array()).collect();
                }
                if md.colours0.len() == n {
                    prim.colors = md.colours0.clone();
                }
                // material
                let shader = src
                    .group
                    .and_then(|grp| grp.shaders.get(g.shader_id as usize));
                if let Some(sh) = shader {
                    let diffuse = diffuse_texture(sh);
                    let key = (
                        sh.name_string(),
                        diffuse
                            .as_ref()
                            .map(|d| format!("{}:{:08x}", d.0, d.1))
                            .unwrap_or_default(),
                    );
                    let id = match material_ids.get(&key) {
                        Some(&id) => id,
                        None => {
                            let mut mat = Material {
                                name: format!("{}_{}", sh.name_string(), scene.materials.len()),
                                ..Default::default()
                            };
                            if with_textures && let Some((tname, thash)) = &diffuse {
                                if !tex_src.has(tname, *thash) && !tex_src.tried_sibling {
                                    tex_src.tried_sibling = true;
                                    let sib =
                                        find_sibling(sess, input, "ytd", None).or_else(|| {
                                            stem.strip_suffix("_hi").and_then(|s| {
                                                find_sibling(sess, input, "ytd", Some(s))
                                            })
                                        });
                                    tex_src.sibling =
                                        sib.and_then(|r| TextureDictionary::from_resource(&r).ok());
                                }
                                let cached =
                                    png_cache.entry(*thash).or_insert_with(|| {
                                        match tex_src.lookup_png(tname, *thash) {
                                            Some(Ok(p)) => Some(p),
                                            Some(Err(err)) => {
                                                log::warn!("texture {tname}: {err:#}");
                                                None
                                            }
                                            None => {
                                                log::warn!(
                                                    "texture {tname} ({thash:08x}) not found"
                                                );
                                                None
                                            }
                                        }
                                    });
                                if let Some(p) = cached {
                                    mat.texture_name = Some(safe_file_stem(tname, *thash));
                                    mat.png = Some(p.clone());
                                }
                            }
                            scene.materials.push(mat);
                            material_ids.insert(key, scene.materials.len() - 1);
                            scene.materials.len() - 1
                        }
                    };
                    prim.material = Some(id);
                }
                mesh.primitives.push(prim);
            }
            if !mesh.primitives.is_empty() {
                scene.meshes.push(mesh);
            }
        }
    }
    if scene.meshes.is_empty() {
        bail!("{} has no decodable geometry", input.name);
    }
    Ok(scene)
}

/// Write a scene to `out` as `.glb` or `.obj` (+ `.mtl` and PNG textures next to it).
pub fn write_scene(scene: &Scene, out: &Path) -> Result<()> {
    if let Some(d) = out.parent()
        && !d.as_os_str().is_empty()
    {
        std::fs::create_dir_all(d)?;
    }
    let ext = out
        .extension()
        .map(|x| x.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "glb" | "" => std::fs::write(out, write_glb(scene))?,
        "obj" => {
            let mtl_name = out.with_extension("mtl");
            let mtl_file = mtl_name
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (obj, mtl) = write_obj(scene, &mtl_file);
            std::fs::write(out, obj)?;
            std::fs::write(&mtl_name, mtl)?;
            for m in &scene.materials {
                if let (Some(n), Some(p)) = (&m.texture_name, &m.png) {
                    std::fs::write(out.with_file_name(format!("{n}.png")), p)?;
                }
            }
        }
        x => bail!("unknown output format .{x} (use .glb or .obj)"),
    }
    Ok(())
}

/// `cw model` implementation.
pub fn model_command(
    sess: &mut Session,
    input: &Input,
    out: &Path,
    lod: LodArg,
    textures: bool,
) -> Result<()> {
    let scene = build_scene(sess, input, lod, textures)?;
    write_scene(&scene, out)?;
    let prims: usize = scene.meshes.iter().map(|m| m.primitives.len()).sum();
    let verts: usize = scene
        .meshes
        .iter()
        .flat_map(|m| &m.primitives)
        .map(|p| p.positions.len())
        .sum();
    let tex = scene.materials.iter().filter(|m| m.png.is_some()).count();
    println!(
        "wrote {} ({} meshes, {prims} primitives, {verts} vertices, {} materials, {tex} textures)",
        out.display(),
        scene.meshes.len(),
        scene.materials.len()
    );
    Ok(())
}
