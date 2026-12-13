//! Train track files (`Trains.cs` `TrainTrack`): a text file with the node count followed by one
//! `x y z type` line per node.

use glam::Vec3;

/// A train track node.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TrainNode {
    /// World position.
    pub position: Vec3,
    /// Node type (0 = normal, 1/2/5 = stations, ...).
    pub node_type: i32,
}

impl TrainNode {
    /// `GetColour` as RGBA.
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

/// A train track (the nodes of one `trainsN.dat`), plus the `traintracks.xml` attributes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrainTrack {
    /// Track file name from `traintracks.xml`.
    pub filename: String,
    /// `trainConfigName`.
    pub train_config_name: String,
    /// `isPingPongTrack`.
    pub is_ping_pong_track: bool,
    /// `stopsAtStations`.
    pub stops_at_stations: bool,
    /// `MPstopsAtStations`.
    pub mp_stops_at_stations: bool,
    /// `speed`.
    pub speed: f32,
    /// `brakingDist`.
    pub braking_dist: f32,
    /// The nodes.
    pub nodes: Vec<TrainNode>,
}

impl TrainTrack {
    /// Parse the node text (`Load(string)`).
    pub fn parse(text: &str) -> Self {
        let mut t = TrainTrack::default();
        let lines: Vec<&str> = text
            .split(['\r', '\n'])
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.len() > 1 {
            for l in &lines[1..] {
                let v: Vec<&str> = l.split(' ').filter(|s| !s.is_empty()).collect();
                if v.len() == 4 {
                    let f = |s: &str| s.parse::<f32>().unwrap_or(0.0);
                    t.nodes.push(TrainNode {
                        position: Vec3::new(f(v[0]), f(v[1]), f(v[2])),
                        node_type: v[3].parse().unwrap_or(0),
                    });
                }
            }
        }
        t
    }

    /// Serialise the nodes (`Save`).
    pub fn to_text(&self) -> String {
        let mut s = format!("{}\r\n", self.nodes.len());
        for n in &self.nodes {
            s.push_str(&format!(
                "{} {} {} {}\r\n",
                fmt_f32(n.position.x),
                fmt_f32(n.position.y),
                fmt_f32(n.position.z),
                n.node_type
            ));
        }
        s
    }

    /// Number of station nodes (types 1, 2 and 5).
    pub fn station_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| matches!(n.node_type, 1 | 2 | 5))
            .count()
    }
}

/// `FloatUtil.ToString`: shortest round-trip representation, invariant culture.
pub fn fmt_f32(v: f32) -> String {
    let s = format!("{v}");
    if s == "-0" { "0".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn train_round_trip() {
        let text = "2\r\n1.5 -2 3.25 0\r\n10 20 30 1\r\n";
        let t = TrainTrack::parse(text);
        assert_eq!(t.nodes.len(), 2);
        assert_eq!(t.nodes[0].position, Vec3::new(1.5, -2.0, 3.25));
        assert_eq!(t.nodes[1].node_type, 1);
        assert_eq!(t.station_count(), 1);
        assert_eq!(t.to_text(), text);
    }
}
