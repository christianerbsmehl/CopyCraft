//! Reading and rereading (kernel-spec 6).

use std::{collections::BTreeSet, ops::Range, time::Duration};

use copycraft_core::{Lba, SplitMix64, SAMPLES_PER_SECTOR};
use copycraft_drive::Speed;

use crate::{
    engine::Engine,
    reader::{Area, Outcome},
    saved::Stage,
    session::{ReadFailure, Stop},
    windows::{as_ranges, cluster, extend, lay_out, Spot, Window},
    Event, Mode, RepairOrder, Reread, State, Suspicion, Warning,
};

/// Rounds in which the second pass catches up on sectors that came from the cache.
const CATCH_UP_ROUNDS: u32 = 6;
/// Passes without any new reading before a window gives up or slows down.
const BARREN_PASSES: u32 = 3;
/// A window also reads its healthy neighbours. If that raises doubts about one of them, it gets a
/// window of its own, but not without end.
const REFINE_ROUNDS: u32 = 8;
/// A repair takes seconds, a minute of rereading can bring it within reach. The wait doubles each
/// time.
const FIRST_REPAIR_AFTER: Duration = Duration::from_secs(60);
/// One command is at most so long. A round must be longer than the cache by this and the shift.
const LONGEST_BLOCK: i32 = 26;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pass {
    First,
    /// The sectors were read before: they must come from the disc again.
    Again,
}

impl Engine<'_> {
    pub(crate) fn fast_pass(&mut self) -> Result<(), Stop> {
        // After a new start some tracks may be confirmed already, after an interruption some
        // sectors read.
        let Some(readings) = &mut self.readings else {
            return Ok(());
        };
        let ranges = as_ranges(readings.sectors().filter(|&lba| readings.is_untried(lba)));
        let before = std::mem::take(&mut readings.pass).max(1);
        if !ranges.is_empty() {
            self.done_before = self.sectors_done(&ranges);
            self.session.enter(State::FastPass);
            self.show_restored();
            self.pass(&ranges, Pass::First, None)?;
        }
        if let Some(readings) = &mut self.readings {
            readings.pass = before;
        }
        Ok(())
    }

    /// Sectors of an interrupted pass that need not be read again. Otherwise 0.
    fn sectors_done(&self, left: &[Range<i32>]) -> u32 {
        let Some(readings) = self.readings.as_ref().filter(|_| self.resumed) else {
            return 0;
        };
        let left: usize = left.iter().map(ExactSizeIterator::len).sum();
        (readings.sectors().count() - left) as u32
    }

    /// Reads once more what no database confirmed. `false` if there is nothing to read.
    pub(crate) fn second_pass(&mut self) -> Result<bool, Stop> {
        let everything = self.job.mode == Mode::AlwaysSecure;
        let Some(readings) = &mut self.readings else {
            return Ok(false);
        };
        let wanted = |lba: &i32| everything || !readings.is_confirmed(*lba);
        if !readings.sectors().any(|lba| wanted(&lba)) {
            return Ok(false);
        }
        if self.stage >= Stage::Reread {
            // It was done before the interruption.
            return Ok(true);
        }
        let left = readings.sectors().filter(wanted);
        let mut ranges = as_ranges(left.filter(|&lba| !readings.was_read_in(lba, 2)));
        readings.pass = 1;
        self.stage = Stage::Second;
        if ranges.is_empty() {
            return Ok(true);
        }
        self.done_before = self.sectors_done(&ranges);
        self.session.enter(State::SecondPass);
        // Sectors that cannot be read wait for their window.
        self.reader.skip_bad = true;
        let mut result = Ok(());
        for _ in 0..CATCH_UP_ROUNDS {
            match self.pass(&ranges, Pass::Again, None) {
                Ok(stale) => ranges = as_ranges(stale),
                Err(stop) => result = Err(stop),
            }
            if result.is_err() || ranges.is_empty() || self.small_disc {
                break;
            }
            // Still the same pass.
            self.catching_up = true;
            if let Some(readings) = &mut self.readings {
                readings.pass -= 1;
            }
        }
        self.catching_up = false;
        self.reader.skip_bad = false;
        result.map(|()| true)
    }

    /// Reads every sector of `ranges` once. Returns the sectors whose data came from the cache.
    pub(crate) fn pass(
        &mut self,
        ranges: &[Range<i32>],
        kind: Pass,
        deadline: Option<Duration>,
    ) -> Result<Vec<i32>, Stop> {
        if let Some(readings) = &mut self.readings {
            readings.pass += 1;
        }
        let mut done = std::mem::take(&mut self.done_before);
        let total = done + ranges.iter().map(ExactSizeIterator::len).sum::<usize>() as u32;
        let mut stale = Vec::new();
        for range in ranges {
            let Some((_, area)) = self.area(range.start) else {
                continue;
            };
            let most = self.job.params.jitter_overlap_max;
            let known = match &mut self.readings {
                Some(readings) if kind == Pass::First => {
                    readings.known_before(range.start, most)?
                }
                _ => Vec::new(),
            };
            self.reader.begin_run_behind(&area, range.start, &known);
            let mut at = range.start;
            while at < range.end {
                // Only rereading has a deadline, and only rereading may be cut short.
                if deadline.is_some_and(|deadline| {
                    self.session.is_finishing() || self.session.clock.now() >= deadline
                }) {
                    return Ok(stale);
                }
                if kind == Pass::Again {
                    self.empty_cache(&(at..range.end))?;
                }
                let outcomes = match (kind, &mut self.readings) {
                    (Pass::Again, Some(readings)) => self.reader.next_block_again(
                        &mut self.session,
                        &area,
                        at,
                        range.end,
                        readings,
                    )?,
                    _ => self
                        .reader
                        .next_block(&mut self.session, &area, at, range.end)?,
                };
                at += outcomes.len() as i32;
                done += outcomes.len() as u32;
                for outcome in outcomes {
                    let lba = outcome.lba;
                    if !self.keep(outcome, kind)? {
                        stale.push(lba);
                    }
                }
                self.session.progress(done, total, Lba(at));
                self.save(false);
            }
            if kind == Pass::First {
                self.check_end(range)?;
            }
        }
        Ok(stale)
    }

    /// Whether what was read joins the confirmed audio behind it.
    fn check_end(&mut self, range: &Range<i32>) -> Result<(), Stop> {
        let Some(readings) = &mut self.readings else {
            return Ok(());
        };
        if !readings.is_confirmed(range.end) {
            return Ok(());
        }
        let behind = readings.data(range.end)?;
        if behind.is_some_and(|data| !self.reader.joins(&self.job.params, range.end, &data)) {
            let sector = Lba(range.start);
            self.session.warn(Warning::PlaceUncertain { sector });
        }
        Ok(())
    }

    pub(crate) fn area(&self, lba: i32) -> Option<(Range<i32>, Area)> {
        self.areas
            .iter()
            .find(|(sectors, _)| sectors.contains(&lba))
            .cloned()
    }

    /// Stores the outcome for one sector. `false` if it came from the cache.
    fn keep(&mut self, outcome: Outcome, kind: Pass) -> Result<bool, Stop> {
        let Outcome {
            lba,
            reading,
            padded,
            seam_ambiguous,
        } = outcome;
        let Some(readings) = &mut self.readings else {
            return Ok(true);
        };
        let speed = self.session.speed;
        let planned = matches!(self.session.state, State::FastPass | State::SecondPass);
        readings.note_attempt(lba, planned && !self.catching_up);
        let known = readings.has_data(lba);
        let first = kind == Pass::First;
        let cause = match &reading {
            None if usize::from(padded) == SAMPLES_PER_SECTOR => None,
            None => first.then_some(Suspicion::ReadError),
            Some(reading) if reading.c2.is_some() => Some(Suspicion::C2Reported),
            Some(_) if seam_ambiguous => (!known).then_some(Suspicion::SeamAmbiguous),
            Some(_) => None,
        };
        let mut counted = true;
        match reading {
            // A sector that fits nowhere says nothing about the one already there.
            Some(_) if seam_ambiguous && known => {}
            Some(reading) => {
                if !known {
                    readings.set_padding(lba, padded);
                }
                if seam_ambiguous {
                    readings.mark_seam(lba);
                }
                counted = readings.add(lba, reading, speed)?;
            }
            None if first => readings.set_padding(lba, padded),
            None => {}
        }
        if let Some(cause) = cause {
            self.session.emit(Event::SectorSuspect {
                from: Lba(lba),
                to: Lba(lba + 1),
                cause,
            });
        }
        Ok(counted)
    }

    /// Reads elsewhere until the next sectors of the pass over `rest` must come from the disc.
    fn empty_cache(&mut self, rest: &Range<i32>) -> Result<(), Stop> {
        let block = self.session.drive.max_block(self.session.want()) as i32;
        let next = rest.start..rest.end.min(rest.start + block.max(1));
        if self.counts_now(&next) {
            return Ok(());
        }
        let raw = self.reader.raw_sectors(next.clone());
        let rest = self.reader.raw_sectors(rest.clone());
        let programs = self.areas.iter().map(|(_, area)| area.program.clone());
        let audio: usize = programs.clone().map(|program| program.len()).sum();
        if (audio as u32) < self.session.freshness.flush + raw.len() as u32 {
            if !self.small_disc {
                self.small_disc = true;
                self.session.warn(Warning::CacheLargerThanDisc);
            }
            return Ok(());
        }
        // Behind the pass first, then before it, at last its own far end.
        let mut elsewhere: Vec<Range<i32>> = Vec::new();
        let mut add = |from: i32, to: i32| {
            let starts = (from..to).step_by(block as usize);
            elsewhere.extend(starts.map(|start| start..(start + block).min(to)));
        };
        for program in programs.clone() {
            add(program.start.max(rest.end), program.end);
        }
        for program in programs.clone() {
            add(program.start, program.end.min(rest.start));
        }
        for program in programs {
            add(program.start.max(raw.end), program.end.min(rest.end));
        }
        for filler in elsewhere {
            if self.reader.known_bad(filler.clone()) {
                continue;
            }
            match self.session.read(Lba(filler.start), filler.len() as u32) {
                Ok(_) | Err(ReadFailure::Unreadable) => {}
                Err(ReadFailure::Stop(stop)) => return Err(stop),
            }
            if self.counts_now(&next) {
                break;
            }
        }
        Ok(())
    }

    /// Whether readings of these sectors would be independent of the earlier ones.
    fn counts_now(&self, sectors: &Range<i32>) -> bool {
        let Some(readings) = &self.readings else {
            return true;
        };
        let raw = self.reader.raw_sectors(sectors.clone());
        let oldest = self.session.freshness.oldest(raw.clone());
        if oldest == u32::MAX {
            return true;
        }
        sectors.clone().all(|lba| {
            let raw = self.reader.raw_sectors(lba..lba + 1);
            readings.would_count(lba, self.session.freshness.oldest(raw))
        })
    }

    /// Rereads suspicious places in windows, each in turn, until they are settled or too costly.
    pub(crate) fn refine(&mut self) -> Result<(), Stop> {
        let open = self.open_sectors(None)?;
        if open.is_empty() {
            return Ok(());
        }
        self.session.enter(State::Refine);
        self.reread_deadline();
        self.check_cache(&open)?;
        let steps = self.speed_steps();
        let mut given_up = BTreeSet::new();
        for _ in 0..REFINE_ROUNDS {
            let open = self.open_sectors(None)?;
            let open: Vec<i32> = (open.into_iter())
                .filter(|lba| !given_up.contains(lba))
                .collect();
            let mut windows = cluster(&open, self.least_gap());
            if windows.is_empty() {
                break;
            }
            self.settle(&mut windows, &steps)?;
            if self.time_is_up {
                break;
            }
            for window in &windows {
                self.spent.push((window.damage.clone(), window.spent));
                given_up.extend(self.open_sectors(Some(window.damage.clone()))?);
            }
        }
        // Slow is only for damaged places.
        let at = open.last().map_or(0, |lba| lba + 1);
        self.session.set_speed(Speed::MAX, Lba(at))
    }

    /// Reads a healthy stretch twice that should just empty the cache. If the second time is
    /// faster than the disc turns, the guard of the session raises the size. Without this a cache
    /// measured too small could pass for new readings: short windows hide it behind the seek.
    fn check_cache(&mut self, open: &[i32]) -> Result<(), Stop> {
        let most = self.job.params.cache_flush(None);
        while self.session.freshness.flush < most && !self.small_disc {
            let length = self.session.freshness.flush as i32 + 2 * LONGEST_BLOCK;
            let Some(stretch) = self.healthy_stretch(open, length) else {
                break;
            };
            self.read_through(&stretch)?;
            let strikes = self.session.strikes();
            self.read_through(&stretch)?;
            if self.session.strikes() == strikes {
                break;
            }
        }
        Ok(())
    }

    /// The first `length` sectors in a row without any of the ascending `open` ones.
    fn healthy_stretch(&self, open: &[i32], length: i32) -> Option<Range<i32>> {
        self.areas.iter().find_map(|(_, area)| {
            let program = area.program.clone();
            let inside = open.iter().copied().filter(|lba| program.contains(lba));
            let mut start = program.start;
            for bad in inside.chain([program.end]) {
                if bad - start >= length {
                    return Some(start..start + length);
                }
                start = bad + 1;
            }
            None
        })
    }

    fn read_through(&mut self, sectors: &Range<i32>) -> Result<(), Stop> {
        let block = self.session.drive.max_block(self.session.want()).max(1);
        for start in sectors.clone().step_by(block as usize) {
            let count = block.min((sectors.end - start) as u32);
            match self.session.read(Lba(start), count) {
                Ok(_) | Err(ReadFailure::Unreadable) => {}
                Err(ReadFailure::Stop(stop)) => return Err(stop),
            }
        }
        Ok(())
    }

    /// Reads the windows round after round until none is left.
    pub(crate) fn settle(&mut self, windows: &mut [Window], steps: &[Speed]) -> Result<(), Stop> {
        let mut rounds = self.session.reread.map_or(0, |reread| reread.round);
        let mut wait = FIRST_REPAIR_AFTER;
        let mut next_repair = self.session.clock.now() + wait;
        while windows.iter().any(|window| !window.done) {
            let now = self.session.clock.now();
            let repair = self.job.repair == RepairOrder::First && now >= next_repair;
            // Who finishes early gets the last repair right away.
            if repair && !self.session.is_finishing() {
                self.repair_between(windows)?;
                wait *= 2;
                next_repair = self.session.clock.now() + wait;
                continue;
            }
            rounds += 1;
            let left = windows.iter().filter(|window| !window.done);
            let mut reread = Reread {
                round: rounds,
                places: left.clone().count() as u32,
                sectors: left.map(|window| window.open as u32).sum(),
            };
            self.session.reread = Some(reread);
            self.session.emit(Event::RereadRound { reread });
            let ranges = self.round(windows);
            let left = windows.iter_mut().filter(|window| !window.done);
            let mut round: Vec<_> = left.zip(ranges).collect();
            // Changing the speed takes seconds, so it happens once per step and not per window.
            round.sort_by_key(|(window, _)| window.step);
            for (window, range) in round {
                if self.out_of_time()? {
                    return Ok(());
                }
                let before = window.open as u32;
                self.window_pass(window, range, steps)?;
                let after = if window.done { 0 } else { window.open as u32 };
                reread.places -= u32::from(window.done);
                reread.sectors = (reread.sectors + after).saturating_sub(before);
                self.session.reread = Some(reread);
            }
        }
        Ok(())
    }

    /// Better readings may have brought the damage within reach of the parity data.
    fn repair_between(&mut self, windows: &mut [Window]) -> Result<(), Stop> {
        let state = self.session.state;
        self.verify(State::Verify2)?;
        self.repair()?;
        for window in windows.iter_mut().filter(|window| !window.done) {
            window.open = self.open_sectors(Some(window.damage.clone()))?.len();
            window.done = window.open == 0;
        }
        self.session.enter(state);
        Ok(())
    }

    /// When all rereading of this disc has to end. The time starts with the first question.
    pub(crate) fn reread_deadline(&mut self) -> Option<Duration> {
        let budget = (self.job.params.limits(self.job.effort)).disc_budget_ms?;
        let end = self.session.clock.now() + Duration::from_millis(budget);
        Some(*self.session.reread_end.get_or_insert(end))
    }

    /// Whether the time for the disc is over or nobody wants to wait any longer. Only for those who still have something to read.
    pub(crate) fn out_of_time(&mut self) -> Result<bool, Stop> {
        let now = self.session.clock.now();
        let finishing = self.session.is_finishing();
        let in_time = !finishing && self.reread_deadline().is_none_or(|end| now < end);
        if self.time_is_up || in_time {
            return Ok(self.time_is_up);
        }
        self.time_is_up = true;
        let limits = self.job.params.limits(self.job.effort);
        let open = self.open_sectors(None)?.len() as u32;
        self.session.warn(if finishing {
            Warning::FinishedEarly { open }
        } else {
            Warning::TimeLimitReached {
                limit_ms: limits.disc_budget_ms.unwrap_or_default(),
                open,
            }
        });
        Ok(true)
    }

    /// What the next round reads for each window that is not done.
    fn round(&self, windows: &[Window]) -> Vec<Range<i32>> {
        let spots: Vec<Spot> = windows
            .iter()
            .filter(|window| !window.done)
            .map(|window| Spot {
                damage: window.damage.clone(),
                limits: (self.area(window.damage.start))
                    .map_or_else(|| window.damage.clone(), |(limits, _)| limits),
                shift: self.window_shift(&window.damage, window.passes),
            })
            .collect();
        let params = &self.job.params;
        let spare = LONGEST_BLOCK + params.window_shift_max as i32;
        let least = params.window_min_sectors as i32 + spare;
        lay_out(&spots, least, self.session.freshness.flush as i32 + spare)
    }

    /// Suspicious places closer than this share a window.
    pub(crate) fn least_gap(&self) -> i32 {
        self.job.params.window_min_sectors as i32 / 2
    }

    /// Sectors that need more readings, everywhere or in a range.
    pub(crate) fn open_sectors(&mut self, range: Option<Range<i32>>) -> Result<Vec<i32>, Stop> {
        let Some(readings) = &mut self.readings else {
            return Ok(Vec::new());
        };
        let sectors: Vec<i32> = match range {
            Some(range) => range.collect(),
            None => readings.sectors().collect(),
        };
        let mut open = Vec::new();
        for lba in sectors {
            if readings.is_open(lba)? {
                open.push(lba);
            }
        }
        Ok(open)
    }

    pub(crate) fn window_size(&self) -> i32 {
        let least = self.job.params.window_min_sectors;
        self.session.freshness.flush.max(least) as i32
    }

    /// Highest speed first, then the steps the drive really has.
    pub(crate) fn speed_steps(&self) -> Vec<Speed> {
        let fastest = self.session.freshness.max_speed.unwrap_or(Speed::MAX);
        let mut steps = vec![Speed::MAX];
        for &wanted in &self.job.params.speed_steps {
            let speeds = &self.job.profile.speeds;
            let possible = speeds.iter().filter(|speed| speed.0 <= wanted).max();
            match possible {
                Some(&speed) if speed < fastest && !steps.contains(&speed) => steps.push(speed),
                _ => {}
            }
        }
        steps
    }

    /// Sectors to read around the damage; every pass begins somewhere else.
    pub(crate) fn window_range(
        &self,
        damage: &Range<i32>,
        limits: &Range<i32>,
        pass: u32,
    ) -> Range<i32> {
        let most_shift = self.job.params.window_shift_max as i32;
        // Whoever reads all of it has emptied the cache for the next time.
        let size = self.window_size() + LONGEST_BLOCK + most_shift;
        let whole = extend(damage, size, limits);
        let shift = self.window_shift(damage, pass);
        (whole.start - shift).max(limits.start)..whole.end
    }

    fn window_shift(&self, damage: &Range<i32>, pass: u32) -> i32 {
        let keys = [damage.start as u64, u64::from(pass)];
        let most = self.job.params.window_shift_max;
        SplitMix64::keyed(self.job.seed, &keys).between(0, most.into()) as i32
    }

    /// Whether more attempts at the present speed are pointless for all these sectors.
    pub(crate) fn is_hopeless(&self, sectors: &[i32]) -> bool {
        let mut sectors = sectors.iter();
        sectors.all(|&lba| self.reader.is_hopeless(&self.session, lba))
    }

    fn window_pass(
        &mut self,
        window: &mut Window,
        range: Range<i32>,
        steps: &[Speed],
    ) -> Result<(), Stop> {
        if self.area(window.damage.start).is_none() {
            window.done = true;
            return Ok(());
        }
        let params = &self.job.params;
        let budget = Duration::from_millis(params.limits(self.job.effort).window_budget_ms);

        let speed = steps[window.step.min(steps.len() - 1)];
        let started = self.session.clock.now();
        self.session.set_speed(speed, Lba(range.start))?;
        let counts = |engine: &Self, sectors: &[i32]| -> usize {
            let readings = engine.readings.as_ref();
            readings.map_or(0, |r| sectors.iter().map(|&s| r.reading_count(s)).sum())
        };
        let before = self.open_sectors(Some(range.clone()))?;
        if self.is_hopeless(&before) {
            // The drive gave up on all of them at this speed before.
            if window.step + 1 < steps.len() {
                window.step += 1;
            } else {
                window.done = true;
            }
            return Ok(());
        }
        let had = counts(self, &before);
        let deadline = started + budget.saturating_sub(window.spent);
        let deadline = (self.reread_deadline()).map_or(deadline, |end| end.min(deadline));
        self.pass(std::slice::from_ref(&range), Pass::Again, Some(deadline))?;
        let gained = counts(self, &before) > had;
        window.spent += self.session.clock.now().saturating_sub(started);
        window.passes += 1;

        let open = self.open_sectors(Some(range.clone()))?;
        self.session.emit(Event::WindowPass {
            from: Lba(range.start),
            to: Lba(range.end),
            damage: Some((Lba(window.damage.start), Lba(window.damage.end))),
            pass: window.passes,
            speed: self.session.speed,
            open: open.len() as u32,
        });
        window.open = open.len();
        if open.is_empty() || window.spent >= budget {
            window.done = true;
            return Ok(());
        }
        window.barren = if gained { 0 } else { window.barren + 1 };
        window.idle += 1;
        if open.len() < window.fewest {
            window.fewest = open.len();
            window.idle = 0;
        }
        let stuck = self.is_hopeless(&open) || window.barren >= BARREN_PASSES;
        if stuck || window.idle >= self.job.params.slower_after_passes {
            if window.step + 1 < steps.len() {
                window.step += 1;
                window.idle = 0;
                window.barren = 0;
            } else if stuck {
                window.done = true;
            }
        }
        Ok(())
    }
}
