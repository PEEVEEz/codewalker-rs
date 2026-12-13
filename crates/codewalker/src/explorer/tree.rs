//! Explorer folder tree: game folder → disk folders → archives → directories → nested
//! archives. Children are computed lazily (only for expanded nodes) and cached.

use std::collections::HashMap;
use std::sync::Arc;

use cw_render::egui;
use cw_rpf::{EntryRef, RpfFile};

use super::{DiskTree, Location};

/// A child node in the tree: a directory or the root of a nested archive.
#[derive(Clone)]
pub struct TreeChild {
    label: String,
    entry: EntryRef,
}

/// Cached children per (archive, directory index).
pub type TreeCache = HashMap<(usize, u32), Arc<Vec<TreeChild>>>;

fn key(e: &EntryRef) -> (usize, u32) {
    (Arc::as_ptr(&e.file) as usize, e.index)
}

fn children(e: &EntryRef, cache: &mut TreeCache) -> Arc<Vec<TreeChild>> {
    cache
        .entry(key(e))
        .or_insert_with(|| {
            let mut v = Vec::new();
            for c in e.children() {
                if c.entry().is_directory() {
                    v.push(TreeChild {
                        label: format!("📁 {}", c.name()),
                        entry: c,
                    });
                } else if let Some(n) = c.nested_rpf() {
                    v.push(TreeChild {
                        label: format!("📦 {}", n.name),
                        entry: EntryRef::root(&n),
                    });
                }
            }
            Arc::new(v)
        })
        .clone()
}

fn is_current(loc: &Location, e: &EntryRef) -> bool {
    matches!(loc, Location::Dir(c) if Arc::ptr_eq(&c.file, &e.file) && c.index == e.index)
}

fn entry_node(
    ui: &mut egui::Ui,
    label: &str,
    e: &EntryRef,
    loc: &Location,
    cache: &mut TreeCache,
    nav: &mut Option<Location>,
) {
    let id = ui.make_persistent_id(("tree", key(e)));
    let kids = cache.get(&key(e)).cloned();
    let leaf = kids.as_ref().is_some_and(|k| k.is_empty());
    if leaf {
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            if ui.selectable_label(is_current(loc, e), label).clicked() {
                *nav = Some(Location::Dir(e.clone()));
            }
        });
        return;
    }
    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
        .show_header(ui, |ui| {
            if ui.selectable_label(is_current(loc, e), label).clicked() {
                *nav = Some(Location::Dir(e.clone()));
            }
        })
        .body(|ui| {
            let kids = children(e, cache);
            for c in kids.iter() {
                entry_node(ui, &c.label, &c.entry, loc, cache, nav);
            }
        });
}

fn rpf_node(
    ui: &mut egui::Ui,
    rf: &Arc<RpfFile>,
    loc: &Location,
    cache: &mut TreeCache,
    nav: &mut Option<Location>,
) {
    let e = EntryRef::root(rf);
    entry_node(ui, &format!("📦 {}", rf.name), &e, loc, cache, nav);
}

fn disk_node(
    ui: &mut egui::Ui,
    disk: &DiskTree,
    folder: &str,
    loc: &Location,
    cache: &mut TreeCache,
    nav: &mut Option<Location>,
) {
    let Some((subs, rpfs)) = disk.folders.get(folder) else {
        return;
    };
    for s in subs {
        let name = s.rsplit('\\').next().unwrap_or(s);
        let id = ui.make_persistent_id(("disk", s));
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
            .show_header(ui, |ui| {
                let cur = matches!(loc, Location::Disk(f) if f == s);
                if ui.selectable_label(cur, format!("📁 {name}")).clicked() {
                    *nav = Some(Location::Disk(s.clone()));
                }
            })
            .body(|ui| disk_node(ui, disk, s, loc, cache, nav));
    }
    for rf in rpfs {
        rpf_node(ui, rf, loc, cache, nav);
    }
}

/// Draw the tree; returns a location to navigate to when a node was clicked.
pub fn tree_ui(
    ui: &mut egui::Ui,
    disk: &DiskTree,
    loc: &Location,
    cache: &mut TreeCache,
) -> Option<Location> {
    let mut nav = None;
    if disk.folders.is_empty() {
        ui.label("(no game loaded)");
        return None;
    }
    let id = ui.make_persistent_id("disk_root");
    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
        .show_header(ui, |ui| {
            let cur = matches!(loc, Location::Disk(f) if f.is_empty());
            if ui.selectable_label(cur, "🖴 GTA V").clicked() {
                nav = Some(Location::Disk(String::new()));
            }
        })
        .body(|ui| disk_node(ui, disk, "", loc, cache, &mut nav));
    nav
}
