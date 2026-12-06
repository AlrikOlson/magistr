/// Format a single-line plain-English summary of open follow-ups for a session.
#[must_use]
pub fn format_open_follow_up_count_line(open_count: usize, open_blocking_count: usize) -> String {
    if open_count == 0 {
        "Follow-ups: 0 open (all handled).".to_owned()
    } else if open_blocking_count > 0 {
        format!(
            "Follow-ups: {open_count} open ({open_blocking_count} required before finishing the step)."
        )
    } else {
        format!("Follow-ups: {open_count} open (none block finishing the step).")
    }
}
