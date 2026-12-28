# Reelmend

A Windows desktop app in Rust that repairs MP4 and MOV videos, mostly ones undeleted with a recovery tool.

The reasons behind the behaviour are in [the design document](docs/superpowers/specs/2026-12-27-video-repair-design.md). Read it before changing what the app does, and update it when you do.

## Rules that must hold

- Originals are only ever opened for reading.
- Never overwrite an existing file. All saving goes through `save` in `src/repair.rs`: it reserves a free name, writes to `.partial`, then renames.
- Never save on the drive the user says the videos were lost from. `repair` and `salvage` refuse before doing anything.
- Never re-encode. Saved pictures and sound are copied byte for byte; the only thing made up is silent sound.
- Never present another video's footage as part of this one. Without an index, stretches are saved as separate files and never joined.
- Say honestly what was lost. "Looks fine" comes from a quick check and must not claim more.
- Nothing is uploaded.
- Read files in pieces through `Reader`. They can be several GB.
- Text in the window is plain language, with no words like "moov", "NAL" or "codec".

## Commands

On a new computer, run the setup script first (see "Build setup"). Run these in the project folder; `rust-toolchain.toml` picks the toolchain.

```
powershell -ExecutionPolicy Bypass -File setup.ps1
cargo run --release              start the app (file paths can follow --)
cargo build --release            target/release/reelmend.exe
cargo test                       all tests
cargo test --test repair moved   repair tests with "moved" in the name
cargo clippy --all-targets
cargo fmt
```

Run all tests before calling a change done. Clippy still gives a few style warnings; don't add new ones.

## Build setup

The project builds without Microsoft's C++ build tools, which the usual `msvc` toolchain needs. It uses `stable-x86_64-pc-windows-gnu` with Rust's own linker and a small replacement for `dlltool`. `setup.ps1` explains why.

- `setup.ps1` installs the toolchain, builds `tools/dlltool` and writes `.cargo/config.toml`, which holds full paths and so isn't in git. It needs `rustup`. Run it again after moving or renaming the project folder. To change that config, edit the script.
- Libraries that compile C or C++ won't build. Choose pure Rust ones.
- `Cargo.lock` holds `futures-util` at 0.3.32, because 0.3.34 needed a package that wasn't published yet. If `cargo update` breaks the build, check that first.

## Code

| File | What it does |
|---|---|
| `src/main.rs` | The window, and the videos that are repaired together |
| `src/row.rs` | One video in the list: its jobs, its group and how it is drawn |
| `src/look.rs` | Fonts, colours, icons and shared buttons |
| `src/repair.rs` | What the window calls: `check`, `repair`, `salvage`, `Clip`, and saving |
| `src/indexed.rs` | Files that still have their index: checks each frame, finds footage that moved |
| `src/salvage.rs` | Files without an index: scans for footage, using settings from a healthy clip |
| `src/codec.rs` | Decides whether bytes are real footage, by structure and by decoding |
| `src/container.rs` | Reads and writes the MP4/MOV index |
| `src/source.rs` | Where bytes come from. Keep it separate: "deep mode" will read a whole drive through it |
| `src/drive.rs` | Lists the drives and says which one a folder is on |
| `src/progress.rs` | Progress and cancelling |

Words used in the code:

- **Index:** the `moov` box, which says where every frame is.
- **Group:** a keyframe and the frames that need it.
- **Shift:** how far footage has moved from where the index says it is.
- **Stretch:** frames that follow each other without a break.

### Patched libraries

`vendor` holds copies of `rust_h264`, `rust_h265` and `symphonia-codec-aac`. Search for "reelmend patch" to see the changes. They make the video decoders report damage they would otherwise hide, and make the sound decoder say where a frame ends. Keep patches small and marked like that, and carry them over when updating a copy. The rest of `vendor` is other people's code: don't reformat or tidy it.

## Tests

- `tests/common/mod.rs` makes clips with Windows' own encoders and plays results with its decoders, so the tests need Windows with H.264 and HEVC support. Clips are kept in `target/clips`; delete them after changing how they are made.
- `tests/frames.rs` checks that healthy frames pass and damaged ones don't.
- The rules behind the window (groups, progress, wording) have their tests in `src/main.rs`, `src/row.rs` and `src/look.rs`. How it looks isn't tested: start it and look, in light and dark.
- `tests/repair.rs` damages clips on purpose and compares each saved frame with the original. Add a case here for every repair bug, and see it fail before fixing it.

## Where things stand

- Tested only on generated clips. No real file from the target phones (an old Nokia Windows Phone and an iPhone 7) has been tried yet, and results haven't been compared with untrunc.
- untrunc is GPL. Compare results with it, but never copy its code.
- Searching a drive ("deep mode") is a separate project for later. Don't build parts of it now.
- The code is on GitHub at dustinle48/reelmend. Don't commit or push unless asked.

## Keep private things out of git

The repository is public.

- No Windows user names, full paths from someone's computer, work email addresses, or phone videos, not even in examples and tests. Search the staged changes for them before committing.
- Commit with the owner's GitHub no-reply address, the one in `git log`. The email in the global git settings may be a work address.
