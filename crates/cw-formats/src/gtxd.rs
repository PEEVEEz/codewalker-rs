//! `gtxd.ymt` / `gtxd.meta` parent texture dictionary relations (port of `GtxdFile.cs`).
//!
//! The file is a `CMapParentTxds` document with a `txdRelationships` list of `item`s, each with a
//! `parent` and `child` texture dictionary name. It is binary (RBF) in the base game and XML in
//! some DLC packs. The result maps child dictionary name to parent dictionary name.

use std::collections::BTreeMap;

use cw_core::{Error, Result};
use cw_meta::RbfFile;
use cw_meta::rbf::{RbfNode, RbfStructure};

/// Parent texture dictionary relations.
#[derive(Clone, Debug, Default)]
pub struct GtxdFile {
    /// Child texture dictionary name -> parent texture dictionary name (first definition wins).
    pub txd_relationships: BTreeMap<String, String>,
}

fn bytes_text(b: &[u8]) -> String {
    b.iter()
        .filter(|&&c| c != 0)
        .map(|&c| c as char)
        .collect::<String>()
}

/// Text value of an RBF structure (`item.Children[0] as RbfBytes`, also tolerating string nodes).
fn struct_text(s: &RbfStructure) -> String {
    for c in &s.children {
        match c {
            RbfNode::Bytes(b) => return bytes_text(b),
            RbfNode::String { value, .. } => return value.clone(),
            _ => {}
        }
    }
    for a in &s.attributes {
        if let RbfNode::String { value, .. } = a {
            return value.clone();
        }
    }
    String::new()
}

impl GtxdFile {
    /// Parse a gtxd file: RBF (`.ymt`) or XML (`.meta`), detected from the content.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        if RbfFile::is_rbf(data) {
            let rbf = RbfFile::from_bytes(data)?;
            if rbf.root.name != "CMapParentTxds" {
                return Err(Error::invalid(format!(
                    "not a CMapParentTxds file (root is {})",
                    rbf.root.name
                )));
            }
            return Ok(Self::from_rbf(&rbf.root));
        }
        let text = String::from_utf8_lossy(data);
        Self::from_xml(text.trim_start_matches('\u{feff}'))
    }

    /// Read the relations from the root structure of an RBF file.
    pub fn from_rbf(root: &RbfStructure) -> Self {
        let mut out = Self::default();
        for child in &root.children {
            let RbfNode::Structure(list) = child else {
                continue;
            };
            if list.name != "txdRelationships" {
                continue;
            }
            for item in &list.children {
                let RbfNode::Structure(item) = item else {
                    continue;
                };
                if item.name != "item" {
                    continue;
                }
                let (mut parent, mut child) = (String::new(), String::new());
                for f in &item.children {
                    if let RbfNode::Structure(f) = f {
                        match f.name.as_str() {
                            "parent" => parent = struct_text(f),
                            "child" => child = struct_text(f),
                            _ => {}
                        }
                    }
                }
                if !parent.is_empty() && !child.is_empty() {
                    out.txd_relationships.entry(child).or_insert(parent);
                }
            }
        }
        out
    }

    /// Read the relations from an XML `CMapParentTxds` document.
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = roxmltree::Document::parse(xml)
            .map_err(|e| Error::invalid(format!("gtxd xml: {e}")))?;
        let mut out = Self::default();
        let root = doc.root_element();
        for list in root
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "txdRelationships")
        {
            for item in list
                .children()
                .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("item"))
            {
                let text = |name: &str| {
                    item.children()
                        .find(|n| n.is_element() && n.tag_name().name() == name)
                        .and_then(|n| n.text())
                        .unwrap_or("")
                        .trim()
                        .to_string()
                };
                let (parent, child) = (text("parent"), text("child"));
                if !parent.is_empty() && !child.is_empty() {
                    out.txd_relationships.entry(child).or_insert(parent);
                }
            }
        }
        Ok(out)
    }

    /// Chain of parents of a dictionary (nearest first), guarding against cycles.
    pub fn parent_chain(&self, child: &str) -> Vec<String> {
        let mut chain = Vec::new();
        let mut cur = child.to_string();
        while let Some(p) = self.txd_relationships.get(&cur) {
            if chain.contains(p) || chain.len() > 64 {
                break;
            }
            chain.push(p.clone());
            cur = p.clone();
        }
        chain
    }

    /// Direct children of a dictionary.
    pub fn children_of(&self, parent: &str) -> Vec<&str> {
        self.txd_relationships
            .iter()
            .filter(|(_, p)| p.as_str() == parent)
            .map(|(c, _)| c.as_str())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_relations() {
        let xml = r#"<?xml version="1.0"?><CMapParentTxds><txdRelationships>
            <Item><parent>a</parent><child>b</child></Item>
            <Item><parent>b</parent><child>c</child></Item>
            <Item><parent>x</parent><child>b</child></Item>
        </txdRelationships></CMapParentTxds>"#;
        let g = GtxdFile::from_xml(xml).unwrap();
        assert_eq!(g.txd_relationships.len(), 2);
        assert_eq!(g.txd_relationships["b"], "a");
        assert_eq!(g.parent_chain("c"), vec!["b", "a"]);
        assert_eq!(g.children_of("a"), vec!["b"]);
    }
}
