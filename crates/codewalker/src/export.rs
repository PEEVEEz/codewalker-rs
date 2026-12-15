//! Export helpers shared by the explorer and the viewers: XML conversion, texture export
//! (DDS / PNG) and model export (Wavefront OBJ + MTL + PNG textures).
//!
//! Everything here is blocking and meant to run inside a [`crate::game::Pending`] job.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use cw_meta::{Meta, PsoFile, RbfFile, meta_to_xml, pso_to_xml, rbf_to_xml};
use cw_resource::dds::{decode_rgba8, from_dds, to_dds};
use cw_resource::drawable::Lod;
use cw_resource::texture::{Texture, TextureDictionary};

use crate::convert::{ModelFile, TextureSet, diffuse_texture};
use crate::filetype::{LoadedFile, MetaFormat, detect_meta_format};

/// Convert a Meta / PSO / RBF file (YMAP, YTYP, YMT, PSO, ...) to CodeWalker-style XML.
pub fn to_xml(file: &LoadedFile) -> Result<String, String> {
    match detect_meta_format(file.resource.as_ref(), &file.bytes) {
        Some(MetaFormat::Meta) => {
            let r = file.resource()?;
            let m = Meta::from_resource(r).map_err(|e| format!("{}: {e}", file.name))?;
            Ok(meta_to_xml(&m))
        }
        Some(MetaFormat::Pso) => {
            let p = PsoFile::from_bytes(&file.bytes).map_err(|e| format!("{}: {e}", file.name))?;
            Ok(pso_to_xml(&p))
        }
        Some(MetaFormat::Rbf) => {
            let r = RbfFile::from_bytes(&file.bytes).map_err(|e| format!("{}: {e}", file.name))?;
            Ok(rbf_to_xml(&r))
        }
        None => {
            if file.resource.is_some() {
                Err(format!(
                    "{}: XML export of this resource type is not supported",
                    file.name
                ))
            } else {
                Err(format!(
                    "{}: not a Meta (RSC7 v2), PSO (PSIN) or RBF (RBF0) file",
                    file.name
                ))
            }
        }
    }
}

/// All textures held by a file: a YTD, a DDS, or the embedded dictionaries of YDR / YDD / YFT.
pub fn collect_textures(file: &LoadedFile) -> Result<Vec<Texture>, String> {
    match file.ext.as_str() {
        "ytd" => {
            let d = TextureDictionary::from_resource(file.resource()?)
                .map_err(|e| format!("{}: {e}", file.name))?;
            Ok(d.textures)
        }
        "dds" => {
            let mut t = from_dds(&file.bytes).map_err(|e| format!("{}: {e}", file.name))?;
            if t.name.is_empty() {
                t.base.name = file.stem().to_string();
            }
            Ok(vec![t])
        }
        "ydr" | "ydd" | "yft" => {
            let m = ModelFile::parse(&file.ext, file.resource()?)?;
            let mut out: Vec<Texture> = Vec::new();
            for d in m.embedded_textures() {
                for t in &d.textures {
                    if !out
                        .iter()
                        .any(|x| x.name_hash == t.name_hash && x.name == t.name)
                    {
                        out.push(t.clone());
                    }
                }
            }
            Ok(out)
        }
        x => Err(format!("cannot read textures from .{x} files")),
    }
}

/// A file system safe file stem for a texture.
pub fn safe_name(name: &str, hash: u32) -> String {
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

/// Encode RGBA8 pixels as PNG.
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(rgba, w, h, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("encoding PNG: {e}"))?;
    Ok(out)
}

/// Mip 0 of a texture as PNG.
pub fn texture_png(t: &Texture) -> Result<Vec<u8>, String> {
    let (w, h, rgba) = decode_rgba8(t, 0).map_err(|e| format!("{}: {e}", t.name))?;
    encode_png(w, h, &rgba)
}

/// A texture as DDS.
pub fn texture_dds(t: &Texture) -> Result<Vec<u8>, String> {
    to_dds(t).map_err(|e| format!("{}: {e}", t.name))
}

/// Write textures into `dir` as DDS or PNG; returns a summary.
pub fn export_textures(textures: &[Texture], dir: &Path, png: bool) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut ok = 0;
    let mut errs = Vec::new();
    for t in textures {
        let mut stem = safe_name(&t.name, t.name_hash);
        let n = used.entry(stem.to_lowercase()).or_insert(0);
        *n += 1;
        if *n > 1 {
            stem = format!("{stem}_{n}");
        }
        let (ext, data) = if png {
            ("png", texture_png(t))
        } else {
            ("dds", texture_dds(t))
        };
        match data {
            Ok(bytes) => {
                let p = dir.join(format!("{stem}.{ext}"));
                match std::fs::write(&p, bytes) {
                    Ok(()) => ok += 1,
                    Err(e) => errs.push(format!("{}: {e}", p.display())),
                }
            }
            Err(e) => errs.push(e),
        }
    }
    let mut msg = format!(
        "exported {ok}/{} textures to {}",
        textures.len(),
        dir.display()
    );
    if !errs.is_empty() {
        let _ = write!(msg, " ({} failed: {})", errs.len(), errs.join("; "));
    }
    if ok == 0 && !textures.is_empty() {
        return Err(msg);
    }
    Ok(msg)
}

/// Export the models of a YDR / YDD / YFT (highest LOD) as OBJ + MTL with PNG diffuse textures.
/// `extra` holds additional dictionaries (e.g. a sibling YTD).
pub fn export_obj(
    file: &LoadedFile,
    out: &Path,
    extra: Option<&TextureSet>,
) -> Result<String, String> {
    let model = ModelFile::parse(&file.ext, file.resource()?)?;
    let sources = model.sources(file.stem(), false);
    if sources.is_empty() {
        return Err(format!("{}: no drawables to export", file.name));
    }
    let mut set = TextureSet::default();
    for (i, d) in model.embedded_textures().into_iter().enumerate() {
        set.add(i as u32 + 1, d.clone());
    }
    let mtl_path = out.with_extension("mtl");
    let mtl_file = mtl_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "model.mtl".into());
    let mut obj = String::new();
    let mut mtl = String::new();
    let _ = writeln!(obj, "# exported by CodeWalker RS from {}", file.name);
    let _ = writeln!(obj, "mtllib {mtl_file}");
    let mut materials: HashMap<String, String> = HashMap::new();
    let mut pngs: Vec<(String, Vec<u8>)> = Vec::new();
    let (mut vbase, mut vcount, mut errors) = (1usize, 0usize, 0usize);
    for src in &sources {
        let lods = [Lod::High, Lod::Med, Lod::Low, Lod::VLow];
        let Some(models) = lods
            .iter()
            .map(|l| src.base.models_for_lod(*l))
            .find(|m| !m.is_empty())
        else {
            continue;
        };
        for (mi, m) in models.iter().enumerate() {
            for (gi, g) in m.geometries.iter().enumerate() {
                let md = match g.decode_mesh() {
                    Ok(md) => md,
                    Err(e) => {
                        log::warn!("{} model {mi} geometry {gi}: {e}", src.name);
                        errors += 1;
                        continue;
                    }
                };
                let _ = writeln!(obj, "o {}_{mi}_{gi}", safe_name(&src.name, 0));
                // material
                let sh = src.shader_for(g);
                let diffuse = sh.and_then(diffuse_texture);
                let mat_key = diffuse
                    .as_ref()
                    .map(|(n, h)| safe_name(n, *h))
                    .unwrap_or_else(|| "default".into());
                if !materials.contains_key(&mat_key) {
                    let _ = writeln!(mtl, "newmtl {mat_key}\nKd 1 1 1\nKa 0 0 0\nKs 0 0 0");
                    if let Some((n, h)) = &diffuse {
                        let found = set
                            .find(n, *h)
                            .or_else(|| extra.and_then(|e| e.find(n, *h)));
                        if let Some((_, t)) = found {
                            match texture_png(t) {
                                Ok(p) => {
                                    let fname = format!("{mat_key}.png");
                                    let _ = writeln!(mtl, "map_Kd {fname}");
                                    pngs.push((fname, p));
                                }
                                Err(e) => log::warn!("{e}"),
                            }
                        }
                    }
                    mtl.push('\n');
                    materials.insert(mat_key.clone(), mat_key.clone());
                }
                let _ = writeln!(obj, "usemtl {mat_key}");
                let n = md.positions.len();
                for p in &md.positions {
                    let _ = writeln!(obj, "v {} {} {}", p.x, p.z, -p.y);
                }
                let has_uv = md.texcoords[0].len() == n;
                let has_n = md.normals.len() == n;
                if has_uv {
                    for t in &md.texcoords[0] {
                        let _ = writeln!(obj, "vt {} {}", t.x, 1.0 - t.y);
                    }
                }
                if has_n {
                    for v in &md.normals {
                        let _ = writeln!(obj, "vn {} {} {}", v.x, v.z, -v.y);
                    }
                }
                for tri in md.indices.as_chunks::<3>().0 {
                    let f = |i: u32| {
                        let k = vbase + i as usize;
                        match (has_uv, has_n) {
                            (true, true) => format!("{k}/{k}/{k}"),
                            (true, false) => format!("{k}/{k}"),
                            (false, true) => format!("{k}//{k}"),
                            (false, false) => format!("{k}"),
                        }
                    };
                    if tri.iter().all(|&i| (i as usize) < n) {
                        let _ = writeln!(obj, "f {} {} {}", f(tri[0]), f(tri[1]), f(tri[2]));
                    }
                }
                vbase += n;
                vcount += n;
            }
        }
    }
    if vcount == 0 {
        return Err(format!("{}: no decodable geometry", file.name));
    }
    if let Some(d) = out.parent()
        && !d.as_os_str().is_empty()
    {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(out, obj).map_err(|e| format!("{}: {e}", out.display()))?;
    std::fs::write(&mtl_path, mtl).map_err(|e| format!("{}: {e}", mtl_path.display()))?;
    for (n, p) in &pngs {
        let path = out.with_file_name(n);
        std::fs::write(&path, p).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(format!(
        "wrote {} ({vcount} vertices, {} materials, {} textures{})",
        out.display(),
        materials.len(),
        pngs.len(),
        if errors > 0 {
            format!(", {errors} geometries failed")
        } else {
            String::new()
        }
    ))
}
