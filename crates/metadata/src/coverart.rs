//! Front covers of the Cover Art Archive, <https://musicbrainz.org/doc/Cover_Art_Archive/API>.

pub const HOST: &str = "coverartarchive.org";
/// The pictures themselves are in the Internet Archive.
pub const PICTURE_HOST: &str = "archive.org";

/// The picture somebody chose as front of this edition, at most 1200 pixels wide. `None`: that is
/// no ID of MusicBrainz.
pub fn front(release: &str) -> Option<String> {
    let lengths = release.split('-').map(str::len);
    let digits = release.chars().all(|c| c == '-' || c.is_ascii_hexdigit());
    (digits && lengths.eq([8, 4, 4, 4, 12]))
        .then(|| format!("https://{HOST}/release/{release}/front-1200"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_ids_get_into_the_address() {
        let id = "01234567-89ab-cdef-0123-456789abcdef";
        let url = format!("https://coverartarchive.org/release/{id}/front-1200");
        assert_eq!(front(id), Some(url));
        for other in ["", "a", "../../x", "0123456789abcdef0123456789abcdef"] {
            assert_eq!(front(other), None);
        }
        assert_eq!(front(&id.replace('a', "/")), None);
        assert_eq!(front(&id.replace('a', "ä")), None);
    }
}
