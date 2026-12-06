use serde::{Deserialize, Serialize};

/// How one symbol changed between two snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolChangeKind {
    Added,
    Removed,
    SignatureChanged,
    BodyChanged,
    SignatureAndBodyChanged,
}

impl SymbolChangeKind {
    /// Whether the symbol's signature changed.
    #[must_use]
    pub const fn signature_changed(&self) -> bool {
        matches!(
            self,
            Self::Added | Self::Removed | Self::SignatureChanged | Self::SignatureAndBodyChanged
        )
    }

    /// Whether the symbol's implementation body changed.
    #[must_use]
    pub const fn body_changed(&self) -> bool {
        matches!(
            self,
            Self::Added | Self::Removed | Self::BodyChanged | Self::SignatureAndBodyChanged
        )
    }
}
