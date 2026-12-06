use std::path::PathBuf;

use crate::journal::JournalMode;

/// Configuration for opening a durable per-session read record store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadRecordOptions {
    pub path: PathBuf,
    pub journal_mode: JournalMode,
    pub max_entries: usize,
}

impl ReadRecordOptions {
    /// Default maximum number of interval rows retained across all sessions.
    pub const DEFAULT_MAX_ENTRIES: usize = 50_000;

    /// Build default options targeting the given SQLite store path.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            journal_mode: JournalMode::Wal,
            max_entries: Self::DEFAULT_MAX_ENTRIES,
        }
    }
}
