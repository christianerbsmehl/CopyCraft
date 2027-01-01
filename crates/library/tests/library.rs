//! Everything survives closing the library, as it does a restart of the program (CC-070).

use std::path::{Path, PathBuf};

use copycraft_core::{musicbrainz_id, RipParams};
use copycraft_drive::{DriveIdentity, DriveProfile, MmcDrive, Speed, Timeouts};
use copycraft_drive_sim::SimDrive;
use copycraft_library::{Library, LibraryError};
use copycraft_rip::{
    rip, CancelToken, EventLog, MemoryStorage, NoVerifier, RipJob, RipParts, RipReport, RipStatus,
};
use tempfile::TempDir;

fn place() -> (TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    // The folder itself is new as well.
    let path = folder.path().join("CopyCraft").join("library.sqlite");
    (folder, path)
}

fn profile(firmware: &str) -> DriveProfile {
    DriveProfile {
        identity: DriveIdentity {
            vendor: "HL-DT-ST".into(),
            model: "BD-RE  BH10LS38".into(),
            firmware: firmware.into(),
        },
        cache_sectors: Some(700),
        offset: Some(667),
        speeds: vec![Speed(10), Speed(40)],
        ..DriveProfile::default()
    }
}

/// A small disc with a sector that cannot be read.
fn report(sectors: u32) -> RipReport {
    let sim = SimDrive::from_toml(&format!(
        "seed = 4\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = {sectors}\n\
         [[disc.tracks]]\nsectors = 400\n\
         [[faults]]\nfrom = 120\nto = 121\nkind = \"unreadable\"\n"
    ))
    .unwrap();
    let clock = sim.clock();
    let mut drive = MmcDrive::new(sim, Timeouts::from(&RipParams::default()));
    let outcome = rip(
        &RipJob {
            profile: profile("1.03"),
            ..RipJob::default()
        },
        RipParts {
            drive: &mut drive,
            clock: &clock,
            verifier: &mut NoVerifier,
            sink: &mut EventLog::default(),
            cancel: &CancelToken::default(),
            storage: Box::new(MemoryStorage::default()),
        },
    );
    outcome.report
}

#[test]
fn settings_survive_a_restart() {
    let (_folder, path) = place();
    let mut library = Library::open(&path).unwrap();
    let music = PathBuf::from("D:\\Musik\\Größe 日本");
    assert_eq!(library.setting::<PathBuf>("folder").unwrap(), None);
    library.set_setting("folder", &"C:\\old").unwrap();
    library.set_setting("folder", &music).unwrap();
    library.set_setting("ask", &true).unwrap();
    drop(library);

    let mut library = Library::open(&path).unwrap();
    assert_eq!(library.setting("folder").unwrap(), Some(music));
    assert_eq!(library.setting("ask").unwrap(), Some(true));
    // A value of another kind is an error, not a default.
    let wrong = library.setting::<bool>("folder");
    assert!(matches!(wrong, Err(LibraryError::Damaged { .. })));
    library.forget_setting("ask").unwrap();
    assert_eq!(library.setting::<bool>("ask").unwrap(), None);
}

#[test]
fn a_drive_is_known_by_model_and_firmware() {
    let (_folder, path) = place();
    let mut library = Library::open(&path).unwrap();
    let (old, new) = (profile("1.02"), profile("1.03"));
    library.save_profile(&old).unwrap();
    assert_eq!(library.profile(&new.identity).unwrap(), None);
    library.save_profile(&new).unwrap();
    let better = DriveProfile {
        cache_sectors: Some(900),
        ..new.clone()
    };
    library.save_profile(&better).unwrap();
    drop(library);

    let library = Library::open(&path).unwrap();
    assert_eq!(library.profile(&old.identity).unwrap(), Some(old));
    assert_eq!(library.profile(&new.identity).unwrap(), Some(better));
}

#[test]
fn a_rip_is_kept_with_everything_that_proves_it() {
    let (_folder, path) = place();
    let mut library = Library::open(&path).unwrap();
    let (first, other) = (report(300), report(350));
    let folder = Path::new("D:\\Musik\\Rip");
    let log = folder.join("Rip.log");
    let file = folder.join("Track 02.flac");
    let files = [(2, file.clone())];
    let id = library
        .add_rip(&first, 1000, folder, Some(&log), &files)
        .unwrap();
    let foreign = library.add_rip(&other, 2000, folder, None, &[]).unwrap();
    let again = library.add_rip(&first, 3000, folder, None, &[]).unwrap();
    drop(library);

    let mut library = Library::open(&path).unwrap();
    let ids: Vec<_> = library.rips().unwrap().iter().map(|rip| rip.id).collect();
    assert_eq!(ids, [again, foreign, id]);
    let disc = musicbrainz_id(first.toc.as_ref().unwrap()).unwrap();
    let same = library.rips_of_disc(&disc).unwrap();
    assert_eq!(same.iter().map(|r| r.id).collect::<Vec<_>>(), [again, id]);

    let kept = library.rip(id).unwrap().unwrap();
    assert_eq!(kept.entry, same[1]);
    assert_eq!(kept.entry.finished_at, 1000);
    assert_eq!(kept.entry.status, RipStatus::Completed);
    assert_eq!(kept.entry.log, Some(log));
    assert_eq!(kept.profile, first.profile);
    assert_eq!(kept.params, first.params);
    assert_eq!(kept.disc_crc32, first.disc_crc32);
    assert!(kept.grades.len() > 1);
    assert_eq!(kept.grades, first.grades);
    assert_eq!(kept.tracks.len(), 2);
    for (track, truth) in kept.tracks.iter().zip(&first.tracks) {
        assert_eq!((track.number, track.status), (truth.number, truth.status));
        assert_eq!((track.crc32, track.peak), (truth.crc32, truth.peak));
    }
    assert_eq!(kept.tracks[0].file, None);
    assert_eq!(kept.tracks[1].file, Some(file));

    assert!(library.forget_rip(id).unwrap());
    assert!(!library.forget_rip(id).unwrap());
    assert_eq!(library.rip(id).unwrap(), None);
    assert_eq!(library.rip(again).unwrap().unwrap().tracks.len(), 2);
}

#[test]
fn a_library_that_others_create_at_the_same_moment_is_ours() {
    for _ in 0..40 {
        let (_folder, path) = place();
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    start.wait();
                    Library::open(&path).unwrap();
                });
            }
        });
    }
}

#[test]
fn two_programs_share_one_library() {
    let (_folder, path) = place();
    std::thread::scope(|scope| {
        for n in 0..4 {
            let path = &path;
            scope.spawn(move || {
                let mut library = Library::open(path).unwrap();
                for round in 0..10 {
                    library.set_setting(&format!("{n}-{round}"), &n).unwrap();
                }
            });
        }
    });
    let library = Library::open(&path).unwrap();
    for (n, round) in (0..4).flat_map(|n| (0..10).map(move |round| (n, round))) {
        assert_eq!(library.setting(&format!("{n}-{round}")).unwrap(), Some(n));
    }
}

#[test]
fn an_album_is_kept_until_it_is_emptied() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("library.sqlite");
    let mut album = copycraft_metadata::Album {
        title: "Töne 音".into(),
        medium: Some(2),
        ..Default::default()
    };
    let mut library = Library::open(&path).unwrap();
    assert_eq!(library.album("disc").unwrap(), None);
    library.save_album("disc", &album).unwrap();
    album.genre = "Jazz".into();
    library.save_album("disc", &album).unwrap();
    drop(library);

    let mut library = Library::open(&path).unwrap();
    assert_eq!(library.album("disc").unwrap(), Some(album));
    assert_eq!(library.album("other").unwrap(), None);
    library.save_album("disc", &Default::default()).unwrap();
    assert_eq!(library.album("disc").unwrap(), None);
}

#[test]
fn no_picture_is_something_else_than_nothing_known() {
    let folder = tempfile::tempdir().unwrap();
    let mut library = Library::open(&folder.path().join("library.sqlite")).unwrap();
    assert_eq!(library.cover("disc").unwrap(), None);
    library.save_cover("disc", Some(b"front")).unwrap();
    assert_eq!(library.cover("disc").unwrap(), Some(Some(b"front".into())));
    library.save_cover("disc", None).unwrap();
    assert_eq!(library.cover("disc").unwrap(), Some(None));
    assert_eq!(library.cover("other").unwrap(), None);
    library.forget_cover("disc").unwrap();
    assert_eq!(library.cover("disc").unwrap(), None);
}
