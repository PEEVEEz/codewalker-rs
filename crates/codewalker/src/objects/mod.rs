//! The object browser tab: every archetype, vehicle and ped of the game as a grid of picture
//! cards (laid out like the Plebmasters lists), filtered by name or hash, category, size
//! (objects), DLC pack (with the update's name and month) and favourites, with a live 3D
//! preview of the selected one. Pictures are made while scrolling (see [`thumbs`]).

pub(crate) mod catalog;
pub(crate) mod headless;
mod thumbs;

use std::collections::HashSet;
use std::sync::Arc;

use cw_render::{Renderer, ViewOptions, Viewport3d, egui};
use cw_rpf::RpfManager;
use cw_world::GameFileCache;
use cw_world::catalog::dlc;

use crate::filetype::{FileSource, ViewMode};
use crate::game::Pending;
use crate::settings::Settings;
use crate::toasts::Toasts;
use crate::ui_icons::{icon, ph};
use crate::viewers::viewenv::ViewEnv;
use crate::viewers::{AppAction, OpenCtx};
use catalog::{Catalog, Entry, Filter, Kind, SIZES};
use thumbs::{Loader, THUMB_BG, THUMB_H, THUMB_W, Thumb, Thumbs};

/// Narrowest card in points; the columns stretch to fill the width.
const MIN_CARD_W: f32 = 250.0;
/// Card footer (category chip and buttons) height.
const FOOTER_H: f32 = 34.0;
/// Space between cards.
const GAP: f32 = 10.0;
/// Rows queued beyond the visible ones (so scrolling on finds them ready).
const PREFETCH_ROWS: usize = 1;
/// Mouse wheel speed in the grid, times egui's default (one notch moves about a third of a
/// card row instead of 40 points).
const SCROLL_SPEED: f32 = 2.5;
/// Badge colour of the DLC pack.
const BADGE: egui::Color32 = egui::Color32::from_rgb(33, 136, 230);
/// Font family of the icons (see [`crate::ui_icons`]).
const ICONS: &str = "phosphor";

/// Quick search words under the search box.
fn tags(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Objects => &[
            "table", "chair", "sofa", "desk", "bench", "light", "lamp", "door", "wall", "fence",
            "barrier", "sign", "box", "crate", "bin", "plant", "tree", "flower", "weed", "fire",
            "xmas", "snow",
        ],
        Kind::Vehicles => &[
            "police",
            "sheriff",
            "ambulance",
            "fire",
            "taxi",
            "bus",
            "truck",
            "trailer",
            "boat",
            "heli",
            "jet",
            "bike",
            "tow",
            "army",
            "lowrider",
            "custom",
            "classic",
        ],
        Kind::Peds => &[
            "a_m_", "a_f_", "s_m_", "s_f_", "g_m_", "g_f_", "u_m_", "u_f_", "cs_", "ig_", "a_c_",
            "cop", "swat", "army", "doctor", "fireman", "freemode",
        ],
    }
}

/// What a click on a card asked for.
enum CardAction {
    Select,
    Favorite,
    CopyName,
    CopyHash,
    Open,
}

/// The browser state of one kind.
struct KindState {
    kind: Kind,
    catalog: Option<Arc<Catalog>>,
    building: Option<Pending<(Catalog, Loader)>>,
    loader: Option<Loader>,
    thumbs: Option<Thumbs>,
    filter: Filter,
    /// The filter (and favourite count) the grid was built for.
    shown_for: Option<(Filter, usize)>,
    shown: Vec<usize>,
    selected: Option<u32>,
}

impl KindState {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            catalog: None,
            building: None,
            loader: None,
            thumbs: None,
            filter: Filter::default(),
            shown_for: None,
            shown: Vec::new(),
            selected: None,
        }
    }

    /// Stop the picture workers and free the preview model.
    fn close(&mut self, renderer: Option<&mut Renderer>) {
        if let (Some(t), Some(r)) = (&mut self.thumbs, renderer) {
            t.shutdown(r);
        }
        self.thumbs = None;
    }
}

/// The object browser tab.
pub struct ObjectBrowser {
    cache: Option<Arc<GameFileCache>>,
    kinds: Vec<KindState>,
    current: usize,
    category_search: String,
    venv: ViewEnv,
    /// The timecycle could not be loaded: pictures use the default lighting.
    env_failed: bool,
    viewport: Viewport3d,
    /// The pictures of the first versions (before the kinds) were deleted.
    legacy_cleaned: bool,
}

impl Default for ObjectBrowser {
    fn default() -> Self {
        let mut venv = ViewEnv::default();
        venv.opts.grid = false;
        Self {
            cache: None,
            kinds: Kind::ALL.iter().map(|k| KindState::new(*k)).collect(),
            current: 0,
            category_search: String::new(),
            venv,
            env_failed: false,
            viewport: Viewport3d::orbit(),
            legacy_cleaned: false,
        }
    }
}

/// The favourites list of a kind.
fn favorites_of(settings: &mut Settings, kind: Kind) -> &mut Vec<u32> {
    match kind {
        Kind::Objects => &mut settings.favorite_objects,
        Kind::Vehicles => &mut settings.favorite_vehicles,
        Kind::Peds => &mut settings.favorite_peds,
    }
}

impl ObjectBrowser {
    /// Free the preview models and stop the picture workers (tab closed).
    pub fn close(&mut self, mut renderer: Option<&mut Renderer>) {
        for k in &mut self.kinds {
            k.close(renderer.as_deref_mut());
        }
    }

    /// Draw the tab. `cache`: the world's game file cache (see
    /// [`crate::world::WorldView::shared_cache`]).
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        renderer: Option<&mut Renderer>,
        cache: Result<Option<Arc<GameFileCache>>, String>,
        load_status: &str,
        manager: Option<Arc<RpfManager>>,
        settings: &mut Settings,
        actions: &mut Vec<AppAction>,
        toasts: &mut Toasts,
    ) {
        let Some(renderer) = renderer else {
            ui.label("3D rendering is not available (no wgpu device).");
            return;
        };
        let cache = match cache {
            Ok(Some(c)) => c,
            Ok(None) => {
                crate::viewers::spinner(ui, &format!("Loading the game index: {load_status}"));
                return;
            }
            Err(e) => {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.colored_label(egui::Color32::LIGHT_RED, e);
                });
                return;
            }
        };
        let ctx = ui.ctx().clone();
        let bc = renderer.supports_bc();
        // a new cache (game or DLC level changed): start over
        if !self.cache.as_ref().is_some_and(|c| Arc::ptr_eq(c, &cache)) {
            self.close(Some(&mut *renderer));
            self.kinds = Kind::ALL.iter().map(|k| KindState::new(*k)).collect();
            self.cache = Some(cache.clone());
        }
        if !self.legacy_cleaned {
            self.legacy_cleaned = true;
            remove_legacy_pictures();
        }
        let ocx = OpenCtx {
            manager,
            supports_bc: bc,
        };
        if let Some(e) = self.venv.poll(&ctx, &ocx, Some(&mut *renderer)) {
            toasts.error(format!("lighting: {e}"));
            self.env_failed = true;
        }

        // the current kind: index it on first use, start its picture workers
        let k = &mut self.kinds[self.current];
        if k.catalog.is_none() && k.building.is_none() {
            let (kind, c) = (k.kind, cache.clone());
            k.building = Some(Pending::spawn(
                &ctx,
                format!("indexing {}", kind.title().to_lowercase()),
                move || Ok(Catalog::build(kind, &c, bc)),
            ));
        }
        if let Some(j) = &mut k.building
            && let Some(r) = j.poll()
        {
            k.building = None;
            match r {
                Ok((c, l)) => {
                    k.catalog = Some(Arc::new(c));
                    k.loader = Some(l);
                }
                Err(e) => toasts.error(format!("{}: {e}", k.kind.title())),
            }
        }
        if k.thumbs.is_none()
            && let Some(l) = &k.loader
        {
            let disk = settings.object_pictures_on_disk.then(|| {
                crate::settings::config_dir()
                    .join("thumbs")
                    .join(k.kind.folder())
            });
            k.thumbs = Some(Thumbs::new(l.clone(), disk, k.kind.view(), &ctx));
        }
        let kind = k.kind;
        let favorites: HashSet<u32> = favorites_of(settings, kind).iter().copied().collect();
        if let Some(cat) = &k.catalog {
            let key = (k.filter.clone(), favorites.len());
            if k.shown_for.as_ref() != Some(&key) {
                k.shown = cat.filter(&k.filter, &favorites);
                k.shown_for = Some(key);
            }
        }

        let mut restart_thumbs = false;
        egui::Panel::top("objects_top")
            .frame(
                egui::Frame::side_top_panel(ui.style())
                    .inner_margin(egui::Margin::symmetric(10, 8)),
            )
            .show(ui, |ui| {
                restart_thumbs = self.top_bar_ui(ui, settings, favorites.len());
            });
        if restart_thumbs {
            for k in &mut self.kinds {
                k.close(Some(&mut *renderer));
            }
        }
        let k = &mut self.kinds[self.current];
        let Some(catalog) = k.catalog.clone() else {
            crate::viewers::spinner(
                ui,
                &format!("Indexing {}...", k.kind.title().to_lowercase()),
            );
            return;
        };

        // ---- details of the selected item
        let selected = k
            .selected
            .and_then(|h| catalog.entries.iter().find(|e| e.hash == h));
        if let Some(e) = selected {
            egui::Panel::right("objects_details")
                .resizable(true)
                .default_size(320.0)
                .min_size(240.0)
                .show(ui, |ui| {
                    self.details_ui(ui, renderer, &catalog, e, &cache, actions, settings)
                });
        }

        // ---- grid
        let mut want: Vec<u32> = Vec::new();
        let mut clicks: Vec<(u32, CardAction)> = Vec::new();
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.grid_ui(ui, &catalog, &favorites, &mut want, &mut clicks);
        });
        let k = &mut self.kinds[self.current];
        for (h, a) in clicks {
            let name = catalog
                .entries
                .iter()
                .find(|e| e.hash == h)
                .map(|e| e.name.clone())
                .unwrap_or_default();
            match a {
                CardAction::Select => k.selected = Some(h),
                CardAction::Favorite => toggle(favorites_of(settings, kind), h),
                CardAction::CopyName => {
                    ctx.copy_text(name);
                    toasts.info("name copied");
                }
                CardAction::CopyHash => {
                    ctx.copy_text((h as i32).to_string());
                    toasts.info("hash copied");
                }
                CardAction::Open => open_model(&cache, kind, h, &name, actions),
            }
        }

        // ---- pictures and the preview model
        // pictures: fixed exposure (HDR adapts to the background) and no sky; the live preview
        // keeps the model viewer's look
        let (hdr, sky) = (self.venv.opts.hdr, self.venv.opts.skydome);
        self.venv.opts.hdr = false;
        self.venv.opts.skydome = false;
        let mut opts = ViewOptions::default();
        self.venv.apply(&mut opts);
        opts.show_grid = false;
        opts.clear_color = THUMB_BG;
        let env = self.venv.environment(0.0);
        self.venv.opts.hdr = hdr;
        self.venv.opts.skydome = sky;
        // pictures wait for the lighting (they are kept on disk with it)
        if self.venv.env.is_none() && !self.env_failed {
            want.clear();
        }
        let k = &mut self.kinds[self.current];
        if let Some(t) = &mut k.thumbs
            && t.update(&ctx, renderer, env, &opts, &want, k.selected)
            && let Some(p) = t.preview()
        {
            self.viewport.camera = t.camera_for(&p.bounds);
        }
    }

    /// Kind tabs, title, search, the dropdown filters and the quick search words. True when
    /// the pictures should restart (disk cache switched).
    fn top_bar_ui(&mut self, ui: &mut egui::Ui, settings: &mut Settings, fav_count: usize) -> bool {
        let mut restart = false;
        let current = self.current;
        ui.horizontal(|ui| {
            // Objects | Vehicles | Peds
            for (i, k) in self.kinds.iter().enumerate() {
                let text = egui::RichText::new(k.kind.title()).size(18.0);
                let text = if i == current { text.strong() } else { text };
                if ui
                    .add(egui::Button::new(text).selected(i == current).frame(i == current))
                    .clicked()
                {
                    self.current = i;
                    self.category_search.clear();
                }
            }
            let k = &mut self.kinds[self.current];
            if let Some(cat) = &k.catalog {
                count_badge(ui, k.shown.len(), cat.entries.len());
            }
            ui.add_space(8.0);
            let active = k.filter != Filter::default();
            if ui
                .add_enabled(
                    active,
                    egui::Button::new(icon(ph::FUNNEL_X, 18.0)).frame(false),
                )
                .on_hover_text("Clear all filters")
                .clicked()
            {
                k.filter = Filter::default();
            }
            ui.label(icon(ph::MAGNIFYING_GLASS, 18.0));
            let hint = match k.kind {
                Kind::Objects => "Search by name or hash...",
                Kind::Vehicles => "Search by model or in-game name...",
                Kind::Peds => "Search by ped name...",
            };
            ui.add(
                egui::TextEdit::singleline(&mut k.filter.query)
                    .hint_text(hint)
                    .desired_width((ui.available_width() - 680.0).clamp(160.0, 480.0)),
            );
            if let Some(cat) = k.catalog.clone() {
                category_combo(ui, k, &cat, &mut self.category_search);
                if k.kind == Kind::Objects {
                    let size_text = k
                        .filter
                        .size
                        .and_then(|i| SIZES.get(i))
                        .map_or("Any size", |s| s.0);
                    egui::ComboBox::from_id_salt("objects_size")
                        .selected_text(size_text)
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut k.filter.size, None, "Any size");
                            for (i, s) in SIZES.iter().enumerate() {
                                ui.selectable_value(&mut k.filter.size, Some(i), s.0);
                            }
                        });
                }
                dlc_combo(ui, k, &cat);
            }
            // favourites
            let fav = k.filter.favorites;
            if ui
                .add(
                    egui::Button::new(icon(ph::HEART, 20.0))
                        .selected(fav)
                        .frame(fav),
                )
                .on_hover_text(format!("Favourites only ({fav_count})"))
                .clicked()
            {
                k.filter.favorites = !fav;
            }
            ui.menu_button(icon(ph::GEAR, 18.0), |ui| {
                if ui
                    .checkbox(
                        &mut settings.object_pictures_on_disk,
                        "Keep pictures on disk",
                    )
                    .on_hover_text(
                        "Pictures are saved and reused next time, so scrolling back is instant",
                    )
                    .changed()
                {
                    restart = true;
                }
                if let Some(t) = &k.thumbs {
                    ui.weak(format!("{} pictures waiting", t.pending()));
                    if settings.object_pictures_on_disk {
                        ui.separator();
                        match t.disk_stats() {
                            Some(d) => {
                                ui.label(format!(
                                    "{} saved: {} pictures, {:.0} MB of {} MB",
                                    k.kind.title(),
                                    format_count(d.files),
                                    d.bytes as f64 / (1 << 20) as f64,
                                    thumbs::MAX_DISK_BYTES >> 20
                                ))
                                .on_hover_text(
                                    "When the limit is passed, the oldest pictures are deleted the next time the browser opens",
                                );
                                if ui.button("Delete saved pictures").clicked() {
                                    t.clear_disk();
                                }
                            }
                            None => {
                                ui.weak("Counting saved pictures...");
                            }
                        }
                    }
                }
            });
        });
        // quick search words
        ui.add_space(4.0);
        let k = &mut self.kinds[self.current];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for t in tags(k.kind) {
                let on = k.filter.query.trim().eq_ignore_ascii_case(t);
                let b = egui::Button::new(egui::RichText::new(*t).size(13.0))
                    .corner_radius(12.0)
                    .selected(on);
                if ui.add(b).clicked() {
                    k.filter.query = if on { String::new() } else { (*t).to_string() };
                }
            }
        });
        restart
    }

    fn grid_ui(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        favorites: &HashSet<u32>,
        want: &mut Vec<u32>,
        clicks: &mut Vec<(u32, CardAction)>,
    ) {
        let k = &mut self.kinds[self.current];
        if k.shown.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.weak("Nothing matches these filters.");
            });
            return;
        }
        egui::Frame::new()
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                let avail = ui.available_width() - 12.0;
                let cols = (((avail + GAP) / (MIN_CARD_W + GAP)).floor() as usize).max(1);
                let card_w = ((avail - GAP * (cols - 1) as f32) / cols as f32).floor();
                let img_h = (card_w * THUMB_H as f32 / THUMB_W as f32).floor();
                let card = egui::vec2(card_w, img_h + FOOTER_H);
                let rows = k.shown.len().div_ceil(cols);
                let mut visible = 0..0;
                // faster wheel scrolling over the grid (the delta is read by the scroll area)
                if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
                    ui.ctx()
                        .input_mut(|i| i.smooth_scroll_delta.y *= SCROLL_SPEED);
                }
                egui::ScrollArea::vertical()
                    .id_salt(("objects_grid", k.kind))
                    .auto_shrink([false, false])
                    .show_rows(ui, card.y + GAP, rows, |ui, range| {
                        visible = range.clone();
                        ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
                        for row in range {
                            ui.horizontal(|ui| {
                                for col in 0..cols {
                                    let Some(&i) = k.shown.get(row * cols + col) else {
                                        break;
                                    };
                                    let e = &catalog.entries[i];
                                    want.push(e.hash);
                                    let fav = favorites.contains(&e.hash);
                                    if let Some(a) = card_ui(ui, k, catalog, e, card, img_h, fav) {
                                        clicks.push((e.hash, a));
                                    }
                                }
                            });
                        }
                    });
                // a little ahead of the scroll position
                for row in visible.end..(visible.end + PREFETCH_ROWS).min(rows) {
                    for col in 0..cols {
                        if let Some(&i) = k.shown.get(row * cols + col) {
                            want.push(catalog.entries[i].hash);
                        }
                    }
                }
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn details_ui(
        &mut self,
        ui: &mut egui::Ui,
        renderer: &mut Renderer,
        catalog: &Catalog,
        e: &Entry,
        cache: &Arc<GameFileCache>,
        actions: &mut Vec<AppAction>,
        settings: &mut Settings,
    ) {
        let k = &mut self.kinds[self.current];
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui
                .add(egui::Button::new(icon(ph::X, 16.0)).frame(false))
                .on_hover_text("Close")
                .clicked()
            {
                k.selected = None;
            }
            ui.add(
                egui::Label::new(egui::RichText::new(&e.name).strong().size(16.0))
                    .selectable(true)
                    .truncate(),
            );
        });
        if let Some(l) = &e.label {
            ui.label(egui::RichText::new(l).size(14.0));
        }
        ui.add_space(4.0);
        // live preview (orbit with the mouse)
        let w = ui.available_width().max(64.0);
        let size = egui::vec2(w, w * 0.8);
        match k.thumbs.as_ref().and_then(|t| t.preview()) {
            Some(p) => {
                self.venv.apply(&mut self.viewport.options);
                let dt = ui.input(|i| i.stable_dt).min(0.1);
                let env = self.venv.environment(dt);
                let prev = renderer.environment().cloned();
                renderer.set_environment(env);
                self.viewport.show_sized(ui, size, renderer, &p.scene);
                renderer.set_environment(prev);
            }
            None => {
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                ui.painter()
                    .rect_filled(rect, 6.0, ui.visuals().extreme_bg_color);
                match k.thumbs.as_ref().and_then(|t| t.preview_error()) {
                    Some(err) => {
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            err,
                            egui::FontId::proportional(12.0),
                            ui.visuals().weak_text_color(),
                        );
                    }
                    None => egui::Spinner::new().paint_at(
                        ui,
                        egui::Rect::from_center_size(rect.center(), egui::vec2(20.0, 20.0)),
                    ),
                }
            }
        }
        ui.add_space(8.0);
        egui::Grid::new("objects_info")
            .num_columns(2)
            .spacing([10.0, 5.0])
            .show(ui, |ui| {
                let row = |ui: &mut egui::Ui, k: &str, v: String| {
                    ui.weak(k);
                    ui.add(egui::Label::new(v).selectable(true));
                    ui.end_row();
                };
                row(ui, "Hash", format!("{} / 0x{:08X}", e.hash as i32, e.hash));
                if let Some(s) = e.size {
                    row(
                        ui,
                        "Size",
                        format!("{:.2} × {:.2} × {:.2} m", s.x, s.y, s.z),
                    );
                }
                if k.kind == Kind::Objects {
                    row(ui, "Category", catalog.categories[e.category].clone());
                }
                for (key, v) in &e.info {
                    row(ui, key, v.clone());
                }
                ui.weak("DLC");
                ui.vertical(|ui| {
                    pack_badge(ui, &e.dlc);
                    if let Some((date, title)) = dlc::info(&e.dlc) {
                        ui.label(format!("{title} ({date})"));
                    }
                });
                ui.end_row();
            });
        ui.add_space(8.0);
        let kind = k.kind;
        ui.horizontal_wrapped(|ui| {
            if ui.button("Copy name").clicked() {
                ui.ctx().copy_text(e.name.clone());
            }
            if ui
                .button("Copy hash")
                .on_hover_text("Signed decimal, as FiveM natives return it")
                .clicked()
            {
                ui.ctx().copy_text((e.hash as i32).to_string());
            }
            let open = match kind {
                Kind::Objects => "Open model",
                Kind::Vehicles => "Open in Vehicles",
                Kind::Peds => "Open in Peds",
            };
            if ui.button(open).clicked() {
                open_model(cache, kind, e.hash, &e.name, actions);
            }
            let favs = favorites_of(settings, kind);
            let fav = favs.contains(&e.hash);
            if ui
                .button(if fav {
                    "Remove favourite"
                } else {
                    "Add to favourites"
                })
                .clicked()
            {
                toggle(favs, e.hash);
            }
        });
    }
}

/// The category dropdown: the folder tree (objects) or the classes / types, with a filter box.
fn category_combo(ui: &mut egui::Ui, k: &mut KindState, catalog: &Catalog, search: &mut String) {
    let cat_text = k
        .filter
        .category
        .clone()
        .unwrap_or_else(|| "All categories".into());
    egui::ComboBox::from_id_salt(("objects_category", k.kind))
        .selected_text(cat_text)
        .width(200.0)
        .height(440.0)
        .truncate()
        .show_ui(ui, |ui| {
            if catalog.category_rows.len() > 20 {
                ui.add(egui::TextEdit::singleline(search).hint_text("Filter categories"));
            }
            if ui
                .selectable_label(k.filter.category.is_none(), "All categories")
                .clicked()
            {
                k.filter.category = None;
            }
            let q = search.to_lowercase();
            for (depth, name, path, count) in &catalog.category_rows {
                if !q.is_empty() && !path.to_lowercase().contains(&q) {
                    continue;
                }
                let (indent, label) = if q.is_empty() {
                    (*depth, name)
                } else {
                    (0, path)
                };
                ui.horizontal(|ui| {
                    ui.add_space(indent as f32 * 14.0);
                    let sel = k.filter.category.as_deref() == Some(path.as_str());
                    if ui
                        .selectable_label(sel, format!("{label}  ({count})"))
                        .clicked()
                    {
                        k.filter.category = Some(path.clone());
                    }
                });
            }
        });
}

/// The DLC dropdown: `(2024/12) Agents of Sabotage  mp2024_02  400`, newest first.
fn dlc_combo(ui: &mut egui::Ui, k: &mut KindState, catalog: &Catalog) {
    let dlc_text = k
        .filter
        .dlc
        .as_deref()
        .map_or_else(|| "Any DLC".to_string(), dlc::label);
    egui::ComboBox::from_id_salt(("objects_dlc", k.kind))
        .selected_text(dlc_text)
        .width(230.0)
        .height(480.0)
        .truncate()
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut k.filter.dlc, None, "Any DLC");
            for (pack, count) in &catalog.dlcs {
                let sel = k.filter.dlc.as_deref() == Some(pack.as_str());
                let clicked = ui
                    .horizontal(|ui| {
                        let r = ui.selectable_label(sel, dlc::label(pack));
                        pack_badge(ui, pack);
                        ui.weak(format_count(*count));
                        r.clicked()
                    })
                    .inner;
                if clicked {
                    k.filter.dlc = Some(pack.clone());
                    ui.close();
                }
            }
        });
}

/// One card: the picture with the name, DLC badge and favourite heart on it, and a footer with
/// the category and the copy / open buttons.
fn card_ui(
    ui: &mut egui::Ui,
    k: &mut KindState,
    catalog: &Catalog,
    e: &Entry,
    size: egui::Vec2,
    img_h: f32,
    favorite: bool,
) -> Option<CardAction> {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let mut action = None;
    let selected = k.selected == Some(e.hash);
    let v = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    let radius = 6u8;
    let img = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), img_h));
    let footer = egui::Rect::from_min_max(egui::pos2(rect.min.x, img.max.y), rect.max);
    painter.rect_filled(rect, radius, v.faint_bg_color);
    // picture (the background colour while it is made)
    let bg = egui::Color32::from_rgb(
        (THUMB_BG[0] * 255.0) as u8,
        (THUMB_BG[1] * 255.0) as u8,
        (THUMB_BG[2] * 255.0) as u8,
    );
    let top = egui::CornerRadius {
        nw: radius,
        ne: radius,
        sw: 0,
        se: 0,
    };
    let mut hover = match &e.label {
        Some(l) => format!("{}\n{l}", e.name),
        None => e.name.clone(),
    };
    match k.thumbs.as_mut().map(|t| t.get(e.hash)) {
        Some(Thumb::Ready(t)) => {
            egui::Image::new((t.id(), img.size()))
                .corner_radius(top)
                .paint_at(ui, img);
        }
        Some(Thumb::Failed(why)) => {
            painter.rect_filled(img, top, bg);
            painter.text(
                img.center(),
                egui::Align2::CENTER_CENTER,
                "no model",
                egui::FontId::proportional(13.0),
                egui::Color32::from_white_alpha(170),
            );
            hover = format!("{hover}\n{why}");
        }
        _ => {
            painter.rect_filled(img, top, bg);
            egui::Spinner::new()
                .size(22.0)
                .color(egui::Color32::WHITE)
                .paint_at(
                    ui,
                    egui::Rect::from_center_size(img.center(), egui::vec2(22.0, 22.0)),
                );
        }
    }
    // name on the picture (the in-game name above it), white with a dark shadow
    let shadowed = |painter: &egui::Painter, text: &str, size: f32, bottom: f32| -> f32 {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.to_string(),
            egui::FontId::proportional(size),
            egui::Color32::WHITE,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(img.width() - 24.0);
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let h = galley.size().y;
        let pos = egui::pos2(img.min.x + 12.0, bottom - h);
        painter.galley_with_override_text_color(
            pos + egui::vec2(1.0, 1.5),
            galley.clone(),
            egui::Color32::from_black_alpha(190),
        );
        painter.galley(pos, galley, egui::Color32::WHITE);
        h
    };
    let h = shadowed(&painter, &e.name, 17.0, img.max.y - 10.0);
    if let Some(l) = &e.label {
        shadowed(&painter, l, 13.0, img.max.y - 12.0 - h);
    }
    // DLC badge
    let badge = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            e.dlc.clone(),
            egui::FontId::proportional(12.0),
            egui::Color32::WHITE,
        )
    });
    let b_size = badge.size() + egui::vec2(12.0, 6.0);
    let b_rect = egui::Rect::from_min_size(
        egui::pos2(img.max.x - b_size.x - 10.0, img.min.y + 10.0),
        b_size,
    );
    painter.rect_filled(b_rect, 4, BADGE);
    painter.galley(
        b_rect.min + egui::vec2(6.0, 3.0),
        badge,
        egui::Color32::WHITE,
    );
    // favourite heart (red for a favourite: the regular icon font has no filled one)
    let h_rect = egui::Rect::from_min_size(img.min + egui::vec2(6.0, 6.0), egui::vec2(28.0, 28.0));
    let h_resp = ui.interact(
        h_rect,
        egui::Id::unique(("objects_fav", k.kind, e.hash)),
        egui::Sense::click(),
    );
    let heart_col = if favorite {
        egui::Color32::from_rgb(255, 90, 110)
    } else if h_resp.hovered() {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_white_alpha(210)
    };
    painter.text(
        h_rect.center(),
        egui::Align2::CENTER_CENTER,
        ph::HEART,
        egui::FontId::new(
            if favorite { 22.0 } else { 20.0 },
            egui::FontFamily::Name(ICONS.into()),
        ),
        heart_col,
    );
    if h_resp
        .on_hover_text(if favorite {
            "Remove from favourites"
        } else {
            "Add to favourites"
        })
        .clicked()
    {
        action = Some(CardAction::Favorite);
    }
    // footer: category chip and buttons
    let cat = &catalog.categories[e.category];
    let short = cat.rsplit('/').next().unwrap_or(cat);
    let chip = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            short.to_string(),
            egui::FontId::proportional(12.0),
            v.text_color(),
        )
    });
    let chip_w = (chip.size().x + 16.0).min(footer.width() - 110.0).max(20.0);
    let chip_rect = egui::Rect::from_min_size(
        egui::pos2(footer.min.x + 8.0, footer.center().y - 11.0),
        egui::vec2(chip_w, 22.0),
    );
    painter.rect_filled(chip_rect, 11, v.widgets.inactive.bg_fill);
    painter.with_clip_rect(chip_rect.shrink(4.0)).galley(
        egui::pos2(
            chip_rect.min.x + 8.0,
            chip_rect.center().y - chip.size().y / 2.0,
        ),
        chip,
        v.text_color(),
    );
    let open_tip = match k.kind {
        Kind::Objects => "Open in the model viewer",
        Kind::Vehicles => "Open in the Vehicles window",
        Kind::Peds => "Open in the Peds window",
    };
    let buttons = [
        (ph::COPY, "Copy name", CardAction::CopyName),
        (
            ph::HASH,
            "Copy hash (signed, as FiveM natives give it)",
            CardAction::CopyHash,
        ),
        (ph::CUBE, open_tip, CardAction::Open),
    ];
    let n = buttons.len() as f32;
    for (i, (glyph, tip, a)) in buttons.into_iter().enumerate() {
        let c = egui::pos2(
            footer.max.x - 18.0 - (n - 1.0 - i as f32) * 30.0,
            footer.center().y,
        );
        let r = egui::Rect::from_center_size(c, egui::vec2(26.0, 26.0));
        let br = ui.interact(
            r,
            egui::Id::unique(("objects_card_btn", k.kind, e.hash, i)),
            egui::Sense::click(),
        );
        if br.hovered() {
            painter.rect_filled(r, 4, v.widgets.hovered.bg_fill);
        }
        painter.text(
            c,
            egui::Align2::CENTER_CENTER,
            glyph,
            egui::FontId::new(17.0, egui::FontFamily::Name(ICONS.into())),
            v.text_color(),
        );
        if br.on_hover_text(tip).clicked() {
            action = Some(a);
        }
    }
    // outline: selected / hovered
    if selected {
        painter.rect_stroke(
            rect,
            radius,
            egui::Stroke::new(2.0, v.selection.stroke.color),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        painter.rect_stroke(
            rect,
            radius,
            v.widgets.hovered.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    let resp = resp.on_hover_text(hover);
    if action.is_none() {
        if resp.double_clicked() {
            action = Some(CardAction::Open);
        } else if resp.clicked() {
            action = Some(CardAction::Select);
        }
    }
    action
}

/// `shown of total` next to the tabs.
fn count_badge(ui: &mut egui::Ui, shown: usize, total: usize) {
    let text = if shown == total {
        format_count(total)
    } else {
        format!("{} of {}", format_count(shown), format_count(total))
    };
    egui::Frame::new()
        .fill(ui.visuals().widgets.inactive.bg_fill)
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| ui.label(egui::RichText::new(text).size(12.0)));
}

/// A DLC pack name in a blue badge.
fn pack_badge(ui: &mut egui::Ui, pack: &str) {
    egui::Frame::new()
        .fill(BADGE.gamma_multiply(0.25))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(pack)
                    .size(12.0)
                    .color(egui::Color32::from_rgb(120, 180, 255)),
            )
        });
}

/// `83268` as `83,268`.
fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn toggle(list: &mut Vec<u32>, h: u32) {
    if let Some(i) = list.iter().position(|x| *x == h) {
        list.remove(i);
    } else {
        list.push(h);
    }
}

/// The pictures of the first versions lay directly in `thumbs\v1` / `thumbs\v2`; each kind has
/// its own folder now.
fn remove_legacy_pictures() {
    let root = crate::settings::config_dir().join("thumbs");
    rayon::spawn(move || {
        for v in ["v1", "v2"] {
            let _ = std::fs::remove_dir_all(root.join(v));
        }
    });
}

/// Open an item: an archetype's model file in the model viewer, a vehicle in the Vehicles
/// window, a ped in the Peds window.
fn open_model(cache: &GameFileCache, kind: Kind, h: u32, name: &str, actions: &mut Vec<AppAction>) {
    match kind {
        Kind::Objects => {
            let Some(a) = cache.archetype(h) else { return };
            let e = cache
                .ydr_entry(a.asset_hash())
                .or_else(|| cache.yft_entry(a.asset_hash()))
                .or_else(|| {
                    (a.drawable_dict() != 0)
                        .then(|| cache.ydd_entry(a.drawable_dict()))
                        .flatten()
                });
            if let Some(e) = e {
                actions.push(AppAction::Open(FileSource::Entry(e), ViewMode::Model));
            }
        }
        Kind::Vehicles => actions.push(AppAction::ShowVehicle(name.to_string())),
        Kind::Peds => actions.push(AppAction::ShowPed(name.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_get_thousands_separators() {
        assert_eq!(format_count(83268), "83,268");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1000), "1,000");
    }
}
