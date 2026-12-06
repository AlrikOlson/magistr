use serde::{Deserialize, Serialize};

use super::{AffectedCandidate, BoundReached};

/// Affected workspace files partitioned into blocking and informational candidates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AffectedCandidatesReport {
    pub before_revision: String,
    pub after_revision: String,
    pub blocking: Vec<AffectedCandidate>,
    pub shown: Vec<AffectedCandidate>,
    pub truncated: bool,
    pub bounds_reached: Vec<BoundReached>,
    pub notes: Vec<String>,
}
