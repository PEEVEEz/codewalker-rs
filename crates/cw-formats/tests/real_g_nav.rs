#![allow(clippy::unnecessary_cast)]
//! YND / YNV writing and XML round trips on real game files (`GTA_FOLDER`, keys cache in
//! `%APPDATA%\codewalker-rs\keys.bin`). Run with
//! `cargo test -p cw-formats --release --test real_g_nav -- --ignored --nocapture`.
//! `G_LIMIT` limits the number of files per type (default 300).

use std::path::PathBuf;
use std::sync::Arc;

use cw_core::RawResource;
use cw_formats::YndFile;
use cw_formats::ynd_xml::{xml_to_ynd, ynd_to_xml};
use cw_formats::ynv::{NavMeshSector, YnvFile};
use cw_formats::ynv_xml::{xml_to_ynv, ynv_to_xml};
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

fn compare_ynd(a: &YndFile, b: &YndFile) -> Result<(), String> {
    let (da, db) = (&a.node_dictionary, &b.node_dictionary);
    check!(
        (da.base.vft, da.base.unknown),
        (db.base.vft, db.base.unknown),
        "file base"
    );
    check!(da.nodes, db.nodes, "dictionary nodes");
    check!(da.links, db.links, "dictionary links");
    check!(da.junctions, db.junctions, "dictionary junctions");
    check!(
        da.junction_refs,
        db.junction_refs,
        "dictionary junction refs"
    );
    check!(
        da.junction_heightmap_bytes,
        db.junction_heightmap_bytes,
        "heightmap bytes"
    );
    check!(
        [
            da.nodes_count as u32,
            da.nodes_count_vehicle as u32,
            da.nodes_count_ped as u32,
            da.unk_24h as u32,
            da.links_count as u32,
            da.unk_34h as u32,
            da.unk_48h as u32,
            da.unk_4ch as u32,
            da.junction_refs_count0 as u32,
            da.junction_refs_count1 as u32,
            da.unk_5ch as u32,
            da.junctions_count as u32,
            da.junction_heightmap_bytes_count as u32,
            da.unk_68h as u32,
            da.unk_6ch as u32,
        ],
        [
            db.nodes_count as u32,
            db.nodes_count_vehicle as u32,
            db.nodes_count_ped as u32,
            db.unk_24h as u32,
            db.links_count as u32,
            db.unk_34h as u32,
            db.unk_48h as u32,
            db.unk_4ch as u32,
            db.junction_refs_count0 as u32,
            db.junction_refs_count1 as u32,
            db.unk_5ch as u32,
            db.junctions_count as u32,
            db.junction_heightmap_bytes_count as u32,
            db.unk_68h as u32,
            db.unk_6ch as u32,
        ],
        "dictionary header"
    );
    check!(a.nodes.len(), b.nodes.len(), "node count");
    for (i, (x, y)) in a.nodes.iter().zip(&b.nodes).enumerate() {
        check!(x.raw, y.raw, format!("node {i} raw"));
        check!(x.links, y.links, format!("node {i} links"));
        check!(x.junction, y.junction, format!("node {i} junction"));
        check!(x.position, y.position, format!("node {i} position"));
        check!(
            (x.link_count, x.link_count_unk),
            (y.link_count, y.link_count_unk),
            format!("node {i} counts")
        );
    }
    check!(a.links, b.links, "links");
    check!(a.junctions.len(), b.junctions.len(), "junction count");
    for (i, (x, y)) in a.junctions.iter().zip(&b.junctions).enumerate() {
        check!(x.raw, y.raw, format!("junction {i} raw"));
        check!(x.ref_data, y.ref_data, format!("junction {i} ref"));
        check!(x.heightmap, y.heightmap, format!("junction {i} heightmap"));
    }
    Ok(())
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ynd_write_roundtrip() {
    run(".ynd", |_e, raw| {
        let f = YndFile::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let b1 = f.to_resource_bytes().map_err(|e| e.to_string())?;
        let raw1 = parse_rsc7(&b1).map_err(|e| e.to_string())?;
        check!(raw1.version, 1, "version");
        let g = YndFile::from_resource(&raw1).map_err(|e| e.to_string())?;
        compare_ynd(&f, &g).map_err(|e| format!("write: {e}"))?;
        let b2 = g.to_resource_bytes().map_err(|e| e.to_string())?;
        if b1 != b2 {
            return Err("second write is not byte identical".into());
        }
        Ok(())
    });
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ynd_xml_roundtrip() {
    run(".ynd", |_e, raw| {
        let f = YndFile::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let xml = ynd_to_xml(&f);
        let h = xml_to_ynd(&xml).map_err(|e| e.to_string())?;
        let bytes = h.to_resource_bytes().map_err(|e| e.to_string())?;
        let k = YndFile::from_resource(&parse_rsc7(&bytes).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        // the XML does not carry the unused fields; everything it carries must match
        let (da, dk) = (&f.node_dictionary, &k.node_dictionary);
        check!(da.nodes.len(), dk.nodes.len(), "node count");
        for (i, (x, y)) in da.nodes.iter().zip(&dk.nodes).enumerate() {
            let mut x = *x;
            let mut y = *y;
            x.unused0 = 0;
            y.unused0 = 0;
            x.unused4 = 0;
            y.unused4 = 0;
            check!(x, y, format!("node {i}"));
        }
        check!(da.links, dk.links, "links");
        check!(da.junctions, dk.junctions, "junctions");
        check!(da.junction_refs, dk.junction_refs, "junction refs");
        check!(
            da.junction_heightmap_bytes,
            dk.junction_heightmap_bytes,
            "heightmap bytes"
        );
        check!(
            (da.nodes_count_vehicle, da.nodes_count_ped),
            (dk.nodes_count_vehicle, dk.nodes_count_ped),
            "node counts"
        );
        check!(ynd_to_xml(&k), xml, "xml text");
        Ok(())
    });
}

fn sector_summary(s: &NavMeshSector, out: &mut Vec<String>, depth: usize) {
    let d = s.data.as_ref();
    out.push(format!(
        "{depth}: {:?} {:?} {:?} polys={:?} points={:?}",
        s.aabb_min.to_array().map(f32::to_bits),
        s.aabb_max.to_array().map(f32::to_bits),
        s.cell_aabb,
        d.map(|d| d.poly_ids.clone()),
        d.map(|d| (d.points_start_id, d.points.len())),
    ));
    for st in s.sub_trees.iter().flatten() {
        sector_summary(st, out, depth + 1);
    }
}

fn compare_ynv(a: &YnvFile, b: &YnvFile) -> Result<(), String> {
    let (na, nb) = (&a.nav, &b.nav);
    check!(
        (na.base.vft, na.base.unknown),
        (nb.base.vft, nb.base.unknown),
        "file base"
    );
    check!(
        [
            na.content_flags.0,
            na.version_unk1 as u32,
            na.unused_018h as u32,
            na.unused_01ch as u32,
            na.aabb_unk as u32,
            na.unused_078h as u32,
            na.unused_07ch as u32,
            na.area_id as u32,
            na.unused_154h as u32,
            na.unused_158h as u32,
            na.unused_15ch as u32,
            na.version_unk2 as u32,
            na.unused_164h as u32,
            na.unused_168h as u32,
            na.unused_16ch as u32,
        ],
        [
            nb.content_flags.0,
            nb.version_unk1 as u32,
            nb.unused_018h as u32,
            nb.unused_01ch as u32,
            nb.aabb_unk as u32,
            nb.unused_078h as u32,
            nb.unused_07ch as u32,
            nb.area_id as u32,
            nb.unused_154h as u32,
            nb.unused_158h as u32,
            nb.unused_15ch as u32,
            nb.version_unk2 as u32,
            nb.unused_164h as u32,
            nb.unused_168h as u32,
            nb.unused_16ch as u32,
        ],
        "nav header"
    );
    check!(
        na.transform.to_cols_array().map(f32::to_bits),
        nb.transform.to_cols_array().map(f32::to_bits),
        "transform"
    );
    check!(na.aabb_size, nb.aabb_size, "aabb size");
    check!(
        [
            na.vertices_count as u32,
            na.polys_count as u32,
            na.edges_indices_count as u32,
            na.portals_count as u32,
            na.portal_links_count as u32,
            na.points_count as u32,
            na.total_bytes as u32,
        ],
        [
            nb.vertices_count as u32,
            nb.polys_count as u32,
            nb.edges_indices_count as u32,
            nb.portals_count as u32,
            nb.portal_links_count as u32,
            nb.points_count as u32,
            nb.total_bytes as u32,
        ],
        "counts"
    );
    check!(na.adj_area_ids, nb.adj_area_ids, "adjacent area ids");
    check!(a.vertices, b.vertices, "vertices");
    check!(a.indices, b.indices, "indices");
    check!(a.edges, b.edges, "edges");
    check!(a.polys.len(), b.polys.len(), "poly count");
    for (i, (x, y)) in a.polys.iter().zip(&b.polys).enumerate() {
        check!(x.raw, y.raw, format!("poly {i} raw"));
        check!(x.vertices, y.vertices, format!("poly {i} vertices"));
        check!(x.indices, y.indices, format!("poly {i} indices"));
        check!(x.edges, y.edges, format!("poly {i} edges"));
        check!(
            x.portal_links,
            y.portal_links,
            format!("poly {i} portal links")
        );
    }
    check!(na.portal_links, nb.portal_links, "portal links");
    check!(a.portals.len(), b.portals.len(), "portal count");
    for (i, (x, y)) in a.portals.iter().zip(&b.portals).enumerate() {
        check!(x.raw, y.raw, format!("portal {i} raw"));
        check!(x.position_from, y.position_from, format!("portal {i} from"));
        check!(x.position_to, y.position_to, format!("portal {i} to"));
    }
    // points: the order follows the sector tree traversal, compare as sets
    check!(a.points.len(), b.points.len(), "point count");
    let key = |f: &YnvFile| {
        let mut v: Vec<_> = f
            .points
            .iter()
            .map(|p| (p.raw.x, p.raw.y, p.raw.z, p.raw.angle, p.raw.ty))
            .collect();
        v.sort();
        v
    };
    check!(key(a), key(b), "points");
    let (mut sa, mut sb) = (Vec::new(), Vec::new());
    if let Some(s) = &na.sector_tree {
        sector_summary(s, &mut sa, 0);
    }
    if let Some(s) = &nb.sector_tree {
        sector_summary(s, &mut sb, 0);
    }
    check!(sa, sb, "sector tree");
    Ok(())
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ynv_write_roundtrip() {
    run(".ynv", |_e, raw| {
        let f = YnvFile::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let b1 = f.to_resource_bytes().map_err(|e| e.to_string())?;
        let raw1 = parse_rsc7(&b1).map_err(|e| e.to_string())?;
        check!(raw1.version, 2, "version");
        let g = YnvFile::from_resource(&raw1).map_err(|e| e.to_string())?;
        compare_ynv(&f, &g).map_err(|e| format!("write: {e}"))?;
        let b2 = g.to_resource_bytes().map_err(|e| e.to_string())?;
        if b1 != b2 {
            return Err("second write is not byte identical".into());
        }
        Ok(())
    });
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn ynv_xml_roundtrip() {
    run(".ynv", |_e, raw| {
        let f = YnvFile::from_resource(&raw).map_err(|e| format!("skip parse: {e}"))?;
        let xml = ynv_to_xml(&f);
        let h = xml_to_ynv(&xml).map_err(|e| e.to_string())?;
        let bytes = h.to_resource_bytes().map_err(|e| e.to_string())?;
        let k = YnvFile::from_resource(&parse_rsc7(&bytes).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        check!(f.polys.len(), k.polys.len(), "poly count");
        check!(f.nav.area_id, k.nav.area_id, "area id");
        check!(f.nav.content_flags, k.nav.content_flags, "content flags");
        check!(f.nav.aabb_size, k.nav.aabb_size, "aabb size");
        check!(f.nav.aabb_min(), k.nav.aabb_min(), "aabb min");
        check!(f.nav.aabb_max(), k.nav.aabb_max(), "aabb max");
        for (i, (x, y)) in f.polys.iter().zip(&k.polys).enumerate() {
            check!(x.vertices, y.vertices, format!("poly {i} vertices"));
            check!(
                x.portal_links,
                y.portal_links,
                format!("poly {i} portal links")
            );
            check!(x.raw.flags1(), y.raw.flags1(), format!("poly {i} flags1"));
            check!(x.raw.flags2(), y.raw.flags2(), format!("poly {i} flags2"));
            check!(x.raw.flags3(), y.raw.flags3(), format!("poly {i} flags3"));
            check!(x.raw.flags4(), y.raw.flags4(), format!("poly {i} flags4"));
            check!(x.raw.flags5(), y.raw.flags5(), format!("poly {i} flags5"));
            check!(x.raw.unk_x(), y.raw.unk_x(), format!("poly {i} unkx"));
            check!(x.raw.unk_y(), y.raw.unk_y(), format!("poly {i} unky"));
            check!(x.edges.len(), y.edges.len(), format!("poly {i} edge count"));
            for (j, (e, g)) in x.edges.iter().zip(&y.edges).enumerate() {
                check!(
                    (e.area_id1, e.area_id2, e.poly_id1(), e.poly_id2()),
                    (g.area_id1, g.area_id2, g.poly_id1(), g.poly_id2()),
                    format!("poly {i} edge {j}")
                );
                check!(
                    (
                        e.raw.poly1.unk2(),
                        e.raw.poly1.unk3(),
                        e.raw.poly2.unk2(),
                        e.raw.poly2.unk3()
                    ),
                    (
                        g.raw.poly1.unk2(),
                        g.raw.poly1.unk3(),
                        g.raw.poly2.unk2(),
                        g.raw.poly2.unk3()
                    ),
                    format!("poly {i} edge {j} flags")
                );
            }
        }
        check!(f.portals.len(), k.portals.len(), "portal count");
        for (i, (x, y)) in f.portals.iter().zip(&k.portals).enumerate() {
            check!(x.position_from, y.position_from, format!("portal {i} from"));
            check!(x.position_to, y.position_to, format!("portal {i} to"));
            check!(
                (
                    x.raw.ty,
                    x.raw.angle,
                    x.raw.poly_id_from1,
                    x.raw.poly_id_to1
                ),
                (
                    y.raw.ty,
                    y.raw.angle,
                    y.raw.poly_id_from1,
                    y.raw.poly_id_to1
                ),
                format!("portal {i}")
            );
        }
        check!(f.points.len(), k.points.len(), "point count");
        // the XML text of the rebuilt file is stable
        let h2 = xml_to_ynv(&ynv_to_xml(&k)).map_err(|e| e.to_string())?;
        let k2 = YnvFile::from_resource(
            &parse_rsc7(&h2.to_resource_bytes().map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        check!(
            ynv_to_xml(&k2),
            ynv_to_xml(&k),
            "xml text of the rebuilt file"
        );
        Ok(())
    });
}
