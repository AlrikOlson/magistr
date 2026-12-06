use serde::{Deserialize, Serialize};

/// Per-session cursor tracking the last workspace snapshot and read journal sequence.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FollowUpCursor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<serde_json::Value>,
    #[serde(default)]
    pub journal_seq: u64,
}
