//! Everything that can go wrong with the output folder is found out before a rip starts.

use std::{
    collections::HashSet,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use copycraft_core::SECTOR_BYTES;
use tempfile::NamedTempFile;
use thiserror::Error;

use crate::{flac, wav, PendingFile};

/// What to do with files that are already there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overwrite {
    #[default]
    Refuse,
    Replace,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Flac,
    Wav,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Flac => "flac",
            Self::Wav => "wav",
        }
    }

    /// Upper limit; `None` if the format cannot hold so much.
    fn most_bytes(self, audio: u64) -> Option<u64> {
        match self {
            Self::Flac => Some(flac::most_bytes(audio)),
            Self::Wav => wav::header(audio).map(|header| header.len() as u64 + audio),
        }
    }
}

/// A file to be written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub sectors: u32,
    pub format: Format,
    /// Bytes of a picture within the file.
    pub attached: u64,
}

impl Target {
    /// Upper limit; `None` if the format cannot hold so much.
    pub(crate) fn most_bytes(&self) -> Option<u64> {
        let audio = audio_bytes(self.sectors);
        Some(self.format.most_bytes(audio)? + self.attached)
    }
}

#[derive(Debug, Error)]
pub enum OutputError {
    #[error("already there: {}", list(.0))]
    Exists(Vec<PathBuf>),
    #[error("not enough space in {folder}: {} MB are needed", bytes.div_ceil(1_000_000))]
    NoSpace { folder: PathBuf, bytes: u64 },
    #[error("two tracks would be written to {0}")]
    Twice(PathBuf),
    #[error("{0} would be too long for its format")]
    TooLong(PathBuf),
    #[error("cannot write to {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
}

fn list(paths: &[PathBuf]) -> String {
    let names: Vec<_> = paths.iter().map(|p| p.display().to_string()).collect();
    names.join(", ")
}

/// Reserved space for one rip. Dropping it leaves nothing behind.
#[derive(Debug)]
pub struct Prepared {
    /// In the order of the targets.
    pub files: Vec<PendingFile>,
    /// For the first reading of every sector.
    pub scratch: File,
    pub folders: NewFolders,
}

/// Folders made for the files. Dropped, it removes those that stayed empty.
#[derive(Debug, Default)]
pub struct NewFolders(Vec<PathBuf>);

impl NewFolders {
    /// Makes a folder below `base`, which is there already.
    fn create(&mut self, base: &Path, folder: &Path) -> io::Result<()> {
        let missing = folder.ancestors().take_while(|f| *f != base && !f.exists());
        let missing: Vec<_> = missing.map(Path::to_owned).collect();
        for folder in missing.into_iter().rev() {
            fs::create_dir(&folder)?;
            self.0.push(folder);
        }
        // The files move there when they are complete. A link to another disk would spoil that in
        // the last moment.
        let probe = provisional(base)?;
        let path = folder.join(probe.path().file_name().unwrap_or_default());
        probe.persist_noclobber(&path)?;
        fs::remove_file(path)
    }
}

impl Drop for NewFolders {
    fn drop(&mut self) {
        for folder in self.0.iter().rev() {
            // Fails if there is something in it.
            let _ = fs::remove_dir(folder);
        }
    }
}

/// Checks all targets, which are in `folder` or below it, and reserves their full size and the same
/// again as scratch space. Until they are complete, the files are in `folder` itself. `scratch`
/// opens the file for it, when everything else is in order.
pub fn prepare(
    folder: &Path,
    targets: &[Target],
    overwrite: Overwrite,
    scratch: impl FnOnce() -> io::Result<File>,
) -> Result<Prepared, OutputError> {
    let mut seen = HashSet::new();
    for Target { path, .. } in targets {
        // Windows does not tell upper from lower case.
        if !seen.insert(path.to_string_lossy().to_lowercase()) {
            return Err(OutputError::Twice(path.clone()));
        }
    }
    let there: Vec<_> = targets
        .iter()
        .map(|target| &target.path)
        .filter(|path| path.symlink_metadata().is_ok())
        .cloned()
        .collect();
    if let Some(blocked) = there.iter().find(|path| path.is_dir()) {
        return Err(OutputError::Io {
            path: blocked.clone(),
            source: io::ErrorKind::IsADirectory.into(),
        });
    }
    if overwrite == Overwrite::Refuse && !there.is_empty() {
        return Err(OutputError::Exists(there));
    }

    let audio = |target: &Target| audio_bytes(target.sectors);
    let scratch_bytes: u64 = targets.iter().map(audio).sum();
    let sizes = targets
        .iter()
        .map(|target| {
            let size = target.most_bytes();
            size.ok_or_else(|| OutputError::TooLong(target.path.clone()))
        })
        .collect::<Result<Vec<u64>, _>>()?;
    let bytes = scratch_bytes + sizes.iter().sum::<u64>();
    let explain = |path: &Path, source: io::Error| match source.kind() {
        io::ErrorKind::StorageFull => OutputError::NoSpace {
            folder: folder.to_owned(),
            bytes,
        },
        _ => OutputError::Io {
            path: path.to_owned(),
            source,
        },
    };
    fs::create_dir_all(folder).map_err(|error| explain(folder, error))?;
    let mut folders = NewFolders::default();
    let mut ready = HashSet::from([folder]);
    for target in targets {
        let parent = target.path.parent().unwrap_or(folder);
        if ready.insert(parent) {
            let made = folders.create(folder, parent);
            made.map_err(|error| explain(parent, error))?;
        }
    }
    let mut files = Vec::new();
    for (target, size) in targets.iter().zip(sizes) {
        let file = provisional(folder)
            .and_then(|file| reserve(file.as_file(), size).map(|()| file))
            .map_err(|error| explain(&target.path, error))?;
        files.push(PendingFile {
            file,
            target: target.clone(),
            overwrite,
        });
    }
    let scratch = scratch()
        .and_then(|file| reserve(&file, scratch_bytes).map(|()| file))
        .map_err(|error| explain(folder, error))?;
    Ok(Prepared {
        files,
        scratch,
        folders,
    })
}

pub(crate) fn audio_bytes(sectors: u32) -> u64 {
    u64::from(sectors) * SECTOR_BYTES as u64
}

const PREFIX: &str = ".copycraft-";
const SUFFIX: &str = ".part";

pub(crate) fn provisional(folder: &Path) -> io::Result<NamedTempFile> {
    tempfile::Builder::new()
        .prefix(PREFIX)
        .suffix(SUFFIX)
        .tempfile_in(folder)
}

/// Deletes the unfinished files that a killed program left in the folder. Nobody else may be
/// writing there.
pub fn remove_provisional(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let ours = |name: &str| name.starts_with(PREFIX) && name.ends_with(SUFFIX);
        if name.to_str().is_some_and(ours) && entry.file_type()?.is_file() {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Writes texts that belong together under one name, such as `Rip.log` and `Rip.json`. If a file is
/// in the way and may not be replaced, all of them get the same number.
pub fn save_texts(
    folder: &Path,
    stem: &str,
    texts: &[(&str, String)],
    overwrite: Overwrite,
) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for (_, text) in texts {
        let mut file = provisional(folder)?;
        io::Write::write_all(&mut file, text.as_bytes())?;
        files.push(file);
    }
    let names = |number: u32| -> Vec<PathBuf> {
        let number = if number == 1 {
            String::new()
        } else {
            format!(" ({number})")
        };
        let name = |(extension, _): &(&str, String)| format!("{stem}{number}.{extension}");
        texts.iter().map(|text| folder.join(name(text))).collect()
    };
    let free = |paths: &Vec<PathBuf>| paths.iter().all(|p| p.symlink_metadata().is_err());
    let paths = match overwrite {
        Overwrite::Replace => names(1),
        Overwrite::Refuse => (1..10_000)
            .map(names)
            .find(free)
            .ok_or(io::ErrorKind::AlreadyExists)?,
    };
    for (file, path) in files.into_iter().zip(&paths) {
        match overwrite {
            Overwrite::Replace => file.persist(path)?,
            Overwrite::Refuse => file.persist_noclobber(path)?,
        };
    }
    Ok(paths)
}

/// Windows allocates the space and fails if there is not enough. File systems with sparse files,
/// usual on Linux, promise nothing here.
fn reserve(file: &File, bytes: u64) -> io::Result<()> {
    file.set_len(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(folder: &Path, name: &str, sectors: u32) -> Target {
        Target {
            path: folder.join(name),
            sectors,
            format: Format::Wav,
            attached: 0,
        }
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn every_file_in_the_way_is_named_at_once_and_nothing_is_touched() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        fs::write(folder.join("a.wav"), "old").unwrap();
        fs::write(folder.join("c.wav"), "old").unwrap();
        let targets = ["a.wav", "b.wav", "c.wav"].map(|name| target(folder, name, 5));
        match prepare(folder, &targets, Overwrite::Refuse, tempfile::tempfile) {
            Err(OutputError::Exists(paths)) => {
                assert_eq!(paths, [folder.join("a.wav"), folder.join("c.wav")]);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(names(folder), ["a.wav", "c.wav"]);
        drop(prepare(folder, &targets, Overwrite::Replace, tempfile::tempfile).unwrap());
        assert_eq!(names(folder), ["a.wav", "c.wav"]);
        assert_eq!(fs::read(folder.join("a.wav")).unwrap(), b"old");
    }

    #[test]
    fn the_whole_size_is_reserved_before_the_first_sector() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let prepared = prepare(
            folder,
            &[target(folder, "a.wav", 75)],
            Overwrite::Refuse,
            tempfile::tempfile,
        )
        .unwrap();
        assert_eq!(prepared.scratch.metadata().unwrap().len(), 75 * 2352);
        let part = names(folder)
            .into_iter()
            .find(|name| name.ends_with(".part"))
            .unwrap();
        let length = fs::metadata(folder.join(part)).unwrap().len();
        assert_eq!(length, 44 + 75 * 2352);
        drop(prepared);
        assert!(names(folder).is_empty());
    }

    #[test]
    fn folders_below_come_and_go_with_the_files() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        fs::create_dir(folder.join("old")).unwrap();
        let targets = ["old/new/a.wav", "old/new/b.wav", "x/y/c.wav"];
        let targets = targets.map(|name| target(folder, name, 1));
        let prepared = prepare(folder, &targets, Overwrite::Refuse, tempfile::tempfile).unwrap();
        // Whoever cleans up after a crash looks only here.
        let parts = names(folder).iter().filter(|n| n.ends_with(SUFFIX)).count();
        assert_eq!(parts, 3);
        assert!(names(&folder.join("x/y")).is_empty());
        fs::write(folder.join("x/mine"), "").unwrap();
        drop(prepared);
        assert_eq!(names(folder), ["old", "x"]);
        assert!(names(&folder.join("old")).is_empty());
        assert_eq!(names(&folder.join("x")), ["mine"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_full_disk_is_noticed_when_reserving() {
        // More than any disk of a test machine has, less than NTFS allows for one file.
        let file = tempfile::tempfile().unwrap();
        let error = reserve(&file, 12 << 40).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
    }

    #[test]
    fn texts_of_one_rip_keep_the_same_number() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        fs::write(folder.join("Rip.json"), "old").unwrap();
        let texts = [("log", "a".to_owned()), ("json", "b".to_owned())];
        save_texts(folder, "Rip", &texts, Overwrite::Refuse).unwrap();
        assert_eq!(names(folder), ["Rip (2).json", "Rip (2).log", "Rip.json"]);
        save_texts(folder, "Rip", &texts, Overwrite::Replace).unwrap();
        assert_eq!(fs::read(folder.join("Rip.json")).unwrap(), b"b");
    }

    #[test]
    fn impossible_targets_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let same = [target(folder, "a.wav", 1), target(folder, "A.wav", 1)];
        let result = prepare(folder, &same, Overwrite::Replace, tempfile::tempfile);
        assert!(matches!(result, Err(OutputError::Twice(_))), "{result:?}");
        let long = [target(folder, "a.wav", u32::MAX)];
        let result = prepare(folder, &long, Overwrite::Replace, tempfile::tempfile);
        assert!(matches!(result, Err(OutputError::TooLong(_))), "{result:?}");
        fs::create_dir(folder.join("d.wav")).unwrap();
        let result = prepare(
            folder,
            &[target(folder, "d.wav", 1)],
            Overwrite::Replace,
            tempfile::tempfile,
        );
        assert!(matches!(result, Err(OutputError::Io { .. })), "{result:?}");
        // A file where the folder should be.
        fs::write(folder.join("file"), "").unwrap();
        let inside = folder.join("file");
        let result = prepare(
            &inside,
            &[target(&inside, "a.wav", 1)],
            Overwrite::Refuse,
            tempfile::tempfile,
        );
        assert!(matches!(result, Err(OutputError::Io { .. })), "{result:?}");
    }
}
