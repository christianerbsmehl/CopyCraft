//! Checksums and database protocols. Never opens a connection itself: callers hand in how to ask.

mod accuraterip;
mod ctdb;
mod databases;
mod layout;
mod lookup;
mod offset;
mod parity;
mod shift;
mod sums;

pub use accuraterip::AccurateRip;
pub use ctdb::Ctdb;
pub use databases::Databases;
pub use lookup::Ask;
pub use offset::{judge_offset, DiscEvidence, OffsetFinding};

/// What a database told about the place of the audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoundShift {
    /// The audio of the rip lies so many samples behind the audio of the database. Add it to the
    /// offset that was used and the result is an offset that fits this disc.
    pub samples: i32,
    /// Rips that support the entry.
    pub count: u32,
}
