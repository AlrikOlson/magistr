//! Lifecycle status for a step follow-up; wire values serialize in snake_case.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Lifecycle state of a tracked follow-up item on a step.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpStatus {
    Open,
    LookedAt,
    Changed,
    Dismissed,
    HandedOff,
}
