//! `cw`: command-line tool for GTA V archives and resources.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use cw_cli::archive::{self, extract_all, find_in, format_rows, resolve_targets};
use cw_cli::ctx::{Ctx, Session, load_input};
use cw_cli::export::{LodArg, TexFormat, model_command, tex_command};
use cw_cli::pattern::Pattern;
use cw_cli::tools;
use cw_cli::verify::{VERIFY_TYPES, verify_entries};

/// CodeWalker for the command line: list, extract and convert GTA V files.
#[derive(Parser)]
#[command(name = "cw", version, about)]
struct Cli {
    /// GTA V folder (or set GTA_FOLDER).
    #[arg(long, global = true, env = "GTA_FOLDER")]
    game: Option<PathBuf>,
    /// The game is GTA V Enhanced (gen9).
    #[arg(long, global = true)]
    gen9: bool,
    /// Key cache file (default: <config dir>/codewalker-rs/keys.bin).
    #[arg(long, global = true, env = "CW_KEYS_CACHE")]
    keys_cache: Option<PathBuf>,
    /// More logging (-v info, -vv debug).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Find or load the decryption keys for the game folder and save the cache.
    Keys,
    /// List the entries of an .rpf on disk or of a path inside the game archives.
    Ls {
        /// An .rpf file, or a game path prefix (e.g. `x64a.rpf\levels`); empty lists all archives.
        #[arg(default_value = "")]
        target: String,
        /// Recurse into sub directories and nested archives.
        #[arg(short, long)]
        recursive: bool,
        /// Show size, type, resource version and encryption.
        #[arg(short, long)]
        long: bool,
    },
    /// Search all game entries by glob (`*.ytd`) or substring (`adder`).
    Find {
        /// Pattern.
        pattern: String,
        /// Show size, type, resource version and encryption.
        #[arg(short, long)]
        long: bool,
    },
    /// Extract files (decrypted / decompressed; resources as RSC7 files).
    Extract {
        /// Game path, directory, glob / substring pattern, or an .rpf on disk.
        target: String,
        /// Output directory.
        #[arg(short, long)]
        output: PathBuf,
        /// Keep resources exactly as stored (compressed) with a reconstructed RSC7 header.
        #[arg(long)]
        raw: bool,
    },
    /// Print a summary of a file (on disk or a game path).
    Info {
        /// File on disk or game path.
        file: String,
    },
    /// Export the textures of a YTD (or embedded in YDR / YDD / YFT).
    Tex {
        /// File on disk or game path.
        file: String,
        /// Output directory.
        #[arg(short, long)]
        output: PathBuf,
        /// Output format.
        #[arg(short, long, value_enum, default_value = "dds")]
        format: TexFormat,
    },
    /// Export a YDR / YDD / YFT as .glb or .obj.
    Model {
        /// File on disk or game path.
        file: String,
        /// Output file (.glb or .obj).
        #[arg(short, long)]
        output: PathBuf,
        /// Level of detail.
        #[arg(long, value_enum, default_value = "high")]
        lod: LodArg,
        /// Embed diffuse textures (also looks for a sibling YTD).
        #[arg(long)]
        textures: bool,
    },
    /// Convert Meta / PSO / RBF files (ymap, ytyp, ymt, .meta, .pso, ...) to XML.
    Xml {
        /// File on disk or game path.
        file: String,
        /// Output file (default: stdout).
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Dump a GXT2 string table.
    Text {
        /// File on disk or game path.
        file: String,
    },
    /// Compute joaat hashes.
    Hash {
        /// Strings to hash (lowercased like the game does).
        #[arg(required = true)]
        strings: Vec<String>,
    },
    /// Reverse hashes using the known name tables (and the game archives with --game).
    Unhash {
        /// Hex hashes.
        #[arg(required = true)]
        hashes: Vec<String>,
    },
    /// Parse every known resource in the game and report failures.
    Verify {
        /// Only these types (comma separated), default all.
        #[arg(short, long, value_delimiter = ',')]
        types: Vec<String>,
        /// Also decode meshes and textures.
        #[arg(long)]
        deep: bool,
        /// Exit with an error code when anything failed.
        #[arg(long)]
        strict: bool,
    },
}

fn run(cli: Cli) -> Result<bool> {
    let ctx = Ctx::new(cli.game, cli.gen9, cli.keys_cache);
    let mut sess = Session::new(ctx);
    match cli.command {
        Command::Keys => print!("{}", tools::keys_command(&sess.ctx)?),
        Command::Ls {
            target,
            recursive,
            long,
        } => {
            let l = archive::ls(&mut sess, &target, recursive)?;
            print!("{}", format_rows(&l.rows, long, l.full_paths));
        }
        Command::Find { pattern, long } => {
            let mgr = sess.manager()?;
            let found = find_in(mgr.iter_entries(), &Pattern::new(&pattern));
            let rows: Vec<_> = found.iter().map(archive::row_for).collect();
            print!("{}", format_rows(&rows, long, true));
            eprintln!("{} matches", rows.len());
        }
        Command::Extract {
            target,
            output,
            raw,
        } => {
            let entries = resolve_targets(&mut sess, &target)?;
            let st = extract_all(&entries, &output, raw, true);
            println!(
                "extracted {} files ({} bytes) to {}",
                st.ok,
                st.bytes,
                output.display()
            );
            for e in st.errors.iter().take(20) {
                eprintln!("  failed: {e}");
            }
            if st.failed > 0 {
                bail!("{} of {} files failed", st.failed, st.ok + st.failed);
            }
        }
        Command::Info { file } => {
            let input = load_input(&mut sess, &file)?;
            print!("{}", cw_cli::info::describe(&input)?);
        }
        Command::Tex {
            file,
            output,
            format,
        } => {
            let input = load_input(&mut sess, &file)?;
            tex_command(&input, &output, format)?;
        }
        Command::Model {
            file,
            output,
            lod,
            textures,
        } => {
            let input = load_input(&mut sess, &file)?;
            model_command(&mut sess, &input, &output, lod, textures)?;
        }
        Command::Xml { file, output } => {
            let input = load_input(&mut sess, &file)?;
            tools::xml_command(&input, output.as_deref())?;
        }
        Command::Text { file } => {
            cw_meta::register_meta_names();
            let input = load_input(&mut sess, &file)?;
            tools::text_command(&input)?;
        }
        Command::Hash { strings } => {
            for l in tools::hash_lines(&strings) {
                println!("{l}");
            }
        }
        Command::Unhash { hashes } => {
            tools::prepare_unhash(&mut sess)?;
            for l in tools::unhash_lines(&hashes) {
                println!("{l}");
            }
        }
        Command::Verify {
            types,
            deep,
            strict,
        } => {
            let types: Vec<String> = if types.is_empty() {
                VERIFY_TYPES.iter().map(|s| s.to_string()).collect()
            } else {
                types
                    .iter()
                    .map(|t| t.trim_start_matches('.').to_lowercase())
                    .collect()
            };
            cw_meta::register_meta_names();
            let mgr = sess.manager()?;
            println!(
                "{} archives, {} entries",
                mgr.all_rpfs.len(),
                mgr.entry_count()
            );
            let report = verify_entries(mgr.iter_entries(), &types, deep, true);
            print!("{}", report.format());
            return Ok(!strict || report.all_ok());
        }
    }
    Ok(true)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let level = match cli.verbose {
        0 => "warn",
        1 => "info",
        _ => "debug",
    };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(level)).init();
    match run(cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(2),
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
