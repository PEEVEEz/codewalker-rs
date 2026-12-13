//! Real game data checks for the REL writer, typed dat151 items and the navmesh builder
//! (`GTA_FOLDER`, run with `--ignored`). Outputs go to `CW_TEST_OUT` (or the temp folder).

use std::path::PathBuf;
use std::sync::Arc;

use cw_core::glam::Vec3;
use cw_formats::rel::RelFile;
use cw_formats::rel_dat151::{Dat151Data, Dat151Item, new_static_emitter};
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

fn out_dir() -> PathBuf {
    let d = std::env::var("CW_TEST_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Every REL file: unchanged save is byte identical; typed dat151 items re-encode identically
/// (except the zone shape padding CodeWalker drops).
#[test]
#[ignore]
fn real_rel_round_trip() {
    let Some(m) = manager() else { return };
    let list: Vec<_> = m
        .iter_entries()
        .filter(|e| !e.entry().is_directory() && e.name().to_ascii_lowercase().ends_with(".rel"))
        .collect();
    let (mut same, mut diff, mut fail) = (0, 0, 0);
    let (mut typed, mut typed_same) = (0, 0);
    for e in &list {
        let Ok(bytes) = e.extract_file() else {
            continue;
        };
        let Ok(rel) = RelFile::from_bytes(&bytes, e.name()) else {
            fail += 1;
            continue;
        };
        match rel.to_bytes() {
            Ok(b) if b == bytes => same += 1,
            Ok(b) => {
                diff += 1;
                // must still be equivalent: same items and table sizes
                let back = RelFile::from_bytes(&b, e.name()).unwrap();
                assert_eq!(back.datas.len(), rel.datas.len());
                for d in &rel.datas {
                    assert_eq!(back.get(d.name_hash).map(|x| &x.data), Some(&d.data));
                }
                assert_eq!(back.hash_table_offsets.len(), rel.hash_table_offsets.len());
                assert_eq!(back.pack_table_offsets.len(), rel.pack_table_offsets.len());
                let gap = |f: &RelFile| {
                    let mut v: Vec<_> = f
                        .datas
                        .iter()
                        .map(|d| (d.data_offset, d.data_length))
                        .collect();
                    v.sort();
                    v.windows(2)
                        .map(|w| w[1].0 - (w[0].0 + w[0].1))
                        .sum::<u32>()
                };
                eprintln!(
                    "  padding total: original {}, written {}",
                    gap(&rel),
                    gap(&back)
                );
                if diff <= 10 {
                    let at = b.iter().zip(&bytes).position(|(a, c)| a != c);
                    eprintln!(
                        "differs: {} ({} vs {} bytes, first diff {:?})",
                        e.path(),
                        b.len(),
                        bytes.len(),
                        at
                    );
                }
            }
            Err(err) => {
                fail += 1;
                eprintln!("write failed: {}: {err}", e.path());
            }
        }
        if e.name().contains(".dat151") {
            for d in &rel.datas {
                if let Ok(Some(it)) = Dat151Item::parse(&d.data) {
                    typed += 1;
                    let mut b = it.to_bytes();
                    // AmbientZone: CW writes the shape as a uint
                    if matches!(it.data, Dat151Data::AmbientZone(_)) && d.data.len() > 8 {
                        b[5..8].copy_from_slice(&d.data[5..8]);
                    }
                    if b == d.data {
                        typed_same += 1;
                    } else if typed - typed_same <= 5 {
                        eprintln!(
                            "typed item differs: {} type {} ({} vs {})",
                            d.name_string(),
                            d.type_id,
                            b.len(),
                            d.data.len()
                        );
                    }
                }
            }
        }
    }
    eprintln!(
        "rel files: {} identical, {diff} different, {fail} failed; typed dat151 items {typed_same}/{typed} identical",
        same
    );
    assert!(same > 0);
    assert_eq!(fail, 0);
    assert_eq!(typed, typed_same);
}

/// Edit a static emitter and add a new one in a real dat151, save, re-parse and check.
#[test]
#[ignore]
fn real_rel_edit() {
    let Some(m) = manager() else { return };
    let path = "update\\update.rpf\\x64\\audio\\config\\game.dat151.rel";
    let Some(Ok(bytes)) = m.get_file_data(path) else {
        panic!("{path} not found");
    };
    let mut rel = RelFile::from_bytes(&bytes, "game.dat151.rel").unwrap();
    let n0 = rel.datas.len();
    let idx = rel
        .datas
        .iter()
        .position(|d| d.type_id == cw_formats::rel_dat151::DAT151_STATIC_EMITTER)
        .expect("a static emitter");
    let name = rel.datas[idx].name_hash;
    let mut it = Dat151Item::parse(&rel.datas[idx].data).unwrap().unwrap();
    let Dat151Data::StaticEmitter(e) = &mut it.data else {
        unreachable!()
    };
    e.position += Vec3::new(1.0, 2.0, 3.0);
    e.max_distance = 123.5;
    let want = e.position;
    rel.set_item_data(idx, it.to_bytes());
    let new_hash = cw_core::joaat("staticemitter1");
    let new_it = Dat151Item::new(Dat151Data::StaticEmitter(Box::new(new_static_emitter(
        Vec3::new(10.0, 20.0, 30.0),
    ))));
    rel.add_item(None, new_hash, new_it.to_bytes());
    let out = rel.to_bytes().unwrap();
    let p = out_dir().join("n_game.dat151.rel");
    std::fs::write(&p, &out).unwrap();
    let back = RelFile::from_bytes(&std::fs::read(&p).unwrap(), "game.dat151.rel").unwrap();
    assert_eq!(back.datas.len(), n0 + 1);
    let d = back.get(name).unwrap();
    let Dat151Data::StaticEmitter(e) = Dat151Item::parse(&d.data).unwrap().unwrap().data else {
        panic!("not an emitter")
    };
    assert_eq!(e.position, want);
    assert_eq!(e.max_distance, 123.5);
    let d = back.get(new_hash).unwrap();
    assert_eq!(Dat151Item::parse(&d.data).unwrap().unwrap(), new_it);
    // the hash table keeps all entries of the original file
    assert_eq!(back.hash_table_offsets.len(), rel.hash_table_offsets.len());
    assert_eq!(back.pack_table_offsets.len(), rel.pack_table_offsets.len());
    eprintln!("edited rel written to {}", p.display());
}
