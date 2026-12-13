//! Animation playback state and panel shared by the model viewer, the peds window and the
//! cutscene viewer: choose a clip dictionary (YCD) from the game or from disk, pick a clip,
//! play / pause, speed, loop, frame slider. [`AnimPlayer::apply`] evaluates the current clip on a
//! [`SkeletonPose`] (see `cw_resource::pose`), which gives the bone and skin matrices.

use std::sync::Arc;

use cw_core::JenkIndex;
use cw_render::egui;
use cw_resource::clip::{Clip, ClipDictionary};
use cw_resource::expression::Expression;
use cw_resource::pose::SkeletonPose;
use cw_rpf::RpfManager;

use crate::game::Pending;

/// A loaded clip dictionary with its display data.
pub struct LoadedClips {
    /// Display name (file name).
    pub name: String,
    /// The dictionary.
    pub dict: ClipDictionary,
    /// `(hash, label)` of every clip, sorted by label.
    pub clips: Vec<(u32, String)>,
}

impl LoadedClips {
    /// Wrap a parsed dictionary.
    pub fn new(name: impl Into<String>, dict: ClipDictionary) -> Self {
        let mut clips: Vec<(u32, String)> = dict
            .clips
            .iter()
            .filter(|c| c.clip.is_some())
            .map(|c| {
                let label = match &c.clip {
                    Some(cl) if !cl.name.is_empty() => cl.short_name(),
                    _ => JenkIndex::global().name_or_hex(c.hash),
                };
                (c.hash, label)
            })
            .collect();
        clips.sort_by(|a, b| a.1.cmp(&b.1));
        Self {
            name: name.into(),
            dict,
            clips,
        }
    }

    /// Load a YCD from disk (blocking).
    pub fn from_file(path: &std::path::Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let res = cw_rpf::parse_rsc7(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        let dict =
            ClipDictionary::from_resource(&res).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self::new(
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            dict,
        ))
    }

    /// Load a YCD from the game archives by path (blocking).
    pub fn from_game(mgr: &RpfManager, path: &str) -> Result<Self, String> {
        let res = mgr
            .get_resource(path)
            .ok_or_else(|| format!("{path}: not found"))?
            .map_err(|e| format!("{path}: {e}"))?;
        let dict = ClipDictionary::from_resource(&res).map_err(|e| format!("{path}: {e}"))?;
        Ok(Self::new(path.rsplit('/').next().unwrap_or(path), dict))
    }
}

/// A filterable list of files of the game archives with given extensions (listed on a worker
/// thread the first time it is opened).
#[derive(Default)]
pub struct GamePicker {
    list: Option<Pending<Vec<String>>>,
    items: Vec<String>,
    filter: String,
    /// The list is shown.
    pub open: bool,
}

impl GamePicker {
    /// Toggle the list (starting the file listing on first use).
    pub fn toggle(
        &mut self,
        ctx: &egui::Context,
        mgr: &Arc<RpfManager>,
        exts: &'static [&'static str],
    ) {
        self.open = !self.open;
        if self.open && self.items.is_empty() && self.list.is_none() {
            let m = mgr.clone();
            self.list = Some(Pending::spawn(ctx, "listing game files", move || {
                let mut v: Vec<String> = m
                    .iter_entries()
                    .filter(|e| {
                        let n = e.name().to_ascii_lowercase();
                        exts.iter().any(|x| n.ends_with(x))
                    })
                    .map(|e| e.path().to_string())
                    .collect();
                v.sort();
                Ok(v)
            }));
        }
    }

    /// Draw the list when open; returns the clicked path.
    pub fn ui(&mut self, ui: &mut egui::Ui, id: &str) -> Option<String> {
        if let Some(p) = &mut self.list
            && let Some(r) = p.poll()
        {
            self.list = None;
            if let Ok(l) = r {
                self.items = l;
            }
        }
        if self.list.is_some() {
            ui.spinner();
        }
        if !self.open {
            return None;
        }
        ui.horizontal(|ui| {
            ui.label("Filter:");
            ui.text_edit_singleline(&mut self.filter);
        });
        let f = self.filter.to_ascii_lowercase();
        let shown: Vec<&String> = self
            .items
            .iter()
            .filter(|p| f.is_empty() || p.to_ascii_lowercase().contains(&f))
            .take(5000)
            .collect();
        let mut pick = None;
        egui::ScrollArea::vertical()
            .id_salt(id)
            .max_height(140.0)
            .show_rows(ui, 16.0, shown.len(), |ui, range| {
                for p in &shown[range] {
                    if ui.selectable_label(false, p.as_str()).clicked() {
                        pick = Some((*p).clone());
                    }
                }
            });
        if pick.is_some() {
            self.open = false;
        }
        pick
    }
}

/// Playback state of one animated skeleton.
pub struct AnimPlayer {
    /// The loaded dictionary.
    pub clips: Option<Arc<LoadedClips>>,
    /// Hash of the selected clip.
    pub selected: Option<u32>,
    /// Optional expression dictionary entry used for face tracks.
    pub expression: Option<Arc<Expression>>,
    /// Playing.
    pub playing: bool,
    /// Loop at the end of the clip (otherwise stop on the last frame).
    pub looping: bool,
    /// Playback speed multiplier.
    pub speed: f32,
    /// Current time in seconds.
    pub time: f64,
    /// Apply root motion (bone tag 0).
    pub root_motion: bool,
    #[allow(dead_code)] // kept for parity/state; not read yet
    filter: String,
    loading: Option<Pending<LoadedClips>>,
    picker: GamePicker,
    /// Set when time, clip or flags changed: the pose has to be re-evaluated.
    pub dirty: bool,
}

impl Default for AnimPlayer {
    fn default() -> Self {
        Self {
            clips: None,
            selected: None,
            expression: None,
            playing: true,
            looping: true,
            speed: 1.0,
            time: 0.0,
            root_motion: false,
            filter: String::new(),
            loading: None,
            picker: GamePicker::default(),
            dirty: true,
        }
    }
}

impl AnimPlayer {
    /// New player without a dictionary.
    pub fn new() -> Self {
        Self::default()
    }

    /// Use an already loaded dictionary and select its first clip.
    pub fn set_clips(&mut self, clips: LoadedClips) {
        self.selected = clips.clips.first().map(|c| c.0);
        self.clips = Some(Arc::new(clips));
        self.time = 0.0;
        self.dirty = true;
    }

    /// The selected clip.
    pub fn clip(&self) -> Option<Arc<Clip>> {
        let c = self.clips.as_ref()?;
        let h = self.selected?;
        c.dict.clip(h).cloned()
    }

    /// Duration of the selected clip in seconds (0 without clip).
    pub fn duration(&self) -> f32 {
        self.clip().map_or(0.0, |c| c.duration())
    }

    /// Number of frames of the first animation of the selected clip.
    pub fn frame_count(&self) -> u32 {
        let Some(c) = self.clip() else { return 0 };
        c.animations_at(0.0)
            .first()
            .map_or(0, |(a, _)| a.frames as u32)
    }

    /// Advance the playback time by `dt` seconds (when playing). Returns true when the pose has to
    /// be re-evaluated.
    pub fn tick(&mut self, dt: f64) -> bool {
        if self.playing && self.clip().is_some() {
            let dur = self.duration() as f64;
            self.time += dt * self.speed as f64;
            if dur > 0.0 {
                if self.looping {
                    self.time = self.time.rem_euclid(dur);
                } else if self.time >= dur {
                    self.time = dur - 1e-4;
                    self.playing = false;
                } else if self.time < 0.0 {
                    self.time = 0.0;
                    self.playing = false;
                }
            }
            self.dirty = true;
        }
        std::mem::take(&mut self.dirty)
    }

    /// Evaluate the selected clip on `pose` (reset to bind pose first). Returns false without clip.
    pub fn apply(&self, pose: &mut SkeletonPose) -> bool {
        let Some(clip) = self.clip() else {
            pose.reset();
            return false;
        };
        pose.enable_root_motion = self.root_motion;
        pose.reset();
        pose.apply_clip(&clip, self.time, self.expression.as_deref());
        pose.update();
        true
    }

    /// The control panel. `mgr` enables the "from game" list.
    pub fn ui(&mut self, ui: &mut egui::Ui, mgr: Option<&Arc<RpfManager>>) {
        if let Some(p) = &mut self.loading
            && let Some(r) = p.poll()
        {
            self.loading = None;
            match r {
                Ok(c) => self.set_clips(c),
                Err(e) => log::warn!("animation: {e}"),
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Open YCD...").clicked()
                && self.loading.is_none()
                && let Some(p) = rfd::FileDialog::new()
                    .add_filter("Clip dictionary", &["ycd"])
                    .pick_file()
            {
                self.loading = Some(Pending::spawn(ui.ctx(), "loading animations", move || {
                    LoadedClips::from_file(&p)
                }));
            }
            ui.add_enabled_ui(mgr.is_some(), |ui| {
                if ui.button("From game...").clicked()
                    && let Some(m) = mgr
                {
                    self.picker.toggle(ui.ctx(), m, &[".ycd"]);
                }
            });
            if self.loading.is_some() {
                ui.spinner();
            }
        });
        if let Some(p) = self.picker.ui(ui, "anim_ycd_list")
            && let (Some(m), true) = (mgr, self.loading.is_none())
        {
            let m = m.clone();
            self.loading = Some(Pending::spawn(ui.ctx(), "loading animations", move || {
                LoadedClips::from_game(&m, &p)
            }));
        }
        let Some(clips) = self.clips.clone() else {
            ui.label("No animation dictionary loaded.");
            return;
        };
        ui.label(format!("{} ({} clips)", clips.name, clips.clips.len()));
        let cur = self
            .selected
            .and_then(|h| clips.clips.iter().find(|c| c.0 == h))
            .map(|c| c.1.clone())
            .unwrap_or_default();
        egui::ComboBox::from_id_salt("anim_clip")
            .width((ui.available_width() - 8.0).max(40.0))
            .selected_text(cur)
            .show_ui(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("anim_scroll_1")
                    .max_height(300.0)
                    .show(ui, |ui| {
                        for (h, label) in &clips.clips {
                            if ui
                                .selectable_label(self.selected == Some(*h), label)
                                .clicked()
                            {
                                self.selected = Some(*h);
                                self.time = 0.0;
                                self.dirty = true;
                            }
                        }
                    });
            });
        self.controls_ui(ui);
    }

    /// Playback controls only (play / pause, loop, root motion, speed, frame slider), for windows
    /// that choose the dictionary and the clip themselves (peds, cutscenes).
    pub fn controls_ui(&mut self, ui: &mut egui::Ui) {
        let dur = self.duration();
        ui.horizontal(|ui| {
            let label = if self.playing { "Pause" } else { "Play" };
            if ui.button(label).clicked() {
                self.playing = !self.playing;
                if self.playing && !self.looping && dur > 0.0 && self.time >= dur as f64 - 1e-3 {
                    self.time = 0.0;
                }
            }
            ui.checkbox(&mut self.looping, "Loop");
            if ui.checkbox(&mut self.root_motion, "Root motion").changed() {
                self.dirty = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Speed:");
            ui.add(
                egui::DragValue::new(&mut self.speed)
                    .speed(0.01)
                    .range(-8.0..=8.0),
            );
            for s in [0.25f32, 0.5, 1.0, 2.0] {
                if ui.small_button(format!("{s}x")).clicked() {
                    self.speed = s;
                }
            }
        });
        if dur > 0.0 {
            let mut t = self.time as f32;
            let frames = self.frame_count().max(2);
            let frame_now = ((t / dur) * (frames - 1) as f32).round() as u32;
            let resp = ui.add(
                egui::Slider::new(&mut t, 0.0..=dur)
                    .text(format!("frame {frame_now}/{}", frames - 1))
                    .show_value(false),
            );
            if resp.changed() {
                self.time = t as f64;
                self.playing = false;
                self.dirty = true;
            }
            ui.label(format!("{:.2} / {:.2} s", self.time, dur));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{ModelFile, TextureCtx, TextureSet, convert_drawable};
    use cw_resource::pose::SkeletonPose;
    use glam::{Mat4, Vec3};

    fn manager() -> Option<RpfManager> {
        let game = std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string());
        if !std::path::Path::new(&game).is_dir() {
            return None;
        }
        let cache = std::path::PathBuf::from(std::env::var("APPDATA").ok()?)
            .join("codewalker-rs")
            .join("keys.bin");
        let keys =
            cw_crypto::GtaKeys::load_for_game(std::path::Path::new(&game), false, Some(&cache))
                .ok()?;
        let opts = cw_rpf::RpfManagerOptions {
            keys: Some(keys),
            key_cache: Some(cache),
            ..Default::default()
        };
        RpfManager::init(&game, &opts).ok()
    }

    fn bounds(points: impl Iterator<Item = Vec3>) -> (Vec3, Vec3) {
        points.fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(a, b), p| (a.min(p), b.max(p)),
        )
    }

    /// Real game data: a walk clip from `move_m@generic.ycd` on the `player_zero` skeleton must give
    /// finite matrices and a skinned `uppr` mesh whose bounds change plausibly.
    #[test]
    #[ignore = "needs the game"]
    fn real_ped_clip_on_real_skeleton() {
        let Some(mgr) = manager() else {
            eprintln!("no game; skipping");
            return;
        };
        let yft = mgr
            .get_resource(r"x64v.rpf\models\cdimages\streamedpeds_players.rpf\player_zero.yft")
            .expect("yft entry")
            .expect("yft resource");
        let model = ModelFile::parse("yft", &yft).unwrap();
        let skel = model
            .sources("player_zero", false)
            .iter()
            .find_map(|s| s.base.skeleton.clone())
            .expect("skeleton");
        println!("skeleton: {} bones", skel.bones.len());
        assert!(skel.bones.len() > 50);

        let ydd = mgr
            .get_resource(
                r"x64v.rpf\models\cdimages\streamedpeds_players.rpf\player_zero\uppr_000_u.ydd",
            )
            .expect("ydd entry")
            .expect("ydd resource");
        let ydd = ModelFile::parse("ydd", &ydd).unwrap();
        let set = TextureSet::default();
        let mut tex = TextureCtx {
            set: &set,
            supports_bc: false,
            emitted: Default::default(),
            sources: Default::default(),
            known: None,
        };
        let src = ydd.sources("uppr_000_u", false);
        let s = &src[0];
        let mut conv = convert_drawable("uppr", s.base, &|g| s.shader_for(g), &mut tex, Some(0));
        println!(
            "drawable own skeleton: {}",
            conv.skeleton.as_ref().map_or(0, |s| s.bones.len())
        );
        conv.bind_skeleton(skel.bones.len());

        let ycd = LoadedClips::from_game(
            &mgr,
            r"x64c.rpf\anim\ingame\clip_move_.rpf\move_m@generic.ycd",
        )
        .unwrap();
        println!("{} clips", ycd.clips.len());
        let (hash, name) = ycd
            .clips
            .iter()
            .find(|c| c.1.contains("walk"))
            .or(ycd.clips.first())
            .cloned()
            .expect("a clip");
        let clip = ycd.dict.clip(hash).cloned().unwrap();
        println!("clip {name}: duration {}", clip.duration());

        let mut pose = SkeletonPose::new(&skel);
        let meshes: Vec<_> = conv.lods[0]
            .iter()
            .flat_map(|m| m.geometries.iter())
            .filter(|g| !g.mesh.blend_weights.is_empty())
            .collect();
        assert!(!meshes.is_empty(), "skinned geometry");
        let skin = |pose: &SkeletonPose| -> Vec<Vec3> {
            let mut out = Vec::new();
            for g in &meshes {
                let m = &g.mesh;
                let palette: Vec<Mat4> = if m.bone_ids.is_empty() {
                    pose.skin().to_vec()
                } else {
                    pose.geometry_palette(&m.bone_ids)
                };
                for i in 0..m.positions.len() {
                    let (mut acc, mut ws) = (Vec3::ZERO, 0.0);
                    for k in 0..4 {
                        let w = m.blend_weights[i][k];
                        if w > 0.0
                            && let Some(mat) = palette.get(m.blend_indices[i][k] as usize)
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
        let (b0, b1) = bounds(skin(&pose).into_iter());
        println!("bind pose bounds {b0:?} .. {b1:?}");
        let dur = clip.duration().max(0.1) as f64;
        let mut max_shift = 0.0f32;
        for step in 0..8 {
            let t = dur * step as f64 / 8.0;
            pose.evaluate(&clip, t, None);
            for m in pose.skin().iter().chain(pose.abs()) {
                assert!(
                    m.to_cols_array().iter().all(|f| f.is_finite()),
                    "finite matrix at t={t}"
                );
            }
            let pts = skin(&pose);
            assert!(pts.iter().all(|p| p.is_finite()));
            let (a, b) = bounds(pts.into_iter());
            println!("t={t:.2}: bounds {a:?} .. {b:?}");
            let size = b - a;
            assert!(
                size.max_element() < 4.0 && size.min_element() > 0.01,
                "plausible size {size:?}"
            );
            max_shift = max_shift
                .max((a - b0).abs().max_element())
                .max((b - b1).abs().max_element());
        }
        println!("max bounds shift {max_shift}");
        assert!(max_shift > 0.01, "the animation moves the mesh");
    }
}
