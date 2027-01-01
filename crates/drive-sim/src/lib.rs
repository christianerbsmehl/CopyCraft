//! A simulated drive that answers the same SCSI commands as a real one, on a virtual clock.
//!
//! Everything it does follows from its [`SimSpec`], including the seed: equal specifications and
//! equal commands give equal answers.

mod clock;
mod device;
mod disc;
mod faults;
mod spec;

pub use clock::SimClock;
pub use device::{Delivery, SimDrive};
pub use disc::{Disc, SECTORS_BEYOND_LEAD_OUT};
pub use faults::{
    C2Spec, CacheSpec, Claims, Event, EventKind, Fault, FaultKind, JitterSpec, Replacement, Stroke,
};
pub use spec::{Content, DiscSpec, DriveSpec, Overread, SimSpec, SpecError, TrackSpec};
