use std::time::Duration;

use copycraft_core::{
    Lba, Msf, RipParams, Session, Toc, TocTrack, TrackKind, C2_BYTES, SECTOR_BYTES,
};

use crate::{
    command,
    qchannel::{QContent, QFrame},
    Data, Drive, DriveError, DriveIdentity, ReadCommand, ReadResult, ReportedFeatures, ScsiReply,
    ScsiTransport, Sense, Speed, Status, TransportError, Want, Q_BYTES,
};

/// Largest block that every common adapter passes on.
const MAX_BLOCK_SECTORS: usize = 26;
const MAX_BLOCK_BYTES: usize = 64 * 1024;
/// Unit attentions after a reset are answered by repeating the command, at most this often.
const ATTENTION_RETRIES: u32 = 4;
/// kB/s of the playing speed, times ten.
const SPEED_TENTHS_KB: u32 = 1764;

#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    /// The first access may have to wait for the motor.
    pub first: Duration,
    pub command: Duration,
}

impl From<&RipParams> for Timeouts {
    fn from(params: &RipParams) -> Self {
        Self {
            first: Duration::from_millis(params.first_command_timeout_ms),
            command: Duration::from_millis(params.command_timeout_ms),
        }
    }
}

/// A drive that speaks MMC. Builds the commands and interprets the answers.
pub struct MmcDrive<T> {
    transport: T,
    timeouts: Timeouts,
    warmed_up: bool,
    read_command: ReadCommand,
}

impl<T: ScsiTransport> MmcDrive<T> {
    pub fn new(transport: T, timeouts: Timeouts) -> Self {
        Self {
            transport,
            timeouts,
            warmed_up: false,
            read_command: ReadCommand::default(),
        }
    }

    /// Uses the command of a stored profile.
    pub fn use_read_command(&mut self, command: ReadCommand) {
        self.read_command = command;
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    fn execute(&mut self, cdb: &[u8], mut data: Data<'_>) -> Result<ScsiReply, DriveError> {
        command::check(cdb).map_err(from_transport)?;
        let mut attentions = 0;
        loop {
            let timeout = if self.warmed_up {
                self.timeouts.command
            } else {
                self.timeouts.first
            };
            let phase = match &mut data {
                Data::None => Data::None,
                Data::In(buffer) => Data::In(buffer),
                Data::Out(bytes) => Data::Out(bytes),
            };
            let reply = self
                .transport
                .execute(cdb, phase, timeout)
                .map_err(from_transport)?;
            let error = match reply.status {
                Status::Good => {
                    self.warmed_up = true;
                    return Ok(reply);
                }
                Status::CheckCondition => from_sense(Sense::parse(&reply.sense)),
                Status::Other(_) => DriveError::Other { sense: None },
            };
            match error {
                // Reset or changed mode parameters: nothing is wrong with the disc.
                DriveError::Other {
                    sense: Some(Sense { key: 6, .. }),
                } if attentions < ATTENTION_RETRIES => attentions += 1,
                // Recovered: the data is there.
                DriveError::Other {
                    sense: Some(Sense { key: 1, .. }),
                } => return Ok(reply),
                DriveError::NotReady | DriveError::MediumChanged => {
                    self.warmed_up = false;
                    return Err(error);
                }
                _ => return Err(error),
            }
        }
    }

    fn fetch(&mut self, cdb: &[u8], length: usize) -> Result<Vec<u8>, DriveError> {
        let mut buffer = vec![0u8; length];
        let reply = self.execute(cdb, Data::In(&mut buffer))?;
        buffer.truncate(reply.transferred.min(length));
        Ok(buffer)
    }

    fn read_with(
        &mut self,
        read_command: ReadCommand,
        lba: Lba,
        count: u32,
        want: Want,
    ) -> Result<ReadResult, DriveError> {
        if count == 0 || count > self.max_block(want) {
            return Err(DriveError::Unsupported);
        }
        let audio_only = matches!(read_command, ReadCommand::Read10 | ReadCommand::ReadCdDa);
        if audio_only && want != Want::default() {
            return Err(DriveError::Unsupported);
        }
        let sector_bytes = bytes_per_sector(want);
        let length = sector_bytes * count as usize;
        let mut buffer = vec![0u8; length];
        let data = Data::In(&mut buffer);
        let result = match read_command {
            ReadCommand::ReadCd => {
                self.execute(&command::read_cd(lba, count, want.c2, want.q), data)
            }
            ReadCommand::ReadCdMsf => {
                let unreadable = |_| DriveError::Unreadable { lba };
                let start = Msf::try_from(lba).map_err(unreadable)?;
                let end = Msf::try_from(lba + count as i32).map_err(unreadable)?;
                self.execute(&command::read_cd_msf(start, end, want.c2, want.q), data)
            }
            ReadCommand::Read10 => self.execute(&command::read_10(lba, count as u16), data),
            ReadCommand::ReadCdDa => self.execute(&command::read_cd_da(lba, count), data),
        };
        let reply = result.map_err(|error| read_error(error, lba, count))?;
        if reply.transferred != length {
            // READ(10) with 2048-byte blocks ends here: the drive cannot deliver audio this way.
            return Err(if audio_only {
                DriveError::Unsupported
            } else {
                DriveError::Unreadable { lba }
            });
        }
        Ok(split(buffer, count, want, reply.duration))
    }

    fn capabilities(&mut self) -> Result<Vec<u8>, DriveError> {
        let bytes = self.fetch(&command::mode_sense_10(command::PAGE_CAPABILITIES, 64), 64)?;
        let descriptors = usize::from(be16(&bytes, 6));
        let page = bytes.get(8 + descriptors..).unwrap_or_default();
        if page.first().map(|byte| byte & 0x3F) != Some(command::PAGE_CAPABILITIES) {
            return Err(DriveError::Unsupported);
        }
        Ok(page.to_vec())
    }
}

fn bytes_per_sector(want: Want) -> usize {
    SECTOR_BYTES + if want.c2 { C2_BYTES } else { 0 } + if want.q { Q_BYTES } else { 0 }
}

fn split(buffer: Vec<u8>, count: u32, want: Want, duration: Duration) -> ReadResult {
    if want == Want::default() {
        return ReadResult {
            audio: buffer,
            c2: None,
            q: None,
            duration,
        };
    }
    let sectors = count as usize;
    let mut audio = Vec::with_capacity(sectors * SECTOR_BYTES);
    let mut c2 = Vec::new();
    let mut q = Vec::new();
    for sector in buffer.chunks_exact(bytes_per_sector(want)) {
        let (samples, rest) = sector.split_at(SECTOR_BYTES);
        audio.extend_from_slice(samples);
        let (pointers, sub_channel) = rest.split_at(if want.c2 { C2_BYTES } else { 0 });
        c2.extend_from_slice(pointers);
        if let Ok(raw) = <&[u8; Q_BYTES]>::try_from(sub_channel) {
            q.push(QFrame::decode(raw));
        }
    }
    ReadResult {
        audio,
        c2: want.c2.then_some(c2),
        q: want.q.then_some(q),
        duration,
    }
}

fn be16(bytes: &[u8], at: usize) -> u16 {
    match bytes.get(at..at + 2) {
        Some(pair) => u16::from_be_bytes([pair[0], pair[1]]),
        None => 0,
    }
}

fn from_transport(error: TransportError) -> DriveError {
    match error {
        TransportError::Timeout => DriveError::Timeout,
        TransportError::Disconnected => DriveError::Disconnected,
        TransportError::AccessDenied => DriveError::Denied,
        TransportError::Blocked(_) => DriveError::Unsupported,
        TransportError::Os(_) => DriveError::Other { sense: None },
    }
}

fn from_sense(sense: Option<Sense>) -> DriveError {
    let Some(found) = sense else {
        return DriveError::Other { sense };
    };
    match (found.key, found.asc) {
        (2, _) => DriveError::NotReady,
        (6, 0x28) => DriveError::MediumChanged,
        // Invalid command, invalid field, illegal mode for this track
        (5, 0x20 | 0x24 | 0x26 | 0x64) => DriveError::Unsupported,
        _ => DriveError::Other { sense },
    }
}

/// While reading, medium and hardware errors and addresses beyond the disc all mean: no data here.
fn read_error(error: DriveError, lba: Lba, count: u32) -> DriveError {
    match error {
        DriveError::Other { sense: Some(sense) } if matches!(sense.key, 3 | 4 | 5 | 0xB) => {
            let reported = sense
                .information
                .map(|address| Lba(address as i32))
                .filter(|&address| address >= lba && address < lba + count as i32);
            DriveError::Unreadable {
                lba: reported.unwrap_or(lba),
            }
        }
        other => other,
    }
}

fn control_flags(control: u8) -> (TrackKind, bool, bool) {
    let kind = if control & 0b0100 != 0 {
        TrackKind::Data
    } else {
        TrackKind::Audio
    };
    let pre_emphasis = kind == TrackKind::Audio && control & 0b0001 != 0;
    (kind, pre_emphasis, control & 0b0010 != 0)
}

/// Tracks and the lead-out from format 0.
fn parse_toc(bytes: &[u8]) -> (Vec<TocTrack>, Option<Lba>) {
    let length = (usize::from(be16(bytes, 0)) + 2).min(bytes.len());
    let mut tracks = Vec::new();
    let mut lead_out = None;
    for entry in bytes.get(4..length).unwrap_or_default().as_chunks::<8>().0 {
        let start = Lba(i32::from_be_bytes([entry[4], entry[5], entry[6], entry[7]]));
        if entry[2] == 0xAA {
            lead_out = Some(start);
            break;
        }
        let (kind, pre_emphasis, copy_permitted) = control_flags(entry[1] & 0x0F);
        tracks.push(TocTrack {
            number: entry[2],
            session: 1,
            start,
            kind,
            pre_emphasis,
            copy_permitted,
        });
    }
    (tracks, lead_out)
}

/// (track, session) pairs and the lead-out of every session from format 2.
fn parse_full_toc(bytes: &[u8]) -> (Vec<(u8, u8)>, Vec<Session>) {
    let length = (usize::from(be16(bytes, 0)) + 2).min(bytes.len());
    let mut tracks = Vec::new();
    let mut sessions = Vec::new();
    for entry in bytes.get(4..length).unwrap_or_default().as_chunks::<11>().0 {
        match entry[3] {
            1..=99 => tracks.push((entry[3], entry[0])),
            0xA2 => {
                if let Ok(time) = Msf::new(entry[8], entry[9], entry[10]) {
                    sessions.push(Session {
                        number: entry[0],
                        lead_out: time.to_lba(),
                    });
                }
            }
            _ => {}
        }
    }
    (tracks, sessions)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim_matches(|c: char| c == ' ' || c == '\0')
        .to_owned()
}

fn to_kb(speed: Speed) -> u16 {
    if speed == Speed::MAX {
        return 0xFFFF;
    }
    (u32::from(speed.0) * SPEED_TENTHS_KB)
        .div_ceil(10)
        .min(0xFFFE) as u16
}

fn from_kb(kb: u16) -> Option<Speed> {
    let times = (u32::from(kb) * 10 + SPEED_TENTHS_KB / 2) / SPEED_TENTHS_KB;
    (kb != 0 && kb != 0xFFFF).then_some(Speed(times.max(1) as u16))
}

impl<T: ScsiTransport> Drive for MmcDrive<T> {
    fn identity(&mut self) -> Result<DriveIdentity, DriveError> {
        let bytes = self.fetch(&command::inquiry(36), 36)?;
        let field = |range| text(bytes.get(range).unwrap_or_default());
        Ok(DriveIdentity {
            vendor: field(8..16),
            model: field(16..32),
            firmware: field(32..36),
        })
    }

    fn features(&mut self) -> Result<ReportedFeatures, DriveError> {
        let mut features = ReportedFeatures::default();
        match self.capabilities() {
            Ok(page) => {
                let flags = page.get(5).copied().unwrap_or(0);
                features.accurate_stream = flags & 0x02 != 0;
                features.c2 = flags & 0x10 != 0;
                features.max_speed = from_kb(be16(&page, 8));
                features.buffer_kib = be16(&page, 12);
            }
            Err(DriveError::Unsupported) => {}
            Err(error) => return Err(error),
        }
        match self.fetch(
            &command::get_configuration(command::FEATURE_CD_READ, 16),
            16,
        ) {
            Ok(bytes) if be16(&bytes, 8) == command::FEATURE_CD_READ => {
                let flags = bytes.get(12).copied().unwrap_or(0);
                features.c2 |= flags & 0x02 != 0;
                features.cd_text = flags & 0x01 != 0;
            }
            Ok(_) | Err(DriveError::Unsupported) => {}
            Err(error) => return Err(error),
        }
        Ok(features)
    }

    fn toc(&mut self) -> Result<Toc, DriveError> {
        let bytes = self.fetch(&command::read_toc(0, 0, 1024), 1024)?;
        let (tracks, lead_out) = parse_toc(&bytes);
        let broken = DriveError::Other { sense: None };
        let lead_out = lead_out.ok_or(broken.clone())?;

        // Sessions are known exactly only from the full table; not every drive has it.
        match self.fetch(&command::read_toc(2, 1, 4096), 4096) {
            Ok(full) => {
                let (assignment, sessions) = parse_full_toc(&full);
                let with_sessions: Option<Vec<TocTrack>> = tracks
                    .iter()
                    .map(|track| {
                        let (_, session) = assignment
                            .iter()
                            .find(|(number, _)| *number == track.number)?;
                        Some(TocTrack {
                            session: *session,
                            ..*track
                        })
                    })
                    .collect();
                if let Some(Ok(toc)) = with_sessions.map(|tracks| Toc::new(tracks, sessions)) {
                    return Ok(toc);
                }
            }
            Err(DriveError::Unsupported | DriveError::Other { .. }) => {}
            Err(error) => return Err(error),
        }
        Toc::from_single_lead_out(tracks, lead_out).map_err(|_| broken)
    }

    fn read(&mut self, lba: Lba, count: u32, want: Want) -> Result<ReadResult, DriveError> {
        self.read_with(self.read_command, lba, count, want)
    }

    fn max_block(&self, want: Want) -> u32 {
        let bytes = self.transport.max_transfer().min(MAX_BLOCK_BYTES);
        (bytes / bytes_per_sector(want)).clamp(1, MAX_BLOCK_SECTORS) as u32
    }

    fn select_read_command(&mut self, places: &[Lba]) -> Result<ReadCommand, DriveError> {
        for read_command in [
            ReadCommand::ReadCd,
            ReadCommand::ReadCdMsf,
            ReadCommand::Read10,
            ReadCommand::ReadCdDa,
        ] {
            for &place in places {
                match self.read_with(read_command, place, 1, Want::default()) {
                    Err(DriveError::Unsupported) => {}
                    // A bad sector still proves that the drive knows the command.
                    Ok(_) | Err(DriveError::Unreadable { .. }) => {
                        self.read_command = read_command;
                        return Ok(read_command);
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Err(DriveError::Unsupported)
    }

    fn set_speed(&mut self, speed: Speed) -> Result<Speed, DriveError> {
        let kb = to_kb(speed);
        match self.execute(&command::set_cd_speed(kb), Data::None) {
            Ok(_) => {}
            Err(DriveError::Unsupported) => {
                let read = (speed != Speed::MAX).then_some(kb);
                let descriptor = command::streaming_descriptor(read, Lba(404_849));
                self.execute(
                    &command::set_streaming(descriptor.len() as u16),
                    Data::Out(&descriptor),
                )?;
            }
            Err(error) => return Err(error),
        }
        match self.capabilities() {
            Ok(page) => Ok(from_kb(be16(&page, 14)).unwrap_or(speed)),
            Err(DriveError::Unsupported) => Ok(speed),
            Err(error) => Err(error),
        }
    }

    fn mcn(&mut self) -> Result<Option<String>, DriveError> {
        let bytes = self.fetch(&command::read_sub_channel(2, 0, 24), 24)?;
        let valid = bytes.len() >= 22 && bytes[4] == 2 && bytes[8] & 0x80 != 0;
        Ok(valid.then(|| text(&bytes[9..22])))
    }

    fn isrc(&mut self, track: u8) -> Result<Option<String>, DriveError> {
        let bytes = self.fetch(&command::read_sub_channel(3, track, 24), 24)?;
        let valid = bytes.len() >= 21 && bytes[4] == 3 && bytes[8] & 0x80 != 0;
        Ok(valid.then(|| text(&bytes[9..21])))
    }

    fn cd_text(&mut self) -> Result<Option<Vec<u8>>, DriveError> {
        match self.fetch(&command::read_toc(5, 0, 0xFFFC), 0xFFFC) {
            Ok(bytes) => {
                let length = (usize::from(be16(&bytes, 0)) + 2).min(bytes.len());
                let packs = bytes.get(4..length).unwrap_or_default();
                Ok((packs.len() >= 18).then(|| packs.to_vec()))
            }
            Err(DriveError::Unsupported | DriveError::Other { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn position(&mut self, lba: Lba) -> Result<QFrame, DriveError> {
        self.read(lba, 1, Want::default())?;
        let bytes = self.fetch(&command::read_sub_channel(1, 0, 16), 16)?;
        if bytes.len() < 16 || bytes[4] != 1 {
            return Err(DriveError::Unsupported);
        }
        // MMC puts ADR in the high and CONTROL in the low half of this byte.
        let (kind, pre_emphasis, copy_permitted) = control_flags(bytes[5] & 0x0F);
        Ok(QFrame {
            crc_ok: true,
            content: QContent::Position {
                track: bytes[6],
                index: bytes[7],
                lba: Lba(i32::from_be_bytes([
                    bytes[8], bytes[9], bytes[10], bytes[11],
                ])),
                // Some drives count the pause with negative numbers.
                relative: i32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]])
                    .saturating_abs(),
                pre_emphasis,
                copy_permitted,
                data: kind == TrackKind::Data,
            },
        })
    }

    fn lock(&mut self, locked: bool) -> Result<(), DriveError> {
        self.execute(&command::prevent_removal(locked), Data::None)
            .map(drop)
    }

    fn eject(&mut self) -> Result<(), DriveError> {
        self.execute(&command::eject(), Data::None).map(drop)
    }

    fn ready(&mut self) -> Result<(), DriveError> {
        self.execute(&command::test_unit_ready(), Data::None)
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    /// Answers with prepared replies and records what was sent.
    #[derive(Default)]
    struct Script {
        replies: VecDeque<Result<(Status, Vec<u8>), TransportError>>,
        sent: Vec<Vec<u8>>,
        timeouts: Vec<Duration>,
    }

    impl Script {
        fn good(mut self, data: Vec<u8>) -> Self {
            self.replies.push_back(Ok((Status::Good, data)));
            self
        }

        fn sense(mut self, key: u8, asc: u8, information: Option<u32>) -> Self {
            let sense = Sense {
                key,
                asc,
                ascq: 0,
                information,
            };
            self.replies
                .push_back(Ok((Status::CheckCondition, sense.to_bytes())));
            self
        }

        fn fail(mut self, error: TransportError) -> Self {
            self.replies.push_back(Err(error));
            self
        }

        fn drive(self) -> MmcDrive<Self> {
            MmcDrive::new(self, Timeouts::from(&RipParams::default()))
        }
    }

    impl ScsiTransport for Script {
        fn execute(
            &mut self,
            cdb: &[u8],
            data: Data<'_>,
            timeout: Duration,
        ) -> Result<ScsiReply, TransportError> {
            self.sent.push(cdb.to_vec());
            self.timeouts.push(timeout);
            let (status, bytes) = self.replies.pop_front().expect("unexpected command")?;
            let mut reply = ScsiReply {
                status,
                sense: Vec::new(),
                transferred: 0,
                duration: Duration::from_millis(1),
            };
            match (status, data) {
                (Status::Good, Data::In(buffer)) => {
                    let length = bytes.len().min(buffer.len());
                    buffer[..length].copy_from_slice(&bytes[..length]);
                    reply.transferred = length;
                }
                (Status::Good, _) => {}
                _ => reply.sense = bytes,
            }
            Ok(reply)
        }
    }

    const PLAIN: Want = Want {
        c2: false,
        q: false,
    };
    const ALL: Want = Want { c2: true, q: true };

    #[test]
    fn block_sizes_follow_the_specification() {
        let drive = Script::default().drive();
        assert_eq!(drive.max_block(PLAIN), 26);
        assert_eq!(drive.max_block(Want { c2: true, q: false }), 24);
        assert_eq!(drive.max_block(ALL), 24);
    }

    #[test]
    fn identity_is_trimmed() {
        let mut inquiry = vec![0u8; 36];
        inquiry[8..16].copy_from_slice(b"ACME    ");
        inquiry[16..32].copy_from_slice(b"CD-READER 3000  ");
        inquiry[32..36].copy_from_slice(b"1.02");
        let identity = Script::default().good(inquiry).drive().identity().unwrap();
        assert_eq!(identity.to_string(), "ACME CD-READER 3000 1.02");
    }

    #[test]
    fn sector_parts_are_separated() {
        let mut bytes = Vec::new();
        for n in 0..2u8 {
            bytes.extend([n + 1; SECTOR_BYTES]);
            bytes.extend([n + 10; C2_BYTES]);
            bytes.extend([n; Q_BYTES]);
        }
        let result = Script::default()
            .good(bytes)
            .drive()
            .read(Lba(5), 2, ALL)
            .unwrap();
        assert_eq!(result.audio.len(), 2 * SECTOR_BYTES);
        assert_eq!((result.audio[0], result.audio[SECTOR_BYTES]), (1, 2));
        let c2 = result.c2.unwrap();
        assert_eq!((c2[0], c2[C2_BYTES]), (10, 11));
        assert_eq!(result.q.unwrap().len(), 2);
    }

    #[test]
    fn errors_are_told_apart() {
        let read = |script: Script| script.drive().read(Lba(100), 10, PLAIN).unwrap_err();
        assert_eq!(
            read(Script::default().sense(3, 0x11, Some(104))),
            DriveError::Unreadable { lba: Lba(104) }
        );
        assert_eq!(
            read(Script::default().sense(3, 0x11, Some(9999))),
            DriveError::Unreadable { lba: Lba(100) }
        );
        assert_eq!(
            read(Script::default().sense(5, 0x21, None)),
            DriveError::Unreadable { lba: Lba(100) }
        );
        assert_eq!(
            read(Script::default().sense(5, 0x20, None)),
            DriveError::Unsupported
        );
        assert_eq!(
            read(Script::default().sense(2, 0x3A, None)),
            DriveError::NotReady
        );
        assert_eq!(
            read(Script::default().sense(6, 0x28, None)),
            DriveError::MediumChanged
        );
        for (transport, expected) in [
            (TransportError::Timeout, DriveError::Timeout),
            (TransportError::Disconnected, DriveError::Disconnected),
            (TransportError::AccessDenied, DriveError::Denied),
        ] {
            assert_eq!(read(Script::default().fail(transport)), expected);
        }
    }

    #[test]
    fn a_short_answer_is_no_data() {
        let error = Script::default()
            .good(vec![0; 100])
            .drive()
            .read(Lba(0), 1, PLAIN)
            .unwrap_err();
        assert_eq!(error, DriveError::Unreadable { lba: Lba(0) });
    }

    #[test]
    fn a_reset_is_retried_and_only_the_first_access_waits_long() {
        let mut drive = Script::default()
            .sense(6, 0x29, None)
            .good(vec![])
            .good(vec![])
            .drive();
        drive.ready().unwrap();
        drive.ready().unwrap();
        let seconds: Vec<u64> = drive
            .transport()
            .timeouts
            .iter()
            .map(Duration::as_secs)
            .collect();
        assert_eq!(seconds, [60, 60, 15]);
    }

    #[test]
    fn replacement_command_only_after_three_refusals() {
        let places = [Lba(0), Lba(100), Lba(200)];
        let sector = vec![0u8; SECTOR_BYTES];

        let mut drive = Script::default()
            .sense(5, 0x20, None)
            .good(sector.clone())
            .drive();
        assert_eq!(drive.select_read_command(&places), Ok(ReadCommand::ReadCd));

        let mut script = Script::default();
        for _ in 0..6 {
            script = script.sense(5, 0x20, None);
        }
        // READ(10) answers with 2048-byte blocks, which is no audio.
        for _ in 0..3 {
            script = script.good(vec![0; 2048]);
        }
        let mut drive = script.good(sector.clone()).good(sector).drive();
        assert_eq!(
            drive.select_read_command(&places),
            Ok(ReadCommand::ReadCdDa)
        );
        drive.read(Lba(7), 1, PLAIN).unwrap();
        let sent = &drive.transport().sent;
        assert_eq!(sent.last().unwrap()[0], command::READ_CD_DA);
        assert_eq!(
            drive.read(Lba(7), 1, ALL).unwrap_err(),
            DriveError::Unsupported
        );
    }

    fn toc_entry(control: u8, track: u8, start: u32) -> Vec<u8> {
        let mut entry = vec![0, 0x10 | control, track, 0];
        entry.extend(start.to_be_bytes());
        entry
    }

    fn toc_reply(entries: &[Vec<u8>]) -> Vec<u8> {
        let body = entries.concat();
        let mut bytes = ((body.len() + 2) as u16).to_be_bytes().to_vec();
        bytes.extend([1, 2]);
        bytes.extend(body);
        bytes
    }

    #[test]
    fn toc_with_flags_and_fallback_for_sessions() {
        let simple = toc_reply(&[
            toc_entry(0b0001, 1, 0),
            toc_entry(0b0010, 2, 20_000),
            toc_entry(0b0100, 3, 60_000),
            toc_entry(0b0100, 0xAA, 90_000),
        ]);
        let toc = Script::default()
            .good(simple.clone())
            .sense(5, 0x24, None)
            .drive()
            .toc()
            .unwrap();
        assert!(toc.tracks()[0].pre_emphasis && !toc.tracks()[0].copy_permitted);
        assert!(toc.tracks()[1].copy_permitted);
        assert_eq!(toc.tracks()[2].kind, TrackKind::Data);
        assert_eq!(toc.track_range(2).unwrap().end, Lba(48_600));

        // The full table knows the exact lead-out of the first session.
        let full = |session: u8, point: u8, time: [u8; 3]| {
            vec![
                session, 0x10, 0, point, 0, 0, 0, 0, time[0], time[1], time[2],
            ]
        };
        let full_toc = toc_reply(&[
            full(1, 1, [0, 2, 0]),
            full(1, 2, [4, 28, 50]),
            full(1, 0xA2, [10, 48, 50]),
            full(2, 3, [13, 22, 0]),
            full(2, 0xA2, [20, 2, 0]),
        ]);
        let toc = Script::default()
            .good(simple)
            .good(full_toc)
            .drive()
            .toc()
            .unwrap();
        assert_eq!(toc.track_range(2).unwrap().end, Lba(48_500));
        assert_eq!(toc.tracks()[2].session, 2);
    }

    #[test]
    fn speed_is_set_and_read_back() {
        let mut page = vec![0u8; 8 + 32];
        page[8] = command::PAGE_CAPABILITIES;
        page[8 + 14..8 + 16].copy_from_slice(&2822u16.to_be_bytes());
        let mut drive = Script::default().good(vec![]).good(page).drive();
        assert_eq!(drive.set_speed(Speed(24)), Ok(Speed(16)));
        assert_eq!(drive.transport().sent[0], command::set_cd_speed(4234));

        // SET CD SPEED unknown: SET STREAMING takes over. No capabilities page: the wish counts.
        let mut drive = Script::default()
            .sense(5, 0x20, None)
            .good(vec![])
            .sense(5, 0x24, None)
            .drive();
        assert_eq!(drive.set_speed(Speed(8)), Ok(Speed(8)));
        assert_eq!(drive.transport().sent[1][0], command::SET_STREAMING);
    }

    #[test]
    fn codes_need_their_valid_bit() {
        let mut bytes = vec![0u8; 24];
        bytes[4] = 3;
        bytes[9..21].copy_from_slice(b"DEA120500017");
        assert_eq!(
            Script::default().good(bytes.clone()).drive().isrc(1),
            Ok(None)
        );
        bytes[8] = 0x80;
        assert_eq!(
            Script::default().good(bytes).drive().isrc(1),
            Ok(Some("DEA120500017".into()))
        );
    }

    #[test]
    fn answers_of_any_length_are_survived() {
        for length in 0..80 {
            let noise: Vec<u8> = (0..length).map(|n| (n * 37 + 11) as u8).collect();
            let script = || Script::default().good(noise.clone()).good(noise.clone());
            let _ = script().drive().toc();
            let _ = script().drive().features();
            let _ = script().drive().mcn();
            let _ = script().drive().isrc(1);
            let _ = script().drive().cd_text();
            let _ = script().drive().identity();
            let _ = parse_full_toc(&noise);
        }
    }
}
