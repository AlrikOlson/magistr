use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::run::FollowUpCursor;

use super::{IncomingFollowUp, ReadClearedFile};

/// Synchronized workspace observation applied to the current run's follow-ups.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyFollowUpSync {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub cursor: Option<FollowUpCursor>,
    #[serde(default)]
    pub latest_read_seq: u64,
    #[serde(default)]
    pub edited_files: Vec<String>,
    #[serde(default)]
    pub read_cleared: Vec<ReadClearedFile>,
    #[serde(default)]
    pub probed_current_hashes: BTreeMap<String, Option<String>>,
    #[serde(default)]
    pub candidates: Vec<IncomingFollowUp>,
}
