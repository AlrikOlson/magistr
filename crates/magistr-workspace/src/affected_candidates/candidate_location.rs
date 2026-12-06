use serde::{Deserialize, Serialize};

/// Where in a candidate file a symbol mention occurs, when located on a line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateLocation {
    pub line: Option<u64>,
    pub column: Option<u32>,
    pub excerpt: Option<String>,
}
