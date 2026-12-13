//! Collision bounds (.ybn) writing / XML round trips on real game files (`GTA_FOLDER`, keys cache in
//! `%APPDATA%\codewalker-rs\keys.bin`). Run with
//! `cargo test -p cw-resource --release --test real_g_bounds -- --ignored --nocapture`.
//! `G_LIMIT` limits the number of files per type (default 300).

use std::path::PathBuf;
use std::sync::Arc;

use cw_core::RawResource;
use cw_resource::bounds::{Bounds, BoundsData};
use cw_resource::bounds_xml::{bounds_to_xml, xml_to_bounds};
use cw_resource::builder::parse_rsc7;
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

/// Run `f` over a sample; print failures; assert none failed.
fn run(ext: &str, mut f: impl FnMut(&EntryRef, RawResource) -> Result<(), String>) {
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
        "{ext}: {ok} ok, {fail} failed, {skipped} skipped (of {})",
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

fn children(b: &Bounds) -> &[Option<Bounds>] {
    match &b.data {
        BoundsData::Composite(c) => &c.children,
        _ => &[],
    }
}

fn has_bvh_geometry(b: &Bounds) -> bool {
    matches!(b.data, BoundsData::Bvh(_)) || children(b).iter().flatten().any(has_bvh_geometry)
}

/// Structural comparison, tolerant of what CodeWalker (and this port) recompute on save.
fn cmp(a: &Bounds, b: &Bounds, path: &str) -> Result<(), String> {
    check!(a.bounds_type, b.bounds_type, format!("{path} type"));
    check!(
        a.material_index,
        b.material_index,
        format!("{path} material_index")
    );
    check!(
        a.procedural_id,
        b.procedural_id,
        format!("{path} procedural_id")
    );
    check!(
        a.room_id_and_ped_density,
        b.room_id_and_ped_density,
        format!("{path} room")
    );
    check!(a.poly_flags, b.poly_flags, format!("{path} poly_flags"));
    check!(a.unk_flags, b.unk_flags, format!("{path} unk_flags"));
    check!(a.margin, b.margin, format!("{path} margin"));
    check!(a.volume, b.volume, format!("{path} volume"));
    check!(a.unknown_60h, b.unknown_60h, format!("{path} inertia"));
    check!(a.transform, b.transform, format!("{path} transform"));
    check!(
        a.composite_flags1,
        b.composite_flags1,
        format!("{path} cflags")
    );
    let qt = a
        .geometry()
        .map_or(0.0, |g| 8.0 * g.quantum.max_element())
        .max(0.05);
    // geometry boxes are recomputed from the vertices on save, so allow a loose tolerance
    let qt = if a.geometry().is_some() {
        qt.max(2.0)
    } else {
        qt
    };
    let bad = (a.box_min - b.box_min).abs().max_element() > qt
        || (a.box_max - b.box_max).abs().max_element() > qt;
    if bad {
        return Err(format!(
            "{path} box {:?} {:?} vs {:?} {:?}",
            a.box_min, a.box_max, b.box_min, b.box_max
        ));
    }
    match (a.geometry(), b.geometry()) {
        (Some(x), Some(y)) => {
            check!(
                x.polygons.len(),
                y.polygons.len(),
                format!("{path} polygons")
            );
            check!(
                x.vertices.len(),
                y.vertices.len(),
                format!("{path} vertices")
            );
            // saving rebuilds materials in first-use order (as CodeWalker does), so compare the
            // resolved material per polygon; BVH builds also reorder polygons, so compare as sets
            let resolved = |g: &cw_resource::bounds::BoundGeometry| {
                let mut v: Vec<u32> = (0..g.polygons.len())
                    .map(|i| {
                        let m = g.material(i);
                        u32::from(m.material_type()) | (u32::from(m.flags()) << 8)
                    })
                    .collect();
                if a.bounds_type != cw_resource::bounds::BoundsType::Geometry {
                    v.sort_unstable();
                }
                v
            };
            check!(
                resolved(x),
                resolved(y),
                format!("{path} polygon materials")
            );
            check!(
                x.material_colours.len(),
                y.material_colours.len(),
                format!("{path} mat colour count")
            );
            check!(
                x.vertex_colours,
                y.vertex_colours,
                format!("{path} vertex colours")
            );
            check!(
                x.vertices_shrunk.len(),
                y.vertices_shrunk.len(),
                format!("{path} shrunk")
            );
            check!(
                x.octants.is_some(),
                y.octants.is_some(),
                format!("{path} octants")
            );
            if let (Some(p), Some(q)) = (&x.octants, &y.octants) {
                check!(p.counts, q.counts, format!("{path} octant counts"));
            }
            check!(x.center_geom, y.center_geom, format!("{path} center_geom"));
            let tol = 4.0 * x.quantum.max_element().max(y.quantum.max_element());
            if a.bounds_type == cw_resource::bounds::BoundsType::Geometry {
                for (i, (p, q)) in x.vertices.iter().zip(&y.vertices).enumerate() {
                    if (*p - *q).abs().max_element() > tol {
                        return Err(format!("{path} vertex {i} {p:?} vs {q:?}"));
                    }
                }
            }
        }
        (None, None) => {}
        _ => return Err(format!("{path} geometry presence")),
    }
    let (ca, cb) = (children(a), children(b));
    check!(ca.len(), cb.len(), format!("{path} child count"));
    for (i, (x, y)) in ca.iter().zip(cb).enumerate() {
        match (x, y) {
            (Some(x), Some(y)) => cmp(x, y, &format!("{path}/{i}"))?,
            (None, None) => {}
            _ => return Err(format!("{path}/{i} null mismatch")),
        }
    }
    Ok(())
}

fn reparse(b: &Bounds) -> Result<(Vec<u8>, Bounds), String> {
    let bytes = b.to_resource_bytes().map_err(|e| format!("write: {e}"))?;
    let raw = parse_rsc7(&bytes).map_err(|e| format!("rsc7: {e}"))?;
    let p = Bounds::from_resource(&raw).map_err(|e| format!("reparse: {e}"))?;
    Ok((bytes, p))
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ybn_write_roundtrip() {
    run(".ybn", |_e, raw| {
        let b = Bounds::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let (bytes1, b1) = reparse(&b)?;
        cmp(&b, &b1, "root")?;
        // saving again must not change anything (exactly, unless a BVH geometry is involved,
        // whose box creeps by sub-quantum amounts as vertices are re-quantised)
        let (bytes2, b2) = reparse(&b1)?;
        cmp(&b1, &b2, "root2")?;
        if !has_bvh_geometry(&b) {
            let (bytes3, _) = reparse(&b2)?;
            check!(bytes2, bytes3, "write 2 vs 3 bytes");
        }
        let _ = bytes1;
        Ok(())
    });
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ybn_xml_roundtrip() {
    run(".ybn", |_e, raw| {
        let b = Bounds::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let xml = bounds_to_xml(&b);
        let x = xml_to_bounds(&xml).map_err(|e| format!("xml import: {e}"))?;
        // XML values are exact copies of the parsed ones
        let (_, w) = reparse(&x)?;
        cmp(&x, &w, "xml->file")?;
        cmp(&b, &x, "orig->xml")?;
        let xml3 = bounds_to_xml(&w);
        let y = xml_to_bounds(&xml3).map_err(|e| format!("xml import 2: {e}"))?;
        cmp(&w, &y, "xml2")?;
        Ok(())
    });
}
