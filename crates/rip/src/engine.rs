use std::{io, ops::Range, time::Duration};

use copycraft_core::{Confidence, Lba, Toc, TrackKind, SECTOR_BYTES};
use copycraft_drive::{Clock, Drive, Speed};

use crate::{
    event::Recorder,
    reader::{Area, Reader},
    readings::{Readings, Rules},
    saved::{self, Course, SavedInfo, SavedRip, Stage},
    session::{Session, Stop},
    structure::{explore, DiscStructure},
    vote::Weights,
    windows::as_ranges,
    CancelToken, Event, EventSink, Failure, GradeRange, Mode, RepairOrder, RipJob, RipReport,
    RipStatus, SectorStorage, State, TimedEvent, TrackCheck, TrackReport, TrackStatus,
    TrackVerdict, Verifier, Warning, REPORT_SCHEMA,
};

/// So many sectors tell whether audio lies at its place.
const PLACE_SECTORS: i32 = 9;
/// An interruption costs at most what was read in this time.
const SAVE_EVERY: Duration = Duration::from_secs(30);
/// Saving much damage takes longer. It gets at most one part in so many of the time.
const SAVE_SHARE: u32 = 50;

/// The parts a rip works with.
pub struct RipParts<'a> {
    pub drive: &'a mut dyn Drive,
    pub clock: &'a dyn Clock,
    pub verifier: &'a mut dyn Verifier,
    pub sink: &'a mut dyn EventSink,
    pub cancel: &'a CancelToken,
    /// Empty storage for the first pass, or the one of the interrupted rip.
    pub storage: Box<dyn SectorStorage>,
}

/// Report and audio, also of an aborted or failed rip.
pub struct RipOutcome {
    pub report: RipReport,
    readings: Option<Readings>,
}

impl RipOutcome {
    /// Offset-corrected audio of one sector; silence where nothing was read.
    pub fn sector(&mut self, lba: Lba) -> io::Result<[u8; SECTOR_BYTES]> {
        match &mut self.readings {
            Some(readings) => readings.result(lba.0),
            None => Ok([0; SECTOR_BYTES]),
        }
    }
}

impl RipOutcome {
    /// Independent readings of one sector.
    pub fn reading_count(&self, lba: Lba) -> usize {
        self.readings
            .as_ref()
            .map_or(0, |readings| readings.reading_count(lba.0))
    }
}

/// Runs one job to its end. Problems of disc and drive never panic: they are in the report.
pub fn rip(job: &RipJob, parts: RipParts<'_>) -> RipOutcome {
    run(job, None, parts)
}

/// Goes on with an interrupted rip: the same tracks and settings, with the storage it had. The
/// disc must be the same, or the rip fails and nothing is saved.
pub fn resume(saved: &SavedRip, parts: RipParts<'_>) -> RipOutcome {
    run(&saved.course.job, Some(saved), parts)
}

fn run(job: &RipJob, saved: Option<&SavedRip>, parts: RipParts<'_>) -> RipOutcome {
    let mut recorder = Recorder::new(parts.sink, parts.clock);
    if let Some(saved) = saved {
        let before = Duration::from_millis(saved.course.elapsed_ms);
        recorder = recorder.resume(before, saved.course.events.clone());
    }
    let session = Session::new(
        parts.drive,
        parts.clock,
        recorder,
        &job.params,
        parts.cancel,
        &job.profile,
    );
    let engine = Engine {
        job,
        session,
        verifier: parts.verifier,
        storage: Some(parts.storage),
        reader: Reader::new(job.profile.offset.unwrap_or(0), job.profile.accurate_stream),
        areas: Vec::new(),
        toc: None,
        structure: None,
        tracks: Vec::new(),
        spent: Vec::new(),
        time_is_up: false,
        readings: None,
        small_disc: false,
        catching_up: false,
        saved,
        resumed: false,
        stage: Stage::First,
        done_before: 0,
        restored: None,
        keeping: false,
        next_save: Duration::ZERO,
        failed_saves: 0,
    };
    engine.run()
}

pub(crate) struct TrackWork {
    pub number: u8,
    range: Range<i32>,
    pub verdict: TrackVerdict,
    /// Sectors the database vouches for.
    covered: Range<i32>,
}

pub(crate) struct Engine<'a> {
    pub(crate) job: &'a RipJob,
    pub(crate) session: Session<'a>,
    pub(crate) verifier: &'a mut dyn Verifier,
    storage: Option<Box<dyn SectorStorage>>,
    pub(crate) reader: Reader,
    /// Contiguous stretches of audio by their corrected sectors.
    pub(crate) areas: Vec<(Range<i32>, Area)>,
    pub(crate) toc: Option<Toc>,
    structure: Option<DiscStructure>,
    pub(crate) tracks: Vec<TrackWork>,
    /// Time each window took.
    pub(crate) spent: Vec<(Range<i32>, Duration)>,
    /// When the time for rereading the disc is over. Set when it begins.
    pub(crate) time_is_up: bool,
    pub(crate) readings: Option<Readings>,
    /// There is not enough audio to empty the cache.
    pub(crate) small_disc: bool,
    /// The second pass repeats sectors that came from the cache.
    pub(crate) catching_up: bool,
    saved: Option<&'a SavedRip>,
    /// `saved` was taken over.
    pub(crate) resumed: bool,
    pub(crate) stage: Stage,
    /// Sectors of the next pass that were read before an interruption.
    pub(crate) done_before: u32,
    /// Events from before the interruption that the display does not know yet.
    restored: Option<usize>,
    /// From here on the state is worth saving.
    keeping: bool,
    next_save: Duration,
    /// In a row.
    failed_saves: u32,
}

impl Engine<'_> {
    fn run(mut self) -> RipOutcome {
        let status = match self.work() {
            Ok(()) => {
                self.stage = Stage::Done;
                self.session.enter(State::Finalize);
                RipStatus::Completed
            }
            Err(Stop::Cancelled) => {
                self.session.enter(State::Aborted);
                RipStatus::Aborted
            }
            // Handled during the passes; without a drive that behaves there is nothing to go on with.
            Err(Stop::StreamLost) => {
                self.session.enter(State::Failed);
                RipStatus::Failed(Failure::StreamLost)
            }
            Err(Stop::Failed(failure)) => {
                self.session.enter(State::Failed);
                RipStatus::Failed(failure)
            }
        };
        self.save(true);
        self.finish(status)
    }

    fn work(&mut self) -> Result<(), Stop> {
        self.prepare()?;
        if self.structure.is_none() && self.stage == Stage::First {
            self.structure()?;
        }
        match self.course() {
            Err(Stop::StreamLost) if self.reader.accurate => {
                self.session.warn(Warning::AccurateStreamLost);
                self.reader.accurate = false;
                self.keep_confirmed()?;
                self.spent.clear();
                self.session.reread_end = None;
                self.time_is_up = false;
                self.stage = Stage::First;
                self.save(true);
                self.course()
            }
            other => other,
        }
    }

    /// Pauses, indexes and codes. Without them the rip goes on.
    fn structure(&mut self) -> Result<(), Stop> {
        self.session.enter(State::Structure);
        self.session.check_cancel()?;
        let (Some(toc), true) = (&self.toc, self.job.structure) else {
            return Ok(());
        };
        let tracks: Vec<u8> = self.tracks.iter().map(|track| track.number).collect();
        let slower = self.speed_steps().split_off(1);
        let shift = self.job.profile.q_shift;
        match explore(
            &mut self.session,
            toc,
            &tracks,
            shift,
            &slower,
            self.job.seed,
        ) {
            Ok(found) => self.structure = Some(found),
            Err(Stop::Failed(Failure::TooManyTimeouts)) => {
                self.session.warn(Warning::StructureIncomplete);
                self.session.forget_timeouts();
            }
            Err(stop) => return Err(stop),
        }
        self.session.set_speed(Speed::MAX, Lba(0))
    }

    /// Forgets what was read, except for tracks a database confirmed. They must lie where the drive
    /// usually lands, or the audio that is read now would not join them.
    fn keep_confirmed(&mut self) -> Result<(), Stop> {
        let mut kept = Vec::new();
        for index in 0..self.tracks.len() {
            let track = &self.tracks[index];
            let covered = track.covered.clone();
            if self.is_reliable(&track.verdict) && self.lies_right(&covered)? {
                kept.push(covered);
            } else {
                let track = &mut self.tracks[index];
                track.verdict = TrackVerdict::Unknown;
                track.covered = 0..0;
            }
        }
        if let Some(readings) = &mut self.readings {
            readings.keep_only(&kept);
        }
        Ok(())
    }

    /// Asks the drive at the first of some places that is no silence.
    fn lies_right(&mut self, sectors: &Range<i32>) -> Result<bool, Stop> {
        let length = sectors.len() as i32;
        let Some((_, area)) = self
            .area(sectors.start)
            .filter(|_| length > 2 * PLACE_SECTORS)
        else {
            return Ok(false);
        };
        let Some(readings) = &mut self.readings else {
            return Ok(false);
        };
        for eighths in [4, 2, 6, 1, 3, 5, 7] {
            let start = sectors.start + (length - PLACE_SECTORS) / 8 * eighths;
            let place = start..start + PLACE_SECTORS;
            let holds = (self.reader).holds_place(&mut self.session, &area, place, readings)?;
            if let Some(holds) = holds {
                return Ok(holds);
            }
        }
        Ok(false)
    }

    /// Everything from the first pass on. After an interruption, what is left of it.
    fn course(&mut self) -> Result<(), Stop> {
        self.fast_pass()?;
        self.show_restored();
        if self.stage == Stage::Done {
            return Ok(());
        }
        self.verify(State::Verify)?;
        if self.job.mode == Mode::FastOnly || !self.second_pass()? {
            return Ok(());
        }
        self.stage = Stage::Reread;
        self.save(true);
        if self.job.repair == RepairOrder::First {
            // The second pass may have changed the result.
            self.verify(State::Verify2)?;
            self.repair()?;
        }
        self.refine()?;
        self.verify(State::Verify2)?;
        self.escalate()
    }

    fn prepare(&mut self) -> Result<(), Stop> {
        self.session.enter(State::Prepare);
        self.session.wait_ready()?;
        let toc = self.session.read_toc()?;
        if let Some(saved) = self.saved {
            if toc != saved.info.toc {
                return Err(Stop::Failed(Failure::DiscChanged));
            }
            // Before anything is read: whatever the cache holds is no news.
            let extents = toc.audio_extents();
            let sectors = extents.iter().flat_map(|e| e.start.0..e.end.0);
            self.session.freshness.restore(sectors);
            self.session.recognise(saved.course.anchors.clone())?;
        }
        self.verifier.begin(&toc);
        let wanted = |number: u8| {
            self.job
                .tracks
                .as_ref()
                .is_none_or(|tracks| tracks.contains(&number))
        };
        self.tracks = toc
            .tracks()
            .iter()
            .filter(|track| track.kind == TrackKind::Audio && wanted(track.number))
            .filter_map(|track| {
                let range = toc.track_range(track.number)?;
                Some(TrackWork {
                    number: track.number,
                    range: range.start.0..range.end.0,
                    verdict: TrackVerdict::Unknown,
                    covered: 0..0,
                })
            })
            .collect();
        self.areas = toc
            .audio_extents()
            .iter()
            .map(|extent| {
                let sectors = extent.start.0..extent.end.0;
                (sectors, Area::new(extent, &self.job.profile))
            })
            .collect();
        self.toc = Some(toc);
        let Some(storage) = self.storage.take().filter(|_| !self.tracks.is_empty()) else {
            return Err(Stop::Failed(Failure::NoAudio));
        };
        let rules = Rules {
            weights: Weights::new(&self.job.params, self.job.profile.c2),
            limits: self.job.params.limits(self.job.effort),
            trust: self.job.profile.c2,
            unsafe_drive: self.job.profile.is_unsafe(),
        };
        let lasting = storage.is_lasting();
        match self.saved {
            Some(saved) => self.take_over(saved, storage, rules)?,
            None => self.readings = Some(Readings::new(storage, self.ranges(), rules)),
        }
        self.keeping = lasting;

        if self.job.profile.is_unsafe() {
            self.session.warn(Warning::UnsafeDrive);
        }
        if self.job.profile.offset.is_none() {
            self.session.warn(Warning::OffsetUnknown);
        }
        // Drives without a lock are no reason to stop.
        if let Err(
            error @ (copycraft_drive::DriveError::Disconnected
            | copycraft_drive::DriveError::Denied),
        ) = self.session.drive.lock(true)
        {
            return Err(error.into());
        }
        let first = self.tracks[0].range.start;
        self.session.set_speed(Speed::MAX, Lba(first))?;
        let fastest = self.session.speed;
        self.session.freshness.max_speed = (fastest != Speed::MAX).then_some(fastest);
        let readings = self.readings.as_ref();
        if !readings.is_some_and(|r| r.sectors().any(|lba| r.has_data(lba))) {
            let slowest = self.speed_steps().last().copied().unwrap_or(Speed::MAX);
            self.session.doubt_disc(self.spread_places(), slowest);
        }
        Ok(())
    }

    /// Places all over the audio of the disc, chosen or not. However few are used, they lie far
    /// apart.
    fn spread_places(&self) -> Vec<Lba> {
        let total: i64 = self.areas.iter().map(|(s, _)| s.len() as i64).sum();
        let place = |number: u32| {
            // 1/2, 1/4, 3/4, 1/8, 5/8 and so on.
            let share = i64::from((number + 1).reverse_bits());
            let mut at = ((total * share) >> 32) as i32;
            for (sectors, _) in &self.areas {
                let length = sectors.len() as i32;
                if at < length {
                    return Some(Lba(sectors.start + at));
                }
                at -= length;
            }
            None
        };
        let most = self.job.params.unreadable_max_places;
        (0..most).filter_map(place).collect()
    }

    /// Puts everything where it was before the interruption.
    fn take_over(
        &mut self,
        saved: &SavedRip,
        storage: Box<dyn SectorStorage>,
        rules: Rules,
    ) -> Result<(), Stop> {
        let course = &saved.course;
        let ranges = self.ranges();
        let (mut readings, lost) = Readings::decode(storage, ranges, rules, &saved.readings)
            .map_err(|error| {
                Stop::Failed(Failure::Storage {
                    reason: error.to_string(),
                })
            })?;
        for (number, verdict, covered) in &course.verdicts {
            let Some(track) = self.tracks.iter_mut().find(|t| t.number == *number) else {
                continue;
            };
            if covered.clone().all(|lba| readings.is_confirmed(lba)) {
                track.verdict = verdict.clone();
                track.covered = covered.clone();
            } else {
                readings.unconfirm(covered.clone());
            }
        }
        let read = readings.sectors().filter(|&lba| readings.has_data(lba));
        let read = read.count() as u32;
        self.readings = Some(readings);
        self.structure = course.structure.clone();
        self.stage = course.stage;
        self.reader.accurate = course.accurate;
        self.reader.restore_bad(&course.bad);
        let spent = course.spent.iter();
        self.spent = spent
            .map(|(sectors, ms)| (sectors.clone(), Duration::from_millis(*ms)))
            .collect();
        let freshness = &mut self.session.freshness;
        freshness.flush = freshness.flush.max(course.flush).min(freshness.most);
        if lost == 0 {
            let left = course.reread_left_ms.map(Duration::from_millis);
            self.session.reread_end = left.map(|left| self.session.clock.now() + left);
            self.time_is_up = course.time_is_up;
        } else {
            // What got lost deserves its readings.
            self.stage = self.stage.min(Stage::Reread);
        }
        self.restored = Some(course.events.len());
        self.resumed = true;
        self.session.warn(Warning::Resumed { read, lost });
        Ok(())
    }

    /// Tells the display once what was there before the interruption.
    pub(crate) fn show_restored(&mut self) {
        let (Some(count), Some(readings)) = (self.restored.take(), &self.readings) else {
            return;
        };
        let at_ms = self
            .session
            .recorder
            .elapsed(self.session.clock)
            .as_millis() as u64;
        for number in [1, 2] {
            let read = readings
                .sectors()
                .filter(|&lba| readings.reading_count(lba).min(2) == number);
            for range in as_ranges(read) {
                let event = Event::Restored {
                    from: Lba(range.start),
                    to: Lba(range.end),
                    readings: number as u32,
                };
                self.session.recorder.show(&TimedEvent { at_ms, event });
            }
        }
        let before = &self.session.recorder.kept[..count];
        let again = |event: &TimedEvent| {
            let warning = Warning::AccurateStreamLost;
            event.event == Event::Warning { warning }
        };
        let first = before.iter().rposition(again).unwrap_or(0);
        let damage = |event: &&TimedEvent| {
            let event = &event.event;
            matches!(
                event,
                Event::SectorSuspect { .. } | Event::WindowPass { .. }
            )
        };
        let damage: Vec<_> = before[first..].iter().filter(damage).cloned().collect();
        for event in &damage {
            self.session.recorder.show(event);
        }
    }

    /// Saves the state if it is time, or in any case. A rip goes on without.
    pub(crate) fn save(&mut self, now: bool) {
        let start = self.session.clock.now();
        if !self.keeping || !(now || start >= self.next_save) {
            return;
        }
        let state = self.state();
        let Some(readings) = &mut self.readings else {
            return;
        };
        let result = state.and_then(|state| readings.storage().save_state(&state));
        self.failed_saves = match result {
            Ok(()) => 0,
            Err(_) => self.failed_saves + 1,
        };
        // Once may be a virus scanner that holds the file.
        if self.failed_saves == 2 {
            self.session.warn(Warning::NotSaved);
        }
        let end = self.session.clock.now();
        let pause = SAVE_EVERY.max(end.saturating_sub(start) * SAVE_SHARE);
        self.next_save = end + pause;
        self.session.freshness.pause();
    }

    fn state(&self) -> io::Result<Vec<u8>> {
        let (Some(toc), Some(readings)) = (&self.toc, &self.readings) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let count = |wanted: &dyn Fn(i32) -> bool| {
            let sectors = readings.sectors();
            sectors.filter(|&lba| wanted(lba)).count() as u32
        };
        let info = SavedInfo {
            toc: toc.clone(),
            tracks: self.tracks.iter().map(|track| track.number).collect(),
            drive: self.job.profile.identity.clone(),
            effort: self.job.effort,
            sectors: count(&|_| true),
            read: count(&|lba| readings.has_data(lba)),
            confirmed: count(&|lba| readings.is_confirmed(lba)),
        };
        let session = &self.session;
        let now = session.clock.now();
        let millis = |time: Duration| time.as_millis() as u64;
        let course = Course {
            job: self.job.clone(),
            stage: self.stage,
            structure: self.structure.clone(),
            verdicts: (self.tracks.iter())
                .map(|track| (track.number, track.verdict.clone(), track.covered.clone()))
                .collect(),
            accurate: self.reader.accurate,
            bad: self.reader.bad_sectors(),
            spent: (self.spent.iter())
                .map(|(sectors, time)| (sectors.clone(), millis(*time)))
                .collect(),
            reread_left_ms: session
                .reread_end
                .map(|end| millis(end.saturating_sub(now))),
            time_is_up: self.time_is_up,
            flush: session.freshness.flush,
            anchors: session.anchors.clone(),
            elapsed_ms: millis(session.recorder.elapsed(session.clock)),
            events: session.recorder.kept.clone(),
        };
        saved::write(&info, &course, |out| readings.encode(out))
    }

    /// The selected tracks as contiguous ranges.
    pub(crate) fn ranges(&self) -> Vec<Range<i32>> {
        let mut ranges: Vec<Range<i32>> = Vec::new();
        for track in &self.tracks {
            match ranges.last_mut() {
                Some(last) if last.end == track.range.start => last.end = track.range.end,
                _ => ranges.push(track.range.clone()),
            }
        }
        ranges
    }

    /// Asks the database about the present result.
    pub(crate) fn verify(&mut self, state: State) -> Result<(), Stop> {
        self.session.enter(state);
        let checks = self.ask(|verifier, request| verifier.verify(request))?;
        self.accept(checks.unwrap_or_default())
    }

    /// A single entry may come from the same drive with the same error.
    pub(crate) fn is_reliable(&self, verdict: &TrackVerdict) -> bool {
        let least = self.job.params.min_database_count;
        matches!(verdict, TrackVerdict::Match { count, .. } if *count >= least)
    }

    /// Maps the answer of the database to sectors.
    pub(crate) fn accept(&mut self, checks: Vec<TrackCheck>) -> Result<(), Stop> {
        let mut news = false;
        for check in checks {
            let reliable = self.is_reliable(&check.verdict);
            let Some(track) = self.tracks.iter_mut().find(|t| t.number == check.track) else {
                continue;
            };
            // A database that no longer answers takes nothing back. Nor does a mismatch: what was
            // confirmed cannot change any more, only sectors at the edges can.
            let settled = !track.covered.is_empty();
            let mismatch = matches!(check.verdict, TrackVerdict::Mismatch { .. });
            if check.verdict != TrackVerdict::Unknown && !(settled && mismatch) {
                track.verdict = check.verdict.clone();
            }
            if reliable {
                news |= !settled;
                let start = check.covered.start.max(Lba(track.range.start));
                let end = check.covered.end.min(Lba(track.range.end));
                track.covered = start.0..end.0;
                if let Some(readings) = &mut self.readings {
                    readings.confirm(start..end)?;
                }
            }
            self.session.emit(Event::VerifyResult {
                track: check.track,
                verdict: check.verdict,
            });
        }
        if news {
            self.save(true);
        }
        Ok(())
    }

    /// Frees the drawer and writes down what is known, whatever happened before.
    fn finish(mut self, status: RipStatus) -> RipOutcome {
        let _ = self.session.drive.set_speed(Speed::MAX);
        let _ = self.session.drive.lock(false);

        let grades = self.grades();
        for grade in &grades {
            let grade = grade.clone();
            self.session.emit(Event::SectorResolved { grade });
        }
        let (tracks, disc_crc32) = self.track_reports(&grades);
        let mut disputed = Vec::new();
        if let Some(readings) = &mut self.readings {
            for lba in readings.sectors().collect::<Vec<_>>() {
                disputed.extend(readings.disputed(lba).ok().flatten());
            }
        }
        let params = &self.job.params;
        let c2_evidence = self
            .readings
            .as_mut()
            .and_then(|readings| readings.c2_evidence(params).ok())
            .unwrap_or_default();
        self.session.emit(Event::Finished {
            status: status.clone(),
        });
        let duration = self.session.recorder.elapsed(self.session.clock);
        RipOutcome {
            report: RipReport {
                schema: REPORT_SCHEMA,
                status,
                profile: self.job.profile.clone(),
                params: self.job.params.clone(),
                mode: self.job.mode,
                effort: self.job.effort,
                seed: self.job.seed,
                toc: self.toc,
                structure: self.structure,
                tracks,
                disc_crc32,
                grades,
                disputed,
                c2_evidence,
                readings: self.readings.as_ref().map_or(0, Readings::count),
                duration_ms: duration.as_millis() as u64,
                events: self.session.recorder.kept,
            },
            readings: self.readings,
        }
    }

    fn grades(&mut self) -> Vec<GradeRange> {
        let mut grades = Vec::new();
        let Some(readings) = &mut self.readings else {
            return grades;
        };
        let borders: Vec<i32> = self.tracks.iter().map(|track| track.range.start).collect();
        for lba in readings.sectors().collect::<Vec<_>>() {
            // Only a broken storage can fail here; then nothing is known about the sector.
            let grade = readings.grade(lba).unwrap_or(GradeRange {
                from: Lba(lba),
                to: Lba(lba + 1),
                confidence: Confidence::Missing,
                reasons: Vec::new(),
                notes: Vec::new(),
            });
            if borders.contains(&lba) {
                grades.push(grade);
            } else {
                GradeRange::append(&mut grades, grade);
            }
        }
        grades
    }

    /// The tracks and the CRC-32 of the whole disc, if all of it was read.
    fn track_reports(&mut self, grades: &[GradeRange]) -> (Vec<TrackReport>, Option<u32>) {
        let Some(readings) = &mut self.readings else {
            return (Vec::new(), None);
        };
        let mut disc_crc = crc32fast::Hasher::new();
        let mut reports = Vec::new();
        for track in &self.tracks {
            let range = track.range.clone();
            let mut crc = crc32fast::Hasher::new();
            let mut peak = 0;
            for lba in range.clone() {
                let sector = readings.result(lba).unwrap_or([0; SECTOR_BYTES]);
                crc.update(&sector);
                peak = peak.max(sector_peak(&sector));
            }
            disc_crc.combine(&crc);
            let crc32 = crc.finalize();
            let own = grades.iter().filter(|grade| range.contains(&grade.from.0));
            let uncovered = |grade: &GradeRange| {
                grade.to.0 <= track.covered.start || track.covered.end <= grade.from.0
            };
            reports.push(TrackReport {
                number: track.number,
                range: Lba(range.start)..Lba(range.end),
                status: match TrackStatus::of(own, &track.verdict, uncovered) {
                    TrackStatus::Confirmed
                        if range.clone().any(|lba| readings.is_repaired(lba)) =>
                    {
                        TrackStatus::ConfirmedAfterRepair
                    }
                    status => status,
                },
                contradicts_database: matches!(track.verdict, TrackVerdict::Mismatch { .. }),
                quality: readings.quality(range.clone()),
                uncovered_sectors: match track.verdict {
                    TrackVerdict::Match { .. } => (range.len() - track.covered.len()) as u32,
                    _ => 0,
                },
                verdict: track.verdict.clone(),
                crc32,
                peak,
                pass_crcs: [1, 2].map(|pass| {
                    let crc = readings.pass_crc(range.clone(), pass, crc32);
                    crc.ok().flatten()
                }),
                padded_samples: readings.padding(range),
            });
        }
        let audio = self.toc.iter().flat_map(Toc::tracks);
        let whole = audio.filter(|t| t.kind == TrackKind::Audio).count() == reports.len();
        (reports, whole.then(|| disc_crc.finalize()))
    }
}

fn sector_peak(sector: &[u8; SECTOR_BYTES]) -> u16 {
    let samples = sector.as_chunks::<2>().0.iter();
    samples
        .map(|s| i16::from_le_bytes(*s).unsigned_abs())
        .max()
        .unwrap_or(0)
}
