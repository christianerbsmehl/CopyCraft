//! The joint vote against rounds of 16 with 10 equal bits, on the same readings (A4).

mod common;

use common::rounds::rounds;
use copycraft_core::{Effort, RipParams, SplitMix64, SECTOR_BYTES};
use copycraft_drive::C2Trust;
use copycraft_rip::{vote, Ballot, Weights};

const DISPUTED_BYTES: usize = 8;
const SECTORS: u64 = 300;

type Sector = Box<[u8; SECTOR_BYTES]>;

/// The truth is all zeros; every disputed bit is wrong with the given probability.
fn readings(sector: u64, error: f64) -> Vec<Sector> {
    let mut rng = SplitMix64::keyed(44, &[sector, (error * 100.0) as u64]);
    (0..48)
        .map(|_| {
            let mut data = Box::new([0; SECTOR_BYTES]);
            for byte in data.iter_mut().take(DISPUTED_BYTES) {
                for bit in 0..8 {
                    *byte |= u8::from(rng.chance(error)) << bit;
                }
            }
            data
        })
        .collect()
}

fn joint(readings: &[Sector]) -> (u32, usize) {
    let params = RipParams::default();
    let limits = params.limits(Effort::Thorough);
    let weights = Weights::new(&params, C2Trust::None);
    let ballots: Vec<Ballot<'_>> = readings
        .iter()
        .zip(0..)
        .map(|(data, seq)| Ballot {
            seq,
            drive: 0,
            data,
            c2: None,
        })
        .collect();
    let mut used = 2;
    loop {
        let decision = vote(&ballots[..used], weights).unwrap();
        if decision.margin >= limits.min_margin || used == ballots.len() {
            let wrong = decision.data.iter().map(|byte| byte.count_ones()).sum();
            return (wrong, used);
        }
        used += 1;
    }
}

#[test]
fn joint_vote_is_never_worse_than_rounds() {
    for error in [0.05, 0.1, 0.2, 0.3] {
        let mut sums = [(0, 0); 2];
        for sector in 0..SECTORS {
            let readings = readings(sector, error);
            for (sum, (wrong, used)) in sums
                .iter_mut()
                .zip([rounds(&readings, &[0; SECTOR_BYTES]), joint(&readings)])
            {
                *sum = (sum.0 + wrong, sum.1 + used);
            }
        }
        let [rounds, joint] = sums;
        println!("{error}: rounds {rounds:?}, joint {joint:?} (wrong bits, readings)");
        assert!(joint.0 <= rounds.0, "{error}: {joint:?} against {rounds:?}");
        assert!(joint.1 < rounds.1);
    }
}
