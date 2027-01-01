//! The naming scheme: what the files of a disc are called (R-M5). The preview and the rip ask the
//! same function, so they cannot differ.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{text::clean, Album};

/// What Windows refuses in a name.
const FORBIDDEN: [char; 9] = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
/// Windows allows 255 for a part of a path; the rest is for numbers and provisional names.
const LONGEST_PART: usize = 200;
/// Long folders leave at least so much to the file.
const ROOM_FOR_FILE: usize = 64;
const SHORTEST_PART: usize = 8;
/// For ` (2)` and the like, if a name is taken.
const ROOM_FOR_NUMBER: usize = 6;

/// How files are called. `/` and `\` begin a folder, `{title}` stands for the title. What is in
/// square brackets vanishes if something in it is unknown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Naming {
    pub scheme: String,
    /// For discs on which nobody plays more than half of the tracks.
    pub various: String,
    /// What takes the place of a character that Windows refuses.
    pub replace: BTreeMap<char, String>,
    /// `_` instead of spaces.
    pub underscores: bool,
}

impl Default for Naming {
    fn default() -> Self {
        let replace = FORBIDDEN.map(|c| {
            let other = match c {
                '\\' | '/' | '|' => "-",
                ':' => " -",
                '"' => "'",
                '<' => "(",
                '>' => ")",
                _ => "",
            };
            (c, other.to_owned())
        });
        Self {
            scheme: "{albumartist}/{album}/[CD {disc}/]{track} {title}".into(),
            various: "{albumartist}/{album}/[CD {disc}/]{track} {artist}[ - {title}]".into(),
            replace: replace.into(),
            underscores: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SchemeError {
    #[error("the naming scheme has an unknown placeholder {{{0}}}")]
    Unknown(String),
    #[error("a placeholder in the naming scheme has no closing brace")]
    Unclosed,
    #[error("the naming scheme needs {{track}} or {{title}}")]
    NoTrack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    AlbumArtist,
    Album,
    Artist,
    Title,
    Track,
    Disc,
    Discs,
    Year,
    Genre,
    Composer,
    Performer,
    Label,
    Catalog,
}

const FIELDS: [(&str, Field); 13] = [
    ("track", Field::Track),
    ("title", Field::Title),
    ("artist", Field::Artist),
    ("albumartist", Field::AlbumArtist),
    ("album", Field::Album),
    ("year", Field::Year),
    ("disc", Field::Disc),
    ("discs", Field::Discs),
    ("genre", Field::Genre),
    ("composer", Field::Composer),
    ("performer", Field::Performer),
    ("label", Field::Label),
    ("catalog", Field::Catalog),
];

/// All names that can stand in braces.
pub fn placeholders() -> impl Iterator<Item = &'static str> {
    FIELDS.iter().map(|(name, _)| *name)
}

enum Part {
    Text(String),
    Value(Field),
    Optional(Vec<Part>),
}

fn parse(scheme: &str) -> Result<Vec<Part>, SchemeError> {
    let mut parts = Vec::new();
    let mut rest = scheme;
    while let Some(at) = rest.find(['{', '[']) {
        parts.push(Part::Text(rest[..at].to_owned()));
        let inner = &rest[at + 1..];
        if rest[at..].starts_with('{') {
            let (name, after) = inner.split_once('}').ok_or(SchemeError::Unclosed)?;
            let field = FIELDS.iter().find(|(known, _)| *known == name);
            let (_, field) = field.ok_or_else(|| SchemeError::Unknown(name.to_owned()))?;
            parts.push(Part::Value(*field));
            rest = after;
        } else {
            match inner.split_once(']') {
                Some((inside, after)) if inside.contains('{') => {
                    parts.push(Part::Optional(parse(inside)?));
                    rest = after;
                }
                // Brackets around plain text are plain text.
                _ => {
                    parts.push(Part::Text("[".into()));
                    rest = inner;
                }
            }
        }
    }
    parts.push(Part::Text(rest.to_owned()));
    Ok(parts)
}

fn names_track(parts: &[Part]) -> bool {
    parts.iter().any(|part| match part {
        Part::Text(_) => false,
        Part::Value(field) => matches!(field, Field::Track | Field::Title),
        Part::Optional(parts) => names_track(parts),
    })
}

fn checked(scheme: &str) -> Result<Vec<Part>, SchemeError> {
    let parts = parse(scheme)?;
    if names_track(&parts) {
        Ok(parts)
    } else {
        Err(SchemeError::NoTrack)
    }
}

impl Naming {
    pub fn check(&self) -> Result<(), SchemeError> {
        checked(&self.scheme)?;
        checked(&self.various).map(drop)
    }

    /// The file of each track, relative to the output folder. `tracks` are all audio tracks of the
    /// disc, so that a name does not depend on the choice of tracks. `room`: how long the path may
    /// be, in UTF-16 units. An album nobody knows anything about gives `Track 01`.
    pub fn files(
        &self,
        album: &Album,
        tracks: &[u8],
        extension: &str,
        room: usize,
    ) -> Result<Vec<PathBuf>, SchemeError> {
        self.check()?;
        let scheme = if is_various(album, tracks) {
            &self.various
        } else {
            &self.scheme
        };
        let parts = checked(scheme)?;
        let plain = |track: u8| format!("Track {track:02}");
        let room = room.max(ROOM_FOR_FILE + 4 * SHORTEST_PART);
        let mut used: HashMap<String, u32> = HashMap::new();
        let mut taken = HashSet::new();
        let files = tracks.iter().map(|&track| {
            let mut path = if album.is_empty() {
                vec![plain(track)]
            } else {
                self.path(&parts, album, track)
            };
            let file = path.pop().filter(|name| !name.is_empty());
            let file = file.unwrap_or_else(|| plain(track));
            path.retain(|folder| !folder.is_empty());
            shorten(&mut path, room - ROOM_FOR_FILE);
            let folders: usize = path.iter().map(|folder| units(folder) + 1).sum();
            let rest = room.saturating_sub(folders + extension.len() + 1 + ROOM_FOR_NUMBER);
            let file = allowed(&cut(&file, rest.clamp(SHORTEST_PART, LONGEST_PART)));
            let folder: PathBuf = path.iter().map(|folder| allowed(folder)).collect();
            // Windows does not tell upper from lower case.
            let key = folder.join(&file).to_string_lossy().to_lowercase();
            loop {
                let count = used.entry(key.clone()).or_insert(0);
                *count += 1;
                let name = match *count {
                    1 => format!("{file}.{extension}"),
                    n => format!("{file} ({n}).{extension}"),
                };
                let path = folder.join(name);
                if taken.insert(path.to_string_lossy().to_lowercase()) {
                    return path;
                }
            }
        });
        Ok(files.collect())
    }

    /// For files that belong to the whole disc, without extension. `None`: the album has no title.
    pub fn disc_name(&self, album: &Album, room: usize) -> Option<String> {
        let most = room.clamp(SHORTEST_PART, LONGEST_PART);
        let name = cut(&self.tidy(&self.replaced(&album.title)), most);
        (!name.is_empty()).then(|| allowed(&name))
    }

    /// Folders and the file, each of them perhaps empty.
    fn path(&self, parts: &[Part], album: &Album, track: u8) -> Vec<String> {
        let mut path = vec![String::new()];
        self.fill(parts, album, track, &mut path);
        path.iter().map(|part| self.tidy(part)).collect()
    }

    fn fill(&self, parts: &[Part], album: &Album, track: u8, path: &mut Vec<String>) {
        for part in parts {
            match part {
                Part::Text(text) => {
                    for (n, piece) in text.split(['/', '\\']).enumerate() {
                        if n > 0 {
                            path.push(String::new());
                        }
                        path.last_mut().unwrap().push_str(&self.replaced(piece));
                    }
                }
                Part::Value(field) => {
                    let value = self.replaced(&value(*field, album, track));
                    path.last_mut().unwrap().push_str(&value);
                }
                Part::Optional(parts) => {
                    let unknown = |part: &Part| match part {
                        Part::Value(field) => value(*field, album, track).trim().is_empty(),
                        _ => false,
                    };
                    if !parts.iter().any(unknown) {
                        self.fill(parts, album, track, path);
                    }
                }
            }
        }
    }

    fn replaced(&self, text: &str) -> String {
        let mut done = String::new();
        for c in clean(text).chars() {
            if !FORBIDDEN.contains(&c) {
                done.push(c);
            } else if let Some(other) = self.replace.get(&c) {
                // The replacement may come from a file that somebody edited.
                done.extend(clean(other).chars().filter(|c| !FORBIDDEN.contains(c)));
            }
        }
        done
    }

    /// Without spaces that nobody sees and the end that Windows takes off.
    fn tidy(&self, name: &str) -> String {
        let words: Vec<_> = name.split_whitespace().collect();
        let name = trimmed(&words.join(" ")).to_owned();
        if self.underscores {
            name.replace(' ', "_")
        } else {
            name
        }
    }
}

fn trimmed(name: &str) -> &str {
    name.trim_end_matches(['.', ' ']).trim_start()
}

/// Windows counts so.
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn cut(name: &str, most: usize) -> String {
    if units(name) <= most {
        return name.to_owned();
    }
    let mut left = most;
    let fits = name.chars().take_while(|c| {
        let fits = c.len_utf16() <= left;
        left = left.saturating_sub(c.len_utf16());
        fits
    });
    let short: String = fits.collect();
    match trimmed(&short) {
        "" => "_".into(),
        short => short.into(),
    }
}

/// Takes from the longest folder first.
fn shorten(folders: &mut [String], room: usize) {
    for folder in folders.iter_mut() {
        *folder = cut(folder, LONGEST_PART);
    }
    while folders
        .iter()
        .map(|folder| units(folder) + 1)
        .sum::<usize>()
        > room
    {
        let longest = folders.iter_mut().max_by_key(|folder| units(folder));
        match longest {
            Some(folder) if units(folder) > SHORTEST_PART => {
                *folder = cut(folder, units(folder) - 1);
            }
            _ => break,
        }
    }
}

/// Some names mean devices to Windows, whatever follows their first dot.
fn allowed(name: &str) -> String {
    let (stem, rest) = name.split_at(name.find('.').unwrap_or(name.len()));
    let word = stem.trim_end().to_uppercase();
    let port = |word: &str| {
        let number = word.strip_prefix("COM").or(word.strip_prefix("LPT"));
        number.is_some_and(|n| {
            let mut digits = n.chars();
            let digit = digits.next();
            digits.next().is_none()
                && digit.is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c))
        })
    };
    let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&&*word);
    if device || port(&word) {
        format!("{stem}_{rest}")
    } else {
        name.to_owned()
    }
}

fn value(field: Field, album: &Album, track: u8) -> String {
    let text = match field {
        Field::Track => return format!("{track:02}"),
        Field::Title => album.track(track).map_or("", |track| &track.title),
        Field::Artist => album.artist_of(track),
        Field::Composer => album.composer_of(track),
        Field::AlbumArtist => &album.artist,
        Field::Album => &album.title,
        Field::Genre => &album.genre,
        Field::Performer => &album.performer,
        Field::Label => &album.label,
        Field::Catalog => &album.catalog_number,
        Field::Year => {
            let year = album.date.get(..4).unwrap_or_default();
            let digits = year.bytes().all(|b| b.is_ascii_digit());
            return if digits { year.into() } else { String::new() };
        }
        // Nobody needs the number of an only disc.
        Field::Disc | Field::Discs if album.media == Some(1) => "",
        Field::Disc => return album.medium.map_or_else(String::new, |n| n.to_string()),
        Field::Discs => return album.media.map_or_else(String::new, |n| n.to_string()),
    };
    text.to_owned()
}

/// A guest on a few tracks does not make a sampler.
fn is_various(album: &Album, tracks: &[u8]) -> bool {
    let mut count: HashMap<String, usize> = HashMap::new();
    for &track in tracks {
        *count
            .entry(album.artist_of(track).to_lowercase())
            .or_default() += 1;
    }
    count.len() > 1 && count.values().all(|n| 2 * n <= tracks.len())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::AlbumTrack;

    const ROOM: usize = 240;

    fn album(artist: &str, title: &str, tracks: &[(&str, &str)]) -> Album {
        let tracks = tracks.iter().zip(1..).map(|((artist, title), number)| {
            let (artist, title) = ((*artist).into(), (*title).into());
            AlbumTrack {
                number,
                title,
                artist,
                ..AlbumTrack::default()
            }
        });
        Album {
            artist: artist.into(),
            title: title.into(),
            tracks: tracks.collect(),
            ..Album::default()
        }
    }

    fn named(naming: &Naming, album: &Album, room: usize) -> Vec<String> {
        let tracks: Vec<u8> = (1..=album.tracks.len() as u8).collect();
        let files = naming.files(album, &tracks, "flac", room).unwrap();
        let text = |path: PathBuf| path.to_string_lossy().replace('\\', "/");
        files.into_iter().map(text).collect()
    }

    fn by(scheme: &str, album: &Album) -> Vec<String> {
        let naming = Naming {
            scheme: scheme.into(),
            ..Naming::default()
        };
        named(&naming, album, ROOM)
    }

    #[test]
    fn titles_that_windows_refuses_give_valid_names() {
        let disc = album(
            "CON",
            "AC/DC: Live?",
            &[("", "nul"), ("", "a<b>\"c\"|*...")],
        );
        let usual = named(&Naming::default(), &disc, ROOM);
        assert_eq!(usual[0], "CON_/AC-DC - Live/01 nul.flac");
        assert_eq!(usual[1], "CON_/AC-DC - Live/02 a(b)'c'-.flac");
        assert_eq!(by("{title}", &disc)[0], "nul_.flac");
        for (name, valid) in [
            ("con", "con_"),
            ("COM1.x", "COM1_.x"),
            ("lpt³", "lpt³_"),
            ("COM10", "COM10"),
            ("Conny", "Conny"),
            ("AUX .b", "AUX _.b"),
        ] {
            assert_eq!(allowed(name), valid);
        }
    }

    #[test]
    fn a_sampler_is_recognised() {
        let sampler = album(
            "Various",
            "Mix",
            &[("Ann", "A"), ("Ben", ""), ("Cleo", "C")],
        );
        assert_eq!(
            named(&Naming::default(), &sampler, ROOM),
            [
                "Various/Mix/01 Ann - A.flac",
                "Various/Mix/02 Ben.flac",
                "Various/Mix/03 Cleo - C.flac"
            ]
        );
        let guest = album(
            "Ann",
            "Solo",
            &[("", "A"), ("Ann feat. Ben", "B"), ("", "C")],
        );
        assert_eq!(
            named(&Naming::default(), &guest, ROOM)[1],
            "Ann/Solo/02 B.flac"
        );
    }

    #[test]
    fn what_is_unknown_leaves_no_gap() {
        let mut disc = album("", "Tones", &[("", "One"), ("", "")]);
        let usual = Naming::default();
        assert_eq!(
            named(&usual, &disc, ROOM),
            ["Tones/01 One.flac", "Tones/02.flac"]
        );
        (disc.medium, disc.media) = (Some(1), Some(1));
        assert_eq!(named(&usual, &disc, ROOM)[0], "Tones/01 One.flac");
        (disc.medium, disc.media) = (Some(2), Some(3));
        assert_eq!(named(&usual, &disc, ROOM)[0], "Tones/CD 2/01 One.flac");
        assert_eq!(
            by("{album}[ ({year})] [FLAC]/{title}", &disc),
            ["Tones [FLAC]/One.flac", "Tones [FLAC]/Track 02.flac"]
        );
        disc.date = "2004-05".into();
        assert_eq!(
            by("{album}[ ({year})]\\{track}", &disc)[0],
            "Tones (2004)/01.flac"
        );
        let nothing = album("", "", &[("", ""), ("", "")]);
        assert_eq!(
            named(&usual, &nothing, ROOM),
            ["Track 01.flac", "Track 02.flac"]
        );
        assert_eq!(usual.disc_name(&nothing, ROOM), None);
        assert_eq!(usual.disc_name(&disc, ROOM).unwrap(), "Tones");
    }

    #[test]
    fn equal_titles_stay_apart() {
        let disc = album("", "", &[("", "Skit"), ("", "SKIT"), ("", "Skit (2)")]);
        assert_eq!(
            by("{title}", &disc),
            ["Skit.flac", "SKIT (2).flac", "Skit (2) (2).flac"]
        );
    }

    #[test]
    fn characters_can_be_replaced_as_wanted() {
        let disc = album("A B", "x", &[("", "9:30?")]);
        let mut naming = Naming {
            underscores: true,
            ..Naming::default()
        };
        naming.replace.insert(':', ".".into());
        // What is forbidden stays so, whatever the settings say.
        naming.replace.insert('?', "/..\\?!".into());
        assert_eq!(named(&naming, &disc, ROOM), ["A_B/x/01_9.30..!.flac"]);
        naming.replace.clear();
        assert_eq!(named(&naming, &disc, ROOM), ["A_B/x/01_930.flac"]);
    }

    #[test]
    fn mistakes_in_a_scheme_are_named() {
        for (scheme, error) in [
            ("{album}", SchemeError::NoTrack),
            ("", SchemeError::NoTrack),
            ("{title", SchemeError::Unclosed),
            ("[{nr}]{title}", SchemeError::Unknown("nr".into())),
        ] {
            let naming = Naming {
                various: scheme.into(),
                ..Naming::default()
            };
            // Also if this disc is no sampler.
            assert_eq!(naming.check(), Err(error.clone()));
            let files = naming.files(&Album::default(), &[1], "flac", ROOM);
            assert_eq!(files, Err(error));
        }
        for name in placeholders() {
            assert!(parse(&format!("{{{name}}}")).is_ok());
        }
    }

    #[test]
    fn long_names_are_cut_and_the_folder_stays_the_same() {
        let long = "ä".repeat(300);
        let disc = album(&long, &long, &[("", "short"), ("", &long)]);
        let files = named(&Naming::default(), &disc, 150);
        let folder = |path: &str| path.rsplit_once('/').unwrap().0.to_owned();
        assert_eq!(folder(&files[0]), folder(&files[1]));
        assert!(files[0].ends_with("/01 short.flac"));
        assert!(units(&files[1]) <= 150, "{}", units(&files[1]));
    }

    proptest! {
        #[test]
        fn no_text_escapes_or_breaks_the_rules(
            scheme in "[a-zA-Z /\\\\.:*{}\\[\\]]{0,12}",
            artist in "\\PC{0,40}",
            title in "[ .CONcon/\\\\:12\u{1F600}?ä]{0,20}",
            room in 0usize..400,
        ) {
            let disc = album(&artist, &title, &[(&artist, &title), ("", &title), (&title, "x")]);
            let scheme = format!("{scheme}{{album}}/{{title}}");
            let naming = Naming { scheme: scheme.clone(), various: scheme, ..Naming::default() };
            if let Ok(files) = naming.files(&disc, &[1, 2, 3], "flac", room) {
                let mut seen = HashSet::new();
                for path in files {
                    prop_assert!(seen.insert(path.to_string_lossy().to_lowercase()));
                    prop_assert!(units(&path.to_string_lossy()) <= room.max(96));
                    for part in path.components() {
                        let std::path::Component::Normal(part) = part else {
                            panic!("{path:?}");
                        };
                        let part = part.to_str().unwrap();
                        prop_assert!(!part.contains(FORBIDDEN) && !part.ends_with(['.', ' ']));
                        prop_assert_eq!(&allowed(part), part);
                        prop_assert!(!part.starts_with(' '));
                    }
                }
            }
        }
    }
}
