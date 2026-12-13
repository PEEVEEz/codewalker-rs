//! Position snapping of the transform widget (`WorldForm.SnapMode`, `SnapGridSize`,
//! `SnapPosition`, `GetGroundPoint`): None, Grid, Ground and Grid-and-Ground ("Hybrid").

use std::collections::HashMap;
use std::sync::Arc;

use cw_world::collision::CollisionMesh;
use cw_world::{GameFileCache, LoadState, World};
use glam::Vec3;

/// `WorldSnapMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnapMode {
    /// No snapping.
    #[default]
    None,
    /// Round the position to the grid.
    Grid,
    /// Drop the position onto the collision below it.
    Ground,
    /// Round to the grid, then drop onto the ground ("Snap to Grid and Ground").
    Hybrid,
}

impl SnapMode {
    /// Menu text of the snap modes (`ToolbarSnapTo*Button.Text`).
    pub fn label(self) -> &'static str {
        match self {
            SnapMode::None => "Snap",
            SnapMode::Grid => "Snap to Grid",
            SnapMode::Ground => "Snap to Ground",
            SnapMode::Hybrid => "Snap to Grid and Ground",
        }
    }
}

/// Maximum distance searched below the point (`GetGroundPoint` `downlimit`).
const DOWN_LIMIT: f32 = 20.0;
/// How far above the point the second try starts (`uplimit`).
const UP_LIMIT: f32 = 3.0;

/// `(p / grid).Round() * grid` (round half to even like `Math.Round`). A grid size of 0 or less
/// leaves the position unchanged.
pub fn snap_to_grid(p: Vec3, grid: f32) -> Vec3 {
    if grid <= 0.0 {
        return p;
    }
    Vec3::new(
        (p.x / grid).round_ties_even() * grid,
        (p.y / grid).round_ties_even() * grid,
        (p.z / grid).round_ties_even() * grid,
    )
}

/// `WorldForm.SnapPosition` with the ground lookup given as a function.
pub fn snap_position(
    mode: SnapMode,
    grid: f32,
    p: Vec3,
    mut ground: impl FnMut(Vec3) -> Vec3,
) -> Vec3 {
    match mode {
        SnapMode::None => p,
        SnapMode::Grid => snap_to_grid(p, grid),
        SnapMode::Ground => ground(p),
        SnapMode::Hybrid => ground(snap_to_grid(p, grid)),
    }
}

/// `GetGroundPoint` with the ray test given as a function: `hit(origin)` casts straight down
/// from `origin` for [`DOWN_LIMIT`] and returns the hit position.
pub fn ground_point(p: Vec3, mut hit: impl FnMut(Vec3) -> Option<Vec3>) -> Vec3 {
    let origin = p + Vec3::new(0.0, 0.0, 0.1);
    if let Some(h) = hit(origin) {
        return h;
    }
    if let Some(h) = hit(origin + Vec3::new(0.0, 0.0, UP_LIMIT)) {
        return h;
    }
    p
}

/// Snapping state: the mode, the grid size and a cache of collision meshes for the ground test.
pub struct Snap {
    /// Current mode (`SnapMode`).
    pub mode: SnapMode,
    /// Mode restored by the toolbar button (`SnapModePrev`, default Ground).
    pub prev: SnapMode,
    /// `SnapGridSize`.
    pub grid_size: f32,
    meshes: HashMap<u32, Option<Arc<CollisionMesh>>>,
}

impl Default for Snap {
    fn default() -> Self {
        Self {
            mode: SnapMode::None,
            prev: SnapMode::Ground,
            grid_size: 10.0,
            meshes: HashMap::new(),
        }
    }
}

impl Snap {
    /// `SetSnapMode`.
    pub fn set_mode(&mut self, m: SnapMode) {
        if m != SnapMode::None {
            self.prev = m;
        }
        self.mode = m;
    }

    /// The toolbar button: switch snapping off, or back on with the previous mode.
    pub fn toggle(&mut self) {
        let m = if self.mode == SnapMode::None {
            self.prev
        } else {
            SnapMode::None
        };
        self.set_mode(m);
    }

    /// Forget cached meshes (game reload).
    pub fn reset(&mut self) {
        self.meshes.clear();
    }

    /// Snap a widget position.
    pub fn snap(&mut self, p: Vec3, world: &World, cache: &GameFileCache) -> Vec3 {
        if self.mode == SnapMode::None {
            return p;
        }
        let grid = self.grid_size;
        let mode = self.mode;
        snap_position(mode, grid, p, |q| self.ground(q, world, cache))
    }

    /// `GetGroundPoint`: the collision surface below (or just above) the point.
    pub fn ground(&mut self, p: Vec3, world: &World, cache: &GameFileCache) -> Vec3 {
        let items: Vec<u32> = world
            .bounds_in_box(
                Vec3::new(p.x, p.y, p.z - DOWN_LIMIT - 1.0),
                Vec3::new(p.x, p.y, p.z + UP_LIMIT + 1.0),
            )
            .iter()
            .map(|b| b.name.0)
            .collect();
        let mut meshes: Vec<Arc<CollisionMesh>> = Vec::new();
        for h in items {
            let entry = match self.meshes.get(&h) {
                Some(e) => e.clone(),
                None => match cache.request_ybn(h) {
                    LoadState::Loaded(b) => {
                        let m = Arc::new(CollisionMesh::from_bounds(h, &b));
                        let e = (!m.tris.is_empty()).then_some(m);
                        self.meshes.insert(h, e.clone());
                        e
                    }
                    LoadState::Missing | LoadState::Error(_) => {
                        self.meshes.insert(h, None);
                        None
                    }
                    LoadState::Pending => None,
                },
            };
            if let Some(m) = entry {
                meshes.push(m);
            }
        }
        if self.meshes.len() > 400 {
            self.meshes.clear();
        }
        ground_point(p, |origin| {
            let dir = Vec3::new(0.0, 0.0, -1.0);
            meshes
                .iter()
                .filter_map(|m| m.raycast(origin, dir, DOWN_LIMIT).map(|(t, _)| t))
                .min_by(f32::total_cmp)
                .map(|t| origin + dir * t)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_rounds_to_nearest_multiple() {
        let p = snap_to_grid(Vec3::new(12.0, -7.0, 4.9), 10.0);
        assert_eq!(p, Vec3::new(10.0, -10.0, 0.0));
        // half way rounds to even like Math.Round
        assert_eq!(
            snap_to_grid(Vec3::new(5.0, 15.0, 25.0), 10.0),
            Vec3::new(0.0, 20.0, 20.0)
        );
        assert_eq!(snap_to_grid(Vec3::new(1.234, 0.0, 0.0), 0.5).x, 1.0);
        // degenerate grid keeps the point
        assert_eq!(snap_to_grid(Vec3::splat(1.23), 0.0), Vec3::splat(1.23));
    }

    #[test]
    fn modes_combine_grid_and_ground() {
        let flat = |p: Vec3| Vec3::new(p.x, p.y, 2.0);
        let p = Vec3::new(12.0, 3.0, 9.0);
        assert_eq!(snap_position(SnapMode::None, 10.0, p, flat), p);
        assert_eq!(
            snap_position(SnapMode::Grid, 10.0, p, flat),
            Vec3::new(10.0, 0.0, 10.0)
        );
        assert_eq!(
            snap_position(SnapMode::Ground, 10.0, p, flat),
            Vec3::new(12.0, 3.0, 2.0)
        );
        assert_eq!(
            snap_position(SnapMode::Hybrid, 10.0, p, flat),
            Vec3::new(10.0, 0.0, 2.0)
        );
    }

    #[test]
    fn ground_point_tries_below_then_above_then_gives_up() {
        let p = Vec3::new(1.0, 2.0, 10.0);
        // floor at z = 0 is only reachable from the raised origin: first cast misses
        let mut calls = Vec::new();
        let g = ground_point(p, |o| {
            calls.push(o.z);
            (o.z > 12.0).then(|| Vec3::new(o.x, o.y, 0.0))
        });
        assert_eq!(g, Vec3::new(1.0, 2.0, 0.0));
        assert!((calls[0] - 10.1).abs() < 1e-5 && (calls[1] - 13.1).abs() < 1e-5);
        assert_eq!(ground_point(p, |_| None), p);
        // a hit on the first cast wins
        assert_eq!(
            ground_point(p, |o| Some(Vec3::new(o.x, o.y, 7.0))),
            Vec3::new(1.0, 2.0, 7.0)
        );
    }

    #[test]
    fn toggle_returns_to_previous_mode() {
        let mut s = Snap::default();
        assert_eq!(s.mode, SnapMode::None);
        s.toggle();
        assert_eq!(s.mode, SnapMode::Ground);
        s.set_mode(SnapMode::Grid);
        s.toggle();
        assert_eq!(s.mode, SnapMode::None);
        s.toggle();
        assert_eq!(s.mode, SnapMode::Grid);
    }
}
