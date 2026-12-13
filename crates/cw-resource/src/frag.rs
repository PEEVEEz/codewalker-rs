//! Fragments (YFT): drawables with physics LOD groups, children, glass windows
//! (port of `Frag.cs` and `YftFile.cs`).
//!
//! The main goal is getting every renderable drawable out of a fragment, see
//! [`FragType::all_drawables`]. Both legacy (gen8, version 162) and gen9
//! (version 171) resources are read.
//!
//! Environment cloth, articulated bodies/joints, vehicle glass windows and event sets are
//! parsed too, and the structures keep what is needed to write them back
//! (see `frag_write.rs`; XML in `frag_xml.rs`).

use std::ops::Deref;

use cw_core::error::ResultExt;
use cw_core::glam::{Mat4, Vec3, Vec4};
use cw_core::{JenkIndex, RawResource, Result};

use crate::base::{ListHeader, ResourceFileBase};
use crate::bounds::Bounds;
use crate::drawable::{DrawableBase, DrawableGeometry, LightAttributes, is_gen9_version};
use crate::reader::{ResCursor, ResRead, ResourceReader};
use crate::shader::{ShaderFx, ShaderGroup};
use crate::vertex::{VertexDeclaration, VertexDeclarationG9};

/// Resource version of a legacy YFT.
pub const YFT_VERSION: u32 = 162;
/// Resource version of a gen9 YFT.
pub const YFT_VERSION_GEN9: u32 = 171;
const GEN9_YFT_VERSIONS: [u32; 1] = [171];

/// `Matrix4F_s` (64 bytes): 4 columns (xyz + a flags word each).
#[derive(Clone, Copy, Debug, Default)]
pub struct FragMatrix {
    /// Column vectors 1..4 (column 4 is the translation).
    pub columns: [Vec3; 4],
    /// Flags word stored after each column.
    pub flags: [u32; 4],
}

impl FragMatrix {
    /// As a glam transform (same memory convention as SharpDX `Matrix`).
    pub fn to_mat4(&self) -> Mat4 {
        Mat4::from_cols(
            self.columns[0].extend(0.0),
            self.columns[1].extend(0.0),
            self.columns[2].extend(0.0),
            self.columns[3].extend(1.0),
        )
    }
}

impl ResRead for FragMatrix {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let mut m = Self::default();
        for i in 0..4 {
            m.columns[i] = c.vec3()?;
            m.flags[i] = c.u32()?;
        }
        Ok(m)
    }
}

/// `FragDrawable` (336 bytes): a drawable inside a fragment. Dereferences to [`DrawableBase`].
///
/// Child drawables of physics LODs usually have no shader group of their own
/// (their geometries index the parent fragment's shader group); use
/// [`FragType::shader_for`] to resolve shaders.
#[derive(Clone, Debug, Default)]
pub struct FragDrawable {
    /// Shared drawable data (models, shaders, skeleton, ...).
    pub base: DrawableBase,
    /// Unknown at 0xA8.
    pub unknown_0a8h: u64,
    /// Local fragment matrix at 0xB0.
    pub frag_matrix: FragMatrix,
    /// Pointer to the bound.
    pub bound_pointer: u64,
    /// Pointer to the matrix index list.
    pub frag_matrices_inds_pointer: u64,
    /// Matrix index count.
    pub frag_matrices_inds_count: u16,
    /// Matrix capacity.
    pub frag_matrices_capacity: u16,
    /// Pointer to the matrices.
    pub frag_matrices_pointer: u64,
    /// Matrix count.
    pub frag_matrices_count: u16,
    /// Pointer to the name.
    pub name_pointer: u64,
    /// Collision bound, if any.
    pub bound: Option<Bounds>,
    /// Matrix indices.
    pub frag_matrices_inds: Vec<u64>,
    /// Matrices (read up to the capacity).
    pub frag_matrices: Vec<FragMatrix>,
    /// Name.
    pub name: String,
    /// The 168 bytes of the structure after the [`DrawableBase`] (unknown fields), kept for
    /// lossless writing. Empty for drawables created from XML.
    pub raw_tail: Vec<u8>,
    /// For drawables of physics LOD children: the index of the composite child bound (of the
    /// archetype's, or else the parent drawable's, composite bound) that the drawable's own
    /// `bound` pointer aliased in the file. The writer then points at that block instead of
    /// writing `bound` again (CodeWalker shares the object). Set by [`FragType::from_resource`].
    pub bound_alias: Option<usize>,
}

impl Deref for FragDrawable {
    type Target = DrawableBase;
    fn deref(&self) -> &DrawableBase {
        &self.base
    }
}

impl ResRead for FragDrawable {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let base = c.read::<DrawableBase>()?;
        let raw_tail = c.r.bytes(c.addr, 168)?;
        let unknown_0a8h = c.u64()?;
        let frag_matrix = c.read::<FragMatrix>()?;
        let bound_pointer = c.u64()?;
        let frag_matrices_inds_pointer = c.u64()?;
        let frag_matrices_inds_count = c.u16()?;
        let frag_matrices_capacity = c.u16()?;
        c.skip(4);
        let frag_matrices_pointer = c.u64()?;
        let frag_matrices_count = c.u16()?;
        c.skip(2 + 4 + 24);
        let name_pointer = c.u64()?;
        c.skip(24);
        let r = c.r;
        let bound = r
            .read_at::<Bounds>(bound_pointer)
            .context("reading frag drawable bound")?;
        let frag_matrices_inds = r.u64s(
            frag_matrices_inds_pointer,
            frag_matrices_inds_count as usize,
        )?;
        let frag_matrices =
            r.read_array::<FragMatrix>(frag_matrices_pointer, frag_matrices_capacity as usize)?;
        let name = r.string_at(name_pointer)?;
        Ok(Self {
            base,
            unknown_0a8h,
            frag_matrix,
            bound_pointer,
            frag_matrices_inds_pointer,
            frag_matrices_inds_count,
            frag_matrices_capacity,
            frag_matrices_pointer,
            frag_matrices_count,
            name_pointer,
            bound,
            frag_matrices_inds,
            frag_matrices,
            name,
            raw_tail,
            bound_alias: None,
        })
    }
}

/// `FragBoneTransforms`: 3x4 bone matrices.
#[derive(Clone, Debug, Default)]
pub struct FragBoneTransforms {
    /// Item count.
    pub item_count1: u8,
    /// Item count (copy).
    pub item_count2: u8,
    /// Unknown at 0x12.
    pub unknown_12h: u16,
    /// Rows of each 3x4 matrix (`Matrix3_s`).
    pub items: Vec<[Vec4; 3]>,
    /// The 32 header bytes (unknown fields), kept for lossless writing. Empty if created from XML.
    pub raw: Vec<u8>,
}

impl ResRead for FragBoneTransforms {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.r.bytes(c.addr, 32)?;
        c.skip(16);
        let item_count1 = c.u8()?;
        let item_count2 = c.u8()?;
        let unknown_12h = c.u16()?;
        c.skip(4 + 8);
        let mut items = Vec::with_capacity(item_count1 as usize);
        for _ in 0..item_count1 {
            items.push([c.vec4()?, c.vec4()?, c.vec4()?]);
        }
        Ok(Self {
            item_count1,
            item_count2,
            unknown_12h,
            items,
            raw,
        })
    }
}

/// `FragGlassWindow` (112 bytes, legacy).
#[derive(Clone, Debug, Default)]
pub struct FragGlassWindow {
    /// Projection matrix rows 1..3.
    pub projection_rows: [Vec3; 3],
    /// Unknown floats at 0x30..0x40.
    pub unknown_floats_30h: [f32; 4],
    /// Vertex declaration of the glass vertices (converted to legacy form for gen9).
    pub vertex_declaration: VertexDeclaration,
    /// Gen9 vertex declaration, if the fragment is gen9.
    pub vertex_declaration_g9: Option<VertexDeclarationG9>,
    /// Glass thickness.
    pub thickness: f32,
    /// Unknown at 0x54 (2).
    pub unknown_ushort1: u16,
    /// Flags.
    pub flags: u16,
    /// UV scale/offset floats.
    pub unknown_floats_58h: [f32; 2],
    /// Tangent.
    pub tangent: Vec3,
    /// The 112 structure bytes of a legacy window (unknown flag words), kept for lossless
    /// writing. Empty if created from XML or read from a gen9 file.
    pub raw: Vec<u8>,
}

impl ResRead for FragGlassWindow {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = if c.r.gen9 {
            Vec::new()
        } else {
            c.r.bytes(c.addr, 112)?
        };
        let mut projection_rows = [Vec3::ZERO; 3];
        for row in &mut projection_rows {
            *row = c.vec3()?;
            c.skip(4);
        }
        let unknown_floats_30h = [c.f32()?, c.f32()?, c.f32()?, c.f32()?];
        let (vertex_declaration, vertex_declaration_g9) = if c.r.gen9 {
            let g9 = c.read::<VertexDeclarationG9>()?;
            (g9.to_legacy_declaration(), Some(g9))
        } else {
            (c.read::<VertexDeclaration>()?, None)
        };
        let thickness = c.f32()?;
        let unknown_ushort1 = c.u16()?;
        let flags = c.u16()?;
        let unknown_floats_58h = [c.f32()?, c.f32()?];
        let tangent = c.vec3()?;
        c.skip(4);
        Ok(Self {
            projection_rows,
            unknown_floats_30h,
            vertex_declaration,
            vertex_declaration_g9,
            thickness,
            unknown_ushort1,
            flags,
            unknown_floats_58h,
            tangent,
            raw,
        })
    }
}

/// `FragPhysTypeGroup` (176 bytes): a breakable group of children.
#[derive(Clone, Debug, Default)]
pub struct FragPhysTypeGroup {
    /// Strength.
    pub strength: f32,
    /// Force transmission scale up.
    pub force_transmission_scale_up: f32,
    /// Force transmission scale down.
    pub force_transmission_scale_down: f32,
    /// Joint stiffness.
    pub joint_stiffness: f32,
    /// Min soft angle 1.
    pub min_soft_angle1: f32,
    /// Max soft angle 1.
    pub max_soft_angle1: f32,
    /// Max soft angle 2.
    pub max_soft_angle2: f32,
    /// Max soft angle 3.
    pub max_soft_angle3: f32,
    /// Rotation speed.
    pub rotation_speed: f32,
    /// Rotation strength.
    pub rotation_strength: f32,
    /// Restoring strength.
    pub restoring_strength: f32,
    /// Restoring max torque.
    pub restoring_max_torque: f32,
    /// Latch strength.
    pub latch_strength: f32,
    /// Mass.
    pub mass: f32,
    /// Index of the first child group (255 = none).
    pub child_group_index: u8,
    /// Parent group index.
    pub parent_index: u8,
    /// Index of the first child.
    pub child_index: u8,
    /// Number of children.
    pub child_count: u8,
    /// Number of child groups.
    pub child_group_count: u8,
    /// Always 255.
    pub unk_byte51: u8,
    /// Index into the glass windows.
    pub glass_window_index: u8,
    /// Glass flags (2 = glass).
    pub glass_flags: u8,
    /// Min damage force.
    pub min_damage_force: f32,
    /// Damage health.
    pub damage_health: f32,
    /// Unknown floats at 0x5C..0x7C.
    pub unknown_floats_5ch: [f32; 8],
    /// Group name.
    pub name: String,
    /// Unknown float at 0xA8.
    pub unk_float_a8: f32,
    /// The 4 unknown floats at 0x00..0x10 and 0x48.
    pub unknown_floats: [f32; 5],
    /// The 176 structure bytes (unknown words at 0x7C and 0xAC), kept for lossless writing.
    /// Empty if created from XML.
    pub raw: Vec<u8>,
}

impl ResRead for FragPhysTypeGroup {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.r.bytes(c.addr, 176)?;
        let mut unknown_floats = [0f32; 5];
        for f in unknown_floats.iter_mut().take(4) {
            *f = c.f32()?;
        }
        let strength = c.f32()?;
        let force_transmission_scale_up = c.f32()?;
        let force_transmission_scale_down = c.f32()?;
        let joint_stiffness = c.f32()?;
        let min_soft_angle1 = c.f32()?;
        let max_soft_angle1 = c.f32()?;
        let max_soft_angle2 = c.f32()?;
        let max_soft_angle3 = c.f32()?;
        let rotation_speed = c.f32()?;
        let rotation_strength = c.f32()?;
        let restoring_strength = c.f32()?;
        let restoring_max_torque = c.f32()?;
        let latch_strength = c.f32()?;
        let mass = c.f32()?;
        unknown_floats[4] = c.f32()?;
        let child_group_index = c.u8()?;
        let parent_index = c.u8()?;
        let child_index = c.u8()?;
        let child_count = c.u8()?;
        let child_group_count = c.u8()?;
        let unk_byte51 = c.u8()?;
        let glass_window_index = c.u8()?;
        let glass_flags = c.u8()?;
        let min_damage_force = c.f32()?;
        let damage_health = c.f32()?;
        let mut unknown_floats_5ch = [0f32; 8];
        for f in &mut unknown_floats_5ch {
            *f = c.f32()?;
        }
        c.skip(4);
        let name = String::from_utf8_lossy(c.bytes(40)?)
            .split('\0')
            .next()
            .unwrap_or("")
            .to_string();
        let unk_float_a8 = c.f32()?;
        c.skip(4);
        if !name.is_empty() {
            JenkIndex::global().ensure(&name);
        }
        Ok(Self {
            strength,
            force_transmission_scale_up,
            force_transmission_scale_down,
            joint_stiffness,
            min_soft_angle1,
            max_soft_angle1,
            max_soft_angle2,
            max_soft_angle3,
            rotation_speed,
            rotation_strength,
            restoring_strength,
            restoring_max_torque,
            latch_strength,
            mass,
            child_group_index,
            parent_index,
            child_index,
            child_count,
            child_group_count,
            unk_byte51,
            glass_window_index,
            glass_flags,
            min_damage_force,
            damage_health,
            unknown_floats_5ch,
            name,
            unk_float_a8,
            unknown_floats,
            raw,
        })
    }
}

/// `FragPhysTypeChild` (256 bytes): one physics child with up to two drawables
/// (undamaged and damaged).
#[derive(Clone, Debug, Default)]
pub struct FragPhysTypeChild {
    /// Mass when intact.
    pub pristine_mass: f32,
    /// Mass when damaged.
    pub damaged_mass: f32,
    /// Index of the group this child belongs to.
    pub group_index: u16,
    /// Bone tag the child is attached to.
    pub bone_tag: u16,
    /// Pointer to drawable 1 (undamaged).
    pub drawable1_pointer: u64,
    /// Pointer to drawable 2 (damaged).
    pub drawable2_pointer: u64,
    /// Pointer to the event set.
    pub evt_set_pointer: u64,
    /// Undamaged drawable.
    pub drawable1: Option<FragDrawable>,
    /// Damaged drawable.
    pub drawable2: Option<FragDrawable>,
    /// Unknown float from the parent LOD's `children_unk_floats`.
    pub unk_float_from_parent: f32,
    /// Unknown vector from the parent LOD.
    pub unk_vec_from_parent: Vec4,
    /// Inertia tensor from the parent LOD.
    pub inertia_tensor_from_parent: Vec4,
    /// The 256 structure bytes (unknown fields), kept for lossless writing. Empty if created
    /// from XML.
    pub raw: Vec<u8>,
    /// The event set (`FragPhysEvtSet`), if any.
    pub evt_set: Option<FragPhysEvtSet>,
}

impl FragPhysTypeChild {
    /// The drawables of this child (1 and 2).
    pub fn drawables(&self) -> impl Iterator<Item = &FragDrawable> {
        self.drawable1.iter().chain(self.drawable2.iter())
    }
}

impl ResRead for FragPhysTypeChild {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.r.bytes(c.addr, 256)?;
        c.skip(8);
        let pristine_mass = c.f32()?;
        let damaged_mass = c.f32()?;
        let group_index = c.u16()?;
        let bone_tag = c.u16()?;
        c.skip(4 + 8 * 17);
        let drawable1_pointer = c.u64()?;
        let drawable2_pointer = c.u64()?;
        let evt_set_pointer = c.u64()?;
        c.skip(8 * 9);
        let drawable1 =
            c.r.read_at::<FragDrawable>(drawable1_pointer)
                .context("reading child drawable 1")?;
        let drawable2 =
            c.r.read_at::<FragDrawable>(drawable2_pointer)
                .context("reading child drawable 2")?;
        let evt_set = c.r.read_at::<FragPhysEvtSet>(evt_set_pointer)?;
        Ok(Self {
            pristine_mass,
            damaged_mass,
            group_index,
            bone_tag,
            drawable1_pointer,
            drawable2_pointer,
            evt_set_pointer,
            drawable1,
            drawable2,
            unk_float_from_parent: 0.0,
            unk_vec_from_parent: Vec4::ZERO,
            inertia_tensor_from_parent: Vec4::ZERO,
            raw,
            evt_set,
        })
    }
}

/// `FragPhysArchetype` (224 bytes): physical properties and the collision bound of a LOD.
#[derive(Clone, Debug, Default)]
pub struct FragPhysArchetype {
    /// Pointer to the name.
    pub name_pointer: u64,
    /// Pointer to the bound.
    pub bound_pointer: u64,
    /// Mass.
    pub mass: f32,
    /// 1 / mass.
    pub mass_inv: f32,
    /// Unknown floats at 0x48..0x58.
    pub unknown_floats_48h: [f32; 4],
    /// Inertia tensor.
    pub inertia_tensor: Vec3,
    /// Inverse inertia tensor.
    pub inertia_tensor_inv: Vec3,
    /// Name.
    pub name: String,
    /// Collision bound.
    pub bound: Option<Bounds>,
    /// The 224 structure bytes (unknown fields), kept for lossless writing. Empty if created
    /// from XML.
    pub raw: Vec<u8>,
}

impl ResRead for FragPhysArchetype {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.r.bytes(c.addr, 224)?;
        c.skip(0x18);
        let name_pointer = c.u64()?;
        let bound_pointer = c.u64()?;
        c.skip(0x40 - 0x30 + 8);
        let mass = c.f32()?;
        let mass_inv = c.f32()?;
        let unknown_floats_48h = [c.f32()?, c.f32()?, c.f32()?, c.f32()?];
        c.skip(8);
        let inertia_tensor = c.vec3()?;
        c.skip(4);
        let inertia_tensor_inv = c.vec3()?;
        c.skip(4 + 6 * 16);
        let name = c.r.string_at(name_pointer)?;
        let bound =
            c.r.read_at::<Bounds>(bound_pointer)
                .context("reading archetype bound")?;
        Ok(Self {
            name_pointer,
            bound_pointer,
            mass,
            mass_inv,
            unknown_floats_48h,
            inertia_tensor,
            inertia_tensor_inv,
            name,
            bound,
            raw,
        })
    }
}

/// `FragPhysTransforms`: one matrix per child.
#[derive(Clone, Debug, Default)]
pub struct FragPhysTransforms {
    /// Matrices.
    pub matrices: Vec<Mat4>,
    /// The 32 header bytes (VFT and unknown fields), kept for lossless writing. Empty if
    /// created from XML.
    pub raw: Vec<u8>,
}

impl ResRead for FragPhysTransforms {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.r.bytes(c.addr, 32)?;
        c.skip(16);
        let count = c.u32()?;
        c.skip(4 + 8);
        let matrices = c.r.read_array::<Mat4>(c.addr, count as usize)?;
        Ok(Self { matrices, raw })
    }
}

/// `FragPhysicsLOD` (304 bytes): groups, children, archetypes and bound of one physics LOD.
#[derive(Clone, Debug, Default)]
pub struct FragPhysicsLOD {
    /// Position offset.
    pub position_offset: Vec3,
    /// Unknown float at 0x14.
    pub unknown_14h: f32,
    /// Unknown float at 0x18.
    pub unknown_18h: f32,
    /// Unknown float at 0x1C.
    pub unknown_1ch: f32,
    /// Unknown vector at 0x40.
    pub unknown_40h: Vec3,
    /// Unknown vector at 0x50.
    pub unknown_50h: Vec3,
    /// Pointer to the articulated body type.
    pub articulated_body_type_pointer: u64,
    /// Linear/angular damping vectors (`DampingLinearC/V/V2`, `DampingAngularC/V/V2`).
    pub damping: [Vec3; 6],
    /// Pointer to the group names.
    pub group_names_pointer: u64,
    /// Pointer to the groups.
    pub groups_pointer: u64,
    /// Pointer to the children.
    pub children_pointer: u64,
    /// Pointer to archetype 1.
    pub archetype1_pointer: u64,
    /// Pointer to archetype 2.
    pub archetype2_pointer: u64,
    /// Pointer to the bound.
    pub bound_pointer: u64,
    /// Pointer to the frag transforms.
    pub frag_transforms_pointer: u64,
    /// Group count.
    pub groups_count: u8,
    /// Root group count.
    pub root_groups_count: u8,
    /// Child count.
    pub children_count: u8,
    /// Per-child unknown floats.
    pub children_unk_floats: Vec<f32>,
    /// Groups.
    pub groups: Vec<FragPhysTypeGroup>,
    /// Children (with their drawables).
    pub children: Vec<FragPhysTypeChild>,
    /// Archetype 1.
    pub archetype1: Option<FragPhysArchetype>,
    /// Archetype 2.
    pub archetype2: Option<FragPhysArchetype>,
    /// Collision bound.
    pub bound: Option<Bounds>,
    /// Per-child inertia tensors.
    pub children_inertia_tensors: Vec<Vec4>,
    /// Per-child unknown vectors.
    pub children_unk_vecs: Vec<Vec4>,
    /// Per-child transforms.
    pub frag_transforms: Option<FragPhysTransforms>,
    /// The 304 structure bytes (unknown fields), kept for lossless writing. Empty if created
    /// from XML.
    pub raw: Vec<u8>,
    /// Articulated body (joints), if any.
    pub articulated_body: Option<FragPhysArticulatedBodyType>,
    /// Unknown byte data 1 (`UnknownData1`).
    pub unknown_data1: Vec<u8>,
    /// Unknown byte data 2 (`UnknownData2`).
    pub unknown_data2: Vec<u8>,
    /// The two words after the group name pointers in the group names block
    /// (`UnkVFT`, `UnkUint1`).
    pub group_names_tail: [u32; 2],
}

impl FragPhysicsLOD {
    /// All drawables of the children of this LOD.
    pub fn child_drawables(&self) -> impl Iterator<Item = &FragDrawable> {
        self.children.iter().flat_map(|c| c.drawables())
    }
}

impl ResRead for FragPhysicsLOD {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.r.bytes(c.addr, 304)?;
        c.skip(0x14);
        let unknown_14h = c.f32()?;
        let unknown_18h = c.f32()?;
        let unknown_1ch = c.f32()?;
        let articulated_body_type_pointer = c.u64()?;
        let children_unk_floats_pointer = c.u64()?;
        let position_offset = c.vec3()?;
        c.skip(4);
        let unknown_40h = c.vec3()?;
        c.skip(4);
        let unknown_50h = c.vec3()?;
        c.skip(4);
        let mut damping = [Vec3::ZERO; 6];
        for d in &mut damping {
            *d = c.vec3()?;
            c.skip(4);
        }
        let group_names_pointer = c.u64()?;
        let groups_pointer = c.u64()?;
        let children_pointer = c.u64()?;
        let archetype1_pointer = c.u64()?;
        let archetype2_pointer = c.u64()?;
        let bound_pointer = c.u64()?;
        let inertia_pointer = c.u64()?;
        let unk_vecs_pointer = c.u64()?;
        let frag_transforms_pointer = c.u64()?;
        let unknown_data1_pointer = c.u64()?;
        let unknown_data2_pointer = c.u64()?;
        let unknown_data1_count = c.u8()?;
        let unknown_data2_count = c.u8()?;
        let groups_count = c.u8()?;
        let root_groups_count = c.u8()?;
        c.skip(1);
        let children_count = c.u8()?;
        c.skip(2 + 16);

        let r = c.r;
        let n = children_count as usize;
        let children_unk_floats = r.f32s(children_unk_floats_pointer, n)?;
        let groups = r
            .read_pointer_array::<FragPhysTypeGroup>(groups_pointer, groups_count as usize)
            .context("reading physics groups")?;
        let mut children = r
            .read_pointer_array::<FragPhysTypeChild>(children_pointer, n)
            .context("reading physics children")?;
        let archetype1 = r
            .read_at::<FragPhysArchetype>(archetype1_pointer)
            .context("reading archetype 1")?;
        let archetype2 = r
            .read_at::<FragPhysArchetype>(archetype2_pointer)
            .context("reading archetype 2")?;
        let bound = r
            .read_at::<Bounds>(bound_pointer)
            .context("reading physics LOD bound")?;
        let children_inertia_tensors = r.read_array::<Vec4>(inertia_pointer, n)?;
        let children_unk_vecs = r.read_array::<Vec4>(unk_vecs_pointer, n)?;
        let frag_transforms = r.read_at::<FragPhysTransforms>(frag_transforms_pointer)?;
        let articulated_body = r
            .read_at::<FragPhysArticulatedBodyType>(articulated_body_type_pointer)
            .context("reading articulated body")?;
        let unknown_data1 = r.bytes(unknown_data1_pointer, unknown_data1_count as usize)?;
        let unknown_data2 = r.bytes(unknown_data2_pointer, unknown_data2_count as usize)?;
        let mut group_names_tail = [1095046985u32, 1];
        if group_names_pointer != 0 {
            let t = r.u32s(group_names_pointer + groups_count as u64 * 8, 2)?;
            if t.len() == 2 {
                group_names_tail = [t[0], t[1]];
            }
        }
        for (i, ch) in children.iter_mut().enumerate() {
            ch.unk_float_from_parent = children_unk_floats.get(i).copied().unwrap_or(0.0);
            ch.unk_vec_from_parent = children_unk_vecs.get(i).copied().unwrap_or(Vec4::ZERO);
            ch.inertia_tensor_from_parent = children_inertia_tensors
                .get(i)
                .copied()
                .unwrap_or(Vec4::ZERO);
        }
        Ok(Self {
            position_offset,
            unknown_14h,
            unknown_18h,
            unknown_1ch,
            unknown_40h,
            unknown_50h,
            articulated_body_type_pointer,
            damping,
            group_names_pointer,
            groups_pointer,
            children_pointer,
            archetype1_pointer,
            archetype2_pointer,
            bound_pointer,
            frag_transforms_pointer,
            groups_count,
            root_groups_count,
            children_count,
            children_unk_floats,
            groups,
            children,
            archetype1,
            archetype2,
            bound,
            children_inertia_tensors,
            children_unk_vecs,
            frag_transforms,
            raw,
            articulated_body,
            unknown_data1,
            unknown_data2,
            group_names_tail,
        })
    }
}

/// `FragPhysicsLODGroup` (48 bytes): up to three physics LODs.
#[derive(Clone, Debug, Default)]
pub struct FragPhysicsLODGroup {
    /// Physics LOD 1 (highest detail).
    pub physics_lod1: Option<FragPhysicsLOD>,
    /// Physics LOD 2.
    pub physics_lod2: Option<FragPhysicsLOD>,
    /// Physics LOD 3.
    pub physics_lod3: Option<FragPhysicsLOD>,
    /// The 48 structure bytes (VFT and unknown fields), kept for lossless writing. Empty if
    /// created from XML.
    pub raw: Vec<u8>,
}

impl FragPhysicsLODGroup {
    /// The present LODs in order.
    pub fn lods(&self) -> impl Iterator<Item = &FragPhysicsLOD> {
        [&self.physics_lod1, &self.physics_lod2, &self.physics_lod3]
            .into_iter()
            .filter_map(|l| l.as_ref())
    }
}

impl ResRead for FragPhysicsLODGroup {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.r.bytes(c.addr, 48)?;
        c.skip(16);
        let p1 = c.u64()?;
        let p2 = c.u64()?;
        let p3 = c.u64()?;
        c.skip(8);
        let r = c.r;
        Ok(Self {
            physics_lod1: r.read_at(p1).context("reading physics LOD 1")?,
            physics_lod2: r.read_at(p2).context("reading physics LOD 2")?,
            physics_lod3: r.read_at(p3).context("reading physics LOD 3")?,
            raw,
        })
    }
}

/// Where a drawable returned by [`FragType::all_drawables`] comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FragDrawableSource {
    /// The main drawable.
    Main,
    /// The cloth drawable.
    Cloth,
    /// Entry of the drawable array.
    Array(usize),
    /// Child drawable of a physics LOD: (lod 1..=3, child index, drawable 1 or 2).
    Child {
        /// Physics LOD number (1..=3).
        lod: u8,
        /// Child index.
        child: usize,
        /// Drawable slot (1 undamaged, 2 damaged).
        slot: u8,
    },
}

/// `FragType` (304 bytes): the root of a YFT.
#[derive(Clone, Debug, Default)]
pub struct FragType {
    /// `pgBase` header.
    pub file_base: ResourceFileBase,
    /// Bounding sphere centre.
    pub bounding_sphere_center: Vec3,
    /// Bounding sphere radius.
    pub bounding_sphere_radius: f32,
    /// Pointer to the main drawable.
    pub drawable_pointer: u64,
    /// Pointer to the drawable array.
    pub drawable_array_pointer: u64,
    /// Pointer to the drawable array names.
    pub drawable_array_names_pointer: u64,
    /// Drawable array count.
    pub drawable_array_count: u32,
    /// Drawable array flag (0 or -1).
    pub drawable_array_flag: i32,
    /// Pointer to the name.
    pub name_pointer: u64,
    /// Header of the environment cloth pointer list (cloth not parsed, `TODO`).
    pub cloths: ListHeader,
    /// Pointer to the bone transforms.
    pub bone_transforms_pointer: u64,
    /// Unknown ints at 0xB0..0xCC.
    pub unknown_b0h: [i32; 7],
    /// Unknown float at 0xCC.
    pub unknown_cch: f32,
    /// Gravity factor.
    pub gravity_factor: f32,
    /// Buoyancy factor.
    pub buoyancy_factor: f32,
    /// Glass window count.
    pub glass_windows_count: u8,
    /// Pointer to the glass windows.
    pub glass_windows_pointer: u64,
    /// Pointer to the physics LOD group.
    pub physics_lod_group_pointer: u64,
    /// Pointer to the cloth drawable.
    pub drawable_cloth_pointer: u64,
    /// Pointer to the vehicle glass windows (not parsed, `TODO`).
    pub vehicle_glass_windows_pointer: u64,
    /// Fragment name.
    pub name: String,
    /// Main drawable.
    pub drawable: Option<FragDrawable>,
    /// Additional drawables.
    pub drawable_array: Vec<FragDrawable>,
    /// Names of the additional drawables.
    pub drawable_array_names: Vec<String>,
    /// Bone transforms.
    pub bone_transforms: Option<FragBoneTransforms>,
    /// Glass windows.
    pub glass_windows: Vec<FragGlassWindow>,
    /// Physics LODs.
    pub physics_lod_group: Option<FragPhysicsLODGroup>,
    /// Cloth drawable.
    pub drawable_cloth: Option<FragDrawable>,
    /// Lights.
    pub light_attributes: Vec<LightAttributes>,
    /// The 304 structure bytes (unknown fields), kept for lossless writing. Empty if created
    /// from XML.
    pub raw: Vec<u8>,
    /// Vehicle glass windows (shatter maps).
    pub vehicle_glass_windows: Option<FragVehicleGlassWindows>,
    /// Environment cloths (`None` for null pointers).
    pub env_cloths: Vec<Option<EnvironmentCloth>>,
    /// The fragment was read from a gen9 (Enhanced) resource.
    pub gen9: bool,
}

impl FragType {
    /// Parse a YFT resource (legacy version 162, or gen9 version 171).
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let gen9 = is_gen9_version(res.version, &GEN9_YFT_VERSIONS);
        ResourceReader::new(res)
            .with_gen9(gen9)
            .root()
            .read::<FragType>()
            .context("reading fragment")
    }

    /// The drawable that owns the shared shader group and skeleton (`Drawable ?? DrawableCloth`).
    pub fn parent_drawable(&self) -> Option<&FragDrawable> {
        self.drawable.as_ref().or(self.drawable_cloth.as_ref())
    }

    /// The shader group used by child drawables: the parent drawable's own group.
    pub fn shader_group(&self) -> Option<&ShaderGroup> {
        self.parent_drawable()?.shader_group.as_ref()
    }

    /// Shader for a geometry of any drawable of this fragment. Child and array drawables
    /// index the parent drawable's shader group (like `AssignChildrenShaders` in C#); falls
    /// back to the drawable's own group if there is no parent group.
    pub fn shader_for<'a>(
        &'a self,
        drawable: &'a FragDrawable,
        geometry: &DrawableGeometry,
    ) -> Option<&'a ShaderFx> {
        let group = self.shader_group().or(drawable.shader_group.as_ref())?;
        group.shaders.get(geometry.shader_id as usize)
    }

    /// Every drawable of the fragment (main, cloth, array, and physics children of all LODs)
    /// tagged with its origin.
    pub fn all_drawables(&self) -> Vec<(FragDrawableSource, &FragDrawable)> {
        let mut out = Vec::new();
        if let Some(d) = &self.drawable {
            out.push((FragDrawableSource::Main, d));
        }
        if let Some(d) = &self.drawable_cloth {
            out.push((FragDrawableSource::Cloth, d));
        }
        for (i, d) in self.drawable_array.iter().enumerate() {
            out.push((FragDrawableSource::Array(i), d));
        }
        if let Some(g) = &self.physics_lod_group {
            for (li, lod) in [&g.physics_lod1, &g.physics_lod2, &g.physics_lod3]
                .into_iter()
                .enumerate()
            {
                let Some(lod) = lod else { continue };
                for (ci, child) in lod.children.iter().enumerate() {
                    if let Some(d) = &child.drawable1 {
                        out.push((
                            FragDrawableSource::Child {
                                lod: li as u8 + 1,
                                child: ci,
                                slot: 1,
                            },
                            d,
                        ));
                    }
                    if let Some(d) = &child.drawable2 {
                        out.push((
                            FragDrawableSource::Child {
                                lod: li as u8 + 1,
                                child: ci,
                                slot: 2,
                            },
                            d,
                        ));
                    }
                }
            }
        }
        out
    }

    /// Bone tag -> world/bind matrix helper: the fragment's skeleton is the parent drawable's.
    pub fn skeleton(&self) -> Option<&crate::drawable::Skeleton> {
        self.parent_drawable()?.skeleton.as_ref()
    }
}

impl ResRead for FragType {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.r.bytes(c.addr, 304)?;
        let file_base = c.read::<ResourceFileBase>()?;
        c.skip(16);
        let bounding_sphere_center = c.vec3()?;
        let bounding_sphere_radius = c.f32()?;
        let drawable_pointer = c.u64()?;
        let drawable_array_pointer = c.u64()?;
        let drawable_array_names_pointer = c.u64()?;
        let drawable_array_count = c.u32()?;
        let drawable_array_flag = c.i32()?;
        c.skip(8);
        let name_pointer = c.u64()?;
        let cloths = c.read::<ListHeader>()?;
        c.skip(7 * 8);
        let bone_transforms_pointer = c.u64()?;
        let mut unknown_b0h = [0i32; 7];
        for v in &mut unknown_b0h {
            *v = c.i32()?;
        }
        let unknown_cch = c.f32()?;
        let gravity_factor = c.f32()?;
        let buoyancy_factor = c.f32()?;
        c.skip(1);
        let glass_windows_count = c.u8()?;
        c.skip(2 + 4);
        let glass_windows_pointer = c.u64()?;
        c.skip(8);
        let physics_lod_group_pointer = c.u64()?;
        let drawable_cloth_pointer = c.u64()?;
        c.skip(16);
        let lights_header = c.read::<ListHeader>()?;
        let vehicle_glass_windows_pointer = c.u64()?;
        c.skip(8);

        let r = c.r;
        let drawable = r
            .read_at::<FragDrawable>(drawable_pointer)
            .context("reading main drawable")?;
        let drawable_array = r
            .read_pointer_array::<FragDrawable>(
                drawable_array_pointer,
                drawable_array_count as usize,
            )
            .context("reading drawable array")?;
        let mut drawable_array_names = Vec::new();
        for p in r.u64s(drawable_array_names_pointer, drawable_array_count as usize)? {
            drawable_array_names.push(r.string_at(p)?);
        }
        let name = r.string_at(name_pointer)?;
        if !name.is_empty() {
            JenkIndex::global().ensure(&name);
        }
        let bone_transforms = r.read_at::<FragBoneTransforms>(bone_transforms_pointer)?;
        let glass_windows = r
            .read_pointer_array::<FragGlassWindow>(
                glass_windows_pointer,
                glass_windows_count as usize,
            )
            .context("reading glass windows")?;
        let physics_lod_group = r.read_at::<FragPhysicsLODGroup>(physics_lod_group_pointer)?;
        let drawable_cloth = r
            .read_at::<FragDrawable>(drawable_cloth_pointer)
            .context("reading cloth drawable")?;
        let light_attributes = lights_header.items::<LightAttributes>(&r)?;
        let vehicle_glass_windows = r
            .read_at::<FragVehicleGlassWindows>(vehicle_glass_windows_pointer)
            .context("reading vehicle glass windows")?;
        let mut env_cloths = cloths
            .pointers_opt::<EnvironmentCloth>(&r)
            .context("reading environment cloths")?;
        // CodeWalker shares the drawable object between the fragment and its cloth.
        let cloth_ptrs = r.u64s(cloths.ptr, cloths.len())?;
        for (cl, p) in env_cloths.iter_mut().zip(&cloth_ptrs) {
            if let Some(cl) = cl {
                let _ = p;
                cl.drawable = if cl.drawable_pointer == 0 {
                    ClothDrawable::None
                } else if cl.drawable_pointer == drawable_pointer {
                    ClothDrawable::Main
                } else if cl.drawable_pointer == drawable_cloth_pointer {
                    ClothDrawable::Cloth
                } else {
                    ClothDrawable::None
                };
            }
        }
        let mut physics_lod_group = physics_lod_group;
        if let Some(g) = &mut physics_lod_group {
            resolve_bound_aliases(&r, g, drawable.as_ref().or(drawable_cloth.as_ref()));
        }
        Ok(Self {
            file_base,
            bounding_sphere_center,
            bounding_sphere_radius,
            drawable_pointer,
            drawable_array_pointer,
            drawable_array_names_pointer,
            drawable_array_count,
            drawable_array_flag,
            name_pointer,
            cloths,
            bone_transforms_pointer,
            unknown_b0h,
            unknown_cch,
            gravity_factor,
            buoyancy_factor,
            glass_windows_count,
            glass_windows_pointer,
            physics_lod_group_pointer,
            drawable_cloth_pointer,
            vehicle_glass_windows_pointer,
            name,
            drawable,
            drawable_array,
            drawable_array_names,
            bone_transforms,
            glass_windows,
            physics_lod_group,
            drawable_cloth,
            light_attributes,
            raw,
            vehicle_glass_windows,
            env_cloths,
            gen9: c.r.gen9,
        })
    }
}

/// Find, for every child drawable with a bound, the composite child bound it aliases (the
/// archetype's bound children are shared with the child drawables in the file).
fn resolve_bound_aliases(
    r: &ResourceReader<'_>,
    g: &mut FragPhysicsLODGroup,
    _parent: Option<&FragDrawable>,
) {
    use crate::bounds::BoundsData;
    for lod in [
        &mut g.physics_lod1,
        &mut g.physics_lod2,
        &mut g.physics_lod3,
    ]
    .into_iter()
    .flatten()
    {
        let host_ptrs = |a: Option<&FragPhysArchetype>| -> Vec<u64> {
            let Some(b) = a.and_then(|a| a.bound.as_ref()) else {
                return Vec::new();
            };
            match &b.data {
                BoundsData::Composite(c) => r
                    .u64s(c.children_pointer, c.children_count1 as usize)
                    .unwrap_or_default(),
                _ => Vec::new(),
            }
        };
        let p1 = host_ptrs(lod.archetype1.as_ref());
        let p2 = if lod.archetype2.is_some() {
            host_ptrs(lod.archetype2.as_ref())
        } else {
            p1.clone()
        };
        for (ci, ch) in lod.children.iter_mut().enumerate() {
            if let Some(d) = &mut ch.drawable1
                && d.bound_pointer != 0
                && p1.get(ci) == Some(&d.bound_pointer)
            {
                d.bound_alias = Some(ci);
            }
            if let Some(d) = &mut ch.drawable2
                && d.bound_pointer != 0
                && p2.get(ci) == Some(&d.bound_pointer)
            {
                d.bound_alias = Some(ci);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Event set, articulated bodies and joints
// ---------------------------------------------------------------------------------------------

/// `FragPhysEvtSet` (48 bytes): nothing but a VFT and unknown (zero) fields.
#[derive(Clone, Debug, Default)]
pub struct FragPhysEvtSet {
    /// The 48 structure bytes. Empty if created from XML (CodeWalker's defaults are used).
    pub raw: Vec<u8>,
}

impl ResRead for FragPhysEvtSet {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let raw = c.bytes(48)?.to_vec();
        Ok(Self { raw })
    }
}

/// `FragJointType`: `DOF1`.
pub const FRAG_JOINT_DOF1: u8 = 0;
/// `FragJointType`: `DOF3`.
pub const FRAG_JOINT_DOF3: u8 = 1;

/// `FragPhysJointType` and its subclasses `FragPhysJoint1DofType` (176 bytes, 9 vectors) and
/// `FragPhysJoint3DofType` (240 bytes, 13 vectors).
#[derive(Clone, Debug, Default)]
pub struct FragPhysJointType {
    /// VFT (depends on the type for joints created from XML).
    pub vft: u32,
    /// Unknown at 0x04 (1).
    pub unknown_04h: u32,
    /// Unknown at 0x08.
    pub unknown_08h: u64,
    /// Unknown float at 0x10 (0.825).
    pub unknown_10h: f32,
    /// Unknown byte at 0x14.
    pub unknown_14h: u8,
    /// [`FRAG_JOINT_DOF1`] or [`FRAG_JOINT_DOF3`].
    pub joint_type: u8,
    /// Fragment index 1.
    pub frag_index1: u8,
    /// Fragment index 2.
    pub frag_index2: u8,
    /// Unknown at 0x18.
    pub unknown_18h: u64,
    /// The vectors from 0x20: 9 for DOF1, 13 for DOF3 (the last four are constants in
    /// CodeWalker's XML import).
    pub vectors: Vec<Vec4>,
}

impl FragPhysJointType {
    /// Number of vectors of a joint type.
    pub fn vector_count(joint_type: u8) -> usize {
        if joint_type == FRAG_JOINT_DOF3 { 13 } else { 9 }
    }

    /// The type name used in XML (`FragJointType.ToString()`).
    pub fn type_name(&self) -> &'static str {
        if self.joint_type == FRAG_JOINT_DOF3 {
            "DOF3"
        } else {
            "DOF1"
        }
    }

    /// A joint with CodeWalker's constructor defaults for XML import.
    pub fn new_default(joint_type: u8) -> Self {
        let mut vectors = vec![Vec4::ZERO; Self::vector_count(joint_type)];
        if joint_type == FRAG_JOINT_DOF3 {
            vectors[10] = Vec4::splat(1e8);
            vectors[11] = Vec4::splat(-1e8);
        }
        Self {
            vft: if joint_type == FRAG_JOINT_DOF3 {
                1080212544
            } else {
                1080212656
            },
            unknown_04h: 1,
            unknown_10h: 0.825,
            joint_type,
            vectors,
            ..Default::default()
        }
    }
}

impl ResRead for FragPhysJointType {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let ty = c.r.bytes(c.addr + 21, 1)?.first().copied().unwrap_or(0);
        if ty > FRAG_JOINT_DOF3 {
            return Err(cw_core::Error::invalid(format!(
                "unknown fragment joint type {ty}"
            )));
        }
        let mut j = Self {
            vft: c.u32()?,
            unknown_04h: c.u32()?,
            unknown_08h: c.u64()?,
            unknown_10h: c.f32()?,
            unknown_14h: c.u8()?,
            joint_type: c.u8()?,
            frag_index1: c.u8()?,
            frag_index2: c.u8()?,
            unknown_18h: c.u64()?,
            vectors: Vec::new(),
        };
        for _ in 0..Self::vector_count(j.joint_type) {
            j.vectors.push(c.vec4()?);
        }
        Ok(j)
    }
}

/// `FragPhysArticulatedBodyType` (176 bytes).
#[derive(Clone, Debug, Default)]
pub struct FragPhysArticulatedBodyType {
    /// VFT.
    pub vft: u32,
    /// Unknown at 0x04 (1).
    pub unknown_04h: u32,
    /// Unknown at 0x08.
    pub unknown_08h: u64,
    /// 22 item indices at 0x10.
    pub item_indices: [u32; 22],
    /// Unknown at 0x68.
    pub unknown_68h: u32,
    /// Unknown float at 0x6C (1.0).
    pub unknown_6ch: f32,
    /// Unknown at 0x70.
    pub unknown_70h: u64,
    /// 22 item flags at 0x8A.
    pub item_flags: [u8; 22],
    /// Unknown at 0xA0.
    pub unknown_a0h: u64,
    /// Unknown at 0xA8.
    pub unknown_a8h: u64,
    /// Joints (`None` for null pointers).
    pub joints: Vec<Option<FragPhysJointType>>,
    /// Unknown vectors.
    pub unknown_vectors: Vec<Vec4>,
}

impl ResRead for FragPhysArticulatedBodyType {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let mut a = Self {
            vft: c.u32()?,
            unknown_04h: c.u32()?,
            unknown_08h: c.u64()?,
            ..Default::default()
        };
        for v in &mut a.item_indices {
            *v = c.u32()?;
        }
        a.unknown_68h = c.u32()?;
        a.unknown_6ch = c.f32()?;
        a.unknown_70h = c.u64()?;
        let joints_pointer = c.u64()?;
        let unknown_vectors_pointer = c.u64()?;
        let unknown_vectors_count = c.u8()?;
        let joints_count = c.u8()?;
        a.item_flags.copy_from_slice(c.bytes(22)?);
        a.unknown_a0h = c.u64()?;
        a.unknown_a8h = c.u64()?;
        a.joints =
            c.r.read_pointer_array_opt::<FragPhysJointType>(joints_pointer, joints_count as usize)
                .context("reading joints")?;
        a.unknown_vectors =
            c.r.read_array::<Vec4>(unknown_vectors_pointer, unknown_vectors_count as usize)?;
        Ok(a)
    }
}

// ---------------------------------------------------------------------------------------------
// Vehicle glass windows
// ---------------------------------------------------------------------------------------------

/// `FragVehicleGlassWindows.WindowShatterMapRow`: one row of a window's shatter map.
#[derive(Clone, Debug, Default)]
pub struct WindowShatterMapRow {
    /// First column of the first data run.
    pub start1: u8,
    /// Last column of the first data run.
    pub end1: u8,
    /// First data run.
    pub data1: Option<Vec<u8>>,
    /// First column of the second data run (255 if none).
    pub start2: u8,
    /// Last column of the second data run.
    pub end2: u8,
    /// Second data run.
    pub data2: Option<Vec<u8>>,
}

impl WindowShatterMapRow {
    /// `DataLength`.
    pub fn data_length(&self) -> u32 {
        self.data1.as_ref().map_or(0, |d| d.len() as u32)
            + self.data2.as_ref().map_or(0, |d| d.len() as u32)
    }

    /// `TotalLength`.
    pub fn total_length(&self) -> u32 {
        let mut n = 2 + self.data_length();
        if self.data1.is_some() {
            n += 1;
        }
        if self.start2 != 255 {
            n += 1;
        }
        n
    }

    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let mut r = Self {
            start1: c.u8()?,
            end1: c.u8()?,
            ..Default::default()
        };
        let n = r.end1 as i32 - r.start1 as i32 + 1;
        if n > 0 {
            r.data1 = Some(c.bytes(n as usize)?.to_vec());
            r.start2 = c.u8()?;
            if r.start2 != 255 {
                r.end2 = c.u8()?;
                let n2 = r.end2 as i32 - r.start2 as i32 + 1;
                if n2 > 0 {
                    r.data2 = Some(c.bytes(n2 as usize)?.to_vec());
                }
            }
        }
        Ok(r)
    }

    /// `Write`.
    pub fn write_to(&self, out: &mut Vec<u8>) {
        out.push(self.start1);
        out.push(self.end1);
        if let Some(d1) = &self.data1 {
            out.extend_from_slice(d1);
            out.push(self.start2);
            if self.start2 != 255 {
                out.push(self.end2);
                if let Some(d2) = &self.data2 {
                    out.extend_from_slice(d2);
                }
            }
        }
    }
}

/// `FragVehicleGlassWindows.Window`: one vehicle window (112 bytes plus its shatter map).
#[derive(Clone, Debug, Default)]
pub struct FragVehicleGlassWindow {
    /// Projection matrix.
    pub projection: Mat4,
    /// `"VGWC"`.
    pub unk_uint1: u32,
    /// Item id (the group index).
    pub item_id: u16,
    /// Unknown ushort 1.
    pub unk_ushort1: u16,
    /// Shatter map width (max of all `end1`/`end2` plus one).
    pub shatter_map_width: u16,
    /// Number of shatter map rows.
    pub item_data_count: u16,
    /// Total byte length of the shatter map rows plus their offsets.
    pub item_data_byte_length: u16,
    /// Unknown ushort 3.
    pub unk_ushort3: u16,
    /// Unknown uint 2.
    pub unk_uint2: u32,
    /// Unknown uint 3.
    pub unk_uint3: u32,
    /// Unknown float 17.
    pub unk_float17: f32,
    /// Unknown float 18.
    pub unk_float18: f32,
    /// Unknown ushort 4.
    pub unk_ushort4: u16,
    /// Unknown ushort 5.
    pub unk_ushort5: u16,
    /// UV multiplier of the cracks texture.
    pub cracks_texture_tiling: f32,
    /// Unknown uint 4.
    pub unk_uint4: u32,
    /// Unknown uint 5.
    pub unk_uint5: u32,
    /// Byte offsets of the shatter map rows.
    pub shatter_map_row_offsets: Option<Vec<u16>>,
    /// The shatter map rows.
    pub shatter_map: Option<Vec<WindowShatterMapRow>>,
    /// Padding that follows the window in the block.
    pub padding: Vec<u8>,
}

impl FragVehicleGlassWindow {
    /// `ItemDataLength`.
    pub fn item_data_length(&self) -> u32 {
        let mut bc = if self.shatter_map_row_offsets.is_some() {
            self.item_data_count as u32 * 2
        } else {
            0
        };
        if let Some(m) = &self.shatter_map {
            bc += m.iter().map(|r| r.total_length()).sum::<u32>();
        }
        bc
    }

    /// `TotalLength`.
    pub fn total_length(&self) -> u32 {
        112 + self.item_data_length()
    }

    /// `BuildOffsets`: recompute the row offsets, byte length, row count and map width.
    pub fn build_offsets(&mut self) {
        let mut o = 0u32;
        let mut offs = Vec::new();
        let mut maxend = 0i32;
        if let Some(m) = &self.shatter_map {
            for item in m {
                offs.push(o as u16);
                o += item.total_length();
                maxend = maxend.max(item.end1 as i32).max(item.end2 as i32);
            }
            o += m.len() as u32 * 2;
        }
        self.shatter_map_row_offsets = Some(offs);
        self.item_data_byte_length = o as u16;
        self.item_data_count = self.shatter_map.as_ref().map_or(0, |m| m.len()) as u16;
        self.shatter_map_width = (maxend + 1) as u16;
    }

    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let mut w = Self {
            projection: c.mat4()?,
            unk_uint1: c.u32()?,
            item_id: c.u16()?,
            unk_ushort1: c.u16()?,
            shatter_map_width: c.u16()?,
            item_data_count: c.u16()?,
            item_data_byte_length: c.u16()?,
            unk_ushort3: c.u16()?,
            unk_uint2: c.u32()?,
            unk_uint3: c.u32()?,
            unk_float17: c.f32()?,
            unk_float18: c.f32()?,
            unk_ushort4: c.u16()?,
            unk_ushort5: c.u16()?,
            cracks_texture_tiling: c.f32()?,
            unk_uint4: c.u32()?,
            unk_uint5: c.u32()?,
            ..Default::default()
        };
        if w.item_data_byte_length != 0 {
            let mut offs = Vec::with_capacity(w.item_data_count as usize);
            for _ in 0..w.item_data_count {
                offs.push(c.u16()?);
            }
            w.shatter_map_row_offsets = Some(offs);
            let mut rows = Vec::with_capacity(w.item_data_count as usize);
            for _ in 0..w.item_data_count {
                rows.push(WindowShatterMapRow::read(c)?);
            }
            w.shatter_map = Some(rows);
        }
        Ok(w)
    }

    /// `Write`.
    pub fn write_to(&self, out: &mut Vec<u8>) {
        for f in self.projection.to_cols_array() {
            out.extend_from_slice(&f.to_le_bytes());
        }
        out.extend_from_slice(&self.unk_uint1.to_le_bytes());
        out.extend_from_slice(&self.item_id.to_le_bytes());
        out.extend_from_slice(&self.unk_ushort1.to_le_bytes());
        out.extend_from_slice(&self.shatter_map_width.to_le_bytes());
        out.extend_from_slice(&self.item_data_count.to_le_bytes());
        out.extend_from_slice(&self.item_data_byte_length.to_le_bytes());
        out.extend_from_slice(&self.unk_ushort3.to_le_bytes());
        out.extend_from_slice(&self.unk_uint2.to_le_bytes());
        out.extend_from_slice(&self.unk_uint3.to_le_bytes());
        out.extend_from_slice(&self.unk_float17.to_le_bytes());
        out.extend_from_slice(&self.unk_float18.to_le_bytes());
        out.extend_from_slice(&self.unk_ushort4.to_le_bytes());
        out.extend_from_slice(&self.unk_ushort5.to_le_bytes());
        out.extend_from_slice(&self.cracks_texture_tiling.to_le_bytes());
        out.extend_from_slice(&self.unk_uint4.to_le_bytes());
        out.extend_from_slice(&self.unk_uint5.to_le_bytes());
        if let Some(offs) = &self.shatter_map_row_offsets {
            for o in offs {
                out.extend_from_slice(&o.to_le_bytes());
            }
        }
        if let Some(m) = &self.shatter_map {
            for r in m {
                r.write_to(out);
            }
        }
    }
}

/// `FragVehicleGlassWindows`: the shatter maps of the windows of a vehicle (a variable length
/// block, `VGWH`).
#[derive(Clone, Debug)]
pub struct FragVehicleGlassWindows {
    /// `"VGWH"`.
    pub unknown_0h: u32,
    /// Length of the item headers (112).
    pub unknown_4h: u16,
    /// Number of windows.
    pub item_count: u16,
    /// Total block length.
    pub total_length: u32,
    /// `(item id, offset)` of each window (padded to an even count).
    pub window_offsets: Vec<(u32, u32)>,
    /// Unknown uint after the offsets.
    pub unk_uint0: u32,
    /// The windows.
    pub windows: Vec<FragVehicleGlassWindow>,
}

impl Default for FragVehicleGlassWindows {
    fn default() -> Self {
        Self {
            unknown_0h: 0x5647_5748,
            unknown_4h: 112,
            item_count: 0,
            total_length: 0,
            window_offsets: Vec::new(),
            unk_uint0: 0,
            windows: Vec::new(),
        }
    }
}

impl FragVehicleGlassWindows {
    /// `BuildOffsets`: recompute the window offsets and the total length.
    pub fn build_offsets(&mut self) {
        let mut offs = Vec::new();
        let mut bc = 16u32;
        bc += ((self.windows.len() + (self.windows.len() & 1)) * 8) as u32;
        for w in &self.windows {
            offs.push((w.item_id as u32, bc));
            bc += w.total_length();
            bc += (16 - (bc % 16)) % 16;
        }
        if offs.len() & 1 != 0 {
            offs.push((0, 0));
        }
        self.total_length = bc;
        self.window_offsets = offs;
    }

    /// `Write` (after [`Self::build_offsets`]): the complete block.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.total_length as usize);
        out.extend_from_slice(&self.unknown_0h.to_le_bytes());
        out.extend_from_slice(&self.unknown_4h.to_le_bytes());
        out.extend_from_slice(&self.item_count.to_le_bytes());
        out.extend_from_slice(&self.total_length.to_le_bytes());
        for (id, off) in &self.window_offsets {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&off.to_le_bytes());
        }
        out.extend_from_slice(&self.unk_uint0.to_le_bytes());
        let mut coffset = 16 + self.window_offsets.len() * 8;
        for w in &self.windows {
            let start = out.len();
            w.write_to(&mut out);
            coffset += out.len() - start;
            let padd = (16 - (coffset % 16)) % 16;
            if padd > 0 {
                out.extend(std::iter::repeat_n(0u8, padd));
                coffset += padd;
            }
        }
        out
    }
}

impl ResRead for FragVehicleGlassWindows {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let unknown_0h = c.u32()?;
        let unknown_4h = c.u16()?;
        let item_count = c.u16()?;
        let total_length = c.u32()?;
        let n = item_count as usize + (item_count as usize & 1);
        let mut window_offsets = Vec::with_capacity(n);
        for _ in 0..n {
            window_offsets.push((c.u32()?, c.u32()?));
        }
        let unk_uint0 = c.u32()?;
        let mut coffset = 16 + window_offsets.len() * 8;
        let mut windows = Vec::with_capacity(item_count as usize);
        for _ in 0..item_count {
            let rpos = c.addr;
            let mut w = FragVehicleGlassWindow::read(c)?;
            coffset += (c.addr - rpos) as usize;
            let padd = (16 - (coffset % 16)) % 16;
            if padd > 0 {
                w.padding = c.bytes(padd)?.to_vec();
                coffset += padd;
            }
            windows.push(w);
        }
        Ok(Self {
            unknown_0h,
            unknown_4h,
            item_count,
            total_length,
            window_offsets,
            unk_uint0,
            windows,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Environment cloth (`Clothes.cs`)
// ---------------------------------------------------------------------------------------------

/// `ClothInstanceTuning` (64 bytes).
#[derive(Clone, Debug, Default)]
pub struct ClothInstanceTuning {
    /// VFT.
    pub vft: u32,
    /// Unknown at 0x04 (1).
    pub unknown_04h: u32,
    /// Unknown at 0x08.
    pub unknown_08h: u64,
    /// Unknown float at 0x10.
    pub unknown_10h: f32,
    /// Unknown float at 0x14.
    pub unknown_14h: f32,
    /// Unknown at 0x18.
    pub unknown_18h: u64,
    /// Unknown float at 0x20.
    pub unknown_20h: f32,
    /// Unknown float at 0x24.
    pub unknown_24h: f32,
    /// Unknown float at 0x28.
    pub unknown_28h: f32,
    /// Unknown float at 0x2C.
    pub unknown_2ch: f32,
    /// Flags.
    pub flags: u32,
    /// Unknown float at 0x34.
    pub unknown_34h: f32,
    /// Unknown float at 0x38.
    pub unknown_38h: f32,
    /// Unknown at 0x3C.
    pub unknown_3ch: u32,
}

impl ResRead for ClothInstanceTuning {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            vft: c.u32()?,
            unknown_04h: c.u32()?,
            unknown_08h: c.u64()?,
            unknown_10h: c.f32()?,
            unknown_14h: c.f32()?,
            unknown_18h: c.u64()?,
            unknown_20h: c.f32()?,
            unknown_24h: c.f32()?,
            unknown_28h: c.f32()?,
            unknown_2ch: c.f32()?,
            flags: c.u32()?,
            unknown_34h: c.f32()?,
            unknown_38h: c.f32()?,
            unknown_3ch: c.u32()?,
        })
    }
}

/// `ClothBridgeSimGfx` (320 bytes): thirteen typed arrays.
#[derive(Clone, Debug, Default)]
pub struct ClothBridgeSimGfx {
    /// The 320 structure bytes (VFT, unknown fields, list headers). Empty if created from XML.
    pub raw: Vec<u8>,
    /// Vertex count.
    pub vertex_count: u32,
    /// Unknown at 0x14.
    pub unknown_14h: u32,
    /// Unknown at 0x18.
    pub unknown_18h: u32,
    /// List at 0x20.
    pub unknown_20h: Vec<f32>,
    /// List at 0x30.
    pub unknown_30h: Vec<f32>,
    /// List at 0x40.
    pub unknown_40h: Vec<f32>,
    /// List at 0x60.
    pub unknown_60h: Vec<f32>,
    /// List at 0x70.
    pub unknown_70h: Vec<u32>,
    /// List at 0x80.
    pub unknown_80h: Vec<u32>,
    /// List at 0xA0.
    pub unknown_a0h: Vec<f32>,
    /// List at 0xB0.
    pub unknown_b0h: Vec<u32>,
    /// List at 0xC0.
    pub unknown_c0h: Vec<u32>,
    /// List at 0xE0.
    pub unknown_e0h: Vec<u16>,
    /// List at 0xF0.
    pub unknown_f0h: Vec<u16>,
    /// List at 0x100.
    pub unknown_100h: Vec<u16>,
    /// List at 0x128.
    pub unknown_128h: Vec<u32>,
}

impl ResRead for ClothBridgeSimGfx {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        let base = c.addr;
        let raw = r.bytes(base, 0x140)?;
        let list = |off: u64| -> Result<ListHeader> { r.at(base + off).read::<ListHeader>() };
        let mut hc = r.at(base + 0x10);
        let vertex_count = hc.u32()?;
        let unknown_14h = hc.u32()?;
        let unknown_18h = hc.u32()?;
        c.skip(0x140);
        Ok(Self {
            vertex_count,
            unknown_14h,
            unknown_18h,
            unknown_20h: list(0x20)?.f32s(&r)?,
            unknown_30h: list(0x30)?.f32s(&r)?,
            unknown_40h: list(0x40)?.f32s(&r)?,
            unknown_60h: list(0x60)?.f32s(&r)?,
            unknown_70h: list(0x70)?.u32s(&r)?,
            unknown_80h: list(0x80)?.u32s(&r)?,
            unknown_a0h: list(0xA0)?.f32s(&r)?,
            unknown_b0h: list(0xB0)?.u32s(&r)?,
            unknown_c0h: list(0xC0)?.u32s(&r)?,
            unknown_e0h: list(0xE0)?.u16s(&r)?,
            unknown_f0h: list(0xF0)?.u16s(&r)?,
            unknown_100h: list(0x100)?.u16s(&r)?,
            unknown_128h: list(0x128)?.u32s(&r)?,
            raw,
        })
    }
}

/// `Unknown_C_004` (16 bytes): a cloth constraint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClothConstraint {
    /// Unknown ushort at 0x0.
    pub unknown_0h: u16,
    /// Unknown ushort at 0x2.
    pub unknown_2h: u16,
    /// Unknown float at 0x4.
    pub unknown_4h: f32,
    /// Unknown float at 0x8.
    pub unknown_8h: f32,
    /// Unknown float at 0xC.
    pub unknown_ch: f32,
}

impl ResRead for ClothConstraint {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            unknown_0h: c.u16()?,
            unknown_2h: c.u16()?,
            unknown_4h: c.f32()?,
            unknown_8h: c.f32()?,
            unknown_ch: c.f32()?,
        })
    }
}

/// `VerletCloth` (384 bytes).
#[derive(Clone, Debug, Default)]
pub struct VerletCloth {
    /// The 384 structure bytes (VFT, unknown fields). Empty if created from XML.
    pub raw: Vec<u8>,
    /// Bounding box minimum.
    pub bb_min: Vec3,
    /// Unknown at 0x3C.
    pub unknown_3ch: u32,
    /// Bounding box maximum.
    pub bb_max: Vec3,
    /// Unknown at 0x4C.
    pub unknown_4ch: u32,
    /// Unknown float at 0x50.
    pub unknown_50h: f32,
    /// Unknown float at 0xA8.
    pub unknown_a8h: f32,
    /// Unknown float at 0xAC.
    pub unknown_ach: f32,
    /// Unknown at 0xE8.
    pub unknown_e8h: u32,
    /// Constraint count (as stored).
    pub constraint_count: u32,
    /// Vertex count (as stored).
    pub vertex_count: u32,
    /// Unknown ushort at 0xFA.
    pub unknown_fah: u16,
    /// Unknown ushort at 0x148.
    pub unknown_148h: u16,
    /// Vertex count (second copy, 0x14A).
    pub vertex_count2: u16,
    /// Unknown float at 0x158.
    pub unknown_158h: f32,
    /// `Vertices2` list.
    pub vertices2: Vec<Vec4>,
    /// `Vertices` list.
    pub vertices: Vec<Vec4>,
    /// `Constraints2` list.
    pub constraints2: Vec<ClothConstraint>,
    /// `Constraints` list.
    pub constraints: Vec<ClothConstraint>,
    /// Collision bound.
    pub bound: Option<Bounds>,
    /// The behaviour block (64 bytes of unknown data), if any.
    pub behavior: Option<Vec<u8>>,
    /// The block at 0x140 (16 bytes of unknown data), if any.
    pub unknown_140h_data: Option<Vec<u8>>,
}

impl ResRead for VerletCloth {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        let base = c.addr;
        let raw = r.bytes(base, 0x180)?;
        let mut p = r.at(base + 0x18);
        let bound_pointer = p.u64()?;
        p.skip(16);
        let bb_min = p.vec3()?;
        let unknown_3ch = p.u32()?;
        let bb_max = p.vec3()?;
        let unknown_4ch = p.u32()?;
        let unknown_50h = p.f32()?;
        let list = |off: u64| -> Result<ListHeader> { r.at(base + off).read::<ListHeader>() };
        let mut q = r.at(base + 0xA8);
        let unknown_a8h = q.f32()?;
        let unknown_ach = q.f32()?;
        let mut q = r.at(base + 0xE8);
        let unknown_e8h = q.u32()?;
        let constraint_count = q.u32()?;
        let vertex_count = q.u32()?;
        let mut q = r.at(base + 0xFA);
        let unknown_fah = q.u16()?;
        let mut q = r.at(base + 0x130);
        let behavior_pointer = q.u64()?;
        q.skip(8);
        let unknown_140h_pointer = q.u64()?;
        let unknown_148h = q.u16()?;
        let vertex_count2 = q.u16()?;
        let mut q = r.at(base + 0x158);
        let unknown_158h = q.f32()?;
        c.skip(0x180);
        Ok(Self {
            bb_min,
            unknown_3ch,
            bb_max,
            unknown_4ch,
            unknown_50h,
            unknown_a8h,
            unknown_ach,
            unknown_e8h,
            constraint_count,
            vertex_count,
            unknown_fah,
            unknown_148h,
            vertex_count2,
            unknown_158h,
            vertices2: list(0x70)?.items::<Vec4>(&r)?,
            vertices: list(0x80)?.items::<Vec4>(&r)?,
            constraints2: list(0x100)?.items::<ClothConstraint>(&r)?,
            constraints: list(0x110)?.items::<ClothConstraint>(&r)?,
            bound: r
                .read_at::<Bounds>(bound_pointer)
                .context("reading cloth bound")?,
            behavior: (behavior_pointer != 0)
                .then(|| r.bytes(behavior_pointer, 0x40))
                .transpose()?,
            unknown_140h_data: (unknown_140h_pointer != 0)
                .then(|| r.bytes(unknown_140h_pointer, 16))
                .transpose()?,
            raw,
        })
    }
}

/// `Unknown_C_006` (400 bytes): data block of a [`MorphController`] (all lists optional on XML).
#[derive(Clone, Debug, Default)]
pub struct MorphData {
    /// The 400 structure bytes (zeros except the lists). Empty if created from XML.
    pub raw: Vec<u8>,
    /// Unknown uint at 0x180.
    pub unknown_180h: u32,
    /// Vector list at 0x50.
    pub unknown_50h: Vec<Vec4>,
    /// Ushort list at 0x60.
    pub unknown_60h: Vec<u16>,
    /// Ushort list at 0x70.
    pub unknown_70h: Vec<u16>,
    /// Ushort list at 0x80.
    pub unknown_80h: Vec<u16>,
    /// Ushort list at 0x90.
    pub unknown_90h: Vec<u16>,
    /// Vector list at 0xA0.
    pub unknown_a0h: Vec<Vec4>,
    /// Ushort list at 0xB0.
    pub unknown_b0h: Vec<u16>,
    /// Ushort list at 0xC0.
    pub unknown_c0h: Vec<u16>,
    /// Ushort list at 0xD0.
    pub unknown_d0h: Vec<u16>,
    /// Ushort list at 0xE0.
    pub unknown_e0h: Vec<u16>,
    /// Ushort list at 0x150.
    pub unknown_150h: Vec<u16>,
    /// Ushort list at 0x160.
    pub unknown_160h: Vec<u16>,
}

impl ResRead for MorphData {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        let base = c.addr;
        let raw = r.bytes(base, 0x190)?;
        let list = |off: u64| -> Result<ListHeader> { r.at(base + off).read::<ListHeader>() };
        let unknown_180h = r.at(base + 0x180).u32()?;
        c.skip(0x190);
        Ok(Self {
            unknown_180h,
            unknown_50h: list(0x50)?.items::<Vec4>(&r)?,
            unknown_60h: list(0x60)?.u16s(&r)?,
            unknown_70h: list(0x70)?.u16s(&r)?,
            unknown_80h: list(0x80)?.u16s(&r)?,
            unknown_90h: list(0x90)?.u16s(&r)?,
            unknown_a0h: list(0xA0)?.items::<Vec4>(&r)?,
            unknown_b0h: list(0xB0)?.u16s(&r)?,
            unknown_c0h: list(0xC0)?.u16s(&r)?,
            unknown_d0h: list(0xD0)?.u16s(&r)?,
            unknown_e0h: list(0xE0)?.u16s(&r)?,
            unknown_150h: list(0x150)?.u16s(&r)?,
            unknown_160h: list(0x160)?.u16s(&r)?,
            raw,
        })
    }
}

/// `MorphController` (64 bytes): up to three [`MorphData`] blocks.
#[derive(Clone, Debug, Default)]
pub struct MorphController {
    /// VFT of the object (0 for objects created from XML, like CodeWalker).
    pub vft: u32,
    /// Data at 0x18.
    pub data18: Option<MorphData>,
    /// Data at 0x20.
    pub data20: Option<MorphData>,
    /// Data at 0x28.
    pub data28: Option<MorphData>,
}

impl ResRead for MorphController {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        let base = c.addr;
        let vft = r.at(base).u32()?;
        let mut p = r.at(base + 0x18);
        let (a, b, d) = (p.u64()?, p.u64()?, p.u64()?);
        c.skip(0x40);
        Ok(Self {
            vft,
            data18: r.read_at::<MorphData>(a).context("reading morph data 18")?,
            data20: r.read_at::<MorphData>(b).context("reading morph data 20")?,
            data28: r.read_at::<MorphData>(d).context("reading morph data 28")?,
        })
    }
}

/// `ClothController` (128 bytes).
#[derive(Clone, Debug, Default)]
pub struct ClothController {
    /// The 128 structure bytes (VFT, unknown fields). Empty if created from XML.
    pub raw: Vec<u8>,
    /// Type.
    pub cloth_type: u32,
    /// Name (`PsoChar32`).
    pub name: String,
    /// Unknown float at 0x78.
    pub unknown_78h: f32,
    /// Bridge simulation data.
    pub bridge_sim_gfx: Option<ClothBridgeSimGfx>,
    /// Pointer to the morph controller.
    pub morph_controller_pointer: u64,
    /// The morph controller.
    pub morph_controller: Option<MorphController>,
    /// Verlet cloth 1.
    pub verlet_cloth1: Option<VerletCloth>,
    /// Verlet cloth 2.
    pub verlet_cloth2: Option<VerletCloth>,
    /// Verlet cloth 3.
    pub verlet_cloth3: Option<VerletCloth>,
}

impl ResRead for ClothController {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        let base = c.addr;
        let raw = r.bytes(base, 0x80)?;
        let mut p = r.at(base + 0x10);
        let bridge = p.u64()?;
        let morph = p.u64()?;
        let v1 = p.u64()?;
        let v2 = p.u64()?;
        let v3 = p.u64()?;
        let mut q = r.at(base + 0x50);
        let cloth_type = q.u32()?;
        let name_bytes = r.bytes(base + 0x58, 32)?;
        let name = String::from_utf8_lossy(&name_bytes)
            .split('\0')
            .next()
            .unwrap_or("")
            .to_string();
        let mut q = r.at(base + 0x78);
        let unknown_78h = q.f32()?;
        c.skip(0x80);
        Ok(Self {
            cloth_type,
            name,
            unknown_78h,
            bridge_sim_gfx: r
                .read_at::<ClothBridgeSimGfx>(bridge)
                .context("reading cloth bridge sim")?,
            morph_controller_pointer: morph,
            morph_controller: r
                .read_at::<MorphController>(morph)
                .context("reading cloth morph controller")?,
            verlet_cloth1: r
                .read_at::<VerletCloth>(v1)
                .context("reading verlet cloth 1")?,
            verlet_cloth2: r
                .read_at::<VerletCloth>(v2)
                .context("reading verlet cloth 2")?,
            verlet_cloth3: r
                .read_at::<VerletCloth>(v3)
                .context("reading verlet cloth 3")?,
            raw,
        })
    }
}

/// Which drawable of the fragment an [`EnvironmentCloth`] uses (CodeWalker shares the object).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClothDrawable {
    /// No drawable.
    #[default]
    None,
    /// [`FragType::drawable`].
    Main,
    /// [`FragType::drawable_cloth`].
    Cloth,
}

/// `EnvironmentCloth` (128 bytes).
#[derive(Clone, Debug, Default)]
pub struct EnvironmentCloth {
    /// The 128 structure bytes (VFT, unknown fields). Empty if created from XML.
    pub raw: Vec<u8>,
    /// Unknown at 0x78 (0, 16, 48).
    pub unknown_78h: u32,
    /// Unknown uint data (count stored at 0x68).
    pub unknown_data: Vec<u32>,
    /// Instance tuning.
    pub instance_tuning: Option<ClothInstanceTuning>,
    /// Controller.
    pub controller: Option<ClothController>,
    /// The drawable this cloth belongs to.
    pub drawable: ClothDrawable,
    /// Pointer to the drawable as stored in the file (used to resolve `drawable`).
    pub drawable_pointer: u64,
}

impl ResRead for EnvironmentCloth {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.r;
        let base = c.addr;
        let raw = r.bytes(base, 0x80)?;
        let mut p = r.at(base + 0x10);
        let tuning = p.u64()?;
        let drawable_pointer = p.u64()?;
        p.skip(8);
        let controller = p.u64()?;
        let mut q = r.at(base + 0x60);
        let unknown_ptr = q.u64()?;
        let unknown_count1 = q.u16()?;
        let mut q = r.at(base + 0x78);
        let unknown_78h = q.u32()?;
        c.skip(0x80);
        Ok(Self {
            unknown_78h,
            unknown_data: r.u32s(unknown_ptr, unknown_count1 as usize)?,
            instance_tuning: r
                .read_at::<ClothInstanceTuning>(tuning)
                .context("reading cloth instance tuning")?,
            controller: r
                .read_at::<ClothController>(controller)
                .context("reading cloth controller")?,
            drawable: ClothDrawable::None,
            drawable_pointer,
            raw,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::test_resource;
    use crate::drawable::tests::write_high_models;
    use cw_core::{DataWriter, joaat_lower};

    const SYS: u64 = 0x5000_0000;

    fn pad(w: &mut DataWriter) {
        w.align(16);
    }

    /// Writes a FragDrawable (336 bytes) with one high model/geometry; returns its address.
    fn write_frag_drawable(
        sys: &mut DataWriter,
        gfx: &mut DataWriter,
        name: &str,
        shader_group: u64,
    ) -> u64 {
        let high_hdr = write_high_models(sys, gfx, false);
        pad(sys);
        let name_ptr = SYS + sys.len() as u64;
        sys.cstring(name);
        pad(sys);
        let addr = SYS + sys.len() as u64;
        // DrawableBase
        sys.u32(0);
        sys.u32(1);
        sys.u64(0);
        sys.u64(shader_group);
        sys.u64(0);
        sys.vec3(Vec3::ZERO);
        sys.f32(1.0);
        sys.vec3(Vec3::splat(-1.0));
        sys.u32(0);
        sys.vec3(Vec3::splat(1.0));
        sys.u32(0);
        sys.u64(high_hdr);
        sys.u64(0);
        sys.u64(0);
        sys.u64(0);
        for _ in 0..4 {
            sys.f32(9998.0);
        }
        for _ in 0..4 {
            sys.u32(0);
        }
        sys.u64(0);
        sys.u16(0);
        sys.u16(0);
        sys.u32(0);
        sys.u64(0);
        // FragDrawable part
        sys.u64(0);
        for i in 0..4 {
            sys.vec3(Vec3::new(i as f32, 0.0, 0.0));
            sys.u32(0);
        }
        sys.u64(0); // bound
        sys.u64(0); // inds
        sys.u16(0);
        sys.u16(0);
        sys.u32(0);
        sys.u64(0); // matrices
        sys.u16(0);
        sys.u16(1);
        sys.u32(0);
        sys.bytes(&[0u8; 24]);
        sys.u64(name_ptr);
        sys.bytes(&[0u8; 24]);
        assert_eq!(sys.len() as u64 + SYS - addr, 336);
        addr
    }

    fn build_yft() -> RawResource {
        let mut sys = DataWriter::new();
        let mut gfx = DataWriter::new();
        sys.bytes(&[0u8; 304]);
        let main = write_frag_drawable(&mut sys, &mut gfx, "main", 0);
        let child_dr = write_frag_drawable(&mut sys, &mut gfx, "child_a", 0);

        // physics child
        pad(&mut sys);
        let child = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.f32(5.0);
        sys.f32(2.5);
        sys.u16(0);
        sys.u16(1234);
        sys.u32(0);
        sys.bytes(&[0u8; 8 * 17]);
        sys.u64(child_dr);
        sys.u64(0);
        sys.u64(0);
        sys.bytes(&[0u8; 8 * 9]);
        pad(&mut sys);
        let child_ptrs = SYS + sys.len() as u64;
        sys.u64(child);
        // group (176 bytes)
        pad(&mut sys);
        let group = SYS + sys.len() as u64;
        let mut g = vec![0u8; 176];
        g[0x52] = 0; // glass window index
        g[0x53] = 2; // glass flags
        g[0x80..0x80 + 5].copy_from_slice(b"door\0");
        sys.bytes(&g);
        let group_ptrs = SYS + sys.len() as u64;
        sys.u64(group);
        pad(&mut sys);
        // lod (304 bytes)
        let lod = SYS + sys.len() as u64;
        let mut l = DataWriter::new();
        l.u32(0);
        l.u32(1);
        l.bytes(&[0u8; 0x18]);
        l.u64(0); // articulated
        l.u64(0); // children unk floats
        l.vec3(Vec3::new(0.0, 0.0, 1.0));
        l.bytes(&[0u8; 4 + 12 + 4 + 12 + 4]);
        for _ in 0..6 {
            l.bytes(&[0u8; 16]);
        }
        l.u64(0); // group names
        l.u64(group_ptrs);
        l.u64(child_ptrs);
        l.u64(0);
        l.u64(0);
        l.u64(0);
        l.u64(0);
        l.u64(0);
        l.u64(0);
        l.u64(0);
        l.u64(0);
        l.u8(0);
        l.u8(0);
        l.u8(1); // groups
        l.u8(1); // root groups
        l.u8(1);
        l.u8(1); // children
        l.u8(1);
        l.u8(0);
        l.bytes(&[0u8; 16]);
        assert_eq!(l.len(), 304);
        sys.bytes(&l.buf);
        // lod group
        pad(&mut sys);
        let lodg = SYS + sys.len() as u64;
        sys.u32(0);
        sys.u32(1);
        sys.u64(0);
        sys.u64(lod);
        sys.u64(0);
        sys.u64(0);
        sys.u64(0);
        // glass window
        pad(&mut sys);
        let gw = SYS + sys.len() as u64;
        for _ in 0..3 {
            sys.vec3(Vec3::X);
            sys.u32(0);
        }
        for _ in 0..4 {
            sys.f32(0.5);
        }
        sys.u32(89);
        sys.u16(36);
        sys.u8(0);
        sys.u8(4);
        sys.u64(crate::vertex::decl_types::GTAV1);
        sys.f32(0.01);
        sys.u16(2);
        sys.u16(512);
        sys.f32(1.0);
        sys.f32(2.0);
        sys.vec3(Vec3::Y);
        sys.u32(0);
        pad(&mut sys);
        let gw_ptrs = SYS + sys.len() as u64;
        sys.u64(gw);
        pad(&mut sys);
        let name = SYS + sys.len() as u64;
        sys.cstring("test_frag");

        let mut root = DataWriter::new();
        root.u32(0);
        root.u32(1);
        root.u64(0);
        root.u64(0);
        root.u64(0);
        root.vec3(Vec3::new(1.0, 2.0, 3.0));
        root.f32(4.0);
        root.u64(main);
        root.u64(0);
        root.u64(0);
        root.u32(0);
        root.i32(-1);
        root.u64(0);
        root.u64(name);
        root.bytes(&[0u8; 16]); // cloths
        root.bytes(&[0u8; 7 * 8]);
        root.u64(0); // bone transforms
        for _ in 0..7 {
            root.i32(0);
        }
        root.f32(0.0);
        root.f32(1.0);
        root.f32(0.5);
        root.u8(0);
        root.u8(1); // glass windows
        root.u16(0);
        root.u32(0);
        root.u64(gw_ptrs);
        root.u64(0);
        root.u64(lodg);
        root.u64(0); // cloth drawable
        root.bytes(&[0u8; 16]);
        root.bytes(&[0u8; 16]); // lights
        root.u64(0);
        root.u64(0);
        assert_eq!(root.len(), 304);
        sys.buf[..304].copy_from_slice(&root.buf);
        test_resource(sys.into_inner(), gfx.into_inner(), YFT_VERSION)
    }

    #[test]
    fn parse_synthetic_yft() {
        let res = build_yft();
        let f = FragType::from_resource(&res).unwrap();
        assert_eq!(f.name, "test_frag");
        assert_eq!(f.bounding_sphere_center, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(f.bounding_sphere_radius, 4.0);
        assert_eq!(f.gravity_factor, 1.0);
        assert_eq!(f.drawable_array_flag, -1);
        let main = f.drawable.as_ref().unwrap();
        assert_eq!(main.name, "main");
        assert_eq!(main.frag_matrix.columns[2].x, 2.0);
        assert_eq!(
            main.frag_matrix.to_mat4().w_axis.truncate(),
            Vec3::new(3.0, 0.0, 0.0)
        );
        assert_eq!(main.models.high.len(), 1);

        assert_eq!(f.glass_windows.len(), 1);
        assert_eq!(f.glass_windows[0].thickness, 0.01);
        assert_eq!(f.glass_windows[0].flags, 512);
        assert_eq!(f.glass_windows[0].tangent, Vec3::Y);
        assert_eq!(f.glass_windows[0].vertex_declaration.stride, 36);

        let lod = f
            .physics_lod_group
            .as_ref()
            .unwrap()
            .physics_lod1
            .as_ref()
            .unwrap();
        assert_eq!(lod.position_offset, Vec3::Z);
        assert_eq!(lod.groups.len(), 1);
        assert_eq!(lod.groups[0].name, "door");
        assert_eq!(lod.groups[0].glass_flags, 2);
        assert_eq!(lod.children.len(), 1);
        let ch = &lod.children[0];
        assert_eq!(
            (ch.pristine_mass, ch.damaged_mass, ch.bone_tag),
            (5.0, 2.5, 1234)
        );
        assert!(ch.drawable2.is_none());
        assert_eq!(ch.drawable1.as_ref().unwrap().name, "child_a");

        let all = f.all_drawables();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0, FragDrawableSource::Main);
        assert_eq!(
            all[1].0,
            FragDrawableSource::Child {
                lod: 1,
                child: 0,
                slot: 1
            }
        );
        // renderable geometry decodes
        let g = &all[1].1.models.high[0].geometries[0];
        let mesh = g.decode_mesh().unwrap();
        assert_eq!(mesh.positions.len(), 3);
        assert_eq!(joaat_lower("x"), joaat_lower("X"));
    }

    #[test]
    fn yft_truncated_errors() {
        let mut res = build_yft();
        res.system.truncate(200);
        assert!(FragType::from_resource(&res).is_err());
    }
}
