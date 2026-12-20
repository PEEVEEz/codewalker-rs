//! `codewalker --render` modes of the object browser (used by the MCP `render` and
//! `thumbnails` tools): one vehicle or ped drawn like the model viewer, and batches of the
//! browser's pictures, saved where the browser keeps them.

use std::sync::Arc;

use cw_core::joaat_lower;
use cw_render::{Renderer, ViewOptions};
use cw_rpf::RpfManager;
use cw_world::{CacheOptions, GameFileCache};
use serde_json::{Value, json};

use super::catalog::{Kind, load_ped_content, load_vehicle_content};
use super::thumbs::{
    Content, THUMB_BG, THUMB_H, THUMB_W, ThumbView, draw_content, load_archetype, picture_path,
    write_jpeg,
};
use crate::headless::ShotView;
use crate::settings::Settings;
use crate::viewers::viewenv::{ViewEnv, load_env};
use crate::viewers::{peds, vehicles};

/// Most pictures one batch makes.
pub const MAX_BATCH: usize = 60;

/// The kind named in a request (`objects`, `vehicles`, `peds`; singular works too).
pub fn kind_of(s: &str) -> Option<Kind> {
    match s.trim().to_ascii_lowercase().trim_end_matches('s') {
        "object" | "prop" | "archetype" => Some(Kind::Objects),
        "vehicle" | "car" => Some(Kind::Vehicles),
        "ped" => Some(Kind::Peds),
        _ => None,
    }
}

/// Loads the content of items of one kind, reading the catalogs it needs once.
struct ContentSource<'a> {
    mgr: &'a Arc<RpfManager>,
    settings: &'a Settings,
    supports_bc: bool,
    cache: Option<Arc<GameFileCache>>,
    vehicles: Option<vehicles::VehicleCatalog>,
    peds: Option<peds::PedCatalog>,
}

impl<'a> ContentSource<'a> {
    fn new(mgr: &'a Arc<RpfManager>, settings: &'a Settings, supports_bc: bool) -> Self {
        Self {
            mgr,
            settings,
            supports_bc,
            cache: None,
            vehicles: None,
            peds: None,
        }
    }

    /// The hash an item is saved under.
    fn hash(kind: Kind, name: &str) -> u32 {
        let t = name.trim();
        if kind == Kind::Objects
            && let Some(h) = t
                .strip_prefix("0x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
        {
            return h;
        }
        joaat_lower(t)
    }

    fn load(&mut self, kind: Kind, name: &str) -> Result<Content, String> {
        let bc = self.supports_bc;
        match kind {
            Kind::Objects => {
                let cache = self.cache.get_or_insert_with(|| {
                    // the world view's cache options (DLC level, mods)
                    let opts = CacheOptions {
                        dlc_level: (!self.settings.dlc_level.is_empty())
                            .then(|| self.settings.dlc_level.clone()),
                        enable_mods: self.settings.enable_mods,
                        enable_dlc: self.settings.world_panel.enable_dlc,
                        ..Default::default()
                    };
                    let c = Arc::new(GameFileCache::new(self.mgr.clone(), opts));
                    c.init(|_| {});
                    c
                });
                let h = Self::hash(kind, name);
                if cache.archetype(h).is_none() {
                    return Err(format!("no archetype {name}"));
                }
                load_archetype(cache, h, bc)
            }
            Kind::Vehicles => {
                let cat = self
                    .vehicles
                    .get_or_insert_with(|| vehicles::load_catalog(self.mgr));
                let v = cat
                    .vehicles
                    .iter()
                    .find(|v| v.model_name.eq_ignore_ascii_case(name.trim()))
                    .ok_or_else(|| format!("no vehicle {name} in vehicles.meta"))?;
                let (model, txd) = (v.model_name.clone(), v.txd_name.clone());
                load_vehicle_content(self.mgr, cat, &model, &txd, bc)
            }
            Kind::Peds => {
                let cat = self
                    .peds
                    .get_or_insert_with(|| peds::load_catalog(self.mgr));
                let p = cat
                    .peds
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
                    .ok_or_else(|| format!("no ped {name} in peds.ymt"))?;
                load_ped_content(self.mgr, p, bc)
            }
        }
    }
}

/// The lighting of the model viewer (`hdr` / `sky`: as the browser's pictures turn them
/// off), set on the renderer; the view options that go with it.
fn lighting(
    r: &mut Renderer,
    mgr: &RpfManager,
    hdr: bool,
    sky: bool,
    hour: Option<f32>,
) -> ViewOptions {
    let mut venv = ViewEnv::default();
    venv.env = load_env(mgr, r.supports_bc()).ok();
    if let Some(env) = &venv.env {
        r.set_sky_textures(env.stars.as_ref(), env.moon.as_ref());
    }
    venv.opts.grid = false;
    venv.opts.hdr = hdr;
    venv.opts.skydome = sky;
    if let Some(h) = hour {
        venv.opts.time_of_day = (h.rem_euclid(24.0) * 60.0).round() as i32;
    }
    let mut opts = ViewOptions::default();
    venv.apply(&mut opts);
    opts.show_grid = false;
    r.set_environment(venv.environment(0.0));
    opts
}

/// One vehicle or ped drawn like the model viewer (sky, HDR, shadows), seen from the
/// browser's angle for its kind unless `shot` turns it.
pub fn render_one(
    r: &mut Renderer,
    mgr: &Arc<RpfManager>,
    settings: &Settings,
    kind: Kind,
    name: &str,
    shot: &ShotView,
    (w, h): (u32, u32),
) -> Result<Vec<u8>, String> {
    let mut src = ContentSource::new(mgr, settings, r.supports_bc());
    let content = src.load(kind, name)?;
    let opts = lighting(r, mgr, true, true, shot.hour);
    let base = kind.view();
    let view = ThumbView {
        yaw: shot.heading.map_or(base.yaw, f32::to_radians),
        pitch: shot.pitch.map_or(base.pitch, f32::to_radians),
        zoom: base.zoom * shot.zoom.max(0.05),
    };
    let target = r.create_target(w, h);
    draw_content(r, &target, &view, content, &opts)
        .ok_or_else(|| format!("{name}: nothing to draw"))
}

/// Make the browser pictures of `names` that are not saved yet (all of them with `force`),
/// into the browser's folder. One result per name: its file and whether it was made now,
/// was saved already, or failed.
pub fn make_pictures(
    r: &mut Renderer,
    mgr: &Arc<RpfManager>,
    settings: &Settings,
    kind: Kind,
    names: &[String],
    force: bool,
) -> Vec<Value> {
    let root = crate::settings::config_dir()
        .join("thumbs")
        .join(kind.folder());
    let mut src = ContentSource::new(mgr, settings, r.supports_bc());
    let mut opts: Option<ViewOptions> = None;
    let mut target = None;
    let mut out = Vec::new();
    for name in names.iter().take(MAX_BATCH) {
        let hash = ContentSource::hash(kind, name);
        let path = picture_path(&root, hash);
        let mut v = json!({"name": name, "file": path.display().to_string()});
        if !force && path.is_file() {
            v["status"] = json!("saved");
            out.push(v);
            continue;
        }
        // the browser's look: fixed exposure, no sky, the light blue background
        let opts = opts.get_or_insert_with(|| {
            let mut o = lighting(r, mgr, false, false, None);
            o.clear_color = THUMB_BG;
            o
        });
        let target = target.get_or_insert_with(|| r.create_target(THUMB_W, THUMB_H));
        let made = src.load(kind, name).and_then(|c| {
            let px = draw_content(r, target, &kind.view(), c, opts)
                .ok_or_else(|| "nothing to draw".to_string())?;
            write_jpeg(&path, &px)
        });
        match made {
            Ok(()) => v["status"] = json!("made"),
            Err(e) => {
                v["status"] = json!("failed");
                v["error"] = json!(e);
                v.as_object_mut().map(|o| o.remove("file"));
            }
        }
        out.push(v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_read_in_any_number() {
        assert_eq!(kind_of("vehicles"), Some(Kind::Vehicles));
        assert_eq!(kind_of("Vehicle"), Some(Kind::Vehicles));
        assert_eq!(kind_of("peds"), Some(Kind::Peds));
        assert_eq!(kind_of("objects"), Some(Kind::Objects));
        assert_eq!(kind_of("props"), Some(Kind::Objects));
        assert_eq!(kind_of("weapons"), None);
    }
}
