//! Recorded dismissal metadata for a step follow-up, including any reopening.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Dismissal record and optional reopening details for a follow-up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FollowUpDismissal {
    pub reason: String,
    pub decision_note: u64,
    pub dismissed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened_reason: Option<String>,
}
