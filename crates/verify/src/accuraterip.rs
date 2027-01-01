//! AccurateRip (docs/kernel-spec.md, 7.4). Calculation, names and files are all here, but nobody
//! may ask the service before its operator agrees (docs/spec.md, R-V2). Whoever builds this
//! verifier has to make sure of that.
//!
//! Not checked against a real answer yet (CC-055).

use std::{collections::BTreeMap, ops::Range};

use copycraft_core::{cddb_id, Lba, Toc, BYTES_PER_SAMPLE, SAMPLES_PER_SECTOR};
use copycraft_rip::{AudioSource, TrackCheck, TrackVerdict, Verifier, VerifyRequest};

use crate::{
    layout::Layout,
    lookup::{Ask, Lookup},
    shift::{best_fit, source_name, Fit},
    sums::Sums,
    FoundShift,
};

const SECTOR: i64 = SAMPLES_PER_SECTOR as i64;
/// Samples that do not count at the start of the first and the end of the last track.
const FIRST: i64 = 5 * SECTOR - 1;
const LAST: i64 = 5 * SECTOR;
/// Further away nothing is confirmed (kernel-spec 7.4), and the sums would leave the disc.
const REACH: i64 = FIRST;
/// This sector of each track has a checksum of its own, which finds the shift.
const PROBE: i64 = 450;
/// Shifts, besides 0, at which version 2 is calculated. Each costs a multiplication per sample.
const MOST_SHIFTS: usize = 4;

const HOST: &str = "http://www.accuraterip.com";
const MOST_BYTES: usize = 1 << 20;
const MOST_ENTRIES: usize = 500;

/// Numbers in the name of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ids {
    sum: u32,
    product: u32,
    cddb: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TrackEntry {
    count: u32,
    crc: u32,
    probe: u32,
}

/// One pressing.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    ids: Ids,
    tracks: Vec<TrackEntry>,
}

pub struct AccurateRip {
    lookup: Lookup<Vec<Entry>>,
    shifts: Vec<FoundShift>,
}

impl AccurateRip {
    pub const HOST: &'static str = "www.accuraterip.com";
    pub const MAX_BYTES: usize = MOST_BYTES;

    pub fn new(ask: Ask) -> Self {
        Self {
            lookup: Lookup::new(ask, parse),
            shifts: Vec::new(),
        }
    }

    /// Shifts at which entries of the last disc fitted.
    pub fn shifts(&self) -> &[FoundShift] {
        &self.shifts
    }
}

fn ids(toc: &Toc, layout: &Layout) -> Ids {
    let end = toc.sessions().last().map_or(0, |s| s.lead_out.0) as u32;
    let starts = layout.tracks.iter().map(|t| (t.start / SECTOR) as u32);
    let count = layout.tracks.len() as u32;
    let mut ids = Ids {
        sum: end,
        product: end.max(1).wrapping_mul(count + 1),
        cddb: cddb_id(toc),
    };
    for (start, number) in starts.zip(1..) {
        ids.sum = ids.sum.wrapping_add(start);
        ids.product = ids.product.wrapping_add(start.max(1).wrapping_mul(number));
    }
    ids
}

fn address(toc: &Toc, layout: &Layout) -> String {
    let Ids { sum, product, cddb } = ids(toc, layout);
    let [a, b, c] = [sum & 15, sum >> 4 & 15, sum >> 8 & 15];
    let count = layout.tracks.len();
    format!("{HOST}/accuraterip/{a:x}/{b:x}/{c:x}/dBAR-{count:03}-{sum:08x}-{product:08x}-{cddb:08x}.bin")
}

/// Entries follow each other: number of tracks, three ids, then count and two sums per track.
/// Everything before a damaged entry still counts.
fn parse(mut body: &[u8]) -> Option<Vec<Entry>> {
    fn number(body: &mut &[u8]) -> Option<u32> {
        let (bytes, rest) = body.split_first_chunk::<4>()?;
        *body = rest;
        Some(u32::from_le_bytes(*bytes))
    }
    fn byte(body: &mut &[u8]) -> Option<u8> {
        let (&byte, rest) = body.split_first()?;
        *body = rest;
        Some(byte)
    }
    fn entry(body: &mut &[u8]) -> Option<Entry> {
        let count = byte(body)?;
        let ids = Ids {
            sum: number(body)?,
            product: number(body)?,
            cddb: number(body)?,
        };
        let track = |_| {
            Some(TrackEntry {
                count: byte(body)?.into(),
                crc: number(body)?,
                probe: number(body)?,
            })
        };
        let tracks = (0..count).map(track).collect::<Option<_>>()?;
        Some(Entry { ids, tracks })
    }
    let mut entries = Vec::new();
    while entries.len() < MOST_ENTRIES {
        match entry(&mut body) {
            Some(entry) => entries.push(entry),
            None => break,
        }
    }
    Some(entries)
}

fn moved(window: &Range<i64>, shift: i64) -> Range<i64> {
    window.start + shift..window.end + shift
}

/// Version 2 of every track at the given shifts: each product counts with both of its halves.
fn second_version(
    layout: &Layout,
    windows: &[Range<i64>],
    audio: &mut dyn AudioSource,
    shifts: &[i64],
) -> BTreeMap<i64, Vec<u32>> {
    let mut sums: BTreeMap<i64, Vec<u32>> = shifts
        .iter()
        .map(|&shift| (shift, vec![0; windows.len()]))
        .collect();
    let whole = layout.whole();
    for sector in whole.start / SECTOR..whole.end / SECTOR {
        let data = audio.sector(Lba(sector as i32));
        let samples = data.as_chunks::<BYTES_PER_SAMPLE>().0;
        let here = sector * SECTOR..(sector + 1) * SECTOR;
        for (&shift, sums) in &mut sums {
            for ((window, track), sum) in windows.iter().zip(&layout.tracks).zip(sums) {
                let window = moved(window, shift);
                let part = window.start.max(here.start)..window.end.min(here.end);
                if part.is_empty() {
                    continue;
                }
                let inside = (part.start - here.start) as usize..(part.end - here.start) as usize;
                let first = (part.start - track.start - shift + 1) as u64;
                for (sample, factor) in samples[inside].iter().zip(first..) {
                    let product = u64::from(u32::from_le_bytes(*sample)) * factor;
                    *sum = sum
                        .wrapping_add(product as u32)
                        .wrapping_add((product >> 32) as u32);
                }
            }
        }
    }
    sums
}

/// How one entry fits, and with which version each track matched.
struct Match {
    fit: Fit,
    versions: BTreeMap<usize, u8>,
}

fn matches(
    entries: &[&Entry],
    layout: &Layout,
    windows: &[Range<i64>],
    audio: &mut dyn AudioSource,
) -> Vec<Option<Match>> {
    let probe = |track: &Range<i64>| {
        let start = track.start + PROBE * SECTOR;
        (start + SECTOR <= track.end).then_some(start..start + SECTOR)
    };
    let probes: Vec<_> = layout.tracks.iter().map(probe).collect();
    let borders = windows.iter().chain(probes.iter().flatten());
    let borders: Vec<i64> = borders.flat_map(|w| [w.start, w.end]).collect();
    let sums = Sums::read(layout, audio, borders, REACH);

    type Hits = BTreeMap<i64, Vec<usize>>;
    let mut first = vec![Hits::new(); entries.len()];
    let mut probed = vec![Hits::new(); entries.len()];
    for shift in -REACH..=REACH {
        for (index, track) in layout.tracks.iter().enumerate() {
            let crc = sums.weighted(&moved(&windows[index], shift), track.start + shift);
            let at_probe = probes[index].as_ref().and_then(|window| {
                let window = moved(window, shift);
                sums.weighted(&window, window.start)
            });
            for (number, entry) in entries.iter().enumerate() {
                let known = entry.tracks[index];
                if crc == Some(known.crc) {
                    first[number].entry(shift).or_default().push(index);
                }
                if at_probe == Some(known.probe) {
                    probed[number].entry(shift).or_default().push(index);
                }
            }
        }
    }

    let count = layout.tracks.len();
    let mut shifts = vec![0];
    for hits in &probed {
        let found = best_fit(hits, &[], count).map(|fit| fit.shift);
        if let Some(shift) = found.filter(|shift| !shifts.contains(shift)) {
            shifts.push(shift);
        }
    }
    shifts.truncate(1 + MOST_SHIFTS);
    let second = second_version(layout, windows, audio, &shifts);

    let both = entries.iter().zip(&first).map(|(entry, first)| {
        let mut hits = first.clone();
        for (&shift, sums) in &second {
            for (index, sum) in sums.iter().enumerate() {
                let tracks = hits.entry(shift).or_default();
                if *sum == entry.tracks[index].crc && !tracks.contains(&index) {
                    tracks.push(index);
                }
            }
        }
        hits.retain(|_, tracks| !tracks.is_empty());
        let fit = best_fit(&hits, &[], count)?;
        let version = |&track: &usize| {
            let sums = second.get(&fit.shift);
            let is_second = sums.is_some_and(|sums| sums[track] == entry.tracks[track].crc);
            (track, if is_second { 2 } else { 1 })
        };
        let versions = fit.tracks.iter().map(version).collect();
        Some(Match { fit, versions })
    });
    both.collect()
}

impl Verifier for AccurateRip {
    fn begin(&mut self, toc: &Toc) {
        let layout = Layout::new(toc);
        self.lookup
            .start(layout.map(|layout| address(toc, &layout)));
    }

    fn verify(&mut self, request: VerifyRequest<'_>) -> Vec<TrackCheck> {
        self.shifts.clear();
        self.begin(request.toc);
        let Some(entries) = self.lookup.wait(request.time_limit) else {
            return Vec::new();
        };
        let Some(layout) = Layout::new(request.toc) else {
            return Vec::new();
        };
        let ids = ids(request.toc, &layout);
        let count = layout.tracks.len();
        let fits_disc = |entry: &&Entry| entry.ids == ids && entry.tracks.len() == count;
        let known: Vec<&Entry> = entries.iter().filter(fits_disc).collect();
        let Some(windows) = layout.windows(FIRST, LAST).filter(|_| !known.is_empty()) else {
            return Vec::new();
        };
        let found = matches(&known, &layout, &windows, request.audio);
        for (entry, found) in known.iter().zip(&found) {
            if let Some(found) = found {
                let counts = found.fit.tracks.iter().map(|&t| entry.tracks[t].count);
                self.shifts.push(FoundShift {
                    samples: found.fit.shift as i32,
                    count: counts.max().unwrap_or(0),
                });
            }
        }
        layout.answer(request.tracks, |index, track| {
            let matching = known.iter().zip(&found).filter_map(|(entry, found)| {
                let found = found.as_ref()?;
                let version = *found.versions.get(&index)?;
                let count = entry.tracks[index].count;
                // Version 1 overlooks more, so it is the second choice.
                Some(((count >= 2, version, count), &found.fit))
            });
            let Some(((_, version, count), fit)) = matching.max_by_key(|(rating, _)| *rating)
            else {
                let source = "AccurateRip".to_owned();
                return TrackCheck {
                    track,
                    verdict: TrackVerdict::Mismatch { source },
                    covered: layout.covered(index, &windows, &[]),
                };
            };
            let windows: Vec<_> = windows.iter().map(|w| moved(w, fit.shift)).collect();
            let source = source_name(&format!("AccurateRip v{version}"), fit.shift);
            TrackCheck {
                track,
                verdict: TrackVerdict::Match { source, count },
                covered: layout.covered(index, &windows, &fit.tracks),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use proptest::prelude::*;

    use super::*;
    use crate::sums::testing::*;

    const STARTS: [i32; 3] = [0, 460, 480];
    const END: i32 = 1000;

    /// The formula as it is published, one sample after the other.
    fn plain(tape: &Tape, track: usize) -> [u32; 3] {
        let borders = [0i64, 460, 480, 1000].map(|sector| sector * 588);
        let bytes = tape.bytes(borders[track]..borders[track + 1]);
        let samples: Vec<u64> = (bytes.as_chunks::<4>().0.iter())
            .map(|s| u64::from(u32::from_le_bytes(*s)))
            .collect();
        let last = samples.len() as u64;
        let (mut one, mut two, mut probe) = (0u32, 0u32, 0u32);
        for (sample, place) in samples.iter().zip(1u64..) {
            let left_out = (track == 0 && place < 2940) || (track == 2 && place > last - 2940);
            if !left_out {
                let product = sample * place;
                one = one.wrapping_add(product as u32);
                two = two.wrapping_add(product as u32);
                two = two.wrapping_add((product >> 32) as u32);
            }
            if (450 * 588 + 1..=451 * 588).contains(&place) {
                probe = probe.wrapping_add((sample * (place - 450 * 588)) as u32);
            }
        }
        [one, two, probe]
    }

    fn entry(tape: &Tape, version: usize, count: u8) -> Vec<u8> {
        let ids = ids(
            &toc(&STARTS, END),
            &Layout::new(&toc(&STARTS, END)).unwrap(),
        );
        let mut body = vec![3];
        for id in [ids.sum, ids.product, ids.cddb] {
            body.extend(id.to_le_bytes());
        }
        for track in 0..3 {
            let sums = plain(tape, track);
            body.push(count);
            body.extend(sums[version - 1].to_le_bytes());
            body.extend(sums[2].to_le_bytes());
        }
        body
    }

    fn check(body: Vec<u8>, tape: &mut Tape) -> (Vec<TrackCheck>, Vec<FoundShift>) {
        let mut verifier = AccurateRip::new(Arc::new(move |_, _| Some(body.clone())));
        let checks = verifier.verify(VerifyRequest {
            toc: &toc(&STARTS, END),
            tracks: &[1, 2, 3],
            audio: tape,
            time_limit: Duration::from_secs(20),
        });
        (checks, verifier.shifts)
    }

    fn sources(checks: &[TrackCheck]) -> Vec<String> {
        let name = |check: &TrackCheck| match &check.verdict {
            TrackVerdict::Match { source, count } => format!("{source}: {count}"),
            TrackVerdict::Mismatch { .. } => "differs".to_owned(),
            TrackVerdict::Unknown => "unknown".to_owned(),
        };
        checks.iter().map(name).collect()
    }

    #[test]
    fn both_versions_are_known_and_the_better_one_is_named() {
        let mut tape = Tape::new(1, 1000);
        for (body, name) in [
            (entry(&tape, 1, 9), "AccurateRip v1: 9"),
            (entry(&tape, 2, 5), "AccurateRip v2: 5"),
            (
                [entry(&tape, 1, 9), entry(&tape, 2, 5)].concat(),
                "AccurateRip v2: 5",
            ),
            (
                [entry(&tape, 1, 9), entry(&tape, 2, 1)].concat(),
                "AccurateRip v1: 9",
            ),
            (
                [entry(&Tape::new(2, 1000), 2, 200), entry(&tape, 2, 3)].concat(),
                "AccurateRip v2: 3",
            ),
        ] {
            let (checks, _) = check(body, &mut tape);
            assert_eq!(sources(&checks), [name; 3]);
            let covered: Vec<_> = checks.iter().map(|c| c.covered.clone()).collect();
            // The first sector has one sample too few that does not count.
            assert_eq!(
                covered,
                [Lba(5)..Lba(460), Lba(460)..Lba(480), Lba(480)..Lba(995)]
            );
        }
    }

    #[test]
    fn other_pressings_are_found_within_five_sectors() {
        for shift in [-2939, -588, -1, 1, 667, 2939] {
            for version in [1, 2] {
                let mut tape = Tape::new(1, 1000);
                let body = entry(&tape, version, 4);
                tape.shift = shift;
                let (checks, shifts) = check(body, &mut tape);
                let name = format!("AccurateRip v{version}, shifted by {shift} samples: 4");
                assert_eq!(sources(&checks), [&*name; 3]);
                let samples = shift as i32;
                assert_eq!(shifts, [FoundShift { samples, count: 4 }]);
            }
        }
        let mut tape = Tape::new(1, 1000);
        let body = entry(&tape, 1, 4);
        tape.shift = 2941;
        assert_eq!(sources(&check(body, &mut tape).0), ["differs"; 3]);
    }

    #[test]
    fn one_wrong_sample_costs_its_track_only() {
        for (place, expected) in [
            (2938, None),
            (2939, Some(0)),
            (470 * 588, Some(1)),
            (1000 * 588 - 2941, Some(2)),
            (1000 * 588 - 2940, None),
        ] {
            for version in [1, 2] {
                let mut tape = Tape::new(1, 1000);
                let body = entry(&tape, version, 4);
                tape.samples[place + 20 * 588][0] ^= 1;
                let sources = sources(&check(body, &mut tape).0);
                let wrong = sources.iter().position(|name| name == "differs");
                assert_eq!(wrong, expected, "{place} {sources:?}");
            }
        }
    }

    #[test]
    fn the_name_of_the_file_follows_from_the_contents_of_the_disc() {
        let asked = Arc::new(Mutex::new(String::new()));
        let seen = asked.clone();
        let mut verifier = AccurateRip::new(Arc::new(move |url, _| {
            *seen.lock().unwrap() = url.to_owned();
            None
        }));
        let toc = toc(&STARTS, END);
        verifier.verify(VerifyRequest {
            toc: &toc,
            tracks: &[1],
            audio: &mut Tape::new(1, 1000),
            time_limit: Duration::from_secs(20),
        });
        // 0 + 460 + 480 + 1000 = 0x794; 1*1 + 460*2 + 480*3 + 1000*4 = 0x18d9
        let cddb = cddb_id(&toc);
        let name = format!(
            "http://www.accuraterip.com/accuraterip/4/9/7/dBAR-003-00000794-000018d9-{cddb:08x}.bin"
        );
        assert_eq!(*asked.lock().unwrap(), name);
        assert!(name.contains(AccurateRip::HOST));
    }

    proptest! {
        #[test]
        fn no_answer_breaks_the_parser(body: Vec<u8>, cut in 0usize..80) {
            parse(&body);
            let mut entries = [3u8; 80].to_vec();
            entries.truncate(cut);
            prop_assert_eq!(parse(&entries).unwrap().len(), cut / 40);
        }
    }
}
