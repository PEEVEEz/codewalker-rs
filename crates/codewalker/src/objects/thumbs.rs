//! Thumbnails of the object browser, made while scrolling.
//!
//! The grid reports the items it shows each frame ([`Thumbs::update`]). Those without a
//! picture are queued (visible first); a few worker threads take them from the queue, read a
//! cached JPEG from disk or load the model with the browser's [`Loader`] (objects: the world
//! view's conversion; vehicles and peds: the Vehicles / Peds windows' loading), and send the
//! result back. The UI thread uploads at most a few models per frame, draws each once into
//! a small offscreen target, frees the model and keeps the picture as an egui texture. Queued
//! jobs that scrolled out of view are dropped; at most [`MAX_TEXTURES`] pictures are kept.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use cw_render::{
    Aabb, Camera, Instance, ModelId, ModelInput, RenderTarget, Renderer, Scene, ViewOptions, egui,
};
use cw_world::{GameFileCache, LoadState};
use glam::Mat4;
use parking_lot::{Condvar, Mutex, RwLock};

use crate::viewers::gamedata::Part;

/// Picture size in pixels (5:3, the card's picture).
pub const THUMB_W: u32 = 320;
/// Picture height in pixels.
pub const THUMB_H: u32 = 192;
/// Background of the pictures (a light blue, like the Plebmasters object list).
pub const THUMB_BG: [f32; 3] = [0.40, 0.70, 0.80];
/// Pictures kept as textures.
const MAX_TEXTURES: usize = 300;
/// Models drawn into pictures per frame at most.
const RENDERS_PER_FRAME: usize = 4;
/// Time per frame spent on drawing pictures at most.
const RENDER_BUDGET: Duration = Duration::from_millis(12);
/// Version of the look; bump to redraw cached pictures (older versions are deleted).
const DISK_VERSION: &str = cw_world::catalog::THUMBS_VERSION;
/// The saved pictures are trimmed (oldest first) to this size when the browser opens. A picture
/// is about 10–20 KB, so this holds roughly 25 000 of the ~80 000 objects.
pub const MAX_DISK_BYTES: u64 = 400 << 20;

/// Pictures saved on disk.
#[derive(Clone, Copy, Default)]
pub struct DiskStats {
    /// Files.
    pub files: usize,
    /// Total size in bytes.
    pub bytes: u64,
}

/// A loaded model, ready to upload.
pub enum Content {
    /// One converted model (an archetype).
    Mesh(Box<ModelInput>),
    /// Parts placed by their transforms (a vehicle with its wheels, a ped's components) and the
    /// paint of `vehicle_paint*` shaders.
    Parts(Vec<Part>, Paint),
}

/// Vehicle paint: tints of the body and the wheels (white elsewhere).
#[derive(Clone, Copy)]
pub struct Paint {
    /// Body colour.
    pub body: [f32; 4],
    /// Wheel colour.
    pub wheel: [f32; 4],
}

impl Default for Paint {
    fn default() -> Self {
        Self {
            body: [1.0; 4],
            wheel: [1.0; 4],
        }
    }
}

/// Loads the model of an item (by its hash) on a worker thread.
pub type Loader = Arc<dyn Fn(u32) -> Result<Content, String> + Send + Sync>;

/// Camera of the pictures (and the first view of the preview).
#[derive(Clone, Copy)]
pub struct ThumbView {
    /// Yaw in radians (0 looks along +Y).
    pub yaw: f32,
    /// Pitch in radians (negative looks down).
    pub pitch: f32,
    /// Multiplier of the framing distance.
    pub zoom: f32,
}

/// A model on the GPU with the scene that draws it.
pub struct Uploaded {
    /// The instances.
    pub scene: Scene,
    /// Bounds of the model.
    pub bounds: Aabb,
    model: Option<ModelId>,
    parts: Vec<Part>,
}

impl Uploaded {
    /// Upload `content` (`None`: nothing to draw).
    fn new(renderer: &mut Renderer, content: Content) -> Option<Self> {
        let mut scene = Scene::default();
        match content {
            Content::Mesh(m) => {
                if m.meshes.is_empty() {
                    return None;
                }
                let id = renderer.upload_model(&m);
                let Some(bounds) = renderer.model_aabb(id) else {
                    renderer.remove_model(id);
                    return None;
                };
                scene.instances.push(Instance::new(id, Mat4::IDENTITY));
                Some(Self {
                    scene,
                    bounds,
                    model: Some(id),
                    parts: Vec::new(),
                })
            }
            Content::Parts(mut parts, paint) => {
                let mut bounds = Aabb::EMPTY;
                for p in parts.iter_mut() {
                    p.ensure_uploaded(renderer);
                }
                for p in &parts {
                    let wheel = p.tag.starts_with("bone:wheel_");
                    let tint = move |s: &str| {
                        if s.starts_with("vehicle_paint") {
                            if wheel { paint.wheel } else { paint.body }
                        } else {
                            [1.0; 4]
                        }
                    };
                    p.add_to_scene(renderer, &mut scene, Mat4::IDENTITY, &tint, &mut bounds);
                }
                let mut up = Self {
                    scene,
                    bounds,
                    model: None,
                    parts,
                };
                if up.scene.instances.is_empty() || !bounds.is_valid() {
                    up.free(renderer);
                    return None;
                }
                Some(up)
            }
        }
    }

    /// Free the GPU models.
    fn free(&mut self, renderer: &mut Renderer) {
        self.scene.instances.clear();
        if let Some(id) = self.model.take() {
            renderer.remove_model(id);
        }
        for p in self.parts.iter_mut() {
            p.free(renderer);
        }
        self.parts.clear();
    }
}

/// A job result from a worker.
enum Done {
    /// A cached picture.
    Image(u32, egui::ColorImage),
    /// A loaded model, to draw (or keep for the preview).
    Model(u32, Box<Content>, bool),

    /// Nothing to draw (no model, conversion failed); `true` for the preview job.
    Failed(u32, String, bool),
}

#[derive(Default)]
struct Queue {
    /// Hashes to do, first first; `true`: the preview (keep the model).
    jobs: VecDeque<(u32, bool)>,
    stop: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    cv: Condvar,
}

enum State {
    /// Queued or being worked on.
    Busy,
    /// The picture and the frame it was last shown.
    Ready(egui::TextureHandle, u64),
    /// No picture (with the reason).
    Failed(String),
}

/// What the grid shows for an archetype.
pub enum Thumb<'a> {
    /// Not made yet.
    Loading,
    /// The picture.
    Ready(&'a egui::TextureHandle),
    /// No picture.
    Failed(&'a str),
}

/// The thumbnail maker of one game file cache.
pub struct Thumbs {
    shared: Arc<Shared>,
    rx: Receiver<Done>,
    states: HashMap<u32, State>,
    to_draw: VecDeque<(u32, Box<Content>)>,
    view: ThumbView,
    target: Option<RenderTarget>,
    disk: Option<PathBuf>,
    /// What is on disk (`None` while it is being counted).
    disk_stats: Arc<Mutex<Option<DiskStats>>>,
    frame: u64,
    /// The live preview's model.
    preview: Option<Preview>,
}

/// The model of the selected archetype, kept on the GPU for the live preview.
struct Preview {
    hash: u32,
    /// The job was queued.
    sent: bool,
    model: Option<Uploaded>,
    error: Option<String>,
}

impl Thumbs {
    /// Start the workers loading with `loader`. `disk`: keep the pictures as JPEG files there.
    pub fn new(
        loader: Loader,
        disk: Option<PathBuf>,
        view: ThumbView,
        ctx: &egui::Context,
    ) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            cv: Condvar::new(),
        });
        let disk_stats = Arc::new(Mutex::new(None));
        if let Some(root) = disk.clone() {
            let stats = disk_stats.clone();
            rayon::spawn(move || *stats.lock() = Some(trim_disk(&root, MAX_DISK_BYTES)));
        }
        let disk = disk.map(|d| d.join(DISK_VERSION));
        let (tx, rx) = unbounded();
        let n = std::thread::available_parallelism()
            .map_or(2, |n| n.get().saturating_sub(2).clamp(1, 4));
        for i in 0..n {
            let shared = shared.clone();
            let loader = loader.clone();
            let tx = tx.clone();
            let disk = disk.clone();
            let ctx = ctx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("cw thumbs {i}"))
                .spawn(move || worker(&shared, &loader, disk.as_deref(), &tx, &ctx));
        }
        Self {
            shared,
            rx,
            states: HashMap::new(),
            to_draw: VecDeque::new(),
            view,
            target: None,
            disk,
            disk_stats,
            frame: 0,
            preview: None,
        }
    }

    /// The thumbnail of `hash` for the grid.
    pub fn get(&mut self, hash: u32) -> Thumb<'_> {
        let frame = self.frame;
        match self.states.get_mut(&hash) {
            Some(State::Ready(t, used)) => {
                *used = frame;
                Thumb::Ready(t)
            }
            Some(State::Failed(e)) => Thumb::Failed(e),
            _ => Thumb::Loading,
        }
    }

    /// Jobs still to do (for the status line).
    pub fn pending(&self) -> usize {
        self.shared.queue.lock().jobs.len() + self.to_draw.len()
    }

    /// One frame: queue the pictures of `want` (in that order), take the finished jobs and draw
    /// a few models. `preview`: the selected item, whose model is kept for the live view.
    /// Returns true when the preview model became ready (see [`Self::preview`]).
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        renderer: &mut Renderer,
        env: Option<cw_render::Environment>,
        base_opts: &ViewOptions,
        want: &[u32],
        preview: Option<u32>,
    ) -> bool {
        self.frame += 1;
        // the preview: a new selection frees the old model
        if self.preview.as_ref().map(|p| p.hash) != preview {
            if let Some(Preview {
                model: Some(mut m), ..
            }) = self.preview.take()
            {
                m.free(renderer);
            }
            self.preview = preview.map(|hash| Preview {
                hash,
                sent: false,
                model: None,
                error: None,
            });
        }
        // queue: what is on screen and has no picture yet; the rest of the old queue is dropped
        {
            let mut q = self.shared.queue.lock();
            let mut jobs: VecDeque<(u32, bool)> = VecDeque::new();
            if let Some(p) = &mut self.preview {
                // first in line; kept while no worker has taken it yet
                if !p.sent || q.jobs.iter().any(|j| j.0 == p.hash && j.1) {
                    p.sent = true;
                    jobs.push_back((p.hash, true));
                }
            }
            let queued: HashSet<u32> = q.jobs.iter().filter(|j| !j.1).map(|j| j.0).collect();
            for &h in want {
                match self.states.get(&h) {
                    None => {}
                    Some(State::Busy) if queued.contains(&h) => {}
                    Some(_) => continue,
                }
                self.states.insert(h, State::Busy);
                jobs.push_back((h, false));
            }
            // jobs that left the screen are forgotten (they are queued again when they return)
            for (h, p) in &q.jobs {
                if !*p && !jobs.iter().any(|j| j.0 == *h && !j.1) {
                    self.states.remove(h);
                }
            }
            q.jobs = jobs;
        }
        self.shared.cv.notify_all();

        let mut preview_ready = false;
        while let Ok(d) = self.rx.try_recv() {
            match d {
                Done::Image(h, img) => {
                    let t = ctx.load_texture(format!("cw_thumb_{h:08x}"), img, Default::default());
                    self.states.insert(h, State::Ready(t, self.frame));
                }
                Done::Model(h, m, true) => {
                    if let Some(p) = &mut self.preview
                        && p.hash == h
                        && p.model.is_none()
                    {
                        match Uploaded::new(renderer, *m) {
                            Some(u) => {
                                p.model = Some(u);
                                preview_ready = true;
                            }
                            None => p.error = Some("nothing to draw".into()),
                        }
                    }
                }
                Done::Model(h, m, false) => self.to_draw.push_back((h, m)),
                Done::Failed(h, e, true) => {
                    if let Some(p) = &mut self.preview
                        && p.hash == h
                    {
                        p.error = Some(e);
                    }
                }
                Done::Failed(h, e, false) => {
                    self.states.insert(h, State::Failed(e));
                }
            }
        }
        // draw a few models into pictures
        let start = Instant::now();
        let mut drawn = 0;
        if !self.to_draw.is_empty() {
            let prev = renderer.environment().cloned();
            renderer.set_environment(env);
            while drawn < RENDERS_PER_FRAME && start.elapsed() < RENDER_BUDGET {
                let Some((h, m)) = self.to_draw.pop_front() else {
                    break;
                };
                let px = self.draw(renderer, *m, base_opts);
                if let (Some(dir), Some(px)) = (&self.disk, &px) {
                    save_jpeg(
                        dir.join(format!("{h:08x}.jpg")),
                        px.clone(),
                        self.disk_stats.clone(),
                    );
                }
                match px {
                    Some(px) => {
                        let img = egui::ColorImage::from_rgba_unmultiplied(
                            [THUMB_W as usize, THUMB_H as usize],
                            &px,
                        );
                        let t =
                            ctx.load_texture(format!("cw_thumb_{h:08x}"), img, Default::default());
                        self.states.insert(h, State::Ready(t, self.frame));
                    }
                    None => {
                        self.states
                            .insert(h, State::Failed("nothing to draw".into()));
                    }
                }
                drawn += 1;
            }
            renderer.set_environment(prev);
        }
        if !self.to_draw.is_empty() || self.pending() > 0 {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        self.evict(want);
        preview_ready
    }

    /// The camera that frames `bounds` the way the pictures do.
    pub fn camera_for(&self, bounds: &Aabb) -> Camera {
        frame_camera(&self.view, bounds)
    }

    /// The preview model once it is on the GPU.
    pub fn preview(&self) -> Option<&Uploaded> {
        self.preview.as_ref()?.model.as_ref()
    }

    /// Draw one model into a picture, opaque RGBA (`None`: it has no geometry).
    fn draw(
        &mut self,
        renderer: &mut Renderer,
        content: Content,
        base_opts: &ViewOptions,
    ) -> Option<Vec<u8>> {
        let target = self
            .target
            .get_or_insert_with(|| renderer.create_target(THUMB_W, THUMB_H));
        draw_content(renderer, target, &self.view, content, base_opts)
    }

    /// Drop the pictures not shown for the longest time beyond [`MAX_TEXTURES`].
    fn evict(&mut self, want: &[u32]) {
        let ready = self
            .states
            .values()
            .filter(|s| matches!(s, State::Ready(..)))
            .count();
        if ready <= MAX_TEXTURES {
            return;
        }
        let keep: HashSet<u32> = want.iter().copied().collect();
        let mut old: Vec<(u64, u32)> = self
            .states
            .iter()
            .filter_map(|(h, s)| match s {
                State::Ready(_, used) if !keep.contains(h) => Some((*used, *h)),
                _ => None,
            })
            .collect();
        old.sort_unstable();
        for (_, h) in old.into_iter().take(ready - MAX_TEXTURES) {
            self.states.remove(&h);
        }
    }

    /// The pictures saved on disk (`None`: not saving, or still counting).
    pub fn disk_stats(&self) -> Option<DiskStats> {
        self.disk.as_ref()?;
        *self.disk_stats.lock()
    }

    /// Delete the saved pictures (the ones in memory stay until they scroll away).
    pub fn clear_disk(&self) {
        let Some(dir) = self.disk.clone() else {
            return;
        };
        let stats = self.disk_stats.clone();
        *stats.lock() = None;
        rayon::spawn(move || {
            let _ = std::fs::remove_dir_all(&dir);
            *stats.lock() = Some(DiskStats::default());
        });
    }

    /// Why the preview model could not be made.
    pub fn preview_error(&self) -> Option<&str> {
        self.preview.as_ref().and_then(|p| p.error.as_deref())
    }

    /// Stop the workers and free the preview model.
    pub fn shutdown(&mut self, renderer: &mut Renderer) {
        self.shared.queue.lock().stop = true;
        self.shared.cv.notify_all();
        if let Some(Preview {
            model: Some(mut m), ..
        }) = self.preview.take()
        {
            m.free(renderer);
        }
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        self.shared.queue.lock().stop = true;
        self.shared.cv.notify_all();
    }
}

/// The orbit camera that frames `bounds` from `view`.
pub fn frame_camera(view: &ThumbView, bounds: &Aabb) -> Camera {
    let mut cam = Camera::orbit(bounds.center(), 1.0);
    cam.target_yaw = view.yaw;
    cam.target_pitch = view.pitch;
    cam.frame_aabb(bounds);
    cam.target_distance *= view.zoom;
    cam.snap();
    cam
}

/// Upload `content`, draw it once into `target` from `view`, free it; opaque RGBA pixels
/// (`None`: nothing to draw). The renderer's environment is used as it is.
pub fn draw_content(
    renderer: &mut Renderer,
    target: &RenderTarget,
    view: &ThumbView,
    content: Content,
    opts: &ViewOptions,
) -> Option<Vec<u8>> {
    let mut up = Uploaded::new(renderer, content)?;
    let cam = frame_camera(view, &up.bounds);
    target.reset_eye_adaptation();
    renderer.render(target, &cam, &up.scene, opts);
    let mut px = renderer.read_pixels(target);
    up.free(renderer);
    for p in px.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    Some(px)
}

/// The file of a saved picture: `<root>\<version>\<hash>.jpg`.
pub fn picture_path(root: &std::path::Path, hash: u32) -> PathBuf {
    root.join(DISK_VERSION).join(format!("{hash:08x}.jpg"))
}

/// Save an opaque RGBA picture of [`THUMB_W`] x [`THUMB_H`] pixels as JPEG now.
pub fn write_jpeg(path: &std::path::Path, rgba: &[u8]) -> Result<(), String> {
    let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let buf = image::RgbImage::from_raw(THUMB_W, THUMB_H, rgb).ok_or("bad picture size")?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut wr = std::io::BufWriter::new(f);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut wr, 85)
        .encode_image(&buf)
        .map_err(|e| e.to_string())
}

fn worker(
    shared: &Shared,
    loader: &Loader,
    disk: Option<&std::path::Path>,
    tx: &Sender<Done>,
    ctx: &egui::Context,
) {
    loop {
        let (h, preview) = {
            let mut q = shared.queue.lock();
            loop {
                if q.stop {
                    return;
                }
                if let Some(j) = q.jobs.pop_front() {
                    break j;
                }
                shared.cv.wait(&mut q);
            }
        };
        let done = if !preview
            && let Some(img) = disk.and_then(|d| load_jpeg(&d.join(format!("{h:08x}.jpg"))))
        {
            Done::Image(h, img)
        } else {
            match loader(h) {
                Ok(m) => Done::Model(h, Box::new(m), preview),
                Err(e) => Done::Failed(h, e, preview),
            }
        };
        if tx.send(done).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

/// Load and convert the model of archetype `h` (the world view's conversion).
pub fn load_archetype(
    cache: &Arc<GameFileCache>,
    h: u32,
    supports_bc: bool,
) -> Result<Content, String> {
    let arch = cache.archetype(h).ok_or("unknown archetype")?;
    let start = Instant::now();
    let dr = loop {
        match cache.try_get_drawable(&arch) {
            LoadState::Loaded(d) => break d,
            LoadState::Pending => {
                if start.elapsed() > Duration::from_secs(20) {
                    return Err("model load timed out".into());
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            LoadState::Missing => return Err("no model file".into()),
            LoadState::Error(e) => return Err(e.to_string()),
        }
    };
    // a fresh texture set: every texture is decoded for this model
    let known = RwLock::new(HashSet::new());
    crate::world::convert_world_drawable(
        cache,
        &dr,
        arch.hash,
        arch.texture_dict(),
        supports_bc,
        &known,
    )
    .map(|(m, _)| Content::Mesh(Box::new(m)))
}

fn load_jpeg(path: &std::path::Path) -> Option<egui::ColorImage> {
    let bytes = std::fs::read(path).ok()?;
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
        .ok()?
        .to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    ))
}

/// Delete the pictures of older looks (other version folders under `root`), then the oldest
/// pictures of this one until the folder is under 3/4 of `limit` bytes when it is over it.
fn trim_disk(root: &std::path::Path, limit: u64) -> DiskStats {
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            if e.file_name() != DISK_VERSION && e.path().is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let dir = root.join(DISK_VERSION);
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let m = e.metadata().ok()?;
                    m.is_file().then(|| {
                        (
                            m.modified().unwrap_or(std::time::UNIX_EPOCH),
                            m.len(),
                            e.path(),
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total > limit {
        files.sort_by_key(|f| f.0);
        let target = limit / 4 * 3;
        let mut removed = 0;
        for (_, len, path) in &files {
            if total <= target {
                break;
            }
            if std::fs::remove_file(path).is_ok() {
                total -= len;
                removed += 1;
            }
        }
        files.drain(..removed);
    }
    DiskStats {
        files: files.len(),
        bytes: total,
    }
}

/// Save an opaque RGBA picture of [`THUMB_W`] x [`THUMB_H`] pixels as JPEG (on the rayon pool).
fn save_jpeg(path: PathBuf, rgba: Vec<u8>, stats: Arc<Mutex<Option<DiskStats>>>) {
    rayon::spawn(move || {
        let rgb: Vec<u8> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let Some(buf) = image::RgbImage::from_raw(THUMB_W, THUMB_H, rgb) else {
            return;
        };
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let Ok(f) = std::fs::File::create(&path) else {
            return;
        };
        let mut wr = std::io::BufWriter::new(f);
        if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut wr, 85)
            .encode_image(&buf)
            .is_ok()
        {
            drop(wr);
            let len = std::fs::metadata(&path).map_or(0, |m| m.len());
            if let Some(s) = stats.lock().as_mut() {
                s.files += 1;
                s.bytes += len;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_is_trimmed_oldest_first_and_old_looks_are_deleted() {
        let root = std::env::temp_dir().join(format!("cw_thumbs_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join(DISK_VERSION);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(root.join("v0")).unwrap();
        std::fs::write(root.join("v0").join("old.jpg"), [0u8; 10]).unwrap();
        for i in 0..8 {
            std::fs::write(dir.join(format!("{i:08x}.jpg")), [0u8; 100]).unwrap();
            // distinct modification times
            std::thread::sleep(Duration::from_millis(15));
        }
        // 800 bytes over a 400 byte limit: trimmed to 3/4 of it (300 bytes, 3 files)
        let s = trim_disk(&root, 400);
        assert_eq!((s.files, s.bytes), (3, 300));
        assert!(!root.join("v0").exists());
        assert!(!dir.join("00000000.jpg").exists());
        assert!(dir.join("00000007.jpg").exists());
        // under the limit: nothing is deleted
        let s = trim_disk(&root, 400);
        assert_eq!(s.files, 3);
        let _ = std::fs::remove_dir_all(&root);
    }
}
