//! Durable, bounded per-session read ledger for tracking which file ranges and
//! content revisions a session has already observed.

mod intervals;
mod read_query_match;
mod read_query_range;
mod read_record_error;
mod read_record_options;
mod read_record_stats;
mod read_record_store;
mod recorded_read;

pub(crate) use intervals::{from_read_response, from_search_response, normalize_path};
pub use read_query_match::ReadQueryMatch;
pub use read_query_range::ReadQueryRange;
pub use read_record_error::ReadRecordError;
pub use read_record_options::ReadRecordOptions;
pub use read_record_stats::ReadRecordStats;
pub use read_record_store::ReadRecordStore;
pub use recorded_read::RecordedRead;

use crate::contracts::{ErrorKind, WorkspaceError};

pub(crate) fn workspace_error(error: ReadRecordError) -> WorkspaceError {
    match error {
        ReadRecordError::UnsupportedVersion(detail) => WorkspaceError::new(
            ErrorKind::UnsupportedVersion,
            format!(
                "the read record cannot be read by this binary: {detail}; upgrade magistr — durable data was left untouched"
            ),
        ),
        ReadRecordError::InvalidRange(detail) => {
            WorkspaceError::new(ErrorKind::PatternInvalid, format!("read record: {detail}"))
        }
        other => WorkspaceError::new(
            ErrorKind::EngineUnavailable,
            format!("read record: {other}"),
        ),
    }
}
