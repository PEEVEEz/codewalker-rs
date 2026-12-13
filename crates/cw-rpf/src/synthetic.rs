//! Builder for small unencrypted (or AES encrypted) RPF7 archives, for tests and tools.

use std::io::Write;
use std::sync::Arc;

use cw_core::{DataWriter, Result};
use cw_crypto::GtaKeys;
use flate2::{Compression, write::DeflateEncoder};

enum Node {
    Dir {
        name: String,
        children: Vec<Node>,
    },
    Binary {
        name: String,
        data: Vec<u8>,
        compress: bool,
        encrypt: bool,
    },
    Resource {
        name: String,
        version: u32,
        sys_flags: u32,
        gfx_flags: u32,
        system: Vec<u8>,
        graphics: Vec<u8>,
    },
}

impl Node {
    fn name(&self) -> &str {
        match self {
            Node::Dir { name, .. } | Node::Binary { name, .. } | Node::Resource { name, .. } => {
                name
            }
        }
    }
}

/// Builds an RPF7 archive in memory.
pub struct RpfBuilder {
    root: Vec<Node>,
    encryption: u32,
    keys: Option<Arc<GtaKeys>>,
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut e = DeflateEncoder::new(Vec::new(), Compression::default());
    e.write_all(data).expect("write to vec");
    e.finish().expect("finish")
}

impl Default for RpfBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl RpfBuilder {
    /// New archive with an unencrypted ("OPEN") table of contents.
    pub fn new() -> Self {
        Self {
            root: Vec::new(),
            encryption: 0x4E45504F,
            keys: None,
        }
    }

    /// Encrypt the table of contents (and files flagged `encrypt`) with AES using `keys.aes_key`.
    pub fn aes(mut self, keys: Arc<GtaKeys>) -> Self {
        self.encryption = 0x0FFF_FFF9;
        self.keys = Some(keys);
        self
    }

    fn dir_mut(&mut self, dirs: &[&str]) -> &mut Vec<Node> {
        let mut cur = &mut self.root;
        for d in dirs {
            let pos = cur
                .iter()
                .position(|n| matches!(n, Node::Dir { name, .. } if name == d));
            let pos = match pos {
                Some(p) => p,
                None => {
                    cur.push(Node::Dir {
                        name: d.to_string(),
                        children: Vec::new(),
                    });
                    cur.len() - 1
                }
            };
            cur = match &mut cur[pos] {
                Node::Dir { children, .. } => children,
                _ => unreachable!(),
            };
        }
        cur
    }

    fn split(path: &str) -> (Vec<&str>, &str) {
        let mut parts: Vec<&str> = path.split('/').collect();
        let f = parts.pop().unwrap_or("");
        (parts, f)
    }

    /// Add a binary file at `dir/sub/name`; `compress` stores it deflated.
    pub fn binary(mut self, path: &str, data: &[u8], compress: bool) -> Self {
        let (d, f) = Self::split(path);
        self.dir_mut(&d).push(Node::Binary {
            name: f.into(),
            data: data.to_vec(),
            compress,
            encrypt: false,
        });
        self
    }

    /// Add a compressed, AES encrypted binary file (requires [`RpfBuilder::aes`]).
    pub fn binary_encrypted(mut self, path: &str, data: &[u8]) -> Self {
        let (d, f) = Self::split(path);
        self.dir_mut(&d).push(Node::Binary {
            name: f.into(),
            data: data.to_vec(),
            compress: true,
            encrypt: true,
        });
        self
    }

    /// Add a resource file; `system` / `graphics` are the uncompressed segments.
    pub fn resource(
        mut self,
        path: &str,
        sys_flags: u32,
        gfx_flags: u32,
        system: &[u8],
        graphics: &[u8],
    ) -> Self {
        let (d, f) = Self::split(path);
        let version = crate::flags::get_version_from_flags(sys_flags, gfx_flags);
        self.dir_mut(&d).push(Node::Resource {
            name: f.into(),
            version,
            sys_flags,
            gfx_flags,
            system: system.to_vec(),
            graphics: graphics.to_vec(),
        });
        self
    }

    /// Add an empty directory.
    pub fn dir(mut self, path: &str) -> Self {
        let parts: Vec<&str> = path.split('/').collect();
        self.dir_mut(&parts);
        self
    }

    /// Serialise the archive. `name` is the archive file name (not used for the unencrypted layout).
    pub fn build(&self) -> Result<Vec<u8>> {
        // flatten breadth first so each directory's children are contiguous
        struct Flat<'a> {
            node: Option<&'a Node>,
            name: String,
            first: u32,
            count: u32,
        }
        let mut flat: Vec<Flat> = vec![Flat {
            node: None,
            name: String::new(),
            first: 0,
            count: 0,
        }];
        let mut queue: Vec<(usize, &[Node])> = vec![(0, &self.root[..])];
        let mut qi = 0;
        while qi < queue.len() {
            let (fi, children) = queue[qi];
            qi += 1;
            flat[fi].first = flat.len() as u32;
            flat[fi].count = children.len() as u32;
            for c in children {
                flat.push(Flat {
                    node: Some(c),
                    name: c.name().to_string(),
                    first: 0,
                    count: 0,
                });
                if let Node::Dir { children, .. } = c {
                    queue.push((flat.len() - 1, &children[..]));
                }
            }
        }

        // names table
        let mut names = DataWriter::new();
        let mut name_offsets = Vec::new();
        for f in &flat {
            name_offsets.push(names.len() as u32);
            names.cstring(&f.name);
        }
        let n = flat.len();
        let table_len = 16 + n * 16 + names.len();
        let data_start = table_len.div_ceil(512) * 512;

        // file data
        let mut data = DataWriter::new();
        let mut entries = DataWriter::new();
        for (i, f) in flat.iter().enumerate() {
            let no = name_offsets[i];
            match f.node {
                None | Some(Node::Dir { .. }) => {
                    entries.u32(no);
                    entries.u32(0x7FFF_FF00);
                    entries.u32(f.first);
                    entries.u32(f.count);
                }
                Some(Node::Binary {
                    data: d,
                    compress,
                    encrypt,
                    ..
                }) => {
                    data.align(512);
                    let off_blocks = ((data_start + data.len()) / 512) as u64;
                    let (mut stored, file_size) = if *compress {
                        let c = deflate(d);
                        let l = c.len() as u64;
                        (c, l)
                    } else {
                        (d.clone(), 0)
                    };
                    if *encrypt {
                        let k = self
                            .keys
                            .as_ref()
                            .expect("aes keys required for encrypted file");
                        cw_crypto::encrypt_aes(&mut stored, &k.aes_key);
                    }
                    data.bytes(&stored);
                    let buf: u64 = no as u64 | (file_size << 16) | (off_blocks << 40);
                    entries.u64(buf);
                    entries.u32(d.len() as u32);
                    entries.u32(*encrypt as u32);
                }
                Some(Node::Resource {
                    version,
                    sys_flags,
                    gfx_flags,
                    system,
                    graphics,
                    ..
                }) => {
                    data.align(512);
                    let off_blocks = ((data_start + data.len()) / 512) as u32;
                    let mut all = system.clone();
                    all.extend_from_slice(graphics);
                    let body = deflate(&all);
                    let size = 16 + body.len() as u32;
                    data.bytes(&crate::rsc7::rsc7_header(*version, *sys_flags, *gfx_flags));
                    data.bytes(&body);
                    entries.u16(no as u16);
                    entries.bytes(&size.to_le_bytes()[..3]);
                    let o = off_blocks | 0x80_0000;
                    entries.bytes(&o.to_le_bytes()[..3]);
                    entries.u32(*sys_flags);
                    entries.u32(*gfx_flags);
                }
            }
        }

        let mut entries = entries.into_inner();
        let mut names = names.into_inner();
        if let Some(k) = &self.keys {
            cw_crypto::encrypt_aes(&mut entries, &k.aes_key);
            cw_crypto::encrypt_aes(&mut names, &k.aes_key);
        }
        let mut out = DataWriter::new();
        out.u32(0x5250_4637);
        out.u32(n as u32);
        out.u32(names.len() as u32);
        out.u32(self.encryption);
        out.bytes(&entries);
        out.bytes(&names);
        while out.len() < data_start {
            out.u8(0);
        }
        out.bytes(&data.into_inner());
        Ok(out.into_inner())
    }

    /// Embed this archive as a nested `.rpf` binary file (stored uncompressed) in another builder.
    pub fn nest_into(self, parent: RpfBuilder, path: &str) -> Result<RpfBuilder> {
        let bytes = self.build()?;
        Ok(parent.binary(path, &bytes, false))
    }
}
