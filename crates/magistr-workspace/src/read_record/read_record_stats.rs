use serde::{Deserialize, Serialize};

/// Retention and occupancy summary for a read record store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadRecordStats {
    pub entries: usize,
    pub max_entries: usize,
    pub sessions: usize,
    pub files: usize,
}
