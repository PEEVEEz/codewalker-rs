//! Ped / first person control mode (`WorldControlMode.Ped`, `PedEntity`): a walking ped that
//! stands on the streamed collision meshes. Toggled with the "First Person Mode" key (P), left
//! with Escape.
//!
//! CodeWalker's constants: walk speed 10 m/s (x10 with Shift), velocity blend 10 / s, jump speed
//! 3 m/s, gravity 9.8 m/s^2, the camera sits 1.7 m above the ground (ped radius 0.5, centre
//! offset 1.2 m below the camera target).

use std::sync::Arc;

use cw_world::collision::CollisionMesh;
use glam::{Vec2, Vec3};

use super::WorldView;
use super::input::WorldAction;

/// Height of the eye above the ground.
pub const EYE_HEIGHT: f32 = 1.7;
/// Walk speed (`movspd`).
pub const WALK_SPEED: f32 = 10.0;
/// Shift multiplier.
pub const BOOST: f32 = 10.0;
/// Blend rate of the velocity towards the wanted one (`velspd`).
pub const VEL_BLEND: f32 = 10.0;
/// Jump speed (`jmpvel`).
pub const JUMP_SPEED: f32 = 3.0;
/// Gravity.
pub const GRAVITY: f32 = 9.8;
/// Ped radius.
pub const RADIUS: f32 = 0.5;

/// State of the walking ped; `eye` is the camera position.
#[derive(Clone, Copy, Debug, Default)]
pub struct PedState {
    /// Eye position.
    pub eye: Vec3,
    /// Velocity.
    pub vel: Vec3,
    /// Standing on walkable ground.
    pub on_ground: bool,
}

/// Control input of one frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct PedInput {
    /// Sideways (right positive) and forwards control, each -1..1.
    pub mv: Vec2,
    /// Jump key.
    pub jump: bool,
    /// Shift (run).
    pub boost: bool,
}

/// Closest ray hit in the meshes: `(t, unit normal)`, `dir` must be a unit vector.
pub fn raycast_meshes(
    meshes: &[Arc<CollisionMesh>],
    origin: Vec3,
    dir: Vec3,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    let end = origin + dir * max_t;
    let (lo, hi) = (origin.min(end), origin.max(end));
    let mut best: Option<(f32, Vec3)> = None;
    for m in meshes {
        if m.tris.is_empty() || m.max.cmplt(lo).any() || m.min.cmpgt(hi).any() {
            continue;
        }
        if let Some((t, i)) = m.raycast(origin, dir, max_t)
            && best.is_none_or(|(b, _)| t < b)
        {
            best = Some((t, m.tris[i].normal()));
        }
    }
    best
}

/// True when some mesh covers the position (x, y) (otherwise the ground is not loaded yet).
pub fn has_ground(meshes: &[Arc<CollisionMesh>], p: Vec3) -> bool {
    meshes.iter().any(|m| {
        !m.tris.is_empty() && p.x >= m.min.x && p.x <= m.max.x && p.y >= m.min.y && p.y <= m.max.y
    })
}

/// One physics step. `forward` is the view direction (flattened to the horizontal plane here).
pub fn step(
    st: &mut PedState,
    input: &PedInput,
    forward: Vec3,
    meshes: &[Arc<CollisionMesh>],
    dt: f32,
) {
    let dt = dt.clamp(0.0, 0.1);
    if dt == 0.0 {
        return;
    }
    let fwd = Vec3::new(forward.x, forward.y, 0.0).normalize_or_zero();
    let right = Vec3::new(fwd.y, -fwd.x, 0.0);
    let mut mv = input.mv;
    if mv.length() > 1.0 {
        mv = mv.normalize();
    }
    let speed = WALK_SPEED * if input.boost { BOOST } else { 1.0 };
    let wanted = (right * mv.x + fwd * mv.y) * speed;
    let k = (VEL_BLEND * dt).min(1.0);
    st.vel.x += (wanted.x - st.vel.x) * k;
    st.vel.y += (wanted.y - st.vel.y) * k;

    let ground_loaded = has_ground(meshes, st.eye);
    if !ground_loaded {
        // the ground is still streaming in: hover instead of falling through the world
        st.vel.z = 0.0;
        st.on_ground = false;
    } else if st.on_ground {
        st.vel.z = if input.jump { JUMP_SPEED } else { 0.0 };
    } else {
        st.vel.z -= GRAVITY * dt;
    }

    // walls: a ray at chest height along the horizontal velocity
    let h = Vec3::new(st.vel.x, st.vel.y, 0.0);
    let hl = h.length();
    if ground_loaded && hl > 0.01 {
        let dir = h / hl;
        let origin = st.eye - Vec3::Z * 0.9;
        if let Some((_, n)) = raycast_meshes(meshes, origin, dir, RADIUS + hl * dt)
            && n.z.abs() < 0.7
        {
            let mut nxy = Vec3::new(n.x, n.y, 0.0).normalize_or_zero();
            // collision triangles are double sided: face the normal against the movement
            if nxy.dot(dir) > 0.0 {
                nxy = -nxy;
            }
            let into = h.dot(nxy);
            if into < 0.0 {
                let slid = h - nxy * into;
                st.vel.x = slid.x;
                st.vel.y = slid.y;
            }
        }
    }

    let mut new = st.eye + st.vel * dt;
    if ground_loaded {
        let origin = Vec3::new(new.x, new.y, new.z + 0.5);
        let reach = 0.5 + EYE_HEIGHT + 0.1;
        match raycast_meshes(meshes, origin, Vec3::NEG_Z, reach) {
            Some((t, n)) => {
                let ground = origin.z - t;
                let feet = new.z - EYE_HEIGHT;
                if ground >= feet - 0.1 && st.vel.z <= 0.001 {
                    new.z = ground + EYE_HEIGHT;
                    st.vel.z = 0.0;
                    st.on_ground = n.z > 0.8;
                } else {
                    st.on_ground = false;
                }
            }
            None => {
                st.on_ground = false;
                if st.vel.z < -30.0 {
                    // fell out of the map: put the ped on the highest surface below +1000 m
                    let top = Vec3::new(new.x, new.y, new.z + 1000.0);
                    if let Some((t, _)) = raycast_meshes(meshes, top, Vec3::NEG_Z, 2000.0) {
                        new.z = top.z - t + EYE_HEIGHT;
                        st.vel.z = 0.0;
                    }
                }
            }
        }
    }
    st.eye = new;
}

/// Ped mode state of the world view.
#[derive(Default)]
pub struct PedMode {
    /// Ped mode is on.
    pub active: bool,
    state: PedState,
    saved_distance: f32,
}

impl WorldView {
    /// Enter / leave the ped mode from the key actions and drive the ped while it is on. Call
    /// once per frame after the viewport has handled its input (so that the ped, not the free
    /// camera, decides where the camera is).
    pub(super) fn ped_frame(&mut self, ctx: &cw_render::egui::Context, actions: &[WorldAction]) {
        for a in actions {
            match a {
                WorldAction::FirstPerson => {
                    if self.ped.active {
                        self.ped_leave();
                    } else {
                        self.ped_enter();
                    }
                }
                WorldAction::Escape if self.ped.active => self.ped_leave(),
                _ => {}
            }
        }
        if !self.ped.active {
            return;
        }
        let dt = ctx.input(|i| i.stable_dt);
        let keys = self.viewport.input.keys;
        let typing = ctx.egui_wants_keyboard_input();
        let (mv, jump, boost) = ctx.input(|i| {
            let f = |k| if !typing && i.key_down(k) { 1.0 } else { 0.0 };
            (
                Vec2::new(
                    f(keys.right) - f(keys.left),
                    f(keys.forward) - f(keys.backward),
                ),
                !typing && i.key_down(cw_render::egui::Key::Space),
                i.modifiers.shift,
            )
        });
        let fwd = self.viewport.camera.forward();
        let meshes = &self.overlays.frame.collision;
        step(
            &mut self.ped.state,
            &PedInput { mv, jump, boost },
            fwd,
            meshes,
            dt,
        );
        self.overlays.force_collision = true;
        let c = &mut self.viewport.camera;
        c.target_distance = 0.01;
        c.distance = 0.01;
        c.go_to(self.ped.state.eye);
        ctx.request_repaint();
        cw_render::egui::Area::new(cw_render::egui::Id::unique("ped_hud"))
            .anchor(
                cw_render::egui::Align2::CENTER_TOP,
                cw_render::egui::vec2(0.0, 36.0),
            )
            .order(cw_render::egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                ui.label(
                    cw_render::egui::RichText::new(
                        "First person mode: WASD walk, Space jump, Shift run, mouse look, P / Esc leave",
                    )
                    .background_color(cw_render::egui::Color32::from_black_alpha(140))
                    .color(cw_render::egui::Color32::WHITE),
                );
            });
    }

    fn ped_enter(&mut self) {
        if !matches!(self.state, super::State::Ready { .. }) {
            return;
        }
        let c = &mut self.viewport.camera;
        let eye = c.eye();
        self.ped.saved_distance = c.target_distance.max(0.01);
        self.ped.state = PedState {
            eye,
            ..Default::default()
        };
        self.ped.active = true;
        self.overlays.force_collision = true;
    }

    fn ped_leave(&mut self) {
        if !self.ped.active {
            return;
        }
        self.ped.active = false;
        self.overlays.force_collision = false;
        let c = &mut self.viewport.camera;
        let d = self.ped.saved_distance;
        c.target_distance = d;
        c.distance = d;
        // keep the eye where the ped stood
        let eye = self.ped.state.eye;
        c.go_to(eye + c.forward() * d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_world::collision::CollisionTri;

    fn quad(z: f32, half: f32) -> Arc<CollisionMesh> {
        let v = |x: f32, y: f32| Vec3::new(x, y, z);
        let tri = |a, b, c| CollisionTri {
            v: [a, b, c],
            material: 0,
            poly: 0,
        };
        let tris = vec![
            tri(v(-half, -half), v(half, -half), v(half, half)),
            tri(v(-half, -half), v(half, half), v(-half, half)),
        ];
        Arc::new(CollisionMesh {
            name: 1,
            tris,
            min: Vec3::new(-half, -half, z),
            max: Vec3::new(half, half, z),
        })
    }

    fn wall(x: f32) -> Arc<CollisionMesh> {
        let v = |y: f32, z: f32| Vec3::new(x, y, z);
        let tri = |a, b, c| CollisionTri {
            v: [a, b, c],
            material: 0,
            poly: 0,
        };
        Arc::new(CollisionMesh {
            name: 2,
            tris: vec![
                tri(v(-50.0, -50.0), v(50.0, -50.0), v(50.0, 50.0)),
                tri(v(-50.0, -50.0), v(50.0, 50.0), v(-50.0, 50.0)),
            ],
            min: Vec3::new(x, -50.0, -50.0),
            max: Vec3::new(x, 50.0, 50.0),
        })
    }

    #[test]
    fn falls_and_stands_on_the_ground() {
        let meshes = vec![quad(10.0, 100.0)];
        let mut st = PedState {
            eye: Vec3::new(0.0, 0.0, 14.0),
            ..Default::default()
        };
        for _ in 0..300 {
            step(&mut st, &PedInput::default(), Vec3::Y, &meshes, 1.0 / 60.0);
        }
        assert!(st.on_ground);
        assert!(
            (st.eye.z - (10.0 + EYE_HEIGHT)).abs() < 0.02,
            "{}",
            st.eye.z
        );
    }

    #[test]
    fn walks_forward_and_jumps() {
        let meshes = vec![quad(0.0, 500.0)];
        let mut st = PedState {
            eye: Vec3::new(0.0, 0.0, EYE_HEIGHT),
            on_ground: true,
            ..Default::default()
        };
        let walk = PedInput {
            mv: Vec2::new(0.0, 1.0),
            ..Default::default()
        };
        for _ in 0..120 {
            step(&mut st, &walk, Vec3::Y, &meshes, 1.0 / 60.0);
        }
        assert!(st.eye.y > 10.0, "walked {}", st.eye.y);
        assert!(st.eye.x.abs() < 0.01);
        let jump = PedInput { jump: true, ..walk };
        step(&mut st, &jump, Vec3::Y, &meshes, 1.0 / 60.0);
        step(&mut st, &walk, Vec3::Y, &meshes, 1.0 / 60.0);
        assert!(st.eye.z > EYE_HEIGHT && !st.on_ground);
    }

    #[test]
    fn strafes_to_the_right_of_the_view() {
        let meshes = vec![quad(0.0, 500.0)];
        let mut st = PedState {
            eye: Vec3::new(0.0, 0.0, EYE_HEIGHT),
            on_ground: true,
            ..Default::default()
        };
        let right = PedInput {
            mv: Vec2::new(1.0, 0.0),
            ..Default::default()
        };
        for _ in 0..60 {
            step(&mut st, &right, Vec3::Y, &meshes, 1.0 / 60.0);
        }
        assert!(st.eye.x > 5.0, "{}", st.eye.x);
    }

    #[test]
    fn walls_stop_the_ped() {
        let meshes = vec![quad(0.0, 500.0), wall(20.0)];
        let mut st = PedState {
            eye: Vec3::new(0.0, 0.0, EYE_HEIGHT),
            on_ground: true,
            ..Default::default()
        };
        let walk = PedInput {
            mv: Vec2::new(1.0, 0.0),
            ..Default::default()
        };
        // facing +Y, strafing right = +X, into the wall at x = 20
        for _ in 0..600 {
            step(&mut st, &walk, Vec3::Y, &meshes, 1.0 / 60.0);
        }
        assert!(st.eye.x < 20.0, "went through the wall: {}", st.eye.x);
        assert!(st.eye.x > 18.0, "stopped too early: {}", st.eye.x);
    }

    #[test]
    fn hovers_while_the_ground_is_not_loaded() {
        let mut st = PedState {
            eye: Vec3::new(0.0, 0.0, 50.0),
            ..Default::default()
        };
        for _ in 0..120 {
            step(&mut st, &PedInput::default(), Vec3::Y, &[], 1.0 / 60.0);
        }
        assert_eq!(st.eye.z, 50.0);
    }
}
