use serde::{Deserialize, Serialize};

/// Input to record an external read (outside Magistr's read tool) against one or more sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalReadInput {
    #[serde(default)]
    pub session_ids: Vec<String>,
    pub path: String,
    #[serde(default)]
    pub start_line: Option<usize>,
    #[serde(default)]
    pub end_line: Option<usize>,
}
