# Feature-parity phase: coordination

Goal: everything CodeWalker has, with **the same controls, menus, panels and behaviour**, in Rust (egui + wgpu).
Reference C# source: `C:/Users/peev3/AppData/Local/Temp/claude/s/378453255306/scratchpad/ref/cw/` (UI in `CodeWalker/`,
library in `CodeWalker.Core/`). Also read `docs/PORTING.md` (all its rules still apply).

The real game is installed at `C:\Program Files\Epic Games\GTAV` (legacy exe, DLC level up to mp2026_01). Keys cache:
`%APPDATA%\codewalker-rs\keys.bin` (already created). Test against real data: `cargo run --release -p cw-cli -- --game
"C:\Program Files\Epic Games\GTAV" verify`, the `#[ignore]` tests with `GTA_FOLDER`, and running the app.

## Ten agents work at the same time. Rules

1. **Own your files.** Only create/edit the files listed for you below. New files are fine inside your own areas.
2. **Shared integration points** (`crates/codewalker/src/app.rs`, `main.rs`, `viewers/mod.rs`, `world/mod.rs`,
   `crates/cw-render/src/renderer.rs`, `lib.rs` files, `Cargo.toml` files): you may make **small, targeted insertions with
   the Edit tool only** (a `mod` line, a menu item, a match arm, a hook call, a dependency line). Never rewrite or reformat
   these files, never run `cargo fmt` on them (run rustfmt only on your own files: `rustfmt --edition 2024 <file>`),
   always re-read just before editing, keep the insertion minimal. Put real logic in your own files.
3. **Keep everything compiling.** Use your own target dir: `CARGO_TARGET_DIR=C:\Users\peev3\AppData\Local\Temp\claude\s\378453255306\scratchpad\tgt-<yourname>`.
   If the build breaks in a file you don't own, wait a minute and retry (another agent is mid-edit); never "fix" other
   agents' files. If it stays broken >10 minutes, work around it by not depending on it and mention it in your report.
4. No git commits. No deleting other agents' files.
5. Match CodeWalker: same default key bindings, mouse behaviour, menu names, panel/tab names, option names, defaults.
   Read the corresponding WinForms `*.Designer.cs` for layout and labels and the `*.cs` for behaviour.
6. Performance matters (the world has ~300k files): do IO and parsing on worker threads, never block the UI thread,
   budget GPU uploads per frame.
7. Finish with a report: files, features done (with how you verified them, ideally on real game data), what's missing.

## Ownership

| Agent | Area | Owns |
|---|---|---|
| A camera | World camera + input + keybindings + markers + camera modes | `cw-render/src/{camera,input,viewport}.rs`; `codewalker/src/world/{camera,input,keybindings,markers}.rs`; settings for these in `codewalker/src/settings.rs` (Edit-only insertions) |
| B sky | Timecycle, weather, clouds, sky/sun/moon/stars, lighting, shadows, HDR/bloom/post | `cw-render/src/{sky,shadows,post,lighting}.rs` + their shaders; `cw-world/src/{timecycle,weather,clouds}.rs`; `codewalker/src/world/env_panel.rs` |
| C water | Water, grass instances, LOD lights, distant lights, terrain/tree/decal/emissive shading, instanced props | `cw-render/src/{water,grass,lights,materials}.rs` + shaders; `cw-world/src/{water,grass,lodlights}.rs`; `cw-formats/src/distantlights.rs` |
| D select | Selection modes, transform gizmo (Widget), selection info panel, world overlays (collision streaming, paths, navmesh, trains, scenarios, popzones, car gens, occluders, timecycle mods, MLO rooms/portals, bounds) | `codewalker/src/world/{selection,widget,info_panel,overlays}.rs`; `cw-world/src/{trains,scenarios,popzones,collision}.rs`; `cw-formats/src/{trains,popzones}.rs` |
| E project | Project window (ProjectForm): project files, edit panels, undo/redo, add/delete/move items, save files | `codewalker/src/project/**` |
| F meta | Meta/PSO/RBF writers, XML import, PSO-backed YMAP/YTYP, typed YMAP/YTYP XML, ymap/ytyp/ymt/ymf writing | `cw-meta/**`; minimal Edit fix in `cw-world/src/index.rs` for PSO ytyps |
| G resource | Resource builder (writing RSC7), XML export/import for YTD/YDR/YDD/YFT/YBN/YND/YNV, DDS import, resource writing | `cw-resource/src/{builder,xml}/**`, new `*_write.rs`/`*_xml.rs` files in cw-resource and cw-formats |
| H rpf | RPF writing/editing (create, import, replace, delete, rename, encrypt incl. NG encrypt tables), explorer edit mode, explorer parity | `cw-rpf/src/{write,ng_encrypt}*.rs`, `cw-crypto/src/{ng_encrypt,lut}*.rs`; `codewalker/src/explorer/**` |
| I peds | Animations (YCD clips, expressions), skinning, Peds window, Vehicles window, cutscene viewer, model viewer parity (lights/material editors, animation playback) | `cw-resource/src/{clip,expression,filter}.rs`; `cw-render/src/skinning.rs`; `cw-formats/src/{peds,vehicles,carcols,cut}*.rs`; `codewalker/src/viewers/{model,peds,vehicles,cutscene,anim}.rs`; `codewalker/src/convert.rs` |
| J audio/tools | AWC audio playback, REL/audio explorer, FXC, YPT, YVR/YWR, YED, YLD, MRF, GTXD viewers; Tools menu (JenkInd, BinarySearch, Extract Raw/Tex/Scripts/Shaders/Keys, Browse, Convert assets) | `cw-formats/src/{awc,rel,fxc,ypt,yvr,ywr,yed,yld,mrf}*.rs` (+ `cw-resource/src/particle.rs`); `codewalker/src/viewers/{audio,rel,fxc,particles,records,misc}.rs`; `codewalker/src/tools.rs`, `codewalker/src/tools/**` |

## Interface contracts between agents

- **F → E, H:** `cw_meta::YmapFile::to_resource_bytes(&self) -> Result<Vec<u8>>` (complete RSC7 file bytes),
  `cw_meta::YtypFile::to_resource_bytes`, `cw_meta::xml_to_meta_bytes(xml: &str) -> Result<Vec<u8>>` (RSC7),
  `cw_meta::xml_to_pso_bytes`, `cw_meta::xml_to_rbf_bytes`, `cw_meta::any_from_bytes`-style loaders
  `YmapFile::from_bytes(&[u8])` / `YtypFile::from_bytes(&[u8])` accepting RSC7 Meta, PSO or RBF. Editable fields stay `pub`.
- **G → E, H:** `cw_resource::xml::import(file_type: &str, xml: &str, textures_dir: Option<&Path>) -> Result<Vec<u8>>`
  (RSC7 bytes), `cw_resource::xml::export(file_type: &str, raw: &RawResource, textures_out: Option<&Path>) -> Result<String>`,
  `cw_resource::builder::build_rsc7(...)`, and per-type `to_resource_bytes()` methods.
- **H → E, J:** `cw_rpf::write::RpfWriter` / `RpfFile` edit methods (`create_new`, `add_file`, `replace_file`,
  `delete_entry`, `rename_entry`, `create_directory`, `create_nested_rpf`) operating on archives on disk.
- **A → B, C, D, E:** `world::camera` exposes the active `cw_render::Camera` and the current view mode; D's widget and
  selection get mouse rays from the viewport output. B/C render passes are added to `cw_render::Renderer` through hook
  methods (e.g. `Renderer::set_environment`, `Renderer::render_extra_passes`), inserted with small edits.
- **D → E:** `world::selection::Selection` (what is selected, which file it belongs to) and the widget's transform deltas,
  so the project window can edit the selected item.

## Result (2026-12-11)

All agents (A-J, plus I2, I3 and F2) finished. The whole workspace builds, `cargo test --release
--workspace` passes 348 tests (32 real-data tests are `#[ignore]`d; run them with `GTA_FOLDER` set), and
clippy reports no errors. `cw verify` on a full legacy install parses 334,033 of 334,056 files with no
panics; the 23 failures are all inside the `des_*.rpf` destruction archives plus
`x64a.rpf\textures\parachute_decals.ytd`, whose data does not decrypt or inflate to the declared size.

Known gaps, by area:
- Rendering: no cascaded shadows, HDR target, bloom or eye adaptation; clouds are a procedural layer;
  water has no reflection or refraction; LOD lights are sprites.
- World (agent M, phase 2): picking, describe and overlays now exist for water / calming / wave quads, LOD lights,
  heightmap, watermap, audio zones / rules / emitters, entity and archetype extensions; heightmap and watermap are
  drawn; project selection selects in the world and back; World Search, Selection Info and Statistics windows
  (Tools menu); first person (ped) mode on P. Not done: moving / editing these items from the world (read only),
  "View model" in World Search, ped mouse capture and the CodeWalker test-entity fire.
- Editing: Gen9 resource writing and XML; the LOD light and navmesh generators; new occlude models, new
  ybn polygons and new ynv polygons; scenario and audio rel editing (kept byte-for-byte on save).
- Viewers: YPT, YLD, MRF, GTXD and distant light viewers; the audio explorer; skinned animation in the
  Peds and Cutscene windows (they show bind pose); vehicle liveries.

## Phase 2: finish the gaps (2026-12-11)

Same rules as above (own your files, Edit-only small insertions in shared files, no commits, no `cargo fmt` on
files you don't own, release builds only, never write into the game folder). **Disk is tight: build release only
(`cargo build --release` / `cargo test --release`), never debug, and use the shared target dir given for you.**
Two agents share each target dir; if cargo says it is waiting for the build lock, just wait.

| Agent | Target dir (under scratchpad) | Area | Owns |
|---|---|---|---|
| K post | `tgt-k` | Cascaded shadow maps (CW `Rendering/Utils/Shadowmap.cs`, `ShadowShader.cs`), HDR target + eye adaptation + bloom (`PostProcessor.cs`), deferred shading option (`DeferredScene.cs`), the world options that toggle them | `cw-render/src/{shadows,post,deferred,lighting,sky}.rs` + their shaders; Edit insertions in `renderer.rs`, `world/env_panel.rs`, `settings.rs` |
| L sky/water | `tgt-k` | Real clouds (`CodeWalker.Core/World/Clouds.cs`, `CloudsShader.cs`), water as CW draws it (`WaterShader.cs`), LOD lights and distant lights as CW draws them (`DistantLightsShader.cs`, deferred lights), trees LOD (`TreesLodShader.cs`), cables (`CableShader.cs`) | `cw-render/src/{water,lights,clouds,trees,cables}.rs` + shaders; `cw-world/src/{clouds,water,lodlights}.rs`; `cw-formats/src/distantlights.rs` |
| M world | `tgt-m` | Picking for water quads, LOD lights, heightmap, watermap, audio zones/emitters, extensions; heightmap + watermap overlays; selecting in the project window selects in the world (and back); World Search, World Info and Statistics forms; Ped/first-person control mode | `codewalker/src/world/{selection,overlays,info_panel,camera,input,keybindings,markers,widget}.rs`, new `world/{search,world_info,stats,ped_mode}.rs`; Edit insertions in `project/` for the selection link |
| P anim | `tgt-m` | Skinned animation playing in the Peds and Cutscene windows (use `cw_render` skinning, `set_skin_pose`), vehicle liveries + colours in the Vehicles window, model viewer "save" through the resource writers | `codewalker/src/viewers/{peds,vehicles,cutscene,anim,model}.rs`, `cw-render/src/skinning.rs`, `cw-resource/src/{clip,expression,filter,pose}.rs`, `cw-formats/src/{peds,vehicles,carcols,cut}*.rs` |
| N editing | `tgt-n` | LOD light generator, navmesh generator (CW `Project/` gen forms), adding new occlude models, new ybn polygons, new ynv polygons; scenario (ymt) editing + saving; audio rel editing + saving (`Project/Panels/EditAudio*`, `EditScenario*`) | `codewalker/src/project/**`; `cw-world/src/scenarios.rs`; write/edit code in `cw-formats/src/{rel,ynv*,ybn*}` writer files |
| G2 gen9 | `tgt-n` | Gen9 (Enhanced) resource writing + XML for YTD/YDR/YDD/YFT (`ShadersGen9Conversion.xml`, CW `GameFiles` gen9 code), a "Gen9" choice where files are saved/converted; FBX import (`Tools/ImportFbxForm.cs`) | new `cw-resource/src/gen9*.rs`, Edit insertions in existing `cw-resource/src/*_write.rs` / `*_xml.rs`; new `codewalker/src/tools/import_fbx.rs` |
| O viewers | `tgt-o` | YPT (particles), YLD, MRF, GTXD and distant-lights viewers; Audio Explorer (`Tools/AudioExplorerForm.cs`); explorer view modes (Large icons / Small icons / List / Details) and drag-out of files | `cw-formats/src/{ypt,yld,mrf,gtxd}*.rs`, `cw-resource/src/particle.rs`; new `codewalker/src/viewers/{particles,yld,mrf,gtxd,distant_lights}.rs`, `codewalker/src/tools/audio_explorer.rs`; `codewalker/src/explorer/**` |

## Phase 2 result (2026-12-11)

Agents K, L, L2, M, N, O, P, Q, R1, R2 and G2 finished. `cargo test --release --workspace` passes 439 tests
(58 real-data tests are `#[ignore]`d; run them with `GTA_FOLDER`). `cw verify` on the full legacy install:
334,033 of 334,056 files parse, 0 panics (the same 23 broken destruction-archive files as before). New
parsers checked on the real game: YPT 1240/0, YLD 61/0, MRF 162/0, GTXD 5/0, distant lights 2/0, REL
251 of 259 byte-identical on unchanged save (the rest differ only in layout), Gen9 conversion of 150
files per type with 0 failures. The world view loads the HD texture dictionaries (20,834 bindings);
before, only the low-resolution ones were used, which made roads blurry.

Remaining gaps, by area:
- Rendering: water inside drawables (`water_*` shaders in ydr files) uses the normal material; the
  `vehicle_paint3` livery sampler is approximated with the diffuse slot; tree LOD billboards assume
  world Z up; Reload shaders does not reload the water / grass / lights / clouds / shadow / post shaders.
- World: items in Ymap view and Model view cannot be selected; Model view takes archetype names only;
  water quads, LOD lights, audio and extensions can be selected but not moved from the world; no world
  overlay for scenario or audio items being edited.
- Editing: occlude model triangles are not editable in the panel; scenario entity overrides and audio types
  other than the 7 typed dat151 ones are kept as raw data; ASCII FBX files are not read.
- Viewers: no 3D preview of YPT particle effects; cutscene props and vehicles are not animated (peds are);
  real OS drag-out from the explorer is replaced by "Extract..." when dropping outside the window.
- Nothing above has been checked by hand in the running app yet beyond start-up; the user should try the
  world view, panel and toolbar and report what feels different from CodeWalker.

## Phase 3: the last gaps (2026-12-11)

Same rules as before. Release builds only, in the shared target dir given below.

| Agent | Target dir | Area | Owns |
|---|---|---|---|
| S1 world | `tgt-o` | Selection in Ymap / Model view; Model view accepts ydr / yft / ydd file names; moving water quads, LOD lights, audio zones / emitters and extensions from the world (through the project, with undo); world overlays for scenario and audio items being edited; check "Wait for children to load" | `codewalker/src/world/**` (except `materials.rs`, `fx*.rs`), Edit insertions in `project/` |
| S2 render | `tgt-o` | Water inside drawables (`water_*` shaders); `vehicle_paint3` livery sampler; tree LOD billboard up axis (`treeLod2Normal`); Reload shaders for every pipeline | `cw-render/**`, `codewalker/src/world/{materials,fx,fx_graphics}.rs`, `codewalker/src/convert.rs` |
| S3 editing | `tgt-p` | Occlude model triangle editing; scenario entity override editing; ASCII FBX; Convert Assets form (`Tools/ConvertAssetsForm.cs`) incl. legacy <-> Gen9 conversion from the explorer | `codewalker/src/project/**`, `codewalker/src/tools/**` (not `audio_explorer.rs`), `cw-world/src/scenarios.rs`, explorer context-menu insertions |
| S4 viewers | `tgt-p` | YPT 3D preview; cutscene props and vehicles animation; Audio Explorer wave search and checked Play matching; real Windows drag-out from the explorer (OLE `DoDragDrop` with `CF_HDROP`) if feasible | `codewalker/src/viewers/{particles,cutscene}.rs`, `codewalker/src/tools/audio_explorer.rs`, `codewalker/src/explorer/**`, `cw-resource/src/particle.rs`, `cw-formats/src/{ypt,cut}*.rs` |

## Phase 3 result (2026-12-11)

Agents B, S1, S2, S3 and S4 finished. `cargo test --release --workspace`: 461 passed, 0 failed (73 real-data
tests `#[ignore]`d). Clippy: 0 warnings.

Fixed from the user's screenshots:
- Blurry patches: a LOD parent counted its children as loaded once parsed, while the app still had to
  convert and upload them, so parents were drawn over sharp siblings or dropped too early. Children now
  count as loaded only when their model is ready (`World::visible_entities_with`); missing or failed
  children do not hold the parent back. HD texture dictionaries now also win over embedded textures of the
  same name, as in CodeWalker.
- Sky: stars smeared into dashes (view ray precision far from the origin, fixed in `common.wgsl`), stars
  shown by day (HDR scaling), no clouds (default cloud set is now "contrails" as in CodeWalker).

Done: selection in Ymap / Model view, Model view takes ydr / yft / ydd names, moving water quads, LOD lights,
audio items and extensions from the world (water moves are not saved, as CodeWalker has no file for them),
project scenario / audio overlays incl. entity override points, water in drawables, the `vehicle_paint3`
livery layer, tree billboard up axis, Reload shaders for every pipeline, occlude model triangle editing,
typed scenario entity overrides, ASCII FBX, the Asset Converter (legacy -> Gen9) and an explorer
"Convert to Gen9..." entry, YPT 3D preview, animated cutscene props and vehicles, Audio Explorer wave search
and fixed AWC lookup, real Windows drag-out from the explorer.

Left: YPT sprite preview has no textures or evolutions; cutscene audio / lights / particles; no Gen9 to
legacy conversion and no YPT conversion (CodeWalker has neither); None of the phase 3
work has been checked by hand in the running app yet.

Follow-up (B2): the remaining blurred street came from rendering, not LOD (diagnostic `world/lod_diag.rs`:
0 conversion failures, 0 waiting parents at 5 downtown cameras and a 90-camera grid). Fixed: vertex colour 0
was multiplied into the albedo (it is ambient occlusion; now CodeWalker's GlobalLighting), Single texture
mode drew decals opaque (now CodeWalker's BasicPS decal rule), and shaders CodeWalker skips (cpv_only,
decal_shadow_only, trees_shadow_proxy, grass_fur*) are no longer drawn. 462 tests pass, clippy clean.
Not ported yet: the DiffuseSampler2 blend, the alpha 0.33 discard in the default mode, decal modes 2/3/4.

## Transform widget (agent W, 2026-12-12)

The widget is now drawn like CodeWalker's `WidgetShader`: geometry in `world/widget.rs` (exact vertices and
colours of `DrawDefaultWidget` / `DrawPositionWidget` / `DrawRotationWidget` / `DrawScaleWidget`: cone
arrow heads, side squares, half-alpha yellow hover planes, arcs culled at -0.18, scale cubes) goes into
`Scene::widget` and is rendered by a separate pass (`cw-render/src/widget_overlay.rs`, `shaders/widget.wgsl`)
on the displayed image after tone mapping, with its own depth buffer (depth test on, except in rotation
mode), so HDR, fog, shadows, deferred and render modes cannot change its colours. Before, it was pushed
into `overlay_lines` and went through the HDR scene pass (dark, tinted, 1 px lines).

Also fixed: W / E / R while already in that mode toggle object / world space (`WorldForm_KeyDown`); rotation
snapping rounds like C# (`ahalf % snaprad`, negative angles towards zero); the model viewer's Lights window
has the widget for the selected light (move / rotate / scale, `ModelForm.Widget_OnPositionChange` etc.).

Shift + drag with the widget clones the selection (`CloneItem`, needs a project): entities, MLO instances, car
generators, box occluders, LOD lights, path nodes, scenario points / nodes (also cluster and override points) and
audio items, as one undo step through the project (`project/cloning.rs`). Not cloned: collision, navmesh, train
nodes, grass, time cycle, interior child entities. Cluster and override scenario points can be dragged (saved via
the cluster / override item), and a moved LOD light's sprite follows live (`World::set_light_moves`).

## Round 4 (2026-12-12): blur, widget, undo, scrolling, speed

- Blur: the smeared patches were reflection proxy models (`*_reflproxy`, render mask bit 0 clear)
  drawn over the HD world; CodeWalker hides them unless "Show proxies" is on (`RenderIsModelFinalRender`).
  Drawables whose geometries are all filtered (fur) are now empty models, not failures. Decal modes
  2-4 ported (`decal_dirt` mask; normal / spec only decals are not drawn). Diagnostic: `world/blur_diag.rs`.
- Widget: drawn in an overlay pass after tone mapping (`cw-render/src/widget_overlay.rs`) with the exact
  WidgetShader geometry and colours; W / E / R in the same mode toggle object / world space; the model
  viewer's Lights window got the light widget.
- Undo: the world view has its own undo / redo stack (`WorldForm.UndoSteps`), one step per widget drag,
  used by the toolbar and Ctrl+Z / Ctrl+Y in the world view, with or without a project.
- Scrolling: panels, windows, viewers and the world status bar scroll instead of overflowing; huge floats
  show as `3.402823E+38`. FPS is shown in the world status bar.
- Speed: deferred lights culled to the view, one shadow draw per model, shared buffers, no sun shadows
  for interior entities (CodeWalker), LOD tree rebuilt on a worker thread (removed 15-20 ms hitches).
  Headless flight: about 20 -> 30 fps (CPU and GPU in series). Timings in the Performance statistics
  window; benchmark `world/perf_bench.rs`. Left: wgpu command recording (~14 ms), uploads on the UI thread.
  (Geometry drawn twice in deferred mode: fixed, see "Deferred shading" below.)

## GPU memory (agent M2, 2026-12-12)

Crash: `wgpu error: Out of Memory` after a long flight. Cause: models were evicted only by count (6000), and
the textures in `Renderer::textures` were never freed (the cache and the models both held them), so texture
VRAM only grew: 1.97 GB and 12 223 textures after a 5 500 frame flight Legion Square -> Vinewood -> Sandy
Shores -> Paleto and back (and still growing; the limit of the map is the only limit), plus up to 446 MB of
geometry, while nothing handled an allocation failure (wgpu panics by default).

Now like CodeWalker's `RenderableCache`: separate byte limits for geometry (default 768 MB; CodeWalker 512,
ours also keeps a position only shadow copy of each opaque mesh) and textures (1024 MB, same as CodeWalker),
"GPU cache time" (1 s, a model drawn that recently is never evicted) and "GPU flush time" (0.1 s) in the
settings window in CodeWalker's Advanced tab order. Models are counted per buffer / uniform / private texture
(`Renderer::model_bytes`, `gpu_memory`), shared textures per mip chain. Shared textures live in an LRU
(`cw-render/src/gpu_cache.rs`); only a texture no model holds is evicted, so no model can bind a freed
texture; a converted model that referenced an evicted texture is dropped and converted again with the
pixels (`take_missing_textures`). The world evicts least recently used models over the limits
(`world/gpu_budget.rs`), the statistics window shows the numbers. Uploads run in `OutOfMemory` error scopes
(idle textures freed and one retry, otherwise the model is skipped and the limits shrink by 20 %), and
`on_uncaptured_error` logs wgpu errors instead of panicking (validation errors stay visible as errors).
Not counted: render targets, grass / water / light batches, the collision cache (CodeWalker's third limit;
we have no GPU collision cache). Benchmark: `cargo test --release -p codewalker gpu_memory_flight -- --ignored
--nocapture` (`CW_GPU_LEGACY=1` = no limits).

## Deferred shading (agent D, 2026-12-12)

Deferred mode drew every opaque model twice (forward scene pass plus a second normals / albedo pass for the
point lights, which were added after the resolve). Now like CodeWalker's `DeferredScene`: one geometry pass
of the opaque / cutout meshes and opaque material variants into a 4x MSAA G-buffer (albedo, octahedral
shading + vertex normal, vertex colour AO / specular / emissive) and the depth buffer; a full screen
directional pass (`DirLightPS_MS`: sun / moon, ambient, cascaded shadows with the forward shaders' own
`surface_light`, lit once per fragment and written to its samples with a sample mask, so edges keep their
antialiasing); then the culled point / spot / capsule lights (screen rectangles at the far depth of their
bounds, depth tested, early rejection from a single sampled depth bounds texture). Forward afterwards:
drawable water, grass, world water, alpha blended meshes and decals, light sprites, overlays. Render modes,
wireframe and unlit / normals shading stay forward (CodeWalker lights render modes through the deferred pass;
ours stay unlit as in forward). Forward mode is unchanged (PNGs identical).
Headless noon flight (RTX 4050 laptop, 1400x860): 6611 -> 4313 draw calls, `finish()` 9.9 -> 7.5 ms,
GPU 7.95 -> 7.4 ms, 36.5 -> 40 fps. Differences to CodeWalker: decals, glass, grass and water are not
blended into the G-buffer, so point lights do not light them; light volumes are screen rectangles; the
G-buffer keeps more precision (RGBA16F normals / parameters instead of RGBA8).

## Models converted again every frame (2026-12-12)

- **Symptom:** the bench photos never settled (3000 frames). About 30 models, mostly water LODs (`vb_ca_water*_lod`, `*_water_slod3`), were converted, uploaded, dropped and converted again on every frame. They were never drawn, and the CPU did about 18 conversions per frame for nothing.
- **Cause:** a texture sent as a bare "already emitted" reference whose pixels went into a slot that did not survive. For `water_*` shaders, `convert.rs` takes the first texture parameter as the diffuse (often the foam or flow map). `materials::water_ext` then replaces that diffuse, and the foam/flow slot only holds the reference. The renderer reported the key missing and the model was dropped, then converted again the same way.
- **Fix:**
  - `TextureCtx::sources` records the name and hash each key was emitted from.
  - `TextureCtx::restore_orphans` runs per LOD at the end of `convert_drawable_filtered`, and after a model viewer material rebuild. It gives the pixels back to the first reference whose pixels did not survive.
  - Safety net in `Renderer::upload_model`: if every key a model reported missing is cached by the end of its own upload (reference before pixels), the model is uploaded once more.
- **Result:** photos settle in 14–40 frames, and the water LOD models are drawn.
- **Tests:**
  - `gpu_memory::a_reference_before_the_pixels_in_the_same_model_is_not_missing`.
  - The real-data `water_shaders_in_real_drawables` now asserts that no texture is missing. It fails without the fix (`apa_ch2_04_mansion_1_hottub`).

## Round 5 (2026-12-13): rendering, editing, viewers

- Rendering (agent R5): deferred now draws everything CodeWalker draws into the G-buffer (decals, grass, water,
  glass and alpha meshes blended in, back to front), so point / spot lights reach them. DiffuseSampler2 layer
  (`c = c2.a*c2 + (1-c2.a)*c`), BasicPS alpha test (discard at alpha <= 0.33 when textured; tree LOD billboards
  <= 0.25), render modes and unlit shading go through deferred like CodeWalker. Tests: `cw-render/tests/deferred_gbuffer.rs`.
  Left: selected glass / decals show no highlight in deferred; spec-only / normal-only decals not drawn; grass and
  water ignore render modes; water specular formula; vertex-colour alpha of blended decals; grass AlphaScale 7;
  cable shaders alpha-test; opaque shadow casters skip the alpha test.
- Editing (agent E5): Shift + drag clones (project required, one undo step; entities, MLO instances, car
  generators, box occluders, LOD lights, path nodes, scenario points / nodes / cluster / override points, audio
  items); cluster and override scenario points can be dragged; moved LOD light sprites update live.
  Left (round 5 editing follow-up below): see "Round 5b".
- Round 5b (editing follow-up). Checked against `WorldForm.CloneItem`, `ProjectForm.NewObject`:
  CodeWalker only clones through `CanCopyPaste` items; `NewNavPoly` / `NewNavPoint` / `NewNavPortal` are
  `TODO` stubs returning null (the selection is cleared), grass batches, time cycle modifiers, ytyp / MLO
  archetype items and rooms / portals have no widget or clone in the world view. Shift + drag with no project
  window is a plain drag (`CloneItem` does nothing without `ProjectForm`), not a deselect.
  Done: train nodes clone (`TrainTrack.AddNode(afternode)`: copy right after the original, same type and
  position) and move through the project (the game track joins as `trainsN.dat`); navmesh points move through
  the project (game navmesh joins as `navmesh[x][y].ynv`), clone clears the selection like CodeWalker;
  scenario points, chain edges, entity override lines, train and navmesh point markers follow a dragged item
  live (`selection::live_drag_edits`); path link lengths follow `YndLink.UpdateLength` (cloned node: 0, then
  distance, both directions, also through undo / redo); world and project undo share their steps (tagged
  steps: a world undo / redo of a drag or clone pops / replays the project step, the project's own Ctrl + Z
  moves the world's step too; a step with other project edits on top is applied as a new step).
  Left: collision bounds / polys / vertices (the world view picks streamed triangles, not bounds / polys,
  and has no mesh rebuild), navmesh polys / portals (no portal item, polys are not movable like in
  CodeWalker's world), interior (MLO) child entities and ytyp items (the world draws the game's archetype,
  not the project's ytyp), cluster sphere dragging (no cluster node item; CodeWalker's sphere does not follow
  its points either), link lengths to nodes of other path files, Shift + drag with the project window open
  but no project (the world view needs a project).
- Viewers (agent V5): cutscene audio (dat54 sounds, AWC waves mixed with CodeWalker's pan matrix, follows play /
  seek / loop, volume). CodeWalker's cutscene lights and particles are empty methods, so neither draws them.
  YPT preview: textured sprites (own dictionary, then `core.ypt`) and evolution sliders, beyond CodeWalker.
- `cargo test --release --workspace`: 515 passed, 0 failed (87 real-data tests ignored). Clippy 0 warnings.

## Speed (agent P, 2026-12-13)

Passes are recorded in parallel command buffers (shadow cascades, G-buffer halves, first half of the forward
scene) and submitted in pass order, so draw order and the image stay identical (`tests/split_passes.rs`).
Model / texture uploads are prepared on the conversion workers (`Renderer::uploader`), identical material
uniform buffers are shared, LOD / distant light sprites are built on a background job, and evicted GPU resources
are destroyed on a background thread (removed 120-200 ms warm hitches). Headless noon flight (RTX 4050 laptop):
deferred 33 -> 53 fps, forward 35 -> 50 fps, warm worst frame ~160 -> ~65 ms, renderer CPU 15 -> 7.5 ms.
Left: forward split is uneven; skinned meshes still prepared on the UI thread; wgpu `finish()` still ~15 ms
spread over threads. `cargo test --release --workspace`: 525 passed, 0 failed (88 ignored); clippy 0 warnings.
