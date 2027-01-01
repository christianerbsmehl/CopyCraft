use std::path::PathBuf;

use copycraft_core::Effort;
use copycraft_encode::Format;
use copycraft_report::Gaps;
use copycraft_rip::RepairOrder;
use copycraft_session::RereadLimit;

pub const HELP: &str = "\
copycraft - reads audio CDs and says how sure it is about every sector

Usage: copycraft <command> [options]

Commands:
  drives    List the drives and what is in them
  probe     Measure the drive with the inserted disc (at least ten minutes of audio)
  rip       Read tracks into FLAC or WAV files

Options for every command:
  --drive LETTER      The drive to use, for example D:; needed if there are several
  --simulate FILE     Use a simulated disc and drive from a TOML file
  --json              Print one JSON object instead of text
  -h, --help          Show this help
  -V, --version       Show the version

Options for probe and rip:
  --library FILE      Where drives and rips are remembered; default: library.sqlite in
                      %LOCALAPPDATA%\\CopyCraft. Simulated drives have no default

Options for probe:
  --save FILE         Write the profile of the drive to a file for later rips
  --overwrite         Replace that file if it is there

Options for rip:
  --out FOLDER        Where the files go; default: the current folder
  --format FORMAT     flac (default) or wav
  --gaps WHERE        Pause before a track: previous (default), next or omit.
                      omit loses what is in the pauses
  --scheme SCHEME     Names of the files, if the library knows the disc. Default: the one set in
                      the app, otherwise {albumartist}/{album}/[CD {disc}/]{track} {title}.
                      What is in square brackets vanishes if it is unknown
  --no-names          Call the files Track 01 and so on, without titles in their tags
  --cover FILE        JPEG or PNG to put into FLAC files and beside all files
  --tracks LIST       For example 1,3-5; default: all audio tracks
  --overwrite         Replace files that are there, also an interrupted rip; otherwise
                      nothing is read
  --resume            Go on with the interrupted rip in the folder: with its tracks and
                      settings, only --out, --format, --gaps and names can be given anew
  --profile FILE      Profile written by 'probe --save'; default: the one in the
                      library, and if there is none, measure the drive first
  --offset SAMPLES    Read offset of the drive; goes before the one in the profile
  --effort LEVEL      fast, thorough (default) or persistent
  --reread-limit MIN  Most minutes for rereading damaged places, or 'none'; default: 10, 60
                      or 240 by effort. What is open then stays uncertain
  --repair WHEN       With parity data of the CUETools database: first (default) tries it
                      before rereading damaged places and now and then meanwhile, last
                      only if rereading did not help
  --no-ctdb           Do not compare with the CUETools database. Otherwise it is sent the
                      table of contents of the disc, and nothing else. Simulated discs
                      are never looked up

Exit codes:
  0  done; for rip: a database confirmed every track
  1  read, but not confirmed by a database
  2  uncertain or incomplete, or a file could not be written
  3  something is wrong with the command, its files or the choice of tracks
  4  the drive failed
  5  cancelled with Ctrl+C
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Drives,
    Probe {
        save: Option<PathBuf>,
    },
    Rip {
        folder: PathBuf,
        tracks: Option<Vec<u8>>,
        profile: Option<PathBuf>,
        offset: Option<i32>,
        effort: Effort,
        reread_limit: Option<RereadLimit>,
        repair: RepairOrder,
        format: Format,
        gaps: Gaps,
        resume: bool,
        scheme: Option<String>,
        names: bool,
        cover: Option<PathBuf>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    pub command: Command,
    /// In upper case.
    pub drive: Option<char>,
    pub simulate: Option<PathBuf>,
    pub library: Option<PathBuf>,
    pub overwrite: bool,
    /// A database may be asked about the disc.
    pub online: bool,
}

/// `--json` is no part of the result: the caller needs it even if the rest makes no sense.
pub fn parse(args: &[String]) -> Result<Args, String> {
    let mut words = Vec::new();
    let mut options: Vec<(&str, Option<&str>)> = Vec::new();
    let mut rest = args.iter().map(String::as_str);
    while let Some(arg) = rest.next() {
        let (name, attached) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value)),
            _ => (arg, None),
        };
        match name {
            "-h" | "--help" | "-V" | "--version" | "--json" | "--overwrite" | "--no-ctdb"
            | "--resume" | "--no-names" => {
                if attached.is_some() {
                    return Err(format!("{name} takes no value"));
                }
                options.push((name, None));
            }
            "--simulate" | "--drive" | "--save" | "--out" | "--tracks" | "--profile"
            | "--offset" | "--effort" | "--reread-limit" | "--repair" | "--format" | "--gaps"
            | "--library" | "--scheme" | "--cover" => {
                let value = attached
                    .or_else(|| rest.next())
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| format!("{name} needs a value"))?;
                if options.iter().any(|(other, _)| *other == name) {
                    return Err(format!("{name} was given twice"));
                }
                options.push((name, Some(value)));
            }
            _ if name.starts_with('-') => return Err(format!("unknown option {name}")),
            _ => words.push(arg),
        }
    }
    let has = |name: &str| options.iter().any(|(other, _)| *other == name);
    let value = |name: &str| {
        options
            .iter()
            .find(|(o, _)| *o == name)
            .and_then(|(_, v)| *v)
    };
    let path = |name: &str| value(name).map(PathBuf::from);

    let (command, allowed): (_, &[&str]) = if has("-h") || has("--help") {
        return Ok(simple(Command::Help));
    } else if has("-V") || has("--version") {
        return Ok(simple(Command::Version));
    } else {
        match words.as_slice() {
            ["drives"] => (Command::Drives, &[]),
            ["probe"] => (
                Command::Probe {
                    save: path("--save"),
                },
                &["--save", "--overwrite", "--library"],
            ),
            ["rip"] => (
                Command::Rip {
                    folder: path("--out").unwrap_or_else(|| PathBuf::from(".")),
                    tracks: value("--tracks").map(tracks).transpose()?,
                    profile: path("--profile"),
                    offset: value("--offset")
                        .map(|text| text.parse().map_err(|_| format!("no offset: {text}")))
                        .transpose()?,
                    effort: value("--effort").map_or(Ok(Effort::default()), effort)?,
                    reread_limit: value("--reread-limit").map(reread_limit).transpose()?,
                    repair: match value("--repair") {
                        None | Some("first") => RepairOrder::First,
                        Some("last") => RepairOrder::Last,
                        Some(other) => return Err(format!("unknown time for repairs {other}")),
                    },
                    format: match value("--format") {
                        None | Some("flac") => Format::Flac,
                        Some("wav") => Format::Wav,
                        Some(other) => return Err(format!("unknown format {other}")),
                    },
                    gaps: match value("--gaps") {
                        None | Some("previous") => Gaps::Previous,
                        Some("next") => Gaps::Next,
                        Some("omit") => Gaps::Omit,
                        Some(other) => return Err(format!("unknown place for pauses {other}")),
                    },
                    resume: has("--resume"),
                    scheme: value("--scheme").map(str::to_owned),
                    names: !has("--no-names"),
                    cover: path("--cover"),
                },
                &[
                    "--out",
                    "--tracks",
                    "--overwrite",
                    "--profile",
                    "--offset",
                    "--effort",
                    "--reread-limit",
                    "--repair",
                    "--format",
                    "--gaps",
                    "--library",
                    "--no-ctdb",
                    "--resume",
                    "--scheme",
                    "--no-names",
                    "--cover",
                ],
            ),
            [] => return Err("no command given".into()),
            [word] => return Err(format!("unknown command {word}")),
            [_, word, ..] => return Err(format!("unexpected argument {word}")),
        }
    };
    let foreign = options.iter().find(|(name, _)| {
        !matches!(*name, "--json" | "--simulate" | "--drive") && !allowed.contains(name)
    });
    if let Some((name, _)) = foreign {
        return Err(format!("{name} does not belong to this command"));
    }
    if has("--resume") {
        let fixed = [
            "--tracks",
            "--profile",
            "--offset",
            "--effort",
            "--reread-limit",
            "--repair",
        ];
        if let Some(name) = fixed.into_iter().find(|name| has(name)) {
            return Err(format!("{name} is settled for a rip that goes on"));
        }
    }
    if has("--scheme") && has("--no-names") {
        return Err("--scheme and --no-names exclude each other".into());
    }
    if has("--drive") && has("--simulate") {
        return Err("--drive and --simulate exclude each other".into());
    }
    Ok(Args {
        command,
        drive: value("--drive").map(letter).transpose()?,
        simulate: path("--simulate"),
        library: path("--library"),
        overwrite: has("--overwrite"),
        online: words == ["rip"] && !has("--no-ctdb") && !has("--simulate"),
    })
}

fn simple(command: Command) -> Args {
    Args {
        command,
        drive: None,
        simulate: None,
        library: None,
        overwrite: false,
        online: false,
    }
}

/// `d`, `D:` or `D:\`.
fn letter(text: &str) -> Result<char, String> {
    let bare = text.trim_end_matches('\\').trim_end_matches(':');
    match bare.chars().collect::<Vec<_>>()[..] {
        [letter] if letter.is_ascii_alphabetic() => Ok(letter.to_ascii_uppercase()),
        _ => Err(format!("no drive letter: {text}")),
    }
}

fn effort(text: &str) -> Result<Effort, String> {
    match text {
        "fast" => Ok(Effort::Fast),
        "thorough" => Ok(Effort::Thorough),
        "persistent" => Ok(Effort::Persistent),
        _ => Err(format!("unknown effort {text}")),
    }
}

fn reread_limit(text: &str) -> Result<RereadLimit, String> {
    if text == "none" {
        return Ok(RereadLimit::Unlimited);
    }
    match text.parse() {
        Ok(minutes) if minutes > 0 => Ok(RereadLimit::Minutes(minutes)),
        _ => Err(format!("no limit in minutes: {text}")),
    }
}

/// `1,3-5` in ascending order without repetitions.
fn tracks(text: &str) -> Result<Vec<u8>, String> {
    let wrong = || format!("no list of tracks: {text}");
    let number = |text: &str| {
        let number = text.trim().parse::<u8>().map_err(|_| wrong())?;
        (1..=99)
            .contains(&number)
            .then_some(number)
            .ok_or_else(wrong)
    };
    let mut found = Vec::new();
    for part in text.split(',') {
        let (from, to) = part.split_once('-').unwrap_or((part, part));
        let (from, to) = (number(from)?, number(to)?);
        if from > to {
            return Err(wrong());
        }
        found.extend(from..=to);
    }
    found.sort_unstable();
    found.dedup();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<Args, String> {
        parse(&line.split(' ').map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn a_full_command_line() {
        let args = parsed(
            "--simulate cd.toml rip --out=music --tracks 5,1-2,2 --offset -30 --effort fast --reread-limit 5 --repair last --format wav --gaps next --library my.sqlite --scheme {title} --cover c.png --json",
        );
        assert_eq!(
            args.unwrap(),
            Args {
                command: Command::Rip {
                    folder: "music".into(),
                    tracks: Some(vec![1, 2, 5]),
                    profile: None,
                    offset: Some(-30),
                    effort: Effort::Fast,
                    reread_limit: Some(RereadLimit::Minutes(5)),
                    repair: RepairOrder::Last,
                    format: Format::Wav,
                    gaps: Gaps::Next,
                    resume: false,
                    scheme: Some("{title}".into()),
                    names: true,
                    cover: Some("c.png".into()),
                },
                drive: None,
                simulate: Some("cd.toml".into()),
                library: Some("my.sqlite".into()),
                overwrite: false,
                online: false,
            }
        );
        for text in ["d", "D:", "D:\\"] {
            let args = parsed(&format!("drives --drive {text}")).unwrap();
            assert_eq!(args.drive, Some('D'));
        }
        assert_eq!(parsed("rip --help").unwrap().command, Command::Help);
    }

    #[test]
    fn only_rips_of_real_discs_may_ask_a_database() {
        for (line, may) in [
            ("rip", true),
            ("rip --drive D --tracks 1", true),
            ("rip --no-ctdb", false),
            ("rip --simulate cd.toml", false),
            ("rip --simulate=cd.toml", false),
            ("rip --help", false),
            ("drives", false),
            ("probe", false),
        ] {
            assert_eq!(parsed(line).unwrap().online, may, "{line}");
        }
    }

    #[test]
    fn every_mistake_is_named() {
        for (line, part) in [
            ("burn", "unknown command burn"),
            ("rip now", "unexpected argument now"),
            ("--json", "no command"),
            ("rip --fast", "unknown option --fast"),
            ("rip --out", "--out needs a value"),
            ("rip --out=", "--out needs a value"),
            ("rip --json=1", "--json takes no value"),
            ("rip --out a --out b", "--out was given twice"),
            ("drives --out a", "--out does not belong"),
            ("drives --library a", "--library does not belong"),
            ("probe --no-ctdb", "--no-ctdb does not belong"),
            ("probe --tracks 1", "--tracks does not belong"),
            ("rip --offset x", "no offset: x"),
            ("rip --effort max", "unknown effort max"),
            ("rip --reread-limit 0", "no limit in minutes: 0"),
            ("rip --reread-limit x", "no limit in minutes: x"),
            ("probe --reread-limit 5", "--reread-limit does not belong"),
            ("rip --repair never", "unknown time for repairs never"),
            ("probe --repair last", "--repair does not belong"),
            ("rip --format mp3", "unknown format mp3"),
            ("rip --drive DD", "no drive letter: DD"),
            ("rip --drive 1:", "no drive letter: 1:"),
            ("rip --drive D --simulate a", "exclude each other"),
            ("rip --no-names --scheme {title}", "exclude each other"),
            ("probe --resume", "--resume does not belong"),
            ("rip --resume --tracks 1", "--tracks is settled"),
            ("rip --gaps no", "unknown place for pauses no"),
            ("rip --tracks 0", "no list of tracks: 0"),
            ("rip --tracks 3-1", "no list of tracks"),
            ("rip --tracks 1,,2", "no list of tracks"),
            ("rip --tracks 100", "no list of tracks"),
        ] {
            let error = parsed(line).unwrap_err();
            assert!(error.contains(part), "{line}: {error}");
        }
    }
}
