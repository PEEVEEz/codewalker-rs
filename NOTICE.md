# Third-party notices

codewalker-rs is released under the [MIT License](LICENSE). It builds on the work of other projects, which are
listed here with their own terms.

## CodeWalker

- Project: <https://github.com/dexyfex/CodeWalker>
- Copyright (c) 2017-2019 dexyfex, and the CodeWalker contributors

codewalker-rs is a Rust port of CodeWalker. Its file format readers and writers, the world view, the editing tools
and many of the shaders follow CodeWalker's C# and HLSL source, and source files often name the CodeWalker file they
port. CodeWalker's repository does not carry an open-source license; its `Readme_Src.txt` states that the source is
released for educational purposes. All credit for that work belongs to dexyfex and the CodeWalker contributors.

These files in `data/` come from CodeWalker, or are generated from its source:

| File | Source in CodeWalker | Contents |
|---|---|---|
| `magic.dat` | `CodeWalker.Core/Resources/magic.dat` | Encrypted key tables. They can only be unlocked with a key found in the user's own game executable |
| `strings.txt` | `CodeWalker.Core/strings.txt` | Known names, used to turn JOAAT hashes back into names |
| `metanames.txt` | `CodeWalker.Core/GameFiles/MetaTypes/MetaNames.cs` | Known Meta / PSO field and type names |
| `ShadersGen9Conversion.xml` | `CodeWalker.Core/ShadersGen9Conversion.xml` | Shader parameter mapping between the Legacy and Enhanced (Gen9) editions |
| `gen9_shader_params.txt` | `CodeWalker.Core/ShadersGen9Conversion.xml` | A compact table generated from the XML above |

If you are a rights holder and have a concern about any of this, please open an issue or contact the maintainer.

## DDSIO

`crates/cw-resource/src/dds.rs` ports the DDS header and pitch code of CodeWalker's `DDSIO.cs`, which carries this
notice:

```text
Copyright(c) 2015 Neodymium

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

Block-compressed textures (BC1 to BC7) are decoded with the
[`texture2ddecoder`](https://crates.io/crates/texture2ddecoder) crate, not with the MonoGame code found in `DDSIO.cs`.

## FBX import

The FBX reader in `crates/codewalker/src/tools/import_fbx.rs` is a separate, smaller implementation written for
this project. It contains no code from [FbxWriter](https://github.com/hamish-milne/FbxWriter) (GPL), which CodeWalker
uses for its own FBX support.

## Phosphor Icons

The world view toolbar uses the [Phosphor](https://phosphoricons.com) icon font (MIT License, Copyright (c) Phosphor
Icons), embedded through the [`egui-phosphor`](https://crates.io/crates/egui-phosphor) crate. The toolbar follows the
layout of CodeWalker's, but no icons are taken from CodeWalker.

## Rust dependencies

codewalker-rs depends on many crates from [crates.io](https://crates.io), each under its own license, mostly MIT
and/or Apache-2.0. `Cargo.lock` lists them all; run `cargo tree` to see them, or
[`cargo about`](https://github.com/EmbarkStudios/cargo-about) to generate a full license report.

## Trademarks

Grand Theft Auto and GTA V are trademarks of Take-Two Interactive Software, Inc. codewalker-rs is not affiliated
with, endorsed by or sponsored by Rockstar Games or Take-Two Interactive. No game files are included in this
repository. The screenshots in `assets/screenshots` show game content as displayed by the app, to illustrate
what it does; that content belongs to its owners.
