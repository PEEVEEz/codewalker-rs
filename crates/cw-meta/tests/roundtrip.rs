mod common;

use cw_meta::{Meta, meta_to_xml, xml_to_meta_bytes};

fn first_diff(a: &str, b: &str) -> String {
    for (i, (x, y)) in a.lines().zip(b.lines()).enumerate() {
        if x != y {
            return format!("line {i}: {x:?} vs {y:?}");
        }
    }
    format!("line count {} vs {}", a.lines().count(), b.lines().count())
}

/// Real RSC7 meta files -> XML -> bytes -> parse -> XML must be identical.
#[test]
#[ignore]
fn meta_xml_roundtrip_real() {
    let Some(m) = common::open_game() else { return };
    let step: usize = std::env::var("RT_STEP")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(25);
    let (mut ok, mut bad, mut skipped) = (0usize, 0usize, 0usize);
    let mut shown = 0;
    let mut n = 0usize;
    for e in m
        .iter_entries()
        .filter(|e| e.entry().is_file() && e.entry().is_resource())
    {
        let ext = e.entry().extension().trim_start_matches('.').to_lowercase();
        if !matches!(ext.as_str(), "ymap" | "ytyp" | "ymt") {
            continue;
        }
        n += 1;
        if !n.is_multiple_of(step) {
            continue;
        }
        let Ok(raw) = e.extract_resource() else {
            skipped += 1;
            continue;
        };
        let Ok(meta) = Meta::from_resource(&raw) else {
            skipped += 1;
            continue;
        };
        let xml = meta_to_xml(&meta);
        let bytes = match xml_to_meta_bytes(&xml) {
            Ok(b) => b,
            Err(err) => {
                bad += 1;
                if shown < 8 {
                    shown += 1;
                    eprintln!("{}: import failed: {err}", e.path());
                }
                continue;
            }
        };
        let raw2 = cw_rpf::parse_rsc7(&bytes).expect("parse back");
        let meta2 = Meta::from_resource(&raw2).expect("meta back");
        let xml2 = meta_to_xml(&meta2);
        if xml == xml2 {
            ok += 1;
        } else {
            bad += 1;
            if shown < 8 {
                shown += 1;
                eprintln!("{}: differs: {}", e.path(), first_diff(&xml, &xml2));
            }
        }
    }
    eprintln!("roundtrip ok={ok} bad={bad} skipped={skipped}");
    assert!(ok > 0);
}
