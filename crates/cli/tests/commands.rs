//! Every command and every exit code, on simulated drives.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};

use copycraft_cli::{run, Exit, Hardware, Io};
use copycraft_core::Lba;
use copycraft_drive::ScsiTransport;
use copycraft_drive_sim::{Disc, SimDrive};
use copycraft_library::Library;
use copycraft_metadata::{Album, AlbumTrack, Naming};
use copycraft_rip::{
    replay_grades, CancelToken, NoVerifier, TimedEvent, TrackCheck, TrackVerdict, Verifier,
    VerifyRequest,
};
use copycraft_session::OwnCover;
use serde_json::Value;
use tempfile::TempDir;

const DISC: &str = r#"
seed = 5
[disc]
outside = "noise"
[[disc.tracks]]
sectors = 400
[[disc.tracks]]
sectors = 300
[[disc.tracks]]
sectors = 500
[drive]
offset = 30
overread_in = "data"
overread_out = "data"
"#;

/// What a measurement of the drive in `DISC` would give.
const PROFILE: &str = r#"{
    "identity": {"vendor": "COPYCRFT", "model": "SIMULATED DRIVE", "firmware": "1.00"},
    "accurate_stream": true, "cache_sectors": 0, "offset": 30,
    "overread_in": true, "overread_out": true, "speeds": [4, 8, 16, 24, 40]
}"#;

struct Desk {
    folder: TempDir,
    hardware: Bench,
    /// The usual library of the made-up computer.
    library: Option<PathBuf>,
}

/// The drives of a made-up computer, each with the same disc. Tests never touch a real one.
#[derive(Default)]
struct Bench {
    letters: Vec<char>,
    /// Windows refuses this one.
    refused: Option<char>,
}

impl Hardware for Bench {
    fn letters(&self) -> Vec<char> {
        self.letters.clone()
    }

    fn open(&self, letter: char) -> io::Result<Box<dyn ScsiTransport>> {
        assert!(self.letters.contains(&letter));
        if self.refused == Some(letter) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Box::new(SimDrive::from_toml(DISC).unwrap()))
    }
}

struct Done {
    exit: Exit,
    out: String,
    err: String,
}

impl Desk {
    fn new(disc: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("cd.toml"), disc).unwrap();
        fs::write(folder.path().join("profile.json"), PROFILE).unwrap();
        Self {
            folder,
            hardware: Bench::default(),
            library: None,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// `@name` stands for a file in the folder of the test.
    fn args(&self, line: &str) -> Vec<String> {
        line.split_whitespace()
            .map(|word| match word.strip_prefix('@') {
                Some(name) => self.path(name).to_string_lossy().into_owned(),
                None => word.to_owned(),
            })
            .collect()
    }

    fn run_with(&self, line: &str, cancel: &CancelToken, verifier: &mut dyn Verifier) -> Done {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let exit = run(
            &self.args(line),
            Io {
                out: &mut out,
                err: &mut err,
                cancel,
                hardware: &self.hardware,
                verifier,
                library: self.library.as_deref(),
            },
        );
        Done {
            exit,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }

    fn run(&self, line: &str) -> Done {
        self.run_with(line, &CancelToken::default(), &mut NoVerifier)
    }

    /// The audio files of a rip, without its log and CUE sheet.
    fn tracks(&self) -> Vec<String> {
        let mut names = self.files("music");
        names.retain(|name| !name.starts_with("Rip") && !name.starts_with("CopyCraft."));
        names
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    fn files(&self, name: &str) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.path(name)) else {
            return Vec::new();
        };
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

const RIP: &str = "rip --simulate @cd.toml --profile @profile.json --out @music --format wav";

fn disc(text: &str) -> Disc {
    SimDrive::from_toml(text).unwrap().disc()
}

fn assert_track(path: &Path, disc: &Disc, sectors: std::ops::Range<i32>) {
    let truth: Vec<u8> = sectors.flat_map(|lba| disc.sector(lba)).collect();
    assert!(fs::read(path).unwrap()[44..] == truth, "{}", path.display());
}

/// Knows the disc: what a database would say if others had read it without errors.
struct Oracle(Disc);

impl Verifier for Oracle {
    fn verify(&mut self, request: VerifyRequest<'_>) -> Vec<TrackCheck> {
        let mut checks = Vec::new();
        for track in request.toc.tracks() {
            let range = request.toc.track_range(track.number).unwrap();
            let same = (range.start.0..range.end.0)
                .all(|lba| request.audio.sector(Lba(lba)) == self.0.sector(lba));
            let source = "oracle".to_owned();
            checks.push(TrackCheck {
                track: track.number,
                verdict: if same {
                    TrackVerdict::Match { source, count: 9 }
                } else {
                    TrackVerdict::Mismatch { source }
                },
                covered: range,
            });
        }
        checks
    }
}

#[test]
fn a_clean_disc_is_read_bit_by_bit_but_not_verified() {
    let desk = Desk::new(DISC);
    let done = desk.run(RIP);
    assert_eq!(done.exit, Exit::Unverified, "{}{}", done.out, done.err);
    let files = ["Track 01.wav", "Track 02.wav", "Track 03.wav"];
    assert_eq!(desk.tracks(), files);
    let disc = disc(DISC);
    for (name, range) in files.iter().zip([0..400, 400..700, 700..1200]) {
        assert_track(&desk.path("music").join(name), &disc, range);
    }
    assert!(done
        .out
        .contains("Track 02  not verified, read equal several times"));
    assert!(done.err.contains("First pass: 80 %"), "{}", done.err);
}

#[test]
fn a_database_makes_it_exit_0() {
    let desk = Desk::new(DISC);
    let mut oracle = Oracle(disc(DISC));
    let done = desk.run_with(RIP, &CancelToken::default(), &mut oracle);
    assert_eq!(done.exit, Exit::Done, "{}{}", done.out, done.err);
    assert!(done.out.contains("Track 01  confirmed"));
}

#[test]
fn only_the_chosen_tracks_are_written() {
    let desk = Desk::new(DISC);
    let done = desk.run(&format!("{RIP} --tracks 1,3 --json"));
    assert_eq!(done.exit, Exit::Unverified);
    assert_eq!(desk.tracks(), ["Track 01.wav", "Track 03.wav"]);
    assert_track(&desk.path("music/Track 03.wav"), &disc(DISC), 700..1200);
    assert!(done.err.is_empty());
    let json: Value = serde_json::from_str(&done.out).unwrap();
    assert_eq!(json["schema"], 1);
    assert_eq!(json["result"], "unverified");
    assert_eq!(json["exit_code"], 1);
    assert_eq!(json["files"][1]["track"], 3);
    assert_eq!(json["report"]["tracks"][1]["status"], "unverified");
}

#[test]
fn damage_is_exit_2_and_named_with_its_place() {
    let damaged = format!("{DISC}\n[[faults]]\nfrom = 475\nto = 477\nkind = \"unreadable\"\n");
    let desk = Desk::new(&damaged);
    let done = desk.run(RIP);
    assert_eq!(done.exit, Exit::Uncertain, "{}{}", done.out, done.err);
    assert!(done.out.contains("Track 02  incomplete"), "{}", done.out);
    assert!(done.out.contains("missing: "), "{}", done.out);
    assert!(
        done.err
            .contains("Rereading damaged places: round 1, 1 place with "),
        "{}",
        done.err
    );
    assert_eq!(desk.tracks().len(), 3);
}

#[test]
fn a_file_in_the_way_stops_the_rip_before_it_starts() {
    let desk = Desk::new(DISC);
    fs::create_dir(desk.path("music")).unwrap();
    fs::write(desk.path("music/Track 02.wav"), "mine").unwrap();
    let done = desk.run(RIP);
    assert_eq!(done.exit, Exit::Usage);
    assert!(done.err.contains("already there: "), "{}", done.err);
    assert!(!done.err.contains("pass"), "{}", done.err);
    assert_eq!(desk.tracks(), ["Track 02.wav"]);
    assert_eq!(fs::read(desk.path("music/Track 02.wav")).unwrap(), b"mine");
    // Other tracks are not in its way.
    assert_eq!(
        desk.run(&format!("{RIP} --tracks 1")).exit,
        Exit::Unverified
    );
    let done = desk.run(&format!("{RIP} --overwrite"));
    assert_eq!(done.exit, Exit::Unverified);
    assert_track(&desk.path("music/Track 02.wav"), &disc(DISC), 400..700);
}

#[test]
fn mistakes_are_exit_3_and_leave_nothing_behind() {
    let desk = Desk::new(DISC);
    let write = |name: &str, text: &str| fs::write(desk.path(name), text).unwrap();
    write("bad.toml", "disc = 1");
    write("bad.json", "{");
    write("foreign.json", &PROFILE.replace("1.00", "2.00"));
    write(
        "huge.json",
        &PROFILE.replace("\"cache_sectors\": 0", "\"cache_sectors\": 4000000000"),
    );
    write(
        "far.json",
        &PROFILE.replace("\"offset\": 30", "\"offset\": -2147483648"),
    );
    write("data.toml", "[disc]\n[[disc.tracks]]\ndata = true");
    for (line, part) in [
        ("burn", "unknown command"),
        ("rip --simulate @none.toml --out @music", "cannot read"),
        (
            "rip --simulate @bad.toml --out @music",
            "invalid simulation file",
        ),
        ("rip --simulate @data.toml --out @music", "no audio tracks"),
        (
            "rip --simulate @cd.toml --out @music --profile @bad.json",
            "is no profile",
        ),
        (
            "rip --simulate @cd.toml --out @music --profile @foreign.json",
            "another drive",
        ),
        (
            "rip --simulate @cd.toml --out @music --profile @huge.json",
            "cache_sectors",
        ),
        (
            "rip --simulate @cd.toml --out @music --profile @far.json",
            "offset",
        ),
        (
            "rip --simulate @cd.toml --out @music --offset -2147483648",
            "offset",
        ),
        (
            "rip --simulate @cd.toml --out @music --tracks 4",
            "no audio track 4",
        ),
        ("rip --simulate @cd.toml --out @cd.toml", "cannot write"),
        ("probe --simulate @cd.toml", "at least ten minutes"),
        (
            "probe --simulate @cd.toml --save @profile.json",
            "already there",
        ),
    ] {
        let done = desk.run(line);
        assert_eq!(done.exit, Exit::Usage, "{line}: {}", done.err);
        assert!(done.err.contains(part), "{line}: {}", done.err);
        assert!(done.out.is_empty(), "{line}");
        let done = desk.run(&format!("{line} --json"));
        let json: Value = serde_json::from_str(&done.out).unwrap();
        assert_eq!(json["exit_code"], 3);
        assert!(json["error"].as_str().unwrap().contains(part), "{json}");
    }
    assert!(desk.tracks().is_empty());
}

#[test]
fn a_disc_the_drive_cannot_read_is_exit_4_and_says_so() {
    let fault = "[[faults]]\nfrom = -150\nto = 5000\nkind = \"unreadable\"\n";
    let desk = Desk::new(&format!("{DISC}\n{fault}"));
    let done = desk.run(RIP);
    assert_eq!(done.exit, Exit::Drive, "{}{}", done.out, done.err);
    let said = "Failed: the drive cannot read this disc";
    assert!(done.out.contains(said), "{}", done.out);
    assert!(desk.tracks().is_empty());
}

#[test]
fn a_failing_drive_is_exit_4() {
    let gone = format!("{DISC}\n[[events]]\nafter_commands = 60\nkind = \"disconnected\"\n");
    let desk = Desk::new(&gone);
    let done = desk.run(RIP);
    assert_eq!(done.exit, Exit::Drive, "{}{}", done.out, done.err);
    assert!(done.out.contains("Failed: "), "{}", done.out);
    let done = desk.run("rip");
    assert_eq!(done.exit, Exit::Drive);
    assert!(done.err.contains("no CD drive found"));
}

/// Presses Ctrl+C when a certain text is written.
struct Presses<'a>(&'a str, &'a CancelToken);

impl Write for Presses<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if String::from_utf8_lossy(bytes).contains(self.0) {
            self.1.cancel();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn ctrl_c_is_exit_5_and_leaves_no_files() {
    let long = "[disc]\n[[disc.tracks]]\nsectors = 45000";
    for (disc, line, moment) in [
        (DISC, RIP, "First pass"),
        (DISC, RIP, "Second pass"),
        (long, "rip --simulate @cd.toml --out @music", "Measuring"),
        (long, "probe --simulate @cd.toml", "Measuring"),
    ] {
        let desk = Desk::new(disc);
        let cancel = CancelToken::default();
        let exit = run(
            &desk.args(line),
            Io {
                out: &mut io::sink(),
                err: &mut Presses(moment, &cancel),
                cancel: &cancel,
                hardware: &desk.hardware,
                verifier: &mut NoVerifier,
                library: None,
            },
        );
        assert_eq!(exit, Exit::Cancelled, "{line}, {moment}");
        assert!(desk.tracks().is_empty(), "{line}, {moment}");
        // Once the disc was read, the log says how far it came.
        if moment == "Measuring" {
            assert!(desk.files("music").is_empty());
        } else {
            // What was read is there for --resume.
            let left = ["CopyCraft.unfinished", "CopyCraft.unfinished.state"];
            assert_eq!(
                desk.files("music"),
                [&left[..], &["Rip.json", "Rip.log"]].concat()
            );
            let log = desk.text("music/Rip.log");
            assert!(log.contains("The rip was cancelled."), "{log}");
            assert_replays(&desk);
        }
    }
}

impl Desk {
    /// Presses Ctrl+C at a certain moment.
    fn interrupt(&self, line: &str, moment: &str) -> Exit {
        let cancel = CancelToken::default();
        run(
            &self.args(line),
            Io {
                out: &mut io::sink(),
                err: &mut Presses(moment, &cancel),
                cancel: &cancel,
                hardware: &self.hardware,
                verifier: &mut NoVerifier,
                library: None,
            },
        )
    }
}

#[test]
fn an_interrupted_rip_goes_on() {
    let desk = Desk::new(DISC);
    let line = format!("{RIP} --tracks 1,3");
    let resume = "rip --simulate @cd.toml --out @music --resume --format wav";
    let done = desk.run(resume);
    assert_eq!(done.exit, Exit::Usage);
    assert!(done.err.contains("no interrupted rip"), "{}", done.err);
    assert!(desk.files("music").is_empty());

    assert_eq!(desk.interrupt(&line, "First pass"), Exit::Cancelled);
    // A program that was killed leaves its reserved files as well.
    fs::write(desk.path("music/.copycraft-abc123.part"), "").unwrap();
    // Nobody deletes it by accident.
    let done = desk.run(&line);
    assert_eq!(done.exit, Exit::Usage);
    assert!(done.err.contains("--resume"), "{}", done.err);
    // Another disc has no business here.
    let own = fs::read_to_string(desk.path("cd.toml")).unwrap();
    fs::write(desk.path("cd.toml"), own.replace("= 400", "= 401")).unwrap();
    let done = desk.run(resume);
    assert_eq!(done.exit, Exit::Usage);
    assert!(done.err.contains("another disc"), "{}", done.err);
    fs::write(desk.path("cd.toml"), own).unwrap();

    // Interrupted once more, then to the end.
    assert_eq!(desk.interrupt(resume, "Second pass"), Exit::Cancelled);
    let done = desk.run(resume);
    assert_eq!(done.exit, Exit::Unverified, "{}{}", done.out, done.err);
    assert!(!done.err.contains("First pass"), "{}", done.err);
    assert!(done.err.contains("Finishing: "), "{}", done.err);
    assert_eq!(desk.tracks(), ["Track 01.wav", "Track 03.wav"]);
    assert_track(&desk.path("music/Track 03.wav"), &disc(DISC), 700..1200);
    let left = desk.files("music");
    let left: Vec<_> = left
        .iter()
        .filter(|name| name.contains("unfinished") || name.contains(".part"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn an_interrupted_rip_can_be_given_up() {
    let desk = Desk::new(DISC);
    assert_eq!(desk.interrupt(RIP, "Second pass"), Exit::Cancelled);
    let done = desk.run(&format!("{RIP} --overwrite"));
    assert_eq!(done.exit, Exit::Unverified, "{}{}", done.out, done.err);
    let left = desk.files("music");
    assert!(!left.iter().any(|n| n.contains("unfinished")), "{left:?}");
}

#[test]
fn a_damaged_state_is_named() {
    let desk = Desk::new(DISC);
    assert_eq!(desk.interrupt(RIP, "Second pass"), Exit::Cancelled);
    let state = desk.path("music/CopyCraft.unfinished.state");
    let mut bytes = fs::read(&state).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    fs::write(&state, &bytes).unwrap();
    let done = desk.run("rip --simulate @cd.toml --out @music --resume");
    assert_eq!(done.exit, Exit::Usage);
    assert!(done.err.contains("damaged"), "{}", done.err);
    assert_eq!(fs::read(&state).unwrap(), bytes);
}

#[test]
fn a_measured_profile_serves_later_rips() {
    let text = DISC.replace("sectors = 500", "sectors = 45000");
    let desk = Desk::new(&text);
    let done = desk.run("probe --simulate @cd.toml --save @mine.json");
    assert_eq!(done.exit, Exit::Done, "{}", done.err);
    assert!(done.out.contains("Accurate stream:  yes"), "{}", done.out);
    let line = "rip --simulate @cd.toml --out @music --tracks 1-2 --profile @mine.json --offset 30 --format wav";
    let done = desk.run(line);
    assert_eq!(done.exit, Exit::Unverified, "{}{}", done.out, done.err);
    assert_track(&desk.path("music/Track 02.wav"), &disc(&text), 400..700);
}

#[test]
fn without_a_profile_the_drive_is_measured_or_nothing_is_certain() {
    let desk = Desk::new(DISC);
    let done = desk.run("rip --simulate @cd.toml --out @music --offset 30");
    assert_eq!(done.exit, Exit::Uncertain, "{}{}", done.out, done.err);
    assert!(done.err.contains("too short to measure"), "{}", done.err);
    let long = "seed = 2\n[disc]\n[[disc.tracks]]\nsectors = 45000\n[[disc.tracks]]\nsectors = 200";
    let desk = Desk::new(long);
    let done = desk.run("rip --simulate @cd.toml --out @music --tracks 2");
    assert_eq!(done.exit, Exit::Unverified, "{}{}", done.out, done.err);
    assert!(done.err.contains("Measuring the drive"));
}

#[test]
fn a_drive_is_measured_only_once_and_every_rip_is_remembered() {
    let long = "seed = 2\n[disc]\n[[disc.tracks]]\nsectors = 45000\n[[disc.tracks]]\nsectors = 200";
    let mut desk = Desk::new(long);
    // The usual library is not for simulated drives.
    desk.library = Some(desk.path("usual.sqlite"));
    let line = |folder: &str| {
        format!("rip --simulate @cd.toml --out @{folder} --tracks 2 --library @my.sqlite")
    };
    let first = desk.run(&line("one"));
    assert_eq!(first.exit, Exit::Unverified, "{}{}", first.out, first.err);
    assert!(first.err.contains("Measuring the drive"), "{}", first.err);
    let second = desk.run(&line("two"));
    assert_eq!(
        second.exit,
        Exit::Unverified,
        "{}{}",
        second.out,
        second.err
    );
    assert!(!second.err.contains("Measuring"), "{}", second.err);
    assert!(!desk.path("usual.sqlite").exists());

    let library = Library::open(&desk.path("my.sqlite")).unwrap();
    let rips = library.rips().unwrap();
    assert_eq!(rips.len(), 2);
    assert_eq!(rips[0].folder, desk.path("two"));
    assert_eq!(rips[0].log, Some(desk.path("two").join("Rip.log")));
    let whole = library.rip(rips[1].id).unwrap().unwrap();
    assert_eq!(whole.tracks.len(), 1);
    let file = whole.tracks[0].file.as_ref().unwrap();
    assert!(file.is_absolute() && file.starts_with(desk.path("one")) && file.exists());
    let known = library.profile(&whole.profile.identity).unwrap().unwrap();
    drop(library);

    // Measuring again keeps an offset that somebody found out.
    let mut library = Library::open(&desk.path("my.sqlite")).unwrap();
    let with_offset = copycraft_drive::DriveProfile {
        offset: Some(30),
        ..known
    };
    library.save_profile(&with_offset).unwrap();
    let done = desk.run("probe --simulate @cd.toml --library @my.sqlite");
    assert_eq!(done.exit, Exit::Done, "{}", done.err);
    let kept = library.profile(&with_offset.identity).unwrap();
    assert_eq!(kept, Some(with_offset));
}

#[test]
fn a_cache_that_was_measured_too_small_is_noticed_only_once() {
    let fault = "[[faults]]\nfrom = 475\nto = 477\nkind = \"unreadable\"\n";
    let desk = Desk::new(&format!("{DISC}[drive.cache]\nsectors = 700\n{fault}"));
    let mut profile: copycraft_drive::DriveProfile = serde_json::from_str(PROFILE).unwrap();
    profile.cache_sectors = Some(29);
    let mut library = Library::open(&desk.path("my.sqlite")).unwrap();
    library.save_profile(&profile).unwrap();
    let rip = |folder: &str| {
        desk.run(&format!(
            "rip --simulate @cd.toml --out @{folder} --library @my.sqlite"
        ))
    };
    let first = rip("one");
    assert!(first.err.contains("larger than measured"), "{}", first.err);
    let known = library.profile(&profile.identity).unwrap().unwrap();
    assert!(known.cache_sectors > Some(29), "{known:?}");
    let second = rip("two");
    assert!(
        !second.err.contains("larger than measured"),
        "{}",
        second.err
    );
}

#[test]
fn a_broken_library_costs_no_rip() {
    let mut desk = Desk::new(DISC);
    desk.hardware.letters = vec!['D'];
    let library = desk.path("library.sqlite");
    desk.library = Some(library.clone());
    // Next to a real clock the simulated drive answers as fast as a cache: nothing is certain.
    let done = desk.run("rip --out @good --profile @profile.json --format wav");
    assert_eq!(done.exit, Exit::Uncertain, "{}{}", done.out, done.err);
    assert!(done.err.contains("cache"), "{}", done.err);
    assert!(!done.err.contains("not remembered"), "{}", done.err);
    assert_eq!(Library::open(&library).unwrap().rips().unwrap().len(), 1);

    fs::write(
        &library,
        "no database at all, but long enough to look at".repeat(20),
    )
    .unwrap();
    let done = desk.run("rip --out @music --profile @profile.json --format wav");
    assert_eq!(done.exit, Exit::Uncertain, "{}{}", done.out, done.err);
    assert!(done.err.contains("not remembered"), "{}", done.err);
    assert_eq!(desk.tracks().len(), 3);
    // One that was asked for by name has to work.
    let done = desk.run("rip --out @other --library @library.sqlite");
    assert_eq!(done.exit, Exit::Usage);
    assert!(!desk.path("other").exists());
}

#[test]
fn the_program_itself_passes_everything_on() {
    let desk = Desk::new(DISC);
    let program = |line: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_copycraft"))
            .args(desk.args(line))
            .output()
            .unwrap();
        let out = String::from_utf8(output.stdout).unwrap();
        (output.status.code().unwrap(), out)
    };
    let (code, out) = program("--help");
    assert_eq!(code, 0);
    assert!(out.contains("Usage: copycraft"));
    assert_eq!(program("--version").0, 0);
    let (code, out) = program("drives --simulate @cd.toml");
    assert_eq!(code, 0);
    assert!(out.starts_with("COPYCRFT SIMULATED DRIVE 1.00 (simulated)"));
    assert_eq!(program(RIP).0, 1);
    assert_eq!(program(RIP).0, 3);
    assert_eq!(program("drives --drive DD").0, 3);
}

#[test]
fn checksums_and_peaks_are_those_of_the_files() {
    let text = DISC.replacen(
        "sectors = 400",
        "sectors = 400\ncontent = { tone = { period = 100 } }",
        1,
    );
    let desk = Desk::new(&text);
    let done = desk.run(&format!("{RIP} --json"));
    let json: Value = serde_json::from_str(&done.out).unwrap();
    let mut whole = Vec::new();
    for (n, track) in json["report"]["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let path = desk.path("music").join(format!("Track {:02}.wav", n + 1));
        let audio = fs::read(path).unwrap().split_off(44);
        assert_eq!(track["crc32"], crc32fast::hash(&audio));
        let samples = audio.chunks(2).map(|s| i16::from_le_bytes([s[0], s[1]]));
        let peak = samples.map(|s| i32::from(s).abs()).max().unwrap();
        assert_eq!(track["peak"], peak);
        // The tone goes up to 20000, noise to the limit.
        assert_eq!(peak > 30_000, n > 0, "{peak}");
        whole.extend(audio);
    }
    assert_eq!(json["report"]["disc_crc32"], crc32fast::hash(&whole));
    let done = desk.run(&format!("{RIP} --json --overwrite --tracks 1-2"));
    let json: Value = serde_json::from_str(&done.out).unwrap();
    assert!(json["report"]["disc_crc32"].is_null());
}

#[test]
fn flac_is_the_usual_format_and_says_what_the_disc_says() {
    let text = DISC.replacen(
        "sectors = 400",
        "sectors = 400\nisrc = \"DEA123456789\"\npre_emphasis = true",
        1,
    );
    let desk = Desk::new(&text);
    let line = "rip --simulate @cd.toml --profile @profile.json --out @music";
    let flac = desk.run(&format!("{line} --json"));
    assert_eq!(flac.exit, Exit::Unverified, "{}", flac.out);
    let files = ["Track 01.flac", "Track 02.flac", "Track 03.flac"];
    assert_eq!(desk.tracks(), files);
    let bytes = fs::read(desk.path("music/Track 01.flac")).unwrap();
    let has = |tag: &str| bytes.windows(tag.len()).any(|part| part == tag.as_bytes());
    assert!(has("TRACKNUMBER=1") && has("ISRC=DEA123456789") && has("PRE_EMPHASIS=1"));

    // Encoding takes no time of the drive.
    let wav = desk.run(&format!("{line} --json --format wav"));
    let [flac, wav] = [flac, wav].map(|done| serde_json::from_str::<Value>(&done.out).unwrap());
    assert!(flac["report"]["duration_ms"].as_u64().unwrap() > 0);
    assert_eq!(flac["report"], wav["report"]);
}

/// A library that knows the disc.
fn know(desk: &Desk, album: &Album) {
    let mut library = Library::open(&desk.path("library.sqlite")).unwrap();
    copycraft_session::keep_album(&mut library, disc(DISC).toc(), album.clone()).unwrap();
}

fn known_album() -> Album {
    let track = |number, title: &str, artist: &str| AlbumTrack {
        number,
        title: title.into(),
        artist: artist.into(),
        ..AlbumTrack::default()
    };
    Album {
        title: "AC/DC: Live?".into(),
        artist: "CON".into(),
        tracks: vec![
            track(1, "Überfluss", ""),
            track(2, "夜の音", "Ann; Ben"),
            track(3, "nul", ""),
        ],
        ..Album::default()
    }
}

#[test]
fn a_known_disc_names_and_tags_its_files() {
    let desk = Desk::new(DISC);
    let album = known_album();
    know(&desk, &album);
    let png = include_bytes!("../../../apps/desktop/src-tauri/icons/32x32.png");
    fs::write(desk.path("front"), png).unwrap();
    let line =
        "rip --simulate @cd.toml --profile @profile.json --out @music --library @library.sqlite";
    let done = desk.run(&format!("{line} --cover @front --json"));
    assert_eq!(done.exit, Exit::Unverified, "{}", done.out);
    let folder = "music/CON_/AC-DC - Live";
    assert_eq!(desk.files("music"), ["CON_"]);
    let files = [
        "01 Überfluss.flac",
        "02 夜の音.flac",
        "03 nul.flac",
        "AC-DC - Live.cue",
        "AC-DC - Live.json",
        "AC-DC - Live.log",
        "cover.png",
    ];
    assert_eq!(desk.files(folder), files);

    // What was announced is where the files are.
    let music = desk.path("music");
    let planned = copycraft_session::plan(
        &music,
        disc(DISC).toc(),
        &album,
        &Naming::default(),
        copycraft_encode::Format::Flac,
    );
    let json: Value = serde_json::from_str(&done.out).unwrap();
    for (at, (track, path)) in planned.unwrap().into_iter().enumerate() {
        assert_eq!(json["files"][at]["track"], track);
        assert_eq!(json["files"][at]["path"], path.to_str().unwrap());
        assert!(path.is_file(), "{path:?}");
    }

    // The same picture in the files and beside them.
    assert_eq!(fs::read(desk.path(folder).join("cover.png")).unwrap(), png);
    let bytes = fs::read(desk.path(folder).join(files[1])).unwrap();
    let has = |part: &[u8]| bytes.windows(part.len()).any(|other| other == part);
    assert!(has(png));
    for tag in [
        "TITLE=夜の音",
        "ARTIST=Ann",
        "ARTIST=Ben",
        "ALBUMARTIST=CON",
    ] {
        assert!(has(tag.as_bytes()), "{tag}");
    }
    assert!(has(b"ALBUM=AC/DC: Live?") && has(b"TRACKTOTAL=3"));
    let cue = desk.text(&format!("{folder}/AC-DC - Live.cue"));
    assert!(cue.contains("FILE \"02 夜の音.flac\" WAVE"), "{cue}");
}

#[test]
fn names_can_be_chosen_or_left_out() {
    let desk = Desk::new(DISC);
    know(&desk, &known_album());
    let line = format!("{RIP} --library @library.sqlite");
    let done = desk.run(&format!("{line} --tracks 2,3 --scheme {{track}}/{{title}}"));
    assert_eq!(done.exit, Exit::Unverified, "{}", done.err);
    // The CUE sheet is above the files and still finds them.
    let files = [
        "02",
        "03",
        "AC-DC - Live.cue",
        "AC-DC - Live.json",
        "AC-DC - Live.log",
    ];
    assert_eq!(desk.files("music"), files);
    let cue = desk.text("music/AC-DC - Live.cue").replace('\\', "/");
    assert!(cue.contains("FILE \"03/nul_.wav\" WAVE"), "{cue}");

    // The owner's picture of the disc goes along, but not without the names.
    let png = include_bytes!("../../../apps/desktop/src-tauri/icons/32x32.png");
    let own = OwnCover::Picture(copycraft_encode::Cover::new(png.to_vec()).unwrap());
    let mut library = Library::open(&desk.path("library.sqlite")).unwrap();
    copycraft_session::keep_cover(&mut library, disc(DISC).toc(), Some(&own)).unwrap();
    drop(library);
    let other = line.replace("@music", "@other");
    let done = desk.run(&format!("{other} --tracks 2 --scheme {{track}}"));
    assert_eq!(done.exit, Exit::Unverified, "{}", done.err);
    assert_eq!(fs::read(desk.path("other/cover.png")).unwrap(), png);

    let done = desk.run(&format!("{line} --no-names --tracks 1"));
    assert_eq!(done.exit, Exit::Unverified, "{}", done.err);
    assert!(desk.path("music/Track 01.wav").is_file());

    // A mistake costs no reading and leaves no folder.
    let desk = Desk::new(DISC);
    for (more, part) in [
        ("--scheme {nr}", "unknown placeholder {nr}"),
        ("--scheme {album}", "needs {track} or {title}"),
        ("--cover @cd.toml", "neither JPEG nor PNG"),
    ] {
        let done = desk.run(&format!("{RIP} {more}"));
        assert_eq!(done.exit, Exit::Usage);
        assert!(done.err.contains(part), "{}", done.err);
        assert!(!desk.path("music").exists());
    }
}

/// The JSON log alone leads to the grades that the engine gave.
fn assert_replays(desk: &Desk) -> Value {
    let json: Value = serde_json::from_str(&desk.text("music/Rip.json")).unwrap();
    assert_eq!(json["schema"], 1);
    let events: Vec<TimedEvent> = serde_json::from_value(json["report"]["events"].clone()).unwrap();
    assert!(!events.is_empty());
    let grades = serde_json::to_value(replay_grades(&events)).unwrap();
    assert_eq!(grades, json["report"]["grades"]);
    json
}

#[test]
fn the_log_names_every_doubtful_sector_and_never_claims_more() {
    let damaged = format!("{DISC}\n[[faults]]\nfrom = 450\nto = 453\nkind = \"unreadable\"\n");
    for (disc, doubtful) in [(DISC, false), (&damaged, true)] {
        let desk = Desk::new(disc);
        desk.run(RIP);
        let log = desk.text("music/Rip.log");
        let json = assert_replays(&desk);
        let mut listed = Vec::new();
        for line in log.lines() {
            let line = line.trim_start();
            if !line.starts_with("missing at") && !line.starts_with("uncertain at") {
                continue;
            }
            let place = &line[line.find("(sector").unwrap()..line.find(')').unwrap()];
            let numbers: Vec<i64> = place
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|part| part.parse().ok())
                .collect();
            listed.extend(numbers[0]..=*numbers.last().unwrap());
        }
        let mut expected = Vec::new();
        for grade in json["report"]["grades"].as_array().unwrap() {
            let bad = ["missing", "uncertain"].contains(&grade["confidence"].as_str().unwrap());
            if bad {
                expected.extend(grade["from"].as_i64().unwrap()..grade["to"].as_i64().unwrap());
            }
        }
        listed.sort_unstable();
        assert_eq!(listed, expected, "{log}");
        assert_eq!(!listed.is_empty(), doubtful, "{log}");
        for boast in ["OK", "perfect", "No errors"] {
            assert!(!log.contains(boast), "{boast}: {log}");
        }
        assert!(
            log.contains("SIMULATED DRIVE") && log.contains("30 samples"),
            "{log}"
        );
    }
}

/// Every index of a CUE sheet as its place on the disc, and the length of all files and gaps.
fn layout(desk: &Desk, cue: &str) -> (Vec<(u32, u32, i64)>, i64) {
    let sectors = |time: &str| {
        let parts: Vec<i64> = time.split(':').map(|n| n.parse().unwrap()).collect();
        (parts[0] * 60 + parts[1]) * 75 + parts[2]
    };
    let (mut places, mut start, mut end, mut track) = (Vec::new(), 0, 0, 0);
    for line in cue.lines() {
        let words: Vec<_> = line.split_whitespace().collect();
        match words[0] {
            "FILE" => {
                let name = line.split('"').nth(1).unwrap();
                let bytes = fs::metadata(desk.path("music").join(name)).unwrap().len();
                start = end;
                end += (bytes as i64 - 44) / 2352;
            }
            "TRACK" => track = words[1].parse().unwrap(),
            "PREGAP" => {
                places.push((track, 0, start));
                start += sectors(words[1]);
                end += sectors(words[1]);
            }
            "INDEX" => places.push((track, words[1].parse().unwrap(), start + sectors(words[2]))),
            _ => {}
        }
    }
    (places, end)
}

#[test]
fn files_and_cue_sheet_give_the_layout_of_the_disc_back() {
    let text = r#"
seed = 9
[disc]
mcn = "4006381333931"
[[disc.tracks]]
sectors = 700
pregap = 40
[[disc.tracks]]
sectors = 800
pregap = 150
pregap_content = "noise"
indexes = [300, 500]
isrc = "DEA123456789"
pre_emphasis = true
[[disc.tracks]]
sectors = 600
[[disc.tracks]]
sectors = 700
pregap = 75
copy_permitted = true
"#;
    let disc = disc(text);
    let truth = [
        (1, 0, 0),
        (1, 1, 40),
        (2, 0, 740),
        (2, 1, 890),
        (2, 2, 1190),
        (2, 3, 1390),
        (3, 1, 1690),
        (4, 0, 2290),
        (4, 1, 2365),
    ];
    for (gaps, ranges) in [
        ("previous", [40..890, 890..1690, 1690..2365, 2365..3065]),
        ("next", [40..740, 740..1690, 1690..2290, 2290..3065]),
        ("omit", [40..740, 890..1690, 1690..2290, 2365..3065]),
    ] {
        let desk = Desk::new(text);
        let line = "rip --simulate @cd.toml --offset 0 --out @music --format wav --gaps";
        let done = desk.run(&format!("{line} {gaps}"));
        assert_eq!(desk.tracks().len(), 4, "{}{}", done.out, done.err);
        assert_eq!(done.err.contains("lost"), gaps == "omit", "{}", done.err);
        for (number, range) in (1..).zip(ranges) {
            let path = desk.path(&format!("music/Track {number:02}.wav"));
            assert_eq!(
                fs::metadata(&path).unwrap().len(),
                44 + range.len() as u64 * 2352,
                "{gaps} {number}"
            );
            assert_track(&path, &disc, range);
        }
        let cue = desk.text("music/Rip.cue");
        assert_eq!(layout(&desk, &cue), (truth.to_vec(), 3065), "{gaps}\n{cue}");
        assert!(cue.contains("CATALOG 4006381333931"), "{cue}");
        let log = desk.text("music/Rip.log");
        let lost = if gaps == "omit" { 3 } else { 1 };
        assert_eq!(
            log.matches("in no file\n").count() - usize::from(gaps == "omit"),
            lost,
            "{log}"
        );
        assert!(cue.contains("ISRC DEA123456789"), "{cue}");
        assert!(
            cue.contains("FLAGS PRE") && cue.contains("FLAGS DCP"),
            "{cue}"
        );
        assert_replays(&desk);
    }
}

#[test]
fn drives_are_listed_and_chosen() {
    let mut desk = Desk::new(DISC);
    assert_eq!(desk.run("drives").exit, Exit::Drive);

    desk.hardware.letters = vec!['D', 'F'];
    desk.hardware.refused = Some('D');
    let done = desk.run("drives");
    assert_eq!(done.exit, Exit::Done);
    assert!(
        done.out.contains("D:  cannot open drive D: "),
        "{}",
        done.out
    );
    assert!(done.out.contains("log on at the computer"), "{}", done.out);
    let found = "F:  COPYCRFT SIMULATED DRIVE 1.00\n    disc: 3 audio tracks, 0 data tracks, 0:16";
    assert!(done.out.contains(found), "{}", done.out);
    let json: Value = serde_json::from_str(&desk.run("drives --json").out).unwrap();
    assert_eq!(json["drives"][1]["drive"], "F");
    assert_eq!(json["drives"][1]["toc"]["tracks"][2]["start"], 700);

    for (line, exit, part) in [
        ("rip", Exit::Usage, "--drive takes one of D:, F:"),
        ("rip --drive E:", Exit::Drive, "E: is no CD drive"),
        ("probe --drive D:", Exit::Drive, "cannot open drive D"),
    ] {
        let done = desk.run(line);
        assert_eq!(done.exit, exit, "{line}: {}", done.err);
        assert!(done.err.contains(part), "{line}: {}", done.err);
    }
    // One is enough to need no choice.
    desk.hardware.letters = vec!['F'];
    let done = desk.run("rip --profile @profile.json --out @music");
    // The simulated drive has a time of its own, which this way nobody knows. So the engine
    // distrusts it; what counts here is that the drive was read.
    assert_eq!(done.exit, Exit::Uncertain, "{}", done.err);
    assert_eq!(desk.tracks().len(), 3);
}

#[test]
fn a_pause_hidden_by_codes_is_told_with_its_bounds() {
    let coded = DISC
        .replace("outside", "mcn = \"4006381333931\"\noutside")
        .replacen("sectors = 400", "sectors = 399\nisrc = \"DEA120500007\"", 1)
        .replace("offset = 30", "offset = 30\nposition_ahead = 8");
    let desk = Desk::new(&coded);
    let done = desk.run(RIP);
    let warning =
        "codes hide the start of the pause before track 2: no pause or at most 1 sector\n";
    assert!(done.err.contains(warning), "{}", done.err);
    let log = desk.text("music/Rip.log");
    let line = "  Pause before:   no pause or at most 1 sector\n";
    assert!(log.contains(line), "{log}");
    let json: Value = serde_json::from_str(&desk.text("music/Rip.json")).unwrap();
    let pause = &json["report"]["structure"]["tracks"][1]["pause"];
    assert_eq!(pause["result"], "hidden");
    assert_eq!((&pause["least"], &pause["most"]), (&0.into(), &1.into()));
}

#[test]
fn a_reached_time_limit_still_gives_files_and_a_log() {
    let faults: String = (0..60)
        .map(|n| {
            let (from, to) = (100 + 100 * n, 102 + 100 * n);
            format!("[[faults]]\nfrom = {from}\nto = {to}\nkind = \"rare\"\ncorrect = 0.3\n")
        })
        .collect();
    let long = DISC.replace("sectors = 500", "sectors = 6500");
    let desk = Desk::new(&format!("{long}{faults}"));
    let done = desk.run(&format!("{RIP} --reread-limit 1"));
    assert_eq!(done.exit, Exit::Uncertain, "{}{}", done.out, done.err);
    let files = ["Track 01.wav", "Track 02.wav", "Track 03.wav"];
    assert_eq!(desk.tracks(), files);
    let lines = done.err.lines();
    let live = lines.filter(|line| line.starts_with("Rereading damaged places: round "));
    assert!(live.count() >= 6, "{}", done.err);
    assert!(desk.text("music/Rip.json").contains("\"reread_round\""));
    let log = desk.text("music/Rip.log");
    for part in [
        "Reread limit:     1 minute\n",
        "Warning: the time limit of 1 minute for rereading is reached; ",
    ] {
        assert!(log.contains(part), "{part} is not in\n{log}");
    }
    assert!(desk
        .text("music/Rip.json")
        .contains("\"time_limit_reached\""));

    let done = desk.run(&format!("{RIP} --overwrite --reread-limit none"));
    assert!(!done.err.contains("time limit"), "{}", done.err);
    let log = desk.text("music/Rip.log");
    assert!(log.contains("Reread limit:     none\n"), "{log}");
}
