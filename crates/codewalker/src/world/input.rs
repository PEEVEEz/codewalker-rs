//! World view input glue (port of the input parts of `WorldForm` and `InputManager`):
//! applies the control settings to the viewport, maps key presses to CodeWalker's actions
//! (Toggle Mouse Select, widget modes, Ctrl shortcuts), polls an XInput-style game controller
//! through `gilrs`, and decides when a right click selects ("Mouse select (right click)").
//!
//! Mouse and keyboard camera navigation itself lives in [`cw_render::viewport`].

use cw_render::egui::{self, Key, Modifiers};
use cw_render::{Camera, ProjectionMode, Ray, Viewport3d, ViewportOutput};
use glam::{Vec2, Vec3};

use super::keybindings::{Binding, ControlSettings, ControlsWindow, KeyBindings};
use super::markers::Markers;

/// Actions triggered by keys in the world view (CodeWalker `WorldForm_KeyDown`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldAction {
    /// "Toggle Mouse Select" (C).
    ToggleMouseSelect,
    /// "Toggle Toolbar" (T).
    ToggleToolbar,
    /// "Exit Edit Mode" (Q): widget mode Default (or toggle widget space when already Default).
    ExitEditMode,
    /// "Edit Position" (W in edit mode).
    EditPosition,
    /// "Edit Rotation" (E).
    EditRotation,
    /// "Edit Scale" (R in edit mode).
    EditScale,
    /// "First Person Mode" (P).
    FirstPerson,
    /// Delete the selected item.
    Delete,
    /// J in path selection mode: link nodes.
    CreateNodeLink,
    /// K in path selection mode: node shortcut.
    CreateNodeShortcut,
    /// Ctrl+N.
    New,
    /// Ctrl+O.
    Open,
    /// Ctrl+S.
    Save,
    /// Ctrl+Shift+S.
    SaveAll,
    /// Ctrl+Z.
    Undo,
    /// Ctrl+Y.
    Redo,
    /// Ctrl+C.
    Copy,
    /// Ctrl+V.
    Paste,
    /// Ctrl+U (show/hide the tools panel button).
    ToggleToolsPanel,
    /// Escape (leave first person mode).
    Escape,
}

/// Map this frame's key presses to actions like CodeWalker: the non-Ctrl action keys only
/// fire when the camera is not moving (`!kbmoving`) and no widget is being dragged.
pub fn actions_from_keys(
    presses: &[(Key, Modifiers)],
    kb: &KeyBindings,
    moving: bool,
    widget_dragging: bool,
) -> Vec<WorldAction> {
    let mut out = Vec::new();
    for &(k, m) in presses {
        if !moving && !widget_dragging {
            if !m.ctrl {
                let pairs = [
                    (Binding::ExitEditMode, WorldAction::ExitEditMode),
                    (Binding::EditPosition, WorldAction::EditPosition),
                    (Binding::EditRotation, WorldAction::EditRotation),
                    (Binding::EditScale, WorldAction::EditScale),
                    (Binding::ToggleMouseSelect, WorldAction::ToggleMouseSelect),
                    (Binding::ToggleToolbar, WorldAction::ToggleToolbar),
                    (Binding::FirstPerson, WorldAction::FirstPerson),
                ];
                for (b, a) in pairs {
                    if k == kb.get(b) {
                        out.push(a);
                    }
                }
                match k {
                    Key::Delete => out.push(WorldAction::Delete),
                    Key::J => out.push(WorldAction::CreateNodeLink),
                    Key::K => out.push(WorldAction::CreateNodeShortcut),
                    _ => {}
                }
            } else {
                let a = match k {
                    Key::N => Some(WorldAction::New),
                    Key::O => Some(WorldAction::Open),
                    Key::S if m.shift => Some(WorldAction::SaveAll),
                    Key::S => Some(WorldAction::Save),
                    Key::Z => Some(WorldAction::Undo),
                    Key::Y => Some(WorldAction::Redo),
                    Key::C => Some(WorldAction::Copy),
                    Key::V => Some(WorldAction::Paste),
                    Key::U => Some(WorldAction::ToggleToolsPanel),
                    _ => None,
                };
                out.extend(a);
            }
        }
        if k == Key::Escape {
            out.push(WorldAction::Escape);
        }
    }
    out
}

/// One controller sample, normalised like CodeWalker's `InputManager.Update` (dead zones
/// applied, sticks -1..1 with +Y up, triggers 0..1).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PadState {
    /// Left stick.
    pub left: Vec2,
    /// Right stick.
    pub right: Vec2,
    /// Left trigger.
    pub lt: f32,
    /// Right trigger.
    pub rt: f32,
    /// A, LB or RB held (×5 speed).
    pub boost_button: bool,
    /// D-pad up held.
    pub dpad_up: bool,
    /// D-pad down held.
    pub dpad_down: bool,
}

impl PadState {
    /// Anything non-neutral.
    pub fn active(&self) -> bool {
        self.left != Vec2::ZERO
            || self.right != Vec2::ZERO
            || self.lt > 0.0
            || self.dpad_up
            || self.dpad_down
    }
}

/// CodeWalker's controller handling in `UpdateControlInputs` (free camera mode).
pub fn apply_pad(
    camera: &mut Camera,
    pad: &PadState,
    s: &ControlSettings,
    shift: bool,
    ctrl: bool,
    dt: f32,
) {
    let dt = dt.clamp(0.0, 0.1);
    let lamt = s.xinput_lthumb_sensitivity;
    let ramt = s.xinput_rthumb_sensitivity;
    let lx = pad.left.x * lamt;
    let ly = if s.xinput_lthumb_invert {
        pad.left.y
    } else {
        -pad.left.y
    } * lamt;
    let rx = pad.right.x * ramt;
    let ry = if s.xinput_rthumb_invert {
        pad.right.y
    } else {
        -pad.right.y
    } * ramt;
    let map = camera.projection == ProjectionMode::MapView;

    let mut movevec = Vec3::new(lx, 0.0, 0.0);
    if map {
        movevec.y += ly;
    } else {
        movevec.z -= ly;
    }
    let mut speed = camera.speed(shift, ctrl);
    speed *= 1.0 + pad.lt.clamp(0.0, 1.0) * 15.0;
    if pad.boost_button {
        speed *= 5.0;
    }
    camera.control_move(movevec, speed, dt);

    camera.controller_rotate(rx, ry, dt);
    let zoomamt = s.xinput_zoom_speed * dt;
    let mut zoom = 0.0;
    if pad.dpad_up {
        zoom += zoomamt;
    }
    if pad.dpad_down {
        zoom -= zoomamt;
    }
    if map {
        zoom -= zoomamt * ry;
    }
    camera.controller_zoom(zoom);
}

/// Game controller polling through `gilrs` (CodeWalker uses XInput controller 1..4).
#[derive(Default)]
pub struct GamePad {
    gilrs: Option<gilrs::Gilrs>,
    tried: bool,
}

impl GamePad {
    /// Poll the first connected controller (`None` if none).
    pub fn poll(&mut self) -> Option<PadState> {
        if !self.tried {
            self.tried = true;
            match gilrs::Gilrs::new() {
                Ok(g) => self.gilrs = Some(g),
                Err(e) => log::info!("game controller support unavailable: {e}"),
            }
        }
        let g = self.gilrs.as_mut()?;
        while g.next_event().is_some() {}
        let (_, pad) = g.gamepads().find(|(_, p)| p.is_connected())?;
        use gilrs::{Axis, Button};
        let axis = |a: Axis| {
            let v = pad.value(a);
            if v.abs() < 0.24 { 0.0 } else { v }
        };
        let trig = |b: Button| {
            pad.button_data(b)
                .map(|d| d.value())
                .unwrap_or(0.0)
                .max(0.0)
        };
        let lt = trig(Button::LeftTrigger2);
        let rt = trig(Button::RightTrigger2);
        Some(PadState {
            left: Vec2::new(axis(Axis::LeftStickX), axis(Axis::LeftStickY)),
            right: Vec2::new(axis(Axis::RightStickX), axis(Axis::RightStickY)),
            lt: if lt > 0.12 { (lt - 0.12) / 0.88 } else { 0.0 },
            rt: if rt > 0.12 { (rt - 0.12) / 0.88 } else { 0.0 },
            boost_button: pad.is_pressed(Button::South)
                || pad.is_pressed(Button::LeftTrigger)
                || pad.is_pressed(Button::RightTrigger),
            dpad_up: pad.is_pressed(Button::DPadUp),
            dpad_down: pad.is_pressed(Button::DPadDown),
        })
    }
}

/// What the world view should do after the viewport was shown.
#[derive(Clone, Debug, Default)]
pub struct InputEvents {
    /// Select whatever is under this ray (right mouse down with mouse select on).
    pub select_ray: Option<Ray>,
    /// Key actions for other modules (widget, project, ...).
    pub actions: Vec<WorldAction>,
}

/// Input state of the world view.
pub struct WorldInput {
    /// CodeWalker `MouseSelectEnabled` ("Mouse select (right click)", toggled with C).
    pub mouse_select: bool,
    /// Toolbar visible (toggled with T).
    pub show_toolbar: bool,
    /// Set by the widget code while a gizmo is being dragged (blocks action keys).
    pub widget_dragging: bool,
    /// The Controls window.
    pub controls_window: ControlsWindow,
    /// Markers tab state.
    pub markers: Markers,
    /// CodeWalker "Map view detail" (copied from the settings each frame).
    pub map_view_detail: f32,
    pad: GamePad,
    trace: Option<Vec3>,
    bindings: KeyBindings,
    bindings_src: Vec<String>,
}

impl Default for WorldInput {
    fn default() -> Self {
        Self {
            mouse_select: false,
            show_toolbar: false,
            widget_dragging: false,
            controls_window: ControlsWindow::default(),
            markers: Markers::default(),
            map_view_detail: 1.0,
            pad: GamePad::default(),
            trace: std::env::var_os("CW_CAMERA_TRACE").map(|_| Vec3::splat(f32::NAN)),
            bindings: KeyBindings::default(),
            bindings_src: Vec::new(),
        }
    }
}

impl WorldInput {
    /// Current key bindings.
    pub fn bindings(&self) -> &KeyBindings {
        &self.bindings
    }

    /// Before showing the viewport: apply settings (keys, sensitivity, smoothing, FOV, clip,
    /// camera mode) and the game controller.
    pub fn pre_frame(&mut self, ctx: &egui::Context, vp: &mut Viewport3d, s: &ControlSettings) {
        if self.bindings_src != s.key_bindings {
            self.bindings = s.bindings();
            self.bindings_src = s.key_bindings.clone();
        }
        vp.input.keys = self.bindings.move_keys();
        vp.input.mouse_invert = s.mouse_invert;
        self.map_view_detail = s.map_view_detail;
        super::camera::apply_settings(&mut vp.camera, s);

        if let Some(pad) = self.pad.poll() {
            let (dt, m) = ctx.input(|i| (i.stable_dt, i.modifiers));
            if pad.active() {
                apply_pad(&mut vp.camera, &pad, s, m.shift, m.ctrl, dt);
                ctx.request_repaint();
            } else {
                // keep polling for stick input
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }

    /// After showing the viewport: key actions, the right-click selection, marker overlay,
    /// toolbar and the Controls window.
    pub fn post_frame(
        &mut self,
        ui: &mut egui::Ui,
        out: &ViewportOutput,
        vp: &mut Viewport3d,
        s: &mut ControlSettings,
    ) -> InputEvents {
        let actions = actions_from_keys(
            &out.key_presses,
            &self.bindings,
            out.moving,
            self.widget_dragging,
        );
        for a in &actions {
            match a {
                WorldAction::ToggleMouseSelect => self.mouse_select = !self.mouse_select,
                WorldAction::ToggleToolbar => self.show_toolbar = !self.show_toolbar,
                _ => {}
            }
        }
        let select_ray = if self.mouse_select {
            out.secondary_pressed_ray
        } else {
            None
        };
        self.markers.overlay(ui, vp, out);
        // the toolbar is drawn by `WorldView::toolbar_ui` (world/toolbar.rs)
        self.controls_window.show(ui.ctx(), s);
        if let Some(last) = &mut self.trace {
            // CW_CAMERA_TRACE=1: log camera changes (debugging input on real data)
            let e = vp.camera.eye();
            #[allow(clippy::neg_cmp_op_on_partial_ord)] // NaN must count as "moved"
            if !(e.distance(*last) < 0.01) {
                log::info!(
                    "camera eye {:.2},{:.2},{:.2} pivot {:.2},{:.2},{:.2} yaw {:.3} pitch {:.3} dist {:.3} kb={} moving={} keys={:?}",
                    e.x,
                    e.y,
                    e.z,
                    vp.camera.target.x,
                    vp.camera.target.y,
                    vp.camera.target.z,
                    vp.camera.yaw,
                    vp.camera.pitch,
                    vp.camera.distance,
                    out.keyboard_active,
                    out.moving,
                    out.key_presses
                );
                *last = e;
            }
        }
        InputEvents {
            select_ray,
            actions,
        }
    }

    /// Small toolbar over the view (replaced by world/toolbar.rs).
    #[allow(dead_code)]
    fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        out: &ViewportOutput,
        vp: &mut Viewport3d,
        s: &mut ControlSettings,
    ) {
        let kb = &self.bindings;
        egui::Area::new(egui::Id::unique("cw_world_toolbar"))
            .fixed_pos(out.rect.min + egui::vec2(6.0, 6.0))
            .order(egui::Order::Middle)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::same(3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let tip = format!(
                                "Select objects / Exit edit mode ({}, {})",
                                super::keybindings::key_to_winforms(
                                    kb.get(Binding::ToggleMouseSelect)
                                ),
                                super::keybindings::key_to_winforms(kb.get(Binding::ExitEditMode)),
                            );
                            ui.toggle_value(&mut self.mouse_select, "Select")
                                .on_hover_text(tip);
                            let cur = ProjectionMode::from_name(&s.camera_mode).unwrap_or_default();
                            let label = |m: ProjectionMode| match m {
                                ProjectionMode::Perspective => "Perspective",
                                ProjectionMode::Orthographic => "Orthographic",
                                ProjectionMode::MapView => "Map View",
                            };
                            ui.menu_button(format!("Camera: {}", label(cur)), |ui| {
                                for m in [
                                    ProjectionMode::Perspective,
                                    ProjectionMode::MapView,
                                    ProjectionMode::Orthographic,
                                ] {
                                    if ui.selectable_label(cur == m, label(m)).clicked() {
                                        s.camera_mode = m.name().to_string();
                                        vp.camera.set_projection(m);
                                        ui.close();
                                    }
                                }
                            });
                        });
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_keys_blocked_while_moving() {
        let kb = KeyBindings::default();
        let c = [(Key::C, Modifiers::NONE)];
        assert_eq!(
            actions_from_keys(&c, &kb, false, false),
            vec![WorldAction::ToggleMouseSelect]
        );
        assert!(actions_from_keys(&c, &kb, true, false).is_empty());
        assert!(actions_from_keys(&c, &kb, false, true).is_empty());
        // W is both "Move Forwards" and "Edit Position": only an action when not moving
        let w = [(Key::W, Modifiers::NONE)];
        assert_eq!(
            actions_from_keys(&w, &kb, false, false),
            vec![WorldAction::EditPosition]
        );
        assert!(actions_from_keys(&w, &kb, true, false).is_empty());
        // ctrl shortcuts
        let s = [
            (Key::S, Modifiers::CTRL),
            (Key::S, Modifiers::CTRL | Modifiers::SHIFT),
        ];
        assert_eq!(
            actions_from_keys(&s, &kb, false, false),
            vec![WorldAction::Save, WorldAction::SaveAll]
        );
    }

    #[test]
    fn pad_moves_and_rotates_like_codewalker() {
        let s = ControlSettings::default();
        let mut cam = Camera::world(Vec3::ZERO);
        // left stick full up for 0.1 s: forward 2 * 50 * 1 * 0.1 = 10 m
        let pad = PadState {
            left: Vec2::new(0.0, 1.0),
            ..Default::default()
        };
        apply_pad(&mut cam, &pad, &s, false, false, 0.1);
        assert!((cam.target - Vec3::new(0.0, 10.0, 0.0)).length() < 1e-3);
        // left trigger full: x16
        let pad = PadState {
            left: Vec2::new(0.5, 0.0),
            lt: 1.0,
            ..Default::default()
        };
        apply_pad(&mut cam, &pad, &s, false, false, 0.01);
        assert!((cam.target.x - 8.0).abs() < 1e-3);
        // right stick up looks up, right turns right
        let pad = PadState {
            right: Vec2::new(1.0, 1.0),
            ..Default::default()
        };
        apply_pad(&mut cam, &pad, &s, false, false, 0.1);
        assert!(cam.target_pitch > 0.19 && cam.target_yaw < -0.19);
        // d-pad up zooms in
        let d0 = cam.target_distance;
        let pad = PadState {
            dpad_up: true,
            ..Default::default()
        };
        apply_pad(&mut cam, &pad, &s, false, false, 0.1);
        assert!(cam.target_distance < d0);
    }
}
