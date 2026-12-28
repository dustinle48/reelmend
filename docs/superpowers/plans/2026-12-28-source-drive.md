# Source drive option: implementation plan

**Goal:** Let the user say which drive the videos were lost from, and never save repaired copies there.

**Architecture:** A new `src/drive.rs` lists drives and says whether a folder is on one. `repair` and `salvage` take the chosen drive and refuse before doing any work. The window offers the choice and shows the refusal.

**Tech stack:** Rust, `windows` 0.101 (already used by the tests, now also by the app).

**Spec:** `docs/superpowers/specs/2026-12-28-source-drive-design.md`

## Global constraints

- Only check which drive it is; never read its contents.
- The choice is not stored between sessions.
- Plain language in the window. Nothing there mentions searching.
- No commits unless the user asks.

## Decisions

- A drive is identified by Windows' volume id (`\\?\Volume{…}\`), not its letter. Links and `subst` letters then resolve to the real drive, and a letter given to another drive doesn't match by mistake.
- Only drives with a volume id are listed. That leaves out network drives and `subst` letters.
- A drive Windows can't make sense of is still listed, because a damaged card is a likely source. An empty card reader isn't.

## Review focus

- Folder reached through another letter or a link: still refused (task 1, checked by hand with `subst`).
- No save folder chosen and the original is on the source drive: refused (task 2).
- Drive chosen while a repair is already running: the choice is disabled until it ends (task 3).
- Save folder that no longer exists: the usual "isn't there any more" message (task 1).
- Network save folder: allowed (task 1, checked by hand).

## Task 1: know the drives

**Files:** create `src/drive.rs`, `tests/drive.rs`; modify `src/lib.rs`, `Cargo.toml`.

**Produces:** `Drive` (`Clone, Debug, PartialEq`), `Drive::list() -> Vec<Drive>`, `Drive::name(&self) -> String` (`E: (SD card)`, or `E:` without a label), `Drive::holds(&self, folder: &Path) -> io::Result<bool>`.

- [x] Tests: exactly one listed drive holds the project folder, and its name starts with the project's drive letter; a missing folder gives `NotFound`.
- [x] See them fail, implement, see them pass.

## Task 2: refuse to save there

**Files:** modify `src/repair.rs`, `tests/repair.rs`.

**Produces:** `repair(path, folder, lost_from: Option<&Drive>, progress)` and `salvage(path, clip, turns, folder, lost_from: Option<&Drive>, progress)`. A refusal is an `io::Error` of kind `Other` whose text is the message for the user.

- [x] Test: with the project's own drive as `lost_from`, both functions fail with kind `Other` and the folder still holds only the broken file.
- [x] See it fail, implement, see it pass.

## Task 3: the window

**Files:** modify `src/main.rs`, `AGENTS.md`, `docs/superpowers/specs/2026-12-27-video-repair-design.md`.

- [x] Add the "Videos were lost from:" line under the save folder, with Choose…, the drive's name and Clear. Disable it while a repair is running.
- [x] Pass the drive to both functions and show a refusal's own text.
- [x] Update the design document's window sketch and saving rules, and the rules and file table in `AGENTS.md`.
- [x] Run all tests, clippy and fmt, then look at the running app.
