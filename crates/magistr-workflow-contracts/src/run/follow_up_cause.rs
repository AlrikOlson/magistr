//! Cause linking a changed file to a follow-up target.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Reason an edited file surfaced a follow-up on a target file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FollowUpCause {
    pub source_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_change: Option<String>,
    pub reason: String,
}
