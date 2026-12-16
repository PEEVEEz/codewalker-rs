//! `ProjectExplorerPanel`: the project tree (project → file kind folders → files → item
//! groups → items).

use cw_render::egui;

use crate::project::Sel;
use crate::project::cwproj::ProjectFileKind;
use cw_formats::rel::RelDatFileType;
use cw_formats::rel_dat151::{
    DAT151_AMBIENT_RULE, DAT151_AMBIENT_ZONE, DAT151_AMBIENT_ZONE_LIST, DAT151_INTERIOR_ROOM,
    DAT151_INTERIOR_SETTINGS, DAT151_STATIC_EMITTER, DAT151_STATIC_EMITTER_LIST,
};

use crate::project::items::{ItemKind, ItemRef, item_count, item_label};
use crate::project::model::{FileData, FileId, Project, ProjectEntry};

/// Events from the tree.
#[derive(Default)]
pub struct ExplorerOut {
    /// A node was clicked.
    pub select: Option<Sel>,
    /// A node was double-clicked (`OnItemActivated`: go to the item).
    pub activate: Option<Sel>,
    /// "Remove from Project" from a file's context menu.
    pub remove_file: Option<FileId>,
    /// "Save" from a file's context menu.
    pub save_file: Option<FileId>,
}

fn node(
    ui: &mut egui::Ui,
    text: String,
    selected: bool,
    sel: Sel,
    out: &mut ExplorerOut,
) -> egui::Response {
    let r = ui.selectable_label(selected, text);
    if r.clicked() {
        out.select = Some(sel);
    }
    if r.double_clicked() {
        out.activate = Some(sel);
    }
    r
}

fn item_list(
    ui: &mut egui::Ui,
    p: &Project,
    file: FileId,
    kind: ItemKind,
    title: &str,
    cur: &Sel,
    out: &mut ExplorerOut,
) {
    let n = item_count(p, file, kind);
    if n == 0 {
        return;
    }
    let id = ui.scope_id().with(("list", file, format!("{kind:?}")));
    egui::CollapsingHeader::new(format!("{title} ({n})"))
        .id_salt(id)
        .show(ui, |ui| {
            let row_h = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical()
                .id_salt(id.with("scroll"))
                .max_height(320.0)
                .auto_shrink([false, true])
                .show_rows(ui, row_h, n, |ui, range| {
                    for i in range {
                        let r = ItemRef {
                            file,
                            kind,
                            index: i,
                        };
                        let selected = *cur == Sel::Item(r);
                        let resp = node(ui, item_label(p, r), selected, Sel::Item(r), out);
                        if selected && out.select.is_none() {
                            let _ = resp;
                        }
                    }
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn index_list(
    ui: &mut egui::Ui,
    p: &Project,
    file: FileId,
    kind: ItemKind,
    title: &str,
    indices: &[usize],
    cur: &Sel,
    out: &mut ExplorerOut,
) {
    if indices.is_empty() {
        return;
    }
    let id = ui.scope_id().with(("ilist", file, title));
    egui::CollapsingHeader::new(format!("{title} ({})", indices.len()))
        .id_salt(id)
        .show(ui, |ui| {
            let row_h = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical()
                .id_salt(id.with("scroll"))
                .max_height(320.0)
                .auto_shrink([false, true])
                .show_rows(ui, row_h, indices.len(), |ui, range| {
                    for i in range {
                        let r = ItemRef {
                            file,
                            kind,
                            index: indices[i],
                        };
                        let selected = *cur == Sel::Item(r);
                        node(ui, item_label(p, r), selected, Sel::Item(r), out);
                    }
                });
        });
}

fn file_children(
    ui: &mut egui::Ui,
    p: &Project,
    e: &ProjectEntry,
    cur: &Sel,
    out: &mut ExplorerOut,
) {
    let f = e.id;
    match &e.data {
        FileData::Ymap(_) => {
            item_list(ui, p, f, ItemKind::Entity, "Entities", cur, out);
            item_list(ui, p, f, ItemKind::CarGen, "Car Generators", cur, out);
            item_list(ui, p, f, ItemKind::LodLight, "LOD Lights", cur, out);
            item_list(ui, p, f, ItemKind::BoxOccluder, "Box Occluders", cur, out);
            item_list(ui, p, f, ItemKind::OccludeModel, "Occlude Models", cur, out);
            item_list(ui, p, f, ItemKind::GrassBatch, "Grass Batches", cur, out);
            item_list(
                ui,
                p,
                f,
                ItemKind::TimeCycleModifier,
                "Time Cycle Modifiers",
                cur,
                out,
            );
        }
        FileData::Ytyp(y) => {
            let n = y.archetypes.len();
            egui::CollapsingHeader::new(format!("Archetypes ({n})"))
                .id_salt(("archs", f))
                .default_open(true)
                .show(ui, |ui| {
                    for (i, a) in y.archetypes.iter().enumerate() {
                        let r = ItemRef {
                            file: f,
                            kind: ItemKind::Archetype,
                            index: i,
                        };
                        let label = item_label(p, r);
                        if a.mlo.is_some() {
                            let resp = egui::CollapsingHeader::new(label)
                                .id_salt(("arch", f, i))
                                .show(ui, |ui| {
                                    if ui.small_button("Edit archetype").clicked() {
                                        out.select = Some(Sel::Item(r));
                                    }
                                    item_list(
                                        ui,
                                        p,
                                        f,
                                        ItemKind::MloEntity { archetype: i },
                                        "Entities",
                                        cur,
                                        out,
                                    );
                                    item_list(
                                        ui,
                                        p,
                                        f,
                                        ItemKind::MloRoom { archetype: i },
                                        "Rooms",
                                        cur,
                                        out,
                                    );
                                    item_list(
                                        ui,
                                        p,
                                        f,
                                        ItemKind::MloPortal { archetype: i },
                                        "Portals",
                                        cur,
                                        out,
                                    );
                                    item_list(
                                        ui,
                                        p,
                                        f,
                                        ItemKind::MloEntitySet { archetype: i },
                                        "Entity Sets",
                                        cur,
                                        out,
                                    );
                                });
                            if resp.header_response.clicked() {
                                out.select = Some(Sel::Item(r));
                            }
                        } else {
                            node(ui, label, *cur == Sel::Item(r), Sel::Item(r), out);
                        }
                    }
                });
        }
        FileData::Ynd(_) => item_list(ui, p, f, ItemKind::YndNode, "Nodes", cur, out),
        FileData::Ynv(_) => {
            item_list(ui, p, f, ItemKind::YnvPoly, "Polygons", cur, out);
            item_list(ui, p, f, ItemKind::YnvPoint, "Points", cur, out);
            item_list(ui, p, f, ItemKind::YnvPortal, "Portals", cur, out);
        }
        FileData::Trains(_) => item_list(ui, p, f, ItemKind::TrainNode, "Nodes", cur, out),
        FileData::Scenario(_) => {
            item_list(ui, p, f, ItemKind::ScenarioPoint, "Points", cur, out);
            item_list(ui, p, f, ItemKind::ScenarioNode, "Chain Nodes", cur, out);
            item_list(ui, p, f, ItemKind::ScenarioEdge, "Chain Edges", cur, out);
            item_list(ui, p, f, ItemKind::ScenarioCluster, "Clusters", cur, out);
            item_list(
                ui,
                p,
                f,
                ItemKind::ScenarioEntity,
                "Entity Overrides",
                cur,
                out,
            );
        }
        FileData::AudioRel(rel) => {
            if rel.rel_type != RelDatFileType::Dat151 {
                item_list(ui, p, f, ItemKind::AudioItem, "Items", cur, out);
                return;
            }
            // `ProjectExplorerPanel.LoadAudioFileTreeNodes`: grouped by type
            let groups: [(&str, &[u8]); 7] = [
                ("Ambient Zones", &[DAT151_AMBIENT_ZONE]),
                ("Ambient Rules", &[DAT151_AMBIENT_RULE]),
                ("Static Emitters", &[DAT151_STATIC_EMITTER]),
                ("Ambient Zone Lists", &[DAT151_AMBIENT_ZONE_LIST]),
                ("Static Emitter Lists", &[DAT151_STATIC_EMITTER_LIST]),
                ("Interiors", &[DAT151_INTERIOR_SETTINGS]),
                ("Interior Rooms", &[DAT151_INTERIOR_ROOM]),
            ];
            let known: Vec<u8> = groups.iter().flat_map(|g| g.1.iter().copied()).collect();
            for (title, ids) in groups {
                let idx: Vec<usize> = (0..rel.datas.len())
                    .filter(|&i| ids.contains(&rel.datas[i].type_id))
                    .collect();
                index_list(ui, p, f, ItemKind::AudioItem, title, &idx, cur, out);
            }
            let other: Vec<usize> = (0..rel.datas.len())
                .filter(|&i| !known.contains(&rel.datas[i].type_id))
                .collect();
            index_list(
                ui,
                p,
                f,
                ItemKind::AudioItem,
                "Other Items",
                &other,
                cur,
                out,
            );
        }
        FileData::Ybn(_) => {
            let n = item_count(p, f, ItemKind::Bounds);
            for bi in 0..n {
                let r = ItemRef {
                    file: f,
                    kind: ItemKind::Bounds,
                    index: bi,
                };
                let label = item_label(p, r);
                let resp = egui::CollapsingHeader::new(label)
                    .id_salt(("bounds", f, bi))
                    .default_open(bi == 0 && n == 1)
                    .show(ui, |ui| {
                        if ui.small_button("Edit bounds").clicked() {
                            out.select = Some(Sel::Item(r));
                        }
                        item_list(
                            ui,
                            p,
                            f,
                            ItemKind::BoundPoly { bounds: bi },
                            "Polygons",
                            cur,
                            out,
                        );
                        item_list(
                            ui,
                            p,
                            f,
                            ItemKind::BoundVertex { bounds: bi },
                            "Vertices",
                            cur,
                            out,
                        );
                    });
                if resp.header_response.clicked() {
                    out.select = Some(Sel::Item(r));
                }
            }
        }
        _ => {}
    }
}

/// Draw the tree.
pub fn show(ui: &mut egui::Ui, p: &Project, cur: &Sel) -> ExplorerOut {
    let mut out = ExplorerOut::default();
    egui::ScrollArea::both()
        .id_salt("project_tree")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let title = format!("{}{}", if p.has_changed { "*" } else { "" }, p.file.name);
            let proj = egui::CollapsingHeader::new(egui::RichText::new(title).strong())
                .id_salt("proj_root")
                .default_open(true)
                .show(ui, |ui| {
                    for kind in ProjectFileKind::ALL {
                        if p.entries_of(kind).next().is_none() {
                            continue;
                        }
                        egui::CollapsingHeader::new(kind.folder_name())
                            .id_salt(("folder", kind))
                            .default_open(true)
                            .show(ui, |ui| {
                                for e in p.entries_of(kind) {
                                    let selected = *cur == Sel::File(e.id);
                                    let mut text = egui::RichText::new(e.display_name());
                                    if selected {
                                        text = text.strong();
                                    }
                                    if e.error.is_some() {
                                        text = text.color(egui::Color32::LIGHT_RED);
                                    }
                                    let resp = egui::CollapsingHeader::new(text)
                                        .id_salt(("file", e.id))
                                        .show(ui, |ui| file_children(ui, p, e, cur, &mut out));
                                    let h = &resp.header_response;
                                    if h.clicked() {
                                        out.select = Some(Sel::File(e.id));
                                    }
                                    h.context_menu(|ui| {
                                        if ui.button("Save").clicked() {
                                            out.save_file = Some(e.id);
                                            ui.close();
                                        }
                                        if ui.button("Remove from Project").clicked() {
                                            out.remove_file = Some(e.id);
                                            ui.close();
                                        }
                                    });
                                }
                            });
                    }
                });
            if proj.header_response.clicked() {
                out.select = Some(Sel::Project);
            }
        });
    out
}
