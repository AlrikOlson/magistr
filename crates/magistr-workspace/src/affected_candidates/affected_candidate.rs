use serde::{Deserialize, Serialize};

use super::{
    CandidateCause, CandidateConfidence, CandidateDisposition, CandidateKind, CandidateLocation,
    CandidateMatch,
};

/// One workspace file potentially affected by the recorded changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AffectedCandidate {
    pub path: String,
    pub content_hash: Option<String>,
    pub kind: CandidateKind,
    pub disposition: CandidateDisposition,
    pub confidence: CandidateConfidence,
    pub cause: CandidateCause,
    pub location: CandidateLocation,
    pub mention_count: usize,
    pub mention_file_count: Option<usize>,
    pub definition_count: Option<usize>,
    pub sibling_test: bool,
    pub matches: Vec<CandidateMatch>,
}
