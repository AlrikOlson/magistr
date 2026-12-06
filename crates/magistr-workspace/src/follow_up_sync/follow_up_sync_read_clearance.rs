use serde::{Deserialize, Serialize};

/// Open follow-up target cleared because the session read its current bytes after its watermark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUpSyncReadClearance {
    pub path: String,
    pub resolved_hash: String,
}
