use serde::{Deserialize, Serialize};

use super::FollowUpSyncCandidate;

/// Workspace file changes made outside Magistr tools and their follow-up candidates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideChangesOutput {
    pub outside_files: Vec<String>,
    pub candidates: Vec<FollowUpSyncCandidate>,
    /// The revision of this observation, kept by the workspace.
    pub current_revision: String,
    pub latest_journal_seq: u64,
    pub latest_read_seq: u64,
    pub initialized_baseline: bool,
}
