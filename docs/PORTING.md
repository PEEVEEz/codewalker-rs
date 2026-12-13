# Porting guide (CodeWalker C# → codewalker-rs)

Reference source (read-only, MIT): `C:/Users/peev3/AppData/Local/Temp/claude/s/378453255306/scratchpad/ref/cw/`
(main library: `CodeWalker.Core/GameFiles/...`).

The goal is a faithful, idiomatic Rust port of CodeWalker's file format code. The C# is the spec:
field order, sizes, offsets, flags and version checks must match exactly. Where C# does `reader.Position += 4`
we `c.skip(4)`.

## Workspace

```
crates/cw-core      hashing (joaat), JenkIndex, DataReader/DataWriter, RawResource, Error/Result
crates/cw-crypto    AES / NG decryption, key extraction from gta5.exe
crates/cw-rpf       RPF7 archives, entries, extraction, RSC7 resource headers, game folder manager
crates/cw-resource  resource reader + textures, drawables, frags, bounds, DDS
crates/cw-meta      Meta / PSO / RBF, XML export, YMAP / YTYP
crates/cw-formats   YND, YNV, GXT2, cache files, heightmaps, ...
crates/cw-world     game file cache, archetype lookup, map streaming
crates/cw-render    wgpu renderer
crates/cw-cli       command-line tool
crates/codewalker   egui desktop app
data/               metanames.txt ("<hash> <name>" per line), strings.txt (names to pre-hash)
```

## Rules

1. **Only edit the files you own** (listed in your task). Do not edit the root `Cargo.toml`, other crates, or
   other agents' modules. Several agents work at the same time in this workspace.
2. Add dependencies to **your crate's** `Cargo.toml` (`cargo add -p <crate> <dep>`). Prefer workspace deps
   already declared in the root (`thiserror`, `glam`, `bytemuck`, `log`, `rayon`, `flate2`, `parking_lot`) via
   `<dep>.workspace = true`.
3. **Keep your code compiling** after every step: others build the same crate. Build only your crate:
   `cargo build -p <crate>` / `cargo test -p <crate>`. If the build waits on a file lock, that is another agent
   building; just wait.
4. Do not commit to git.
5. Errors: use `cw_core::{Error, Result}` and `cw_core::error::ResultExt` (`.context("...")`). Never `unwrap()`
   on data from files. No panics on malformed input; return errors.
6. Reading resources: implement `cw_resource::ResRead` for each block. Read fields in exactly the C# order from the
   cursor (`c.u32()?`, `c.u64()?`, `c.vec4()?`, `c.read::<T>()?`, `c.skip(n)`). Follow pointers with
   `c.r.read_at::<T>(ptr)?` (Option), `c.r.read_array::<T>(ptr, n)`, `c.r.read_pointer_array::<T>(ptr, n)`,
   `c.r.string_at(ptr)`, `c.r.u16s(ptr, n)` etc. List headers: `cw_resource::ListHeader` (`.items`, `.pointers`,
   `.u32s` ...). `pgDictionary` header: `cw_resource::PgDictionaryHeader`.
   Resource version: `c.version()`. A whole resource: `ResourceReader::new(&raw_resource).root()`.
7. Keep raw/unknown fields as public struct fields (named like `unknown_14h`) so data is not lost and could be written
   back later. Use `glam` types (`Vec3`, `Vec4`, `Mat4`, `Quat`), `cw_core::MetaHash` for name hashes.
8. Skip the C# UI glue: `TypeConverter`, `ToString()` overrides for property grids, WinForms code.
   Writing/building resources and XML import are **out of scope** unless your task says otherwise.
   XML *export* is in scope where the task says so.
9. Gen9 (GTA V Enhanced) differences (`IsGen9` branches in C#): port them where cheap; otherwise leave a
   `// TODO(gen9)` and handle legacy only.
10. Tests: there is no game data on this machine yet. Write unit tests with small synthetic buffers built with
    `cw_core::DataWriter` (see `cw-resource/src/base.rs` tests and `cw_resource::test_resource`). Test real logic:
    parsing, flag decoding, decompression, decoding.
11. Public API: doc comment on every public type and function. Name things in Rust style
    (`TextureDictionary::from_resource`, `Drawable::models`), keeping C# names recognisable.
12. Clippy-clean (`cargo clippy -p <crate>`), `cargo fmt` on your files.
13. When finished, reply with: the files you wrote, the public API (main types and functions, one line each),
    what was ported, what was skipped, and test results.
