//! The transform widget (port of `CodeWalker/World/Widget.cs`): position arrows and planes,
//! rotation rings, scale handles, with CodeWalker's hit testing, drag maths, angle snapping and
//! object/world space.
//!
//! The maths is independent of the renderer: [`TransformWidget::update`] takes the mouse ray and
//! returns the changes; [`TransformWidget::draw`] adds the geometry to the scene's widget overlay.

use cw_render::{Ray, Scene, WidgetOverlay, WidgetVertex};
use glam::{Quat, Vec2, Vec3};

/// Widget mode (`WidgetMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WidgetMode {
    /// No manipulation, only the axes are shown.
    #[default]
    Default,
    /// Move.
    Position,
    /// Rotate.
    Rotation,
    /// Scale.
    Scale,
}

/// Axis flags (`WidgetAxis`): X = 1, Y = 2, Z = 4, combinations by OR.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WidgetAxis(pub u8);

impl WidgetAxis {
    /// No axis.
    pub const NONE: Self = Self(0);
    /// X.
    pub const X: Self = Self(1);
    /// Y.
    pub const Y: Self = Self(2);
    /// Z.
    pub const Z: Self = Self(4);
    /// X and Y.
    pub const XY: Self = Self(3);
    /// X and Z.
    pub const XZ: Self = Self(5);
    /// Y and Z.
    pub const YZ: Self = Self(6);
    /// All axes.
    pub const XYZ: Self = Self(7);

    /// True when any flag of `o` is set.
    pub fn any(self, o: Self) -> bool {
        self.0 & o.0 != 0
    }
}

impl std::ops::BitOr for WidgetAxis {
    type Output = Self;
    fn bitor(self, o: Self) -> Self {
        Self(self.0 | o.0)
    }
}

/// What the widget needs to know about the view for one update.
#[derive(Clone, Copy, Debug)]
pub struct WidgetView {
    /// Camera position.
    pub cam_pos: Vec3,
    /// Mouse ray in world space.
    pub ray: Ray,
    /// Viewport height in pixels.
    pub height_px: f32,
    /// Orthographic view height in world units (map / ortho cameras), `None` for perspective.
    pub ortho_size: Option<f32>,
}

impl WidgetView {
    /// `Widget.GetWorldSize`: world size of `px` pixels at distance `dist`.
    pub fn world_size(&self, px: f32, dist: f32) -> f32 {
        let ss = px / self.height_px.max(1.0);
        match self.ortho_size {
            Some(o) => ss * o,
            None => ss * dist,
        }
    }
}

/// A change made by dragging.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WidgetChange {
    /// New world position.
    Position {
        /// New position.
        new: Vec3,
        /// Position before this update.
        old: Vec3,
    },
    /// New rotation.
    Rotation {
        /// New rotation.
        new: Quat,
        /// Rotation before this update.
        old: Quat,
    },
    /// New scale.
    Scale {
        /// New scale.
        new: Vec3,
        /// Scale before this update.
        old: Vec3,
    },
}

// ------------------------------------------------------------------------- helpers

/// Intersection of a ray (origin relative to the same origin as `plane_point`) with the plane
/// through `plane_point` spanned by `ax1`, `ax2` (`Widget.GetAxisRayHit`).
fn axis_ray_hit(ax1: Vec3, ax2: Vec3, plane_point: Vec3, origin: Vec3, dir: Vec3) -> Option<Vec3> {
    let pn = ax1.cross(ax2);
    let den = pn.dot(dir);
    if den.abs() < 1e-7 {
        return None;
    }
    let t = pn.dot(plane_point - origin) / den;
    if t < -1e-5 {
        return None;
    }
    Some(origin + dir * t.max(0.0))
}

/// Ray / box slab test, returns the entry distance (0 when the origin is inside).
fn ray_box(origin: Vec3, dir: Vec3, bmin: Vec3, bmax: Vec3) -> Option<f32> {
    let (bmin, bmax) = (bmin.min(bmax), bmin.max(bmax));
    let mut tmin = 0.0f32;
    let mut tmax = f32::MAX;
    for i in 0..3 {
        let (o, d) = (origin[i], dir[i]);
        if d.abs() < 1e-9 {
            if o < bmin[i] || o > bmax[i] {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let (mut t1, mut t2) = ((bmin[i] - o) * inv, (bmax[i] - o) * inv);
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return None;
            }
        }
    }
    Some(tmin)
}

const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];
const SIDES1: [Vec3; 3] = [Vec3::Y, Vec3::Z, Vec3::X];
const SIDES2: [Vec3; 3] = [Vec3::Z, Vec3::X, Vec3::Y];

/// The two axes of the plane facing the camera (`ax1`, `ax2` of the outer rotation ring), from the
/// normalised direction to the widget. CodeWalker crosses the direction with Y or Z, whichever the
/// direction is closer to; when that is exactly parallel (zero vector, NaN in C#) the other one is used.
fn view_plane_axes(sdir: Vec3) -> (Vec3, Vec3) {
    let ad1 = sdir.dot(Vec3::Y).abs();
    let ad2 = sdir.dot(Vec3::Z).abs();
    let (a, b) = if ad1 > ad2 {
        (Vec3::Y, Vec3::Z)
    } else {
        (Vec3::Z, Vec3::Y)
    };
    let mut c = sdir.cross(a);
    if c.length_squared() < 1e-10 {
        c = sdir.cross(b);
    }
    let ax1 = c.normalize_or_zero();
    let ax2 = sdir.cross(ax1).normalize_or_zero();
    (ax1, ax2)
}

fn axis_index(a: WidgetAxis) -> usize {
    match a {
        WidgetAxis::Y => 1,
        WidgetAxis::Z => 2,
        _ => 0,
    }
}

fn axis_bit(i: usize) -> WidgetAxis {
    WidgetAxis(1 << i)
}

/// Directions for dragging along `axis` (`DraggedAxisDir`, `DraggedAxisSideDir`) given the
/// normalised camera-relative direction `cdir` in widget space.
fn drag_axes(axis: WidgetAxis, cdir: Vec3) -> (Vec3, Vec3) {
    let mut dir = AXES[0];
    let mut side = AXES[1];
    match axis {
        WidgetAxis::XZ => side = AXES[2],
        WidgetAxis::YZ => {
            dir = AXES[1];
            side = AXES[2];
        }
        WidgetAxis::Y => dir = AXES[1],
        WidgetAxis::Z => dir = AXES[2],
        _ => {}
    }
    if matches!(axis, WidgetAxis::X | WidgetAxis::Y | WidgetAxis::Z) {
        // the second axis that is most perpendicular to the view
        let cur = axis_index(axis);
        let mut minax = 0;
        let mut mindp = f32::MAX;
        for (i, ax) in AXES.iter().enumerate() {
            if i != cur {
                let dp = cdir.dot(*ax).abs();
                if dp < mindp {
                    mindp = dp;
                    minax = i;
                }
            }
        }
        side = AXES[minax];
    }
    if axis == WidgetAxis::XYZ {
        // all axes: move in the screen plane
        let ad1 = cdir.dot(Vec3::Y).abs();
        let ad2 = cdir.dot(Vec3::Z).abs();
        let (a, b) = if ad1 > ad2 {
            (Vec3::Y, Vec3::Z)
        } else {
            (Vec3::Z, Vec3::Y)
        };
        // as CodeWalker, but avoid the zero vector when the view is exactly along that axis
        // (the drag plane is the screen plane either way)
        let c = cdir.cross(a);
        dir = if c.length_squared() > 1e-10 {
            c
        } else {
            cdir.cross(b)
        }
        .normalize_or_zero();
        side = cdir.cross(dir).normalize_or_zero();
    }
    (dir, side)
}

// ------------------------------------------------------------------------- position

/// Position widget state (`PositionWidget`).
#[derive(Clone, Debug)]
pub struct PositionWidget {
    /// Axis under the mouse.
    pub moused_axis: WidgetAxis,
    /// Axis being dragged.
    pub dragged_axis: WidgetAxis,
    dragged_dir: Vec3,
    dragged_side: Vec3,
    drag_start_position: Vec3,
    drag_start_vec: Vec3,
    /// Set by the caller on mouse down while `moused_axis` is set; cleared on release.
    pub is_dragging: bool,
    was_dragging: bool,
    /// Size in pixels.
    pub size: f32,
}

impl Default for PositionWidget {
    fn default() -> Self {
        Self {
            moused_axis: WidgetAxis::NONE,
            dragged_axis: WidgetAxis::NONE,
            dragged_dir: Vec3::X,
            dragged_side: Vec3::Y,
            drag_start_position: Vec3::ZERO,
            drag_start_vec: Vec3::ZERO,
            is_dragging: false,
            was_dragging: false,
            size: 90.0,
        }
    }
}

impl PositionWidget {
    fn update(
        &mut self,
        view: &WidgetView,
        position: &mut Vec3,
        rotation: Quat,
        object_space: bool,
    ) -> Option<Vec3> {
        let ori = if object_space {
            rotation
        } else {
            Quat::IDENTITY
        };
        let iori = ori.inverse();
        let camrel = iori * (*position - view.cam_pos);
        let cdir = camrel.normalize_or_zero();
        let ro = iori * (view.ray.origin - view.cam_pos);
        let rd = iori * view.ray.dir;

        let dist = camrel.length();
        let size = view.world_size(self.size, dist);
        let axhitrad = 0.07 * size;
        let axhitstart = 0.2 * size;
        let axhitend = 1.33 * size;
        let sidehitend = 0.5 * size;
        let sidehitstart = 0.25 * size;
        let allhitrad = 0.07 * size;

        let mut hitd = f32::MAX;
        let mut hitax = WidgetAxis::NONE;
        for i in 0..3 {
            let ax = axis_bit(i);
            let s = SIDES1[i] * axhitrad + SIDES2[i] * axhitrad;
            let bmin = camrel - s + AXES[i] * axhitstart;
            let bmax = camrel + s + AXES[i] * axhitend;
            if let Some(d) = ray_box(ro, rd, bmin, bmax)
                && d < hitd
            {
                hitd = d;
                hitax = ax;
            }
            #[allow(clippy::needless_range_loop)] // index is the axis id
            for n in (i + 1)..3 {
                let ax2 = axis_bit(n);
                let bmax = camrel + AXES[i] * sidehitend + AXES[n] * sidehitend;
                let bmax2 = camrel + AXES[i] * sidehitstart + AXES[n] * sidehitstart;
                if let Some(d) = ray_box(ro, rd, camrel, bmax)
                    && ray_box(ro, rd, camrel, bmax2).is_none()
                    && d < hitd
                {
                    hitd = d;
                    hitax = ax | ax2;
                }
            }
        }
        let ss = Vec3::ONE * allhitrad;
        if let Some(d) = ray_box(ro, rd, camrel - ss, camrel + ss)
            && d < hitd
        {
            hitax = WidgetAxis::XYZ;
        }
        // while dragging keep the dragged axis highlighted
        if !self.is_dragging || !self.was_dragging {
            self.moused_axis = hitax;
        }

        let mut result = None;
        if self.is_dragging && !self.was_dragging {
            self.dragged_axis = self.moused_axis;
            self.drag_start_position = *position;
            let (d, s) = drag_axes(self.dragged_axis, cdir);
            self.dragged_dir = d;
            self.dragged_side = s;
            match axis_ray_hit(d, s, camrel, ro, rd) {
                Some(v) if self.moused_axis != WidgetAxis::NONE => self.drag_start_vec = v,
                _ => self.is_dragging = false,
            }
        } else if self.is_dragging
            && let Some(newvec) = axis_ray_hit(self.dragged_dir, self.dragged_side, camrel, ro, rd)
        {
            let mut diff = newvec - self.drag_start_vec;
            match self.dragged_axis {
                WidgetAxis::X => {
                    diff.y = 0.0;
                    diff.z = 0.0;
                }
                WidgetAxis::Y => {
                    diff.x = 0.0;
                    diff.z = 0.0;
                }
                WidgetAxis::Z => {
                    diff.x = 0.0;
                    diff.y = 0.0;
                }
                _ => {}
            }
            if object_space {
                diff = ori * diff;
            }
            if diff.length() < 10000.0 {
                let old = *position;
                *position = self.drag_start_position + diff;
                if *position != old {
                    result = Some(old);
                }
            }
        }
        self.was_dragging = self.is_dragging;
        result
    }
}

// ------------------------------------------------------------------------- rotation

/// Rotation widget state (`RotationWidget`).
#[derive(Clone, Debug)]
pub struct RotationWidget {
    /// Axis under the mouse.
    pub moused_axis: WidgetAxis,
    /// Axis being dragged.
    pub dragged_axis: WidgetAxis,
    dragged_dir: Vec3,
    dragged_side1: Vec3,
    dragged_side2: Vec3,
    drag_start_rotation: Quat,
    drag_start_vec: Vec3,
    /// Set by the caller on mouse down while `moused_axis` is set.
    pub is_dragging: bool,
    was_dragging: bool,
    /// Size in pixels.
    pub size: f32,
    /// Axes that can be rotated.
    pub enable_axes: WidgetAxis,
    /// Snap angle in degrees (0 disables).
    pub snap_angle_degrees: f32,
}

impl Default for RotationWidget {
    fn default() -> Self {
        Self {
            moused_axis: WidgetAxis::NONE,
            dragged_axis: WidgetAxis::NONE,
            dragged_dir: Vec3::X,
            dragged_side1: Vec3::Y,
            dragged_side2: Vec3::Z,
            drag_start_rotation: Quat::IDENTITY,
            drag_start_vec: Vec3::ZERO,
            is_dragging: false,
            was_dragging: false,
            size: 100.0,
            enable_axes: WidgetAxis::XYZ,
            snap_angle_degrees: 5.0,
        }
    }
}

fn angle_on_axes(v: Vec3, ax1: Vec3, ax2: Vec3) -> f32 {
    v.dot(ax2).atan2(v.dot(ax1))
}

/// `RotationWidget.SnapAngle`: round an angle to the nearest multiple of the snap angle.
pub fn snap_angle(a: f32, snap_degrees: f32) -> f32 {
    if snap_degrees <= 0.0 {
        return a;
    }
    let snaprad = snap_degrees * 0.017_453_292;
    let ahalf = a + snaprad * 0.5;
    // C# `%` and Rust `%` on floats are both the truncating remainder, so negative angles snap
    // exactly like CodeWalker (towards zero)
    let md = ahalf % snaprad;
    ahalf - md
}

impl RotationWidget {
    fn update(
        &mut self,
        view: &WidgetView,
        position: Vec3,
        rotation: &mut Quat,
        object_space: bool,
    ) -> Option<Quat> {
        let ori = if object_space {
            *rotation
        } else {
            Quat::IDENTITY
        };
        let axes = [ori * Vec3::X, ori * Vec3::Y, ori * Vec3::Z];
        let sides1 = [axes[1], axes[2], axes[0]];
        let sides2 = [axes[2], axes[0], axes[1]];
        let camrel = position - view.cam_pos;
        let ro = view.ray.origin - view.cam_pos;
        let rd = view.ray.dir;
        let dist = camrel.length();
        let size = view.world_size(self.size, dist);
        let ocircsize = 1.0 * size;
        let icircsize = 0.75 * size;
        let icircthick = 0.2 * size;
        let ocircthick = 0.13 * size;
        let icirchiti = icircsize - icircthick;
        let icirchito = icircsize + icircthick;
        let ocirchiti = ocircsize - ocircthick;
        let ocirchito = ocircsize + ocircthick;

        let cullvalue = -0.18;
        let mut hitd = f32::MAX;
        let mut hitax = WidgetAxis::NONE;
        let mut hitaxd = Vec3::X;
        let mut hitax1 = Vec3::Y;
        let mut hitax2 = Vec3::Z;
        for i in 0..3 {
            let ax = axis_bit(i);
            if !self.enable_axes.any(ax) {
                continue;
            }
            let (s1, s2) = (sides1[i], sides2[i]);
            if let Some(hitp) = axis_ray_hit(s1, s2, camrel, ro, rd) {
                let hitdist = hitp.length();
                let hitreld = (camrel.length() - hitdist) / size.max(1e-6);
                if hitreld < cullvalue {
                    continue;
                }
                let hitrad = (hitp - camrel).length();
                if hitrad > icirchiti && hitrad < icirchito && hitdist < hitd {
                    hitd = hitdist;
                    hitax = ax;
                    hitax1 = s1;
                    hitax2 = s2;
                    hitaxd = axes[i];
                }
            }
        }
        if hitax == WidgetAxis::NONE && self.enable_axes == WidgetAxis::XYZ {
            let sdir = camrel.normalize_or_zero();
            let (ax1, ax2) = view_plane_axes(sdir);
            if let Some(hitp) = axis_ray_hit(ax1, ax2, camrel, ro, rd) {
                let hitrad = (hitp - camrel).length();
                if hitrad > ocirchiti && hitrad < ocirchito {
                    hitax = WidgetAxis::XYZ;
                    hitax1 = ax1;
                    hitax2 = ax2;
                    hitaxd = sdir;
                }
            }
        }
        if !self.is_dragging || !self.was_dragging {
            self.moused_axis = hitax;
        }

        let mut result = None;
        if self.is_dragging && !self.was_dragging {
            self.dragged_axis = self.moused_axis;
            self.drag_start_rotation = *rotation;
            self.dragged_dir = hitaxd;
            self.dragged_side1 = hitax1;
            self.dragged_side2 = hitax2;
            match axis_ray_hit(hitax1, hitax2, camrel, ro, rd) {
                Some(v) if self.moused_axis != WidgetAxis::NONE => self.drag_start_vec = v,
                _ => self.is_dragging = false,
            }
        } else if self.is_dragging
            && let Some(newvec) =
                axis_ray_hit(self.dragged_side1, self.dragged_side2, camrel, ro, rd)
            && (newvec - self.drag_start_vec).length() < 10000.0
        {
            let nv = (newvec - camrel).normalize_or_zero();
            let ov = (self.drag_start_vec - camrel).normalize_or_zero();
            let na = angle_on_axes(nv, self.dragged_side1, self.dragged_side2);
            let oa = angle_on_axes(ov, self.dragged_side1, self.dragged_side2);
            let a = snap_angle(na - oa, self.snap_angle_degrees);
            let rot = Quat::from_axis_angle(self.dragged_dir.normalize_or(Vec3::X), a);
            let old = *rotation;
            *rotation = (rot * self.drag_start_rotation).normalize();
            if *rotation != old {
                result = Some(old);
            }
        }
        self.was_dragging = self.is_dragging;
        result
    }
}

// ------------------------------------------------------------------------- scale

/// Scale widget state (`ScaleWidget`).
#[derive(Clone, Debug)]
pub struct ScaleWidget {
    /// Axis under the mouse.
    pub moused_axis: WidgetAxis,
    /// Axis being dragged.
    pub dragged_axis: WidgetAxis,
    dragged_dir: Vec3,
    dragged_side: Vec3,
    drag_start_scale: Vec3,
    drag_start_vec: Vec3,
    /// Set by the caller on mouse down while `moused_axis` is set.
    pub is_dragging: bool,
    was_dragging: bool,
    /// X and Y scale together (entities have one XY scale), like CodeWalker's default.
    pub lock_xy: bool,
    /// Size in pixels.
    pub size: f32,
}

impl Default for ScaleWidget {
    fn default() -> Self {
        Self {
            moused_axis: WidgetAxis::NONE,
            dragged_axis: WidgetAxis::NONE,
            dragged_dir: Vec3::X,
            dragged_side: Vec3::Y,
            drag_start_scale: Vec3::ONE,
            drag_start_vec: Vec3::ZERO,
            is_dragging: false,
            was_dragging: false,
            lock_xy: true,
            size: 90.0,
        }
    }
}

impl ScaleWidget {
    fn update(
        &mut self,
        view: &WidgetView,
        position: Vec3,
        rotation: Quat,
        scale: &mut Vec3,
    ) -> Option<Vec3> {
        let ori = rotation;
        let iori = ori.inverse();
        let camrel = iori * (position - view.cam_pos);
        let cdir = camrel.normalize_or_zero();
        let ro = iori * (view.ray.origin - view.cam_pos);
        let rd = iori * view.ray.dir;
        let dist = camrel.length();
        let size = view.world_size(self.size, dist);
        let axhitrad = 0.09 * size;
        let axhitstart = 0.4 * size;
        let axhitend = 1.33 * size;
        let innertri = 0.7 * size;
        let outertri = 1.0 * size;

        let mut hitd = f32::MAX;
        let mut hitax = WidgetAxis::NONE;
        for i in 0..3 {
            let ax = axis_bit(i);
            let s = SIDES1[i] * axhitrad + SIDES2[i] * axhitrad;
            let bmin = camrel - s + AXES[i] * axhitstart;
            let bmax = camrel + s + AXES[i] * axhitend;
            if let Some(d) = ray_box(ro, rd, bmin, bmax)
                && d < hitd
            {
                hitd = d;
                hitax = ax;
            }
            let (s1, s2) = (AXES[i], SIDES1[i]);
            if let Some(hitp) = axis_ray_hit(s1, s2, camrel, ro, rd) {
                let hitpl = hitp.length();
                if hitpl > hitd {
                    continue;
                }
                let hitrel = hitp - camrel;
                let d1 = hitrel.dot(s1);
                let d2 = hitrel.dot(s2);
                if d1 > 0.0 && d2 > 0.0 {
                    if d1 < innertri && d2 < innertri && d1 + d2 < innertri {
                        hitd = hitpl;
                        hitax = WidgetAxis::XYZ;
                    } else if d1 < outertri && d2 < outertri && d1 + d2 < outertri {
                        hitd = hitpl;
                        // axis i with its first side axis (i + 1) % 3
                        hitax = ax | axis_bit((i + 1) % 3);
                    }
                }
            }
        }
        if self.lock_xy {
            match hitax {
                WidgetAxis::X | WidgetAxis::Y => hitax = WidgetAxis::XY,
                WidgetAxis::XZ | WidgetAxis::YZ => hitax = WidgetAxis::XYZ,
                _ => {}
            }
        }
        if !self.is_dragging || !self.was_dragging {
            self.moused_axis = hitax;
        }

        let mut result = None;
        if self.is_dragging && !self.was_dragging {
            self.dragged_axis = self.moused_axis;
            self.drag_start_scale = *scale;
            let (d, s) = drag_axes(self.dragged_axis, cdir);
            self.dragged_dir = d;
            self.dragged_side = s;
            match axis_ray_hit(d, s, camrel, ro, rd) {
                Some(v) if self.moused_axis != WidgetAxis::NONE => self.drag_start_vec = v,
                _ => self.is_dragging = false,
            }
        } else if self.is_dragging
            && let Some(newvec) = axis_ray_hit(self.dragged_dir, self.dragged_side, camrel, ro, rd)
        {
            let mut diff = newvec - self.drag_start_vec;
            match self.dragged_axis {
                WidgetAxis::X => {
                    diff.y = 0.0;
                    diff.z = 0.0;
                }
                WidgetAxis::Y => {
                    diff.x = 0.0;
                    diff.z = 0.0;
                }
                WidgetAxis::Z => {
                    diff.x = 0.0;
                    diff.y = 0.0;
                }
                _ => {}
            }
            let ods = self.drag_start_vec - camrel;
            let odl = ods.length().max(0.0001);
            let ndl = (ods + diff).length().max(0.001);
            let dl = ndl / odl;
            if diff.length() < 10000.0 {
                let old = *scale;
                let sv = match self.dragged_axis {
                    WidgetAxis::X => Vec3::new(dl, 1.0, 1.0),
                    WidgetAxis::Y => Vec3::new(1.0, dl, 1.0),
                    WidgetAxis::Z => Vec3::new(1.0, 1.0, dl),
                    WidgetAxis::XY => Vec3::new(dl, dl, 1.0),
                    WidgetAxis::YZ => Vec3::new(1.0, dl, dl),
                    WidgetAxis::XZ => Vec3::new(dl, 1.0, dl),
                    WidgetAxis::XYZ => Vec3::splat(dl),
                    _ => Vec3::ONE,
                };
                *scale = self.drag_start_scale * sv;
                if *scale != old {
                    result = Some(old);
                }
            }
        }
        self.was_dragging = self.is_dragging;
        result
    }
}

// ------------------------------------------------------------------------- transform widget

/// The combined widget (`TransformWidget`).
#[derive(Clone, Debug)]
pub struct TransformWidget {
    /// Draw and interact.
    pub visible: bool,
    /// Current mode.
    pub mode: WidgetMode,
    /// Position / rotation widgets work in the object's space (else world space).
    pub object_space: bool,
    /// Position of the item.
    pub position: Vec3,
    /// Rotation of the item.
    pub rotation: Quat,
    /// Scale of the item.
    pub scale: Vec3,
    /// Position state.
    pub pos: PositionWidget,
    /// Rotation state.
    pub rot: RotationWidget,
    /// Scale state.
    pub scl: ScaleWidget,
    /// Size of the default widget in pixels.
    pub default_size: f32,
}

impl Default for TransformWidget {
    fn default() -> Self {
        Self {
            visible: true,
            mode: WidgetMode::Default,
            object_space: true,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            pos: PositionWidget::default(),
            rot: RotationWidget::default(),
            scl: ScaleWidget::default(),
            default_size: 70.0,
        }
    }
}

impl TransformWidget {
    /// Snap angle in degrees for rotation.
    pub fn snap_angle_degrees(&self) -> f32 {
        self.rot.snap_angle_degrees
    }

    /// Set the snap angle in degrees.
    pub fn set_snap_angle_degrees(&mut self, v: f32) {
        self.rot.snap_angle_degrees = v;
    }

    /// True when the mouse is over a handle of the active mode.
    pub fn is_under_mouse(&self) -> bool {
        match self.mode {
            WidgetMode::Default => false,
            WidgetMode::Position => self.pos.moused_axis != WidgetAxis::NONE,
            WidgetMode::Rotation => self.rot.moused_axis != WidgetAxis::NONE,
            WidgetMode::Scale => self.scl.moused_axis != WidgetAxis::NONE,
        }
    }

    /// True while a handle is being dragged.
    pub fn is_dragging(&self) -> bool {
        match self.mode {
            WidgetMode::Default => false,
            WidgetMode::Position => self.pos.is_dragging,
            WidgetMode::Rotation => self.rot.is_dragging,
            WidgetMode::Scale => self.scl.is_dragging,
        }
    }

    /// Start or stop dragging (call with `true` on mouse down while [`Self::is_under_mouse`]).
    pub fn set_dragging(&mut self, d: bool) {
        match self.mode {
            WidgetMode::Default => {}
            WidgetMode::Position => self.pos.is_dragging = d,
            WidgetMode::Rotation => self.rot.is_dragging = d,
            WidgetMode::Scale => self.scl.is_dragging = d,
        }
    }

    /// Set the item transform shown by the widget (not while dragging).
    pub fn set_transform(&mut self, position: Vec3, rotation: Quat, scale: Vec3) {
        self.position = position;
        self.rotation = rotation;
        self.scale = scale;
    }

    /// Update hit testing and drag (`TransformWidget.Update`). Returns the change made by a drag.
    pub fn update(&mut self, view: &WidgetView) -> Option<WidgetChange> {
        if !self.visible {
            return None;
        }
        match self.mode {
            WidgetMode::Position => {
                let old = self.pos_update(view)?;
                Some(WidgetChange::Position {
                    new: self.position,
                    old,
                })
            }
            WidgetMode::Rotation => {
                let old =
                    self.rot
                        .update(view, self.position, &mut self.rotation, self.object_space)?;
                Some(WidgetChange::Rotation {
                    new: self.rotation,
                    old,
                })
            }
            WidgetMode::Scale => {
                let old = self
                    .scl
                    .update(view, self.position, self.rotation, &mut self.scale)?;
                Some(WidgetChange::Scale {
                    new: self.scale,
                    old,
                })
            }
            WidgetMode::Default => None,
        }
    }

    fn pos_update(&mut self, view: &WidgetView) -> Option<Vec3> {
        let mut p = self.position;
        let r = self
            .pos
            .update(view, &mut p, self.rotation, self.object_space);
        self.position = p;
        r
    }

    /// Add the widget geometry to the scene's widget overlay (drawn after tone mapping, on top of
    /// the image). Port of `WidgetShader.DrawDefaultWidget` / `DrawPositionWidget` /
    /// `DrawRotationWidget` / `DrawScaleWidget`.
    pub fn draw(&self, scene: &mut Scene, view: &WidgetView) {
        if !self.visible {
            return;
        }
        let camrel = self.position - view.cam_pos;
        let dist = camrel.length();
        let ori = if self.object_space {
            self.rotation
        } else {
            Quat::IDENTITY
        };
        // `RenderTransformWidget`: depth test on, except for the rotation widget
        scene.widget.depth_test = self.mode != WidgetMode::Rotation;
        let mut g = Geom {
            out: &mut scene.widget,
            origin: self.position,
            cam: -camrel,
            half_width: view.world_size(LINE_WIDTH_PX * 0.5, dist),
        };
        match self.mode {
            WidgetMode::Default => {
                let size = view.world_size(self.default_size, dist);
                g.default_widget(ori, size);
            }
            WidgetMode::Position => {
                let size = view.world_size(self.pos.size, dist);
                let ax = if self.pos.is_dragging {
                    self.pos.dragged_axis
                } else {
                    self.pos.moused_axis
                };
                g.position_widget(ori, size, ax);
            }
            WidgetMode::Rotation => {
                let size = view.world_size(self.rot.size, dist);
                let ax = if self.rot.is_dragging {
                    self.rot.dragged_axis
                } else {
                    self.rot.moused_axis
                };
                g.rotation_widget(ori, size, ax, self.rot.enable_axes, camrel);
            }
            WidgetMode::Scale => {
                let size = view.world_size(self.scl.size, dist);
                let ax = if self.scl.is_dragging {
                    self.scl.dragged_axis
                } else {
                    self.scl.moused_axis
                };
                // scale is always in object space
                g.scale_widget(self.rotation, size, ax);
            }
        }
    }
}

// ------------------------------------------------------------------------- drawing

type Rgba = [f32; 4];

const RED: Rgba = [1.0, 0.0, 0.0, 1.0];
const GREEN: Rgba = [0.0, 1.0, 0.0, 1.0];
const BLUE: Rgba = [0.0, 0.0, 1.0, 1.0];
/// `selaxcol` / `scolour`.
const SEL: Rgba = [1.0, 1.0, 0.0, 1.0];
/// `selplcol`: half transparent yellow of the hovered planes.
const SEL_PLANE: Rgba = [1.0, 1.0, 0.0, 0.5];
const AXIS_COLOURS: [Rgba; 3] = [RED, GREEN, BLUE];
const SIDE_AX1: [WidgetAxis; 3] = [WidgetAxis::Y, WidgetAxis::Z, WidgetAxis::X];
const SIDE_AX2: [WidgetAxis; 3] = [WidgetAxis::Z, WidgetAxis::X, WidgetAxis::Y];

/// Width of the widget's lines on screen (CodeWalker draws 1 px lines, easy to lose against a
/// busy background).
const LINE_WIDTH_PX: f32 = 3.0;
/// Alpha of the plane handles while not hovered.
const PLANE_ALPHA: f32 = 0.22;

/// The axis colour at `alpha`.
fn faint(c: Rgba, alpha: f32) -> Rgba {
    [c[0], c[1], c[2], alpha]
}

/// `colour * 0.5` with alpha 1.
fn dark(c: Rgba) -> Rgba {
    [c[0] * 0.5, c[1] * 0.5, c[2] * 0.5, 1.0]
}

/// Collects the vertices of one widget around `origin` (the `CamRel` of the shader).
struct Geom<'a> {
    out: &'a mut WidgetOverlay,
    origin: Vec3,
    /// Camera position relative to `origin`.
    cam: Vec3,
    /// Half the line width in world units at the widget's distance.
    half_width: f32,
}

impl Geom<'_> {
    fn v(&self, p: Vec3, c: Rgba) -> WidgetVertex {
        WidgetVertex::new(self.origin + p, c)
    }

    fn line(&mut self, a: Vec3, b: Vec3, c: Rgba) {
        self.line2(a, c, b, c);
    }

    fn line2(&mut self, a: Vec3, ca: Rgba, b: Vec3, cb: Rgba) {
        let (va, vb) = (self.v(a, ca), self.v(b, cb));
        self.out.lines.push(va);
        self.out.lines.push(vb);
        self.ribbon(a, ca, b, cb, (1.0, 1.0));
    }

    /// The thick version of a line: a quad facing the camera, `LINE_WIDTH_PX` wide, with the
    /// cull values of its two ends.
    fn ribbon(&mut self, a: Vec3, ca: Rgba, b: Vec3, cb: Rgba, cull: (f32, f32)) {
        let mid = (a + b) * 0.5;
        let side = (b - a).cross(mid - self.cam).normalize_or_zero() * self.half_width;
        if side == Vec3::ZERO {
            return;
        }
        let v = |g: &Self, p: Vec3, c: Rgba, cl: f32| {
            let mut x = g.v(p, c);
            x.cull = cl;
            x
        };
        let a0 = v(self, a - side, ca, cull.0);
        let a1 = v(self, a + side, ca, cull.0);
        let b0 = v(self, b - side, cb, cull.1);
        let b1 = v(self, b + side, cb, cull.1);
        self.out.ribbons.extend([a0, a1, b1, a0, b1, b0]);
    }

    /// A flat quad in the ribbon list (plane handles).
    fn quad(&mut self, p: [Vec3; 4], c: Rgba) {
        let v = p.map(|x| self.v(x, c));
        self.out
            .ribbons
            .extend([v[0], v[1], v[2], v[0], v[2], v[3]]);
    }

    fn tri(&mut self, p: [Vec3; 3], c: [Rgba; 3]) {
        for k in 0..3 {
            let v = self.v(p[k], c[k]);
            self.out.triangles.push(v);
        }
    }

    fn tri1(&mut self, a: Vec3, b: Vec3, c: Vec3, col: Rgba) {
        self.tri([a, b, c], [col; 3]);
    }

    /// `DrawDefaultWidget`: the thin axes of an item without an edit mode.
    fn default_widget(&mut self, ori: Quat, size: f32) {
        let axes = [ori * Vec3::X, ori * Vec3::Y, ori * Vec3::Z];
        let sides = [axes[1], axes[0], axes[0]];
        let colours: [Rgba; 3] = [
            [0.8, 0.0, 0.0, 1.0],
            [0.8, 0.0, 0.0, 1.0],
            [0.5, 0.5, 0.5, 1.0],
        ];
        let arrowstart = 0.9 * size;
        let arrowend = size;
        let arrowrad = 0.05 * size;
        for i in 0..3 {
            let c = colours[i];
            self.line(Vec3::ZERO, axes[i] * size, c);
            let astart = axes[i] * arrowstart;
            let aend = axes[i] * arrowend;
            let aside = sides[i] * arrowrad;
            self.line(aend, astart + aside, c);
            self.line(aend, astart - aside, c);
        }
    }

    /// `DrawPositionWidget`.
    #[allow(clippy::needless_range_loop)] // the index is the axis id
    fn position_widget(&mut self, ori: Quat, size: f32, selax: WidgetAxis) {
        let axes = [ori * Vec3::X, ori * Vec3::Y, ori * Vec3::Z];
        let sides1 = [axes[1], axes[2], axes[0]];
        let sides2 = [axes[2], axes[0], axes[1]];
        let linestart = 0.2 * size;
        let lineend = size;
        let sideval = 0.4 * size;
        let arrowstart = size;
        let arrowend = 1.33 * size;
        let arrowrad = 0.085 * size;
        let (hexx, hexy) = (0.5f32, 0.866_025_4_f32);
        let arrowv = [
            Vec2::new(-1.0, 0.0),
            Vec2::new(-hexx, hexy),
            Vec2::new(hexx, hexy),
            Vec2::new(1.0, 0.0),
            Vec2::new(hexx, -hexy),
            Vec2::new(-hexx, -hexy),
            Vec2::new(-1.0, 0.0),
        ]
        .map(|v| v * arrowrad);

        // lines
        for i in 0..3 {
            let axsel = selax.any(axis_bit(i));
            let axcol = if axsel { SEL } else { AXIS_COLOURS[i] };
            let ax = axes[i] * sideval;
            let s1 = sides1[i] * sideval;
            let s2 = sides2[i] * sideval;
            let sc1 = if axsel && selax.any(SIDE_AX1[i]) {
                SEL
            } else {
                AXIS_COLOURS[i]
            };
            let sc2 = if axsel && selax.any(SIDE_AX2[i]) {
                SEL
            } else {
                AXIS_COLOURS[i]
            };
            self.line(ax, ax + s1, sc1);
            self.line(ax, ax + s2, sc2);
            // main axis line after the side lines, to be on top
            self.line(axes[i] * linestart, axes[i] * lineend, axcol);
        }

        // plane handles: faint squares in the colour of the plane's normal axis, so the grab
        // areas can be seen before hovering (the hovered one is drawn yellow below)
        for i in 0..3 {
            let n = (i + 1) % 3;
            if selax.any(axis_bit(i)) && selax.any(axis_bit(n)) && selax != WidgetAxis::XYZ {
                continue;
            }
            let (a, b) = (axes[i] * sideval, axes[n] * sideval);
            self.quad(
                [Vec3::ZERO, a, a + b, b],
                faint(AXIS_COLOURS[(i + 2) % 3], PLANE_ALPHA),
            );
        }

        // triangles
        for i in 0..3 {
            let col = AXIS_COLOURS[i];
            let cold = dark(col);
            let aend = axes[i] * arrowend;
            let astart = axes[i] * arrowstart;
            for n in 0..6 {
                let (a1, a2) = (arrowv[n], arrowv[n + 1]);
                let ap1 = astart + sides1[i] * a1.y + sides2[i] * a1.x;
                let ap2 = astart + sides1[i] * a2.y + sides2[i] * a2.x;
                self.tri1(aend, ap1, ap2, col);
                self.tri1(astart, ap2, ap1, cold);
            }
            // selection planes
            if selax.any(axis_bit(i)) {
                let ax = axes[i] * sideval;
                for n in (i + 1)..3 {
                    if selax.any(axis_bit(n)) {
                        let tax = axes[n] * sideval;
                        self.tri1(Vec3::ZERO, ax, tax, SEL_PLANE);
                        self.tri1(tax + ax, tax, ax, SEL_PLANE);
                    }
                }
            }
        }
    }

    /// `DrawRotationWidget`. `camrel` is the widget position relative to the camera.
    fn rotation_widget(
        &mut self,
        ori: Quat,
        size: f32,
        selax: WidgetAxis,
        drawax: WidgetAxis,
        camrel: Vec3,
    ) {
        let axes = [ori * Vec3::X, ori * Vec3::Y, ori * Vec3::Z];
        let icolour: Rgba = [0.5, 0.5, 0.5, 1.0];
        let ocolour: Rgba = [0.7, 0.7, 0.7, 1.0];
        let lineend = 0.3 * size;
        let ocircsize = size;
        let icircsize = 0.75 * size;

        for i in 0..3 {
            let c = if selax.any(axis_bit(i)) {
                AXIS_COLOURS[i]
            } else {
                icolour
            };
            self.line(Vec3::ZERO, axes[i] * lineend, c);
        }

        let (ax1, ax2) = view_plane_axes(camrel.normalize_or_zero());

        // outer circle (all axes), inner circle
        if drawax == WidgetAxis::XYZ {
            let c = if selax == WidgetAxis::XYZ {
                SEL
            } else {
                ocolour
            };
            self.arc(camrel, ax1, ax2, ocircsize, c, false);
        }
        self.arc(camrel, ax1, ax2, icircsize, icolour, false);

        // the arcs: pixels behind the centre are culled
        let arcs = [
            (WidgetAxis::X, axes[1], axes[2], RED),
            (WidgetAxis::Y, axes[0], axes[2], GREEN),
            (WidgetAxis::Z, axes[0], axes[1], BLUE),
        ];
        for (ax, a1, a2, col) in arcs {
            if drawax.any(ax) {
                let c = if selax == ax { SEL } else { col };
                self.arc(camrel, a1, a2, icircsize, c, true);
            }
        }
    }

    /// One arc of `WidgetVS` mode 1: 40 segments around `axis1` / `axis2`, with the cull value
    /// `(length(camrel) - length(point)) / size` per vertex when `cull_back`.
    fn arc(&mut self, camrel: Vec3, axis1: Vec3, axis2: Vec3, size: f32, c: Rgba, cull_back: bool) {
        const SEGS: usize = 40;
        let scale = std::f32::consts::TAU / SEGS as f32;
        let mut prev: Option<(WidgetVertex, Vec3)> = None;
        for id in 0..=SEGS {
            let a = id as f32 * scale;
            let off = (axis1 * a.sin() + axis2 * a.cos()) * size;
            let mut v = self.v(off, c);
            if cull_back {
                v.cull = (camrel.length() - (camrel + off).length()) / size.max(1e-6);
            }
            if let Some((p, poff)) = prev {
                self.out.lines.push(p);
                self.out.lines.push(v);
                self.ribbon(poff, c, off, c, (p.cull, v.cull));
            }
            prev = Some((v, off));
        }
    }

    /// `DrawScaleWidget`.
    fn scale_widget(&mut self, ori: Quat, size: f32, selax: WidgetAxis) {
        let axes = [ori * Vec3::X, ori * Vec3::Y, ori * Vec3::Z];
        let sides1 = [axes[1], axes[2], axes[0]];
        let sides2 = [axes[2], axes[0], axes[1]];
        let coloursn = [GREEN, BLUE, RED];
        let lineend = 1.33 * size;
        let innertri = 0.7 * size;
        let outertri = size;
        let cubestart = 1.28 * size;
        let cubeend = 1.33 * size;
        let cubesize = 0.045 * size;

        for i in 0..3 {
            let axsel = selax.any(axis_bit(i));
            let axcol = if axsel { SEL } else { AXIS_COLOURS[i] };
            let trisel = axsel && selax.any(SIDE_AX1[i]);
            let tricol = if trisel { SEL } else { AXIS_COLOURS[i] };
            let trincol = if trisel { SEL } else { coloursn[i] };
            let inner1 = axes[i] * innertri;
            let inner2 = sides1[i] * innertri;
            let innera = (inner1 + inner2) * 0.5;
            let outer1 = axes[i] * outertri;
            let outer2 = sides1[i] * outertri;
            let outera = (outer1 + outer2) * 0.5;
            self.line(inner1, innera, tricol);
            self.line(innera, inner2, trincol);
            self.line(outer1, outera, tricol);
            self.line(outera, outer2, trincol);
            // main axis line after the others, to be on top
            self.line(Vec3::ZERO, axes[i] * lineend, axcol);
        }

        // plane handles: the strips between the inner and outer triangle lines
        for i in 0..3 {
            if selax.any(axis_bit(i)) && selax.any(SIDE_AX1[i]) {
                continue;
            }
            let (a, b) = (axes[i], sides1[i]);
            self.quad(
                [a * innertri, a * outertri, b * outertri, b * innertri],
                faint(AXIS_COLOURS[(i + 2) % 3], PLANE_ALPHA),
            );
        }

        for i in 0..3 {
            // end cubes
            let cend = axes[i] * cubeend;
            let cstart = axes[i] * cubestart;
            let cs1 = sides1[i] * cubesize;
            let cs2 = sides2[i] * cubesize;
            let cv1 = cstart + cs1 - cs2;
            let cv2 = cstart - cs1 - cs2;
            let cv3 = cend + cs1 - cs2;
            let cv4 = cend - cs1 - cs2;
            let cv5 = cstart + cs1 + cs2;
            let cv6 = cstart - cs1 + cs2;
            let cv7 = cend + cs1 + cs2;
            let cv8 = cend - cs1 + cs2;
            let col = AXIS_COLOURS[i];
            let cold = dark(col);
            let faces: [([Vec3; 3], Rgba); 12] = [
                ([cv1, cv2, cv5], cold),
                ([cv5, cv2, cv6], cold),
                ([cv3, cv4, cv7], col),
                ([cv7, cv4, cv8], col),
                ([cv1, cv2, cv3], col),
                ([cv3, cv2, cv4], col),
                ([cv5, cv6, cv7], col),
                ([cv7, cv6, cv8], col),
                ([cv1, cv5, cv3], col),
                ([cv3, cv5, cv7], col),
                ([cv2, cv6, cv4], col),
                ([cv4, cv6, cv8], col),
            ];
            for (p, c) in faces {
                self.tri1(p[0], p[1], p[2], c);
            }

            // selection triangles
            if selax == WidgetAxis::XYZ {
                self.tri1(
                    Vec3::ZERO,
                    axes[i] * innertri,
                    sides1[i] * innertri,
                    SEL_PLANE,
                );
            } else if selax.any(axis_bit(i)) && selax.any(SIDE_AX1[i]) {
                self.tri1(
                    axes[i] * innertri,
                    sides1[i] * innertri,
                    axes[i] * outertri,
                    SEL_PLANE,
                );
                self.tri1(
                    axes[i] * outertri,
                    sides1[i] * innertri,
                    sides1[i] * outertri,
                    SEL_PLANE,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(cam: Vec3, target: Vec3) -> WidgetView {
        WidgetView {
            cam_pos: cam,
            ray: Ray {
                origin: cam,
                dir: (target - cam).normalize(),
            },
            height_px: 1000.0,
            ortho_size: None,
        }
    }

    fn ray_through(cam: Vec3, target: Vec3) -> Ray {
        Ray {
            origin: cam,
            dir: (target - cam).normalize(),
        }
    }

    #[test]
    fn snap_rounds_to_nearest_step() {
        let s = 5.0f32.to_radians();
        assert!((snap_angle(0.4 * s, 5.0)).abs() < 1e-5);
        assert!((snap_angle(0.6 * s, 5.0) - s).abs() < 1e-5);
        // CodeWalker's `ahalf - ahalf % snaprad` rounds negative angles towards zero:
        // -0.6 s -> ahalf = -0.1 s, remainder -0.1 s -> 0; -1.6 s -> -1.1 s, remainder -0.1 s -> -1 s
        assert!(snap_angle(-0.6 * s, 5.0).abs() < 1e-5);
        assert!((snap_angle(-1.6 * s, 5.0) + s).abs() < 1e-5);
        assert!((snap_angle(2.4 * s, 5.0) - 2.0 * s).abs() < 1e-5);
        // snapping disabled
        assert_eq!(snap_angle(0.123, 0.0), 0.123);
    }

    #[test]
    fn axis_plane_hit() {
        let p = axis_ray_hit(
            Vec3::X,
            Vec3::Y,
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::new(1.0, 2.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        )
        .unwrap();
        assert!((p - Vec3::new(1.0, 2.0, 5.0)).length() < 1e-5);
        // behind the origin
        assert!(
            axis_ray_hit(
                Vec3::X,
                Vec3::Y,
                Vec3::new(0.0, 0.0, -5.0),
                Vec3::ZERO,
                Vec3::Z
            )
            .is_none()
        );
    }

    #[test]
    fn position_drag_along_x_moves_only_x() {
        let cam = Vec3::new(0.0, -20.0, 0.0);
        let mut w = TransformWidget {
            mode: WidgetMode::Position,
            object_space: false,
            position: Vec3::ZERO,
            ..Default::default()
        };
        let dist = 20.0;
        let size = 90.0 / 1000.0 * dist; // 1.8
        // hover the X arrow shaft
        let on_x = Vec3::new(0.7 * size, 0.0, 0.0);
        let v = WidgetView {
            ray: ray_through(cam, on_x),
            ..view(cam, on_x)
        };
        assert!(w.update(&v).is_none());
        assert_eq!(w.pos.moused_axis, WidgetAxis::X);
        assert!(w.is_under_mouse());
        // mouse down starts the drag
        w.set_dragging(true);
        assert!(w.update(&v).is_none());
        assert!(w.is_dragging());
        // move the mouse 3 units along +X at the plane of the widget
        let to = on_x + Vec3::new(3.0, 0.0, 0.0);
        let v2 = WidgetView {
            ray: ray_through(cam, to),
            ..v
        };
        let ch = w.update(&v2).expect("moved");
        match ch {
            WidgetChange::Position { new, old } => {
                assert_eq!(old, Vec3::ZERO);
                assert!((new.x - 3.0).abs() < 1e-3, "x = {}", new.x);
                assert!(new.y.abs() < 1e-4 && new.z.abs() < 1e-4);
            }
            _ => panic!("wrong change"),
        }
        // release
        w.set_dragging(false);
        w.update(&v2);
        assert!(!w.is_dragging());
    }

    #[test]
    fn position_drag_in_object_space_uses_rotation() {
        let cam = Vec3::new(0.0, 0.0, 30.0); // looking down
        let rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2); // object X = world Y
        let mut w = TransformWidget {
            mode: WidgetMode::Position,
            object_space: true,
            rotation: rot,
            position: Vec3::ZERO,
            ..Default::default()
        };
        let size = 90.0 / 1000.0 * 30.0;
        let on = Vec3::new(0.0, 0.7 * size, 0.0); // world Y = object X axis
        let v = view(cam, on);
        w.update(&v);
        assert_eq!(w.pos.moused_axis, WidgetAxis::X);
        w.set_dragging(true);
        w.update(&v);
        let to = on + Vec3::new(0.0, 4.0, 0.0);
        let ch = w.update(&view(cam, to)).expect("moved");
        let WidgetChange::Position { new, .. } = ch else {
            panic!()
        };
        assert!((new - Vec3::new(0.0, 4.0, 0.0)).length() < 1e-3, "{new:?}");
    }

    #[test]
    fn no_hit_when_pointing_away() {
        let cam = Vec3::new(0.0, -20.0, 0.0);
        let mut w = TransformWidget {
            mode: WidgetMode::Position,
            ..Default::default()
        };
        let v = view(cam, Vec3::new(10.0, 0.0, 10.0));
        w.update(&v);
        assert_eq!(w.pos.moused_axis, WidgetAxis::NONE);
        w.set_dragging(true);
        w.update(&v);
        // dragging cannot start without a hit
        assert!(!w.is_dragging());
    }

    #[test]
    fn rotation_drag_rotates_about_z_with_snap() {
        let cam = Vec3::new(0.0, 0.0, 30.0); // looking straight down at the Z ring
        let mut w = TransformWidget {
            mode: WidgetMode::Rotation,
            object_space: false,
            ..Default::default()
        };
        w.set_snap_angle_degrees(5.0);
        let size = 100.0 / 1000.0 * 30.0;
        let r = 0.75 * size;
        // start on the ring at angle 0
        let start = Vec3::new(r, 0.0, 0.0);
        let v = view(cam, start);
        w.update(&v);
        assert_eq!(w.rot.moused_axis, WidgetAxis::Z);
        w.set_dragging(true);
        w.update(&v);
        assert!(w.is_dragging());
        // move to 90 degrees around the ring
        let end = Vec3::new(0.0, r, 0.0);
        let ch = w.update(&view(cam, end)).expect("rotated");
        let WidgetChange::Rotation { new, .. } = ch else {
            panic!()
        };
        let (axis, angle) = new.to_axis_angle();
        let signed = if axis.z < 0.0 { -angle } else { angle };
        assert!(
            (signed - std::f32::consts::FRAC_PI_2).abs() < 1e-3,
            "angle {signed}"
        );
        // a drag of 12 degrees snaps to 10
        let a = 12.0f32.to_radians();
        let to = Vec3::new(r * a.cos(), r * a.sin(), 0.0);
        let ch = w.update(&view(cam, to)).expect("rotated");
        let WidgetChange::Rotation { new, .. } = ch else {
            panic!()
        };
        let (axis, angle) = new.to_axis_angle();
        let signed = if axis.z < 0.0 { -angle } else { angle };
        assert!(
            (signed.to_degrees() - 10.0).abs() < 0.05,
            "{}",
            signed.to_degrees()
        );
    }

    #[test]
    fn scale_drag_scales_uniformly_from_centre_handle() {
        let cam = Vec3::new(0.0, -20.0, 0.0);
        let mut w = TransformWidget {
            mode: WidgetMode::Scale,
            ..Default::default()
        };
        let size = 90.0 / 1000.0 * 20.0;
        // the inner triangle near the centre in the XZ plane (lock_xy turns XZ into XYZ)
        let on = Vec3::new(0.2 * size, 0.0, 0.2 * size);
        let v = view(cam, on);
        w.update(&v);
        assert_eq!(w.scl.moused_axis, WidgetAxis::XYZ);
        w.set_dragging(true);
        w.update(&v);
        assert!(w.is_dragging());
        // drag outwards: scale grows
        let to = on * 3.0;
        let ch = w.update(&view(cam, to)).expect("scaled");
        let WidgetChange::Scale { new, old } = ch else {
            panic!()
        };
        assert_eq!(old, Vec3::ONE);
        assert!(new.x > 1.5 && (new.x - new.y).abs() < 1e-5 && (new.x - new.z).abs() < 1e-5);
    }

    #[test]
    fn draw_adds_lines() {
        let mut s = Scene::default();
        let mut w = TransformWidget::default();
        let v = view(Vec3::new(0.0, -10.0, 0.0), Vec3::ZERO);
        for m in [
            WidgetMode::Default,
            WidgetMode::Position,
            WidgetMode::Rotation,
            WidgetMode::Scale,
        ] {
            w.mode = m;
            s.widget.clear();
            w.draw(&mut s, &v);
            assert!(!s.widget.lines.is_empty(), "{m:?}");
            assert_eq!(s.widget.lines.len() % 2, 0);
            assert_eq!(s.widget.triangles.len() % 3, 0);
            // the widget never goes into the scene's own debug lines
            assert!(s.overlay_lines.is_empty() && s.lines.is_empty());
            assert_eq!(s.widget.depth_test, m != WidgetMode::Rotation);
        }
    }

    fn drawn(mode: WidgetMode, set: impl FnOnce(&mut TransformWidget)) -> (TransformWidget, Scene) {
        let mut w = TransformWidget {
            mode,
            position: Vec3::new(0.0, 0.0, 0.0),
            ..Default::default()
        };
        set(&mut w);
        let mut s = Scene::default();
        // camera 10 m away, 1000 px high: 90 px = 0.9 m
        w.draw(&mut s, &view(Vec3::new(0.0, -10.0, 0.0), Vec3::ZERO));
        (w, s)
    }

    fn near(a: [f32; 3], b: Vec3) -> bool {
        (Vec3::from(a) - b).length() < 1e-4
    }

    #[test]
    fn default_widget_matches_shader() {
        // DrawDefaultWidget: 3 axes of 70 px = 0.7 m, 2 arrow head lines each; x and y dark red,
        // z grey
        let (_, s) = drawn(WidgetMode::Default, |_| {});
        let l = &s.widget.lines;
        assert_eq!(l.len(), 18);
        assert!(s.widget.triangles.is_empty());
        assert!(near(l[1].position, Vec3::new(0.7, 0.0, 0.0)));
        assert_eq!(l[0].color, [0.8, 0.0, 0.0, 1.0]);
        assert_eq!(l[6].color, [0.8, 0.0, 0.0, 1.0]);
        assert_eq!(l[12].color, [0.5, 0.5, 0.5, 1.0]);
        // arrow head: from the tip back to 0.9 length, sideways by 0.05 * size along the y axis
        assert!(near(l[2].position, Vec3::new(0.7, 0.0, 0.0)));
        assert!(near(l[3].position, Vec3::new(0.63, 0.035, 0.0)));
        assert!(near(l[5].position, Vec3::new(0.63, -0.035, 0.0)));
    }

    #[test]
    fn position_widget_matches_shader() {
        // size = 90 px / 1000 px * 10 m = 0.9 m
        let (_, s) = drawn(WidgetMode::Position, |_| {});
        let (l, t) = (&s.widget.lines, &s.widget.triangles);
        // 3 axes x (2 side lines + 1 axis line)
        assert_eq!(l.len(), 18);
        // 3 arrows x 6 sides x 2 triangles
        assert_eq!(t.len(), 3 * 6 * 6);
        // x axis: side lines at 0.4 size, axis line from 0.2 to 1.0 size
        assert!(near(l[0].position, Vec3::new(0.36, 0.0, 0.0)));
        assert!(near(l[1].position, Vec3::new(0.36, 0.36, 0.0)));
        assert!(near(l[3].position, Vec3::new(0.36, 0.0, 0.36)));
        assert!(near(l[4].position, Vec3::new(0.18, 0.0, 0.0)));
        assert!(near(l[5].position, Vec3::new(0.9, 0.0, 0.0)));
        // pure red, green, blue
        assert_eq!(l[4].color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(l[10].color, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(l[16].color, [0.0, 0.0, 1.0, 1.0]);
        // arrow: apex at 1.33 size in the axis colour, the base fan at 1.0 size in half brightness
        assert!(near(t[0].position, Vec3::new(1.197, 0.0, 0.0)));
        assert_eq!(t[0].color, [1.0, 0.0, 0.0, 1.0]);
        assert!(near(t[3].position, Vec3::new(0.9, 0.0, 0.0)));
        assert_eq!(t[3].color, [0.5, 0.0, 0.0, 1.0]);
        // first base vertex: (-1, 0) * arrowrad (0.085 * 0.9) on (sides1 * y, sides2 * x) = -z
        assert!(near(t[1].position, Vec3::new(0.9, 0.0, -0.0765)));
        assert!(s.widget.depth_test);
    }

    #[test]
    fn position_widget_hover_is_yellow_with_half_alpha_planes() {
        let (_, s) = drawn(WidgetMode::Position, |w| {
            w.pos.moused_axis = WidgetAxis::XY;
        });
        let l = &s.widget.lines;
        // the x axis line and the side line towards y are yellow, the side line towards z stays red
        // (order: side line to y, side line to z, axis line)
        assert_eq!(l[0].color, [1.0, 1.0, 0.0, 1.0]);
        assert_eq!(l[1].color, [1.0, 1.0, 0.0, 1.0]);
        assert_eq!(l[2].color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(l[4].color, [1.0, 1.0, 0.0, 1.0]);
        // the z axis is not selected
        assert_eq!(l[16].color, [0.0, 0.0, 1.0, 1.0]);
        // one yellow plane quad (2 triangles) at alpha 0.5, right after the x arrow (36 vertices)
        let t = &s.widget.triangles;
        assert_eq!(t.len(), 108 + 6);
        for v in &t[36..42] {
            assert_eq!(v.color, [1.0, 1.0, 0.0, 0.5]);
        }
        assert!(near(t[36].position, Vec3::ZERO));
        assert!(near(t[37].position, Vec3::new(0.36, 0.0, 0.0)));
        assert!(near(t[38].position, Vec3::new(0.0, 0.36, 0.0)));
        assert!(near(t[39].position, Vec3::new(0.36, 0.36, 0.0)));
        // the arrows keep their own colours
        assert_eq!(t[0].color, [1.0, 0.0, 0.0, 1.0]);
        // the z arrow comes after the x arrow, its plane and the y arrow: 36 + 6 + 36
        assert_eq!(t[78].color, [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn rotation_widget_matches_shader() {
        // size = 100 px -> 1.0 m: axis stubs of 0.3 size, outer circle, inner circle, 3 arcs of
        // 40 segments; no depth test
        let (_, s) = drawn(WidgetMode::Rotation, |_| {});
        let l = &s.widget.lines;
        assert_eq!(l.len(), 6 + 5 * 80);
        assert!(s.widget.triangles.is_empty());
        assert!(!s.widget.depth_test);
        // unselected stubs are grey (icolour)
        assert_eq!(l[0].color, [0.5, 0.5, 0.5, 1.0]);
        assert!(near(l[1].position, Vec3::new(0.3, 0.0, 0.0)));
        // outer circle 0.7 grey, radius 1.0; inner circle 0.5 grey, radius 0.75
        assert_eq!(l[6].color, [0.7, 0.7, 0.7, 1.0]);
        assert!((Vec3::from(l[6].position).length() - 1.0).abs() < 1e-4);
        assert_eq!(l[86].color, [0.5, 0.5, 0.5, 1.0]);
        assert!((Vec3::from(l[86].position).length() - 0.75).abs() < 1e-4);
        // arcs are red / green / blue on the planes of their axis; culled at the back only
        assert_eq!(l[166].color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(l[246].color, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(l[326].color, [0.0, 0.0, 1.0, 1.0]);
        // x arc: first point is axis2 (= z) * cos(0) * 0.75, towards the camera at -y: y part 0
        assert!(near(l[166].position, Vec3::new(0.0, 0.0, 0.75)));
        let arc_min = l[166..246].iter().map(|v| v.cull).fold(f32::MAX, f32::min);
        let arc_max = l[166..246].iter().map(|v| v.cull).fold(f32::MIN, f32::max);
        // WidgetVS: cull = (|camrel| - |point|) / size; the far side of the ring is below -0.18
        assert!(arc_min < -0.18 && arc_max > 0.0 && arc_max <= 1.0 + 1e-3);
        // circles are never culled
        assert!(l[..166].iter().all(|v| v.cull == 1.0));
    }

    #[test]
    fn rotation_widget_hover_colours() {
        let (_, s) = drawn(WidgetMode::Rotation, |w| {
            w.rot.moused_axis = WidgetAxis::Y;
        });
        let l = &s.widget.lines;
        // stub of the hovered axis is coloured, the arc is yellow
        assert_eq!(l[2].color, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(l[246].color, [1.0, 1.0, 0.0, 1.0]);
        // the outer circle is yellow only when all axes are hovered
        assert_eq!(l[6].color, [0.7, 0.7, 0.7, 1.0]);
        let (_, s) = drawn(WidgetMode::Rotation, |w| {
            w.rot.moused_axis = WidgetAxis::XYZ;
        });
        assert_eq!(s.widget.lines[6].color, [1.0, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn scale_widget_matches_shader() {
        let (_, s) = drawn(WidgetMode::Scale, |_| {});
        let (l, t) = (&s.widget.lines, &s.widget.triangles);
        // per axis: 4 triangle lines + the axis line
        assert_eq!(l.len(), 30);
        // per axis: a cube of 12 triangles
        assert_eq!(t.len(), 3 * 36);
        // axis line to 1.33 size = 1.197 m
        assert!(near(l[9].position, Vec3::new(1.197, 0.0, 0.0)));
        // inner triangle line at 0.7 size = 0.63 m, outer at 0.9 m
        assert!(near(l[0].position, Vec3::new(0.63, 0.0, 0.0)));
        assert!(near(l[4].position, Vec3::new(0.9, 0.0, 0.0)));
        // x triangle lines use red towards the axis and the next colour (green) towards the side
        assert_eq!(l[0].color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(l[2].color, [0.0, 1.0, 0.0, 1.0]);
        // cube: first face is the dark one at cubestart (1.28 size) = 1.152 m
        assert_eq!(t[0].color, [0.5, 0.0, 0.0, 1.0]);
        assert!((t[0].position[0] - 1.152).abs() < 1e-4);
        assert!(s.widget.depth_test);
    }

    #[test]
    fn scale_widget_hover_all_axes_shows_half_alpha_triangles() {
        let (_, s) = drawn(WidgetMode::Scale, |w| {
            w.scl.moused_axis = WidgetAxis::XYZ;
        });
        let t = &s.widget.triangles;
        assert_eq!(t.len(), 3 * (36 + 3));
        assert_eq!(t[36].color, [1.0, 1.0, 0.0, 0.5]);
        assert!(near(t[36].position, Vec3::ZERO));
        assert!(near(t[37].position, Vec3::new(0.63, 0.0, 0.0)));
        // all axis lines yellow
        assert!(
            s.widget
                .lines
                .iter()
                .step_by(10)
                .all(|v| v.color == [1.0, 1.0, 0.0, 1.0])
        );
    }

    #[test]
    fn lines_get_thick_ribbons_and_planes_faint_handles() {
        // LINE_WIDTH_PX = 3 px = 0.03 m at 10 m; lines pointing at the camera (-y) get none
        let (_, s) = drawn(WidgetMode::Position, |_| {});
        let r = &s.widget.ribbons;
        assert_eq!(r.len() % 6, 0);
        let quads: Vec<&[WidgetVertex]> = r.chunks(6).collect();
        // the x axis line (0.18..0.9 along x): a red quad 0.03 m wide along z
        let x_axis = quads
            .iter()
            .find(|q| {
                q[0].color == RED
                    && q.iter().any(|v| (v.position[0] - 0.18).abs() < 1e-4)
                    && q.iter().any(|v| (v.position[0] - 0.9).abs() < 1e-4)
            })
            .expect("x axis ribbon");
        assert!(x_axis.iter().any(|v| (v.position[2] - 0.015).abs() < 1e-4));
        assert!(x_axis.iter().any(|v| (v.position[2] + 0.015).abs() < 1e-4));
        // 3 faint plane handles; the xy one is blue (the colour of its normal, z)
        let planes: Vec<_> = quads
            .iter()
            .filter(|q| q[0].color[3] == PLANE_ALPHA)
            .collect();
        assert_eq!(planes.len(), 3);
        assert!(planes.iter().any(|q| {
            q[0].color == faint(BLUE, PLANE_ALPHA)
                && q.iter()
                    .any(|v| near(v.position, Vec3::new(0.36, 0.36, 0.0)))
        }));
        // hovering xy replaces its faint handle by the yellow one
        let (_, s) = drawn(WidgetMode::Position, |w| w.pos.moused_axis = WidgetAxis::XY);
        let n = s
            .widget
            .ribbons
            .chunks(6)
            .filter(|q| q[0].color[3] == PLANE_ALPHA)
            .count();
        assert_eq!(n, 2);
        // the rotation arcs keep their cull values on the ribbons
        let (_, s) = drawn(WidgetMode::Rotation, |_| {});
        assert!(s.widget.ribbons.iter().any(|v| v.cull < -0.18));
    }

    #[test]
    fn widget_size_is_constant_on_screen() {
        // GetWorldSize: the world size grows with the distance, so the pixel size stays the same
        let a = view(Vec3::new(0.0, -10.0, 0.0), Vec3::ZERO);
        let b = view(Vec3::new(0.0, -100.0, 0.0), Vec3::ZERO);
        assert!((a.world_size(90.0, 10.0) - 0.9).abs() < 1e-6);
        assert!((b.world_size(90.0, 100.0) - 9.0).abs() < 1e-5);
        // orthographic / map view: proportional to the view size
        let o = WidgetView {
            ortho_size: Some(200.0),
            ..a
        };
        assert!((o.world_size(100.0, 10.0) - 20.0).abs() < 1e-5);
    }

    #[test]
    fn world_space_ignores_the_item_rotation() {
        let rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let (_, s) = drawn(WidgetMode::Position, |w| {
            w.rotation = rot;
            w.object_space = true;
        });
        // object space: the red axis points along the item's x = world y
        assert!(near(s.widget.lines[5].position, Vec3::new(0.0, 0.9, 0.0)));
        let (_, s) = drawn(WidgetMode::Position, |w| {
            w.rotation = rot;
            w.object_space = false;
        });
        assert!(near(s.widget.lines[5].position, Vec3::new(0.9, 0.0, 0.0)));
        // the scale widget is always in object space
        let (_, s) = drawn(WidgetMode::Scale, |w| {
            w.rotation = rot;
            w.object_space = false;
        });
        assert!(near(s.widget.lines[9].position, Vec3::new(0.0, 1.197, 0.0)));
    }

    // ---- headless render of every mode (skips without a GPU)

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        use std::task::{Context, Poll, Waker};
        let mut f = Box::pin(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }

    fn headless() -> Option<cw_render::Renderer> {
        use cw_render::wgpu;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = cw_render::test_adapter(&instance)?;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: cw_render::optional_features() & adapter.features(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .ok()?;
        Some(cw_render::Renderer::from_device(device, queue))
    }

    fn save_png(name: &str, img: &[u8], w: u32, h: u32) {
        let Ok(dir) = std::env::var("CW_TEST_PNG_DIR") else {
            return;
        };
        if let Some(im) = image::RgbaImage::from_raw(w, h, img.to_vec()) {
            let _ = im.save(std::path::Path::new(&dir).join(name));
        }
    }

    /// Pixels of exactly this display colour.
    fn count_rgb(img: &[u8], rgb: [u8; 3]) -> usize {
        img.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[..3] == rgb)
            .count()
    }

    #[test]
    fn headless_render_shows_exact_bright_colours_on_top_of_the_scene() {
        use cw_render::{
            AlphaMode, Camera, Environment, Instance, MaterialInput, MeshInput, ModelInput,
            ViewOptions,
        };
        let Some(mut r) = headless() else {
            eprintln!("no wgpu adapter; skipping");
            return;
        };
        // a big box around the widget: without the overlay pass the axes would be hidden by it
        let half = 2.0f32;
        let mut p = Vec::new();
        let mut n = Vec::new();
        let mut idx = Vec::new();
        for axis in 0..3 {
            for sign in [-1.0f32, 1.0] {
                let mut normal = Vec3::ZERO;
                normal[axis] = sign;
                let u = Vec3::new(normal.y.abs() + normal.z.abs(), normal.x.abs(), 0.0)
                    .normalize()
                    .cross(normal)
                    .normalize();
                let v = normal.cross(u);
                let base = p.len() as u32;
                for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    p.push((normal + u * a + v * b) * half);
                    n.push(normal);
                }
                idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
        }
        let count = p.len();
        let model = r.upload_model(&ModelInput {
            meshes: vec![MeshInput {
                positions: p,
                normals: n,
                uvs: vec![glam::Vec2::ZERO; count],
                indices: idx,
                material: MaterialInput {
                    alpha_mode: AlphaMode::Opaque,
                    tint: [0.55, 0.45, 0.35, 1.0],
                    ..Default::default()
                },
                ..Default::default()
            }],
        });
        let (w, h) = (480u32, 360u32);
        let cam = Camera::fly(Vec3::new(5.0, -9.0, 5.0), 0.45, -0.45);
        let eye = cam.eye();
        let opts = ViewOptions {
            show_grid: false,
            ..Default::default()
        };
        let target = r.create_target(w, h);
        // HDR + tone mapping + shadows on: the widget must not be touched by any of it
        let env = Environment {
            lighting: true,
            skydome: false,
            light_dir: Vec3::new(0.3, -0.2, 0.9).normalize(),
            sun_dir: Vec3::new(0.3, -0.2, 0.9).normalize(),
            light_colour: Vec3::splat(2.0),
            hdr: true,
            shadows: true,
            ..Default::default()
        };
        r.set_environment(Some(env));

        let mut base = Scene::default();
        base.instances
            .push(Instance::new(model, glam::Mat4::IDENTITY));
        r.render(&target, &cam, &base, &opts);
        let plain = r.read_pixels(&target);
        save_png("widget_none.png", &plain, w, h);
        assert_eq!(count_rgb(&plain, [255, 0, 0]), 0);

        for (mode, name) in [
            (WidgetMode::Default, "widget_default.png"),
            (WidgetMode::Position, "widget_position.png"),
            (WidgetMode::Rotation, "widget_rotation.png"),
            (WidgetMode::Scale, "widget_scale.png"),
        ] {
            let mut scene = base.clone();
            let widget = TransformWidget {
                mode,
                position: Vec3::ZERO,
                ..Default::default()
            };
            let v = WidgetView {
                cam_pos: eye,
                ray: Ray {
                    origin: eye,
                    dir: -eye.normalize(),
                },
                height_px: h as f32,
                ortho_size: None,
            };
            widget.draw(&mut scene, &v);
            r.render(&target, &cam, &scene, &opts);
            let img = r.read_pixels(&target);
            save_png(name, &img, w, h);
            if mode == WidgetMode::Default {
                // the default widget uses dark red (0.8) and grey: 204 and 128 (or 127)
                assert!(count_rgb(&img, [204, 0, 0]) > 20, "{mode:?}");
                continue;
            }
            for (rgb, axis) in [
                ([255u8, 0, 0], "red"),
                ([0, 255, 0], "green"),
                ([0, 0, 255], "blue"),
            ] {
                let n = count_rgb(&img, rgb);
                assert!(n > 20, "{mode:?}: only {n} pure {axis} pixels");
            }
        }

        // hover: the hovered axis is pure yellow, even through the tone mapping
        let mut scene = base.clone();
        let mut widget = TransformWidget {
            mode: WidgetMode::Position,
            ..Default::default()
        };
        widget.pos.moused_axis = WidgetAxis::X;
        let v = WidgetView {
            cam_pos: eye,
            ray: Ray {
                origin: eye,
                dir: -eye.normalize(),
            },
            height_px: h as f32,
            ortho_size: None,
        };
        widget.draw(&mut scene, &v);
        r.render(&target, &cam, &scene, &opts);
        let img = r.read_pixels(&target);
        save_png("widget_position_hover_x.png", &img, w, h);
        assert!(count_rgb(&img, [255, 255, 0]) > 20);
    }
}
