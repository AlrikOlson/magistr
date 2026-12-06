use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::run::FollowUpCursor;

use super::OpenFollowUpProbe;

/// Read-only snapshot passed to a host follow-up observer before completion checks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUpProbeSnapshot {
    pub cursors: BTreeMap<String, FollowUpCursor>,
    pub open_probes: Vec<OpenFollowUpProbe>,
    pub has_open_run: bool,
    pub active_step_id: Option<String>,
    #[serde(default)]
    pub open_count: usize,
    #[serde(default)]
    pub open_blocking_count: usize,
    #[serde(default)]
    pub last_reported_open_count: usize,
}
