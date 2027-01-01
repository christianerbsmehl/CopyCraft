//! A drive without faults, used through the real MMC driver (CC-021).

use copycraft_core::{Lba, RipParams, SECTOR_BYTES};
use copycraft_drive::{
    qchannel::QContent, Clock, Drive, DriveError, MmcDrive, ReadCommand, Speed, Timeouts, Want,
};
use copycraft_drive_sim::SimDrive;

const DISC: &str = r#"
seed = 42

[disc]
mcn = "4006381333931"
outside = "silence"

[[disc.tracks]]
sectors = 500
pregap = 33
isrc = "DEA120500017"

[[disc.tracks]]
sectors = 400
pregap = 150
content = { tone = { period = 100 } }
pre_emphasis = true

[[disc.tracks]]
sectors = 300
content = "silence"
copy_permitted = true
"#;

fn open(extra: &str) -> (MmcDrive<SimDrive>, SimDrive) {
    let sim = SimDrive::from_toml(&format!("{DISC}\n{extra}")).unwrap();
    let timeouts = Timeouts::from(&RipParams::default());
    (MmcDrive::new(sim.clone(), timeouts), sim)
}

fn read_all(drive: &mut dyn Drive, end: i32, want: Want) -> Vec<u8> {
    let block = drive.max_block(want) as i32;
    let mut audio = Vec::new();
    let mut at = 0;
    while at < end {
        let count = block.min(end - at);
        audio.extend(drive.read(Lba(at), count as u32, want).unwrap().audio);
        at += count;
    }
    audio
}

#[test]
fn the_disc_is_read_bit_for_bit() {
    let end = 33 + 500 + 150 + 400 + 300;
    for (extra, command) in [
        ("", ReadCommand::ReadCd),
        (
            "[drive]\nread_commands = [\"read_cd_msf\"]",
            ReadCommand::ReadCdMsf,
        ),
        ("[drive]\nread_commands = [\"read10\"]", ReadCommand::Read10),
        (
            "[drive]\nread_commands = [\"read_cd_da\"]",
            ReadCommand::ReadCdDa,
        ),
    ] {
        let (mut drive, sim) = open(extra);
        let places = [Lba(100), Lba(600), Lba(900)];
        assert_eq!(drive.select_read_command(&places), Ok(command));
        let truth = sim.disc().samples(0, end as usize * 588);
        let audio = read_all(&mut drive, end, Want::default());
        assert!(audio == truth, "{command:?}");
    }
}

#[test]
fn toc_and_codes() {
    let (mut drive, sim) = open("");
    let toc = drive.toc().unwrap();
    assert_eq!(&toc, sim.disc().toc());
    assert_eq!(toc.track_range(2), Some(Lba(683)..Lba(1083)));
    assert!(toc.tracks()[1].pre_emphasis);
    assert!(toc.tracks()[2].copy_permitted);
    assert_eq!(drive.mcn().unwrap().as_deref(), Some("4006381333931"));
    assert_eq!(drive.isrc(1).unwrap().as_deref(), Some("DEA120500017"));
    assert_eq!(drive.isrc(2), Ok(None));
    let (mut simple, sim) = open("[drive]\nfull_toc = false");
    assert_eq!(&simple.toc().unwrap(), sim.disc().toc());
}

#[test]
fn offset_and_overread() {
    let (mut drive, sim) = open("[drive]\noffset = 30\noverread_out = \"data\"");
    let audio = drive.read(Lba(600), 2, Want::default()).unwrap().audio;
    assert_eq!(audio, sim.disc().samples(600 * 588 - 30, 2 * 588));
    assert_eq!(
        drive.read(Lba(-1), 1, Want::default()).unwrap_err(),
        DriveError::Unreadable { lba: Lba(-1) }
    );
    assert!(drive.read(Lba(1383), 5, Want::default()).is_ok());
    let (mut silent, _) = open("[drive]\noffset = 700\noverread_in = \"silence\"");
    let audio = silent.read(Lba(-1), 1, Want::default()).unwrap().audio;
    assert_eq!(audio, vec![0; SECTOR_BYTES]);
}

#[test]
fn position_from_q_and_from_the_sub_channel() {
    let (mut drive, _) = open("");
    let want = Want { c2: true, q: true };
    let result = drive.read(Lba(530), 6, want).unwrap();
    let index_of = |content: &QContent| match content {
        QContent::Position {
            track, index, lba, ..
        } => (*track, *index, lba.0),
        other => panic!("{other:?}"),
    };
    let places: Vec<_> = result
        .q
        .unwrap()
        .iter()
        .map(|frame| index_of(&frame.content))
        .collect();
    assert_eq!(places[2], (1, 1, 532));
    assert_eq!(places[3], (2, 0, 533));
    assert!(result.c2.unwrap().iter().all(|&byte| byte == 0));
    assert_eq!(
        index_of(&drive.position(Lba(533)).unwrap().content),
        (2, 0, 533)
    );
}

#[test]
fn time_passes_as_on_a_real_drive() {
    let (mut drive, sim) = open("");
    assert_eq!(drive.set_speed(Speed(10)), Ok(Speed(8)));
    drive.read(Lba(0), 26, Want::default()).unwrap();
    let before = sim.clock().now();
    let result = drive.read(Lba(26), 26, Want::default()).unwrap();
    assert_eq!(result.duration, sim.clock().now() - before);
    let least = Speed(8).disc_time(26);
    assert!(result.duration > least && result.duration < least * 11 / 10);
    let jump = drive.read(Lba(900), 26, Want::default()).unwrap();
    assert!(jump.duration > result.duration + least);
    assert_eq!(drive.set_speed(Speed::MAX), Ok(Speed(40)));
    let (mut old, _) = open("[drive]\nset_cd_speed = false");
    assert_eq!(old.set_speed(Speed(4)), Ok(Speed(4)));
}

#[test]
fn drawer_and_lock() {
    let (mut drive, sim) = open("");
    drive.lock(true).unwrap();
    assert!(drive.eject().is_err());
    assert!(sim.is_locked() && !sim.is_ejected());
    drive.lock(false).unwrap();
    drive.eject().unwrap();
    assert_eq!(drive.ready(), Err(DriveError::NotReady));
}

#[test]
fn enhanced_disc() {
    let (mut drive, sim) = open("[[disc.tracks]]\nsectors = 1000\ndata = true");
    let toc = drive.toc().unwrap();
    assert_eq!(&toc, sim.disc().toc());
    let extents = toc.audio_extents();
    assert_eq!((extents.len(), extents[0].end), (1, Lba(1383)));
    let data = toc.track(4).unwrap().start;
    assert_eq!(
        drive.read(data, 1, Want::default()).unwrap_err(),
        DriveError::Unsupported
    );
}
