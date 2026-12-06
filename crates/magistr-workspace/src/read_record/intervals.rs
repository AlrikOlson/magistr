use std::collections::BTreeMap;

use super::{ReadRecordError, RecordedRead};
use crate::{
    contracts::WorkspaceResponse,
    query::{ReadRow, SearchGroup},
};

/// Normalize a workspace-relative path to POSIX separators without leading `./`.
#[must_use]
pub(crate) fn normalize_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut trimmed = replaced.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.to_owned()
}

/// Validate a 1-based inclusive line range, allowing `(0, 0)` for empty files.
pub(crate) fn validate_range(start_line: usize, end_line: usize) -> Result<(), ReadRecordError> {
    if i64::try_from(start_line).is_err() || i64::try_from(end_line).is_err() {
        return Err(ReadRecordError::InvalidRange(format!(
            "line range {start_line}..={end_line} exceeds SQLite integer bounds"
        )));
    }
    if (start_line == 0 && end_line == 0) || (start_line >= 1 && start_line <= end_line) {
        return Ok(());
    }
    Err(ReadRecordError::InvalidRange(format!(
        "invalid line range {start_line}..={end_line}"
    )))
}

/// Validate, normalize, and coalesce overlapping or adjacent ranges per `(file, content_hash)`.
pub(crate) fn merge_recorded_reads(
    entries: &[RecordedRead],
) -> Result<Vec<RecordedRead>, ReadRecordError> {
    let mut grouped: BTreeMap<(String, String), Vec<(usize, usize)>> = BTreeMap::new();
    for entry in entries {
        validate_range(entry.start_line, entry.end_line)?;
        let file = normalize_path(&entry.file);
        if file.trim().is_empty() {
            return Err(ReadRecordError::InvalidRange(
                "file path cannot be empty".to_owned(),
            ));
        }
        if entry.content_hash.trim().is_empty() {
            return Err(ReadRecordError::InvalidRange(format!(
                "content hash cannot be empty for {file}"
            )));
        }
        grouped
            .entry((file, entry.content_hash.clone()))
            .or_default()
            .push((entry.start_line, entry.end_line));
    }

    let mut merged = Vec::new();
    for ((file, content_hash), mut ranges) in grouped {
        ranges.sort_unstable();
        let mut coalesced: Vec<(usize, usize)> = Vec::new();
        for (start, end) in ranges {
            if let Some((prev_start, prev_end)) = coalesced.last_mut() {
                let both_empty = *prev_start == 0 && start == 0;
                let adjacent_or_overlapping =
                    *prev_start > 0 && start > 0 && prev_end.saturating_add(1) >= start;
                if both_empty || adjacent_or_overlapping {
                    *prev_end = (*prev_end).max(end);
                    continue;
                }
            }
            coalesced.push((start, end));
        }
        for (start_line, end_line) in coalesced {
            merged.push(RecordedRead {
                file: file.clone(),
                start_line,
                end_line,
                content_hash: content_hash.clone(),
            });
        }
    }
    Ok(merged)
}

/// Extract coalesced read ranges from the segments kept in a read response.
#[must_use]
pub(crate) fn from_read_response(response: &WorkspaceResponse<ReadRow>) -> Vec<RecordedRead> {
    let WorkspaceResponse::Success { results, .. } = response else {
        return Vec::new();
    };
    let Some(unit) = results.rows().iter().find_map(|row| match row {
        ReadRow::Unit(unit) => Some(unit),
        _ => None,
    }) else {
        return Vec::new();
    };
    if unit.content_hash.trim().is_empty() {
        return Vec::new();
    }

    let mut saw_segment = false;
    let mut raw = Vec::new();
    for row in results.rows() {
        let seg = match row {
            ReadRow::Imports(seg) | ReadRow::Lines(seg) => seg,
            ReadRow::Unit(_) => continue,
        };
        saw_segment = true;
        let file = normalize_path(&seg.file);
        if file.trim().is_empty() || validate_range(seg.start, seg.end).is_err() {
            continue;
        }
        raw.push(RecordedRead {
            file,
            start_line: seg.start,
            end_line: seg.end,
            content_hash: unit.content_hash.clone(),
        });
    }

    if !saw_segment && unit.range.start == 0 && unit.range.end == 0 {
        let file = normalize_path(&unit.file);
        if !file.trim().is_empty() {
            raw.push(RecordedRead {
                file,
                start_line: 0,
                end_line: 0,
                content_hash: unit.content_hash.clone(),
            });
        }
    }
    merge_recorded_reads(&raw).unwrap_or_default()
}

/// Extract coalesced read ranges from search hits and their context lines.
#[must_use]
pub(crate) fn from_search_response(
    response: &WorkspaceResponse<SearchGroup>,
    hashes: &BTreeMap<String, String>,
) -> Vec<RecordedRead> {
    let WorkspaceResponse::Success { results, .. } = response else {
        return Vec::new();
    };
    let mut raw = Vec::new();
    for group in results.rows() {
        let file = normalize_path(&group.file);
        if file.trim().is_empty() {
            continue;
        }
        let Some(hash) = hashes
            .get(&group.file)
            .or_else(|| hashes.get(&file))
            .filter(|h| !h.trim().is_empty())
        else {
            continue;
        };
        for hit in &group.hits {
            let Ok(line) = usize::try_from(hit.line) else {
                continue;
            };
            if line == 0 {
                continue;
            }
            let before = hit.context_before.as_ref().map_or(0, Vec::len);
            let after = hit.context_after.as_ref().map_or(0, Vec::len);
            let start_line = line.saturating_sub(before).max(1);
            let end_line = line.saturating_add(after);
            if validate_range(start_line, end_line).is_err() {
                continue;
            }
            raw.push(RecordedRead {
                file: file.clone(),
                start_line,
                end_line,
                content_hash: hash.clone(),
            });
        }
    }
    merge_recorded_reads(&raw).unwrap_or_default()
}

/// Return the latest timestamp among coalesced intervals covering `start_line..=end_line`.
#[must_use]
pub(crate) fn interval_covers(
    intervals: &[(usize, usize, u64)],
    start_line: usize,
    end_line: usize,
) -> Option<u64> {
    if start_line == 0 && end_line == 0 {
        return intervals
            .iter()
            .filter(|(s, e, _)| *s == 0 && *e == 0)
            .map(|(_, _, ts)| *ts)
            .max();
    }
    if start_line == 0 || start_line > end_line {
        return None;
    }
    let mut non_empty: Vec<(usize, usize, u64)> = intervals
        .iter()
        .copied()
        .filter(|(s, e, _)| *s >= 1 && *e >= *s)
        .collect();
    non_empty.sort_unstable_by_key(|(s, e, _)| (*s, *e));

    let mut current: Option<(usize, usize, u64)> = None;
    for (s, e, ts) in non_empty {
        match current.as_mut() {
            Some((_, cur_e, cur_ts)) if cur_e.saturating_add(1) >= s => {
                *cur_e = (*cur_e).max(e);
                *cur_ts = (*cur_ts).max(ts);
            }
            Some((cur_s, cur_e, cur_ts)) => {
                if *cur_s <= start_line && *cur_e >= end_line {
                    return Some(*cur_ts);
                }
                current = Some((s, e, ts));
            }
            None => current = Some((s, e, ts)),
        }
    }
    current.and_then(|(cur_s, cur_e, cur_ts)| {
        (cur_s <= start_line && cur_e >= end_line).then_some(cur_ts)
    })
}
