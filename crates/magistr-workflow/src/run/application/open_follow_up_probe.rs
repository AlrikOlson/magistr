use serde::{Deserialize, Serialize};

/// Probe details for one currently open follow-up item across the active run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFollowUpProbe {
    pub step_id: String,
    pub path: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub target_hash_at_open: Option<String>,
    #[serde(default)]
    pub read_watermark_seq: u64,
}
