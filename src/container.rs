//! Reads and writes the parts of MP4 and MOV files a repair needs: the index
//! (`moov`) and the order the footage is stored in.

use crate::source::Reader;
use std::io::{self, Seek, SeekFrom, Write};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Codec {
    H264,
    Hevc,
    Aac,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Frame {
    pub offset: u64,
    pub size: u32,
    /// When it is decoded, in the track's time units.
    pub time: i64,
    pub duration: u32,
    /// How much later than `time` it is shown.
    pub shift: i32,
    pub key: bool,
}

#[derive(Clone, Debug)]
pub struct Track {
    pub codec: Codec,
    pub timescale: u32,
    pub language: u16,
    /// Rotation and size on screen, as stored: a 36-byte matrix, width, height.
    pub display: [u8; 44],
    /// The whole `stsd` box, which holds the decoder settings.
    pub description: Vec<u8>,
    /// Seconds to add to a frame's own time to get the time it is shown.
    pub start: f64,
    pub frames: Vec<Frame>,
}

impl Track {
    pub fn shown_at(&self, frame: &Frame) -> f64 {
        (frame.time + frame.shift as i64) as f64 / self.timescale as f64 + self.start
    }

    pub fn seconds(&self) -> f64 {
        self.frames.iter().map(|f| f.duration as f64).sum::<f64>() / self.timescale as f64
    }

    /// The contents of a box inside the description, such as `avcC`.
    pub fn setting(&self, kind: &[u8; 4]) -> Option<&[u8]> {
        let at = self.description.windows(4).position(|w| w == kind)?;
        let size = u32_at(&self.description, at.checked_sub(4)?)? as usize;
        self.description.get(at + 4..at - 4 + size)
    }
}

/// An index: everything that is not footage.
#[derive(Clone, Debug)]
pub struct Movie {
    /// The `ftyp` box, which says what kind of file it is.
    pub file_type: Vec<u8>,
    /// Seconds since 1904, as the format counts.
    pub created: u32,
    /// Boxes copied as they are: date, place, camera model.
    pub extras: Vec<Vec<u8>>,
    pub video: Track,
    pub audio: Option<Track>,
    /// The index isn't where players look for it.
    pub misplaced: bool,
    /// There is sound, but in a format this app doesn't handle.
    pub unknown_sound: bool,
}

pub fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        data.get(at..at + 4)?.try_into().unwrap(),
    ))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        data.get(at..at + 8)?.try_into().unwrap(),
    ))
}

/// The boxes in `data` as `(kind, whole box, contents)`, up to the first that
/// doesn't fit.
fn boxes(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let (header, size) = match u32_at(rest, 0)? {
            0 => (8, rest.len()),
            1 => (16, usize::try_from(u64_at(rest, 8)?).ok()?),
            size => (8, size as usize),
        };
        if size < header {
            return None;
        }
        let whole = rest.get(..size)?;
        rest = &rest[size..];
        Some((&whole[4..8], whole, &whole[header..]))
    })
}

fn find<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    let Some((first, rest)) = path.split_first() else {
        return Some(data);
    };
    let (_, _, contents) = boxes(data).find(|(kind, _, _)| kind == first)?;
    find(contents, rest)
}

/// Reads the contents of a `moov` box. `None` if it can't be used, for example
/// because it is damaged or has no video this app can handle.
pub fn parse_index(moov: &[u8]) -> Option<Movie> {
    let header = find(moov, &[b"mvhd"])?;
    let long = *header.first()? == 1;
    let movie_scale = u32_at(header, if long { 20 } else { 12 })?.max(1);
    let created = if long {
        u64_at(header, 4)? as u32
    } else {
        u32_at(header, 4)?
    };
    let (mut video, mut audio, mut unknown_sound) = (None::<Track>, None, false);
    for (kind, _, contents) in boxes(moov) {
        if kind != b"trak" {
            continue;
        }
        let handler = find(contents, &[b"mdia", b"hdlr"]).and_then(|h| h.get(8..12));
        match handler {
            Some(b"vide") => {
                let track = parse_track(contents, movie_scale);
                if let Some(track) = track.filter(|t| t.codec != Codec::Aac)
                    && video
                        .as_ref()
                        .is_none_or(|v| v.frames.len() < track.frames.len())
                {
                    video = Some(track);
                }
            }
            Some(b"soun") if audio.is_none() => {
                audio = parse_track(contents, movie_scale).filter(|t| t.codec == Codec::Aac);
                unknown_sound |= audio.is_none();
            }
            _ => {}
        }
    }
    let extras = boxes(moov)
        .filter(|(kind, _, _)| *kind == b"udta" || *kind == b"meta")
        .map(|(_, whole, _)| whole.to_vec())
        .collect();
    Some(Movie {
        file_type: Vec::new(),
        misplaced: false,
        created,
        extras,
        video: video.filter(|v| !v.frames.is_empty())?,
        unknown_sound: unknown_sound && audio.is_none(),
        audio,
    })
}

fn parse_track(trak: &[u8], movie_scale: u32) -> Option<Track> {
    let header = find(trak, &[b"tkhd"])?;
    let media = find(trak, &[b"mdia", b"mdhd"])?;
    let long = *media.first()? == 1;
    let timescale = u32_at(media, if long { 20 } else { 12 })?;
    let language = media.get(if long { 32..34 } else { 20..22 })?;
    let table = find(trak, &[b"mdia", b"minf", b"stbl"])?;
    let (_, description, _) = boxes(table).find(|(kind, _, _)| kind == b"stsd")?;
    let codec = match description.get(20..24)? {
        b"avc1" | b"avc3" => Codec::H264,
        b"hvc1" | b"hev1" => Codec::Hevc,
        b"mp4a" => Codec::Aac,
        _ => return None,
    };
    if timescale == 0 {
        return None;
    }

    // An edit list says what part of the track is shown, and when.
    let mut start = 0.0;
    if let Some(edits) = find(trak, &[b"edts", b"elst"]) {
        let long = *edits.first()? == 1;
        let entry = if long { 20 } else { 12 };
        for n in 0..u32_at(edits, 4)? as usize {
            let at = 8 + n * entry;
            let (length, from) = if long {
                (u64_at(edits, at)?, u64_at(edits, at + 8)? as i64)
            } else {
                (
                    u32_at(edits, at)? as u64,
                    u32_at(edits, at + 4)? as i32 as i64,
                )
            };
            if from >= 0 {
                start -= from as f64 / timescale as f64;
                break;
            }
            start += length as f64 / movie_scale as f64;
        }
    }

    Some(Track {
        codec,
        timescale,
        language: u16::from_be_bytes(language.try_into().unwrap()),
        display: header
            .get(header.len().checked_sub(44)?..)?
            .try_into()
            .unwrap(),
        description: description.to_vec(),
        start,
        frames: parse_frames(table)?,
    })
}

/// Turns the index's compact tables into one entry per frame.
fn parse_frames(table: &[u8]) -> Option<Vec<Frame>> {
    const MOST: usize = 50_000_000;
    let list = |kind: &[u8; 4], skip: usize, width: usize| -> Option<Vec<u32>> {
        let data = find(table, &[kind])?;
        let count = (u32_at(data, 4 + skip)? as usize).checked_mul(width)?;
        let values = data.get(8 + skip..)?.get(..count.checked_mul(4)?)?;
        Some(
            values
                .chunks_exact(4)
                .map(|v| u32::from_be_bytes(v.try_into().unwrap()))
                .collect(),
        )
    };

    let sizes = match u32_at(find(table, &[b"stsz"])?, 4)? {
        0 => list(b"stsz", 4, 1)?,
        size => {
            let count = u32_at(find(table, &[b"stsz"])?, 8)? as usize;
            vec![size; (count <= MOST).then_some(count)?]
        }
    };
    let chunks: Vec<u64> = match list(b"stco", 0, 1) {
        Some(offsets) => offsets.into_iter().map(u64::from).collect(),
        None => list(b"co64", 0, 2)?
            .chunks(2)
            .map(|v| ((v[0] as u64) << 32) | v[1] as u64)
            .collect(),
    };

    // Runs of chunks with the same number of frames each.
    let runs = list(b"stsc", 0, 3)?;
    let mut offsets = Vec::with_capacity(sizes.len());
    for (n, run) in runs.chunks(3).enumerate() {
        let last = runs
            .get((n + 1) * 3)
            .map_or(chunks.len(), |&next| next.saturating_sub(1) as usize);
        for chunk in chunks.get((run[0] as usize).checked_sub(1)?..last)? {
            let mut offset = *chunk;
            for _ in 0..run[1] {
                let Some(&size) = sizes.get(offsets.len()) else {
                    break;
                };
                offsets.push(offset);
                offset = offset.checked_add(size as u64)?;
            }
        }
    }
    if offsets.len() != sizes.len() {
        return None;
    }

    let expand = |pairs: Vec<u32>| {
        pairs
            .chunks(2)
            .flat_map(|p| std::iter::repeat_n(p[1], p[0] as usize))
            .take(sizes.len())
            .collect::<Vec<_>>()
    };
    let durations = expand(list(b"stts", 0, 2)?);
    let shifts = list(b"ctts", 0, 2).map(expand).unwrap_or_default();
    let keys = list(b"stss", 0, 1);
    let mut keys = keys.map(|k| k.into_iter().peekable());
    let mut time = 0;
    let frames = sizes
        .iter()
        .zip(offsets)
        .enumerate()
        .map(|(n, (&size, offset))| {
            let duration = durations.get(n).copied().unwrap_or(0);
            let frame = Frame {
                offset,
                size,
                time,
                duration,
                shift: shifts.get(n).copied().unwrap_or(0) as i32,
                key: keys
                    .as_mut()
                    .is_none_or(|k| k.next_if(|&k| k as usize == n + 1).is_some()),
            };
            time += duration as i64;
            frame
        });
    Some(frames.collect())
}

/// Looks for the index: first where it should be, then anywhere in the file.
/// `fits` decides whether an index found elsewhere belongs to this file.
pub fn find_index(
    reader: &mut Reader,
    mut fits: impl FnMut(&mut Reader, &Movie) -> io::Result<bool>,
) -> io::Result<Option<Movie>> {
    const LARGEST: u64 = 1 << 28;
    let file_type = match reader.up_to(0, 256)? {
        head if head.get(4..8) == Some(b"ftyp") => head
            .get(..u32_at(head, 0).unwrap() as usize)
            .unwrap_or(&[])
            .to_vec(),
        _ => b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom".to_vec(),
    };

    let mut at = 0;
    while let Some(header) = reader.bytes(at, 16)? {
        let (start, size) = match u32_at(header, 0).unwrap() {
            1 => (16, u64_at(header, 8).unwrap()),
            size => (8, size as u64),
        };
        if &header[4..8] == b"moov" && (start..LARGEST).contains(&size) {
            let contents = reader.bytes(at + start, (size - start) as usize)?;
            if let Some(movie) = contents.and_then(parse_index) {
                return Ok(Some(Movie { file_type, ..movie }));
            }
        }
        match at.checked_add(size) {
            Some(next) if size >= start => at = next,
            _ => break,
        }
    }

    // Not there. Undeleted files can have it further along than it should be.
    const STEP: usize = 1 << 20;
    let mut at = 0;
    while at < reader.size() {
        let block = reader.up_to(at, STEP + 7)?;
        let hits: Vec<u64> = block
            .windows(8)
            .enumerate()
            .filter(|(_, w)| &w[4..] == b"moov")
            .map(|(n, _)| at + n as u64)
            .collect();
        for hit in hits {
            let size = u32_at(reader.up_to(hit, 4)?, 0).unwrap() as u64;
            if !(8..LARGEST).contains(&size) {
                continue;
            }
            let contents = reader.bytes(hit + 8, (size - 8) as usize)?;
            if let Some(movie) = contents.and_then(parse_index)
                && fits(reader, &movie)?
            {
                return Ok(Some(Movie {
                    file_type,
                    misplaced: true,
                    ..movie
                }));
            }
        }
        at += STEP as u64;
    }
    Ok(None)
}

/// Where a frame of a new file comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Copy { offset: u64, size: u32 },
    New(Vec<u8>),
}

#[derive(Clone, Debug)]
pub struct NewFrame {
    pub content: Content,
    pub duration: u32,
    pub shift: i32,
    pub key: bool,
}

/// A new file: `movie` gives the settings, the frames replace its own.
pub struct NewMovie<'a> {
    pub movie: &'a Movie,
    pub video: Vec<NewFrame>,
    pub audio: Vec<NewFrame>,
}

/// Time units per second for the whole file (each track also has its own).
const MOVIE_SCALE: u32 = 90_000;

impl NewMovie<'_> {
    /// Writes the file. `progress` gets the share done and returns false to stop.
    pub fn write(
        &self,
        reader: &mut Reader,
        out: &mut (impl Write + Seek),
        mut progress: impl FnMut(f32) -> bool,
    ) -> io::Result<()> {
        out.write_all(&self.movie.file_type)?;
        let media = self.movie.file_type.len() as u64;
        out.write_all(&[0, 0, 0, 1, b'm', b'd', b'a', b't', 0, 0, 0, 0, 0, 0, 0, 0])?;
        let mut at = media + 16;

        // Picture and sound take turns, about half a second each.
        let tracks = [
            (&self.video, Some(&self.movie.video)),
            (&self.audio, self.movie.audio.as_ref()),
        ];
        let mut chunks = [Vec::new(), Vec::new()];
        let mut done = [0, 0];
        let mut clock = 0.0;
        while done[0] < self.video.len() || done[1] < self.audio.len() {
            clock += 0.5;
            for (n, (frames, track)) in tracks.iter().enumerate() {
                let Some(track) = track else { continue };
                let (first, begin) = (done[n], at);
                let mut time: f64 = chunks[n].iter().map(|c: &Chunk| c.seconds).sum();
                let before = time;
                while let Some(frame) = frames.get(done[n]).filter(|_| time < clock) {
                    match &frame.content {
                        Content::Copy { offset, size } => {
                            let data = reader.bytes(*offset, *size as usize)?;
                            out.write_all(data.ok_or(io::ErrorKind::UnexpectedEof)?)?;
                            at += *size as u64;
                        }
                        Content::New(data) => {
                            out.write_all(data)?;
                            at += data.len() as u64;
                        }
                    }
                    time += frame.duration as f64 / track.timescale as f64;
                    done[n] += 1;
                }
                if done[n] > first {
                    chunks[n].push(Chunk {
                        offset: begin,
                        frames: done[n] - first,
                        seconds: time - before,
                    });
                }
            }
            let share = (done[0] + done[1]) as f32 / (self.video.len() + self.audio.len()) as f32;
            if !progress(share) {
                return Err(io::ErrorKind::Interrupted.into());
            }
        }

        out.write_all(&self.index(&chunks))?;
        out.seek(SeekFrom::Start(media + 8))?;
        out.write_all(&(at - media).to_be_bytes())?;
        out.seek(SeekFrom::End(0))?;
        Ok(())
    }

    fn index(&self, chunks: &[Vec<Chunk>; 2]) -> Vec<u8> {
        let created = self.movie.created;
        let mut tracks = vec![track_box(
            1,
            created,
            &self.movie.video,
            &self.video,
            &chunks[0],
        )];
        if let Some(audio) = self.movie.audio.as_ref().filter(|_| !self.audio.is_empty()) {
            tracks.push(track_box(2, created, audio, &self.audio, &chunks[1]));
        }
        let length = tracks.iter().map(|t| t.1).max().unwrap();
        let header = [
            &words(&[
                0,
                created,
                created,
                MOVIE_SCALE,
                length,
                0x0001_0000,
                0x0100_0000,
                0,
                0,
            ])[..],
            &PLAIN_MATRIX,
            &words(&[0, 0, 0, 0, 0, 0, 3]),
        ];
        let mut parts = vec![new_box(b"mvhd", &header.concat())];
        parts.extend(tracks.into_iter().map(|t| t.0));
        parts.extend(self.movie.extras.iter().cloned());
        new_box(b"moov", &parts.concat())
    }
}

struct Chunk {
    offset: u64,
    frames: usize,
    seconds: f64,
}

const PLAIN_MATRIX: [u8; 36] = {
    let mut matrix = [0; 36];
    matrix[1] = 1;
    matrix[17] = 1;
    matrix[32] = 0x40;
    matrix
};

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn new_box(kind: &[u8; 4], contents: &[u8]) -> Vec<u8> {
    [
        &(contents.len() as u32 + 8).to_be_bytes()[..],
        kind,
        contents,
    ]
    .concat()
}

/// A table box: version and flags, the number of entries, the entries.
fn table_box(kind: &[u8; 4], version: u32, entries: usize, values: &[u32]) -> Vec<u8> {
    new_box(
        kind,
        &[words(&[version << 24, entries as u32]), words(values)].concat(),
    )
}

/// Packs repeated values as (count, value) pairs.
fn pack(values: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut pairs: Vec<u32> = Vec::new();
    for value in values {
        match pairs.as_mut_slice() {
            [.., count, last] if *last == value => *count += 1,
            _ => pairs.extend([1, value]),
        }
    }
    pairs
}

/// A `trak` box and the length of the track in movie time units.
fn track_box(
    id: u32,
    created: u32,
    track: &Track,
    frames: &[NewFrame],
    chunks: &[Chunk],
) -> (Vec<u8>, u32) {
    let sound = track.codec == Codec::Aac;
    let length: u64 = frames.iter().map(|f| f.duration as u64).sum();
    let shown = (length as f64 / track.timescale as f64 * MOVIE_SCALE as f64) as u32;

    // Playback starts at the first picture shown, not at time zero.
    let mut time = 0i64;
    let first_shown = frames.iter().map(|f| {
        let shown = time + f.shift as i64;
        time += f.duration as i64;
        shown
    });
    let first_shown = first_shown.min().unwrap_or(0).max(0) as u32;

    let header = [
        &words(&[
            7,
            created,
            created,
            id,
            0,
            shown,
            0,
            0,
            0,
            if sound { 0x0100_0000 } else { 0 },
        ])[..],
        &track.display,
    ];
    let edits = table_box(b"elst", 0, 1, &[shown, first_shown, 0x0001_0000]);
    let language = (track.language as u32) << 16;
    let media = words(&[
        0,
        created,
        created,
        track.timescale,
        length as u32,
        language,
    ]);
    let handler: &[u8] = if sound { b"soun" } else { b"vide" };
    let handler = [&[0; 8], handler, &[0; 13]].concat();
    let kind_header = if sound {
        new_box(b"smhd", &[0; 8])
    } else {
        new_box(b"vmhd", &words(&[1, 0, 0]))
    };
    let location = new_box(
        b"dref",
        &[words(&[0, 1]), new_box(b"url ", &words(&[1]))].concat(),
    );

    let mut runs: Vec<u32> = Vec::new();
    for (n, chunk) in chunks.iter().enumerate() {
        if runs.len() < 3 || runs[runs.len() - 2] != chunk.frames as u32 {
            runs.extend([n as u32 + 1, chunk.frames as u32, 1]);
        }
    }
    let durations = pack(frames.iter().map(|f| f.duration));
    let shifts = pack(frames.iter().map(|f| f.shift as u32));
    let sizes: Vec<u32> = frames
        .iter()
        .map(|f| match &f.content {
            Content::Copy { size, .. } => *size,
            Content::New(data) => data.len() as u32,
        })
        .collect();
    let offsets: Vec<u32> = chunks
        .iter()
        .flat_map(|c| [(c.offset >> 32) as u32, c.offset as u32])
        .collect();
    let mut table = vec![
        track.description.clone(),
        table_box(b"stts", 0, durations.len() / 2, &durations),
    ];
    if frames.iter().any(|f| f.shift != 0) {
        let version = frames.iter().any(|f| f.shift < 0) as u32;
        table.push(table_box(b"ctts", version, shifts.len() / 2, &shifts));
    }
    if !sound {
        let keys: Vec<u32> = (1..)
            .zip(frames)
            .filter(|(_, f)| f.key)
            .map(|(n, _)| n)
            .collect();
        table.push(table_box(b"stss", 0, keys.len(), &keys));
    }
    table.push(table_box(b"stsc", 0, runs.len() / 3, &runs));
    table.push(new_box(
        b"stsz",
        &[words(&[0, 0, sizes.len() as u32]), words(&sizes)].concat(),
    ));
    table.push(table_box(b"co64", 0, chunks.len(), &offsets));

    let info = [
        kind_header,
        new_box(b"dinf", &location),
        new_box(b"stbl", &table.concat()),
    ];
    let media = [
        new_box(b"mdhd", &media),
        new_box(b"hdlr", &handler),
        new_box(b"minf", &info.concat()),
    ];
    let parts = [
        new_box(b"tkhd", &header.concat()),
        new_box(b"edts", &edits),
        new_box(b"mdia", &media.concat()),
    ];
    (new_box(b"trak", &parts.concat()), shown)
}
