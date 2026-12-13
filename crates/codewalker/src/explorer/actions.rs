//! Explorer context menu and its actions (view, extract, export, copy). File work runs in
//! background jobs; native dialogs are opened on the job thread.

use std::path::{Path, PathBuf};

use cw_core::joaat_lower;
use cw_render::egui;
use cw_rpf::EntryRef;

use super::{ListItem, Target};
use crate::export::{collect_textures, export_obj, export_textures, to_xml};
use crate::filetype::{FileSource, ViewMode, extension, file_type, stem};
use crate::game::Pending;
use crate::toasts::Toasts;
use crate::viewers::AppAction;

/// A context menu choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    /// Navigate into / open.
    Open,
    /// Open in the default viewer.
    View,
    /// Open as hex.
    ViewHex,
    /// Open as text.
    ViewText,
    /// Open as XML.
    ViewXml,
    /// Extract stored data (compressed RSC7 for resources).
    ExtractRaw,
    /// Extract decompressed data.
    ExtractUncompressed,
    /// Export Meta / PSO / RBF as XML.
    ExportXml,
    /// Export textures as DDS.
    ExportDds,
    /// Export textures as PNG.
    ExportPng,
    /// Export model as OBJ.
    ExportObj,
    /// Convert legacy resources to the Gen9 (Enhanced) formats (`Gen9Converter`), saving the
    /// converted copies outside the archives.
    ConvertGen9,
    /// Copy the full path.
    CopyPath,
    /// Copy the name hashes.
    CopyHash,
    /// Show the folder of a search result.
    GoToFolder,
}

fn textures_ext(ext: &str) -> bool {
    matches!(ext, "ytd" | "ydr" | "ydd" | "yft" | "dds")
}

fn model_ext(ext: &str) -> bool {
    matches!(ext, "ydr" | "ydd" | "yft")
}

/// Draw the context menu for the selected rows; returns the chosen action.
pub fn context_menu(ui: &mut egui::Ui, items: &[ListItem], sel: &[usize]) -> Option<MenuAction> {
    let mut out = None;
    let first = sel.first().and_then(|&i| items.get(i))?;
    let single = sel.len() == 1;
    let is_file = matches!(first.target, Target::File(_));
    let ext = extension(&first.name);
    let ft = file_type(&first.name);
    let mut b = |ui: &mut egui::Ui, enabled: bool, label: &str, a: MenuAction| {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            out = Some(a);
        }
    };
    if !is_file {
        b(ui, single, "Open", MenuAction::Open);
    } else {
        b(ui, single, "View", MenuAction::View);
        b(ui, single, "View hex", MenuAction::ViewHex);
        b(ui, single, "View as text", MenuAction::ViewText);
        if ft.xml {
            b(ui, single, "View XML", MenuAction::ViewXml);
        }
    }
    ui.separator();
    let any_files = sel.iter().any(|&i| {
        items
            .get(i)
            .is_some_and(|it| matches!(it.target, Target::File(_) | Target::Dir(_)))
    });
    b(ui, any_files, "Extract...", MenuAction::ExtractRaw);
    b(
        ui,
        any_files,
        "Extract uncompressed...",
        MenuAction::ExtractUncompressed,
    );
    if is_file && ft.xml {
        b(ui, single, "Export XML...", MenuAction::ExportXml);
    }
    if is_file && textures_ext(&ext) {
        b(
            ui,
            single,
            "Export textures as DDS...",
            MenuAction::ExportDds,
        );
        b(
            ui,
            single,
            "Export textures as PNG...",
            MenuAction::ExportPng,
        );
    }
    if is_file && model_ext(&ext) {
        b(ui, single, "Export model (OBJ)...", MenuAction::ExportObj);
    }
    if is_file && matches!(ext.as_str(), "ytd" | "ydr" | "ydd" | "yft") {
        b(ui, true, "Convert to Gen9...", MenuAction::ConvertGen9);
    }
    ui.separator();
    b(ui, true, "Copy path", MenuAction::CopyPath);
    b(ui, true, "Copy name hash", MenuAction::CopyHash);
    if single && matches!(first.target, Target::File(_) | Target::Dir(_)) {
        b(ui, true, "Go to folder", MenuAction::GoToFolder);
    }
    out
}

/// Files below a directory with their relative paths.
fn collect_files(e: &EntryRef, rel: &Path, out: &mut Vec<(EntryRef, PathBuf)>) {
    for c in e.children() {
        let p = rel.join(c.name());
        if c.entry().is_directory() {
            collect_files(&c, &p, out);
        } else {
            out.push((c, p));
        }
    }
}

fn extract_one(e: &EntryRef, raw: bool) -> Result<Vec<u8>, String> {
    let r = if raw {
        e.extract_raw()
    } else {
        e.extract_file()
    };
    r.map_err(|x| format!("{}: {x}", e.path()))
}

/// Run an action; returns a background job when one was started.
pub fn run(
    a: MenuAction,
    items: &[ListItem],
    ctx: &egui::Context,
    actions: &mut Vec<AppAction>,
    toasts: &mut Toasts,
) -> Option<Pending<String>> {
    let first = items.first()?.clone();
    let source = first.source();
    let open = |actions: &mut Vec<AppAction>, m: ViewMode| {
        if let Some(s) = first.source() {
            actions.push(AppAction::Open(s, m));
        }
        None
    };
    match a {
        MenuAction::Open | MenuAction::GoToFolder => None,
        MenuAction::View => open(actions, ViewMode::Auto),
        MenuAction::ViewHex => open(actions, ViewMode::Hex),
        MenuAction::ViewText => open(actions, ViewMode::Text),
        MenuAction::ViewXml => open(actions, ViewMode::Xml),
        MenuAction::CopyPath => {
            let text = items
                .iter()
                .map(|i| i.path.clone())
                .collect::<Vec<_>>()
                .join("\n");
            ctx.copy_text(text);
            toasts.info("path copied");
            None
        }
        MenuAction::CopyHash => {
            let text = items
                .iter()
                .map(|i| {
                    let n = i.name.to_lowercase();
                    format!(
                        "{}: 0x{:08X} (name without extension: 0x{:08X} = {})",
                        i.name,
                        joaat_lower(&n),
                        joaat_lower(stem(&n)),
                        joaat_lower(stem(&n))
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            ctx.copy_text(text);
            toasts.info("hash copied");
            None
        }
        MenuAction::ExtractRaw | MenuAction::ExtractUncompressed => {
            let raw = a == MenuAction::ExtractRaw;
            let items = items.to_vec();
            if items.len() == 1
                && let Target::File(e) = &first.target
            {
                let e = e.clone();
                let name = first.name.clone();
                return Some(Pending::spawn_thread(ctx, "extracting", move || {
                    let Some(path) = rfd::FileDialog::new().set_file_name(&name).save_file() else {
                        return Ok(String::new());
                    };
                    let data = extract_one(&e, raw)?;
                    std::fs::write(&path, data).map_err(|x| format!("{}: {x}", path.display()))?;
                    Ok(format!("extracted {}", path.display()))
                }));
            }
            Some(Pending::spawn_thread(ctx, "extracting", move || {
                let Some(dir) = rfd::FileDialog::new().pick_folder() else {
                    return Ok(String::new());
                };
                let mut files = Vec::new();
                for it in &items {
                    match &it.target {
                        Target::File(e) => files.push((e.clone(), PathBuf::from(&it.name))),
                        Target::Dir(e) => collect_files(e, Path::new(&it.name), &mut files),
                        _ => log::warn!("skipping {} (archives are not extracted)", it.name),
                    }
                }
                let mut errors = Vec::new();
                let mut ok = 0;
                for (e, rel) in &files {
                    let out = dir.join(rel);
                    if let Some(p) = out.parent()
                        && let Err(x) = std::fs::create_dir_all(p)
                    {
                        errors.push(format!("{}: {x}", p.display()));
                        continue;
                    }
                    match extract_one(e, raw).and_then(|d| {
                        std::fs::write(&out, d).map_err(|x| format!("{}: {x}", out.display()))
                    }) {
                        Ok(()) => ok += 1,
                        Err(x) => errors.push(x),
                    }
                }
                let mut msg = format!("extracted {ok}/{} files to {}", files.len(), dir.display());
                if !errors.is_empty() {
                    msg.push_str(&format!("; {} failed (first: {})", errors.len(), errors[0]));
                    if ok == 0 {
                        return Err(msg);
                    }
                }
                Ok(msg)
            }))
        }
        MenuAction::ConvertGen9 => {
            let files: Vec<(EntryRef, String)> = items
                .iter()
                .filter_map(|i| match &i.target {
                    Target::File(e)
                        if matches!(extension(&i.name).as_str(), "ytd" | "ydr" | "ydd" | "yft") =>
                    {
                        Some((e.clone(), i.name.clone()))
                    }
                    _ => None,
                })
                .collect();
            Some(Pending::spawn_thread(
                ctx,
                "converting to Gen9",
                move || {
                    let convert = |e: &EntryRef, name: &str| -> Result<Option<Vec<u8>>, String> {
                        let data = e.extract_raw().map_err(|x| format!("{name}: {x}"))?;
                        cw_resource::gen9_convert::try_convert(&data, name)
                            .map_err(|x| format!("{name}: {x}"))
                    };
                    if files.len() == 1 {
                        let (e, name) = &files[0];
                        let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file()
                        else {
                            return Ok(String::new());
                        };
                        let Some(out) = convert(e, name)? else {
                            return Err(format!("{name} is already in the Gen9 format"));
                        };
                        std::fs::write(&path, out)
                            .map_err(|x| format!("{}: {x}", path.display()))?;
                        return Ok(format!("converted {}", path.display()));
                    }
                    let Some(dir) = rfd::FileDialog::new().pick_folder() else {
                        return Ok(String::new());
                    };
                    let (mut ok, mut skipped, mut errors) = (0, 0, Vec::new());
                    for (e, name) in &files {
                        match convert(e, name) {
                            Ok(Some(out)) => match std::fs::write(dir.join(name), out) {
                                Ok(()) => ok += 1,
                                Err(x) => errors.push(format!("{name}: {x}")),
                            },
                            Ok(None) => skipped += 1,
                            Err(x) => errors.push(x),
                        }
                    }
                    let mut msg = format!(
                        "converted {ok}/{} files to {} ({skipped} already Gen9)",
                        files.len(),
                        dir.display()
                    );
                    if !errors.is_empty() {
                        msg.push_str(&format!("; {} failed (first: {})", errors.len(), errors[0]));
                        if ok == 0 {
                            return Err(msg);
                        }
                    }
                    Ok(msg)
                },
            ))
        }
        MenuAction::ExportXml => {
            let src = source?;
            let name = format!("{}.xml", first.name);
            Some(Pending::spawn_thread(ctx, "exporting XML", move || {
                let f = src.load()?;
                let xml = to_xml(&f)?;
                let Some(path) = rfd::FileDialog::new()
                    .set_file_name(&name)
                    .add_filter("XML", &["xml"])
                    .save_file()
                else {
                    return Ok(String::new());
                };
                std::fs::write(&path, xml).map_err(|x| format!("{}: {x}", path.display()))?;
                Ok(format!("exported {}", path.display()))
            }))
        }
        MenuAction::ExportDds | MenuAction::ExportPng => {
            let src = source?;
            let png = a == MenuAction::ExportPng;
            Some(Pending::spawn_thread(
                ctx,
                "exporting textures",
                move || {
                    let f = src.load()?;
                    let tex = collect_textures(&f)?;
                    if tex.is_empty() {
                        return Err(format!("{} contains no textures", f.name));
                    }
                    let Some(dir) = rfd::FileDialog::new().pick_folder() else {
                        return Ok(String::new());
                    };
                    export_textures(&tex, &dir, png)
                },
            ))
        }
        MenuAction::ExportObj => {
            let src: FileSource = source?;
            let name = format!("{}.obj", stem(&first.name));
            Some(Pending::spawn_thread(ctx, "exporting model", move || {
                let Some(path) = rfd::FileDialog::new()
                    .set_file_name(&name)
                    .add_filter("Wavefront OBJ", &["obj"])
                    .save_file()
                else {
                    return Ok(String::new());
                };
                let f = src.load()?;
                export_obj(&f, &path, None)
            }))
        }
    }
}
