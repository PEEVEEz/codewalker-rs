//! Small edit widgets shared by the project panels (the WinForms text boxes / checked lists).

use cw_core::JenkIndex;
use cw_render::egui;
use glam::{Vec3, Vec4};

/// One labelled grid row.
pub fn row<R>(ui: &mut egui::Ui, label: &str, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.label(label);
    let r = f(ui);
    ui.end_row();
    r
}

/// A two column property grid.
pub fn grid(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    f: impl FnOnce(&mut egui::Ui),
) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([8.0, 4.0])
        .striped(true)
        .show(ui, f);
}

/// A float drag field. Huge values (such as the +-float.MaxValue extents of a new ymap) are shown
/// in exponent form, like CodeWalker's `FloatUtil.ToString` ("3.402823E+38"), so they stay narrow.
pub fn float_drag(v: &mut f32, speed: f64, max_decimals: usize) -> egui::DragValue<'_> {
    egui::DragValue::new(v)
        .speed(speed)
        .max_decimals(max_decimals)
        .custom_formatter(|n, decimals| {
            if n.is_finite() && n.abs() >= 1.0e7 {
                format!("{:E}", n as f32)
            } else {
                egui::emath::format_with_decimals_in_range(n, decimals)
            }
        })
        .custom_parser(|t| t.trim().parse::<f64>().ok())
}

/// Float field.
pub fn f32_edit(ui: &mut egui::Ui, v: &mut f32) -> bool {
    ui.add(float_drag(v, 0.05, 6)).changed()
}

/// Generic integer field.
pub fn int_edit<T: egui::emath::Numeric>(ui: &mut egui::Ui, v: &mut T) -> bool {
    ui.add(egui::DragValue::new(v).speed(0.1)).changed()
}

/// `x, y, z` field.
pub fn vec3_edit(ui: &mut egui::Ui, v: &mut Vec3) -> bool {
    let mut c = false;
    ui.horizontal(|ui| {
        for x in [&mut v.x, &mut v.y, &mut v.z] {
            c |= ui.add(float_drag(x, 0.05, 4)).changed();
        }
    });
    c
}

/// `x, y, z, w` field.
pub fn vec4_edit(ui: &mut egui::Ui, v: &mut Vec4) -> bool {
    let mut c = false;
    let mut a = v.to_array();
    ui.horizontal(|ui| {
        for x in a.iter_mut() {
            c |= ui.add(float_drag(x, 0.01, 6)).changed();
        }
    });
    if c {
        *v = Vec4::from_array(a);
    }
    c
}

/// Text field with persistent buffer keyed by `id`, resynced when `current` changes outside.
/// Right-click menu of a text field (the WinForms `TextBox` one): copy the selection (or the
/// whole text), paste over it, select all.
fn text_context_menu(r: &egui::Response, text: &str) {
    r.context_menu(|ui| {
        let ctx = ui.ctx().clone();
        let mut state = egui::TextEdit::load_state(&ctx, r.id).unwrap_or_default();
        let sel = state
            .cursor
            .char_range()
            .filter(|c| !c.is_empty())
            .map(|c| {
                let [a, b] = c.sorted_cursors();
                text.chars()
                    .skip(a.index.into())
                    .take((b.index - a.index).into())
                    .collect::<String>()
            });
        if ui.button("Copy").clicked() {
            ctx.copy_text(sel.unwrap_or_else(|| text.to_string()));
            ui.close();
        }
        if ui.button("Paste").clicked() {
            // the paste arrives as an input event for the focused field
            ctx.memory_mut(|m| m.request_focus(r.id));
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ui.close();
        }
        if ui.button("Select All").clicked() {
            let n = text.chars().count();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(n),
                )));
            state.store(&ctx, r.id);
            ctx.memory_mut(|m| m.request_focus(r.id));
            ui.close();
        }
    });
}

fn buffered_text(ui: &mut egui::Ui, id: egui::Id, current: &str, width: f32) -> Option<String> {
    let key_text = id.with("text");
    let key_src = id.with("src");
    let (mut text, src) = ui.data_mut(|d| {
        (
            d.get_temp::<String>(key_text)
                .unwrap_or_else(|| current.to_string()),
            d.get_temp::<String>(key_src)
                .unwrap_or_else(|| current.to_string()),
        )
    });
    if src != current {
        text = current.to_string();
    }
    let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(width));
    text_context_menu(&r, &text);
    let changed = r.changed();
    ui.data_mut(|d| {
        d.insert_temp(key_text, text.clone());
        d.insert_temp(key_src, current.to_string());
    });
    changed.then_some(text)
}

/// Hash field edited by name (`TextBox` + `Hash: 0` label as in the C# panels). Typing a name
/// hashes it (lower case), `hash_XXXXXXXX` / `0x...` set the hash directly.
pub fn hash_edit(
    ui: &mut egui::Ui,
    id_src: impl std::hash::Hash + std::fmt::Debug,
    v: &mut u32,
) -> bool {
    let id = ui.scope_id().with(("hash", id_src));
    let name = if *v == 0 {
        String::new()
    } else {
        JenkIndex::global().name_or_hex(*v)
    };
    let mut changed = false;
    ui.horizontal(|ui| {
        if let Some(t) = buffered_text(ui, id, &name, 180.0) {
            let h = cw_core::jenk_index::parse_hash(&t);
            if h != *v {
                *v = h;
                changed = true;
            }
        }
        ui.weak(format!("Hash: {}", *v));
    });
    changed
}

/// Plain string field.
pub fn string_edit(
    ui: &mut egui::Ui,
    id_src: impl std::hash::Hash + std::fmt::Debug,
    v: &mut String,
) -> bool {
    let id = ui.scope_id().with(("str", id_src));
    match buffered_text(ui, id, v, 180.0) {
        Some(t) if t != *v => {
            *v = t;
            true
        }
        _ => false,
    }
}

/// Flags as a value field plus a checked list (`FlagsCheckedListBox`).
pub fn flags_edit(
    ui: &mut egui::Ui,
    id_src: impl std::hash::Hash + std::fmt::Debug,
    v: &mut u32,
    names: &[&str],
) -> bool {
    let mut changed = ui.add(egui::DragValue::new(v).speed(1.0)).changed();
    egui::CollapsingHeader::new(format!("flags ({})", (*v).count_ones()))
        .id_salt(id_src)
        .show(ui, |ui| {
            for (bit, name) in names.iter().enumerate().take(32) {
                let mut on = (*v >> bit) & 1 == 1;
                if ui.checkbox(&mut on, *name).changed() {
                    if on {
                        *v |= 1 << bit;
                    } else {
                        *v &= !(1 << bit);
                    }
                    changed = true;
                }
            }
        });
    changed
}

/// Combo box over `(value, label)` pairs.
pub fn combo_i32(
    ui: &mut egui::Ui,
    id_src: impl std::hash::Hash + std::fmt::Debug,
    v: &mut i32,
    items: &[(i32, &str)],
) -> bool {
    let cur = items
        .iter()
        .find(|(x, _)| x == v)
        .map(|(_, l)| l.to_string())
        .unwrap_or_else(|| v.to_string());
    let mut changed = false;
    egui::ComboBox::from_id_salt(id_src)
        .selected_text(cur)
        .show_ui(ui, |ui| {
            for (x, l) in items {
                if ui.selectable_label(*v == *x, *l).clicked() && *v != *x {
                    *v = *x;
                    changed = true;
                }
            }
        });
    changed
}

/// `rage__eLodType` names.
pub const LOD_LEVELS: &[(i32, &str)] = &[
    (0, "LODTYPES_DEPTH_HD"),
    (1, "LODTYPES_DEPTH_LOD"),
    (2, "LODTYPES_DEPTH_SLOD1"),
    (3, "LODTYPES_DEPTH_SLOD2"),
    (4, "LODTYPES_DEPTH_SLOD3"),
    (5, "LODTYPES_DEPTH_ORPHANHD"),
    (6, "LODTYPES_DEPTH_SLOD4"),
];

/// `rage__ePriorityLevel` names.
pub const PRIORITY_LEVELS: &[(i32, &str)] = &[
    (0, "PRI_REQUIRED"),
    (1, "PRI_OPTIONAL_HIGH"),
    (2, "PRI_OPTIONAL_MEDIUM"),
    (3, "PRI_OPTIONAL_LOW"),
];

/// `rage__fwArchetypeDef__eAssetType` names.
pub const ASSET_TYPES: &[(i32, &str)] = &[
    (0, "ASSET_TYPE_UNINITIALIZED"),
    (1, "ASSET_TYPE_FRAGMENT"),
    (2, "ASSET_TYPE_DRAWABLE"),
    (3, "ASSET_TYPE_DRAWABLEDICTIONARY"),
    (4, "ASSET_TYPE_ASSETLESS"),
];

/// Entity flag names (`EntityFlagsCheckedListBox`).
pub const ENTITY_FLAGS: &[&str] = &[
    "1 - Allow Full Rotation",
    "2 - Stream Low Priority",
    "4 - Disable embedded Collisions",
    "8  - LOD in parent map",
    "16 - LOD Adopt me",
    "32 - Static Entity",
    "64 - Interior LOD",
    "128 - Unused",
    "256 - Unused",
    "512 - Unused",
    "1024 - Unused",
    "2048 - Unused",
    "4096 - Unused",
    "8192 - Unused ",
    "16384 - Unused",
    "32768 - LOD Use Alt Fade",
    "65536 - Underwater",
    "131072 - Doesn't touch water",
    "262144 - Doesn't spawn peds",
    "524288 - Cast Static Shadows",
    "1048576 - Cast Dynamic Shadows",
    "2097152 - Ignore Time Settings",
    "4194304 - Don't render shadows",
    "8388608 - Only render shadows",
    "16777216 - Don't render reflections",
    "33554432 - Only render reflections",
    "67108864 - Don't render water reflections",
    "134217728 - Only render water reflections",
    "268435456 - Don't render mirror reflections",
    "536870912 - Only render mirror reflections",
    "1073741824 - Unused",
    "2147483648 - Unused",
];

/// Car generator flag names (`CarFlagsCheckedListBox`).
pub const CARGEN_FLAGS: &[&str] = &[
    "1 - Force Spawn",
    "2 - Ignore Density",
    "4 - Police",
    "8 - Firetruck",
    "16 - Ambulance",
    "32 - During Day",
    "64 - At Night",
    "128 - Align Left",
    "256 - Align Right",
    "512 - Single Player",
    "1024 - Network Player",
    "2048 - Low Priority",
    "4096 - Prevent Entry",
];

/// Archetype flag names.
pub const ARCHETYPE_FLAGS: &[&str] = &[
    "1 - Wet Road Reflection",
    "2 - Dont Fade",
    "4 - Draw Last",
    "8 - Climbable By AI",
    "16 - Suppress HD TXDs",
    "32 - Static",
    "64 - Disable alpha sorting",
    "128 - Tough For Bullets",
    "256 - Is Generic",
    "512 - Has Anim (YCD)",
    "1024 - UV anims (YCD)",
    "2048 - Shadow Only",
    "4096 - Damage Model",
    "8192 - Dont Cast Shadows",
    "16384 - Cast Texture Shadows",
    "32768 - Dont Collide With Flyer",
    "65536 - Double-sided rendering",
    "131072 - Dynamic",
    "262144 - Override Physics Bounds",
    "524288 - Auto Start Anim",
    "1048576 - Pre Reflected Water Proxy",
    "2097152 - Proxy For Water Reflections",
    "4194304 - No AI Cover",
    "8388608 - No Player Cover",
    "16777216 - Is Ladder Deprecated",
    "33554432 - Has Cloth",
    "67108864 - Enable Door Physics",
    "134217728 - Is Fixed For Navigation",
    "268435456 -  Dont Avoid By Peds",
    "536870912 - Use Ambient Scale",
    "1073741824 - Is Debug",
    "2147483648 - Has Alpha Shadow",
];

/// Time archetype flag names (hours + extra bits).
pub fn time_flag_names() -> Vec<String> {
    let mut v: Vec<String> = (0..24)
        .map(|h| format!("{} - {:02}:00 - {:02}:00", 1u32 << h, h, (h + 1) % 24))
        .collect();
    v.push("16777216 - Allow Vanish Whilst Viewed".into());
    for i in 26..=32 {
        v.push(format!("{} - Unk{}", 1u64 << (i - 1), i));
    }
    v
}

/// Ymap content flag bits (`EditYmapPanel`).
pub const YMAP_CONTENT_FLAGS: &[&str] = &[
    "HD (1)",
    "LOD (2)",
    "SLOD2+ (4)",
    "Interior (8)",
    "SLOD (16)",
    "Occlusion (32)",
    "Physics (64)",
    "LOD Lights (128)",
    "Distant Lights (256)",
    "Critical (512)",
    "Grass (1024)",
];

/// Ymap flag bits.
pub const YMAP_FLAGS: &[&str] = &["Scripted (1)", "LOD (2)"];

/// Hash name or empty for 0.
pub fn hash_name(h: u32) -> String {
    if h == 0 {
        String::new()
    } else {
        JenkIndex::global().name_or_hex(h)
    }
}
