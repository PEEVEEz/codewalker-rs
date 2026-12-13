//! Markers (port of `WorldForm`'s "Markers" tab and map markers): current camera position,
//! the locator ("Locate: X, Y, Z", "Show marker", "Go to"), multi-find markers ("Multi-find:
//! X, Y, Z, Name", "Add markers", "Clear markers", "Default markers", "Add current pos",
//! "Add selection"), markers drawn over the 3D view with hover / click selection, and saved
//! camera views (save / restore the camera position).

use cw_render::egui::{self, Color32, Pos2, Stroke};
use cw_render::{Camera, Viewport3d, ViewportOutput};
use glam::{Vec2, Vec3};

use super::keybindings::SavedView;

/// CodeWalker's `AddDefaultMarkers` list.
pub const DEFAULT_MARKERS: &str = "\
-2052, 3237, 1449.036, Zancudo UFO
2490, 3777, 2400, Hippy UFO
2577.396, 3301.573, 52.52076, Sand glyph
-804.8452, 176.4936, 75.40561, bh1_48_michaels
-5.757423, 529.674, 171.1747, ch2_05c_b1
1971.208, 3818.237, 33.46632, cs4_10_trailer003b
760.4618, 7392.803, -126.0774, cs1_09_sea_ufo
501.4398, 5603.96, 795.9738, cs1_10_redeye
51.3909, 5957.7568, 209.614, cs1_10_clue_moon02
400.7087, 5714.5645, 605.0978, cs1_10_clue_rain01
703.442, 6329.8936, 76.4973, cs1_10_clue_rain02
228.7844, 5370.585, 577.2613, cs1_10_clue_moon01
366.4871, 5518.0742, 704.3185, cs1_10_clue_mountain01
41.64376, -779.9391, 832.4024, hw1_22_shipint
-1255.392, 6795.764, -181.9927, cs1_08_sea_base
4285.036, 2967.639, -184.1908, cs5_1_sea_hatch
3041.498, 5584.321, 196.4748, cs2_08_generic02
3406.483, 5498.655, 23.50577, cs2_08_generic01a
1507.081, 6565.075, 8.681923, cs1_09_props_elec_spider1
455.7852, 5586.104, 779.4382, cs1_10_elec_spider_spline052b
3861.661, -4959.252, 91.49448, plg_01_nico_new
-1689.308, 2174.457, 107.2592, ch1_09b_vinesleaf_28
440.8488, 5810.079, 563.4703, Cock face
-3955.667, -4675.212, -1274.563, Interesting...
4512.627, 2623.241, 2500, Interesting...
228.6058, -992.0537, -100, v_garagel
";

/// A map marker (CodeWalker `MapMarker`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marker {
    /// World position.
    pub pos: Vec3,
    /// Name (4th field).
    pub name: String,
    /// Extra fields after the name.
    pub properties: Vec<String>,
}

impl Marker {
    /// Parse "X, Y, Z, Name, props..." like `MapMarker.Parse` (bad numbers become 0).
    pub fn parse(s: &str) -> Marker {
        let ss: Vec<&str> = s.split(',').collect();
        let f = |i: usize| -> f32 { ss.get(i).and_then(|v| v.trim().parse().ok()).unwrap_or(0.0) };
        let mut p = Vec3::ZERO;
        if ss.len() > 1 {
            p.x = f(0);
            p.y = f(1);
        }
        if ss.len() > 2 {
            p.z = f(2);
        }
        Marker {
            pos: p,
            name: ss.get(3).map(|n| n.trim().to_string()).unwrap_or_default(),
            properties: ss.iter().skip(4).map(|v| v.trim().to_string()).collect(),
        }
    }

    /// "X, Y, Z" (`Get3DWorldPosString`).
    pub fn pos_string(&self) -> String {
        format!("{}, {}, {}", self.pos.x, self.pos.y, self.pos.z)
    }
}

impl std::fmt::Display for Marker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.pos_string())?;
        if !self.name.is_empty() {
            write!(f, ", {}", self.name)?;
            for p in &self.properties {
                write!(f, ", {p}")?;
            }
        }
        Ok(())
    }
}

/// Which marker is selected / hovered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerRef {
    /// The locator marker.
    Locator,
    /// Index into [`Markers::markers`].
    Index(usize),
}

/// Pin size in points (CodeWalker's 32×32 glokon icon, anchor at (11, 32)).
const PIN_HALF_W: f32 = 11.0;
const PIN_H: f32 = 32.0;

/// Markers state and UI.
pub struct Markers {
    /// The markers.
    pub markers: Vec<Marker>,
    /// "Multi-find: X, Y, Z, Name" text.
    pub multi_find: String,
    /// "Locate: X, Y, Z" text.
    pub locate: String,
    /// "Show marker" (locator visible).
    pub show_locator: bool,
    /// Selected marker (shows the info popup).
    pub selected: Option<MarkerRef>,
    hovered: Option<MarkerRef>,
    /// "Marker style" (index into [`super::marker_icons::ICONS`]).
    pub marker_style: usize,
    /// "Locator style" (index into [`super::marker_icons::ICONS`]).
    pub locator_style: usize,
    icons: super::marker_icons::MarkerIcons,
}

impl Default for Markers {
    fn default() -> Self {
        Self {
            markers: Vec::new(),
            multi_find: String::new(),
            locate: "0, 0, 0".into(),
            show_locator: false,
            selected: None,
            hovered: None,
            marker_style: 1,
            locator_style: 2,
            icons: Default::default(),
        }
    }
}

impl Markers {
    /// The locator marker parsed from the "Locate" text.
    pub fn locator(&self) -> Marker {
        Marker::parse(&self.locate)
    }

    /// Add a marker (CodeWalker `AddMarker(pos, name, addtotxtbox)`).
    pub fn add(&mut self, pos: Vec3, name: &str, add_to_text: bool) -> usize {
        let mut str = format!("{}, {}, {}", pos.x, pos.y, pos.z);
        if !name.is_empty() {
            str.push_str(", ");
            str.push_str(name);
        }
        if add_to_text {
            if !self.multi_find.is_empty() && !self.multi_find.ends_with('\n') {
                self.multi_find.push('\n');
            }
            self.multi_find.push_str(&str);
            self.multi_find.push('\n');
        }
        self.markers.push(Marker::parse(str.trim()));
        self.markers.len() - 1
    }

    /// "Add markers": one marker per line of the multi-find text.
    pub fn add_from_text(&mut self) {
        let lines: Vec<String> = self.multi_find.split('\n').map(str::to_string).collect();
        for l in lines {
            self.markers.push(Marker::parse(l.trim()));
        }
    }

    /// "Default markers".
    pub fn reset_defaults(&mut self) {
        self.markers.clear();
        self.multi_find = DEFAULT_MARKERS.to_string();
        for l in DEFAULT_MARKERS.lines().filter(|l| !l.trim().is_empty()) {
            self.markers.push(Marker::parse(l.trim()));
        }
        self.selected = None;
    }

    /// "Clear markers".
    pub fn clear(&mut self) {
        self.multi_find.clear();
        self.markers.clear();
        self.selected = None;
    }

    fn get(&self, r: MarkerRef) -> Option<Marker> {
        match r {
            MarkerRef::Locator => Some(self.locator()),
            MarkerRef::Index(i) => self.markers.get(i).cloned(),
        }
    }

    /// Draw the markers over the viewport, handle hover and left-press selection, and show
    /// the selected marker popup (CodeWalker `SelectedMarkerPanel`).
    pub fn overlay(&mut self, ui: &mut egui::Ui, vp: &mut Viewport3d, out: &ViewportOutput) {
        let rect = out.rect;
        let size = Vec2::new(rect.width().max(1.0), rect.height().max(1.0));
        let cam = &vp.camera;
        let eye = cam.eye();
        let to_screen = |p: Vec3| {
            cam.world_to_screen(p, size)
                .map(|s| Pos2::new(rect.min.x + s.x, rect.min.y + s.y))
        };
        // sort back to front (CodeWalker SortedMarkers)
        let mut items: Vec<(f32, MarkerRef, Pos2)> = Vec::new();
        for (i, m) in self.markers.iter().enumerate() {
            if let Some(s) = to_screen(m.pos) {
                items.push((m.pos.distance(eye), MarkerRef::Index(i), s));
            }
        }
        items.sort_by(|a, b| b.0.total_cmp(&a.0));
        let locator = self.locator();
        let loc_screen = if self.show_locator {
            to_screen(locator.pos)
        } else {
            None
        };

        // hover: locator first, then front to back
        let (mstyle, lstyle) = (self.marker_style, self.locator_style);
        let under = |s: Pos2, p: Pos2, style: usize| {
            let (o, sz) = super::marker_icons::ICONS[style.min(2)].rect_offset();
            egui::Rect::from_min_size(s + o, sz).contains(p)
        };
        self.hovered = None;
        if let Some(hp) = out.response.hover_pos() {
            if let Some(ls) = loc_screen
                && under(ls, hp, lstyle)
            {
                self.hovered = Some(MarkerRef::Locator);
            } else {
                self.hovered = items
                    .iter()
                    .rev()
                    .find(|(_, _, s)| under(*s, hp, mstyle))
                    .map(|(_, r, _)| *r);
            }
        }
        if out.primary_pressed_ray.is_some() {
            // CodeWalker: left press on a marker selects it; elsewhere a click deselects
            if let Some(h) = self.hovered {
                self.selected = Some(h);
            }
        }
        if out.clicked_ray.is_some() && self.hovered.is_none() {
            self.selected = None;
        }
        if self.hovered.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let painter = ui.painter_at(rect);
        let font = egui::FontId::proportional(12.0);
        for (_, r, s) in &items {
            let hl = self.hovered == Some(*r) || self.selected == Some(*r);
            draw_icon(
                &painter,
                ui.ctx(),
                &mut self.icons,
                mstyle,
                *s,
                Color32::from_rgb(230, 60, 40),
                hl,
            );
            if hl
                && let MarkerRef::Index(i) = r
                && let Some(m) = self.markers.get(*i)
                && !m.name.is_empty()
            {
                let (o, sz) = super::marker_icons::ICONS[mstyle.min(2)].rect_offset();
                painter.text(
                    *s + egui::vec2(o.x + sz.x + 2.0, o.y),
                    egui::Align2::LEFT_TOP,
                    &m.name,
                    font.clone(),
                    Color32::WHITE,
                );
            }
        }
        if let Some(ls) = loc_screen {
            let hl = matches!(self.hovered, Some(MarkerRef::Locator));
            draw_icon(
                &painter,
                ui.ctx(),
                &mut self.icons,
                lstyle,
                ls,
                Color32::from_rgb(60, 140, 240),
                hl,
            );
        }

        // selected marker popup
        if let Some(sel) = self.selected
            && let Some(m) = self.get(sel)
        {
            let Some(s) = to_screen(m.pos) else { return };
            let mut go = false;
            egui::Area::new(egui::Id::unique("cw_selected_marker"))
                .fixed_pos(s + egui::vec2(-90.0, -PIN_H - 70.0))
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(200.0);
                        let mut name = m.name.clone();
                        let mut pos = m.pos_string();
                        ui.add(egui::TextEdit::singleline(&mut name).desired_width(180.0));
                        ui.add(egui::TextEdit::singleline(&mut pos).desired_width(180.0));
                        ui.horizontal(|ui| {
                            if ui.small_button("Go to").clicked() {
                                go = true;
                            }
                            if ui.small_button("Copy").clicked() {
                                ui.ctx().copy_text(m.to_string());
                            }
                        });
                    });
                });
            if go {
                vp.camera.go_to(m.pos);
            }
        }
    }
}

/// Draw the icon of a marker style with its anchor at `tip` (falls back to a painted pin when the
/// PNG cannot be decoded).
fn draw_icon(
    p: &egui::Painter,
    ctx: &egui::Context,
    icons: &mut super::marker_icons::MarkerIcons,
    style: usize,
    tip: Pos2,
    col: Color32,
    highlight: bool,
) {
    let style = style.min(2);
    let (o, sz) = super::marker_icons::ICONS[style].rect_offset();
    match icons.texture(ctx, style) {
        Some(tex) => {
            let r = egui::Rect::from_min_size(tip + o, sz);
            p.image(
                tex.id(),
                r,
                egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            if highlight {
                p.rect_stroke(
                    r,
                    0.0,
                    Stroke::new(1.0, Color32::YELLOW),
                    egui::StrokeKind::Inside,
                );
            }
        }
        None => draw_pin(p, tip, col, highlight),
    }
}

fn draw_pin(p: &egui::Painter, tip: Pos2, col: Color32, highlight: bool) {
    let r = PIN_HALF_W - 1.0;
    let c = tip + egui::vec2(0.0, -PIN_H + r + 1.0);
    let outline = Stroke::new(
        if highlight { 2.0 } else { 1.0 },
        if highlight {
            Color32::YELLOW
        } else {
            Color32::BLACK
        },
    );
    let pts = vec![
        tip,
        c + egui::vec2(-r * 0.75, r * 0.65),
        c + egui::vec2(r * 0.75, r * 0.65),
    ];
    p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
    p.circle(c, r, col, outline);
    p.line_segment([tip, c + egui::vec2(-r * 0.72, r * 0.68)], outline);
    p.line_segment([tip, c + egui::vec2(r * 0.72, r * 0.68)], outline);
    p.circle_filled(c, r * 0.4, Color32::WHITE);
}

/// Capture the camera as a saved view.
pub fn save_view(cam: &Camera, name: String) -> SavedView {
    SavedView {
        name,
        pivot: cam.target.to_array(),
        yaw: cam.target_yaw,
        pitch: cam.target_pitch,
        distance: cam.target_distance,
    }
}

/// Restore a saved view (immediately, no animation).
pub fn restore_view(cam: &mut Camera, v: &SavedView) {
    cam.go_to(Vec3::from_array(v.pivot));
    cam.target_yaw = v.yaw;
    cam.target_pitch = v.pitch;
    cam.target_distance = v.distance;
    cam.snap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_like_mapmarker() {
        let m = Marker::parse("1.5, -2, 3, Name here, a, b");
        assert_eq!(m.pos, Vec3::new(1.5, -2.0, 3.0));
        assert_eq!(m.name, "Name here");
        assert_eq!(m.properties, vec!["a", "b"]);
        assert_eq!(m.to_string(), "1.5, -2, 3, Name here, a, b");
        let m = Marker::parse("10, 20");
        assert_eq!(m.pos, Vec3::new(10.0, 20.0, 0.0));
        assert!(m.name.is_empty());
        assert_eq!(Marker::parse("garbage").pos, Vec3::ZERO);
    }

    #[test]
    fn default_markers_and_text() {
        let mut mk = Markers::default();
        mk.reset_defaults();
        assert_eq!(mk.markers.len(), 26);
        assert_eq!(mk.markers[0].name, "Zancudo UFO");
        mk.clear();
        assert!(mk.markers.is_empty() && mk.multi_find.is_empty());
        mk.add(Vec3::new(1.0, 2.0, 3.0), "Marker", true);
        mk.add(Vec3::new(4.0, 5.0, 6.0), "", true);
        assert_eq!(mk.multi_find, "1, 2, 3, Marker\n4, 5, 6\n");
        assert_eq!(mk.locator().pos, Vec3::ZERO);
    }

    #[test]
    fn saved_view_roundtrip() {
        let mut cam = Camera::world(Vec3::new(1.0, 2.0, 3.0));
        cam.mouse_rotate(50.0, 20.0);
        cam.zoom_steps(-3.0);
        let v = save_view(&cam, "a".into());
        let mut other = Camera::world(Vec3::ZERO);
        restore_view(&mut other, &v);
        assert_eq!(other.target, cam.target);
        assert!((other.yaw - cam.target_yaw).abs() < 1e-6);
        assert!((other.distance - cam.target_distance).abs() < 1e-6);
    }
}
