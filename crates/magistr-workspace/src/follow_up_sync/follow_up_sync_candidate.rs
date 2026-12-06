use serde::{Deserialize, Serialize};

use super::FollowUpSyncCandidateCause;
use crate::affected_candidates::{CandidateConfidence, CandidateDisposition, CandidateKind};

/// Candidate follow-up surfaced from workspace changes since the prior baseline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUpSyncCandidate {
    pub path: String,
    pub kind: CandidateKind,
    pub disposition: CandidateDisposition,
    pub confidence: CandidateConfidence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    #[serde(default)]
    pub causes: Vec<FollowUpSyncCandidateCause>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_hash_at_open: Option<String>,
    #[serde(default)]
    pub read_watermark_seq: u64,
    #[serde(default)]
    pub affected_at_ms: u64,
}
