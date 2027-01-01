//! Checksums of stretches of audio at thousands of places, from a single pass over the disc.
//!
//! Another pressing or a wrong read offset moves the audio by some samples. Running sums from the
//! start of the disc are kept around every border; the checksum of any stretch between two borders
//! follows from two of them.

use std::ops::Range;

use copycraft_core::{Lba, BYTES_PER_SAMPLE, SAMPLES_PER_SECTOR};
use copycraft_rip::AudioSource;

use crate::layout::Layout;

const SECTOR: i64 = SAMPLES_PER_SECTOR as i64;

/// Sums over all samples before one place.
#[derive(Clone, Copy, Default)]
struct Sum {
    crc32: u32,
    /// Of the samples as 32-bit numbers.
    plain: u32,
    /// Of the samples, each multiplied by its place on the disc.
    weighted: u32,
}

pub(crate) struct Sums {
    /// Places without a gap, and the sum in front of each.
    areas: Vec<(i64, Vec<Sum>)>,
}

impl Sums {
    /// Keeps the sums for all places not further than `reach` from a border.
    pub fn read(
        layout: &Layout,
        audio: &mut dyn AudioSource,
        borders: impl IntoIterator<Item = i64>,
        reach: i64,
    ) -> Self {
        let whole = layout.whole();
        let mut wanted: Vec<Range<i64>> = borders
            .into_iter()
            .map(|b| (b - reach).max(whole.start)..(b + reach + 1).min(whole.end + 1))
            .filter(|area| area.start < area.end)
            .collect();
        wanted.sort_by_key(|area| area.start);
        let mut merged: Vec<Range<i64>> = Vec::new();
        for area in wanted {
            match merged.last_mut() {
                Some(last) if area.start <= last.end => last.end = last.end.max(area.end),
                _ => merged.push(area),
            }
        }

        let mut areas: Vec<(i64, Vec<Sum>)> = Vec::new();
        let mut rest = merged.into_iter().peekable();
        let mut hasher = crc32fast::Hasher::new();
        let mut sum = Sum::default();
        let mut keep = |place: i64, sum: Sum, hasher: &crc32fast::Hasher| {
            while rest.next_if(|area| area.end <= place).is_some() {}
            if let Some(area) = rest.peek().filter(|area| area.contains(&place)) {
                if place == area.start {
                    areas.push((place, Vec::with_capacity((area.end - place) as usize)));
                }
                if let Some((_, sums)) = areas.last_mut() {
                    let crc32 = hasher.clone().finalize();
                    sums.push(Sum { crc32, ..sum });
                }
                return true;
            }
            // Nothing to keep before the next sector?
            rest.peek().is_some_and(|area| area.start < place + SECTOR)
        };
        for sector in whole.start / SECTOR..whole.end / SECTOR {
            let data = audio.sector(Lba(sector as i32));
            let first = sector * SECTOR;
            let samples = data.as_chunks::<BYTES_PER_SAMPLE>().0;
            let near = keep(first, sum, &hasher);
            if !near {
                hasher.update(&data);
            }
            for (place, sample) in (first..).zip(samples) {
                if near && place > first {
                    keep(place, sum, &hasher);
                }
                let value = u32::from_le_bytes(*sample);
                sum.plain = sum.plain.wrapping_add(value);
                sum.weighted = sum
                    .weighted
                    .wrapping_add((place as u32).wrapping_mul(value));
                if near {
                    hasher.update(sample);
                }
            }
        }
        keep(whole.end, sum, &hasher);
        Self { areas }
    }

    fn at(&self, place: i64) -> Option<Sum> {
        let after = self.areas.partition_point(|(start, _)| *start <= place);
        let (start, sums) = &self.areas[after.checked_sub(1)?];
        sums.get((place - start) as usize).copied()
    }

    /// CRC-32 of the audio in `window`. `len` belongs to the length of the window.
    pub fn crc32(&self, window: &Range<i64>, len: &Length) -> Option<u32> {
        let (before, all) = (self.at(window.start)?, self.at(window.end)?);
        Some(all.crc32 ^ len.append_to(before.crc32))
    }

    /// Sum of the samples in `window`, each multiplied by its place; the sample at `one` counts
    /// once, the next one twice.
    pub fn weighted(&self, window: &Range<i64>, one: i64) -> Option<u32> {
        let (before, all) = (self.at(window.start)?, self.at(window.end)?);
        let plain = all.plain.wrapping_sub(before.plain);
        let weighted = all.weighted.wrapping_sub(before.weighted);
        Some(weighted.wrapping_sub(plain.wrapping_mul((one - 1) as u32)))
    }
}

/// What so many further bytes do to a CRC-32. The effect is linear, so 32 columns describe it.
pub(crate) struct Length([u32; 32]);

impl Length {
    pub fn new(samples: i64) -> Self {
        let bytes = samples as u64 * BYTES_PER_SAMPLE as u64;
        let zero = crc32fast::Hasher::new_with_initial_len(0, bytes);
        Self(std::array::from_fn(|bit| {
            let mut column = crc32fast::Hasher::new_with_initial_len(1 << bit, 0);
            column.combine(&zero);
            column.finalize()
        }))
    }

    fn append_to(&self, crc: u32) -> u32 {
        let set = (0..32).filter(|bit| crc >> bit & 1 == 1);
        set.fold(0, |sum, bit| sum ^ self.0[bit])
    }
}

/// Repeatable audio for tests, and the plain way to get at a stretch of it.
#[cfg(test)]
pub(crate) mod testing {
    use copycraft_core::{SplitMix64, Toc, TocTrack, TrackKind, SECTOR_BYTES};

    use super::*;

    pub fn toc(starts: &[i32], lead_out: i32) -> Toc {
        let tracks = starts.iter().zip(1..).map(|(&start, number)| TocTrack {
            number,
            session: 1,
            start: Lba(start),
            kind: TrackKind::Audio,
            pre_emphasis: false,
            copy_permitted: false,
        });
        Toc::from_single_lead_out(tracks.collect(), Lba(lead_out)).unwrap()
    }

    /// Audio that lies `shift` samples behind the audio of the same seed without a shift.
    pub struct Tape {
        pub samples: Vec<[u8; 4]>,
        pub shift: i64,
    }

    const MARGIN: i64 = 20 * SECTOR;

    impl Tape {
        pub fn new(seed: u64, sectors: i64) -> Self {
            let mut rng = SplitMix64::keyed(seed, &[]);
            let length = sectors * SECTOR + 2 * MARGIN;
            let mut sample = || (rng.below(1 << 32) as u32).to_le_bytes();
            Self {
                samples: (0..length).map(|_| sample()).collect(),
                shift: 0,
            }
        }

        pub fn bytes(&self, window: Range<i64>) -> Vec<u8> {
            let place = |n: i64| (n - self.shift + MARGIN) as usize;
            self.samples[place(window.start)..place(window.end)].concat()
        }
    }

    impl AudioSource for Tape {
        fn sector(&mut self, lba: Lba) -> [u8; SECTOR_BYTES] {
            let first = i64::from(lba.0) * SECTOR;
            self.bytes(first..first + SECTOR).try_into().unwrap()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{testing::*, *};

    #[test]
    fn every_stretch_has_the_checksums_of_the_plain_way() {
        let layout = Layout::new(&toc(&[2, 40, 47], 90)).unwrap();
        let mut tape = Tape::new(7, 90);
        let borders = [2 * SECTOR + 700, 40 * SECTOR, 47 * SECTOR, 90 * SECTOR];
        let sums = Sums::read(&layout, &mut tape, borders, 1500);
        for pair in borders.windows(2) {
            let length = Length::new(pair[1] - pair[0]);
            for shift in [-1500, -1176, -700, -1, 0, 1, 587, 588, 1499, 1500] {
                let window = pair[0] + shift..pair[1] + shift;
                let inside = window.start >= 2 * SECTOR && window.end <= 90 * SECTOR;
                let found = sums.crc32(&window, &length);
                assert_eq!(found.is_some(), inside, "{window:?}");
                if !inside {
                    continue;
                }
                let bytes = tape.bytes(window.clone());
                assert_eq!(found, Some(crc32fast::hash(&bytes)), "{window:?}");
                let weighted = bytes.as_chunks::<4>().0.iter().zip(6u32..);
                let weighted = weighted.fold(0u32, |sum, (sample, n)| {
                    sum.wrapping_add(n.wrapping_mul(u32::from_le_bytes(*sample)))
                });
                assert_eq!(sums.weighted(&window, window.start - 5), Some(weighted));
            }
        }
        assert!(sums.at(20 * SECTOR).is_none());
    }
}
