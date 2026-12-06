use serde::{Deserialize, Serialize};

/// A follow-up target cleared because a compatible session read it after its watermark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadClearedFile {
    pub path: String,
    pub resolved_hash: String,
}
