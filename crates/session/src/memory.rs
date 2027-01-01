//! What a rip takes from the library and leaves there. A library that fails costs no rip.

use std::{
    path::{absolute, Path, PathBuf},
    time::SystemTime,
};

use copycraft_core::RipParams;
use copycraft_drive::{C2Trust, DriveIdentity, DriveProfile};
use copycraft_library::{Library, LibraryError, RipId};
use copycraft_rip::{Event, RipReport, RipStatus, Warning};

use crate::{check_profile, TrackFile};

/// Keeps a new measurement. What no measurement can tell stays as it was known: the offset, the
/// experience with C2 and a cache that turned out larger during a rip. Returns the profile as it is remembered.
pub fn keep_measurement(
    library: &mut Library,
    mut measured: DriveProfile,
) -> Result<DriveProfile, LibraryError> {
    if let Some(known) = recall(library, &measured.identity) {
        measured.offset = measured.offset.or(known.offset);
        measured.cache_sectors = larger(measured.cache_sectors, known.cache_sectors);
        if measured.c2 != C2Trust::None {
            measured.c2_evidence = known.c2_evidence;
            measured.c2 = known.c2_evidence.trust(&RipParams::default());
        }
    }
    library.save_profile(&measured)?;
    Ok(measured)
}

/// A profile that cannot be read or makes no sense is as good as none: the drive is measured.
pub(crate) fn recall(library: &Library, drive: &DriveIdentity) -> Option<DriveProfile> {
    let profile = library.profile(drive).ok().flatten()?;
    check_profile(&profile, drive).ok()?;
    Some(profile)
}

/// Adds what the rip showed about the drive to its profile.
pub(crate) fn learn(
    library: &mut Library,
    known: &DriveProfile,
    report: &RipReport,
) -> Result<(), LibraryError> {
    let mut wiser = known.clone();
    wiser.cache_sectors = larger(wiser.cache_sectors, cache_seen(report));
    if report.status == RipStatus::Completed {
        wiser.learn_c2(report.c2_evidence, &report.params);
    }
    if wiser == *known {
        return Ok(());
    }
    library.save_profile(&wiser)
}

/// A cache that could not be determined stays so: the drive is unsafe.
fn larger(cache: Option<u32>, other: Option<u32>) -> Option<u32> {
    cache.map(|cache| cache.max(other.unwrap_or(0)))
}

/// The cache for which the engine would have emptied as much as the guard made it do in the end
/// (kernel-spec 4.1). `None`: the guard had nothing to say.
fn cache_seen(report: &RipReport) -> Option<u32> {
    let flushes = report.events.iter().filter_map(|event| match event.event {
        Event::Warning {
            warning: Warning::CacheLargerThanMeasured { flush },
        } => Some(flush),
        _ => None,
    });
    let flush = flushes.max()?;
    let params = &report.params;
    let most = params.cache_probe_max_sectors;
    (0..=most)
        .find(|&cache| params.cache_flush(Some(cache)) >= flush)
        .or(Some(most))
}

pub(crate) fn add_rip(
    library: &mut Library,
    report: &RipReport,
    folder: &Path,
    files: &[TrackFile],
    texts: &[PathBuf],
) -> Result<RipId, LibraryError> {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let now = since.map_or(0, |time| time.as_secs() as i64);
    // A relative path means nothing after the next start.
    let whole = |path: &Path| absolute(path).map_err(LibraryError::Folder);
    let files = files
        .iter()
        .filter_map(|file| Some((file.track, file.path.as_deref()?)))
        .map(|(track, path)| Ok((track, whole(path)?)))
        .collect::<Result<Vec<_>, LibraryError>>()?;
    let log = texts
        .iter()
        .find(|path| path.extension().is_some_and(|e| e == "log"))
        .map(|path| whole(path))
        .transpose()?;
    library.add_rip(report, now, &whole(folder)?, log.as_deref(), &files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_measurement_never_makes_an_unsafe_drive_safe() {
        let folder = tempfile::tempdir().unwrap();
        let mut library = Library::open(&folder.path().join("library.sqlite")).unwrap();
        let profile = |cache_sectors| DriveProfile {
            cache_sectors,
            ..DriveProfile::default()
        };
        for (measured, kept) in [
            (Some(700), Some(700)),
            (Some(29), Some(700)),
            (Some(900), Some(900)),
            (None, None),
            (Some(29), Some(29)),
        ] {
            let known = keep_measurement(&mut library, profile(measured)).unwrap();
            assert_eq!(known.cache_sectors, kept);
        }
    }
}
