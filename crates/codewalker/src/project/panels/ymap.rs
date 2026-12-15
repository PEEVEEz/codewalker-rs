//! Ymap panels: `EditYmapPanel`, `EditYmapEntityPanel`, `EditYmapCarGenPanel`,
//! `EditYmapLodLightPanel`, `EditYmapBoxOccluderPanel`, `EditYmapOccludeModelPanel`,
//! `EditYmapGrassPanel`.

use cw_meta::YmapFile;
use cw_meta::ymap::{
    BoxOccluder, CCarGen, CTimeCycleModifier, GrassBatch, OccludeModel, YmapEntity,
};
use cw_render::egui;
use glam::{Quat, Vec3, Vec4};

use super::widgets::*;
use super::{Action, FileCtx, PanelCtx, item_buttons};
use crate::project::items::LodLight;
use crate::project::model::FileId;

/// `EditYmapPanel`: name, parent, flags, content flags, extents, physics dictionaries.
pub fn ymap_panel(
    ui: &mut egui::Ui,
    cx: &mut FileCtx<'_>,
    id: FileId,
    file_name: &str,
    path: &str,
    y: &mut YmapFile,
) -> bool {
    let mut c = false;
    ui.heading(file_name);
    grid(ui, "ymap_panel", |ui| {
        row(ui, "Name:", |ui| {
            ui.horizontal(|ui| {
                c |= string_edit(ui, "ymap_name", &mut y.name);
                ui.label(".ymap");
                ui.weak(format!("Hash: {}", cw_core::joaat_lower(&y.name)));
            });
        });
        row(ui, "Parent:", |ui| {
            ui.horizontal(|ui| {
                c |= string_edit(ui, "ymap_parent", &mut y.parent);
                ui.label(".ymap");
                ui.weak(format!(
                    "Hash: {}",
                    if y.parent.is_empty() {
                        0
                    } else {
                        cw_core::joaat_lower(&y.parent)
                    }
                ));
            });
        });
        row(ui, "Flags:", |ui| {
            c |= flags_edit(ui, "ymap_flags", &mut y.flags, YMAP_FLAGS)
        });
        row(ui, "Content Flags:", |ui| {
            c |= flags_edit(ui, "ymap_cflags", &mut y.content_flags, YMAP_CONTENT_FLAGS)
        });
        row(ui, "", |ui| {
            if ui.button("Calculate all flags").clicked() {
                cx.actions.push(Action::CalcYmapFlags(id));
            }
        });
        row(ui, "Entities Extents Min:", |ui| {
            c |= vec3_edit(ui, &mut y.entities_extents_min)
        });
        row(ui, "Entities Extents Max:", |ui| {
            c |= vec3_edit(ui, &mut y.entities_extents_max)
        });
        row(ui, "Streaming Extents Min:", |ui| {
            c |= vec3_edit(ui, &mut y.streaming_extents_min)
        });
        row(ui, "Streaming Extents Max:", |ui| {
            c |= vec3_edit(ui, &mut y.streaming_extents_max)
        });
        row(ui, "", |ui| {
            if ui.button("Calculate extents").clicked() {
                cx.actions.push(Action::CalcYmapExtents(id));
            }
        });
        row(ui, "File location:", |ui| ui.label(path));
        row(ui, "Project path:", |ui| ui.label(&cx.project_path));
    });
    ui.separator();
    ui.label("Physics Dictionaries (name hashes):");
    let mut text = y
        .physics_dictionaries
        .iter()
        .map(|h| hash_name(*h))
        .collect::<Vec<_>>()
        .join("\n");
    if ui
        .add(egui::TextEdit::multiline(&mut text).desired_rows(3))
        .changed()
    {
        y.physics_dictionaries = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(cw_core::jenk_index::parse_hash)
            .collect();
        c = true;
    }
    if c {
        crate::project::ymaptools::sync_cmap(y);
    }
    c
}

/// Euler angles (degrees) of a quaternion, for the rotation helper.
fn euler_deg(q: Quat) -> Vec3 {
    let (x, y, z) = q.to_euler(glam::EulerRot::XYZ);
    Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
}

/// `EditYmapEntityPanel`.
pub fn entity_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, e: &mut YmapEntity) -> bool {
    let mut c = false;
    let d = &mut e.def;
    ui.horizontal(|ui| {
        ui.heading(format!("Entity: {}", hash_name(d.archetype_name)));
    });
    egui::CollapsingHeader::new("General")
        .default_open(true)
        .show(ui, |ui| {
            grid(ui, "entity_general", |ui| {
                row(ui, "Archetype:", |ui| {
                    ui.horizontal(|ui| {
                        c |= hash_edit(ui, "ent_arch", &mut d.archetype_name);
                        if ui.button("Edit Archetype...").clicked() {
                            cx.actions.push(Action::EditArchetype(d.archetype_name));
                        }
                    });
                });
                row(ui, "Flags:", |ui| {
                    c |= flags_edit(ui, "ent_flags", &mut d.flags, ENTITY_FLAGS)
                });
                row(ui, "GUID:", |ui| c |= int_edit(ui, &mut d.guid));
                row(ui, "Position:", |ui| {
                    ui.horizontal(|ui| {
                        c |= vec3_edit(ui, &mut d.position);
                        if ui.button("Go to").clicked() {
                            cx.actions.push(Action::GoTo(d.position));
                        }
                    });
                });
                row(ui, "Rotation:", |ui| c |= vec4_edit(ui, &mut d.rotation));
                row(ui, "", |ui| {
                    // helper: edit the rotation as Euler angles (degrees)
                    let q = Quat::from_xyzw(d.rotation.x, d.rotation.y, d.rotation.z, d.rotation.w)
                        .normalize();
                    let mut eul = if q.is_finite() {
                        euler_deg(q)
                    } else {
                        Vec3::ZERO
                    };
                    ui.horizontal(|ui| {
                        ui.weak("Euler°");
                        if vec3_edit(ui, &mut eul) {
                            let nq = Quat::from_euler(
                                glam::EulerRot::XYZ,
                                eul.x.to_radians(),
                                eul.y.to_radians(),
                                eul.z.to_radians(),
                            );
                            d.rotation = Vec4::new(nq.x, nq.y, nq.z, nq.w);
                            c = true;
                        }
                    });
                });
                row(ui, "ScaleXY:", |ui| c |= f32_edit(ui, &mut d.scale_xy));
                row(ui, "ScaleZ:", |ui| c |= f32_edit(ui, &mut d.scale_z));
                row(ui, "LodDist:", |ui| c |= f32_edit(ui, &mut d.lod_dist));
                row(ui, "ChildLodDist:", |ui| {
                    c |= f32_edit(ui, &mut d.child_lod_dist)
                });
                row(ui, "LodLevel:", |ui| {
                    c |= combo_i32(ui, "ent_lodlevel", &mut d.lod_level, LOD_LEVELS)
                });
                row(ui, "PriorityLevel:", |ui| {
                    c |= combo_i32(ui, "ent_prio", &mut d.priority_level, PRIORITY_LEVELS)
                });
                row(ui, "AOMultiplier:", |ui| {
                    c |= int_edit(ui, &mut d.ambient_occlusion_multiplier)
                });
                row(ui, "ArtificialAO:", |ui| {
                    c |= int_edit(ui, &mut d.artificial_ambient_occlusion)
                });
                row(ui, "TintValue:", |ui| c |= int_edit(ui, &mut d.tint_value));
            });
        });
    egui::CollapsingHeader::new("LOD Hierarchy").show(ui, |ui| {
        grid(ui, "entity_lod", |ui| {
            row(ui, "ParentIndex:", |ui| {
                c |= int_edit(ui, &mut d.parent_index)
            });
            row(ui, "NumChildren:", |ui| {
                c |= int_edit(ui, &mut d.num_children)
            });
        });
    });
    egui::CollapsingHeader::new("Extensions").show(ui, |ui| {
        ui.label(format!("{} extension(s)", e.extensions.len()));
        ui.weak("Entity extensions editing TODO!");
    });
    if let Some(m) = &mut e.mlo {
        egui::CollapsingHeader::new("MLO Instance").show(ui, |ui| {
            grid(ui, "entity_mlo", |ui| {
                row(ui, "GroupID:", |ui| c |= int_edit(ui, &mut m.group_id));
                row(ui, "FloorID:", |ui| c |= int_edit(ui, &mut m.floor_id));
                row(ui, "NumExitPortals:", |ui| {
                    c |= int_edit(ui, &mut m.num_exit_portals)
                });
                row(ui, "MLOInstFlags:", |ui| {
                    c |= int_edit(ui, &mut m.mlo_inst_flags)
                });
            });
        });
        if c {
            m.entity = e.def.clone();
        }
    }
    ui.separator();
    item_buttons(ui, cx, "Delete Entity", None);
    c
}

/// `EditYmapCarGenPanel`.
pub fn cargen_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, g: &mut CCarGen) -> bool {
    let mut c = false;
    grid(ui, "cargen", |ui| {
        row(ui, "Position:", |ui| {
            ui.horizontal(|ui| {
                c |= vec3_edit(ui, &mut g.position);
                if ui.button("Go to").clicked() {
                    cx.actions.push(Action::GoTo(g.position));
                }
            });
        });
        row(ui, "OrientX:", |ui| c |= f32_edit(ui, &mut g.orient_x));
        row(ui, "OrientY:", |ui| c |= f32_edit(ui, &mut g.orient_y));
        row(ui, "PerpendicularLength:", |ui| {
            c |= f32_edit(ui, &mut g.perpendicular_length)
        });
        row(ui, "CarModel:", |ui| {
            c |= hash_edit(ui, "cg_model", &mut g.car_model)
        });
        row(ui, "Flags:", |ui| {
            c |= flags_edit(ui, "cg_flags", &mut g.flags, CARGEN_FLAGS)
        });
        row(ui, "PopGroup:", |ui| {
            c |= hash_edit(ui, "cg_pop", &mut g.pop_group)
        });
        for (i, v) in g.body_color_remap.iter_mut().enumerate() {
            row(ui, &format!("BodyColorRemap{}:", i + 1), |ui| {
                c |= int_edit(ui, v)
            });
        }
        row(ui, "Livery:", |ui| c |= int_edit(ui, &mut g.livery));
    });
    ui.separator();
    item_buttons(ui, cx, "Delete CarGen", None);
    c
}

/// `EditYmapLodLightPanel`.
pub fn lod_light_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, l: &mut LodLight) -> bool {
    let mut c = false;
    grid(ui, "lodlight", |ui| {
        row(ui, "Direction:", |ui| {
            ui.horizontal(|ui| {
                c |= vec3_edit(ui, &mut l.direction);
                if ui.button("Normalize").clicked() {
                    l.direction = l.direction.normalize_or(Vec3::NEG_Z);
                    c = true;
                }
            });
        });
        row(ui, "Falloff:", |ui| c |= f32_edit(ui, &mut l.falloff));
        row(ui, "Falloff exp:", |ui| {
            c |= f32_edit(ui, &mut l.falloff_exponent)
        });
        row(ui, "Hash:", |ui| c |= int_edit(ui, &mut l.hash));
        row(ui, "Inner angle:", |ui| {
            c |= int_edit(ui, &mut l.cone_inner_angle)
        });
        row(ui, "Outer angle:", |ui| {
            c |= int_edit(ui, &mut l.cone_outer_angle_or_cap_ext)
        });
        row(ui, "Corona:", |ui| {
            c |= int_edit(ui, &mut l.corona_intensity)
        });
        row(ui, "Time/state flags:", |ui| {
            c |= int_edit(ui, &mut l.time_and_state_flags)
        });
        row(ui, "Time flags:", |ui| {
            let mut t = l.time_and_state_flags & 0xFF_FFFF;
            if int_edit(ui, &mut t) {
                l.time_and_state_flags = (l.time_and_state_flags & !0xFF_FFFF) | (t & 0xFF_FFFF);
                c = true;
            }
        });
        row(ui, "State flags:", |ui| {
            let mut s = l.time_and_state_flags >> 24;
            if int_edit(ui, &mut s) {
                l.time_and_state_flags = (l.time_and_state_flags & 0xFF_FFFF) | ((s & 0xFF) << 24);
                c = true;
            }
        });
    });
    ui.weak("Position, colour and intensity come from the parent ymap's distant LOD lights.");
    ui.separator();
    item_buttons(ui, cx, "Delete LodLight", None);
    c
}

/// `EditYmapBoxOccluderPanel`.
pub fn box_occluder_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, b: &mut BoxOccluder) -> bool {
    let mut c = false;
    let mut center = b.position();
    let mut size = b.size();
    let mut sc = Vec3::new(b.i_sin_z as f32, b.i_cos_z as f32, 0.0);
    grid(ui, "boxocc", |ui| {
        row(ui, "Center:", |ui| {
            ui.horizontal(|ui| {
                if vec3_edit(ui, &mut center) {
                    b.i_center_x = (center.x * 4.0).round() as i16;
                    b.i_center_y = (center.y * 4.0).round() as i16;
                    b.i_center_z = (center.z * 4.0).round() as i16;
                    c = true;
                }
                if ui.button("Go to").clicked() {
                    cx.actions.push(Action::GoTo(center));
                }
            });
        });
        row(ui, "Size:", |ui| {
            if vec3_edit(ui, &mut size) {
                b.i_length = (size.x * 4.0).round() as i16;
                b.i_width = (size.y * 4.0).round() as i16;
                b.i_height = (size.z * 4.0).round() as i16;
                c = true;
            }
        });
        row(ui, "Sin,Cos Z:", |ui| {
            ui.horizontal(|ui| {
                let a = ui.add(egui::DragValue::new(&mut sc.x)).changed();
                let bb = ui.add(egui::DragValue::new(&mut sc.y)).changed();
                if a || bb {
                    b.i_sin_z = sc.x.clamp(-32768.0, 32767.0) as i16;
                    b.i_cos_z = sc.y.clamp(-32768.0, 32767.0) as i16;
                    c = true;
                }
            });
        });
    });
    ui.separator();
    item_buttons(ui, cx, "Delete Box", None);
    c
}

/// `EditYmapOccludeModelPanel`: the model tab (flags, bounds) and the triangle tab (corners of
/// the selected triangle, add / delete). Triangle edits rebuild the shared vertex list and the
/// indices (`BuildVertices` + `BuildData`) and are sent as [`Action::OccludeGeometry`].
pub fn occlude_model_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, m: &mut OccludeModel) -> bool {
    let mut c = false;
    grid(ui, "occmodel", |ui| {
        row(ui, "BB Min:", |ui| c |= vec3_edit(ui, &mut m.bmin));
        row(ui, "BB Max:", |ui| c |= vec3_edit(ui, &mut m.bmax));
        row(ui, "Flags:", |ui| c |= int_edit(ui, &mut m.flags));
        row(ui, "Triangles:", |ui| {
            ui.label((m.num_tris & 0x7FFF).to_string())
        });
        row(ui, "Data size:", |ui| ui.label(m.data_size.to_string()));
    });
    if let Some(g) = cx.occlude.clone() {
        ui.separator();
        ui.strong("Triangles");
        let mut tris: Vec<[Vec3; 3]> = g
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let v = |i: u8| g.vertices.get(i as usize).copied().unwrap_or_default();
                [v(t[0]), v(t[1]), v(t[2])]
            })
            .collect();
        let sel_id = ui
            .scope_id()
            .with(("occlude_tri", cx.item.file, cx.item.index));
        let mut sel: usize = ui.data_mut(|d| d.get_temp(sel_id).unwrap_or(0));
        if sel >= tris.len() {
            sel = tris.len().saturating_sub(1);
        }
        let mut geom_changed = false;
        egui::ScrollArea::vertical()
            .id_salt("occlude_tris")
            .max_height(140.0)
            .show(ui, |ui| {
                for (i, t) in tris.iter().enumerate() {
                    let ctr = (t[0] + t[1] + t[2]) / 3.0;
                    let text = format!("{i}: {:.1}, {:.1}, {:.1}", ctr.x, ctr.y, ctr.z);
                    if ui.selectable_label(sel == i, text).clicked() {
                        sel = i;
                    }
                }
            });
        ui.horizontal(|ui| {
            if ui.button("New Triangle").clicked() {
                // CW: a copy of the selected triangle, else one at the model centre
                let t = tris.get(sel).copied().unwrap_or_else(|| {
                    let p = (m.bmin + m.bmax) * 0.5;
                    [p, p + Vec3::Y, p + Vec3::X]
                });
                tris.push(t);
                sel = tris.len() - 1;
                geom_changed = true;
            }
            if ui
                .add_enabled(sel < tris.len(), egui::Button::new("Delete Triangle"))
                .clicked()
            {
                tris.remove(sel);
                sel = sel.saturating_sub(1);
                geom_changed = true;
            }
            if sel < tris.len() && ui.button("Go to").clicked() {
                let t = tris[sel];
                cx.actions.push(Action::GoTo((t[0] + t[1] + t[2]) / 3.0));
            }
        });
        if let Some(t) = tris.get_mut(sel) {
            let mut center = (t[0] + t[1] + t[2]) / 3.0;
            grid(ui, "occtri", |ui| {
                row(ui, "Center:", |ui| {
                    let old = center;
                    if vec3_edit(ui, &mut center) {
                        let d = center - old;
                        for k in t.iter_mut() {
                            *k += d;
                        }
                        geom_changed = true;
                    }
                });
                for (k, label) in ["Corner 1:", "Corner 2:", "Corner 3:"].iter().enumerate() {
                    row(ui, label, |ui| {
                        geom_changed |= vec3_edit(ui, &mut t[k]);
                    });
                }
            });
        }
        ui.data_mut(|d| d.insert_temp(sel_id, sel));
        if geom_changed {
            let (verts, inds) = crate::project::editing::occlude_from_triangles(&tris);
            cx.actions.push(Action::OccludeGeometry {
                item: cx.item,
                verts,
                inds,
            });
        }
    }
    ui.separator();
    item_buttons(ui, cx, "Delete Model", Some((m.bmin + m.bmax) * 0.5));
    c
}

/// `EditYmapGrassPanel` (batch tab; painting with the brush is done in the world view).
pub fn grass_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, g: &mut GrassBatch) -> bool {
    let mut c = false;
    let b = &mut g.batch;
    let mut amin = b.aabb_min.truncate();
    let mut amax = b.aabb_max.truncate();
    grid(ui, "grass", |ui| {
        row(ui, "Name", |ui| {
            ui.horizontal(|ui| {
                c |= hash_edit(ui, "grass_name", &mut b.archetype_name);
                ui.label(".ydr");
            });
        });
        row(ui, "Position", |ui| {
            if ui.button("Go To").clicked() {
                cx.actions.push(Action::GoTo((amin + amax) * 0.5));
            }
        });
        row(ui, "Extents Min:", |ui| {
            if vec3_edit(ui, &mut amin) {
                b.aabb_min = amin.extend(b.aabb_min.w);
                c = true;
            }
        });
        row(ui, "Extents Max:", |ui| {
            if vec3_edit(ui, &mut amax) {
                b.aabb_max = amax.extend(b.aabb_max.w);
                c = true;
            }
        });
        row(ui, "lodDist", |ui| c |= int_edit(ui, &mut b.lod_dist));
        row(ui, "Lod Fade Start Dist", |ui| {
            c |= f32_edit(ui, &mut b.lod_fade_start_dist)
        });
        row(ui, "Lod Inst Fade Range", |ui| {
            c |= f32_edit(ui, &mut b.lod_inst_fade_range)
        });
        row(ui, "Orient To Terrain", |ui| {
            c |= f32_edit(ui, &mut b.orient_to_terrain)
        });
        row(ui, "Scale Range", |ui| {
            c |= vec3_edit(ui, &mut b.scale_range)
        });
        row(ui, "Instances", |ui| {
            ui.label(g.instances.len().to_string())
        });
    });
    ui.horizontal(|ui| {
        if ui
            .button("Optimize Batch")
            .on_hover_text("Recalculate the extents from the instances")
            .clicked()
            && !g.instances.is_empty()
        {
            // instance positions are quantised over the batch AABB
            let (mn, mx) = (amin, amax);
            let sz = mx - mn;
            let mut lo = Vec3::splat(f32::MAX);
            let mut hi = Vec3::splat(f32::MIN);
            for i in &g.instances {
                let p = mn
                    + sz * Vec3::new(
                        i.position[0] as f32 / 65535.0,
                        i.position[1] as f32 / 65535.0,
                        i.position[2] as f32 / 65535.0,
                    );
                lo = lo.min(p);
                hi = hi.max(p);
            }
            cx.actions.push(Action::Status(format!(
                "instances span {:.1},{:.1},{:.1} - {:.1},{:.1},{:.1}",
                lo.x, lo.y, lo.z, hi.x, hi.y, hi.z
            )));
        }
    });
    ui.separator();
    item_buttons(ui, cx, "Delete Batch", None);
    c
}

/// Time cycle modifier fields.
pub fn tcmod_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, t: &mut CTimeCycleModifier) -> bool {
    let mut c = false;
    grid(ui, "tcmod", |ui| {
        row(ui, "Name:", |ui| c |= hash_edit(ui, "tc_name", &mut t.name));
        row(ui, "Min Extents:", |ui| {
            c |= vec4_edit(ui, &mut t.min_extents)
        });
        row(ui, "Max Extents:", |ui| {
            c |= vec4_edit(ui, &mut t.max_extents)
        });
        row(ui, "Percentage:", |ui| c |= f32_edit(ui, &mut t.percentage));
        row(ui, "Range:", |ui| c |= f32_edit(ui, &mut t.range));
        row(ui, "Start Hour:", |ui| c |= int_edit(ui, &mut t.start_hour));
        row(ui, "End Hour:", |ui| c |= int_edit(ui, &mut t.end_hour));
    });
    ui.separator();
    item_buttons(ui, cx, "Delete Modifier", None);
    c
}
