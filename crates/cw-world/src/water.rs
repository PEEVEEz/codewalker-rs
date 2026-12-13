//! Water quads from `water.xml` (port of `CodeWalker.Core/World/Water.cs`).
//!
//! `water.xml` lists axis aligned water quads (with a Z level and four corner alphas), calming
//! quads (wave dampening areas) and wave quads (wave amplitude and direction).

use cw_core::glam::{Quat, Vec3};
use cw_rpf::RpfManager;

/// Game path of the base water file.
pub const WATER_XML: &str = "common.rpf\\data\\levels\\gta5\\water.xml";
/// Game path of the heist island water file (loaded with DLC enabled).
pub const WATER_HEISTISLAND_XML: &str =
    "update\\update.rpf\\common\\data\\levels\\gta5\\water_heistisland.xml";

/// Shared part of all quad kinds.
#[derive(Clone, Copy, Debug, Default)]
pub struct QuadBounds {
    /// Index in the xml list (per file).
    pub xml_node_index: usize,
    /// Minimum X.
    pub min_x: f32,
    /// Maximum X.
    pub max_x: f32,
    /// Minimum Y.
    pub min_y: f32,
    /// Maximum Y.
    pub max_y: f32,
    /// Z level (water quads only, else 0).
    pub z: f32,
}

impl QuadBounds {
    /// Bounding sphere centre (`CalcBS`).
    pub fn bs_center(&self) -> Vec3 {
        Vec3::new(
            (self.min_x + self.max_x) * 0.5,
            (self.min_y + self.max_y) * 0.5,
            self.z,
        )
    }
    /// Bounding sphere radius (`CalcBS`).
    pub fn bs_radius(&self) -> f32 {
        ((self.max_x - self.min_x).powi(2) + (self.max_y - self.min_y).powi(2)).sqrt() * 0.5
    }
}

/// A water surface quad (`WaterQuad`).
#[derive(Clone, Copy, Debug, Default)]
pub struct WaterQuad {
    /// Bounds and Z.
    pub bounds: QuadBounds,
    /// Water type.
    pub ty: i32,
    /// Quad is not drawn by the game.
    pub is_invisible: bool,
    /// Limited depth flag.
    pub has_limited_depth: bool,
    /// Corner alpha 1.
    pub a1: f32,
    /// Corner alpha 2.
    pub a2: f32,
    /// Corner alpha 3.
    pub a3: f32,
    /// Corner alpha 4.
    pub a4: f32,
    /// No stencil flag.
    pub no_stencil: bool,
}

/// A calming quad (`WaterCalmingQuad`).
#[derive(Clone, Copy, Debug, Default)]
pub struct WaterCalmingQuad {
    /// Bounds.
    pub bounds: QuadBounds,
    /// Dampening factor.
    pub dampening: f32,
}

/// A wave quad (`WaterWaveQuad`).
#[derive(Clone, Copy, Debug, Default)]
pub struct WaterWaveQuad {
    /// Bounds.
    pub bounds: QuadBounds,
    /// Wave amplitude.
    pub amplitude: f32,
    /// Wave direction X.
    pub x_direction: f32,
    /// Wave direction Y.
    pub y_direction: f32,
    /// Orientation about Z of the wave direction.
    pub wave_orientation: Quat,
}

/// All water data of the game.
#[derive(Clone, Debug, Default)]
pub struct Water {
    /// Water surfaces.
    pub water_quads: Vec<WaterQuad>,
    /// Calming quads.
    pub calming_quads: Vec<WaterCalmingQuad>,
    /// Wave quads.
    pub wave_quads: Vec<WaterWaveQuad>,
}

fn child_f32(n: roxmltree::Node<'_, '_>, name: &str) -> Option<f32> {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
        .and_then(|c| c.attribute("value"))
        .and_then(|v| v.trim().parse::<f32>().ok())
}

fn child_bool(n: roxmltree::Node<'_, '_>, name: &str) -> bool {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
        .and_then(|c| c.attribute("value"))
        .map(|v| v.trim().eq_ignore_ascii_case("true") || v.trim() == "1")
        .unwrap_or(false)
}

fn items<'a, 'b>(
    root: roxmltree::Node<'a, 'b>,
    list: &str,
) -> impl Iterator<Item = roxmltree::Node<'a, 'b>> {
    root.children()
        .filter(move |c| c.is_element() && c.tag_name().name() == list)
        .flat_map(|l| {
            l.children()
                .filter(|c| c.is_element() && c.tag_name().name() == "Item")
        })
}

impl Water {
    /// Load `water.xml` (and the heist island file when `dlc` is set) from the game archives.
    pub fn load(rpf: &RpfManager, dlc: bool) -> Self {
        let mut w = Water::default();
        let mut paths = vec![WATER_XML];
        if dlc {
            paths.push(WATER_HEISTISLAND_XML);
        }
        for p in paths {
            match rpf.get_file_data(p) {
                Some(Ok(data)) => {
                    if let Err(e) = w.add_xml(&data) {
                        log::warn!("water: {p}: {e}");
                    }
                }
                Some(Err(e)) => log::warn!("water: {p}: {e}"),
                None => log::debug!("water: {p} not found"),
            }
        }
        log::info!(
            "water: {} quads, {} calming quads, {} wave quads",
            w.water_quads.len(),
            w.calming_quads.len(),
            w.wave_quads.len()
        );
        w
    }

    /// Parse a water xml document and append its quads.
    pub fn add_xml(&mut self, data: &[u8]) -> Result<(), String> {
        let text = String::from_utf8_lossy(data);
        let text = text.trim_start_matches('\u{feff}');
        let doc = roxmltree::Document::parse(text).map_err(|e| e.to_string())?;
        let root = doc.root_element();
        let bounds = |n: roxmltree::Node<'_, '_>, i: usize, z: Option<f32>| QuadBounds {
            xml_node_index: i,
            min_x: child_f32(n, "minX").unwrap_or(0.0),
            max_x: child_f32(n, "maxX").unwrap_or(0.0),
            min_y: child_f32(n, "minY").unwrap_or(0.0),
            max_y: child_f32(n, "maxY").unwrap_or(0.0),
            z: z.unwrap_or(0.0),
        };
        for (i, n) in items(root, "WaterQuads").enumerate() {
            self.water_quads.push(WaterQuad {
                bounds: bounds(n, i, child_f32(n, "z")),
                ty: child_f32(n, "Type").unwrap_or(0.0) as i32,
                is_invisible: child_bool(n, "IsInvisible"),
                has_limited_depth: child_bool(n, "HasLimitedDepth"),
                a1: child_f32(n, "a1").unwrap_or(0.0),
                a2: child_f32(n, "a2").unwrap_or(0.0),
                a3: child_f32(n, "a3").unwrap_or(0.0),
                a4: child_f32(n, "a4").unwrap_or(0.0),
                no_stencil: child_bool(n, "NoStencil"),
            });
        }
        for (i, n) in items(root, "CalmingQuads").enumerate() {
            self.calming_quads.push(WaterCalmingQuad {
                bounds: bounds(n, i, None),
                dampening: child_f32(n, "fDampening").unwrap_or(0.0),
            });
        }
        for (i, n) in items(root, "WaveQuads").enumerate() {
            let xd = child_f32(n, "XDirection").unwrap_or(0.0);
            let yd = child_f32(n, "YDirection").unwrap_or(0.0);
            self.wave_quads.push(WaterWaveQuad {
                bounds: bounds(n, i, None),
                amplitude: child_f32(n, "Amplitude").unwrap_or(0.0),
                x_direction: xd,
                y_direction: yd,
                wave_orientation: Quat::from_rotation_z(yd.atan2(xd)),
            });
        }
        Ok(())
    }

    /// Water quads whose bounding sphere is within `range` of `pos` (XY distance to the box).
    pub fn quads_near(&self, pos: Vec3, range: f32) -> Vec<&WaterQuad> {
        self.water_quads
            .iter()
            .filter(|q| {
                let b = &q.bounds;
                let dx = (b.min_x - pos.x).max(0.0).max(pos.x - b.max_x);
                let dy = (b.min_y - pos.y).max(0.0).max(pos.y - b.max_y);
                dx * dx + dy * dy <= range * range
            })
            .collect()
    }

    /// Wave amplitude and direction at a point (first wave quad containing it).
    pub fn wave_at(&self, x: f32, y: f32) -> Option<&WaterWaveQuad> {
        self.wave_quads.iter().find(|q| {
            let b = &q.bounds;
            x >= b.min_x && x <= b.max_x && y >= b.min_y && y <= b.max_y
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<WaterData>
 <WaterQuads>
  <Item>
   <minX value="-1592" /><maxX value="-1304" /><minY value="-1744" /><maxY value="-1624" />
   <Type value="0" /><IsInvisible value="false" /><HasLimitedDepth value="true" />
   <z value="1.5" /><a1 value="26" /><a2 value="26" /><a3 value="26" /><a4 value="26" />
   <NoStencil value="false" />
  </Item>
 </WaterQuads>
 <CalmingQuads><Item><minX value="1" /><maxX value="3" /><minY value="2" /><maxY value="4" /><fDampening value="0.05" /></Item></CalmingQuads>
 <WaveQuads><Item><minX value="0" /><maxX value="10" /><minY value="0" /><maxY value="10" />
  <Amplitude value="0.1" /><XDirection value="0" /><YDirection value="1" /></Item></WaveQuads>
</WaterData>"#;

    #[test]
    fn parses_quads() {
        let mut w = Water::default();
        w.add_xml(XML.as_bytes()).unwrap();
        assert_eq!(w.water_quads.len(), 1);
        let q = &w.water_quads[0];
        assert_eq!(q.bounds.min_x, -1592.0);
        assert!(q.has_limited_depth);
        assert_eq!(q.bounds.z, 1.5);
        assert_eq!(w.calming_quads[0].dampening, 0.05);
        assert!(w.wave_at(5.0, 5.0).is_some());
        assert!(w.wave_at(50.0, 5.0).is_none());
        assert_eq!(w.quads_near(Vec3::new(-1400.0, -1700.0, 0.0), 1.0).len(), 1);
        assert_eq!(w.quads_near(Vec3::new(0.0, 0.0, 0.0), 10.0).len(), 0);
    }
}
