use serde::{Deserialize, Serialize};

use super::BoundKind;

/// Record of a safety or output limit engaged while gathering affected candidates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundReached {
    pub kind: BoundKind,
    pub limit: usize,
    pub kept: usize,
    pub omitted: Option<usize>,
    pub subject: Option<String>,
    pub message: String,
}
