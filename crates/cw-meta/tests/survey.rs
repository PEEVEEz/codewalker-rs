mod common;

use std::collections::BTreeMap;

/// Survey the container format of every ymap / ytyp / ymt / meta file in the game.
#[test]
#[ignore]
fn survey_formats() {
    let Some(m) = common::open_game() else { return };
    let mut counts: BTreeMap<(String, &'static str), usize> = BTreeMap::new();
    let mut examples: BTreeMap<(String, &'static str), String> = BTreeMap::new();
    for e in m.iter_entries().filter(|e| e.entry().is_file()) {
        let ext = e.entry().extension().trim_start_matches('.').to_lowercase();
        if !matches!(
            ext.as_str(),
            "ymap" | "ytyp" | "ymt" | "ymf" | "meta" | "pso" | "rbf"
        ) {
            continue;
        }
        let kind = if e.entry().is_resource() {
            "rsc"
        } else {
            let Ok(b) = e.extract_file() else {
                *counts.entry((ext, "extract-fail")).or_default() += 1;
                continue;
            };
            if b.starts_with(b"PSIN") {
                "pso"
            } else if b.starts_with(b"RBF0") {
                "rbf"
            } else if b.starts_with(b"RSC7") {
                "rsc7-binary"
            } else if b.starts_with(&[0xEF, 0xBB, 0xBF]) || b.starts_with(b"<") {
                "xml"
            } else {
                "other"
            }
        };
        let k = (ext, kind);
        examples
            .entry(k.clone())
            .or_insert_with(|| e.path().to_string());
        *counts.entry(k).or_default() += 1;
    }
    for (k, v) in &counts {
        eprintln!(
            "{:>6} {:<8} {:<12} e.g. {}",
            v,
            k.0,
            k.1,
            examples.get(k).map(|s| s.as_str()).unwrap_or("")
        );
    }
}
