//! Integration tests: the command logic against a synthetic RPF written to disk.

use std::path::{Path, PathBuf};

use cw_cli::archive::{descendants, extract_all, find_in, format_rows, ls, resolve_targets};
use cw_cli::ctx::{Ctx, Input, Session};
use cw_cli::pattern::Pattern;
use cw_cli::verify::verify_entries;
use cw_rpf::synthetic::RpfBuilder;
use cw_rpf::{EntryRef, RpfFile, build_rsc7, parse_rsc7};

const SYS_FLAGS: u32 = (5 << 28) | (1 << 17); // 8192 bytes
const GFX_FLAGS: u32 = (2 << 28) | (1 << 26); // 1024 bytes

fn data(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn write_sample(dir: &Path) -> PathBuf {
    let bytes = RpfBuilder::new()
        .binary("data/notes.txt", &b"hello rpf ".repeat(40), true)
        .binary("data/plain.dat", b"stored as is", false)
        .resource(
            "models/Car.ydr",
            SYS_FLAGS,
            GFX_FLAGS,
            &data(8192, 1),
            &data(1024, 2),
        )
        .resource(
            "models/Broken.ytd",
            SYS_FLAGS,
            GFX_FLAGS,
            &data(8192, 3),
            &data(1024, 4),
        )
        .dir("empty")
        .build()
        .unwrap();
    let p = dir.join("test.rpf");
    std::fs::write(&p, bytes).unwrap();
    p
}

fn session(dir: &Path) -> Session {
    Session::new(Ctx::new(None, false, Some(dir.join("no-keys.bin"))))
}

#[test]
fn ls_lists_and_recurses() {
    let tmp = tempfile::tempdir().unwrap();
    let rpf = write_sample(tmp.path());
    let mut s = session(tmp.path());

    let flat = ls(&mut s, rpf.to_str().unwrap(), false).unwrap();
    let names: Vec<_> = flat.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["data", "models", "empty"]);
    assert!(flat.rows.iter().all(|r| r.kind == "dir"));

    let rec = ls(&mut s, rpf.to_str().unwrap(), true).unwrap();
    let paths: Vec<_> = rec.rows.iter().map(|r| r.path.as_str()).collect();
    assert!(paths.contains(&"test.rpf\\data\\notes.txt"));
    assert!(paths.contains(&"test.rpf\\models\\car.ydr"));
    let car = rec.rows.iter().find(|r| r.name == "Car.ydr").unwrap();
    assert_eq!(car.kind, "res");
    assert_eq!(car.version, Some(0x52));
    assert_eq!(car.encryption, "-");
    let notes = rec.rows.iter().find(|r| r.name == "notes.txt").unwrap();
    assert_eq!(notes.kind, "bin");
    assert_eq!(notes.uncompressed, Some(400));

    let long = format_rows(&rec.rows, true, true);
    assert!(long.contains("res"));
    assert!(long.contains("test.rpf\\models\\car.ydr"));
    assert!(long.lines().count() == rec.rows.len());
}

#[test]
fn find_matches_globs_and_substrings() {
    let tmp = tempfile::tempdir().unwrap();
    let rpf = write_sample(tmp.path());
    let f = std::sync::Arc::new(RpfFile::open(&rpf, "test.rpf").unwrap());
    let all = descendants(&EntryRef::root(&f));
    assert_eq!(all.len(), 4);
    let ydr = find_in(all.iter().cloned(), &Pattern::new("*.ydr"));
    assert_eq!(ydr.len(), 1);
    let sub = find_in(all.iter().cloned(), &Pattern::new("note"));
    assert_eq!(sub.len(), 1);
    // directories are never returned
    assert!(
        find_in(all.iter().cloned(), &Pattern::new("data"))
            .iter()
            .all(|e| e.entry().is_file())
    );
}

#[test]
fn extract_writes_decoded_files() {
    let tmp = tempfile::tempdir().unwrap();
    let rpf = write_sample(tmp.path());
    let mut s = session(tmp.path());
    let targets = resolve_targets(&mut s, rpf.to_str().unwrap()).unwrap();
    assert_eq!(targets.len(), 4);

    for raw in [false, true] {
        let out = tmp.path().join(if raw { "raw" } else { "dec" });
        let st = extract_all(&targets, &out, raw, false);
        assert_eq!((st.ok, st.failed), (4, 0), "{:?}", st.errors);

        let notes = std::fs::read(out.join("test.rpf").join("data").join("notes.txt")).unwrap();
        assert_eq!(notes, b"hello rpf ".repeat(40));
        let plain = std::fs::read(out.join("test.rpf").join("data").join("plain.dat")).unwrap();
        assert_eq!(plain, b"stored as is");

        // resources come out as RSC7 files that parse back to the original pages
        let car = std::fs::read(out.join("test.rpf").join("models").join("Car.ydr")).unwrap();
        let res = parse_rsc7(&car).unwrap();
        assert_eq!(res.version, 0x52);
        assert_eq!(res.system, data(8192, 1));
        assert_eq!(res.graphics, data(1024, 2));
    }
}

#[test]
fn verify_counts_failures_without_aborting() {
    let tmp = tempfile::tempdir().unwrap();
    let rpf = write_sample(tmp.path());
    let f = std::sync::Arc::new(RpfFile::open(&rpf, "test.rpf").unwrap());
    let all = descendants(&EntryRef::root(&f));
    let types: Vec<String> = ["ytd", "ydr"].iter().map(|s| s.to_string()).collect();
    let rep = verify_entries(all.into_iter(), &types, false, false);
    // pseudo random data is not a valid ytd / ydr: both fail but nothing panics out of verify
    assert_eq!(rep.stats["ytd"].total(), 1);
    assert_eq!(rep.stats["ydr"].total(), 1);
    assert_eq!(rep.stats["ytd"].ok, 0);
    assert!(!rep.all_ok());
    let text = rep.format();
    assert!(text.contains("ytd"));
    assert!(text.contains("first errors for ytd"));
}

#[test]
fn loose_rsc7_input_is_detected() {
    let bytes = build_rsc7(13, SYS_FLAGS, GFX_FLAGS, &data(8192, 9), &data(1024, 9)).unwrap();
    let input = Input::from_bytes("thing.ytd", bytes).unwrap();
    assert_eq!(input.ext, "ytd");
    assert_eq!(input.resource().unwrap().version, 13);
    // garbage page data: describing fails cleanly with an error
    assert!(cw_cli::info::describe(&input).is_err());
    let plain = Input::from_bytes("a.txt", b"hello".to_vec()).unwrap();
    assert!(plain.resource().is_err());
    assert!(cw_cli::info::describe(&plain).unwrap().contains("5 bytes"));
}
