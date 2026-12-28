# Source drive option: design

Status: approved on 2026-12-28.

Items marked **(my call)** were proposed by Claude and approved as part of the design.

## Why

Recovered videos are usually saved to another drive, so that nothing overwrites the lost data. Their current location therefore doesn't say where they were lost from. The user wants to tell the app, so that deep mode can later look for media there.

The option is useful before deep mode exists: by default repaired copies go next to each original, and if that is the drive the videos were lost from, saving there can destroy footage that hasn't been recovered yet.

## Goals

- The user can say which drive the videos were lost from.
- Repaired copies are never saved on that drive.

## Not in this version

- Searching the drive, or reading its contents. That is deep mode, a separate project.
- Drive images. Nothing can be overwritten by saving next to one, so they wait for deep mode.
- A different drive for each video.

## What would make it a failure

- A repaired copy, or its unfinished `.partial` file, is written to the chosen drive.
- The window suggests that the app searches the drive.

## Approaches

| | Trade-off |
|---|---|
| **1. The option now, protecting the drive from saves (picked by the user)** | Small and useful at once. Deep mode picks it up later. |
| 2. Start deep mode with it | Can find media, but is a much larger project with its own design, and comes before any real phone files have been tried. |

## How it behaves

One line under the save folder:

```
Save repaired videos:  [Change…]  next to each original
Videos were lost from: [Choose…]  E: (SD card)  [Clear]
```

- The user picks from a list of the computer's drives. It is optional and applies to all videos in the window **(my call)**.
- If a repaired copy would land on the chosen drive, nothing is saved and the app asks for a folder on another drive **(my call)**. This also holds when the folder only leads to that drive, for example through a link.
- The choice is forgotten when the app closes, because Windows can give the same letter to another drive next time **(my call)**.

## Left to the builder

How drives are listed and compared, and the exact wording of messages.
