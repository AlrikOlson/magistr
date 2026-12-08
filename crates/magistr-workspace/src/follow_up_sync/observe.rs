use std::collections::{BTreeMap, BTreeSet};

use super::{
    FollowUpSyncCandidate, FollowUpSyncCandidateCause, FollowUpSyncProbe, FollowUpSyncReadClearance,
};
use crate::{
    affected_candidates::{AffectedCandidate, AffectedCandidatesReport, CandidateCause},
    changed_symbols::SymbolChangeKind,
    contracts::{ErrorKind, WorkspaceError},
    journal::{
        JournalDb, JournalError, JournalFileKind, JournalFileRecord, JournalLogEntry,
        JournalLogQuery, JournalWriteOutcome,
    },
    read_record::{ReadRecordStore, normalize_path},
    snapshot::{EntryKind, SourceSnapshot},
};

const JOURNAL_PAGE_LIMIT: usize = 100;

/// Collect all journal entries strictly after `since_journal_seq` in ascending sequence order.
pub(crate) fn collect_journal_since(
    journal: &JournalDb,
    since_journal_seq: u64,
) -> Result<(u64, Vec<JournalLogEntry>), WorkspaceError> {
    let Ok(min_seq) = i64::try_from(since_journal_seq.saturating_add(1)) else {
        return Ok((since_journal_seq, Vec::new()));
    };
    let mut latest_seq = since_journal_seq;
    let mut before_seq: Option<i64> = None;
    let mut entries = Vec::new();
    loop {
        let query = JournalLogQuery {
            session_id: None,
            limit: JOURNAL_PAGE_LIMIT,
            since_seq: Some(min_seq),
            before_seq,
        };
        let page = journal.recent(&query).map_err(map_journal_error)?;
        if page.is_empty() {
            break;
        }
        let page_len = page.len();
        for entry in &page {
            if let Ok(seq) = u64::try_from(entry.op.seq) {
                latest_seq = latest_seq.max(seq);
            }
        }
        before_seq = page.last().map(|entry| entry.op.seq);
        entries.extend(page);
        if page_len < JOURNAL_PAGE_LIMIT {
            break;
        }
    }
    entries.sort_by_key(|entry| entry.op.seq);
    Ok((latest_seq, entries))
}

/// Distinct normalized file paths mutated by `session_id` in `entries`.
pub(crate) fn collect_own_edited_files(
    entries: &[JournalLogEntry],
    session_id: &str,
) -> Vec<String> {
    let mut edited = BTreeSet::new();
    for entry in entries {
        if !is_applied_or_uncertain(entry.write_outcome) || entry.op.session_id != session_id {
            continue;
        }
        for file in &entry.op.files {
            edited.insert(normalize_path(&file.path));
        }
    }
    edited.into_iter().collect()
}

/// Adjust `previous` for session isolation by fast-forwarding paths modified exclusively
/// by other sessions' journal operations whose final result still matches `current`.
pub(crate) fn compute_effective_before(
    previous: &SourceSnapshot,
    current: &SourceSnapshot,
    entries: &[JournalLogEntry],
    session_id: &str,
) -> SourceSnapshot {
    fast_forward_journal_changes(previous, current, entries, Some(session_id))
}

/// Fast-forward paths in `previous` whose latest applied/uncertain journal record in `entries`
/// matches `current`, optionally requiring every journal op on the path to belong to a session
/// other than `exclude_session`.
pub(crate) fn fast_forward_journal_changes(
    previous: &SourceSnapshot,
    current: &SourceSnapshot,
    entries: &[JournalLogEntry],
    exclude_session: Option<&str>,
) -> SourceSnapshot {
    let mut per_path: BTreeMap<String, Vec<(&str, &JournalFileRecord)>> = BTreeMap::new();
    for entry in entries {
        if !is_applied_or_uncertain(entry.write_outcome) {
            continue;
        }
        for file in &entry.op.files {
            per_path
                .entry(normalize_path(&file.path))
                .or_default()
                .push((entry.op.session_id.as_str(), file));
        }
    }

    let mut effective = previous.clone();
    for change in previous.manifest.changes_to(&current.manifest) {
        let Some(ops_for_path) = per_path.get(&change.path) else {
            continue;
        };
        if ops_for_path.is_empty()
            || exclude_session.is_some_and(|excluded| {
                !ops_for_path
                    .iter()
                    .all(|(op_session, _)| *op_session != excluded)
            })
        {
            continue;
        }
        let Some((_, last_record)) = ops_for_path.last() else {
            continue;
        };
        let current_entry = current.manifest.entries.get(&change.path);
        let matches_current = match last_record.kind {
            JournalFileKind::Delete => {
                current_entry.is_none_or(|entry| entry.kind == EntryKind::Missing)
            }
            JournalFileKind::Create | JournalFileKind::Write => {
                current_entry.is_some_and(|entry| {
                    entry.kind != EntryKind::Missing && entry.digest == last_record.after_hash
                })
            }
        };
        if matches_current {
            match current_entry {
                Some(entry) => {
                    effective
                        .manifest
                        .entries
                        .insert(change.path, entry.clone());
                }
                None => {
                    effective.manifest.entries.remove(&change.path);
                }
            }
        }
    }
    effective
}

/// The normalized paths that differ between `before` and `after`: the files an
/// observed interval wrote, whichever tool wrote them.
pub(crate) fn interval_paths(before: &SourceSnapshot, after: &SourceSnapshot) -> BTreeSet<String> {
    before
        .manifest
        .changes_to(&after.manifest)
        .into_iter()
        .map(|change| normalize_path(&change.path))
        .collect()
}

/// Map `AffectedCandidatesReport` into sync candidates stamped with the current
/// watermark. A follow-up names a file the observed interval left alone: a file
/// in `interval` was written with the change, so it is never proposed for review.
pub(crate) fn map_candidates_and_notes(
    report: AffectedCandidatesReport,
    interval: &BTreeSet<String>,
    current: &SourceSnapshot,
    read_watermark_seq: u64,
    affected_at_ms: u64,
) -> (Vec<FollowUpSyncCandidate>, Vec<String>) {
    let candidates = report
        .blocking
        .into_iter()
        .chain(report.shown)
        .filter(|cand| !interval.contains(&normalize_path(&cand.path)))
        .map(|cand| map_candidate(cand, current, read_watermark_seq, affected_at_ms))
        .collect();
    (candidates, report.notes)
}

pub(crate) struct ProbeEvaluation {
    pub(crate) probed_current_hashes: BTreeMap<String, Option<String>>,
    pub(crate) read_cleared: Vec<FollowUpSyncReadClearance>,
}

/// Evaluate open follow-up probes against current snapshot hashes and post-watermark session reads.
pub(crate) fn evaluate_open_probes(
    reads: &ReadRecordStore,
    session_id: &str,
    open_probes: &[FollowUpSyncProbe],
    current: &SourceSnapshot,
) -> Result<ProbeEvaluation, WorkspaceError> {
    let mut probed_current_hashes = BTreeMap::new();
    let mut read_cleared = Vec::new();
    let check_reads = !session_id.trim().is_empty();
    for probe in open_probes {
        let normalized = normalize_path(&probe.path);
        let current_hash = current
            .manifest
            .entries
            .get(&normalized)
            .filter(|entry| entry.kind != EntryKind::Missing && !entry.digest.is_empty())
            .map(|entry| entry.digest.clone());
        probed_current_hashes.insert(probe.path.clone(), current_hash.clone());
        if check_reads
            && let Some(expected_hash) = current_hash.as_deref()
            && reads
                .has_read_file_after_seq(
                    session_id,
                    probe.read_watermark_seq,
                    &normalized,
                    Some(expected_hash),
                )
                .map_err(crate::read_record::workspace_error)?
                .is_some()
            && !read_cleared.iter().any(|item: &FollowUpSyncReadClearance| {
                item.path == probe.path && item.resolved_hash == expected_hash
            })
        {
            read_cleared.push(FollowUpSyncReadClearance {
                path: probe.path.clone(),
                resolved_hash: expected_hash.to_owned(),
            });
        }
    }
    Ok(ProbeEvaluation {
        probed_current_hashes,
        read_cleared,
    })
}

fn map_candidate(
    cand: AffectedCandidate,
    current: &SourceSnapshot,
    read_watermark_seq: u64,
    affected_at_ms: u64,
) -> FollowUpSyncCandidate {
    let mut causes = Vec::new();
    if cand.matches.is_empty() {
        causes.push(map_cause(&cand.cause));
    } else {
        for item in &cand.matches {
            let duplicate = causes.iter().any(|existing: &FollowUpSyncCandidateCause| {
                existing.source_path == item.cause.source_path
                    && existing.symbol == item.cause.symbol
            });
            if !duplicate {
                causes.push(map_cause(&item.cause));
            }
        }
    }
    let target_hash_at_open = current
        .manifest
        .entries
        .get(&cand.path)
        .filter(|entry| entry.kind != EntryKind::Missing && !entry.digest.is_empty())
        .map(|entry| entry.digest.clone())
        .or(cand.content_hash);
    FollowUpSyncCandidate {
        path: cand.path,
        kind: cand.kind,
        disposition: cand.disposition,
        confidence: cand.confidence,
        line: cand.location.line,
        column: cand.location.column,
        excerpt: cand.location.excerpt,
        causes,
        target_hash_at_open,
        read_watermark_seq,
        affected_at_ms,
    }
}

fn map_cause(cause: &CandidateCause) -> FollowUpSyncCandidateCause {
    FollowUpSyncCandidateCause {
        source_path: cause.source_path.clone(),
        source_hash: cause.source_hash.clone(),
        symbol: cause.symbol.clone(),
        symbol_change: cause.symbol_change.map(symbol_change_label),
        reason: cause.reason.clone(),
    }
}

fn symbol_change_label(kind: SymbolChangeKind) -> String {
    match kind {
        SymbolChangeKind::Added => "added",
        SymbolChangeKind::Removed => "removed",
        SymbolChangeKind::SignatureChanged => "signature_changed",
        SymbolChangeKind::BodyChanged => "body_changed",
        SymbolChangeKind::SignatureAndBodyChanged => "signature_and_body_changed",
    }
    .to_owned()
}

fn is_applied_or_uncertain(outcome: Option<JournalWriteOutcome>) -> bool {
    !matches!(
        outcome,
        Some(JournalWriteOutcome::RolledBack | JournalWriteOutcome::Pending)
    )
}

fn map_journal_error(error: JournalError) -> WorkspaceError {
    match error {
        JournalError::UnsupportedVersion(detail) => WorkspaceError::new(
            ErrorKind::UnsupportedVersion,
            format!(
                "the journal cannot be read by this binary: {detail}; upgrade magistr — durable data was left untouched"
            ),
        ),
        JournalError::InvalidInput(detail) => WorkspaceError::new(
            ErrorKind::PatternInvalid,
            format!("journal query: {detail}"),
        ),
        other => WorkspaceError::new(
            ErrorKind::EngineUnavailable,
            format!("the journal cannot be read: {other}"),
        ),
    }
}

#[cfg(test)]
#[path = "observe.tests.rs"]
mod tests;
