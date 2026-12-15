# Contributing to codewalker-rs

Thanks for helping out. Bug reports, fixes, new format support, rendering work and documentation are all welcome.
This guide explains how to set up the project and what a good pull request looks like.

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Ways to help

- **Report a bug.** Open an [issue](https://github.com/PEEVEEz/codewalker-rs/issues/new/choose) with the steps to
  reproduce it, the game edition (Legacy or Enhanced), and the file or location involved.
- **Close a gap with CodeWalker.** If something works in CodeWalker but not here, or works differently, that is a bug.
  Say which CodeWalker feature or source file it concerns.
- **Fix something.** Issues labelled `good first issue` are a good place to start. For a larger change, open an issue
  first so we can agree on the approach before you spend time on it.

## Setting up

You need:

- [Rust](https://rustup.rs) 1.95 or newer (`rustup update stable`).
- Windows 10 or 11. The desktop app uses some Windows APIs (for example, to drag files out of the explorer);
  the library crates are plain Rust.
- A PC copy of GTA V, to run the app and the tests that use real game files.

```sh
git clone https://github.com/PEEVEEz/codewalker-rs.git
cd codewalker-rs
cargo run --release -p codewalker     # desktop app
cargo run --release -p cw-cli -- --help   # command-line tool
```

The dev profile builds dependencies with full optimisation, so `cargo run -p codewalker` without `--release` is
still usable while you work.

## Before you open a pull request

Run these from the repository root. CI runs the same checks and must pass before a pull request is merged.

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI pins its Rust version (see `.github/workflows/ci.yml`), because each Rust release adds new clippy lints. If
CI reports a lint you don't see locally, run clippy with the same version, for example
`rustup toolchain install 1.100` and then `cargo +1.100 clippy --workspace --all-targets -- -D warnings`.

### Tests with game files

Some tests read real game files. They are marked `#[ignore]` and only run when you ask for them, with `GTA_FOLDER`
set to your game folder:

```powershell
$env:GTA_FOLDER = "C:\Program Files\Epic Games\GTAV"
cargo test --release -p cw-formats -- --ignored
```

If you change a file format reader or writer, run its real-data tests, or `cw verify --types <ext>`, and say in
the pull request which game edition you tested on. Writers should round-trip: reading a file and writing it back
should produce the same data.

## Guidelines

### Follow CodeWalker

codewalker-rs is a port, so CodeWalker's behaviour is the reference. When you port something:

- Match CodeWalker's results: the same parsed values, the same XML output, the same files written.
- Name the CodeWalker source you ported in the module or function doc comment, for example
  ``//! DDS export and import (port of `DDSIO.cs`).``
- Keep CodeWalker's names for types, fields and UI labels where you can, so the two code bases are easy to compare.
- Where you deliberately do something differently, say why in a comment.

### Code style

- `cargo fmt` formats the code. There is no other style configuration.
- Fix clippy warnings instead of silencing them. If an `#[allow]` is really needed, add a comment saying why.
- Return errors (`cw_core::Result`) instead of panicking on bad input. Game files and user files can be malformed,
  and a bad file must never crash the app.
- Keep `unsafe` to a minimum, and explain why each block is sound.
- Add tests for new parsing and writing code. Small synthetic inputs are best; never commit game files.
- Long work such as loading, scanning or exporting belongs on a worker thread, not the UI thread.

### Commits and pull requests

- Keep each pull request to one topic. Smaller pull requests are reviewed faster.
- Write commit messages in the imperative, with a short first line that says what changed, for example
  `Add YVR XML export` or `Fix BC5 normal maps in the texture viewer`.
- In the pull request, describe what changed, why, and how you tested it. Screenshots help for UI and rendering
  changes.
- Update `README.md` when you add a user-visible feature or a CLI command.

## What must never be committed

- Game files of any kind: archives, extracted resources, textures, models, audio, or XML dumps of them.
- Decrypted keys, key caches (`keys.bin`) or anything else taken from the game executable.
- Code or assets copied from projects whose license does not allow it. If you port code from somewhere other than
  CodeWalker, say where it came from in the pull request so it can be added to [NOTICE.md](NOTICE.md).

## License

By contributing, you agree that your contributions are released under the [MIT License](LICENSE), the same license
as the rest of the project.
