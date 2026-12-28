# Reelmend: design

Status: first version built on 2026-12-28 and tested on clips damaged on purpose. Not yet tried on real files from either phone, or compared with untrunc.

Items marked **(my call)** were proposed by Claude, not asked for. Change any of them.

## Why

The user undeletes videos with recovery tools such as [reclaim](https://github.com/sudo-py-dev/reclaim). Some of them won't play. This app turns a broken file into one that plays, containing all the real footage that is still in it. It is for the user's own use only.

Most of the videos were recorded by an old Nokia Windows Phone and an iPhone 7.

## Goals

- Drop in one or more broken videos, see in plain words what is wrong with each, and save repaired copies.
- Save as much real footage as the broken file holds.
- Say honestly how much was saved and what is missing.

## Not in this version

- **Deep mode:** searching the drive, or an image of it, for missing pieces. It is the next project, with its own design. This version only leaves room for it (see "Room for deep mode").
- Other formats (MKV, AVI, 3GP) and other cameras. They may happen to work, but nothing is tested for them.
- Undeleting files, previewing video, editing, converting.
- Installer, updates, translations, macOS or Linux builds **(my call)**.

## What would make it a failure

- It changes, moves or overwrites an original or any other existing file.
- It reports success on a file that doesn't play, or includes another file's footage as if it belonged.
- It re-encodes footage and lowers its quality.

## Approaches considered

| | Trade-off |
|---|---|
| **1. New Rust engine (picked by the user)** | Handles footage mixed with foreign data, gives an exact report, and deep mode can reuse it. Most work. |
| 2. Rust window running FFmpeg and untrunc | Quickest, and rebuilds lost indexes already. Weak on mixed-up footage, little to reuse. |
| 3. Port untrunc to Rust, checked with rust-anything | Uses the reference repo most directly. Mainly fixes lost indexes, and relies on FFmpeg internals. |

The user picked 1 because it handles the damage undeleting is most likely to cause. [untrunc](https://github.com/anthwlock/untrunc) is used only to compare results, never as part of the app. No untrunc code is copied. rust-anything is not used: it checks that a rewrite matches its original, and this is not a rewrite.

## What breaks these files

From reading reclaim's source, not from testing real files:

- **By content.** reclaim keeps an MP4 found by content only if its top-level structure, including the index (`moov`), is valid. The footage itself (`mdat`) is not checked, so parts can belong to another file. MOV files are never found this way.
- **By drive record.** MP4 and MOV files keep their names. If the record of a fragmented file's pieces is gone, exFAT recovery assumes it was stored in one piece.

Assuming one piece has a consequence that matters here. If a file was stored as `A`, a gap, then `B`, the recovered copy is `A` + the gap's contents + the start of `B`. So:

- real footage after the foreign data is still there, but **later in the file than the index says**;
- the end of the file is cut off, and with it an index stored at the end.

## How it behaves

### Checking

Each dropped file is checked at once and gets one of these results:

| Result | Meaning |
|---|---|
| Looks fine | The quick check found no damage. It can miss some, so "Check fully" decodes everything. |
| Can be repaired | Index present, or found elsewhere in the file. Shows the length that can be saved. |
| Needs a healthy clip | Index lost or unusable. |
| Nothing to save | No real footage found. No file is written. |
| Can't be read | The file can't be opened. Says why. A file that isn't a video at all shows as "Needs a healthy clip", and then as having no footage. |

Checking is quick **(my call)**: it reads the structure of every frame but only test-decodes a sample, so the length it shows is an estimate ("about 3:12"). Repairing decodes everything, and its result shows the exact length.

### Deciding what is real footage

A frame counts as real only if both hold:

1. **Its structure fits:** the length-prefixed units inside it are valid and fill its size exactly.
2. **It decodes** without error, in sequence with the frames before it.

Sound frames are checked the same way with the AAC decoder.

### Repairing with an index

1. Check every frame where the index says it is.
2. When no later frame is good where the index says it is, search forward for the expected keyframes, using the frame sizes in the index. If one is found and it decodes together with the frames after it, carry on from the shifted position.
3. When a video frame can't be saved, drop everything up to the next keyframe, because the frames between depend on it. Cut the sound for the same stretch so picture and sound stay in sync.
   If the phone stores pictures in another order than they are shown, up to a few more right before a loss are dropped, because they would overlap with what follows.
4. When only sound is damaged, keep the video and leave that stretch silent **(my call)**.
5. Write a new file with a new index. Frames are copied byte for byte.

### Repairing without an index

1. Ask for a healthy clip from the same phone, recorded with the same settings. A chosen clip is also filled in for other waiting files of the same type (MP4 or MOV), since those usually come from the same phone.
2. Take the decoder settings, frame rate and track layout from it.
3. Scan the broken file for video and sound frames, skipping anything that isn't real footage.
4. Save each unbroken stretch as its own video, with its own index (the user's choice). A stretch ends wherever something had to be skipped or the next frame doesn't follow from the last. Without an index, footage from another video off the same phone looks just as real, so the app never joins stretches and leaves it to the user to judge which belong.
5. Fit the frame timing to the sound when a stretch has at least 5 seconds of it, because phones slow down the frame rate in the dark. Otherwise use the clip's frame rate.
6. Leave out stretches shorter than one second and say how many there were **(my call)**.
7. If footage doesn't decode with that clip's settings, say the clip doesn't match and ask for another.

Which way up a video was filmed is stored in the index, so it is lost too. The app uses the healthy clip's direction and offers a "Rotate" choice for these files **(my call)**.

### Saving

- The original is only ever opened for reading.
- The user chooses the folder for repaired videos. Until they do, copies go next to the original. The app remembers the folder **(my call)**.
- The user can say which drive the videos were lost from. Nothing is saved on that drive. See [the source drive design](2026-12-28-source-drive-design.md).
- Files are named `<name>_repaired.<same extension>`. Separate stretches add `_part1`, `_part2` and so on, in the order they appear in the broken file. If a name is taken, a number is added. Nothing is ever overwritten.
- A copy is written under a temporary name and renamed when complete. Cancelling or failing leaves no partial file **(my call)**.
- Date recorded and rotation are kept when the index has them. The iPhone's extra metadata track is dropped **(my call)**.

### The window

One window. Drag files in or use "Add videos". Checking and repairing run in the background with progress and Cancel.

```
┌ Reelmend ─────────────────────────────────────────────────┐
│ 12 videos                                  [+ Add videos] │
├───────────────────────────────────────────────────────────┤
│ 3 MP4 videos need a healthy one from the same phone       │
│                                    [Choose healthy video] │
│ Needs you 3                                               │
│ > ! WP_0007.mp4  Needs a healthy video                  × │
│ Ready 8                                                   │
│ > ● holiday.mp4  Can save about 3:12 of 4:50            × │
│ Done 1                                  [Remove finished] │
│ > ✓ beach.mp4    Looks fine (quick check)  [Check fully] × │
├───────────────────────────────────────────────────────────┤
│ Save to: [Next to originals]   Lost from: [Choose a drive]│
│ Your originals are never changed.       [Repair 8 videos] │
└───────────────────────────────────────────────────────────┘
```

Videos are grouped by what they need next. After a repair, the row says how much was saved and how many parts were cut out, and opens to show the details and links to the new files. When the index is lost, the total length isn't known, and the row says so. See [the window rework design](2026-12-28-window-rework-design.md) for the reasons.

## Constraints

- Written in Rust. Runs on Windows 11 as a single `.exe` with nothing else to install **(my call)**.
- Files can be several GB, so they are read in pieces, never loaded whole.
- Video: H.264 and HEVC (iPhone 7 records [either one](https://support.apple.com/en-us/116944)). Sound: AAC-LC. Containers: MP4 and MOV. The Windows Phone's format is assumed to be H.264 and AAC in MP4 until a real clip confirms it.
- Everything runs on the computer. Nothing is uploaded.

### Libraries **(my call)**

| Job | Library | Known limits |
|---|---|---|
| Read and write MP4/MOV structure | none, `src/container.rs` | |
| Test-decode H.264 | `rust_h264` 0.6, patched copy | Pure Rust, so no C++ compiler is needed. |
| Test-decode HEVC | `rust_h265` 0.5, patched copy | Pure Rust. |
| Test-decode sound | `symphonia` 0.6, patched AAC decoder | AAC-LC, up to two channels. Other sound is left out, and the app says so. |
| Window | `eframe` (egui) 0.38 | |

The copies are in `vendor`. The patches are a few lines each, marked "reelmend patch". Without them the video decoders hide damage inside a picture instead of reporting it, and the sound decoder doesn't say where a frame ends, which matters when the index is lost.

### Build setup

The project was started on a computer without Microsoft's C++ build tools, so it uses Rust's self-contained GNU toolchain (`rust-toolchain.toml`), Rust's own linker, and a small stand-in for one missing GNU tool (`tools/dlltool`). `setup.ps1` prepares a computer and says why. With the Microsoft tools installed, all three could go.

## Room for deep mode

The part that decides "is this real footage, and does it follow what came before?" must not know where the bytes came from. This version gives it a file; deep mode will give it a drive or image. Nothing else is built for deep mode now.

## Order of work

Steps 3 and 4 are done. Steps 1 and 2 wait for the user's files.

1. **Try the decoders on real clips from both phones.** This is the biggest risk. A decoder passes if it decodes the clips correctly and at least as fast as they play **(my call)**. If a Rust decoder can't do that, stop and agree on a fallback with the user; FFmpeg is the likely one.
2. **Check the user's real broken files** to see how many have lost their index.
3. Repair with an index and repair without one, run from tests. Whichever the real files need most comes first; with an index if there are none to check.
4. The window.

## How we know it works

**Needed from the user:** a few clips from each phone that still play, and some real broken files. The clips stay on this computer and are not committed.

- **Damaged on purpose:** copies of healthy clips with overwritten stretches, inserted foreign data (including another video from the same phone), cut-off ends and removed indexes. Because the original is known:
  - with an index, every undamaged stretch that starts at a keyframe is saved;
  - with an index, no foreign frame appears in the output;
  - without one, no saved part mixes frames from two videos;
  - saved frames are byte-identical to the original;
  - sound and picture are within 0.1 s of each other at the end **(my call)**.
- **Against untrunc:** on files without an index, the app saves at least as much real footage as untrunc given the same healthy clip. Shortfalls are reported to the user.
- **On real broken files:** the user confirms the results play in the Windows media player and look right.
- The original's checksum is unchanged after every test repair.

## Left to the builder

App icon, code structure, how shifted footage is searched for, how video and sound are told apart without an index, exact wording of messages, how many files are processed at once.
