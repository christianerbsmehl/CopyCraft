//! Going on after an interruption (CC-101).

mod common;

use common::{Bench, Disk, Oracle, ParityOracle, Run};
use copycraft_core::{Confidence, Effort, Lba, SplitMix64, SECTOR_BYTES};
use copycraft_drive_sim::SimDrive;
use copycraft_rip::{
    Event, Failure, Mode, NoVerifier, RipStatus, SavedError, SavedInfo, SavedRip, SectorStorage,
    State, TimedEvent, TrackStatus, Warning,
};

/// Three tracks, two with damage. Every read command of the first pass is about 26 sectors.
fn damaged(seed: u64, more: &str) -> String {
    format!(
        r#"
seed = {seed}
[disc]
outside = "noise"
[[disc.tracks]]
sectors = 1500
[[disc.tracks]]
sectors = 1500
[[disc.tracks]]
sectors = 1500
[drive]
offset = 30
overread_out = "data"
[drive.cache]
sectors = 200
{more}
[[faults]]
kind = "rare"
correct = 0.4
from = 1700
to = 1706
[[faults]]
kind = "rare"
correct = 0.3
from = 3900
to = 3903
[[faults]]
kind = "unreadable"
from = 4100
to = 4101
"#
    )
}

fn never(_: &TimedEvent) -> bool {
    false
}

/// Kills the program at the `count`th event.
fn after(count: u64) -> impl FnMut(&TimedEvent) -> bool {
    let mut left = count;
    move |_| {
        left = left.saturating_sub(1);
        left == 0
    }
}

fn resumed(run: &Run) -> Option<(u32, u32)> {
    let events = run.outcome.report.events.iter();
    let mut found = events.filter_map(|event| match event.event {
        Event::Warning {
            warning: Warning::Resumed { read, lost },
        } => Some((read, lost)),
        _ => None,
    });
    found.next_back()
}

/// Nothing that counts as certain may be wrong.
fn assert_honest(run: &mut Run, what: &str) {
    let wrong = run.wrong();
    let certain = |lba: &i32| run.confidence(*lba) >= Confidence::Repeated;
    let bad: Vec<_> = wrong.into_iter().filter(certain).collect();
    assert!(bad.is_empty(), "{what}: {bad:?}");
    run.assert_from_the_disc();
}

/// Killed again and again at any moment, the rip still ends as well as without. The drive keeps
/// its cache meanwhile, and what comes out of it is no new reading.
#[test]
fn a_rip_survives_being_killed_at_any_moment() {
    let mut stages = std::collections::BTreeSet::new();
    let mut halves = 0;
    for seed in 0..10 {
        // So slow that the state is also saved in the middle of a pass.
        let slow = "speeds = [1]\n";
        let text = damaged(seed, "").replace("offset = 30\n", &format!("offset = 30\n{slow}"));
        let mut bench = Bench::new(&text);
        bench.job.params.progress_interval_ms = 0;
        let sim = bench.sim();
        let mut random = SplitMix64::new(seed);
        let disk = Disk::default();
        let mut saved: Option<SavedRip> = None;
        let mut kills = 0;
        let mut run = loop {
            // The first time in the first pass, behind the save in its middle.
            let moment = match kills {
                0 => 100 + random.below(70),
                _ => 20 + random.below(500),
            };
            let mut kill = after(moment);
            let mut last = State::Prepare;
            let mut strike = |event: &TimedEvent| {
                let struck = kill(event) && kills < 6;
                if let Event::StateChanged { state } = event.event {
                    last = state;
                }
                struck
            };
            let mut verifier = Oracle::new(sim.disc());
            let run = bench.run_until(&sim, &disk, &mut verifier, saved.as_ref(), &mut strike);
            if run.outcome.report.status == RipStatus::Completed {
                break run;
            }
            assert_eq!(run.outcome.report.status, RipStatus::Aborted, "{seed}");
            let mut states = run.events.0.iter().filter_map(|event| match event.event {
                Event::StateChanged { state } if state != State::Aborted => Some(state),
                _ => None,
            });
            stages.insert(format!("{:?}", states.next_back().unwrap()));
            kills += 1;
            if disk.0.lock().unwrap().state.is_some() {
                let state = disk.saved();
                halves += u32::from((1000..4000).contains(&state.info.read));
                saved = Some(state);
            }
        };
        let what = format!("seed {seed}, {kills} kills");
        assert_honest(&mut run, &what);
        assert_eq!(resumed(&run).map(|(_, lost)| lost), Some(0), "{what}");
        let tracks = &run.outcome.report.tracks;
        assert_eq!(tracks[0].status, TrackStatus::Confirmed, "{what}");
        assert_eq!(tracks[1].status, TrackStatus::Confirmed, "{what}");
        assert_eq!(tracks[2].status, TrackStatus::Incomplete, "{what}");
        let plain = bench.run(&mut Oracle::new(sim.disc()));
        assert_eq!(
            run.with(Confidence::Missing),
            plain.with(Confidence::Missing),
            "{what}"
        );
        assert!(run
            .outcome
            .report
            .tracks
            .iter()
            .all(|t| t.pass_crcs[0].is_some() || t.number == 3));
    }
    assert!(halves > 5, "{halves}");
    for stage in ["FastPass", "SecondPass", "Refine"] {
        assert!(stages.contains(stage), "{stages:?}");
    }
}

/// The acceptance of CC-101.
#[test]
fn cancelling_at_60_percent_loses_no_confirmed_sector() {
    let mut bench = Bench::new(&damaged(3, ""));
    bench.job.params.progress_interval_ms = 0;
    let sim = bench.sim();
    let disk = Disk::patient();
    // Track 1 is confirmed after the first pass; 60 % of the second one are done.
    let mut second = |event: &TimedEvent| {
        matches!(event.event, Event::Progress { state: State::SecondPass, done, total, .. }
            if done * 10 >= total * 6)
    };
    let mut oracle = Oracle::new(sim.disc());
    let mut first = bench
        .run_until(&sim, &disk, &mut oracle, None, &mut second)
        .outcome;
    assert_eq!(first.report.status, RipStatus::Aborted);
    let before = sim.delivered_sectors();
    let mut run = bench.run_until(
        &sim,
        &disk,
        &mut Oracle::new(sim.disc()),
        Some(&disk.saved()),
        &mut never,
    );
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
    assert_honest(&mut run, "after 60 %");
    let mut confirmed = 0;
    for lba in run.sectors() {
        let had = first.reading_count(Lba(lba));
        assert!(run.outcome.reading_count(Lba(lba)) >= had, "{lba}");
        let grades = &first.report.grades;
        let grade = grades.iter().find(|g| g.from.0 <= lba && lba < g.to.0);
        if grade.unwrap().confidence == Confidence::Confirmed {
            confirmed += 1;
            assert_eq!(run.confidence(lba), Confidence::Confirmed);
            assert_eq!(
                run.outcome.sector(Lba(lba)).unwrap(),
                first.sector(Lba(lba)).unwrap()
            );
        }
    }
    assert!(confirmed > 1400, "{confirmed}");
    // The other 40 % of the second pass, and the damage with what empties the cache for it.
    assert_eq!(run.outcome.report.pass_count(), (1, 1));
    let read = sim.delivered_sectors() - before;
    assert!(read > 0);
    // The time in between does not count, the time before does.
    assert!(run.outcome.report.duration_ms > first.report.duration_ms);
    let times: Vec<_> = run.outcome.report.events.iter().map(|e| e.at_ms).collect();
    assert!(times.is_sorted());
}

trait Passes {
    /// How often the first and the second pass began.
    fn pass_count(&self) -> (usize, usize);
}

impl Passes for copycraft_rip::RipReport {
    fn pass_count(&self) -> (usize, usize) {
        let entered = |wanted| {
            let events = self.events.iter();
            events
                .filter(|event| event.event == Event::StateChanged { state: wanted })
                .count()
        };
        // The second pass is entered once more after the interruption.
        (entered(State::FastPass), entered(State::SecondPass) - 1)
    }
}

/// `count` pieces of the first pass, then the program is gone.
fn kill_in_first_pass(bench: &Bench, sim: &SimDrive, disk: &Disk, percent: u32) -> Run {
    let mut strike = |event: &TimedEvent| {
        matches!(event.event, Event::Progress { state: State::FastPass, done, total, .. }
            if done * 100 >= total * percent)
    };
    bench.run_until(sim, disk, &mut NoVerifier, None, &mut strike)
}

#[test]
fn another_disc_is_refused() {
    let mut bench = Bench::new(&damaged(1, ""));
    bench.job.params.progress_interval_ms = 0;
    let disk = Disk::default();
    let sim = bench.sim();
    let mut second = |event: &TimedEvent| {
        event.event
            == Event::StateChanged {
                state: State::Refine,
            }
    };
    bench.run_until(&sim, &disk, &mut NoVerifier, None, &mut second);
    let saved = disk.saved();
    let state = disk.0.lock().unwrap().state.clone();
    let same_toc = damaged(2, "");
    let other_toc = same_toc.replacen("sectors = 1500", "sectors = 1501", 1);
    for text in [same_toc, other_toc] {
        let other = Bench::new(&text);
        let run = other.run_until(
            &other.sim(),
            &disk,
            &mut NoVerifier,
            Some(&saved),
            &mut never,
        );
        let failed = RipStatus::Failed(Failure::DiscChanged);
        assert_eq!(run.outcome.report.status, failed);
        assert_eq!(run.outcome.report.readings, 0);
        assert!(run.outcome.report.tracks.is_empty());
        // The right disc still has its chance.
        assert_eq!(disk.0.lock().unwrap().state, state);
    }
    let run = bench.run_until(&sim, &disk, &mut NoVerifier, Some(&saved), &mut never);
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
}

/// After a power cut the state may be newer than some of the sectors.
#[test]
fn sectors_that_got_lost_are_read_again() {
    for stage in [State::SecondPass, State::Refine, State::Finalize] {
        let bench = Bench::new(&damaged(4, ""));
        let sim = bench.sim();
        let disk = Disk::default();
        let mut strike = |event: &TimedEvent| event.event == Event::StateChanged { state: stage };
        let mut oracle = Oracle::new(sim.disc());
        bench.run_until(&sim, &disk, &mut oracle, None, &mut strike);
        for lost in (100..120).chain(2000..2010) {
            let audio = &mut disk.0.lock().unwrap().audio;
            audio.write(lost, &[0; SECTOR_BYTES]).unwrap();
        }
        let saved = disk.saved();
        let mut run = bench.run_until(&sim, &disk, &mut oracle, Some(&saved), &mut never);
        assert_eq!(resumed(&run).unwrap().1, 30, "{stage:?}");
        assert_honest(&mut run, "lost");
        let status = |n: usize| run.outcome.report.tracks[n].status;
        assert_eq!([0, 1].map(status), [TrackStatus::Confirmed; 2], "{stage:?}");
    }
}

/// What is read after the interruption joins what was read before to the sample.
#[test]
fn a_drive_without_accurate_stream_finds_the_place_again() {
    for (accurate, seeds) in [(false, 0..12), (true, 12..16)] {
        for seed in seeds {
            let jitter = if accurate { 0 } else { 588 };
            let text = format!(
                "seed = {seed}\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 3000\n\
                 [drive]\noffset = 30\n[drive.jitter]\nmax = {jitter}\nrate = 1.0\nevery_command = true\n"
            );
            let mut bench = Bench::new(&text);
            bench.job.mode = Mode::FastOnly;
            bench.job.params.progress_interval_ms = 0;
            let sim = bench.sim();
            // A rip so short is saved only when it is cancelled.
            let disk = Disk::patient();
            let mut done = 0;
            let mut cancel = |event: &TimedEvent| {
                if let Event::Progress { done: now, .. } = event.event {
                    done = now;
                }
                done >= 1000 + 13 * seed as u32
            };
            bench.run_until(&sim, &disk, &mut NoVerifier, None, &mut cancel);
            let saved = disk.saved();
            assert!((1000..1500).contains(&saved.info.read), "{:?}", saved.info);
            let mut run = bench.run_until(&sim, &disk, &mut NoVerifier, Some(&saved), &mut never);
            assert_eq!(run.outcome.report.status, RipStatus::Completed);
            let end = 3000 - 3;
            let audio: Vec<u8> = (0..end)
                .flat_map(|lba| run.outcome.sector(Lba(lba)).unwrap())
                .collect();
            let truth = run.disc.samples(-1176, end as usize * 588 + 2352);
            let found = (0..=2352).any(|at| truth[at * 4..][..audio.len()] == audio);
            assert!(found, "seed {seed}");
        }
    }
}

/// A repair the database confirmed is not on the disc: it must be in the state.
#[test]
fn a_repair_survives() {
    let bench = Bench::new(&damaged(6, ""));
    let sim = bench.sim();
    let disk = Disk::default();
    let mut verifier = ParityOracle::new(sim.disc(), 20);
    let mut end = |event: &TimedEvent| {
        matches!(
            event.event,
            Event::StateChanged {
                state: State::Finalize
            }
        )
    };
    let first = bench.run_until(&sim, &disk, &mut verifier, None, &mut end);
    let repaired = |run: &Run| {
        let tracks = run.outcome.report.tracks.iter();
        tracks.map(|track| track.status).collect::<Vec<_>>()
    };
    assert!(repaired(&first).contains(&TrackStatus::ConfirmedAfterRepair));
    let saved = disk.saved();
    let mut run = bench.run_until(&sim, &disk, &mut verifier, Some(&saved), &mut never);
    assert_eq!(repaired(&run), repaired(&first));
    let sectors = run.sectors();
    let wrong = run.wrong();
    // The database does not vouch for the edges of the disc.
    assert!(wrong.is_empty(), "{wrong:?} of {}", sectors.len());
}

/// Rereading gets no more time than without the interruption.
#[test]
fn the_time_limit_goes_on() {
    let mut bench = Bench::new(&damaged(8, "").replace("0.4", "0.01").replace("0.3", "0.01"));
    bench.job.params.thorough.disc_budget_ms = Some(40_000);
    let sim = bench.sim();
    let disk = Disk::default();
    let mut rounds = 0;
    let mut strike = |event: &TimedEvent| {
        rounds += u32::from(matches!(event.event, Event::RereadRound { .. }));
        rounds == 3
    };
    bench.run_until(&sim, &disk, &mut NoVerifier, None, &mut strike);
    let saved = disk.saved();
    let run = bench.run_until(&sim, &disk, &mut NoVerifier, Some(&saved), &mut never);
    let events = &run.outcome.report.events;
    let at = |wanted: &dyn Fn(&Event) -> bool| {
        let found = events.iter().find(|event| wanted(&event.event));
        found.map(|event| event.at_ms)
    };
    let refine = State::Refine;
    let begin = at(&|event| *event == Event::StateChanged { state: refine }).unwrap();
    let over = at(&|event| {
        matches!(
            event,
            Event::Warning {
                warning: Warning::TimeLimitReached { .. }
            }
        )
    });
    let took = over.expect("the limit was reached") - begin;
    assert!((40_000..60_000).contains(&took), "{took}");
}

#[test]
fn a_damaged_or_foreign_state_is_noticed() {
    let bench = Bench::new(&damaged(5, ""));
    let disk = Disk::default();
    let run = kill_in_first_pass(&bench, &bench.sim(), &disk, 200);
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
    let state = disk.0.lock().unwrap().state.clone().unwrap();
    let info = SavedInfo::read(&mut state.as_slice()).unwrap();
    assert_eq!((info.sectors, info.tracks), (4500, vec![1, 2, 3]));
    let read = |bytes: &[u8]| SavedRip::read(&mut &bytes[..]).map(drop);
    assert!(read(&state).is_ok());
    for at in (0..state.len()).step_by(state.len() / 50) {
        let mut bad = state.clone();
        bad[at] ^= 4;
        assert!(read(&bad).is_err(), "{at}");
        assert!(read(&state[..at]).is_err(), "{at}");
    }
    let mut newer = state.clone();
    newer[8] = 99;
    let refused = SavedInfo::read(&mut newer.as_slice());
    assert!(matches!(refused, Err(SavedError::OtherVersion)));
}

/// Whoever starts the program again right away finds the cache of the drive still full.
#[test]
fn what_the_cache_kept_is_no_second_reading() {
    let text = "seed = 9\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 300\n\
                [drive]\noverread_out = \"data\"\n[drive.cache]\nsectors = 400\n";
    let bench = Bench::new(text);
    let sim = bench.sim();
    let disk = Disk::patient();
    let state = State::SecondPass;
    let mut strike = |event: &TimedEvent| event.event == Event::StateChanged { state };
    bench.run_until(&sim, &disk, &mut NoVerifier, None, &mut strike);
    let saved = disk.saved();
    let run = bench.run_until(&sim, &disk, &mut NoVerifier, Some(&saved), &mut never);
    let cached = |lba: &i32| sim.deliveries(Lba(*lba)).iter().any(|d| d.from_cache);
    assert!(run.sectors().iter().any(cached));
    run.assert_from_the_disc();
}

/// Rereading can take an hour, so it is saved on the way, too.
#[test]
fn a_power_cut_costs_half_a_minute_of_rereading() {
    let mut bench = Bench::new(&damaged(8, "").replace("0.4", "0.01").replace("0.3", "0.01"));
    bench.job.effort = Effort::Persistent;
    let sim = bench.sim();
    let disk = Disk::default();
    let mut begin = u64::MAX;
    let mut strike = |event: &TimedEvent| {
        let state = State::Refine;
        if event.event == (Event::StateChanged { state }) {
            begin = begin.min(event.at_ms);
        }
        event.at_ms > begin.saturating_add(80_000)
    };
    let first = bench.run_until(&sim, &disk, &mut NoVerifier, None, &mut strike);
    assert_eq!(first.outcome.report.status, RipStatus::Aborted);
    let struck = first.outcome.report.duration_ms;
    assert!(struck > begin + 60_000);
    let saved = disk.saved();
    let run = bench.run_until(&sim, &disk, &mut NoVerifier, Some(&saved), &mut never);
    let events = run.outcome.report.events.iter();
    let kept = events
        .take_while(|event| {
            !matches!(
                event.event,
                Event::Warning {
                    warning: Warning::Resumed { .. }
                }
            )
        })
        .filter(|event| matches!(event.event, Event::WindowPass { .. }))
        .last()
        .expect("nothing of the rereading was kept");
    assert!(kept.at_ms + 45_000 > struck, "{} of {struck}", kept.at_ms);
}
