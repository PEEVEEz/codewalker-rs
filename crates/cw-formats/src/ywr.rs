//! Waypoint recordings (`*.ywr`, port of `WaypointRecord.cs`).

use cw_core::glam::Vec3;
use cw_core::{RawResource, Result};
use cw_resource::{ResCursor, ResRead, ResourceFileBase, ResourceReader};

/// One waypoint (`WaypointRecordEntry`, 20 bytes).
#[derive(Clone, Copy, Debug, Default)]
pub struct WaypointRecordEntry {
    /// Position.
    pub position: Vec3,
    /// Unknown.
    pub unk0: u16,
    /// Unknown.
    pub unk1: u16,
    /// Unknown.
    pub unk2: u16,
    /// Unknown.
    pub unk3: u16,
}

impl ResRead for WaypointRecordEntry {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            position: c.vec3()?,
            unk0: c.u16()?,
            unk1: c.u16()?,
            unk2: c.u16()?,
            unk3: c.u16()?,
        })
    }
}

/// A parsed YWR file (`WaypointRecordList`).
#[derive(Clone, Debug, Default)]
pub struct YwrFile {
    /// Waypoints.
    pub entries: Vec<WaypointRecordEntry>,
}

impl YwrFile {
    /// Parse a YWR resource.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let r = ResourceReader::new(res);
        let mut c = r.root();
        let _base: ResourceFileBase = c.read()?;
        c.skip(8); // Unknown_10h, Unknown_14h
        let ptr = c.u64()?;
        let count = c.u32()? as usize;
        let entries = if ptr == 0 || count == 0 {
            Vec::new()
        } else {
            r.read_array::<WaypointRecordEntry>(ptr, count)?
        };
        Ok(Self { entries })
    }

    /// XML like `YwrXml.GetXml`.
    pub fn to_xml(&self) -> String {
        let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        if self.entries.is_empty() {
            s.push_str("<WaypointRecordList />\n");
            return s;
        }
        s.push_str("<WaypointRecordList>\n");
        for e in &self.entries {
            s.push_str(&format!(
                "  <Item>\n    <Position x=\"{}\" y=\"{}\" z=\"{}\" />\n    <Unk0 value=\"{}\" />\n    <Unk1 value=\"{}\" />\n    <Unk2 value=\"{}\" />\n    <Unk3 value=\"{}\" />\n  </Item>\n",
                e.position.x, e.position.y, e.position.z, e.unk0, e.unk1, e.unk2, e.unk3
            ));
        }
        s.push_str("</WaypointRecordList>\n");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::DataWriter;

    #[test]
    fn parse_ywr() {
        let mut w = DataWriter::new();
        w.u32(0);
        w.u32(1);
        w.u64(0);
        w.u64(0); // unk 10/14
        w.u64(0x5000_0030);
        w.u32(2);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        for i in 0..2 {
            w.f32(i as f32);
            w.f32(1.0);
            w.f32(2.0);
            w.u16(1);
            w.u16(2);
            w.u16(3);
            w.u16(4);
        }
        let res = RawResource {
            version: 1,
            system: w.into_inner(),
            graphics: Vec::new(),
        };
        let y = YwrFile::from_resource(&res).unwrap();
        assert_eq!(y.entries.len(), 2);
        assert_eq!(y.entries[1].position.x, 1.0);
        assert_eq!(y.entries[1].unk3, 4);
    }
}
