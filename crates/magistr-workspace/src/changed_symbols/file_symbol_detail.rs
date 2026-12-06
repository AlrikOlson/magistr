use serde::{Deserialize, Serialize};

use super::{FileLevelReason, SymbolChange};

/// Symbol-level breakdown for one changed file, or why it stayed at file granularity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "granularity", rename_all = "snake_case")]
pub enum FileSymbolDetail {
    Symbols {
        language: String,
        added: Vec<SymbolChange>,
        removed: Vec<SymbolChange>,
        changed: Vec<SymbolChange>,
    },
    FileLevel {
        reason: FileLevelReason,
        message: String,
    },
}
