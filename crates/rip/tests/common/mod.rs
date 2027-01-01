//! A simulated disc and drive, ready to rip.
#![allow(dead_code)]

pub mod rounds;

use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use copycraft_core::{Confidence, Lba, RipParams, SECTOR_BYTES};
use copycraft_drive::{C2Trust, Clock, DriveProfile, MmcDrive, Speed, Timeouts};
use copycraft_drive_sim::{Disc, SimDrive, SimSpec};
use copycraft_rip::{
    resume, rip, CancelToken, Event, EventLog, MemoryStorage, ParityAnswer, ParityPlace, Patch,
    RepairOffer, RepairRequest, RipJob, RipOutcome, RipParts, SavedRip, SectorStorage, State,
    TimedEvent, TrackCheck, TrackVerdict, Verifier, VerifyRequest,
};

/// Two tracks with a pause, about 1200 sectors.
pub const TWO_TRACKS: &str = r#"
seed = 11
[disc]
outside = "noise"
[[disc.tracks]]
sectors = 600
[[disc.tracks]]
pregap = 100
sectors = 500
"#;

pub fn spec(text: &str) -> SimSpec {
    SimSpec::from_toml(text).unwrap_or_else(|error| panic!("{error}\n{text}"))
}

/// The profile a perfect measurement of the simulated drive would give.
pub fn true_profile(spec: &SimSpec) -> DriveProfile {
    let drive = &spec.drive;
    DriveProfile {
        accurate_stream: drive.jitter.max == 0,
        cache_sectors: Some(drive.cache.sectors),
        c2: match drive.c2 {
            c2 if !c2.supported => C2Trust::None,
            c2 if c2.hit >= 0.95 && c2.shift == 0 => C2Trust::Trusted,
            _ => C2Trust::Untrusted,
        },
        offset: Some(drive.offset),
        overread_in: drive.overread_in == copycraft_drive_sim::Overread::Data,
        overread_out: drive.overread_out == copycraft_drive_sim::Overread::Data,
        q_shift: drive.q_shift,
        speeds: drive.speeds.iter().copied().map(Speed).collect(),
        ..DriveProfile::default()
    }
}

pub struct Run {
    pub outcome: RipOutcome,
    pub events: EventLog,
    pub sim: SimDrive,
    pub disc: Disc,
    /// The simulated drive misses the place by up to so many samples.
    pub jitter: i32,
}

pub struct Bench {
    pub spec: SimSpec,
    pub job: RipJob,
    pub cancel: CancelToken,
}

impl Bench {
    pub fn new(text: &str) -> Self {
        Self::from_spec(spec(text))
    }

    pub fn from_spec(spec: SimSpec) -> Self {
        let job = RipJob {
            profile: true_profile(&spec),
            seed: spec.seed,
            // Tests of the audio path count commands and readings.
            structure: false,
            ..RipJob::default()
        };
        Self {
            spec,
            job,
            cancel: CancelToken::default(),
        }
    }

    pub fn sim(&self) -> SimDrive {
        SimDrive::new(self.spec.clone()).unwrap()
    }

    pub fn run(&self, verifier: &mut dyn Verifier) -> Run {
        self.run_on(self.sim(), verifier)
    }

    pub fn run_on(&self, sim: SimDrive, verifier: &mut dyn Verifier) -> Run {
        let mut drive = MmcDrive::new(sim.clone(), Timeouts::from(&RipParams::default()));
        let mut events = EventLog::default();
        let clock = sim.clock();
        let disc = sim.disc();
        let outcome = rip(
            &self.job,
            RipParts {
                drive: &mut drive,
                clock: &clock,
                verifier,
                sink: &mut events,
                cancel: &self.cancel,
                storage: Box::new(MemoryStorage::default()),
            },
        );
        Run {
            outcome,
            events,
            sim,
            disc,
            jitter: self.spec.drive.jitter.max as i32,
        }
    }
}

impl Run {
    pub fn first(&self) -> i32 {
        self.outcome.report.tracks[0].range.start.0
    }

    pub fn end(&self) -> i32 {
        self.outcome.report.tracks.last().unwrap().range.end.0
    }

    pub fn sectors(&self) -> Vec<i32> {
        self.outcome
            .report
            .tracks
            .iter()
            .flat_map(|track| track.range.start.0..track.range.end.0)
            .collect()
    }

    /// Sectors whose result differs from the disc.
    pub fn wrong(&mut self) -> Vec<i32> {
        let sectors = self.sectors();
        sectors
            .into_iter()
            .filter(|&lba| self.outcome.sector(Lba(lba)).unwrap() != self.disc.sector(lba))
            .collect()
    }

    pub fn confidence(&self, lba: i32) -> Confidence {
        self.outcome
            .report
            .grades
            .iter()
            .find(|range| (range.from.0..range.to.0).contains(&lba))
            .map(|range| range.confidence)
            .unwrap()
    }

    /// Counted readings never outnumber what really came from the disc.
    pub fn assert_from_the_disc(&self) {
        let offset = self.outcome.report.profile.offset.unwrap_or(0);
        for lba in self.sectors() {
            let counted = self.outcome.reading_count(Lba(lba));
            // Only what the sector needs wherever the drive lands: a miss can spare it a neighbour.
            let first = (offset + self.jitter).div_euclid(588);
            let last = (offset + 587 - self.jitter).div_euclid(588);
            for raw in first..=last {
                if lba + raw >= self.end() || lba + raw < 0 {
                    // Beyond the edge there is only padding.
                    continue;
                }
                let real = self.sim.deliveries(Lba(lba + raw));
                let real = real.iter().filter(|d| !d.from_cache).count();
                assert!(
                    counted <= real,
                    "sector {lba}: {counted} counted, {real} real"
                );
            }
        }
    }

    pub fn with(&self, confidence: Confidence) -> Vec<i32> {
        self.sectors()
            .into_iter()
            .filter(|&lba| self.confidence(lba) == confidence)
            .collect()
    }
}

/// A database that knows the true disc. Like CTDB it does not cover the first and last ten sectors.
pub struct Oracle {
    pub disc: Disc,
    pub count: u32,
}

pub const UNCOVERED: i32 = 10;

impl Oracle {
    pub fn new(disc: Disc) -> Self {
        Self { disc, count: 5 }
    }
}

impl Verifier for Oracle {
    fn verify(&mut self, request: VerifyRequest<'_>) -> Vec<TrackCheck> {
        let extent = request.toc.audio_extents()[0];
        let first = request.toc.track_range(extent.first_track).unwrap().start;
        let covered = first + UNCOVERED..extent.end - UNCOVERED;
        request
            .tracks
            .iter()
            .map(|&track| {
                let range = request.toc.track_range(track).unwrap();
                let part = range.start.max(covered.start)..range.end.min(covered.end);
                let equal = (part.start.0..part.end.0)
                    .all(|lba| request.audio.sector(Lba(lba)) == self.disc.sector(lba));
                let source = "oracle".to_owned();
                TrackCheck {
                    track,
                    verdict: if equal {
                        TrackVerdict::Match {
                            source,
                            count: self.count,
                        }
                    } else {
                        TrackVerdict::Mismatch { source }
                    },
                    covered: part,
                }
            })
            .collect()
    }
}

/// A database that takes the disc at any shift, but the same for all tracks. Like CTDB.
pub struct AnyShift(pub Disc);

/// Sectors at the end of the shifted tracks nobody vouches for.
pub const SHIFT_EDGE: i32 = 2;

impl Verifier for AnyShift {
    fn verify(&mut self, request: VerifyRequest<'_>) -> Vec<TrackCheck> {
        let mut found = Vec::new();
        for &track in request.tracks {
            let range = request.toc.track_range(track).unwrap();
            let covered = range.start + SHIFT_EDGE..range.end - SHIFT_EDGE;
            let audio: Vec<u8> = (covered.start.0..covered.end.0)
                .flat_map(|lba| request.audio.sector(Lba(lba)))
                .collect();
            let start = i64::from(covered.start.0) * 588 - 588;
            let truth = self.0.samples(start, audio.len() / 4 + 1176);
            let shift = (0..=1176).find(|&at| truth[at * 4..][..audio.len()] == audio);
            found.push((track, covered, shift));
        }
        let votes = |wanted| {
            found
                .iter()
                .filter(|(_, _, shift)| *shift == wanted)
                .count()
        };
        let shifts = found
            .iter()
            .map(|(_, _, shift)| *shift)
            .filter(Option::is_some);
        let best = shifts.max_by_key(|shift| votes(*shift)).flatten();
        let checks = found.iter().map(|(track, covered, shift)| {
            let source = "any shift".to_owned();
            TrackCheck {
                track: *track,
                verdict: if best.is_some() && *shift == best {
                    TrackVerdict::Match { source, count: 5 }
                } else {
                    TrackVerdict::Mismatch { source }
                },
                covered: covered.clone(),
            }
        });
        checks.collect()
    }
}

pub const SILENT_SECTOR: [u8; SECTOR_BYTES] = [0; SECTOR_BYTES];

/// [`Oracle`] with parity data for the whole disc, like CTDB.
pub struct ParityOracle {
    pub oracle: Oracle,
    /// So many wrong sectors can be repaired; twice as many if all of them are known.
    pub capacity: usize,
    /// The repair is offered with one wrong byte.
    pub faulty: bool,
    pub asked: Vec<&'static str>,
}

impl ParityOracle {
    pub fn new(disc: Disc, capacity: usize) -> Self {
        Self {
            oracle: Oracle::new(disc),
            capacity,
            faulty: false,
            asked: Vec::new(),
        }
    }

    fn wrong(&self, request: &mut VerifyRequest<'_>) -> Vec<Lba> {
        let end = request.toc.audio_extents()[0].end.0;
        (UNCOVERED..end - UNCOVERED)
            .map(Lba)
            .filter(|&lba| request.audio.sector(lba) != self.oracle.disc.sector(lba.0))
            .collect()
    }
}

impl Verifier for ParityOracle {
    fn verify(&mut self, request: VerifyRequest<'_>) -> Vec<TrackCheck> {
        self.oracle.verify(request)
    }

    fn locate(&mut self, mut request: VerifyRequest<'_>) -> Option<ParityAnswer> {
        self.asked.push("locate");
        let wrong = self.wrong(&mut request);
        (wrong.len() <= self.capacity).then(|| ParityAnswer {
            count: self.oracle.count,
            places: wrong
                .into_iter()
                .map(|sector| ParityPlace {
                    sector,
                    crc32: crc32fast::hash(&self.oracle.disc.sector(sector.0)),
                })
                .collect(),
        })
    }

    fn repair(&mut self, mut request: RepairRequest<'_>) -> Option<RepairOffer> {
        let known = !request.doubtful.is_empty();
        self.asked
            .push(if known { "repair known" } else { "repair" });
        let wrong = self.wrong(&mut request.audio);
        let unknown = (wrong.iter())
            .filter(|lba| !request.doubtful.contains(lba))
            .count();
        if wrong.is_empty() || wrong.len() + unknown > 2 * self.capacity {
            return None;
        }
        let mut patches: Vec<Patch> = wrong
            .into_iter()
            .map(|sector| Patch {
                sector,
                data: Box::new(self.oracle.disc.sector(sector.0)),
            })
            .collect();
        if self.faulty {
            patches[0].data[7] ^= 1;
        }
        Some(RepairOffer {
            source: "oracle".into(),
            count: self.oracle.count,
            patches,
        })
    }
}

/// A disk that outlasts the program. Clones are the same one.
#[derive(Clone, Default)]
pub struct Disk(pub Arc<Mutex<DiskContent>>);

#[derive(Default)]
pub struct DiskContent {
    pub audio: MemoryStorage,
    pub state: Option<Vec<u8>>,
    /// The program is gone: nothing arrives any more.
    pub dead: bool,
    pub saves: u32,
    /// Whoever strikes only cancels.
    pub patient: bool,
}

impl Disk {
    pub fn patient() -> Self {
        let disk = Self::default();
        disk.0.lock().unwrap().patient = true;
        disk
    }

    pub fn saved(&self) -> SavedRip {
        let content = self.0.lock().unwrap();
        let state = content.state.as_ref().expect("nothing was saved");
        SavedRip::read(&mut state.as_slice()).unwrap()
    }
}

impl SectorStorage for Disk {
    fn write(&mut self, index: usize, sector: &[u8; SECTOR_BYTES]) -> io::Result<()> {
        let mut content = self.0.lock().unwrap();
        if content.dead {
            return Ok(());
        }
        content.audio.write(index, sector)
    }

    fn read(&mut self, index: usize, sector: &mut [u8; SECTOR_BYTES]) -> io::Result<()> {
        self.0.lock().unwrap().audio.read(index, sector)
    }

    fn is_lasting(&self) -> bool {
        true
    }

    fn save_state(&mut self, state: &[u8]) -> io::Result<()> {
        let mut content = self.0.lock().unwrap();
        if !content.dead {
            content.state = Some(state.to_owned());
            content.saves += 1;
        }
        Ok(())
    }
}

impl Bench {
    /// Runs or resumes the rip on `disk`. When `strike` says so, the program is killed.
    pub fn run_until(
        &self,
        sim: &SimDrive,
        disk: &Disk,
        verifier: &mut dyn Verifier,
        saved: Option<&SavedRip>,
        strike: &mut dyn FnMut(&TimedEvent) -> bool,
    ) -> Run {
        let mut drive = MmcDrive::new(sim.clone(), Timeouts::from(&RipParams::default()));
        let clock = sim.clock();
        let cancel = CancelToken::default();
        let mut events = Vec::new();
        let mut sink = |event: &TimedEvent| {
            events.push(event.clone());
            if strike(event) {
                let mut content = disk.0.lock().unwrap();
                content.dead = !content.patient;
                cancel.cancel();
            }
        };
        let parts = RipParts {
            drive: &mut drive,
            clock: &clock,
            verifier,
            sink: &mut sink,
            cancel: &cancel,
            storage: Box::new(disk.clone()),
        };
        let outcome = match saved {
            Some(saved) => resume(saved, parts),
            None => rip(&self.job, parts),
        };
        disk.0.lock().unwrap().dead = false;
        Run {
            outcome,
            events: EventLog(events),
            sim: sim.clone(),
            disc: sim.disc(),
            jitter: self.spec.drive.jitter.max as i32,
        }
    }
}

/// Presses "cancel" as soon as the rip enters `state`. Also tells how long it then took.
pub fn run_and_cancel_in(
    bench: &Bench,
    sim: SimDrive,
    verifier: &mut dyn Verifier,
    state: State,
) -> (Run, Duration) {
    run_and_press_in(bench, sim, verifier, state, CancelToken::cancel)
}

/// The same for any button.
pub fn run_and_press_in(
    bench: &Bench,
    sim: SimDrive,
    verifier: &mut dyn Verifier,
    state: State,
    press: fn(&CancelToken),
) -> (Run, Duration) {
    let mut drive = MmcDrive::new(sim.clone(), Timeouts::from(&RipParams::default()));
    let clock = sim.clock();
    let disc = sim.disc();
    let mut events = Vec::new();
    let mut pressed = None;
    let mut sink = |event: &TimedEvent| {
        events.push(event.clone());
        if event.event == (Event::StateChanged { state }) {
            press(&bench.cancel);
            pressed.get_or_insert(clock.now());
        }
    };
    let outcome = rip(
        &bench.job,
        RipParts {
            drive: &mut drive,
            clock: &clock,
            verifier,
            sink: &mut sink,
            cancel: &bench.cancel,
            storage: Box::new(MemoryStorage::default()),
        },
    );
    let waited = clock.now() - pressed.expect("the state was never entered");
    let events = EventLog(events);
    let run = Run {
        outcome,
        events,
        sim,
        disc,
        jitter: bench.spec.drive.jitter.max as i32,
    };
    (run, waited)
}
