use std::ops::Range;

use copycraft_core::Lba;
use copycraft_rip::{Pause, RipReport, TrackReport};
use serde::{Deserialize, Serialize};

/// Where the pause between two tracks goes when each track is a file of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gaps {
    /// To the end of the track before. Players then start every track at its music.
    #[default]
    Previous,
    /// To the start of the track it belongs to.
    Next,
    /// Into no file. What was in it is lost.
    Omit,
}

/// Start of index 0, if the pause is known and there is one.
pub(crate) fn pause_start(report: &RipReport, track: u8) -> Option<Lba> {
    let structure = report.structure.as_ref()?;
    let found = structure.tracks.iter().find(|t| t.number == track)?;
    match found.pause {
        Pause::Known { start, .. } if start < found.start => Some(start),
        _ => None,
    }
}

/// The track that ends where this one begins, if it was read as well.
pub(crate) fn before<'a>(report: &'a RipReport, track: &TrackReport) -> Option<&'a TrackReport> {
    let mut tracks = report.tracks.iter();
    tracks.find(|other| other.range.end == track.range.start)
}

/// The part of the disc that belongs into the file of a track.
pub fn cut(report: &RipReport, track: &TrackReport, gaps: Gaps) -> Range<Lba> {
    let mut range = track.range.clone();
    if gaps == Gaps::Previous {
        return range;
    }
    let next = report
        .tracks
        .iter()
        .find(|other| other.range.start == track.range.end);
    // Without the next track there would be no file for the pause.
    if let Some(start) = next.and_then(|next| pause_start(report, next.number)) {
        range.end = start.max(range.start);
    }
    if gaps == Gaps::Next {
        if let (Some(start), Some(before)) =
            (pause_start(report, track.number), before(report, track))
        {
            range.start = start.max(before.range.start);
        }
    }
    range
}
