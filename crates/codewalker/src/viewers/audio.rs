//! Audio: the playback engine (rodio on its own thread), the AWC player (`AwcForm`) and the
//! shared transport controls used by the audio explorer.

use std::num::NonZero;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cw_core::JenkIndex;
use cw_formats::awc::{AwcChunk, AwcFile, AwcStream, make_wav};
use cw_render::egui;
use egui_extras::{Column, TableBuilder};
use parking_lot::Mutex;

use super::{Pending, ViewCtx, Viewer, poll_save, save_as_job};
use crate::filetype::{LoadedFile, format_size};

/// Decoded audio ready to play.
#[derive(Clone)]
pub struct PcmClip {
    /// Interleaved samples, -1..1.
    pub samples: Arc<Vec<f32>>,
    /// Channel count.
    pub channels: u16,
    /// Sample rate.
    pub rate: u32,
}

impl PcmClip {
    /// From interleaved 16 bit samples.
    pub fn from_i16(samples: &[i16], channels: u16, rate: u32) -> Self {
        Self {
            samples: Arc::new(samples.iter().map(|&s| s as f32 / 32768.0).collect()),
            channels: channels.max(1),
            rate: rate.max(1),
        }
    }
    /// Length in seconds.
    pub fn duration(&self) -> f32 {
        self.samples.len() as f32 / self.channels.max(1) as f32 / self.rate.max(1) as f32
    }
}

enum Cmd {
    Play { clip: PcmClip, start: f32, id: u64 },
    Pause,
    Resume,
    Stop,
    Volume(f32),
}

/// What the playback thread reports.
#[derive(Clone, Debug, Default)]
pub struct EngineStatus {
    /// A clip is loaded (playing or paused).
    pub active: bool,
    /// Paused.
    pub paused: bool,
    /// Position in seconds.
    pub pos: f32,
    /// Id passed to `play`.
    pub id: u64,
    /// The clip played to its end since the last `play`.
    pub finished: bool,
    /// Last error (no audio device ...).
    pub error: Option<String>,
}

/// The audio engine (a thread owning the output device).
pub struct AudioEngine {
    tx: Mutex<Sender<Cmd>>,
    /// Shared status.
    pub status: Arc<Mutex<EngineStatus>>,
    next_id: Mutex<u64>,
}

static ENGINE: OnceLock<AudioEngine> = OnceLock::new();

/// The global engine (started on first use).
pub fn engine() -> &'static AudioEngine {
    ENGINE.get_or_init(AudioEngine::start)
}

impl AudioEngine {
    fn start() -> Self {
        let (tx, rx) = channel();
        let status = Arc::new(Mutex::new(EngineStatus::default()));
        let st = status.clone();
        let _ = std::thread::Builder::new()
            .name("cw-audio".into())
            .spawn(move || audio_thread(rx, st));
        Self {
            tx: Mutex::new(tx),
            status,
            next_id: Mutex::new(1),
        }
    }

    /// Play `clip` from `start` seconds with the volume set before. Returns the clip id.
    pub fn play(&self, clip: PcmClip, start: f32) -> u64 {
        let id = {
            let mut n = self.next_id.lock();
            *n += 1;
            *n
        };
        {
            let mut s = self.status.lock();
            s.active = true;
            s.paused = false;
            s.pos = start;
            s.id = id;
            s.finished = false;
        }
        let _ = self.tx.lock().send(Cmd::Play { clip, start, id });
        id
    }
    /// Pause.
    pub fn pause(&self) {
        self.status.lock().paused = true;
        let _ = self.tx.lock().send(Cmd::Pause);
    }
    /// Resume.
    pub fn resume(&self) {
        self.status.lock().paused = false;
        let _ = self.tx.lock().send(Cmd::Resume);
    }
    /// Stop.
    pub fn stop(&self) {
        {
            let mut s = self.status.lock();
            s.active = false;
            s.paused = false;
            s.pos = 0.0;
        }
        let _ = self.tx.lock().send(Cmd::Stop);
    }
    /// Set the volume (0..1).
    pub fn set_volume(&self, v: f32) {
        let _ = self.tx.lock().send(Cmd::Volume(v));
    }
    /// Snapshot of the status.
    pub fn snapshot(&self) -> EngineStatus {
        self.status.lock().clone()
    }
}

fn audio_thread(rx: Receiver<Cmd>, status: Arc<Mutex<EngineStatus>>) {
    let mut sink: Option<rodio::MixerDeviceSink> = None;
    let mut player: Option<rodio::Player> = None;
    let mut start = 0.0f32;
    let mut volume = 1.0f32;
    loop {
        match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(Cmd::Play { clip, start: s, id }) => {
                if let Some(p) = player.take() {
                    p.stop();
                }
                if sink.is_none() {
                    match rodio::DeviceSinkBuilder::open_default_sink() {
                        Ok(mut k) => {
                            k.log_on_drop(false);
                            sink = Some(k);
                        }
                        Err(e) => {
                            let mut st = status.lock();
                            st.error = Some(format!("no audio output: {e}"));
                            st.active = false;
                            continue;
                        }
                    }
                }
                let Some(k) = &sink else { continue };
                let p = rodio::Player::connect_new(k.mixer());
                p.set_volume(volume);
                let ch = clip.channels.max(1) as usize;
                let skip =
                    (((s.max(0.0) * clip.rate as f32) as usize) * ch).min(clip.samples.len());
                let data: Vec<f32> = clip.samples[skip..].to_vec();
                if let (Some(c), Some(r)) = (
                    NonZero::new(clip.channels.max(1)),
                    NonZero::new(clip.rate.max(1)),
                ) {
                    p.append(rodio::buffer::SamplesBuffer::new(c, r, data));
                }
                start = s;
                player = Some(p);
                let mut st = status.lock();
                st.error = None;
                st.id = id;
                st.active = true;
                st.paused = false;
                st.finished = false;
            }
            Ok(Cmd::Pause) => {
                if let Some(p) = &player {
                    p.pause();
                }
            }
            Ok(Cmd::Resume) => {
                if let Some(p) = &player {
                    p.play();
                }
            }
            Ok(Cmd::Stop) => {
                if let Some(p) = player.take() {
                    p.stop();
                }
            }
            Ok(Cmd::Volume(v)) => {
                volume = v;
                if let Some(p) = &player {
                    p.set_volume(v);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if let Some(p) = &player {
            let mut st = status.lock();
            st.pos = start + p.get_pos().as_secs_f32();
            if p.empty() && !p.is_paused() {
                st.active = false;
                st.finished = true;
                player = None;
            }
        }
    }
}

/// Play/pause/stop/seek controls and the loaded clip, shared by AWC player and audio explorer.
pub struct Transport {
    /// Clip being played.
    pub clip: Option<PcmClip>,
    /// Id of the last started clip.
    pub id: u64,
    /// Volume 0..1.
    pub volume: f32,
    seek: Option<f32>,
}

impl Default for Transport {
    fn default() -> Self {
        Self {
            clip: None,
            id: 0,
            volume: 1.0,
            seek: None,
        }
    }
}

/// What the transport asks of its owner.
#[derive(PartialEq, Eq, Clone, Copy)]
pub enum TransportEvent {
    /// Nothing.
    None,
    /// Previous clicked.
    Prev,
    /// Next clicked.
    Next,
    /// Play clicked with nothing loaded.
    PlayRequested,
    /// The track finished.
    Finished,
}

impl Transport {
    /// Start playing a clip.
    pub fn play(&mut self, clip: PcmClip, ctx: &egui::Context) {
        engine().set_volume(self.volume);
        self.id = engine().play(clip.clone(), 0.0);
        self.clip = Some(clip);
        ctx.request_repaint();
    }

    /// Stop and forget the clip.
    pub fn stop(&mut self) {
        engine().stop();
        self.clip = None;
    }

    /// Draw the controls.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> TransportEvent {
        let mut ev = TransportEvent::None;
        let st = engine().snapshot();
        let mine = st.id == self.id && self.clip.is_some();
        let playing = mine && st.active && !st.paused;
        let paused = mine && st.active && st.paused;
        if mine && st.finished && !st.active {
            ev = TransportEvent::Finished;
        }
        let total = self.clip.as_ref().map(|c| c.duration()).unwrap_or(0.0);
        let fmt = |s: f32| format!("{}:{:02}", (s as u32) / 60, (s as u32) % 60);
        super::toolbar_scroll(ui, "transport_row1", |ui| {
            ui.horizontal(|ui| {
                if ui.button("⏮").clicked() {
                    ev = TransportEvent::Prev;
                }
                let label = if playing { "❚❚" } else { "▶" };
                if ui.button(label).clicked() {
                    if playing {
                        engine().pause();
                    } else if paused {
                        engine().resume();
                    } else {
                        ev = TransportEvent::PlayRequested;
                    }
                }
                if ui.button("◼").clicked() {
                    self.stop();
                }
                if ui.button("⏭").clicked() {
                    ev = TransportEvent::Next;
                }
                if mine {
                    ui.label(format!("{} / {}", fmt(st.pos), fmt(total)));
                }
            })
        });
        super::toolbar_scroll(ui, "transport_row2", |ui| {
            ui.horizontal(|ui| {
                let mut pos = if mine && st.active {
                    st.pos.min(total)
                } else {
                    0.0
                };
                let before = pos;
                let r = ui.add_enabled(
                    self.clip.is_some(),
                    egui::Slider::new(&mut pos, 0.0..=total.max(0.001))
                        .show_value(false)
                        .text("Position"),
                );
                if r.drag_stopped() || (r.changed() && !r.dragged() && (pos - before).abs() > 0.01)
                {
                    self.seek = Some(pos);
                }
                ui.label("🕩 Volume");
                if ui
                    .add(egui::Slider::new(&mut self.volume, 0.0..=1.0).show_value(false))
                    .changed()
                {
                    engine().set_volume(self.volume);
                }
            })
        });
        if let Some(p) = self.seek.take()
            && let Some(c) = self.clip.clone()
        {
            let paused_before = paused;
            self.id = engine().play(c, p);
            if paused_before {
                engine().pause();
            }
        }
        if playing {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
        if let Some(e) = &st.error {
            ui.colored_label(egui::Color32::LIGHT_RED, e);
        }
        ev
    }
}

struct Row {
    stream: usize,
    name: String,
    ty: String,
    length: f32,
    size: usize,
    stereo: bool,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Player,
    Details,
    Xml,
}

/// AWC player (`AwcForm`).
pub struct AwcViewer {
    name: String,
    awc: Arc<AwcFile>,
    rows: Vec<Row>,
    selected: Option<usize>,
    transport: Transport,
    tab: Tab,
    auto_jump: bool,
    info: String,
    loading: Option<Pending<PcmClip>>,
    save: Option<Pending<String>>,
    xml: Option<String>,
}

/// Name of a stream with the stereo marker applied.
fn stream_display_name(awc: &AwcFile, idx: usize) -> String {
    awc.stream_name(idx)
}

/// Decode a stream (or the stereo pair of a multichannel source) into a clip.
pub fn clip_for_stream(awc: &AwcFile, stream: usize, stereo: bool) -> Result<PcmClip, String> {
    if stereo {
        let mut chans = awc.channel_streams(stream);
        // left channel first
        chans.sort_by_key(|&i| {
            let n = awc.stream_name(i).to_lowercase();
            if n.ends_with("left") || n.ends_with(".l") {
                0
            } else {
                1
            }
        });
        let pcm: Vec<Vec<i16>> = chans.iter().map(|&i| awc.pcm_samples(i)).collect();
        let n = pcm.iter().map(|p| p.len()).min().unwrap_or(0);
        let mut out = Vec::with_capacity(n * pcm.len());
        for i in 0..n {
            for p in &pcm {
                out.push(p[i]);
            }
        }
        let rate = chans
            .first()
            .map(|&i| awc.streams[i].samples_per_second())
            .unwrap_or(44100);
        return Ok(PcmClip::from_i16(&out, pcm.len().max(1) as u16, rate));
    }
    if !awc.is_playable(stream) {
        return Err("this stream cannot be played".into());
    }
    let pcm = awc.pcm_samples(stream);
    let rate = awc.streams[stream].samples_per_second();
    Ok(PcmClip::from_i16(&pcm, 1, rate))
}

impl AwcViewer {
    /// Parse an AWC file.
    pub fn new(file: &LoadedFile) -> Result<Self, String> {
        let awc = AwcFile::from_bytes(&file.bytes, &file.name)
            .map_err(|e| format!("{}: {e}", file.name))?;
        let mut rows = Vec::new();
        let mut total = 0.0;
        for (i, s) in awc.streams.iter().enumerate() {
            let stereo = awc.channel_streams(i).len() == 2 && awc.multi_channel_source == Some(i);
            if !s.stream_blocks.is_empty() && !stereo {
                continue; // don't display multichannel source audios
            }
            let name = if stereo {
                "(Stereo Playback)".to_string()
            } else {
                stream_display_name(&awc, i)
            };
            let length = if stereo {
                awc.channel_streams(i)
                    .first()
                    .map(|&c| awc.streams[c].length_seconds())
                    .unwrap_or(0.0)
            } else {
                s.length_seconds()
            };
            total += length;
            rows.push(Row {
                stream: i,
                name,
                ty: s.type_string(),
                length,
                size: s.byte_length(&awc),
                stereo,
            });
        }
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        let t = total as u32;
        let info = format!(
            "{} track(s), Length: {}:{:02}:{:02}",
            awc.streams.len(),
            t / 3600,
            (t / 60) % 60,
            t % 60
        );
        Ok(Self {
            name: file.name.clone(),
            awc: Arc::new(awc),
            rows,
            selected: None,
            transport: Transport::default(),
            tab: Tab::Player,
            auto_jump: false,
            info,
            loading: None,
            save: None,
            xml: None,
        })
    }

    fn play_selected(&mut self, ctx: &egui::Context) {
        let Some(sel) = self.selected else { return };
        let Some(row) = self.rows.get(sel) else {
            return;
        };
        let awc = self.awc.clone();
        let (stream, stereo) = (row.stream, row.stereo);
        self.transport.stop();
        self.loading = Some(Pending::spawn(ctx, "decoding audio", move || {
            clip_for_stream(&awc, stream, stereo)
        }));
    }

    fn step(&mut self, delta: i32, ctx: &egui::Context) {
        if let Some(s) = self.selected {
            let n = s as i32 + delta;
            if n >= 0 && (n as usize) < self.rows.len() {
                self.selected = Some(n as usize);
                self.play_selected(ctx);
            } else {
                self.transport.stop();
            }
        }
    }

    fn details_text(&self) -> String {
        let a = &self.awc;
        let mut s = String::new();
        s.push_str(&format!(
            "Magic: 0x{:08X}\nVersion: {}\nFlags: 0x{:04X} (chunk indices {}, single channel encrypt {}, multichannel {}, multichannel encrypt {})\nStreams: {}\nData offset: {}\nWhole file encrypted: {}\n\n",
            a.magic, a.version, a.flags, a.chunk_indices_flag(), a.single_channel_encrypt_flag(),
            a.multi_channel_flag(), a.multi_channel_encrypt_flag(), a.stream_count, a.data_offset,
            a.whole_file_encrypted
        ));
        let sel = self
            .selected
            .and_then(|i| self.rows.get(i))
            .map(|r| r.stream);
        for (i, st) in a.streams.iter().enumerate() {
            if sel.is_some() && sel != Some(i) {
                continue;
            }
            s.push_str(&format!(
                "Stream {i}: {} (0x{:08X})\n  {}\n",
                a.stream_name(i),
                st.id,
                st.type_string()
            ));
            for (ci, c) in st.chunks.iter().enumerate() {
                let info = st.chunk_infos.get(ci);
                s.push_str(&format!(
                    "  [{}] {}{}\n",
                    ci,
                    c.describe(),
                    info.map(|x| format!(" (offset {}, size {})", x.offset, x.size))
                        .unwrap_or_default()
                ));
                match c {
                    AwcChunk::Markers(m) => {
                        for mk in m {
                            s.push_str(&format!(
                                "      marker {} value 0x{:08X} sample {}\n",
                                cw_formats::rel::hash_display(mk.name),
                                mk.value,
                                mk.sample_offset
                            ));
                        }
                    }
                    AwcChunk::Format(f) => {
                        s.push_str(&format!(
                            "      loop {}..{} point {}, play {}..{}, headroom {}, peak {:?}\n",
                            f.loop_begin,
                            f.loop_end,
                            f.loop_point,
                            f.play_begin,
                            f.play_end,
                            f.headroom,
                            f.peak
                        ));
                    }
                    _ => {}
                }
            }
            s.push('\n');
        }
        s
    }

    fn xml_text(&self) -> String {
        let a = &self.awc;
        let mut s =
            String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<AudioWaveContainer>\n");
        s.push_str(&format!("  <Version value=\"{}\" />\n", a.version));
        for (flag, name) in [
            (a.chunk_indices_flag(), "ChunkIndices"),
            (a.single_channel_encrypt_flag(), "SingleChannelEncrypt"),
            (a.multi_channel_flag(), "MultiChannel"),
            (a.multi_channel_encrypt_flag(), "MultiChannelEncrypt"),
            (a.whole_file_encrypted, "WholeFileEncrypt"),
        ] {
            if flag {
                s.push_str(&format!("  <{name} value=\"true\" />\n"));
            }
        }
        s.push_str("  <Streams>\n");
        let mut order: Vec<usize> = (0..a.streams.len()).collect();
        order.sort_by_key(|&i| a.stream_name(i));
        for i in order {
            let st: &AwcStream = &a.streams[i];
            s.push_str("    <Item>\n");
            s.push_str(&format!("      <Name>{}</Name>\n", a.stream_name(i)));
            if st.id != 0 {
                let ext = if st.midi().is_some() { "midi" } else { "wav" };
                s.push_str(&format!(
                    "      <FileName>{}.{ext}</FileName>\n",
                    a.stream_name(i)
                ));
            }
            if let Some(f) = &st.stream_format {
                s.push_str(&format!(
                    "      <StreamFormat>\n        <Codec>{}</Codec>\n        <Samples value=\"{}\" />\n        <SampleRate value=\"{}\" />\n        <Headroom value=\"{}\" />\n      </StreamFormat>\n",
                    f.codec().name(), f.samples, f.samples_per_second, f.headroom
                ));
            }
            s.push_str("      <Chunks>\n");
            for c in &st.chunks {
                s.push_str(&format!("        <Item><!-- {} --></Item>\n", c.describe()));
            }
            s.push_str("      </Chunks>\n    </Item>\n");
        }
        s.push_str("  </Streams>\n</AudioWaveContainer>\n");
        s
    }
}

impl Viewer for AwcViewer {
    fn title(&self) -> String {
        format!("{} [awc]", self.name)
    }

    fn on_close(&mut self, _r: Option<&mut cw_render::Renderer>) {
        self.transport.stop();
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        poll_save(&mut self.save, cx.toasts);
        if let Some(j) = &mut self.loading
            && let Some(r) = j.poll()
        {
            self.loading = None;
            match r {
                Ok(clip) => self.transport.play(clip, ui.ctx()),
                Err(e) => cx.toasts.error(e),
            }
        }
        super::toolbar_scroll(ui, "awc_tabs", |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Player, "Player");
                ui.selectable_value(&mut self.tab, Tab::Details, "Details");
                if ui
                    .selectable_value(&mut self.tab, Tab::Xml, "XML")
                    .clicked()
                    && self.xml.is_none()
                {
                    self.xml = Some(self.xml_text());
                }
            })
        });
        ui.separator();
        match self.tab {
            Tab::Player => self.player_ui(ui, cx),
            Tab::Details => {
                let mut t = self.details_text();
                egui::ScrollArea::both()
                    .id_salt("audio_scroll_1")
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut t)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY),
                        );
                    });
            }
            Tab::Xml => {
                let mut t = self.xml.clone().unwrap_or_default();
                egui::ScrollArea::both()
                    .id_salt("audio_scroll_2")
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut t)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY),
                        );
                    });
            }
        }
    }
}

impl AwcViewer {
    fn player_ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        super::toolbar_scroll(ui, "awc_info_row", |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.info);
                ui.checkbox(&mut self.auto_jump, "Auto-jump to next");
                if self.loading.is_some() {
                    ui.spinner();
                }
            })
        });
        match self.transport.ui(ui) {
            TransportEvent::Prev => self.step(-1, ui.ctx()),
            TransportEvent::Next => self.step(1, ui.ctx()),
            TransportEvent::PlayRequested => self.play_selected(ui.ctx()),
            TransportEvent::Finished => {
                if self.auto_jump {
                    self.step(1, ui.ctx());
                } else {
                    self.transport.stop();
                }
            }
            TransportEvent::None => {}
        }
        ui.separator();
        let mut export: Option<usize> = None;
        let mut play: Option<usize> = None;
        egui::ScrollArea::horizontal()
            .id_salt("awc_table_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                TableBuilder::new(ui)
                    .striped(true)
                    .sense(egui::Sense::click())
                    .column(Column::initial(260.0).resizable(true).clip(true))
                    .column(Column::initial(140.0).resizable(true))
                    .column(Column::initial(70.0))
                    .column(Column::remainder())
                    .header(20.0, |mut h| {
                        for t in ["Name", "Type", "Length", "Size"] {
                            h.col(|ui| {
                                ui.strong(t);
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(18.0, self.rows.len(), |mut row| {
                            let i = row.index();
                            let r = &self.rows[i];
                            row.set_selected(self.selected == Some(i));
                            row.col(|ui| {
                                ui.label(&r.name);
                            });
                            row.col(|ui| {
                                ui.label(&r.ty);
                            });
                            row.col(|ui| {
                                ui.label(format!(
                                    "{}:{:02}",
                                    (r.length as u32) / 60,
                                    (r.length as u32) % 60
                                ));
                            });
                            row.col(|ui| {
                                ui.label(format_size(r.size as u64));
                            });
                            let resp = row.response();
                            if resp.clicked() {
                                self.selected = Some(i);
                            }
                            if resp.double_clicked() {
                                self.selected = Some(i);
                                play = Some(i);
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Export as .wav").clicked() {
                                    export = Some(i);
                                    ui.close();
                                }
                            });
                        });
                    });
            });
        if play.is_some() {
            self.play_selected(ui.ctx());
        }
        if let Some(i) = export {
            self.selected = Some(i);
            let (stream, stereo, name) = {
                let r = &self.rows[i];
                (r.stream, r.stereo, r.name.clone())
            };
            let awc = self.awc.clone();
            let fname = if stereo {
                format!("{}.wav", crate::filetype::stem(&self.name))
            } else {
                format!("{name}.wav")
            };
            if self.save.is_none() {
                self.save = Some(save_as_job(ui.ctx(), fname, ("WAV", &["wav"]), move || {
                    if stereo {
                        let c = clip_for_stream(&awc, stream, true)?;
                        let pcm: Vec<u8> = c
                            .samples
                            .iter()
                            .flat_map(|&f| {
                                ((f * 32768.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes()
                            })
                            .collect();
                        Ok(make_wav(&pcm, c.rate, c.channels))
                    } else if let Some(m) = awc.streams[stream].midi() {
                        Ok(m.to_vec())
                    } else {
                        Ok(awc.wav_file(stream))
                    }
                }));
            }
        }
        let _ = cx;
        let _ = JenkIndex::global;
    }
}
