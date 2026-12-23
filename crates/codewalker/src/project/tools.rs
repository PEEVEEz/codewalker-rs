//! Project tools: manifest generator (`EditProjectManifestPanel`), delete grass brush
//! (`DeleteGrassPanel`) and the world overlay built from the project files.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use cw_core::{JenkIndex, joaat_lower};
use cw_meta::YmapFile;
use cw_world::GameFileCache;
use glam::{Mat4, Quat, Vec3};

use super::items::{ItemKind, ItemRef, ItemValue, get_item};
use super::model::{FileData, Project};
use super::overlay::{Overlay, OverlayEntity};

fn stem(name: &str) -> String {
    let n = name.to_ascii_lowercase();
    n.strip_suffix(".ymap")
        .or_else(|| n.strip_suffix(".ytyp"))
        .unwrap_or(&n)
        .to_string()
}

/// Name of the ytyp that defines `archetype`: a project ytyp first, else the game's.
fn ytyp_of(p: &Project, cache: Option<&GameFileCache>, archetype: u32) -> Option<String> {
    for e in &p.files {
        if let FileData::Ytyp(y) = &e.data
            && y.archetypes.iter().any(|a| a.base.name == archetype)
        {
            return Some(stem(&e.name));
        }
    }
    let a = cache?.archetype(archetype)?;
    if a.ytyp_hash == 0 {
        return None;
    }
    let n = JenkIndex::global().name_or_hex(a.ytyp_hash);
    Some(stem(&n))
}

/// `GenerateProjectManifest`: `_manifest.ymf` XML for the project's ymaps and ytyps.
pub fn generate_manifest(p: &Project, cache: Option<&GameFileCache>) -> String {
    let mut sb = String::new();
    let mut line = |s: &str| {
        sb.push_str(s);
        sb.push_str("\r\n");
    };
    line("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?>");
    line("<CPackFileMetaData>");
    line("  <MapDataGroups/>");
    line("  <HDTxdBindingArray/>");
    line("  <imapDependencies/>");
    let mut typdeps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut interiors: BTreeSet<String> = BTreeSet::new();
    let ymaps: Vec<_> = p
        .files
        .iter()
        .filter_map(|e| e.data.ymap().map(|y| (e, y)))
        .collect();
    if ymaps.is_empty() {
        line("  <imapDependencies_2/>");
    } else {
        line("  <imapDependencies_2>");
        for (e, y) in &ymaps {
            let ymapname = stem(&e.name);
            let mut mapdeps: BTreeSet<String> = BTreeSet::new();
            let mut ismlo = false;
            for ent in &y.all_entities {
                if let Some(t) = ytyp_of(p, cache, ent.def.archetype_name) {
                    mapdeps.insert(t);
                }
                if ent.mlo.is_some() {
                    ismlo = true;
                    let name = JenkIndex::global().name_or_hex(ent.def.archetype_name);
                    interiors.insert(name);
                }
            }
            for b in &y.grass_batches {
                if let Some(t) = ytyp_of(p, cache, b.batch.archetype_name) {
                    mapdeps.insert(t);
                }
            }
            line("    <Item>");
            line(&format!("      <imapName>{ymapname}</imapName>"));
            if ismlo {
                line("      <manifestFlags>INTERIOR_DATA</manifestFlags>");
            } else {
                line("      <manifestFlags/>");
            }
            line("      <itypDepArray>");
            for d in &mapdeps {
                line(&format!("        <Item>{d}</Item>"));
            }
            line("      </itypDepArray>");
            line("    </Item>");
        }
        line("  </imapDependencies_2>");
    }
    for e in &p.files {
        let FileData::Ytyp(y) = &e.data else {
            continue;
        };
        let ytypname = stem(&e.name);
        for a in &y.archetypes {
            let Some(m) = &a.mlo else {
                continue;
            };
            interiors.insert(JenkIndex::global().name_or_hex(a.base.name));
            let deps = typdeps.entry(ytypname.clone()).or_default();
            let all = m
                .entities
                .iter()
                .chain(m.entity_sets.iter().flat_map(|s| s.entities.iter()));
            for ent in all {
                if let Some(t) = ytyp_of(p, cache, ent.archetype_name)
                    && t != ytypname
                {
                    deps.insert(t);
                }
            }
        }
    }
    typdeps.retain(|_, v| !v.is_empty());
    if typdeps.is_empty() {
        line("  <itypDependencies_2/>");
    } else {
        line("  <itypDependencies_2>");
        for (k, v) in &typdeps {
            line("    <Item>");
            line(&format!("      <itypName>{k}</itypName>"));
            line("      <manifestFlags>INTERIOR_DATA</manifestFlags>");
            line("      <itypDepArray>");
            for d in v {
                line(&format!("        <Item>{d}</Item>"));
            }
            line("      </itypDepArray>");
            line("    </Item>");
        }
        line("  </itypDependencies_2>");
    }
    if interiors.is_empty() {
        line("  <Interiors/>");
    } else {
        line("  <Interiors itemType=\"CInteriorBoundsFiles\">");
        for i in &interiors {
            line("    <Item>");
            line(&format!("      <Name>{i}</Name>"));
            line("      <Bounds>");
            line(&format!("        <Item>{i}</Item>"));
            line("      </Bounds>");
            line("    </Item>");
        }
        line("  </Interiors>");
    }
    line("</CPackFileMetaData>");
    sb
}

/// Delete grass instances within `radius` of `centre` from one ymap (all batches, or only
/// `batch`). Returns the number of removed instances.
pub fn delete_grass(y: &mut YmapFile, batch: Option<usize>, centre: Vec3, radius: f32) -> usize {
    let mut n = 0;
    for (bi, b) in y.grass_batches.iter_mut().enumerate() {
        if batch.is_some_and(|x| x != bi) {
            continue;
        }
        let before = b.instances.len();
        let lo = b.batch.aabb_min.truncate();
        let hi = b.batch.aabb_max.truncate();
        b.instances.retain(|inst| {
            let t = Vec3::new(
                inst.position[0] as f32,
                inst.position[1] as f32,
                inst.position[2] as f32,
            ) / 65535.0;
            (lo + (hi - lo) * t).distance(centre) > radius
        });
        n += before - b.instances.len();
    }
    n
}

const CARGEN_COLOUR: [u8; 4] = [255, 160, 0, 255];
const PATH_COLOUR: [u8; 4] = [0, 200, 255, 255];
const NAV_COLOUR: [u8; 4] = [80, 255, 80, 255];
const OCCL_COLOUR: [u8; 4] = [255, 0, 255, 255];
const LIGHT_COLOUR: [u8; 4] = [255, 255, 120, 255];
const SEL_COLOUR: [u8; 4] = [255, 255, 255, 255];

fn add_box(lines: &mut Vec<(Vec3, Vec3, [u8; 4])>, m: Mat4, lo: Vec3, hi: Vec3, c: [u8; 4]) {
    let p = |x: f32, y: f32, z: f32| m.transform_point3(Vec3::new(x, y, z));
    let v = [
        p(lo.x, lo.y, lo.z),
        p(hi.x, lo.y, lo.z),
        p(hi.x, hi.y, lo.z),
        p(lo.x, hi.y, lo.z),
        p(lo.x, lo.y, hi.z),
        p(hi.x, lo.y, hi.z),
        p(hi.x, hi.y, hi.z),
        p(lo.x, hi.y, hi.z),
    ];
    for (a, b) in [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ] {
        lines.push((v[a], v[b], c));
    }
}

fn add_cross(lines: &mut Vec<(Vec3, Vec3, [u8; 4])>, p: Vec3, s: f32, c: [u8; 4]) {
    lines.push((p - Vec3::X * s, p + Vec3::X * s, c));
    lines.push((p - Vec3::Y * s, p + Vec3::Y * s, c));
    lines.push((p - Vec3::Z * s, p + Vec3::Z * s, c));
}

/// Entity world matrix as CodeWalker draws it (MLO instances use the raw quaternion).
pub fn entity_matrix(e: &cw_meta::ymap::YmapEntity) -> Mat4 {
    if e.mlo.is_some() {
        let r = e.def.rotation;
        let q = Quat::from_xyzw(r.x, r.y, r.z, r.w);
        let q = if q.length_squared() > 0.0 {
            q.normalize()
        } else {
            Quat::IDENTITY
        };
        Mat4::from_scale_rotation_translation(e.def.scale(), q, e.def.position)
    } else {
        e.def.world_matrix()
    }
}

type FileSnap = (u64, (cw_world::FileKind, u32, cw_world::CachedFile));
static FILE_SNAPS: parking_lot::Mutex<Vec<FileSnap>> = parking_lot::Mutex::new(Vec::new());

/// Cheap fingerprint of a file's bytes: its length, the first and last 64 KiB and every 4 KiB.
fn bytes_fingerprint(b: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.len().hash(&mut h);
    b[..b.len().min(1 << 16)].hash(&mut h);
    b[b.len().saturating_sub(1 << 16)..].hash(&mut h);
    for x in b.iter().step_by(4096) {
        x.hash(&mut h);
    }
    h.finish()
}

/// Parse a model or texture file of the project (`.ydr`, `.ydd`, `.yft`, `.ytd`).
fn parse_project_file(
    name: &str,
    bytes: &[u8],
) -> Option<(cw_world::FileKind, cw_world::CachedFile)> {
    use cw_world::{CachedFile, FileKind};
    let ext = name.rsplit('.').next()?.to_ascii_lowercase();
    let kind = match ext.as_str() {
        "ydr" => FileKind::Ydr,
        "ydd" => FileKind::Ydd,
        "yft" => FileKind::Yft,
        "ytd" => FileKind::Ytd,
        _ => return None,
    };
    let parsed = cw_rpf::rsc7::parse_rsc7(bytes).and_then(|raw| {
        Ok(match kind {
            FileKind::Ydr => CachedFile::Ydr(Arc::new(
                cw_resource::drawable::Drawable::from_resource(&raw)?,
            )),
            FileKind::Ydd => CachedFile::Ydd(Arc::new(
                cw_resource::drawable::DrawableDictionary::from_resource(&raw)?,
            )),
            FileKind::Yft => {
                CachedFile::Yft(Arc::new(cw_resource::frag::FragType::from_resource(&raw)?))
            }
            _ => CachedFile::Ytd(Arc::new(
                cw_resource::texture::TextureDictionary::from_resource(&raw)?,
            )),
        })
    });
    match parsed {
        Ok(f) => Some((kind, f)),
        Err(e) => {
            log::warn!("project file {name}: {e}");
            None
        }
    }
}

/// The project's model and texture files (`AddProjectFile`), parsed once per content: the world
/// draws them instead of the game's files of the same name.
pub fn project_files(p: &Project) -> Vec<(cw_world::FileKind, u32, cw_world::CachedFile)> {
    let mut snaps = FILE_SNAPS.lock();
    let mut next: Vec<FileSnap> = Vec::new();
    for e in &p.files {
        let FileData::Raw(bytes) = &e.data else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        let fp = bytes_fingerprint(bytes) ^ u64::from(joaat_lower(&e.name));
        if let Some(s) = snaps.iter().find(|s| s.0 == fp) {
            next.push(s.clone());
            continue;
        }
        if let Some((kind, f)) = parse_project_file(&e.name, bytes) {
            next.push((fp, (kind, joaat_lower(&e.stem()), f)));
        }
    }
    *snaps = next;
    snaps.iter().map(|s| s.1.clone()).collect()
}

type ArchSnap = (u32, u64, Vec<Arc<cw_world::archetype::Archetype>>);
static ARCH_SNAPS: parking_lot::Mutex<Vec<ArchSnap>> = parking_lot::Mutex::new(Vec::new());

struct HashWriter(std::collections::hash_map::DefaultHasher);

impl std::fmt::Write for HashWriter {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        use std::hash::Hasher;
        self.0.write(s.as_bytes());
        Ok(())
    }
}

/// The archetypes of the project's ytyp files (`AddProjectArchetypes`): an unchanged file keeps
/// its `Arc`s, so the world does not see a change.
pub fn project_archetypes(p: &Project) -> Vec<Arc<cw_world::archetype::Archetype>> {
    use std::fmt::Write;
    let mut snaps = ARCH_SNAPS.lock();
    let mut next: Vec<ArchSnap> = Vec::new();
    let mut out = Vec::new();
    for e in &p.files {
        let FileData::Ytyp(y) = &e.data else { continue };
        let name = if y.name_hash != 0 {
            y.name_hash
        } else {
            joaat_lower(&e.stem())
        };
        let mut w = HashWriter(std::collections::hash_map::DefaultHasher::new());
        let _ = write!(w, "{:?}", y.archetypes);
        let fp = std::hash::Hasher::finish(&w.0);
        let list = match snaps.iter().find(|(n, f, _)| *n == name && *f == fp) {
            Some((_, _, l)) => l.clone(),
            None => y
                .archetypes
                .iter()
                .map(|a| Arc::new(cw_world::archetype::Archetype::new(a.clone(), name)))
                .collect(),
        };
        out.extend(list.iter().cloned());
        next.push((name, fp, list));
    }
    *snaps = next;
    out
}

/// Build the world overlay for the project.
pub fn build_overlay(
    p: &Project,
    render_items: bool,
    render_gtav: bool,
    selected: Option<ItemRef>,
    cache: Option<&GameFileCache>,
) -> Overlay {
    let mut o = Overlay {
        hide_gtav_map: !render_gtav,
        ..Default::default()
    };
    if !render_items {
        return o;
    }
    let mut seen = HashSet::new();
    for e in &p.files {
        match &e.data {
            FileData::Ymap(y) => {
                let hash = joaat_lower(&e.stem());
                o.hidden_ymaps.insert(hash);
                seen.insert(hash);
                for (i, ent) in y.all_entities.iter().enumerate() {
                    let mlo_sets = ent.mlo.as_ref().map(|m| {
                        y.meta
                            .hash_array(&m.default_entity_sets)
                            .unwrap_or_default()
                    });
                    o.entities.push(OverlayEntity {
                        mlo_sets,
                        archetype: ent.def.archetype_name,
                        matrix: entity_matrix(ent),
                        lod_dist: ent.def.lod_dist,
                        lod_level: ent.def.lod_level,
                        ymap_hash: hash,
                        index: i,
                    });
                }
                for cg in &y.car_generators {
                    let dir = Vec3::new(cg.orient_x, cg.orient_y, 0.0);
                    let fwd = dir.normalize_or(Vec3::Y);
                    let side = Vec3::new(-fwd.y, fwd.x, 0.0) * cg.perpendicular_length;
                    let p0 = cg.position;
                    let half = dir;
                    let c = [
                        p0 - half - side,
                        p0 + half - side,
                        p0 + half + side,
                        p0 - half + side,
                    ];
                    for k in 0..4 {
                        o.lines.push((c[k], c[(k + 1) % 4], CARGEN_COLOUR));
                    }
                    o.lines.push((p0, p0 + half * 1.4, CARGEN_COLOUR));
                }
                for b in &y.box_occluders {
                    let v = ItemValue::BoxOccluder(*b);
                    if let Some(pos) = v.position() {
                        let len = b.i_length as f32 / 4.0;
                        let wid = b.i_width as f32 / 4.0;
                        let hei = b.i_height as f32 / 4.0;
                        // BoxOccluder: angle = atan2(cosZ, sinZ)
                        let ang = (b.i_cos_z as f32 / 32767.0).atan2(b.i_sin_z as f32 / 32767.0);
                        let m = Mat4::from_rotation_translation(Quat::from_rotation_z(ang), pos);
                        let h = Vec3::new(len, wid, hei) * 0.5;
                        add_box(&mut o.lines, m, -h, h, OCCL_COLOUR);
                    }
                }
                for pos in &y.distant_lod_light_positions {
                    add_cross(&mut o.lines, *pos, 0.5, LIGHT_COLOUR);
                }
                if !y.distant_lod_light_positions.is_empty() {
                    o.lod_light_positions
                        .insert(hash, Arc::new(y.distant_lod_light_positions.clone()));
                }
            }
            FileData::Ynd(y) => {
                for n in &y.nodes {
                    add_cross(&mut o.lines, n.position, 0.4, PATH_COLOUR);
                }
                let by_id: std::collections::HashMap<(u16, u16), Vec3> = y
                    .nodes
                    .iter()
                    .map(|n| ((n.raw.area_id, n.raw.node_id), n.position))
                    .collect();
                for n in &y.nodes {
                    for l in &n.links {
                        if let Some(t) = by_id.get(&(l.area_id, l.node_id)) {
                            o.lines.push((n.position, *t, PATH_COLOUR));
                        }
                    }
                }
            }
            FileData::Trains(t) => super::panels::paths::train_lines(t, &mut o.lines),
            FileData::Ynv(y) => {
                for poly in &y.polys {
                    let v = &poly.vertices;
                    for k in 0..v.len() {
                        o.lines.push((v[k], v[(k + 1) % v.len()], NAV_COLOUR));
                    }
                }
            }
            _ => {}
        }
    }
    // scenario and audio files are drawn and picked by the world overlays (`world::project_items`)
    let scenarios: Vec<_> = p
        .files
        .iter()
        .filter_map(|e| e.data.scenario().map(|y| (e.stem(), y)))
        .collect();
    let audio: Vec<_> = p
        .files
        .iter()
        .filter_map(|e| e.data.rel().map(|y| (e.name.clone(), y)))
        .collect();
    o.world_items = crate::world::project_items::build(&scenarios, &audio, cache);
    let ybns: Vec<_> = p
        .files
        .iter()
        .filter_map(|e| match &e.data {
            FileData::Ybn(b) => Some((e.stem(), &**b)),
            _ => None,
        })
        .collect();
    o.world_items.ybns = crate::world::project_items::snapshot_ybns(&ybns);
    let ynvs: Vec<_> = p
        .files
        .iter()
        .filter_map(|e| Some((super::ynv_cell(e)?, e.data.ynv()?)))
        .collect();
    o.world_items.ynvs = crate::world::project_items::snapshot_ynvs(&ynvs);
    o.archetypes = project_archetypes(p);
    o.files = project_files(p);
    if let Some(r) = selected
        && let Some(v) = get_item(p, r)
    {
        match (&v, r.kind) {
            (ItemValue::Entity(e), ItemKind::Entity) => {
                let m = entity_matrix(e);
                let (lo, hi) = cache
                    .and_then(|c| c.archetype(e.def.archetype_name))
                    .map(|a| (a.bb_min(), a.bb_max()))
                    .unwrap_or((Vec3::splat(-0.5), Vec3::splat(0.5)));
                add_box(&mut o.lines, m, lo, hi, SEL_COLOUR);
            }
            _ => {
                if let Some(pos) = v.position() {
                    add_cross(&mut o.lines, pos, 1.0, SEL_COLOUR);
                }
            }
        }
    }
    o
}
