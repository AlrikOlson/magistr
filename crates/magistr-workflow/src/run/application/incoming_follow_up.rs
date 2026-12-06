use serde::{Deserialize, Serialize};

use crate::run::domain::follow_up::{
    FollowUpCause, FollowUpConfidence, FollowUpDisposition, FollowUpKind, FollowUpLocation,
};

/// A candidate follow-up file observed from recent changes in a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingFollowUp {
    pub path: String,
    pub kind: FollowUpKind,
    pub disposition: FollowUpDisposition,
    pub confidence: FollowUpConfidence,
    #[serde(default)]
    pub location: FollowUpLocation,
    #[serde(default)]
    pub causes: Vec<FollowUpCause>,
    #[serde(default)]
    pub target_hash_at_open: Option<String>,
    #[serde(default)]
    pub read_watermark_seq: u64,
    #[serde(default)]
    pub affected_at_ms: u64,
}
