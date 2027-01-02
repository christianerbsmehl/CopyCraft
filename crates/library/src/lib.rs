//! What CopyCraft remembers between two starts: settings, measured drives, albums and
//! past rips (spec 3.7). One SQLite file.

mod migrate;
mod rips;

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use copycraft_drive::{DriveIdentity, DriveProfile};
use copycraft_metadata::Album;
use rusqlite::{Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};
use thiserror::Error;

pub use rips::{Rip, RipEntry, RipId, RipTrack};

/// The app and the command line may use the library at the same time. Long, because a busy disk can
/// stall for seconds, and giving up loses what should be saved.
const WAIT_FOR_OTHERS: Duration = Duration::from_secs(30);

#[derive(Debug, Error)]
pub enum LibraryError {
    #[error("the library cannot be used: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("the folder of the library cannot be used: {0}")]
    Folder(#[from] io::Error),
    #[error("{} belongs to another program", .0.display())]
    Foreign(PathBuf),
    /// Nothing was changed.
    #[error("the library comes from a newer CopyCraft (version {found}, this one knows {known})")]
    TooNew { found: u32, known: u32 },
    #[error("the library holds something unreadable in {what}: {reason}")]
    Damaged { what: String, reason: String },
}

pub type Result<T> = std::result::Result<T, LibraryError>;

pub struct Library {
    db: Connection,
    /// Copy of the library before it was changed for this version.
    backup: Option<PathBuf>,
}

/// `%LOCALAPPDATA%\CopyCraft\library.sqlite`. `None` if Windows does not name the folder.
pub fn default_path() -> Option<PathBuf> {
    let base = env::var_os("LOCALAPPDATA").filter(|base| !base.is_empty())?;
    Some(Path::new(&base).join("CopyCraft").join("library.sqlite"))
}

impl Library {
    /// Opens the library or creates it. An older one is saved beside itself, then brought up to
    /// date.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, migrate::MIGRATIONS)
    }

    fn open_with(path: &Path, migrations: &[&str]) -> Result<Self> {
        if let Some(folder) = path.parent().filter(|f| !f.as_os_str().is_empty()) {
            fs::create_dir_all(folder)?;
        }
        let mut db = Connection::open(path)?;
        db.busy_timeout(WAIT_FOR_OTHERS)?;
        db.pragma_update(None, "foreign_keys", true)?;
        let backup = migrate::migrate(&mut db, path, migrations)?;
        Ok(Self { db, backup })
    }

    /// Where the library was saved before opening changed it.
    pub fn backup(&self) -> Option<&Path> {
        self.backup.as_deref()
    }

    pub fn setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let text: Option<String> = self
            .db
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        text.map(|text| from_json(&text, || format!("setting {key}")))
            .transpose()
    }

    pub fn set_setting<T: Serialize>(&mut self, key: &str, value: &T) -> Result<()> {
        let value = to_json(value, || format!("setting {key}"))?;
        self.db.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, &value],
        )?;
        Ok(())
    }

    /// Back to the default.
    pub fn forget_setting(&mut self, key: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM settings WHERE key = ?1", [key])?;
        Ok(())
    }

    /// The measurements of this drive model with this firmware (kernel-spec 4).
    pub fn profile(&self, drive: &DriveIdentity) -> Result<Option<DriveProfile>> {
        let text: Option<String> = self
            .db
            .query_row(
                "SELECT profile FROM profiles WHERE vendor = ?1 AND model = ?2 AND firmware = ?3",
                [&drive.vendor, &drive.model, &drive.firmware],
                |row| row.get(0),
            )
            .optional()?;
        text.map(|text| from_json(&text, || format!("the profile of {drive}")))
            .transpose()
    }

    /// Replaces an earlier profile of the same drive.
    pub fn save_profile(&mut self, profile: &DriveProfile) -> Result<()> {
        let drive = &profile.identity;
        let text = to_json(profile, || format!("the profile of {drive}"))?;
        self.db.execute(
            "INSERT INTO profiles (vendor, model, firmware, profile) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (vendor, model, firmware) DO UPDATE SET profile = excluded.profile",
            [&drive.vendor, &drive.model, &drive.firmware, &text],
        )?;
        Ok(())
    }

    /// What the owner said about the disc with this MusicBrainz ID.
    pub fn album(&self, disc_id: &str) -> Result<Option<Album>> {
        let text: Option<String> = self
            .db
            .query_row(
                "SELECT album FROM albums WHERE disc_id = ?1",
                [disc_id],
                |row| row.get(0),
            )
            .optional()?;
        text.map(|text| from_json(&text, || format!("the album of {disc_id}")))
            .transpose()
    }

    /// Replaces what was known. An empty album is forgotten.
    pub fn save_album(&mut self, disc_id: &str, album: &Album) -> Result<()> {
        if album.is_empty() {
            self.db
                .execute("DELETE FROM albums WHERE disc_id = ?1", [disc_id])?;
            return Ok(());
        }
        let text = to_json(album, || format!("the album of {disc_id}"))?;
        self.db.execute(
            "INSERT INTO albums (disc_id, changed_at, album) VALUES (?1, unixepoch(), ?2)
             ON CONFLICT (disc_id) DO UPDATE
             SET changed_at = excluded.changed_at, album = excluded.album",
            [disc_id, &text],
        )?;
        Ok(())
    }

    /// The owner's picture for the disc with this MusicBrainz ID. `Some(None)`: there shall be
    /// none.
    pub fn cover(&self, disc_id: &str) -> Result<Option<Option<Vec<u8>>>> {
        let found = self.db.query_row(
            "SELECT picture FROM covers WHERE disc_id = ?1",
            [disc_id],
            |row| row.get(0),
        );
        Ok(found.optional()?)
    }

    /// Replaces what was known.
    pub fn save_cover(&mut self, disc_id: &str, picture: Option<&[u8]>) -> Result<()> {
        self.db.execute(
            "INSERT INTO covers (disc_id, changed_at, picture) VALUES (?1, unixepoch(), ?2)
             ON CONFLICT (disc_id) DO UPDATE
             SET changed_at = excluded.changed_at, picture = excluded.picture",
            (disc_id, picture),
        )?;
        Ok(())
    }

    pub fn forget_cover(&mut self, disc_id: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM covers WHERE disc_id = ?1", [disc_id])?;
        Ok(())
    }
}

fn to_json<T: Serialize + ?Sized>(value: &T, what: impl FnOnce() -> String) -> Result<String> {
    serde_json::to_string(value).map_err(|error| LibraryError::Damaged {
        what: what(),
        reason: error.to_string(),
    })
}

fn from_json<T: DeserializeOwned>(text: &str, what: impl FnOnce() -> String) -> Result<T> {
    serde_json::from_str(text).map_err(|error| LibraryError::Damaged {
        what: what(),
        reason: error.to_string(),
    })
}
