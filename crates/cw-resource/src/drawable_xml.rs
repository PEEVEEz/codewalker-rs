//! XML export / import of drawables (`.ydr`) and drawable dictionaries (`.ydd`) in CodeWalker's
//! text format (`YdrXml`, `XmlYdr`, `YddXml`, `XmlYdd` and the `WriteXml` / `ReadXml` methods of
//! `Drawable.cs`).
//!
//! Embedded textures are exported as `.dds` files into the textures folder and read back from it.
//! Gen9 (Enhanced) resources are not supported for XML.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use cw_core::glam::{Quat, Vec4};
use cw_core::{MetaHash, RawResource, Result, joaat_lower};

use crate::base::Aabb;
use crate::bounds_xml::{read_bounds_node, write_bounds_node};
use crate::drawable::{
    Bone, Drawable, DrawableBase, DrawableDictionary, DrawableGeometry, DrawableModel,
    DrawableModels, JointRotationLimit, JointTranslationLimit, Joints, LightAttributes, Skeleton,
};
use crate::drawable_write::{DRAWABLE_VFT, GEOMETRY_VFT, JOINTS_VFT, MODEL_VFT, SKELETON_VFT};
use crate::shader::{
    SHADER_PARAM_NAMES, ShaderFx, ShaderGroup, ShaderParamValue, ShaderParameter,
    ShaderParametersBlock, TextureRef,
};
use crate::shader_write::SHADER_GROUP_VFT;
use crate::texture_xml::{read_texture_dict_xml, write_texture_dict_node};
use crate::vertex::{IndexBuffer, VertexBuffer, VertexData, VertexDeclaration, decl_types};
use crate::vertex_write::{
    INDEX_BUFFER_VFT, VERTEX_BUFFER_VFT, set_vertex_component, vertex_component_string,
};
use crate::xml::{
    Node, XmlWriter, child, child_attr, child_f32, child_string, child_u32, child_vec3, child_vec4,
    children, flags_str, hash_str, inner_text, parse_doc, parse_flags, parse_hash, parse_u64,
    raw_u16s, vec3_xml, vec4_xml, xml_escape,
};
use cw_core::error::ResultExt;

fn is_gen9(raw: &RawResource) -> bool {
    matches!(raw.version, 154 | 159)
}

// ---------------------------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------------------------

const BONE_FLAGS: &[(u32, &str)] = &[
    (0, "None"),
    (0x1, "RotX"),
    (0x2, "RotY"),
    (0x4, "RotZ"),
    (0x8, "LimitRotation"),
    (0x10, "TransX"),
    (0x20, "TransY"),
    (0x40, "TransZ"),
    (0x80, "LimitTranslation"),
    (0x100, "ScaleX"),
    (0x200, "ScaleY"),
    (0x400, "ScaleZ"),
    (0x800, "LimitScale"),
    (0x1000, "Unk0"),
    (0x2000, "Unk1"),
    (0x4000, "Unk2"),
    (0x8000, "Unk3"),
];

/// `VertexSemantics` names by bit index.
const SEMANTICS: [&str; 16] = [
    "Position",
    "BlendWeights",
    "BlendIndices",
    "Normal",
    "Colour0",
    "Colour1",
    "TexCoord0",
    "TexCoord1",
    "TexCoord2",
    "TexCoord3",
    "TexCoord4",
    "TexCoord5",
    "TexCoord6",
    "TexCoord7",
    "Tangent",
    "Binormal",
];

const DECL_TYPES: [(u64, &str); 4] = [
    (decl_types::GTAV1, "GTAV1"),
    (decl_types::GTAV2, "GTAV2"),
    (decl_types::GTAV3, "GTAV3"),
    (decl_types::GTAV4, "GTAV4"),
];

fn param_name_map() -> &'static HashMap<u32, &'static str> {
    static MAP: OnceLock<HashMap<u32, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| SHADER_PARAM_NAMES.iter().map(|(h, n)| (*h, *n)).collect())
}

/// Name of a shader parameter hash (`(ShaderParamNames)hash`.ToString()); unknown hashes print as
/// `hash_XXXXXXXX` (CodeWalker prints the decimal number, which `GetHash` cannot read back).
fn param_name(h: u32) -> String {
    match param_name_map().get(&h) {
        Some(n) => (*n).to_string(),
        None => format!("hash_{h:08X}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

pub(crate) fn write_light(w: &mut XmlWriter, ind: usize, l: &LightAttributes) {
    w.self_closing(ind, &format!("Position {}", vec3_xml(l.position)));
    w.self_closing(
        ind,
        &format!(
            "Colour r=\"{}\" g=\"{}\" b=\"{}\"",
            l.color_r, l.color_g, l.color_b
        ),
    );
    w.value(ind, "Flashiness", l.flashiness);
    w.value_f32(ind, "Intensity", l.intensity);
    w.value(ind, "Flags", l.flags);
    w.value(ind, "BoneId", l.bone_id);
    let ty = match l.light_type {
        1 => "Point".to_string(),
        2 => "Spot".to_string(),
        4 => "Capsule".to_string(),
        n => n.to_string(),
    };
    w.string(ind, "Type", &ty);
    w.value(ind, "GroupId", l.group_id);
    w.value(ind, "TimeFlags", l.time_flags);
    w.value_f32(ind, "Falloff", l.falloff);
    w.value_f32(ind, "FalloffExponent", l.falloff_exponent);
    w.vec3(ind, "CullingPlaneNormal", l.culling_plane_normal);
    w.value_f32(ind, "CullingPlaneOffset", l.culling_plane_offset);
    w.value(ind, "Unknown45", l.unknown_45h);
    w.value(ind, "Unknown46", l.unknown_46h);
    w.value_f32(ind, "VolumeIntensity", l.volume_intensity);
    w.value_f32(ind, "VolumeSizeScale", l.volume_size_scale);
    w.self_closing(
        ind,
        &format!(
            "VolumeOuterColour r=\"{}\" g=\"{}\" b=\"{}\"",
            l.volume_outer_color_r, l.volume_outer_color_g, l.volume_outer_color_b
        ),
    );
    w.value(ind, "LightHash", l.light_hash);
    w.value_f32(ind, "VolumeOuterIntensity", l.volume_outer_intensity);
    w.value_f32(ind, "CoronaSize", l.corona_size);
    w.value_f32(ind, "VolumeOuterExponent", l.volume_outer_exponent);
    w.value(ind, "LightFadeDistance", l.light_fade_distance);
    w.value(ind, "ShadowBlur", l.shadow_blur);
    w.value(ind, "ShadowFadeDistance", l.shadow_fade_distance);
    w.value(ind, "SpecularFadeDistance", l.specular_fade_distance);
    w.value(ind, "VolumetricFadeDistance", l.volumetric_fade_distance);
    w.value_f32(ind, "ShadowNearClip", l.shadow_near_clip);
    w.value_f32(ind, "CoronaIntensity", l.corona_intensity);
    w.value_f32(ind, "CoronaZBias", l.corona_z_bias);
    w.vec3(ind, "Direction", l.direction);
    w.vec3(ind, "Tangent", l.tangent);
    w.value_f32(ind, "ConeInnerAngle", l.cone_inner_angle);
    w.value_f32(ind, "ConeOuterAngle", l.cone_outer_angle);
    w.vec3(ind, "Extent", l.extent);
    w.string(
        ind,
        "ProjectedTextureHash",
        &hash_str(l.projected_texture_hash.0),
    );
}

fn write_params(w: &mut XmlWriter, ind: usize, pl: &ShaderParametersBlock) {
    for (i, p) in pl.parameters.iter().enumerate() {
        let name = param_name(pl.hashes.get(i).map(|h| h.0).unwrap_or(0));
        let ty = match p.data_type {
            0 => "Texture",
            1 => "Vector",
            _ => "Array",
        };
        let ot = format!("Item name=\"{name}\" type=\"{ty}\"");
        match (p.data_type, &p.data) {
            (0, ShaderParamValue::Texture(t)) => {
                w.open(ind, &ot);
                w.string(ind + 1, "Name", &xml_escape(&t.name));
                w.close(ind, "Item");
            }
            (1, ShaderParamValue::Vector(v)) => {
                w.self_closing(ind, &format!("{ot} {}", vec4_xml(*v)));
            }
            (n, ShaderParamValue::Array(a)) if n > 1 => {
                w.open(ind, &ot);
                for v in a {
                    w.self_closing(ind + 1, &format!("Value {}", vec4_xml(*v)));
                }
                w.close(ind, "Item");
            }
            _ => w.self_closing(ind, &ot),
        }
    }
}

fn write_shader(w: &mut XmlWriter, ind: usize, s: &ShaderFx) {
    w.string(ind, "Name", &hash_str(s.name.0));
    w.string(ind, "FileName", &hash_str(s.file_name.0));
    w.value(ind, "RenderBucket", s.render_bucket);
    if !s.parameters_list.parameters.is_empty() || s.parameters_pointer != 0 {
        w.open(ind, "Parameters");
        write_params(w, ind + 1, &s.parameters_list);
        w.close(ind, "Parameters");
    }
}

fn write_shader_group(
    w: &mut XmlWriter,
    ind: usize,
    g: &ShaderGroup,
    ddsfolder: Option<&Path>,
) -> Result<()> {
    if let Some(d) = &g.texture_dictionary {
        write_texture_dict_node(w, ind, d, ddsfolder, "TextureDictionary")?;
    }
    w.items(ind, "Shaders", &g.shaders, write_shader);
    Ok(())
}

fn write_bone(w: &mut XmlWriter, ind: usize, b: &Bone) {
    w.string(ind, "Name", &b.name);
    w.value(ind, "Tag", b.tag);
    w.value(ind, "Index", b.index);
    w.value(ind, "ParentIndex", b.parent_index);
    w.value(ind, "SiblingIndex", b.next_sibling_index);
    w.string(ind, "Flags", &flags_str(b.flags as u32, BONE_FLAGS));
    w.vec3(ind, "Translation", b.translation);
    w.vec4(ind, "Rotation", b.rotation_vec4());
    w.vec3(ind, "Scale", b.scale);
    w.vec4(ind, "TransformUnk", b.transform_unk);
}

fn write_skeleton(w: &mut XmlWriter, ind: usize, s: &Skeleton) {
    w.value(ind, "Unknown1C", s.unknown_1ch);
    w.value(ind, "Unknown50", s.unknown_50h.0);
    w.value(ind, "Unknown54", s.unknown_54h.0);
    w.value(ind, "Unknown58", s.unknown_58h.0);
    if !s.bones.is_empty() {
        w.items(ind, "Bones", &s.bones, write_bone);
    }
}

fn write_joints(w: &mut XmlWriter, ind: usize, j: &Joints) {
    if !j.rotation_limits.is_empty() {
        w.items(ind, "RotationLimits", &j.rotation_limits, |w, i, l| {
            w.value(i, "BoneId", l.bone_id);
            w.value(i, "UnknownA", l.unknown_ah);
            w.vec3(i, "Min", l.min);
            w.vec3(i, "Max", l.max);
        });
    }
    if !j.translation_limits.is_empty() {
        w.items(
            ind,
            "TranslationLimits",
            &j.translation_limits,
            |w, i, l| {
                w.value(i, "BoneId", l.bone_id);
                w.vec3(i, "Min", l.min);
                w.vec3(i, "Max", l.max);
            },
        );
    }
}

fn write_vertex_buffer(w: &mut XmlWriter, ind: usize, vb: &VertexBuffer) {
    w.value(ind, "Flags", vb.flags);
    if let Some(info) = &vb.info {
        let tname = DECL_TYPES
            .iter()
            .find(|(v, _)| *v == info.types)
            .map(|(_, n)| (*n).to_string())
            .unwrap_or_else(|| info.types.to_string());
        w.open(ind, &format!("Layout type=\"{tname}\""));
        for (k, name) in SEMANTICS.iter().enumerate() {
            if (info.flags >> k) & 1 == 1 {
                w.self_closing(ind + 1, name);
            }
        }
        w.close(ind, "Layout");
    }
    if let Some(d) = &vb.data {
        w.open(ind, "Data");
        let flags = vb.info.as_ref().map(|i| i.flags).unwrap_or(0);
        if let Some(info) = &vb.info {
            let mut row = String::new();
            for v in 0..d.vertex_count {
                row.clear();
                for k in 0..16 {
                    if (flags >> k) & 1 == 1 {
                        if !row.is_empty() {
                            row.push_str("   ");
                        }
                        row.push_str(&vertex_component_string(info, &d.bytes, v, k, " "));
                    }
                }
                w.indent(ind + 1);
                w.sb.push_str(&row);
                w.sb.push_str("\r\n");
            }
        } else {
            for _ in 0..d.vertex_count {
                w.indent(ind + 1);
                w.sb.push_str("\r\n");
            }
        }
        w.close(ind, "Data");
    }
}

/// `VertexDeclaration.WriteXml(sb, indent, "Layout")`: the `<Layout type="…">` element listing the
/// semantics present. Also used for fragment glass windows.
pub(crate) fn write_layout_xml(w: &mut XmlWriter, ind: usize, info: &VertexDeclaration) {
    let tname = DECL_TYPES
        .iter()
        .find(|(v, _)| *v == info.types)
        .map(|(_, n)| (*n).to_string())
        .unwrap_or_else(|| info.types.to_string());
    w.open(ind, &format!("Layout type=\"{tname}\""));
    for (k, name) in SEMANTICS.iter().enumerate() {
        if (info.flags >> k) & 1 == 1 {
            w.self_closing(ind + 1, name);
        }
    }
    w.close(ind, "Layout");
}

/// `VertexDeclaration.ReadXml` of a `<Layout>` element (count and stride are updated).
pub(crate) fn read_layout_xml(ln: Node<'_, '_>) -> VertexDeclaration {
    let ty = ln.attribute("type").unwrap_or("");
    let types = DECL_TYPES
        .iter()
        .find(|(_, name)| *name == ty)
        .map(|(v, _)| *v)
        .unwrap_or_else(|| parse_u64(ty));
    let mut flags = 0u32;
    for c in ln.children().filter(|c| c.is_element()) {
        let nm = c.tag_name().name();
        let idx = SEMANTICS
            .iter()
            .position(|s| *s == nm)
            .or_else(|| SEMANTICS.iter().position(|s| s.eq_ignore_ascii_case(nm)));
        if let Some(i) = idx {
            flags |= 1 << i;
        }
    }
    let mut info = VertexDeclaration {
        flags,
        types,
        ..Default::default()
    };
    info.update_count_and_stride();
    info
}

fn write_geometry(w: &mut XmlWriter, ind: usize, g: &DrawableGeometry) {
    w.value(ind, "ShaderIndex", g.shader_id);
    w.vec4(ind, "BoundingBoxMin", g.aabb.min);
    w.vec4(ind, "BoundingBoxMax", g.aabb.max);
    if !g.bone_ids.is_empty() {
        let ids: Vec<String> = g.bone_ids.iter().map(|i| i.to_string()).collect();
        w.string(ind, "BoneIDs", &ids.join(", "));
    }
    if let Some(vb) = &g.vertex_buffer {
        w.open(ind, "VertexBuffer");
        write_vertex_buffer(w, ind + 1, vb);
        w.close(ind, "VertexBuffer");
    }
    if let Some(ib) = &g.index_buffer {
        w.open(ind, "IndexBuffer");
        w.raw_array(ind + 1, "Data", &ib.indices, |v| v.to_string(), 24);
        w.close(ind, "IndexBuffer");
    }
}

fn write_model(w: &mut XmlWriter, ind: usize, m: &DrawableModel) {
    let b = m.skeleton_binding;
    w.value(ind, "RenderMask", m.render_mask_flags & 0xFF);
    w.value(ind, "Flags", m.render_mask_flags >> 8);
    w.value(ind, "HasSkin", (b >> 8) & 0xFF);
    w.value(ind, "BoneIndex", b >> 24);
    w.value(ind, "Unknown1", b & 0xFF);
    w.items(ind, "Geometries", &m.geometries, |w, i, g| {
        write_geometry(w, i, g)
    });
}

/// Write the fields of a [`DrawableBase`] (`DrawableBase.WriteXml`): bounds, LOD distances,
/// flags, shader group, skeleton, joints and the model lists. Shared with the fragment XML.
pub fn write_drawable_base_xml(
    w: &mut XmlWriter,
    ind: usize,
    d: &DrawableBase,
    ddsfolder: Option<&Path>,
) -> Result<()> {
    write_drawable_base_xml_ex(w, ind, d, ddsfolder, false)
}

/// [`write_drawable_base_xml`] that can leave out the skeleton (fragment child drawables share
/// their parent's skeleton and CodeWalker does not export it for them).
pub fn write_drawable_base_xml_ex(
    w: &mut XmlWriter,
    ind: usize,
    d: &DrawableBase,
    ddsfolder: Option<&Path>,
    skip_skeleton: bool,
) -> Result<()> {
    w.vec3(ind, "BoundingSphereCenter", d.bounding_center);
    w.value_f32(ind, "BoundingSphereRadius", d.bounding_sphere_radius);
    w.vec3(ind, "BoundingBoxMin", d.bounding_box_min);
    w.vec3(ind, "BoundingBoxMax", d.bounding_box_max);
    w.value_f32(ind, "LodDistHigh", d.lod_dist_high);
    w.value_f32(ind, "LodDistMed", d.lod_dist_med);
    w.value_f32(ind, "LodDistLow", d.lod_dist_low);
    w.value_f32(ind, "LodDistVlow", d.lod_dist_vlow);
    w.value(ind, "FlagsHigh", d.render_mask_flags_high & 0xFF);
    w.value(ind, "FlagsMed", d.render_mask_flags_med & 0xFF);
    w.value(ind, "FlagsLow", d.render_mask_flags_low & 0xFF);
    w.value(ind, "FlagsVlow", d.render_mask_flags_vlow & 0xFF);
    if let Some(g) = &d.shader_group {
        w.open(ind, "ShaderGroup");
        write_shader_group(w, ind + 1, g, ddsfolder)?;
        w.close(ind, "ShaderGroup");
    }
    if let Some(s) = d.skeleton.as_ref().filter(|_| !skip_skeleton) {
        w.open(ind, "Skeleton");
        write_skeleton(w, ind + 1, s);
        w.close(ind, "Skeleton");
    }
    if let Some(j) = &d.joints {
        w.open(ind, "Joints");
        write_joints(w, ind + 1, j);
        w.close(ind, "Joints");
    }
    let names = [
        "DrawableModelsHigh",
        "DrawableModelsMedium",
        "DrawableModelsLow",
        "DrawableModelsVeryLow",
        "DrawableModelsX",
    ];
    let lists = [
        &d.models.high,
        &d.models.med,
        &d.models.low,
        &d.models.vlow,
        &d.models.extra,
    ];
    for i in 0..5 {
        if d.models.list_present(i) {
            w.items(ind, names[i], lists[i], write_model);
        }
    }
    Ok(())
}

/// Write the fields of a [`Drawable`] (`Drawable.WriteXml`: name, base fields, bounds, lights)
/// at indentation `ind`, without a surrounding element.
pub fn write_drawable_node(
    w: &mut XmlWriter,
    ind: usize,
    d: &Drawable,
    ddsfolder: Option<&Path>,
) -> Result<()> {
    w.string(ind, "Name", &xml_escape(&d.name));
    write_drawable_base_xml(w, ind, &d.base, ddsfolder)?;
    if let Some(b) = &d.bound {
        write_bounds_node(w, ind, b, "Bounds");
    }
    if !d.light_attributes.is_empty() {
        w.items(ind, "Lights", &d.light_attributes, |w, i, l| {
            write_light(w, i, l)
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

pub(crate) fn item_nodes<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Vec<Node<'a, 'i>> {
    match child(node, name) {
        Some(c) => children(c, "Item").collect(),
        None => Vec::new(),
    }
}

fn attr_hex_f(n: Node<'_, '_>, a: &str) -> f32 {
    crate::xml::attr_f32(n, a)
}

pub(crate) fn read_light(n: Node<'_, '_>) -> LightAttributes {
    let col = |name: &str, a: &str| {
        child_attr(n, name, a)
            .map(crate::xml::parse_u32)
            .unwrap_or(0) as u8
    };
    let ty = child_string(n, "Type");
    let ty = match ty.trim() {
        "Point" => 1,
        "Spot" => 2,
        "Capsule" => 4,
        s => s.parse::<u32>().unwrap_or(0) as u8,
    };
    LightAttributes {
        position: child_vec3(n, "Position"),
        color_r: col("Colour", "r"),
        color_g: col("Colour", "g"),
        color_b: col("Colour", "b"),
        flashiness: child_u32(n, "Flashiness") as u8,
        intensity: child_f32(n, "Intensity"),
        flags: child_u32(n, "Flags"),
        bone_id: child_u32(n, "BoneId") as u16,
        light_type: ty,
        group_id: child_u32(n, "GroupId") as u8,
        time_flags: child_u32(n, "TimeFlags"),
        falloff: child_f32(n, "Falloff"),
        falloff_exponent: child_f32(n, "FalloffExponent"),
        culling_plane_normal: child_vec3(n, "CullingPlaneNormal"),
        culling_plane_offset: child_f32(n, "CullingPlaneOffset"),
        unknown_45h: child_u32(n, "Unknown45") as u8,
        unknown_46h: child_u32(n, "Unknown46") as u16,
        volume_intensity: child_f32(n, "VolumeIntensity"),
        volume_size_scale: child_f32(n, "VolumeSizeScale"),
        volume_outer_color_r: col("VolumeOuterColour", "r"),
        volume_outer_color_g: col("VolumeOuterColour", "g"),
        volume_outer_color_b: col("VolumeOuterColour", "b"),
        light_hash: child_u32(n, "LightHash") as u8,
        volume_outer_intensity: child_f32(n, "VolumeOuterIntensity"),
        corona_size: child_f32(n, "CoronaSize"),
        volume_outer_exponent: child_f32(n, "VolumeOuterExponent"),
        light_fade_distance: child_u32(n, "LightFadeDistance") as u8,
        shadow_blur: child_u32(n, "ShadowBlur") as u8,
        shadow_fade_distance: child_u32(n, "ShadowFadeDistance") as u8,
        specular_fade_distance: child_u32(n, "SpecularFadeDistance") as u8,
        volumetric_fade_distance: child_u32(n, "VolumetricFadeDistance") as u8,
        shadow_near_clip: child_f32(n, "ShadowNearClip"),
        corona_intensity: child_f32(n, "CoronaIntensity"),
        corona_z_bias: child_f32(n, "CoronaZBias"),
        direction: child_vec3(n, "Direction"),
        tangent: child_vec3(n, "Tangent"),
        cone_inner_angle: child_f32(n, "ConeInnerAngle"),
        cone_outer_angle: child_f32(n, "ConeOuterAngle"),
        extent: child_vec3(n, "Extent"),
        projected_texture_hash: MetaHash(parse_hash(&child_string(n, "ProjectedTextureHash"))),
        ..Default::default()
    }
}

fn read_shader(n: Node<'_, '_>) -> ShaderFx {
    let mut s = ShaderFx {
        name: MetaHash(parse_hash(&child_string(n, "Name"))),
        file_name: MetaHash(parse_hash(&child_string(n, "FileName"))),
        render_bucket: child_u32(n, "RenderBucket") as u8,
        unknown_12h: 32768,
        ..Default::default()
    };
    s.render_bucket_mask = (1u32.wrapping_shl(s.render_bucket as u32)) | 0xFF00;
    if let Some(pn) = child(n, "Parameters") {
        let mut pl = ShaderParametersBlock::default();
        for item in children(pn, "Item") {
            let name = item.attribute("name").unwrap_or("").to_lowercase();
            pl.hashes.push(MetaHash(parse_hash(&name)));
            let mut p = ShaderParameter::default();
            match item.attribute("type").unwrap_or("") {
                "Texture" => {
                    p.data_type = 0;
                    if child(item, "Name").is_some() {
                        let tname = child_string(item, "Name");
                        p.data = ShaderParamValue::Texture(TextureRef {
                            name_hash: MetaHash(joaat_lower(&tname)),
                            name: tname,
                            ..Default::default()
                        });
                    }
                }
                "Vector" => {
                    p.data_type = 1;
                    p.data = ShaderParamValue::Vector(Vec4::new(
                        attr_hex_f(item, "x"),
                        attr_hex_f(item, "y"),
                        attr_hex_f(item, "z"),
                        attr_hex_f(item, "w"),
                    ));
                }
                "Array" => {
                    let vecs: Vec<Vec4> = children(item, "Value")
                        .map(|v| {
                            Vec4::new(
                                attr_hex_f(v, "x"),
                                attr_hex_f(v, "y"),
                                attr_hex_f(v, "z"),
                                attr_hex_f(v, "w"),
                            )
                        })
                        .collect();
                    p.data_type = vecs.len() as u8;
                    p.data = ShaderParamValue::Array(vecs);
                }
                _ => {}
            }
            pl.parameters.push(p);
        }
        for (i, p) in pl.parameters.iter_mut().enumerate() {
            if p.data_type == 0 {
                p.unknown_1h = (i + 2) as u8;
            }
        }
        let mut offset = 160u32;
        for p in pl.parameters.iter_mut().rev() {
            if p.data_type != 0 {
                p.unknown_1h = offset as u8;
                offset += p.data_type as u32;
            }
        }
        s.parameter_count = pl.parameters.len() as u8;
        s.parameter_size = pl.parameters_size();
        s.parameter_data_size = pl.parameters_data_size();
        s.texture_parameters_count = pl.texture_params_count();
        s.parameters_list = pl;
    }
    s
}

fn read_shader_group(n: Node<'_, '_>, ddsfolder: Option<&Path>) -> Result<ShaderGroup> {
    let mut g = ShaderGroup {
        vft: SHADER_GROUP_VFT,
        unknown_4h: 1,
        ..Default::default()
    };
    if let Some(t) = child(n, "TextureDictionary") {
        g.texture_dictionary = Some(read_texture_dict_xml(t, ddsfolder)?);
    }
    g.shaders = item_nodes(n, "Shaders")
        .into_iter()
        .map(read_shader)
        .collect();
    Ok(g)
}

fn read_bone(n: Node<'_, '_>) -> Bone {
    let rot = child_vec4(n, "Rotation");
    let q = Quat::from_xyzw(rot.x, rot.y, rot.z, rot.w);
    let q = if q.length_squared() > 0.0 {
        q.normalize()
    } else {
        Quat::IDENTITY
    };
    let index = crate::xml::child_i32(n, "Index") as i16;
    Bone {
        name: child_string(n, "Name"),
        tag: child_u32(n, "Tag") as u16,
        index,
        index2: index,
        parent_index: crate::xml::child_i32(n, "ParentIndex") as i16,
        next_sibling_index: crate::xml::child_i32(n, "SiblingIndex") as i16,
        flags: parse_flags(&child_string(n, "Flags"), BONE_FLAGS) as u16,
        translation: child_vec3(n, "Translation"),
        rotation: q,
        rotation_raw: rot,
        scale: child_vec3(n, "Scale"),
        transform_unk: child_vec4(n, "TransformUnk"),
        ..Default::default()
    }
}

fn read_skeleton(n: Node<'_, '_>) -> Skeleton {
    let mut s = Skeleton {
        vft: SKELETON_VFT,
        unknown_4h: 1,
        unknown_5ch: 1,
        unknown_1ch: child_u32(n, "Unknown1C"),
        unknown_50h: MetaHash(child_u32(n, "Unknown50")),
        unknown_54h: MetaHash(child_u32(n, "Unknown54")),
        unknown_58h: MetaHash(child_u32(n, "Unknown58")),
        ..Default::default()
    };
    s.bones = item_nodes(n, "Bones").into_iter().map(read_bone).collect();
    s.build_indices();
    s.build_bone_tags();
    s
}

fn read_joints(n: Node<'_, '_>) -> Joints {
    let mut j = Joints::new_default();
    debug_assert_eq!(j.vft, JOINTS_VFT);
    for l in item_nodes(n, "RotationLimits") {
        j.rotation_limits.push(JointRotationLimit::new_default(
            child_u32(l, "BoneId") as u16,
            child_u32(l, "UnknownA") as u16,
            child_vec3(l, "Min"),
            child_vec3(l, "Max"),
        ));
    }
    for l in item_nodes(n, "TranslationLimits") {
        let mut t = JointTranslationLimit {
            bone_id: child_u32(l, "BoneId") as u16 as u32,
            min: child_vec3(l, "Min"),
            max: child_vec3(l, "Max"),
            ..Default::default()
        };
        t.sync_raw();
        j.translation_limits.push(t);
    }
    j
}

fn read_vertex_buffer(n: Node<'_, '_>) -> VertexBuffer {
    let mut vb = VertexBuffer {
        vft: VERTEX_BUFFER_VFT,
        unknown_4h: 1,
        flags: child_u32(n, "Flags") as u16,
        ..Default::default()
    };
    if let Some(ln) = child(n, "Layout") {
        let ty = ln.attribute("type").unwrap_or("");
        let types = DECL_TYPES
            .iter()
            .find(|(_, name)| *name == ty)
            .map(|(v, _)| *v)
            .unwrap_or_else(|| parse_u64(ty));
        let mut flags = 0u32;
        for c in ln.children().filter(|c| c.is_element()) {
            let nm = c.tag_name().name();
            let idx = SEMANTICS
                .iter()
                .position(|s| *s == nm)
                .or_else(|| SEMANTICS.iter().position(|s| s.eq_ignore_ascii_case(nm)));
            if let Some(i) = idx {
                flags |= 1 << i;
            }
        }
        let mut info = VertexDeclaration {
            flags,
            types,
            ..Default::default()
        };
        info.update_count_and_stride();
        vb.vertex_stride = info.stride;
        vb.info = Some(info);
    }
    let dn = child(n, "Data").or_else(|| child(n, "Data2"));
    if let (Some(dn), Some(info)) = (dn, vb.info.as_ref()) {
        let text = inner_text(dn);
        let rows: Vec<Vec<&str>> = text
            .split('\n')
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| l.split([' ', '\t']).filter(|t| !t.is_empty()).collect())
            .collect();
        let stride = info.stride as usize;
        let mut bytes = vec![0u8; rows.len() * stride];
        for (v, row) in rows.iter().enumerate() {
            let mut sind = 0;
            for k in 0..16 {
                if (info.flags >> k) & 1 == 1 {
                    set_vertex_component(info, &mut bytes, v, k, row, &mut sind);
                }
            }
        }
        vb.vertex_count = rows.len() as u32;
        if !rows.is_empty() {
            vb.data = Some(VertexData {
                vertex_stride: stride,
                vertex_count: rows.len(),
                bytes,
            });
        }
    }
    vb
}

fn read_geometry(n: Node<'_, '_>) -> DrawableGeometry {
    let mut g = DrawableGeometry {
        vft: GEOMETRY_VFT,
        unknown_4h: 1,
        shader_id: child_u32(n, "ShaderIndex") as u16,
        aabb: Aabb {
            min: child_vec4(n, "BoundingBoxMin"),
            max: child_vec4(n, "BoundingBoxMax"),
        },
        ..Default::default()
    };
    if let Some(b) = child(n, "BoneIDs") {
        g.bone_ids = inner_text(b)
            .split(',')
            .filter_map(|s| s.trim().parse::<u16>().ok())
            .collect();
    }
    if let Some(v) = child(n, "VertexBuffer") {
        g.vertex_buffer = Some(read_vertex_buffer(v));
    }
    if let Some(i) = child(n, "IndexBuffer") {
        g.index_buffer = Some(IndexBuffer {
            vft: INDEX_BUFFER_VFT,
            unknown_4h: 1,
            indices: raw_u16s(child(i, "Data")),
            ..Default::default()
        });
    }
    g
}

fn read_model(n: Node<'_, '_>) -> DrawableModel {
    let render_mask = child_u32(n, "RenderMask") as u8 as u16;
    let flags = child_u32(n, "Flags") as u8 as u16;
    let has_skin = child_u32(n, "HasSkin") as u8 as u32;
    let bone_index = child_u32(n, "BoneIndex") as u8 as u32;
    let unk1 = child_u32(n, "Unknown1") as u8 as u32;
    let geometries: Vec<DrawableGeometry> = item_nodes(n, "Geometries")
        .into_iter()
        .map(read_geometry)
        .collect();
    let mut m = DrawableModel {
        vft: MODEL_VFT,
        unknown_4h: 1,
        render_mask_flags: render_mask | (flags << 8),
        skeleton_binding: (bone_index << 24) | (has_skin << 8) | unk1,
        ..Default::default()
    };
    m.shader_mapping = geometries.iter().map(|g| g.shader_id).collect();
    // bounds data (outer box first when there is more than one geometry) is rebuilt on write
    m.geometries = geometries;
    m
}

fn read_models(n: Node<'_, '_>, name: &str) -> Vec<DrawableModel> {
    item_nodes(n, name).into_iter().map(read_model).collect()
}

fn render_mask(models: &[DrawableModel]) -> u32 {
    models
        .iter()
        .fold(0u32, |m, x| m | (x.render_mask_flags & 0xFF) as u32)
}

/// Read the fields written by [`write_drawable_base_xml`] into `d` (`DrawableBase.ReadXml`).
pub fn read_drawable_base_xml(
    node: Node<'_, '_>,
    ddsfolder: Option<&Path>,
    d: &mut DrawableBase,
) -> Result<()> {
    d.bounding_center = child_vec3(node, "BoundingSphereCenter");
    d.bounding_sphere_radius = child_f32(node, "BoundingSphereRadius");
    d.bounding_box_min = child_vec3(node, "BoundingBoxMin");
    d.bounding_box_max = child_vec3(node, "BoundingBoxMax");
    d.lod_dist_high = child_f32(node, "LodDistHigh");
    d.lod_dist_med = child_f32(node, "LodDistMed");
    d.lod_dist_low = child_f32(node, "LodDistLow");
    d.lod_dist_vlow = child_f32(node, "LodDistVlow");
    let fh = child_u32(node, "FlagsHigh") & 0xFF;
    let fm = child_u32(node, "FlagsMed") & 0xFF;
    let fl = child_u32(node, "FlagsLow") & 0xFF;
    let fv = child_u32(node, "FlagsVlow") & 0xFF;
    if let Some(n) = child(node, "ShaderGroup") {
        d.shader_group = Some(read_shader_group(n, ddsfolder)?);
    }
    if let Some(n) = child(node, "Skeleton") {
        d.skeleton = Some(read_skeleton(n));
    }
    if let Some(n) = child(node, "Joints") {
        d.joints = Some(read_joints(n));
    }
    let mut models = DrawableModels {
        high: read_models(node, "DrawableModelsHigh"),
        med: read_models(node, "DrawableModelsMedium"),
        low: read_models(node, "DrawableModelsLow"),
        vlow: read_models(node, "DrawableModelsVeryLow"),
        extra: read_models(node, "DrawableModelsX"),
        present: [false; 5],
    };
    // like ReadItemArray, a list without items is null
    models.present = [
        !models.high.is_empty(),
        !models.med.is_empty(),
        !models.low.is_empty(),
        !models.vlow.is_empty(),
        !models.extra.is_empty(),
    ];
    // BuildRenderMasks: the models' render masks go into bits 8..15
    d.render_mask_flags_high = fh | (render_mask(&models.high) << 8);
    d.render_mask_flags_med = fm | (render_mask(&models.med) << 8);
    d.render_mask_flags_low = fl | (render_mask(&models.low) << 8);
    d.render_mask_flags_vlow = fv | (render_mask(&models.vlow) << 8);
    d.models = models;
    d.file_base.vft = DRAWABLE_VFT;
    Ok(())
}

/// A [`DrawableBase`] with the defaults CodeWalker uses for objects created from XML.
pub(crate) fn new_base() -> DrawableBase {
    let mut b = DrawableBase::default();
    b.file_base.vft = DRAWABLE_VFT;
    b.file_base.unknown = 1;
    b.unknown_3ch = 0x7f80_0001;
    b.unknown_4ch = 0x7f80_0001;
    b
}

/// Read a [`Drawable`] from the node holding its fields (`Drawable.ReadXml`).
pub fn read_drawable_node(node: Node<'_, '_>, ddsfolder: Option<&Path>) -> Result<Drawable> {
    let mut d = Drawable {
        base: new_base(),
        name: child_string(node, "Name"),
        ..Default::default()
    };
    read_drawable_base_xml(node, ddsfolder, &mut d.base)?;
    if let Some(b) = child(node, "Bounds") {
        d.bound = Some(read_bounds_node(b)?);
    }
    d.light_attributes = item_nodes(node, "Lights")
        .into_iter()
        .map(read_light)
        .collect();
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// Documents
// ---------------------------------------------------------------------------------------------

/// Export a parsed [`Drawable`] as an XML document (`YdrXml.GetXml`).
pub fn drawable_to_xml(d: &Drawable, textures_out: Option<&Path>) -> Result<String> {
    let mut w = XmlWriter::with_header();
    w.open(0, "Drawable");
    write_drawable_node(&mut w, 1, d, textures_out)?;
    w.close(0, "Drawable");
    Ok(w.finish())
}

/// Export a parsed [`DrawableDictionary`] as an XML document (`YddXml.GetXml`).
pub fn drawable_dict_to_xml(d: &DrawableDictionary, textures_out: Option<&Path>) -> Result<String> {
    let mut w = XmlWriter::with_header();
    w.open(0, "DrawableDictionary");
    for dr in &d.drawables {
        w.open(1, "Item");
        write_drawable_node(&mut w, 2, dr, textures_out)?;
        w.close(1, "Item");
    }
    w.close(0, "DrawableDictionary");
    Ok(w.finish())
}

/// `YdrXml.GetXml`: export a `.ydr` resource as XML; embedded textures are written as `.dds`
/// files into `textures_out`.
pub fn ydr_to_xml(raw: &RawResource, textures_out: Option<&Path>) -> Result<String> {
    let mut d = Drawable::from_resource(raw)?;
    if is_gen9(raw) {
        d.base.expand_gen9_vertices();
    }
    drawable_to_xml(&d, textures_out)
}

/// `YddXml.GetXml`: export a `.ydd` resource as XML.
pub fn ydd_to_xml(raw: &RawResource, textures_out: Option<&Path>) -> Result<String> {
    let mut d = DrawableDictionary::from_resource(raw)?;
    if is_gen9(raw) {
        for dr in &mut d.drawables {
            dr.base.expand_gen9_vertices();
        }
    }
    drawable_dict_to_xml(&d, textures_out)
}

/// `XmlYdr.GetYdr`: parse XML into a [`Drawable`].
pub fn xml_to_drawable(xml: &str, textures_dir: Option<&Path>) -> Result<Drawable> {
    let doc = parse_doc(xml)?;
    read_drawable_node(doc.root_element(), textures_dir)
}

/// `XmlYdd.GetYdd`: parse XML into a [`DrawableDictionary`]. The drawables are ordered by their
/// name hash (stable), which the game's binary search needs (CodeWalker keeps the XML order).
pub fn xml_to_drawable_dict(xml: &str, textures_dir: Option<&Path>) -> Result<DrawableDictionary> {
    let doc = parse_doc(xml)?;
    let root = doc.root_element();
    let mut items: Vec<(u32, Drawable)> = Vec::new();
    for item in children(root, "Item") {
        let d = read_drawable_node(item, textures_dir)?;
        items.push((parse_hash(&d.name), d));
    }
    items.sort_by_key(|(h, _)| *h);
    let mut dict = DrawableDictionary::new_empty();
    for (h, d) in items {
        dict.hashes.push(h);
        dict.drawables.push(d);
    }
    Ok(dict)
}

/// `XmlYdr` + save: XML → `.ydr` file bytes.
pub fn xml_to_ydr(xml: &str, textures_dir: Option<&Path>) -> Result<Vec<u8>> {
    xml_to_drawable(xml, textures_dir)?
        .to_resource_bytes()
        .context("building ydr")
}

/// `XmlYdd` + save: XML → `.ydd` file bytes.
pub fn xml_to_ydd(xml: &str, textures_dir: Option<&Path>) -> Result<Vec<u8>> {
    xml_to_drawable_dict(xml, textures_dir)?
        .to_resource_bytes()
        .context("building ydd")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::parse_rsc7;
    use crate::drawable::tests::build_ydr;
    use cw_core::glam::Vec3;

    /// The global name index is shared with parallel tests, so hash names may print either as
    /// a name or as `hash_XXXXXXXX`; drop those lines before comparing.
    fn strip_hash_names(xml: &str) -> Vec<&str> {
        xml.lines()
            .filter(|l| {
                !l.contains("<Name>")
                    && !l.contains("<FileName>")
                    && !l.contains("ProjectedTextureHash")
            })
            .collect()
    }

    #[test]
    fn synthetic_ydr_xml_roundtrip() {
        let raw = build_ydr();
        let xml = ydr_to_xml(&raw, None).unwrap();
        assert!(xml.contains("<Drawable>"));
        assert!(xml.contains("<Layout type=\"GTAV1\">"));
        let bytes = xml_to_ydr(&xml, None).unwrap();
        let raw2 = parse_rsc7(&bytes).unwrap();
        let a = Drawable::from_resource(&raw).unwrap();
        let b = Drawable::from_resource(&raw2).unwrap();
        assert_eq!(a.name, b.name);
        assert_eq!(a.models.high.len(), b.models.high.len());
        let (ga, gb) = (
            &a.models.high[0].geometries[0],
            &b.models.high[0].geometries[0],
        );
        assert_eq!(
            ga.vertex_buffer
                .as_ref()
                .unwrap()
                .data
                .as_ref()
                .unwrap()
                .bytes,
            gb.vertex_buffer
                .as_ref()
                .unwrap()
                .data
                .as_ref()
                .unwrap()
                .bytes
        );
        assert_eq!(
            ga.index_buffer.as_ref().unwrap().indices,
            gb.index_buffer.as_ref().unwrap().indices
        );
        assert_eq!(a.light_attributes.len(), b.light_attributes.len());
        assert_eq!(
            a.skeleton.as_ref().unwrap().bones.len(),
            b.skeleton.as_ref().unwrap().bones.len()
        );
        // the XML of the re-imported drawable is identical
        let xml2 = drawable_to_xml(&b, None).unwrap();
        assert_eq!(strip_hash_names(&xml), strip_hash_names(&xml2));
    }

    #[test]
    fn synthetic_ydd_xml_roundtrip() {
        let d = Drawable::from_resource(&build_ydr()).unwrap();
        let mut dd = DrawableDictionary::new_empty();
        dd.hashes.push(joaat_lower(&d.name));
        dd.drawables.push(d);
        let xml = drawable_dict_to_xml(&dd, None).unwrap();
        let dd2 = xml_to_drawable_dict(&xml, None).unwrap();
        assert_eq!(dd2.drawables.len(), 1);
        assert_eq!(
            strip_hash_names(&drawable_dict_to_xml(&dd2, None).unwrap()),
            strip_hash_names(&xml)
        );
        let _ = vec3_xml(Vec3::ZERO);
    }
}
