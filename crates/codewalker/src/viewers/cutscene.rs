//! Cutscene viewer (`CutsceneForm`): list of the `.cut` files of the game, the object / event
//! tree, a timeline with the camera cuts and events, play / pause / seek and a 3D view showing the
//! peds, props and vehicles of the cutscene at their animated root positions.
//!
//! The animation clips are the `<cutscene>-<n>.ycd` dictionaries (one per camera cut); the
//! cutscene map of [`cw_resource::clip::ClipDictionary`] resolves the clip of an object by its
//! streaming name. Peds are placed with the root motion and animated: the clip of the current cut
//! is evaluated on the ped skeleton ([`SkeletonPose`], with the ped's face expression) and skins
//! the component drawables on the GPU. The soundtrack of the audio object is mixed from the
//! cutscene's `dat54` streaming sound ([`super::cutscene_audio`]) and plays on the shared audio
//! engine from the playback time, restarting on seeks and loops, as CodeWalker's form does.
//! CodeWalker has no handling for the light and particle effect objects and events of a cutscene
//! (the `EnableLight` / `EnableParticleEffect` event handlers are empty), so they are listed with
//! the other objects and events but not drawn.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cw_core::{JenkIndex, joaat_lower};
use cw_formats::cut::{CutFile, CutObject, CutObjectKind, CutsceneFile2};
use cw_formats::peds::PedInitData;
use cw_render::{Aabb, Camera, CameraMode, Instance, Renderer, Scene, Viewport3d, egui};
use cw_resource::clip::{Clip, ClipDictionary};
use cw_resource::drawable::Skeleton;
use cw_resource::pose::SkeletonPose;
use cw_rpf::{EntryRef, RpfManager};
use glam::{Mat4, Quat, Vec3};

use super::audio::engine;
use super::cutscene_audio::{AudioDb, CutAudio};
use super::gamedata::{
    Part, best_entry, bytes_to_xml, convert_parts, frame, load_model, ytd_named,
};
use super::peds::{PedAssets, load_component, load_ped, skin_parts};
use super::vehicles::load_vehicle;
use super::{OpenCtx, Pending, ViewCtx, Viewer};
use crate::convert::TextureSet;

const DEG2RAD: f32 = 0.017_453_292;

/// Rotation offset applied to animated cameras (`Cutscene.CameraRotationOffset`).
pub fn camera_rotation_offset() -> Quat {
    Quat::from_axis_angle(Vec3::X, -std::f32::consts::FRAC_PI_2)
        * Quat::from_axis_angle(Vec3::Z, std::f32::consts::PI)
}

/// State of a cutscene at one point in time, from replaying the events (`RaiseEvents`).
#[derive(Clone, Debug, Default)]
pub struct FrameState {
    /// Objects whose models are loaded and shown.
    pub enabled: HashSet<i32>,
    /// Scene origin.
    pub position: Vec3,
    /// Scene rotation.
    pub rotation: Quat,
    /// Camera from the last `CameraCut` event: object id, position, rotation.
    pub camera: Option<(i32, Vec3, Quat)>,
    /// Near / far draw distance of the last camera cut.
    pub clip: (f32, f32),
    /// Active subtitle `(text, seconds left)`.
    pub subtitle: Option<(String, f32)>,
    /// Latest ped variation per `(object, component)`: `(drawable, texture)`.
    pub variations: HashMap<(i32, i32), (i32, i32)>,
    /// Audio object chosen by the last `LoadAudio` event (`Cutscene.SoundPlayer`).
    pub audio: Option<i32>,
}

/// Replay the load / play events and concat data of `cf` up to `time`.
pub fn replay(cf: &CutsceneFile2, time: f32) -> FrameState {
    let mut s = FrameState {
        position: cf.offset,
        rotation: Quat::from_axis_angle(Vec3::Z, cf.rotation),
        clip: (0.5, 12000.0),
        ..Default::default()
    };
    for e in cf.load_events.iter().chain(cf.events.iter()) {
        if e.time > time {
            // events are sorted by time within each list
            continue;
        }
        let args = cf.args_of(e);
        match e.event_id {
            0 => {
                if let Some(a) = args {
                    s.position = a.offset;
                    s.rotation = Quat::from_axis_angle(Vec3::Z, a.rotation * DEG2RAD);
                }
            }
            4 => {
                if let Some(o) = e.object_id {
                    s.audio = Some(o);
                }
            }
            6 => {
                if let Some(a) = args {
                    s.enabled.extend(a.object_ids.iter().copied());
                }
            }
            7 => {
                if let Some(a) = args {
                    for i in &a.object_ids {
                        s.enabled.remove(i);
                    }
                }
            }
            14 => {
                if let Some(o) = e.object_id {
                    s.enabled.insert(o);
                }
            }
            15 => {
                if let Some(o) = e.object_id {
                    s.enabled.remove(&o);
                }
            }
            30 => {
                if let Some(a) = args {
                    let end = e.time + a.subtitle_duration;
                    if time < end {
                        s.subtitle = Some((clean_subtitle(&a.name_text, a.name), end - time));
                    }
                }
            }
            34 => {
                if let (Some(a), Some(o)) = (args, e.object_id) {
                    s.variations
                        .insert((o, a.component), (a.drawable, a.texture));
                }
            }
            43 => {
                if let (Some(a), Some(o)) = (args, e.object_id) {
                    let rot =
                        s.rotation * Quat::from_axis_angle(Vec3::X, std::f32::consts::FRAC_PI_2);
                    s.camera = Some((o, s.position + rot * a.position, rot * a.rotation_quat));
                    s.clip = (
                        if a.near_draw_distance > 0.0 {
                            a.near_draw_distance.min(0.5)
                        } else {
                            0.5
                        },
                        if a.far_draw_distance > 0.0 {
                            a.far_draw_distance.max(1000.0)
                        } else {
                            12000.0
                        },
                    );
                }
            }
            _ => {}
        }
    }
    for c in &cf.concat_data {
        if c.start_time > time || c.scene_name == 0 {
            break;
        }
        s.position = c.offset;
        s.rotation = Quat::from_axis_angle(Vec3::Z, c.rotation * DEG2RAD);
    }
    s
}

fn clean_subtitle(text: &str, hash: u32) -> String {
    let t = if text.is_empty() || text.starts_with("hash_") {
        JenkIndex::global().name_or_hex(hash)
    } else {
        text.to_string()
    };
    t.replace("~z~", "")
        .replace("~c~~n~", "\n - ")
        .replace("~n~", "\n")
        .replace("~c~", " - ")
        .replace("~t~", " - ")
}

/// Root position / rotation of a clip at `offset` seconds (`updateObjectTransform`).
pub fn eval_root(
    clip: &Clip,
    offset: f32,
    bone_tag: u16,
    pos_track: u8,
    rot_track: u8,
) -> (Option<Vec3>, Option<Quat>) {
    let (mut p, mut r) = (None, None);
    for (anim, t) in clip.animations_at(offset as f64) {
        let f = anim.frame_position(t);
        if let Some(i) = anim.find_bone_index(bone_tag, pos_track) {
            p = Some(anim.evaluate_vector4(&f, i, true).truncate());
        }
        if let Some(i) = anim.find_bone_index(bone_tag, rot_track) {
            r = Some(anim.evaluate_quaternion(&f, i, true));
        }
    }
    (p, r)
}

/// The model of a scene object.
#[allow(clippy::large_enum_variant)] // few instances, boxing would churn call sites
pub enum ObjModel {
    /// Nothing to draw.
    None,
    /// A ped with its component parts.
    Ped {
        /// Assets (for variation changes).
        assets: Arc<PedAssets>,
        /// Component parts.
        parts: Vec<Part>,
        /// Pose of the ped skeleton (`None` without a `.yft`).
        pose: Option<SkeletonPose>,
    },
    /// Props and vehicles: parts with their own transforms.
    Parts(Vec<Part>),
}

/// An object of the loaded cutscene (`CutsceneObject`).
pub struct SceneObj {
    /// Cut object.
    pub obj: CutObject,
    /// Animation name hash used to find the clip.
    pub anim_hash: u32,
    /// Model.
    pub model: ObjModel,
    /// Load problem, if any.
    pub error: Option<String>,
    /// Current animated position (before the scene transform).
    pub position: Vec3,
    /// Current animated rotation.
    pub rotation: Quat,
    /// Variation state applied per component.
    pub applied: HashMap<i32, (i32, i32)>,
    /// `(cut index, clip time bits)` the ped pose was evaluated for.
    pub pose_key: Option<(usize, u32)>,
    /// The pose changed: skin the meshes again.
    pub repose: bool,
    /// Skeleton poses of the parts of a prop / vehicle / weapon (`None` for parts without a
    /// skeleton), animated with the object's clip.
    pub part_poses: Vec<Option<SkeletonPose>>,
}

/// A loaded cutscene.
pub struct LoadedCutscene {
    /// The parsed file.
    pub cut: CutFile,
    /// Entry path.
    pub path: String,
    /// Objects by id order.
    pub objects: Vec<SceneObj>,
    /// Soundtrack of each audio object (by object id), or why it could not be loaded.
    pub audio: HashMap<i32, Result<CutAudio, String>>,
    /// Cutscene clip maps per camera cut (index = `-N.ycd`).
    pub maps: Vec<Option<HashMap<u32, Arc<Clip>>>>,
    /// Dictionaries found.
    pub ycds_found: usize,
    /// Errors.
    pub errors: Vec<String>,
}

fn load_prop_parts(mgr: &RpfManager, name: &str, bc: bool) -> Result<Vec<Part>, String> {
    let h = joaat_lower(name);
    let e = mgr
        .entries_by_short_name_hash(h)
        .into_iter()
        .rfind(|e| {
            let n = &e.entry().name_lower;
            n.ends_with(".ydr") || n.ends_with(".yft") || n.ends_with(".ydd")
        })
        .ok_or_else(|| format!("{name}: model not found"))?;
    let m = load_model(&e)?;
    let mut set = TextureSet::default();
    for (i, d) in m.embedded_textures().into_iter().enumerate() {
        set.add(joaat_lower(&format!("{name}.embedded{i}")), d.clone());
    }
    if let Some((hh, d)) = ytd_named(mgr, &format!("{}.ytd", name.to_ascii_lowercase())) {
        set.add(hh, d);
    }
    Ok(convert_parts(&m, name, &set, bc, false, Some(0)))
}

/// Load a cutscene: the `.cut`, its clip dictionaries and the models of all objects (blocking).
pub fn load_cutscene(
    mgr: &RpfManager,
    entry: &EntryRef,
    bc: bool,
) -> Result<LoadedCutscene, String> {
    let data = entry
        .extract_file()
        .map_err(|e| format!("{}: {e}", entry.path()))?;
    let xml = bytes_to_xml(&data).map_err(|e| format!("{}: {e}", entry.path()))?;
    let cut =
        CutFile::from_xml(entry.name(), &xml).map_err(|e| format!("{}: {e}", entry.path()))?;
    let cf = &cut.cutscene;
    let short = cut.short_name();
    let mut errors = Vec::new();

    // LoadYcds: <name>-<i>.ycd for each camera cut
    let mut maps = Vec::new();
    let mut ycds_found = 0;
    for i in 0..=cf.camera_cut_list.len() {
        let name = format!("{short}-{i}.ycd");
        let map = best_entry(mgr, &name).and_then(|e| {
            let r = e.extract_resource().ok()?;
            match ClipDictionary::from_resource(&r) {
                Ok(d) => Some(d.cutscene_map(i as i32)),
                Err(err) => {
                    log::warn!("{name}: {err}");
                    None
                }
            }
        });
        if map.is_some() {
            ycds_found += 1;
        }
        maps.push(map);
    }

    // CreateSceneObjects
    let mut objects = Vec::new();
    let mut ref_counts: HashMap<u32, u32> = HashMap::new();
    for o in &cf.objects {
        let name = o.model_name();
        let mut anim_hash = 0;
        let mut model = ObjModel::None;
        let mut error = None;
        match o.kind {
            CutObjectKind::PedModel => {
                anim_hash = o.streaming_name;
                let init = PedInitData {
                    name: name.clone(),
                    ..Default::default()
                };
                let l = load_ped(mgr, &init, bc);
                if l.assets.variation.is_none() {
                    error = Some(format!("ped {name}: no variation info"));
                }
                let parts = l.defaults.into_iter().map(|(_, _, p)| p).collect();
                let pose = l.assets.skeleton.as_ref().map(SkeletonPose::new);
                model = ObjModel::Ped {
                    assets: l.assets,
                    parts,
                    pose,
                };
            }
            CutObjectKind::PropModel | CutObjectKind::WeaponModel => {
                anim_hash = o.streaming_name;
                match load_prop_parts(mgr, &name, bc) {
                    Ok(p) => model = ObjModel::Parts(p),
                    Err(e) => error = Some(e),
                }
            }
            CutObjectKind::VehicleModel => {
                anim_hash = o.streaming_name;
                match load_vehicle(mgr, &name, &name, &HashMap::new(), true, bc) {
                    Ok(v) => model = ObjModel::Parts(v.parts),
                    Err(e) => error = Some(e),
                }
            }
            CutObjectKind::Camera => anim_hash = o.name,
            _ => {}
        }
        if let Some(e) = &error {
            errors.push(format!("object {}: {e}", o.object_id));
        }
        // duplicate names get "name^n" animation names
        if anim_hash != 0 && o.kind != CutObjectKind::Camera {
            let c = ref_counts.entry(anim_hash).or_insert(0);
            if *c > 0 {
                anim_hash = joaat_lower(&format!("{}^{}", name.to_ascii_lowercase(), c));
            }
            *c += 1;
        }
        let part_poses = match &model {
            ObjModel::Parts(parts) => parts
                .iter()
                .map(|p| p.conv.skeleton.as_ref().map(SkeletonPose::new))
                .collect(),
            _ => Vec::new(),
        };
        objects.push(SceneObj {
            obj: o.clone(),
            anim_hash,
            model,
            error,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            applied: HashMap::new(),
            pose_key: None,
            repose: true,
            part_poses,
        });
    }
    // InitAudio of the audio objects
    let mut audio = HashMap::new();
    let audio_objects: Vec<&SceneObj> = objects
        .iter()
        .filter(|o| o.obj.kind == CutObjectKind::Audio)
        .collect();
    if !audio_objects.is_empty() {
        let db = AudioDb::load(mgr);
        for so in audio_objects {
            let name = so.obj.name_text.to_ascii_lowercase();
            audio.insert(so.obj.object_id, db.load_audio(&name, so.obj.offset));
        }
    }
    Ok(LoadedCutscene {
        path: entry.path().to_string(),
        cut,
        objects,
        audio,
        maps,
        ycds_found,
        errors,
    })
}

/// Transforms of the scene objects at `time`, and the camera pose. Returns
/// `(camera position, camera rotation)` when a camera exists.
pub fn update_scene(cs: &mut LoadedCutscene, fs: &FrameState, time: f32) -> Option<(Vec3, Quat)> {
    let cf = &cs.cut.cutscene;
    let (cut_index, cut_start) = cf.cut_at(time);
    let offset = time - cut_start;
    let map = cs.maps.get(cut_index).and_then(|m| m.as_ref());
    let mut cam = None;
    for so in cs.objects.iter_mut() {
        let id = so.obj.object_id;
        if so.obj.kind == CutObjectKind::Camera {
            if let Some((cid, pos, rot)) = fs.camera
                && cid == id
            {
                so.position = pos;
                so.rotation = rot;
                cam = Some((pos, rot));
            }
            if let Some(clip) = map.and_then(|m| m.get(&so.anim_hash)) {
                let (p, r) = eval_root(clip, offset, 0, 7, 8);
                let mut lp = Vec3::ZERO;
                let mut lr = Quat::IDENTITY;
                if let Some(p) = p {
                    lp = p;
                }
                if let Some(r) = r {
                    lr = r;
                }
                let pos = fs.position + fs.rotation * lp;
                let rot = fs.rotation * lr * camera_rotation_offset();
                so.position = pos;
                so.rotation = rot;
                cam = Some((pos, rot));
            }
            continue;
        }
        if so.anim_hash == 0 {
            continue;
        }
        let mut pos = fs.position;
        let mut rot = fs.rotation;
        if let Some(clip) = map.and_then(|m| m.get(&so.anim_hash)) {
            let (p, r) = eval_root(clip, offset, 0, 5, 6);
            if let Some(p) = p {
                so.position = p;
            }
            if let Some(r) = r {
                so.rotation = r;
            }
            pos += rot * so.position;
            rot *= so.rotation;
        }
        so.position = pos;
        so.rotation = rot;
        // animate the ped skeleton with the clip of the current cut
        if let ObjModel::Ped {
            assets,
            pose: Some(pose),
            ..
        } = &mut so.model
            && fs.enabled.contains(&id)
        {
            let clip = map.and_then(|m| m.get(&so.anim_hash));
            let key = match clip {
                Some(_) => (cut_index, offset.to_bits()),
                None => (usize::MAX, 0),
            };
            if so.pose_key != Some(key) {
                so.pose_key = Some(key);
                so.repose = true;
                pose.enable_root_motion = false;
                pose.reset();
                if let Some(clip) = clip {
                    pose.apply_clip(clip, offset as f64, assets.expression.as_deref());
                }
                pose.update();
            }
        }
        // props, vehicles and weapons: bone animation of every part with a skeleton
        if let ObjModel::Parts(_) = &so.model
            && fs.enabled.contains(&id)
            && so.part_poses.iter().any(|p| p.is_some())
        {
            let clip = map.and_then(|m| m.get(&so.anim_hash));
            let key = match clip {
                Some(_) => (cut_index, offset.to_bits()),
                None => (usize::MAX, 0),
            };
            if so.pose_key != Some(key) {
                so.pose_key = Some(key);
                so.repose = true;
                for pose in so.part_poses.iter_mut().flatten() {
                    pose.enable_root_motion = false;
                    pose.reset();
                    if let Some(clip) = clip {
                        pose.apply_clip(clip, offset as f64, None);
                    }
                    pose.update();
                }
            }
        }
    }
    cam
}

/// Add the geometries of a prop / vehicle part, following its animated skeleton: skinned models
/// are skinned with the part's pose, models attached to a bone take the bone's transform
/// (`ModelViewer`), and vehicle fragment children (`bone:<name>`) move with the main drawable's
/// bone (the pose delta `abs * inverse bind` applied to the bind placement).
fn add_animated_part(
    renderer: &mut Renderer,
    scene: &mut Scene,
    part: &Part,
    world: Mat4,
    pose: Option<&SkeletonPose>,
    parent: Option<(&SkeletonPose, &Skeleton)>,
    bounds: &mut Aabb,
) {
    if !part.visible {
        return;
    }
    let lod = part.lod.min(3);
    let mut base = part.transform;
    if let (Some(bone), Some((pp, sk))) = (part.tag.strip_prefix("bone:"), parent)
        && let Some(i) = sk
            .bones
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case(bone))
        && let Some(d) = pp.skin().get(i)
    {
        base = *d * base;
    }
    let has_transforms = pose.is_some()
        && part
            .conv
            .skeleton
            .as_ref()
            .is_some_and(|s| !s.transformations.is_empty());
    for g in &part.geoms[lod] {
        let Some(id) = g.id else { continue };
        let cm = part.conv.lods[lod].get(g.model);
        let mut m = world * base;
        if let (Some(p), Some(cm)) = (pose, cm)
            && has_transforms
            && !cm.is_skin
            && let Some(a) = p.abs().get(cm.bone_index as usize)
        {
            m *= *a;
        }
        scene.instances.push(Instance::new(id, m));
        if let Some(b) = renderer.model_aabb(id) {
            *bounds = bounds.union(&b.transformed(&m));
        }
    }
}

/// Upload and add the enabled objects of the cutscene to `scene`: peds (skinned by their pose),
/// props / vehicles / weapons (following their animated skeletons) and locators for animated
/// objects without a model.
pub fn add_objects(
    renderer: &mut Renderer,
    cs: &mut LoadedCutscene,
    enabled: &HashSet<i32>,
    scene: &mut Scene,
    bounds: &mut Aabb,
) {
    let white = |_: &str| [1.0f32; 4];
    for so in cs.objects.iter_mut() {
        if !enabled.contains(&so.obj.object_id) {
            continue;
        }
        let world = Mat4::from_rotation_translation(so.rotation, so.position);
        if let ObjModel::Ped {
            parts,
            pose: Some(pose),
            ..
        } = &mut so.model
        {
            let mut repose = std::mem::take(&mut so.repose);
            for p in parts.iter_mut() {
                repose |= !p.is_uploaded();
                p.ensure_uploaded(renderer);
            }
            if repose {
                skin_parts(renderer, parts.iter(), pose.skin());
            }
        }
        match &mut so.model {
            ObjModel::Ped { parts, .. } => {
                for p in parts.iter_mut() {
                    p.ensure_uploaded(renderer);
                    p.add_to_scene(renderer, scene, world, &white, bounds);
                }
            }
            ObjModel::Parts(parts) => {
                let mut repose = std::mem::take(&mut so.repose);
                for p in parts.iter_mut() {
                    repose |= !p.is_uploaded();
                    p.ensure_uploaded(renderer);
                }
                if repose {
                    for (p, pose) in parts.iter().zip(so.part_poses.iter()) {
                        if let Some(pose) = pose {
                            skin_parts(renderer, std::iter::once(p), pose.skin());
                        }
                    }
                }
                // the main drawable's pose moves the vehicle fragment children
                let main = parts
                    .iter()
                    .zip(so.part_poses.iter())
                    .find_map(|(p, pose)| match (&p.conv.skeleton, pose) {
                        (Some(sk), Some(pose)) if p.tag == "main" => Some((pose, sk)),
                        _ => None,
                    });
                for (i, p) in parts.iter().enumerate() {
                    add_animated_part(
                        renderer,
                        scene,
                        p,
                        world,
                        so.part_poses.get(i).and_then(|x| x.as_ref()),
                        main,
                        bounds,
                    );
                }
            }
            ObjModel::None => {
                // locators for objects without a model: animated ones show a marker
                if so.anim_hash != 0 {
                    let p = so.position;
                    scene.add_line(p - Vec3::X * 0.3, p + Vec3::X * 0.3, [255, 200, 0, 255]);
                    scene.add_line(p - Vec3::Y * 0.3, p + Vec3::Y * 0.3, [255, 200, 0, 255]);
                    scene.add_line(p - Vec3::Z * 0.3, p + Vec3::Z * 0.3, [255, 200, 0, 255]);
                }
            }
        }
    }
}

/// Which clip drives an object in the current cut (for the tree).
fn has_clip(cs: &LoadedCutscene, so: &SceneObj, time: f32) -> bool {
    let (ci, _) = cs.cut.cutscene.cut_at(time);
    cs.maps
        .get(ci)
        .and_then(|m| m.as_ref())
        .is_some_and(|m| m.contains_key(&so.anim_hash))
}

/// Cutscene list entry.
#[derive(Clone)]
struct CutItem {
    path: String,
    entry: EntryRef,
}

/// The cutscene window.
pub struct CutsceneViewer {
    ocx: OpenCtx,
    list: Option<Arc<Vec<CutItem>>>,
    list_job: Option<Pending<Vec<CutItem>>>,
    filter: String,
    load: Option<Pending<LoadedCutscene>>,
    loading_name: String,
    cs: Option<LoadedCutscene>,
    time: f32,
    playing: bool,
    animate_camera: bool,
    subtitles: bool,
    frame: FrameState,
    #[allow(clippy::type_complexity)] // pending variation jobs
    var_jobs: Vec<(usize, i32, (i32, i32), Pending<Part>)>,
    selected_obj: Option<usize>,
    viewport: Viewport3d,
    scene: Scene,
    framed: bool,
    last_update: Option<f64>,
    cam_pose: Option<(Vec3, Quat)>,
    show_objects: bool,
    /// Play the soundtrack (`EnableAudio`).
    audio_on: bool,
    /// Volume 0..1.
    volume: f32,
    /// The soundtrack that is playing.
    audio_run: Option<AudioRun>,
}

/// A soundtrack started on the audio engine.
struct AudioRun {
    /// Audio object id.
    obj: i32,
    /// Engine clip id.
    id: u64,
    /// Playback time the audio is in sync with.
    pos: f32,
}

impl CutsceneViewer {
    /// Create the window and list the cutscenes.
    pub fn new(ctx: &egui::Context, ocx: &OpenCtx) -> Self {
        let list_job = ocx.manager.clone().map(|m| {
            Pending::spawn(ctx, "listing cutscenes", move || {
                let mut v: Vec<CutItem> = m
                    .iter_entries()
                    .filter(|e| e.entry().name_lower.ends_with(".cut") && !e.entry().is_directory())
                    .map(|e| CutItem {
                        path: e.path().to_string(),
                        entry: e,
                    })
                    .collect();
                v.sort_by(|a, b| {
                    a.entry
                        .entry()
                        .name_lower
                        .cmp(&b.entry.entry().name_lower)
                        .then(a.path.cmp(&b.path))
                });
                Ok(v)
            })
        });
        Self {
            ocx: ocx.clone(),
            list: None,
            list_job,
            filter: String::new(),
            load: None,
            loading_name: String::new(),
            cs: None,
            time: 0.0,
            playing: false,
            animate_camera: true,
            subtitles: true,
            frame: FrameState::default(),
            var_jobs: Vec::new(),
            selected_obj: None,
            viewport: Viewport3d::orbit(),
            scene: Scene::default(),
            framed: false,
            last_update: None,
            cam_pose: None,
            show_objects: true,
            audio_on: true,
            volume: 0.5,
            audio_run: None,
        }
    }

    /// `StopAudio`.
    fn stop_audio(&mut self) {
        if let Some(run) = self.audio_run.take()
            && engine().snapshot().id == run.id
        {
            engine().stop();
        }
    }

    /// Keep the soundtrack in step with the playback (`PlayAudio` / `StopAudio` of the form):
    /// started at `fOffset + time` when playing starts or the audio object changes, restarted
    /// when the time jumps (a seek or the loop), stopped when paused.
    fn sync_audio(&mut self, dt: f32) {
        let track = if self.playing && self.audio_on {
            self.cs.as_ref().and_then(|cs| {
                let id = self.frame.audio?;
                match cs.audio.get(&id)? {
                    Ok(a) => Some((id, a.clone())),
                    Err(_) => None,
                }
            })
        } else {
            None
        };
        let Some((id, a)) = track else {
            self.stop_audio();
            return;
        };
        if let Some(run) = &mut self.audio_run
            && run.obj == id
        {
            run.pos += dt;
            if (self.time - run.pos).abs() < 0.3 {
                return;
            }
        }
        self.stop_audio();
        let e = engine();
        e.set_volume(self.volume);
        let eid = e.play(a.clip.clone(), (a.offset + self.time).max(0.0));
        self.audio_run = Some(AudioRun {
            obj: id,
            id: eid,
            pos: self.time,
        });
    }

    fn free(&mut self, renderer: Option<&mut Renderer>) {
        if let (Some(r), Some(cs)) = (renderer, self.cs.as_mut()) {
            for o in cs.objects.iter_mut() {
                match &mut o.model {
                    ObjModel::Ped { parts, .. } | ObjModel::Parts(parts) => {
                        for p in parts.iter_mut() {
                            p.free(r);
                        }
                    }
                    ObjModel::None => {}
                }
            }
        }
        self.stop_audio();
        self.cs = None;
        self.var_jobs.clear();
    }

    fn start(&mut self, ctx: &egui::Context, item: &CutItem) {
        let Some(mgr) = self.ocx.manager.clone() else {
            return;
        };
        let e = item.entry.clone();
        let bc = self.ocx.supports_bc;
        self.loading_name = item.entry.name().to_string();
        self.load = Some(Pending::spawn(
            ctx,
            format!("loading {}", self.loading_name),
            move || load_cutscene(&mgr, &e, bc),
        ));
    }

    /// Open a cutscene by file name (`mph_hum_arm_ext.cut`).
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn open_by_name(&mut self, ctx: &egui::Context, name: &str) {
        if let Some(list) = self.list.clone()
            && let Some(i) = list
                .iter()
                .find(|i| i.entry.entry().name_lower == name.to_ascii_lowercase())
        {
            self.start(ctx, i);
        }
    }

    fn seek(&mut self, t: f32) {
        let dur = self
            .cs
            .as_ref()
            .map(|c| c.cut.cutscene.total_duration)
            .unwrap_or(0.0);
        self.time = t.clamp(0.0, dur.max(0.0));
    }

    fn poll(&mut self, ctx: &egui::Context, cx: &mut ViewCtx<'_>) {
        if let Some(j) = &mut self.list_job
            && let Some(r) = j.poll()
        {
            self.list_job = None;
            match r {
                Ok(v) => self.list = Some(Arc::new(v)),
                Err(e) => cx.toasts.error(e),
            }
        }
        if let Some(j) = &mut self.load
            && let Some(r) = j.poll()
        {
            self.load = None;
            match r {
                Ok(cs) => {
                    self.free(cx.renderer.as_deref_mut());
                    for e in cs.errors.iter().take(5) {
                        cx.toasts.error(e.clone());
                    }
                    cx.toasts.info(format!(
                        "{}: {} objects, {} events, {} clip dictionaries",
                        cs.cut.name,
                        cs.objects.len(),
                        cs.cut.cutscene.events.len(),
                        cs.ycds_found
                    ));
                    self.time = 0.0;
                    self.playing = false;
                    self.framed = false;
                    self.cs = Some(cs);
                }
                Err(e) => cx.toasts.error(e),
            }
        }
        // finished variation jobs
        let mut done = Vec::new();
        for (i, (_, _, _, j)) in self.var_jobs.iter_mut().enumerate() {
            if let Some(r) = j.poll() {
                done.push((i, r));
            }
        }
        for (i, r) in done.into_iter().rev() {
            let (oi, comp, _, _) = self.var_jobs.remove(i);
            match r {
                Ok(mut p) => {
                    p.tag = format!("component:{comp}");
                    if let Some(cs) = self.cs.as_mut()
                        && let Some(so) = cs.objects.get_mut(oi)
                        && let ObjModel::Ped { parts, .. } = &mut so.model
                    {
                        if let Some(rd) = cx.renderer.as_deref_mut() {
                            for old in parts.iter_mut().filter(|x| x.tag == p.tag) {
                                old.free(rd);
                            }
                        }
                        parts.retain(|x| x.tag != p.tag);
                        parts.push(p);
                    }
                }
                Err(e) => log::warn!("{e}"),
            }
        }
        // playback
        let now = ctx.input(|i| i.time);
        let mut audio_dt = 0.0;
        if self.playing
            && let Some(cs) = &self.cs
        {
            let dt = self.last_update.map(|l| (now - l) as f32).unwrap_or(0.0);
            audio_dt = dt;
            let dur = cs.cut.cutscene.total_duration;
            self.time += dt;
            if self.time > dur {
                self.time = 0.0;
            }
            ctx.request_repaint();
        }
        self.last_update = Some(now);
        // scene state
        if let Some(cs) = self.cs.as_mut() {
            self.frame = replay(&cs.cut.cutscene, self.time);
            self.cam_pose = update_scene(cs, &self.frame, self.time);
            // ped variations
            let mut starts = Vec::new();
            for (oi, so) in cs.objects.iter().enumerate() {
                let ObjModel::Ped { assets, .. } = &so.model else {
                    continue;
                };
                for ((oid, comp), (dr, tx)) in &self.frame.variations {
                    if *oid != so.obj.object_id {
                        continue;
                    }
                    if so.applied.get(comp) == Some(&(*dr, *tx))
                        || self
                            .var_jobs
                            .iter()
                            .any(|(o, c, v, _)| *o == oi && c == comp && v == &(*dr, *tx))
                    {
                        continue;
                    }
                    starts.push((oi, *comp, (*dr, *tx), assets.clone()));
                }
            }
            for (oi, comp, v, assets) in starts {
                if let Some(so) = cs.objects.get_mut(oi) {
                    so.applied.insert(comp, v);
                }
                let Some(vi) = &assets.variation else {
                    continue;
                };
                let Some(cd) = vi.component_data(comp as usize) else {
                    continue;
                };
                let Some(d) = cd.drawables.get(v.0.max(0) as usize) else {
                    continue;
                };
                let dn = d.drawable_name(0);
                let tn = if d.tex_data.is_empty() {
                    String::new()
                } else {
                    d.texture_name(v.1.max(0) as usize)
                };
                let bc = self.ocx.supports_bc;
                self.var_jobs.push((
                    oi,
                    comp,
                    v,
                    Pending::spawn(ctx, "ped variation", move || {
                        load_component(&assets, &dn, &tn, bc)
                    }),
                ));
            }
        }
        self.sync_audio(audio_dt);
    }

    fn left_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.heading("Cutscenes");
        if self.list.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Listing cutscenes...");
            });
        }
        ui.text_edit_singleline(&mut self.filter);
        let mut clicked: Option<CutItem> = None;
        if let Some(list) = self.list.clone() {
            let f = self.filter.to_ascii_lowercase();
            let shown: Vec<&CutItem> = list
                .iter()
                .filter(|i| f.is_empty() || i.path.to_ascii_lowercase().contains(&f))
                .collect();
            egui::ScrollArea::vertical()
                .id_salt("cutlist")
                .auto_shrink([false, true])
                .max_height(200.0)
                .show_rows(ui, 18.0, shown.len(), |ui, range| {
                    for i in &shown[range] {
                        let cur = self.cs.as_ref().is_some_and(|c| c.path == i.path);
                        if ui
                            .selectable_label(cur, i.entry.name())
                            .on_hover_text(&i.path)
                            .clicked()
                        {
                            clicked = Some((*i).clone());
                        }
                    }
                });
            ui.label(format!("{} cutscenes ({} shown)", list.len(), shown.len()));
        }
        if let Some(i) = clicked {
            self.start(&ctx, &i);
        }
        if self.load.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Loading {}...", self.loading_name));
            });
        }
        ui.separator();
        let Some(cs) = &self.cs else { return };
        let cf = &cs.cut.cutscene;
        ui.label(format!(
            "{}: {:.2}s, {} objects, {} events, {} cuts, {}/{} ycd",
            cs.cut.name,
            cf.total_duration,
            cf.objects.len(),
            cf.events.len(),
            cf.camera_cut_list.len() + 1,
            cs.ycds_found,
            cs.maps.len()
        ));
        let mut seek = None;
        let mut sel = None;
        // the whole left panel scrolls (`panel_scroll` in `ui`), so no scroll area of its own
        ui.scope(|ui| {
            egui::CollapsingHeader::new(cs.cut.name.clone())
                .default_open(true)
                .show(ui, |ui| {
                    egui::CollapsingHeader::new("Objects")
                        .default_open(true)
                        .show(ui, |ui| {
                            for (i, so) in cs.objects.iter().enumerate() {
                                let on = self.frame.enabled.contains(&so.obj.object_id);
                                let mut t = egui::RichText::new(so.obj.label());
                                if so.error.is_some() {
                                    t = t.color(egui::Color32::LIGHT_RED);
                                } else if on {
                                    t = t.color(egui::Color32::LIGHT_GREEN);
                                }
                                let r = ui.selectable_label(self.selected_obj == Some(i), t);
                                if r.clicked() {
                                    sel = Some(i);
                                }
                                if let Some(e) = &so.error {
                                    r.on_hover_text(e);
                                } else if has_clip(cs, so, self.time) {
                                    r.on_hover_text("animated by the current cut");
                                }
                            }
                        });
                    egui::CollapsingHeader::new("Events").show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("evts")
                            .auto_shrink([false, true])
                            .max_height(300.0)
                            .show_rows(ui, 18.0, cf.events.len(), |ui, range| {
                                for e in &cf.events[range] {
                                    let extra = e
                                        .object_id
                                        .map(|o| format!(" obj {o}"))
                                        .unwrap_or_default();
                                    if ui
                                        .selectable_label(false, format!("{}{extra}", e.label()))
                                        .clicked()
                                    {
                                        seek = Some(e.time);
                                    }
                                }
                            });
                    });
                    egui::CollapsingHeader::new("Load Events").show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("levts")
                            .auto_shrink([false, true])
                            .max_height(200.0)
                            .show_rows(ui, 18.0, cf.load_events.len(), |ui, range| {
                                for e in &cf.load_events[range] {
                                    let extra = e
                                        .object_id
                                        .map(|o| format!(" obj {o}"))
                                        .unwrap_or_default();
                                    ui.label(format!("{}{extra}", e.label()));
                                }
                            });
                    });
                });
            if let Some(i) = self.selected_obj.and_then(|i| cs.objects.get(i)) {
                ui.separator();
                let o = &i.obj;
                ui.strong(o.label());
                ui.label(format!("type: {}", o.type_name));
                if !o.streaming_name_text.is_empty() {
                    ui.label(format!("streaming name: {}", o.model_name()));
                }
                ui.label(format!("anim hash: {:#010x}", i.anim_hash));
                ui.label(format!(
                    "pos {:.2} {:.2} {:.2}",
                    i.position.x, i.position.y, i.position.z
                ));
                if let Some(e) = &i.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, e);
                }
                match cs.audio.get(&o.object_id) {
                    Some(Ok(a)) => {
                        ui.label(format!(
                            "sound {}: {} waves, {:.1}s, offset {:.2}s",
                            a.sound,
                            a.streams,
                            a.duration(),
                            a.offset
                        ));
                    }
                    Some(Err(e)) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, e);
                    }
                    None => {}
                }
            }
        });
        if let Some(t) = seek {
            self.seek(t);
        }
        if let Some(i) = sel {
            self.selected_obj = Some(i);
        }
    }

    fn timeline(&mut self, ui: &mut egui::Ui) {
        let Some(cs) = &self.cs else {
            ui.label("Select a cutscene.");
            return;
        };
        let cf = &cs.cut.cutscene;
        let dur = cf.total_duration.max(0.001);
        let mut audio_stop = false;
        super::toolbar_scroll(ui, "cut_timeline_toolbar", |ui| {
            ui.horizontal(|ui| {
                // `PlayStopButton`: stops playback and audio but keeps the current time
                if ui
                    .button(if self.playing { "Stop" } else { "Play" })
                    .clicked()
                {
                    self.playing = !self.playing;
                    self.last_update = None;
                }
                ui.label(format!("{:.2} / {:.2}", self.time, dur));
                ui.checkbox(&mut self.animate_camera, "Animate camera");
                ui.checkbox(&mut self.subtitles, "Subtitles");
                {
                    if ui.checkbox(&mut self.audio_on, "Audio").changed() && !self.audio_on {
                        audio_stop = true;
                    }
                    if ui
                        .add(
                            egui::Slider::new(&mut self.volume, 0.0..=1.0)
                                .show_value(false)
                                .text("Volume"),
                        )
                        .changed()
                        && self.audio_run.is_some()
                    {
                        engine().set_volume(self.volume);
                    }
                }
                // not a CodeWalker control: hides the model objects
                ui.checkbox(&mut self.show_objects, "Models");
            })
        });

        let mut t = self.time;
        ui.spacing_mut().slider_width = (ui.available_width() - 70.0).max(40.0);
        if ui
            .add(egui::Slider::new(&mut t, 0.0..=dur).show_value(false))
            .changed()
        {
            self.time = t;
        }
        // event strip
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 38.0),
            egui::Sense::click_and_drag(),
        );
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 2.0, egui::Color32::from_gray(28));
        let x_of = |t: f32| rect.left() + rect.width() * (t / dur).clamp(0.0, 1.0);
        for &c in &cf.camera_cut_list {
            p.line_segment(
                [
                    egui::pos2(x_of(c), rect.top()),
                    egui::pos2(x_of(c), rect.bottom()),
                ],
                egui::Stroke::new(1.5, egui::Color32::from_rgb(220, 160, 40)),
            );
        }
        for e in &cf.events {
            let col = match e.event_id {
                43 => egui::Color32::from_rgb(220, 160, 40),
                30 => egui::Color32::LIGHT_BLUE,
                34 => egui::Color32::LIGHT_GREEN,
                6 | 7 => egui::Color32::from_rgb(200, 100, 200),
                _ => egui::Color32::from_gray(110),
            };
            let x = x_of(e.time);
            p.line_segment(
                [
                    egui::pos2(x, rect.bottom() - 10.0),
                    egui::pos2(x, rect.bottom()),
                ],
                egui::Stroke::new(1.0, col),
            );
        }
        let px = x_of(self.time);
        p.line_segment(
            [egui::pos2(px, rect.top()), egui::pos2(px, rect.bottom())],
            egui::Stroke::new(2.0, egui::Color32::WHITE),
        );
        if (resp.clicked() || resp.dragged())
            && let Some(pos) = resp.interact_pointer_pos()
        {
            self.seek(((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0) * dur);
        }
        resp.on_hover_text("Camera cuts (orange) and events");
        if audio_stop {
            self.stop_audio();
        }
    }
}

impl Viewer for CutsceneViewer {
    fn title(&self) -> String {
        match &self.cs {
            Some(_) => "Cutscene Viewer".into(),
            None => "Cutscene Viewer".into(),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ViewCtx<'_>) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx, cx);
        egui::Panel::left("cut_left")
            .resizable(true)
            .default_size(300.0)
            .size_range(140.0..=800.0)
            .show(ui, |ui| {
                super::panel_scroll(ui, "cut_left_scroll", |ui| self.left_panel(ui))
            });
        egui::Panel::bottom("cut_timeline")
            .resizable(false)
            .show(ui, |ui| self.timeline(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let Some(renderer) = cx.renderer.as_deref_mut() else {
                ui.label("3D rendering is not available (no wgpu device).");
                return;
            };
            if self.ocx.manager.is_none() {
                ui.label("No game loaded: load a game folder to browse cutscenes.");
                return;
            }
            self.scene.clear();
            let mut bounds = Aabb::EMPTY;
            if let Some(cs) = self.cs.as_mut()
                && self.show_objects
            {
                add_objects(
                    renderer,
                    cs,
                    &self.frame.enabled,
                    &mut self.scene,
                    &mut bounds,
                );
                // camera marker
                if let Some((p, r)) = self.cam_pose
                    && !self.animate_camera
                {
                    let f = r * Vec3::Z;
                    self.scene.add_line(p, p + f * 0.8, [80, 160, 255, 255]);
                    self.scene
                        .add_line(p, p + (r * Vec3::Y) * 0.3, [80, 255, 160, 255]);
                }
            }
            if !self.framed && bounds.is_valid() {
                self.framed = true;
                frame(&mut self.viewport, &bounds);
            }
            if self.animate_camera
                && let Some((p, r)) = self.cam_pose
            {
                let f = (r * Vec3::Z).normalize_or_zero();
                if f != Vec3::ZERO {
                    let yaw = (-f.x).atan2(f.y);
                    let pitch = f.z.clamp(-1.0, 1.0).asin();
                    let mut cam = Camera::fly(p, yaw, pitch);
                    cam.set_mode(CameraMode::Fly);
                    cam.near = self.frame.clip.0;
                    cam.far = self.frame.clip.1.min(20000.0);
                    self.viewport.camera = cam;
                }
            }
            let out = self.viewport.show(ui, renderer, &self.scene);
            if self.subtitles
                && let Some((t, _)) = &self.frame.subtitle
            {
                let r = out.rect;
                let galley = ui.painter().layout(
                    t.clone(),
                    egui::FontId::proportional(18.0),
                    egui::Color32::WHITE,
                    r.width() * 0.8,
                );
                let pos = egui::pos2(
                    r.center().x - galley.size().x / 2.0,
                    r.bottom() - 40.0 - galley.size().y,
                );
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(pos, galley.size()).expand(4.0),
                    4.0,
                    egui::Color32::from_black_alpha(160),
                );
                ui.painter().galley(pos, galley, egui::Color32::WHITE);
            }
        });
    }

    fn on_close(&mut self, renderer: Option<&mut Renderer>) {
        self.free(renderer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<rage__cutfCutsceneFile2>
 <fTotalDuration value="10" />
 <vOffset x="10" y="20" z="30" />
 <fRotation value="0" />
 <pCutsceneObjects>
  <Item type="rage__cutfPedModelObject"><iObjectId value="4" /></Item>
  <Item type="rage__cutfCameraObject"><iObjectId value="5" /></Item>
 </pCutsceneObjects>
 <pCutsceneLoadEventList>
  <Item type="rage__cutfObjectIdEvent"><fTime value="0" /><iEventId value="0" /><iEventArgsIndex value="0" /><iObjectId value="0" /></Item>
  <Item type="rage__cutfObjectIdEvent"><fTime value="0" /><iEventId value="6" /><iEventArgsIndex value="1" /><iObjectId value="0" /></Item>
 </pCutsceneLoadEventList>
 <pCutsceneEventList>
  <Item type="rage__cutfObjectIdEvent"><fTime value="2" /><iEventId value="43" /><iEventArgsIndex value="2" /><iObjectId value="5" /></Item>
  <Item type="rage__cutfEvent"><fTime value="5" /><iEventId value="30" /><iEventArgsIndex value="3" /></Item>
  <Item type="rage__cutfEvent"><fTime value="6" /><iEventId value="7" /><iEventArgsIndex value="1" /></Item>
 </pCutsceneEventList>
 <pCutsceneEventArgsList>
  <Item type="rage__cutfLoadSceneEventArgs"><vOffset x="1" y="2" z="3" /><fRotation value="90" /></Item>
  <Item type="rage__cutfObjectIdListEventArgs"><iObjectIdList>4</iObjectIdList></Item>
  <Item type="rage__cutfCameraCutEventArgs"><vPosition x="0" y="0" z="1" /><vRotationQuaternion x="0" y="0" z="0" w="1" /><fFarDrawDistance value="50" /></Item>
  <Item type="rage__cutfSubtitleEventArgs"><cName>HELLO~n~THERE</cName><fSubtitleDuration value="2" /></Item>
 </pCutsceneEventArgsList>
 <cameraCutList>2 8</cameraCutList>
</rage__cutfCutsceneFile2>"#;

    #[test]
    fn replays_events() {
        let cf = CutsceneFile2::from_xml(XML).unwrap();
        let s0 = replay(&cf, 0.0);
        assert!(s0.enabled.contains(&4));
        assert_eq!(s0.position, Vec3::new(1.0, 2.0, 3.0));
        assert!((s0.rotation * Vec3::X - Vec3::Y).length() < 1e-4);
        assert!(s0.camera.is_none());
        let s3 = replay(&cf, 3.0);
        let (id, pos, _) = s3.camera.unwrap();
        assert_eq!(id, 5);
        assert!((pos - Vec3::new(1.0, 2.0, 3.0)).length() < 1.5 + 1e-3);
        assert_eq!(s3.clip.1, 1000.0);
        assert!(s3.subtitle.is_none());
        let s5 = replay(&cf, 5.5);
        assert_eq!(s5.subtitle.as_ref().unwrap().0, "HELLO\nTHERE");
        let s7 = replay(&cf, 7.0);
        assert!(!s7.enabled.contains(&4));
        assert_eq!(cw_formats::cut::event_type_name(43), "CameraCut");
    }

    // ---- real data -------------------------------------------------------------------------

    use cw_render::wgpu;

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        use std::task::{Context, Poll, Waker};
        let mut f = Box::pin(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }

    fn headless() -> Option<Renderer> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = cw_render::test_adapter(&instance)?;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: cw_render::optional_features() & adapter.features(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .ok()?;
        Some(Renderer::from_device(device, queue))
    }

    fn manager() -> Option<RpfManager> {
        let game = std::env::var("GTA_FOLDER")
            .unwrap_or_else(|_| r"C:\Program Files\Epic Games\GTAV".to_string());
        if !std::path::Path::new(&game).is_dir() {
            return None;
        }
        let cache = std::path::PathBuf::from(std::env::var("APPDATA").ok()?)
            .join("codewalker-rs")
            .join("keys.bin");
        let keys =
            cw_crypto::GtaKeys::load_for_game(std::path::Path::new(&game), false, Some(&cache))
                .ok()?;
        let opts = cw_rpf::RpfManagerOptions {
            keys: Some(keys),
            key_cache: Some(cache),
            ..Default::default()
        };
        RpfManager::init(&game, &opts).ok()
    }

    /// Real cutscenes: the audio objects find their `dat54` streaming sound and mix into a
    /// stereo soundtrack; light and particle objects / events are present in the files (CodeWalker
    /// does not act on them). `LoadAudio` events pick the audio object of a frame.
    #[test]
    #[ignore = "needs the game"]
    fn real_cutscene_audio_lights_particles() {
        use cw_formats::cut::CutObjectKind as K;
        let Some(mgr) = manager() else {
            eprintln!("no game; skipping");
            return;
        };
        let t0 = std::time::Instant::now();
        let db = AudioDb::load(&mgr);
        eprintln!(
            "audio db: {} sounds in {:?}",
            db.sound_count(),
            t0.elapsed()
        );
        assert!(db.sound_count() > 10_000);
        let (mut cuts, mut audio_objs, mut found, mut picked) = (0, 0, 0, 0);
        let (mut lights, mut ptfx, mut light_events, mut ptfx_events) = (0, 0, 0, 0);
        let mut mixed: Vec<(String, CutAudio)> = Vec::new();
        for e in mgr.iter_entries() {
            if !e.entry().name_lower.ends_with(".cut") || e.entry().is_directory() {
                continue;
            }
            let Ok(xml) = super::super::gamedata::entry_xml(&e) else {
                continue;
            };
            let Ok(cut) = CutFile::from_xml(e.name(), &xml) else {
                continue;
            };
            cuts += 1;
            let cf = &cut.cutscene;
            lights += cf
                .objects
                .iter()
                .filter(|o| matches!(o.kind, K::Light | K::AnimatedLight))
                .count();
            ptfx += cf
                .objects
                .iter()
                .filter(|o| matches!(o.kind, K::ParticleEffect | K::AnimatedParticleEffect))
                .count();
            for ev in cf.load_events.iter().chain(cf.events.iter()) {
                match ev.event_id {
                    74 | 75 => light_events += 1,
                    8 | 24 | 25 => ptfx_events += 1,
                    _ => {}
                }
            }
            let audio_ids: Vec<&CutObject> =
                cf.objects.iter().filter(|o| o.kind == K::Audio).collect();
            audio_objs += audio_ids.len();
            // the last LoadAudio event of the whole cutscene names one of the audio objects
            if let Some(id) = replay(cf, cf.total_duration).audio {
                assert!(
                    audio_ids.iter().any(|o| o.object_id == id),
                    "{}: LoadAudio object {id} is an audio object",
                    e.name()
                );
                picked += 1;
            }
            for o in audio_ids {
                if db.find_sound(&o.name_text).is_some() {
                    found += 1;
                    if mixed.len() < 3 && !mixed.iter().any(|(n, _)| *n == o.name_text) {
                        match db.load_audio(&o.name_text, o.offset) {
                            Ok(a) => mixed.push((o.name_text.clone(), a)),
                            Err(err) => eprintln!("{}: {err}", e.name()),
                        }
                    }
                }
            }
        }
        eprintln!(
            "{cuts} cutscenes: {audio_objs} audio objects ({found} with a sound, {picked} cutscenes pick one by LoadAudio), \
             {lights} light objects, {light_events} light events, {ptfx} particle objects, {ptfx_events} particle events"
        );
        for (n, a) in &mixed {
            eprintln!(
                "{n}: sound {} {} waves {:.1}s offset {}",
                a.sound,
                a.streams,
                a.duration(),
                a.offset
            );
            assert!(a.streams >= 1 && a.clip.channels == 2 && a.duration() > 1.0);
            assert!(
                a.clip.samples.iter().any(|s| s.abs() > 0.01),
                "{n} is not silent"
            );
        }
        assert!(
            cuts > 100 && audio_objs > 50 && found > 20,
            "audio objects find their sounds"
        );
        assert!(!mixed.is_empty(), "a soundtrack is mixed");
        assert!(picked > 0);
        assert!(
            lights > 0 && ptfx > 0,
            "light and particle objects exist in the files"
        );
    }

    /// Real cutscenes: props / vehicles with a skeleton and a clip get animated bone poses that
    /// change over time; frames are rendered on the GPU. PNGs go to `$CUT_PNG_DIR` when set.
    #[test]
    #[ignore = "needs the game and a GPU"]
    fn real_cutscene_props_and_vehicles_animate() {
        let (Some(mgr), Some(mut r)) = (manager(), headless()) else {
            eprintln!("no game or no GPU; skipping");
            return;
        };
        let bc = r.supports_bc();
        let only = std::env::var("CUT_NAME").ok();
        let mut tried = 0;
        let mut best: Option<String> = None;
        for e in mgr.iter_entries() {
            let n = e.name().to_ascii_lowercase();
            if !n.ends_with(".cut") {
                continue;
            }
            if let Some(o) = &only
                && !n.starts_with(o.as_str())
            {
                continue;
            }
            tried += 1;
            if tried > 80 {
                break;
            }
            let Ok(mut cs) = load_cutscene(&mgr, &e, bc) else {
                continue;
            };
            let animated: Vec<usize> = cs
                .objects
                .iter()
                .enumerate()
                .filter(|(_, o)| {
                    matches!(o.model, ObjModel::Parts(_))
                        && o.part_poses.iter().any(|p| p.is_some())
                })
                .map(|(i, _)| i)
                .collect();
            if animated.is_empty() || cs.ycds_found == 0 {
                continue;
            }
            let dur = cs.cut.cutscene.total_duration;
            let mut moved = 0;
            let mut root_moved = 0;
            let mut prev: HashMap<usize, (Vec<Mat4>, Vec3)> = HashMap::new();
            for step in 0..40 {
                let t = dur * step as f32 / 40.0;
                let fs = replay(&cs.cut.cutscene, t);
                update_scene(&mut cs, &fs, t);
                for &i in &animated {
                    let so = &cs.objects[i];
                    if !fs.enabled.contains(&so.obj.object_id) {
                        continue;
                    }
                    let skin: Vec<Mat4> = so
                        .part_poses
                        .iter()
                        .flatten()
                        .flat_map(|p| p.skin().to_vec())
                        .collect();
                    if let Some((ps, pp)) = prev.get(&i) {
                        if ps.len() == skin.len()
                            && ps.iter().zip(&skin).any(|(a, b)| !a.abs_diff_eq(*b, 1e-4))
                        {
                            moved += 1;
                        }
                        if (*pp - so.position).length() > 1e-3 {
                            root_moved += 1;
                        }
                    }
                    prev.insert(i, (skin, so.position));
                }
            }
            println!(
                "{}: {} skeleton props/vehicles, bone pose changes {moved}, root changes {root_moved}",
                e.name(),
                animated.len()
            );
            if moved > 0 {
                best = Some(e.name().to_string());
                // render a few frames
                let (w, h) = (480u32, 360u32);
                let target = r.create_target(w, h);
                let mut vp = Viewport3d::orbit();
                let mut frames = Vec::new();
                for step in 0..3 {
                    let t = dur * (0.2 + 0.25 * step as f32);
                    let fs = replay(&cs.cut.cutscene, t);
                    update_scene(&mut cs, &fs, t);
                    let mut scene = Scene::default();
                    let mut b = Aabb::EMPTY;
                    add_objects(&mut r, &mut cs, &fs.enabled, &mut scene, &mut b);
                    if b.is_valid() && step == 0 {
                        vp.camera.frame_aabb(&b);
                    }
                    r.render(&target, &vp.camera, &scene, &vp.options);
                    frames.push(r.read_pixels(&target));
                }
                if let Ok(dir) = std::env::var("CUT_PNG_DIR") {
                    let mut img = image::RgbaImage::new(w * 3, h);
                    for (i, f) in frames.iter().enumerate() {
                        let fi = image::RgbaImage::from_raw(w, h, f.clone()).unwrap();
                        image::imageops::replace(&mut img, &fi, (i as u32 * w) as i64, 0);
                    }
                    let _ =
                        img.save(std::path::Path::new(&dir).join(format!("cut_{}.png", e.name())));
                }
                break;
            }
        }
        println!("tried {tried}, best {best:?}");
        assert!(
            best.is_some(),
            "some cutscene animates a prop or vehicle skeleton"
        );
    }
}
