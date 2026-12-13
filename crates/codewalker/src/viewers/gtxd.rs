//! Parent texture dictionary viewer (`gtxd.ymt` / `gtxd.meta`): the child -> parent relations as
//! a searchable table, plus a tree of each root dictionary with its descendants.

use std::collections::{BTreeMap, BTreeSet};

use cw_formats::gtxd::GtxdFile;
use cw_render::egui;
use egui_extras::{Column, TableBuilder};

use super::{ViewCtx, Viewer};
use crate::filetype::LoadedFile;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Table,
    Tree,
}

/// GTXD viewer.
pub struct GtxdViewer {
    name: String,
    gtxd: GtxdFile,
    mode: Mode,
    filter: String,
    /// parent -> children (sorted)
    children: BTreeMap<String, Vec<String>>,
    roots: Vec<String>,
    selected: Option<String>,
}

impl GtxdViewer {
    /// Parse a gtxd file.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let gtxd = GtxdFile::from_bytes(&file.bytes).map_err(|e| format!("{}: {e}", file.name))?;
        let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut kids = BTreeSet::new();
        for (c, p) in &gtxd.txd_relationships {
            children.entry(p.clone()).or_default().push(c.clone());
            kids.insert(c.clone());
        }
        let roots = children
            .keys()
            .filter(|p| !kids.contains(*p))
            .cloned()
            .collect();
        Ok(Self {
            name: file.name.clone(),
            gtxd,
            mode: Mode::Table,
            filter: String::new(),
            children,
            roots,
            selected: None,
        })
    }

    fn tree(&self, ui: &mut egui::Ui, name: &str, depth: usize, q: &str) {
        let kids = self.children.get(name);
        let title = format!(
            "{name}{}",
            kids.map(|k| format!(" ({})", k.len())).unwrap_or_default()
        );
        match kids {
            Some(kids) if depth < 16 => {
                egui::CollapsingHeader::new(title)
                    .id_salt(("gtxd", name, depth))
                    .default_open(!q.is_empty())
                    .show(ui, |ui| {
                        for k in kids {
                            self.tree(ui, k, depth + 1, q);
                        }
                    });
            }
            _ => {
                ui.label(title);
            }
        }
    }
}

impl Viewer for GtxdViewer {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _cx: &mut ViewCtx<'_>) {
        super::toolbar_scroll(ui, "gtxd_toolbar", |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.mode, Mode::Table, "Relations");
                ui.selectable_value(&mut self.mode, Mode::Tree, "Hierarchy");
                ui.separator();
                ui.label(format!(
                    "{} relationships, {} root dictionaries",
                    self.gtxd.txd_relationships.len(),
                    self.roots.len()
                ));
                ui.separator();
                ui.label("Filter");
                ui.text_edit_singleline(&mut self.filter);
            })
        });
        ui.separator();
        let q = self.filter.to_lowercase();
        match self.mode {
            Mode::Table => {
                let rows: Vec<(&String, &String)> = self
                    .gtxd
                    .txd_relationships
                    .iter()
                    .filter(|(c, p)| {
                        q.is_empty()
                            || c.to_lowercase().contains(&q)
                            || p.to_lowercase().contains(&q)
                    })
                    .collect();
                ui.horizontal(|ui| {
                    if let Some(s) = &self.selected {
                        let chain = self.gtxd.parent_chain(s);
                        ui.label(format!(
                            "{s}: parents {}",
                            if chain.is_empty() {
                                "(none)".into()
                            } else {
                                chain.join(" > ")
                            }
                        ));
                        let kids = self.gtxd.children_of(s);
                        if !kids.is_empty() {
                            ui.label(format!("{} direct children", kids.len()));
                        }
                    } else {
                        ui.weak("Click a row to see its parent chain");
                    }
                });
                let mut clicked = None;
                TableBuilder::new(ui)
                    .id_salt("gtxd_table")
                    .striped(true)
                    .sense(egui::Sense::click())
                    .column(Column::auto().at_least(220.0))
                    .column(Column::remainder())
                    .header(20.0, |mut h| {
                        h.col(|ui| {
                            ui.strong("Child");
                        });
                        h.col(|ui| {
                            ui.strong("Parent");
                        });
                    })
                    .body(|body| {
                        body.rows(18.0, rows.len(), |mut row| {
                            let (c, p) = rows[row.index()];
                            row.set_selected(self.selected.as_deref() == Some(c.as_str()));
                            row.col(|ui| {
                                ui.label(c);
                            });
                            row.col(|ui| {
                                ui.label(p);
                            });
                            if row.response().clicked() {
                                clicked = Some(c.clone());
                            }
                        });
                    });
                if clicked.is_some() {
                    self.selected = clicked;
                }
            }
            Mode::Tree => {
                egui::ScrollArea::both()
                    .id_salt("gtxd_scroll_1")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        for r in &self.roots {
                            if q.is_empty()
                                || r.to_lowercase().contains(&q)
                                || self.subtree_matches(r, &q, 0)
                            {
                                self.tree(ui, r, 0, &q);
                            }
                        }
                    });
            }
        }
    }
}

impl GtxdViewer {
    fn subtree_matches(&self, name: &str, q: &str, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        self.children.get(name).is_some_and(|kids| {
            kids.iter()
                .any(|k| k.to_lowercase().contains(q) || self.subtree_matches(k, q, depth + 1))
        })
    }
}
