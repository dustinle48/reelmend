//! Can the checks tell real frames from damaged ones?
mod common;
use common::*;
use reelmend::codec::{SoundChecker, VideoChecker};
use reelmend::container::{Movie, find_index};
use reelmend::source::{FileSource, Reader};
use std::time::Instant;

fn load(codec: Codec, seed: u32) -> (Movie, Vec<u8>) {
    let path = clip(codec, seed, 6);
    let source = FileSource::open(&path).unwrap();
    let movie = find_index(&mut Reader::new(&source), |_, _| Ok(true))
        .unwrap()
        .unwrap();
    (movie, std::fs::read(path).unwrap())
}

fn part(data: &[u8], frame: &reelmend::container::Frame) -> Vec<u8> {
    data[frame.offset as usize..][..frame.size as usize].to_vec()
}

fn check_video(codec: Codec) {
    let (movie, data) = load(codec, 1);
    let (_, foreign) = load(codec, 2);
    let mut checker = VideoChecker::new(&movie.video).unwrap();
    let frames = &movie.video.frames;

    let start = Instant::now();
    for (n, frame) in frames.iter().enumerate() {
        let bytes = part(&data, frame);
        assert_eq!(checker.is_key(&bytes), frame.key, "frame {n}");
        assert!(
            checker.decode(&bytes).is_some(),
            "healthy frame {n} was refused"
        );
    }
    let speed = frames.len() as f64 / start.elapsed().as_secs_f64();
    println!(
        "{codec:?}: {speed:.0} frames a second, {} keyframes",
        frames.iter().filter(|f| f.key).count()
    );

    // One frame at a time gets a block of another video over its middle.
    let mut tried = 0;
    let mut missed = 0;
    let mut key = 0;
    for (n, frame) in frames.iter().enumerate() {
        if frame.key {
            key = n;
        }
        if frame.size < 9000 || n % 3 != 0 {
            continue;
        }
        let mut bytes = part(&data, frame);
        let at = bytes.len() / 2 - 2048;
        bytes[at..at + 4096].copy_from_slice(&foreign[1_000_000 + n * 5000..][..4096]);
        checker.restart();
        for earlier in &frames[key..n] {
            assert!(checker.decode(&part(&data, earlier)).is_some());
        }
        tried += 1;
        missed += checker.decode(&bytes).is_some() as usize;
    }
    println!("{codec:?}: missed {missed} of {tried} damaged frames");
    assert!(tried > 30);
    assert!(missed * 50 <= tried, "missed {missed} of {tried}");

    // A skipped frame breaks the sequence (HEVC only shows it by its order).
    if codec == Codec::H264 {
        checker.restart();
        assert!(checker.decode(&part(&data, &frames[0])).is_some());
        assert!(checker.decode(&part(&data, &frames[2])).is_none());
    }
}

#[test]
fn h264_frames() {
    check_video(Codec::H264);
}

#[test]
fn hevc_frames() {
    check_video(Codec::Hevc);
}

#[test]
fn sound_frames() {
    let (movie, data) = load(Codec::H264, 1);
    let track = movie.audio.unwrap();
    let mut checker = SoundChecker::new(&track).unwrap();
    for (n, frame) in track.frames.iter().enumerate() {
        // What follows the frame must not matter.
        let more = &data[frame.offset as usize..][..frame.size as usize + 900];
        assert_eq!(
            checker.length(more),
            Some(frame.size as usize),
            "sound frame {n}"
        );
    }
    let silence = checker.silence();
    assert_eq!(checker.length(&silence), Some(silence.len()));

    let video = &movie.video.frames;
    let foreign = (0..20_000).filter(|n| {
        let at = video[n % video.len()].offset as usize + 40 + n / video.len();
        checker.fits(&data[at..at + 340])
    });
    let foreign = foreign.count();
    println!("sound: {foreign} of 20000 pieces of video passed as sound");
    assert!(foreign < 20);
}
