use std::io;

use copycraft_drive::ScsiTransport;
use copycraft_session::Hardware;

/// The drives of this computer.
pub struct Computer;

#[cfg(windows)]
impl Hardware for Computer {
    fn letters(&self) -> Vec<char> {
        copycraft_scsi_win::drive_letters()
    }

    fn open(&self, letter: char) -> io::Result<Box<dyn ScsiTransport>> {
        Ok(Box::new(copycraft_scsi_win::WinDrive::open(letter)?))
    }
}

/// Only simulated drives there.
#[cfg(not(windows))]
impl Hardware for Computer {
    fn letters(&self) -> Vec<char> {
        Vec::new()
    }

    fn open(&self, _: char) -> io::Result<Box<dyn ScsiTransport>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
