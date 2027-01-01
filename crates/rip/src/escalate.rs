//! What to do about a disc that did not turn out right (kernel-spec 8.1).

use std::{collections::BTreeMap, ops::Range, time::Duration};

use copycraft_core::{Lba, TrackKind, SECTOR_BYTES};
use copycraft_drive::Speed;
use serde::{Deserialize, Serialize};

use crate::{
    engine::Engine,
    passes::Pass,
    readings::ResultReader,
    session::Stop,
    windows::{as_ranges, cluster},
    Event, Patch, RepairOrder, RepairRequest, Reread, State, Suspicion, TrackVerdict,
    VerifyRequest, Warning,
};

/// The remedies, in the only order in which they are used. Each is used at most once, but a repair
/// may also be tried before all of them (`RepairOrder::First`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Remedy {
    /// Read suspicious sectors again at half speed.
    Reread,
    /// Ask the parity data of the database for the places of errors.
    AskParity,
    /// Read these places at another speed.
    ReadPlaces,
    /// Let the parity data correct the audio.
    Repair,
    /// Nothing is left to do with this drive.
    OtherDrive,
}

/// A run of changed bytes within a sector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteChange {
    pub offset: u16,
    /// Hexadecimal.
    pub was: String,
    pub now: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn changes(was: &[u8; SECTOR_BYTES], now: &[u8; SECTOR_BYTES]) -> Vec<ByteChange> {
    let differing = (0..SECTOR_BYTES).filter(|&n| was[n] != now[n]);
    as_ranges(differing.map(|n| n as i32))
        .into_iter()
        .map(|run| {
            let run = run.start as usize..run.end as usize;
            ByteChange {
                offset: run.start as u16,
                was: hex(&was[run.clone()]),
                now: hex(&now[run]),
            }
        })
        .collect()
}

impl Engine<'_> {
    /// One remedy after the other until the disc is right or nothing is left.
    pub(crate) fn escalate(&mut self) -> Result<(), Stop> {
        // Sectors the parity data blame, with the checksum of what belongs there.
        let mut places = BTreeMap::new();
        for remedy in [
            Remedy::Reread,
            Remedy::AskParity,
            Remedy::ReadPlaces,
            Remedy::Repair,
            Remedy::OtherDrive,
        ] {
            let troubled = self.troubled_sectors()?;
            if troubled.is_empty() && !self.is_contradicted() {
                break;
            }
            self.session.enter(State::Escalate);
            self.session.check_cancel()?;
            match remedy {
                Remedy::Reread => self.reread()?,
                Remedy::AskParity => places = self.ask_parity()?,
                Remedy::ReadPlaces => self.read_places(&places)?,
                Remedy::Repair => self.repair()?,
                Remedy::OtherDrive => self.announce(remedy, troubled.len()),
            }
        }
        if let Some(readings) = &mut self.readings {
            readings.drop_choices();
        }
        Ok(())
    }

    fn announce(&mut self, remedy: Remedy, sectors: usize) {
        let sectors = sectors as u32;
        self.session.emit(Event::Escalated { remedy, sectors });
    }

    /// Uncertain and missing sectors.
    fn troubled_sectors(&mut self) -> Result<Vec<i32>, Stop> {
        let Some(readings) = &mut self.readings else {
            return Ok(Vec::new());
        };
        let mut troubled = Vec::new();
        for lba in readings.sectors().collect::<Vec<_>>() {
            if readings.is_troubled(lba)? {
                troubled.push(lba);
            }
        }
        Ok(troubled)
    }

    fn is_contradicted(&self) -> bool {
        self.tracks
            .iter()
            .any(|track| matches!(track.verdict, TrackVerdict::Mismatch { .. }))
    }

    fn reread(&mut self) -> Result<(), Stop> {
        let params = &self.job.params;
        let budget = Duration::from_millis(params.limits(self.job.effort).window_budget_ms);
        let open = self.open_sectors(None)?;
        let mut windows = cluster(&open, self.least_gap());
        for window in &mut windows {
            window.spent = self.spent_on(&window.damage);
            window.done = window.spent >= budget;
        }
        windows.retain(|window| !window.done);
        if windows.is_empty() || self.out_of_time()? {
            return Ok(());
        }
        self.announce(Remedy::Reread, open.len());
        let steps = [self.half_speed()];
        self.settle(&mut windows, &steps)?;
        let spent = windows
            .into_iter()
            .map(|window| (window.damage, window.spent));
        self.spent.extend(spent);
        self.session.set_speed(Speed::MAX, Lba(open[0]))?;
        self.verify(State::Verify2)
    }

    /// Time that windows over these sectors took so far. One budget covers all remedies.
    fn spent_on(&self, damage: &Range<i32>) -> Duration {
        let overlaps =
            |old: &&(Range<i32>, Duration)| old.0.start < damage.end && damage.start < old.0.end;
        let spent = self.spent.iter().filter(overlaps).map(|old| old.1);
        spent.max().unwrap_or_default()
    }

    /// The highest speed that is at most half the highest.
    fn half_speed(&self) -> Speed {
        let speeds = &self.job.profile.speeds;
        let fastest = speeds.iter().max().map_or(0, |speed| speed.0);
        let half = speeds.iter().filter(|speed| speed.0 <= fastest / 2).max();
        half.or(speeds.iter().min()).copied().unwrap_or(Speed::MAX)
    }

    /// Parity data exist only for whole discs.
    fn is_whole_disc(&self) -> bool {
        let audio = |toc: &copycraft_core::Toc| {
            let tracks = toc.tracks().iter();
            tracks.filter(|t| t.kind == TrackKind::Audio).count()
        };
        self.toc
            .as_ref()
            .is_some_and(|toc| audio(toc) == self.tracks.len())
    }

    fn ask_parity(&mut self) -> Result<BTreeMap<i32, u32>, Stop> {
        let mut found = BTreeMap::new();
        if !self.is_whole_disc() {
            return Ok(found);
        }
        let least = self.job.params.min_database_count;
        let answer = self.ask(|verifier, request| verifier.locate(request))?;
        let Some(answer) = answer.flatten().filter(|answer| answer.count >= least) else {
            return Ok(found);
        };
        if let Some(readings) = &mut self.readings {
            for place in answer.places {
                let lba = place.sector.0;
                // A confirmed track is right, whatever else is said about it.
                if readings.contains(lba) && !readings.is_confirmed(lba) {
                    readings.blame(lba);
                    found.insert(lba, place.crc32);
                }
            }
        }
        self.announce(Remedy::AskParity, found.len());
        for range in as_ranges(found.keys().copied()) {
            self.session.emit(Event::SectorSuspect {
                from: Lba(range.start),
                to: Lba(range.end),
                cause: Suspicion::ParityContradicts,
            });
        }
        Ok(found)
    }

    /// Reads the blamed places until the drive delivers what belongs there.
    fn read_places(&mut self, places: &BTreeMap<i32, u32>) -> Result<(), Stop> {
        if places.is_empty() || self.out_of_time()? {
            return Ok(());
        }
        self.announce(Remedy::ReadPlaces, places.len());
        let limits = self.job.params.limits(self.job.effort);
        let budget = Duration::from_millis(limits.window_budget_ms);
        let speed = self.speed_steps().last().copied().unwrap_or(Speed::MAX);
        // Perhaps one of the earlier readings was right.
        let mut open = self.missing_values(places)?;
        let windows = cluster(&open, self.window_size() / 2);
        for (n, window) in windows.iter().enumerate() {
            let started = self.session.clock.now();
            let deadline = started + budget.saturating_sub(self.spent_on(&window.damage));
            let deadline = (self.reread_deadline()).map_or(deadline, |end| end.min(deadline));
            for pass in 0..limits.max_readings {
                let Some((area, _)) = self.area(window.damage.start) else {
                    break;
                };
                let range = self.window_range(&window.damage, &area, pass);
                self.session.reread = Some(Reread {
                    round: pass + 1,
                    places: (windows.len() - n) as u32,
                    sectors: open.len() as u32,
                });
                self.session.set_speed(speed, Lba(range.start))?;
                // Without any place left, or if the drive gave up on all of them at this speed.
                let mut left = open.clone();
                left.retain(|lba| window.damage.contains(lba));
                if self.is_hopeless(&left)
                    || self.session.clock.now() >= deadline
                    || self.out_of_time()?
                {
                    break;
                }
                self.pass(std::slice::from_ref(&range), Pass::Again, Some(deadline))?;
                open = self.missing_values(places)?;
            }
        }
        self.session.set_speed(Speed::MAX, Lba(0))?;
        self.verify(State::Verify2)
    }

    /// Chooses readings with the expected value. Returns the places without one.
    fn missing_values(&mut self, places: &BTreeMap<i32, u32>) -> Result<Vec<i32>, Stop> {
        let mut open = Vec::new();
        if let Some(readings) = &mut self.readings {
            for (&lba, &crc) in places {
                if !readings.choose(lba, crc)? {
                    open.push(lba);
                }
            }
        }
        Ok(open)
    }

    /// First without, then with the places that are known to be doubtful. The first may already
    /// repair some of the tracks.
    pub(crate) fn repair(&mut self) -> Result<(), Stop> {
        if self.job.repair == RepairOrder::Never || !self.is_whole_disc() {
            return Ok(());
        }
        let mut announced = false;
        for with_doubtful in [false, true] {
            let mut doubtful = self.troubled_sectors()?;
            if doubtful.is_empty() && !self.is_contradicted() {
                break;
            }
            doubtful.retain(|_| with_doubtful);
            let doubtful = doubtful.into_iter().map(Lba).collect();
            let offer =
                self.ask(|verifier, audio| verifier.repair(RepairRequest { audio, doubtful }))?;
            let least = self.job.params.min_database_count;
            let Some(offer) = offer.flatten().filter(|offer| offer.count >= least) else {
                continue;
            };
            if !announced {
                self.session.enter(State::Repair);
                self.announce(Remedy::Repair, offer.patches.len());
                announced = true;
            }
            if !self.try_patches(&offer.source, &offer.patches)? {
                self.session.warn(Warning::RepairRejected);
            }
        }
        Ok(())
    }

    /// Applies all patches if the database then confirms every track they touch, otherwise none.
    fn try_patches(&mut self, source: &str, patches: &[Patch]) -> Result<bool, Stop> {
        let Some(readings) = &mut self.readings else {
            return Ok(false);
        };
        let allowed = |patch: &Patch| {
            readings.contains(patch.sector.0) && !readings.is_confirmed(patch.sector.0)
        };
        if patches.is_empty() || !patches.iter().all(allowed) {
            return Ok(false);
        }
        let mut events = Vec::new();
        for patch in patches {
            let was = readings.result(patch.sector.0)?;
            events.push(Event::RepairApplied {
                sector: patch.sector,
                source: source.to_owned(),
                was_missing: !readings.has_data(patch.sector.0),
                changes: changes(&was, &patch.data),
            });
        }
        let before = readings.patch(patches);
        self.session.enter(State::Verify2);
        let checks = self.ask(|verifier, request| verifier.verify(request));
        let proven = match &checks {
            Ok(checks) => patches.iter().all(|patch| {
                checks.iter().flatten().any(|check| {
                    check.covered.contains(&patch.sector) && self.is_reliable(&check.verdict)
                })
            }),
            Err(_) => false,
        };
        if !proven {
            if let Some(readings) = &mut self.readings {
                readings.undo(before);
            }
            checks?;
            return Ok(false);
        }
        for event in events {
            self.session.emit(event);
        }
        self.accept(checks?.unwrap_or_default())?;
        Ok(true)
    }

    /// Puts a question about the present result to the database.
    pub(crate) fn ask<T>(
        &mut self,
        question: impl FnOnce(&mut dyn crate::Verifier, VerifyRequest<'_>) -> T,
    ) -> Result<Option<T>, Stop> {
        self.session.check_cancel()?;
        let (Some(toc), Some(readings)) = (&self.toc, &mut self.readings) else {
            return Ok(None);
        };
        let numbers: Vec<u8> = self.tracks.iter().map(|track| track.number).collect();
        let mut audio = ResultReader {
            readings,
            error: None,
        };
        let answer = question(
            self.verifier,
            VerifyRequest {
                toc,
                tracks: &numbers,
                audio: &mut audio,
                time_limit: Duration::from_millis(self.job.params.verify_timeout_ms),
            },
        );
        match audio.error {
            Some(error) => Err(error.into()),
            None => Ok(Some(answer)),
        }
    }
}
