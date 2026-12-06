//! Disposition for a step follow-up; decides whether completion is blocked.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Whether a follow-up blocks step or run completion or is informational only.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpDisposition {
    Blocking,
    Shown,
}
