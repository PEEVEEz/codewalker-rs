//! `model_info`: the structure of a model (drawables, skeleton, shaders, models and geometries,
//! vertex colour ranges) as JSON, so questions like "which tint palette column does this prop
//! use" or "which bone is the door on" need no XML export.

use std::collections::BTreeSet;

use anyhow::{Result, anyhow, bail};
use cw_cli::ctx::{Input, Payload, input_from_entry};
use cw_core::JenkIndex;
use cw_resource::drawable::{Drawable, DrawableBase, DrawableDictionary, Lod, Skeleton};
use cw_resource::frag::{FragDrawableSource, FragType};
use cw_resource::shader::{ShaderGroup, ShaderParamValue};
use cw_world::search::name_of;
use glam::{Mat4, Vec3, Vec4};
use serde_json::{Value, json};

use crate::game::Loaded;

/// Vertex semantic names, by bit of `VertexDeclaration::flags` (CodeWalker `VertexSemantics`).
const SEMANTICS: [&str; 16] = [
    "Position",
    "BlendWeights",
    "BlendIndices",
    "Normal",
    "Colour0",
    "Colour1",
    "TexCoord0",
    "TexCoord1",
    "TexCoord2",
    "TexCoord3",
    "TexCoord4",
    "TexCoord5",
    "TexCoord6",
    "TexCoord7",
    "Tangent",
    "Binormal",
];

const LODS: [(Lod, &str); 4] = [
    (Lod::High, "high"),
    (Lod::Med, "med"),
    (Lod::Low, "low"),
    (Lod::VLow, "vlow"),
];

/// Options of one `model_info` call.
pub struct Opts {
    /// LODs given in full (`high`, `med`, `low`, `vlow` or `all`); the others get counts only.
    pub lod: String,
    /// Drawable of a YDD (name or index); `None`: the archetype's, else the first.
    pub drawable: Option<String>,
    /// Include the skeleton's bones.
    pub bones: bool,
    /// Include the shader parameters (textures are always listed).
    pub params: bool,
}

/// A model file found for a spec, plus the archetype it came from.
struct Found {
    input: Input,
    path: String,
    archetype: Option<u32>,
}

/// Resolve an archetype name (`prop_parasol_01_c`), a file name with any model extension
/// (`prop_portaloo_01a.ydr` finds the `.yft`), an archive path or a disk path.
fn find(g: &Loaded, spec: &str) -> Result<Found> {
    let p = std::path::Path::new(spec);
    if p.is_file() {
        return Ok(Found {
            input: cw_cli::ctx::load_disk_input(p)?,
            path: spec.to_string(),
            archetype: None,
        });
    }
    let direct = if spec.contains(['\\', '/']) || spec.contains('.') {
        g.resolve(spec).ok()
    } else {
        None
    };
    if let Some(e) = direct {
        return Ok(Found {
            input: input_from_entry(&e)?,
            path: e.path().to_string(),
            archetype: None,
        });
    }
    if spec.contains(['\\', '/']) {
        bail!("{spec}: no such path in the game archives (use find_files to search)");
    }
    // archetype name (an extension is ignored: the archetype knows its model file)
    let stem = spec
        .rsplit_once('.')
        .filter(|(_, e)| matches!(e.to_lowercase().as_str(), "ydr" | "yft" | "ydd"))
        .map_or(spec, |(s, _)| s);
    let h = crate::server::name_hash(stem);
    let cache = &g.cache;
    let Some(arch) = cache.archetype(h) else {
        // no archetype (vehicles, peds and weapons are not in ytyps): a model file of that name
        for ext in ["yft", "ydr", "ydd"] {
            if let Ok(e) = g.resolve(&format!("{stem}.{ext}")) {
                return Ok(Found {
                    input: input_from_entry(&e)?,
                    path: e.path().to_string(),
                    archetype: None,
                });
            }
        }
        bail!(
            "{spec}: no archetype or model file with that name (use search_archetypes or find_files)"
        );
    };
    let e = cache
        .ydr_entry(arch.asset_hash())
        .or_else(|| cache.yft_entry(arch.asset_hash()))
        .or_else(|| {
            (arch.drawable_dict() != 0)
                .then(|| cache.ydd_entry(arch.drawable_dict()))
                .flatten()
        })
        .ok_or_else(|| anyhow!("archetype {spec} has no model file in the archives"))?;
    Ok(Found {
        input: input_from_entry(&e)?,
        path: e.path().to_string(),
        archetype: Some(arch.asset_hash()),
    })
}

/// Archive (or disk) path of the model file a spec names (archetype names included).
pub fn model_path(g: &Loaded, spec: &str) -> Result<String> {
    Ok(find(g, spec)?.path)
}

/// `model_info` for a spec.
pub fn model_info(g: &Loaded, spec: &str, o: &Opts) -> Result<Value> {
    let f = find(g, spec)?;
    let Payload::Resource(raw) = &f.input.payload else {
        bail!("{} is not a resource file", f.input.name);
    };
    let err = |x: cw_core::Error| anyhow!("{}: {x}", f.input.name);
    let mut out = json!({ "path": f.path, "type": f.input.ext });
    if let Some(a) = f.archetype {
        out["archetype"] = json!(name_of(a));
    }
    let full = |name: &str| o.lod == "all" || o.lod == name;
    match f.input.ext.as_str() {
        "ydr" => {
            let d = Drawable::from_resource(raw).map_err(err)?;
            out["drawable"] = drawable_json(
                &d.name,
                &d.base,
                d.base.shader_group.as_ref(),
                &[],
                o,
                &full,
            );
        }
        "ydd" => {
            let dd = DrawableDictionary::from_resource(raw).map_err(err)?;
            let names: Vec<String> = dd.hashes.iter().map(|h| name_of(*h)).collect();
            let pick = match &o.drawable {
                Some(s) => match s.parse::<usize>() {
                    Ok(i) if i < names.len() => i,
                    _ => {
                        let h = crate::server::name_hash(s);
                        dd.hashes
                            .iter()
                            .position(|x| *x == h)
                            .ok_or_else(|| anyhow!("no drawable {s} in {}", f.input.name))?
                    }
                },
                None => f
                    .archetype
                    .and_then(|a| dd.hashes.iter().position(|x| *x == a))
                    .unwrap_or(0),
            };
            out["drawables"] = json!(names);
            let d = dd
                .drawables
                .get(pick)
                .ok_or_else(|| anyhow!("{} has no drawables", f.input.name))?;
            out["drawable_index"] = json!(pick);
            out["drawable"] = drawable_json(
                &names[pick],
                &d.base,
                d.base.shader_group.as_ref(),
                &[],
                o,
                &full,
            );
        }
        "yft" => {
            let fr = FragType::from_resource(raw).map_err(err)?;
            let pose: Vec<Mat4> = fr
                .bone_transforms
                .as_ref()
                .map(|b| b.items.iter().map(pose_matrix).collect())
                .unwrap_or_default();
            let group = fr.shader_group();
            let mut list = Vec::new();
            let mut children = 0;
            for (src, d) in fr.all_drawables() {
                let label = match src {
                    FragDrawableSource::Main => "main".to_string(),
                    FragDrawableSource::Cloth => "cloth".to_string(),
                    FragDrawableSource::Array(i) => format!("array {i}"),
                    _ => {
                        children += 1;
                        continue;
                    }
                };
                let mut v = drawable_json(
                    &label,
                    &d.base,
                    group.or(d.base.shader_group.as_ref()),
                    &pose,
                    o,
                    &full,
                );
                v["source"] = json!(label);
                list.push(v);
            }
            out["name"] = json!(fr.name);
            out["drawables"] = json!(list);
            out["fragment"] = json!({
                "default_pose_bones": pose.len(),
                "physics_child_drawables": children,
                "glass_windows": fr.glass_windows.len(),
                "note": "the main and cloth drawables are drawn together; bones list their rest position, rigid models the offset they are drawn at (placed_offset / placed_bounds)",
            });
        }
        other => bail!(
            "{}: model_info reads ydr, ydd and yft files, not .{other}",
            f.input.name
        ),
    }
    Ok(out)
}

/// Rounded to 3 decimals in f64, so the JSON shows `0.655`, not `0.6549999713897705`.
fn r3(v: f32) -> f64 {
    (v as f64 * 1000.0).round() / 1000.0
}

fn v3(v: Vec3) -> [f64; 3] {
    [r3(v.x), r3(v.y), r3(v.z)]
}

fn v4(v: Vec4) -> [f64; 4] {
    [r3(v.x), r3(v.y), r3(v.z), r3(v.w)]
}

/// Row-major 3x4 `Matrix3_s` of a fragment's default pose to a column-major matrix.
fn pose_matrix(r: &[Vec4; 3]) -> Mat4 {
    Mat4::from_cols(
        Vec4::new(r[0].x, r[1].x, r[2].x, 0.0),
        Vec4::new(r[0].y, r[1].y, r[2].y, 0.0),
        Vec4::new(r[0].z, r[1].z, r[2].z, 0.0),
        Vec4::new(r[0].w, r[1].w, r[2].w, 1.0),
    )
}

/// Placement of a rigid model bound to bone `bi` (CodeWalker `Renderable.Init`): the
/// fragment's default pose when there is one, else the skeleton's transformations multiplied
/// by their parents'.
fn bone_placement(sk: &Skeleton, pose: &[Mat4], bi: usize) -> Mat4 {
    let t = &sk.transformations;
    if !pose.is_empty() {
        let len = if t.is_empty() { pose.len() } else { t.len() };
        return if bi >= len {
            Mat4::IDENTITY
        } else if bi < pose.len() {
            pose[bi]
        } else {
            t[bi]
        };
    }
    let unit_w = |mut m: Mat4| {
        m.x_axis.w = 0.0;
        m.y_axis.w = 0.0;
        m.z_axis.w = 0.0;
        m.w_axis.w = 1.0;
        m
    };
    let Some(m) = t.get(bi) else {
        return Mat4::IDENTITY;
    };
    let mut out = unit_w(*m);
    let mut p = sk.parent_of(bi);
    let mut guard = 0;
    while let Some(pi) = p
        && guard < 1024
    {
        out = t.get(pi).copied().map(unit_w).unwrap_or(Mat4::IDENTITY) * out;
        p = sk.parent_of(pi);
        guard += 1;
    }
    out
}

/// Value range of one vertex colour channel: the values themselves when there are few (tint
/// palette columns, flags), else min / max.
fn channel(vals: &BTreeSet<u8>) -> Value {
    if vals.len() <= 8 {
        json!(vals.iter().collect::<Vec<_>>())
    } else {
        json!({
            "min": vals.first(),
            "max": vals.last(),
            "distinct": vals.len(),
        })
    }
}

fn colour_stats(c: &[[u8; 4]]) -> Value {
    if c.is_empty() {
        return Value::Null;
    }
    let mut ch: [BTreeSet<u8>; 4] = Default::default();
    for p in c {
        for k in 0..4 {
            ch[k].insert(p[k]);
        }
    }
    json!({ "r": channel(&ch[0]), "g": channel(&ch[1]), "b": channel(&ch[2]), "a": channel(&ch[3]) })
}

fn shaders_json(group: &ShaderGroup, params: bool) -> Value {
    let names = JenkIndex::global();
    let list: Vec<Value> = group
        .shaders
        .iter()
        .enumerate()
        .map(|(i, sh)| {
            let mut tex = serde_json::Map::new();
            let mut vals = serde_json::Map::new();
            for (h, p) in sh.parameters_list.iter() {
                let n = names.name_or_hex(h.0);
                match &p.data {
                    ShaderParamValue::Texture(t) => {
                        tex.insert(n, json!(t.name));
                    }
                    ShaderParamValue::Vector(v) if params => {
                        vals.insert(n, json!(v4(*v)));
                    }
                    ShaderParamValue::Array(a) if params => {
                        vals.insert(n, json!(a.iter().map(|v| v4(*v)).collect::<Vec<_>>()));
                    }
                    _ => {}
                }
            }
            let mut v = json!({
                "index": i,
                "name": sh.name_string(),
                "file": sh.file_name_string(),
                "render_bucket": sh.render_bucket,
                "textures": tex,
            });
            if params {
                v["params"] = Value::Object(vals);
            }
            v
        })
        .collect();
    json!(list)
}

fn drawable_json(
    name: &str,
    base: &DrawableBase,
    group: Option<&ShaderGroup>,
    pose: &[Mat4],
    o: &Opts,
    full: &dyn Fn(&str) -> bool,
) -> Value {
    let sk = base.skeleton.as_ref();
    let has_transforms = sk.is_some_and(|s| !pose.is_empty() || !s.transformations.is_empty());
    let place = |bi: usize| -> Mat4 {
        match sk {
            Some(s) if has_transforms => bone_placement(s, pose, bi),
            _ => Mat4::IDENTITY,
        }
    };
    let mut v = json!({
        "name": name,
        "bbox": [v3(base.bounding_box_min), v3(base.bounding_box_max)],
        "sphere": {"centre": v3(base.bounding_center), "radius": r3(base.bounding_sphere_radius)},
        "lod_dists": {
            "high": r3(base.lod_dist_high), "med": r3(base.lod_dist_med),
            "low": r3(base.lod_dist_low), "vlow": r3(base.lod_dist_vlow),
        },
    });
    if let Some(g) = group {
        v["shaders"] = shaders_json(g, o.params);
    }
    if let Some(td) = base
        .shader_group
        .as_ref()
        .and_then(|g| g.texture_dictionary.as_ref())
    {
        v["embedded_textures"] = json!(
            td.textures
                .iter()
                .map(|t| json!({
                    "name": t.base.name,
                    "size": [t.base.width, t.base.height],
                    "format": format!("{:?}", t.base.format),
                    "mips": t.base.levels,
                }))
                .collect::<Vec<_>>()
        );
    }
    if let Some(s) = sk {
        let mut sj = json!({ "bones": s.bones.len() });
        if o.bones {
            // rest pose in model space: each bone's local transform under its parents'
            let mut abs: Vec<Mat4> = Vec::with_capacity(s.bones.len());
            for (i, b) in s.bones.iter().enumerate() {
                let parent = usize::try_from(b.parent_index)
                    .ok()
                    .filter(|p| *p < i)
                    .map_or(Mat4::IDENTITY, |p| abs[p]);
                abs.push(parent * b.local_transform());
            }
            sj["list"] = json!(
                s.bones
                    .iter()
                    .enumerate()
                    .map(|(i, b)| {
                        let mut bj = json!({
                            "index": i,
                            "name": b.name,
                            "tag": b.tag,
                            "parent": b.parent_index,
                            "translation": v3(b.translation),
                        });
                        let q = b.rotation;
                        if q != glam::Quat::IDENTITY {
                            bj["rotation"] = json!(v4(Vec4::new(q.x, q.y, q.z, q.w)));
                        }
                        bj["position"] = json!(v3(abs[i].w_axis.truncate()));
                        bj
                    })
                    .collect::<Vec<_>>()
            );
        }
        v["skeleton"] = sj;
    }
    let shader_name = |id: u16| -> Option<String> {
        group
            .and_then(|g| g.shaders.get(id as usize))
            .map(|s| s.name_string())
    };
    let mut lods = serde_json::Map::new();
    for (lod, lname) in LODS {
        let models = base.models_for_lod(lod);
        if models.is_empty() {
            continue;
        }
        if !full(lname) {
            let geoms: usize = models.iter().map(|m| m.geometries.len()).sum();
            let verts: usize = models
                .iter()
                .flat_map(|m| m.geometries.iter())
                .map(|g| g.vertices_count as usize)
                .sum();
            lods.insert(
                lname.into(),
                json!({ "models": models.len(), "geometries": geoms, "vertices": verts }),
            );
            continue;
        }
        let list: Vec<Value> = models
            .iter()
            .enumerate()
            .map(|(mi, m)| {
                let bi = m.bone_index() as usize;
                let skin = m.has_skin() > 0;
                let t = if skin { Mat4::IDENTITY } else { place(bi) };
                let mut mj = json!({
                    "model": mi,
                    "bone_index": bi,
                    "skinned": skin,
                    "render_mask": m.render_mask(),
                });
                if let Some(b) = sk.and_then(|s| s.bones.get(bi)) {
                    mj["bone_name"] = json!(b.name);
                }
                if t != Mat4::IDENTITY {
                    mj["placed_offset"] = json!(v3(t.w_axis.truncate()));
                }
                let geoms: Vec<Value> = m
                    .geometries
                    .iter()
                    .map(|g| {
                        let mut gj = json!({
                            "shader_index": g.shader_id,
                            "shader": shader_name(g.shader_id),
                            "vertices": g.vertices_count,
                            "triangles": g.triangles_count,
                        });
                        if let Some(d) = g.vertex_declaration() {
                            gj["layout"] = json!(
                                SEMANTICS
                                    .iter()
                                    .enumerate()
                                    .filter(|(k, _)| (d.flags >> k) & 1 == 1)
                                    .map(|(_, n)| *n)
                                    .collect::<Vec<_>>()
                            );
                        }
                        if !g.bone_ids.is_empty() {
                            // the common 0, 1, 2, ... table is shown as a range
                            let seq = g.bone_ids.iter().enumerate().all(|(i, b)| *b as usize == i);
                            gj["bone_ids"] = if seq {
                                json!(format!("0..={}", g.bone_ids.len() - 1))
                            } else {
                                json!(g.bone_ids)
                            };
                        }
                        match g.decode_mesh() {
                            Ok(md) if !md.positions.is_empty() => {
                                let (mut lo, mut hi) =
                                    (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                                for p in &md.positions {
                                    lo = lo.min(*p);
                                    hi = hi.max(*p);
                                }
                                gj["bounds"] = json!([v3(lo), v3(hi)]);
                                if t != Mat4::IDENTITY {
                                    let (a, b) = (t.transform_point3(lo), t.transform_point3(hi));
                                    gj["placed_bounds"] = json!([v3(a.min(b)), v3(a.max(b))]);
                                }
                                let c0 = colour_stats(&md.colours0);
                                if !c0.is_null() {
                                    gj["colour0"] = c0;
                                }
                                let c1 = colour_stats(&md.colours1);
                                if !c1.is_null() {
                                    gj["colour1"] = c1;
                                }
                                if !md.blend_indices.is_empty() {
                                    let mut used = BTreeSet::new();
                                    for (w, ix) in md.blend_weights.iter().zip(&md.blend_indices) {
                                        for k in 0..4 {
                                            if w[k] > 0.0 {
                                                used.insert(ix[k]);
                                            }
                                        }
                                    }
                                    gj["blend_indices_used"] = json!(used);
                                }
                            }
                            Ok(_) => {}
                            Err(e) => gj["decode_error"] = json!(e.to_string()),
                        }
                        gj
                    })
                    .collect();
                mj["geometries"] = json!(geoms);
                mj
            })
            .collect();
        lods.insert(lname.into(), json!(list));
    }
    v["lods"] = Value::Object(lods);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn few_channel_values_are_listed_many_are_ranged() {
        let few: BTreeSet<u8> = [0, 1].into();
        assert_eq!(channel(&few), json!([0, 1]));
        let many: BTreeSet<u8> = (0..20).collect();
        assert_eq!(channel(&many), json!({"min": 0, "max": 19, "distinct": 20}));
    }

    #[test]
    fn pose_rows_become_translation() {
        let m = pose_matrix(&[
            Vec4::new(1.0, 0.0, 0.0, 0.5),
            Vec4::new(0.0, 1.0, 0.0, 0.0),
            Vec4::new(0.0, 0.0, 1.0, 2.392),
        ]);
        assert_eq!(m.w_axis.truncate(), Vec3::new(0.5, 0.0, 2.392));
    }
}
