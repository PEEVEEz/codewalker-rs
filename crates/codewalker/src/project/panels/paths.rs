//! Path panels: `EditYndPanel`, `EditYndNodePanel`, `EditYnvPanel`, `EditYnvPolyPanel`,
//! `EditYnvPointPanel`, `EditYnvPortalPanel`, `EditTrainTrackPanel`, `EditTrainNodePanel`.

use cw_formats::ynd::{NodeLink, YndNode};
use cw_formats::ynv::{YnvPoint, YnvPoly, YnvPortal};
use cw_formats::{YndFile, YnvFile};
use cw_render::egui;
use glam::Vec3;

use super::widgets::*;
use super::{Action, FileCtx, PanelCtx, item_buttons};
use crate::project::items::set_ynd_node_position;
use crate::project::trains::{TrainNode, TrainTrack};

/// `EditYndPanel`.
pub fn ynd_panel(ui: &mut egui::Ui, cx: &mut FileCtx<'_>, path: &str, y: &mut YndFile) -> bool {
    let mut c = false;
    let ped = y.nodes.iter().filter(|n| n.is_ped_node()).count();
    grid(ui, "ynd_panel", |ui| {
        row(ui, "Area ID:", |ui| {
            ui.horizontal(|ui| {
                ui.label("X:");
                let mut x = y.cell_x;
                let mut yy = y.cell_y;
                let a = int_edit(ui, &mut x);
                ui.label("Y:");
                let b = int_edit(ui, &mut yy);
                if a || b {
                    let id = yy.clamp(0, 31) * 32 + x.clamp(0, 31);
                    y.set_area_id(id);
                    for n in &mut y.nodes {
                        n.raw.area_id = id as u16;
                    }
                    c = true;
                }
                ui.label(format!("ID: {}", y.area_id()));
            });
        });
        row(ui, "Total Nodes:", |ui| ui.label(y.nodes.len().to_string()));
        row(ui, "Vehicle Nodes:", |ui| {
            ui.label((y.nodes.len() - ped).to_string())
        });
        row(ui, "Ped Nodes:", |ui| ui.label(ped.to_string()));
        row(ui, "File Path:", |ui| ui.label(path));
        row(ui, "Project Path:", |ui| ui.label(&cx.project_path));
    });
    c
}

fn bit_box(ui: &mut egui::Ui, v: &mut u8, bit: u8, label: &str) -> bool {
    let mut on = (*v >> bit) & 1 == 1;
    if ui.checkbox(&mut on, label).changed() {
        if on {
            *v |= 1 << bit;
        } else {
            *v &= !(1 << bit);
        }
        return true;
    }
    false
}

fn bits_field(ui: &mut egui::Ui, v: &mut u8, shift: u8, mask: u8, label: &str) -> bool {
    let mut x = (*v >> shift) & mask;
    let mut c = false;
    ui.horizontal(|ui| {
        ui.label(label);
        if ui
            .add(egui::DragValue::new(&mut x).range(0..=mask))
            .changed()
        {
            *v = (*v & !(mask << shift)) | ((x & mask) << shift);
            c = true;
        }
    });
    c
}

/// `EditYndNodePanel`.
pub fn ynd_node_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, n: &mut YndNode) -> bool {
    let mut c = false;
    let mut pos = n.position;
    grid(ui, "ynd_node", |ui| {
        row(ui, "Position:", |ui| {
            ui.horizontal(|ui| {
                if vec3_edit(ui, &mut pos) {
                    set_ynd_node_position(n, pos);
                    c = true;
                }
                if ui.button("Go to").clicked() {
                    cx.actions.push(Action::GoTo(n.position));
                }
            });
        });
        row(ui, "Area ID:", |ui| ui.label(n.raw.area_id.to_string()));
        row(ui, "Node ID:", |ui| {
            ui.horizontal(|ui| {
                ui.label(n.raw.node_id.to_string());
                ui.weak("(These will be set automatically)");
            })
        });
        row(ui, "Street (hash):", |ui| {
            c |= hash_edit(ui, "ynd_street", &mut n.raw.street_name)
        });
    });
    egui::CollapsingHeader::new("Node Properties")
        .default_open(true)
        .show(ui, |ui| {
            ui.columns(3, |cols| {
                let ui = &mut cols[0];
                ui.label(format!("Flags 0  0x{:02X}", n.raw.flags0));
                for (b, l) in [
                    "FillGroup1",
                    "FillGroup2",
                    "FillGroup3",
                    "Offroad",
                    " [Not used]",
                    "NoBigVehicles",
                    "CannotGoRight",
                    "CannotGoLeft",
                ]
                .iter()
                .enumerate()
                {
                    c |= bit_box(ui, &mut n.raw.flags0, b as u8, l);
                }
                ui.label(format!("Flags 1  0x{:02X}", n.raw.flags1));
                for (b, l) in ["SlipLane", "IndicateKeepLeft", "IndicateKeepRight"]
                    .iter()
                    .enumerate()
                {
                    c |= bit_box(ui, &mut n.raw.flags1, b as u8, l);
                }
                c |= bits_field(ui, &mut n.raw.flags1, 3, 31, "Special Type:");
                let ui = &mut cols[1];
                ui.label(format!("Flags 2  0x{:02X}", n.raw.flags2));
                for (b, l) in [
                    "NoGPS",
                    " [Not used]",
                    "Junction",
                    " [Not used]",
                    "SwitchedOffOriginal",
                    "WaterNode",
                    "HighwayOrLowBridge",
                    "SwitchedOff",
                ]
                .iter()
                .enumerate()
                {
                    c |= bit_box(ui, &mut n.raw.flags2, b as u8, l);
                }
                ui.label(format!("Flags 3  0x{:02X}", n.raw.flags3));
                c |= bit_box(ui, &mut n.raw.flags3, 0, "Tunnel (Temporarily break GPS)");
                c |= bits_field(ui, &mut n.raw.flags3, 1, 127, "Heuristic (Automatic):");
                let ui = &mut cols[2];
                ui.label(format!("Flags 4  0x{:02X}", n.raw.flags4));
                c |= bits_field(ui, &mut n.raw.flags4, 0, 15, "Density:");
                c |= bits_field(ui, &mut n.raw.flags4, 4, 7, "Deadendness:");
                c |= bit_box(ui, &mut n.raw.flags4, 7, "LeftTurnOnly");
                ui.label("Flags 5");
                let mut lc = n.link_count_unk;
                let mut x = lc;
                c |= bit_box(ui, &mut x, 0, "Has junction heightmap");
                c |= bits_field(ui, &mut x, 1, 3, "Speed:");
                if x != lc {
                    lc = x;
                    n.link_count_unk = lc & 7;
                    n.raw.link_count_flags = (n.raw.link_count_flags & !7) | (lc & 7);
                }
            });
        });
    egui::CollapsingHeader::new(format!("Path Links ({})", n.links.len())).show(ui, |ui| {
        let mut remove = None;
        for (i, l) in n.links.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.group(|ui| {
                    c |= link_fields(ui, l);
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            n.links.remove(i);
            c = true;
        }
        if ui.button("Add").clicked() {
            n.links.push(NodeLink {
                area_id: n.raw.area_id,
                node_id: n.raw.node_id,
                flags0: 0,
                flags1: 0,
                flags2: 0x22,
                link_length: 0,
            });
            c = true;
        }
    });
    ui.separator();
    item_buttons(ui, cx, "Delete Node", None);
    c
}

fn link_fields(ui: &mut egui::Ui, l: &mut NodeLink) -> bool {
    let mut c = false;
    ui.horizontal(|ui| {
        ui.label("Area ID:");
        c |= int_edit(ui, &mut l.area_id);
        ui.label("Node ID:");
        c |= int_edit(ui, &mut l.node_id);
        ui.label("Link length:");
        c |= int_edit(ui, &mut l.link_length);
    });
    ui.horizontal(|ui| {
        c |= bit_box(ui, &mut l.flags0, 0, "GPS Both Ways");
        c |= bit_box(ui, &mut l.flags0, 1, "Block If No Lanes");
        c |= bits_field(ui, &mut l.flags0, 2, 3, "Tilt Offset:");
        c |= bits_field(ui, &mut l.flags0, 4, 15, "Tilt:");
    });
    ui.horizontal(|ui| {
        c |= bit_box(ui, &mut l.flags1, 0, "Tilt Falloff 2");
        c |= bit_box(ui, &mut l.flags1, 1, "Narrow Road");
        c |= bit_box(ui, &mut l.flags1, 2, "LeadsToDeadEnd");
        c |= bit_box(ui, &mut l.flags1, 3, "LeadsFromDeadEnd");
        c |= bits_field(ui, &mut l.flags1, 4, 7, "Offset:");
        c |= bit_box(ui, &mut l.flags1, 7, "Negative Offset");
    });
    ui.horizontal(|ui| {
        c |= bit_box(ui, &mut l.flags2, 0, "Don't Use For Navigation");
        c |= bit_box(ui, &mut l.flags2, 1, "Shortcut");
        c |= bits_field(ui, &mut l.flags2, 2, 7, "Back lanes:");
        c |= bits_field(ui, &mut l.flags2, 5, 7, "Fwd lanes:");
    });
    c
}

/// `EditYnvPanel`.
pub fn ynv_panel(ui: &mut egui::Ui, cx: &mut FileCtx<'_>, path: &str, y: &mut YnvFile) -> bool {
    let mut c = false;
    let n = &mut y.nav;
    grid(ui, "ynv_panel", |ui| {
        row(ui, "Area ID:", |ui| {
            ui.label(format!(
                "X: {}  Y: {}  ID: {}",
                n.area_id % 100,
                n.area_id / 100,
                n.area_id
            ))
        });
        row(ui, "AABB Size:", |ui| c |= vec3_edit(ui, &mut n.aabb_size));
        row(ui, "Vertex count:", |ui| {
            ui.label(y.vertices.len().to_string())
        });
        row(ui, "Poly count:", |ui| ui.label(y.polys.len().to_string()));
        row(ui, "Portal count:", |ui| {
            ui.label(y.portals.len().to_string())
        });
        row(ui, "Portal link count:", |ui| {
            ui.label(n.portal_links.len().to_string())
        });
        row(ui, "Point count:", |ui| {
            ui.label(y.points.len().to_string())
        });
        row(ui, "Byte count:", |ui| ui.label(n.total_bytes.to_string()));
        row(ui, "Content flags", |ui| {
            let mut f = n.content_flags.0;
            ui.horizontal(|ui| {
                for (b, l) in ["Polygons", "Portals", "Vehicle", "Water", "DLC"]
                    .iter()
                    .enumerate()
                {
                    let mut on = (f >> b) & 1 == 1;
                    if ui.checkbox(&mut on, *l).changed() {
                        f ^= 1 << b;
                        c = true;
                    }
                }
            });
            n.content_flags.0 = f;
        });
        row(ui, "Unk hash?:", |ui| {
            ui.horizontal(|ui| {
                c |= int_edit(ui, &mut n.version_unk2);
                ui.weak("(2244687201 for global, 0 for vehicle)");
            })
        });
        row(ui, "Adj Area IDs:", |ui| {
            ui.label(
                n.adj_area_ids
                    .values()
                    .iter()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        });
        row(ui, "Rpf Path:", |ui| ui.label(path));
        row(ui, "Project Path:", |ui| ui.label(&cx.project_path));
    });
    c
}

/// `EditYnvPolyPanel`.
pub fn ynv_poly_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, p: &mut YnvPoly) -> bool {
    let mut c = false;
    grid(ui, "ynv_poly", |ui| {
        row(ui, "Area ID:", |ui| c |= int_edit(ui, &mut p.raw.area_id));
        row(ui, "Part ID:", |ui| ui.label(p.raw.part_id().to_string()));
        row(ui, "Portal Link:", |ui| {
            ui.label(p.raw.portal_link_id().to_string())
        });
        row(ui, "Portal count:", |ui| {
            ui.label(p.raw.portal_link_count().to_string())
        });
        row(ui, "Flags:", |ui| {
            ui.vertical(|ui| {
                c |= int_edit(ui, &mut p.raw.poly_flags0);
                c |= int_edit(ui, &mut p.raw.poly_flags1);
                c |= int_edit(ui, &mut p.raw.poly_flags2);
            });
        });
        row(ui, "CentroidX:", |ui| ui.label(p.raw.unk_x().to_string()));
        row(ui, "CentroidY:", |ui| ui.label(p.raw.unk_y().to_string()));
        row(ui, "Vertices:", |ui| ui.label(p.vertices.len().to_string()));
    });
    ui.separator();
    // vertex positions (anticlockwise); edges are rebuilt as open edges for new vertices
    let mut del = None;
    let mut add = false;
    egui::CollapsingHeader::new("Vertices")
        .id_salt("ynv_poly_verts")
        .default_open(p.vertices.len() <= 8)
        .show(ui, |ui| {
            for (i, v) in p.vertices.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("{i}:"));
                    c |= vec3_edit(ui, v);
                    if ui
                        .small_button("x")
                        .on_hover_text("Remove vertex")
                        .clicked()
                    {
                        del = Some(i);
                    }
                });
            }
            if ui.button("Add vertex").clicked() {
                add = true;
            }
        });
    if let Some(i) = del
        && p.vertices.len() > 3
    {
        p.vertices.remove(i);
        if i < p.edges.len() {
            p.edges.remove(i);
        }
        if i < p.indices.len() {
            p.indices.remove(i);
        }
        c = true;
    }
    if add && let (Some(&a), Some(&b)) = (p.vertices.last(), p.vertices.first()) {
        p.vertices.push((a + b) * 0.5);
        if !p.edges.is_empty() {
            let mut e = cw_formats::ynv::YnvEdge::default();
            e.raw.poly1.0 = 0x3FFF << 5;
            e.raw.poly2.0 = 0x3FFF << 5;
            e.area_id1 = 0x3FFF;
            e.area_id2 = 0x3FFF;
            p.edges.push(e);
        }
        c = true;
    }
    if c && !p.vertices.is_empty() {
        p.position = p.vertices.iter().copied().sum::<Vec3>() / p.vertices.len() as f32;
    }
    ui.separator();
    item_buttons(ui, cx, "Delete Polygon", Some(p.position));
    c
}

/// `EditYnvPointPanel`.
pub fn ynv_point_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, p: &mut YnvPoint) -> bool {
    let mut c = false;
    grid(ui, "ynv_point", |ui| {
        row(ui, "Position:", |ui| c |= vec3_edit(ui, &mut p.position));
        row(ui, "Rotation:", |ui| c |= int_edit(ui, &mut p.raw.angle));
        row(ui, "Type:", |ui| c |= int_edit(ui, &mut p.raw.ty));
    });
    ui.separator();
    item_buttons(ui, cx, "Delete Point", Some(p.position));
    c
}

/// `EditYnvPortalPanel`.
pub fn ynv_portal_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, p: &mut YnvPortal) -> bool {
    let mut c = false;
    let r = &mut p.raw;
    grid(ui, "ynv_portal", |ui| {
        row(ui, "From Position:", |ui| {
            c |= vec3_edit(ui, &mut p.position_from)
        });
        row(ui, "To Position:", |ui| {
            c |= vec3_edit(ui, &mut p.position_to)
        });
        row(ui, "Rotation:", |ui| c |= int_edit(ui, &mut r.angle));
        row(ui, "Type:", |ui| c |= int_edit(ui, &mut r.ty));
        row(ui, "From Area ID:", |ui| {
            ui.label(r.area_id_from().to_string())
        });
        row(ui, "To Area ID:", |ui| ui.label(r.area_id_to().to_string()));
        row(ui, "From Poly ID 1:", |ui| {
            c |= int_edit(ui, &mut r.poly_id_from1)
        });
        row(ui, "From Poly ID 2:", |ui| {
            c |= int_edit(ui, &mut r.poly_id_from2)
        });
        row(ui, "To Poly ID 1:", |ui| {
            c |= int_edit(ui, &mut r.poly_id_to1)
        });
        row(ui, "To Poly ID 2:", |ui| {
            c |= int_edit(ui, &mut r.poly_id_to2)
        });
        row(ui, "Unk 1:", |ui| c |= int_edit(ui, &mut r.flags_unk));
        row(ui, "Unk 2:", |ui| c |= int_edit(ui, &mut r.area_flags));
    });
    let from = p.position_from;
    ui.separator();
    item_buttons(ui, cx, "Delete Portal", Some(from));
    c
}

/// `EditTrainTrackPanel`.
pub fn train_track_panel(
    ui: &mut egui::Ui,
    cx: &mut FileCtx<'_>,
    path: &str,
    t: &mut TrainTrack,
) -> bool {
    let mut c = false;
    grid(ui, "train_track", |ui| {
        row(ui, "filename:", |ui| {
            c |= string_edit(ui, "tt_file", &mut t.filename)
        });
        row(ui, "trainConfigName:", |ui| {
            c |= string_edit(ui, "tt_cfg", &mut t.train_config_name)
        });
        row(ui, "", |ui| {
            ui.horizontal(|ui| {
                c |= ui
                    .checkbox(&mut t.is_ping_pong_track, "isPingPongTrack")
                    .changed();
                c |= ui
                    .checkbox(&mut t.stops_at_stations, "stopsAtStations")
                    .changed();
                c |= ui
                    .checkbox(&mut t.mp_stops_at_stations, "MPstopsAtStations")
                    .changed();
            })
        });
        row(ui, "speed:", |ui| c |= f32_edit(ui, &mut t.speed));
        row(ui, "brakingDist:", |ui| {
            c |= f32_edit(ui, &mut t.braking_dist)
        });
        row(ui, "File Path:", |ui| ui.label(path));
        row(ui, "Project Path:", |ui| ui.label(&cx.project_path));
    });
    ui.label(format!(
        "Node count: {}, station count: {}",
        t.nodes.len(),
        t.station_count()
    ));
    c
}

/// `EditTrainNodePanel`.
pub fn train_node_panel(ui: &mut egui::Ui, cx: &mut PanelCtx<'_>, n: &mut TrainNode) -> bool {
    let mut c = false;
    grid(ui, "train_node", |ui| {
        row(ui, "Position:", |ui| {
            ui.horizontal(|ui| {
                c |= vec3_edit(ui, &mut n.position);
                if ui.button("Go to").clicked() {
                    cx.actions.push(Action::GoTo(n.position));
                }
            });
        });
        row(ui, "Type:", |ui| c |= int_edit(ui, &mut n.node_type));
    });
    ui.separator();
    item_buttons(ui, cx, "Delete Node", None);
    c
}

/// Lines of a train track for the world overlay.
pub fn train_lines(t: &TrainTrack, out: &mut Vec<(Vec3, Vec3, [u8; 4])>) {
    for w in t.nodes.windows(2) {
        out.push((w[0].position, w[1].position, w[0].colour()));
    }
}
