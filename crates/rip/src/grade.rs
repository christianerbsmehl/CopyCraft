use copycraft_core::{Confidence, Lba};
use serde::{Deserialize, Serialize};

use crate::{Event, TimedEvent, TrackVerdict};

/// Why a sector is uncertain (kernel-spec 7.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Some bit does not lead clearly enough.
    SmallMargin,
    /// Too few readings are equal in the whole sector.
    TooFewEqual,
    /// Put together from several readings; none looked like the result.
    Composite,
    /// Trustworthy C2 reported an error at least once, or any C2 left too few of the equal readings
    /// without a report.
    C2Reported,
    /// The place of the sector on the disc is a guess.
    SeamAmbiguous,
    /// The cache of the drive is unknown, so no reading is surely independent.
    UnsafeDrive,
    ReadOnce,
    /// The parity data of a database expect something else.
    ParityContradicts,
}

/// Worth knowing, but without influence on the grade.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Note {
    /// Readings differed at some time.
    Differed,
    /// C2 of unproven quality reported an error in some reading.
    C2Hint,
    /// The data come from the parity data of a database, not from the drive.
    Repaired,
    /// The drive cannot read beyond the edge of the disc; the rest of the sector is silence.
    Padded,
}

/// Consecutive sectors with the same grade for the same reasons.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GradeRange {
    pub from: Lba,
    /// Exclusive.
    pub to: Lba,
    pub confidence: Confidence,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<Reason>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
}

impl GradeRange {
    fn continues(&self, next: &Self) -> bool {
        self.to == next.from
            && self.confidence == next.confidence
            && self.reasons == next.reasons
            && self.notes == next.notes
    }

    /// Adds a range behind the others and joins it with the last one if they agree.
    pub(crate) fn append(ranges: &mut Vec<Self>, next: Self) {
        match ranges.last_mut() {
            Some(last) if last.continues(&next) => last.to = next.to,
            _ => ranges.push(next),
        }
    }
}

/// Recovers the grades from the events of a log alone.
pub fn replay_grades(events: &[TimedEvent]) -> Vec<GradeRange> {
    let mut grades: Vec<GradeRange> = Vec::new();
    for event in events {
        if let Event::SectorResolved { grade } = &event.event {
            // A later decision replaces an earlier one.
            grades.retain(|old| old.to <= grade.from || grade.to <= old.from);
            grades.push(grade.clone());
        }
    }
    grades.sort_by_key(|grade| grade.from);
    grades
}

/// What is shown for a track: always the worst that applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackStatus {
    /// At least one sector is missing.
    Incomplete,
    /// At least one sector is uncertain.
    Uncertain,
    /// Everything was read equal several times. That is no proof.
    Unverified,
    /// A database confirms it, but only after a repair changed data.
    ConfirmedAfterRepair,
    /// A database confirms every sector it covers.
    Confirmed,
}

impl TrackStatus {
    /// `uncovered` tells whether the database cannot vouch for a sector (kernel-spec 7.4).
    pub(crate) fn of<'a>(
        grades: impl Iterator<Item = &'a GradeRange>,
        verdict: &TrackVerdict,
        uncovered: impl Fn(&GradeRange) -> bool,
    ) -> Self {
        let known = matches!(verdict, TrackVerdict::Match { .. });
        grades
            .map(|grade| match grade.confidence {
                Confidence::Missing => Self::Incomplete,
                Confidence::Uncertain => Self::Uncertain,
                Confidence::Repeated if known && uncovered(grade) => Self::Confirmed,
                Confidence::Repeated => Self::Unverified,
                Confidence::Confirmed => Self::Confirmed,
            })
            .min()
            .unwrap_or(Self::Incomplete)
    }
}
