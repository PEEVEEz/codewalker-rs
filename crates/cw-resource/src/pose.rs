//! Skeleton animation evaluation: a [`Clip`]/[`Animation`] sampled at a time gives per-bone local
//! transforms, absolute (model space) transforms and skinning matrices. Port of
//! `Renderable.UpdateAnim` / `Bone.UpdateAnimTransform` / `Skeleton.UpdateBoneTransforms`.
//!
//! Matrices are glam column vector form (`Mat4::from_cols_array` over the file floats), so
//! `abs = parent_abs * local` and `skin = abs * inverse_bind`.

use std::collections::HashMap;

use cw_core::glam::{EulerRot, Mat4, Quat, Vec3};

use crate::clip::{Animation, Clip};
use crate::drawable::Skeleton;
use crate::expression::Expression;

/// Animated state of a skeleton: local rotation/translation/scale of every bone (file order).
#[derive(Clone, Debug)]
pub struct SkeletonPose {
    /// Animated local rotation per bone (`AnimRotation`).
    pub rotation: Vec<Quat>,
    /// Animated local translation per bone (`AnimTranslation`).
    pub translation: Vec<Vec3>,
    /// Animated local scale per bone (`AnimScale`).
    pub scale: Vec<Vec3>,
    /// Bind pose local rotation per bone.
    bind_rotation: Vec<Quat>,
    /// Bind pose local translation per bone.
    bind_translation: Vec<Vec3>,
    /// Bind pose local scale per bone.
    bind_scale: Vec<Vec3>,
    parents: Vec<Option<usize>>,
    tags: Vec<u16>,
    tag_map: HashMap<u16, usize>,
    inv_bind: Vec<Mat4>,
    abs: Vec<Mat4>,
    skin: Vec<Mat4>,
    /// Accumulated root motion translation (tracks 5) of the last evaluation.
    pub root_motion_position: Vec3,
    /// Accumulated root motion rotation (tracks 6) of the last evaluation.
    pub root_motion_rotation: Quat,
    /// Apply root motion to the bone with tag 0 in [`SkeletonPose::update`].
    pub enable_root_motion: bool,
}

/// `Bone.UpdateAnimTransform`: `AffineTransformation(1, rot, trans)` then the diagonal multiplied
/// by the scale (`ScaleVector *= AnimScale` only touches M11, M22, M33).
fn local_matrix(r: Quat, t: Vec3, s: Vec3) -> Mat4 {
    let mut m = Mat4::from_rotation_translation(r, t);
    m.x_axis.x *= s.x;
    m.y_axis.y *= s.y;
    m.z_axis.z *= s.z;
    m
}

impl SkeletonPose {
    /// Pose in the skeleton's bind pose.
    pub fn new(skel: &Skeleton) -> Self {
        let n = skel.bones.len();
        let bind = skel.bind_pose_matrices();
        let rotation: Vec<Quat> = skel.bones.iter().map(|b| b.rotation).collect();
        let translation: Vec<Vec3> = skel.bones.iter().map(|b| b.translation).collect();
        let scale: Vec<Vec3> = skel.bones.iter().map(|b| b.scale).collect();
        let tags: Vec<u16> = skel.bones.iter().map(|b| b.tag).collect();
        let mut tag_map = HashMap::new();
        for (i, t) in tags.iter().enumerate() {
            tag_map.insert(*t, i);
        }
        let mut p = Self {
            bind_rotation: rotation.clone(),
            bind_translation: translation.clone(),
            bind_scale: scale.clone(),
            rotation,
            translation,
            scale,
            parents: (0..n).map(|i| skel.parent_of(i)).collect(),
            tags,
            tag_map,
            inv_bind: (0..n).map(|i| skel.bind_inverse(i, &bind)).collect(),
            abs: vec![Mat4::IDENTITY; n],
            skin: vec![Mat4::IDENTITY; n],
            root_motion_position: Vec3::ZERO,
            root_motion_rotation: Quat::IDENTITY,
            enable_root_motion: false,
        };
        p.update();
        p
    }

    /// Number of bones.
    pub fn len(&self) -> usize {
        self.abs.len()
    }

    /// True without bones.
    pub fn is_empty(&self) -> bool {
        self.abs.is_empty()
    }

    /// Absolute (model space) transform of every bone (`AnimTransform`).
    pub fn abs(&self) -> &[Mat4] {
        &self.abs
    }

    /// Skinning matrices (`SkinTransform`): `abs * inverse_bind`, to be used directly as the
    /// skinning palette (index by skeleton bone index; geometry `bone_ids` remap into it).
    pub fn skin(&self) -> &[Mat4] {
        &self.skin
    }

    /// Parent bone index.
    pub fn parent_of(&self, i: usize) -> Option<usize> {
        self.parents.get(i).copied().flatten()
    }

    /// Bone index for a bone tag.
    pub fn bone_index(&self, tag: u16) -> Option<usize> {
        self.tag_map.get(&tag).copied()
    }

    /// Back to the bind pose (`ResetBoneTransforms`).
    pub fn reset(&mut self) {
        self.rotation.clone_from(&self.bind_rotation);
        self.translation.clone_from(&self.bind_translation);
        self.scale.clone_from(&self.bind_scale);
        self.root_motion_position = Vec3::ZERO;
        self.root_motion_rotation = Quat::IDENTITY;
        self.update();
    }

    /// Apply one animation sampled at `t` seconds (`UpdateAnim(anim, t)`). Does not recompute
    /// the matrices; call [`SkeletonPose::update`] after applying everything. `expression` maps
    /// face tracks (24..26) to their target bones.
    pub fn apply_animation(&mut self, anim: &Animation, t: f32, expression: Option<&Expression>) {
        if anim.bone_ids.is_empty() || anim.sequences.is_empty() {
            return;
        }
        let frame = anim.frame_position(t);
        let interpolate = true;
        for (i, id) in anim.bone_ids.iter().enumerate() {
            let mut bone_id = id.bone_id;
            let track = id.track;
            if let Some(e) = expression
                && (24..=26).contains(&track)
                && let Some(m) = e.map_track(bone_id, track, id.unk0)
            {
                bone_id = m.bone_id;
            }
            let Some(&b) = self.tag_map.get(&bone_id) else {
                continue;
            };
            match track {
                0 => self.translation[b] = anim.evaluate_vector4(&frame, i, interpolate).truncate(),
                1 => self.rotation[b] = anim.evaluate_quaternion(&frame, i, interpolate),
                2 => self.scale[b] = anim.evaluate_vector4(&frame, i, interpolate).truncate(),
                5 => {
                    self.root_motion_position +=
                        anim.evaluate_vector4(&frame, i, interpolate).truncate()
                }
                6 => self.root_motion_rotation *= anim.evaluate_quaternion(&frame, i, interpolate),
                24 => {
                    let v = anim.evaluate_vector4(&frame, i, interpolate);
                    let fv = Vec3::new(0.0, v.x * 0.005, 0.0);
                    self.translation[b] = self.bind_translation[b] + self.rotation[b] * fv;
                }
                25 => {
                    let v = anim.evaluate_vector4(&frame, i, interpolate);
                    let mult = -0.314_159_27;
                    // SharpDX RotationYawPitchRoll(yaw = z, pitch = y, roll = x)
                    let q = Quat::from_euler(EulerRot::YXZ, v.z * mult, v.y * mult, v.x * mult);
                    self.rotation[b] = self.bind_rotation[b] * q;
                }
                26 => {
                    let q = anim.evaluate_quaternion(&frame, i, interpolate);
                    self.rotation[b] = self.bind_rotation[b] * q;
                }
                _ => {}
            }
        }
    }

    /// Apply a clip at `time` seconds since the start (`UpdateAnim(cme)`): a single animation or
    /// every animation of an animation list. Resets the root motion accumulators first.
    pub fn apply_clip(&mut self, clip: &Clip, time: f64, expression: Option<&Expression>) {
        self.root_motion_position = Vec3::ZERO;
        self.root_motion_rotation = Quat::IDENTITY;
        for (anim, t) in clip.animations_at(time) {
            self.apply_animation(anim, t, expression);
        }
    }

    /// Recompute absolute and skinning matrices from the animated local values, including the
    /// thigh roll bone fix and optional root motion.
    pub fn update(&mut self) {
        let n = self.abs.len();
        // thigh roll bones copy the rotation of their thigh
        for i in 0..n {
            let tag = match self.tags[i] {
                23639 => 58271, // RB_L_ThighRoll: SKEL_L_Thigh
                6442 => 51826,  // RB_R_ThighRoll: SKEL_R_Thigh
                t => t,
            };
            if tag != self.tags[i]
                && self.parents[i].map(|p| self.tags[p]) != Some(tag)
                && let Some(&o) = self.tag_map.get(&tag)
            {
                self.rotation[i] = self.rotation[o];
            }
        }
        if self.enable_root_motion
            && let Some(&b) = self.tag_map.get(&0)
        {
            self.translation[b] =
                self.root_motion_position + self.root_motion_rotation * self.translation[b];
            self.rotation[b] = self.root_motion_rotation * self.rotation[b];
        }
        let mut done = vec![false; n];
        for i in 0..n {
            // resolve ancestors first (parents may come after children in odd files)
            let mut chain = Vec::new();
            let mut cur = Some(i);
            while let Some(k) = cur {
                if done[k] || chain.len() > n {
                    break;
                }
                chain.push(k);
                cur = self.parents[k];
            }
            for &k in chain.iter().rev() {
                let local = local_matrix(self.rotation[k], self.translation[k], self.scale[k]);
                self.abs[k] = match self.parents[k] {
                    Some(p) => self.abs[p] * local,
                    None => local,
                };
                self.skin[k] = self.abs[k] * self.inv_bind[k];
                done[k] = true;
            }
        }
    }

    /// Evaluate a clip from the bind pose in one call: reset, apply, update.
    pub fn evaluate(&mut self, clip: &Clip, time: f64, expression: Option<&Expression>) {
        self.reset();
        self.apply_clip(clip, time, expression);
        self.update();
    }

    /// Skinning palette for a geometry: `skin[bone_ids[k]]` for each local index `k`
    /// (`Renderable.UpdateBoneTransforms`). Indices out of range give identity.
    pub fn geometry_palette(&self, bone_ids: &[u16]) -> Vec<Mat4> {
        bone_ids
            .iter()
            .map(|&id| {
                self.skin
                    .get(id as usize)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawable::Bone;

    fn skel() -> Skeleton {
        let mk = |tag, parent: i16, t: Vec3| Bone {
            rotation: Quat::IDENTITY,
            translation: t,
            scale: Vec3::ONE,
            parent_index: parent,
            tag,
            index: 0,
            ..Default::default()
        };
        let bones = vec![
            mk(0, -1, Vec3::ZERO),
            mk(10, 0, Vec3::new(0.0, 0.0, 1.0)),
            mk(11, 1, Vec3::new(0.0, 0.0, 1.0)),
        ];
        let n = bones.len();
        let mut s = Skeleton {
            bones,
            parent_indices: vec![-1, 0, 1],
            ..Default::default()
        };
        let bind = s.bind_pose_matrices();
        s.transformations_inverted = bind.iter().map(|m| m.inverse()).collect();
        assert_eq!(s.bones.len(), n);
        s
    }

    #[test]
    fn bind_pose_skin_is_identity() {
        let s = skel();
        let p = SkeletonPose::new(&s);
        for m in p.skin() {
            assert!(m.abs_diff_eq(Mat4::IDENTITY, 1e-5));
        }
        for m in s.skin_matrices() {
            assert!(m.abs_diff_eq(Mat4::IDENTITY, 1e-5));
        }
    }

    #[test]
    fn rotated_bone_moves_child_not_parent() {
        let s = skel();
        let mut p = SkeletonPose::new(&s);
        // bend bone 1 by 90 degrees around X: its child (at +Z) moves to -Y
        p.rotation[1] = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        p.update();
        let child_pos = p.abs()[2].w_axis.truncate();
        assert!(
            (child_pos - Vec3::new(0.0, -1.0, 1.0)).length() < 1e-5,
            "{child_pos}"
        );
        // the skin matrix of bone 2 maps its bind position to the posed position
        let bind_child = Vec3::new(0.0, 0.0, 2.0);
        let posed = p.skin()[2].transform_point3(bind_child);
        assert!(
            (posed - Vec3::new(0.0, -1.0, 1.0)).length() < 1e-5,
            "{posed}"
        );
        // bone 0 and bone 1's origin are unchanged
        assert!(p.skin()[0].abs_diff_eq(Mat4::IDENTITY, 1e-5));
        assert!(
            p.skin()[1]
                .transform_point3(Vec3::new(0.0, 0.0, 1.0))
                .abs_diff_eq(Vec3::new(0.0, 0.0, 1.0), 1e-5)
        );
        p.reset();
        assert!(p.skin()[2].abs_diff_eq(Mat4::IDENTITY, 1e-5));
    }
}
