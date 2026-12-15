//! Writing fragments (`.yft`): port of the `Write` methods of `Frag.cs` and `Clothes.cs`.
//!
//! [`FragType::to_resource_bytes`] builds a complete legacy `.yft` (resource version 162, like
//! `YftFile.Save`). The structures keep the raw bytes of their unknown fields (see the `raw`
//! fields in [`crate::frag`]); the writers start from those bytes (or from CodeWalker's defaults
//! for objects created from XML) and patch the known fields and the pointers.
//!
//! CodeWalker shares objects between the parts of a fragment and `GetBlocks` writes every
//! object once; the same is reproduced here for:
//!
//! * the skeleton (and joints) of the child drawables, which is the parent drawable's,
//! * the bounds of the child drawables, which are children of the archetype's composite bound
//!   (`FragDrawable::bound_alias`),
//! * `FragPhysicsLOD::bound`, which is the bound of archetype 1,
//! * the drawable of an environment cloth, which is the fragment's (cloth) drawable.
//!
//! Gen9 (version 171) is not supported: `TODO(gen9)`.

use cw_core::glam::Vec3;
use cw_core::{Error, Result};

use crate::bounds::{Bounds, BoundsData};
use crate::bounds_build::BoundsWriteOptions;
use crate::builder::{BlockId, BlockWriter, ResWrite, ResourceBuilder, Segment};
use crate::drawable_write::SharedDrawableBlocks;
use crate::frag::*;

/// `FragType` VFT of fragments created from XML.
pub const FRAG_TYPE_VFT: u32 = 1079456040;
/// `FragDrawable` VFT of drawables created from XML.
pub const FRAG_DRAWABLE_VFT: u32 = 1080060872;
/// VFT of `FragPhysicsLODGroup`.
pub const FRAG_LOD_GROUP_VFT: u32 = 1080055472;
/// VFT of `FragPhysicsLOD`.
pub const FRAG_LOD_VFT: u32 = 1080055512;
/// VFT of `FragPhysArchetype`.
pub const FRAG_ARCHETYPE_VFT: u32 = 1080215944;
/// VFT of `FragPhysTypeChild`.
pub const FRAG_CHILD_VFT: u32 = 1080061712;
/// VFT of `FragPhysEvtSet`.
pub const FRAG_EVT_SET_VFT: u32 = 1080060072;
/// VFT of `FragPhysTransforms`.
pub const FRAG_TRANSFORMS_VFT: u32 = 1080043536;
/// VFT of `FragPhysArticulatedBodyType`.
pub const FRAG_ARTICULATED_BODY_VFT: u32 = 1080211704;
/// VFT of `FragPhysJoint1DofType`.
pub const FRAG_JOINT1_VFT: u32 = 1080212656;
/// VFT of `FragPhysJoint3DofType`.
pub const FRAG_JOINT3_VFT: u32 = 1080212544;
/// VFT of `EnvironmentCloth`.
pub const ENV_CLOTH_VFT: u32 = 1080059352;
/// Default `FragPhysGroupNamesBlock.UnkVFT`.
pub const FRAG_GROUP_NAMES_UNK_VFT: u32 = 1095046985;

/// Sentinel written into the `*_pointer` fields of objects created from XML that CodeWalker
/// shares (skeleton of child drawables, bound of a LOD): equal pointers mean "same object".
pub const SHARED_POINTER: u64 = 1;

/// What CodeWalker derives from `Bounds.Owner` for bounds inside fragments.
pub(crate) const FRAG_BOUNDS: BoundsWriteOptions = BoundsWriteOptions {
    owner_is_fragment: true,
    no_composite_bvh: false,
};
/// Options of archetype 2's bound (`BoundComposite.BuildBVH` skips the BVH).
pub(crate) const FRAG_BOUNDS_ARCHETYPE2: BoundsWriteOptions = BoundsWriteOptions {
    owner_is_fragment: true,
    no_composite_bvh: true,
};

// ---------------------------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------------------------

fn put_u16(t: &mut [u8], at: usize, v: u16) {
    t[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(t: &mut [u8], at: usize, v: u32) {
    t[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u64(t: &mut [u8], at: usize, v: u64) {
    t[at..at + 8].copy_from_slice(&v.to_le_bytes());
}
fn put_f32(t: &mut [u8], at: usize, v: f32) {
    t[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_vec3(t: &mut [u8], at: usize, v: Vec3) {
    put_f32(t, at, v.x);
    put_f32(t, at + 4, v.y);
    put_f32(t, at + 8, v.z);
}

/// The structure bytes of an object: the kept raw bytes, or a zeroed template filled by `init`
/// (CodeWalker's field defaults).
fn template(raw: &[u8], len: usize, init: impl FnOnce(&mut [u8])) -> Vec<u8> {
    if raw.len() == len {
        raw.to_vec()
    } else {
        let mut t = vec![0u8; len];
        init(&mut t);
        t
    }
}

/// Zero the pointer slot of a template and record the pointer in `w` (`w` must already contain
/// the template bytes).
fn patch_opt_ptr(w: &mut BlockWriter, at: usize, target: Option<BlockId>) {
    if let Some(t) = target {
        w.patch_ptr(at, t, 0);
    }
}

fn zero_ptr(t: &mut [u8], at: usize) {
    put_u64(t, at, 0);
}

impl ResWrite for FragMatrix {
    /// `Matrix4F_s` (64 bytes).
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        for i in 0..4 {
            w.vec3(self.columns[i]);
            w.u32(self.flags[i]);
        }
        Ok(())
    }
}

impl FragMatrix {
    /// `new Matrix4F_s(float[12])`: the 12 floats are the 4 columns (identity unless exactly 12
    /// values are given); the flag words are `0x7f800001`.
    pub fn from_floats(a: &[f32]) -> Self {
        let columns = if a.len() == 12 {
            [
                Vec3::new(a[0], a[1], a[2]),
                Vec3::new(a[3], a[4], a[5]),
                Vec3::new(a[6], a[7], a[8]),
                Vec3::new(a[9], a[10], a[11]),
            ]
        } else {
            [Vec3::X, Vec3::Y, Vec3::Z, Vec3::ZERO]
        };
        Self {
            columns,
            flags: [0x7f80_0001; 4],
        }
    }

    /// `new Matrix4F_s(float.NaN)` style matrix with all components `v`.
    pub fn splat(v: f32) -> Self {
        Self {
            columns: [Vec3::splat(v); 4],
            flags: [0x7f80_0001; 4],
        }
    }

    /// `Matrix4F_s.ToArray`: the 12 floats of the 4 columns.
    pub fn to_floats(&self) -> [f32; 12] {
        let mut a = [0f32; 12];
        for (i, c) in self.columns.iter().enumerate() {
            a[i * 3] = c.x;
            a[i * 3 + 1] = c.y;
            a[i * 3 + 2] = c.z;
        }
        a
    }
}

// ---------------------------------------------------------------------------------------------
// Defaults of objects created from XML
// ---------------------------------------------------------------------------------------------

impl FragDrawable {
    /// A drawable with the defaults CodeWalker uses for objects created from XML
    /// (`FileVFT = 1080060872`, `Unknown_112h = 1`).
    pub fn new_default() -> Self {
        let mut base = crate::drawable_xml::new_base();
        base.file_base.vft = FRAG_DRAWABLE_VFT;
        Self {
            base,
            frag_matrix: FragMatrix::from_floats(&[]),
            ..Default::default()
        }
    }
}

impl FragPhysArticulatedBodyType {
    /// Defaults of `new FragPhysArticulatedBodyType()`.
    pub fn new_default() -> Self {
        Self {
            vft: FRAG_ARTICULATED_BODY_VFT,
            unknown_04h: 1,
            unknown_6ch: 1.0,
            ..Default::default()
        }
    }
}

impl FragPhysTypeGroup {
    /// Defaults of `new FragPhysTypeGroup()`.
    pub fn new_default() -> Self {
        Self {
            unk_byte51: 255,
            ..Default::default()
        }
    }
}

impl FragGlassWindow {
    /// Defaults of `new FragGlassWindow()` (`UnkUshort1 = 2`).
    pub fn new_default() -> Self {
        Self {
            unknown_ushort1: 2,
            ..Default::default()
        }
    }
}

impl FragPhysArchetype {
    /// Defaults of `new FragPhysArchetype()` (the public floats).
    pub fn new_default() -> Self {
        Self {
            unknown_floats_48h: [1.0, 150.0, std::f32::consts::TAU, 1.0],
            ..Default::default()
        }
    }
}

impl FragPhysicsLOD {
    /// `BuildChildrenData`: rebuild the per-child arrays from the children.
    pub fn build_children_data(&mut self) {
        self.children_unk_floats = self
            .children
            .iter()
            .map(|c| c.unk_float_from_parent)
            .collect();
        self.children_unk_vecs = self
            .children
            .iter()
            .map(|c| c.unk_vec_from_parent)
            .collect();
        self.children_inertia_tensors = self
            .children
            .iter()
            .map(|c| c.inertia_tensor_from_parent)
            .collect();
    }

    /// `BuildGroupsData`: rebuild the child/parent indices of the groups and the root group
    /// count from `ParentIndex` and the children's `GroupIndex`.
    pub fn build_groups_data(&mut self) {
        let mut root = 0u32;
        let n = self.groups.len();
        let parents: Vec<u8> = self.groups.iter().map(|g| g.parent_index).collect();
        for i in 0..n {
            if parents[i] == 255 {
                root += 1;
            }
            let mut cgi = 255u8;
            let mut cgc = 0u8;
            for (ii, p) in parents.iter().enumerate() {
                if *p as usize == i {
                    cgc = cgc.wrapping_add(1);
                    if cgi == 255 && cgc == 1 {
                        cgi = ii as u8;
                    }
                }
            }
            let mut ci = 255u8;
            let mut cc = 0u8;
            for (ii, ch) in self.children.iter().enumerate() {
                if ch.group_index as usize == i {
                    cc = cc.wrapping_add(1);
                    if cc == 1 {
                        ci = ii as u8;
                    }
                }
            }
            let g = &mut self.groups[i];
            g.child_group_index = cgi;
            g.child_group_count = cgc;
            g.child_index = ci;
            g.child_count = cc;
        }
        self.root_groups_count = root as u8;
    }
}

// ---------------------------------------------------------------------------------------------
// Writers
// ---------------------------------------------------------------------------------------------

/// Block ids of an archetype and its bound.
struct ArchetypeBlocks {
    id: BlockId,
    bound: Option<BlockId>,
    /// Block ids of the children of the archetype's composite bound.
    bound_children: Vec<Option<BlockId>>,
}

/// Block ids of the children of a composite bound written by `write_block_ex`.
fn composite_child_ids(b: &ResourceBuilder, id: BlockId, bound: &Bounds) -> Vec<Option<BlockId>> {
    let BoundsData::Composite(c) = &bound.data else {
        return Vec::new();
    };
    let n = c.children.len();
    // The header of a composite is 112 bytes of base data followed by the children pointer.
    let Some((arr, _)) = b.pointer_at(id, 112) else {
        return vec![None; n];
    };
    (0..n)
        .map(|i| b.pointer_at(arr, i * 8).map(|(t, _)| t))
        .collect()
}

/// What the child drawables of a physics LOD share with the parent drawable.
#[derive(Clone, Debug, Default)]
struct ParentCtx {
    /// Skeleton/joints blocks written for the parent drawable.
    shared: SharedDrawableBlocks,
    /// The parent's original skeleton pointer (child drawables with the same pointer share it).
    skeleton_ptr: u64,
    /// The parent's original joints pointer.
    joints_ptr: u64,
    /// Children of the parent drawable's composite bound.
    bound_children: Vec<Option<BlockId>>,
}

impl FragDrawable {
    /// Add the 336 byte drawable block and everything it references (`FragDrawable.Write`).
    /// `shared` gives skeleton/joints blocks that already exist; `bound_override` the block of
    /// a bound that already exists (the drawable's `bound` is then not written again).
    /// Returns the block id and the skeleton/joints blocks used.
    pub fn write_block_ex(
        &self,
        b: &mut ResourceBuilder,
        shared: &SharedDrawableBlocks,
        bound_override: Option<BlockId>,
    ) -> Result<(BlockId, SharedDrawableBlocks)> {
        let mut w = BlockWriter::with_capacity(336);
        let used = self.base.write_into_shared(&mut w, b, false, shared)?;
        let bound = match (bound_override, &self.bound) {
            (Some(id), _) => Some(id),
            (None, Some(bd)) => Some(bd.write_block_ex(b, false, &FRAG_BOUNDS)?),
            (None, None) => None,
        };
        let inds = b.add_u64s(&self.frag_matrices_inds);
        let mats = b.add_array(&self.frag_matrices)?;
        let name = b.opt_string(&self.name);

        let mut t = template(&self.raw_tail, 168, |t| put_u16(t, 0x112 - 0xA8, 1));
        put_u64(&mut t, 0, self.unknown_0a8h);
        for i in 0..4 {
            put_vec3(&mut t, 8 + i * 16, self.frag_matrix.columns[i]);
            put_u32(&mut t, 8 + i * 16 + 12, self.frag_matrix.flags[i]);
        }
        for at in [0xF0, 0xF8, 0x108, 0x130] {
            zero_ptr(&mut t, at - 0xA8);
        }
        put_u16(&mut t, 0x100 - 0xA8, self.frag_matrices_inds.len() as u16);
        put_u16(&mut t, 0x102 - 0xA8, self.frag_matrices.len() as u16);
        put_u16(&mut t, 0x110 - 0xA8, self.frag_matrices_count);
        w.bytes(&t);
        patch_opt_ptr(&mut w, 0xF0, bound);
        patch_opt_ptr(&mut w, 0xF8, inds);
        patch_opt_ptr(&mut w, 0x108, mats);
        patch_opt_ptr(&mut w, 0x130, name);
        w.expect_len(336, "FragDrawable")?;
        Ok((b.add(Segment::System, w), used))
    }

    /// [`Self::write_block_ex`] without sharing.
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        Ok(self
            .write_block_ex(b, &SharedDrawableBlocks::default(), None)?
            .0)
    }
}

impl FragBoneTransforms {
    /// Add the block (`FragBoneTransforms.Write`, 32 + 48 per item bytes).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut w = BlockWriter::with_capacity(32 + self.items.len() * 48);
        let mut t = template(&self.raw, 32, |_| {});
        t[0x10] = self.item_count1;
        t[0x11] = self.item_count2;
        put_u16(&mut t, 0x12, self.unknown_12h);
        w.bytes(&t);
        for it in &self.items {
            for r in it {
                w.vec4(*r);
            }
        }
        Ok(b.add(Segment::System, w))
    }
}

impl FragGlassWindow {
    /// Add the 112 byte block (`FragGlassWindow.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        if b.gen9 {
            return self.write_block_gen9(b);
        }
        let mut w = BlockWriter::with_capacity(112);
        let flag = |i: usize| -> u32 {
            if self.raw.len() == 112 {
                u32::from_le_bytes([
                    self.raw[i],
                    self.raw[i + 1],
                    self.raw[i + 2],
                    self.raw[i + 3],
                ])
            } else {
                0x7f80_0001
            }
        };
        for (i, row) in self.projection_rows.into_iter().enumerate() {
            w.vec3(row);
            w.u32(flag(i * 16 + 12));
        }
        for f in self.unknown_floats_30h {
            w.f32(f);
        }
        self.vertex_declaration.write(&mut w, b)?;
        w.f32(self.thickness);
        w.u16(self.unknown_ushort1);
        w.u16(self.flags);
        w.f32(self.unknown_floats_58h[0]);
        w.f32(self.unknown_floats_58h[1]);
        w.vec3(self.tangent);
        w.u32(flag(0x6C));
        w.expect_len(112, "FragGlassWindow")?;
        Ok(b.add(Segment::System, w))
    }
}

fn name_struct(name: &str) -> [u8; 40] {
    let mut out = [0u8; 40];
    for (i, ch) in name.chars().take(40).enumerate() {
        out[i] = (ch as u32 & 0xFF) as u8;
    }
    out
}

impl FragPhysTypeGroup {
    /// Add the 176 byte block (`FragPhysTypeGroup.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut w = BlockWriter::with_capacity(176);
        let raw_u32 = |at: usize| -> u32 {
            if self.raw.len() == 176 {
                u32::from_le_bytes([
                    self.raw[at],
                    self.raw[at + 1],
                    self.raw[at + 2],
                    self.raw[at + 3],
                ])
            } else {
                0
            }
        };
        for f in &self.unknown_floats[..4] {
            w.f32(*f);
        }
        for f in [
            self.strength,
            self.force_transmission_scale_up,
            self.force_transmission_scale_down,
            self.joint_stiffness,
            self.min_soft_angle1,
            self.max_soft_angle1,
            self.max_soft_angle2,
            self.max_soft_angle3,
            self.rotation_speed,
            self.rotation_strength,
            self.restoring_strength,
            self.restoring_max_torque,
            self.latch_strength,
            self.mass,
            self.unknown_floats[4],
        ] {
            w.f32(f);
        }
        for v in [
            self.child_group_index,
            self.parent_index,
            self.child_index,
            self.child_count,
            self.child_group_count,
            self.unk_byte51,
            self.glass_window_index,
            self.glass_flags,
        ] {
            w.u8(v);
        }
        w.f32(self.min_damage_force);
        w.f32(self.damage_health);
        for f in self.unknown_floats_5ch {
            w.f32(f);
        }
        w.u32(raw_u32(0x7C));
        w.bytes(&name_struct(&self.name));
        w.f32(self.unk_float_a8);
        w.u32(raw_u32(0xAC));
        w.expect_len(176, "FragPhysTypeGroup")?;
        Ok(b.add(Segment::System, w))
    }
}

impl FragPhysEvtSet {
    /// Add the 48 byte block (`FragPhysEvtSet.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let t = template(&self.raw, 48, |t| {
            put_u32(t, 0, FRAG_EVT_SET_VFT);
            put_u32(t, 4, 1);
        });
        Ok(b.add_bytes(Segment::System, t))
    }
}

impl FragPhysTransforms {
    /// Add the block (`FragPhysTransforms.Write`, 32 + 64 per matrix bytes).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut t = template(&self.raw, 32, |t| {
            put_u32(t, 0, FRAG_TRANSFORMS_VFT);
            put_u32(t, 4, 1);
        });
        put_u32(&mut t, 0x10, self.matrices.len() as u32);
        let mut w = BlockWriter::with_capacity(32 + self.matrices.len() * 64);
        w.bytes(&t);
        for m in &self.matrices {
            w.mat4(m);
        }
        Ok(b.add(Segment::System, w))
    }
}

impl FragPhysJointType {
    /// Add the joint block (`FragPhysJoint1DofType` 176 bytes, `FragPhysJoint3DofType` 240).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let n = Self::vector_count(self.joint_type);
        if self.vectors.len() != n {
            return Err(Error::invalid(format!(
                "joint with {} vectors, expected {n}",
                self.vectors.len()
            )));
        }
        let mut w = BlockWriter::with_capacity(32 + n * 16);
        w.u32(self.vft);
        w.u32(self.unknown_04h);
        w.u64(self.unknown_08h);
        w.f32(self.unknown_10h);
        w.u8(self.unknown_14h);
        w.u8(self.joint_type);
        w.u8(self.frag_index1);
        w.u8(self.frag_index2);
        w.u64(self.unknown_18h);
        for v in &self.vectors {
            w.vec4(*v);
        }
        Ok(b.add(Segment::System, w))
    }
}

impl FragPhysArticulatedBodyType {
    /// Add the 176 byte block with its joints and vectors (`FragPhysArticulatedBodyType.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut jids = Vec::with_capacity(self.joints.len());
        for j in &self.joints {
            jids.push(match j {
                Some(j) => Some(j.write_block(b)?),
                None => None,
            });
        }
        let joints = b.add_pointer_array(&jids);
        let vectors = b.add_vec4s(&self.unknown_vectors);
        let mut w = BlockWriter::with_capacity(176);
        w.u32(self.vft);
        w.u32(self.unknown_04h);
        w.u64(self.unknown_08h);
        for v in self.item_indices {
            w.u32(v);
        }
        w.u32(self.unknown_68h);
        w.f32(self.unknown_6ch);
        w.u64(self.unknown_70h);
        w.ptr(joints);
        w.ptr(vectors);
        w.u8(self.unknown_vectors.len() as u8);
        w.u8(self.joints.len() as u8);
        w.bytes(&self.item_flags);
        w.u64(self.unknown_a0h);
        w.u64(self.unknown_a8h);
        w.expect_len(176, "FragPhysArticulatedBodyType")?;
        Ok(b.add(Segment::System, w))
    }
}

fn write_archetype(
    b: &mut ResourceBuilder,
    a: &FragPhysArchetype,
    is_archetype2: bool,
) -> Result<ArchetypeBlocks> {
    let name = b.opt_string(&a.name);
    let (bound, bound_children) = match &a.bound {
        Some(bd) => {
            let opts = if is_archetype2 {
                &FRAG_BOUNDS_ARCHETYPE2
            } else {
                &FRAG_BOUNDS
            };
            let id = bd.write_block_ex(b, false, opts)?;
            (Some(id), composite_child_ids(b, id, bd))
        }
        None => (None, Vec::new()),
    };
    let mut t = template(&a.raw, 224, |t| {
        put_u32(t, 0, FRAG_ARCHETYPE_VFT);
        put_u32(t, 4, 1);
        put_u64(t, 0x10, 2);
        put_u32(t, 0x28, 1);
        put_u32(t, 0x2C, 0xFFFF_FFFF);
        put_u32(t, 0x30, 0x0001_0000);
        put_u32(t, 0x6C, 0x7fc0_0001);
        put_u32(t, 0x7C, 0x7fc0_0001);
        for at in [0x8C, 0x9C, 0xAC, 0xBC, 0xCC, 0xDC] {
            put_u32(t, at, 0x7f80_0001);
        }
    });
    zero_ptr(&mut t, 0x18);
    zero_ptr(&mut t, 0x20);
    put_f32(&mut t, 0x40, a.mass);
    put_f32(&mut t, 0x44, a.mass_inv);
    for (i, f) in a.unknown_floats_48h.iter().enumerate() {
        put_f32(&mut t, 0x48 + i * 4, *f);
    }
    put_vec3(&mut t, 0x60, a.inertia_tensor);
    put_vec3(&mut t, 0x70, a.inertia_tensor_inv);
    let mut w = BlockWriter::with_capacity(224);
    w.bytes(&t);
    patch_opt_ptr(&mut w, 0x18, name);
    patch_opt_ptr(&mut w, 0x20, bound);
    let id = b.add(Segment::System, w);
    Ok(ArchetypeBlocks {
        id,
        bound,
        bound_children,
    })
}

/// Write a child drawable: shares the parent's skeleton/joints (same original pointer) and the
/// composite child bound it aliases.
fn write_child_drawable(
    b: &mut ResourceBuilder,
    d: &FragDrawable,
    host: &[Option<BlockId>],
    ctx: &ParentCtx,
) -> Result<BlockId> {
    let share_skel =
        d.skeleton.is_some() && ctx.skeleton_ptr != 0 && d.skeleton_pointer == ctx.skeleton_ptr;
    let share_joints =
        d.joints.is_some() && ctx.joints_ptr != 0 && d.joints_pointer == ctx.joints_ptr;
    let shared = SharedDrawableBlocks {
        skeleton: if share_skel {
            ctx.shared.skeleton
        } else {
            None
        },
        joints: if share_joints {
            ctx.shared.joints
        } else {
            None
        },
    };
    let bound_override = d
        .bound_alias
        .and_then(|i| host.get(i).copied().flatten())
        .filter(|_| d.bound.is_some());
    Ok(d.write_block_ex(b, &shared, bound_override)?.0)
}

fn write_child(
    b: &mut ResourceBuilder,
    ch: &FragPhysTypeChild,
    host1: &[Option<BlockId>],
    host2: &[Option<BlockId>],
    ctx: &ParentCtx,
) -> Result<BlockId> {
    let d1 = match &ch.drawable1 {
        Some(d) => Some(write_child_drawable(b, d, host1, ctx)?),
        None => None,
    };
    let d2 = match &ch.drawable2 {
        Some(d) => Some(write_child_drawable(b, d, host2, ctx)?),
        None => None,
    };
    let evt = match &ch.evt_set {
        Some(e) => Some(e.write_block(b)?),
        None => None,
    };
    let mut t = template(&ch.raw, 256, |t| {
        put_u32(t, 0, FRAG_CHILD_VFT);
        put_u32(t, 4, 1);
    });
    put_f32(&mut t, 0x08, ch.pristine_mass);
    put_f32(&mut t, 0x0C, ch.damaged_mass);
    put_u16(&mut t, 0x10, ch.group_index);
    put_u16(&mut t, 0x12, ch.bone_tag);
    for at in [0xA0, 0xA8, 0xB0] {
        zero_ptr(&mut t, at);
    }
    let mut w = BlockWriter::with_capacity(256);
    w.bytes(&t);
    patch_opt_ptr(&mut w, 0xA0, d1);
    patch_opt_ptr(&mut w, 0xA8, d2);
    patch_opt_ptr(&mut w, 0xB0, evt);
    Ok(b.add(Segment::System, w))
}

fn write_lod(b: &mut ResourceBuilder, lod: &FragPhysicsLOD, ctx: &ParentCtx) -> Result<BlockId> {
    let art = match &lod.articulated_body {
        Some(a) => Some(a.write_block(b)?),
        None => None,
    };
    let unk_floats = b.add_f32s(&lod.children_unk_floats);
    let a1 = match &lod.archetype1 {
        Some(a) => Some(write_archetype(b, a, false)?),
        None => None,
    };
    let a2 = match &lod.archetype2 {
        Some(a) => Some(write_archetype(b, a, true)?),
        None => None,
    };
    // `lod.Bound` is `Archetype1.Bound` (the same object).
    let bound = match (&lod.bound, &lod.archetype1, &a1) {
        (Some(_), Some(arch), Some(ab))
            if ab.bound.is_some()
                && lod.bound_pointer != 0
                && lod.bound_pointer == arch.bound_pointer =>
        {
            ab.bound
        }
        (Some(bd), ..) => Some(bd.write_block_ex(b, false, &FRAG_BOUNDS)?),
        _ => None,
    };
    let mut gids = Vec::with_capacity(lod.groups.len());
    for g in &lod.groups {
        gids.push(g.write_block(b)?);
    }
    let groups = b.add_pointer_array(&gids.iter().map(|g| Some(*g)).collect::<Vec<_>>());
    let host1: &[Option<BlockId>] = match &a1 {
        Some(a) if !a.bound_children.is_empty() => &a.bound_children,
        _ => &ctx.bound_children,
    };
    let host2: &[Option<BlockId>] = match (&a2, &a1) {
        (Some(a), _) if !a.bound_children.is_empty() => &a.bound_children,
        (None, Some(a)) if !a.bound_children.is_empty() => &a.bound_children,
        _ => &ctx.bound_children,
    };
    let mut cids = Vec::with_capacity(lod.children.len());
    for ch in &lod.children {
        cids.push(Some(write_child(b, ch, host1, host2, ctx)?));
    }
    let children = b.add_pointer_array(&cids);
    let inertia = b.add_vec4s(&lod.children_inertia_tensors);
    let unk_vecs = b.add_vec4s(&lod.children_unk_vecs);
    let transforms = match &lod.frag_transforms {
        Some(t) => Some(t.write_block(b)?),
        None => None,
    };
    let ud1 = b.opt_bytes(Segment::System, lod.unknown_data1.clone());
    let ud2 = b.opt_bytes(Segment::System, lod.unknown_data2.clone());
    let names = if !gids.is_empty() || lod.group_names_pointer != 0 {
        let mut nw = BlockWriter::with_capacity(gids.len() * 8 + 8);
        for g in &gids {
            nw.ptr_off(*g, 128);
        }
        nw.u32(lod.group_names_tail[0]);
        nw.u32(lod.group_names_tail[1]);
        Some(b.add(Segment::System, nw))
    } else {
        None
    };

    let mut t = template(&lod.raw, 304, |t| {
        put_u32(t, 0, FRAG_LOD_VFT);
        put_u32(t, 4, 1);
        put_u32(t, 0x3C, 0x7fc0_0001);
        put_u32(t, 0x4C, 0x7fc0_0001);
        for at in [0x5C, 0x6C, 0x7C, 0x8C, 0x9C, 0xAC, 0xBC] {
            put_u32(t, at, 0x7f80_0001);
        }
        t[0x11C] = 1;
    });
    put_f32(&mut t, 0x14, lod.unknown_14h);
    put_f32(&mut t, 0x18, lod.unknown_18h);
    put_f32(&mut t, 0x1C, lod.unknown_1ch);
    put_vec3(&mut t, 0x30, lod.position_offset);
    put_vec3(&mut t, 0x40, lod.unknown_40h);
    put_vec3(&mut t, 0x50, lod.unknown_50h);
    for (i, d) in lod.damping.iter().enumerate() {
        put_vec3(&mut t, 0x60 + i * 16, *d);
    }
    for at in [
        0x20, 0x28, 0xC0, 0xC8, 0xD0, 0xD8, 0xE0, 0xE8, 0xF0, 0xF8, 0x100, 0x108, 0x110,
    ] {
        zero_ptr(&mut t, at);
    }
    t[0x118] = lod.unknown_data1.len() as u8;
    t[0x119] = lod.unknown_data2.len() as u8;
    t[0x11A] = lod.groups.len() as u8;
    t[0x11B] = lod.root_groups_count;
    t[0x11D] = lod.children.len() as u8;
    t[0x11E] = lod.children.len() as u8;
    let mut w = BlockWriter::with_capacity(304);
    w.bytes(&t);
    patch_opt_ptr(&mut w, 0x20, art);
    patch_opt_ptr(&mut w, 0x28, unk_floats);
    patch_opt_ptr(&mut w, 0xC0, names);
    patch_opt_ptr(&mut w, 0xC8, groups);
    patch_opt_ptr(&mut w, 0xD0, children);
    patch_opt_ptr(&mut w, 0xD8, a1.as_ref().map(|a| a.id));
    patch_opt_ptr(&mut w, 0xE0, a2.as_ref().map(|a| a.id));
    patch_opt_ptr(&mut w, 0xE8, bound);
    patch_opt_ptr(&mut w, 0xF0, inertia);
    patch_opt_ptr(&mut w, 0xF8, unk_vecs);
    patch_opt_ptr(&mut w, 0x100, transforms);
    patch_opt_ptr(&mut w, 0x108, ud1);
    patch_opt_ptr(&mut w, 0x110, ud2);
    Ok(b.add(Segment::System, w))
}

impl FragPhysicsLODGroup {
    fn write_block_ctx(&self, b: &mut ResourceBuilder, ctx: &ParentCtx) -> Result<BlockId> {
        let mut ids = [None; 3];
        for (i, l) in [&self.physics_lod1, &self.physics_lod2, &self.physics_lod3]
            .into_iter()
            .enumerate()
        {
            if let Some(l) = l {
                ids[i] = Some(write_lod(b, l, ctx)?);
            }
        }
        let mut t = template(&self.raw, 48, |t| {
            put_u32(t, 0, FRAG_LOD_GROUP_VFT);
            put_u32(t, 4, 1);
        });
        for at in [0x10, 0x18, 0x20] {
            zero_ptr(&mut t, at);
        }
        let mut w = BlockWriter::with_capacity(48);
        w.bytes(&t);
        patch_opt_ptr(&mut w, 0x10, ids[0]);
        patch_opt_ptr(&mut w, 0x18, ids[1]);
        patch_opt_ptr(&mut w, 0x20, ids[2]);
        Ok(b.add(Segment::System, w))
    }
}

// ---------------------------------------------------------------------------------------------
// Environment cloth
// ---------------------------------------------------------------------------------------------

impl ResWrite for ClothConstraint {
    /// `Unknown_C_004` (16 bytes).
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.u16(self.unknown_0h);
        w.u16(self.unknown_2h);
        w.f32(self.unknown_4h);
        w.f32(self.unknown_8h);
        w.f32(self.unknown_ch);
        Ok(())
    }
}

impl ClothInstanceTuning {
    /// Add the 64 byte block (`ClothInstanceTuning.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut w = BlockWriter::with_capacity(64);
        w.u32(self.vft);
        w.u32(self.unknown_04h);
        w.u64(self.unknown_08h);
        w.f32(self.unknown_10h);
        w.f32(self.unknown_14h);
        w.u64(self.unknown_18h);
        w.f32(self.unknown_20h);
        w.f32(self.unknown_24h);
        w.f32(self.unknown_28h);
        w.f32(self.unknown_2ch);
        w.u32(self.flags);
        w.f32(self.unknown_34h);
        w.f32(self.unknown_38h);
        w.u32(self.unknown_3ch);
        w.expect_len(64, "ClothInstanceTuning")?;
        Ok(b.add(Segment::System, w))
    }
}

/// Patch a `ResourceSimpleList64` header at `at` of a block under construction.
fn patch_list(w: &mut BlockWriter, at: usize, data: Option<BlockId>, count: usize) {
    if let Some(d) = data {
        w.patch_ptr(at, d, 0);
    }
    w.patch_u16(at + 8, count as u16);
    w.patch_u16(at + 10, count as u16);
}

impl ClothBridgeSimGfx {
    /// Add the 320 byte block with its lists (`ClothBridgeSimGfx.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut t = template(&self.raw, 0x140, |t| put_u32(t, 4, 1));
        put_u32(&mut t, 0x10, self.vertex_count);
        put_u32(&mut t, 0x14, self.unknown_14h);
        put_u32(&mut t, 0x18, self.unknown_18h);
        for at in [
            0x20, 0x30, 0x40, 0x60, 0x70, 0x80, 0xA0, 0xB0, 0xC0, 0xE0, 0xF0, 0x100, 0x128,
        ] {
            t[at..at + 16].fill(0);
        }
        let f = |b: &mut ResourceBuilder, v: &[f32]| b.add_f32s(v);
        let u = |b: &mut ResourceBuilder, v: &[u32]| b.add_u32s(v);
        let lists: [(usize, Option<BlockId>, usize); 13] = [
            (0x20, f(b, &self.unknown_20h), self.unknown_20h.len()),
            (0x30, f(b, &self.unknown_30h), self.unknown_30h.len()),
            (0x40, f(b, &self.unknown_40h), self.unknown_40h.len()),
            (0x60, f(b, &self.unknown_60h), self.unknown_60h.len()),
            (0x70, u(b, &self.unknown_70h), self.unknown_70h.len()),
            (0x80, u(b, &self.unknown_80h), self.unknown_80h.len()),
            (0xA0, f(b, &self.unknown_a0h), self.unknown_a0h.len()),
            (0xB0, u(b, &self.unknown_b0h), self.unknown_b0h.len()),
            (0xC0, u(b, &self.unknown_c0h), self.unknown_c0h.len()),
            (0xE0, b.add_u16s(&self.unknown_e0h), self.unknown_e0h.len()),
            (0xF0, b.add_u16s(&self.unknown_f0h), self.unknown_f0h.len()),
            (
                0x100,
                b.add_u16s(&self.unknown_100h),
                self.unknown_100h.len(),
            ),
            (0x128, u(b, &self.unknown_128h), self.unknown_128h.len()),
        ];
        let mut w = BlockWriter::with_capacity(0x140);
        w.bytes(&t);
        for (at, id, n) in lists {
            patch_list(&mut w, at, id, n);
        }
        Ok(b.add(Segment::System, w))
    }
}

impl VerletCloth {
    /// Add the 384 byte block with its lists, bound and behaviour (`VerletCloth.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let bound = match &self.bound {
            Some(bd) => Some(bd.write_block(b, false)?),
            None => None,
        };
        let behavior = self
            .behavior
            .as_ref()
            .map(|d| b.add_bytes(Segment::System, d.clone()));
        let u140 = self
            .unknown_140h_data
            .as_ref()
            .map(|d| b.add_bytes(Segment::System, d.clone()));
        let v2 = b.add_vec4s(&self.vertices2);
        let v1 = b.add_vec4s(&self.vertices);
        let c2 = b.add_array(&self.constraints2)?;
        let c1 = b.add_array(&self.constraints)?;
        let mut t = template(&self.raw, 0x180, |t| {
            put_u32(t, 4, 1);
            put_u32(t, 0x54, 1);
            put_u16(t, 0xF8, 3);
            put_u64(t, 0x138, 0x10_0000);
        });
        zero_ptr(&mut t, 0x18);
        zero_ptr(&mut t, 0x130);
        zero_ptr(&mut t, 0x140);
        for at in [0x70, 0x80, 0x100, 0x110] {
            t[at..at + 16].fill(0);
        }
        put_vec3(&mut t, 0x30, self.bb_min);
        put_u32(&mut t, 0x3C, self.unknown_3ch);
        put_vec3(&mut t, 0x40, self.bb_max);
        put_u32(&mut t, 0x4C, self.unknown_4ch);
        put_f32(&mut t, 0x50, self.unknown_50h);
        put_f32(&mut t, 0xA8, self.unknown_a8h);
        put_f32(&mut t, 0xAC, self.unknown_ach);
        put_u32(&mut t, 0xE8, self.unknown_e8h);
        put_u32(&mut t, 0xEC, self.constraint_count);
        put_u32(&mut t, 0xF0, self.vertex_count);
        put_u16(&mut t, 0xFA, self.unknown_fah);
        put_u16(&mut t, 0x148, self.unknown_148h);
        put_u16(&mut t, 0x14A, self.vertex_count2);
        put_f32(&mut t, 0x158, self.unknown_158h);
        let mut w = BlockWriter::with_capacity(0x180);
        w.bytes(&t);
        patch_opt_ptr(&mut w, 0x18, bound);
        patch_opt_ptr(&mut w, 0x130, behavior);
        patch_opt_ptr(&mut w, 0x140, u140);
        patch_list(&mut w, 0x70, v2, self.vertices2.len());
        patch_list(&mut w, 0x80, v1, self.vertices.len());
        patch_list(&mut w, 0x100, c2, self.constraints2.len());
        patch_list(&mut w, 0x110, c1, self.constraints.len());
        Ok(b.add(Segment::System, w))
    }
}

impl MorphData {
    /// Add the 400 byte block with its lists (`Unknown_C_006.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut t = template(&self.raw, 0x190, |_| {});
        for at in [
            0x50, 0x60, 0x70, 0x80, 0x90, 0xA0, 0xB0, 0xC0, 0xD0, 0xE0, 0x150, 0x160,
        ] {
            t[at..at + 16].fill(0);
        }
        put_u32(&mut t, 0x180, self.unknown_180h);
        let lists: [(usize, Option<BlockId>, usize); 12] = [
            (0x50, b.add_vec4s(&self.unknown_50h), self.unknown_50h.len()),
            (0x60, b.add_u16s(&self.unknown_60h), self.unknown_60h.len()),
            (0x70, b.add_u16s(&self.unknown_70h), self.unknown_70h.len()),
            (0x80, b.add_u16s(&self.unknown_80h), self.unknown_80h.len()),
            (0x90, b.add_u16s(&self.unknown_90h), self.unknown_90h.len()),
            (0xA0, b.add_vec4s(&self.unknown_a0h), self.unknown_a0h.len()),
            (0xB0, b.add_u16s(&self.unknown_b0h), self.unknown_b0h.len()),
            (0xC0, b.add_u16s(&self.unknown_c0h), self.unknown_c0h.len()),
            (0xD0, b.add_u16s(&self.unknown_d0h), self.unknown_d0h.len()),
            (0xE0, b.add_u16s(&self.unknown_e0h), self.unknown_e0h.len()),
            (
                0x150,
                b.add_u16s(&self.unknown_150h),
                self.unknown_150h.len(),
            ),
            (
                0x160,
                b.add_u16s(&self.unknown_160h),
                self.unknown_160h.len(),
            ),
        ];
        let mut w = BlockWriter::with_capacity(0x190);
        w.bytes(&t);
        for (at, id, n) in lists {
            patch_list(&mut w, at, id, n);
        }
        Ok(b.add(Segment::System, w))
    }
}

impl MorphController {
    /// Add the 64 byte block with its data (`MorphController.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut d = [None; 3];
        for (i, x) in [&self.data18, &self.data20, &self.data28]
            .into_iter()
            .enumerate()
        {
            if let Some(x) = x {
                d[i] = Some(x.write_block(b)?);
            }
        }
        let mut t = vec![0u8; 0x40];
        put_u32(&mut t, 0, self.vft);
        put_u32(&mut t, 4, 1);
        let mut w = BlockWriter::with_capacity(0x40);
        w.bytes(&t);
        patch_opt_ptr(&mut w, 0x18, d[0]);
        patch_opt_ptr(&mut w, 0x20, d[1]);
        patch_opt_ptr(&mut w, 0x28, d[2]);
        Ok(b.add(Segment::System, w))
    }
}

impl ClothController {
    /// Add the 128 byte block with its parts (`ClothController.Write`).
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let morph = match &self.morph_controller {
            Some(m) => Some(m.write_block(b)?),
            None => None,
        };
        let bridge = match &self.bridge_sim_gfx {
            Some(x) => Some(x.write_block(b)?),
            None => None,
        };
        let mut v = [None; 3];
        for (i, c) in [
            &self.verlet_cloth1,
            &self.verlet_cloth2,
            &self.verlet_cloth3,
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(c) = c {
                v[i] = Some(c.write_block(b)?);
            }
        }
        let mut t = template(&self.raw, 0x80, |t| put_u32(t, 4, 1));
        for at in [0x10, 0x18, 0x20, 0x28, 0x30] {
            zero_ptr(&mut t, at);
        }
        put_u32(&mut t, 0x50, self.cloth_type);
        t[0x58..0x78].copy_from_slice(&name_struct(&self.name)[..32]);
        put_f32(&mut t, 0x78, self.unknown_78h);
        let mut w = BlockWriter::with_capacity(0x80);
        w.bytes(&t);
        patch_opt_ptr(&mut w, 0x10, bridge);
        patch_opt_ptr(&mut w, 0x18, morph);
        patch_opt_ptr(&mut w, 0x20, v[0]);
        patch_opt_ptr(&mut w, 0x28, v[1]);
        patch_opt_ptr(&mut w, 0x30, v[2]);
        Ok(b.add(Segment::System, w))
    }
}

impl EnvironmentCloth {
    /// Add the 128 byte block with its parts (`EnvironmentCloth.Write`). `drawable` is the block
    /// of the fragment drawable the cloth belongs to.
    pub fn write_block(
        &self,
        b: &mut ResourceBuilder,
        drawable: Option<BlockId>,
    ) -> Result<BlockId> {
        let tuning = match &self.instance_tuning {
            Some(x) => Some(x.write_block(b)?),
            None => None,
        };
        let controller = match &self.controller {
            Some(x) => Some(x.write_block(b)?),
            None => None,
        };
        let unk = b.add_u32s(&self.unknown_data);
        let mut t = template(&self.raw, 0x80, |t| {
            put_u32(t, 0, ENV_CLOTH_VFT);
            put_u32(t, 4, 1);
        });
        for at in [0x10, 0x18, 0x28, 0x60] {
            zero_ptr(&mut t, at);
        }
        put_u16(&mut t, 0x68, self.unknown_data.len() as u16);
        put_u16(&mut t, 0x6A, self.unknown_data.len() as u16);
        put_u32(&mut t, 0x78, self.unknown_78h);
        let mut w = BlockWriter::with_capacity(0x80);
        w.bytes(&t);
        patch_opt_ptr(&mut w, 0x10, tuning);
        patch_opt_ptr(&mut w, 0x18, drawable);
        patch_opt_ptr(&mut w, 0x28, controller);
        patch_opt_ptr(&mut w, 0x60, unk);
        Ok(b.add(Segment::System, w))
    }
}

// ---------------------------------------------------------------------------------------------
// FragType
// ---------------------------------------------------------------------------------------------

impl FragType {
    /// Add the 304 byte `FragType` block and everything it references (`FragType.Write`).
    /// `root` adds the pages-info pointer (always `true` for a `.yft`).
    pub fn write_block(&self, b: &mut ResourceBuilder, root: bool) -> Result<BlockId> {
        if self.gen9 && !b.gen9 {
            return Err(Error::unsupported("writing gen9 fragments as legacy"));
        }
        if root {
            b.pages_info();
        }
        // The parent drawable (`Drawable ?? DrawableCloth`) goes first: its skeleton and joints
        // are shared with the child drawables.
        let mut parent_shared = SharedDrawableBlocks::default();
        let mut parent_ptrs = (0u64, 0u64);
        let mut parent_bound_children = Vec::new();
        let write_parent = |b: &mut ResourceBuilder,
                            d: &FragDrawable,
                            parent_shared: &mut SharedDrawableBlocks,
                            parent_ptrs: &mut (u64, u64),
                            parent_bound_children: &mut Vec<Option<BlockId>>|
         -> Result<BlockId> {
            let (id, used) = d.write_block_ex(b, &SharedDrawableBlocks::default(), None)?;
            *parent_shared = used;
            *parent_ptrs = (d.skeleton_pointer, d.joints_pointer);
            if let Some(bd) = &d.bound
                && let Some((bid, _)) = b.pointer_at(id, 0xF0)
            {
                *parent_bound_children = composite_child_ids(b, bid, bd);
            }
            Ok(id)
        };
        let mut drawable = None;
        let mut drawable_cloth = None;
        if let Some(d) = &self.drawable {
            drawable = Some(write_parent(
                b,
                d,
                &mut parent_shared,
                &mut parent_ptrs,
                &mut parent_bound_children,
            )?);
        }
        if let Some(d) = &self.drawable_cloth {
            if drawable.is_some() {
                drawable_cloth = Some(d.write_block(b)?);
            } else {
                drawable_cloth = Some(write_parent(
                    b,
                    d,
                    &mut parent_shared,
                    &mut parent_ptrs,
                    &mut parent_bound_children,
                )?);
            }
        }
        let mut arr_ids = Vec::with_capacity(self.drawable_array.len());
        for d in &self.drawable_array {
            arr_ids.push(Some(d.write_block(b)?));
        }
        let darray = b.add_pointer_array(&arr_ids);
        let mut name_ids = Vec::with_capacity(self.drawable_array_names.len());
        for n in &self.drawable_array_names {
            name_ids.push(b.opt_string(n));
        }
        let danames = b.add_pointer_array(&name_ids);
        let name = b.opt_string(&self.name);
        let bone_transforms = match &self.bone_transforms {
            Some(x) => Some(x.write_block(b)?),
            None => None,
        };
        let mut gw = Vec::with_capacity(self.glass_windows.len());
        for g in &self.glass_windows {
            gw.push(Some(g.write_block(b)?));
        }
        let glass = b.add_pointer_array(&gw);
        let ctx = ParentCtx {
            shared: parent_shared,
            skeleton_ptr: parent_ptrs.0,
            joints_ptr: parent_ptrs.1,
            bound_children: parent_bound_children,
        };
        let physics = match &self.physics_lod_group {
            Some(g) => Some(g.write_block_ctx(b, &ctx)?),
            None => None,
        };
        let vgw = match &self.vehicle_glass_windows {
            Some(v) => {
                let mut v = v.clone();
                v.build_offsets();
                Some(b.add_bytes(Segment::System, v.to_bytes()))
            }
            None => None,
        };
        let lights = b.add_array(&self.light_attributes)?;
        let mut cloth_ids = Vec::with_capacity(self.env_cloths.len());
        for c in &self.env_cloths {
            cloth_ids.push(match c {
                Some(c) => {
                    let d = match c.drawable {
                        ClothDrawable::None => None,
                        ClothDrawable::Main => drawable,
                        ClothDrawable::Cloth => drawable_cloth,
                    };
                    Some(c.write_block(b, d)?)
                }
                None => None,
            });
        }
        let cloths = b.add_pointer_array(&cloth_ids);

        let mut t = template(&self.raw, 304, |_| {});
        put_vec3(&mut t, 0x20, self.bounding_sphere_center);
        put_f32(&mut t, 0x2C, self.bounding_sphere_radius);
        for at in [
            0x30, 0x38, 0x40, 0x58, 0x60, 0xA8, 0xE0, 0xF0, 0xF8, 0x110, 0x120,
        ] {
            zero_ptr(&mut t, at);
        }
        put_u32(&mut t, 0x48, self.drawable_array.len() as u32);
        put_u32(
            &mut t,
            0x4C,
            if self.drawable_array.is_empty() {
                -1i32 as u32
            } else {
                0
            },
        );
        t[0x68..0x70].fill(0);
        t[0x118..0x120].fill(0);
        for (i, v) in self.unknown_b0h.iter().enumerate() {
            put_u32(&mut t, 0xB0 + i * 4, *v as u32);
        }
        put_f32(&mut t, 0xCC, self.unknown_cch);
        put_f32(&mut t, 0xD0, self.gravity_factor);
        put_f32(&mut t, 0xD4, self.buoyancy_factor);
        t[0xD9] = self.glass_windows.len() as u8;
        let mut w = BlockWriter::with_capacity(304);
        if root {
            w.file_base(b, &self.file_base);
        } else {
            w.u32(self.file_base.vft);
            w.u32(self.file_base.unknown);
            w.u64(0);
        }
        w.bytes(&t[16..]);
        patch_opt_ptr(&mut w, 0x30, drawable);
        patch_opt_ptr(&mut w, 0x38, darray);
        patch_opt_ptr(&mut w, 0x40, danames);
        patch_opt_ptr(&mut w, 0x58, name);
        patch_list(&mut w, 0x60, cloths, self.env_cloths.len());
        patch_opt_ptr(&mut w, 0xA8, bone_transforms);
        patch_opt_ptr(&mut w, 0xE0, glass);
        patch_opt_ptr(&mut w, 0xF0, physics);
        patch_opt_ptr(&mut w, 0xF8, drawable_cloth);
        patch_list(&mut w, 0x110, lights, self.light_attributes.len());
        patch_opt_ptr(&mut w, 0x120, vgw);
        w.expect_len(304, "FragType")?;
        Ok(b.add(Segment::System, w))
    }

    /// Build a complete `.yft` file (`YftFile.Save`, legacy version 162).
    pub fn to_resource_bytes(&self) -> Result<Vec<u8>> {
        self.to_resource_bytes_as(self.gen9 || crate::gen9::output_gen9())
    }
}
