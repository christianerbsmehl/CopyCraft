use copycraft_core::RipParams;
use serde::{Deserialize, Serialize};

use crate::{DriveIdentity, ReadCommand, Speed};

/// How far C2 reports of a drive may be believed (kernel-spec 4.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum C2Trust {
    /// A damaged disc has shown that reports and errors match.
    Trusted,
    #[default]
    Untrusted,
    /// The drive has none.
    None,
}

/// Damaged sectors seen so far, and how many of them C2 pointed to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2Evidence {
    pub faulty_sectors: u32,
    pub reported_sectors: u32,
}

impl C2Evidence {
    /// Without enough damage nothing is proven.
    pub fn trust(self, params: &RipParams) -> C2Trust {
        let enough = self.faulty_sectors >= params.c2_min_faulty_sectors;
        let hits = u64::from(self.reported_sectors) * 100;
        let wanted = u64::from(self.faulty_sectors) * u64::from(params.c2_min_hit_percent);
        if enough && hits >= wanted {
            C2Trust::Trusted
        } else {
            C2Trust::Untrusted
        }
    }
}

/// What the measurements say about a drive model (kernel-spec 4). The defaults are the cautious
/// answers for everything that is unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DriveProfile {
    pub identity: DriveIdentity,
    pub read_command: ReadCommand,
    pub accurate_stream: bool,
    /// `None`: could not be determined, the drive is unsafe.
    pub cache_sectors: Option<u32>,
    pub c2: C2Trust,
    pub c2_evidence: C2Evidence,
    /// Read offset in samples; `None` counts as 0 and is shown as "not determined".
    pub offset: Option<i32>,
    pub overread_in: bool,
    pub overread_out: bool,
    /// Speeds the drive really takes, ascending. Empty: only the highest speed is used.
    pub speeds: Vec<Speed>,
    /// Q data belong to the sector this far behind the requested one.
    pub q_shift: i32,
}

impl DriveProfile {
    /// Carries the experience of one rip on to the next.
    pub fn learn_c2(&mut self, seen: C2Evidence, params: &RipParams) {
        self.c2_evidence.faulty_sectors += seen.faulty_sectors;
        self.c2_evidence.reported_sectors += seen.reported_sectors;
        if self.c2 != C2Trust::None {
            self.c2 = self.c2_evidence.trust(params);
        }
    }

    pub fn is_unsafe(&self) -> bool {
        self.cache_sectors.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c2_earns_and_loses_trust() {
        let params = RipParams::default();
        let mut profile = DriveProfile::default();
        let seen = |faulty_sectors, reported_sectors| C2Evidence {
            faulty_sectors,
            reported_sectors,
        };
        profile.learn_c2(seen(49, 49), &params);
        assert_eq!(profile.c2, C2Trust::Untrusted);
        profile.learn_c2(seen(1, 1), &params);
        assert_eq!(profile.c2, C2Trust::Trusted);
        profile.learn_c2(seen(50, 40), &params);
        assert_eq!(profile.c2, C2Trust::Untrusted);
        profile.c2 = C2Trust::None;
        profile.learn_c2(seen(1000, 1000), &params);
        assert_eq!(profile.c2, C2Trust::None);
    }
}
