//! Train tracks of the world (`Trains.Init`): `traintracks.xml` plus the node file of each track.

use cw_formats::trains::{TrainTrack, parse_train_tracks_xml};
use cw_rpf::RpfManager;

/// All train tracks of the game.
#[derive(Clone, Debug, Default)]
pub struct Trains {
    /// The tracks with their nodes loaded.
    pub tracks: Vec<TrainTrack>,
}

fn text(rpf: &RpfManager, path: &str) -> Option<String> {
    let d = rpf.get_file_data(path)?.ok()?;
    Some(
        String::from_utf8_lossy(&d)
            .trim_start_matches('\u{feff}')
            .to_string(),
    )
}

impl Trains {
    /// Load `common.rpf\data\levels\gta5\traintracks.xml` and the node files it names.
    pub fn load(rpf: &RpfManager) -> Self {
        let xml = text(rpf, "common.rpf\\data\\levels\\gta5\\traintracks.xml").unwrap_or_default();
        let mut tracks = parse_train_tracks_xml(&xml);
        for t in &mut tracks {
            if let Some(s) = text(rpf, &t.filename) {
                t.nodes = TrainTrack::parse_nodes(&s);
            }
        }
        Self { tracks }
    }
}
