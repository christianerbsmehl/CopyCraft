//! The read offset of a drive, from discs that a database knows (docs/kernel-spec.md, 4.3).

use std::collections::{BTreeMap, BTreeSet};

/// So many different discs have to agree: pressings differ, drives do not.
const DISCS: usize = 3;

/// What one disc says about the offset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscEvidence {
    /// Identifies the disc, such as its MusicBrainz id. The same disc twice counts once.
    pub disc: String,
    /// Offsets that fit an entry, best supported first.
    pub offsets: Vec<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffsetFinding {
    Unknown,
    /// Fits the discs so far. Another pressing could be the reason.
    Provisional(i32),
    Determined(i32),
}

pub fn judge_offset(evidence: &[DiscEvidence]) -> OffsetFinding {
    // For each offset the discs that support it, and how good the best place in their lists is.
    let mut support: BTreeMap<i32, (BTreeSet<&str>, usize)> = BTreeMap::new();
    for disc in evidence {
        for (place, &offset) in disc.offsets.iter().enumerate() {
            let entry = support
                .entry(offset)
                .or_insert((BTreeSet::new(), usize::MAX));
            entry.0.insert(&disc.disc);
            entry.1 = entry.1.min(place);
        }
    }
    let most = support.values().map(|(discs, _)| discs.len()).max();
    let Some(most) = most else {
        return OffsetFinding::Unknown;
    };
    let mut best = support.iter().filter(|(_, (discs, _))| discs.len() == most);
    let (first, second) = (best.next(), best.next());
    match (first, second) {
        (Some((&offset, _)), None) if most >= DISCS => OffsetFinding::Determined(offset),
        (Some((&offset, _)), None) => OffsetFinding::Provisional(offset),
        // Several offsets fit equally many discs: the best known pressing is the likeliest.
        _ => {
            let tied = support.iter().filter(|(_, (discs, _))| discs.len() == most);
            let likeliest = tied.min_by_key(|(offset, (_, place))| (*place, offset.abs()));
            likeliest.map_or(OffsetFinding::Unknown, |(&offset, _)| {
                OffsetFinding::Provisional(offset)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_discs_determine_what_one_suggests() {
        let disc = |name: &str, offsets: &[i32]| DiscEvidence {
            disc: name.to_owned(),
            offsets: offsets.to_vec(),
        };
        let mut evidence = Vec::new();
        assert_eq!(judge_offset(&evidence), OffsetFinding::Unknown);
        // The best known entry is another pressing.
        evidence.push(disc("a", &[694, 30]));
        assert_eq!(judge_offset(&evidence), OffsetFinding::Provisional(694));
        evidence.push(disc("b", &[30]));
        evidence.push(disc("b", &[30]));
        assert_eq!(judge_offset(&evidence), OffsetFinding::Provisional(30));
        evidence.push(disc("c", &[-100, 30]));
        assert_eq!(judge_offset(&evidence), OffsetFinding::Determined(30));
        // Two offsets for three discs decide nothing.
        let same = ["a", "b", "c"].map(|name| disc(name, &[6, 30]));
        assert_eq!(judge_offset(&same), OffsetFinding::Provisional(6));
    }
}
