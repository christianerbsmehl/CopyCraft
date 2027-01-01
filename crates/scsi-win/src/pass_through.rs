//! SCSI commands through `IOCTL_SCSI_PASS_THROUGH_DIRECT`. Pointers and lengths stay in here.

use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io,
    mem::{offset_of, size_of},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};

use copycraft_drive::{command, Data, ScsiReply, ScsiTransport, Status, TransportError};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_DEVICE_NOT_CONNECTED, ERROR_DEVICE_REMOVED, ERROR_DEV_NOT_EXIST,
        ERROR_FILE_NOT_FOUND, ERROR_NO_SUCH_DEVICE, ERROR_SEM_TIMEOUT, ERROR_TIMEOUT, FALSE,
        GENERIC_READ, GENERIC_WRITE,
    },
    Storage::{
        FileSystem::{GetDriveTypeW, GetLogicalDrives, FILE_SHARE_READ, FILE_SHARE_WRITE},
        IscsiDisc::{
            IOCTL_SCSI_GET_CAPABILITIES, IOCTL_SCSI_PASS_THROUGH_DIRECT, IO_SCSI_CAPABILITIES,
            SCSI_IOCTL_DATA_IN, SCSI_IOCTL_DATA_OUT, SCSI_IOCTL_DATA_UNSPECIFIED,
            SCSI_PASS_THROUGH_DIRECT,
        },
    },
    System::{WindowsProgramming::DRIVE_CDROM, IO::DeviceIoControl},
};

const SENSE_BYTES: usize = 32;
/// Every adapter accepts buffers at the start of a memory page.
const PAGE: usize = 4096;
/// Nothing in CopyCraft moves more at once.
const LARGEST: usize = 64 * 1024;
const GOOD: u8 = 0;
const CHECK_CONDITION: u8 = 2;

/// Letters of all CD, DVD and Blu-ray drives. A drive without a letter is not found.
pub fn drive_letters() -> Vec<char> {
    // SAFETY: takes nothing and returns a bit for each letter.
    let present = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(bit, letter)| {
            let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
            // SAFETY: `root` ends with a zero and lives until the call returns.
            present >> bit & 1 == 1 && unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_CDROM
        })
        .map(|(_, letter)| letter)
        .collect()
}

/// An open drive. Takes only the commands on the positive list.
#[derive(Debug)]
pub struct WinDrive {
    device: File,
    max_transfer: usize,
    buffer: PageBuffer,
}

impl WinDrive {
    /// Works for users without administrator rights, unless Windows or another program objects.
    pub fn open(letter: char) -> io::Result<Self> {
        if !letter.is_ascii_alphabetic() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let device = OpenOptions::new()
            // The pass-through wants both, although nothing is ever written.
            .access_mode(GENERIC_READ | GENERIC_WRITE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(format!(r"\\.\{letter}:"))?;
        let max_transfer = adapter_limit(&device).unwrap_or(LARGEST).min(LARGEST);
        Ok(Self {
            device,
            max_transfer,
            buffer: PageBuffer::default(),
        })
    }
}

/// `None` if the adapter does not tell or tells nonsense.
fn adapter_limit(device: &File) -> Option<usize> {
    let mut found = IO_SCSI_CAPABILITIES::default();
    let size = size_of::<IO_SCSI_CAPABILITIES>() as u32;
    let mut returned = 0;
    // SAFETY: the handle is open for as long as `device` lives, and `found` has room for `size`
    // bytes. Every bit pattern is valid for it.
    let done = unsafe {
        DeviceIoControl(
            device.as_raw_handle(),
            IOCTL_SCSI_GET_CAPABILITIES,
            null(),
            0,
            (&raw mut found).cast(),
            size,
            &mut returned,
            null_mut(),
        )
    };
    (done != FALSE && returned >= size).then_some(())?;
    limit(found.MaximumTransferLength, found.MaximumPhysicalPages)
}

fn limit(bytes: u32, pages: u32) -> Option<usize> {
    let pages = match pages {
        0 => usize::MAX,
        pages => (pages as usize).saturating_mul(PAGE),
    };
    let limit = pages.min(bytes as usize);
    // Less than one sector with everything cannot be true.
    (limit >= PAGE).then_some(limit)
}

/// The request as Windows expects it, followed by the place for sense data.
#[repr(C)]
struct Request {
    spt: SCSI_PASS_THROUGH_DIRECT,
    sense: [u8; SENSE_BYTES],
}

impl ScsiTransport for WinDrive {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: Data<'_>,
        timeout: Duration,
    ) -> Result<ScsiReply, TransportError> {
        command::check(cdb)?;
        let (direction, length) = match &data {
            Data::None => (SCSI_IOCTL_DATA_UNSPECIFIED, 0),
            Data::In(bytes) => (SCSI_IOCTL_DATA_IN, bytes.len()),
            Data::Out(bytes) => (SCSI_IOCTL_DATA_OUT, bytes.len()),
        };
        if length > LARGEST {
            return Err(TransportError::Os(0));
        }
        let buffer = self.buffer.get(length);
        buffer.fill(0);
        if let Data::Out(bytes) = &data {
            buffer.copy_from_slice(bytes);
        }

        let mut request = Request {
            spt: SCSI_PASS_THROUGH_DIRECT {
                Length: size_of::<SCSI_PASS_THROUGH_DIRECT>() as u16,
                CdbLength: cdb.len() as u8,
                SenseInfoLength: SENSE_BYTES as u8,
                DataIn: direction as u8,
                DataTransferLength: length as u32,
                TimeOutValue: seconds(timeout),
                DataBuffer: match length {
                    0 => null_mut(),
                    _ => buffer.as_mut_ptr().cast::<c_void>(),
                },
                SenseInfoOffset: offset_of!(Request, sense) as u32,
                ..Default::default()
            },
            sense: [0; SENSE_BYTES],
        };
        // `check` allows no command longer than 12 bytes.
        request.spt.Cdb[..cdb.len()].copy_from_slice(cdb);

        let size = size_of::<Request>() as u32;
        let place: *mut c_void = (&raw mut request).cast();
        let mut returned = 0;
        let start = Instant::now();
        // SAFETY: the handle is open for as long as `self.device` lives. `request` is the structure
        // this code expects, with room for `size` bytes in both directions, and its offset for the
        // sense data lies within. `DataBuffer` points to `length` bytes that nobody else touches.
        // Without an OVERLAPPED the call returns only when the drive is done with all of it.
        let done = unsafe {
            DeviceIoControl(
                self.device.as_raw_handle(),
                IOCTL_SCSI_PASS_THROUGH_DIRECT,
                place,
                size,
                place,
                size,
                &mut returned,
                null_mut(),
            )
        };
        let duration = start.elapsed();
        if done == FALSE {
            let code = io::Error::last_os_error().raw_os_error().unwrap_or(0);
            return Err(failure(code, duration, timeout));
        }

        let transferred = (request.spt.DataTransferLength as usize).min(length);
        if let Data::In(bytes) = data {
            bytes[..transferred].copy_from_slice(&buffer[..transferred]);
        }
        let status = match request.spt.ScsiStatus {
            GOOD => Status::Good,
            CHECK_CONDITION => Status::CheckCondition,
            other => Status::Other(other),
        };
        let sense = match status {
            // Some drivers leave the length alone although the drive gave no reason.
            Status::CheckCondition if request.sense[0] != 0 => {
                let length = usize::from(request.spt.SenseInfoLength).min(SENSE_BYTES);
                request.sense[..length].to_vec()
            }
            _ => Vec::new(),
        };
        Ok(ScsiReply {
            status,
            sense,
            transferred,
            duration,
        })
    }

    fn max_transfer(&self) -> usize {
        self.max_transfer
    }
}

/// Windows counts whole seconds, and 0 would mean no time at all.
fn seconds(timeout: Duration) -> u32 {
    let seconds = timeout.as_millis().div_ceil(1000);
    u32::try_from(seconds).unwrap_or(u32::MAX).max(1)
}

fn failure(code: i32, duration: Duration, timeout: Duration) -> TransportError {
    match code as u32 {
        ERROR_SEM_TIMEOUT | ERROR_TIMEOUT => TransportError::Timeout,
        ERROR_ACCESS_DENIED => TransportError::AccessDenied,
        ERROR_DEVICE_NOT_CONNECTED
        | ERROR_DEVICE_REMOVED
        | ERROR_DEV_NOT_EXIST
        | ERROR_FILE_NOT_FOUND
        | ERROR_NO_SUCH_DEVICE => TransportError::Disconnected,
        // Some drivers report a general error when the time is over.
        _ if duration >= timeout => TransportError::Timeout,
        _ => TransportError::Os(code),
    }
}

/// Memory that starts at a page. Kept between commands.
#[derive(Debug, Default)]
struct PageBuffer(Vec<u8>);

impl PageBuffer {
    fn get(&mut self, length: usize) -> &mut [u8] {
        if self.0.len() < length + PAGE {
            self.0 = vec![0; length + PAGE];
        }
        let skip = self.0.as_ptr().align_offset(PAGE);
        &mut self.0[skip..skip + length]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_has_the_layout_of_windows() {
        // Sizes from the headers of Windows for 64 bit.
        assert_eq!(size_of::<SCSI_PASS_THROUGH_DIRECT>(), 56);
        assert_eq!(offset_of!(SCSI_PASS_THROUGH_DIRECT, DataBuffer), 24);
        assert_eq!(offset_of!(SCSI_PASS_THROUGH_DIRECT, Cdb), 36);
        assert_eq!(offset_of!(Request, sense), 56);
    }

    #[test]
    fn buffers_start_at_a_page() {
        let mut buffer = PageBuffer::default();
        for length in [1, 0, 65_536, 2352] {
            let part = buffer.get(length);
            assert_eq!(part.len(), length);
            assert_eq!(part.as_ptr() as usize % PAGE, 0);
        }
    }

    #[test]
    fn limits_and_times_are_rounded_to_the_safe_side() {
        assert_eq!(limit(131_072, 17), Some(69_632));
        assert_eq!(limit(65_536, 0), Some(65_536));
        assert_eq!(limit(0, 0), None);
        assert_eq!(seconds(Duration::from_millis(1)), 1);
        assert_eq!(seconds(Duration::from_millis(10_001)), 11);
        assert_eq!(seconds(Duration::ZERO), 1);
    }

    #[test]
    fn causes_are_told_apart() {
        let (short, long) = (Duration::from_secs(1), Duration::from_secs(10));
        for (code, duration, expected) in [
            (121, short, TransportError::Timeout),
            (5, short, TransportError::AccessDenied),
            (1167, short, TransportError::Disconnected),
            (1117, short, TransportError::Os(1117)),
            (1117, long, TransportError::Timeout),
        ] {
            assert_eq!(failure(code, duration, long), expected, "{code}");
        }
    }

    #[test]
    fn what_is_no_drive_is_not_opened() {
        for letter in ['\\', '1', 'é'] {
            assert!(WinDrive::open(letter).is_err());
        }
    }

    /// Needs a drive, real or from an ISO file mounted in Windows. Only asks, reads no audio:
    /// `cargo test -p copycraft-scsi-win -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a CD drive"]
    fn a_real_drive_answers() {
        let letters = drive_letters();
        assert!(!letters.is_empty(), "no drive");
        for letter in letters {
            let mut drive = WinDrive::open(letter).unwrap();
            let time = Duration::from_secs(10);
            let mut inquiry = [0; 36];
            let cdb = command::inquiry(36);
            let reply = drive.execute(&cdb, Data::In(&mut inquiry), time).unwrap();
            assert_eq!((reply.status, reply.transferred), (Status::Good, 36));
            assert_eq!(inquiry[0] & 0x1F, 5, "no CD drive");
            println!("{letter}: {}", String::from_utf8_lossy(&inquiry[8..]));
            println!("   at most {} bytes at once", drive.max_transfer());

            // No disc is that long: the refusal has to arrive with its reason.
            let mut sector = [0; 2048];
            let cdb = command::read_10(copycraft_core::Lba(0x7FFF_FF00), 1);
            let reply = drive.execute(&cdb, Data::In(&mut sector), time).unwrap();
            println!("   {:?} {:02x?}", reply.status, reply.sense);
            assert_eq!(reply.status, Status::CheckCondition);
            assert!(copycraft_drive::Sense::parse(&reply.sense).is_some());

            let write = [0x2A, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            let refused = drive.execute(&write, Data::None, time);
            assert_eq!(refused, Err(TransportError::Blocked(0x2A)));
        }
    }
}
