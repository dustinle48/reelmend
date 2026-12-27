//! Repairs a file that still has its index: checks each frame where the index
//! says it is, and looks further along for footage that has moved.

use crate::codec::{SoundChecker, VideoChecker};
use crate::container::{Content, Frame, Movie, NewFrame, Track};
use crate::progress::Progress;
use crate::source::{Reader, Source};
use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

pub struct Findings {
    /// Per picture: where it really is, if it is undamaged.
    pictures: Vec<Option<u64>>,
    /// The same per sound frame. Empty if the sound can't be handled.
    sounds: Vec<Option<u64>>,
    /// The index points to the wrong places, or is in the wrong place itself.
    misplaced: bool,
}

/// Goes through the whole file. The quick check reads every frame but decodes
/// only a sample of them.
pub fn examine(
    source: &dyn Source,
    movie: &Movie,
    thorough: bool,
    progress: &Progress,
) -> io::Result<Findings> {
    let frames = &movie.video.frames;
    let groups = groups(frames);
    let search = Search {
        source,
        track: &movie.video,
        groups: &groups,
        thorough,
        progress,
    };
    let mut shifts = vec![0];
    let mut pictures = vec![None; frames.len()];
    let mut first = 0;
    loop {
        // The group with the gap can start before it and go on after it.
        let latest = &shifts[shifts.len().saturating_sub(2)..];
        for (group, places) in groups[first..]
            .iter()
            .zip(search.check_groups(first, latest)?)
        {
            let known = &mut pictures[group.clone()];
            if places.iter().flatten().count() > known.iter().flatten().count() {
                known.copy_from_slice(&places);
            }
        }
        // Everything after the last good picture is lost, or it has moved.
        let last_good = pictures.iter().rposition(|p| p.is_some());
        let (next, from) = match last_good {
            Some(i) => {
                first = groups.iter().position(|g| g.contains(&i)).unwrap();
                (first + 1, pictures[i].unwrap() + frames[i].size as u64)
            }
            None => (0, 0),
        };
        if next == groups.len() {
            break;
        }
        match search.find_moved(next, from, latest[latest.len() - 1])? {
            Some(moved) => shifts.push(moved),
            None => break,
        }
    }

    drop_shown_after_loss(frames, &mut pictures);

    let mut sounds = Vec::new();
    if let Some(track) = &movie.audio
        && let Some(mut checker) = SoundChecker::new(track)
    {
        let mut reader = Reader::new(source);
        for frame in &track.frames {
            let mut found = None;
            for &shift in &shifts {
                let at = frame.offset.checked_add_signed(shift);
                if let Some(at) = at
                    && let Some(data) = reader.bytes(at, frame.size as usize)?
                    && checker.fits(data)
                {
                    found = Some(at);
                    break;
                }
            }
            sounds.push(found);
        }
    }
    Ok(Findings {
        pictures,
        sounds,
        misplaced: movie.misplaced || shifts.len() > 1,
    })
}

/// Pictures can be stored in another order than they are shown. The last ones
/// before a loss may be shown after a lost one, and would overlap with what
/// follows the cut.
fn drop_shown_after_loss(frames: &[Frame], pictures: &mut [Option<u64>]) {
    const MOST_REORDERED: usize = 16;
    let shown = |i: usize| frames[i].time + frames[i].shift as i64;
    for lost in 1..frames.len() {
        if pictures[lost].is_some() || pictures[lost - 1].is_none() {
            continue;
        }
        let near = lost..frames.len().min(lost + MOST_REORDERED);
        let first_lost = near.map(shown).min().unwrap();
        let before = lost.saturating_sub(MOST_REORDERED)..lost;
        if let Some(end) = before
            .clone()
            .find(|&i| pictures[i].is_some() && shown(i) > first_lost)
        {
            pictures[end..lost].fill(None);
        }
    }
}

/// Frames that need each other to decode: each group starts at a keyframe and
/// can be checked on its own.
fn groups(frames: &[Frame]) -> Vec<Range<usize>> {
    let shown = |f: &Frame| f.time + f.shift as i64;
    let mut starts: Vec<usize> = (0..frames.len())
        .filter(|&i| {
            // Pictures shown before the keyframe they follow need earlier ones.
            frames[i].key
                && frames
                    .get(i + 1)
                    .is_none_or(|next| shown(next) >= shown(&frames[i]))
        })
        .collect();
    if starts.first() != Some(&0) {
        starts.insert(0, 0);
    }
    let ends = starts.iter().skip(1).copied().chain([frames.len()]);
    starts
        .iter()
        .copied()
        .zip(ends)
        .map(|(a, b)| a..b)
        .collect()
}

/// Checks consecutive frames, each moved by one of `shifts`, and gives the
/// places of the good ones. After a damaged one, nothing counts until the next
/// keyframe.
fn check_frames(
    reader: &mut Reader,
    checker: &mut VideoChecker,
    frames: &[Frame],
    shifts: &[i64],
    decode: bool,
) -> io::Result<Vec<Option<u64>>> {
    let (mut running, mut fresh) = (false, false);
    let mut good = Vec::with_capacity(frames.len());
    for frame in frames {
        let size = frame.size as usize;
        let mut place = None;
        for at in shifts
            .iter()
            .filter_map(|&s| frame.offset.checked_add_signed(s))
        {
            if reader
                .bytes(at, size)?
                .is_some_and(|d| checker.structure_fits(d))
            {
                place = Some(at);
                break;
            }
        }
        let Some(at) = place else {
            running = false;
            good.push(None);
            continue;
        };
        let data = reader.bytes(at, size)?.unwrap_or(&[]);
        if checker.is_key(data) {
            fresh = !running;
            if fresh {
                checker.restart();
                running = true;
            }
        }
        if fresh && checker.is_leading(data) {
            good.push(None);
            continue;
        }
        running = running && (!decode || checker.decode(data).is_some());
        good.push(running.then_some(at));
    }
    Ok(good)
}

struct Search<'a> {
    source: &'a dyn Source,
    track: &'a Track,
    groups: &'a [Range<usize>],
    thorough: bool,
    progress: &'a Progress,
}

impl Search<'_> {
    fn checker(&self) -> io::Result<VideoChecker> {
        VideoChecker::new(self.track).ok_or(io::ErrorKind::InvalidData.into())
    }

    /// Checks the groups from `first` on, several at a time.
    fn check_groups(&self, first: usize, shifts: &[i64]) -> io::Result<Vec<Vec<Option<u64>>>> {
        let sample = self.groups.len().div_ceil(8);
        let next = AtomicUsize::new(first);
        let results = Mutex::new(vec![Vec::new(); self.groups.len() - first]);
        let work = || -> io::Result<()> {
            let mut reader = Reader::new(self.source);
            let mut checker = self.checker()?;
            loop {
                let n = next.fetch_add(1, Relaxed);
                let Some(group) = self.groups.get(n) else {
                    return Ok(());
                };
                self.progress.report(n as f64 / self.groups.len() as f64)?;
                let decode = self.thorough || n.is_multiple_of(sample);
                let frames = &self.track.frames[group.clone()];
                let good = check_frames(&mut reader, &mut checker, frames, shifts, decode)?;
                results.lock().unwrap()[n - first] = good;
            }
        };
        // Leaves a core free so the computer stays usable.
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .saturating_sub(1)
            .clamp(1, 8);
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
            workers.into_iter().try_for_each(|w| w.join().unwrap())
        })?;
        Ok(results.into_inner().unwrap())
    }

    /// Looks for the keyframe of `first` or any later group from `start` on.
    /// The index gives their sizes, which rules out nearly everything else.
    fn find_moved(&self, first: usize, start: u64, current: i64) -> io::Result<Option<i64>> {
        const STEP: usize = 1 << 20;
        const CONFIRM: usize = 6;
        let frames = &self.track.frames;
        let mut by_size: HashMap<usize, Vec<&Range<usize>>> = HashMap::new();
        for group in &self.groups[first..] {
            by_size
                .entry(frames[group.start].size as usize)
                .or_default()
                .push(group);
        }
        let largest = by_size.keys().copied().max().unwrap_or(0);
        let mut checker = self.checker()?;
        let (mut reader, mut frame_reader) = (Reader::new(self.source), Reader::new(self.source));
        let mut at = start;
        while at < reader.size() {
            self.progress.report(at as f64 / reader.size() as f64)?;
            let block = reader.up_to(at, STEP + 6)?;
            for i in 0..block.len().min(STEP) {
                let here = at + i as u64;
                let mut header = [0; 6];
                let mut known = block
                    .get(i..i + 6)
                    .and_then(|h| h.try_into().ok())
                    .unwrap_or(header);
                let mut total = 0;
                // Follows the units until they add up to a wanted size.
                while let Some(length) = checker.unit_length(&known)
                    && checker.unit_kind(&known[checker.length_size()..]).is_some()
                    && total + checker.length_size() + length <= largest
                {
                    total += checker.length_size() + length;
                    for group in by_size.get(&total).into_iter().flatten() {
                        let shift = here as i64 - frames[group.start].offset as i64;
                        let some = &frames[group.start..group.end.min(group.start + CONFIRM)];
                        if shift != current
                            && check_frames(&mut frame_reader, &mut checker, some, &[shift], true)?
                                .iter()
                                .all(Option::is_some)
                        {
                            return Ok(Some(shift));
                        }
                    }
                    if self.source.read_at(here + total as u64, &mut header)? < header.len() {
                        break;
                    }
                    known = header;
                }
            }
            at += STEP as u64;
        }
        Ok(None)
    }
}

impl Findings {
    /// True if no damage was found.
    pub fn clean(&self) -> bool {
        !self.misplaced
            && self
                .pictures
                .iter()
                .chain(&self.sounds)
                .all(|f| f.is_some())
    }

    /// Stretches of undamaged pictures, as ranges in the index.
    fn stretches(&self) -> Vec<Range<usize>> {
        let mut stretches: Vec<Range<usize>> = Vec::new();
        for (i, _) in self
            .pictures
            .iter()
            .enumerate()
            .filter(|(_, p)| p.is_some())
        {
            match stretches.last_mut() {
                Some(last) if last.end == i => last.end += 1,
                _ => stretches.push(i..i + 1),
            }
        }
        stretches
    }

    pub fn seconds_kept(&self, movie: &Movie) -> f64 {
        let frames = movie
            .video
            .frames
            .iter()
            .zip(&self.pictures)
            .filter(|(_, p)| p.is_some());
        frames.map(|(f, _)| f.duration as f64).sum::<f64>() / movie.video.timescale as f64
    }

    /// The parts that are lost, in seconds of the original video.
    pub fn cuts(&self, movie: &Movie) -> Vec<Range<f64>> {
        let scale = movie.video.timescale as f64;
        let mut cuts = Vec::new();
        let mut from = 0.0;
        for stretch in self.stretches() {
            let first = &movie.video.frames[stretch.start];
            let last = &movie.video.frames[stretch.end - 1];
            cuts.push(from..first.time as f64 / scale);
            from = (last.time + last.duration as i64) as f64 / scale;
        }
        cuts.push(from..movie.video.seconds());
        cuts.retain(|c| c.end - c.start > 0.001);
        cuts
    }

    /// Sound that had to be replaced by silence, in seconds.
    pub fn seconds_silent(&self, movie: &Movie) -> f64 {
        let Some(audio) = &movie.audio else {
            return 0.0;
        };
        let lost = audio
            .frames
            .iter()
            .zip(&self.sounds)
            .filter(|(_, s)| s.is_none());
        lost.map(|(f, _)| f.duration as f64).sum::<f64>() / audio.timescale as f64
    }

    /// The frames of the repaired video: undamaged pictures back to back, and
    /// for each moment the sound that belongs to it, or silence.
    pub fn new_frames(&self, movie: &Movie) -> (Vec<NewFrame>, Vec<NewFrame>) {
        let frames = &movie.video.frames;
        let scale = movie.video.timescale as f64;
        let stretches = self.stretches();
        let mut video = Vec::new();
        // Per stretch: where it ends, and how much earlier it is than before.
        let mut moves = Vec::new();
        let mut length = 0.0;
        let mut first_shown = None;
        for stretch in &stretches {
            let from = frames[stretch.start].time as f64 / scale;
            let shifts = frames[stretch.clone()]
                .iter()
                .map(|f| f.time as f64 / scale - from + f.shift as f64 / scale);
            let first_shown =
                *first_shown.get_or_insert_with(|| shifts.fold(f64::MAX, f64::min).max(0.0));
            let earlier = from + movie.video.start - (length - first_shown);
            for i in stretch.clone() {
                let frame = &frames[i];
                video.push(NewFrame {
                    content: Content::Copy {
                        offset: self.pictures[i].unwrap(),
                        size: frame.size,
                    },
                    duration: frame.duration,
                    shift: frame.shift,
                    key: frame.key,
                });
                length += frame.duration as f64 / scale;
            }
            moves.push((length, earlier));
        }

        let mut sound = Vec::new();
        if let Some(track) = &movie.audio
            && let Some(checker) = SoundChecker::new(track)
            && self.sounds.iter().any(|s| s.is_some())
        {
            let usual = track.frames[track.frames.len() / 2].duration.max(1);
            let step = usual as f64 / track.timescale as f64;
            let mut last = None;
            for n in 0.. {
                let now = n as f64 * step;
                let Some((_, earlier)) = moves.iter().find(|(end, _)| now < *end) else {
                    break;
                };
                let wanted = now + earlier;
                let off = |i: usize| {
                    track
                        .frames
                        .get(i)
                        .map_or(f64::MAX, |f| (track.shown_at(f) - wanted).abs())
                };
                // The next one in line, unless the sound has to jump.
                let source = last
                    .map(|i| i + 1)
                    .filter(|&i| off(i) < step * 0.75)
                    .or_else(|| {
                        let after = track.frames.partition_point(|f| track.shown_at(f) < wanted);
                        [after.saturating_sub(1), after]
                            .into_iter()
                            .filter(|&i| off(i) < step * 0.75)
                            .min_by(|&a, &b| off(a).total_cmp(&off(b)))
                    });
                last = source;
                let place = source.and_then(|i| Some((self.sounds[i]?, track.frames[i].size)));
                sound.push(NewFrame {
                    content: match place {
                        Some((offset, size)) => Content::Copy { offset, size },
                        None => Content::New(checker.silence()),
                    },
                    duration: usual,
                    shift: 0,
                    key: true,
                });
            }
        }
        (video, sound)
    }
}
