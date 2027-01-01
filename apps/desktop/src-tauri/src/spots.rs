//! What a finished rip knows about single places on the disc, for whoever asks (R-U2).

use std::{collections::BTreeSet, ops::Range};

use copycraft_core::{Confidence, Lba};
use copycraft_rip::{DisputedSector, GradeRange, Note, Reason, RipReport};

use crate::view::{CellState, SpotView};

/// Trouble that is closer together is one place. A scratch often leaves some sectors alone.
const JOIN: i32 = 10;

/// Outlives the rip until the next one.
pub struct Spots {
    tracks: Vec<(u8, Range<i32>)>,
    /// In ascending order, like everything here.
    grades: Vec<GradeRange>,
    disputed: Vec<DisputedSector>,
    /// Places with trouble.
    places: Vec<Range<i32>>,
}

/// An unknown cache or a cancelled rip makes whole tracks uncertain, but damages no place.
fn in_trouble(grade: &GradeRange) -> bool {
    let general = [Reason::UnsafeDrive, Reason::ReadOnce];
    grade.confidence == Confidence::Missing
        || grade.reasons.iter().any(|reason| !general.contains(reason))
        || grade.notes.iter().any(|note| *note != Note::Padded)
}

fn places(grades: &[GradeRange]) -> Vec<Range<i32>> {
    let mut places: Vec<Range<i32>> = Vec::new();
    for grade in grades.iter().filter(|grade| in_trouble(grade)) {
        match places.last_mut() {
            Some(last) if grade.from.0 - last.end <= JOIN => last.end = grade.to.0,
            _ => places.push(grade.from.0..grade.to.0),
        }
    }
    places
}

impl Spots {
    pub fn new(report: &RipReport) -> Self {
        let ranges = report.tracks.iter();
        let mut tracks: Vec<_> = ranges
            .map(|track| (track.number, track.range.start.0..track.range.end.0))
            .collect();
        tracks.sort_by_key(|(_, range)| range.start);
        let mut grades = report.grades.clone();
        grades.sort_by_key(|grade| grade.from);
        let mut disputed = report.disputed.clone();
        disputed.sort_by_key(|sector| sector.sector);

        let places = places(&grades);
        Self {
            tracks,
            grades,
            disputed,
            places,
        }
    }

    pub fn count(&self) -> u32 {
        self.places.len() as u32
    }

    pub fn first(&self) -> Option<i32> {
        self.places.first().map(|place| place.start)
    }

    /// The place with trouble next to `sector`, but at most `within` sectors away. Otherwise the
    /// sector itself. `None`: it was not to be read.
    pub fn near(&self, sector: i32, within: u32) -> Option<SpotView> {
        let away = |place: &Range<i32>| {
            let before = place.start.saturating_sub(sector);
            let behind = sector.saturating_sub(place.end - 1);
            before.max(behind).max(0) as u32
        };
        let places = self.places.iter().enumerate();
        let nearest = places
            .map(|(at, place)| (away(place), at))
            .min()
            .filter(|(away, _)| *away <= within);
        let (range, number) = match nearest {
            Some((_, at)) => (self.places[at].clone(), Some(at as u32 + 1)),
            None => (sector..sector + 1, None),
        };
        self.describe(range, number)
    }

    fn describe(&self, range: Range<i32>, number: Option<u32>) -> Option<SpotView> {
        let (track, whole) = self.tracks.iter().find(|(_, t)| t.contains(&range.start))?;
        let first = self.grades.partition_point(|g| g.to.0 <= range.start);
        let grades = self.grades[first..].iter();
        let grades = grades.take_while(|grade| grade.from.0 < range.end);

        let mut sectors = [0; 4];
        let (mut reasons, mut notes) = (BTreeSet::new(), BTreeSet::new());
        for grade in grades {
            let part = grade.to.0.min(range.end) - grade.from.0.max(range.start);
            sectors[grade.confidence as usize] += part as u32;
            reasons.extend(&grade.reasons);
            notes.extend(&grade.notes);
        }
        let names = [
            CellState::Missing,
            CellState::Uncertain,
            CellState::Repeated,
            CellState::Confirmed,
        ];
        let known = names.into_iter().zip(sectors);

        let from = |lba: i32| self.disputed.partition_point(|d| d.sector < Lba(lba));
        let disputed = &self.disputed[from(range.start)..from(range.end)];
        let readings = disputed.iter().map(|sector| sector.readings.len() as u32);
        let reported =
            |sector: &&DisputedSector| sector.readings.iter().any(|r| r.marked_bytes > 0);

        let before = self.places.partition_point(|p| p.start < range.start);
        let after = self.places.partition_point(|p| p.start < range.end);
        Some(SpotView {
            track: *track,
            start: range.start - whole.start,
            from: range.start,
            to: range.end,
            number,
            grades: known.filter(|(_, count)| *count > 0).collect(),
            reasons: reasons.into_iter().collect(),
            notes: notes.into_iter().collect(),
            readings: readings.clone().min().zip(readings.max()),
            reported: disputed.iter().filter(reported).count() as u32,
            previous: before.checked_sub(1).map(|at| self.places[at].start),
            next: self.places.get(after).map(|place| place.start),
        })
    }
}

#[cfg(test)]
mod tests {
    use copycraft_drive::Speed;
    use copycraft_rip::ReadingReport;

    use super::*;

    fn grade(range: Range<i32>, confidence: Confidence, reasons: &[Reason]) -> GradeRange {
        GradeRange {
            from: Lba(range.start),
            to: Lba(range.end),
            confidence,
            reasons: reasons.to_vec(),
            notes: Vec::new(),
        }
    }

    fn disputed(sector: i32, marks: &[u32]) -> DisputedSector {
        let readings = marks
            .iter()
            .zip(1..)
            .map(|(&marked_bytes, pass)| ReadingReport {
                pass,
                variant: 0,
                speed: Speed(40),
                marked_bytes,
            });
        DisputedSector {
            sector: Lba(sector),
            margin: 0,
            readings: readings.collect(),
        }
    }

    fn disc() -> Spots {
        use Confidence::{Confirmed, Missing, Repeated, Uncertain};
        let grades = vec![
            grade(0..100, Repeated, &[]),
            grade(
                100..104,
                Uncertain,
                &[Reason::TooFewEqual, Reason::C2Reported],
            ),
            grade(104..110, Repeated, &[]),
            grade(110..111, Uncertain, &[Reason::SmallMargin]),
            grade(111..1000, Repeated, &[]),
            grade(2000..2990, Confirmed, &[]),
            grade(2990..3000, Missing, &[]),
        ];
        Spots {
            tracks: vec![(1, 0..1000), (3, 2000..3000)],
            places: places(&grades),
            grades,
            disputed: vec![disputed(101, &[4, 0, 0]), disputed(110, &[0; 17])],
        }
    }

    #[test]
    fn a_place_tells_all_about_its_sectors() {
        let spots = disc();
        assert_eq!((spots.count(), spots.first()), (2, Some(100)));
        let spot = spots.near(101, 0).unwrap();
        assert_eq!((spot.track, spot.from, spot.to), (1, 100, 111));
        let grades = [(CellState::Uncertain, 5), (CellState::Repeated, 6)];
        assert_eq!(spot.grades, grades);
        let reasons = [Reason::SmallMargin, Reason::TooFewEqual, Reason::C2Reported];
        assert_eq!(spot.reasons, reasons);
        assert_eq!((spot.readings, spot.reported), (Some((3, 17)), 1));
        assert_eq!(
            (spot.number, spot.previous, spot.next),
            (Some(1), None, Some(2990))
        );
        let last = spots.near(2990, 0).unwrap();
        assert_eq!((last.track, last.start), (3, 990));
        assert_eq!((last.previous, last.next), (Some(100), None));
    }

    #[test]
    fn a_click_next_to_a_place_finds_it() {
        let spots = disc();
        assert_eq!(spots.near(95, 5).unwrap().number, Some(1));
        assert_eq!(spots.near(114, 4).unwrap().number, Some(1));
        // Too far away: only the sector itself, with the way to both neighbours.
        let spot = spots.near(115, 4).unwrap();
        assert_eq!((spot.from, spot.to, spot.number), (115, 116, None));
        assert_eq!(spot.grades, [(CellState::Repeated, 1)]);
        assert_eq!((spot.readings, spot.reported), (None, 0));
        assert_eq!((spot.previous, spot.next), (Some(100), Some(2990)));
        assert!(spots.near(1500, 0).is_none());
    }

    #[test]
    fn an_unknown_cache_is_no_place() {
        let general = [Reason::UnsafeDrive, Reason::ReadOnce];
        let grades = [grade(0..1000, Confidence::Uncertain, &general)];
        assert!(places(&grades).is_empty());
    }
}
