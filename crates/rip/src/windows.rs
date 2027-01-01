//! Which places are read again and where a window ends (kernel-spec 6.2).

use std::{ops::Range, time::Duration};

/// Neighbouring suspicious sectors that are read again together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    /// From the first to the last suspicious sector.
    pub damage: Range<i32>,
    pub spent: Duration,
    pub passes: u32,
    /// Index into the speed steps.
    pub step: usize,
    /// Sectors that need more readings, as far as known.
    pub open: usize,
    /// Fewest open sectors so far.
    pub fewest: usize,
    /// Passes since that number went down.
    pub idle: u32,
    /// Passes in a row that brought no new reading for an open sector.
    pub barren: u32,
    pub done: bool,
}

/// Groups ascending sectors; gaps shorter than `gap` stay inside a window.
pub(crate) fn cluster(sectors: &[i32], gap: i32) -> Vec<Window> {
    let mut windows: Vec<Window> = Vec::new();
    for &lba in sectors {
        match windows.last_mut() {
            Some(last) if lba - last.damage.end < gap => {
                last.damage.end = lba + 1;
                last.open += 1;
            }
            _ => windows.push(Window {
                damage: lba..lba + 1,
                spent: Duration::ZERO,
                passes: 0,
                step: 0,
                open: 1,
                fewest: usize::MAX,
                idle: 0,
                barren: 0,
                done: false,
            }),
        }
    }
    windows
}

/// Grows `damage` to at least `size` sectors inside `limits`, evenly on both sides if possible.
pub(crate) fn extend(damage: &Range<i32>, size: i32, limits: &Range<i32>) -> Range<i32> {
    let size = size.max(damage.len() as i32).min(limits.len() as i32);
    let before = (size - damage.len() as i32) / 2;
    let start = (damage.start - before).clamp(limits.start, limits.end - size);
    start..start + size
}

/// A window as one round sees it.
#[derive(Clone, Debug)]
pub(crate) struct Spot {
    pub damage: Range<i32>,
    /// The audio around it.
    pub limits: Range<i32>,
    /// So many sectors earlier this pass begins; other for every pass.
    pub shift: i32,
}

/// What one round reads for each of the ascending `spots`. No sector is read twice.
///
/// Whoever reads all of it has read elsewhere for every single window. So the windows are not
/// larger than `least` as long as they reach `total` together, and grow only as far as needed.
pub(crate) fn lay_out(spots: &[Spot], least: i32, total: i32) -> Vec<Range<i32>> {
    let mut size = least;
    loop {
        let ranges = place(spots, size);
        let sum: usize = ranges.iter().map(ExactSizeIterator::len).sum();
        if sum as i64 >= i64::from(total) || size >= total {
            return ranges;
        }
        size = (size + (size / 8).max(1)).min(total);
    }
}

fn place(spots: &[Spot], size: i32) -> Vec<Range<i32>> {
    let mut ranges: Vec<Range<i32>> = Vec::with_capacity(spots.len());
    let mut last_end: Option<i32> = None;
    for spot in spots {
        let whole = extend(&spot.damage, size, &spot.limits);
        let mut range = (whole.start - spot.shift).max(spot.limits.start)..whole.end;
        if let (Some(before), Some(last)) = (last_end, ranges.last_mut()) {
            // Neighbours share what lies between them. The border moves as the start would.
            let gap = (spot.damage.start - before).max(0);
            let border = spot.damage.start - (gap / 2 + spot.shift).min(gap);
            last.end = last.end.min(border);
            range.start = range.start.max(border);
        }
        last_end = Some(spot.damage.end);
        ranges.push(range);
    }
    ranges
}

/// Ascending sectors as ranges.
pub(crate) fn as_ranges(sectors: impl IntoIterator<Item = i32>) -> Vec<Range<i32>> {
    let mut ranges: Vec<Range<i32>> = Vec::new();
    for lba in sectors {
        match ranges.last_mut() {
            Some(last) if last.end == lba => last.end += 1,
            _ => ranges.push(lba..lba + 1),
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_places_share_a_window() {
        let damage: Vec<_> = cluster(&[10, 11, 73, 200], 64)
            .into_iter()
            .map(|window| window.damage)
            .collect();
        assert_eq!(damage, [10..74, 200..201]);
    }

    #[test]
    fn windows_stay_inside_the_audio() {
        assert_eq!(extend(&(500..502), 128, &(0..1000)), 437..565);
        assert_eq!(extend(&(3..5), 128, &(0..1000)), 0..128);
        assert_eq!(extend(&(990..995), 128, &(0..1000)), 872..1000);
        assert_eq!(extend(&(20..30), 128, &(0..100)), 0..100);
        assert_eq!(extend(&(100..500), 128, &(0..1000)), 100..500);
    }

    fn spots(damage: &[Range<i32>], shift: i32) -> Vec<Spot> {
        let spot = |damage: &Range<i32>| Spot {
            damage: damage.clone(),
            limits: 0..100_000,
            shift,
        };
        damage.iter().map(spot).collect()
    }

    #[test]
    fn a_single_window_is_as_long_as_the_round_needs() {
        let damage = 5000..5002;
        let only = |shift, total| {
            let ranges = lay_out(&spots(std::slice::from_ref(&damage), shift), 179, total);
            assert_eq!(ranges.len(), 1);
            ranges[0].clone()
        };
        assert_eq!(only(7, 1075), 4457..5539);
        assert_eq!(only(0, 115), 4912..5091);
    }

    #[test]
    fn many_windows_stay_small() {
        let damage: Vec<_> = (1..50).map(|n| 1000 * n..1000 * n + 2).collect();
        let ranges = lay_out(&spots(&damage, 5), 179, 1075);
        assert!(ranges.iter().all(|range| range.len() == 184));
    }

    #[test]
    fn neighbours_never_overlap_and_keep_their_damage() {
        for shift in 0..=25 {
            for (least, total) in [(179, 115), (179, 1075), (179, 5200)] {
                let damage = [900..902, 970..1100, 1164..1165, 1400..1410];
                let ranges = lay_out(&spots(&damage, shift), least, total);
                assert!(ranges.windows(2).all(|pair| pair[0].end <= pair[1].start));
                for (range, damage) in ranges.iter().zip(&damage) {
                    assert!(range.start <= damage.start && damage.end <= range.end);
                }
                let sum: usize = ranges.iter().map(ExactSizeIterator::len).sum();
                assert!(sum as i32 >= total);
            }
        }
    }

    #[test]
    fn sectors_become_ranges() {
        assert_eq!(as_ranges([1, 2, 3, 7, 9, 10]), [1..4, 7..8, 9..11]);
    }
}
