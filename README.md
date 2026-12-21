<div align="center">

# codewalker-rs

**A Rust port of [CodeWalker](https://github.com/dexyfex/CodeWalker): a file explorer, model viewer, world viewer and map editor for GTA V.**

[![CI](https://github.com/PEEVEEz/codewalker-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/PEEVEEz/codewalker-rs/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.95+](https://img.shields.io/badge/rust-1.95%2B-orange.svg)](https://www.rust-lang.org)
![Platform: Windows](https://img.shields.io/badge/platform-Windows-lightgrey.svg)

[Features](#features) · [Performance](#performance) · [Getting started](#getting-started) · [Command line](#command-line) · [MCP server](#mcp-server) · [Workspace](#workspace) · [Contributing](#contributing) · [Credits](#credits)

</div>

---

codewalker-rs reads, renders and edits the files of Grand Theft Auto V (Legacy and Enhanced editions).
It follows CodeWalker closely: the same file formats, the same world view controls, and `.cwproj` projects that
both tools can open. The desktop app uses [egui](https://github.com/emilk/egui) and
[wgpu](https://wgpu.rs) instead of WinForms and DirectX 11, and every format is also available as a library
crate, through a command-line tool, and through an [MCP](https://modelcontextprotocol.io) server that lets AI
assistants search and inspect the game files.

<p align="center">
  <img src="assets/screenshots/world-view.jpg" alt="The world view showing the downtown Los Santos skyline, freeways and the hills behind" width="100%">
  <br>
  <em>The world view: downtown Los Santos with the toolbar and side panel.</em>
</p>

> [!NOTE]
> This project is a work in progress. Most of CodeWalker is ported, but expect rough edges and missing pieces.
> Back up your files before you save over them.

## Features

### World view

- CodeWalker's side panel (View, Markers, Selection and Options tabs) and toolbar, with the same camera and key bindings:
  WASD, R / F, Shift / Ctrl for speed, drag to look, mouse wheel to zoom.
- Perspective, orthographic and 2D map cameras, controller support, and a ped / first-person mode.
- World, Ymap and Model view modes, markers, and World Search, Info and Statistics windows.
- Rendering: timecycle and weather sky, sun, moon and cloud hats, cascaded shadows, HDR with eye adaptation and bloom,
  deferred LOD lights and drawable lights, distant lights, water, grass, tree LOD billboards, terrain and tint
  materials, HD texture dictionaries, and CodeWalker's render modes.
- 18 selection modes, a move / rotate / scale gizmo with grid and ground snapping.
- Overlays for collision (with layer filters), paths, navmeshes, trains, scenarios, pop zones, car generators,
  occluders, MLO rooms and portals, water quads, heightmaps, watermaps, audio zones and skeletons.

### Editing

- A project window that opens and saves CodeWalker-compatible `.cwproj` projects.
- Edit ymaps, ytyps, paths, navmeshes, train tracks, collision, interiors, scenarios and audio, with undo and redo.
- Menyoo XML import, a manifest generator, and the LOD light and navmesh generators.

### Explorer and viewers

- RPF explorer with an edit mode and icon, list and details views.
- Texture viewer, and a model viewer with GPU skinning, animation playback, and material and light editors.
- Peds window with animation, Vehicles window with colours and liveries, and a Cutscene window.
- Object browser: every archetype, vehicle and ped in a searchable grid of pictures, filtered by category (archive folder, vehicle class, ped type), DLC update and favourites, with a live 3D preview. Pictures are made while scrolling and kept on disk (up to 400 MB per kind).
- Audio player and Audio Explorer.
- Viewers for REL, FXC, YPT, YLD, MRF, GTXD, distant lights and records, plus binary search and extract tools.

<p align="center">
  <img src="assets/screenshots/explorer.png" alt="RPF explorer listing the vehicle files inside vehicles.rpf" width="100%">
  <br>
  <em>The RPF explorer: browsing the files inside vehicles.rpf.</em>
</p>

### File formats

| Area | Formats |
|---|---|
| Archives | RPF7 read and write (add, replace, rename, delete, defragment, new archives), AES and NG decryption, NG re-encryption, nested archives |
| Resources | YTD, YDR, YDD, YFT, YBN, YND, YNV: read, write and XML export / import, in both Legacy and Gen9 (Enhanced) layouts. YCD, YED, YFD. FBX import to YDR |
| Metadata | Meta, PSO and RBF: read, write and XML import / export. Typed YMAP and YTYP read and save |
| Audio | AWC (PCM / ADPCM, WAV export), REL read and write |
| Other | FXC, YPT, YLD, MRF, GTXD, YVR / YWR, CUT, GXT2, peds / vehicles / carcols meta, timecycle, weather, clouds, water, distant lights, train tracks, pop zones, scenarios, cache files, heightmaps, watermaps, DLC setup files |

## Performance

codewalker-rs against the original CodeWalker 3.0 on the same game files.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/benchmark-dark.svg">
    <img src="assets/benchmark.svg" alt="Bar chart of time to finish each task. Opening all archives takes 2.87 s in CodeWalker and 0.93 s in codewalker-rs, world startup 4.29 s and 1.39 s, and loading 2,000 files of each type is 19 to 22 times faster" width="100%">
  </picture>
</p>

## Getting started

### Requirements

- A legal PC copy of GTA V (Legacy or Enhanced). codewalker-rs ships no game files.
- Windows 10 or 11 with a GPU that supports Direct3D 12 or Vulkan.
- To build from source: [Rust](https://rustup.rs) 1.95 or newer (the workspace uses edition 2024).

### Download

Get the latest Windows build from the [Releases](https://github.com/PEEVEEz/codewalker-rs/releases/latest) page.
Unzip it anywhere and run `codewalker.exe`. The zip also contains `cw.exe`, the command-line tool, and
`cw-mcp.exe`, the [MCP server](#mcp-server).

### Build from source

```sh
git clone https://github.com/PEEVEEz/codewalker-rs.git
cd codewalker-rs
cargo run --release -p codewalker
```

On first start the app looks for the game in the usual Steam, Epic Games and Rockstar Games folders. If it does
not find it, choose the folder yourself. Settings are saved in `%APPDATA%\codewalker-rs`.

The first build takes a while. Later builds are incremental.

### Game keys

GTA V archives are encrypted. Like CodeWalker, codewalker-rs finds the AES key inside your own copy of the
game executable (`GTA5.exe`, or `GTA5_Enhanced.exe` for the Enhanced edition) and uses it to unlock the remaining
key tables in `data/magic.dat`, which comes from CodeWalker. Those tables are useless without the game. The keys
are cached after the first scan, so later starts are fast.

## Command line

The `cw` tool works with the same libraries as the app, without a window.

```sh
cargo install --path crates/cw-cli   # installs `cw`
cw --help
```

Point it at the game with `--game <folder>` or the `GTA_FOLDER` environment variable. Add `--gen9` for the Enhanced
edition.

```sh
cw --game "C:\Program Files\Epic Games\GTAV" keys   # find and cache the keys
cw find "*adder*"                                   # search every archive
cw extract "*adder*" -o out                         # extract matching files
cw model out/adder.yft -o adder.glb --textures      # export a model to glTF
cw tex out/adder.ytd -o textures --format png       # export textures
cw xml out/some_map.ymap -o some_map.ymap.xml       # convert Meta / PSO / RBF to XML
cw verify --types ydr,ytd                           # parse resources and report failures
```

| Command | What it does |
|---|---|
| `keys` | Find the decryption keys for the game folder and save the cache |
| `ls` | List the entries of an `.rpf` file or a path inside the game archives |
| `find` | Search all game entries by glob (`*.ytd`) or substring (`adder`) |
| `extract` | Extract files, decrypted and decompressed |
| `info` | Print a summary of a file |
| `tex` | Export textures as DDS or PNG |
| `model` | Export a YDR / YDD / YFT as `.glb` or `.obj` |
| `xml` | Convert Meta, PSO and RBF files to XML |
| `text` | Dump a GXT2 string table |
| `hash` / `unhash` | Compute a JOAAT hash, or look up the name behind one |
| `verify` | Parse every resource in the game and report failures per file type |

Run `cw <command> --help` for the options of each command.

## MCP server

`cw-mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server. It lets AI assistants such as Claude
or Cursor search and inspect the game files: find files, read model and texture details, look at textures, look up
archetypes, find where props are placed in the map, and export models as XML for Sollumz. It opens the game once
and keeps it loaded, so lookups are fast.

It never changes game files. `export_xml`, `export_textures` and `render` are the only tools that write, and only
into the folder they are given (`render` defaults to the temp folder). `thumbnails` saves the pictures it draws into
the object browser's picture folder.

`cw-mcp.exe` is in the release zip. To build it yourself:

```sh
cargo build --release -p cw-mcp
```

Claude Code:

```sh
claude mcp add codewalker -- "C:\path\to\cw-mcp.exe" --game "C:\Program Files\Epic Games\GTAV"
```

Claude Desktop (`%APPDATA%\Claude\claude_desktop_config.json`) or Cursor (`.cursor/mcp.json`):

```json
{
  "mcpServers": {
    "codewalker": {
      "command": "C:\\path\\to\\cw-mcp.exe",
      "args": ["--game", "C:\\Program Files\\Epic Games\\GTAV", "--index"]
    }
  }
}
```

Options: `--gen9` for the Enhanced edition, `--dlc <pack>` or `--no-dlc`, `--mods`, `--index` to build the map
placement index at startup, `--lazy` to open the game on the first call instead, and `-v` for logging (to stderr).

`render` and `thumbnails` start the app (`codewalker.exe` next to `cw-mcp.exe`, or `CW_APP`) with `--render` to draw
without a window, using the app's settings. Tools that take a file also accept an archetype, vehicle or ped name (`prop_atm_01`,
`adder`) and use its model file.

| Tool | What it does |
|---|---|
| `game_status` | Load state, archive / entry / archetype counts, DLC level |
| `find_files` | Glob or substring search over every archive path, filtered by extension |
| `list_dir` | Browse a directory or nested archive |
| `file_info` | Summary of a model, texture dictionary, collision file, archive and more |
| `model_info` | A model's structure as JSON: drawables (fragment main, cloth, array), bones with their default-pose positions, shaders with textures and parameters, and per LOD every model and geometry (bone, placed offset, vertex layout, bounds, vertex colour values such as tint palette columns). Takes an archetype name or any model file name |
| `render` | A picture from the app's own renderer: a model alone like the model viewer, a vehicle in its first paint or a ped assembled like their windows, or the map like the world view at a position or around a placed archetype, with camera heading, pitch, distance and time of day |
| `thumbnails` | The object browser's picture cards of up to 24 objects, vehicles or peds; ones not saved yet are drawn by the app and kept for the browser |
| `meta_to_xml` | YMAP, YTYP, YMT, `.meta`, PSO and RBF to XML, returned in parts |
| `export_xml` | YDR, YDD, YFT, YTD or YBN to CodeWalker XML with DDS textures, ready for Sollumz |
| `export_textures` | Textures of many YTDs at once (a pattern, a list or a JSON file of paths) as DDS, grouped by folder |
| `list_textures` | Textures of a YTD, or embedded in a YDR, YDD or YFT |
| `preview_texture` | A texture as a downscaled PNG the assistant can look at |
| `find_texture` | Which YTD holds a texture, following HD and parent dictionaries |
| `search_archetypes` | Archetypes by name words, category and DLC, with ytyp, texture dictionary, size and LOD distance |
| `search_vehicles` | Vehicles by spawn or in-game name, class and DLC, with hash, handling id and type |
| `search_peds` | Peds by name, ped type and DLC, with hash, movement clipset and relationship group |
| `list_dlcs` | Every DLC pack with its update name and month and how many objects, vehicles and peds it adds. The `dlc` filters take a pack (`mpheist4`) or an update name (`cayo perico`) |
| `archetype_info` | One archetype in full, including interior rooms, portals and entity sets |
| `find_placements` | Every placement of an archetype in the map and in interiors: position, heading, ymap |
| `entities_near` | Entities around a world position, nearest first |
| `hash` / `unhash` | JOAAT hashes both ways (hex, unsigned and signed) |
| `gxt_lookup` | In-game text by GXT label |

Paths can be full archive paths (`x64c.rpf\levels\gta5\...\prop_atm_01.ydr`), bare file names (`prop_atm_01.ydr`,
resolved the way the game would, DLC overrides included) or files on disk. Long results are paged.

## Workspace

The project is a Cargo workspace. Each crate can be used on its own.

| Crate | Purpose |
|---|---|
| [`cw-core`](crates/cw-core) | JOAAT hashing, hash-to-name index, binary reader and writer |
| [`cw-crypto`](crates/cw-crypto) | AES and NG crypto, key extraction from the game executable |
| [`cw-rpf`](crates/cw-rpf) | RPF7 archives and game folder scanning |
| [`cw-resource`](crates/cw-resource) | RSC7 resources: textures, drawables, fragments, bounds, DDS |
| [`cw-meta`](crates/cw-meta) | Meta, PSO and RBF, XML conversion, YMAP and YTYP |
| [`cw-formats`](crates/cw-formats) | YND, YNV, GXT2, cache files, heightmaps, DLC files and more |
| [`cw-world`](crates/cw-world) | Game file cache, archetypes, map streaming |
| [`cw-render`](crates/cw-render) | wgpu renderer |
| [`cw-cli`](crates/cw-cli) | The `cw` command-line tool |
| [`cw-mcp`](crates/cw-mcp) | MCP server for AI assistants |
| [`codewalker`](crates/codewalker) | The egui desktop app |

`data/` holds files the crates load at run time: key tables, known names and shader parameter tables.

## Contributing

Bug reports, fixes and new features are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) to get started, and
follow the [Code of Conduct](CODE_OF_CONDUCT.md). To report a security problem, see [SECURITY.md](SECURITY.md).

## Credits

codewalker-rs would not exist without **[CodeWalker](https://github.com/dexyfex/CodeWalker)** by dexyfex and its
contributors. Nearly all of its knowledge of GTA V's file formats, and much of its design, comes from their work.
If you find this project useful, please support the original.

Third-party notices are listed in [NOTICE.md](NOTICE.md).

## Disclaimer

codewalker-rs is an unofficial fan project. It is not affiliated with, endorsed by or sponsored by Rockstar Games
or Take-Two Interactive. Grand Theft Auto and GTA V are trademarks of Take-Two Interactive Software, Inc. You need
your own legal copy of the game to use this software. Follow the game's terms of service when you make and share
mods.

## License

The code in this repository is released under the [MIT License](LICENSE). See [NOTICE.md](NOTICE.md) for the
parts that come from other projects.
