use serde::{Deserialize, Serialize};

/// How well the data of one sector is founded (kernel-spec 7.3). Ordered from worst to best.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    /// No reading returned data; the content is silence.
    Missing,
    /// Data exists, but the readings do not support it well enough.
    Uncertain,
    /// Enough independent and equal readings. Equality is not proof.
    Repeated,
    /// Covered by an external database.
    Confirmed,
}

/// How hard the engine tries before it gives up on a sector (kernel-spec 7.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Fast,
    #[default]
    Thorough,
    Persistent,
}
