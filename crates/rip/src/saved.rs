//! What a rip needs to go on after an interruption (kernel-spec 7.5). The first readings of all
//! sectors are not in here, only their checksums: they stay in the storage.
//!
//! Layout, all numbers little-endian: magic, version, length and JSON of [`SavedInfo`], length and
//! JSON of [`Course`], the readings, CRC-32 of everything before.

use std::{
    io::{self, Read},
    ops::Range,
};

use copycraft_core::{Effort, Toc};
use copycraft_drive::{DriveIdentity, Speed};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use thiserror::Error;

use crate::{session::Anchor, DiscStructure, RipJob, TimedEvent, TrackVerdict};

const MAGIC: &[u8; 8] = b"CCRESUME";
/// Other versions cannot be read.
const VERSION: u32 = 1;
/// More than any description needs. Keeps a damaged length from asking for all memory.
const MOST_INFO: u32 = 1 << 20;

#[derive(Debug, Error)]
pub enum SavedError {
    #[error("the saved rip cannot be read: {0}")]
    Io(#[from] io::Error),
    #[error("the saved rip was written by another version of CopyCraft")]
    OtherVersion,
    #[error("the saved rip is damaged")]
    Damaged,
}

/// What a saved rip is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedInfo {
    pub toc: Toc,
    pub tracks: Vec<u8>,
    pub drive: DriveIdentity,
    pub effort: Effort,
    /// Sectors to read, and how many of them have been read or confirmed.
    pub sectors: u32,
    pub read: u32,
    pub confirmed: u32,
}

/// Where the rip was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    First,
    Second,
    Reread,
    /// Only the files were missing.
    Done,
}

/// Failed attempts at a raw sector by speed.
pub(crate) type BadSector = (i32, Vec<(Speed, u32)>);

/// Everything but the readings.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Course {
    pub job: RipJob,
    pub stage: Stage,
    pub structure: Option<DiscStructure>,
    /// Verdict and covered sectors by track.
    pub verdicts: Vec<(u8, TrackVerdict, Range<i32>)>,
    pub accurate: bool,
    pub bad: Vec<BadSector>,
    /// Milliseconds spent on damaged places.
    pub spent: Vec<(Range<i32>, u64)>,
    pub reread_left_ms: Option<u64>,
    pub time_is_up: bool,
    pub flush: u32,
    pub anchors: Vec<Anchor>,
    pub elapsed_ms: u64,
    pub events: Vec<TimedEvent>,
}

/// A rip that was interrupted. See [`crate::resume`].
#[derive(Debug)]
pub struct SavedRip {
    pub info: SavedInfo,
    pub(crate) course: Course,
    /// See `Readings::encode`.
    pub(crate) readings: Vec<u8>,
}

impl SavedInfo {
    /// Reads only the beginning, so it is quick and does not notice damage further behind.
    pub fn read(source: &mut dyn Read) -> Result<Self, SavedError> {
        let mut head = [0; 16];
        source.read_exact(&mut head)?;
        let length = check_head(&head)?;
        let mut text = vec![0; length as usize];
        source.read_exact(&mut text)?;
        from_json(&text)
    }
}

fn check_head(head: &[u8]) -> Result<u32, SavedError> {
    let mut head = Bytes(head);
    if head.take(8)? != MAGIC {
        return Err(SavedError::Damaged);
    }
    if head.u32()? != VERSION {
        return Err(SavedError::OtherVersion);
    }
    let length = head.u32()?;
    if length > MOST_INFO {
        return Err(SavedError::Damaged);
    }
    Ok(length)
}

fn from_json<T: DeserializeOwned>(text: &[u8]) -> Result<T, SavedError> {
    serde_json::from_slice(text).map_err(|_| SavedError::Damaged)
}

impl SavedRip {
    /// What it was asked to do.
    pub fn job(&self) -> &RipJob {
        &self.course.job
    }

    pub fn read(source: &mut dyn Read) -> Result<Self, SavedError> {
        let mut all = Vec::new();
        source.read_to_end(&mut all)?;
        let info = check_head(all.get(..16).ok_or(SavedError::Damaged)?)?;
        let end = all.len() - 4;
        let sum = Bytes(&all[end..]).u32()?;
        if crc32fast::hash(&all[..end]) != sum {
            return Err(SavedError::Damaged);
        }
        let mut rest = Bytes(&all[16..end]);
        let info = from_json(rest.take(info as usize)?)?;
        let length = rest.u32()? as usize;
        let course = from_json(rest.take(length)?)?;
        let readings = rest.0.len();
        all.truncate(end);
        all.drain(..end - readings);
        Ok(Self {
            info,
            course,
            readings: all,
        })
    }
}

/// The file with room for the readings, which `add` appends.
pub(crate) fn write(
    info: &SavedInfo,
    course: &Course,
    add: impl FnOnce(&mut Vec<u8>),
) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    all.extend(MAGIC);
    all.extend(VERSION.to_le_bytes());
    for text in [serde_json::to_vec(info)?, serde_json::to_vec(course)?] {
        all.extend((text.len() as u32).to_le_bytes());
        all.extend(text);
    }
    add(&mut all);
    let sum = crc32fast::hash(&all);
    all.extend(sum.to_le_bytes());
    Ok(all)
}

/// Takes numbers and pieces from the front.
pub(crate) struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn take(&mut self, count: usize) -> Result<&'a [u8], SavedError> {
        let (piece, rest) = self.0.split_at_checked(count).ok_or(SavedError::Damaged)?;
        self.0 = rest;
        Ok(piece)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], SavedError> {
        let piece = self.take(N)?;
        piece.try_into().map_err(|_| SavedError::Damaged)
    }

    pub fn u8(&mut self) -> Result<u8, SavedError> {
        Ok(self.array::<1>()?[0])
    }

    pub fn u16(&mut self) -> Result<u16, SavedError> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Result<u32, SavedError> {
        self.array().map(u32::from_le_bytes)
    }
}
