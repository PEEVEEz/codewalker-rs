//! Population zones (`popzone.ipl`), port of `CodeWalker.Core/World/PopZones.cs` (file parsing).

use std::collections::BTreeMap;

use cw_core::hash::joaat_lower;
use glam::Vec3;

/// One zone box.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PopZoneBox {
    /// Zone id (first column).
    pub id: String,
    /// Box minimum.
    pub min: Vec3,
    /// Box maximum.
    pub max: Vec3,
    /// Name label (e.g. `ROCKF`).
    pub name_label: String,
    /// Unknown value (last column).
    pub unk_val: f32,
}

impl PopZoneBox {
    /// Parse a line of the `zone` section (`id, minx, miny, minz, maxx, maxy, maxz, label, val`).
    pub fn parse(line: &str) -> Option<Self> {
        let p: Vec<&str> = line.split(',').map(str::trim).collect();
        if p.len() < 9 {
            return None;
        }
        let f = |s: &str| s.parse::<f32>().unwrap_or(0.0);
        Some(Self {
            id: p[0].to_string(),
            min: Vec3::new(f(p[1]), f(p[2]), f(p[3])),
            max: Vec3::new(f(p[4]), f(p[5]), f(p[6])),
            name_label: p[7].to_string(),
            unk_val: f(p[8]),
        })
    }
}

/// All boxes sharing a name label.
#[derive(Clone, Debug, Default)]
pub struct PopZone {
    /// Name label.
    pub name_label: String,
    /// Display name (GXT lookup, filled by the caller), empty when unknown.
    pub name: String,
    /// Boxes.
    pub boxes: Vec<PopZoneBox>,
}

impl PopZone {
    /// Display colour of the zone (`PopZones.BuildVertices`): bytes of the label hash, alpha 60.
    pub fn colour(&self) -> [u8; 4] {
        let h = joaat_lower(&self.name_label);
        [(h >> 8) as u8, (h >> 16) as u8, (h >> 24) as u8, 60]
    }
}

/// The parsed `popzone.ipl`.
#[derive(Clone, Debug, Default)]
pub struct PopZones {
    /// Zones by name label.
    pub groups: BTreeMap<String, PopZone>,
}

impl PopZones {
    /// Parse the ipl text.
    pub fn parse(text: &str) -> Self {
        let mut groups: BTreeMap<String, PopZone> = BTreeMap::new();
        let mut inzone = false;
        for line in text.split('\n') {
            let l = line.trim();
            if l == "zone" {
                inzone = true;
            } else if l == "end" {
                inzone = false;
            } else if inzone && let Some(b) = PopZoneBox::parse(l) {
                groups
                    .entry(b.name_label.clone())
                    .or_insert_with(|| PopZone {
                        name_label: b.name_label.clone(),
                        ..Default::default()
                    })
                    .boxes
                    .push(b);
            }
        }
        Self { groups }
    }

    /// Total number of boxes.
    pub fn box_count(&self) -> usize {
        self.groups.values().map(|g| g.boxes.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_zones() {
        let t = "# comment\nzone\nPZ1, -10, -20, -1, 10, 20, 100, ROCKF, 1.5\nPZ2, 0,0,0,1,1,1, ROCKF, 0\nPZ3, 0,0,0,1,1,1, DOWNT, 0\nbad,line\nend\nPZ9, 0,0,0,1,1,1, NOPE, 0\n";
        let z = PopZones::parse(t);
        assert_eq!(z.groups.len(), 2);
        assert_eq!(z.box_count(), 3);
        let r = &z.groups["ROCKF"];
        assert_eq!(r.boxes.len(), 2);
        assert_eq!(r.boxes[0].min, Vec3::new(-10.0, -20.0, -1.0));
        assert_eq!(r.boxes[0].unk_val, 1.5);
        assert_eq!(r.colour()[3], 60);
    }
}
