use serde::{Deserialize, Serialize};

use super::FollowUpSyncProbe;

/// Input to observe workspace changes and read clearances for one workflow sync pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUpSyncInput {
    #[serde(default)]
    pub session_id: String,
    /// The revision of the observation this pass compares against, as an earlier
    /// pass returned it. The workspace keeps the observation itself.
    #[serde(default)]
    pub previous_revision: Option<String>,
    #[serde(default)]
    pub since_journal_seq: u64,
    #[serde(default)]
    pub initialize_only: bool,
    #[serde(default)]
    pub open_probes: Vec<FollowUpSyncProbe>,
}
