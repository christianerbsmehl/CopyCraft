//! What goes between Rust and the pages. `cargo test -p copycraft-app` writes the TypeScript side
//! to `apps/desktop/src/bindings`.

use std::{collections::BTreeMap, path::PathBuf};

use base64::{prelude::BASE64_STANDARD, Engine};
use copycraft_core::{Toc, TrackKind};
use copycraft_drive::ProbeError;
use copycraft_encode::{Cover, CoverError};
use copycraft_metadata::{
    placeholders, Album, AlbumTrack, Artist, Naming, Release, SchemeError, Suggestions,
};
use copycraft_rip::{Failure, Note, Reason, RipStatus, State, TrackStatus, TrackVerdict, Warning};
use copycraft_session::{Finished, Found, SessionError};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use ts_rs::TS;

use crate::{map, spots::Spots};

/// Where the disc is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    Drive { letter: char },
    Simulated { path: PathBuf },
}

/// The pages know a sentence for each code. `detail` is English and for the curious.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct Problem {
    pub code: ProblemCode,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(rename_all = "snake_case")]
pub enum ProblemCode {
    /// The app does one thing at a time.
    Busy,
    CannotOpen,
    Drive,
    NoDisc,
    /// Folder, files or free space.
    Output,
    /// The choice of tracks or an option.
    Request,
    /// An interrupted rip is in the way or cannot go on.
    Unfinished,
    Cancelled,
    /// Neither JPEG nor PNG.
    NoPicture,
    PictureTooLarge,
    Internal,
}

impl Problem {
    pub fn new(code: ProblemCode, detail: impl ToString) -> Self {
        Self {
            code,
            detail: detail.to_string(),
        }
    }
}

impl From<CoverError> for Problem {
    fn from(error: CoverError) -> Self {
        let code = match error {
            CoverError::NoPicture => ProblemCode::NoPicture,
            CoverError::TooLarge => ProblemCode::PictureTooLarge,
        };
        Self::new(code, error)
    }
}

impl From<SessionError> for Problem {
    fn from(error: SessionError) -> Self {
        let code = match &error {
            SessionError::Cancelled => ProblemCode::Cancelled,
            SessionError::Probe(ProbeError::DiscUnreadable) => ProblemCode::NoDisc,
            SessionError::Drive(_) | SessionError::Probe(_) => ProblemCode::Drive,
            SessionError::Output(_) => ProblemCode::Output,
            SessionError::NoSuchTrack(_)
            | SessionError::NoAudio
            | SessionError::ForeignProfile(_)
            | SessionError::Scheme(_)
            | SessionError::ImpossibleProfile(_) => ProblemCode::Request,
            SessionError::Unfinished(_)
            | SessionError::NothingToResume(_)
            | SessionError::Saved(_)
            | SessionError::OtherDisc
            | SessionError::OtherDrive(_) => ProblemCode::Unfinished,
        };
        Self::new(code, error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct DriveView {
    pub source: Source,
    /// Maker, model and firmware. `None` if the drive could not be opened.
    pub name: Option<String>,
    pub problem: Option<Problem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct DiscView {
    pub drive: String,
    /// Up to the end of the disc.
    pub sectors: u32,
    /// The picture of the disc has so many.
    pub cells: u16,
    pub tracks: Vec<TrackView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct TrackView {
    pub number: u8,
    pub audio: bool,
    /// First sector.
    pub start: i32,
    /// 75 are a second.
    pub sectors: u32,
}

impl DiscView {
    pub fn new(found: &Found, toc: &Toc) -> Self {
        let tracks = toc.tracks().iter().map(|track| TrackView {
            number: track.number,
            audio: track.kind == TrackKind::Audio,
            start: track.start.0,
            sectors: toc
                .track_range(track.number)
                .map_or(0, |range| (range.end.0 - range.start.0).max(0) as u32),
        });
        Self {
            drive: found.identity.to_string(),
            sectors: map::sectors(toc),
            cells: map::cells(map::sectors(toc)),
            tracks: tracks.collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct RipRequest {
    pub source: Source,
    pub tracks: Vec<u8>,
    pub folder: PathBuf,
    pub format: FormatChoice,
    pub effort: EffortChoice,
    /// Compare with CTDB. Simulated discs are never looked up.
    pub ctdb: bool,
    pub repair: RepairChoice,
    pub earlier: EarlierChoice,
    pub album: AlbumView,
    /// `id` of the picture.
    pub cover: Option<u32>,
    pub naming: NamingView,
}

/// What to do with an interrupted rip in the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(rename_all = "snake_case")]
pub enum EarlierChoice {
    Refuse,
    /// Its effort and repair count, and `tracks` must be its tracks.
    Resume,
    Discard,
}

/// An interrupted rip in the chosen folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct UnfinishedView {
    pub state: UnfinishedState,
    pub tracks: Vec<u8>,
    /// Percent of the sectors that were read at least once.
    pub read: u32,
    /// Percent that a database confirmed.
    pub confirmed: u32,
    /// Seconds since 1970.
    pub saved_at: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(rename_all = "snake_case")]
pub enum UnfinishedState {
    /// It can go on with this disc.
    Ready,
    OtherDisc,
    /// Damaged or from another version.
    Unusable,
}

/// When the parity data of CTDB may correct damaged places.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(rename_all = "snake_case")]
pub enum RepairChoice {
    First,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(rename_all = "snake_case")]
pub enum FormatChoice {
    Flac,
    Wav,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(rename_all = "snake_case")]
pub enum EffortChoice {
    Fast,
    Thorough,
    Persistent,
}

/// News while a rip runs.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RipNews {
    Measuring,
    /// The disc is too short to measure the drive: everything will be uncertain.
    NotMeasurable,
    Progress {
        #[cfg_attr(test, ts(type = "string"))]
        state: State,
        done: u32,
        total: u32,
        /// Where the drive reads.
        sector: i32,
        /// `None`: the drive does not tell.
        speed: Option<u16>,
        reread: Option<RereadView>,
        /// Then also: rereading ends after so many seconds at the latest.
        seconds_left: Option<u32>,
    },
    Warning {
        warning: WarningView,
    },
    /// Not every state has progress.
    State {
        #[cfg_attr(test, ts(type = "string"))]
        state: State,
    },
    /// What changed in the picture of the disc.
    Map {
        cells: Vec<(u16, CellState)>,
        /// Single sectors that something is or was wrong with.
        damage: Vec<(i32, CellState)>,
        repair: Option<RepairView>,
    },
    /// Where on the disc the sectors really are. `None`: the damage does not tell.
    Angle {
        angle: Option<AngleView>,
    },
}

/// A cell of the picture stands for several sectors and shows the last of these that applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(rename_all = "snake_case")]
pub enum CellState {
    Unread,
    /// Once.
    Read,
    /// By both passes.
    Compared,
    /// Doubtful once, but the engine needs no more readings. The grade may still be uncertain.
    Settled,
    Confirmed,
    Repeated,
    Uncertain,
    Missing,
    /// Near a place where readings differ.
    Reread,
    /// The drive reported an error.
    Suspect,
}

/// Angle of sector `n` in radians: `2 turn / growth * (sqrt(1 + growth * n) - 1) - zero`. Most of the
/// damage is at 0.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct AngleView {
    /// Radians per sector at the start of the disc.
    pub turn: f64,
    /// How fast the square of the radius grows, per sector.
    pub growth: f64,
    pub zero: f64,
}

/// How far the damaged places are.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct RepairView {
    /// Places that need no more readings. After the end: places without an uncertain sector.
    pub done: u32,
    pub places: u32,
    /// Sectors in the others that need more readings. After the end: uncertain or missing ones.
    pub open: u32,
    /// The places read last, the latest first.
    pub latest: Vec<PlaceView>,
}

/// A damaged place that is read again and again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct PlaceView {
    pub from: i32,
    pub to: i32,
    /// How often it was read again.
    pub pass: u32,
    /// Sectors that still need readings.
    pub open: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct RereadView {
    pub round: u32,
    pub places: u32,
    pub sectors: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct WarningView {
    pub code: String,
    /// For the sentence, by name.
    #[cfg_attr(test, ts(type = "Record<string, number>"))]
    pub values: BTreeMap<String, i64>,
}

impl From<&Warning> for WarningView {
    fn from(warning: &Warning) -> Self {
        // A plain name, or an object with the name as its only key.
        let (code, fields) = match serde_json::to_value(warning) {
            Ok(serde_json::Value::String(code)) => (code, None),
            Ok(serde_json::Value::Object(object)) => match object.into_iter().next() {
                Some((code, fields)) => (code, Some(fields)),
                None => (String::new(), None),
            },
            _ => (String::new(), None),
        };
        let fields = fields.as_ref().and_then(|fields| fields.as_object());
        let values = fields.into_iter().flatten();
        Self {
            code,
            values: values
                .filter_map(|(name, value)| Some((name.clone(), value.as_i64()?)))
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct RipResult {
    pub ending: Ending,
    /// Why the rip failed.
    pub failure: Option<String>,
    /// It failed because not a single place on the disc could be read.
    pub unreadable: bool,
    pub tracks: Vec<TrackResult>,
    /// Where the log is.
    pub log: Option<PathBuf>,
    pub log_problem: Option<String>,
    pub library_problem: Option<String>,
    pub cover_problem: Option<String>,
    /// It can go on later.
    pub unfinished: bool,
    /// Places on the disc with trouble, and the first of them.
    pub spots: u32,
    pub first_spot: Option<i32>,
}

/// What is known about a place on the disc after a rip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct SpotView {
    pub track: u8,
    /// Sectors since the start of the track.
    pub start: i32,
    pub from: i32,
    /// Exclusive.
    pub to: i32,
    /// Which of the places with trouble, starting with 1. `None`: there is no trouble here.
    pub number: Option<u32>,
    /// How many sectors have which grade, the worst first.
    pub grades: Vec<(CellState, u32)>,
    #[cfg_attr(test, ts(type = "Array<string>"))]
    pub reasons: Vec<Reason>,
    #[cfg_attr(test, ts(type = "Array<string>"))]
    pub notes: Vec<Note>,
    /// Fewest and most readings of a sector whose readings differed or were reported.
    pub readings: Option<(u32, u32)>,
    /// Sectors in which the drive reported an error (C2).
    pub reported: u32,
    /// Where the neighbouring places with trouble begin.
    pub previous: Option<i32>,
    pub next: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct TrackResult {
    pub number: u8,
    /// Always the worst that applies (kernel-spec 7.3).
    #[cfg_attr(
        test,
        ts(
            type = "\"incomplete\" | \"uncertain\" | \"unverified\" | \"confirmed_after_repair\" | \"confirmed\""
        )
    )]
    pub status: TrackStatus,
    /// Other rips in the database with the same audio.
    pub equal_rips: Option<u32>,
    /// The database knows the disc, but with other audio.
    pub contradicted: bool,
    /// Eight hexadecimal digits.
    pub crc32: String,
    pub file: Option<PathBuf>,
    pub problem: Option<String>,
}

impl RipResult {
    pub fn new(finished: &Finished, spots: &Spots) -> Self {
        let report = &finished.report;
        let tracks = report.tracks.iter().map(|track| {
            let file = finished.files.iter().find(|f| f.track == track.number);
            TrackResult {
                number: track.number,
                status: track.status,
                equal_rips: match track.verdict {
                    TrackVerdict::Match { count, .. } => Some(count),
                    _ => None,
                },
                contradicted: track.contradicts_database,
                crc32: format!("{:08X}", track.crc32),
                file: file.and_then(|file| file.path.clone()),
                problem: file.and_then(|file| file.problem.clone()),
            }
        });
        let texts = finished.texts.as_deref().unwrap_or_default();
        let is_log = |path: &&PathBuf| path.extension().is_some_and(|e| e == "log");
        Self {
            ending: match &report.status {
                RipStatus::Completed => Ending::Completed,
                RipStatus::Aborted => Ending::Cancelled,
                RipStatus::Failed(_) => Ending::Failed,
            },
            failure: match &report.status {
                RipStatus::Failed(failure) => Some(failure.to_string()),
                _ => None,
            },
            unreadable: report.status == RipStatus::Failed(Failure::DiscUnreadable),
            tracks: tracks.collect(),
            log: texts.iter().find(is_log).cloned(),
            log_problem: finished.texts.as_ref().err().cloned(),
            library_problem: finished.library_problem.clone(),
            cover_problem: finished.cover.clone().and_then(Result::err),
            unfinished: finished.unfinished,
            spots: spots.count(),
            first_spot: spots.first(),
        }
    }
}

/// What MusicBrainz says about the disc.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NamesView {
    /// Nobody was asked.
    Off,
    Failed {
        detail: String,
    },
    /// No releases: the disc is unknown.
    Found {
        /// Otherwise only the lengths of the tracks are alike.
        exact: bool,
        releases: Vec<ReleaseView>,
    },
}

/// One edition of an album, with all that tells it from the others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct ReleaseView {
    pub id: String,
    /// Two letters. `XW` is the world, `XE` Europe.
    pub country: Option<String>,
    /// With catalogue numbers.
    pub labels: Vec<String>,
    pub remark: Option<String>,
    pub medium_title: Option<String>,
    pub album: AlbumView,
}

/// What can be changed about an album. Empty: nothing is known.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct AlbumView {
    pub title: String,
    pub artist: String,
    /// The artists one by one. Only counts while it gives `artist`.
    pub artists: Vec<ArtistView>,
    /// Who plays, if the artist is the composer.
    pub performer: String,
    pub composer: String,
    pub date: String,
    pub genre: String,
    pub label: String,
    pub catalog_number: String,
    pub barcode: String,
    pub comment: String,
    pub medium: Option<u32>,
    pub media: Option<u32>,
    pub release_id: Option<String>,
    pub tracks: Vec<AlbumTrackView>,
}

/// One of several artists.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct ArtistView {
    pub name: String,
    /// What stands between this one and the next.
    pub join: String,
}

impl From<Artist> for ArtistView {
    fn from(Artist { name, join }: Artist) -> Self {
        Self { name, join }
    }
}

impl From<ArtistView> for Artist {
    fn from(ArtistView { name, join }: ArtistView) -> Self {
        Self { name, join }
    }
}

/// The front of the disc in the window.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct CoverView {
    /// The owner said so, also if there is no picture.
    pub own: bool,
    pub picture: Option<PictureView>,
    /// Why nobody knows whether there is one.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct PictureView {
    /// Names the picture as long as the disc stays in the window.
    pub id: u32,
    /// The picture itself.
    pub url: String,
    pub width: u32,
    pub height: u32,
    /// Size of the file.
    pub bytes: u32,
}

impl PictureView {
    pub fn new(id: u32, cover: &Cover) -> Self {
        let data = BASE64_STANDARD.encode(cover.bytes());
        Self {
            id,
            url: format!("data:{};base64,{data}", cover.media_type()),
            width: cover.width(),
            height: cover.height(),
            bytes: cover.bytes().len() as u32,
        }
    }
}

/// What the owner says about the front of the disc.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CoverChoice {
    Picture {
        id: u32,
    },
    Nothing,
    /// Whatever belongs to the edition.
    Found,
}

/// How files are called.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct NamingView {
    pub scheme: String,
    /// For samplers.
    pub various: String,
    /// What takes the place of each character that Windows refuses.
    pub replace: Vec<(char, String)>,
    pub underscores: bool,
}

impl From<Naming> for NamingView {
    fn from(naming: Naming) -> Self {
        // One that is missing in the settings is left out of the names.
        let all = Naming::default().replace.into_keys();
        let replace = all.map(|c| (c, naming.replace.get(&c).cloned().unwrap_or_default()));
        Self {
            replace: replace.collect(),
            scheme: naming.scheme,
            various: naming.various,
            underscores: naming.underscores,
        }
    }
}

impl From<NamingView> for Naming {
    fn from(naming: NamingView) -> Self {
        Self {
            scheme: naming.scheme,
            various: naming.various,
            replace: naming.replace.into_iter().collect(),
            underscores: naming.underscores,
        }
    }
}

/// What is remembered about the output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct SettingsView {
    /// Where the last rip went.
    pub folder: Option<PathBuf>,
    pub naming: NamingView,
    /// To go back to.
    pub usual: NamingView,
    pub placeholders: Vec<String>,
}

impl SettingsView {
    pub fn new(folder: Option<PathBuf>, naming: Naming) -> Self {
        Self {
            folder,
            naming: naming.into(),
            usual: Naming::default().into(),
            placeholders: placeholders().map(str::to_owned).collect(),
        }
    }
}

/// The files a rip would write.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct PlanView {
    /// Below the output folder.
    pub files: Vec<PlannedFile>,
    /// The output folder is not there.
    pub folder_missing: bool,
    pub problem: Option<SchemeProblem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct PlannedFile {
    pub track: u8,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct SchemeProblem {
    pub code: SchemeCode,
    /// The placeholder nobody knows.
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
#[serde(rename_all = "snake_case")]
pub enum SchemeCode {
    Unknown,
    Unclosed,
    NoTrack,
}

impl From<SchemeError> for SchemeProblem {
    fn from(error: SchemeError) -> Self {
        let (code, name) = match error {
            SchemeError::Unknown(name) => (SchemeCode::Unknown, name),
            SchemeError::Unclosed => (SchemeCode::Unclosed, String::new()),
            SchemeError::NoTrack => (SchemeCode::NoTrack, String::new()),
        };
        Self { code, name }
    }
}

/// An empty artist or composer is that of the album.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS), ts(export, export_to = "../../src/bindings/ipc.ts"))]
pub struct AlbumTrackView {
    pub number: u8,
    pub title: String,
    pub artist: String,
    pub artists: Vec<ArtistView>,
    pub composer: String,
}

impl From<Suggestions> for NamesView {
    fn from(found: Suggestions) -> Self {
        Self::Found {
            exact: found.exact,
            releases: found.releases.into_iter().map(ReleaseView::from).collect(),
        }
    }
}

impl From<Release> for ReleaseView {
    fn from(release: Release) -> Self {
        let album = Album::from(&release).into();
        let labels = release.labels.into_iter().map(|label| {
            let parts = [label.name, label.catalog_number];
            parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
        });
        Self {
            album,
            labels: labels.collect(),
            id: release.id,
            country: release.country,
            remark: release.remark,
            medium_title: release.medium_title,
        }
    }
}

impl From<Album> for AlbumView {
    fn from(album: Album) -> Self {
        let tracks = album.tracks.into_iter().map(|track| AlbumTrackView {
            number: track.number,
            title: track.title,
            artist: track.artist,
            artists: track.artists.into_iter().map(Into::into).collect(),
            composer: track.composer,
        });
        Self {
            tracks: tracks.collect(),
            title: album.title,
            artist: album.artist,
            artists: album.artists.into_iter().map(Into::into).collect(),
            performer: album.performer,
            composer: album.composer,
            date: album.date,
            genre: album.genre,
            label: album.label,
            catalog_number: album.catalog_number,
            barcode: album.barcode,
            comment: album.comment,
            medium: album.medium,
            media: album.media,
            release_id: album.release_id,
        }
    }
}

impl From<AlbumView> for Album {
    fn from(album: AlbumView) -> Self {
        let tracks = album.tracks.into_iter().map(|track| AlbumTrack {
            number: track.number,
            title: track.title,
            artist: track.artist,
            artists: track.artists.into_iter().map(Into::into).collect(),
            composer: track.composer,
        });
        Self {
            tracks: tracks.collect(),
            title: album.title,
            artist: album.artist,
            artists: album.artists.into_iter().map(Into::into).collect(),
            performer: album.performer,
            composer: album.composer,
            date: album.date,
            genre: album.genre,
            label: album.label,
            catalog_number: album.catalog_number,
            barcode: album.barcode,
            comment: album.comment,
            medium: album.medium,
            media: album.media,
            release_id: album.release_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warnings_keep_their_numbers() {
        let view = WarningView::from(&Warning::PauseUnknown { track: 4 });
        assert_eq!(view.code, "pause_unknown");
        assert_eq!(view.values, BTreeMap::from([("track".to_owned(), 4)]));
        let view = WarningView::from(&Warning::OffsetUnknown);
        assert_eq!(
            (view.code.as_str(), view.values.len()),
            ("offset_unknown", 0)
        );
    }
}
