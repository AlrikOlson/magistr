use serde::{Deserialize, Serialize};

/// File and inclusive line range to check against a session's recorded reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadQueryRange {
    pub file: String,
    pub start_line: usize,
    pub end_line: usize,
}
