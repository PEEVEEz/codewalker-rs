//! Real data diagnostic of blurry ground at street level (`GTA_FOLDER`; run with
//! `cargo test --release -p codewalker lod_diag -- --ignored --nocapture`).
//!
//! Runs the world view's pipeline (world update, `visible_entities_with`, the conversion of
//! `convert_world_drawable_ex`) at downtown street cameras until it settles, then lists every
//! LOD / SLOD entity drawn near the camera with the reason it is drawn, the conversion failures
//! and the geometries that cannot be decoded or use decal / terrain shaders.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use cw_core::JenkIndex;
use cw_world::{
    CacheOptions, GameFileCache, LoadState, LodLevel, VisibilityOptions, VisibleEntity, World,
};
use glam::Vec3;
use parking_lot::RwLock;

fn cache() -> Option<Arc<GameFileCache>> {
    let folder = std::env::var("GTA_FOLDER").ok()?;
    cw_crypto::GtaKeys::load_for_game(&folder, false, None).ok()?;
    let opts = cw_rpf::manager::RpfManagerOptions::default();
    let rpf = Arc::new(cw_rpf::RpfManager::init_with_progress(&folder, &opts, &|_| {}).ok()?);
    let cache = Arc::new(GameFileCache::new(rpf, CacheOptions::default()));
    cache.init(|_| {});
    Some(cache)
}

fn name(h: u32) -> String {
    JenkIndex::global().name_or_hex(h)
}

/// Conversion state of a drawable id: `Ok` or the error.
type Converted = HashMap<(usize, usize), (u32, Result<(), String>)>;
type ConvResult = ((usize, usize), u32, Result<(), String>);

/// Bring the world at `cam` to a steady state like the world view does: select with the
/// "model ready" test, convert what is selected, repeat until nothing new shows up.
pub(super) fn settle_like_app(
    cache: &Arc<GameFileCache>,
    world: &mut World,
    cam: Vec3,
    opts: &VisibilityOptions,
    conv: &mut Converted,
    known: &Arc<RwLock<HashSet<u64>>>,
) -> Vec<VisibleEntity> {
    let mut quiet = 0;
    let mut vis = Vec::new();
    for _ in 0..3000 {
        cache.begin_frame();
        world.update(cam);
        let ready = |e: &VisibleEntity| {
            e.drawable
                .as_ref()
                .is_some_and(|d| conv.get(&d.id()).is_some_and(|s| s.0 == e.archetype_hash))
        };
        vis = world.visible_entities_with(cam, opts, &ready);
        let todo: Vec<VisibleEntity> = vis
            .iter()
            .filter(|e| {
                e.drawable
                    .as_ref()
                    .is_some_and(|d| !conv.get(&d.id()).is_some_and(|s| s.0 == e.archetype_hash))
            })
            .cloned()
            .collect();
        let results: Vec<ConvResult> = {
            use rayon::prelude::*;
            todo.par_iter()
                .map(|e| {
                    let dr = e.drawable.as_ref().expect("filtered");
                    let r = super::convert_world_drawable_ex(
                        cache,
                        dr,
                        e.archetype_hash,
                        e.archetype.texture_dict(),
                        true,
                        known,
                        false,
                    )
                    .map(|(_, keys, _, _)| {
                        known.write().extend(keys);
                    });
                    (dr.id(), e.archetype_hash, r)
                })
                .collect()
        };
        let new = results.len();
        for (id, a, r) in results {
            conv.insert(id, (a, r));
        }
        let pending = vis.iter().filter(|e| e.drawable_pending).count();
        if new == 0 && pending == 0 && cache.stats().pending == 0 {
            quiet += 1;
            if quiet > 5 {
                break;
            }
        } else {
            quiet = 0;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    vis
}

/// Distance from `cam` to the bounding sphere.
fn sphere_dist(e: &VisibleEntity, cam: Vec3) -> f32 {
    ((e.bs_center - cam).length() - e.bs_radius).max(0.0)
}

fn analyse(cache: &Arc<GameFileCache>, label: &str, cam: Vec3) {
    let opts = VisibilityOptions::default();
    let mut world = World::new(cache.clone());
    let mut conv: Converted = HashMap::new();
    let known = Arc::new(RwLock::new(HashSet::new()));
    let t0 = std::time::Instant::now();
    let vis = settle_like_app(cache, &mut world, cam, &opts, &mut conv, &known);
    let st = cache.stats();
    println!(
        "\n=== {label} {cam}: {} visible, {} converted, settled in {:.1}s, cache {} files {} / {} MB",
        vis.len(),
        conv.len(),
        t0.elapsed().as_secs_f32(),
        st.files,
        st.used_bytes >> 20,
        st.budget_bytes >> 20
    );
    let idx = cache.index();
    let tree = world.lod_tree();
    let ymaps = world.loaded_ymaps();
    let slot_of: HashMap<u32, usize> = ymaps
        .iter()
        .enumerate()
        .map(|(i, (h, _))| (*h, i))
        .collect();
    let node_of = |e: &VisibleEntity| -> Option<usize> {
        let s = *slot_of.get(&e.ymap_hash)?;
        let base = tree.ymap_base[s];
        (base..base + tree.ymap_len[s]).find(|&k| tree.nodes[k].entity_index == e.entity_index)
    };
    let mut children_of: HashMap<u32, Vec<u32>> = HashMap::new();
    for n in idx.ymap_hierarchy.values().chain(idx.uncached_nodes.iter()) {
        if n.parent_name.0 != 0 {
            children_of
                .entry(n.parent_name.0)
                .or_default()
                .push(n.name.0);
        }
    }
    if std::env::var("CW_YMAPS").is_ok() {
        let mut names: Vec<String> = ymaps.iter().map(|(h, _)| name(*h)).collect();
        names.sort();
        println!("  ymaps: {names:?}");
    }
    let drawn_nodes: HashSet<usize> = vis.iter().filter_map(node_of).collect();
    let dist = |n: usize| (tree.nodes[n].position - cam).length();
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    for e in &vis {
        if matches!(e.lod_level, LodLevel::Hd | LodLevel::OrphanHd) || e.interior_index.is_some() {
            continue;
        }
        let d = sphere_dist(e, cam);
        if d > 150.0 {
            continue;
        }
        let Some(n) = node_of(e) else { continue };
        let node = &tree.nodes[n];
        let kids = &node.children;
        let in_range = dist(n) <= node.child_lod_dist
            || kids.iter().any(|&c| dist(c) <= tree.nodes[c].lod_dist);
        let kids_drawn = kids.iter().filter(|c| drawn_nodes.contains(c)).count();
        let reason = if node.num_children == 0 {
            "no children declared".to_string()
        } else if kids.len() < node.num_children as usize {
            // missing children: which child ymaps are not loaded
            let yh = ymaps[node.ymap_slot].0;
            let mut parts = Vec::new();
            for ch in children_of.get(&yh).into_iter().flatten() {
                if slot_of.contains_key(ch) {
                    continue;
                }
                let inside = idx.map_node(*ch).is_some_and(|nd| {
                    let (a, b) = (nd.streaming_extents_min, nd.streaming_extents_max);
                    cam.x >= a.x && cam.x <= b.x && cam.y >= a.y && cam.y <= b.y
                });
                let st = match cache.request_ymap(*ch) {
                    LoadState::Loaded(_) => "loaded",
                    LoadState::Pending => "pending",
                    LoadState::Missing => "missing",
                    LoadState::Error(_) => "error",
                };
                if inside {
                    parts.push(format!("{} (in extents, {st})", name(*ch)));
                }
                // the children of this node in the unloaded ymap
                if let LoadState::Loaded(y) = cache.load_ymap(*ch) {
                    let my_index = (node.entity_index) as i32;
                    for ce in &y.all_entities {
                        let d = &ce.def;
                        if d.parent_index == my_index && d.lod_in_parent_ymap() {
                            let ld = if d.lod_dist <= 0.0 {
                                idx.archetype(d.archetype_name)
                                    .map(|a| a.lod_dist())
                                    .unwrap_or(0.0)
                            } else {
                                d.lod_dist
                            };
                            let nd = idx.map_node(*ch);
                            parts.push(format!(
                                "child {} in {} at {:.0} m lodDist {:.0}, extents {:?}",
                                name(d.archetype_name),
                                name(*ch),
                                (d.position - cam).length(),
                                ld,
                                nd.map(|n| (n.streaming_extents_min, n.streaming_extents_max))
                            ));
                        }
                    }
                }
            }
            format!(
                "children missing {}/{} (child ymaps not loaded with camera in extents: {:?})",
                kids.len(),
                node.num_children,
                parts
            )
        } else if !in_range {
            let nearest = kids
                .iter()
                .map(|&c| dist(c) - tree.nodes[c].lod_dist)
                .fold(f32::MAX, f32::min);
            format!(
                "children out of range (parent {:.0} > childLodDist {:.0}, nearest child {:.0} m beyond its lodDist)",
                dist(n),
                node.child_lod_dist,
                nearest
            )
        } else {
            // waiting for children
            let mut st = Vec::new();
            for &c in kids {
                let cn = &tree.nodes[c];
                let Some(a) = &cn.archetype else {
                    st.push("no archetype".to_string());
                    continue;
                };
                let s = match cache.try_get_drawable(a) {
                    LoadState::Loaded(dr) => match conv.get(&dr.id()) {
                        Some((ah, Ok(()))) if *ah == a.hash => continue,
                        Some((ah, Err(e))) if *ah == a.hash => format!("failed: {e}"),
                        Some(_) => "converted for another archetype".to_string(),
                        None => "not converted".to_string(),
                    },
                    LoadState::Pending => "drawable pending".to_string(),
                    LoadState::Missing => "drawable missing".to_string(),
                    LoadState::Error(e) => format!("drawable error {e}"),
                };
                st.push(format!("{}: {s}", name(a.hash)));
            }
            format!(
                "waiting for children ({kids_drawn}/{} drawn): {st:?}",
                kids.len()
            )
        };
        let key = reason.split(" (").next().unwrap_or("").to_string();
        *reasons.entry(key).or_default() += 1;
        println!(
            "  {:?} {} [{}] at {:.0} m (r {:.0}): {reason}",
            e.lod_level,
            name(e.archetype_hash),
            name(e.ymap_hash),
            d,
            e.bs_radius
        );
    }
    println!("  LOD/SLOD within 150 m by reason: {reasons:?}");

    if std::env::var("CW_DUMP").is_ok() {
        for e in &vis {
            let hd = matches!(e.lod_level, LodLevel::Hd | LodLevel::OrphanHd);
            let filter = std::env::var("CW_DUMP_NAME").ok();
            let range = if filter.is_some() {
                60.0
            } else if hd {
                5.0
            } else {
                150.0
            };
            if (hd && std::env::var("CW_DUMP_HD").is_err())
                || sphere_dist(e, cam) > range
                || filter
                    .as_ref()
                    .is_some_and(|f| !name(e.archetype_hash).contains(f.as_str()))
            {
                continue;
            }
            dump_entity(cache, e, cam);
        }
    }

    // ymaps near the camera that are not part of the world although they hold HD entities
    // within their own LOD distance (streaming extents / parent chain problems)
    let r = Vec3::splat(300.0);
    for nd in world.map_store().in_box(cam - r, cam + r) {
        let h = nd.name.0;
        if slot_of.contains_key(&h) {
            continue;
        }
        let LoadState::Loaded(y) = cache.load_ymap(h) else {
            continue;
        };
        let mut in_range = 0;
        let mut nearest = f32::MAX;
        for e in &y.all_entities {
            let d = &e.def;
            if d.lod_level != 0 && d.lod_level != 5 {
                continue;
            }
            let ld = if d.lod_dist <= 0.0 {
                idx.archetype(d.archetype_name)
                    .map(|a| a.lod_dist())
                    .unwrap_or(0.0)
            } else {
                d.lod_dist
            };
            let dd = (d.position - cam).length();
            nearest = nearest.min(dd - ld);
            if dd <= ld {
                in_range += 1;
            }
        }
        if in_range == 0 {
            continue;
        }
        let (a, b) = (nd.streaming_extents_min, nd.streaming_extents_max);
        let inside = cam.x >= a.x && cam.x <= b.x && cam.y >= a.y && cam.y <= b.y;
        let parent = y.cmap_data.parent;
        println!(
            "  NOT LOADED {} ({} HD in range, nearest {nearest:.0}) extents {a}..{b} cam inside {inside}, parent {} loaded {}, flags {} scripted {}",
            name(h),
            in_range,
            name(parent),
            parent == 0 || slot_of.contains_key(&parent),
            y.cmap_data.flags,
            y.is_scripted()
        );
    }

    // conversion failures and geometry level problems of what is drawn near the camera
    let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut shader_count: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut seen = HashSet::new();
    for e in &vis {
        let Some(dr) = &e.drawable else { continue };
        let near = sphere_dist(e, cam) <= 150.0;
        if let Some((_, Err(err))) = conv.get(&dr.id()) {
            let shaders: Vec<String> = dr
                .base()
                .and_then(|b| b.shader_group.as_ref())
                .map(|g| g.shaders.iter().map(crate::convert::shader_name).collect())
                .unwrap_or_default();
            failures.entry(err.clone()).or_default().push(format!(
                "{} {:?} {:.0} m {shaders:?}",
                name(e.archetype_hash),
                e.lod_level,
                sphere_dist(e, cam)
            ));
        }
        if !near || !seen.insert(dr.id()) {
            continue;
        }
        let Some(base) = dr.base() else { continue };
        let group = base.shader_group.as_ref();
        let models = crate::convert::LODS
            .iter()
            .map(|l| base.models_for_lod(*l))
            .find(|m| !m.is_empty())
            .unwrap_or(&[]);
        for m in models {
            for g in &m.geometries {
                let sh = group.and_then(|gr| gr.shaders.get(g.shader_id as usize));
                let sn = sh.map(crate::convert::shader_name).unwrap_or_default();
                let ent = shader_count.entry(sn).or_default();
                ent.0 += 1;
                if g.decode_mesh().is_err() {
                    ent.1 += 1;
                }
                if !matches!(e.lod_level, LodLevel::Hd | LodLevel::OrphanHd) {
                    ent.2 += 1;
                }
            }
        }
    }
    println!("  conversion failures:");
    for (err, list) in &failures {
        println!("    {err}: {} {:?}", list.len(), &list[..list.len().min(8)]);
    }
    println!("  shaders of geometries within 150 m (count, decode errors, on LOD entities):");
    for (sn, c) in &shader_count {
        let l = sn.to_ascii_lowercase();
        let tag = if l.contains("decal") {
            " [decal]"
        } else if l.contains("terrain") {
            " [terrain]"
        } else {
            ""
        };
        println!("    {sn}{tag}: {c:?}");
    }
}

#[test]
#[ignore = "needs GTA_FOLDER"]
fn street_level_lod_parents() {
    let Some(cache) = cache() else { return };
    let cams: Vec<(&str, Vec3)> = match std::env::var("CW_CAMS") {
        Ok(s) => s
            .split(';')
            .filter_map(|c| {
                let v: Vec<f32> = c.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                (v.len() == 3).then(|| ("custom", Vec3::new(v[0], v[1], v[2])))
            })
            .collect(),
        Err(_) => vec![
            ("Legion Square", Vec3::new(195.0, -935.0, 40.0)),
            ("Pillbox Hill / Power St", Vec3::new(60.0, -750.0, 55.0)),
            ("Alta St", Vec3::new(240.0, -650.0, 50.0)),
            ("Vespucci Blvd", Vec3::new(-250.0, -880.0, 40.0)),
            ("Strawberry Ave", Vec3::new(200.0, -1300.0, 40.0)),
        ],
    };
    for (label, cam) in cams {
        analyse(&cache, label, cam);
    }
}

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

pub(super) fn headless() -> Option<cw_render::Renderer> {
    use cw_render::wgpu;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: cw_render::optional_features() & adapter.features(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()?;
    Some(cw_render::Renderer::from_device(device, queue))
}

/// Street level renders through the world view's pipeline (`CW_CAMS` = "x,y,z;..." and
/// `CW_YAWS` = "a,b,..." in radians; `CW_HEADLESS_DIR` receives `street_<i>_<yaw>.png`).
#[test]
#[ignore = "needs GTA_FOLDER and a GPU"]
fn street_level_render() {
    use cw_render::{Camera, Instance, Scene, ViewOptions};
    use cw_world::timecycle::Timecycle;
    use cw_world::weather::{GlobalLights, LightingOptions, Weather};
    let Some(cache) = cache() else { return };
    let Some(mut r) = headless() else { return };
    let rpf = cache.rpf().clone();
    let mut tc = Timecycle::load(&rpf).expect("time.xml");
    let mut weather = Weather::load(&rpf, true).expect("weather.xml");
    weather.set_next_weather("EXTRASUNNY");
    weather.current_weather_type = weather.next_weather_type;
    tc.set_time(13.0);
    weather.update(0.0, &tc);
    let lights = GlobalLights::compute(&tc, &weather, 13.0, &LightingOptions::default());
    let app_env = std::env::var("CW_APPENV").is_ok();
    let eo = super::env_panel::EnvOptions {
        hdr: app_env,
        ..Default::default()
    };
    let mut env = super::env_panel::build_environment(&weather.current_values, &lights, &eo);
    env.shadows = app_env;
    println!(
        "env: light {:?} amb {:?} nat {:?}/{:?} art {:?}/{:?} dir {:?}",
        env.light_colour,
        env.light_amb_colour,
        env.natural_up,
        env.natural_down,
        env.artificial_up,
        env.artificial_down,
        env.light_dir
    );
    r.set_environment(Some(env));
    let cams: Vec<Vec3> = std::env::var("CW_CAMS")
        .unwrap_or_else(|_| "195,-935,40".into())
        .split(';')
        .filter_map(|c| {
            let v: Vec<f32> = c.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (v.len() == 3).then(|| Vec3::new(v[0], v[1], v[2]))
        })
        .collect();
    let yaws: Vec<f32> = std::env::var("CW_YAWS")
        .unwrap_or_else(|_| "0,1.5708,3.1416,4.7124".into())
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    let pitch: f32 = std::env::var("CW_PITCH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(-0.25);
    let dir = std::env::var("CW_HEADLESS_DIR").ok();
    let (w, h) = (900u32, 560u32);
    let opts = VisibilityOptions::default();
    for (ci, pos) in cams.iter().enumerate() {
        let mut world = World::new(cache.clone());
        let mut conv: Converted = HashMap::new();
        let known = Arc::new(RwLock::new(HashSet::new()));
        let vis = settle_like_app(&cache, &mut world, *pos, &opts, &mut conv, &known);
        // models of the final selection, like the world view uploads them
        let gpu_known = RwLock::new(HashSet::new());
        let mut models: HashMap<((usize, usize), u32), Option<cw_render::ModelId>> = HashMap::new();
        let mut scene = Scene::default();
        for e in &vis {
            let Some(dr) = &e.drawable else { continue };
            let key = (dr.id(), e.archetype_hash);
            let id = *models.entry(key).or_insert_with(|| {
                super::convert_world_drawable_ex(
                    &cache,
                    dr,
                    e.archetype_hash,
                    e.archetype.texture_dict(),
                    r.supports_bc(),
                    &gpu_known,
                    true,
                )
                .ok()
                .map(|(m, keys, _, mex)| {
                    gpu_known.write().extend(keys);
                    r.upload_model_with_extras(&m, mex)
                })
            });
            if let Some(id) = id {
                scene.instances.push(Instance::new(id, e.world_matrix));
            }
        }
        println!(
            "camera {pos}: {} visible, {} drawn",
            vis.len(),
            scene.instances.len()
        );
        for &yaw in &yaws {
            let mut cam = Camera::fly(*pos, yaw, pitch);
            cam.fov_y = 1.0;
            let target = r.create_target(w, h);
            r.render(
                &target,
                &cam,
                &scene,
                &ViewOptions {
                    show_grid: false,
                    vertex_colours: std::env::var("CW_NOVC").is_err(),
                    render_mode: if std::env::var("CW_SINGLE").is_ok() {
                        cw_render::RenderMode::SingleTexture
                    } else {
                        cw_render::RenderMode::Default
                    },
                    ..Default::default()
                },
            );
            let px = r.read_pixels(&target);
            if let Some(d) = &dir {
                let path = format!("{d}/street_{ci}_{yaw:.2}.png");
                image::save_buffer(&path, &px, w, h, image::ColorType::Rgba8).expect("png");
                println!("wrote {path}");
            }
        }
        for id in models.into_values().flatten() {
            r.remove_model(id);
        }
    }
}

/// Print the geometries of an entity: shader, vertex colour alpha, textures with sizes.
fn dump_entity(cache: &Arc<GameFileCache>, e: &VisibleEntity, cam: Vec3) {
    let Some(dr) = &e.drawable else { return };
    let Some(base) = dr.base() else { return };
    println!(
        "  DUMP {:?} {} at {:.0} m, txd {}",
        e.lod_level,
        name(e.archetype_hash),
        sphere_dist(e, cam),
        name(e.archetype.texture_dict())
    );
    let group = base.shader_group.as_ref();
    let models = crate::convert::LODS
        .iter()
        .map(|l| base.models_for_lod(*l))
        .find(|m| !m.is_empty())
        .unwrap_or(&[]);
    for m in models {
        for g in &m.geometries {
            let Some(sh) = group.and_then(|gr| gr.shaders.get(g.shader_id as usize)) else {
                continue;
            };
            let md = g.decode_mesh().ok();
            let (amin, amax, aavg, rgb) = md
                .as_ref()
                .filter(|m| !m.colours0.is_empty())
                .map(|m| {
                    let n = m.colours0.len() as f32;
                    let mut mn = 255u8;
                    let mut mx = 0u8;
                    let mut sum = 0f32;
                    let mut c = [0f32; 3];
                    for v in &m.colours0 {
                        mn = mn.min(v[3]);
                        mx = mx.max(v[3]);
                        sum += v[3] as f32;
                        for k in 0..3 {
                            c[k] += v[k] as f32 / n;
                        }
                    }
                    (mn, mx, sum / n, c.map(|x| x as u8))
                })
                .unwrap_or((0, 0, 0.0, [0; 3]));
            let mut texs = Vec::new();
            for (p, t, h) in crate::convert::shader_textures(sh) {
                let emb = group
                    .and_then(|gr| gr.texture_dictionary.as_ref())
                    .and_then(|d| d.find(h).map(|x| (x.width, x.height, "emb")));
                let ext = super::find_texture_wait(
                    cache,
                    h,
                    e.archetype.texture_dict(),
                    e.archetype_hash,
                )
                .and_then(|d| d.find(h).map(|x| (x.width, x.height, "txd")));
                texs.push(format!("{p}={t} {:?}/{:?}", emb, ext));
            }
            println!(
                "    {} bucket {} verts {} vc0 a {amin}..{amax} avg {aavg:.0} rgb {rgb:?} uv1 {} c1 {} {texs:?}",
                crate::convert::shader_name(sh),
                sh.render_bucket,
                md.as_ref().map(|m| m.positions.len()).unwrap_or(0),
                md.as_ref().map(|m| m.texcoords[1].len()).unwrap_or(0),
                md.as_ref().map(|m| m.colours1.len()).unwrap_or(0),
            );
        }
    }
}

/// Scan a grid of street level cameras downtown and print the LOD counters of every camera
/// that has anything besides "children out of range" parents.
#[test]
#[ignore = "needs GTA_FOLDER"]
fn street_level_scan() {
    let Some(cache) = cache() else { return };
    let opts = VisibilityOptions::default();
    let step: f32 = std::env::var("CW_STEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100.0);
    let mut totals = cw_world::world::LodReport::default();
    let mut fails = 0usize;
    let mut cams = 0usize;
    let mut y = -1350.0f32;
    while y <= -450.0 {
        let mut x = -350.0f32;
        while x <= 450.0 {
            let cam = Vec3::new(x, y, 42.0);
            let mut world = World::new(cache.clone());
            let mut conv: Converted = HashMap::new();
            let known = Arc::new(RwLock::new(HashSet::new()));
            let vis = settle_like_app(&cache, &mut world, cam, &opts, &mut conv, &known);
            let r = world.lod_report(cam, &opts);
            let f = vis
                .iter()
                .filter(|e| {
                    e.drawable
                        .as_ref()
                        .is_some_and(|d| matches!(conv.get(&d.id()), Some((_, Err(_)))))
                })
                .count();
            cams += 1;
            fails += f;
            totals.waiting_parents += r.waiting_parents;
            totals.parents_within_child_dist += r.parents_within_child_dist;
            totals.child_ymaps_not_loaded_in_extents += r.child_ymaps_not_loaded_in_extents;
            totals.unlinked_entities += r.unlinked_entities;
            totals.unlinked_leaves += r.unlinked_leaves;
            totals.children_without_drawable += r.children_without_drawable;
            totals.pending_leaves += r.pending_leaves;
            if f + r.waiting_parents
                + r.parents_within_child_dist
                + r.child_ymaps_not_loaded_in_extents
                + r.unlinked_leaves
                + r.children_without_drawable
                + r.pending_leaves
                > 0
            {
                println!(
                    "{cam}: {} visible, failures {f}, waiting {}, within child dist {}, child ymaps in extents {}, unlinked {} ({} leaves), children w/o drawable {}, pending {}",
                    vis.len(),
                    r.waiting_parents,
                    r.parents_within_child_dist,
                    r.child_ymaps_not_loaded_in_extents,
                    r.unlinked_entities,
                    r.unlinked_leaves,
                    r.children_without_drawable,
                    r.pending_leaves
                );
            }
            x += step;
        }
        y += step;
    }
    println!("{cams} cameras, {fails} failures, totals {totals:#?}");
}

/// Average colour / alpha of the textures named in CW_TEX ("txd:tex,txd:tex").
#[test]
#[ignore = "needs GTA_FOLDER"]
fn texture_stats() {
    let Some(cache) = cache() else { return };
    let list = std::env::var("CW_TEX").unwrap_or_default();
    for item in list.split(',').filter(|s| !s.is_empty()) {
        let (txd, tex) = item.split_once(':').expect("txd:tex");
        let LoadState::Loaded(d) = cache.load_ytd(cw_core::hash::joaat_lower(txd)) else {
            println!("{txd}: not loaded");
            continue;
        };
        let Some(t) = d.textures.iter().find(|t| t.name.eq_ignore_ascii_case(tex)) else {
            println!("{txd}:{tex}: no such texture");
            continue;
        };
        let (w, h, px) = cw_resource::dds::decode_rgba8(t, 0).expect("decode");
        let n = (w * h) as f64;
        let mut s = [0f64; 4];
        let mut opaque = 0usize;
        for p in px.as_chunks::<4>().0 {
            for k in 0..4 {
                s[k] += p[k] as f64;
            }
            if p[3] > 84 {
                opaque += 1;
            }
        }
        println!(
            "{txd}:{tex} {w}x{h} {:?} avg rgba {:.0} {:.0} {:.0} {:.0}, alpha > 0.33: {:.0}%",
            t.format,
            s[0] / n,
            s[1] / n,
            s[2] / n,
            s[3] / n,
            opaque as f64 * 100.0 / n
        );
    }
}
