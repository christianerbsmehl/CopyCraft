//! Brings a library up to date. Each step happens completely or not at all.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use rusqlite::{Connection, TransactionBehavior};

use crate::{LibraryError, Result};

/// "CoCr", so that no file of another program is taken for a library.
const APPLICATION: u32 = 0x436F_4372;

/// Step n leads from version n to n + 1. Never change one that was released: add another.
pub(crate) const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) STRICT;
    CREATE TABLE profiles (
        vendor TEXT NOT NULL,
        model TEXT NOT NULL,
        firmware TEXT NOT NULL,
        profile TEXT NOT NULL,
        PRIMARY KEY (vendor, model, firmware)
    ) STRICT;
    CREATE TABLE rips (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        finished_at INTEGER NOT NULL,
        disc_id TEXT,
        toc TEXT NOT NULL,
        status TEXT NOT NULL,
        mode TEXT NOT NULL,
        effort TEXT NOT NULL,
        folder TEXT NOT NULL,
        log TEXT,
        profile TEXT NOT NULL,
        params TEXT NOT NULL,
        disc_crc32 INTEGER,
        duration_ms INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX rips_by_disc ON rips (disc_id, finished_at);
    CREATE TABLE tracks (
        rip INTEGER NOT NULL REFERENCES rips (id) ON DELETE CASCADE,
        number INTEGER NOT NULL,
        status TEXT NOT NULL,
        crc32 INTEGER NOT NULL,
        peak INTEGER NOT NULL,
        file TEXT,
        PRIMARY KEY (rip, number)
    ) STRICT;
    CREATE TABLE grades (
        rip INTEGER NOT NULL REFERENCES rips (id) ON DELETE CASCADE,
        first INTEGER NOT NULL,
        grade TEXT NOT NULL,
        PRIMARY KEY (rip, first)
    ) STRICT;
",
    "
    CREATE TABLE albums (
        disc_id TEXT PRIMARY KEY,
        changed_at INTEGER NOT NULL,
        album TEXT NOT NULL
    ) STRICT;
",
    // No picture: the owner wants none.
    "
    CREATE TABLE covers (
        disc_id TEXT PRIMARY KEY,
        changed_at INTEGER NOT NULL,
        picture BLOB
    ) STRICT;
",
];

fn number(db: &Connection, pragma: &str) -> Result<u32> {
    Ok(db.pragma_query_value(None, pragma, |row| row.get(0))?)
}

/// Whether this file is ours and which version it has. 0: it is new.
fn version(db: &Connection, path: &Path, known: u32) -> Result<u32> {
    let found = number(db, "user_version")?;
    if number(db, "application_id")? != APPLICATION {
        let tables: u32 =
            db.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
        if tables > 0 || found > 0 {
            return Err(LibraryError::Foreign(path.to_owned()));
        }
    }
    if found > known {
        return Err(LibraryError::TooNew { found, known });
    }
    Ok(found)
}

/// Returns the copy made of an older library.
pub(crate) fn migrate(
    db: &mut Connection,
    path: &Path,
    migrations: &[&str],
) -> Result<Option<PathBuf>> {
    let known = migrations.len() as u32;
    // In one transaction: another program may create the library between two questions.
    let look = db.transaction()?;
    let found = version(&look, path, known)?;
    drop(look);
    if found == known {
        return Ok(None);
    }
    let backup = (found > 0).then(|| free_name(path, found));
    if let Some(backup) = &backup {
        // A consistent copy, even if another program writes at this moment.
        db.execute("VACUUM INTO ?1", [backup.to_string_lossy()])?;
    }
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Another program may have been faster.
    let found = version(&change, path, known)?;
    for step in &migrations[found as usize..] {
        change.execute_batch(step)?;
    }
    change.pragma_update(None, "application_id", APPLICATION)?;
    change.pragma_update(None, "user_version", known)?;
    change.commit()?;
    Ok(backup)
}

/// `library-v1-1767100000.sqlite`. Never the name of an earlier copy.
fn free_name(path: &Path, version: u32) -> PathBuf {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let mut stamp = since.map_or(0, |time| time.as_secs());
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    loop {
        let name = path.with_file_name(format!("{stem}-v{version}-{stamp}.sqlite"));
        if !name.exists() {
            return name;
        }
        stamp += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::Library;

    use super::*;

    fn files(folder: &Path) -> usize {
        fs::read_dir(folder).unwrap().count()
    }

    #[test]
    fn an_older_library_is_saved_and_brought_up_to_date() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("library.sqlite");
        let mut old = Library::open(&path).unwrap();
        assert_eq!(old.backup(), None);
        old.set_setting("folder", &"D:\\Musik").unwrap();
        drop(old);

        let mut steps = MIGRATIONS.to_vec();
        steps.push("ALTER TABLE rips ADD COLUMN note TEXT; DELETE FROM settings;");
        let new = Library::open_with(&path, &steps).unwrap();
        assert_eq!(new.setting::<String>("folder").unwrap(), None);
        let backup = new.backup().unwrap().to_owned();
        drop(new);
        // The copy is a whole library as it was.
        let copy = Library::open(&backup).unwrap();
        assert_eq!(
            copy.setting("folder").unwrap(),
            Some("D:\\Musik".to_owned())
        );
        drop(copy);

        // Nothing to do the second time, and an older program leaves the library alone.
        assert_eq!(Library::open_with(&path, &steps).unwrap().backup(), None);
        let known = MIGRATIONS.len() as u32;
        assert!(matches!(
            Library::open(&path),
            Err(LibraryError::TooNew { found, known: k }) if found == known + 1 && k == known
        ));
        assert_eq!(files(folder.path()), 2);
    }

    #[test]
    fn a_failed_step_changes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("library.sqlite");
        let mut old = Library::open(&path).unwrap();
        old.set_setting("folder", &"D:\\Musik").unwrap();
        drop(old);
        let mut steps = MIGRATIONS.to_vec();
        steps.extend(["DELETE FROM settings;", "nonsense;"]);
        assert!(Library::open_with(&path, &steps).is_err());
        let same = Library::open(&path).unwrap();
        assert_eq!(
            same.setting("folder").unwrap(),
            Some("D:\\Musik".to_owned())
        );
    }

    #[test]
    fn a_file_of_another_program_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("library.sqlite");
        let other = Connection::open(&path).unwrap();
        other
            .execute_batch("CREATE TABLE cats (name TEXT);")
            .unwrap();
        drop(other);
        let before = fs::read(&path).unwrap();
        assert!(matches!(
            Library::open(&path),
            Err(LibraryError::Foreign(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), before);

        fs::write(
            &path,
            "no database at all, but long enough to look at".repeat(20),
        )
        .unwrap();
        assert!(Library::open(&path).is_err());
        assert_eq!(files(folder.path()), 1);
    }
}
