use serde::{Deserialize, Serialize};

/// Broad category of a workspace file that may be affected by a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateKind {
    Source,
    Test,
    Doc,
}
