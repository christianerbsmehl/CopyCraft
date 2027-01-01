use std::path::Path;

use copycraft_core::{
    Lba, Session, SplitMix64, Toc, TocTrack, TrackKind, BYTES_PER_SAMPLE, SAMPLES_PER_SECTOR,
    SECTOR_BYTES,
};
use copycraft_drive::{
    codes,
    qchannel::{crc16, LEAD_OUT_TRACK},
    Q_BYTES,
};

use crate::{Content, DiscSpec, SpecError};

/// How far behind the lead-out the simulated disc still has content.
pub const SECTORS_BEYOND_LEAD_OUT: i32 = 6750;
/// Sectors between the end of the audio session and a following data session.
const SESSION_GAP: i32 = 11_400;

#[derive(Clone, Debug)]
struct Track {
    number: u8,
    session: u8,
    /// Start of index 0.
    pregap: i32,
    /// Start of index 1.
    start: i32,
    end: i32,
    indexes: Vec<i32>,
    data: bool,
    control: u8,
    isrc: Option<String>,
}

#[derive(Clone, Debug)]
enum Source {
    Noise,
    Silence,
    Tone(i64),
    Pattern(i64),
    Wav(Vec<u8>),
}

#[derive(Clone, Debug)]
struct Stretch {
    from: i32,
    to: i32,
    source: Source,
}

/// The true content of the disc: what a perfect drive with offset 0 would deliver.
#[derive(Clone, Debug)]
pub struct Disc {
    seed: u64,
    toc: Toc,
    tracks: Vec<Track>,
    stretches: Vec<Stretch>,
    outside: Source,
    mcn: Option<String>,
}

impl Disc {
    pub fn new(spec: &DiscSpec, seed: u64) -> Result<Self, SpecError> {
        if spec.mcn.as_deref().is_some_and(|c| !codes::is_valid_mcn(c)) {
            return Err(SpecError::Invalid("the MCN of the disc is not valid"));
        }
        let mut tracks: Vec<Track> = Vec::new();
        let mut stretches = Vec::new();
        let mut at = 0i32;
        let mut session = 1;
        for (track, number) in spec.tracks.iter().zip(1u8..) {
            if track
                .isrc
                .as_deref()
                .is_some_and(|c| !codes::is_valid_isrc(c))
            {
                return Err(SpecError::Invalid("an ISRC of the disc is not valid"));
            }
            if track.data && tracks.last().is_some_and(|before| !before.data) {
                at += SESSION_GAP;
                session += 1;
            }
            let pregap = at;
            let start = pregap + track.pregap as i32;
            let end = start + track.sectors as i32;
            stretches.push(Stretch {
                from: pregap,
                to: start,
                source: Source::load(&track.pregap_content)?,
            });
            stretches.push(Stretch {
                from: start,
                to: end,
                source: Source::load(&track.content)?,
            });
            let control = u8::from(track.pre_emphasis)
                | u8::from(track.copy_permitted) << 1
                | u8::from(track.data) << 2;
            tracks.push(Track {
                number,
                session,
                pregap,
                start,
                end,
                indexes: track.indexes.iter().map(|&i| start + i as i32).collect(),
                data: track.data,
                control,
                isrc: track.isrc.clone(),
            });
            at = end;
        }
        let toc_tracks = tracks
            .iter()
            .map(|track| TocTrack {
                number: track.number,
                session: track.session,
                start: Lba(track.start),
                kind: if track.data {
                    TrackKind::Data
                } else {
                    TrackKind::Audio
                },
                pre_emphasis: track.control & 0b101 == 0b001,
                copy_permitted: track.control & 0b010 != 0,
            })
            .collect();
        let sessions = (1..=session)
            .filter_map(|number| {
                let last = tracks.iter().rfind(|track| track.session == number)?;
                Some(Session {
                    number,
                    lead_out: Lba(last.end),
                })
            })
            .collect();
        Ok(Self {
            seed,
            toc: Toc::new(toc_tracks, sessions)?,
            tracks,
            stretches,
            outside: Source::load(&spec.outside)?,
            mcn: spec.mcn.clone(),
        })
    }

    pub fn toc(&self) -> &Toc {
        &self.toc
    }

    pub fn mcn(&self) -> Option<&str> {
        self.mcn.as_deref()
    }

    pub fn isrc(&self, track: u8) -> Option<&str> {
        self.tracks
            .iter()
            .find(|t| t.number == track)
            .and_then(|t| t.isrc.as_deref())
    }

    /// True content of one sector, also outside the program area.
    pub fn sector(&self, lba: i32) -> [u8; SECTOR_BYTES] {
        let mut data = [0u8; SECTOR_BYTES];
        let stretch = self
            .stretches
            .iter()
            .find(|stretch| (stretch.from..stretch.to).contains(&lba));
        match stretch {
            Some(stretch) => {
                stretch
                    .source
                    .fill(self.seed, lba, i64::from(lba - stretch.from), &mut data)
            }
            None => self.outside.fill(self.seed, lba, i64::from(lba), &mut data),
        }
        data
    }

    /// True content of `count` samples from sample `start`.
    pub fn samples(&self, start: i64, count: usize) -> Vec<u8> {
        let per_sector = SAMPLES_PER_SECTOR as i64;
        let first = start.div_euclid(per_sector);
        let skip = start.rem_euclid(per_sector) as usize * BYTES_PER_SAMPLE;
        let length = count * BYTES_PER_SAMPLE;
        let mut bytes = Vec::with_capacity(skip + length + SECTOR_BYTES);
        let mut lba = first as i32;
        while bytes.len() < skip + length {
            bytes.extend(self.sector(lba));
            lba += 1;
        }
        bytes.drain(..skip);
        bytes.truncate(length);
        bytes
    }

    pub(crate) fn is_data(&self, lba: i32) -> bool {
        self.track_at(lba).is_some_and(|track| track.data)
    }

    /// End of the program area that contains `lba` or lies before it.
    pub(crate) fn lead_out_before(&self, lba: i32) -> Option<i32> {
        if self.track_at(lba).is_some() {
            return None;
        }
        self.tracks
            .iter()
            .rfind(|track| track.end <= lba)
            .map(|track| track.end)
    }

    fn track_at(&self, lba: i32) -> Option<&Track> {
        self.tracks
            .iter()
            .find(|track| (track.pregap..track.end).contains(&lba))
    }

    /// Control, track, index and time within the track.
    pub(crate) fn place(&self, lba: i32) -> (u8, u8, u8, i32) {
        match self.track_at(lba) {
            Some(track) if lba < track.start => (track.control, track.number, 0, track.start - lba),
            Some(track) => {
                let later = track.indexes.iter().filter(|&&start| start <= lba).count();
                (
                    track.control,
                    track.number,
                    1 + later as u8,
                    lba - track.start,
                )
            }
            None if lba < 0 => {
                let first = &self.tracks[0];
                (first.control, first.number, 0, first.start - lba)
            }
            None => {
                let end = self.lead_out_before(lba).unwrap_or(0);
                (0, LEAD_OUT_TRACK, 1, lba - end)
            }
        }
    }

    /// Formatted Q data: position, and in two of a hundred sectors the codes.
    pub(crate) fn q(&self, lba: i32) -> [u8; Q_BYTES] {
        let (control, track, index, relative) = self.place(lba);
        let mut raw = [0u8; Q_BYTES];
        raw[0] = control << 4;
        let isrc = self.isrc(track);
        match (lba.rem_euclid(100), &self.mcn, isrc) {
            (98, Some(mcn), _) => {
                raw[0] |= 2;
                pack_digits(mcn, &mut raw[1..8]);
                raw[9] = to_bcd(((lba + 150).rem_euclid(75)) as u8);
            }
            (99, _, Some(isrc)) => {
                raw[0] |= 3;
                pack_isrc(isrc, &mut raw[1..9]);
                raw[9] = to_bcd(((lba + 150).rem_euclid(75)) as u8);
            }
            _ => {
                raw[0] |= 1;
                raw[1] = if track == LEAD_OUT_TRACK {
                    track
                } else {
                    to_bcd(track)
                };
                raw[2] = to_bcd(index);
                raw[3..6].copy_from_slice(&time(relative));
                raw[7..10].copy_from_slice(&time(lba + 150));
            }
        }
        seal_q(&mut raw);
        raw
    }
}

/// Puts the right checksum behind changed Q data.
pub(crate) fn seal_q(raw: &mut [u8; Q_BYTES]) {
    let crc = crc16(&raw[..10]);
    raw[10..12].copy_from_slice(&crc.to_be_bytes());
}

pub(crate) fn time(frames: i32) -> [u8; 3] {
    let frames = frames.rem_euclid(100 * 60 * 75);
    [
        to_bcd((frames / 4500) as u8),
        to_bcd((frames / 75 % 60) as u8),
        to_bcd((frames % 75) as u8),
    ]
}

fn to_bcd(value: u8) -> u8 {
    value / 10 * 16 + value % 10
}

fn pack_digits(digits: &str, out: &mut [u8]) {
    for (n, digit) in digits.bytes().enumerate() {
        out[n / 2] |= (digit - b'0') << if n % 2 == 0 { 4 } else { 0 };
    }
}

pub(crate) fn pack_isrc(isrc: &str, out: &mut [u8]) {
    let mut packed = 0u32;
    for byte in isrc.bytes().take(5) {
        let six_bits = if byte.is_ascii_digit() {
            byte - b'0'
        } else {
            byte - b'A' + 0x11
        };
        packed = packed << 6 | u32::from(six_bits);
    }
    out[..4].copy_from_slice(&(packed << 2).to_be_bytes());
    pack_digits(&isrc[5..], &mut out[4..]);
}

impl Source {
    fn load(content: &Content) -> Result<Self, SpecError> {
        let period = |samples: u32| {
            if samples < 2 {
                return Err(SpecError::Invalid("a period needs at least 2 samples"));
            }
            Ok(i64::from(samples))
        };
        Ok(match content {
            Content::Noise => Self::Noise,
            Content::Silence => Self::Silence,
            Content::Tone { period: samples } => Self::Tone(period(*samples)?),
            Content::Pattern { period: samples } => Self::Pattern(period(*samples)?),
            Content::Wav { path } => Self::Wav(read_wav(path)?),
        })
    }

    /// `within` counts sectors from the start of the stretch.
    fn fill(&self, seed: u64, lba: i32, within: i64, out: &mut [u8; SECTOR_BYTES]) {
        let first = within * SAMPLES_PER_SECTOR as i64;
        match self {
            Self::Silence => {}
            Self::Noise => {
                let mut rng = SplitMix64::keyed(seed, &[lba as u64]);
                for chunk in out.as_chunks_mut::<8>().0 {
                    chunk.copy_from_slice(&rng.next_u64().to_le_bytes());
                }
            }
            Self::Tone(period) => {
                for (n, sample) in out
                    .as_chunks_mut::<BYTES_PER_SAMPLE>()
                    .0
                    .iter_mut()
                    .enumerate()
                {
                    let level = wave((first + n as i64).rem_euclid(*period), *period);
                    sample[..2].copy_from_slice(&level.to_le_bytes());
                    sample[2..].copy_from_slice(&level.to_le_bytes());
                }
            }
            Self::Pattern(period) => {
                for (n, sample) in out
                    .as_chunks_mut::<BYTES_PER_SAMPLE>()
                    .0
                    .iter_mut()
                    .enumerate()
                {
                    let phase = (first + n as i64).rem_euclid(*period) as u64;
                    let value = SplitMix64::keyed(seed, &[phase, *period as u64]).next_u64();
                    sample.copy_from_slice(&(value as u32).to_le_bytes());
                }
            }
            Self::Wav(samples) => {
                let from = usize::try_from(within * SECTOR_BYTES as i64).unwrap_or(usize::MAX);
                let rest = samples.get(from..).unwrap_or_default();
                let length = rest.len().min(SECTOR_BYTES);
                out[..length].copy_from_slice(&rest[..length]);
            }
        }
    }
}

/// Two parabolas per period: close to a sine and equal on every machine.
fn wave(phase: i64, period: i64) -> i16 {
    let half = period / 2;
    let (x, sign) = if phase < half {
        (phase, 1)
    } else {
        (phase - half, -1)
    };
    let width = if sign > 0 { half } else { period - half };
    (sign * x * (width - x) * 4 * 20_000 / (width * width).max(1)) as i16
}

fn read_wav(path: &Path) -> Result<Vec<u8>, SpecError> {
    let fail = |reason: &str| SpecError::Wav {
        path: path.to_owned(),
        reason: reason.to_owned(),
    };
    let bytes = std::fs::read(path).map_err(|error| fail(&error.to_string()))?;
    if bytes.get(..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err(fail("not a WAV file"));
    }
    let mut rest = &bytes[12..];
    let mut format_ok = false;
    while let Some((header, body)) = rest.split_at_checked(8) {
        let length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let chunk = &body[..length.min(body.len())];
        match &header[..4] {
            // PCM, 2 channels, 44100 Hz, 16 bit
            b"fmt " => {
                format_ok = chunk.len() >= 16
                    && chunk[..4] == [1, 0, 2, 0]
                    && chunk[4..8] == 44_100u32.to_le_bytes()
                    && chunk[14..16] == [16, 0];
            }
            b"data" if format_ok => return Ok(chunk.to_vec()),
            _ => {}
        }
        rest = body.get(length + length % 2..).unwrap_or_default();
    }
    Err(fail("no 16-bit stereo PCM data at 44.1 kHz"))
}

#[cfg(test)]
mod tests {
    use copycraft_drive::qchannel::{QContent, QFrame};

    use super::*;
    use crate::TrackSpec;

    fn disc(tracks: Vec<TrackSpec>) -> Disc {
        let spec = DiscSpec {
            mcn: Some("4006381333931".into()),
            tracks,
            outside: Content::Noise,
        };
        Disc::new(&spec, 1).unwrap()
    }

    #[test]
    fn layout_of_pauses_and_tracks() {
        let disc = disc(vec![
            TrackSpec {
                pregap: 32,
                sectors: 300,
                ..TrackSpec::default()
            },
            TrackSpec {
                pregap: 150,
                sectors: 400,
                indexes: vec![100],
                ..TrackSpec::default()
            },
        ]);
        let toc = disc.toc();
        assert_eq!(toc.track_range(1), Some(Lba(32)..Lba(482)));
        assert_eq!(toc.track_range(2), Some(Lba(482)..Lba(882)));
        assert_eq!(disc.place(331), (0, 1, 1, 299));
        assert_eq!(disc.place(332), (0, 2, 0, 150));
        assert_eq!(disc.place(582), (0, 2, 2, 100));
        assert_eq!(disc.place(882).1, LEAD_OUT_TRACK);
        assert_eq!(disc.place(-1).2, 0);
    }

    #[test]
    fn q_data_decodes_to_what_was_put_in() {
        let disc = disc(vec![TrackSpec {
            isrc: Some("DEA120500017".into()),
            pre_emphasis: true,
            ..TrackSpec::default()
        }]);
        let decode = |lba| {
            let frame = QFrame::decode(&disc.q(lba));
            assert!(frame.crc_ok);
            frame.content
        };
        assert_eq!(decode(98), QContent::Mcn("4006381333931".into()));
        assert_eq!(decode(99), QContent::Isrc("DEA120500017".into()));
        assert_eq!(
            decode(700),
            QContent::Position {
                track: 1,
                index: 1,
                lba: Lba(700),
                relative: 700,
                pre_emphasis: true,
                copy_permitted: false,
                data: false,
            }
        );
    }

    #[test]
    fn contents() {
        let with = |content| {
            disc(vec![TrackSpec {
                content,
                ..TrackSpec::default()
            }])
        };
        assert_eq!(with(Content::Silence).sector(5), [0; SECTOR_BYTES]);
        assert_ne!(
            with(Content::Noise).sector(5),
            with(Content::Noise).sector(6)
        );
        let pattern = with(Content::Pattern { period: 100 });
        assert_eq!(pattern.samples(1000, 300), pattern.samples(1100, 300));
        assert_ne!(pattern.samples(1000, 300), pattern.samples(1050, 300));
        let tone = with(Content::Tone { period: 101 });
        assert_eq!(tone.samples(0, 101), tone.samples(101, 101));
        assert!(tone.samples(0, 101).iter().any(|&byte| byte != 0));
    }

    #[test]
    fn samples_cross_sector_borders() {
        let disc = disc(vec![TrackSpec::default()]);
        let joined = [disc.sector(9), disc.sector(10)].concat();
        assert_eq!(disc.samples(9 * 588 + 7, 600), joined[28..28 + 2400]);
        let before = [disc.sector(-1), disc.sector(0)].concat();
        assert_eq!(disc.samples(-3, 6), before[2340..2364]);
    }

    #[test]
    fn wav_file_as_track() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.wav");
        let samples: Vec<u8> = (0..3000).map(|n| (n % 251) as u8).collect();
        let mut bytes = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
        bytes.extend(44_100u32.to_le_bytes());
        bytes.extend(176_400u32.to_le_bytes());
        bytes.extend([4, 0, 16, 0]);
        bytes.extend(b"data");
        bytes.extend((samples.len() as u32).to_le_bytes());
        bytes.extend(&samples);
        std::fs::write(&path, &bytes).unwrap();

        let track = |path: &Path| {
            let content = Content::Wav {
                path: path.to_owned(),
            };
            DiscSpec {
                tracks: vec![TrackSpec {
                    content,
                    ..TrackSpec::default()
                }],
                ..DiscSpec::default()
            }
        };
        let disc = Disc::new(&track(&path), 0).unwrap();
        assert_eq!(disc.sector(0)[..], samples[..SECTOR_BYTES]);
        assert_eq!(disc.sector(1)[..648], samples[SECTOR_BYTES..]);
        assert_eq!(disc.sector(1)[648..], [0; SECTOR_BYTES - 648]);
        assert!(Disc::new(&track(&folder.path().join("none.wav")), 0).is_err());
    }
}
