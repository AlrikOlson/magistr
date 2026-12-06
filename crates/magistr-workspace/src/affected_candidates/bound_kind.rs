use serde::{Deserialize, Serialize};

/// Which safety or output limit was reached while collecting affected candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundKind {
    ChangedSymbols,
    CandidateFilesPerSymbol,
    MentionsPerFile,
    LocationsPerMatch,
    ScanBytes,
    BlockingCandidates,
    ShownCandidates,
    BlockingMentionFanout,
    UnindexedFiles,
}
