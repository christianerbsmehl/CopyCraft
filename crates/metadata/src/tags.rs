//! What is known about a track, as name and value. The names are those of Vorbis comments, which
//! other formats translate into their own.

use crate::{album::several, Album};

/// Several artists are several values of the same name (R-E3). `total`: the last audio track of the
/// disc. An album nobody knows anything about still gives the numbers.
pub fn tags(album: &Album, track: u8, total: u8) -> Vec<(String, String)> {
    let mut tags = Vec::new();
    let mut put = |name: &str, value: &str| {
        if !value.trim().is_empty() {
            tags.push((name.to_owned(), value.to_owned()));
        }
    };
    let number = |n: Option<u32>| n.map_or_else(String::new, |n| n.to_string());
    put("TITLE", album.track(track).map_or("", |t| &t.title));
    for name in album.artists_of(track) {
        put("ARTIST", &name);
    }
    put("ALBUM", &album.title);
    for name in album.artists() {
        put("ALBUMARTIST", &name);
    }
    put("TRACKNUMBER", &track.to_string());
    put("TRACKTOTAL", &total.to_string());
    put("DISCNUMBER", &number(album.medium));
    put("DISCTOTAL", &number(album.media));
    put("DATE", &album.date);
    for (name, text) in [
        ("GENRE", &*album.genre),
        ("COMPOSER", album.composer_of(track)),
        ("PERFORMER", &album.performer),
    ] {
        for value in several(text) {
            put(name, &value);
        }
    }
    put("LABEL", &album.label);
    put("CATALOGNUMBER", &album.catalog_number);
    put("BARCODE", &album.barcode);
    put("COMMENT", &album.comment);
    put(
        "MUSICBRAINZ_ALBUMID",
        album.release_id.as_deref().unwrap_or(""),
    );
    tags
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AlbumTrack, Artist};

    fn values(tags: &[(String, String)], name: &str) -> Vec<String> {
        let found = tags.iter().filter(|(n, _)| n == name);
        found.map(|(_, value)| value.clone()).collect()
    }

    #[test]
    fn several_artists_are_several_values() {
        let artist = |name: &str, join: &str| Artist {
            name: name.into(),
            join: join.into(),
        };
        let mut album = Album {
            title: "Töne 音".into(),
            artist: "Ann & Ben".into(),
            artists: vec![artist("Ann", " & "), artist("Ben", "")],
            composer: "Cleo; Dan".into(),
            medium: Some(2),
            tracks: vec![AlbumTrack {
                number: 3,
                title: "夜".into(),
                artist: "Earth, Wind & Fire; Eve".into(),
                ..AlbumTrack::default()
            }],
            ..Album::default()
        };
        let found = tags(&album, 1, 9);
        assert_eq!(values(&found, "ARTIST"), ["Ann", "Ben"]);
        assert_eq!(values(&found, "ALBUMARTIST"), ["Ann", "Ben"]);
        assert_eq!(values(&found, "COMPOSER"), ["Cleo", "Dan"]);
        assert_eq!(values(&found, "ALBUM"), ["Töne 音"]);
        assert_eq!(values(&found, "DISCNUMBER"), ["2"]);
        assert_eq!(values(&found, "TITLE"), [""; 0]);
        // Typed by hand: only the semicolon separates.
        let found = tags(&album, 3, 9);
        assert_eq!(values(&found, "ARTIST"), ["Earth, Wind & Fire", "Eve"]);
        assert_eq!(values(&found, "TITLE"), ["夜"]);
        // Another name makes the list of the source worthless.
        album.artist = "Ann".into();
        assert_eq!(values(&tags(&album, 1, 9), "ARTIST"), ["Ann"]);
        assert!(album.cleaned().artists.is_empty());
    }

    #[test]
    fn an_unknown_album_gives_only_the_numbers() {
        let found = tags(&Album::default(), 2, 9);
        let expected = [("TRACKNUMBER", "2"), ("TRACKTOTAL", "9")];
        assert_eq!(found, expected.map(|(n, v)| (n.to_owned(), v.to_owned())));
    }
}
