//! egui integration: renders a [`Scene`] into an offscreen texture and shows it as an image,
//! handling mouse and keyboard navigation exactly like CodeWalker's `WorldForm` / `ModelForm`:
//!
//! * **Left drag**: rotate the camera (2D map view: drag the map).
//! * **Mouse wheel**: zoom (distance to the pivot, which also scales the movement speed).
//! * **W / S / A / D / R / F** (rebindable, [`MoveKeys`]): move forwards / backwards / left /
//!   right / up / down, continuously while held, scaled by the frame time.
//! * **Shift**: move 5× faster, **Ctrl**: 5× slower.
//! * **Z / X**: zoom in / out one wheel step (auto-repeats while held).
//! * Right press / click and other keys are reported in [`ViewportOutput`] for the app
//!   (CodeWalker selects with a right click when "Mouse select" is on).
//!
//! Keyboard input reaches the view while the pointer is over it, or after it was last clicked
//! (until another 3D view is hovered), unless a text field has keyboard focus. Clicking the view
//! takes keyboard focus away from text fields, like CodeWalker does.

use eframe::egui::{
    self, Event, Id, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Sense,
    Vec2 as EVec2,
};
use eframe::egui_wgpu;
use eframe::wgpu;
use glam::{Vec2, Vec3};

use crate::aabb::Ray;
use crate::camera::{Camera, ProjectionMode};
use crate::renderer::{RenderTarget, Renderer, ViewOptions};
use crate::scene::Scene;

/// egui temp-data key: the 3D view clicked last (gets the keyboard when nothing is hovered).
const LAST_VIEWPORT_KEY: &str = "cw_render::viewport::last";
/// egui temp-data key: `(frame, id)` of the 3D view hovered most recently.
const HOVER_VIEWPORT_KEY: &str = "cw_render::viewport::hover";

/// Keys used by the viewport navigation (CodeWalker's `KeyBindings`, movement part).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveKeys {
    /// "Move Forwards" (W).
    pub forward: Key,
    /// "Move Backwards" (S).
    pub backward: Key,
    /// "Move Left" (A).
    pub left: Key,
    /// "Move Right" (D).
    pub right: Key,
    /// "Move Up" (R).
    pub up: Key,
    /// "Move Down" (F).
    pub down: Key,
    /// "Move Slower / Zoom In" (Z).
    pub slower: Key,
    /// "Move Faster / Zoom Out" (X).
    pub faster: Key,
}

impl Default for MoveKeys {
    fn default() -> Self {
        Self {
            forward: Key::W,
            backward: Key::S,
            left: Key::A,
            right: Key::D,
            up: Key::R,
            down: Key::F,
            slower: Key::Z,
            faster: Key::X,
        }
    }
}

/// Navigation settings.
#[derive(Clone, Debug)]
pub struct InputSettings {
    /// Movement keys.
    pub keys: MoveKeys,
    /// Invert the mouse Y axis (CodeWalker "Invert mouse Y axis").
    pub mouse_invert: bool,
    /// Read the keyboard at all.
    pub keyboard_enabled: bool,
    /// When false, the view also gets the keyboard when neither it nor another 3D view was
    /// interacted with (only text fields block it).
    pub keyboard_requires_hover: bool,
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            keys: MoveKeys::default(),
            mouse_invert: false,
            keyboard_enabled: true,
            keyboard_requires_hover: true,
        }
    }
}

/// What happened in the viewport this frame.
pub struct ViewportOutput {
    /// The egui response of the viewport area.
    pub response: egui::Response,
    /// Screen rectangle of the viewport.
    pub rect: Rect,
    /// World ray under the pointer while it hovers the view.
    pub hover_ray: Option<Ray>,
    /// Pointer position relative to the view's top-left (points) while hovering.
    pub hover_pos: Option<Vec2>,
    /// World ray of a primary click (not a drag) this frame.
    pub clicked_ray: Option<Ray>,
    /// World ray of a primary double click this frame.
    pub double_clicked_ray: Option<Ray>,
    /// World ray of a secondary (right) click that was not a drag.
    pub secondary_clicked_ray: Option<Ray>,
    /// World ray where the primary button went down inside the view this frame.
    pub primary_pressed_ray: Option<Ray>,
    /// World ray where the secondary button went down inside the view this frame
    /// (CodeWalker selects on right mouse *down*).
    pub secondary_pressed_ray: Option<Ray>,
    /// Primary button released this frame after being pressed in the view.
    pub primary_released: bool,
    /// Left button is held after being pressed in the view.
    pub left_down: bool,
    /// Right button is held after being pressed in the view.
    pub right_down: bool,
    /// The view receives the keyboard this frame.
    pub keyboard_active: bool,
    /// Keys pressed (not auto-repeat) this frame while the view had the keyboard, with the
    /// modifiers at the time. The app maps them to actions (toggle mouse select, ...).
    pub key_presses: Vec<(Key, Modifiers)>,
    /// A movement key is held (CodeWalker `kbmoving`).
    pub moving: bool,
    /// Current modifiers.
    pub modifiers: Modifiers,
    /// Seconds since the last frame used for movement (clamped to 0.1).
    pub dt: f32,
}

/// A 3D view widget with its own camera, options and offscreen target.
/// Several can share one [`Renderer`].
pub struct Viewport3d {
    /// The camera (public so the app can frame objects, jump to coordinates, save bookmarks).
    pub camera: Camera,
    /// Display options.
    pub options: ViewOptions,
    /// Input settings.
    pub input: InputSettings,
    /// Set by the app while something else (a transform widget, a marker) owns the left
    /// drag: the camera is not rotated then.
    pub mouse_grabbed: bool,
    /// CodeWalker "edit mode" (a widget mode other than Default is active): movement keys only
    /// work while the left button is held.
    pub edit_mode: bool,
    target: Option<RenderTarget>,
    tex_id: Option<egui::TextureId>,
    render_state: Option<egui_wgpu::RenderState>,
    /// Left / right buttons pressed inside the view and still held.
    down: [bool; 2],
}

/// Result of processing one frame of input (before rendering).
struct InputFrame {
    keyboard_active: bool,
    key_presses: Vec<(Key, Modifiers)>,
    moving: bool,
    modifiers: Modifiers,
    dt: f32,
    pressed: [Option<Pos2>; 2],
    primary_released: bool,
}

impl Viewport3d {
    /// New viewport with the given camera.
    pub fn new(camera: Camera) -> Self {
        Self {
            camera,
            options: ViewOptions::default(),
            input: InputSettings::default(),
            mouse_grabbed: false,
            edit_mode: false,
            target: None,
            tex_id: None,
            render_state: None,
            down: [false; 2],
        }
    }

    /// Orbit viewport for a model viewer (CodeWalker `ModelForm` camera).
    pub fn orbit() -> Self {
        Self::new(Camera::orbit(Vec3::ZERO, 10.0))
    }

    /// World viewport (CodeWalker `WorldForm` camera) with its pivot at `position`.
    pub fn fly(position: Vec3) -> Self {
        Self::new(Camera::world(position))
    }

    /// The offscreen target of the last rendered frame (for screenshots and benchmarks).
    pub fn target(&self) -> Option<&RenderTarget> {
        self.target.as_ref()
    }

    /// Size in pixels of the last rendered frame.
    pub fn target_size(&self) -> Option<[u32; 2]> {
        self.target.as_ref().map(|t| [t.width, t.height])
    }

    /// Show the viewport filling the available space.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        renderer: &mut Renderer,
        scene: &Scene,
    ) -> ViewportOutput {
        let size = ui.available_size().max(EVec2::splat(16.0));
        self.show_sized(ui, size, renderer, scene)
    }

    /// Show the viewport with an explicit size in points.
    pub fn show_sized(
        &mut self,
        ui: &mut egui::Ui,
        size: EVec2,
        renderer: &mut Renderer,
        scene: &Scene,
    ) -> ViewportOutput {
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let rect_size = Vec2::new(rect.width().max(1.0), rect.height().max(1.0));

        let frame = self.handle_input(ui.ctx(), &response);

        // ---- offscreen target
        let ppp = ui.ctx().pixels_per_point();
        let (w, h) = (
            (rect.width() * ppp).ceil().max(1.0) as u32,
            (rect.height() * ppp).ceil().max(1.0) as u32,
        );
        let rs = renderer.render_state().cloned();
        if self.render_state.is_none() {
            self.render_state = rs.clone();
        }
        let recreate = self.target.as_ref().is_none_or(|t| {
            let max = renderer.device().limits().max_texture_dimension_2d;
            (t.width, t.height) != (w.clamp(1, max), h.clamp(1, max))
        });
        if recreate {
            let t = renderer.create_target(w, h);
            if let Some(rs) = &rs {
                let mut er = rs.renderer.write();
                match self.tex_id {
                    Some(id) => er.update_egui_texture_from_wgpu_texture(
                        &rs.device,
                        t.color_view(),
                        wgpu::FilterMode::Linear,
                        id,
                    ),
                    None => {
                        self.tex_id = Some(er.register_native_texture(
                            &rs.device,
                            t.color_view(),
                            wgpu::FilterMode::Linear,
                        ));
                    }
                }
            }
            self.target = Some(t);
        }

        if let Some(target) = &self.target {
            renderer.render(target, &self.camera, scene, &self.options);
            if let (true, Some(id)) = (ui.is_rect_visible(rect), self.tex_id) {
                ui.painter().image(
                    id,
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }
        } else {
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_gray(30));
        }

        // ---- rays
        let to_ray = |p: Pos2| {
            let rel = p - rect.min;
            self.camera.screen_ray(Vec2::new(rel.x, rel.y), rect_size)
        };
        let hover_pos = response.hover_pos();
        let hover_ray = hover_pos.map(to_ray);
        let at = |p: Option<Pos2>| p.map(to_ray);
        let clicked_ray = if response.clicked_by(PointerButton::Primary) {
            at(response.interact_pointer_pos())
        } else {
            None
        };
        let double_clicked_ray = if response.double_clicked_by(PointerButton::Primary) {
            at(response.interact_pointer_pos())
        } else {
            None
        };
        let secondary_clicked_ray = if response.clicked_by(PointerButton::Secondary) {
            at(response.interact_pointer_pos())
        } else {
            None
        };

        ViewportOutput {
            rect,
            hover_ray,
            hover_pos: hover_pos.map(|p| Vec2::new(p.x - rect.min.x, p.y - rect.min.y)),
            clicked_ray,
            double_clicked_ray,
            secondary_clicked_ray,
            primary_pressed_ray: at(frame.pressed[0]),
            secondary_pressed_ray: at(frame.pressed[1]),
            primary_released: frame.primary_released,
            left_down: self.down[0],
            right_down: self.down[1],
            keyboard_active: frame.keyboard_active,
            key_presses: frame.key_presses,
            moving: frame.moving,
            modifiers: frame.modifiers,
            dt: frame.dt,
            response,
        }
    }

    /// Process mouse and keyboard for this frame and advance the camera smoothing.
    fn handle_input(&mut self, ctx: &egui::Context, response: &egui::Response) -> InputFrame {
        let id = response.id;
        let hovered = response.hovered();
        let frame_nr = ctx.cumulative_frame_nr();
        let raw = ctx.input(|i| {
            (
                i.stable_dt,
                i.modifiers,
                i.events.clone(),
                i.pixels_per_point,
                [
                    i.pointer.button_pressed(PointerButton::Primary),
                    i.pointer.button_pressed(PointerButton::Secondary),
                ],
                [
                    i.pointer.button_down(PointerButton::Primary),
                    i.pointer.button_down(PointerButton::Secondary),
                ],
                i.pointer.delta(),
                i.pointer.interact_pos(),
            )
        });
        let (dt, modifiers, events, ppp, pressed_now, held_now, pdelta, ppos) = raw;
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 0.1)
        } else {
            0.016
        };
        let focus_lost = events
            .iter()
            .any(|e| matches!(e, Event::WindowFocused(false)));

        let input = InputProcess {
            hovered,
            pressed_now,
            held_now,
            pointer_delta_px: Vec2::new(pdelta.x, pdelta.y) * ppp,
            viewport_height_px: response.rect.height() * ppp,
            modifiers,
            dt,
            focus_lost,
        };

        // ---- which view gets the keyboard
        if hovered {
            ctx.data_mut(|d| d.insert_temp(Id::unique(HOVER_VIEWPORT_KEY), (frame_nr, id)));
        }
        let mut pressed = [None; 2];
        for b in 0..2 {
            if pressed_now[b] && hovered {
                pressed[b] = ppos;
            }
        }
        if pressed.iter().any(Option::is_some) {
            ctx.data_mut(|d| d.insert_temp(Id::unique(LAST_VIEWPORT_KEY), id));
            // like CodeWalker: clicking the view takes the focus away from text boxes
            if let Some(f) = ctx.memory(|m| m.focused())
                && f != id
            {
                ctx.memory_mut(|m| m.surrender_focus(f));
            }
        }
        let last = ctx.data(|d| d.get_temp::<Id>(Id::unique(LAST_VIEWPORT_KEY)));
        let other_hovered = ctx
            .data(|d| d.get_temp::<(u64, Id)>(Id::unique(HOVER_VIEWPORT_KEY)))
            .is_some_and(|(f, vid)| vid != id && f + 1 >= frame_nr);
        let text_focused = ctx.text_edit_focused();
        let keyboard_active = self.input.keyboard_enabled
            && !text_focused
            && (hovered
                || (!other_hovered
                    && (last == Some(id)
                        || (!self.input.keyboard_requires_hover && last.is_none()))));

        let keys = if keyboard_active {
            let k = self.input.keys;
            ctx.input(|i| KeyState {
                forward: i.key_down(k.forward),
                backward: i.key_down(k.backward),
                left: i.key_down(k.left),
                right: i.key_down(k.right),
                up: i.key_down(k.up),
                down: i.key_down(k.down),
            })
        } else {
            KeyState::default()
        };

        let out = apply_input(
            &mut self.camera,
            &mut self.down,
            &self.input,
            self.mouse_grabbed,
            self.edit_mode,
            &input,
            &keys,
            if hovered || keyboard_active {
                &events[..]
            } else {
                &[]
            },
            keyboard_active,
        );
        let animating = self.camera.update(dt);
        if animating || out.moving || self.down.iter().any(|d| *d) {
            ctx.request_repaint();
        }
        InputFrame {
            keyboard_active,
            key_presses: out.key_presses,
            moving: out.moving,
            modifiers,
            dt,
            pressed,
            primary_released: out.primary_released,
        }
    }
}

/// Movement keys held this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyState {
    /// Move forwards held.
    pub forward: bool,
    /// Move backwards held.
    pub backward: bool,
    /// Move left held.
    pub left: bool,
    /// Move right held.
    pub right: bool,
    /// Move up held.
    pub up: bool,
    /// Move down held.
    pub down: bool,
}

impl KeyState {
    /// True if any movement key is held (CodeWalker `kbmoving`).
    pub fn any(&self) -> bool {
        self.forward || self.backward || self.left || self.right || self.up || self.down
    }

    /// CodeWalker's `InputManager.KeyboardMoveVec`: in the 3D modes x = right, y = up,
    /// z = backwards; in the map view x = east, y = north (up/down also move north/south).
    pub fn move_vec(&self, map_view: bool) -> Vec3 {
        let f = |b: bool| if b { 1.0 } else { 0.0 };
        if map_view {
            Vec3::new(
                f(self.right) - f(self.left),
                f(self.forward) - f(self.backward) + f(self.up) - f(self.down),
                0.0,
            )
        } else {
            Vec3::new(
                f(self.right) - f(self.left),
                f(self.up) - f(self.down),
                f(self.backward) - f(self.forward),
            )
        }
    }
}

/// Raw pointer/frame state fed to [`apply_input`].
#[derive(Clone, Debug)]
pub struct InputProcess {
    /// Pointer over the view.
    pub hovered: bool,
    /// Primary / secondary pressed this frame.
    pub pressed_now: [bool; 2],
    /// Primary / secondary currently held.
    pub held_now: [bool; 2],
    /// Pointer movement in physical pixels since the last frame.
    pub pointer_delta_px: Vec2,
    /// View height in physical pixels.
    pub viewport_height_px: f32,
    /// Modifier keys.
    pub modifiers: Modifiers,
    /// Frame time in seconds.
    pub dt: f32,
    /// The window lost focus (release everything).
    pub focus_lost: bool,
}

/// What [`apply_input`] did.
#[derive(Clone, Debug, Default)]
pub struct AppliedInput {
    /// Non-repeat key presses (while the keyboard was active).
    pub key_presses: Vec<(Key, Modifiers)>,
    /// A movement key was held.
    pub moving: bool,
    /// Primary button released after a press in the view.
    pub primary_released: bool,
    /// Wheel steps applied (positive = zoom in).
    pub wheel_steps: f32,
}

/// The CodeWalker input → camera mapping, independent of egui's widget state so it can be
/// unit tested with synthetic events. `down` tracks buttons pressed inside the view.
#[allow(clippy::too_many_arguments)]
pub fn apply_input(
    camera: &mut Camera,
    down: &mut [bool; 2],
    settings: &InputSettings,
    mouse_grabbed: bool,
    edit_mode: bool,
    input: &InputProcess,
    keys: &KeyState,
    events: &[Event],
    keyboard_active: bool,
) -> AppliedInput {
    let mut out = AppliedInput::default();
    // ---- mouse buttons (only presses inside the view count)
    for b in 0..2 {
        if input.pressed_now[b] && input.hovered {
            down[b] = true;
        }
        if (!input.held_now[b] && !input.pressed_now[b]) || input.focus_lost {
            if b == 0 && down[0] {
                out.primary_released = true;
            }
            down[b] = false;
        }
    }

    // ---- left drag: rotate (map view: drag the map)
    let mut d = input.pointer_delta_px;
    if settings.mouse_invert {
        d.y = -d.y;
    }
    if down[0] && !mouse_grabbed && d != Vec2::ZERO {
        if camera.projection == ProjectionMode::MapView {
            camera.map_drag(d.x, d.y, input.viewport_height_px);
        } else {
            camera.mouse_rotate(d.x, d.y);
        }
    }

    // ---- events: wheel zoom, Z/X zoom, key presses
    for e in events {
        match e {
            Event::MouseWheel { unit, delta, .. } if input.hovered => {
                let steps = match unit {
                    MouseWheelUnit::Line => delta.y,
                    MouseWheelUnit::Point => delta.y / 50.0,
                    MouseWheelUnit::Page => delta.y * 10.0,
                };
                out.wheel_steps += steps;
            }
            Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } if keyboard_active => {
                if !modifiers.ctrl {
                    if *key == settings.keys.slower {
                        camera.zoom_steps(1.0);
                    }
                    if *key == settings.keys.faster {
                        camera.zoom_steps(-1.0);
                    }
                }
                if !repeat {
                    out.key_presses.push((*key, *modifiers));
                }
            }
            _ => {}
        }
    }
    camera.zoom_steps(out.wheel_steps);

    // ---- keyboard movement
    let enable_move = !edit_mode || (down[0] && !mouse_grabbed);
    if keyboard_active && enable_move {
        out.moving = keys.any();
        let mv = keys.move_vec(camera.projection == ProjectionMode::MapView);
        let speed = camera.speed(input.modifiers.shift, input.modifiers.ctrl);
        camera.control_move(mv, speed, input.dt);
    }
    out
}

impl Drop for Viewport3d {
    fn drop(&mut self) {
        if let (Some(id), Some(rs)) = (self.tex_id, &self.render_state) {
            rs.renderer.write().free_texture(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(hovered: bool) -> InputProcess {
        InputProcess {
            hovered,
            pressed_now: [false; 2],
            held_now: [false; 2],
            pointer_delta_px: Vec2::ZERO,
            viewport_height_px: 600.0,
            modifiers: Modifiers::NONE,
            dt: 0.1,
            focus_lost: false,
        }
    }

    fn key(k: Key, repeat: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers,
        }
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-3
    }

    #[test]
    fn held_w_moves_forward_frame_time_scaled() {
        let mut cam = Camera::world(Vec3::ZERO);
        let mut down = [false; 2];
        let s = InputSettings::default();
        let keys = KeyState {
            forward: true,
            ..Default::default()
        };
        // 3 frames of 0.1 s at 50 m/s
        for _ in 0..3 {
            let o = apply_input(
                &mut cam,
                &mut down,
                &s,
                false,
                false,
                &frame(true),
                &keys,
                &[],
                true,
            );
            assert!(o.moving);
            cam.update(0.1);
        }
        assert!(
            close(cam.target, Vec3::new(0.0, 15.0, 0.0)),
            "{:?}",
            cam.target
        );
        // shift: 5x
        let mut f = frame(true);
        f.modifiers = Modifiers::SHIFT;
        apply_input(&mut cam, &mut down, &s, false, false, &f, &keys, &[], true);
        assert!(close(cam.target, Vec3::new(0.0, 40.0, 0.0)));
        // ctrl: 0.2x
        f.modifiers = Modifiers::CTRL;
        apply_input(&mut cam, &mut down, &s, false, false, &f, &keys, &[], true);
        assert!(close(cam.target, Vec3::new(0.0, 41.0, 0.0)));
        // no keyboard (text field focused) -> no movement
        apply_input(
            &mut cam,
            &mut down,
            &s,
            false,
            false,
            &frame(true),
            &keys,
            &[],
            false,
        );
        assert!(close(cam.target, Vec3::new(0.0, 41.0, 0.0)));
    }

    #[test]
    fn strafe_and_vertical_keys() {
        let mut cam = Camera::world(Vec3::ZERO);
        let mut down = [false; 2];
        let s = InputSettings::default();
        let keys = KeyState {
            right: true,
            up: true,
            ..Default::default()
        };
        apply_input(
            &mut cam,
            &mut down,
            &s,
            false,
            false,
            &frame(true),
            &keys,
            &[],
            true,
        );
        assert!(close(cam.target, Vec3::new(5.0, 0.0, 5.0)));
    }

    #[test]
    fn left_drag_rotates_only_when_pressed_inside() {
        let mut cam = Camera::world(Vec3::ZERO);
        let mut down = [false; 2];
        let s = InputSettings::default();
        let none = KeyState::default();
        // drag without a press in the view: nothing
        let mut f = frame(true);
        f.held_now = [true, false];
        f.pointer_delta_px = Vec2::new(100.0, 0.0);
        apply_input(&mut cam, &mut down, &s, false, false, &f, &none, &[], true);
        assert_eq!(cam.target_yaw, 0.0);
        // press inside, then drag right 100 px -> yaw -0.5 (turn right)
        let mut p = frame(true);
        p.pressed_now = [true, false];
        p.held_now = [true, false];
        apply_input(&mut cam, &mut down, &s, false, false, &p, &none, &[], true);
        assert!(down[0]);
        f.hovered = false; // dragging outside the view keeps rotating
        apply_input(&mut cam, &mut down, &s, false, false, &f, &none, &[], true);
        assert!((cam.target_yaw + 0.5).abs() < 1e-5);
        // drag down looks down; inverted looks up
        f.pointer_delta_px = Vec2::new(0.0, 20.0);
        apply_input(&mut cam, &mut down, &s, false, false, &f, &none, &[], true);
        assert!((cam.target_pitch + 0.1).abs() < 1e-5);
        let inv = InputSettings {
            mouse_invert: true,
            ..Default::default()
        };
        apply_input(
            &mut cam,
            &mut down,
            &inv,
            false,
            false,
            &f,
            &none,
            &[],
            true,
        );
        assert!(cam.target_pitch.abs() < 1e-5);
        // grabbed (widget drag): no rotation
        apply_input(&mut cam, &mut down, &s, true, false, &f, &none, &[], true);
        assert!(cam.target_pitch.abs() < 1e-5);
        // release
        let r = apply_input(
            &mut cam,
            &mut down,
            &s,
            false,
            false,
            &frame(true),
            &none,
            &[],
            true,
        );
        assert!(r.primary_released && !down[0]);
        // right drag does not rotate
        let mut rp = frame(true);
        rp.pressed_now = [false, true];
        rp.held_now = [false, true];
        rp.pointer_delta_px = Vec2::new(50.0, 50.0);
        apply_input(&mut cam, &mut down, &s, false, false, &rp, &none, &[], true);
        assert!(down[1] && cam.target_pitch.abs() < 1e-5);
    }

    #[test]
    fn wheel_and_zx_zoom() {
        let mut cam = Camera::world(Vec3::ZERO);
        let mut down = [false; 2];
        let s = InputSettings::default();
        let none = KeyState::default();
        let wheel = |y: f32| Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: egui::vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        };
        // wheel towards the user (negative) zooms out by 1.1 per notch
        apply_input(
            &mut cam,
            &mut down,
            &s,
            false,
            false,
            &frame(true),
            &none,
            &[wheel(-2.0)],
            true,
        );
        assert!((cam.target_distance - 1.21).abs() < 1e-4);
        // not hovered: ignored
        apply_input(
            &mut cam,
            &mut down,
            &s,
            false,
            false,
            &frame(false),
            &none,
            &[wheel(-2.0)],
            true,
        );
        assert!((cam.target_distance - 1.21).abs() < 1e-4);
        // Z zooms in (also on auto-repeat), X out, not with Ctrl
        let ev = [
            key(Key::Z, false, Modifiers::NONE),
            key(Key::Z, true, Modifiers::NONE),
            key(Key::X, false, Modifiers::CTRL),
        ];
        let o = apply_input(
            &mut cam,
            &mut down,
            &s,
            false,
            false,
            &frame(true),
            &none,
            &ev,
            true,
        );
        assert!((cam.target_distance - 1.0).abs() < 1e-4);
        assert_eq!(o.key_presses.len(), 2); // repeat not reported
        // zoomed out further moves faster: speed = 50 * min(dist, 20)
        cam.target_distance = 4.0;
        let keys = KeyState {
            forward: true,
            ..Default::default()
        };
        let mut f = frame(true);
        f.dt = 0.01;
        apply_input(&mut cam, &mut down, &s, false, false, &f, &keys, &[], true);
        assert!(close(cam.target, Vec3::new(0.0, 2.0, 0.0)));
    }

    #[test]
    fn edit_mode_needs_left_button_to_move() {
        let mut cam = Camera::world(Vec3::ZERO);
        let mut down = [false; 2];
        let s = InputSettings::default();
        let keys = KeyState {
            forward: true,
            ..Default::default()
        };
        apply_input(
            &mut cam,
            &mut down,
            &s,
            false,
            true,
            &frame(true),
            &keys,
            &[],
            true,
        );
        assert!(close(cam.target, Vec3::ZERO));
        let mut p = frame(true);
        p.pressed_now = [true, false];
        p.held_now = [true, false];
        apply_input(&mut cam, &mut down, &s, false, true, &p, &keys, &[], true);
        assert!(close(cam.target, Vec3::new(0.0, 5.0, 0.0)));
    }

    #[test]
    fn map_view_keys_and_drag() {
        let mut cam = Camera::world(Vec3::ZERO);
        cam.set_projection(ProjectionMode::MapView);
        cam.ortho_size = 600.0;
        cam.ortho_target_size = 600.0;
        let mut down = [false; 2];
        let s = InputSettings::default();
        // W moves north: 0.1 s * 50 * min(600*0.01, 50) = 30 m
        let keys = KeyState {
            forward: true,
            ..Default::default()
        };
        apply_input(
            &mut cam,
            &mut down,
            &s,
            false,
            false,
            &frame(true),
            &keys,
            &[],
            true,
        );
        assert!(close(cam.target, Vec3::new(0.0, 30.0, 0.0)));
        // left drag 60 px right in a 600 px view = 60 m west
        let mut p = frame(true);
        p.pressed_now = [true, false];
        p.held_now = [true, false];
        p.pointer_delta_px = Vec2::new(60.0, 0.0);
        apply_input(
            &mut cam,
            &mut down,
            &s,
            false,
            false,
            &p,
            &KeyState::default(),
            &[],
            true,
        );
        assert!(close(cam.target, Vec3::new(-60.0, 30.0, 0.0)));
    }

    #[test]
    fn focus_lost_releases_buttons() {
        let mut cam = Camera::world(Vec3::ZERO);
        let mut down = [true, true];
        let mut f = frame(true);
        f.held_now = [true, true];
        f.focus_lost = true;
        apply_input(
            &mut cam,
            &mut down,
            &InputSettings::default(),
            false,
            false,
            &f,
            &KeyState::default(),
            &[],
            true,
        );
        assert_eq!(down, [false, false]);
    }
}
