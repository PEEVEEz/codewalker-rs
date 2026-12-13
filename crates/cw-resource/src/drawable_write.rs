//! Writing drawables and drawable dictionaries (the `Write` / `GetReferences` / `GetParts` side
//! of CodeWalker's `Drawable.cs`: `Drawable`, `DrawableBase`, `DrawableModelsBlock`,
//! `DrawableModel`, `DrawableGeometry`, `Skeleton`, `Joints`, `LightAttributes` and
//! `DrawableDictionary`).
//!
//! Like CodeWalker, saving recomputes what is derived data:
//!
//! * the skeleton's `Transformations` / `TransformationsInverted` (from the bones, keeping each
//!   bone's `transform_unk` as the fourth column), the bone/child counts and the bone tag
//!   capacity/count,
//! * the geometry's vertex/index/triangle counts, stride and pointers,
//! * the model's geometry counts, bounds/geometry/shader-mapping pointers,
//! * the shader group's block size and the drawable's models block size.
//!
//! [`DrawableBase::write_into`] writes the 168 byte base so that the fragment writer can reuse it
//! for `FragDrawable`.

use cw_core::glam::{Mat4, Vec3, Vec4};
use cw_core::{Error, Result};

use crate::base::{Aabb, ResourceFileBase};
use crate::builder::{BlockId, BlockWriter, ResWrite, ResourceBuilder, Segment, build_rsc7};
use crate::drawable::{
    Bone, Drawable, DrawableBase, DrawableDictionary, DrawableGeometry, DrawableModel,
    DrawableModels, JointRotationLimit, JointTranslationLimit, Joints, LightAttributes, Skeleton,
    SkeletonBoneTag, YDR_VERSION,
};

/// `FileVFT` of a `Drawable` created from XML.
pub const DRAWABLE_VFT: u32 = 1079456120;
/// `VFT` of a `Skeleton` created from XML.
pub const SKELETON_VFT: u32 = 1080114336;
/// `VFT` of a `Joints` created from XML.
pub const JOINTS_VFT: u32 = 1080130656;
/// `VFT` of a `DrawableModel` created from XML.
pub const MODEL_VFT: u32 = 1080101528;
/// `VFT` of a `DrawableGeometry` created from XML.
pub const GEOMETRY_VFT: u32 = 1080133528;

// ---------------------------------------------------------------------------------------------
// Skeleton: derived data
// ---------------------------------------------------------------------------------------------

/// SharpDX `Quaternion * Quaternion` (note the operand order of its `Multiply`).
fn quat_mul(l: Vec4, r: Vec4) -> Vec4 {
    let a = l.y * r.z - l.z * r.y;
    let b = l.z * r.x - l.x * r.z;
    let c = l.x * r.y - l.y * r.x;
    let d = r.x * l.x + r.y * l.y + r.z * l.z;
    Vec4::new(
        r.x * l.w + l.x * r.w + a,
        r.y * l.w + l.y * r.w + b,
        r.z * l.w + l.z * r.w + c,
        r.w * l.w - d,
    )
}

/// CodeWalker's `QuaternionExtension.Multiply(Quaternion, Vector3)` (rotate a vector).
fn quat_rotate(a: Vec4, b: Vec3) -> Vec3 {
    let axx = a.x * 2.0;
    let ayy = a.y * 2.0;
    let azz = a.z * 2.0;
    let awxx = a.w * axx;
    let awyy = a.w * ayy;
    let awzz = a.w * azz;
    let axxx = a.x * axx;
    let axyy = a.x * ayy;
    let axzz = a.x * azz;
    let ayyy = a.y * ayy;
    let ayzz = a.y * azz;
    let azzz = a.z * azz;
    Vec3::new(
        b.x * ((1.0 - ayyy) - azzz) + b.y * (axyy - awzz) + b.z * (axzz + awyy),
        b.x * (axyy + awzz) + b.y * ((1.0 - axxx) - azzz) + b.z * (ayzz - awxx),
        b.x * (axzz - awyy) + b.y * (ayzz + awxx) + b.z * ((1.0 - axxx) - ayyy),
    )
}

/// `Matrix.AffineTransformation(1, rotation, translation)` as 16 floats in SharpDX row-major
/// (= file) order.
fn affine(q: Vec4, t: Vec3) -> [f32; 16] {
    let xx = q.x * q.x;
    let yy = q.y * q.y;
    let zz = q.z * q.z;
    let xy = q.x * q.y;
    let zw = q.z * q.w;
    let zx = q.z * q.x;
    let yw = q.y * q.w;
    let yz = q.y * q.z;
    let xw = q.x * q.w;
    [
        1.0 - 2.0 * (yy + zz),
        2.0 * (xy + zw),
        2.0 * (zx - yw),
        0.0,
        2.0 * (xy - zw),
        1.0 - 2.0 * (zz + xx),
        2.0 * (yz + xw),
        0.0,
        2.0 * (zx + yw),
        2.0 * (yz - xw),
        1.0 - 2.0 * (yy + xx),
        0.0,
        t.x,
        t.y,
        t.z,
        1.0,
    ]
}

/// `Matrix.Invert` (all zero for a singular matrix like SharpDX).
fn invert(m: &[f32; 16]) -> [f32; 16] {
    let mat = Mat4::from_cols_array(m);
    if mat.determinant().abs() < 1e-6 {
        return [0.0; 16];
    }
    mat.inverse().to_cols_array()
}

impl Bone {
    /// The rotation as stored in the file (`Rotation.ToVector4()`): [`Self::rotation_raw`], or the
    /// normalised [`Self::rotation`] for bones that were built without a raw value.
    pub fn rotation_vec4(&self) -> Vec4 {
        if self.rotation_raw == Vec4::ZERO {
            Vec4::from(self.rotation)
        } else {
            self.rotation_raw
        }
    }
}

impl ResWrite for Bone {
    /// `Bone.Write` (80 bytes); the name becomes a string block.
    fn write(&self, w: &mut BlockWriter, b: &mut ResourceBuilder) -> Result<()> {
        let name = b.opt_string(&self.name);
        let start = w.pos();
        w.vec4(self.rotation_vec4());
        w.vec3(self.translation);
        w.u32(self.unknown_1ch);
        w.vec3(self.scale);
        w.f32(self.unknown_2ch);
        w.i16(self.next_sibling_index);
        w.i16(self.parent_index);
        w.u32(self.unknown_34h);
        w.ptr(name);
        w.u16(self.flags);
        w.i16(self.index);
        w.u16(self.tag);
        w.i16(self.index2);
        w.u64(self.unknown_48h);
        debug_assert_eq!(w.pos() - start, 80);
        Ok(())
    }
}

/// `Skeleton.GetNumHashBuckets`.
pub fn num_hash_buckets(n_hashes: usize) -> u32 {
    const T: [u32; 16] = [
        11, 29, 59, 107, 191, 331, 563, 953, 1609, 2729, 4621, 7841, 13297, 22571, 38351, 65167,
    ];
    for t in T {
        if n_hashes < t as usize {
            return t;
        }
    }
    65521
}

impl Skeleton {
    /// `Skeleton.BuildTransformations`: the (local, with `transform_unk` as column 4) and inverted
    /// (global) matrices of every bone, in file layout.
    pub fn build_transformations(&self) -> (Vec<Mat4>, Vec<Mat4>) {
        let n = self.bones.len();
        let parent = |i: usize| -> Option<usize> {
            let p = *self.parent_indices.get(i)?;
            (p >= 0 && (p as usize) < n).then_some(p as usize)
        };
        let mut transforms = Vec::with_capacity(n);
        let mut inverted = Vec::with_capacity(n);
        for (i, bone) in self.bones.iter().enumerate() {
            let mut pos = bone.translation;
            let mut ori = bone.rotation_vec4();
            let mut m = affine(ori, pos);
            m[0] *= bone.scale.x;
            m[5] *= bone.scale.y;
            m[10] *= bone.scale.z;
            m[3] = bone.transform_unk.x;
            m[7] = bone.transform_unk.y;
            m[11] = bone.transform_unk.z;
            m[15] = bone.transform_unk.w;

            let mut p = parent(i);
            let mut guard = 0;
            while let Some(pi) = p {
                let pb = &self.bones[pi];
                let prot = pb.rotation_vec4();
                pos = quat_rotate(prot, pos) + pb.translation;
                ori = quat_mul(prot, ori);
                p = parent(pi);
                guard += 1;
                if guard > n {
                    break;
                }
            }
            let m2 = affine(ori, pos);
            let mut mi = invert(&m2);
            mi[3] = 0.0;
            mi[7] = 0.0;
            mi[11] = 0.0;
            mi[15] = 0.0;
            transforms.push(Mat4::from_cols_array(&m));
            inverted.push(Mat4::from_cols_array(&mi));
        }
        (transforms, inverted)
    }

    /// `Skeleton.BuildIndices`: the parent index array and the child index array (a breadth
    /// first walk, four bones per layer, padded to 8 entries).
    pub fn build_indices(&mut self) {
        let n = self.bones.len();
        let mut childs: Vec<i16> = Vec::new();
        let parents: Vec<i16> = self.bones.iter().map(|b| b.parent_index).collect();
        if n > 0 {
            let bones = &self.bones;
            let children_of = |bi: usize| -> Vec<usize> {
                let idx = bones[bi].index;
                (0..n).filter(|&i| bones[i].parent_index == idx).collect()
            };
            let all_children = |list: &[usize]| -> Vec<usize> {
                list.iter().flat_map(|&i| children_of(i)).collect()
            };
            let roots: Vec<usize> = (0..n).filter(|&i| bones[i].parent_index < 0).collect();
            let mut layers: Vec<Vec<usize>> = Vec::new();
            let mut layer = all_children(&roots);
            let mut total = 0usize;
            while !layer.is_empty() {
                let numbones = layer.len().min(4);
                let inslayer: Vec<usize> = layer[..numbones].to_vec();
                let extlayer = all_children(&inslayer);
                total += inslayer.len();
                layers.push(inslayer);
                layer.drain(..numbones);
                layer.splice(0..0, extlayer);
                if total > n * 4 + 16 {
                    break; // cyclic bone hierarchy
                }
            }
            for l in &layers {
                let mut last: Option<usize> = None;
                for &bi in l {
                    childs.push(bones[bi].index);
                    childs.push(bones[bi].parent_index);
                    last = Some(bi);
                }
                if let Some(lb) = last {
                    let npad = 8 - (childs.len() % 8);
                    if npad < 8 {
                        let mut i = 0;
                        while i < npad {
                            childs.push(bones[lb].index);
                            childs.push(bones[lb].parent_index);
                            i += 2;
                        }
                    }
                }
            }
        }
        self.parent_indices = parents;
        self.child_indices = childs;
    }

    /// `Skeleton.BuildBoneTags`: the hash buckets of (bone tag, bone index) pairs. Fewer than two
    /// bones give no tag table.
    pub fn build_bone_tags(&mut self) {
        let (tags, buckets) = compute_bone_tags(&self.bones);
        self.bone_tags = tags;
        self.bone_tag_buckets = buckets;
        self.bone_tags_capacity = self.bone_tag_buckets.len() as u16;
        self.bone_tags_count = (self.bones.len() as u16).min(self.bone_tags_capacity);
    }

    /// Add the skeleton block and everything it references (`Skeleton.Write` + `GetReferences`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let n = self.bones.len();

        // bone tag table
        let buckets_ok = !self.bone_tag_buckets.is_empty()
            && self
                .bone_tag_buckets
                .iter()
                .map(|&c| c as usize)
                .sum::<usize>()
                == self.bone_tags.len();
        let rebuilt;
        let (tags, buckets): (&[SkeletonBoneTag], &[u16]) = if buckets_ok {
            (&self.bone_tags, &self.bone_tag_buckets)
        } else if self.bone_tags.is_empty() {
            (&[], &[])
        } else {
            rebuilt = compute_bone_tags(&self.bones);
            (&rebuilt.0, &rebuilt.1)
        };
        let mut heads: Vec<Option<BlockId>> = Vec::with_capacity(buckets.len());
        let mut start = 0usize;
        for &cnt in buckets {
            let chain = &tags[start..start + cnt as usize];
            start += cnt as usize;
            let mut next: Option<BlockId> = None;
            for t in chain.iter().rev() {
                let mut w = BlockWriter::with_capacity(16);
                w.u32(t.bone_tag);
                w.u32(t.bone_index);
                w.ptr(next);
                next = Some(b.add(Segment::System, w));
            }
            heads.push(next);
        }
        let tags_arr = b.add_pointer_array(&heads);
        let capacity = heads.len();

        // bones block: 16 byte header, then the bones inline
        let bones_block = if n > 0 {
            let mut w = BlockWriter::with_capacity(16 + 80 * n);
            w.u32(n as u32);
            for u in self.bones_header_unknown {
                w.u32(u);
            }
            for bone in &self.bones {
                bone.write(&mut w, b)?;
            }
            Some(b.add(Segment::System, w))
        } else {
            None
        };

        let (trans, inv) = self.build_transformations();
        let inv_block = b.add_array(&inv)?;
        let trans_block = b.add_array(&trans)?;
        let parent_block = b.add_array(&self.parent_indices)?;
        let child_block = b.add_array(&self.child_indices)?;

        let mut w = BlockWriter::with_capacity(112);
        w.u32(self.vft);
        w.u32(self.unknown_4h);
        w.u64(self.unknown_8h);
        w.ptr(tags_arr);
        w.u16(capacity as u16);
        w.u16(n.min(capacity) as u16);
        w.u32(self.unknown_1ch);
        match bones_block {
            Some(id) => w.ptr_off(id, 16),
            None => w.u64(0),
        }
        w.ptr(inv_block);
        w.ptr(trans_block);
        w.ptr(parent_block);
        w.ptr(child_block);
        w.u64(self.unknown_48h);
        w.u32(self.unknown_50h.0);
        w.u32(self.unknown_54h.0);
        w.u32(self.unknown_58h.0);
        w.u16(self.unknown_5ch);
        w.u16(n as u16);
        w.u16(self.child_indices.len() as u16);
        w.u16(self.unknown_62h);
        w.u32(self.unknown_64h);
        w.u64(self.unknown_68h);
        w.expect_len(112, "Skeleton")?;
        Ok(b.add(Segment::System, w))
    }
}

/// Bone tag buckets as `BuildBoneTags` builds them: the flattened chains (bucket order, each
/// bucket reversed) and the chain length of every bucket.
fn compute_bone_tags(bones: &[Bone]) -> (Vec<SkeletonBoneTag>, Vec<u16>) {
    if bones.len() < 2 {
        return (Vec::new(), Vec::new());
    }
    let nb = num_hash_buckets(bones.len()) as usize;
    let mut buckets: Vec<Vec<SkeletonBoneTag>> = vec![Vec::new(); nb];
    for (i, bone) in bones.iter().enumerate() {
        let tag = bone.tag as u32;
        buckets[tag as usize % nb].push(SkeletonBoneTag {
            bone_tag: tag,
            bone_index: i as u32,
            next_pointer: 0,
        });
    }
    let mut flat = Vec::with_capacity(bones.len());
    let mut counts = Vec::with_capacity(nb);
    for mut bk in buckets {
        bk.reverse();
        counts.push(bk.len() as u16);
        flat.extend(bk);
    }
    (flat, counts)
}

// ---------------------------------------------------------------------------------------------
// Joints
// ---------------------------------------------------------------------------------------------

fn put_f32(raw: &mut [u8], o: usize, v: f32) {
    raw[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(raw: &mut [u8], o: usize, v: u32) {
    raw[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u16(raw: &mut [u8], o: usize, v: u16) {
    raw[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

impl JointRotationLimit {
    /// `JointRotationLimit_s.Init`: the default 192 bytes (everything but bone id and limits).
    pub fn init_raw() -> Vec<u8> {
        let pi = std::f32::consts::PI;
        let mut r = vec![0u8; 192];
        put_u32(&mut r, 0x0C, 1);
        put_u32(&mut r, 0x10, 3);
        put_f32(&mut r, 0x2C, 1.0);
        put_f32(&mut r, 0x40, 1.0);
        put_f32(&mut r, 0x50, -pi);
        put_f32(&mut r, 0x54, pi);
        put_f32(&mut r, 0x58, 1.0);
        // 0x74.. : pi, -pi, pi repeating
        let vals = [
            pi, -pi, pi, pi, -pi, pi, pi, -pi, pi, pi, -pi, pi, pi, -pi, pi, pi, -pi, pi,
        ];
        for (i, v) in vals.iter().enumerate() {
            put_f32(&mut r, 0x74 + i * 4, *v);
        }
        put_u32(&mut r, 0xBC, 0x100);
        r
    }

    /// A limit as `JointRotationLimit_s.ReadXml` creates it.
    pub fn new_default(bone_id: u16, unknown_ah: u16, min: Vec3, max: Vec3) -> Self {
        let mut s = Self {
            bone_id,
            unknown_ah,
            min,
            max,
            raw: Self::init_raw(),
        };
        s.sync_raw();
        s
    }

    /// Write the named fields back into [`Self::raw`].
    pub fn sync_raw(&mut self) {
        if self.raw.len() != 192 {
            self.raw = Self::init_raw();
        }
        let r = &mut self.raw;
        put_u16(r, 0x08, self.bone_id);
        put_u16(r, 0x0A, self.unknown_ah);
        put_f32(r, 0x5C, self.min.x);
        put_f32(r, 0x60, self.min.y);
        put_f32(r, 0x64, self.min.z);
        put_f32(r, 0x68, self.max.x);
        put_f32(r, 0x6C, self.max.y);
        put_f32(r, 0x70, self.max.z);
    }
}

impl JointTranslationLimit {
    /// Write the named fields back into [`Self::raw`].
    pub fn sync_raw(&mut self) {
        if self.raw.len() != 64 {
            self.raw = vec![0u8; 64];
        }
        let r = &mut self.raw;
        put_u32(r, 0x00, self.unknown_0h);
        put_u32(r, 0x04, self.unknown_4h);
        put_u32(r, 0x08, self.bone_id);
        put_f32(r, 0x20, self.min.x);
        put_f32(r, 0x24, self.min.y);
        put_f32(r, 0x28, self.min.z);
        put_f32(r, 0x30, self.max.x);
        put_f32(r, 0x34, self.max.y);
        put_f32(r, 0x38, self.max.z);
    }
}

impl Joints {
    /// New joints as XML import creates them (`VFT`, `Unknown_4h = 1`, `Unknown_36h = 1`).
    pub fn new_default() -> Self {
        Self {
            vft: JOINTS_VFT,
            unknown_4h: 1,
            unknown_36h: 1,
            ..Default::default()
        }
    }

    /// Add the joints block and its limit arrays (`Joints.Write` + `GetReferences`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut rot = Vec::with_capacity(self.rotation_limits.len() * 192);
        for l in &self.rotation_limits {
            let mut l = l.clone();
            l.sync_raw();
            rot.extend_from_slice(&l.raw);
        }
        let mut tr = Vec::with_capacity(self.translation_limits.len() * 64);
        for l in &self.translation_limits {
            let mut l = l.clone();
            l.sync_raw();
            tr.extend_from_slice(&l.raw);
        }
        let rot_block = b.opt_bytes(Segment::System, rot);
        let tr_block = b.opt_bytes(Segment::System, tr);
        let mut w = BlockWriter::with_capacity(64);
        w.u32(self.vft);
        w.u32(self.unknown_4h);
        w.u64(self.unknown_8h);
        w.ptr(rot_block);
        w.ptr(tr_block);
        w.u64(self.unknown_20h);
        w.u64(self.unknown_28h);
        w.u16(self.rotation_limits.len() as u16);
        w.u16(self.translation_limits.len() as u16);
        w.u16(self.unknown_34h);
        w.u16(self.unknown_36h);
        w.u64(self.unknown_38h);
        w.expect_len(64, "Joints")?;
        Ok(b.add(Segment::System, w))
    }
}

// ---------------------------------------------------------------------------------------------
// Lights
// ---------------------------------------------------------------------------------------------

impl ResWrite for LightAttributes {
    /// `LightAttributes.Write` (168 bytes).
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        let start = w.pos();
        w.u32(self.unknown_0h);
        w.u32(self.unknown_4h);
        w.vec3(self.position);
        w.u32(self.unknown_14h);
        w.u8(self.color_r);
        w.u8(self.color_g);
        w.u8(self.color_b);
        w.u8(self.flashiness);
        w.f32(self.intensity);
        w.u32(self.flags);
        w.u16(self.bone_id);
        w.u8(self.light_type);
        w.u8(self.group_id);
        w.u32(self.time_flags);
        w.f32(self.falloff);
        w.f32(self.falloff_exponent);
        w.vec3(self.culling_plane_normal);
        w.f32(self.culling_plane_offset);
        w.u8(self.shadow_blur);
        w.u8(self.unknown_45h);
        w.u16(self.unknown_46h);
        w.u32(self.unknown_48h);
        w.f32(self.volume_intensity);
        w.f32(self.volume_size_scale);
        w.u8(self.volume_outer_color_r);
        w.u8(self.volume_outer_color_g);
        w.u8(self.volume_outer_color_b);
        w.u8(self.light_hash);
        w.f32(self.volume_outer_intensity);
        w.f32(self.corona_size);
        w.f32(self.volume_outer_exponent);
        w.u8(self.light_fade_distance);
        w.u8(self.shadow_fade_distance);
        w.u8(self.specular_fade_distance);
        w.u8(self.volumetric_fade_distance);
        w.f32(self.shadow_near_clip);
        w.f32(self.corona_intensity);
        w.f32(self.corona_z_bias);
        w.vec3(self.direction);
        w.vec3(self.tangent);
        w.f32(self.cone_inner_angle);
        w.f32(self.cone_outer_angle);
        w.vec3(self.extent);
        w.u32(self.projected_texture_hash.0);
        w.u32(self.unknown_a4h);
        if w.pos() - start != 168 {
            return Err(Error::invalid("LightAttributes: wrong size"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Geometry and models
// ---------------------------------------------------------------------------------------------

fn pad16(o: usize) -> usize {
    (16 - o % 16) % 16
}

impl DrawableGeometry {
    /// `DrawableGeometry.BlockLength`: 152 bytes plus the embedded bone ids.
    pub fn block_len(&self) -> usize {
        let mut l = 152;
        if !self.bone_ids.is_empty() {
            if self.bone_ids.len() > 4 {
                l += 8;
            }
            l += self.bone_ids.len() * 2;
        }
        l
    }

    /// Write the geometry inline into the models block `owner` (the bone ids are embedded at the
    /// end of the structure, so their pointer points back into `owner`), adding the vertex and
    /// index buffer blocks (`DrawableGeometry.Write` + `GetReferences`).
    fn write_inline(
        &self,
        w: &mut BlockWriter,
        b: &mut ResourceBuilder,
        owner: BlockId,
    ) -> Result<()> {
        let start = w.pos();
        let (vb, vdata, vcount, vstride) = match &self.vertex_buffer {
            Some(v) => {
                let blocks = v.write_blocks(b)?;
                (
                    Some(blocks.buffer),
                    blocks.data,
                    v.data.as_ref().map(|d| d.vertex_count).unwrap_or(0),
                    v.vertex_stride,
                )
            }
            None => (None, None, 0, 0),
        };
        let (ib, icount) = match &self.index_buffer {
            Some(i) => (Some(i.write_block(b)?), i.indices.len() as u32),
            None => (None, 0),
        };
        w.u32(self.vft);
        w.u32(self.unknown_4h);
        w.u64(self.unknown_8h);
        w.u64(self.unknown_10h);
        w.ptr(vb);
        w.u64(self.unknown_20h);
        w.u64(self.unknown_28h);
        w.u64(self.unknown_30h);
        w.ptr(ib);
        w.u64(self.unknown_40h);
        w.u64(self.unknown_48h);
        w.u64(self.unknown_50h);
        w.u32(icount);
        w.u32(icount / 3);
        w.u16(vcount as u16);
        w.u16(self.unknown_62h);
        w.u32(self.unknown_64h);
        if self.bone_ids.is_empty() {
            w.u64(0);
        } else {
            let off = start + 152 + if self.bone_ids.len() > 4 { 8 } else { 0 };
            w.ptr_off(owner, off as u64);
        }
        w.u16(vstride);
        w.u16(self.bone_ids.len() as u16);
        w.u32(self.unknown_74h);
        w.ptr(vdata);
        w.u64(self.unknown_80h);
        w.u64(self.unknown_88h);
        w.u64(self.unknown_90h);
        if !self.bone_ids.is_empty() {
            if self.bone_ids.len() > 4 {
                w.u64(0);
            }
            for id in &self.bone_ids {
                w.u16(*id);
            }
        }
        if w.pos() - start != self.block_len() {
            return Err(Error::invalid("DrawableGeometry: wrong size"));
        }
        Ok(())
    }
}

impl DrawableModel {
    /// Number of geometry slots (`GeometriesCount1`) the model is written with.
    fn slot_count(&self) -> usize {
        let consistent = !self.geometry_slots.is_empty()
            && self.geometry_slots.len() == self.geometries.len()
            && self.geometry_slots.windows(2).all(|p| p[0] < p[1]);
        if consistent {
            (*self.geometry_slots.last().unwrap_or(&0) as usize + 1).max(self.shader_mapping.len())
        } else {
            self.geometries.len()
        }
    }

    /// Geometry (if any) of every slot.
    fn slots(&self) -> Vec<Option<&DrawableGeometry>> {
        let n = self.slot_count();
        let mut v: Vec<Option<&DrawableGeometry>> = vec![None; n];
        let consistent = !self.geometry_slots.is_empty()
            && self.geometry_slots.len() == self.geometries.len()
            && self.geometry_slots.windows(2).all(|p| p[0] < p[1]);
        if consistent {
            for (g, &s) in self.geometries.iter().zip(&self.geometry_slots) {
                v[s as usize] = Some(g);
            }
        } else {
            for (i, g) in self.geometries.iter().enumerate() {
                v[i] = Some(g);
            }
        }
        v
    }

    /// Bounds data written for this model: the stored one if it has the expected count (the
    /// outer box plus one per geometry when there is more than one geometry), else rebuilt from
    /// the geometry boxes.
    fn bounds_to_write(&self, slots: &[Option<&DrawableGeometry>]) -> Vec<Aabb> {
        let n = slots.len();
        let expected = if n > 1 { n + 1 } else { n };
        if self.bounds_data.len() == expected {
            return self.bounds_data.clone();
        }
        let boxes: Vec<Aabb> = slots
            .iter()
            .map(|g| g.map(|g| g.aabb).unwrap_or_default())
            .collect();
        let mut out = Vec::with_capacity(expected);
        if n > 1 {
            let mut min = Vec4::splat(f32::MAX);
            let mut max = Vec4::splat(f32::MIN);
            for a in &boxes {
                min = min.min(a.min);
                max = max.max(a.max);
            }
            out.push(Aabb { min, max });
        }
        out.extend(boxes);
        out
    }

    /// `DrawableModel.BlockLength` for the layout written by [`Self::write_inline`].
    pub fn block_len(&self) -> usize {
        let slots = self.slots();
        let n = slots.len();
        let bounds = self.bounds_to_write(&slots).len();
        let mut off = 48 + n * 2;
        if n == 1 {
            off += 6;
        } else {
            off += pad16(off);
        }
        off += n * 8;
        off += pad16(off);
        off += bounds * 32;
        for g in slots.iter().flatten() {
            off += pad16(off);
            off += g.block_len();
        }
        off
    }

    /// Write the model (header, shader mapping, geometry pointers, bounds and the geometries)
    /// inline into the models block `owner` at the current (16-aligned) position
    /// (`DrawableModel.Write`).
    fn write_inline(
        &self,
        w: &mut BlockWriter,
        b: &mut ResourceBuilder,
        owner: BlockId,
    ) -> Result<()> {
        let start = w.pos();
        let slots = self.slots();
        let n = slots.len();
        let bounds = self.bounds_to_write(&slots);

        // layout (offsets relative to the start of the owner block; the model is 16 aligned)
        let shader_map_off = start + 48;
        let mut off = shader_map_off + n * 2;
        if n == 1 {
            off += 6;
        } else {
            off += pad16(off);
        }
        let geoms_off = off;
        off += n * 8;
        off += pad16(off);
        let bounds_off = off;
        off += bounds.len() * 32;
        let mut geom_offs: Vec<Option<usize>> = Vec::with_capacity(n);
        for g in &slots {
            match g {
                Some(g) => {
                    off += pad16(off);
                    geom_offs.push(Some(off));
                    off += g.block_len();
                }
                None => geom_offs.push(None),
            }
        }

        w.u32(self.vft);
        w.u32(self.unknown_4h);
        if n > 0 {
            w.ptr_off(owner, geoms_off as u64);
        } else {
            w.u64(0);
        }
        w.u16(n as u16);
        w.u16(n as u16);
        w.u32(self.unknown_14h);
        if n > 0 && !bounds.is_empty() {
            w.ptr_off(owner, bounds_off as u64);
        } else {
            w.u64(0);
        }
        if n > 0 {
            w.ptr_off(owner, shader_map_off as u64);
        } else {
            w.u64(0);
        }
        w.u32(self.skeleton_binding);
        w.u16(self.render_mask_flags);
        w.u16(n as u16);

        for (i, g) in slots.iter().enumerate() {
            let id = match g {
                Some(g) => g.shader_id,
                None => self.shader_mapping.get(i).copied().unwrap_or(0),
            };
            w.u16(id);
        }
        if n == 1 {
            w.zeros(6);
        } else {
            w.align(16);
        }
        for o in &geom_offs {
            match o {
                Some(o) => w.ptr_off(owner, *o as u64),
                None => w.u64(0),
            }
        }
        w.align(16);
        for a in &bounds {
            w.vec4(a.min);
            w.vec4(a.max);
        }
        for g in slots.iter().flatten() {
            w.align(16);
            g.write_inline(w, b, owner)?;
        }
        if w.pos() - start != self.block_len() {
            return Err(Error::invalid("DrawableModel: wrong size"));
        }
        Ok(())
    }
}

/// Result of writing the models block of a drawable.
#[derive(Clone, Copy, Debug)]
pub struct ModelsBlockRef {
    /// The block.
    pub id: BlockId,
    /// Offset of the high, medium, low, very low and extra list headers in the block.
    pub list_offsets: [Option<u64>; 5],
    /// Block length.
    pub len: usize,
}

impl DrawableModels {
    fn lists(&self) -> [&Vec<DrawableModel>; 5] {
        [&self.high, &self.med, &self.low, &self.vlow, &self.extra]
    }

    /// Does list `i` exist in the written block (`High != null` in CodeWalker)?
    pub fn list_present(&self, i: usize) -> bool {
        self.present[i] || !self.lists()[i].is_empty()
    }

    /// Add the models block (`DrawableModelsBlock.Write`): each present list is a 16 byte header,
    /// the model pointers and the models inline. `None` if there are no lists at all.
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<Option<ModelsBlockRef>> {
        if (0..5).all(|i| !self.list_present(i)) {
            return Ok(None);
        }
        let id = b.reserve(Segment::System);
        let mut w = BlockWriter::new();
        let mut offsets = [None; 5];
        for (li, list) in self.lists().into_iter().enumerate() {
            if !self.list_present(li) {
                continue;
            }
            w.align(16);
            let hdr = w.pos();
            offsets[li] = Some(hdr as u64);
            let n = list.len();
            w.ptr_off(id, hdr as u64 + 16);
            w.u16(n as u16);
            w.u16(n as u16);
            w.u32(0);
            let ptr_pos = w.pos();
            w.zeros(n * 8);
            for (i, m) in list.iter().enumerate() {
                w.align(16);
                w.patch_ptr(ptr_pos + i * 8, id, w.pos() as u64);
                m.write_inline(&mut w, b, id)?;
            }
        }
        let len = w.pos();
        b.fill(id, w);
        Ok(Some(ModelsBlockRef {
            id,
            list_offsets: offsets,
            len,
        }))
    }
}

// ---------------------------------------------------------------------------------------------
// DrawableBase / Drawable
// ---------------------------------------------------------------------------------------------

/// Blocks of a drawable that another drawable may share (see
/// [`DrawableBase::write_into_shared`]): `Some(x)` means "use `x`" (where `x` may be `None` for
/// "no block"), `None` means "write the drawable's own".
#[derive(Clone, Copy, Debug, Default)]
pub struct SharedDrawableBlocks {
    /// Skeleton block.
    pub skeleton: Option<Option<BlockId>>,
    /// Joints block.
    pub joints: Option<Option<BlockId>>,
}

impl DrawableBase {
    /// Write the 168 byte `DrawableBase` into `w` and add the shader group, skeleton, joints and
    /// models blocks it references (`DrawableBase.Write` + `GetReferences`). `root` selects whether
    /// the pages-info pointer is written (only the resource root has one). Also used for the
    /// base of a fragment's drawables.
    pub fn write_into(
        &self,
        w: &mut BlockWriter,
        b: &mut ResourceBuilder,
        root: bool,
    ) -> Result<()> {
        self.write_into_shared(w, b, root, &SharedDrawableBlocks::default())
            .map(|_| ())
    }

    /// [`Self::write_into`] where the skeleton and/or joints blocks may already exist (child
    /// drawables of a fragment share the parent drawable's skeleton object). Returns the ids of
    /// the skeleton and joints blocks that were used.
    pub fn write_into_shared(
        &self,
        w: &mut BlockWriter,
        b: &mut ResourceBuilder,
        root: bool,
        shared: &SharedDrawableBlocks,
    ) -> Result<SharedDrawableBlocks> {
        let start = w.pos();
        let sg = match &self.shader_group {
            Some(s) => Some(s.write_block(b)?),
            None => None,
        };
        let skel = match (&self.skeleton, shared.skeleton) {
            (_, Some(existing)) => existing,
            (Some(s), None) => Some(s.write_block(b)?),
            (None, None) => None,
        };
        let joints = match (&self.joints, shared.joints) {
            (_, Some(existing)) => existing,
            (Some(j), None) => Some(j.write_block(b)?),
            (None, None) => None,
        };
        let models = self.models.write_block(b)?;

        if root {
            w.file_base(b, &self.file_base);
        } else {
            w.u32(self.file_base.vft);
            w.u32(self.file_base.unknown);
            w.u64(0);
        }
        w.ptr(sg);
        w.ptr(skel);
        w.vec3(self.bounding_center);
        w.f32(self.bounding_sphere_radius);
        w.vec3(self.bounding_box_min);
        w.u32(self.unknown_3ch);
        w.vec3(self.bounding_box_max);
        w.u32(self.unknown_4ch);
        for li in 0..4 {
            match models
                .as_ref()
                .and_then(|m| m.list_offsets[li].map(|o| (m.id, o)))
            {
                Some((id, o)) => w.ptr_off(id, o),
                None => w.u64(0),
            }
        }
        w.f32(self.lod_dist_high);
        w.f32(self.lod_dist_med);
        w.f32(self.lod_dist_low);
        w.f32(self.lod_dist_vlow);
        w.u32(self.render_mask_flags_high);
        w.u32(self.render_mask_flags_med);
        w.u32(self.render_mask_flags_low);
        w.u32(self.render_mask_flags_vlow);
        w.ptr(joints);
        w.u16(self.unknown_98h);
        w.u16(
            models
                .as_ref()
                .map(|m| m.len.div_ceil(16) as u16)
                .unwrap_or(0),
        );
        w.u32(self.unknown_9ch);
        w.ptr(models.as_ref().map(|m| m.id));
        w.expect_len(start + 168, "DrawableBase")?;
        Ok(SharedDrawableBlocks {
            skeleton: Some(skel),
            joints: Some(joints),
        })
    }

    /// Add a stand-alone 168 byte `DrawableBase` block.
    pub fn write_block(&self, b: &mut ResourceBuilder, root: bool) -> Result<BlockId> {
        let mut w = BlockWriter::with_capacity(168);
        self.write_into(&mut w, b, root)?;
        Ok(b.add(Segment::System, w))
    }
}

impl Drawable {
    /// Add the 208 byte drawable block and everything it references (`Drawable.Write`).
    /// `root` is `true` for the root of a `.ydr` (writes the pages-info pointer).
    pub fn write_block(&self, b: &mut ResourceBuilder, root: bool) -> Result<BlockId> {
        let mut w = BlockWriter::with_capacity(208);
        self.base.write_into(&mut w, b, root)?;
        let name = b.opt_string(&self.name);
        let lights = b.add_array(&self.light_attributes)?;
        let bound = match &self.bound {
            Some(bd) => Some(bd.write_block(b, false)?),
            None => None,
        };
        w.ptr(name);
        w.list(lights, self.light_attributes.len());
        // TODO: `unknown_pointer` points at data the parser does not keep; written as null.
        w.u64(0);
        w.ptr(bound);
        w.expect_len(208, "Drawable")?;
        Ok(b.add(Segment::System, w))
    }

    /// Build a complete `.ydr` file (`YdrFile.Save`, legacy version 165).
    pub fn to_resource_bytes(&self) -> Result<Vec<u8>> {
        self.to_resource_bytes_as(crate::gen9::output_gen9())
    }

    /// Build a complete `.ydr` with the legacy (165) or gen9 (159) layout (`YdrFile.Save`).
    pub fn to_resource_bytes_as(&self, gen9: bool) -> Result<Vec<u8>> {
        if gen9 {
            let mut d = self.clone();
            d.ensure_gen9();
            let mut b = ResourceBuilder::new_gen9();
            let root = d.write_block(&mut b, true)?;
            return build_rsc7(b, root, crate::gen9::YDR_VERSION_G9);
        }
        let mut b = ResourceBuilder::new();
        let root = self.write_block(&mut b, true)?;
        build_rsc7(b, root, YDR_VERSION)
    }
}

impl DrawableDictionary {
    /// Add the 64 byte dictionary block with its drawables (`DrawableDictionary.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder, root: bool) -> Result<BlockId> {
        let hashes = b.add_u32s(&self.hashes);
        let mut ptrs = Vec::with_capacity(self.drawables.len());
        for d in &self.drawables {
            ptrs.push(Some(d.write_block(b, false)?));
        }
        let arr = b.add_pointer_array(&ptrs);
        let base = ResourceFileBase {
            vft: self.header.base.vft,
            unknown: self.header.base.unknown,
            pages_info_ptr: 0,
        };
        let mut w = BlockWriter::with_capacity(64);
        if root {
            w.file_base(b, &base);
        } else {
            w.u32(base.vft);
            w.u32(base.unknown);
            w.u64(0);
        }
        w.u32(self.header.unknown_10h);
        w.u32(self.header.unknown_14h);
        w.u32(self.header.unknown_18h);
        w.u32(self.header.unknown_1ch);
        w.list(hashes, self.hashes.len());
        w.list(arr, self.drawables.len());
        w.expect_len(64, "DrawableDictionary")?;
        Ok(b.add(Segment::System, w))
    }

    /// Build a complete `.ydd` file (`YddFile.Save`, legacy version 165).
    pub fn to_resource_bytes(&self) -> Result<Vec<u8>> {
        self.to_resource_bytes_as(crate::gen9::output_gen9())
    }

    /// Build a complete `.ydd` with the legacy (165) or gen9 (159) layout (`YddFile.Save`).
    pub fn to_resource_bytes_as(&self, gen9: bool) -> Result<Vec<u8>> {
        if gen9 {
            let mut d = self.clone();
            for dr in &mut d.drawables {
                dr.ensure_gen9();
            }
            let mut b = ResourceBuilder::new_gen9();
            let root = d.write_block(&mut b, true)?;
            return build_rsc7(b, root, crate::gen9::YDR_VERSION_G9);
        }
        let mut b = ResourceBuilder::new();
        let root = self.write_block(&mut b, true)?;
        build_rsc7(b, root, YDR_VERSION)
    }

    /// A new empty dictionary with CodeWalker's default header values (`FileUnknown = 1`,
    /// `Unknown_18h = 1`).
    pub fn new_empty() -> Self {
        let mut d = Self::default();
        d.header.base.unknown = 1;
        d.header.unknown_18h = 1;
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawable::tests::build_ydr;

    #[test]
    fn synthetic_ydr_write_roundtrip() {
        let d = Drawable::from_resource(&build_ydr()).unwrap();
        let bytes = d.to_resource_bytes().unwrap();
        let raw = crate::builder::parse_rsc7(&bytes).unwrap();
        let d2 = Drawable::from_resource(&raw).unwrap();
        assert_eq!(d2.name, d.name);
        assert_eq!(d2.light_attributes.len(), d.light_attributes.len());
        assert_eq!(d2.models.high.len(), d.models.high.len());
        let (g, g2) = (
            &d.models.high[0].geometries[0],
            &d2.models.high[0].geometries[0],
        );
        assert_eq!(
            g.vertex_buffer
                .as_ref()
                .unwrap()
                .data
                .as_ref()
                .map(|v| &v.bytes),
            g2.vertex_buffer
                .as_ref()
                .unwrap()
                .data
                .as_ref()
                .map(|v| &v.bytes)
        );
        assert_eq!(
            g.index_buffer.as_ref().unwrap().indices,
            g2.index_buffer.as_ref().unwrap().indices
        );
        let (s, s2) = (d.skeleton.as_ref().unwrap(), d2.skeleton.as_ref().unwrap());
        assert_eq!(s.bones.len(), s2.bones.len());
        assert_eq!(s.bones[1].name, s2.bones[1].name);
        // second write is stable
        let bytes2 = d2.to_resource_bytes().unwrap();
        assert_eq!(bytes, bytes2);
    }

    #[test]
    fn dictionary_write_roundtrip() {
        let d = Drawable::from_resource(&build_ydr()).unwrap();
        let mut dd = DrawableDictionary::new_empty();
        dd.hashes.push(cw_core::joaat_lower("test_prop"));
        dd.drawables.push(d);
        let bytes = dd.to_resource_bytes().unwrap();
        let raw = crate::builder::parse_rsc7(&bytes).unwrap();
        let dd2 = DrawableDictionary::from_resource(&raw).unwrap();
        assert_eq!(dd2.drawables.len(), 1);
        assert_eq!(dd2.hashes, dd.hashes);
    }
}
