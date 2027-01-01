//! Finds how far a reading missed its place, by comparing it with samples that are already known
//! (kernel-spec 6.1).

use crate::{BYTES_PER_SAMPLE, SECTOR_BYTES};

/// Known audio, starting at a sample position.
#[derive(Clone, Copy, Debug)]
pub struct Stretch<'a> {
    pub start: i32,
    pub audio: &'a [u8],
}

impl Stretch<'_> {
    pub fn end(&self) -> i32 {
        self.start + (self.audio.len() / BYTES_PER_SAMPLE) as i32
    }
}

/// Result of a search. A shift is added to the assumed position to get the real one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Exactly one shift fits.
    Unique(i32),
    /// Several shifts fit, as in silence; this is the best and then the smallest one.
    Ambiguous(i32),
    /// Nothing fits.
    None,
}

#[derive(Clone, Copy, Debug)]
pub struct Search {
    /// Largest shift in either direction.
    pub max_shift: i32,
    /// A shift counts only if so many samples could be compared.
    pub min_samples: i32,
}

/// So many different samples do not yet tell two shifts apart.
const NOISE: usize = 8;

/// Compares `piece`, assumed at `start`, with everything known around it. Read errors in both are
/// tolerated as long as one shift stands out.
pub fn align(known: &[Stretch<'_>], start: i32, piece: &[u8], search: Search) -> Fit {
    // (mismatches, distance, shift), so the smallest entry is the best fit.
    let mut fits: Vec<(usize, i32, i32)> = Vec::new();
    let mut best = None;
    let shifts = (0..=search.max_shift).flat_map(|d| [-d, d]).skip(1);
    for shift in shifts {
        let moved = Stretch {
            start: start + shift,
            audio: piece,
        };
        let compared: i32 = known.iter().map(|k| overlap(k, &moved).len() as i32).sum();
        if compared < search.min_samples {
            continue;
        }
        let limit = best.map_or(compared as usize / 2, tolerance);
        let Some(found) = mismatches(known, &moved, limit) else {
            continue;
        };
        if found == 0 && best == Some(0) {
            return Fit::Ambiguous(fits.iter().min().map_or(shift, |fit| fit.2));
        }
        best = Some(best.map_or(found, |best: usize| best.min(found)));
        fits.push((found, shift.abs(), shift));
    }
    let Some(&(mismatches, _, shift)) = fits.iter().min() else {
        return Fit::None;
    };
    let rivals = fits.iter().filter(|fit| fit.0 <= tolerance(mismatches));
    if rivals.count() == 1 {
        Fit::Unique(shift)
    } else {
        Fit::Ambiguous(shift)
    }
}

fn tolerance(mismatches: usize) -> usize {
    2 * mismatches + NOISE
}

fn overlap(a: &Stretch<'_>, b: &Stretch<'_>) -> std::ops::Range<i32> {
    let start = a.start.max(b.start);
    start..a.end().min(b.end()).max(start)
}

/// Counts samples that differ, or gives up beyond `limit`.
fn mismatches(known: &[Stretch<'_>], piece: &Stretch<'_>, limit: usize) -> Option<usize> {
    let mut count = 0;
    for stretch in known {
        let common = overlap(stretch, piece);
        let part = |s: &Stretch<'_>| {
            let from = (common.start - s.start) as usize * BYTES_PER_SAMPLE;
            from..from + common.len() * BYTES_PER_SAMPLE
        };
        if common.is_empty() {
            continue;
        }
        let (a, b) = (&stretch.audio[part(stretch)], &piece.audio[part(piece)]);
        for (a, b) in a.chunks(SECTOR_BYTES).zip(b.chunks(SECTOR_BYTES)) {
            if a == b {
                continue;
            }
            for (a, b) in a
                .as_chunks::<BYTES_PER_SAMPLE>()
                .0
                .iter()
                .zip(b.as_chunks::<BYTES_PER_SAMPLE>().0)
            {
                count += usize::from(a != b);
                if count > limit {
                    return None;
                }
            }
        }
    }
    Some(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SplitMix64;

    const SEARCH: Search = Search {
        max_shift: 1176,
        min_samples: 588,
    };

    fn noise(samples: usize) -> Vec<u8> {
        let mut rng = SplitMix64::new(5);
        (0..samples * 4).map(|_| rng.next_u64() as u8).collect()
    }

    fn part(audio: &[u8], from: i32, samples: usize) -> Vec<u8> {
        let from = from as usize * 4;
        audio[from..from + samples * 4].to_vec()
    }

    fn fit(disc: &[u8], known: &[u8], shift: i32) -> Fit {
        let piece = part(disc, 3000 + shift, 5 * 588);
        let known = Stretch {
            start: 3000,
            audio: known,
        };
        align(&[known], 3000, &piece, SEARCH)
    }

    #[test]
    fn every_shift_is_found_in_three_sectors() {
        let disc = noise(10_000);
        let known = part(&disc, 3000, 3 * 588);
        for shift in (-1176..=1176).step_by(49) {
            assert_eq!(fit(&disc, &known, shift), Fit::Unique(shift));
        }
    }

    #[test]
    fn read_errors_do_not_hide_the_shift() {
        let disc = noise(10_000);
        let mut known = part(&disc, 3000, 3 * 588);
        for byte in known.iter_mut().step_by(97) {
            *byte ^= 0x55;
        }
        assert_eq!(fit(&disc, &known, -300), Fit::Unique(-300));
    }

    #[test]
    fn silence_and_patterns_are_ambiguous() {
        let silence = vec![0; 40_000];
        let known = part(&silence, 3000, 3 * 588);
        assert_eq!(fit(&silence, &known, 77), Fit::Ambiguous(0));
        let period = noise(100);
        let pattern = period.repeat(100);
        let known = part(&pattern, 3000, 3 * 588);
        assert_eq!(fit(&pattern, &known, 130), Fit::Ambiguous(30));
    }

    #[test]
    fn foreign_audio_does_not_fit() {
        let disc = noise(20_000);
        let known = part(&disc, 15_000, 3 * 588);
        assert_eq!(fit(&disc, &known, 0), Fit::None);
        let short = part(&disc, 3000, 400);
        assert_eq!(fit(&disc, &short, 0), Fit::None);
    }

    #[test]
    fn a_little_sound_is_enough() {
        let mut disc = vec![0; 40_000];
        disc[14_000..14_400].copy_from_slice(&noise(100));
        let known = part(&disc, 3000, 3 * 588);
        assert_eq!(fit(&disc, &known, 200), Fit::Unique(200));
    }
}
