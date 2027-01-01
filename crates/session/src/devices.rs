//! Finds and opens drives, real or simulated.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use copycraft_core::{RipParams, Toc};
use copycraft_drive::{
    Clock, Drive, DriveError, DriveIdentity, MmcDrive, ScsiTransport, SystemClock, Timeouts,
};
use copycraft_drive_sim::SimDrive;
use thiserror::Error;

/// The drives of the computer. Replaced in tests: they must not touch a real one.
pub trait Hardware {
    fn letters(&self) -> Vec<char>;
    fn open(&self, letter: char) -> io::Result<Box<dyn ScsiTransport>>;
}

pub type AnyDrive = MmcDrive<Box<dyn ScsiTransport>>;

#[derive(Debug, Error)]
pub enum OpenError {
    #[error("{0}: is no CD drive")]
    NoDrive(char),
    #[error("cannot open drive {letter}: {source}{}", help(source))]
    Refused { letter: char, source: io::Error },
    #[error("cannot read {}: {source}", path.display())]
    Unreadable { path: PathBuf, source: io::Error },
    #[error("{}: {reason}", path.display())]
    NoSimulation { path: PathBuf, reason: String },
}

fn help(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::PermissionDenied => {
            ". Close programs that use the drive. In a remote session Windows may keep it to \
             itself; then log on at the computer"
        }
        _ => "",
    }
}

pub fn open_letter(
    letter: char,
    hardware: &dyn Hardware,
) -> Result<(AnyDrive, Box<dyn Clock>), OpenError> {
    if !hardware.letters().contains(&letter) {
        return Err(OpenError::NoDrive(letter));
    }
    let transport = hardware
        .open(letter)
        .map_err(|source| OpenError::Refused { letter, source })?;
    let clock = Box::new(SystemClock::default());
    Ok((MmcDrive::new(transport, timeouts()), clock))
}

/// A drive and a disc that exist only in a TOML file. Its clock runs as fast as the computer can.
pub fn open_simulation(path: &Path) -> Result<(AnyDrive, Box<dyn Clock>), OpenError> {
    let text = fs::read_to_string(path).map_err(|source| OpenError::Unreadable {
        path: path.to_owned(),
        source,
    })?;
    let sim = SimDrive::from_toml(&text).map_err(|error| OpenError::NoSimulation {
        path: path.to_owned(),
        reason: error.to_string(),
    })?;
    let clock = Box::new(sim.clock());
    Ok((MmcDrive::new(Box::new(sim), timeouts()), clock))
}

fn timeouts() -> Timeouts {
    Timeouts::from(&RipParams::default())
}

/// A drive and the disc in it.
pub struct Found {
    pub identity: DriveIdentity,
    /// Or why there is none.
    pub disc: Result<Toc, DriveError>,
}

pub fn look(drive: &mut AnyDrive) -> Result<Found, DriveError> {
    let identity = drive.identity()?;
    // The first question after a new disc is answered with the news of the disc.
    let ready = match drive.ready() {
        Err(DriveError::MediumChanged) => drive.ready(),
        other => other,
    };
    let disc = ready.and_then(|()| drive.toc());
    Ok(Found { identity, disc })
}
