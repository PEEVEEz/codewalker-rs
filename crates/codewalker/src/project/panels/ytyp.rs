//! Ytyp panels: `EditYtypPanel`, `EditYtypArchetypePanel`, `EditYtypMloRoomPanel`,
//! `EditYtypMloPortalPanel`, `EditYtypMloEntSetPanel`, plus the MLO entity editor.

use cw_meta::YtypFile;
use cw_meta::ymap::CEntityDef;
use cw_meta::ytyp::{Archetype, ArchetypeKind, MloEntitySet, MloPortal};
use cw_render::egui;

use super::widgets::*;
use super::{Action, FileCtx, PanelCtx, item_buttons};
use crate::project::items::{ItemKind, MloRoom};

/// `EditYtypPanel`: name, dependencies and counts.
pub fn ytyp_panel(
    ui: &mut egui::Ui,
    cx: &mut FileCtx<'_>,
    file_name: &str,
    path: &str,
    y: &mut YtypFile,
) -> bool {
    let mut c = false;
    ui.heading(file_name);
    grid(ui, "ytyp_panel", |ui| {
        row(ui, "Name:", |ui| {
            if hash_edit(ui, "ytyp_name", &mut y.name_hash) {
                y.name = hash_name(y.name_hash);
                y.cmap_types.name = y.name_hash;
                c = true;
            }
        });
        row(ui, "Archetypes:", |ui| {
            ui.label(y.archetypes.len().to_string())
        });
        row(ui, "File location:", |ui| ui.label(path));
        row(ui, "Project path:", |ui| ui.label(&cx.project_path));
    });
    ui.label("Dependencies:");
    let mut text = y
        .dependencies
        .iter()
        .map(|h| hash_name(*h))
        .collect::<Vec<_>>()
        .join("\n");
    if ui
        .add(egui::TextEdit::multiline(&mut text).desired_rows(3))
        .changed()
    {
        y.dependencies = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(cw_core::jenk_index::parse_hash)
            .collect();
        c = true;
    }
    c
}

/// `EditYtypArchetypePanel`.
pub fn archetype_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, a: &mut Archetype) -> bool {
    let mut c = false;
    let b = &mut a.base;
    ui.heading(format!("Archetype: {}", hash_name(b.name)));
    egui::CollapsingHeader::new("Base Archetype Def")
        .default_open(true)
        .show(ui, |ui| {
            grid(ui, "arch_base", |ui| {
                row(ui, "Name:", |ui| {
                    c |= hash_edit(ui, "arch_name", &mut b.name)
                });
                row(ui, "Asset Name:", |ui| {
                    c |= hash_edit(ui, "arch_asset", &mut b.asset_name)
                });
                row(ui, "Lod Dist:", |ui| c |= f32_edit(ui, &mut b.lod_dist));
                row(ui, "HD Texture Dist:", |ui| {
                    c |= f32_edit(ui, &mut b.hd_texture_dist)
                });
                row(ui, "Texture Dictionary:", |ui| {
                    c |= hash_edit(ui, "arch_txd", &mut b.texture_dictionary)
                });
                row(ui, "Clip Dictionary:", |ui| {
                    c |= hash_edit(ui, "arch_clip", &mut b.clip_dictionary)
                });
                row(ui, "Drawable Dictionary:", |ui| {
                    c |= hash_edit(ui, "arch_ydd", &mut b.drawable_dictionary)
                });
                row(ui, "Physics Dictionary:", |ui| {
                    c |= hash_edit(ui, "arch_phys", &mut b.physics_dictionary)
                });
                row(ui, "Asset Type:", |ui| {
                    c |= combo_i32(ui, "arch_assettype", &mut b.asset_type, ASSET_TYPES)
                });
                row(ui, "Special Attribute:", |ui| {
                    c |= int_edit(ui, &mut b.special_attribute)
                });
                row(ui, "Flags:", |ui| {
                    c |= flags_edit(ui, "arch_flags", &mut b.flags, ARCHETYPE_FLAGS)
                });
                row(ui, "BBMin:", |ui| c |= vec3_edit(ui, &mut b.bb_min));
                row(ui, "BBMax:", |ui| c |= vec3_edit(ui, &mut b.bb_max));
                row(ui, "BSCenter:", |ui| c |= vec3_edit(ui, &mut b.bs_centre));
                row(ui, "BSRadius:", |ui| c |= f32_edit(ui, &mut b.bs_radius));
            });
        });
    if a.kind == ArchetypeKind::Time {
        egui::CollapsingHeader::new("Time Archetype Def").show(ui, |ui| {
            let names = time_flag_names();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            grid(ui, "arch_time", |ui| {
                row(ui, "Time Flags:", |ui| {
                    c |= flags_edit(ui, "arch_timeflags", &mut a.time_flags, &names)
                });
            });
        });
    }
    if let Some(m) = &mut a.mlo {
        egui::CollapsingHeader::new("Mlo Archetype Def").show(ui, |ui| {
            grid(ui, "arch_mlo", |ui| {
                row(ui, "Mlo Flags:", |ui| {
                    c |= int_edit(ui, &mut m.def.mlo_flags)
                });
                row(ui, "Entities:", |ui| ui.label(m.entities.len().to_string()));
                row(ui, "Rooms:", |ui| ui.label(m.rooms.len().to_string()));
                row(ui, "Portals:", |ui| ui.label(m.portals.len().to_string()));
                row(ui, "Entity Sets:", |ui| {
                    ui.label(m.entity_sets.len().to_string())
                });
            });
            if ui.button("Update Portal Counts").clicked() {
                // MloArchetype.UpdatePortalCounts: count the portals touching each room
                for (ri, r) in m.rooms.iter_mut().enumerate() {
                    r.portal_count = m
                        .portals
                        .iter()
                        .filter(|p| p.def.room_from as usize == ri || p.def.room_to as usize == ri)
                        .count() as u32;
                }
                c = true;
            }
        });
    }
    ui.separator();
    ui.horizontal(|ui| {
        if ui.button("Delete Archetype").clicked() {
            cx.actions.push(Action::Delete(cx.item));
        }
        if a.mlo.is_some() && ui.button("New Mlo Entity").clicked() {
            cx.actions.push(Action::NewMloEntity {
                file: cx.item.file,
                archetype: cx.item.index,
            });
        }
    });
    c
}

/// Entity editor used for MLO entities (same fields as `EditYmapEntityPanel`).
pub fn entity_def_fields(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, d: &mut CEntityDef) -> bool {
    let mut c = false;
    grid(ui, "mlo_entity", |ui| {
        row(ui, "Archetype:", |ui| {
            ui.horizontal(|ui| {
                c |= hash_edit(ui, "mloent_arch", &mut d.archetype_name);
                if ui.button("Edit Archetype...").clicked() {
                    cx.actions.push(Action::EditArchetype(d.archetype_name));
                }
            });
        });
        row(ui, "Flags:", |ui| {
            c |= flags_edit(ui, "mloent_flags", &mut d.flags, ENTITY_FLAGS)
        });
        row(ui, "GUID:", |ui| c |= int_edit(ui, &mut d.guid));
        row(ui, "Position:", |ui| c |= vec3_edit(ui, &mut d.position));
        row(ui, "Rotation:", |ui| c |= vec4_edit(ui, &mut d.rotation));
        row(ui, "ScaleXY:", |ui| c |= f32_edit(ui, &mut d.scale_xy));
        row(ui, "ScaleZ:", |ui| c |= f32_edit(ui, &mut d.scale_z));
        row(ui, "ParentIndex:", |ui| {
            c |= int_edit(ui, &mut d.parent_index)
        });
        row(ui, "LodDist:", |ui| c |= f32_edit(ui, &mut d.lod_dist));
        row(ui, "ChildLodDist:", |ui| {
            c |= f32_edit(ui, &mut d.child_lod_dist)
        });
        row(ui, "LodLevel:", |ui| {
            c |= combo_i32(ui, "mloent_lod", &mut d.lod_level, LOD_LEVELS)
        });
        row(ui, "NumChildren:", |ui| {
            c |= int_edit(ui, &mut d.num_children)
        });
        row(ui, "PriorityLevel:", |ui| {
            c |= combo_i32(ui, "mloent_prio", &mut d.priority_level, PRIORITY_LEVELS)
        });
        row(ui, "AOMultiplier:", |ui| {
            c |= int_edit(ui, &mut d.ambient_occlusion_multiplier)
        });
        row(ui, "ArtificialAO:", |ui| {
            c |= int_edit(ui, &mut d.artificial_ambient_occlusion)
        });
        row(ui, "TintValue:", |ui| c |= int_edit(ui, &mut d.tint_value));
    });
    c
}

/// MLO entity panel.
pub fn mlo_entity_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, d: &mut CEntityDef) -> bool {
    ui.heading(format!("Mlo Entity: {}", hash_name(d.archetype_name)));
    let c = entity_def_fields(ui, cx, d);
    ui.weak("Position and rotation are relative to the MLO instance.");
    ui.separator();
    item_buttons(ui, cx, "Delete Entity", None);
    c
}

/// `EditYtypMloRoomPanel`.
pub fn mlo_room_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, r: &mut MloRoom) -> bool {
    let mut c = false;
    grid(ui, "mlo_room", |ui| {
        row(ui, "Name: ", |ui| {
            c |= string_edit(ui, "room_name", &mut r.name)
        });
        row(ui, "BB Min:", |ui| c |= vec3_edit(ui, &mut r.def.bb_min));
        row(ui, "BB Max:", |ui| c |= vec3_edit(ui, &mut r.def.bb_max));
        row(ui, "Flags:", |ui| c |= int_edit(ui, &mut r.def.flags));
        row(ui, "Blend:", |ui| c |= f32_edit(ui, &mut r.def.blend));
        row(ui, "Timecycle:", |ui| {
            c |= hash_edit(ui, "room_tc", &mut r.def.timecycle_name)
        });
        row(ui, "Timecycle 2:", |ui| {
            c |= hash_edit(ui, "room_tc2", &mut r.def.secondary_timecycle_name)
        });
        row(ui, "Portal Count:", |ui| {
            c |= int_edit(ui, &mut r.def.portal_count)
        });
        row(ui, "Floor ID:", |ui| c |= int_edit(ui, &mut r.def.floor_id));
        row(ui, "Exterior Vis Depth:", |ui| {
            c |= int_edit(ui, &mut r.def.exterior_visibility_depth)
        });
    });
    ui.separator();
    mlo_buttons(ui, cx, "Delete Room");
    c
}

fn mlo_buttons(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, delete: &str) {
    ui.horizontal(|ui| {
        let arch = match cx.item.kind {
            ItemKind::MloRoom { archetype }
            | ItemKind::MloPortal { archetype }
            | ItemKind::MloEntitySet { archetype } => archetype,
            _ => 0,
        };
        if ui.button("Add Entity").clicked() {
            cx.actions.push(Action::NewMloEntity {
                file: cx.item.file,
                archetype: arch,
            });
        }
        if ui.button(delete).clicked() {
            cx.actions.push(Action::Delete(cx.item));
        }
    });
}

/// `EditYtypMloPortalPanel`.
pub fn mlo_portal_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, p: &mut MloPortal) -> bool {
    let mut c = false;
    grid(ui, "mlo_portal", |ui| {
        row(ui, "Room From: ", |ui| {
            c |= int_edit(ui, &mut p.def.room_from)
        });
        row(ui, "Room To: ", |ui| c |= int_edit(ui, &mut p.def.room_to));
        row(ui, "Flags:", |ui| c |= int_edit(ui, &mut p.def.flags));
        row(ui, "Mirror Priority: ", |ui| {
            c |= int_edit(ui, &mut p.def.mirror_priority)
        });
        row(ui, "Opacity: ", |ui| c |= int_edit(ui, &mut p.def.opacity));
        row(ui, "Audio Occlusion: ", |ui| {
            c |= int_edit(ui, &mut p.def.audio_occlusion)
        });
        row(ui, "Corners: ", |ui| {
            ui.vertical(|ui| {
                for v in p.corners.iter_mut() {
                    c |= vec3_edit(ui, v);
                }
            });
        });
    });
    ui.separator();
    mlo_buttons(ui, cx, "Delete Portal");
    c
}

/// `EditYtypMloEntSetPanel`.
pub fn mlo_entity_set_panel(
    ui: &mut egui::Ui,
    cx: &mut PanelCtx<'_>,
    s: &mut MloEntitySet,
) -> bool {
    let mut c = false;
    grid(ui, "mlo_entset", |ui| {
        row(ui, "Name: ", |ui| {
            c |= hash_edit(ui, "entset_name", &mut s.def.name)
        });
        row(ui, "Locations:", |ui| {
            ui.vertical(|ui| {
                for (i, loc) in s.locations.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!(
                            "{}: {}",
                            i,
                            s.entities
                                .get(i)
                                .map(|e| hash_name(e.archetype_name))
                                .unwrap_or_default()
                        ));
                        ui.label("Room:");
                        c |= int_edit(ui, loc);
                    });
                }
            });
        });
    });
    ui.separator();
    mlo_buttons(ui, cx, "Delete Entity Set");
    c
}
