//! Faults of the disc and quirks of the drive (kernel-spec 11).

use std::ops::Range;

use copycraft_core::{SplitMix64, C2_BYTES, SECTOR_BYTES};
use serde::{Deserialize, Serialize};

/// Damage to a range of sectors. Sectors are true positions on the disc; for faults of the Q
/// channel they are the addresses the drive was asked for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fault {
    pub from: i32,
    /// Exclusive.
    pub to: i32,
    /// Absent at or below this speed.
    #[serde(default)]
    pub above_speed: Option<u16>,
    /// C2 never notices this fault.
    #[serde(default)]
    pub silent: bool,
    /// Damages only what lies in one direction. Not for faults of the Q channel or of commands.
    #[serde(default)]
    pub stroke: Option<Stroke>,
    #[serde(flatten)]
    pub kind: FaultKind,
}

/// A straight stroke from the inside to the outside. A real disc is one long spiral, so the stroke
/// is met once per turn.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    /// Direction in degrees. Sector 0 begins at 0.
    pub angle: f64,
    pub width_mm: f64,
}

impl Stroke {
    /// Metres per second and metres between two turns, both within the standard, and where the
    /// program area begins.
    const SPEED: f64 = 1.3;
    const PITCH: f64 = 1.6e-6;
    const INNER: f64 = 0.025;

    /// Turns from the start of the disc to a place in the spiral, and the radius there.
    fn turns(sector: f64) -> (f64, f64) {
        let length = sector / 75.0 * Self::SPEED;
        let radius = (Self::INNER.powi(2) + length * Self::PITCH / std::f64::consts::PI).sqrt();
        ((radius - Self::INNER) / Self::PITCH, radius)
    }

    pub fn hits(&self, sector: i32) -> bool {
        let (start, radius) = Self::turns(f64::from(sector.max(0)));
        let (end, _) = Self::turns(f64::from(sector.max(0)) + 1.0);
        let half = self.width_mm / 1000.0 / (std::f64::consts::TAU * radius) / 2.0;
        // Of all turns, the first whose stroke ends behind the start of the sector.
        let middle = self.angle / 360.0;
        let turn = (start - middle - half).ceil();
        turn + middle - half < end
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FaultKind {
    /// Every reading has other wrong bytes. `rate` is the share of wrong bytes, `burst` the length
    /// of each run of them.
    Flaky {
        rate: f64,
        #[serde(default = "one")]
        burst: u32,
    },
    /// The same `bytes` wrong bytes in every reading.
    Stuck {
        #[serde(default = "one")]
        bytes: u32,
    },
    /// Right only in the share `correct` of all readings. Otherwise `bytes` wrong bytes, always the
    /// same unless `varying`.
    Rare {
        correct: f64,
        #[serde(default = "one")]
        bytes: u32,
        #[serde(default)]
        varying: bool,
    },
    /// The drive gives up after `delay_ms`, forever or until the given attempt.
    Unreadable {
        #[serde(default)]
        until_attempt: Option<u32>,
        #[serde(default = "one_second")]
        delay_ms: u64,
    },
    /// A command that touches the range hangs for `seconds`, the first `times` times.
    Hang {
        seconds: f64,
        #[serde(default = "one")]
        times: u32,
    },
    /// Q data with a wrong checksum.
    QCrc { rate: f64 },
    /// Q data that name a wrong address, with a valid checksum.
    QAddress { shift: i32, rate: f64 },
    /// Q data and READ SUB-CHANNEL name another ISRC.
    WrongIsrc { code: String, rate: f64 },
}

fn one() -> u32 {
    1
}

fn one_second() -> u64 {
    1000
}

/// What the C2 pointers of a drive are worth.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct C2Spec {
    /// The drive accepts requests for C2.
    pub supported: bool,
    /// Share of wrong bytes that are reported. 0 is a dead C2.
    pub hit: f64,
    /// Share of good sector readings with a false report.
    pub false_alarm: f64,
    /// Reports point this many bytes behind the wrong byte.
    pub shift: i32,
}

impl Default for C2Spec {
    fn default() -> Self {
        Self {
            supported: true,
            hit: 1.0,
            false_alarm: 0.0,
            shift: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Replacement {
    /// The oldest sector leaves first.
    #[default]
    Ring,
    /// The sector that was not used for the longest time leaves first.
    LeastRecentlyUsed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CacheSpec {
    pub sectors: u32,
    pub replacement: Replacement,
    /// Extra time per sector from the cache.
    pub answer_us: u32,
}

/// The drive misses its target by up to `max` samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct JitterSpec {
    pub max: u32,
    /// Share of commands that miss.
    pub rate: f64,
    /// Also when a command continues where the last one ended.
    pub every_command: bool,
}

/// Something that happens once, after so many commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub after_commands: u64,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    /// Not ready for the next `commands` commands.
    NotReady {
        commands: u64,
    },
    /// The drive reports a new disc. With `seed` its content differs, the layout stays.
    DiscChanged {
        #[serde(default)]
        seed: Option<u64>,
    },
    Disconnected,
}

/// What the drive claims, where that differs from the truth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Claims {
    pub accurate_stream: Option<bool>,
    pub c2: Option<bool>,
}

/// One pass of the head over a true sector.
#[derive(Clone)]
pub(crate) struct Pass {
    pub data: [u8; SECTOR_BYTES],
    pub c2: [u8; C2_BYTES],
}

/// Reading failed after this time.
pub(crate) struct GaveUp {
    pub delay_ms: u64,
}

pub(crate) struct Conditions {
    pub seed: u64,
    pub sector: i32,
    /// Number of passes over this sector so far, starting with 1.
    pub attempt: u32,
    pub speed: u16,
    pub c2: C2Spec,
}

impl Fault {
    pub(crate) fn range(&self) -> Range<i32> {
        self.from..self.to
    }

    pub(crate) fn is_active(&self, speed: u16) -> bool {
        self.above_speed.is_none_or(|limit| speed > limit)
    }
}

/// Applies all faults to the true content of a sector.
pub(crate) fn pass(
    faults: &[Fault],
    truth: [u8; SECTOR_BYTES],
    at: &Conditions,
) -> Result<Pass, GaveUp> {
    let mut data = truth;
    let mut noticed = [false; SECTOR_BYTES];
    let rng = |number: usize, attempt: u32| {
        let keys = [number as u64, at.sector as u64, u64::from(attempt)];
        SplitMix64::keyed(at.seed ^ 0xFA_0175, &keys)
    };
    for (number, fault) in faults.iter().enumerate() {
        let missed = fault.stroke.is_some_and(|stroke| !stroke.hits(at.sector));
        if missed || !fault.range().contains(&at.sector) || !fault.is_active(at.speed) {
            continue;
        }
        // Attempt 0 never happens on the disc: it keys everything that stays the same.
        let mut moving = rng(number, at.attempt);
        let mut fixed = rng(number, 0);
        let mut spoil = |rng: &mut SplitMix64, position: usize| {
            data[position] ^= 1 + rng.below(255) as u8;
            noticed[position] = !fault.silent;
        };
        match &fault.kind {
            FaultKind::Flaky { rate, burst } => {
                let burst = (*burst).max(1) as usize;
                for start in 0..SECTOR_BYTES {
                    if moving.chance(rate / burst as f64) {
                        for position in start..(start + burst).min(SECTOR_BYTES) {
                            spoil(&mut moving, position);
                        }
                    }
                }
            }
            FaultKind::Stuck { bytes } => {
                for _ in 0..*bytes {
                    let position = fixed.below(SECTOR_BYTES as u64) as usize;
                    spoil(&mut fixed, position);
                }
            }
            FaultKind::Rare {
                correct,
                bytes,
                varying,
            } => {
                if !moving.chance(*correct) {
                    let source = if *varying { &mut moving } else { &mut fixed };
                    for _ in 0..*bytes {
                        let position = source.below(SECTOR_BYTES as u64) as usize;
                        spoil(source, position);
                    }
                }
            }
            FaultKind::Unreadable {
                until_attempt,
                delay_ms,
            } => {
                if until_attempt.is_none_or(|last| at.attempt < last) {
                    return Err(GaveUp {
                        delay_ms: *delay_ms,
                    });
                }
            }
            FaultKind::Hang { .. }
            | FaultKind::QCrc { .. }
            | FaultKind::QAddress { .. }
            | FaultKind::WrongIsrc { .. } => {}
        }
    }
    Ok(Pass {
        c2: pointers(&truth, &data, &noticed, at),
        data,
    })
}

fn pointers(
    truth: &[u8; SECTOR_BYTES],
    data: &[u8; SECTOR_BYTES],
    noticed: &[bool; SECTOR_BYTES],
    at: &Conditions,
) -> [u8; C2_BYTES] {
    let mut pointers = [0u8; C2_BYTES];
    let keys = [at.sector as u64, u64::from(at.attempt)];
    let mut rng = SplitMix64::keyed(at.seed ^ 0xC2, &keys);
    let mut mark = |position: usize| pointers[position / 8] |= 0x80 >> (position % 8);
    for position in 0..SECTOR_BYTES {
        if noticed[position] && truth[position] != data[position] && rng.chance(at.c2.hit) {
            let shifted = position as i64 + i64::from(at.c2.shift);
            mark(shifted.rem_euclid(SECTOR_BYTES as i64) as usize);
        }
    }
    if at.c2.false_alarm > 0.0 && rng.chance(at.c2.false_alarm) {
        let start = rng.below(SECTOR_BYTES as u64 - 16) as usize;
        (start..start + 16).for_each(&mut mark);
    }
    pointers
}
