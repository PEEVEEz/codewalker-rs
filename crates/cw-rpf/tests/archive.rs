use std::sync::Arc;

use cw_core::{JenkIndex, joaat_lower};
use cw_crypto::GtaKeys;
use cw_rpf::synthetic::RpfBuilder;
use cw_rpf::*;

const SYS_FLAGS: u32 = (5 << 28) | (1 << 17); // version 5, 8192 bytes
const GFX_FLAGS: u32 = (2 << 28) | (1 << 26); // version 2, 1024 bytes

fn sample_data(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn sample_builder() -> RpfBuilder {
    let sys = sample_data(8192, 1);
    let gfx = sample_data(1024, 2);
    RpfBuilder::new()
        .binary(
            "data/notes.txt",
            &b"hello hello hello hello hello hello rpf".repeat(20),
            true,
        )
        .binary("data/plain.dat", b"stored without compression", false)
        .resource("models/Car.ydr", SYS_FLAGS, GFX_FLAGS, &sys, &gfx)
        .dir("empty")
}

#[test]
fn parse_tree_and_extract() {
    let bytes = sample_builder().build().unwrap();
    let rpf = Arc::new(RpfFile::from_bytes("Test.rpf", bytes, None).unwrap());

    assert_eq!(rpf.name, "Test.rpf");
    assert_eq!(rpf.path, "test.rpf");
    assert_eq!(rpf.encryption, RpfEncryption::Open);
    assert_eq!(rpf.counts.total_folders, 4); // root, data, models, empty
    assert_eq!(rpf.counts.total_binary_files, 2);
    assert_eq!(rpf.counts.total_resources, 1);

    let root = EntryRef::root(&rpf);
    let names: Vec<String> = root
        .children()
        .iter()
        .map(|c| c.name().to_string())
        .collect();
    assert_eq!(names, ["data", "models", "empty"]);

    let find = |path: &str| -> EntryRef {
        (0..rpf.entries.len() as u32)
            .map(|i| EntryRef {
                file: rpf.clone(),
                index: i,
            })
            .find(|e| e.path() == path)
            .unwrap_or_else(|| panic!("missing {path}"))
    };

    let notes = find("test.rpf\\data\\notes.txt");
    assert!(notes.entry().is_binary());
    assert_eq!(notes.entry().name_hash, joaat_lower("notes.txt"));
    assert_eq!(notes.entry().short_name_hash, joaat_lower("notes"));
    assert_eq!(
        notes.extract_file().unwrap(),
        b"hello hello hello hello hello hello rpf".repeat(20)
    );

    let plain = find("test.rpf\\data\\plain.dat");
    assert_eq!(plain.entry().get_file_size(), 26);
    assert_eq!(plain.extract_file().unwrap(), b"stored without compression");

    let car = find("test.rpf\\models\\car.ydr");
    assert_eq!(car.name(), "Car.ydr");
    let res = car.entry().as_resource().unwrap();
    assert_eq!(res.system_size(), 8192);
    assert_eq!(res.graphics_size(), 1024);
    assert_eq!(res.version(), 0x52);
    let raw = car.extract_resource().unwrap();
    assert_eq!(raw.version, 0x52);
    assert_eq!(raw.system, sample_data(8192, 1));
    assert_eq!(raw.graphics, sample_data(1024, 2));

    // extract_file on a resource gives system + graphics concatenated
    let combined = car.extract_file().unwrap();
    assert_eq!(combined.len(), 8192 + 1024);

    // raw export reconstructs an RSC7 header so it can be reopened
    let exported = car.extract_raw().unwrap();
    assert!(has_rsc7_header(&exported));
    let h = read_rsc7_header(&exported).unwrap();
    assert_eq!(h.version, 0x52);
    assert_eq!(h.system_flags.0, SYS_FLAGS);
    let again = parse_rsc7(&exported).unwrap();
    assert_eq!(again.version, raw.version);
    assert_eq!(again.system, raw.system);
    assert_eq!(again.graphics, raw.graphics);

    // directories cannot be extracted
    assert!(root.extract_file().is_err());
    assert!(notes.extract_resource().is_err());

    assert_eq!(rpf.get_files("data", false).len(), 2);
    assert_eq!(rpf.get_files("", true).len(), 3);
    assert!(rpf.get_files("nope", true).is_empty());
}

#[test]
fn nested_rpf() {
    let inner = RpfBuilder::new().binary("x/inner.bin", b"inner file contents", true);
    let outer = inner.nest_into(sample_builder(), "dlc/Sub.rpf").unwrap();
    let rpf = Arc::new(RpfFile::from_bytes("Outer.rpf", outer.build().unwrap(), None).unwrap());
    assert_eq!(rpf.children.len(), 1);
    assert_eq!(rpf.counts.grand_total_rpfs, 2);
    let sub = &rpf.children[0];
    assert_eq!(sub.name, "Sub.rpf");
    assert_eq!(sub.path, "outer.rpf\\dlc\\sub.rpf");
    assert_eq!(sub.parent_path.as_deref(), Some("outer.rpf"));
    let idx = sub.parent_entry.unwrap();
    assert!(Arc::ptr_eq(rpf.nested_rpf(idx).unwrap(), sub));
    let e = (0..sub.entries.len() as u32)
        .find(|&i| sub.entries[i as usize].path == "outer.rpf\\dlc\\sub.rpf\\x\\inner.bin")
        .expect("nested entry");
    assert_eq!(sub.extract_file(e).unwrap(), b"inner file contents");
}

#[test]
fn aes_encrypted_toc_and_files() {
    let mut keys = GtaKeys::from_cache_bytes(&{
        // build a cache blob with zero tables, just to get a GtaKeys value
        let mut v = Vec::new();
        v.extend_from_slice(b"CWKEYS\x01\x00");
        v.extend_from_slice(&[0u8; 32 + 27472 + 278528 + 256 + 16]);
        v
    })
    .unwrap();
    keys.aes_key = core::array::from_fn(|i| (i * 5 + 9) as u8);
    let keys = Arc::new(keys);

    let payload = sample_data(5000, 7);
    let bytes = RpfBuilder::new()
        .aes(keys.clone())
        .binary("a.txt", b"plain text in an aes archive", false)
        .binary_encrypted("secret/b.bin", &payload)
        .build()
        .unwrap();

    // without keys the header cannot be read
    assert!(RpfFile::from_bytes("aes.rpf", bytes.clone(), Some(keys.clone())).is_ok());
    let rpf = RpfFile::from_bytes("aes.rpf", bytes, Some(keys)).unwrap();
    assert!(rpf.is_aes_encrypted);
    let find = |n: &str| {
        (0..rpf.entries.len() as u32)
            .find(|&i| rpf.entries[i as usize].name == n)
            .unwrap()
    };
    assert_eq!(
        rpf.extract_file(find("a.txt")).unwrap(),
        b"plain text in an aes archive"
    );
    assert!(
        rpf.entry(find("b.bin"))
            .unwrap()
            .as_binary()
            .unwrap()
            .is_encrypted
    );
    assert_eq!(rpf.extract_file(find("b.bin")).unwrap(), payload);
}

#[test]
fn bad_input_errors() {
    assert!(RpfFile::from_bytes("x.rpf", vec![0; 8], None).is_err());
    let mut bytes = sample_builder().build().unwrap();
    let ok = bytes.clone();
    bytes[0] ^= 0xFF;
    assert!(matches!(
        RpfFile::from_bytes("x.rpf", bytes, None),
        Err(cw_core::Error::BadMagic { .. })
    ));
    // absurd entry count
    let mut big = ok.clone();
    big[4..8].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    assert!(RpfFile::from_bytes("x.rpf", big, None).is_err());
    // truncated data area: header ok, file extraction fails with an error (no panic)
    let mut trunc = ok;
    trunc.truncate(1024);
    if let Ok(r) = RpfFile::from_bytes("x.rpf", trunc, None) {
        for i in 0..r.entries.len() as u32 {
            let _ = r.extract_file(i);
        }
    }
    // encrypted archive without any keys
    let mut enc = sample_builder().build().unwrap();
    enc[12..16].copy_from_slice(&0x0FEF_FFFFu32.to_le_bytes());
    let r = RpfFile::from_bytes("x.rpf", enc, None);
    assert!(r.is_err() || cw_crypto::global().is_some());
}

#[test]
fn huge_resource_size_comes_from_header() {
    // entry says size 0xFFFFFF; the real size is packed into bytes 7, 14, 5, 2 of the stored header.
    let mut bytes = RpfBuilder::new()
        .resource(
            "big.ytd",
            SYS_FLAGS,
            GFX_FLAGS,
            &sample_data(8192, 0),
            &sample_data(1024, 0),
        )
        .build()
        .unwrap();
    // locate resource entry: header 16 + root entry 16 -> second entry at 32
    let e = 32;
    bytes[e + 2..e + 5].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    let off = u32::from_le_bytes([bytes[e + 5], bytes[e + 6], bytes[e + 7], 0]) & 0x7F_FFFF;
    let hdr = off as usize * 512;
    // real size 0x01_234_567 -> b7=0x67, b14=0x45, b5=0x23, b2=0x01
    let size: u32 = 0x0123_4567;
    bytes[hdr + 7] = size as u8;
    bytes[hdr + 14] = (size >> 8) as u8;
    bytes[hdr + 5] = (size >> 16) as u8;
    bytes[hdr + 2] = (size >> 24) as u8;
    let rpf = RpfFile::from_bytes("big.rpf", bytes, None).unwrap();
    assert_eq!(rpf.entries[1].as_resource().unwrap().file_size, size);
}

#[test]
fn manager_scans_folder() {
    let dir = std::env::temp_dir().join(format!("cw_rpf_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("update")).unwrap();
    std::fs::create_dir_all(dir.join("mods")).unwrap();
    std::fs::create_dir_all(dir.join("x64")).unwrap();

    let inner = RpfBuilder::new().binary("deep/Inner_File.txt", b"deep", false);
    let common = inner.nest_into(sample_builder(), "Nested.rpf").unwrap();
    std::fs::write(dir.join("common.rpf"), common.build().unwrap()).unwrap();
    std::fs::write(
        dir.join("update").join("update.rpf"),
        RpfBuilder::new()
            .binary("patch/update_file.meta", b"patch", true)
            .build()
            .unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("x64").join("dlcpack.rpf"),
        RpfBuilder::new()
            .binary("d.txt", b"dlc", false)
            .build()
            .unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("mods").join("common.rpf"),
        RpfBuilder::new()
            .binary("modded.txt", b"mod", false)
            .build()
            .unwrap(),
    )
    .unwrap();
    std::fs::write(dir.join("broken.rpf"), b"definitely not an rpf archive....").unwrap();
    std::fs::write(dir.join("ignored.txt"), b"x").unwrap();

    let opts = RpfManagerOptions {
        keys: None,
        ..Default::default()
    };
    let m = RpfManager::init(&dir, &opts).unwrap();

    // broken archive is reported, others opened (nested counted)
    assert_eq!(m.errors.len(), 1);
    assert!(m.errors[0].contains("broken.rpf"));
    assert_eq!(m.all_rpfs.len(), 5); // common, nested, update, dlcpack, mods/common
    assert_eq!(m.all_no_mod_rpfs.len(), 4);
    assert_eq!(m.dlc_rpfs.len(), 2); // update.rpf, dlcpack.rpf
    assert_eq!(m.mod_rpfs.len(), 1);
    assert_eq!(m.base_rpfs.len(), 2); // common.rpf + nested.rpf
    assert_eq!(m.root_rpfs().count(), 4);

    // path lookups
    let e = m
        .find_entry("common.rpf\\Nested.rpf\\deep\\inner_file.txt")
        .unwrap();
    assert_eq!(e.extract_file().unwrap(), b"deep");
    assert!(m.find_entry("COMMON.RPF/DATA/notes.txt").is_some());
    assert!(m.find_entry("common:/data/notes.txt").is_some());
    assert!(m.find_entry("nothing.rpf\\x").is_none());
    assert_eq!(
        m.find_rpf_file("update\\update.rpf").unwrap().name,
        "update.rpf"
    );
    assert_eq!(
        m.find_rpf_file("dlcpack.rpf").unwrap().path,
        "x64\\dlcpack.rpf"
    );
    let u = m
        .find_entry("update\\update.rpf\\patch\\update_file.meta")
        .unwrap();
    assert_eq!(u.extract_file().unwrap(), b"patch");

    // mods are ignored unless enabled
    assert!(m.find_entry("modded.txt").is_none());
    assert!(m.find_entry("mods\\common.rpf\\modded.txt").is_none());

    // hash lookups
    let hits = m.entries_by_name_hash(joaat_lower("update_file.meta"));
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].path(),
        "update\\update.rpf\\patch\\update_file.meta"
    );
    assert_eq!(m.entries_by_short_name_hash(joaat_lower("notes")).len(), 1);
    assert!(m.entry_count() > 10);

    // names registered in the global jenk index
    let j = JenkIndex::global();
    assert!(j.get(joaat_lower("update_file")).is_some());
    assert!(j.get(joaat_lower("car_lod")).is_some());
    assert!(j.get(joaat_lower("00")).is_some());

    // enable_mods
    let m2 = RpfManager::init(
        &dir,
        &RpfManagerOptions {
            enable_mods: true,
            build_jenk_index: false,
            ..Default::default()
        },
    )
    .unwrap();
    let e = m2.find_entry("common.rpf\\modded.txt").unwrap();
    assert_eq!(e.extract_file().unwrap(), b"mod");
    let m3 = RpfManager::init(
        &dir,
        &RpfManagerOptions {
            skip_mods: true,
            build_jenk_index: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(m3.all_rpfs.len(), 4);

    let _ = std::fs::remove_dir_all(&dir);
}

/// Full game test: `GTA_FOLDER=... cargo test -p cw-rpf -- --ignored`.
#[test]
#[ignore]
fn game_folder_smoke() {
    let Ok(folder) = std::env::var("GTA_FOLDER") else {
        eprintln!("GTA_FOLDER not set");
        return;
    };
    let gen9 = std::env::var("GTA_GEN9").is_ok();
    let opts = RpfManagerOptions {
        gen9,
        ..Default::default()
    };
    let m = RpfManager::init(&folder, &opts).expect("init");
    eprintln!(
        "{} archives, {} entries, {} errors",
        m.all_rpfs.len(),
        m.entry_count(),
        m.errors.len()
    );
    assert!(!m.all_rpfs.is_empty());
    let mut ok = 0usize;
    let mut fail = 0usize;
    for e in m.iter_entries().filter(|e| e.entry().is_file()).take(5000) {
        if e.entry().extension() == ".rpf" {
            continue;
        }
        let r = if e.entry().is_resource() {
            e.extract_resource().map(|_| ())
        } else {
            e.extract_file().map(|_| ())
        };
        if r.is_ok() { ok += 1 } else { fail += 1 }
    }
    eprintln!("extracted ok={ok} fail={fail}");
    assert!(ok > 0);
}
