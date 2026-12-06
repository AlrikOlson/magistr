use crate::run::domain::follow_up::{FollowUpCause, FollowUpDisposition, StepFollowUp};

pub(super) fn sanitize_inline(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn sanitize_outside_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('`') {
        out.push_str(&replace_raw_change_tokens(&rest[..open]));
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('`') {
            out.push('`');
            out.push_str(&after_open[..close + 1]);
            rest = &after_open[close + 1..];
        } else {
            out.push('`');
            out.push_str(after_open);
            rest = "";
            break;
        }
    }
    out.push_str(&replace_raw_change_tokens(rest));
    out
}

fn replace_raw_change_tokens(segment: &str) -> String {
    segment
        .replace("signature_and_body_changed", "signature and body changed")
        .replace("signature_changed", "signature changed")
        .replace("body_changed", "changed")
}

pub(super) fn plain_symbol_change(raw: Option<&str>) -> String {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some("added") => "added".to_owned(),
        Some("removed") => "removed".to_owned(),
        Some("signature_changed") => "signature changed".to_owned(),
        Some("body_changed") => "changed".to_owned(),
        Some("signature_and_body_changed") => "signature and body changed".to_owned(),
        Some(other) => sanitize_outside_backticks(&sanitize_inline(&other.replace('_', " "))),
        None => "changed".to_owned(),
    }
}

pub(super) fn format_cause_item(cause: &FollowUpCause) -> String {
    let source = sanitize_inline(&cause.source_path);
    let symbol = cause
        .symbol
        .as_deref()
        .map(sanitize_inline)
        .filter(|s| !s.is_empty());
    if let Some(symbol) = symbol {
        let detail = if cause.symbol_change.is_some() {
            plain_symbol_change(cause.symbol_change.as_deref())
        } else {
            let reason = sanitize_outside_backticks(&sanitize_inline(&cause.reason));
            if reason.is_empty() {
                "changed".to_owned()
            } else if !source.is_empty() && reason.contains(&source) {
                return format!("mentions `{symbol}` ({reason})");
            } else {
                reason
            }
        };
        if source.is_empty() {
            return format!("mentions `{symbol}` ({detail})");
        }
        return format!("mentions `{symbol}` ({detail} in {source})");
    }
    let reason = sanitize_outside_backticks(&sanitize_inline(&cause.reason));
    if reason.is_empty() {
        if source.is_empty() {
            "affected by this edit".to_owned()
        } else {
            format!("affected by change in {source}")
        }
    } else if !source.is_empty() && !reason.contains(&source) {
        format!("{reason} (from {source})")
    } else {
        reason
    }
}

pub(super) fn format_causes(causes: &[FollowUpCause]) -> String {
    let mut unique: Vec<String> = Vec::new();
    for cause in causes {
        let text = format_cause_item(cause);
        if !unique.contains(&text) {
            unique.push(text);
        }
    }
    match unique.as_slice() {
        [] => "affected by this edit".to_owned(),
        [one] => one.clone(),
        [first, second] => format!("{first}; {second}"),
        [first, second, rest @ ..] => {
            format!("{first}; {second} (+{} more)", rest.len())
        }
    }
}

pub(super) fn format_item_line(item: &StepFollowUp) -> String {
    let path = sanitize_inline(&item.path);
    let location = match (item.location.line, item.location.column) {
        (Some(line), Some(column)) => format!("{path}:{line}:{column}"),
        (Some(line), None) => format!("{path}:{line}"),
        (None, _) => path,
    };
    let label = match item.disposition {
        FollowUpDisposition::Blocking => "[required]",
        FollowUpDisposition::Shown => "[related]",
    };
    let cause_text = format_causes(&item.causes);
    format!("- {location} {label}: {cause_text}")
}

pub(super) fn truncate_utf8_with_ellipsis(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    if max_bytes == 0 {
        return String::new();
    }
    if max_bytes <= 3 {
        return ".".repeat(max_bytes);
    }
    let mut end = max_bytes - 3;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}
