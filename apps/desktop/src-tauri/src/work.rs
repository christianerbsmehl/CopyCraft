//! The work behind the commands, without Tauri. Runs on a thread of its own.

use std::{
    path::{Path, PathBuf},
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime},
};

use copycraft_core::{Effort, Toc};
use copycraft_drive::{Clock, Speed};
use copycraft_encode::{Cover, Format, Overwrite};
use copycraft_library::Library;
use copycraft_metadata::Naming;
use copycraft_report::Gaps;
use copycraft_rip::{CancelToken, Event, NoVerifier, RepairOrder, State, TimedEvent, Verifier};
use copycraft_session::{
    self as session, keep_folder, keep_naming, kept_album, kept_cover, kept_folder, kept_naming,
    look, online, open_letter, open_simulation, rip_to_files, simulated_front, simulated_names,
    AnyDrive, Earlier, Hardware, Names, Notice, OwnCover, Parts, Request,
};

use crate::angle;
use crate::map::DiscMap;
use crate::spots::Spots;
use crate::view::{
    AlbumView, AngleView, DiscView, DriveView, EarlierChoice, EffortChoice, FormatChoice,
    NamesView, NamingView, PlanView, PlannedFile, Problem, ProblemCode, RepairChoice, RereadView,
    RipNews, RipRequest, RipResult, SettingsView, Source, UnfinishedState, UnfinishedView,
    WarningView,
};

/// R-U7 asks for four a second. A simulated drive could fill the line with thousands.
const PROGRESS: Duration = Duration::from_millis(100);

fn open(source: &Source, hardware: &dyn Hardware) -> Result<(AnyDrive, Box<dyn Clock>), Problem> {
    match source {
        Source::Drive { letter } => open_letter(*letter, hardware),
        Source::Simulated { path } => open_simulation(path),
    }
    .map_err(|error| Problem::new(ProblemCode::CannotOpen, error))
}

pub fn drives(hardware: &dyn Hardware) -> Vec<DriveView> {
    let letters = hardware.letters().into_iter();
    let views = letters.map(|letter| {
        let source = Source::Drive { letter };
        let found = open(&source, hardware).and_then(|(mut drive, _)| {
            look(&mut drive).map_err(|error| Problem::new(ProblemCode::Drive, error))
        });
        let (name, problem) = match found {
            Ok(found) => (Some(found.identity.to_string()), None),
            Err(problem) => (None, Some(problem)),
        };
        DriveView {
            source,
            name,
            problem,
        }
    });
    views.collect()
}

pub fn disc(source: &Source, hardware: &dyn Hardware) -> Result<(Toc, DiscView), Problem> {
    let (mut drive, _) = open(source, hardware)?;
    let found = look(&mut drive).map_err(|error| Problem::new(ProblemCode::Drive, error))?;
    match &found.disc {
        Ok(toc) => Ok((toc.clone(), DiscView::new(&found, toc))),
        Err(error) => Err(Problem::new(ProblemCode::NoDisc, error)),
    }
}

/// Simulated discs do not belong into the library.
fn library_of(source: &Source, library: &Path) -> Option<Library> {
    // One that cannot be read will say so when something is to be kept.
    let found = matches!(source, Source::Drive { .. }) && library.exists();
    found.then(|| Library::open(library).ok()).flatten()
}

/// The album as the owner left it.
pub fn album(source: &Source, disc: &Toc, library: &Path) -> Option<AlbumView> {
    kept_album(&library_of(source, library)?, disc)
        .ok()?
        .map(AlbumView::from)
}

/// Returns why it could not be kept.
pub fn keep_album(source: &Source, disc: &Toc, library: &Path, album: AlbumView) -> Option<String> {
    let Source::Drive { .. } = source else {
        return None;
    };
    let kept = Library::open(library)
        .and_then(|mut library| session::keep_album(&mut library, disc, album.into()));
    kept.err().map(|error| error.to_string())
}

/// What the owner decided about the front.
pub fn own_cover(source: &Source, disc: &Toc, library: &Path) -> Option<OwnCover> {
    kept_cover(&library_of(source, library)?, disc).ok()?
}

/// Returns why it could not be kept.
pub fn keep_cover(
    source: &Source,
    disc: &Toc,
    library: &Path,
    own: Option<&OwnCover>,
) -> Option<String> {
    let Source::Drive { .. } = source else {
        return None;
    };
    let kept =
        Library::open(library).and_then(|mut library| session::keep_cover(&mut library, disc, own));
    kept.err().map(|error| error.to_string())
}

/// The front of an edition. `online` is only called for a real disc.
pub fn front<'a>(
    source: &Source,
    release: Option<&str>,
    online: impl FnOnce() -> Option<&'a Names>,
) -> Result<Option<Cover>, String> {
    let Some(release) = release else {
        return Ok(None);
    };
    let found = match source {
        Source::Simulated { path } => simulated_front(path),
        Source::Drive { .. } => online().map_or(Ok(None), |names| names.front(release)),
    };
    found.map_err(|error| error.to_string())
}

/// What is set once for all discs. Without a readable library the usual.
pub fn settings(library: &Path) -> SettingsView {
    let found = library.exists().then(|| Library::open(library).ok());
    let Some(library) = found.flatten() else {
        return SettingsView::new(None, Naming::default());
    };
    SettingsView::new(
        kept_folder(&library).unwrap_or_default(),
        kept_naming(&library).unwrap_or_default(),
    )
}

/// Returns why they could not be kept.
pub fn keep_settings(
    library: &Path,
    folder: Option<PathBuf>,
    naming: Option<NamingView>,
) -> Option<String> {
    let keep = || {
        let mut library = Library::open(library)?;
        if let Some(folder) = folder {
            keep_folder(&mut library, &folder)?;
        }
        naming.map_or(Ok(()), |naming| keep_naming(&mut library, &naming.into()))
    };
    keep().err().map(|error| error.to_string())
}

fn format(choice: FormatChoice) -> Format {
    match choice {
        FormatChoice::Flac => Format::Flac,
        FormatChoice::Wav => Format::Wav,
    }
}

/// Exactly the files that [`rip`] would write.
pub fn plan(
    folder: &Path,
    disc: &Toc,
    album: AlbumView,
    naming: NamingView,
    choice: FormatChoice,
) -> PlanView {
    // Nothing is typed yet: the names are there, but no place for them.
    let folder_missing = !folder.as_os_str().is_empty() && !folder.is_dir();
    match session::plan(folder, disc, &album.into(), &naming.into(), format(choice)) {
        Ok(files) => {
            let files = files.into_iter().map(|(track, path)| PlannedFile {
                track,
                path: path.strip_prefix(folder).unwrap_or(&path).to_owned(),
            });
            PlanView {
                files: files.collect(),
                folder_missing,
                problem: None,
            }
        }
        Err(error) => PlanView {
            folder_missing,
            problem: Some(error.into()),
            ..PlanView::default()
        },
    }
}

/// `online` is only called for a real disc.
pub fn names<'a>(
    source: &Source,
    disc: &Toc,
    online: impl FnOnce() -> Option<&'a Names>,
) -> NamesView {
    let found = match source {
        Source::Simulated { path } => simulated_names(path, disc),
        Source::Drive { .. } => online().map(|names| names.suggest(disc)),
    };
    match found {
        None => NamesView::Off,
        Some(Ok(found)) => NamesView::from(found),
        Some(Err(error)) => NamesView::Failed {
            detail: error.to_string(),
        },
    }
}

pub fn unfinished(folder: &Path, disc: Option<&Toc>) -> Option<UnfinishedView> {
    let none = UnfinishedView {
        state: UnfinishedState::Unusable,
        tracks: Vec::new(),
        read: 0,
        confirmed: 0,
        saved_at: None,
    };
    let Ok(found) = copycraft_session::unfinished(folder)? else {
        return Some(none);
    };
    let share = |sectors: u32| sectors * 100 / found.info.sectors.max(1);
    let since = found.saved_at.duration_since(SystemTime::UNIX_EPOCH);
    Some(UnfinishedView {
        state: if disc == Some(&found.info.toc) {
            UnfinishedState::Ready
        } else {
            UnfinishedState::OtherDisc
        },
        read: share(found.info.read),
        confirmed: share(found.info.confirmed),
        saved_at: since.ok().map(|time| time.as_secs() as u32),
        tracks: found.info.tracks,
    })
}

/// `library`: the one of the user. Simulated discs do not belong there.
pub fn rip(
    request: &RipRequest,
    cover: Option<Cover>,
    hardware: &dyn Hardware,
    library: Option<&Path>,
    cancel: &CancelToken,
    news: &dyn Fn(RipNews),
) -> Result<(RipResult, Spots), Problem> {
    let (mut drive, clock) = open(&request.source, hardware)?;
    // Without a readable disc the rip itself says what is wrong.
    let found = look(&mut drive).ok();
    let map =
        found.and_then(|found| Some(DiscMap::new(found.disc.as_ref().ok()?, &request.tracks)));
    let real = matches!(request.source, Source::Drive { .. });
    let mut verifier: Box<dyn Verifier> = if real && request.ctdb {
        Box::new(online(library))
    } else {
        Box::new(NoVerifier)
    };
    let (mut library, no_library) = match library.filter(|_| real).map(Library::open) {
        Some(Ok(library)) => (Some(library), None),
        Some(Err(error)) => (None, Some(error.to_string())),
        None => (None, None),
    };
    let job = Request {
        tracks: Some(request.tracks.clone()),
        folder: request.folder.clone(),
        format: format(request.format),
        album: Some(request.album.clone().into()),
        naming: Some(request.naming.clone().into()),
        cover: Some(cover.map_or(OwnCover::Nothing, OwnCover::Picture)),
        gaps: Gaps::Previous,
        overwrite: Overwrite::Refuse,
        effort: match request.effort {
            EffortChoice::Fast => Effort::Fast,
            EffortChoice::Thorough => Effort::Thorough,
            EffortChoice::Persistent => Effort::Persistent,
        },
        repair: match request.repair {
            RepairChoice::First => RepairOrder::First,
            RepairChoice::Last => RepairOrder::Last,
        },
        earlier: match request.earlier {
            EarlierChoice::Refuse => Earlier::Refuse,
            EarlierChoice::Resume => Earlier::Resume,
            EarlierChoice::Discard => Earlier::Discard,
        },
        ..Request::default()
    };
    let mut filter = Filter {
        map,
        last: None,
        search: None,
        searched: 0,
    };
    let mut sink = |event: &TimedEvent| {
        for item in filter.pick(event, Instant::now()).into_iter().flatten() {
            news(item);
        }
    };
    let finished = rip_to_files(
        &job,
        Parts {
            drive: &mut drive,
            clock: &*clock,
            verifier: &mut *verifier,
            sink: &mut sink,
            cancel,
            library: library.as_mut(),
        },
        &mut |notice| {
            news(match notice {
                Notice::Measuring => RipNews::Measuring,
                Notice::NotMeasurable => RipNews::NotMeasurable,
            });
        },
    )?;
    if let Some(map) = &filter.map {
        news(RipNews::Angle {
            angle: angle::find(&map.damaged_sectors()),
        });
    }
    let spots = Spots::new(&finished.report);
    let mut result = RipResult::new(&finished, &spots);
    result.library_problem = result.library_problem.or(no_library);
    Ok((result, spots))
}

/// Picks what the window wants to know.
struct Filter {
    map: Option<DiscMap>,
    last: Option<(State, Instant)>,
    /// Looks for the direction of the damage without holding up the rip.
    search: Option<JoinHandle<Option<AngleView>>>,
    /// Damaged sectors that were known then.
    searched: usize,
}

impl Filter {
    /// The result of the last search. Starts the next one when there is much more damage.
    fn angle(&mut self) -> Option<RipNews> {
        let map = self.map.as_ref()?;
        if self.search.as_ref().is_some_and(JoinHandle::is_finished) {
            let angle = self.search.take()?.join().ok()?;
            return Some(RipNews::Angle { angle });
        }
        let known = map.damage_count();
        if self.search.is_none() && known >= angle::LEAST && 2 * known >= 3 * self.searched {
            self.searched = known;
            let sectors = map.damaged_sectors();
            self.search = Some(std::thread::spawn(move || angle::find(&sectors)));
        }
        None
    }

    fn pick(&mut self, event: &TimedEvent, now: Instant) -> [Option<RipNews>; 3] {
        if let Some(map) = &mut self.map {
            map.event(&event.event);
        }
        let item = match &event.event {
            Event::Finished { .. } => None,
            Event::StateChanged { state } => {
                // By now all damage of the last step is known, so look once more.
                self.searched = 0;
                Some(RipNews::State { state: *state })
            }
            Event::Progress {
                state,
                done,
                total,
                sector,
                speed,
                reread,
                reread_left_ms,
            } => {
                let recent = |&(last, at): &(State, Instant)| {
                    last == *state && now.duration_since(at) < PROGRESS
                };
                if self.last.as_ref().is_some_and(recent) {
                    return [None, None, None];
                }
                self.last = Some((*state, now));
                Some(RipNews::Progress {
                    state: *state,
                    done: *done,
                    total: *total,
                    sector: sector.0,
                    speed: (*speed != Speed::MAX).then_some(speed.0),
                    reread: reread.map(|left| RereadView {
                        round: left.round,
                        places: left.places,
                        sectors: left.sectors,
                    }),
                    seconds_left: reread_left_ms.map(|left| (left / 1000) as u32),
                })
            }
            Event::Warning { warning } => Some(RipNews::Warning {
                warning: WarningView::from(warning),
            }),
            _ => return [None, None, None],
        };
        let map = self.map.as_mut().and_then(DiscMap::news);
        [map, self.angle(), item]
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use copycraft_drive::ScsiTransport;

    use super::*;
    use crate::view::AlbumTrackView;

    struct Nothing;

    impl Hardware for Nothing {
        fn letters(&self) -> Vec<char> {
            Vec::new()
        }

        fn open(&self, _: char) -> io::Result<Box<dyn ScsiTransport>> {
            Err(io::ErrorKind::NotFound.into())
        }
    }

    /// CC-077: the places are exactly the built-in faults.
    #[test]
    fn a_rip_tells_where_the_damage_is() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("cd.toml");
        let disc = "seed = 5\n[disc]\n[[disc.tracks]]\nsectors = 60000\n\
                    [[disc.tracks]]\nsectors = 20000\n[drive]\nc2 = { hit = 1.0 }\n\
                    [[faults]]\nkind = \"stuck\"\nbytes = 2\nfrom = 3000\nto = 3004\n\
                    [[faults]]\nkind = \"stuck\"\nbytes = 2\nfrom = 70000\nto = 70002\n";
        std::fs::write(&path, disc).unwrap();
        let request = RipRequest {
            source: Source::Simulated { path },
            tracks: vec![1, 2],
            folder: folder.path().join("music"),
            format: FormatChoice::Wav,
            effort: EffortChoice::Fast,
            ctdb: false,
            repair: RepairChoice::Last,
            earlier: EarlierChoice::Refuse,
            album: AlbumView::default(),
            cover: None,
            naming: Naming::default().into(),
        };
        let cancel = CancelToken::default();
        let (result, spots) = rip(&request, None, &Nothing, None, &cancel, &|_| ()).unwrap();
        assert_eq!((result.spots, result.first_spot), (2, Some(3000)));
        let second = spots.near(70_001, 0).unwrap();
        assert_eq!((second.track, second.start), (2, 10_000));
        assert_eq!((second.from, second.to), (70_000, 70_002));
        assert_eq!(second.reported, 2);
    }

    /// The preview is what happens.
    #[test]
    fn the_files_are_where_the_preview_said() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("cd.toml");
        let text = "seed = 5\n[disc]\n[[disc.tracks]]\nsectors = 400\n\
                    [[disc.tracks]]\nsectors = 400\n";
        std::fs::write(&path, text).unwrap();
        let source = Source::Simulated { path };
        let (toc, _) = disc(&source, &Nothing).unwrap();
        let track = |number, artist: &str| AlbumTrackView {
            number,
            title: "AC/DC: Live?".into(),
            artist: artist.into(),
            ..AlbumTrackView::default()
        };
        let album = AlbumView {
            title: "CON".into(),
            tracks: vec![track(1, "Ann"), track(2, "Ben")],
            ..AlbumView::default()
        };
        let naming = NamingView::from(Naming::default());
        let music = folder.path().join("music");
        let wav = FormatChoice::Wav;
        let preview = plan(&music, &toc, album.clone(), naming.clone(), wav);
        assert!(preview.folder_missing);
        let first = Path::new("CON_").join("01 Ann - AC-DC - Live.wav");
        assert_eq!(preview.files[0].path, first);

        let request = RipRequest {
            source,
            tracks: vec![1, 2],
            folder: music.clone(),
            format: wav,
            effort: EffortChoice::Fast,
            ctdb: false,
            repair: RepairChoice::Last,
            earlier: EarlierChoice::Refuse,
            album,
            cover: None,
            naming,
        };
        let cancel = CancelToken::default();
        let (result, _) = rip(&request, None, &Nothing, None, &cancel, &|_| ()).unwrap();
        for (planned, done) in preview.files.iter().zip(&result.tracks) {
            let file = music.join(&planned.path);
            assert_eq!(done.file.as_ref(), Some(&file));
            assert!(file.is_file());
        }
    }

    #[test]
    fn folder_and_scheme_survive_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let library = folder.path().join("library.sqlite");
        let usual = settings(&library);
        assert_eq!((&usual.folder, &usual.naming), (&None, &usual.usual));
        assert!(!library.exists());
        let naming = NamingView {
            scheme: "{title}".into(),
            ..usual.naming
        };
        assert_eq!(keep_settings(&library, None, Some(naming.clone())), None);
        assert_eq!(
            keep_settings(&library, Some("D:\\Musik".into()), None),
            None
        );
        let found = settings(&library);
        assert_eq!(found.folder, Some("D:\\Musik".into()));
        assert_eq!(found.naming, naming);
    }

    #[test]
    fn what_was_typed_is_there_again_for_a_real_disc() {
        let folder = tempfile::tempdir().unwrap();
        let library = folder.path().join("library.sqlite");
        let path = folder.path().join("cd.toml");
        std::fs::write(&path, "seed = 5\n[disc]\n[[disc.tracks]]\nsectors = 600\n").unwrap();
        let simulated = Source::Simulated { path };
        let (toc, _) = disc(&simulated, &Nothing).unwrap();
        let typed = |title: &str| AlbumView {
            title: title.into(),
            ..AlbumView::default()
        };

        assert_eq!(keep_album(&simulated, &toc, &library, typed("Tones")), None);
        assert!(!library.exists());
        let real = Source::Drive { letter: 'D' };
        assert_eq!(album(&real, &toc, &library), None);
        assert_eq!(keep_album(&real, &toc, &library, typed(" Tones ")), None);
        assert_eq!(album(&real, &toc, &library), Some(typed("Tones")));
        assert_eq!(album(&simulated, &toc, &library), None);
        // Emptied by hand: forgotten.
        assert_eq!(keep_album(&real, &toc, &library, typed("")), None);
        assert_eq!(album(&real, &toc, &library), None);

        // The same with the picture.
        let icon = include_bytes!("../icons/32x32.png");
        let own = OwnCover::Picture(Cover::new(icon.to_vec()).unwrap());
        for own in [own, OwnCover::Nothing] {
            assert_eq!(keep_cover(&simulated, &toc, &library, Some(&own)), None);
            assert_eq!(own_cover(&simulated, &toc, &library), None);
            assert_eq!(keep_cover(&real, &toc, &library, Some(&own)), None);
            assert_eq!(own_cover(&real, &toc, &library), Some(own));
        }
        assert_eq!(keep_cover(&real, &toc, &library, None), None);
        assert_eq!(own_cover(&real, &toc, &library), None);

        std::fs::write(&library, "no library".repeat(200)).unwrap();
        assert!(keep_album(&real, &toc, &library, typed("Tones")).is_some());
    }
}
