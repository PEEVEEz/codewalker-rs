//! Port of `CodeWalker.Core/World/Timecycle.cs`: the `time.xml` samples (hours of the day the
//! weather keyframes are defined for), sun and moon orbit parameters and the current blend
//! between two samples.

use cw_rpf::RpfManager;

/// Path of the time definition inside the game archives.
pub const TIME_XML: &str = "common.rpf\\data\\levels\\gta5\\time.xml";

/// Read a text file from the archives and strip the UTF-8 byte order mark. `None` when the file
/// does not exist or cannot be extracted.
pub fn read_text_file(rpf: &RpfManager, path: &str) -> Option<String> {
    let data = rpf.get_file_data(path)?.ok()?;
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&data);
    Some(String::from_utf8_lossy(data).into_owned())
}

/// Parse an XML file from the archives (`RpfManager.GetFileXml`); `None` when missing or invalid.
pub fn read_xml_file(rpf: &RpfManager, path: &str) -> Option<String> {
    let text = read_text_file(rpf, path)?;
    if text.trim().is_empty() {
        return None;
    }
    Some(text)
}

pub(crate) fn attr_f32(node: roxmltree::Node, name: &str) -> f32 {
    node.attribute(name)
        .and_then(|v| v.trim().parse::<f32>().ok())
        .unwrap_or(0.0)
}

pub(crate) fn attr_str(node: roxmltree::Node, name: &str) -> String {
    node.attribute(name).unwrap_or("").to_string()
}

/// First child element with the given tag name.
pub(crate) fn child<'a, 'b>(
    node: roxmltree::Node<'a, 'b>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'b>> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
}

/// `Xml.GetChildInnerText`.
pub(crate) fn child_text(node: roxmltree::Node, name: &str) -> String {
    child(node, name)
        .map(|c| c.text().unwrap_or("").trim().to_string())
        .unwrap_or_default()
}

/// `Xml.GetChildFloatAttribute(node, name, attr)`.
pub(crate) fn child_f32_attr(node: roxmltree::Node, name: &str, attr: &str) -> f32 {
    child(node, name).map(|c| attr_f32(c, attr)).unwrap_or(0.0)
}

/// One time of day sample (`<sample name="06:00" hour="6" duration="0" .../>`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimecycleSample {
    /// Display name, e.g. `06:00`.
    pub name: String,
    /// Hour of the day the sample starts at.
    pub hour: f32,
    /// Hours the sample is held constant before blending to the next one.
    pub duration: f32,
    /// Underwater timecycle modifier name.
    pub uw_tc_mod: String,
}

/// The time of day system (`Timecycle`).
#[derive(Clone, Debug)]
pub struct Timecycle {
    /// Data was loaded.
    pub inited: bool,
    /// Sun orbit roll in degrees.
    pub sun_roll: f32,
    /// Sun orbit yaw in degrees.
    pub sun_yaw: f32,
    /// Moon orbit roll in degrees.
    pub moon_roll: f32,
    /// Moon wobble frequency.
    pub moon_wobble_freq: f32,
    /// Moon wobble amplitude.
    pub moon_wobble_amp: f32,
    /// Moon wobble offset.
    pub moon_wobble_offset: f32,
    /// Time samples in file order.
    pub samples: Vec<TimecycleSample>,
    /// Region names (e.g. `URBAN`).
    pub regions: Vec<String>,
    /// Current hour `[0, 24)`.
    pub current_hour: f32,
    /// Index of the sample the current time lies in.
    pub current_sample_index: usize,
    /// Weight of the current sample.
    pub current_sample_blend: f32,
    /// Weight of the next sample.
    pub next_sample_blend: f32,
}

impl Default for Timecycle {
    fn default() -> Self {
        Self {
            inited: false,
            sun_roll: 0.0,
            sun_yaw: 0.0,
            moon_roll: 0.0,
            moon_wobble_freq: 0.0,
            moon_wobble_amp: 0.0,
            moon_wobble_offset: 0.0,
            samples: Vec::new(),
            regions: Vec::new(),
            current_hour: 0.0,
            current_sample_index: 0,
            current_sample_blend: 1.0,
            next_sample_blend: 0.0,
        }
    }
}

impl Timecycle {
    /// `Init`: load `time.xml` from the archives.
    pub fn load(rpf: &RpfManager) -> Option<Timecycle> {
        let xml = read_xml_file(rpf, TIME_XML)?;
        Self::from_xml(&xml)
    }

    /// Parse the contents of `time.xml`.
    pub fn from_xml(xml: &str) -> Option<Timecycle> {
        let doc = roxmltree::Document::parse(xml).ok()?;
        let time = doc.root_element();
        let mut tc = Timecycle::default();
        if let Some(s) = child(time, "suninfo") {
            tc.sun_roll = attr_f32(s, "sun_roll");
            tc.sun_yaw = attr_f32(s, "sun_yaw");
        }
        if let Some(m) = child(time, "mooninfo") {
            tc.moon_roll = attr_f32(m, "moon_roll");
            tc.moon_wobble_freq = attr_f32(m, "moon_wobble_freq");
            tc.moon_wobble_amp = attr_f32(m, "moon_wobble_amp");
            tc.moon_wobble_offset = attr_f32(m, "moon_wobble_offset");
        }
        for n in time.children().filter(|c| c.is_element()) {
            match n.tag_name().name() {
                "sample" => tc.samples.push(TimecycleSample {
                    name: attr_str(n, "name"),
                    hour: attr_f32(n, "hour"),
                    duration: attr_f32(n, "duration"),
                    uw_tc_mod: attr_str(n, "uw_tc_mod"),
                }),
                "region" => tc.regions.push(attr_str(n, "name")),
                _ => {}
            }
        }
        tc.inited = true;
        Some(tc)
    }

    /// `SetTime`: select the sample and compute the blend for `hour` (hours since midnight; may
    /// exceed 24).
    pub fn set_time(&mut self, hour: f32) {
        let day = (hour / 24.0).max(0.0);
        let h = hour - day.floor() * 24.0;
        self.current_hour = h;
        let n = self.samples.len();
        for i in 0..n {
            let lasti = i + 1 >= n;
            let cur = &self.samples[i];
            let nxt = &self.samples[if lasti { 0 } else { i + 1 }];
            let nxth = if lasti { nxt.hour + 24.0 } else { nxt.hour };
            if (h >= cur.hour && h < nxth) || lasti {
                let blendrange = (nxth - cur.hour) - cur.duration;
                let blendstart = cur.hour + cur.duration;
                let blendrel = h - blendstart;
                let blendval = blendrel / blendrange;
                let blend = blendval.clamp(0.0, 1.0);
                self.next_sample_blend = if blend.is_nan() { 0.0 } else { blend };
                self.current_sample_blend = 1.0 - self.next_sample_blend;
                self.current_sample_index = i;
                break;
            }
        }
    }

    /// Night time check used for distant lights (`< 6` or `> 20`).
    pub fn is_night_time(&self) -> bool {
        self.current_hour < 6.0 || self.current_hour > 20.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0"?>
<time_data version="1.0" mode="dynamic">
  <suninfo sun_roll="122" sun_yaw="0.0"/>
  <mooninfo moon_roll="-122" moon_wobble_freq="2" moon_wobble_amp="0.2" moon_wobble_offset="0.375"/>
  <sample name="00:00" hour="0" duration="4" uw_tc_mod="underwater"/>
  <sample name="05:00" hour="5" duration="0" uw_tc_mod="underwater"/>
  <sample name="12:00" hour="12" duration="0" uw_tc_mod="underwater"/>
  <region name="URBAN"/>
</time_data>"#;

    #[test]
    fn parses_and_blends() {
        let mut t = Timecycle::from_xml(XML).unwrap();
        assert_eq!(t.samples.len(), 3);
        assert_eq!(t.regions, vec!["URBAN"]);
        assert_eq!(t.sun_roll, 122.0);
        t.set_time(2.0);
        assert_eq!(t.current_sample_index, 0);
        assert_eq!(t.current_sample_blend, 1.0); // inside the 4 hour hold of sample 0
        t.set_time(4.5);
        assert_eq!(t.current_sample_index, 0);
        assert!((t.next_sample_blend - 0.5).abs() < 1e-5);
        t.set_time(8.5);
        assert_eq!(t.current_sample_index, 1);
        assert!((t.next_sample_blend - 3.5 / 7.0).abs() < 1e-5);
        // after the last sample wraps to the first
        t.set_time(18.0);
        assert_eq!(t.current_sample_index, 2);
        assert!((t.next_sample_blend - 6.0 / 12.0).abs() < 1e-5);
        t.set_time(26.0);
        assert!((t.current_hour - 2.0).abs() < 1e-5);
    }
}
