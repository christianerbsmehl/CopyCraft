//! Read offset, edges of the disc and overread (CC-024).

mod common;

use common::Bench;
use copycraft_core::{Confidence, Lba, SECTOR_BYTES};
use copycraft_rip::{Mode, NoVerifier, RipStatus};

const SHORT: &str = r#"
seed = 3
[disc]
outside = "noise"
[[disc.tracks]]
sectors = 40
[[disc.tracks]]
sectors = 35
"#;

/// One pass is enough to see how sectors are put together.
fn bench(offset: i32, overread: &str) -> Bench {
    let mut bench = Bench::new(&format!(
        "{SHORT}[drive]\noffset = {offset}\noverread_in = \"{overread}\"\noverread_out = \"{overread}\"\n"
    ));
    bench.job.mode = Mode::FastOnly;
    bench
}

fn all_offsets() -> impl Iterator<Item = i32> {
    -1500..=1500
}

#[test]
fn every_offset_gives_the_same_data_with_overread() {
    let expected = bench(0, "data").run(&mut NoVerifier).outcome.report;
    let crcs: Vec<u32> = expected.tracks.iter().map(|track| track.crc32).collect();
    for offset in all_offsets() {
        let mut run = bench(offset, "data").run(&mut NoVerifier);
        let found: Vec<u32> = run.outcome.report.tracks.iter().map(|t| t.crc32).collect();
        assert_eq!(found, crcs, "offset {offset}");
        assert_eq!(run.outcome.report.tracks[0].padded_samples, 0);
        assert_eq!(run.outcome.report.tracks[1].padded_samples, 0);
        if offset % 250 == 0 {
            assert!(run.wrong().is_empty());
        }
    }
}

#[test]
fn without_overread_exactly_the_missing_samples_are_filled() {
    let truth = bench(0, "refuse").sim().disc().samples(0, 75 * 588);
    for offset in all_offsets() {
        let mut run = bench(offset, "refuse").run(&mut NoVerifier);
        let report = &run.outcome.report;
        let missing = offset.unsigned_abs();
        // A positive offset lacks samples at the end, a negative one at the start.
        let expected = if offset < 0 {
            [missing, 0]
        } else {
            [0, missing]
        };
        let padded: Vec<u32> = report.tracks.iter().map(|t| t.padded_samples).collect();
        assert_eq!(padded, expected, "offset {offset}");

        let audio: Vec<u8> = (0..75)
            .flat_map(|lba| run.outcome.sector(Lba(lba)).unwrap())
            .collect();
        let gap = missing as usize * 4;
        // Sectors with no real sample at all are missing, the others keep what was read.
        let mut wanted = truth.clone();
        let silent = if offset < 0 {
            0..gap
        } else {
            wanted.len() - gap..wanted.len()
        };
        wanted[silent].fill(0);
        assert!(audio == wanted, "offset {offset}");
        assert_eq!(
            run.with(Confidence::Missing).len(),
            gap / SECTOR_BYTES,
            "offset {offset}"
        );
    }
}

#[test]
fn a_wrong_overread_promise_costs_only_the_missing_samples() {
    for offset in [-700, -30, 30, 700] {
        let mut bench = bench(offset, "refuse");
        bench.job.profile.overread_in = true;
        bench.job.profile.overread_out = true;
        let run = bench.run(&mut NoVerifier);
        assert_eq!(run.outcome.report.status, RipStatus::Completed);
        let padded: u32 = run
            .outcome
            .report
            .tracks
            .iter()
            .map(|t| t.padded_samples)
            .sum();
        assert_eq!(padded, offset.unsigned_abs());
    }
}

#[test]
fn tracks_joined_are_the_image() {
    let mut run = bench(667, "data").run(&mut NoVerifier);
    let mut joined = Vec::new();
    for track in run.outcome.report.tracks.clone() {
        assert_eq!(
            track.range.end - track.range.start,
            [40, 35][usize::from(track.number) - 1]
        );
        for lba in track.range.start.0..track.range.end.0 {
            joined.extend(run.outcome.sector(Lba(lba)).unwrap());
        }
    }
    assert!(joined == run.disc.samples(0, 75 * 588));
}

#[test]
fn c2_marks_follow_the_offset() {
    let mut bench = bench(100, "data");
    bench.spec.faults = common::spec(&format!(
        "{SHORT}[[faults]]\nkind = \"stuck\"\nfrom = 20\nto = 21\n"
    ))
    .faults;
    let run = bench.run(&mut NoVerifier);
    let suspects: Vec<i32> = run
        .events
        .0
        .iter()
        .filter_map(|event| match event.event {
            copycraft_rip::Event::SectorSuspect { from, .. } => Some(from.0),
            _ => None,
        })
        .collect();
    assert_eq!(suspects, [20]);
}

#[test]
fn small_adapter_blocks_work_with_an_offset() {
    let mut bench = bench(100, "data");
    bench.spec.drive.max_transfer = 2700;
    let mut run = bench.run(&mut NoVerifier);
    assert!(run.wrong().is_empty());
}

#[test]
fn audio_next_to_data_is_not_overread() {
    let mut bench = Bench::new(
        "seed = 1\n[disc]\n[[disc.tracks]]\nsectors = 100\ndata = true\n[[disc.tracks]]\nsectors = 100\n[drive]\noffset = -10\noverread_in = \"data\"\n",
    );
    bench.job.profile.overread_in = true;
    let run = bench.run(&mut NoVerifier);
    assert_eq!(run.outcome.report.tracks[0].padded_samples, 10);
    assert!(run.sim.deliveries(Lba(99)).is_empty());
}
