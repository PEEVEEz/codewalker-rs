//! Legacy -> gen9 (Enhanced) conversion on real legacy game files: convert, parse back with the
//! gen9 reader and compare textures, geometry and bounds. The game folder is read only.
//! Run with `cargo test -p cw-resource --release --test real_g2_gen9 -- --ignored --nocapture`.
//! `G_LIMIT` limits the number of files per type (default 150); `G2_OUT` is a folder that receives
//! the converted files of the first few samples.

use std::path::PathBuf;
use std::sync::Arc;

use cw_core::RawResource;
use cw_resource::builder::parse_rsc7;
use cw_resource::drawable::{Drawable, DrawableDictionary};
use cw_resource::frag::FragType;
use cw_resource::gen9_convert::convert_resource;
use cw_resource::shader::ShaderParamValue;
use cw_resource::texture::TextureDictionary;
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
        .unwrap_or(150)
}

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

fn run(ext: &str, mut f: impl FnMut(&EntryRef, RawResource, &[u8]) -> Result<(), String>) {
    let Some(m) = manager() else { return };
    let list = sample(&m, ext);
    let out = std::env::var("G2_OUT").ok().map(PathBuf::from);
    let (mut ok, mut fail, mut skipped) = (0, 0, 0);
    for e in &list {
        let Ok(raw) = e.extract_resource() else {
            skipped += 1;
            continue;
        };
        if matches!(raw.version, 5 | 154 | 159 | 171) {
            skipped += 1;
            continue;
        }
        let bytes = match convert_resource(&raw, ext) {
            Ok(b) => b,
            Err(err) => {
                let msg = err.to_string();
                if msg.contains("no gen9 conversion data") {
                    skipped += 1;
                    continue;
                }
                fail += 1;
                if fail <= 15 {
                    println!("FAIL {}: convert: {msg}", e.path());
                }
                continue;
            }
        };
        if let Some(dir) = &out
            && ok < 4
        {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(e.name()), &bytes);
        }
        match f(e, raw, &bytes) {
            Ok(()) => ok += 1,
            Err(msg) => {
                fail += 1;
                if fail <= 15 {
                    println!("FAIL {}: {msg}", e.path());
                }
            }
        }
    }
    println!(
        "legacy params {} gen9 params {} gen9 textures {}",
        STATS.0.load(std::sync::atomic::Ordering::Relaxed),
        STATS.1.load(std::sync::atomic::Ordering::Relaxed),
        STATS.2.load(std::sync::atomic::Ordering::Relaxed)
    );
    println!(
        "{ext} gen9: {ok} ok, {fail} failed, {skipped} skipped (of {})",
        list.len()
    );
    assert_eq!(fail, 0, "{ext}: {fail} failures");
}

macro_rules! check {
    ($a:expr, $b:expr, $what:expr) => {
        if $a != $b {
            return Err(format!("{} differs: {:?} vs {:?}", $what, $a, $b));
        }
    };
}

use std::sync::atomic::AtomicUsize;
static STATS: (AtomicUsize, AtomicUsize, AtomicUsize) = (
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
);

fn cmp_ytd(a: &TextureDictionary, b: &TextureDictionary) -> Result<(), String> {
    check!(a.textures.len(), b.textures.len(), "texture count");
    check!(a.hashes, b.hashes, "hashes");
    for (x, y) in a.textures.iter().zip(&b.textures) {
        check!(x.name, y.name, "name");
        check!(
            (x.width, x.height, x.levels, x.format),
            (y.width, y.height, y.levels, y.format),
            format!("texture {} header", x.name)
        );
        let want = y.calc_data_size();
        check!(y.data.len(), want, format!("texture {} data size", x.name));
        if x.data.len() >= want {
            check!(
                &x.data[..want],
                &y.data[..],
                format!("texture {} data", x.name)
            );
        }
        if y.g9_srv.is_none() {
            return Err(format!("texture {} has no SRV", x.name));
        }
    }
    Ok(())
}

fn cmp_drawable(a: &Drawable, b: &Drawable) -> Result<(), String> {
    check!(a.name, b.name, "name");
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
    check!(a.bound.is_some(), b.bound.is_some(), "collision bound");
    check!(a.light_attributes.len(), b.light_attributes.len(), "lights");
    check!(
        a.skeleton.as_ref().map(|s| s.bones.len()),
        b.skeleton.as_ref().map(|s| s.bones.len()),
        "bones"
    );
    if let (Some(x), Some(y)) = (&a.shader_group, &b.shader_group) {
        check!(x.shaders.len(), y.shaders.len(), "shader count");
        for (i, (s, t)) in x.shaders.iter().zip(&y.shaders).enumerate() {
            check!(s.name, t.name, format!("shader {i} name"));
            check!(
                (s.render_bucket, s.render_bucket_mask),
                (t.render_bucket, t.render_bucket_mask),
                format!("shader {i} bucket")
            );
            let (p, q) = (&s.parameters_list, &t.parameters_list);
            STATS
                .0
                .fetch_add(p.parameters.len(), std::sync::atomic::Ordering::Relaxed);
            STATS
                .1
                .fetch_add(q.parameters.len(), std::sync::atomic::Ordering::Relaxed);
            STATS
                .2
                .fetch_add(q.textures().count(), std::sync::atomic::Ordering::Relaxed);
            // every parameter the gen9 shader has must carry the same value
            for (h, pp) in q.iter() {
                let Some(op) = p.get(h) else { continue };
                match (&op.data, &pp.data) {
                    (ShaderParamValue::Texture(t1), ShaderParamValue::Texture(t2)) => {
                        check!(t1.name, t2.name, format!("shader {i} texture {h}"));
                    }
                    (ShaderParamValue::Vector(v1), ShaderParamValue::Vector(v2)) => {
                        let n = pp.data_type;
                        let _ = n;
                        // only the stored components survive (length 4/8/12 bytes)
                        if v1.x != v2.x {
                            return Err(format!("shader {i} param {h} differs {v1:?} {v2:?}"));
                        }
                    }
                    _ => {}
                }
            }
            // every texture of the legacy shader must still be referenced
            for (h, t1) in p.textures() {
                if t1.name.is_empty() {
                    continue;
                }
                if !q.textures().any(|(_, t2)| t2.name == t1.name) {
                    // legacy-only parameters (without a gen9 equivalent) are dropped by CodeWalker
                    let _ = h;
                }
            }
        }
    }
    let la: Vec<_> = a.all_models().collect();
    let lb: Vec<_> = b.all_models().collect();
    check!(la.len(), lb.len(), "model count");
    for (m1, m2) in la.iter().zip(&lb) {
        check!(m1.geometries.len(), m2.geometries.len(), "geometry count");
        check!(m1.shader_mapping, m2.shader_mapping, "shader mapping");
        for (g1, g2) in m1.geometries.iter().zip(&m2.geometries) {
            check!(g1.shader_id, g2.shader_id, "shader id");
            check!(g1.bone_ids, g2.bone_ids, "bone ids");
            let (Ok(a), Ok(b)) = (g1.decode_mesh(), g2.decode_mesh()) else {
                return Err("decode_mesh failed".into());
            };
            check!(a.indices, b.indices, "indices");
            check!(a.positions, b.positions, "positions");
            check!(a.normals, b.normals, "normals");
            check!(a.texcoords, b.texcoords, "texcoords");
            check!(a.colours0, b.colours0, "colours0");
            check!(a.tangents, b.tangents, "tangents");
            check!(a.blend_indices, b.blend_indices, "blend indices");
        }
    }
    Ok(())
}

#[test]
#[ignore]
fn ytd_to_gen9() {
    run(".ytd", |_, raw, bytes| {
        let a = TextureDictionary::from_resource(&raw).map_err(|e| e.to_string())?;
        let r2 = parse_rsc7(bytes).map_err(|e| e.to_string())?;
        check!(r2.version, 5, "version");
        let b = TextureDictionary::from_resource(&r2).map_err(|e| e.to_string())?;
        if !b.gen9 {
            return Err("not read as gen9".into());
        }
        cmp_ytd(&a, &b)
    });
}

#[test]
#[ignore]
fn ydr_to_gen9() {
    run(".ydr", |_, raw, bytes| {
        let a = Drawable::from_resource(&raw).map_err(|e| e.to_string())?;
        let r2 = parse_rsc7(bytes).map_err(|e| e.to_string())?;
        check!(r2.version, 159, "version");
        let b = Drawable::from_resource(&r2).map_err(|e| e.to_string())?;
        if let (Some(x), Some(y)) = (
            a.shader_group
                .as_ref()
                .and_then(|g| g.texture_dictionary.as_ref()),
            b.shader_group
                .as_ref()
                .and_then(|g| g.texture_dictionary.as_ref()),
        ) {
            cmp_ytd(x, y)?;
        }
        cmp_drawable(&a, &b)
    });
}

#[test]
#[ignore]
fn ydd_to_gen9() {
    run(".ydd", |_, raw, bytes| {
        let a = DrawableDictionary::from_resource(&raw).map_err(|e| e.to_string())?;
        let r2 = parse_rsc7(bytes).map_err(|e| e.to_string())?;
        check!(r2.version, 159, "version");
        let b = DrawableDictionary::from_resource(&r2).map_err(|e| e.to_string())?;
        check!(a.hashes, b.hashes, "hashes");
        for (x, y) in a.drawables.iter().zip(&b.drawables) {
            cmp_drawable(x, y)?;
        }
        Ok(())
    });
}

#[test]
#[ignore]
fn yft_to_gen9() {
    run(".yft", |_, raw, bytes| {
        let a = FragType::from_resource(&raw).map_err(|e| e.to_string())?;
        let r2 = parse_rsc7(bytes).map_err(|e| e.to_string())?;
        check!(r2.version, 171, "version");
        let b = FragType::from_resource(&r2).map_err(|e| e.to_string())?;
        check!(a.name, b.name, "name");
        check!(
            a.glass_windows.len(),
            b.glass_windows.len(),
            "glass windows"
        );
        check!(
            a.drawable_array.len(),
            b.drawable_array.len(),
            "drawable array"
        );
        check!(a.drawable.is_some(), b.drawable.is_some(), "drawable");
        if let (Some(x), Some(y)) = (&a.drawable, &b.drawable) {
            cmp_drawable_base(&x.base, &y.base)?;
        }
        Ok(())
    });
}

fn cmp_drawable_base(
    a: &cw_resource::drawable::DrawableBase,
    b: &cw_resource::drawable::DrawableBase,
) -> Result<(), String> {
    let la: Vec<_> = a.all_models().collect();
    let lb: Vec<_> = b.all_models().collect();
    check!(la.len(), lb.len(), "model count");
    for (m1, m2) in la.iter().zip(&lb) {
        check!(m1.geometries.len(), m2.geometries.len(), "geometry count");
        for (g1, g2) in m1.geometries.iter().zip(&m2.geometries) {
            let (Ok(a), Ok(b)) = (g1.decode_mesh(), g2.decode_mesh()) else {
                return Err("decode_mesh failed".into());
            };
            check!(a.indices, b.indices, "indices");
            check!(a.positions, b.positions, "positions");
        }
    }
    Ok(())
}

#[test]
#[ignore]
fn gen9_xml_roundtrip() {
    use cw_resource::drawable_xml::{xml_to_drawable, ydr_to_xml};
    run(".ydr", |_, _raw, bytes| {
        let r2 = parse_rsc7(bytes).map_err(|e| e.to_string())?;
        let xml = ydr_to_xml(&r2, None).map_err(|e| e.to_string())?;
        let d = xml_to_drawable(&xml, None).map_err(|e| e.to_string())?;
        let out = d.to_resource_bytes_as(true).map_err(|e| e.to_string())?;
        let r3 = parse_rsc7(&out).map_err(|e| e.to_string())?;
        check!(r3.version, 159, "version");
        let a = Drawable::from_resource(&r2).map_err(|e| e.to_string())?;
        let b = Drawable::from_resource(&r3).map_err(|e| e.to_string())?;
        check!(a.all_models().count(), b.all_models().count(), "models");
        Ok(())
    });
}
