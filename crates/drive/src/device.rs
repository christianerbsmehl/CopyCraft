use std::{
    fmt,
    time::{Duration, Instant},
};

use copycraft_core::{Lba, Toc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{qchannel::QFrame, Sense};

/// Bytes of formatted Q data per sector.
pub const Q_BYTES: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DriveIdentity {
    pub vendor: String,
    pub model: String,
    pub firmware: String,
}

impl fmt::Display for DriveIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {}", self.vendor, self.model, self.firmware)
    }
}

/// Multiple of the playing speed (75 sectors per second).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Speed(pub u16);

impl Speed {
    /// Whatever the drive can do.
    pub const MAX: Speed = Speed(u16::MAX);

    /// Shortest time the disc needs to pass `sectors` at this speed.
    pub fn disc_time(self, sectors: u32) -> Duration {
        Duration::from_nanos(u64::from(sectors) * 1_000_000_000 / (75 * u64::from(self.0.max(1))))
    }
}

/// What to read besides the audio.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Want {
    pub c2: bool,
    pub q: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadResult {
    /// 2352 bytes per sector.
    pub audio: Vec<u8>,
    /// 294 bytes per sector, one bit per byte, the highest bit first.
    pub c2: Option<Vec<u8>>,
    pub q: Option<Vec<QFrame>>,
    pub duration: Duration,
}

/// What the drive says about itself. Only a hint: the profile measures (kernel-spec 4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportedFeatures {
    pub accurate_stream: bool,
    pub c2: bool,
    pub cd_text: bool,
    pub buffer_kib: u16,
    pub max_speed: Option<Speed>,
}

/// How audio is fetched. Chosen once and kept in the drive profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadCommand {
    #[default]
    ReadCd,
    ReadCdMsf,
    Read10,
    ReadCdDa,
}

#[derive(Clone, Debug, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveError {
    #[error("sector {lba} cannot be read")]
    Unreadable { lba: Lba },
    #[error("the drive does not support this")]
    Unsupported,
    #[error("the drive did not answer in time")]
    Timeout,
    #[error("the drive is not ready or has no disc")]
    NotReady,
    #[error("the disc was changed")]
    MediumChanged,
    #[error("the drive was disconnected")]
    Disconnected,
    #[error("access to the drive was denied")]
    Denied,
    #[error("the drive reported error {sense:?}")]
    Other { sense: Option<Sense> },
}

/// Everything the engine knows about a drive (kernel-spec 3.1). Addresses are raw.
pub trait Drive {
    fn identity(&mut self) -> Result<DriveIdentity, DriveError>;
    fn features(&mut self) -> Result<ReportedFeatures, DriveError>;
    fn toc(&mut self) -> Result<Toc, DriveError>;

    /// Reads up to [`Drive::max_block`] sectors. All or nothing.
    fn read(&mut self, lba: Lba, count: u32, want: Want) -> Result<ReadResult, DriveError>;
    /// Sectors per command for this selection.
    fn max_block(&self, want: Want) -> u32;
    /// Keeps the standard command unless it is unsupported at every place; then tries the others.
    fn select_read_command(&mut self, places: &[Lba]) -> Result<ReadCommand, DriveError>;

    /// Sets the speed and returns the one the drive then reports, or the request if it reports none.
    fn set_speed(&mut self, speed: Speed) -> Result<Speed, DriveError>;

    /// Codes as the drive returns them, unchecked.
    fn mcn(&mut self) -> Result<Option<String>, DriveError>;
    fn isrc(&mut self, track: u8) -> Result<Option<String>, DriveError>;
    /// Raw CD-Text packs.
    fn cd_text(&mut self) -> Result<Option<Vec<u8>>, DriveError>;
    /// Positions the head at `lba` and asks the drive where it is. Replacement for a Q channel that
    /// cannot be read with the audio. The answer carries no checksum of its own.
    fn position(&mut self, lba: Lba) -> Result<QFrame, DriveError>;

    fn lock(&mut self, locked: bool) -> Result<(), DriveError>;
    fn eject(&mut self) -> Result<(), DriveError>;
    fn ready(&mut self) -> Result<(), DriveError>;
}

/// Time as the engine sees it: the system clock or the virtual clock of the simulator.
pub trait Clock {
    /// Time since an arbitrary start.
    fn now(&self) -> Duration;
    fn sleep(&self, duration: Duration);
}

#[derive(Clone, Debug)]
pub struct SystemClock {
    start: Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}
