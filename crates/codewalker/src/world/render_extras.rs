//! Renderer features of the world side panel that need data besides the models: render mode
//! vertex streams, skeletons ("Show skeletons"), drawable lights ("HD lights"), the entity
//! bounds with their depth clip option and the paths depth clip.

use std::sync::Arc;

use cw_render::{DeferredLight, DeferredLightKind, LineVertex, MeshExtras, Scene};
use cw_resource::drawable::{DrawableBase, LightAttributes};
use cw_world::DrawableRef;
use glam::{Mat4, Vec3};

use super::overlays::{OverlayCtx, OverlayOptions, Overlays};
use super::selection::SelectionMode;
use crate::convert::LODS;

/// A light of a drawable, in the model space of the drawable (bone transform applied).
#[derive(Clone, Debug)]
pub struct ModelLight {
    kind: DeferredLightKind,
    position: Vec3,
    direction: Vec3,
    colour: Vec3,
    falloff: f32,
    falloff_exponent: f32,
    cone_inner: f32,
    cone_outer: f32,
    capsule_extent: f32,
}

/// Skeleton and light data of a converted world drawable.
#[derive(Clone, Debug, Default)]
pub struct ModelExtras {
    /// Bind pose transform of every bone and its parent index.
    pub bones: Vec<(Mat4, Option<usize>)>,
    /// The drawable's lights.
    pub lights: Vec<ModelLight>,
}

impl ModelExtras {
    /// Nothing to draw.
    pub fn is_empty(&self) -> bool {
        self.bones.is_empty() && self.lights.is_empty()
    }
}

/// Collect the skeleton and lights of a drawable (None if it has neither).
pub fn build_extras(dr: &DrawableRef) -> Option<Arc<ModelExtras>> {
    let base = dr.base()?;
    let mut out = ModelExtras::default();
    let mats = base.skeleton.as_ref().map(|s| s.bind_pose_matrices());
    if let (Some(sk), Some(mats)) = (&base.skeleton, &mats) {
        out.bones = (0..mats.len().min(sk.bones.len()))
            .map(|i| (mats[i], sk.parent_of(i)))
            .collect();
    }
    if let Some(d) = dr.drawable() {
        for l in &d.light_attributes {
            let bone = mats.as_ref().and_then(|m| {
                let sk = base.skeleton.as_ref()?;
                let i = sk.bones.iter().position(|b| b.tag == l.bone_id)?;
                m.get(i).copied()
            });
            if let Some(ml) = model_light(l, bone) {
                out.lights.push(ml);
            }
        }
    }
    (!out.is_empty()).then(|| Arc::new(out))
}

/// CodeWalker `RenderableLight.Init` + the bone transform of `RenderLights`.
fn model_light(l: &LightAttributes, bone: Option<Mat4>) -> Option<ModelLight> {
    let kind = match l.light_type {
        1 => DeferredLightKind::Point,
        2 => DeferredLightKind::Spot,
        4 => DeferredLightKind::Capsule,
        _ => return None,
    };
    let (mut pos, mut dir, mut ext) = (l.position, l.direction, l.extent);
    if let Some(m) = bone {
        pos = m.transform_point3(pos);
        dir = m.transform_vector3(dir);
        ext = m.transform_vector3(ext);
    }
    let k = 2.0 * l.intensity / 255.0;
    let (capsule_extent, direction) = if kind == DeferredLightKind::Capsule {
        (ext.length() * 2.0, ext.try_normalize().unwrap_or(Vec3::X))
    } else {
        (0.0, dir.try_normalize().unwrap_or(-Vec3::Z))
    };
    let (a, b) = (l.cone_inner_angle, l.cone_outer_angle);
    Some(ModelLight {
        kind,
        position: pos,
        direction,
        colour: Vec3::new(l.color_r as f32, l.color_g as f32, l.color_b as f32) * k,
        falloff: l.falloff,
        falloff_exponent: l.falloff_exponent,
        cone_inner: a.min(b) * 0.017_453_29,
        cone_outer: a.max(b) * 0.017_453_29,
        capsule_extent,
    })
}

/// The lights of an instance placed by `transform`, appended to `out` (only those within
/// `range` of `cam`, counting the falloff radius).
pub fn world_lights(
    extras: &ModelExtras,
    transform: &Mat4,
    cam: Vec3,
    range: f32,
    out: &mut Vec<(f32, DeferredLight)>,
) {
    for l in &extras.lights {
        let position = transform.transform_point3(l.position);
        let d = position.distance(cam);
        if d > range + l.falloff {
            continue;
        }
        let direction = transform
            .transform_vector3(l.direction)
            .try_normalize()
            .unwrap_or(l.direction);
        out.push((
            d,
            DeferredLight {
                kind: l.kind,
                position,
                direction,
                colour: l.colour,
                falloff: l.falloff,
                falloff_exponent: l.falloff_exponent,
                cone_inner: l.cone_inner,
                cone_outer: l.cone_outer,
                capsule_extent: l.capsule_extent,
            },
        ));
    }
}

/// CodeWalker `RenderSkeletons`: a red / green / blue star at every bone and a line from the
/// parent bone to the bone, drawn without depth test.
pub fn skeleton_lines(scene: &mut Scene, extras: &ModelExtras, transform: &Mat4, cam: Vec3) {
    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    for (m, parent) in &extras.bones {
        let world = *transform * *m;
        let origin = world.transform_point3(Vec3::ZERO);
        let size = origin.distance(cam) * 0.011;
        // the star axes follow the bone orientation (and scale) like `AnimTransform.MultiplyW`
        for (axis, col) in [(Vec3::X, RED), (Vec3::Y, GREEN), (Vec3::Z, BLUE)] {
            let a = (*transform * *m).transform_point3(axis * size);
            let b = (*transform * *m).transform_point3(-axis * size);
            scene.overlay_lines.push(LineVertex::new(a, col));
            scene.overlay_lines.push(LineVertex::new(b, col));
        }
        if let Some(p) = parent
            && let Some((pm, _)) = extras.bones.get(*p)
        {
            let pw = (*transform * *pm).transform_point3(Vec3::ZERO);
            scene.overlay_lines.push(LineVertex::new(pw, GREEN));
            scene.overlay_lines.push(LineVertex::new(origin, BLUE));
        }
    }
}

/// The tangents, second colour set and texture coordinate sets of the meshes of the first LOD
/// that has models, in the mesh order of `ConvertedDrawable::take_model_input` (the render modes
/// need them; see `Renderer::upload_model_with_extras`). Geometries `keep` rejects were left out
/// of the model too.
pub fn mesh_extras(
    base: &DrawableBase,
    lod: usize,
    mesh_count: usize,
    keep: &dyn Fn(&cw_resource::drawable::DrawableGeometry) -> bool,
) -> Vec<MeshExtras> {
    let mut out = Vec::with_capacity(mesh_count);
    for m in base.models_for_lod(LODS[lod]) {
        for g in &m.geometries {
            if !keep(g) {
                continue;
            }
            let Ok(md) = g.decode_mesh() else { continue };
            if md.positions.is_empty() {
                continue;
            }
            let [_, uvs1, uvs2, ..] = md.texcoords;
            out.push(MeshExtras {
                tangents: md.tangents,
                colours1: md.colours1,
                uvs1,
                uvs2,
            });
        }
    }
    out.truncate(mesh_count);
    out
}

/// Run the overlays. With a depth clip option off (CodeWalker `Renderer.renderboundsclip`,
/// `ShaderManager.PathsDepthClip`) the entity bounds / the path overlay are gathered in a
/// second pass and drawn without depth test; everything else is drawn as usual.
pub fn update_overlays(
    overlays: &mut Overlays,
    ctx: &OverlayCtx,
    scene: &mut Scene,
    paths_depth_clip: bool,
    bounds_depth_clip: bool,
) {
    let saved = overlays.opts.clone();
    let paths_split = !paths_depth_clip && saved.paths;
    let bounds_split = !bounds_depth_clip && (saved.entity_bounds || saved.entity_spheres);
    if !paths_split && !bounds_split {
        overlays.update(ctx, scene);
        return;
    }
    let forced = overlays.force_collision;
    if paths_split {
        overlays.opts.paths = false;
    }
    if bounds_split {
        overlays.opts.entity_bounds = false;
        overlays.opts.entity_spheres = false;
    }
    overlays.update(ctx, scene);
    let first = std::mem::take(&mut overlays.frame);
    // second pass: only the split overlays, nothing else streams or draws
    overlays.opts = OverlayOptions {
        paths: paths_split,
        entity_bounds: bounds_split && saved.entity_bounds,
        entity_spheres: bounds_split && saved.entity_spheres,
        bounds_range: saved.bounds_range,
        selection_bounds: false,
        widget: false,
        ..OverlayOptions::default()
    };
    overlays.force_collision = false;
    let ctx2 = OverlayCtx {
        world: ctx.world,
        cache: ctx.cache,
        cam: ctx.cam,
        entities: if bounds_split { ctx.entities } else { &[] },
        mode: SelectionMode::Entity,
    };
    let mut tmp = Scene::default();
    overlays.update(&ctx2, &mut tmp);
    let second = std::mem::take(&mut overlays.frame);
    overlays.frame = first;
    if overlays.frame.ynds.is_empty() {
        overlays.frame.ynds = second.ynds;
    }
    overlays.opts = saved;
    overlays.force_collision = forced;
    scene.overlay_lines.extend(tmp.lines);
    scene.triangles.extend(tmp.triangles);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_conversion() {
        let l = LightAttributes {
            light_type: 2,
            color_r: 255,
            color_g: 128,
            color_b: 0,
            intensity: 5.0,
            falloff: 12.0,
            cone_inner_angle: 40.0,
            cone_outer_angle: 20.0,
            direction: Vec3::new(0.0, 0.0, -2.0),
            position: Vec3::new(1.0, 2.0, 3.0),
            ..Default::default()
        };
        let m = model_light(&l, None).unwrap();
        assert!((m.colour.x - 10.0).abs() < 1e-4);
        assert!(m.cone_inner < m.cone_outer);
        assert!((m.direction.z + 1.0).abs() < 1e-5);
        let mut out = Vec::new();
        let ex = ModelExtras {
            bones: Vec::new(),
            lights: vec![m],
        };
        world_lights(
            &ex,
            &Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0)),
            Vec3::ZERO,
            50.0,
            &mut out,
        );
        assert_eq!(out.len(), 1);
        assert!((out[0].1.position.x - 11.0).abs() < 1e-4);
        out.clear();
        world_lights(
            &ex,
            &Mat4::IDENTITY,
            Vec3::new(500.0, 0.0, 0.0),
            50.0,
            &mut out,
        );
        assert!(out.is_empty());
        let mut l2 = l.clone();
        l2.light_type = 9;
        assert!(model_light(&l2, None).is_none());
    }

    #[test]
    fn skeleton_has_star_and_link() {
        let ex = ModelExtras {
            bones: vec![
                (Mat4::IDENTITY, None),
                (Mat4::from_translation(Vec3::Z), Some(0)),
            ],
            lights: Vec::new(),
        };
        let mut s = Scene::default();
        skeleton_lines(&mut s, &ex, &Mat4::IDENTITY, Vec3::new(0.0, -10.0, 0.0));
        // 2 bones x 3 star lines + 1 link, 2 vertices each
        assert_eq!(s.overlay_lines.len(), (2 * 3 + 1) * 2);
    }
}
