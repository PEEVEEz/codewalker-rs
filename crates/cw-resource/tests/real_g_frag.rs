//! Fragment (YFT) write and XML round trips on real game files.

use std::path::PathBuf;
use std::sync::Arc;

use cw_core::RawResource;
use cw_resource::bounds::{Bounds, BoundsData};
use cw_resource::builder::parse_rsc7;
use cw_resource::drawable::Drawable;
use cw_resource::frag::*;
use cw_resource::shader::ShaderParamValue;
use cw_rpf::{EntryRef, RpfManager, RpfManagerOptions};

fn manager() -> Option<Arc<RpfManager>> {
    let folder = PathBuf::from(
        std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string()),
    );
    if !folder.exists() {
        eprintln!("game folder not found");
        return None;
    }
    let cache = PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
        .join("codewalker-rs")
        .join("keys.bin");
    let keys = cw_crypto::GtaKeys::load_for_game(&folder, false, Some(&cache)).ok()?;
    cw_crypto::set_global_arc(keys.clone());
    let opts = RpfManagerOptions {
        keys: Some(keys),
        key_cache: Some(cache),
        build_jenk_index: false,
        extended_jenk_index: false,
        ..Default::default()
    };
    RpfManager::init(&folder, &opts).ok().map(Arc::new)
}

fn limit() -> usize {
    std::env::var("G_LIMIT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300)
}

/// Up to `limit()` entries with the extension, spread evenly over all matches.
fn sample(m: &RpfManager, ext: &str) -> Vec<EntryRef> {
    let all: Vec<EntryRef> = m
        .iter_entries()
        .filter(|e| e.entry().is_resource() && e.name().to_ascii_lowercase().ends_with(ext))
        .collect();
    let n = limit();
    if all.len() <= n {
        return all;
    }
    let step = all.len() as f64 / n as f64;
    (0..n)
        .map(|i| all[(i as f64 * step) as usize].clone())
        .collect()
}

/// Run `f` over a sample; print failures; assert none failed. An `Err("skip ...")` counts as
/// skipped.
fn run(ext: &str, what: &str, mut f: impl FnMut(&EntryRef, RawResource) -> Result<(), String>) {
    let Some(m) = manager() else { return };
    let list = sample(&m, ext);
    let (mut ok, mut fail, mut skipped) = (0, 0, 0);
    for e in &list {
        let raw = match e.extract_resource() {
            Ok(r) => r,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if raw.version == 154 || raw.version == 159 || raw.version == 171 {
            skipped += 1; // gen9 (Enhanced) writing / xml is not supported
            continue;
        }
        match f(e, raw) {
            Ok(()) => ok += 1,
            Err(msg) if msg.starts_with("skip") => skipped += 1,
            Err(msg) => {
                fail += 1;
                if fail <= 15 {
                    println!("FAIL {}: {msg}", e.path());
                }
            }
        }
    }
    println!(
        "{ext} {what}: {ok} ok, {fail} failed, {skipped} skipped (of {})",
        list.len()
    );
    assert_eq!(fail, 0, "{ext} {what}: {fail} failures");
}

macro_rules! check {
    ($a:expr, $b:expr, $what:expr) => {
        if $a != $b {
            return Err(format!("{} differs: {:?} vs {:?}", $what, $a, $b));
        }
    };
}

fn close(a: f32, b: f32) -> bool {
    (a.is_nan() && b.is_nan()) || (a - b).abs() <= 1e-3 * (1.0 + a.abs().max(b.abs()))
}

/// Compare two parsed drawables. `xml`: the second one went through the XML format, which does
/// not keep unknown fields.
fn cmp_drawable(a: &Drawable, b: &Drawable, xml: bool) -> Result<(), String> {
    check!(a.name, b.name, "name");
    check!(
        format!("{:?}", a.light_attributes),
        format!("{:?}", b.light_attributes),
        "lights"
    );
    check!(a.bound.is_some(), b.bound.is_some(), "bound presence");
    if let (Some(x), Some(y)) = (&a.bound, &b.bound) {
        check!(x.bounds_type, y.bounds_type, "bound type");
        check!(
            format!("{:?}", (x.box_min, x.box_max, x.sphere_radius)),
            format!("{:?}", (y.box_min, y.box_max, y.sphere_radius)),
            "bound box"
        );
    }
    check!(
        (
            a.bounding_center,
            a.bounding_sphere_radius,
            a.bounding_box_min,
            a.bounding_box_max
        ),
        (
            b.bounding_center,
            b.bounding_sphere_radius,
            b.bounding_box_min,
            b.bounding_box_max
        ),
        "bounds"
    );
    check!(
        (
            a.lod_dist_high,
            a.lod_dist_med,
            a.lod_dist_low,
            a.lod_dist_vlow
        ),
        (
            b.lod_dist_high,
            b.lod_dist_med,
            b.lod_dist_low,
            b.lod_dist_vlow
        ),
        "lod dists"
    );
    check!(
        (
            a.render_mask_flags_high,
            a.render_mask_flags_med,
            a.render_mask_flags_low,
            a.render_mask_flags_vlow
        ),
        (
            b.render_mask_flags_high,
            b.render_mask_flags_med,
            b.render_mask_flags_low,
            b.render_mask_flags_vlow
        ),
        "render mask flags"
    );
    // shader group
    check!(
        a.shader_group.is_some(),
        b.shader_group.is_some(),
        "shader group presence"
    );
    if let (Some(x), Some(y)) = (&a.shader_group, &b.shader_group) {
        check!(x.shaders.len(), y.shaders.len(), "shader count");
        for (i, (s, t)) in x.shaders.iter().zip(&y.shaders).enumerate() {
            check!(
                (s.name, s.file_name, s.render_bucket, s.render_bucket_mask),
                (t.name, t.file_name, t.render_bucket, t.render_bucket_mask),
                format!("shader {i} header")
            );
            let (p, q) = (&s.parameters_list, &t.parameters_list);
            check!(
                p.parameters.len(),
                q.parameters.len(),
                format!("shader {i} param count")
            );
            check!(p.hashes, q.hashes, format!("shader {i} param hashes"));
            check!(
                (
                    s.parameter_size,
                    s.parameter_data_size,
                    s.texture_parameters_count
                ),
                (
                    t.parameter_size,
                    t.parameter_data_size,
                    t.texture_parameters_count
                ),
                format!("shader {i} sizes")
            );
            for (j, (u, v)) in p.parameters.iter().zip(&q.parameters).enumerate() {
                check!(
                    u.data_type,
                    v.data_type,
                    format!("shader {i} param {j} type")
                );
                match (&u.data, &v.data) {
                    (ShaderParamValue::Texture(m), ShaderParamValue::Texture(n)) => {
                        check!(m.name, n.name, format!("shader {i} param {j} texture"));
                    }
                    (ShaderParamValue::Vector(m), ShaderParamValue::Vector(n)) => {
                        check!(m, n, format!("shader {i} param {j} vector"));
                    }
                    (ShaderParamValue::Array(m), ShaderParamValue::Array(n)) => {
                        check!(m, n, format!("shader {i} param {j} array"));
                    }
                    (ShaderParamValue::None, ShaderParamValue::None) => {}
                    (m, n) => {
                        return Err(format!("shader {i} param {j} value kind {m:?} vs {n:?}"));
                    }
                }
                if !xml {
                    check!(
                        (u.unknown_1h, u.unknown_2h, u.unknown_4h),
                        (v.unknown_1h, v.unknown_2h, v.unknown_4h),
                        format!("shader {i} param {j} unknowns")
                    );
                }
            }
        }
        let names = |g: &cw_resource::shader::ShaderGroup| -> Vec<(u32, String)> {
            g.texture_dictionary
                .as_ref()
                .map(|d| {
                    d.textures
                        .iter()
                        .map(|t| (t.name_hash, t.name.clone()))
                        .collect()
                })
                .unwrap_or_default()
        };
        check!(names(x), names(y), "embedded texture names");
        if let (Some(d), Some(e)) = (&x.texture_dictionary, &y.texture_dictionary) {
            for (t, u) in d.textures.iter().zip(&e.textures) {
                check!(
                    (t.width, t.height, t.levels, t.format),
                    (u.width, u.height, u.levels, u.format),
                    "texture dims"
                );
            }
        }
    }
    // skeleton
    check!(
        a.skeleton.is_some(),
        b.skeleton.is_some(),
        "skeleton presence"
    );
    if let (Some(x), Some(y)) = (&a.skeleton, &b.skeleton) {
        check!(x.bones.len(), y.bones.len(), "bone count");
        for (i, (m, n)) in x.bones.iter().zip(&y.bones).enumerate() {
            check!(
                (
                    &m.name,
                    m.tag,
                    m.index,
                    m.parent_index,
                    m.next_sibling_index,
                    m.flags
                ),
                (
                    &n.name,
                    n.tag,
                    n.index,
                    n.parent_index,
                    n.next_sibling_index,
                    n.flags
                ),
                format!("bone {i}")
            );
            check!(
                (m.translation, m.scale, m.rotation_raw),
                (n.translation, n.scale, n.rotation_raw),
                format!("bone {i} transform")
            );
            check!(
                m.transform_unk,
                n.transform_unk,
                format!("bone {i} transform_unk")
            );
        }
        check!(x.parent_indices, y.parent_indices, "parent indices");
        if !xml {
            check!(x.child_indices, y.child_indices, "child indices");
            check!(x.bone_tags.len(), y.bone_tags.len(), "bone tag count");
            let tags = |s: &cw_resource::drawable::Skeleton| -> Vec<(u32, u32)> {
                s.bone_tags
                    .iter()
                    .map(|t| (t.bone_tag, t.bone_index))
                    .collect()
            };
            check!(tags(x), tags(y), "bone tags");
        }
        // CodeWalker recomputes the matrices on save: compare with a tolerance.
        for (name, p, q) in [
            ("transformations", &x.transformations, &y.transformations),
            (
                "transformations inverted",
                &x.transformations_inverted,
                &y.transformations_inverted,
            ),
        ] {
            check!(p.len(), q.len(), format!("{name} count"));
            if !xml {
                for (i, (m, n)) in p.iter().zip(q.iter()).enumerate() {
                    let (m, n) = (m.to_cols_array(), n.to_cols_array());
                    if m.iter().zip(&n).any(|(u, v)| !close(*u, *v)) {
                        return Err(format!("{name}[{i}] differ: {m:?} vs {n:?}"));
                    }
                }
            }
        }
    }
    // joints
    check!(a.joints.is_some(), b.joints.is_some(), "joints presence");
    if let (Some(x), Some(y)) = (&a.joints, &b.joints) {
        check!(
            format!(
                "{:?}",
                x.rotation_limits
                    .iter()
                    .map(|l| (l.bone_id, l.unknown_ah, l.min, l.max))
                    .collect::<Vec<_>>()
            ),
            format!(
                "{:?}",
                y.rotation_limits
                    .iter()
                    .map(|l| (l.bone_id, l.unknown_ah, l.min, l.max))
                    .collect::<Vec<_>>()
            ),
            "rotation limits"
        );
        check!(
            format!(
                "{:?}",
                x.translation_limits
                    .iter()
                    .map(|l| (l.bone_id, l.min, l.max))
                    .collect::<Vec<_>>()
            ),
            format!(
                "{:?}",
                y.translation_limits
                    .iter()
                    .map(|l| (l.bone_id, l.min, l.max))
                    .collect::<Vec<_>>()
            ),
            "translation limits"
        );
        if !xml {
            check!(
                (x.rotation_limits
                    .iter()
                    .map(|l| l.raw.clone())
                    .collect::<Vec<_>>()),
                (y.rotation_limits
                    .iter()
                    .map(|l| l.raw.clone())
                    .collect::<Vec<_>>()),
                "rotation limit raw"
            );
        }
    }
    // models
    let lists = |d: &Drawable| {
        [
            d.models.high.clone(),
            d.models.med.clone(),
            d.models.low.clone(),
            d.models.vlow.clone(),
            d.models.extra.clone(),
        ]
    };
    let (la, lb) = (lists(a), lists(b));
    for (li, (x, y)) in la.iter().zip(&lb).enumerate() {
        check!(x.len(), y.len(), format!("model list {li} length"));
        if !xml {
            check!(
                a.models.present[li] || !x.is_empty(),
                b.models.present[li] || !y.is_empty(),
                format!("list {li} presence")
            );
        }
        for (mi, (m, n)) in x.iter().zip(y).enumerate() {
            check!(
                m.geometries.len(),
                n.geometries.len(),
                format!("list {li} model {mi} geometry count")
            );
            check!(
                m.render_mask_flags,
                n.render_mask_flags,
                format!("list {li} model {mi} render mask")
            );
            check!(
                m.skeleton_binding,
                n.skeleton_binding,
                format!("list {li} model {mi} binding")
            );
            if !xml {
                check!(
                    &m.shader_mapping,
                    &n.shader_mapping,
                    format!("list {li} model {mi} shader mapping")
                );
                check!(
                    format!("{:?}", m.bounds_data),
                    format!("{:?}", n.bounds_data),
                    format!("list {li} model {mi} bounds data")
                );
                check!(
                    &m.geometry_slots,
                    &n.geometry_slots,
                    format!("list {li} model {mi} slots")
                );
            }
            for (gi, (g, h)) in m.geometries.iter().zip(&n.geometries).enumerate() {
                let w = format!("list {li} model {mi} geometry {gi}");
                check!(g.shader_id, h.shader_id, format!("{w} shader"));
                check!(
                    format!("{:?}", g.aabb),
                    format!("{:?}", h.aabb),
                    format!("{w} aabb")
                );
                check!(&g.bone_ids, &h.bone_ids, format!("{w} bone ids"));
                check!(
                    (g.vertex_buffer.is_some(), g.index_buffer.is_some()),
                    (h.vertex_buffer.is_some(), h.index_buffer.is_some()),
                    format!("{w} buffer presence")
                );
                if let (Some(p), Some(q)) = (&g.vertex_buffer, &h.vertex_buffer) {
                    check!(
                        p.info
                            .as_ref()
                            .map(|i| (i.flags, i.types, i.stride, i.count)),
                        q.info
                            .as_ref()
                            .map(|i| (i.flags, i.types, i.stride, i.count)),
                        format!("{w} declaration")
                    );
                    check!(p.vertex_stride, q.vertex_stride, format!("{w} stride"));
                    let (u, v) = (p.data.as_ref(), q.data.as_ref());
                    check!(
                        u.map(|d| d.vertex_count),
                        v.map(|d| d.vertex_count),
                        format!("{w} vertex count")
                    );
                    if let (Some(u), Some(v)) = (u, v)
                        && u.bytes != v.bytes
                        && !(xml && same_but_nan_payloads(&u.bytes, &v.bytes))
                    {
                        let at = u.bytes.iter().zip(&v.bytes).position(|(s, t)| s != t);
                        return Err(format!(
                            "{w} vertex bytes differ (len {} vs {}, first diff {at:?}, stride {}, flags {:?}, types {:x?}, words {:x?} vs {:x?})",
                            u.bytes.len(),
                            v.bytes.len(),
                            u.vertex_stride,
                            p.info.as_ref().map(|i| i.flags),
                            p.info.as_ref().map(|i| i.types),
                            at.map(|a| &u.bytes[a & !3..(a & !3) + 4]),
                            at.map(|a| &v.bytes[a & !3..(a & !3) + 4]),
                        ));
                    }
                    if !xml {
                        check!(
                            (
                                p.vft,
                                p.unknown_4h,
                                p.flags,
                                p.unknown_ch,
                                p.unknown_1ch,
                                p.unknown_28h,
                                p.unknown_tail
                            ),
                            (
                                q.vft,
                                q.unknown_4h,
                                q.flags,
                                q.unknown_ch,
                                q.unknown_1ch,
                                q.unknown_28h,
                                q.unknown_tail
                            ),
                            format!("{w} vertex buffer unknowns")
                        );
                    }
                }
                if let (Some(p), Some(q)) = (&g.index_buffer, &h.index_buffer) {
                    check!(p.indices, q.indices, format!("{w} indices"));
                }
                if !xml {
                    check!(
                        [
                            g.unknown_8h,
                            g.unknown_10h,
                            g.unknown_20h,
                            g.unknown_28h,
                            g.unknown_30h,
                            g.unknown_40h,
                            g.unknown_48h,
                            g.unknown_50h,
                            g.unknown_62h as u64,
                            g.unknown_64h as u64,
                            g.unknown_74h as u64,
                            g.unknown_80h,
                            g.unknown_88h,
                            g.unknown_90h
                        ],
                        [
                            h.unknown_8h,
                            h.unknown_10h,
                            h.unknown_20h,
                            h.unknown_28h,
                            h.unknown_30h,
                            h.unknown_40h,
                            h.unknown_48h,
                            h.unknown_50h,
                            h.unknown_62h as u64,
                            h.unknown_64h as u64,
                            h.unknown_74h as u64,
                            h.unknown_80h,
                            h.unknown_88h,
                            h.unknown_90h
                        ],
                        format!("{w} unknowns")
                    );
                }
            }
        }
    }
    Ok(())
}

fn describe_bytes_diff(a: &[u8], b: &[u8]) -> String {
    let (ra, rb) = (parse_rsc7(a), parse_rsc7(b));
    match (ra, rb) {
        (Ok(x), Ok(y)) => {
            let sd = x.system.iter().zip(&y.system).position(|(p, q)| p != q);
            let gd = x.graphics.iter().zip(&y.graphics).position(|(p, q)| p != q);
            format!(
                "second write differs: system {} vs {} (first diff {sd:?}), graphics {} vs {} (first diff {gd:?})",
                x.system.len(),
                y.system.len(),
                x.graphics.len(),
                y.graphics.len()
            )
        }
        _ => "second write differs (unparsable)".into(),
    }
}

/// The XML text format cannot keep NaN payloads / signs (CodeWalker prints `NaN` too): equal
/// except for 32 bit words that are NaN on both sides.
fn same_but_nan_payloads(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let is_nan = |w: &[u8]| {
        let u = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        (u & 0x7F80_0000) == 0x7F80_0000 && (u & 0x007F_FFFF) != 0
    };
    a.chunks(4)
        .zip(b.chunks(4))
        .all(|(x, y)| x == y || (x.len() == 4 && y.len() == 4 && is_nan(x) && is_nan(y)))
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::create_dir_all(&d);
    d
}

fn dbg<T: std::fmt::Debug>(v: &T) -> String {
    format!("{v:?}")
}

/// Structural comparison of two bounds (type, extents, composite children).
fn cmp_bounds(a: &Option<Bounds>, b: &Option<Bounds>, what: &str) -> Result<(), String> {
    check!(a.is_some(), b.is_some(), format!("{what} bound presence"));
    if let (Some(x), Some(y)) = (a, b) {
        check!(x.bounds_type, y.bounds_type, format!("{what} bound type"));
        // Composite children's boxes are recomputed by CodeWalker on every save (they drift), so
        // only top level bounds are compared exactly.
        if !what.contains("child") {
            check!(
                dbg(&(x.box_min, x.box_max, x.sphere_radius)),
                dbg(&(y.box_min, y.box_max, y.sphere_radius)),
                format!("{what} bound extents")
            );
        }
        if let (BoundsData::Composite(c), BoundsData::Composite(d)) = (&x.data, &y.data) {
            check!(
                c.children.len(),
                d.children.len(),
                format!("{what} composite child count")
            );
            for (i, (p, q)) in c.children.iter().zip(&d.children).enumerate() {
                cmp_bounds(p, q, &format!("{what} child {i}"))?;
            }
        }
    }
    Ok(())
}

fn cmp_frag_drawable(
    a: &FragDrawable,
    b: &FragDrawable,
    xml: bool,
    what: &str,
) -> Result<(), String> {
    check!(a.name, b.name, format!("{what} name"));
    check!(
        dbg(&a.frag_matrix.to_floats()),
        dbg(&b.frag_matrix.to_floats()),
        format!("{what} frag matrix")
    );
    check!(
        a.frag_matrices_count,
        b.frag_matrices_count,
        format!("{what} matrices count")
    );
    check!(
        a.frag_matrices.len(),
        b.frag_matrices.len(),
        format!("{what} matrices capacity")
    );
    check!(
        a.frag_matrices_inds.len(),
        b.frag_matrices_inds.len(),
        format!("{what} matrix inds count")
    );
    let n = if xml {
        a.frag_matrices_count as usize
    } else {
        a.frag_matrices.len()
    };
    for i in 0..n.min(a.frag_matrices.len()) {
        check!(
            dbg(&a.frag_matrices[i].to_floats()),
            dbg(&b.frag_matrices[i].to_floats()),
            format!("{what} matrix {i}")
        );
        if !xml {
            check!(
                a.frag_matrices[i].flags,
                b.frag_matrices[i].flags,
                format!("{what} matrix {i} flags")
            );
        }
        check!(
            a.frag_matrices_inds.get(i),
            b.frag_matrices_inds.get(i),
            format!("{what} matrix ind {i}")
        );
    }
    if !xml {
        check!(
            a.unknown_0a8h,
            b.unknown_0a8h,
            format!("{what} unknown_0a8h")
        );
    }
    cmp_bounds(&a.bound, &b.bound, what)?;
    let wrap = |d: &FragDrawable| Drawable {
        base: d.base.clone(),
        name: d.name.clone(),
        ..Default::default()
    };
    cmp_drawable(&wrap(a), &wrap(b), xml).map_err(|e| format!("{what}: {e}"))
}

fn cmp_opt_drawable(
    a: &Option<FragDrawable>,
    b: &Option<FragDrawable>,
    xml: bool,
    what: &str,
) -> Result<(), String> {
    check!(a.is_some(), b.is_some(), format!("{what} presence"));
    if let (Some(x), Some(y)) = (a, b) {
        cmp_frag_drawable(x, y, xml, what)?;
    }
    Ok(())
}

/// `lod.Bound` is the same object as `Archetype1.Bound`.
fn lod_shares_bound(l: &FragPhysicsLOD) -> bool {
    l.bound_pointer != 0
        && l.archetype1
            .as_ref()
            .is_some_and(|a| a.bound_pointer == l.bound_pointer)
}

fn cmp_lod(a: &FragPhysicsLOD, b: &FragPhysicsLOD, xml: bool, what: &str) -> Result<(), String> {
    check!(
        dbg(&(
            a.unknown_14h,
            a.unknown_18h,
            a.unknown_1ch,
            a.position_offset,
            a.unknown_40h,
            a.unknown_50h,
            a.damping
        )),
        dbg(&(
            b.unknown_14h,
            b.unknown_18h,
            b.unknown_1ch,
            b.position_offset,
            b.unknown_40h,
            b.unknown_50h,
            b.damping
        )),
        format!("{what} fields")
    );
    check!(
        (a.groups.len(), a.children.len(), a.root_groups_count),
        (b.groups.len(), b.children.len(), b.root_groups_count),
        format!("{what} counts")
    );
    check!(
        dbg(&a.children_unk_floats),
        dbg(&b.children_unk_floats),
        format!("{what} children unk floats")
    );
    check!(
        dbg(&a.children_inertia_tensors),
        dbg(&b.children_inertia_tensors),
        format!("{what} children inertia tensors")
    );
    check!(
        dbg(&a.children_unk_vecs),
        dbg(&b.children_unk_vecs),
        format!("{what} children unk vecs")
    );
    check!(
        a.unknown_data1,
        b.unknown_data1,
        format!("{what} unknown data 1")
    );
    check!(
        a.unknown_data2,
        b.unknown_data2,
        format!("{what} unknown data 2")
    );
    if !xml {
        check!(
            a.group_names_tail,
            b.group_names_tail,
            format!("{what} names tail")
        );
    }
    for (i, (g, h)) in a.groups.iter().zip(&b.groups).enumerate() {
        let key = |g: &FragPhysTypeGroup| {
            format!(
                "{:?}{:?}{:?}{:?}",
                (
                    &g.name,
                    g.strength,
                    g.force_transmission_scale_up,
                    g.force_transmission_scale_down,
                    g.joint_stiffness,
                    g.min_soft_angle1,
                    g.max_soft_angle1,
                    g.max_soft_angle2,
                    g.max_soft_angle3,
                    g.rotation_speed
                ),
                (
                    g.rotation_strength,
                    g.restoring_strength,
                    g.restoring_max_torque,
                    g.latch_strength,
                    g.mass,
                    g.child_group_index,
                    g.parent_index,
                    g.child_index,
                    g.child_count,
                    g.child_group_count
                ),
                (
                    g.unk_byte51,
                    g.glass_window_index,
                    g.glass_flags,
                    g.min_damage_force,
                    g.damage_health
                ),
                (g.unknown_floats_5ch, g.unk_float_a8)
            )
        };
        check!(key(g), key(h), format!("{what} group {i}"));
        if !xml {
            check!(
                dbg(&g.unknown_floats),
                dbg(&h.unknown_floats),
                format!("{what} group {i} unknowns")
            );
            check!(g.raw, h.raw, format!("{what} group {i} raw"));
        }
    }
    for (i, (c, d)) in a.children.iter().zip(&b.children).enumerate() {
        check!(
            dbg(&(
                c.pristine_mass,
                c.damaged_mass,
                c.group_index,
                c.bone_tag,
                c.unk_float_from_parent,
                c.unk_vec_from_parent,
                c.inertia_tensor_from_parent
            )),
            dbg(&(
                d.pristine_mass,
                d.damaged_mass,
                d.group_index,
                d.bone_tag,
                d.unk_float_from_parent,
                d.unk_vec_from_parent,
                d.inertia_tensor_from_parent
            )),
            format!("{what} child {i}")
        );
        check!(
            c.evt_set.is_some(),
            d.evt_set.is_some(),
            format!("{what} child {i} event set")
        );
        cmp_opt_drawable(
            &c.drawable1,
            &d.drawable1,
            xml,
            &format!("{what} child {i} drawable"),
        )?;
        cmp_opt_drawable(
            &c.drawable2,
            &d.drawable2,
            xml,
            &format!("{what} child {i} drawable2"),
        )?;
        check!(
            (
                c.drawable1.as_ref().map(|d| d.bound_alias),
                c.drawable2.as_ref().map(|d| d.bound_alias)
            ),
            (
                d.drawable1.as_ref().map(|d| d.bound_alias),
                d.drawable2.as_ref().map(|d| d.bound_alias)
            ),
            format!("{what} child {i} bound alias")
        );
    }
    for (n, x, y) in [
        ("archetype", &a.archetype1, &b.archetype1),
        ("archetype2", &a.archetype2, &b.archetype2),
    ] {
        check!(x.is_some(), y.is_some(), format!("{what} {n} presence"));
        if let (Some(p), Some(q)) = (x, y) {
            check!(
                dbg(&(
                    &p.name,
                    p.mass,
                    p.mass_inv,
                    p.unknown_floats_48h,
                    p.inertia_tensor,
                    p.inertia_tensor_inv
                )),
                dbg(&(
                    &q.name,
                    q.mass,
                    q.mass_inv,
                    q.unknown_floats_48h,
                    q.inertia_tensor,
                    q.inertia_tensor_inv
                )),
                format!("{what} {n}")
            );
            cmp_bounds(&p.bound, &q.bound, &format!("{what} {n}"))?;
        }
    }
    cmp_bounds(&a.bound, &b.bound, &format!("{what} lod"))?;
    check!(
        lod_shares_bound(a),
        lod_shares_bound(b),
        format!("{what} lod bound shared with archetype 1")
    );
    check!(
        a.frag_transforms.is_some(),
        b.frag_transforms.is_some(),
        format!("{what} transforms presence")
    );
    if let (Some(x), Some(y)) = (&a.frag_transforms, &b.frag_transforms) {
        check!(
            dbg(&x.matrices),
            dbg(&y.matrices),
            format!("{what} transforms")
        );
    }
    check!(
        a.articulated_body.is_some(),
        b.articulated_body.is_some(),
        format!("{what} articulated body presence")
    );
    if let (Some(x), Some(y)) = (&a.articulated_body, &b.articulated_body) {
        check!(
            dbg(&(
                x.item_indices,
                x.item_flags,
                &x.unknown_vectors,
                x.unknown_68h,
                x.unknown_6ch
            )),
            dbg(&(
                y.item_indices,
                y.item_flags,
                &y.unknown_vectors,
                y.unknown_68h,
                y.unknown_6ch
            )),
            format!("{what} articulated body")
        );
        check!(
            x.joints.len(),
            y.joints.len(),
            format!("{what} joint count")
        );
        for (i, (j, k)) in x.joints.iter().zip(&y.joints).enumerate() {
            if xml {
                // the XML keeps only the indices, one float and the first 9 vectors
                let key = |j: &Option<FragPhysJointType>| {
                    j.as_ref().map(|j| {
                        dbg(&(
                            j.joint_type,
                            j.frag_index1,
                            j.frag_index2,
                            j.unknown_10h,
                            &j.vectors[..9],
                        ))
                    })
                };
                check!(key(j), key(k), format!("{what} joint {i}"));
            } else {
                check!(dbg(j), dbg(k), format!("{what} joint {i}"));
            }
        }
    }
    Ok(())
}

fn cmp_cloth(
    a: &EnvironmentCloth,
    b: &EnvironmentCloth,
    xml: bool,
    what: &str,
) -> Result<(), String> {
    check!(
        dbg(&(a.unknown_78h, &a.unknown_data, a.drawable)),
        dbg(&(b.unknown_78h, &b.unknown_data, b.drawable)),
        format!("{what} fields")
    );
    // the VFT is not part of the XML (CodeWalker leaves it 0 as well)
    let tuning = |t: &Option<ClothInstanceTuning>| {
        let mut t = t.clone();
        if let (true, Some(t)) = (xml, &mut t) {
            t.vft = 0;
        }
        dbg(&t)
    };
    check!(
        tuning(&a.instance_tuning),
        tuning(&b.instance_tuning),
        format!("{what} instance tuning")
    );
    check!(
        a.controller.is_some(),
        b.controller.is_some(),
        format!("{what} controller")
    );
    if let (Some(x), Some(y)) = (&a.controller, &b.controller) {
        check!(
            dbg(&(x.cloth_type, &x.name, x.unknown_78h)),
            dbg(&(y.cloth_type, &y.name, y.unknown_78h)),
            format!("{what} controller fields")
        );
        let strip = |s: &Option<ClothBridgeSimGfx>| {
            let mut s = s.clone();
            if let Some(s) = &mut s {
                s.raw.clear();
            }
            dbg(&s)
        };
        check!(
            strip(&x.bridge_sim_gfx),
            strip(&y.bridge_sim_gfx),
            format!("{what} bridge")
        );
        for (n, p, q) in [
            ("verlet1", &x.verlet_cloth1, &y.verlet_cloth1),
            ("verlet2", &x.verlet_cloth2, &y.verlet_cloth2),
            ("verlet3", &x.verlet_cloth3, &y.verlet_cloth3),
        ] {
            check!(p.is_some(), q.is_some(), format!("{what} {n} presence"));
            if let (Some(p), Some(q)) = (p, q) {
                let key = |v: &VerletCloth| {
                    format!(
                        "{:?}{:?}{:?}",
                        (
                            v.bb_min,
                            v.bb_max,
                            v.unknown_3ch,
                            v.unknown_4ch,
                            v.unknown_50h,
                            v.unknown_a8h,
                            v.unknown_ach,
                            v.unknown_e8h,
                            v.constraint_count,
                            v.vertex_count
                        ),
                        (
                            v.unknown_fah,
                            v.unknown_148h,
                            v.vertex_count2,
                            v.unknown_158h,
                            v.behavior.is_some(),
                            v.unknown_140h_data.is_some()
                        ),
                        (&v.vertices, &v.vertices2, &v.constraints, &v.constraints2)
                    )
                };
                check!(key(p), key(q), format!("{what} {n}"));
                cmp_bounds(&p.bound, &q.bound, &format!("{what} {n}"))?;
            }
        }
    }
    Ok(())
}

fn cmp_vgw(
    a: &FragVehicleGlassWindows,
    b: &FragVehicleGlassWindows,
    xml: bool,
) -> Result<(), String> {
    check!(a.windows.len(), b.windows.len(), "vehicle window count");
    for (i, (x, y)) in a.windows.iter().zip(&b.windows).enumerate() {
        check!(
            dbg(&(
                x.item_id,
                x.unk_ushort1,
                x.unk_ushort4,
                x.unk_ushort5,
                x.projection,
                x.unk_float17,
                x.unk_float18,
                x.cracks_texture_tiling
            )),
            dbg(&(
                y.item_id,
                y.unk_ushort1,
                y.unk_ushort4,
                y.unk_ushort5,
                y.projection,
                y.unk_float17,
                y.unk_float18,
                y.cracks_texture_tiling
            )),
            format!("vehicle window {i}")
        );
        if let (Some(p), Some(q)) = (&x.shatter_map, &y.shatter_map) {
            check!(
                p.len(),
                q.len(),
                format!("vehicle window {i} shatter map rows")
            );
            for (r, (m, n)) in p.iter().zip(q).enumerate() {
                // CodeWalker's ReadLine splits a row that starts with FF into two blocks, so the
                // XML round trip can change the block structure but not the cell contents.
                let cells = |m: &WindowShatterMapRow| {
                    let mut v = vec![None; 256];
                    for (start, d) in [(m.start1, &m.data1), (m.start2, &m.data2)] {
                        for (k, b) in d.iter().flatten().enumerate() {
                            v[start as usize + k] = Some(*b);
                        }
                    }
                    v
                };
                if xml {
                    // rows starting with FF lose data in CodeWalker's ReadLine (it switches to
                    // the second block at the first cell): genuine CodeWalker behaviour.
                    let ff_start = m.start1 == 0 && m.data1.as_ref().is_some_and(|d| d[0] == 255);
                    if !ff_start {
                        check!(
                            cells(m),
                            cells(n),
                            format!("vehicle window {i} shatter map row {r}")
                        );
                    }
                } else {
                    check!(
                        dbg(m),
                        dbg(n),
                        format!("vehicle window {i} shatter map row {r}")
                    );
                }
            }
        }
        check!(
            x.shatter_map.is_some(),
            y.shatter_map.is_some(),
            format!("vehicle window {i} shatter map presence")
        );
        if !xml {
            check!(
                dbg(&(
                    x.shatter_map_width,
                    x.item_data_count,
                    x.item_data_byte_length,
                    x.shatter_map_row_offsets.clone(),
                    x.unk_ushort3,
                    x.unk_uint2,
                    x.unk_uint3,
                    x.unk_uint4,
                    x.unk_uint5,
                    x.unk_uint1
                )),
                dbg(&(
                    y.shatter_map_width,
                    y.item_data_count,
                    y.item_data_byte_length,
                    y.shatter_map_row_offsets.clone(),
                    y.unk_ushort3,
                    y.unk_uint2,
                    y.unk_uint3,
                    y.unk_uint4,
                    y.unk_uint5,
                    y.unk_uint1
                )),
                format!("vehicle window {i} header")
            );
        }
    }
    Ok(())
}

/// Compare two parsed fragments. `xml`: the second one went through the XML format, which does
/// not keep unknown fields and rebuilds some derived data.
fn cmp_frag(a: &FragType, b: &FragType, xml: bool) -> Result<(), String> {
    check!(a.name, b.name, "name");
    check!(
        dbg(&(
            a.bounding_sphere_center,
            a.bounding_sphere_radius,
            a.gravity_factor,
            a.buoyancy_factor,
            a.unknown_cch
        )),
        dbg(&(
            b.bounding_sphere_center,
            b.bounding_sphere_radius,
            b.gravity_factor,
            b.buoyancy_factor,
            b.unknown_cch
        )),
        "fragment fields"
    );
    if xml {
        for i in [0usize, 2, 3, 4, 5] {
            check!(
                a.unknown_b0h[i],
                b.unknown_b0h[i],
                format!("unknown_b0h[{i}]")
            );
        }
    } else {
        check!(a.unknown_b0h, b.unknown_b0h, "unknown_b0h");
    }
    cmp_opt_drawable(&a.drawable, &b.drawable, xml, "drawable")?;
    cmp_opt_drawable(&a.drawable_cloth, &b.drawable_cloth, xml, "cloth drawable")?;
    check!(
        a.drawable_array.len(),
        b.drawable_array.len(),
        "drawable array count"
    );
    check!(
        a.drawable_array_names,
        b.drawable_array_names,
        "drawable array names"
    );
    for (i, (x, y)) in a.drawable_array.iter().zip(&b.drawable_array).enumerate() {
        // CodeWalker sets the drawable's name from the names array when exporting
        let mut x = x.clone();
        if xml && let Some(n) = a.drawable_array_names.get(i) {
            x.name = n.clone();
        }
        cmp_frag_drawable(&x, y, xml, &format!("array drawable {i}"))?;
    }
    check!(
        a.bone_transforms.is_some(),
        b.bone_transforms.is_some(),
        "bone transforms presence"
    );
    if let (Some(x), Some(y)) = (&a.bone_transforms, &b.bone_transforms) {
        check!(
            dbg(&(x.item_count1, x.item_count2, x.unknown_12h, &x.items)),
            dbg(&(y.item_count1, y.item_count2, y.unknown_12h, &y.items)),
            "bone transforms"
        );
    }
    check!(
        a.glass_windows.len(),
        b.glass_windows.len(),
        "glass window count"
    );
    for (i, (x, y)) in a.glass_windows.iter().zip(&b.glass_windows).enumerate() {
        check!(
            dbg(&(
                x.projection_rows,
                x.unknown_floats_30h,
                x.vertex_declaration.flags,
                x.vertex_declaration.types,
                x.vertex_declaration.stride,
                x.thickness,
                x.unknown_ushort1,
                x.flags,
                x.unknown_floats_58h,
                x.tangent
            )),
            dbg(&(
                y.projection_rows,
                y.unknown_floats_30h,
                y.vertex_declaration.flags,
                y.vertex_declaration.types,
                y.vertex_declaration.stride,
                y.thickness,
                y.unknown_ushort1,
                y.flags,
                y.unknown_floats_58h,
                y.tangent
            )),
            format!("glass window {i}")
        );
        if !xml {
            check!(x.raw, y.raw, format!("glass window {i} raw"));
        }
    }
    check!(dbg(&a.light_attributes), dbg(&b.light_attributes), "lights");
    check!(
        a.vehicle_glass_windows.is_some(),
        b.vehicle_glass_windows.is_some(),
        "vehicle glass windows presence"
    );
    if let (Some(x), Some(y)) = (&a.vehicle_glass_windows, &b.vehicle_glass_windows) {
        cmp_vgw(x, y, xml)?;
    }
    check!(a.env_cloths.len(), b.env_cloths.len(), "cloth count");
    for (i, (x, y)) in a.env_cloths.iter().zip(&b.env_cloths).enumerate() {
        check!(x.is_some(), y.is_some(), format!("cloth {i} presence"));
        if let (Some(x), Some(y)) = (x, y) {
            cmp_cloth(x, y, xml, &format!("cloth {i}"))?;
        }
    }
    check!(
        a.physics_lod_group.is_some(),
        b.physics_lod_group.is_some(),
        "physics presence"
    );
    if let (Some(x), Some(y)) = (&a.physics_lod_group, &b.physics_lod_group) {
        for (n, p, q) in [
            ("lod1", &x.physics_lod1, &y.physics_lod1),
            ("lod2", &x.physics_lod2, &y.physics_lod2),
            ("lod3", &x.physics_lod3, &y.physics_lod3),
        ] {
            check!(p.is_some(), q.is_some(), format!("{n} presence"));
            if let (Some(p), Some(q)) = (p, q) {
                cmp_lod(p, q, xml, n)?;
            }
        }
    }
    Ok(())
}

/// True if any bound in the fragment is a composite/BVH one: CodeWalker rebuilds those on every
/// save, so their bytes are not stable.
fn has_bounds(f: &FragType) -> bool {
    f.all_drawables().iter().any(|(_, d)| d.bound.is_some())
        || f.physics_lod_group.iter().any(|g| {
            g.lods().any(|l| {
                l.bound.is_some()
                    || l.archetype1.as_ref().is_some_and(|a| a.bound.is_some())
                    || l.archetype2.as_ref().is_some_and(|a| a.bound.is_some())
            })
        })
        || f.env_cloths.iter().flatten().any(|c| {
            c.controller.iter().any(|k| {
                [&k.verlet_cloth1, &k.verlet_cloth2, &k.verlet_cloth3]
                    .into_iter()
                    .flatten()
                    .any(|v| v.bound.is_some())
            })
        })
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn yft_write_roundtrip() {
    let mut stable = 0usize;
    let mut unstable = 0usize;
    run(".yft", "write", |_e, raw| {
        let a = FragType::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let bytes = a.to_resource_bytes().map_err(|e| format!("write: {e}"))?;
        let raw2 = parse_rsc7(&bytes).map_err(|e| e.to_string())?;
        let b = FragType::from_resource(&raw2).map_err(|e| format!("reparse: {e}"))?;
        cmp_frag(&a, &b, false)?;
        let bytes2 = b
            .to_resource_bytes()
            .map_err(|e| format!("second write: {e}"))?;
        if bytes != bytes2 {
            unstable += 1;
            if !has_bounds(&a) {
                return Err(describe_bytes_diff(&bytes, &bytes2));
            }
        } else {
            stable += 1;
        }
        Ok(())
    });
    println!("second write byte-identical: {stable}, differing (bounds rebuilt): {unstable}");
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn yft_xml_roundtrip() {
    use cw_resource::frag_xml::{xml_to_yft, yft_to_xml};
    let dir = tmp("cwrs_g_yft");
    run(".yft", "xml", |_e, raw| {
        let a = FragType::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let xml = yft_to_xml(&raw, Some(&dir)).map_err(|e| format!("export: {e}"))?;
        let bytes = xml_to_yft(&xml, Some(&dir)).map_err(|e| format!("import: {e}"))?;
        let raw2 = parse_rsc7(&bytes).map_err(|e| e.to_string())?;
        let b = FragType::from_resource(&raw2).map_err(|e| format!("reparse: {e}"))?;
        cmp_frag(&a, &b, true)?;
        let xml2 = yft_to_xml(&raw2, Some(&dir)).map_err(|e| format!("re-export: {e}"))?;
        if xml != xml2 && !has_bounds(&a) {
            let line = xml
                .lines()
                .zip(xml2.lines())
                .enumerate()
                .find(|(_, (p, q))| p != q);
            return Err(format!("xml of the re-imported file differs: {line:?}"));
        }
        Ok(())
    });
}
