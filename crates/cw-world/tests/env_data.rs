//! Timecycle / weather / clouds on a real GTA V installation (`GTA_FOLDER`). Run with
//! `cargo test -p cw-world --test env_data -- --ignored --nocapture`.

use cw_world::clouds::Clouds;
use cw_world::timecycle::Timecycle;
use cw_world::weather::{GlobalLights, LightingOptions, Weather};

#[test]
#[ignore = "needs GTA_FOLDER"]
fn real_environment_data() {
    let Ok(folder) = std::env::var("GTA_FOLDER") else {
        eprintln!("GTA_FOLDER not set");
        return;
    };
    cw_crypto::GtaKeys::load_for_game(&folder, false, None).expect("keys");
    let opts = cw_rpf::manager::RpfManagerOptions::default();
    let rpf = cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).expect("rpf init");

    let mut tc = Timecycle::load(&rpf).expect("time.xml");
    println!(
        "timecycle: {} samples, regions {:?}, sun_roll {} moon_roll {}",
        tc.samples.len(),
        tc.regions,
        tc.sun_roll,
        tc.moon_roll
    );
    assert!(tc.samples.len() >= 10);

    let mut w = Weather::load(&rpf, true).expect("weather.xml");
    println!(
        "weather: {} gpu fx, {} types, {} cycles",
        w.weather_gpu_fx.len(),
        w.weather_types.len(),
        w.weather_cycles.len()
    );
    for t in &w.weather_types {
        let d = t.time_cycle_data.as_ref();
        println!(
            "  {:<12} regions {:?} entries {} clouds {}",
            t.name,
            d.map(|d| d
                .regions
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>()),
            d.and_then(|d| d.regions.first())
                .map(|r| r.data.len())
                .unwrap_or(0),
            t.cloud_settings_name
        );
        assert!(d.is_some(), "{} has no timecycle data", t.name);
    }
    assert!(w.weather_types.len() >= 10);
    // every keyframe array has one value per time sample (+1 wrap value)
    let t0 = &w.weather_types[0];
    let r = t0.get_region("GLOBAL").unwrap();
    for (n, e) in &r.data {
        assert_eq!(e.values.len(), tc.samples.len(), "{n}");
    }

    for hour in [0.0, 6.0, 12.0, 18.0, 22.0] {
        tc.set_time(hour);
        w.update(0.0, &tc);
        let v = &w.current_values;
        let l = GlobalLights::compute(&tc, &w, hour, &LightingOptions::default());
        println!(
            "{hour:>4}h sun {:?} zenith {:?} hdr {} sun_hdr {} lightdir {:?} col {:?} amb {:?}",
            l.sun_dir,
            v.sky_zenith_col,
            v.sky_hdr,
            v.sky_sun_hdr,
            l.light_dir,
            l.light_dir_colour,
            l.light_dir_amb_colour
        );
    }
    tc.set_time(12.0);
    w.set_next_weather("RAIN");
    w.update(1.0, &tc);
    assert_eq!(w.current_name(), "RAIN");

    let c = Clouds::load(&rpf, true).expect("clouds");
    println!(
        "clouds: {} hat frags, {} settings ({:?})",
        c.hat_manager.cloud_hat_frags.len(),
        c.settings_map.settings_map.len(),
        c.settings_map.settings_map.keys().collect::<Vec<_>>()
    );
    assert!(c.hat_manager.cloud_hat_frags.len() > 5);
    assert!(!c.settings_map.settings_map.is_empty());
}
