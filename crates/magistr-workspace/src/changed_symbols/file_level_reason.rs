use serde::{Deserialize, Serialize};

/// Why a changed file is reported at the file level instead of per symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileLevelReason {
    UnsupportedLanguage,
    MissingEarlierContent,
    MissingLaterContent,
    NonText,
    ParseFailed,
}
