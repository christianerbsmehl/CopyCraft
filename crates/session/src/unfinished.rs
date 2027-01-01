//! The two files an interrupted rip leaves in its folder, so that it can go on (CC-101).

use std::{
    cell::Cell,
    fs::{self, File, OpenOptions},
    io::{self, BufReader},
    path::{Path, PathBuf},
    thread,
    time::SystemTime,
};

use copycraft_encode::remove_provisional;
use copycraft_rip::{SavedError, SavedInfo, SavedRip};

/// The first reading of every sector.
const AUDIO: &str = "CopyCraft.unfinished";
/// Everything else the engine knows.
const STATE: &str = "CopyCraft.unfinished.state";

/// What to do with an interrupted rip in the folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Earlier {
    /// Nothing is read then.
    #[default]
    Refuse,
    /// Go on with it: its tracks and settings count, not those of the request.
    Resume,
    /// Delete it and start anew.
    Discard,
}

/// An interrupted rip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unfinished {
    pub info: SavedInfo,
    pub saved_at: SystemTime,
}

/// The interrupted rip in the folder. `None`: there is none.
pub fn unfinished(folder: &Path) -> Option<Result<Unfinished, SavedError>> {
    let file = match File::open(folder.join(STATE)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        // The folder may be nonsense that somebody is still typing.
        Err(_) if !folder.is_dir() => return None,
        Err(error) => return Some(Err(error.into())),
    };
    let read = || {
        let saved_at = file.metadata()?.modified()?;
        let info = SavedInfo::read(&mut BufReader::new(&file))?;
        Ok(Unfinished { info, saved_at })
    };
    Some(read())
}

/// Holds the files of one rip. Dropped, it removes them unless they are to be kept.
pub(crate) struct Workspace {
    folder: PathBuf,
    keep: Cell<bool>,
}

impl Workspace {
    /// Changes nothing yet. What is there stays until [`Self::begin`].
    pub fn new(folder: &Path) -> Self {
        let workspace = Self {
            folder: folder.to_owned(),
            keep: Cell::new(false),
        };
        workspace.keep.set(workspace.has_state());
        workspace
    }

    pub fn state(&self) -> PathBuf {
        self.folder.join(STATE)
    }

    pub fn has_state(&self) -> bool {
        self.state().symlink_metadata().is_ok()
    }

    pub fn load(&self) -> Result<SavedRip, SavedError> {
        SavedRip::read(&mut File::open(self.state())?)
    }

    /// The audio of an earlier rip, which nobody else can use from now on. Its unfinished tracks
    /// are of no use any more and go, so that there is room for the new ones.
    pub fn earlier_audio(&self) -> io::Result<Option<File>> {
        match self.open(OpenOptions::new().read(true).write(true)) {
            Ok(file) => {
                remove_provisional(&self.folder)?;
                Ok(Some(file))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => {
                // Perhaps another rip is running here.
                self.keep.set(true);
                Err(error)
            }
        }
    }

    /// Empty storage for a new rip. This is where an earlier one is lost.
    pub fn begin(&self, earlier: Option<File>) -> io::Result<File> {
        if self.has_state() {
            fs::remove_file(self.state())?;
        }
        self.keep.set(false);
        match earlier {
            Some(file) => file.set_len(0).map(|()| file),
            None => self.open(OpenOptions::new().read(true).write(true).create_new(true)),
        }
    }

    fn open(&self, options: &mut OpenOptions) -> io::Result<File> {
        // Two rips would destroy each other's audio.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 1;
            options.share_mode(FILE_SHARE_READ);
        }
        options.open(self.folder.join(AUDIO))
    }

    /// Whether the rip can go on later.
    pub fn keep(&self, wanted: bool) -> bool {
        self.keep.set(wanted && self.has_state());
        self.keep.get()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        // After a panic somebody may still want to go on.
        if !self.keep.get() && !thread::panicking() {
            let mut new = self.state().into_os_string();
            new.push(".new");
            for path in [self.folder.join(AUDIO), self.state(), new.into()] {
                let _ = fs::remove_file(path);
            }
        }
    }
}
