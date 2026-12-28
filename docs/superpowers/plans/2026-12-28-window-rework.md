# Window rework: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make the window easy to use with dozens of videos: a clear next step, videos grouped by what they need, and progress for the whole batch.

**Architecture:** Only the program with the window changes; the library (`src/lib.rs` and its modules) stays as it is, apart from the words of one message. `src/main.rs` keeps the window and the batch, `src/row.rs` takes over one video (its jobs, group and drawing), and `src/look.rs` holds fonts, colours, icons and shared buttons.

**Tech stack:** Rust, `eframe`/`egui` 0.38.1. No new dependencies.

**Spec:** `docs/superpowers/specs/2026-12-28-window-rework-design.md`

## Global constraints

- All "Rules that must hold" in `AGENTS.md`. The calls to `check`, `repair`, `salvage` and `Clip::open` keep their arguments.
- Plain language in the window. "Looks fine" always says it was a quick check.
- Status is never shown by colour alone: icon and words too.
- Text contrast at least 4.5:1 in light and dark. Click targets at least 32 points high.
- No commits unless the user asks.

## Decisions

- **Font:** Segoe UI and Segoe UI Semibold, read from the Windows fonts folder at start. If one is missing, egui's own font is used.
- **Icons:** Segoe Fluent Icons, which comes with Windows 11. The app only runs on Windows 11, so there is no fallback.
- **Colour:** neutral greys and one blue for the main button, focus and drop area. Green, amber and red only for status icons and errors.
- **"Working"** doesn't include opening a healthy video. That is quick, and the row would jump away and back.
- **One notice per file type:** the chosen video is opened for the first row that needs one, and given to the others of that type that need one, also those checked later. A video in which nothing was found with the last one counts as needing one again.
- **The batch is counted apart from the list**, because rows can be removed or changed while the count has to stay right.
- **`DESIGN.md`**, which impeccable would also write, is left out. The spec and `src/look.rs` cover it.

## Review focus

- A repair fails because the folder is on the lost-from drive: the row is under "Needs you" with the full message showing, and can be repaired again after choosing another folder (task 1).
- A repair finishes but finds no footage: not shown as a success (task 1).
- Cancelling part of a batch: progress still reaches the end and the summary counts only what was saved (task 2).
- A very long file name, and the smallest window size (560 × 360): the name is shortened, and result, action and remove button stay in place (task 3).
- Results moving a row to another group while the user is tabbing: focus stays on the same row, because its id depends only on its path (task 3).

## Task 1: groups

**Files:** create `src/row.rs` (move `Row`, `Job`, `Task`, `Done`, `show_outcome` and their helpers out of `src/main.rs`); modify `src/main.rs`.

**Produces:**

```rust
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Group { NeedsYou, Working, Ready, Done }   // in the order shown
impl Group { pub const ALL: [Group; 4]; pub fn title(self) -> &'static str }
fn group_of(task: Option<&Task>, state: Option<&State>, has_clip: bool,
            result: Option<&Result<Outcome, String>>) -> Group
impl Row { pub fn group(&self) -> Group }
```

- [x] Use `#![cfg_attr(not(test), windows_subsystem = "windows")]`, so tests of this program can print.
- [x] Move the code without changing it. `cargo build` passes.
- [x] Unit tests in `src/row.rs`, one assertion for each line:

| Task | State | Healthy video | Result | Group |
|---|---|---|---|---|
| `Check` or `Repair` | any | any | any | `Working` |
| `OpenClip` | `NeedsClip` | no | none | `NeedsYou` |
| none | `NeedsClip` | no | none | `NeedsYou` |
| none | `NeedsClip` | yes | none | `Ready` |
| none | `Repairable` | no | none | `Ready` |
| none | `Repairable` | no | `Err` | `NeedsYou` |
| none | none | no | `Err` | `NeedsYou` |
| none | `NeedsClip` | yes | `Ok`, nothing saved, no notes | `NeedsYou` |
| none | `NeedsClip` | yes | `Ok`, one saved | `Done` |
| none | `Fine` | no | `Ok`, nothing saved | `Done` |
| none | `Fine` or `NothingToSave` | no | none | `Done` |

- [x] See them fail, implement, see them pass: `cargo test --bin reelmend`.

## Task 2: the batch

**Files:** modify `src/main.rs`, `src/row.rs`.

**Produces:**

```rust
struct Batch { total: usize, saved: usize, undamaged: usize, folders: BTreeSet<PathBuf> }
fn record(&mut self, row: &Row)                            // after a repair ran to its end
fn progress(&self, rows: &[Row]) -> Option<(usize, f32)>   // finished and share, None when idle
fn summary(&self) -> Option<String>
fn folder(&self) -> Option<&Path>                          // None if there are several
```

`share` is (finished + the shares of running repairs) / total. Queuing the first repair after a batch has ended starts a new count. "Check fully" also counts as a repair.

- [x] Tests: no repairs gives `None`; of four rows with one saved, one cancelled and two waiting, 2 are finished and the share is 0.5, also after the finished one is removed; `folder` is the folder for two files saved together, and `None` for two folders or nothing saved.
- [x] See them fail, implement, see them pass.

## Task 3: the look and the window

**Files:** create `src/look.rs`; modify `src/main.rs`, `src/row.rs`.

**Consumes:** `Row::group`, `Group::ALL`, `Group::title`, `Batch`.

**Produces:** `look::apply(ctx: &egui::Context)`, `look::Icon`, `look::primary_button`, `look::icon_button(ui, icon, name)`, whose `name` is also what a screen reader says.

- [x] `look.rs`: fonts, light and dark colours, spacing, focus outline, icons, buttons. A test checks every text and background pair for 4.5:1 in both themes.
- [x] Empty window: drop area with "Add videos". While files are dragged over the window, a blue outline and "Drop to add" show, with or without videos in it.
- [x] Top bar: how many videos, how many are still being checked, "Add videos", Ctrl+O. Next to the "Done" title: "Remove finished", which takes that group off the list and touches no files.
- [x] One notice per file type: "3 MP4 videos need a healthy one from the same phone.", with "Choose healthy video". It says why: the part that says how to play them is lost.
- [x] Groups with title and count. Each row: icon, shortened name (full path on hover), short result, one action, remove. Actions: "Check fully", "Show in folder", "Cancel", or none.
- [x] A row opens to show saved files, cuts, notes, the healthy video and rotation. Errors always show in full, without opening it. A finished repair that left something out says so in the short result, such as "Saved 3:12, 2 parts cut out".
- [x] Bottom bar: "Save to", "Lost from" (disabled during repairs, as now), "Originals are never changed." and the main button. During repairs: "Repairing 3 of 8", progress and "Cancel all". Afterwards: "Saved 7 of 8 videos" and "Open folder".
- [x] Change the message in `keep_off` in `src/repair.rs`, which points to "at the top, next to "Save repaired videos"", to point to "Save to" at the bottom. This is the only change to the library, and only to its words.

## Task 4: prove it and finish

**Files:** create `PRODUCT.md`; modify `AGENTS.md`, `docs/superpowers/specs/2026-12-27-video-repair-design.md`.

- [x] Drive the real app through Windows' accessibility tools with sample copies in the scratch folder, and look at screenshots of: empty, mixed groups, repairing, finished, an error, 40 videos, the smallest size, and light and dark. The same run proves that every button has a name and works without a mouse.
- [x] Compare the samples' checksums before and after.
- [x] Update the window section and sketch in the design document and the file table in `AGENTS.md`. Write `PRODUCT.md` from what the design documents already say.
- [x] Run at the same time where they don't wait on each other: all tests, `cargo clippy --all-targets` (no new warnings), `cargo fmt --check`.
- [x] One fresh review by `impeccable-finish-reviewer` with the screenshots, the spec and this plan. Fix what matters and look again.
