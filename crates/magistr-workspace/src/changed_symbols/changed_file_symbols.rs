use serde::{Deserialize, Serialize};

use super::FileSymbolDetail;
use crate::snapshot::ChangeKind;

/// Symbol-level change details for one path that differs between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFileSymbols {
    pub path: String,
    pub kind: ChangeKind,
    pub before_hash: Option<String>,
    pub after_hash: Option<String>,
    pub detail: FileSymbolDetail,
}
