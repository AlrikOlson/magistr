//! Canonical follow-up record tracked on a run step.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::follow_up_cause::FollowUpCause;
use super::follow_up_confidence::FollowUpConfidence;
use super::follow_up_dismissal::FollowUpDismissal;
use super::follow_up_disposition::FollowUpDisposition;
use super::follow_up_kind::FollowUpKind;
use super::follow_up_location::FollowUpLocation;
use super::follow_up_status::FollowUpStatus;

/// Follow-up file or item surfaced from edits made during a step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StepFollowUp {
    pub path: String,
    pub kind: FollowUpKind,
    pub disposition: FollowUpDisposition,
    pub confidence: FollowUpConfidence,
    pub status: FollowUpStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub causes: Vec<FollowUpCause>,
    #[serde(default)]
    pub location: FollowUpLocation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_hash_at_open: Option<String>,
    #[serde(default)]
    pub read_watermark_seq: u64,
    #[serde(default)]
    pub affected_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed_to_step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed_from_step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissal: Option<FollowUpDismissal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_target_hash: Option<String>,
}

#[cfg(test)]
#[path = "step_follow_up.tests.rs"]
mod tests;
