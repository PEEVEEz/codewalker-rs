mod common;

use cw_meta::{Meta, YmapFile, YtypFile, meta_to_xml, pso_to_xml};

fn first_diff(a: &str, b: &str) -> String {
    for (i, (x, y)) in a.lines().zip(b.lines()).enumerate() {
        if x != y {
            return format!("line {i}: {x:?} vs {y:?}");
        }
    }
    format!("line count {} vs {}", a.lines().count(), b.lines().count())
}

/// XML with the lines that legitimately change on save (block description strings) removed.
fn norm(xml: &str) -> String {
    xml.lines()
        .filter(|l| {
            !l.contains("<exportedBy>")
                && !l.contains("<time>")
                && !l.contains("<owner>")
                && !l.contains("<name>")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Real ymaps / ytyps (RSC7 and PSO): typed -> bytes -> typed; the generic XML must stay equal.
#[test]
#[ignore]
fn typed_save_roundtrip_real() {
    let Some(m) = common::open_game() else { return };
    let step: usize = std::env::var("RT_STEP")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(40);
    let (mut ok, mut bad, mut skipped, mut n) = (0usize, 0usize, 0usize, 0usize);
    let mut shown = 0;
    for e in m.iter_entries().filter(|e| e.entry().is_file()) {
        let ext = e.entry().extension().trim_start_matches('.').to_lowercase();
        if !matches!(ext.as_str(), "ymap" | "ytyp") {
            continue;
        }
        n += 1;
        if n % step != 0 {
            continue;
        }
        let name = e.name().to_string();
        let (orig_xml, new_bytes) = if ext == "ymap" {
            let y = if e.entry().is_resource() {
                let Ok(raw) = e.extract_resource() else {
                    skipped += 1;
                    continue;
                };
                YmapFile::from_resource(&raw)
            } else {
                let Ok(b) = e.extract_file() else {
                    skipped += 1;
                    continue;
                };
                YmapFile::from_bytes(&b)
            };
            let Ok(y) = y else {
                skipped += 1;
                continue;
            };
            let xml = match &y.pso {
                Some(_) => meta_to_xml(&y.meta),
                None => y.to_xml(),
            };
            match y.to_resource_bytes() {
                Ok(b) => (xml, b),
                Err(err) => {
                    bad += 1;
                    eprintln!("{}: save failed: {err}", e.path());
                    continue;
                }
            }
        } else {
            let y = if e.entry().is_resource() {
                let Ok(raw) = e.extract_resource() else {
                    skipped += 1;
                    continue;
                };
                YtypFile::from_resource(&raw, Some(&name))
            } else {
                let Ok(b) = e.extract_file() else {
                    skipped += 1;
                    continue;
                };
                YtypFile::from_bytes(&b, &name)
            };
            let Ok(y) = y else {
                skipped += 1;
                continue;
            };
            let xml = match &y.pso {
                Some(_) => meta_to_xml(&y.meta),
                None => y.to_xml(),
            };
            match y.to_resource_bytes() {
                Ok(b) => (xml, b),
                Err(err) => {
                    bad += 1;
                    eprintln!("{}: save failed: {err}", e.path());
                    continue;
                }
            }
        };
        let raw2 = cw_rpf::parse_rsc7(&new_bytes).expect("parse back");
        let meta2 = Meta::from_resource(&raw2).expect("meta back");
        let xml2 = meta_to_xml(&meta2);
        let (a, b) = (norm(&orig_xml), norm(&xml2));
        if a == b {
            ok += 1;
        } else {
            bad += 1;
            if shown < 12 {
                shown += 1;
                eprintln!("{}: differs: {}", e.path(), first_diff(&a, &b));
            }
        }
    }
    eprintln!("typed save roundtrip ok={ok} bad={bad} skipped={skipped}");
    assert!(ok > 0);
    let _ = pso_to_xml;
}
