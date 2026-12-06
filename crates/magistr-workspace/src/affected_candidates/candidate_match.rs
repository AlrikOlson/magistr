use serde::{Deserialize, Serialize};

use super::{CandidateCause, CandidateConfidence, CandidateDisposition, CandidateLocation};

/// One cause-specific match inside an affected candidate file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateMatch {
    pub disposition: CandidateDisposition,
    pub confidence: CandidateConfidence,
    pub cause: CandidateCause,
    pub location: CandidateLocation,
    pub locations: Vec<CandidateLocation>,
    pub mention_count: usize,
    pub mention_file_count: Option<usize>,
    pub definition_count: Option<usize>,
    pub sibling_test: bool,
}
