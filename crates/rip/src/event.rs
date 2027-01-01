use std::time::Duration;

use copycraft_core::Lba;
use copycraft_drive::{Clock, Speed};
use serde::{Deserialize, Serialize};

use crate::{ByteChange, GradeRange, Remedy, RipStatus, TrackStructure, TrackVerdict};

/// State of a rip (kernel-spec 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Prepare,
    Structure,
    FastPass,
    Verify,
    SecondPass,
    Refine,
    Verify2,
    Escalate,
    Repair,
    Finalize,
    Aborted,
    Failed,
}

/// Why a sector needs another look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Suspicion {
    ReadError,
    C2Reported,
    /// It could not be told how the data join the sector before.
    SeamAmbiguous,
    /// The parity data of a database expect something else.
    ParityContradicts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Warning {
    /// The cache size is unknown: without a database nothing can be better than uncertain.
    UnsafeDrive,
    /// The read offset is unknown; 0 was used.
    OffsetUnknown,
    /// The drive refused C2 although the profile expects it.
    C2Refused,
    /// The drive reported a disc change, but the same disc is still there.
    SameDiscAfterChange,
    /// The drive misses its place although the profile says otherwise. The rip started over and
    /// fits every block to its neighbour.
    AccurateStreamLost,
    /// Repetitions came faster than the disc turns. From now on so many other sectors are read
    /// before a repetition.
    CacheLargerThanMeasured { flush: u32 },
    /// The time for rereading the disc is over. So many sectors still needed readings.
    TimeLimitReached { limit_ms: u64, open: u32 },
    /// Somebody wanted the result without further rereading. So many sectors still needed readings.
    FinishedEarly { open: u32 },
    /// There is not enough audio to empty the cache: repetitions cannot be told from the cache.
    CacheLargerThanDisc,
    /// The Q channel does not tell where the pause before this track begins.
    PauseUnknown { track: u8 },
    /// Codes hide where the pause before this track begins. It has so many sectors, perhaps none.
    PauseHidden { track: u8, least: u32, most: u32 },
    /// The track has this index, but its start could not be found.
    IndexUnknown { track: u8, index: u8 },
    /// The search for pauses and codes was given up.
    StructureIncomplete,
    /// The drive misses its place so often that the audio behind this sector may be shifted by
    /// some samples.
    PlaceUncertain { sector: Lba },
    /// The database did not confirm the audio after a repair, so the repair was undone.
    RepairRejected,
    /// An interrupted rip went on. So many sectors had been read; the lost ones did not survive
    /// the interruption and are read again.
    Resumed { read: u32, lost: u32 },
    /// The state could not be saved. An interruption would cost what was read since the last time.
    NotSaved,
}

/// What is left to reread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reread {
    /// So many times the open places were read so far, this one included.
    pub round: u32,
    /// Damaged places that are not done.
    pub places: u32,
    /// Sectors in them that still need readings.
    pub sectors: u32,
}

/// Everything the engine decides or wants to show. All but `Progress` and `Restored` go into the
/// report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    StateChanged {
        state: State,
    },
    Progress {
        state: State,
        /// Sectors done and to do in this state.
        done: u32,
        total: u32,
        sector: Lba,
        speed: Speed,
        /// While damaged places are read again. `done` and `total` then mean one place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reread: Option<Reread>,
        /// Then also: rereading ends after so long at the latest. `None`: there is no limit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reread_left_ms: Option<u64>,
    },
    /// After an interruption: these sectors have so many readings already.
    Restored {
        from: Lba,
        to: Lba,
        readings: u32,
    },
    /// Pause, indexes and codes of one track.
    StructureFound {
        track: TrackStructure,
    },
    SpeedChanged {
        sector: Lba,
        requested: Speed,
        actual: Speed,
    },
    SectorSuspect {
        from: Lba,
        to: Lba,
        cause: Suspicion,
    },
    /// All open places are read once more.
    RereadRound {
        #[serde(flatten)]
        reread: Reread,
    },
    /// One pass over a window of suspicious sectors is done. The window is larger than the damage
    /// and begins somewhere else each time.
    WindowPass {
        from: Lba,
        to: Lba,
        /// First suspicious sector and the one after the last. Older reports do not have it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        damage: Option<(Lba, Lba)>,
        /// Starts with 1 in each window.
        pass: u32,
        speed: Speed,
        /// Sectors in the window that still need readings.
        open: u32,
    },
    /// The final decision on consecutive sectors.
    SectorResolved {
        #[serde(flatten)]
        grade: GradeRange,
    },
    VerifyResult {
        track: u8,
        verdict: TrackVerdict,
    },
    /// The next remedy for what is still wrong, and how many sectors it is about.
    Escalated {
        remedy: Remedy,
        sectors: u32,
    },
    /// A repair the database confirmed. The old values make it possible to take it back.
    RepairApplied {
        sector: Lba,
        source: String,
        /// Nothing was read here; the old values are silence.
        was_missing: bool,
        changes: Vec<ByteChange>,
    },
    Warning {
        warning: Warning,
    },
    Finished {
        status: RipStatus,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimedEvent {
    /// Since the start of the rip.
    pub at_ms: u64,
    #[serde(flatten)]
    pub event: Event,
}

/// Receives events while the rip runs. Must return quickly.
pub trait EventSink {
    fn event(&mut self, event: &TimedEvent);
}

/// Keeps every event, for tests and simple callers.
#[derive(Clone, Debug, Default)]
pub struct EventLog(pub Vec<TimedEvent>);

impl EventSink for EventLog {
    fn event(&mut self, event: &TimedEvent) {
        self.0.push(event.clone());
    }
}

impl<F: FnMut(&TimedEvent)> EventSink for F {
    fn event(&mut self, event: &TimedEvent) {
        self(event);
    }
}

/// Passes events on and keeps the ones that belong into the report.
pub(crate) struct Recorder<'a> {
    sink: &'a mut dyn EventSink,
    start: Duration,
    /// How long the rip ran before it was interrupted.
    before: Duration,
    last_progress: Option<Duration>,
    pub kept: Vec<TimedEvent>,
}

impl<'a> Recorder<'a> {
    pub fn new(sink: &'a mut dyn EventSink, clock: &dyn Clock) -> Self {
        Self {
            sink,
            start: clock.now(),
            before: Duration::ZERO,
            last_progress: None,
            kept: Vec::new(),
        }
    }

    /// Goes on after `before` with the events up to then.
    pub fn resume(mut self, before: Duration, kept: Vec<TimedEvent>) -> Self {
        self.before = before;
        self.kept = kept;
        self
    }

    /// Without the time between interruption and resumption.
    pub fn elapsed(&self, clock: &dyn Clock) -> Duration {
        self.before + clock.now().saturating_sub(self.start)
    }

    pub fn emit(&mut self, clock: &dyn Clock, event: Event) {
        let event = TimedEvent {
            at_ms: self.elapsed(clock).as_millis() as u64,
            event,
        };
        self.sink.event(&event);
        if !matches!(event.event, Event::Progress { .. }) {
            self.kept.push(event);
        }
    }

    /// Tells an event that is in the report already or does not belong there.
    pub fn show(&mut self, event: &TimedEvent) {
        self.sink.event(event);
    }

    /// Emits a progress event if the last one is older than `interval`.
    pub fn progress(
        &mut self,
        clock: &dyn Clock,
        interval: Duration,
        event: impl FnOnce() -> Event,
    ) {
        let now = clock.now();
        if self
            .last_progress
            .is_none_or(|last| now.saturating_sub(last) >= interval)
        {
            self.last_progress = Some(now);
            self.emit(clock, event());
        }
    }
}
