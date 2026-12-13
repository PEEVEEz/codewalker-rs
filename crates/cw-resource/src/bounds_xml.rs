//! Collision bounds XML (`YbnXml` / `XmlYbn` and the `WriteXml` / `ReadXml` methods of `Bounds`
//! and its subclasses, `BoundPolygon*` and `BoundMaterial_s`).
//!
//! Importing runs the same post-processing as CodeWalker's `ReadXml` (`BuildMaterials`,
//! `CalculateQuantum`, `UpdateEdgeIndices`, `UpdateTriangleAreas`, `CalculateVertsShrunk`,
//! `CalculateOctants`, composite BVH / flags / transformations); BVH geometry bounds build their
//! BVH when they are written (see `bounds_write`).

use cw_core::error::ResultExt;
use cw_core::glam::{Mat4, Vec3};
use cw_core::{Error, RawResource, Result};

use crate::bounds::*;
use crate::bounds_build as bb;
use crate::bounds_build::BoundsWriteOptions;
use crate::bounds_write::new_bounds;
use crate::xml::{
    Node, XmlWriter, attr_f32, attr_i32, attr_u32, child, child_f32, child_string, child_u32,
    child_vec3, children, f32_str, flags_str, parse_doc, parse_f32, parse_flags, raw_f32s,
    raw_vec3s, vec3_str,
};

/// `EBoundMaterialFlags` member names.
pub const BOUND_MATERIAL_FLAG_NAMES: &[(u32, &str)] = &[
    (0, "NONE"),
    (1, "FLAG_STAIRS"),
    (1 << 1, "FLAG_NOT_CLIMBABLE"),
    (1 << 2, "FLAG_SEE_THROUGH"),
    (1 << 3, "FLAG_SHOOT_THROUGH"),
    (1 << 4, "FLAG_NOT_COVER"),
    (1 << 5, "FLAG_WALKABLE_PATH"),
    (1 << 6, "FLAG_NO_CAM_COLLISION"),
    (1 << 7, "FLAG_SHOOT_THROUGH_FX"),
    (1 << 8, "FLAG_NO_DECAL"),
    (1 << 9, "FLAG_NO_NAVMESH"),
    (1 << 10, "FLAG_NO_RAGDOLL"),
    (1 << 11, "FLAG_VEHICLE_WHEEL"),
    (1 << 12, "FLAG_NO_PTFX"),
    (1 << 13, "FLAG_TOO_STEEP_FOR_PLAYER"),
    (1 << 14, "FLAG_NO_NETWORK_SPAWN"),
    (1 << 15, "FLAG_NO_CAM_COLLISION_ALLOW_CLIPPING"),
];

/// `EBoundCompositeFlags` member names.
pub const BOUND_COMPOSITE_FLAG_NAMES: &[(u32, &str)] = &[
    (0, "NONE"),
    (1, "UNKNOWN"),
    (1 << 1, "MAP_WEAPON"),
    (1 << 2, "MAP_DYNAMIC"),
    (1 << 3, "MAP_ANIMAL"),
    (1 << 4, "MAP_COVER"),
    (1 << 5, "MAP_VEHICLE"),
    (1 << 6, "VEHICLE_NOT_BVH"),
    (1 << 7, "VEHICLE_BVH"),
    (1 << 8, "VEHICLE_BOX"),
    (1 << 9, "PED"),
    (1 << 10, "RAGDOLL"),
    (1 << 11, "ANIMAL"),
    (1 << 12, "ANIMAL_RAGDOLL"),
    (1 << 13, "OBJECT"),
    (1 << 14, "OBJECT_ENV_CLOTH"),
    (1 << 15, "PLANT"),
    (1 << 16, "PROJECTILE"),
    (1 << 17, "EXPLOSION"),
    (1 << 18, "PICKUP"),
    (1 << 19, "FOLIAGE"),
    (1 << 20, "FORKLIFT_FORKS"),
    (1 << 21, "TEST_WEAPON"),
    (1 << 22, "TEST_CAMERA"),
    (1 << 23, "TEST_AI"),
    (1 << 24, "TEST_SCRIPT"),
    (1 << 25, "TEST_VEHICLE_WHEEL"),
    (1 << 26, "GLASS"),
    (1 << 27, "MAP_RIVER"),
    (1 << 28, "SMOKE"),
    (1 << 29, "UNSMASHED"),
    (1 << 30, "MAP_STAIRS"),
    (1 << 31, "MAP_DEEP_SURFACE"),
];

/// `BoundsType.ToString()`.
pub fn bounds_type_name(t: BoundsType) -> &'static str {
    match t {
        BoundsType::Sphere => "Sphere",
        BoundsType::Capsule => "Capsule",
        BoundsType::Box => "Box",
        BoundsType::Geometry => "Geometry",
        BoundsType::GeometryBvh => "GeometryBVH",
        BoundsType::Composite => "Composite",
        BoundsType::Disc => "Disc",
        BoundsType::Cylinder => "Cylinder",
        BoundsType::Cloth => "Cloth",
    }
}

/// `Xml.GetEnumValue<BoundsType>`: `Ok(None)` for the `None` placeholder; a missing or unknown
/// name gives `Sphere` (the C# `default(BoundsType)`).
fn parse_bounds_type(s: &str) -> Option<BoundsType> {
    let t = s.trim();
    if t == "None" || t == "255" {
        return None;
    }
    Some(match t {
        "Capsule" | "1" => BoundsType::Capsule,
        "Box" | "3" => BoundsType::Box,
        "Geometry" | "4" => BoundsType::Geometry,
        "GeometryBVH" | "8" => BoundsType::GeometryBvh,
        "Composite" | "10" => BoundsType::Composite,
        "Disc" | "12" => BoundsType::Disc,
        "Cylinder" | "13" => BoundsType::Cylinder,
        "Cloth" | "15" => BoundsType::Cloth,
        _ => BoundsType::Sphere,
    })
}

/// Where a bound sits when it is written/read as XML (what C# derives from `Parent` / `Owner`).
#[derive(Clone, Copy, Debug, Default)]
pub struct BoundsXmlCtx {
    /// The bound is a child of a composite (`Parent != null`): `CompositeTransform` (and the
    /// composite flags) are written/read.
    pub is_child: bool,
    /// `OwnerIsFragment`: composite flags are not written/read.
    pub owner_is_fragment: bool,
}

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

fn write_material_xml(w: &mut XmlWriter, ind: usize, m: &BoundMaterial) {
    w.value(ind, "Type", m.material_type());
    w.value(ind, "ProceduralID", m.procedural_id());
    w.value(ind, "RoomID", m.room_id());
    w.value(ind, "PedDensity", m.ped_density());
    w.string(
        ind,
        "Flags",
        &flags_str(m.flags() as u32, BOUND_MATERIAL_FLAG_NAMES),
    );
    w.value(ind, "MaterialColourIndex", m.material_color_index());
    w.value(ind, "Unk", m.unk4());
}

fn write_polygon_xml(
    w: &mut XmlWriter,
    ind: usize,
    g: &BoundGeometry,
    index: usize,
    p: &BoundPolygon,
) {
    let m = g.material_index(index);
    let s = match p {
        BoundPolygon::Triangle(t) => format!(
            "Triangle m=\"{m}\" v1=\"{}\" v2=\"{}\" v3=\"{}\" f1=\"{}\" f2=\"{}\" f3=\"{}\"",
            t.vert_index(0),
            t.vert_index(1),
            t.vert_index(2),
            t.vert_flag(0) as u8,
            t.vert_flag(1) as u8,
            t.vert_flag(2) as u8
        ),
        BoundPolygon::Sphere(s) => format!(
            "Sphere m=\"{m}\" v=\"{}\" radius=\"{}\"",
            s.sphere_index,
            f32_str(s.sphere_radius)
        ),
        BoundPolygon::Capsule(c) => format!(
            "Capsule m=\"{m}\" v1=\"{}\" v2=\"{}\" radius=\"{}\"",
            c.capsule_index1,
            c.capsule_index2,
            f32_str(c.capsule_radius)
        ),
        BoundPolygon::Box(b) => format!(
            "Box m=\"{m}\" v1=\"{}\" v2=\"{}\" v3=\"{}\" v4=\"{}\"",
            b.box_index[0], b.box_index[1], b.box_index[2], b.box_index[3]
        ),
        BoundPolygon::Cylinder(c) => format!(
            "Cylinder m=\"{m}\" v1=\"{}\" v2=\"{}\" radius=\"{}\"",
            c.cylinder_index1,
            c.cylinder_index2,
            f32_str(c.cylinder_radius)
        ),
        // C# has a null entry here, which is skipped by WriteCustomItemArray.
        BoundPolygon::Unknown(_) => return,
    };
    w.self_closing(ind, &s);
}

fn write_bounds_body(w: &mut XmlWriter, ind: usize, b: &Bounds, ctx: BoundsXmlCtx) {
    w.vec3(ind, "BoxMin", b.box_min);
    w.vec3(ind, "BoxMax", b.box_max);
    w.vec3(ind, "BoxCenter", b.box_center);
    w.vec3(ind, "SphereCenter", b.sphere_center);
    w.value_f32(ind, "SphereRadius", b.sphere_radius);
    w.value_f32(ind, "Margin", b.margin);
    w.value_f32(ind, "Volume", b.volume);
    w.vec3(ind, "Inertia", b.unknown_60h);
    w.value(ind, "MaterialIndex", b.material_index);
    w.value(ind, "MaterialColourIndex", b.material_color_index);
    w.value(ind, "ProceduralID", b.procedural_id);
    w.value(ind, "RoomID", b.room_id());
    w.value(ind, "PedDensity", b.ped_density());
    w.value(ind, "UnkFlags", b.unk_flags);
    w.value(ind, "PolyFlags", b.poly_flags);
    w.value(ind, "UnkType", b.unknown_3ch);
    if ctx.is_child {
        w.matrix(ind, "CompositeTransform", &b.transform);
        if !ctx.owner_is_fragment {
            w.string(
                ind,
                "CompositeFlags1",
                &flags_str(b.composite_flags1.flags1, BOUND_COMPOSITE_FLAG_NAMES),
            );
            w.string(
                ind,
                "CompositeFlags2",
                &flags_str(b.composite_flags1.flags2, BOUND_COMPOSITE_FLAG_NAMES),
            );
        }
    }
    match &b.data {
        BoundsData::Geometry(g) => write_geometry_xml(w, ind, g),
        BoundsData::Bvh(v) => write_geometry_xml(w, ind, &v.geometry),
        BoundsData::Composite(c) => {
            if c.children.is_empty() {
                w.self_closing(ind, "Children");
            } else {
                w.open(ind, "Children");
                let cctx = BoundsXmlCtx {
                    is_child: true,
                    owner_is_fragment: ctx.owner_is_fragment,
                };
                for ch in &c.children {
                    write_bounds_node_in(w, ind + 1, ch.as_ref(), "Item", cctx);
                }
                w.close(ind, "Children");
            }
        }
        _ => {}
    }
}

fn write_geometry_xml(w: &mut XmlWriter, ind: usize, g: &BoundGeometry) {
    w.vec3(ind, "GeometryCenter", g.center_geom);
    w.value_f32(ind, "UnkFloat1", g.unknown_9ch);
    w.value_f32(ind, "UnkFloat2", g.unknown_ach);
    if !g.materials.is_empty() || g.materials_pointer != 0 {
        w.items(ind, "Materials", &g.materials, |w, i, m| {
            write_material_xml(w, i, m)
        });
    }
    if !g.material_colours.is_empty() {
        w.raw_array(ind, "MaterialColours", &g.material_colours, fmt_colour, 1);
    }
    if !g.vertices.is_empty() {
        w.raw_array(ind, "Vertices", &g.vertices, |v| vec3_str(*v), 1);
    }
    if !g.vertex_colours.is_empty() {
        w.raw_array(ind, "VertexColours", &g.vertex_colours, fmt_colour, 1);
    }
    if !g.polygons.is_empty() {
        w.open(ind, "Polygons");
        for (i, p) in g.polygons.iter().enumerate() {
            write_polygon_xml(w, ind + 1, g, i, p);
        }
        w.close(ind, "Polygons");
    }
}

fn fmt_colour(c: &BoundMaterialColour) -> String {
    format!("{}, {}, {}, {}", c.r, c.g, c.b, c.a)
}

/// `Bounds.WriteXmlNode(b, sb, indent, name)` for a top level bound.
pub fn write_bounds_node(w: &mut XmlWriter, ind: usize, b: &Bounds, name: &str) {
    write_bounds_node_in(w, ind, Some(b), name, BoundsXmlCtx::default());
}

/// `Bounds.WriteXmlNode` with an explicit context; `None` writes the `type="None"` placeholder.
pub fn write_bounds_node_in(
    w: &mut XmlWriter,
    ind: usize,
    b: Option<&Bounds>,
    name: &str,
    ctx: BoundsXmlCtx,
) {
    match b {
        None => w.self_closing(ind, &format!("{name} type=\"None\"")),
        Some(b) => {
            w.open(
                ind,
                &format!("{name} type=\"{}\"", bounds_type_name(b.bounds_type)),
            );
            write_bounds_body(w, ind + 1, b, ctx);
            w.close(ind, name);
        }
    }
}

/// `YbnXml.GetXml`: the complete `<BoundsFile>` document for a bound.
pub fn bounds_to_xml(b: &Bounds) -> String {
    let mut w = XmlWriter::with_header();
    w.open(0, "BoundsFile");
    write_bounds_node(&mut w, 1, b, "Bounds");
    w.close(0, "BoundsFile");
    w.finish()
}

/// `MetaXml.GetXml` for a `.ybn` resource.
pub fn ybn_to_xml(raw: &RawResource) -> Result<String> {
    let b = Bounds::from_resource(raw).context("parsing ybn")?;
    Ok(bounds_to_xml(&b))
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

fn read_material_xml(node: Node<'_, '_>) -> BoundMaterial {
    let ty = child_u32(node, "Type") as u8 as u32;
    let proc_id = child_u32(node, "ProceduralID") as u8 as u32;
    let room = child_u32(node, "RoomID") as u8 as u32;
    let ped = child_u32(node, "PedDensity") as u8 as u32;
    let flags = parse_flags(&child_string(node, "Flags"), BOUND_MATERIAL_FLAG_NAMES) & 0xFFFF;
    let col = child_u32(node, "MaterialColourIndex") as u8 as u32;
    let unk = child_u32(node, "Unk") as u16 as u32;
    BoundMaterial {
        data1: ty
            | (proc_id << 8)
            | ((room & 0x1F) << 16)
            | ((ped & 0x7) << 21)
            | ((flags & 0xFF) << 24),
        data2: (flags >> 8) | (col << 8) | (unk << 16),
    }
}

fn read_colours(node: Option<Node<'_, '_>>) -> Vec<BoundMaterialColour> {
    let Some(node) = node else {
        return Vec::new();
    };
    let text = crate::xml::inner_text(node);
    let mut out = Vec::new();
    for line in text.split('\n') {
        let s = line.trim();
        if s.is_empty() {
            continue;
        }
        let mut v = [0u8; 4];
        let mut c = 0;
        for ts in s.split(',') {
            let ts = ts.trim();
            if ts.is_empty() {
                continue;
            }
            if c < 4 {
                v[c] = ts.parse::<u8>().unwrap_or(0);
            }
            c += 1;
        }
        if c >= 2 {
            out.push(BoundMaterialColour {
                r: v[0],
                g: v[1],
                b: v[2],
                a: v[3],
            });
        }
    }
    out
}

/// `BoundPolygon.ReadXml` for the element named `name` (unknown names read as triangles, like
/// `Enum.TryParse` falling back to the default value). The polygon's material (from the
/// `Materials` list) is returned alongside.
fn read_polygon_xml(
    node: Node<'_, '_>,
    materials: &[BoundMaterial],
) -> (BoundPolygon, BoundMaterial) {
    let m = attr_i32(node, "m");
    let mat = usize::try_from(m)
        .ok()
        .and_then(|i| materials.get(i).copied())
        .unwrap_or_default();
    let poly = match node.tag_name().name() {
        "Sphere" => BoundPolygon::Sphere(BoundPolygonSphere {
            sphere_index: attr_u32(node, "v") as u16,
            sphere_radius: attr_f32(node, "radius"),
            ..Default::default()
        }),
        "Capsule" => BoundPolygon::Capsule(BoundPolygonCapsule {
            capsule_index1: attr_u32(node, "v1") as u16,
            capsule_index2: attr_u32(node, "v2") as u16,
            capsule_radius: attr_f32(node, "radius"),
            ..Default::default()
        }),
        "Box" => BoundPolygon::Box(BoundPolygonBox {
            box_index: [
                attr_i32(node, "v1") as i16,
                attr_i32(node, "v2") as i16,
                attr_i32(node, "v3") as i16,
                attr_i32(node, "v4") as i16,
            ],
            ..Default::default()
        }),
        "Cylinder" => BoundPolygon::Cylinder(BoundPolygonCylinder {
            cylinder_index1: attr_u32(node, "v1") as u16,
            cylinder_index2: attr_u32(node, "v2") as u16,
            cylinder_radius: attr_f32(node, "radius"),
            ..Default::default()
        }),
        _ => {
            let idx = |n: &str, f: &str| -> u16 {
                let v = (attr_i32(node, n) & 0x7FFF) as u16;
                if attr_i32(node, f) != 0 {
                    v | 0x8000
                } else {
                    v
                }
            };
            BoundPolygon::Triangle(BoundPolygonTriangle {
                tri_area: 0.0,
                tri_index: [idx("v1", "f1"), idx("v2", "f2"), idx("v3", "f3")],
                edge_index: [0; 3],
            })
        }
    };
    (poly, mat)
}

fn read_bounds_body(node: Node<'_, '_>, b: &mut Bounds, ctx: BoundsXmlCtx) -> Result<()> {
    b.box_min = child_vec3(node, "BoxMin");
    b.box_max = child_vec3(node, "BoxMax");
    b.box_center = child_vec3(node, "BoxCenter");
    b.sphere_center = child_vec3(node, "SphereCenter");
    b.sphere_radius = child_f32(node, "SphereRadius");
    b.margin = child_f32(node, "Margin");
    b.volume = child_f32(node, "Volume");
    b.unknown_60h = child_vec3(node, "Inertia");
    b.material_index = child_u32(node, "MaterialIndex") as u8;
    b.material_color_index = child_u32(node, "MaterialColourIndex") as u8;
    b.procedural_id = child_u32(node, "ProceduralID") as u8;
    let room = child_u32(node, "RoomID") as u8;
    b.room_id_and_ped_density = (b.room_id_and_ped_density & 0xE0).wrapping_add(room & 0x1F);
    let ped = child_u32(node, "PedDensity") as u8;
    b.room_id_and_ped_density = (b.room_id_and_ped_density & 0x1F).wrapping_add((ped & 7) << 5);
    b.unk_flags = child_u32(node, "UnkFlags") as u8;
    b.poly_flags = child_u32(node, "PolyFlags") as u8;
    b.unknown_3ch = child_u32(node, "UnkType") as u8 as u32;
    if ctx.is_child {
        let a = raw_f32s(child(node, "CompositeTransform"));
        b.transform = if a.len() == 16 {
            let mut m = [0f32; 16];
            m.copy_from_slice(&a);
            Mat4::from_cols_array(&m)
        } else {
            // C# `new Matrix(float[])` throws for other lengths.
            return Err(Error::invalid(
                "CompositeTransform must contain 16 floats".to_string(),
            ));
        };
        b.transform_inv = bb::matrix_invert(&b.transform);
        if !ctx.owner_is_fragment {
            let f = BoundCompositeChildrenFlags {
                flags1: parse_flags(
                    &child_string(node, "CompositeFlags1"),
                    BOUND_COMPOSITE_FLAG_NAMES,
                ),
                flags2: parse_flags(
                    &child_string(node, "CompositeFlags2"),
                    BOUND_COMPOSITE_FLAG_NAMES,
                ),
            };
            b.composite_flags1 = f;
            b.composite_flags2 = f;
        }
    }
    Ok(())
}

fn read_geometry_xml(node: Node<'_, '_>, b: &mut Bounds) {
    let center = child_vec3(node, "GeometryCenter");
    let unk9c = child_f32(node, "UnkFloat1");
    let unkac = child_f32(node, "UnkFloat2");
    let mut materials = Vec::new();
    if let Some(mn) = child(node, "Materials") {
        for item in children(mn, "Item") {
            materials.push(read_material_xml(item));
        }
    }
    let material_colours = read_colours(child(node, "MaterialColours"));
    let vertices = raw_vec3s(child(node, "Vertices"));
    let vertex_colours = read_colours(child(node, "VertexColours"));
    let mut polygons = Vec::new();
    let mut poly_mats = Vec::new();
    if let Some(pn) = child(node, "Polygons") {
        for inode in pn.children().filter(|c| c.is_element()) {
            let (p, m) = read_polygon_xml(inode, &materials);
            polygons.push(p);
            poly_mats.push(m);
        }
    }
    let g = match &mut b.data {
        BoundsData::Geometry(g) => g.as_mut(),
        BoundsData::Bvh(v) => &mut v.geometry,
        _ => return,
    };
    g.center_geom = center;
    g.unknown_9ch = unk9c;
    g.unknown_ach = unkac;
    g.materials = materials;
    g.material_colours = material_colours;
    g.vertices = vertices;
    g.vertex_colours = vertex_colours;
    g.polygons = polygons;
    g.polygon_material_indices = vec![0; g.polygons.len()];

    bb::build_materials(b, Some(&poly_mats));
    bb::calculate_quantum(b);
    bb::update_edge_indices(b);
    bb::update_triangle_areas(b);
    bb::calculate_verts_shrunk(b);
    bb::calculate_octants(b);
    sync_geometry_counts(b);
}

/// Make the count fields of a geometry consistent with its arrays (CodeWalker updates them in
/// `Write`).
pub(crate) fn sync_geometry_counts(b: &mut Bounds) {
    let g = match &mut b.data {
        BoundsData::Geometry(g) => g.as_mut(),
        BoundsData::Bvh(v) => &mut v.geometry,
        _ => return,
    };
    g.vertices_count = g.vertices.len() as u32;
    g.vertices_shrunk_count = g.vertices_shrunk.len() as u32;
    g.polygons_count = g.polygons.len() as u32;
    g.material_colours_count = g.material_colours.len() as u8;
}

/// `Bounds.ReadXmlNode(node)` for a top level bound (`type="None"` is an error here).
pub fn read_bounds_node(node: Node<'_, '_>) -> Result<Bounds> {
    read_bounds_node_in(node, BoundsXmlCtx::default())?
        .ok_or_else(|| Error::invalid("bounds node has type None"))
}

/// `Bounds.ReadXmlNode` with an explicit context; `Ok(None)` for `type="None"`.
pub fn read_bounds_node_in(node: Node<'_, '_>, ctx: BoundsXmlCtx) -> Result<Option<Bounds>> {
    let ty = match parse_bounds_type(node.attribute("type").unwrap_or("")) {
        Some(t) => t,
        None => return Ok(None),
    };
    let data = match ty {
        BoundsType::Sphere => BoundsData::Sphere,
        BoundsType::Box => BoundsData::Box,
        BoundsType::Cloth => BoundsData::Cloth,
        BoundsType::Capsule => BoundsData::Capsule([0; 4]),
        BoundsType::Disc => BoundsData::Disc([0; 4]),
        BoundsType::Cylinder => BoundsData::Cylinder([0; 4]),
        BoundsType::Geometry => BoundsData::Geometry(Box::default()),
        BoundsType::GeometryBvh => BoundsData::Bvh(Box::default()),
        BoundsType::Composite => BoundsData::Composite(Box::default()),
    };
    let mut b = new_bounds(ty, data);
    read_bounds_body(node, &mut b, ctx)?;
    match ty {
        BoundsType::Geometry | BoundsType::GeometryBvh => read_geometry_xml(node, &mut b),
        BoundsType::Composite => {
            if let Some(cn) = child(node, "Children") {
                let items: Vec<Node<'_, '_>> = children(cn, "Item").collect();
                if !items.is_empty() {
                    let cctx = BoundsXmlCtx {
                        is_child: true,
                        owner_is_fragment: ctx.owner_is_fragment,
                    };
                    let mut kids = Vec::with_capacity(items.len());
                    for it in items {
                        kids.push(read_bounds_node_in(it, cctx)?);
                    }
                    let opt = BoundsWriteOptions {
                        owner_is_fragment: ctx.owner_is_fragment,
                        no_composite_bvh: false,
                    };
                    bb::prepare_composite(&mut b, &kids, &opt);
                    if let BoundsData::Composite(c) = &mut b.data {
                        c.children = kids;
                    }
                }
            }
        }
        _ => {}
    }
    Ok(Some(b))
}

/// `XmlYbn.GetYbn`: parse a `<BoundsFile>` document into its bound.
pub fn xml_to_bounds(xml: &str) -> Result<Bounds> {
    let doc = parse_doc(xml)?;
    let bnode = child(doc.root_element(), "Bounds")
        .ok_or_else(|| Error::invalid("no <Bounds> node found in the XML"))?;
    read_bounds_node(bnode)
}

/// `XmlMeta.GetYbnData`: XML -> `.ybn` file bytes.
pub fn xml_to_ybn(xml: &str) -> Result<Vec<u8>> {
    xml_to_bounds(xml)?
        .to_resource_bytes()
        .context("building ybn")
}

#[allow(dead_code)]
fn _unused(_: Vec3) -> f32 {
    parse_f32("0")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::parse_rsc7;

    fn sample() -> Bounds {
        let mut b = crate::bounds_write::tests::sample_geometry(false);
        b.margin = 0.04;
        b
    }

    #[test]
    fn geometry_xml_roundtrip() {
        let b = sample();
        let xml = bounds_to_xml(&b);
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<BoundsFile>\r\n <Bounds type=\"Geometry\">\r\n"));
        assert!(xml.contains("  <BoxMin x=\"-1.04\" y=\"-1.04\" z=\"-0.04\" />\r\n"));
        assert!(xml.contains(
            "<Triangle m=\"0\" v1=\"0\" v2=\"1\" v3=\"2\" f1=\"0\" f2=\"0\" f3=\"0\" />"
        ));
        assert!(xml.contains("<Box m=\"0\" v1=\"0\" v2=\"1\" v3=\"2\" v4=\"3\" />"));
        assert!(xml.contains("<Flags>NONE</Flags>"));
        assert!(xml.contains("<Flags>FLAG_STAIRS</Flags>") || xml.contains("FLAG_"));
        let b2 = xml_to_bounds(&xml).unwrap();
        let g = b.geometry().unwrap();
        let g2 = b2.geometry().unwrap();
        assert_eq!(g2.polygons.len(), g.polygons.len());
        assert_eq!(g2.vertices.len(), 5);
        assert_eq!(g2.center_geom, g.center_geom);
        assert_eq!(g2.materials, g.materials);
        assert_eq!(g2.vertex_colours, g.vertex_colours);
        assert_eq!(g2.material_colours, g.material_colours);
        assert_eq!(b2.box_min, b.box_min);
        assert_eq!(b2.room_id(), 5);
        assert_eq!(b2.ped_density(), 1);
        // import computes quantum, shrunk vertices and octants for plain geometry
        assert_eq!(g2.vertices_shrunk.len(), 5);
        assert!(g2.octants.is_some());
        assert!(g2.quantum.x > 0.0);
        // and the whole thing builds into a file that parses back
        let bytes = b2.to_resource_bytes().unwrap();
        let raw = parse_rsc7(&bytes).unwrap();
        let b3 = Bounds::from_resource(&raw).unwrap();
        let g3 = b3.geometry().unwrap();
        assert_eq!(g3.polygons.len(), g.polygons.len());
        assert_eq!(g3.vertices.len(), 5);
        assert!(g3.octants.is_some());
        // XML export of the re-parsed bound is stable
        let xml3 = bounds_to_xml(&b3);
        let b4 = xml_to_bounds(&xml3).unwrap();
        assert_eq!(bounds_to_xml(&b4), xml3);
    }

    #[test]
    fn bvh_geometry_xml_has_no_octants() {
        let b = crate::bounds_write::tests::sample_geometry(true);
        let xml = bounds_to_xml(&b);
        assert!(xml.contains("<Bounds type=\"GeometryBVH\">"));
        let b2 = xml_to_bounds(&xml).unwrap();
        let g2 = b2.geometry().unwrap();
        assert!(g2.octants.is_none());
        assert!(g2.vertices_shrunk.is_empty());
        let bytes = b2.to_resource_bytes().unwrap();
        let b3 = Bounds::from_resource(&parse_rsc7(&bytes).unwrap()).unwrap();
        match &b3.data {
            BoundsData::Bvh(v) => assert!(v.bvh.is_some()),
            _ => panic!("expected bvh"),
        }
    }

    #[test]
    fn composite_xml_roundtrip() {
        let mut kids = Vec::new();
        for i in 0..7 {
            let mut c = crate::bounds_write::tests::sample_geometry(i % 2 == 0);
            c.transform = Mat4::from_translation(Vec3::new(i as f32 * 3.0, 1.0, 0.5));
            c.composite_flags1 = BoundCompositeChildrenFlags {
                flags1: composite_flags::MAP_WEAPON | composite_flags::PED,
                flags2: composite_flags::GLASS,
            };
            c.composite_flags2 = c.composite_flags1;
            kids.push(Some(c));
        }
        kids.push(None);
        let mut root = crate::bounds_write::new_bounds(
            BoundsType::Composite,
            BoundsData::Composite(Box::new(BoundComposite {
                children: kids,
                ..Default::default()
            })),
        );
        root.box_min = Vec3::splat(-5.0);
        root.box_max = Vec3::splat(25.0);
        let xml = bounds_to_xml(&root);
        assert!(xml.contains("<Children>"));
        assert!(xml.contains("<Item type=\"None\" />"));
        assert!(xml.contains("<CompositeFlags1>MAP_WEAPON, PED</CompositeFlags1>"));
        assert!(xml.contains("<CompositeFlags2>GLASS</CompositeFlags2>"));
        let b2 = xml_to_bounds(&xml).unwrap();
        let c = b2.composite().unwrap();
        assert_eq!(c.children.len(), 8);
        assert!(c.children[7].is_none());
        assert!(c.bvh.is_some());
        let k = c.children[3].as_ref().unwrap();
        assert_eq!(k.transform.w_axis.x, 9.0);
        assert_eq!(
            k.composite_flags1.flags1,
            composite_flags::MAP_WEAPON | composite_flags::PED
        );
        let bytes = b2.to_resource_bytes().unwrap();
        let b3 = Bounds::from_resource(&parse_rsc7(&bytes).unwrap()).unwrap();
        assert_eq!(b3.composite().unwrap().children.len(), 8);
    }

    #[test]
    fn simple_types_xml() {
        let mut b =
            crate::bounds_write::new_bounds(BoundsType::Capsule, BoundsData::Capsule([0; 4]));
        b.sphere_radius = 1.5;
        b.margin = 0.5;
        b.box_min = Vec3::new(-0.5, -1.5, -0.5);
        b.box_max = Vec3::new(0.5, 1.5, 0.5);
        let xml = bounds_to_xml(&b);
        assert!(xml.contains("<Bounds type=\"Capsule\">"));
        let b2 = xml_to_bounds(&xml).unwrap();
        assert_eq!(b2.bounds_type, BoundsType::Capsule);
        assert_eq!(b2.sphere_radius, 1.5);
        assert_eq!(b2.base.vft, 1080213112);
        let r =
            Bounds::from_resource(&parse_rsc7(&b2.to_resource_bytes().unwrap()).unwrap()).unwrap();
        assert_eq!(r.margin, 0.5);
    }
}
