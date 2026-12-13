//! Cutscene audio, port of `Cutscene.InitAudio` and the `AudioDatabase` of CodeWalker.
//!
//! A cutscene audio object `foo.wav` names the `dat54` streaming sound
//! `cutscenes_foo_mastered` (else `cutscenes_foo_mastered_only`). Its child sounds are simple
//! sounds, each naming an AWC container and a wave id (`FileName & 0x1FFFFFFF`); the waves are the
//! channels of the soundtrack. CodeWalker plays them as one voice each, panned by the simple sound
//! header (`Pan` 0 centre, 0x133 left only, 0x35 right only); here they are mixed into one stereo
//! clip for the shared audio engine. Playback starts at the audio object's `fOffset` plus the
//! playback time, and restarts on seeks and loops.
//!
//! CodeWalker does nothing for the cutscene's light and particle effect objects and events
//! (`EnableLight`, `EnableParticleEffect` and the others are empty methods), so neither is drawn here.

use std::collections::HashMap;

use cw_core::joaat_lower;
use cw_formats::awc::AwcFile;
use cw_formats::rel::{Dat54Sound, RelFile, RelItem, RelValue};
use cw_rpf::{EntryRef, RpfManager};

use super::audio::PcmClip;

/// Wave ids of an AWC are 29 bit hashes; sounds store the full name hash.
const AWC_ID_MASK: u32 = 0x1FFF_FFFF;

/// Sounds and AWC containers of the game (`AudioDatabase.SoundsDB` / `ContainerDB`).
#[derive(Default)]
pub struct AudioDb {
    sounds: HashMap<u32, Dat54Sound>,
    /// `joaat("<parent>/<name>")` -> AWC entries, newest last.
    containers: HashMap<u32, Vec<EntryRef>>,
}

/// The mixed soundtrack of a cutscene audio object.
#[derive(Clone)]
pub struct CutAudio {
    /// Name of the `dat54` sound that was found.
    pub sound: String,
    /// Number of waves (channels) mixed.
    pub streams: usize,
    /// The stereo mix.
    pub clip: PcmClip,
    /// `fOffset` of the audio object: where in the soundtrack time 0 of the cutscene is.
    pub offset: f32,
}

impl CutAudio {
    /// Soundtrack length in seconds.
    pub fn duration(&self) -> f32 {
        self.clip.duration()
    }
}

impl AudioDb {
    /// Read every `dat54.rel` of the game and index the AWC containers.
    pub fn load(mgr: &RpfManager) -> Self {
        let mut db = AudioDb::default();
        // later archives (updates, DLC) replace earlier files of the same name
        let mut rels: HashMap<u32, EntryRef> = HashMap::new();
        for e in mgr.iter_entries() {
            let n = &e.entry().name_lower;
            if e.entry().is_directory() {
                continue;
            }
            if n.ends_with(".dat54.rel") {
                rels.insert(joaat_lower(n), e);
            } else if let Some(stem) = n.strip_suffix(".awc") {
                // `entry.Parent.GetShortNameLower()`; the root has no name, so CodeWalker uses
                // the archive name without its extension
                let parent = match e.parent() {
                    Some(p) if p.index != 0 && !p.name().is_empty() => {
                        let n = p.name().to_lowercase();
                        n.rsplit_once('.').map_or(n.clone(), |(a, _)| a.to_string())
                    }
                    _ => {
                        let n = e.file.name_lower.clone();
                        n.rsplit_once('.').map_or(n.clone(), |(a, _)| a.to_string())
                    }
                };
                let h = joaat_lower(&format!("{parent}/{stem}"));
                db.containers.entry(h).or_default().push(e.clone());
            }
        }
        for e in rels.into_values() {
            let Ok(data) = e.extract_file() else { continue };
            let Ok(rel) = RelFile::from_bytes(&data, e.name()) else {
                continue;
            };
            for d in rel.datas {
                if let RelItem::Sound(s) = d.item {
                    db.sounds.insert(d.name_hash, *s);
                }
            }
        }
        db
    }

    /// Number of sounds read.
    #[cfg(test)]
    pub fn sound_count(&self) -> usize {
        self.sounds.len()
    }

    /// The sound of a cutscene audio object name (`CutAudioObject.cName`).
    pub fn find_sound(&self, object_name: &str) -> Option<(String, &Dat54Sound)> {
        let name = object_name.to_lowercase().replace(".wav", "");
        [
            format!("cutscenes_{name}_mastered"),
            format!("cutscenes_{name}_mastered_only"),
        ]
        .into_iter()
        .find_map(|n| {
            let s = self.sounds.get(&joaat_lower(&n))?;
            Some((n, s))
        })
    }

    /// Load and mix the soundtrack of the audio object `object_name` with start offset `offset`.
    pub fn load_audio(&self, object_name: &str, offset: f32) -> Result<CutAudio, String> {
        let (sound_name, snd) = self
            .find_sound(object_name)
            .ok_or_else(|| format!("sound cutscenes_{object_name}_mastered not found"))?;
        // the streaming sound (type 8) has the channels as children
        let mut voices: Vec<Voice> = Vec::new();
        let mut cur: Option<(u32, Option<AwcFile>)> = None;
        for child in &snd.child_sounds {
            let Some(c) = self.sounds.get(child) else {
                continue;
            };
            let (Some(&cont), Some(file)) = (c.audio_containers.first(), c.file_name) else {
                continue;
            };
            if cur.as_ref().is_none_or(|(h, _)| *h != cont) {
                cur = Some((cont, self.open_awc(cont)));
            }
            let Some((_, Some(awc))) = &cur else { continue };
            let wave = file & AWC_ID_MASK;
            let Some(idx) = awc.streams.iter().position(|s| s.id & AWC_ID_MASK == wave) else {
                continue;
            };
            if !awc.is_playable(idx) {
                continue;
            }
            voices.push(Voice {
                pcm: awc.pcm_samples(idx),
                rate: awc.streams[idx].samples_per_second(),
                pan: pan_levels(pan_of(c)),
            });
        }
        if voices.is_empty() {
            return Err(format!("{sound_name}: no waves found"));
        }
        Ok(CutAudio {
            sound: sound_name,
            streams: voices.len(),
            clip: mix(&voices),
            offset,
        })
    }

    fn open_awc(&self, container: u32) -> Option<AwcFile> {
        let e = self.containers.get(&container)?.last()?;
        let bytes = e.extract_file().ok()?;
        AwcFile::from_bytes(&bytes, e.name()).ok()
    }
}

/// `Header.Pan` of a simple sound (0 when absent).
fn pan_of(s: &Dat54Sound) -> u16 {
    s.header
        .fields
        .iter()
        .find(|f| f.name == "Pan")
        .and_then(|f| match f.value {
            RelValue::Int(v) => Some(v as u16),
            _ => None,
        })
        .unwrap_or(0)
}

/// Output levels `(left, right)` of a `Pan` value, as `Cutscene.InitAudio`.
pub fn pan_levels(pan: u16) -> (f32, f32) {
    match pan {
        0x133 => (1.0, 0.0),
        0x35 => (0.0, 1.0),
        _ => (1.0, 1.0),
    }
}

/// One mono wave and its output levels.
pub struct Voice {
    /// 16 bit samples.
    pub pcm: Vec<i16>,
    /// Sample rate.
    pub rate: u32,
    /// Left and right level.
    pub pan: (f32, f32),
}

/// Mix mono voices into one stereo clip (the sum of the voices as XAudio2 does, clipped to the
/// range). Voices at another sample rate than the highest one are resampled linearly.
pub fn mix(voices: &[Voice]) -> PcmClip {
    let rate = voices.iter().map(|v| v.rate).max().unwrap_or(44100).max(1);
    let len = voices
        .iter()
        .map(|v| (v.pcm.len() as f64 * rate as f64 / v.rate.max(1) as f64).round() as usize)
        .max()
        .unwrap_or(0);
    let mut out = vec![0.0f32; len * 2];
    for v in voices {
        let ratio = v.rate.max(1) as f64 / rate as f64;
        let n = (v.pcm.len() as f64 / ratio).round() as usize;
        for i in 0..n.min(len) {
            let raw = if v.rate == rate {
                v.pcm[i] as f32
            } else {
                let x = i as f64 * ratio;
                let a = x as usize;
                let f = (x - a as f64) as f32;
                let s0 = v.pcm[a.min(v.pcm.len() - 1)] as f32;
                let s1 = v.pcm[(a + 1).min(v.pcm.len() - 1)] as f32;
                s0 + (s1 - s0) * f
            };
            let s = raw / 32768.0;
            out[i * 2] += s * v.pan.0;
            out[i * 2 + 1] += s * v.pan.1;
        }
    }
    for s in out.iter_mut() {
        *s = s.clamp(-1.0, 1.0);
    }
    PcmClip {
        samples: std::sync::Arc::new(out),
        channels: 2,
        rate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_matches_codewalker() {
        assert_eq!(pan_levels(0), (1.0, 1.0));
        assert_eq!(pan_levels(0x133), (1.0, 0.0));
        assert_eq!(pan_levels(0x35), (0.0, 1.0));
        assert_eq!(pan_levels(7), (1.0, 1.0));
    }

    #[test]
    fn mix_pans_and_resamples() {
        let left = Voice {
            pcm: vec![16384; 100],
            rate: 1000,
            pan: pan_levels(0x133),
        };
        let right = Voice {
            pcm: vec![-16384; 200],
            rate: 2000,
            pan: pan_levels(0x35),
        };
        let clip = mix(&[left, right]);
        assert_eq!((clip.channels, clip.rate), (2, 2000));
        // 100 samples at 1000 Hz and 200 at 2000 Hz are both 0.1 s
        assert_eq!(clip.samples.len(), 400);
        assert!((clip.duration() - 0.1).abs() < 1e-4);
        assert!((clip.samples[0] - 0.5).abs() < 1e-4);
        assert!((clip.samples[2 * 150] - 0.5).abs() < 1e-3);
        assert!((clip.samples[1] + 0.5).abs() < 1e-4);
        // both voices on the same side add up and clip
        let a = Voice {
            pcm: vec![30000; 4],
            rate: 8,
            pan: (1.0, 1.0),
        };
        let b = Voice {
            pcm: vec![30000; 4],
            rate: 8,
            pan: (1.0, 1.0),
        };
        assert_eq!(mix(&[a, b]).samples[0], 1.0);
    }
}
