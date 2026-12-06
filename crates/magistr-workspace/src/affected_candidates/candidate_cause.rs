use serde::{Deserialize, Serialize};

use crate::changed_symbols::SymbolChangeKind;

/// Which changed file and symbol triggered an affected candidate entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateCause {
    pub source_path: String,
    pub source_hash: Option<String>,
    pub symbol: Option<String>,
    pub symbol_change: Option<SymbolChangeKind>,
    pub reason: String,
}
