//! Repairs a file without an index: walks through the data and picks out the
//! footage, using a healthy clip from the same phone for the settings.

use crate::codec::{LARGEST_FRAME, SoundChecker, Unit, VideoChecker};
use crate::container::{Content, Movie, NewFrame};
use crate::progress::Progress;
use crate::source::{Reader, Source};
use std::io;

/// Pictures and sound that follow each other without a break.
#[derive(Default)]
pub struct Stretch {
    pictures: Vec<Picture>,
    sounds: Vec<(u64, u32)>,
    /// How many pictures and sound frames there were each time the file
    /// switched from sound back to pictures.
    joints: Vec<(usize, usize)>,
}

#[derive(Clone, Copy)]
struct Picture {
    offset: u64,
    size: u32,
    key: bool,
    leading: bool,
    /// Place in display order, counted from the last keyframe.
    order: i32,
}

pub fn scan(source: &dyn Source, clip: &Movie, progress: &Progress) -> io::Result<Vec<Stretch>> {
    let mut scanner = Scanner {
        source,
        reader: Reader::new(source),
        checker: VideoChecker::new(&clip.video).ok_or(io::ErrorKind::InvalidData)?,
        sound: clip.audio.as_ref().and_then(SoundChecker::new),
        largest_picture: clip
            .video
            .frames
            .iter()
            .map(|f| f.size as usize)
            .max()
            .unwrap_or(0)
            * 4,
        largest_gap: 2 * largest_gap(clip),
        progress,
    };
    let mut stretches = Vec::new();
    let mut at = 0;
    while let Some(start) = scanner.next_keyframe(at)? {
        let mut stretch = Stretch::default();
        scanner.checker.restart();
        at = start;
        while let Some(next) = scanner.step(at, &mut stretch)? {
            at = next;
            progress.report(at as f64 / source.size() as f64)?;
        }
        if stretch.pictures.is_empty() {
            at = start + 1;
        } else {
            stretches.push(stretch);
        }
    }
    Ok(stretches)
}

/// Phones may store other data, such as where the camera pointed, between
/// pictures and sound. This is the most of it the clip has in one place.
fn largest_gap(clip: &Movie) -> u64 {
    let frames = clip
        .video
        .frames
        .iter()
        .chain(clip.audio.iter().flat_map(|a| &a.frames));
    let mut places: Vec<(u64, u64)> = frames
        .map(|f| (f.offset, f.offset + f.size as u64))
        .collect();
    places.sort_unstable();
    places
        .windows(2)
        .map(|w| w[1].0.saturating_sub(w[0].1))
        .max()
        .unwrap_or(0)
}

struct Scanner<'a> {
    source: &'a dyn Source,
    reader: Reader<'a>,
    checker: VideoChecker,
    sound: Option<SoundChecker>,
    largest_picture: usize,
    largest_gap: u64,
    progress: &'a Progress,
}

impl Scanner<'_> {
    /// Follows the units from `at` on to the end of the picture they form.
    /// Only the structure is checked.
    fn picture_at(&self, at: u64) -> io::Result<Option<Picture>> {
        let field = self.checker.length_size();
        let mut picture = Picture {
            offset: at,
            size: 0,
            key: false,
            leading: false,
            order: 0,
        };
        let mut slice = None;
        let mut header = [0; 7];
        loop {
            let next = at + picture.size as u64;
            let read = self.source.read_at(next, &mut header)?;
            let header = &header[..read];
            let Some(length) = self.checker.unit_length(header) else {
                break;
            };
            let Some(kind) = self.checker.unit_kind(&header[field..]) else {
                break;
            };
            let size = picture.size as usize + field + length;
            if size > self.largest_picture.min(LARGEST_FRAME)
                || at + size as u64 > self.source.size()
            {
                break;
            }
            match kind {
                Unit::Slice {
                    first,
                    key,
                    leading,
                } => {
                    // Slices of one picture have the same first byte.
                    let same = slice.is_none_or(|byte| byte == header[field]);
                    if first == slice.is_some() || !same {
                        break;
                    }
                    slice = Some(header[field]);
                    (picture.key, picture.leading) = (key, leading);
                }
                Unit::Start if picture.size > 0 => break,
                Unit::Before if slice.is_some() => break,
                _ => {}
            }
            picture.size = size as u32;
        }
        Ok(slice.map(|_| picture))
    }

    /// The length of the sound frame at `at`, if there is one.
    fn sound_at(&mut self, at: u64) -> io::Result<Option<u32>> {
        let Some(sound) = &mut self.sound else {
            return Ok(None);
        };
        Ok(sound
            .length(self.reader.up_to(at, 1536)?)
            .map(|length| length as u32))
    }

    /// Could footage go on at `at`?
    fn plausible(&mut self, at: u64) -> io::Result<bool> {
        Ok(at == self.source.size()
            || self.picture_at(at)?.is_some()
            || self.sound_at(at)?.is_some())
    }

    fn next_keyframe(&mut self, from: u64) -> io::Result<Option<u64>> {
        const STEP: usize = 1 << 20;
        let mut at = from;
        while at < self.reader.size() {
            self.progress
                .report(at as f64 / self.reader.size() as f64)?;
            let block = self.reader.up_to(at, STEP + 7)?;
            let hits: Vec<u64> = (0..block.len().min(STEP))
                .filter(|&i| {
                    let kind = self
                        .checker
                        .unit_kind(block.get(i + self.checker.length_size()..).unwrap_or(&[]));
                    let starts = match kind {
                        Some(Unit::Slice { first, key, .. }) => first && key,
                        Some(Unit::Start | Unit::Before) => true,
                        _ => false,
                    };
                    starts && self.checker.unit_length(&block[i..]).is_some()
                })
                .map(|i| at + i as u64)
                .collect();
            for hit in hits {
                if self.picture_at(hit)?.is_some_and(|p| p.key) {
                    return Ok(Some(hit));
                }
            }
            at += STEP as u64;
        }
        Ok(None)
    }

    /// Adds the picture or sound frame at `at` to the stretch and returns
    /// where the next one should be. `None` means the stretch ends here.
    fn step(&mut self, at: u64, stretch: &mut Stretch) -> io::Result<Option<u64>> {
        if let Some(next) = self.take(at, stretch, false)? {
            return Ok(Some(next));
        }
        if stretch.pictures.is_empty() {
            return Ok(None);
        }
        // Past other data there has to be more than one frame to believe it.
        for at in at + 1..=(at + self.largest_gap).min(self.source.size()) {
            if let Some(next) = self.take(at, stretch, true)? {
                return Ok(Some(next));
            }
        }
        Ok(None)
    }

    fn take(&mut self, at: u64, stretch: &mut Stretch, careful: bool) -> io::Result<Option<u64>> {
        let picture = self.picture_at(at)?;
        let sound = self.sound_at(at)?;
        let after = |size: Option<u32>| size.map(|size| at + size as u64);
        let (after_picture, after_sound) = (after(picture.map(|p| p.size)), after(sound));
        let picture_fits = after_picture.is_some_and(|next| self.plausible(next).unwrap_or(false));
        let sound_fits = after_sound.is_some_and(|next| self.plausible(next).unwrap_or(false));

        if let Some(mut picture) = picture
            && (picture_fits || !(careful || sound_fits))
        {
            // These need pictures from before the stretch.
            if picture.leading && stretch.pictures.len() == 1 {
                return Ok(after_picture);
            }
            let data = self.reader.bytes(at, picture.size as usize)?;
            if let Some(order) = data.and_then(|data| self.checker.decode(data)) {
                if stretch.joints.last().map_or(0, |j| j.1) < stretch.sounds.len() {
                    stretch
                        .joints
                        .push((stretch.pictures.len(), stretch.sounds.len()));
                }
                picture.order = order;
                stretch.pictures.push(picture);
                return Ok(after_picture);
            }
            self.replay(stretch)?;
        }
        if let Some(size) = sound
            && (sound_fits || !careful)
            && !stretch.pictures.is_empty()
        {
            stretch.sounds.push((at, size));
            return Ok(after_sound);
        }
        Ok(None)
    }

    /// Brings the decoder back to the end of the stretch after it was given
    /// something that didn't belong there.
    fn replay(&mut self, stretch: &Stretch) -> io::Result<()> {
        self.checker.restart();
        let last_key = stretch.pictures.iter().rposition(|p| p.key).unwrap_or(0);
        for picture in &stretch.pictures[last_key..] {
            if let Some(data) = self.reader.bytes(picture.offset, picture.size as usize)? {
                self.checker.decode(data);
            }
        }
        Ok(())
    }
}

/// What the healthy clip says about how the phone lays out its files.
pub struct Habits {
    seconds_per_picture: f64,
    seconds_per_sound: f64,
    /// How far pictures are ahead of the sound where a block of sound ends.
    lead: f64,
}

impl Habits {
    pub fn of(clip: &Movie) -> Self {
        let video = &clip.video;
        let seconds_per_picture = video.seconds() / video.frames.len() as f64;
        let Some(audio) = clip.audio.as_ref().filter(|a| !a.frames.is_empty()) else {
            return Self {
                seconds_per_picture,
                seconds_per_sound: 0.0,
                lead: 0.0,
            };
        };
        let seconds_per_sound =
            audio.frames[audio.frames.len() / 2].duration as f64 / audio.timescale as f64;
        let mut order: Vec<(u64, bool, f64)> = Vec::new();
        for (track, sound) in [(video, false), (audio, true)] {
            let scale = track.timescale as f64;
            let end = |f: &crate::container::Frame| {
                (f.time + f.duration as i64) as f64 / scale + track.start
            };
            order.extend(track.frames.iter().map(|f| (f.offset, sound, end(f))));
        }
        order.sort_by_key(|o| o.0);
        let (mut picture_end, mut leads) = (0.0, Vec::new());
        for pair in order.windows(2) {
            match (pair[0].1, pair[1].1) {
                (false, _) => picture_end = pair[0].2,
                (true, false) => leads.push(picture_end - pair[0].2),
                _ => {}
            }
        }
        Self {
            seconds_per_picture,
            seconds_per_sound,
            lead: median(leads).unwrap_or(0.0),
        }
    }
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied()
}

impl Stretch {
    /// The file doesn't say how fast the pictures follow each other, but the
    /// sound shows how much time passed.
    fn seconds_per_picture(&self, habits: &Habits) -> f64 {
        if let (Some(first), Some(last)) = (self.joints.first(), self.joints.last()) {
            let seconds = (last.1 - first.1) as f64 * habits.seconds_per_sound;
            let measured = seconds / (last.0 - first.0).max(1) as f64;
            let ratio = measured / habits.seconds_per_picture;
            if seconds >= 5.0 && (0.33..3.0).contains(&ratio) {
                return measured;
            }
        }
        habits.seconds_per_picture
    }

    pub fn seconds(&self, habits: &Habits) -> f64 {
        self.pictures.len() as f64 * self.seconds_per_picture(habits)
    }

    pub fn new_frames(&self, clip: &Movie, habits: &Habits) -> (Vec<NewFrame>, Vec<NewFrame>) {
        let per_picture = self.seconds_per_picture(habits);
        let time = |n: usize| (n as f64 * per_picture * clip.video.timescale as f64).round() as i64;

        // Where each picture comes in display order.
        let mut shown = Vec::with_capacity(self.pictures.len());
        let mut rest = &self.pictures[..];
        while !rest.is_empty() {
            let length = rest
                .iter()
                .skip(1)
                .position(|p| p.key)
                .map_or(rest.len(), |n| n + 1);
            let mut order: Vec<usize> = (0..length).collect();
            order.sort_by_key(|&i| rest[i].order);
            let start = shown.len();
            shown.resize(start + length, 0);
            for (place, i) in order.into_iter().enumerate() {
                shown[start + i] = start + place;
            }
            rest = &rest[length..];
        }
        let delay = shown
            .iter()
            .enumerate()
            .map(|(i, &s)| i.saturating_sub(s))
            .max()
            .unwrap_or(0);
        let pictures = self
            .pictures
            .iter()
            .zip(shown)
            .enumerate()
            .map(|(i, (picture, shown))| NewFrame {
                content: Content::Copy {
                    offset: picture.offset,
                    size: picture.size,
                },
                duration: (time(i + 1) - time(i)) as u32,
                shift: (time(shown + delay) - time(i)) as i32,
                key: picture.key,
            });
        let pictures: Vec<NewFrame> = pictures.collect();

        let mut sounds = Vec::new();
        if let (Some(track), false) = (&clip.audio, self.sounds.is_empty())
            && let Some(checker) = SoundChecker::new(track)
        {
            let step = habits.seconds_per_sound;
            let whole = [(self.pictures.len(), self.sounds.len())];
            let joints = if self.joints.is_empty() {
                &whole[..]
            } else {
                &self.joints
            };
            let late = joints
                .iter()
                .map(|j| j.0 as f64 * per_picture - j.1 as f64 * step - habits.lead);
            // Sound frames missing at the start, or too many if negative. What
            // is missing at either end becomes silence.
            let missing = (median(late.collect()).unwrap() / step).round() as i64;
            let count = (self.pictures.len() as f64 * per_picture / step) as i64;
            for n in 0..count {
                let found = usize::try_from(n - missing)
                    .ok()
                    .and_then(|i| self.sounds.get(i));
                let content = match found {
                    Some(&(offset, size)) => Content::Copy { offset, size },
                    None => Content::New(checker.silence()),
                };
                let duration = (step * track.timescale as f64).round() as u32;
                sounds.push(NewFrame {
                    content,
                    duration,
                    shift: 0,
                    key: true,
                });
            }
        }
        (pictures, sounds)
    }
}
