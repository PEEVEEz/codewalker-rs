//! Writing YNV files (the `Write` / `GetReferences` side of CodeWalker's `Nav.cs` plus
//! `YnvFile.BuildStructs` and `YnvFile.Save`).

use std::collections::HashMap;

use cw_core::glam::{Vec3, Vec4};
use cw_core::{Error, Result};
use cw_resource::builder::{BlockId, BlockWriter, ResWrite, ResourceBuilder, Segment, build_rsc7};

use crate::ynv::{
    NavMesh, NavMeshAabb, NavMeshEdge, NavMeshEdgePart, NavMeshFlags, NavMeshList, NavMeshPoint,
    NavMeshPoly, NavMeshPortal, NavMeshSector, NavMeshSectorData, NavMeshUintArray, NavMeshVertex,
    YnvFile,
};

/// Resource version of `.ynv` files.
pub const YNV_VERSION: u32 = 2;

/// `NavMeshList<NavMeshVertex>` vtable value used for lists CodeWalker creates itself.
const VFT_VERTICES: u32 = 1080158456;
/// `NavMeshList<ushort>` (indices) vtable value.
const VFT_INDICES: u32 = 1080158424;
/// `NavMeshList<NavMeshEdge>` vtable value.
const VFT_EDGES: u32 = 1080158440;
/// `NavMeshList<NavMeshPoly>` vtable value.
const VFT_POLYS: u32 = 1080158408;

/// Maximum bytes per list part (`NavMeshList.RebuildList`).
const MAX_PART_BYTES: usize = 0x4000;

const SIZE_VERTEX: usize = 6;
const SIZE_INDEX: usize = 2;
const SIZE_EDGE: usize = 8;
const SIZE_POLY: usize = 48;
const SIZE_PORTAL: u32 = 28;
const SIZE_SECTOR: u32 = 96;
const SIZE_SECTOR_DATA: u32 = 32;

impl ResWrite for NavMeshAabb {
    /// 12 bytes: min/max X, Y, Z as `i16`.
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.i16(self.min_x);
        w.i16(self.max_x);
        w.i16(self.min_y);
        w.i16(self.max_y);
        w.i16(self.min_z);
        w.i16(self.max_z);
        Ok(())
    }
}

impl ResWrite for NavMeshVertex {
    /// 6 bytes.
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.u16(self.x);
        w.u16(self.y);
        w.u16(self.z);
        Ok(())
    }
}

impl ResWrite for NavMeshEdge {
    /// 8 bytes.
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.u32(self.poly1.0);
        w.u32(self.poly2.0);
        Ok(())
    }
}

impl ResWrite for NavMeshPoly {
    /// 48 bytes.
    fn write(&self, w: &mut BlockWriter, b: &mut ResourceBuilder) -> Result<()> {
        w.u16(self.poly_flags0);
        w.u16(self.index_flags);
        w.u16(self.index_id);
        w.u16(self.area_id);
        w.u32(self.unused_08h);
        w.u32(self.unused_0ch);
        w.u32(self.unused_10h);
        w.u32(self.unused_14h);
        self.cell_aabb.write(w, b)?;
        w.u32(self.poly_flags1);
        w.u32(self.poly_flags2);
        w.u32(self.part_flags);
        Ok(())
    }
}

impl ResWrite for NavMeshPoint {
    /// 8 bytes.
    fn write(&self, w: &mut BlockWriter, _b: &mut ResourceBuilder) -> Result<()> {
        w.u16(self.x);
        w.u16(self.y);
        w.u16(self.z);
        w.u8(self.angle);
        w.u8(self.ty);
        Ok(())
    }
}

impl ResWrite for NavMeshPortal {
    /// 28 bytes.
    fn write(&self, w: &mut BlockWriter, b: &mut ResourceBuilder) -> Result<()> {
        w.u8(self.ty);
        w.u8(self.angle);
        w.u16(self.flags_unk);
        self.position_from.write(w, b)?;
        self.position_to.write(w, b)?;
        w.u16(self.poly_id_from1);
        w.u16(self.poly_id_from2);
        w.u16(self.poly_id_to1);
        w.u16(self.poly_id_to2);
        w.u32(self.area_flags);
        Ok(())
    }
}

/// Add a `NavMeshList<T>` (header, part array, one block per part, offsets) the way
/// `NavMeshList.RebuildList` splits it: parts of at most 16384 bytes. `meta` is
/// `(vft, unknown_04h, unknown_0ch)`.
fn add_nav_list<T: ResWrite>(
    b: &mut ResourceBuilder,
    meta: (u32, u32, u32),
    items: &[T],
    item_size: usize,
) -> Result<BlockId> {
    let header = b.reserve(Segment::System);
    let per = (MAX_PART_BYTES / item_size).max(1);
    let chunks: Vec<&[T]> = items.chunks(per).collect();
    let parts = (!chunks.is_empty()).then(|| b.reserve(Segment::System));
    let mut item_blocks = Vec::with_capacity(chunks.len());
    for c in &chunks {
        item_blocks.push(b.add_array(c)?);
    }
    let offsets: Vec<u32> = (0..chunks.len()).map(|i| (i * per) as u32).collect();
    let offsets_id = b.add_u32s(&offsets);
    if let Some(p) = parts {
        let mut w = BlockWriter::with_capacity(chunks.len() * 16);
        for (c, id) in chunks.iter().zip(&item_blocks) {
            w.ptr(*id);
            w.u32(c.len() as u32);
            w.u32(0);
        }
        b.fill(p, w);
    }
    let mut w = BlockWriter::with_capacity(48);
    w.u32(meta.0);
    w.u32(meta.1);
    w.u32(items.len() as u32);
    w.u32(meta.2);
    w.ptr(parts);
    w.ptr(offsets_id);
    w.u32(chunks.len() as u32);
    w.u32(0);
    w.u32(0);
    w.u32(0);
    w.expect_len(48, "NavMeshList")?;
    b.fill(header, w);
    Ok(header)
}

fn add_sector_data(b: &mut ResourceBuilder, d: &NavMeshSectorData) -> Result<BlockId> {
    let id = b.reserve(Segment::System);
    let polys = b.add_u16s(&d.poly_ids);
    let points = b.add_array(&d.points)?;
    let mut w = BlockWriter::with_capacity(32);
    w.u32(d.points_start_id);
    w.u32(d.unused_04h);
    w.ptr(polys);
    w.ptr(points);
    w.u16(d.poly_ids.len() as u16);
    w.u16(d.points.len() as u16);
    w.u32(d.unused_1ch);
    w.expect_len(32, "NavMeshSectorData")?;
    b.fill(id, w);
    Ok(id)
}

fn add_sector(b: &mut ResourceBuilder, s: &NavMeshSector) -> Result<BlockId> {
    let id = b.reserve(Segment::System);
    let data = match &s.data {
        Some(d) => Some(add_sector_data(b, d)?),
        None => None,
    };
    let mut subs: [Option<BlockId>; 4] = [None; 4];
    for (i, st) in s.sub_trees.iter().enumerate() {
        if let Some(st) = st {
            subs[i] = Some(add_sector(b, st)?);
        }
    }
    let mut w = BlockWriter::with_capacity(96);
    w.vec4(s.aabb_min);
    w.vec4(s.aabb_max);
    s.cell_aabb.write(&mut w, b)?;
    w.ptr(data);
    for sub in subs {
        w.ptr(sub);
    }
    w.u32(s.unused_54h);
    w.u32(s.unused_58h);
    w.u32(s.unused_5ch);
    w.expect_len(96, "NavMeshSector")?;
    b.fill(id, w);
    Ok(id)
}

/// All points of a sector tree in the traversal order of `YnvFile.InitFromNav`.
fn collect_points(root: &NavMeshSector) -> Vec<NavMeshPoint> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(s) = stack.pop() {
        if let Some(d) = &s.data {
            out.extend_from_slice(&d.points);
        }
        stack.extend(s.sub_trees.iter().flatten().map(|b| &**b));
    }
    out
}

fn sector_bytes(s: &NavMeshSector) -> u32 {
    let mut n = SIZE_SECTOR;
    if let Some(d) = &s.data {
        n += SIZE_SECTOR_DATA + d.poly_ids.len() as u32 * 2 + d.points.len() as u32 * 8;
    }
    n
}

impl NavMesh {
    /// `NavMesh.UpdateCounts`: recompute the vertex / index / polygon / portal / point counts and
    /// the total byte count from the lists and the sector tree.
    pub fn update_counts(&mut self) {
        let n = |c: Option<usize>| c.unwrap_or(0) as u32;
        self.edges_indices_count = n(self.indices.as_ref().map(|l| l.items.len()));
        self.vertices_count = n(self.vertices.as_ref().map(|l| l.items.len()));
        self.polys_count = n(self.polys.as_ref().map(|l| l.items.len()));
        self.portals_count = self.portals.len() as u32;
        self.portal_links_count = self.portal_links.len() as u32;

        let mut total = 0u32;
        let mut points = 0u32;
        let mut stack: Vec<&NavMeshSector> = Vec::new();
        if let Some(s) = &self.sector_tree {
            stack.push(s);
        }
        while let Some(s) = stack.pop() {
            total += sector_bytes(s);
            points += s.point_count() as u32;
            stack.extend(s.sub_trees.iter().flatten().map(|b| &**b));
        }
        total += self.vertices_count * SIZE_VERTEX as u32;
        total += self.edges_indices_count * SIZE_INDEX as u32;
        total += n(self.edges.as_ref().map(|l| l.items.len())) * SIZE_EDGE as u32;
        total += self.polys_count * SIZE_POLY as u32;
        total += self.portals_count * SIZE_PORTAL;
        self.total_bytes = total;
        self.points_count = points;
    }

    /// Add the navmesh (368 byte root block with lists, sector tree, portals and portal links)
    /// to the builder (`NavMesh.Write` + `GetReferences`). The counts in the header are
    /// recomputed like C# does ([`Self::update_counts`]); list parts are rebuilt with at most
    /// 16384 bytes each.
    pub fn write_block(&self, b: &mut ResourceBuilder) -> Result<BlockId> {
        let mut nav = self.clone();
        nav.update_counts();

        let root = b.reserve(Segment::System);
        b.pages_info();

        let verts = match &nav.vertices {
            Some(l) => Some(add_nav_list(
                b,
                list_meta(Some(l), VFT_VERTICES),
                &l.items,
                SIZE_VERTEX,
            )?),
            None => None,
        };
        let inds = match &nav.indices {
            Some(l) => Some(add_nav_list(
                b,
                list_meta(Some(l), VFT_INDICES),
                &l.items,
                SIZE_INDEX,
            )?),
            None => None,
        };
        let edges = match &nav.edges {
            Some(l) => Some(add_nav_list(
                b,
                list_meta(Some(l), VFT_EDGES),
                &l.items,
                SIZE_EDGE,
            )?),
            None => None,
        };
        let polys = match &nav.polys {
            Some(l) => Some(add_nav_list(
                b,
                list_meta(Some(l), VFT_POLYS),
                &l.items,
                SIZE_POLY,
            )?),
            None => None,
        };
        let sector = match &nav.sector_tree {
            Some(s) => Some(add_sector(b, s)?),
            None => None,
        };
        let portals = b.add_array(&nav.portals)?;
        let links = b.add_u16s(&nav.portal_links);

        let mut w = BlockWriter::with_capacity(368);
        w.file_base(b, &nav.base);
        w.u32(nav.content_flags.0);
        w.u32(nav.version_unk1);
        w.u32(nav.unused_018h);
        w.u32(nav.unused_01ch);
        w.mat4(&nav.transform);
        w.vec3(nav.aabb_size);
        w.u32(nav.aabb_unk);
        w.ptr(verts);
        w.u32(nav.unused_078h);
        w.u32(nav.unused_07ch);
        w.ptr(inds);
        w.ptr(edges);
        w.u32(nav.edges_indices_count);
        w.u32(nav.adj_area_ids.count);
        for v in nav.adj_area_ids.raw {
            w.u32(v);
        }
        w.ptr(polys);
        w.ptr(sector);
        w.ptr(portals);
        w.ptr(links);
        w.u32(nav.vertices_count);
        w.u32(nav.polys_count);
        w.u32(nav.area_id);
        w.u32(nav.total_bytes);
        w.u32(nav.points_count);
        w.u32(nav.portals_count);
        w.u32(nav.portal_links_count);
        w.u32(nav.unused_154h);
        w.u32(nav.unused_158h);
        w.u32(nav.unused_15ch);
        w.u32(nav.version_unk2);
        w.u32(nav.unused_164h);
        w.u32(nav.unused_168h);
        w.u32(nav.unused_16ch);
        w.expect_len(368, "NavMesh")?;
        b.fill(root, w);
        Ok(root)
    }
}

/// `Math.Round` (banker's rounding) of a normalised coordinate to the 16 bit grid.
fn round_u16(v: f32) -> u16 {
    v.round_ties_even() as u16
}

/// `NavMeshVertex.Create` (no clamping).
fn quantize(v: Vec3) -> NavMeshVertex {
    const M: f32 = u16::MAX as f32;
    NavMeshVertex {
        x: round_u16(v.x * M),
        y: round_u16(v.y * M),
        z: round_u16(v.z * M),
    }
}

fn inverse(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { 1.0 / v }
}

/// Set the area index bits of an edge part (`NavMeshEdgePart.AreaIDInd`).
fn set_area_ind(p: &mut NavMeshEdgePart, ind: u32) {
    p.0 = (p.0 & 0xFFFF_FFE0) | (ind & 0x1F);
}

fn ensure_area(id: u32, dict: &mut HashMap<u32, u32>, list: &mut Vec<u32>) -> u32 {
    *dict.entry(id).or_insert_with(|| {
        list.push(id);
        (list.len() - 1) as u32
    })
}

fn box_overlaps(a: &NavMeshAabb, b: &NavMeshAabb) -> bool {
    a.max_x >= b.min_x && a.min_x <= b.max_x && a.max_y >= b.min_y && a.min_y <= b.max_y
}

fn vec3_bits(v: Vec3) -> [u32; 3] {
    [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()]
}

fn set_sector_aabbs(s: &mut NavMeshSector, min: Vec3, max: Vec3) {
    s.aabb_min = Vec4::new(min.x, min.y, min.z, f32::NAN);
    s.aabb_max = Vec4::new(max.x, max.y, max.z, f32::NAN);
    s.cell_aabb = NavMeshAabb::from_min_max(min, max);
}

struct SectorBuild<'a> {
    file: &'a YnvFile,
    polys: &'a [NavMeshPoly],
    point_raws: &'a [NavMeshPoint],
    pointindex: u32,
    pointflags: Vec<bool>,
}

impl SectorBuild<'_> {
    /// `YnvFile.BuildSectorTree`.
    fn build(&mut self, node: &mut NavMeshSector, depth: i32) {
        let min = node.aabb_min.truncate();
        let max = node.aabb_max.truncate();
        let cen = (min + max) * 0.5;
        if depth <= 0 {
            let mut data = NavMeshSectorData {
                points_start_id: self.pointindex,
                ..Default::default()
            };
            for (i, p) in self.polys.iter().enumerate() {
                if box_overlaps(&p.cell_aabb, &node.cell_aabb) {
                    data.poly_ids.push(i as u16);
                }
            }
            let mut points = Vec::new();
            for (i, pt) in self.file.points.iter().enumerate() {
                let p = pt.position;
                let inside = p.x >= min.x && p.x <= max.x && p.y >= min.y && p.y <= max.y;
                if inside && !self.pointflags[i] {
                    points.push(self.point_raws[i]);
                    self.pointflags[i] = true;
                }
            }
            if !points.is_empty() {
                data.points_count = points.len() as u16;
                self.pointindex += points.len() as u32;
                data.points = points;
            }
            node.data = Some(data);
        } else {
            let cdepth = depth - 1;
            let mut subs: [NavMeshSector; 4] = Default::default();
            // clockwise from +XY; the Z values are arranged like this in the game files
            set_sector_aabbs(&mut subs[0], Vec3::new(cen.x, cen.y, cen.z), max);
            set_sector_aabbs(
                &mut subs[1],
                Vec3::new(cen.x, min.y, 0.0),
                Vec3::new(max.x, cen.y, 0.0),
            );
            set_sector_aabbs(&mut subs[2], min, cen);
            set_sector_aabbs(
                &mut subs[3],
                Vec3::new(min.x, cen.y, 0.0),
                Vec3::new(cen.x, max.y, 0.0),
            );
            for (i, mut s) in subs.into_iter().enumerate() {
                self.build(&mut s, cdepth);
                node.sub_trees[i] = Some(Box::new(s));
            }
        }
    }
}

impl YnvFile {
    /// `YnvFile.BuildStructs`: rebuild the vertex, index, edge and polygon lists, the portals,
    /// the portal links, the adjacent area table and the sector tree of a new [`NavMesh`] from the
    /// high-level polygons, portals and points. Vertices are de-duplicated by position.
    /// Positions that still equal the decoded raw value keep their raw value, so unmodified data
    /// is not re-quantised.
    pub fn build_nav(&self) -> Result<NavMesh> {
        let mut nav = self.nav.clone();
        let orig = self
            .nav
            .sector_tree
            .as_ref()
            .ok_or_else(|| Error::invalid("navmesh has no sector tree"))?;
        let (omin, omax) = (orig.aabb_min.truncate(), orig.aabb_max.truncate());
        let posoffset = omin;
        let size = nav.aabb_size;
        let inv = Vec3::new(inverse(size.x), inverse(size.y), inverse(size.z));
        let decode = |v: NavMeshVertex| posoffset + v.to_vec3() * size;
        let raw_verts: &[NavMeshVertex] = self
            .nav
            .vertices
            .as_ref()
            .map(|l| l.items.as_slice())
            .unwrap_or(&[]);

        let raw_inds: &[u16] = self
            .nav
            .indices
            .as_ref()
            .map(|l| l.items.as_slice())
            .unwrap_or(&[]);
        // the original vertex table is kept in order; unused entries are dropped afterwards
        let mut vertlist: Vec<NavMeshVertex> = raw_verts.to_vec();
        let mut indslist: Vec<u16> = Vec::new();
        let mut edgelist: Vec<NavMeshEdge> = Vec::new();
        let mut polylist: Vec<NavMeshPoly> = Vec::with_capacity(self.polys.len());
        let mut portallinks: Vec<u16> = Vec::new();
        let mut vertdict: HashMap<[u32; 3], u16> = HashMap::new();
        let mut areadict: HashMap<u32, u32> = HashMap::new();
        let mut arealist: Vec<u32> = Vec::new();
        let areaid = nav.area_id;
        // keep the original table (its order and length); only a new file gets the standard
        // neighbour table
        let orig_areas = self.nav.adj_area_ids.values();
        if orig_areas.is_empty() {
            for a in [
                areaid,
                0x3FFF,
                areaid.wrapping_sub(100),
                areaid.wrapping_sub(1),
                areaid.wrapping_add(1),
                areaid.wrapping_add(100),
            ] {
                ensure_area(a, &mut areadict, &mut arealist);
            }
        } else {
            for a in orig_areas {
                ensure_area(a, &mut areadict, &mut arealist);
            }
        }

        for (pi, poly) in self.polys.iter().enumerate() {
            let mut raw = poly.raw;
            let vc = poly.vertices.len();
            raw.index_id = indslist.len() as u16;
            for (n, &v) in poly.vertices.iter().enumerate() {
                // an unchanged vertex keeps its original raw entry (and its original identity)
                let orig = poly
                    .indices
                    .get(n)
                    .and_then(|&oi| raw_verts.get(oi as usize).map(|&r| (oi, r)))
                    .filter(|&(_, r)| decode(r) == v);
                let ind = match orig {
                    // an unchanged vertex keeps its slot in the original table
                    Some((oi, _)) => oi,
                    None => {
                        let key = vec3_bits(v);
                        match vertdict.get(&key) {
                            Some(&i) => i,
                            None => {
                                let i = vertlist.len() as u16;
                                vertdict.insert(key, i);
                                vertlist.push(quantize(
                                    ((v - posoffset) * inv).clamp(Vec3::ZERO, Vec3::ONE),
                                ));
                                i
                            }
                        }
                    }
                };
                indslist.push(ind);

                let edge = match poly.edges.get(n) {
                    Some(e) => {
                        let mut raw_e = e.raw;
                        set_area_ind(
                            &mut raw_e.poly1,
                            ensure_area(e.area_id1, &mut areadict, &mut arealist),
                        );
                        set_area_ind(
                            &mut raw_e.poly2,
                            ensure_area(e.area_id2, &mut areadict, &mut arealist),
                        );
                        raw_e
                    }
                    None => {
                        let ai = ensure_area(0x3FFF, &mut areadict, &mut arealist);
                        let part = NavMeshEdgePart((0x3FFF << 5) | (ai & 0x1F));
                        NavMeshEdge {
                            poly1: part,
                            poly2: part,
                        }
                    }
                };
                edgelist.push(edge);
            }
            raw.index_flags = (raw.index_flags & 31) | (((vc as u16) & 0x7FF) << 5);
            let plc = poly.portal_links.len() as u32;
            // the game leaves the start index of a polygon without portal links untouched
            if plc > 0 {
                raw.part_flags =
                    (raw.part_flags & 0x7FFF) | (((portallinks.len() as u32) & 0x1FFFF) << 15);
            }
            raw.part_flags = (raw.part_flags & 0xFFFF_8FFF) | ((plc & 7) << 12);
            portallinks.extend_from_slice(&poly.portal_links);
            // CalculateAABB; a polygon whose geometry is unchanged keeps its original bounds
            // (the game's files round them differently than CodeWalker's floor / ceil).
            let orig_bounds = self
                .nav
                .polys
                .as_ref()
                .and_then(|l| l.items.get(pi))
                .filter(|op| {
                    let start = op.index_id as usize;
                    let n = op.index_count();
                    n == poly.vertices.len()
                        && raw_inds.get(start..start + n).is_some_and(|ix| {
                            ix.iter().zip(&poly.vertices).all(|(&i, &v)| {
                                raw_verts.get(i as usize).is_some_and(|&r| decode(r) == v)
                            })
                        })
                })
                .map(|op| op.cell_aabb);
            raw.cell_aabb = match orig_bounds {
                Some(b) => b,
                None => {
                    let (mut min, mut max) = (Vec3::ZERO, Vec3::ZERO);
                    if let Some((&first, rest)) = poly.vertices.split_first() {
                        min = first;
                        max = first;
                        for &v in rest {
                            min = min.min(v);
                            max = max.max(v);
                        }
                    }
                    NavMeshAabb::from_min_max(min, max)
                }
            };
            polylist.push(raw);
        }

        // drop the vertices no polygon uses any more (stable, so an unchanged mesh keeps its table)
        {
            let mut used = vec![false; vertlist.len()];
            for &i in &indslist {
                if let Some(u) = used.get_mut(i as usize) {
                    *u = true;
                }
            }
            if used.iter().any(|u| !u) {
                let mut remap = vec![0u16; vertlist.len()];
                let mut kept = Vec::with_capacity(vertlist.len());
                for (i, v) in vertlist.iter().enumerate() {
                    if used[i] {
                        remap[i] = kept.len() as u16;
                        kept.push(*v);
                    }
                }
                for i in &mut indslist {
                    *i = remap[*i as usize];
                }
                vertlist = kept;
            }
        }

        // portals
        let mut portallist = Vec::with_capacity(self.portals.len());
        for p in &self.portals {
            let mut raw = p.raw;
            let q = |pos: Vec3, orig: NavMeshVertex| {
                if decode(orig) == pos {
                    orig
                } else {
                    quantize((pos - posoffset) * inv)
                }
            };
            raw.position_from = q(p.position_from, p.raw.position_from);
            raw.position_to = q(p.position_to, p.raw.position_to);
            portallist.push(raw);
        }

        // points are built into the sector tree
        let mut point_raws = Vec::with_capacity(self.points.len());
        for p in &self.points {
            let mut raw = p.raw;
            let orig = NavMeshVertex {
                x: raw.x,
                y: raw.y,
                z: raw.z,
            };
            if decode(orig) != p.position {
                let q = quantize((p.position - posoffset) * inv);
                raw.x = q.x;
                raw.y = q.y;
                raw.z = q.z;
            }
            point_raws.push(raw);
        }

        // part ids follow the part of the polygon list
        let per_part = (MAX_PART_BYTES / SIZE_POLY).max(1);
        for (i, p) in polylist.iter_mut().enumerate() {
            let part = (i / per_part) as u32;
            p.part_flags = (p.part_flags & 0xFFFF_F00F) | ((part & 0xFF) << 4);
        }

        let old = &self.nav;
        let (vv, v4, vc) = list_meta(old.vertices.as_ref(), VFT_VERTICES);
        nav.vertices = Some(rebuilt_list(vv, v4, vc, vertlist, SIZE_VERTEX));
        let (iv, i4, ic) = list_meta(old.indices.as_ref(), VFT_INDICES);
        nav.indices = Some(rebuilt_list(iv, i4, ic, indslist, SIZE_INDEX));
        let (ev, e4, ec) = list_meta(old.edges.as_ref(), VFT_EDGES);
        nav.edges = Some(rebuilt_list(ev, e4, ec, edgelist, SIZE_EDGE));
        let (pv, p4, pc) = list_meta(old.polys.as_ref(), VFT_POLYS);
        nav.polys = Some(rebuilt_list(pv, p4, pc, polylist, SIZE_POLY));

        nav.portals = portallist;
        nav.portal_links = portallinks;
        let mut adj = NavMeshUintArray {
            count: arealist.len() as u32,
            raw: [0; 32],
        };
        for (d, s) in adj.raw.iter_mut().zip(&arealist) {
            *d = *s;
        }
        nav.adj_area_ids = adj;

        // sector tree: vehicle navmeshes have a single level, the others three
        let depth = if nav.content_flags.has(NavMeshFlags::VEHICLE) {
            0
        } else {
            2
        };
        let polys: &[NavMeshPoly] = nav
            .polys
            .as_ref()
            .map(|l| l.items.as_slice())
            .unwrap_or(&[]);
        // The game's own files do not always have the complete tree CodeWalker generates, so the
        // original tree is kept while the polygon bounds and the points are unchanged.
        let unchanged = self.nav.polys.as_ref().is_some_and(|op| {
            op.items.len() == polys.len()
                && op
                    .items
                    .iter()
                    .zip(polys)
                    .all(|(a, b)| a.cell_aabb == b.cell_aabb)
        }) && collect_points(orig) == point_raws;
        if unchanged {
            nav.sector_tree = self.nav.sector_tree.clone();
        } else {
            let mut root = NavMeshSector::default();
            set_sector_aabbs(&mut root, omin, omax);
            let mut sb = SectorBuild {
                file: self,
                polys,
                point_raws: &point_raws,
                pointindex: 0,
                pointflags: vec![false; self.points.len()],
            };
            sb.build(&mut root, depth);
            nav.sector_tree = Some(root);
        }
        nav.update_counts();
        Ok(nav)
    }

    /// `YnvFile.BuildStructs` applied to this file: rebuild [`Self::nav`] and refresh all
    /// high-level lists from it (as if the saved file was loaded again).
    pub fn build_structs(&mut self) -> Result<()> {
        let nav = self.build_nav()?;
        *self = YnvFile::from_nav(nav);
        Ok(())
    }

    /// `YnvFile.Save`: rebuild the structures from the high-level polygons / portals / points
    /// and build the complete RSC7 file (version 2).
    pub fn to_resource_bytes(&self) -> Result<Vec<u8>> {
        let nav = self.build_nav()?;
        let mut b = ResourceBuilder::new();
        let root = nav.write_block(&mut b)?;
        build_rsc7(b, root, YNV_VERSION)
    }
}

/// `(vft, unknown_04h, unknown_0ch)` of an existing list, or the defaults for a new one.
fn list_meta<T>(l: Option<&NavMeshList<T>>, vft: u32) -> (u32, u32, u32) {
    l.map(|l| (l.vft, l.unknown_04h, l.unknown_0ch))
        .unwrap_or((vft, 0, 0))
}

/// A list with its items; the parts are generated while writing.
fn rebuilt_list<T>(
    vft: u32,
    unknown_04h: u32,
    unknown_0ch: u32,
    items: Vec<T>,
    item_size: usize,
) -> NavMeshList<T> {
    let per = (MAX_PART_BYTES / item_size).max(1);
    let parts = items.len().div_ceil(per);
    NavMeshList {
        vft,
        unknown_04h,
        item_count: items.len() as u32,
        unknown_0ch,
        list_parts_pointer: 0,
        list_offsets_pointer: 0,
        list_parts_count: parts as u32,
        list_offsets: (0..parts).map(|i| (i * per) as u32).collect(),
        items,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ynv::{YnvEdge, YnvPoint, YnvPoly, YnvPortal};
    use cw_resource::builder::parse_rsc7;

    fn edge(a1: u32, p1: u32, a2: u32, p2: u32) -> YnvEdge {
        YnvEdge {
            raw: NavMeshEdge {
                poly1: NavMeshEdgePart(p1 << 5),
                poly2: NavMeshEdgePart(p2 << 5),
            },
            area_id1: a1,
            area_id2: a2,
        }
    }

    fn poly(verts: &[Vec3], edges: Vec<YnvEdge>, flags1: u32) -> YnvPoly {
        YnvPoly {
            raw: NavMeshPoly {
                poly_flags0: 4,
                poly_flags1: flags1,
                area_id: 1234,
                ..Default::default()
            },
            vertices: verts.to_vec(),
            indices: vec![0; verts.len()],
            edges,
            portal_links: Vec::new(),
            ..Default::default()
        }
    }

    /// Two polygons (quad + triangle sharing an edge), one portal and two points.
    pub(crate) fn sample_file(vehicle: bool) -> YnvFile {
        let mut nav = NavMesh::default();
        nav.base.unknown = 1;
        nav.content_flags = NavMeshFlags(
            NavMeshFlags::POLYGONS
                | NavMeshFlags::PORTALS
                | if vehicle {
                    NavMeshFlags::VEHICLE
                } else {
                    NavMeshFlags::UNKNOWN8
                },
        );
        nav.version_unk1 = 0x00010011;
        nav.version_unk2 = if vehicle { 0 } else { 0x85CB3561 };
        nav.transform = cw_core::glam::Mat4::IDENTITY;
        nav.aabb_size = Vec3::new(10.0, 20.0, 30.0);
        nav.aabb_unk = 0x7F80_0001;
        nav.area_id = 1234;
        let mut s = NavMeshSector::default();
        set_sector_aabbs(
            &mut s,
            Vec3::new(100.0, 200.0, 0.0),
            Vec3::new(110.0, 220.0, 30.0),
        );
        nav.sector_tree = Some(s);
        let a = Vec3::new(100.0, 200.0, 0.0);
        let b = Vec3::new(110.0, 200.0, 0.0);
        let c = Vec3::new(110.0, 220.0, 0.0);
        let d = Vec3::new(100.0, 220.0, 0.0);
        let e = Vec3::new(110.0, 200.0, 30.0);
        let mut f = YnvFile {
            nav,
            ..Default::default()
        };
        let mut p0 = poly(
            &[a, b, c, d],
            vec![
                edge(1234, 0x3FFF, 0x3FFF, 0x3FFF),
                edge(1235, 3, 1234, 1),
                edge(1234, 0x3FFF, 0x3FFF, 0x3FFF),
                edge(1234, 0x3FFF, 0x3FFF, 0x3FFF),
            ],
            1024,
        );
        p0.portal_links = vec![7, 9];
        let p1 = poly(
            &[c, d, e],
            vec![
                edge(1234, 0, 1234, 0x3FFF),
                edge(1234, 0x3FFF, 1234, 0x3FFF),
                edge(1234, 0x3FFF, 1234, 0x3FFF),
            ],
            512,
        );
        f.polys = vec![p0, p1];
        for (i, p) in f.polys.iter_mut().enumerate() {
            p.index = i;
        }
        f.portals = vec![YnvPortal {
            raw: NavMeshPortal {
                ty: 2,
                angle: 17,
                poly_id_from1: 0,
                poly_id_from2: 0,
                poly_id_to1: 1,
                poly_id_to2: 1,
                area_flags: 1234 | (1234 << 14),
                ..Default::default()
            },
            index: 0,
            position_from: a,
            position_to: b,
        }];
        f.points = vec![
            YnvPoint {
                raw: NavMeshPoint {
                    ty: 128,
                    angle: 9,
                    ..Default::default()
                },
                index: 0,
                position: Vec3::new(101.0, 201.0, 3.0),
            },
            YnvPoint {
                raw: NavMeshPoint {
                    ty: 1,
                    angle: 200,
                    ..Default::default()
                },
                index: 1,
                position: Vec3::new(109.0, 219.0, 3.0),
            },
        ];
        f
    }

    #[test]
    fn ynv_roundtrip_non_vehicle() {
        let f = sample_file(false);
        let bytes = f.to_resource_bytes().unwrap();
        let raw = parse_rsc7(&bytes).unwrap();
        assert_eq!(raw.version, 2);
        let g = YnvFile::from_resource(&raw).unwrap();
        // 5 distinct vertices, 7 indices
        assert_eq!(g.vertices.len(), 5);
        assert_eq!(g.indices, vec![0, 1, 2, 3, 2, 3, 4]);
        assert_eq!(g.polys.len(), 2);
        assert_eq!(g.polys[0].vertices, f.polys[0].vertices);
        assert_eq!(g.polys[1].vertices, f.polys[1].vertices);
        assert_eq!(g.polys[0].raw.index_count(), 4);
        assert_eq!(g.polys[1].raw.index_id, 4);
        assert_eq!(g.polys[0].portal_links, vec![7, 9]);
        assert_eq!(g.polys[0].raw.portal_link_count(), 2);
        assert_eq!(g.polys[1].raw.portal_link_count(), 0);
        assert_eq!(g.polys[0].raw.poly_flags1, 1024);
        // edge area ids survive the area table: own area first, then 0x3FFF
        assert_eq!(g.polys[0].edges[1].area_id1, 1235);
        assert_eq!(g.polys[0].edges[1].area_id2, 1234);
        assert_eq!(g.polys[0].edges[1].poly_id1(), 3);
        assert_eq!(g.nav.adj_area_ids.values()[..3], [1234, 0x3FFF, 1134]);
        assert_eq!(g.portals.len(), 1);
        assert_eq!(g.portals[0].position_to, Vec3::new(110.0, 200.0, 0.0));
        assert_eq!(g.portals[0].raw.angle, 17);
        // three level sector tree
        let mut sectors = 0;
        let mut stack = vec![g.nav.sector_tree.as_ref().unwrap()];
        while let Some(s) = stack.pop() {
            sectors += 1;
            stack.extend(s.sub_trees.iter().flatten().map(|b| &**b));
        }
        assert_eq!(sectors, 21);
        assert_eq!(g.points.len(), 2);
        assert_eq!(g.nav.points_count, 2);
        assert_eq!(g.nav.vertices_count, 5);
        assert_eq!(g.nav.polys_count, 2);
        assert_eq!(g.nav.edges_indices_count, 7);
        assert_eq!(g.nav.portals_count, 1);
        assert_eq!(g.nav.portal_links_count, 2);
        assert!(g.nav.total_bytes > 0);
        // everything stable when written again
        let bytes2 = g.to_resource_bytes().unwrap();
        assert_eq!(bytes, bytes2);
    }

    #[test]
    fn ynv_vehicle_has_single_sector() {
        let f = sample_file(true);
        let g =
            YnvFile::from_resource(&parse_rsc7(&f.to_resource_bytes().unwrap()).unwrap()).unwrap();
        let s = g.nav.sector_tree.as_ref().unwrap();
        assert!(s.sub_trees.iter().all(Option::is_none));
        let d = s.data.as_ref().unwrap();
        assert_eq!(d.poly_ids, vec![0, 1]);
        assert_eq!(d.points.len(), 2);
        assert_eq!(g.nav.version_unk2, 0);
    }

    #[test]
    fn large_lists_are_split_into_parts() {
        let mut f = sample_file(true);
        // 400 triangles: more than 341 polygons per 16 KiB part
        let tri = f.polys[1].clone();
        f.polys = (0..400)
            .map(|i| {
                let mut p = tri.clone();
                p.index = i;
                p.vertices[2].z += i as f32 * 0.01;
                p
            })
            .collect();
        let bytes = f.to_resource_bytes().unwrap();
        let g = YnvFile::from_resource(&parse_rsc7(&bytes).unwrap()).unwrap();
        let polys = g.nav.polys.as_ref().unwrap();
        assert_eq!(polys.list_parts_count, 2);
        assert_eq!(polys.list_offsets, vec![0, 341]);
        assert_eq!(polys.items.len(), 400);
        assert_eq!(g.polys[399].raw.part_id(), 1);
        assert_eq!(g.polys[340].raw.part_id(), 0);
    }
}
