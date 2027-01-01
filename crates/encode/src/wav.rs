//! WAV: 44.1 kHz, 16 bit, stereo. The length is known in advance, so 44 fixed bytes are enough.

use std::{
    fs::File,
    io::{self, BufReader, Read},
};

use copycraft_core::BYTES_PER_SAMPLE;

use crate::file::AudioDigest;

const HEADER_BYTES: usize = 44;
const SAMPLE_RATE: u32 = 44_100;

/// `None` if the format cannot express the length.
pub(crate) fn header(audio_bytes: u64) -> Option<[u8; HEADER_BYTES]> {
    let audio = u32::try_from(audio_bytes).ok()?;
    let riff = audio.checked_add(HEADER_BYTES as u32 - 8)?;
    let mut header = [0; HEADER_BYTES];
    let mut at = 0;
    let mut put = |bytes: &[u8]| {
        header[at..at + bytes.len()].copy_from_slice(bytes);
        at += bytes.len();
    };
    put(b"RIFF");
    put(&riff.to_le_bytes());
    put(b"WAVEfmt ");
    put(&16u32.to_le_bytes());
    put(&1u16.to_le_bytes()); // PCM
    put(&2u16.to_le_bytes()); // channels
    put(&SAMPLE_RATE.to_le_bytes());
    put(&(SAMPLE_RATE * BYTES_PER_SAMPLE as u32).to_le_bytes());
    put(&(BYTES_PER_SAMPLE as u16).to_le_bytes());
    put(&16u16.to_le_bytes()); // bits
    put(b"data");
    put(&audio.to_le_bytes());
    Some(header)
}

pub(crate) fn read_back(file: File, audio_bytes: u64) -> io::Result<AudioDigest> {
    let mut reader = BufReader::with_capacity(1 << 18, file);
    let mut start = [0; HEADER_BYTES];
    reader.read_exact(&mut start)?;
    if Some(start) != header(audio_bytes) {
        return Err(io::Error::other("the header of the file is damaged"));
    }
    let mut digest = AudioDigest::default();
    let mut part = vec![0; 1 << 16];
    loop {
        match reader.read(&mut part)? {
            0 => return Ok(digest),
            length => digest.update(&part[..length]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_ends_where_the_format_does() {
        assert!(header(u64::from(u32::MAX) - 36).is_some());
        assert!(header(u64::from(u32::MAX) - 35).is_none());
    }
}
