//! Where the files of a disc go and what they are called.

use std::path::{absolute, Path, PathBuf};

use copycraft_core::{Toc, TrackKind};
use copycraft_encode::Format;
use copycraft_library::{Library, LibraryError};
use copycraft_metadata::{Album, Naming, SchemeError};

/// Longer paths exist, but many programs cannot open them.
const LONGEST_PATH: usize = 259;
const NAMING: &str = "naming";
const FOLDER: &str = "folder";

/// How files were called last. The usual scheme if nobody changed it.
pub fn kept_naming(library: &Library) -> Result<Naming, LibraryError> {
    Ok(library.setting(NAMING)?.unwrap_or_default())
}

/// The usual scheme is not kept, so that a better one reaches everybody.
pub fn keep_naming(library: &mut Library, naming: &Naming) -> Result<(), LibraryError> {
    if *naming == Naming::default() {
        library.forget_setting(NAMING)
    } else {
        library.set_setting(NAMING, naming)
    }
}

/// Where the last rip went.
pub fn kept_folder(library: &Library) -> Result<Option<PathBuf>, LibraryError> {
    library.setting(FOLDER)
}

pub fn keep_folder(library: &mut Library, folder: &Path) -> Result<(), LibraryError> {
    library.set_setting(FOLDER, &folder)
}

pub(crate) fn audio_tracks(toc: &Toc) -> Vec<u8> {
    let audio = toc.tracks().iter().filter(|t| t.kind == TrackKind::Audio);
    audio.map(|track| track.number).collect()
}

/// The file of every audio track, exactly as a rip into this folder names it.
pub fn plan(
    folder: &Path,
    toc: &Toc,
    album: &Album,
    naming: &Naming,
    format: Format,
) -> Result<Vec<(u8, PathBuf)>, SchemeError> {
    let album = album.clone().cleaned();
    let tracks = audio_tracks(toc);
    let files = naming.files(&album, &tracks, format.extension(), room(folder))?;
    let files = files.into_iter().map(|file| folder.join(file));
    Ok(tracks.into_iter().zip(files).collect())
}

/// How long a path below the folder may be.
pub(crate) fn room(folder: &Path) -> usize {
    let whole = absolute(folder).unwrap_or_else(|_| folder.to_owned());
    let used = whole.to_string_lossy().encode_utf16().count() + 1;
    LONGEST_PATH.saturating_sub(used)
}

/// The deepest folder that holds all files: the place for what belongs to the whole disc.
pub(crate) fn common_folder<'a>(files: impl Iterator<Item = &'a Path>) -> Option<PathBuf> {
    let mut parents = files.filter_map(Path::parent);
    let first = parents.next()?;
    let common = parents.fold(first, |common, parent| {
        let mut above = common.ancestors();
        above.find(|a| parent.starts_with(a)).unwrap_or(common)
    });
    Some(common.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_common_folder_is_the_deepest_one() {
        let common = |files: &[&str]| common_folder(files.iter().map(Path::new)).unwrap();
        assert_eq!(common(&["m/a/1.wav"]), Path::new("m/a"));
        assert_eq!(common(&["m/a/1.wav", "m/a/2.wav"]), Path::new("m/a"));
        assert_eq!(common(&["m/a/b/1.wav", "m/ab/2.wav"]), Path::new("m"));
        assert_eq!(common(&["m/a/1.wav", "m/2.wav"]), Path::new("m"));
    }

    #[test]
    fn settings_come_back() {
        let folder = tempfile::tempdir().unwrap();
        let mut library = Library::open(&folder.path().join("library.sqlite")).unwrap();
        assert_eq!(kept_naming(&library).unwrap(), Naming::default());
        assert_eq!(kept_folder(&library).unwrap(), None);
        let mut naming = Naming {
            scheme: "{title}".into(),
            ..Naming::default()
        };
        naming.replace.insert(':', "_".into());
        keep_naming(&mut library, &naming).unwrap();
        keep_folder(&mut library, Path::new("D:\\Müsik")).unwrap();
        assert_eq!(kept_naming(&library).unwrap(), naming);
        let found = kept_folder(&library).unwrap();
        assert_eq!(found, Some("D:\\Müsik".into()));
        keep_naming(&mut library, &Naming::default()).unwrap();
        assert_eq!(library.setting::<Naming>(NAMING).unwrap(), None);
    }
}
