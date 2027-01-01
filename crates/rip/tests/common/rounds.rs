//! A plain majority rule in rounds (kernel-spec 7.2), to compare the joint vote with.

use copycraft_core::SECTOR_BYTES;

type Sector = Box<[u8; SECTOR_BYTES]>;

const ROUND: usize = 16;
const EQUAL: usize = 10;

/// Every round stands alone: 16 readings, each bit needs 10 equal ones. After the last round the
/// majority of the first one counts. Returns the wrong bits and the readings used.
pub fn rounds(readings: &[Sector], truth: &[u8; SECTOR_BYTES]) -> (u32, usize) {
    let disputed: Vec<usize> = (0..SECTOR_BYTES)
        .filter(|&n| readings.iter().any(|reading| reading[n] != truth[n]))
        .collect();
    let mut first = None;
    for (number, round) in readings.as_chunks::<ROUND>().0.iter().enumerate() {
        let mut wrong = 0;
        let mut clear = true;
        for &byte in &disputed {
            for bit in 0..8 {
                let is_set = |value: u8| value >> bit & 1 == 1;
                let ones = round.iter().filter(|r| is_set(r[byte])).count();
                clear &= ones.max(ROUND - ones) >= EQUAL;
                wrong += u32::from((2 * ones >= ROUND) != is_set(truth[byte]));
            }
        }
        if clear {
            return (wrong, ROUND * (number + 1));
        }
        first.get_or_insert(wrong);
    }
    (first.unwrap_or(0), readings.len())
}
