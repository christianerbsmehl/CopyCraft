//! The picture of the disc while it is read. Knows every sector, and tells the window only which
//! cells of the picture changed.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use copycraft_core::{Confidence, Toc};
use copycraft_rip::{Event, Note, Reason, State};

use crate::view::{CellState, PlaceView, RepairView, RipNews};

/// More than the picture of a disc can show side by side.
const CELLS: u32 = 2400;
/// Damaged places the window lists.
const LATEST: usize = 5;
/// Damaged sectors the window gets one by one. Enough to find a scratch.
const DAMAGE: usize = 20_000;

/// Sectors up to the end of the disc.
pub fn sectors(toc: &Toc) -> u32 {
    let end = toc.sessions().last().map_or(0, |last| last.lead_out.0);
    end.max(1) as u32
}

/// Cell `c` begins with sector `c * sectors / cells`, rounded up.
pub fn cells(sectors: u32) -> u16 {
    sectors.min(CELLS) as u16
}

pub struct DiscMap {
    sectors: Vec<CellState>,
    /// What is read, in ascending order.
    chosen: Vec<Range<i32>>,
    /// What the window knows.
    sent: Vec<CellState>,
    changed: BTreeSet<usize>,
    /// Single sectors with trouble, as the window knows them.
    damage: BTreeMap<i32, CellState>,
    damage_changed: BTreeSet<i32>,
    /// Apart from each other; the one read last is at the end.
    places: Vec<PlaceView>,
    places_changed: bool,
    state: State,
    /// Everything before this sector was read in this state.
    at: i32,
}

impl DiscMap {
    pub fn new(toc: &Toc, tracks: &[u8]) -> Self {
        let total = sectors(toc);
        let ranges = tracks.iter().filter_map(|&number| toc.track_range(number));
        let mut chosen: Vec<_> = ranges.map(|range| range.start.0..range.end.0).collect();
        chosen.sort_by_key(|range| range.start);
        Self {
            sectors: vec![CellState::Unread; total as usize],
            chosen,
            sent: vec![CellState::Unread; cells(total).into()],
            changed: BTreeSet::new(),
            damage: BTreeMap::new(),
            damage_changed: BTreeSet::new(),
            places: Vec::new(),
            places_changed: false,
            state: State::Prepare,
            at: 0,
        }
    }

    pub fn event(&mut self, event: &Event) {
        match event {
            Event::StateChanged { state } => self.enter(*state),
            Event::Progress { state, sector, .. } if *state == self.state => {
                self.passed(sector.0);
            }
            Event::Restored { from, to, readings } => {
                let new = match readings {
                    1 => CellState::Read,
                    _ => CellState::Compared,
                };
                self.change(from.0..to.0, |_| new);
            }
            Event::SectorSuspect { from, to, .. } => {
                self.change(from.0..to.0, |_| CellState::Suspect);
                self.damaged(from.0..to.0);
            }
            Event::WindowPass {
                from,
                to,
                damage,
                open,
                ..
            } => {
                let damage = damage.map_or(from.0..to.0, |(from, to)| from.0..to.0);
                if *open == 0 {
                    self.change(from.0..to.0, |old| match old {
                        CellState::Suspect | CellState::Reread => CellState::Settled,
                        old => old,
                    });
                } else {
                    // Which sectors differ is not said, only that some in here do.
                    self.change(damage.clone(), |old| match old {
                        CellState::Read | CellState::Compared => CellState::Reread,
                        old => old,
                    });
                }
                self.read_again(damage, *open);
            }
            Event::Finished { .. } => {
                // From here on the grades count, not what the last pass thought.
                for place in &mut self.places {
                    let sectors = &self.sectors[place.from as usize..place.to as usize];
                    let bad =
                        |s: &&CellState| matches!(s, CellState::Uncertain | CellState::Missing);
                    place.open = sectors.iter().filter(bad).count() as u32;
                }
                self.places_changed = true;
            }
            Event::SectorResolved { grade } => {
                let new = match grade.confidence {
                    Confidence::Missing => CellState::Missing,
                    Confidence::Uncertain => CellState::Uncertain,
                    Confidence::Repeated => CellState::Repeated,
                    Confidence::Confirmed => CellState::Confirmed,
                };
                self.change(grade.from.0..grade.to.0, |_| new);
                // An unknown cache makes a whole disc uncertain, but damages nothing.
                let notes = [Note::Differed, Note::C2Hint];
                if grade.notes.iter().any(|note| notes.contains(note))
                    || grade.reasons.contains(&Reason::C2Reported)
                {
                    self.damaged(grade.from.0..grade.to.0);
                }
            }
            _ => {}
        }
    }

    fn damaged(&mut self, range: Range<i32>) {
        for sector in range.start.max(0)..range.end.min(self.sectors.len() as i32) {
            if self.damage.len() < DAMAGE && !self.damage.contains_key(&sector) {
                self.damage.insert(sector, CellState::Unread);
                self.damage_changed.insert(sector);
            }
        }
    }

    pub fn damage_count(&self) -> usize {
        self.damage.len()
    }

    pub fn damaged_sectors(&self) -> Vec<i32> {
        self.damage.keys().copied().collect()
    }

    /// A place grows if new doubts come up next to it.
    fn read_again(&mut self, damage: Range<i32>, open: u32) {
        let end = self.sectors.len() as i32;
        let mut place = PlaceView {
            from: damage.start.clamp(0, end),
            to: damage.end.clamp(0, end),
            pass: 1,
            open,
        };
        self.places.retain(|old| {
            let apart = old.to <= place.from || place.to <= old.from;
            if !apart {
                place.from = place.from.min(old.from);
                place.to = place.to.max(old.to);
                place.pass = place.pass.max(old.pass + 1);
            }
            apart
        });
        self.places.push(place);
        self.places_changed = true;
    }

    fn repair(&mut self) -> Option<RepairView> {
        std::mem::take(&mut self.places_changed).then(|| RepairView {
            done: self.places.iter().filter(|place| place.open == 0).count() as u32,
            places: self.places.len() as u32,
            open: self.places.iter().map(|place| place.open).sum(),
            latest: self.places.iter().rev().take(LATEST).copied().collect(),
        })
    }

    fn enter(&mut self, state: State) {
        if state == State::FastPass {
            // Also if the rip has to start over.
            self.places.clear();
            self.change(0..i32::MAX, |_| CellState::Unread);
        } else if !matches!(state, State::Aborted | State::Failed | State::Finalize) {
            // Progress is not told for every sector.
            self.passed(i32::MAX);
        }
        self.state = state;
        self.at = 0;
    }

    fn passed(&mut self, end: i32) {
        let step = match self.state {
            State::FastPass => (CellState::Unread, CellState::Read),
            State::SecondPass => (CellState::Read, CellState::Compared),
            _ => return,
        };
        for range in self.chosen.clone() {
            let new = range.start.max(self.at)..range.end.min(end);
            self.change(new, |old| if old == step.0 { step.1 } else { old });
        }
        self.at = self.at.max(end);
    }

    fn change(&mut self, range: Range<i32>, new: impl Fn(CellState) -> CellState) {
        let (total, cells) = (self.sectors.len(), self.sent.len());
        let start = range.start.max(0) as usize;
        let end = (range.end.max(0) as usize).min(total);
        for sector in start..end {
            let old = self.sectors[sector];
            self.sectors[sector] = new(old);
            if self.sectors[sector] != old {
                self.changed.insert(sector * cells / total);
                if self.damage.contains_key(&(sector as i32)) {
                    self.damage_changed.insert(sector as i32);
                }
            }
        }
    }

    /// What changed since the last call. A cell shows its worst sector.
    pub fn news(&mut self) -> Option<RipNews> {
        let (total, count) = (self.sectors.len(), self.sent.len());
        let mut cells = Vec::new();
        for cell in std::mem::take(&mut self.changed) {
            let start = (cell * total).div_ceil(count);
            let end = ((cell + 1) * total).div_ceil(count);
            let worst = self.sectors[start..end].iter().max().copied();
            let worst = worst.unwrap_or(CellState::Unread);
            if self.sent[cell] != worst {
                self.sent[cell] = worst;
                cells.push((cell as u16, worst));
            }
        }
        let mut damage = Vec::new();
        for sector in std::mem::take(&mut self.damage_changed) {
            let now = self.sectors[sector as usize];
            if self.damage.insert(sector, now) != Some(now) {
                damage.push((sector, now));
            }
        }
        let repair = self.repair();
        let new = !cells.is_empty() || !damage.is_empty() || repair.is_some();
        new.then_some(RipNews::Map {
            cells,
            damage,
            repair,
        })
    }
}

#[cfg(test)]
mod tests {
    use copycraft_core::{Lba, TocTrack};
    use copycraft_drive::Speed;
    use copycraft_rip::{GradeRange, RipStatus, Suspicion};

    use super::*;

    /// Two tracks of 180,000 sectors; a cell holds 150.
    fn map(tracks: &[u8]) -> DiscMap {
        let track = |number, start| TocTrack {
            number,
            session: 1,
            start: Lba(start),
            kind: copycraft_core::TrackKind::Audio,
            pre_emphasis: false,
            copy_permitted: false,
        };
        let tracks_of_disc = vec![track(1, 0), track(2, 180_000)];
        let toc = Toc::from_single_lead_out(tracks_of_disc, Lba(360_000)).unwrap();
        DiscMap::new(&toc, tracks)
    }

    fn enter(map: &mut DiscMap, state: State) {
        map.event(&Event::StateChanged { state });
    }

    fn progress(map: &mut DiscMap, state: State, sector: i32) {
        map.event(&Event::Progress {
            state,
            done: 0,
            total: 1,
            sector: Lba(sector),
            speed: Speed(40),
            reread: None,
            reread_left_ms: None,
        });
    }

    fn suspect(map: &mut DiscMap, sector: i32) {
        map.event(&Event::SectorSuspect {
            from: Lba(sector),
            to: Lba(sector + 1),
            cause: Suspicion::C2Reported,
        });
    }

    /// The window lies differently each time, the damage does not.
    fn window(map: &mut DiscMap, open: u32) {
        map.event(&Event::WindowPass {
            from: Lba(1300 + 10 * open as i32),
            to: Lba(1900),
            damage: Some((Lba(1510), Lba(1520))),
            pass: 1,
            speed: Speed(40),
            open,
        });
    }

    fn changed(map: &mut DiscMap) -> Vec<(u16, CellState)> {
        match map.news() {
            Some(RipNews::Map { cells, .. }) => cells,
            _ => Vec::new(),
        }
    }

    #[test]
    fn only_chosen_tracks_light_up() {
        let mut map = map(&[2]);
        enter(&mut map, State::FastPass);
        progress(&mut map, State::FastPass, 180_300);
        let two = [(1200, CellState::Read), (1201, CellState::Read)];
        assert_eq!(changed(&mut map), two);
        assert!(map.news().is_none());
        // The rest was read as well, or the next state would not have come.
        enter(&mut map, State::Verify);
        assert_eq!(changed(&mut map).len(), 1198);
    }

    #[test]
    fn a_damaged_place_glows_until_it_was_read_enough() {
        let mut map = map(&[1, 2]);
        enter(&mut map, State::FastPass);
        suspect(&mut map, 1510);
        enter(&mut map, State::SecondPass);
        enter(&mut map, State::Refine);
        let cells = changed(&mut map);
        assert_eq!(
            cells[9..12].iter().map(|c| c.1).collect::<Vec<_>>(),
            [CellState::Compared, CellState::Suspect, CellState::Compared]
        );
        window(&mut map, 3);
        assert_eq!(changed(&mut map), []);
        window(&mut map, 0);
        let Some(RipNews::Map {
            cells,
            damage,
            repair,
        }) = map.news()
        else {
            panic!("nothing new");
        };
        assert_eq!(cells, [(10, CellState::Settled)]);
        assert_eq!(damage, [(1510, CellState::Settled)]);
        let place = PlaceView {
            from: 1510,
            to: 1520,
            pass: 2,
            open: 0,
        };
        let repair = repair.unwrap();
        assert_eq!((repair.done, repair.places, repair.open), (1, 1, 0));
        assert_eq!(repair.latest, [place]);
        // The last word has the grade.
        map.event(&Event::SectorResolved {
            grade: GradeRange {
                from: Lba(1510),
                to: Lba(1511),
                confidence: Confidence::Uncertain,
                reasons: Vec::new(),
                notes: Vec::new(),
            },
        });
        assert_eq!(changed(&mut map), [(10, CellState::Uncertain)]);
        map.event(&Event::Finished {
            status: RipStatus::Completed,
        });
        let Some(RipNews::Map { repair, .. }) = map.news() else {
            panic!("nothing new");
        };
        assert_eq!(
            repair.map(|repair| (repair.done, repair.open)),
            Some((0, 1))
        );
    }

    /// What was read before an interruption lights up at once.
    #[test]
    fn a_resumed_rip_shows_what_it_has() {
        let mut map = map(&[1, 2]);
        let restored = |from, to, readings| Event::Restored {
            from: Lba(from),
            to: Lba(to),
            readings,
        };
        enter(&mut map, State::Prepare);
        enter(&mut map, State::FastPass);
        map.event(&restored(0, 150, 2));
        map.event(&restored(150, 300, 1));
        suspect(&mut map, 160);
        let expected = [(0, CellState::Compared), (1, CellState::Suspect)];
        assert_eq!(changed(&mut map), expected);
        progress(&mut map, State::FastPass, 450);
        assert_eq!(changed(&mut map), [(2, CellState::Read)]);
    }

    #[test]
    fn a_cancelled_pass_leaves_the_rest_dark() {
        let mut map = map(&[1, 2]);
        enter(&mut map, State::FastPass);
        progress(&mut map, State::FastPass, 150);
        enter(&mut map, State::Aborted);
        assert_eq!(changed(&mut map), [(0, CellState::Read)]);
    }

    /// CC-077: four updates a second with 350,000 sectors.
    #[test]
    fn a_whole_disc_is_quick_enough() {
        let mut map = map(&[1, 2]);
        enter(&mut map, State::FastPass);
        let start = std::time::Instant::now();
        for sector in (0..360_000).step_by(26) {
            suspect(&mut map, sector);
            progress(&mut map, State::FastPass, sector);
        }
        assert_eq!(changed(&mut map).len(), 2400);
        assert!(start.elapsed().as_millis() < 250, "{:?}", start.elapsed());
    }
}
