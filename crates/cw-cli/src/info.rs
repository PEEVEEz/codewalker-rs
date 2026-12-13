//! `cw info`: human readable summaries of game files.

use std::fmt::Write as _;

use anyhow::{Result, anyhow, bail};
use cw_core::{JenkIndex, RawResource};
use cw_formats::{Gxt2File, YndFile, YnvFile};
use cw_resource::bounds::{Bounds, BoundsDictionary};
use cw_resource::drawable::{Drawable, DrawableBase, DrawableDictionary, Lod};
use cw_resource::frag::FragType;
use cw_resource::shader::ShaderGroup;
use cw_resource::texture::{Texture, TextureDictionary};

use crate::ctx::{Input, Payload};

fn e<T>(r: cw_core::Result<T>) -> Result<T> {
    r.map_err(|x| anyhow!("{x}"))
}

/// Summary of a texture list.
pub fn describe_textures<'a>(textures: impl IntoIterator<Item = &'a Texture>) -> String {
    let mut s = String::new();
    for (i, t) in textures.into_iter().enumerate() {
        let _ = writeln!(
            s,
            "  [{i}] {:<32} {:>5}x{:<5} {:<14} mips={} data={}B",
            t.name,
            t.width,
            t.height,
            t.format.name(),
            t.levels,
            t.data.len()
        );
    }
    s
}

/// Summary of a texture dictionary.
pub fn describe_ytd(d: &TextureDictionary) -> String {
    format!(
        "Texture dictionary: {} textures\n{}",
        d.textures.len(),
        describe_textures(&d.textures)
    )
}

fn describe_shaders(group: Option<&ShaderGroup>, s: &mut String) {
    let Some(g) = group else {
        return;
    };
    let _ = writeln!(s, "  Shaders: {}", g.shaders.len());
    for (i, sh) in g.shaders.iter().enumerate() {
        let mut texs = Vec::new();
        for (p, h) in sh
            .parameters_list
            .parameters
            .iter()
            .zip(&sh.parameters_list.hashes)
        {
            if let cw_resource::shader::ShaderParamValue::Texture(t) = &p.data {
                texs.push(format!("{}={}", h, t.name));
            }
        }
        let _ = writeln!(
            s,
            "    [{i}] {} ({} params){}",
            sh.name_string(),
            sh.parameter_count,
            if texs.is_empty() {
                String::new()
            } else {
                format!(" textures: {}", texs.join(", "))
            }
        );
    }
    if let Some(td) = &g.texture_dictionary {
        let _ = writeln!(s, "  Embedded textures: {}", td.textures.len());
        s.push_str(&describe_textures(&td.textures));
    }
}

/// Summary of a drawable base (models, geometries, skeleton).
pub fn describe_base(b: &DrawableBase, s: &mut String) {
    let _ = writeln!(
        s,
        "  Bounds: ({:.2}, {:.2}, {:.2}) .. ({:.2}, {:.2}, {:.2}), radius {:.2}",
        b.bounding_box_min.x,
        b.bounding_box_min.y,
        b.bounding_box_min.z,
        b.bounding_box_max.x,
        b.bounding_box_max.y,
        b.bounding_box_max.z,
        b.bounding_sphere_radius
    );
    for (lod, name) in [
        (Lod::High, "high"),
        (Lod::Med, "med"),
        (Lod::Low, "low"),
        (Lod::VLow, "vlow"),
    ] {
        let models = b.models_for_lod(lod);
        if models.is_empty() {
            continue;
        }
        let geoms: usize = models.iter().map(|m| m.geometries.len()).sum();
        let verts: usize = models
            .iter()
            .flat_map(|m| &m.geometries)
            .map(|g| g.vertices_count as usize)
            .sum();
        let tris: usize = models
            .iter()
            .flat_map(|m| &m.geometries)
            .map(|g| g.triangles_count as usize)
            .sum();
        let _ = writeln!(
            s,
            "  LOD {name}: {} models, {geoms} geometries, {verts} vertices, {tris} triangles",
            models.len()
        );
        for (mi, m) in models.iter().enumerate() {
            for (gi, g) in m.geometries.iter().enumerate() {
                let shader = b
                    .shader_for(g)
                    .map(|x| x.name_string())
                    .unwrap_or_else(|| "?".into());
                let _ = writeln!(
                    s,
                    "    model {mi} geom {gi}: {} verts, {} tris, stride {}, shader {shader}",
                    g.vertices_count, g.triangles_count, g.vertex_stride
                );
            }
        }
    }
    describe_shaders(b.shader_group.as_ref(), s);
    if let Some(sk) = &b.skeleton {
        let _ = writeln!(s, "  Skeleton: {} bones", sk.bones.len());
    }
    if let Some(j) = &b.joints {
        let _ = writeln!(
            s,
            "  Joints: {} rotation limits, {} translation limits",
            j.rotation_limits.len(),
            j.translation_limits.len()
        );
    }
}

/// Summary of a YDR.
pub fn describe_ydr(d: &Drawable) -> String {
    let mut s = format!("Drawable '{}'\n", d.name);
    describe_base(&d.base, &mut s);
    if !d.light_attributes.is_empty() {
        let _ = writeln!(s, "  Lights: {}", d.light_attributes.len());
    }
    if let Some(b) = &d.bound {
        let _ = writeln!(s, "  Collision: {}", describe_bounds_line(b));
    }
    s
}

/// Summary of a YDD.
pub fn describe_ydd(d: &DrawableDictionary) -> String {
    let mut s = format!("Drawable dictionary: {} drawables\n", d.drawables.len());
    for (h, dr) in d.iter() {
        let _ = writeln!(
            s,
            " Drawable {} ({:08X})",
            JenkIndex::global().name_or_hex(h),
            h
        );
        describe_base(&dr.base, &mut s);
    }
    s
}

/// Summary of a YFT.
pub fn describe_yft(f: &FragType) -> String {
    let mut s = format!("Fragment '{}'\n", f.name);
    let _ = writeln!(s, "  Sphere: radius {:.2}", f.bounding_sphere_radius);
    for (src, d) in f.all_drawables() {
        let _ = writeln!(s, " Drawable {src:?}");
        let mut tmp = String::new();
        describe_base(&d.base, &mut tmp);
        s.push_str(&tmp);
    }
    if !f.glass_windows.is_empty() {
        let _ = writeln!(s, "  Glass windows: {}", f.glass_windows.len());
    }
    if let Some(sk) = f.skeleton() {
        let _ = writeln!(s, "  Skeleton: {} bones", sk.bones.len());
    }
    s
}

fn describe_bounds_line(b: &Bounds) -> String {
    let tris = b.to_triangles().len();
    let kids = b.composite().map(|c| c.children.iter().flatten().count());
    match (b.aabb(), kids) {
        (Some((lo, hi)), Some(k)) => format!(
            "{:?}, {k} children, {tris} triangles, aabb ({:.1},{:.1},{:.1})..({:.1},{:.1},{:.1})",
            b.bounds_type, lo.x, lo.y, lo.z, hi.x, hi.y, hi.z
        ),
        (Some((lo, hi)), None) => format!(
            "{:?}, {tris} triangles, aabb ({:.1},{:.1},{:.1})..({:.1},{:.1},{:.1})",
            b.bounds_type, lo.x, lo.y, lo.z, hi.x, hi.y, hi.z
        ),
        (None, _) => format!("{:?}, {tris} triangles", b.bounds_type),
    }
}

/// Summary of a YBN.
pub fn describe_ybn(b: &Bounds) -> String {
    let mut s = format!("Bounds: {}\n", describe_bounds_line(b));
    if let Some(c) = b.composite() {
        for (i, ch) in c.children.iter().enumerate() {
            match ch {
                Some(ch) => {
                    let _ = writeln!(s, "  child {i}: {}", describe_bounds_line(ch));
                }
                None => {
                    let _ = writeln!(s, "  child {i}: (none)");
                }
            }
        }
    }
    s
}

/// Dispatch on extension / content and describe `input`.
pub fn describe(input: &Input) -> Result<String> {
    match (input.ext.as_str(), &input.payload) {
        ("gxt2", Payload::Bytes(b)) => {
            let f = e(Gxt2File::from_bytes(b))?;
            Ok(format!("GXT2: {} entries\n", f.text_entries.len()))
        }
        (_, Payload::Bytes(b)) => describe_bytes(input, b),
        (ext, Payload::Resource(r)) => describe_resource(ext, r, &input.name),
    }
}

fn describe_bytes(input: &Input, b: &[u8]) -> Result<String> {
    if input.ext == "rpf" || (b.len() > 4 && &b[0..4] == b"RPF7") {
        let f = cw_rpf::RpfFile::from_bytes(&input.name, b.to_vec(), cw_crypto::global())
            .map_err(|x| anyhow!("{x}"))?;
        return Ok(describe_rpf(&f));
    }
    if cw_meta::PsoFile::is_pso(b) {
        return Ok(format!("PSO file, {} bytes (use `cw xml`)\n", b.len()));
    }
    if cw_meta::RbfFile::is_rbf(b) {
        return Ok(format!("RBF file, {} bytes (use `cw xml`)\n", b.len()));
    }
    Ok(format!("Plain file '{}', {} bytes\n", input.name, b.len()))
}

/// Summary of an opened archive.
pub fn describe_rpf(f: &cw_rpf::RpfFile) -> String {
    let c = &f.counts;
    format!(
        "RPF archive '{}': version {:#x}, encryption {:?}, {} entries\n  files {} (resources {}, binary {}), folders {}\n  with nested archives: {} rpfs, {} files\n",
        f.name,
        f.version,
        f.encryption,
        f.entry_count,
        c.total_files,
        c.total_resources,
        c.total_binary_files,
        c.total_folders,
        c.grand_total_rpfs,
        c.grand_total_files
    )
}

fn describe_resource(ext: &str, r: &RawResource, name: &str) -> Result<String> {
    let mut s = format!(
        "{name}: resource version {}, system {}B, graphics {}B\n",
        r.version,
        r.system.len(),
        r.graphics.len()
    );
    match ext {
        "ytd" => s.push_str(&describe_ytd(&e(TextureDictionary::from_resource(r))?)),
        "ydr" => s.push_str(&describe_ydr(&e(Drawable::from_resource(r))?)),
        "ydd" => s.push_str(&describe_ydd(&e(DrawableDictionary::from_resource(r))?)),
        "yft" => s.push_str(&describe_yft(&e(FragType::from_resource(r))?)),
        "ybn" => s.push_str(&describe_ybn(&e(Bounds::from_resource(r))?)),
        "ybd" => {
            let d = e(BoundsDictionary::from_resource(r))?;
            let _ = writeln!(s, "Bounds dictionary: {} bounds", d.bounds.len());
        }
        "ynd" => {
            let f = e(YndFile::from_resource_named(r, name))?;
            let _ = writeln!(
                s,
                "YND: {} nodes, {} links, {} junctions, cell ({}, {})",
                f.nodes.len(),
                f.links.len(),
                f.junctions.len(),
                f.cell_x,
                f.cell_y
            );
        }
        "ynv" => {
            let f = e(YnvFile::from_resource(r))?;
            let _ = writeln!(
                s,
                "YNV: {} vertices, {} polys, {} edges, {} portals, {} points",
                f.vertices.len(),
                f.polys.len(),
                f.edges.len(),
                f.portals.len(),
                f.points.len()
            );
        }
        "ymap" => {
            let f = e(cw_meta::YmapFile::from_resource(r))?;
            let _ = writeln!(
                s,
                "YMAP '{}': {} entities ({} root), {} car generators, {} occluders, {} grass batches, flags {:#x}",
                f.name,
                f.all_entities.len(),
                f.root_entities.len(),
                f.car_generators.len(),
                f.box_occluders.len() + f.occlude_models.len(),
                f.grass_batches.len(),
                f.flags
            );
            let _ = writeln!(
                s,
                "  streaming extents ({:.0},{:.0},{:.0})..({:.0},{:.0},{:.0})",
                f.streaming_extents_min.x,
                f.streaming_extents_min.y,
                f.streaming_extents_min.z,
                f.streaming_extents_max.x,
                f.streaming_extents_max.y,
                f.streaming_extents_max.z
            );
        }
        "ytyp" => {
            let f = e(cw_meta::YtypFile::from_resource(r, Some(name)))?;
            let _ = writeln!(
                s,
                "YTYP '{}': {} archetypes, {} dependencies",
                f.name,
                f.archetypes.len(),
                f.dependencies.len()
            );
        }
        _ => {
            let _ = writeln!(
                s,
                "(unknown resource type '.{ext}'; try `cw xml` for meta resources)"
            );
        }
    }
    Ok(s)
}

/// Fail helper for commands that need a resource.
pub fn require_ext(input: &Input, exts: &[&str]) -> Result<()> {
    if exts.contains(&input.ext.as_str()) {
        Ok(())
    } else {
        bail!("{}: expected one of {:?}", input.name, exts)
    }
}
