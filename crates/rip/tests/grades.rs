//! Grades, track status and quality (CC-029).

mod common;

use common::{Bench, Oracle, Run};
use copycraft_core::{Confidence, Lba};
use copycraft_drive::C2Trust;
use copycraft_rip::{
    replay_grades, Event, GradeRange, NoVerifier, Note, Reason, TimedEvent, TrackStatus,
};

const FAULTS: &str = r#"
[[faults]]
from = 100
to = 102
kind = "flaky"
rate = 0.02
[[faults]]
from = 200
to = 201
kind = "unreadable"
[[faults]]
from = 300
to = 301
kind = "stuck"
[[faults]]
from = 700
to = 701
kind = "rare"
correct = 0.3
varying = true
"#;

/// Two tracks: 0..500 and 500..1000.
fn bench(rest: &str) -> Bench {
    Bench::new(&format!(
        "seed = 4\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 500\n[[disc.tracks]]\nsectors = 500\n{rest}"
    ))
}

fn grade(run: &Run, lba: i32) -> GradeRange {
    let grades = &run.outcome.report.grades;
    let found = grades.iter().find(|g| (g.from.0..g.to.0).contains(&lba));
    found.unwrap().clone()
}

fn status(run: &Run) -> Vec<TrackStatus> {
    run.outcome.report.tracks.iter().map(|t| t.status).collect()
}

#[test]
fn grades_lie_exactly_on_the_faults() {
    let mut run = bench(FAULTS).run(&mut NoVerifier);
    assert_eq!(run.with(Confidence::Missing), [200]);
    assert_eq!(run.with(Confidence::Uncertain), [100, 101, 300, 700]);
    // The simulator reports perfect C2, so nothing wrong passes as repeated.
    assert_eq!(run.wrong(), [200, 300]);
    assert!(grade(&run, 100).reasons.contains(&Reason::Composite));
    assert!(grade(&run, 300).reasons.contains(&Reason::C2Reported));
    assert_eq!(grade(&run, 700).notes, [Note::Differed]);
    assert_eq!(
        status(&run),
        [TrackStatus::Incomplete, TrackStatus::Uncertain]
    );
    let disputed: Vec<i32> = run
        .outcome
        .report
        .disputed
        .iter()
        .map(|d| d.sector.0)
        .collect();
    assert_eq!(disputed, [100, 101, 300, 700]);
}

#[test]
fn an_equal_silent_error_is_called_unverified_and_never_more() {
    let silent = "[[faults]]\nfrom = 300\nto = 301\nkind = \"stuck\"\nsilent = true\n";
    let bench = bench(silent);
    let mut run = bench.run(&mut NoVerifier);
    assert_eq!(run.wrong(), [300]);
    assert_eq!(status(&run), [TrackStatus::Unverified; 2]);

    // A database cannot tell the place, but it contradicts the track.
    let mut oracle = Oracle::new(bench.sim().disc());
    let run = bench.run(&mut oracle);
    assert_eq!(
        status(&run),
        [TrackStatus::Unverified, TrackStatus::Confirmed]
    );
    let contradicts: Vec<bool> = (run.outcome.report.tracks.iter())
        .map(|track| track.contradicts_database)
        .collect();
    assert_eq!(contradicts, [true, false]);
    assert_eq!(run.outcome.report.tracks[1].uncovered_sectors, 10);
}

#[test]
fn a_database_settles_what_rereading_left_open() {
    let bench = bench("[[faults]]\nfrom = 100\nto = 102\nkind = \"flaky\"\nrate = 0.02\n");
    let mut oracle = Oracle::new(bench.sim().disc());
    let run = bench.run(&mut oracle);
    assert_eq!(status(&run), [TrackStatus::Confirmed; 2]);
    let grade = grade(&run, 100);
    assert_eq!(grade.confidence, Confidence::Confirmed);
    assert_eq!(grade.notes, [Note::Differed]);
}

#[test]
fn unsafe_drives_need_a_database() {
    let mut bench = bench("");
    bench.job.profile.cache_sectors = None;
    // The assumed cache is larger than this disc, so every sector is read once.
    let run = bench.run(&mut NoVerifier);
    assert_eq!(status(&run), [TrackStatus::Uncertain; 2]);
    assert_eq!(
        grade(&run, 5).reasons,
        [Reason::UnsafeDrive, Reason::ReadOnce]
    );
}

#[test]
fn untrusted_c2_forbids_more_than_uncertain_if_no_reading_is_free_of_it() {
    let mut bench = bench("[[faults]]\nfrom = 300\nto = 301\nkind = \"stuck\"\n");
    bench.job.profile.c2 = C2Trust::Untrusted;
    let run = bench.run(&mut NoVerifier);
    let grade = grade(&run, 300);
    assert_eq!(grade.confidence, Confidence::Uncertain);
    assert_eq!(grade.reasons, [Reason::C2Reported]);
    assert_eq!(grade.notes, [Note::C2Hint]);
}

#[test]
fn quality_measures_the_effort() {
    let clean = bench("").run(&mut NoVerifier);
    let quality = |run: &Run| -> Vec<u32> {
        run.outcome
            .report
            .tracks
            .iter()
            .map(|t| t.quality)
            .collect()
    };
    assert_eq!(quality(&clean), [1000, 1000]);
    let damaged = bench(FAULTS).run(&mut NoVerifier);
    assert!(quality(&damaged)
        .iter()
        .all(|&quality| (1..1000).contains(&quality)));
}

#[test]
fn the_log_alone_gives_the_same_grades() {
    for text in ["", FAULTS] {
        let bench = bench(text);
        let mut oracle = Oracle::new(bench.sim().disc());
        for run in [bench.run(&mut NoVerifier), bench.run(&mut oracle)] {
            let json = serde_json::to_value(&run.outcome.report).unwrap();
            let events: Vec<TimedEvent> = serde_json::from_value(json["events"].clone()).unwrap();
            assert_eq!(replay_grades(&events), run.outcome.report.grades);
            let last = &run.events.0.last().unwrap().event;
            assert!(matches!(last, Event::Finished { .. }));
        }
    }
}

#[test]
fn an_aborted_rip_is_graded_too() {
    let bench = bench("");
    let sim = bench.sim();
    let cancel = bench.cancel.clone();
    sim.on_command(move |number| {
        if number == 20 {
            cancel.cancel();
        }
    });
    let run = bench.run_on(sim, &mut NoVerifier);
    assert_eq!(status(&run), [TrackStatus::Incomplete; 2]);
    assert_eq!(run.outcome.report.grades.last().unwrap().to, Lba(1000));
    assert_eq!(replay_grades(&run.events.0), run.outcome.report.grades);
}
