//! Scenario entity override editing on real game files (`GTA_FOLDER`, run with `--ignored`).

use cw_world::scenarios::{ScenarioYmt, load_manifest};

fn rpf() -> Option<cw_rpf::RpfManager> {
    let folder = std::env::var("GTA_FOLDER").ok()?;
    let cache = std::env::var_os("APPDATA").map(|a| {
        std::path::PathBuf::from(a)
            .join("codewalker-rs")
            .join("keys.bin")
    });
    cw_crypto::GtaKeys::load_for_game(&folder, false, cache.as_deref()).ok()?;
    let opts = cw_rpf::manager::RpfManagerOptions::default();
    cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).ok()
}

/// Every region with entity overrides parses into typed overrides that survive a save, and an
/// edited override round-trips through the meta writer.
#[test]
#[ignore = "needs GTA_FOLDER"]
fn real_entity_overrides_round_trip() {
    let Some(rpf) = rpf() else {
        eprintln!("GTA_FOLDER not set");
        return;
    };
    let defs = load_manifest(&rpf);
    assert!(!defs.is_empty());
    let (mut regions, mut total_over, mut total_pts) = (0, 0, 0);
    let mut edited_one = false;
    for d in &defs {
        let file = format!("{}.ymt", d.name);
        let path = file.replace("platform:", "x64a.rpf").replace('/', "\\");
        let Some(e) = rpf.find_entry(&path) else {
            continue;
        };
        let Ok(bytes) = e.extract_raw() else { continue };
        let Ok(mut ymt) = ScenarioYmt::from_bytes(&bytes) else {
            continue;
        };
        if ymt.entity_overrides.is_empty() {
            continue;
        }
        regions += 1;
        let before = ymt.entity_overrides.clone();
        total_over += before.len();
        total_pts += before.iter().map(|o| o.points.len()).sum::<usize>();
        // unchanged save keeps the overrides
        let saved = ymt.to_bytes().expect("save");
        let back = ScenarioYmt::from_bytes(&saved).expect("reparse");
        assert_eq!(back.entity_overrides.len(), before.len(), "{path}");
        for (a, b) in back.entity_overrides.iter().zip(&before) {
            assert_eq!(a.points.len(), b.points.len(), "{path}");
            assert_eq!(a.position, b.position, "{path}");
            assert_eq!(a.may_not_always_exist, b.may_not_always_exist, "{path}");
            for (pa, pb) in a.points.iter().zip(&b.points) {
                assert_eq!(pa.radius, pb.radius, "{path}");
                assert_eq!(pa.start, pb.start, "{path}");
                assert_eq!(pa.end, pb.end, "{path}");
                assert_eq!(pa.flags, pb.flags, "{path}");
                assert_eq!(pa.available_in_mp_sp, pb.available_in_mp_sp, "{path}");
            }
        }
        if !edited_one {
            edited_one = true;
            // edit: new type, a changed point, a new point, a new override
            ymt.entity_overrides[0].entity_type = "prop_hobo_seat_01".into();
            ymt.entity_overrides[0].may_not_always_exist = true;
            if let Some(p) = ymt.entity_overrides[0].points.first_mut() {
                p.radius = 99.5;
                p.end = 7;
            }
            let np = ymt.entity_overrides[0].points[0].clone();
            ymt.entity_overrides[0].points.push(np);
            let mut ne = ymt.entity_overrides[0].clone();
            ne.position.x += 1.0;
            ymt.entity_overrides.push(ne);
            let saved = ymt.to_bytes().expect("save edited");
            if let Ok(dir) = std::env::var("CW_TEST_OUT") {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(
                    std::path::Path::new(&dir).join("s3_entity_override.ymt"),
                    &saved,
                );
            }
            let back = ScenarioYmt::from_bytes(&saved).expect("reparse edited");
            assert_eq!(back.entity_overrides.len(), before.len() + 1);
            let e0 = &back.entity_overrides[0];
            assert_eq!(e0.entity_type, "prop_hobo_seat_01");
            assert!(e0.may_not_always_exist);
            assert_eq!(e0.points.len(), before[0].points.len() + 1);
            assert_eq!(e0.points[0].radius, 99.5);
            assert_eq!(e0.points[0].end, 7);
            assert_eq!(
                back.entity_overrides[before.len()].position.x,
                before[0].position.x + 1.0
            );
            // everything else in the file is untouched
            assert_eq!(back.points.len(), ymt.points.len());
            assert_eq!(back.nodes.len(), ymt.nodes.len());
        }
    }
    println!(
        "{regions} regions, {total_over} overrides, {total_pts} override points round-tripped"
    );
    assert!(regions > 0 && edited_one);
}
