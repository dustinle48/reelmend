//! The two things the window asks for: check a file, and repair it.

use crate::codec::{SoundChecker, VideoChecker};
use crate::container::{Movie, NewMovie, find_index};
use crate::drive::Drive;
use crate::progress::Progress;
use crate::source::{FileSource, Reader};
use crate::{indexed, salvage};
use std::fs::{self, File};
use std::io::{self, BufWriter};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Shorter pieces than this, in seconds, aren't worth a file of their own.
const SHORTEST: f64 = 1.0;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// No damage found. The quick check can miss some.
    Fine,
    /// How much can be saved, in seconds.
    Repairable {
        kept: f64,
        total: f64,
    },
    /// The index is gone.
    NeedsClip,
    NothingToSave,
}

#[derive(Clone, Debug)]
pub struct Saved {
    pub path: PathBuf,
    pub seconds: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// Empty if there was nothing to repair.
    pub saved: Vec<Saved>,
    /// Parts left out, in seconds of the original video.
    pub cuts: Vec<Range<f64>>,
    pub notes: Vec<String>,
}

fn open_index(source: &FileSource) -> io::Result<Option<Movie>> {
    find_index(&mut Reader::new(source), |reader, movie| {
        // An index found by searching could be another video's.
        let Some(checker) = VideoChecker::new(&movie.video) else {
            return Ok(false);
        };
        for frame in movie.video.frames.iter().filter(|f| f.key).take(200) {
            let data = reader.bytes(frame.offset, frame.size as usize)?;
            if data.is_some_and(|d| checker.structure_fits(d)) {
                return Ok(true);
            }
        }
        Ok(false)
    })
}

pub fn check(path: &Path, progress: &Progress) -> io::Result<State> {
    let source = FileSource::open(path)?;
    let Some(movie) = open_index(&source)? else {
        return Ok(State::NeedsClip);
    };
    let findings = indexed::examine(&source, &movie, false, progress)?;
    let kept = findings.seconds_kept(&movie);
    Ok(match () {
        _ if findings.clean() => State::Fine,
        _ if kept == 0.0 => State::NothingToSave,
        _ => State::Repairable {
            kept,
            total: movie.video.seconds(),
        },
    })
}

/// A healthy video from the same phone, which supplies the settings that a
/// file without an index has lost.
#[derive(Clone)]
pub struct Clip {
    movie: Movie,
}

impl Clip {
    /// Opens a clip. `None` if it isn't a video this app can use.
    pub fn open(path: &Path) -> io::Result<Option<Self>> {
        let source = FileSource::open(path)?;
        let movie = open_index(&source)?.filter(|m| VideoChecker::new(&m.video).is_some());
        Ok(movie.map(|movie| Self { movie }))
    }

    /// Clockwise quarter turns the player makes, as set in the clip.
    pub fn quarter_turns(&self) -> u8 {
        let matrix = &self.movie.video.display;
        let entry =
            |n: usize| i32::from_be_bytes(matrix[n * 4..][..4].try_into().unwrap()).signum();
        match (entry(0), entry(1)) {
            (0, 1) => 1,
            (-1, _) => 2,
            (0, -1) => 3,
            _ => 0,
        }
    }

    fn set_quarter_turns(&mut self, turns: u8) {
        let size =
            |at: usize| i32::from_be_bytes(self.movie.video.display[at..][..4].try_into().unwrap());
        let (width, height) = (size(36), size(40));
        const ONE: i32 = 1 << 16;
        let matrix = match turns {
            1 => [0, ONE, 0, -ONE, 0, 0, height, 0],
            2 => [-ONE, 0, 0, 0, -ONE, 0, width, height],
            3 => [0, -ONE, 0, ONE, 0, 0, 0, width],
            _ => [ONE, 0, 0, 0, ONE, 0, 0, 0],
        };
        for (n, value) in matrix.into_iter().enumerate() {
            self.movie.video.display[n * 4..][..4].copy_from_slice(&value.to_be_bytes());
        }
    }
}

/// Saving on the drive the videos were lost from could overwrite what is left
/// of them.
fn keep_off(lost_from: Option<&Drive>, folder: &Path) -> io::Result<()> {
    match lost_from {
        Some(drive) if drive.holds(folder)? => Err(io::Error::other(format!(
            "Nothing was saved, because the copy would go on {}, the drive your videos were lost \
             from. Choose a folder on another drive at the top, next to \"Save repaired videos\".",
            drive.name()
        ))),
        _ => Ok(()),
    }
}

/// Repairs a file that still has its index. Saves nothing if no damage is found.
pub fn repair(
    path: &Path,
    folder: &Path,
    lost_from: Option<&Drive>,
    progress: &Progress,
) -> io::Result<Outcome> {
    keep_off(lost_from, folder)?;
    let source = FileSource::open(path)?;
    let movie = open_index(&source)?.ok_or(io::ErrorKind::InvalidData)?;
    let findings = indexed::examine(&source, &movie, true, progress)?;
    let mut outcome = Outcome::default();
    if findings.clean() {
        return Ok(outcome);
    }
    outcome.cuts = findings.cuts(&movie);
    let (video, audio) = findings.new_frames(&movie);
    if video.is_empty() {
        return Ok(outcome);
    }
    let handled = movie
        .audio
        .as_ref()
        .is_some_and(|a| SoundChecker::new(a).is_some());
    if movie.unknown_sound || (movie.audio.is_some() && !handled) {
        outcome
            .notes
            .push("The sound is in a format this app can't handle, so it was left out.".into());
    } else if movie.audio.is_some() && audio.is_empty() {
        outcome
            .notes
            .push("None of the sound could be saved.".into());
    }
    let new = NewMovie {
        movie: &movie,
        video,
        audio,
    };
    let path = save(&new, &source, path, folder, "_repaired", progress)?;
    outcome.saved.push(Saved {
        path,
        seconds: findings.seconds_kept(&movie),
    });
    Ok(outcome)
}

/// Repairs a file without an index. Each unbroken stretch becomes a file.
pub fn salvage(
    path: &Path,
    clip: &Clip,
    turns: u8,
    folder: &Path,
    lost_from: Option<&Drive>,
    progress: &Progress,
) -> io::Result<Outcome> {
    keep_off(lost_from, folder)?;
    let source = FileSource::open(path)?;
    let mut clip = clip.clone();
    if turns != clip.quarter_turns() {
        clip.set_quarter_turns(turns);
    }
    // The clip's date and place aren't this video's.
    clip.movie.created = 0;
    clip.movie.extras.clear();

    let stretches = salvage::scan(&source, &clip.movie, progress)?;
    let habits = salvage::Habits::of(&clip.movie);
    let found = stretches.len();
    let long: Vec<_> = stretches
        .into_iter()
        .filter(|s| s.seconds(&habits) >= SHORTEST)
        .collect();
    let mut outcome = Outcome::default();
    match found - long.len() {
        0 => {}
        1 => outcome
            .notes
            .push("1 piece shorter than a second was left out.".into()),
        n => outcome
            .notes
            .push(format!("{n} pieces shorter than a second were left out.")),
    }
    for (n, stretch) in long.iter().enumerate() {
        let (video, audio) = stretch.new_frames(&clip.movie, &habits);
        let new = NewMovie {
            movie: &clip.movie,
            video,
            audio,
        };
        let name = if long.len() == 1 {
            "_repaired".into()
        } else {
            format!("_part{}", n + 1)
        };
        let path = save(&new, &source, path, folder, &name, progress)?;
        outcome.saved.push(Saved {
            path,
            seconds: stretch.seconds(&habits),
        });
    }
    Ok(outcome)
}

/// Writes under a temporary name first, so a failed or cancelled repair never
/// leaves half a video, and never replaces an existing file.
fn save(
    new: &NewMovie,
    source: &FileSource,
    original: &Path,
    folder: &Path,
    suffix: &str,
    progress: &Progress,
) -> io::Result<PathBuf> {
    let stem = original.file_stem().unwrap_or_default().to_string_lossy();
    let extension = original
        .extension()
        .unwrap_or("mp4".as_ref())
        .to_string_lossy();
    let mut number = 1;
    let path = loop {
        let count = if number > 1 {
            format!("_{number}")
        } else {
            String::new()
        };
        let path = folder.join(format!("{stem}{suffix}{count}.{extension}"));
        // Creating the empty file keeps the name ours while we write.
        match File::create_new(&path) {
            Ok(_) => break path,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(e),
        }
    };
    let mut partial = path.clone().into_os_string();
    partial.push(".partial");
    let written = File::create(&partial).and_then(|file| {
        let mut out = BufWriter::with_capacity(1 << 20, file);
        new.write(&mut Reader::new(source), &mut out, |share| {
            progress.report(share as f64).is_ok()
        })?;
        out.into_inner()?.sync_all()
    });
    let result = written.and_then(|()| fs::rename(&partial, &path));
    if let Err(error) = result {
        let _ = fs::remove_file(&partial);
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}
