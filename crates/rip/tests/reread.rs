//! Second pass, windows, speed and budget (CC-027).

mod common;

use std::time::Duration;

use common::{run_and_press_in, Bench, Oracle, Run, UNCOVERED};
use copycraft_core::{Confidence, Lba};
use copycraft_drive::{C2Trust, Clock, Speed};
use copycraft_rip::{
    CancelToken, Event, Mode, NoVerifier, Reread, RipStatus, State, TimedEvent, Warning,
};

fn disc(sectors: u32, rest: &str) -> Bench {
    Bench::new(&format!(
        "seed = 21\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = {sectors}\n{rest}"
    ))
}

fn fault(from: i32, to: i32, kind: &str) -> String {
    format!("[[faults]]\nfrom = {from}\nto = {to}\n{kind}\n")
}

fn windows(run: &Run) -> Vec<(i32, i32, u16)> {
    run.events
        .0
        .iter()
        .filter_map(|event| match event.event {
            Event::WindowPass {
                from, to, speed, ..
            } => Some((from.0, to.0, speed.0)),
            _ => None,
        })
        .collect()
}

fn entered(run: &Run, wanted: State) -> bool {
    run.events
        .0
        .iter()
        .any(|event| event.event == Event::StateChanged { state: wanted })
}

#[test]
fn an_unknown_clean_disc_is_read_twice() {
    let mut run = disc(700, "").run(&mut NoVerifier);
    assert!(run.wrong().is_empty());
    assert_eq!(run.with(Confidence::Repeated).len(), 700);
    assert!(entered(&run, State::SecondPass));
    assert!(!entered(&run, State::Refine));
    let track = &run.outcome.report.tracks[0];
    assert_eq!(track.pass_crcs, [Some(track.crc32); 2]);
    run.assert_from_the_disc();
}

#[test]
fn a_known_disc_is_read_twice_only_at_its_edges() {
    let bench = disc(700, "");
    let mut oracle = Oracle::new(bench.sim().disc());
    let run = bench.run(&mut oracle);
    assert_eq!(run.outcome.reading_count(Lba(UNCOVERED - 1)), 2);
    assert_eq!(run.outcome.reading_count(Lba(UNCOVERED)), 1);
    assert_eq!(run.with(Confidence::Confirmed).len(), 680);
    assert_eq!(run.with(Confidence::Repeated).len(), 20);

    let mut bench = disc(700, "");
    bench.job.mode = Mode::AlwaysSecure;
    let run = bench.run(&mut oracle);
    assert_eq!(run.outcome.reading_count(Lba(300)), 2);

    bench.job.mode = Mode::FastOnly;
    let run = bench.run(&mut NoVerifier);
    assert_eq!(run.with(Confidence::Uncertain).len(), 700);
}

#[test]
fn everything_correctable_is_corrected() {
    // Every byte is right in 90 % of the readings, or in 70 % with a C2 that can be trusted.
    for (rate, hit, trust) in [(0.1, 0.0, C2Trust::None), (0.3, 1.0, C2Trust::Trusted)] {
        for seed in 0..3 {
            let mut bench = disc(
                900,
                &format!(
                    "[drive]\nc2 = {{ hit = {hit:.1} }}\n{}{}",
                    fault(300, 304, &format!("kind = \"flaky\"\nrate = {rate}")),
                    fault(
                        600,
                        603,
                        &format!("kind = \"flaky\"\nrate = {rate}\nburst = 40")
                    ),
                ),
            );
            bench.spec.seed = seed;
            bench.job.profile.c2 = trust;
            let mut run = bench.run(&mut NoVerifier);
            assert_eq!(run.wrong(), [0; 0], "rate {rate}, seed {seed}");
            let uncertain = run.with(Confidence::Uncertain);
            assert!(uncertain
                .iter()
                .all(|s| (300..304).contains(s) || (600..603).contains(s)));
        }
    }
}

#[test]
fn repetitions_come_from_the_disc_whatever_the_size_of_the_cache() {
    for (cache, sectors) in [(100, 1200), (700, 2400), (3000, 5000)] {
        for replacement in ["ring", "least_recently_used"] {
            let run = disc(
                sectors,
                &format!(
                    "[drive]\noffset = 30\ncache = {{ sectors = {cache}, replacement = \"{replacement}\" }}\n{}{}",
                    fault(500, 502, "kind = \"flaky\"\nrate = 0.02"),
                    fault(900, 901, "kind = \"rare\"\ncorrect = 0.6"),
                ),
            )
            .run(&mut NoVerifier);
            run.assert_from_the_disc();
            assert!(run.outcome.reading_count(Lba(500)) >= 5, "cache {cache}");
            let far = Lba(sectors as i32 - 5);
            assert_eq!(run.outcome.reading_count(far), 2, "cache {cache}");
        }
    }
}

#[test]
fn a_cache_that_was_measured_too_small_is_noticed() {
    let mut bench = disc(
        2000,
        &format!(
            "[drive]\ncache = {{ sectors = 700 }}\n{}",
            fault(500, 502, "kind = \"flaky\"\nrate = 0.02")
        ),
    );
    bench.job.profile.cache_sectors = Some(100);
    let mut run = bench.run(&mut NoVerifier);
    let warned = run.events.0.iter().any(|event| {
        matches!(
            event.event,
            Event::Warning {
                warning: Warning::CacheLargerThanMeasured { .. }
            }
        )
    });
    assert!(warned);
    run.assert_from_the_disc();
    assert_eq!(run.wrong(), [0; 0]);
}

#[test]
fn a_disc_smaller_than_the_cache_stays_uncertain() {
    let run = disc(800, "[drive]\ncache = { sectors = 700 }\n").run(&mut NoVerifier);
    run.assert_from_the_disc();
    assert_eq!(run.with(Confidence::Uncertain).len(), 800);
}

#[test]
fn windows_hold_the_damage_and_little_else() {
    let run = disc(3000, &fault(1500, 1501, "kind = \"flaky\"\nrate = 0.01")).run(&mut NoVerifier);
    let windows = windows(&run);
    assert!(!windows.is_empty());
    let starts: std::collections::BTreeSet<i32> = windows.iter().map(|w| w.0).collect();
    assert!(starts.len() > 1, "the start point must move");
    for (from, to, _) in windows {
        assert!(from <= 1500 && 1500 < to && to - from <= 128 + 51 + 25);
    }
    assert_eq!(run.outcome.reading_count(Lba(1000)), 2);
}

#[test]
fn slow_only_where_the_disc_is_damaged() {
    let mut run = disc(
        3000,
        &fault(1500, 1502, "kind = \"flaky\"\nrate = 0.5\nabove_speed = 8"),
    )
    .run(&mut NoVerifier);
    let speeds: Vec<u16> = windows(&run).iter().map(|window| window.2).collect();
    assert_eq!(speeds.first(), Some(&40));
    assert_eq!(speeds.last(), Some(&8));
    assert!(run.wrong().is_empty());
    assert_eq!(run.sim.speed(), Speed(40));
    let last = run
        .events
        .0
        .iter()
        .rev()
        .find_map(|event| match event.event {
            Event::SpeedChanged { actual, .. } => Some(actual),
            _ => None,
        });
    assert_eq!(last, Some(Speed(40)));
}

#[test]
fn an_unreadable_sector_costs_at_most_the_budget_of_its_window() {
    let clean = disc(3000, "").run(&mut NoVerifier).sim.clock().now();
    for delay in [500, 5000, 14_000] {
        let run = disc(
            3000,
            &fault(
                1500,
                1501,
                &format!("kind = \"unreadable\"\ndelay_ms = {delay}"),
            ),
        )
        .run(&mut NoVerifier);
        assert_eq!(run.with(Confidence::Missing), [1500]);
        let extra = run.sim.clock().now() - clean;
        assert!(extra <= Duration::from_secs(300), "{delay} ms: {extra:?}");
        assert_eq!(run.with(Confidence::Repeated).len(), 2999);
    }
}

#[test]
fn a_sector_that_can_be_read_later_is_found() {
    let mut run = disc(
        1000,
        &fault(500, 501, "kind = \"unreadable\"\nuntil_attempt = 9"),
    )
    .run(&mut NoVerifier);
    assert_eq!(run.wrong(), [0; 0]);
    assert_eq!(run.with(Confidence::Repeated).len(), 1000);
}

#[test]
fn a_drive_without_accurate_stream_is_reread_in_place() {
    let mut run = disc(
        1500,
        &format!(
            "[drive.jitter]\nmax = 300\nrate = 1.0\nevery_command = true\n{}",
            fault(700, 702, "kind = \"flaky\"\nrate = 0.02")
        ),
    )
    .run(&mut NoVerifier);
    let repeated = run.with(Confidence::Repeated).len();
    assert!(repeated >= 1490, "{repeated}");
    // The place of the first reading is the place of all.
    let first = run.outcome.sector(Lba(0)).unwrap();
    let around = run.disc.samples(-300, 1500);
    let shift = around
        .windows(first.len())
        .step_by(4)
        .position(|w| w == first)
        .unwrap() as i64
        - 300;
    for lba in (0..1498).step_by(7) {
        let truth = run.disc.samples(i64::from(lba) * 588 + shift, 588);
        assert!(
            run.outcome.sector(Lba(lba)).unwrap()[..] == truth[..],
            "{lba}"
        );
    }
}

#[test]
fn accurate_stream_lost_between_two_passes_is_noticed() {
    let mut bench = disc(900, "[drive.jitter]\nmax = 200\nrate = 1.0\n");
    // Only jumps miss, so the first pass looks perfect.
    bench.job.profile.accurate_stream = true;
    let run = bench.run(&mut NoVerifier);
    let warned = run.events.0.iter().any(|event| {
        event.event
            == Event::Warning {
                warning: Warning::AccurateStreamLost,
            }
    });
    assert!(warned);
    assert!(run.with(Confidence::Repeated).len() >= 890);
}

/// Many damaged places close together, as a scratch across the disc leaves them.
fn scratched(places: i32, cache: u32, measured: u32) -> Bench {
    let faults: String = (0..places)
        .map(|n| {
            let at = 1000 + 100 * n;
            fault(at, at + 2, "kind = \"rare\"\ncorrect = 0.6")
        })
        .collect();
    let sectors = 100 * places + 4000;
    let mut bench = disc(
        sectors as u32,
        &format!("[drive]\ncache = {{ sectors = {cache} }}\n{faults}"),
    );
    bench.job.profile.cache_sectors = Some(measured);
    bench.job.profile.c2 = C2Trust::Untrusted;
    bench
}

#[test]
fn a_round_reads_nothing_twice() {
    // The cache takes 1024 sectors to empty, far more than lies between two places.
    // Some places look healthy at first, so there are more than the 287 of the real disc.
    let mut run = scratched(340, 798, 798).run(&mut NoVerifier);
    run.assert_from_the_disc();
    let mut rounds: Vec<(u32, Vec<(i32, i32)>)> = Vec::new();
    for event in &run.events.0 {
        if let Event::WindowPass { from, to, pass, .. } = event.event {
            match rounds.last_mut() {
                Some((last, ranges)) if *last == pass => ranges.push((from.0, to.0)),
                _ => rounds.push((pass, vec![(from.0, to.0)])),
            }
        }
    }
    assert!(rounds[0].1.len() >= 287, "{} windows", rounds[0].1.len());
    for (pass, ranges) in &mut rounds {
        ranges.sort_unstable();
        let apart = ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0);
        assert!(apart, "round {pass}");
    }
    assert_eq!(run.wrong(), [0; 0]);
    let uncertain = run.with(Confidence::Uncertain).len();
    assert!(uncertain <= 6, "{uncertain} of 680 stay uncertain");
}

#[test]
fn the_speed_changes_once_per_step_and_round() {
    let run = scratched(40, 100, 100).run(&mut NoVerifier);
    let count = |wanted: fn(&Event) -> bool| {
        let events = run.events.0.iter();
        events.filter(|event| wanted(&event.event)).count()
    };
    let rounds = run.events.0.iter().filter_map(|event| match event.event {
        Event::WindowPass { pass, .. } => Some(pass as usize),
        _ => None,
    });
    let changes = count(|event| matches!(event, Event::SpeedChanged { .. }));
    // Four steps: 40, 16, 8 and 4.
    assert!(changes > 3 && changes <= 4 * rounds.max().unwrap() + 2);
    assert!(changes < count(|event| matches!(event, Event::WindowPass { .. })) / 3);
}

fn finished_early(run: &Run) -> Vec<u32> {
    let events = run.events.0.iter();
    let open = events.filter_map(|event| match event.event {
        Event::Warning {
            warning: Warning::FinishedEarly { open },
        } => Some(open),
        _ => None,
    });
    open.collect()
}

#[test]
fn who_finishes_early_gets_the_whole_disc_soon() {
    for limit in [Some(60 * 60_000), None] {
        let mut bench = scratched(150, 100, 100);
        bench.job.params.thorough.disc_budget_ms = limit;
        let (mut run, waited) = run_and_press_in(
            &bench,
            bench.sim(),
            &mut NoVerifier,
            State::Refine,
            CancelToken::finish,
        );
        assert_eq!(run.outcome.report.status, RipStatus::Completed);
        assert!(waited <= Duration::from_secs(2), "{waited:?}");
        let [open] = finished_early(&run)[..] else {
            panic!("told once, not {:?}", finished_early(&run));
        };
        let uncertain = run.with(Confidence::Uncertain).len();
        assert!(open > 0 && uncertain >= open as usize);
        assert!(run.with(Confidence::Missing).is_empty());
        for lba in run.wrong() {
            assert_eq!(run.confidence(lba), Confidence::Uncertain, "sector {lba}");
        }
    }
}

#[test]
fn finishing_early_does_not_cut_the_passes_short() {
    let bench = scratched(20, 100, 100);
    let (run, _) = run_and_press_in(
        &bench,
        bench.sim(),
        &mut NoVerifier,
        State::FastPass,
        CancelToken::finish,
    );
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
    assert!(run
        .sectors()
        .iter()
        .all(|&lba| run.outcome.reading_count(Lba(lba)) >= 2));
    assert!(windows(&run).is_empty());
    assert_eq!(finished_early(&run).len(), 1);
}

#[test]
fn a_rip_that_finishes_can_still_be_cancelled() {
    let bench = scratched(20, 100, 100);
    bench.cancel.cancel();
    bench.cancel.finish();
    assert!(bench.cancel.is_cancelled());
    let run = bench.run(&mut NoVerifier);
    assert_eq!(run.outcome.report.status, RipStatus::Aborted);
}

#[test]
fn the_time_left_is_told_while_rereading() {
    let left = |run: &Run| -> Vec<(u64, Option<u64>)> {
        let events = run.events.0.iter();
        let told = events.filter_map(|event| match event.event {
            Event::Progress {
                reread,
                reread_left_ms,
                ..
            } => {
                assert!(reread.is_some() || reread_left_ms.is_none());
                reread.map(|_| (event.at_ms, reread_left_ms))
            }
            _ => None,
        });
        told.collect()
    };
    let mut bench = scratched(150, 100, 100);
    bench.job.params.thorough.disc_budget_ms = Some(20_000);
    let told = left(&bench.run(&mut NoVerifier));
    // Always the same end.
    let ends: Vec<u64> = told.iter().map(|(at, left)| at + left.unwrap()).collect();
    assert!(told[0].1.unwrap() > 15_000 && told.last().unwrap().1.unwrap() < 2_000);
    assert!(ends.iter().max().unwrap() - ends.iter().min().unwrap() <= 1_000);

    bench.job.params.thorough.disc_budget_ms = None;
    let told = left(&bench.run(&mut NoVerifier));
    assert!(!told.is_empty() && told.iter().all(|(_, left)| left.is_none()));
}

#[test]
fn rereading_ends_when_the_time_for_the_disc_is_over() {
    let refine = |run: &Run| {
        let mut events = run.events.0.iter();
        let start = events.find(|e| {
            e.event
                == Event::StateChanged {
                    state: State::Refine,
                }
        });
        run.sim.clock().now() - Duration::from_millis(start.unwrap().at_ms)
    };
    let limit_of = |run: &Run| {
        run.events.0.iter().find_map(|event| match event.event {
            Event::Warning {
                warning: Warning::TimeLimitReached { limit_ms, open },
            } => Some((limit_ms, open)),
            _ => None,
        })
    };
    let mut bench = scratched(150, 100, 100);
    bench.job.params.thorough.disc_budget_ms = Some(20_000);
    let mut run = bench.run(&mut NoVerifier);
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
    // One command may still be on its way when the time is over.
    assert!(
        refine(&run) <= Duration::from_secs(21),
        "{:?}",
        refine(&run)
    );
    let (limit, open) = limit_of(&run).unwrap();
    assert_eq!(limit, 20_000);
    let uncertain = run.with(Confidence::Uncertain).len();
    assert!(
        open > 0 && uncertain >= open as usize,
        "{open} open, {uncertain} uncertain"
    );
    for lba in run.wrong() {
        assert_eq!(run.confidence(lba), Confidence::Uncertain, "sector {lba}");
    }

    bench.job.params.thorough.disc_budget_ms = None;
    let run = bench.run(&mut NoVerifier);
    assert!(refine(&run) > Duration::from_secs(60));
    assert_eq!(limit_of(&run), None);
}

#[test]
fn what_is_left_to_reread_is_always_known() {
    let run = scratched(150, 100, 100).run(&mut NoVerifier);
    let events = &run.events.0;
    let refine = |e: &&TimedEvent| {
        e.event
            == Event::StateChanged {
                state: State::Refine,
            }
    };
    let mut last = events.iter().find(refine).unwrap().at_ms;
    let mut live = Vec::new();
    for event in events {
        let Event::Progress {
            reread: Some(left), ..
        } = event.event
        else {
            continue;
        };
        assert!(
            event.at_ms - last <= 1_000,
            "nothing for {} ms",
            event.at_ms - last
        );
        last = event.at_ms;
        live.push(left);
    }
    assert!(live.iter().all(|left| left.places > 0 && left.sectors > 0));
    assert!(live.last().unwrap().places < live[0].places);

    // The report has every round.
    let rounds: Vec<Reread> = (run.outcome.report.events.iter())
        .filter_map(|event| match event.event {
            Event::RereadRound { reread } => Some(reread),
            _ => None,
        })
        .collect();
    assert!(rounds.len() > 10);
    assert!(rounds[0].places >= 100 && rounds[0].sectors >= rounds[0].places);
    let refining = rounds.windows(2).take_while(|pair| pair[1].round > 1);
    assert!(refining
        .into_iter()
        .all(|pair| pair[1].round == pair[0].round + 1));
}

#[test]
fn many_short_windows_do_not_hide_a_cache_measured_too_small() {
    for (places, measured) in [(287, 29), (3, 29), (30, 100)] {
        let mut run = scratched(places, 780, measured).run(&mut NoVerifier);
        run.assert_from_the_disc();
        assert_eq!(run.wrong(), [0; 0], "{places} places");
    }
}
