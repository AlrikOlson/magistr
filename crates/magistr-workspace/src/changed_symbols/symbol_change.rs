use serde::{Deserialize, Serialize};

use super::SymbolChangeKind;

/// One symbol added, removed, or modified between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolChange {
    pub name: String,
    pub kind: String,
    pub detail: Option<String>,
    pub change: SymbolChangeKind,
    pub before_lines: Option<(u32, u32)>,
    pub after_lines: Option<(u32, u32)>,
}
