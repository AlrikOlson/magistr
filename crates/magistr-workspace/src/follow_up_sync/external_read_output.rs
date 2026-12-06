use serde::{Deserialize, Serialize};

use crate::read_record::RecordedRead;

/// Outcome of attempting to record an external read for follow-up clearance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalReadOutput {
    pub recorded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<RecordedRead>,
}
