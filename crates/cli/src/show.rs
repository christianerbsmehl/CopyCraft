//! What people read. The words for the state of a track are those of docs/kernel-spec.md, 7.3.

use std::{fmt::Write, path::PathBuf};

use copycraft_core::{Confidence, TrackKind, SECTORS_PER_SECOND};
use copycraft_drive::{C2Trust, DriveProfile, Speed};
use copycraft_report::{explain, status_name};
use copycraft_rip::{Event, RipReport, RipStatus, State, TimedEvent};
use copycraft_session::{Notice, TrackFile};

use crate::Found;

pub fn notice(notice: Notice) -> &'static str {
    match notice {
        Notice::Measuring => "Measuring the drive. This can take some minutes.",
        Notice::NotMeasurable => {
            "The disc is too short to measure the drive: every result will be uncertain. \
             Use a profile from 'copycraft probe --save' with a longer disc."
        }
    }
}

pub fn not_remembered(problem: &str) -> String {
    format!("Warning: not remembered for the next time: {problem}")
}

pub const GO_ON: &str =
    "What was read is kept. 'copycraft rip --resume' with the same folder goes on with it.\n";

/// Doubtful places listed for each track.
const MOST_PLACES: u32 = 10;

/// A line about rereading comes at least so often. The drive may keep us waiting a little longer.
const REREAD_LINE_MS: u64 = 9_000;

/// Picks the events worth a line: new states, warnings, every tenth of a pass, and what is left
/// to reread every few seconds.
#[derive(Default)]
pub struct Progress {
    last: Option<(State, u32)>,
    last_reread: Option<u64>,
}

impl Progress {
    pub fn line(&mut self, event: &TimedEvent) -> Option<String> {
        match &event.event {
            Event::Progress {
                state,
                done,
                total,
                speed,
                reread,
                ..
            } => {
                if let Some(left) = reread {
                    let last = self.last_reread;
                    if last.is_some_and(|last| event.at_ms < last + REREAD_LINE_MS) {
                        return None;
                    }
                    self.last_reread = Some(event.at_ms);
                    let places = match left.places {
                        1 => "1 place".into(),
                        places => format!("{places} places"),
                    };
                    // Some drives do not tell their speed.
                    let speed = match *speed {
                        Speed::MAX => String::new(),
                        Speed(speed) => format!(", {speed}x"),
                    };
                    return Some(format!(
                        "{}: round {}, {places} with {} left{speed}",
                        state_name(*state),
                        left.round,
                        count(left.sectors as i32),
                    ));
                }
                if matches!(state, State::Refine | State::Escalate) {
                    // Starts over with every pass over a damaged place.
                    let now = Some((*state, 0));
                    return (std::mem::replace(&mut self.last, now) != now)
                        .then(|| state_name(*state).to_owned());
                }
                let tenth = done * 10 / (*total).max(1);
                let now = Some((*state, tenth));
                (tenth > 0 && std::mem::replace(&mut self.last, now) != now)
                    .then(|| format!("{}: {} %", state_name(*state), tenth * 10))
            }
            Event::Warning { warning } => Some(format!("Warning: {}", explain(warning))),
            _ => None,
        }
    }
}

fn state_name(state: State) -> &'static str {
    match state {
        State::Prepare => "Preparing",
        State::Structure => "Looking for pauses",
        State::FastPass => "First pass",
        State::Verify | State::Verify2 => "Asking databases",
        State::SecondPass => "Second pass",
        State::Refine => "Rereading damaged places",
        State::Escalate => "Trying other remedies",
        State::Repair => "Repairing",
        State::Finalize => "Finishing",
        State::Aborted => "Cancelled",
        State::Failed => "Failed",
    }
}

/// One drive and what is in it.
pub fn drive(letter: Option<char>, found: &Found, simulated: bool) -> String {
    let letter = letter.map_or(String::new(), |letter| format!("{letter}:  "));
    let note = if simulated { " (simulated)" } else { "" };
    let mut text = format!("{letter}{}{note}\n", found.identity);
    let _ = match &found.disc {
        Ok(toc) => {
            let audio = toc.tracks().iter().filter(|t| t.kind == TrackKind::Audio);
            let audio = audio.count();
            let data = toc.tracks().len() - audio;
            let ends = toc.sessions().iter().map(|session| session.lead_out.0);
            let seconds = ends.max().unwrap_or(0) / SECTORS_PER_SECOND;
            let (minutes, seconds) = (seconds / 60, seconds % 60);
            writeln!(
                text,
                "    disc: {audio} audio tracks, {data} data tracks, {minutes}:{seconds:02}"
            )
        }
        Err(error) => writeln!(text, "    no disc to read: {error}"),
    };
    text
}

pub fn profile(profile: &DriveProfile) -> String {
    let yes_no = |yes| if yes { "yes" } else { "no" };
    let mut text = format!("Drive:            {}\n", profile.identity);
    let mut line = |name: &str, value: String| {
        let _ = writeln!(text, "{:<17} {value}", format!("{name}:"));
    };
    line("Accurate stream", yes_no(profile.accurate_stream).into());
    line(
        "Cache",
        profile
            .cache_sectors
            .map_or("unknown, the drive is unsafe".into(), |sectors| {
                format!("{sectors} sectors")
            }),
    );
    line(
        "C2",
        match profile.c2 {
            C2Trust::Trusted => "yes, proven",
            C2Trust::Untrusted => "yes, not proven yet",
            C2Trust::None => "no",
        }
        .into(),
    );
    line(
        "Read offset",
        profile.offset.map_or("not determined".into(), |offset| {
            format!("{offset} samples")
        }),
    );
    line(
        "Reads beyond",
        format!(
            "start: {}, end: {}",
            yes_no(profile.overread_in),
            yes_no(profile.overread_out)
        ),
    );
    let speeds: Vec<_> = profile.speeds.iter().map(|s| format!("{}x", s.0)).collect();
    line("Speeds", speeds.join(", "));
    text
}

pub fn result(
    report: &RipReport,
    files: &[TrackFile],
    texts: &Result<Vec<PathBuf>, String>,
) -> String {
    let mut text = String::new();
    for track in &report.tracks {
        let status = status_name(track.status);
        let _ = write!(text, "Track {:02}  {status}", track.number);
        if track.contradicts_database {
            text.push_str(", differs from the database");
        }
        let peak = f64::from(track.peak) * 100.0 / 32768.0;
        let _ = writeln!(text, "  CRC {:08X}  peak {peak:.1} %", track.crc32);
        let mut left_out = 0;
        let mut shown = 0;
        for grade in &report.grades {
            let from = grade.from.0.max(track.range.start.0);
            let to = grade.to.0.min(track.range.end.0);
            let name = match grade.confidence {
                Confidence::Uncertain => "uncertain",
                Confidence::Missing => "missing",
                Confidence::Repeated | Confidence::Confirmed => continue,
            };
            if from >= to {
                continue;
            }
            if shown == MOST_PLACES {
                left_out += 1;
            } else {
                shown += 1;
                let _ = writeln!(
                    text,
                    "          {name}: {} at {}",
                    count(to - from),
                    time(from - track.range.start.0)
                );
            }
        }
        if left_out > 0 {
            let _ = writeln!(text, "          and {left_out} more places, see --json");
        }
        let file = files.iter().find(|file| file.track == track.number);
        if let Some(path) = file.and_then(|file| file.path.as_ref()) {
            let _ = writeln!(text, "          {}", path.display());
        }
        if let Some(problem) = file.and_then(|file| file.problem.as_ref()) {
            let _ = writeln!(text, "          no file: {problem}");
        }
    }
    if let Some(crc) = report.disc_crc32 {
        let _ = writeln!(text, "Disc      CRC {crc:08X}");
    }
    match &report.status {
        RipStatus::Completed => {}
        RipStatus::Aborted => text.push_str("Cancelled.\n"),
        RipStatus::Failed(failure) => {
            let _ = writeln!(text, "Failed: {failure}");
        }
    }
    match texts {
        Ok(paths) => {
            for path in paths {
                let _ = writeln!(text, "{}", path.display());
            }
        }
        Err(problem) => {
            let _ = writeln!(text, "No log: {problem}");
        }
    }
    text
}

fn count(sectors: i32) -> String {
    match sectors {
        1 => "1 sector".into(),
        _ => format!("{sectors} sectors"),
    }
}

/// Playing time within a track.
fn time(sectors: i32) -> String {
    let (seconds, frames) = (sectors / 75, sectors % 75);
    format!("{}:{:02}.{frames:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use copycraft_core::Lba;
    use copycraft_rip::Reread;

    use super::*;

    #[test]
    fn rereading_is_shown_every_ten_seconds_at_the_latest() {
        let mut progress = Progress::default();
        let mut shown = Vec::new();
        for at_ms in (0..60_000).step_by(700) {
            let event = Event::Progress {
                state: State::Refine,
                done: 26,
                total: 200,
                sector: Lba(1000),
                speed: Speed(16),
                reread: Some(Reread {
                    round: 3,
                    places: 12,
                    sectors: 34,
                }),
                reread_left_ms: None,
            };
            if let Some(line) = progress.line(&TimedEvent { at_ms, event }) {
                assert_eq!(
                    line,
                    "Rereading damaged places: round 3, 12 places with 34 sectors left, 16x"
                );
                shown.push(at_ms);
            }
        }
        assert_eq!(shown[0], 0);
        assert!(shown.windows(2).all(|pair| pair[1] - pair[0] <= 10_000));
        assert!((6..=7).contains(&shown.len()), "{shown:?}");
    }
}
