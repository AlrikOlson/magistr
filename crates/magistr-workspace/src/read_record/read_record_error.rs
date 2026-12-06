/// Errors returned by the durable session read record store.
#[derive(Debug, thiserror::Error)]
pub enum ReadRecordError {
    #[error("UNSUPPORTED_VERSION: {0}")]
    UnsupportedVersion(String),
    #[error("invalid read range: {0}")]
    InvalidRange(String),
    #[error("read record SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("read record I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("read record store lock poisoned")]
    Poisoned,
}
