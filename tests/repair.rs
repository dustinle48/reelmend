//! Damages clips the way undeleting does and checks what the repair saves.
mod common;
use common::*;
use reelmend::container::{Content, Movie, NewFrame, NewMovie, Track, find_index};
use reelmend::drive::Drive;
use reelmend::progress::Progress;
use reelmend::repair::{Clip, Outcome, State, check, repair, salvage};
use reelmend::source::{FileSource, Reader};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

const SECONDS: usize = 12;
const CLUSTER: usize = 4096;

struct Original {
    movie: Movie,
    data: Vec<u8>,
}

fn load(path: &Path) -> Original {
    let source = FileSource::open(path).unwrap();
    let movie = find_index(&mut Reader::new(&source), |_, _| Ok(true))
        .unwrap()
        .expect("no index");
    Original {
        movie,
        data: std::fs::read(path).unwrap(),
    }
}

impl Original {
    fn index_at(&self) -> usize {
        self.data.windows(4).rposition(|w| w == b"moov").unwrap() - 4
    }

    fn frames<'a>(&'a self, track: &'a Track) -> Vec<&'a [u8]> {
        track
            .frames
            .iter()
            .map(|f| &self.data[f.offset as usize..][..f.size as usize])
            .collect()
    }

    /// Frames that survive if `lost` is gone: all up to the first damaged one
    /// after each keyframe.
    fn survivors(&self, lost: &[Range<usize>]) -> Vec<usize> {
        let mut running = false;
        let intact = |f: &reelmend::container::Frame| {
            let place = f.offset as usize..(f.offset + f.size as u64) as usize;
            lost.iter()
                .all(|l| place.end <= l.start || place.start >= l.end)
        };
        let frames = self.movie.video.frames.iter().enumerate();
        frames
            .filter(|(_, f)| {
                running = intact(f) && (running || f.key);
                running
            })
            .map(|(i, _)| i)
            .collect()
    }
}

/// A fresh folder with the damaged file in it.
fn broken(name: &str, extension: &str, data: &[u8]) -> (PathBuf, PathBuf) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/broken")
        .join(name);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("video.{extension}"));
    std::fs::write(&path, data).unwrap();
    (path, folder)
}

fn foreign(codec: Codec, from: usize, length: usize) -> Vec<u8> {
    std::fs::read(clip(codec, 2, SECONDS)).unwrap()[from..][..length].to_vec()
}

/// The place in the original of every picture in a saved file. Fails if one
/// isn't byte for byte the original's.
fn trace(saved: &Path, original: &Original) -> Vec<usize> {
    let saved = load(saved);
    let known: HashMap<&[u8], usize> = original
        .frames(&original.movie.video)
        .into_iter()
        .zip(0..)
        .collect();
    saved
        .frames(&saved.movie.video)
        .iter()
        .map(|f| *known.get(f).expect("a foreign picture was saved"))
        .collect()
}

/// Sound and picture have to belong together: compares each sound frame's
/// original time with the original time of the picture shown with it.
fn largest_drift(saved: &Path, original: &Original) -> f64 {
    let pictures = trace(saved, original);
    let saved = load(saved);
    let from = &original.movie;
    let (Some(sound), Some(source)) = (&saved.movie.audio, &from.audio) else {
        panic!("no sound")
    };
    let known: HashMap<&[u8], usize> = original.frames(source).into_iter().zip(0..).collect();
    let mut drift: f64 = 0.0;
    let mut compared = 0;
    for (frame, bytes) in sound.frames.iter().zip(saved.frames(sound)) {
        let Some(&n) = known.get(bytes) else { continue };
        let now = sound.shown_at(frame);
        let video = &saved.movie.video;
        let shown = video
            .frames
            .iter()
            .position(|f| (0.0..0.034).contains(&(now - video.shown_at(f))));
        let Some(i) = shown else { continue };
        let ahead = now - video.shown_at(&video.frames[i]);
        let was = source.shown_at(&source.frames[n])
            - from.video.shown_at(&from.video.frames[pictures[i]])
            - ahead;
        // A sound frame can overlap a cut by its own length.
        drift = drift.max(was.abs());
        compared += 1;
    }
    assert!(compared > 40, "only {compared} sound frames to compare");
    drift
}

fn check_playable(saved: &Path) {
    let expected = load(saved).movie.video.frames.len();
    let played = play(saved).expect("Windows can't open the result");
    assert_eq!(played.video_frames, expected);
    assert!(
        (played.video_end - played.audio_end).abs() < 0.1,
        "{played:?}"
    );
}

fn with_index(
    name: &str,
    codec: Codec,
    original: &Original,
    data: &[u8],
    lost: &[Range<usize>],
) -> Outcome {
    let (path, folder) = broken(name, "mp4", data);
    let state = check(&path, &Progress::default()).unwrap();
    assert!(
        matches!(state, State::Repairable { .. }),
        "{name} {codec:?}: {state:?}"
    );
    let outcome = repair(&path, &folder, None, &Progress::default()).unwrap();
    assert_eq!(outcome.saved.len(), 1);
    let saved = &outcome.saved[0].path;
    let (found, expected) = (trace(saved, original), original.survivors(lost));
    let missed: Vec<_> = expected.iter().filter(|i| !found.contains(i)).collect();
    let extra: Vec<_> = found.iter().filter(|i| !expected.contains(i)).collect();
    // Reordered pictures right before a loss can't be shown properly.
    let reordered = original.movie.video.frames.iter().any(|f| f.shift != 0);
    let allowed = if reordered { 3 * lost.len() } else { 0 };
    assert!(
        missed.len() <= allowed && extra.is_empty(),
        "{name} {codec:?}: missed {missed:?}, extra {extra:?}"
    );
    assert!(found.is_sorted());
    let drift = largest_drift(saved, original);
    assert!(drift < 0.05, "{name} {codec:?}: sound is off by {drift}");
    check_playable(saved);
    assert!(
        std::fs::read(&path).unwrap() == data,
        "the original was changed"
    );
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    outcome
}

fn for_both(test: impl Fn(Codec) + Sync) {
    std::thread::scope(|s| {
        s.spawn(|| test(Codec::H264));
        test(Codec::Hevc);
    });
}

#[test]
fn healthy_file_is_left_alone() {
    for_both(|codec| {
        let original = load(&clip(codec, 1, SECONDS));
        let (path, folder) = broken(&format!("healthy-{codec:?}"), "mp4", &original.data);
        assert_eq!(check(&path, &Progress::default()).unwrap(), State::Fine);
        assert!(
            repair(&path, &folder, None, &Progress::default())
                .unwrap()
                .saved
                .is_empty()
        );
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    });
}

#[test]
fn overwritten_parts_are_cut() {
    for_both(|codec| {
        let original = load(&clip(codec, 1, SECONDS));
        let mut data = original.data.clone();
        let lost = [500 * CLUSTER..540 * CLUSTER, 1900 * CLUSTER..1901 * CLUSTER];
        for l in &lost {
            data[l.clone()].copy_from_slice(&foreign(codec, l.start + 77_777, l.len()));
        }
        let outcome = with_index(
            &format!("overwritten-{codec:?}"),
            codec,
            &original,
            &data,
            &lost,
        );
        assert_eq!(outcome.cuts.len(), 2);
    });
}

#[test]
fn moved_footage_is_found() {
    for_both(|codec| {
        let original = load(&clip(codec, 1, SECONDS));
        // Two pieces of another video in the middle; everything after moves on.
        let (a, b) = (700 * CLUSTER, 1800 * CLUSTER);
        let data = [
            &original.data[..a],
            &foreign(codec, 0, 200 * CLUSTER),
            &original.data[a..b],
            &foreign(codec, 1_000_000, 33 * CLUSTER),
            &original.data[b..],
        ];
        with_index(
            &format!("moved-{codec:?}"),
            codec,
            &original,
            &data.concat(),
            &[a..a + 1, b..b + 1],
        );
    });
}

#[test]
fn damaged_sound_becomes_silence() {
    let original = load(&clip(Codec::H264, 1, SECONDS));
    let mut data = original.data.clone();
    let track = original.movie.audio.as_ref().unwrap();
    for frame in &track.frames[100..150] {
        data[frame.offset as usize..][..frame.size as usize].fill(0x5A);
    }
    let (path, folder) = broken("sound", "mp4", &data);
    let outcome = repair(&path, &folder, None, &Progress::default()).unwrap();
    let saved = &outcome.saved[0].path;
    assert_eq!(
        trace(saved, &original).len(),
        original.movie.video.frames.len()
    );
    assert!(largest_drift(saved, &original) < 0.03);
    check_playable(saved);
    assert!(outcome.cuts.is_empty());
}

fn without_index(
    name: &str,
    codec: Codec,
    original: &Original,
    data: &[u8],
    extension: &str,
    clip: &Path,
) -> Vec<Vec<usize>> {
    let (path, folder) = broken(name, extension, data);
    assert_eq!(
        check(&path, &Progress::default()).unwrap(),
        State::NeedsClip
    );
    let clip = Clip::open(clip).unwrap().unwrap();
    let outcome = salvage(
        &path,
        &clip,
        clip.quarter_turns(),
        &folder,
        None,
        &Progress::default(),
    )
    .unwrap();
    println!(
        "{name}: {:?}",
        outcome.saved.iter().map(|s| s.seconds).collect::<Vec<_>>()
    );
    let known: HashMap<&[u8], usize> = original
        .frames(&original.movie.video)
        .into_iter()
        .zip(0..)
        .collect();
    let mut parts = Vec::new();
    for saved in &outcome.saved {
        check_playable(&saved.path);
        let file = load(&saved.path);
        let first = file.frames(&file.movie.video)[0];
        if !known.contains_key(first) {
            // From the other video, so none of it may be from this one.
            let mixed = file
                .frames(&file.movie.video)
                .iter()
                .any(|f| known.contains_key(f));
            assert!(!mixed, "{name} {codec:?}: a part mixes two videos");
            continue;
        }
        let frames = trace(&saved.path, original);
        assert!(
            frames.windows(2).all(|w| w[1] == w[0] + 1),
            "{name} {codec:?}: frames are missing"
        );
        let drift = largest_drift(&saved.path, original);
        println!(
            "{name}: frames {}..={}, sound off by {drift:.3}",
            frames[0],
            frames[frames.len() - 1]
        );
        assert!(drift < 0.1, "{name} {codec:?}: sound is off by {drift}");
        parts.push(frames);
    }
    parts
}

#[test]
fn cut_off_file_is_rebuilt() {
    for_both(|codec| {
        let original = load(&clip(codec, 1, SECONDS));
        // The end is gone, and the index with it.
        let end = 2000 * CLUSTER + 1234;
        assert!(end < original.index_at());
        let parts = without_index(
            &format!("cut-{codec:?}"),
            codec,
            &original,
            &original.data[..end],
            "mp4",
            &clip(codec, 3, 6),
        );
        let whole = original.survivors(&[end..usize::MAX]);
        assert_eq!(parts, [whole], "{codec:?}");
    });
}

#[test]
fn stretches_become_separate_files() {
    for_both(|codec| {
        let original = load(&clip(codec, 1, SECONDS));
        let end = 2200 * CLUSTER;
        let (a, b) = (650 * CLUSTER, 1500 * CLUSTER);
        // The start of another video from the same phone, then plain noise.
        let mut noise = foreign(codec, 2_000_000, 100 * CLUSTER);
        noise
            .iter_mut()
            .enumerate()
            .for_each(|(i, x)| *x = x.wrapping_mul(31) ^ (i * 7) as u8);
        let data = [
            &original.data[..a],
            &foreign(codec, 0, 600 * CLUSTER),
            &original.data[a..b],
            &noise,
            &original.data[b..end],
        ];
        let parts = without_index(
            &format!("stretches-{codec:?}"),
            codec,
            &original,
            &data.concat(),
            "mp4",
            &clip(codec, 3, 6),
        );
        let survivors = original.survivors(&[a..a + 1, b..b + 1, end..usize::MAX]);
        assert_eq!(parts.len(), 3, "{codec:?}");
        assert_eq!(parts.concat(), survivors, "{codec:?}");
    });
}

#[test]
fn existing_files_are_never_replaced() {
    let original = load(&clip(Codec::H264, 1, 6));
    let mut data = original.data.clone();
    data[400 * CLUSTER..410 * CLUSTER].fill(0x33);
    let (path, folder) = broken("names", "mp4", &data);
    std::fs::write(folder.join("video_repaired.mp4"), b"mine").unwrap();
    let outcome = repair(&path, &folder, None, &Progress::default()).unwrap();
    assert_eq!(outcome.saved[0].path, folder.join("video_repaired_2.mp4"));
    assert_eq!(
        std::fs::read(folder.join("video_repaired.mp4")).unwrap(),
        b"mine"
    );

    // A cancelled repair leaves nothing behind.
    let progress = Progress::default();
    progress.cancel();
    assert_eq!(
        repair(&path, &folder, None, &progress).unwrap_err().kind(),
        std::io::ErrorKind::Interrupted
    );
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3);
}

#[test]
fn reordered_pictures_and_mono_sound() {
    let original = load(&reordered_clip(1, SECONDS));
    assert!(
        original.movie.video.frames.iter().any(|f| f.shift != 0),
        "the clip isn't reordered"
    );
    let end = original.index_at();
    let (a, b) = (end / 3, end / 3 * 2);
    let other = std::fs::read(reordered_clip(2, SECONDS)).unwrap();

    let data = [&original.data[..a], &other[..a], &original.data[a..]].concat();
    with_index("reordered", Codec::H264, &original, &data, &[a..a + 1]);

    let data = [&original.data[..a], &other[..a], &original.data[a..b]].concat();
    let parts = without_index(
        "reordered-lost",
        Codec::H264,
        &original,
        &data,
        "mp4",
        &reordered_clip(3, 6),
    );
    assert_eq!(
        parts.concat(),
        original.survivors(&[a..a + 1, b..usize::MAX])
    );
}

/// Rewrites a clip the way iPhones store theirs: a MOV file with small blocks
/// of other data between the pictures and sound.
fn as_mov(path: &Path, turns: bool) -> Vec<u8> {
    let original = load(path);
    let mut movie = original.movie.clone();
    movie.file_type = b"\0\0\0\x14ftypqt  \0\0\0\0qt  ".to_vec();
    if turns {
        let matrix = [
            0,
            1 << 16,
            0,
            -1 << 16,
            0,
            0,
            (HEIGHT as i32) << 16,
            0,
            1 << 30,
        ];
        movie.video.display[..36].copy_from_slice(&matrix.map(i32::to_be_bytes).concat());
    }
    let copy = |track: &Track| {
        let frames = track.frames.iter().map(|f| NewFrame {
            content: Content::Copy {
                offset: f.offset,
                size: f.size,
            },
            duration: f.duration,
            shift: f.shift,
            key: f.key,
        });
        frames.collect::<Vec<_>>()
    };
    let new = NewMovie {
        video: copy(&movie.video),
        audio: copy(movie.audio.as_ref().unwrap()),
        movie: &movie,
    };
    let source = FileSource::open(path).unwrap();
    let mut out = std::io::Cursor::new(Vec::new());
    new.write(&mut Reader::new(&source), &mut out, |_| true)
        .unwrap();
    let plain = out.into_inner();

    // Puts a block in front of each chunk and corrects the index.
    let index = plain.windows(4).rposition(|w| w == b"moov").unwrap() - 4;
    let mut tables = Vec::new();
    for at in (index..plain.len() - 4).filter(|&at| &plain[at..at + 4] == b"co64") {
        let count = u32::from_be_bytes(plain[at + 8..at + 12].try_into().unwrap()) as usize;
        tables.extend((0..count).map(|n| at + 12 + n * 8));
    }
    let offset = |at: usize| u64::from_be_bytes(plain[at..at + 8].try_into().unwrap()) as usize;
    let mut starts: Vec<usize> = tables.iter().map(|&at| offset(at)).collect();
    starts.sort();
    let block = |n: usize| {
        (0..70 + n * 37 % 300)
            .map(|i| (i * i * 7 + n * 13) as u8)
            .collect::<Vec<_>>()
    };
    let mut data = Vec::new();
    let mut moved = HashMap::new();
    let mut from = 0;
    for (n, &start) in starts.iter().enumerate() {
        data.extend_from_slice(&plain[from..start]);
        data.extend(block(n));
        moved.insert(start, data.len());
        from = start;
    }
    let grown = data.len() - from;
    data.extend_from_slice(&plain[from..]);
    for at in tables {
        data[at + grown..][..8].copy_from_slice(&(moved[&offset(at)] as u64).to_be_bytes());
    }
    let size = (index + grown - movie.file_type.len()) as u64;
    data[movie.file_type.len() + 8..][..8].copy_from_slice(&size.to_be_bytes());
    data
}

#[test]
fn iphone_like_mov() {
    for_both(|codec| {
        let (path, _) = broken(
            &format!("mov-{codec:?}"),
            "mov",
            &as_mov(&clip(codec, 1, SECONDS), true),
        );
        let original = load(&path);
        check_playable(&path);
        assert_eq!(check(&path, &Progress::default()).unwrap(), State::Fine);
        let (healthy, _) = broken(
            &format!("mov-clip-{codec:?}"),
            "mov",
            &as_mov(&clip(codec, 3, 6), true),
        );
        assert_eq!(Clip::open(&healthy).unwrap().unwrap().quarter_turns(), 1);

        let end = 2100 * CLUSTER;
        let a = 1000 * CLUSTER;
        let other = as_mov(&clip(codec, 2, SECONDS), true);
        let data = [
            &original.data[..a],
            &other[..300 * CLUSTER],
            &original.data[a..end],
        ]
        .concat();
        let parts = without_index(
            &format!("mov-lost-{codec:?}"),
            codec,
            &original,
            &data,
            "mov",
            &healthy,
        );
        assert_eq!(parts.len(), 2, "{codec:?}");
        assert_eq!(
            parts.concat(),
            original.survivors(&[a..a + 1, end..usize::MAX]),
            "{codec:?}"
        );
    });
}

#[test]
fn nothing_is_saved_on_the_drive_the_videos_were_lost_from() {
    let mut data = load(&clip(Codec::H264, 1, 6)).data;
    data[400 * CLUSTER..410 * CLUSTER].fill(0x33);
    let (path, folder) = broken("lost-from", "mp4", &data);
    let drive = Drive::list()
        .into_iter()
        .find(|d| d.holds(&folder).unwrap());
    let healthy = Clip::open(&clip(Codec::H264, 3, 6)).unwrap().unwrap();
    let progress = Progress::default();
    for result in [
        repair(&path, &folder, drive.as_ref(), &progress),
        salvage(&path, &healthy, 0, &folder, drive.as_ref(), &progress),
    ] {
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::Other);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    }
}

#[test]
fn the_picture_can_be_turned() {
    let original = load(&clip(Codec::H264, 1, 6));
    let (path, folder) = broken("turned", "mp4", &original.data[..1_500_000]);
    for turns in 0..4 {
        let clip = Clip::open(&clip(Codec::H264, 3, 6)).unwrap().unwrap();
        let outcome = salvage(&path, &clip, turns, &folder, None, &Progress::default()).unwrap();
        assert_eq!(
            Clip::open(&outcome.saved[0].path)
                .unwrap()
                .unwrap()
                .quarter_turns(),
            turns
        );
    }
}

#[test]
fn random_damage() {
    let original = load(&clip(Codec::H264, 1, 6));
    let clusters = original.index_at() / CLUSTER;
    let mut random = 12345u32;
    let mut below = |n: usize| {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        random as usize % n
    };
    for round in 0..8 {
        // Two gaps filled with other footage, somewhere in the middle.
        let mut gaps = [1 + below(clusters - 2), 1 + below(clusters - 2)].map(|c| c * CLUSTER);
        gaps.sort();
        let [a, b] = gaps;
        let other = |n: usize, from: usize| foreign(Codec::H264, from * CLUSTER, n * CLUSTER);
        let lost = [a..a + 1, b..b + 1];
        let data = [
            &original.data[..a],
            &other(1 + below(200), below(1000)),
            &original.data[a..b],
            &other(1 + below(200), below(1000)),
            &original.data[b..],
        ]
        .concat();
        let expected = original.survivors(&lost);
        let (path, folder) = broken(&format!("random-{round}"), "mp4", &data);
        let outcome = repair(&path, &folder, None, &Progress::default()).unwrap();
        assert_eq!(
            trace(&outcome.saved[0].path, &original),
            expected,
            "round {round}, gaps at {a} and {b}"
        );
    }
}

/// Files can hold every frame and still not play.
#[test]
fn whole_footage_in_a_broken_file() {
    let original = load(&clip(Codec::H264, 1, 6));
    let everything: Vec<usize> = (0..original.movie.video.frames.len()).collect();
    let between = original.movie.video.frames[60].offset as usize;
    let moved = [
        &original.data[..between],
        &[0xAB; 50 * CLUSTER],
        &original.data[between..],
    ]
    .concat();
    let mut no_start = original.data.clone();
    no_start[..60].fill(0xAB);
    for (name, data) in [("moved-whole", moved), ("no-start", no_start)] {
        let (path, folder) = broken(name, "mp4", &data);
        let state = check(&path, &Progress::default()).unwrap();
        assert!(
            matches!(state, State::Repairable { kept, total } if kept == total),
            "{name}: {state:?}"
        );
        let outcome = repair(&path, &folder, None, &Progress::default()).unwrap();
        let saved = &outcome.saved.first().expect("nothing was saved").path;
        assert_eq!(trace(saved, &original), everything, "{name}");
        check_playable(saved);
    }
}

#[test]
fn cancelling_while_saving_leaves_nothing() {
    let original = load(&clip(Codec::H264, 1, SECONDS));
    let mut data = original.data.clone();
    data[500 * CLUSTER..501 * CLUSTER].fill(0x33);
    let (path, folder) = broken("cancelled", "mp4", &data);
    let partial = folder.join("video_repaired.mp4.partial");
    // Saving is quick, so the cancel may come too late the first time.
    for _ in 0..20 {
        let progress = Progress::default();
        let result = std::thread::scope(|s| {
            let job = s.spawn(|| repair(&path, &folder, None, &progress));
            while !partial.exists() && !job.is_finished() {
                std::hint::spin_loop();
            }
            progress.cancel();
            job.join().unwrap()
        });
        match result {
            Ok(outcome) => std::fs::remove_file(&outcome.saved[0].path).unwrap(),
            Err(error) => {
                assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
                assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
                return;
            }
        }
    }
    panic!("never cancelled in time");
}
