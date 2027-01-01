//! All readings of a rip and what follows from them (kernel-spec 7).

use std::{io, ops::Range};

use copycraft_core::{Confidence, EffortLimits, Lba, RipParams, C2_BYTES, SECTOR_BYTES};
use copycraft_drive::{C2Evidence, C2Trust, Speed};

use crate::{
    freshness::{Epoch, RESTORED},
    reader::Reading,
    saved::{Bytes, SavedError},
    vote::{is_marked, vote, Ballot, Weights},
    AudioSource, DisputedSector, GradeRange, Note, Patch, ReadingReport, Reason, SectorStorage,
};

/// Two equal readings are enough where nothing ever pointed to an error.
const UNDISPUTED_READINGS: usize = 2;

pub(crate) type Data = Box<[u8; SECTOR_BYTES]>;

/// The circumstances of one reading. Its data is one of the variants of the sector.
#[derive(Clone, Debug)]
struct Meta {
    seq: u32,
    /// Pass of the rip, 1 being the first.
    pass: u32,
    variant: u16,
    drive: u8,
    speed: Speed,
    c2: Option<Box<[u8; C2_BYTES]>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Content {
    Variant(u16),
    /// Put together by the vote; no reading looked like this.
    Composite(Data),
}

/// What the vote says about a sector.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Verdict {
    content: Content,
    margin: u32,
    /// Readings that are equal to the result in the whole sector.
    equal: usize,
}

#[derive(Clone, Debug, Default)]
struct Record {
    metas: Vec<Meta>,
    /// CRC-32 of variant 0. After an interruption it tells whether the storage still has it.
    first_crc: u32,
    /// Variant 0 is in the storage, the others are here.
    others: Vec<Data>,
    /// Of the last vote; empty after a new reading.
    verdict: Option<Verdict>,
    /// The content a database confirmed. Later readings do not change it any more.
    confirmed: Option<Content>,
    /// Goes before the vote until the end of the escalation: a reading or a repair that the
    /// parity data suggest.
    chosen: Option<Content>,
    /// The content comes from the parity data and not from the drive.
    repaired: bool,
    /// The parity data expect something else here.
    blamed: bool,
    /// Passes that tried the sector, and how many of them read it in any case.
    attempts: u32,
    planned: u32,
    /// Last command that fetched a part of a counted reading.
    epoch: Epoch,
    padded: u16,
    seam_ambiguous: bool,
}

/// How readings are judged.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rules {
    pub weights: Weights,
    pub limits: EffortLimits,
    pub trust: C2Trust,
    /// The cache is unknown, so no reading is surely independent.
    pub unsafe_drive: bool,
}

/// What a trial repair replaced.
pub(crate) struct Undo(Vec<(usize, Option<Content>, bool)>);

pub(crate) struct Readings {
    storage: Box<dyn SectorStorage>,
    ranges: Vec<Range<i32>>,
    records: Vec<Record>,
    rules: Rules,
    next_seq: u32,
    /// Number of the present pass.
    pub pass: u32,
}

impl Record {
    /// Something pointed to an error: readings differ or C2 was reported.
    fn is_disputed(&self) -> bool {
        !self.others.is_empty() || self.metas.iter().any(|meta| meta.c2.is_some())
    }
}

impl Readings {
    /// For the sectors in `ranges`, which are sorted and do not overlap.
    pub fn new(storage: Box<dyn SectorStorage>, ranges: Vec<Range<i32>>, rules: Rules) -> Self {
        let sectors = ranges.iter().map(ExactSizeIterator::len).sum();
        Self {
            storage,
            ranges,
            records: vec![Record::default(); sectors],
            rules,
            next_seq: 0,
            pass: 0,
        }
    }

    pub fn sectors(&self) -> impl Iterator<Item = i32> + '_ {
        self.ranges.iter().cloned().flatten()
    }

    fn index(&self, lba: i32) -> Option<usize> {
        let mut before = 0;
        for range in &self.ranges {
            if range.contains(&lba) {
                return Some(before + (lba - range.start) as usize);
            }
            before += range.len();
        }
        None
    }

    fn stored(&mut self, index: usize) -> io::Result<Data> {
        let mut data = Box::new([0; SECTOR_BYTES]);
        self.storage.read(index, &mut data)?;
        Ok(data)
    }

    /// Counts a reading. `false` if its data may have been in the drive's cache since an earlier
    /// one; then nothing changes.
    pub fn add(&mut self, lba: i32, reading: Reading, speed: Speed) -> io::Result<bool> {
        let Some(index) = self.index(lba) else {
            return Ok(true);
        };
        let record = &self.records[index];
        if !record.metas.is_empty() && *reading.epochs.start() <= record.epoch {
            return Ok(false);
        }
        let variant = if self.records[index].metas.is_empty() {
            self.storage.write(index, &reading.data)?;
            self.records[index].first_crc = crc32fast::hash(&reading.data[..]);
            0
        } else if *self.stored(index)? == *reading.data {
            0
        } else {
            let others = &mut self.records[index].others;
            let known = others.iter().position(|other| *other == reading.data);
            1 + known.unwrap_or_else(|| {
                others.push(reading.data);
                others.len() - 1
            })
        };
        let record = &mut self.records[index];
        record.metas.push(Meta {
            seq: self.next_seq,
            pass: self.pass,
            variant: variant as u16,
            drive: 0,
            speed,
            c2: reading.c2,
        });
        record.verdict = None;
        record.epoch = *reading.epochs.end();
        self.next_seq += 1;
        Ok(true)
    }

    /// Lets all readings of a sector vote. `None` without any reading.
    fn verdict(&mut self, index: usize) -> io::Result<Option<&Verdict>> {
        if self.records[index].metas.is_empty() {
            return Ok(None);
        }
        let record = &mut self.records[index];
        if record.verdict.is_none() && !record.is_disputed() {
            let equal = record.metas.len();
            let weights = self.rules.weights;
            record.verdict = Some(Verdict {
                content: Content::Variant(0),
                margin: (equal as u32 * weights.clean).min(weights.cap),
                equal,
            });
        }
        if self.records[index].verdict.is_none() {
            let first = self.stored(index)?;
            let record = &self.records[index];
            let variant = |number: u16| match number {
                0 => &first,
                other => &record.others[usize::from(other) - 1],
            };
            let ballots: Vec<Ballot<'_>> = record
                .metas
                .iter()
                .map(|meta| Ballot {
                    seq: meta.seq,
                    drive: meta.drive,
                    data: variant(meta.variant),
                    c2: meta.c2.as_deref(),
                })
                .collect();
            let decision = vote(&ballots, self.rules.weights);
            self.records[index].verdict = decision.map(|decision| {
                let equal = ballots.iter().filter(|b| *b.data == *decision.data).count();
                let content = (0..=record.others.len() as u16)
                    .find(|&number| *variant(number) == decision.data)
                    .map_or(Content::Composite(decision.data), Content::Variant);
                Verdict {
                    content,
                    margin: decision.margin,
                    equal,
                }
            });
        }
        Ok(self.records[index].verdict.as_ref())
    }

    /// Forgets everything but these sectors and starts over.
    pub fn keep_only(&mut self, kept: &[Range<i32>]) {
        let sectors = self.ranges.iter().cloned().flatten();
        for (lba, record) in sectors.zip(&mut self.records) {
            if !kept.iter().any(|range| range.contains(&lba)) {
                *record = Record::default();
            }
        }
        self.pass = 0;
    }

    /// Up to `most` known sectors that end right before `lba`, in their order.
    pub fn known_before(&mut self, lba: i32, most: u32) -> io::Result<Vec<Data>> {
        let before = (lba - most as i32..lba).rev();
        let before: Vec<i32> = before
            .take_while(|&lba| self.has_data(lba) || self.is_confirmed(lba))
            .collect();
        let sectors = before.into_iter().rev().map(|lba| self.data(lba));
        Ok(sectors
            .collect::<io::Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    pub fn mark_seam(&mut self, lba: i32) {
        if let Some(index) = self.index(lba) {
            self.records[index].seam_ambiguous = true;
        }
    }

    /// Notes how many samples of the sector were filled with silence.
    pub fn set_padding(&mut self, lba: i32, samples: u16) {
        if let Some(index) = self.index(lba) {
            self.records[index].padded = samples;
        }
    }

    pub fn padding(&self, range: Range<i32>) -> u32 {
        range
            .filter_map(|lba| self.index(lba))
            .map(|index| u32::from(self.records[index].padded))
            .sum()
    }

    pub fn confirm(&mut self, covered: Range<Lba>) -> io::Result<()> {
        for lba in covered.start.0..covered.end.0 {
            if let Some(index) = self.index(lba) {
                if self.records[index].confirmed.is_none() {
                    // A match also proves the silence that stands for unread sectors.
                    let content = self.present(index)?;
                    let content =
                        content.unwrap_or_else(|| Content::Composite(Box::new([0; SECTOR_BYTES])));
                    self.records[index].confirmed = Some(content);
                }
            }
        }
        Ok(())
    }

    pub fn is_confirmed(&self, lba: i32) -> bool {
        self.index(lba)
            .is_some_and(|index| self.records[index].confirmed.is_some())
    }

    /// Takes confirmations back, because a part of what was confirmed got lost.
    pub fn unconfirm(&mut self, sectors: Range<i32>) {
        for lba in sectors {
            if let Some(index) = self.index(lba) {
                self.records[index].confirmed = None;
                self.records[index].repaired = false;
            }
        }
    }

    /// Nobody tried to read the sector so far, and nobody needs to know its content.
    pub fn is_untried(&self, lba: i32) -> bool {
        self.index(lba).is_some_and(|index| {
            let record = &self.records[index];
            record.attempts == 0 && record.confirmed.is_none()
        })
    }

    /// Whether the sector has a reading of this pass.
    pub fn was_read_in(&self, lba: i32, pass: u32) -> bool {
        self.index(lba).is_some_and(|index| {
            let metas = &self.records[index].metas;
            metas.iter().any(|meta| meta.pass == pass)
        })
    }

    pub fn storage(&mut self) -> &mut dyn SectorStorage {
        &mut *self.storage
    }

    pub fn contains(&self, lba: i32) -> bool {
        self.index(lba).is_some()
    }

    pub fn is_repaired(&self, lba: i32) -> bool {
        self.index(lba)
            .is_some_and(|index| self.records[index].repaired)
    }

    /// Whether the sector is uncertain or missing.
    pub fn is_troubled(&mut self, lba: i32) -> io::Result<bool> {
        Ok(self.grade(lba)?.confidence < Confidence::Repeated)
    }

    /// Notes that the parity data expect other content.
    pub fn blame(&mut self, lba: i32) {
        if let Some(index) = self.index(lba) {
            self.records[index].blamed = true;
        }
    }

    /// Prefers a reading with this CRC-32, if there is one.
    pub fn choose(&mut self, lba: i32, crc: u32) -> io::Result<bool> {
        let Some(index) = self.index(lba) else {
            return Ok(false);
        };
        if self.records[index].chosen.is_some() {
            return Ok(true);
        }
        if self.records[index].metas.is_empty() {
            return Ok(false);
        }
        for number in 0..=self.records[index].others.len() as u16 {
            let content = Content::Variant(number);
            if crc32fast::hash(&self.content(index, content.clone())?[..]) == crc {
                self.records[index].chosen = Some(content);
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Puts in repaired content for a trial. Returns what [`Self::undo`] needs.
    pub fn patch(&mut self, patches: &[Patch]) -> Undo {
        let mut undo = Vec::new();
        for patch in patches {
            if let Some(index) = self.index(patch.sector.0) {
                let record = &mut self.records[index];
                let content = Content::Composite(patch.data.clone());
                undo.push((index, record.chosen.replace(content), record.repaired));
                record.repaired = true;
            }
        }
        Undo(undo)
    }

    pub fn undo(&mut self, undo: Undo) {
        for (index, chosen, repaired) in undo.0.into_iter().rev() {
            self.records[index].chosen = chosen;
            self.records[index].repaired = repaired;
        }
    }

    /// Without a confirmation the vote of the readings counts.
    pub fn drop_choices(&mut self) {
        for record in &mut self.records {
            record.chosen = None;
        }
    }

    pub fn has_data(&self, lba: i32) -> bool {
        self.reading_count(lba) > 0
    }

    pub fn reading_count(&self, lba: i32) -> usize {
        self.index(lba)
            .map_or(0, |index| self.records[index].metas.len())
    }

    /// Whether data fetched by command `epoch` would count as another reading.
    pub fn would_count(&self, lba: i32, epoch: Epoch) -> bool {
        self.index(lba).is_none_or(|index| {
            let record = &self.records[index];
            record.metas.is_empty() || epoch > record.epoch
        })
    }

    /// Whether more readings of the sector are worth the time (kernel-spec 7.2).
    pub fn is_open(&mut self, lba: i32) -> io::Result<bool> {
        let limits = self.rules.limits;
        let Some(index) = self.index(lba) else {
            return Ok(false);
        };
        if self.records[index].confirmed.is_some() {
            return Ok(false);
        }
        let Some(verdict) = self.verdict(index)? else {
            return Ok(true);
        };
        let (margin, equal) = (verdict.margin, verdict.equal);
        let record = &self.records[index];
        if record.metas.len() >= limits.max_readings as usize {
            return Ok(false);
        }
        Ok(if record.is_disputed() {
            // Equal readings can still come. A report of a trusted C2 stays, though, and nobody waits
            // for an untrusted one to be silent: sooner or later it is, also about an error (D46).
            let reported = record.metas.iter().any(|meta| meta.c2.is_some());
            let provable = !(reported && self.rules.trust == C2Trust::Trusted);
            margin < limits.min_margin
                || record.metas.len() < UNDISPUTED_READINGS
                || (provable && equal < limits.equal_readings as usize)
        } else {
            record.metas.len() < UNDISPUTED_READINGS
        })
    }

    /// Kernel-spec 7.3: the first line that applies.
    pub fn grade(&mut self, lba: i32) -> io::Result<GradeRange> {
        let rules = self.rules;
        let mut grade = GradeRange {
            from: Lba(lba),
            to: Lba(lba + 1),
            confidence: Confidence::Missing,
            reasons: Vec::new(),
            notes: Vec::new(),
        };
        let Some(index) = self.index(lba) else {
            return Ok(grade);
        };
        let verdict = self.verdict(index)?.cloned();
        let record = &self.records[index];
        let reported = record.metas.iter().any(|meta| meta.c2.is_some());
        let trusted = rules.trust == C2Trust::Trusted;
        let reported_equal = |content: &Content| {
            let same = |meta: &&Meta| matches!(content, Content::Variant(v) if *v == meta.variant);
            let equal = record.metas.iter().filter(same);
            equal.filter(|meta| meta.c2.is_some()).count()
        };
        if !record.others.is_empty() {
            grade.notes.push(Note::Differed);
        }
        if reported && !trusted {
            grade.notes.push(Note::C2Hint);
        }
        if record.padded > 0 && !record.repaired {
            grade.notes.push(Note::Padded);
        }
        if record.repaired && record.confirmed.is_some() {
            grade.notes.push(Note::Repaired);
        }
        if record.confirmed.is_some() {
            grade.confidence = Confidence::Confirmed;
            return Ok(grade);
        }
        let Some(verdict) = verdict else {
            return Ok(grade);
        };
        let (margin, equal) = if record.is_disputed() {
            let limits = rules.limits;
            (limits.min_margin, limits.equal_readings as usize)
        } else {
            (0, UNDISPUTED_READINGS)
        };
        let composite = matches!(verdict.content, Content::Composite(_));
        // Damage that always reads the same is noticed by nothing else (D43).
        let clean = verdict
            .equal
            .saturating_sub(reported_equal(&verdict.content));
        let doubted = reported && (trusted || (!composite && clean < equal));
        let once = record.metas.len() < UNDISPUTED_READINGS;
        grade.reasons = [
            (verdict.margin < margin && !once, Reason::SmallMargin),
            (verdict.equal < equal && !once, Reason::TooFewEqual),
            (composite, Reason::Composite),
            (doubted, Reason::C2Reported),
            (record.seam_ambiguous, Reason::SeamAmbiguous),
            (rules.unsafe_drive, Reason::UnsafeDrive),
            (once, Reason::ReadOnce),
            (record.blamed, Reason::ParityContradicts),
        ]
        .into_iter()
        .filter_map(|(applies, reason)| applies.then_some(reason))
        .collect();
        grade.confidence = if grade.reasons.is_empty() {
            Confidence::Repeated
        } else {
            Confidence::Uncertain
        };
        Ok(grade)
    }

    /// The readings of a sector that something is or was wrong with.
    pub fn disputed(&mut self, lba: i32) -> io::Result<Option<DisputedSector>> {
        let Some(index) = self.index(lba) else {
            return Ok(None);
        };
        if !self.records[index].is_disputed() {
            return Ok(None);
        }
        let margin = self.verdict(index)?.map_or(0, |verdict| verdict.margin);
        let marks = |c2: &Option<Box<[u8; C2_BYTES]>>| {
            let c2 = c2.iter().flat_map(|c2| c2.iter());
            c2.map(|byte| byte.count_ones()).sum()
        };
        let readings = self.records[index].metas.iter().map(|meta| ReadingReport {
            pass: meta.pass,
            variant: meta.variant,
            speed: meta.speed,
            marked_bytes: marks(&meta.c2),
        });
        Ok(Some(DisputedSector {
            sector: Lba(lba),
            margin,
            readings: readings.collect(),
        }))
    }

    /// Notes that a pass tried this sector.
    pub fn note_attempt(&mut self, lba: i32, planned: bool) {
        if let Some(index) = self.index(lba) {
            self.records[index].attempts += 1;
            self.records[index].planned += u32::from(planned);
        }
    }

    /// Planned readings by actual ones, in tenths of a percent (kernel-spec 7.3).
    pub fn quality(&self, sectors: Range<i32>) -> u32 {
        let records = || {
            let indexes = sectors.clone().filter_map(|lba| self.index(lba));
            indexes.map(|index| &self.records[index])
        };
        let attempts: u64 = records().map(|record| u64::from(record.attempts)).sum();
        let planned: u64 = records().map(|record| u64::from(record.planned)).sum();
        (1000 * planned).checked_div(attempts).unwrap_or(0) as u32
    }

    /// Compares C2 with the errors that rereading or a database brought to light
    /// (kernel-spec 4.2).
    pub fn c2_evidence(&mut self, params: &RipParams) -> io::Result<C2Evidence> {
        let mut evidence = C2Evidence::default();
        for index in 0..self.records.len() {
            let record = &self.records[index];
            if record.others.is_empty() {
                continue;
            }
            let truth = match record.confirmed.clone() {
                Some(content) => content,
                None => match self.verdict(index)? {
                    Some(v) if v.margin >= params.thorough.min_margin => v.content.clone(),
                    _ => continue,
                },
            };
            let truth = self.content(index, truth)?;
            let (mut wrong, mut marked) = (0u32, 0u32);
            let first = self.stored(index)?;
            let record = &self.records[index];
            for meta in &record.metas {
                let data = match meta.variant {
                    0 => &first,
                    other => &record.others[usize::from(other) - 1],
                };
                let c2 = meta.c2.as_deref();
                for byte in (0..SECTOR_BYTES).filter(|&byte| data[byte] != truth[byte]) {
                    wrong += 1;
                    marked += u32::from(is_marked(c2, byte));
                }
            }
            if wrong > 0 {
                evidence.faulty_sectors += 1;
                let hit = marked * 100 >= wrong * params.c2_min_hit_percent;
                evidence.reported_sectors += u32::from(hit);
            }
        }
        Ok(evidence)
    }

    pub fn count(&self) -> u64 {
        self.records.iter().map(|r| r.metas.len() as u64).sum()
    }

    /// The current result for one sector; silence where nothing was read.
    pub fn result(&mut self, lba: i32) -> io::Result<[u8; SECTOR_BYTES]> {
        Ok(self.data(lba)?.map_or([0; SECTOR_BYTES], |data| *data))
    }

    /// The current result, if anything was read.
    pub fn data(&mut self, lba: i32) -> io::Result<Option<Data>> {
        let Some(index) = self.index(lba) else {
            return Ok(None);
        };
        self.present(index)?
            .map(|content| self.content(index, content))
            .transpose()
    }

    fn present(&mut self, index: usize) -> io::Result<Option<Content>> {
        let record = &self.records[index];
        let settled = record
            .confirmed
            .as_ref()
            .or(record.chosen.as_ref())
            .cloned();
        Ok(match settled {
            Some(content) => Some(content),
            None => self.verdict(index)?.map(|verdict| verdict.content.clone()),
        })
    }

    fn content(&mut self, index: usize, content: Content) -> io::Result<Data> {
        Ok(match content {
            Content::Composite(data) => data,
            Content::Variant(0) => self.stored(index)?,
            Content::Variant(other) => self.records[index].others[usize::from(other) - 1].clone(),
        })
    }

    /// CRC-32 of what one pass alone read, or `None` if the pass missed a sector. `result` is the
    /// one of the current result: a pass that read just that need not be looked at again.
    pub fn pass_crc(
        &mut self,
        sectors: Range<i32>,
        pass: u32,
        result: u32,
    ) -> io::Result<Option<u32>> {
        let mut read = Vec::with_capacity(sectors.len());
        let mut same = true;
        for lba in sectors {
            let Some(index) = self.index(lba) else {
                return Ok(None);
            };
            let metas = &self.records[index].metas;
            let Some(meta) = metas.iter().find(|meta| meta.pass == pass) else {
                return Ok(None);
            };
            let content = Content::Variant(meta.variant);
            same &= self.present(index)?.as_ref() == Some(&content);
            read.push((index, content));
        }
        if same {
            return Ok(Some(result));
        }
        let mut crc = crc32fast::Hasher::new();
        for (index, content) in read {
            crc.update(&self.content(index, content)?[..]);
        }
        Ok(Some(crc.finalize()))
    }
}

/// Bits of a saved record.
mod flag {
    pub const REPAIRED: u8 = 1;
    pub const BLAMED: u8 = 2;
    pub const SEAM_AMBIGUOUS: u8 = 4;
    /// Content the database confirmed: one of the variants, or its bytes.
    pub const CONFIRMED_VARIANT: u8 = 8;
    pub const CONFIRMED_COMPOSITE: u8 = 16;
    /// Nothing happened to this sector so far. Nothing else follows.
    pub const EMPTY: u8 = 128;
}

/// Saving and restoring (kernel-spec 7.5).
impl Readings {
    /// Appends everything but the first variants, which the storage has.
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend((self.records.len() as u32).to_le_bytes());
        out.extend(self.next_seq.to_le_bytes());
        out.extend(self.pass.to_le_bytes());
        for record in &self.records {
            record.encode(out);
        }
    }

    /// Reads what [`Self::encode`] wrote and compares every first variant with its checksum. Also
    /// returns how many sectors do not match any more; those are forgotten.
    pub fn decode(
        storage: Box<dyn SectorStorage>,
        ranges: Vec<Range<i32>>,
        rules: Rules,
        saved: &[u8],
    ) -> Result<(Self, u32), SavedError> {
        let mut readings = Self::new(storage, ranges, rules);
        let mut saved = Bytes(saved);
        if saved.u32()? as usize != readings.records.len() {
            return Err(SavedError::Damaged);
        }
        readings.next_seq = saved.u32()?;
        readings.pass = saved.u32()?;
        let mut lost = 0;
        for index in 0..readings.records.len() {
            let record = Record::decode(&mut saved)?;
            if !record.metas.is_empty() {
                let stored = readings.stored(index);
                if !stored.is_ok_and(|data| crc32fast::hash(&data[..]) == record.first_crc) {
                    lost += 1;
                    continue;
                }
            }
            readings.records[index] = record;
        }
        Ok((readings, lost))
    }
}

impl Record {
    fn encode(&self, out: &mut Vec<u8>) {
        if self.metas.is_empty() && self.attempts == 0 && self.confirmed.is_none() {
            out.push(flag::EMPTY);
            return;
        }
        // A repair on trial is not saved, and neither is a preference of the escalation.
        let repaired = self.repaired && self.confirmed.is_some();
        let flags = [
            (repaired, flag::REPAIRED),
            (self.blamed, flag::BLAMED),
            (self.seam_ambiguous, flag::SEAM_AMBIGUOUS),
            (
                matches!(self.confirmed, Some(Content::Variant(_))),
                flag::CONFIRMED_VARIANT,
            ),
            (
                matches!(self.confirmed, Some(Content::Composite(_))),
                flag::CONFIRMED_COMPOSITE,
            ),
        ];
        out.push(flags.iter().filter(|(on, _)| *on).map(|(_, bit)| bit).sum());
        out.extend(self.attempts.to_le_bytes());
        out.extend(self.planned.to_le_bytes());
        out.extend(self.padded.to_le_bytes());
        out.extend(self.first_crc.to_le_bytes());
        out.extend((self.metas.len() as u32).to_le_bytes());
        for meta in &self.metas {
            out.extend(meta.seq.to_le_bytes());
            out.extend(meta.pass.to_le_bytes());
            out.extend(meta.variant.to_le_bytes());
            out.push(meta.drive);
            out.extend(meta.speed.0.to_le_bytes());
            out.push(meta.c2.is_some().into());
            out.extend(meta.c2.iter().flat_map(|c2| c2.iter()));
        }
        out.extend((self.others.len() as u16).to_le_bytes());
        out.extend(self.others.iter().flat_map(|data| data.iter()));
        match &self.confirmed {
            Some(Content::Variant(variant)) => out.extend(variant.to_le_bytes()),
            Some(Content::Composite(data)) => out.extend(&data[..]),
            None => {}
        }
    }

    fn decode(saved: &mut Bytes<'_>) -> Result<Self, SavedError> {
        let flags = saved.u8()?;
        if flags == flag::EMPTY {
            return Ok(Self::default());
        }
        let is = |bit| flags & bit != 0;
        let mut record = Self {
            repaired: is(flag::REPAIRED),
            blamed: is(flag::BLAMED),
            seam_ambiguous: is(flag::SEAM_AMBIGUOUS),
            attempts: saved.u32()?,
            planned: saved.u32()?,
            padded: saved.u16()?,
            first_crc: saved.u32()?,
            epoch: RESTORED,
            ..Self::default()
        };
        for _ in 0..saved.u32()? {
            record.metas.push(Meta {
                seq: saved.u32()?,
                pass: saved.u32()?,
                variant: saved.u16()?,
                drive: saved.u8()?,
                speed: Speed(saved.u16()?),
                c2: match saved.u8()? {
                    0 => None,
                    _ => Some(Box::new(saved.array()?)),
                },
            });
        }
        for _ in 0..saved.u16()? {
            record.others.push(Box::new(saved.array()?));
        }
        if is(flag::CONFIRMED_VARIANT) {
            record.confirmed = Some(Content::Variant(saved.u16()?));
        } else if is(flag::CONFIRMED_COMPOSITE) {
            record.confirmed = Some(Content::Composite(Box::new(saved.array()?)));
        }
        let confirmed = match record.confirmed {
            Some(Content::Variant(variant)) => Some(variant),
            _ => None,
        };
        let mut variants = record
            .metas
            .iter()
            .map(|meta| meta.variant)
            .chain(confirmed);
        if variants.any(|variant| usize::from(variant) > record.others.len()) {
            return Err(SavedError::Damaged);
        }
        Ok(record)
    }
}

/// Lets a verifier read the result and remembers a storage error for the engine.
pub(crate) struct ResultReader<'a> {
    pub readings: &'a mut Readings,
    pub error: Option<io::Error>,
}

impl AudioSource for ResultReader<'_> {
    fn sector(&mut self, lba: Lba) -> [u8; SECTOR_BYTES] {
        self.readings.result(lba.0).unwrap_or_else(|error| {
            self.error.get_or_insert(error);
            [0; SECTOR_BYTES]
        })
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use copycraft_core::Effort;
    use proptest::prelude::*;

    use super::*;
    use crate::MemoryStorage;

    fn rules(trust: C2Trust) -> Rules {
        let params = RipParams::default();
        Rules {
            weights: Weights::new(&params, trust),
            limits: params.limits(Effort::Thorough),
            trust,
            unsafe_drive: false,
        }
    }

    /// (value of a byte, C2 report)
    type Sample = (u8, bool);

    fn reading((value, marked): Sample) -> Reading {
        let mut data = Box::new([9; SECTOR_BYTES]);
        data[40] = value;
        let mut c2 = Box::new([0; C2_BYTES]);
        c2[5] = 0x80;
        Reading {
            data,
            c2: marked.then_some(c2),
            epochs: 0..=0,
        }
    }

    /// Adds an independent reading.
    fn add(readings: &mut Readings, sample: Sample) {
        let epoch = readings.next_seq + 1;
        let reading = Reading {
            epochs: epoch..=epoch,
            ..reading(sample)
        };
        assert!(readings.add(0, reading, Speed(40)).unwrap());
    }

    fn after(samples: &[Sample], trust: C2Trust) -> Readings {
        let mut readings =
            Readings::new(Box::new(MemoryStorage::default()), vec![0..1], rules(trust));
        for &sample in samples {
            add(&mut readings, sample);
        }
        readings
    }

    fn grade(samples: &[Sample], trust: C2Trust) -> Confidence {
        after(samples, trust).grade(0).unwrap().confidence
    }

    #[test]
    fn grades_follow_the_specification() {
        use C2Trust::{Trusted, Untrusted};
        use Confidence::{Missing, Repeated, Uncertain};
        let ok = (1, false);
        assert_eq!(grade(&[], Trusted), Missing);
        assert_eq!(grade(&[ok], Trusted), Uncertain);
        assert_eq!(grade(&[ok, ok], Trusted), Repeated);
        // One other reading, and the full margin is needed.
        let other = (2, false);
        assert_eq!(grade(&[other, ok, ok, ok, ok, ok], Trusted), Uncertain);
        assert_eq!(grade(&[other, ok, ok, ok, ok, ok, ok], Trusted), Repeated);
        // A report counts forever, but only if C2 is worth something.
        let marked = [&[(1, true)][..], &[ok; 20]].concat();
        assert_eq!(grade(&marked, Trusted), Uncertain);
        assert_eq!(grade(&marked, Untrusted), Repeated);
        // Bits from different readings.
        let mixed: Vec<Sample> = [1u8, 2, 4]
            .iter()
            .cycle()
            .take(30)
            .map(|&v| (v, false))
            .collect();
        let mut readings = after(&mixed, Trusted);
        assert_eq!(readings.result(0).unwrap()[40], 0);
        assert_eq!(readings.grade(0).unwrap().confidence, Uncertain);
    }

    #[test]
    fn rereading_goes_on_while_equal_readings_are_missing() {
        use C2Trust::{Trusted, Untrusted};
        // Every bit is clear, but no reading looked like the result.
        let differing = |marked| [1, 2, 4, 8, 16, 32, 64].map(|value| (value, marked));
        let mut readings = after(&differing(false), Untrusted);
        for _ in 0..3 {
            assert!(readings.is_open(0).unwrap());
            add(&mut readings, (0, false));
        }
        assert!(!readings.is_open(0).unwrap());
        assert_eq!(readings.grade(0).unwrap().confidence, Confidence::Repeated);

        // Nothing can make up for the report of a trusted C2.
        let mut samples = differing(false).to_vec();
        samples.push((0, true));
        assert!(!after(&samples, Trusted).is_open(0).unwrap());
        assert!(after(&samples, Untrusted).is_open(0).unwrap());
    }

    /// Whoever reads until C2 happens to be silent often enough gets every error approved.
    #[test]
    fn nobody_waits_for_c2_to_be_silent() {
        let mut readings = after(&[(1, true); 10], C2Trust::Untrusted);
        assert!(!readings.is_open(0).unwrap());
        assert_eq!(readings.grade(0).unwrap().confidence, Confidence::Uncertain);
    }

    #[test]
    fn a_reading_from_the_cache_does_not_count() {
        let mut readings = after(&[(1, false)], C2Trust::Trusted);
        let cached = Reading {
            epochs: 1..=5,
            ..reading((1, false))
        };
        assert!(!readings.add(0, cached, Speed(40)).unwrap());
        assert_eq!(readings.grade(0).unwrap().confidence, Confidence::Uncertain);
    }

    #[test]
    fn each_pass_has_the_checksum_of_what_it_read() {
        let mut readings = after(&[], C2Trust::Trusted);
        // The first pass was wrong; the second and the later ones agree.
        for value in [2, 1, 1, 1, 1, 1, 1] {
            readings.pass += 1;
            add(&mut readings, (value, false));
        }
        let crc = |value| crc32fast::hash(&reading((value, false)).data[..]);
        assert_eq!(readings.result(0).unwrap()[40], 1);
        let mut of_pass = |pass| readings.pass_crc(0..1, pass, crc(1)).unwrap();
        assert_eq!(
            [1, 2, 9].map(&mut of_pass),
            [Some(crc(2)), Some(crc(1)), None]
        );
    }

    #[test]
    fn confirmed_data_stay_as_they_are() {
        let mut readings = after(&[(1, false)], C2Trust::Trusted);
        readings.confirm(Lba(0)..Lba(1)).unwrap();
        for _ in 0..5 {
            add(&mut readings, (2, false));
        }
        assert_eq!(readings.result(0).unwrap()[40], 1);
        assert_eq!(readings.grade(0).unwrap().confidence, Confidence::Confirmed);
    }

    proptest! {
        #[test]
        fn the_order_of_readings_does_not_matter(
            samples in prop::collection::vec((0u8..4, any::<bool>()), 1..12),
            seed in any::<u64>(),
        ) {
            let mut one = after(&samples, C2Trust::Untrusted);
            let mut other = after(&samples, C2Trust::Untrusted);
            // The same readings, listed and stored in another order.
            let mut rng = copycraft_core::SplitMix64::new(seed);
            let mut metas = other.records[0].metas.clone();
            for last in (1..metas.len()).rev() {
                metas.swap(last, rng.below(last as u64 + 1) as usize);
            }
            let mut shuffled = Readings::new(
                Box::new(MemoryStorage::default()), vec![0..1], other.rules);
            for meta in &metas {
                let sample = samples[meta.seq as usize];
                add(&mut shuffled, sample);
                shuffled.records[0].metas.last_mut().unwrap().seq = meta.seq;
            }
            shuffled.records[0].verdict = None;
            prop_assert_eq!(one.result(0).unwrap(), shuffled.result(0).unwrap());
            prop_assert_eq!(one.grade(0).unwrap().confidence, shuffled.grade(0).unwrap().confidence);
            prop_assert_eq!(other.grade(0).unwrap().confidence, shuffled.grade(0).unwrap().confidence);
        }

        #[test]
        fn another_equal_reading_never_lowers_the_grade(
            samples in prop::collection::vec((0u8..4, any::<bool>()), 1..12),
            trusted in any::<bool>(),
        ) {
            let trust = if trusted { C2Trust::Trusted } else { C2Trust::Untrusted };
            let mut readings = after(&samples, trust);
            let before = readings.grade(0).unwrap().confidence;
            let result = readings.result(0).unwrap();
            add(&mut readings, (result[40], false));
            prop_assert!(readings.grade(0).unwrap().confidence >= before);
            prop_assert_eq!(readings.result(0).unwrap(), result);
        }
    }
}
