//! Test clips made and played back by Windows' own Media Foundation, so the
//! tests don't depend on the code they check.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{GUID, HSTRING, Result};

pub const WIDTH: usize = 1280;
pub const HEIGHT: usize = 720;
pub const FPS: usize = 30;
pub const SAMPLE_RATE: usize = 48000;
const SECOND: i64 = 10_000_000;

pub use reelmend::container::Codec;

/// A healthy clip with moving pictures and sound. The same arguments always
/// give the same content; the file is made once and kept under `target`.
pub fn clip(codec: Codec, seed: u32, seconds: usize) -> PathBuf {
    make(codec, seed, seconds, false)
}

/// Like `clip`, but with one sound channel and with pictures stored in
/// another order than they are shown, made by Windows' own H.264 encoder.
#[allow(dead_code)]
pub fn reordered_clip(seed: u32, seconds: usize) -> PathBuf {
    make(Codec::H264, seed, seconds, true)
}

fn make(codec: Codec, seed: u32, seconds: usize, reordered: bool) -> PathBuf {
    static MAKING: Mutex<()> = Mutex::new(());
    let _guard = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/clips");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!(
        "{codec:?}{}-{seed}-{seconds}s.mp4",
        if reordered { "-reordered" } else { "" }
    ));
    if !path.exists() {
        // Written under another name so that a stopped run leaves no half clip.
        let partial = dir.join(format!(
            "{}-{codec:?}-{seed}-{reordered}.tmp.mp4",
            std::process::id()
        ));
        unsafe { encode(&partial, codec, seed, seconds, reordered) }
            .expect("Windows could not make the clip");
        std::fs::rename(&partial, &path).unwrap();
    }
    path
}

fn pair(high: usize, low: usize) -> u64 {
    ((high as u64) << 32) | low as u64
}

unsafe fn video_type(subtype: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(WIDTH, HEIGHT))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(FPS, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(t)
    }
}

unsafe fn audio_type(subtype: &GUID, channels: u32) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE as u32)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
        Ok(t)
    }
}

unsafe fn write(
    writer: &IMFSinkWriter,
    stream: u32,
    data: &[u8],
    time: i64,
    length: i64,
) -> Result<()> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(data.len() as u32)?;
        let mut target = std::ptr::null_mut();
        buffer.Lock(&mut target, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(data.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(time)?;
        sample.SetSampleDuration(length)?;
        writer.WriteSample(stream, &sample)
    }
}

unsafe fn encode(
    path: &Path,
    codec: Codec,
    seed: u32,
    seconds: usize,
    reordered: bool,
) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.unwrap();
        attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, !reordered as u32)?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &attributes)?;

        let video = video_type(match codec {
            Codec::H264 => &MFVideoFormat_H264,
            _ => &MFVideoFormat_HEVC,
        })?;
        video.SetUINT32(&MF_MT_AVG_BITRATE, 8_000_000)?;
        if codec == Codec::H264 {
            video.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        }
        let picture = writer.AddStream(&video)?;
        let mut settings = None;
        MFCreateAttributes(&mut settings, 1)?;
        let settings = settings.unwrap();
        settings.SetUINT32(&CODECAPI_AVEncMPVGOPSize, FPS as u32)?;
        if reordered {
            settings.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 2)?;
        }
        writer.SetInputMediaType(picture, &video_type(&MFVideoFormat_NV12)?, &settings)?;

        let channels = if reordered { 1 } else { 2 };
        let audio = audio_type(&MFAudioFormat_AAC, channels)?;
        audio.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 16000)?;
        let sound = writer.AddStream(&audio)?;
        writer.SetInputMediaType(sound, &audio_type(&MFAudioFormat_PCM, channels)?, None)?;

        writer.BeginWriting()?;
        let mut random = seed.wrapping_mul(0x9E37_79B9) | 1;
        let mut noise = move || {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            random
        };
        for n in 0..seconds * FPS {
            write(
                &writer,
                picture,
                &nv12(n, seed, &mut noise),
                n as i64 * SECOND / FPS as i64,
                SECOND / FPS as i64,
            )?;
            let per_frame = SAMPLE_RATE / FPS;
            let pcm: Vec<u8> = (n * per_frame..(n + 1) * per_frame)
                .flat_map(|i| {
                    let t = i as f32 / SAMPLE_RATE as f32;
                    let tone = (t
                        * (300.0 + 40.0 * seed as f32)
                        * (1.0 + (t * 0.7).sin() * 0.2)
                        * std::f32::consts::TAU)
                        .sin();
                    let left = (tone * 9000.0) as i16 + (noise() % 1500) as i16;
                    let right = (tone * 6000.0) as i16 + (noise() % 900) as i16;
                    [left.to_le_bytes(), right.to_le_bytes()]
                        .concat()
                        .into_iter()
                        .take(2 * channels as usize)
                })
                .collect();
            write(
                &writer,
                sound,
                &pcm,
                n as i64 * SECOND / FPS as i64,
                SECOND / FPS as i64,
            )?;
        }
        writer.Finalize()
    }
}

/// A picture with a moving texture and some noise, so frames have realistic sizes.
fn nv12(n: usize, seed: u32, noise: &mut impl FnMut() -> u32) -> Vec<u8> {
    let mut data = vec![128u8; WIDTH * HEIGHT * 3 / 2];
    let (dx, dy) = (n * (2 + seed as usize % 3), n * (1 + seed as usize % 2));
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (u, v) = (x + dx, y + dy + seed as usize * 37);
            data[y * WIDTH + x] =
                (40 + ((u * v / 97) & 63) + (((u / 16) ^ (v / 16)) & 1) * 80) as u8;
        }
    }
    for _ in 0..6000 {
        let at = noise() as usize % (WIDTH * HEIGHT);
        data[at] = noise() as u8;
    }
    for at in (WIDTH * HEIGHT..data.len()).step_by(2) {
        data[at] = 100 + ((at / 64 + n + seed as usize * 11) % 56) as u8;
    }
    data
}

/// What Windows' player engine got out of a file. Times are in seconds.
#[derive(Debug, Default)]
pub struct Played {
    pub video_frames: usize,
    pub video_end: f64,
    pub audio_end: f64,
    /// Largest step between the times of neighbouring pictures.
    pub largest_step: f64,
}

/// Plays a whole file with Windows' own decoders.
pub fn play(path: &Path) -> Result<Played> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
        let mut played = Played::default();
        for (stream, major, subtype) in [
            (
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                MFMediaType_Video,
                MFVideoFormat_NV12,
            ),
            (
                MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32,
                MFMediaType_Audio,
                MFAudioFormat_PCM,
            ),
        ] {
            let wanted = MFCreateMediaType()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &major)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
            reader.SetCurrentMediaType(stream, None, &wanted)?;
            let mut last = None;
            loop {
                let (mut flags, mut time, mut sample) = (0, 0, None);
                reader.ReadSample(
                    stream,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                )?;
                if let Some(sample) = sample {
                    let end =
                        (time + sample.GetSampleDuration().unwrap_or(0)) as f64 / SECOND as f64;
                    if major == MFMediaType_Video {
                        let time = time as f64 / SECOND as f64;
                        if let Some(last) = last {
                            played.largest_step = played.largest_step.max(time - last);
                        }
                        last = Some(time);
                        played.video_frames += 1;
                        played.video_end = played.video_end.max(end);
                    } else {
                        played.audio_end = played.audio_end.max(end);
                    }
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
            }
        }
        Ok(played)
    }
}
