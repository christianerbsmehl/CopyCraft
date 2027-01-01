//! Data types shared by every CopyCraft crate. Pure: no files, no network, no clock.

mod align;
mod confidence;
mod disc_id;
mod params;
mod rng;
mod sector;
mod toc;

pub use align::{align, Fit, Search, Stretch};
pub use confidence::{Confidence, Effort};
pub use disc_id::{cddb_id, musicbrainz_id};
pub use params::{EffortLimits, RipParams};
pub use rng::SplitMix64;
pub use sector::{
    Lba, Msf, MsfError, BYTES_PER_SAMPLE, C2_BYTES, SAMPLES_PER_SECTOR, SECTORS_PER_SECOND,
    SECTOR_BYTES,
};
pub use toc::{AudioExtent, Session, Toc, TocError, TocTrack, TrackKind};
