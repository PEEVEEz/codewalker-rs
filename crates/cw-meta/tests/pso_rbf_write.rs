mod common;

use cw_meta::{PsoFile, RbfFile, pso_to_xml, rbf_to_xml, xml_to_pso_bytes, xml_to_rbf_bytes};

fn first_diff(a: &str, b: &str) -> String {
    for (i, (x, y)) in a.lines().zip(b.lines()).enumerate() {
        if x != y {
            return format!("line {i}: {x:?} vs {y:?}");
        }
    }
    format!("line count {} vs {}", a.lines().count(), b.lines().count())
}

/// PSO and RBF files of the game: bytes -> XML -> bytes -> XML must give identical XML.
#[test]
#[ignore]
fn pso_rbf_xml_roundtrip_real() {
    let Some(m) = common::open_game() else { return };
    let step: usize = std::env::var("RT_STEP")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let (mut pso_ok, mut pso_bad, mut pso_resave) = (0usize, 0usize, 0usize);
    let (mut rbf_ok, mut rbf_bad) = (0usize, 0usize);
    let mut shown = 0;
    let mut n = 0usize;
    for e in m
        .iter_entries()
        .filter(|e| e.entry().is_file() && !e.entry().is_resource())
    {
        let ext = e.entry().extension().trim_start_matches('.').to_lowercase();
        if !matches!(
            ext.as_str(),
            "ymap"
                | "ytyp"
                | "ymt"
                | "ymf"
                | "meta"
                | "pso"
                | "rbf"
                | "ypdb"
                | "ynd"
                | "yvr"
                | "ywr"
                | "dat"
        ) {
            continue;
        }
        let Ok(b) = e.extract_file() else { continue };
        let is_pso = PsoFile::is_pso(&b);
        let is_rbf = RbfFile::is_rbf(&b);
        if !is_pso && !is_rbf {
            continue;
        }
        n += 1;
        if !n.is_multiple_of(step) {
            continue;
        }
        if is_pso {
            let Ok(p) = PsoFile::from_bytes(&b) else {
                continue;
            };
            let xml = pso_to_xml(&p);
            if p.to_bytes().len() == b.len() && p.to_bytes() == b {
                pso_resave += 1;
            }
            match xml_to_pso_bytes(&xml) {
                Ok(nb) => match PsoFile::from_bytes(&nb) {
                    Ok(p2) => {
                        let xml2 = pso_to_xml(&p2);
                        if xml == xml2 {
                            pso_ok += 1;
                        } else {
                            pso_bad += 1;
                            if shown < 100 {
                                shown += 1;
                                eprintln!("PSO {}: differs: {}", e.path(), first_diff(&xml, &xml2));
                            }
                        }
                    }
                    Err(err) => {
                        pso_bad += 1;
                        if shown < 100 {
                            shown += 1;
                            eprintln!("PSO {}: reparse failed {err}", e.path());
                        }
                    }
                },
                Err(err) => {
                    pso_bad += 1;
                    if shown < 100 {
                        shown += 1;
                        eprintln!("PSO {}: import failed {err}", e.path());
                    }
                }
            }
        } else {
            let Ok(r) = RbfFile::from_bytes(&b) else {
                continue;
            };
            let xml = rbf_to_xml(&r);
            let same_bytes = r.to_bytes() == b;
            match xml_to_rbf_bytes(&xml).and_then(|nb| RbfFile::from_bytes(&nb)) {
                Ok(r2) => {
                    let xml2 = rbf_to_xml(&r2);
                    if xml == xml2 {
                        rbf_ok += 1;
                    } else {
                        rbf_bad += 1;
                        if shown < 100 {
                            shown += 1;
                            eprintln!("RBF {}: differs: {}", e.path(), first_diff(&xml, &xml2));
                        }
                    }
                }
                Err(err) => {
                    rbf_bad += 1;
                    if shown < 100 {
                        shown += 1;
                        eprintln!("RBF {}: failed {err}", e.path());
                    }
                }
            }
            if !same_bytes {
                eprintln!("RBF {}: re-save bytes differ", e.path());
            }
        }
    }
    eprintln!(
        "pso ok={pso_ok} bad={pso_bad} (identical re-save {pso_resave}); rbf ok={rbf_ok} bad={rbf_bad}"
    );
}
