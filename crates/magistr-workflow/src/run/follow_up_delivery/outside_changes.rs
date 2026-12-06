use super::edit_follow_ups::format_edit_follow_ups;
use super::plain_cause::{sanitize_inline, truncate_utf8_with_ellipsis};
use crate::run::domain::follow_up::StepFollowUp;

const MAX_OUTSIDE_FILES_SHOWN: usize = 5;

/// Format a plain-English summary of changes made outside Magistr tools and any follow-ups.
#[must_use]
pub fn format_outside_changes_message(
    outside_files: &[String],
    items: &[StepFollowUp],
    max_bytes: usize,
    max_items: usize,
) -> Option<String> {
    let mut unique_files: Vec<String> = Vec::new();
    for path in outside_files {
        let cleaned = sanitize_inline(path);
        if !cleaned.is_empty() && !unique_files.contains(&cleaned) {
            unique_files.push(cleaned);
        }
    }
    if unique_files.is_empty() || max_bytes == 0 {
        return None;
    }
    let total_files = unique_files.len();
    let shown = &unique_files[..total_files.min(MAX_OUTSIDE_FILES_SHOWN)];
    let header = if total_files > MAX_OUTSIDE_FILES_SHOWN {
        format!(
            "Changes made outside Magistr tools: {} (+{} more).",
            shown.join(", "),
            total_files - MAX_OUTSIDE_FILES_SHOWN
        )
    } else {
        format!("Changes made outside Magistr tools: {}.", shown.join(", "))
    };
    if max_bytes <= header.len() {
        return Some(truncate_utf8_with_ellipsis(&header, max_bytes));
    }
    let remaining = max_bytes.saturating_sub(header.len() + 1);
    if !items.is_empty()
        && remaining > 0
        && let Some(list) = format_edit_follow_ups(items, remaining, max_items)
        && list.contains('\n')
    {
        return Some(format!("{header}\n{list}"));
    }
    Some(header)
}
