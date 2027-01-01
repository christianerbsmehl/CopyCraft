//! The front cover: the same bytes go into every file that can hold them and beside the files.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use flac_codec::metadata::{Picture, PictureType};
use thiserror::Error;

use crate::{output::provisional, Overwrite};

/// A FLAC file cannot hold more than 16 MB in one piece.
const MOST_BYTES: usize = 16_000_000;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoverError {
    #[error("the cover is neither JPEG nor PNG")]
    NoPicture,
    #[error("the cover is larger than 16 MB")]
    TooLarge,
}

/// JPEG or PNG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cover(Picture);

impl Cover {
    pub fn new(bytes: Vec<u8>) -> Result<Self, CoverError> {
        if bytes.len() > MOST_BYTES {
            return Err(CoverError::TooLarge);
        }
        if !believable(&bytes) {
            return Err(CoverError::NoPicture);
        }
        let picture = Picture::new(PictureType::FrontCover, "", bytes);
        let picture = picture.map_err(|_| CoverError::NoPicture)?;
        match &*picture.media_type {
            "image/jpeg" | "image/png" if picture.width > 0 && picture.height > 0 => {
                Ok(Self(picture))
            }
            _ => Err(CoverError::NoPicture),
        }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0.data
    }

    /// `image/jpeg` or `image/png`.
    pub fn media_type(&self) -> &str {
        &self.0.media_type
    }

    pub fn width(&self) -> u32 {
        self.0.width
    }

    pub fn height(&self) -> u32 {
        self.0.height
    }

    pub(crate) fn picture(&self) -> Picture {
        self.0.clone()
    }

    fn extension(&self) -> &'static str {
        match &*self.0.media_type {
            "image/png" => "png",
            _ => "jpg",
        }
    }

    /// Writes `cover.jpg` or `cover.png`. A file with the same picture stays as it is; another one
    /// is only replaced if that is wanted.
    pub fn save(&self, folder: &Path, overwrite: Overwrite) -> io::Result<PathBuf> {
        let mut file = provisional(folder)?;
        file.write_all(self.bytes())?;
        for number in 1..1000 {
            let name = match number {
                1 => format!("cover.{}", self.extension()),
                n => format!("cover ({n}).{}", self.extension()),
            };
            let path = folder.join(name);
            if overwrite == Overwrite::Replace {
                file.persist(&path)?;
                return Ok(path);
            }
            match file.persist_noclobber(&path) {
                Ok(_) => return Ok(path),
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    file = error.file;
                }
                Err(error) => return Err(error.error),
            }
            let length = self.bytes().len() as u64;
            let alike = fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == length);
            if alike && fs::read(&path)? == self.bytes() {
                return Ok(path);
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

/// Whether the colour depth is a real one. `flac-codec` calculates with it without a look, and the
/// picture may come from anywhere.
fn believable(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\x89PNG") {
        return matches!(bytes.get(24), Some(1 | 2 | 4 | 8 | 16));
    }
    let mut at = 2;
    while let Some(&[0xFF, marker, high, low]) = bytes.get(at..at + 4) {
        // The start of a frame. Three numbers in its range mean something else.
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let depth = bytes.get(at + 4);
            let colours = bytes.get(at + 9);
            return matches!(depth, Some(8 | 12 | 16)) && matches!(colours, Some(1..=4));
        }
        at += 2 + usize::from(u16::from_be_bytes([high, low]));
    }
    false
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        /// Pictures come from strangers (R-V5).
        #[test]
        fn no_picture_makes_the_program_stumble(
            start in prop::sample::select(vec![
                &b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR"[..],
                b"\xff\xd8\xff",
                b"\xff\xd8\xff\xe0\0\x04ab\xff\xc0\0\x11",
                b"GIF",
                b"",
            ]),
            rest in prop::collection::vec(any::<u8>(), 0..60),
        ) {
            if let Ok(cover) = Cover::new([start, &rest].concat()) {
                prop_assert!(cover.width() > 0 && cover.height() > 0);
            }
        }
    }

    #[test]
    fn a_photo_tells_its_size() {
        let jpeg = b"\xff\xd8\xff\xe0\0\x04ab\xff\xc0\0\x11\x08\0\x02\0\x03\x03";
        let cover = Cover::new(jpeg.to_vec()).unwrap();
        assert_eq!((cover.width(), cover.height()), (3, 2));
        assert_eq!(cover.media_type(), "image/jpeg");
    }

    /// The start of a PNG file is all that is looked at.
    fn png(last: u8) -> Vec<u8> {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend([0, 0, 0, 3, 0, 0, 0, 2, 8, 2, 0, 0, 0]);
        png.extend([0, 0, 0, 0, last]);
        png
    }

    #[test]
    fn only_pictures_every_player_knows_are_taken() {
        assert!(Cover::new(png(1)).is_ok());
        assert_eq!(Cover::new(b"GIF89a".to_vec()), Err(CoverError::NoPicture));
        assert_eq!(Cover::new(Vec::new()), Err(CoverError::NoPicture));
        let large = vec![0; MOST_BYTES + 1];
        assert_eq!(Cover::new(large), Err(CoverError::TooLarge));
    }

    #[test]
    fn another_picture_in_the_folder_is_not_lost() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let [one, two] = [1, 2].map(|n| Cover::new(png(n)).unwrap());
        for (cover, overwrite, name) in [
            (&one, Overwrite::Refuse, "cover.png"),
            (&one, Overwrite::Refuse, "cover.png"),
            (&two, Overwrite::Refuse, "cover (2).png"),
            (&two, Overwrite::Refuse, "cover (2).png"),
            (&two, Overwrite::Replace, "cover.png"),
        ] {
            let path = cover.save(folder, overwrite).unwrap();
            assert_eq!(path, folder.join(name));
            assert_eq!(fs::read(path).unwrap(), cover.bytes());
        }
        assert_eq!(fs::read_dir(folder).unwrap().count(), 2);
    }
}
