//! Symbol-level diffing between two [`crate::snapshot::SourceSnapshot`] observations.
//!
//! Compares manifests path-by-path, resolves text content from live files,
//! retained snapshot blobs, or journal history, and extracts per-symbol
//! signature and body changes across the workspace's twelve symbol-bearing
//! languages.

mod changed_file_symbols;
mod changed_symbols_report;
mod diff;
mod extract;
mod file_level_reason;
mod file_symbol_detail;
mod symbol_change;
mod symbol_change_kind;

pub use changed_file_symbols::ChangedFileSymbols;
pub use changed_symbols_report::ChangedSymbolsReport;
#[cfg(test)]
pub(crate) use diff::diff_file_symbols;
pub(crate) use diff::{diff_snapshots, is_non_text_entry, is_sha256_hex, read_live_matching};
pub(crate) use extract::symbol_language;
pub use file_level_reason::FileLevelReason;
pub use file_symbol_detail::FileSymbolDetail;
pub use symbol_change::SymbolChange;
pub use symbol_change_kind::SymbolChangeKind;
