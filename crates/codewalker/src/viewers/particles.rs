//! Particle effects viewer (YPT): effect rules with their event emitters, particle rules
//! (behaviours, shader variables, drawables), emitter rules (domains and keyframe properties),
//! the particle drawables and the embedded textures. Like CodeWalker's model form for YPT files
//! it lists the effects and shows the data of the selected item.

use std::collections::HashMap;
use std::sync::Arc;

use cw_core::JenkIndex;
use cw_render::{
    Aabb, AlphaMode, MaterialInput, MeshInput, ModelId, ModelInput, Renderer, Scene, Shading,
    Viewport3d, egui,
};
use cw_resource::particle::{
    Behaviour, Domain, EffectRule, EmitterRule, EvolutionList, KeyframeProp, ParticleEffectsList,
    ParticleRule, ParticleSim, ShaderVarValue, evolution_names,
};
use cw_resource::texture::TextureDictionary;
use glam::{Mat4, Vec2, Vec3};

use crate::convert::{
    ConvertedDrawable, TextureCtx, TextureSet, convert_drawable, texture_input, texture_key,
};

use super::gamedata::entries_named;
use super::texture::TextureViewer;
use super::{OpenCtx, ViewCtx, Viewer};
use crate::filetype::LoadedFile;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Effects,
    Particles,
    Emitters,
    Drawables,
    Textures,
    View3d,
}

/// Particle effects viewer.
pub struct ParticlesViewer {
    name: String,
    list: ParticleEffectsList,
    page: Page,
    filter: String,
    /// Selected index per page (effects, particle rules, emitter rules, drawables).
    sel: [usize; 4],
    textures: Option<TextureViewer>,
    preview: Preview3d,
}

/// Name hash key of the YPT's own texture dictionary in the sprite texture set.
const OWN_TXD: u32 = 0x7970_7400;
/// Key of the shared particle texture dictionary (`ptfx.rpf\core.ypt`) in the sprite texture set.
const CORE_TXD: u32 = 0x636f_7265;

/// The shared particle texture dictionary of the game: `core.ypt` of `ptfx.rpf` (the newest
/// copy, so an update archive wins). The textures that the particle rules of every other YPT name
/// (`ptfx_glow`, `ptfx_smoke_wispy_anim`, ...) live there, not in the YPT itself.
pub fn core_particle_textures(mgr: &cw_rpf::RpfManager) -> Option<Arc<TextureDictionary>> {
    let all = entries_named(mgr, "core.ypt");
    let e = all
        .iter()
        .rev()
        .find(|e| {
            e.path()
                .to_ascii_lowercase()
                .ends_with("\\ptfx.rpf\\core.ypt")
        })
        .or_else(|| all.last())?;
    let res = e.extract_resource().ok()?;
    ParticleEffectsList::from_resource(&res)
        .ok()?
        .texture_dictionary
        .map(Arc::new)
}

/// The sprite texture a particle rule names: its first texture shader variable with a name
/// (`diffusetexture`), as `(name hash, name)`.
pub fn rule_texture(rule: &ParticleRule) -> Option<(u32, String)> {
    rule.shader_vars.iter().find_map(|v| match &v.value {
        ShaderVarValue::Texture { hash, name } if !name.is_empty() || *hash != 0 => {
            Some((*hash, name.clone()))
        }
        _ => None,
    })
}

/// What the 3D page shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PreviewMode {
    Drawables,
    Effect,
}

/// The 3D page: the embedded drawables in a viewport (the model viewer's code path:
/// `convert_drawable`, `Renderer::upload_model`, `Viewport3d`), and a point-sprite preview of
/// the selected effect.
struct Preview3d {
    names: Vec<String>,
    drawables: Vec<ConvertedDrawable>,
    /// Uploaded models per drawable (`None` until first shown).
    ids: Vec<Option<Vec<ModelId>>>,
    mode: PreviewMode,
    sel: usize,
    show_all: bool,
    lod: usize,
    viewport: Viewport3d,
    scene: Scene,
    framed: bool,
    sim: ParticleSim,
    sim_effect: Option<usize>,
    playing: bool,
    texture_note: String,
    /// Free and re-upload the models (LOD changed).
    reupload: bool,
    /// Dictionaries the sprite textures are looked up in (the YPT's own, then `core.ypt`).
    tex_set: TextureSet,
    supports_bc: bool,
    /// Sprite texture of each particle rule.
    rule_tex: Vec<Option<(u32, String)>>,
    /// Quad model per sprite texture name hash (`None`: texture not found).
    sprite_models: HashMap<u32, Option<ModelId>>,
    /// Mode the viewport shading was last set for.
    shading_for: Option<PreviewMode>,
}

fn hash_name(h: u32) -> String {
    if h == 0 {
        return "0".into();
    }
    JenkIndex::global()
        .get(h)
        .unwrap_or_else(|| format!("0x{h:08X}"))
}

fn grid(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, rows: &[(&str, String)]) {
    egui::Grid::new(id)
        .num_columns(2)
        .striped(true)
        .show(ui, |ui| {
            for (k, v) in rows {
                ui.label(*k);
                ui.label(v);
                ui.end_row();
            }
        });
}

/// Show a keyframe property as a collapsing section with its keyframes.
pub fn keyframe_prop_ui(ui: &mut egui::Ui, kfp: &KeyframeProp, salt: usize) {
    let title = format!("{} ({} keyframes)", kfp.name(), kfp.values.len());
    egui::CollapsingHeader::new(title)
        .id_salt((kfp.name_hash, salt))
        .show(ui, |ui| {
            egui::Grid::new(("kf", kfp.name_hash, salt))
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("Time");
                    ui.strong("Value");
                    ui.end_row();
                    for v in &kfp.values {
                        ui.monospace(format!("{:.4}", v.time.x));
                        ui.monospace(format!(
                            "{:.4}, {:.4}, {:.4}, {:.4}",
                            v.value.x, v.value.y, v.value.z, v.value.w
                        ));
                        ui.end_row();
                    }
                });
        });
}

fn evolutions_ui(ui: &mut egui::Ui, evo: &Option<EvolutionList>, salt: usize) {
    if let Some(e) = evo
        && (!e.evolutions.is_empty() || e.evolved_keyframe_props > 0)
    {
        egui::CollapsingHeader::new(format!(
            "Evolutions ({} evolutions, {} evolved keyframe props)",
            e.evolutions.len(),
            e.evolved_keyframe_props
        ))
        .id_salt(("evo", salt))
        .show(ui, |ui| {
            for n in &e.evolutions {
                ui.label(n);
            }
            for (pi, p) in e.props.iter().enumerate() {
                egui::CollapsingHeader::new(format!(
                    "{} (blend mode {}, {} evolutions)",
                    p.name(),
                    p.blend_mode,
                    p.evolved.len()
                ))
                .id_salt(("evo_prop", salt, pi))
                .show(ui, |ui| {
                    for (ki, k) in p.evolved.iter().enumerate() {
                        let name = e
                            .evolutions
                            .get(k.evolution_id.max(0) as usize)
                            .map_or(String::new(), |n| format!(" {n}"));
                        egui::CollapsingHeader::new(format!(
                            "Evolution {}{name}{}: {} keyframes",
                            k.evolution_id,
                            if k.is_lod_evolution { " (LOD)" } else { "" },
                            k.keyframes.len()
                        ))
                        .id_salt(("evo_key", salt, pi, ki))
                        .show(ui, |ui| {
                            for kf in &k.keyframes {
                                ui.label(format!(
                                    "t={:.3}: {:.4} {:.4} {:.4} {:.4}",
                                    kf.time.x, kf.value.x, kf.value.y, kf.value.z, kf.value.w
                                ));
                            }
                        });
                    }
                });
            }
        });
    }
}

fn behaviours_ui(ui: &mut egui::Ui, title: &str, list: &[Behaviour], salt: usize) {
    if list.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(format!("{title} ({})", list.len()))
        .id_salt((title, salt))
        .show(ui, |ui| {
            for (i, b) in list.iter().enumerate() {
                egui::CollapsingHeader::new(format!(
                    "{} ({} keyframe props)",
                    b.kind.name(),
                    b.keyframe_props.len()
                ))
                .id_salt((title, salt, i))
                .show(ui, |ui| {
                    for (k, kfp) in b.keyframe_props.iter().enumerate() {
                        keyframe_prop_ui(ui, kfp, salt * 1000 + i * 50 + k);
                    }
                });
            }
        });
}

fn colour(c: u32) -> String {
    format!("0x{c:08X}")
}

fn effect_ui(ui: &mut egui::Ui, e: &EffectRule, goto: &mut Option<(Page, String)>) {
    ui.heading(&e.name);
    grid(
        ui,
        "effect_props",
        &[
            ("Name hash", format!("0x{:08X}", e.name_hash)),
            ("Ref count", e.ref_count.to_string()),
            ("File version", e.file_version.to_string()),
            ("Num loops", e.num_loops.to_string()),
            (
                "Sort events by distance",
                e.sort_events_by_distance.to_string(),
            ),
            ("Draw list ID", e.draw_list_id.to_string()),
            ("Is short lived", e.is_short_lived.to_string()),
            ("Has no shadows", e.has_no_shadows.to_string()),
            ("Random offset pos", format!("{:?}", e.random_offset_pos)),
            ("Pre update time", e.pre_update_time.to_string()),
            (
                "Pre update time interval",
                e.pre_update_time_interval.to_string(),
            ),
            (
                "Duration",
                format!("{} - {}", e.duration_min, e.duration_max),
            ),
            (
                "Playback rate scalar",
                format!(
                    "{} - {}",
                    e.playback_rate_scalar_min, e.playback_rate_scalar_max
                ),
            ),
            ("Viewport culling mode", e.viewport_culling_mode.to_string()),
            ("Distance culling mode", e.distance_culling_mode.to_string()),
            (
                "Viewport culling sphere",
                format!(
                    "{:?} r={}",
                    e.viewport_culling_sphere_offset, e.viewport_culling_sphere_radius
                ),
            ),
            (
                "Distance culling fade / cull",
                format!(
                    "{} / {}",
                    e.distance_culling_fade_dist, e.distance_culling_cull_dist
                ),
            ),
            (
                "LOD evo distance",
                format!("{} - {}", e.lod_evo_distance_min, e.lod_evo_distance_max),
            ),
            ("Collision range", e.collision_range.to_string()),
            (
                "Collision probe distance",
                e.collision_probe_distance.to_string(),
            ),
            ("Collision type", e.collision_type.to_string()),
            (
                "Share entity collisions",
                e.share_entity_collisions.to_string(),
            ),
            (
                "Only use BVH collisions",
                e.only_use_bvh_collisions.to_string(),
            ),
            ("Game flags", e.game_flags.to_string()),
            (
                "Colour tint max enable",
                e.colour_tint_max_enable.to_string(),
            ),
            ("Use data volume", e.use_data_volume.to_string()),
            ("Data volume type", e.data_volume_type.to_string()),
            ("Zoom level", e.zoom_level.to_string()),
        ],
    );
    ui.separator();
    ui.strong(format!("Event emitters ({})", e.event_emitters.len()));
    for (i, ev) in e.event_emitters.iter().enumerate() {
        let kind = if ev.event_type == 0 {
            "Emitter"
        } else {
            "Effect"
        };
        egui::CollapsingHeader::new(format!(
            "#{} {kind}: {} / {}",
            ev.index, ev.emitter_rule_name, ev.particle_rule_name
        ))
        .id_salt(("event", i))
        .default_open(e.event_emitters.len() <= 4)
        .show(ui, |ui| {
            grid(
                ui,
                ("event_props", i),
                &[
                    ("Event type", ev.event_type.to_string()),
                    (
                        "Start / end ratio",
                        format!("{} - {}", ev.start_ratio, ev.end_ratio),
                    ),
                    (
                        "Playback rate scalar",
                        format!(
                            "{} - {}",
                            ev.playback_rate_scalar_min, ev.playback_rate_scalar_max
                        ),
                    ),
                    (
                        "Zoom scalar",
                        format!("{} - {}", ev.zoom_scalar_min, ev.zoom_scalar_max),
                    ),
                    (
                        "Colour tint",
                        format!(
                            "{} - {}",
                            colour(ev.colour_tint_min),
                            colour(ev.colour_tint_max)
                        ),
                    ),
                ],
            );
            ui.horizontal(|ui| {
                if !ev.emitter_rule_name.is_empty()
                    && ui
                        .link(format!("Emitter rule: {}", ev.emitter_rule_name))
                        .clicked()
                {
                    *goto = Some((Page::Emitters, ev.emitter_rule_name.clone()));
                }
                if !ev.particle_rule_name.is_empty()
                    && ui
                        .link(format!("Particle rule: {}", ev.particle_rule_name))
                        .clicked()
                {
                    *goto = Some((Page::Particles, ev.particle_rule_name.clone()));
                }
            });
            evolutions_ui(ui, &ev.evolution_list, i);
        });
    }
    ui.separator();
    ui.strong("Keyframe properties");
    for (i, k) in e.keyframe_props.iter().enumerate() {
        keyframe_prop_ui(ui, k, 100 + i);
    }
    evolutions_ui(ui, &e.evolution_list, 999);
}

fn particle_ui(ui: &mut egui::Ui, r: &ParticleRule, goto: &mut Option<(Page, String)>) {
    ui.heading(&r.name);
    grid(
        ui,
        "particle_props",
        &[
            ("Name hash", format!("0x{:08X}", r.name_hash)),
            ("Ref count", r.ref_count.to_string()),
            ("File version", r.file_version.to_string()),
            ("Cull mode", r.cull_mode.to_string()),
            ("Blend set", r.blend_set.to_string()),
            ("Lighting mode", r.lighting_mode.to_string()),
            ("Depth write", r.depth_write.to_string()),
            ("Depth test", r.depth_test.to_string()),
            ("Alpha blend", r.alpha_blend.to_string()),
            (
                "Tex frame IDs",
                format!("{} - {}", r.tex_frame_id_min, r.tex_frame_id_max),
            ),
            ("Shader file", r.shader_file.clone()),
            ("Shader technique", r.shader_technique.clone()),
            (
                "Shader technique ID",
                r.shader_template_technique_id.to_string(),
            ),
            (
                "Shader template hash",
                hash_name(r.shader_template_hash_name),
            ),
            ("Diffuse mode", r.diffuse_mode.to_string()),
            ("Projection mode", r.projection_mode.to_string()),
            ("Is lit", r.is_lit.to_string()),
            ("Is soft", r.is_soft.to_string()),
            ("Is screen space", r.is_screen_space.to_string()),
            ("Is refract", r.is_refract.to_string()),
            ("Is normal spec", r.is_normal_spec.to_string()),
            ("Sort type", r.sort_type.to_string()),
            ("Draw type", r.draw_type.to_string()),
            ("Flags", r.flags.to_string()),
            ("Runtime flags", r.runtime_flags.to_string()),
        ],
    );
    for (label, sp) in [
        ("Effect spawner at ratio", &r.effect_spawner_at_ratio),
        (
            "Effect spawner on collision",
            &r.effect_spawner_on_collision,
        ),
    ] {
        if sp.effect_rule_name.is_empty() {
            continue;
        }
        ui.separator();
        ui.strong(label);
        if ui
            .link(format!("Effect rule: {}", sp.effect_rule_name))
            .clicked()
        {
            *goto = Some((Page::Effects, sp.effect_rule_name.clone()));
        }
        grid(
            ui,
            label,
            &[
                (
                    "Duration scalar",
                    format!("{} - {}", sp.duration_scalar_min, sp.duration_scalar_max),
                ),
                (
                    "Playback rate scalar",
                    format!(
                        "{} - {}",
                        sp.playback_rate_scalar_min, sp.playback_rate_scalar_max
                    ),
                ),
                (
                    "Zoom scalar",
                    format!("{} - {}", sp.zoom_scalar_min, sp.zoom_scalar_max),
                ),
                ("Trigger info", sp.trigger_info.to_string()),
                ("Inherits point life", sp.inherits_point_life.to_string()),
                ("Tracks point pos", sp.tracks_point_pos.to_string()),
                ("Tracks point dir", sp.tracks_point_dir.to_string()),
                ("Tracks point neg dir", sp.tracks_point_neg_dir.to_string()),
            ],
        );
    }
    ui.separator();
    ui.strong("Behaviours");
    behaviours_ui(ui, "All behaviours", &r.all_behaviours, 1);
    behaviours_ui(ui, "Init behaviours", &r.init_behaviours, 2);
    behaviours_ui(ui, "Update behaviours", &r.update_behaviours, 3);
    behaviours_ui(
        ui,
        "Update finalize behaviours",
        &r.update_finalize_behaviours,
        4,
    );
    behaviours_ui(ui, "Draw behaviours", &r.draw_behaviours, 5);
    if !r.shader_vars.is_empty() {
        ui.separator();
        ui.strong(format!("Shader variables ({})", r.shader_vars.len()));
        egui::Grid::new("shader_vars").striped(true).show(ui, |ui| {
            ui.strong("Name");
            ui.strong("Type");
            ui.strong("Value");
            ui.end_row();
            for v in &r.shader_vars {
                ui.label(hash_name(v.name_hash));
                ui.label(v.type_name());
                match &v.value {
                    ShaderVarValue::Vector(x) => {
                        ui.monospace(format!("{:.4}, {:.4}, {:.4}, {:.4}", x.x, x.y, x.z, x.w));
                    }
                    ShaderVarValue::Texture { hash, name } => {
                        ui.label(format!("{name} ({})", hash_name(*hash)));
                    }
                    ShaderVarValue::Keyframe(items) => {
                        ui.label(format!("{} keyframes", items.len()));
                    }
                    ShaderVarValue::Unknown => {
                        ui.label("?");
                    }
                }
                ui.end_row();
            }
        });
    }
    if !r.drawables.is_empty() {
        ui.separator();
        ui.strong(format!("Drawables ({})", r.drawables.len()));
        for d in &r.drawables {
            if ui
                .link(format!(
                    "{} (box {:.2} x {:.2} x {:.2}, radius {:.2})",
                    if d.name.is_empty() {
                        hash_name(d.name_hash)
                    } else {
                        d.name.clone()
                    },
                    d.bound_box_width,
                    d.bound_box_height,
                    d.bound_box_depth,
                    d.bounding_sphere_radius
                ))
                .clicked()
            {
                *goto = Some((Page::Drawables, format!("#{}", d.name_hash)));
            }
        }
    }
    if !r.bias_links.is_empty() {
        ui.separator();
        ui.strong(format!("Bias links ({})", r.bias_links.len()));
        for b in &r.bias_links {
            ui.label(format!(
                "{} (random index {}, {} props)",
                b.name,
                b.random_index,
                b.keyframe_prop_ids.len()
            ));
        }
    }
}

fn domain_ui(ui: &mut egui::Ui, label: &str, d: &Option<Domain>, salt: usize) {
    let Some(d) = d else { return };
    egui::CollapsingHeader::new(format!("{label} domain: {}", d.type_name()))
        .id_salt(("domain", salt))
        .show(ui, |ui| {
            grid(
                ui,
                ("domain_props", salt),
                &[
                    ("Index", d.index.to_string()),
                    ("World space", d.is_world_space.to_string()),
                    ("Point relative", d.is_point_relative.to_string()),
                    ("Creation relative", d.is_creation_relative.to_string()),
                    ("Target relative", d.is_target_relative.to_string()),
                ],
            );
            for (i, k) in d.keyframe_props.iter().enumerate() {
                keyframe_prop_ui(ui, k, 500 + salt * 10 + i);
            }
        });
}

fn emitter_ui(ui: &mut egui::Ui, e: &EmitterRule) {
    ui.heading(&e.name);
    grid(
        ui,
        "emitter_props",
        &[
            ("Name hash", format!("0x{:08X}", e.name_hash)),
            ("Ref count", e.ref_count.to_string()),
            ("File version", e.file_version.to_string()),
            ("Is one shot", e.is_one_shot.to_string()),
        ],
    );
    ui.separator();
    domain_ui(ui, "Creation", &e.creation_domain, 1);
    domain_ui(ui, "Target", &e.target_domain, 2);
    domain_ui(ui, "Attractor", &e.attractor_domain, 3);
    ui.separator();
    ui.strong("Keyframe properties");
    for (i, k) in e.keyframe_props.iter().enumerate() {
        keyframe_prop_ui(ui, k, 900 + i);
    }
}

impl ParticlesViewer {
    /// Parse a YPT file.
    pub fn new(file: &LoadedFile, ocx: &OpenCtx) -> Result<Self, String> {
        let res = file.resource()?;
        let list =
            ParticleEffectsList::from_resource(res).map_err(|e| format!("{}: {e}", file.name))?;
        let textures = list.texture_dictionary.as_ref().and_then(|d| {
            (!d.textures.is_empty())
                .then(|| TextureViewer::from_textures(file.name.clone(), d.textures.clone()))
        });
        let core = ocx.manager.as_deref().and_then(core_particle_textures);
        let preview = Preview3d::build(&list, core, ocx.supports_bc);
        Ok(Self {
            name: file.name.clone(),
            list,
            page: Page::Effects,
            filter: String::new(),
            sel: [0; 4],
            textures,
            preview,
        })
    }

    fn items(&self, page: Page) -> Vec<(usize, String)> {
        let q = self.filter.to_lowercase();
        let keep = |s: &str| q.is_empty() || s.to_lowercase().contains(&q);
        match page {
            Page::Effects => self
                .list
                .effect_rules
                .iter()
                .enumerate()
                .filter(|(_, e)| keep(&e.name))
                .map(|(i, e)| (i, e.name.clone()))
                .collect(),
            Page::Particles => self
                .list
                .particle_rules
                .iter()
                .enumerate()
                .filter(|(_, e)| keep(&e.name))
                .map(|(i, e)| (i, e.name.clone()))
                .collect(),
            Page::Emitters => self
                .list
                .emitter_rules
                .iter()
                .enumerate()
                .filter(|(_, e)| keep(&e.name))
                .map(|(i, e)| (i, e.name.clone()))
                .collect(),
            Page::Drawables => self
                .list
                .drawable_hashes
                .iter()
                .enumerate()
                .map(|(i, &h)| (i, hash_name(h)))
                .filter(|(_, n)| keep(n))
                .collect(),
            Page::Textures | Page::View3d => Vec::new(),
        }
    }

    fn goto(&mut self, page: Page, name: &str) {
        let idx = match page {
            Page::Effects => self
                .list
                .effect_rules
                .iter()
                .position(|e| e.name.eq_ignore_ascii_case(name)),
            Page::Particles => self
                .list
                .particle_rules
                .iter()
                .position(|e| e.name.eq_ignore_ascii_case(name)),
            Page::Emitters => self
                .list
                .emitter_rules
                .iter()
                .position(|e| e.name.eq_ignore_ascii_case(name)),
            Page::Drawables => {
                let h: Option<u32> = name.strip_prefix('#').and_then(|s| s.parse().ok());
                h.and_then(|h| self.list.drawable_hashes.iter().position(|&x| x == h))
            }
            Page::Textures | Page::View3d => None,
        };
        if let Some(i) = idx {
            self.page = page;
            self.filter.clear();
            self.sel[page as usize] = i;
        }
    }

    fn list_ui(&mut self, ui: &mut egui::Ui) {
        let items = self.items(self.page);
        ui.horizontal(|ui| {
            ui.label("Filter");
            ui.text_edit_singleline(&mut self.filter);
        });
        ui.label(format!("{} items", items.len()));
        let p = self.page as usize;
        let row_h = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
        egui::ScrollArea::vertical()
            .id_salt("particles_scroll_1")
            .auto_shrink([false; 2])
            .show_rows(ui, row_h, items.len(), |ui, range| {
                for (idx, name) in &items[range] {
                    if ui.selectable_label(self.sel[p] == *idx, name).clicked() {
                        self.sel[p] = *idx;
                    }
                }
            });
    }

    fn detail_ui(&mut self, ui: &mut egui::Ui) {
        let mut goto = None;
        let p = self.page as usize;
        egui::ScrollArea::both()
            .id_salt("particles_scroll_2")
            .auto_shrink([false; 2])
            .show(ui, |ui| match self.page {
                Page::Effects => match self.list.effect_rules.get(self.sel[p]) {
                    Some(e) => effect_ui(ui, e, &mut goto),
                    None => {
                        ui.label("No effects");
                    }
                },
                Page::Particles => match self.list.particle_rules.get(self.sel[p]) {
                    Some(e) => particle_ui(ui, e, &mut goto),
                    None => {
                        ui.label("No particle rules");
                    }
                },
                Page::Emitters => match self.list.emitter_rules.get(self.sel[p]) {
                    Some(e) => emitter_ui(ui, e),
                    None => {
                        ui.label("No emitter rules");
                    }
                },
                Page::Drawables => match self.list.drawables.get(self.sel[p]) {
                    Some(Some(d)) => {
                        let h = self
                            .list
                            .drawable_hashes
                            .get(self.sel[p])
                            .copied()
                            .unwrap_or(0);
                        ui.heading(hash_name(h));
                        let models: usize = d.all_models().count();
                        let geoms: usize = d.all_models().map(|m| m.geometries.len()).sum();
                        grid(
                            ui,
                            "drawable_props",
                            &[
                                ("Name hash", format!("0x{h:08X}")),
                                ("Models", models.to_string()),
                                ("Geometries", geoms.to_string()),
                                ("Bounding box min", format!("{:?}", d.bounding_box_min)),
                                ("Bounding box max", format!("{:?}", d.bounding_box_max)),
                                (
                                    "Bounding sphere",
                                    format!(
                                        "{:?} r={}",
                                        d.bounding_center, d.bounding_sphere_radius
                                    ),
                                ),
                                (
                                    "LOD distances",
                                    format!(
                                        "{} / {} / {} / {}",
                                        d.lod_dist_high,
                                        d.lod_dist_med,
                                        d.lod_dist_low,
                                        d.lod_dist_vlow
                                    ),
                                ),
                                (
                                    "Shaders",
                                    d.shader_group
                                        .as_ref()
                                        .map_or(0, |s| s.shaders.len())
                                        .to_string(),
                                ),
                            ],
                        );
                        let users: Vec<&str> = self
                            .list
                            .particle_rules
                            .iter()
                            .filter(|r| r.drawables.iter().any(|x| x.name_hash == h))
                            .map(|r| r.name.as_str())
                            .collect();
                        if !users.is_empty() {
                            ui.separator();
                            ui.strong("Used by particle rules");
                            for u in users {
                                if ui.link(u).clicked() {
                                    goto = Some((Page::Particles, u.to_string()));
                                }
                            }
                        }
                    }
                    Some(None) => {
                        ui.label("(empty slot)");
                    }
                    None => {
                        ui.label("No drawables");
                    }
                },
                Page::Textures | Page::View3d => {}
            });
        if let Some((page, name)) = goto {
            self.goto(page, &name);
        }
    }
}

impl Preview3d {
    /// Convert the drawables of a particle list (blocking; runs on the loading thread).
    fn build(
        list: &ParticleEffectsList,
        core: Option<Arc<TextureDictionary>>,
        supports_bc: bool,
    ) -> Self {
        let mut set = TextureSet::default();
        if let Some(d) = &list.texture_dictionary {
            set.add(OWN_TXD, Arc::new(d.clone()));
        }
        // the drawables use only the embedded textures (CodeWalker: "ypt's apparently only use
        // embedded textures"); the sprites of the particle rules also find the shared dictionary
        let mut sprite_set = TextureSet {
            dicts: set.dicts.clone(),
        };
        if let Some(c) = core {
            sprite_set.add(CORE_TXD, c);
        }
        let mut tex = TextureCtx {
            set: &set,
            supports_bc,
            emitted: Default::default(),
            sources: Default::default(),
            known: None,
        };
        let (mut names, mut drawables) = (Vec::new(), Vec::new());
        for (i, d) in list.drawables.iter().enumerate() {
            let Some(base) = d else { continue };
            let name = hash_name(list.drawable_hashes.get(i).copied().unwrap_or(0));
            let group = base.shader_group.as_ref();
            let shader_for = |g: &cw_resource::drawable::DrawableGeometry| {
                group?.shaders.get(g.shader_id as usize)
            };
            drawables.push(convert_drawable(&name, base, &shader_for, &mut tex, None));
            names.push(name);
        }
        let n = drawables.len();
        let rule_tex: Vec<Option<(u32, String)>> =
            list.particle_rules.iter().map(rule_texture).collect();
        let named = rule_tex.iter().flatten().count();
        let found = rule_tex
            .iter()
            .flatten()
            .filter(|(h, n)| sprite_set.contains(n, *h))
            .count();
        let texture_note = format!(
            "{} embedded textures; sprite textures found for {found} of {named} particle rules",
            set.texture_count()
        );
        Self {
            tex_set: sprite_set,
            supports_bc,
            rule_tex,
            sprite_models: HashMap::new(),
            shading_for: None,
            names,
            drawables,
            ids: vec![None; n],
            mode: PreviewMode::Drawables,
            sel: 0,
            show_all: false,
            lod: 0,
            viewport: Viewport3d::orbit(),
            scene: Scene::default(),
            framed: false,
            sim: ParticleSim::new(),
            sim_effect: None,
            playing: true,
            texture_note,
            reupload: false,
        }
    }

    fn free_gpu(&mut self, renderer: &mut Renderer) {
        for ids in self.ids.iter_mut() {
            for id in ids.take().into_iter().flatten() {
                renderer.remove_model(id);
            }
        }
        for (_, id) in self.sprite_models.drain() {
            if let Some(id) = id {
                renderer.remove_model(id);
            }
        }
    }

    /// Quad model of a sprite texture (uploaded on first use). `None` when the texture is in
    /// none of the dictionaries.
    fn sprite_model(&mut self, renderer: &mut Renderer, tex: &(u32, String)) -> Option<ModelId> {
        if let Some(m) = self.sprite_models.get(&tex.0) {
            return *m;
        }
        let model = self.tex_set.find(&tex.1, tex.0).and_then(|(dh, t)| {
            let th = if t.name_hash != 0 { t.name_hash } else { tex.0 };
            let diffuse = texture_input(t, Some(texture_key(dh, th)), self.supports_bc).ok()?;
            let mesh = MeshInput {
                positions: vec![
                    Vec3::new(-0.5, 0.0, -0.5),
                    Vec3::new(0.5, 0.0, -0.5),
                    Vec3::new(0.5, 0.0, 0.5),
                    Vec3::new(-0.5, 0.0, 0.5),
                ],
                normals: vec![Vec3::NEG_Y; 4],
                uvs: vec![
                    Vec2::new(0.0, 1.0),
                    Vec2::new(1.0, 1.0),
                    Vec2::new(1.0, 0.0),
                    Vec2::new(0.0, 0.0),
                ],
                indices: vec![0, 1, 2, 0, 2, 3],
                material: MaterialInput {
                    diffuse: Some(diffuse),
                    alpha_mode: AlphaMode::Blend,
                    ..Default::default()
                },
                ..Default::default()
            };
            Some(renderer.upload_model(&ModelInput { meshes: vec![mesh] }))
        });
        self.sprite_models.insert(tex.0, model);
        model
    }

    /// Switch the simulation to another effect: restart it with all evolutions at 0.
    fn select_effect(&mut self, list: &ParticleEffectsList, effect: usize) {
        if self.sim_effect == Some(effect) {
            return;
        }
        self.sim.reset();
        self.sim_effect = Some(effect);
        let n = list
            .effect_rules
            .get(effect)
            .map_or(0, |e| evolution_names(e).len());
        self.sim.evolutions = vec![0.0; n];
        self.sim.lod_evolution = 0.0;
    }

    fn ensure_uploaded(&mut self, renderer: &mut Renderer, d: usize) {
        if self.ids[d].is_some() {
            return;
        }
        let lod = self.drawables[d].best_lod(self.lod).unwrap_or(0);
        let mut ids = Vec::new();
        for m in self.drawables[d].lods[lod].iter() {
            for g in &m.geometries {
                if !g.mesh.positions.is_empty() {
                    ids.push(renderer.upload_model(&ModelInput {
                        meshes: vec![g.mesh.clone()],
                    }));
                }
            }
        }
        self.ids[d] = Some(ids);
    }

    fn visible(&self) -> Vec<usize> {
        if self.drawables.is_empty() {
            Vec::new()
        } else if self.show_all {
            (0..self.drawables.len()).collect()
        } else {
            vec![self.sel.min(self.drawables.len() - 1)]
        }
    }

    fn build_scene(&mut self, renderer: &mut Renderer, list: &ParticleEffectsList, effect: usize) {
        self.scene.clear();
        let mut bounds = Aabb::EMPTY;
        if self.mode == PreviewMode::Drawables {
            // laid out in a row when showing all of them
            let mut x = 0.0f32;
            for d in self.visible() {
                self.ensure_uploaded(renderer, d);
                let (mn, mx) = self.drawables[d].bbox;
                let width = if mn.cmple(mx).all() {
                    (mx - mn).x.max(0.1)
                } else {
                    1.0
                };
                let tr = if self.show_all {
                    Mat4::from_translation(Vec3::new(x - mn.x, 0.0, 0.0))
                } else {
                    Mat4::IDENTITY
                };
                x += width * 1.2;
                for id in self.ids[d].iter().flatten() {
                    self.scene.instances.push(cw_render::Instance::new(*id, tr));
                    if let Some(b) = renderer.model_aabb(*id) {
                        bounds = bounds.union(&b.transformed(&tr));
                    }
                }
            }
        } else if let Some(rule) = list.effect_rules.get(effect) {
            self.select_effect(list, effect);
            let (right, up, fwd) = {
                let cam = &self.viewport.camera;
                (cam.right(), cam.up(), cam.forward())
            };
            for s in self.sim.sprites(list, rule) {
                let tex = self.rule_tex.get(s.rule).cloned().flatten();
                let model = tex.and_then(|t| self.sprite_model(renderer, &t));
                if let Some(id) = model {
                    // textured billboard facing the camera, tinted by the particle colour
                    let tr = Mat4::from_cols(
                        (right * s.size[0]).extend(0.0),
                        fwd.extend(0.0),
                        (up * s.size[1]).extend(0.0),
                        s.pos.extend(1.0),
                    );
                    let mut inst = cw_render::Instance::new(id, tr);
                    inst.tint = [s.colour[0], s.colour[1], s.colour[2], s.colour[3]];
                    inst.cast_shadow = false;
                    self.scene.instances.push(inst);
                    let h = (right * s.size[0] + up * s.size[1]) * 0.5;
                    bounds = bounds.union(&Aabb::from_points([s.pos - h, s.pos + h]));
                    continue;
                }
                let hw = right * (s.size[0] * 0.5);
                let hh = up * (s.size[1] * 0.5);
                let c = [
                    (s.colour[0].clamp(0.0, 1.0) * 255.0) as u8,
                    (s.colour[1].clamp(0.0, 1.0) * 255.0) as u8,
                    (s.colour[2].clamp(0.0, 1.0) * 255.0) as u8,
                    (s.colour[3].clamp(0.0, 1.0) * 255.0).max(110.0) as u8,
                ];
                let (a, b, cc, d) = (
                    s.pos - hw - hh,
                    s.pos + hw - hh,
                    s.pos + hw + hh,
                    s.pos - hw + hh,
                );
                self.scene.add_triangle(a, b, cc, c);
                self.scene.add_triangle(a, cc, d, c);
                bounds = bounds.union(&Aabb::from_points([a, cc]));
            }
            // keep the view at a sensible distance even for small effects
            bounds = bounds.union(&Aabb::from_points([Vec3::splat(-1.5), Vec3::splat(1.5)]));
            // an axis cross at the origin
            for (axis, col) in [
                (Vec3::X, [255, 60, 60, 255]),
                (Vec3::Y, [60, 255, 60, 255]),
                (Vec3::Z, [80, 120, 255, 255]),
            ] {
                self.scene.add_line(Vec3::ZERO, axis * 0.5, col);
            }
        }
        if self.shading_for != Some(self.mode) {
            // sprites carry their own colour: flat shading for them, sun lighting for the models
            self.shading_for = Some(self.mode);
            self.viewport.options.shading = if self.mode == PreviewMode::Effect {
                Shading::Unlit
            } else {
                Shading::Lit
            };
        }
        if !self.framed && bounds.is_valid() {
            self.framed = true;
            self.viewport.camera.frame_aabb(&bounds);
            self.viewport.options.grid_z = bounds.min.z;
        }
    }

    /// Sliders for the evolutions of the selected effect: they change the keyframe properties of
    /// the event emitters' evolved lists live.
    fn evolutions_panel(&mut self, ui: &mut egui::Ui, list: &ParticleEffectsList, effect: usize) {
        let Some(rule) = list.effect_rules.get(effect) else {
            return;
        };
        self.select_effect(list, effect);
        let names = evolution_names(rule);
        let evolved = rule
            .event_emitters
            .iter()
            .filter_map(|e| e.evolution_list.as_ref())
            .map(|l| l.props.len())
            .sum::<usize>();
        let has_lod = rule
            .event_emitters
            .iter()
            .filter_map(|e| e.evolution_list.as_ref())
            .flat_map(|l| l.props.iter())
            .flat_map(|p| p.evolved.iter())
            .any(|k| k.is_lod_evolution);
        if names.is_empty() && !has_lod {
            ui.label("No evolutions");
            return;
        }
        ui.separator();
        ui.strong(format!("Evolutions ({evolved} evolved properties)"));
        self.sim.evolutions.resize(names.len(), 0.0);
        for (i, n) in names.iter().enumerate() {
            ui.add(egui::Slider::new(&mut self.sim.evolutions[i], 0.0..=1.0).text(n));
        }
        if has_lod {
            ui.add(
                egui::Slider::new(&mut self.sim.lod_evolution, 0.0..=1.0).text("LOD (distance)"),
            );
        }
        if ui.button("Reset evolutions").clicked() {
            self.sim.evolutions.iter_mut().for_each(|v| *v = 0.0);
            self.sim.lod_evolution = 0.0;
        }
    }

    fn ui(
        &mut self,
        ui: &mut egui::Ui,
        cx: &mut ViewCtx<'_>,
        list: &ParticleEffectsList,
        effect: usize,
    ) {
        egui::Panel::left("ypt_3d_side")
            .resizable(true)
            .default_size(260.0)
            .size_range(120.0..=700.0)
            .show(ui, |ui| {
                super::panel_scroll(ui, "ypt_3d_side_scroll", |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(self.mode == PreviewMode::Drawables, "Drawables")
                            .clicked()
                        {
                            self.mode = PreviewMode::Drawables;
                            self.framed = false;
                        }
                        if ui
                            .selectable_label(self.mode == PreviewMode::Effect, "Effect sprites")
                            .clicked()
                        {
                            self.mode = PreviewMode::Effect;
                            self.framed = false;
                        }
                    });
                    ui.separator();
                    match self.mode {
                        PreviewMode::Drawables => {
                            ui.label(&self.texture_note);
                            if ui.checkbox(&mut self.show_all, "Show all").changed() {
                                self.framed = false;
                            }
                            ui.horizontal(|ui| {
                                ui.label("LOD");
                                let mut changed = false;
                                for (i, n) in ["High", "Med", "Low", "VLow"].iter().enumerate() {
                                    changed |= ui.selectable_value(&mut self.lod, i, *n).changed();
                                }
                                if changed {
                                    self.reupload = true;
                                }
                            });
                            ui.separator();
                            ui.scope(|ui| {
                                for (i, n) in self.names.iter().enumerate() {
                                    if ui.selectable_label(self.sel == i, n).clicked() {
                                        self.sel = i;
                                        self.framed = false;
                                    }
                                }
                            });
                        }
                        PreviewMode::Effect => {
                            match list.effect_rules.get(effect) {
                                Some(e) => {
                                    ui.strong(&e.name);
                                    ui.label("(select another on the Effects page)");
                                    ui.label(format!("{} event emitters", e.event_emitters.len()));
                                }
                                None => {
                                    ui.label("No effects");
                                }
                            }
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut self.playing, "Playing");
                                if ui.button("Restart").clicked() {
                                    self.sim.reset();
                                }
                            });
                            ui.label(format!("{} particles", self.sim.len()));
                            self.evolutions_panel(ui, list, effect);
                            ui.small(
                                "Approximate preview: sprites from the emitter and particle rules \
                             (spawn rate, domains, speed, acceleration, size, colour) with the \
                             rule's texture. CodeWalker has no particle preview; it shows only the \
                             drawables and the data.",
                            );
                        }
                    }
                })
            });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let Some(renderer) = cx.renderer.as_deref_mut() else {
                ui.label("3D rendering is not available (no wgpu device).");
                return;
            };
            if self.mode == PreviewMode::Effect {
                if self.playing
                    && let Some(rule) = list.effect_rules.get(effect)
                {
                    let dt = ui.input(|i| i.stable_dt);
                    self.sim.step(list, rule, dt);
                }
                ui.ctx().request_repaint();
            } else if self.drawables.is_empty() {
                ui.label("This particle file has no drawables.");
                return;
            }
            if std::mem::take(&mut self.reupload) {
                self.free_gpu(renderer);
            }
            self.build_scene(renderer, list, effect);
            self.viewport.show(ui, renderer, &self.scene);
        });
    }
}

impl Viewer for ParticlesViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        egui::ScrollArea::horizontal()
            .id_salt("ypt_pages_scroll")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (page, label, n) in [
                        (Page::Effects, "Effects", self.list.effect_rules.len()),
                        (
                            Page::Particles,
                            "Particle rules",
                            self.list.particle_rules.len(),
                        ),
                        (
                            Page::Emitters,
                            "Emitter rules",
                            self.list.emitter_rules.len(),
                        ),
                        (Page::Drawables, "Drawables", self.list.drawables.len()),
                        (Page::View3d, "3D view", self.preview.drawables.len()),
                        (
                            Page::Textures,
                            "Textures",
                            self.list
                                .texture_dictionary
                                .as_ref()
                                .map_or(0, |t| t.textures.len()),
                        ),
                    ] {
                        if ui
                            .selectable_label(self.page == page, format!("{label} ({n})"))
                            .clicked()
                        {
                            self.page = page;
                        }
                    }
                    ui.separator();
                    ui.label(format!("Effects list: {}", self.list.name));
                });
            });
        ui.separator();
        if self.page == Page::Textures {
            match &mut self.textures {
                Some(t) => t.ui(ui, cx),
                None => {
                    ui.label("This particle file has no textures.");
                }
            }
            return;
        }
        if self.page == Page::View3d {
            let sel_effect = self.sel[0];
            self.preview.ui(ui, cx, &self.list, sel_effect);
            return;
        }
        egui::Panel::left("ypt_list")
            .resizable(true)
            .default_size(280.0)
            .size_range(120.0..=800.0)
            .show(ui, |ui| self.list_ui(ui));
        egui::CentralPanel::default().show(ui, |ui| self.detail_ui(ui));
    }

    fn on_close(&mut self, mut renderer: Option<&mut cw_render::Renderer>) {
        if let Some(t) = &mut self.textures {
            t.on_close(renderer.as_deref_mut());
        }
        if let Some(r) = renderer {
            self.preview.free_gpu(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_render::{Renderer, wgpu};
    use cw_rpf::RpfManager;

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        use std::task::{Context, Poll, Waker};
        let mut f = Box::pin(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }

    fn headless() -> Option<Renderer> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter =
            block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: cw_render::optional_features() & adapter.features(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .ok()?;
        Some(Renderer::from_device(device, queue))
    }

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

    fn lit_pixels(img: &[u8]) -> usize {
        img.chunks(4)
            .filter(|p| (p[0] as u32 + p[1] as u32 + p[2] as u32) > 90)
            .count()
    }

    /// Real YPT files: the embedded drawables render in the 3D page, and the sprite preview of
    /// an effect puts particles on screen. PNGs go to `$YPT_PNG_DIR` when set.
    #[test]
    #[ignore = "needs the game and a GPU"]
    fn real_ypt_3d_preview() {
        let (Some(mgr), Some(mut r)) = (manager(), headless()) else {
            eprintln!("no game or no GPU; skipping");
            return;
        };
        let (w, h) = (480u32, 360u32);
        let target = r.create_target(w, h);
        let mut with_drawables = 0;
        let mut shown = 0;
        let mut sprites_shown = 0;
        let mut total = 0;
        let want = ["core", "veh_", "weap", "scr_"];
        let core = core_particle_textures(&mgr);
        assert!(core.is_some(), "ptfx.rpf core.ypt textures");
        let mut textured_sprites = 0;
        for e in mgr.iter_entries() {
            if !e.name().to_ascii_lowercase().ends_with(".ypt") {
                continue;
            }
            total += 1;
            let Ok(res) = e.extract_resource() else {
                continue;
            };
            let Ok(list) = ParticleEffectsList::from_resource(&res) else {
                continue;
            };
            let n_draw = list.drawables.iter().flatten().count();
            let is_wanted = want
                .iter()
                .any(|w| e.name().to_ascii_lowercase().starts_with(w));
            if n_draw == 0 && !is_wanted {
                continue;
            }
            if n_draw > 0 {
                with_drawables += 1;
            }
            let mut p = Preview3d::build(&list, core.clone(), r.supports_bc());
            // pick the effect with the most event emitters for the sprite test
            let eff = list
                .effect_rules
                .iter()
                .enumerate()
                .max_by_key(|(_, e)| e.event_emitters.len())
                .map(|(i, _)| i)
                .unwrap_or(0);
            let save = |name: &str, img: &[u8]| {
                if let Ok(dir) = std::env::var("YPT_PNG_DIR") {
                    let im = image::RgbaImage::from_raw(w, h, img.to_vec()).unwrap();
                    let _ = im.save(std::path::Path::new(&dir).join(name));
                }
            };
            if !p.drawables.is_empty() && shown < 3 {
                p.mode = PreviewMode::Drawables;
                p.build_scene(&mut r, &list, eff);
                if !p.scene.instances.is_empty() {
                    r.render(&target, &p.viewport.camera, &p.scene, &p.viewport.options);
                    let img = r.read_pixels(&target);
                    let lit = lit_pixels(&img);
                    println!(
                        "{}: {} drawables, {} instances, {lit} lit px",
                        e.name(),
                        p.drawables.len(),
                        p.scene.instances.len()
                    );
                    save(&format!("ypt_{}.png", e.name()), &img);
                    assert!(lit > 100, "{} renders", e.name());
                    shown += 1;
                }
            }
            if sprites_shown < 3 && !list.effect_rules.is_empty() {
                p.mode = PreviewMode::Effect;
                p.framed = false;
                let rule = &list.effect_rules[eff];
                for _ in 0..90 {
                    p.sim.step(&list, rule, 1.0 / 30.0);
                }
                p.sim_effect = Some(eff);
                if !p.sim.is_empty() {
                    p.build_scene(&mut r, &list, eff);
                    textured_sprites += p.scene.instances.len();
                    r.render(&target, &p.viewport.camera, &p.scene, &p.viewport.options);
                    let img = r.read_pixels(&target);
                    println!(
                        "{} effect {}: {} particles, {} lit px",
                        e.name(),
                        rule.name,
                        p.sim.len(),
                        lit_pixels(&img)
                    );
                    save(&format!("ypt_{}_{}.png", e.name(), rule.name), &img);
                    sprites_shown += 1;
                }
            }
            p.free_gpu(&mut r);
            if shown >= 3 && sprites_shown >= 3 {
                break;
            }
        }
        println!("{total} ypt files, {with_drawables} with drawables checked");
        assert!(shown > 0, "at least one YPT with drawables rendered");
        assert!(
            textured_sprites > 0,
            "sprites are drawn with their textures"
        );
    }

    /// Real effects: the textured billboards of the sprite preview change the picture (the same
    /// scene without the sprite instances renders differently). PNGs go to `$YPT_PNG_DIR`.
    #[test]
    #[ignore = "needs the game and a GPU"]
    fn real_ypt_textured_sprites_render() {
        let (Some(mgr), Some(mut r)) = (manager(), headless()) else {
            eprintln!("no game or no GPU; skipping");
            return;
        };
        let (w, h) = (480u32, 360u32);
        let target = r.create_target(w, h);
        let core = core_particle_textures(&mgr);
        let mut shown = 0;
        'files: for e in mgr.iter_entries() {
            let n = e.name().to_ascii_lowercase();
            if !n.ends_with(".ypt") || !(n.starts_with("scr_") || n.starts_with("core")) {
                continue;
            }
            let Ok(res) = e.extract_resource() else {
                continue;
            };
            let Ok(list) = ParticleEffectsList::from_resource(&res) else {
                continue;
            };
            let mut p = Preview3d::build(&list, core.clone(), r.supports_bc());
            p.mode = PreviewMode::Effect;
            for (ei, rule) in list.effect_rules.iter().enumerate().take(25) {
                p.sim_effect = None;
                p.select_effect(&list, ei);
                for _ in 0..45 {
                    p.sim.step(&list, rule, 1.0 / 30.0);
                }
                let sprites = p.sim.sprites(&list, rule);
                let big = sprites
                    .iter()
                    .filter(|s| s.colour[3] > 0.4 && s.size[0] > 0.2)
                    .count();
                if big < 5 {
                    continue;
                }
                p.framed = false;
                p.build_scene(&mut r, &list, ei);
                if p.scene.instances.len() < 5 {
                    continue;
                }
                r.render(&target, &p.viewport.camera, &p.scene, &p.viewport.options);
                let with = r.read_pixels(&target);
                p.scene.instances.clear();
                r.render(&target, &p.viewport.camera, &p.scene, &p.viewport.options);
                let without = r.read_pixels(&target);
                let diff = with
                    .chunks(4)
                    .zip(without.chunks(4))
                    .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 12))
                    .count();
                println!(
                    "{} / {}: {} sprites, {diff} px differ",
                    e.name(),
                    rule.name,
                    sprites.len()
                );
                if let Ok(dir) = std::env::var("YPT_PNG_DIR") {
                    let im = image::RgbaImage::from_raw(w, h, with).unwrap();
                    let _ = im.save(std::path::Path::new(&dir).join(format!(
                        "sprites_{}_{}.png",
                        e.name(),
                        rule.name
                    )));
                }
                if diff > 300 {
                    shown += 1;
                    if shown >= 2 {
                        break 'files;
                    }
                }
            }
            p.free_gpu(&mut r);
        }
        assert!(shown > 0, "textured sprites are visible");
    }

    /// Real YPT files: moving an evolution slider changes the particles of effects that have
    /// evolved keyframe properties (size, colour, spawn rate, ...).
    #[test]
    #[ignore = "needs the game"]
    fn real_ypt_evolutions_change_particles() {
        let Some(mgr) = manager() else {
            eprintln!("no game; skipping");
            return;
        };
        let (mut effects, mut with_evo, mut changed) = (0, 0, 0);
        let mut example = String::new();
        for e in mgr.iter_entries() {
            if !e.name().to_ascii_lowercase().ends_with(".ypt") {
                continue;
            }
            let Ok(res) = e.extract_resource() else {
                continue;
            };
            let Ok(list) = ParticleEffectsList::from_resource(&res) else {
                continue;
            };
            for rule in list.effect_rules.iter().take(40) {
                effects += 1;
                let names = evolution_names(rule);
                let evolved = rule
                    .event_emitters
                    .iter()
                    .filter_map(|e| e.evolution_list.as_ref())
                    .any(|l| !l.props.is_empty());
                if names.is_empty() || !evolved {
                    continue;
                }
                with_evo += 1;
                let run = |v: f32| {
                    let mut sim = ParticleSim::new();
                    sim.evolutions = vec![v; names.len()];
                    sim.lod_evolution = v;
                    for _ in 0..60 {
                        sim.step(&list, rule, 1.0 / 30.0);
                    }
                    sim.sprites(&list, rule)
                };
                let (a, b) = (run(0.0), run(1.0));
                let differs = a.len() != b.len()
                    || a.iter()
                        .zip(&b)
                        .any(|(x, y)| x.size != y.size || x.colour != y.colour || x.pos != y.pos);
                if differs {
                    changed += 1;
                    if example.is_empty() {
                        example = format!(
                            "{} / {} ({} -> {} particles)",
                            e.name(),
                            rule.name,
                            a.len(),
                            b.len()
                        );
                    }
                }
            }
        }
        eprintln!(
            "{effects} effects, {with_evo} with evolved properties, {changed} change with the evolutions; e.g. {example}"
        );
        assert!(with_evo > 100, "effects with evolutions");
        assert!(
            changed * 2 > with_evo,
            "most evolved effects react to their evolutions"
        );
    }
}
