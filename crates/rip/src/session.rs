//! Everything between the engine and the drive that is about control: cancelling, time limits,
//! waiting and noticing that somebody changed the disc.

use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    time::Duration,
};

use copycraft_core::{Lba, RipParams, Toc, SECTOR_BYTES};
use copycraft_drive::{
    qchannel::QFrame, C2Trust, Clock, Drive, DriveError, DriveProfile, ReadResult, Speed, Want,
};
use serde::{Deserialize, Serialize};

use crate::{
    event::{Event, Recorder, Reread, State, Warning},
    freshness::{Epoch, Freshness},
    Failure,
};

const READY_POLL: Duration = Duration::from_millis(500);
/// Sectors kept to recognise the disc, and the least distance between them.
const ANCHORS: usize = 3;
const ANCHOR_DISTANCE: i32 = 100;
const ANCHOR_TRIES: u32 = 3;

/// Asks a running rip to stop, or to finish early with what it has. Clones belong together.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicU8>);

const FINISH: u8 = 1;
const CANCEL: u8 = 2;

impl CancelToken {
    pub fn cancel(&self) {
        self.0.fetch_max(CANCEL, Ordering::AcqRel);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) >= CANCEL
    }

    /// Ends all rereading. The passes over the whole disc are not cut short, a last repair is still
    /// tried, and the result counts like any other. It can still be cancelled afterwards.
    pub fn finish(&self) {
        self.0.fetch_max(FINISH, Ordering::AcqRel);
    }

    pub fn is_finishing(&self) -> bool {
        self.0.load(Ordering::Acquire) >= FINISH
    }
}

/// Why the engine leaves its normal course.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    Cancelled,
    Failed(Failure),
    /// The drive does not have the accurate stream its profile promises.
    StreamLost,
}

impl From<DriveError> for Stop {
    fn from(error: DriveError) -> Self {
        Self::Failed(Failure::Drive { error })
    }
}

impl From<std::io::Error> for Stop {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(Failure::Storage {
            reason: error.to_string(),
        })
    }
}

/// Why one read command brought no data.
pub(crate) enum ReadFailure {
    /// Nothing wrong with the drive: these sectors just cannot be read now.
    Unreadable,
    Stop(Stop),
}

impl<T: Into<Stop>> From<T> for ReadFailure {
    fn from(stop: T) -> Self {
        Self::Stop(stop.into())
    }
}

/// The answer to one read command.
pub(crate) struct Block {
    pub audio: Vec<u8>,
    pub c2: Option<Vec<u8>>,
    pub q: Option<Vec<QFrame>>,
    /// For each sector the command that fetched it from the disc.
    pub epochs: Vec<Epoch>,
}

/// A raw sector that tells this disc from another one.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Anchor {
    lba: Lba,
    audio: Vec<u8>,
}

pub(crate) struct Session<'a> {
    pub drive: &'a mut dyn Drive,
    pub clock: &'a dyn Clock,
    pub recorder: Recorder<'a>,
    pub params: &'a RipParams,
    pub state: State,
    pub speed: Speed,
    /// What is left to reread, for the display.
    pub reread: Option<Reread>,
    /// When all rereading of this disc has to end. Unknown before it starts.
    pub reread_end: Option<Duration>,
    /// Ask for C2 pointers with the audio.
    pub use_c2: bool,
    pub freshness: Freshness,
    /// Readings that were too fast to come from the disc.
    strikes: u32,
    cancel: &'a CancelToken,
    toc: Option<Toc>,
    pub anchors: Vec<Anchor>,
    timeouts_in_a_row: u32,
    /// Where to look for anything readable. Empty once something was read or the search is over.
    untested: Vec<Lba>,
    /// For places that do not read at full speed.
    slowest: Speed,
}

impl<'a> Session<'a> {
    pub fn new(
        drive: &'a mut dyn Drive,
        clock: &'a dyn Clock,
        recorder: Recorder<'a>,
        params: &'a RipParams,
        cancel: &'a CancelToken,
        profile: &DriveProfile,
    ) -> Self {
        let flush = params.cache_flush(profile.cache_sectors);
        Self {
            drive,
            clock,
            recorder,
            params,
            state: State::Prepare,
            speed: Speed::MAX,
            reread: None,
            reread_end: None,
            use_c2: profile.c2 != C2Trust::None,
            freshness: Freshness::new(
                flush,
                params.cache_flush(None),
                params.cache_hit_time_percent,
            ),
            strikes: 0,
            cancel,
            toc: None,
            anchors: Vec::new(),
            timeouts_in_a_row: 0,
            untested: Vec::new(),
            slowest: Speed::MAX,
        }
    }

    /// Nothing was read from this disc yet. If the first reading fails, these places decide whether
    /// the drive can read the disc at all.
    pub fn doubt_disc(&mut self, places: Vec<Lba>, slowest: Speed) {
        self.untested = places;
        self.slowest = slowest;
    }

    pub fn emit(&mut self, event: Event) {
        self.recorder.emit(self.clock, event);
    }

    pub fn warn(&mut self, warning: Warning) {
        self.emit(Event::Warning { warning });
    }

    pub fn enter(&mut self, state: State) {
        self.reread = None;
        self.state = state;
        self.emit(Event::StateChanged { state });
    }

    pub fn progress(&mut self, done: u32, total: u32, sector: Lba) {
        let interval = Duration::from_millis(self.params.progress_interval_ms);
        let (state, speed, reread) = (self.state, self.speed, self.reread);
        let end = self.reread_end.filter(|_| reread.is_some());
        let reread_left_ms = end.map(|end| end.saturating_sub(self.clock.now()).as_millis() as u64);
        self.recorder
            .progress(self.clock, interval, || Event::Progress {
                state,
                done,
                total,
                sector,
                speed,
                reread,
                reread_left_ms,
            });
    }

    /// Whether somebody wants the result now instead of a better one later.
    pub fn is_finishing(&self) -> bool {
        self.cancel.is_finishing()
    }

    pub fn check_cancel(&self) -> Result<(), Stop> {
        if self.cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        Ok(())
    }

    /// Waits until the drive is ready, as long as the parameters allow.
    pub fn wait_ready(&mut self) -> Result<(), Stop> {
        let start = self.clock.now();
        let limit = Duration::from_millis(self.params.ready_wait_ms);
        loop {
            self.check_cancel()?;
            match self.drive.ready() {
                Ok(()) => return Ok(()),
                // Usual after inserting a disc; before the first reading there is nothing to mix up.
                Err(DriveError::MediumChanged) if self.toc.is_none() => {}
                Err(DriveError::NotReady | DriveError::Timeout)
                    if self.clock.now().saturating_sub(start) < limit =>
                {
                    self.clock.sleep(READY_POLL);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    pub fn read_toc(&mut self) -> Result<Toc, Stop> {
        self.check_cancel()?;
        let toc = self.drive.toc()?;
        self.toc = Some(toc.clone());
        Ok(toc)
    }

    /// Changes the speed and logs it with the place where that happens.
    pub fn set_speed(&mut self, requested: Speed, sector: Lba) -> Result<(), Stop> {
        self.check_cancel()?;
        match self.drive.set_speed(requested) {
            Ok(actual) => {
                if actual != self.speed {
                    self.emit(Event::SpeedChanged {
                        sector,
                        requested,
                        actual,
                    });
                }
                self.speed = actual;
                Ok(())
            }
            // The drive decides on its own speed. That costs time, not correctness.
            Err(DriveError::Unsupported | DriveError::Other { .. }) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Audio, with C2 where the drive has it, and where it came from.
    pub fn read(&mut self, lba: Lba, count: u32) -> Result<Block, ReadFailure> {
        loop {
            let want = self.want();
            match self.read_with(lba, count, want) {
                // The drive has just refused C2.
                Err(ReadFailure::Unreadable) if want != self.want() => {}
                other => return other,
            }
        }
    }

    pub fn read_with(&mut self, lba: Lba, count: u32, want: Want) -> Result<Block, ReadFailure> {
        loop {
            self.check_cancel()?;
            let start = self.clock.now();
            let answer = self.drive.read(lba, count, want);
            let range = lba.0..lba.0 + count as i32;
            let success = answer.is_ok();
            let end = self.clock.now();
            let delivery = self.freshness.note(range, success, start, end);
            match answer {
                Ok(result) => {
                    self.timeouts_in_a_row = 0;
                    self.untested.clear();
                    self.keep_anchor(lba, &result);
                    if delivery.too_fast {
                        self.strike();
                    }
                    return Ok(Block {
                        audio: result.audio,
                        c2: result.c2,
                        q: result.q,
                        epochs: delivery.epochs,
                    });
                }
                Err(DriveError::Unsupported) if want.c2 => {
                    self.use_c2 = false;
                    self.warn(Warning::C2Refused);
                    return Err(ReadFailure::Unreadable);
                }
                Err(
                    DriveError::Unreadable { .. }
                    | DriveError::Unsupported
                    | DriveError::Other { .. },
                ) => {
                    self.timeouts_in_a_row = 0;
                    self.find_anything_readable()?;
                    return Err(ReadFailure::Unreadable);
                }
                Err(DriveError::Timeout) => {
                    self.after_timeout()?;
                    return Err(ReadFailure::Unreadable);
                }
                Err(DriveError::MediumChanged | DriveError::NotReady) => {
                    self.make_sure_of_the_disc()?;
                }
                Err(error @ (DriveError::Disconnected | DriveError::Denied)) => {
                    return Err(error.into());
                }
            }
        }
    }

    /// A disc that the drive cannot read at all would keep every later step busy for a long time
    /// (kernel-spec 6.3). One good sector is enough to go on, and then nobody asks again.
    fn find_anything_readable(&mut self) -> Result<(), Stop> {
        let places = std::mem::take(&mut self.untested);
        if places.is_empty() {
            return Ok(());
        }
        let start = self.clock.now();
        let limit = Duration::from_millis(self.params.unreadable_ms);
        let mut found = false;
        for (tried, &place) in places.iter().enumerate() {
            let enough = tried >= self.params.unreadable_min_places as usize;
            if enough && self.clock.now().saturating_sub(start) >= limit {
                break;
            }
            if tried == 1 && self.slowest != Speed::MAX {
                self.set_speed(self.slowest, place)?;
            }
            match self.read_with(place, 1, Want::default()) {
                Ok(_) => {
                    found = true;
                    break;
                }
                Err(ReadFailure::Unreadable) => {}
                Err(ReadFailure::Stop(stop)) => return Err(stop),
            }
        }
        if !found {
            return Err(Stop::Failed(Failure::DiscUnreadable));
        }
        if self.slowest != Speed::MAX {
            self.set_speed(Speed::MAX, places[0])?;
        }
        Ok(())
    }

    /// How often data came faster than the disc turns, although the cache should have been empty.
    pub fn strikes(&self) -> u32 {
        self.strikes
    }

    /// The cache seems to be larger than measured.
    fn strike(&mut self) {
        self.strikes += 1;
        if self
            .strikes
            .is_multiple_of(self.params.cache_guard_strikes.max(1))
        {
            let flush = (2 * self.freshness.flush).min(self.freshness.most);
            if flush > self.freshness.flush {
                self.freshness.flush = flush;
                self.warn(Warning::CacheLargerThanMeasured { flush });
            }
        }
    }

    pub fn want(&self) -> Want {
        Want {
            c2: self.use_c2,
            q: false,
        }
    }

    /// A question that is not about audio. `None`: the drive has no answer.
    pub fn ask<T>(
        &mut self,
        question: impl Fn(&mut dyn Drive) -> Result<T, DriveError>,
    ) -> Result<Option<T>, Stop> {
        self.check_cancel()?;
        match question(self.drive) {
            Ok(answer) => {
                self.timeouts_in_a_row = 0;
                Ok(Some(answer))
            }
            Err(DriveError::MediumChanged | DriveError::NotReady) => {
                self.make_sure_of_the_disc()?;
                Ok(None)
            }
            Err(DriveError::Timeout) => {
                self.after_timeout()?;
                Ok(None)
            }
            Err(error @ (DriveError::Disconnected | DriveError::Denied)) => Err(error.into()),
            Err(_) => Ok(None),
        }
    }

    /// A new task begins; what went wrong in the last one does not count against it.
    pub fn forget_timeouts(&mut self) {
        self.timeouts_in_a_row = 0;
    }

    fn after_timeout(&mut self) -> Result<(), Stop> {
        self.timeouts_in_a_row += 1;
        if self.timeouts_in_a_row >= self.params.timeouts_before_abort {
            return Err(Stop::Failed(Failure::TooManyTimeouts));
        }
        if self.timeouts_in_a_row == self.params.timeouts_before_ready_check {
            match self.drive.ready() {
                Ok(()) => {}
                Err(DriveError::NotReady | DriveError::MediumChanged) => {
                    self.make_sure_of_the_disc()?;
                }
                Err(DriveError::Timeout) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn keep_anchor(&mut self, lba: Lba, result: &ReadResult) {
        let far_enough = self
            .anchors
            .last()
            .is_none_or(|last| lba - last.lba >= ANCHOR_DISTANCE);
        if self.anchors.len() >= ANCHORS || !far_enough {
            return;
        }
        let suspicious = |c2: &Vec<u8>| c2.iter().any(|&byte| byte != 0);
        let audio = &result.audio[..SECTOR_BYTES];
        if result.c2.as_ref().is_some_and(suspicious) || audio.iter().all(|&b| b == audio[0]) {
            return;
        }
        self.anchors.push(Anchor {
            lba,
            audio: audio.to_vec(),
        });
    }

    /// Never mixes two discs: goes on only if the table of contents and the stored sectors are the
    /// same as before (kernel-spec 6.3).
    fn make_sure_of_the_disc(&mut self) -> Result<(), Stop> {
        let changed = Stop::Failed(Failure::DiscChanged);
        let start = self.clock.now();
        let limit = Duration::from_millis(self.params.ready_wait_ms);
        let toc = loop {
            self.check_cancel()?;
            let waited = self.clock.now().saturating_sub(start);
            match self.drive.toc() {
                Ok(toc) => break toc,
                Err(DriveError::MediumChanged) => {}
                Err(DriveError::NotReady | DriveError::Timeout) if waited < limit => {
                    self.clock.sleep(READY_POLL);
                }
                Err(DriveError::NotReady) => return Err(DriveError::NotReady.into()),
                Err(error) => return Err(error.into()),
            }
        };
        if self.toc.as_ref() != Some(&toc) {
            return Err(changed);
        }
        for index in 0..self.anchors.len() {
            if !self.finds_anchor(index)? {
                return Err(changed);
            }
        }
        self.warn(Warning::SameDiscAfterChange);
        Ok(())
    }

    /// After an interruption: whether this is the disc with these sectors. One of them is proof
    /// enough, the others may be unreadable by now.
    pub fn recognise(&mut self, anchors: Vec<Anchor>) -> Result<(), Stop> {
        self.anchors = anchors;
        for index in 0..self.anchors.len() {
            if self.finds_anchor(index)? {
                return Ok(());
            }
        }
        if self.anchors.is_empty() {
            return Ok(());
        }
        Err(Stop::Failed(Failure::DiscChanged))
    }

    /// Looks for the stored sector around its place, because drives without accurate stream may
    /// miss it by some samples.
    fn finds_anchor(&mut self, index: usize) -> Result<bool, Stop> {
        let anchor = &self.anchors[index];
        let first = Lba((anchor.lba.0 - 1).max(0));
        for _ in 0..ANCHOR_TRIES {
            self.check_cancel()?;
            let start = self.clock.now();
            let answer = self.drive.read(first, 3, Want::default());
            let range = first.0..first.0 + 3;
            self.freshness
                .note(range, answer.is_ok(), start, self.clock.now());
            match answer {
                Ok(result) => {
                    let found = result
                        .audio
                        .windows(SECTOR_BYTES)
                        .step_by(4)
                        .any(|window| window == anchor.audio);
                    if found {
                        return Ok(true);
                    }
                }
                Err(DriveError::Unreadable { .. } | DriveError::Timeout) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(false)
    }
}
