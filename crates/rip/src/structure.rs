//! Pauses, indexes, codes and flags from the Q channel (kernel-spec 9). Never guesses.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use copycraft_core::{Lba, SplitMix64, Toc};
use copycraft_drive::{
    codes,
    qchannel::{QContent, QFrame, LEAD_OUT_TRACK},
    Speed, Want,
};
use serde::{Deserialize, Serialize};

use crate::{
    session::{ReadFailure, Session, Stop},
    Event, Warning,
};

/// How a pause was found. In order of preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// Halving the search range with short looks at the Q channel.
    Halving,
    /// The Q channel in one go around the start of the track.
    Linear,
    /// Moving the head and asking the drive where it is.
    Positioning,
}

/// The pause before a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Pause {
    /// Index 0 begins at `start`. That is the start of the track itself if there is no pause.
    Known { start: Lba, method: Method },
    /// Codes stand where the Q channel would tell the place. The pause has at least `least` and at
    /// most `most` sectors; with 0 and `most` there may be none.
    Hidden { least: u32, most: u32 },
    /// The Q channel does not tell. The start of the track comes from the table of contents.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackStructure {
    pub number: u8,
    /// Index 1.
    pub start: Lba,
    pub pause: Pause,
    /// Index 2 and later.
    pub indexes: Vec<Lba>,
    pub isrc: Option<String>,
    /// Set in the table of contents or in the Q channel.
    pub pre_emphasis: bool,
    pub copy_permitted: bool,
}

/// Audio before track 1 that the table of contents does not show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiddenTrack {
    pub end: Lba,
    /// At least one sample is not silent.
    pub has_audio: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscStructure {
    pub mcn: Option<String>,
    pub hidden_track: Option<HiddenTrack>,
    pub tracks: Vec<TrackStructure>,
}

const MOST_PROBES: u32 = 200;
/// The linear search reads at most so far before the start of the track.
const LINEAR_SECTORS: i32 = 10 * 75;
const HIDDEN_PROBES: i32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    track: u8,
    index: u8,
}

enum Boundary {
    At(i32, Method),
    /// In one of these sectors, which all hold codes, or in the one behind them.
    Hidden(Range<i32>),
    Unknown,
}

/// Collects what the Q channel says about single sectors.
pub(crate) struct Explorer<'s, 'a> {
    session: &'s mut Session<'a>,
    toc: &'s Toc,
    q_shift: i32,
    /// Slower speeds for places that are hard to read.
    slower: &'s [Speed],
    rng: SplitMix64,
    known: BTreeMap<i32, Place>,
    /// Valid Q data without a place: codes.
    placeless: BTreeSet<i32>,
    /// Sectors about which two frames disagreed.
    contradictory: BTreeSet<i32>,
    flags: BTreeMap<u8, (bool, bool)>,
}

/// Looks at the selected tracks. Only a lost drive or disc and a cancel end it early.
pub(crate) fn explore(
    session: &mut Session<'_>,
    toc: &Toc,
    tracks: &[u8],
    q_shift: i32,
    slower: &[Speed],
    seed: u64,
) -> Result<DiscStructure, Stop> {
    let mut explorer = Explorer {
        session,
        toc,
        q_shift,
        slower,
        rng: SplitMix64::keyed(seed, &[0x0B]),
        known: BTreeMap::new(),
        placeless: BTreeSet::new(),
        contradictory: BTreeSet::new(),
        flags: BTreeMap::new(),
    };
    explorer.run(tracks)
}

impl Explorer<'_, '_> {
    fn run(&mut self, tracks: &[u8]) -> Result<DiscStructure, Stop> {
        let mut structure = DiscStructure {
            mcn: self.code(None)?,
            hidden_track: self.hidden_track()?,
            tracks: Vec::new(),
        };
        for &number in tracks {
            let (Some(track), Some(range)) = (
                self.toc.track(number).copied(),
                self.toc.track_range(number),
            ) else {
                continue;
            };
            let pause = self.pause(number, range.start.0)?;
            match pause {
                Pause::Known { .. } => {}
                Pause::Hidden { least, most } => self.session.warn(Warning::PauseHidden {
                    track: number,
                    least,
                    most,
                }),
                Pause::Unknown => self.session.warn(Warning::PauseUnknown { track: number }),
            }
            let indexes = self.indexes(number, range.start.0..range.end.0)?;
            let isrc = self.code(Some((number, range.start.0..range.end.0)))?;
            let (pre_emphasis, copy_permitted) =
                self.flags.get(&number).copied().unwrap_or_default();
            let track = TrackStructure {
                number,
                start: range.start,
                pause,
                indexes,
                isrc,
                pre_emphasis: track.pre_emphasis || pre_emphasis,
                copy_permitted: track.copy_permitted || copy_permitted,
            };
            self.session.emit(Event::StructureFound {
                track: track.clone(),
            });
            structure.tracks.push(track);
        }
        Ok(structure)
    }

    fn pause(&mut self, number: u8, start: i32) -> Result<Pause, Stop> {
        let known = |start, method| Pause::Known {
            start: Lba(start),
            method,
        };
        let extents = self.toc.audio_extents();
        let extent = extents
            .iter()
            .find(|extent| (extent.start.0..extent.end.0).contains(&start));
        let first = extent.is_none_or(|extent| extent.first_track == number);
        if first && start == 0 {
            return Ok(known(0, Method::Halving));
        }
        if first {
            // Everything before track 1 belongs to its pause; elsewhere data tracks end.
            let from_zero = extent.is_some_and(|extent| extent.start.0 == 0);
            let seen = from_zero && self.look(0..start.min(self.block()))?;
            let pause = self.known.range(0..start).next();
            let in_pause = pause.is_some_and(|(_, p)| p.track == number && p.index == 0);
            return Ok(if seen && in_pause {
                known(0, Method::Halving)
            } else {
                Pause::Unknown
            });
        }
        let Some(before) = self.toc.track(number - 1).map(|track| track.start.0) else {
            return Ok(Pause::Unknown);
        };
        let found = self.boundary(before, start, &|place| place.track >= number)?;
        Ok(match found {
            Boundary::At(at, method) => known(at, method),
            Boundary::Hidden(codes) => Pause::Hidden {
                least: (start - codes.end) as u32,
                most: (start - codes.start) as u32,
            },
            Boundary::Unknown => Pause::Unknown,
        })
    }

    fn indexes(&mut self, number: u8, sectors: Range<i32>) -> Result<Vec<Lba>, Stop> {
        let probes = self.session.params.index_probes_per_track as i32;
        let block = self.block();
        for n in 1..=probes {
            let at = sectors.start
                + (i64::from(n) * sectors.len() as i64 / i64::from(probes + 1)) as i32;
            self.look(at..(at + block).min(sectors.end))?;
        }
        let mut indexes = Vec::new();
        let mut index = 2;
        loop {
            let own = |(_, place): &(&i32, &Place)| place.track == number && place.index > 0;
            let seen: Vec<(i32, u8)> = self
                .known
                .range(sectors.clone())
                .filter(own)
                .map(|(&lba, place)| (lba, place.index))
                .collect();
            let after = seen.iter().find(|(_, i)| *i >= index).map(|(lba, _)| *lba);
            let Some(after) = after else {
                return Ok(indexes);
            };
            let before = seen
                .iter()
                .rev()
                .find(|(lba, i)| *lba < after && *i < index);
            let before = before.map_or(sectors.start, |(lba, _)| *lba);
            let found = self.boundary(before, after, &|p| {
                p.track > number || p.track == number && p.index >= index
            })?;
            match found {
                Boundary::At(start, _) => indexes.push(Lba(start)),
                Boundary::Hidden(_) | Boundary::Unknown => {
                    let warning = Warning::IndexUnknown {
                        track: number,
                        index,
                    };
                    self.session.warn(warning);
                    return Ok(indexes);
                }
            }
            index += 1;
        }
    }

    /// First sector for which `is_after` holds. It holds at `after` and not at `before`.
    fn boundary(
        &mut self,
        before: i32,
        after: i32,
        is_after: &dyn Fn(Place) -> bool,
    ) -> Result<Boundary, Stop> {
        let bounds = (before, after);
        let mut method = Method::Halving;
        let mut shifts = 0;
        let mut step = 0;
        let mut reach = 0;
        let mut codes = None;
        for _ in 0..MOST_PROBES {
            let Some((low, high)) = self.narrow(bounds, is_after) else {
                break;
            };
            if high - low == 1 && self.is_supported(bounds, low, high, is_after) {
                self.restore_speed(step, high)?;
                return Ok(Boundary::At(high, method));
            }
            // Codes hide the place of their sector. Looking again does not help.
            let hidden = high - low > 1 && (low + 1..high).all(|s| self.placeless.contains(&s));
            if hidden {
                if self.is_supported(bounds, low, high, is_after) {
                    codes = Some(low + 1..high);
                }
                break;
            }
            let block = self.block();
            // Most pauses are short, so look near the start of the track first.
            let centre = if low == before && high - low > block && shifts == 0 {
                reach = (4 * reach).max(block / 2);
                (high - reach).max((low + high) / 2)
            } else {
                (low + high) / 2
            };
            let shift = match shifts {
                0 => 0,
                _ => {
                    let most = i64::from(self.session.params.q_retry_max_shift);
                    let shift = self.rng.between(1, most) as i32;
                    if self.rng.below(2) == 0 {
                        shift
                    } else {
                        -shift
                    }
                }
            };
            let first = (centre - block / 2 + shift).max(before);
            self.look(first..first + block)?;
            if self.narrow(bounds, is_after) != Some((low, high)) {
                shifts = 0;
                continue;
            }
            shifts += 1;
            if shifts <= self.session.params.q_retry_shifts {
                continue;
            }
            shifts = 1;
            if let Some(&speed) = self.slower.get(step) {
                step += 1;
                self.session.set_speed(speed, Lba(high))?;
            } else if method == Method::Halving {
                method = Method::Linear;
                let first = low.max(high - LINEAR_SECTORS);
                for at in (first..high + block).step_by(block as usize) {
                    self.look(at..at + block)?;
                }
            } else {
                break;
            }
        }
        let found = self.by_position(bounds, is_after)?;
        self.restore_speed(step, after)?;
        Ok(match (found, codes) {
            (Some(start), _) => Boundary::At(start, Method::Positioning),
            (None, Some(codes)) => Boundary::Hidden(codes),
            (None, None) => Boundary::Unknown,
        })
    }

    fn restore_speed(&mut self, steps: usize, at: i32) -> Result<(), Stop> {
        if steps > 0 {
            self.session.set_speed(Speed::MAX, Lba(at))?;
        }
        Ok(())
    }

    /// Last known sector before and first known sector after the boundary. `None` if the frames
    /// contradict each other.
    fn narrow(
        &self,
        (before, after): (i32, i32),
        is_after: &dyn Fn(Place) -> bool,
    ) -> Option<(i32, i32)> {
        let (mut low, mut high) = (before, after);
        for (&lba, &place) in self.known.range(before + 1..after) {
            if is_after(place) {
                high = high.min(lba);
            } else {
                low = lba;
            }
        }
        (low < high).then_some((low, high))
    }

    /// Two entries on each side must agree. The ends of the search count as known.
    fn is_supported(
        &self,
        (before, after): (i32, i32),
        low: i32,
        high: i32,
        is_after: &dyn Fn(Place) -> bool,
    ) -> bool {
        let agree = |sectors: Range<i32>, wanted: bool| {
            let places = self.known.range(sectors);
            places
                .filter(|(_, place)| is_after(**place) == wanted)
                .count()
        };
        (low == before || agree(low - 3..low, false) > 0)
            && (high == after || agree(high + 1..high + 4, true) > 0)
    }

    /// Last resort: moves the head sector by sector and asks where it is.
    fn by_position(
        &mut self,
        bounds: (i32, i32),
        is_after: &dyn Fn(Place) -> bool,
    ) -> Result<Option<i32>, Stop> {
        let mut answers: BTreeMap<i32, bool> = BTreeMap::new();
        let Some((mut low, mut high)) = self.narrow(bounds, is_after) else {
            return Ok(None);
        };
        while high - low > 1 {
            let middle = (low + high) / 2;
            // A silent sector may be skipped, but the boundary needs its direct neighbours.
            let near = [0, 1, -1, 2, -2].map(|d| middle + d);
            let mut answer = None;
            for lba in near.into_iter().filter(|lba| (low + 1..high).contains(lba)) {
                if let Some(place) = self.position(lba)? {
                    answer = Some((lba, is_after(place)));
                    break;
                }
            }
            match answer {
                Some((lba, after)) => {
                    answers.insert(lba, after);
                    if after {
                        high = lba;
                    } else {
                        low = lba;
                    }
                }
                None => return Ok(None),
            }
        }
        for (lba, wanted) in [
            (low - 1, false),
            (low, false),
            (high, true),
            (high + 1, true),
        ] {
            if lba <= bounds.0 || lba >= bounds.1 {
                continue;
            }
            match self.position(lba)? {
                Some(place) if is_after(place) == wanted => {}
                _ => return Ok(None),
            }
        }
        Ok(Some(high))
    }

    fn position(&mut self, lba: i32) -> Result<Option<Place>, Stop> {
        let answer = self.session.ask(|drive| drive.position(Lba(lba)))?;
        Ok(answer.and_then(|frame| match self.read_frame(&frame) {
            Some((named, place)) if named == lba => Some(place),
            _ => None,
        }))
    }

    fn block(&self) -> i32 {
        let want = Want { c2: false, q: true };
        let most = self.session.params.q_block_sectors;
        self.session.drive.max_block(want).min(most).max(1) as i32
    }

    /// Reads the Q channel of some sectors. `false` if nothing useful came back.
    fn look(&mut self, sectors: Range<i32>) -> Result<bool, Stop> {
        let count = sectors.len().max(1) as u32;
        let want = Want { c2: false, q: true };
        let first = sectors.start - self.q_shift;
        let frames = match self.session.read_with(Lba(first), count, want) {
            Ok(block) => block.q.unwrap_or_default(),
            Err(ReadFailure::Unreadable) => return Ok(false),
            Err(ReadFailure::Stop(stop)) => return Err(stop),
        };
        let mut useful = false;
        for (lba, frame) in (sectors.start..).zip(&frames) {
            if let Some((named, place)) = self.read_frame(frame) {
                useful = true;
                if self.contradictory.contains(&named) {
                    continue;
                }
                let old = self.known.insert(named, place);
                if old.is_some_and(|old| old != place) {
                    self.known.remove(&named);
                    self.contradictory.insert(named);
                }
            } else if frame.crc_ok && matches!(frame.content, QContent::Mcn(_) | QContent::Isrc(_))
            {
                self.placeless.insert(lba);
            }
        }
        Ok(useful)
    }

    /// The place a frame names, if its checksum is right and its two times fit the table of
    /// contents. So a wrong address is noticed even with a valid checksum.
    fn read_frame(&mut self, frame: &QFrame) -> Option<(i32, Place)> {
        let QContent::Position {
            track,
            index,
            lba,
            relative,
            pre_emphasis,
            copy_permitted,
            data,
        } = frame.content
        else {
            return None;
        };
        if !frame.crc_ok || data {
            return None;
        }
        let start = if track == LEAD_OUT_TRACK {
            self.toc
                .sessions()
                .iter()
                .map(|s| s.lead_out.0)
                .find(|&end| lba.0 - relative == end)?
        } else {
            self.toc.track(track)?.start.0
        };
        let fits = if index == 0 {
            // Discs disagree on whether the pause counts down to 0 or to 1.
            (0..=1).contains(&(start - lba.0 - relative))
        } else {
            lba.0 - relative == start
        };
        if !fits {
            return None;
        }
        if track != LEAD_OUT_TRACK && index > 0 {
            self.flags.insert(track, (pre_emphasis, copy_permitted));
        }
        Some((lba.0, Place { track, index }))
    }

    /// Looks at a few places before track 1.
    fn hidden_track(&mut self) -> Result<Option<HiddenTrack>, Stop> {
        let extents = self.toc.audio_extents();
        let Some(end) = extents
            .iter()
            .find(|extent| extent.start.0 == 0)
            .and_then(|extent| Some(self.toc.track(extent.first_track)?.start))
            .filter(|end| end.0 > 0)
        else {
            return Ok(None);
        };
        let block = self.block().min(end.0);
        let mut has_audio = false;
        for n in 0..HIDDEN_PROBES {
            let at = (end.0 - block) / (HIDDEN_PROBES - 1) * n;
            match self
                .session
                .read_with(Lba(at), block as u32, Want::default())
            {
                Ok(found) => {
                    has_audio = found.audio.iter().any(|&byte| byte != 0);
                }
                Err(ReadFailure::Unreadable) => {}
                Err(ReadFailure::Stop(stop)) => return Err(stop),
            }
            if has_audio {
                break;
            }
        }
        Ok(Some(HiddenTrack { end, has_audio }))
    }

    /// The MCN, or the ISRC of a track. Two of three readings must agree and be well formed.
    fn code(&mut self, track: Option<(u8, Range<i32>)>) -> Result<Option<String>, Stop> {
        let readings = self.session.params.code_readings;
        let mut seen: Vec<String> = Vec::new();
        for n in 0..readings as i32 {
            let code = match &track {
                None => self.session.ask(|drive| drive.mcn())?,
                Some((number, range)) => {
                    // Some drives return the code of the track the head is in.
                    let middle = range.start + range.len() as i32 / 2 + n;
                    match self.session.read_with(Lba(middle), 1, Want::default()) {
                        Err(ReadFailure::Stop(stop)) => return Err(stop),
                        Ok(_) | Err(ReadFailure::Unreadable) => {}
                    }
                    self.session.ask(|drive| drive.isrc(*number))?
                }
            };
            let valid = |code: &String| match track {
                None => codes::is_valid_mcn(code),
                Some(_) => codes::is_valid_isrc(code),
            };
            let Some(code) = code.flatten().filter(valid) else {
                continue;
            };
            if seen.contains(&code) {
                return Ok(Some(code));
            }
            seen.push(code);
        }
        Ok(None)
    }
}
