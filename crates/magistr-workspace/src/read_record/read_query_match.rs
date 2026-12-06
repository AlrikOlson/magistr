use serde::{Deserialize, Serialize};

/// Result of checking whether a requested file range was previously read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadQueryMatch {
    pub file: String,
    pub start_line: usize,
    pub end_line: usize,
    pub read: bool,
    pub content_hash: Option<String>,
    pub recorded_at_ms: Option<u64>,
}
