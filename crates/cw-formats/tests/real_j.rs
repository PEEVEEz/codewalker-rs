//! Real game data checks for audio / tool formats (`GTA_FOLDER`, run with `--ignored`).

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
fn real_all() {
    let Some(m) = manager() else { return };

    // AWC
    let list: Vec<_> = entries_with_ext(&m, ".awc")
        .into_iter()
        .enumerate()
        .filter(|(i, e)| i % 4 == 0 && e.entry().get_file_size() < 30_000_000)
        .map(|(_, e)| e)
        .collect();
    let (mut ok, mut fail, mut streams, mut playable, mut multi, mut enc) = (0, 0, 0, 0, 0, 0);
    for e in &list {
        let Ok(data) = e.extract_file() else { continue };
        match cw_formats::awc::AwcFile::from_bytes(&data, e.name()) {
            Ok(a) => {
                ok += 1;
                streams += a.streams.len();
                multi += a.multi_channel_source.is_some() as usize;
                enc += a.whole_file_encrypted as usize;
                for i in 0..a.streams.len() {
                    if a.is_playable(i) {
                        playable += 1;
                        let _ = a.pcm_samples(i);
                    }
                }
            }
            Err(err) => {
                fail += 1;
                if fail < 10 {
                    println!("AWC FAIL {}: {err}", e.path());
                }
            }
        }
    }
    println!(
        "AWC: {} files ok {ok} fail {fail} streams {streams} playable {playable} multichannel {multi} wholeenc {enc}",
        list.len()
    );
    assert!(ok > 0 && fail == 0);

    // REL
    let list = entries_with_ext(&m, ".rel");
    let (mut ok, mut fail, mut items, mut typed) = (0, 0, 0, 0);
    for e in &list {
        let Ok(data) = e.extract_file() else { continue };
        match cw_formats::rel::RelFile::from_bytes(&data, e.name()) {
            Ok(r) => {
                ok += 1;
                items += r.datas.len();
                typed += r
                    .datas
                    .iter()
                    .filter(|d| !matches!(d.item, cw_formats::rel::RelItem::Raw))
                    .count();
                let _ = r.to_xml();
            }
            Err(err) => {
                fail += 1;
                if fail < 10 {
                    println!("REL FAIL {}: {err}", e.path());
                }
            }
        }
    }
    println!(
        "REL: {} files ok {ok} fail {fail} items {items} typed {typed}",
        list.len()
    );
    assert!(ok > 0 && fail == 0);

    // FXC
    let list = entries_with_ext(&m, ".fxc");
    let (mut ok, mut fail, mut shaders, mut techs) = (0, 0, 0, 0);
    for e in &list {
        let Ok(data) = e.extract_file() else { continue };
        match cw_formats::fxc::FxcFile::from_bytes(&data, e.name()) {
            Ok(f) => {
                ok += 1;
                shaders += f.shaders().count();
                techs += f.techniques.len();
            }
            Err(err) => {
                fail += 1;
                if fail < 10 {
                    println!("FXC FAIL {}: {err}", e.path());
                }
            }
        }
    }
    println!(
        "FXC: {} files ok {ok} fail {fail} shaders {shaders} techniques {techs}",
        list.len()
    );

    // YVR / YWR
    for (ext, is_yvr) in [(".yvr", true), (".ywr", false)] {
        let list = entries_with_ext(&m, ext);
        let (mut ok, mut fail, mut n) = (0, 0, 0);
        for e in &list {
            let Ok(res) = e.extract_resource() else {
                continue;
            };
            let r = if is_yvr {
                cw_formats::yvr::YvrFile::from_resource(&res).map(|y| y.entries.len())
            } else {
                cw_formats::ywr::YwrFile::from_resource(&res).map(|y| y.entries.len())
            };
            match r {
                Ok(c) => {
                    ok += 1;
                    n += c;
                }
                Err(err) => {
                    fail += 1;
                    if fail < 5 {
                        println!("{ext} FAIL {}: {err}", e.path());
                    }
                }
            }
        }
        println!(
            "{ext}: {} files ok {ok} fail {fail} entries {n}",
            list.len()
        );
    }
}
