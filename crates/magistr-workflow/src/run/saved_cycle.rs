//! An unfinished or closed execution retained while another goal is selected.

use std::collections::BTreeMap;

use super::domain::{execution_identity::ExecutionIdentity, goal::Goal, step::Step};
use super::follow_up_cursor::FollowUpCursor;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SavedCycle {
    pub goal: Goal,
    pub steps: Vec<Step>,
    pub next_progress_id: u32,
    pub execution: ExecutionIdentity,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub follow_up_cursors: BTreeMap<String, FollowUpCursor>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) reported_open_follow_ups: BTreeMap<String, usize>,
    #[serde(default)]
    pub(crate) latest_read_seq: u64,
}
