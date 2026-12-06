use serde::{Deserialize, Serialize};

/// Open follow-up item checked against current workspace state and session reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUpSyncProbe {
    pub path: String,
    #[serde(default)]
    pub target_hash_at_open: Option<String>,
    #[serde(default)]
    pub read_watermark_seq: u64,
}
