<div align="center">

# codewalker-rs

**A Rust port of [CodeWalker](https://github.com/dexyfex/CodeWalker): a file explorer, model viewer, world viewer and map editor for GTA V.**

[![CI](https://github.com/PEEVEEz/codewalker-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/PEEVEEz/codewalker-rs/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.95+](https://img.shields.io/badge/rust-1.95%2B-orange.svg)](https://www.rust-lang.org)
![Platform: Windows](https://img.shields.io/badge/platform-Windows-lightgrey.svg)

[Features](#features) · [Getting started](#getting-started) · [Command line](#command-line) · [Workspace](#workspace) · [Contributing](#contributing) · [Credits](#credits)

</div>

---

codewalker-rs reads, renders and edits the files of Grand Theft Auto V (Legacy and Enhanced editions).
It follows CodeWalker closely: the same file formats, the same world view controls, and `.cwproj` projects that
both tools can open. The desktop app uses [egui](https://github.com/emilk/egui) and
[wgpu](https://wgpu.rs) instead of WinForms and DirectX 11, and every format is also available as a library
crate and through a command-line tool.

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
- Audio player and Audio Explorer.
- Viewers for REL, FXC, YPT, YLD, MRF, GTXD, distant lights and records, plus binary search and extract tools.

### File formats

| Area | Formats |
|---|---|
| Archives | RPF7 read and write (add, replace, rename, delete, defragment, new archives), AES and NG decryption, NG re-encryption, nested archives |
| Resources | YTD, YDR, YDD, YFT, YBN, YND, YNV: read, write and XML export / import, in both Legacy and Gen9 (Enhanced) layouts. YCD, YED, YFD. FBX import to YDR |
| Metadata | Meta, PSO and RBF: read, write and XML import / export. Typed YMAP and YTYP read and save |
| Audio | AWC (PCM / ADPCM, WAV export), REL read and write |
| Other | FXC, YPT, YLD, MRF, GTXD, YVR / YWR, CUT, GXT2, peds / vehicles / carcols meta, timecycle, weather, clouds, water, distant lights, train tracks, pop zones, scenarios, cache files, heightmaps, watermaps, DLC setup files |

## Getting started

### Requirements

- A legal PC copy of GTA V (Legacy or Enhanced). codewalker-rs ships no game files.
- Windows 10 or 11 with a GPU that supports Direct3D 12 or Vulkan.
- To build from source: [Rust](https://rustup.rs) 1.95 or newer (the workspace uses edition 2024).

### Download

Get the latest Windows build from the [Releases](https://github.com/PEEVEEz/codewalker-rs/releases/latest) page.
Unzip it anywhere and run `codewalker.exe`. The zip also contains `cw.exe`, the command-line tool.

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
