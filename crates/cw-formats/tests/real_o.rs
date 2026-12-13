//! Real game data checks for YPT / YLD / MRF / GTXD / distant lights (`GTA_FOLDER`, run with
//! `--ignored`).

use std::path::PathBuf;
use std::sync::Arc;

use cw_rpf::{RpfManager, RpfManagerOptions};

fn manager() -> Option<Arc<RpfManager>> {
    let folder = PathBuf::from(std::env::var("GTA_FOLDER").ok()?);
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

fn entries_with_ext(m: &RpfManager, ext: &str) -> Vec<cw_rpf::EntryRef> {
    m.iter_entries()
        .filter(|e| !e.entry().is_directory() && e.name().to_ascii_lowercase().ends_with(ext))
        .collect()
}

#[test]
#[ignore]
fn real_ypt() {
    let Some(m) = manager() else { return };
    let list = entries_with_ext(&m, ".ypt");
    let (mut ok, mut fail) = (0, 0);
    let (mut effects, mut emitters, mut rules, mut drawables, mut textures, mut behaviours) =
        (0, 0, 0, 0, 0, 0);
    for e in &list {
        let Ok(res) = e.extract_resource() else {
            continue;
        };
        match cw_formats::ypt::ParticleEffectsList::from_resource(&res) {
            Ok(p) => {
                ok += 1;
                effects += p.effect_rules.len();
                emitters += p.emitter_rules.len();
                rules += p.particle_rules.len();
                drawables += p.drawables.iter().flatten().count();
                textures += p
                    .texture_dictionary
                    .as_ref()
                    .map_or(0, |t| t.textures.len());
                behaviours += p
                    .particle_rules
                    .iter()
                    .map(|r| r.all_behaviours.len())
                    .sum::<usize>();
                // every event emitter should resolve to an emitter rule / particle rule by name
                for ef in &p.effect_rules {
                    for ev in &ef.event_emitters {
                        if !ev.emitter_rule_name.is_empty()
                            && p.emitter_rule(&ev.emitter_rule_name).is_none()
                        {
                            eprintln!("{}: unresolved emitter {}", e.path(), ev.emitter_rule_name);
                        }
                    }
                }
            }
            Err(err) => {
                fail += 1;
                eprintln!("ypt FAIL {}: {err}", e.path());
            }
        }
    }
    eprintln!(
        "YPT total={} ok={ok} fail={fail} effects={effects} emitterRules={emitters} particleRules={rules} drawables={drawables} textures={textures} behaviours={behaviours}",
        list.len()
    );
    assert_eq!(fail, 0);
}

#[test]
#[ignore]
fn real_yld() {
    let Some(m) = manager() else { return };
    let list = entries_with_ext(&m, ".yld");
    let (mut ok, mut fail, mut cloths, mut verts) = (0, 0, 0, 0);
    for e in &list {
        let Ok(res) = e.extract_resource() else {
            continue;
        };
        match cw_formats::yld::ClothDictionary::from_resource(&res) {
            Ok(d) => {
                ok += 1;
                cloths += d.cloths.len();
                for c in &d.cloths {
                    verts += c.controller.as_ref().map_or(0, |ct| {
                        ct.verlet_cloths.iter().map(|v| v.vertices.len()).sum()
                    });
                }
            }
            Err(err) => {
                fail += 1;
                eprintln!("yld FAIL {}: {err}", e.path());
            }
        }
    }
    eprintln!(
        "YLD total={} ok={ok} fail={fail} cloths={cloths} verletVertices={verts}",
        list.len()
    );
    assert_eq!(fail, 0);
}

#[test]
#[ignore]
fn real_mrf() {
    let Some(m) = manager() else { return };
    let list = entries_with_ext(&m, ".mrf");
    let (mut ok, mut fail, mut nodes, mut transitions) = (0, 0, 0, 0);
    for e in &list {
        let Ok(data) = e.extract_file() else { continue };
        match cw_formats::mrf::MrfFile::from_bytes(&data) {
            Ok(f) => {
                ok += 1;
                nodes += f.nodes.len();
                transitions += f.nodes.iter().map(|n| n.transitions.len()).sum::<usize>();
            }
            Err(err) => {
                fail += 1;
                eprintln!("mrf FAIL {}: {err}", e.path());
            }
        }
    }
    eprintln!(
        "MRF total={} ok={ok} fail={fail} nodes={nodes} transitions={transitions}",
        list.len()
    );
    assert_eq!(fail, 0);
}

#[test]
#[ignore]
fn real_gtxd() {
    let Some(m) = manager() else { return };
    let mut list = entries_with_ext(&m, "gtxd.ymt");
    list.extend(entries_with_ext(&m, "gtxd.meta"));
    let (mut ok, mut fail, mut rels) = (0, 0, 0);
    for e in &list {
        let Ok(data) = e.extract_file() else { continue };
        match cw_formats::gtxd::GtxdFile::from_bytes(&data) {
            Ok(g) => {
                ok += 1;
                rels += g.txd_relationships.len();
            }
            Err(err) => {
                fail += 1;
                eprintln!("gtxd FAIL {}: {err}", e.path());
            }
        }
    }
    eprintln!(
        "GTXD total={} ok={ok} fail={fail} relationships={rels}",
        list.len()
    );
    assert_eq!(fail, 0);
    assert!(rels > 0);
}

#[test]
#[ignore]
fn real_distantlights() {
    let Some(m) = manager() else { return };
    let list: Vec<_> = m
        .iter_entries()
        .filter(|e| {
            let n = e.name().to_ascii_lowercase();
            !e.entry().is_directory() && n.starts_with("distantlights") && n.ends_with(".dat")
        })
        .collect();
    let (mut ok, mut fail, mut nodes) = (0, 0, 0);
    for e in &list {
        let Ok(data) = e.extract_file() else { continue };
        let hd = e.name().to_ascii_lowercase().contains("_hd");
        match cw_formats::distantlights::DistantLightsFile::from_bytes(&data, hd) {
            Ok(f) => {
                ok += 1;
                nodes += f.nodes.len();
            }
            Err(err) => {
                fail += 1;
                eprintln!("distantlights FAIL {}: {err}", e.path());
            }
        }
    }
    eprintln!(
        "DISTANTLIGHTS total={} ok={ok} fail={fail} nodes={nodes}",
        list.len()
    );
    assert_eq!(fail, 0);
}
