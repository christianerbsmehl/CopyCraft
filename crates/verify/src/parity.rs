//! Corrects audio with the parity data of CTDB (docs/kernel-spec.md, 8.2).
//!
//! The audio is cut into rows of ten sectors. Each column of 16-bit words is a Reed-Solomon code
//! over GF(2^16). What the database keeps are its syndromes, so what they differ from those of the
//! audio that was read depends on the errors alone.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
    thread,
};

/// Words in a sector.
const SECTOR: usize = 1176;
/// Words in a row: ten sectors.
pub(crate) const COLUMNS: usize = 11_760;
const POLYNOMIAL: u32 = 0x1100B;
const ORDER: usize = 65_535;
/// Rows that are worked on together.
const BATCH: usize = 128;
/// How far errors say something about each other. A disc scatters its data in a fixed pattern, so
/// damage repeats at certain distances.
const NEAR: usize = 400;
/// Guesses for one number of rows: for one column, and for all of them together. More take too long.
const GUESSES: usize = 20_000;
const ALL_GUESSES: usize = 400_000;
/// With more open columns too few guesses are left for each.
const MOST_OPEN: usize = 1000;
/// How often solved columns may help the others.
const ROUNDS: usize = 4;
/// Guesses stop where a wrong one would pass with a higher probability than this.
const MOST_LUCK: f64 = 1e-3;

struct Field {
    log: Vec<u16>,
    /// Twice as long as needed, which saves a division.
    exp: Vec<u16>,
}

fn field() -> &'static Field {
    static FIELD: OnceLock<Field> = OnceLock::new();
    FIELD.get_or_init(|| {
        let (mut log, mut exp) = (vec![0; ORDER + 1], vec![0; 2 * ORDER]);
        let mut value = 1u32;
        for n in 0..ORDER {
            exp[n] = value as u16;
            exp[n + ORDER] = value as u16;
            log[value as usize] = n as u16;
            value <<= 1;
            if value > ORDER as u32 {
                value ^= POLYNOMIAL;
            }
        }
        Field { log, exp }
    })
}

impl Field {
    fn mul(&self, a: u16, b: u16) -> u16 {
        if a == 0 || b == 0 {
            return 0;
        }
        self.exp[self.log[a as usize] as usize + self.log[b as usize] as usize]
    }

    fn div(&self, a: u16, b: u16) -> u16 {
        if a == 0 {
            return 0;
        }
        self.exp[self.log[a as usize] as usize + ORDER - self.log[b as usize] as usize]
    }

    /// 2 to the power of `n`, which may be negative.
    fn power(&self, n: i64) -> u16 {
        self.exp[n.rem_euclid(ORDER as i64) as usize]
    }

    /// Value of a polynomial, lowest coefficient first.
    fn value(&self, polynomial: &[u16], x: u16) -> u16 {
        let terms = polynomial.iter().rev();
        terms.fold(0, |sum, &c| self.mul(sum, x) ^ c)
    }

    /// Product of two polynomials without the terms from `length` on.
    fn product(&self, a: &[u16], b: &[u16], length: usize) -> Vec<u16> {
        let mut product = vec![0; length.min(a.len() + b.len() - 1)];
        for (i, &x) in a.iter().enumerate() {
            for (j, &y) in b.iter().enumerate() {
                if let Some(sum) = product.get_mut(i + j) {
                    *sum ^= self.mul(x, y);
                }
            }
        }
        product
    }
}

/// Words by power, then by column, as the database keeps them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Syndromes {
    pub powers: usize,
    pub words: Vec<u16>,
}

impl Syndromes {
    /// `None` if the data are not of the expected size.
    pub fn parse(bytes: &[u8], powers: usize) -> Option<Self> {
        let words = bytes.as_chunks().0.iter();
        let words: Vec<u16> = words.map(|word| u16::from_le_bytes(*word)).collect();
        let fits = bytes.len() == powers * COLUMNS * 2 && powers > 0;
        fits.then_some(Self { powers, words })
    }

    /// `fill` puts one row after the other into the buffer it gets.
    pub fn of(powers: usize, rows: usize, mut fill: impl FnMut(&mut [u16])) -> Self {
        let mut words = vec![0u16; powers * COLUMNS];
        let field = field();
        // Multiplication with 2^power, for the low and the high byte of a word.
        let tables: Vec<[[u16; 256]; 2]> = (0..powers)
            .map(|power| {
                let factor = field.power(power as i64);
                let table =
                    |shift: u32| std::array::from_fn(|n| field.mul((n as u16) << shift, factor));
                [table(0), table(8)]
            })
            .collect();
        let threads = thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 8));
        let share = powers.div_ceil(threads);
        let mut batch = vec![0u16; BATCH * COLUMNS];
        let mut left = rows;
        while left > 0 {
            let now = left.min(BATCH);
            left -= now;
            let batch = &mut batch[..now * COLUMNS];
            batch.chunks_mut(COLUMNS).for_each(&mut fill);
            let batch = &*batch;
            thread::scope(|scope| {
                let sums = words.chunks_mut(share * COLUMNS);
                for (sums, tables) in sums.zip(tables.chunks(share)) {
                    scope.spawn(move || {
                        for row in batch.chunks(COLUMNS) {
                            for (sums, [low, high]) in sums.chunks_mut(COLUMNS).zip(tables) {
                                for (sum, word) in sums.iter_mut().zip(row) {
                                    let [l, h] = sum.to_le_bytes();
                                    *sum = low[l as usize] ^ high[h as usize] ^ word;
                                }
                            }
                        }
                    });
                }
            });
        }
        Self { powers, words }
    }

    fn column(&self, column: usize) -> Vec<u16> {
        let words = self.words.iter().skip(column).step_by(COLUMNS);
        words.copied().collect()
    }
}

/// Errors of one column: what to add (XOR) in which row.
type Errors = Vec<(usize, u16)>;

/// Finds the errors behind the difference of the syndromes. `known` are rows that may be wrong. Each
/// uses up one syndrome, every other error two. With `only`, errors elsewhere are no solution.
/// `None` if there is none.
fn decode(
    difference: &[u16],
    rows: usize,
    known: &[usize],
    only: Option<&[usize]>,
) -> Option<Errors> {
    if difference.iter().all(|&d| d == 0) {
        return Some(Vec::new());
    }
    let field = field();
    let powers = difference.len();
    if known.len() > powers {
        return None;
    }
    let place = |row: usize| field.power((rows - 1 - row) as i64);
    let mut located = vec![1];
    for &row in known {
        located = field.product(&located, &[1, place(row)], powers + 1);
    }
    let rest = field.product(difference, &located, powers);
    let free = locator(&rest[known.len()..]);
    let unknown = free.len() - 1;
    if 2 * unknown + known.len() > powers {
        return None;
    }

    let mut wrong = known.to_vec();
    if let Some(only) = only {
        let inverse = |row: usize| field.power(-((rows - 1 - row) as i64));
        let roots = only.iter().filter(|row| !known.contains(row));
        wrong.extend(roots.filter(|&&row| field.value(&free, inverse(row)) == 0));
        if wrong.len() != known.len() + unknown {
            return None;
        }
    } else if unknown > 0 {
        // Try all rows. Each term only needs a constant factor from one row to the next.
        let mut found = 0;
        let mut terms: Vec<(usize, usize)> = Vec::new();
        for (degree, &c) in free.iter().enumerate().filter(|(_, c)| **c != 0) {
            let first = (rows - 1) * degree % ORDER;
            terms.push((
                (field.log[c as usize] as usize + ORDER - first) % ORDER,
                degree,
            ));
        }
        for row in 0..rows {
            let mut sum = 0;
            for (log, step) in &mut terms {
                sum ^= field.exp[*log];
                *log += *step;
                if *log >= ORDER {
                    *log -= ORDER;
                }
            }
            if sum == 0 {
                if known.contains(&row) {
                    return None;
                }
                wrong.push(row);
                found += 1;
            }
        }
        if found != unknown {
            return None;
        }
    }

    let located = field.product(&located, &free, powers + 1);
    let values = field.product(difference, &located, powers);
    // In this field only the odd terms survive the derivative.
    let mut slope: Vec<u16> = located[1..].to_vec();
    slope.iter_mut().skip(1).step_by(2).for_each(|c| *c = 0);
    let mut errors = Errors::new();
    for row in wrong {
        let inverse = field.power(-((rows - 1 - row) as i64));
        let slope = field.value(&slope, inverse);
        if slope == 0 {
            return None;
        }
        let value = field.mul(place(row), field.div(field.value(&values, inverse), slope));
        if value != 0 {
            errors.push((row, value));
        }
    }
    // Whatever was guessed: the errors must explain all syndromes.
    let explained = (0..powers).all(|power| {
        let sum = errors.iter().fold(0, |sum, &(row, value)| {
            sum ^ field.mul(value, field.power(((rows - 1 - row) * power) as i64))
        });
        sum == difference[power]
    });
    explained.then_some(errors)
}

/// The shortest recurrence behind the syndromes (Berlekamp and Massey), lowest coefficient first.
fn locator(syndromes: &[u16]) -> Vec<u16> {
    let field = field();
    let (mut now, mut before) = (vec![1u16], vec![1u16]);
    let (mut length, mut gap, mut last) = (0, 1, 1u16);
    for n in 0..syndromes.len() {
        let mut off = syndromes[n];
        for i in 1..=length.min(now.len() - 1) {
            off ^= field.mul(now[i], syndromes[n - i]);
        }
        if off == 0 {
            gap += 1;
            continue;
        }
        let factor = field.div(off, last);
        let mut next = now.clone();
        next.resize(now.len().max(before.len() + gap), 0);
        for (i, &c) in before.iter().enumerate() {
            next[i + gap] ^= field.mul(factor, c);
        }
        if 2 * length <= n {
            length = n + 1 - length;
            before = now;
            last = off;
            gap = 1;
        } else {
            gap += 1;
        }
        now = next;
    }
    now.resize(length + 1, 0);
    now
}

/// Words to change (XOR), by their place: row times [`COLUMNS`] plus column. Columns with too many
/// errors are left out.
///
/// Columns with more errors than can be found without help are solved by guessing where the errors
/// are: in sectors that already turned out to be wrong, and in `doubtful` ones. The audio of the
/// first row begins with word `start` of the disc.
///
/// The result is no proof. Whoever applies it has to compare a checksum.
pub(crate) fn correct(
    expected: &Syndromes,
    read: &Syndromes,
    rows: usize,
    start: usize,
    doubtful: &BTreeSet<usize>,
) -> BTreeMap<usize, u16> {
    let powers = expected.powers;
    let difference = Syndromes {
        powers,
        words: (expected.words.iter().zip(&read.words))
            .map(|(a, b)| a ^ b)
            .collect(),
    };
    let mut columns = each_column((0..COLUMNS).collect(), |column| {
        decode(&difference.column(column), rows, &[], None)
    });
    // Each solved column says more about the others.
    for _ in 0..ROUNDS {
        let open: Vec<usize> = (0..COLUMNS).filter(|&c| columns[&c].is_none()).collect();
        if open.is_empty() {
            break;
        }
        let errors = places(&columns);
        let pattern = pattern(&errors);
        let mut suspects = doubtful.clone();
        suspects.extend(errors.keys().map(|word| (start + word) / SECTOR));
        let guesses = match open.len() {
            0..=MOST_OPEN => GUESSES.min(ALL_GUESSES / open.len()),
            // Then all suspicious rows must be few enough to take them as wrong together. A row has
            // ten sectors, and some of the eleven it may touch hold words of the same column.
            _ if suspects.len() <= 11 * powers => 0,
            _ => break,
        };
        let mut solved = each_column(open, |column| {
            let suspect = |word: usize| suspects.contains(&((start + word) / SECTOR));
            let likely = likely_rows(column, &errors, &pattern, rows, &suspect);
            guided(&difference.column(column), rows, &likely, guesses)
        });
        solved.retain(|_, errors| errors.is_some());
        if solved.is_empty() {
            break;
        }
        columns.extend(solved);
    }
    places(&columns)
}

/// Runs a job for each column on all processors.
fn each_column<T: Send>(
    columns: Vec<usize>,
    job: impl Fn(usize) -> T + Sync,
) -> BTreeMap<usize, T> {
    let threads = thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 8));
    let share = columns.len().div_ceil(threads).max(1);
    thread::scope(|scope| {
        let parts: Vec<_> = columns
            .chunks(share)
            .map(|part| scope.spawn(|| part.iter().map(|&c| (c, job(c))).collect::<Vec<_>>()))
            .collect();
        let done = parts.into_iter();
        done.flat_map(|part| part.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    })
}

fn places(columns: &BTreeMap<usize, Option<Errors>>) -> BTreeMap<usize, u16> {
    let known = columns.iter().filter_map(|(c, e)| Some((c, e.as_ref()?)));
    known
        .flat_map(|(column, errors)| errors.iter().map(move |(r, v)| (r * COLUMNS + column, *v)))
        .collect()
}

/// How often an error has another one at each distance.
fn pattern(errors: &BTreeMap<usize, u16>) -> Vec<f64> {
    let mut pairs = vec![0u32; NEAR + 1];
    let words: Vec<usize> = errors.keys().copied().collect();
    for (n, word) in words.iter().enumerate() {
        let near = words[n + 1..].iter().take_while(|at| *at - word <= NEAR);
        near.for_each(|at| pairs[at - word] += 1);
    }
    let share = |pairs: u32| (f64::from(pairs) + 0.5) / (words.len() as f64 + 1.0);
    pairs.into_iter().map(share).collect()
}

/// The suspicious rows of a column, those first that are most probably wrong.
fn likely_rows(
    column: usize,
    errors: &BTreeMap<usize, u16>,
    pattern: &[f64],
    rows: usize,
    suspect: &dyn Fn(usize) -> bool,
) -> Vec<usize> {
    let places = (0..rows).map(|row| (row, row * COLUMNS + column));
    let places: Vec<_> = places.filter(|&(_, word)| suspect(word)).collect();
    // What any suspicious word has at any distance, as if errors were spread evenly.
    let usual = errors.len() as f64 / (places.len().max(1) * COLUMNS) as f64;
    let usual = usual.clamp(1e-6, 0.5);
    let mut rated: Vec<(f64, usize)> = Vec::new();
    for (row, word) in places {
        let near = errors.range(word.saturating_sub(NEAR)..=word + NEAR);
        let weight = near.map(|(at, _)| {
            let share = pattern[at.abs_diff(word)].min(0.99);
            (share / usual).ln() - ((1.0 - share) / (1.0 - usual)).ln()
        });
        rated.push((weight.sum(), row));
    }
    rated.sort_by(|a, b| b.0.total_cmp(&a.0));
    rated.into_iter().map(|(_, row)| row).collect()
}

/// Takes likely rows as wrong until the syndromes tell the rest. `likely` are all suspicious
/// rows. Tries at most `guesses` combinations for each number of rows.
fn guided(difference: &[u16], rows: usize, likely: &[usize], guesses: usize) -> Option<Errors> {
    // Few enough to take all of them as wrong, and errors elsewhere can still be found.
    if likely.len() <= difference.len() {
        let all = decode(difference, rows, likely, None);
        if all.is_some() {
            return all;
        }
    }
    if guesses == 0 {
        return None;
    }
    for count in (2..difference.len()).step_by(2) {
        // A wrong guess has some solution. It passes only if all errors that were not guessed happen
        // to lie in suspicious rows.
        let others = (difference.len() - count) / 2;
        let one = |n: usize| likely.len() as f64 / (ORDER * n) as f64;
        if guesses as f64 * (1..=others).map(one).product::<f64>() > MOST_LUCK {
            break;
        }
        // As many of the most likely rows as there is time to combine.
        let mut among = count;
        let mut ways = 1;
        while among < likely.len() && ways * (among + 1) / (among + 1 - count) <= guesses {
            among += 1;
            ways = ways * among / (among - count);
        }
        if among > likely.len() {
            return None;
        }
        let mut chosen: Vec<usize> = (0..count).collect();
        loop {
            let known: Vec<usize> = chosen.iter().map(|&n| likely[n]).collect();
            if let Some(errors) = decode(difference, rows, &known, Some(likely)) {
                return Some(errors);
            }
            // The next combination.
            let Some(at) = (0..count).rfind(|&n| chosen[n] < among - count + n) else {
                break;
            };
            chosen[at] += 1;
            for n in at + 1..count {
                chosen[n] = chosen[n - 1] + 1;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use copycraft_core::SplitMix64;

    use super::*;

    const ROWS: usize = 400;

    /// The plain way, without tables.
    fn times(mut a: u32, mut b: u32) -> u32 {
        let mut product = 0;
        while b > 0 {
            product ^= a * (b & 1);
            a <<= 1;
            a ^= (a >> 16) * POLYNOMIAL;
            b >>= 1;
        }
        product
    }

    fn difference(errors: &[(usize, u16)], powers: usize) -> Vec<u16> {
        let one = |power: usize| {
            let factor = (0..power).fold(1, |value, _| times(value, 2));
            let mut sum = 0;
            for row in 0..ROWS {
                let error = errors.iter().find(|(at, _)| *at == row);
                sum = times(sum, factor) ^ error.map_or(0, |(_, value)| u32::from(*value));
            }
            sum as u16
        };
        (0..powers).map(one).collect()
    }

    /// Errors in different rows, in ascending order.
    fn errors(rng: &mut SplitMix64, count: usize) -> Errors {
        let mut errors = BTreeMap::new();
        while errors.len() < count {
            errors.insert(
                rng.below(ROWS as u64) as usize,
                1 + rng.below(65_535) as u16,
            );
        }
        errors.into_iter().collect()
    }

    fn sorted(errors: Option<Errors>) -> Option<Errors> {
        errors.map(|mut errors| {
            errors.sort_unstable();
            errors
        })
    }

    #[test]
    fn errors_are_found_up_to_the_limit() {
        let mut rng = SplitMix64::new(1);
        for powers in [4, 8, 16, 15] {
            for count in 0..=powers / 2 + 2 {
                for _ in 0..10 {
                    let wrong = errors(&mut rng, count);
                    let found = sorted(decode(&difference(&wrong, powers), ROWS, &[], None));
                    if count <= powers / 2 {
                        assert_eq!(found, Some(wrong), "{powers} {count}");
                    } else {
                        // Never the truth, and nearly always nothing.
                        assert_ne!(found, Some(wrong), "{powers} {count}");
                    }
                }
            }
        }
    }

    #[test]
    fn known_places_count_half() {
        let mut rng = SplitMix64::new(2);
        for known in 0..=8 {
            for unknown in 0..=(8 - known) / 2 {
                let wrong = errors(&mut rng, known + unknown);
                let mut places: Vec<usize> = wrong[unknown..].iter().map(|(row, _)| *row).collect();
                let difference = difference(&wrong, 8);
                let found = sorted(decode(&difference, ROWS, &places, None));
                assert_eq!(found.as_ref(), Some(&wrong), "{known} {unknown}");
                // One suspicion that was wrong costs as much as one that was right.
                if known + 2 * unknown < 8 {
                    let right = (0..ROWS).find(|row| wrong.iter().all(|(at, _)| at != row));
                    places.extend(right);
                    let found = sorted(decode(&difference, ROWS, &places, None));
                    assert_eq!(found, Some(wrong), "{known} {unknown}");
                }
            }
        }
    }

    fn audio(seed: u64) -> Vec<u16> {
        let mut rng = SplitMix64::new(seed);
        (0..ROWS * COLUMNS)
            .map(|_| rng.below(65_536) as u16)
            .collect()
    }

    fn syndromes(audio: &[u16]) -> Syndromes {
        let mut rows = audio.chunks(COLUMNS);
        Syndromes::of(16, ROWS, |row| row.copy_from_slice(rows.next().unwrap()))
    }

    #[test]
    fn the_fast_sums_are_those_of_the_plain_way() {
        let audio = audio(3);
        let fast = syndromes(&audio);
        for column in [0, 1, 4711, COLUMNS - 1] {
            let words = audio.iter().skip(column).step_by(COLUMNS);
            let rows: Errors = words.copied().enumerate().collect();
            assert_eq!(fast.column(column), difference(&rows, 16));
        }
        let bytes: Vec<u8> = fast.words.iter().flat_map(|w| w.to_le_bytes()).collect();
        assert_eq!(Syndromes::parse(&bytes, 16), Some(fast));
        assert_eq!(Syndromes::parse(&bytes[1..], 16), None);
        assert_eq!(Syndromes::parse(&bytes, 8), None);
        assert_eq!(Syndromes::parse(&[], 0), None);
    }

    /// Damage that repeats at fixed distances, as on a real disc. Some columns get more errors than
    /// the parity data can find alone.
    #[test]
    fn the_pattern_of_the_damage_helps_where_the_limit_is_passed() {
        let clean = audio(4);
        let expected = syndromes(&clean);
        let mut read = clean.clone();
        let mut rng = SplitMix64::new(5);
        let mut doubtful = BTreeSet::new();
        for _ in 0..7000 {
            let word = rng.below((ROWS * COLUMNS - 200) as u64) as usize;
            // Only in every eighth sector, and those are doubtful.
            let word = word - word / SECTOR % 8 * SECTOR.min(word);
            for at in [word, word + 4, word + 92, word + 96] {
                read[at] = clean[at] ^ (1 + rng.below(65_535) as u16);
                doubtful.insert(at / SECTOR);
            }
        }
        let wrong: BTreeMap<usize, u16> = (clean.iter().zip(&read).enumerate())
            .filter(|(_, (a, b))| a != b)
            .map(|(word, (a, b))| (word, a ^ b))
            .collect();
        let mut counts = vec![0; COLUMNS];
        wrong.keys().for_each(|word| counts[word % COLUMNS] += 1);
        let beyond = counts.iter().filter(|count| **count > 8).count();
        assert!(beyond > 5, "{beyond}");
        let found = correct(&expected, &syndromes(&read), ROWS, 0, &doubtful);
        assert!(found
            .iter()
            .all(|(word, error)| wrong.get(word) == Some(error)));
        let left: BTreeSet<_> = (wrong.keys().filter(|w| !found.contains_key(w)))
            .map(|word| word % COLUMNS)
            .collect();
        assert!(left.len() * 4 < beyond, "{} of {beyond}", left.len());
    }

    #[test]
    fn hopeless_damage_ends_soon_and_makes_nothing_up() {
        let clean = audio(6);
        let read = audio(7);
        let doubtful = (0..ROWS * COLUMNS / SECTOR).collect();
        let found = correct(&syndromes(&clean), &syndromes(&read), ROWS, 0, &doubtful);
        assert!(found.is_empty(), "{}", found.len());
    }
}
