//! Scenario region editing on real game files (`GTA_FOLDER`, run with `--ignored`). Outputs go
//! to `CW_TEST_OUT` (or the temp folder).

use std::path::PathBuf;

use cw_core::glam::Vec3;
use cw_world::scenarios::{ScenarioRegion, ScenarioRegionDef, ScenarioYmt, YmtScenarioPoint};

fn rpf() -> Option<cw_rpf::RpfManager> {
    let folder = std::env::var("GTA_FOLDER").ok()?;
    cw_crypto::GtaKeys::load_for_game(&folder, false, None).ok()?;
    let opts = cw_rpf::manager::RpfManagerOptions::default();
    cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).ok()
}

fn out_dir() -> PathBuf {
    let d = std::env::var("CW_TEST_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let _ = std::fs::create_dir_all(&d);
    d
}

fn region(bytes: &[u8]) -> ScenarioRegion {
    let xml = cw_world::scenarios::meta_file_to_xml(bytes).expect("xml");
    ScenarioRegion::from_xml(ScenarioRegionDef::default(), &xml).expect("region")
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn real_scenario_edit_round_trip() {
    let Some(rpf) = rpf() else {
        eprintln!("GTA_FOLDER not set");
        return;
    };
    let path = "x64a.rpf\\levels\\gta5\\scenario\\lighthouse.ymt";
    let e = rpf.find_entry(path).expect("lighthouse.ymt");
    let bytes = e.extract_raw().expect("extract");
    let orig = region(&bytes);

    // unchanged save keeps every point, node, edge, chain and cluster
    let mut ymt = ScenarioYmt::from_bytes(&bytes).expect("parse");
    let n_points = ymt.points.len();
    let saved = ymt.to_bytes().expect("save");
    let back = region(&saved);
    assert_eq!(back.points.len(), orig.points.len());
    assert_eq!(back.nodes.len(), orig.nodes.len());
    assert_eq!(back.edges.len(), orig.edges.len());
    assert_eq!(back.chains, orig.chains);
    assert_eq!(back.clusters.len(), orig.clusters.len());
    assert_eq!(back.entity_override_count, orig.entity_override_count);
    let key = |p: &cw_world::scenarios::ScenarioPoint| {
        (
            p.position.x.to_bits(),
            p.position.y.to_bits(),
            p.position.z.to_bits(),
            p.type_hash,
            p.flags.clone(),
            p.time_till_ped_leaves,
        )
    };
    let mut a: Vec<_> = orig.points.iter().map(key).collect();
    let mut b: Vec<_> = back.points.iter().map(key).collect();
    a.sort();
    b.sort();
    assert_eq!(a, b);
    // the saved file parses to the same editable model
    let mut again = ScenarioYmt::from_bytes(&saved).expect("reparse");
    assert_eq!(again.points, ymt.points);
    assert_eq!(again.nodes, ymt.nodes);
    assert_eq!(again.clusters, ymt.clusters);
    assert_eq!(again.to_bytes().unwrap(), saved);

    // edit: move a point, change its type to a new name, add a point and a chain node
    let moved = ymt.points[3].position + Vec3::new(5.0, -2.0, 1.0);
    ymt.points[3].position = moved;
    ymt.points[3].time_till_ped_leaves = 77;
    let tid =
        cw_world::scenarios::YmtLookUps::ensure(&mut ymt.lookups.type_names, "WORLD_HUMAN_SMOKING");
    ymt.points[3].type_id = tid;
    let mut np = YmtScenarioPoint::new_at(Vec3::new(2800.0, 5000.0, 40.0));
    np.flags = "NoSpawn".into();
    ymt.points.push(np);
    let mut node = ymt.nodes[0].clone();
    node.position = Vec3::new(2801.0, 5001.0, 41.0);
    ymt.nodes.push(node);
    let out = ymt.to_bytes().expect("save edited");
    let p = out_dir().join("n_lighthouse.ymt");
    std::fs::write(&p, &out).unwrap();
    let edited = region(&std::fs::read(&p).unwrap());
    assert_eq!(edited.points.len(), orig.points.len() + 1);
    assert_eq!(edited.nodes.len(), orig.nodes.len() + 1);
    let mp = edited
        .points
        .iter()
        .find(|p| (p.position - moved).length() < 1e-3)
        .expect("moved point");
    assert_eq!(mp.time_till_ped_leaves, 77);
    assert_eq!(
        mp.type_hash,
        cw_core::hash::joaat_lower("world_human_smoking")
    );
    assert!(
        edited
            .points
            .iter()
            .any(
                |p| (p.position - Vec3::new(2800.0, 5000.0, 40.0)).length() < 1e-3
                    && p.flags == "NoSpawn"
            )
    );
    let re = ScenarioYmt::from_bytes(&out).unwrap();
    assert_eq!(re.points.len(), n_points + 1);
    eprintln!("edited scenario written to {}", p.display());
}
