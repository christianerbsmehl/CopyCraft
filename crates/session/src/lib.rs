//! The workflow shared by the app, the command line and MCP. So far from the disc to
//! files, with databases to verify, names and tags, and a library that remembers.

mod covers;
mod databases;
mod devices;
mod files;
mod memory;
mod names;
mod unfinished;

use std::{
    io,
    ops::Range,
    path::PathBuf,
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex, PoisonError,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use copycraft_core::{Effort, Lba, RipParams, Toc, SECTOR_BYTES};
use copycraft_drive::{
    probe, Clock, Drive, DriveError, DriveIdentity, DriveProfile, ProbeError, Speed,
};
use copycraft_encode::{
    prepare, save_texts, Cover, Format, OutputError, Overwrite, PendingFile, Saved, Tag, Target,
};
use copycraft_library::{Library, RipId};
use copycraft_metadata::{tags, Album, Naming, SchemeError};
pub use copycraft_report::TrackFile;
use copycraft_report::{cue_sheet, cut, json_log, text_log, Gaps, Rip};
use copycraft_rip::{
    resume, rip, CancelToken, Event, EventSink, FileStorage, RepairOrder, RipJob, RipOutcome,
    RipParts, RipReport, RipStatus, SavedError, SavedRip, State, TimedEvent, TrackReport,
    TrackStatus, Verifier,
};
use thiserror::Error;

pub use covers::{keep_cover, kept_cover, simulated_front, CoverSearchError, OwnCover};
pub use databases::{databases, offset_evidence, online, Checks};
pub use devices::{look, open_letter, open_simulation, AnyDrive, Found, Hardware, OpenError};
pub use files::{keep_folder, keep_naming, kept_folder, kept_naming, plan};
pub use memory::keep_measurement;
pub use names::{keep_album, kept_album, simulated_names, Names, NamesError};
pub use unfinished::{unfinished, Earlier, Unfinished};

use unfinished::Workspace;

const READY_POLL: Duration = Duration::from_millis(500);
/// Five sectors. No known drive is further off.
pub const MAX_OFFSET: i32 = 5 * 588;

/// What the user asked for.
#[derive(Clone, Debug, Default)]
pub struct Request {
    /// `None` for all audio tracks.
    pub tracks: Option<Vec<u8>>,
    pub folder: PathBuf,
    pub format: Format,
    pub gaps: Gaps,
    pub overwrite: Overwrite,
    pub effort: Effort,
    /// `None`: as the effort says.
    pub reread_limit: Option<RereadLimit>,
    pub repair: RepairOrder,
    /// `None`: as the library knows the drive. If it does not, the drive is measured first.
    pub profile: Option<DriveProfile>,
    /// Goes before the offset in the profile.
    pub offset: Option<i32>,
    pub earlier: Earlier,
    /// `None`: what the library knows about the disc. An empty one: nothing is known.
    pub album: Option<Album>,
    /// `None`: as in the library, otherwise the usual scheme.
    pub naming: Option<Naming>,
    /// `None`: the owner's picture, if the library has one.
    pub cover: Option<OwnCover>,
}

/// Time for rereading the damaged places of a disc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RereadLimit {
    Minutes(u32),
    Unlimited,
}

pub struct Parts<'a> {
    pub drive: &'a mut dyn Drive,
    pub clock: &'a dyn Clock,
    pub verifier: &'a mut dyn Verifier,
    pub sink: &'a mut dyn EventSink,
    pub cancel: &'a CancelToken,
    /// `None`: nothing is remembered.
    pub library: Option<&'a mut Library>,
}

/// Things worth saying before the engine starts to tell its events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Takes some minutes with a real drive.
    Measuring,
    /// The disc is too short to measure the drive, so nothing can be better than uncertain.
    NotMeasurable,
}

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("the disc has no audio track {0}")]
    NoSuchTrack(u8),
    #[error("the disc has no audio tracks")]
    NoAudio,
    #[error("the profile belongs to another drive: {0}")]
    ForeignProfile(DriveIdentity),
    #[error("the profile or the offset is out of range: {0}")]
    ImpossibleProfile(&'static str),
    #[error(transparent)]
    Scheme(#[from] SchemeError),
    #[error(transparent)]
    Output(#[from] OutputError),
    #[error(transparent)]
    Drive(#[from] DriveError),
    #[error("the drive could not be measured: {0}")]
    Probe(ProbeError),
    #[error("an interrupted rip is in {}", .0.display())]
    Unfinished(PathBuf),
    #[error("there is no interrupted rip in {}", .0.display())]
    NothingToResume(PathBuf),
    #[error(transparent)]
    Saved(#[from] SavedError),
    #[error("the interrupted rip is of another disc")]
    OtherDisc,
    #[error("the interrupted rip was begun with another drive: {0}")]
    OtherDrive(DriveIdentity),
    #[error("cancelled")]
    Cancelled,
}

/// Name of log and CUE sheet if the album has none.
const TEXT_NAME: &str = "Rip";

pub struct Finished {
    pub report: RipReport,
    pub files: Vec<TrackFile>,
    /// Log, JSON log and CUE sheet, or why they could not be written.
    pub texts: Result<Vec<PathBuf>, String>,
    /// The cover beside the files. `None`: there is none to write.
    pub cover: Option<Result<PathBuf, String>>,
    /// Its place in the history.
    pub rip: Option<RipId>,
    /// Why the library could not take everything.
    pub library_problem: Option<String>,
    /// The rip can go on later ([`Earlier::Resume`]).
    pub unfinished: bool,
}

/// Waits for the disc and reads its table of contents.
pub fn open_disc(
    drive: &mut dyn Drive,
    clock: &dyn Clock,
    cancel: &CancelToken,
) -> Result<Toc, SessionError> {
    let limit = Duration::from_millis(RipParams::default().ready_wait_ms);
    let start = clock.now();
    loop {
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        let waited = clock.now().saturating_sub(start);
        match drive.ready() {
            Ok(()) => return Ok(drive.toc()?),
            Err(DriveError::MediumChanged | DriveError::NotReady | DriveError::Timeout)
                if waited < limit =>
            {
                clock.sleep(READY_POLL);
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Measures the drive with the inserted disc.
pub fn measure(
    drive: &mut dyn Drive,
    clock: &dyn Clock,
    cancel: &CancelToken,
) -> Result<DriveProfile, SessionError> {
    open_disc(drive, clock, cancel)?;
    probe(drive, &RipParams::default(), 0, &|| cancel.is_cancelled()).map_err(probe_error)
}

fn probe_error(error: ProbeError) -> SessionError {
    match error {
        ProbeError::Cancelled => SessionError::Cancelled,
        ProbeError::Drive(error) => SessionError::Drive(error),
        other => SessionError::Probe(other),
    }
}

/// Reads tracks into one file each. Whatever the user can get wrong is found out before the
/// first sector is read.
pub fn rip_to_files(
    request: &Request,
    mut parts: Parts<'_>,
    notice: &mut dyn FnMut(Notice),
) -> Result<Finished, SessionError> {
    let identity = parts.drive.identity()?;
    if let Some(profile) = &request.profile {
        check_profile(profile, &identity)?;
    }
    let too_far = |offset: i32| offset.unsigned_abs() > MAX_OFFSET.unsigned_abs();
    if request.offset.is_some_and(too_far) {
        return Err(SessionError::ImpossibleProfile("offset"));
    }
    let toc = open_disc(parts.drive, parts.clock, parts.cancel)?;
    // Declared first, so that the files are closed when it removes them.
    let workspace = Workspace::new(&request.folder);
    let saved = earlier_rip(request, &workspace, &identity, &toc)?;
    let tracks = match &saved {
        Some(saved) => Some(saved.info.tracks.clone()),
        None => request.tracks.clone(),
    };
    let mut library_problem = None;
    let library = parts.library.as_deref();
    let album = match (&request.album, library) {
        (Some(album), _) => album.clone(),
        (None, Some(library)) => kept_album(library, &toc)
            .unwrap_or_else(|error| {
                library_problem = Some(error.to_string());
                None
            })
            .unwrap_or_default(),
        (None, None) => Album::default(),
    };
    let album = album.cleaned();
    let naming = match (&request.naming, library) {
        (Some(naming), _) => naming.clone(),
        (None, Some(library)) => kept_naming(library).unwrap_or_else(|error| {
            library_problem = Some(error.to_string());
            Naming::default()
        }),
        (None, None) => Naming::default(),
    };
    let cover = match (&request.cover, library) {
        (Some(cover), _) => Some(cover.clone()),
        (None, Some(library)) => kept_cover(library, &toc).unwrap_or_else(|error| {
            library_problem = Some(error.to_string());
            None
        }),
        (None, None) => None,
    };
    let cover = cover.and_then(OwnCover::picture);
    let planned = plan(&request.folder, &toc, &album, &naming, request.format)?;
    let targets = targets(&toc, tracks.as_deref(), planned, request, cover.as_ref())?;
    let audio = workspace.earlier_audio().map_err(|source| {
        let path = request.folder.clone();
        SessionError::Output(OutputError::Io { path, source })
    })?;
    let folder = files::common_folder(targets.iter().map(|target| &*target.path));
    let folder = folder.unwrap_or_else(|| request.folder.clone());
    // Extension and number need their place, too.
    let room = files::room(&folder).saturating_sub(12);
    let whole = Whole {
        name: naming
            .disc_name(&album, room)
            .unwrap_or_else(|| TEXT_NAME.to_owned()),
        folder,
    };
    let prepared = prepare(&request.folder, &targets, request.overwrite, || {
        match (&saved, audio) {
            (Some(_), Some(audio)) => Ok(audio),
            // The state alone is worth nothing.
            (Some(_), None) => Err(io::ErrorKind::NotFound.into()),
            (None, audio) => workspace.begin(audio),
        }
    })?;
    // Folders in which nothing ends up go again, after everything was written.
    let _folders = prepared.folders;

    // The profile in the library, if the rip works with it. A given one is the caller's.
    let mut known = match (&request.profile, parts.library.as_deref()) {
        (None, Some(library)) => memory::recall(library, &identity),
        _ => None,
    };
    let mut profile = match (&saved, &request.profile, &known) {
        (Some(saved), ..) => saved.job().profile.clone(),
        (None, Some(profile), _) | (None, None, Some(profile)) => profile.clone(),
        (None, None, None) => {
            notice(Notice::Measuring);
            match measure(parts.drive, parts.clock, parts.cancel) {
                Err(SessionError::Probe(ProbeError::DiscTooShort)) => {
                    notice(Notice::NotMeasurable);
                    DriveProfile {
                        identity,
                        ..DriveProfile::default()
                    }
                }
                other => {
                    let measured = other?;
                    if let Some(library) = parts.library.as_deref_mut() {
                        match keep_measurement(library, measured.clone()) {
                            Ok(kept) => known = Some(kept),
                            Err(error) => library_problem = Some(error.to_string()),
                        }
                    }
                    measured
                }
            }
        }
    };
    profile.offset = request.offset.or(profile.offset);

    let mut params = RipParams::default();
    if let Some(limit) = request.reread_limit {
        params.limits_mut(request.effort).disc_budget_ms = match limit {
            RereadLimit::Minutes(minutes) => Some(u64::from(minutes) * 60_000),
            RereadLimit::Unlimited => None,
        };
    }
    let job = RipJob {
        profile,
        params,
        effort: request.effort,
        repair: request.repair,
        tracks,
        ..RipJob::default()
    };
    let rip_parts = RipParts {
        drive: parts.drive,
        clock: parts.clock,
        verifier: parts.verifier,
        sink: &mut *parts.sink,
        cancel: parts.cancel,
        storage: Box::new(FileStorage::lasting(prepared.scratch, workspace.state())),
    };
    let mut outcome = match &saved {
        Some(saved) => resume(saved, rip_parts),
        None => rip(&job, rip_parts),
    };
    let files = save(
        &mut outcome,
        &toc,
        prepared.files,
        (&album, cover.as_ref()),
        request,
        parts.cancel,
        parts.sink,
    );
    let report = outcome.report;
    let done = report.status == RipStatus::Completed && files.iter().all(|f| f.path.is_some());
    // An earlier state is worth something even if the drive did not get anywhere this time.
    let unfinished = workspace.keep(!done && (saved.is_some() || report.readings > 0));
    let texts = save_log(request, &whole, &report, &files).map_err(|error| error.to_string());
    let any = files.iter().any(|file| file.path.is_some());
    let cover = cover.as_ref().filter(|_| any).map(|cover| {
        let saved = cover.save(&whole.folder, request.overwrite);
        saved.map_err(|error| error.to_string())
    });
    let mut number = None;
    if let Some(library) = parts.library {
        if let Some(known) = &known {
            if let Err(error) = memory::learn(library, known, &report) {
                library_problem.get_or_insert(error.to_string());
            }
        }
        let texts = texts.as_deref().unwrap_or_default();
        match memory::add_rip(library, &report, &request.folder, &files, texts) {
            Ok(id) => number = Some(id),
            Err(error) => {
                library_problem.get_or_insert(error.to_string());
            }
        }
    }
    Ok(Finished {
        report,
        files,
        texts,
        cover,
        rip: number,
        library_problem,
        unfinished,
    })
}

/// The rip to go on with, if that is what the request wants.
fn earlier_rip(
    request: &Request,
    workspace: &Workspace,
    drive: &DriveIdentity,
    toc: &Toc,
) -> Result<Option<SavedRip>, SessionError> {
    match (request.earlier, workspace.has_state()) {
        (Earlier::Refuse, true) => Err(SessionError::Unfinished(request.folder.clone())),
        (Earlier::Resume, false) => Err(SessionError::NothingToResume(request.folder.clone())),
        (Earlier::Refuse | Earlier::Discard, _) => Ok(None),
        (Earlier::Resume, true) => {
            let saved = workspace.load()?;
            if saved.info.toc != *toc {
                return Err(SessionError::OtherDisc);
            }
            // Offset, cache and trust in C2 are those of the drive.
            if saved.info.drive != *drive {
                return Err(SessionError::OtherDrive(saved.info.drive));
            }
            Ok(Some(saved))
        }
    }
}

/// A profile may come from a file that somebody edited.
fn check_profile(profile: &DriveProfile, identity: &DriveIdentity) -> Result<(), SessionError> {
    let most = RipParams::default().cache_probe_max_sectors;
    if profile.identity != *identity {
        Err(SessionError::ForeignProfile(profile.identity.clone()))
    } else if profile.cache_sectors.is_some_and(|cache| cache > most) {
        Err(SessionError::ImpossibleProfile("cache_sectors"))
    } else if profile
        .offset
        .is_some_and(|o| !(-MAX_OFFSET..=MAX_OFFSET).contains(&o))
    {
        Err(SessionError::ImpossibleProfile("offset"))
    } else if !(-75..=75).contains(&profile.q_shift) {
        Err(SessionError::ImpossibleProfile("q_shift"))
    } else if !profile.speeds.is_sorted() || profile.speeds.first().is_some_and(|s| s.0 == 0) {
        Err(SessionError::ImpossibleProfile("speeds"))
    } else {
        Ok(())
    }
}

fn targets(
    toc: &Toc,
    wanted: Option<&[u8]>,
    planned: Vec<(u8, PathBuf)>,
    request: &Request,
    cover: Option<&Cover>,
) -> Result<Vec<Target>, SessionError> {
    let audio = |number: u8| planned.iter().any(|(track, _)| *track == number);
    if let Some(&missing) = wanted.and_then(|w| w.iter().find(|&&number| !audio(number))) {
        return Err(SessionError::NoSuchTrack(missing));
    }
    let cover = cover.map_or(0, |c| c.bytes().len() as u64);
    let targets: Vec<_> = planned
        .into_iter()
        .filter(|(number, _)| wanted.is_none_or(|w| w.contains(number)))
        .filter_map(|(number, path)| {
            Some(Target {
                path,
                sectors: sectors(&toc.track_range(number)?),
                format: request.format,
                attached: match request.format {
                    Format::Flac => cover,
                    Format::Wav => 0,
                },
            })
        })
        .collect();
    if targets.is_empty() {
        return Err(SessionError::NoAudio);
    }
    Ok(targets)
}

/// What belongs to the disc and not to a track.
struct Whole {
    folder: PathBuf,
    name: String,
}

/// Also after an abort: the log says how far the rip came.
fn save_log(
    request: &Request,
    whole: &Whole,
    report: &RipReport,
    files: &[TrackFile],
) -> io::Result<Vec<PathBuf>> {
    let rip = Rip {
        report,
        files,
        folder: &whole.folder,
        gaps: request.gaps,
        created: SystemTime::now(),
        encoding: match request.format {
            Format::Flac => "FLAC, flac-codec with default settings, read back with symphonia",
            Format::Wav => "WAV, read back",
        },
    };
    let mut texts = vec![("log", text_log(&rip)), ("json", json_log(&rip)?)];
    texts.extend(cue_sheet(&rip).map(|cue| ("cue", cue)));
    save_texts(&whole.folder, &whole.name, &texts, request.overwrite)
}

/// Writes every track that is worth it. After an abort that is none; after a failure of the drive
/// those that were read from start to end.
///
/// The drive is free by now, so nothing here can slow it down. Workers take one track after the
/// other and hold only small pieces of audio in memory.
fn save(
    outcome: &mut RipOutcome,
    toc: &Toc,
    files: Vec<PendingFile>,
    (album, cover): (&Album, Option<&Cover>),
    request: &Request,
    cancel: &CancelToken,
    sink: &mut dyn EventSink,
) -> Vec<TrackFile> {
    let report = outcome.report.clone();
    let same_disc = report.toc.as_ref() == Some(toc);
    let mut saved = Vec::new();
    let mut work = Vec::new();
    for (track, file) in report.tracks.iter().zip(files) {
        let refused = if !same_disc {
            Some("another disc was inserted")
        } else if report.status == RipStatus::Aborted {
            Some(CANCELLED)
        } else if report.status != RipStatus::Completed && track.status == TrackStatus::Incomplete {
            Some("not read to its end")
        } else {
            None
        };
        match refused {
            Some(problem) => {
                let range = track.range.clone();
                saved.push(track_file(track, range, Err(problem.to_owned())));
            }
            None => work.push((track, cut(&report, track, request.gaps), file)),
        }
    }
    // Together the files stay as large as before, so whoever shrinks makes room for the others.
    let longer = |range: &Range<Lba>, file: &PendingFile| sectors(range) > file.sectors();
    work.sort_by_key(|(_, range, file)| longer(range, file));
    let last = files::audio_tracks(toc).last().copied().unwrap_or(0);
    let mut resized = Vec::new();
    for (track, range, mut file) in work {
        match file.resize(sectors(&range)) {
            Ok(()) => {
                let mut all = tags(album, track.number, last);
                all.extend(tags_of_disc(&report, track));
                resized.push((track, range, file, all));
            }
            Err(error) => saved.push(track_file(track, range, Err(error.to_string()))),
        }
    }
    let mut work = resized;
    work.sort_by_key(|(track, ..)| std::cmp::Reverse(track.number));
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(work.len());
    let total = work.iter().map(|(_, range, ..)| sectors(range)).sum();
    let (outcome, work, saved) = (Mutex::new(outcome), Mutex::new(work), Mutex::new(saved));
    let begin = Instant::now();
    let written = AtomicU32::new(0);
    thread::scope(|scope| {
        let start = || {
            scope.spawn(|| loop {
                let next = lock(&work).pop();
                let Some((track, range, file, tags)) = next else {
                    break;
                };
                let result = write(
                    &outcome,
                    track,
                    range.clone(),
                    file,
                    (&tags, cover),
                    cancel,
                    &written,
                );
                let result = result.map_err(|error| error.to_string());
                lock(&saved).push(track_file(track, range, result));
            })
        };
        let running: Vec<_> = (0..workers).map(|_| start()).collect();
        // The report is finished, so only the display hears of this.
        loop {
            // Asked first, so that the last word is always the end, however fast it went.
            let finished = running.iter().all(|worker| worker.is_finished());
            let event = Event::Progress {
                state: State::Finalize,
                done: written.load(Ordering::Relaxed),
                total,
                sector: Lba(0),
                speed: Speed::MAX,
                reread: None,
                reread_left_ms: None,
            };
            let at_ms = report.duration_ms + begin.elapsed().as_millis() as u64;
            sink.event(&TimedEvent { at_ms, event });
            if finished {
                break;
            }
            thread::sleep(PROGRESS);
        }
    });
    let mut saved = saved.into_inner().unwrap_or_else(PoisonError::into_inner);
    saved.sort_by_key(|file| file.track);
    saved
}

const CANCELLED: &str = "cancelled";
/// How often saving tells how far it is (R-U7).
const PROGRESS: Duration = Duration::from_millis(100);
/// Sectors a worker takes at once, less than a second of audio.
const PIECE: usize = 64;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn sectors(range: &Range<Lba>) -> u32 {
    (range.end.0 - range.start.0).max(0) as u32
}

fn track_file(track: &TrackReport, range: Range<Lba>, result: Result<Saved, String>) -> TrackFile {
    let (saved, problem) = match result {
        Ok(saved) => (Some(saved), None),
        Err(problem) => (None, Some(problem)),
    };
    TrackFile {
        track: track.number,
        crc32: saved.as_ref().map(|saved| saved.crc32),
        path: saved.map(|saved| saved.path),
        problem,
        from: range.start,
        to: range.end,
    }
}

/// What the disc itself says about a track.
fn tags_of_disc(report: &RipReport, track: &TrackReport) -> Vec<Tag> {
    let mut tags = Vec::new();
    let structure = report.structure.as_ref();
    if let Some(found) = structure.and_then(|s| s.tracks.iter().find(|t| t.number == track.number))
    {
        if let Some(isrc) = &found.isrc {
            tags.push(("ISRC".to_owned(), isrc.clone()));
        }
        if found.pre_emphasis {
            tags.push(("PRE_EMPHASIS".to_owned(), "1".to_owned()));
        }
    }
    tags
}

fn write(
    outcome: &Mutex<&mut RipOutcome>,
    track: &TrackReport,
    range: Range<Lba>,
    file: PendingFile,
    (tags, cover): (&[Tag], Option<&Cover>),
    cancel: &CancelToken,
    written: &AtomicU32,
) -> io::Result<Saved> {
    let mut encoder = file.encoder(tags, cover)?;
    let mut audio = Vec::new();
    for first in (range.start.0..range.end.0).step_by(PIECE) {
        if cancel.is_cancelled() {
            return Err(io::Error::other(CANCELLED));
        }
        audio.clear();
        {
            let mut outcome = lock(outcome);
            for lba in first..(first + PIECE as i32).min(range.end.0) {
                audio.extend(outcome.sector(Lba(lba))?);
            }
        }
        encoder.write(&audio)?;
        written.fetch_add((audio.len() / SECTOR_BYTES) as u32, Ordering::Relaxed);
    }
    let saved = encoder.finish()?;
    if range == track.range && saved.crc32 != track.crc32 {
        return Err(io::Error::other(
            "the file differs from the result of the rip",
        ));
    }
    Ok(saved)
}
