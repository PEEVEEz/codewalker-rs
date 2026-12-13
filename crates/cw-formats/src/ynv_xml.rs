//! YNV XML export / import (`YnvXml`, `XmlYnv` and the `WriteXml` / `ReadXml` methods of
//! `YnvFile`, `YnvPoly`, `YnvPortal`, `YnvPoint`).

use cw_core::error::ResultExt;
use cw_core::glam::{Mat4, Vec4};
use cw_core::{Error, Result};
use cw_resource::xml::{
    Node as XmlNode, XmlWriter, child, child_f32, child_string, child_u32, child_vec3, children,
    f32_str, flags_str, inner_text, parse_doc, parse_flags, raw_bytes, raw_u16s, raw_vec3s,
    vec3_str, vec3_xml,
};

use crate::ynv::{
    NavMesh, NavMeshEdge, NavMeshEdgePart, NavMeshFlags, NavMeshPoint, NavMeshPoly, NavMeshPortal,
    NavMeshSector, YnvEdge, YnvFile, YnvPoint, YnvPoly, YnvPortal,
};

/// `NavMeshFlags` member names.
pub const NAV_MESH_FLAG_NAMES: &[(u32, &str)] = &[
    (0, "None"),
    (NavMeshFlags::POLYGONS, "Polygons"),
    (NavMeshFlags::PORTALS, "Portals"),
    (NavMeshFlags::VEHICLE, "Vehicle"),
    (NavMeshFlags::UNKNOWN8, "Unknown8"),
    (NavMeshFlags::UNKNOWN16, "Unknown16"),
];

/// `YnvPortal.Direction` / `YnvPoint.Direction` getter: `2*PI * angle / 255`.
fn direction(angle: u8) -> f32 {
    std::f32::consts::PI * 2.0 * angle as f32 / 255.0
}

/// `YnvPortal.Direction` / `YnvPoint.Direction` setter.
fn angle_from_direction(dir: f32) -> u8 {
    (dir * 255.0 / (std::f32::consts::PI * 2.0)).round_ties_even() as u8
}

fn write_poly(w: &mut XmlWriter, ind: usize, p: &YnvPoly) {
    let flags = [
        p.raw.flags1(),
        p.raw.flags2(),
        p.raw.flags3(),
        p.raw.flags4(),
        p.raw.unk_x(),
        p.raw.unk_y(),
        p.raw.flags5(),
    ];
    w.raw_array(ind, "Flags", &flags, |b| b.to_string(), 10);
    w.raw_array(ind, "Vertices", &p.vertices, |v| vec3_str(*v), 1);
    let cind = ind + 1;
    w.open(ind, "Edges");
    for e in &p.edges {
        w.indent(cind);
        w.sb.push_str(&format!(
            "{}:{}, {}:{}\r\n",
            e.area_id1,
            e.poly_id1(),
            e.area_id2,
            e.poly_id2()
        ));
    }
    w.close(ind, "Edges");
    w.open(ind, "EdgesFlags");
    for e in &p.edges {
        w.indent(cind);
        w.sb.push_str(&format!(
            "{}:{}, {}:{}\r\n",
            e.raw.poly1.unk2(),
            e.raw.poly1.unk3(),
            e.raw.poly2.unk2(),
            e.raw.poly2.unk3()
        ));
    }
    w.close(ind, "EdgesFlags");
    if !p.portal_links.is_empty() {
        w.raw_array(ind, "Portals", &p.portal_links, |v| v.to_string(), 10);
    }
}

/// `uint.TryParse` (0 on failure).
fn try_u32(s: &str) -> u32 {
    s.trim().parse::<u32>().unwrap_or(0)
}

/// Parse lines of the form `a:b, c:d`; malformed lines give `None`.
fn parse_pair_line(line: &str) -> Option<(u32, u32, u32, u32)> {
    let parts: Vec<&str> = line.trim().split(',').collect();
    if parts.len() != 2 {
        return None;
    }
    let p0: Vec<&str> = parts[0].trim().split(':').collect();
    let p1: Vec<&str> = parts[1].trim().split(':').collect();
    if p0.len() != 2 || p1.len() != 2 {
        return None;
    }
    Some((
        try_u32(p0[0]),
        try_u32(p0[1]),
        try_u32(p1[0]),
        try_u32(p1[1]),
    ))
}

fn read_poly(n: XmlNode<'_, '_>, area_id: u16) -> YnvPoly {
    let mut raw = NavMeshPoly {
        area_id,
        ..Default::default()
    };
    let flags = raw_bytes(child(n, "Flags"), 10);
    if !flags.is_empty() {
        let g = |i: usize| flags.get(i).copied().unwrap_or(0) as u32;
        raw.poly_flags0 = g(0) as u16;
        raw.poly_flags1 = g(1) | ((g(6) & 1) << 8) | (g(2) << 9);
        raw.poly_flags2 = g(4) | (g(5) << 8) | (g(3) << 16);
    }
    let vertices = raw_vec3s(child(n, "Vertices"));
    let indices = vec![0u16; vertices.len()];

    let mut edges: Vec<YnvEdge> = Vec::new();
    let text = child(n, "Edges").map(inner_text).unwrap_or_default();
    for line in text.trim().split('\n') {
        let Some((aid1, pid1, aid2, pid2)) = parse_pair_line(line) else {
            continue;
        };
        edges.push(YnvEdge {
            raw: NavMeshEdge {
                poly1: NavMeshEdgePart((pid1 & 0x3FFF) << 5),
                poly2: NavMeshEdgePart((pid2 & 0x3FFF) << 5),
            },
            area_id1: aid1,
            area_id2: aid2,
        });
    }
    let text = child(n, "EdgesFlags").map(inner_text).unwrap_or_default();
    for (idx, line) in text.trim().split('\n').enumerate() {
        let Some((p1u2, p1u3, p2u2, p2u3)) = parse_pair_line(line) else {
            continue;
        };
        if let Some(e) = edges.get_mut(idx) {
            e.raw.poly1.0 = (e.raw.poly1.0 & 0xFFE7_FFFF) | ((p1u2 & 3) << 19);
            e.raw.poly1.0 = (e.raw.poly1.0 & 0x001F_FFFF) | ((p1u3 & 0x7FF) << 21);
            e.raw.poly2.0 = (e.raw.poly2.0 & 0xFFE7_FFFF) | ((p2u2 & 3) << 19);
            e.raw.poly2.0 = (e.raw.poly2.0 & 0x001F_FFFF) | ((p2u3 & 0x7FF) << 21);
        }
    }
    let portal_links = raw_u16s(child(n, "Portals"));
    let mut p = YnvPoly {
        raw,
        vertices,
        indices,
        edges,
        portal_links,
        ..Default::default()
    };
    p.position = p.centroid();
    p
}

fn write_portal(w: &mut XmlWriter, ind: usize, p: &YnvPortal) {
    w.value(ind, "Type", p.raw.ty);
    w.value(ind, "Angle", f32_str(direction(p.raw.angle)));
    w.value(ind, "PolyFrom", p.raw.poly_id_from1);
    w.value(ind, "PolyTo", p.raw.poly_id_to1);
    w.self_closing(ind, &format!("PositionFrom {}", vec3_xml(p.position_from)));
    w.self_closing(ind, &format!("PositionTo {}", vec3_xml(p.position_to)));
}

fn read_portal(n: XmlNode<'_, '_>, area_id: u32) -> YnvPortal {
    let from = child_u32(n, "PolyFrom") as u16;
    let to = child_u32(n, "PolyTo") as u16;
    let area = area_id & 0x3FFF;
    let raw = NavMeshPortal {
        ty: child_u32(n, "Type") as u8,
        angle: angle_from_direction(child_f32(n, "Angle")),
        poly_id_from1: from,
        poly_id_from2: from,
        poly_id_to1: to,
        poly_id_to2: to,
        area_flags: area | (area << 14),
        ..Default::default()
    };
    YnvPortal {
        raw,
        index: 0,
        position_from: child_vec3(n, "PositionFrom"),
        position_to: child_vec3(n, "PositionTo"),
    }
}

fn write_point(w: &mut XmlWriter, ind: usize, p: &YnvPoint) {
    w.value(ind, "Type", p.raw.ty);
    w.value(ind, "Angle", f32_str(direction(p.raw.angle)));
    w.self_closing(ind, &format!("Position {}", vec3_xml(p.position)));
}

fn read_point(n: XmlNode<'_, '_>) -> YnvPoint {
    YnvPoint {
        raw: NavMeshPoint {
            ty: child_u32(n, "Type") as u8,
            angle: angle_from_direction(child_f32(n, "Angle")),
            ..Default::default()
        },
        index: 0,
        position: child_vec3(n, "Position"),
    }
}

/// `YnvFile.WriteXml(sb, indent)`.
pub fn write_ynv_xml(w: &mut XmlWriter, ind: usize, f: &YnvFile) {
    w.string(
        ind,
        "ContentFlags",
        &flags_str(f.nav.content_flags.0, NAV_MESH_FLAG_NAMES),
    );
    w.value(ind, "AreaID", f.nav.area_id);
    w.self_closing(ind, &format!("BBMin {}", vec3_xml(f.nav.aabb_min())));
    w.self_closing(ind, &format!("BBMax {}", vec3_xml(f.nav.aabb_max())));
    w.self_closing(ind, &format!("BBSize {}", vec3_xml(f.nav.aabb_size)));
    w.items(ind, "Polygons", &f.polys, write_poly);
    w.items(ind, "Portals", &f.portals, write_portal);
    w.items(ind, "Points", &f.points, write_point);
}

/// `YnvXml.GetXml`: the XML text of a navmesh file.
pub fn ynv_to_xml(f: &YnvFile) -> String {
    let mut w = XmlWriter::with_header();
    w.open(0, "NavMesh");
    write_ynv_xml(&mut w, 1, f);
    w.close(0, "NavMesh");
    w.finish()
}

/// `YnvFile.ReadXml(node)` / `XmlYnv.GetYnv`: parse YNV XML. Only the polygons, portals and
/// points are read; [`YnvFile::to_resource_bytes`] builds the vertex / index / edge lists and
/// the sector tree from them.
pub fn xml_to_ynv(xml: &str) -> Result<YnvFile> {
    let doc = parse_doc(xml)?;
    let root = doc.root_element();
    if root.tag_name().name() != "NavMesh" {
        return Err(Error::invalid(format!(
            "expected a <NavMesh> root element, found <{}>",
            root.tag_name().name()
        )));
    }
    let flags = parse_flags(&child_string(root, "ContentFlags"), NAV_MESH_FLAG_NAMES);
    let area_id = child_u32(root, "AreaID");
    let bb_min = child_vec3(root, "BBMin");
    let bb_max = child_vec3(root, "BBMax");
    let vehicle = flags & NavMeshFlags::VEHICLE != 0;

    let mut nav = NavMesh::default();
    nav.base.unknown = 1;
    nav.content_flags = NavMeshFlags(flags);
    nav.area_id = area_id;
    nav.aabb_size = child_vec3(root, "BBSize");
    nav.aabb_unk = 0x7F80_0001;
    nav.version_unk1 = 0x0001_0011;
    nav.version_unk2 = if vehicle { 0 } else { 0x85CB_3561 };
    nav.transform = Mat4::IDENTITY;
    let sector = NavMeshSector {
        aabb_min: Vec4::new(bb_min.x, bb_min.y, bb_min.z, 0.0),
        aabb_max: Vec4::new(bb_max.x, bb_max.y, bb_max.z, 0.0),
        ..Default::default()
    };
    nav.sector_tree = Some(sector);

    let mut f = YnvFile {
        nav,
        ..Default::default()
    };
    if let Some(n) = child(root, "Polygons") {
        for (i, item) in children(n, "Item").enumerate() {
            let mut p = read_poly(item, area_id as u16);
            p.index = i;
            f.polys.push(p);
        }
    }
    if let Some(n) = child(root, "Portals") {
        for (i, item) in children(n, "Item").enumerate() {
            let mut p = read_portal(item, area_id);
            p.index = i;
            f.portals.push(p);
        }
    }
    if let Some(n) = child(root, "Points") {
        for (i, item) in children(n, "Item").enumerate() {
            let mut p = read_point(item);
            p.index = i;
            f.points.push(p);
        }
    }
    Ok(f)
}

/// `XmlMeta.GetYnvData`: YNV XML → complete `.ynv` file bytes.
pub fn xml_to_ynv_bytes(xml: &str) -> Result<Vec<u8>> {
    xml_to_ynv(xml)?.to_resource_bytes().context("building ynv")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ynv_write::tests::sample_file;
    use cw_resource::builder::parse_rsc7;

    #[test]
    fn xml_text() {
        let f = sample_file(false);
        let g =
            YnvFile::from_resource(&parse_rsc7(&f.to_resource_bytes().unwrap()).unwrap()).unwrap();
        let xml = ynv_to_xml(&g);
        assert!(xml.starts_with(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<NavMesh>\r\n <ContentFlags>Polygons, Portals, Unknown8</ContentFlags>\r\n <AreaID value=\"1234\" />\r\n <BBMin x=\"100\" y=\"200\" z=\"0\" />\r\n <BBMax x=\"110\" y=\"220\" z=\"30\" />\r\n <BBSize x=\"10\" y=\"20\" z=\"30\" />\r\n <Polygons>\r\n  <Item>\r\n"
        ));
        assert!(xml.contains("   <Flags>4 0 2 0 0 0 0</Flags>\r\n"));
        assert!(xml.contains("   <Vertices>\r\n    100, 200, 0\r\n"));
        assert!(
            xml.contains("   <Edges>\r\n    1234:16383, 16383:16383\r\n    1235:3, 1234:1\r\n")
        );
        assert!(xml.contains("<EdgesFlags>"));
        assert!(xml.contains("   <Portals>7 9</Portals>\r\n"));
        assert!(
            xml.contains("<Angle value=\"0.4188790\">") || xml.contains("<Angle value=\"0.418879")
        );
        assert!(xml.contains("<PositionTo x=\"110\" y=\"200\" z=\"0\" />"));
    }

    #[test]
    fn xml_roundtrip() {
        let f = sample_file(false);
        let g =
            YnvFile::from_resource(&parse_rsc7(&f.to_resource_bytes().unwrap()).unwrap()).unwrap();
        let xml = ynv_to_xml(&g);
        let h = xml_to_ynv(&xml).unwrap();
        assert_eq!(h.polys.len(), 2);
        assert_eq!(h.nav.area_id, 1234);
        assert_eq!(h.nav.content_flags, g.nav.content_flags);
        assert_eq!(h.nav.aabb_min(), g.nav.aabb_min());
        assert_eq!(h.polys[0].vertices, g.polys[0].vertices);
        assert_eq!(h.polys[0].portal_links, g.polys[0].portal_links);
        assert_eq!(h.polys[0].raw.poly_flags0, g.polys[0].raw.poly_flags0);
        assert_eq!(h.polys[0].raw.poly_flags1, g.polys[0].raw.poly_flags1);
        assert_eq!(h.portals[0].raw.angle, g.portals[0].raw.angle);
        assert_eq!(h.portals[0].position_from, g.portals[0].position_from);
        assert_eq!(h.points[1].raw.ty, 1);
        // the full pipeline gives the same file as writing the parsed file directly
        let bytes = xml_to_ynv_bytes(&xml).unwrap();
        let k = YnvFile::from_resource(&parse_rsc7(&bytes).unwrap()).unwrap();
        assert_eq!(k.vertices.len(), g.vertices.len());
        assert_eq!(k.indices, g.indices);
        assert_eq!(k.polys.len(), 2);
        for (a, b) in k.polys.iter().zip(&g.polys) {
            assert_eq!(a.vertices, b.vertices);
            assert_eq!(a.portal_links, b.portal_links);
            assert_eq!(a.raw.poly_flags1, b.raw.poly_flags1);
            for (x, y) in a.edges.iter().zip(&b.edges) {
                assert_eq!((x.area_id1, x.area_id2), (y.area_id1, y.area_id2));
                assert_eq!((x.poly_id1(), x.poly_id2()), (y.poly_id1(), y.poly_id2()));
            }
        }
        assert_eq!(k.points.len(), 2);
        assert_eq!(ynv_to_xml(&k), xml);
    }

    #[test]
    fn bad_root_is_error() {
        assert!(xml_to_ynv("<Foo />").is_err());
        assert!(xml_to_ynv("not xml").is_err());
    }
}
