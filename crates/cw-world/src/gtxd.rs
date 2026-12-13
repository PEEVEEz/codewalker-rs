//! Parent texture dictionary relationships (`GtxdFile.cs` and the `txdRelationships` of
//! `vehicles.meta`).

use cw_core::Result;
use cw_meta::RbfFile;
use cw_meta::rbf::{RbfNode, RbfStructure};

/// Decode UTF-8 text, skipping a byte order mark (`TextUtil.GetUTF8Text`).
pub fn utf8_text(data: &[u8]) -> String {
    let d = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
    String::from_utf8_lossy(d).into_owned()
}

/// Child texture dictionary -> parent texture dictionary pairs in file order; the first parent of
/// a child wins (`TxdRelationships`).
pub type TxdRelationships = Vec<(String, String)>;

fn push_unique(out: &mut TxdRelationships, child: String, parent: String) {
    if parent.is_empty() || child.is_empty() {
        return;
    }
    if !out.iter().any(|(c, _)| *c == child) {
        out.push((child, parent));
    }
}

fn rbf_string(item: &RbfNode) -> String {
    match item {
        RbfNode::Structure(s) => match s.children.first() {
            Some(RbfNode::Bytes(b)) => b
                .iter()
                .take_while(|&&c| c != 0)
                .map(|&c| c as char)
                .collect(),
            Some(RbfNode::String { value, .. }) => value.clone(),
            _ => String::new(),
        },
        RbfNode::String { value, .. } => value.clone(),
        _ => String::new(),
    }
}

fn from_rbf(root: &RbfStructure) -> TxdRelationships {
    let mut out = Vec::new();
    for child in &root.children {
        let RbfNode::Structure(cs) = child else {
            continue;
        };
        if cs.name != "txdRelationships" {
            continue;
        }
        for txdrel in &cs.children {
            let RbfNode::Structure(rs) = txdrel else {
                continue;
            };
            if rs.name != "item" {
                continue;
            }
            let (mut parent, mut child) = (String::new(), String::new());
            for item in &rs.children {
                match item.name() {
                    Some("parent") => parent = rbf_string(item),
                    Some("child") => child = rbf_string(item),
                    _ => {}
                }
            }
            push_unique(&mut out, child, parent);
        }
    }
    out
}

fn from_xml_path(xml: &str, root_name: &str, list_path: &[&str]) -> Result<TxdRelationships> {
    let doc = roxmltree::Document::parse_with_options(
        xml.trim_start_matches('\u{feff}'),
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .map_err(|e| cw_core::Error::invalid(format!("xml: {e}")))?;
    let root = doc.root_element();
    let mut out = Vec::new();
    if root.tag_name().name() != root_name {
        return Ok(out);
    }
    let mut cur = root;
    for name in list_path {
        match cur
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == *name)
        {
            Some(n) => cur = n,
            None => return Ok(out),
        }
    }
    for item in cur
        .children()
        .filter(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case("item"))
    {
        let text = |n: &str| {
            item.children()
                .find(|c| c.is_element() && c.tag_name().name() == n)
                .map(|c| c.text().unwrap_or("").trim().to_string())
                .unwrap_or_default()
        };
        push_unique(&mut out, text("child"), text("parent"));
    }
    Ok(out)
}

/// Parse a `gtxd.ymt` / `mph4_gtxd.ymt` (RBF) or `gtxd.meta` (XML) file. `name_lower` is the
/// lowercase entry name; unknown formats give an empty list.
pub fn parse_gtxd(name_lower: &str, data: &[u8]) -> Result<TxdRelationships> {
    if name_lower.ends_with(".ymt") {
        if RbfFile::is_rbf(data) {
            let rbf = RbfFile::from_bytes(data)?;
            if rbf.root.name == "CMapParentTxds" {
                return Ok(from_rbf(&rbf.root));
            }
        }
        return Ok(Vec::new());
    }
    if name_lower.ends_with(".meta") {
        return from_xml_path(&utf8_text(data), "CMapParentTxds", &["txdRelationships"]);
    }
    Ok(Vec::new())
}

/// The `txdRelationships` of a `vehicles.meta` (`CVehicleModelInfo__InitDataList`).
pub fn parse_vehicles_txd_relationships(data: &[u8]) -> Result<TxdRelationships> {
    from_xml_path(
        &utf8_text(data),
        "CVehicleModelInfo__InitDataList",
        &["txdRelationships"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_relationships() {
        let xml = "\u{feff}<?xml version=\"1.0\"?><CMapParentTxds><txdRelationships>\
            <Item><parent>a</parent><child>b</child></Item>\
            <item><parent>c</parent><child>b</child></item>\
            <Item><parent>c</parent><child>d</child></Item>\
            <Item><parent></parent><child>e</child></Item>\
            </txdRelationships></CMapParentTxds>";
        let r = parse_gtxd("gtxd.meta", xml.as_bytes()).unwrap();
        assert_eq!(
            r,
            vec![
                ("b".to_string(), "a".to_string()),
                ("d".to_string(), "c".to_string())
            ]
        );
        assert!(parse_gtxd("gtxd.ymt", b"not rbf").unwrap().is_empty());
    }

    #[test]
    fn vehicles_relationships() {
        let xml = "<CVehicleModelInfo__InitDataList><txdRelationships>\
            <Item><parent>vehshare</parent><child>adder</child></Item>\
            </txdRelationships></CVehicleModelInfo__InitDataList>";
        let r = parse_vehicles_txd_relationships(xml.as_bytes()).unwrap();
        assert_eq!(r, vec![("adder".to_string(), "vehshare".to_string())]);
    }
}
