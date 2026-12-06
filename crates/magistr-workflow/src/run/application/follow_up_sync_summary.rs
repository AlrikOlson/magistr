use serde::{Deserialize, Serialize};

/// Outcome of applying workspace follow-up observations to the current run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FollowUpSyncSummary {
    pub opened: Vec<String>,
    pub reopened: Vec<String>,
    pub cleared_looked_at: Vec<String>,
    pub cleared_changed: Vec<String>,
    pub skipped_foreign_session: bool,
    pub open_blocking_count: usize,
}
