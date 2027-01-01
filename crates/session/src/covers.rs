//! The picture on the front of a disc.

use std::{fs, path::Path, time::Duration};

use copycraft_core::{musicbrainz_id, Toc};
use copycraft_encode::{Cover, CoverError};
use copycraft_library::{Library, LibraryError};
use copycraft_metadata::coverart;
use copycraft_net::{NetError, Service};
use thiserror::Error;

use crate::Names;

const COVER_ART_ARCHIVE: Service = Service {
    host: coverart::HOST,
    // It has no rule about that.
    pause: Duration::from_secs(1),
    max_bytes: 16_000_000,
    keep: Duration::from_secs(30 * 24 * 60 * 60),
    leads_to: &[coverart::PICTURE_HOST],
};
/// The archive is slow at times, but nobody has to wait for it.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Debug, Error)]
pub enum CoverSearchError {
    #[error("Cover Art Archive: {0}")]
    Net(#[from] NetError),
    #[error("the picture cannot be used: {0}")]
    Picture(#[from] CoverError),
}

/// What the owner decided about the picture of a disc. Comes before every other source (R-M1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnCover {
    Picture(Cover),
    /// There shall be none.
    Nothing,
}

impl OwnCover {
    pub fn picture(self) -> Option<Cover> {
        match self {
            Self::Picture(cover) => Some(cover),
            Self::Nothing => None,
        }
    }
}

impl Names {
    /// The front of an edition. `None`: the archive has no picture of it.
    pub fn front(&self, release: &str) -> Result<Option<Cover>, CoverSearchError> {
        let Some(url) = coverart::front(release) else {
            return Ok(None);
        };
        let answer = self.0.get(&COVER_ART_ARCHIVE, &url, PATIENCE)?;
        Ok(answer.map(Cover::new).transpose()?)
    }
}

/// The picture a simulated disc brings along for every edition: `cd.cover.png` beside `cd.toml`.
pub fn simulated_front(disc: &Path) -> Result<Option<Cover>, CoverSearchError> {
    let mut paths = ["cover.jpg", "cover.png"]
        .iter()
        .map(|end| disc.with_extension(end));
    let found = paths.find_map(|path| fs::read(path).ok());
    Ok(found.map(Cover::new).transpose()?)
}

/// `None`: the owner did not say anything.
pub fn kept_cover(library: &Library, toc: &Toc) -> Result<Option<OwnCover>, LibraryError> {
    let Some(disc) = musicbrainz_id(toc) else {
        return Ok(None);
    };
    Ok(match library.cover(&disc)? {
        None => None,
        Some(None) => Some(OwnCover::Nothing),
        // Only good ones get in, so a bad one is as good as none.
        Some(Some(bytes)) => Cover::new(bytes).ok().map(OwnCover::Picture),
    })
}

/// `None`: forgets what the owner said.
pub fn keep_cover(
    library: &mut Library,
    toc: &Toc,
    own: Option<&OwnCover>,
) -> Result<(), LibraryError> {
    let Some(disc) = musicbrainz_id(toc) else {
        return Ok(());
    };
    match own {
        None => library.forget_cover(&disc),
        Some(OwnCover::Nothing) => library.save_cover(&disc, None),
        Some(OwnCover::Picture(cover)) => library.save_cover(&disc, Some(cover.bytes())),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use copycraft_net::{Client, RealTimer, Reply, Transport};

    use super::*;

    const ICON: &[u8] = include_bytes!("../../../apps/desktop/src-tauri/icons/32x32.png");
    const RELEASE: &str = "01234567-89ab-cdef-0123-456789abcdef";

    #[derive(Clone)]
    struct Archive(Arc<Mutex<Vec<String>>>, &'static [u8]);

    impl Transport for Archive {
        fn get(&self, url: &str, _: Duration, _: usize) -> Result<Reply, NetError> {
            self.0.lock().unwrap().push(url.to_owned());
            let first = url.contains("coverartarchive");
            Ok(Reply {
                status: if self.1.is_empty() {
                    404
                } else if first {
                    307
                } else {
                    200
                },
                retry_after: None,
                location: first.then(|| "http://archive.org/download/mbid/1.jpg".to_owned()),
                body: if first { Vec::new() } else { self.1.to_vec() },
            })
        }
    }

    fn ask(picture: &'static [u8], release: &str) -> (Result<Option<Cover>, String>, usize) {
        let archive = Archive(Arc::default(), picture);
        let timer = Box::new(RealTimer::default());
        let names = Names::new(Client::new(Box::new(archive.clone()), timer, None));
        let found = names.front(release).map_err(|error| error.to_string());
        let asked = archive.0.lock().unwrap().len();
        (found, asked)
    }

    #[test]
    fn the_front_of_an_edition_is_found() {
        let (found, asked) = ask(ICON, RELEASE);
        assert_eq!(found.unwrap().unwrap().bytes(), ICON);
        assert_eq!(asked, 2);
        assert_eq!(ask(b"", RELEASE), (Ok(None), 1));
        assert_eq!(ask(ICON, "typed by hand"), (Ok(None), 0));
        assert!(ask(b"<html>", RELEASE).0.is_err());
    }
}
