//! Drawables (YDR) and drawable dictionaries (YDD): models, geometries,
//! skeletons, joints and lights. Port of `Drawable.cs`, `YdrFile.cs` and
//! `YddFile.cs`.
//!
//! Legacy (gen8) and gen9 (Enhanced) resources are both supported; gen9 is chosen
//! from the resource version (YDR 154/159, YDD 159).
//!
//! ```ignore
//! let drawable = Drawable::from_resource(&raw)?;
//! for model in drawable.all_models() {
//!     for geom in &model.geometries {
//!         let mesh = geom.decode_mesh()?;        // positions, normals, uvs, indices ...
//!         let shader = drawable.shader_for(geom); // ShaderFx with texture parameters
//!     }
//! }
//! ```

use std::collections::HashMap;
use std::ops::Deref;

use cw_core::error::ResultExt;
use cw_core::glam::{Mat4, Quat, Vec3, Vec4};
use cw_core::{Error, JenkIndex, MetaHash, RawResource, Result, joaat_lower};

use crate::base::{Aabb, ListHeader, PgDictionaryHeader, ResourceFileBase};
use crate::bounds::Bounds;
use crate::reader::{ResCursor, ResRead, ResourceReader};
use crate::shader::{ShaderFx, ShaderGroup};
use crate::vertex::{IndexBuffer, MeshData, VertexBuffer, VertexDeclaration, decode_vertices};

/// Resource versions that denote gen9 (Enhanced) drawables: YDR 154/159, YDD 159.
const GEN9_YDR_VERSIONS: [u32; 2] = [154, 159];
const GEN9_YDD_VERSIONS: [u32; 1] = [159];

/// Resource version of a legacy YDR/YDD.
pub const YDR_VERSION: u32 = 165;

/// Is `version` one of the given gen9 resource versions?
pub(crate) fn is_gen9_version(version: u32, gen9_versions: &[u32]) -> bool {
    gen9_versions.contains(&version)
}

// ---------------------------------------------------------------------------------------------
// Skeleton
// ---------------------------------------------------------------------------------------------

/// `Bone` (80 bytes).
#[derive(Clone, Debug, Default)]
pub struct Bone {
    /// Local rotation.
    pub rotation: Quat,
    /// Local translation.
    pub translation: Vec3,
    /// Unknown at 0x1C.
    pub unknown_1ch: u32,
    /// Local scale.
    pub scale: Vec3,
    /// Unknown at 0x2C (1.0).
    pub unknown_2ch: f32,
    /// Next sibling bone index.
    pub next_sibling_index: i16,
    /// Parent bone index (-1 for roots).
    pub parent_index: i16,
    /// Unknown at 0x34.
    pub unknown_34h: u32,
    /// Pointer to the name.
    pub name_pointer: u64,
    /// `EBoneFlags` bits.
    pub flags: u16,
    /// Bone index.
    pub index: i16,
    /// Bone tag (id).
    pub tag: u16,
    /// Copy of the index.
    pub index2: i16,
    /// Unknown at 0x48.
    pub unknown_48h: u64,
    /// Bone name.
    pub name: String,
    /// The rotation exactly as stored (not normalised); zero means "use [`Self::rotation`]".
    pub rotation_raw: Vec4,
    /// Fourth column of the skeleton's transformation matrix for this bone (`TransformUnk`);
    /// needed to rebuild the transformations when writing.
    pub transform_unk: Vec4,
}

impl Bone {
    /// Local transform matrix (scale, rotation, translation).
    pub fn local_transform(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

impl ResRead for Bone {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let q = c.vec4()?;
        let rotation = if q.length_squared() > 0.0 {
            Quat::from_vec4(q).normalize()
        } else {
            Quat::IDENTITY
        };
        let translation = c.vec3()?;
        let unknown_1ch = c.u32()?;
        let scale = c.vec3()?;
        let unknown_2ch = c.f32()?;
        let next_sibling_index = c.i16()?;
        let parent_index = c.i16()?;
        let unknown_34h = c.u32()?;
        let name_pointer = c.u64()?;
        let flags = c.u16()?;
        let index = c.i16()?;
        let tag = c.u16()?;
        let index2 = c.i16()?;
        let unknown_48h = c.u64()?;
        let name = c.r.string_at(name_pointer)?;
        if !name.is_empty() {
            JenkIndex::global().ensure(&name);
        }
        Ok(Self {
            rotation,
            translation,
            unknown_1ch,
            scale,
            unknown_2ch,
            next_sibling_index,
            parent_index,
            unknown_34h,
            name_pointer,
            flags,
            index,
            tag,
            index2,
            unknown_48h,
            name,
            rotation_raw: q,
            transform_unk: Vec4::ZERO,
        })
    }
}

/// `SkeletonBoneTag` (16 bytes): entry of the tag -> index hash table.
#[derive(Clone, Copy, Debug, Default)]
pub struct SkeletonBoneTag {
    /// Bone tag.
    pub bone_tag: u32,
    /// Bone index.
    pub bone_index: u32,
    /// Pointer to the next entry in the bucket chain.
    pub next_pointer: u64,
}

impl ResRead for SkeletonBoneTag {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            bone_tag: c.u32()?,
            bone_index: c.u32()?,
            next_pointer: c.u64()?,
        })
    }
}

/// `Skeleton` (112 bytes).
#[derive(Clone, Debug, Default)]
pub struct Skeleton {
    /// Virtual function table.
    pub vft: u32,
    /// Unknown at 0x04.
    pub unknown_4h: u32,
    /// Unknown at 0x08.
    pub unknown_8h: u64,
    /// Pointer to the bone tag bucket array.
    pub bone_tags_pointer: u64,
    /// Bucket capacity.
    pub bone_tags_capacity: u16,
    /// Bone tag count.
    pub bone_tags_count: u16,
    /// Unknown flags at 0x1C.
    pub unknown_1ch: u32,
    /// Pointer to the bones (+16 header).
    pub bones_pointer: u64,
    /// Pointer to inverted (bind) transforms.
    pub transformations_inverted_pointer: u64,
    /// Pointer to transforms.
    pub transformations_pointer: u64,
    /// Pointer to parent indices.
    pub parent_indices_pointer: u64,
    /// Pointer to child indices.
    pub child_indices_pointer: u64,
    /// Unknown at 0x48.
    pub unknown_48h: u64,
    /// Unknown hash at 0x50.
    pub unknown_50h: MetaHash,
    /// Unknown hash at 0x54.
    pub unknown_54h: MetaHash,
    /// Unknown hash at 0x58.
    pub unknown_58h: MetaHash,
    /// Unknown at 0x5C (1).
    pub unknown_5ch: u16,
    /// Number of bones.
    pub bones_count: u16,
    /// Number of child indices.
    pub child_indices_count: u16,
    /// Unknown at 0x62.
    pub unknown_62h: u16,
    /// Unknown at 0x64.
    pub unknown_64h: u32,
    /// Unknown at 0x68.
    pub unknown_68h: u64,
    /// Bone tag table entries (bucket chains flattened).
    pub bone_tags: Vec<SkeletonBoneTag>,
    /// Bones in file order.
    pub bones: Vec<Bone>,
    /// Inverse bind transforms per bone.
    pub transformations_inverted: Vec<Mat4>,
    /// Transforms per bone (column 3 is "unknown" in CodeWalker).
    pub transformations: Vec<Mat4>,
    /// Parent index per bone.
    pub parent_indices: Vec<i16>,
    /// Child -> parent index pairs.
    pub child_indices: Vec<i16>,
    /// Number of entries of every bone tag bucket chain (`bone_tags_capacity` buckets, in the
    /// order [`Self::bone_tags`] lists them). Empty if unknown (the writer then rebuilds the table).
    pub bone_tag_buckets: Vec<u16>,
    /// The three unknown words of the 16 byte `SkeletonBonesBlock` header (after the count).
    pub bones_header_unknown: [u32; 3],
}

impl Skeleton {
    /// Index of the bone with the given tag.
    pub fn bone_index_by_tag(&self, tag: u16) -> Option<usize> {
        self.bones.iter().position(|b| b.tag == tag)
    }

    /// Bone with the given tag.
    pub fn bone_by_tag(&self, tag: u16) -> Option<&Bone> {
        self.bones.iter().find(|b| b.tag == tag)
    }

    /// Bone with the given name (case-insensitive).
    pub fn bone_by_name(&self, name: &str) -> Option<&Bone> {
        self.bones
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(name))
    }

    /// Parent index of bone `i` (from the parent index array, falling back to the bone's own field).
    pub fn parent_of(&self, i: usize) -> Option<usize> {
        let p = self
            .parent_indices
            .get(i)
            .copied()
            .or_else(|| self.bones.get(i).map(|b| b.parent_index))?;
        (p >= 0 && (p as usize) < self.bones.len()).then_some(p as usize)
    }

    /// Absolute bind-pose transform of every bone (local transforms accumulated
    /// along the parent chain; handles files where parents come after children).
    pub fn bind_pose_matrices(&self) -> Vec<Mat4> {
        let n = self.bones.len();
        let mut out: Vec<Option<Mat4>> = vec![None; n];
        for i in 0..n {
            // walk up to the first resolved ancestor (bounded to avoid cycles)
            let mut chain = Vec::new();
            let mut cur = Some(i);
            while let Some(k) = cur {
                if out[k].is_some() || chain.len() > n {
                    break;
                }
                chain.push(k);
                cur = self.parent_of(k);
            }
            let mut base = cur.and_then(|k| out[k]).unwrap_or(Mat4::IDENTITY);
            for &k in chain.iter().rev() {
                base *= self.bones[k].local_transform();
                out[k] = Some(base);
            }
        }
        out.into_iter()
            .map(|m| m.unwrap_or(Mat4::IDENTITY))
            .collect()
    }

    /// Skinning matrices for the bind pose, per bone (`abs * bind_inverse`, identity for a valid
    /// skeleton). Uses the stored inverse bind transforms when present.
    pub fn skin_matrices(&self) -> Vec<Mat4> {
        let abs = self.bind_pose_matrices();
        self.skin_matrices_for(&abs)
    }

    /// Skinning matrices for an arbitrary pose: `pose_abs[i] * bind_inverse[i]` in glam's column
    /// vector form (CodeWalker's row vector `BindTransformInv * AnimTransform`). `pose_abs` holds
    /// the absolute (model space) transform of every bone in the pose.
    pub fn skin_matrices_for(&self, pose_abs: &[Mat4]) -> Vec<Mat4> {
        let bind = self.bind_pose_matrices();
        pose_abs
            .iter()
            .enumerate()
            .map(|(i, m)| *m * self.bind_inverse(i, &bind))
            .collect()
    }

    /// Inverse bind transform of bone `i` (stored one with `M44 = 1`, else the inverse of `bind[i]`).
    pub fn bind_inverse(&self, i: usize, bind: &[Mat4]) -> Mat4 {
        match self.transformations_inverted.get(i) {
            Some(m) => {
                let mut m = *m;
                m.w_axis.w = 1.0;
                m
            }
            None => bind.get(i).copied().unwrap_or(Mat4::IDENTITY).inverse(),
        }
    }
}

impl ResRead for Skeleton {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let vft = c.u32()?;
        let unknown_4h = c.u32()?;
        let unknown_8h = c.u64()?;
        let bone_tags_pointer = c.u64()?;
        let bone_tags_capacity = c.u16()?;
        let bone_tags_count = c.u16()?;
        let unknown_1ch = c.u32()?;
        let bones_pointer = c.u64()?;
        let transformations_inverted_pointer = c.u64()?;
        let transformations_pointer = c.u64()?;
        let parent_indices_pointer = c.u64()?;
        let child_indices_pointer = c.u64()?;
        let unknown_48h = c.u64()?;
        let unknown_50h = MetaHash(c.u32()?);
        let unknown_54h = MetaHash(c.u32()?);
        let unknown_58h = MetaHash(c.u32()?);
        let unknown_5ch = c.u16()?;
        let bones_count = c.u16()?;
        let child_indices_count = c.u16()?;
        let unknown_62h = c.u16()?;
        let unknown_64h = c.u32()?;
        let unknown_68h = c.u64()?;

        let r = c.r;
        // bone tag buckets: array of pointers to chains
        let mut bone_tags = Vec::new();
        let mut bone_tag_buckets = Vec::new();
        for p in r.u64s(bone_tags_pointer, bone_tags_capacity as usize)? {
            let mut next = p;
            let before = bone_tags.len();
            while next != 0 && bone_tags.len() < 0x10000 {
                let t = r.read_req::<SkeletonBoneTag>(next)?;
                next = t.next_pointer;
                bone_tags.push(t);
            }
            bone_tag_buckets.push((bone_tags.len() - before).min(u16::MAX as usize) as u16);
        }
        let n = bones_count as usize;
        let mut bones = Vec::with_capacity(n);
        let mut bones_header_unknown = [0u32; 3];
        if bones_pointer != 0 && n > 0 {
            // SkeletonBonesBlock: 16 byte header, then the bones inline
            let mut bc = r.at(bones_pointer - 16);
            bc.skip(4);
            for u in &mut bones_header_unknown {
                *u = bc.u32()?;
            }
            for _ in 0..n {
                bones.push(Bone::read(&mut bc)?);
            }
        }
        let transformations_inverted = r.read_array::<Mat4>(transformations_inverted_pointer, n)?;
        let transformations = r.read_array::<Mat4>(transformations_pointer, n)?;
        // TransformUnk: column 4 (M14, M24, M34, M44) of each transformation
        if transformations.len() == bones.len() {
            for (b, m) in bones.iter_mut().zip(&transformations) {
                b.transform_unk = Vec4::new(m.x_axis.w, m.y_axis.w, m.z_axis.w, m.w_axis.w);
            }
        }
        let parent_indices = r.i16s(parent_indices_pointer, n)?;
        let child_indices = r.i16s(child_indices_pointer, child_indices_count as usize)?;
        Ok(Self {
            vft,
            unknown_4h,
            unknown_8h,
            bone_tags_pointer,
            bone_tags_capacity,
            bone_tags_count,
            unknown_1ch,
            bones_pointer,
            transformations_inverted_pointer,
            transformations_pointer,
            parent_indices_pointer,
            child_indices_pointer,
            unknown_48h,
            unknown_50h,
            unknown_54h,
            unknown_58h,
            unknown_5ch,
            bones_count,
            child_indices_count,
            unknown_62h,
            unknown_64h,
            unknown_68h,
            bone_tags,
            bones,
            transformations_inverted,
            transformations,
            parent_indices,
            child_indices,
            bone_tag_buckets,
            bones_header_unknown,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Joints
// ---------------------------------------------------------------------------------------------

/// `JointRotationLimit_s` (192 bytes).
#[derive(Clone, Debug)]
pub struct JointRotationLimit {
    /// Bone id (tag).
    pub bone_id: u16,
    /// Unknown at 0x0A.
    pub unknown_ah: u16,
    /// Minimum rotation (radians).
    pub min: Vec3,
    /// Maximum rotation (radians).
    pub max: Vec3,
    /// The complete raw 192 bytes (all other fields are constants/unknown).
    pub raw: Vec<u8>,
}

impl ResRead for JointRotationLimit {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.bytes(192)?.to_vec();
        let u16_at = |o: usize| u16::from_le_bytes([raw[o], raw[o + 1]]);
        let f32_at = |o: usize| f32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
        Ok(Self {
            bone_id: u16_at(0x08),
            unknown_ah: u16_at(0x0A),
            min: Vec3::new(f32_at(0x5C), f32_at(0x60), f32_at(0x64)),
            max: Vec3::new(f32_at(0x68), f32_at(0x6C), f32_at(0x70)),
            raw,
        })
    }
}

/// `JointTranslationLimit_s` (64 bytes).
#[derive(Clone, Debug, Default)]
pub struct JointTranslationLimit {
    /// Unknown at 0x00.
    pub unknown_0h: u32,
    /// Unknown at 0x04.
    pub unknown_4h: u32,
    /// Bone id (tag).
    pub bone_id: u32,
    /// Minimum translation.
    pub min: Vec3,
    /// Maximum translation.
    pub max: Vec3,
    /// The complete raw 64 bytes.
    pub raw: Vec<u8>,
}

impl ResRead for JointTranslationLimit {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.bytes(64)?.to_vec();
        let u32_at = |o: usize| u32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
        let f32_at = |o: usize| f32::from_bits(u32_at(o));
        Ok(Self {
            unknown_0h: u32_at(0),
            unknown_4h: u32_at(4),
            bone_id: u32_at(8),
            min: Vec3::new(f32_at(0x20), f32_at(0x24), f32_at(0x28)),
            max: Vec3::new(f32_at(0x30), f32_at(0x34), f32_at(0x38)),
            raw,
        })
    }
}

/// `Joints` (64 bytes): joint limits.
#[derive(Clone, Debug, Default)]
pub struct Joints {
    /// Virtual function table.
    pub vft: u32,
    /// Unknown at 0x04.
    pub unknown_4h: u32,
    /// Pointer to rotation limits.
    pub rotation_limits_pointer: u64,
    /// Pointer to translation limits.
    pub translation_limits_pointer: u64,
    /// Rotation limit count.
    pub rotation_limits_count: u16,
    /// Translation limit count.
    pub translation_limits_count: u16,
    /// Rotation limits.
    pub rotation_limits: Vec<JointRotationLimit>,
    /// Translation limits.
    pub translation_limits: Vec<JointTranslationLimit>,
    /// Unknown at 0x08.
    pub unknown_8h: u64,
    /// Unknown at 0x20.
    pub unknown_20h: u64,
    /// Unknown at 0x28.
    pub unknown_28h: u64,
    /// Unknown at 0x34.
    pub unknown_34h: u16,
    /// Unknown at 0x36 (1).
    pub unknown_36h: u16,
    /// Unknown at 0x38.
    pub unknown_38h: u64,
}

impl ResRead for Joints {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let vft = c.u32()?;
        let unknown_4h = c.u32()?;
        let unknown_8h = c.u64()?;
        let rotation_limits_pointer = c.u64()?;
        let translation_limits_pointer = c.u64()?;
        let unknown_20h = c.u64()?;
        let unknown_28h = c.u64()?;
        let rotation_limits_count = c.u16()?;
        let translation_limits_count = c.u16()?;
        let unknown_34h = c.u16()?;
        let unknown_36h = c.u16()?;
        let unknown_38h = c.u64()?;
        let rotation_limits =
            c.r.read_array(rotation_limits_pointer, rotation_limits_count as usize)?;
        let translation_limits = c.r.read_array(
            translation_limits_pointer,
            translation_limits_count as usize,
        )?;
        Ok(Self {
            vft,
            unknown_4h,
            rotation_limits_pointer,
            translation_limits_pointer,
            rotation_limits_count,
            translation_limits_count,
            rotation_limits,
            translation_limits,
            unknown_8h,
            unknown_20h,
            unknown_28h,
            unknown_34h,
            unknown_36h,
            unknown_38h,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Lights
// ---------------------------------------------------------------------------------------------

/// `LightAttributes` (168 bytes): a light attached to a drawable.
#[derive(Clone, Debug, Default)]
pub struct LightAttributes {
    /// Unknown at 0x00.
    pub unknown_0h: u32,
    /// Unknown at 0x04.
    pub unknown_4h: u32,
    /// Position.
    pub position: Vec3,
    /// Unknown at 0x14.
    pub unknown_14h: u32,
    /// Colour R.
    pub color_r: u8,
    /// Colour G.
    pub color_g: u8,
    /// Colour B.
    pub color_b: u8,
    /// Flashiness.
    pub flashiness: u8,
    /// Intensity.
    pub intensity: f32,
    /// Flags.
    pub flags: u32,
    /// Bone id.
    pub bone_id: u16,
    /// Light type: 1 point, 2 spot, 4 capsule.
    pub light_type: u8,
    /// Group id.
    pub group_id: u8,
    /// Time flags.
    pub time_flags: u32,
    /// Falloff.
    pub falloff: f32,
    /// Falloff exponent.
    pub falloff_exponent: f32,
    /// Culling plane normal.
    pub culling_plane_normal: Vec3,
    /// Culling plane offset.
    pub culling_plane_offset: f32,
    /// Shadow blur.
    pub shadow_blur: u8,
    /// Unknown at 0x45.
    pub unknown_45h: u8,
    /// Unknown at 0x46.
    pub unknown_46h: u16,
    /// Unknown at 0x48.
    pub unknown_48h: u32,
    /// Volume intensity.
    pub volume_intensity: f32,
    /// Volume size scale.
    pub volume_size_scale: f32,
    /// Volume outer colour R.
    pub volume_outer_color_r: u8,
    /// Volume outer colour G.
    pub volume_outer_color_g: u8,
    /// Volume outer colour B.
    pub volume_outer_color_b: u8,
    /// Light hash byte.
    pub light_hash: u8,
    /// Volume outer intensity.
    pub volume_outer_intensity: f32,
    /// Corona size.
    pub corona_size: f32,
    /// Volume outer exponent.
    pub volume_outer_exponent: f32,
    /// Light fade distance.
    pub light_fade_distance: u8,
    /// Shadow fade distance.
    pub shadow_fade_distance: u8,
    /// Specular fade distance.
    pub specular_fade_distance: u8,
    /// Volumetric fade distance.
    pub volumetric_fade_distance: u8,
    /// Shadow near clip.
    pub shadow_near_clip: f32,
    /// Corona intensity.
    pub corona_intensity: f32,
    /// Corona Z bias.
    pub corona_z_bias: f32,
    /// Direction.
    pub direction: Vec3,
    /// Tangent.
    pub tangent: Vec3,
    /// Cone inner angle.
    pub cone_inner_angle: f32,
    /// Cone outer angle.
    pub cone_outer_angle: f32,
    /// Extent.
    pub extent: Vec3,
    /// Projected texture hash.
    pub projected_texture_hash: MetaHash,
    /// Unknown at 0xA4.
    pub unknown_a4h: u32,
}

impl ResRead for LightAttributes {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            unknown_0h: c.u32()?,
            unknown_4h: c.u32()?,
            position: c.vec3()?,
            unknown_14h: c.u32()?,
            color_r: c.u8()?,
            color_g: c.u8()?,
            color_b: c.u8()?,
            flashiness: c.u8()?,
            intensity: c.f32()?,
            flags: c.u32()?,
            bone_id: c.u16()?,
            light_type: c.u8()?,
            group_id: c.u8()?,
            time_flags: c.u32()?,
            falloff: c.f32()?,
            falloff_exponent: c.f32()?,
            culling_plane_normal: c.vec3()?,
            culling_plane_offset: c.f32()?,
            shadow_blur: c.u8()?,
            unknown_45h: c.u8()?,
            unknown_46h: c.u16()?,
            unknown_48h: c.u32()?,
            volume_intensity: c.f32()?,
            volume_size_scale: c.f32()?,
            volume_outer_color_r: c.u8()?,
            volume_outer_color_g: c.u8()?,
            volume_outer_color_b: c.u8()?,
            light_hash: c.u8()?,
            volume_outer_intensity: c.f32()?,
            corona_size: c.f32()?,
            volume_outer_exponent: c.f32()?,
            light_fade_distance: c.u8()?,
            shadow_fade_distance: c.u8()?,
            specular_fade_distance: c.u8()?,
            volumetric_fade_distance: c.u8()?,
            shadow_near_clip: c.f32()?,
            corona_intensity: c.f32()?,
            corona_z_bias: c.f32()?,
            direction: c.vec3()?,
            tangent: c.vec3()?,
            cone_inner_angle: c.f32()?,
            cone_outer_angle: c.f32()?,
            extent: c.vec3()?,
            projected_texture_hash: MetaHash(c.u32()?),
            unknown_a4h: c.u32()?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Geometry and models
// ---------------------------------------------------------------------------------------------

/// `DrawableGeometry` (152 bytes + bone ids): one draw call (vertex buffer, index buffer, shader).
#[derive(Clone, Debug, Default)]
pub struct DrawableGeometry {
    /// Virtual function table.
    pub vft: u32,
    /// Unknown at 0x04.
    pub unknown_4h: u32,
    /// Pointer to the vertex buffer.
    pub vertex_buffer_pointer: u64,
    /// Pointer to the index buffer.
    pub index_buffer_pointer: u64,
    /// Index count.
    pub indices_count: u32,
    /// Triangle count.
    pub triangles_count: u32,
    /// Vertex count.
    pub vertices_count: u16,
    /// Indices per primitive (3).
    pub unknown_62h: u16,
    /// Pointer to bone ids.
    pub bone_ids_pointer: u64,
    /// Vertex stride.
    pub vertex_stride: u16,
    /// Bone id count.
    pub bone_ids_count: u16,
    /// Pointer to vertex data.
    pub vertex_data_pointer: u64,
    /// Vertex buffer (declaration + data).
    pub vertex_buffer: Option<VertexBuffer>,
    /// Index buffer.
    pub index_buffer: Option<IndexBuffer>,
    /// Skinned meshes: palette mapping blend indices to skeleton bone indices.
    pub bone_ids: Vec<u16>,
    /// Index into the drawable's `ShaderGroup::shaders` (set from the model's shader mapping).
    pub shader_id: u16,
    /// Bounding box (from the model's bounds data).
    pub aabb: Aabb,
    /// Unknown at 0x08.
    pub unknown_8h: u64,
    /// Unknown at 0x10.
    pub unknown_10h: u64,
    /// Unknown at 0x20.
    pub unknown_20h: u64,
    /// Unknown at 0x28.
    pub unknown_28h: u64,
    /// Unknown at 0x30.
    pub unknown_30h: u64,
    /// Unknown at 0x40.
    pub unknown_40h: u64,
    /// Unknown at 0x48.
    pub unknown_48h: u64,
    /// Unknown at 0x50.
    pub unknown_50h: u64,
    /// Unknown at 0x64.
    pub unknown_64h: u32,
    /// Unknown at 0x74.
    pub unknown_74h: u32,
    /// Unknown at 0x80.
    pub unknown_80h: u64,
    /// Unknown at 0x88.
    pub unknown_88h: u64,
    /// Unknown at 0x90.
    pub unknown_90h: u64,
}

impl DrawableGeometry {
    /// The vertex declaration, if any.
    pub fn vertex_declaration(&self) -> Option<&VertexDeclaration> {
        self.vertex_buffer.as_ref()?.info.as_ref()
    }

    /// Decode the geometry into renderer-friendly vertex attributes and `u32` triangle indices.
    ///
    /// Positions, normals, colours, up to 8 texcoord sets, tangents and
    /// skinning data are decoded from whichever formats the vertex declaration
    /// uses (float, half, packed signed-normalised, colour bytes).
    pub fn decode_mesh(&self) -> Result<MeshData> {
        let vb = self
            .vertex_buffer
            .as_ref()
            .ok_or_else(|| Error::invalid("geometry has no vertex buffer"))?;
        let decl = vb
            .info
            .as_ref()
            .ok_or_else(|| Error::invalid("vertex buffer has no declaration"))?;
        let data = vb
            .data
            .as_ref()
            .ok_or_else(|| Error::invalid("vertex buffer has no data"))?;
        let indices = self
            .index_buffer
            .as_ref()
            .map(|i| i.indices.as_slice())
            .unwrap_or(&[]);
        let mesh = decode_vertices(
            decl,
            &data.bytes,
            data.vertex_stride,
            data.vertex_count,
            indices,
        )?;
        if let Some(&bad) = mesh
            .indices
            .iter()
            .find(|&&i| i as usize >= mesh.positions.len() && !mesh.positions.is_empty())
        {
            return Err(Error::invalid(format!(
                "index {bad} out of range ({} vertices)",
                mesh.positions.len()
            )));
        }
        Ok(mesh)
    }
}

impl ResRead for DrawableGeometry {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let vft = c.u32()?;
        let unknown_4h = c.u32()?;
        let unknown_8h = c.u64()?;
        let unknown_10h = c.u64()?;
        let vertex_buffer_pointer = c.u64()?;
        let unknown_20h = c.u64()?;
        let unknown_28h = c.u64()?;
        let unknown_30h = c.u64()?;
        let index_buffer_pointer = c.u64()?;
        let unknown_40h = c.u64()?;
        let unknown_48h = c.u64()?;
        let unknown_50h = c.u64()?;
        let indices_count = c.u32()?;
        let triangles_count = c.u32()?;
        let mut vertices_count = c.u16()?;
        let unknown_62h = c.u16()?;
        let unknown_64h = c.u32()?;
        let bone_ids_pointer = c.u64()?;
        let vertex_stride = c.u16()?;
        let bone_ids_count = c.u16()?;
        let unknown_74h = c.u32()?;
        let vertex_data_pointer = c.u64()?;
        let unknown_80h = c.u64()?;
        let unknown_88h = c.u64()?;
        let unknown_90h = c.u64()?;
        let vertex_buffer =
            c.r.read_at::<VertexBuffer>(vertex_buffer_pointer)
                .context("reading vertex buffer")?;
        let index_buffer =
            c.r.read_at::<IndexBuffer>(index_buffer_pointer)
                .context("reading index buffer")?;
        let bone_ids = c.r.u16s(bone_ids_pointer, bone_ids_count as usize)?;
        if vertices_count == 0 {
            vertices_count = vertex_buffer
                .as_ref()
                .and_then(|v| v.data.as_ref())
                .map(|d| d.vertex_count.min(u16::MAX as usize) as u16)
                .unwrap_or(0);
        }
        Ok(Self {
            vft,
            unknown_4h,
            vertex_buffer_pointer,
            index_buffer_pointer,
            indices_count,
            triangles_count,
            vertices_count,
            unknown_62h,
            bone_ids_pointer,
            vertex_stride,
            bone_ids_count,
            vertex_data_pointer,
            vertex_buffer,
            index_buffer,
            bone_ids,
            shader_id: 0,
            aabb: Aabb::default(),
            unknown_8h,
            unknown_10h,
            unknown_20h,
            unknown_28h,
            unknown_30h,
            unknown_40h,
            unknown_48h,
            unknown_50h,
            unknown_64h,
            unknown_74h,
            unknown_80h,
            unknown_88h,
            unknown_90h,
        })
    }
}

/// `DrawableModel` (48 bytes): a list of geometries sharing a bone binding.
#[derive(Clone, Debug, Default)]
pub struct DrawableModel {
    /// Virtual function table.
    pub vft: u32,
    /// Unknown at 0x04.
    pub unknown_4h: u32,
    /// Pointer to the geometry pointer array.
    pub geometries_pointer: u64,
    /// Geometry count.
    pub geometries_count1: u16,
    /// Geometry count (copy).
    pub geometries_count2: u16,
    /// Unknown at 0x14.
    pub unknown_14h: u32,
    /// Pointer to the bounds data.
    pub bounds_pointer: u64,
    /// Pointer to the shader mapping.
    pub shader_mapping_pointer: u64,
    /// Skeleton binding: byte 3 bone index, byte 1 "has skin".
    pub skeleton_binding: u32,
    /// Render mask (low byte) and flags (high byte).
    pub render_mask_flags: u16,
    /// Geometry count (copy 3).
    pub geometries_count3: u16,
    /// Shader id per geometry.
    pub shader_mapping: Vec<u16>,
    /// Bounding boxes: model box first (if more than one geometry), then one per geometry.
    pub bounds_data: Vec<Aabb>,
    /// Geometries (null entries are dropped; `shader_id`/`aabb` are filled in).
    pub geometries: Vec<DrawableGeometry>,
    /// Slot index (in the model's geometry/shader mapping arrays) of every entry of
    /// [`Self::geometries`]; lets the writer re-create null geometry slots. Empty = consecutive.
    pub geometry_slots: Vec<u16>,
}

impl DrawableModel {
    /// Bone index this model is bound to.
    pub fn bone_index(&self) -> u8 {
        (self.skeleton_binding >> 24) as u8
    }
    /// 1 if the model is skinned.
    pub fn has_skin(&self) -> u8 {
        (self.skeleton_binding >> 8) as u8
    }
    /// Render mask byte.
    pub fn render_mask(&self) -> u8 {
        self.render_mask_flags as u8
    }
    /// Flags byte.
    pub fn flags(&self) -> u8 {
        (self.render_mask_flags >> 8) as u8
    }
}

impl ResRead for DrawableModel {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let vft = c.u32()?;
        let unknown_4h = c.u32()?;
        let geometries_pointer = c.u64()?;
        let geometries_count1 = c.u16()?;
        let geometries_count2 = c.u16()?;
        let unknown_14h = c.u32()?;
        let bounds_pointer = c.u64()?;
        let shader_mapping_pointer = c.u64()?;
        let skeleton_binding = c.u32()?;
        let render_mask_flags = c.u16()?;
        let geometries_count3 = c.u16()?;
        let r = c.r;
        let n = geometries_count1 as usize;
        let shader_mapping = r.u16s(shader_mapping_pointer, n)?;
        let geom_ptrs = r.u64s(geometries_pointer, n)?;
        let bounds_count = if n > 1 { n + 1 } else { n };
        let bounds_data = r.read_array::<Aabb>(bounds_pointer, bounds_count)?;
        let mut geometries = Vec::with_capacity(n);
        let mut geometry_slots = Vec::with_capacity(n);
        for (i, p) in geom_ptrs.into_iter().enumerate() {
            let Some(mut g) = r
                .read_at::<DrawableGeometry>(p)
                .with_context(|| format!("reading geometry {i}"))?
            else {
                continue;
            };
            geometry_slots.push(i as u16);
            g.shader_id = shader_mapping.get(i).copied().unwrap_or(0);
            g.aabb = if bounds_data.len() > 1 && i + 1 < bounds_data.len() {
                bounds_data[i + 1]
            } else {
                bounds_data.first().copied().unwrap_or_default()
            };
            geometries.push(g);
        }
        Ok(Self {
            vft,
            unknown_4h,
            geometries_pointer,
            geometries_count1,
            geometries_count2,
            unknown_14h,
            bounds_pointer,
            shader_mapping_pointer,
            skeleton_binding,
            render_mask_flags,
            geometries_count3,
            shader_mapping,
            bounds_data,
            geometries,
            geometry_slots,
        })
    }
}

trait WithContext<T> {
    fn with_context(self, f: impl FnOnce() -> String) -> Result<T>;
}
impl<T> WithContext<T> for Result<T> {
    fn with_context(self, f: impl FnOnce() -> String) -> Result<T> {
        self.map_err(|e| Error::Context {
            context: f(),
            source: Box::new(e),
        })
    }
}

/// Level of detail of a model list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lod {
    /// High detail.
    High,
    /// Medium detail.
    Med,
    /// Low detail.
    Low,
    /// Very low detail.
    VLow,
}

/// Models grouped by LOD (`DrawableModelsBlock`).
#[derive(Clone, Debug, Default)]
pub struct DrawableModels {
    /// High detail models.
    pub high: Vec<DrawableModel>,
    /// Medium detail models.
    pub med: Vec<DrawableModel>,
    /// Low detail models.
    pub low: Vec<DrawableModel>,
    /// Very low detail models.
    pub vlow: Vec<DrawableModel>,
    /// Extra list at the start of the models block (should not normally be used).
    pub extra: Vec<DrawableModel>,
    /// Which lists (high, med, low, vlow, extra) exist in the file even when they are empty.
    pub present: [bool; 5],
}

impl DrawableModels {
    /// Models of a LOD level.
    pub fn lod(&self, lod: Lod) -> &[DrawableModel] {
        match lod {
            Lod::High => &self.high,
            Lod::Med => &self.med,
            Lod::Low => &self.low,
            Lod::VLow => &self.vlow,
        }
    }

    fn read_list(r: &ResourceReader<'_>, header_ptr: u64) -> Result<Vec<DrawableModel>> {
        if header_ptr == 0 {
            return Ok(Vec::new());
        }
        let h = r.read_req::<ListHeader>(header_ptr)?;
        // C# reads `capacity` pointers
        let ptrs = r.u64s(h.ptr, h.capacity as usize)?;
        let mut out = Vec::with_capacity(ptrs.len());
        for p in ptrs {
            if let Some(m) = r.read_at::<DrawableModel>(p)? {
                out.push(m);
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------------------------
// DrawableBase / Drawable
// ---------------------------------------------------------------------------------------------

/// Summary of the level-of-detail setup of a drawable (`LodGroup` in GTA terms).
#[derive(Clone, Copy, Debug, Default)]
pub struct LodGroup {
    /// Bounding sphere centre.
    pub bounding_center: Vec3,
    /// Bounding sphere radius.
    pub bounding_sphere_radius: f32,
    /// Bounding box minimum.
    pub bounding_box_min: Vec3,
    /// Bounding box maximum.
    pub bounding_box_max: Vec3,
    /// LOD distances: high, med, low, vlow.
    pub lod_dist: [f32; 4],
    /// Render mask + flags per LOD (low byte flags, next byte render mask).
    pub render_mask_flags: [u32; 4],
}

/// `DrawableBase` (168 bytes): the part shared by `Drawable`, `FragDrawable` and `DrawablePtfx`.
#[derive(Clone, Debug, Default)]
pub struct DrawableBase {
    /// `pgBase` header.
    pub file_base: ResourceFileBase,
    /// Pointer to the shader group.
    pub shader_group_pointer: u64,
    /// Pointer to the skeleton.
    pub skeleton_pointer: u64,
    /// Bounding sphere centre.
    pub bounding_center: Vec3,
    /// Bounding sphere radius.
    pub bounding_sphere_radius: f32,
    /// Bounding box minimum.
    pub bounding_box_min: Vec3,
    /// Unknown at 0x3C.
    pub unknown_3ch: u32,
    /// Bounding box maximum.
    pub bounding_box_max: Vec3,
    /// Unknown at 0x4C.
    pub unknown_4ch: u32,
    /// Pointer to the high detail model list.
    pub models_high_pointer: u64,
    /// Pointer to the medium detail model list.
    pub models_medium_pointer: u64,
    /// Pointer to the low detail model list.
    pub models_low_pointer: u64,
    /// Pointer to the very low detail model list.
    pub models_very_low_pointer: u64,
    /// LOD distance high.
    pub lod_dist_high: f32,
    /// LOD distance medium.
    pub lod_dist_med: f32,
    /// LOD distance low.
    pub lod_dist_low: f32,
    /// LOD distance very low.
    pub lod_dist_vlow: f32,
    /// Render mask/flags high.
    pub render_mask_flags_high: u32,
    /// Render mask/flags medium.
    pub render_mask_flags_med: u32,
    /// Render mask/flags low.
    pub render_mask_flags_low: u32,
    /// Render mask/flags very low.
    pub render_mask_flags_vlow: u32,
    /// Pointer to the joints.
    pub joints_pointer: u64,
    /// Unknown at 0x98.
    pub unknown_98h: u16,
    /// Size of the models block divided by 16.
    pub drawable_models_blocks_size: u16,
    /// Unknown at 0x9C.
    pub unknown_9ch: u32,
    /// Pointer to the models block.
    pub drawable_models_pointer: u64,
    /// Shaders (and embedded texture dictionary pointer).
    pub shader_group: Option<ShaderGroup>,
    /// Skeleton.
    pub skeleton: Option<Skeleton>,
    /// Joint limits.
    pub joints: Option<Joints>,
    /// Models per LOD.
    pub models: DrawableModels,
}

impl DrawableBase {
    /// LOD summary.
    pub fn lod_group(&self) -> LodGroup {
        LodGroup {
            bounding_center: self.bounding_center,
            bounding_sphere_radius: self.bounding_sphere_radius,
            bounding_box_min: self.bounding_box_min,
            bounding_box_max: self.bounding_box_max,
            lod_dist: [
                self.lod_dist_high,
                self.lod_dist_med,
                self.lod_dist_low,
                self.lod_dist_vlow,
            ],
            render_mask_flags: [
                self.render_mask_flags_high,
                self.render_mask_flags_med,
                self.render_mask_flags_low,
                self.render_mask_flags_vlow,
            ],
        }
    }

    /// All models: high, med, low, vlow, extra (`AllModels`).
    pub fn all_models(&self) -> impl Iterator<Item = &DrawableModel> {
        let m = &self.models;
        m.high
            .iter()
            .chain(&m.med)
            .chain(&m.low)
            .chain(&m.vlow)
            .chain(&m.extra)
    }

    /// Models of one LOD level.
    pub fn models_for_lod(&self, lod: Lod) -> &[DrawableModel] {
        self.models.lod(lod)
    }

    /// The shader used by a geometry of this drawable.
    pub fn shader_for(&self, geometry: &DrawableGeometry) -> Option<&ShaderFx> {
        self.shader_group
            .as_ref()?
            .shaders
            .get(geometry.shader_id as usize)
    }

    /// Distinct vertex declarations of all geometries keyed by declaration id (`VertexDecls`).
    pub fn vertex_decls(&self) -> HashMap<u64, VertexDeclaration> {
        let mut map = HashMap::new();
        for m in self.all_models() {
            for g in &m.geometries {
                if let Some(info) = g.vertex_declaration() {
                    map.entry(info.declaration_id()).or_insert(*info);
                }
            }
        }
        map
    }

    /// Bounding box as glam vectors.
    pub fn bounding_box(&self) -> (Vec3, Vec3) {
        (self.bounding_box_min, self.bounding_box_max)
    }

    /// Look up a bone transform index by bone tag in the skeleton.
    pub fn bone_index_by_tag(&self, tag: u16) -> Option<usize> {
        self.skeleton.as_ref()?.bone_index_by_tag(tag)
    }
}

impl ResRead for DrawableBase {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let file_base = c.read::<ResourceFileBase>()?;
        let shader_group_pointer = c.u64()?;
        let skeleton_pointer = c.u64()?;
        let bounding_center = c.vec3()?;
        let bounding_sphere_radius = c.f32()?;
        let bounding_box_min = c.vec3()?;
        let unknown_3ch = c.u32()?;
        let bounding_box_max = c.vec3()?;
        let unknown_4ch = c.u32()?;
        let models_high_pointer = c.u64()?;
        let models_medium_pointer = c.u64()?;
        let models_low_pointer = c.u64()?;
        let models_very_low_pointer = c.u64()?;
        let lod_dist_high = c.f32()?;
        let lod_dist_med = c.f32()?;
        let lod_dist_low = c.f32()?;
        let lod_dist_vlow = c.f32()?;
        let render_mask_flags_high = c.u32()?;
        let render_mask_flags_med = c.u32()?;
        let render_mask_flags_low = c.u32()?;
        let render_mask_flags_vlow = c.u32()?;
        let joints_pointer = c.u64()?;
        let unknown_98h = c.u16()?;
        let drawable_models_blocks_size = c.u16()?;
        let unknown_9ch = c.u32()?;
        let drawable_models_pointer = c.u64()?;

        let r = c.r;
        let shader_group = r
            .read_at::<ShaderGroup>(shader_group_pointer)
            .context("reading shader group")?;
        let skeleton = r
            .read_at::<Skeleton>(skeleton_pointer)
            .context("reading skeleton")?;
        let joints = r
            .read_at::<Joints>(joints_pointer)
            .context("reading joints")?;

        // DrawableModelsBlock: the lists are addressed by the owner's pointers; the block
        // start only matters for the "extra" list.
        let block = if drawable_models_pointer == 0 {
            models_high_pointer
        } else {
            drawable_models_pointer
        };
        let mut models = DrawableModels::default();
        if block != 0 {
            models.high = DrawableModels::read_list(&r, models_high_pointer)
                .context("reading high models")?;
            models.med = DrawableModels::read_list(&r, models_medium_pointer)
                .context("reading medium models")?;
            models.low =
                DrawableModels::read_list(&r, models_low_pointer).context("reading low models")?;
            models.vlow = DrawableModels::read_list(&r, models_very_low_pointer)
                .context("reading very low models")?;
            if block != models_high_pointer {
                models.extra =
                    DrawableModels::read_list(&r, block).context("reading extra models")?;
            }
            models.present = [
                models_high_pointer != 0,
                models_medium_pointer != 0,
                models_low_pointer != 0,
                models_very_low_pointer != 0,
                block != models_high_pointer,
            ];
        }
        Ok(Self {
            file_base,
            shader_group_pointer,
            skeleton_pointer,
            bounding_center,
            bounding_sphere_radius,
            bounding_box_min,
            unknown_3ch,
            bounding_box_max,
            unknown_4ch,
            models_high_pointer,
            models_medium_pointer,
            models_low_pointer,
            models_very_low_pointer,
            lod_dist_high,
            lod_dist_med,
            lod_dist_low,
            lod_dist_vlow,
            render_mask_flags_high,
            render_mask_flags_med,
            render_mask_flags_low,
            render_mask_flags_vlow,
            joints_pointer,
            unknown_98h,
            drawable_models_blocks_size,
            unknown_9ch,
            drawable_models_pointer,
            shader_group,
            skeleton,
            joints,
            models,
        })
    }
}

/// `Drawable` (208 bytes): a YDR root block or a YDD item.
#[derive(Clone, Debug, Default)]
pub struct Drawable {
    /// Shared drawable data (models, shaders, skeleton, ...).
    pub base: DrawableBase,
    /// Pointer to the name string.
    pub name_pointer: u64,
    /// Lights attached to the drawable.
    pub light_attributes: Vec<LightAttributes>,
    /// Unknown pointer at 0xC0.
    pub unknown_pointer: u64,
    /// Pointer to the embedded collision bound.
    pub bound_pointer: u64,
    /// Drawable name (e.g. `prop_foo.#dr`).
    pub name: String,
    /// Embedded collision bound, if any.
    pub bound: Option<Bounds>,
    /// Error while reading name/bound (C# `ErrorMessage`); other data is still valid.
    pub error_message: Option<String>,
}

impl Deref for Drawable {
    type Target = DrawableBase;
    fn deref(&self) -> &DrawableBase {
        &self.base
    }
}

impl Drawable {
    /// Parse a YDR resource (legacy version 165, or gen9 versions 154/159).
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let gen9 = is_gen9_version(res.version, &GEN9_YDR_VERSIONS);
        ResourceReader::new(res)
            .with_gen9(gen9)
            .root()
            .read::<Drawable>()
            .context("reading drawable")
    }
}

impl ResRead for Drawable {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let base = c.read::<DrawableBase>()?;
        let name_pointer = c.u64()?;
        let lights_header = c.read::<ListHeader>()?;
        let unknown_pointer = c.u64()?;
        let bound_pointer = c.u64()?;
        let r = c.r;
        let light_attributes = lights_header
            .items::<LightAttributes>(&r)
            .context("reading lights")?;
        let mut error_message = None;
        let name = match r.string_at(name_pointer) {
            Ok(n) => n,
            Err(e) => {
                error_message = Some(e.to_string());
                String::new()
            }
        };
        if !name.is_empty() {
            JenkIndex::global().ensure(&name);
        }
        let bound = match r.read_at::<Bounds>(bound_pointer) {
            Ok(b) => b,
            Err(e) => {
                error_message = Some(e.to_string());
                None
            }
        };
        Ok(Self {
            base,
            name_pointer,
            light_attributes,
            unknown_pointer,
            bound_pointer,
            name,
            bound,
            error_message,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// DrawableDictionary
// ---------------------------------------------------------------------------------------------

/// `DrawableDictionary` (YDD): `pgDictionary<Drawable>`.
#[derive(Clone, Debug, Default)]
pub struct DrawableDictionary {
    /// Dictionary header (hash and item list headers).
    pub header: PgDictionaryHeader,
    /// Name hash of every drawable.
    pub hashes: Vec<u32>,
    /// The drawables (same order as `hashes`).
    pub drawables: Vec<Drawable>,
}

impl DrawableDictionary {
    /// Parse a YDD resource (legacy version 165, or gen9 version 159).
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let gen9 = is_gen9_version(res.version, &GEN9_YDD_VERSIONS);
        ResourceReader::new(res)
            .with_gen9(gen9)
            .root()
            .read::<DrawableDictionary>()
            .context("reading drawable dictionary")
    }

    /// Drawable with the given name hash (`joaat` of the lowercase name).
    pub fn get(&self, hash: u32) -> Option<&Drawable> {
        let i = self.hashes.iter().position(|&h| h == hash)?;
        self.drawables.get(i)
    }

    /// Drawable by name (hashed lowercase).
    pub fn get_by_name(&self, name: &str) -> Option<&Drawable> {
        self.get(joaat_lower(name))
    }

    /// Iterate `(hash, drawable)`.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &Drawable)> {
        self.hashes.iter().copied().zip(self.drawables.iter())
    }
}

impl ResRead for DrawableDictionary {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let header = c.read::<PgDictionaryHeader>()?;
        let r = c.r;
        let hashes = header.hashes.u32s(&r)?;
        let mut drawables = header
            .items
            .pointers::<Drawable>(&r)
            .context("reading dictionary drawables")?;
        // like YddFile: fix names that do not match the dictionary hash
        for (d, &h) in drawables.iter_mut().zip(hashes.iter()) {
            if d.name.is_empty() || joaat_lower(&d.name) != h {
                d.name = MetaHash(h).to_string();
                if d.name.is_empty() {
                    d.name = format!("hash_{h:08X}");
                }
            }
        }
        Ok(Self {
            header,
            hashes,
            drawables,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::base::test_resource;
    use crate::vertex::decl_types;
    use cw_core::DataWriter;
    use cw_core::glam::{Vec2, Vec3, Vec4};
    use half::f16;

    const SYS: u64 = 0x5000_0000;
    const GFX: u64 = 0x6000_0000;

    fn pad16(w: &mut DataWriter) {
        w.align(16);
    }

    /// Writes a small synthetic geometry (3 PNCT vertices) into system/graphics writers and returns the
    /// system address of the geometry block.
    pub(crate) fn write_geometry(sys: &mut DataWriter, gfx: &mut DataWriter) -> u64 {
        // vertex data (graphics): 3 vertices PNCT, 36 bytes each
        pad16(gfx);
        let vdata = GFX + gfx.len() as u64;
        for i in 0..3u8 {
            gfx.vec3(Vec3::new(i as f32, (i * 2) as f32, 0.0));
            gfx.vec3(Vec3::Z);
            gfx.bytes(&[i, 2, 3, 255]);
            gfx.f32(i as f32 * 0.5);
            gfx.f32(0.25);
        }
        pad16(gfx);
        let idata = GFX + gfx.len() as u64;
        for i in [0u16, 1, 2] {
            gfx.u16(i);
        }
        pad16(gfx);

        // vertex declaration (system)
        pad16(sys);
        let decl = SYS + sys.len() as u64;
        sys.u32(89);
        sys.u16(36);
        sys.u8(0);
        sys.u8(4);
        sys.u64(decl_types::GTAV1);
        // vertex buffer (128 bytes)
        pad16(sys);
        let vb = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u16(36);
        sys.u16(0);
        sys.u32(0);
        sys.u64(vdata);
        sys.u32(3);
        sys.u32(0);
        sys.u64(vdata);
        sys.u64(0);
        sys.u64(decl);
        for _ in 0..8 {
            sys.u64(0);
        }
        // index buffer (96 bytes)
        pad16(sys);
        let ib = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u32(3);
        sys.u32(0);
        sys.u64(idata);
        for _ in 0..10 {
            sys.u64(0);
        }
        // bone ids
        pad16(sys);
        let bones = SYS + sys.len() as u64;
        sys.u16(7);
        sys.u16(9);
        // geometry (152 bytes)
        pad16(sys);
        let geom = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u64(0);
        sys.u64(0);
        sys.u64(vb);
        sys.u64(0);
        sys.u64(0);
        sys.u64(0);
        sys.u64(ib);
        sys.u64(0);
        sys.u64(0);
        sys.u64(0);
        sys.u32(3); // indices
        sys.u32(1); // triangles
        sys.u16(3); // vertices
        sys.u16(3);
        sys.u32(0);
        sys.u64(bones);
        sys.u16(36);
        sys.u16(2);
        sys.u32(0);
        sys.u64(vdata);
        sys.u64(0);
        sys.u64(0);
        sys.u64(0);
        geom
    }

    /// Gen9 variant of [`write_geometry`]: 3 vertices with tangent/normal(R10G10B10A2)/uv(half2).
    pub(crate) fn write_geometry_gen9(sys: &mut DataWriter, gfx: &mut DataWriter) -> u64 {
        // gen9 vertex layout (36 bytes): position f32x3 @0, tangent f32x4 @12, normal 10:10:10:2 @28, uv half2 @32
        pad16(gfx);
        let vdata = GFX + gfx.len() as u64;
        for i in 0..3u32 {
            gfx.vec3(Vec3::new(i as f32, 1.0, 2.0));
            gfx.vec4(Vec4::new(1.0, 0.0, 0.0, 1.0));
            gfx.u32(1023 | (1023 << 20)); // x = 1, y = -1, z = 1
            gfx.u16(f16::from_f32(0.5 * i as f32).to_bits());
            gfx.u16(f16::from_f32(0.25).to_bits());
        }
        pad16(gfx);
        let idata = GFX + gfx.len() as u64;
        for i in [0u16, 1, 2] {
            gfx.u16(i);
        }
        pad16(gfx);
        // VertexDeclarationG9 (320 bytes)
        pad16(sys);
        let decl = SYS + sys.len() as u64;
        let mut offsets = [0u32; 52];
        let mut sizes = [0u8; 52];
        let mut types = [0u8; 52];
        for (slot, off, fmt) in [(0usize, 0u32, 6u8), (8, 12, 2), (4, 28, 24), (28, 32, 34)] {
            offsets[slot] = off;
            sizes[slot] = 36;
            types[slot] = fmt;
        }
        for o in offsets {
            sys.u32(o);
        }
        sys.bytes(&sizes);
        sys.bytes(&types);
        sys.u64(36 << 2);
        assert_eq!(sys.len() as u64 + SYS - decl, 320);
        // vertex buffer (64 bytes)
        pad16(sys);
        let vb = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u32(3);
        sys.u16(36);
        sys.u16(0);
        sys.u32(0);
        sys.u32(0);
        sys.u64(vdata);
        sys.u64(0);
        sys.u64(0);
        sys.u64(0);
        sys.u64(decl);
        // index buffer (64 bytes)
        pad16(sys);
        let ib = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u32(3);
        sys.u16(2);
        sys.u16(0);
        sys.u32(0);
        sys.u32(0);
        sys.u64(idata);
        for _ in 0..5 {
            sys.u64(0);
        }
        // geometry (152 bytes)
        pad16(sys);
        let geom = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u64(0);
        sys.u64(0);
        sys.u64(vb);
        sys.bytes(&[0u8; 24]);
        sys.u64(ib);
        sys.bytes(&[0u8; 24]);
        sys.u32(3);
        sys.u32(1);
        sys.u16(3);
        sys.u16(3);
        sys.u32(0);
        sys.u64(0);
        sys.u16(36);
        sys.u16(0);
        sys.u32(0);
        sys.u64(vdata);
        sys.bytes(&[0u8; 24]);
        geom
    }

    /// Minimal gen9 YDR: one model/geometry and one gen9 shader (a texture + a vec4 constant).
    pub(crate) fn build_ydr_gen9() -> RawResource {
        let mut sys = DataWriter::new();
        let mut gfx = DataWriter::new();
        sys.bytes(&[0u8; 208]);
        let high_hdr = write_high_models(&mut sys, &mut gfx, true);
        // texture base (name at 0x28, usage at 0x40)
        pad16(&mut sys);
        let tex_name = SYS + sys.len() as u64;
        sys.cstring("g9_diffuse");
        pad16(&mut sys);
        let tex = SYS + sys.len() as u64;
        sys.bytes(&[0u8; 0x28]);
        sys.u64(tex_name);
        sys.bytes(&[0u8; 0x50 - 0x30]);
        // parameter infos: 1 buffer, 1 texture, 2 params, copy count 1
        pad16(&mut sys);
        let infos = SYS + sys.len() as u64;
        sys.bytes(&[1, 1, 0, 0, 2, 0, 0, 1]);
        sys.u32(joaat_lower("diffusesampler"));
        sys.u32(0); // texture, index 0
        sys.u32(joaat_lower("matdiffusecolor"));
        sys.u32(3 | (16 << 20)); // cbuffer 0, offset 0, length 16
        // constant buffer data and pointer tables
        pad16(&mut sys);
        let cbuf = SYS + sys.len() as u64;
        sys.vec4(Vec4::new(0.1, 0.2, 0.3, 0.4));
        let tex_refs = SYS + sys.len() as u64;
        sys.u64(tex);
        pad16(&mut sys);
        let params = SYS + sys.len() as u64;
        sys.u64(cbuf);
        pad16(&mut sys);
        let shader = SYS + sys.len() as u64;
        sys.u32(joaat_lower("normal"));
        sys.u32(0x6D65_7461);
        sys.u64(params);
        sys.u64(tex_refs);
        sys.u64(0);
        sys.u64(infos);
        sys.u64(0);
        sys.u64(0);
        sys.u8(0);
        sys.u8(2);
        sys.u16(0);
        sys.u32(0xFF04);
        pad16(&mut sys);
        let shader_ptrs = SYS + sys.len() as u64;
        sys.u64(shader);
        pad16(&mut sys);
        let sg = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u64(0);
        sys.u64(shader_ptrs);
        sys.u16(1);
        sys.u16(1);
        sys.bytes(&[0u8; 4 + 8 + 8 + 4 + 4 + 8]);
        pad16(&mut sys);
        let name = SYS + sys.len() as u64;
        sys.cstring("g9_prop.#dr");
        let mut root = DataWriter::new();
        root.u32(0);
        root.u32(1);
        root.u64(0);
        root.u64(sg);
        root.u64(0);
        root.vec3(Vec3::ZERO);
        root.f32(1.0);
        root.vec3(Vec3::splat(-1.0));
        root.u32(0);
        root.vec3(Vec3::splat(1.0));
        root.u32(0);
        root.u64(high_hdr);
        root.bytes(&[0u8; 24]);
        for _ in 0..4 {
            root.f32(9998.0);
        }
        root.bytes(&[0u8; 16]);
        root.u64(0);
        root.u64(0);
        root.u64(0);
        root.u64(name);
        root.bytes(&[0u8; 16]);
        root.u64(0);
        root.u64(0);
        assert_eq!(root.len(), 208);
        sys.buf[..208].copy_from_slice(&root.buf);
        test_resource(sys.into_inner(), gfx.into_inner(), 159)
    }

    #[test]
    fn parse_synthetic_gen9_ydr() {
        let res = build_ydr_gen9();
        let d = Drawable::from_resource(&res).unwrap();
        assert_eq!(d.name, "g9_prop.#dr");
        let g = &d.models.high[0].geometries[0];
        // gen9 vertex data was converted to a legacy declaration
        let decl = g.vertex_declaration().unwrap();
        assert_eq!(decl.flags, 1 | (1 << 3) | (1 << 6) | (1 << 14));
        assert_eq!(decl.stride, 36);
        assert!(g.vertex_buffer.as_ref().unwrap().g9_info.is_some());
        let mesh = g.decode_mesh().unwrap();
        assert_eq!(mesh.positions[2], Vec3::new(2.0, 1.0, 2.0));
        assert_eq!(mesh.tangents[1], Vec4::new(1.0, 0.0, 0.0, 1.0));
        assert_eq!(mesh.normals[0], Vec3::new(1.0, -1.0, 1.0));
        assert_eq!(mesh.uv0()[2], Vec2::new(1.0, 0.25));
        assert_eq!(mesh.indices, vec![0, 1, 2]);
        // gen9 shader parameters
        let sh = d.shader_for(g).unwrap();
        assert_eq!(sh.g9_preset, 0x6D65_7461);
        assert_eq!(sh.render_bucket, 2);
        assert_eq!(sh.parameters_list.count(), 2);
        assert_eq!(
            sh.parameters_list
                .texture_by_name("diffusesampler")
                .unwrap()
                .name,
            "g9_diffuse"
        );
        assert_eq!(
            sh.parameters_list.vector_by_name("matdiffusecolor"),
            Some(Vec4::new(0.1, 0.2, 0.3, 0.4))
        );
    }

    /// Writes one model with one geometry and a pointer list header; returns the header address.
    pub(crate) fn write_high_models(sys: &mut DataWriter, gfx: &mut DataWriter, gen9: bool) -> u64 {
        let geom = if gen9 {
            write_geometry_gen9(sys, gfx)
        } else {
            write_geometry(sys, gfx)
        };

        // model
        pad16(sys);
        let geom_ptrs = SYS + sys.len() as u64;
        sys.u64(geom);
        pad16(sys);
        let shader_map = SYS + sys.len() as u64;
        sys.u16(0);
        pad16(sys);
        let bounds = SYS + sys.len() as u64;
        for v in [-1.0f32, -2.0, -3.0, 0.0, 1.0, 2.0, 3.0, 0.0] {
            sys.f32(v);
        }
        pad16(sys);
        let model = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u64(geom_ptrs);
        sys.u16(1);
        sys.u16(1);
        sys.u32(0);
        sys.u64(bounds);
        sys.u64(shader_map);
        sys.u32(0x0200_0100);
        sys.u16(0xFF01);
        sys.u16(1);
        // model pointer array + list header
        pad16(sys);
        let model_ptrs = SYS + sys.len() as u64;
        sys.u64(model);
        pad16(sys);
        let high_hdr = SYS + sys.len() as u64;
        sys.u64(model_ptrs);
        sys.u16(1);
        sys.u16(1);
        sys.u32(0);
        high_hdr
    }

    /// Build a complete synthetic YDR: one high LOD model with one geometry, one shader with a
    /// texture parameter and a vector parameter, a skeleton with two bones and one light.
    pub(crate) fn build_ydr() -> RawResource {
        let mut sys = DataWriter::new();
        let mut gfx = DataWriter::new();
        // root drawable block (208 bytes) is patched at the end
        sys.bytes(&[0u8; 208]);
        let high_hdr = write_high_models(&mut sys, &mut gfx, false);

        // shader group
        pad16(&mut sys);
        let tex_name = SYS + sys.len() as u64;
        sys.cstring("my_diffuse");
        pad16(&mut sys);
        let tex = SYS + sys.len() as u64;
        sys.bytes(&[0u8; 0x28]);
        sys.u64(tex_name);
        sys.bytes(&[0u8; 0x80 - 0x30]);
        pad16(&mut sys);
        let vec_data = SYS + sys.len() as u64;
        sys.vec4(Vec4::new(1.0, 2.0, 3.0, 4.0));
        pad16(&mut sys);
        let params = SYS + sys.len() as u64;
        // 2 parameter headers
        sys.u8(0);
        sys.u8(0);
        sys.u16(0);
        sys.u32(0);
        sys.u64(tex);
        sys.u8(1);
        sys.u8(0);
        sys.u16(0);
        sys.u32(0);
        sys.u64(vec_data);
        // embedded vec4 data (1 vector)
        sys.vec4(Vec4::new(1.0, 2.0, 3.0, 4.0));
        sys.u32(joaat_lower("DiffuseSampler"));
        sys.u32(joaat_lower("specularFalloffMult"));
        pad16(&mut sys);
        let shader = SYS + sys.len() as u64;
        sys.u64(params);
        sys.u32(joaat_lower("normal_spec"));
        sys.u32(0);
        sys.u8(2);
        sys.u8(0);
        sys.u16(32768);
        sys.u16(48);
        sys.u16(160);
        sys.u32(joaat_lower("normal_spec.sps"));
        sys.u32(0);
        sys.u32(0xFF01);
        sys.u16(0);
        sys.u8(0);
        sys.u8(1);
        sys.u64(0);
        pad16(&mut sys);
        let shader_ptrs = SYS + sys.len() as u64;
        sys.u64(shader);
        pad16(&mut sys);
        let sg = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u64(0);
        sys.u64(shader_ptrs);
        sys.u16(1);
        sys.u16(1);
        sys.u32(0);
        sys.bytes(&[0u8; 0x38 - 0x20]);
        sys.u64(0);

        // skeleton: two bones, root and child
        pad16(&mut sys);
        let name0 = SYS + sys.len() as u64;
        sys.cstring("root");
        let name1 = SYS + sys.len() as u64;
        sys.cstring("child");
        pad16(&mut sys);
        let bones_block = SYS + sys.len() as u64;
        sys.bytes(&[0u8; 16]);
        let bones_ptr = SYS + sys.len() as u64;
        for (i, (nm, parent, tag, tr)) in [
            (name0, -1i16, 100u16, Vec3::new(1.0, 0.0, 0.0)),
            (name1, 0, 200, Vec3::new(0.0, 2.0, 0.0)),
        ]
        .into_iter()
        .enumerate()
        {
            sys.vec4(Vec4::new(0.0, 0.0, 0.0, 1.0));
            sys.vec3(tr);
            sys.u32(0);
            sys.vec3(Vec3::ONE);
            sys.f32(1.0);
            sys.i16(-1);
            sys.i16(parent);
            sys.u32(0);
            sys.u64(nm);
            sys.u16(0);
            sys.i16(i as i16);
            sys.u16(tag);
            sys.i16(i as i16);
            sys.u64(0);
        }
        let _ = bones_block;
        pad16(&mut sys);
        let parents = SYS + sys.len() as u64;
        sys.i16(-1);
        sys.i16(0);
        pad16(&mut sys);
        let skel = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u64(0);
        sys.u64(0); // bone tags
        sys.u16(0);
        sys.u16(0);
        sys.u32(0);
        sys.u64(bones_ptr);
        sys.u64(0);
        sys.u64(0);
        sys.u64(parents);
        sys.u64(0);
        sys.u64(0);
        sys.u32(0);
        sys.u32(0);
        sys.u32(0);
        sys.u16(1);
        sys.u16(2);
        sys.u16(0);
        sys.u16(0);
        sys.u32(0);
        sys.u64(0);

        // lights: one light (168 bytes)
        pad16(&mut sys);
        let light = SYS + sys.len() as u64;
        let mut lw = DataWriter::new();
        lw.u32(0);
        lw.u32(0);
        lw.vec3(Vec3::new(5.0, 6.0, 7.0));
        lw.u32(0);
        lw.bytes(&[10, 20, 30, 5]);
        lw.f32(4.5);
        lw.bytes(&[0u8; 168 - 0x20]);
        sys.bytes(&lw.buf);

        // name + bound
        let name = SYS + sys.len() as u64;
        sys.cstring("test_prop.#dr");

        // patch root
        let mut root = DataWriter::new();
        root.u32(0);
        root.u32(1);
        root.u64(0);
        root.u64(sg);
        root.u64(skel);
        root.vec3(Vec3::new(0.0, 0.5, 0.0));
        root.f32(3.0);
        root.vec3(Vec3::new(-1.0, -2.0, -3.0));
        root.u32(0x7f80_0001);
        root.vec3(Vec3::new(1.0, 2.0, 3.0));
        root.u32(0x7f80_0001);
        root.u64(high_hdr);
        root.u64(0);
        root.u64(0);
        root.u64(0);
        for f in [9998.0f32, 9998.0, 9998.0, 9998.0] {
            root.f32(f);
        }
        for m in [0xFF01u32, 0, 0, 0] {
            root.u32(m);
        }
        root.u64(0); // joints
        root.u16(0);
        root.u16(0);
        root.u32(0);
        root.u64(0); // models pointer
        root.u64(name);
        root.u64(light);
        root.u16(1);
        root.u16(1);
        root.u32(0);
        root.u64(0);
        root.u64(0);
        assert_eq!(root.len(), 208);
        sys.buf[..208].copy_from_slice(&root.buf);
        test_resource(sys.into_inner(), gfx.into_inner(), YDR_VERSION)
    }

    #[test]
    fn parse_synthetic_ydr() {
        let res = build_ydr();
        let d = Drawable::from_resource(&res).unwrap();
        assert_eq!(d.name, "test_prop.#dr");
        assert!(d.bound.is_none() && d.error_message.is_none());
        assert_eq!(d.bounding_sphere_radius, 3.0);
        assert_eq!(d.lod_group().lod_dist[0], 9998.0);
        assert_eq!(
            d.bounding_box(),
            (Vec3::new(-1.0, -2.0, -3.0), Vec3::new(1.0, 2.0, 3.0))
        );
        assert_eq!(d.all_models().count(), 1);
        assert_eq!(d.models_for_lod(Lod::High).len(), 1);
        let model = &d.models.high[0];
        assert_eq!(model.bone_index(), 2);
        assert_eq!(model.has_skin(), 1);
        assert_eq!(model.geometries.len(), 1);
        let g = &model.geometries[0];
        assert_eq!(g.bone_ids, vec![7, 9]);
        assert_eq!(g.aabb.max.x, 1.0);
        assert_eq!(
            g.vertex_declaration().unwrap().vertex_type(),
            crate::vertex::VertexType::DEFAULT
        );
        assert_eq!(d.vertex_decls().len(), 1);

        let mesh = g.decode_mesh().unwrap();
        assert_eq!(
            mesh.positions,
            vec![
                Vec3::ZERO,
                Vec3::new(1.0, 2.0, 0.0),
                Vec3::new(2.0, 4.0, 0.0)
            ]
        );
        assert_eq!(mesh.normals, vec![Vec3::Z; 3]);
        assert_eq!(mesh.colours0[2], [2, 2, 3, 255]);
        assert_eq!(mesh.uv0()[1], Vec2::new(0.5, 0.25));
        assert_eq!(mesh.indices, vec![0, 1, 2]);

        // shader mapping + parameters
        let sh = d.shader_for(g).unwrap();
        assert_eq!(sh.name, MetaHash(joaat_lower("normal_spec")));
        assert_eq!(sh.file_name, MetaHash(joaat_lower("normal_spec.sps")));
        let tex = sh
            .parameters_list
            .texture_by_name("DiffuseSampler")
            .unwrap();
        assert_eq!(tex.name, "my_diffuse");
        assert_eq!(tex.name_hash, MetaHash(joaat_lower("my_diffuse")));
        assert_eq!(
            sh.parameters_list.vector_by_name("specularFalloffMult"),
            Some(Vec4::new(1.0, 2.0, 3.0, 4.0))
        );
        assert_eq!(sh.parameters_list.textures().count(), 1);

        // skeleton
        let sk = d.skeleton.as_ref().unwrap();
        assert_eq!(sk.bones.len(), 2);
        assert_eq!(sk.bone_by_tag(200).unwrap().name, "child");
        assert_eq!(sk.bone_by_name("ROOT").unwrap().tag, 100);
        assert_eq!(sk.parent_of(1), Some(0));
        assert_eq!(sk.parent_of(0), None);
        let abs = sk.bind_pose_matrices();
        assert_eq!(abs[1].w_axis.truncate(), Vec3::new(1.0, 2.0, 0.0));

        // lights
        assert_eq!(d.light_attributes.len(), 1);
        assert_eq!(d.light_attributes[0].position, Vec3::new(5.0, 6.0, 7.0));
        assert_eq!(d.light_attributes[0].color_g, 20);
        assert_eq!(d.light_attributes[0].intensity, 4.5);
    }

    #[test]
    fn parse_synthetic_ydd() {
        let ydr = build_ydr();
        MetaHash::from_str_lower("test_prop");
        // Append the dictionary header after the drawable and read it at its explicit address.
        let mut sysd = DataWriter::new();
        sysd.bytes(&ydr.system);
        pad16(&mut sysd);
        let hashes = SYS + sysd.len() as u64;
        sysd.u32(joaat_lower("test_prop"));
        pad16(&mut sysd);
        let ptrs = SYS + sysd.len() as u64;
        sysd.u64(SYS); // drawable root at 0
        pad16(&mut sysd);
        let dict = sysd.len();
        sysd.u32(0);
        sysd.u32(1);
        sysd.u64(0);
        sysd.u64(0);
        sysd.u64(1);
        sysd.u64(hashes);
        sysd.u16(1);
        sysd.u16(1);
        sysd.u32(0);
        sysd.u64(ptrs);
        sysd.u16(1);
        sysd.u16(1);
        sysd.u32(0);
        // the dictionary header must be at the start of the system segment for `from_resource`;
        // read it explicitly via a cursor instead.
        let res = test_resource(sysd.into_inner(), ydr.graphics.clone(), YDR_VERSION);
        let r = ResourceReader::new(&res);
        let dd = r.read_req::<DrawableDictionary>(SYS + dict as u64).unwrap();
        assert_eq!(dd.drawables.len(), 1);
        assert_eq!(dd.hashes, vec![joaat_lower("test_prop")]);
        // name "test_prop.#dr" does not hash to the dictionary hash -> replaced by the hash name
        assert_eq!(dd.drawables[0].name, "test_prop");
        assert!(dd.get_by_name("test_prop").is_some());
        assert_eq!(dd.get_by_name("test_prop").unwrap().models.high.len(), 1);
    }

    #[test]
    fn truncated_resource_errors() {
        let mut res = build_ydr();
        res.graphics.truncate(8);
        assert!(Drawable::from_resource(&res).is_err());
        res.system.truncate(100);
        assert!(Drawable::from_resource(&res).is_err());
    }
}
