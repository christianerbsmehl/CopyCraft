use std::path::PathBuf;

use copycraft_core::TocError;
use copycraft_drive::ReadCommand;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{C2Spec, CacheSpec, Claims, Event, Fault, JitterSpec};

/// A disc and a drive. Usually read from a TOML file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimSpec {
    /// Decides every random choice.
    #[serde(default)]
    pub seed: u64,
    pub disc: DiscSpec,
    #[serde(default)]
    pub drive: DriveSpec,
    #[serde(default)]
    pub faults: Vec<Fault>,
    #[serde(default)]
    pub events: Vec<Event>,
}

#[derive(Debug, Error)]
pub enum SpecError {
    #[error("invalid simulation file: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("impossible disc: {0}")]
    Toc(#[from] TocError),
    #[error("cannot use {path}: {reason}")]
    Wav { path: PathBuf, reason: String },
    #[error("{0}")]
    Invalid(&'static str),
}

impl SimSpec {
    pub fn from_toml(text: &str) -> Result<Self, SpecError> {
        Ok(toml::from_str(text)?)
    }
}

/// What a stretch of the disc sounds like.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    /// Different everywhere. The easiest content to align.
    #[default]
    Noise,
    Silence,
    /// Smooth wave, `period` samples long.
    Tone {
        period: u32,
    },
    /// The same `period` random samples again and again.
    Pattern {
        period: u32,
    },
    /// 16 bit, stereo, 44.1 kHz. Silence after its end.
    Wav {
        path: PathBuf,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscSpec {
    #[serde(default)]
    pub mcn: Option<String>,
    pub tracks: Vec<TrackSpec>,
    /// Samples before sector 0 and after the lead-out begins.
    #[serde(default)]
    pub outside: Content,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TrackSpec {
    /// Length from index 1 to the pause of the next track.
    pub sectors: u32,
    /// Length of index 0. For track 1 the part after the standard pause.
    pub pregap: u32,
    /// Starts of index 2 and later, counted from index 1.
    pub indexes: Vec<u32>,
    pub data: bool,
    pub pre_emphasis: bool,
    pub copy_permitted: bool,
    pub isrc: Option<String>,
    pub content: Content,
    pub pregap_content: Content,
}

impl Default for TrackSpec {
    fn default() -> Self {
        Self {
            sectors: 750,
            pregap: 0,
            indexes: Vec::new(),
            data: false,
            pre_emphasis: false,
            copy_permitted: false,
            isrc: None,
            content: Content::Noise,
            pregap_content: Content::Silence,
        }
    }
}

/// What a drive does when asked for sectors outside the program area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Overread {
    #[default]
    Refuse,
    Silence,
    Data,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DriveSpec {
    pub vendor: String,
    pub model: String,
    pub firmware: String,
    /// Read offset in samples: corrected sample n is raw sample n + offset.
    pub offset: i32,
    pub overread_in: Overread,
    pub overread_out: Overread,
    /// Supported speeds, ascending.
    pub speeds: Vec<u16>,
    pub read_commands: Vec<ReadCommand>,
    /// Knows READ TOC format 2.
    pub full_toc: bool,
    /// Knows SET CD SPEED; otherwise only SET STREAMING.
    pub set_cd_speed: bool,
    /// Largest data phase in bytes.
    pub max_transfer: usize,
    pub seek_ms: u32,
    /// The Q data belong to the sector this far behind the requested one.
    pub q_shift: i32,
    /// Asked where the head is, the drive names a sector so far ahead.
    pub position_ahead: i32,
    pub cache: CacheSpec,
    pub c2: C2Spec,
    pub jitter: JitterSpec,
    pub claims: Claims,
}

impl Default for DriveSpec {
    fn default() -> Self {
        Self {
            vendor: "COPYCRFT".into(),
            model: "SIMULATED DRIVE".into(),
            firmware: "1.00".into(),
            offset: 0,
            overread_in: Overread::Refuse,
            overread_out: Overread::Refuse,
            speeds: vec![4, 8, 16, 24, 40],
            read_commands: vec![ReadCommand::ReadCd, ReadCommand::ReadCdMsf],
            full_toc: true,
            set_cd_speed: true,
            max_transfer: 64 * 1024,
            seek_ms: 90,
            q_shift: 0,
            position_ahead: 0,
            cache: CacheSpec::default(),
            c2: C2Spec::default(),
            jitter: JitterSpec::default(),
            claims: Claims::default(),
        }
    }
}
