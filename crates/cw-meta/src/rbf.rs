//! RBF files (`Rbf.cs`): "RBF0" binary XML.

use cw_core::{DataReader, Error, Result};

/// `RBF0` magic read as a little-endian i32.
const RBF_IDENT: i32 = 0x3046_4252;

/// A node of the RBF tree.
#[derive(Clone, Debug, PartialEq)]
pub enum RbfNode {
    /// Raw bytes child (data type marker `0xFD`); has no name.
    Bytes(Vec<u8>),
    /// 32-bit unsigned integer value.
    Uint32 { name: String, value: u32 },
    /// Boolean (types 0x20 = true, 0x30 = false).
    Boolean { name: String, value: bool },
    /// 32-bit float.
    Float { name: String, value: f32 },
    /// Three floats.
    Float3 {
        name: String,
        x: f32,
        y: f32,
        z: f32,
    },
    /// String value.
    String { name: String, value: String },
    /// Nested structure (element).
    Structure(RbfStructure),
}

impl RbfNode {
    /// Node name (`None` for raw bytes).
    pub fn name(&self) -> Option<&str> {
        match self {
            RbfNode::Bytes(_) => None,
            RbfNode::Uint32 { name, .. }
            | RbfNode::Boolean { name, .. }
            | RbfNode::Float { name, .. }
            | RbfNode::Float3 { name, .. }
            | RbfNode::String { name, .. } => Some(name),
            RbfNode::Structure(s) => Some(&s.name),
        }
    }
}

/// An RBF element: attributes (the first `PendingAttributes` primitive children) and children.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RbfStructure {
    pub name: String,
    pub children: Vec<RbfNode>,
    pub attributes: Vec<RbfNode>,
}

impl RbfStructure {
    /// First child with this name.
    pub fn find_child(&self, name: &str) -> Option<&RbfNode> {
        self.children.iter().find(|c| c.name() == Some(name))
    }
    /// Attribute with this name.
    pub fn find_attribute(&self, name: &str) -> Option<&RbfNode> {
        self.attributes.iter().find(|c| c.name() == Some(name))
    }
}

/// A parsed RBF file.
#[derive(Clone, Debug, Default)]
pub struct RbfFile {
    /// Root element.
    pub root: RbfStructure,
}

struct Descriptor {
    name: String,
    ty: u8,
}

struct Frame {
    node: RbfStructure,
    pending_attrs: i32,
}

impl Frame {
    fn add(&mut self, v: RbfNode) {
        if self.pending_attrs > 0 {
            self.pending_attrs -= 1;
            self.node.attributes.push(v);
        } else {
            self.node.children.push(v);
        }
    }
}

impl RbfFile {
    /// True when the data starts with the `RBF0` identifier (`IsRBF`).
    pub fn is_rbf(data: &[u8]) -> bool {
        data.len() >= 4 && i32::from_le_bytes([data[0], data[1], data[2], data[3]]) == RBF_IDENT
    }

    /// Parse an RBF file.
    pub fn from_bytes(data: &[u8]) -> Result<RbfFile> {
        let mut r = DataReader::new(data);
        if r.i32()? != RBF_IDENT {
            return Err(Error::invalid("The file identifier does not match."));
        }
        let mut descriptors: Vec<Descriptor> = Vec::new();
        let mut stack: Vec<Frame> = Vec::new();
        let mut current: Option<Frame> = None;

        while r.position() < r.len() {
            let descriptor_index = r.u8()?;
            if descriptor_index == 0xFF {
                // close tag
                let b = r.u8()?;
                if b != 0xFF {
                    return Err(Error::invalid(format!("Expected 0xFF but was {b:02X}")));
                }
                match stack.pop() {
                    Some(mut parent) => {
                        let finished = current
                            .take()
                            .ok_or_else(|| Error::invalid("unbalanced RBF close tag"))?;
                        parent.add(RbfNode::Structure(finished.node));
                        current = Some(parent);
                    }
                    None => {
                        if r.position() != r.len() {
                            return Err(Error::invalid("Expected end of stream but was not."));
                        }
                        let root = current
                            .take()
                            .ok_or_else(|| Error::invalid("RBF has no root element"))?;
                        return Ok(RbfFile { root: root.node });
                    }
                }
            } else if descriptor_index == 0xFD {
                let b = r.u8()?;
                if b != 0xFF {
                    return Err(Error::invalid(format!("Expected 0xFF but was {b:02X}")));
                }
                let len = r.i32()?;
                if len < 0 {
                    return Err(Error::invalid("negative RBF byte length"));
                }
                let bytes = r.bytes(len as usize)?.to_vec();
                current
                    .as_mut()
                    .ok_or_else(|| Error::invalid("RBF bytes outside element"))?
                    .add(RbfNode::Bytes(bytes));
            } else {
                let data_type = r.u8()?;
                let idx = descriptor_index as usize;
                if idx == descriptors.len() {
                    let name_len = r.i16()?;
                    if name_len < 0 {
                        return Err(Error::invalid("negative RBF name length"));
                    }
                    let name_bytes = r.bytes(name_len as usize)?;
                    let name: String = name_bytes.iter().map(|&c| c as char).collect();
                    descriptors.push(Descriptor {
                        name,
                        ty: data_type,
                    });
                } else if idx > descriptors.len() {
                    return Err(Error::invalid("RBF descriptor index out of range"));
                }
                let _ = descriptors[idx].ty;
                let name = descriptors[idx].name.clone();
                match data_type {
                    0 => {
                        // open element
                        let _x1 = r.i16()?;
                        let _x2 = r.i16()?;
                        let pending = r.i16()? as i32;
                        let structure = RbfStructure {
                            name,
                            ..Default::default()
                        };
                        if let Some(cur) = current.take() {
                            stack.push(cur);
                        }
                        current = Some(Frame {
                            node: structure,
                            pending_attrs: pending,
                        });
                    }
                    0x10 => {
                        let v = r.u32()?;
                        add(&mut current, RbfNode::Uint32 { name, value: v })?;
                    }
                    0x20 => add(&mut current, RbfNode::Boolean { name, value: true })?,
                    0x30 => add(&mut current, RbfNode::Boolean { name, value: false })?,
                    0x40 => {
                        let v = r.f32()?;
                        add(&mut current, RbfNode::Float { name, value: v })?;
                    }
                    0x50 => {
                        let (x, y, z) = (r.f32()?, r.f32()?, r.f32()?);
                        add(&mut current, RbfNode::Float3 { name, x, y, z })?;
                    }
                    0x60 => {
                        let len = r.i16()?;
                        if len < 0 {
                            return Err(Error::invalid("negative RBF string length"));
                        }
                        let b = r.bytes(len as usize)?;
                        let value: String = b.iter().map(|&c| c as char).collect();
                        add(&mut current, RbfNode::String { name, value })?;
                    }
                    _ => return Err(Error::unsupported("Unsupported data type.")),
                }
            }
        }
        Err(Error::invalid("Unexpected end of stream."))
    }
}

fn add(current: &mut Option<Frame>, v: RbfNode) -> Result<()> {
    current
        .as_mut()
        .ok_or_else(|| Error::invalid("RBF value outside element"))?
        .add(v);
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use cw_core::DataWriter;

    pub(crate) fn build_test_rbf() -> Vec<u8> {
        let mut w = DataWriter::new();
        w.i32(RBF_IDENT);
        // <root a="5">  <child> <v x y z/> </child> bytes </root>
        // open root: descriptor 0, type 0, name "root"; x1, x2, pending attrs = 1
        w.u8(0);
        w.u8(0);
        w.i16(4);
        w.bytes(b"root");
        w.i16(0);
        w.i16(0);
        w.i16(1);
        // attribute "a" uint32 = 5 : descriptor 1, type 0x10
        w.u8(1);
        w.u8(0x10);
        w.i16(1);
        w.bytes(b"a");
        w.u32(5);
        // open child: descriptor 2
        w.u8(2);
        w.u8(0);
        w.i16(5);
        w.bytes(b"child");
        w.i16(0);
        w.i16(0);
        w.i16(0);
        // float3 "v": descriptor 3, type 0x50
        w.u8(3);
        w.u8(0x50);
        w.i16(1);
        w.bytes(b"v");
        w.f32(1.0);
        w.f32(2.5);
        w.f32(-3.0);
        // close child
        w.u8(0xFF);
        w.u8(0xFF);
        // bool true named "flag": descriptor 4, type 0x20
        w.u8(4);
        w.u8(0x20);
        w.i16(4);
        w.bytes(b"flag");
        // string "s": descriptor 5, type 0x60, value "hi"
        w.u8(5);
        w.u8(0x60);
        w.i16(1);
        w.bytes(b"s");
        w.i16(2);
        w.bytes(b"hi");
        // bytes
        w.u8(0xFD);
        w.u8(0xFF);
        w.i32(3);
        w.bytes(b"ab\0");
        // close root
        w.u8(0xFF);
        w.u8(0xFF);
        w.into_inner()
    }

    #[test]
    fn parses_tree() {
        let data = build_test_rbf();
        assert!(RbfFile::is_rbf(&data));
        let rbf = RbfFile::from_bytes(&data).unwrap();
        let root = &rbf.root;
        assert_eq!(root.name, "root");
        assert_eq!(
            root.attributes,
            vec![RbfNode::Uint32 {
                name: "a".into(),
                value: 5
            }]
        );
        assert_eq!(root.children.len(), 4);
        match &root.children[0] {
            RbfNode::Structure(c) => {
                assert_eq!(c.name, "child");
                assert_eq!(
                    c.children,
                    vec![RbfNode::Float3 {
                        name: "v".into(),
                        x: 1.0,
                        y: 2.5,
                        z: -3.0
                    }]
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(
            root.children[1],
            RbfNode::Boolean {
                name: "flag".into(),
                value: true
            }
        );
        assert_eq!(
            root.children[2],
            RbfNode::String {
                name: "s".into(),
                value: "hi".into()
            }
        );
        assert_eq!(root.children[3], RbfNode::Bytes(b"ab\0".to_vec()));
    }

    #[test]
    fn rejects_bad_magic_and_truncation() {
        assert!(RbfFile::from_bytes(b"XXXX").is_err());
        let mut d = build_test_rbf();
        d.truncate(d.len() - 2);
        assert!(RbfFile::from_bytes(&d).is_err());
    }
}
