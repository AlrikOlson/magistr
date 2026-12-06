//! Plain-language follow-up delivery formatting shared across Magistr owners.

mod edit_follow_ups;
mod max_bytes;
mod max_items;
mod open_count_line;
mod outside_changes;
mod plain_cause;

pub use edit_follow_ups::format_edit_follow_ups;
pub use max_bytes::DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES;
pub use max_items::DEFAULT_EDIT_FOLLOW_UP_MAX_ITEMS;
pub use open_count_line::format_open_follow_up_count_line;
pub use outside_changes::format_outside_changes_message;
