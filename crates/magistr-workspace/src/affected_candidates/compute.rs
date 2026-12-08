use std::collections::{BTreeMap, BTreeSet};

use super::classify::{
    classify_path, effective_source_stem, find_identifier_mentions, sibling_tests,
};
use super::{
    AffectedCandidate, AffectedCandidatesOptions, AffectedCandidatesReport, BoundKind,
    BoundReached, CandidateCause, CandidateConfidence, CandidateDisposition, CandidateKind,
    CandidateLocation, CandidateMatch,
};
use crate::changed_symbols::{
    ChangedFileSymbols, ChangedSymbolsReport, FileSymbolDetail, SymbolChange, SymbolChangeKind,
    symbol_language,
};
use crate::contracts::WorkspaceError;
use crate::query::import_links;

/// One symbol definition location observed in the corpus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CorpusDefinition {
    pub path: String,
    pub symbol_name: String,
    pub kind: String,
    pub line: u32,
}

/// Result of probing which files in the corpus mention a query string.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct CorpusMentionProbe {
    pub files: Vec<String>,
    pub truncated: bool,
    pub extra_notes: Vec<String>,
}

/// Verified text file content and metadata retrieved from the corpus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CorpusFile {
    pub path: String,
    pub content: String,
    pub content_hash: Option<String>,
    pub imports: Vec<String>,
    pub junk: bool,
}

/// Workspace abstraction used to compute affected candidates deterministically.
pub(crate) trait CandidateCorpus {
    fn all_paths(&self) -> Vec<String>;
    fn file_source_snapshot(&self, path: &str) -> Option<(Option<String>, Option<String>)>;
    fn definitions(
        &self,
        symbol: &str,
        limit: usize,
    ) -> Result<(Vec<CorpusDefinition>, bool), WorkspaceError>;
    fn mention_files(
        &self,
        query: &str,
        rarity_limit: usize,
    ) -> Result<CorpusMentionProbe, WorkspaceError>;
    fn read_file(&self, path: &str) -> Result<Option<CorpusFile>, WorkspaceError>;
    fn corpus_notes(&self) -> Vec<String> {
        Vec::new()
    }
    fn unindexed_omitted(&self) -> Option<(usize, usize)> {
        None
    }
}

struct CandidateBuilder {
    content_hash: Option<String>,
    matches: Vec<CandidateMatch>,
}

struct WorkState<'a> {
    corpus: &'a dyn CandidateCorpus,
    options: &'a AffectedCandidatesOptions,
    candidates: BTreeMap<String, CandidateBuilder>,
    snapshot_cache: BTreeMap<String, (Option<String>, Option<String>)>,
    bounds_reached: Vec<BoundReached>,
    notes: Vec<String>,
    scan_bytes: usize,
    scan_exhausted: bool,
}

impl<'a> WorkState<'a> {
    fn new(corpus: &'a dyn CandidateCorpus, options: &'a AffectedCandidatesOptions) -> Self {
        let mut notes = Vec::new();
        for note in corpus.corpus_notes() {
            push_unique_note(&mut notes, note);
        }
        Self {
            corpus,
            options,
            candidates: BTreeMap::new(),
            snapshot_cache: BTreeMap::new(),
            bounds_reached: Vec::new(),
            notes,
            scan_bytes: 0,
            scan_exhausted: false,
        }
    }

    fn snapshot_for(&mut self, path: &str) -> &(Option<String>, Option<String>) {
        if !self.snapshot_cache.contains_key(path) {
            let entry = self
                .corpus
                .file_source_snapshot(path)
                .unwrap_or((None, None));
            self.snapshot_cache.insert(path.to_owned(), entry);
        }
        &self.snapshot_cache[path]
    }

    fn snapshot_hash(&mut self, path: &str) -> Option<String> {
        self.snapshot_for(path).0.clone()
    }

    fn push_note(&mut self, note: String) {
        push_unique_note(&mut self.notes, note);
    }

    fn add_match(&mut self, path: String, content_hash: Option<String>, item: CandidateMatch) {
        let entry = self
            .candidates
            .entry(path)
            .or_insert_with(|| CandidateBuilder {
                content_hash: None,
                matches: Vec::new(),
            });
        if entry.content_hash.is_none() {
            entry.content_hash = content_hash;
        }
        entry.matches.push(item);
    }

    fn record_bound(
        &mut self,
        kind: BoundKind,
        limit: usize,
        kept: usize,
        omitted: Option<usize>,
        subject: Option<String>,
        message: String,
    ) {
        let already_recorded = self
            .bounds_reached
            .iter()
            .any(|bound| bound.kind == kind && bound.subject == subject);
        if !already_recorded {
            self.bounds_reached.push(BoundReached {
                kind,
                limit,
                kept,
                omitted,
                subject,
                message,
            });
        }
    }
}

/// Compute affected candidates across code, tests, and docs from `changed`.
/// An added symbol cannot leave another file stale, so its mentions are listed
/// without blocking.
pub(crate) fn compute_affected_candidates(
    changed: &ChangedSymbolsReport,
    corpus: &dyn CandidateCorpus,
    options: &AffectedCandidatesOptions,
) -> Result<AffectedCandidatesReport, WorkspaceError> {
    let all_paths = corpus.all_paths();
    let mut state = WorkState::new(corpus, options);

    if let Some((kept, omitted)) = state.corpus.unindexed_omitted() {
        state.record_bound(
            BoundKind::UnindexedFiles,
            kept,
            kept,
            Some(omitted),
            None,
            format!(
                "Checked {kept} recently added or changed files directly; {omitted} additional unindexed files could not be verified yet."
            ),
        );
    }

    for file in &changed.files {
        collect_sibling_test_matches(&mut state, file, &all_paths);
    }

    let prioritized = collect_prioritized_symbols(&mut state, changed);
    for (file, sym) in prioritized {
        if state.scan_exhausted {
            break;
        }
        process_changed_symbol(&mut state, file, sym)?;
    }

    let (blocking, shown) = finalize_candidates(&mut state);
    let truncated = !state.bounds_reached.is_empty();
    Ok(AffectedCandidatesReport {
        before_revision: changed.before_revision.clone(),
        after_revision: changed.after_revision.clone(),
        blocking,
        shown,
        truncated,
        bounds_reached: state.bounds_reached,
        notes: state.notes,
    })
}

fn collect_sibling_test_matches(
    state: &mut WorkState<'_>,
    file: &ChangedFileSymbols,
    all_paths: &[String],
) {
    if classify_path(&file.path) != CandidateKind::Source {
        return;
    }
    let (live_hash, live_content) = state.snapshot_for(&file.path).clone();
    let tests = sibling_tests(&file.path, live_content.as_deref(), all_paths);
    let source_hash = file
        .after_hash
        .clone()
        .or(live_hash)
        .or_else(|| file.before_hash.clone());
    for test_path in tests {
        let content_hash = state.snapshot_hash(&test_path);
        state.add_match(
            test_path,
            content_hash,
            CandidateMatch {
                disposition: CandidateDisposition::Blocking,
                confidence: CandidateConfidence::High,
                cause: CandidateCause {
                    source_path: file.path.clone(),
                    source_hash: source_hash.clone(),
                    symbol: None,
                    symbol_change: None,
                    reason: format!("Test file paired with changed source file `{}`.", file.path),
                },
                location: empty_location(),
                locations: Vec::new(),
                mention_count: 0,
                mention_file_count: None,
                definition_count: None,
                sibling_test: true,
            },
        );
    }
}

fn collect_prioritized_symbols<'a>(
    state: &mut WorkState<'_>,
    changed: &'a ChangedSymbolsReport,
) -> Vec<(&'a ChangedFileSymbols, &'a SymbolChange)> {
    let mut items = Vec::new();
    for file in &changed.files {
        match &file.detail {
            FileSymbolDetail::Symbols {
                added,
                removed,
                changed: modified,
                ..
            } => {
                for sym in removed.iter().chain(modified.iter()).chain(added.iter()) {
                    items.push((file, sym));
                }
            }
            FileSymbolDetail::FileLevel { .. } => {
                if symbol_language(&file.path).is_some() {
                    state.push_note(format!(
                        "Symbol changes could not be extracted for `{}`; only paired tests were checked.",
                        file.path
                    ));
                }
            }
        }
    }
    items.sort_by(|(file_a, sym_a), (file_b, sym_b)| {
        (
            symbol_priority(sym_a.change),
            sym_a.name.as_str(),
            sym_a.kind.as_str(),
            file_a.path.as_str(),
            sym_a.detail.as_deref(),
            sym_a.after_lines,
            sym_a.before_lines,
        )
            .cmp(&(
                symbol_priority(sym_b.change),
                sym_b.name.as_str(),
                sym_b.kind.as_str(),
                file_b.path.as_str(),
                sym_b.detail.as_deref(),
                sym_b.after_lines,
                sym_b.before_lines,
            ))
    });
    if items.len() > state.options.max_changed_symbols {
        let kept = state.options.max_changed_symbols;
        let total = items.len();
        let omitted = total - kept;
        state.record_bound(
            BoundKind::ChangedSymbols,
            kept,
            kept,
            Some(omitted),
            None,
            format!(
                "Analyzed {kept} of {total} changed symbols; {omitted} lower-priority changes were omitted to stay within the symbol limit."
            ),
        );
        items.truncate(kept);
    }
    items
}

fn symbol_priority(change: SymbolChangeKind) -> u8 {
    match change {
        SymbolChangeKind::Removed => 0,
        SymbolChangeKind::SignatureChanged => 1,
        SymbolChangeKind::SignatureAndBodyChanged => 2,
        SymbolChangeKind::Added => 3,
        SymbolChangeKind::BodyChanged => 4,
    }
}

fn process_changed_symbol(
    state: &mut WorkState<'_>,
    file: &ChangedFileSymbols,
    sym: &SymbolChange,
) -> Result<(), WorkspaceError> {
    // Code that names a symbol before it existed meant another definition or
    // was written with the change; either way the addition left it valid.
    let may_block = sym.change != SymbolChangeKind::Added;
    if let Some((_, member)) = sym.name.rsplit_once("::") {
        let (bare_rows, bare_truncated) = state.corpus.definitions(member, 64)?;
        let bare_defs = effective_definition_count(
            &sym.name,
            &sym.kind,
            sym.change,
            &file.path,
            &bare_rows,
            bare_truncated,
        );
        if bare_defs == 1 {
            run_symbol_query(state, file, sym, member, Some(1), may_block, None)?;
            return Ok(());
        }
        let (qual_rows, qual_truncated) = state.corpus.definitions(&sym.name, 64)?;
        let qual_defs = effective_definition_count(
            &sym.name,
            &sym.kind,
            sym.change,
            &file.path,
            &qual_rows,
            qual_truncated,
        );
        let matched = run_symbol_query(
            state,
            file,
            sym,
            &sym.name,
            Some(qual_defs),
            may_block,
            None,
        )?;
        if !state.scan_exhausted && member.len() >= 2 {
            run_symbol_query(
                state,
                file,
                sym,
                member,
                Some(bare_defs.max(2)),
                false,
                Some(&matched),
            )?;
        }
        return Ok(());
    }

    let (rows, truncated) = state.corpus.definitions(&sym.name, 64)?;
    let def_count = effective_definition_count(
        &sym.name, &sym.kind, sym.change, &file.path, &rows, truncated,
    );
    run_symbol_query(
        state,
        file,
        sym,
        &sym.name,
        Some(def_count),
        may_block,
        None,
    )?;
    Ok(())
}

fn effective_definition_count(
    sym_name: &str,
    sym_kind: &str,
    change: SymbolChangeKind,
    source_path: &str,
    rows: &[CorpusDefinition],
    truncated: bool,
) -> usize {
    let source_is_source = classify_path(source_path) == CandidateKind::Source;
    let mut distinct_defs = BTreeSet::new();
    for def in rows {
        if sym_kind != "module" && def.kind == "module" {
            continue;
        }
        if source_is_source && classify_path(&def.path) == CandidateKind::Test {
            continue;
        }
        distinct_defs.insert((def.path.as_str(), def.symbol_name.as_str()));
    }
    if change == SymbolChangeKind::Removed {
        let other_defs = distinct_defs
            .iter()
            .filter(|(path, symbol_name)| *path != source_path || *symbol_name != sym_name)
            .count();
        return if truncated {
            other_defs.saturating_add(1).max(2)
        } else {
            other_defs.saturating_add(1)
        };
    }
    if truncated {
        distinct_defs.len().max(2)
    } else {
        distinct_defs.len()
    }
}

fn run_symbol_query(
    state: &mut WorkState<'_>,
    file: &ChangedFileSymbols,
    sym: &SymbolChange,
    query: &str,
    def_count: Option<usize>,
    allow_blocking: bool,
    skip_paths: Option<&BTreeSet<String>>,
) -> Result<BTreeSet<String>, WorkspaceError> {
    let probe = state
        .corpus
        .mention_files(query, state.options.max_rarity_probe_files)?;
    for note in probe.extra_notes {
        state.push_note(note);
    }

    let mut other_paths = deduplicate_other_paths(&probe.files, &file.path);
    let total_other = other_paths.len();
    if total_other > state.options.max_candidate_files_per_symbol {
        let kept = state.options.max_candidate_files_per_symbol;
        let (omitted, message) = if probe.truncated {
            (
                None,
                format!(
                    "Checked {kept} candidate files for `{query}`; additional matching files exceeded the limit and could not all be listed."
                ),
            )
        } else {
            let omitted = total_other - kept;
            (
                Some(omitted),
                format!(
                    "Checked {kept} candidate files for `{query}`; {omitted} additional matching files were omitted."
                ),
            )
        };
        state.record_bound(
            BoundKind::CandidateFilesPerSymbol,
            kept,
            kept,
            omitted,
            Some(query.to_owned()),
            message,
        );
        other_paths.truncate(kept);
    } else if probe.truncated {
        state.record_bound(
            BoundKind::CandidateFilesPerSymbol,
            state.options.max_rarity_probe_files,
            other_paths.len(),
            None,
            Some(query.to_owned()),
            format!(
                "Mention lookup for `{query}` reached the {}-file limit; additional matching files may exist.",
                state.options.max_rarity_probe_files
            ),
        );
    }

    let scan = scan_candidate_files(state, query, &other_paths, skip_paths)?;
    let scan_incomplete = probe.truncated || total_other > scan.scanned_count;
    let effective_fanout = if scan_incomplete {
        total_other.max(probe.files.len())
    } else {
        scan.verified_count
    };
    let corpus_complete = state.corpus.unindexed_omitted().is_none();
    let can_prove_narrow = corpus_complete
        && !probe.truncated
        && total_other <= state.options.max_candidate_files_per_symbol
        && (!scan.stopped_by_scan_bytes || total_other <= state.options.max_blocking_mention_files);
    let is_blocking = allow_blocking
        && def_count == Some(1)
        && can_prove_narrow
        && scan.verified_count <= state.options.max_blocking_mention_files;

    if allow_blocking
        && def_count == Some(1)
        && !is_blocking
        && (!scan.hits.is_empty() || !can_prove_narrow)
    {
        let message = if scan.verified_count > state.options.max_blocking_mention_files {
            format!(
                "Changed symbol `{}` is mentioned in more than {} files, so its mentions are listed as non-blocking.",
                sym.name, state.options.max_blocking_mention_files
            )
        } else if !corpus_complete
            && !probe.truncated
            && total_other <= state.options.max_candidate_files_per_symbol
            && !scan.stopped_by_scan_bytes
        {
            format!(
                "Some workspace files are not indexed yet, so mentions of `{}` cannot be confirmed as narrow and are listed as non-blocking.",
                sym.name
            )
        } else {
            format!(
                "Changed symbol `{}` matched too many candidate files to verify a narrow footprint, so its mentions are listed as non-blocking.",
                sym.name
            )
        };
        state.record_bound(
            BoundKind::BlockingMentionFanout,
            state.options.max_blocking_mention_files,
            0,
            None,
            Some(sym.name.clone()),
            message,
        );
    }

    record_verified_hits(
        state,
        &VerifiedHitQuery {
            file,
            sym,
            query,
            def_count,
            is_blocking,
            effective_fanout,
        },
        scan.hits,
    );
    Ok(scan.matched_paths)
}

struct ScanOutcome {
    hits: Vec<(CorpusFile, Vec<CandidateLocation>, usize)>,
    matched_paths: BTreeSet<String>,
    verified_count: usize,
    scanned_count: usize,
    stopped_by_scan_bytes: bool,
}

fn scan_candidate_files(
    state: &mut WorkState<'_>,
    query: &str,
    other_paths: &[String],
    skip_paths: Option<&BTreeSet<String>>,
) -> Result<ScanOutcome, WorkspaceError> {
    let mut hits = Vec::new();
    let mut matched_paths = BTreeSet::new();
    let mut verified_count = 0usize;
    let mut scanned_count = 0usize;
    let mut stopped_by_scan_bytes = false;

    for (idx, cand_path) in other_paths.iter().enumerate() {
        if skip_paths.is_some_and(|skip| skip.contains(cand_path)) {
            verified_count += 1;
            scanned_count += 1;
            continue;
        }
        if state.scan_exhausted {
            stopped_by_scan_bytes = true;
            break;
        }
        let Some(candidate) = state.corpus.read_file(cand_path)? else {
            scanned_count += 1;
            continue;
        };
        if state.scan_bytes.saturating_add(candidate.content.len()) > state.options.max_scan_bytes {
            let remaining = other_paths.len().saturating_sub(idx);
            state.record_bound(
                BoundKind::ScanBytes,
                state.options.max_scan_bytes,
                state.scan_bytes,
                Some(remaining),
                Some(query.to_owned()),
                format!(
                    "Stopped scanning file contents after {} bytes (limit {} bytes); {} remaining candidate files were not read.",
                    state.scan_bytes, state.options.max_scan_bytes, remaining
                ),
            );
            state.scan_exhausted = true;
            stopped_by_scan_bytes = true;
            break;
        }
        state.scan_bytes = state.scan_bytes.saturating_add(candidate.content.len());
        scanned_count += 1;
        if candidate.junk {
            continue;
        }
        let (locations, mention_count, mentions_capped, locations_capped) =
            find_identifier_mentions(
                &candidate.content,
                query,
                state.options.max_mentions_per_file,
                state.options.max_locations_per_match,
            );
        if mentions_capped {
            state.record_bound(
                BoundKind::MentionsPerFile,
                state.options.max_mentions_per_file,
                mention_count,
                None,
                Some(format!("{query} in {cand_path}")),
                format!(
                    "Stopped counting mentions of `{query}` in `{cand_path}` after {} occurrences.",
                    state.options.max_mentions_per_file
                ),
            );
        }
        if locations_capped {
            state.record_bound(
                BoundKind::LocationsPerMatch,
                state.options.max_locations_per_match,
                locations.len(),
                None,
                Some(format!("{query} in {cand_path}")),
                format!(
                    "Kept the first {} locations for `{query}` in `{cand_path}`; additional lines were omitted.",
                    state.options.max_locations_per_match
                ),
            );
        }
        if mention_count == 0 && !mentions_capped {
            continue;
        }
        verified_count += 1;
        matched_paths.insert(candidate.path.clone());
        hits.push((candidate, locations, mention_count));
    }

    Ok(ScanOutcome {
        hits,
        matched_paths,
        verified_count,
        scanned_count,
        stopped_by_scan_bytes,
    })
}

struct VerifiedHitQuery<'a> {
    file: &'a ChangedFileSymbols,
    sym: &'a SymbolChange,
    query: &'a str,
    def_count: Option<usize>,
    is_blocking: bool,
    effective_fanout: usize,
}

fn record_verified_hits(
    state: &mut WorkState<'_>,
    context: &VerifiedHitQuery<'_>,
    hits: Vec<(CorpusFile, Vec<CandidateLocation>, usize)>,
) {
    if hits.is_empty() {
        return;
    }
    let disposition = if context.is_blocking {
        CandidateDisposition::Blocking
    } else {
        CandidateDisposition::Shown
    };
    let source_stem = effective_source_stem(&context.file.path).map(str::to_owned);
    let source_hash = context
        .file
        .after_hash
        .clone()
        .or_else(|| state.snapshot_hash(&context.file.path))
        .or_else(|| context.file.before_hash.clone());
    let qualified_query = context.query.contains("::");

    for (candidate, locations, mention_count) in hits {
        let import_linked = source_stem.as_deref().is_some_and(|stem| {
            candidate
                .imports
                .iter()
                .any(|target| import_links(target, stem))
        });
        let confidence = classify_confidence(context.def_count, import_linked, qualified_query);
        let location = locations.first().cloned().unwrap_or_else(empty_location);
        let content_hash = candidate
            .content_hash
            .or_else(|| state.snapshot_hash(&candidate.path));
        state.add_match(
            candidate.path,
            content_hash,
            CandidateMatch {
                disposition,
                confidence,
                cause: CandidateCause {
                    source_path: context.file.path.clone(),
                    source_hash: source_hash.clone(),
                    symbol: Some(context.sym.name.clone()),
                    symbol_change: Some(context.sym.change),
                    reason: plain_change_reason(
                        &context.sym.name,
                        context.sym.change,
                        &context.file.path,
                        import_linked,
                    ),
                },
                location,
                locations,
                mention_count,
                mention_file_count: Some(context.effective_fanout),
                definition_count: context.def_count,
                sibling_test: false,
            },
        );
    }
}

fn deduplicate_other_paths(files: &[String], source_path: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for path in files {
        if path != source_path && seen.insert(path.clone()) {
            out.push(path.clone());
        }
    }
    out
}

fn classify_confidence(
    def_count: Option<usize>,
    import_linked: bool,
    qualified_query: bool,
) -> CandidateConfidence {
    if def_count == Some(1) && (import_linked || qualified_query) {
        CandidateConfidence::High
    } else if def_count == Some(1) || import_linked {
        CandidateConfidence::Medium
    } else {
        CandidateConfidence::Low
    }
}

fn plain_change_reason(
    symbol_name: &str,
    change: SymbolChangeKind,
    source_path: &str,
    import_linked: bool,
) -> String {
    let verb = match change {
        SymbolChangeKind::Added => "was added in",
        SymbolChangeKind::Removed => "was removed from",
        SymbolChangeKind::SignatureChanged => "changed signature in",
        SymbolChangeKind::BodyChanged => "changed implementation in",
        SymbolChangeKind::SignatureAndBodyChanged => "changed signature and implementation in",
    };
    if import_linked {
        format!("`{symbol_name}` {verb} `{source_path}` and is mentioned here (imports module).")
    } else {
        format!("`{symbol_name}` {verb} `{source_path}` and is mentioned here.")
    }
}

fn finalize_candidates(
    state: &mut WorkState<'_>,
) -> (Vec<AffectedCandidate>, Vec<AffectedCandidate>) {
    let mut blocking = Vec::new();
    let mut shown = Vec::new();
    let builders = std::mem::take(&mut state.candidates);
    for (path, mut builder) in builders {
        if builder.matches.is_empty() {
            continue;
        }
        sort_matches(&mut builder.matches);
        let primary = &builder.matches[0];
        let disposition = if builder
            .matches
            .iter()
            .any(|item| item.disposition == CandidateDisposition::Blocking)
        {
            CandidateDisposition::Blocking
        } else {
            CandidateDisposition::Shown
        };
        let candidate = AffectedCandidate {
            kind: classify_path(&path),
            path,
            content_hash: builder.content_hash,
            disposition,
            confidence: primary.confidence,
            cause: primary.cause.clone(),
            location: primary.location.clone(),
            mention_count: primary.mention_count,
            mention_file_count: primary.mention_file_count,
            definition_count: primary.definition_count,
            sibling_test: primary.sibling_test,
            matches: builder.matches,
        };
        match disposition {
            CandidateDisposition::Blocking => blocking.push(candidate),
            CandidateDisposition::Shown => shown.push(candidate),
        }
    }

    sort_blocking(&mut blocking);
    sort_shown(&mut shown);

    if blocking.len() > state.options.max_blocking_candidates {
        let kept = state.options.max_blocking_candidates;
        let omitted = blocking.len() - kept;
        state.record_bound(
            BoundKind::BlockingCandidates,
            kept,
            kept,
            Some(omitted),
            None,
            format!("Returned {kept} blocking candidates; {omitted} additional blocking files were omitted."),
        );
        blocking.truncate(kept);
    }
    if shown.len() > state.options.max_shown_candidates {
        let kept = state.options.max_shown_candidates;
        let omitted = shown.len() - kept;
        state.record_bound(
            BoundKind::ShownCandidates,
            kept,
            kept,
            Some(omitted),
            None,
            format!(
                "Returned {kept} informational candidates; {omitted} additional files were omitted."
            ),
        );
        shown.truncate(kept);
    }

    (blocking, shown)
}

fn sort_matches(matches: &mut [CandidateMatch]) {
    matches.sort_by(|a, b| {
        (
            a.disposition,
            !a.sibling_test,
            confidence_rank(a.confidence),
            a.mention_file_count.unwrap_or(usize::MAX),
            a.cause
                .symbol_change
                .map(symbol_priority)
                .unwrap_or(u8::MAX),
            a.cause.symbol.as_deref(),
            a.cause.source_path.as_str(),
        )
            .cmp(&(
                b.disposition,
                !b.sibling_test,
                confidence_rank(b.confidence),
                b.mention_file_count.unwrap_or(usize::MAX),
                b.cause
                    .symbol_change
                    .map(symbol_priority)
                    .unwrap_or(u8::MAX),
                b.cause.symbol.as_deref(),
                b.cause.source_path.as_str(),
            ))
    });
}

fn sort_blocking(items: &mut [AffectedCandidate]) {
    items.sort_by(|a, b| {
        (
            !a.sibling_test,
            confidence_rank(a.confidence),
            blocking_kind_rank(a.kind),
            a.path.as_str(),
        )
            .cmp(&(
                !b.sibling_test,
                confidence_rank(b.confidence),
                blocking_kind_rank(b.kind),
                b.path.as_str(),
            ))
    });
}

fn sort_shown(items: &mut [AffectedCandidate]) {
    items.sort_by(|a, b| {
        (
            min_mention_file_count(a),
            confidence_rank(a.confidence),
            shown_kind_rank(a.kind),
            a.path.as_str(),
        )
            .cmp(&(
                min_mention_file_count(b),
                confidence_rank(b.confidence),
                shown_kind_rank(b.kind),
                b.path.as_str(),
            ))
    });
}

fn min_mention_file_count(candidate: &AffectedCandidate) -> usize {
    candidate
        .matches
        .iter()
        .filter_map(|item| item.mention_file_count)
        .min()
        .unwrap_or(usize::MAX)
}

fn confidence_rank(confidence: CandidateConfidence) -> u8 {
    match confidence {
        CandidateConfidence::High => 0,
        CandidateConfidence::Medium => 1,
        CandidateConfidence::Low => 2,
    }
}

fn blocking_kind_rank(kind: CandidateKind) -> u8 {
    match kind {
        CandidateKind::Test => 0,
        CandidateKind::Source => 1,
        CandidateKind::Doc => 2,
    }
}

fn shown_kind_rank(kind: CandidateKind) -> u8 {
    match kind {
        CandidateKind::Source => 0,
        CandidateKind::Test => 1,
        CandidateKind::Doc => 2,
    }
}

fn empty_location() -> CandidateLocation {
    CandidateLocation {
        line: None,
        column: None,
        excerpt: None,
    }
}

fn push_unique_note(notes: &mut Vec<String>, note: String) {
    if !note.is_empty() && !notes.contains(&note) {
        notes.push(note);
    }
}

#[cfg(test)]
#[path = "compute.tests.rs"]
mod tests;

#[cfg(test)]
#[path = "history_replay.tests.rs"]
mod history_replay_tests;
