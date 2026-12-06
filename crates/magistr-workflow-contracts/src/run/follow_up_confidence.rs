//! Confidence level for a step follow-up match.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How strongly the change link to a follow-up file was established.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpConfidence {
    High,
    Medium,
    Low,
}
