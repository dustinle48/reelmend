# Window rework: design

Status: approved on 2026-12-28.

Items marked **(my call)** were proposed by Claude while writing this up. Change any of them.

## Why

The window works but is hard to use: every button looks the same, settings come before the videos, results have to be read one by one, and there is no overview. The user usually adds dozens of videos at once and wants the window to be ergonomic and easy to use.

## Goals

- The next step is always obvious.
- With dozens of videos, the ones waiting on the user are found without scrolling.
- One healthy video can be chosen for all videos that need one.
- Progress and results are visible for the whole batch, not only per video.

## Not in this version

- Any change to how videos are checked, repaired or saved.
- Previewing video, sorting, searching, more settings.

## What would make it a failure

- A safety rule gets weaker, or a message claims more than was checked.
- A video that failed or lost footage looks like a success.
- Something can only be done with a mouse, or is only shown by colour.

## Approaches

| | Trade-off |
|---|---|
| **1. Rework the one window, same toolkit (picked by the user)** | Everything stays in view and nothing about building the app changes. |
| 2. A step-by-step wizard | Clear for one video, slow for dozens in different states. |
| 3. Another toolkit | Closer to native Windows looks, but a rewrite, and the usual ones need the C++ tools this project avoids. |

## How it behaves

```
 12 videos                                    [+ Add videos]
 ┌─────────────────────────────────────────────────────────┐
 │ 3 MP4 videos need a healthy one from the same phone.    │
 │                                  [Choose healthy video] │
 └─────────────────────────────────────────────────────────┘
 Needs you (3)
 ▲  WP_0007.mp4    Needs a healthy video                   ×
 Ready (8)
 ●  holiday.mp4    Can save about 3:12 of 4:50             ×
 Done (1)
 ✓  beach.mp4      Looks fine (quick check)  [Check fully] ×
 ───────────────────────────────────────────────────────────
 Save to: Next to originals ▾        Lost from: Choose ▾
 Originals are never changed.            [ Repair 8 videos ]
```

- **Empty window:** one large drop area with "Add videos". Dragging files over the window lights it up, also when there are videos already.
- **Groups:** "Needs you", "Working", "Ready" and "Done", in that order. Empty groups are hidden. "Working" holds videos being checked or repaired **(my call)**.
  - Anything that failed goes under "Needs you", so it isn't missed. So does a repair that found no footage because the healthy video may not match **(my call)**.
- **Rows:** an icon, the name, a short result and at most one main action, always in the same place. The rest opens underneath: saved files, cuts, notes, the healthy video and rotation.
- **Healthy video:** a notice asks once for each file type (MP4, MOV), because videos of one type usually come from the same phone. It can still be changed per video.
- **Bottom bar:** the save folder, the lost-from drive and the one coloured button. During repairs it shows overall progress and "Cancel all". Afterwards it says how many videos were saved, with "Open folder" if they are all in one folder **(my call)**.
- **Look:** the standard Windows font, readable contrast, larger click targets, light and dark following Windows.
- **Keyboard:** everything can be reached with Tab, focus is visible, and Ctrl+O adds videos **(my call)**.

## Left to the builder

Colours, spacing, icons, code structure and exact wording.
