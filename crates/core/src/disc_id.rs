use sha1::{Digest, Sha1};

use crate::{Lba, Toc, TrackKind};

/// Frames before LBA 0. Both identifiers count from the start of the disc time.
const PAUSE: i32 = 150;

/// MusicBrainz disc ID as documented at <https://musicbrainz.org/doc/Disc_ID_Calculation>.
/// Data tracks after the audio do not count, the lead-out is that of the audio session.
pub fn musicbrainz_id(toc: &Toc) -> Option<String> {
    let last = toc
        .tracks()
        .iter()
        .rposition(|track| track.kind == TrackKind::Audio)?;
    let tracks = &toc.tracks()[..=last];
    let lead_out = toc.track_range(tracks[last].number)?.end;

    let mut text = format!("{:02X}{:02X}", tracks[0].number, tracks[last].number);
    let mut offsets = [0i32; 100];
    offsets[0] = lead_out.0 + PAUSE;
    for track in tracks {
        offsets[usize::from(track.number)] = track.start.0 + PAUSE;
    }
    for offset in offsets {
        text.push_str(&format!("{offset:08X}"));
    }
    Some(url_safe_base64(&Sha1::digest(text.as_bytes())))
}

/// The classic 32-bit identifier of CDDB and freedb. AccurateRip uses it as well.
pub fn cddb_id(toc: &Toc) -> u32 {
    let seconds = |lba: Lba| ((lba.0 + PAUSE) / 75) as u32;
    let digits: u32 = toc
        .tracks()
        .iter()
        .map(|track| {
            seconds(track.start)
                .to_string()
                .bytes()
                .map(|digit| u32::from(digit - b'0'))
                .sum::<u32>()
        })
        .sum();
    let first = toc.tracks().first().map_or(0, |t| seconds(t.start));
    let end = toc.sessions().last().map_or(0, |s| seconds(s.lead_out));
    ((digits % 255) << 24) | ((end - first) << 8) | toc.tracks().len() as u32
}

/// Base64 with the three characters MusicBrainz replaces: `+`, `/` and `=`.
fn url_safe_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let mut group = [0u8; 4];
        group[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(group);
        for position in 0..4 {
            if position <= chunk.len() {
                let index = (bits >> (18 - 6 * position)) & 63;
                text.push(char::from(ALPHABET[index as usize]));
            } else {
                text.push('-');
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TocTrack;

    /// `offsets` as published, counted from the start of the disc time.
    fn toc(offsets: &[i32], lead_out: i32) -> Toc {
        let tracks = offsets
            .iter()
            .zip(1..)
            .map(|(offset, number)| TocTrack {
                number,
                session: 1,
                start: Lba(offset - PAUSE),
                kind: TrackKind::Audio,
                pre_emphasis: false,
                copy_permitted: false,
            })
            .collect();
        Toc::from_single_lead_out(tracks, Lba(lead_out - PAUSE)).unwrap()
    }

    #[test]
    fn matches_the_published_musicbrainz_example() {
        let toc = toc(&[150, 15363, 32314, 46592, 63414, 80489], 95462);
        assert_eq!(
            musicbrainz_id(&toc).unwrap(),
            "49HHV7Eb8UKF3aQiNmu1GR8vKTY-"
        );
    }

    #[test]
    fn matches_a_second_published_disc() {
        // Test disc of the libdiscid documentation, with both identifiers.
        let toc = toc(
            &[
                150, 9700, 25887, 39297, 53795, 63735, 77517, 94877, 107270, 123552, 135522,
                148422, 161197, 174790, 192022, 205545, 218010, 228700, 239590, 255470, 266932,
                288750,
            ],
            303602,
        );
        assert_eq!(
            musicbrainz_id(&toc).unwrap(),
            "xUp1F2NkfP8s8jaeFn_Av3jNEI4-"
        );
        assert_eq!(format!("{:08x}", cddb_id(&toc)), "370fce16");
    }

    #[test]
    fn a_trailing_data_track_does_not_change_the_musicbrainz_id() {
        let plain = toc(&[150, 20_000], 40_000);
        let mut tracks = plain.tracks().to_vec();
        tracks.push(TocTrack {
            number: 3,
            session: 1,
            start: Lba(40_000 - PAUSE + 11_400),
            kind: TrackKind::Data,
            pre_emphasis: false,
            copy_permitted: false,
        });
        let enhanced = Toc::from_single_lead_out(tracks, Lba(90_000)).unwrap();
        assert_eq!(musicbrainz_id(&enhanced), musicbrainz_id(&plain));
    }
}
