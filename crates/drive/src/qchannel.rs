//! The Q channel: where am I, and which codes does the disc carry.

use copycraft_core::{Lba, Msf};

use crate::Q_BYTES;

/// Track number of the lead-out in the Q channel.
pub const LEAD_OUT_TRACK: u8 = 0xAA;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QContent {
    Position {
        /// 1 to 99 or [`LEAD_OUT_TRACK`].
        track: u8,
        index: u8,
        /// Address in the program area, as the disc states it.
        lba: Lba,
        /// Sectors from index 1 of the track; in the pause before it they are counted down.
        relative: i32,
        pre_emphasis: bool,
        copy_permitted: bool,
        data: bool,
    },
    Mcn(String),
    Isrc(String),
    Other,
}

/// One decoded Q frame. Its content counts only if `crc_ok`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QFrame {
    pub crc_ok: bool,
    pub content: QContent,
}

impl QFrame {
    /// Decodes the formatted Q data of READ CD: 10 bytes, 2 bytes CRC, padding.
    pub fn decode(raw: &[u8; Q_BYTES]) -> Self {
        let crc_ok = crc16(&raw[..10]) == u16::from_be_bytes([raw[10], raw[11]]);
        let content = match raw[0] & 0x0F {
            1 => position(raw),
            2 => mcn(raw),
            3 => isrc(raw),
            _ => QContent::Other,
        };
        Self { crc_ok, content }
    }
}

fn bcd(byte: u8) -> Option<u8> {
    let (high, low) = (byte >> 4, byte & 0x0F);
    (high < 10 && low < 10).then_some(high * 10 + low)
}

fn position(raw: &[u8; Q_BYTES]) -> QContent {
    let decode = || {
        let track = match raw[1] {
            LEAD_OUT_TRACK => LEAD_OUT_TRACK,
            number => bcd(number).filter(|&number| number > 0)?,
        };
        let index = bcd(raw[2])?;
        let lba = Msf::new(bcd(raw[7])?, bcd(raw[8])?, bcd(raw[9])?)
            .ok()?
            .to_lba();
        let relative = |at: usize| bcd(raw[at]).map(i32::from);
        let relative = (relative(3)? * 60 + relative(4)?) * 75 + relative(5)?;
        let control = raw[0] >> 4;
        Some(QContent::Position {
            track,
            index,
            lba,
            relative,
            pre_emphasis: control & 0b0101 == 0b0001,
            copy_permitted: control & 0b0010 != 0,
            data: control & 0b0100 != 0,
        })
    };
    decode().unwrap_or(QContent::Other)
}

fn mcn(raw: &[u8; Q_BYTES]) -> QContent {
    let digits: Option<String> = (0..13)
        .map(|n| {
            let byte = raw[1 + n / 2];
            let digit = if n % 2 == 0 { byte >> 4 } else { byte & 0x0F };
            char::from_digit(u32::from(digit), 10)
        })
        .collect();
    digits.map_or(QContent::Other, QContent::Mcn)
}

fn isrc(raw: &[u8; Q_BYTES]) -> QContent {
    let decode = || {
        let packed = u32::from_be_bytes([raw[1], raw[2], raw[3], raw[4]]);
        let mut text = String::with_capacity(12);
        for n in 0..5 {
            text.push(match (packed >> (26 - 6 * n)) & 0x3F {
                digit @ 0..=9 => char::from(b'0' + digit as u8),
                letter @ 0x11..=0x2A => char::from(b'A' + (letter - 0x11) as u8),
                _ => return None,
            });
        }
        for n in 0..7 {
            let byte = raw[5 + n / 2];
            let digit = if n % 2 == 0 { byte >> 4 } else { byte & 0x0F };
            text.push(char::from_digit(u32::from(digit), 10)?);
        }
        Some(QContent::Isrc(text))
    };
    decode().unwrap_or(QContent::Other)
}

/// CRC-16 with polynomial 1021h, inverted, as the Q channel uses it.
pub fn crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in bytes {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn frame(bytes: [u8; 10]) -> [u8; Q_BYTES] {
        let mut raw = [0; Q_BYTES];
        raw[..10].copy_from_slice(&bytes);
        raw[10..12].copy_from_slice(&crc16(&bytes).to_be_bytes());
        raw
    }

    #[test]
    fn checksum_matches_the_catalogue_value() {
        // CRC-16/XMODEM of "123456789" is 31C3h; the Q channel stores it inverted.
        assert_eq!(crc16(b"123456789"), !0x31C3);
    }

    #[test]
    fn position_frame() {
        let raw = frame([0x11, 0x02, 0x01, 0, 0, 0, 0, 0x01, 0x02, 0x16]);
        let q = QFrame::decode(&raw);
        assert!(q.crc_ok);
        assert_eq!(
            q.content,
            QContent::Position {
                track: 2,
                index: 1,
                lba: Lba(4516),
                relative: 0,
                pre_emphasis: true,
                copy_permitted: false,
                data: false,
            }
        );
    }

    #[test]
    fn a_flipped_bit_fails_the_checksum() {
        let mut raw = frame([0x01, 0x02, 0x01, 0, 0, 0, 0, 0x01, 0x02, 0x16]);
        raw[9] ^= 1;
        assert!(!QFrame::decode(&raw).crc_ok);
    }

    #[test]
    fn code_frames() {
        let mcn = frame([0x02, 0x40, 0x06, 0x38, 0x13, 0x33, 0x93, 0x10, 0, 0]);
        assert_eq!(
            QFrame::decode(&mcn).content,
            QContent::Mcn("4006381333931".into())
        );
        // DEA12 packed into 30 bits: D=14h E=15h A=11h 1 2
        let packed = (0x14u32 << 26 | 0x15 << 20 | 0x11 << 14 | 1 << 8 | 2 << 2).to_be_bytes();
        let isrc = frame([
            0x03, packed[0], packed[1], packed[2], packed[3], 0x05, 0x00, 0x01, 0x70, 0,
        ]);
        assert_eq!(
            QFrame::decode(&isrc).content,
            QContent::Isrc("DEA120500017".into())
        );
    }

    proptest! {
        #[test]
        fn any_bytes_are_survived(raw in any::<[u8; Q_BYTES]>()) {
            let _ = QFrame::decode(&raw);
        }
    }
}
