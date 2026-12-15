//! Cutscene files (`.cut`): port of CodeWalker's `CutFile` / `CutsceneFile2`.
//!
//! The binary `.cut` is a PSO file. Convert it to CodeWalker style XML first
//! (`cw_meta::pso_to_xml`, or [`CutFile::from_pso_bytes`] in the app crate) and parse the XML with
//! [`CutsceneFile2::from_xml`]. Objects, events and event arguments are represented by flat
//! structs with a `kind` enum instead of one class per PSO type; fields that do not apply to a
//! kind keep their default value.

use std::collections::HashMap;

use cw_core::{Error, JenkIndex, Result};
use glam::{Quat, Vec3};
use roxmltree::Node;

use crate::vehicles_util::{
    child, child_attr, child_bool, child_f32, child_int, child_text, name_hash, parse_doc,
};

/// Kind of a cutscene object (`rage__cutf*Object`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CutObjectKind {
    /// `cutfAssetManagerObject`.
    AssetManager,
    /// `cutfAnimationManagerObject`.
    AnimationManager,
    /// `cutfCameraObject`.
    Camera,
    /// `cutfPedModelObject`.
    PedModel,
    /// `cutfPropModelObject`.
    PropModel,
    /// `cutfBlockingBoundsObject`.
    BlockingBounds,
    /// `cutfAudioObject`.
    Audio,
    /// `cutfHiddenModelObject`.
    HiddenModel,
    /// `cutfOverlayObject`.
    Overlay,
    /// `cutfSubtitleObject`.
    Subtitle,
    /// `cutfLightObject`.
    Light,
    /// `cutfAnimatedLightObject`.
    AnimatedLight,
    /// `cutfVehicleModelObject`.
    VehicleModel,
    /// `cutfWeaponModelObject`.
    WeaponModel,
    /// `cutfRayfireObject`.
    Rayfire,
    /// `cutfParticleEffectObject`.
    ParticleEffect,
    /// `cutfAnimatedParticleEffectObject`.
    AnimatedParticleEffect,
    /// `cutfDecalObject`.
    Decal,
    /// `cutfScreenFadeObject`.
    ScreenFade,
    /// `cutfFixupModelObject`.
    FixupModel,
    /// Unknown type.
    #[default]
    Unknown,
}

impl CutObjectKind {
    /// Kind of a PSO type name (`ConstructObject`).
    pub fn from_type(t: &str) -> Self {
        use CutObjectKind::*;
        match t {
            "rage__cutfAssetManagerObject" => AssetManager,
            "rage__cutfAnimationManagerObject" => AnimationManager,
            "rage__cutfCameraObject" => Camera,
            "rage__cutfPedModelObject" => PedModel,
            "rage__cutfPropModelObject" => PropModel,
            "rage__cutfBlockingBoundsObject" => BlockingBounds,
            "rage__cutfAudioObject" => Audio,
            "rage__cutfHiddenModelObject" => HiddenModel,
            "rage__cutfOverlayObject" => Overlay,
            "rage__cutfSubtitleObject" => Subtitle,
            "rage__cutfLightObject" => Light,
            "rage__cutfAnimatedLightObject" => AnimatedLight,
            "rage__cutfVehicleModelObject" => VehicleModel,
            "rage__cutfWeaponModelObject" => WeaponModel,
            "rage__cutfRayfireObject" => Rayfire,
            "rage__cutfParticleEffectObject" => ParticleEffect,
            "rage__cutfAnimatedParticleEffectObject" => AnimatedParticleEffect,
            "rage__cutfDecalObject" => Decal,
            "rage__cutfScreenFadeObject" => ScreenFade,
            "rage__cutfFixupModelObject" => FixupModel,
            _ => Unknown,
        }
    }

    /// Short label (`PedModel`, ...).
    pub fn label(self) -> &'static str {
        use CutObjectKind::*;
        match self {
            AssetManager => "AssetManager",
            AnimationManager => "AnimationManager",
            Camera => "Camera",
            PedModel => "PedModel",
            PropModel => "PropModel",
            BlockingBounds => "BlockingBounds",
            Audio => "Audio",
            HiddenModel => "HiddenModel",
            Overlay => "Overlay",
            Subtitle => "Subtitle",
            Light => "Light",
            AnimatedLight => "AnimatedLight",
            VehicleModel => "VehicleModel",
            WeaponModel => "WeaponModel",
            Rayfire => "Rayfire",
            ParticleEffect => "ParticleEffect",
            AnimatedParticleEffect => "AnimatedParticleEffect",
            Decal => "Decal",
            ScreenFade => "ScreenFade",
            FixupModel => "FixupModel",
            Unknown => "Unknown",
        }
    }
}

/// A cutscene object (`CutObject` and its subclasses).
#[derive(Clone, Debug, Default)]
pub struct CutObject {
    /// PSO type name (`rage__cutfPedModelObject`).
    pub type_name: String,
    /// Kind.
    pub kind: CutObjectKind,
    /// `iObjectId`.
    pub object_id: i32,
    /// `cName` (hash; names are hashed lowercase, `hash_XXXXXXXX` literals are kept).
    pub name: u32,
    /// `cName` as it appears in the file.
    pub name_text: String,
    /// `StreamingName` hash (peds, props, vehicles, weapons, effects).
    pub streaming_name: u32,
    /// `StreamingName` as text.
    pub streaming_name_text: String,
    /// `AnimStreamingBase`.
    pub anim_streaming_base: u32,
    /// `cHandle`.
    pub handle: u32,
    /// `typeFile`.
    pub type_file: u32,
    /// `vPosition` / `vStartPosition`.
    pub position: Vec3,
    /// `fRadius`.
    pub radius: f32,
    /// `fHeight` (blocking bounds).
    pub height: f32,
    /// `vCorners` (blocking bounds).
    pub corners: Vec<Vec3>,
    /// `fOffset` (audio).
    pub offset: f32,
    /// `fNearDrawDistance` (camera).
    pub near_draw_distance: f32,
    /// `fFarDrawDistance` (camera).
    pub far_draw_distance: f32,
    /// `cRemoveBoneNameList` (vehicles).
    pub remove_bone_names: Vec<String>,
    /// `bCanApplyRealDamage` (vehicles).
    pub can_apply_real_damage: bool,
    /// `GenericWeaponType` (weapons).
    pub generic_weapon_type: u32,
    /// Light parameters (lights and animated lights).
    pub light: Option<CutLight>,
    /// `iOverlayType`.
    pub overlay_type: u32,
    /// `cRenderTargetName`.
    pub render_target_name: String,
    /// `athFxListHash`.
    pub fx_list: u32,
}

impl CutObject {
    /// `ToString()`: `id: Kind: name`.
    pub fn label(&self) -> String {
        let n = if !self.name_text.is_empty() {
            JenkIndex::global().name_or_hex(self.name)
        } else {
            String::new()
        };
        if n.is_empty() {
            format!("{}: {}", self.object_id, self.kind.label())
        } else {
            format!("{}: {}: {}", self.object_id, self.kind.label(), n)
        }
    }

    /// Name used for model lookups (the streaming name, falling back to `cName`).
    pub fn model_name(&self) -> String {
        let t = &self.streaming_name_text;
        if !t.is_empty() && !t.starts_with("hash_") {
            t.clone()
        } else {
            JenkIndex::global().name_or_hex(self.streaming_name)
        }
    }
}

/// Light parameters of `CutLightObject` / `CutAnimatedLightObject`.
#[derive(Clone, Debug, Default)]
pub struct CutLight {
    /// Direction.
    pub direction: Vec3,
    /// Colour.
    pub colour: Vec3,
    /// Position.
    pub position: Vec3,
    /// Intensity.
    pub intensity: f32,
    /// Fall off.
    pub fall_off: f32,
    /// Cone angle.
    pub cone_angle: f32,
    /// Inner cone angle.
    pub inner_cone_angle: f32,
    /// Light type.
    pub light_type: i32,
    /// Light flags.
    pub flags: u32,
    /// Hour flags.
    pub hour_flags: u32,
    /// Static light.
    pub is_static: bool,
}

/// Cutscene event types (`CutEventType`).
pub fn event_type_name(id: i32) -> String {
    let n = match id {
        0 => "LoadScene",
        2 => "LoadAnimation",
        4 => "LoadAudio",
        6 => "LoadModels",
        7 => "UnloadModels",
        8 => "LoadParticles",
        10 => "LoadOverlays",
        12 => "LoadGxt2",
        14 => "EnableHideObject",
        15 => "DisableHideObject",
        16 => "EnableFixupModel",
        18 => "EnableBlockBounds",
        19 => "DisableBlockBounds",
        20 => "EnableScreenFade",
        21 => "DisableScreenFade",
        22 => "EnableAnimation",
        23 => "DisableAnimation",
        24 => "EnableParticleEffect",
        25 => "DisableParticleEffect",
        26 => "EnableOverlay",
        27 => "DisableOverlay",
        28 => "EnableAudio",
        29 => "DisableAudio",
        30 => "Subtitle",
        34 => "PedVariation",
        43 => "CameraCut",
        46 => "LoadRayfireDes",
        47 => "UnloadRayfireDes",
        48 => "EnableCamera",
        49 => "CameraUnk1",
        50 => "CameraUnk2",
        51 => "DisableCamera",
        52 => "DecalUnk1",
        53 => "DecalUnk2",
        54 => "CameraShadowCascade",
        55 => "CameraUnk3",
        59 => "CameraUnk4",
        63 => "CameraUnk5",
        64 => "CameraUnk6",
        73 => "PropUnk1",
        74 => "EnableLight",
        75 => "DisableLight",
        76 => "CameraUnk7",
        77 => "Unk1",
        78 => "Unk2",
        79 => "CameraUnk8",
        258 => "VehicleUnk1",
        262 => "PedUnk1",
        _ => return id.to_string(),
    };
    n.to_string()
}

/// A cutscene event (`CutEvent` / `CutObjectIdEvent`).
#[derive(Clone, Debug, Default)]
pub struct CutEvent {
    /// PSO type name.
    pub type_name: String,
    /// `fTime`.
    pub time: f32,
    /// `iEventId` (see [`event_type_name`]).
    pub event_id: i32,
    /// `iEventArgsIndex`.
    pub args_index: i32,
    /// `StickyId`.
    pub sticky_id: u32,
    /// `IsChild`.
    pub is_child: bool,
    /// `iObjectId` of object id events.
    pub object_id: Option<i32>,
}

impl CutEvent {
    /// `ToString()`: `time : EventType`.
    pub fn label(&self) -> String {
        format!("{:.2} : {}", self.time, event_type_name(self.event_id))
    }
}

/// Event arguments (all `CutEventArgs` subclasses in one struct).
#[derive(Clone, Debug, Default)]
pub struct CutEventArgs {
    /// PSO type name (`rage__cutfLoadSceneEventArgs`...).
    pub type_name: String,
    /// `cName` hash (name event args).
    pub name: u32,
    /// `cName` text.
    pub name_text: String,
    /// `iObjectId`.
    pub object_id: Option<i32>,
    /// `iObjectIdList`.
    pub object_ids: Vec<i32>,
    /// `fValue`.
    pub float_value: f32,
    /// `bValue`.
    pub bool_value: bool,
    /// `vOffset` (load scene).
    pub offset: Vec3,
    /// Rotation (`fRotation` of load scene).
    pub rotation: f32,
    /// `fPitch`.
    pub pitch: f32,
    /// `fRoll`.
    pub roll: f32,
    /// `vPosition` (camera cut, decal, cascade shadow).
    pub position: Vec3,
    /// `vRotationQuaternion` (camera cut).
    pub rotation_quat: Quat,
    /// `fNearDrawDistance`.
    pub near_draw_distance: f32,
    /// `fFarDrawDistance`.
    pub far_draw_distance: f32,
    /// `iComponent` (ped variation).
    pub component: i32,
    /// `iDrawable`.
    pub drawable: i32,
    /// `iTexture`.
    pub texture: i32,
    /// Vehicle variation: main body colour.
    pub main_body_colour: i32,
    /// Second body colour.
    pub second_body_colour: i32,
    /// Specular colour.
    pub specular_colour: i32,
    /// Wheel trim colour.
    pub wheel_trim_colour: i32,
    /// `iLivery`.
    pub livery: i32,
    /// `iLivery2`.
    pub livery2: i32,
    /// `fDirtLevel`.
    pub dirt_level: f32,
    /// `pExtraBoneIds`.
    pub extra_bone_ids: Vec<i32>,
    /// Subtitle language id.
    pub language_id: i32,
    /// Subtitle duration.
    pub subtitle_duration: f32,
    /// `color` (screen fade).
    pub colour: u32,
}

/// `SConcatData`.
#[derive(Clone, Debug, Default)]
pub struct CutConcatData {
    /// Scene name hash.
    pub scene_name: u32,
    /// Offset.
    pub offset: Vec3,
    /// Start time.
    pub start_time: f32,
    /// Rotation.
    pub rotation: f32,
    /// Pitch.
    pub pitch: f32,
    /// Roll.
    pub roll: f32,
    /// First frame.
    pub range_start: i32,
    /// Last frame.
    pub range_end: i32,
    /// Valid for playback.
    pub valid_for_playback: bool,
}

/// `rage__cutfCutsceneFile2`.
#[derive(Clone, Debug, Default)]
pub struct CutsceneFile2 {
    /// `fTotalDuration` in seconds.
    pub total_duration: f32,
    /// `cFaceDir`.
    pub face_dir: String,
    /// `iCutsceneFlags`.
    pub cutscene_flags: Vec<u32>,
    /// `vOffset`.
    pub offset: Vec3,
    /// `fRotation` (radians around Z).
    pub rotation: f32,
    /// `vTriggerOffset`.
    pub trigger_offset: Vec3,
    /// `pCutsceneObjects`.
    pub objects: Vec<CutObject>,
    /// `pCutsceneLoadEventList`.
    pub load_events: Vec<CutEvent>,
    /// `pCutsceneEventList`.
    pub events: Vec<CutEvent>,
    /// `pCutsceneEventArgsList`.
    pub event_args: Vec<CutEventArgs>,
    /// `iRangeStart`.
    pub range_start: i32,
    /// `iRangeEnd`.
    pub range_end: i32,
    /// `iAltRangeEnd`.
    pub alt_range_end: i32,
    /// `fFadeOutCutsceneDuration`.
    pub fade_out_cutscene_duration: f32,
    /// `fFadeInGameDuration`.
    pub fade_in_game_duration: f32,
    /// `fadeInColor`.
    pub fade_in_colour: u32,
    /// `fFadeOutGameDuration`.
    pub fade_out_game_duration: f32,
    /// `fFadeInCutsceneDuration`.
    pub fade_in_cutscene_duration: f32,
    /// `fadeOutColor`.
    pub fade_out_colour: u32,
    /// `DayCoCHours`.
    pub day_coc_hours: u32,
    /// `cameraCutList`: start times of the camera cuts (the `.ycd` for cut `i` is `name-i`).
    pub camera_cut_list: Vec<f32>,
    /// `sectionSplitList`.
    pub section_split_list: Vec<f32>,
    /// `concatDataList`.
    pub concat_data: Vec<CutConcatData>,
    /// `ObjectsDict`: object id -> index into [`Self::objects`].
    pub objects_dict: HashMap<i32, usize>,
}

fn u(n: Node<'_, '_>, name: &str) -> u32 {
    child_int(n, name) as u32
}

fn raw_numbers<T: std::str::FromStr>(n: Node<'_, '_>, name: &str) -> Vec<T> {
    child_text(n, name)
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect()
}

fn name_of(n: Node<'_, '_>, name: &str) -> (u32, String) {
    let t = child_text(n, name);
    (name_hash(&t), t)
}

fn vec3(n: Node<'_, '_>, name: &str) -> Vec3 {
    crate::vehicles_util::child_vec3(n, name)
}

fn parse_light(n: Node<'_, '_>) -> CutLight {
    CutLight {
        direction: vec3(n, "vDirection"),
        colour: vec3(n, "vColour"),
        position: vec3(n, "vPosition"),
        intensity: child_f32(n, "fIntensity"),
        fall_off: child_f32(n, "fFallOff"),
        cone_angle: child_f32(n, "fConeAngle"),
        inner_cone_angle: child_f32(n, "fInnerConeAngle"),
        light_type: child_int(n, "iLightType") as i32,
        flags: u(n, "uLightFlags"),
        hour_flags: u(n, "uHourFlags"),
        is_static: child_bool(n, "bStatic"),
    }
}

fn parse_object(n: Node<'_, '_>) -> CutObject {
    let type_name = n.attribute("type").unwrap_or("").to_string();
    let kind = CutObjectKind::from_type(&type_name);
    let (name, name_text) = name_of(n, "cName");
    let (streaming_name, streaming_name_text) = name_of(n, "StreamingName");
    let mut o = CutObject {
        type_name,
        kind,
        object_id: child_int(n, "iObjectId") as i32,
        name,
        name_text,
        streaming_name,
        streaming_name_text,
        anim_streaming_base: u(n, "AnimStreamingBase"),
        handle: name_hash(&child_text(n, "cHandle")),
        type_file: name_hash(&child_text(n, "typeFile")),
        offset: child_f32(n, "fOffset"),
        ..Default::default()
    };
    use CutObjectKind::*;
    match kind {
        Camera => {
            o.near_draw_distance = child_f32(n, "fNearDrawDistance");
            o.far_draw_distance = child_f32(n, "fFarDrawDistance");
        }
        BlockingBounds => {
            let f: Vec<f32> = raw_numbers(n, "vCorners");
            o.corners = f
                .as_chunks::<3>()
                .0
                .iter()
                .map(|c| Vec3::new(c[0], c[1], c[2]))
                .collect();
            o.height = child_f32(n, "fHeight");
        }
        HiddenModel | FixupModel => {
            o.position = vec3(n, "vPosition");
            o.radius = child_f32(n, "fRadius");
        }
        Overlay => {
            o.render_target_name = child_text(n, "cRenderTargetName");
            o.overlay_type = u(n, "iOverlayType");
        }
        Light | AnimatedLight => {
            let l = parse_light(n);
            o.position = l.position;
            o.light = Some(l);
        }
        VehicleModel => {
            o.remove_bone_names = crate::vehicles_util::string_items(n, "cRemoveBoneNameList");
            o.can_apply_real_damage = child_bool(n, "bCanApplyRealDamage");
        }
        WeaponModel => o.generic_weapon_type = u(n, "GenericWeaponType"),
        Rayfire => o.position = vec3(n, "vStartPosition"),
        ParticleEffect | AnimatedParticleEffect => {
            o.fx_list = name_hash(&child_text(n, "athFxListHash"));
        }
        _ => {}
    }
    o
}

fn parse_event(n: Node<'_, '_>) -> CutEvent {
    CutEvent {
        type_name: n.attribute("type").unwrap_or("").to_string(),
        time: child_f32(n, "fTime"),
        event_id: child_int(n, "iEventId") as i32,
        args_index: child_int(n, "iEventArgsIndex") as i32,
        sticky_id: u(n, "StickyId"),
        is_child: child_bool(n, "IsChild"),
        object_id: child(n, "iObjectId").map(|_| child_int(n, "iObjectId") as i32),
    }
}

fn parse_args(n: Node<'_, '_>) -> CutEventArgs {
    let (name, name_text) = name_of(n, "cName");
    let q = crate::vehicles_util::child_vec4(n, "vRotationQuaternion");
    CutEventArgs {
        type_name: n.attribute("type").unwrap_or("").to_string(),
        name,
        name_text,
        object_id: child(n, "iObjectId").map(|_| child_int(n, "iObjectId") as i32),
        object_ids: raw_numbers(n, "iObjectIdList"),
        float_value: child_f32(n, "fValue"),
        bool_value: child_bool(n, "bValue"),
        offset: vec3(n, "vOffset"),
        rotation: child_f32(n, "fRotation"),
        pitch: child_f32(n, "fPitch"),
        roll: child_f32(n, "fRoll"),
        position: vec3(n, "vPosition"),
        rotation_quat: Quat::from_xyzw(q.x, q.y, q.z, q.w),
        near_draw_distance: child_f32(n, "fNearDrawDistance"),
        far_draw_distance: child_f32(n, "fFarDrawDistance"),
        component: child_int(n, "iComponent") as i32,
        drawable: child_int(n, "iDrawable") as i32,
        texture: child_int(n, "iTexture") as i32,
        main_body_colour: child_int(n, "iMainBodyColour") as i32,
        second_body_colour: child_int(n, "iSecondBodyColour") as i32,
        specular_colour: child_int(n, "iSpecularColour") as i32,
        wheel_trim_colour: child_int(n, "iWheelTrimColour") as i32,
        livery: child_int(n, "iLivery") as i32,
        livery2: child_int(n, "iLivery2") as i32,
        dirt_level: child_f32(n, "fDirtLevel"),
        extra_bone_ids: raw_numbers(n, "pExtraBoneIds"),
        language_id: child_int(n, "iLanguageID") as i32,
        subtitle_duration: child_f32(n, "fSubtitleDuration"),
        colour: u(n, "color"),
    }
}

fn item_nodes<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Vec<Node<'a, 'i>> {
    crate::vehicles_util::items(n, name)
}

impl CutsceneFile2 {
    /// Parse the XML of a cutscene file (root `rage__cutfCutsceneFile2`).
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse_doc(xml).map_err(Error::invalid)?;
        let root = doc.root_element();
        if !root.tag_name().name().contains("cutfCutsceneFile2") {
            return Err(Error::invalid("not a cutfCutsceneFile2 document"));
        }
        let mut f = CutsceneFile2 {
            total_duration: child_f32(root, "fTotalDuration"),
            face_dir: child_text(root, "cFaceDir"),
            cutscene_flags: raw_numbers(root, "iCutsceneFlags"),
            offset: vec3(root, "vOffset"),
            rotation: child_f32(root, "fRotation"),
            trigger_offset: vec3(root, "vTriggerOffset"),
            range_start: child_int(root, "iRangeStart") as i32,
            range_end: child_int(root, "iRangeEnd") as i32,
            alt_range_end: child_int(root, "iAltRangeEnd") as i32,
            fade_out_cutscene_duration: child_f32(root, "fFadeOutCutsceneDuration"),
            fade_in_game_duration: child_f32(root, "fFadeInGameDuration"),
            fade_in_colour: u(root, "fadeInColor"),
            fade_out_game_duration: child_f32(root, "fFadeOutGameDuration"),
            fade_in_cutscene_duration: child_f32(root, "fFadeInCutsceneDuration"),
            fade_out_colour: u(root, "fadeOutColor"),
            day_coc_hours: u(root, "DayCoCHours"),
            camera_cut_list: raw_numbers(root, "cameraCutList"),
            section_split_list: raw_numbers(root, "sectionSplitList"),
            ..Default::default()
        };
        f.objects = item_nodes(root, "pCutsceneObjects")
            .into_iter()
            .map(parse_object)
            .collect();
        f.load_events = item_nodes(root, "pCutsceneLoadEventList")
            .into_iter()
            .map(parse_event)
            .collect();
        f.events = item_nodes(root, "pCutsceneEventList")
            .into_iter()
            .map(parse_event)
            .collect();
        f.event_args = item_nodes(root, "pCutsceneEventArgsList")
            .into_iter()
            .map(parse_args)
            .collect();
        for n in item_nodes(root, "concatDataList") {
            let (scene_name, _) = name_of(n, "cSceneName");
            f.concat_data.push(CutConcatData {
                scene_name,
                offset: vec3(n, "vOffset"),
                start_time: child_f32(n, "fStartTime"),
                rotation: child_f32(n, "fRotation"),
                pitch: child_f32(n, "fPitch"),
                roll: child_f32(n, "fRoll"),
                range_start: child_int(n, "iRangeStart") as i32,
                range_end: child_int(n, "iRangeEnd") as i32,
                valid_for_playback: child_bool(n, "bValidForPlayBack"),
            });
        }
        let _ = child_attr; // (attribute helper kept for symmetry with the other loaders)
        f.associate_objects();
        Ok(f)
    }

    /// `AssociateObjects`: rebuild [`Self::objects_dict`].
    pub fn associate_objects(&mut self) {
        self.objects_dict = self
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| (o.object_id, i))
            .collect();
    }

    /// Object by id.
    pub fn object(&self, id: i32) -> Option<&CutObject> {
        self.objects_dict
            .get(&id)
            .and_then(|&i| self.objects.get(i))
    }

    /// Event arguments of an event.
    pub fn args_of(&self, e: &CutEvent) -> Option<&CutEventArgs> {
        usize::try_from(e.args_index)
            .ok()
            .and_then(|i| self.event_args.get(i))
    }

    /// Index of the camera cut (and so the `name-N.ycd`) active at `time`, plus the start time of
    /// that cut.
    pub fn cut_at(&self, time: f32) -> (usize, f32) {
        let mut idx = 0;
        let mut start = 0.0;
        for (i, &t) in self.camera_cut_list.iter().enumerate() {
            if t > time {
                break;
            }
            idx = i + 1;
            start = t;
        }
        (idx, start)
    }
}

/// `CutFile`: a parsed `.cut` (the typed scene description).
#[derive(Clone, Debug, Default)]
pub struct CutFile {
    /// File name (`foo.cut`).
    pub name: String,
    /// The scene.
    pub cutscene: CutsceneFile2,
}

impl CutFile {
    /// Parse from CodeWalker style XML.
    pub fn from_xml(name: &str, xml: &str) -> Result<Self> {
        Ok(Self {
            name: name.to_string(),
            cutscene: CutsceneFile2::from_xml(xml)?,
        })
    }

    /// Short lowercase name without extension (the prefix of the `-N.ycd` files).
    pub fn short_name(&self) -> String {
        let n = self.name.to_ascii_lowercase();
        n.strip_suffix(".cut").unwrap_or(&n).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0"?>
<rage__cutfCutsceneFile2>
 <fTotalDuration value="12.5" />
 <iCutsceneFlags>1 0 0 0</iCutsceneFlags>
 <vOffset x="1" y="2" z="3" />
 <fRotation value="1.5" />
 <pCutsceneObjects>
  <Item type="rage__cutfPedModelObject"><iObjectId value="4" /><cName>hash_105CEB12</cName><StreamingName>mp_m_freemode_01</StreamingName></Item>
  <Item type="rage__cutfBlockingBoundsObject"><iObjectId value="7" /><vCorners>
   1, 2, 3
   4, 5, 6
  </vCorners><fHeight value="2" /></Item>
 </pCutsceneObjects>
 <pCutsceneLoadEventList>
  <Item type="rage__cutfObjectIdEvent"><fTime value="0" /><iEventId value="6" /><iEventArgsIndex value="0" /><iObjectId value="4" /></Item>
 </pCutsceneLoadEventList>
 <pCutsceneEventList>
  <Item type="rage__cutfEvent"><fTime value="1.5" /><iEventId value="43" /><iEventArgsIndex value="1" /></Item>
 </pCutsceneEventList>
 <pCutsceneEventArgsList>
  <Item type="rage__cutfObjectIdListEventArgs"><iObjectIdList>4 7</iObjectIdList></Item>
  <Item type="rage__cutfCameraCutEventArgs"><cName>hash_BE32834C</cName><vPosition x="1" y="2" z="3" /><vRotationQuaternion x="0" y="0" z="0" w="1" /></Item>
 </pCutsceneEventArgsList>
 <cameraCutList>4 8 12</cameraCutList>
</rage__cutfCutsceneFile2>"#;

    #[test]
    fn parses_scene() {
        let f = CutsceneFile2::from_xml(XML).unwrap();
        assert_eq!(f.total_duration, 12.5);
        assert_eq!(f.offset, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(f.objects.len(), 2);
        let ped = f.object(4).unwrap();
        assert_eq!(ped.kind, CutObjectKind::PedModel);
        assert_eq!(ped.name, 0x105CEB12);
        assert_eq!(ped.model_name(), "mp_m_freemode_01");
        assert_eq!(f.object(7).unwrap().corners.len(), 2);
        assert_eq!(f.load_events[0].object_id, Some(4));
        assert_eq!(f.events[0].label(), "1.50 : CameraCut");
        let a = f.args_of(&f.events[0]).unwrap();
        assert_eq!(a.name, 0xBE32834C);
        assert_eq!(a.position, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(f.event_args[0].object_ids, vec![4, 7]);
        assert_eq!(f.cut_at(0.0), (0, 0.0));
        assert_eq!(f.cut_at(9.0), (2, 8.0));
        assert_eq!(f.cut_at(100.0), (3, 12.0));
    }

    #[test]
    fn rejects_other_xml() {
        assert!(CutsceneFile2::from_xml("<a/>").is_err());
    }

    #[test]
    #[ignore]
    fn real_cut() {
        let Ok(dir) = std::env::var("CW_TEST_XML_DIR") else {
            return;
        };
        let xml = std::fs::read_to_string(format!("{dir}/cut1.xml")).unwrap();
        let f = CutFile::from_xml("mph_hum_arm_ext.cut", &xml).unwrap();
        let c = &f.cutscene;
        eprintln!(
            "dur {} objects {} load {} events {} cuts {:?}",
            c.total_duration,
            c.objects.len(),
            c.load_events.len(),
            c.events.len(),
            c.camera_cut_list
        );
        assert!(c.total_duration > 24.0 && c.objects.len() > 5 && !c.events.is_empty());
        assert_eq!(c.camera_cut_list.len(), 5);
    }
}
