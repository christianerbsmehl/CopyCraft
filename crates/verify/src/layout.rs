use std::ops::Range;

use copycraft_core::{Lba, Toc, TrackKind, SAMPLES_PER_SECTOR};
use copycraft_rip::TrackCheck;

const SECTOR: i64 = SAMPLES_PER_SECTOR as i64;

/// The audio tracks of a disc in samples. Databases count only these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub numbers: Vec<u8>,
    pub tracks: Vec<Range<i64>>,
}

impl Layout {
    /// `None` if there is no audio or data lie in the middle of it.
    pub fn new(toc: &Toc) -> Option<Self> {
        let audio = toc.tracks().iter().filter(|t| t.kind == TrackKind::Audio);
        let numbers: Vec<u8> = audio.map(|track| track.number).collect();
        let mut tracks: Vec<Range<i64>> = Vec::new();
        for &number in &numbers {
            let range = toc.track_range(number)?;
            if tracks
                .last()
                .is_some_and(|l| l.end != i64::from(range.start.0) * SECTOR)
            {
                return None;
            }
            tracks.push(i64::from(range.start.0) * SECTOR..i64::from(range.end.0) * SECTOR);
        }
        (!tracks.is_empty()).then_some(Self { numbers, tracks })
    }

    pub fn whole(&self) -> Range<i64> {
        self.tracks[0].start..self.tracks[self.tracks.len() - 1].end
    }

    /// What the checksum of each track covers if `first` samples at the start of the disc and
    /// `last` at its end do not count. `None` if a track is too short for that.
    pub fn windows(&self, first: i64, last: i64) -> Option<Vec<Range<i64>>> {
        let mut windows = self.tracks.clone();
        windows.first_mut()?.start += first;
        windows.last_mut()?.end -= last;
        windows.iter().all(|w| w.start < w.end).then_some(windows)
    }

    /// Sectors of a track that lie completely in what the matching windows cover together.
    pub fn covered(&self, track: usize, windows: &[Range<i64>], matching: &[usize]) -> Range<Lba> {
        let (mut from, mut to) = (windows[track].start, windows[track].end);
        // Windows follow each other without a gap, and a shift is far shorter than a track.
        if let Some(before) = track.checked_sub(1).filter(|t| matching.contains(t)) {
            from = windows[before].start;
        }
        if matching.contains(&(track + 1)) {
            to = windows[track + 1].end;
        }
        let own = &self.tracks[track];
        let from = (from.max(own.start) + SECTOR - 1).div_euclid(SECTOR);
        let to = to.min(own.end).div_euclid(SECTOR);
        Lba(from as i32)..Lba(to.max(from) as i32)
    }

    /// Only the tracks somebody asked for.
    pub fn answer(
        &self,
        tracks: &[u8],
        mut check: impl FnMut(usize, u8) -> TrackCheck,
    ) -> Vec<TrackCheck> {
        let all = self.numbers.iter().enumerate();
        all.filter(|(_, number)| tracks.contains(number))
            .map(|(index, &number)| check(index, number))
            .collect()
    }
}
