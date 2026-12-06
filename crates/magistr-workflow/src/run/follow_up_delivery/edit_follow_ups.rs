use super::plain_cause::{format_item_line, truncate_utf8_with_ellipsis};
use crate::run::domain::follow_up::{FollowUpDisposition, StepFollowUp};

/// Format a bounded, plain-English list of follow-ups triggered by an edit.
#[must_use]
pub fn format_edit_follow_ups(
    items: &[StepFollowUp],
    max_bytes: usize,
    max_items: usize,
) -> Option<String> {
    if items.is_empty() || max_items == 0 || max_bytes == 0 {
        return None;
    }
    let ordered = deduplicate_and_sort(items);
    let total = ordered.len();
    let blocking_total = ordered
        .iter()
        .filter(|item| item.disposition == FollowUpDisposition::Blocking)
        .count();
    let header = if blocking_total > 0 {
        format!(
            "Follow-ups from this edit ({total} total, {blocking_total} required before finishing the step):"
        )
    } else {
        format!("Related places from this edit ({total} total, none block finishing the step):")
    };
    if max_bytes <= header.len() {
        return Some(truncate_utf8_with_ellipsis(&header, max_bytes));
    }

    let mut out = header;
    let mut shown_count = 0usize;
    let mut blocking_shown = 0usize;
    for item in ordered.iter().take(max_items) {
        let line = format_item_line(item);
        let new_shown = shown_count + 1;
        let is_blocking = usize::from(item.disposition == FollowUpDisposition::Blocking);
        let new_blocking = blocking_shown + is_blocking;
        let footer_cost = if new_shown < total {
            1 + footer_for(new_shown, total, new_blocking, blocking_total).len()
        } else {
            0
        };
        if out.len() + 1 + line.len() + footer_cost <= max_bytes {
            out.push('\n');
            out.push_str(&line);
            shown_count = new_shown;
            blocking_shown = new_blocking;
            continue;
        }
        if shown_count == 0 && out.len() + 1 + 4 + footer_cost <= max_bytes {
            let line_budget = max_bytes - (out.len() + 1 + footer_cost);
            let truncated = truncate_utf8_with_ellipsis(&line, line_budget);
            out.push('\n');
            out.push_str(&truncated);
            shown_count = 1;
            blocking_shown = new_blocking;
        }
        break;
    }

    if shown_count < total {
        let footer = footer_for(shown_count, total, blocking_shown, blocking_total);
        if out.len() + 1 + footer.len() <= max_bytes {
            out.push('\n');
            out.push_str(&footer);
        } else if shown_count == 0 && out.len() + 1 + 4 <= max_bytes {
            let budget = max_bytes - (out.len() + 1);
            out.push('\n');
            out.push_str(&truncate_utf8_with_ellipsis(&footer, budget));
        }
    }
    Some(out)
}

fn deduplicate_and_sort(items: &[StepFollowUp]) -> Vec<StepFollowUp> {
    let mut unique: Vec<StepFollowUp> = Vec::new();
    for item in items {
        if let Some(existing) = unique.iter_mut().find(|entry| entry.path == item.path) {
            if item.disposition == FollowUpDisposition::Blocking {
                existing.disposition = FollowUpDisposition::Blocking;
            }
            for cause in &item.causes {
                if !existing
                    .causes
                    .iter()
                    .any(|c| c.source_path == cause.source_path && c.symbol == cause.symbol)
                {
                    existing.causes.push(cause.clone());
                }
            }
            if existing.location.line.is_none() && item.location.line.is_some() {
                existing.location = item.location.clone();
            }
        } else {
            unique.push(item.clone());
        }
    }
    unique.sort_by_key(|item| match item.disposition {
        FollowUpDisposition::Blocking => 0u8,
        FollowUpDisposition::Shown => 1u8,
    });
    unique
}

fn footer_for(
    shown_count: usize,
    total: usize,
    blocking_shown: usize,
    blocking_total: usize,
) -> String {
    let omitted = total.saturating_sub(shown_count);
    let omitted_blocking = blocking_total.saturating_sub(blocking_shown);
    if omitted_blocking > 0 {
        format!(
            "... and {omitted} more follow-up(s) ({omitted_blocking} required before finishing the step)."
        )
    } else {
        format!("... and {omitted} more follow-up(s).")
    }
}
