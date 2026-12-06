use serde::{Deserialize, Serialize};

/// How strongly the workspace evidence links a candidate file to the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateConfidence {
    High,
    Medium,
    Low,
}
