//! The probe finds what was built into the simulated drive (CC-030).

use copycraft_core::RipParams;
use copycraft_drive::{
    probe, C2Trust, DriveProfile, MmcDrive, ProbeError, ReadCommand, Speed, Timeouts,
};
use copycraft_drive_sim::{SimDrive, SimSpec};

const RUNS: u64 = 10;

fn measure(seed: u64, minutes: u32, drive: &str) -> Result<DriveProfile, ProbeError> {
    let text = format!(
        "seed = {seed}\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = {}\n[drive]\n{drive}",
        minutes * 60 * 75
    );
    let sim = SimDrive::new(SimSpec::from_toml(&text).unwrap()).unwrap();
    let params = RipParams::default();
    probe(
        &mut MmcDrive::new(sim, Timeouts::from(&params)),
        &params,
        seed,
        &|| false,
    )
}

fn every_run(drive: &str, check: impl Fn(&DriveProfile) + Sync) {
    std::thread::scope(|scope| {
        for seed in 0..RUNS {
            let check = &check;
            scope.spawn(move || check(&measure(seed, 10, drive).unwrap()));
        }
    });
}

#[test]
fn a_good_drive() {
    let drive = "offset = 48\noverread_in = \"data\"\noverread_out = \"data\"\nq_shift = -2\nspeeds = [4, 8, 24, 48]\n";
    every_run(drive, |profile| {
        assert_eq!(profile.identity.vendor, "COPYCRFT");
        assert_eq!(profile.read_command, ReadCommand::ReadCd);
        assert!(profile.accurate_stream);
        assert_eq!(profile.cache_sectors, Some(0));
        assert_eq!(profile.c2, C2Trust::Untrusted);
        assert_eq!(profile.offset, None);
        assert!(profile.overread_in && profile.overread_out);
        assert_eq!(profile.speeds, [4, 8, 24, 48].map(Speed));
        assert_eq!(profile.q_shift, -2);
    });
}

#[test]
fn a_disc_that_cannot_be_read_measures_nothing() {
    let fault = "[[faults]]\nkind = \"unreadable\"\nfrom = -150\nto = 50000\n";
    let text = format!("seed = 1\n[disc]\n[[disc.tracks]]\nsectors = 45000\n{fault}");
    let sim = SimDrive::new(SimSpec::from_toml(&text).unwrap()).unwrap();
    let params = RipParams::default();
    let mut drive = MmcDrive::new(sim.clone(), Timeouts::from(&params));
    let error = probe(&mut drive, &params, 1, &|| false).unwrap_err();
    assert!(matches!(error, ProbeError::DiscUnreadable), "{error}");
    assert!(sim.commands() < 30, "{}", sim.commands());
}

#[test]
fn a_poor_drive() {
    let drive = "overread_out = \"silence\"\nread_commands = [\"read_cd_msf\"]\n[drive.c2]\nsupported = false\n[drive.jitter]\nmax = 40\nrate = 0.3\n[drive.claims]\naccurate_stream = true\nc2 = true\n";
    every_run(drive, |profile| {
        assert_eq!(profile.read_command, ReadCommand::ReadCdMsf);
        assert!(!profile.accurate_stream);
        assert_eq!(profile.c2, C2Trust::None);
        assert!(!profile.overread_in && !profile.overread_out);
    });
}

#[test]
fn caches_are_measured_and_never_too_small() {
    for (size, replacement) in [
        (100, "ring"),
        (700, "ring"),
        (700, "least_recently_used"),
        (3000, "ring"),
    ] {
        let drive = format!("[drive.cache]\nsectors = {size}\nreplacement = \"{replacement}\"\n");
        every_run(&drive, |profile| {
            let found = profile.cache_sectors.unwrap();
            assert!(
                (size..=size + size / 16 + 8).contains(&found),
                "{size}: {found}"
            );
            assert!(profile.accurate_stream);
        });
    }
}

#[test]
fn a_cache_beyond_the_measure_makes_the_drive_unsafe() {
    let profile = measure(1, 10, "[drive.cache]\nsectors = 6000\n").unwrap();
    assert_eq!(profile.cache_sectors, None);
    assert!(profile.is_unsafe());
}

#[test]
fn a_short_disc_is_not_enough() {
    assert_eq!(measure(1, 9, ""), Err(ProbeError::DiscTooShort));
}

#[test]
fn a_cancelled_test_ends_with_the_next_reading() {
    let text = "[disc]\n[[disc.tracks]]\nsectors = 45000";
    let sim = SimDrive::new(SimSpec::from_toml(text).unwrap()).unwrap();
    let params = RipParams::default();
    let mut drive = MmcDrive::new(sim.clone(), Timeouts::from(&params));
    let asked = std::cell::Cell::new(0);
    let cancelled = || {
        asked.set(asked.get() + 1);
        asked.get() > 20
    };
    let result = probe(&mut drive, &params, 1, &cancelled);
    assert_eq!(result, Err(ProbeError::Cancelled));
    assert!(sim.commands() < 100, "{}", sim.commands());
}
