//! Real data probe of the sky inputs (`GTA_FOLDER`; run with `-- --ignored --nocapture`):
//! starfield / moon texture of `skydome.ytd` and the star / hdr values of the timecycle.

use std::sync::Arc;

use cw_world::timecycle::Timecycle;
use cw_world::weather::Weather;
use cw_world::{CacheOptions, GameFileCache, LoadState};

#[test]
#[ignore = "needs GTA_FOLDER"]
fn sky_inputs() {
    let Ok(folder) = std::env::var("GTA_FOLDER") else {
        return;
    };
    cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
    let opts = cw_rpf::manager::RpfManagerOptions::default();
    let rpf = Arc::new(
        cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf init"),
    );
    let mut tc = Timecycle::load(&rpf).expect("time.xml");
    let mut w = Weather::load(&rpf, true).expect("weather.xml");
    w.set_next_weather("EXTRASUNNY");
    w.current_weather_type = w.next_weather_type;
    for hour in [0.0, 3.0, 6.0, 9.0, 12.0, 15.0, 18.0, 21.0] {
        tc.set_time(hour);
        w.update(0.0, &tc);
        let v = &w.current_values;
        println!(
            "{hour:>4}h stars {} hdr {} moon_iten {}",
            v.sky_stars_iten, v.sky_hdr, v.sky_moon_iten
        );
    }
    let cache = Arc::new(GameFileCache::new(rpf, CacheOptions::default()));
    cache.init(|_| {});
    let LoadState::Loaded(d) = cache.load_ytd(cw_core::joaat_lower("skydome")) else {
        panic!("no skydome.ytd")
    };
    if let LoadState::Loaded(dd) = cache.load_ydd(2640562617) {
        for (k, dr) in dd.drawables.iter().enumerate() {
            for m in &dr.base.models.high {
                for g in &m.geometries {
                    let Ok(mesh) = g.decode_mesh() else { continue };
                    println!(
                        "skydome drawable {k}: {} verts, {} tris",
                        mesh.vertex_count(),
                        mesh.indices.len() / 3
                    );
                    let step = (mesh.vertex_count() / 40).max(1);
                    for i in (0..mesh.vertex_count()).step_by(step) {
                        let p = mesh.positions[i];
                        let n = p.normalize_or_zero();
                        let t0 = mesh.texcoords[0].get(i).copied().unwrap_or_default();
                        let t1 = mesh.texcoords[1].get(i).copied().unwrap_or_default();
                        println!(
                            "  p {:8.3} {:8.3} {:8.3} n {:6.3} {:6.3} {:6.3} t0 {:6.3} {:6.3} t1 {:6.3} {:6.3}",
                            p.x, p.y, p.z, n.x, n.y, n.z, t0.x, t0.y, t1.x, t1.y
                        );
                    }
                }
            }
        }
    }
    for t in &d.textures {
        println!(
            "texture {} {}x{} mips {} format {:?}",
            t.name, t.width, t.height, t.levels, t.format
        );
        if let Ok(dir) = std::env::var("CW_DUMP")
            && let Ok((w, h, px)) = cw_resource::dds::decode_rgba8(t, 0)
        {
            let file = std::fs::File::create(format!("{dir}/{}.rgba", t.name)).unwrap();
            use std::io::Write;
            let mut f = std::io::BufWriter::new(file);
            f.write_all(&w.to_le_bytes()).unwrap();
            f.write_all(&h.to_le_bytes()).unwrap();
            f.write_all(&px).unwrap();
        }
    }
}
