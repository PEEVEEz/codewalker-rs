//! Trees LOD billboards (`trees_lod2.sps`, CodeWalker `TreesLodShader`).
//!
//! The drawable stores one base point per billboard corner (`uv0` = corner 0..1, `uv1` =
//! diffuse uv, `uv2` = size factor) and the shader parameters `treeLod2Params` (width, height)
//! and `treeLod2Normal` (up axis, normally Z). `TreesLodVS` offsets the corner by
//! `params.xy * (0.5 - uv0) * uv2` along the camera facing side axis `cross(dir, up)` and the up
//! axis `treeLod2Normal.xyz`; the pixel shader alpha tests at 0.25 and lights with a normal
//! pointing at the camera.
//!
//! The renderer draws these meshes with the material variant pipeline entry `vs_billboard`
//! (`shaders/materials.wgsl`): the converter bakes the offset into the mesh normal's xy
//! ([`bake_offset`]) and sets [`MaterialExt::billboard`](crate::MaterialExt).

use glam::{Vec2, Vec3, Vec4};

/// The billboard up axis from the `treeLod2Normal` shader parameter: its xyz, or world Z when
/// the shader has none (zero or not finite). CodeWalker uses the vector as it is; it is
/// normalised here so the baked metre offsets stay metres.
pub fn billboard_up(treelod2_normal: Option<Vec4>) -> Vec3 {
    treelod2_normal
        .map(|v| v.truncate())
        .filter(|v| v.is_finite() && v.length_squared() > 1e-8)
        .map_or(Vec3::Z, |v| v.normalize())
}

/// The baked `(side, up)` offset of a billboard corner, `treeLod2Params.xy * (0.5 - uv0) * uv2`.
pub fn bake_offset(params: Vec2, uv0: Vec2, uv2: Vec2) -> Vec3 {
    let v = params * (Vec2::splat(0.5) - uv0) * uv2;
    Vec3::new(v.x, v.y, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_axis_from_the_parameter() {
        assert_eq!(billboard_up(None), Vec3::Z);
        assert_eq!(billboard_up(Some(Vec4::ZERO)), Vec3::Z);
        assert_eq!(billboard_up(Some(Vec4::new(0.0, 0.0, 1.0, 0.0))), Vec3::Z);
        let v = billboard_up(Some(Vec4::new(0.0, 2.0, 0.0, 0.0)));
        assert!((v - Vec3::Y).length() < 1e-6);
        assert_eq!(
            billboard_up(Some(Vec4::new(f32::NAN, 0.0, 1.0, 0.0))),
            Vec3::Z
        );
    }

    #[test]
    fn offset_is_centred() {
        let p = Vec2::new(10.0, 20.0);
        assert_eq!(bake_offset(p, Vec2::splat(0.5), Vec2::ONE), Vec3::ZERO);
        assert_eq!(
            bake_offset(p, Vec2::new(0.0, 1.0), Vec2::new(1.0, 0.5)),
            Vec3::new(5.0, -5.0, 0.0)
        );
    }
}
