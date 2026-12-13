//! Camera for GTA's right handed, Z-up world (X east, Y north, Z up), ported from CodeWalker's
//! `CodeWalker.World.Camera` as driven by `WorldForm` / `ModelForm`.
//!
//! Like CodeWalker, the camera always *orbits* a pivot (CodeWalker's camera "follow entity",
//! [`Camera::target`]) at [`Camera::distance`]. In the world view the distance is small (1 m by
//! default) so it behaves like a free-look camera; zooming with the mouse wheel increases the
//! distance, which also scales the movement speed (`50 m/s * min(distance, 20)`), exactly as
//! in CodeWalker. Rotation and zoom are smoothed towards target values
//! ([`Camera::target_yaw`], [`Camera::target_pitch`], [`Camera::target_distance`]) by
//! [`Camera::update`].
//!
//! Angles: `yaw` is the heading in radians, 0 looks along +Y (north), positive turns left
//! (counter-clockwise seen from above). `pitch` is positive when looking up. (CodeWalker's
//! `CurrentRotation` is `(-yaw, -pitch)`.)
//!
//! Projection is *reverse-Z*: perspective uses an infinite far plane, orthographic and the 2D
//! map view use CodeWalker's ranges, which suits the ~8 km world with `Depth32Float`.

use glam::{Mat4, Vec2, Vec3};

use crate::aabb::{Aabb, Ray};

/// Which tuning a [`Camera`] uses. Both orbit a pivot (CodeWalker has a single camera model);
/// they differ in the movement speed constants, matching `WorldForm` and `ModelForm`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraMode {
    /// Model viewer (`ModelForm`): base speed 2 m/s, speed distance cap 50.
    Orbit,
    /// World view (`WorldForm`): base speed 50 m/s, speed distance cap 20.
    Fly,
}

/// Projection / view mode (CodeWalker's "Camera mode" combo box).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ProjectionMode {
    /// "Perspective" (default).
    #[default]
    Perspective,
    /// "Orthographic": orbit camera with an orthographic projection.
    Orthographic,
    /// "2D Map": top-down orthographic view aligned to the XY plane.
    MapView,
}

impl ProjectionMode {
    /// All modes in CodeWalker's combo box order.
    pub const ALL: [ProjectionMode; 3] = [
        ProjectionMode::Perspective,
        ProjectionMode::Orthographic,
        ProjectionMode::MapView,
    ];

    /// CodeWalker's name ("Perspective", "Orthographic", "2D Map").
    pub fn name(self) -> &'static str {
        match self {
            ProjectionMode::Perspective => "Perspective",
            ProjectionMode::Orthographic => "Orthographic",
            ProjectionMode::MapView => "2D Map",
        }
    }

    /// Parse CodeWalker's name.
    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == s)
    }

    /// True for the orthographic projections (orthographic and 2D map).
    pub fn is_orthographic(self) -> bool {
        !matches!(self, ProjectionMode::Perspective)
    }
}

/// Maximum pitch magnitude (radians); CodeWalker clamps the rotation at ±1.55.
pub const MAX_PITCH: f32 = 1.55;

/// Height of the eye in the 2D map view (CodeWalker: 1000).
pub const MAP_VIEW_HEIGHT: f32 = 1000.0;

/// Values last written by [`Camera::update`] / [`Camera::sync`], used to detect direct writes
/// to the public fields (e.g. `camera.position = p`) and apply them like CodeWalker would.
#[derive(Clone, Copy, Debug, Default)]
struct Synced {
    position: Vec3,
    yaw: f32,
    pitch: f32,
    distance: f32,
}

/// CodeWalker's orbit camera (see the module docs).
#[derive(Clone, Debug)]
pub struct Camera {
    /// Speed tuning (world or model viewer).
    pub mode: CameraMode,
    /// Projection mode.
    pub projection: ProjectionMode,
    /// The pivot the camera orbits (CodeWalker's camera entity position). Keyboard movement
    /// moves this point.
    pub target: Vec3,
    /// Current (smoothed) distance from the pivot.
    pub distance: f32,
    /// Distance the zoom is moving towards (mouse wheel / Z / X change this).
    pub target_distance: f32,
    /// Eye position in world space. Derived by [`Camera::update`]; writing it moves the pivot
    /// along (applied on the next update).
    pub position: Vec3,
    /// Current (smoothed) heading in radians, 0 = +Y.
    pub yaw: f32,
    /// Current (smoothed) elevation in radians, positive = up.
    pub pitch: f32,
    /// Heading the rotation is moving towards.
    pub target_yaw: f32,
    /// Elevation the rotation is moving towards.
    pub target_pitch: f32,
    /// Vertical field of view in radians (CodeWalker default 1.0).
    pub fov_y: f32,
    /// Near clip distance (CodeWalker "Near Clip", default 0.01).
    pub near: f32,
    /// Far clip distance used by the orthographic projection (CodeWalker "Far Clip", default
    /// 100000). The perspective projection uses an infinite far plane.
    pub far: f32,
    /// Current orthographic view height in metres (orthographic and map modes).
    pub ortho_size: f32,
    /// Orthographic size the zoom is moving towards.
    pub ortho_target_size: f32,
    /// Rotation smoothing (CodeWalker "Camera smoothing", default 10; <= 0 disables).
    pub smoothness: f32,
    /// Radians per pixel of mouse movement (CodeWalker "Camera sensitivity", default 0.005).
    pub sensitivity: f32,
    /// Fraction of the remaining zoom distance covered per 60 Hz frame (CodeWalker 0.1).
    pub zoom_speed: f32,
    /// Base movement speed in m/s per metre of distance (CodeWalker: 50 world, 2 models).
    pub move_speed: f32,
    /// Shift multiplier (CodeWalker: 5).
    pub boost_factor: f32,
    /// Ctrl multiplier (CodeWalker: 0.2).
    pub slow_factor: f32,
    /// Movement speed is proportional to `min(target_distance, speed_distance_cap)`
    /// (CodeWalker: 20 world, 50 models).
    pub speed_distance_cap: f32,
    synced: Synced,
}

impl Default for Camera {
    fn default() -> Self {
        Self::orbit(Vec3::ZERO, 10.0)
    }
}

impl Camera {
    fn base(mode: CameraMode, target: Vec3, distance: f32, yaw: f32, pitch: f32) -> Self {
        let pitch = pitch.clamp(-MAX_PITCH, MAX_PITCH);
        let (move_speed, cap) = speed_constants(mode);
        let mut c = Self {
            mode,
            projection: ProjectionMode::Perspective,
            target,
            distance,
            target_distance: distance,
            position: Vec3::ZERO,
            yaw,
            pitch,
            target_yaw: yaw,
            target_pitch: pitch,
            fov_y: 1.0,
            near: 0.01,
            far: 100_000.0,
            ortho_size: 20.0,
            ortho_target_size: 20.0,
            smoothness: 10.0,
            sensitivity: 0.005,
            zoom_speed: 0.1,
            move_speed,
            boost_factor: 5.0,
            slow_factor: 0.2,
            speed_distance_cap: cap,
            synced: Synced::default(),
        };
        c.sync();
        c
    }

    /// Model viewer camera (`ModelForm`): orbits `target` at `distance`, looking east and
    /// slightly down (CodeWalker's rotation `(π/2, 0.2)`).
    pub fn orbit(target: Vec3, distance: f32) -> Self {
        Self::base(
            CameraMode::Orbit,
            target,
            distance,
            -std::f32::consts::FRAC_PI_2,
            -0.2,
        )
    }

    /// World view camera (`WorldForm`) with its pivot at `pivot`: looking north, 1 m distance.
    pub fn world(pivot: Vec3) -> Self {
        Self::base(CameraMode::Fly, pivot, 1.0, 0.0, 0.0)
    }

    /// World view camera with the *eye* at `position` looking along `yaw` / `pitch`.
    pub fn fly(position: Vec3, yaw: f32, pitch: f32) -> Self {
        let pitch = pitch.clamp(-MAX_PITCH, MAX_PITCH);
        Self::base(
            CameraMode::Fly,
            position + direction(yaw, pitch),
            1.0,
            yaw,
            pitch,
        )
    }

    /// Apply direct writes to `position`, `yaw`, `pitch` or `distance` made since the last
    /// update (they become the new targets, applied immediately), then recompute `position`.
    pub fn sync(&mut self) {
        let s = self.synced;
        if self.yaw != s.yaw {
            self.target_yaw = self.yaw;
        }
        if self.pitch != s.pitch {
            self.pitch = self.pitch.clamp(-MAX_PITCH, MAX_PITCH);
            self.target_pitch = self.pitch;
        }
        if self.distance != s.distance {
            self.target_distance = self.distance;
        }
        if self.position != s.position {
            // moved the eye: move the pivot along
            self.target += self.position - s.position;
        }
        self.position = self.compute_eye();
        self.synced = Synced {
            position: self.position,
            yaw: self.yaw,
            pitch: self.pitch,
            distance: self.distance,
        };
    }

    /// Jump the smoothed values to their targets (no animation).
    pub fn snap(&mut self) {
        self.sync();
        self.target_pitch = self.target_pitch.clamp(-MAX_PITCH, MAX_PITCH);
        self.yaw = self.target_yaw;
        self.pitch = self.target_pitch;
        self.distance = self.target_distance;
        self.ortho_size = self.ortho_target_size;
        self.synced.yaw = self.yaw;
        self.synced.pitch = self.pitch;
        self.synced.distance = self.distance;
        self.sync();
    }

    /// Advance the smoothing by `dt` seconds (CodeWalker `Camera.UpdateFollow`). Returns true
    /// while the camera is still moving towards its targets.
    pub fn update(&mut self, dt: f32) -> bool {
        self.sync();
        let dt = dt.clamp(0.0, 0.1);
        self.target_pitch = self.target_pitch.clamp(-MAX_PITCH, MAX_PITCH);
        let sv = if self.smoothness > 0.0 {
            (self.smoothness * dt).min(1.0)
        } else {
            1.0
        };
        self.yaw += (self.target_yaw - self.yaw) * sv;
        self.pitch += (self.target_pitch - self.pitch) * sv;

        self.target_distance = self.target_distance.clamp(0.0001, 11_000.0);
        // CodeWalker moves `ZoomSpeed` of the remaining distance per frame; make it frame
        // rate independent relative to 60 Hz.
        let zk = 1.0 - (1.0 - self.zoom_speed.clamp(0.0, 1.0)).powf(dt * 60.0);
        self.distance += (self.target_distance - self.distance) * zk;

        self.ortho_target_size = self.ortho_target_size.clamp(1.0, 20_000.0);
        if self.projection.is_orthographic() {
            self.ortho_size += (self.ortho_target_size - self.ortho_size) * sv;
        }

        let moving = (self.target_yaw - self.yaw).abs() > 1e-5
            || (self.target_pitch - self.pitch).abs() > 1e-5
            || (self.target_distance - self.distance).abs() > self.target_distance * 1e-4
            || (self.projection.is_orthographic()
                && (self.ortho_target_size - self.ortho_size).abs()
                    > self.ortho_target_size * 1e-4);
        self.synced.yaw = self.yaw;
        self.synced.pitch = self.pitch;
        self.synced.distance = self.distance;
        self.sync();
        moving
    }

    fn compute_eye(&self) -> Vec3 {
        match self.projection {
            ProjectionMode::MapView => Vec3::new(self.target.x, self.target.y, MAP_VIEW_HEIGHT),
            _ => self.target - direction(self.yaw, self.pitch) * self.distance,
        }
    }

    /// Unit view direction.
    pub fn forward(&self) -> Vec3 {
        match self.projection {
            ProjectionMode::MapView => -Vec3::Z,
            _ => direction(self.yaw, self.pitch),
        }
    }

    /// View basis `(forward, right, up)`, all unit length.
    pub fn basis(&self) -> (Vec3, Vec3, Vec3) {
        match self.projection {
            ProjectionMode::MapView => (-Vec3::Z, Vec3::X, Vec3::Y),
            _ => {
                let f = direction(self.yaw, self.pitch);
                let r = f.cross(Vec3::Z).normalize_or(Vec3::X);
                let u = r.cross(f).normalize_or(Vec3::Z);
                (f, r, u)
            }
        }
    }

    /// Unit right vector (horizontal in the 3D modes).
    pub fn right(&self) -> Vec3 {
        self.basis().1
    }

    /// Unit up vector of the camera.
    pub fn up(&self) -> Vec3 {
        self.basis().2
    }

    /// Eye position in world space.
    pub fn eye(&self) -> Vec3 {
        if self.position != self.synced.position {
            // written directly and not yet synced: honour it
            return self.position;
        }
        self.compute_eye()
    }

    /// Switch the speed tuning (keeps the view unchanged).
    pub fn set_mode(&mut self, mode: CameraMode) {
        self.mode = mode;
        let (s, cap) = speed_constants(mode);
        self.move_speed = s;
        self.speed_distance_cap = cap;
    }

    /// Change the projection mode (CodeWalker `SetCameraMode`).
    pub fn set_projection(&mut self, p: ProjectionMode) {
        self.sync();
        self.projection = p;
        self.sync();
    }

    /// Near plane actually used.
    pub fn effective_near(&self) -> f32 {
        self.near.max(1e-5)
    }

    /// World -> view matrix.
    pub fn view(&self) -> Mat4 {
        let (f, _, u) = self.basis();
        Mat4::look_to_rh(self.eye(), f, u)
    }

    /// Reverse-Z projection (wgpu clip space): infinite perspective, or CodeWalker's
    /// orthographic ranges (`far..near`, map view `3000..1`).
    pub fn projection(&self, aspect: f32) -> Mat4 {
        let aspect = aspect.max(1e-4);
        match self.projection {
            ProjectionMode::Perspective => {
                Mat4::perspective_infinite_reverse_rh(self.fov_y, aspect, self.effective_near())
            }
            ProjectionMode::Orthographic | ProjectionMode::MapView => {
                let h = self.ortho_size.max(1e-3) * 0.5;
                let w = h * aspect;
                let (n, f) = if self.projection == ProjectionMode::MapView {
                    (1.0, 3000.0)
                } else {
                    (
                        self.effective_near(),
                        self.far.max(self.effective_near() * 2.0),
                    )
                };
                // near/far swapped: depth 1 at the near plane, 0 at the far plane
                Mat4::orthographic_rh(-w, w, -h, h, f, n)
            }
        }
    }

    /// Combined view-projection.
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view()
    }

    /// Ray through a point given in normalised device coordinates (x right, y up, both -1..1).
    /// The direction is unit length. Orthographic rays start on the near side of the view.
    pub fn ray_ndc(&self, ndc: Vec2, aspect: f32) -> Ray {
        let (f, r, u) = self.basis();
        let eye = self.eye();
        match self.projection {
            ProjectionMode::Perspective => {
                let t = (self.fov_y * 0.5).tan();
                let dir = (f + r * (ndc.x * t * aspect) + u * (ndc.y * t)).normalize();
                Ray { origin: eye, dir }
            }
            _ => {
                let h = self.ortho_size * 0.5;
                Ray {
                    origin: eye + r * (ndc.x * h * aspect) + u * (ndc.y * h),
                    dir: f,
                }
            }
        }
    }

    /// Ray through a pixel. `pos` is relative to the viewport's top-left, `size` is the viewport size.
    pub fn screen_ray(&self, pos: Vec2, size: Vec2) -> Ray {
        let ndc = Vec2::new(pos.x / size.x * 2.0 - 1.0, 1.0 - pos.y / size.y * 2.0);
        self.ray_ndc(ndc, size.x / size.y.max(1.0))
    }

    /// Project a world point to pixel coordinates (top-left origin); `None` if behind the camera.
    pub fn world_to_screen(&self, p: Vec3, size: Vec2) -> Option<Vec2> {
        let clip = self.view_proj(size.x / size.y.max(1.0)) * p.extend(1.0);
        if clip.w <= 0.0 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        if self.projection.is_orthographic() && ndc.z < 0.0 {
            return None;
        }
        Some(Vec2::new(
            (ndc.x * 0.5 + 0.5) * size.x,
            (0.5 - ndc.y * 0.5) * size.y,
        ))
    }

    // ------------------------------------------------------------ CodeWalker controls

    /// Mouse rotation by pixel deltas (CodeWalker `MouseRotate`; dy > 0 = mouse moved down,
    /// which looks down). Apply mouse inversion before calling.
    pub fn mouse_rotate(&mut self, dx: f32, dy: f32) {
        self.sync();
        self.target_yaw -= dx * self.sensitivity;
        self.target_pitch =
            (self.target_pitch - dy * self.sensitivity).clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// Controller rotation (CodeWalker `ControllerRotate`): radians per second times `dt`.
    pub fn controller_rotate(&mut self, x: f32, y: f32, dt: f32) {
        self.sync();
        self.target_yaw -= x * dt;
        self.target_pitch = (self.target_pitch - y * dt).clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// Mouse wheel zoom by notches (CodeWalker `MouseZoom`): each positive step zooms in by
    /// 1/1.1, each negative step out by 1.1. Fractional steps (trackpads) scale smoothly.
    pub fn zoom_steps(&mut self, steps: f32) {
        if steps == 0.0 {
            return;
        }
        self.sync();
        let v = 1.1f32.powf(-steps);
        self.target_distance *= v;
        self.ortho_target_size *= v;
    }

    /// Controller zoom (CodeWalker `ControllerZoom`): `z > 0` zooms in.
    pub fn controller_zoom(&mut self, z: f32) {
        self.sync();
        let v = if z < 0.0 {
            1.0 - z
        } else if z > 0.0 {
            1.0 / (1.0 + z)
        } else {
            1.0
        };
        self.target_distance *= v;
        self.ortho_target_size *= v;
    }

    /// Movement speed in m/s per unit input for the modifier state (Shift ×5, Ctrl ×0.2).
    pub fn speed(&self, shift: bool, ctrl: bool) -> f32 {
        let mut s = self.move_speed;
        if shift {
            s *= self.boost_factor;
        }
        if ctrl {
            s *= self.slow_factor;
        }
        s
    }

    /// Move the pivot by a vector given in view space (x right, y up, z backwards; CodeWalker
    /// `ViewInvQuaternion.Multiply(movevec)`).
    pub fn move_view_space(&mut self, v: Vec3) {
        if v == Vec3::ZERO {
            return;
        }
        self.sync();
        let (f, r, u) = self.basis();
        self.target += r * v.x + u * v.y - f * v.z;
        self.sync();
    }

    /// CodeWalker's free-camera movement (`UpdateControlInputs`). `movevec` is CodeWalker's
    /// keyboard move vector: in the 3D modes x = right, y = up, z = backwards (forward key is
    /// `z = -1`); in the map view x = east, y = north. `speed` is from [`Camera::speed`]
    /// (times any controller boost).
    pub fn control_move(&mut self, movevec: Vec3, speed: f32, dt: f32) {
        if movevec == Vec3::ZERO {
            return;
        }
        let dt = dt.clamp(0.0, 0.1);
        let scale = if self.projection == ProjectionMode::MapView {
            dt * speed * (self.ortho_target_size * 0.01).min(50.0)
        } else {
            dt * speed * self.target_distance.min(self.speed_distance_cap)
        };
        self.move_view_space(movevec * scale);
    }

    /// Map view mouse drag by pixel deltas (content follows the mouse).
    pub fn map_drag(&mut self, dx: f32, dy: f32, viewport_height_px: f32) {
        let s = 1.0 / viewport_height_px.max(1.0);
        let v = Vec3::new(-dx * s * self.ortho_size, dy * s * self.ortho_size, 0.0);
        self.move_view_space(v);
    }

    /// Move the pivot to `p` (CodeWalker `GoToPosition`).
    pub fn go_to(&mut self, p: Vec3) {
        self.sync();
        self.target = p;
        self.sync();
    }

    /// Move the pivot to `p` and zoom out to `max(extent, 1)` (CodeWalker
    /// `GoToPosition(p, bound)`, `extent` = length of the bounds size).
    pub fn go_to_bounds(&mut self, p: Vec3, extent: f32) {
        self.go_to(p);
        self.target_distance = if extent > 1.0 { extent } else { 1.0 };
    }

    // ------------------------------------------------------------ legacy helpers

    /// Rotate immediately by radians (no smoothing).
    pub fn rotate(&mut self, d_yaw: f32, d_pitch: f32) {
        self.sync();
        self.target_yaw += d_yaw;
        self.target_pitch = (self.target_pitch + d_pitch).clamp(-MAX_PITCH, MAX_PITCH);
        self.yaw = self.target_yaw;
        self.pitch = self.target_pitch;
        self.synced.yaw = self.yaw;
        self.synced.pitch = self.pitch;
        self.sync();
    }

    /// Immediate multiplicative zoom. `amount` > 0 zooms in.
    pub fn zoom(&mut self, amount: f32) {
        self.sync();
        let k = (1.0 - amount).clamp(0.05, 20.0);
        self.target_distance = (self.target_distance * k).clamp(0.0001, 11_000.0);
        self.distance = self.target_distance;
        self.ortho_target_size = (self.ortho_target_size * k).clamp(1.0, 20_000.0);
        self.ortho_size = self.ortho_target_size;
        self.synced.distance = self.distance;
        self.sync();
    }

    /// Scale the base movement speed (`steps` of 1.0 = +15%).
    pub fn scale_speed(&mut self, steps: f32) {
        self.move_speed = (self.move_speed * 1.15f32.powf(steps)).clamp(0.01, 50_000.0);
    }

    /// Pan the pivot in the screen plane by pixel deltas.
    pub fn pan(&mut self, dx_pixels: f32, dy_pixels: f32, viewport_height: f32) {
        let world_per_px = if self.projection.is_orthographic() {
            self.ortho_size / viewport_height.max(1.0)
        } else {
            2.0 * (self.fov_y * 0.5).tan() * self.distance / viewport_height.max(1.0)
        };
        self.move_view_space(Vec3::new(-dx_pixels, dy_pixels, 0.0) * world_per_px);
    }

    /// Move by `local` = (right, forward, up-world) in -1..1 at `move_speed` m/s
    /// (`boost` = Shift). Forward follows the view direction.
    pub fn fly_move(&mut self, local: Vec3, dt: f32, boost: bool) {
        if local == Vec3::ZERO {
            return;
        }
        self.sync();
        let speed = self.speed(boost, false);
        let (f, r, _) = self.basis();
        self.target += (r * local.x + f * local.y + Vec3::Z * local.z) * speed * dt;
        self.sync();
    }

    /// Frame the box (CodeWalker `MoveCameraToView`: pivot at the centre, distance =
    /// radius × 1.6, no animation).
    pub fn frame_aabb(&mut self, b: &Aabb) {
        if !b.is_valid() {
            return;
        }
        let r = b.radius().max(0.01);
        self.sync();
        self.target = b.center();
        self.target_distance = r * 1.6;
        self.distance = self.target_distance;
        self.ortho_target_size = (r * 2.5).clamp(1.0, 20_000.0);
        self.ortho_size = self.ortho_target_size;
        self.synced.distance = self.distance;
        self.sync();
    }
}

fn speed_constants(mode: CameraMode) -> (f32, f32) {
    match mode {
        CameraMode::Orbit => (2.0, 50.0),
        CameraMode::Fly => (50.0, 20.0),
    }
}

/// Unit direction for yaw/pitch (0,0 = +Y).
pub fn direction(yaw: f32, pitch: f32) -> Vec3 {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    Vec3::new(-sy * cp, cy * cp, sp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-3
    }

    #[test]
    fn direction_conventions() {
        assert!(close(direction(0.0, 0.0), Vec3::Y));
        assert!(close(direction(std::f32::consts::FRAC_PI_2, 0.0), -Vec3::X));
        assert!(close(direction(0.0, std::f32::consts::FRAC_PI_2), Vec3::Z));
    }

    #[test]
    fn world_default_matches_codewalker() {
        // CodeWalker: camEntity at StartPosition, rotation 0, distance 1 -> eye 1 m south
        let c = Camera::world(Vec3::new(0.0, 0.0, 100.0));
        assert!(close(c.forward(), Vec3::Y));
        assert!(close(c.eye(), Vec3::new(0.0, -1.0, 100.0)));
        assert!(close(c.position, c.eye()));
    }

    #[test]
    fn model_default_looks_east() {
        let c = Camera::orbit(Vec3::ZERO, 2.0);
        let f = c.forward();
        assert!(f.x > 0.9 && f.z < 0.0);
    }

    #[test]
    fn orbit_eye_looks_at_target() {
        let c = Camera::orbit(Vec3::new(100.0, 200.0, 30.0), 25.0);
        assert!(((c.eye() - c.target).length() - 25.0).abs() < 1e-3);
        assert!(close(c.eye() + c.forward() * 25.0, c.target));
    }

    #[test]
    fn view_matrix_maps_target_to_negative_z() {
        let c = Camera::orbit(Vec3::new(5.0, 6.0, 7.0), 12.0);
        let p = c.view().transform_point3(c.target);
        assert!(p.x.abs() < 1e-3 && p.y.abs() < 1e-3);
        assert!((p.z + 12.0).abs() < 1e-3);
    }

    #[test]
    fn reverse_z_depth_near_is_one_far_goes_to_zero() {
        let c = Camera::fly(Vec3::ZERO, 0.0, 0.0);
        let vp = c.view_proj(1.0);
        let near = vp * Vec3::new(0.0, c.effective_near(), 0.0).extend(1.0);
        assert!((near.z / near.w - 1.0).abs() < 1e-3);
        let far = vp * Vec3::new(0.0, 8000.0, 0.0).extend(1.0);
        let d = far.z / far.w;
        assert!(d > 0.0 && d < 1e-4);
        let mid = vp * Vec3::new(0.0, 100.0, 0.0).extend(1.0);
        assert!(mid.z / mid.w > d);
    }

    #[test]
    fn orthographic_is_reverse_z() {
        let mut c = Camera::fly(Vec3::ZERO, 0.0, 0.0);
        c.set_projection(ProjectionMode::Orthographic);
        let vp = c.view_proj(1.0);
        let n = vp * Vec3::new(0.0, 0.02, 0.0).extend(1.0);
        let f = vp * Vec3::new(0.0, 50_000.0, 0.0).extend(1.0);
        assert!(n.z / n.w > 0.99);
        assert!(f.z / f.w > 0.0 && f.z / f.w < 0.6);
    }

    #[test]
    fn map_view_looks_down_from_1000() {
        let mut c = Camera::world(Vec3::new(10.0, 20.0, 30.0));
        c.set_projection(ProjectionMode::MapView);
        assert!(close(c.eye(), Vec3::new(10.0, 20.0, 1000.0)));
        assert!(close(c.forward(), -Vec3::Z));
        let size = Vec2::new(800.0, 600.0);
        // ground point at the pivot is in the screen centre
        let s = c.world_to_screen(Vec3::new(10.0, 20.0, 0.0), size).unwrap();
        assert!((s - size * 0.5).length() < 0.01);
        // north is up on screen, east is right
        let n = c.world_to_screen(Vec3::new(10.0, 25.0, 0.0), size).unwrap();
        assert!(n.y < s.y);
        let e = c.world_to_screen(Vec3::new(15.0, 20.0, 0.0), size).unwrap();
        assert!(e.x > s.x);
        // the ray through a pixel goes straight down through the projected point
        let r = c.screen_ray(e, size);
        assert!(close(r.dir, -Vec3::Z));
        assert!((r.origin.x - 15.0).abs() < 0.01 && (r.origin.y - 20.0).abs() < 0.01);
    }

    #[test]
    fn centre_ray_is_forward() {
        let c = Camera::fly(Vec3::new(1.0, 2.0, 3.0), 0.7, -0.3);
        let r = c.screen_ray(Vec2::new(400.0, 300.0), Vec2::new(800.0, 600.0));
        assert!(close(r.dir, c.forward()));
        assert!(close(r.origin, c.position));
        assert!(close(c.position, Vec3::new(1.0, 2.0, 3.0)));
    }

    #[test]
    fn ray_corner_matches_projection() {
        let mut c = Camera::fly(Vec3::new(10.0, -5.0, 20.0), 0.4, -0.2);
        let size = Vec2::new(800.0, 600.0);
        for proj in ProjectionMode::ALL {
            c.set_projection(proj);
            for px in [
                Vec2::new(0.0, 0.0),
                Vec2::new(800.0, 600.0),
                Vec2::new(123.0, 456.0),
            ] {
                let ray = c.screen_ray(px, size);
                let p = ray.at(50.0);
                let back = c.world_to_screen(p, size).unwrap();
                assert!((back - px).length() < 0.05, "{proj:?} {px:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn ray_hits_box_in_front_of_screen_centre() {
        let c = Camera::fly(Vec3::new(0.0, -20.0, 0.0), 0.0, 0.0);
        let b = Aabb::new(Vec3::splat(-1.0), Vec3::splat(1.0));
        let r = c.screen_ray(Vec2::new(400.0, 300.0), Vec2::new(800.0, 600.0));
        let t = b.ray_intersect(&r).unwrap();
        assert!((t - 19.0).abs() < 1e-3);
    }

    #[test]
    fn codewalker_move_speed() {
        // forward key for 0.5 s at distance 1: 50 m/s * 1 * 0.5 = 25 m
        let mut c = Camera::world(Vec3::ZERO);
        let s = c.speed(false, false);
        c.control_move(Vec3::new(0.0, 0.0, -1.0), s, 0.05);
        assert!(close(c.target, Vec3::new(0.0, 2.5, 0.0)));
        // shift = x5, ctrl = x0.2
        assert_eq!(c.speed(true, false), 250.0);
        assert_eq!(c.speed(false, true), 10.0);
        // speed scales with the zoom distance, capped at 20
        c.target_distance = 100.0;
        c.target = Vec3::ZERO;
        c.control_move(Vec3::new(1.0, 0.0, 0.0), 50.0, 0.01);
        assert!(close(c.target, Vec3::new(10.0, 0.0, 0.0)));
        // up follows the camera up vector
        let mut c = Camera::world(Vec3::ZERO);
        c.control_move(Vec3::new(0.0, 1.0, 0.0), 50.0, 0.02);
        assert!(close(c.target, Vec3::new(0.0, 0.0, 1.0)));
    }

    #[test]
    fn mouse_rotate_and_smoothing() {
        let mut c = Camera::world(Vec3::ZERO);
        // drag right 100 px: target yaw turns right by 0.5 rad
        c.mouse_rotate(100.0, 0.0);
        assert!((c.target_yaw + 0.5).abs() < 1e-6);
        assert_eq!(c.yaw, 0.0);
        c.update(0.05); // sv = 0.5
        assert!((c.yaw + 0.25).abs() < 1e-5);
        for _ in 0..100 {
            c.update(0.05);
        }
        assert!((c.yaw + 0.5).abs() < 1e-4);
        assert!(c.forward().x > 0.4); // looking north-east
        // drag down looks down; pitch is clamped at 1.55
        c.mouse_rotate(0.0, 10_000.0);
        assert!((c.target_pitch + MAX_PITCH).abs() < 1e-6);
    }

    #[test]
    fn zoom_matches_codewalker_and_is_frame_rate_independent() {
        let mut a = Camera::world(Vec3::ZERO);
        a.zoom_steps(-1.0); // one notch towards the user: zoom out x1.1
        assert!((a.target_distance - 1.1).abs() < 1e-5);
        a.zoom_steps(2.0);
        assert!((a.target_distance - 1.1 / 1.21).abs() < 1e-5);
        let mut b = a.clone();
        for _ in 0..60 {
            a.update(1.0 / 60.0);
        }
        for _ in 0..30 {
            b.update(1.0 / 30.0);
        }
        assert!((a.distance - b.distance).abs() < 1e-4);
        // per 60 Hz frame CodeWalker moves 10% of the way
        let mut c = Camera::world(Vec3::ZERO);
        c.target_distance = 2.0;
        c.update(1.0 / 60.0);
        assert!((c.distance - 1.1).abs() < 1e-4);
    }

    #[test]
    fn direct_position_write_moves_pivot() {
        let mut c = Camera::world(Vec3::ZERO);
        c.position = Vec3::new(100.0, 0.0, 0.0);
        assert!(close(c.eye(), Vec3::new(100.0, 0.0, 0.0)));
        c.update(0.016);
        assert!(close(c.eye(), Vec3::new(100.0, 0.0, 0.0)));
        assert!(close(c.target, Vec3::new(100.0, 1.0, 0.0)));
        c.yaw = 1.0;
        c.update(0.016);
        assert_eq!(c.target_yaw, 1.0);
    }

    #[test]
    fn map_drag_follows_mouse() {
        let mut c = Camera::world(Vec3::ZERO);
        c.set_projection(ProjectionMode::MapView);
        c.ortho_size = 100.0;
        c.map_drag(50.0, 0.0, 100.0); // drag right half a screen height
        assert!(close(c.target, Vec3::new(-50.0, 0.0, 0.0)));
        c.map_drag(0.0, 10.0, 100.0); // drag down -> view moves north
        assert!(close(c.target, Vec3::new(-50.0, 10.0, 0.0)));
    }

    #[test]
    fn pitch_is_clamped() {
        let mut c = Camera::default();
        c.rotate(0.0, 100.0);
        assert!(c.pitch <= MAX_PITCH + 1e-6);
        c.rotate(0.0, -200.0);
        assert!(c.pitch >= -MAX_PITCH - 1e-6);
    }

    #[test]
    fn mode_switch_keeps_view() {
        let mut c = Camera::orbit(Vec3::new(3.0, 4.0, 5.0), 17.0);
        let eye = c.eye();
        c.set_mode(CameraMode::Fly);
        assert!(close(c.eye(), eye));
        assert_eq!(c.move_speed, 50.0);
    }

    #[test]
    fn frame_aabb_fits_sphere() {
        let mut c = Camera::default();
        let b = Aabb::new(Vec3::new(-2.0, -2.0, 0.0), Vec3::new(2.0, 2.0, 4.0));
        c.frame_aabb(&b);
        assert!(close(c.target, b.center()));
        assert!(c.distance > b.radius());
    }

    #[test]
    fn up_is_perpendicular() {
        let c = Camera::fly(Vec3::ZERO, 1.0, 0.5);
        assert!(c.up().dot(c.forward()).abs() < 1e-5);
        assert!(c.right().dot(c.forward()).abs() < 1e-5);
        assert!(c.up().z > 0.0);
    }
}
