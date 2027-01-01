//! Escalation with a mock database (CC-032, kernel-spec 8.1).

mod common;

use common::{run_and_press_in, Bench, Oracle, ParityOracle, Run};
use copycraft_core::{Confidence, Lba};
use copycraft_rip::{
    CancelToken, Event, NoVerifier, Note, Reason, Remedy, RepairOrder, RipStatus, State,
    TrackStatus, Warning,
};

/// Two tracks: 0..500 and 500..1000. A repair waits until rereading is over.
fn bench(faults: &[(i32, i32, &str)]) -> Bench {
    let mut text = String::from(
        "seed = 4\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 500\n[[disc.tracks]]\nsectors = 500\n",
    );
    for (from, to, kind) in faults {
        text += &format!("[[faults]]\nfrom = {from}\nto = {to}\n{kind}\n");
    }
    let mut bench = Bench::new(&text);
    bench.job.repair = RepairOrder::Last;
    bench
}

/// The same, but a repair is tried before rereading.
fn repair_first(faults: &[(i32, i32, &str)]) -> Bench {
    let mut bench = bench(faults);
    bench.job.repair = RepairOrder::default();
    bench
}

fn states(run: &Run) -> Vec<State> {
    let events = run.events.0.iter();
    let states = events.filter_map(|event| match event.event {
        Event::StateChanged { state } => Some(state),
        _ => None,
    });
    states.collect()
}

/// A constant error no repetition can find.
const STUCK: &str = "kind = \"stuck\"\nbytes = 3\nsilent = true";
const DEAD: &str = "kind = \"unreadable\"\ndelay_ms = 50";

fn remedies(run: &Run) -> Vec<Remedy> {
    let events = run.events.0.iter();
    let remedies: Vec<Remedy> = events
        .filter_map(|event| match event.event {
            Event::Escalated { remedy, .. } => Some(remedy),
            _ => None,
        })
        .collect();
    // Each at most once and in the fixed order, whatever happens.
    assert!(
        remedies.windows(2).all(|two| two[0] < two[1]),
        "{remedies:?}"
    );
    remedies
}

fn statuses(run: &Run) -> Vec<TrackStatus> {
    run.outcome.report.tracks.iter().map(|t| t.status).collect()
}

fn run(bench: &Bench, capacity: usize) -> (Run, ParityOracle) {
    let mut parity = ParityOracle::new(bench.sim().disc(), capacity);
    (bench.run(&mut parity), parity)
}

#[test]
fn a_good_disc_needs_no_remedy() {
    let (good, parity) = run(&bench(&[]), 5);
    assert!(remedies(&good).is_empty());
    assert!(parity.asked.is_empty());
    let states = good.events.0.iter();
    assert!(!states.into_iter().any(|event| event.event
        == Event::StateChanged {
            state: State::Escalate
        }));
}

#[test]
fn without_a_database_only_another_drive_helps() {
    let mut run = bench(&[(200, 201, DEAD)]).run(&mut NoVerifier);
    assert_eq!(remedies(&run).last(), Some(&Remedy::OtherDrive));
    assert_eq!(run.wrong(), [200]);
}

#[test]
fn half_speed_can_be_enough() {
    let faults = [(
        200,
        201,
        "above_speed = 24\nkind = \"unreadable\"\ndelay_ms = 50",
    )];
    let mut bench = bench(&faults);
    // The window itself knows no slower step.
    bench.job.params.speed_steps = Vec::new();
    let mut run = bench.run(&mut NoVerifier);
    assert_eq!(remedies(&run), [Remedy::Reread]);
    assert_eq!(run.wrong(), [0; 0]);
    assert_eq!(run.confidence(200), Confidence::Repeated);
}

#[test]
fn a_reading_with_the_expected_value_is_proven() {
    let rare = "kind = \"rare\"\ncorrect = 0.15\nbytes = 3\nsilent = true";
    let (mut found, parity) = run(&bench(&[(200, 201, rare)]), 5);
    assert_eq!(remedies(&found), [Remedy::AskParity, Remedy::ReadPlaces]);
    assert_eq!(parity.asked, ["locate"]);
    assert_eq!(found.wrong(), [0; 0]);
    // Every byte came from the drive.
    assert_eq!(statuses(&found), [TrackStatus::Confirmed; 2]);
}

#[test]
fn repair_is_the_last_means_and_is_told() {
    let (mut repaired, parity) = run(&bench(&[(200, 202, STUCK), (300, 301, DEAD)]), 5);
    assert_eq!(parity.asked, ["locate", "repair"]);
    assert_eq!(remedies(&repaired).last(), Some(&Remedy::Repair));
    assert_eq!(repaired.wrong(), [0; 0]);
    assert_eq!(
        statuses(&repaired),
        [TrackStatus::ConfirmedAfterRepair, TrackStatus::Confirmed]
    );
    let applied: Vec<(Lba, bool, usize)> = repaired
        .outcome
        .report
        .events
        .iter()
        .filter_map(|event| match &event.event {
            Event::RepairApplied {
                sector,
                was_missing,
                changes,
                ..
            } => {
                let bytes = changes.iter().map(|change| change.was.len() / 2).sum();
                assert!(changes.iter().all(|c| c.was.len() == c.now.len()));
                Some((*sector, *was_missing, bytes))
            }
            _ => None,
        })
        .collect();
    assert_eq!(applied[..2], [(Lba(200), false, 3), (Lba(201), false, 3)]);
    assert_eq!((applied[2].0, applied[2].1), (Lba(300), true));
    let grades = &repaired.outcome.report.grades;
    let notes = grades.iter().find(|g| g.from == Lba(200)).unwrap();
    assert!(notes.notes.contains(&Note::Repaired));
}

#[test]
fn known_places_double_the_reach() {
    // More damage than unknown places allow; the missing sectors are known.
    let (mut repaired, parity) = run(&bench(&[(200, 208, DEAD)]), 5);
    assert_eq!(parity.asked, ["locate", "repair", "repair known"]);
    assert_eq!(repaired.wrong(), [0; 0]);
    assert_eq!(statuses(&repaired)[0], TrackStatus::ConfirmedAfterRepair);

    let (mut lost, _) = run(&bench(&[(200, 212, DEAD)]), 5);
    assert_eq!(remedies(&lost).last(), Some(&Remedy::OtherDrive));
    assert_eq!(lost.wrong().len(), 12);
    assert_eq!(statuses(&lost)[0], TrackStatus::Incomplete);
}

#[test]
fn a_repair_the_checksum_denies_leaves_no_trace() {
    let bench = bench(&[(200, 202, STUCK)]);
    let mut parity = ParityOracle::new(bench.sim().disc(), 5);
    parity.faulty = true;
    let mut run = bench.run(&mut parity);
    assert_eq!(run.wrong(), [200, 201]);
    assert_eq!(run.confidence(200), Confidence::Uncertain);
    assert_eq!(
        statuses(&run),
        [TrackStatus::Uncertain, TrackStatus::Confirmed]
    );
    let grades = &run.outcome.report.grades;
    let grade = grades.iter().find(|grade| grade.from == Lba(200)).unwrap();
    assert_eq!(grade.reasons, [Reason::ParityContradicts]);
    let has = |wanted: &dyn Fn(&Event) -> bool| run.events.0.iter().any(|e| wanted(&e.event));
    assert!(has(&|event| *event
        == Event::Warning {
            warning: Warning::RepairRejected
        }));
    assert!(!has(&|event| matches!(event, Event::RepairApplied { .. })));
}

#[test]
fn repair_can_be_switched_off() {
    let mut bench = bench(&[(200, 202, STUCK)]);
    bench.job.repair = RepairOrder::Never;
    let (mut run, parity) = run(&bench, 5);
    assert_eq!(parity.asked, ["locate"]);
    assert_eq!(run.wrong(), [200, 201]);
}

#[test]
fn a_repair_first_saves_the_rereading() {
    assert_eq!(RepairOrder::default(), RepairOrder::First);
    let faults = [(200, 202, STUCK), (300, 301, DEAD)];
    let (mut first, parity) = run(&repair_first(&faults), 5);
    assert_eq!(parity.asked, ["repair"]);
    assert_eq!(first.wrong(), [0; 0]);
    assert_eq!(
        statuses(&first),
        [TrackStatus::ConfirmedAfterRepair, TrackStatus::Confirmed]
    );
    let seen = states(&first);
    assert!(!seen.contains(&State::Refine), "{seen:?}");
    assert!(!seen.contains(&State::Escalate), "{seen:?}");

    let (mut last, _) = run(&bench(&faults), 5);
    assert_eq!(last.wrong(), [0; 0]);
    let seen = states(&last);
    let at = |state| seen.iter().position(|s| *s == state).unwrap();
    assert!(at(State::Refine) < at(State::Repair), "{seen:?}");
    let time = |run: &Run| run.outcome.report.duration_ms;
    assert!(time(&first) < time(&last));
}

#[test]
fn rereading_goes_on_where_a_first_repair_is_not_enough() {
    // Too much for the parity data until most of it was read again.
    let rare = "kind = \"rare\"\ncorrect = 0.4\nbytes = 3";
    let faults = [(200, 225, rare), (300, 303, STUCK)];
    let (mut run, parity) = run(&repair_first(&faults), 5);
    assert_eq!(parity.asked[..2], ["repair", "repair known"]);
    let seen = states(&run);
    assert!(seen.contains(&State::Refine), "{seen:?}");
    assert_eq!(run.wrong(), [0; 0]);
    assert_eq!(statuses(&run)[0], TrackStatus::ConfirmedAfterRepair);
}

#[test]
fn a_repair_is_tried_again_while_rereading() {
    // Rereading heals the first damage soon. The other one never heals and costs much time.
    let slow = "kind = \"unreadable\"\ndelay_ms = 9000";
    let rare = "kind = \"rare\"\ncorrect = 0.4\nbytes = 3";
    let faults = [(100, 160, rare), (300, 304, slow)];
    let (mut first, _) = run(&repair_first(&faults), 5);
    let seen = states(&first);
    let refine = seen.iter().position(|s| *s == State::Refine).unwrap();
    let repair = seen.iter().position(|s| *s == State::Repair).unwrap();
    assert!(refine < repair, "{seen:?}");
    assert!(!seen.contains(&State::Escalate), "{seen:?}");
    assert_eq!(first.wrong(), [0; 0]);
    let (last, _) = run(&bench(&faults), 5);
    let time = |run: &Run| run.outcome.report.duration_ms;
    assert!(
        time(&first) < time(&last),
        "{} {}",
        time(&first),
        time(&last)
    );
}

#[test]
fn who_finishes_early_still_gets_a_repair() {
    let slow = "kind = \"unreadable\"\ndelay_ms = 1000";
    for mut bench in [
        bench(&[(200, 202, STUCK), (300, 304, slow)]),
        repair_first(&[(200, 206, STUCK), (300, 304, slow)]),
    ] {
        let sim = bench.sim();
        let mut parity = ParityOracle::new(sim.disc(), 6);
        // The first try must not be enough, or there would be nothing to finish.
        bench.job.params.min_database_count = 5;
        let first = bench.job.repair == RepairOrder::First;
        if first {
            parity.capacity = 4;
        }
        let (mut run, waited) =
            run_and_press_in(&bench, sim, &mut parity, State::Refine, CancelToken::finish);
        assert!(waited.as_secs() < 5, "{waited:?}");
        assert_eq!(run.outcome.report.status, RipStatus::Completed);
        let seen = states(&run);
        if first {
            // Still too much, but it was tried again.
            assert_eq!(
                parity
                    .asked
                    .iter()
                    .filter(|a| **a == "repair known")
                    .count(),
                2
            );
        } else {
            assert!(seen.contains(&State::Repair), "{seen:?}");
            assert_eq!(run.wrong(), [0; 0]);
        }
    }
}

#[test]
fn a_single_entry_repairs_nothing() {
    let bench = bench(&[(200, 202, STUCK)]);
    let mut parity = ParityOracle::new(bench.sim().disc(), 5);
    parity.oracle.count = 1;
    let mut run = bench.run(&mut parity);
    assert_eq!(run.wrong(), [200, 201]);
    assert!(!remedies(&run).contains(&Remedy::Repair));
}

#[test]
fn parity_needs_the_whole_disc() {
    let mut bench = bench(&[(200, 202, STUCK)]);
    bench.job.tracks = Some(vec![1]);
    let (_, parity) = run(&bench, 5);
    assert!(parity.asked.is_empty());
}

#[test]
fn confirmed_tracks_are_left_alone() {
    let bench = bench(&[(200, 202, STUCK)]);
    let sim = bench.sim();
    let mut oracle = Oracle::new(sim.disc());
    let run = bench.run_on(sim, &mut oracle);
    // Track 2 was right after the first pass; only its uncovered end is read once more.
    let readings = |lba| run.outcome.reading_count(Lba(lba));
    assert_eq!(readings(800), 1);
    assert!(readings(200) >= 2);
    assert_eq!(statuses(&run)[1], TrackStatus::Confirmed);
}
