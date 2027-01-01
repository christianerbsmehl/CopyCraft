//! Command blocks after MMC and SPC, and the list of commands that may leave the program.

use copycraft_core::{Lba, Msf};

use crate::TransportError;

pub const TEST_UNIT_READY: u8 = 0x00;
pub const REQUEST_SENSE: u8 = 0x03;
pub const INQUIRY: u8 = 0x12;
pub const START_STOP_UNIT: u8 = 0x1B;
pub const PREVENT_ALLOW: u8 = 0x1E;
pub const READ_10: u8 = 0x28;
pub const READ_SUB_CHANNEL: u8 = 0x42;
pub const READ_TOC: u8 = 0x43;
pub const GET_CONFIGURATION: u8 = 0x46;
pub const MODE_SENSE_10: u8 = 0x5A;
pub const SET_STREAMING: u8 = 0xB6;
pub const READ_CD_MSF: u8 = 0xB9;
pub const SET_CD_SPEED: u8 = 0xBB;
pub const READ_CD: u8 = 0xBE;
pub const READ_CD_DA: u8 = 0xD8;

/// Capabilities page: accurate stream, C2, buffer size, speeds.
pub const PAGE_CAPABILITIES: u8 = 0x2A;
/// CD Read feature: C2 and CD-Text.
pub const FEATURE_CD_READ: u16 = 0x001E;

const SECTOR_TYPE_CD_DA: u8 = 0b001 << 2;
const USER_DATA: u8 = 0x10;
const C2_POINTERS: u8 = 0x02;
const SUBCHANNEL_Q: u8 = 0x02;

/// Allowed command, length of its command block and the check of its fields.
type Rule = (u8, usize, fn(&[u8]) -> bool);

/// Positive list of kernel-spec 3.2. Nothing here writes to a disc or changes the drive for good.
const ALLOWED: &[Rule] = &[
    (TEST_UNIT_READY, 6, |_| true),
    (REQUEST_SENSE, 6, |_| true),
    (INQUIRY, 6, |_| true),
    (START_STOP_UNIT, 6, |cdb| cdb[4] & !0x03 == 0),
    (PREVENT_ALLOW, 6, |cdb| cdb[4] <= 1),
    (READ_10, 10, |_| true),
    (READ_SUB_CHANNEL, 10, |cdb| (1..=3).contains(&cdb[3])),
    (READ_TOC, 10, |cdb| matches!(cdb[2] & 0x0F, 0 | 2 | 5)),
    (GET_CONFIGURATION, 10, |_| true),
    (MODE_SENSE_10, 10, |cdb| cdb[2] == PAGE_CAPABILITIES),
    (SET_STREAMING, 12, |_| true),
    (READ_CD_MSF, 12, |_| true),
    (SET_CD_SPEED, 12, |_| true),
    (READ_CD, 12, |_| true),
    (READ_CD_DA, 12, |_| true),
];

/// Refuses everything that is not on the list, whatever produced it.
pub fn check(cdb: &[u8]) -> Result<(), TransportError> {
    let opcode = cdb.first().copied().unwrap_or(0xFF);
    ALLOWED
        .iter()
        .any(|&(allowed, length, fields)| opcode == allowed && cdb.len() == length && fields(cdb))
        .then_some(())
        .ok_or(TransportError::Blocked(opcode))
}

pub fn test_unit_ready() -> [u8; 6] {
    [TEST_UNIT_READY, 0, 0, 0, 0, 0]
}

pub fn request_sense(length: u8) -> [u8; 6] {
    [REQUEST_SENSE, 0, 0, 0, length, 0]
}

pub fn inquiry(length: u8) -> [u8; 6] {
    [INQUIRY, 0, 0, 0, length, 0]
}

pub fn eject() -> [u8; 6] {
    [START_STOP_UNIT, 0, 0, 0, 0x02, 0]
}

pub fn prevent_removal(prevent: bool) -> [u8; 6] {
    [PREVENT_ALLOW, 0, 0, 0, u8::from(prevent), 0]
}

pub fn read_10(lba: Lba, count: u16) -> [u8; 10] {
    let a = lba.0.to_be_bytes();
    let c = count.to_be_bytes();
    [READ_10, 0, a[0], a[1], a[2], a[3], 0, c[0], c[1], 0]
}

/// `format`: 1 current position, 2 MCN, 3 ISRC. Addresses come back as sectors.
pub fn read_sub_channel(format: u8, track: u8, length: u16) -> [u8; 10] {
    let l = length.to_be_bytes();
    [
        READ_SUB_CHANNEL,
        0,
        0x40,
        format,
        0,
        0,
        track,
        l[0],
        l[1],
        0,
    ]
}

/// `format`: 0 TOC, 2 full TOC, 5 CD-Text. Format 0 returns sectors.
pub fn read_toc(format: u8, track_or_session: u8, length: u16) -> [u8; 10] {
    let l = length.to_be_bytes();
    [
        READ_TOC,
        0,
        format,
        0,
        0,
        0,
        track_or_session,
        l[0],
        l[1],
        0,
    ]
}

/// Asks for one feature only.
pub fn get_configuration(feature: u16, length: u16) -> [u8; 10] {
    let f = feature.to_be_bytes();
    let l = length.to_be_bytes();
    [GET_CONFIGURATION, 0x02, f[0], f[1], 0, 0, 0, l[0], l[1], 0]
}

/// Without block descriptors.
pub fn mode_sense_10(page: u8, length: u16) -> [u8; 10] {
    let l = length.to_be_bytes();
    [MODE_SENSE_10, 0x08, page, 0, 0, 0, 0, l[0], l[1], 0]
}

/// Speeds in kB/s, 0xFFFF for the highest.
pub fn set_cd_speed(read: u16) -> [u8; 12] {
    let r = read.to_be_bytes();
    [SET_CD_SPEED, 0, r[0], r[1], 0xFF, 0xFF, 0, 0, 0, 0, 0, 0]
}

pub fn set_streaming(length: u16) -> [u8; 12] {
    let l = length.to_be_bytes();
    [SET_STREAMING, 0, 0, 0, 0, 0, 0, 0, 0, l[0], l[1], 0]
}

/// Performance descriptor: `read` kB/s over the whole disc, or the default of the drive.
pub fn streaming_descriptor(read: Option<u16>, end: Lba) -> [u8; 28] {
    let mut bytes = [0u8; 28];
    if read.is_none() {
        bytes[0] = 0x04;
    }
    bytes[8..12].copy_from_slice(&end.0.to_be_bytes());
    let speed = u32::from(read.unwrap_or(0xFFFF)).to_be_bytes();
    bytes[12..16].copy_from_slice(&speed);
    bytes[16..20].copy_from_slice(&1000u32.to_be_bytes());
    bytes[20..24].copy_from_slice(&speed);
    bytes[24..28].copy_from_slice(&1000u32.to_be_bytes());
    bytes
}

fn main_channel(c2: bool) -> u8 {
    USER_DATA | if c2 { C2_POINTERS } else { 0 }
}

fn sub_channel(q: bool) -> u8 {
    if q {
        SUBCHANNEL_Q
    } else {
        0
    }
}

pub fn read_cd(lba: Lba, count: u32, c2: bool, q: bool) -> [u8; 12] {
    let a = lba.0.to_be_bytes();
    let c = count.to_be_bytes();
    [
        READ_CD,
        SECTOR_TYPE_CD_DA,
        a[0],
        a[1],
        a[2],
        a[3],
        c[1],
        c[2],
        c[3],
        main_channel(c2),
        sub_channel(q),
        0,
    ]
}

/// The end address is exclusive.
pub fn read_cd_msf(start: Msf, end: Msf, c2: bool, q: bool) -> [u8; 12] {
    [
        READ_CD_MSF,
        SECTOR_TYPE_CD_DA,
        0,
        start.minute(),
        start.second(),
        start.frame(),
        end.minute(),
        end.second(),
        end.frame(),
        main_channel(c2),
        sub_channel(q),
        0,
    ]
}

/// Vendor command of older drives, audio only.
pub fn read_cd_da(lba: Lba, count: u32) -> [u8; 12] {
    let a = lba.0.to_be_bytes();
    let c = count.to_be_bytes();
    [
        READ_CD_DA, 0, a[0], a[1], a[2], a[3], c[0], c[1], c[2], c[3], 0, 0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_blocks_follow_the_standard() {
        assert_eq!(
            read_cd(Lba(0x0001_0203), 24, true, true),
            [0xBE, 0x04, 0x00, 0x01, 0x02, 0x03, 0x00, 0x00, 0x18, 0x12, 0x02, 0x00]
        );
        assert_eq!(
            read_cd(Lba(-1), 26, false, false),
            [0xBE, 0x04, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x1A, 0x10, 0x00, 0x00]
        );
        let msf = |lba| Msf::try_from(Lba(lba)).unwrap();
        assert_eq!(
            read_cd_msf(msf(0), msf(26), true, false),
            [0xB9, 0x04, 0, 0, 2, 0, 0, 2, 26, 0x12, 0, 0]
        );
        assert_eq!(
            read_cd_da(Lba(256), 26),
            [0xD8, 0, 0, 0, 1, 0, 0, 0, 0, 26, 0, 0]
        );
        assert_eq!(read_10(Lba(256), 26), [0x28, 0, 0, 0, 1, 0, 0, 0, 26, 0]);
        assert_eq!(
            read_toc(2, 1, 0x1234),
            [0x43, 0, 2, 0, 0, 0, 1, 0x12, 0x34, 0]
        );
        assert_eq!(
            read_sub_channel(3, 5, 24),
            [0x42, 0, 0x40, 3, 0, 0, 5, 0, 24, 0]
        );
        assert_eq!(
            get_configuration(FEATURE_CD_READ, 16),
            [0x46, 2, 0, 0x1E, 0, 0, 0, 0, 16, 0]
        );
        assert_eq!(
            mode_sense_10(PAGE_CAPABILITIES, 64),
            [0x5A, 8, 0x2A, 0, 0, 0, 0, 0, 64, 0]
        );
        assert_eq!(
            set_cd_speed(1411),
            [0xBB, 0, 0x05, 0x83, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(set_streaming(28), [0xB6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 28, 0]);
        assert_eq!(eject(), [0x1B, 0, 0, 0, 2, 0]);
        assert_eq!(prevent_removal(true), [0x1E, 0, 0, 0, 1, 0]);
        assert_eq!(inquiry(36), [0x12, 0, 0, 0, 36, 0]);
        assert_eq!(request_sense(18), [0x03, 0, 0, 0, 18, 0]);
        assert_eq!(test_unit_ready(), [0; 6]);
    }

    #[test]
    fn only_listed_commands_pass() {
        let listed: Vec<u8> = ALLOWED.iter().map(|rule| rule.0).collect();
        for opcode in 0..=255u8 {
            for length in [6, 10, 12, 16] {
                let mut cdb = vec![0u8; length];
                cdb[0] = opcode;
                if check(&cdb).is_ok() {
                    assert!(listed.contains(&opcode), "{opcode:#x} must not pass");
                }
            }
        }
        // WRITE(10), WRITE(12), MODE SELECT, FORMAT, BLANK, SEND CUE SHEET, WRITE BUFFER (firmware)
        for opcode in [0x2A, 0xAA, 0x55, 0x04, 0xA1, 0x5D, 0x3B, 0x15, 0x5B, 0x35] {
            for length in [6, 10, 12] {
                let mut cdb = vec![0u8; length];
                cdb[0] = opcode;
                assert_eq!(check(&cdb), Err(TransportError::Blocked(opcode)));
            }
        }
        assert!(check(&[]).is_err());
    }

    #[test]
    fn fields_of_listed_commands_are_checked() {
        assert!(check(&read_toc(0, 0, 4)).is_ok());
        assert!(check(&read_toc(4, 0, 4)).is_err());
        assert!(check(&read_sub_channel(0, 0, 4)).is_err());
        assert!(check(&mode_sense_10(0x01, 4)).is_err());
        assert!(check(&[START_STOP_UNIT, 0, 0, 0, 0x10, 0]).is_err());
        assert!(check(&[READ_CD, 0, 0]).is_err());
    }
}
