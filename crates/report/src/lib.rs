//! What stays of a rip besides the audio: the log as text and JSON, and the CUE sheet. Always in
//! English, whatever language the surface speaks.

mod cue;
mod gaps;
mod json;
mod text;
mod time;

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use copycraft_core::Lba;
use copycraft_rip::RipReport;
use serde::{Deserialize, Serialize};

pub use cue::cue_sheet;
pub use gaps::{cut, Gaps};
pub use json::{json_log, LOG_SCHEMA};
pub use text::{explain, status_name, text_log};

/// What became of one track.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackFile {
    pub track: u8,
    /// `None`: there is no file, see `problem`.
    pub path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// What the file holds. Differs from the track if its pause went elsewhere.
    pub from: Lba,
    /// Exclusive.
    pub to: Lba,
    /// Of the audio in the file.
    pub crc32: Option<u32>,
}

/// Everything the log is made of.
#[derive(Clone, Copy)]
pub struct Rip<'a> {
    pub report: &'a RipReport,
    pub files: &'a [TrackFile],
    /// Where the CUE sheet goes, in the folder of the files or above it.
    pub folder: &'a Path,
    pub gaps: Gaps,
    pub created: SystemTime,
    /// How the files were encoded, for example the name of the encoder.
    pub encoding: &'a str,
}
