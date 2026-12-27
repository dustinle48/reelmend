//! Decides whether bytes are real footage: the structure has to fit and the
//! frame has to decode, in sequence with the ones before it.

use crate::container::{Codec, Track};
use std::panic::{AssertUnwindSafe, catch_unwind};
use symphonia::core::codecs::audio::{
    AudioCodecParameters, AudioDecoder, well_known::CODEC_ID_AAC,
};
use symphonia::core::packet::PacketRef;
use symphonia::core::units::{Duration, Timestamp};
use symphonia::default::codecs::AacDecoder;

/// No phone frame comes near this. It keeps a random length from looking real.
pub const LARGEST_FRAME: usize = 16 << 20;

pub struct VideoChecker {
    codec: Codec,
    length_size: usize,
    /// Decoder settings from the index, each with its length in front.
    settings: Vec<u8>,
    decoder: Decoder,
    last: Option<Position>,
}

enum Decoder {
    H264(rust_h264::decoder::Decoder),
    Hevc(rust_h265::Decoder),
}

/// Where a picture belongs in the sequence.
#[derive(Clone, Copy, Debug)]
struct Position {
    number: u32,
    numbers: u32,
    reference: bool,
    order: i32,
}

/// What kind of data one unit inside a frame holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    /// Part of a picture. `leading` pictures need ones from before the
    /// keyframe they follow.
    Slice {
        first: bool,
        key: bool,
        leading: bool,
    },
    /// Settings, timing and similar, which come before a picture's slices.
    Before,
    /// Marks the start of a frame.
    Start,
    Other,
}

impl VideoChecker {
    pub fn new(track: &Track) -> Option<Self> {
        let (length_size, sets) = match track.codec {
            Codec::H264 => h264_settings(track.setting(b"avcC")?)?,
            Codec::Hevc => hevc_settings(track.setting(b"hvcC")?)?,
            Codec::Aac => return None,
        };
        let mut settings = Vec::new();
        for set in sets {
            settings.extend_from_slice(&(set.len() as u32).to_be_bytes()[4 - length_size..]);
            settings.extend_from_slice(set);
        }
        let decoder = Decoder::H264(rust_h264::decoder::Decoder::new());
        let mut checker = Self {
            codec: track.codec,
            length_size,
            settings,
            decoder,
            last: None,
        };
        checker.restart();
        Some(checker)
    }

    /// Forgets all earlier pictures. The next one has to be a keyframe.
    pub fn restart(&mut self) {
        self.last = None;
        self.decoder = match self.codec {
            Codec::H264 => Decoder::H264(rust_h264::decoder::Decoder::new()),
            _ => Decoder::Hevc(rust_h265::Decoder::new()),
        };
        let settings = std::mem::take(&mut self.settings);
        let _ = catch_unwind(AssertUnwindSafe(|| self.feed(&settings)));
        self.settings = settings;
    }

    pub fn length_size(&self) -> usize {
        self.length_size
    }

    /// The length of the unit starting at `data`, not counting the length field.
    pub fn unit_length(&self, data: &[u8]) -> Option<usize> {
        let field = data.get(..self.length_size)?;
        let length = field.iter().fold(0, |n, &b| (n << 8) | b as usize);
        (2..=LARGEST_FRAME).contains(&length).then_some(length)
    }

    /// What a unit holds, judging by its first bytes, or `None` if it isn't one.
    pub fn unit_kind(&self, unit: &[u8]) -> Option<Unit> {
        let (&a, &b) = (unit.first()?, unit.get(1)?);
        if a & 0x80 != 0 {
            return None;
        }
        if self.codec == Codec::H264 {
            let first = b & 0x80 != 0;
            return match (a & 31, a >> 5) {
                (1, _) => Some(Unit::Slice {
                    first,
                    key: false,
                    leading: false,
                }),
                (5, 1..) => Some(Unit::Slice {
                    first,
                    key: true,
                    leading: false,
                }),
                (6, 0) | (7 | 8, 1..) => Some(Unit::Before),
                (9, 0) => Some(Unit::Start),
                (10..=12, 0) => Some(Unit::Other),
                _ => None,
            };
        }
        // Layer 0 only, and the temporal layer is never 0.
        if a & 1 != 0 || b >> 3 != 0 || b & 7 == 0 {
            return None;
        }
        let first = unit.get(2).is_some_and(|c| c & 0x80 != 0);
        match a >> 1 {
            n @ (0..=9 | 16..=21) => Some(Unit::Slice {
                first,
                key: n >= 16,
                leading: matches!(n, 8 | 9),
            }),
            32..=34 | 39 => Some(Unit::Before),
            35 => Some(Unit::Start),
            36..=38 | 40 => Some(Unit::Other),
            _ => None,
        }
    }

    /// Splits a frame into units, or `None` if they don't fill it exactly.
    fn units<'d>(&self, frame: &'d [u8]) -> Option<Vec<(Unit, &'d [u8])>> {
        let mut units = Vec::new();
        let mut rest = frame;
        while !rest.is_empty() {
            let length = self.unit_length(rest)?;
            let unit = rest.get(self.length_size..self.length_size + length)?;
            units.push((self.unit_kind(unit)?, unit));
            rest = &rest[self.length_size + length..];
        }
        Some(units)
    }

    /// The quick check: do the parts inside the frame fit together?
    pub fn structure_fits(&self, frame: &[u8]) -> bool {
        self.has(frame, |unit| matches!(unit, Unit::Slice { .. }))
    }

    pub fn is_key(&self, frame: &[u8]) -> bool {
        self.has(frame, |unit| matches!(unit, Unit::Slice { key: true, .. }))
    }

    pub fn is_leading(&self, frame: &[u8]) -> bool {
        self.has(frame, |unit| {
            matches!(unit, Unit::Slice { leading: true, .. })
        })
    }

    fn has(&self, frame: &[u8], wanted: impl Fn(&Unit) -> bool) -> bool {
        self.units(frame)
            .is_some_and(|units| units.iter().any(|(unit, _)| wanted(unit)))
    }

    /// The full check. Gives the picture's place in display order, counted
    /// from the last keyframe, or `None` if the frame is damaged or doesn't
    /// follow from the ones before it.
    pub fn decode(&mut self, frame: &[u8]) -> Option<i32> {
        let units = self.units(frame)?;
        if units.iter().any(|(_, unit)| has_forbidden_bytes(unit)) {
            return None;
        }
        let key = self.is_key(frame);
        if self.last.is_none() && !key {
            return None;
        }
        let position = catch_unwind(AssertUnwindSafe(|| self.feed(frame))).ok()??;
        if let Some(last) = self.last.filter(|_| !key) {
            let follows = match self.codec {
                Codec::H264 => {
                    let expected = (last.number + last.reference as u32) % position.numbers;
                    position.number == expected
                }
                _ => (position.order - last.order).abs() <= 32,
            };
            if !follows {
                return None;
            }
        }
        self.last = Some(position);
        Some(position.order)
    }

    /// Runs units through the decoder. `None` unless they are one whole picture.
    fn feed(&mut self, data: &[u8]) -> Option<Position> {
        match &mut self.decoder {
            Decoder::H264(decoder) => {
                for unit in rust_h264::nal::parse_avcc(data, self.length_size) {
                    decoder.decode_nal(&unit).ok()?;
                }
                let status = decoder.picture_status();
                decoder.flush();
                status.filter(|s| s.intact).map(|s| Position {
                    number: s.frame_num,
                    numbers: s.max_frame_num.max(1),
                    reference: s.nal_ref_idc != 0,
                    order: s.pic_order_cnt,
                })
            }
            Decoder::Hevc(decoder) => {
                for unit in rust_h265::parse_hvcc(data, self.length_size as u8) {
                    decoder.decode_nal(&unit).ok()?;
                }
                decoder.flush().map(|p| Position {
                    number: 0,
                    numbers: 1,
                    reference: true,
                    order: p.pic_order_cnt,
                })
            }
        }
    }
}

/// Encoders never produce these byte sequences inside a unit.
fn has_forbidden_bytes(unit: &[u8]) -> bool {
    unit.windows(3).any(|w| w[0] == 0 && w[1] == 0 && w[2] < 3)
}

/// Length-prefixed parameter sets out of an `avcC` box.
fn h264_settings(data: &[u8]) -> Option<(usize, Vec<&[u8]>)> {
    let mut sets = Vec::new();
    let mut at = 5;
    for mask in [31, 255] {
        let count = data.get(at)? & mask;
        at += 1;
        for _ in 0..count {
            at = take_set(data, at, &mut sets)?;
        }
    }
    Some(((data.get(4)? & 3) as usize + 1, sets))
}

fn hevc_settings(data: &[u8]) -> Option<(usize, Vec<&[u8]>)> {
    let mut sets = Vec::new();
    let mut at = 23;
    for _ in 0..*data.get(22)? {
        let count = u16::from_be_bytes(data.get(at + 1..at + 3)?.try_into().unwrap());
        at += 3;
        for _ in 0..count {
            at = take_set(data, at, &mut sets)?;
        }
    }
    Some(((data.get(21)? & 3) as usize + 1, sets))
}

fn take_set<'d>(data: &'d [u8], at: usize, sets: &mut Vec<&'d [u8]>) -> Option<usize> {
    let length = u16::from_be_bytes(data.get(at..at + 2)?.try_into().unwrap()) as usize;
    sets.push(data.get(at + 2..at + 2 + length)?);
    Some(at + 2 + length)
}

pub struct SoundChecker {
    decoder: AacDecoder,
    stereo: bool,
}

impl SoundChecker {
    pub fn new(track: &Track) -> Option<Self> {
        let config = aac_config(track.setting(b"esds")?)?;
        let stereo = config.get(1)? >> 3 & 15 == 2;
        let mut parameters = AudioCodecParameters::new();
        parameters
            .for_codec(CODEC_ID_AAC)
            .with_extra_data(config.into());
        let decoder = AacDecoder::try_new(&parameters, &Default::default()).ok()?;
        Some(Self { decoder, stereo })
    }

    /// The length of the sound frame at the start of `data`, which may go on
    /// after it. The format doesn't store it; decoding shows where it ends.
    pub fn length(&mut self, data: &[u8]) -> Option<usize> {
        // The first bits say mono or stereo, and that it is the first channel.
        if data.first()? >> 1 != if self.stereo { 0x10 } else { 0 } {
            return None;
        }
        // A frame holds at most 6144 bits per channel.
        let data = &data[..data.len().min(768 * (1 + self.stereo as usize))];
        let packet = PacketRef::new(0, Timestamp::new(0), Duration::new(1024), data);
        let decoded = catch_unwind(AssertUnwindSafe(|| {
            self.decoder.decode_ref(&packet).is_ok()
        }));
        self.decoder
            .frame_length()
            .filter(|_| decoded.unwrap_or(false))
    }

    /// Whether `frame` is exactly one sound frame.
    pub fn fits(&mut self, frame: &[u8]) -> bool {
        // The decoder only looks for the end mark if something follows it.
        let padded = [frame, &[0; 4]].concat();
        self.length(&padded)
            .is_some_and(|length| padded[length..].iter().all(|&b| b == 0) && length <= frame.len())
    }

    /// A frame of silence.
    pub fn silence(&self) -> Vec<u8> {
        if self.stereo {
            vec![0x21, 0x00, 0x00, 0x00, 0x00, 0x1C]
        } else {
            vec![0, 0, 0, 0x07]
        }
    }
}

/// The decoder settings inside an `esds` box, which nests them three deep.
fn aac_config(esds: &[u8]) -> Option<&[u8]> {
    let mut rest = esds.get(4..)?;
    loop {
        let tag = *rest.first()?;
        let mut length = 0;
        let mut at = 1;
        loop {
            let byte = *rest.get(at)?;
            length = (length << 7) | (byte & 127) as usize;
            at += 1;
            if byte & 128 == 0 {
                break;
            }
        }
        rest = &rest[at..];
        match tag {
            3 => rest = rest.get(3..)?,
            4 => rest = rest.get(13..)?,
            5 => return rest.get(..length),
            _ => rest = rest.get(length..)?,
        }
    }
}
