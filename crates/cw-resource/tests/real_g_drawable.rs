//! Drawable (YDR / YDD) write and XML round trips on real game files (`GTA_FOLDER`, keys cache in
//! `%APPDATA%\codewalker-rs\keys.bin`). Run with
//! `cargo test -p cw-resource --release --test real_g_drawable -- --ignored --nocapture`.
//! `G_LIMIT` limits the number of files per type (default 300). Gen9 files are skipped.
//!
//! Differences that are genuine CodeWalker save behaviour and therefore not compared:
//! * `Skeleton.GetReferences` rebuilds `Transformations` / `TransformationsInverted` from the
//!   bones on every save; they are compared with a tolerance.
//! * geometry / model / shader counts and pointers are recomputed on save.
//! * the XML format does not keep unknown fields, `Data2` and the bone tag hash layout.

use std::path::PathBuf;
use std::sync::Arc;

use cw_core::RawResource;
use cw_resource::builder::parse_rsc7;
use cw_resource::drawable::{Drawable, DrawableDictionary};
use cw_resource::drawable_xml::{xml_to_ydd, xml_to_ydr, ydd_to_xml, ydr_to_xml};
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
        if raw.version == 154 || raw.version == 159 {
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

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ydr_write_roundtrip() {
    run(".ydr", "write", |_e, raw| {
        let a = Drawable::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let bytes = a.to_resource_bytes().map_err(|e| format!("write: {e}"))?;
        let raw2 = parse_rsc7(&bytes).map_err(|e| e.to_string())?;
        let b = Drawable::from_resource(&raw2).map_err(|e| format!("reparse: {e}"))?;
        cmp_drawable(&a, &b, false)?;
        let bytes2 = b
            .to_resource_bytes()
            .map_err(|e| format!("second write: {e}"))?;
        // Composite bounds (not part of this module) recompute their children's boxes on every
        // write, so only drawables without a bound are required to be byte stable.
        if bytes != bytes2 && a.bound.is_none() {
            return Err(describe_bytes_diff(&bytes, &bytes2));
        }
        Ok(())
    });
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ydd_write_roundtrip() {
    run(".ydd", "write", |_e, raw| {
        let a = DrawableDictionary::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let bytes = a.to_resource_bytes().map_err(|e| format!("write: {e}"))?;
        let raw2 = parse_rsc7(&bytes).map_err(|e| e.to_string())?;
        let b = DrawableDictionary::from_resource(&raw2).map_err(|e| format!("reparse: {e}"))?;
        check!(a.hashes, b.hashes, "hashes");
        check!(a.drawables.len(), b.drawables.len(), "drawable count");
        for (x, y) in a.drawables.iter().zip(&b.drawables) {
            cmp_drawable(x, y, false)?;
        }
        let bytes2 = b
            .to_resource_bytes()
            .map_err(|e| format!("second write: {e}"))?;
        if bytes != bytes2 && a.drawables.iter().all(|d| d.bound.is_none()) {
            return Err(describe_bytes_diff(&bytes, &bytes2));
        }
        Ok(())
    });
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ydr_xml_roundtrip() {
    let dir = tmp("cwrs_g_ydr");
    run(".ydr", "xml", |_e, raw| {
        let a = Drawable::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let xml = ydr_to_xml(&raw, Some(&dir)).map_err(|e| format!("export: {e}"))?;
        let bytes = xml_to_ydr(&xml, Some(&dir)).map_err(|e| format!("import: {e}"))?;
        let raw2 = parse_rsc7(&bytes).map_err(|e| e.to_string())?;
        let b = Drawable::from_resource(&raw2).map_err(|e| format!("reparse: {e}"))?;
        cmp_drawable(&a, &b, true)?;
        let xml2 = ydr_to_xml(&raw2, Some(&dir)).map_err(|e| format!("re-export: {e}"))?;
        if xml != xml2 && a.bound.is_none() {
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

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ydd_xml_roundtrip() {
    let dir = tmp("cwrs_g_ydd");
    run(".ydd", "xml", |_e, raw| {
        let a = DrawableDictionary::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let xml = ydd_to_xml(&raw, Some(&dir)).map_err(|e| format!("export: {e}"))?;
        let bytes = xml_to_ydd(&xml, Some(&dir)).map_err(|e| format!("import: {e}"))?;
        let raw2 = parse_rsc7(&bytes).map_err(|e| e.to_string())?;
        let b = DrawableDictionary::from_resource(&raw2).map_err(|e| format!("reparse: {e}"))?;
        check!(a.drawables.len(), b.drawables.len(), "drawable count");
        for x in &a.drawables {
            let y = b
                .drawables
                .iter()
                .find(|y| y.name == x.name)
                .ok_or_else(|| format!("drawable {} missing", x.name))?;
            cmp_drawable(x, y, true)?;
        }
        Ok(())
    });
}
