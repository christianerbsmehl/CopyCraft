use copycraft_core::{Effort, RipParams};
use copycraft_drive::DriveProfile;
use serde::{Deserialize, Serialize};

/// What to do with tracks a database knows (kernel-spec 5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Check first, reread only what stays unconfirmed.
    #[default]
    Automatic,
    /// Read confirmed tracks a second time as well.
    AlwaysSecure,
    /// Stop after the first check.
    FastOnly,
}

/// When the parity data of a database may correct what the drive cannot read (kernel-spec 8.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairOrder {
    /// Before damaged places are reread, and now and then while they are.
    #[default]
    First,
    /// Only when rereading did not help.
    Last,
    Never,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RipJob {
    pub profile: DriveProfile,
    pub params: RipParams,
    pub mode: Mode,
    pub effort: Effort,
    /// Track numbers; `None` for all audio tracks.
    pub tracks: Option<Vec<u8>>,
    /// Look for pauses, indexes and codes before reading.
    pub structure: bool,
    pub repair: RepairOrder,
    /// Decides the start points of windows. Equal seeds make a run repeatable.
    pub seed: u64,
}

impl Default for RipJob {
    fn default() -> Self {
        Self {
            profile: DriveProfile::default(),
            params: RipParams::default(),
            mode: Mode::default(),
            effort: Effort::default(),
            tracks: None,
            structure: true,
            repair: RepairOrder::default(),
            seed: 0,
        }
    }
}
