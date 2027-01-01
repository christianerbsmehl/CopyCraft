use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use copycraft_core::{
    Lba, Msf, SplitMix64, BYTES_PER_SAMPLE, C2_BYTES, SAMPLES_PER_SECTOR, SECTOR_BYTES,
};
use copycraft_drive::{
    command, Clock, Data, ReadCommand, ScsiReply, ScsiTransport, Sense, Speed, Status,
    TransportError, Q_BYTES,
};

use crate::{
    disc::{pack_isrc, seal_q, time},
    faults::{self, Conditions, Pass},
    Disc, EventKind, FaultKind, Overread, Replacement, SimClock, SimSpec, SpecError,
};

const COMMAND_TIME: Duration = Duration::from_micros(200);
/// Transfer over the bus, about 30 MB/s.
const BUS_TIME_PER_SECTOR: Duration = Duration::from_micros(80);

const NO_MEDIUM: Sense = sense(2, 0x3A, 0);
const BECOMING_READY: Sense = sense(2, 0x04, 1);
const DISC_CHANGED: Sense = sense(6, 0x28, 0);
const READ_ERROR: Sense = sense(3, 0x11, 5);
const INVALID_COMMAND: Sense = sense(5, 0x20, 0);
const INVALID_FIELD: Sense = sense(5, 0x24, 0);
const OUT_OF_RANGE: Sense = sense(5, 0x21, 0);
const WRONG_TRACK_MODE: Sense = sense(5, 0x64, 0);

const fn sense(key: u8, asc: u8, ascq: u8) -> Sense {
    Sense {
        key,
        asc,
        ascq,
        information: None,
    }
}

/// Why a command brought no answer.
enum Failure {
    Sense(Sense),
    Transport(TransportError),
}

impl From<Sense> for Failure {
    fn from(sense: Sense) -> Self {
        Self::Sense(sense)
    }
}

/// One raw sector handed to the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    /// Number of the command, starting with 1.
    pub command: u64,
    pub from_cache: bool,
}

/// Called before each command with its number.
type CommandHook = Box<dyn FnMut(u64) + Send>;

struct CachedSector {
    audio: Vec<u8>,
    c2: [u8; C2_BYTES],
}

/// The simulated drive. Clones share one drive, so a test can look inside while the engine works.
#[derive(Clone)]
pub struct SimDrive {
    state: Arc<Mutex<State>>,
    clock: SimClock,
    max_transfer: usize,
}

struct State {
    spec: SimSpec,
    disc: Disc,
    clock: SimClock,
    speed: u16,
    locked: bool,
    ejected: bool,
    /// Raw address behind the last sector read from the disc.
    head: Option<i32>,
    commands: u64,
    timeout: Duration,
    /// Distance in samples between the wanted and the hit place.
    slip: i64,
    cache: HashMap<i32, CachedSector>,
    /// Addresses in the cache; the first one leaves next.
    cache_order: VecDeque<i32>,
    /// Passes of the head over each true sector.
    attempts: HashMap<i32, u32>,
    hangs: HashMap<usize, u32>,
    /// Events that already happened.
    events_done: usize,
    not_ready_until: u64,
    attention: bool,
    connected: bool,
    deliveries: BTreeMap<i32, Vec<Delivery>>,
    hook: Option<CommandHook>,
}

impl SimDrive {
    pub fn new(mut spec: SimSpec) -> Result<Self, SpecError> {
        if spec.drive.speeds.is_empty() || spec.drive.read_commands.is_empty() {
            return Err(SpecError::Invalid(
                "the drive needs a speed and a read command",
            ));
        }
        spec.events.sort_by_key(|event| event.after_commands);
        let clock = SimClock::default();
        let disc = Disc::new(&spec.disc, spec.seed)?;
        let max_transfer = spec.drive.max_transfer;
        let speed = spec.drive.speeds.iter().copied().max().unwrap_or(1);
        Ok(Self {
            state: Arc::new(Mutex::new(State {
                spec,
                disc,
                clock: clock.clone(),
                speed,
                locked: false,
                ejected: false,
                head: None,
                commands: 0,
                timeout: Duration::MAX,
                slip: 0,
                cache: HashMap::new(),
                cache_order: VecDeque::new(),
                attempts: HashMap::new(),
                hangs: HashMap::new(),
                events_done: 0,
                not_ready_until: 0,
                attention: false,
                connected: true,
                deliveries: BTreeMap::new(),
                hook: None,
            })),
            clock,
            max_transfer,
        })
    }

    pub fn from_toml(text: &str) -> Result<Self, SpecError> {
        Self::new(SimSpec::from_toml(text)?)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn clock(&self) -> SimClock {
        self.clock.clone()
    }

    /// The true content of the inserted disc.
    pub fn disc(&self) -> Disc {
        self.state().disc.clone()
    }

    pub fn is_locked(&self) -> bool {
        self.state().locked
    }

    pub fn is_ejected(&self) -> bool {
        self.state().ejected
    }

    pub fn speed(&self) -> Speed {
        Speed(self.state().speed)
    }

    /// Commands received so far.
    pub fn commands(&self) -> u64 {
        self.state().commands
    }

    /// Every delivery of a raw sector, in order.
    pub fn deliveries(&self, raw: Lba) -> Vec<Delivery> {
        self.state()
            .deliveries
            .get(&raw.0)
            .cloned()
            .unwrap_or_default()
    }

    /// Raw sectors handed out so far, repetitions included.
    pub fn delivered_sectors(&self) -> u64 {
        self.state()
            .deliveries
            .values()
            .map(|d| d.len() as u64)
            .sum()
    }

    /// Runs `hook` before each command, for example to press "cancel" at a chosen moment.
    pub fn on_command(&self, hook: impl FnMut(u64) + Send + 'static) {
        self.state().hook = Some(Box::new(hook));
    }
}

impl ScsiTransport for SimDrive {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: Data<'_>,
        timeout: Duration,
    ) -> Result<ScsiReply, TransportError> {
        command::check(cdb)?;
        let mut state = self.state();
        state.commands += 1;
        state.timeout = timeout;
        let number = state.commands;
        if let Some(mut hook) = state.hook.take() {
            hook(number);
            state.hook = Some(hook);
        }
        let before = self.clock.now();
        self.clock.advance(COMMAND_TIME);

        let mut out: &[u8] = &[];
        let mut room = 0;
        let mut buffer = None;
        match data {
            Data::None => {}
            Data::In(bytes) => {
                room = bytes.len();
                buffer = Some(bytes);
            }
            Data::Out(bytes) => out = bytes,
        }
        let (status, sense, answer) = match state.answer(cdb, out, room) {
            Ok(answer) => (Status::Good, Vec::new(), answer),
            Err(Failure::Transport(error)) => return Err(error),
            Err(Failure::Sense(sense)) => (Status::CheckCondition, sense.to_bytes(), Vec::new()),
        };
        let transferred = answer.len().min(room);
        if let Some(buffer) = buffer {
            buffer[..transferred].copy_from_slice(&answer[..transferred]);
        }
        Ok(ScsiReply {
            status,
            sense,
            transferred,
            duration: self.clock.now() - before,
        })
    }

    fn max_transfer(&self) -> usize {
        self.max_transfer
    }
}

fn be16(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn be32(bytes: &[u8]) -> i32 {
    i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn to_kb(speed: u16) -> u16 {
    (u32::from(speed) * 1764).div_ceil(10) as u16
}

impl State {
    fn answer(&mut self, cdb: &[u8], out: &[u8], room: usize) -> Result<Vec<u8>, Failure> {
        self.trigger_events()?;
        let needs_disc = !matches!(
            cdb[0],
            command::INQUIRY
                | command::REQUEST_SENSE
                | command::PREVENT_ALLOW
                | command::START_STOP_UNIT
                | command::MODE_SENSE_10
                | command::GET_CONFIGURATION
        );
        if self.ejected && needs_disc {
            return Err(NO_MEDIUM.into());
        }
        if needs_disc && self.commands < self.not_ready_until {
            return Err(BECOMING_READY.into());
        }
        if needs_disc && std::mem::take(&mut self.attention) {
            return Err(DISC_CHANGED.into());
        }
        match cdb[0] {
            command::TEST_UNIT_READY => Ok(Vec::new()),
            command::REQUEST_SENSE => Ok(Sense::default().to_bytes()),
            command::INQUIRY => Ok(self.inquiry()),
            command::PREVENT_ALLOW => {
                self.locked = cdb[4] & 1 != 0;
                Ok(Vec::new())
            }
            command::START_STOP_UNIT => {
                if cdb[4] & 0x02 != 0 && cdb[4] & 0x01 == 0 {
                    if self.locked {
                        // Medium removal prevented
                        return Err(sense(5, 0x53, 2).into());
                    }
                    self.ejected = true;
                }
                Ok(Vec::new())
            }
            command::MODE_SENSE_10 => Ok(self.capabilities()),
            command::GET_CONFIGURATION => Ok(self.cd_read_feature(cdb)),
            command::READ_TOC => match cdb[2] & 0x0F {
                0 => Ok(self.toc()),
                2 if self.spec.drive.full_toc => Ok(self.full_toc()),
                _ => Err(INVALID_FIELD.into()),
            },
            command::READ_SUB_CHANNEL => self.sub_channel(cdb),
            command::SET_CD_SPEED if self.spec.drive.set_cd_speed => {
                self.set_speed(be16(&cdb[2..4]));
                Ok(Vec::new())
            }
            command::SET_STREAMING => {
                if out.len() != 28 {
                    return Err(INVALID_FIELD.into());
                }
                let default = out[0] & 0x04 != 0;
                let kb = be32(&out[12..16]).clamp(0, 0xFFFF) as u16;
                self.set_speed(if default { 0xFFFF } else { kb });
                Ok(Vec::new())
            }
            command::READ_CD | command::READ_CD_MSF | command::READ_10 | command::READ_CD_DA => {
                self.read(cdb, room)
            }
            _ => Err(INVALID_COMMAND.into()),
        }
    }

    fn trigger_events(&mut self) -> Result<(), Failure> {
        while let Some(event) = self.spec.events.get(self.events_done) {
            if self.commands <= event.after_commands {
                break;
            }
            self.events_done += 1;
            match event.kind {
                EventKind::NotReady { commands } => {
                    self.not_ready_until = self.commands + commands;
                }
                EventKind::DiscChanged { seed } => {
                    self.attention = true;
                    self.cache.clear();
                    self.cache_order.clear();
                    self.head = None;
                    if let Some(seed) = seed {
                        // The same layout was accepted at the start.
                        if let Ok(disc) = Disc::new(&self.spec.disc, seed) {
                            self.disc = disc;
                        }
                    }
                }
                EventKind::Disconnected => self.connected = false,
            }
        }
        if self.connected {
            Ok(())
        } else {
            Err(Failure::Transport(TransportError::Disconnected))
        }
    }

    /// Commands that hang either finish late or run into the time limit of the caller.
    fn hang(&mut self, sectors: std::ops::Range<i32>) -> Result<(), Failure> {
        for (number, fault) in self.spec.faults.iter().enumerate() {
            let FaultKind::Hang { seconds, times } = fault.kind else {
                continue;
            };
            let touched = sectors.start < fault.to && fault.from < sectors.end;
            let used = self.hangs.entry(number).or_default();
            if !touched || !fault.is_active(self.speed) || *used >= times {
                continue;
            }
            *used += 1;
            let wait = Duration::from_secs_f64(seconds.max(0.0));
            self.clock.advance(wait.min(self.timeout));
            if wait >= self.timeout {
                self.head = None;
                return Err(Failure::Transport(TransportError::Timeout));
            }
        }
        Ok(())
    }

    fn inquiry(&self) -> Vec<u8> {
        let mut bytes = vec![b' '; 36];
        bytes[..8].copy_from_slice(&[0x05, 0x80, 0x05, 0x32, 31, 0, 0, 0]);
        let mut put = |at: usize, length: usize, text: &str| {
            for (slot, byte) in bytes[at..at + length].iter_mut().zip(text.bytes()) {
                *slot = byte;
            }
        };
        put(8, 8, &self.spec.drive.vendor);
        put(16, 16, &self.spec.drive.model);
        put(32, 4, &self.spec.drive.firmware);
        bytes
    }

    fn capabilities(&self) -> Vec<u8> {
        let mut bytes = vec![0u8; 8 + 32];
        bytes[..2].copy_from_slice(&38u16.to_be_bytes());
        let page = &mut bytes[8..];
        page[0] = command::PAGE_CAPABILITIES;
        page[1] = 30;
        let claims = &self.spec.drive.claims;
        let accurate = claims
            .accurate_stream
            .unwrap_or(self.spec.drive.jitter.max == 0);
        let c2 = claims.c2.unwrap_or(self.spec.drive.c2.supported);
        page[5] = 0x01 | u8::from(accurate) << 1 | u8::from(c2) << 4;
        let fastest = self.spec.drive.speeds.iter().copied().max().unwrap_or(1);
        page[8..10].copy_from_slice(&to_kb(fastest).to_be_bytes());
        page[14..16].copy_from_slice(&to_kb(self.speed).to_be_bytes());
        bytes
    }

    fn cd_read_feature(&self, cdb: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; 8];
        if be16(&cdb[2..4]) == command::FEATURE_CD_READ {
            let c2 = self.spec.drive.claims.c2;
            let c2 = c2.unwrap_or(self.spec.drive.c2.supported);
            bytes.extend([0, 0x1E, 0x0B, 4, u8::from(c2) << 1, 0, 0, 0]);
        }
        let length = bytes.len() as u32 - 4;
        bytes[..4].copy_from_slice(&length.to_be_bytes());
        bytes
    }

    fn toc(&self) -> Vec<u8> {
        let toc = self.disc.toc();
        let first = toc.tracks()[0].number;
        let last = toc.tracks()[toc.tracks().len() - 1].number;
        let mut bytes = vec![0, 0, first, last];
        let lead_out = toc.sessions().last().map_or(Lba(0), |s| s.lead_out);
        let entries = toc
            .tracks()
            .iter()
            .map(|track| (self.disc.place(track.start.0).0, track.number, track.start))
            .chain([(0, 0xAA, lead_out)]);
        for (control, number, start) in entries {
            bytes.extend([0, 0x10 | control, number, 0]);
            bytes.extend(start.0.to_be_bytes());
        }
        let length = bytes.len() as u16 - 2;
        bytes[..2].copy_from_slice(&length.to_be_bytes());
        bytes
    }

    fn full_toc(&self) -> Vec<u8> {
        let toc = self.disc.toc();
        let mut bytes = vec![0, 0, 1, toc.sessions().len() as u8];
        let mut entry = |session: u8, control: u8, point: u8, at: Lba| {
            let time = Msf::try_from(at).map_or([0; 3], |t| [t.minute(), t.second(), t.frame()]);
            bytes.extend([session, 0x10 | control, 0, point, 0, 0, 0, 0]);
            bytes.extend(time);
        };
        for session in toc.sessions() {
            entry(session.number, 0, 0xA2, session.lead_out);
            for track in toc.tracks().iter().filter(|t| t.session == session.number) {
                let control = self.disc.place(track.start.0).0;
                entry(session.number, control, track.number, track.start);
            }
        }
        let length = bytes.len() as u16 - 2;
        bytes[..2].copy_from_slice(&length.to_be_bytes());
        bytes
    }

    fn sub_channel(&mut self, cdb: &[u8]) -> Result<Vec<u8>, Failure> {
        let format = cdb[3];
        let mut bytes = vec![0u8; 24];
        bytes[3] = 20;
        bytes[4] = format;
        match format {
            1 => {
                bytes.truncate(16);
                bytes[3] = 12;
                let at = self.head.map_or(0, |head| head - 1) + self.spec.drive.position_ahead;
                let (control, track, index, relative) = self.disc.place(at);
                bytes[5..8].copy_from_slice(&[0x10 | control, track, index]);
                bytes[8..12].copy_from_slice(&at.to_be_bytes());
                bytes[12..16].copy_from_slice(&relative.to_be_bytes());
            }
            2 => {
                if let Some(mcn) = self.disc.mcn() {
                    bytes[8] = 0x80;
                    bytes[9..22].copy_from_slice(mcn.as_bytes());
                }
            }
            _ => {
                bytes[6] = cdb[6];
                let isrc = self
                    .wrong_isrc(self.head.unwrap_or(0))
                    .or_else(|| self.disc.isrc(cdb[6]).map(str::to_owned));
                if let Some(isrc) = isrc {
                    bytes[8] = 0x80;
                    bytes[9..21].copy_from_slice(isrc.as_bytes());
                }
            }
        }
        Ok(bytes)
    }

    /// The fastest speed that is not above the wish, else the slowest.
    fn set_speed(&mut self, kb: u16) {
        let speeds = &self.spec.drive.speeds;
        self.speed = speeds
            .iter()
            .copied()
            .filter(|&speed| to_kb(speed) <= kb)
            .max()
            .or(speeds.iter().copied().min())
            .unwrap_or(1);
    }

    fn read(&mut self, cdb: &[u8], room: usize) -> Result<Vec<u8>, Failure> {
        let (read_command, lba, count) = match cdb[0] {
            command::READ_CD => {
                let count = be32(&[0, cdb[6], cdb[7], cdb[8]]);
                (ReadCommand::ReadCd, be32(&cdb[2..6]), count)
            }
            command::READ_CD_MSF => {
                let time = |at: usize| {
                    Msf::new(cdb[at], cdb[at + 1], cdb[at + 2])
                        .map(|msf| msf.to_lba().0)
                        .map_err(|_| INVALID_FIELD)
                };
                let start = time(3)?;
                (ReadCommand::ReadCdMsf, start, time(6)? - start)
            }
            command::READ_10 => (
                ReadCommand::Read10,
                be32(&cdb[2..6]),
                i32::from(be16(&cdb[7..9])),
            ),
            _ => (ReadCommand::ReadCdDa, be32(&cdb[2..6]), be32(&cdb[6..10])),
        };
        if !self.spec.drive.read_commands.contains(&read_command) {
            return Err(INVALID_COMMAND.into());
        }
        let mmc = matches!(read_command, ReadCommand::ReadCd | ReadCommand::ReadCdMsf);
        let (want_c2, want_q) = (mmc && cdb[9] & 0x06 == 0x02, mmc && cdb[10] & 0x07 == 0x02);
        let sector_bytes =
            SECTOR_BYTES + if want_c2 { C2_BYTES } else { 0 } + if want_q { Q_BYTES } else { 0 };
        if count < 0 || count as usize * sector_bytes > room.min(self.spec.drive.max_transfer) {
            return Err(INVALID_FIELD.into());
        }
        if want_c2 && !self.spec.drive.c2.supported {
            return Err(INVALID_FIELD.into());
        }
        self.hang(lba..lba + count)?;
        if self.head == Some(lba) && self.spec.drive.jitter.every_command {
            self.slip = self.miss();
        }
        let mut passes = HashMap::new();
        let mut bytes = Vec::with_capacity(count as usize * sector_bytes);
        for raw in lba..lba + count {
            let from_cache = self.cache.contains_key(&raw);
            if from_cache {
                self.clock.advance(Duration::from_micros(u64::from(
                    self.spec.drive.cache.answer_us,
                )));
                if self.spec.drive.cache.replacement == Replacement::LeastRecentlyUsed {
                    self.cache_order.retain(|&other| other != raw);
                    self.cache_order.push_back(raw);
                }
            } else {
                let (audio, c2) = self.sector(raw, &mut passes)?;
                self.remember(raw, CachedSector { audio, c2 });
            }
            let delivery = Delivery {
                command: self.commands,
                from_cache,
            };
            self.deliveries.entry(raw).or_default().push(delivery);
            let sector = &self.cache[&raw];
            bytes.extend_from_slice(&sector.audio);
            if want_c2 {
                bytes.extend_from_slice(&sector.c2);
            }
            if want_q {
                bytes.extend(self.q(raw));
            }
            self.trim_cache();
        }
        self.clock.advance(BUS_TIME_PER_SECTOR * count as u32);
        Ok(bytes)
    }

    fn remember(&mut self, raw: i32, sector: CachedSector) {
        self.cache.insert(raw, sector);
        self.cache_order.push_back(raw);
    }

    fn trim_cache(&mut self) {
        while self.cache_order.len() > self.spec.drive.cache.sectors as usize {
            if let Some(oldest) = self.cache_order.pop_front() {
                self.cache.remove(&oldest);
            }
        }
    }

    fn miss(&self) -> i64 {
        let jitter = self.spec.drive.jitter;
        let mut rng = SplitMix64::keyed(self.spec.seed ^ 0x717E, &[self.commands]);
        if !rng.chance(jitter.rate) {
            return 0;
        }
        rng.between(-i64::from(jitter.max), i64::from(jitter.max))
    }

    fn wrong_isrc(&self, raw: i32) -> Option<String> {
        self.spec.faults.iter().find_map(|fault| match &fault.kind {
            FaultKind::WrongIsrc { code, rate } if fault.range().contains(&raw) => {
                SplitMix64::keyed(self.spec.seed ^ 0x15AC, &[raw as u64, self.commands])
                    .chance(*rate)
                    .then(|| code.clone())
            }
            _ => None,
        })
    }

    /// Q data of a raw sector, with their own faults.
    fn q(&self, raw: i32) -> [u8; Q_BYTES] {
        let mut q = self.disc.q(raw + self.spec.drive.q_shift);
        if q[0] & 0x0F == 3 {
            if let Some(code) = self.wrong_isrc(raw) {
                q[1..9].fill(0);
                pack_isrc(&code, &mut q[1..9]);
                seal_q(&mut q);
            }
        }
        for (number, fault) in self.spec.faults.iter().enumerate() {
            if !fault.range().contains(&raw) || !fault.is_active(self.speed) {
                continue;
            }
            let keys = [number as u64, raw as u64, self.commands];
            let mut rng = SplitMix64::keyed(self.spec.seed ^ 0x9C, &keys);
            match fault.kind {
                FaultKind::QCrc { rate } if rng.chance(rate) => {
                    q[1 + rng.below(9) as usize] ^= 1 << rng.below(8);
                }
                FaultKind::QAddress { shift, rate } if q[0] & 0x0F == 1 && rng.chance(rate) => {
                    q[7..10].copy_from_slice(&time(raw + shift + 150));
                    seal_q(&mut q);
                }
                _ => {}
            }
        }
        q
    }

    /// Reads one raw sector from the disc and moves head and clock. `passes` holds the true sectors
    /// this command already ran over.
    fn sector(
        &mut self,
        raw: i32,
        passes: &mut HashMap<i32, Pass>,
    ) -> Result<(Vec<u8>, [u8; C2_BYTES]), Failure> {
        let beyond = if raw < 0 {
            Some(self.spec.drive.overread_in)
        } else if self.disc.lead_out_before(raw).is_some() {
            Some(self.spec.drive.overread_out)
        } else {
            None
        };
        if beyond == Some(Overread::Refuse) {
            return Err(OUT_OF_RANGE.into());
        }
        if self.disc.is_data(raw) {
            return Err(WRONG_TRACK_MODE.into());
        }
        if self.head != Some(raw) {
            let mut rng = SplitMix64::keyed(self.spec.seed, &[self.commands]);
            let seek = u64::from(self.spec.drive.seek_ms) * 1000;
            self.clock
                .advance(Duration::from_micros(seek / 2 + rng.below(seek + 1)));
            self.slip = self.miss();
        }
        self.head = Some(raw + 1);
        self.clock.advance(Speed(self.speed).disc_time(1));
        if beyond == Some(Overread::Silence) {
            return Ok((vec![0; SECTOR_BYTES], [0; C2_BYTES]));
        }

        let per_sector = SAMPLES_PER_SECTOR as i64;
        let start = i64::from(raw) * per_sector - i64::from(self.spec.drive.offset) + self.slip;
        let first = start.div_euclid(per_sector) as i32;
        let skip = start.rem_euclid(per_sector) as usize * BYTES_PER_SAMPLE;
        let mut audio = Vec::with_capacity(2 * SECTOR_BYTES);
        let mut c2 = [0u8; C2_BYTES];
        let parts = [(first, 0), (first + 1, SECTOR_BYTES)];
        for &(sector, at) in &parts[..if skip == 0 { 1 } else { 2 }] {
            let pass = self.pass_over(raw, sector, passes)?;
            audio.extend_from_slice(&pass.data);
            for position in 0..SECTOR_BYTES {
                let target = (at + position).wrapping_sub(skip);
                if target < SECTOR_BYTES && pass.c2[position / 8] & (0x80 >> (position % 8)) != 0 {
                    c2[target / 8] |= 0x80 >> (target % 8);
                }
            }
        }
        audio.drain(..skip);
        audio.truncate(SECTOR_BYTES);
        Ok((audio, c2))
    }

    fn pass_over(
        &mut self,
        raw: i32,
        sector: i32,
        passes: &mut HashMap<i32, Pass>,
    ) -> Result<Pass, Failure> {
        if let Some(pass) = passes.get(&sector) {
            return Ok(pass.clone());
        }
        let attempt = self.attempts.entry(sector).or_default();
        *attempt += 1;
        let conditions = Conditions {
            seed: self.spec.seed,
            sector,
            attempt: *attempt,
            speed: self.speed,
            c2: self.spec.drive.c2,
        };
        match faults::pass(&self.spec.faults, self.disc.sector(sector), &conditions) {
            Ok(pass) => {
                passes.insert(sector, pass.clone());
                Ok(pass)
            }
            Err(gave_up) => {
                self.head = None;
                let delay = Duration::from_millis(gave_up.delay_ms);
                if delay >= self.timeout {
                    self.clock.advance(self.timeout);
                    return Err(Failure::Transport(TransportError::Timeout));
                }
                self.clock.advance(delay);
                Err(Sense {
                    information: Some(raw as u32),
                    ..READ_ERROR
                }
                .into())
            }
        }
    }
}
