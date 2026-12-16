//! The Options tab and the environment shared by CodeWalker's model windows (`ModelForm`,
//! `VehicleForm`, `PedsForm`): render mode combos, grid, HDR, shadows, skydome, light direction
//! and time of day, with the defaults of CodeWalker's designer and settings.

use cw_render::{Renderer, Scene, Shading, ViewOptions, Viewport3d, ViewportOutput, egui};
use cw_rpf::RpfManager;
use glam::Vec3;

use super::gamedata::best_entry;
use super::{OpenCtx, Pending};
use crate::convert::texture_input;
use crate::world::tool_panel::{NOT_IMPLEMENTED, render_mode_of, time_label};

/// `GridSizeComboBox.Items`.
pub const GRID_SIZES: [&str; 4] = ["0.1", "1.0", "10", "100"];
/// `GridCountComboBox.Items`.
pub const GRID_COUNTS: [&str; 4] = ["20", "40", "60", "100"];
/// `RenderModeComboBox.Items`.
pub const RENDER_MODES: [&str; 9] = [
    "Default",
    "Single texture",
    "Vertex normals",
    "Vertex tangents",
    "Vertex colour 1",
    "Vertex colour 2",
    "Texture coord 1",
    "Texture coord 2",
    "Texture coord 3",
];
/// `TextureCoordsComboBox.Items`.
pub const TEX_COORDS: [&str; 3] = ["Texture coord 1", "Texture coord 2", "Texture coord 3"];

/// The Options tab, with the defaults of CodeWalker's designer and settings.
pub struct Options {
    pub hdr: bool,
    pub shadows: bool,
    pub skydome: bool,
    pub control_light_dir: bool,
    /// Minute of the day (`TimeOfDayTrackBar`, 0..=1440).
    pub time_of_day: i32,
    pub collision: bool,
    pub anisotropic: bool,
    pub hd_textures: bool,
    pub render_mode: usize,
    pub tex_sampler: usize,
    pub tex_coords: usize,
    pub grid: bool,
    pub grid_size: usize,
    pub grid_count: usize,
    pub skeletons: bool,
    /// "Show Window Shatter Maps" (vehicles) / "Show Fragments Glass Outlines" (models).
    pub shatter_maps: bool,
    pub status_bar: bool,
    pub error_console: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            hdr: true,
            shadows: true,
            skydome: true,
            control_light_dir: false,
            time_of_day: 720,
            collision: false,
            anisotropic: true,
            hd_textures: true,
            render_mode: 0,
            tex_sampler: 0,
            tex_coords: 0,
            grid: false,
            grid_size: 1,
            grid_count: 1,
            skeletons: false,
            shatter_maps: false,
            status_bar: true,
            error_console: false,
        }
    }
}

/// The world data of the view's environment (`LoadWorld`): timecycle, weather and the star
/// field / moon textures of `skydome.ytd`.
pub struct EnvData {
    pub timecycle: cw_world::timecycle::Timecycle,
    pub weather: cw_world::weather::Weather,
    pub stars: Option<cw_render::TextureInput>,
    pub moon: Option<cw_render::TextureInput>,
}

/// Load the timecycle, the weather (EXTRASUNNY, like the world view's default) and the sky
/// textures.
pub fn load_env(mgr: &RpfManager, supports_bc: bool) -> Result<EnvData, String> {
    use crate::world::env_panel::{MOON_HASH, STARFIELD_HASH};
    let timecycle =
        cw_world::timecycle::Timecycle::load(mgr).ok_or("timecycle: time.xml not found")?;
    let mut weather =
        cw_world::weather::Weather::load(mgr, true).ok_or("weather: weather.xml not found")?;
    weather.set_next_weather("EXTRASUNNY");
    weather.current_weather_type = weather.next_weather_type;
    let dict = best_entry(mgr, "skydome.ytd").and_then(|e| super::gamedata::load_ytd(&e));
    let find = |hash: u32| {
        let d = dict.as_ref()?;
        let i = d.hashes.iter().position(|&h| h == hash)?;
        texture_input(
            d.textures.get(i)?,
            Some((1u64 << 40) + hash as u64),
            supports_bc,
        )
        .ok()
    };
    Ok(EnvData {
        stars: find(STARFIELD_HASH),
        moon: find(MOON_HASH),
        timecycle,
        weather,
    })
}

/// A combo box of fixed strings; returns the picked index.
pub fn combo_str(ui: &mut egui::Ui, id: &str, items: &[&str], cur: usize) -> Option<usize> {
    let mut pick = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(items.get(cur).copied().unwrap_or(""))
        .width(130.0)
        .show_ui(ui, |ui| {
            for (i, n) in items.iter().enumerate() {
                if ui.selectable_label(i == cur, *n).clicked() {
                    pick = Some(i);
                }
            }
        });
    pick
}

/// Options and environment of one model window.
pub struct ViewEnv {
    pub opts: Options,
    /// Light direction angles of "Control light direction" (`lightdirx`, `lightdiry`).
    pub light_dir: (f32, f32),
    pub env: Option<EnvData>,
    job: Option<Pending<EnvData>>,
    started: bool,
}

impl Default for ViewEnv {
    fn default() -> Self {
        Self {
            opts: Options::default(),
            light_dir: (2.25, 0.65),
            env: None,
            job: None,
            started: false,
        }
    }
}

impl ViewEnv {
    /// Start (once) and poll the background load of the timecycle, weather and sky textures.
    /// Returns the error of a failed load.
    pub fn poll(
        &mut self,
        ctx: &egui::Context,
        ocx: &OpenCtx,
        renderer: Option<&mut Renderer>,
    ) -> Option<String> {
        if !self.started {
            self.started = true;
            let bc = ocx.supports_bc;
            self.job = ocx.manager.clone().map(|m| {
                Pending::spawn(ctx, "loading timecycle and weather", move || {
                    load_env(&m, bc)
                })
            });
        }
        let r = self.job.as_mut()?.poll()?;
        self.job = None;
        match r {
            Ok(d) => {
                if let Some(rd) = renderer {
                    rd.set_sky_textures(d.stars.as_ref(), d.moon.as_ref());
                }
                self.env = Some(d);
                None
            }
            Err(e) => Some(e),
        }
    }

    /// The check boxes of the lighting options (HDR, shadows, skydome, light direction, time).
    pub fn lighting_ui(&mut self, ui: &mut egui::Ui) {
        let o = &mut self.opts;
        ui.checkbox(&mut o.hdr, "HDR rendering");
        ui.checkbox(&mut o.shadows, "Shadows");
        ui.checkbox(&mut o.skydome, "Skydome");
        ui.checkbox(&mut o.control_light_dir, "Control light direction")
            .on_hover_text("Right-drag in the view to turn the light");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Time of day:");
            ui.label(time_label(o.time_of_day));
        });
        ui.add_enabled(
            !o.control_light_dir,
            egui::Slider::new(&mut o.time_of_day, 0..=1440).show_value(false),
        );
    }

    /// The render options: collision, wireframe, filtering, render mode combos, grid, skeletons,
    /// glass outlines, status bar and error console. `glass` is the label of the fragment glass
    /// check box.
    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        wireframe: &mut bool,
        line: bool,
        id: &str,
        glass: Option<&str>,
    ) {
        let o = &mut self.opts;
        let todo = |ui: &mut egui::Ui, v: &mut bool, text: &str| {
            ui.add_enabled(false, egui::Checkbox::new(v, text))
                .on_disabled_hover_text(NOT_IMPLEMENTED);
        };
        ui.checkbox(&mut o.collision, "Show collision meshes");
        ui.add_enabled(line, egui::Checkbox::new(wireframe, "Wireframe"));
        todo(ui, &mut o.anisotropic, "Anisotropic filtering");
        todo(ui, &mut o.hd_textures, "HD textures");
        ui.add_space(6.0);
        egui::Grid::new((id, "render_opts"))
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("Render mode:");
                if let Some(i) = combo_str(
                    ui,
                    &format!("{id}_render_mode"),
                    &RENDER_MODES,
                    o.render_mode,
                ) {
                    o.render_mode = i;
                }
                ui.end_row();
                // like CodeWalker, the two combos are only enabled by the Single texture mode
                let single = o.render_mode == 1;
                ui.label("Tex sampler:");
                ui.add_enabled_ui(single, |ui| {
                    if let Some(i) = combo_str(
                        ui,
                        &format!("{id}_tex_sampler"),
                        &cw_render::TEXTURE_SAMPLERS,
                        o.tex_sampler,
                    ) {
                        o.tex_sampler = i;
                    }
                });
                ui.end_row();
                ui.label("Tex coords:");
                ui.add_enabled_ui(single, |ui| {
                    if let Some(i) =
                        combo_str(ui, &format!("{id}_tex_coords"), &TEX_COORDS, o.tex_coords)
                    {
                        o.tex_coords = i;
                    }
                });
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.checkbox(&mut o.grid, "Grid");
        egui::Grid::new((id, "grid_opts"))
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("Grid unit size:");
                if let Some(i) = combo_str(ui, &format!("{id}_grid_size"), &GRID_SIZES, o.grid_size)
                {
                    o.grid_size = i;
                }
                ui.end_row();
                ui.label("Grid count:");
                if let Some(i) =
                    combo_str(ui, &format!("{id}_grid_count"), &GRID_COUNTS, o.grid_count)
                {
                    o.grid_count = i;
                }
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.checkbox(&mut o.skeletons, "Show Skeletons");
        if let Some(glass) = glass {
            ui.checkbox(&mut o.shatter_maps, glass);
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.checkbox(&mut o.status_bar, "Status bar");
            ui.checkbox(&mut o.error_console, "Error console");
        });
    }

    /// Push the options into the viewport options.
    pub fn apply(&self, vo: &mut ViewOptions) {
        let o = &self.opts;
        vo.show_grid = false;
        vo.show_sky = o.skydome;
        // vertex normals are a shading mode, the other modes have their own render pipelines
        vo.render_mode = render_mode_of(o.render_mode).unwrap_or_default();
        vo.texture_sampler = o.tex_sampler.min(cw_render::TEXTURE_SAMPLERS.len() - 1);
        vo.texture_coord = o.tex_coords.min(2) as u32 + 1;
        vo.shading = if o.render_mode == 2 {
            Shading::Normals
        } else {
            Shading::Lit
        };
        vo.textured = true;
        // used only until the timecycle is loaded (then the environment's sun is used)
        if o.control_light_dir {
            let (az, el) = self.light_dir;
            vo.sun_dir = Vec3::new(az.cos() * el.cos(), az.sin() * el.cos(), el.sin());
        } else {
            vo.sun_dir = crate::world::sun_direction(o.time_of_day as f32 / 60.0);
        }
    }

    /// The environment of this frame (`Renderer.Update` + `RenderSkyAndClouds` of the model
    /// windows): timecycle at the "Time of day", weather, sun / moon light, skydome without
    /// clouds and moon (`renderclouds` / `rendermoon` are off), HDR and shadows.
    pub fn environment(&mut self, dt: f32) -> Option<cw_render::Environment> {
        use crate::world::env_panel::{EnvOptions, build_environment};
        use cw_world::weather::{GlobalLights, LightingOptions};
        let d = self.env.as_mut()?;
        let o = &self.opts;
        let hour = o.time_of_day as f32 / 60.0;
        d.timecycle.set_time(hour);
        d.weather.update(dt, &d.timecycle);
        let lo = LightingOptions {
            control_light_dir: o.control_light_dir,
            light_dir_x: self.light_dir.0,
            light_dir_y: self.light_dir.1,
            hdr: o.hdr,
            ..LightingOptions::default()
        };
        let lights = GlobalLights::compute(&d.timecycle, &d.weather, hour, &lo);
        let eo = EnvOptions {
            skydome: o.skydome,
            shadows: o.shadows,
            hdr: o.hdr,
            moon: false,
            // "shaders.deferred = false; //no point using this here yet"
            deferred: false,
            clouds: "None".into(),
            control_light_dir: o.control_light_dir,
            light_dir_x: self.light_dir.0.to_degrees(),
            light_dir_y: self.light_dir.1.to_degrees(),
            ..EnvOptions::default()
        };
        Some(build_environment(&d.weather.current_values, &lights, &eo))
    }

    /// The grid lines of `UpdateGridVerts` (when the Grid option is on).
    pub fn add_grid(&self, scene: &mut Scene) {
        if !self.opts.grid {
            return;
        }
        let size: f32 = GRID_SIZES[self.opts.grid_size.min(3)]
            .parse()
            .unwrap_or(1.0);
        let count: i32 = GRID_COUNTS[self.opts.grid_count.min(3)]
            .parse()
            .unwrap_or(40);
        let s = size * count as f32 * 0.5;
        const GRAY: [u8; 4] = [105, 105, 105, 255];
        const BLACK: [u8; 4] = [0, 0, 0, 255];
        const RED: [u8; 4] = [139, 0, 0, 255];
        const GREEN: [u8; 4] = [0, 100, 0, 255];
        // minor lines first, the main lines last so they are on top
        for main in [false, true] {
            for i in 0..=count {
                if (i % 10 == 0) != main {
                    continue;
                }
                let o = size * i as f32 - s;
                let (cx, cy) = if !main {
                    (GRAY, GRAY)
                } else if o == 0.0 {
                    (RED, GREEN)
                } else {
                    (BLACK, BLACK)
                };
                scene.add_line(Vec3::new(o, -s, 0.0), Vec3::new(o, s, 0.0), cy);
                scene.add_line(Vec3::new(-s, o, 0.0), Vec3::new(s, o, 0.0), cx);
            }
        }
    }

    /// Draw the view with this window's environment and handle the right drag
    /// (`OnMouseMove`: it turns the light, or else changes the time of day).
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        viewport: &mut Viewport3d,
        renderer: &mut Renderer,
        scene: &Scene,
    ) -> ViewportOutput {
        // the renderer's environment is shared with the other views: use this view's for its
        // own frame only
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        let env = self.environment(dt);
        let prev = renderer.environment().cloned();
        renderer.set_environment(env);
        let out = viewport.show(ui, renderer, scene);
        renderer.set_environment(prev);
        if out.right_down && !viewport.mouse_grabbed {
            let d = ui.input(|i| i.pointer.delta());
            if self.opts.control_light_dir {
                const SENSITIVITY: f32 = 0.005; // `CameraSensitivity`
                self.light_dir.0 += d.x * SENSITIVITY;
                self.light_dir.1 += d.y * SENSITIVITY;
            } else if d != egui::Vec2::ZERO {
                // (dx - dy) / 30 hours
                let mins = self.opts.time_of_day as f32 + (d.x - d.y) * 2.0;
                self.opts.time_of_day = mins.round().rem_euclid(1440.0) as i32;
            }
        }
        out
    }
}
