use serde::{Deserialize, Serialize};

/// Where a session's follow-up observation stopped: the revision of the
/// workspace observation, which the workspace keeps in its snapshot archive,
/// and the journal position that observation covers. Without a revision the
/// session's next pass starts a new baseline.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FollowUpCursor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default)]
    pub journal_seq: u64,
}
