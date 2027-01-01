//! Real verifiers and the engine together, on simulated discs. The answers are made up here from
//! the disc itself; nothing leaves this computer.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use copycraft_core::{RipParams, Toc};
use copycraft_drive::{C2Trust, DriveIdentity, DriveProfile, MmcDrive, Timeouts};
use copycraft_drive_sim::{Disc, SimDrive};
use copycraft_encode::Format;
use copycraft_net::{Client, NetError, RealTimer, Reply, Transport};
use copycraft_rip::{CancelToken, Event, State, TimedEvent, TrackStatus};
use copycraft_session::{
    databases, offset_evidence, rip_to_files, Checks, Finished, Parts, Request,
};
use copycraft_verify::{judge_offset, Databases, OffsetFinding};

const OFFSET: i32 = 667;

fn drive(seed: u64) -> SimDrive {
    damaged_drive(seed, "")
}

fn damaged_drive(seed: u64, faults: &str) -> SimDrive {
    let text = format!(
        "seed = {seed}\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = {}\n\
         [[disc.tracks]]\nsectors = 700\npregap = 100\n[[disc.tracks]]\nsectors = 600\n\
         [drive]\noffset = {OFFSET}\noverread_in = \"data\"\noverread_out = \"data\"\n{faults}",
        500 + seed
    );
    SimDrive::from_toml(&text).unwrap()
}

fn borders(toc: &Toc) -> Vec<i64> {
    let ranges = toc
        .tracks()
        .iter()
        .map(|t| toc.track_range(t.number).unwrap());
    let ends = ranges.clone().next_back().unwrap().end.0;
    let starts = ranges.map(|range| i64::from(range.start.0) * 588);
    starts.chain([i64::from(ends) * 588]).collect()
}

fn ctdb_answer(disc: &Disc) -> Vec<u8> {
    let sectors: Vec<_> = borders(disc.toc())
        .iter()
        .map(|b| (b / 588).to_string())
        .collect();
    let mut places = borders(disc.toc());
    places[0] += 5880;
    let whole = borders(disc.toc());
    // One step, and what is left over after full steps.
    *places.last_mut().unwrap() -= 5880 + (whole[whole.len() - 1] - whole[0]) % 5880;
    let crc = |a: i64, b: i64| crc32fast::hash(&disc.samples(a, (b - a) as usize));
    let tracks: Vec<_> = places
        .windows(2)
        .map(|w| format!("{:08x}", crc(w[0], w[1])))
        .collect();
    let whole = crc(places[0], *places.last().unwrap());
    format!(
        "<ctdb><entry id=\"7\" npar=\"16\" stride=\"5880\" \
         hasparity=\"http://p.cuetools.net/7\" crc32=\"{whole:08x}\" confidence=\"12\" toc=\"{}\" trackcrcs=\"{}\"/></ctdb>",
        sectors.join(":"),
        tracks.join(" ")
    )
    .into_bytes()
}

/// Parity data by the plain way: each word is a sum over one column.
fn ctdb_parity(disc: &Disc) -> Vec<u8> {
    let borders = borders(disc.toc());
    let (start, end) = (borders[0] + 5880, borders[borders.len() - 1]);
    let rows = (end - borders[0]) / 5880 - 2;
    let audio = disc.samples(start, (rows * 5880) as usize);
    let mut sums = vec![0u16; 16 * 11_760];
    for row in audio.chunks(5880 * 4) {
        for (power, sums) in sums.chunks_mut(11_760).enumerate() {
            for (sum, word) in sums.iter_mut().zip(row.as_chunks::<2>().0) {
                for _ in 0..power {
                    *sum = (*sum << 1) ^ if *sum >> 15 == 1 { 0x100B } else { 0 };
                }
                *sum ^= u16::from_le_bytes(*word);
            }
        }
    }
    sums.iter().flat_map(|sum| sum.to_le_bytes()).collect()
}

/// Version 1 for a drive that is far off, by the published formula.
fn accuraterip_answer(disc: &Disc, url: &str) -> Vec<u8> {
    let name = url.rsplit('/').next().unwrap().trim_end_matches(".bin");
    let mut body = vec![3];
    for id in name.split('-').skip(2) {
        body.extend(u32::from_str_radix(id, 16).unwrap().to_le_bytes());
    }
    let borders = borders(disc.toc());
    for (track, pair) in borders.windows(2).enumerate() {
        let samples = disc.samples(pair[0], (pair[1] - pair[0]) as usize);
        let (mut crc, mut probe) = (0u32, 0u32);
        for (place, sample) in (1i64..).zip(samples.as_chunks::<4>().0) {
            let value = u32::from_le_bytes(*sample);
            let last = pair[1] - pair[0] - 2940;
            if (track > 0 || place >= 2940) && (track < 2 || place <= last) {
                crc = crc.wrapping_add(value.wrapping_mul(place as u32));
            }
            let inside = place - 450 * 588;
            if (1..=588).contains(&inside) {
                probe = probe.wrapping_add(value.wrapping_mul(inside as u32));
            }
        }
        body.push(8);
        body.extend(crc.to_le_bytes());
        body.extend(probe.to_le_bytes());
    }
    body
}

/// Knows one disc, or none.
struct Fake {
    disc: Option<Disc>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Transport for Fake {
    fn get(&self, url: &str, _: Duration, _: usize) -> Result<Reply, NetError> {
        self.asked.lock().unwrap().push(url.to_owned());
        let body = self.disc.as_ref().map(|disc| match url {
            "http://p.cuetools.net/7" => ctdb_parity(disc),
            _ if url.contains("ctdb") => ctdb_answer(disc),
            _ => accuraterip_answer(disc, url),
        });
        Ok(Reply {
            status: if body.is_some() { 200 } else { 404 },
            retry_after: None,
            location: None,
            body: body.unwrap_or_default(),
        })
    }
}

struct Run {
    finished: Finished,
    databases: Databases,
    states: Vec<State>,
    /// Sectors of the second pass.
    read_again: u32,
    asked: Vec<String>,
}

fn run(drive: SimDrive, known: Option<Disc>, offset: Option<i32>, checks: Checks) -> Run {
    let folder = tempfile::tempdir().unwrap();
    let request = Request {
        folder: folder.path().join("music"),
        format: Format::Wav,
        profile: Some(DriveProfile {
            identity: DriveIdentity {
                vendor: "COPYCRFT".into(),
                model: "SIMULATED DRIVE".into(),
                firmware: "1.00".into(),
            },
            accurate_stream: true,
            cache_sectors: Some(0),
            c2: C2Trust::None,
            overread_in: true,
            overread_out: true,
            offset,
            ..DriveProfile::default()
        }),
        ..Request::default()
    };
    let asked = Arc::new(Mutex::new(Vec::new()));
    let fake = Fake {
        disc: known,
        asked: asked.clone(),
    };
    let client = Client::new(Box::new(fake), Box::new(RealTimer::default()), None);
    let mut databases = databases(&Arc::new(client), checks);
    let mut states = Vec::new();
    let mut read_again = 0;
    let clock = drive.clock();
    let mut drive = MmcDrive::new(drive, Timeouts::from(&RipParams::default()));
    let finished = rip_to_files(
        &request,
        Parts {
            library: None,
            drive: &mut drive,
            clock: &clock,
            verifier: &mut databases,
            sink: &mut |event: &TimedEvent| match event.event {
                Event::StateChanged { state } => states.push(state),
                Event::Progress {
                    state: State::SecondPass,
                    total,
                    ..
                } => read_again = read_again.max(total),
                _ => {}
            },
            cancel: &CancelToken::default(),
        },
        &mut |_| {},
    )
    .unwrap();
    let asked = asked.lock().unwrap().clone();
    Run {
        finished,
        databases,
        states,
        read_again,
        asked,
    }
}

const CTDB: Checks = Checks {
    ctdb: true,
    accuraterip: false,
};
const BOTH: Checks = Checks {
    ctdb: true,
    accuraterip: true,
};
const ACCURATERIP: Checks = Checks {
    ctdb: false,
    accuraterip: true,
};

fn all(run: &Run, status: TrackStatus) -> bool {
    run.finished
        .report
        .tracks
        .iter()
        .all(|t| t.status == status)
}

#[test]
fn a_known_disc_is_done_after_one_pass() {
    for checks in [CTDB, ACCURATERIP, BOTH] {
        let drive = drive(1);
        let disc = drive.disc();
        let run = run(drive, Some(disc), Some(OFFSET), checks);
        assert!(
            all(&run, TrackStatus::Confirmed),
            "{checks:?} {:?}",
            run.finished.report.tracks
        );
        assert!(!run.states.contains(&State::Escalate), "{:?}", run.states);
        // Only the edges, for which no database vouches, are read twice (kernel-spec 7.4).
        // CTDB leaves out ten sectors at the start, and ten and the odd one of 1901 at the end.
        let edges = if checks.accuraterip { 10 } else { 21 };
        assert!(run.read_again <= edges, "{checks:?} {}", run.read_again);
        assert!(!run.states.contains(&State::Refine), "{:?}", run.states);
        assert_eq!(run.databases.shifts()[0].samples, 0);
    }
}

#[test]
fn an_unknown_disc_is_read_securely() {
    let run = run(drive(1), None, Some(OFFSET), BOTH);
    assert!(
        all(&run, TrackStatus::Unverified),
        "{:?}",
        run.finished.report.tracks
    );
    assert!(run.read_again > 1800, "{}", run.read_again);
    assert!(run.databases.shifts().is_empty());
    // One question for each database, with nothing but the contents of the disc.
    assert_eq!(run.asked.len(), 2, "{:?}", run.asked);
    for word in ["COPYCRFT", "SIMULATED", "1.00", "music"] {
        assert!(!run.asked.concat().contains(word));
    }
}

#[test]
fn nobody_is_asked_without_consent() {
    let drive = drive(1);
    let disc = drive.disc();
    let run = run(drive, Some(disc), Some(OFFSET), Checks::default());
    assert!(run.asked.is_empty());
    assert!(all(&run, TrackStatus::Unverified));
}

#[test]
fn an_unknown_offset_follows_from_three_known_discs() {
    let mut evidence = Vec::new();
    for (seed, expected) in [
        (1, OffsetFinding::Provisional(OFFSET)),
        (1, OffsetFinding::Provisional(OFFSET)),
        (2, OffsetFinding::Provisional(OFFSET)),
        (3, OffsetFinding::Determined(OFFSET)),
    ] {
        for (used, checks) in [(None, CTDB), (Some(6), ACCURATERIP)] {
            let drive = drive(seed);
            let disc = drive.disc();
            let run = run(drive, Some(disc), used, checks);
            // The audio is right all the same, only somewhat displaced.
            assert!(
                all(&run, TrackStatus::Confirmed),
                "{:?}",
                run.finished.report.tracks
            );
            let shifts = run.databases.shifts();
            evidence.push(offset_evidence(&run.finished.report, &shifts).unwrap());
        }
        assert_eq!(judge_offset(&evidence), expected, "disc {seed}");
    }
}

/// Damage that reads the same every time: no rereading helps, and the drive says nothing.
const SCRATCH: &str = "[[faults]]\nkind = \"stuck\"\nbytes = 40\nsilent = true\n\
                       from = 700\nto = 1000\nstroke = { angle = 40, width_mm = 2.0 }";

#[test]
fn a_scratched_disc_is_repaired_and_confirmed() {
    let clean = drive(1).disc();
    for offset in [Some(OFFSET), None] {
        let drive = damaged_drive(1, SCRATCH);
        let run = run(drive, Some(clean.clone()), offset, CTDB);
        let report = &run.finished.report;
        assert!(run.states.contains(&State::Repair), "{:?}", run.states);
        let status: Vec<_> = report.tracks.iter().map(|t| t.status).collect();
        let repaired = TrackStatus::ConfirmedAfterRepair;
        assert_eq!(status[1], repaired, "{offset:?} {status:?}");
        assert_eq!(status[0], TrackStatus::Confirmed);
        assert_eq!(status[2], TrackStatus::Confirmed);
        // Not only the database is happy: this is the audio of the disc.
        let track = &report.tracks[1];
        let first = i64::from(track.range.start.0) * 588 + i64::from(offset.unwrap_or(0) - OFFSET);
        let length = (track.range.end.0 - track.range.start.0) as usize * 588;
        assert_eq!(track.crc32, crc32fast::hash(&clean.samples(first, length)));
        // The table of contents, then the parity data, each once.
        assert_eq!(run.asked.len(), 2, "{:?}", run.asked);
        assert_eq!(run.asked[1], "http://p.cuetools.net/7");
    }
}

/// One track can be repaired at once, the other only with what the drive was unsure about.
#[test]
fn a_repaired_track_does_not_end_the_repair_of_the_others() {
    let fault =
        |kind: &str, from: i32, to: i32| format!("[[faults]]\n{kind}\nfrom = {from}\nto = {to}\n");
    // Track 2: five of ten sectors in ten rows. Track 3: a sector in other columns.
    let mut faults = fault("kind = \"stuck\"\nbytes = 9\nsilent = true", 1407, 1408);
    for row in 0..10 {
        let from = 800 + 10 * row;
        faults += &fault("kind = \"flaky\"\nrate = 0.999", from, from + 5);
    }
    let run = run(
        damaged_drive(1, &faults),
        Some(drive(1).disc()),
        Some(OFFSET),
        CTDB,
    );
    let status: Vec<_> = run
        .finished
        .report
        .tracks
        .iter()
        .map(|t| t.status)
        .collect();
    let repaired = TrackStatus::ConfirmedAfterRepair;
    assert_eq!(status, [TrackStatus::Confirmed, repaired, repaired]);
}

#[test]
fn too_much_damage_leaves_everything_as_it_was() {
    let faults = SCRATCH.replace("bytes = 40", "bytes = 2000");
    let faults = faults[..faults.find("stroke").unwrap()].to_owned();
    let run = run(
        damaged_drive(1, &faults),
        Some(drive(1).disc()),
        Some(OFFSET),
        CTDB,
    );
    let tracks = &run.finished.report.tracks;
    assert!(tracks[1].contradicts_database, "{:?}", tracks[1]);
    assert_ne!(tracks[1].status, TrackStatus::ConfirmedAfterRepair);
    assert_eq!(tracks[0].status, TrackStatus::Confirmed);
    assert!(!run.states.contains(&State::Repair), "{:?}", run.states);
}
