//! Names for a disc: who made it and what the tracks are called.

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use copycraft_core::{musicbrainz_id, Toc};
use copycraft_library::{Library, LibraryError};
use copycraft_metadata as metadata;
use copycraft_metadata::{Album, Suggestions};
use copycraft_net::{Client, Http, NetError, RealTimer, Service, CONTACT};
use thiserror::Error;

const MUSICBRAINZ: Service = Service {
    host: metadata::HOST,
    // One question a second is allowed.
    pause: Duration::from_secs(1),
    max_bytes: metadata::MAX_BYTES,
    keep: Duration::from_secs(24 * 60 * 60),
    leads_to: &[],
};
/// Nobody waits longer for a name.
const PATIENCE: Duration = Duration::from_secs(15);

#[derive(Debug, Error)]
pub enum NamesError {
    #[error("MusicBrainz: {0}")]
    Net(#[from] NetError),
    #[error("the answer of MusicBrainz makes no sense")]
    Nonsense,
}

/// Asks MusicBrainz and the Cover Art Archive. Keep one for the whole program: only then do the pauses hold.
pub struct Names(pub(crate) Client);

impl Names {
    pub fn new(client: Client) -> Self {
        Self(client)
    }

    /// Over the real network, with the answers beside the library. `None`: there is no connection,
    /// or the program has no contact yet, which MusicBrainz asks for.
    pub fn online(library: Option<&Path>) -> Option<Self> {
        CONTACT?;
        let http = Http::new().ok()?;
        let cache = library.and_then(Path::parent).map(|f| f.join("answers"));
        let client = Client::new(Box::new(http), Box::new(RealTimer::default()), cache);
        Some(Self(client))
    }

    /// No releases: MusicBrainz does not know the disc. Never use it for simulated discs.
    pub fn suggest(&self, toc: &Toc) -> Result<Suggestions, NamesError> {
        let Some(url) = metadata::url(toc) else {
            return Ok(Suggestions::default());
        };
        match self.0.get(&MUSICBRAINZ, &url, PATIENCE)? {
            Some(answer) => metadata::parse(&answer, toc).ok_or(NamesError::Nonsense),
            None => Ok(Suggestions::default()),
        }
    }
}

/// The answer a simulated disc brings along: `cd.musicbrainz.json` beside `cd.toml`. `None`: it has
/// none.
pub fn simulated_names(disc: &Path, toc: &Toc) -> Option<Result<Suggestions, NamesError>> {
    let path: PathBuf = disc.with_extension("musicbrainz.json");
    let answer = fs::read(path).ok()?;
    Some(metadata::parse(&answer, toc).ok_or(NamesError::Nonsense))
}

/// What the owner said about the disc earlier. Comes before every other source (R-M1).
pub fn kept_album(library: &Library, toc: &Toc) -> Result<Option<Album>, LibraryError> {
    musicbrainz_id(toc).map_or(Ok(None), |disc| library.album(&disc))
}

/// Without audio there is nothing to keep.
pub fn keep_album(library: &mut Library, toc: &Toc, album: Album) -> Result<(), LibraryError> {
    musicbrainz_id(toc).map_or(Ok(()), |disc| library.save_album(&disc, &album.cleaned()))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use copycraft_drive_sim::SimDrive;
    use copycraft_net::{Reply, Transport};

    use super::*;

    #[derive(Clone)]
    struct Fake(Arc<Mutex<Vec<String>>>, u16, &'static str);

    impl Transport for Fake {
        fn get(&self, url: &str, _: Duration, _: usize) -> Result<Reply, NetError> {
            self.0.lock().unwrap().push(url.to_owned());
            Ok(Reply {
                status: self.1,
                retry_after: None,
                location: None,
                body: self.2.into(),
            })
        }
    }

    fn ask(status: u16, body: &'static str) -> (Result<Suggestions, NamesError>, Vec<String>) {
        let drive =
            SimDrive::from_toml("seed = 1\n[disc]\n[[disc.tracks]]\nsectors = 750\n").unwrap();
        let fake = Fake(Arc::default(), status, body);
        let client = Client::new(Box::new(fake.clone()), Box::new(RealTimer::default()), None);
        let found = Names::new(client).suggest(drive.disc().toc());
        let asked = fake.0.lock().unwrap().clone();
        (found, asked)
    }

    #[test]
    fn a_disc_is_asked_for_once() {
        let answer = r#"{"releases": [{"id": "r", "title": "Tones",
            "media": [{"track-count": 1, "tracks": [{"title": "One", "length": 10000}]}]}]}"#;
        let (found, asked) = ask(200, answer);
        let found = found.unwrap();
        assert!(!found.exact);
        assert_eq!(found.releases[0].tracks[0].title, "One");
        assert_eq!(asked.len(), 1);
        assert!(asked[0].ends_with("&toc=1+1+900+150"), "{}", asked[0]);
    }

    #[test]
    fn unknown_and_broken_are_told_apart() {
        assert_eq!(ask(404, "").0.unwrap(), Suggestions::default());
        assert!(matches!(ask(200, "<html>").0, Err(NamesError::Nonsense)));
        assert!(matches!(ask(500, "").0, Err(NamesError::Net(_))));
    }
}
