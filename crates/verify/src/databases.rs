use std::time::Instant;

use copycraft_core::Toc;
use copycraft_rip::{
    ParityAnswer, RepairOffer, RepairRequest, TrackCheck, TrackVerdict, Verifier, VerifyRequest,
};

use crate::{AccurateRip, Ctdb, FoundShift};

/// All databases that are switched on, as one verifier.
#[derive(Default)]
pub struct Databases {
    pub ctdb: Option<Ctdb>,
    pub accuraterip: Option<AccurateRip>,
}

impl Databases {
    /// Shifts at which entries of the last disc fitted, best supported first.
    pub fn shifts(&self) -> Vec<FoundShift> {
        let ctdb = self.ctdb.iter().flat_map(Ctdb::shifts);
        let accuraterip = self.accuraterip.iter().flat_map(AccurateRip::shifts);
        let mut shifts: Vec<FoundShift> = ctdb.chain(accuraterip).copied().collect();
        shifts.sort_by_key(|shift| (std::cmp::Reverse(shift.count), shift.samples.abs()));
        shifts
    }

    fn each(&mut self) -> Vec<&mut dyn Verifier> {
        let ctdb = self.ctdb.iter_mut().map(|v| v as &mut dyn Verifier);
        let accuraterip = self.accuraterip.iter_mut();
        ctdb.chain(accuraterip.map(|v| v as &mut dyn Verifier))
            .collect()
    }
}

/// How many rips a match needs to count as one.
const LEAST: u32 = 2;

fn rating(verdict: &TrackVerdict) -> (u8, u32) {
    match verdict {
        TrackVerdict::Unknown => (0, 0),
        TrackVerdict::Mismatch { .. } => (1, 0),
        TrackVerdict::Match { count, .. } if *count < LEAST => (2, *count),
        TrackVerdict::Match { count, .. } => (3, *count),
    }
}

/// One match is enough: the other database may know another pressing only.
fn join(one: TrackCheck, two: TrackCheck) -> TrackCheck {
    let (mut better, other) = if rating(&two.verdict) > rating(&one.verdict) {
        (two, one)
    } else {
        (one, two)
    };
    let both = rating(&other.verdict).0 == 3;
    if let (TrackVerdict::Match { source, .. }, TrackVerdict::Match { source: second, .. }, true) =
        (&mut better.verdict, &other.verdict, both)
    {
        *source = format!("{source}; {second}");
        let (a, b) = (&better.covered, &other.covered);
        // Both ranges are right, and together they have no gap.
        if a.start <= b.end && b.start <= a.end {
            better.covered = a.start.min(b.start)..a.end.max(b.end);
        }
    }
    better
}

impl Verifier for Databases {
    fn begin(&mut self, toc: &Toc) {
        for verifier in self.each() {
            verifier.begin(toc);
        }
    }

    fn verify(&mut self, request: VerifyRequest<'_>) -> Vec<TrackCheck> {
        let start = Instant::now();
        let mut checks: Vec<TrackCheck> = Vec::new();
        for verifier in self.each() {
            let found = verifier.verify(VerifyRequest {
                toc: request.toc,
                tracks: request.tracks,
                audio: request.audio,
                time_limit: request.time_limit.saturating_sub(start.elapsed()),
            });
            for check in found {
                match checks.iter().position(|c| c.track == check.track) {
                    Some(index) => checks[index] = join(checks[index].clone(), check),
                    None => checks.push(check),
                }
            }
        }
        checks
    }

    // Only CTDB keeps parity data.
    fn locate(&mut self, request: VerifyRequest<'_>) -> Option<ParityAnswer> {
        self.ctdb.as_mut()?.locate(request)
    }

    fn repair(&mut self, request: RepairRequest<'_>) -> Option<RepairOffer> {
        self.ctdb.as_mut()?.repair(request)
    }
}

#[cfg(test)]
mod tests {
    use copycraft_core::Lba;

    use super::*;

    #[test]
    fn the_better_answer_counts_and_agreement_adds_up() {
        let check = |count: Option<u32>, name: &str, covered: std::ops::Range<i32>| TrackCheck {
            track: 1,
            verdict: match count {
                Some(count) => TrackVerdict::Match {
                    source: name.to_owned(),
                    count,
                },
                None => TrackVerdict::Mismatch {
                    source: name.to_owned(),
                },
            },
            covered: Lba(covered.start)..Lba(covered.end),
        };
        let two = join(check(Some(5), "a", 10..90), check(Some(9), "b", 5..80));
        assert_eq!(two, check(Some(9), "b; a", 5..90));
        let one = join(check(None, "a", 10..90), check(Some(9), "b", 15..80));
        assert_eq!(one, check(Some(9), "b", 15..80));
        // A single rip supports nothing.
        let weak = join(check(Some(1), "a", 0..90), check(Some(9), "b", 15..80));
        assert_eq!(weak, check(Some(9), "b", 15..80));
    }
}
