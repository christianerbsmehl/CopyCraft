use std::{
    fs::File,
    io::{self, BufWriter, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use sha1::{Digest, Sha1};
use tempfile::NamedTempFile;

use crate::{flac::FlacWriter, wav, Cover, Format, Overwrite, Target};

/// Name and value, for formats that have tags.
pub type Tag = (String, String);

/// A reserved file under a provisional name. Dropped, it vanishes.
#[derive(Debug)]
pub struct PendingFile {
    pub(crate) file: NamedTempFile,
    pub(crate) target: Target,
    pub(crate) overwrite: Overwrite,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// Another name than planned if someone else created the planned file in the meantime.
    pub path: PathBuf,
    /// CRC-32 of the audio as read back from the file.
    pub crc32: u32,
}

/// Fills one file. It gets its real name only when it is complete and was read back.
pub struct Encoder {
    pending: PendingFile,
    writer: Writer,
    end: Arc<AtomicU64>,
    announced: u64,
    written: u64,
    digest: AudioDigest,
}

enum Writer {
    Wav(BufWriter<Extent>),
    Flac(Box<FlacWriter<Extent>>),
}

/// Tells whether the audio in a file is the audio that was meant.
#[derive(Clone, Default)]
pub(crate) struct AudioDigest {
    sha1: Sha1,
    crc: crc32fast::Hasher,
}

impl AudioDigest {
    pub fn update(&mut self, audio: &[u8]) {
        self.sha1.update(audio);
        self.crc.update(audio);
    }
}

/// Remembers how much of the reserved space was used.
pub(crate) struct Extent {
    file: File,
    end: Arc<AtomicU64>,
}

impl Write for Extent {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.file.write(bytes)?;
        let at = self.file.stream_position()?;
        self.end.fetch_max(at, Ordering::Relaxed);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Seek for Extent {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.file.seek(to)
    }
}

impl PendingFile {
    /// Changes the reserved space, for a track whose borders move with its pause. Several files
    /// that share the same audio have to shrink before others grow.
    pub fn resize(&mut self, sectors: u32) -> io::Result<()> {
        let target = Target {
            sectors,
            ..self.target.clone()
        };
        let size = target.most_bytes().ok_or(io::ErrorKind::FileTooLarge)?;
        self.file.as_file().set_len(size)?;
        self.target = target;
        Ok(())
    }

    pub fn sectors(&self) -> u32 {
        self.target.sectors
    }

    /// WAV files get neither tags nor cover.
    pub fn encoder(self, tags: &[Tag], cover: Option<&Cover>) -> io::Result<Encoder> {
        let announced = crate::output::audio_bytes(self.target.sectors);
        let end = Arc::new(AtomicU64::new(0));
        let extent = Extent {
            file: self.file.reopen()?,
            end: end.clone(),
        };
        let writer = match self.target.format {
            Format::Flac => {
                let writer = FlacWriter::new(extent, announced, tags, cover)?;
                Writer::Flac(Box::new(writer))
            }
            Format::Wav => {
                let header = wav::header(announced).ok_or(io::ErrorKind::FileTooLarge)?;
                let mut writer = BufWriter::with_capacity(1 << 18, extent);
                writer.write_all(&header)?;
                Writer::Wav(writer)
            }
        };
        Ok(Encoder {
            pending: self,
            writer,
            end,
            announced,
            written: 0,
            digest: AudioDigest::default(),
        })
    }
}

impl Encoder {
    /// `audio` is a whole number of samples.
    pub fn write(&mut self, audio: &[u8]) -> io::Result<()> {
        self.written += audio.len() as u64;
        if self.written > self.announced {
            return Err(io::Error::other("more audio than announced"));
        }
        self.digest.update(audio);
        match &mut self.writer {
            Writer::Wav(writer) => writer.write_all(audio),
            Writer::Flac(writer) => writer.write(audio),
        }
    }

    /// Reads the file back and gives it its name.
    pub fn finish(self) -> io::Result<Saved> {
        if self.written != self.announced {
            return Err(io::Error::other("less audio than announced"));
        }
        match self.writer {
            Writer::Wav(mut writer) => writer.flush()?,
            Writer::Flac(writer) => writer.finish()?,
        }
        let PendingFile {
            file,
            target,
            overwrite,
        } = self.pending;
        file.as_file().set_len(self.end.load(Ordering::Relaxed))?;
        file.as_file().sync_all()?;
        let found = match target.format {
            Format::Flac => crate::flac::read_back(file.reopen()?)?,
            Format::Wav => wav::read_back(file.reopen()?, self.announced)?,
        };
        if found.sha1.finalize() != self.digest.sha1.finalize() {
            return Err(io::Error::other("the file does not hold what was written"));
        }
        let path = give_name(file, target, overwrite)?;
        Ok(Saved {
            path,
            crc32: found.crc.finalize(),
        })
    }
}

/// A finished rip is not thrown away because its name was taken while it ran.
fn give_name(mut file: NamedTempFile, target: Target, overwrite: Overwrite) -> io::Result<PathBuf> {
    let wanted = target.path;
    if overwrite == Overwrite::Replace {
        file.persist(&wanted)?;
        return Ok(wanted);
    }
    let stem = wanted.file_stem().unwrap_or_default().to_os_string();
    let mut path = wanted.clone();
    for number in 2..1000 {
        match file.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => file = error.file,
            Err(error) => return Err(error.error),
        }
        let mut name = stem.clone();
        name.push(format!(" ({number}).{}", target.format.extension()));
        path = wanted.with_file_name(name);
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use copycraft_core::{SplitMix64, SECTOR_BYTES};
    use copycraft_drive_sim::{SimDrive, SimSpec};

    use super::*;
    use crate::prepare;

    fn sector(seed: u8) -> [u8; SECTOR_BYTES] {
        std::array::from_fn(|n| (n as u8).wrapping_mul(31).wrapping_add(seed))
    }

    fn pending(folder: &Path, sectors: u32, format: Format, overwrite: Overwrite) -> Encoder {
        let target = Target {
            path: folder.join("a").with_extension(format.extension()),
            sectors,
            format,
            attached: 0,
        };
        let prepared = prepare(folder, &[target], overwrite, tempfile::tempfile).unwrap();
        let file = prepared.files.into_iter().next().unwrap();
        file.encoder(&[], None).unwrap()
    }

    #[test]
    fn another_reader_finds_every_sample_of_a_wav_file() {
        let folder = tempfile::tempdir().unwrap();
        let mut wav = pending(folder.path(), 3, Format::Wav, Overwrite::Refuse);
        for n in 0..3 {
            wav.write(&sector(n)).unwrap();
        }
        let saved = wav.finish().unwrap();
        let all: Vec<u8> = (0..3).flat_map(sector).collect();
        assert_eq!(saved.crc32, crc32fast::hash(&all));
        assert_eq!(fs::metadata(&saved.path).unwrap().len(), 44 + 3 * 2352);

        // The simulated disc has a WAV reader of its own.
        let path = saved.path.to_string_lossy().replace('\\', "/");
        let spec = format!(
            "[disc]\n[[disc.tracks]]\nsectors = 4\ncontent = {{ wav = {{ path = \"{path}\" }} }}"
        );
        let disc = SimDrive::new(SimSpec::from_toml(&spec).unwrap())
            .unwrap()
            .disc();
        for n in 0..3 {
            assert_eq!(disc.sector(i32::from(n)), sector(n));
        }
        assert_eq!(disc.sector(3), [0; SECTOR_BYTES]);
    }

    #[test]
    fn a_file_with_too_little_audio_never_gets_its_name() {
        for format in [Format::Flac, Format::Wav] {
            let folder = tempfile::tempdir().unwrap();
            let mut file = pending(folder.path(), 2, format, Overwrite::Refuse);
            file.write(&sector(0)).unwrap();
            assert!(file.finish().is_err());
            let mut file = pending(folder.path(), 1, format, Overwrite::Refuse);
            file.write(&sector(0)).unwrap();
            assert!(file.write(&sector(1)).is_err());
            drop(file);
            assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_name_taken_during_the_rip_costs_neither_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.wav");
        for (overwrite, name) in [
            (Overwrite::Refuse, "a (2).wav"),
            (Overwrite::Replace, "a.wav"),
        ] {
            let mut wav = pending(folder.path(), 1, Format::Wav, overwrite);
            fs::write(&path, "other").unwrap();
            wav.write(&sector(0)).unwrap();
            let saved = wav.finish().unwrap();
            assert_eq!(saved.path, folder.path().join(name));
            assert_eq!(fs::read(&saved.path).unwrap()[44..], sector(0));
            if overwrite == Overwrite::Refuse {
                assert_eq!(fs::read(&path).unwrap(), b"other");
                fs::remove_file(&path).unwrap();
            }
        }
    }

    /// The decoder comes from another hand than the encoder, so it sees what players see.
    #[test]
    fn another_reader_finds_tags_and_cover() {
        use symphonia::core::{
            formats::{probe::Hint, FormatOptions},
            io::MediaSourceStream,
            meta::{MetadataOptions, StandardVisualKey},
        };
        let png = include_bytes!("../../../apps/desktop/src-tauri/icons/32x32.png");
        let cover = Cover::new(png.to_vec()).unwrap();
        let tags = [
            ("TITLE", "Überfluss"),
            ("ARTIST", "Ann"),
            ("ARTIST", "夜の音"),
            ("COMMENT", "one\ntwo"),
        ];
        let tags = tags.map(|(name, value)| (name.to_owned(), value.to_owned()));
        let folder = tempfile::tempdir().unwrap();
        let target = Target {
            path: folder.path().join("a.flac"),
            sectors: 1,
            format: Format::Flac,
            attached: png.len() as u64,
        };
        let prepared = prepare(
            folder.path(),
            &[target],
            Overwrite::Refuse,
            tempfile::tempfile,
        );
        let file = prepared.unwrap().files.remove(0);
        let mut file = file.encoder(&tags, Some(&cover)).unwrap();
        file.write(&sector(1)).unwrap();
        let saved = file.finish().unwrap();

        let stream = MediaSourceStream::new(
            Box::new(File::open(saved.path).unwrap()),
            Default::default(),
        );
        let mut format = symphonia::default::get_probe()
            .probe(
                &Hint::new(),
                stream,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .unwrap();
        let mut metadata = format.metadata();
        let media = &metadata.skip_to_latest().unwrap().media;
        let found: Vec<_> = media
            .tags
            .iter()
            .map(|tag| (tag.raw.key.to_uppercase(), tag.raw.value.to_string()))
            .collect();
        for tag in &tags {
            assert!(found.contains(tag), "{tag:?} in {found:?}");
        }
        assert_eq!(media.visuals.len(), 1);
        assert_eq!(*media.visuals[0].data, *png);
        assert_eq!(media.visuals[0].usage, Some(StandardVisualKey::FrontCover));
    }

    /// Audio of very different kinds, from silence to samples no encoder can shorten.
    fn random_audio(rng: &mut SplitMix64) -> Vec<u8> {
        let sectors = 1 + rng.below(12) as usize;
        let kind = rng.below(7);
        let (step, loud) = (1 + rng.below(3000) as i64, 1 + rng.below(32_767) as i64);
        let mut last = 0i64;
        let mut audio = Vec::with_capacity(sectors * SECTOR_BYTES);
        for n in 0..sectors as i64 * 588 {
            let left = match kind {
                0 => 0,
                1 => rng.between(-32_768, 32_767),
                2 => (last + rng.between(-step, step)).clamp(-32_768, 32_767),
                3 => ((n * step) % (2 * loud) - loud).clamp(-32_768, 32_767),
                4 if n / step % 2 == 0 => -32_768,
                4 => 32_767,
                5 => rng.between(-128, 127) * 256,
                _ if rng.chance(0.01) => rng.between(-loud, loud),
                _ => 0,
            };
            last = left;
            let right = match kind {
                1 => rng.between(-32_768, 32_767),
                2 => (left + rng.between(-20, 20)).clamp(-32_768, 32_767),
                4 => -1 - left,
                _ => left,
            };
            audio.extend((left as i16).to_le_bytes());
            audio.extend((right as i16).to_le_bytes());
        }
        audio
    }

    #[test]
    fn a_thousand_random_flac_files_are_bit_equal() {
        std::thread::scope(|scope| {
            for worker in 0..8 {
                scope.spawn(move || {
                    let folder = tempfile::tempdir().unwrap();
                    let path = folder.path();
                    for number in 0..125u64 {
                        let mut rng = SplitMix64::keyed(58, &[worker, number]);
                        let audio = random_audio(&mut rng);
                        let sectors = (audio.len() / SECTOR_BYTES) as u32;
                        let mut flac = pending(path, sectors, Format::Flac, Overwrite::Replace);
                        // In pieces that match neither sectors nor blocks of the encoder.
                        for piece in audio.chunks(4 * (1 + rng.below(5000) as usize)) {
                            flac.write(piece).unwrap();
                        }
                        let saved = flac.finish().unwrap();
                        let mut found = Vec::new();
                        let file = File::open(&saved.path).unwrap();
                        crate::flac::decode(file, |part| found.extend_from_slice(part)).unwrap();
                        assert!(found == audio, "{worker} {number}");
                        assert_eq!(saved.crc32, crc32fast::hash(&audio));
                    }
                });
            }
        });
    }
}
