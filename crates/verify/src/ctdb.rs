//! CUETools database (docs/kernel-spec.md, 7.4 and 8.2).
//!
//! Nothing of this is officially described. The address, the attributes and what the checksums leave
//! out were checked with one real answer for a disc of 14 tracks (CC-053).

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

use copycraft_core::{Lba, Toc, TrackKind, SECTOR_BYTES};
use copycraft_rip::{
    AudioSource, ParityAnswer, ParityPlace, Patch, RepairOffer, RepairRequest, TrackCheck,
    TrackVerdict, Verifier, VerifyRequest,
};

use crate::{
    layout::Layout,
    lookup::{Ask, Lookup},
    parity::{correct, Syndromes, COLUMNS},
    shift::{best_fit, source_name, Fit},
    sums::{Length, Sums},
    FoundShift,
};

/// Samples at the start of the disc that no checksum contains. Also the distance of the words that
/// belong to one parity word.
const EDGE: i64 = 5880;

/// Samples at the end that no checksum contains: what is left over after full steps, and one step.
fn last_edge(layout: &Layout) -> i64 {
    let whole = layout.whole();
    EDGE + (whole.end - whole.start) % EDGE
}
const HOST: &str = "http://db.cuetools.net";
const NAME: &str = "CTDB";
/// Words of parity for each column that make sense. Two cannot even tell an error from nonsense.
const POWERS: std::ops::RangeInclusive<usize> = 4..=32;

// Limits for answers. A disc rarely has more than some dozen entries.
const MOST_BYTES: usize = 1 << 20;
const MOST_ENTRIES: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    crc32: Option<u32>,
    count: u32,
    track_crcs: Vec<u32>,
    toc: Option<String>,
    parity: Option<ParityData>,
}

/// Where the parity data of an entry are.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ParityData {
    url: String,
    /// Words for each column.
    powers: usize,
}

/// The entry that parity data are taken from.
#[derive(Clone, Debug)]
struct Donor {
    parity: ParityData,
    count: u32,
    /// Samples the audio of the rip lies behind that of the entry.
    shift: i64,
}

pub struct Ctdb {
    lookup: Lookup<Vec<Entry>>,
    parity: Lookup<Vec<u8>>,
    donor: Option<Donor>,
    shifts: Vec<FoundShift>,
}

impl Ctdb {
    /// Hosts and limits for whoever builds the connection.
    pub const HOST: &'static str = "db.cuetools.net";
    pub const MAX_BYTES: usize = MOST_BYTES;
    pub const PARITY_HOST: &'static str = "p.cuetools.net";
    pub const MAX_PARITY_BYTES: usize = *POWERS.end() * COLUMNS * 2;

    pub fn new(ask: Ask) -> Self {
        Self {
            lookup: Lookup::new(ask.clone(), parse),
            parity: Lookup::new(ask, |body| Some(body.to_vec())),
            donor: None,
            shifts: Vec::new(),
        }
    }

    /// Shifts at which entries of the last disc fitted.
    pub fn shifts(&self) -> &[FoundShift] {
        &self.shifts
    }
}

/// First sectors of all tracks and the lead-out; data tracks carry a minus.
fn toc_text(toc: &Toc) -> String {
    let mut text = String::new();
    for track in toc.tracks() {
        let sign = if track.kind == TrackKind::Data {
            "-"
        } else {
            ""
        };
        let _ = write!(text, "{sign}{}:", track.start.0);
    }
    let end = toc.sessions().last().map_or(0, |s| s.lead_out.0);
    let _ = write!(text, "{end}");
    text
}

fn address(toc: &Toc) -> String {
    let toc = toc_text(toc);
    format!("{HOST}/lookup2.php?version=3&ctdb=1&fuzzy=0&metadata=none&toc={toc}")
}

/// Reads the attributes of all `entry` elements. Anything else in the answer is of no interest, so
/// this is no general XML reader. The values are numbers and never escaped.
fn parse(body: &[u8]) -> Option<Vec<Entry>> {
    let text = std::str::from_utf8(body)
        .ok()
        .filter(|t| t.len() <= MOST_BYTES)?;
    if !text.contains("<ctdb") {
        return None;
    }
    let mut entries = Vec::new();
    for part in text.split("<entry").skip(1).take(MOST_ENTRIES) {
        if !part.starts_with(char::is_whitespace) {
            continue;
        }
        let Some(attributes) = attributes(part) else {
            continue;
        };
        let get = |name: &str| attributes.get(name).copied();
        let hex = |text: &str| u32::from_str_radix(text, 16).ok();
        let track_crcs: Option<Vec<u32>> = get("trackcrcs")
            .unwrap_or_default()
            .split_ascii_whitespace()
            .take(100)
            .map(hex)
            .collect();
        entries.push(Entry {
            crc32: get("crc32").and_then(hex),
            count: get("confidence").and_then(|n| n.parse().ok()).unwrap_or(0),
            track_crcs: track_crcs.unwrap_or_default(),
            toc: get("toc").map(str::to_owned),
            parity: parity_data(&get),
        });
    }
    Some(entries)
}

/// The answer may name any address. Only the one that belongs to the entry is taken.
fn parity_data<'a>(get: &impl Fn(&str) -> Option<&'a str>) -> Option<ParityData> {
    let id = get("id").filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))?;
    let url = format!("http://{}/{id}", Ctdb::PARITY_HOST);
    let powers = get("npar")?.parse().ok().filter(|n| POWERS.contains(n))?;
    let usual = get("stride") == Some("5880") && get("hasparity") == Some(url.as_str());
    usual.then_some(ParityData { url, powers })
}

/// `None` if the element does not end properly.
fn attributes(mut text: &str) -> Option<BTreeMap<&str, &str>> {
    let mut found = BTreeMap::new();
    loop {
        text = text.trim_start();
        if text.starts_with(['>', '/']) {
            return Some(found);
        }
        let (name, rest) = text.split_once('=')?;
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|c| ['"', '\''].contains(c))?;
        let (value, rest) = rest[1..].split_once(quote)?;
        found.insert(name.trim_end(), value);
        text = rest;
    }
}

/// Audio with some sectors replaced.
struct Patched<'a> {
    audio: &'a mut dyn AudioSource,
    sectors: &'a BTreeMap<i32, Box<[u8; SECTOR_BYTES]>>,
}

impl AudioSource for Patched<'_> {
    fn sector(&mut self, lba: Lba) -> [u8; SECTOR_BYTES] {
        match self.sectors.get(&lba.0) {
            Some(data) => **data,
            None => self.audio.sector(lba),
        }
    }
}

impl Verifier for Ctdb {
    fn begin(&mut self, toc: &Toc) {
        self.lookup.start(Layout::new(toc).map(|_| address(toc)));
    }

    fn verify(&mut self, request: VerifyRequest<'_>) -> Vec<TrackCheck> {
        self.check(request)
    }

    fn locate(&mut self, request: VerifyRequest<'_>) -> Option<ParityAnswer> {
        let (count, patches) = self.patches(request, &[])?;
        let places = patches.into_iter().map(|patch| ParityPlace {
            sector: patch.sector,
            crc32: crc32fast::hash(&patch.data[..]),
        });
        Some(ParityAnswer {
            count,
            places: places.collect(),
        })
    }

    fn repair(&mut self, request: RepairRequest<'_>) -> Option<RepairOffer> {
        let (count, patches) = self.patches(request.audio, &request.doubtful)?;
        Some(RepairOffer {
            source: NAME.to_owned(),
            count,
            patches,
        })
    }
}

impl Ctdb {
    /// New content for sectors, as far as the checksums of their tracks then match. The parity data
    /// may know better about one track and not about another.
    fn patches(
        &mut self,
        request: VerifyRequest<'_>,
        doubtful: &[Lba],
    ) -> Option<(u32, Vec<Patch>)> {
        let donor = self.donor.clone()?;
        let layout = Layout::new(request.toc)?;
        self.parity.start(Some(donor.parity.url.clone()));
        let expected = self.parity.wait(request.time_limit)?;
        let expected = Syndromes::parse(expected, donor.parity.powers)?;

        let whole = layout.whole();
        let first = whole.start + EDGE + donor.shift;
        let rows = (whole.end - last_edge(&layout) - whole.start - EDGE) / EDGE;
        let start = usize::try_from(first).ok()? * 2;
        let mut words = Words::new(request.audio, first);
        let read = Syndromes::of(donor.parity.powers, usize::try_from(rows).ok()?, |row| {
            row.fill_with(|| words.next())
        });
        let doubtful: BTreeSet<usize> = doubtful.iter().map(|lba| lba.0 as usize).collect();
        let correction = correct(&expected, &read, rows as usize, start, &doubtful);

        let mut sectors: BTreeMap<i32, Box<[u8; SECTOR_BYTES]>> = BTreeMap::new();
        for (word, error) in correction {
            let place = (start + word) * 2;
            let lba = (place / SECTOR_BYTES) as i32;
            let data = sectors
                .entry(lba)
                .or_insert_with(|| Box::new(request.audio.sector(Lba(lba))));
            for (byte, error) in data[place % SECTOR_BYTES..]
                .iter_mut()
                .zip(error.to_le_bytes())
            {
                *byte ^= error;
            }
        }
        if sectors.is_empty() {
            return None;
        }
        let checks = self.check(VerifyRequest {
            audio: &mut Patched {
                audio: request.audio,
                sectors: &sectors,
            },
            ..request
        });
        let right = |lba: i32| {
            checks.iter().any(|check| {
                matches!(check.verdict, TrackVerdict::Match { .. })
                    && check.covered.contains(&Lba(lba))
            })
        };
        let patches = sectors.into_iter().filter(|(lba, _)| right(*lba));
        let patches: Vec<Patch> = patches
            .map(|(lba, data)| Patch {
                sector: Lba(lba),
                data,
            })
            .collect();
        (!patches.is_empty()).then_some((donor.count, patches))
    }

    fn check(&mut self, request: VerifyRequest<'_>) -> Vec<TrackCheck> {
        self.shifts.clear();
        self.donor = None;
        self.begin(request.toc);
        let Some(entries) = self.lookup.wait(request.time_limit) else {
            return Vec::new();
        };
        let toc = toc_text(request.toc);
        let known: Vec<&Entry> = entries
            .iter()
            .filter(|entry| entry.toc.as_ref().is_none_or(|other| *other == toc))
            .collect();
        let Some(layout) = Layout::new(request.toc).filter(|_| !known.is_empty()) else {
            return Vec::new();
        };
        let Some(windows) = layout.windows(EDGE, last_edge(&layout)) else {
            return Vec::new();
        };
        let borders = windows.iter().flat_map(|w| [w.start, w.end]);
        let sums = Sums::read(&layout, request.audio, borders, EDGE);
        let fits: Vec<Option<Fit>> = fits(&known, &layout, &sums);

        for (entry, fit) in known.iter().zip(&fits) {
            if let Some(fit) = fit.as_ref().filter(|fit| !fit.tracks.is_empty()) {
                self.shifts.push(FoundShift {
                    samples: fit.shift as i32,
                    count: entry.count,
                });
                let better = self.donor.as_ref().is_none_or(|d| entry.count > d.count);
                if let Some(parity) = entry.parity.as_ref().filter(|_| better) {
                    self.donor = Some(Donor {
                        parity: parity.clone(),
                        count: entry.count,
                        shift: fit.shift,
                    });
                }
            }
        }
        layout.answer(request.tracks, |index, track| {
            let matching = known.iter().zip(&fits).filter_map(|(entry, fit)| {
                let fit = fit.as_ref().filter(|fit| fit.tracks.contains(&index))?;
                Some((entry.count, fit))
            });
            let Some((count, fit)) = matching.max_by_key(|(count, _)| *count) else {
                let source = NAME.to_owned();
                return TrackCheck {
                    track,
                    verdict: TrackVerdict::Mismatch { source },
                    covered: layout.covered(index, &windows, &[]),
                };
            };
            let moved: Vec<_> = windows
                .iter()
                .map(|w| w.start + fit.shift..w.end + fit.shift)
                .collect();
            TrackCheck {
                track,
                verdict: TrackVerdict::Match {
                    source: source_name(NAME, fit.shift),
                    count,
                },
                covered: layout.covered(index, &moved, &fit.tracks),
            }
        })
    }
}

/// The audio as one stream of 16-bit words.
struct Words<'a> {
    audio: &'a mut dyn AudioSource,
    /// The next sector, and what is left of the one before.
    sector: i32,
    data: [u8; SECTOR_BYTES],
    at: usize,
}

impl<'a> Words<'a> {
    fn new(audio: &'a mut dyn AudioSource, sample: i64) -> Self {
        let bytes = sample * 4;
        let sector = bytes.div_euclid(SECTOR_BYTES as i64) as i32;
        Self {
            data: audio.sector(Lba(sector)),
            audio,
            sector: sector + 1,
            at: bytes.rem_euclid(SECTOR_BYTES as i64) as usize,
        }
    }

    fn next(&mut self) -> u16 {
        if self.at == SECTOR_BYTES {
            self.data = self.audio.sector(Lba(self.sector));
            self.sector += 1;
            self.at = 0;
        }
        let word = u16::from_le_bytes([self.data[self.at], self.data[self.at + 1]]);
        self.at += 2;
        word
    }
}

fn fits(entries: &[&Entry], layout: &Layout, sums: &Sums) -> Vec<Option<Fit>> {
    let count = layout.tracks.len();
    let windows = layout.windows(EDGE, last_edge(layout)).unwrap_or_default();
    let whole = layout.whole();
    let whole = whole.start + EDGE..whole.end - last_edge(layout);
    let length = |window: &std::ops::Range<i64>| Length::new(window.end - window.start);
    let whole_length = length(&whole);
    let lengths: Vec<_> = windows.iter().map(length).collect();

    let mut hits = vec![(BTreeMap::<i64, Vec<usize>>::new(), Vec::new()); entries.len()];
    for shift in -EDGE..=EDGE {
        let moved = whole.start + shift..whole.end + shift;
        let crc = sums.crc32(&moved, &whole_length);
        for (entry, (_, whole)) in entries.iter().zip(&mut hits) {
            if crc.is_some() && entry.crc32 == crc {
                whole.push(shift);
            }
        }
        for (track, (window, length)) in windows.iter().zip(&lengths).enumerate() {
            let crc = sums.crc32(&(window.start + shift..window.end + shift), length);
            for (entry, (tracks, _)) in entries.iter().zip(&mut hits) {
                let known = entry.track_crcs.get(track).copied();
                if crc.is_some() && entry.track_crcs.len() == count && known == crc {
                    tracks.entry(shift).or_default().push(track);
                }
            }
        }
    }
    hits.iter()
        .map(|(tracks, whole)| best_fit(tracks, whole, count))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use copycraft_core::Lba;
    use proptest::prelude::*;

    use super::*;
    use crate::sums::testing::*;

    const STARTS: [i32; 3] = [3, 60, 150];
    const END: i32 = 230;
    const ENTRY: &str = "0:0";
    /// 227 sectors are 22 full steps of ten, and the last step and the rest do not count.
    const LAST: i64 = 230 * 588 - 5880 - 7 * 588;

    /// An entry for the audio, computed the plain way.
    fn entry(tape: &Tape, count: u32) -> String {
        let s = 588i64;
        let borders = [3 * s + 5880, 60 * s, 150 * s, LAST];
        let crc = |a: i64, b: i64| crc32fast::hash(&tape.bytes(a..b));
        let tracks: Vec<_> = borders
            .windows(2)
            .map(|w| format!("{:08x}", crc(w[0], w[1])))
            .collect();
        format!(
            "<entry id=\"{ENTRY}\" crc32=\"{:x}\" confidence='{count}' npar=\"8\" \
             stride=\"5880\" toc=\"3:60:150:230\" trackcrcs=\"{}\" />",
            crc(borders[0], borders[3]),
            tracks.join(" ")
        )
    }

    fn answer(entries: &[String]) -> String {
        let entries = entries.concat();
        format!("<?xml version=\"1.0\"?>\n<ctdb xmlns=\"x\">{entries}</ctdb>")
    }

    fn check(answer: String, tape: &mut Tape, tracks: &[u8]) -> (Vec<TrackCheck>, Vec<FoundShift>) {
        let mut ctdb = Ctdb::new(Arc::new(move |_, _| Some(answer.clone().into_bytes())));
        let toc = toc(&STARTS, END);
        ctdb.begin(&toc);
        let checks = ctdb.verify(VerifyRequest {
            toc: &toc,
            tracks,
            audio: tape,
            time_limit: Duration::from_secs(20),
        });
        (checks, ctdb.shifts)
    }

    fn covered(checks: &[TrackCheck]) -> Vec<std::ops::Range<i32>> {
        let range = |c: &TrackCheck| c.covered.start.0..c.covered.end.0;
        checks.iter().map(range).collect()
    }

    #[test]
    fn a_known_disc_is_confirmed_but_for_its_edges() {
        let mut tape = Tape::new(1, 230);
        let answer = answer(&[entry(&Tape::new(2, 230), 50), entry(&tape, 7)]);
        let (checks, shifts) = check(answer.clone(), &mut tape, &[1, 2, 3]);
        for found in &checks {
            let source = "CTDB".to_owned();
            assert_eq!(found.verdict, TrackVerdict::Match { source, count: 7 });
        }
        assert_eq!(covered(&checks), [13..60, 60..150, 150..213]);
        assert_eq!(
            shifts,
            [FoundShift {
                samples: 0,
                count: 7
            }]
        );
        // Only what was asked for.
        assert_eq!(check(answer, &mut tape, &[2]).0.len(), 1);
    }

    #[test]
    fn errors_at_the_edges_go_unnoticed_and_are_not_covered() {
        // First and last sample of what the checksums contain, and their neighbours outside.
        for (place, noticed) in [
            (3 * 588 + 5879, false),
            (3 * 588 + 5880, true),
            (LAST as usize - 1, true),
            (LAST as usize, false),
        ] {
            let mut tape = Tape::new(1, 230);
            let answer = answer(&[entry(&tape, 7)]);
            tape.samples[place + 20 * 588][0] ^= 1;
            let (checks, _) = check(answer, &mut tape, &[1, 2, 3]);
            let wrong = |c: &TrackCheck| matches!(c.verdict, TrackVerdict::Mismatch { .. });
            assert_eq!(checks.iter().any(wrong), noticed, "{place}");
            assert!(!wrong(&checks[1]));
        }
    }

    /// The form of a real answer (CC-053), with other numbers.
    #[test]
    fn a_real_answer_is_understood() {
        let text = r#"<ctdb xmlns="http://db.cuetools.net/ns/mmd-1.0#" xmlns:ext="http://db.cuetools.net/ns/ext-1.0#">
 <entry confidence="726" crc32="059b3c0c" hasparity="http://p.cuetools.net/1" id="1" npar="16" stride="5880" syndrome="F5txFJljMx2d8Gx9NUxE/cYmmcjy+OX7U+xc00GM4TA=" toc="0:23173:41538" trackcrcs="85888c94 b406c2e7" />
 <entry confidence="1" crc32="d647bb33" id="2" npar="16" stride="5880" syndrome="F5txFJljMx2d8Gx9NUxE/cYmmcjy+OX7U+xc00GM4TA=" toc="0:23173:41538" trackcrcs="85888c94 88f116a1" />
 <metadata />
</ctdb>
"#;
        let entries = parse(text.as_bytes()).unwrap();
        let known = Entry {
            crc32: Some(0x059b_3c0c),
            count: 726,
            track_crcs: vec![0x8588_8c94, 0xb406_c2e7],
            toc: Some("0:23173:41538".into()),
            parity: Some(ParityData {
                url: "http://p.cuetools.net/1".into(),
                powers: 16,
            }),
        };
        assert_eq!(entries[0], known);
        assert_eq!((entries.len(), entries[1].count), (2, 1));
        assert_eq!(entries[1].parity, None);
    }

    #[test]
    fn another_pressing_is_found_with_its_shift() {
        for shift in [-5880, -667, -1, 1, 30, 5880] {
            let mut tape = Tape::new(1, 230);
            let entry = entry(&tape, 9);
            tape.shift = shift;
            let (checks, shifts) =
                check(answer(std::slice::from_ref(&entry)), &mut tape, &[1, 2, 3]);
            let samples = shift as i32;
            assert_eq!(shifts, [FoundShift { samples, count: 9 }], "{shift}");
            let whole = covered(&checks);
            assert_eq!(whole[1], 60..150);
            let first = (3 * 588 + 5880 + shift + 587).div_euclid(588) as i32;
            assert_eq!(whole[0], first..60, "{shift}");
            assert!(checks.iter().all(
                |c| matches!(&c.verdict, TrackVerdict::Match { source, count: 9 }
                    if source.contains(&format!("shifted by {shift} samples")))
            ));

            // One wrong sample in track 2: the others hold, but not where they lie in track 2.
            let place = (100 * 588 + 20 * 588) as usize;
            tape.samples[place][2] ^= 4;
            let (checks, _) = check(answer(&[entry]), &mut tape, &[1, 2, 3]);
            assert!(matches!(checks[1].verdict, TrackVerdict::Mismatch { .. }));
            assert!(matches!(checks[0].verdict, TrackVerdict::Match { .. }));
            let lost = |samples: i64| (samples.max(0) as i32 + 587) / 588;
            assert_eq!(checks[0].covered.end, Lba(60 - lost(-shift)), "{shift}");
            assert_eq!(checks[2].covered.start, Lba(150 + lost(shift)), "{shift}");
        }
    }

    /// A database with one entry and its parity data for the first `powers` powers.
    fn with_parity(tape: &Tape, count: u32, parity: Vec<u8>) -> Ctdb {
        let known = entry(tape, count).replace("0:0", "77").replace(
            "npar=\"8\"",
            "npar=\"8\" hasparity=\"http://p.cuetools.net/77\"",
        );
        let known = answer(&[known]).into_bytes();
        Ctdb::new(Arc::new(move |url, _| match url {
            "http://p.cuetools.net/77" => Some(parity.clone()),
            _ => Some(known.clone()),
        }))
    }

    fn parity(tape: &mut Tape) -> Vec<u8> {
        let mut words = Words::new(tape, 3 * 588 + 5880);
        let syndromes = Syndromes::of(8, 20, |row| row.fill_with(|| words.next()));
        syndromes
            .words
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect()
    }

    fn request<'a>(toc: &'a Toc, tape: &'a mut Tape) -> VerifyRequest<'a> {
        VerifyRequest {
            toc,
            tracks: &[1, 2, 3],
            audio: tape,
            time_limit: Duration::from_secs(20),
        }
    }

    /// Spoils whole sectors.
    fn spoil(tape: &mut Tape, sectors: impl IntoIterator<Item = usize>) {
        for sector in sectors {
            let first = (sector as i64 * 588 - tape.shift) as usize + 20 * 588;
            for (n, sample) in tape.samples[first..first + 588].iter_mut().enumerate() {
                sample[n % 4] ^= 1 + (sector + n) as u8 % 200;
            }
        }
    }

    #[test]
    fn damage_is_repaired_on_every_pressing() {
        let toc = toc(&STARTS, END);
        for shift in [0, -667, 667, 5880] {
            let mut tape = Tape::new(1, 230);
            let mut ctdb = with_parity(&tape, 9, parity(&mut Tape::new(1, 230)));
            tape.shift = shift;
            // Four rows of ten sectors: as much as eight words of parity can find.
            spoil(&mut tape, 80..120);
            let clean = {
                let mut clean = Tape::new(1, 230);
                clean.shift = shift;
                clean
            };
            let checks = ctdb.verify(request(&toc, &mut tape));
            assert!(matches!(checks[1].verdict, TrackVerdict::Mismatch { .. }));
            let places = ctdb.locate(request(&toc, &mut tape)).unwrap();
            assert_eq!(places.count, 9);
            let sectors: Vec<i32> = places.places.iter().map(|p| p.sector.0).collect();
            assert_eq!(sectors, (80..120).collect::<Vec<_>>(), "{shift}");
            let offer = ctdb.repair(RepairRequest {
                audio: request(&toc, &mut tape),
                doubtful: Vec::new(),
            });
            for (patch, place) in offer.unwrap().patches.iter().zip(&places.places) {
                let first = i64::from(patch.sector.0) * 588;
                assert_eq!(patch.data[..], clean.bytes(first..first + 588), "{shift}");
                assert_eq!(crc32fast::hash(&patch.data[..]), place.crc32);
            }
        }
    }

    #[test]
    fn known_places_reach_twice_as_far_and_no_further() {
        let toc = toc(&STARTS, END);
        for (sectors, known, repaired) in [
            (70..150, false, false),
            (70..150, true, true),
            (62..150, true, false),
        ] {
            let mut tape = Tape::new(1, 230);
            let mut ctdb = with_parity(&tape, 9, parity(&mut Tape::new(1, 230)));
            spoil(&mut tape, sectors.clone());
            ctdb.verify(request(&toc, &mut tape));
            let known = sectors.clone().filter(|_| known);
            let offer = ctdb.repair(RepairRequest {
                doubtful: known.map(|n| Lba(n as i32)).collect(),
                audio: request(&toc, &mut tape),
            });
            assert_eq!(offer.is_some(), repaired, "{sectors:?}");
            assert!(offer.is_none_or(|offer| offer.patches.len() == sectors.len()));
        }
    }

    #[test]
    fn what_can_be_proven_is_repaired_even_if_another_track_is_lost() {
        let toc = toc(&STARTS, END);
        let mut tape = Tape::new(1, 230);
        let mut ctdb = with_parity(&tape, 9, parity(&mut Tape::new(1, 230)));
        // Track 2 is damaged in the same columns five times, track 3 elsewhere.
        spoil(&mut tape, [65, 75, 85, 95, 105, 170]);
        ctdb.verify(request(&toc, &mut tape));
        let offer = ctdb.repair(RepairRequest {
            audio: request(&toc, &mut tape),
            doubtful: Vec::new(),
        });
        // Sector 170 shares its columns with none of the others only if it is not one of x5.
        let sectors = offer.map(|o| o.patches.iter().map(|p| p.sector.0).collect::<Vec<_>>());
        assert_eq!(sectors, Some(vec![170]));
    }

    #[test]
    fn useless_parity_data_change_nothing() {
        let toc = toc(&STARTS, END);
        let good = parity(&mut Tape::new(1, 230));
        let mut wrong = good.clone();
        let noise = (1u32..).map(|n| (n.wrapping_mul(0x9E37_79B1) >> 24) as u8);
        wrong.iter_mut().zip(noise).for_each(|(byte, n)| *byte ^= n);
        let foreign = parity(&mut Tape::new(2, 230));
        for data in [
            Vec::new(),
            good[1..].to_vec(),
            wrong,
            foreign,
            vec![0; good.len()],
        ] {
            let mut tape = Tape::new(1, 230);
            let mut ctdb = with_parity(&tape, 9, data);
            spoil(&mut tape, 80..90);
            ctdb.verify(request(&toc, &mut tape));
            assert_eq!(ctdb.locate(request(&toc, &mut tape)), None);
        }
        // Without an entry that fits there is nobody to ask.
        let mut stranger = Tape::new(3, 230);
        let mut ctdb = with_parity(&Tape::new(1, 230), 9, good);
        ctdb.verify(request(&toc, &mut stranger));
        assert_eq!(ctdb.locate(request(&toc, &mut stranger)), None);
    }

    #[test]
    fn parity_data_come_from_nowhere_else() {
        for (attributes, taken) in [
            (
                "id='5' npar='8' stride='5880' hasparity='http://p.cuetools.net/5'",
                true,
            ),
            (
                "id='5' npar='8' stride='5880' hasparity='http://p.cuetools.net/6'",
                false,
            ),
            (
                "id='5' npar='8' stride='5880' hasparity='http://example.com/5'",
                false,
            ),
            (
                "id='../5' npar='8' stride='5880' hasparity='http://p.cuetools.net/../5'",
                false,
            ),
            (
                "id='5' npar='8' stride='5881' hasparity='http://p.cuetools.net/5'",
                false,
            ),
            (
                "id='5' npar='999' stride='5880' hasparity='http://p.cuetools.net/5'",
                false,
            ),
            ("id='5' npar='8' stride='5880'", false),
        ] {
            let entries = parse(format!("<ctdb><entry {attributes} /></ctdb>").as_bytes());
            assert_eq!(entries.unwrap()[0].parity.is_some(), taken, "{attributes}");
        }
    }

    #[test]
    fn what_does_not_belong_to_the_disc_says_nothing() {
        let mut tape = Tape::new(1, 230);
        let foreign = entry(&tape, 9).replace("3:60:150:230", "3:60:151:230");
        for text in [
            answer(&[foreign]),
            answer(&[]),
            "<html>busy</html>".to_owned(),
            String::new(),
        ] {
            assert!(check(text, &mut tape, &[1, 2, 3]).0.is_empty());
        }
        // Sums for four tracks belong to another disc, but the whole disc still counts.
        let four = entry(&tape, 9).replace("trackcrcs=\"", "trackcrcs=\"0 ");
        let (checks, _) = check(answer(&[four]), &mut tape, &[1]);
        assert!(matches!(checks[0].verdict, TrackVerdict::Match { .. }));
    }

    #[test]
    fn one_question_with_nothing_but_the_contents_of_the_disc() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let list = asked.clone();
        let mut ctdb = Ctdb::new(Arc::new(move |url, _| {
            list.lock().unwrap().push(url.to_owned());
            None
        }));
        let toc = toc(&STARTS, END);
        for _ in 0..3 {
            ctdb.begin(&toc);
            let checks = ctdb.verify(VerifyRequest {
                toc: &toc,
                tracks: &[1],
                audio: &mut Tape::new(1, 230),
                time_limit: Duration::from_secs(20),
            });
            assert!(checks.is_empty());
        }
        let expected = "http://db.cuetools.net/lookup2.php?version=3&ctdb=1&fuzzy=0\
                        &metadata=none&toc=3:60:150:230";
        assert_eq!(*asked.lock().unwrap(), [expected]);
        assert!(expected.contains(Ctdb::HOST));
    }

    #[test]
    fn a_slow_service_does_not_hold_the_rip() {
        let mut ctdb = Ctdb::new(Arc::new(|_, _| {
            std::thread::sleep(Duration::from_secs(3));
            None
        }));
        let start = std::time::Instant::now();
        let checks = ctdb.verify(VerifyRequest {
            toc: &toc(&STARTS, END),
            tracks: &[1],
            audio: &mut Tape::new(1, 230),
            time_limit: Duration::from_millis(100),
        });
        assert!(checks.is_empty() && start.elapsed() < Duration::from_secs(2));
    }

    proptest! {
        #[test]
        fn no_answer_breaks_the_parser(body: Vec<u8>, text in "(<ctdb|<entry |[a-z]{1,5}=|[\"'<>/ =0-9a-fé]){0,60}") {
            parse(&body);
            parse(text.as_bytes());
            parse(format!("<ctdb><entry {text}").as_bytes());
        }

        #[test]
        fn damaged_answers_break_nothing(at in 0usize..200, byte: u8, cut in 0usize..400) {
            let mut body = answer(&[entry(&Tape { samples: vec![[1; 4]; 270 * 588], shift: 0 }, 3)]).into_bytes();
            let at = at % body.len();
            body[at] = byte;
            body.truncate(cut);
            parse(&body);
        }
    }
}
