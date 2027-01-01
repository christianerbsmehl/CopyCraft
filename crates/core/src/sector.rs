use std::{fmt, ops};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const SECTOR_BYTES: usize = 2352;
pub const SAMPLES_PER_SECTOR: usize = 588;
/// Left and right, 16 bit each, little endian.
pub const BYTES_PER_SAMPLE: usize = 4;
/// One C2 bit per byte of a sector.
pub const C2_BYTES: usize = SECTOR_BYTES / 8;
pub const SECTORS_PER_SECOND: i32 = 75;

/// Frames between MSF 00:00:00 and LBA 0.
const MSF_OFFSET: i32 = 150;
/// MSF addresses from 90:00:00 on lie before the program area.
const LEAD_IN_MSF_OFFSET: i32 = 450_150;
const FRAMES_PER_MINUTE: i32 = 60 * SECTORS_PER_SECOND;

/// Logical sector address. 0 is the start of track 1 with the standard pause; the lead-in is negative.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Lba(pub i32);

impl ops::Add<i32> for Lba {
    type Output = Lba;
    fn add(self, sectors: i32) -> Lba {
        Lba(self.0 + sectors)
    }
}

impl ops::Sub<i32> for Lba {
    type Output = Lba;
    fn sub(self, sectors: i32) -> Lba {
        Lba(self.0 - sectors)
    }
}

impl ops::Sub for Lba {
    type Output = i32;
    fn sub(self, other: Lba) -> i32 {
        self.0 - other.0
    }
}

impl fmt::Display for Lba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Absolute disc time: minutes, seconds, frames (75 per second).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Msf {
    minute: u8,
    second: u8,
    frame: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum MsfError {
    #[error("{0:02}:{1:02}:{2:02} is not a disc time")]
    InvalidTime(u8, u8, u8),
    #[error("sector {0} has no disc time")]
    OutOfRange(i32),
}

impl Msf {
    pub fn new(minute: u8, second: u8, frame: u8) -> Result<Self, MsfError> {
        if minute > 99 || second > 59 || frame > 74 {
            return Err(MsfError::InvalidTime(minute, second, frame));
        }
        Ok(Self {
            minute,
            second,
            frame,
        })
    }

    pub fn minute(self) -> u8 {
        self.minute
    }

    pub fn second(self) -> u8 {
        self.second
    }

    pub fn frame(self) -> u8 {
        self.frame
    }

    pub fn to_lba(self) -> Lba {
        let frames = i32::from(self.minute) * FRAMES_PER_MINUTE
            + i32::from(self.second) * SECTORS_PER_SECOND
            + i32::from(self.frame);
        let offset = if self.minute >= 90 {
            LEAD_IN_MSF_OFFSET
        } else {
            MSF_OFFSET
        };
        Lba(frames - offset)
    }
}

impl TryFrom<Lba> for Msf {
    type Error = MsfError;

    fn try_from(lba: Lba) -> Result<Self, MsfError> {
        let (frames, allowed) = if lba.0 < -MSF_OFFSET {
            (
                i64::from(lba.0) + i64::from(LEAD_IN_MSF_OFFSET),
                90 * FRAMES_PER_MINUTE..100 * FRAMES_PER_MINUTE,
            )
        } else {
            (
                i64::from(lba.0) + i64::from(MSF_OFFSET),
                0..90 * FRAMES_PER_MINUTE,
            )
        };
        let frames = i32::try_from(frames)
            .ok()
            .filter(|frames| allowed.contains(frames))
            .ok_or(MsfError::OutOfRange(lba.0))?;
        Ok(Self {
            minute: (frames / FRAMES_PER_MINUTE) as u8,
            second: (frames / SECTORS_PER_SECOND % 60) as u8,
            frame: (frames % SECTORS_PER_SECOND) as u8,
        })
    }
}

impl fmt::Display for Msf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}:{:02}", self.minute, self.second, self.frame)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn known_addresses() {
        let msf = |m, s, f| Msf::new(m, s, f).unwrap();
        assert_eq!(msf(0, 2, 0).to_lba(), Lba(0));
        assert_eq!(msf(0, 0, 0).to_lba(), Lba(-150));
        assert_eq!(msf(99, 59, 74).to_lba(), Lba(-151));
        assert_eq!(msf(90, 0, 0).to_lba(), Lba(-45150));
        assert_eq!(Msf::try_from(Lba(16)).unwrap().to_string(), "00:02:16");
    }

    #[test]
    fn invalid_times_are_refused() {
        assert!(Msf::new(0, 60, 0).is_err());
        assert!(Msf::new(0, 0, 75).is_err());
        assert!(Msf::new(100, 0, 0).is_err());
        assert!(Msf::try_from(Lba(-45151)).is_err());
        assert!(Msf::try_from(Lba(404_850)).is_err());
        assert!(Msf::try_from(Lba(i32::MAX)).is_err());
    }

    proptest! {
        #[test]
        fn lba_survives_the_round_trip(lba in -45_150i32..404_850) {
            prop_assert_eq!(Msf::try_from(Lba(lba)).unwrap().to_lba(), Lba(lba));
        }

        #[test]
        fn msf_survives_the_round_trip(m in 0u8..100, s in 0u8..60, f in 0u8..75) {
            let msf = Msf::new(m, s, f).unwrap();
            prop_assert_eq!(Msf::try_from(msf.to_lba()).unwrap(), msf);
        }
    }
}
