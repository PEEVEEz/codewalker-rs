//! Integration test on a tiny synthetic game folder built in memory.

use std::sync::Arc;

use cw_core::glam::Vec3;
use cw_rpf::synthetic::RpfBuilder;
use cw_rpf::{RpfFile, RpfManager};
use cw_world::{CacheOptions, GameFileCache, LoadState, VisibilityOptions, World};

const DLCLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<SMandatoryPacksData><Paths><Item>dlcpacks:/mydlc/</Item></Paths></SMandatoryPacksData>"#;

const SETUP: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<SSetupData>
  <deviceName>dlc_mydlc</deviceName>
  <datFile>content.xml</datFile>
  <nameHash>mydlc</nameHash>
  <order value="1" />
  <subPackCount value="0" />
</SSetupData>"#;

const CONTENT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<CDataFileMgr__ContentsOfDataFileXml>
  <disabledFiles /><includedXmlFiles /><dataFiles /><contentChangeSets />
</CDataFileMgr__ContentsOfDataFileXml>"#;

fn game() -> Arc<RpfManager> {
    let update_rpf = RpfBuilder::new()
        .binary("common/data/dlclist.xml", DLCLIST.as_bytes(), false)
        .binary(
            "setup2.xml",
            SETUP.replace("dlc_mydlc", "update").as_bytes(),
            false,
        )
        .binary("content.xml", CONTENT.as_bytes(), false);
    let dlc_rpf = RpfBuilder::new()
        .binary("setup2.xml", SETUP.as_bytes(), false)
        .binary("content.xml", CONTENT.as_bytes(), false);
    let outer = RpfBuilder::new();
    let outer = update_rpf.nest_into(outer, "update.rpf").unwrap();
    let outer = dlc_rpf
        .nest_into(outer, "x64/dlcpacks/mydlc/dlc.rpf")
        .unwrap();
    let file = RpfFile::from_bytes("update", outer.build().unwrap(), None).unwrap();
    Arc::new(RpfManager::from_rpfs(vec![Arc::new(file)], false, false))
}

#[test]
fn init_reads_dlc_list() {
    let cache = GameFileCache::new(game(), CacheOptions::default());
    let mut messages = Vec::new();
    let log = std::sync::Mutex::new(&mut messages);
    cache.init(|m| log.lock().unwrap().push(m.to_string()));
    assert!(!messages.is_empty());
    assert_eq!(cache.dlc_names(), vec!["mydlc".to_string()]);
    assert_eq!(cache.selected_dlc(), "mydlc");
    // no cache.dat in the fake game: reported as an error, not a panic
    assert!(!cache.index().errors.is_empty());
    assert!(matches!(cache.request_ydr(1234), LoadState::Missing));
    assert!(cache.archetype(1234).is_none());

    // switching the DLC level re-initialises
    cache.set_dlc_level(Some("mydlc".into()), true);
    assert_eq!(cache.selected_dlc(), "mydlc");
    cache.set_dlc_level(None, false);
    assert!(!cache.index().enable_dlc);
}

#[test]
fn empty_world() {
    let cache = Arc::new(GameFileCache::new(game(), CacheOptions::default()));
    cache.init(|_| {});
    cache.begin_frame();
    let mut world = World::new(cache.clone());
    world.update(Vec3::ZERO);
    assert!(world.loaded_ymaps().is_empty());
    assert!(
        world
            .visible_entities(Vec3::ZERO, &VisibilityOptions::default())
            .is_empty()
    );
    assert!(world.path_nodes_near(Vec3::ZERO, 1).is_empty());
}

#[test]
fn cache_is_send_sync() {
    fn check<T: Send + Sync>() {}
    check::<GameFileCache>();
    check::<World>();
    check::<cw_world::VisibleEntity>();
}
