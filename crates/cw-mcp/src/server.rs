//! The MCP tools.

use std::sync::Arc;

use base64::Engine as _;
use cw_cli::archive::{ListRow, descendants, list_dir, root_rows, row_for};
use cw_cli::ctx::{Input, input_from_entry, load_disk_input};
use cw_cli::export::{collect_textures, texture_png};
use cw_cli::pattern::Pattern;
use cw_core::{JenkIndex, joaat_lower};
use cw_rpf::EntryRef;
use cw_world::search::name_of;
use glam::Vec3;
use rmcp::handler::server::{router::tool::ToolRouter, wrapper::Parameters};
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ErrorData as McpError, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::game::{Game, Loaded, Placement};

type ToolResult = Result<CallToolResult, McpError>;

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 500;

fn ok_json(v: Value) -> ToolResult {
    Ok(CallToolResult::success(vec![ContentBlock::text(
        serde_json::to_string(&v).unwrap_or_default(),
    )]))
}

fn ok_text(s: impl Into<String>) -> ToolResult {
    Ok(CallToolResult::success(vec![ContentBlock::text(s)]))
}

/// A failure the model should see and react to (wrong path, nothing found, ...).
fn tool_err(e: impl std::fmt::Display) -> ToolResult {
    Ok(CallToolResult::error(vec![ContentBlock::text(format!(
        "{e:#}"
    ))]))
}

/// Run blocking archive / parsing work off the async runtime.
async fn blocking<F>(f: F) -> ToolResult
where
    F: FnOnce() -> anyhow::Result<ToolResult> + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => tool_err(e),
        Err(e) => tool_err(format!("internal error: {e}")),
    }
}

/// `offset` / `limit` paging of a result list, with the totals the model needs to page on.
fn page<T: Serialize>(items: &[T], offset: Option<usize>, limit: Option<usize>) -> Value {
    let offset = offset.unwrap_or(0).min(items.len());
    let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let end = (offset + limit).min(items.len());
    let mut v = json!({
        "total": items.len(),
        "offset": offset,
        "returned": end - offset,
        "items": &items[offset..end],
    });
    if end < items.len() {
        v["next_offset"] = json!(end);
    }
    v
}

fn hex(h: u32) -> String {
    format!("0x{h:08X}")
}

#[derive(Serialize)]
struct FileRow {
    path: String,
    kind: &'static str,
    size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    uncompressed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resource_version: Option<u32>,
}

impl From<ListRow> for FileRow {
    fn from(r: ListRow) -> Self {
        FileRow {
            path: r.path,
            kind: r.kind,
            size: r.size,
            uncompressed: r.uncompressed,
            resource_version: r.version,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// parameters
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize, JsonSchema)]
pub struct FindFilesArgs {
    /// Glob (`*atm*.ydr`, `x64*\levels\*.ymap`) or plain substring (`adder`), matched against the
    /// full lowercase archive path.
    pub pattern: String,
    /// Only files with this extension (`ydr`, `ytd`, `ymap`, ...).
    pub ext: Option<String>,
    /// First result to return (for paging).
    pub offset: Option<usize>,
    /// Max results (default 50, max 500).
    pub limit: Option<usize>,
    /// Write every matching path (one per line, no paging) to this disk file instead and return
    /// only the count. For big searches whose results are processed by a script.
    pub out_file: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ExportXmlBatchArgs {
    /// Disk path of a JSON file holding an array of export_xml jobs:
    /// `[{"path": "...ydd", "output_dir": "C:\\...", "extra_ytds": ["...ytd"]}, ...]`.
    pub jobs_file: String,
}

#[derive(Deserialize)]
struct ExportJob {
    path: String,
    output_dir: String,
    #[serde(default)]
    extra_ytds: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ListDirArgs {
    /// Archive path such as `x64a.rpf\levels\gta5` or `update\update.rpf`. Empty lists the top
    /// level archives.
    #[serde(default)]
    pub path: String,
    /// Recurse into sub directories and nested archives.
    #[serde(default)]
    pub recursive: bool,
    /// First result to return.
    pub offset: Option<usize>,
    /// Max results (default 50, max 500).
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct PathArgs {
    /// Full archive path (`x64c.rpf\levels\gta5\props\...\prop_atm_01.ydr`), a bare file name
    /// (`prop_atm_01.ydr`, resolved the way the game would), a file on disk, or an archetype /
    /// vehicle / ped name (`prop_atm_01`, `adder`) for its model file.
    pub path: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct XmlArgs {
    /// File to convert (ymap, ytyp, ymt, .meta, PSO or RBF): archive path, bare name or disk path.
    pub path: String,
    /// Character offset to start at (for reading long files in parts).
    pub offset: Option<usize>,
    /// Max characters to return (default 20000).
    pub max_chars: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ExportXmlArgs {
    /// YDR / YDD / YFT / YTD / YBN to export: archive path, bare name, disk path, or an archetype /
    /// vehicle / ped name (`prop_atm_01`, `adder`) for its model file.
    pub path: String,
    /// Absolute folder to write into (created if missing). The XML is written as
    /// `<output_dir>\<name>.<ext>.xml` and textures as DDS into `<output_dir>\<name>\`, the
    /// layout CodeWalker uses and Sollumz imports.
    pub output_dir: String,
    /// Extra texture dictionaries (archive paths or bare names) whose textures are also written
    /// to the texture folder, e.g. a ped component's separate diffuse YTD.
    #[serde(default)]
    pub extra_ytds: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ExportTexturesArgs {
    /// Glob or substring matched against the full lowercase archive path of every YTD, e.g.
    /// `*\mp_m_freemode_01_male_heist\berd_diff_*`. Optional when `paths` / `paths_file` are given.
    pub pattern: Option<String>,
    /// More YTDs: archive paths, disk paths, or a disk folder with a glob file name
    /// (`C:\stream\berd\*berd_diff_*.ytd`).
    #[serde(default)]
    pub paths: Vec<String>,
    /// Disk path of a JSON file holding an array of such paths (for long lists).
    pub paths_file: Option<String>,
    /// Absolute folder to write the DDS files into (created if missing).
    pub output_dir: String,
    /// Write each source folder's textures to `<output_dir>\<folder name>\` (default true), so
    /// same-named textures of different DLCs don't overwrite each other.
    pub group_by_folder: Option<bool>,
    /// Write each YTD's textures to `<output_dir>\\<ytd file name without extension>\\` instead
    /// (default false). Use it when textures inside different YTDs share names.
    pub group_by_file: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct PreviewArgs {
    /// YTD (or YDR / YDD / YFT with embedded textures): archive path, bare name or disk path.
    pub path: String,
    /// Texture name in that file (case insensitive).
    pub texture: String,
    /// Longest side of the returned image in pixels (default 512, max 2048).
    pub max_size: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct FindTextureArgs {
    /// Texture name (`prop_atm_01_d`).
    pub texture: String,
    /// Texture dictionary to start from (name without `.ytd`); its parents and HD dictionary are
    /// searched too.
    pub txd: Option<String>,
    /// Archetype whose texture dictionary to start from (alternative to `txd`).
    pub archetype: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// Words of the archetype name (all must match; at least 2 characters unless `dlc` or
    /// `category` is given).
    #[serde(default)]
    pub query: String,
    /// Only this DLC: pack name (`mpheist4`), update name or part of it (`cayo perico`,
    /// `agents of sabotage`) or `base game`. See list_dlcs.
    pub dlc: Option<String>,
    /// Only categories containing this (the archive folders, e.g. `props/roadside`,
    /// `v_seating_tables`).
    pub category: Option<String>,
    /// First result to return.
    pub offset: Option<usize>,
    /// Max results (default 50, max 500).
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct VehicleSearchArgs {
    /// Words of the spawn name or in-game name (`adder`, `truffade`, `police`); empty lists all.
    #[serde(default)]
    pub query: String,
    /// Only this class (as the game's menus name them: Super, Sports, Emergency, Helicopters...).
    pub class: Option<String>,
    /// Only this DLC: pack name, update name or part of it, or `base game`.
    pub dlc: Option<String>,
    /// First result to return.
    pub offset: Option<usize>,
    /// Max results (default 50, max 500).
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct PedSearchArgs {
    /// Words of the ped name (`a_m_y_`, `cop`, `hipster`); empty lists all.
    #[serde(default)]
    pub query: String,
    /// Only this ped type (`Civilian male`, `Cop`, `Animal`, `CIVFEMALE`...).
    pub ped_type: Option<String>,
    /// Only this DLC: pack name, update name or part of it, or `base game`.
    pub dlc: Option<String>,
    /// First result to return.
    pub offset: Option<usize>,
    /// Max results (default 50, max 500).
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ThumbnailsArgs {
    /// `objects`, `vehicles` or `peds`.
    pub kind: String,
    /// Archetype, vehicle model or ped names (at most 24 per call).
    pub names: Vec<String>,
    /// Draw the pictures again even when the browser has them saved.
    #[serde(default)]
    pub force: bool,
}

#[derive(Deserialize, JsonSchema)]
pub struct NameArgs {
    /// Archetype name (`prop_atm_01`) or hex hash (`0x...`).
    pub name: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct RenderArgs {
    /// Draw this model alone, like the model viewer: archetype name (`prop_parasol_01_c`),
    /// model file name, archive path or disk path.
    pub model: Option<String>,
    /// Draw this vehicle like the Vehicles window: spawn name (`adder`), wheels on, in its first
    /// colour combination.
    pub vehicle: Option<String>,
    /// Draw this ped like the Peds window: name (`a_m_y_hipster_01`), the first drawable of each
    /// component.
    pub ped: Option<String>,
    /// Draw the map like the world view, looking at this world position `[x, y, z]`.
    pub position: Option<[f32; 3]>,
    /// Draw the map around a placed archetype (`prop_parasol_01_c`): looks at one of its
    /// placements (see find_placements). The first call indexes every ymap.
    pub placed: Option<String>,
    /// Which placement of `placed`, in find_placements order (default 0).
    pub placement_index: Option<usize>,
    /// Camera heading in degrees, GTA style: 0 looks north (+Y), 90 west, 180 south.
    pub heading: Option<f32>,
    /// Camera pitch in degrees, negative looks down (world default -20, `placed` -30).
    pub pitch: Option<f32>,
    /// World: metres from the camera to the point (default 15; for `placed` 4x its size, at least 20).
    pub distance: Option<f32>,
    /// Model: 1 frames the whole model (default), 0.5 is twice as close.
    pub zoom: Option<f32>,
    /// Time of day in hours (default: the app's).
    pub hour: Option<f32>,
    /// Picture width (default 1280).
    pub width: Option<u32>,
    /// Picture height (default 720).
    pub height: Option<u32>,
    /// Where to save the full-size PNG (default: a file in the temp folder).
    pub out_file: Option<String>,
    /// World: longest wait for the streaming around the camera to finish (default 120 s).
    pub max_seconds: Option<f32>,
    /// Longest side of the returned preview image (default 1024, max 1920).
    pub preview_size: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ModelInfoArgs {
    /// Archetype name (`prop_parasol_01_c`), model file name (any of .ydr / .yft / .ydd: the
    /// archetype finds its real file), archive path or disk path.
    pub name: String,
    /// LODs listed in full: `high` (default), `med`, `low`, `vlow` or `all`. The others get counts.
    pub lod: Option<String>,
    /// Drawable of a YDD, by name or index (default: the archetype's, else the first).
    pub drawable: Option<String>,
    /// List the skeleton's bones with their placed positions (default true).
    pub bones: Option<bool>,
    /// Include every shader parameter value, not only the textures (default true).
    pub params: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct PlacementArgs {
    /// Archetype name. Substring match unless `exact` is true (e.g. `prop_atm` finds
    /// prop_atm_01, prop_atm_02, prop_atm_03).
    pub archetype: String,
    /// Match the archetype name exactly.
    #[serde(default)]
    pub exact: bool,
    /// Only placements within `radius` of this point: `[x, y, z]`.
    pub near: Option<[f32; 3]>,
    /// Radius for `near` (default 100).
    pub radius: Option<f32>,
    /// Include entities inside interiors (MLOs) and their entity sets (default true).
    pub include_interiors: Option<bool>,
    /// Only HD / orphan HD entities, skipping LOD / SLOD models (default true).
    pub hd_only: Option<bool>,
    /// First result to return.
    pub offset: Option<usize>,
    /// Max results (default 50, max 500).
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct NearArgs {
    /// X.
    pub x: f32,
    /// Y.
    pub y: f32,
    /// Z.
    pub z: f32,
    /// Search radius in metres (default 25, max 500).
    pub radius: Option<f32>,
    /// Only archetypes whose name contains this.
    pub query: Option<String>,
    /// Only HD / orphan HD entities (default true).
    pub hd_only: Option<bool>,
    /// Max results, nearest first (default 50, max 500).
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct StringsArgs {
    /// Strings to hash with joaat (lowercased like the game does).
    pub strings: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct HashesArgs {
    /// Hashes as hex (`0x1A2B3C4D`, `1A2B3C4D`) or decimal (signed or unsigned).
    pub hashes: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct LabelsArgs {
    /// GXT labels (`ADDER`, `CELL_EMAIL_BOD`) or hex hashes.
    pub labels: Vec<String>,
}

// ---------------------------------------------------------------------------------------------
// server
// ---------------------------------------------------------------------------------------------

/// The MCP server.
#[derive(Clone)]
pub struct CwServer {
    game: Arc<Game>,
    lists: Arc<crate::catalogs::Lists>,
    tool_router: ToolRouter<Self>,
}

fn parse_hash(s: &str) -> Option<u32> {
    let t = s.trim();
    let h = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .or_else(|| t.strip_prefix("hash_"));
    if let Some(h) = h {
        return u32::from_str_radix(h, 16).ok();
    }
    if let Ok(v) = t.parse::<u32>() {
        return Some(v);
    }
    if let Ok(v) = t.parse::<i32>() {
        return Some(v as u32);
    }
    if t.len() == 8 {
        return u32::from_str_radix(t, 16).ok();
    }
    None
}

/// Name -> hash, accepting hex hashes too.
pub(crate) fn name_hash(s: &str) -> u32 {
    let t = s.trim();
    if (t.starts_with("0x") || t.starts_with("0X"))
        && let Some(h) = parse_hash(t)
    {
        return h;
    }
    joaat_lower(t)
}

/// An archive entry by path or file name, else the model file of an archetype / vehicle / ped
/// name (`prop_parasol_01_c`, `adder`, or `prop_portaloo_01a.ydr` for a `.yft`).
fn resolve_any(g: &Loaded, spec: &str) -> anyhow::Result<EntryRef> {
    match g.resolve(spec) {
        Ok(e) => Ok(e),
        Err(err) => match crate::model::model_path(g, spec) {
            Ok(path) => g.resolve(&path),
            Err(_) => Err(err),
        },
    }
}

fn load(g: &Loaded, spec: &str) -> anyhow::Result<Input> {
    let p = std::path::Path::new(spec);
    if p.is_file() {
        return load_disk_input(p);
    }
    input_from_entry(&resolve_any(g, spec)?)
}

fn placement_json(idx: &crate::game::EntityIndex, p: &Placement, dist: Option<f32>) -> Value {
    let q = p.orientation;
    let mut v = json!({
        "archetype": name_of(p.archetype),
        "position": [round2(p.position.x), round2(p.position.y), round2(p.position.z)],
        "heading": round2(p.heading()),
        "quaternion": [q.x, q.y, q.z, q.w],
        "ymap": idx.ymaps[p.ymap as usize],
        "entity_index": p.index,
    });
    if p.lod_level != 0 && p.lod_level != cw_meta::ymap::LODTYPE_ORPHAN_HD {
        v["lod_level"] = json!(p.lod_level);
    }
    if let Some(i) = p.interior {
        v["interior"] = json!(name_of(i));
    }
    if let Some(s) = p.entity_set {
        v["entity_set"] = json!(name_of(s));
    }
    if let Some(d) = dist {
        v["distance"] = json!(round2(d));
    }
    v
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

fn is_hd(p: &Placement) -> bool {
    p.lod_level == 0 || p.lod_level == cw_meta::ymap::LODTYPE_ORPHAN_HD
}

fn export_xml_one(g: &Loaded, a: &ExportXmlArgs) -> anyhow::Result<Value> {
    let out = std::path::PathBuf::from(&a.output_dir);
    if !out.is_absolute() {
        anyhow::bail!("output_dir must be an absolute path");
    }
    let input = load(g, &a.path)?;
    let raw = input.resource()?;
    let stem = input.stem().to_string();
    let tex_dir = out.join(&stem);
    std::fs::create_dir_all(&tex_dir)?;
    let xml = cw_resource::xml::export(&input.ext, raw, Some(&tex_dir))
        .map_err(|e| anyhow::anyhow!("{}: {e}", input.name))?;
    let xml_path = out.join(format!("{}.xml", input.name));
    std::fs::write(&xml_path, &xml)?;
    let mut extra = Vec::new();
    for y in &a.extra_ytds {
        let spec = if y.to_lowercase().ends_with(".ytd") || y.contains(['\\', '/']) {
            y.clone()
        } else {
            format!("{y}.ytd")
        };
        let yi = load(g, &spec)?;
        let tex = collect_textures(&yi)?;
        let (n, errs) =
            cw_cli::export::export_textures(&tex, &tex_dir, cw_cli::export::TexFormat::Dds)?;
        extra.push(json!({
            "ytd": yi.game_path.clone().unwrap_or(yi.name.clone()),
            "textures": tex.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
            "written": n,
            "errors": errs,
        }));
    }
    let files: Vec<String> = std::fs::read_dir(&tex_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    Ok(json!({
        "xml": xml_path.display().to_string(),
        "texture_dir": tex_dir.display().to_string(),
        "texture_files": files,
        "extra_ytds": extra,
        "xml_bytes": xml.len(),
    }))
}

#[tool_router]
impl CwServer {
    /// New server around a (not yet opened) game.
    pub fn new(game: Arc<Game>) -> Self {
        Self {
            game,
            lists: Arc::default(),
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        description = "Loading state of the GTA V game data: game folder, archive / entry / archetype counts, DLC level. Call this first if other tools are slow: the first call opens the game (can take a minute)."
    )]
    async fn game_status(&self) -> ToolResult {
        let cfg = self.game.config();
        let mut v = json!({
            "game_folder": cfg.ctx.game.as_ref().map(|p| p.display().to_string()),
            "gen9": cfg.ctx.gen9,
            "status": self.game.status.lock().clone(),
            "entity_index": match self.game.entities_ready() {
                Some(n) => json!({ "ready": true, "placements": n }),
                None => json!({ "ready": false, "note": "built on the first find_placements / entities_near call" }),
            },
        });
        match self.game.get().await {
            Ok(g) => {
                let idx = g.cache.index();
                v["archives"] = json!(g.mgr.all_rpfs.len());
                v["entries"] = json!(g.mgr.entry_count());
                v["archetypes"] = json!(idx.archetypes.len());
                v["ytyps"] = json!(idx.ytyps.len());
                v["ymaps"] = json!(idx.all_ymaps.len());
                v["dlc_level"] = json!(idx.selected_dlc);
                v["dlc_packs"] = json!(idx.dlc_name_list.len());
                v["load_seconds"] = json!(round2(g.load_secs));
                v["archive_errors"] = json!(g.mgr.errors.len());
                ok_json(v)
            }
            Err(e) => {
                v["error"] = json!(format!("{e:#}"));
                Ok(CallToolResult::error(vec![ContentBlock::text(
                    v.to_string(),
                )]))
            }
        }
    }

    #[tool(
        description = "Search every file in the GTA V archives by glob or substring of its path. Use ext to filter by type (ydr = model, ytd = textures, yft = fragment / vehicle, ydd = drawable dictionary / ped parts, ymap = map placements, ytyp = archetype definitions, ybn = collision, awc = audio, meta / ymt = data). Results are paged."
    )]
    async fn find_files(&self, Parameters(a): Parameters<FindFilesArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let pat = Pattern::new(&a.pattern.to_lowercase());
            let ext = a
                .ext
                .as_deref()
                .map(|e| format!(".{}", e.trim_start_matches('.').to_lowercase()));
            let rows: Vec<FileRow> = g
                .mgr
                .iter_entries()
                .filter(|e| {
                    let en = e.entry();
                    en.is_file()
                        && ext.as_deref().is_none_or(|x| en.path.ends_with(x))
                        && pat.matches(&en.path)
                })
                .map(|e| row_for(&e).into())
                .collect();
            if let Some(f) = &a.out_file {
                let paths: Vec<String> = g
                    .mgr
                    .iter_entries()
                    .filter(|e| {
                        let en = e.entry();
                        en.is_file()
                            && ext.as_deref().is_none_or(|x| en.path.ends_with(x))
                            && pat.matches(&en.path)
                    })
                    .map(|e| e.entry().path.clone())
                    .collect();
                std::fs::write(f, paths.join("\n"))?;
                return Ok(ok_json(json!({ "out_file": f, "total": paths.len() })));
            }
            Ok(ok_json(page(&rows, a.offset, a.limit)))
        })
        .await
    }

    #[tool(
        description = "List a directory inside the game archives (like the RPF explorer). Nested .rpf files are browsed like folders. Empty path lists the top-level archives."
    )]
    async fn list_dir(&self, Parameters(a): Parameters<ListDirArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let t = a.path.trim().trim_matches(['\\', '/']);
            let rows: Vec<ListRow> = if t.is_empty() {
                root_rows(&g.mgr)
            } else {
                let e = g.resolve(t)?;
                let dir = match e.nested_rpf() {
                    Some(n) => EntryRef::root(&n),
                    None => e,
                };
                if !dir.entry().is_directory() {
                    vec![row_for(&dir)]
                } else {
                    list_dir(&dir, a.recursive)
                }
            };
            let rows: Vec<FileRow> = rows.into_iter().map(FileRow::from).collect();
            Ok(ok_json(page(&rows, a.offset, a.limit)))
        })
        .await
    }

    #[tool(
        description = "Summary of one file: models (LODs, meshes, vertex counts, shaders, bones, embedded textures), texture dictionaries (names, sizes, formats), collision, archives and other formats."
    )]
    async fn file_info(&self, Parameters(a): Parameters<PathArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let p = std::path::Path::new(&a.path);
            if !p.is_file() {
                let e = resolve_any(&g, &a.path)?;
                if let Some(n) = e.nested_rpf() {
                    return Ok(ok_text(cw_cli::info::describe_rpf(&n)));
                }
                if e.entry().is_directory() {
                    let files = descendants(&e).len();
                    return Ok(ok_text(format!(
                        "{} is a directory with {files} files (use list_dir)",
                        e.path()
                    )));
                }
                let input = input_from_entry(&e)?;
                return Ok(ok_text(format!(
                    "path: {}\n{}",
                    e.path(),
                    cw_cli::info::describe(&input)?
                )));
            }
            let input = load_disk_input(p)?;
            Ok(ok_text(cw_cli::info::describe(&input)?))
        })
        .await
    }

    #[tool(
        description = "Convert a Meta / PSO / RBF file (ymap, ytyp, ymt, .meta, ...) to CodeWalker XML. Long output is returned in parts: pass offset to continue."
    )]
    async fn meta_to_xml(&self, Parameters(a): Parameters<XmlArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let input = load(&g, &a.path)?;
            let xml = cw_cli::tools::to_xml(&input)?;
            let chars: Vec<char> = xml.chars().collect();
            let off = a.offset.unwrap_or(0).min(chars.len());
            let max = a.max_chars.unwrap_or(20_000).clamp(1000, 200_000);
            let end = (off + max).min(chars.len());
            let mut s: String = chars[off..end].iter().collect();
            if end < chars.len() {
                s.push_str(&format!(
                    "\n\n[truncated: {} of {} characters shown, continue with offset={end}]",
                    end - off,
                    chars.len()
                ));
            }
            Ok(ok_text(s))
        })
        .await
    }

    #[tool(
        description = "Export a model / texture dictionary / collision file as CodeWalker XML with its textures as DDS, ready to import with Sollumz in Blender (or to edit and re-import). Embedded textures are written, plus all textures of extra_ytds (for ped components the diffuse usually lives in a separate ytd such as berd_diff_003_a_uni.ytd)."
    )]
    async fn export_xml(&self, Parameters(a): Parameters<ExportXmlArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || export_xml_one(&g, &a).map(ok_json)).await
    }

    #[tool(
        description = "Run many export_xml jobs from one JSON file (path, output_dir, extra_ytds per job), e.g. every model of a clothing category. Returns counts and the first errors, not the per-job details."
    )]
    async fn export_xml_batch(&self, Parameters(a): Parameters<ExportXmlBatchArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let txt = std::fs::read_to_string(&a.jobs_file)?;
            let jobs: Vec<ExportJob> = serde_json::from_str(&txt)?;
            let (mut ok, mut errors) = (0usize, Vec::<String>::new());
            for j in &jobs {
                let args = ExportXmlArgs {
                    path: j.path.clone(),
                    output_dir: j.output_dir.clone(),
                    extra_ytds: j.extra_ytds.clone(),
                };
                match export_xml_one(&g, &args) {
                    Ok(_) => ok += 1,
                    Err(e) => {
                        if errors.len() < 50 {
                            errors.push(format!("{}: {e:#}", j.path));
                        }
                    }
                }
            }
            Ok(ok_json(
                json!({ "jobs": jobs.len(), "exported": ok, "errors": errors }),
            ))
        })
        .await
    }

    #[tool(
        description = "Batch-export textures as DDS from many YTDs in one call: every archive YTD matching `pattern`, plus `paths` / `paths_file` (archive paths, disk paths or disk globs). Textures go to <output_dir>\\<source folder>\\<texture>.dds; when a pattern matches the same folder in several DLC / patch packs, patch and update versions win. Returns counts per folder, not every texture name."
    )]
    async fn export_textures(&self, Parameters(a): Parameters<ExportTexturesArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let out = std::path::PathBuf::from(&a.output_dir);
            if !out.is_absolute() {
                anyhow::bail!("output_dir must be an absolute path");
            }
            let group = a.group_by_folder.unwrap_or(true);
            let by_file = a.group_by_file.unwrap_or(false);
            let rank = |p: &str| {
                let p = p.to_lowercase();
                if p.contains("patch") {
                    2
                } else if p.starts_with("update") {
                    1
                } else {
                    0
                }
            };
            // (sort key, folder, input loader)
            let mut jobs: Vec<(u8, String, String)> = Vec::new();
            if let Some(pat) = a.pattern.as_deref().filter(|p| !p.is_empty()) {
                let pat = Pattern::new(&pat.to_lowercase());
                for e in g.mgr.iter_entries() {
                    let en = e.entry();
                    if en.is_file() && en.path.ends_with(".ytd") && pat.matches(&en.path) {
                        jobs.push((rank(&en.path), String::new(), en.path.clone()));
                    }
                }
            }
            let mut specs = a.paths.clone();
            if let Some(f) = &a.paths_file {
                let txt = std::fs::read_to_string(f)?;
                let list: Vec<String> = serde_json::from_str(&txt)?;
                specs.extend(list);
            }
            for spec in specs {
                let p = std::path::Path::new(&spec);
                let fname = p
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_default();
                if fname.contains(['*', '?']) && p.parent().is_some_and(|d| d.is_dir()) {
                    let pat = Pattern::new(&fname.to_lowercase());
                    for ent in std::fs::read_dir(p.parent().unwrap())?.filter_map(|e| e.ok()) {
                        let n = ent.file_name().to_string_lossy().to_lowercase();
                        if pat.matches(&n) {
                            jobs.push((3, String::new(), ent.path().display().to_string()));
                        }
                    }
                } else {
                    jobs.push((rank(&spec), String::new(), spec));
                }
            }
            for j in jobs.iter_mut() {
                let parts: Vec<&str> = j.2.split(['\\', '/']).collect();
                j.1 = if parts.len() >= 2 {
                    parts[parts.len() - 2].to_lowercase()
                } else {
                    String::new()
                };
            }
            jobs.sort_by(|x, y| x.0.cmp(&y.0).then(x.2.cmp(&y.2)));
            let mut per_folder: std::collections::BTreeMap<String, usize> = Default::default();
            let mut errors: Vec<String> = Vec::new();
            let (mut ytds, mut textures) = (0usize, 0usize);
            for (_, folder, spec) in &jobs {
                let stem = std::path::Path::new(&spec.replace('\\', "/"))
                    .file_stem()
                    .map(|f| f.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let dir = if by_file && !stem.is_empty() {
                    out.join(&stem)
                } else if group && !folder.is_empty() {
                    out.join(folder)
                } else {
                    out.clone()
                };
                let res = (|| -> anyhow::Result<usize> {
                    std::fs::create_dir_all(&dir)?;
                    let yi = load(&g, spec)?;
                    let tex = collect_textures(&yi)?;
                    let (n, errs) = cw_cli::export::export_textures(
                        &tex,
                        &dir,
                        cw_cli::export::TexFormat::Dds,
                    )?;
                    for e in errs.iter().take(3) {
                        if errors.len() < 50 {
                            errors.push(format!("{spec}: {e:?}"));
                        }
                    }
                    Ok(n)
                })();
                match res {
                    Ok(n) => {
                        ytds += 1;
                        textures += n;
                        *per_folder.entry(folder.clone()).or_default() += n;
                    }
                    Err(e) => {
                        if errors.len() < 50 {
                            errors.push(format!("{spec}: {e:#}"));
                        }
                    }
                }
            }
            Ok(ok_json(json!({
                "output_dir": out.display().to_string(),
                "ytds_matched": jobs.len(),
                "ytds_exported": ytds,
                "textures_written": textures,
                "per_folder": per_folder,
                "errors": errors,
            })))
        })
        .await
    }

    #[tool(
        description = "List the textures of a YTD, or the textures embedded in a YDR / YDD / YFT: name, size, format, mip count and data size."
    )]
    async fn list_textures(&self, Parameters(a): Parameters<PathArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let input = load(&g, &a.path)?;
            let tex = collect_textures(&input)?;
            let total: usize = tex.iter().map(|t| t.data.len()).sum();
            let items: Vec<Value> = tex
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "width": t.width,
                        "height": t.height,
                        "format": t.format.name(),
                        "mips": t.levels,
                        "bytes": t.data.len(),
                    })
                })
                .collect();
            Ok(ok_json(json!({
                "file": input.game_path.clone().unwrap_or(input.name.clone()),
                "count": items.len(),
                "total_bytes": total,
                "textures": items,
            })))
        })
        .await
    }

    #[tool(
        description = "Look at a texture: returns it as a PNG image (downscaled, alpha kept). Use list_textures first to get names."
    )]
    async fn preview_texture(&self, Parameters(a): Parameters<PreviewArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let input = load(&g, &a.path)?;
            let tex = collect_textures(&input)?;
            let want = a.texture.to_lowercase();
            let Some(t) = tex.iter().find(|t| t.name.to_lowercase() == want) else {
                let names: Vec<&str> = tex.iter().map(|t| t.name.as_str()).take(40).collect();
                anyhow::bail!(
                    "no texture {} in {}; it has: {}",
                    a.texture,
                    input.name,
                    names.join(", ")
                );
            };
            let png = texture_png(t)?;
            let max = a.max_size.unwrap_or(512).clamp(16, 2048);
            let png = downscale_png(&png, max)?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
            Ok(Ok(CallToolResult::success(vec![
                ContentBlock::text(format!(
                    "{} from {}: {}x{} {} ({} mips)",
                    t.name,
                    input.name,
                    t.width,
                    t.height,
                    t.format.name(),
                    t.levels
                )),
                ContentBlock::image(b64, "image/png"),
            ])))
        })
        .await
    }

    #[tool(
        description = "Find which texture dictionary (YTD) holds a texture. Give txd or archetype to follow the game's lookup chain (the dictionary, its HD version and its parent dictionaries); without them only the global / resident dictionaries are checked, so use find_files on *.ytd otherwise."
    )]
    async fn find_texture(&self, Parameters(a): Parameters<FindTextureArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let cache = &g.cache;
            let idx = cache.index();
            let tex = joaat_lower(&a.texture);
            let mut start: Option<u32> = a
                .txd
                .as_deref()
                .map(|t| joaat_lower(t.trim_end_matches(".ytd")));
            let mut asset = None;
            if let Some(an) = &a.archetype {
                let arch = cache
                    .archetype(name_hash(an))
                    .ok_or_else(|| anyhow::anyhow!("unknown archetype {an}"))?;
                start = Some(arch.texture_dict());
                asset = Some(arch.asset_hash());
            }
            let mut chain: Vec<u32> = Vec::new();
            if let Some(s) = start {
                for t in [asset, Some(s)].into_iter().flatten() {
                    if let Some(hd) = cache.hd_txd_hash(t) {
                        chain.push(hd);
                    }
                }
                chain.extend(cache.texture_chain(s));
            }
            if let Some(&r) = idx.texture_lookup.get(&tex) {
                chain.push(r);
            }
            chain.dedup();
            let mut checked = Vec::new();
            for txd in chain {
                let path = cache.ytd_entry(txd).map(|e| e.path().to_string());
                checked.push(json!({"txd": name_of(txd), "path": path}));
                if let cw_world::LoadState::Loaded(d) = cache.load_ytd(txd)
                    && let Some(i) = d.hashes.iter().position(|h| *h == tex)
                    && let Some(t) = d.textures.get(i)
                {
                    return Ok(ok_json(json!({
                        "found": true,
                        "txd": name_of(txd),
                        "path": path,
                        "texture": {
                            "name": t.name, "width": t.width, "height": t.height,
                            "format": t.format.name(), "mips": t.levels,
                        },
                        "checked": checked,
                    })));
                }
            }
            Ok(ok_json(json!({ "found": false, "checked": checked })))
        })
        .await
    }

    #[tool(
        description = "Search archetypes (the game's object definitions from ytyp files: props, buildings) by name words, category (archive folder, e.g. props/roadside) and DLC (pack or update name, e.g. 'cayo perico'). Returns name, category, DLC with its update name and month, hash (signed and hex), size, texture dictionary and LOD distance, sorted by name."
    )]
    async fn search_archetypes(&self, Parameters(a): Parameters<SearchArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let filtered = a.dlc.is_some() || a.category.is_some();
            if a.query.trim().len() < 2 && !filtered {
                anyhow::bail!("query must be at least 2 characters (or give dlc / category)");
            }
            let items = crate::catalogs::search_archetypes(
                &g.cache,
                &a.query,
                a.category.as_deref(),
                a.dlc.as_deref(),
            )?;
            Ok(ok_json(page(&items, a.offset, a.limit)))
        })
        .await
    }

    #[tool(
        description = "Search the vehicles of vehicles.meta by spawn name or in-game name (make and model, e.g. 'Truffade Adder'), class and DLC (pack or update name). Returns spawn name, in-game name, class, type, DLC with its update name and month, hash (signed and hex), handling id and texture dictionary."
    )]
    async fn search_vehicles(&self, Parameters(a): Parameters<VehicleSearchArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        let lists = self.lists.clone();
        blocking(move || {
            let list = lists.vehicles(&g.cache);
            let items = crate::catalogs::search_vehicles(
                &list,
                &a.query,
                a.class.as_deref(),
                a.dlc.as_deref(),
            )?;
            let mut v = page(&items, a.offset, a.limit);
            if items.is_empty() && a.class.is_some() {
                v["classes"] = json!(crate::catalogs::vehicle_classes());
            }
            Ok(ok_json(v))
        })
        .await
    }

    #[tool(
        description = "Search the peds of peds.ymt by name words, ped type (Civilian male, Cop, Animal, Gang...) and DLC (pack or update name). Returns name, type, DLC with its update name and month, hash (signed and hex), props, movement clipset and relationship group."
    )]
    async fn search_peds(&self, Parameters(a): Parameters<PedSearchArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        let lists = self.lists.clone();
        blocking(move || {
            let list = lists.peds(&g.cache);
            let items = crate::catalogs::search_peds(
                &list,
                &a.query,
                a.ped_type.as_deref(),
                a.dlc.as_deref(),
            )?;
            Ok(ok_json(page(&items, a.offset, a.limit)))
        })
        .await
    }

    #[tool(
        description = "Every DLC pack of the game with its update name and release month ('(2024/12) Agents of Sabotage', mp2024_02), newest first, and how many objects, vehicles and peds come from it. The dlc filters of the search tools take a pack or (part of) an update name."
    )]
    async fn list_dlcs(&self) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        let lists = self.lists.clone();
        blocking(move || Ok(ok_json(json!(crate::catalogs::list_dlcs(&g.cache, &lists))))).await
    }

    #[tool(
        description = "The object browser's pictures (320x192 JPEG cards: the model on a light blue background) of up to 24 objects, vehicles or peds: the ones the app has saved come back at once, the others are drawn by the app (no window) and saved for the browser too. Good for showing a set of search results at a glance."
    )]
    async fn thumbnails(&self, Parameters(a): Parameters<ThumbnailsArgs>) -> ToolResult {
        let game = self.game.config().ctx.game.clone();
        blocking(move || {
            let kind = crate::catalogs::ThumbKind::parse(&a.kind)?;
            if a.names.is_empty() {
                anyhow::bail!("give at least one name");
            }
            let names: Vec<String> = a.names.into_iter().take(24).collect();
            let missing: Vec<&String> = names
                .iter()
                .filter(|n| a.force || !crate::catalogs::picture_path(kind, n).is_file())
                .collect();
            // the app draws the missing ones in one go
            let mut errors: std::collections::HashMap<String, String> = Default::default();
            if !missing.is_empty() {
                let mut req = json!({
                    "mode": "thumbs",
                    "kind": kind.name(),
                    "names": missing,
                    "force": a.force,
                });
                if let Some(gf) = &game {
                    req["game"] = json!(gf);
                }
                let wait = std::time::Duration::from_secs(120 + 10 * missing.len() as u64);
                let reply = crate::render::run_app(&req, wait)?;
                for p in reply["pictures"].as_array().into_iter().flatten() {
                    if let (Some(n), Some(e)) = (p["name"].as_str(), p["error"].as_str()) {
                        errors.insert(n.to_string(), e.to_string());
                    }
                }
            }
            let mut blocks = Vec::new();
            for (i, n) in names.iter().enumerate() {
                let path = crate::catalogs::picture_path(kind, n);
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        blocks.push(ContentBlock::text(format!("{}. {n}", i + 1)));
                        blocks.push(ContentBlock::image(
                            base64::engine::general_purpose::STANDARD.encode(&bytes),
                            "image/jpeg",
                        ));
                    }
                    Err(_) => {
                        let why = errors.get(n).map_or("no picture", String::as_str);
                        blocks.push(ContentBlock::text(format!("{}. {n}: {why}", i + 1)));
                    }
                }
            }
            Ok(Ok(CallToolResult::success(blocks)))
        })
        .await
    }

    #[tool(
        description = "Everything about one archetype: ytyp, model / texture / clip / physics dictionaries and their files, bounding box and sphere, LOD distance, flags, and for interiors (MLOs) the rooms, portals and entity sets."
    )]
    async fn archetype_info(&self, Parameters(a): Parameters<NameArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let cache = &g.cache;
            let h = name_hash(&a.name);
            let arch = cache
                .archetype(h)
                .ok_or_else(|| anyhow::anyhow!("no archetype {} (try search_archetypes)", a.name))?;
            let idx = cache.index();
            let b = &arch.def.base;
            let model_file = cache
                .ydr_entry(arch.asset_hash())
                .or_else(|| cache.yft_entry(arch.asset_hash()))
                .or_else(|| {
                    (arch.drawable_dict() != 0)
                        .then(|| cache.ydd_entry(arch.drawable_dict()))
                        .flatten()
                })
                .map(|e| e.path().to_string());
            let txd_chain: Vec<Value> = cache
                .texture_chain(arch.texture_dict())
                .into_iter()
                .map(|t| json!({"txd": name_of(t), "path": cache.ytd_entry(t).map(|e| e.path().to_string())}))
                .collect();
            let f = |v: Vec3| [round2(v.x), round2(v.y), round2(v.z)];
            let mut v = json!({
                "name": name_of(arch.hash),
                "hash": hex(arch.hash),
                "kind": format!("{:?}", arch.kind()).to_lowercase(),
                "ytyp": idx.ytyps.get(&arch.ytyp_hash).map(|y| y.path.clone()),
                "asset_name": name_of(b.asset_name),
                "asset_type": b.asset_type,
                "model_file": model_file,
                "texture_dictionary": txd_chain,
                "hd_texture_dictionary": cache.hd_txd_hash(arch.asset_hash()).map(name_of),
                "drawable_dictionary": (b.drawable_dictionary != 0).then(|| name_of(b.drawable_dictionary)),
                "clip_dictionary": (b.clip_dictionary != 0).then(|| name_of(b.clip_dictionary)),
                "physics_dictionary": (b.physics_dictionary != 0).then(|| name_of(b.physics_dictionary)),
                "bb_min": f(arch.bb_min()),
                "bb_max": f(arch.bb_max()),
                "bs_centre": f(arch.bs_centre()),
                "bs_radius": round2(arch.bs_radius()),
                "lod_dist": arch.lod_dist(),
                "hd_texture_dist": b.hd_texture_dist,
                "flags": hex(arch.flags()),
                "special_attribute": b.special_attribute,
            });
            if let Some(m) = arch.mlo() {
                v["interior"] = json!({
                    "rooms": m.room_names,
                    "portals": m.portals.len(),
                    "entities": m.entities.len(),
                    "entity_sets": m.entity_sets.iter().map(|s| json!({
                        "name": name_of(s.def.name), "entities": s.entities.len()
                    })).collect::<Vec<_>>(),
                });
            }
            Ok(ok_json(v))
        })
        .await
    }

    #[tool(
        description = "Structure of a model (YDR / YFT / YDD) without exporting it: drawables (a fragment's main, cloth and array drawables), skeleton bones with their default-pose positions, shaders with textures and parameters, embedded textures, and per LOD every model (bone, skinned, offset it is placed at) and geometry (shader, vertex / triangle counts, vertex layout, local and placed bounds, vertex colour channel values such as tint palette columns, blend indices used). Takes an archetype name or any model file name."
    )]
    async fn model_info(&self, Parameters(a): Parameters<ModelInfoArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let lod = a.lod.unwrap_or_else(|| "high".into()).to_lowercase();
            if !matches!(lod.as_str(), "high" | "med" | "low" | "vlow" | "all") {
                anyhow::bail!("lod must be high, med, low, vlow or all");
            }
            let o = crate::model::Opts {
                lod,
                drawable: a.drawable,
                bones: a.bones.unwrap_or(true),
                params: a.params.unwrap_or(true),
            };
            crate::model::model_info(&g, &a.name, &o).map(ok_json)
        })
        .await
    }

    #[tool(
        description = "Take a picture with the CodeWalker RS app's own renderer (no window): a model alone like the model viewer (`model`), or the map like the world view at a world position (`position`) or around a placed archetype (`placed`). Camera by heading / pitch / distance (or zoom for models), time of day by `hour`. Returns the picture and saves the full-size PNG. Use it to check how things render; world renders wait for the streaming to finish (10-60 s)."
    )]
    async fn render(&self, Parameters(a): Parameters<RenderArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        // placed archetype: its placement from the entity index
        let mut placed_at: Option<(Vec3, f32, String)> = None;
        if let Some(name) = &a.placed {
            let idx = match self.game.entities().await {
                Ok(i) => i,
                Err(e) => return tool_err(e),
            };
            let h = name_hash(name);
            let list: Vec<&Placement> = idx
                .by_archetype
                .get(&h)
                .map(|v| {
                    v.iter()
                        .map(|&i| &idx.items[i as usize])
                        .filter(|p| is_hd(p))
                        .collect()
                })
                .unwrap_or_default();
            let i = a.placement_index.unwrap_or(0);
            let Some(p) = list.get(i) else {
                return tool_err(format!(
                    "{name} has {} placements (use find_placements)",
                    list.len()
                ));
            };
            let (centre, radius) = g
                .cache
                .archetype(h)
                .map_or((Vec3::ZERO, 2.0), |ar| (ar.bs_centre(), ar.bs_radius()));
            placed_at = Some((
                p.position + p.orientation * centre,
                (radius * 4.0).max(20.0),
                idx.ymaps[p.ymap as usize].clone(),
            ));
        }
        let game = self.game.config().ctx.game.clone();
        blocking(move || {
            let mut req = json!({
                "width": a.width.unwrap_or(1280).clamp(64, 3840),
                "height": a.height.unwrap_or(720).clamp(64, 2160),
            });
            if let Some(gf) = game {
                req["game"] = json!(gf);
            }
            for (k, v) in [("heading", a.heading), ("pitch", a.pitch), ("hour", a.hour)] {
                if let Some(v) = v {
                    req[k] = json!(v);
                }
            }
            let (label, extra) = if let Some((mode, name)) = a
                .vehicle
                .as_ref()
                .map(|v| ("vehicle", v))
                .or(a.ped.as_ref().map(|p| ("ped", p)))
            {
                req["mode"] = json!(mode);
                req["name"] = json!(name);
                if let Some(z) = a.zoom {
                    req["zoom"] = json!(z);
                }
                (name.clone(), json!({}))
            } else if let Some(m) = &a.model {
                let path = crate::model::model_path(&g, m)?;
                req["mode"] = json!("model");
                req["file"] = json!(path);
                if let Some(z) = a.zoom {
                    req["zoom"] = json!(z);
                }
                (m.clone(), json!({"file": path}))
            } else {
                let (target, dist, extra) = match (&placed_at, a.position) {
                    (_, Some(p)) => (Vec3::from_array(p), 15.0, json!({})),
                    (Some((p, d, ymap)), None) => (
                        *p,
                        *d,
                        json!({"placement": [round2(p.x), round2(p.y), round2(p.z)], "ymap": ymap}),
                    ),
                    (None, None) => {
                        anyhow::bail!("give `model`, `vehicle`, `ped`, `position` or `placed`")
                    }
                };
                req = crate::render::world_request(target.to_array(), &req);
                req["distance"] = json!(a.distance.unwrap_or(dist));
                // a placed prop is seen from above its surroundings (walls, trees) by default
                if placed_at.is_some() && a.position.is_none() && a.pitch.is_none() {
                    req["pitch"] = json!(-30.0);
                }
                req["max_seconds"] = json!(a.max_seconds.unwrap_or(120.0));
                let label = a.placed.clone().unwrap_or_else(|| "world".into());
                (label, extra)
            };
            let out = a
                .out_file
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| crate::render::default_out(&label));
            req["out"] = json!(out);
            let wait = a.max_seconds.unwrap_or(120.0).clamp(5.0, 600.0) as u64 + 90;
            let mut info = crate::render::run_app(&req, std::time::Duration::from_secs(wait))?;
            if let (Some(o), Some(e)) = (info.as_object_mut(), extra.as_object()) {
                o.extend(e.clone());
            }
            let jpg =
                crate::render::preview_jpeg(&out, a.preview_size.unwrap_or(1024).clamp(128, 1920))?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&jpg);
            Ok(Ok(CallToolResult::success(vec![
                ContentBlock::text(info.to_string()),
                ContentBlock::image(b64, "image/jpeg"),
            ])))
        })
        .await
    }

    #[tool(
        description = "Find where an archetype is placed in the map: every entity in the active ymaps (and inside interiors) with position, heading (degrees, for SetEntityHeading) and quaternion. Great for building configs from real coordinates, e.g. all ATMs, vending machines or dumpsters. The first call indexes all ymaps (can take a while)."
    )]
    async fn find_placements(&self, Parameters(a): Parameters<PlacementArgs>) -> ToolResult {
        let idx = match self.game.entities().await {
            Ok(i) => i,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let q = a.archetype.trim().to_lowercase();
            if q.len() < 2 {
                anyhow::bail!("archetype must be at least 2 characters");
            }
            let names = JenkIndex::global();
            let arch_hashes: Vec<u32> = if a.exact || q.starts_with("0x") {
                vec![name_hash(&q)]
            } else {
                idx.by_archetype
                    .keys()
                    .copied()
                    .filter(|h| names.get(*h).is_some_and(|n| n.to_lowercase().contains(&q)))
                    .collect()
            };
            let interiors = a.include_interiors.unwrap_or(true);
            let hd_only = a.hd_only.unwrap_or(true);
            let near = a.near.map(Vec3::from_array);
            let radius = a.radius.unwrap_or(100.0);
            let mut hits: Vec<(&Placement, Option<f32>)> = arch_hashes
                .iter()
                .filter_map(|h| idx.by_archetype.get(h))
                .flatten()
                .map(|&i| &idx.items[i as usize])
                .filter(|p| interiors || p.interior.is_none())
                .filter(|p| !hd_only || is_hd(p))
                .filter_map(|p| match near {
                    Some(c) => {
                        let d = p.position.distance(c);
                        (d <= radius).then_some((p, Some(d)))
                    }
                    None => Some((p, None)),
                })
                .collect();
            if near.is_some() {
                hits.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            } else {
                hits.sort_by(|a, b| {
                    (name_of(a.0.archetype), a.0.ymap, a.0.index)
                        .cmp(&(name_of(b.0.archetype), b.0.ymap, b.0.index))
                });
            }
            let mut counts: Vec<(String, usize)> = Vec::new();
            for (p, _) in &hits {
                let n = name_of(p.archetype);
                match counts.iter_mut().find(|c| c.0 == n) {
                    Some(c) => c.1 += 1,
                    None => counts.push((n, 1)),
                }
            }
            let items: Vec<Value> = hits.iter().map(|(p, d)| placement_json(&idx, p, *d)).collect();
            let mut v = page(&items, a.offset, a.limit);
            v["archetypes"] = json!(counts.into_iter().map(|(n, c)| json!({"name": n, "count": c})).collect::<Vec<_>>());
            if items.is_empty() {
                v["note"] = json!("no placements: check the name with search_archetypes; props spawned by scripts are not in ymaps");
            }
            Ok(ok_json(v))
        })
        .await
    }

    #[tool(
        description = "Entities placed near a world position (nearest first): archetype, position, heading, ymap. Optionally filter by archetype name substring."
    )]
    async fn entities_near(&self, Parameters(a): Parameters<NearArgs>) -> ToolResult {
        let idx = match self.game.entities().await {
            Ok(i) => i,
            Err(e) => return tool_err(e),
        };
        blocking(move || {
            let c = Vec3::new(a.x, a.y, a.z);
            let r = a.radius.unwrap_or(25.0).clamp(0.1, 500.0);
            let q = a.query.as_deref().map(str::to_lowercase);
            let hd_only = a.hd_only.unwrap_or(true);
            let mut hits: Vec<(&Placement, f32)> = idx
                .items
                .iter()
                .filter(|p| !hd_only || is_hd(p))
                .filter_map(|p| {
                    let d = p.position.distance(c);
                    (d <= r).then_some((p, d))
                })
                .filter(|(p, _)| {
                    q.as_deref()
                        .is_none_or(|q| name_of(p.archetype).to_lowercase().contains(q))
                })
                .collect();
            hits.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            let items: Vec<Value> = hits
                .iter()
                .map(|(p, d)| placement_json(&idx, p, Some(*d)))
                .collect();
            Ok(ok_json(page(&items, None, a.limit)))
        })
        .await
    }

    #[tool(
        description = "joaat hash of strings (lowercased), as hex, unsigned and signed (for Lua / natives)."
    )]
    async fn hash(&self, Parameters(a): Parameters<StringsArgs>) -> ToolResult {
        let items: Vec<Value> = a
            .strings
            .iter()
            .map(|s| {
                let h = joaat_lower(s);
                json!({"string": s, "hex": hex(h), "unsigned": h, "signed": h as i32})
            })
            .collect();
        ok_json(json!({ "hashes": items }))
    }

    #[tool(
        description = "Reverse joaat hashes to names using all archive file names, archetype names, meta field names and the bundled string list."
    )]
    async fn unhash(&self, Parameters(a): Parameters<HashesArgs>) -> ToolResult {
        // the name tables are filled while the game opens; work without it too
        let _ = self.game.get().await;
        cw_cli::tools::register_known_names();
        let idx = JenkIndex::global();
        let items: Vec<Value> = a
            .hashes
            .iter()
            .map(|s| match parse_hash(s) {
                Some(h) => {
                    let n = idx
                        .get(h)
                        .or_else(|| cw_meta::meta_name(h).map(str::to_string));
                    json!({"input": s, "hex": hex(h), "name": n})
                }
                None => json!({"input": s, "error": "not a hash"}),
            })
            .collect();
        ok_json(json!({ "results": items }))
    }

    #[tool(
        description = "Look up in-game text (GXT2, American English) by label: vehicle display names, help texts, notifications."
    )]
    async fn gxt_lookup(&self, Parameters(a): Parameters<LabelsArgs>) -> ToolResult {
        let g = match self.game.get().await {
            Ok(g) => g,
            Err(e) => return tool_err(e),
        };
        let idx = g.cache.index();
        let items: Vec<Value> = a
            .labels
            .iter()
            .map(|l| {
                let h = if l.starts_with("0x") || l.starts_with("0X") {
                    parse_hash(l).unwrap_or(0)
                } else {
                    joaat_lower(l)
                };
                json!({"label": l, "hex": hex(h), "text": idx.global_text.get(&h)})
            })
            .collect();
        ok_json(json!({ "results": items, "strings_loaded": idx.global_text.len() }))
    }
}

/// Shrink a PNG so its longest side is at most `max`.
fn downscale_png(png: &[u8], max: u32) -> anyhow::Result<Vec<u8>> {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png)?;
    if img.width() <= max && img.height() <= max {
        return Ok(png.to_vec());
    }
    let img = img.resize(max, max, image::imageops::FilterType::Triangle);
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for CwServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "codewalker-rs",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "Read-only access to an installed GTA V's files through codewalker-rs. \
                 Paths are archive paths like x64c.rpf\\levels\\gta5\\props\\...\\prop_atm_01.ydr; \
                 most tools also accept a bare file name. Coordinates are GTA world coordinates \
                 (Z up), headings in degrees. Big results are paged: use offset / next_offset.",
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_parse_in_every_notation() {
        assert_eq!(parse_hash("0xB779A091"), Some(0xB779A091));
        assert_eq!(parse_hash("B779A091"), Some(0xB779A091));
        assert_eq!(parse_hash("3078201489"), Some(0xB779A091));
        assert_eq!(parse_hash("-1216765807"), Some(0xB779A091));
        assert_eq!(parse_hash("adder"), None);
        assert_eq!(name_hash("adder"), 0xB779A091);
        assert_eq!(name_hash("0xB779A091"), 0xB779A091);
    }

    #[test]
    fn paging_reports_next_offset() {
        let items: Vec<u32> = (0..120).collect();
        let v = page(&items, None, None);
        assert_eq!(v["total"], 120);
        assert_eq!(v["returned"], 50);
        assert_eq!(v["next_offset"], 50);
        let v = page(&items, Some(100), Some(50));
        assert_eq!(v["returned"], 20);
        assert!(v.get("next_offset").is_none());
    }

    #[test]
    fn heading_follows_yaw() {
        let p = Placement {
            archetype: 0,
            position: Vec3::ZERO,
            orientation: glam::Quat::from_rotation_z(90f32.to_radians()),
            ymap: 0,
            index: 0,
            interior: None,
            entity_set: None,
            lod_level: 0,
        };
        assert!((p.heading() - 90.0).abs() < 0.01);
        let p = Placement {
            orientation: glam::Quat::from_rotation_z(-30f32.to_radians()),
            ..p
        };
        assert!((p.heading() - 330.0).abs() < 0.01);
    }
}
