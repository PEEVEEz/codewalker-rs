//! RBF writing (`RbfFile.Save`) and XML import (`XmlRbf.cs`).

use std::collections::HashMap;

use cw_core::{Error, Result};
use roxmltree::Node;

use crate::rbf::{RbfFile, RbfNode, RbfStructure};
use crate::xml_util::{parse_doc, parse_float};

const RBF_IDENT: i32 = 0x3046_4252;

struct Writer {
    out: Vec<u8>,
    descriptors: HashMap<String, usize>,
}

fn ascii(s: &str) -> Vec<u8> {
    s.chars()
        .map(|c| if (c as u32) < 128 { c as u8 } else { b'?' })
        .collect()
}

impl Writer {
    /// `WriteRecordId`: descriptor index (new names are registered and written once).
    fn record_id(&mut self, name: &str, data_type: u8) {
        let next = self.descriptors.len();
        let (idx, is_new) = match self.descriptors.get(name) {
            Some(&i) => (i, false),
            None => {
                self.descriptors.insert(name.to_string(), next);
                (next, true)
            }
        };
        self.out.push(idx as u8);
        self.out.push(data_type);
        if is_new {
            let n = ascii(name);
            self.out.extend_from_slice(&(n.len() as u16).to_le_bytes());
            self.out.extend_from_slice(&n);
        }
    }

    fn node(&mut self, n: &RbfNode) {
        match n {
            RbfNode::Bytes(b) => {
                self.out.extend_from_slice(&[0xFD, 0xFF]);
                self.out.extend_from_slice(&(b.len() as i32).to_le_bytes());
                self.out.extend_from_slice(b);
            }
            RbfNode::Uint32 { name, value } => {
                self.record_id(name, 0x10);
                self.out.extend_from_slice(&value.to_le_bytes());
            }
            RbfNode::Boolean { name, value } => {
                self.record_id(name, if *value { 0x20 } else { 0x30 });
            }
            RbfNode::Float { name, value } => {
                self.record_id(name, 0x40);
                self.out.extend_from_slice(&value.to_le_bytes());
            }
            RbfNode::Float3 { name, x, y, z } => {
                self.record_id(name, 0x50);
                for v in [x, y, z] {
                    self.out.extend_from_slice(&v.to_le_bytes());
                }
            }
            RbfNode::String { name, value } => {
                self.record_id(name, 0x60);
                let b = ascii(value);
                self.out.extend_from_slice(&(b.len() as i16).to_le_bytes());
                self.out.extend_from_slice(&b);
            }
            RbfNode::Structure(s) => self.structure(s),
        }
    }

    fn structure(&mut self, s: &RbfStructure) {
        self.record_id(&s.name, 0);
        self.out.extend_from_slice(&[0u8; 4]);
        self.out
            .extend_from_slice(&(s.attributes.len() as i16).to_le_bytes());
        for a in &s.attributes {
            self.node(a);
        }
        for c in &s.children {
            self.node(c);
        }
        self.out.extend_from_slice(&[0xFF, 0xFF]);
    }
}

impl RbfFile {
    /// Serialise as an RBF file (`RbfFile.Save`).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Writer {
            out: Vec::new(),
            descriptors: HashMap::new(),
        };
        w.out.extend_from_slice(&RBF_IDENT.to_le_bytes());
        w.structure(&self.root);
        w.out
    }
}

fn value_node(name: &str, val: &str) -> RbfNode {
    let name = name.to_string();
    if val == "True" {
        RbfNode::Boolean { name, value: true }
    } else if val == "False" {
        RbfNode::Boolean { name, value: false }
    } else if let Some(h) = val.strip_prefix("0x") {
        RbfNode::Uint32 {
            name,
            value: u32::from_str_radix(h, 16).unwrap_or(0),
        }
    } else if let Ok(f) = parse_float(val) {
        RbfNode::Float { name, value: f }
    } else {
        RbfNode::String {
            name,
            value: val.to_string(),
        }
    }
}

fn byte_array(text: &str) -> Result<Vec<u8>> {
    text.split_ascii_whitespace()
        .map(|t| {
            t.parse::<u8>()
                .map_err(|_| Error::invalid(format!("bad byte value {t:?}")))
        })
        .collect()
}

fn ushort_array(text: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for t in text.split_ascii_whitespace() {
        let v: u16 = t
            .parse()
            .map_err(|_| Error::invalid(format!("bad ushort value {t:?}")))?;
        out.extend_from_slice(&v.to_le_bytes());
    }
    Ok(out)
}

fn text_bytes(s: &str) -> Vec<u8> {
    let mut b = ascii(s);
    b.push(0);
    b
}

fn traverse_element(xml: &str, el: Node<'_, '_>) -> Result<RbfNode> {
    let name = el.tag_name().name();
    let attrs: Vec<_> = el.attributes().collect();
    if let Some(v) = el.attribute("value")
        && !v.is_empty()
    {
        return Ok(value_node(name, v));
    }
    if el.attribute("value").is_none()
        && attrs.len() == 3
        && el.attribute("x").is_some()
        && el.attribute("y").is_some()
        && el.attribute("z").is_some()
    {
        let f = |k: &str| {
            el.attribute(k)
                .and_then(|s| parse_float(s).ok())
                .unwrap_or(0.0)
        };
        return Ok(RbfNode::Float3 {
            name: name.to_string(),
            x: f("x"),
            y: f("y"),
            z: f("z"),
        });
    }
    let has_elem_child = el.children().any(|c| c.is_element());
    if el.attribute("value").is_none() && !has_elem_child && attrs.is_empty() {
        // Text only element (`<a></a>` counts, `<a/>` does not).
        let self_closing = xml.get(el.range()).is_some_and(|s| s.ends_with("/>"));
        if !self_closing {
            let text: String = el
                .children()
                .filter(|c| c.is_text())
                .filter_map(|c| c.text())
                .collect();
            let text = if text.trim().is_empty() {
                ""
            } else {
                text.as_str()
            };
            return Ok(RbfNode::Structure(RbfStructure {
                name: name.to_string(),
                children: vec![RbfNode::Bytes(text_bytes(text))],
                attributes: Vec::new(),
            }));
        }
    }
    let mut s = RbfStructure {
        name: name.to_string(),
        ..Default::default()
    };
    for c in el.children() {
        if c.is_element() {
            s.children.push(traverse_element(xml, c)?);
        } else if c.is_text() {
            let t = c.text().unwrap_or("");
            if t.trim().is_empty() {
                continue;
            }
            let bytes = match el.attribute("content") {
                Some("char_array") => Some(byte_array(t)?),
                Some("short_array") => Some(ushort_array(t)?),
                Some(_) => None,
                None => Some(text_bytes(t)),
            };
            if let Some(b) = bytes {
                s.children.push(RbfNode::Bytes(b));
            }
        }
    }
    for a in attrs {
        s.attributes.push(value_node(a.name(), a.value()));
    }
    Ok(RbfNode::Structure(s))
}

/// Parse RBF XML (`XmlRbf.GetRbf`).
pub fn xml_to_rbf(xml: &str) -> Result<RbfFile> {
    let doc = parse_doc(xml)?;
    match traverse_element(xml.trim_start_matches('\u{feff}'), doc.root_element())? {
        RbfNode::Structure(root) => Ok(RbfFile { root }),
        _ => Err(Error::invalid("RBF XML root must be a structure")),
    }
}

/// RBF XML -> RBF file bytes.
pub fn xml_to_rbf_bytes(xml: &str) -> Result<Vec<u8>> {
    Ok(xml_to_rbf(xml)?.to_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::rbf_to_xml;

    #[test]
    fn rbf_xml_roundtrip() {
        let rbf = RbfFile {
            root: RbfStructure {
                name: "root".into(),
                attributes: vec![RbfNode::String {
                    name: "type".into(),
                    value: "x".into(),
                }],
                children: vec![
                    RbfNode::Float {
                        name: "f".into(),
                        value: 1.5,
                    },
                    RbfNode::Uint32 {
                        name: "u".into(),
                        value: 0xAB,
                    },
                    RbfNode::Boolean {
                        name: "b".into(),
                        value: true,
                    },
                    RbfNode::Float3 {
                        name: "v".into(),
                        x: 1.0,
                        y: 2.0,
                        z: 3.0,
                    },
                    RbfNode::Structure(RbfStructure {
                        name: "t".into(),
                        children: vec![RbfNode::Bytes(b"hello\0".to_vec())],
                        attributes: vec![],
                    }),
                    RbfNode::Structure(RbfStructure {
                        name: "e".into(),
                        ..Default::default()
                    }),
                ],
            },
        };
        let b = rbf.to_bytes();
        let back = RbfFile::from_bytes(&b).unwrap();
        assert_eq!(back.root, rbf.root);
        let xml = rbf_to_xml(&back);
        let b2 = xml_to_rbf_bytes(&xml).unwrap();
        let back2 = RbfFile::from_bytes(&b2).unwrap();
        assert_eq!(rbf_to_xml(&back2), xml);
    }
}
