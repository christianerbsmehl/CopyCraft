use serde::{Deserialize, Serialize};

use crate::Effort;

/// Limits of one effort level (kernel-spec 7.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffortLimits {
    /// Every bit needs this margin before a disputed sector is settled.
    pub min_margin: u32,
    pub max_readings: u32,
    /// Equal whole readings a disputed sector needs to count as `repeated`.
    pub equal_readings: u32,
    pub window_budget_ms: u64,
    /// Time for rereading all damaged places of a disc together. `None`: no limit.
    #[serde(default)]
    pub disc_budget_ms: Option<u64>,
}

/// Every tunable number of the engine. Values marked (S) in the kernel specification are starting
/// values: calibrate them here and nowhere else.
///
/// Weights and margins of the vote are kept in tenths, so the result does not depend on rounding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RipParams {
    // 4.1 Cache measurement
    pub cache_probe_max_sectors: u32,
    pub cache_probe_samples: u32,
    /// An answer faster than this share of the best possible disc time came from the cache.
    pub cache_hit_time_percent: u32,
    pub cache_flush_percent: u32,
    pub cache_flush_extra: u32,
    pub cache_flush_min: u32,
    /// The n-th reading that is too fast to be true doubles `cache_flush`.
    pub cache_guard_strikes: u32,

    // 4.2 C2
    pub c2_min_faulty_sectors: u32,
    pub c2_min_hit_percent: u32,

    // 4 Drive profile
    pub accurate_stream_places: u32,
    pub accurate_stream_readings: u32,
    pub overread_sectors: u32,

    // 6.1 Seams
    pub overlap_check_interval: u32,
    pub jitter_overlap: u32,
    pub jitter_overlap_max: u32,
    pub jitter_search_samples: u32,
    pub jitter_match_samples: u32,
    /// Without accurate stream the place of a first block counts after so many equal readings,
    /// if they are more than half of all.
    pub place_equal_readings: u32,
    /// So often it is read at most.
    pub place_max_readings: u32,

    // 6.2 Windows
    pub window_min_sectors: u32,
    pub window_shift_max: u32,

    // 6.3 Errors, time limits, speed
    pub attempts_per_speed: u32,
    pub first_command_timeout_ms: u64,
    pub command_timeout_ms: u64,
    pub timeouts_before_ready_check: u32,
    pub timeouts_before_abort: u32,
    pub ready_wait_ms: u64,
    /// As long as nothing could be read at all, the first failure asks for so many places all over
    /// the disc at most, and at least for `unreadable_min_places`.
    pub unreadable_max_places: u32,
    pub unreadable_min_places: u32,
    /// After this time the smaller number is enough.
    pub unreadable_ms: u64,
    pub slower_after_passes: u32,
    pub speed_steps: Vec<u16>,

    // 7.2 Vote
    pub weight_clean: u32,
    pub weight_c2_trusted: u32,
    pub weight_c2_untrusted: u32,
    pub margin_cap_per_drive: u32,
    pub fast: EffortLimits,
    pub thorough: EffortLimits,
    pub persistent: EffortLimits,

    // 5 and 7.4 External check
    pub verify_timeout_ms: u64,
    pub min_database_count: u32,

    // 9 Pauses, indexes, identifiers
    pub q_block_sectors: u32,
    pub q_retry_shifts: u32,
    pub q_retry_max_shift: u32,
    pub index_probes_per_track: u32,
    pub code_readings: u32,

    // 10 Events
    pub progress_interval_ms: u64,
}

impl Default for RipParams {
    fn default() -> Self {
        Self {
            cache_probe_max_sectors: 4096,
            cache_probe_samples: 5,
            cache_hit_time_percent: 50,
            cache_flush_percent: 125,
            cache_flush_extra: 26,
            cache_flush_min: 64,
            cache_guard_strikes: 3,
            c2_min_faulty_sectors: 50,
            c2_min_hit_percent: 95,
            accurate_stream_places: 20,
            accurate_stream_readings: 3,
            overread_sectors: 10,
            overlap_check_interval: 1000,
            jitter_overlap: 3,
            jitter_overlap_max: 48,
            jitter_search_samples: 588,
            jitter_match_samples: 588,
            place_equal_readings: 4,
            place_max_readings: 12,
            window_min_sectors: 128,
            window_shift_max: 25,
            attempts_per_speed: 3,
            first_command_timeout_ms: 60_000,
            command_timeout_ms: 15_000,
            timeouts_before_ready_check: 2,
            timeouts_before_abort: 4,
            ready_wait_ms: 60_000,
            unreadable_max_places: 16,
            unreadable_min_places: 5,
            unreadable_ms: 20_000,
            slower_after_passes: 6,
            speed_steps: vec![16, 8, 4],
            weight_clean: 10,
            weight_c2_trusted: 1,
            weight_c2_untrusted: 5,
            margin_cap_per_drive: 80,
            fast: EffortLimits {
                min_margin: 40,
                max_readings: 16,
                equal_readings: 2,
                window_budget_ms: 60_000,
                disc_budget_ms: Some(10 * 60_000),
            },
            thorough: EffortLimits {
                min_margin: 50,
                max_readings: 48,
                equal_readings: 3,
                window_budget_ms: 5 * 60_000,
                disc_budget_ms: Some(60 * 60_000),
            },
            persistent: EffortLimits {
                min_margin: 80,
                max_readings: 80,
                equal_readings: 4,
                window_budget_ms: 20 * 60_000,
                disc_budget_ms: Some(4 * 60 * 60_000),
            },
            verify_timeout_ms: 10_000,
            min_database_count: 2,
            q_block_sectors: 24,
            q_retry_shifts: 8,
            q_retry_max_shift: 25,
            index_probes_per_track: 8,
            code_readings: 3,
            progress_interval_ms: 100,
        }
    }
}

impl RipParams {
    pub fn limits(&self, effort: Effort) -> EffortLimits {
        match effort {
            Effort::Fast => self.fast,
            Effort::Thorough => self.thorough,
            Effort::Persistent => self.persistent,
        }
    }

    pub fn limits_mut(&mut self, effort: Effort) -> &mut EffortLimits {
        match effort {
            Effort::Fast => &mut self.fast,
            Effort::Thorough => &mut self.thorough,
            Effort::Persistent => &mut self.persistent,
        }
    }

    /// Sectors to read elsewhere before the same place counts as read again (kernel-spec 4.1).
    /// Without a measured cache the largest size the probe can tell is assumed.
    pub fn cache_flush(&self, cache_sectors: Option<u32>) -> u32 {
        let cache = cache_sectors.unwrap_or(self.cache_probe_max_sectors);
        ((cache * self.cache_flush_percent).div_ceil(100) + self.cache_flush_extra)
            .max(self.cache_flush_min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_flush_follows_the_specification() {
        let params = RipParams::default();
        assert_eq!(params.cache_flush(Some(0)), 64);
        assert_eq!(params.cache_flush(Some(700)), 901);
        assert_eq!(params.cache_flush(Some(3)), 64);
        assert_eq!(params.cache_flush(None), 5146);
    }

    #[test]
    fn one_drive_can_reach_the_margin_of_every_level() {
        let params = RipParams::default();
        for effort in [Effort::Fast, Effort::Thorough, Effort::Persistent] {
            assert!(params.limits(effort).min_margin <= params.margin_cap_per_drive);
        }
    }
}
