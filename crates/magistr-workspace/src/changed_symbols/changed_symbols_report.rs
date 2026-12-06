use serde::{Deserialize, Serialize};

use super::ChangedFileSymbols;

/// Symbol-level changes across every path differing between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedSymbolsReport {
    pub before_revision: String,
    pub after_revision: String,
    pub files: Vec<ChangedFileSymbols>,
}
