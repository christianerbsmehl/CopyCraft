//! Pauses, indexes, codes and flags (CC-031, kernel-spec 9).

mod common;

use common::Bench;
use copycraft_core::Lba;
use copycraft_rip::{DiscStructure, Event, Method, Mode, NoVerifier, Pause, RipStatus, Warning};

const PAUSES: [u32; 7] = [0, 150, 0, 1, 2, 37, 400];

fn disc() -> String {
    let mut text = String::from("seed = 3\n[disc]\nmcn = \"4006381333931\"\noutside = \"noise\"\n");
    for (n, pause) in PAUSES.iter().enumerate() {
        text += &format!(
            "[[disc.tracks]]\npregap = {pause}\nsectors = {}\nisrc = \"DEA1205000{n}7\"\n",
            407 + 53 * n
        );
        match n {
            1 => text += "pre_emphasis = true\n",
            2 => text += "copy_permitted = true\nindexes = [120, 300]\n",
            _ => {}
        }
    }
    text
}

fn bench(extra: &str) -> Bench {
    let mut bench = Bench::new(&format!("{}{extra}", disc()));
    bench.job.structure = true;
    bench.job.mode = Mode::FastOnly;
    bench
}

fn look(bench: &Bench) -> (DiscStructure, Vec<Warning>) {
    let run = bench.run(&mut NoVerifier);
    assert_eq!(run.outcome.report.status, RipStatus::Completed);
    let warnings = run.events.0.iter().filter_map(|event| match &event.event {
        Event::Warning { warning } => Some(*warning),
        _ => None,
    });
    let warnings = warnings.collect();
    (run.outcome.report.structure.unwrap(), warnings)
}

/// Starts of tracks and of their pauses, from the plan of the disc.
fn truth() -> Vec<(i32, i32)> {
    let mut at = 0;
    PAUSES
        .iter()
        .enumerate()
        .map(|(n, &pause)| {
            let start = at + pause as i32;
            let found = (at, start);
            at = start + 407 + 53 * n as i32;
            found
        })
        .collect()
}

/// Every pause and index is right or open, and what is open was announced.
fn never_wrong(found: &DiscStructure, warnings: &[Warning]) -> usize {
    let mut open = 0;
    for (track, (pause, start)) in found.tracks.iter().zip(truth()) {
        assert_eq!(track.start, Lba(start));
        match track.pause {
            Pause::Known { start, .. } => assert_eq!(start, Lba(pause), "track {}", track.number),
            Pause::Hidden { least, most } => {
                let length = (start - pause) as u32;
                assert!((least..=most).contains(&length), "track {}", track.number);
                let track = track.number;
                assert!(warnings.contains(&Warning::PauseHidden { track, least, most }));
                open += 1;
            }
            Pause::Unknown => {
                let track = track.number;
                assert!(warnings.contains(&Warning::PauseUnknown { track }));
                open += 1;
            }
        }
        let indexes = if track.number == 3 {
            vec![Lba(start + 120), Lba(start + 300)]
        } else {
            Vec::new()
        };
        let told = warnings
            .iter()
            .any(|w| matches!(w, Warning::IndexUnknown { track: t, .. } if *t == track.number));
        assert!(indexes.starts_with(&track.indexes), "{:?}", track.indexes);
        if told {
            open += 1;
        }
    }
    open
}

#[test]
fn clean_q_is_exact_to_the_sector() {
    for shift in [0, -2, 3] {
        let (found, warnings) = look(&bench(&format!("[drive]\nq_shift = {shift}\n")));
        assert_eq!(never_wrong(&found, &warnings), 0, "{warnings:?}");
        assert_eq!(found.mcn.as_deref(), Some("4006381333931"));
        assert_eq!(found.hidden_track, None);
        assert_eq!(found.tracks[2].indexes.len(), 2);
        for (n, track) in found.tracks.iter().enumerate() {
            assert_eq!(track.isrc, Some(format!("DEA1205000{n}7")));
            assert_eq!(track.pre_emphasis, n == 1);
            assert_eq!(track.copy_permitted, n == 2);
        }
    }
}

#[test]
fn disturbed_q_is_never_wrong_in_silence() {
    let runs: Vec<(u64, f64)> = (0..10)
        .flat_map(|seed| [0.3, 0.7, 0.95, 1.0].map(|rate| (seed, rate)))
        .collect();
    let threads = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for part in runs.chunks(runs.len().div_ceil(threads)) {
            scope.spawn(move || {
                for &(seed, rate) in part {
                    let mut faulty = bench(&format!(
                        "[[faults]]\nfrom = 380\nto = 560\nkind = \"q_crc\"\nrate = {rate}\n\
                         [[faults]]\nfrom = 900\nto = 5000\nkind = \"q_address\"\nshift = 5\nrate = {}\n",
                        rate / 2.0
                    ));
                    faulty.spec.seed = seed;
                    faulty.job.seed = seed;
                    let (found, warnings) = look(&faulty);
                    let open = never_wrong(&found, &warnings);
                    if rate < 0.5 {
                        assert_eq!(open, 0, "seed {seed}: {warnings:?}");
                    }
                }
            });
        }
    });
}

/// Two tracks. The codes stand in sectors 98 and 99 of every hundred, and the drive cannot tell
/// where its head is.
fn two_tracks(first: u32, pause: u32, extra: &str) -> Bench {
    let mut bench = Bench::new(&format!(
        "seed = 3\n[disc]\nmcn = \"4006381333931\"\n\
         [[disc.tracks]]\nsectors = {first}\nisrc = \"DEA120500007\"\n\
         [[disc.tracks]]\npregap = {pause}\nsectors = 700\nisrc = \"DEA120500017\"\n\
         [drive]\nposition_ahead = 8\n{extra}"
    ));
    bench.job.structure = true;
    bench.job.mode = Mode::FastOnly;
    bench
}

#[test]
fn a_pause_hidden_by_codes_has_bounds() {
    // No pause at all, one that begins in the codes, and one that is nothing but codes.
    for (first, pause, least, most) in [(700, 0, 0, 2), (699, 150, 149, 151), (698, 2, 0, 2)] {
        let (found, warnings) = look(&two_tracks(first, pause, ""));
        assert_eq!(found.tracks[1].pause, Pause::Hidden { least, most });
        let track = 2;
        assert!(warnings.contains(&Warning::PauseHidden { track, least, most }));
    }
    // Beside the codes the place is certain.
    let (found, _) = look(&two_tracks(690, 50, ""));
    assert!(matches!(
        found.tracks[1].pause,
        Pause::Known {
            start: Lba(690),
            ..
        }
    ));
}

#[test]
fn unreadable_q_is_no_code() {
    let (found, warnings) = look(&two_tracks(
        700,
        0,
        "[[faults]]\nfrom = 680\nto = 700\nkind = \"q_crc\"\nrate = 1.0\n",
    ));
    assert_eq!(found.tracks[1].pause, Pause::Unknown);
    assert!(warnings.contains(&Warning::PauseUnknown { track: 2 }));
}

#[test]
fn a_slower_speed_helps() {
    let (found, warnings) = look(&bench(
        "[[faults]]\nfrom = 380\nto = 560\nabove_speed = 8\nkind = \"q_crc\"\nrate = 1.0\n",
    ));
    assert_eq!(never_wrong(&found, &warnings), 0);
    assert!(matches!(
        found.tracks[1].pause,
        Pause::Known {
            method: Method::Halving,
            ..
        }
    ));
}

#[test]
fn positioning_replaces_a_dead_q_channel() {
    let (found, warnings) = look(&bench(
        "[[faults]]\nfrom = 0\nto = 9000\nkind = \"q_crc\"\nrate = 1.0\n",
    ));
    never_wrong(&found, &warnings);
    assert_eq!(
        found.tracks[1].pause,
        Pause::Known {
            start: Lba(407),
            method: Method::Positioning
        }
    );
}

#[test]
fn the_isrc_of_a_neighbour_is_not_taken() {
    // The head near the start of track 2 still names the code of track 1.
    let (found, _) = look(&bench(
        "[[faults]]\nfrom = 550\nto = 700\nkind = \"wrong_isrc\"\ncode = \"DEA120500007\"\nrate = 1.0\n",
    ));
    assert_eq!(found.tracks[1].isrc.as_deref(), Some("DEA120500017"));
}

#[test]
fn hidden_audio_before_track_1() {
    for (content, has_audio) in [("noise", true), ("silence", false)] {
        let text = format!(
            "seed = 1\n[[disc.tracks]]\npregap = 500\npregap_content = \"{content}\"\nsectors = 600\n"
        );
        let mut bench = Bench::new(&text);
        bench.job.structure = true;
        bench.job.mode = Mode::FastOnly;
        let (found, _) = look(&bench);
        let hidden = found.hidden_track.unwrap();
        assert_eq!((hidden.end, hidden.has_audio), (Lba(500), has_audio));
        assert!(matches!(
            found.tracks[0].pause,
            Pause::Known { start: Lba(0), .. }
        ));
    }
}
