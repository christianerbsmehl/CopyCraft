//! Finds out where on the disc damaged sectors really are.
//!
//! A disc is a spiral of some 20,000 turns, and no drive tells the angle. But a scratch from the
//! inside to the outside is met once per turn. So the length of the first turn and the growth of
//! the radius are chosen such that as much damage as possible lies in one direction. The standard
//! leaves little room for both, and random damage does not fit any choice.
//!
//! What this cannot tell: a scratch that leans a little looks the same as a straight one on a disc
//! with slightly longer turns.

use std::f64::consts::TAU;

use crate::view::AngleView;

/// Fewer damaged sectors are not worth a try.
pub const LEAST: usize = 40;
/// The damage must be spread over so many turns, or it may just look like a direction.
const LEAST_TURNS: usize = 25;
/// 1: everything in one direction. A sector alone covers 40 degrees, so 1 is never reached.
const LEAST_ALIGNMENT: f64 = 0.6;
/// More sectors make it slower but not better.
const MOST: usize = 1500;

// 1.2 to 1.4 m/s, 1.5 to 1.7 µm between the turns, 25 mm to the start, and some reserve.
const TURN: (f64, f64) = (0.62, 0.77);
const GROWTH: (f64, f64) = (1.1e-5, 1.75e-5);

/// Half of the piece the search begins with, in sectors.
const FIRST: f64 = 1500.0;
/// Best guesses that are followed.
const FOLLOWED: usize = 25;

fn angle(turn: f64, growth: f64, sector: f64) -> f64 {
    2.0 * turn / growth * ((1.0 + growth * sector).sqrt() - 1.0)
}

/// Length and direction of the mean of all directions.
fn mean(sectors: &[f64], turn: f64, growth: f64) -> (f64, f64) {
    let (x, y) = sectors.iter().fold((0.0, 0.0), |(x, y), &sector| {
        let (sin, cos) = angle(turn, growth, sector).sin_cos();
        (x + cos, y + sin)
    });
    (x.hypot(y) / sectors.len().max(1) as f64, y.atan2(x))
}

fn thinned(sectors: impl Iterator<Item = f64>) -> Vec<f64> {
    let all: Vec<f64> = sectors.collect();
    // Not every n-th: that could run in step with the turns.
    let step = (all.len() as f64 / MOST as f64).max(1.0);
    let count = (all.len() as f64 / step) as usize;
    let at = |n: usize| ((n as f64 + (n as f64 * 0.618_034).fract()) * step) as usize;
    (0..count).filter_map(|n| all.get(at(n)).copied()).collect()
}

/// `sectors` in ascending order.
pub fn find(sectors: &[i32]) -> Option<AngleView> {
    if sectors.len() < LEAST {
        return None;
    }
    // Begin where most of the damage is.
    let count = |from: i32| {
        let end = sectors.partition_point(|&s| s < from + 2 * FIRST as i32);
        end - sectors.partition_point(|&s| s < from)
    };
    let start = *sectors.iter().max_by_key(|&&sector| count(sector))?;
    let middle = f64::from(start) + FIRST;
    let far = f64::from(sectors[0] - start)
        .abs()
        .max(f64::from(sectors[sectors.len() - 1]) - middle)
        + FIRST;

    // In the middle of the piece a turn has `rate` radians per sector.
    let rate_of = |turn: f64, growth: f64| turn / (1.0 + growth * middle).sqrt();
    let turn_of = |rate: f64, growth: f64| rate * (1.0 + growth * middle).sqrt();
    let mut reach = FIRST;
    let steps = |reach: f64| (0.35 / reach, 1.4 / (TURN.0 * reach * reach));
    let mut guesses = Vec::new();
    let (rate_step, growth_step) = steps(reach);
    let mut growth = GROWTH.0;
    while growth <= GROWTH.1 {
        let mut rate = rate_of(TURN.0, growth);
        while rate <= rate_of(TURN.1, growth) {
            guesses.push((rate, growth));
            rate += rate_step;
        }
        growth += growth_step;
    }
    loop {
        let near = sectors.iter().map(|&sector| f64::from(sector));
        let near = thinned(near.filter(|sector| (sector - middle).abs() <= reach));
        let mut rated: Vec<_> = guesses
            .iter()
            .filter(|(_, growth)| (GROWTH.0..=GROWTH.1).contains(growth))
            .map(|&(rate, growth)| (mean(&near, turn_of(rate, growth), growth).0, rate, growth))
            .collect();
        rated.sort_by(|a, b| b.0.total_cmp(&a.0));
        rated.truncate(FOLLOWED);
        if reach >= far {
            let &(_, mut rate, mut growth) = rated.first()?;
            // A second scratch elsewhere pulls at the result. The rest is left to the main one.
            let (rate_step, growth_step) = steps(reach);
            for finer in [1.0, 0.5, 0.25, 0.1] {
                let turn = turn_of(rate, growth);
                let zero = mean(&near, turn, growth).1;
                let main = near.iter().copied();
                let main: Vec<_> = main
                    .filter(|&sector| (angle(turn, growth, sector) - zero).cos() > 0.5)
                    .collect();
                let around = (-3..=3).flat_map(|i| (-3..=3).map(move |j| (i, j)));
                let tries = around.map(|(i, j)| {
                    let rate = rate + f64::from(i) * rate_step * finer;
                    let growth = growth + f64::from(j) * growth_step * finer;
                    (mean(&main, turn_of(rate, growth), growth).0, rate, growth)
                });
                (_, rate, growth) = tries.max_by(|a, b| a.0.total_cmp(&b.0))?;
            }
            return confirm(sectors, turn_of(rate, growth), growth);
        }
        reach = (reach * 1.5).min(far);
        let (rate_step, growth_step) = steps(reach);
        guesses.clear();
        for (_, rate, growth) in rated {
            for i in -3..=3 {
                for j in -3..=3 {
                    guesses.push((
                        rate + f64::from(i) * rate_step,
                        growth + f64::from(j) * growth_step,
                    ));
                }
            }
        }
    }
}

fn confirm(sectors: &[i32], turn: f64, growth: f64) -> Option<AngleView> {
    let all: Vec<f64> = sectors.iter().map(|&sector| f64::from(sector)).collect();
    let (alignment, zero) = mean(&all, turn, growth);
    let mut turns: Vec<i64> = all
        .iter()
        .map(|&sector| (angle(turn, growth, sector) / TAU) as i64)
        .collect();
    turns.dedup();
    (alignment >= LEAST_ALIGNMENT && turns.len() >= LEAST_TURNS).then_some(AngleView {
        turn,
        growth,
        // The middle of a sector counts, not its start.
        zero: zero + turn / 2.0,
    })
}

#[cfg(test)]
mod tests {
    use copycraft_core::SplitMix64;
    use copycraft_drive_sim::Stroke;

    use super::*;

    fn stroke(angle: f64, sectors: std::ops::Range<i32>) -> Vec<i32> {
        let stroke = Stroke {
            angle,
            width_mm: 2.0,
        };
        sectors.filter(|&sector| stroke.hits(sector)).collect()
    }

    /// How far the sectors are from the main direction on average, in degrees.
    fn spread(found: &AngleView, sectors: &[i32]) -> f64 {
        let off = sectors.iter().map(|&sector| {
            let at = angle(found.turn, found.growth, f64::from(sector)) + found.turn / 2.0;
            let off = (at - found.zero).rem_euclid(TAU);
            off.min(TAU - off).to_degrees()
        });
        off.sum::<f64>() / sectors.len() as f64
    }

    #[test]
    fn a_stroke_is_found_wherever_it_is() {
        for range in [0..330_000, 0..9_000, 150_000..190_000, 290_000..330_000] {
            let sectors = stroke(77.0, range.clone());
            let found = find(&sectors).unwrap_or_else(|| panic!("{range:?}"));
            assert!(spread(&found, &sectors) < 20.0, "{range:?} {found:?}");
        }
    }

    #[test]
    fn a_few_other_faults_do_not_hide_it() {
        let mut sectors = stroke(200.0, 20_000..60_000);
        let mut rng = SplitMix64::new(4);
        let more = sectors.len() / 5;
        sectors.extend((0..more).map(|_| rng.below(300_000) as i32));
        sectors.sort_unstable();
        sectors.dedup();
        assert!(find(&sectors).is_some());
    }

    #[test]
    fn the_angle_between_two_strokes_is_right() {
        let (main, other) = (stroke(10.0, 0..90_000), stroke(100.0, 30_000..60_000));
        let mut both = [main.clone(), other.clone()].concat();
        both.sort_unstable();
        both.dedup();
        let found = find(&both).unwrap();
        let direction = |sectors: &[i32]| {
            let all: Vec<f64> = sectors.iter().map(|&s| f64::from(s)).collect();
            mean(&all, found.turn, found.growth).1
        };
        let between = (direction(&other) - direction(&main)).rem_euclid(TAU);
        // A sector alone covers 40 degrees.
        assert!((between.to_degrees() - 90.0).abs() < 10.0, "{between}");
    }

    #[test]
    fn damage_without_a_direction_gets_none() {
        for seed in 0..12 {
            let mut rng = SplitMix64::new(seed);
            let count = [40, 120, 1000, 6000][seed as usize % 4];
            let mut sectors: Vec<_> = (0..count).map(|_| rng.below(300_000) as i32).collect();
            sectors.sort_unstable();
            sectors.dedup();
            assert_eq!(find(&sectors), None, "{seed}");
        }
        // Around the whole disc, in many places or in one.
        let places = (0..60).flat_map(|n| n * 1000..n * 1000 + 12);
        assert_eq!(find(&places.collect::<Vec<_>>()), None);
        assert_eq!(find(&(5000..9000).collect::<Vec<_>>()), None);
        assert_eq!(
            find(&(5000..5003).cycle().take(3).collect::<Vec<_>>()),
            None
        );
    }

    /// Every fifth damaged sector of a real disc with a pen stroke (`rip8`, see
    /// docs/measurement-real-drive.md).
    #[test]
    fn the_stroke_on_a_real_disc_is_found() {
        let text = include_str!("../tests/pen-stroke.txt");
        let sectors: Vec<i32> = text
            .split_whitespace()
            .map(|n| n.parse().unwrap())
            .collect();
        let found = find(&sectors).unwrap();
        assert!((TAU / found.turn - 8.499).abs() < 0.01, "{found:?}");
        assert!(
            spread(&found, &sectors) < 20.0,
            "{}",
            spread(&found, &sectors)
        );
    }
}
