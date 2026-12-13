//! Port of `CodeWalker.Core/World/Weather.cs`: weather types from `weather.xml`, their per
//! region timecycle keyframes (`w_*.xml`), blending between two weather types and the current
//! sky / light values. Also the sun and moon direction and global light colours that
//! `Renderer.UpdateGlobalLights` derives from them.

use std::collections::HashMap;

use cw_core::joaat_lower;
use cw_rpf::RpfManager;
use glam::{Quat, Vec3, Vec4};

use crate::timecycle::{Timecycle, attr_str, child, child_f32_attr, child_text, read_xml_file};

/// `weather.xml` location (without DLC).
pub const WEATHER_XML: &str = "common.rpf\\data\\levels\\gta5\\weather.xml";
/// `weather.xml` location (with DLC).
pub const WEATHER_XML_DLC: &str = "update\\update.rpf\\common\\data\\levels\\gta5\\weather.xml";

/// A weather particle effect definition (`WeatherGpuFx`).
#[derive(Clone, Debug, Default)]
pub struct WeatherGpuFx {
    /// `Name`.
    pub name: String,
    /// `SystemType`.
    pub system_type: String,
    /// `diffuseName`.
    pub diffuse_name: String,
    /// `distortionTexture`.
    pub distortion_texture: String,
    /// `diffuseSplashName`.
    pub diffuse_splash_name: String,
    /// `driveType`.
    pub drive_type: String,
    /// `windInfluence`.
    pub wind_influence: f32,
    /// `gravity`.
    pub gravity: f32,
    /// `emitterSettingsName`.
    pub emitter_settings_name: String,
    /// `renderSettingsName`.
    pub render_settings_name: String,
}

/// One keyframed value of a weather region: one value per timecycle sample.
#[derive(Clone, Debug, Default)]
pub struct WeatherCycleKeyframeDataEntry {
    /// Tag name, e.g. `sky_zenith_col_r`.
    pub name: String,
    /// One value per time sample (the last one repeats the first).
    pub values: Vec<f32>,
}

/// The keyframed values of one region (`GLOBAL`, `URBAN`).
#[derive(Clone, Debug, Default)]
pub struct WeatherCycleKeyframeRegion {
    /// Region name.
    pub name: String,
    /// Values by tag name.
    pub data: HashMap<String, WeatherCycleKeyframeDataEntry>,
}

impl WeatherCycleKeyframeRegion {
    /// `GetCurrentValue`: interpolate between the current and next timecycle sample;
    /// `curblend` is the weight of the current sample. Unknown names give 0.
    pub fn get_current_value(&self, name: &str, sample: usize, curblend: f32) -> f32 {
        let Some(e) = self.data.get(name) else {
            return 0.0;
        };
        if e.values.is_empty() {
            return 0.0;
        }
        let sample = sample.min(e.values.len() - 1);
        let nxt = if sample < e.values.len() - 1 {
            sample + 1
        } else {
            0
        };
        e.values[sample] * curblend + e.values[nxt] * (1.0 - curblend)
    }
}

/// `<cycle name="CLEAR" regions="2">` of a `w_*.xml` file.
#[derive(Clone, Debug, Default)]
pub struct WeatherCycleKeyframeData {
    /// Cycle name.
    pub name: String,
    /// Declared region count.
    pub region_count: i32,
    /// Regions in file order.
    pub regions: Vec<WeatherCycleKeyframeRegion>,
}

impl WeatherCycleKeyframeData {
    fn from_node(node: roxmltree::Node) -> Self {
        let mut d = WeatherCycleKeyframeData {
            name: attr_str(node, "name"),
            region_count: node
                .attribute("regions")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0),
            regions: Vec::new(),
        };
        for r in node.children().filter(|c| c.is_element()) {
            let mut region = WeatherCycleKeyframeRegion {
                name: attr_str(r, "name"),
                data: HashMap::new(),
            };
            for e in r.children().filter(|c| c.is_element()) {
                let name = e.tag_name().name().to_string();
                let text = e.text().unwrap_or("").trim();
                // like `Split(' ')` + TryParse: unparsable items (double spaces) become 0
                let values = text
                    .split(' ')
                    .map(|s| s.trim().parse::<f32>().unwrap_or(0.0))
                    .collect();
                region
                    .data
                    .insert(name.clone(), WeatherCycleKeyframeDataEntry { name, values });
            }
            // a later region with the same name replaces the earlier (Dictionary indexer)
            if let Some(old) = d.regions.iter_mut().find(|x| x.name == region.name) {
                *old = region;
            } else {
                d.regions.push(region);
            }
        }
        d
    }
}

/// A weather type (`<Item>` of `WeatherTypes`) with its timecycle data.
#[derive(Clone, Debug, Default)]
pub struct WeatherType {
    /// Name hash (lowercase joaat).
    pub name_hash: u32,
    /// `Name`, e.g. `EXTRASUNNY`.
    pub name: String,
    /// `Sun`.
    pub sun: f32,
    /// `Cloud`.
    pub cloud: f32,
    /// `WindMin`.
    pub wind_min: f32,
    /// `WindMax`.
    pub wind_max: f32,
    /// `Rain`.
    pub rain: f32,
    /// `Snow`.
    pub snow: f32,
    /// `SnowMist`.
    pub snow_mist: f32,
    /// `Fog`.
    pub fog: f32,
    /// `RippleBumpiness`.
    pub ripple_bumpiness: f32,
    /// `RippleMinBumpiness`.
    pub ripple_min_bumpiness: f32,
    /// `RippleMaxBumpiness`.
    pub ripple_max_bumpiness: f32,
    /// `RippleBumpinessWindScale`.
    pub ripple_bumpiness_wind_scale: f32,
    /// `RippleScale`.
    pub ripple_scale: f32,
    /// `RippleSpeed`.
    pub ripple_speed: f32,
    /// `RippleVelocityTransfer`.
    pub ripple_velocity_transfer: f32,
    /// `OceanBumpiness`.
    pub ocean_bumpiness: f32,
    /// `DeepOceanScale`.
    pub deep_ocean_scale: f32,
    /// `OceanNoiseMinAmplitude`.
    pub ocean_noise_min_amplitude: f32,
    /// `OceanWaveAmplitude`.
    pub ocean_wave_amplitude: f32,
    /// `ShoreWaveAmplitude`.
    pub shore_wave_amplitude: f32,
    /// `OceanWaveWindScale`.
    pub ocean_wave_wind_scale: f32,
    /// `ShoreWaveWindScale`.
    pub shore_wave_wind_scale: f32,
    /// `OceanWaveMinAmplitude`.
    pub ocean_wave_min_amplitude: f32,
    /// `ShoreWaveMinAmplitude`.
    pub shore_wave_min_amplitude: f32,
    /// `OceanWaveMaxAmplitude`.
    pub ocean_wave_max_amplitude: f32,
    /// `ShoreWaveMaxAmplitude`.
    pub shore_wave_max_amplitude: f32,
    /// `OceanFoamIntensity`.
    pub ocean_foam_intensity: f32,
    /// `OceanFoamScale`.
    pub ocean_foam_scale: f32,
    /// `RippleDisturb`.
    pub ripple_disturb: f32,
    /// `Lightning`.
    pub lightning: f32,
    /// `Sandstorm`.
    pub sandstorm: f32,
    /// `OldSettingName`.
    pub old_setting_name: String,
    /// `DropSettingName`.
    pub drop_setting_name: String,
    /// `MistSettingName`.
    pub mist_setting_name: String,
    /// `GroundSettingName`.
    pub ground_setting_name: String,
    /// `TimeCycleFilename`.
    pub time_cycle_filename: String,
    /// `CloudSettingsName` (key into the cloud keyframes settings map).
    pub cloud_settings_name: String,
    /// Keyframe data from the timecycle file.
    pub time_cycle_data: Option<WeatherCycleKeyframeData>,
}

impl WeatherType {
    fn from_node(rpf: &RpfManager, enable_dlc: bool, node: roxmltree::Node) -> Self {
        let f = |n: &str| child_f32_attr(node, n, "value");
        let name = child_text(node, "Name");
        let mut w = WeatherType {
            name_hash: joaat_lower(&name),
            sun: f("Sun"),
            cloud: f("Cloud"),
            wind_min: f("WindMin"),
            wind_max: f("WindMax"),
            rain: f("Rain"),
            snow: f("Snow"),
            snow_mist: f("SnowMist"),
            fog: f("Fog"),
            ripple_bumpiness: f("RippleBumpiness"),
            ripple_min_bumpiness: f("RippleMinBumpiness"),
            ripple_max_bumpiness: f("RippleMaxBumpiness"),
            ripple_bumpiness_wind_scale: f("RippleBumpinessWindScale"),
            ripple_scale: f("RippleScale"),
            ripple_speed: f("RippleSpeed"),
            ripple_velocity_transfer: f("RippleVelocityTransfer"),
            ocean_bumpiness: f("OceanBumpiness"),
            deep_ocean_scale: f("DeepOceanScale"),
            ocean_noise_min_amplitude: f("OceanNoiseMinAmplitude"),
            ocean_wave_amplitude: f("OceanWaveAmplitude"),
            shore_wave_amplitude: f("ShoreWaveAmplitude"),
            ocean_wave_wind_scale: f("OceanWaveWindScale"),
            shore_wave_wind_scale: f("ShoreWaveWindScale"),
            ocean_wave_min_amplitude: f("OceanWaveMinAmplitude"),
            shore_wave_min_amplitude: f("ShoreWaveMinAmplitude"),
            ocean_wave_max_amplitude: f("OceanWaveMaxAmplitude"),
            shore_wave_max_amplitude: f("ShoreWaveMaxAmplitude"),
            ocean_foam_intensity: f("OceanFoamIntensity"),
            ocean_foam_scale: f("OceanFoamScale"),
            ripple_disturb: f("RippleDisturb"),
            lightning: f("Lightning"),
            sandstorm: f("Sandstorm"),
            old_setting_name: child_text(node, "OldSettingName"),
            drop_setting_name: child_text(node, "DropSettingName"),
            mist_setting_name: child_text(node, "MistSettingName"),
            ground_setting_name: child_text(node, "GroundSettingName"),
            time_cycle_filename: child_text(node, "TimeCycleFilename"),
            cloud_settings_name: child_text(node, "CloudSettingsName"),
            name,
            ..Default::default()
        };
        if !w.time_cycle_filename.is_empty() {
            let lower = w.time_cycle_filename.to_lowercase();
            let mut xml = None;
            if enable_dlc {
                let p = lower.replace("common:", "update/update.rpf/common");
                xml = read_xml_file(rpf, &p);
            }
            if xml.is_none() {
                xml = read_xml_file(rpf, &lower);
            }
            if let Some(xml) = xml {
                match roxmltree::Document::parse(&xml) {
                    Ok(doc) => {
                        // the last cycle element wins, like the C# loop
                        for cycle in doc.root_element().children().filter(|c| c.is_element()) {
                            w.time_cycle_data = Some(WeatherCycleKeyframeData::from_node(cycle));
                        }
                    }
                    Err(e) => log::warn!("{}: {e}", w.time_cycle_filename),
                }
            } else {
                log::warn!("weather {}: {} not found", w.name, w.time_cycle_filename);
            }
        }
        w
    }

    /// `GetRegion`: the named region, else the first one.
    pub fn get_region(&self, name: &str) -> Option<&WeatherCycleKeyframeRegion> {
        let d = self.time_cycle_data.as_ref()?;
        d.regions
            .iter()
            .find(|r| r.name == name)
            .or_else(|| d.regions.first())
    }
}

/// `WeatherCycle`: the order and duration of weather cycles.
#[derive(Clone, Debug, Default)]
pub struct WeatherCycle {
    /// `CycleName`.
    pub cycle_name: String,
    /// `TimeMult`.
    pub time_mult: f32,
}

/// Sky and light values of the current time and weather (`WeatherValues`).
#[derive(Clone, Copy, Debug, Default)]
pub struct WeatherValues {
    /// Sun direction from the keyframes.
    pub sun_direction: Vec3,
    /// Moon direction from the keyframes.
    pub moon_direction: Vec3,
    /// `sky_zenith_col` rgb + intensity.
    pub sky_zenith_col: Vec4,
    /// `sky_zenith_transition_col`.
    pub sky_zenith_transition_col: Vec4,
    /// (`blend_start`, `east_blend`, `west_blend`, `transition_position`).
    pub sky_zenith_transition: Vec4,
    /// `sky_azimuth_east_col`.
    pub sky_azimuth_east_col: Vec4,
    /// `sky_azimuth_west_col`.
    pub sky_azimuth_west_col: Vec4,
    /// `sky_azimuth_transition_col`.
    pub sky_azimuth_transition_col: Vec4,
    /// `sky_azimuth_transition_position`.
    pub sky_azimuth_transition: f32,
    /// `sky_hdr`.
    pub sky_hdr: f32,
    /// `sky_plane`.
    pub sky_plane: Vec4,
    /// `sky_sun_col`.
    pub sky_sun_col: Vec3,
    /// `sky_sun_disc_col`.
    pub sky_sun_disc_col: Vec3,
    /// `sky_sun_disc_size`.
    pub sky_sun_disc_size: f32,
    /// `sky_sun_hdr`.
    pub sky_sun_hdr: f32,
    /// (`miephase`, `miescatter`, `mie_intensity_mult`).
    pub sky_sun_mie: Vec3,
    /// `sky_sun_influence_radius`.
    pub sky_sun_influence_radius: f32,
    /// `sky_sun_scatter_inten`.
    pub sky_sun_scatter_inten: f32,
    /// `sky_moon_col`.
    pub sky_moon_col: Vec3,
    /// `sky_moon_disc_size`.
    pub sky_moon_disc_size: f32,
    /// `sky_moon_iten`.
    pub sky_moon_iten: f32,
    /// `sky_moon_influence_radius`.
    pub sky_moon_influence_radius: f32,
    /// `sky_moon_scatter_inten`.
    pub sky_moon_scatter_inten: f32,
    /// `sky_stars_iten`.
    pub sky_stars_iten: f32,
    /// `light_dir_col` rgb + `light_dir_mult`.
    pub light_dir_col: Vec4,
    /// `light_directional_amb_col` rgb + intensity.
    pub light_dir_amb_col: Vec4,
    /// `light_directional_amb_intensity_mult`.
    pub light_dir_amb_intensity_mult: f32,
    /// `light_directional_amb_bounce_enabled`.
    pub light_dir_amb_bounce: f32,
    /// `light_natural_amb_down`.
    pub light_natural_amb_down: Vec4,
    /// `light_natural_amb_up`.
    pub light_natural_amb_up: Vec4,
    /// `light_natural_amb_up_intensity_mult`.
    pub light_natural_amb_up_intensity_mult: f32,
    /// `light_artificial_int_down`.
    pub light_artificial_int_down: Vec4,
    /// `light_artificial_int_up`.
    pub light_artificial_int_up: Vec4,
    /// `light_artificial_ext_down`.
    pub light_artificial_ext_down: Vec4,
    /// `light_artificial_ext_up`.
    pub light_artificial_ext_up: Vec4,
}

/// The weather system.
#[derive(Clone, Debug)]
pub struct Weather {
    /// Weather particle effects in file order.
    pub weather_gpu_fx: Vec<WeatherGpuFx>,
    /// Weather types in file order.
    pub weather_types: Vec<WeatherType>,
    /// Weather cycles.
    pub weather_cycles: Vec<WeatherCycle>,
    /// Values for the current time and weather, refreshed by [`Weather::update`].
    pub current_values: WeatherValues,
    /// Data was loaded.
    pub inited: bool,
    /// Index of the current weather type.
    pub current_weather_type: Option<usize>,
    /// Index of the weather type being blended to.
    pub next_weather_type: Option<usize>,
    /// Seconds a weather change takes.
    pub weather_change_time: f32,
    /// Seconds elapsed in the current change.
    pub current_weather_change_time: f32,
    /// Blend factor (0 = current weather, 1 = next).
    pub current_weather_change_blend: f32,
    /// Region name (`GLOBAL` or `URBAN`).
    pub region: String,
}

impl Default for Weather {
    fn default() -> Self {
        Self {
            weather_gpu_fx: Vec::new(),
            weather_types: Vec::new(),
            weather_cycles: Vec::new(),
            current_values: WeatherValues::default(),
            inited: false,
            current_weather_type: None,
            next_weather_type: None,
            weather_change_time: 0.33,
            current_weather_change_time: 0.0,
            current_weather_change_blend: 0.0,
            region: "GLOBAL".to_string(),
        }
    }
}

impl Weather {
    /// `Init`: load `weather.xml` and the timecycle files of all weather types.
    /// `enable_dlc` selects the `update.rpf` versions of the files.
    pub fn load(rpf: &RpfManager, enable_dlc: bool) -> Option<Weather> {
        let path = if enable_dlc {
            WEATHER_XML_DLC
        } else {
            WEATHER_XML
        };
        let xml = read_xml_file(rpf, path).or_else(|| read_xml_file(rpf, WEATHER_XML))?;
        let doc = roxmltree::Document::parse(&xml).ok()?;
        let root = doc.root_element();
        let mut w = Weather::default();
        let items = |name: &str| -> Vec<roxmltree::Node> {
            child(root, name)
                .map(|n| {
                    n.children()
                        .filter(|c| c.is_element() && c.tag_name().name() == "Item")
                        .collect()
                })
                .unwrap_or_default()
        };
        for n in items("WeatherGpuFx") {
            let fx = WeatherGpuFx {
                name: child_text(n, "Name"),
                system_type: child_text(n, "SystemType"),
                diffuse_name: child_text(n, "diffuseName"),
                distortion_texture: child_text(n, "distortionTexture"),
                diffuse_splash_name: child_text(n, "diffuseSplashName"),
                drive_type: child_text(n, "driveType"),
                wind_influence: child_f32_attr(n, "windInfluence", "value"),
                gravity: child_f32_attr(n, "gravity", "value"),
                emitter_settings_name: child_text(n, "emitterSettingsName"),
                render_settings_name: child_text(n, "renderSettingsName"),
            };
            if let Some(old) = w.weather_gpu_fx.iter_mut().find(|x| x.name == fx.name) {
                *old = fx;
            } else {
                w.weather_gpu_fx.push(fx);
            }
        }
        for n in items("WeatherTypes") {
            let t = WeatherType::from_node(rpf, enable_dlc, n);
            if let Some(old) = w.weather_types.iter_mut().find(|x| x.name == t.name) {
                *old = t;
            } else {
                w.weather_types.push(t);
            }
        }
        for n in items("WeatherCycles") {
            w.weather_cycles.push(WeatherCycle {
                cycle_name: child_text(n, "CycleName"),
                time_mult: child_f32_attr(n, "TimeMult", "value"),
            });
        }
        if !w.weather_types.is_empty() {
            w.current_weather_type = Some(0);
            w.next_weather_type = Some(0);
        }
        w.inited = true;
        Some(w)
    }

    /// Weather type by (case sensitive) name.
    pub fn weather_type(&self, name: &str) -> Option<&WeatherType> {
        self.weather_types.iter().find(|t| t.name == name)
    }

    /// Name of the weather type being shown (the next one when changing).
    pub fn current_name(&self) -> &str {
        self.next_weather_type
            .and_then(|i| self.weather_types.get(i))
            .map(|t| t.name.as_str())
            .unwrap_or("")
    }

    /// `Update`: advance the weather blend and refresh [`Self::current_values`].
    pub fn update(&mut self, elapsed: f32, timecycle: &Timecycle) {
        if !self.inited {
            return;
        }
        if self.current_weather_type != self.next_weather_type {
            self.current_weather_change_time += elapsed;
            if self.current_weather_change_time >= self.weather_change_time {
                self.current_weather_type = self.next_weather_type;
                self.current_weather_change_time = 0.0;
            }
            self.current_weather_change_blend =
                (self.current_weather_change_time / self.weather_change_time).min(1.0);
        }
        self.current_values = WeatherValues::compute(self, timecycle);
    }

    /// `SetNextWeather`: start blending to the named weather (unknown names keep the current).
    pub fn set_next_weather(&mut self, name: &str) {
        match self.weather_types.iter().position(|t| t.name == name) {
            Some(i) => {
                self.next_weather_type = Some(i);
                self.current_weather_change_time = 0.0;
            }
            None => self.next_weather_type = self.current_weather_type,
        }
    }

    fn regions(
        &self,
    ) -> (
        Option<&WeatherCycleKeyframeRegion>,
        Option<&WeatherCycleKeyframeRegion>,
    ) {
        let get = |i: Option<usize>| {
            i.and_then(|i| self.weather_types.get(i))
                .and_then(|t| t.get_region(&self.region))
        };
        (get(self.current_weather_type), get(self.next_weather_type))
    }

    /// `GetDynamicValue`.
    pub fn get_dynamic_value(&self, tc: &Timecycle, name: &str) -> f32 {
        let (csi, csb) = (tc.current_sample_index, tc.current_sample_blend);
        match self.regions() {
            (Some(c), Some(n)) => {
                let b = self.current_weather_change_blend;
                c.get_current_value(name, csi, csb) * (1.0 - b)
                    + n.get_current_value(name, csi, csb) * b
            }
            (Some(c), None) => c.get_current_value(name, csi, csb),
            _ => 0.0,
        }
    }

    /// `GetDynamicRGB`.
    pub fn get_dynamic_rgb(&self, tc: &Timecycle, r: &str, g: &str, b: &str) -> Vec3 {
        Vec3::new(
            self.get_dynamic_value(tc, r),
            self.get_dynamic_value(tc, g),
            self.get_dynamic_value(tc, b),
        )
    }

    /// `GetDynamicRGBA`.
    pub fn get_dynamic_rgba(&self, tc: &Timecycle, r: &str, g: &str, b: &str, a: &str) -> Vec4 {
        self.get_dynamic_rgb(tc, r, g, b)
            .extend(self.get_dynamic_value(tc, a))
    }
}

impl WeatherValues {
    /// `Update`: evaluate all keyframed values for the current time and weather.
    pub fn compute(w: &Weather, tc: &Timecycle) -> WeatherValues {
        let v = |n: &str| w.get_dynamic_value(tc, n);
        let rgb = |r: &str, g: &str, b: &str| w.get_dynamic_rgb(tc, r, g, b);
        let rgba = |r: &str, g: &str, b: &str, a: &str| w.get_dynamic_rgba(tc, r, g, b, a);
        WeatherValues {
            sun_direction: rgb("sun_direction_x", "sun_direction_y", "sun_direction_z"),
            moon_direction: rgb("moon_direction_x", "moon_direction_y", "moon_direction_z"),
            sky_zenith_col: rgba(
                "sky_zenith_col_r",
                "sky_zenith_col_g",
                "sky_zenith_col_b",
                "sky_zenith_col_inten",
            ),
            sky_zenith_transition_col: rgba(
                "sky_zenith_transition_col_r",
                "sky_zenith_transition_col_g",
                "sky_zenith_transition_col_b",
                "sky_zenith_transition_col_inten",
            ),
            sky_zenith_transition: rgba(
                "sky_zenith_blend_start",
                "sky_zenith_transition_east_blend",
                "sky_zenith_transition_west_blend",
                "sky_zenith_transition_position",
            ),
            sky_azimuth_east_col: rgba(
                "sky_azimuth_east_col_r",
                "sky_azimuth_east_col_g",
                "sky_azimuth_east_col_b",
                "sky_azimuth_east_col_inten",
            ),
            sky_azimuth_west_col: rgba(
                "sky_azimuth_west_col_r",
                "sky_azimuth_west_col_g",
                "sky_azimuth_west_col_b",
                "sky_azimuth_west_col_inten",
            ),
            sky_azimuth_transition_col: rgba(
                "sky_azimuth_transition_col_r",
                "sky_azimuth_transition_col_g",
                "sky_azimuth_transition_col_b",
                "sky_azimuth_transition_col_inten",
            ),
            sky_azimuth_transition: v("sky_azimuth_transition_position"),
            sky_hdr: v("sky_hdr"),
            sky_plane: rgba(
                "sky_plane_r",
                "sky_plane_g",
                "sky_plane_b",
                "sky_plane_inten",
            ),
            sky_sun_col: rgb("sky_sun_col_r", "sky_sun_col_g", "sky_sun_col_b"),
            sky_sun_disc_col: rgb(
                "sky_sun_disc_col_r",
                "sky_sun_disc_col_g",
                "sky_sun_disc_col_b",
            ),
            sky_sun_disc_size: v("sky_sun_disc_size"),
            sky_sun_hdr: v("sky_sun_hdr"),
            sky_sun_mie: rgb(
                "sky_sun_miephase",
                "sky_sun_miescatter",
                "sky_sun_mie_intensity_mult",
            ),
            sky_sun_influence_radius: v("sky_sun_influence_radius"),
            sky_sun_scatter_inten: v("sky_sun_scatter_inten"),
            sky_moon_col: rgb("sky_moon_col_r", "sky_moon_col_g", "sky_moon_col_b"),
            sky_moon_disc_size: v("sky_moon_disc_size"),
            sky_moon_iten: v("sky_moon_iten"),
            sky_moon_influence_radius: v("sky_moon_influence_radius"),
            sky_moon_scatter_inten: v("sky_moon_scatter_inten"),
            sky_stars_iten: v("sky_stars_iten"),
            light_dir_col: rgba(
                "light_dir_col_r",
                "light_dir_col_g",
                "light_dir_col_b",
                "light_dir_mult",
            ),
            light_dir_amb_col: rgba(
                "light_directional_amb_col_r",
                "light_directional_amb_col_g",
                "light_directional_amb_col_b",
                "light_directional_amb_intensity",
            ),
            light_dir_amb_intensity_mult: v("light_directional_amb_intensity_mult"),
            light_dir_amb_bounce: v("light_directional_amb_bounce_enabled"),
            light_natural_amb_down: rgba(
                "light_natural_amb_down_col_r",
                "light_natural_amb_down_col_g",
                "light_natural_amb_down_col_b",
                "light_natural_amb_down_intensity",
            ),
            light_natural_amb_up: rgba(
                "light_natural_amb_up_col_r",
                "light_natural_amb_up_col_g",
                "light_natural_amb_up_col_b",
                "light_natural_amb_up_intensity",
            ),
            light_natural_amb_up_intensity_mult: v("light_natural_amb_up_intensity_mult"),
            light_artificial_int_down: rgba(
                "light_artificial_int_down_col_r",
                "light_artificial_int_down_col_g",
                "light_artificial_int_down_col_b",
                "light_artificial_int_down_intensity",
            ),
            light_artificial_int_up: rgba(
                "light_artificial_int_up_col_r",
                "light_artificial_int_up_col_g",
                "light_artificial_int_up_col_b",
                "light_artificial_int_up_intensity",
            ),
            light_artificial_ext_down: rgba(
                "light_artificial_ext_down_col_r",
                "light_artificial_ext_down_col_g",
                "light_artificial_ext_down_col_b",
                "light_artificial_ext_down_intensity",
            ),
            light_artificial_ext_up: rgba(
                "light_artificial_ext_up_col_r",
                "light_artificial_ext_up_col_g",
                "light_artificial_ext_up_col_b",
                "light_artificial_ext_up_intensity",
            ),
        }
    }
}

/// Options of [`GlobalLights::compute`] (the lighting options of the world view).
#[derive(Clone, Copy, Debug)]
pub struct LightingOptions {
    /// `controllightdir`: use a manual light direction instead of the timecycle.
    pub control_light_dir: bool,
    /// Manual light azimuth in radians (`lightdirx`).
    pub light_dir_x: f32,
    /// Manual light elevation in radians (`lightdiry`).
    pub light_dir_y: f32,
    /// `swaphemisphere`: mirror the sun path.
    pub swap_hemisphere: bool,
    /// HDR rendering: lights keep their full intensity instead of being clamped.
    pub hdr: bool,
    /// `rendernaturalambientlight`.
    pub natural_ambient: bool,
    /// `renderartificialambientlight`.
    pub artificial_ambient: bool,
}

impl Default for LightingOptions {
    fn default() -> Self {
        Self {
            control_light_dir: false,
            light_dir_x: 0.0,
            light_dir_y: 0.0,
            swap_hemisphere: false,
            hdr: false,
            natural_ambient: true,
            artificial_ambient: true,
        }
    }
}

/// Global light parameters for a frame (`ShaderGlobalLights`).
#[derive(Clone, Copy, Debug)]
pub struct GlobalLights {
    /// Direction towards the sun.
    pub sun_dir: Vec3,
    /// Direction towards the moon.
    pub moon_dir: Vec3,
    /// Moon rotation axis.
    pub moon_axis: Vec3,
    /// Direction towards the active directional light (sun by day, moon at night; never below
    /// the horizon).
    pub light_dir: Vec3,
    /// Directional light colour (rgb) after intensity.
    pub light_dir_colour: Vec3,
    /// Directional ambient colour (rgb) after intensity.
    pub light_dir_amb_colour: Vec3,
    /// Natural ambient from above.
    pub natural_up: Vec3,
    /// Natural ambient from below.
    pub natural_down: Vec3,
    /// Artificial ambient from above.
    pub artificial_up: Vec3,
    /// Artificial ambient from below.
    pub artificial_down: Vec3,
    /// HDR intensity (>= 1).
    pub hdr_intensity: f32,
    /// HDR was requested.
    pub hdr_enabled: bool,
}

impl GlobalLights {
    /// `UpdateGlobalLights`: sun / moon direction for `hour`, light colours from the weather
    /// values.
    pub fn compute(
        tc: &Timecycle,
        weather: &Weather,
        hour: f32,
        o: &LightingOptions,
    ) -> GlobalLights {
        let hdr = o.hdr;
        let mut hdrint = 1.0f32;
        let mut sun_dir: Vec3;
        let moon_dir: Vec3;
        let mut moon_axis = Vec3::Z;
        let mut light_dir;
        let mut dir_col = Vec3::ONE;
        let mut dir_amb = Vec3::splat(0.5);
        let (mut nat_up, mut nat_down, mut art_up, mut art_down) =
            (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
        let wv = &weather.current_values;
        if o.control_light_dir {
            let cryd = o.light_dir_y.cos();
            light_dir = Vec3::new(
                -(-o.light_dir_x).sin() * cryd,
                -(-o.light_dir_x).cos() * cryd,
                o.light_dir_y.sin(),
            );
            if hdr && weather.inited {
                dir_col *= wv.sky_hdr;
                dir_amb *= wv.sky_hdr * 0.35;
                hdrint = wv.sky_hdr;
            }
            sun_dir = light_dir;
            moon_dir = -light_dir;
        } else {
            let sunroll = tc.sun_roll.to_radians();
            let moonroll = tc.moon_roll.to_radians();
            let dayval = 0.5 + (hour - 6.0) / 14.0;
            let nightval = (if hour > 12.0 { hour - 7.0 } else { hour + 17.0 }) / 9.0;
            let daycyc = std::f32::consts::PI * dayval;
            let nightcyc = std::f32::consts::PI * nightval;
            let sdir = Vec3::new(daycyc.sin(), -daycyc.cos(), 0.0);
            let mdir = Vec3::new(-nightcyc.sin(), 0.0, -nightcyc.cos());
            // Quaternion.RotationYawPitchRoll(0, pitch, 0) is a rotation about the X axis
            let saxis = Quat::from_rotation_x(sunroll);
            let maxis = Quat::from_rotation_x(-moonroll);
            sun_dir = (saxis * sdir).normalize_or(Vec3::Z);
            moon_dir = (maxis * mdir).normalize_or(-Vec3::Z);
            moon_axis = (maxis * Vec3::Y).normalize_or(Vec3::Z);
            if o.swap_hemisphere {
                sun_dir.y = -sun_dir.y;
            }
            light_dir = sun_dir;
            if !(5.0..=21.0).contains(&hour) {
                light_dir = moon_dir;
            }
            if light_dir.z < 0.0 {
                light_dir.z = 0.0;
            }
            if weather.inited {
                let rgb = |c: Vec4, k: f32| c.truncate() * k;
                let minmult = if hdr { 0.0 } else { 0.5 };
                dir_col = rgb(wv.light_dir_col, wv.light_dir_col.w.max(minmult));
                dir_amb = rgb(
                    wv.light_dir_amb_col,
                    wv.light_dir_amb_col.w * wv.light_dir_amb_intensity_mult,
                );
                nat_up = rgb(
                    wv.light_natural_amb_up,
                    wv.light_natural_amb_up.w * wv.light_natural_amb_up_intensity_mult,
                );
                nat_down = rgb(wv.light_natural_amb_down, wv.light_natural_amb_down.w);
                art_up = rgb(wv.light_artificial_ext_up, wv.light_artificial_ext_up.w);
                art_down = rgb(wv.light_artificial_ext_down, wv.light_artificial_ext_down.w);
                if !hdr {
                    dir_col = dir_col.min(Vec3::ONE);
                    let m = Vec3::splat(0.5);
                    dir_amb = dir_amb.min(m);
                    nat_up = nat_up.min(m);
                    nat_down = nat_down.min(m);
                    art_up = art_up.min(m);
                    art_down = art_down.min(m);
                } else {
                    hdrint = wv.sky_hdr;
                }
            } else {
                dir_amb = Vec3::splat(0.5);
            }
        }
        if !o.natural_ambient {
            nat_up = Vec3::ZERO;
            nat_down = Vec3::ZERO;
        }
        if !o.artificial_ambient {
            art_up = Vec3::ZERO;
            art_down = Vec3::ZERO;
        }
        GlobalLights {
            sun_dir,
            moon_dir,
            moon_axis,
            light_dir,
            light_dir_colour: dir_col,
            light_dir_amb_colour: dir_amb,
            natural_up: nat_up,
            natural_down: nat_down,
            artificial_up: art_up,
            artificial_down: art_down,
            hdr_intensity: hdrint.max(1.0),
            hdr_enabled: hdr,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tc() -> Timecycle {
        Timecycle::from_xml(
            r#"<time_data><suninfo sun_roll="122" sun_yaw="0"/><mooninfo moon_roll="-122" moon_wobble_freq="2" moon_wobble_amp="0.2" moon_wobble_offset="0.375"/>
<sample name="a" hour="0" duration="0"/><sample name="b" hour="12" duration="0"/></time_data>"#,
        )
        .unwrap()
    }

    #[test]
    fn region_values_interpolate() {
        let mut r = WeatherCycleKeyframeRegion::default();
        r.data.insert(
            "x".into(),
            WeatherCycleKeyframeDataEntry {
                name: "x".into(),
                values: vec![0.0, 10.0, 20.0],
            },
        );
        assert_eq!(r.get_current_value("x", 0, 1.0), 0.0);
        assert_eq!(r.get_current_value("x", 0, 0.5), 5.0);
        assert_eq!(r.get_current_value("x", 2, 0.5), 10.0); // wraps to index 0
        assert_eq!(r.get_current_value("missing", 0, 0.5), 0.0);
    }

    #[test]
    fn sun_is_up_at_noon_and_down_at_midnight() {
        let t = tc();
        let w = Weather::default();
        let o = LightingOptions::default();
        let noon = GlobalLights::compute(&t, &w, 12.0, &o);
        assert!(noon.sun_dir.z > 0.3, "{:?}", noon.sun_dir);
        assert!((noon.sun_dir.length() - 1.0).abs() < 1e-4);
        let mid = GlobalLights::compute(&t, &w, 0.0, &o);
        assert!(mid.sun_dir.z < -0.3, "{:?}", mid.sun_dir);
        // the moon is up at midnight and the light is the moon
        assert!(mid.moon_dir.z > 0.3, "{:?}", mid.moon_dir);
        assert!(mid.light_dir.z >= 0.0);
    }

    #[allow(clippy::field_reassign_with_default)] // test setup
    #[test]
    fn weather_blend_switches() {
        let mut w = Weather::default();
        w.weather_types = vec![
            WeatherType {
                name: "A".into(),
                ..Default::default()
            },
            WeatherType {
                name: "B".into(),
                ..Default::default()
            },
        ];
        w.inited = true;
        w.current_weather_type = Some(0);
        w.next_weather_type = Some(0);
        w.set_next_weather("B");
        let t = tc();
        w.update(0.1, &t);
        assert!(w.current_weather_change_blend > 0.2 && w.current_weather_change_blend < 0.4);
        w.update(0.3, &t);
        assert_eq!(w.current_weather_type, Some(1));
        assert_eq!(w.current_name(), "B");
    }
}
