use serde::{Deserialize, Serialize};

use super::FollowUpSyncCandidate;
use crate::snapshot::SourceSnapshot;

/// Workspace file changes made outside Magistr tools and their follow-up candidates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideChangesOutput {
    pub outside_files: Vec<String>,
    pub candidates: Vec<FollowUpSyncCandidate>,
    pub current_snapshot: SourceSnapshot,
    pub latest_journal_seq: u64,
    pub latest_read_seq: u64,
    pub initialized_baseline: bool,
}
