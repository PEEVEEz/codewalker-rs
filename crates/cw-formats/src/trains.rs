//! Train tracks (`trains.xml` / `traintracks.xml` and the `traintrack*.dat` node files),
//! port of `CodeWalker.Core/World/Trains.cs` (the file parsing part).

use glam::Vec3;

/// One node of a train track.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TrainTrackNode {
    /// World position.
    pub position: Vec3,
    /// Node type (0 = normal, 1/2/5 = stations, ...).
    pub node_type: i32,
    /// Index in the track.
    pub index: usize,
}

impl TrainTrackNode {
    /// Display colour (`TrainTrackNode.GetColour`), RGBA8.
    pub fn colour(&self) -> [u8; 4] {
        match self.node_type {
            0 => [255, 0, 0, 255],
            1 => [255, 255, 0, 255],
            2 => [0, 255, 0, 255],
            3 => [0, 255, 255, 255],
            4 => [0, 0, 255, 255],
            5 => [255, 0, 255, 255],
            _ => [255, 255, 255, 255],
        }
    }
}

/// A train track: the `<train_track>` attributes of `traintracks.xml` plus the nodes of its file.
#[derive(Clone, Debug, Default)]
pub struct TrainTrack {
    /// Data file path (`common:/data/levels/gta5/traintrack1.dat`).
    pub filename: String,
    /// Short file name.
    pub name: String,
    /// `trainConfigName` attribute.
    pub train_config_name: String,
    /// `isPingPongTrack` attribute.
    pub is_ping_pong_track: bool,
    /// `stopsAtStations` attribute.
    pub stops_at_stations: bool,
    /// `MPstopsAtStations` attribute.
    pub mp_stops_at_stations: bool,
    /// `speed` attribute.
    pub speed: f32,
    /// `brakingDist` attribute.
    pub braking_dist: f32,
    /// Nodes (consecutive nodes are linked).
    pub nodes: Vec<TrainTrackNode>,
}

impl TrainTrack {
    /// Number of nodes of the station types (1, 2, 5).
    pub fn station_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| matches!(n.node_type, 1 | 2 | 5))
            .count()
    }

    /// Parse the nodes text: first line the node count, then `x y z type` per line.
    pub fn parse_nodes(text: &str) -> Vec<TrainTrackNode> {
        let mut nodes = Vec::new();
        for line in text.lines().skip(1) {
            let p: Vec<&str> = line.split_whitespace().collect();
            if p.len() != 4 {
                continue;
            }
            let f = |s: &str| s.parse::<f32>().unwrap_or(0.0);
            nodes.push(TrainTrackNode {
                position: Vec3::new(f(p[0]), f(p[1]), f(p[2])),
                node_type: p[3].parse().unwrap_or(0),
                index: nodes.len(),
            });
        }
        nodes
    }

    /// Serialize the nodes like `TrainTrack.Save`.
    pub fn save_nodes(&self) -> String {
        let mut s = format!("{}\r\n", self.nodes.len());
        for n in &self.nodes {
            s.push_str(&format!(
                "{} {} {} {}\r\n",
                n.position.x, n.position.y, n.position.z, n.node_type
            ));
        }
        s
    }
}

fn attr_bool(n: roxmltree::Node, name: &str) -> bool {
    matches!(
        n.attribute(name).map(|s| s.trim().to_ascii_lowercase()),
        Some(ref s) if s == "true" || s == "1"
    )
}

/// Parse `traintracks.xml` (without the node files): one [`TrainTrack`] per `<train_track>`.
pub fn parse_train_tracks_xml(xml: &str) -> Vec<TrainTrack> {
    let xml = xml.trim_start_matches('\u{feff}');
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return Vec::new();
    };
    doc.root_element()
        .children()
        .filter(|n| n.is_element() && n.has_tag_name("train_track"))
        .map(|n| {
            let filename = n.attribute("filename").unwrap_or("").to_string();
            let name = filename
                .replace('\\', "/")
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_string();
            TrainTrack {
                name,
                filename,
                train_config_name: n.attribute("trainConfigName").unwrap_or("").to_string(),
                is_ping_pong_track: attr_bool(n, "isPingPongTrack"),
                stops_at_stations: attr_bool(n, "stopsAtStations"),
                mp_stops_at_stations: attr_bool(n, "MPstopsAtStations"),
                speed: n
                    .attribute("speed")
                    .and_then(|s| s.trim().parse().ok())
                    .unwrap_or(0.0),
                braking_dist: n
                    .attribute("brakingDist")
                    .and_then(|s| s.trim().parse().ok())
                    .unwrap_or(0.0),
                nodes: Vec::new(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nodes() {
        let n = TrainTrack::parse_nodes("3\r\n1.5 2 3 0\r\n4 5 6 1\r\nbad line\r\n7 8 9 5\r\n");
        assert_eq!(n.len(), 3);
        assert_eq!(n[1].position, Vec3::new(4.0, 5.0, 6.0));
        assert_eq!(n[2].node_type, 5);
        assert_eq!(n[2].index, 2);
    }

    #[test]
    fn parses_tracks_xml() {
        let x = r#"<?xml version="1.0"?><train_tracks>
            <train_track filename="common:/data/levels/gta5/traintrack1.dat" trainConfigName="a" isPingPongTrack="false" stopsAtStations="true" MPstopsAtStations="false" speed="25.0" brakingDist="30.0"/>
        </train_tracks>"#;
        let t = parse_train_tracks_xml(x);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "traintrack1.dat");
        assert!(t[0].stops_at_stations);
        assert!(!t[0].is_ping_pong_track);
        assert_eq!(t[0].speed, 25.0);
    }

    #[allow(clippy::field_reassign_with_default)] // test setup
    #[test]
    fn save_roundtrip() {
        let mut t = TrainTrack::default();
        t.nodes = TrainTrack::parse_nodes("2\n1 2 3 0\n4 5 6 2\n");
        let s = t.save_nodes();
        assert_eq!(TrainTrack::parse_nodes(&s), t.nodes);
        assert_eq!(t.station_count(), 1);
    }
}
