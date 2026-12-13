//! FXC shader file viewer (`FxcForm`): shaders, techniques, variables / cbuffers and details.

use std::sync::Arc;

use cw_formats::fxc::{FxcFile, FxcParamValue};
use cw_render::egui;

use super::{Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::filetype::{LoadedFile, format_size};
use crate::viewers::hex::hex_row;

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Shaders,
    Techniques,
    Variables,
    Details,
}

/// FXC viewer.
pub struct FxcViewer {
    name: String,
    fxc: Arc<FxcFile>,
    tab: Tab,
    filter: String,
    /// (group, index in group)
    selected: Option<(usize, usize)>,
    show_hex: bool,
    save: Option<Pending<String>>,
}

impl FxcViewer {
    /// Parse an FXC file.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let fxc = FxcFile::from_bytes(&file.bytes, &file.name)
            .map_err(|e| format!("{}: {e}", file.name))?;
        Ok(Self {
            name: file.name.clone(),
            fxc: Arc::new(fxc),
            tab: Tab::Shaders,
            filter: String::new(),
            selected: None,
            show_hex: false,
            save: None,
        })
    }
}

impl Viewer for FxcViewer {
    fn title(&self) -> String {
        format!("{} [fxc]", self.name)
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        super::toolbar_scroll(ui, "fxc_toolbar", |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Shaders, "Shaders");
                ui.selectable_value(&mut self.tab, Tab::Techniques, "Techniques");
                ui.selectable_value(&mut self.tab, Tab::Variables, "Variables");
                ui.selectable_value(&mut self.tab, Tab::Details, "Details");
                ui.separator();
                ui.label("Filter:");
                ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(160.0));
            })
        });
        ui.separator();
        let f = self.fxc.clone();
        let q = self.filter.to_lowercase();
        match self.tab {
            Tab::Shaders => {
                egui::Panel::left("fxc_shader_list")
                    .resizable(true)
                    .default_size(320.0)
                    .show(ui, |ui| {
                        egui::ScrollArea::both()
                            .id_salt("fxc_scroll_1")
                            .show(ui, |ui| {
                                for (gi, g) in f.shader_groups.iter().enumerate() {
                                    egui::CollapsingHeader::new(format!(
                                        "{}s ({})",
                                        g.ty.name(),
                                        g.shaders.len()
                                    ))
                                    .default_open(gi < 2)
                                    .show(ui, |ui| {
                                        for (si, s) in g.shaders.iter().enumerate() {
                                            if !q.is_empty() && !s.name.to_lowercase().contains(&q)
                                            {
                                                continue;
                                            }
                                            if ui
                                                .selectable_label(
                                                    self.selected == Some((gi, si)),
                                                    &s.name,
                                                )
                                                .clicked()
                                            {
                                                self.selected = Some((gi, si));
                                            }
                                        }
                                    });
                                }
                            });
                    });
                let sel = self
                    .selected
                    .and_then(|(g, s)| f.shader_groups.get(g)?.shaders.get(s));
                egui::ScrollArea::both()
                    .id_salt("fxc_scroll_2")
                    .show(ui, |ui| match sel {
                        None => {
                            ui.label("Select a shader");
                        }
                        Some(s) => {
                            ui.heading(&s.name);
                            egui::Grid::new("fxc_sh").num_columns(2).show(ui, |ui| {
                                ui.label("Type");
                                ui.label(s.ty.name());
                                ui.end_row();
                                ui.label("Version");
                                ui.label(format!("{}.{}", s.version_major, s.version_minor));
                                ui.end_row();
                                ui.label("Byte code");
                                ui.label(format_size(s.byte_code.len() as u64));
                                ui.end_row();
                                ui.label("File offset");
                                ui.label(s.offset.to_string());
                                ui.end_row();
                            });
                            if ui.button("Export DXBC (.cso)...").clicked() && self.save.is_none() {
                                let data = s.byte_code.clone();
                                self.save = Some(save_as_job(
                                    ui.ctx(),
                                    format!("{}.cso", s.name),
                                    ("Compiled shader", &["cso"]),
                                    move || Ok(data),
                                ));
                            }
                            ui.separator();
                            ui.strong(format!("Variables ({})", s.variables.len()));
                            for v in &s.variables {
                                ui.monospace(v);
                            }
                            ui.separator();
                            ui.strong(format!("Constant buffers ({})", s.buffers.len()));
                            for b in &s.buffers {
                                ui.monospace(format!("{}  slot {}", b.name, b.slot));
                            }
                            ui.separator();
                            ui.checkbox(&mut self.show_hex, "Show byte code");
                            if self.show_hex {
                                for (i, c) in s.byte_code.chunks(16).take(2048).enumerate() {
                                    ui.monospace(hex_row(i * 16, c));
                                }
                            }
                        }
                    });
            }
            Tab::Techniques => {
                egui::ScrollArea::both()
                    .id_salt("fxc_scroll_3")
                    .show(ui, |ui| {
                        for t in &f.techniques {
                            if !q.is_empty() && !t.name.to_lowercase().contains(&q) {
                                continue;
                            }
                            egui::CollapsingHeader::new(format!(
                                "{} ({} pass{})",
                                t.name,
                                t.passes.len(),
                                if t.passes.len() == 1 { "" } else { "es" }
                            ))
                            .id_salt(("tech", &t.name))
                            .show(ui, |ui| {
                                for (pi, p) in t.passes.iter().enumerate() {
                                    egui::CollapsingHeader::new(format!("Pass {pi}"))
                                        .id_salt(("pass", &t.name, pi))
                                        .default_open(true)
                                        .show(ui, |ui| {
                                            for (gi, n) in p.names.iter().enumerate() {
                                                if let Some(n) = n {
                                                    ui.monospace(format!(
                                                        "{}: {n}",
                                                        cw_formats::fxc::FxcShaderType::from_index(
                                                            gi
                                                        )
                                                        .short()
                                                    ));
                                                }
                                            }
                                            for pp in &p.params {
                                                ui.monospace(format!(
                                                    "param {} = {}",
                                                    pp.ty, pp.value
                                                ));
                                            }
                                        });
                                }
                            });
                        }
                    });
            }
            Tab::Variables => {
                egui::ScrollArea::both()
                    .id_salt("fxc_scroll_4")
                    .show(ui, |ui| {
                        for (ci, c) in f.cbuffers.iter().enumerate() {
                            egui::CollapsingHeader::new(format!(
                                "{} (size {}, {} variables)",
                                c.name,
                                c.size,
                                c.variables.len()
                            ))
                            .id_salt(("cb", ci))
                            .show(ui, |ui| {
                                ui.monospace(format!(
                                    "slots VS {} PS {} CS {} DS {} GS {} HS {}",
                                    c.slots[0],
                                    c.slots[1],
                                    c.slots[2],
                                    c.slots[3],
                                    c.slots[4],
                                    c.slots[5]
                                ));
                                for &vi in &c.variables {
                                    let v = &f.all_variables[vi];
                                    if !q.is_empty() && !v.name1.to_lowercase().contains(&q) {
                                        continue;
                                    }
                                    ui.monospace(var_line(v));
                                }
                            });
                        }
                        egui::CollapsingHeader::new(format!(
                            "Global variables ({})",
                            f.global_variables.len()
                        ))
                        .default_open(true)
                        .show(ui, |ui| {
                            for &vi in &f.global_variables {
                                let v = &f.all_variables[vi];
                                if !q.is_empty() && !v.name1.to_lowercase().contains(&q) {
                                    continue;
                                }
                                ui.monospace(var_line(v));
                            }
                        });
                    });
            }
            Tab::Details => {
                egui::ScrollArea::both()
                    .id_salt("fxc_scroll_5")
                    .show(ui, |ui| {
                        egui::Grid::new("fxc_d").num_columns(2).show(ui, |ui| {
                            ui.label("Vertex type");
                            ui.label(f.vertex_type.to_string());
                            ui.end_row();
                            for g in &f.shader_groups {
                                ui.label(format!("{}s", g.ty.name()));
                                ui.label(format!(
                                    "{}{}",
                                    g.shaders.len(),
                                    if g.offset_by1 { " (offset by 1)" } else { "" }
                                ));
                                ui.end_row();
                            }
                            ui.label("Constant buffers");
                            ui.label(f.cbuffers.len().to_string());
                            ui.end_row();
                            ui.label("Variables");
                            ui.label(f.all_variables.len().to_string());
                            ui.end_row();
                            ui.label("Techniques");
                            ui.label(f.techniques.len().to_string());
                            ui.end_row();
                        });
                        ui.separator();
                        ui.strong("Preset parameters");
                        for p in &f.preset_params {
                            ui.monospace(format!("{} = {}", p.name, p.value));
                        }
                    });
            }
        }
    }
}

fn var_line(v: &cw_formats::fxc::FxcVariable) -> String {
    let mut s = format!(
        "{:<10} {:<28} {:<28} off {:3} slot {:3} count {} grp {} var {}",
        v.type_name(),
        v.name1,
        v.name2,
        v.offset,
        v.slot,
        v.count,
        v.group,
        v.variant
    );
    if !v.values_f.is_empty() {
        s.push_str(&format!("  = {:?}", v.values_f));
    }
    if !v.values_u.is_empty() {
        s.push_str(&format!("  = {:?}", v.values_u));
    }
    for p in &v.params {
        let val = match &p.value {
            FxcParamValue::Int(i) => i.to_string(),
            FxcParamValue::Float(f) => f.to_string(),
            FxcParamValue::String(t) => t.clone(),
            FxcParamValue::None => String::new(),
        };
        s.push_str(&format!("  [{}={}]", p.name, val));
    }
    s
}
