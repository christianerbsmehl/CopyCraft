use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::PathBuf,
};

use copycraft_core::SECTOR_BYTES;

/// Holds the first reading of every sector. A whole CD needs about 800 MB, so the usual place is a
/// file (kernel-spec 7.1).
pub trait SectorStorage: Send {
    fn write(&mut self, index: usize, sector: &[u8; SECTOR_BYTES]) -> io::Result<()>;
    fn read(&mut self, index: usize, sector: &mut [u8; SECTOR_BYTES]) -> io::Result<()>;

    /// Whether the sectors outlast the program, so that it is worth saving the state beside them.
    fn is_lasting(&self) -> bool {
        false
    }

    /// Replaces the saved state ([`crate::SavedRip`]) in one go: after a crash either the old or
    /// the new one is there.
    fn save_state(&mut self, _state: &[u8]) -> io::Result<()> {
        Ok(())
    }
}

/// For tests and single tracks.
#[derive(Debug, Default)]
pub struct MemoryStorage(Vec<u8>);

impl SectorStorage for MemoryStorage {
    fn write(&mut self, index: usize, sector: &[u8; SECTOR_BYTES]) -> io::Result<()> {
        let start = index * SECTOR_BYTES;
        if self.0.len() < start + SECTOR_BYTES {
            self.0.resize(start + SECTOR_BYTES, 0);
        }
        self.0[start..start + SECTOR_BYTES].copy_from_slice(sector);
        Ok(())
    }

    fn read(&mut self, index: usize, sector: &mut [u8; SECTOR_BYTES]) -> io::Result<()> {
        let start = index * SECTOR_BYTES;
        let stored = self
            .0
            .get(start..start + SECTOR_BYTES)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        sector.copy_from_slice(stored);
        Ok(())
    }
}

/// Sectors fetched at once while somebody reads one after the other. One by one, the checksums of
/// a whole disc took ten seconds, and nobody waits that long for a cancelled rip to end.
const AHEAD: usize = 128;

/// A file. The caller creates and removes it.
#[derive(Debug)]
pub struct FileStorage {
    file: File,
    /// A piece of the file as it is now.
    ahead: Vec<u8>,
    /// First sector in `ahead`.
    first: usize,
    /// The sector that would continue the last reading.
    next: usize,
    /// Where the state goes.
    state: Option<PathBuf>,
}

impl FileStorage {
    /// `file` must be open for reading and writing.
    pub fn new(file: File) -> Self {
        Self {
            file,
            ahead: Vec::new(),
            first: 0,
            next: 0,
            state: None,
        }
    }

    /// The rip can be resumed from this file and the one at `state`.
    pub fn lasting(file: File, state: PathBuf) -> Self {
        Self {
            state: Some(state),
            ..Self::new(file)
        }
    }

    fn seek(&mut self, index: usize) -> io::Result<()> {
        let position = index as u64 * SECTOR_BYTES as u64;
        self.file.seek(SeekFrom::Start(position)).map(drop)
    }

    fn held(&self, index: usize) -> Option<&[u8]> {
        let start = index.checked_sub(self.first)? * SECTOR_BYTES;
        self.ahead.get(start..start + SECTOR_BYTES)
    }
}

impl SectorStorage for FileStorage {
    fn write(&mut self, index: usize, sector: &[u8; SECTOR_BYTES]) -> io::Result<()> {
        if self.held(index).is_some() {
            self.ahead.clear();
        }
        self.seek(index)?;
        self.file.write_all(sector)
    }

    fn read(&mut self, index: usize, sector: &mut [u8; SECTOR_BYTES]) -> io::Result<()> {
        let continues = index == self.next;
        self.next = index + 1;
        if self.held(index).is_none() && continues {
            self.ahead.clear();
            self.first = index;
            self.seek(index)?;
            let most = (AHEAD * SECTOR_BYTES) as u64;
            (&self.file).take(most).read_to_end(&mut self.ahead)?;
        }
        if let Some(stored) = self.held(index) {
            sector.copy_from_slice(stored);
            return Ok(());
        }
        self.seek(index)?;
        self.file.read_exact(sector)
    }

    fn is_lasting(&self) -> bool {
        self.state.is_some()
    }

    fn save_state(&mut self, state: &[u8]) -> io::Result<()> {
        let Some(path) = &self.state else {
            return Ok(());
        };
        let mut new = path.clone().into_os_string();
        new.push(".new");
        let mut file = File::create(&new)?;
        file.write_all(state)?;
        // The sectors themselves need no such care: each has a checksum in the state.
        file.sync_all()?;
        drop(file);
        fs::rename(&new, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(storage: &mut dyn SectorStorage) {
        storage.write(3, &[3; SECTOR_BYTES]).unwrap();
        storage.write(0, &[1; SECTOR_BYTES]).unwrap();
        let mut sector = [0; SECTOR_BYTES];
        storage.read(3, &mut sector).unwrap();
        assert_eq!(sector, [3; SECTOR_BYTES]);
        storage.read(0, &mut sector).unwrap();
        assert_eq!(sector, [1; SECTOR_BYTES]);
        assert!(storage.read(4, &mut sector).is_err());
    }

    #[test]
    fn reading_ahead_never_shows_old_data() {
        let mut storage = FileStorage::new(tempfile::tempfile().unwrap());
        let count = 3 * AHEAD + 5;
        for index in 0..count {
            storage.write(index, &[index as u8; SECTOR_BYTES]).unwrap();
        }
        let mut sector = [0; SECTOR_BYTES];
        for index in 0..count {
            storage.read(index, &mut sector).unwrap();
            assert_eq!(sector, [index as u8; SECTOR_BYTES], "{index}");
            // The sector after next changes while it may be in memory already.
            if index % 7 == 0 && index + 2 < count {
                storage
                    .write(index + 2, &[(index + 2) as u8; SECTOR_BYTES])
                    .unwrap();
                storage.write(index + 1, &[99; SECTOR_BYTES]).unwrap();
                storage.read(index + 1, &mut sector).unwrap();
                assert_eq!(sector, [99; SECTOR_BYTES]);
                storage
                    .write(index + 1, &[(index + 1) as u8; SECTOR_BYTES])
                    .unwrap();
            }
        }
        assert!(storage.read(count, &mut sector).is_err());
    }

    #[test]
    fn both_storages_keep_sectors_in_any_order() {
        check(&mut MemoryStorage::default());
        check(&mut FileStorage::new(tempfile::tempfile().unwrap()));
    }
}
