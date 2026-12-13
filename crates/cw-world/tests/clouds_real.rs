//! Cloud hat drawables on a real GTA V installation (`GTA_FOLDER`). Run with
//! `cargo test --release -p cw-world --test clouds_real -- --ignored --nocapture`.

use std::sync::Arc;

use cw_world::clouds::Clouds;
use cw_world::{CacheOptions, GameFileCache, LoadState};

#[test]
#[ignore = "needs GTA_FOLDER"]
fn real_cloud_drawables() {
    let Ok(folder) = std::env::var("GTA_FOLDER") else {
        eprintln!("GTA_FOLDER not set");
        return;
    };
    cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
    let opts = cw_rpf::manager::RpfManagerOptions::default();
    let rpf = Arc::new(
        cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf init"),
    );
    let clouds = Clouds::load(&rpf, true).expect("clouds");
    let cache = Arc::new(GameFileCache::new(rpf, CacheOptions::default()));
    cache.init(|_| {});
    for f in &clouds.hat_manager.cloud_hat_frags {
        println!(
            "frag {:?} scale {:?} pos {:?} layers {:?}",
            f.name,
            f.scale,
            f.position,
            f.layers
                .iter()
                .map(|l| (&l.filename, l.height_trigger))
                .collect::<Vec<_>>()
        );
    }
    let frag = clouds
        .hat_manager
        .cloud_hat_frags
        .iter()
        .find(|f| f.name.to_lowercase().contains("contrail"))
        .or(clouds.hat_manager.cloud_hat_frags.first())
        .expect("a frag");
    println!(
        "contrails scale {:?} pos {:?} layers {}",
        frag.scale,
        frag.position,
        frag.layers.len()
    );
    println!(
        "uv_velocity {:?} anim_mode {:?} show {:?} ang {:?} blend {:?} anim {}",
        frag.uv_velocity,
        frag.anim_mode,
        frag.show_layer,
        frag.angular_velocity,
        frag.anim_blend_weights,
        frag.enable_animations
    );
    for l in &frag.layers {
        let h = cw_core::joaat_lower(&l.filename);
        let Some(arch) = cache.archetype(h) else {
            println!("  {}: no archetype", l.filename);
            continue;
        };
        let mut dr = None;
        for _ in 0..200 {
            cache.begin_frame();
            match cache.try_get_drawable(&arch) {
                LoadState::Loaded(d) => {
                    dr = Some(d);
                    break;
                }
                LoadState::Pending => std::thread::sleep(std::time::Duration::from_millis(20)),
                _ => break,
            }
        }
        let Some(dr) = dr else {
            println!("  {}: no drawable", l.filename);
            continue;
        };
        let base = dr.base().unwrap();
        println!(
            "  {} height_trigger {} txd {:#x}",
            l.filename,
            l.height_trigger,
            arch.texture_dict()
        );
        let group = base.shader_group.as_ref();
        println!(
            "    embedded txd: {}",
            group
                .map(|g| g.texture_dictionary.is_some())
                .unwrap_or(false)
        );
        for m in base.all_models() {
            for g in &m.geometries {
                let mesh = g.decode_mesh().unwrap();
                let sh = base.shader_for(g);
                println!(
                    "    geom verts {} tris {} colours0 {} uv0 {} shader {:?}",
                    mesh.positions.len(),
                    mesh.indices.len() / 3,
                    mesh.colours0.len(),
                    mesh.texcoords[0].len(),
                    sh.map(|s| s.name_string())
                );
                if let Some(s) = sh {
                    for (n, t) in s.parameters_list.textures() {
                        println!("      tex param {:?} -> {:?}", n, t.name);
                    }
                }
                let bb = mesh
                    .positions
                    .iter()
                    .fold((glam::Vec3::splat(1e9), glam::Vec3::splat(-1e9)), |a, p| {
                        (a.0.min(*p), a.1.max(*p))
                    });
                println!(
                    "      bbox {:?} {:?} colour sample {:?}",
                    bb.0,
                    bb.1,
                    mesh.colours0.iter().take(3).collect::<Vec<_>>()
                );
            }
        }
    }
}
