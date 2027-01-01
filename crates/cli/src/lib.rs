//! Command line of CopyCraft. A library, so that tests can run commands without a process.

mod args;
mod show;

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

use copycraft_drive::{Clock, DriveProfile};
use copycraft_encode::{Cover, Overwrite};
use copycraft_library::Library;
use copycraft_metadata::{Album, Naming};
use copycraft_report::Gaps;
use copycraft_rip::{CancelToken, Failure, RipReport, RipStatus, TrackStatus, Verifier};
pub use copycraft_session::Hardware;
use copycraft_session::{
    keep_measurement, look, measure, open_letter, open_simulation, rip_to_files, AnyDrive, Earlier,
    Finished, Found, Notice, OwnCover, Parts, Request, SessionError, TrackFile,
};
use serde::Serialize;
use serde_json::json;

use args::{Args, Command};

/// Version of the JSON output.
pub const OUTPUT_SCHEMA: u32 = 1;

/// The exit codes of docs/spec.md, R-C1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Exit {
    /// Done; for a rip: confirmed by a database.
    Done = 0,
    Unverified = 1,
    Uncertain = 2,
    Usage = 3,
    Drive = 4,
    Cancelled = 5,
}

/// The world around a command.
pub struct Io<'a> {
    pub hardware: &'a dyn Hardware,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
    pub cancel: &'a CancelToken,
    pub verifier: &'a mut dyn Verifier,
    /// The library of the user. Never for simulated drives.
    pub library: Option<&'a Path>,
}

struct Problem {
    exit: Exit,
    text: String,
}

impl Problem {
    fn usage(text: impl ToString) -> Self {
        Self {
            exit: Exit::Usage,
            text: text.to_string(),
        }
    }
}

impl Problem {
    fn drive(text: impl ToString) -> Self {
        Self {
            exit: Exit::Drive,
            text: text.to_string(),
        }
    }
}

impl From<SessionError> for Problem {
    fn from(error: SessionError) -> Self {
        let hint = match &error {
            SessionError::Unfinished(_) => {
                ". Go on with it with --resume or delete it with --overwrite"
            }
            _ => "",
        };
        let exit = match &error {
            SessionError::Cancelled => Exit::Cancelled,
            SessionError::Drive(_) => Exit::Drive,
            SessionError::Probe(probe) => match probe {
                copycraft_drive::ProbeError::DiscTooShort => Exit::Usage,
                _ => Exit::Drive,
            },
            SessionError::NoSuchTrack(_)
            | SessionError::NoAudio
            | SessionError::ForeignProfile(_)
            | SessionError::ImpossibleProfile(_)
            | SessionError::Unfinished(_)
            | SessionError::NothingToResume(_)
            | SessionError::Saved(_)
            | SessionError::OtherDisc
            | SessionError::OtherDrive(_)
            | SessionError::Scheme(_)
            | SessionError::Output(_) => Exit::Usage,
        };
        Self {
            exit,
            text: format!("{error}{hint}"),
        }
    }
}

/// What a command found out: the exit code, text and JSON.
struct Answer {
    exit: Exit,
    text: String,
    json: serde_json::Value,
}

/// Whether the command may ask databases about the disc: only for a rip of a real one, and only if
/// the user does not object.
pub fn may_ask(args: &[String]) -> bool {
    args::parse(args).is_ok_and(|args| args.online)
}

/// Runs one command. Output that nobody takes is no reason to fail.
pub fn run(args: &[String], mut io: Io<'_>) -> Exit {
    let as_json = args.iter().any(|arg| arg == "--json");
    let result = args::parse(args)
        .map_err(|text| Problem::usage(format!("{text}\nTry 'copycraft --help'.")))
        .and_then(|args| perform(&args, &mut io, as_json));
    let (exit, mut json) = match result {
        Ok(answer) => {
            if !as_json {
                let _ = write!(io.out, "{}", answer.text);
            }
            (answer.exit, answer.json)
        }
        Err(problem) => {
            if !as_json {
                let _ = writeln!(io.err, "copycraft: {}", problem.text);
            }
            (problem.exit, json!({ "error": problem.text }))
        }
    };
    if as_json {
        json["schema"] = OUTPUT_SCHEMA.into();
        json["result"] = json!(exit);
        json["exit_code"] = (exit as u8).into();
        let _ = writeln!(io.out, "{json}");
    }
    let _ = io.out.flush();
    exit
}

fn perform(args: &Args, io: &mut Io<'_>, quiet: bool) -> Result<Answer, Problem> {
    let done = |text: String, json| Answer {
        exit: Exit::Done,
        text,
        json,
    };
    match &args.command {
        Command::Help => Ok(done(args::HELP.into(), json!({ "help": args::HELP }))),
        Command::Version => {
            let version = env!("CARGO_PKG_VERSION");
            Ok(done(
                format!("copycraft {version}\n"),
                json!({ "version": version }),
            ))
        }
        Command::Drives => {
            if args.simulate.is_none() && args.drive.is_none() {
                return list(io.hardware);
            }
            let (mut drive, _) = open(args, io.hardware)?;
            let found = look(&mut drive).map_err(SessionError::from)?;
            let simulated = args.simulate.is_some();
            Ok(done(
                show::drive(args.drive, &found, simulated),
                json!({ "drives": [entry(args.drive, &found, simulated)] }),
            ))
        }
        Command::Probe { save } => {
            if let Some(path) = save.as_ref().filter(|p| !args.overwrite && p.exists()) {
                return Err(Problem::usage(format!("already there: {}", path.display())));
            }
            let library = open_library(args, io, quiet)?;
            let (mut drive, clock) = open(args, io.hardware)?;
            if !quiet {
                let _ = writeln!(io.err, "{}", show::notice(Notice::Measuring));
            }
            let mut profile = measure(&mut drive, &*clock, io.cancel)?;
            let mut problem = None;
            if let Some(mut library) = library {
                match keep_measurement(&mut library, profile.clone()) {
                    Ok(kept) => profile = kept,
                    Err(error) => problem = Some(error.to_string()),
                }
            }
            if let Some(problem) = problem.as_ref().filter(|_| !quiet) {
                let _ = writeln!(io.err, "{}", show::not_remembered(problem));
            }
            if let Some(path) = save {
                save_profile(path, &profile, args.overwrite).map_err(|error| {
                    Problem::usage(format!("cannot write {}: {error}", path.display()))
                })?;
            }
            Ok(done(
                show::profile(&profile),
                json!({ "profile": profile, "library_problem": problem }),
            ))
        }
        Command::Rip {
            folder,
            tracks,
            profile,
            offset,
            effort,
            reread_limit,
            repair,
            format,
            gaps,
            resume,
            scheme,
            names,
            cover,
        } => {
            if *gaps == Gaps::Omit && !quiet {
                let warning = "Warning: what is in the pauses between the tracks is lost";
                let _ = writeln!(io.err, "{warning}");
            }
            let request = Request {
                tracks: tracks.clone(),
                folder: folder.clone(),
                overwrite: if args.overwrite {
                    Overwrite::Replace
                } else {
                    Overwrite::Refuse
                },
                effort: *effort,
                reread_limit: *reread_limit,
                repair: *repair,
                format: *format,
                gaps: *gaps,
                profile: profile.as_deref().map(load_profile).transpose()?,
                offset: *offset,
                earlier: match (resume, args.overwrite) {
                    (true, _) => Earlier::Resume,
                    (false, true) => Earlier::Discard,
                    (false, false) => Earlier::Refuse,
                },
                album: (!names).then(Album::default),
                naming: scheme.as_ref().map(|scheme| Naming {
                    scheme: scheme.clone(),
                    various: scheme.clone(),
                    ..Naming::default()
                }),
                cover: match cover {
                    Some(path) => Some(OwnCover::Picture(load_cover(path)?)),
                    None => (!names).then_some(OwnCover::Nothing),
                },
            };
            let mut library = open_library(args, io, quiet)?;
            let (mut drive, clock) = open(args, io.hardware)?;
            let err = std::cell::RefCell::new(&mut *io.err);
            let mut progress = show::Progress::default();
            let mut sink = |event: &_| {
                if let Some(line) = progress.line(event).filter(|_| !quiet) {
                    let _ = writeln!(err.borrow_mut(), "{line}");
                }
            };
            let finished = rip_to_files(
                &request,
                Parts {
                    drive: &mut drive,
                    clock: &*clock,
                    verifier: io.verifier,
                    sink: &mut sink,
                    cancel: io.cancel,
                    library: library.as_mut(),
                },
                &mut |notice| {
                    if !quiet {
                        let _ = writeln!(err.borrow_mut(), "{}", show::notice(notice));
                    }
                },
            )?;
            let Finished {
                report,
                files,
                texts,
                cover,
                rip,
                library_problem,
                unfinished,
            } = &finished;
            if let Some(problem) = library_problem.as_ref().filter(|_| !quiet) {
                let _ = writeln!(io.err, "{}", show::not_remembered(problem));
            }
            let cover_problem = cover.as_ref().and_then(|cover| cover.as_ref().err());
            if let Some(problem) = cover_problem.filter(|_| !quiet) {
                let _ = writeln!(io.err, "Warning: the cover was not written: {problem}");
            }
            Ok(Answer {
                exit: match rate(report, files, io.cancel.is_cancelled()) {
                    Exit::Done | Exit::Unverified if texts.is_err() || cover_problem.is_some() => {
                        Exit::Uncertain
                    }
                    exit => exit,
                },
                text: show::result(report, files, texts)
                    + if *unfinished { show::GO_ON } else { "" },
                json: json!({
                    "files": files,
                    "texts": texts.as_ref().ok(),
                    "log_problem": texts.as_ref().err(),
                    "cover": cover.as_ref().and_then(|cover| cover.as_ref().ok()),
                    "cover_problem": cover_problem,
                    "rip": rip.map(|rip| rip.0),
                    "library_problem": library_problem,
                    "unfinished": unfinished,
                    "report": report,
                }),
            })
        }
    }
}

/// A library the user named has to work. The usual one is worth a warning, not a rip.
fn open_library(args: &Args, io: &mut Io<'_>, quiet: bool) -> Result<Option<Library>, Problem> {
    if let Some(path) = &args.library {
        let library = Library::open(path);
        return library
            .map(Some)
            .map_err(|error| Problem::usage(format!("{}: {error}", path.display())));
    }
    let usual = io.library.filter(|_| args.simulate.is_none());
    Ok(usual.and_then(|path| match Library::open(path) {
        Ok(library) => Some(library),
        Err(error) => {
            if !quiet {
                let _ = writeln!(io.err, "{}", show::not_remembered(&error.to_string()));
            }
            None
        }
    }))
}

/// The simulated drive, the one that was asked for, or the only one there is.
fn open(args: &Args, hardware: &dyn Hardware) -> Result<(AnyDrive, Box<dyn Clock>), Problem> {
    if let Some(path) = &args.simulate {
        return open_simulation(path).map_err(Problem::usage);
    }
    let letter = match (args.drive, hardware.letters().as_slice()) {
        (Some(letter), _) | (None, &[letter]) => letter,
        (None, []) => return Err(Problem::drive(NO_DRIVE)),
        (None, all) => {
            let all: Vec<_> = all.iter().map(|letter| format!("{letter}:")).collect();
            let all = all.join(", ");
            return Err(Problem::usage(format!(
                "which drive? --drive takes one of {all}"
            )));
        }
    };
    open_letter(letter, hardware).map_err(Problem::drive)
}

const NO_DRIVE: &str = "no CD drive found; one needs a drive letter in Windows";

fn entry(letter: Option<char>, found: &Found, simulated: bool) -> serde_json::Value {
    json!({
        "drive": letter,
        "identity": found.identity,
        "simulated": simulated,
        "toc": found.disc.as_ref().ok(),
        "problem": found.disc.as_ref().err().map(ToString::to_string),
    })
}

/// All drives of the computer. One that cannot be opened is listed with the reason.
fn list(hardware: &dyn Hardware) -> Result<Answer, Problem> {
    let letters = hardware.letters();
    if letters.is_empty() {
        return Err(Problem::drive(NO_DRIVE));
    }
    let (mut text, mut entries, mut usable) = (String::new(), Vec::new(), false);
    for letter in letters {
        let found = open_letter(letter, hardware)
            .map_err(|error| error.to_string())
            .and_then(|(mut drive, _)| {
                look(&mut drive).map_err(|error| format!("drive {letter}: {error}"))
            });
        match found {
            Ok(found) => {
                usable = true;
                text += &show::drive(Some(letter), &found, false);
                entries.push(entry(Some(letter), &found, false));
            }
            Err(problem) => {
                text += &format!("{letter}:  {problem}\n");
                entries.push(json!({ "drive": letter, "problem": problem }));
            }
        }
    }
    Ok(Answer {
        exit: if usable { Exit::Done } else { Exit::Drive },
        text,
        json: json!({ "drives": entries }),
    })
}

fn load_profile(path: &Path) -> Result<DriveProfile, Problem> {
    let text = fs::read_to_string(path)
        .map_err(|error| Problem::usage(format!("cannot read {}: {error}", path.display())))?;
    serde_json::from_str(&text)
        .map_err(|error| Problem::usage(format!("{} is no profile: {error}", path.display())))
}

fn load_cover(path: &Path) -> Result<Cover, Problem> {
    let bytes = fs::read(path)
        .map_err(|error| Problem::usage(format!("cannot read {}: {error}", path.display())))?;
    Cover::new(bytes).map_err(|error| Problem::usage(format!("{}: {error}", path.display())))
}

fn save_profile(path: &Path, profile: &DriveProfile, overwrite: bool) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true);
    if overwrite {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    let mut file = options.open(path)?;
    serde_json::to_writer_pretty(&mut file, profile)?;
    writeln!(file)
}

/// The worst thing that happened decides.
fn rate(report: &RipReport, files: &[TrackFile], cancelled: bool) -> Exit {
    match &report.status {
        RipStatus::Aborted => return Exit::Cancelled,
        RipStatus::Failed(Failure::Storage { .. }) => return Exit::Uncertain,
        RipStatus::Failed(Failure::NoAudio) => return Exit::Usage,
        RipStatus::Failed(_) => return Exit::Drive,
        RipStatus::Completed => {}
    }
    if cancelled && files.iter().any(|file| file.path.is_none()) {
        return Exit::Cancelled;
    }
    if files.iter().any(|file| file.path.is_none()) {
        return Exit::Uncertain;
    }
    let worst = report.tracks.iter().map(|track| track.status).min();
    match worst {
        Some(TrackStatus::Confirmed | TrackStatus::ConfirmedAfterRepair) => Exit::Done,
        Some(TrackStatus::Unverified) => Exit::Unverified,
        Some(TrackStatus::Uncertain | TrackStatus::Incomplete) | None => Exit::Uncertain,
    }
}
