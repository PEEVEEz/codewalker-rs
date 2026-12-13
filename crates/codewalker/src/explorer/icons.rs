//! Large icons / small icons / list view modes of the explorer file list.

use std::collections::BTreeSet;

use cw_render::egui;

use super::ListItem;
use super::actions::MenuAction;
use super::config::ViewKind;
use super::editui::Cmd;

/// Result of drawing the icon views.
#[derive(Default)]
pub struct IconEvents {
    /// Clicked item with modifiers.
    pub clicked: Option<(usize, egui::Modifiers)>,
    /// Double clicked item.
    pub activated: Option<usize>,
    /// Context menu choices.
    #[allow(clippy::type_complexity)] // context menu choices
    pub menu: (Option<(MenuAction, Vec<usize>)>, Option<(Cmd, Vec<usize>)>),
    /// An item is being dragged out of the window: start the OS drag of the selection.
    pub drag_out: bool,
}

/// Cell size, icon size and whether the label goes below the icon.
fn metrics(view: ViewKind) -> (egui::Vec2, f32, bool) {
    match view {
        ViewKind::LargeIcons => (egui::vec2(104.0, 92.0), 36.0, true),
        ViewKind::SmallIcons => (egui::vec2(190.0, 22.0), 14.0, false),
        _ => (egui::vec2(230.0, 22.0), 14.0, false),
    }
}

/// Draw the items as a wrapped grid of cells. `menu` draws the context menu for a cell.
pub fn icons_ui(
    ui: &mut egui::Ui,
    view: ViewKind,
    items: &[ListItem],
    selected: &BTreeSet<usize>,
    ev: &mut IconEvents,
    mut menu: impl FnMut(
        &mut egui::Ui,
        usize,
    ) -> (Option<(MenuAction, Vec<usize>)>, Option<(Cmd, Vec<usize>)>),
) {
    let (cell, icon_size, vertical) = metrics(view);
    let cols = ((ui.available_width() / cell.x).floor() as usize).max(1);
    let rows = items.len().div_ceil(cols);
    egui::ScrollArea::vertical()
        .id_salt("icons_scroll_1")
        .auto_shrink([false, false])
        .show_rows(ui, cell.y, rows, |ui, range| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            for r in range {
                ui.horizontal(|ui| {
                    #[allow(clippy::needless_range_loop)] // index also drives the cell id
                    for i in r * cols..((r + 1) * cols).min(items.len()) {
                        let it = &items[i];
                        let (rect, resp) =
                            ui.allocate_exact_size(cell, egui::Sense::click_and_drag());
                        let painter = ui.painter_at(rect);
                        if selected.contains(&i) {
                            painter.rect_filled(
                                rect.shrink(1.0),
                                3.0,
                                ui.visuals().selection.bg_fill,
                            );
                        } else if resp.hovered() {
                            painter.rect_filled(
                                rect.shrink(1.0),
                                3.0,
                                ui.visuals().widgets.hovered.weak_bg_fill,
                            );
                        }
                        let colour = ui.visuals().text_color();
                        if vertical {
                            painter.text(
                                egui::pos2(rect.center().x, rect.top() + 6.0 + icon_size * 0.5),
                                egui::Align2::CENTER_CENTER,
                                it.icon,
                                egui::FontId::proportional(icon_size),
                                colour,
                            );
                            let galley = painter.layout(
                                it.name.clone(),
                                egui::FontId::proportional(12.0),
                                colour,
                                cell.x - 6.0,
                            );
                            let pos = egui::pos2(
                                rect.center().x - galley.size().x * 0.5,
                                rect.top() + icon_size + 12.0,
                            );
                            painter.galley(pos, galley, colour);
                        } else {
                            painter.text(
                                egui::pos2(rect.left() + 4.0, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                it.icon,
                                egui::FontId::proportional(icon_size),
                                colour,
                            );
                            let label = painter.layout_no_wrap(
                                it.name.clone(),
                                egui::FontId::proportional(13.0),
                                colour,
                            );
                            let clip = egui::Rect::from_min_max(
                                egui::pos2(rect.left() + icon_size + 10.0, rect.top()),
                                rect.right_bottom(),
                            );
                            ui.painter_at(clip).galley(
                                egui::pos2(clip.left(), rect.center().y - label.size().y * 0.5),
                                label,
                                colour,
                            );
                        }
                        let resp = resp.on_hover_text(&it.path);
                        if resp.double_clicked() {
                            ev.activated = Some(i);
                        } else if resp.clicked() {
                            let m = resp.ctx.input(|inp| inp.modifiers);
                            ev.clicked = Some((i, m));
                        } else if resp.secondary_clicked() && !selected.contains(&i) {
                            ev.clicked = Some((i, egui::Modifiers::NONE));
                        }
                        if super::dragout::poll(&resp.ctx, &resp) {
                            ev.drag_out = true;
                        }
                        resp.context_menu(|ui| {
                            let (a, b) = menu(ui, i);
                            if a.is_some() {
                                ev.menu.0 = a;
                            }
                            if b.is_some() {
                                ev.menu.1 = b;
                            }
                        });
                    }
                });
            }
        });
}
