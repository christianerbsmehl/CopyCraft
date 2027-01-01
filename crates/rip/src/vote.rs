//! The joint vote over all readings of one sector (kernel-spec 7.2). Pure and independent of the
//! order in which the readings are listed.

use copycraft_core::{RipParams, C2_BYTES, SECTOR_BYTES};
use copycraft_drive::C2Trust;

/// One reading with a say.
#[derive(Clone, Copy, Debug)]
pub struct Ballot<'a> {
    /// Position in time. Decides ties.
    pub seq: u32,
    pub drive: u8,
    pub data: &'a [u8; SECTOR_BYTES],
    pub c2: Option<&'a [u8; C2_BYTES]>,
}

/// All in tenths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Weights {
    pub clean: u32,
    /// For a byte with a C2 report.
    pub marked: u32,
    /// The most one drive can add to a margin.
    pub cap: u32,
}

impl Weights {
    pub fn new(params: &RipParams, trust: C2Trust) -> Self {
        Self {
            clean: params.weight_clean,
            marked: match trust {
                C2Trust::Trusted => params.weight_c2_trusted,
                C2Trust::Untrusted | C2Trust::None => params.weight_c2_untrusted,
            },
            cap: params.margin_cap_per_drive,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub data: Box<[u8; SECTOR_BYTES]>,
    /// Smallest lead of any bit, in tenths. 0 if a bit was a tie.
    pub margin: u32,
}

pub(crate) fn is_marked(c2: Option<&[u8; C2_BYTES]>, byte: usize) -> bool {
    c2.is_some_and(|c2| c2[byte / 8] & (0x80 >> (byte % 8)) != 0)
}

fn marks(ballot: &Ballot<'_>) -> u32 {
    ballot
        .c2
        .map_or(0, |c2| c2.iter().map(|byte| byte.count_ones()).sum())
}

/// Bytes that some reading saw differently or that C2 reported.
fn disputed_bytes(ballots: &[Ballot<'_>], favourite: &[u8; SECTOR_BYTES]) -> Vec<usize> {
    let mut disputed = [false; SECTOR_BYTES];
    for ballot in ballots {
        if ballot.data != favourite {
            for (flag, (a, b)) in disputed.iter_mut().zip(ballot.data.iter().zip(favourite)) {
                *flag |= a != b;
            }
        }
        let marks = ballot.c2.into_iter().flatten().enumerate();
        for (at, &marks) in marks.filter(|(_, marks)| **marks != 0) {
            for bit in (0..8).filter(|bit| marks & (0x80 >> bit) != 0) {
                disputed[at * 8 + bit] = true;
            }
        }
    }
    (0..SECTOR_BYTES).filter(|&byte| disputed[byte]).collect()
}

/// Decides every bit. `None` without any reading.
pub fn vote(ballots: &[Ballot<'_>], weights: Weights) -> Option<Decision> {
    // Ties go to the reading with the fewest C2 reports, then to the earliest.
    let favourite = ballots
        .iter()
        .min_by_key(|ballot| (marks(ballot), ballot.seq))?;
    let mut drives: Vec<u8> = ballots.iter().map(|ballot| ballot.drive).collect();
    drives.sort_unstable();
    drives.dedup();

    let lead = |count: usize| (count as u32 * weights.clean).min(weights.cap);
    let undisputed: u32 = drives
        .iter()
        .map(|drive| lead(ballots.iter().filter(|b| b.drive == *drive).count()))
        .sum();
    let mut data = Box::new(*favourite.data);
    let mut margin = undisputed;
    for byte in disputed_bytes(ballots, favourite.data) {
        let value = favourite.data[byte];
        // Signed lead of the bits as the favourite has them.
        let mut leads = [0i64; 8];
        for drive in &drives {
            let mut own = [0i64; 8];
            for ballot in ballots.iter().filter(|b| b.drive == *drive) {
                let weight = i64::from(if is_marked(ballot.c2, byte) {
                    weights.marked
                } else {
                    weights.clean
                });
                let other = ballot.data[byte] ^ value;
                for (bit, sum) in own.iter_mut().enumerate() {
                    *sum += if other >> bit & 1 == 0 {
                        weight
                    } else {
                        -weight
                    };
                }
            }
            let cap = i64::from(weights.cap);
            for (total, own) in leads.iter_mut().zip(own) {
                *total += own.clamp(-cap, cap);
            }
        }
        for (bit, lead) in leads.into_iter().enumerate() {
            if lead < 0 {
                data[byte] ^= 1 << bit;
            }
            margin = margin.min(lead.unsigned_abs() as u32);
        }
    }
    Some(Decision { data, margin })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEIGHTS: Weights = Weights {
        clean: 10,
        marked: 1,
        cap: 80,
    };

    fn sector(first: u8) -> [u8; SECTOR_BYTES] {
        let mut data = [7; SECTOR_BYTES];
        data[0] = first;
        data
    }

    fn mark(byte: usize) -> [u8; C2_BYTES] {
        let mut c2 = [0; C2_BYTES];
        c2[byte / 8] = 0x80 >> (byte % 8);
        c2
    }

    fn ballot(seq: u32, data: &[u8; SECTOR_BYTES]) -> Ballot<'_> {
        Ballot {
            seq,
            drive: 0,
            data,
            c2: None,
        }
    }

    #[test]
    fn equal_readings_add_up_to_the_cap() {
        let data = sector(1);
        for (count, margin) in [(1, 10), (2, 20), (8, 80), (30, 80)] {
            let ballots: Vec<_> = (0..count).map(|seq| ballot(seq, &data)).collect();
            let decision = vote(&ballots, WEIGHTS).unwrap();
            assert_eq!((decision.margin, *decision.data), (margin, data));
        }
        assert_eq!(vote(&[], WEIGHTS), None);
    }

    #[test]
    fn every_bit_is_decided_on_its_own() {
        let (a, b, c) = (sector(0b011), sector(0b101), sector(0b110));
        let decision = vote(&[ballot(0, &a), ballot(1, &b), ballot(2, &c)], WEIGHTS).unwrap();
        assert_eq!(decision.data[0], 0b111);
        assert_eq!(decision.margin, 10);
    }

    #[test]
    fn a_report_takes_weight_from_its_byte_only() {
        let (wrong, right) = (sector(0), sector(255));
        let c2 = mark(0);
        let marked = |seq| Ballot {
            c2: Some(&c2),
            ..ballot(seq, &wrong)
        };
        let ballots = [marked(0), marked(1), marked(2), ballot(3, &right)];
        let decision = vote(&ballots, WEIGHTS).unwrap();
        assert_eq!(decision.data[0], 255);
        assert_eq!(decision.margin, 10 - 3);
    }

    #[test]
    fn a_tie_goes_to_the_reading_with_fewer_reports_then_to_the_first() {
        let (a, b) = (sector(1), sector(2));
        let tie = vote(&[ballot(5, &a), ballot(3, &b)], WEIGHTS).unwrap();
        assert_eq!((tie.data[0], tie.margin), (2, 0));
        let c2 = mark(100);
        let marked = Ballot {
            c2: Some(&c2),
            ..ballot(3, &b)
        };
        let tie = vote(&[ballot(5, &a), marked], WEIGHTS).unwrap();
        assert_eq!((tie.data[0], tie.margin), (1, 0));
    }

    #[test]
    fn one_drive_cannot_outvote_another_without_limit() {
        let (a, b) = (sector(1), sector(2));
        let mut ballots: Vec<_> = (0..50).map(|seq| ballot(seq, &a)).collect();
        ballots.extend((50..58).map(|seq| Ballot {
            drive: 1,
            ..ballot(seq, &b)
        }));
        assert_eq!(vote(&ballots, WEIGHTS).unwrap().margin, 0);
    }
}
