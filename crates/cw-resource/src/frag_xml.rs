//! Fragment (`.yft`) XML export and import: port of `FragType.WriteXml/ReadXml` (and the XML
//! methods of the types it contains) and `YftXml` / `XmlYft` of CodeWalker.
//!
//! The XML does not keep CodeWalker's unknown/derived fields: they are rebuilt on import the
//! way CodeWalker does it (`BuildChildrenData`, `BuildGroupsData`, `BuildOffsets`, ...), and the
//! child drawables get the parent's skeleton and the composite bound children assigned
//! (`AssignChildrenSkeletonsAndBounds`). See [`crate::frag_write`] for how these shared objects
//! are written back.

use std::path::Path;

use cw_core::error::ResultExt;
use cw_core::glam::{Mat4, Vec3, Vec4};
use cw_core::{RawResource, Result};

use crate::bounds::{Bounds, BoundsData};
use crate::bounds_xml::{BoundsXmlCtx, read_bounds_node_in, write_bounds_node_in};
use crate::drawable_xml::{
    item_nodes, read_drawable_base_xml, read_layout_xml, read_light, write_drawable_base_xml_ex,
    write_layout_xml, write_light,
};
use crate::frag::*;
use crate::frag_write::{FRAG_GROUP_NAMES_UNK_VFT, FRAG_TYPE_VFT, SHARED_POINTER};
use crate::vertex::VertexDeclaration;
use crate::xml::{
    Node, XmlWriter, attr_u32, child, child_f32, child_matrix, child_string, child_u32, child_vec3,
    child_vec4, children, f32_str, parse_doc, raw_bytes, raw_f32s, raw_u16s, raw_u32s, raw_vec4s,
    vec4_str, xml_escape,
};

/// Bounds inside fragments (`Bounds.Owner` is a fragment type).
const FRAG_CTX: BoundsXmlCtx = BoundsXmlCtx {
    is_child: false,
    owner_is_fragment: true,
};

fn fstr(f: &f32) -> String {
    f32_str(*f)
}

fn ustr<T: std::fmt::Display>(v: &T) -> String {
    v.to_string()
}

// ---------------------------------------------------------------------------------------------
// Documents
// ---------------------------------------------------------------------------------------------

/// `YftXml.GetXml`: export a `.yft` resource as XML. Embedded textures are written as `.dds`
/// files into `textures_out`.
pub fn yft_to_xml(raw: &RawResource, textures_out: Option<&Path>) -> Result<String> {
    let mut f = FragType::from_resource(raw)?;
    if f.gen9 {
        f.expand_gen9_vertices();
    }
    let mut w = XmlWriter::with_header();
    w.open(0, "Fragment");
    write_frag_xml(&mut w, 1, &f, textures_out)?;
    w.close(0, "Fragment");
    Ok(w.finish())
}

/// `XmlYft.GetYft` + save: XML to `.yft` file bytes.
pub fn xml_to_yft(xml: &str, textures_dir: Option<&Path>) -> Result<Vec<u8>> {
    let doc = parse_doc(xml)?;
    let f = read_frag_xml(doc.root_element(), textures_dir)?;
    f.to_resource_bytes().context("building yft")
}

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

/// The drawables that are children of the parent drawable (`OwnerDrawable != null`): CodeWalker
/// does not export their skeleton and bounds.
fn children_are_owned(f: &FragType) -> bool {
    f.physics_lod_group.is_some() && f.parent_drawable().is_some()
}

fn write_frag_drawable(
    w: &mut XmlWriter,
    ind: usize,
    tag: &str,
    d: &FragDrawable,
    dds: Option<&Path>,
    owned: bool,
) -> Result<()> {
    w.open(ind, tag);
    let i = ind + 1;
    w.string(i, "Name", &xml_escape(&d.name));
    w.raw_array(i, "Matrix", &d.frag_matrix.to_floats(), fstr, 3);
    if !d.frag_matrices.is_empty() {
        w.open(
            i,
            &format!("Matrices capacity=\"{}\"", d.frag_matrices.len()),
        );
        let cnt = d.frag_matrices.len().min(d.frag_matrices_count as usize);
        for k in 0..cnt {
            let id = d.frag_matrices_inds.get(k).copied().unwrap_or(0);
            w.open(i + 1, &format!("Item id=\"{id}\""));
            w.raw_array_content(i + 2, &d.frag_matrices[k].to_floats(), fstr, 3);
            w.close(i + 1, "Item");
        }
        w.close(i, "Matrices");
    }
    write_drawable_base_xml_ex(w, i, &d.base, dds, owned)?;
    if !owned && let Some(b) = &d.bound {
        write_bounds_node_in(w, i, Some(b), "Bounds", FRAG_CTX);
    }
    w.close(ind, tag);
    Ok(())
}

fn write_bone_transforms(w: &mut XmlWriter, ind: usize, b: &FragBoneTransforms) {
    let tag = format!("BoneTransforms unk=\"{}\"", b.unknown_12h);
    if b.items.is_empty() {
        w.self_closing(ind, &tag);
        return;
    }
    w.open(ind, &tag);
    for it in &b.items {
        w.open(ind + 1, "Item");
        let a: Vec<f32> = it.iter().flat_map(|v| v.to_array()).collect();
        w.raw_array_content(ind + 2, &a, fstr, 4);
        w.close(ind + 1, "Item");
    }
    w.close(ind, "BoneTransforms");
}

fn write_glass_window(w: &mut XmlWriter, ind: usize, g: &FragGlassWindow) {
    w.value(ind, "Flags", g.flags);
    w.open(ind, "Projection");
    let p: Vec<f32> = g
        .projection_rows
        .iter()
        .flat_map(|v| v.to_array())
        .collect();
    w.raw_array_content(ind + 1, &p, fstr, 3);
    w.close(ind, "Projection");
    for (i, name) in ["UnkFloat13", "UnkFloat14", "UnkFloat15", "UnkFloat16"]
        .iter()
        .enumerate()
    {
        w.value_f32(ind, name, g.unknown_floats_30h[i]);
    }
    w.value_f32(ind, "Thickness", g.thickness);
    w.value_f32(ind, "UnkFloat18", g.unknown_floats_58h[0]);
    w.value_f32(ind, "UnkFloat19", g.unknown_floats_58h[1]);
    w.vec3(ind, "Tangent", g.tangent);
    write_layout_xml(w, ind, &g.vertex_declaration);
}

fn read_glass_window(n: Node<'_, '_>) -> FragGlassWindow {
    let mut g = FragGlassWindow::new_default();
    g.flags = child_u32(n, "Flags") as u16;
    let p = raw_f32s(child(n, "Projection"));
    if p.len() == 9 {
        for i in 0..3 {
            g.projection_rows[i] = Vec3::new(p[i * 3], p[i * 3 + 1], p[i * 3 + 2]);
        }
    }
    g.unknown_floats_30h = [
        child_f32(n, "UnkFloat13"),
        child_f32(n, "UnkFloat14"),
        child_f32(n, "UnkFloat15"),
        child_f32(n, "UnkFloat16"),
    ];
    g.thickness = child_f32(n, "Thickness");
    g.unknown_floats_58h = [child_f32(n, "UnkFloat18"), child_f32(n, "UnkFloat19")];
    g.tangent = child_vec3(n, "Tangent");
    g.vertex_declaration = match child(n, "Layout") {
        Some(l) => read_layout_xml(l),
        None => {
            // `CreateVertexDeclaration`: GTAV4 / PNCTT
            let mut vd = VertexDeclaration {
                types: 0xAA111111_11111199,
                flags: 0x7F,
                ..Default::default()
            };
            vd.update_count_and_stride();
            vd
        }
    };
    g
}

/// `WindowShatterMapRow.WriteLine`.
fn write_shatter_row(w: &mut XmlWriter, r: &WindowShatterMapRow, width: usize) {
    let mut cpos = 0usize;
    if let Some(d1) = &r.data1 {
        for _ in 0..r.start1 {
            w.sb.push_str("##");
        }
        for b in d1 {
            w.sb.push_str(&format!("{b:02X}"));
        }
        cpos = r.start1 as usize + d1.len();
    }
    if let Some(d2) = &r.data2 {
        for _ in cpos..r.start2 as usize {
            w.sb.push_str("--");
        }
        for b in d2 {
            w.sb.push_str(&format!("{b:02X}"));
        }
        cpos = r.start2 as usize + d2.len();
    }
    for _ in cpos..width {
        w.sb.push_str("##");
    }
    w.sb.push_str("\r\n");
}

/// `WindowShatterMapRow.ReadLine` (including its quirks).
fn read_shatter_row(s: &str) -> WindowShatterMapRow {
    let mut d1: Vec<u8> = Vec::new();
    let mut d2: Vec<u8> = Vec::new();
    let (mut b1, mut b2) = (false, false);
    let (mut s1, mut s2, mut e1, mut e2) = (0i32, 255i32, 0i32, 0i32);
    let bytes = s.as_bytes();
    let l = bytes.len() / 2;
    for i in 0..l {
        let sc = &s[i * 2..i * 2 + 2];
        if sc == "##" {
            if !b1 {
                s1 = i as i32 + 1;
            } else {
                break;
            }
        } else if sc == "--" {
            s2 = i as i32 + 1;
            b2 = true;
        } else {
            b1 = true;
            let val = u8::from_str_radix(sc, 16).unwrap_or(0);
            if b2 {
                d2.push(val);
                e2 = i as i32;
            } else {
                d1.push(val);
                e1 = i as i32;
                if val == 255 && i == 0 {
                    s2 = i as i32 + 1;
                    b2 = true;
                }
            }
        }
    }
    WindowShatterMapRow {
        start1: s1 as u8,
        start2: s2 as u8,
        end1: e1 as u8,
        end2: e2 as u8,
        data1: (!d1.is_empty()).then_some(d1),
        data2: (!d2.is_empty()).then_some(d2),
    }
}

fn write_vehicle_window(w: &mut XmlWriter, ind: usize, v: &FragVehicleGlassWindow) {
    w.value(ind, "ItemID", v.item_id);
    w.value(ind, "UnkUshort1", v.unk_ushort1);
    w.value(ind, "UnkUshort4", v.unk_ushort4);
    w.value(ind, "UnkUshort5", v.unk_ushort5);
    w.open(ind, "Projection");
    w.raw_array_content(ind + 1, &v.projection.to_cols_array(), fstr, 4);
    w.close(ind, "Projection");
    w.value_f32(ind, "UnkFloat17", v.unk_float17);
    w.value_f32(ind, "UnkFloat18", v.unk_float18);
    w.value_f32(ind, "CracksTextureTiling", v.cracks_texture_tiling);
    if let Some(m) = &v.shatter_map {
        w.open(ind, "ShatterMap");
        for r in m {
            w.indent(ind + 1);
            write_shatter_row(w, r, v.shatter_map_width as usize);
        }
        w.close(ind, "ShatterMap");
    }
}

fn read_vehicle_window(n: Node<'_, '_>) -> FragVehicleGlassWindow {
    let mut v = FragVehicleGlassWindow {
        item_id: child_u32(n, "ItemID") as u16,
        unk_ushort1: child_u32(n, "UnkUshort1") as u16,
        unk_ushort4: child_u32(n, "UnkUshort4") as u16,
        unk_ushort5: child_u32(n, "UnkUshort5") as u16,
        projection: child_matrix(n, "Projection"),
        unk_float17: child_f32(n, "UnkFloat17"),
        unk_float18: child_f32(n, "UnkFloat18"),
        cracks_texture_tiling: child_f32(n, "CracksTextureTiling"),
        ..Default::default()
    };
    if let Some(sm) = child(n, "ShatterMap") {
        let text = crate::xml::inner_text(sm);
        let rows: Vec<WindowShatterMapRow> = text
            .trim()
            .split('\n')
            .map(|l| read_shatter_row(l.trim()))
            .collect();
        v.shatter_map = Some(rows);
    }
    v.build_offsets();
    v
}

fn write_transforms(w: &mut XmlWriter, ind: usize, t: &FragPhysTransforms) {
    for m in &t.matrices {
        w.open(ind, "Item");
        w.raw_array_content(ind + 1, &m.to_cols_array(), fstr, 4);
        w.close(ind, "Item");
    }
}

fn write_articulated(w: &mut XmlWriter, ind: usize, a: &FragPhysArticulatedBodyType) {
    w.raw_array(ind, "ItemIndices", &a.item_indices, ustr, 22);
    w.raw_array(ind, "ItemFlags", &a.item_flags, ustr, 22);
    if !a.unknown_vectors.is_empty() {
        w.raw_array(
            ind,
            "UnknownVectors",
            &a.unknown_vectors,
            |v| vec4_str(*v),
            1,
        );
    }
    w.open(ind, "Joints");
    for j in &a.joints {
        match j {
            Some(j) => {
                w.open(ind + 1, &format!("Item type=\"{}\"", j.type_name()));
                w.value(ind + 2, "FragIndex1", j.frag_index1);
                w.value(ind + 2, "FragIndex2", j.frag_index2);
                w.value_f32(ind + 2, "Unknown10", j.unknown_10h);
                for (k, name) in [
                    "Unknown20",
                    "Unknown30",
                    "Unknown40",
                    "Unknown50",
                    "Unknown60",
                    "Unknown70",
                    "Unknown80",
                    "Unknown90",
                    "UnknownA0",
                ]
                .iter()
                .enumerate()
                {
                    w.vec4(
                        ind + 2,
                        name,
                        j.vectors.get(k).copied().unwrap_or(Vec4::ZERO),
                    );
                }
                w.close(ind + 1, "Item");
            }
            None => w.self_closing(ind + 1, "Item"),
        }
    }
    w.close(ind, "Joints");
}

fn write_archetype(w: &mut XmlWriter, ind: usize, a: &FragPhysArchetype) {
    w.string(ind, "Name", &xml_escape(&a.name));
    w.value_f32(ind, "Mass", a.mass);
    w.value_f32(ind, "MassInv", a.mass_inv);
    w.value_f32(ind, "Unknown48", a.unknown_floats_48h[0]);
    w.value_f32(ind, "Unknown4C", a.unknown_floats_48h[1]);
    w.value_f32(ind, "Unknown50", a.unknown_floats_48h[2]);
    w.value_f32(ind, "Unknown54", a.unknown_floats_48h[3]);
    w.vec3(ind, "InertiaTensor", a.inertia_tensor);
    w.vec3(ind, "InertiaTensorInv", a.inertia_tensor_inv);
    if let Some(b) = &a.bound {
        write_bounds_node_in(w, ind, Some(b), "Bounds", FRAG_CTX);
    }
}

fn write_group(w: &mut XmlWriter, ind: usize, g: &FragPhysTypeGroup) {
    w.string(ind, "Name", &xml_escape(&g.name));
    w.value(ind, "ParentIndex", g.parent_index);
    w.value(ind, "GlassWindowIndex", g.glass_window_index);
    w.value(ind, "GlassFlags", g.glass_flags);
    for (name, v) in [
        ("Strength", g.strength),
        ("ForceTransmissionScaleUp", g.force_transmission_scale_up),
        (
            "ForceTransmissionScaleDown",
            g.force_transmission_scale_down,
        ),
        ("JointStiffness", g.joint_stiffness),
        ("MinSoftAngle1", g.min_soft_angle1),
        ("MaxSoftAngle1", g.max_soft_angle1),
        ("MaxSoftAngle2", g.max_soft_angle2),
        ("MaxSoftAngle3", g.max_soft_angle3),
        ("RotationSpeed", g.rotation_speed),
        ("RotationStrength", g.rotation_strength),
        ("RestoringStrength", g.restoring_strength),
        ("RestoringMaxTorque", g.restoring_max_torque),
        ("LatchStrength", g.latch_strength),
        ("Mass", g.mass),
        ("MinDamageForce", g.min_damage_force),
        ("DamageHealth", g.damage_health),
    ] {
        w.value_f32(ind, name, v);
    }
    for (i, name) in [
        "UnkFloat5C",
        "UnkFloat60",
        "UnkFloat64",
        "UnkFloat68",
        "UnkFloat6C",
        "UnkFloat70",
        "UnkFloat74",
        "UnkFloat78",
    ]
    .iter()
    .enumerate()
    {
        w.value_f32(ind, name, g.unknown_floats_5ch[i]);
    }
    w.value_f32(ind, "UnkFloatA8", g.unk_float_a8);
}

fn write_child(
    w: &mut XmlWriter,
    ind: usize,
    c: &FragPhysTypeChild,
    dds: Option<&Path>,
    owned: bool,
) -> Result<()> {
    w.value(ind, "GroupIndex", c.group_index);
    w.value(ind, "BoneTag", c.bone_tag);
    w.value_f32(ind, "PristineMass", c.pristine_mass);
    w.value_f32(ind, "DamagedMass", c.damaged_mass);
    w.value_f32(ind, "UnkFloat", c.unk_float_from_parent);
    w.vec4(ind, "UnkVec", c.unk_vec_from_parent);
    w.vec4(ind, "InertiaTensor", c.inertia_tensor_from_parent);
    if c.evt_set.is_some() {
        w.self_closing(ind, "EventSet");
    }
    if let Some(d) = &c.drawable1 {
        write_frag_drawable(w, ind, "Drawable", d, dds, owned)?;
    }
    if let Some(d) = &c.drawable2 {
        write_frag_drawable(w, ind, "Drawable2", d, dds, owned)?;
    }
    Ok(())
}

fn write_lod(
    w: &mut XmlWriter,
    ind: usize,
    l: &FragPhysicsLOD,
    dds: Option<&Path>,
    owned: bool,
) -> Result<()> {
    w.value_f32(ind, "Unknown14", l.unknown_14h);
    w.value_f32(ind, "Unknown18", l.unknown_18h);
    w.value_f32(ind, "Unknown1C", l.unknown_1ch);
    w.vec3(ind, "PositionOffset", l.position_offset);
    w.vec3(ind, "Unknown40", l.unknown_40h);
    w.vec3(ind, "Unknown50", l.unknown_50h);
    for (i, name) in [
        "DampingLinearC",
        "DampingLinearV",
        "DampingLinearV2",
        "DampingAngularC",
        "DampingAngularV",
        "DampingAngularV2",
    ]
    .iter()
    .enumerate()
    {
        w.vec3(ind, name, l.damping[i]);
    }
    if let Some(a) = &l.archetype1 {
        w.open(ind, "Archetype");
        write_archetype(w, ind + 1, a);
        w.close(ind, "Archetype");
    }
    if let Some(a) = &l.archetype2 {
        w.open(ind, "Archetype2");
        write_archetype(w, ind + 1, a);
        w.close(ind, "Archetype2");
    }
    if let Some(a) = &l.articulated_body {
        w.open(ind, "ArticulatedBody");
        write_articulated(w, ind + 1, a);
        w.close(ind, "ArticulatedBody");
    }
    if let Some(t) = &l.frag_transforms {
        w.open(ind, "Transforms");
        write_transforms(w, ind + 1, t);
        w.close(ind, "Transforms");
    }
    if !l.groups.is_empty() {
        w.items(ind, "Groups", &l.groups, write_group);
    }
    if !l.children.is_empty() {
        w.open(ind, "Children");
        for c in &l.children {
            w.open(ind + 1, "Item");
            write_child(w, ind + 2, c, dds, owned)?;
            w.close(ind + 1, "Item");
        }
        w.close(ind, "Children");
    }
    if !l.unknown_data1.is_empty() {
        w.raw_array(ind, "UnknownData1", &l.unknown_data1, ustr, 10);
    }
    if !l.unknown_data2.is_empty() {
        w.raw_array(ind, "UnknownData2", &l.unknown_data2, ustr, 10);
    }
    Ok(())
}

fn write_morph_data(w: &mut XmlWriter, ind: usize, m: &MorphData) {
    w.value(ind, "Unknown180", f32_str(m.unknown_180h as f32));
    let v4 = |w: &mut XmlWriter, name: &str, a: &[Vec4]| {
        if !a.is_empty() {
            w.raw_array(ind, name, a, |v| vec4_str(*v), 1);
        }
    };
    let u16s = |w: &mut XmlWriter, name: &str, a: &[u16]| {
        if !a.is_empty() {
            w.raw_array(ind, name, a, ustr, 10);
        }
    };
    v4(w, "Unknown50", &m.unknown_50h);
    u16s(w, "Unknown60", &m.unknown_60h);
    u16s(w, "Unknown70", &m.unknown_70h);
    u16s(w, "Unknown80", &m.unknown_80h);
    u16s(w, "Unknown90", &m.unknown_90h);
    v4(w, "UnknownA0", &m.unknown_a0h);
    u16s(w, "UnknownB0", &m.unknown_b0h);
    u16s(w, "UnknownC0", &m.unknown_c0h);
    u16s(w, "UnknownD0", &m.unknown_d0h);
    u16s(w, "UnknownE0", &m.unknown_e0h);
    u16s(w, "Unknown150", &m.unknown_150h);
    u16s(w, "Unknown160", &m.unknown_160h);
}

fn write_bridge(w: &mut XmlWriter, ind: usize, b: &ClothBridgeSimGfx) {
    w.value(ind, "VertexCount", b.vertex_count);
    w.value(ind, "Unknown14", b.unknown_14h);
    w.value(ind, "Unknown18", b.unknown_18h);
    let f = |w: &mut XmlWriter, name: &str, a: &[f32]| {
        if !a.is_empty() {
            w.raw_array(ind, name, a, fstr, 10);
        }
    };
    let u = |w: &mut XmlWriter, name: &str, a: &[u32]| {
        if !a.is_empty() {
            w.raw_array(ind, name, a, ustr, 10);
        }
    };
    let s = |w: &mut XmlWriter, name: &str, a: &[u16]| {
        if !a.is_empty() {
            w.raw_array(ind, name, a, ustr, 10);
        }
    };
    f(w, "Unknown20", &b.unknown_20h);
    f(w, "Unknown30", &b.unknown_30h);
    f(w, "Unknown40", &b.unknown_40h);
    f(w, "Unknown60", &b.unknown_60h);
    u(w, "Unknown70", &b.unknown_70h);
    u(w, "Unknown80", &b.unknown_80h);
    f(w, "UnknownA0", &b.unknown_a0h);
    u(w, "UnknownB0", &b.unknown_b0h);
    u(w, "UnknownC0", &b.unknown_c0h);
    s(w, "UnknownE0", &b.unknown_e0h);
    s(w, "UnknownF0", &b.unknown_f0h);
    s(w, "Unknown100", &b.unknown_100h);
    u(w, "Unknown128", &b.unknown_128h);
}

fn write_verlet(w: &mut XmlWriter, ind: usize, v: &VerletCloth) {
    w.vec3(ind, "BBMin", v.bb_min);
    w.vec3(ind, "BBMax", v.bb_max);
    w.value(ind, "Unknown3C", v.unknown_3ch);
    w.value(ind, "Unknown4C", v.unknown_4ch);
    w.value_f32(ind, "Unknown50", v.unknown_50h);
    w.value_f32(ind, "UnknownA8", v.unknown_a8h);
    w.value_f32(ind, "UnknownAC", v.unknown_ach);
    w.value(ind, "UnknownE8", v.unknown_e8h);
    w.value(ind, "UnknownFA", v.unknown_fah);
    w.value(ind, "Unknown148", v.unknown_148h);
    w.value_f32(ind, "Unknown158", v.unknown_158h);
    if v.unknown_140h_data.is_some() {
        w.self_closing(ind, "Unknown140");
    }
    if v.behavior.is_some() {
        w.self_closing(ind, "Behaviour");
    }
    if !v.vertices.is_empty() {
        w.raw_array(ind, "Vertices", &v.vertices, |x| vec4_str(*x), 1);
    }
    if !v.vertices2.is_empty() {
        w.raw_array(ind, "Vertices2", &v.vertices2, |x| vec4_str(*x), 1);
    }
    for (name, list) in [
        ("Constraints", &v.constraints),
        ("Constraints2", &v.constraints2),
    ] {
        if !list.is_empty() {
            w.items(ind, name, list, |w, i, c| {
                w.value(i, "Unknown0", c.unknown_0h);
                w.value(i, "Unknown2", c.unknown_2h);
                w.value_f32(i, "Unknown4", c.unknown_4h);
                w.value_f32(i, "Unknown8", c.unknown_8h);
                w.value_f32(i, "UnknownC", c.unknown_ch);
            });
        }
    }
    if let Some(b) = &v.bound {
        // the owner is the cloth, not a fragment type
        write_bounds_node_in(w, ind, Some(b), "Bounds", BoundsXmlCtx::default());
    }
}

fn write_controller(w: &mut XmlWriter, ind: usize, c: &ClothController) {
    w.string(ind, "Name", &xml_escape(&c.name));
    w.value(ind, "Type", c.cloth_type);
    w.value_f32(ind, "Unknown78", c.unknown_78h);
    if let Some(b) = &c.bridge_sim_gfx {
        w.open(ind, "BridgeSimGfx");
        write_bridge(w, ind + 1, b);
        w.close(ind, "BridgeSimGfx");
    }
    if let Some(m) = &c.morph_controller {
        w.open(ind, "MorphController");
        for (name, d) in [
            ("Unknown18", &m.data18),
            ("Unknown20", &m.data20),
            ("Unknown28", &m.data28),
        ] {
            if let Some(d) = d {
                w.open(ind + 1, name);
                write_morph_data(w, ind + 2, d);
                w.close(ind + 1, name);
            }
        }
        w.close(ind, "MorphController");
    }
    for (name, v) in [
        ("VerletCloth1", &c.verlet_cloth1),
        ("VerletCloth2", &c.verlet_cloth2),
        ("VerletCloth3", &c.verlet_cloth3),
    ] {
        if let Some(v) = v {
            w.open(ind, name);
            write_verlet(w, ind + 1, v);
            w.close(ind, name);
        }
    }
}

fn write_env_cloth(
    w: &mut XmlWriter,
    ind: usize,
    c: &EnvironmentCloth,
    f: &FragType,
    dds: Option<&Path>,
) -> Result<()> {
    w.value(ind, "Unknown78", c.unknown_78h);
    if !c.unknown_data.is_empty() {
        w.raw_array(ind, "UnknownData", &c.unknown_data, ustr, 10);
    }
    if let Some(k) = &c.controller {
        w.open(ind, "Controller");
        write_controller(w, ind + 1, k);
        w.close(ind, "Controller");
    }
    if let Some(t) = &c.instance_tuning {
        w.open(ind, "InstanceTuning");
        w.value_f32(ind + 1, "Unknown10", t.unknown_10h);
        w.value_f32(ind + 1, "Unknown14", t.unknown_14h);
        w.value_f32(ind + 1, "Unknown20", t.unknown_20h);
        w.value_f32(ind + 1, "Unknown24", t.unknown_24h);
        w.value_f32(ind + 1, "Unknown28", t.unknown_28h);
        w.value_f32(ind + 1, "Unknown2C", t.unknown_2ch);
        w.value(ind + 1, "Flags", t.flags);
        w.value_f32(ind + 1, "Unknown34", t.unknown_34h);
        w.value_f32(ind + 1, "Unknown38", t.unknown_38h);
        w.value(ind + 1, "Unknown3C", t.unknown_3ch);
        w.close(ind, "InstanceTuning");
    }
    let d = match c.drawable {
        ClothDrawable::None => None,
        ClothDrawable::Main => f.drawable.as_ref(),
        ClothDrawable::Cloth => f.drawable_cloth.as_ref(),
    };
    if let Some(d) = d {
        write_frag_drawable(w, ind, "Drawable", d, dds, false)?;
    }
    Ok(())
}

/// `FragType.WriteXml`: write the fields of a fragment (the content of the `<Fragment>`
/// element) at indentation `ind`.
pub fn write_frag_xml(
    w: &mut XmlWriter,
    ind: usize,
    f: &FragType,
    dds: Option<&Path>,
) -> Result<()> {
    w.string(ind, "Name", &xml_escape(&f.name));
    w.vec3(ind, "BoundingSphereCenter", f.bounding_sphere_center);
    w.value_f32(ind, "BoundingSphereRadius", f.bounding_sphere_radius);
    w.value(ind, "UnknownB0", f.unknown_b0h[0]);
    w.value(ind, "UnknownB8", f.unknown_b0h[2]);
    w.value(ind, "UnknownBC", f.unknown_b0h[3]);
    w.value(ind, "UnknownC0", f.unknown_b0h[4]);
    w.value(ind, "UnknownC4", f.unknown_b0h[5]);
    w.value_f32(ind, "UnknownCC", f.unknown_cch);
    w.value_f32(ind, "GravityFactor", f.gravity_factor);
    w.value_f32(ind, "BuoyancyFactor", f.buoyancy_factor);
    let owned = children_are_owned(f);
    let cloth_owns_main = f
        .env_cloths
        .iter()
        .flatten()
        .any(|c| c.drawable == ClothDrawable::Main);
    if let Some(d) = &f.drawable
        && !cloth_owns_main
    {
        write_frag_drawable(w, ind, "Drawable", d, dds, false)?;
    }
    if !f.drawable_array.is_empty() {
        w.open(ind, "DrawableArray");
        for (i, d) in f.drawable_array.iter().enumerate() {
            let mut d = d.clone();
            if let Some(n) = f.drawable_array_names.get(i) {
                d.name = n.clone();
            }
            write_frag_drawable(w, ind + 1, "Item", &d, dds, owned)?;
        }
        w.close(ind, "DrawableArray");
    }
    if let Some(b) = &f.bone_transforms {
        write_bone_transforms(w, ind, b);
    }
    if let Some(g) = &f.physics_lod_group {
        w.open(ind, "Physics");
        for (name, l) in [
            ("LOD1", &g.physics_lod1),
            ("LOD2", &g.physics_lod2),
            ("LOD3", &g.physics_lod3),
        ] {
            if let Some(l) = l {
                w.open(ind + 1, name);
                write_lod(w, ind + 2, l, dds, owned)?;
                w.close(ind + 1, name);
            }
        }
        w.close(ind, "Physics");
    }
    if let Some(v) = &f.vehicle_glass_windows {
        w.open(ind, "VehicleGlassWindows");
        for win in &v.windows {
            w.open(ind + 1, "Window");
            write_vehicle_window(w, ind + 2, win);
            w.close(ind + 1, "Window");
        }
        w.close(ind, "VehicleGlassWindows");
    }
    if !f.glass_windows.is_empty() {
        w.items(ind, "GlassWindows", &f.glass_windows, |w, i, g| {
            write_glass_window(w, i, g)
        });
    }
    w.items(ind, "Lights", &f.light_attributes, |w, i, l| {
        write_light(w, i, l)
    });
    if !f.env_cloths.is_empty() {
        w.open(ind, "Cloths");
        for c in &f.env_cloths {
            match c {
                Some(c) => {
                    w.open(ind + 1, "Item");
                    write_env_cloth(w, ind + 2, c, f, dds)?;
                    w.close(ind + 1, "Item");
                }
                None => w.self_closing(ind + 1, "Item"),
            }
        }
        w.close(ind, "Cloths");
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

fn read_frag_drawable(n: Node<'_, '_>, dds: Option<&Path>) -> Result<FragDrawable> {
    let mut d = FragDrawable::new_default();
    d.name = child_string(n, "Name");
    d.frag_matrix = FragMatrix::from_floats(&raw_f32s(child(n, "Matrix")));
    if let Some(ms) = child(n, "Matrices") {
        let cap = attr_u32(ms, "capacity") as usize;
        let mut mats = Vec::new();
        let mut inds = Vec::new();
        for it in children(ms, "Item") {
            inds.push(crate::xml::parse_u64(it.attribute("id").unwrap_or("0")));
            mats.push(FragMatrix::from_floats(&raw_f32s(Some(it))));
        }
        d.frag_matrices_count = mats.len() as u16;
        while mats.len() < cap {
            inds.push(0);
            mats.push(FragMatrix::splat(f32::NAN));
        }
        d.frag_matrices = mats;
        d.frag_matrices_inds = inds;
    }
    read_drawable_base_xml(n, dds, &mut d.base)?;
    if let Some(b) = child(n, "Bounds") {
        d.bound = read_bounds_node_in(b, FRAG_CTX)?;
    }
    d.base.file_base.vft = crate::frag_write::FRAG_DRAWABLE_VFT;
    Ok(d)
}

fn read_bone_transforms(n: Node<'_, '_>) -> FragBoneTransforms {
    let mut b = FragBoneTransforms {
        unknown_12h: attr_u32(n, "unk") as u16,
        ..Default::default()
    };
    for it in children(n, "Item") {
        let a = raw_f32s(Some(it));
        let m = if a.len() == 12 {
            [
                Vec4::new(a[0], a[1], a[2], a[3]),
                Vec4::new(a[4], a[5], a[6], a[7]),
                Vec4::new(a[8], a[9], a[10], a[11]),
            ]
        } else {
            [
                Vec4::new(1.0, 0.0, 0.0, 0.0),
                Vec4::new(0.0, 1.0, 0.0, 0.0),
                Vec4::new(0.0, 0.0, 1.0, 0.0),
            ]
        };
        b.items.push(m);
    }
    b.item_count1 = b.items.len() as u8;
    b.item_count2 = b.items.len() as u8;
    b
}

fn read_archetype(n: Node<'_, '_>) -> Result<FragPhysArchetype> {
    let mut a = FragPhysArchetype::new_default();
    a.name = child_string(n, "Name");
    a.mass = child_f32(n, "Mass");
    a.mass_inv = child_f32(n, "MassInv");
    a.unknown_floats_48h = [
        child_f32(n, "Unknown48"),
        child_f32(n, "Unknown4C"),
        child_f32(n, "Unknown50"),
        child_f32(n, "Unknown54"),
    ];
    a.inertia_tensor = child_vec3(n, "InertiaTensor");
    a.inertia_tensor_inv = child_vec3(n, "InertiaTensorInv");
    if let Some(b) = child(n, "Bounds") {
        a.bound = read_bounds_node_in(b, FRAG_CTX)?;
        if a.bound.is_some() {
            a.bound_pointer = SHARED_POINTER;
        }
    }
    Ok(a)
}

fn read_group(n: Node<'_, '_>) -> FragPhysTypeGroup {
    let mut g = FragPhysTypeGroup::new_default();
    g.name = child_string(n, "Name");
    g.parent_index = child_u32(n, "ParentIndex") as u8;
    g.glass_window_index = child_u32(n, "GlassWindowIndex") as u8;
    g.glass_flags = child_u32(n, "GlassFlags") as u8;
    g.strength = child_f32(n, "Strength");
    g.force_transmission_scale_up = child_f32(n, "ForceTransmissionScaleUp");
    g.force_transmission_scale_down = child_f32(n, "ForceTransmissionScaleDown");
    g.joint_stiffness = child_f32(n, "JointStiffness");
    g.min_soft_angle1 = child_f32(n, "MinSoftAngle1");
    g.max_soft_angle1 = child_f32(n, "MaxSoftAngle1");
    g.max_soft_angle2 = child_f32(n, "MaxSoftAngle2");
    g.max_soft_angle3 = child_f32(n, "MaxSoftAngle3");
    g.rotation_speed = child_f32(n, "RotationSpeed");
    g.rotation_strength = child_f32(n, "RotationStrength");
    g.restoring_strength = child_f32(n, "RestoringStrength");
    g.restoring_max_torque = child_f32(n, "RestoringMaxTorque");
    g.latch_strength = child_f32(n, "LatchStrength");
    g.mass = child_f32(n, "Mass");
    g.min_damage_force = child_f32(n, "MinDamageForce");
    g.damage_health = child_f32(n, "DamageHealth");
    for (i, name) in [
        "UnkFloat5C",
        "UnkFloat60",
        "UnkFloat64",
        "UnkFloat68",
        "UnkFloat6C",
        "UnkFloat70",
        "UnkFloat74",
        "UnkFloat78",
    ]
    .iter()
    .enumerate()
    {
        g.unknown_floats_5ch[i] = child_f32(n, name);
    }
    g.unk_float_a8 = child_f32(n, "UnkFloatA8");
    g
}

fn read_child(n: Node<'_, '_>, dds: Option<&Path>) -> Result<FragPhysTypeChild> {
    let mut c = FragPhysTypeChild {
        group_index: child_u32(n, "GroupIndex") as u16,
        bone_tag: child_u32(n, "BoneTag") as u16,
        pristine_mass: child_f32(n, "PristineMass"),
        damaged_mass: child_f32(n, "DamagedMass"),
        unk_float_from_parent: child_f32(n, "UnkFloat"),
        unk_vec_from_parent: child_vec4(n, "UnkVec"),
        inertia_tensor_from_parent: child_vec4(n, "InertiaTensor"),
        ..Default::default()
    };
    if child(n, "EventSet").is_some() {
        c.evt_set = Some(FragPhysEvtSet::default());
    }
    if let Some(d) = child(n, "Drawable") {
        c.drawable1 = Some(read_frag_drawable(d, dds)?);
    }
    if let Some(d) = child(n, "Drawable2") {
        c.drawable2 = Some(read_frag_drawable(d, dds)?);
    }
    Ok(c)
}

fn read_articulated(n: Node<'_, '_>) -> FragPhysArticulatedBodyType {
    let mut a = FragPhysArticulatedBodyType::new_default();
    let ii = raw_u32s(child(n, "ItemIndices"));
    if ii.len() == 22 {
        a.item_indices.copy_from_slice(&ii);
    }
    let fi = raw_bytes(child(n, "ItemFlags"), 10);
    if fi.len() == 22 {
        a.item_flags.copy_from_slice(&fi);
    }
    a.unknown_vectors = raw_vec4s(child(n, "UnknownVectors"));
    if let Some(js) = child(n, "Joints") {
        for jn in children(js, "Item") {
            let ty = if jn.attribute("type") == Some("DOF3") {
                FRAG_JOINT_DOF3
            } else {
                FRAG_JOINT_DOF1
            };
            let mut j = FragPhysJointType::new_default(ty);
            j.frag_index1 = child_u32(jn, "FragIndex1") as u8;
            j.frag_index2 = child_u32(jn, "FragIndex2") as u8;
            j.unknown_10h = child_f32(jn, "Unknown10");
            for (k, name) in [
                "Unknown20",
                "Unknown30",
                "Unknown40",
                "Unknown50",
                "Unknown60",
                "Unknown70",
                "Unknown80",
                "Unknown90",
                "UnknownA0",
            ]
            .iter()
            .enumerate()
            {
                j.vectors[k] = child_vec4(jn, name);
            }
            a.joints.push(Some(j));
        }
    }
    a
}

fn read_lod(n: Node<'_, '_>, dds: Option<&Path>) -> Result<FragPhysicsLOD> {
    let mut l = FragPhysicsLOD {
        unknown_14h: child_f32(n, "Unknown14"),
        unknown_18h: child_f32(n, "Unknown18"),
        unknown_1ch: child_f32(n, "Unknown1C"),
        position_offset: child_vec3(n, "PositionOffset"),
        unknown_40h: child_vec3(n, "Unknown40"),
        unknown_50h: child_vec3(n, "Unknown50"),
        group_names_tail: [FRAG_GROUP_NAMES_UNK_VFT, 1],
        ..Default::default()
    };
    for (i, name) in [
        "DampingLinearC",
        "DampingLinearV",
        "DampingLinearV2",
        "DampingAngularC",
        "DampingAngularV",
        "DampingAngularV2",
    ]
    .iter()
    .enumerate()
    {
        l.damping[i] = child_vec3(n, name);
    }
    if let Some(a) = child(n, "Archetype") {
        l.archetype1 = Some(read_archetype(a)?);
    }
    if let Some(a) = child(n, "Archetype2") {
        l.archetype2 = Some(read_archetype(a)?);
    }
    if let Some(a) = child(n, "ArticulatedBody") {
        l.articulated_body = Some(read_articulated(a));
    }
    if let Some(t) = child(n, "Transforms") {
        let mats: Vec<Mat4> = children(t, "Item")
            .map(|it| {
                let a = raw_f32s(Some(it));
                if a.len() == 16 {
                    let mut m = [0f32; 16];
                    m.copy_from_slice(&a);
                    Mat4::from_cols_array(&m)
                } else {
                    Mat4::IDENTITY
                }
            })
            .collect();
        l.frag_transforms = Some(FragPhysTransforms {
            matrices: mats,
            raw: Vec::new(),
        });
    }
    l.groups = item_nodes(n, "Groups")
        .into_iter()
        .map(read_group)
        .collect();
    if let Some(cn) = child(n, "Children") {
        for it in children(cn, "Item") {
            if it.children().any(|c| c.is_element()) {
                l.children.push(read_child(it, dds)?);
            } else {
                // CodeWalker keeps a null child here; the Rust structure has no null children.
                l.children.push(FragPhysTypeChild::default());
            }
        }
    }
    l.unknown_data1 = raw_bytes(child(n, "UnknownData1"), 10);
    l.unknown_data2 = raw_bytes(child(n, "UnknownData2"), 10);
    l.build_children_data();
    l.build_groups_data();
    Ok(l)
}

fn read_morph_data(n: Node<'_, '_>) -> MorphData {
    let c = |name: &str| child(n, name);
    MorphData {
        unknown_180h: child_u32(n, "Unknown180"),
        unknown_50h: raw_vec4s(c("Unknown50")),
        unknown_60h: raw_u16s(c("Unknown60")),
        unknown_70h: raw_u16s(c("Unknown70")),
        unknown_80h: raw_u16s(c("Unknown80")),
        unknown_90h: raw_u16s(c("Unknown90")),
        unknown_a0h: raw_vec4s(c("UnknownA0")),
        unknown_b0h: raw_u16s(c("UnknownB0")),
        unknown_c0h: raw_u16s(c("UnknownC0")),
        unknown_d0h: raw_u16s(c("UnknownD0")),
        unknown_e0h: raw_u16s(c("UnknownE0")),
        unknown_150h: raw_u16s(c("Unknown150")),
        unknown_160h: raw_u16s(c("Unknown160")),
        raw: Vec::new(),
    }
}

fn read_bridge(n: Node<'_, '_>) -> ClothBridgeSimGfx {
    let c = |name: &str| child(n, name);
    ClothBridgeSimGfx {
        vertex_count: child_u32(n, "VertexCount"),
        unknown_14h: child_u32(n, "Unknown14"),
        unknown_18h: child_u32(n, "Unknown18"),
        unknown_20h: raw_f32s(c("Unknown20")),
        unknown_30h: raw_f32s(c("Unknown30")),
        unknown_40h: raw_f32s(c("Unknown40")),
        unknown_60h: raw_f32s(c("Unknown60")),
        unknown_70h: raw_u32s(c("Unknown70")),
        unknown_80h: raw_u32s(c("Unknown80")),
        unknown_a0h: raw_f32s(c("UnknownA0")),
        unknown_b0h: raw_u32s(c("UnknownB0")),
        unknown_c0h: raw_u32s(c("UnknownC0")),
        unknown_e0h: raw_u16s(c("UnknownE0")),
        unknown_f0h: raw_u16s(c("UnknownF0")),
        unknown_100h: raw_u16s(c("Unknown100")),
        unknown_128h: raw_u32s(c("Unknown128")),
        raw: Vec::new(),
    }
}

fn read_verlet(n: Node<'_, '_>) -> Result<VerletCloth> {
    let mut v = VerletCloth {
        bb_min: child_vec3(n, "BBMin"),
        bb_max: child_vec3(n, "BBMax"),
        unknown_3ch: child_u32(n, "Unknown3C"),
        unknown_4ch: child_u32(n, "Unknown4C"),
        unknown_50h: child_f32(n, "Unknown50"),
        unknown_a8h: child_f32(n, "UnknownA8"),
        unknown_ach: child_f32(n, "UnknownAC"),
        unknown_e8h: child_u32(n, "UnknownE8"),
        unknown_fah: child_u32(n, "UnknownFA") as u16,
        unknown_148h: child_u32(n, "Unknown148") as u16,
        unknown_158h: child_f32(n, "Unknown158"),
        vertices: raw_vec4s(child(n, "Vertices")),
        vertices2: raw_vec4s(child(n, "Vertices2")),
        ..Default::default()
    };
    let cons = |name: &str| -> Vec<ClothConstraint> {
        item_nodes(n, name)
            .into_iter()
            .map(|c| ClothConstraint {
                unknown_0h: child_u32(c, "Unknown0") as u16,
                unknown_2h: child_u32(c, "Unknown2") as u16,
                unknown_4h: child_f32(c, "Unknown4"),
                unknown_8h: child_f32(c, "Unknown8"),
                unknown_ch: child_f32(c, "UnknownC"),
            })
            .collect()
    };
    v.constraints = cons("Constraints");
    v.constraints2 = cons("Constraints2");
    if child(n, "Unknown140").is_some() {
        v.unknown_140h_data = Some(vec![0; 16]);
    }
    if child(n, "Behaviour").is_some() {
        v.behavior = Some(vec![0; 64]);
    }
    if let Some(b) = child(n, "Bounds") {
        v.bound = read_bounds_node_in(b, BoundsXmlCtx::default())?;
    }
    v.vertex_count = v.vertices.len() as u32;
    v.vertex_count2 = v.vertices.len() as u16;
    v.constraint_count = v.constraints.len() as u32;
    Ok(v)
}

fn read_controller(n: Node<'_, '_>) -> Result<ClothController> {
    let mut c = ClothController {
        name: child_string(n, "Name"),
        cloth_type: child_u32(n, "Type"),
        unknown_78h: child_f32(n, "Unknown78"),
        ..Default::default()
    };
    if let Some(b) = child(n, "BridgeSimGfx") {
        c.bridge_sim_gfx = Some(read_bridge(b));
    }
    if let Some(m) = child(n, "MorphController") {
        c.morph_controller = Some(MorphController {
            vft: 0,
            data18: child(m, "Unknown18").map(read_morph_data),
            data20: child(m, "Unknown20").map(read_morph_data),
            data28: child(m, "Unknown28").map(read_morph_data),
        });
    }
    if let Some(v) = child(n, "VerletCloth1") {
        c.verlet_cloth1 = Some(read_verlet(v)?);
    }
    if let Some(v) = child(n, "VerletCloth2") {
        c.verlet_cloth2 = Some(read_verlet(v)?);
    }
    if let Some(v) = child(n, "VerletCloth3") {
        c.verlet_cloth3 = Some(read_verlet(v)?);
    }
    Ok(c)
}

/// `FragType.AssignChildrenSkeletonsAndBounds`: the child drawables get the parent drawable's
/// skeleton and the bound of the composite child with the same index; `FragPhysicsLOD.Bound`
/// is `Archetype1.Bound`. The sharing is expressed with equal pointer sentinels
/// ([`SHARED_POINTER`]) and `bound_alias`, which the writer turns into shared blocks.
fn assign_children_skeletons_and_bounds(f: &mut FragType) {
    if f.physics_lod_group.is_none() {
        return;
    }
    let parent = if f.drawable.is_some() {
        f.drawable.as_mut()
    } else {
        f.drawable_cloth.as_mut()
    };
    let mut skel = None;
    let mut parent_children: Option<Vec<Option<Bounds>>> = None;
    let has_parent = parent.is_some();
    if let Some(p) = parent {
        if p.base.skeleton.is_some() {
            p.base.skeleton_pointer = SHARED_POINTER;
        }
        skel = p.base.skeleton.clone();
        parent_children = composite_children(p.bound.as_ref());
    }
    let Some(g) = f.physics_lod_group.as_mut() else {
        return;
    };
    for lod in [
        &mut g.physics_lod1,
        &mut g.physics_lod2,
        &mut g.physics_lod3,
    ]
    .into_iter()
    .flatten()
    {
        lod.bound = lod.archetype1.as_ref().and_then(|a| a.bound.clone());
        lod.bound_pointer = if lod.bound.is_some() {
            SHARED_POINTER
        } else {
            0
        };
        if !has_parent {
            continue;
        }
        let host = |a: &Option<FragPhysArchetype>| -> Option<Vec<Option<Bounds>>> {
            match a.as_ref().and_then(|a| a.bound.as_ref()) {
                Some(b) => composite_children(Some(b)),
                None => parent_children.clone(),
            }
        };
        let host1 = host(&lod.archetype1);
        let host2 = host(&lod.archetype2);
        for (i, ch) in lod.children.iter_mut().enumerate() {
            for (d, host) in [(&mut ch.drawable1, &host1), (&mut ch.drawable2, &host2)] {
                let Some(d) = d else { continue };
                d.base.skeleton = skel.clone();
                d.base.skeleton_pointer = if skel.is_some() { SHARED_POINTER } else { 0 };
                match host.as_ref().and_then(|h| h.get(i)).cloned().flatten() {
                    Some(b) => {
                        d.bound = Some(b);
                        d.bound_alias = Some(i);
                    }
                    None => {
                        d.bound = None;
                        d.bound_alias = None;
                    }
                }
            }
        }
    }
}

fn composite_children(b: Option<&Bounds>) -> Option<Vec<Option<Bounds>>> {
    match b.map(|b| &b.data) {
        Some(BoundsData::Composite(c)) => Some(c.children.clone()),
        _ => None,
    }
}

/// `FragType.ReadXml`: build a fragment from the content of a `<Fragment>` element.
pub fn read_frag_xml(node: Node<'_, '_>, dds: Option<&Path>) -> Result<FragType> {
    let mut f = FragType {
        name: child_string(node, "Name"),
        bounding_sphere_center: child_vec3(node, "BoundingSphereCenter"),
        bounding_sphere_radius: child_f32(node, "BoundingSphereRadius"),
        unknown_cch: child_f32(node, "UnknownCC"),
        gravity_factor: child_f32(node, "GravityFactor"),
        buoyancy_factor: child_f32(node, "BuoyancyFactor"),
        ..Default::default()
    };
    f.file_base.vft = FRAG_TYPE_VFT;
    f.file_base.unknown = 1;
    f.unknown_b0h = [0, 0, 0, 0, 0, 0, -1];
    f.unknown_b0h[0] = crate::xml::child_i32(node, "UnknownB0");
    f.unknown_b0h[2] = crate::xml::child_i32(node, "UnknownB8");
    f.unknown_b0h[3] = crate::xml::child_i32(node, "UnknownBC");
    f.unknown_b0h[4] = crate::xml::child_i32(node, "UnknownC0");
    f.unknown_b0h[5] = crate::xml::child_i32(node, "UnknownC4");
    if let Some(d) = child(node, "Drawable") {
        f.drawable = Some(read_frag_drawable(d, dds)?);
    }
    if let Some(da) = child(node, "DrawableArray") {
        for it in children(da, "Item") {
            let d = read_frag_drawable(it, dds)?;
            f.drawable_array_names.push(d.name.clone());
            f.drawable_array.push(d);
        }
    }
    if let Some(b) = child(node, "BoneTransforms") {
        f.bone_transforms = Some(read_bone_transforms(b));
    }
    if let Some(p) = child(node, "Physics") {
        let mut g = FragPhysicsLODGroup::default();
        if let Some(l) = child(p, "LOD1") {
            g.physics_lod1 = Some(read_lod(l, dds)?);
        }
        if let Some(l) = child(p, "LOD2") {
            g.physics_lod2 = Some(read_lod(l, dds)?);
        }
        if let Some(l) = child(p, "LOD3") {
            g.physics_lod3 = Some(read_lod(l, dds)?);
        }
        f.physics_lod_group = Some(g);
    }
    if let Some(v) = child(node, "VehicleGlassWindows") {
        let mut g = FragVehicleGlassWindows::default();
        for wn in children(v, "Window") {
            g.windows.push(read_vehicle_window(wn));
        }
        g.item_count = g.windows.len() as u16;
        g.build_offsets();
        f.vehicle_glass_windows = Some(g);
    }
    f.glass_windows = item_nodes(node, "GlassWindows")
        .into_iter()
        .map(read_glass_window)
        .collect();
    f.light_attributes = item_nodes(node, "Lights")
        .into_iter()
        .map(read_light)
        .collect();
    if let Some(cn) = child(node, "Cloths") {
        for it in children(cn, "Item") {
            let mut c = EnvironmentCloth {
                unknown_78h: child_u32(it, "Unknown78"),
                unknown_data: raw_u32s(child(it, "UnknownData")),
                ..Default::default()
            };
            if let Some(k) = child(it, "Controller") {
                c.controller = Some(read_controller(k)?);
            }
            if let Some(t) = child(it, "InstanceTuning") {
                c.instance_tuning = Some(ClothInstanceTuning {
                    unknown_04h: 1,
                    unknown_10h: child_f32(t, "Unknown10"),
                    unknown_14h: child_f32(t, "Unknown14"),
                    unknown_20h: child_f32(t, "Unknown20"),
                    unknown_24h: child_f32(t, "Unknown24"),
                    unknown_28h: child_f32(t, "Unknown28"),
                    unknown_2ch: child_f32(t, "Unknown2C"),
                    flags: child_u32(t, "Flags"),
                    unknown_34h: child_f32(t, "Unknown34"),
                    unknown_38h: child_f32(t, "Unknown38"),
                    unknown_3ch: child_u32(t, "Unknown3C"),
                    ..Default::default()
                });
            }
            if let Some(d) = child(it, "Drawable") {
                let d = read_frag_drawable(d, dds)?;
                if f.drawable.is_none() {
                    f.drawable = Some(d);
                    c.drawable = ClothDrawable::Main;
                } else {
                    f.drawable_cloth = Some(d);
                    c.drawable = ClothDrawable::Cloth;
                }
            }
            f.env_cloths.push(Some(c));
        }
    }
    assign_children_skeletons_and_bounds(&mut f);
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Fragment>
  <Name>test_frag</Name>
  <BoundingSphereCenter x="1" y="2" z="3" />
  <BoundingSphereRadius value="4.5" />
  <UnknownB0 value="1" />
  <UnknownB8 value="2" />
  <UnknownBC value="3" />
  <UnknownC0 value="4" />
  <UnknownC4 value="5" />
  <UnknownCC value="0.5" />
  <GravityFactor value="1" />
  <BuoyancyFactor value="0.75" />
  <BoneTransforms unk="3">
    <Item>
      1 0 0 0 0 1 0 0
      0 0 1 0
    </Item>
  </BoneTransforms>
  <Physics>
    <LOD1>
      <Unknown14 value="1" />
      <Unknown18 value="2" />
      <Unknown1C value="3" />
      <PositionOffset x="0" y="0" z="1" />
      <Unknown40 x="0" y="0" z="0" />
      <Unknown50 x="0" y="0" z="0" />
      <DampingLinearC x="0.1" y="0.1" z="0.1" />
      <DampingLinearV x="0.2" y="0.2" z="0.2" />
      <DampingLinearV2 x="0.3" y="0.3" z="0.3" />
      <DampingAngularC x="0.4" y="0.4" z="0.4" />
      <DampingAngularV x="0.5" y="0.5" z="0.5" />
      <DampingAngularV2 x="0.6" y="0.6" z="0.6" />
      <Archetype>
        <Name>arch</Name>
        <Mass value="10" />
        <MassInv value="0.1" />
        <Unknown48 value="1" />
        <Unknown4C value="150" />
        <Unknown50 value="6.2831855" />
        <Unknown54 value="1" />
        <InertiaTensor x="1" y="2" z="3" />
        <InertiaTensorInv x="1" y="0.5" z="0.25" />
      </Archetype>
      <Groups>
        <Item>
          <Name>root</Name>
          <ParentIndex value="255" />
          <GlassWindowIndex value="0" />
          <GlassFlags value="0" />
          <Strength value="100" />
          <Mass value="5" />
        </Item>
        <Item>
          <Name>part</Name>
          <ParentIndex value="0" />
          <Strength value="50" />
        </Item>
      </Groups>
      <Children>
        <Item>
          <GroupIndex value="1" />
          <BoneTag value="42" />
          <PristineMass value="2" />
          <DamagedMass value="1" />
          <UnkFloat value="0.5" />
          <UnkVec x="1" y="2" z="3" w="4" />
          <InertiaTensor x="5" y="6" z="7" w="8" />
          <EventSet />
        </Item>
      </Children>
    </LOD1>
  </Physics>
  <Lights />
</Fragment>"#;

    #[test]
    fn synthetic_xml_to_yft_roundtrip() {
        let bytes = xml_to_yft(SAMPLE, None).unwrap();
        let raw = crate::builder::parse_rsc7(&bytes).unwrap();
        let f = FragType::from_resource(&raw).unwrap();
        assert_eq!(f.name, "test_frag");
        assert_eq!(f.bounding_sphere_center, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(f.bounding_sphere_radius, 4.5);
        assert_eq!(f.unknown_b0h[0], 1);
        assert_eq!(f.unknown_b0h[5], 5);
        assert_eq!(f.buoyancy_factor, 0.75);
        let bt = f.bone_transforms.as_ref().unwrap();
        assert_eq!((bt.unknown_12h, bt.items.len()), (3, 1));
        let lod = f
            .physics_lod_group
            .as_ref()
            .unwrap()
            .physics_lod1
            .as_ref()
            .unwrap();
        assert_eq!(lod.groups.len(), 2);
        assert_eq!(lod.groups[0].name, "root");
        assert_eq!(lod.groups[1].parent_index, 0);
        // BuildGroupsData
        assert_eq!(lod.root_groups_count, 1);
        assert_eq!(lod.groups[0].child_group_index, 1);
        assert_eq!(lod.groups[0].child_group_count, 1);
        assert_eq!(lod.groups[1].child_index, 0);
        assert_eq!(lod.groups[1].child_count, 1);
        assert_eq!(lod.children.len(), 1);
        assert_eq!(lod.children[0].bone_tag, 42);
        assert!(lod.children[0].evt_set.is_some());
        assert_eq!(lod.children_unk_floats, vec![0.5]);
        assert_eq!(
            lod.children_inertia_tensors,
            vec![Vec4::new(5.0, 6.0, 7.0, 8.0)]
        );
        let a = lod.archetype1.as_ref().unwrap();
        assert_eq!((a.name.as_str(), a.mass), ("arch", 10.0));
        assert_eq!(a.inertia_tensor_inv, Vec3::new(1.0, 0.5, 0.25));
        // writing the parsed file again gives the same bytes
        assert_eq!(f.to_resource_bytes().unwrap(), bytes);
        // and the XML export of the parsed file is stable
        let x1 = yft_to_xml(&raw, None).unwrap();
        let bytes2 = xml_to_yft(&x1, None).unwrap();
        let x2 = yft_to_xml(&crate::builder::parse_rsc7(&bytes2).unwrap(), None).unwrap();
        assert_eq!(x1, x2);
        assert!(x1.contains("<Name>part</Name>"));
    }

    #[test]
    fn shatter_row_roundtrip() {
        // "##" before the data, a gap, a second data block and padding
        let r = read_shatter_row("####0A0B----0C##");
        assert_eq!(r.start1, 2);
        assert_eq!(r.data1.as_deref(), Some(&[0x0A, 0x0B][..]));
        assert_eq!(r.start2, 6);
        assert_eq!(r.data2.as_deref(), Some(&[0x0C][..]));
        let mut w = XmlWriter::new();
        write_shatter_row(&mut w, &r, 8);
        assert_eq!(w.finish(), "####0A0B----0C##\r\n");
    }
}
