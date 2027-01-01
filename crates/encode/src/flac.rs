//! FLAC. Encoder and decoder come from different hands, so that neither hides an error of the
//! other (docs/spec.md, section 5).

use std::{
    fs::File,
    io::{self, Seek, Write},
};

use flac_codec::encode::{FlacSampleWriter, Options};
use symphonia::core::{
    codecs::audio::AudioDecoderOptions,
    errors::Error as DecodeError,
    formats::{probe::Hint, FormatOptions, TrackType},
    io::MediaSourceStream,
    meta::MetadataOptions,
};

use crate::{file::AudioDigest, Cover, Tag};

/// Audio that cannot be shortened is stored as it is, with some bytes for every block. The rest is
/// room for tags and the seek table.
pub(crate) fn most_bytes(audio: u64) -> u64 {
    audio + audio / 64 + (1 << 16)
}

pub(crate) struct FlacWriter<W: Write + Seek> {
    encoder: FlacSampleWriter<W>,
    samples: Vec<i32>,
}

impl<W: Write + Seek> FlacWriter<W> {
    pub fn new(
        writer: W,
        audio_bytes: u64,
        tags: &[Tag],
        cover: Option<&Cover>,
    ) -> io::Result<Self> {
        let mut options = tags
            .iter()
            .fold(Options::default(), |options, (name, value)| {
                options.tag(name, value)
            });
        if let Some(cover) = cover {
            options = options.picture(cover.picture());
        }
        let encoder = FlacSampleWriter::new_cdda(writer, options, Some(audio_bytes / 2));
        Ok(Self {
            encoder: encoder.map_err(io::Error::other)?,
            samples: Vec::new(),
        })
    }

    pub fn write(&mut self, audio: &[u8]) -> io::Result<()> {
        let samples = audio.as_chunks::<2>().0.iter();
        self.samples.clear();
        self.samples
            .extend(samples.map(|s| i32::from(i16::from_le_bytes(*s))));
        self.encoder.write(&self.samples).map_err(io::Error::other)
    }

    pub fn finish(self) -> io::Result<()> {
        self.encoder.finalize().map_err(io::Error::other)
    }
}

pub(crate) fn read_back(file: File) -> io::Result<AudioDigest> {
    let mut digest = AudioDigest::default();
    decode(file, |audio| digest.update(audio))?;
    Ok(digest)
}

/// Hands out the audio as it would be on the disc.
pub(crate) fn decode(file: File, mut take: impl FnMut(&[u8])) -> io::Result<()> {
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(io::Error::other)?;
    let params = format
        .default_track(TrackType::Audio)
        .and_then(|track| track.codec_params.as_ref()?.audio().cloned())
        .ok_or_else(|| io::Error::other("no audio in the file"))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default().verify(true))
        .map_err(io::Error::other)?;
    let mut samples: Vec<i16> = Vec::new();
    let mut audio = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(DecodeError::IoError(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                break
            }
            Err(error) => return Err(io::Error::other(error)),
        };
        let block = decoder.decode(&packet).map_err(io::Error::other)?;
        block.copy_to_vec_interleaved(&mut samples);
        audio.clear();
        audio.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        take(&audio);
    }
    // The checksum inside the file, for everybody who tests it later.
    match decoder.finalize().verify_ok {
        Some(true) => Ok(()),
        _ => Err(io::Error::other("the MD5 sum in the file is wrong")),
    }
}
