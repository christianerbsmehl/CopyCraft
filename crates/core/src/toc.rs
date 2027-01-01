use std::ops::Range;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::Lba;

/// Lead-out of the first session, lead-in and pause of the second: the gap between the last audio
/// track and the data track of an Enhanced CD.
const SESSION_GAP: i32 = 11_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Audio,
    Data,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TocTrack {
    pub number: u8,
    pub session: u8,
    pub start: Lba,
    pub kind: TrackKind,
    pub pre_emphasis: bool,
    pub copy_permitted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub number: u8,
    pub lead_out: Lba,
}

/// A contiguous run of audio tracks within one session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioExtent {
    pub first_track: u8,
    pub last_track: u8,
    /// First sector that can be read as audio. 0 for track 1, so a hidden track is included.
    pub start: Lba,
    pub end: Lba,
    /// The extent begins where the lead-in ends.
    pub after_lead_in: bool,
    /// The extent ends where the lead-out of its session begins.
    pub before_lead_out: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum TocError {
    #[error("the table of contents has no tracks")]
    Empty,
    #[error("track {0} is out of order")]
    TrackOrder(u8),
    #[error("track {0} starts at an impossible sector")]
    TrackStart(u8),
    #[error("session {0} is missing, out of order or ends before its last track")]
    Session(u8),
}

/// Validated table of contents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Unchecked")]
pub struct Toc {
    tracks: Vec<TocTrack>,
    sessions: Vec<Session>,
}

/// A table of contents from a file.
#[derive(Deserialize)]
struct Unchecked {
    tracks: Vec<TocTrack>,
    sessions: Vec<Session>,
}

impl TryFrom<Unchecked> for Toc {
    type Error = TocError;

    fn try_from(toc: Unchecked) -> Result<Self, TocError> {
        Self::new(toc.tracks, toc.sessions)
    }
}

impl Toc {
    pub fn new(tracks: Vec<TocTrack>, sessions: Vec<Session>) -> Result<Self, TocError> {
        if tracks.is_empty() {
            return Err(TocError::Empty);
        }
        for (index, track) in tracks.iter().enumerate() {
            if !(1..=99).contains(&track.number) {
                return Err(TocError::TrackOrder(track.number));
            }
            let Some(session) = sessions.iter().find(|s| s.number == track.session) else {
                return Err(TocError::Session(track.session));
            };
            if track.start < Lba(0) {
                return Err(TocError::TrackStart(track.number));
            }
            if track.start >= session.lead_out {
                return Err(TocError::Session(track.session));
            }
            if let Some(before) = index.checked_sub(1).map(|i| &tracks[i]) {
                if track.number != before.number + 1 {
                    return Err(TocError::TrackOrder(track.number));
                }
                if track.start <= before.start {
                    return Err(TocError::TrackStart(track.number));
                }
                if track.session < before.session {
                    return Err(TocError::Session(track.session));
                }
                let end_before = sessions
                    .iter()
                    .find(|s| s.number == before.session)
                    .map(|s| s.lead_out);
                if track.session != before.session && end_before > Some(track.start) {
                    return Err(TocError::Session(before.session));
                }
            }
        }
        Ok(Self { tracks, sessions })
    }

    /// For drives that report only one lead-out. Data tracks after the audio form a second session.
    pub fn from_single_lead_out(
        mut tracks: Vec<TocTrack>,
        lead_out: Lba,
    ) -> Result<Self, TocError> {
        let trailing_data = tracks
            .iter()
            .rposition(|track| track.kind == TrackKind::Audio)
            .map(|last_audio| last_audio + 1)
            .filter(|&first_data| first_data < tracks.len());
        let mut sessions = vec![Session {
            number: 1,
            lead_out,
        }];
        for track in &mut tracks {
            track.session = 1;
        }
        if let Some(first_data) = trailing_data {
            for track in &mut tracks[first_data..] {
                track.session = 2;
            }
            sessions[0].lead_out = tracks[first_data].start - SESSION_GAP;
            sessions.push(Session {
                number: 2,
                lead_out,
            });
        }
        Self::new(tracks, sessions)
    }

    pub fn tracks(&self) -> &[TocTrack] {
        &self.tracks
    }

    pub fn sessions(&self) -> &[Session] {
        &self.sessions
    }

    pub fn track(&self, number: u8) -> Option<&TocTrack> {
        self.tracks.iter().find(|track| track.number == number)
    }

    pub fn lead_out_of_session(&self, number: u8) -> Option<Lba> {
        self.sessions
            .iter()
            .find(|session| session.number == number)
            .map(|session| session.lead_out)
    }

    /// Sectors from the start of a track to the start of the next one or the lead-out.
    pub fn track_range(&self, number: u8) -> Option<Range<Lba>> {
        let index = self.tracks.iter().position(|t| t.number == number)?;
        let track = &self.tracks[index];
        let end = match self.tracks.get(index + 1) {
            Some(next) if next.session == track.session => next.start,
            _ => self.lead_out_of_session(track.session)?,
        };
        Some(track.start..end)
    }

    pub fn audio_extents(&self) -> Vec<AudioExtent> {
        let mut extents: Vec<AudioExtent> = Vec::new();
        for (index, track) in self.tracks.iter().enumerate() {
            if track.kind != TrackKind::Audio {
                continue;
            }
            let Some(range) = self.track_range(track.number) else {
                continue;
            };
            let before_lead_out = self
                .tracks
                .get(index + 1)
                .is_none_or(|next| next.session != track.session);
            match extents.last_mut() {
                Some(extent)
                    if extent.last_track + 1 == track.number && extent.end == track.start =>
                {
                    extent.last_track = track.number;
                    extent.end = range.end;
                    extent.before_lead_out = before_lead_out;
                }
                _ => extents.push(AudioExtent {
                    first_track: track.number,
                    last_track: track.number,
                    start: if index == 0 { Lba(0) } else { track.start },
                    end: range.end,
                    after_lead_in: index == 0,
                    before_lead_out,
                }),
            }
        }
        extents
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(number: u8, start: i32, kind: TrackKind) -> TocTrack {
        TocTrack {
            number,
            session: 1,
            start: Lba(start),
            kind,
            pre_emphasis: false,
            copy_permitted: false,
        }
    }

    use TrackKind::{Audio, Data};

    #[test]
    fn audio_disc_with_hidden_track() {
        let toc =
            Toc::from_single_lead_out(vec![track(1, 500, Audio), track(2, 2000, Audio)], Lba(4000))
                .unwrap();
        assert_eq!(toc.track_range(1), Some(Lba(500)..Lba(2000)));
        assert_eq!(toc.track_range(2), Some(Lba(2000)..Lba(4000)));
        assert_eq!(toc.track_range(3), None);
        let extents = toc.audio_extents();
        assert_eq!(extents.len(), 1);
        assert_eq!((extents[0].start, extents[0].end), (Lba(0), Lba(4000)));
        assert!(extents[0].after_lead_in && extents[0].before_lead_out);
    }

    #[test]
    fn enhanced_disc_ends_its_audio_before_the_second_session() {
        let toc = Toc::from_single_lead_out(
            vec![track(1, 0, Audio), track(2, 50_000, Data)],
            Lba(90_000),
        )
        .unwrap();
        assert_eq!(toc.track_range(1), Some(Lba(0)..Lba(38_600)));
        assert_eq!(toc.track_range(2), Some(Lba(50_000)..Lba(90_000)));
        assert!(toc.audio_extents()[0].before_lead_out);
    }

    #[test]
    fn mixed_mode_audio_starts_after_the_data_track() {
        let toc =
            Toc::from_single_lead_out(vec![track(1, 0, Data), track(2, 9000, Audio)], Lba(20_000))
                .unwrap();
        let extents = toc.audio_extents();
        assert_eq!(extents[0].start, Lba(9000));
        assert!(!extents[0].after_lead_in);
    }

    #[test]
    fn broken_tables_are_refused() {
        let single = |tracks, end| Toc::from_single_lead_out(tracks, Lba(end));
        assert_eq!(single(vec![], 100), Err(TocError::Empty));
        assert!(single(vec![track(1, 0, Audio), track(3, 10, Audio)], 100).is_err());
        assert!(single(vec![track(1, 10, Audio), track(2, 10, Audio)], 100).is_err());
        assert!(single(vec![track(1, 100, Audio)], 100).is_err());
        assert!(single(vec![track(0, 0, Audio)], 100).is_err());
        assert!(single(vec![track(1, 0, Audio), track(2, 5000, Data)], 9000).is_err());
    }
}
