use serde::{Deserialize, Serialize};

/// One normalized line range observed by a session at a specific content hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedRead {
    pub file: String,
    pub start_line: usize,
    pub end_line: usize,
    pub content_hash: String,
}
