use std::collections::BTreeMap;

/// A track that fits at more places is silent or repeats itself. It proves no shift.
const MOST_PLACES: usize = 64;

/// Where and how well one entry of a database fits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fit {
    pub shift: i64,
    /// Indexes of the tracks that match there.
    pub tracks: Vec<usize>,
}

/// Picks the shift at which an entry fits best. `whole` are shifts at which the checksum of the
/// whole disc matches. With thousands of places to try, a single track may match by accident, so
/// a shift other than 0 needs two tracks, all tracks or the whole disc.
pub(crate) fn best_fit(
    hits: &BTreeMap<i64, Vec<usize>>,
    whole: &[i64],
    tracks: usize,
) -> Option<Fit> {
    let mut places = vec![0; tracks];
    for &track in hits.values().flatten() {
        places[track] += 1;
    }
    let shifts = hits.keys().chain(whole);
    let rated = shifts.filter_map(|&shift| {
        let matching = hits.get(&shift).map_or(&[][..], Vec::as_slice);
        let proof = matching.iter().filter(|&&t| places[t] <= MOST_PLACES);
        let proof = proof.count();
        let is_whole = whole.contains(&shift);
        let holds = is_whole || shift == 0 || proof >= 2 || (tracks == 1 && proof == 1);
        let rating = (is_whole, proof, matching.len(), -shift.abs());
        holds.then_some((rating, shift, is_whole))
    });
    let (_, shift, is_whole) = rated.max()?;
    let tracks = if is_whole {
        (0..tracks).collect()
    } else {
        hits[&shift].clone()
    };
    Some(Fit { shift, tracks })
}

/// Name for the log.
pub(crate) fn source_name(database: &str, shift: i64) -> String {
    match shift {
        0 => database.to_owned(),
        _ => format!("{database}, shifted by {shift} samples"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shift_needs_more_than_one_accident() {
        let fit = |hits: &[(i64, &[usize])], whole: &[i64], tracks| {
            let hits = hits.iter().map(|(s, t)| (*s, t.to_vec())).collect();
            best_fit(&hits, whole, tracks).map(|fit| (fit.shift, fit.tracks))
        };
        assert_eq!(fit(&[(30, &[1])], &[], 3), None);
        assert_eq!(fit(&[(0, &[1])], &[], 3), Some((0, vec![1])));
        assert_eq!(fit(&[(30, &[0])], &[], 1), Some((30, vec![0])));
        let two = fit(&[(0, &[2]), (30, &[0, 1])], &[], 3);
        assert_eq!(two, Some((30, vec![0, 1])));
        assert_eq!(fit(&[], &[-6], 3), Some((-6, vec![0, 1, 2])));
        // Track 0 is silent and fits everywhere.
        let silent: Vec<(i64, Vec<usize>)> = (-100..=100).map(|s| (s, vec![0])).collect();
        let mut hits: BTreeMap<_, _> = silent.into_iter().collect();
        hits.insert(50, vec![0, 1]);
        assert_eq!(best_fit(&hits, &[], 3).unwrap().shift, 0);
        hits.insert(50, vec![0, 1, 2]);
        assert_eq!(best_fit(&hits, &[], 3).unwrap().shift, 50);
    }
}
