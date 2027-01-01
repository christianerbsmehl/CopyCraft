//! Turns blocks of raw sectors into readings of corrected sectors.

use std::{
    collections::BTreeMap,
    ops::{Range, RangeInclusive},
};

use copycraft_core::{
    align, AudioExtent, Fit, Lba, RipParams, Search, Stretch, BYTES_PER_SAMPLE, C2_BYTES,
    SAMPLES_PER_SECTOR, SECTOR_BYTES,
};
use copycraft_drive::{DriveProfile, Speed};

use crate::{
    freshness::Epoch,
    readings::{Data, Readings},
    saved::BadSector,
    session::{Block, ReadFailure, Session, Stop},
    Warning,
};

/// Far enough for any real offset, and still inside what a pressed disc has there.
const OVERREAD_LIMIT: i32 = 100;
const PER_SECTOR: i32 = SAMPLES_PER_SECTOR as i32;
/// Sectors two readings can be apart if both miss their place.
const FIT_SPARE: i32 = 2;

/// One result for one sector (kernel-spec 2).
#[derive(Clone, Debug)]
pub(crate) struct Reading {
    pub data: Box<[u8; SECTOR_BYTES]>,
    /// Present only if at least one byte is marked.
    pub c2: Option<Box<[u8; C2_BYTES]>>,
    /// First and last command that fetched a part of these data from the disc.
    pub epochs: RangeInclusive<Epoch>,
}

/// What became of one corrected sector in one pass.
pub(crate) struct Outcome {
    pub lba: i32,
    /// `None`: no data.
    pub reading: Option<Reading>,
    /// Samples that lie beyond the readable edge and were filled with silence.
    pub padded: u16,
    /// The place of the data relative to the sector before is a guess.
    pub seam_ambiguous: bool,
}

/// The raw sectors around one contiguous stretch of audio.
#[derive(Clone, Debug)]
pub(crate) struct Area {
    pub program: Range<i32>,
    /// Program and, if the drive can overread, a bit of lead-in and lead-out.
    readable: Range<i32>,
}

impl Area {
    pub fn new(extent: &AudioExtent, profile: &DriveProfile) -> Self {
        let program = extent.start.0..extent.end.0;
        let mut readable = program.clone();
        if profile.overread_in && extent.after_lead_in {
            readable.start -= OVERREAD_LIMIT;
        }
        if profile.overread_out && extent.before_lead_out {
            readable.end += OVERREAD_LIMIT;
        }
        Self { program, readable }
    }
}

/// Audio of one command at its place on the disc, in raw samples.
struct Piece {
    start: i32,
    audio: Vec<u8>,
    c2: Option<Vec<u8>>,
    /// One per sector.
    epochs: Vec<Epoch>,
}

impl Piece {
    fn stretch(&self) -> Stretch<'_> {
        Stretch {
            start: self.start,
            audio: &self.audio,
        }
    }

    fn end(&self) -> i32 {
        self.stretch().end()
    }

    /// Drops everything before `position`.
    fn cut(&mut self, position: i32) {
        // Whole sectors only, so the C2 bits stay in step.
        let sectors = ((position - self.start) / PER_SECTOR).max(0) as usize;
        let sectors = sectors.min(self.audio.len() / SECTOR_BYTES);
        self.start += sectors as i32 * PER_SECTOR;
        self.audio.drain(..sectors * SECTOR_BYTES);
        if let Some(c2) = &mut self.c2 {
            c2.drain(..sectors * C2_BYTES);
        }
        self.epochs.drain(..sectors);
    }
}

pub(crate) struct Reader {
    /// Corrected sample n is raw sample n + offset.
    offset: i32,
    /// Commands join without a gap. Otherwise each one is fitted to the one before.
    pub accurate: bool,
    /// Raw sectors that failed alone. They never share a command again.
    bad: BTreeMap<i32, Tries>,
    /// Do not try bad sectors at all.
    pub skip_bad: bool,
    /// Where the last command ended, if it succeeded: there the drive goes on without a jump.
    head: Option<i32>,
    run: Run,
}

/// Raw sample at which a corrected sector begins, and its present content.
type KnownSector = (i32, Box<[u8; SECTOR_BYTES]>);

/// Failed attempts at one raw sector since it was last read, by speed.
type Tries = BTreeMap<Speed, u32>;

/// The state of one contiguous run.
#[derive(Default)]
struct Run {
    /// Pieces in ascending order. Where two of them overlap, the earlier one counts.
    pieces: Vec<Piece>,
    /// Everything before this raw sample was tried. `None`: nothing yet.
    tried: Option<i32>,
    /// Start of the pieces that join without a hole.
    chain: i32,
    /// Raw samples from here on do not exist.
    beyond: i32,
    /// Raw samples at which a new piece begins whose place is a guess.
    guessed: Vec<i32>,
    /// Raw sectors since the last check of the join.
    unchecked: u32,
}

impl Run {
    fn chain_end(&self) -> Option<i32> {
        let end = self.pieces.last()?.end();
        (Some(end) == self.tried).then_some(end)
    }

    /// Known audio without holes up to the end.
    fn known(&self) -> Vec<Stretch<'_>> {
        self.pieces
            .iter()
            .filter(|piece| piece.start >= self.chain)
            .map(Piece::stretch)
            .collect()
    }

    fn push(&mut self, piece: Piece) {
        if self.chain_end().is_none_or(|end| piece.start > end) {
            self.chain = piece.start;
        }
        self.tried = Some(
            self.tried
                .map_or(piece.end(), |tried| tried.max(piece.end())),
        );
        self.pieces.push(piece);
    }
}

impl Reader {
    pub fn new(offset: i32, accurate: bool) -> Self {
        Self {
            offset,
            accurate,
            bad: BTreeMap::new(),
            skip_bad: false,
            head: None,
            run: Run::default(),
        }
    }

    /// Forgets what connects the next block with the last one.
    pub fn begin_run(&mut self) {
        self.run = Run::default();
    }

    /// Goes on right behind these sectors, which are known already and end before `at`. The next
    /// block is then fitted to them.
    pub fn begin_run_behind(&mut self, area: &Area, at: i32, known: &[Data]) {
        self.begin_run();
        if known.is_empty() {
            return;
        }
        self.run.beyond = area.readable.end * PER_SECTOR;
        self.run.push(Piece {
            start: self.raw(at - known.len() as i32),
            audio: known
                .iter()
                .flat_map(|sector| sector.iter().copied())
                .collect(),
            c2: None,
            epochs: vec![0; known.len()],
        });
        // The drive was somewhere else in between: check this join first.
        self.run.unchecked = u32::MAX / 2;
    }

    /// The failed attempts, to be saved.
    pub fn bad_sectors(&self) -> Vec<BadSector> {
        let bad = self.bad.iter();
        bad.map(|(&raw, tries)| (raw, tries.iter().map(|(&s, &n)| (s, n)).collect()))
            .collect()
    }

    pub fn restore_bad(&mut self, bad: &[BadSector]) {
        let bad = bad.iter();
        self.bad = bad
            .map(|(raw, tries)| (*raw, tries.iter().copied().collect()))
            .collect();
    }

    /// `false` if the audio read last surely does not join the known sector `lba` behind it.
    pub fn joins(&self, params: &RipParams, lba: i32, sector: &Data) -> bool {
        let fit = align(
            &self.run.known(),
            self.raw(lba),
            &sector[..],
            search(params),
        );
        !matches!(fit, Fit::Unique(shift) if shift != 0)
    }

    /// Whether known audio lies where the drive usually lands. `None`: it is silent or repeats
    /// itself, so it cannot tell.
    pub fn holds_place(
        &mut self,
        session: &mut Session<'_>,
        area: &Area,
        sectors: Range<i32>,
        readings: &mut Readings,
    ) -> Result<Option<bool>, Stop> {
        let image = self.image(readings, sectors.clone())?;
        if image.len() != sectors.len() {
            return Ok(None);
        }
        // Only whole raw sectors can be read again.
        let start = div_ceil(self.raw(sectors.start));
        let skip = (start * PER_SECTOR - self.raw(sectors.start)) as usize * BYTES_PER_SAMPLE;
        let audio = image.iter().flat_map(|(_, data)| data.iter().copied());
        let length = (sectors.len() - 1) * SECTOR_BYTES;
        let piece = Piece {
            start: start * PER_SECTOR,
            audio: audio.skip(skip).take(length).collect(),
            c2: None,
            epochs: vec![0; sectors.len() - 1],
        };
        let itself = align(
            &[piece.stretch()],
            piece.start,
            &piece.audio,
            search(session.params),
        );
        if itself != Fit::Unique(0) {
            return Ok(None);
        }
        Ok(Some(
            self.usual_place(session, area, start, &piece)? == Some(0),
        ))
    }

    /// Raw sample where a corrected sector begins.
    fn raw(&self, lba: i32) -> i32 {
        lba * PER_SECTOR + self.offset
    }

    /// Reads the next block of the pass over `at..end`. Returns at least one sector.
    pub fn next_block(
        &mut self,
        session: &mut Session<'_>,
        area: &Area,
        at: i32,
        end: i32,
    ) -> Result<Vec<Outcome>, Stop> {
        // A drive that missed its place may need a little more than the pass asks for.
        let spare = if self.accurate { 0 } else { FIT_SPARE };
        let last = (div_ceil(self.raw(end)) + spare).min(area.readable.end);
        if self.run.tried.is_none() {
            let first = self.raw(at).div_euclid(PER_SECTOR).max(area.readable.start);
            self.run.tried = Some(first * PER_SECTOR);
            self.run.beyond = area.readable.end * PER_SECTOR;
        }
        let mut stuck = 0;
        while let Some(tried) = self.run.tried.filter(|&tried| tried < self.raw(at + 1)) {
            let next = tried.div_euclid(PER_SECTOR);
            let stuck_here = stuck > session.params.attempts_per_speed;
            if stuck_here && next + FIT_SPARE < last {
                self.run.tried = Some((next + 1) * PER_SECTOR);
                stuck = 0;
                continue;
            }
            if next >= last || stuck_here {
                // What a drive without accurate stream does not reach is beyond as well.
                self.run.beyond = self.run.beyond.min(tried);
                self.run.tried = Some(i32::MAX);
                break;
            }
            if self.accurate {
                self.read_joined(session, area, next, last)?;
            } else {
                self.read_fitted(session, area, next, last)?;
            }
            stuck = if self.run.tried == Some(tried) {
                stuck + 1
            } else {
                0
            };
        }
        let tried = self.run.tried.unwrap_or(i32::MAX);
        let outcomes: Vec<Outcome> = (at..end)
            .take_while(|&lba| self.raw(lba + 1) <= tried)
            .map(|lba| self.compose(area, lba))
            .collect();
        self.forget_before(self.raw(at + outcomes.len() as i32), session);
        Ok(outcomes)
    }

    /// Keeps what the next sector and the next fit need.
    fn forget_before(&mut self, needed: i32, session: &Session<'_>) {
        let fit = session.params.jitter_overlap_max.min(self.block(session)) as i32 + 1;
        let end = self.run.pieces.last().map_or(needed, Piece::end);
        let keep = needed.min(end - fit * PER_SECTOR);
        self.run.pieces.retain(|piece| piece.end() > keep);
        self.run.guessed.retain(|&sample| sample >= needed);
    }

    fn block(&self, session: &Session<'_>) -> u32 {
        session.drive.max_block(session.want()).max(1)
    }

    /// Accurate stream: the next command begins where the last one ended.
    fn read_joined(
        &mut self,
        session: &mut Session<'_>,
        area: &Area,
        next: i32,
        last: i32,
    ) -> Result<(), Stop> {
        let block = self.block(session) as i32;
        let check = self.run.unchecked >= session.params.overlap_check_interval;
        if check && block > 1 && self.run.chain_end().is_some() {
            self.run.unchecked = 0;
            self.check_join(session, next, block)?;
        }
        let count = block.min(last - next);
        self.run.unchecked += count as u32;
        self.read_halving(session, area, next, count)
    }

    /// Reads across the join once more. A constant shift means that the profile is wrong.
    fn check_join(&mut self, session: &mut Session<'_>, next: i32, block: i32) -> Result<(), Stop> {
        let overlap = session.params.jitter_overlap as i32;
        let start = (next - overlap.min(block)).max(div_ceil(self.run.chain));
        if start >= next {
            return Ok(());
        }
        let piece = match session.read(Lba(start), (next - start) as u32) {
            Ok(result) => result,
            Err(ReadFailure::Unreadable) => return Ok(()),
            Err(ReadFailure::Stop(stop)) => return Err(stop),
        };
        match align(
            &self.run.known(),
            start * PER_SECTOR,
            &piece.audio,
            search(session.params),
        ) {
            Fit::Unique(shift) if shift != 0 => Err(Stop::StreamLost),
            _ => Ok(()),
        }
    }

    fn read_halving(
        &mut self,
        session: &mut Session<'_>,
        area: &Area,
        start: i32,
        count: i32,
    ) -> Result<(), Stop> {
        let bad = self
            .bad
            .range(start..start + count)
            .next()
            .map(|bad| *bad.0);
        if let Some(bad) = bad.filter(|_| count > 1) {
            if bad > start {
                self.read_halving(session, area, start, bad - start)?;
            }
            self.read_halving(session, area, bad, 1)?;
            return match start + count - bad - 1 {
                0 => Ok(()),
                rest => self.read_halving(session, area, bad + 1, rest),
            };
        }
        if let Some(piece) = self.command(session, start, count)? {
            self.run.push(piece);
        } else if count == 1 {
            self.fail(session, area, start);
        } else {
            let half = count / 2;
            self.read_halving(session, area, start, half)?;
            self.read_halving(session, area, start + half, count - half)?;
        }
        Ok(())
    }

    /// Without accurate stream: overlap with known audio and find the shift.
    fn read_fitted(
        &mut self,
        session: &mut Session<'_>,
        area: &Area,
        next: i32,
        last: i32,
    ) -> Result<(), Stop> {
        let block = self.block(session) as i32;
        let longest = (session.params.jitter_overlap_max as i32).min(block - 1);
        let shortest = (session.params.jitter_overlap as i32).min(longest);
        let (mut overlap, longest) = match self.telling_overlap(session, next, shortest, longest) {
            Some(overlap) => (overlap, longest),
            // More of the same pattern costs time and room in the block, and tells nothing.
            None => (shortest, shortest),
        };
        let mut fresh = i32::MAX;
        // The best guess so far, in case nothing better comes.
        let mut guess: Option<(i32, Piece)> = None;
        loop {
            // Nothing to fit to at the start of a run and behind a sector without data.
            let end = self.run.chain_end();
            let known = end.map_or(0, |_| next - div_ceil(self.run.chain)).max(0);
            let start = next - overlap.min(known);
            fresh = fresh.min(last - next).min(block - (next - start)).max(1);
            if let Some((&bad, _)) = self.bad.range(next..next + fresh).next() {
                fresh = (bad - next).max(1);
            }
            if start < next && self.head != Some(next) {
                // The overlap would come from the cache and the rest after a jump. The overlap
                // would fit, and still the data behind it could be shifted.
                self.leave(session, area, start..next)?;
            }
            let Some(mut piece) = self.command(session, start, next - start + fresh)? else {
                if fresh > 1 {
                    fresh /= 2;
                    continue;
                }
                if start < next {
                    // Maybe only the overlap cannot be read again.
                    overlap = 0;
                    continue;
                }
                self.fail(session, area, next);
                return Ok(());
            };
            let end = match end {
                Some(end) => end,
                None => {
                    // The first piece defines the place of everything behind it.
                    match self.anchor(session, area, start, &piece)? {
                        Some(shift) => piece.start += shift,
                        None if self.run.pieces.is_empty() => {}
                        None => self.run.guessed.push(piece.start),
                    }
                    self.run.push(piece);
                    return Ok(());
                }
            };
            let fit = align(
                &self.run.known(),
                piece.start,
                &piece.audio,
                search(session.params),
            );
            let (shift, sure) = match fit {
                Fit::Unique(shift) => (shift, true),
                Fit::Ambiguous(shift) => (shift, is_constant(&piece.audio)),
                Fit::None => (0, false),
            };
            if !matches!(fit, Fit::Unique(_)) && next - start >= longest.min(known) {
                // The overlap does not tell, but perhaps the drive can.
                if let Some(shift) = self.anchor(session, area, start, &piece)? {
                    piece.start += shift;
                    if piece.end() > end {
                        self.append(piece, end);
                    }
                    return Ok(());
                }
            }
            if !sure {
                if fit != Fit::None || guess.is_none() {
                    guess = Some((shift, piece));
                }
                if next - start == overlap && overlap > 0 && overlap < longest {
                    overlap = (2 * overlap).min(longest);
                    continue;
                }
                let Some((shift, mut piece)) = guess else {
                    return Ok(());
                };
                piece.start += shift;
                if piece.end() > end {
                    self.run.guessed.push(end);
                    self.append(piece, end);
                }
                return Ok(());
            }
            piece.start += shift;
            if piece.end() > end {
                self.append(piece, end);
            }
            return Ok(());
        }
    }

    /// The shortest overlap whose audio, as already known, fits at one place only. Asking the drive
    /// for one length after the other would mean to empty its cache each time. `None`: even the
    /// longest one repeats itself.
    fn telling_overlap(
        &self,
        session: &Session<'_>,
        next: i32,
        shortest: i32,
        longest: i32,
    ) -> Option<i32> {
        let Some(end) = self.run.chain_end() else {
            return Some(shortest);
        };
        let known = self.run.known();
        let mut overlap = shortest;
        loop {
            let start = ((next - overlap) * PER_SECTOR).max(self.run.chain);
            let tail = samples(&known, start..end);
            // Silence is no reason: shifting it changes nothing.
            let repeats = !is_constant(&tail)
                && matches!(
                    align(&known, start, &tail, search(session.params)),
                    Fit::Ambiguous(_)
                );
            if !repeats {
                return Some(overlap);
            }
            if overlap >= longest || start == self.run.chain {
                return None;
            }
            overlap = (2 * overlap).min(longest);
        }
    }

    /// Reads a block again and again until several readings agree on its place. Drives miss it now
    /// and then, but not always by the same distance. Returns the shift that corrects the piece.
    fn anchor(
        &mut self,
        session: &mut Session<'_>,
        area: &Area,
        start: i32,
        piece: &Piece,
    ) -> Result<Option<i32>, Stop> {
        let search = search(session.params);
        let known = [piece.stretch()];
        // Silence and patterns fit everywhere.
        let sector = Lba((piece.start - self.offset).div_euclid(PER_SECTOR));
        if align(&known, piece.start, &piece.audio, search) != Fit::Unique(0) {
            // Behind a seam the guess is reported anyway.
            if self.run.pieces.is_empty() && !is_constant(&piece.audio) {
                session.warn(Warning::PlaceUncertain { sector });
            }
            return Ok(None);
        }
        let place = self.usual_place(session, area, start, piece)?;
        if place.is_none() {
            session.warn(Warning::PlaceUncertain { sector });
        }
        // The other readings had to move by this much to fit this one, so this one is wrong.
        Ok(place.map(|shift| -shift))
    }

    /// How far most readings of these raw sectors are from the piece, which counts as one of them.
    /// `None` if there is no majority.
    fn usual_place(
        &mut self,
        session: &mut Session<'_>,
        area: &Area,
        start: i32,
        piece: &Piece,
    ) -> Result<Option<i32>, Stop> {
        let search = search(session.params);
        let known = [piece.stretch()];
        let count = (piece.audio.len() / SECTOR_BYTES) as i32;
        let equal = session.params.place_equal_readings;
        let winner = |votes: &BTreeMap<i32, u32>| {
            let all: u32 = votes.values().sum();
            let clear = |&(_, &votes): &(&i32, &u32)| votes >= equal && 2 * votes > all;
            votes.iter().find(clear).map(|(&shift, _)| shift)
        };
        let mut votes = BTreeMap::from([(0, 1)]);
        for _ in 1..session.params.place_max_readings {
            if winner(&votes).is_some() {
                break;
            }
            if !self.leave(session, area, start..start + count)? {
                break;
            }
            self.head = None;
            match session.read(Lba(start), count as u32) {
                Ok(block) => {
                    self.head = Some(start + count);
                    if let Fit::Unique(shift) = align(&known, piece.start, &block.audio, search) {
                        *votes.entry(shift).or_insert(0) += 1;
                    }
                }
                Err(ReadFailure::Unreadable) => {}
                Err(ReadFailure::Stop(stop)) => return Err(stop),
            }
        }
        Ok(winner(&votes))
    }

    /// Reads far away until these sectors must come from the disc again. `false` if there is not
    /// enough audio for that.
    fn leave(
        &mut self,
        session: &mut Session<'_>,
        area: &Area,
        raw: Range<i32>,
    ) -> Result<bool, Stop> {
        if session.freshness.oldest(raw.clone()) == Epoch::MAX {
            return Ok(true);
        }
        self.head = None;
        let program = &area.program;
        let block = self.block(session) as i32;
        let far = (session.freshness.flush as i32).max(block);
        // The far end first, then what lies before.
        let behind = (program.end - far).max(raw.end)..program.end;
        let before = program.start..raw.start.min(program.start + far);
        if ((behind.len() + before.len()) as i32) < far {
            return Ok(false);
        }
        for range in [behind, before] {
            for at in range.clone().step_by(block as usize) {
                let to = (at + block).min(range.end);
                if self.known_bad(at..to) {
                    continue;
                }
                match session.read(Lba(at), (to - at) as u32) {
                    Ok(_) | Err(ReadFailure::Unreadable) => {}
                    Err(ReadFailure::Stop(stop)) => return Err(stop),
                }
                if session.freshness.oldest(raw.clone()) == Epoch::MAX {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Adds a fitted piece. Known audio is not replaced.
    fn append(&mut self, mut piece: Piece, end: i32) {
        piece.cut(end);
        if piece.start > end {
            // A guess that leaves a hole: move it to the end.
            piece.start = end;
        }
        self.run.push(piece);
    }

    /// One command. `None`: these sectors cannot be read now.
    fn command(
        &mut self,
        session: &mut Session<'_>,
        start: i32,
        count: i32,
    ) -> Result<Option<Piece>, Stop> {
        if self.bad.range(start..start + count).next().is_some()
            && (self.skip_bad || self.is_exhausted(session, start..start + count))
        {
            return Ok(None);
        }
        self.head = None;
        match session.read(Lba(start), count as u32) {
            Ok(Block {
                audio, c2, epochs, ..
            }) => {
                self.head = Some(start + count);
                self.bad
                    .retain(|raw, _| !(start..start + count).contains(raw));
                let marked = |c2: &Vec<u8>| c2.iter().any(|&byte| byte != 0);
                Ok(Some(Piece {
                    start: start * PER_SECTOR,
                    audio,
                    c2: c2.filter(marked),
                    epochs,
                }))
            }
            Err(ReadFailure::Unreadable) => Ok(None),
            Err(ReadFailure::Stop(stop)) => Err(stop),
        }
    }

    /// A single sector failed.
    fn fail(&mut self, session: &Session<'_>, area: &Area, raw: i32) {
        let speed = session.speed;
        if !self.is_exhausted(session, raw..raw + 1) && !(self.skip_bad && self.is_bad(raw)) {
            *self.bad.entry(raw).or_default().entry(speed).or_insert(0) += 1;
        }
        self.run.tried = Some((raw + 1) * PER_SECTOR);
        // Behind the edge it only means that the drive cannot overread here after all.
        if raw >= area.program.end {
            self.run.beyond = self.run.beyond.min(raw * PER_SECTOR);
        }
    }

    fn is_bad(&self, raw: i32) -> bool {
        self.bad.contains_key(&raw)
    }

    /// A raw sector among these used up its attempts at the present speed.
    fn is_exhausted(&self, session: &Session<'_>, mut raw: Range<i32>) -> bool {
        raw.any(|raw| {
            let tries = self
                .bad
                .get(&raw)
                .and_then(|tries| tries.get(&session.speed));
            tries.is_some_and(|&count| count >= session.params.attempts_per_speed)
        })
    }

    /// Whether another attempt at the present speed makes sense for a corrected sector.
    pub fn is_hopeless(&self, session: &Session<'_>, lba: i32) -> bool {
        self.is_exhausted(session, self.raw_sectors(lba..lba + 1))
    }

    /// The raw sectors that hold these corrected sectors, if the drive hits its place.
    pub fn raw_sectors(&self, sectors: Range<i32>) -> Range<i32> {
        self.raw(sectors.start).div_euclid(PER_SECTOR)..div_ceil(self.raw(sectors.end))
    }

    pub fn known_bad(&self, raw: Range<i32>) -> bool {
        self.bad.range(raw).next().is_some()
    }

    /// Reads sectors that were read before. Returns at least one sector.
    pub fn next_block_again(
        &mut self,
        session: &mut Session<'_>,
        area: &Area,
        at: i32,
        end: i32,
        image: &mut Readings,
    ) -> Result<Vec<Outcome>, Stop> {
        if self.accurate {
            let outcomes = self.next_block(session, area, at, end)?;
            for outcome in &outcomes {
                self.check_place(session.params, outcome, image)?;
            }
            return Ok(outcomes);
        }
        // Every block is fitted to the audio already there, so errors cannot add up.
        self.begin_run();
        let block = self.block(session) as i32;
        let end = end.min(at + (block - 2 * FIT_SPARE - 1).max(1));
        let raw = self.raw_sectors(at..end);
        let first = (raw.start - FIT_SPARE).max(area.readable.start);
        let last = (raw.end + FIT_SPARE).min(area.readable.end);
        self.run.tried = Some(first * PER_SECTOR);
        self.run.beyond = area.readable.end * PER_SECTOR;
        let mut from = first;
        while from < last {
            let count = block.min(last - from);
            self.read_halving(session, area, from, count)?;
            from += count;
        }
        let known = self.image(image, at - 2 * FIT_SPARE..end + 2 * FIT_SPARE)?;
        let known: Vec<Stretch<'_>> = known
            .iter()
            .map(|(start, audio)| Stretch {
                start: *start,
                audio: &audio[..],
            })
            .collect();
        for piece in &mut self.run.pieces {
            match align(&known, piece.start, &piece.audio, search(session.params)) {
                // Whichever shift it is, the data agree with the audio already there.
                Fit::Unique(shift) | Fit::Ambiguous(shift) => piece.start += shift,
                Fit::None => {
                    let place = piece.start..piece.end();
                    self.run.guessed.extend(place.step_by(SAMPLES_PER_SECTOR));
                }
            }
        }
        Ok((at..end).map(|lba| self.compose(area, lba)).collect())
    }

    /// The present result around a block, by raw samples.
    fn image(
        &self,
        readings: &mut Readings,
        sectors: Range<i32>,
    ) -> Result<Vec<KnownSector>, Stop> {
        let mut known = Vec::new();
        for lba in sectors {
            if let Some(data) = readings.data(lba)? {
                known.push((self.raw(lba), data));
            }
        }
        Ok(known)
    }

    /// A sector that looks quite different and fits elsewhere: no accurate stream after all.
    fn check_place(
        &self,
        params: &RipParams,
        outcome: &Outcome,
        image: &mut Readings,
    ) -> Result<(), Stop> {
        let (Some(reading), Some(before)) = (&outcome.reading, image.data(outcome.lba)?) else {
            return Ok(());
        };
        let different = (reading.data.as_chunks::<BYTES_PER_SAMPLE>().0.iter())
            .zip(before.as_chunks::<BYTES_PER_SAMPLE>().0)
            .filter(|(a, b)| a != b)
            .count();
        if different * 2 < SAMPLES_PER_SECTOR {
            return Ok(());
        }
        let around = outcome.lba - 2 * FIT_SPARE..outcome.lba + 2 * FIT_SPARE + 1;
        let known = self.image(image, around)?;
        let known: Vec<Stretch<'_>> = known
            .iter()
            .map(|(start, audio)| Stretch {
                start: *start,
                audio: &audio[..],
            })
            .collect();
        let start = self.raw(outcome.lba);
        match align(&known, start, &reading.data[..], search(params)) {
            Fit::Unique(shift) if shift != 0 => Err(Stop::StreamLost),
            _ => Ok(()),
        }
    }

    /// Builds a corrected sector from all pieces it lies in.
    fn compose(&self, area: &Area, lba: i32) -> Outcome {
        let wanted = self.raw(lba)..self.raw(lba + 1);
        let mut data = Box::new([0u8; SECTOR_BYTES]);
        let mut c2 = [0u8; C2_BYTES];
        let mut at = wanted.start;
        let mut padded = 0;
        let mut failed = false;
        let mut epochs: Option<RangeInclusive<Epoch>> = None;
        while at < wanted.end {
            let to = (at - wanted.start) as usize * BYTES_PER_SAMPLE;
            let piece = self
                .run
                .pieces
                .iter()
                .find(|piece| (piece.start..piece.end()).contains(&at));
            let next = if let Some(piece) = piece {
                let next = piece.end().min(wanted.end);
                let from = (at - piece.start) as usize * BYTES_PER_SAMPLE;
                let from = from..from + (next - at) as usize * BYTES_PER_SAMPLE;
                data[to..to + from.len()].copy_from_slice(&piece.audio[from.clone()]);
                if let Some(marks) = &piece.c2 {
                    move_bits(marks, from.clone(), &mut c2, to);
                }
                let sectors = from.start / SECTOR_BYTES..from.end.div_ceil(SECTOR_BYTES);
                for &epoch in &piece.epochs[sectors] {
                    epochs = Some(match epochs {
                        Some(all) => epoch.min(*all.start())..=epoch.max(*all.end()),
                        None => epoch..=epoch,
                    });
                }
                next
            } else {
                let next = self.next_known(at).min(wanted.end);
                // Whole sectors around the program that failed do not exist for this drive.
                let outside = at >= self.run.beyond || at < area.program.start * PER_SECTOR;
                let next = if outside && at < self.run.beyond {
                    next.min(area.program.start * PER_SECTOR)
                } else if outside {
                    next
                } else {
                    next.min(self.run.beyond)
                };
                if outside {
                    padded += (next - at) as u16;
                } else {
                    failed = true;
                }
                next
            };
            at = next;
        }
        let nothing = failed || usize::from(padded) == SAMPLES_PER_SECTOR;
        let marked = c2.iter().any(|&byte| byte != 0);
        Outcome {
            lba,
            reading: epochs.filter(|_| !nothing).map(|epochs| Reading {
                data,
                c2: marked.then(|| Box::new(c2)),
                epochs,
            }),
            padded,
            seam_ambiguous: self.run.guessed.iter().any(|at| wanted.contains(at)),
        }
    }

    fn next_known(&self, after: i32) -> i32 {
        self.run
            .pieces
            .iter()
            .map(|piece| piece.start)
            .filter(|&start| start > after)
            .min()
            .unwrap_or(i32::MAX)
    }
}

/// Known audio without holes. Where two pieces overlap, the earlier one counts.
fn samples(known: &[Stretch<'_>], wanted: Range<i32>) -> Vec<u8> {
    let mut audio = Vec::with_capacity(wanted.len() * BYTES_PER_SAMPLE);
    let mut at = wanted.start;
    for stretch in known {
        if (stretch.start..stretch.end().min(wanted.end)).contains(&at) {
            let from = (at - stretch.start) as usize * BYTES_PER_SAMPLE;
            let to = (stretch.end().min(wanted.end) - stretch.start) as usize * BYTES_PER_SAMPLE;
            audio.extend_from_slice(&stretch.audio[from..to]);
            at = stretch.end().min(wanted.end);
        }
    }
    audio
}

/// Two readings can miss their place in opposite directions, so their distance is up to twice as
/// large as a single miss.
fn search(params: &RipParams) -> Search {
    Search {
        max_shift: 2 * params.jitter_search_samples as i32,
        min_samples: params.jitter_match_samples as i32,
    }
}

fn div_ceil(samples: i32) -> i32 {
    (samples + PER_SECTOR - 1).div_euclid(PER_SECTOR)
}

/// Shifting it changes nothing.
fn is_constant(audio: &[u8]) -> bool {
    let mut samples = audio.as_chunks::<BYTES_PER_SAMPLE>().0.iter();
    samples
        .next()
        .is_none_or(|first| samples.all(|sample| sample == first))
}

/// Copies the C2 bits of the bytes `from` to the bytes starting at `to`.
fn move_bits(marks: &[u8], from: Range<usize>, target: &mut [u8; C2_BYTES], to: usize) {
    for (byte, place) in from.zip(to..) {
        if marks[byte / 8] & (0x80 >> (byte % 8)) != 0 {
            target[place / 8] |= 0x80 >> (place % 8);
        }
    }
}
