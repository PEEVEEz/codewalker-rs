# codewalker-rs

A Rust reimplementation of [CodeWalker](https://github.com/dexyfex/CodeWalker), the GTA V file explorer,
model viewer and world viewer.

> Status: work in progress. File format support is ported from CodeWalker's C# source; the desktop app
> uses egui + wgpu instead of WinForms + DirectX 11.

## Features

- **Archives**: RPF7 reading and writing (add, replace, rename, delete, defragment, new archives) with
  AES / NG decryption and NG re-encryption, nested archives.
- **Resources**: read, write and XML export/import for textures (YTD), drawables (YDR / YDD),
  fragments (YFT), collision bounds (YBN), paths (YND) and navmeshes (YNV), in both legacy and Gen9
  (Enhanced) layouts. Clip / expression / filter dictionaries (YCD / YED / YFD). FBX import to YDR.
- **Metadata**: Meta, PSO and RBF read, write and XML import/export; typed YMAP / YTYP read and save.
- **Other formats**: AWC audio (PCM / ADPCM, WAV export), REL audio data (read and write), FXC shaders,
  YPT particles, YLD cloth, MRF move networks, GTXD, YVR / YWR records, cutscenes (CUT), peds /
  vehicles / carcols meta, timecycle and weather, clouds, water, distant lights, train tracks, pop zones,
  scenarios (read and write), GXT2, cache files, heightmaps / watermaps, DLC setup files.
- **World view**: CodeWalker's side panel (View / Markers / Selection / Options tabs) and toolbar with the
  same controls, camera and key bindings (WASD / R / F, Shift / Ctrl speed, drag to look, wheel zoom,
  perspective / orthographic / 2D map modes, controller support, ped / first-person mode), World, Ymap
  and Model view modes, markers, World Search / Info / Statistics windows. Rendering: timecycle /
  weather sky, sun, moon and cloud hats, cascaded shadows, HDR with eye adaptation and bloom, deferred
  LOD lights and drawable lights, distant lights, CodeWalker's water shader, grass, tree LOD
  billboards, terrain and tint materials, HD texture dictionaries, CodeWalker's render modes.
  18 selection modes with a move / rotate / scale gizmo and grid / ground snapping, overlays
  (collision with layer filters, paths, navmesh, trains, scenarios, pop zones, car generators,
  occluders, MLO rooms and portals, water quads, heightmap, watermap, audio zones, skeletons).
- **Project window**: CodeWalker-compatible `.cwproj` projects for editing ymaps, ytyps, paths, navmeshes,
  train tracks, collision, scenarios and audio, with undo / redo, Menyoo XML import, a manifest
  generator, and the LOD light and navmesh generators.
- **Viewers**: RPF explorer with edit mode, icon / list / details views, texture viewer, model viewer with
  GPU skinning, animation playback, material and light editors and save, Peds window with animation,
  Vehicles window with colours and liveries, Cutscene window, audio player, Audio Explorer, REL / FXC /
  YPT / YLD / MRF / GTXD / distant lights / record viewers, binary search and extract tools.
- **CLI** (`cw-cli`): list, search, extract, convert and verify files from the command line.
- **MCP server** (`cw-mcp`): lets AI assistants (Claude, Cursor, ...) search and inspect the game files:
  files, models, textures (as images), archetypes, map placements, hashes and game text.

## Building

Requires Rust 1.85+ (edition 2024); `cw-mcp` needs 1.88+.

```powershell
cargo build --release
```

Run the desktop app:

```powershell
cargo run --release -p codewalker
```

Run the CLI:

```powershell
cargo run --release -p cw-cli -- --help
```

### CLI examples

```powershell
cargo run --release -p cw-cli -- --game "C:\Program Files\Epic Games\GTAV" keys
```

```powershell
cargo run --release -p cw-cli -- --game "C:\Program Files\Epic Games\GTAV" find "*adder*"
```

```powershell
cargo run --release -p cw-cli -- --game "C:\Program Files\Epic Games\GTAV" verify
```

Other commands: `ls`, `extract`, `info`, `tex` (DDS/PNG), `model` (glTF/OBJ), `xml`, `text`, `hash`, `unhash`.
`verify` parses every resource in the game and reports failures per file type.

## MCP server

`cw-mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio. It opens the
game once and keeps it loaded, so an AI assistant can search and inspect files quickly. It never changes game
files; `export_xml` only writes into the folder it is given.

```powershell
cargo build --release -p cw-mcp
```

Claude Code:

```powershell
claude mcp add codewalker -- "C:\path\to\codewalker-rs\target\release\cw-mcp.exe" --game "C:\Program Files\Epic Games\GTAV"
```

Claude Desktop / Cursor (`claude_desktop_config.json` / `.cursor/mcp.json`):

```json
{
  "mcpServers": {
    "codewalker": {
      "command": "C:\\path\\to\\codewalker-rs\\target\\release\\cw-mcp.exe",
      "args": ["--game", "C:\\Program Files\\Epic Games\\GTAV", "--index"]
    }
  }
}
```

Options: `--gen9` (Enhanced), `--dlc <pack>` / `--no-dlc`, `--mods`, `--index` (build the map placement index
at startup), `--lazy` (open the game on the first call), `-v` (log to stderr).

| Tool | What it does |
|---|---|
| `game_status` | Load state, archive / entry / archetype counts, DLC level |
| `find_files` | Glob / substring search over every archive path, filter by extension, paged |
| `list_dir` | Browse a directory or nested archive |
| `file_info` | Summary of a model, texture dictionary, collision, archive, ... |
| `meta_to_xml` | ymap / ytyp / ymt / meta / PSO / RBF to XML, in parts |
| `export_xml` | YDR / YDD / YFT / YTD / YBN to CodeWalker XML + DDS textures (Sollumz-ready), with extra YTDs |
| `list_textures` | Textures of a YTD or embedded in a YDR / YDD / YFT |
| `preview_texture` | A texture as a (downscaled) PNG image the assistant can look at |
| `find_texture` | Which YTD holds a texture, following HD and parent dictionaries |
| `search_archetypes` | Archetypes by name substring, with ytyp, txd, size, LOD distance |
| `archetype_info` | One archetype in full, including interior rooms / portals / entity sets |
| `find_placements` | Every placement of an archetype in the map (and in interiors): position, heading, ymap |
| `entities_near` | Entities around a world position, nearest first |
| `hash` / `unhash` | joaat both ways (hex, unsigned, signed) |
| `gxt_lookup` | In-game text by GXT label |

Paths can be full archive paths (`x64c.rpf\levels\gta5\...\prop_atm_01.ydr`), bare file names
(`prop_atm_01.ydr`, resolved the way the game would, DLC overrides included) or files on disk. The first
`find_placements` / `entities_near` call parses every active ymap (unless started with `--index`).

## Game keys

GTA V archives are encrypted. Like CodeWalker, codewalker-rs finds the AES key inside your own copy of the
game executable (`gta5.exe`, or `gta5_enhanced.exe` for the Enhanced edition), then uses it to unlock the
remaining key tables bundled in `data/magic.dat` (taken from CodeWalker). No usable key is distributed without the
game. The keys are cached after the first scan.

## Workspace

| Crate | Purpose |
|---|---|
| `cw-core` | joaat hashing, hash → name index, binary reader / writer |
| `cw-crypto` | AES / NG crypto, key extraction |
| `cw-rpf` | RPF7 archives and game folder scanning |
| `cw-resource` | RSC7 resources: textures, drawables, fragments, bounds, DDS |
| `cw-meta` | Meta / PSO / RBF, XML export, YMAP / YTYP |
| `cw-formats` | YND, YNV, GXT2, cache files, heightmaps, DLC files |
| `cw-world` | game file cache, archetypes, map streaming |
| `cw-render` | wgpu renderer |
| `cw-cli` | command-line tool |
| `cw-mcp` | MCP server for AI assistants |
| `codewalker` | egui desktop app |

## Credits

CodeWalker by dexyfex and contributors (MIT). This project ports its file format knowledge to Rust.
GTA V is a trademark of Rockstar Games; this project is not affiliated with Rockstar Games.

## License

MIT
