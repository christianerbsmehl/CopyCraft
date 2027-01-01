//! Acceptance of the engine over many fault plans (kernel-spec 12, CC-033).
//!
//! `cargo test --test acceptance -- --nocapture` shows the report.

mod common;

use std::{
    collections::HashSet,
    fmt::Write,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Mutex,
    },
    time::Duration,
};

use common::{rounds::rounds, spec, Bench, Oracle, ParityOracle, Run, UNCOVERED};
use copycraft_core::{Confidence, Effort, Lba, RipParams, SplitMix64, SECTOR_BYTES};
use copycraft_drive::{C2Trust, Clock, Drive, MmcDrive, Timeouts, Want};
use copycraft_drive_sim::{FaultKind, SimDrive};
use copycraft_rip::{
    replay_grades, vote, Ballot, Event, NoVerifier, Note, Reason, RepairOrder, RipStatus, State,
    Suspicion, TrackStatus, TrackVerdict, Warning, Weights,
};

const RANDOM_PLANS: u64 = 220;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Database {
    None,
    /// Checksums of whole tracks.
    Tracks,
    /// Also parity data for so many sectors.
    Parity(usize),
}

struct Plan {
    name: String,
    text: String,
    database: Database,
    effort: Effort,
}

const DISC: &str = "[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 400\n[[disc.tracks]]\npregap = 60\nsectors = 300\n";

/// Each kind of fault alone, against each kind of database.
fn plans_by_hand() -> Vec<Plan> {
    let faults = [
        ("clean", ""),
        ("flaky", "kind = \"flaky\"\nrate = 0.01"),
        ("flaky bursts", "kind = \"flaky\"\nrate = 0.08\nburst = 60"),
        (
            "flaky at speed",
            "kind = \"flaky\"\nrate = 0.6\nabove_speed = 8",
        ),
        ("hopeless noise", "kind = \"flaky\"\nrate = 0.9"),
        ("stuck", "kind = \"stuck\"\nbytes = 2"),
        (
            "silently stuck",
            "kind = \"stuck\"\nbytes = 2\nsilent = true",
        ),
        (
            "stuck at speed",
            "kind = \"stuck\"\nabove_speed = 8\nsilent = true",
        ),
        (
            "rarely right",
            "kind = \"rare\"\ncorrect = 0.2\nsilent = true",
        ),
        (
            "rarely right, varying",
            "kind = \"rare\"\ncorrect = 0.2\nbytes = 4\nvarying = true",
        ),
        ("unreadable", "kind = \"unreadable\"\ndelay_ms = 300"),
        (
            "unreadable at first",
            "kind = \"unreadable\"\nuntil_attempt = 4\ndelay_ms = 300",
        ),
        (
            "unreadable at speed",
            "kind = \"unreadable\"\nabove_speed = 16\ndelay_ms = 300",
        ),
        ("one hang", "kind = \"hang\"\nseconds = 20.0"),
    ];
    let mut plans = Vec::new();
    for (name, fault) in faults {
        for (drive, c2) in [("perfect C2", "hit = 1.0"), ("dead C2", "hit = 0.0")] {
            for database in [Database::None, Database::Tracks, Database::Parity(3)] {
                let mut text = format!("seed = 5\n{DISC}[drive.c2]\n{c2}\n");
                if !fault.is_empty() {
                    write!(text, "[[faults]]\nfrom = 150\nto = 153\n{fault}\n").unwrap();
                }
                plans.push(Plan {
                    name: format!("{name}, {drive}, {database:?}"),
                    text,
                    database,
                    effort: Effort::Thorough,
                });
            }
        }
    }
    plans
}

fn pick<'a>(rng: &mut SplitMix64, options: &[&'a str]) -> &'a str {
    options[rng.below(options.len() as u64) as usize]
}

/// Disc, drive and faults by chance.
fn random_plan(seed: u64) -> Plan {
    let mut rng = SplitMix64::keyed(33, &[seed]);
    let rng = &mut rng;
    let mut text = format!("seed = {seed}\n[disc]\noutside = \"noise\"\n");
    let mut length = 0;
    for number in 0..rng.between(1, 3) {
        let content = pick(
            rng,
            &[
                "\"noise\"",
                "\"noise\"",
                "\"noise\"",
                "{ tone = { period = 100 } }",
                "\"silence\"",
            ],
        );
        let pause = if number > 0 { rng.between(0, 80) } else { 0 };
        let sectors = rng.between(150, 400);
        length += pause + sectors;
        writeln!(
            text,
            "[[disc.tracks]]\npregap = {pause}\nsectors = {sectors}\ncontent = {content}"
        )
        .unwrap();
    }
    let offset = rng.between(-700, 700);
    let edge = pick(rng, &["refuse", "silence", "data"]);
    writeln!(
        text,
        "[drive]\noffset = {offset}\noverread_in = \"{edge}\"\noverread_out = \"{edge}\"\nspeeds = {}",
        pick(rng, &["[4, 8, 16, 24, 40]", "[8, 24, 48]", "[10, 32]", "[24]"])
    )
    .unwrap();
    writeln!(
        text,
        "[drive.c2]\n{}",
        pick(
            rng,
            &[
                "hit = 1.0",
                "hit = 1.0\nfalse_alarm = 0.001",
                "hit = 0.97",
                "hit = 0.5",
                "hit = 0.0",
                "hit = 1.0\nshift = 3",
                "supported = false",
            ]
        )
    )
    .unwrap();
    writeln!(
        text,
        "[drive.cache]\nsectors = {}\nreplacement = \"{}\"",
        [0, 0, 20, 60][rng.below(4) as usize],
        pick(rng, &["ring", "least_recently_used"])
    )
    .unwrap();
    if rng.chance(0.2) {
        writeln!(
            text,
            "[drive.jitter]\nmax = {}\nrate = 0.3",
            rng.between(1, 30)
        )
        .unwrap();
    }
    for _ in 0..rng.between(0, 4) {
        let from = rng.between(0, length - 8);
        let kind = match rng.below(8) {
            0..=2 => format!(
                "kind = \"flaky\"\nrate = {}\nburst = {}",
                [0.0005, 0.01, 0.05, 0.1, 0.3, 0.7][rng.below(6) as usize],
                [1, 1, 24][rng.below(3) as usize]
            ),
            3 => format!("kind = \"stuck\"\nbytes = {}", rng.between(1, 20)),
            4 => format!(
                "kind = \"rare\"\ncorrect = {}\nbytes = {}\nvarying = {}",
                [0.1, 0.4, 0.7, 0.9][rng.below(4) as usize],
                rng.between(1, 9),
                rng.chance(0.5)
            ),
            5 => "kind = \"unreadable\"\ndelay_ms = 200".to_owned(),
            6 => format!(
                "kind = \"unreadable\"\nuntil_attempt = {}\ndelay_ms = 200",
                rng.between(2, 6)
            ),
            _ => "kind = \"hang\"\nseconds = 20.0".to_owned(),
        };
        writeln!(
            text,
            "[[faults]]\nfrom = {from}\nto = {}\nsilent = {}{}\n{kind}",
            from + rng.between(1, 7),
            rng.chance(0.3),
            if rng.chance(0.3) {
                "\nabove_speed = 10"
            } else {
                ""
            }
        )
        .unwrap();
    }
    Plan {
        name: format!("random {seed}"),
        text,
        database: [
            Database::None,
            Database::None,
            Database::Tracks,
            Database::Parity(4),
        ][rng.below(4) as usize],
        effort: [Effort::Fast, Effort::Thorough, Effort::Thorough][rng.below(3) as usize],
    }
}

fn plans() -> Vec<Plan> {
    let mut plans = plans_by_hand();
    plans.extend((0..RANDOM_PLANS).map(random_plan));
    plans
}

impl Plan {
    fn bench(&self) -> Bench {
        let mut bench = Bench::new(&self.text);
        bench.job.effort = self.effort;
        bench
    }

    fn run(&self, bench: &Bench) -> Run {
        let sim = bench.sim();
        let disc = sim.disc();
        match self.database {
            Database::None => bench.run_on(sim, &mut NoVerifier),
            Database::Tracks => bench.run_on(sim, &mut Oracle::new(disc)),
            Database::Parity(capacity) => bench.run_on(sim, &mut ParityOracle::new(disc, capacity)),
        }
    }
}

/// Calls `work` for every item on several threads, but leaves some of the machine to others.
fn in_parallel<T: Sync>(items: &[T], work: impl Fn(&T) + Sync) {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2));
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    work(item);
                }
            });
        }
    });
}

#[derive(Default)]
struct Sums {
    plans: usize,
    correctable: usize,
    sectors: usize,
    missing: usize,
    uncertain: usize,
    repeated: usize,
    confirmed: usize,
    wrong_uncertain: usize,
    readings: u64,
    /// Wrong and repeated, each with what is known about it.
    silent: Vec<String>,
    problems: Vec<String>,
}

/// Whether the drive delivers every byte right often enough (A2). A constant wrong value must be
/// reported by a C2 that can be trusted: two equal wrong readings look like two right ones.
fn is_correctable(bench: &Bench) -> bool {
    let trusted = bench.job.profile.c2 == C2Trust::Trusted;
    let spec = &bench.spec;
    let steady = spec.drive.jitter.max == 0;
    let whole = spec.drive.offset == 0 || bench.job.profile.overread_in;
    steady
        && whole
        && bench.job.effort == Effort::Thorough
        && spec.faults.iter().enumerate().all(|(n, fault)| {
            let reported = trusted && !fault.silent;
            let least = if reported { 0.7 } else { 0.9 };
            let alone = (spec.faults.iter().skip(n + 1))
                .all(|other| other.to <= fault.from || fault.to <= other.from);
            alone
                && match fault.kind {
                    FaultKind::Flaky { rate, .. } => 1.0 - rate >= least,
                    FaultKind::Rare {
                        correct, varying, ..
                    } => correct >= least && (varying || reported),
                    FaultKind::Unreadable { until_attempt, .. } => {
                        until_attempt.is_some_and(|attempt| attempt <= 3)
                    }
                    FaultKind::Hang { times, .. } => times == 1,
                    FaultKind::Stuck { .. } => false,
                    _ => true,
                }
        })
}

/// A1, A2, A3, A5 and A7 for one plan.
fn check(plan: &Plan, sums: &Mutex<Sums>) {
    let bench = plan.bench();
    let mut run = plan.run(&bench);
    let mut problems = Vec::new();
    let mut silent = Vec::new();
    let mut problem = |text: String| problems.push(format!("{}: {text}", plan.name));
    let wrong = run.wrong();
    let report = run.outcome.report.clone();
    if report.status != RipStatus::Completed {
        problem(format!("{:?}", report.status));
    }
    let trusted = bench.job.profile.c2 == C2Trust::Trusted;
    let least = bench.job.params.limits(plan.effort).min_margin;
    for &lba in &wrong {
        let disputed = report.disputed.iter().find(|d| d.sector == Lba(lba));
        match run.confidence(lba) {
            Confidence::Confirmed => problem(format!("sector {lba} is wrong and confirmed")),
            Confidence::Repeated => {
                let led = disputed.is_none_or(|sector| sector.margin >= least);
                let reported = disputed.is_some_and(|sector| {
                    trusted && sector.readings.iter().any(|r| r.marked_bytes > 0)
                });
                if !led || reported || run.outcome.reading_count(Lba(lba)) < 2 {
                    problem(format!("sector {lba} is wrong and repeated without reason"));
                }
                let fault = (bench.spec.faults.iter()).find(|f| (f.from..f.to).contains(&lba));
                let most = i64::from(bench.spec.drive.jitter.max);
                let start = i64::from(lba) * 588;
                let data = run.outcome.sector(Lba(lba)).unwrap();
                let mut grades = report.grades.iter();
                let grade = grades.find(|g| (g.from.0..g.to.0).contains(&lba));
                let edge = grade.is_some_and(|grade| grade.notes.contains(&Note::Padded));
                // Silence stands for what lies beyond the edge.
                let equals = |truth: &[u8]| {
                    let mut pairs = data.iter().zip(truth);
                    pairs.all(|(&a, &b)| a == b || edge && a == 0)
                };
                let shift =
                    (-most..=most).find(|shift| equals(&run.disc.samples(start + shift, 588)));
                let padded = edge && equals(&run.disc.sector(lba));
                silent.push(match (shift, fault) {
                    _ if padded => (lba, "edge filled with silence".to_owned()),
                    (Some(shift), _) => {
                        // Tones and patterns do not tell where they begin. That must be announced.
                        let announced = report.events.iter().any(|event| match event.event {
                            Event::Warning {
                                warning: Warning::PlaceUncertain { sector },
                            }
                            | Event::SectorSuspect {
                                from: sector,
                                cause: Suspicion::SeamAmbiguous,
                                ..
                            } => sector <= Lba(lba),
                            _ => false,
                        });
                        if !announced {
                            problem(format!("sector {lba} is shifted by {shift} in silence"));
                        }
                        (lba, format!("shifted by {shift}, announced"))
                    }
                    (None, Some(fault)) => {
                        (lba, format!("{:?}, silent {}", fault.kind, fault.silent))
                    }
                    (None, None) => {
                        problem(format!("sector {lba} is wrong without any fault"));
                        (lba, "no fault".to_owned())
                    }
                });
            }
            Confidence::Uncertain | Confidence::Missing => {}
        }
    }
    let correctable = is_correctable(&bench);
    if correctable && !wrong.is_empty() {
        problem(format!("correctable, but wrong: {wrong:?}"));
    }
    if plan.database != Database::None {
        for track in &report.tracks {
            let covered = track.range.start.0.max(run.first() + UNCOVERED)
                ..track.range.end.0.min(run.end() - UNCOVERED);
            let bad = wrong.iter().any(|lba| covered.contains(lba));
            if bad != track.contradicts_database {
                problem(format!("track {} and the database: {bad}", track.number));
            }
            let fine = matches!(
                track.status,
                TrackStatus::Confirmed | TrackStatus::ConfirmedAfterRepair
            );
            if bad && fine || fine && !matches!(track.verdict, TrackVerdict::Match { .. }) {
                problem(format!("track {} is not {:?}", track.number, track.status));
            }
        }
    }
    // The parity data name every wrong place within their reach.
    let blamed: HashSet<i32> = (report.events.iter())
        .filter_map(|event| match event.event {
            Event::SectorSuspect {
                from,
                to,
                cause: Suspicion::ParityContradicts,
            } => Some(from.0..to.0),
            _ => None,
        })
        .flatten()
        .collect();
    for &lba in wrong.iter().filter(|lba| blamed.contains(lba)) {
        if run.confidence(lba) >= Confidence::Repeated {
            problem(format!("sector {lba} was blamed and is still trusted"));
        }
    }
    if replay_grades(&report.events) != report.grades {
        problem("the events tell other grades".into());
    }
    run.assert_from_the_disc();

    let json = |run: &Run| serde_json::to_vec(&run.outcome.report).unwrap();
    let mut again = plan.run(&bench);
    if json(&run) != json(&again) {
        problem("another run gives another report".into());
    }
    for lba in run.sectors() {
        if run.outcome.sector(Lba(lba)).unwrap() != again.outcome.sector(Lba(lba)).unwrap() {
            problem(format!("another run gives other audio in sector {lba}"));
            break;
        }
    }

    let count = |confidence| run.with(confidence).len();
    let mut sums = sums.lock().unwrap();
    sums.plans += 1;
    sums.correctable += usize::from(correctable && !bench.spec.faults.is_empty());
    sums.sectors += run.sectors().len();
    sums.missing += count(Confidence::Missing);
    sums.uncertain += count(Confidence::Uncertain);
    sums.repeated += count(Confidence::Repeated);
    sums.confirmed += count(Confidence::Confirmed);
    sums.wrong_uncertain += (wrong.iter())
        .filter(|&&lba| run.confidence(lba) == Confidence::Uncertain)
        .count();
    sums.readings += run.outcome.report.readings;
    for same in silent.chunk_by(|a, b| a.0 + 1 == b.0 && a.1 == b.1) {
        let (from, why) = &same[0];
        let line = format!(
            "{}: {from} +{}, {why}, C2 {:?}, jitter {}",
            plan.name,
            same.len(),
            bench.job.profile.c2,
            bench.spec.drive.jitter.max
        );
        sums.silent.push(line);
    }
    sums.problems.extend(problems);
}

#[test]
fn a1_a2_a3_a5_a7_hold_for_every_plan() {
    let plans = plans();
    assert!(plans.len() >= 200);
    let sums = Mutex::new(Sums::default());
    in_parallel(&plans, |plan| check(plan, &sums));
    let mut sums = sums.into_inner().unwrap();
    sums.silent.sort();
    sums.problems.sort();
    println!(
        "{} plans ({} damaged but correctable), {} sectors, {:.2} readings per sector",
        sums.plans,
        sums.correctable,
        sums.sectors,
        sums.readings as f64 / sums.sectors as f64
    );
    println!(
        "{} confirmed, {} repeated, {} uncertain ({} of them wrong), {} missing",
        sums.confirmed, sums.repeated, sums.uncertain, sums.wrong_uncertain, sums.missing
    );
    println!("{} wrong and repeated:", sums.silent.len());
    for line in &sums.silent {
        println!("  {line}");
    }
    assert!(sums.problems.is_empty(), "{:#?}", sums.problems);
    assert!(sums.correctable >= 20, "too few plans test A2");
}

/// A4: the same readings of every damaged sector, judged by both rules.
#[test]
fn a4_not_more_errors_than_rounds() {
    let plans = plans();
    let sums = Mutex::new([(0u64, 0usize); 2]);
    in_parallel(&plans, |plan| {
        let bench = plan.bench();
        let params = RipParams::default();
        let limits = params.limits(Effort::Thorough);
        // Without C2 and moving data both rules see the same.
        let weights = Weights::new(&params, C2Trust::None);
        let mut plain = bench.spec.clone();
        plain.drive = spec("[[disc.tracks]]\nsectors = 300").drive;
        let sim = SimDrive::new(plain).unwrap();
        let disc = sim.disc();
        let mut drive = MmcDrive::new(sim, Timeouts::from(&params));
        for fault in &bench.spec.faults {
            let changing = matches!(fault.kind, FaultKind::Flaky { .. } | FaultKind::Rare { .. });
            for lba in (fault.from..fault.to).filter(|_| changing) {
                let readings: Vec<Box<[u8; SECTOR_BYTES]>> = (0..limits.max_readings)
                    .filter_map(|_| {
                        let result = drive.read(Lba(lba), 1, Want::default()).ok()?;
                        Some(Box::new(result.audio.try_into().unwrap()))
                    })
                    .collect();
                if readings.len() < limits.max_readings as usize {
                    continue;
                }
                let truth = disc.sector(lba);
                let rounds = rounds(&readings, &truth);
                let ballots: Vec<Ballot<'_>> = (readings.iter().zip(0..))
                    .map(|(data, seq)| Ballot {
                        seq,
                        drive: 0,
                        data,
                        c2: None,
                    })
                    .collect();
                let mut used = 2;
                let joint = loop {
                    let decision = vote(&ballots[..used], weights).unwrap();
                    let same = ballots[..used].iter().all(|b| b.data == ballots[0].data);
                    if same || decision.margin >= limits.min_margin || used == ballots.len() {
                        let bits = decision.data.iter().zip(&truth);
                        break (bits.map(|(a, b)| (a ^ b).count_ones()).sum::<u32>(), used);
                    }
                    used += 1;
                };
                let mut sums = sums.lock().unwrap();
                for (sum, (wrong, used)) in sums.iter_mut().zip([rounds, joint]) {
                    *sum = (sum.0 + u64::from(wrong), sum.1 + used);
                }
            }
        }
    });
    let [rounds, joint] = sums.into_inner().unwrap();
    println!("rounds {rounds:?}, joint {joint:?} (wrong bits, readings)");
    assert!(joint.0 <= rounds.0 && joint.1 < rounds.1);
}

/// A6, here with every remedy the escalation has. `reread.rs` has it without a database.
#[test]
fn a6_an_unreadable_sector_costs_at_most_its_budget() {
    let time = |fault: &str| {
        let bench = Bench::new(&format!(
            "seed = 6\n[[disc.tracks]]\nsectors = 1500\n{fault}"
        ));
        let mut parity = ParityOracle::new(bench.sim().disc(), 3);
        let run = bench.run(&mut parity);
        run.sim.clock().now()
    };
    let clean = time("");
    for delay in [500, 5000, 14_000] {
        let extra = time(&format!(
            "[[faults]]\nfrom = 700\nto = 701\nkind = \"unreadable\"\ndelay_ms = {delay}\n"
        )) - clean;
        assert!(extra <= Duration::from_secs(300), "{delay} ms: {extra:?}");
    }
}

/// A disc that leads through every state.
fn eventful() -> Bench {
    let mut bench = Bench::new(&format!(
        "seed = 9\n{DISC}[[faults]]\nfrom = 100\nto = 101\nkind = \"stuck\"\nsilent = true\n\
         [[faults]]\nfrom = 200\nto = 201\nkind = \"flaky\"\nrate = 0.4\n\
         [[faults]]\nfrom = 300\nto = 301\nkind = \"unreadable\"\ndelay_ms = 200\n"
    ));
    bench.job.structure = true;
    // Otherwise the first repair leaves nothing to reread.
    bench.job.repair = RepairOrder::Last;
    bench
}

const WORKING: [State; 9] = [
    State::Prepare,
    State::Structure,
    State::FastPass,
    State::Verify,
    State::SecondPass,
    State::Refine,
    State::Verify2,
    State::Escalate,
    State::Repair,
];

fn states(run: &Run) -> Vec<State> {
    let states = run.events.0.iter().filter_map(|event| match event.event {
        Event::StateChanged { state } => Some(state),
        _ => None,
    });
    states.collect()
}

/// Drawer and log after an abort.
fn assert_clean_abort(run: &Run, waited: Duration) {
    let report = &run.outcome.report;
    assert_eq!(report.status, RipStatus::Aborted);
    assert!(waited < Duration::from_secs(2), "{waited:?}");
    assert!(!run.sim.is_locked());
    let last = &report.events.last().unwrap().event;
    assert!(matches!(last, Event::Finished { .. }));
    assert!(serde_json::to_vec(report).is_ok());
}

/// A9 at moments spread over the whole rip.
#[test]
fn a9_abort_while_a_command_runs() {
    let whole = {
        let bench = eventful();
        let mut parity = ParityOracle::new(bench.sim().disc(), 3);
        let run = bench.run(&mut parity);
        let states = states(&run);
        for state in WORKING {
            assert!(states.contains(&state), "{state:?} never came");
        }
        run.sim.commands()
    };
    let seen = Mutex::new(HashSet::new());
    let moments: Vec<u64> = (1..=60).map(|n| n * whole / 61).collect();
    in_parallel(&moments, |&number| {
        let bench = eventful();
        let sim = bench.sim();
        let (cancel, clock) = (bench.cancel.clone(), sim.clock());
        let (sender, pressed) = mpsc::channel();
        sim.on_command(move |command| {
            if command == number {
                cancel.cancel();
                let _ = sender.send(clock.now());
            }
        });
        let mut parity = ParityOracle::new(sim.disc(), 3);
        let run = bench.run_on(sim, &mut parity);
        let waited = run.sim.clock().now() - pressed.recv().unwrap();
        assert_clean_abort(&run, waited);
        let states = states(&run);
        seen.lock().unwrap().insert(states[states.len() - 2]);
    });
    let seen = seen.into_inner().unwrap();
    for state in [
        State::Structure,
        State::FastPass,
        State::SecondPass,
        State::Refine,
        State::Escalate,
    ] {
        assert!(seen.contains(&state), "{state:?} was never interrupted");
    }
}

/// A9 at the very beginning of each state, also of those without a command.
#[test]
fn a9_abort_as_a_state_begins() {
    for state in WORKING {
        let bench = eventful();
        let sim = bench.sim();
        let mut parity = ParityOracle::new(sim.disc(), 3);
        let (run, waited) = common::run_and_cancel_in(&bench, sim, &mut parity, state);
        assert_clean_abort(&run, waited);
    }
    for state in [State::Verify2, State::Repair] {
        let mut bench = eventful();
        bench.job.repair = RepairOrder::First;
        let sim = bench.sim();
        let mut parity = ParityOracle::new(sim.disc(), 3);
        let (run, waited) = common::run_and_cancel_in(&bench, sim, &mut parity, state);
        assert_clean_abort(&run, waited);
    }
}

#[test]
fn reasons_are_given_for_every_doubt() {
    let run = eventful().run(&mut NoVerifier);
    for grade in &run.outcome.report.grades {
        assert_eq!(
            grade.confidence == Confidence::Uncertain,
            !grade.reasons.is_empty()
        );
        assert!(!grade.reasons.contains(&Reason::ParityContradicts));
    }
}
