//! Real game data: a clip of `move_m@generic.ycd` on the `player_zero` skeleton skins a real ped
//! mesh. Run: `cargo test -p cw-resource --release --test pose_real -- --ignored --nocapture`.

use std::path::PathBuf;

use cw_resource::clip::ClipDictionary;
use cw_resource::drawable::{DrawableBase, DrawableDictionary};
use cw_resource::frag::FragType;
use cw_resource::pose::SkeletonPose;
use cw_rpf::{RpfManager, RpfManagerOptions};
use glam::{Mat4, Vec3};

fn manager() -> Option<RpfManager> {
    let folder = PathBuf::from(
        std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string()),
    );
    let cache = PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
        .join("codewalker-rs")
        .join("keys.bin");
    let keys = cw_crypto::GtaKeys::load_for_game(&folder, false, Some(&cache)).ok()?;
    cw_crypto::set_global_arc(keys.clone());
    let opts = RpfManagerOptions {
        keys: Some(keys),
        key_cache: Some(cache),
        ..Default::default()
    };
    RpfManager::init(&folder, &opts).ok()
}

fn bounds(it: impl Iterator<Item = Vec3>) -> (Vec3, Vec3) {
    it.fold(
        (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
        |(a, b), p| (a.min(p), b.max(p)),
    )
}

#[test]
#[ignore = "needs the game"]
fn real_clip_on_real_ped() {
    let Some(mgr) = manager() else { return };
    let get = |p: &str| mgr.get_resource(p).expect(p).expect(p);
    let yft = FragType::from_resource(&get(
        r"x64v.rpf\models\cdimages\streamedpeds_players.rpf\player_zero.yft",
    ))
    .unwrap();
    let skel = yft
        .all_drawables()
        .into_iter()
        .find_map(|(_, d)| d.base.skeleton.clone())
        .expect("skeleton");
    println!("skeleton {} bones", skel.bones.len());
    let ydd = DrawableDictionary::from_resource(&get(
        r"x64v.rpf\models\cdimages\streamedpeds_players.rpf\player_zero\uppr_000_u.ydd",
    ))
    .unwrap();
    let base: &DrawableBase = &ydd.iter().next().unwrap().1.base;
    let geoms: Vec<_> = base
        .models_for_lod(cw_resource::drawable::Lod::High)
        .iter()
        .flat_map(|m| m.geometries.iter())
        .map(|g| (g.decode_mesh().unwrap(), g.bone_ids.clone()))
        .filter(|(m, _)| m.is_skinned())
        .collect();
    assert!(!geoms.is_empty());
    let dict = ClipDictionary::from_resource(&get(
        r"x64c.rpf\anim\ingame\clip_move_.rpf\move_m@generic.ycd",
    ))
    .unwrap();
    let clip = dict
        .clips
        .iter()
        .filter_map(|c| c.clip.clone())
        .find(|c| c.name.contains("walk"))
        .or_else(|| dict.clips.iter().find_map(|c| c.clip.clone()))
        .unwrap();
    println!("clip {} dur {}", clip.name, clip.duration());
    let skin = |pose: &SkeletonPose| -> Vec<Vec3> {
        let mut out = Vec::new();
        for (m, ids) in &geoms {
            let pal: Vec<Mat4> = if ids.len() == skel.bones.len() || ids.is_empty() {
                pose.skin().to_vec()
            } else {
                pose.geometry_palette(ids)
            };
            for i in 0..m.positions.len() {
                let (mut acc, mut ws) = (Vec3::ZERO, 0.0);
                for k in 0..4 {
                    let w = m.blend_weights[i][k];
                    if w > 0.0
                        && let Some(mat) = pal.get(m.blend_indices[i][k] as usize)
                    {
                        acc += w * mat.transform_point3(m.positions[i]);
                        ws += w;
                    }
                }
                out.push(if ws > 0.0 { acc / ws } else { m.positions[i] });
            }
        }
        out
    };
    let mut pose = SkeletonPose::new(&skel);
    let (b0, b1) = bounds(skin(&pose).into_iter());
    println!("bind {b0:?} {b1:?}");
    let dur = clip.duration().max(0.1) as f64;
    let mut shift = 0.0f32;
    for s in 0..8 {
        let t = dur * s as f64 / 8.0;
        pose.evaluate(&clip, t, None);
        assert!(
            pose.skin()
                .iter()
                .chain(pose.abs())
                .all(|m| m.to_cols_array().iter().all(|f| f.is_finite()))
        );
        let (a, b) = bounds(skin(&pose).into_iter());
        println!("t={t:.2} {a:?} {b:?}");
        let sz = b - a;
        assert!(sz.max_element() < 4.0 && sz.min_element() > 0.01, "{sz:?}");
        shift = shift
            .max((a - b0).abs().max_element())
            .max((b - b1).abs().max_element());
    }
    println!("max shift {shift}");
    assert!(shift > 0.01);
}
