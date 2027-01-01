//! The seam to the hardware: the `Drive` and `ScsiTransport` traits and safe MMC command building.
//! Knows no operating system.

pub mod codes;
pub mod command;
mod device;
mod mmc;
mod probe;
mod profile;
pub mod qchannel;
mod sense;
mod transport;

pub use device::{
    Clock, Drive, DriveError, DriveIdentity, ReadCommand, ReadResult, ReportedFeatures, Speed,
    SystemClock, Want, Q_BYTES,
};
pub use mmc::{MmcDrive, Timeouts};
pub use probe::{probe, ProbeError};
pub use profile::{C2Evidence, C2Trust, DriveProfile};
pub use sense::Sense;
pub use transport::{Data, ScsiReply, ScsiTransport, Status, TransportError};
