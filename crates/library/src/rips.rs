//! Past rips: what was read, how sure it is and where the files are (R-L2).

use std::path::{Path, PathBuf};

use copycraft_core::{musicbrainz_id, Effort, RipParams};
use copycraft_drive::DriveProfile;
use copycraft_rip::{GradeRange, Mode, RipReport, RipStatus, TrackStatus};
use rusqlite::{params, OptionalExtension, Row};

use crate::{from_json, to_json, Library, LibraryError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RipId(pub i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RipTrack {
    pub number: u8,
    pub status: TrackStatus,
    pub crc32: u32,
    pub peak: u16,
    /// `None`: no file was written.
    pub file: Option<PathBuf>,
}

/// One line of the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RipEntry {
    pub id: RipId,
    /// Seconds since 1970, UTC.
    pub finished_at: i64,
    /// MusicBrainz disc ID.
    pub disc_id: Option<String>,
    pub status: RipStatus,
    pub folder: PathBuf,
    /// Log for people.
    pub log: Option<PathBuf>,
}

/// Everything the library keeps about a rip. The single readings are only in the JSON log.
#[derive(Clone, Debug, PartialEq)]
pub struct Rip {
    pub entry: RipEntry,
    pub mode: Mode,
    pub effort: Effort,
    pub profile: DriveProfile,
    pub params: RipParams,
    pub disc_crc32: Option<u32>,
    pub duration_ms: u64,
    pub tracks: Vec<RipTrack>,
    pub grades: Vec<GradeRange>,
}

const ENTRY: &str = "SELECT id, finished_at, disc_id, status, folder, log FROM rips";

type RawEntry = (i64, i64, Option<String>, String, String, Option<String>);

fn raw_entry(row: &Row<'_>) -> rusqlite::Result<RawEntry> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

fn entry((id, finished_at, disc_id, status, folder, log): RawEntry) -> Result<RipEntry> {
    Ok(RipEntry {
        id: RipId(id),
        finished_at,
        disc_id,
        status: from_json(&status, || format!("rip {id}"))?,
        folder: folder.into(),
        log: log.map(Into::into),
    })
}

/// SQLite keeps text as Unicode. A path that is none could not be found again.
fn text(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| LibraryError::Damaged {
        what: "a path".into(),
        reason: format!("{} is not Unicode", path.display()),
    })
}

impl Library {
    /// Remembers a rip. `files` names the file of each track that has one.
    pub fn add_rip(
        &mut self,
        report: &RipReport,
        finished_at: i64,
        folder: &Path,
        log: Option<&Path>,
        files: &[(u8, PathBuf)],
    ) -> Result<RipId> {
        let what = || "a new rip".to_owned();
        let change = self.db.transaction()?;
        change.execute(
            "INSERT INTO rips (finished_at, disc_id, toc, status, mode, effort, folder, log,
                               profile, params, disc_crc32, duration_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                finished_at,
                report.toc.as_ref().and_then(musicbrainz_id),
                to_json(&report.toc, what)?,
                to_json(&report.status, what)?,
                to_json(&report.mode, what)?,
                to_json(&report.effort, what)?,
                text(folder)?,
                log.map(text).transpose()?,
                to_json(&report.profile, what)?,
                to_json(&report.params, what)?,
                report.disc_crc32,
                report.duration_ms as i64,
            ],
        )?;
        let id = change.last_insert_rowid();
        {
            let mut insert = change.prepare(
                "INSERT INTO tracks (rip, number, status, crc32, peak, file)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for track in &report.tracks {
                let file = files.iter().find(|(number, _)| *number == track.number);
                insert.execute(params![
                    id,
                    track.number,
                    to_json(&track.status, what)?,
                    track.crc32,
                    track.peak,
                    file.map(|(_, path)| text(path)).transpose()?,
                ])?;
            }
            let mut insert =
                change.prepare("INSERT INTO grades (rip, first, grade) VALUES (?1, ?2, ?3)")?;
            for grade in &report.grades {
                insert.execute(params![id, grade.from.0, to_json(grade, what)?])?;
            }
        }
        change.commit()?;
        Ok(RipId(id))
    }

    /// The latest first.
    pub fn rips(&self) -> Result<Vec<RipEntry>> {
        let mut query = self
            .db
            .prepare(&format!("{ENTRY} ORDER BY finished_at DESC, id DESC"))?;
        let rows = query.query_map([], raw_entry)?;
        rows.map(|row| entry(row?)).collect()
    }

    /// Earlier rips of the same disc, the latest first.
    pub fn rips_of_disc(&self, disc_id: &str) -> Result<Vec<RipEntry>> {
        let mut query = self.db.prepare(&format!(
            "{ENTRY} WHERE disc_id = ?1 ORDER BY finished_at DESC, id DESC"
        ))?;
        let rows = query.query_map([disc_id], raw_entry)?;
        rows.map(|row| entry(row?)).collect()
    }

    pub fn rip(&self, id: RipId) -> Result<Option<Rip>> {
        let what = || format!("rip {}", id.0);
        let found = self
            .db
            .query_row(&format!("{ENTRY} WHERE id = ?1"), [id.0], raw_entry)
            .optional()?;
        let Some(found) = found else {
            return Ok(None);
        };
        let (mode, effort, profile, params, disc_crc32, duration_ms) = self.db.query_row(
            "SELECT mode, effort, profile, params, disc_crc32, duration_ms FROM rips WHERE id = ?1",
            [id.0],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get(4)?,
                    row.get::<_, i64>(5)?,
                ))
            },
        )?;
        let mut query = self.db.prepare(
            "SELECT number, status, crc32, peak, file FROM tracks WHERE rip = ?1 ORDER BY number",
        )?;
        let rows = query.query_map([id.0], |row| {
            Ok((
                row.get(0)?,
                row.get::<_, String>(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        let mut tracks = Vec::new();
        for row in rows {
            let (number, status, crc32, peak, file) = row?;
            tracks.push(RipTrack {
                number,
                status: from_json(&status, what)?,
                crc32,
                peak,
                file: file.map(Into::into),
            });
        }
        let mut query = self
            .db
            .prepare("SELECT grade FROM grades WHERE rip = ?1 ORDER BY first")?;
        let rows = query.query_map([id.0], |row| row.get::<_, String>(0))?;
        let grades = rows
            .map(|row| from_json(&row?, what))
            .collect::<Result<_>>()?;
        Ok(Some(Rip {
            entry: entry(found)?,
            mode: from_json(&mode, what)?,
            effort: from_json(&effort, what)?,
            profile: from_json(&profile, what)?,
            params: from_json(&params, what)?,
            disc_crc32,
            duration_ms: duration_ms as u64,
            tracks,
            grades,
        }))
    }

    /// Takes a rip out of the history. Its files stay. `false`: there is none with this number.
    pub fn forget_rip(&mut self, id: RipId) -> Result<bool> {
        Ok(self.db.execute("DELETE FROM rips WHERE id = ?1", [id.0])? > 0)
    }
}
