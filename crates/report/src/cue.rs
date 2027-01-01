//! CUE sheets for one file per track. UTF-8.

use std::{fmt::Write, path::Path};

use copycraft_core::{Lba, Toc, TrackKind};
use copycraft_rip::TrackReport;

use crate::{
    gaps::{before, pause_start},
    time::frames,
    Rip, TrackFile,
};

/// `None` if there is no file to describe.
pub fn cue_sheet(rip: &Rip<'_>) -> Option<String> {
    let report = rip.report;
    let mut text = String::from("REM COMMENT \"CopyCraft\"\n");
    if let Some(mcn) = report.structure.as_ref().and_then(|s| s.mcn.as_ref()) {
        let _ = writeln!(text, "CATALOG {mcn}");
    }
    let file_of = |track: &TrackReport| {
        rip.files
            .iter()
            .find(|file| file.track == track.number && file.path.is_some())
    };
    let mut any = false;
    for track in &report.tracks {
        let Some(file) = file_of(track) else {
            continue;
        };
        any = true;
        let pause = pause_start(report, track.number);
        // The pause may be the end of the file before.
        let file_before = before(report, track).and_then(file_of);
        let pause_before = pause.filter(|&start| {
            file_before.is_some_and(|f| f.from <= start && f.to == track.range.start)
        });
        if pause_before.is_none() {
            text.push_str(&file_line(rip, file));
        }
        let _ = writeln!(text, "  TRACK {:02} AUDIO", track.number);
        let structure = report.structure.iter().flat_map(|s| &s.tracks);
        let found = structure.clone().find(|t| t.number == track.number);
        if let Some(found) = found {
            let flags = [(found.copy_permitted, " DCP"), (found.pre_emphasis, " PRE")];
            let flags: String = flags.iter().filter(|f| f.0).map(|f| f.1).collect();
            if !flags.is_empty() {
                let _ = writeln!(text, "    FLAGS{flags}");
            }
            if let Some(isrc) = &found.isrc {
                let _ = writeln!(text, "    ISRC {isrc}");
            }
        }
        let start = track.range.start;
        match (pause, pause_before, file_before) {
            (Some(pause), Some(_), Some(file_before)) => {
                index(&mut text, 0, pause.0 - file_before.from.0);
                text.push_str(&file_line(rip, file));
            }
            (Some(_), _, _) if file.from < start => index(&mut text, 0, 0),
            (Some(pause), _, _) => pregap(&mut text, start.0 - pause.0),
            // The table of contents shows the pause before track 1 even if nobody looked for it.
            (None, _, _) if is_first(report.toc.as_ref(), track) && start > Lba(0) => {
                pregap(&mut text, start.0);
            }
            (None, _, _) => {}
        }
        index(&mut text, 1, start.0 - file.from.0);
        let later = found.iter().flat_map(|t| &t.indexes).zip(2..);
        for (at, number) in later.filter(|(at, _)| (file.from..file.to).contains(at)) {
            index(&mut text, number, at.0 - file.from.0);
        }
    }
    any.then_some(text)
}

fn is_first(toc: Option<&Toc>, track: &TrackReport) -> bool {
    let first = toc.and_then(|toc| toc.tracks().first());
    first.is_some_and(|first| first.number == track.number && first.kind == TrackKind::Audio)
}

fn index(text: &mut String, number: usize, sectors: i32) {
    let _ = writeln!(text, "    INDEX {number:02} {}", frames(sectors));
}

/// A pause that is in no file.
fn pregap(text: &mut String, sectors: i32) {
    let _ = writeln!(text, "    PREGAP {}", frames(sectors));
}

/// Seen from the sheet. Programs expect `WAVE` for FLAC as well.
fn file_line(rip: &Rip<'_>, file: &TrackFile) -> String {
    let path = file.path.as_deref().unwrap_or(Path::new(""));
    let name = path.strip_prefix(rip.folder).unwrap_or(path);
    let name = name.to_string_lossy();
    format!("FILE \"{name}\" WAVE\n")
}
