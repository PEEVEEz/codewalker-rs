//! Heightmap and watermap overlays (port of `CodeWalker.Core/World/Heightmaps.cs` and
//! `Watermaps.cs`): the geometry CodeWalker draws for the "Show heightmaps" / "Show watermaps"
//! options and in the Heightmap / Watermap selection modes, plus the ray picking of both.

use std::collections::HashMap;
use std::sync::Arc;

use cw_formats::HeightmapFile;
use cw_formats::watermap::{WaterItem, WaterItemType, WatermapFile};
use cw_render::{LineVertex, Ray};
use cw_rpf::RpfManager;
use glam::{Vec3, Vec4};

/// CodeWalker's heightmap colours: minimum plane yellow, maximum plane green.
pub const HEIGHT_MIN_COLOUR: [u8; 4] = [128, 128, 0, 200];
/// Maximum plane colour.
pub const HEIGHT_MAX_COLOUR: [u8; 4] = [0, 128, 0, 60];

/// Cells per chunk edge.
pub const CHUNK: usize = 32;

/// Loaded heightmaps (`Heightmaps`).
#[derive(Default)]
pub struct Heightmaps {
    /// The files (`heightmap.dat`, `heightmapheistisland.dat` with DLC).
    pub files: Vec<(String, HeightmapFile)>,
}

impl Heightmaps {
    /// Load the heightmap files of the game.
    pub fn load(rpf: &RpfManager, dlc: bool) -> Self {
        let paths: &[&str] = if dlc {
            &[
                "update\\update.rpf\\common\\data\\levels\\gta5\\heightmap.dat",
                "update\\update.rpf\\common\\data\\levels\\gta5\\heightmapheistisland.dat",
            ]
        } else {
            &["common.rpf\\data\\levels\\gta5\\heightmap.dat"]
        };
        let mut h = Heightmaps::default();
        for p in paths {
            match rpf.get_file_data(p) {
                Some(Ok(data)) => match HeightmapFile::from_bytes(&data) {
                    Ok(f) => h.files.push(((*p).to_string(), f)),
                    Err(e) => log::warn!("heightmap {p}: {e}"),
                },
                Some(Err(e)) => log::warn!("heightmap {p}: {e}"),
                None => log::debug!("heightmap {p} not found"),
            }
        }
        h
    }
}

/// World position of a heightmap sample (`min + step * (x, y, height)`).
pub fn height_pos(f: &HeightmapFile, x: usize, y: usize, h: u8) -> Vec3 {
    let (w, ht) = (f.width as f32, f.height as f32);
    let step = (f.bb_max - f.bb_min) / Vec3::new((w - 1.0).max(1.0), (ht - 1.0).max(1.0), 255.0);
    f.bb_min + step * Vec3::new(x as f32, y as f32, h as f32)
}

/// Cell size in metres.
pub fn cell_size(f: &HeightmapFile) -> Vec3 {
    (f.bb_max - f.bb_min)
        / Vec3::new(
            (f.width as f32 - 1.0).max(1.0),
            (f.height as f32 - 1.0).max(1.0),
            255.0,
        )
}

/// Triangles of one chunk (`BuildHeightmapVertices` for the cells of the chunk, both planes).
/// `stride` > 1 samples every n-th cell (distant chunks).
pub fn chunk_triangles(f: &HeightmapFile, cx: usize, cy: usize, stride: usize) -> Vec<LineVertex> {
    let (w, h) = (f.width as usize, f.height as usize);
    let stride = stride.max(1);
    let mut out = Vec::new();
    if w < 2 || h < 2 || f.max_heights.len() < w * h || f.min_heights.len() < w * h {
        return out;
    }
    let x0 = cx * CHUNK;
    let y0 = cy * CHUNK;
    let x1 = (x0 + CHUNK).min(w - 1);
    let y1 = (y0 + CHUNK).min(h - 1);
    for (plane, colour) in [
        (&f.min_heights, HEIGHT_MIN_COLOUR),
        (&f.max_heights, HEIGHT_MAX_COLOUR),
    ] {
        let mut yo = y0;
        while yo < y1 {
            let yi = (yo + stride).min(h - 1);
            let mut xo = x0;
            while xo < x1 {
                let xi = (xo + stride).min(w - 1);
                let p = |x: usize, y: usize| height_pos(f, x, y, plane[y * w + x]);
                let (v1, v2, v3, v4) = (p(xo, yo), p(xi, yo), p(xo, yi), p(xi, yi));
                for v in [v1, v2, v3, v3, v2, v4] {
                    out.push(LineVertex::new(v, colour));
                }
                xo += stride;
            }
            yo += stride;
        }
    }
    out
}

/// Number of chunks of a heightmap in x and y.
pub fn chunk_counts(f: &HeightmapFile) -> (usize, usize) {
    let (w, h) = (f.width as usize, f.height as usize);
    (
        w.saturating_sub(1).div_ceil(CHUNK),
        h.saturating_sub(1).div_ceil(CHUNK),
    )
}

/// Cache of chunk geometry keyed by `(file, cx, cy, stride)`.
#[derive(Default)]
pub struct ChunkCache {
    map: HashMap<(usize, usize, usize, usize), Arc<Vec<LineVertex>>>,
}

impl ChunkCache {
    /// Geometry of a chunk (built on first use).
    pub fn get(
        &mut self,
        file: usize,
        f: &HeightmapFile,
        cx: usize,
        cy: usize,
        stride: usize,
    ) -> Arc<Vec<LineVertex>> {
        if self.map.len() > 300 {
            self.map.clear();
        }
        self.map
            .entry((file, cx, cy, stride))
            .or_insert_with(|| Arc::new(chunk_triangles(f, cx, cy, stride)))
            .clone()
    }

    /// Forget everything.
    pub fn clear(&mut self) {
        self.map.clear();
    }
}

/// Stride (cells) for a chunk at `dist` metres: finer near the camera.
pub fn stride_for(f: &HeightmapFile, dist: f32) -> usize {
    let cs = cell_size(f).x.max(0.01);
    let want = (dist / 40.0 / cs).floor() as usize;
    match want {
        0 => 1,
        1 => 2,
        2..=3 => 4,
        4..=7 => 8,
        _ => 16,
    }
}

/// Ray / heightmap hit: marches the ray through the maximum plane and returns the cell and the
/// ray parameter of the first point at or below the surface.
pub fn pick_heightmap(f: &HeightmapFile, ray: &Ray, max_t: f32) -> Option<(usize, usize, f32)> {
    let (w, h) = (f.width as usize, f.height as usize);
    if w < 2 || h < 2 || f.max_heights.len() < w * h {
        return None;
    }
    let cs = cell_size(f);
    let step_len = (cs.x.min(cs.y) * 0.5).max(0.05);
    let dir_len = ray.dir.length().max(1e-9);
    let dt = step_len / dir_len;
    let mut t = 0.0f32;
    let mut prev_above = false;
    let mut prev_t = 0.0f32;
    while t * dir_len < max_t {
        let p = ray.at(t);
        let fx = (p.x - f.bb_min.x) / cs.x;
        let fy = (p.y - f.bb_min.y) / cs.y;
        if fx >= 0.0 && fy >= 0.0 && fx < (w - 1) as f32 && fy < (h - 1) as f32 {
            let (xi, yi) = (fx as usize, fy as usize);
            let top = f.bb_min.z + f.max_heights[yi * w + xi] as f32 * cs.z;
            let bottom = f.bb_min.z + f.min_heights[yi * w + xi] as f32 * cs.z;
            let inside = p.z <= top && p.z >= bottom;
            if inside && (prev_above || t == 0.0) {
                return Some((xi, yi, t));
            }
            prev_above = p.z > top;
            prev_t = t;
        } else {
            prev_above = false;
        }
        let _ = prev_t;
        t += dt;
    }
    None
}

// ------------------------------------------------------------------------- watermap

/// One drawable water item (river, lake or pool) with its quads.
#[derive(Clone, Debug)]
pub struct WaterShape {
    /// Item type.
    pub ty: WaterItemType,
    /// Index in the file's river / lake / pool array.
    pub index: usize,
    /// Quads `[p1, p2, p3, p4]` (triangles p1 p2 p3 and p3 p2 p4).
    pub quads: Vec<[Vec3; 4]>,
    /// Colour with alpha 128.
    pub colour: [u8; 4],
}

fn river_quads(river: &WaterItem) -> Vec<[Vec3; 4]> {
    let mut out = Vec::new();
    if river.vectors.len() <= 1 {
        return out;
    }
    let rwid = 20.0;
    let v: Vec<Vec3> = river.vectors.iter().map(|v: &Vec4| v.truncate()).collect();
    let mut quads: Vec<[Vec3; 4]> = Vec::with_capacity(v.len() - 1);
    let li = v.len() - 1;
    for i in 1..v.len() {
        let (vo, vi) = (v[i - 1], v[i]);
        let mut dir = (vi - vo).normalize_or_zero();
        let mut sid = dir.cross(Vec3::Z).normalize_or_zero();
        if dir.z.abs() > 0.95 {
            dir = Vec3::Y;
            sid = Vec3::X;
        }
        quads.push([
            vo - sid * rwid,
            vo + sid * rwid,
            vi - sid * rwid,
            vi + sid * rwid,
        ]);
        // river ends (triangles drawn as degenerate quads: p4 = p3)
        if i == 1 {
            let (p, s, d) = (vo, -sid, -dir);
            out.push([p, p + s * rwid, p + d * rwid, p + d * rwid]);
            out.push([p, p + d * rwid, p - s * rwid, p - s * rwid]);
        }
        if i == li {
            let (p, s, d) = (vi, sid, dir);
            out.push([p, p + s * rwid, p + d * rwid, p + d * rwid]);
            out.push([p, p + d * rwid, p - s * rwid, p - s * rwid]);
        }
    }
    for i in 1..quads.len() {
        let o = i - 1;
        let m3 = (quads[o][2] + quads[i][0]) * 0.5;
        let m4 = (quads[o][3] + quads[i][1]) * 0.5;
        quads[o][2] = m3;
        quads[i][0] = m3;
        quads[o][3] = m4;
        quads[i][1] = m4;
    }
    out.extend(quads);
    out
}

fn lake_quads(lake: &WaterItem) -> Vec<[Vec3; 4]> {
    let lp = lake.position;
    lake.vectors
        .iter()
        .map(|vi| {
            let vp = Vec3::new(vi.x, vi.y, lp.z);
            [
                vp + Vec3::new(vi.z, -vi.w, 0.0),
                vp + Vec3::new(vi.z, vi.w, 0.0),
                vp + Vec3::new(-vi.z, -vi.w, 0.0),
                vp + Vec3::new(-vi.z, vi.w, 0.0),
            ]
        })
        .collect()
}

fn pool_quads(pool: &WaterItem) -> Vec<[Vec3; 4]> {
    let (pp, ps) = (pool.position, pool.size);
    vec![[
        pp + Vec3::new(ps.x, -ps.y, 0.0),
        pp + Vec3::new(ps.x, ps.y, 0.0),
        pp + Vec3::new(-ps.x, -ps.y, 0.0),
        pp + Vec3::new(-ps.x, ps.y, 0.0),
    ]]
}

/// The water items of a watermap with their geometry (`BuildWatermapVertices`).
pub fn water_shapes(f: &WatermapFile) -> Vec<WaterShape> {
    let mut out = Vec::new();
    let mut add = |ty: WaterItemType, items: &[WaterItem], f: fn(&WaterItem) -> Vec<[Vec3; 4]>| {
        for (i, it) in items.iter().enumerate() {
            let quads = f(it);
            if quads.is_empty() {
                continue;
            }
            let mut c = it.colour;
            c[3] = 128;
            out.push(WaterShape {
                ty,
                index: i,
                quads,
                colour: c,
            });
        }
    };
    add(WaterItemType::River, &f.rivers, river_quads);
    add(WaterItemType::Lake, &f.lakes, lake_quads);
    add(WaterItemType::Pool, &f.pools, pool_quads);
    out
}

/// Triangle vertices of all shapes.
pub fn shapes_triangles(shapes: &[WaterShape]) -> Vec<LineVertex> {
    let mut v = Vec::new();
    for s in shapes {
        for q in &s.quads {
            for p in [q[0], q[1], q[2], q[2], q[1], q[3]] {
                v.push(LineVertex::new(p, s.colour));
            }
        }
    }
    v
}

/// Closest ray hit of a shape's quads.
pub fn ray_shape(s: &WaterShape, ray: &Ray) -> Option<f32> {
    let mut best: Option<f32> = None;
    for q in &s.quads {
        for (a, b, c) in [(q[0], q[1], q[2]), (q[2], q[1], q[3])] {
            if let Some(t) = cw_world::collision::ray_triangle(ray.origin, ray.dir, a, b, c)
                && t > 0.0
                && best.is_none_or(|bt| t < bt)
            {
                best = Some(t);
            }
        }
    }
    best
}

/// Loaded watermap with its shapes.
pub struct Watermaps {
    /// The file.
    pub file: WatermapFile,
    /// Shapes.
    pub shapes: Vec<WaterShape>,
    /// Triangles for drawing.
    pub tris: Arc<Vec<LineVertex>>,
}

impl Watermaps {
    /// Load `waterheight.dat` (empty when the file is missing).
    pub fn load(rpf: &RpfManager) -> Self {
        let path = "common.rpf\\data\\levels\\gta5\\waterheight.dat";
        let file = match rpf.get_file_data(path) {
            Some(Ok(d)) => WatermapFile::from_bytes(&d)
                .map_err(|e| log::warn!("watermap: {e}"))
                .unwrap_or_default(),
            Some(Err(e)) => {
                log::warn!("watermap: {e}");
                WatermapFile::default()
            }
            None => WatermapFile::default(),
        };
        let shapes = water_shapes(&file);
        let tris = Arc::new(shapes_triangles(&shapes));
        Self { file, shapes, tris }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_map(w: u16, h: u16, max: u8, min: u8) -> HeightmapFile {
        HeightmapFile {
            width: w,
            height: h,
            bb_min: Vec3::new(0.0, 0.0, 0.0),
            bb_max: Vec3::new((w - 1) as f32 * 10.0, (h - 1) as f32 * 10.0, 255.0),
            max_heights: vec![max; w as usize * h as usize],
            min_heights: vec![min; w as usize * h as usize],
            ..Default::default()
        }
    }

    #[test]
    fn height_positions_follow_the_step() {
        let f = flat_map(5, 5, 100, 20);
        assert_eq!(height_pos(&f, 2, 3, 100), Vec3::new(20.0, 30.0, 100.0));
        assert_eq!(cell_size(&f), Vec3::new(10.0, 10.0, 1.0));
    }

    #[test]
    fn chunk_triangles_cover_both_planes() {
        let f = flat_map(5, 5, 100, 20);
        let t = chunk_triangles(&f, 0, 0, 1);
        // 4x4 cells * 2 planes * 6 vertices
        assert_eq!(t.len(), 4 * 4 * 2 * 6);
        assert_eq!(t[0].color, HEIGHT_MIN_COLOUR);
        assert_eq!(t[t.len() - 1].color, HEIGHT_MAX_COLOUR);
        assert_eq!(chunk_counts(&f), (1, 1));
        // stride 2 halves each axis
        assert_eq!(chunk_triangles(&f, 0, 0, 2).len(), 2 * 2 * 2 * 6);
    }

    #[test]
    fn ray_marches_to_the_surface() {
        let f = flat_map(40, 40, 100, 0);
        let ray = Ray {
            origin: Vec3::new(55.0, 77.0, 500.0),
            dir: Vec3::NEG_Z,
        };
        let (x, y, t) = pick_heightmap(&f, &ray, 2000.0).unwrap();
        assert_eq!((x, y), (5, 7));
        assert!((t - 400.0).abs() <= 6.0, "{t}");
        let off = Ray {
            origin: Vec3::new(-50.0, 0.0, 500.0),
            dir: Vec3::NEG_Z,
        };
        assert!(pick_heightmap(&f, &off, 2000.0).is_none());
    }

    #[test]
    fn lake_and_pool_quads_are_axis_aligned() {
        let pool = WaterItem {
            ty: WaterItemType::Pool,
            position: Vec3::new(10.0, 20.0, 3.0),
            size: Vec3::new(2.0, 4.0, 0.0),
            ..Default::default()
        };
        let q = pool_quads(&pool);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0][0], Vec3::new(12.0, 16.0, 3.0));
        assert_eq!(q[0][3], Vec3::new(8.0, 24.0, 3.0));
        let lake = WaterItem {
            ty: WaterItemType::Lake,
            position: Vec3::new(0.0, 0.0, 7.0),
            vectors: vec![Vec4::new(100.0, 200.0, 5.0, 6.0)],
            ..Default::default()
        };
        let lq = lake_quads(&lake);
        assert_eq!(lq[0][0], Vec3::new(105.0, 194.0, 7.0));
        let s = WaterShape {
            ty: WaterItemType::Pool,
            index: 0,
            quads: q,
            colour: [0, 0, 255, 128],
        };
        let ray = Ray {
            origin: Vec3::new(10.0, 20.0, 10.0),
            dir: Vec3::NEG_Z,
        };
        assert!((ray_shape(&s, &ray).unwrap() - 7.0).abs() < 1e-4);
    }

    #[test]
    fn river_has_end_caps_and_joined_segments() {
        let river = WaterItem {
            ty: WaterItemType::River,
            vectors: vec![
                Vec4::new(0.0, 0.0, 0.0, 0.0),
                Vec4::new(0.0, 100.0, 0.0, 0.0),
                Vec4::new(0.0, 200.0, 0.0, 0.0),
            ],
            ..Default::default()
        };
        let q = river_quads(&river);
        // 2 x 2 end cap triangles + 2 segments
        assert_eq!(q.len(), 6);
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

    /// Real game data: heightmap, watermap, water quads and audio placements of the game.
    #[test]
    #[ignore = "needs the game"]
    fn real_game_maps_water_and_audio() {
        let Some(rpf) = manager() else {
            eprintln!("no game");
            return;
        };
        let h = Heightmaps::load(&rpf, true);
        assert!(!h.files.is_empty(), "no heightmap");
        for (n, f) in &h.files {
            let (cx, cy) = chunk_counts(f);
            let t = chunk_triangles(f, cx / 2, cy / 2, 1);
            println!(
                "{n}: {}x{} bb {:?}..{:?}, chunk grid {cx}x{cy}, centre chunk {} verts",
                f.width,
                f.height,
                f.bb_min,
                f.bb_max,
                t.len()
            );
            assert!(f.bb_max.x > f.bb_min.x && !t.is_empty());
            // a ray from above the middle of the map must hit the heightmap
            let mid = (f.bb_min + f.bb_max) * 0.5;
            let ray = Ray {
                origin: Vec3::new(mid.x, mid.y, f.bb_max.z + 500.0),
                dir: Vec3::NEG_Z,
            };
            let hit = pick_heightmap(f, &ray, 5000.0);
            println!("  centre pick {hit:?}");
        }
        let w = Watermaps::load(&rpf);
        println!(
            "watermap: {} rivers {} lakes {} pools -> {} shapes, {} verts",
            w.file.rivers.len(),
            w.file.lakes.len(),
            w.file.pools.len(),
            w.shapes.len(),
            w.tris.len()
        );
        assert!(!w.shapes.is_empty());
        let water = cw_world::water::Water::load(&rpf, true);
        println!(
            "water: {} quads {} calming {} wave",
            water.water_quads.len(),
            water.calming_quads.len(),
            water.wave_quads.len()
        );
        assert!(!water.water_quads.is_empty());
        let a = super::super::audio::AudioZones::load(&rpf, true);
        let zones = a
            .placements
            .iter()
            .filter(|p| p.kind == super::super::audio::AudioKind::AmbientZone)
            .count();
        let rules = a
            .placements
            .iter()
            .filter(|p| p.kind == super::super::audio::AudioKind::AmbientRule)
            .count();
        let ems = a.placements.len() - zones - rules;
        println!("audio: {zones} zones {rules} rules {ems} emitters");
        assert!(zones > 100 && rules > 100 && ems > 100);
        // sanity: positions are inside the game world
        let bad = a
            .placements
            .iter()
            .filter(|p| p.position.abs().max_element() > 20000.0)
            .count();
        println!("audio placements outside +-20000: {bad}");
        for p in a.placements.iter().take(3) {
            println!(
                "{} {} pos {:?} shape {:?} hitbox {:?}..{:?} r {}",
                p.kind.short_name(),
                p.name_string(),
                p.position,
                p.shape,
                p.hitbox_min,
                p.hitbox_max,
                p.hit_sphere_rad
            );
        }
        assert!(bad * 20 < a.placements.len());
    }
}
