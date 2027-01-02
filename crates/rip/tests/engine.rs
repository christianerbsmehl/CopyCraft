//! Course of a rip, events and abort (CC-023).

mod common;

use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use common::{Bench, Oracle, TWO_TRACKS, UNCOVERED};
use copycraft_core::{Confidence, Lba, RipParams, Toc};
use copycraft_drive::{
    Clock, Drive, DriveError, DriveIdentity, MmcDrive, ReadCommand, ReadResult, ReportedFeatures,
    Speed, Timeouts, Want,
};
use copycraft_drive_sim::SimDrive;
use copycraft_rip::{
    spawn, CancelReply, Event, EventLog, Failure, MemoryStorage, Mode, NoVerifier, OwnedParts,
    RipStatus, State, TimedEvent, TrackVerdict, Warning,
};

fn states(events: &EventLog) -> Vec<State> {
    events
        .0
        .iter()
        .filter_map(|event| match event.event {
            Event::StateChanged { state } => Some(state),
            _ => None,
        })
        .collect()
}

#[test]
fn a_clean_known_disc_is_done_after_one_pass() {
    let bench = Bench::new(TWO_TRACKS);
    let sim = bench.sim();
    let mut run = bench.run(&mut Oracle::new(sim.disc()));
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
    assert!(run.wrong().is_empty());
    let states = states(&run.events);
    assert_eq!(
        states[..4],
        [
            State::Prepare,
            State::Structure,
            State::FastPass,
            State::Verify
        ]
    );
    assert_eq!(states.last(), Some(&State::Finalize));
    let confirmed = run.with(Confidence::Confirmed);
    assert_eq!(confirmed, (UNCOVERED..1200 - UNCOVERED).collect::<Vec<_>>());
    assert!(!run.sim.is_locked());
    let crc: Vec<u32> = run.outcome.report.tracks.iter().map(|t| t.crc32).collect();
    assert_eq!(crc[0], crc32fast::hash(&run.disc.samples(0, 700 * 588)));
    assert_eq!(
        crc[1],
        crc32fast::hash(&run.disc.samples(700 * 588, 500 * 588))
    );
}

#[test]
fn a_database_entry_of_one_rip_confirms_nothing() {
    let bench = Bench::new(TWO_TRACKS);
    let mut oracle = Oracle::new(bench.sim().disc());
    oracle.count = 1;
    let run = bench.run(&mut oracle);
    assert!(run.with(Confidence::Confirmed).is_empty());
}

#[test]
fn only_the_chosen_tracks_are_read() {
    let mut bench = Bench::new(TWO_TRACKS);
    bench.job.tracks = Some(vec![2]);
    let mut run = bench.run(&mut NoVerifier);
    assert_eq!((run.first(), run.end()), (700, 1200));
    assert!(run.wrong().is_empty());
    assert!(run.sim.deliveries(Lba(300)).is_empty());

    bench.job.tracks = Some(vec![9]);
    let run = bench.run(&mut NoVerifier);
    assert_eq!(
        run.outcome.report.status,
        RipStatus::Failed(Failure::NoAudio)
    );
    assert!(!run.sim.is_locked());
}

#[test]
fn an_unreadable_sector_does_not_take_its_neighbours_along() {
    let mut bench = Bench::new(&format!(
        "{TWO_TRACKS}[[faults]]\nkind = \"unreadable\"\nfrom = 303\nto = 304\n"
    ));
    bench.job.mode = Mode::FastOnly;
    let mut run = bench.run(&mut NoVerifier);
    assert_eq!(run.with(Confidence::Missing), [303]);
    assert_eq!(run.wrong(), [303]);
    assert_eq!(run.outcome.sector(Lba(303)).unwrap(), common::SILENT_SECTOR);
}

#[test]
fn progress_comes_at_least_four_times_a_second() {
    let bench = Bench::new("seed = 1\n[disc]\n[[disc.tracks]]\nsectors = 9000\n");
    let run = bench.run(&mut NoVerifier);
    let times: Vec<u64> = run
        .events
        .0
        .iter()
        .filter(|event| matches!(event.event, Event::Progress { .. }))
        .map(|event| event.at_ms)
        .collect();
    assert!(times.len() > 10);
    assert!(
        times.windows(2).all(|pair| pair[1] - pair[0] <= 250),
        "{times:?}"
    );
    let in_report = |event: &TimedEvent| matches!(event.event, Event::Progress { .. });
    assert!(!run.outcome.report.events.iter().any(in_report));
}

#[test]
fn cancelling_before_any_command_leaves_a_free_drawer_and_a_log() {
    let bench = Bench::new(TWO_TRACKS);
    let whole = bench.run(&mut NoVerifier).sim.commands();
    let mut seen = std::collections::HashSet::new();
    for number in (1..=whole).step_by(3) {
        let bench = Bench::new(TWO_TRACKS);
        let sim = bench.sim();
        let (cancel, clock) = (bench.cancel.clone(), sim.clock());
        let (sender, pressed) = mpsc::channel();
        sim.on_command(move |command| {
            if command == number {
                cancel.cancel();
                let _ = sender.send(clock.now());
            }
        });
        let run = bench.run_on(sim, &mut NoVerifier);
        let report = &run.outcome.report;
        if report.status == RipStatus::Completed {
            // Pressed during the last commands: nothing was left to stop.
            continue;
        }
        assert_eq!(report.status, RipStatus::Aborted, "command {number}");
        let waited = run.sim.clock().now() - pressed.recv().unwrap();
        assert!(waited < Duration::from_secs(2), "{waited:?}");
        assert!(!run.sim.is_locked());
        assert!(matches!(
            report.events.last().unwrap().event,
            Event::Finished { .. }
        ));
        let states = states(&run.events);
        seen.insert(states[states.len() - 2]);
    }
    assert!(seen.contains(&State::Prepare) && seen.contains(&State::FastPass));
}

/// Blocks one read for real time, like a drive that hangs.
struct Hanging<D> {
    inner: D,
    reads: u32,
}

impl<D: Drive> Drive for Hanging<D> {
    fn read(&mut self, lba: Lba, count: u32, want: Want) -> Result<ReadResult, DriveError> {
        self.reads += 1;
        if self.reads == 5 {
            std::thread::sleep(Duration::from_millis(600));
        }
        self.inner.read(lba, count, want)
    }
    fn identity(&mut self) -> Result<DriveIdentity, DriveError> {
        self.inner.identity()
    }
    fn features(&mut self) -> Result<ReportedFeatures, DriveError> {
        self.inner.features()
    }
    fn toc(&mut self) -> Result<Toc, DriveError> {
        self.inner.toc()
    }
    fn max_block(&self, want: Want) -> u32 {
        self.inner.max_block(want)
    }
    fn select_read_command(&mut self, places: &[Lba]) -> Result<ReadCommand, DriveError> {
        self.inner.select_read_command(places)
    }
    fn set_speed(&mut self, speed: Speed) -> Result<Speed, DriveError> {
        self.inner.set_speed(speed)
    }
    fn mcn(&mut self) -> Result<Option<String>, DriveError> {
        self.inner.mcn()
    }
    fn isrc(&mut self, track: u8) -> Result<Option<String>, DriveError> {
        self.inner.isrc(track)
    }
    fn cd_text(&mut self) -> Result<Option<Vec<u8>>, DriveError> {
        self.inner.cd_text()
    }
    fn position(&mut self, lba: Lba) -> Result<copycraft_drive::qchannel::QFrame, DriveError> {
        self.inner.position(lba)
    }
    fn lock(&mut self, locked: bool) -> Result<(), DriveError> {
        self.inner.lock(locked)
    }
    fn eject(&mut self) -> Result<(), DriveError> {
        self.inner.eject()
    }
    fn ready(&mut self) -> Result<(), DriveError> {
        self.inner.ready()
    }
}

#[test]
fn a_hanging_command_does_not_delay_the_answer_to_cancel() {
    let bench = Bench::new(TWO_TRACKS);
    let sim: SimDrive = bench.sim();
    let (sender, started) = mpsc::channel();
    let sink = move |event: &TimedEvent| {
        if matches!(event.event, Event::Progress { .. }) {
            let _ = sender.send(());
        }
    };
    let handle = spawn(
        bench.job.clone(),
        OwnedParts {
            drive: Box::new(Hanging {
                inner: MmcDrive::new(sim.clone(), Timeouts::from(&RipParams::default())),
                reads: 0,
            }),
            clock: Box::new(sim.clock()),
            verifier: Box::new(NoVerifier),
            sink: Box::new(sink),
            storage: Box::new(MemoryStorage::default()),
        },
    );
    started.recv().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let pressed = Instant::now();
    let reply = handle.cancel(Duration::from_millis(200));
    assert!(pressed.elapsed() < Duration::from_millis(450));
    let CancelReply::StillStopping(handle) = reply else {
        panic!("the command still hangs");
    };
    assert!(sim.is_locked(), "the drive is busy until the command ends");
    let outcome = handle.join().unwrap();
    assert_eq!(outcome.report.status, RipStatus::Aborted);
    assert!(!sim.is_locked());
}

fn with_event(text: &str) -> Bench {
    Bench::new(&format!(
        "{TWO_TRACKS}[[events]]\nafter_commands = 30\n{text}\n"
    ))
}

#[test]
fn never_mixes_two_discs() {
    let run = with_event("kind = \"disc_changed\"\nseed = 5").run(&mut NoVerifier);
    assert_eq!(
        run.outcome.report.status,
        RipStatus::Failed(Failure::DiscChanged)
    );
    assert!(!run.sim.is_locked());
}

#[test]
fn goes_on_with_the_same_disc() {
    for event in [
        "kind = \"disc_changed\"",
        "kind = \"not_ready\"\ncommands = 6",
    ] {
        let mut run = with_event(event).run(&mut NoVerifier);
        assert_eq!(run.outcome.report.status, RipStatus::Completed);
        assert!(run.wrong().is_empty());
        let warned = run.events.0.iter().any(|event| {
            event.event
                == Event::Warning {
                    warning: Warning::SameDiscAfterChange,
                }
        });
        assert!(warned);
    }
}

#[test]
fn a_lost_drive_leaves_a_partial_result() {
    let mut run = with_event("kind = \"disconnected\"").run(&mut NoVerifier);
    assert_eq!(
        run.outcome.report.status,
        RipStatus::Failed(Failure::Drive {
            error: DriveError::Disconnected
        })
    );
    let missing = run.with(Confidence::Missing);
    assert!(!missing.is_empty() && missing.len() < 1200);
    let is_missing = |lba: &i32| missing.contains(lba);
    assert!(run.wrong().iter().all(is_missing));
}

#[test]
fn four_time_limits_in_a_row_end_the_rip() {
    let hang = |times: u32| {
        Bench::new(&format!(
            "{TWO_TRACKS}[[faults]]\nkind = \"hang\"\nseconds = 99\ntimes = {times}\nfrom = 300\nto = 301\n"
        ))
        .run(&mut NoVerifier)
    };
    let mut run = hang(2);
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
    assert!(run.wrong().is_empty());
    let many = Bench::new(&format!(
        "{TWO_TRACKS}[[faults]]\nkind = \"hang\"\nseconds = 99\ntimes = 100\nfrom = 290\nto = 400\n"
    ))
    .run(&mut NoVerifier);
    assert_eq!(
        many.outcome.report.status,
        RipStatus::Failed(Failure::TooManyTimeouts)
    );
    assert!(!many.sim.is_locked());
}

/// Two tracks of four minutes each, with the pauses to look for.
fn long_disc(faults: &str) -> Bench {
    let mut bench = Bench::new(&format!(
        "seed = 4\n[disc]\n[[disc.tracks]]\nsectors = 18000\n[[disc.tracks]]\npregap = 150\nsectors = 17850\n{faults}"
    ));
    bench.job.mode = Mode::FastOnly;
    bench.job.structure = true;
    bench
}

fn unreadable(from: i32, to: i32, more: &str) -> String {
    format!("[[faults]]\nkind = \"unreadable\"\nfrom = {from}\nto = {to}\n{more}\n")
}

#[test]
fn a_disc_that_cannot_be_read_at_all_is_given_up_soon() {
    for (delay_ms, structure) in [(6000, true), (6000, false), (100, true)] {
        let faults = unreadable(-150, 40_000, &format!("delay_ms = {delay_ms}"));
        let mut bench = long_disc(&faults);
        bench.job.structure = structure;
        let run = bench.run(&mut NoVerifier);
        let report = &run.outcome.report;
        assert_eq!(report.status, RipStatus::Failed(Failure::DiscUnreadable));
        assert!(report.duration_ms < 50_000, "{}", report.duration_ms);
        assert_eq!(report.readings, 0);
        let warned = |e: &TimedEvent| matches!(e.event, Event::Warning { .. });
        assert!(!run.events.0.iter().any(warned));
        assert!(!run.sim.is_locked());
    }
}

#[test]
fn a_disc_that_reads_somewhere_is_not_given_up() {
    // Only the last quarter reads.
    let run = long_disc(&unreadable(-150, 27_000, "delay_ms = 1")).run(&mut NoVerifier);
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
    assert_eq!(
        run.with(Confidence::Missing),
        (0..27_000).collect::<Vec<_>>()
    );

    // The chosen track is lost, but the drive can read the disc.
    let mut bench = long_disc(&unreadable(-150, 18_000, "delay_ms = 1"));
    bench.job.tracks = Some(vec![1]);
    let run = bench.run(&mut NoVerifier);
    assert_eq!(run.outcome.report.status, RipStatus::Completed);

    // It reads only slowly.
    let mut bench = Bench::new(&format!(
        "{TWO_TRACKS}{}",
        unreadable(-150, 1500, "above_speed = 8\ndelay_ms = 1")
    ));
    bench.job.structure = true;
    let run = bench.run(&mut NoVerifier);
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
}

#[test]
fn a_drive_that_wakes_up_slowly_is_waited_for() {
    let text = format!(
        "{TWO_TRACKS}[[events]]\nafter_commands = 0\nkind = \"not_ready\"\ncommands = 20\n"
    );
    let run = Bench::new(&text).run(&mut NoVerifier);
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
    let endless = text.replace("commands = 20", "commands = 100000");
    let run = Bench::new(&endless).run(&mut NoVerifier);
    assert_eq!(
        run.outcome.report.status,
        RipStatus::Failed(Failure::Drive {
            error: DriveError::NotReady
        })
    );
}

#[test]
fn drives_without_c2_are_noticed() {
    let mut bench = Bench::new(&format!("{TWO_TRACKS}[drive.c2]\nsupported = false\n"));
    bench.job.profile.c2 = copycraft_drive::C2Trust::Untrusted;
    let mut run = bench.run(&mut NoVerifier);
    assert!(run.wrong().is_empty());
    let refused = Event::Warning {
        warning: Warning::C2Refused,
    };
    let count = run.events.0.iter().filter(|e| e.event == refused).count();
    assert_eq!(count, 1);
}

#[test]
fn report_serialises_and_events_can_be_read_back() {
    let run = Bench::new(TWO_TRACKS).run(&mut NoVerifier);
    let json = serde_json::to_value(&run.outcome.report).unwrap();
    assert_eq!(json["schema"], 1);
    let events: Vec<TimedEvent> = serde_json::from_value(json["events"].clone()).unwrap();
    assert_eq!(events, run.outcome.report.events);
    assert_eq!(run.outcome.report.tracks[0].verdict, TrackVerdict::Unknown);
}
