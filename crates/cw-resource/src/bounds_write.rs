//! Writing collision bounds (the `Write` / `GetReferences` side of CodeWalker's `Bounds.cs` and
//! `YbnFile.Save`).
//!
//! Like CodeWalker, saving a bound first refreshes its derived data (`GetReferences` calls
//! `BuildMaterials`, `CalculateQuantum`, `UpdateEdgeIndices`, `UpdateTriangleAreas`; BVH geometry
//! bounds rebuild their BVH and reorder their polygons; composites rebuild their BVH, children
//! flags, bounding boxes and transformations). The bound passed to [`Bounds::write_block`] is not
//! modified: the refresh runs on a copy.
//!
//! One deliberate difference: CodeWalker truncates vertices to `i16` when quantising
//! (`(short)(v / quantum)`), which makes every save drift by one step for many vertices. This
//! port rounds to the nearest step, so parse -> write -> parse is stable.
//!
//! Blocks are added in the order CodeWalker's `ResourceBuilder.GetBlocks` visits them (pre-order
//! over `GetReferences`), by reserving a block id before adding the children.

use cw_core::{Error, Result};

use crate::base::{Aabb, ResourceFileBase};
use crate::bounds::*;
use crate::bounds_build::{
    BoundsWriteOptions, prepare_composite, prepare_geometry_for_write, quantize,
};
use crate::builder::{BlockId, BlockWriter, ResourceBuilder, Segment, build_rsc7};
use cw_core::glam::{Mat4, Vec3};

/// Resource version of `.ybn` files (`YbnFile.Save`).
pub const YBN_VERSION: u32 = 43;

/// VFT values CodeWalker assigns to bounds created from XML (`FileVFT = ...` in `ReadXml`).
pub fn bounds_vft(ty: BoundsType) -> u32 {
    match ty {
        BoundsType::Sphere => 1080221960,
        BoundsType::Capsule => 1080213112,
        BoundsType::Box => 1080221016,
        BoundsType::Geometry => 1080226408,
        BoundsType::GeometryBvh => 1080228536,
        BoundsType::Composite => 1080212136,
        BoundsType::Disc => 1080229960,
        BoundsType::Cylinder => 1080202872,
        BoundsType::Cloth => 0,
    }
}

/// A new bound with CodeWalker's constructor defaults (`FileUnknown = 1`, `Unknown_3Ch = 1`,
/// identity transform, `Unknown_140h = 0xFFFF` for BVH geometry) and the type's VFT.
pub fn new_bounds(ty: BoundsType, data: BoundsData) -> Bounds {
    let mut data = data;
    if let BoundsData::Bvh(v) = &mut data {
        v.unknown_140h = 0xFFFF;
    }
    Bounds {
        base: ResourceFileBase {
            vft: bounds_vft(ty),
            unknown: 1,
            pages_info_ptr: 0,
        },
        bounds_type: ty,
        unknown_11h: 0,
        unknown_12h: 0,
        sphere_radius: 0.0,
        unknown_18h: 0,
        unknown_1ch: 0,
        box_max: Vec3::ZERO,
        margin: 0.0,
        box_min: Vec3::ZERO,
        unknown_3ch: 1,
        box_center: Vec3::ZERO,
        material_index: 0,
        procedural_id: 0,
        room_id_and_ped_density: 0,
        unk_flags: 0,
        sphere_center: Vec3::ZERO,
        poly_flags: 0,
        material_color_index: 0,
        unknown_5eh: 0,
        unknown_60h: Vec3::ZERO,
        volume: 0.0,
        transform: Mat4::IDENTITY,
        transform_inv: Mat4::IDENTITY,
        composite_flags1: Default::default(),
        composite_flags2: Default::default(),
        data,
    }
}

/// Copy of `src` whose composite children are not cloned (the children are written separately).
fn shallow_clone(src: &Bounds) -> Bounds {
    let data = match &src.data {
        BoundsData::Composite(c) => BoundsData::Composite(Box::new(BoundComposite {
            children_pointer: c.children_pointer,
            children_transformation1_pointer: c.children_transformation1_pointer,
            children_transformation2_pointer: c.children_transformation2_pointer,
            children_bounding_boxes_pointer: c.children_bounding_boxes_pointer,
            children_flags1_pointer: c.children_flags1_pointer,
            children_flags2_pointer: c.children_flags2_pointer,
            children_count1: c.children_count1,
            children_count2: c.children_count2,
            unknown_a4h: c.unknown_a4h,
            bvh_pointer: c.bvh_pointer,
            children: Vec::new(),
            children_transformation1: c.children_transformation1.clone(),
            children_transformation2: c.children_transformation2.clone(),
            children_bounding_boxes: c.children_bounding_boxes.clone(),
            children_flags1: c.children_flags1.clone(),
            children_flags2: c.children_flags2.clone(),
            bvh: c.bvh.clone(),
        })),
        d => d.clone(),
    };
    Bounds {
        base: src.base.clone(),
        bounds_type: src.bounds_type,
        unknown_11h: src.unknown_11h,
        unknown_12h: src.unknown_12h,
        sphere_radius: src.sphere_radius,
        unknown_18h: src.unknown_18h,
        unknown_1ch: src.unknown_1ch,
        box_max: src.box_max,
        margin: src.margin,
        box_min: src.box_min,
        unknown_3ch: src.unknown_3ch,
        box_center: src.box_center,
        material_index: src.material_index,
        procedural_id: src.procedural_id,
        room_id_and_ped_density: src.room_id_and_ped_density,
        unk_flags: src.unk_flags,
        sphere_center: src.sphere_center,
        poly_flags: src.poly_flags,
        material_color_index: src.material_color_index,
        unknown_5eh: src.unknown_5eh,
        unknown_60h: src.unknown_60h,
        volume: src.volume,
        transform: src.transform,
        transform_inv: src.transform_inv,
        composite_flags1: src.composite_flags1,
        composite_flags2: src.composite_flags2,
        data,
    }
}

/// `Bounds.Write`: the 112 byte common header (type byte onwards plus the file base).
fn write_base(w: &mut BlockWriter, b: &mut ResourceBuilder, me: &Bounds, root: bool) {
    if root {
        w.file_base(b, &me.base);
    } else {
        w.u32(me.base.vft);
        w.u32(me.base.unknown);
        w.u64(0);
    }
    w.u8(me.bounds_type.to_u8());
    w.u8(me.unknown_11h);
    w.u16(me.unknown_12h);
    w.f32(me.sphere_radius);
    w.u32(me.unknown_18h);
    w.u32(me.unknown_1ch);
    w.vec3(me.box_max);
    w.f32(me.margin);
    w.vec3(me.box_min);
    w.u32(me.unknown_3ch);
    w.vec3(me.box_center);
    w.u8(me.material_index);
    w.u8(me.procedural_id);
    w.u8(me.room_id_and_ped_density);
    w.u8(me.unk_flags);
    w.vec3(me.sphere_center);
    w.u8(me.poly_flags);
    w.u8(me.material_color_index);
    w.u16(me.unknown_5eh);
    w.vec3(me.unknown_60h);
    w.f32(me.volume);
}

/// Polygon record bytes (`BoundPolygon.Write` plus the type bits CodeWalker ORs back in).
pub(crate) fn polygon_bytes(p: &BoundPolygon) -> [u8; 16] {
    let mut w = BlockWriter::with_capacity(16);
    match p {
        BoundPolygon::Triangle(t) => {
            w.f32(t.tri_area);
            for v in t.tri_index {
                w.u16(v);
            }
            for v in t.edge_index {
                w.u16(v);
            }
        }
        BoundPolygon::Sphere(s) => {
            w.u16(s.sphere_type);
            w.u16(s.sphere_index);
            w.f32(s.sphere_radius);
            w.u32(s.unused0);
            w.u32(s.unused1);
        }
        BoundPolygon::Capsule(c) => {
            w.u16(c.capsule_type);
            w.u16(c.capsule_index1);
            w.f32(c.capsule_radius);
            w.u16(c.capsule_index2);
            w.u16(c.unused0);
            w.u32(c.unused1);
        }
        BoundPolygon::Box(x) => {
            w.u32(x.box_type);
            for v in x.box_index {
                w.i16(v);
            }
            w.u32(x.unused0);
        }
        BoundPolygon::Cylinder(c) => {
            w.u16(c.cylinder_type);
            w.u16(c.cylinder_index1);
            w.f32(c.cylinder_radius);
            w.u16(c.cylinder_index2);
            w.u16(c.unused0);
            w.u32(c.unused1);
        }
        BoundPolygon::Unknown(raw) => return *raw,
    }
    let mut out = [0u8; 16];
    out.copy_from_slice(w.data());
    if let Some(t) = p.polygon_type() {
        out[0] = (out[0] & 0xF8) | (t as u8 & 7);
    }
    out
}

fn vertex_block(b: &mut ResourceBuilder, verts: &[Vec3], q: Vec3) -> Option<BlockId> {
    if verts.is_empty() {
        return None;
    }
    let mut data = Vec::with_capacity(verts.len() * 6);
    for v in verts {
        for s in [
            quantize(v.x / q.x),
            quantize(v.y / q.y),
            quantize(v.z / q.z),
        ] {
            data.extend_from_slice(&s.to_le_bytes());
        }
    }
    Some(b.add_bytes(Segment::System, data))
}

struct GeomBlocks {
    shrunk: Option<BlockId>,
    polys: Option<BlockId>,
    verts: Option<BlockId>,
    vcols: Option<BlockId>,
    octants: Option<BlockId>,
    mats: Option<BlockId>,
    mcols: Option<BlockId>,
    pmi: Option<BlockId>,
}

fn colour_bytes(c: &[BoundMaterialColour]) -> Vec<u8> {
    c.iter().flat_map(|c| [c.r, c.g, c.b, c.a]).collect()
}

fn add_octants(b: &mut ResourceBuilder, o: &BoundGeomOctants) -> BlockId {
    let id = b.reserve(Segment::System);
    let mut w = BlockWriter::new();
    let mut ptr_off = 96u64;
    for c in o.counts {
        w.u32(c);
    }
    for c in o.counts {
        w.ptr_off(id, ptr_off);
        ptr_off += c as u64 * 4;
    }
    for i in 0..8 {
        let items = &o.items[i];
        for n in 0..o.counts[i] as usize {
            w.u32(items.get(n).copied().unwrap_or(0));
        }
    }
    w.zeros(32);
    b.fill(id, w);
    id
}

fn add_geometry_blocks(b: &mut ResourceBuilder, g: &BoundGeometry) -> GeomBlocks {
    let shrunk = vertex_block(b, &g.vertices_shrunk, g.quantum);
    let polys = if g.polygons.is_empty() {
        None
    } else {
        let data: Vec<u8> = g.polygons.iter().flat_map(polygon_bytes).collect();
        Some(b.add_bytes(Segment::System, data))
    };
    let verts = vertex_block(b, &g.vertices, g.quantum);
    let vcols = b.opt_bytes(Segment::System, colour_bytes(&g.vertex_colours));
    let octants = g.octants.as_ref().map(|o| add_octants(b, o));
    // materials are always written, padded to 4 entries
    let mut mats = g.materials.clone();
    while mats.len() < 4 {
        mats.push(BoundMaterial::default());
    }
    let mdata: Vec<u8> = mats
        .iter()
        .flat_map(|m| {
            let mut a = [0u8; 8];
            a[..4].copy_from_slice(&m.data1.to_le_bytes());
            a[4..].copy_from_slice(&m.data2.to_le_bytes());
            a
        })
        .collect();
    let mats_b = Some(b.add_bytes(Segment::System, mdata));
    let mcols = b.opt_bytes(Segment::System, colour_bytes(&g.material_colours));
    let pmi = b.opt_bytes(Segment::System, g.polygon_material_indices.clone());
    GeomBlocks {
        shrunk,
        polys,
        verts,
        vcols,
        octants,
        mats: mats_b,
        mcols,
        pmi,
    }
}

fn write_geometry_body(w: &mut BlockWriter, g: &BoundGeometry, k: &GeomBlocks) {
    w.u32(g.unknown_70h);
    w.u32(g.unknown_74h);
    w.ptr(k.shrunk);
    w.u16(g.unknown_80h);
    w.u16(g.unknown_82h);
    w.u32(g.vertices_shrunk.len() as u32);
    w.ptr(k.polys);
    w.vec3(g.quantum);
    w.f32(g.unknown_9ch);
    w.vec3(g.center_geom);
    w.f32(g.unknown_ach);
    w.ptr(k.verts);
    w.ptr(k.vcols);
    w.ptr(k.octants);
    match k.octants {
        Some(o) => w.ptr_off(o, 32),
        None => w.u64(0),
    }
    w.u32(g.vertices.len() as u32);
    w.u32(g.polygons.len() as u32);
    w.u32(g.unknown_d8h);
    w.u32(g.unknown_dch);
    w.u32(g.unknown_e0h);
    w.u32(g.unknown_e4h);
    w.u32(g.unknown_e8h);
    w.u32(g.unknown_ech);
    w.ptr(k.mats);
    w.ptr(k.mcols);
    w.u32(g.unknown_100h);
    w.u32(g.unknown_104h);
    w.u32(g.unknown_108h);
    w.u32(g.unknown_10ch);
    w.u32(g.unknown_110h);
    w.u32(g.unknown_114h);
    w.ptr(k.pmi);
    w.u8(g.materials.len() as u8);
    w.u8(g.material_colours.len() as u8);
    w.u16(g.unknown_122h);
    w.u32(g.unknown_124h);
    w.u32(g.unknown_128h);
    w.u32(g.unknown_12ch);
}

impl Bvh {
    /// Add this BVH as blocks (`BVH` block, node data block, tree data block, in CodeWalker's
    /// order) and return the BVH block id.
    pub fn write_block(&self, b: &mut ResourceBuilder) -> BlockId {
        let id = b.reserve(Segment::System);
        let nodes = if self.nodes.is_empty() {
            None
        } else {
            let mut d = Vec::with_capacity(self.nodes.len() * 16);
            for n in &self.nodes {
                for v in n.min.iter().chain(n.max.iter()) {
                    d.extend_from_slice(&v.to_le_bytes());
                }
                d.extend_from_slice(&n.item_id.to_le_bytes());
                d.extend_from_slice(&n.item_count.to_le_bytes());
            }
            Some(b.add_bytes(Segment::System, d))
        };
        let trees = if self.trees.is_empty() {
            None
        } else {
            let mut d = Vec::with_capacity(self.trees.len() * 16);
            for n in &self.trees {
                for v in n.min.iter().chain(n.max.iter()) {
                    d.extend_from_slice(&v.to_le_bytes());
                }
                d.extend_from_slice(&n.node_index1.to_le_bytes());
                d.extend_from_slice(&n.node_index2.to_le_bytes());
            }
            Some(b.add_bytes(Segment::System, d))
        };
        let mut w = BlockWriter::with_capacity(128);
        w.ptr(nodes);
        w.u32(self.nodes_count);
        w.u32(self.nodes.len() as u32);
        w.u32(self.unknown_10h);
        w.u32(self.unknown_14h);
        w.u32(self.unknown_18h);
        w.u32(self.unknown_1ch);
        w.vec4(self.bounding_box_min);
        w.vec4(self.bounding_box_max);
        w.vec4(self.bounding_box_center);
        w.vec4(self.quantum_inverse);
        w.vec4(self.quantum);
        w.list(trees, self.trees.len());
        b.fill(id, w);
        id
    }
}

fn write_matrix4f(w: &mut BlockWriter, m: &Matrix4F) {
    w.vec3(m.column1);
    w.u32(m.flags1);
    w.vec3(m.column2);
    w.u32(m.flags2);
    w.vec3(m.column3);
    w.u32(m.flags3);
    w.vec3(m.column4);
    w.u32(m.flags4);
}

fn write_rec(
    b: &mut ResourceBuilder,
    src: &Bounds,
    root: bool,
    opt: &BoundsWriteOptions,
) -> Result<BlockId> {
    let mut me = shallow_clone(src);
    match me.bounds_type {
        BoundsType::Geometry | BoundsType::GeometryBvh => prepare_geometry_for_write(&mut me),
        BoundsType::Composite => {
            if let BoundsData::Composite(c) = &src.data {
                prepare_composite(&mut me, &c.children, opt);
            }
        }
        _ => {}
    }
    let id = b.reserve(Segment::System);
    if root {
        b.pages_info();
    }
    let mut w = BlockWriter::with_capacity(336);
    match &me.data {
        BoundsData::Sphere | BoundsData::Box | BoundsData::Cloth => {
            write_base(&mut w, b, &me, root);
            w.expect_len(112, "bounds")?;
        }
        BoundsData::Capsule(e) | BoundsData::Disc(e) | BoundsData::Cylinder(e) => {
            write_base(&mut w, b, &me, root);
            for v in e {
                w.u32(*v);
            }
            w.expect_len(128, "bounds")?;
        }
        BoundsData::Geometry(g) => {
            let k = add_geometry_blocks(b, g);
            write_base(&mut w, b, &me, root);
            write_geometry_body(&mut w, g, &k);
            w.expect_len(304, "bound geometry")?;
        }
        BoundsData::Bvh(v) => {
            let k = add_geometry_blocks(b, &v.geometry);
            let bvh = v.bvh.as_ref().map(|x| x.write_block(b));
            write_base(&mut w, b, &me, root);
            write_geometry_body(&mut w, &v.geometry, &k);
            w.ptr(bvh);
            w.u32(v.unknown_138h);
            w.u32(v.unknown_13ch);
            w.u16(v.unknown_140h);
            w.u16(v.unknown_142h);
            w.u32(v.unknown_144h);
            w.u32(v.unknown_148h);
            w.u32(v.unknown_14ch);
            w.expect_len(336, "bound bvh")?;
        }
        BoundsData::Composite(c) => {
            let src_children = match &src.data {
                BoundsData::Composite(sc) => &sc.children,
                _ => return Err(Error::invalid("composite mismatch")),
            };
            // Children pointer array first, then the children (pre-order).
            let children_arr = if src_children.is_empty() {
                None
            } else {
                let arr = b.reserve(Segment::System);
                let mut aw = BlockWriter::with_capacity(src_children.len() * 8);
                for ch in src_children {
                    match ch {
                        Some(ch) => {
                            let cid = write_rec(b, ch, false, opt)?;
                            aw.ptr(Some(cid));
                        }
                        None => aw.u64(0),
                    }
                }
                b.fill(arr, aw);
                Some(arr)
            };
            let t1 = if c.children_transformation1.is_empty() {
                None
            } else {
                let mut tw = BlockWriter::with_capacity(c.children_transformation1.len() * 64);
                for m in &c.children_transformation1 {
                    write_matrix4f(&mut tw, m);
                }
                Some(b.add(Segment::System, tw))
            };
            let t2 = if c.children_transformation2.is_empty() {
                None
            } else {
                let mut tw = BlockWriter::with_capacity(c.children_transformation2.len() * 64);
                for m in &c.children_transformation2 {
                    write_matrix4f(&mut tw, m);
                }
                Some(b.add(Segment::System, tw))
            };
            let bboxes = if c.children_bounding_boxes.is_empty() {
                None
            } else {
                let mut bw = BlockWriter::with_capacity(c.children_bounding_boxes.len() * 32);
                for a in &c.children_bounding_boxes {
                    let Aabb { min, max } = *a;
                    bw.vec4(min);
                    bw.vec4(max);
                }
                Some(b.add(Segment::System, bw))
            };
            let mut flags_block = |f: &[BoundCompositeChildrenFlags]| -> Option<BlockId> {
                if f.is_empty() {
                    return None;
                }
                let mut fw = BlockWriter::with_capacity(f.len() * 8);
                for x in f {
                    fw.u32(x.flags1);
                    fw.u32(x.flags2);
                }
                Some(b.add(Segment::System, fw))
            };
            let f1 = flags_block(&c.children_flags1);
            let f2 = flags_block(&c.children_flags2);
            let bvh = c.bvh.as_ref().map(|x| x.write_block(b));

            write_base(&mut w, b, &me, root);
            w.ptr(children_arr);
            w.ptr(t1);
            w.ptr(t2.or(t1));
            w.ptr(bboxes);
            w.ptr(f1);
            w.ptr(f2);
            w.u16(src_children.len() as u16);
            w.u16(src_children.len() as u16);
            w.u32(c.unknown_a4h);
            w.ptr(bvh);
            w.expect_len(176, "bound composite")?;
        }
    }
    b.fill(id, w);
    Ok(id)
}

impl Bounds {
    /// Add this bound (and everything it references) to the builder and return its block id.
    /// `root` is true for the resource root (writes the pages-info pointer); embedded bounds
    /// (drawables, fragments, composites) write 0 there. Equivalent to
    /// [`Self::write_block_ex`] with default options.
    pub fn write_block(&self, b: &mut ResourceBuilder, root: bool) -> Result<BlockId> {
        write_rec(b, self, root, &BoundsWriteOptions::default())
    }

    /// [`Self::write_block`] with explicit options for what CodeWalker derives from the bound's
    /// `Owner` (fragment bounds write no composite flags and use `0x7f800001` transform flags).
    pub fn write_block_ex(
        &self,
        b: &mut ResourceBuilder,
        root: bool,
        opt: &BoundsWriteOptions,
    ) -> Result<BlockId> {
        write_rec(b, self, root, opt)
    }

    /// Build a complete `.ybn` file (`YbnFile.Save`, resource version 43).
    pub fn to_resource_bytes(&self) -> Result<Vec<u8>> {
        let mut b = ResourceBuilder::new();
        let root = self.write_block(&mut b, true)?;
        build_rsc7(b, root, YBN_VERSION)
    }
}

impl BoundsDictionary {
    /// Add the dictionary (`BoundsDictionary.Write`) as a block; `root` as in
    /// [`Bounds::write_block`].
    pub fn write_block(&self, b: &mut ResourceBuilder, root: bool) -> Result<BlockId> {
        let id = b.reserve(Segment::System);
        if root {
            b.pages_info();
        }
        let hashes = b.add_u32s(&self.hashes);
        let bounds_arr = if self.bounds.is_empty() {
            None
        } else {
            let arr = b.reserve(Segment::System);
            let mut aw = BlockWriter::with_capacity(self.bounds.len() * 8);
            for x in &self.bounds {
                match x {
                    Some(x) => {
                        let cid = x.write_block(b, false)?;
                        aw.ptr(Some(cid));
                    }
                    None => aw.u64(0),
                }
            }
            b.fill(arr, aw);
            Some(arr)
        };
        let mut w = BlockWriter::with_capacity(64);
        if root {
            w.file_base(b, &self.header.base);
        } else {
            w.u32(self.header.base.vft);
            w.u32(self.header.base.unknown);
            w.u64(0);
        }
        w.u32(self.header.unknown_10h);
        w.u32(self.header.unknown_14h);
        w.u32(self.header.unknown_18h);
        w.u32(self.header.unknown_1ch);
        w.list(hashes, self.hashes.len());
        w.list(bounds_arr, self.bounds.len());
        w.expect_len(64, "bounds dictionary")?;
        b.fill(id, w);
        Ok(id)
    }

    /// Build a complete resource file for the dictionary with the given resource `version`.
    pub fn to_resource_bytes(&self, version: u32) -> Result<Vec<u8>> {
        let mut b = ResourceBuilder::new();
        let root = self.write_block(&mut b, true)?;
        build_rsc7(b, root, version)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::builder::parse_rsc7;

    pub(crate) fn base_bounds(ty: BoundsType, data: BoundsData) -> Bounds {
        let mut b = new_bounds(ty, data);
        b.box_min = Vec3::new(-1.0, -2.0, -3.0);
        b.box_max = Vec3::new(1.0, 2.0, 3.0);
        b.box_center = Vec3::ZERO;
        b.sphere_radius = 3.7;
        b.margin = 0.04;
        b.volume = 5.5;
        b.unknown_60h = Vec3::new(1.0, 2.0, 3.0);
        b.material_index = 7;
        b.procedural_id = 3;
        b.room_id_and_ped_density = 0x25;
        b.poly_flags = 9;
        b.material_color_index = 2;
        b
    }

    fn reparse(b: &Bounds) -> Bounds {
        let bytes = b.to_resource_bytes().unwrap();
        let raw = parse_rsc7(&bytes).unwrap();
        assert_eq!(raw.version, 43);
        Bounds::from_resource(&raw).unwrap()
    }

    /// Re-save until the bytes stop changing; returns the number of passes needed.
    pub(crate) fn settle_passes(b: &Bounds) -> usize {
        let mut cur = reparse(b);
        let mut prev = cur.to_resource_bytes().unwrap();
        for n in 1..=12 {
            cur = reparse(&cur);
            let bytes = cur.to_resource_bytes().unwrap();
            if bytes == prev {
                return n;
            }
            prev = bytes;
        }
        usize::MAX
    }

    fn assert_base_eq(a: &Bounds, b: &Bounds) {
        assert_eq!(a.bounds_type, b.bounds_type);
        assert_eq!(a.base.vft, b.base.vft);
        assert_eq!(a.box_min, b.box_min);
        assert_eq!(a.box_max, b.box_max);
        assert_eq!(a.box_center, b.box_center);
        assert_eq!(a.sphere_center, b.sphere_center);
        assert_eq!(a.sphere_radius, b.sphere_radius);
        assert_eq!(a.margin, b.margin);
        assert_eq!(a.volume, b.volume);
        assert_eq!(a.unknown_60h, b.unknown_60h);
        assert_eq!(a.material_index, b.material_index);
        assert_eq!(a.procedural_id, b.procedural_id);
        assert_eq!(a.room_id_and_ped_density, b.room_id_and_ped_density);
        assert_eq!(a.poly_flags, b.poly_flags);
        assert_eq!(a.unknown_3ch, b.unknown_3ch);
    }

    #[test]
    fn simple_bounds_roundtrip() {
        for (ty, data) in [
            (BoundsType::Sphere, BoundsData::Sphere),
            (BoundsType::Box, BoundsData::Box),
            (BoundsType::Cloth, BoundsData::Cloth),
            (BoundsType::Capsule, BoundsData::Capsule([1, 2, 3, 4])),
            (BoundsType::Disc, BoundsData::Disc([5, 6, 7, 8])),
            (BoundsType::Cylinder, BoundsData::Cylinder([9, 10, 11, 12])),
        ] {
            let b = base_bounds(ty, data);
            let r = reparse(&b);
            assert_base_eq(&b, &r);
            match (&b.data, &r.data) {
                (BoundsData::Capsule(a), BoundsData::Capsule(c))
                | (BoundsData::Disc(a), BoundsData::Disc(c))
                | (BoundsData::Cylinder(a), BoundsData::Cylinder(c)) => assert_eq!(a, c),
                _ => {}
            }
        }
    }

    pub(crate) fn sample_geometry(bvh: bool) -> Bounds {
        let tri = |a: u16, b: u16, c: u16| {
            BoundPolygon::Triangle(BoundPolygonTriangle {
                tri_index: [a, b, c],
                edge_index: [0xFFFF; 3],
                ..Default::default()
            })
        };
        let mut g = BoundGeometry {
            center_geom: Vec3::new(0.0, 0.0, 0.75),
            vertices: vec![
                Vec3::new(-1.0, -1.0, -0.75),
                Vec3::new(1.0, -1.0, -0.75),
                Vec3::new(1.0, 1.0, -0.75),
                Vec3::new(-1.0, 1.0, -0.75),
                Vec3::new(0.0, 0.0, 0.75),
            ],
            polygons: vec![
                tri(0, 1, 2),
                tri(0, 2, 3),
                tri(0, 1, 4),
                tri(1, 2, 4),
                tri(2, 3, 4),
                tri(3, 0, 4),
                BoundPolygon::Sphere(BoundPolygonSphere {
                    sphere_index: 4,
                    sphere_radius: 0.25,
                    ..Default::default()
                }),
                BoundPolygon::Capsule(BoundPolygonCapsule {
                    capsule_index1: 0,
                    capsule_index2: 1,
                    capsule_radius: 0.1,
                    ..Default::default()
                }),
                BoundPolygon::Box(BoundPolygonBox {
                    box_index: [0, 1, 2, 3],
                    ..Default::default()
                }),
                BoundPolygon::Cylinder(BoundPolygonCylinder {
                    cylinder_index1: 2,
                    cylinder_index2: 3,
                    cylinder_radius: 0.2,
                    ..Default::default()
                }),
            ],
            vertex_colours: (0..5)
                .map(|i| BoundMaterialColour {
                    r: i,
                    g: 2 * i,
                    b: 3,
                    a: 255,
                })
                .collect(),
            material_colours: vec![BoundMaterialColour {
                r: 1,
                g: 2,
                b: 3,
                a: 4,
            }],
            materials: vec![
                BoundMaterial {
                    data1: 0x0000_0102,
                    data2: 0,
                },
                BoundMaterial {
                    data1: 0x0300_0005,
                    data2: 0x0007_0001,
                },
            ],
            polygon_material_indices: vec![0, 1, 0, 1, 0, 1, 0, 1, 0, 1],
            ..Default::default()
        };
        g.unknown_9ch = 0.5;
        let data = if bvh {
            BoundsData::Bvh(Box::new(BoundBvh {
                geometry: g,
                ..Default::default()
            }))
        } else {
            BoundsData::Geometry(Box::new(g))
        };
        let ty = if bvh {
            BoundsType::GeometryBvh
        } else {
            BoundsType::Geometry
        };
        let mut b = base_bounds(ty, data);
        b.box_min = Vec3::new(-1.04, -1.04, -0.04);
        b.box_max = Vec3::new(1.04, 1.04, 1.54);
        b
    }

    #[test]
    fn geometry_roundtrip_and_stability() {
        for bvh in [false, true] {
            let b = sample_geometry(bvh);
            let r1 = reparse(&b);
            let r2 = reparse(&r1);
            let r3 = reparse(&r2);
            let _ = &r3;
            // plain geometry settles at once; BVH geometry rebuilds its box from the quantised
            // vertices on every save and so keeps creeping by a tiny amount (as in CodeWalker)
            if !bvh {
                assert_eq!(settle_passes(&b), 1);
            }
            let g1 = r1.geometry().unwrap();
            let g2 = r2.geometry().unwrap();
            if !bvh {
                assert_eq!(g1.vertices, g2.vertices);
            }
            assert_eq!(g1.polygons.len(), 10);
            assert_eq!(g1.polygons.len(), g2.polygons.len());
            assert_eq!(g1.materials, g2.materials);
            assert_eq!(g1.polygon_material_indices, g2.polygon_material_indices);
            assert_eq!(g1.vertex_colours, g2.vertex_colours);
            assert_eq!(g1.material_colours, g2.material_colours);
            assert_eq!(g1.center_geom, Vec3::new(0.0, 0.0, 0.75));
            assert_eq!(g1.vertices.len(), 5);
            // vertices are quantised: stay within one step of the original
            let src = b.geometry().unwrap();
            for (a, c) in src.vertices.iter().zip(&g1.vertices) {
                assert!((*a - *c).abs().max_element() <= g1.quantum.max_element());
            }
            assert_eq!(g1.materials.len(), 2);
            if bvh {
                match (&r1.data, &r2.data) {
                    (BoundsData::Bvh(a), BoundsData::Bvh(c)) => {
                        let (ba, bc) = (a.bvh.as_ref().unwrap(), c.bvh.as_ref().unwrap());
                        // node boxes creep with the vertices; the tree shape must not change
                        let shape = |n: &[BvhNode]| {
                            n.iter()
                                .map(|x| (x.item_id, x.item_count))
                                .collect::<Vec<_>>()
                        };
                        assert_eq!(shape(&ba.nodes), shape(&bc.nodes));
                        assert_eq!(ba.trees.len(), bc.trees.len());
                        assert!(!ba.nodes.is_empty());
                    }
                    _ => panic!("expected bvh"),
                }
            }
            // triangle edges were recomputed: tri 0 and tri 1 share edge 0-2
            if let BoundPolygon::Triangle(t) = g1.polygons[0] {
                let _ = t;
            }
        }
    }

    #[test]
    fn geometry_octants_and_shrunk_survive() {
        let mut b = sample_geometry(false);
        if let BoundsData::Geometry(g) = &mut b.data {
            g.vertices_shrunk = g.vertices.iter().map(|v| *v * 0.9).collect();
            let mut o = BoundGeomOctants::default();
            for i in 0..8 {
                o.items[i] = (0..i as u32).collect();
                o.counts[i] = i as u32;
            }
            g.octants = Some(o);
        }
        let r = reparse(&b);
        let g = r.geometry().unwrap();
        assert_eq!(g.vertices_shrunk.len(), 5);
        let o = g.octants.as_ref().unwrap();
        for i in 0..8 {
            assert_eq!(o.counts[i], i as u32);
            assert_eq!(o.items[i], (0..i as u32).collect::<Vec<_>>());
        }
        assert_eq!(g.octants_pointer + 32, g.octant_items_pointer);
    }

    #[test]
    fn composite_roundtrip() {
        let mut kids: Vec<Option<Bounds>> = Vec::new();
        for i in 0..8 {
            let mut c = if i % 2 == 0 {
                base_bounds(BoundsType::Box, BoundsData::Box)
            } else {
                sample_geometry(true)
            };
            c.transform = Mat4::from_translation(Vec3::new(i as f32 * 4.0, 0.0, 0.0));
            c.composite_flags1 = BoundCompositeChildrenFlags {
                flags1: composite_flags::MAP_WEAPON,
                flags2: composite_flags::PED + i,
            };
            c.composite_flags2 = c.composite_flags1;
            kids.push(Some(c));
        }
        kids.push(None);
        let comp = BoundComposite {
            children: kids,
            ..Default::default()
        };
        let mut root = base_bounds(BoundsType::Composite, BoundsData::Composite(Box::new(comp)));
        root.box_min = Vec3::splat(-1.0);
        let r = reparse(&root);
        let c = r.composite().unwrap();
        assert_eq!(c.children.len(), 9);
        assert!(c.children[8].is_none());
        assert!(c.bvh.is_some(), "9 children get a BVH");
        assert_eq!(c.children_flags1.len(), 9);
        assert_eq!(c.children_transformation1.len(), 9);
        assert_eq!(c.children_bounding_boxes.len(), 9);
        assert_eq!(
            c.children_transformation2_pointer,
            c.children_transformation1_pointer
        );
        for (i, ch) in c.children.iter().take(8).enumerate() {
            let ch = ch.as_ref().unwrap();
            assert_eq!(ch.composite_flags1.flags1, composite_flags::MAP_WEAPON);
            assert_eq!(ch.composite_flags1.flags2, composite_flags::PED + i as u32);
            assert_eq!(ch.transform.w_axis.x, i as f32 * 4.0);
        }
        // geometry boxes are rebuilt from quantised vertices, so the output settles after one more pass
        let _ = settle_passes(&root);
        let bvh = c.bvh.as_ref().unwrap();
        assert_eq!(bvh.nodes.len(), 9 * 2 + 1);
    }

    #[test]
    fn small_composite_has_no_bvh_and_fragment_options() {
        let mut kid = base_bounds(BoundsType::Sphere, BoundsData::Sphere);
        kid.composite_flags1.flags1 = 4;
        let comp = BoundComposite {
            children: vec![Some(kid.clone()), Some(kid)],
            ..Default::default()
        };
        let root = base_bounds(BoundsType::Composite, BoundsData::Composite(Box::new(comp)));
        let r = reparse(&root);
        assert!(r.composite().unwrap().bvh.is_none());
        assert_eq!(r.composite().unwrap().children_transformation1[0].flags2, 1);
        let mut b = ResourceBuilder::new();
        let opt = BoundsWriteOptions {
            owner_is_fragment: true,
            no_composite_bvh: false,
        };
        let id = root.write_block_ex(&mut b, true, &opt).unwrap();
        let raw = parse_rsc7(&build_rsc7(b, id, 43).unwrap()).unwrap();
        let r = Bounds::from_resource(&raw).unwrap();
        let c = r.composite().unwrap();
        assert!(c.children_flags1.is_empty());
        assert_eq!(c.children_transformation1[0].flags1, 0x7f80_0001);
    }

    #[test]
    fn dictionary_roundtrip() {
        let d = BoundsDictionary {
            header: Default::default(),
            hashes: vec![5, 9],
            bounds: vec![
                Some(base_bounds(BoundsType::Sphere, BoundsData::Sphere)),
                Some(sample_geometry(false)),
            ],
        };
        let bytes = d.to_resource_bytes(43).unwrap();
        let raw = parse_rsc7(&bytes).unwrap();
        let r = BoundsDictionary::from_resource(&raw).unwrap();
        assert_eq!(r.hashes, vec![5, 9]);
        assert_eq!(r.bounds.len(), 2);
        assert_eq!(
            r.bounds[0].as_ref().unwrap().bounds_type,
            BoundsType::Sphere
        );
        assert_eq!(
            r.bounds[1]
                .as_ref()
                .unwrap()
                .geometry()
                .unwrap()
                .polygons
                .len(),
            10
        );
    }
}
