//! YND XML export / import (`YndXml`, `XmlYnd` and the `WriteXml` / `ReadXml` methods of
//! `NodeDictionary`, `Node`, `NodeLink`, `NodeJunction` and `NodeJunctionRef`).

use cw_core::Result;
use cw_core::error::ResultExt;
use cw_core::glam::{Vec2, Vec3};
use cw_resource::xml::{
    Node as XmlNode, XmlWriter, child, child_f32, child_string, child_u32, child_vec2, child_vec3,
    children, f32_str, hash_str, parse_doc, parse_hash, raw_bytes, vec2_xml, vec3_xml,
};

use crate::ynd::{Node, NodeDictionary, NodeJunction, NodeJunctionRef, NodeLink, YndFile};

fn write_link(w: &mut XmlWriter, ind: usize, l: &NodeLink) {
    w.value(ind, "ToAreaID", l.area_id);
    w.value(ind, "ToNodeID", l.node_id);
    w.value(ind, "Flags0", l.flags0);
    w.value(ind, "Flags1", l.flags1);
    w.value(ind, "Flags2", l.flags2);
    w.value(ind, "LinkLength", l.link_length);
}

fn read_link(n: XmlNode<'_, '_>) -> NodeLink {
    NodeLink {
        area_id: child_u32(n, "ToAreaID") as u16,
        node_id: child_u32(n, "ToNodeID") as u16,
        flags0: child_u32(n, "Flags0") as u8,
        flags1: child_u32(n, "Flags1") as u8,
        flags2: child_u32(n, "Flags2") as u8,
        link_length: child_u32(n, "LinkLength") as u8,
    }
}

/// `Node.WriteXml(sb, indent, allLinks)`.
fn write_node(w: &mut XmlWriter, ind: usize, n: &Node, all_links: &[NodeLink]) {
    let p = Vec3::new(
        n.position_x as f32 / 4.0,
        n.position_y as f32 / 4.0,
        n.position_z as f32 / 32.0,
    );
    let link_count = (n.link_count_flags >> 3) as usize;
    let link_count_unk = n.link_count_flags & 7;
    w.value(ind, "AreaID", n.area_id);
    w.value(ind, "NodeID", n.node_id);
    w.string(ind, "StreetName", &hash_str(n.street_name));
    w.self_closing(ind, &format!("Position {}", vec3_xml(p)));
    w.value(ind, "Flags0", n.flags0);
    w.value(ind, "Flags1", n.flags1);
    w.value(ind, "Flags2", n.flags2);
    w.value(ind, "Flags3", n.flags3);
    w.value(ind, "Flags4", n.flags4);
    w.value(ind, "Flags5", link_count_unk);
    let start = n.link_id as usize;
    let links: &[NodeLink] = if link_count > 0 {
        all_links
            .get(start..start + link_count)
            .or_else(|| all_links.get(start.min(all_links.len())..))
            .unwrap_or(&[])
    } else {
        &[]
    };
    w.items(ind, "Links", links, write_link);
}

/// `Node.ReadXml(node, allLinksList)`.
fn read_node(n: XmlNode<'_, '_>, all_links: &mut Vec<NodeLink>) -> Node {
    let p = child_vec3(n, "Position");
    let link_count_unk = child_u32(n, "Flags5") as u8;
    let mut node = Node {
        area_id: child_u32(n, "AreaID") as u16,
        node_id: child_u32(n, "NodeID") as u16,
        street_name: parse_hash(&child_string(n, "StreetName")),
        position_x: (p.x * 4.0) as i16,
        position_y: (p.y * 4.0) as i16,
        position_z: (p.z * 32.0) as i16,
        flags0: child_u32(n, "Flags0") as u8,
        flags1: child_u32(n, "Flags1") as u8,
        flags2: child_u32(n, "Flags2") as u8,
        flags3: child_u32(n, "Flags3") as u8,
        flags4: child_u32(n, "Flags4") as u8,
        link_id: all_links.len() as u16,
        ..Default::default()
    };
    let mut link_count = 0usize;
    if let Some(links) = child(n, "Links") {
        for item in children(links, "Item") {
            all_links.push(read_link(item));
            link_count += 1;
        }
    }
    node.link_count_flags = ((link_count << 3) as u8).wrapping_add(link_count_unk & 7);
    node
}

/// `NodeJunction.WriteXml(sb, indent, allHeightmapData)`.
fn write_junction(w: &mut XmlWriter, ind: usize, j: &NodeJunction, all_heights: &[u8]) {
    let p = Vec2::new(j.position_x as f32 / 4.0, j.position_y as f32 / 4.0);
    w.self_closing(ind, &format!("Position {}", vec2_xml(p)));
    w.value(ind, "MinZ", f32_str(j.min_z as f32 / 32.0));
    w.value(ind, "MaxZ", f32_str(j.max_z as f32 / 32.0));
    w.value(ind, "SizeX", j.heightmap_dim_x);
    w.value(ind, "SizeY", j.heightmap_dim_y);
    let count = j.heightmap_dim_x as usize * j.heightmap_dim_y as usize;
    let start = (j.heightmap_ptr as usize).min(all_heights.len());
    let end = (start + count).min(all_heights.len());
    let mut data = all_heights[start..end].to_vec();
    data.resize(count, 0);
    let row = (j.heightmap_dim_x as usize).max(1);
    w.raw_array(ind, "Heightmap", &data, |b| format!("{b:02X}"), row);
}

/// `NodeJunction.ReadXml(node, allHeightmapDataList)`.
fn read_junction(n: XmlNode<'_, '_>, all_heights: &mut Vec<u8>) -> NodeJunction {
    let p = child_vec2(n, "Position");
    let minz = child_f32(n, "MinZ");
    let maxz = child_f32(n, "MaxZ");
    let data = raw_bytes(child(n, "Heightmap"), 16);
    let j = NodeJunction {
        max_z: (maxz * 32.0) as i16,
        position_x: (p.x * 4.0) as i16,
        position_y: (p.y * 4.0) as i16,
        min_z: (minz * 32.0) as i16,
        heightmap_ptr: all_heights.len() as u16,
        heightmap_dim_x: child_u32(n, "SizeX") as u8,
        heightmap_dim_y: child_u32(n, "SizeY") as u8,
    };
    all_heights.extend_from_slice(&data);
    j
}

fn write_junction_ref(w: &mut XmlWriter, ind: usize, r: &NodeJunctionRef) {
    w.value(ind, "AreaID", r.area_id);
    w.value(ind, "NodeID", r.node_id);
    w.value(ind, "JunctionID", r.junction_id);
    w.value(ind, "Unk0", r.unk0);
}

fn read_junction_ref(n: XmlNode<'_, '_>) -> NodeJunctionRef {
    NodeJunctionRef {
        area_id: child_u32(n, "AreaID") as u16,
        node_id: child_u32(n, "NodeID") as u16,
        junction_id: child_u32(n, "JunctionID") as u16,
        unk0: child_u32(n, "Unk0") as u16,
    }
}

/// `NodeDictionary.WriteXml(sb, indent)`.
pub fn write_node_dictionary_xml(w: &mut XmlWriter, ind: usize, d: &NodeDictionary) {
    w.value(ind, "VehicleNodeCount", d.nodes_count_vehicle);
    w.value(ind, "PedNodeCount", d.nodes_count_ped);
    w.items(ind, "Nodes", &d.nodes, |w, i, n| {
        write_node(w, i, n, &d.links)
    });
    w.items(ind, "Junctions", &d.junctions, |w, i, j| {
        write_junction(w, i, j, &d.junction_heightmap_bytes)
    });
    w.items(ind, "JunctionRefs", &d.junction_refs, |w, i, r| {
        write_junction_ref(w, i, r)
    });
}

/// `NodeDictionary.ReadXml(node)`.
pub fn read_node_dictionary_xml(root: XmlNode<'_, '_>) -> NodeDictionary {
    let mut d = NodeDictionary::default();
    d.base.unknown = 1;
    d.unk_48h = 1;
    d.nodes_count_vehicle = child_u32(root, "VehicleNodeCount");
    d.nodes_count_ped = child_u32(root, "PedNodeCount");
    if let Some(nodes) = child(root, "Nodes") {
        for item in children(nodes, "Item") {
            let n = read_node(item, &mut d.links);
            d.nodes.push(n);
        }
    }
    if let Some(juncs) = child(root, "Junctions") {
        for item in children(juncs, "Item") {
            let j = read_junction(item, &mut d.junction_heightmap_bytes);
            d.junctions.push(j);
        }
    }
    if let Some(refs) = child(root, "JunctionRefs") {
        for item in children(refs, "Item") {
            d.junction_refs.push(read_junction_ref(item));
        }
    }
    d.nodes_count = d.nodes.len() as u32;
    d.links_count = d.links.len() as u32;
    d.junctions_count = d.junctions.len() as u32;
    d.junction_heightmap_bytes_count = d.junction_heightmap_bytes.len() as u32;
    d.junction_refs_count0 = d.junction_refs.len() as u16;
    d.junction_refs_count1 = d.junction_refs_count0;
    d
}

/// `YndXml.GetXml`: the XML text of a path node file. Like C# this exports the node
/// dictionary arrays; call [`YndFile::recalculate_node_indices`] and [`YndFile::build_structs`]
/// first to include edits made to the high-level nodes.
pub fn ynd_to_xml(f: &YndFile) -> String {
    let mut w = XmlWriter::with_header();
    w.open(0, "NodeDictionary");
    write_node_dictionary_xml(&mut w, 1, &f.node_dictionary);
    w.close(0, "NodeDictionary");
    w.finish()
}

/// `XmlYnd.GetYnd`: parse YND XML. The result keeps the dictionary exactly as read
/// (`BuildStructsOnSave = false`).
pub fn xml_to_ynd(xml: &str) -> Result<YndFile> {
    let doc = parse_doc(xml)?;
    let dict = read_node_dictionary_xml(doc.root_element());
    let mut f = YndFile::from_dictionary(dict);
    f.skip_build_structs = true;
    Ok(f)
}

/// `XmlMeta.GetYndData`: YND XML → complete `.ynd` file bytes.
pub fn xml_to_ynd_bytes(xml: &str) -> Result<Vec<u8>> {
    xml_to_ynd(xml)?.to_resource_bytes().context("building ynd")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ynd_write::tests::sample_file;

    #[test]
    fn xml_text_and_roundtrip() {
        let f = sample_file();
        let xml = ynd_to_xml(&f);
        assert!(
            xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<NodeDictionary>\r\n")
        );
        assert!(xml.contains(" <VehicleNodeCount value=\"2\" />\r\n"));
        assert!(
            xml.contains("  <Item>\r\n   <AreaID value=\"35\" />\r\n   <NodeID value=\"0\" />\r\n")
        );
        assert!(xml.contains("<Position x=\"10\" y=\"20\" z=\"2\" />"));
        assert!(xml.contains("<Flags5 value=\"2\" />"));
        assert!(xml.contains("<ToAreaID value=\"35\" />"));
        assert!(xml.contains("<StreetName>hash_12345678</StreetName>"));
        assert!(xml.contains("<Position x=\"10\" y=\"20\" />"));
        assert!(xml.contains("<MinZ value=\"-3.125\" />"));
        assert!(xml.contains("<Heightmap>\r\n"));
        assert!(xml.contains("    01 02\r\n    03 04\r\n"));

        let g = xml_to_ynd(&xml).unwrap();
        assert!(g.skip_build_structs);
        let (a, b) = (&f.node_dictionary, &g.node_dictionary);
        assert_eq!(a.nodes, b.nodes);
        assert_eq!(a.links, b.links);
        assert_eq!(a.junctions, b.junctions);
        assert_eq!(a.junction_refs, b.junction_refs);
        assert_eq!(a.junction_heightmap_bytes, b.junction_heightmap_bytes);
        assert_eq!(
            (a.nodes_count_vehicle, a.nodes_count_ped),
            (b.nodes_count_vehicle, b.nodes_count_ped)
        );
        // xml again is identical
        assert_eq!(ynd_to_xml(&g), xml);
        // and bytes can be built from the XML
        let bytes = xml_to_ynd_bytes(&xml).unwrap();
        let raw = cw_resource::builder::parse_rsc7(&bytes).unwrap();
        let h = YndFile::from_resource(&raw).unwrap();
        assert_eq!(h.node_dictionary.nodes, a.nodes);
    }

    #[test]
    fn empty_dictionary() {
        let f = YndFile::default();
        let xml = ynd_to_xml(&f);
        assert!(xml.contains(" <Nodes />\r\n"));
        assert!(xml.contains(" <JunctionRefs />\r\n"));
        let g = xml_to_ynd(&xml).unwrap();
        assert!(g.nodes.is_empty());
    }
}
