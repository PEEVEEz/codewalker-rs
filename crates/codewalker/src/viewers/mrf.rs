//! Move network viewer (MRF): the node list, node details with clickable links between nodes,
//! state transitions with their conditions, and the trigger / flag tables.

use cw_core::MetaHash;
use cw_formats::mrf::{MrfFile, MrfNode};
use cw_render::egui;

use super::{ViewCtx, Viewer};
use crate::filetype::LoadedFile;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Nodes,
    Tree,
    Bits,
}

/// Move network viewer.
pub struct MrfViewer {
    name: String,
    mrf: MrfFile,
    page: Page,
    selected: usize,
    filter: String,
    history: Vec<usize>,
}

fn h(v: u32) -> String {
    if v == 0 {
        "0".into()
    } else {
        MetaHash(v).to_string()
    }
}

fn node_label(n: &MrfNode) -> String {
    format!("{} {:?} '{}'", n.file_index, n.node_type, h(n.name))
}

impl MrfViewer {
    /// Parse an MRF file.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let mrf = MrfFile::from_bytes(&file.bytes).map_err(|e| format!("{}: {e}", file.name))?;
        Ok(Self {
            name: file.name.clone(),
            mrf,
            page: Page::Nodes,
            selected: 0,
            filter: String::new(),
            history: Vec::new(),
        })
    }

    fn select_offset(&mut self, off: usize) {
        if let Some(n) = self.mrf.node_at(off) {
            self.history.push(self.selected);
            self.selected = n.file_index;
            self.page = Page::Nodes;
        }
    }

    fn node_detail(&self, ui: &mut egui::Ui, n: &MrfNode, goto: &mut Option<usize>) {
        ui.heading(node_label(n));
        egui::Grid::new("mrf_node")
            .striped(true)
            .num_columns(2)
            .show(ui, |ui| {
                let mut row = |k: &str, v: String| {
                    ui.label(k);
                    ui.label(v);
                    ui.end_row();
                };
                row(
                    "Node type",
                    format!("{:?} ({})", n.node_type, n.node_type as u16),
                );
                row("Node index", n.node_index.to_string());
                row("Name", h(n.name));
                row(
                    "File offset / size",
                    format!("0x{:X} / {}", n.file_offset, n.file_size),
                );
                if let Some(f) = n.flags {
                    row("Flags", format!("0x{f:08X}"));
                }
                for (k, v) in &n.props {
                    row(k, v.clone());
                }
            });
        if !n.links.is_empty() {
            ui.separator();
            ui.strong("Links");
            for (label, off) in &n.links {
                match self.mrf.node_at(*off) {
                    Some(t) => {
                        if ui.link(format!("{label}: {}", node_label(t))).clicked() {
                            *goto = Some(*off);
                        }
                    }
                    None => {
                        ui.label(format!("{label}: (no node at 0x{off:X})"));
                    }
                }
            }
        }
        for (label, lines) in &n.lists {
            ui.separator();
            ui.strong(format!("{label} ({})", lines.len()));
            for l in lines {
                ui.monospace(l);
            }
        }
        if !n.transitions.is_empty() {
            ui.separator();
            ui.strong(format!("Transitions ({})", n.transitions.len()));
            for (i, t) in n.transitions.iter().enumerate() {
                let target = self.mrf.node_at(t.target_offset);
                ui.horizontal(|ui| {
                    ui.label(format!("#{i} ->"));
                    match target {
                        Some(tn) => {
                            if ui.link(node_label(tn)).clicked() {
                                *goto = Some(t.target_offset);
                            }
                        }
                        None => {
                            ui.label(format!("0x{:X}", t.target_offset));
                        }
                    }
                    ui.label(format!("duration {:.3}s", t.duration));
                });
                ui.indent(("cond", i), |ui| {
                    if t.conditions.is_empty() {
                        ui.label("(always)");
                    }
                    for c in &t.conditions {
                        ui.monospace(c);
                    }
                    if let Some((d, f)) = t.frame_filter {
                        ui.label(format!("frame filter {}/{}", h(d), h(f)));
                    }
                });
            }
        }
    }

    fn tree_node(&self, ui: &mut egui::Ui, idx: usize, depth: usize, goto: &mut Option<usize>) {
        let Some(n) = self.mrf.nodes.get(idx) else {
            return;
        };
        let mut children: Vec<(String, usize)> = n
            .links
            .iter()
            .filter_map(|(l, o)| self.mrf.node_at(*o).map(|c| (l.clone(), c.file_index)))
            .collect();
        for t in &n.transitions {
            if let Some(c) = self.mrf.node_at(t.target_offset) {
                children.push(("transition".into(), c.file_index));
            }
        }
        let title = node_label(n);
        if children.is_empty() || depth > 12 {
            if ui.selectable_label(self.selected == idx, title).clicked() {
                *goto = Some(n.file_offset);
            }
            return;
        }
        let r = egui::CollapsingHeader::new(title)
            .id_salt(("mrf_tree", idx, depth))
            .default_open(depth < 2)
            .show(ui, |ui| {
                for (label, c) in children {
                    ui.horizontal(|ui| {
                        ui.weak(label);
                    });
                    self.tree_node(ui, c, depth + 1, goto);
                }
            });
        if r.header_response.clicked() {
            *goto = Some(n.file_offset);
        }
    }
}

impl Viewer for MrfViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _cx: &mut ViewCtx<'_>) {
        super::toolbar_scroll(ui, "mrf_toolbar", |ui| {
            ui.horizontal(|ui| {
                for (p, l) in [
                    (Page::Nodes, format!("Nodes ({})", self.mrf.nodes.len())),
                    (Page::Tree, "Tree from root".to_string()),
                    (
                        Page::Bits,
                        format!(
                            "Triggers / flags ({} / {})",
                            self.mrf.triggers.len(),
                            self.mrf.flags.len()
                        ),
                    ),
                ] {
                    if ui.selectable_label(self.page == p, l).clicked() {
                        self.page = p;
                    }
                }
                if ui
                    .add_enabled(!self.history.is_empty(), egui::Button::new("Back"))
                    .clicked()
                    && let Some(i) = self.history.pop()
                {
                    self.selected = i;
                    self.page = Page::Nodes;
                }
                ui.separator();
                ui.label(format!(
                    "version {}, {} nodes, {} unknown bytes",
                    self.mrf.version,
                    self.mrf.nodes.len(),
                    self.mrf.unk_bytes.len()
                ));
            })
        });
        ui.separator();
        let mut goto = None;
        match self.page {
            Page::Bits => {
                egui::ScrollArea::vertical()
                    .id_salt("mrf_scroll_1")
                    .show(ui, |ui| {
                        for (label, list) in [
                            ("Move network triggers", &self.mrf.triggers),
                            ("Move network flags", &self.mrf.flags),
                        ] {
                            ui.strong(label);
                            egui::Grid::new(label).striped(true).show(ui, |ui| {
                                ui.strong("Bit");
                                ui.strong("Name");
                                ui.end_row();
                                for b in list {
                                    ui.label(b.bit_position.to_string());
                                    ui.label(h(b.name));
                                    ui.end_row();
                                }
                            });
                            ui.separator();
                        }
                    });
            }
            Page::Tree => {
                egui::ScrollArea::both()
                    .id_salt("mrf_scroll_2")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        if self.mrf.nodes.is_empty() {
                            ui.label("No nodes");
                        } else {
                            self.tree_node(ui, 0, 0, &mut goto);
                        }
                    });
            }
            Page::Nodes => {
                let q = self.filter.to_lowercase();
                let items: Vec<usize> = self
                    .mrf
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| q.is_empty() || node_label(n).to_lowercase().contains(&q))
                    .map(|(i, _)| i)
                    .collect();
                egui::Panel::left("mrf_nodes")
                    .resizable(true)
                    .default_size(300.0)
                    .size_range(100.0..=800.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Filter");
                            ui.text_edit_singleline(&mut self.filter);
                        });
                        let rh = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
                        egui::ScrollArea::both()
                            .id_salt("mrf_scroll_3")
                            .auto_shrink([false; 2])
                            .show_rows(ui, rh, items.len(), |ui, range| {
                                for &i in &items[range] {
                                    if ui
                                        .selectable_label(
                                            self.selected == i,
                                            node_label(&self.mrf.nodes[i]),
                                        )
                                        .clicked()
                                    {
                                        self.selected = i;
                                    }
                                }
                            });
                    });
                egui::CentralPanel::default().show(ui, |ui| {
                    egui::ScrollArea::both()
                        .id_salt("mrf_scroll_4")
                        .auto_shrink([false; 2])
                        .show(ui, |ui| match self.mrf.nodes.get(self.selected) {
                            Some(n) => self.node_detail(ui, n, &mut goto),
                            None => {
                                ui.label("No nodes");
                            }
                        });
                });
            }
        }
        if let Some(off) = goto {
            self.select_offset(off);
        }
    }
}
