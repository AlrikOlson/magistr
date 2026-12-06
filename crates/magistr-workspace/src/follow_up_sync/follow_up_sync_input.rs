use serde::{Deserialize, Serialize};

use super::FollowUpSyncProbe;
use crate::snapshot::SourceSnapshot;

/// Input to observe workspace changes and read clearances for one workflow sync pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUpSyncInput {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub previous_snapshot: Option<SourceSnapshot>,
    #[serde(default)]
    pub since_journal_seq: u64,
    #[serde(default)]
    pub initialize_only: bool,
    #[serde(default)]
    pub open_probes: Vec<FollowUpSyncProbe>,
}
