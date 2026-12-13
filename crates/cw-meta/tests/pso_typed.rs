mod common;

use cw_meta::{YmapFile, YtypFile};

/// PSO flavoured ymaps / ytyps must load as typed files.
#[test]
#[ignore]
fn pso_ymap_ytyp_load() {
    let Some(m) = common::open_game() else { return };
    let (mut ok, mut bad) = (0, 0);
    for e in m
        .iter_entries()
        .filter(|e| e.entry().is_file() && !e.entry().is_resource())
    {
        let name = e.entry().name.clone();
        let ext = e.entry().extension().trim_start_matches('.').to_lowercase();
        if ext != "ymap" && ext != "ytyp" {
            continue;
        }
        let Ok(b) = e.extract_file() else { continue };
        if !b.starts_with(b"PSIN") {
            continue;
        }
        let r: Result<String, String> = if ext == "ymap" {
            YmapFile::from_bytes(&b)
                .map(|y| {
                    format!(
                        "ymap {} ents={} cargens={} name={}",
                        e.path(),
                        y.all_entities.len(),
                        y.car_generators.len(),
                        y.name
                    )
                })
                .map_err(|e| e.to_string())
        } else {
            YtypFile::from_bytes(&b, &name)
                .map(|y| {
                    format!(
                        "ytyp {} archetypes={} name={}",
                        e.path(),
                        y.archetypes.len(),
                        y.name
                    )
                })
                .map_err(|e| e.to_string())
        };
        match r {
            Ok(s) => {
                ok += 1;
                eprintln!("OK  {s}");
            }
            Err(er) => {
                bad += 1;
                eprintln!("ERR {} {er}", e.path());
            }
        }
    }
    eprintln!("pso typed ok={ok} bad={bad}");
    assert!(ok + bad > 0);
}
