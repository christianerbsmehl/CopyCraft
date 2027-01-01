//! The ripping engine (docs/kernel-spec.md). Knows neither SCSI nor Windows.
//!
//! [`rip`] runs one job to its end on the calling thread; [`spawn`] does so in the background and
//! answers a cancel request in time even while a command hangs. [`resume`] goes on with a rip that
//! was interrupted.

mod engine;
mod escalate;
mod event;
mod freshness;
mod grade;
mod job;
mod passes;
mod reader;
mod readings;
mod report;
mod runner;
mod saved;
mod session;
mod storage;
mod structure;
mod verifier;
mod vote;
mod windows;

pub use engine::{resume, rip, RipOutcome, RipParts};
pub use escalate::{ByteChange, Remedy};
pub use event::{Event, EventLog, EventSink, Reread, State, Suspicion, TimedEvent, Warning};
pub use grade::{replay_grades, GradeRange, Note, Reason, TrackStatus};
pub use job::{Mode, RepairOrder, RipJob};
pub use report::{
    DisputedSector, Failure, ReadingReport, RipReport, RipStatus, TrackReport, REPORT_SCHEMA,
};
pub use runner::{spawn, CancelReply, OwnedParts, RipHandle};
pub use saved::{SavedError, SavedInfo, SavedRip};
pub use session::CancelToken;
pub use storage::{FileStorage, MemoryStorage, SectorStorage};
pub use structure::{DiscStructure, HiddenTrack, Method, Pause, TrackStructure};
pub use verifier::{
    AudioSource, NoVerifier, ParityAnswer, ParityPlace, Patch, RepairOffer, RepairRequest,
    TrackCheck, TrackVerdict, Verifier, VerifyRequest,
};
pub use vote::{vote, Ballot, Decision, Weights};
