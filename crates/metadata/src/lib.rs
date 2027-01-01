//! Metadata sources, tags and the naming scheme. So far MusicBrainz and the Cover Art Archive.

mod album;
pub mod coverart;
mod musicbrainz;
mod naming;
mod tags;
mod text;

pub use album::{Album, AlbumTrack};
pub use musicbrainz::{parse, url, HOST, MAX_BYTES};
pub use naming::{placeholders, Naming, SchemeError};
pub use tags::tags;

use serde::{Deserialize, Serialize};

/// Names a source offers for a disc.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Suggestions {
    /// The source knows exactly this disc. Otherwise only the lengths of the tracks are alike.
    pub exact: bool,
    /// The most likely first.
    pub releases: Vec<Release>,
}

/// One edition of an album. The same music often came out several times (R-M3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Release {
    pub id: String,
    pub title: String,
    pub artists: Vec<Artist>,
    /// `2004`, `2004-05` or `2004-05-17`.
    pub date: Option<String>,
    /// ISO 3166-1, and `XW` for the world and `XE` for Europe.
    pub country: Option<String>,
    pub labels: Vec<Label>,
    pub barcode: Option<String>,
    /// Tells editions apart that are alike otherwise.
    pub remark: Option<String>,
    /// Which disc of how many this one is.
    pub medium: u32,
    pub media: u32,
    pub medium_title: Option<String>,
    pub tracks: Vec<TrackNames>,
}

/// Several artists make a credit: `Alice feat. Bob`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artist {
    pub name: String,
    /// What stands between this one and the next.
    pub join: String,
}

pub fn credit(artists: &[Artist]) -> String {
    let parts = artists.iter().flat_map(|a| [&*a.name, &*a.join]);
    parts.collect::<String>().trim().to_owned()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Label {
    pub name: Option<String>,
    pub catalog_number: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackNames {
    pub number: u8,
    pub title: String,
    pub artists: Vec<Artist>,
}
