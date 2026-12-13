//! World view camera helpers (port of the camera parts of `WorldForm`): applying the control
//! settings to the [`cw_render::Camera`], the camera mode ("Perspective" / "Orthographic" /
//! "2D Map"), field of view, clip planes, map view detail, the start position and the camera
//! position text.
//!
//! Other modules get the active camera from `WorldView` (`world.viewport.camera`) and the view
//! mode from [`cw_render::Camera::projection`].

use cw_render::{Camera, ProjectionMode};
use glam::Vec3;

use super::keybindings::ControlSettings;

/// CodeWalker's default `StartPosition` ("0, 0, 100").
pub const DEFAULT_START_POSITION: Vec3 = Vec3::new(0.0, 0.0, 100.0);

/// Apply the persistent control settings to the camera (every frame; cheap).
pub fn apply_settings(cam: &mut Camera, s: &ControlSettings) {
    cam.sensitivity = s.camera_sensitivity;
    cam.smoothness = s.camera_smoothing;
    cam.fov_y = s.camera_field_of_view.clamp(0.1, 2.0);
    cam.near = s.near_clip.clamp(0.001, 10.0);
    cam.far = s.far_clip.clamp(100.0, 100_000.0);
    let mode = ProjectionMode::from_name(&s.camera_mode).unwrap_or_default();
    if cam.projection != mode {
        cam.set_projection(mode);
    }
}

/// Camera position used for streaming and LOD selection. In the 2D map view CodeWalker
/// uses `OrthographicSize / MapViewDetail` as the LOD distance; we place the LOD eye that
/// far above the pivot.
pub fn lod_eye(cam: &Camera, map_view_detail: f32) -> Vec3 {
    match cam.projection {
        ProjectionMode::MapView => {
            let d = cam.ortho_size / map_view_detail.max(0.01);
            Vec3::new(cam.target.x, cam.target.y, cam.target.z + d)
        }
        _ => cam.eye(),
    }
}

/// CodeWalker's `FloatUtil.GetVector3StringFormat(v, "0.##")`.
pub fn vec3_string(v: Vec3) -> String {
    format!("{}, {}, {}", fmt_2(v.x), fmt_2(v.y), fmt_2(v.z))
}

/// Format with at most two decimals, trailing zeros removed (C# "0.##").
pub fn fmt_2(f: f32) -> String {
    let s = format!("{:.2}", f);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// Parse "x, y, z" (missing components are 0, like `FloatUtil.ParseVector3String`).
#[allow(dead_code)] // only exercised by the unit tests now
pub fn parse_vec3(s: &str) -> Option<Vec3> {
    let mut it = s.split(',').map(|p| p.trim().parse::<f32>());
    let x = it.next()?.ok()?;
    let y = it.next().map(|r| r.ok()).unwrap_or(Some(0.0))?;
    let z = it.next().map(|r| r.ok()).unwrap_or(Some(0.0))?;
    Some(Vec3::new(x, y, z))
}

/// Toggle between perspective and the 2D map (CodeWalker `ToggleCameraMode`).
pub fn toggle_map_view(s: &mut ControlSettings) {
    let map = ProjectionMode::from_name(&s.camera_mode) == Some(ProjectionMode::MapView);
    s.camera_mode = if map {
        ProjectionMode::Perspective
    } else {
        ProjectionMode::MapView
    }
    .name()
    .to_string();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_format_matches_csharp() {
        assert_eq!(fmt_2(1.0), "1");
        assert_eq!(fmt_2(1.5), "1.5");
        assert_eq!(fmt_2(-933.456), "-933.46");
        assert_eq!(fmt_2(-0.001), "0");
        assert_eq!(vec3_string(Vec3::new(0.0, -1.0, 100.25)), "0, -1, 100.25");
    }

    #[test]
    fn parse_positions() {
        assert_eq!(parse_vec3("1, 2, 3"), Some(Vec3::new(1.0, 2.0, 3.0)));
        assert_eq!(parse_vec3(" 1.5 ,-2"), Some(Vec3::new(1.5, -2.0, 0.0)));
        assert_eq!(parse_vec3("x"), None);
    }

    #[test]
    fn settings_apply_projection_and_lod_eye() {
        let mut s = ControlSettings::default();
        let mut cam = Camera::world(DEFAULT_START_POSITION);
        apply_settings(&mut cam, &s);
        assert_eq!(cam.projection, ProjectionMode::Perspective);
        assert_eq!(lod_eye(&cam, 1.0), cam.eye());
        toggle_map_view(&mut s);
        apply_settings(&mut cam, &s);
        assert_eq!(cam.projection, ProjectionMode::MapView);
        cam.ortho_size = 500.0;
        assert_eq!(lod_eye(&cam, 2.0), Vec3::new(0.0, 0.0, 350.0));
    }
}
