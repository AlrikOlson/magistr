use serde::{Deserialize, Serialize};

/// Whether a candidate should block completion review or be surfaced as informational context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateDisposition {
    Blocking,
    Shown,
}
