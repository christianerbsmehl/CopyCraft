use std::{ops::Range, time::Duration};

use copycraft_core::{Lba, Toc, SECTOR_BYTES};
use serde::{Deserialize, Serialize};

/// Reads the current result of the rip.
pub trait AudioSource {
    /// Offset-corrected audio of one sector; silence where nothing was read.
    fn sector(&mut self, lba: Lba) -> [u8; SECTOR_BYTES];
}

pub struct VerifyRequest<'a> {
    pub toc: &'a Toc,
    pub tracks: &'a [u8],
    pub audio: &'a mut dyn AudioSource,
    /// The whole answer must be there after this time; otherwise the disc counts as unknown.
    pub time_limit: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum TrackVerdict {
    /// The checksum matches an entry that `count` rips support.
    Match { source: String, count: u32 },
    /// The database knows the disc, but with other data.
    Mismatch { source: String },
    /// No answer, or the disc is not known.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackCheck {
    pub track: u8,
    pub verdict: TrackVerdict,
    /// Sectors the checksum covers completely (kernel-spec 7.4).
    pub covered: Range<Lba>,
}

/// A sector that is not what the parity data expect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParityPlace {
    pub sector: Lba,
    /// CRC-32 of the expected content.
    pub crc32: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParityAnswer {
    /// Rips that support the entry.
    pub count: u32,
    pub places: Vec<ParityPlace>,
}

pub struct RepairRequest<'a> {
    pub audio: VerifyRequest<'a>,
    /// Sectors known to be doubtful. Known places need half the parity of unknown ones.
    pub doubtful: Vec<Lba>,
}

/// New content of one sector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Patch {
    pub sector: Lba,
    pub data: Box<[u8; SECTOR_BYTES]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepairOffer {
    pub source: String,
    pub count: u32,
    pub patches: Vec<Patch>,
}

/// An external database (kernel-spec 3). Implementations keep the time limit themselves and never
/// fail the rip: without an answer every track is unknown.
pub trait Verifier {
    /// Called as soon as the table of contents is known, so the question can run while the engine
    /// reads.
    fn begin(&mut self, _toc: &Toc) {}

    fn verify(&mut self, request: VerifyRequest<'_>) -> Vec<TrackCheck>;

    /// Where the parity data of the whole disc expect other audio. `None`: not available.
    fn locate(&mut self, _request: VerifyRequest<'_>) -> Option<ParityAnswer> {
        None
    }

    /// Audio that would satisfy the parity data. The engine tries it out and keeps it only if
    /// [`Self::verify`] then confirms every track it touches.
    fn repair(&mut self, _request: RepairRequest<'_>) -> Option<RepairOffer> {
        None
    }
}

/// No network or no database.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoVerifier;

impl Verifier for NoVerifier {
    fn verify(&mut self, _request: VerifyRequest<'_>) -> Vec<TrackCheck> {
        Vec::new()
    }
}
