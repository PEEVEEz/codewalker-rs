//! GXT2 text tables (port of `Gxt2File.cs`): hash -> UTF-8 string.

use std::collections::HashMap;

use cw_core::{DataReader, DataWriter, Error, Result};

/// `"GXT2"` read as a little-endian u32.
pub const GXT2_MAGIC: u32 = 1196971058;

/// One text entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gxt2Entry {
    /// joaat hash of the text key.
    pub hash: u32,
    /// Offset of the string in the file.
    pub offset: u32,
    /// Decoded text.
    pub text: String,
}

impl std::fmt::Display for Gxt2Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:08X}: {}", self.hash, self.text)
    }
}

/// A GXT2 file.
#[derive(Clone, Debug, Default)]
pub struct Gxt2File {
    /// Entries in file order.
    pub text_entries: Vec<Gxt2Entry>,
}

impl Gxt2File {
    /// Parse a GXT2 file. Fails on a bad magic number or truncated data.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let mut r = DataReader::new(data);
        let magic = r.u32()?;
        if magic != GXT2_MAGIC {
            return Err(Error::BadMagic {
                expected: "GXT2",
                found: magic,
            });
        }
        let count = r.u32()? as usize;
        // Each entry is 8 bytes; reject absurd counts before allocating.
        if count > r.remaining() / 8 {
            return Err(Error::invalid("GXT2 entry count exceeds file size"));
        }
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let hash = r.u32()?;
            let offset = r.u32()?;
            entries.push(Gxt2Entry {
                hash,
                offset,
                text: String::new(),
            });
        }
        let magic2 = r.u32()?;
        if magic2 != GXT2_MAGIC {
            return Err(Error::BadMagic {
                expected: "GXT2",
                found: magic2,
            });
        }
        let endpos = r.u32()? as usize;

        for e in &mut entries {
            let start = e.offset as usize;
            let mut buf = Vec::new();
            let mut idx = start;
            // C#: read a byte, then loop while (b != 0 && position-after-read < endpos).
            loop {
                let b = *data.get(idx).ok_or(Error::Eof {
                    offset: idx as u64,
                    needed: 1,
                    len: data.len(),
                })?;
                if b == 0 || idx + 1 >= endpos {
                    break;
                }
                buf.push(b);
                idx += 1;
            }
            e.text = String::from_utf8_lossy(&buf).into_owned();
        }
        Ok(Self {
            text_entries: entries,
        })
    }

    /// Serialise to the GXT2 binary format (C# `Save`).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = DataWriter::new();
        let mut offset = 16 + self.text_entries.len() as u32 * 8;
        w.u32(GXT2_MAGIC);
        w.u32(self.text_entries.len() as u32);
        for e in &self.text_entries {
            w.u32(e.hash);
            w.u32(offset);
            offset += e.text.len() as u32 + 1;
        }
        w.u32(GXT2_MAGIC);
        w.u32(offset);
        for e in &self.text_entries {
            w.cstring(&e.text);
        }
        w.into_inner()
    }

    /// Text export, one `0xHHHHHHHH = text` line per entry (C# `ToText`).
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for e in &self.text_entries {
            s.push_str(&format!("0x{:08X} = {}\n", e.hash, e.text));
        }
        s
    }

    /// Parse the text export format (C# `FromText`); entries are sorted by hash.
    pub fn from_text(text: &str) -> Self {
        let mut entries = Vec::new();
        for line in text.split('\n').filter(|l| !l.is_empty()) {
            let line = line.trim();
            if line.len() < 13 {
                continue;
            }
            let Some(hex) = line.get(2..10) else { continue };
            let Ok(hash) = u32::from_str_radix(hex, 16) else {
                continue;
            };
            let text = line.get(13..).unwrap_or("").to_string();
            entries.push(Gxt2Entry {
                hash,
                offset: 0,
                text,
            });
        }
        entries.sort_by_key(|e| e.hash);
        Self {
            text_entries: entries,
        }
    }

    /// Look up the text for a hash (first match).
    pub fn get(&self, hash: u32) -> Option<&str> {
        self.text_entries
            .iter()
            .find(|e| e.hash == hash)
            .map(|e| e.text.as_str())
    }

    /// Build a hash -> text map.
    pub fn to_map(&self) -> HashMap<u32, String> {
        self.text_entries
            .iter()
            .map(|e| (e.hash, e.text.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::joaat;

    fn sample() -> Gxt2File {
        Gxt2File {
            text_entries: vec![
                Gxt2Entry {
                    hash: joaat("HELLO"),
                    offset: 0,
                    text: "Hello world".into(),
                },
                Gxt2Entry {
                    hash: joaat("UMLAUT"),
                    offset: 0,
                    text: "Caf\u{e9}".into(),
                },
            ],
        }
    }

    #[test]
    fn roundtrip() {
        let bytes = sample().to_bytes();
        let f = Gxt2File::from_bytes(&bytes).unwrap();
        assert_eq!(f.text_entries.len(), 2);
        assert_eq!(f.get(joaat("HELLO")), Some("Hello world"));
        assert_eq!(f.get(joaat("UMLAUT")), Some("Caf\u{e9}"));
        assert_eq!(f.text_entries[0].offset, 32);
        assert_eq!(f.get(1), None);
    }

    #[test]
    fn text_export() {
        let f = Gxt2File {
            text_entries: vec![Gxt2Entry {
                hash: 0xAB,
                offset: 0,
                text: "x y".into(),
            }],
        };
        assert_eq!(f.to_text(), "0x000000AB = x y\n");
        let g = Gxt2File::from_text("0x000000AB = x y\r\n0x00000001 = first\n");
        assert_eq!(g.text_entries.len(), 2);
        assert_eq!(g.text_entries[0].hash, 1);
        assert_eq!(g.text_entries[1].text, "x y");
    }

    #[test]
    fn bad_input() {
        assert!(Gxt2File::from_bytes(b"NOPE\0\0\0\0").is_err());
        let mut b = sample().to_bytes();
        b.truncate(20);
        assert!(Gxt2File::from_bytes(&b).is_err());
        // huge count must not allocate / panic
        let mut h = Vec::new();
        h.extend_from_slice(&GXT2_MAGIC.to_le_bytes());
        h.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(Gxt2File::from_bytes(&h).is_err());
    }
}
