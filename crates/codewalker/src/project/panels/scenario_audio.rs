//! Scenario and audio panels: `EditScenarioYmtPanel`, `EditScenarioNodePanel` (point, chaining
//! node and edge, cluster tabs as separate panels), `EditAudioFilePanel` and the
//! `EditAudioAmbientZonePanel` / `EditAudioAmbientRulePanel` / `EditAudioStaticEmitterPanel` /
//! `EditAudioAmbientZoneListPanel` / `EditAudioStaticEmitterListPanel` /
//! `EditAudioInteriorPanel` / `EditAudioInteriorRoomPanel` set.

use cw_formats::rel::{RelData, RelFile};
use cw_formats::rel_dat151::{Dat151Data, Dat151Item, Dat151ZoneShape};
use cw_render::egui;
use cw_world::scenarios::{
    ScenarioYmt, YmtChainEdge, YmtChainNode, YmtCluster, YmtEntityOverride, YmtEntityPoint,
    YmtScenarioPoint,
};
use glam::Vec3;

use super::widgets::*;
use super::{FileCtx, PanelCtx, item_buttons};

/// `EditScenarioYmtPanel`.
pub fn scenario_file_panel(
    ui: &mut egui::Ui,
    cx: &mut FileCtx<'_>,
    path: &str,
    s: &mut ScenarioYmt,
) -> bool {
    let mut c = false;
    grid(ui, "scenario_ymt", |ui| {
        row(ui, "Project Path:", |ui| ui.label(&cx.project_path));
        row(ui, "File Location:", |ui| ui.label(path));
        row(ui, "Version:", |ui| c |= int_edit(ui, &mut s.version));
        row(ui, "Points:", |ui| ui.label(s.points.len().to_string()));
        row(ui, "Chain nodes:", |ui| ui.label(s.nodes.len().to_string()));
        row(ui, "Chain edges:", |ui| ui.label(s.edges.len().to_string()));
        row(ui, "Chains:", |ui| ui.label(s.chains.len().to_string()));
        row(ui, "Clusters:", |ui| ui.label(s.clusters.len().to_string()));
        row(ui, "Entity overrides:", |ui| {
            ui.label(s.entity_overrides.len().to_string())
        });
        if let Some((a, b)) = s.extents() {
            row(ui, "Extents:", |ui| {
                ui.label(format!(
                    "{:.1}, {:.1}, {:.1} - {:.1}, {:.1}, {:.1}",
                    a.x, a.y, a.z, b.x, b.y, b.z
                ))
            });
        }
    });
    ui.separator();
    ui.label("Look-ups (names used by the points' ids):");
    let l = &mut s.lookups;
    for (label, list) in [
        ("Types", &mut l.type_names),
        ("Ped model sets", &mut l.ped_model_set_names),
        ("Vehicle model sets", &mut l.vehicle_model_set_names),
        ("Groups", &mut l.group_names),
        ("Interiors", &mut l.interior_names),
        ("Required imaps", &mut l.required_imap_names),
    ] {
        egui::CollapsingHeader::new(format!("{label} ({})", list.len()))
            .id_salt(("scen_lookup", label))
            .show(ui, |ui| {
                for (i, n) in list.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("{i}:"));
                        c |= string_edit(ui, (label, i), n);
                    });
                }
                if ui.small_button("Add").clicked() {
                    list.push(String::new());
                    c = true;
                }
            });
    }
    ui.weak("Saving rebuilds the acceleration grid (points are sorted by grid cell).");
    c
}

fn point_fields(ui: &mut egui::Ui, id: &str, p: &mut YmtScenarioPoint, c: &mut bool) {
    grid(ui, id, |ui| {
        row(ui, "Position:", |ui| *c |= vec3_edit(ui, &mut p.position));
        row(ui, "Direction:", |ui| {
            let mut deg = p.direction.to_degrees();
            if ui
                .add(egui::DragValue::new(&mut deg).speed(1.0).suffix(" deg"))
                .changed()
            {
                p.direction = deg.to_radians();
                *c = true;
            }
        });
        row(ui, "Type ID:", |ui| *c |= int_edit(ui, &mut p.type_id));
        row(ui, "Model Set ID:", |ui| {
            *c |= int_edit(ui, &mut p.model_set_id)
        });
        row(ui, "Interior ID:", |ui| {
            *c |= int_edit(ui, &mut p.interior_id)
        });
        row(ui, "Required IMap ID:", |ui| {
            *c |= int_edit(ui, &mut p.required_imap_id)
        });
        row(ui, "Group ID:", |ui| *c |= int_edit(ui, &mut p.group_id));
        row(ui, "Probability:", |ui| {
            *c |= int_edit(ui, &mut p.probability)
        });
        row(ui, "Avail. MP/SP:", |ui| {
            *c |= int_edit(ui, &mut p.available_in_mp_sp)
        });
        row(ui, "Time Start:", |ui| {
            *c |= int_edit(ui, &mut p.time_start)
        });
        row(ui, "Time End:", |ui| *c |= int_edit(ui, &mut p.time_end));
        row(ui, "Radius:", |ui| *c |= int_edit(ui, &mut p.radius));
        row(ui, "Time Till Ped Leaves:", |ui| {
            *c |= int_edit(ui, &mut p.time_till_ped_leaves)
        });
        row(ui, "Flags:", |ui| {
            *c |= string_edit(ui, (id, "flags"), &mut p.flags)
        });
    });
}

/// `EditScenarioNodePanel` (point tab).
pub fn scenario_point_panel(
    ui: &mut egui::Ui,
    cx: &mut PanelCtx<'_>,
    p: &mut YmtScenarioPoint,
) -> bool {
    let mut c = false;
    point_fields(ui, "scen_point", p, &mut c);
    ui.weak("Ids index the region's look-up lists (see the scenario file panel).");
    ui.separator();
    item_buttons(ui, cx, "Delete Point", Some(p.position));
    c
}

/// `EditScenarioNodePanel` (chaining node tab).
pub fn scenario_node_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, n: &mut YmtChainNode) -> bool {
    let mut c = false;
    grid(ui, "scen_node", |ui| {
        row(ui, "Position:", |ui| c |= vec3_edit(ui, &mut n.position));
        row(ui, "Scenario Type:", |ui| {
            c |= string_edit(ui, "scen_node_type", &mut n.scenario_type)
        });
        row(ui, "Unk Hash:", |ui| {
            c |= string_edit(ui, "scen_node_unk", &mut n.unk_hash)
        });
        row(ui, "Has Incoming Edges:", |ui| {
            c |= ui.checkbox(&mut n.has_incoming, "").changed()
        });
        row(ui, "Has Outgoing Edges:", |ui| {
            c |= ui.checkbox(&mut n.has_outgoing, "").changed()
        });
    });
    ui.separator();
    item_buttons(ui, cx, "Delete Node", Some(n.position));
    c
}

/// `EditScenarioNodePanel` (chaining edge tab).
pub fn scenario_edge_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, e: &mut YmtChainEdge) -> bool {
    let mut c = false;
    grid(ui, "scen_edge", |ui| {
        row(ui, "Node From:", |ui| c |= int_edit(ui, &mut e.from));
        row(ui, "Node To:", |ui| c |= int_edit(ui, &mut e.to));
        row(ui, "Action:", |ui| c |= int_edit(ui, &mut e.action));
        row(ui, "Nav Mode:", |ui| c |= int_edit(ui, &mut e.nav_mode));
        row(ui, "Nav Speed:", |ui| c |= int_edit(ui, &mut e.nav_speed));
    });
    ui.separator();
    item_buttons(ui, cx, "Delete Edge", None);
    c
}

/// `EditScenarioNodePanel` (cluster tab).
pub fn scenario_cluster_panel(
    ui: &mut egui::Ui,
    cx: &mut PanelCtx<'_>,
    cl: &mut YmtCluster,
) -> bool {
    let mut c = false;
    grid(ui, "scen_cluster", |ui| {
        row(ui, "Centre:", |ui| c |= vec3_edit(ui, &mut cl.centre));
        row(ui, "Radius:", |ui| c |= f32_edit(ui, &mut cl.radius));
        row(ui, "Next Spawn Delay:", |ui| {
            c |= int_edit(ui, &mut cl.unk1)
        });
        row(ui, "All Points Required:", |ui| {
            c |= ui.checkbox(&mut cl.unk2, "").changed()
        });
        row(ui, "Points:", |ui| ui.label(cl.points.len().to_string()));
    });
    let mut del = None;
    for (i, p) in cl.points.iter_mut().enumerate() {
        egui::CollapsingHeader::new(format!("Point {i}"))
            .id_salt(("cluster_point", i))
            .show(ui, |ui| {
                point_fields(ui, &format!("cl_pt{i}"), p, &mut c);
                if ui.button("Remove point").clicked() {
                    del = Some(i);
                }
            });
    }
    if let Some(i) = del {
        cl.points.remove(i);
        c = true;
    }
    if ui.button("Add point").clicked() {
        cl.points.push(YmtScenarioPoint::new_at(cl.centre));
        c = true;
    }
    ui.separator();
    item_buttons(ui, cx, "Delete Cluster", Some(cl.centre));
    c
}

fn entity_point_fields(ui: &mut egui::Ui, id: &str, p: &mut YmtEntityPoint, c: &mut bool) {
    grid(ui, id, |ui| {
        row(ui, "Name:", |ui| {
            *c |= string_edit(ui, (id, "name"), &mut p.name)
        });
        row(ui, "Offset Position:", |ui| {
            *c |= vec3_edit(ui, &mut p.offset_position)
        });
        row(ui, "Offset Rotation:", |ui| {
            *c |= vec4_edit(ui, &mut p.offset_rotation)
        });
        row(ui, "Spawn Type:", |ui| {
            *c |= string_edit(ui, (id, "spawn"), &mut p.spawn_type)
        });
        row(ui, "Ped Type:", |ui| {
            *c |= string_edit(ui, (id, "ped"), &mut p.ped_type)
        });
        row(ui, "Group:", |ui| {
            *c |= string_edit(ui, (id, "group"), &mut p.group)
        });
        row(ui, "Interior:", |ui| {
            *c |= string_edit(ui, (id, "interior"), &mut p.interior)
        });
        row(ui, "Required IMap:", |ui| {
            *c |= string_edit(ui, (id, "imap"), &mut p.required_imap)
        });
        row(ui, "Availability:", |ui| {
            let mut cur = if p.available_in_mp_sp.is_empty() {
                "kBoth".to_string()
            } else {
                p.available_in_mp_sp.clone()
            };
            egui::ComboBox::from_id_salt((id, "avail"))
                .selected_text(cur.clone())
                .show_ui(ui, |ui| {
                    for v in ["kBoth", "kOnlySp", "kOnlyMp"] {
                        if ui.selectable_value(&mut cur, v.to_string(), v).changed() {
                            *c = true;
                        }
                    }
                });
            p.available_in_mp_sp = cur;
        });
        row(ui, "Probability:", |ui| {
            *c |= f32_edit(ui, &mut p.probability)
        });
        row(ui, "Time Till Ped Leaves:", |ui| {
            *c |= f32_edit(ui, &mut p.time_till_ped_leaves)
        });
        row(ui, "Radius:", |ui| *c |= f32_edit(ui, &mut p.radius));
        row(ui, "Time Start:", |ui| *c |= int_edit(ui, &mut p.start));
        row(ui, "Time End:", |ui| *c |= int_edit(ui, &mut p.end));
        row(ui, "Flags:", |ui| {
            *c |= string_edit(ui, (id, "flags"), &mut p.flags)
        });
        row(ui, "High Priority:", |ui| {
            *c |= ui.checkbox(&mut p.high_pri, "").changed()
        });
        row(ui, "Extended Range:", |ui| {
            *c |= ui.checkbox(&mut p.extended_range, "").changed()
        });
        row(ui, "Short Range:", |ui| {
            *c |= ui.checkbox(&mut p.short_range, "").changed()
        });
    });
}

/// `EditScenarioNodePanel` (entity override tab): the entity type and position, the two flags
/// and the entity's scenario points.
pub fn scenario_entity_panel(
    ui: &mut egui::Ui,
    cx: &mut PanelCtx<'_>,
    e: &mut YmtEntityOverride,
) -> bool {
    let mut c = false;
    grid(ui, "scen_entity", |ui| {
        row(ui, "Position:", |ui| c |= vec3_edit(ui, &mut e.position));
        row(ui, "Type Name:", |ui| {
            c |= string_edit(ui, "scen_entity_type", &mut e.entity_type)
        });
        row(ui, "", |ui| {
            c |= ui
                .checkbox(&mut e.may_not_always_exist, "Entity May Not Always Exist")
                .changed()
        });
        row(ui, "", |ui| {
            c |= ui
                .checkbox(
                    &mut e.specifically_prevent_art_points,
                    "Specifically Prevent Art Points",
                )
                .changed()
        });
        row(ui, "Points:", |ui| ui.label(e.points.len().to_string()));
    });
    let mut del = None;
    for (i, p) in e.points.iter_mut().enumerate() {
        egui::CollapsingHeader::new(format!("Point {i}"))
            .id_salt(("entity_point", i))
            .show(ui, |ui| {
                entity_point_fields(ui, &format!("ent_pt{i}"), p, &mut c);
                if ui.button("Remove point").clicked() {
                    del = Some(i);
                }
            });
    }
    if let Some(i) = del {
        e.points.remove(i);
        c = true;
    }
    if ui.button("Add point").clicked() {
        e.points.push(YmtEntityPoint::default());
        c = true;
    }
    ui.separator();
    item_buttons(ui, cx, "Delete Entity Override", Some(e.position));
    c
}

/// `EditAudioFilePanel`.
pub fn rel_file_panel(
    ui: &mut egui::Ui,
    cx: &mut FileCtx<'_>,
    path: &str,
    r: &mut RelFile,
) -> bool {
    let mut c = false;
    grid(ui, "rel_file", |ui| {
        row(ui, "Project Path:", |ui| ui.label(&cx.project_path));
        row(ui, "File Location:", |ui| ui.label(path));
        row(ui, "Type:", |ui| ui.label(format!("{:?}", r.rel_type)));
        row(ui, "Version:", |ui| c |= int_edit(ui, &mut r.data_unk_val));
        row(ui, "Items:", |ui| ui.label(r.datas.len().to_string()));
    });
    let mut counts: Vec<(String, usize)> = Vec::new();
    for d in &r.datas {
        let t = r.type_name(d);
        match counts.iter_mut().find(|x| x.0 == t) {
            Some(x) => x.1 += 1,
            None => counts.push((t, 1)),
        }
    }
    counts.sort();
    egui::CollapsingHeader::new("Item types")
        .id_salt("rel_types")
        .show(ui, |ui| {
            for (t, n) in counts {
                ui.label(format!("{t}: {n}"));
            }
        });
    c
}

fn hash_list(ui: &mut egui::Ui, id: &str, v: &mut Vec<u32>, c: &mut bool) {
    let mut del = None;
    for (i, h) in v.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.label(format!("{i}:"));
            *c |= hash_edit(ui, (id, i), h);
            if ui.small_button("x").clicked() {
                del = Some(i);
            }
        });
    }
    if let Some(i) = del {
        v.remove(i);
        *c = true;
    }
    if ui.small_button("Add").clicked() {
        v.push(0);
        *c = true;
    }
}

/// The audio item panels; typed dat151 items are decoded, edited and encoded back.
pub fn audio_item_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, d: &mut RelData) -> bool {
    let mut c = false;
    grid(ui, "audio_item", |ui| {
        row(ui, "Name:", |ui| {
            let mut name = d.name.clone().unwrap_or_else(|| d.name_string());
            if string_edit(ui, "audio_name", &mut name) {
                let h = cw_core::jenk_index::parse_hash(&name);
                if h != 0 {
                    cw_core::JenkIndex::global().ensure(&name);
                    d.name = Some(name);
                    d.name_hash = h;
                    c = true;
                }
            }
        });
        row(ui, "Hash:", |ui| ui.label(format!("{:08X}", d.name_hash)));
        row(ui, "Type ID:", |ui| ui.label(d.type_id.to_string()));
        row(ui, "Size:", |ui| {
            ui.label(format!("{} bytes", d.data.len()))
        });
    });
    ui.separator();
    let mut it = match Dat151Item::parse(&d.data) {
        Ok(Some(it)) => it,
        _ => {
            ui.weak("This item type is kept as raw data (only typed dat151 zones, rules, emitters, lists, interiors and rooms are editable).");
            item_buttons(ui, cx, "Delete Item", None);
            return c;
        }
    };
    let mut ic = false;
    let mut goto = None;
    match &mut it.data {
        Dat151Data::AmbientZone(z) => {
            goto = Some(z.positioning_zone_centre);
            grid(ui, "audio_zone", |ui| {
                row(ui, "Shape:", |ui| {
                    egui::ComboBox::from_id_salt("zone_shape")
                        .selected_text(format!("{:?}", z.shape))
                        .show_ui(ui, |ui| {
                            for s in [
                                Dat151ZoneShape::Box,
                                Dat151ZoneShape::Sphere,
                                Dat151ZoneShape::Line,
                            ] {
                                ic |= ui
                                    .selectable_value(&mut z.shape, s, format!("{s:?}"))
                                    .changed();
                            }
                        });
                });
                row(ui, "Flags:", |ui| ic |= int_edit(ui, &mut z.flags));
                row(ui, "Inner Pos:", |ui| {
                    ic |= vec3_edit(ui, &mut z.positioning_zone_centre)
                });
                row(ui, "Inner Size:", |ui| {
                    ic |= vec3_edit(ui, &mut z.positioning_zone_size)
                });
                row(ui, "Inner Angle:", |ui| {
                    ic |= int_edit(ui, &mut z.positioning_zone_rotation_angle)
                });
                row(ui, "Inner Offset:", |ui| {
                    ic |= vec3_edit(ui, &mut z.positioning_zone_post_rotation_offset)
                });
                row(ui, "Inner Scale:", |ui| {
                    ic |= vec3_edit(ui, &mut z.positioning_zone_size_scale)
                });
                row(ui, "Outer Pos:", |ui| {
                    ic |= vec3_edit(ui, &mut z.activation_zone_centre)
                });
                row(ui, "Outer Size:", |ui| {
                    ic |= vec3_edit(ui, &mut z.activation_zone_size)
                });
                row(ui, "Outer Angle:", |ui| {
                    ic |= int_edit(ui, &mut z.activation_zone_rotation_angle)
                });
                row(ui, "Outer Offset:", |ui| {
                    ic |= vec3_edit(ui, &mut z.activation_zone_post_rotation_offset)
                });
                row(ui, "Outer Scale:", |ui| {
                    ic |= vec3_edit(ui, &mut z.activation_zone_size_scale)
                });
                row(ui, "Built Up Factor:", |ui| {
                    ic |= f32_edit(ui, &mut z.built_up_factor)
                });
                row(ui, "Min Ped Density:", |ui| {
                    ic |= f32_edit(ui, &mut z.min_ped_density)
                });
                row(ui, "Max Ped Density:", |ui| {
                    ic |= f32_edit(ui, &mut z.max_ped_density)
                });
                row(ui, "Ped Density TOD:", |ui| {
                    ic |= hash_edit(ui, "z_pdtod", &mut z.ped_density_tod)
                });
                row(ui, "Ped Density Scalar:", |ui| {
                    ic |= f32_edit(ui, &mut z.ped_density_scalar)
                });
                row(ui, "Max Wind Influence:", |ui| {
                    ic |= f32_edit(ui, &mut z.max_wind_influence)
                });
                row(ui, "Min Wind Influence:", |ui| {
                    ic |= f32_edit(ui, &mut z.min_wind_influence)
                });
                row(ui, "Wind Elevation Sounds:", |ui| {
                    ic |= hash_edit(ui, "z_wes", &mut z.wind_elevation_sounds)
                });
                row(ui, "Environment Rule:", |ui| {
                    ic |= hash_edit(ui, "z_env", &mut z.environment_rule)
                });
                row(ui, "Audio Scene:", |ui| {
                    ic |= hash_edit(ui, "z_scene", &mut z.audio_scene)
                });
                row(ui, "Underwater Creak:", |ui| {
                    ic |= f32_edit(ui, &mut z.underwater_creak_factor)
                });
                row(ui, "Ped Walla Settings:", |ui| {
                    ic |= hash_edit(ui, "z_walla", &mut z.ped_walla_settings)
                });
                row(ui, "Randomised Radio:", |ui| {
                    ic |= hash_edit(ui, "z_radio", &mut z.randomised_radio_settings)
                });
                row(ui, "Num Rules To Play:", |ui| {
                    ic |= int_edit(ui, &mut z.num_rules_to_play)
                });
                row(ui, "Zone Water Calc:", |ui| {
                    ic |= int_edit(ui, &mut z.zone_water_calculation)
                });
            });
            egui::CollapsingHeader::new(format!("Rules ({})", z.rules.len()))
                .id_salt("zone_rules")
                .show(ui, |ui| hash_list(ui, "zone_rule", &mut z.rules, &mut ic));
            egui::CollapsingHeader::new(format!("Dir Ambiences ({})", z.dir_ambiences.len()))
                .id_salt("zone_dirs")
                .show(ui, |ui| {
                    let mut del = None;
                    for (i, a) in z.dir_ambiences.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ic |= hash_edit(ui, ("zone_dir", i), &mut a.name);
                            ic |= f32_edit(ui, &mut a.volume);
                            if ui.small_button("x").clicked() {
                                del = Some(i);
                            }
                        });
                    }
                    if let Some(i) = del {
                        z.dir_ambiences.remove(i);
                        ic = true;
                    }
                    if ui.small_button("Add").clicked() {
                        z.dir_ambiences.push(Default::default());
                        ic = true;
                    }
                });
        }
        Dat151Data::AmbientRule(r) => {
            goto = Some(r.position);
            grid(ui, "audio_rule", |ui| {
                row(ui, "Flags:", |ui| ic |= int_edit(ui, &mut r.flags));
                row(ui, "Position:", |ui| ic |= vec3_edit(ui, &mut r.position));
                row(ui, "Child Sound:", |ui| {
                    ic |= hash_edit(ui, "r_child", &mut r.child_sound)
                });
                row(ui, "Category:", |ui| {
                    ic |= hash_edit(ui, "r_cat", &mut r.category)
                });
                row(ui, "Dynamic Bank ID:", |ui| {
                    ic |= int_edit(ui, &mut r.dynamic_bank_id)
                });
                row(ui, "Dynamic Slot Type:", |ui| {
                    ic |= hash_edit(ui, "r_slot", &mut r.dynamic_slot_type)
                });
                row(ui, "Weight:", |ui| ic |= f32_edit(ui, &mut r.weight));
                row(ui, "Min Dist:", |ui| ic |= f32_edit(ui, &mut r.min_dist));
                row(ui, "Max Dist:", |ui| ic |= f32_edit(ui, &mut r.max_dist));
                row(ui, "Min Time (min):", |ui| {
                    ic |= int_edit(ui, &mut r.min_time_minutes)
                });
                row(ui, "Max Time (min):", |ui| {
                    ic |= int_edit(ui, &mut r.max_time_minutes)
                });
                row(ui, "Min Repeat Time:", |ui| {
                    ic |= int_edit(ui, &mut r.min_repeat_time)
                });
                row(ui, "Repeat Variance:", |ui| {
                    ic |= int_edit(ui, &mut r.min_repeat_time_variance)
                });
                row(ui, "Spawn Height:", |ui| {
                    ic |= int_edit(ui, &mut r.spawn_height)
                });
                row(ui, "Explicit Spawn:", |ui| {
                    ic |= int_edit(ui, &mut r.explicit_spawn)
                });
                row(ui, "Max Local Inst.:", |ui| {
                    ic |= int_edit(ui, &mut r.max_local_instances)
                });
                row(ui, "Max Global Inst.:", |ui| {
                    ic |= int_edit(ui, &mut r.max_global_instances)
                });
                row(ui, "Blockability:", |ui| {
                    ic |= int_edit(ui, &mut r.blockability_factor)
                });
                row(ui, "Max Path Depth:", |ui| {
                    ic |= int_edit(ui, &mut r.max_path_depth)
                });
                row(ui, "Conditions:", |ui| {
                    ui.label(r.conditions.len().to_string())
                });
            });
        }
        Dat151Data::StaticEmitter(e) => {
            goto = Some(e.position);
            grid(ui, "audio_emitter", |ui| {
                row(ui, "Flags:", |ui| ic |= int_edit(ui, &mut e.flags));
                row(ui, "Position:", |ui| ic |= vec3_edit(ui, &mut e.position));
                row(ui, "Child Sound:", |ui| {
                    ic |= hash_edit(ui, "e_child", &mut e.child_sound)
                });
                row(ui, "Radio Station:", |ui| {
                    ic |= hash_edit(ui, "e_radio", &mut e.radio_station)
                });
                row(ui, "Min Distance:", |ui| {
                    ic |= f32_edit(ui, &mut e.min_distance)
                });
                row(ui, "Max Distance:", |ui| {
                    ic |= f32_edit(ui, &mut e.max_distance)
                });
                row(ui, "Emitted Volume:", |ui| {
                    ic |= int_edit(ui, &mut e.emitted_volume)
                });
                row(ui, "LPF Cutoff:", |ui| {
                    ic |= int_edit(ui, &mut e.lpf_cutoff)
                });
                row(ui, "HPF Cutoff:", |ui| {
                    ic |= int_edit(ui, &mut e.hpf_cutoff)
                });
                row(ui, "Rolloff Factor:", |ui| {
                    ic |= int_edit(ui, &mut e.rolloff_factor)
                });
                row(ui, "Interior:", |ui| {
                    ic |= hash_edit(ui, "e_int", &mut e.interior)
                });
                row(ui, "Room:", |ui| ic |= hash_edit(ui, "e_room", &mut e.room));
                row(ui, "Radio For Score:", |ui| {
                    ic |= hash_edit(ui, "e_score", &mut e.radio_station_for_score)
                });
                row(ui, "Max Leakage:", |ui| {
                    ic |= f32_edit(ui, &mut e.max_leakage)
                });
                row(ui, "Min Leakage Dist:", |ui| {
                    ic |= int_edit(ui, &mut e.min_leakage_distance)
                });
                row(ui, "Max Leakage Dist:", |ui| {
                    ic |= int_edit(ui, &mut e.max_leakage_distance)
                });
                row(ui, "Alarm:", |ui| {
                    ic |= hash_edit(ui, "e_alarm", &mut e.alarm)
                });
                row(ui, "On Break One Shot:", |ui| {
                    ic |= hash_edit(ui, "e_break", &mut e.on_break_one_shot)
                });
                row(ui, "Max Path Depth:", |ui| {
                    ic |= int_edit(ui, &mut e.max_path_depth)
                });
                row(ui, "Small Reverb:", |ui| {
                    ic |= int_edit(ui, &mut e.small_reverb_send)
                });
                row(ui, "Medium Reverb:", |ui| {
                    ic |= int_edit(ui, &mut e.medium_reverb_send)
                });
                row(ui, "Large Reverb:", |ui| {
                    ic |= int_edit(ui, &mut e.large_reverb_send)
                });
                row(ui, "Min Time (min):", |ui| {
                    ic |= int_edit(ui, &mut e.min_time_minutes)
                });
                row(ui, "Max Time (min):", |ui| {
                    ic |= int_edit(ui, &mut e.max_time_minutes)
                });
                row(ui, "Broken Health:", |ui| {
                    ic |= f32_edit(ui, &mut e.broken_health)
                });
                row(ui, "Undamaged Health:", |ui| {
                    ic |= f32_edit(ui, &mut e.undamaged_health)
                });
            });
        }
        Dat151Data::AmbientZoneList(v) => {
            ui.label("Ambient zones:");
            hash_list(ui, "zonelist", v, &mut ic);
        }
        Dat151Data::StaticEmitterList(v) => {
            ui.label("Static emitters:");
            hash_list(ui, "emitterlist", v, &mut ic);
        }
        Dat151Data::InteriorSettings(x) => {
            grid(ui, "audio_interior", |ui| {
                row(ui, "Flags:", |ui| ic |= int_edit(ui, &mut x.flags));
                row(ui, "Walla Sound Set:", |ui| {
                    ic |= hash_edit(ui, "i_walla", &mut x.interior_walla_sound_set)
                });
                row(ui, "Reflections:", |ui| {
                    ic |= hash_edit(ui, "i_refl", &mut x.interior_reflections)
                });
            });
            ui.label("Rooms:");
            hash_list(ui, "interior_rooms", &mut x.rooms, &mut ic);
        }
        Dat151Data::InteriorRoom(x) => {
            grid(ui, "audio_room", |ui| {
                row(ui, "Flags:", |ui| ic |= int_edit(ui, &mut x.flags));
                row(ui, "Room Name:", |ui| {
                    ic |= hash_edit(ui, "rm_name", &mut x.room_name)
                });
                row(ui, "Ambient Zone:", |ui| {
                    ic |= hash_edit(ui, "rm_zone", &mut x.ambient_zone)
                });
                row(ui, "Interior Type:", |ui| {
                    ic |= int_edit(ui, &mut x.interior_type)
                });
                row(ui, "Reverb Small:", |ui| {
                    ic |= f32_edit(ui, &mut x.reverb_small)
                });
                row(ui, "Reverb Medium:", |ui| {
                    ic |= f32_edit(ui, &mut x.reverb_medium)
                });
                row(ui, "Reverb Large:", |ui| {
                    ic |= f32_edit(ui, &mut x.reverb_large)
                });
                row(ui, "Room Tone Sound:", |ui| {
                    ic |= hash_edit(ui, "rm_tone", &mut x.room_tone_sound)
                });
                row(ui, "Rain Type:", |ui| ic |= int_edit(ui, &mut x.rain_type));
                row(ui, "Exterior Audibility:", |ui| {
                    ic |= f32_edit(ui, &mut x.exterior_audibility)
                });
                row(ui, "Occlusion Damping:", |ui| {
                    ic |= f32_edit(ui, &mut x.room_occlusion_damping)
                });
                row(ui, "Non Marked Portal Occ.:", |ui| {
                    ic |= f32_edit(ui, &mut x.non_marked_portal_occlusion)
                });
                row(ui, "Portal Occlusion Dist:", |ui| {
                    ic |= f32_edit(ui, &mut x.distance_from_portal_for_occlusion)
                });
                row(ui, "Portal Fade Dist:", |ui| {
                    ic |= f32_edit(ui, &mut x.distance_from_portal_fade_distance)
                });
                row(ui, "Weapon Metrics:", |ui| {
                    ic |= hash_edit(ui, "rm_weap", &mut x.weapon_metrics)
                });
                row(ui, "Walla Sound Set:", |ui| {
                    ic |= hash_edit(ui, "rm_walla", &mut x.interior_walla_sound_set)
                });
            });
        }
    }
    if ic {
        d.data = it.to_bytes();
        c = true;
    }
    ui.separator();
    item_buttons(ui, cx, "Delete Item", goto.filter(|p: &Vec3| p.is_finite()));
    c
}
