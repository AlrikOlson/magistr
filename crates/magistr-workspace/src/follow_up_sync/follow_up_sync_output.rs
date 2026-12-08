use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{FollowUpSyncCandidate, FollowUpSyncReadClearance};

/// Workspace observation returned by `WorkspaceService::observe_follow_ups`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUpSyncOutput {
    /// The revision of this pass's observation, kept by the workspace: the next
    /// pass names it as its `previous_revision`.
    pub current_revision: String,
    pub latest_journal_seq: u64,
    pub latest_read_seq: u64,
    pub edited_files: Vec<String>,
    pub read_cleared: Vec<FollowUpSyncReadClearance>,
    pub probed_current_hashes: BTreeMap<String, Option<String>>,
    pub candidates: Vec<FollowUpSyncCandidate>,
    pub notes: Vec<String>,
}
