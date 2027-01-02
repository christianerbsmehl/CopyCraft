use std::ops::Range;

use copycraft_core::{Effort, Lba, RipParams, Toc};
use copycraft_drive::{C2Evidence, DriveError, DriveProfile, Speed};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{DiscStructure, GradeRange, Mode, TimedEvent, TrackStatus, TrackVerdict};

/// Version of the JSON form of [`RipReport`].
pub const REPORT_SCHEMA: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "failure", rename_all = "snake_case")]
pub enum Failure {
    #[error("{error}")]
    Drive { error: DriveError },
    #[error("the drive did not answer several times in a row")]
    TooManyTimeouts,
    #[error("the drive cannot read this disc")]
    DiscUnreadable,
    #[error("another disc was inserted during the rip")]
    DiscChanged,
    #[error("temporary storage failed: {reason}")]
    Storage { reason: String },
    #[error("the drive misses its place in an unexpected way")]
    StreamLost,
    #[error("there is no audio track to read")]
    NoAudio,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RipStatus {
    /// The course was completed. The grades say what it was worth.
    Completed,
    Aborted,
    Failed(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TrackReport {
    pub number: u8,
    pub range: Range<Lba>,
    pub status: TrackStatus,
    pub verdict: TrackVerdict,
    /// The database knows the disc with other data: another pressing or a constant read error.
    pub contradicts_database: bool,
    /// Effort, not trust: planned readings by actual ones, in tenths of a percent.
    pub quality: u32,
    /// Sectors at the edge of the disc that the database cannot vouch for.
    pub uncovered_sectors: u32,
    /// CRC-32 of the result.
    pub crc32: u32,
    /// Largest distance of a sample from silence, 0 to 32768.
    pub peak: u16,
    /// CRC-32 of what the first and the second pass read, each on its own. Known as test and copy.
    pub pass_crcs: [Option<u32>; 2],
    /// Samples beyond the readable edge of the disc, filled with silence.
    pub padded_samples: u32,
}

/// One reading of a disputed sector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReadingReport {
    /// Pass of the rip, 1 being the first.
    pub pass: u32,
    /// Readings with the same number are equal.
    pub variant: u16,
    pub speed: Speed,
    /// Bytes that C2 reported.
    pub marked_bytes: u32,
}

/// A sector whose readings differed or were reported by C2.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DisputedSector {
    pub sector: Lba,
    /// Smallest lead of any bit in tenths of a reading.
    pub margin: u32,
    pub readings: Vec<ReadingReport>,
}

/// Everything known about a rip, also after an abort. Serialises to the JSON log.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RipReport {
    pub schema: u32,
    pub status: RipStatus,
    pub profile: DriveProfile,
    pub params: RipParams,
    pub mode: Mode,
    pub effort: Effort,
    pub seed: u64,
    pub toc: Option<Toc>,
    /// `None` if nobody looked or the search was given up.
    pub structure: Option<DiscStructure>,
    pub tracks: Vec<TrackReport>,
    /// CRC-32 of all audio tracks one after the other. `None` if some were left out.
    pub disc_crc32: Option<u32>,
    pub grades: Vec<GradeRange>,
    pub disputed: Vec<DisputedSector>,
    /// How well C2 matched the errors of this rip. For [`DriveProfile::learn_c2`].
    pub c2_evidence: C2Evidence,
    /// Readings of single sectors.
    pub readings: u64,
    pub duration_ms: u64,
    pub events: Vec<TimedEvent>,
}
