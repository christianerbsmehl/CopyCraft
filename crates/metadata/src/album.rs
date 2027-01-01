//! What the owner says about a disc. Comes from a source or is typed in, and ends up in tags and
//! file names.

use serde::{Deserialize, Serialize};

use crate::{credit, text::clean, Artist, Release};

const LONGEST_COMMENT: usize = 4000;

/// An empty text means that nothing is known.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Album {
    pub title: String,
    pub artist: String,
    /// The same one by one, as a source knows them. Only counts while it gives `artist`: whoever
    /// types another name need not care.
    pub artists: Vec<Artist>,
    /// Who plays, if the artist is the composer.
    pub performer: String,
    pub composer: String,
    /// `2004`, `2004-05` or `2004-05-17`.
    pub date: String,
    pub genre: String,
    pub label: String,
    pub catalog_number: String,
    pub barcode: String,
    pub comment: String,
    /// Which disc of how many.
    pub medium: Option<u32>,
    pub media: Option<u32>,
    /// The edition at MusicBrainz.
    pub release_id: Option<String>,
    pub tracks: Vec<AlbumTrack>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlbumTrack {
    pub number: u8,
    pub title: String,
    /// Empty: the one of the album.
    pub artist: String,
    /// As in the album.
    pub artists: Vec<Artist>,
    /// Empty: the one of the album.
    pub composer: String,
}

/// Several artists are separated by a semicolon if somebody typed them.
fn single(text: &str, artists: &[Artist]) -> Vec<String> {
    if !artists.is_empty() && credit(artists) == text {
        return artists.iter().map(|a| a.name.trim().to_owned()).collect();
    }
    several(text)
}

pub(crate) fn several(text: &str) -> Vec<String> {
    let names = text.split(';').map(str::trim);
    let names = names.filter(|name| !name.is_empty());
    names.map(str::to_owned).collect()
}

impl Album {
    pub fn track(&self, number: u8) -> Option<&AlbumTrack> {
        self.tracks.iter().find(|track| track.number == number)
    }

    pub fn artist_of(&self, track: u8) -> &str {
        let own = self.track(track).map(|track| &*track.artist);
        own.filter(|own| !own.is_empty()).unwrap_or(&self.artist)
    }

    pub fn composer_of(&self, track: u8) -> &str {
        let own = self.track(track).map(|track| &*track.composer);
        own.filter(|own| !own.is_empty()).unwrap_or(&self.composer)
    }

    /// One by one.
    pub fn artists(&self) -> Vec<String> {
        single(&self.artist, &self.artists)
    }

    /// One by one.
    pub fn artists_of(&self, track: u8) -> Vec<String> {
        match self.track(track).filter(|track| !track.artist.is_empty()) {
            Some(track) => single(&track.artist, &track.artists),
            None => self.artists(),
        }
    }

    pub fn is_empty(&self) -> bool {
        let tracks = self.tracks.iter().map(|track| AlbumTrack {
            number: 0,
            ..track.clone()
        });
        let tracks = tracks.filter(|track| *track != AlbumTrack::default());
        *self
            == Self {
                tracks: self.tracks.clone(),
                ..Self::default()
            }
            && tracks.count() == 0
    }

    /// Without characters that hide or turn text, and without spaces around it.
    pub fn cleaned(mut self) -> Self {
        let album = [
            &mut self.title,
            &mut self.artist,
            &mut self.performer,
            &mut self.composer,
            &mut self.date,
            &mut self.genre,
            &mut self.label,
            &mut self.catalog_number,
            &mut self.barcode,
        ];
        let tracks = self.tracks.iter_mut();
        let tracks = tracks.flat_map(|t| [&mut t.title, &mut t.artist, &mut t.composer]);
        for text in album.into_iter().chain(tracks) {
            *text = clean(text).trim().to_owned();
        }
        // A comment may have several lines.
        let lines = self
            .comment
            .lines()
            .map(|line| clean(line).trim_end().to_owned());
        let comment = lines.collect::<Vec<_>>().join("\n");
        self.comment = comment.trim().chars().take(LONGEST_COMMENT).collect();
        if credit(&self.artists) != self.artist {
            self.artists.clear();
        }
        for track in &mut self.tracks {
            if credit(&track.artists) != track.artist {
                track.artists.clear();
            }
        }
        self
    }
}

impl From<&Release> for Album {
    fn from(release: &Release) -> Self {
        let artist = credit(&release.artists);
        let tracks = release.tracks.iter().map(|track| {
            let own = credit(&track.artists);
            let same = own == artist;
            AlbumTrack {
                number: track.number,
                title: track.title.clone(),
                artist: if same { String::new() } else { own },
                artists: if same {
                    Vec::new()
                } else {
                    track.artists.clone()
                },
                composer: String::new(),
            }
        });
        let label = release.labels.first().cloned().unwrap_or_default();
        Self {
            title: release.title.clone(),
            tracks: tracks.collect(),
            artist,
            artists: release.artists.clone(),
            date: release.date.clone().unwrap_or_default(),
            label: label.name.unwrap_or_default(),
            catalog_number: label.catalog_number.unwrap_or_default(),
            barcode: release.barcode.clone().unwrap_or_default(),
            medium: Some(release.medium),
            media: Some(release.media),
            release_id: Some(release.id.clone()),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Artist, Label, TrackNames};

    fn by(name: &str) -> Vec<Artist> {
        vec![Artist {
            name: name.into(),
            join: String::new(),
        }]
    }

    #[test]
    fn an_edition_becomes_an_album() {
        let track = |number, artist| TrackNames {
            number,
            title: format!("Song {number}"),
            artists: by(artist),
        };
        let release = Release {
            id: "r1".into(),
            title: "Tones".into(),
            artists: by("Ann"),
            labels: vec![Label {
                name: Some("Lab".into()),
                catalog_number: Some("C 1".into()),
            }],
            medium: 2,
            media: 3,
            tracks: vec![track(1, "Ann"), track(2, "Ben")],
            ..Release::default()
        };
        let album = Album::from(&release);
        assert_eq!((&*album.artist, &*album.label), ("Ann", "Lab"));
        assert_eq!((album.medium, album.media), (Some(2), Some(3)));
        // Only who differs from the album is named.
        assert_eq!(album.tracks[0].artist, "");
        assert_eq!(album.tracks[1].artist, "Ben");
    }

    #[test]
    fn typed_text_is_cleaned() {
        let album = Album {
            title: "  a\u{202e}b\n ".into(),
            comment: "one\r\n  two\u{0}\n\n".into(),
            ..Album::default()
        };
        let album = album.cleaned();
        assert_eq!(album.title, "ab");
        assert_eq!(album.comment, "one\n  two");
        assert!(!album.is_empty());
    }

    #[test]
    fn an_album_without_any_text_is_empty() {
        let track = AlbumTrack {
            number: 7,
            ..AlbumTrack::default()
        };
        let mut album = Album {
            tracks: vec![track],
            ..Album::default()
        };
        assert!(album.is_empty());
        album.tracks[0].composer = "Cleo".into();
        assert!(!album.is_empty());
        // What an older version did not know is empty.
        let old: Album = serde_json::from_str(r#"{"title": "a"}"#).unwrap();
        assert_eq!(old.title, "a");
    }
}
