use serde::{Deserialize, Serialize};

/// Tunable safety bounds for collecting and classifying affected candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AffectedCandidatesOptions {
    pub max_blocking_mention_files: usize,
    pub max_changed_symbols: usize,
    pub max_candidate_files_per_symbol: usize,
    pub max_rarity_probe_files: usize,
    pub max_mentions_per_file: usize,
    pub max_locations_per_match: usize,
    pub max_scan_bytes: usize,
    pub max_blocking_candidates: usize,
    pub max_shown_candidates: usize,
}

impl Default for AffectedCandidatesOptions {
    fn default() -> Self {
        Self {
            max_blocking_mention_files: 10,
            max_changed_symbols: 200,
            max_candidate_files_per_symbol: 200,
            max_rarity_probe_files: 999,
            max_mentions_per_file: 50,
            max_locations_per_match: 10,
            max_scan_bytes: 64 * 1024 * 1024,
            max_blocking_candidates: 200,
            max_shown_candidates: 100,
        }
    }
}
