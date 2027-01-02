//! Lookup of a disc at MusicBrainz, <https://musicbrainz.org/doc/MusicBrainz_API#discid>.

use copycraft_core::{musicbrainz_id, Toc, TrackKind};
use serde::{Deserialize, Deserializer};

use crate::{text::clean, Artist, Label, Release, Suggestions, TrackNames};

pub const HOST: &str = "musicbrainz.org";
/// Compilations with many editions are large.
pub const MAX_BYTES: usize = 8 << 20;

/// Frames before LBA 0.
const PAUSE: i32 = 150;
/// More than anybody wants to choose from.
const MOST_RELEASES: usize = 100;
const MOST_MEDIA: usize = 200;
const MOST_TRACKS: usize = 99;
const MOST_ARTISTS: usize = 50;

/// Asks for the disc ID and, if that is unknown, for discs with tracks of similar length. Sends
/// nothing but the table of contents (R-V3). `None`: there is no audio on the disc.
pub fn url(toc: &Toc) -> Option<String> {
    let id = musicbrainz_id(toc)?;
    let tracks = counted(toc);
    // `discids` is refused here with status 400, for every disc. The answer has them anyway.
    let mut url = format!(
        "https://{HOST}/ws/2/discid/{id}?fmt=json&cdstubs=no\
         &inc=artist-credits+labels+recordings"
    );
    // The service knows only discs that begin with track 1.
    if tracks.first()?.number == 1 {
        let end = toc.track_range(tracks.last()?.number)?.end.0 + PAUSE;
        url += &format!("&toc=1+{}+{end}", tracks.len());
        for track in tracks {
            url += &format!("+{}", track.start.0 + PAUSE);
        }
    }
    Some(url)
}

/// The tracks that make the disc ID: all up to the last one with audio.
fn counted(toc: &Toc) -> &[copycraft_core::TocTrack] {
    let audio = |track: &copycraft_core::TocTrack| track.kind == TrackKind::Audio;
    let last = toc.tracks().iter().rposition(audio);
    &toc.tracks()[..last.map_or(0, |last| last + 1)]
}

#[derive(Deserialize)]
struct Answer {
    /// Only there if the disc ID is known.
    id: Option<String>,
    #[serde(default)]
    releases: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawRelease {
    id: String,
    title: String,
    #[serde(default, deserialize_with = "or_empty")]
    artist_credit: Vec<RawArtist>,
    date: Option<String>,
    country: Option<String>,
    #[serde(default, deserialize_with = "or_empty")]
    label_info: Vec<RawLabelInfo>,
    barcode: Option<String>,
    disambiguation: Option<String>,
    #[serde(default, deserialize_with = "or_empty")]
    media: Vec<RawMedium>,
}

#[derive(Deserialize)]
struct RawArtist {
    name: String,
    joinphrase: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawLabelInfo {
    catalog_number: Option<String>,
    label: Option<RawLabel>,
}

#[derive(Deserialize)]
struct RawLabel {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawMedium {
    position: Option<u32>,
    title: Option<String>,
    track_count: Option<u32>,
    #[serde(default, deserialize_with = "or_empty")]
    discs: Vec<RawDisc>,
    #[serde(default, deserialize_with = "or_empty")]
    tracks: Vec<RawTrack>,
}

#[derive(Deserialize)]
struct RawDisc {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawTrack {
    position: Option<u32>,
    title: Option<String>,
    /// Milliseconds.
    length: Option<u64>,
    #[serde(default, deserialize_with = "or_empty")]
    artist_credit: Vec<RawArtist>,
}

/// The service writes `null` for a list that is not there.
fn or_empty<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::deserialize(from)?.unwrap_or_default())
}

/// Reads an answer about the disc with this table of contents. `None`: it makes no sense.
/// Everything in it may be wrong or meant to do harm (R-V5).
pub fn parse(answer: &[u8], toc: &Toc) -> Option<Suggestions> {
    if answer.len() > MAX_BYTES {
        return None;
    }
    let answer: Answer = serde_json::from_slice(answer).ok()?;
    let id = musicbrainz_id(toc)?;
    let exact = answer.id.as_deref() == Some(&*id);
    let releases = answer.releases.into_iter().take(MOST_RELEASES);
    // One release that makes no sense does not spoil the others.
    let mut releases: Vec<(u64, Release)> = releases
        .filter_map(|raw| release(serde_json::from_value(raw).ok()?, &id, toc))
        .collect();
    // Editions of the same disc have the same lengths; then the oldest is first.
    releases.sort_by(|(a, left), (b, right)| {
        let by_length = if exact { 0.cmp(&0) } else { a.cmp(b) };
        let date = |release: &Release| release.date.clone().unwrap_or_else(|| "~".into());
        by_length.then_with(|| date(left).cmp(&date(right)))
    });
    Some(Suggestions {
        exact,
        releases: releases.into_iter().map(|(_, release)| release).collect(),
    })
}

/// With how far the lengths of its tracks are from those of the disc.
fn release(raw: RawRelease, id: &str, toc: &Toc) -> Option<(u64, Release)> {
    let count = raw.media.len().min(MOST_MEDIA) as u32;
    let mut media: Vec<(u32, RawMedium)> = (1..).zip(raw.media).take(MOST_MEDIA).collect();
    let known = |medium: &RawMedium| medium.discs.iter().any(|disc| disc.id == id);
    let at = media.iter().position(|(_, m)| known(m)).or_else(|| {
        let tracks = counted(toc).len();
        let fits = |m: &RawMedium| m.track_count.map_or(m.tracks.len(), |n| n as usize) == tracks;
        let fitting = media.iter().enumerate().filter(|(_, (_, m))| fits(m));
        fitting
            .min_by_key(|(_, (_, m))| distance(m, toc))
            .map(|(at, _)| at)
    })?;
    let (place, medium) = media.swap_remove(at);
    let away = distance(&medium, toc);

    let tracks = medium.tracks.into_iter().take(MOST_TRACKS);
    let tracks = tracks.zip(1..).filter_map(|(track, place)| {
        let number = u8::try_from(track.position.unwrap_or(place)).ok()?;
        Some(TrackNames {
            number,
            title: text(track.title)?,
            artists: artists(track.artist_credit),
        })
    });
    let labels = raw.label_info.into_iter().take(MOST_ARTISTS);
    let labels = labels.map(|info| Label {
        name: info.label.and_then(|label| text(label.name)),
        catalog_number: text(info.catalog_number),
    });
    let release = Release {
        id: text(Some(raw.id))?,
        title: text(Some(raw.title))?,
        artists: artists(raw.artist_credit),
        date: text(raw.date),
        country: text(raw.country),
        labels: labels
            .filter(|label| label.name.is_some() || label.catalog_number.is_some())
            .collect(),
        barcode: text(raw.barcode),
        remark: text(raw.disambiguation),
        medium: medium.position.unwrap_or(place),
        media: count,
        medium_title: text(medium.title),
        tracks: tracks.collect(),
    };
    Some((away, release))
}

/// Milliseconds by which the tracks differ in all. Unknown lengths are far away.
fn distance(medium: &RawMedium, toc: &Toc) -> u64 {
    let known = medium.tracks.iter().zip(counted(toc));
    let mut away = known.map(|(track, on_disc)| {
        let range = toc.track_range(on_disc.number)?;
        let length = (range.end.0 - range.start.0).max(0) as u64 * 1000 / 75;
        Some(track.length?.abs_diff(length))
    });
    let sum = away.try_fold(0u64, |sum, track| sum.checked_add(track?));
    sum.filter(|_| !medium.tracks.is_empty())
        .unwrap_or(u64::MAX)
}

fn artists(raw: Vec<RawArtist>) -> Vec<Artist> {
    let raw = raw.into_iter().take(MOST_ARTISTS);
    let artists = raw.filter_map(|artist| {
        let join = artist.joinphrase.unwrap_or_default();
        Some(Artist {
            name: text(Some(artist.name))?,
            // The spaces around it count.
            join: clean(&join),
        })
    });
    artists.collect()
}

fn text(raw: Option<String>) -> Option<String> {
    let text = clean(&raw?).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use copycraft_core::{Lba, TocTrack};
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;
    use crate::{credit, text::LONGEST_TEXT};

    /// `offsets` as in the published example, counted from the start of the disc time.
    fn toc(offsets: &[i32], lead_out: i32) -> Toc {
        let tracks = offsets.iter().zip(1..).map(|(offset, number)| TocTrack {
            number,
            session: 1,
            start: Lba(offset - PAUSE),
            kind: TrackKind::Audio,
            pre_emphasis: false,
            copy_permitted: false,
        });
        Toc::from_single_lead_out(tracks.collect(), Lba(lead_out - PAUSE)).unwrap()
    }

    /// Three tracks of 10, 20 and 30 seconds.
    fn small() -> Toc {
        toc(&[150, 900, 2400], 4650)
    }

    fn medium(lengths: &[u64]) -> serde_json::Value {
        let tracks = lengths.iter().zip(1..).map(|(length, position)| {
            json!({"position": position, "title": format!("Song {position}"), "length": length})
        });
        json!({"position": 1, "track-count": lengths.len(), "tracks": tracks.collect::<Vec<_>>()})
    }

    fn read(answer: &serde_json::Value) -> Suggestions {
        parse(answer.to_string().as_bytes(), &small()).unwrap()
    }

    #[test]
    fn only_the_table_of_contents_is_sent() {
        // The example from the documentation of the disc ID.
        let toc = toc(&[150, 15363, 32314, 46592, 63414, 80489], 95462);
        assert_eq!(
            url(&toc).unwrap(),
            "https://musicbrainz.org/ws/2/discid/49HHV7Eb8UKF3aQiNmu1GR8vKTY-?fmt=json&cdstubs=no\
             &inc=artist-credits+labels+recordings\
             &toc=1+6+95462+150+15363+32314+46592+63414+80489"
        );
    }

    #[test]
    fn everything_that_tells_editions_apart_is_there() {
        let id = musicbrainz_id(&small()).unwrap();
        let mut second = medium(&[10_000, 20_000, 30_000]);
        second["position"] = json!(2);
        second["title"] = json!("Live");
        second["discs"] = json!([{"id": id}]);
        second["tracks"][1]["artist-credit"] =
            json!([{"name": "Ann", "joinphrase": " feat. "}, {"name": "Ben"}]);
        let answer = json!({"id": id, "releases": [{
            "id": "r1", "title": "Töne", "artist-credit": [{"name": "Ann", "joinphrase": ""}],
            "date": "2004-05-17", "country": "DE", "barcode": "4001", "disambiguation": "remaster",
            "label-info": [{"catalog-number": "C 1", "label": {"name": "Lab"}}, {"label": null}],
            "media": [medium(&[10_000, 20_000, 30_000]), second],
        }]});
        let found = read(&answer);
        assert!(found.exact);
        let release = &found.releases[0];
        assert_eq!(
            (&*release.title, &*credit(&release.artists)),
            ("Töne", "Ann")
        );
        assert_eq!(release.date.as_deref(), Some("2004-05-17"));
        assert_eq!(release.country.as_deref(), Some("DE"));
        assert_eq!(release.barcode.as_deref(), Some("4001"));
        assert_eq!(release.remark.as_deref(), Some("remaster"));
        assert_eq!(release.labels.len(), 1);
        assert_eq!(release.labels[0].catalog_number.as_deref(), Some("C 1"));
        // The disc ID tells which of two discs it is.
        assert_eq!((release.medium, release.media), (2, 2));
        assert_eq!(release.medium_title.as_deref(), Some("Live"));
        assert_eq!(credit(&release.tracks[1].artists), "Ann feat. Ben");
    }

    #[test]
    fn similar_discs_are_sorted_by_their_lengths() {
        let release = |id: &str, date: &str, media: serde_json::Value| json!({"id": id, "title": id, "date": date, "media": media});
        let answer = json!({"release-count": 4, "releases": [
            release("far", "1990", json!([medium(&[10_000, 25_000, 30_000])])),
            release("near", "2001", json!([medium(&[1, 2, 3]), medium(&[10_100, 20_000, 30_000])])),
            release("other", "1980", json!([medium(&[10_000, 20_000])])),
            {"title": 7},
            release("unknown", "1970", json!([{"track-count": 3}])),
        ]});
        let found = read(&answer);
        assert!(!found.exact);
        let ids: Vec<_> = found.releases.iter().map(|r| &*r.id).collect();
        assert_eq!(ids, ["near", "far", "unknown"]);
        // Of two discs that fit, the one with the right lengths.
        assert_eq!(found.releases[0].media, 2);
    }

    #[test]
    fn editions_of_the_same_disc_are_sorted_by_date() {
        let id = musicbrainz_id(&small()).unwrap();
        let release = |name: &str, date: Option<&str>| {
            json!({"id": name, "title": name, "date": date,
                "media": [medium(&[10_000, 20_000, 30_000])]})
        };
        let list = [
            release("c", None),
            release("b", Some("2010")),
            release("a", Some("1999")),
        ];
        let found = read(&json!({"id": id, "releases": list}));
        let ids: Vec<_> = found.releases.iter().map(|r| &*r.id).collect();
        assert_eq!(ids, ["a", "b", "c"]);
    }

    #[test]
    fn harmful_text_is_cleaned() {
        let long = "x".repeat(5000);
        let answer = json!({"releases": [{"id": "r", "title": "a\u{202e}b\n\u{0}c",
            "barcode": " ", "disambiguation": long,
            "artist-credit": null, "media": [medium(&[1, 2, 3])]}]});
        let release = &read(&answer).releases[0];
        assert_eq!((&*release.title, &release.barcode), ("abc", &None));
        assert_eq!(release.remark.as_ref().unwrap().len(), LONGEST_TEXT);
        assert_eq!(parse(b"<html>", &small()), None);
        assert_eq!(read(&json!({"releases": []})).releases, []);
    }

    proptest! {
        #[test]
        fn no_answer_makes_it_fall_over(
            bytes in proptest::collection::vec(any::<u8>(), 0..300),
            cut in 0usize..400,
            at in 0usize..400,
            byte: u8,
        ) {
            parse(&bytes, &small());
            // Damaged answers get further into the reader than noise.
            let answer = json!({"id": "x", "releases": [{"id": "r", "title": "t",
                "media": [medium(&[1, 2, 3])], "date": null}]});
            let mut good = answer.to_string().into_bytes();
            let length = good.len();
            good[at % length] = byte;
            parse(&good, &small());
            parse(&good[..cut.min(length)], &small());
        }

        #[test]
        fn any_position_and_length_is_taken(position: u32, length: u64, count: u32) {
            let track = json!({"position": position, "title": "s", "length": length});
            let medium = json!({"position": position, "track-count": count,
                "tracks": vec![track; 3]});
            let answer = json!({"releases": [{"id": "r", "title": "t", "media": [medium]}]});
            read(&answer);
        }
    }
}
