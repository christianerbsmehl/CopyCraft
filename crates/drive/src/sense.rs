use std::fmt;

use serde::{Deserialize, Serialize};

/// The part of the sense data the engine and its log need.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Sense {
    pub key: u8,
    pub asc: u8,
    pub ascq: u8,
    /// Usually the address of the bad sector.
    pub information: Option<u32>,
}

impl Sense {
    /// Reads fixed (70h, 71h) and descriptor format (72h, 73h). `None` for anything else.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let at = |index: usize| bytes.get(index).copied().unwrap_or(0);
        match bytes.first()? & 0x7F {
            0x70 | 0x71 if bytes.len() >= 3 => Some(Self {
                key: at(2) & 0x0F,
                asc: at(12),
                ascq: at(13),
                information: (at(0) & 0x80 != 0 && bytes.len() >= 7)
                    .then(|| u32::from_be_bytes([at(3), at(4), at(5), at(6)])),
            }),
            0x72 | 0x73 if bytes.len() >= 4 => Some(Self {
                key: at(1) & 0x0F,
                asc: at(2),
                ascq: at(3),
                information: information_descriptor(bytes),
            }),
            _ => None,
        }
    }

    /// Fixed format, 18 bytes. Used by the simulator and in tests.
    pub fn to_bytes(self) -> Vec<u8> {
        let mut bytes = vec![0u8; 18];
        bytes[0] = 0x70;
        bytes[2] = self.key;
        bytes[7] = 10;
        bytes[12] = self.asc;
        bytes[13] = self.ascq;
        if let Some(information) = self.information {
            bytes[0] |= 0x80;
            bytes[3..7].copy_from_slice(&information.to_be_bytes());
        }
        bytes
    }
}

fn information_descriptor(bytes: &[u8]) -> Option<u32> {
    let mut rest = bytes.get(8..)?;
    while let [kind, length, body @ ..] = rest {
        let body = body.get(..usize::from(*length))?;
        if *kind == 0 && body.len() >= 10 && body[0] & 0x80 != 0 {
            return Some(u32::from_be_bytes([body[6], body[7], body[8], body[9]]));
        }
        rest = &rest[2 + body.len()..];
    }
    None
}

impl fmt::Display for Sense {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:X}/{:02X}/{:02X}", self.key, self.asc, self.ascq)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn fixed_format() {
        let sense = Sense {
            key: 3,
            asc: 0x11,
            ascq: 5,
            information: Some(1234),
        };
        assert_eq!(Sense::parse(&sense.to_bytes()), Some(sense));
        assert_eq!(sense.to_string(), "3/11/05");
    }

    #[test]
    fn descriptor_format() {
        let mut bytes = vec![0x72, 0x03, 0x11, 0x00, 0, 0, 0, 16];
        bytes.extend([0x01, 2, 0, 0]);
        bytes.extend([0x00, 0x0A, 0x80, 0, 0, 0, 0, 0, 0, 0, 0x02, 0x00]);
        let sense = Sense::parse(&bytes).unwrap();
        assert_eq!((sense.key, sense.asc), (3, 0x11));
        assert_eq!(sense.information, Some(512));
    }

    proptest! {
        #[test]
        fn any_bytes_are_survived(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
            let _ = Sense::parse(&bytes);
        }
    }
}
