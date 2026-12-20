//! `cw-mcp`: Model Context Protocol server over stdio that gives AI assistants read access to an
//! installed GTA V through codewalker-rs (file search, model / texture info, texture previews,
//! archetypes, map placements, hashes, game text).
//!
//! stdout carries the protocol, so all logging goes to stderr.

mod catalogs;
mod game;
mod model;
mod render;
mod server;

use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;
use cw_cli::ctx::Ctx;
use cw_world::CacheOptions;
use rmcp::ServiceExt;

use crate::game::{Game, GameConfig};
use crate::server::CwServer;

/// MCP server for GTA V files (codewalker-rs).
#[derive(Parser)]
#[command(name = "cw-mcp", version, about)]
struct Args {
    /// GTA V folder (or set GTA_FOLDER).
    #[arg(long, env = "GTA_FOLDER")]
    game: PathBuf,
    /// The game is GTA V Enhanced (gen9).
    #[arg(long)]
    gen9: bool,
    /// Key cache file (default: <config dir>/codewalker-rs/keys.bin).
    #[arg(long, env = "CW_KEYS_CACHE")]
    keys_cache: Option<PathBuf>,
    /// Load DLC content up to this pack (folder name, e.g. `mpchristmas3`); default newest.
    #[arg(long)]
    dlc: Option<String>,
    /// Base game only, no DLC.
    #[arg(long)]
    no_dlc: bool,
    /// Prefer files from the game's `mods` folder.
    #[arg(long)]
    mods: bool,
    /// Open the game on the first tool call instead of at startup.
    #[arg(long)]
    lazy: bool,
    /// Also build the entity placement index at startup (otherwise on the first
    /// find_placements / entities_near call).
    #[arg(long)]
    index: bool,
    /// More logging on stderr (-v info, -vv debug).
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let level = match args.verbose {
        0 => "warn",
        1 => "info",
        _ => "debug",
    };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(level))
        .target(env_logger::Target::Stderr)
        .init();

    let cfg = GameConfig {
        ctx: Ctx::new(Some(args.game), args.gen9, args.keys_cache),
        cache: CacheOptions {
            dlc_level: args.dlc,
            enable_dlc: !args.no_dlc,
            enable_mods: args.mods,
            ..Default::default()
        },
    };
    let game = Arc::new(Game::new(cfg));
    if !args.lazy {
        // open the game in the background so the first tool call is fast; the MCP handshake
        // does not wait for it
        let g = game.clone();
        let index = args.index;
        tokio::spawn(async move {
            if let Err(e) = g.get().await {
                log::error!("opening the game failed: {e:#}");
            } else if index && let Err(e) = g.entities().await {
                log::error!("indexing entities failed: {e:#}");
            }
        });
    }

    let service = CwServer::new(game)
        .serve(rmcp::transport::stdio())
        .await
        .inspect_err(|e| log::error!("MCP serve error: {e}"))?;
    service.waiting().await?;
    Ok(())
}
