//! One test per fault of kernel-spec 11 (CC-022).

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use copycraft_core::{Lba, RipParams, C2_BYTES, SECTOR_BYTES};
use copycraft_drive::{
    qchannel::QContent, Clock, Drive, DriveError, MmcDrive, Speed, Timeouts, Want,
};
use copycraft_drive_sim::SimDrive;

type Sim = (MmcDrive<SimDrive>, SimDrive);

const C2: Want = Want { c2: true, q: false };
const Q: Want = Want { c2: false, q: true };
const AUDIO: Want = Want {
    c2: false,
    q: false,
};

fn open(rest: &str) -> Sim {
    let disc = "seed = 7\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 2000\nisrc = \"DEA120500017\"\n";
    let sim = SimDrive::from_toml(&format!("{disc}{rest}")).unwrap();
    let timeouts = Timeouts::from(&RipParams::default());
    (MmcDrive::new(sim.clone(), timeouts), sim)
}

/// Reads one sector after moving the head away.
fn reread(drive: &mut MmcDrive<SimDrive>, lba: i32) -> (Vec<u8>, Vec<u8>) {
    drive.read(Lba(1900), 1, AUDIO).unwrap();
    let result = drive.read(Lba(lba), 1, C2).unwrap();
    (result.audio, result.c2.unwrap())
}

fn wrong_bytes(sim: &SimDrive, lba: i32, audio: &[u8]) -> Vec<usize> {
    let truth = sim.disc().sector(lba);
    (0..SECTOR_BYTES)
        .filter(|&n| truth[n] != audio[n])
        .collect()
}

fn marked_bytes(c2: &[u8]) -> Vec<usize> {
    (0..SECTOR_BYTES)
        .filter(|&n| c2[n / 8] & (0x80 >> (n % 8)) != 0)
        .collect()
}

fn fault(text: &str) -> String {
    format!("[[faults]]\nfrom = 100\nto = 110\n{text}\n")
}

#[test]
fn flaky_bytes_differ_every_time_and_c2_marks_them() {
    let (mut drive, sim) = open(&fault("kind = \"flaky\"\nrate = 0.1"));
    let (first, c2) = reread(&mut drive, 105);
    let (second, _) = reread(&mut drive, 105);
    assert_ne!(first, second);
    let wrong = wrong_bytes(&sim, 105, &first);
    assert!((150..330).contains(&wrong.len()), "{}", wrong.len());
    assert_eq!(marked_bytes(&c2), wrong);
    let (clean, c2) = reread(&mut drive, 110);
    assert!(wrong_bytes(&sim, 110, &clean).is_empty() && marked_bytes(&c2).is_empty());
}

#[test]
fn bursts_are_contiguous() {
    let (mut drive, sim) = open(&fault("kind = \"flaky\"\nrate = 0.05\nburst = 40"));
    let mut wrong = 0;
    let mut runs = 0;
    for _ in 0..20 {
        let (audio, _) = reread(&mut drive, 105);
        let positions = wrong_bytes(&sim, 105, &audio);
        wrong += positions.len();
        runs += positions.windows(2).filter(|w| w[1] != w[0] + 1).count() + 1;
    }
    assert!(wrong / runs > 25, "{wrong} bytes in {runs} runs");
}

#[test]
fn faults_can_depend_on_the_speed() {
    let (mut drive, sim) = open(&fault("above_speed = 8\nkind = \"flaky\"\nrate = 0.1"));
    assert!(!wrong_bytes(&sim, 105, &reread(&mut drive, 105).0).is_empty());
    drive.set_speed(Speed(8)).unwrap();
    assert!(wrong_bytes(&sim, 105, &reread(&mut drive, 105).0).is_empty());
}

#[test]
fn stuck_bytes_stay_and_can_be_silent() {
    for (silent, marked) in [(false, true), (true, false)] {
        let (mut drive, sim) = open(&fault(&format!(
            "kind = \"stuck\"\nbytes = 3\nsilent = {silent}"
        )));
        let (first, c2) = reread(&mut drive, 105);
        assert_eq!(reread(&mut drive, 105).0, first);
        let wrong = wrong_bytes(&sim, 105, &first);
        assert!((1..=3).contains(&wrong.len()));
        assert_eq!(!marked_bytes(&c2).is_empty(), marked);
    }
}

#[test]
fn right_value_is_rare() {
    let (mut drive, sim) = open(&fault("kind = \"rare\"\ncorrect = 0.2"));
    let readings: Vec<_> = (0..200).map(|_| reread(&mut drive, 105).0).collect();
    let truth = sim.disc().sector(105);
    let right = readings.iter().filter(|audio| audio[..] == truth).count();
    assert!((20..65).contains(&right), "{right}");
    let mut wrong: Vec<_> = readings.iter().filter(|a| a[..] != truth).collect();
    wrong.dedup();
    assert_eq!(wrong.len(), 1);
}

#[test]
fn unreadable_until_speed_or_attempt() {
    let failure = Err(DriveError::Unreadable { lba: Lba(100) });
    let (mut drive, sim) = open(&fault("kind = \"unreadable\"\ndelay_ms = 3000"));
    let before = sim.clock().now();
    let result = drive.read(Lba(90), 26, AUDIO).map(drop);
    assert_eq!(result, failure);
    assert!((sim.clock().now() - before).as_millis() >= 3000);
    assert!(drive.read(Lba(90), 10, AUDIO).is_ok());

    let (mut drive, _) = open(&fault("above_speed = 4\nkind = \"unreadable\""));
    assert_eq!(drive.read(Lba(100), 1, AUDIO).map(drop), failure);
    drive.set_speed(Speed(4)).unwrap();
    assert!(drive.read(Lba(100), 1, AUDIO).is_ok());

    let (mut drive, _) = open(&fault("kind = \"unreadable\"\nuntil_attempt = 3"));
    assert_eq!(drive.read(Lba(100), 1, AUDIO).map(drop), failure);
    assert_eq!(drive.read(Lba(100), 1, AUDIO).map(drop), failure);
    assert!(drive.read(Lba(100), 1, AUDIO).is_ok());
}

#[test]
fn hanging_commands_meet_the_time_limit() {
    let (mut drive, sim) = open(&fault("kind = \"hang\"\nseconds = 40\ntimes = 2"));
    drive.ready().unwrap();
    let before = sim.clock().now();
    assert_eq!(
        drive.read(Lba(100), 1, AUDIO).unwrap_err(),
        DriveError::Timeout
    );
    let waited = (sim.clock().now() - before).as_millis();
    assert!((15_000..15_100).contains(&waited));
    assert!(drive.read(Lba(100), 1, AUDIO).is_err());
    assert!(drive.read(Lba(100), 1, AUDIO).is_ok());
}

#[test]
fn cache_repeats_its_content_until_it_is_flushed() {
    for policy in ["ring", "least_recently_used"] {
        let (mut drive, sim) = open(&format!(
            "[drive.cache]\nsectors = 100\nreplacement = \"{policy}\"\n{}",
            fault("kind = \"flaky\"\nrate = 0.1")
        ));
        let first = drive.read(Lba(105), 1, AUDIO).unwrap();
        let again = drive.read(Lba(105), 1, AUDIO).unwrap();
        assert_eq!(first.audio, again.audio);
        assert!(again.duration * 10 < first.duration);
        for block in 0..5 {
            drive.read(Lba(1000 + 20 * block), 20, AUDIO).unwrap();
        }
        let fresh = drive.read(Lba(105), 1, AUDIO).unwrap();
        assert_ne!(first.audio, fresh.audio);
        let from_cache: Vec<bool> = sim
            .deliveries(Lba(105))
            .iter()
            .map(|delivery| delivery.from_cache)
            .collect();
        assert_eq!(from_cache, [false, true, false], "{policy}");
    }
}

#[test]
fn replacement_policies_differ() {
    let still_cached = |policy: &str| {
        let (mut drive, sim) = open(&format!(
            "[drive.cache]\nsectors = 20\nreplacement = \"{policy}\"\n"
        ));
        drive.read(Lba(0), 1, AUDIO).unwrap();
        drive.read(Lba(100), 15, AUDIO).unwrap();
        drive.read(Lba(0), 1, AUDIO).unwrap();
        drive.read(Lba(200), 10, AUDIO).unwrap();
        drive.read(Lba(0), 1, AUDIO).unwrap();
        sim.deliveries(Lba(0))[2].from_cache
    };
    assert!(!still_cached("ring"));
    assert!(still_cached("least_recently_used"));
}

#[test]
fn c2_missing_dead_partial_wrong_place_and_false_alarm() {
    let flaky = fault("kind = \"flaky\"\nrate = 0.1");
    let (mut drive, _) = open(&format!("[drive.c2]\nsupported = false\n{flaky}"));
    assert_eq!(
        drive.read(Lba(100), 1, C2).unwrap_err(),
        DriveError::Unsupported
    );
    assert!(!drive.features().unwrap().c2);

    let (mut drive, sim) = open(&format!("[drive.c2]\nhit = 0.0\n{flaky}"));
    let (audio, c2) = reread(&mut drive, 105);
    assert!(!wrong_bytes(&sim, 105, &audio).is_empty());
    assert_eq!(c2, [0; C2_BYTES]);
    assert!(drive.features().unwrap().c2);

    let (mut drive, sim) = open(&format!("[drive.c2]\nhit = 0.5\n{flaky}"));
    let (audio, c2) = reread(&mut drive, 105);
    let (wrong, marked) = (wrong_bytes(&sim, 105, &audio), marked_bytes(&c2));
    assert!(marked.len() * 10 > wrong.len() * 3 && marked.len() * 10 < wrong.len() * 7);

    let (mut drive, sim) = open(&format!("[drive.c2]\nshift = 8\n{flaky}"));
    let (audio, c2) = reread(&mut drive, 105);
    let mut shifted: Vec<_> = wrong_bytes(&sim, 105, &audio)
        .iter()
        .map(|n| (n + 8) % SECTOR_BYTES)
        .collect();
    shifted.sort_unstable();
    assert_eq!(marked_bytes(&c2), shifted);

    let (mut drive, sim) = open("[drive.c2]\nfalse_alarm = 0.3\n");
    let mut alarms = 0;
    for _ in 0..200 {
        let (audio, c2) = reread(&mut drive, 105);
        assert!(wrong_bytes(&sim, 105, &audio).is_empty());
        alarms += usize::from(!marked_bytes(&c2).is_empty());
    }
    assert!((35..90).contains(&alarms), "{alarms}");
}

#[test]
fn jitter_moves_the_data() {
    let slips = |extra: &str| {
        let (mut drive, sim) = open(&format!("[drive.jitter]\nmax = 20\nrate = 0.5\n{extra}"));
        let disc = sim.disc();
        let slips: Vec<i64> = (0..40)
            .map(|n| {
                let audio = drive.read(Lba(300 + n), 1, AUDIO).unwrap().audio;
                let start = i64::from(300 + n) * 588;
                (-20..=20)
                    .find(|slip| disc.samples(start + slip, 588) == audio)
                    .expect("slip within the limit")
            })
            .collect();
        assert!(!drive.features().unwrap().accurate_stream);
        slips
    };
    let on_seek = slips("");
    assert!(on_seek.windows(2).all(|w| w[0] == w[1]), "one stream");
    let always = slips("every_command = true\n");
    let hit = always.iter().filter(|&&slip| slip == 0).count();
    assert!((8..32).contains(&hit), "{hit}");
}

#[test]
fn drives_can_lie_about_themselves() {
    let (mut drive, _) = open(
        "[drive]\njitter = { max = 5, rate = 1.0 }\nclaims = { accurate_stream = true, c2 = false }\n",
    );
    let features = drive.features().unwrap();
    assert!(features.accurate_stream && !features.c2);
}

#[test]
fn q_channel_faults() {
    let frames = |text: &str| {
        let (mut drive, _) = open(&fault(text));
        drive.read(Lba(100), 10, Q).unwrap().q.unwrap()
    };
    assert!(frames("kind = \"q_crc\"\nrate = 1.0")
        .iter()
        .all(|q| !q.crc_ok));
    let shifted = frames("kind = \"q_address\"\nshift = 3\nrate = 1.0");
    assert!(shifted.iter().all(|q| q.crc_ok));
    let QContent::Position { lba, .. } = shifted[0].content else {
        panic!("no position");
    };
    assert_eq!(lba, Lba(103));

    let (mut drive, _) = open(
        "[[faults]]\nfrom = 0\nto = 300\nkind = \"wrong_isrc\"\ncode = \"USA120500018\"\nrate = 1.0\n",
    );
    let q = drive.read(Lba(199), 1, Q).unwrap().q.unwrap();
    assert_eq!(q[0].content, QContent::Isrc("USA120500018".into()));
    assert_eq!(drive.isrc(1).unwrap().as_deref(), Some("USA120500018"));
    drive.read(Lba(1000), 1, AUDIO).unwrap();
    assert_eq!(drive.isrc(1).unwrap().as_deref(), Some("DEA120500017"));
}

#[test]
fn states_of_the_drive() {
    let event = |text: &str| format!("[[events]]\nafter_commands = 2\n{text}\n");
    let (mut drive, _) = open(&event("kind = \"not_ready\"\ncommands = 2"));
    let results: Vec<_> = (0..5).map(|_| drive.ready()).collect();
    assert_eq!(results[1], Ok(()));
    assert_eq!(results[2], Err(DriveError::NotReady));
    assert_eq!(results[4], Ok(()));

    let (mut drive, sim) = open(&event("kind = \"disc_changed\"\nseed = 99"));
    let before = drive.read(Lba(5), 1, AUDIO).unwrap().audio;
    drive.ready().unwrap();
    assert_eq!(
        drive.read(Lba(5), 1, AUDIO).unwrap_err(),
        DriveError::MediumChanged
    );
    let after = drive.read(Lba(5), 1, AUDIO).unwrap().audio;
    assert_ne!(before, after);
    assert_eq!(after, sim.disc().sector(5));

    let (mut drive, _) = open(&event("kind = \"disconnected\""));
    drive.ready().unwrap();
    drive.ready().unwrap();
    assert_eq!(drive.ready(), Err(DriveError::Disconnected));
}

#[test]
fn damage_stays_at_its_place_whatever_the_offset() {
    let (mut drive, sim) = open(&format!(
        "[drive]\noffset = 700\n{}",
        fault("kind = \"flaky\"\nrate = 0.2")
    ));
    let audio = drive.read(Lba(95), 24, AUDIO).unwrap().audio;
    let truth = sim.disc().samples(95 * 588 - 700, 24 * 588);
    let wrong: Vec<usize> = (0..audio.len()).filter(|&n| audio[n] != truth[n]).collect();
    let place = |n: usize| (95 * 588 - 700 + (n / 4) as i64).div_euclid(588);
    assert_eq!(place(wrong[0]), 100);
    assert_eq!(place(wrong[wrong.len() - 1]), 109);
}

#[test]
fn equal_seeds_give_equal_runs() {
    let run = |seed: u64| {
        let text = format!("seed = {seed}\n[disc]\n[[disc.tracks]]\nsectors = 500\n[drive]\njitter = {{ max = 9, rate = 0.5 }}\ncache = {{ sectors = 40 }}\n{}", fault("kind = \"flaky\"\nrate = 0.01"));
        let sim = SimDrive::from_toml(&text).unwrap();
        let mut drive = MmcDrive::new(sim.clone(), Timeouts::from(&RipParams::default()));
        let mut bytes = Vec::new();
        for lba in [90, 300, 95, 100, 20, 100] {
            let result = drive.read(Lba(lba), 20, C2).unwrap();
            bytes.extend(result.audio);
            bytes.extend(result.c2.unwrap());
        }
        (bytes, sim.clock().now())
    };
    assert!(run(1) == run(1));
    assert!(run(1) != run(2));
}

#[test]
fn a_hook_sees_every_command() {
    let (mut drive, sim) = open("");
    let seen = Arc::new(AtomicU64::new(0));
    let copy = Arc::clone(&seen);
    sim.on_command(move |number| copy.store(number, Ordering::Relaxed));
    drive.ready().unwrap();
    drive.read(Lba(0), 1, AUDIO).unwrap();
    assert_eq!(seen.load(Ordering::Relaxed), 2);
    assert_eq!(sim.commands(), 2);
    assert_eq!(sim.delivered_sectors(), 1);
}
