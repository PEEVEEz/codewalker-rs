//! Port of `CodeWalker.Core/World/Clouds.cs`: cloud hat fragments from `clouds.xml` and the
//! keyframed cloud settings of `cloudkeyframes.xml`.

use std::collections::HashMap;

use cw_rpf::RpfManager;
use glam::{Vec2, Vec3, Vec4};

use crate::timecycle::{attr_f32, child, child_text, read_xml_file};

/// `clouds.xml`.
pub const CLOUDS_XML: &str = "common.rpf\\data\\clouds.xml";
/// `cloudkeyframes.xml` (without DLC).
pub const CLOUD_KEYFRAMES_XML: &str = "common.rpf\\data\\cloudkeyframes.xml";
/// `cloudkeyframes.xml` (with DLC).
pub const CLOUD_KEYFRAMES_XML_DLC: &str = "update\\update.rpf\\common\\data\\cloudkeyframes.xml";

fn child_vec3(node: roxmltree::Node, name: &str) -> Vec3 {
    child(node, name)
        .map(|c| Vec3::new(attr_f32(c, "x"), attr_f32(c, "y"), attr_f32(c, "z")))
        .unwrap_or(Vec3::ZERO)
}

fn child_f32(node: roxmltree::Node, name: &str) -> f32 {
    child(node, name)
        .map(|c| attr_f32(c, "value"))
        .unwrap_or(0.0)
}

fn child_bool(node: roxmltree::Node, name: &str) -> bool {
    child(node, name)
        .and_then(|c| c.attribute("value"))
        .map(|v| v.trim().eq_ignore_ascii_case("true") || v.trim() == "1")
        .unwrap_or(false)
}

fn lines(s: &str) -> Vec<&str> {
    s.trim().split('\n').map(|l| l.trim()).collect()
}

/// One layer (drawable) of a cloud hat fragment.
#[derive(Clone, Debug, Default)]
pub struct CloudHatFragLayer {
    /// Archetype name of the layer's drawable.
    pub filename: String,
    /// `mCostFactor`.
    pub cost_factor: f32,
    /// `mRotationScale`.
    pub rotation_scale: f32,
    /// `mCamPositionScalerAdjust`.
    pub cam_position_scaler_adjust: f32,
    /// `mTransitionInTimePercent`.
    pub transition_in_time_percent: f32,
    /// `mTransitionOutTimePercent`.
    pub transition_out_time_percent: f32,
    /// `mTransitionInDelayPercent`.
    pub transition_in_delay_percent: f32,
    /// `mTransitionOutDelayPercent`.
    pub transition_out_delay_percent: f32,
    /// `mHeightTigger`: minimum camera height for the layer to show.
    pub height_trigger: f32,
    /// `mHeightFadeRange`.
    pub height_fade_range: f32,
}

/// A cloud hat fragment: a set of layers placed around the camera (`CloudHatFrag`).
#[derive(Clone, Debug, Default)]
pub struct CloudHatFrag {
    /// `mPosition`.
    pub position: Vec3,
    /// `mRotation`.
    pub rotation: Vec3,
    /// `mScale`.
    pub scale: Vec3,
    /// `mName`.
    pub name: String,
    /// Layers.
    pub layers: Vec<CloudHatFragLayer>,
    /// `mTransitionAlphaRange`.
    pub transition_alpha_range: f32,
    /// `mTransitionMidPoint`.
    pub transition_mid_point: f32,
    /// `mEnabled`.
    pub enabled: bool,
    /// `mAngularVelocity`.
    pub angular_velocity: Vec3,
    /// `mAnimBlendWeights`.
    pub anim_blend_weights: Vec3,
    /// `mUVVelocity`.
    pub uv_velocity: Vec<Vec2>,
    /// `mAnimMode`.
    pub anim_mode: Vec<u8>,
    /// `mShowLayer`.
    pub show_layer: Vec<bool>,
    /// `mEnableAnimations`.
    pub enable_animations: bool,
}

impl CloudHatFrag {
    fn from_node(xml: roxmltree::Node) -> Self {
        let layers = child(xml, "mLayers")
            .map(|l| {
                l.children()
                    .filter(|c| c.is_element() && c.tag_name().name() == "Item")
                    .map(|n| CloudHatFragLayer {
                        filename: child_text(n, "mFilename"),
                        cost_factor: child_f32(n, "mCostFactor"),
                        rotation_scale: child_f32(n, "mRotationScale"),
                        cam_position_scaler_adjust: child_f32(n, "mCamPositionScalerAdjust"),
                        transition_in_time_percent: child_f32(n, "mTransitionInTimePercent"),
                        transition_out_time_percent: child_f32(n, "mTransitionOutTimePercent"),
                        transition_in_delay_percent: child_f32(n, "mTransitionInDelayPercent"),
                        transition_out_delay_percent: child_f32(n, "mTransitionOutDelayPercent"),
                        height_trigger: child_f32(n, "mHeightTigger"),
                        height_fade_range: child_f32(n, "mHeightFadeRange"),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let uv_velocity = lines(&child_text(xml, "mUVVelocity"))
            .iter()
            .map(|l| {
                let c: Vec<&str> = l.split('\t').collect();
                if c.len() == 2 {
                    Vec2::new(
                        c[0].trim().parse().unwrap_or(0.0),
                        c[1].trim().parse().unwrap_or(0.0),
                    )
                } else {
                    Vec2::ZERO
                }
            })
            .collect();
        let anim_mode = lines(&child_text(xml, "mAnimMode"))
            .iter()
            .map(|l| l.parse().unwrap_or(0))
            .collect();
        let show_layer = child(xml, "mShowLayer")
            .map(|s| {
                s.children()
                    .filter(|c| c.is_element() && c.tag_name().name() == "Item")
                    .map(|n| {
                        n.attribute("value")
                            .map(|v| v.trim().eq_ignore_ascii_case("true") || v.trim() == "1")
                            .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        CloudHatFrag {
            position: child_vec3(xml, "mPosition"),
            rotation: child_vec3(xml, "mRotation"),
            scale: child_vec3(xml, "mScale"),
            name: child_text(xml, "mName"),
            layers,
            transition_alpha_range: child_f32(xml, "mTransitionAlphaRange"),
            transition_mid_point: child_f32(xml, "mTransitionMidPoint"),
            enabled: child_bool(xml, "mEnabled"),
            angular_velocity: child_vec3(xml, "mAngularVelocity"),
            anim_blend_weights: child_vec3(xml, "mAnimBlendWeights"),
            uv_velocity,
            anim_mode,
            show_layer,
            enable_animations: child_bool(xml, "mEnableAnimations"),
        }
    }
}

/// The cloud hat definitions (`CloudHatManager`).
#[derive(Clone, Debug, Default)]
pub struct CloudHatManager {
    /// All fragments.
    pub cloud_hat_frags: Vec<CloudHatFrag>,
    /// `mDesiredTransitionTimeSec`.
    pub desired_transition_time_sec: f32,
    /// `mCamPositionScaler`.
    pub cam_position_scaler: Vec3,
    /// `mAltitudeScrollScaler`.
    pub altitude_scroll_scaler: f32,
}

impl CloudHatManager {
    /// Parse `clouds.xml`.
    pub fn from_xml(xml: &str) -> Option<Self> {
        let doc = roxmltree::Document::parse(xml).ok()?;
        let root = doc.root_element();
        let frags = child(root, "mCloudHatFrags")
            .map(|f| {
                f.children()
                    .filter(|c| c.is_element() && c.tag_name().name() == "Item")
                    .map(CloudHatFrag::from_node)
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            cloud_hat_frags: frags,
            desired_transition_time_sec: child_f32(root, "mDesiredTransitionTimeSec"),
            cam_position_scaler: child_vec3(root, "mCamPositionScaler"),
            altitude_scroll_scaler: child_f32(root, "mAltitudeScrollScaler"),
        })
    }

    /// `FindFrag`.
    pub fn find_frag(&self, name: &str) -> Option<&CloudHatFrag> {
        self.cloud_hat_frags.iter().find(|f| f.name == name)
    }
}

/// Keyframes of a vec4 over the day (`CloudSettingsMapKeyData`).
#[derive(Clone, Debug, Default)]
pub struct CloudSettingsMapKeyData {
    /// `numKeyEntries`.
    pub num_key_entries: i32,
    /// `(time, value)` entries in file order (later duplicates of a time replace earlier ones).
    pub key_entry_data: Vec<(f32, Vec4)>,
}

impl CloudSettingsMapKeyData {
    fn from_node(xml: Option<roxmltree::Node>) -> Self {
        let mut d = Self::default();
        let Some(kd) = xml.and_then(|x| child(x, "keyData")) else {
            return d;
        };
        d.num_key_entries = child(kd, "numKeyEntries")
            .and_then(|c| c.attribute("value"))
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0);
        for l in lines(&child_text(kd, "keyEntryData")) {
            let p: Vec<&str> = l.split('\t').collect();
            let (mut key, mut val) = (0.0f32, Vec4::ZERO);
            if p.len() >= 5 {
                let f = |s: &str| s.trim().parse::<f32>().unwrap_or(0.0);
                key = f(p[0]);
                val = Vec4::new(f(p[1]), f(p[2]), f(p[3]), f(p[4]));
            }
            if let Some(e) = d.key_entry_data.iter_mut().find(|e| e.0 == key) {
                e.1 = val;
            } else {
                d.key_entry_data.push((key, val));
            }
        }
        d
    }

    /// Linear interpolation of the keyframes at `hour` (wrapping over 24 hours).
    pub fn value_at(&self, hour: f32) -> Vec4 {
        let k = &self.key_entry_data;
        match k.len() {
            0 => return Vec4::ZERO,
            1 => return k[0].1,
            _ => {}
        }
        let mut sorted: Vec<&(f32, Vec4)> = k.iter().collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let h = hour.rem_euclid(24.0);
        let first = sorted[0];
        let last = sorted[sorted.len() - 1];
        if h <= first.0 {
            return first.1;
        }
        if h >= last.0 {
            return last.1;
        }
        for w in sorted.windows(2) {
            if h >= w[0].0 && h <= w[1].0 {
                let t = (h - w[0].0) / (w[1].0 - w[0].0).max(1e-6);
                return w[0].1.lerp(w[1].1, t);
            }
        }
        last.1
    }
}

/// Which cloud fragments are used by a settings entry (`CloudSettingsMapCloudList`).
#[derive(Clone, Debug, Default)]
pub struct CloudSettingsMapCloudList {
    /// `mProbability`.
    pub probability: Vec<i32>,
    /// `mBits`: one bit per cloud hat fragment.
    pub bits: Vec<i32>,
}

/// One named cloud setting (`LIGHTclouds`, `HEAVYclouds`, ...).
#[derive(Clone, Debug, Default)]
pub struct CloudSettingsMapItem {
    /// Name.
    pub name: String,
    /// Fragment selection.
    pub cloud_list: CloudSettingsMapCloudList,
    /// `CloudColor`.
    pub cloud_color: CloudSettingsMapKeyData,
    /// `CloudLightColor`.
    pub cloud_light_color: CloudSettingsMapKeyData,
    /// `CloudAmbientColor`.
    pub cloud_ambient_color: CloudSettingsMapKeyData,
    /// `CloudSkyColor`.
    pub cloud_sky_color: CloudSettingsMapKeyData,
    /// `CloudBounceColor`.
    pub cloud_bounce_color: CloudSettingsMapKeyData,
    /// `CloudEastColor`.
    pub cloud_east_color: CloudSettingsMapKeyData,
    /// `CloudWestColor`.
    pub cloud_west_color: CloudSettingsMapKeyData,
    /// `CloudScaleFillColors`.
    pub cloud_scale_fill_colors: CloudSettingsMapKeyData,
    /// `CloudDensityShift_Scale_ScatteringConst_Scale`.
    pub cloud_density_shift_scale_scattering_const_scale: CloudSettingsMapKeyData,
    /// `CloudPiercingLightPower_Strength_NormalStrength_Thickness`.
    pub cloud_piercing_light_power_strength_normal_strength_thickness: CloudSettingsMapKeyData,
    /// `CloudScaleDiffuseFillAmbient_WrapAmount`.
    pub cloud_scale_diffuse_fill_ambient_wrap_amount: CloudSettingsMapKeyData,
}

impl CloudSettingsMapItem {
    fn from_node(xml: roxmltree::Node) -> Self {
        let mut it = CloudSettingsMapItem {
            name: child_text(xml, "Name"),
            ..Default::default()
        };
        let Some(s) = child(xml, "Settings") else {
            return it;
        };
        if let Some(cl) = child(s, "CloudList") {
            it.cloud_list.probability = lines(&child_text(cl, "mProbability"))
                .iter()
                .map(|l| l.parse().unwrap_or(0))
                .collect();
            it.cloud_list.bits = lines(&child_text(cl, "mBits"))
                .iter()
                .map(|l| {
                    let t = l.trim_start_matches("0x").trim_start_matches("0X");
                    i64::from_str_radix(t, 16).unwrap_or(0) as i32
                })
                .collect();
        }
        let kd = |n: &str| CloudSettingsMapKeyData::from_node(child(s, n));
        it.cloud_color = kd("CloudColor");
        it.cloud_light_color = kd("CloudLightColor");
        it.cloud_ambient_color = kd("CloudAmbientColor");
        it.cloud_sky_color = kd("CloudSkyColor");
        it.cloud_bounce_color = kd("CloudBounceColor");
        it.cloud_east_color = kd("CloudEastColor");
        it.cloud_west_color = kd("CloudWestColor");
        it.cloud_scale_fill_colors = kd("CloudScaleFillColors");
        it.cloud_density_shift_scale_scattering_const_scale =
            kd("CloudDensityShift_Scale_ScatteringConst_Scale");
        it.cloud_piercing_light_power_strength_normal_strength_thickness =
            kd("CloudPiercingLightPower_Strength_NormalStrength_Thickness");
        it.cloud_scale_diffuse_fill_ambient_wrap_amount =
            kd("CloudScaleDiffuseFillAmbient_WrapAmount");
        it
    }
}

/// The keyframed cloud settings (`CloudSettingsMap`).
#[derive(Clone, Debug, Default)]
pub struct CloudSettingsMap {
    /// `KeyframeTimes`.
    pub keyframe_times: Vec<f32>,
    /// Settings by name.
    pub settings_map: HashMap<String, CloudSettingsMapItem>,
}

impl CloudSettingsMap {
    /// Parse `cloudkeyframes.xml`.
    pub fn from_xml(xml: &str) -> Option<Self> {
        let doc = roxmltree::Document::parse(xml).ok()?;
        let root = doc.root_element();
        let keyframe_times = lines(&child_text(root, "KeyframeTimes"))
            .iter()
            .map(|l| l.parse().unwrap_or(0.0))
            .collect();
        let mut settings_map = HashMap::new();
        if let Some(m) = child(root, "SettingsMap") {
            for n in m
                .children()
                .filter(|c| c.is_element() && c.tag_name().name() == "Item")
            {
                let it = CloudSettingsMapItem::from_node(n);
                settings_map.insert(it.name.clone(), it);
            }
        }
        Some(Self {
            keyframe_times,
            settings_map,
        })
    }
}

/// One cloud animation override slider (`CloudAnimSetting`).
#[derive(Clone, Debug)]
pub struct CloudAnimSetting {
    /// Setting key, e.g. `UVOffset1.X`.
    pub name: String,
    /// UI label.
    pub display_name: String,
    /// Minimum.
    pub min_value: f32,
    /// Maximum.
    pub max_value: f32,
    /// Default.
    pub default_value: f32,
    /// Current value.
    pub current_value: f32,
}

/// Cloud animation overrides handed to the cloud shader (`CloudAnimOverrides`).
#[derive(Clone, Copy, Debug)]
pub struct CloudAnimOverrides {
    /// UV offset of layer 1.
    pub uv_offset1: Vec2,
    /// UV offset of layer 2.
    pub uv_offset2: Vec2,
    /// UV offset of layer 3.
    pub uv_offset3: Vec2,
}

impl Default for CloudAnimOverrides {
    fn default() -> Self {
        Self {
            uv_offset1: Vec2::ZERO,
            uv_offset2: Vec2::ZERO,
            uv_offset3: Vec2::ZERO,
        }
    }
}

/// The cloud system (`Clouds`).
#[derive(Clone, Debug)]
pub struct Clouds {
    /// Data was loaded.
    pub inited: bool,
    /// Animation sliders (`UVOffset1.X` ...).
    pub anim_settings: Vec<CloudAnimSetting>,
    /// Overrides derived from [`Self::anim_settings`].
    pub anim_overrides: CloudAnimOverrides,
    /// Cloud hat definitions.
    pub hat_manager: CloudHatManager,
    /// Keyframed settings.
    pub settings_map: CloudSettingsMap,
}

impl Default for Clouds {
    fn default() -> Self {
        let mut anim_settings = Vec::new();
        for i in 1..=3 {
            for (axis, ax) in [("X", "X"), ("Y", "Y")] {
                anim_settings.push(CloudAnimSetting {
                    name: format!("UVOffset{i}.{axis}"),
                    display_name: format!("UV Offset {i} {ax}"),
                    min_value: -1.0,
                    max_value: 1.0,
                    default_value: 0.0,
                    current_value: 0.0,
                });
            }
        }
        Self {
            inited: false,
            anim_settings,
            anim_overrides: CloudAnimOverrides::default(),
            hat_manager: CloudHatManager::default(),
            settings_map: CloudSettingsMap::default(),
        }
    }
}

impl Clouds {
    /// `Init`: load `clouds.xml` and `cloudkeyframes.xml`.
    pub fn load(rpf: &RpfManager, enable_dlc: bool) -> Option<Clouds> {
        let mut c = Clouds::default();
        let clouds = read_xml_file(rpf, CLOUDS_XML)?;
        c.hat_manager = CloudHatManager::from_xml(&clouds)?;
        let kfpath = if enable_dlc {
            CLOUD_KEYFRAMES_XML_DLC
        } else {
            CLOUD_KEYFRAMES_XML
        };
        let kf = read_xml_file(rpf, kfpath).or_else(|| read_xml_file(rpf, CLOUD_KEYFRAMES_XML))?;
        c.settings_map = CloudSettingsMap::from_xml(&kf)?;
        c.inited = true;
        Some(c)
    }

    fn anim(&self, name: &str) -> f32 {
        self.anim_settings
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.current_value)
            .unwrap_or(0.0)
    }

    /// `Update`: refresh the animation overrides from the sliders.
    pub fn update(&mut self, _elapsed: f32) {
        self.anim_overrides.uv_offset1 =
            Vec2::new(self.anim("UVOffset1.X"), self.anim("UVOffset1.Y"));
        self.anim_overrides.uv_offset2 =
            Vec2::new(self.anim("UVOffset2.X"), self.anim("UVOffset2.Y"));
        self.anim_overrides.uv_offset3 =
            Vec2::new(self.anim("UVOffset3.X"), self.anim("UVOffset3.Y"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hat_frags() {
        let xml = r#"<CloudHatManager><mCloudHatFrags><Item>
<mPosition x="0" y="0" z="25"/><mRotation x="0" y="0" z="0"/><mScale x="1800" y="1800" z="1500"/>
<mName>Cloudy 01</mName>
<mLayers><Item><mFilename>horizonring</mFilename><mCostFactor value="0.5"/><mHeightTigger value="500"/></Item></mLayers>
<mTransitionAlphaRange value="0.1"/><mEnabled value="true"/>
<mUVVelocity>
1.0	2.0
3.0	4.0
</mUVVelocity>
<mAnimMode>
0
1
</mAnimMode>
<mShowLayer><Item value="true"/><Item value="false"/></mShowLayer>
</Item></mCloudHatFrags><mDesiredTransitionTimeSec value="6"/></CloudHatManager>"#;
        let m = CloudHatManager::from_xml(xml).unwrap();
        let f = m.find_frag("Cloudy 01").unwrap();
        assert_eq!(f.position.z, 25.0);
        assert_eq!(f.layers.len(), 1);
        assert_eq!(f.layers[0].height_trigger, 500.0);
        assert_eq!(
            f.uv_velocity,
            vec![Vec2::new(1.0, 2.0), Vec2::new(3.0, 4.0)]
        );
        assert_eq!(f.anim_mode, vec![0, 1]);
        assert_eq!(f.show_layer, vec![true, false]);
        assert!(f.enabled);
        assert_eq!(m.desired_transition_time_sec, 6.0);
    }

    #[test]
    fn key_data_interpolates() {
        let d = CloudSettingsMapKeyData {
            num_key_entries: 2,
            key_entry_data: vec![
                (0.0, Vec4::ZERO),
                (12.0, Vec4::splat(1.0)),
                (24.0, Vec4::ZERO),
            ],
        };
        assert!((d.value_at(6.0).x - 0.5).abs() < 1e-5);
        assert!((d.value_at(18.0).x - 0.5).abs() < 1e-5);
    }
}
