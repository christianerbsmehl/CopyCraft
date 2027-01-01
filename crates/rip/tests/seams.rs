//! Drives without accurate stream (CC-025).

mod common;

use common::{AnyShift, Bench, Run};
use copycraft_core::Lba;
use copycraft_rip::{
    Event, Mode, NoVerifier, RipStatus, Suspicion, TrackStatus, TrackVerdict, Warning,
};

const JITTER: &str = "[drive.jitter]\nmax = 588\nrate = 1.0\nevery_command = true\n";

/// The first pass alone decides how the blocks join.
fn first_pass(text: &str) -> Bench {
    let mut bench = Bench::new(text);
    bench.job.mode = Mode::FastOnly;
    bench
}

fn seams(run: &Run) -> Vec<i32> {
    run.events
        .0
        .iter()
        .filter_map(|event| match event.event {
            Event::SectorSuspect {
                from,
                cause: Suspicion::SeamAmbiguous,
                ..
            } => Some(from.0),
            _ => None,
        })
        .collect()
}

/// The constant shift of the result in a range of sectors, if there is one.
fn shift(run: &mut Run, sectors: std::ops::Range<i32>) -> Option<i32> {
    let audio: Vec<u8> = sectors
        .clone()
        .flat_map(|lba| run.outcome.sector(Lba(lba)).unwrap())
        .collect();
    let samples = sectors.len() as i32 * 588;
    let start = sectors.start * 588 - 1176;
    let truth = run.disc.samples(start.into(), (samples + 2352) as usize);
    (0..=2352)
        .find(|&at| truth[at as usize * 4..][..audio.len()] == audio)
        .map(|at| at - 1176)
}

#[test]
fn jitter_up_to_a_whole_sector_is_removed() {
    for seed in 0..20 {
        let bench = first_pass(&format!(
            "seed = {seed}\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 400\n{JITTER}"
        ));
        let mut run = bench.run(&mut NoVerifier);
        assert_eq!(run.outcome.report.status, RipStatus::Completed);
        assert!(seams(&run).is_empty(), "seed {seed}");
        let end = 400 - 2;
        let found = shift(&mut run, 0..end);
        assert!(
            found.is_some_and(|s| s.abs() <= 588),
            "seed {seed}: {found:?}"
        );
    }
}

#[test]
fn a_seam_in_silence_is_reported() {
    let bench = first_pass(&format!(
        "seed = 5\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 300\n[[disc.tracks]]\npregap = 150\nsectors = 300\n{JITTER}"
    ));
    let mut run = bench.run(&mut NoVerifier);
    let seams = seams(&run);
    assert_eq!(seams.len(), 1, "{seams:?}");
    assert!((400..=450).contains(&seams[0]), "{seams:?}");
    assert!(shift(&mut run, 0..298).is_some());
    assert!(shift(&mut run, 452..740).is_some());
}

#[test]
fn seams_in_a_pattern_are_reported() {
    let bench = first_pass(&format!(
        "seed = 5\n[disc]\n[[disc.tracks]]\nsectors = 200\ncontent = {{ pattern = {{ period = 100 }} }}\n{JITTER}"
    ));
    let run = bench.run(&mut NoVerifier);
    assert!(!seams(&run).is_empty());
}

/// A longer overlap cannot tell more if the audio before it repeats itself. Looking for one costs
/// a real drive hours.
#[test]
fn a_pattern_costs_hardly_more_than_noise() {
    let read = |content: &str| {
        let bench = first_pass(&format!(
            "seed = 5\n[disc]\n[[disc.tracks]]\nsectors = 1000\ncontent = {content}\n{JITTER}"
        ));
        bench.run(&mut NoVerifier).sim.delivered_sectors()
    };
    let (noise, tone) = (read("\"noise\""), read("{ tone = { period = 100 } }"));
    assert!(tone < noise * 5 / 4, "noise {noise}, tone {tone}");
}

/// Behind a tone, the overlap has to reach back to where the sound was still unique.
#[test]
fn a_short_pattern_leaves_no_doubt() {
    let bench = first_pass(&format!(
        "seed = 5\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 300\n\
         [[disc.tracks]]\nsectors = 12\ncontent = {{ pattern = {{ period = 100 }} }}\n\
         [[disc.tracks]]\nsectors = 300\n{JITTER}"
    ));
    let mut run = bench.run(&mut NoVerifier);
    assert!(seams(&run).is_empty());
    assert!(shift(&mut run, 0..610).is_some());
}

#[test]
fn an_unreadable_sector_costs_only_itself_and_the_certainty_of_the_next_seam() {
    let bench = first_pass(&format!(
        "seed = 6\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 400\n{}\n[[faults]]\nkind = \"unreadable\"\nfrom = 200\nto = 201\n",
        JITTER.replace("588", "100")
    ));
    let mut run = bench.run(&mut NoVerifier);
    let missing = run.with(copycraft_core::Confidence::Missing);
    assert!((1..=3).contains(&missing.len()), "{missing:?}");
    let seams = seams(&run);
    // Nor can a drive that always misses read right up to the damage.
    assert!((1..=2).contains(&seams.len()), "{seams:?}");
    assert!(seams.iter().all(|lba| (198..=204).contains(lba)));
    assert!(shift(&mut run, 0..197).is_some());
    assert!(shift(&mut run, 204..397).is_some());
}

#[test]
fn a_false_promise_of_accurate_stream_is_noticed() {
    let mut bench = first_pass(&format!(
        "seed = 7\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 2500\n{JITTER}"
    ));
    bench.job.profile.accurate_stream = true;
    let mut run = bench.run(&mut NoVerifier);
    let warned = run.events.0.iter().any(|event| {
        event.event
            == Event::Warning {
                warning: Warning::AccurateStreamLost,
            }
    });
    assert!(warned);
    assert!(shift(&mut run, 0..2497).is_some());
}

/// The drive jumps to a wrong place now and then, which only shows in the second pass. Tracks 2 and
/// 4 have constant errors and are never confirmed.
#[test]
fn confirmed_tracks_survive_a_new_start() {
    // So short that the first pass checks no join and notices nothing.
    const LONG: i32 = 190;
    let (mut kept, mut dropped) = (0, 0);
    for seed in 0..40 {
        let mut text = format!("seed = {seed}\n[disc]\noutside = \"noise\"\n");
        text += &format!("[[disc.tracks]]\nsectors = {LONG}\n").repeat(5);
        text += "[drive]\noffset = 30\n[drive.jitter]\nmax = 300\nrate = 0.3\n";
        for at in [1, 3] {
            let at = at * LONG + 90;
            let stuck = "kind = \"stuck\"\nbytes = 3\nsilent = true";
            text += &format!("[[faults]]\nfrom = {at}\nto = {}\n{stuck}\n", at + 1);
        }
        let mut bench = Bench::new(&text);
        bench.job.profile.accurate_stream = true;
        let sim = bench.sim();
        let mut run = bench.run_on(sim.clone(), &mut AnyShift(sim.disc()));
        assert_eq!(run.outcome.report.status, RipStatus::Completed);

        let lost = Event::Warning {
            warning: Warning::AccurateStreamLost,
        };
        let events = run.events.0.iter();
        let before: Vec<u8> = events
            .take_while(|event| event.event != lost)
            .filter_map(|event| match &event.event {
                Event::VerifyResult {
                    track,
                    verdict: TrackVerdict::Match { .. },
                } => Some(*track),
                _ => None,
            })
            .collect();
        if !run.events.0.iter().any(|event| event.event == lost) || before.is_empty() {
            continue;
        }
        for &track in &before {
            let report = &run.outcome.report.tracks[usize::from(track) - 1];
            assert_eq!(report.status, TrackStatus::Confirmed, "{seed}: {track}");
            let middle = (i32::from(track) - 1) * LONG + LONG / 2;
            match run.outcome.reading_count(Lba(middle)) {
                1 => kept += 1,
                _ => dropped += 1,
            }
        }
        // Whatever was kept: everything lies at the same place, also across the borders.
        let parts = [
            0..LONG + 80,
            LONG + 100..3 * LONG + 80,
            3 * LONG + 100..5 * LONG - 4,
        ];
        let shifts = parts.map(|part| shift(&mut run, part));
        assert!(shifts[0].is_some(), "seed {seed}: {shifts:?}");
        assert!(shifts.iter().all(|s| *s == shifts[0]), "{seed}: {shifts:?}");
        assert!(seams(&run).is_empty());
    }
    // The second kind began at a wrong place itself.
    assert!(kept > 0 && dropped > 0, "kept {kept}, dropped {dropped}");
}

#[test]
fn a_drive_with_accurate_stream_reads_no_sector_twice() {
    let bench = first_pass("seed = 7\n[disc]\n[[disc.tracks]]\nsectors = 900\n");
    let run = bench.run(&mut NoVerifier);
    assert_eq!(run.sim.delivered_sectors(), 900);
}
