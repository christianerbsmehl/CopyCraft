//! Tells readings from the disc apart from repetitions out of the drive's cache (kernel-spec 4.1).

use std::{collections::HashMap, ops::Range, time::Duration};

use copycraft_drive::Speed;

/// Number of a read command. Data fetched from the disc by different commands are independent.
pub(crate) type Epoch = u32;

/// Stands for everything an earlier run of the program read.
pub(crate) const RESTORED: Epoch = 1;

#[derive(Clone, Copy)]
struct Seen {
    /// Command that delivered the sector last.
    last: Epoch,
    /// Command that surely fetched these data from the disc.
    fetched: Epoch,
}

/// Consecutive commands without a jump. Read-ahead makes single ones fast, but not all together.
struct Stream {
    next: i32,
    start: Duration,
    fetched: u32,
}

pub(crate) struct Freshness {
    /// So many other sectors empty the cache.
    pub flush: u32,
    /// No cache is so large that it still holds a sector after so many others.
    pub most: u32,
    /// The fastest the disc can turn, if known.
    pub max_speed: Option<Speed>,
    hit_percent: u32,
    epoch: Epoch,
    sectors: HashMap<i32, Seen>,
    /// Successful commands in order.
    delivered: Vec<(Epoch, Range<i32>)>,
    stream: Option<Stream>,
}

pub(crate) struct Delivery {
    /// When the data of each sector were fetched.
    pub epochs: Vec<Epoch>,
    /// The answer was faster than the disc turns, although the cache should have been empty.
    pub too_fast: bool,
}

impl Freshness {
    pub fn new(flush: u32, most: u32, hit_percent: u32) -> Self {
        Self {
            flush: flush.min(most),
            most,
            max_speed: None,
            hit_percent,
            epoch: 0,
            sectors: HashMap::new(),
            delivered: Vec::new(),
            stream: None,
        }
    }

    /// An earlier run of the program may have left any of these in the cache: they count as
    /// fetched by command 1.
    pub fn restore(&mut self, sectors: impl Iterator<Item = i32>) {
        self.epoch = RESTORED;
        let seen = Seen {
            last: RESTORED,
            fetched: RESTORED,
        };
        self.sectors.extend(sectors.map(|lba| (lba, seen)));
    }

    /// Time went by that had nothing to do with the drive.
    pub fn pause(&mut self) {
        self.stream = None;
    }

    /// Sectors delivered last by this command or an earlier one have left a cache that `flush`
    /// others empty.
    fn flushed_until(&self, flush: u32) -> Epoch {
        let mut distinct = Distinct::default();
        for (epoch, range) in self.delivered.iter().rev() {
            distinct.add(range.clone());
            if distinct.count >= flush {
                return epoch - 1;
            }
        }
        0
    }

    /// The oldest command whose data these sectors could bring now. `Epoch::MAX`: all of them
    /// would come from the disc.
    pub fn oldest(&self, range: Range<i32>) -> Epoch {
        let known: Vec<Seen> = range
            .filter_map(|lba| self.sectors.get(&lba).copied())
            .collect();
        if known.is_empty() {
            return Epoch::MAX;
        }
        let limit = self.flushed_until(self.flush);
        let cached = known.iter().filter(|seen| seen.last > limit);
        cached.map(|seen| seen.fetched).min().unwrap_or(Epoch::MAX)
    }

    /// Notes one read command that ran from `start` to `end`.
    pub fn note(
        &mut self,
        range: Range<i32>,
        success: bool,
        start: Duration,
        end: Duration,
    ) -> Delivery {
        self.epoch += 1;
        let known: Vec<Option<Seen>> = range
            .clone()
            .map(|lba| self.sectors.get(&lba).copied())
            .collect();
        let limit = if known.iter().any(Option::is_some) {
            self.flushed_until(self.flush)
        } else {
            0
        };
        let fetched = |seen: &Option<Seen>| seen.is_none_or(|seen| seen.last <= limit);
        let count = known.iter().filter(|seen| fetched(seen)).count() as u32;
        let repeats = known.iter().any(|seen| seen.is_some() && fetched(seen));
        // What was read too long ago for any cache can only be fast because the drive read ahead.
        let too_fast = success && self.beats_the_disc(&range, count, start, end) && repeats && {
            let gone = self.flushed_until(self.most);
            let mut seen = known.iter().flatten();
            seen.any(|seen| gone < seen.last && seen.last <= limit)
        };

        let mut epochs = Vec::with_capacity(known.len());
        for (lba, seen) in range.clone().zip(known) {
            let fetched = match seen {
                Some(seen) if too_fast || seen.last > limit => seen.fetched,
                _ => self.epoch,
            };
            epochs.push(fetched);
            let last = self.epoch;
            self.sectors.insert(lba, Seen { last, fetched });
        }
        if success {
            self.delivered.push((self.epoch, range));
        }
        if too_fast || !success {
            self.stream = None;
        }
        Delivery { epochs, too_fast }
    }

    fn beats_the_disc(
        &mut self,
        range: &Range<i32>,
        fetched: u32,
        start: Duration,
        end: Duration,
    ) -> bool {
        let stream = match self.stream.take() {
            Some(stream) if stream.next == range.start => Stream {
                next: range.end,
                fetched: stream.fetched + fetched,
                ..stream
            },
            _ => Stream {
                next: range.end,
                start,
                fetched,
            },
        };
        let took = end.saturating_sub(stream.start);
        let disc = self
            .max_speed
            .map_or(Duration::ZERO, |speed| speed.disc_time(stream.fetched));
        self.stream = Some(stream);
        took * 100 < disc * self.hit_percent
    }
}

/// Counts different sectors in a growing set of ranges.
#[derive(Default)]
struct Distinct {
    ranges: Vec<Range<i32>>,
    count: u32,
}

impl Distinct {
    fn add(&mut self, mut new: Range<i32>) {
        self.ranges.retain(|old| {
            let apart = old.end < new.start || new.end < old.start;
            if !apart {
                new = new.start.min(old.start)..new.end.max(old.end);
            }
            apart
        });
        self.ranges.push(new);
        self.count = self.ranges.iter().map(|r| r.len() as u32).sum();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn freshness(flush: u32) -> Freshness {
        let mut freshness = Freshness::new(flush, 1000, 50);
        freshness.max_speed = Some(Speed(40));
        freshness
    }

    /// Reads at the pace of the disc.
    fn read(freshness: &mut Freshness, now: &mut u64, range: Range<i32>) -> Delivery {
        let start = Duration::from_millis(*now);
        *now += 9 * range.len() as u64 / 24 + 1;
        freshness.note(range, true, start, Duration::from_millis(*now))
    }

    #[test]
    fn a_repetition_counts_only_after_enough_other_sectors() {
        let (mut f, mut now) = (freshness(48), 0);
        assert_eq!(read(&mut f, &mut now, 0..2).epochs, [1, 1]);
        assert!(f.oldest(0..2) == 1);
        read(&mut f, &mut now, 100..124);
        // The same sectors again do not push anything out.
        read(&mut f, &mut now, 100..124);
        assert_eq!(read(&mut f, &mut now, 0..1).epochs, [1]);
        read(&mut f, &mut now, 124..148);
        read(&mut f, &mut now, 148..172);
        assert!(f.oldest(0..1) == Epoch::MAX);
        assert_eq!(read(&mut f, &mut now, 0..1).epochs, [7]);
    }

    #[test]
    fn failed_commands_push_nothing_out() {
        let (mut f, mut now) = (freshness(10), 0);
        read(&mut f, &mut now, 0..1);
        f.note(50..70, false, Duration::ZERO, Duration::ZERO);
        assert!(f.oldest(0..1) == 1);
    }

    #[test]
    fn answers_faster_than_the_disc_do_not_count() {
        let (mut f, mut now) = (freshness(48), 0);
        read(&mut f, &mut now, 0..24);
        read(&mut f, &mut now, 100..148);
        let at = Duration::from_millis(now);
        let delivery = f.note(0..24, true, at, at + Duration::from_millis(1));
        assert!(delivery.too_fast);
        assert_eq!(delivery.epochs, [1; 24]);
    }

    #[test]
    fn what_no_cache_can_still_hold_was_read_ahead() {
        let (mut f, mut now) = (freshness(48), 0);
        read(&mut f, &mut now, 0..24);
        read(&mut f, &mut now, 100..1100);
        let at = Duration::from_millis(now);
        let delivery = f.note(0..24, true, at, at + Duration::from_millis(1));
        assert!(!delivery.too_fast);
        assert_eq!(delivery.epochs, [3; 24]);
    }

    #[test]
    fn read_ahead_within_a_stream_is_no_cache() {
        let (mut f, mut now) = (freshness(48), 0);
        read(&mut f, &mut now, 0..200);
        let ms = |ms: u64| Duration::from_millis(1000 + ms);
        // A slow start, then two answers from the read-ahead.
        assert!(!f.note(0..24, true, ms(0), ms(100)).too_fast);
        assert!(!f.note(24..48, true, ms(100), ms(101)).too_fast);
        assert!(!f.note(48..72, true, ms(101), ms(102)).too_fast);
    }
}
