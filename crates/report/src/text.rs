//! The log for people. The words for the state of a track are those of docs/kernel-spec.md, 7.3.

use std::fmt::Write;

use copycraft_core::{musicbrainz_id, Confidence, Effort, Lba, TrackKind};
use copycraft_drive::C2Trust;
use copycraft_rip::{
    Event, GradeRange, Mode, Note, Pause, Reason, Remedy, RipReport, RipStatus, TrackReport,
    TrackStatus, TrackVerdict, Warning,
};

use crate::{
    time::{frames, utc},
    Gaps, Rip, TrackFile,
};

pub fn status_name(status: TrackStatus) -> &'static str {
    match status {
        TrackStatus::Confirmed => "confirmed",
        TrackStatus::ConfirmedAfterRepair => "confirmed after repair",
        TrackStatus::Unverified => "not verified, read equal several times",
        TrackStatus::Uncertain => "uncertain",
        TrackStatus::Incomplete => "incomplete",
    }
}

pub fn explain(warning: &Warning) -> String {
    match warning {
        Warning::UnsafeDrive => {
            "the cache of the drive is unknown, so nothing can be better than uncertain".into()
        }
        Warning::OffsetUnknown => "the read offset of the drive is unknown, 0 is used".into(),
        Warning::C2Refused => "the drive refuses to report errors (C2)".into(),
        Warning::SameDiscAfterChange => "the drive reported a disc change by mistake".into(),
        Warning::AccurateStreamLost => {
            "the drive misses its place; starting over and fitting every block".into()
        }
        Warning::CacheLargerThanMeasured { flush } => {
            format!("the cache is larger than measured; reading {flush} sectors in between")
        }
        Warning::TimeLimitReached { limit_ms, open } => format!(
            "the time limit of {} for rereading is reached; {open} sectors stay doubtful",
            minutes(*limit_ms)
        ),
        Warning::FinishedEarly { open } => {
            format!("rereading was ended by hand; {open} sectors stay doubtful")
        }
        Warning::CacheLargerThanDisc => {
            "there is not enough audio to empty the cache of the drive".into()
        }
        Warning::PauseUnknown { track } => {
            format!("the start of the pause before track {track} is unknown")
        }
        Warning::PauseHidden { track, least, most } => format!(
            "codes hide the start of the pause before track {track}: {}",
            hidden_pause(*least, *most)
        ),
        Warning::IndexUnknown { track, index } => {
            format!("the start of index {index} in track {track} is unknown")
        }
        Warning::StructureIncomplete => "the search for pauses was given up".into(),
        Warning::PlaceUncertain { sector } => format!(
            "from sector {} on the audio may be shifted by some samples",
            sector.0
        ),
        Warning::RepairRejected => "a repair was undone, the database did not confirm it".into(),
        Warning::Resumed { read, lost: 0 } => {
            format!("the rip was interrupted and goes on; {read} sectors were read before")
        }
        Warning::Resumed { read, lost } => format!(
            "the rip was interrupted and goes on; {read} sectors were read before, {lost} more \
             got lost and are read again"
        ),
        Warning::NotSaved => {
            "the state could not be saved; after an interruption the rip cannot go on from here"
                .into()
        }
    }
}

fn hidden_pause(least: u32, most: u32) -> String {
    let sectors = |n| if n == 1 { "sector" } else { "sectors" };
    if least == 0 {
        format!("no pause or at most {most} {}", sectors(most))
    } else {
        format!("{least} to {most} sectors")
    }
}

fn minutes(ms: u64) -> String {
    match ms / 60_000 {
        1 => "1 minute".into(),
        minutes => format!("{minutes} minutes"),
    }
}

fn reason_name(reason: Reason) -> &'static str {
    match reason {
        Reason::SmallMargin => "no value leads clearly",
        Reason::TooFewEqual => "too few equal readings",
        Reason::Composite => "put together from several readings",
        Reason::C2Reported => "the drive reported an error (C2)",
        Reason::SeamAmbiguous => "the place on the disc is a guess",
        Reason::UnsafeDrive => "the cache of the drive is unknown",
        Reason::ReadOnce => "read only once",
        Reason::ParityContradicts => "the parity data expect something else",
    }
}

fn note_name(note: Note) -> &'static str {
    match note {
        Note::Differed => "readings differed",
        Note::C2Hint => "unproven C2 report",
        Note::Repaired => "repaired from parity data",
        Note::Padded => "filled with silence at the edge of the disc",
    }
}

fn remedy_name(remedy: Remedy) -> &'static str {
    match remedy {
        Remedy::Reread => "reading suspicious sectors again at half speed",
        Remedy::AskParity => "asking the parity data for the places of errors",
        Remedy::ReadPlaces => "reading these places at another speed",
        Remedy::Repair => "repairing with the parity data",
        Remedy::OtherDrive => "nothing is left with this drive, try another one",
    }
}

/// Text from drives and discs must not change how the log looks.
fn clean(text: &str) -> String {
    let safe = |c: char| if c.is_control() { ' ' } else { c };
    text.chars().map(safe).collect()
}

fn yes(is: bool) -> &'static str {
    if is {
        "yes"
    } else {
        "no"
    }
}

pub fn text_log(rip: &Rip<'_>) -> String {
    let report = rip.report;
    let mut text = format!(
        "CopyCraft {}, log of {}\n\n",
        env!("CARGO_PKG_VERSION"),
        utc(rip.created)
    );
    drive(&mut text, report);
    settings(&mut text, rip);
    contents(&mut text, report);
    for track in &report.tracks {
        one_track(&mut text, rip, track);
    }
    course(&mut text, report);
    verdict(&mut text, rip);
    text
}

fn line(text: &mut String, name: &str, value: &str) {
    let _ = writeln!(text, "{:<18}{value}", format!("{name}:"));
}

fn drive(text: &mut String, report: &RipReport) {
    let profile = &report.profile;
    line(text, "Drive", &clean(&profile.identity.to_string()));
    line(text, "Read command", &format!("{:?}", profile.read_command));
    line(text, "Accurate stream", yes(profile.accurate_stream));
    let cache = profile.cache_sectors.map(|n| format!("{n} sectors"));
    line(text, "Cache", cache.as_deref().unwrap_or("unknown"));
    let c2 = match profile.c2 {
        C2Trust::Trusted => "used, proven reliable",
        C2Trust::Untrusted => "used as a hint, not proven reliable",
        C2Trust::None => "none",
    };
    line(text, "C2", c2);
    let offset = profile.offset.map(|n| format!("{n} samples"));
    let offset = offset.as_deref().unwrap_or("not determined, 0 used");
    line(text, "Read offset", offset);
    let overread = format!(
        "lead-in {}, lead-out {}",
        yes(profile.overread_in),
        yes(profile.overread_out)
    );
    line(text, "Overread", &overread);
}

fn settings(text: &mut String, rip: &Rip<'_>) {
    let mode = match rip.report.mode {
        Mode::Automatic => "check first, reread what is not confirmed",
        Mode::AlwaysSecure => "read everything at least twice",
        Mode::FastOnly => "one pass only",
    };
    line(text, "Mode", mode);
    let effort = match rip.report.effort {
        Effort::Fast => "fast",
        Effort::Thorough => "thorough",
        Effort::Persistent => "persistent",
    };
    line(text, "Effort", effort);
    if rip.report.mode != Mode::FastOnly {
        let limit = rip.report.params.limits(rip.report.effort).disc_budget_ms;
        let limit = limit.map_or("none".into(), minutes);
        line(text, "Reread limit", &limit);
    }
    line(text, "Format", rip.encoding);
    let gaps = match rip.gaps {
        Gaps::Previous => "at the end of the previous track",
        Gaps::Next => "at the start of their track",
        Gaps::Omit => "left out, their audio is in no file",
    };
    line(text, "Pauses", gaps);
}

fn contents(text: &mut String, report: &RipReport) {
    let Some(toc) = &report.toc else {
        return;
    };
    if let Some(id) = musicbrainz_id(toc) {
        line(text, "Disc ID", &id);
    }
    if let Some(mcn) = report.structure.as_ref().and_then(|s| s.mcn.as_ref()) {
        line(text, "MCN", &clean(mcn));
    }
    text.push_str("\nTrack  Start      Length     First sector  Last sector\n");
    for track in toc.tracks() {
        let Some(range) = toc.track_range(track.number) else {
            continue;
        };
        let _ = writeln!(
            text,
            "{:>5}  {:<9}  {:<9}  {:>12}  {:>11}{}",
            track.number,
            frames(range.start.0),
            frames(range.end.0 - range.start.0),
            range.start.0,
            range.end.0 - 1,
            if track.kind == TrackKind::Data {
                "  data"
            } else {
                ""
            }
        );
    }
}

fn one_track(text: &mut String, rip: &Rip<'_>, track: &TrackReport) {
    let report = rip.report;
    let _ = writeln!(text, "\nTrack {}", track.number);
    let mut line = |name: &str, value: &str| {
        let _ = writeln!(text, "  {:<16}{value}", format!("{name}:"));
    };
    let file = rip.files.iter().find(|file| file.track == track.number);
    if let Some(file) = file {
        match (&file.path, &file.problem) {
            (Some(path), _) => {
                let name = path.file_name().unwrap_or_default();
                line("File", &name.to_string_lossy());
            }
            (None, problem) => {
                let problem = problem.as_deref().unwrap_or("unknown reason");
                line("File", &format!("none: {}", clean(problem)));
            }
        }
    }
    let structure = report.structure.iter().flat_map(|s| &s.tracks);
    if let Some(found) = structure.clone().find(|t| t.number == track.number) {
        match found.pause {
            Pause::Known { start, .. } if start < found.start => {
                let saved = |f: &TrackFile| f.path.is_some() && f.from <= start && start < f.to;
                let length = frames(found.start.0 - start.0);
                if rip.files.iter().any(saved) {
                    line("Pause before", &length);
                } else {
                    line(
                        "Pause before",
                        &format!("{length}, its audio is in no file"),
                    );
                }
            }
            Pause::Known { .. } => {}
            Pause::Hidden { least, most } => line("Pause before", &hidden_pause(least, most)),
            Pause::Unknown => line("Pause before", "unknown"),
        }
        if let Some(isrc) = &found.isrc {
            line("ISRC", &clean(isrc));
        }
        if found.pre_emphasis {
            line("Pre-emphasis", "yes, the audio is unchanged");
        }
    }
    line("State", status_name(track.status));
    match &track.verdict {
        TrackVerdict::Match { source, count } => {
            line(
                "Database",
                &format!("{} agrees, {count} rips", clean(source)),
            );
        }
        TrackVerdict::Mismatch { source } => line(
            "Database",
            &format!(
                "differs from {}: another pressing or a constant read error",
                clean(source)
            ),
        ),
        TrackVerdict::Unknown => line("Database", "no answer or disc not known"),
    }
    if track.uncovered_sectors > 0 {
        let count = track.uncovered_sectors;
        line("Not covered", &format!("{count} sectors at the edge"));
    }
    line("CRC-32", &format!("{:08X}", track.crc32));
    let own = file.is_some_and(|f| (f.from..f.to) == track.range);
    if let Some(crc) = file.and_then(|file| file.crc32).filter(|_| !own) {
        line("CRC-32 of file", &format!("{crc:08X}"));
    }
    if let [Some(test), Some(copy)] = track.pass_crcs {
        line("Pass 1 and 2", &format!("{test:08X}, {copy:08X}"));
    }
    line(
        "Peak",
        &format!("{:.1} %", f64::from(track.peak) * 100.0 / 32_768.0),
    );
    let effort = format!(
        "{}.{} % (effort, not trust)",
        track.quality / 10,
        track.quality % 10
    );
    line("Quality", &effort);
    if track.padded_samples > 0 {
        let count = track.padded_samples;
        line("Padded", &format!("{count} samples of silence"));
    }
    for grade in &report.grades {
        doubt(text, report, track, grade);
    }
}

/// Everything about a range of sectors that is not plainly right.
fn doubt(text: &mut String, report: &RipReport, track: &TrackReport, grade: &GradeRange) {
    let from = grade.from.max(track.range.start);
    let to = grade.to.min(track.range.end);
    let notable = |note: &&Note| matches!(note, Note::Repaired | Note::Padded);
    let name = match grade.confidence {
        Confidence::Missing => "missing",
        Confidence::Uncertain => "uncertain",
        _ if grade.notes.iter().any(|note| notable(&note)) => "note",
        _ => return,
    };
    if from >= to {
        return;
    }
    let reasons = grade.reasons.iter().map(|&reason| reason_name(reason));
    let notes = grade.notes.iter().map(|&note| note_name(note));
    let why: Vec<_> = reasons.chain(notes).collect();
    let sectors = from..to;
    let disputed = report
        .disputed
        .iter()
        .filter(|d| sectors.contains(&d.sector));
    let most = disputed.map(|sector| sector.readings.len()).max();
    let _ = write!(
        text,
        "  {name} at {} ({}): {}",
        frames(from.0 - track.range.start.0),
        sectors_name(from, to),
        if why.is_empty() {
            "no data".to_owned()
        } else {
            why.join(", ")
        }
    );
    if let Some(most) = most {
        let _ = write!(text, "; up to {most} readings");
    }
    text.push('\n');
}

fn sectors_name(from: Lba, to: Lba) -> String {
    if from.0 + 1 == to.0 {
        format!("sector {}", from.0)
    } else {
        format!("sectors {} to {}", from.0, to.0 - 1)
    }
}

/// Decisions of the engine in the order in which they were made.
fn course(text: &mut String, report: &RipReport) {
    let mut lines = Vec::new();
    for event in &report.events {
        let what = match &event.event {
            Event::Warning { warning } => format!("Warning: {}", explain(warning)),
            Event::SpeedChanged {
                sector,
                requested,
                actual,
            } if requested.0 != u16::MAX => {
                format!("speed {}x at sector {}", actual.0, sector.0)
            }
            Event::Escalated { remedy, sectors } => {
                format!("{} ({sectors} sectors)", remedy_name(*remedy))
            }
            Event::RepairApplied {
                sector,
                source,
                changes,
                ..
            } => {
                let bytes: usize = changes.iter().map(|change| change.now.len() / 2).sum();
                let first = changes.first().map_or(0, |change| change.offset);
                format!(
                    "repaired sector {}: {bytes} bytes from byte {first} on, source {}",
                    sector.0,
                    clean(source)
                )
            }
            _ => continue,
        };
        let seconds = event.at_ms / 1000;
        lines.push(format!("  {}:{:02}  {what}\n", seconds / 60, seconds % 60));
    }
    if !lines.is_empty() {
        text.push_str("\nCourse\n");
        text.extend(lines);
    }
}

fn verdict(text: &mut String, rip: &Rip<'_>) {
    let report = rip.report;
    text.push_str("\nResult\n");
    match &report.status {
        RipStatus::Completed => {}
        RipStatus::Aborted => text.push_str("  The rip was cancelled.\n"),
        RipStatus::Failed(failure) => {
            let _ = writeln!(text, "  The rip failed: {}", clean(&failure.to_string()));
        }
    }
    for status in [
        TrackStatus::Confirmed,
        TrackStatus::ConfirmedAfterRepair,
        TrackStatus::Unverified,
        TrackStatus::Uncertain,
        TrackStatus::Incomplete,
    ] {
        let tracks = report.tracks.iter().filter(|track| track.status == status);
        let numbers: Vec<_> = tracks.map(|track| track.number.to_string()).collect();
        if !numbers.is_empty() {
            let _ = writeln!(
                text,
                "  {}: track {}",
                status_name(status),
                numbers.join(", ")
            );
        }
    }
    let without: Vec<_> = rip.files.iter().filter(|f| f.path.is_none()).collect();
    if !without.is_empty() {
        let _ = writeln!(text, "  Tracks without a file: {}", without.len());
    }
    if let Some(crc) = report.disc_crc32 {
        let _ = writeln!(text, "  CRC-32 of all audio tracks: {crc:08X}");
    }
    let seconds = report.duration_ms / 1000;
    let _ = writeln!(text, "  Duration: {}:{:02}", seconds / 60, seconds % 60);
}
