//! Measures what a drive really does (kernel-spec 4). What it claims is only a hint.

use std::{ops::Range, time::Duration};

use copycraft_core::{align, Fit, Lba, RipParams, Search, SplitMix64, Stretch, SECTOR_BYTES};
use thiserror::Error;

use crate::{
    qchannel::QContent, C2Evidence, C2Trust, Drive, DriveError, DriveProfile, ReadResult, Speed,
    Want,
};

/// Ten minutes. Less audio cannot empty a large cache.
const LEAST_AUDIO: i32 = 10 * 60 * 75;
/// Every speed common drives have offered.
const SPEEDS: [u16; 15] = [1, 2, 4, 6, 8, 10, 12, 16, 20, 24, 32, 40, 48, 52, 56];
/// Sectors per reading when looking for shifts: enough for a shift of two sectors.
const FIT_SECTORS: u32 = 5;
/// Without so many places that sound different from their surroundings nothing is certain.
const LEAST_PLACES: usize = 10;
/// Keeps the read-ahead behind a block out of the measurement.
const GAP: u32 = 500;
const Q_PLACES: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ProbeError {
    #[error("the test needs a disc with at least ten minutes of audio in one piece")]
    DiscTooShort,
    #[error("the drive cannot read audio with any known command")]
    NoReadCommand,
    #[error("the drive cannot read this disc")]
    DiscUnreadable,
    #[error("the measurement was cancelled")]
    Cancelled,
    #[error("{0}")]
    Drive(#[from] DriveError),
}

/// Runs every test with the inserted disc. The offset stays open: it needs known discs.
/// `cancelled` is asked before every reading.
pub fn probe(
    drive: &mut dyn Drive,
    params: &RipParams,
    seed: u64,
    cancelled: &dyn Fn() -> bool,
) -> Result<DriveProfile, ProbeError> {
    let result = measure(drive, params, seed, cancelled);
    if cancelled() {
        // Leave the drive as it was found.
        let _ = drive.set_speed(Speed::MAX);
        return Err(ProbeError::Cancelled);
    }
    result
}

fn measure(
    drive: &mut dyn Drive,
    params: &RipParams,
    seed: u64,
    cancelled: &dyn Fn() -> bool,
) -> Result<DriveProfile, ProbeError> {
    let identity = drive.identity()?;
    let toc = drive.toc()?;
    let extents = toc.audio_extents();
    let extent = extents
        .iter()
        .max_by_key(|extent| extent.end - extent.start)
        .filter(|extent| extent.end - extent.start >= LEAST_AUDIO)
        .ok_or(ProbeError::DiscTooShort)?;
    let mut probe = Probe {
        audio: extent.start.0..extent.end.0,
        fastest: Speed::MAX,
        flush: 0,
        rng: SplitMix64::keyed(seed, &[0x9806]),
        next: extent.start.0,
        params,
        drive,
        cancelled,
    };
    let read_command = probe.read_command()?;
    if !probe.reads_anything()? {
        return Err(ProbeError::DiscUnreadable);
    }
    let speeds = probe.speeds()?;
    if let Some(&fastest) = speeds.last() {
        probe.fastest = fastest;
    }
    let cache_sectors = probe.cache()?;
    probe.flush = params.cache_flush(cache_sectors);
    let accurate_stream = probe.accurate_stream()?;
    let extra = params.overread_sectors as i32;
    let overread_in = extent.after_lead_in && {
        let start = extent.start.0;
        probe.overread(start - extra..start)?
    };
    let overread_out = extent.before_lead_out && {
        let end = extent.end.0;
        probe.overread(end..end + extra)?
    };
    Ok(DriveProfile {
        identity,
        read_command,
        accurate_stream,
        cache_sectors,
        c2: probe.c2()?,
        c2_evidence: C2Evidence::default(),
        offset: None,
        overread_in,
        overread_out,
        speeds,
        q_shift: probe.q_shift()?,
    })
}

struct Probe<'a> {
    drive: &'a mut dyn Drive,
    cancelled: &'a dyn Fn() -> bool,
    params: &'a RipParams,
    audio: Range<i32>,
    fastest: Speed,
    /// Sectors that surely empty the cache.
    flush: u32,
    rng: SplitMix64,
    /// Everything from here on was not read for a long time.
    next: i32,
}

/// Damaged places are no reason to stop the test.
fn tolerate(result: Result<ReadResult, DriveError>) -> Result<Option<ReadResult>, DriveError> {
    match result {
        Ok(result) => Ok(Some(result)),
        Err(DriveError::Unreadable { .. } | DriveError::Timeout | DriveError::Unsupported) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

impl Probe<'_> {
    fn read(&mut self, lba: Lba, count: u32, want: Want) -> Result<ReadResult, DriveError> {
        if (self.cancelled)() {
            // Only ends the test: `probe` tells the caller why.
            return Err(DriveError::NotReady);
        }
        self.drive.read(lba, count, want)
    }

    fn read_command(&mut self) -> Result<crate::ReadCommand, ProbeError> {
        let length = self.audio.len() as i32;
        let places = [1, 2, 3].map(|n| Lba(self.audio.start + length * n / 4));
        match self.drive.select_read_command(&places) {
            Err(DriveError::Unsupported) => Err(ProbeError::NoReadCommand),
            other => Ok(other?),
        }
    }

    /// Without a single good sector every test would take very long and find nothing but nonsense.
    fn reads_anything(&mut self) -> Result<bool, DriveError> {
        let length = self.audio.len() as i32;
        let places = self.params.unreadable_min_places as i32;
        for n in 1..=places {
            let lba = Lba(self.audio.start + length / (places + 1) * n);
            if tolerate(self.read(lba, 1, Want::default()))?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Asks for every speed and notes what the drive then reports. Ends at full speed.
    fn speeds(&mut self) -> Result<Vec<Speed>, DriveError> {
        let mut speeds = Vec::new();
        for speed in SPEEDS.map(Speed).into_iter().chain([Speed::MAX]) {
            match self.drive.set_speed(speed) {
                Ok(actual) if actual != Speed::MAX => speeds.push(actual),
                Ok(_) | Err(DriveError::Unsupported | DriveError::Other { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        speeds.sort_unstable();
        speeds.dedup();
        Ok(speeds)
    }

    fn block(&self) -> u32 {
        self.drive.max_block(Want::default())
    }

    /// A place with `sectors` of audio behind it.
    fn place(&mut self, sectors: u32) -> i32 {
        let last = i64::from(self.audio.end) - i64::from(sectors);
        self.rng.between(self.audio.start.into(), last) as i32
    }

    /// Start of the next `sectors` in the audio that no command touched for a long time.
    fn untouched(&mut self, sectors: u32) -> i32 {
        if self.next + sectors as i32 > self.audio.end {
            self.next = self.audio.start;
        }
        let start = self.next;
        self.next += sectors as i32;
        start
    }

    /// Reads `sectors` others. They must not be in the cache, or they would push nothing out.
    fn read_elsewhere(&mut self, sectors: u32) -> Result<(), DriveError> {
        let mut at = self.untouched(sectors);
        let mut left = sectors;
        while left > 0 {
            let count = left.min(self.block());
            tolerate(self.read(Lba(at), count, Want::default()))?;
            at += count as i32;
            left -= count;
        }
        Ok(())
    }

    /// Size of the cache, or `None` if it is too large or the answers contradict each other.
    fn cache(&mut self) -> Result<Option<u32>, DriveError> {
        let block = self.block();
        let most = self.params.cache_probe_max_sectors;
        if !match self.comes_from_cache(0)? {
            Some(cached) => cached,
            None => return Ok(None),
        } {
            return Ok(Some(0));
        }
        // `low` still finds the block in the cache, `high` does not.
        let (mut low, mut high) = (0, block);
        loop {
            match self.comes_from_cache(high)? {
                None => return Ok(None),
                Some(false) => break,
                Some(true) if high >= most => return Ok(None),
                Some(true) => (low, high) = (high, (2 * high).min(most)),
            }
        }
        while high - low > (low / 32).max(4) {
            let middle = low + (high - low) / 2;
            match self.comes_from_cache(middle)? {
                None => return Ok(None),
                Some(true) => low = middle,
                Some(false) => high = middle,
            }
        }
        // The block itself was in the cache as well.
        Ok(Some(high + block))
    }

    /// Whether a block is still in the cache after `sectors` others. `None`: no clear answer.
    fn comes_from_cache(&mut self, sectors: u32) -> Result<Option<bool>, DriveError> {
        let samples = self.params.cache_probe_samples;
        let block = self.block();
        let limit = self.fastest.disc_time(block) * self.params.cache_hit_time_percent / 100;
        for _ in 0..2 {
            let (mut hits, mut answers) = (0, 0);
            for _ in 0..3 * samples {
                let lba = self.untouched(block + GAP);
                let first = tolerate(self.read(Lba(lba), block, Want::default()))?;
                self.read_elsewhere(sectors)?;
                let again = tolerate(self.read(Lba(lba), block, Want::default()))?;
                if let (Some(_), Some(again)) = (first, again) {
                    hits += u32::from(self.is_faster(again.duration, limit));
                    answers += 1;
                }
                if answers == samples {
                    break;
                }
            }
            // One stray value is allowed, as in the median of five.
            let strays = hits.min(answers - hits);
            if answers == samples && strays * 5 <= samples {
                return Ok(Some(hits * 2 > samples));
            }
        }
        Ok(None)
    }

    fn is_faster(&self, duration: Duration, limit: Duration) -> bool {
        // Without a known speed nothing can be too fast, and the cache stays unknown.
        self.fastest != Speed::MAX && duration < limit
    }

    fn accurate_stream(&mut self) -> Result<bool, DriveError> {
        let params = self.params;
        let search = Search {
            max_shift: 2 * params.jitter_search_samples as i32,
            min_samples: params.jitter_match_samples as i32,
        };
        let mut firsts: Vec<(i32, Vec<u8>)> = Vec::new();
        for _ in 0..3 * params.accurate_stream_places {
            let lba = self.place(FIT_SECTORS);
            let reading = tolerate(self.read(Lba(lba), FIT_SECTORS, Want::default()))?;
            if let Some(reading) = reading {
                // Silence and patterns fit everywhere.
                let itself = [Stretch {
                    start: 0,
                    audio: &reading.audio,
                }];
                if align(&itself, 0, &reading.audio, search) == Fit::Unique(0) {
                    firsts.push((lba, reading.audio));
                }
            }
            if firsts.len() >= params.accurate_stream_places as usize {
                break;
            }
        }
        for _ in 1..params.accurate_stream_readings {
            self.read_elsewhere(self.flush)?;
            for (lba, first) in &firsts {
                let again = tolerate(self.read(Lba(*lba), FIT_SECTORS, Want::default()))?;
                let known = [Stretch {
                    start: 0,
                    audio: first,
                }];
                let Some(again) = again.filter(|again| again.audio != *first) else {
                    continue;
                };
                if !matches!(align(&known, 0, &again.audio, search), Fit::Unique(0)) {
                    return Ok(false);
                }
            }
        }
        Ok(firsts.len() >= LEAST_PLACES)
    }

    /// Whether the sectors beyond the edge can be read. Silence proves nothing: drives that cannot
    /// do it like to deliver silence instead of an error.
    fn overread(&mut self, sectors: Range<i32>) -> Result<bool, DriveError> {
        // One sector of the program area on the inside shows whether the audio goes on.
        let before = sectors.start < self.audio.start;
        let (from, count) = if before {
            (sectors.start, sectors.len() as u32 + 1)
        } else {
            (sectors.start - 1, sectors.len() as u32 + 1)
        };
        let inside = if before { self.audio.start } else { from };
        let mut first: Option<Vec<u8>> = None;
        for _ in 0..3 {
            self.read_elsewhere(self.flush)?;
            let Some(edge) = tolerate(self.read(Lba(inside), 1, Want::default()))? else {
                return Ok(false);
            };
            self.read_elsewhere(self.flush)?;
            let Some(all) = tolerate(self.read(Lba(from), count, Want::default()))? else {
                return Ok(false);
            };
            let at = (inside - from) as usize * SECTOR_BYTES;
            if all.audio[at..at + SECTOR_BYTES] != edge.audio[..] {
                return Ok(false);
            }
            if first.get_or_insert_with(|| all.audio.clone()) != &all.audio {
                return Ok(false);
            }
        }
        let outside = first.unwrap_or_default();
        let outside = if before {
            &outside[..outside.len() - SECTOR_BYTES]
        } else {
            &outside[SECTOR_BYTES..]
        };
        Ok(outside.iter().any(|&byte| byte != 0))
    }

    fn c2(&mut self) -> Result<C2Trust, DriveError> {
        let want = Want { c2: true, q: false };
        for _ in 0..3 {
            let lba = self.place(1);
            match self.read(Lba(lba), 1, want) {
                // Only damaged discs can earn trust.
                Ok(_) => return Ok(C2Trust::Untrusted),
                Err(DriveError::Unsupported) => return Ok(C2Trust::None),
                other => tolerate(other).map(drop)?,
            }
        }
        Ok(C2Trust::None)
    }

    /// Median distance between the requested sector and the one the Q data name.
    fn q_shift(&mut self) -> Result<i32, DriveError> {
        let want = Want { c2: false, q: true };
        let count = self.drive.max_block(want);
        let mut shifts = Vec::new();
        for _ in 0..Q_PLACES {
            let lba = self.place(count);
            let reading = tolerate(self.read(Lba(lba), count, want))?;
            let frames = reading.and_then(|reading| reading.q).unwrap_or_default();
            for (requested, frame) in (lba..).zip(frames) {
                match frame.content {
                    QContent::Position { lba: named, .. } if frame.crc_ok => {
                        shifts.push(named.0 - requested);
                    }
                    _ => {}
                }
            }
        }
        shifts.sort_unstable();
        Ok(shifts.get(shifts.len() / 2).copied().unwrap_or(0))
    }
}
