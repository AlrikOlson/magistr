use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

use super::*;
use crate::affected_candidates::classify::classify_path;
use crate::changed_symbols::{
    ChangedFileSymbols, ChangedSymbolsReport, FileLevelReason, FileSymbolDetail, diff_file_symbols,
    symbol_language,
};
use crate::file_content::FileContent;
use crate::indexer::{extract, is_junk};
use crate::paths::{is_owner_path, is_safe_relative};
use crate::snapshot::{ChangeKind, SnapshotBlobStore};

const TARGET_ELIGIBLE_COMMITS: usize = 160;
const MAX_CHANGED_PATHS: usize = 40;

/// The share of co-changed files a blocking candidate from another file in
/// the commit reaches. The replay applies a whole commit at once, so a file
/// the commit wrote to call a newly added symbol already mentions it. Worked
/// one change at a time, that file cannot mention the symbol before it is
/// written, and an addition never blocks. When additions still blocked, the
/// replay reached 0.4048, 91 of the files through added symbols alone;
/// through every other cause it reached 0.2693, before and after that rule.
const MIN_COMBINED_RECALL: f64 = 0.26;

struct CommitChange {
    status: char,
    old_sha: String,
    path: String,
}

struct ReplayCommit {
    sha: String,
    parent: Option<String>,
    changes: Vec<CommitChange>,
}

struct ReplayFile {
    path: String,
    content: Arc<str>,
    symbols: Vec<(String, String, u32)>,
    imports: Vec<String>,
    tokens: Vec<u32>,
}

#[derive(Default)]
struct ReplayCorpus {
    path_to_id: BTreeMap<String, u32>,
    files: Vec<Option<ReplayFile>>,
    free_ids: Vec<u32>,
    token_ids: HashMap<String, u32>,
    token_files: Vec<BTreeSet<u32>>,
    exact_defs: HashMap<String, BTreeSet<(String, String, String, u32)>>,
    bare_defs: HashMap<String, BTreeSet<(String, String, String, u32)>>,
}

#[derive(Default)]
struct ReplayStats {
    eligible_count: usize,
    blocking_counts: Vec<usize>,
    hit_src: usize,
    total_src: usize,
    hit_test: usize,
    total_test: usize,
    shown_hit_src: usize,
    shown_hit_test: usize,
    non_lang_src_total: usize,
    non_lang_src_hit: usize,
    lang_src_total: usize,
    lang_src_hit: usize,
    missed: BTreeMap<(String, &'static str), usize>,
}

struct PreparedFile {
    path: String,
    content: Arc<str>,
    symbols: Vec<(String, String, u32)>,
    imports: Vec<String>,
    tokens: Vec<String>,
}

struct PreparedFileDiff {
    path: String,
    status: char,
    before: Option<Arc<str>>,
    after: Option<Arc<str>>,
}

impl ReplayCorpus {
    fn intern_token(&mut self, token: &str) -> u32 {
        if let Some(&id) = self.token_ids.get(token) {
            return id;
        }
        let id = self.token_files.len() as u32;
        self.token_ids.insert(token.to_owned(), id);
        self.token_files.push(BTreeSet::new());
        id
    }

    fn alloc_id(&mut self) -> u32 {
        if let Some(reused) = self.free_ids.pop() {
            reused
        } else {
            let next = self.files.len() as u32;
            self.files.push(None);
            next
        }
    }

    fn upsert_prepared(&mut self, item: &PreparedFile) {
        self.remove_path(&item.path);
        if !is_admitted_replay_path(&item.path)
            || item.content.len() > SnapshotBlobStore::MAX_FILE_BYTES
        {
            return;
        }
        let id = self.alloc_id();
        let mut token_list = Vec::with_capacity(item.tokens.len());
        for tok in &item.tokens {
            let tid = self.intern_token(tok);
            self.token_files[tid as usize].insert(id);
            token_list.push(tid);
        }
        for (name, kind, line) in &item.symbols {
            let loc = (item.path.clone(), name.clone(), kind.clone(), *line);
            self.exact_defs
                .entry(name.clone())
                .or_default()
                .insert(loc.clone());
            let bare = name.rsplit_once("::").map_or(name.as_str(), |(_, m)| m);
            self.bare_defs
                .entry(bare.to_owned())
                .or_default()
                .insert(loc);
        }
        self.path_to_id.insert(item.path.clone(), id);
        self.files[id as usize] = Some(ReplayFile {
            path: item.path.clone(),
            content: Arc::clone(&item.content),
            symbols: item.symbols.clone(),
            imports: item.imports.clone(),
            tokens: token_list,
        });
    }

    fn remove_path(&mut self, path: &str) {
        let Some(id) = self.path_to_id.remove(path) else {
            return;
        };
        let Some(old) = self.files[id as usize].take() else {
            return;
        };
        for (name, kind, line) in &old.symbols {
            let loc = (old.path.clone(), name.clone(), kind.clone(), *line);
            if let Some(set) = self.exact_defs.get_mut(name) {
                set.remove(&loc);
            }
            let bare = name.rsplit_once("::").map_or(name.as_str(), |(_, m)| m);
            if let Some(set) = self.bare_defs.get_mut(bare) {
                set.remove(&loc);
            }
        }
        for tid in old.tokens {
            self.token_files[tid as usize].remove(&id);
        }
        self.free_ids.push(id);
    }

    fn file_by_path(&self, path: &str) -> Option<&ReplayFile> {
        let &id = self.path_to_id.get(path)?;
        self.files[id as usize].as_ref()
    }
}

impl CandidateCorpus for ReplayCorpus {
    fn all_paths(&self) -> Vec<String> {
        self.path_to_id.keys().cloned().collect()
    }

    fn file_source_snapshot(&self, path: &str) -> Option<(Option<String>, Option<String>)> {
        self.file_by_path(path)
            .map(|file| (None, Some(file.content.as_ref().to_owned())))
    }

    fn definitions(
        &self,
        symbol: &str,
        limit: usize,
    ) -> Result<(Vec<CorpusDefinition>, bool), WorkspaceError> {
        if symbol.trim().is_empty() || limit == 0 {
            return Ok((Vec::new(), false));
        }
        let table = if symbol.contains("::") {
            &self.exact_defs
        } else {
            &self.bare_defs
        };
        let Some(locs) = table.get(symbol) else {
            return Ok((Vec::new(), false));
        };
        let mut defs = Vec::with_capacity(limit.min(locs.len()));
        for (idx, (path, symbol_name, kind, line)) in locs.iter().enumerate() {
            if idx >= limit {
                return Ok((defs, true));
            }
            defs.push(CorpusDefinition {
                path: path.clone(),
                symbol_name: symbol_name.clone(),
                kind: kind.clone(),
                line: *line,
            });
        }
        Ok((defs, false))
    }

    fn mention_files(
        &self,
        query: &str,
        rarity_limit: usize,
    ) -> Result<CorpusMentionProbe, WorkspaceError> {
        let tokens = split_query_tokens(query);
        if tokens.is_empty() || rarity_limit == 0 {
            return Ok(CorpusMentionProbe::default());
        }
        let mut sets: Vec<&BTreeSet<u32>> = Vec::with_capacity(tokens.len());
        for token in &tokens {
            let Some(&tid) = self.token_ids.get(*token) else {
                return Ok(CorpusMentionProbe::default());
            };
            sets.push(&self.token_files[tid as usize]);
        }
        sets.sort_by_key(|set| set.len());
        let check_exact = tokens.len() > 1 || query.len() > tokens[0].len();
        let mut matched = Vec::new();
        let mut truncated = false;
        for &fid in sets[0] {
            if !sets[1..].iter().all(|other| other.contains(&fid)) {
                continue;
            }
            let Some(file) = self.files[fid as usize].as_ref() else {
                continue;
            };
            if check_exact && !file.content.contains(query) {
                continue;
            }
            if matched.len() >= rarity_limit {
                truncated = true;
                break;
            }
            matched.push(file.path.clone());
        }
        matched.sort();
        Ok(CorpusMentionProbe {
            files: matched,
            truncated,
            extra_notes: Vec::new(),
        })
    }

    fn read_file(&self, path: &str) -> Result<Option<CorpusFile>, WorkspaceError> {
        let Some(file) = self.file_by_path(path) else {
            return Ok(None);
        };
        Ok(Some(CorpusFile {
            path: file.path.clone(),
            content: file.content.as_ref().to_owned(),
            content_hash: None,
            imports: file.imports.clone(),
            junk: false,
        }))
    }
}

const SKIPPED_REPLAY_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "ico", "svg", "wasm", "woff", "woff2", "ttf", "otf",
    "pdf", "zip", "gz", "zst", "tar", "lock",
];

fn prepare_file(path: String, content: Arc<str>) -> PreparedFile {
    let mut slices = HashSet::new();
    collect_identifier_slices(&content, &mut slices);
    let tokens = slices.into_iter().map(str::to_owned).collect();
    let (symbols, imports) = match symbol_language(&path) {
        Some(lang) => match extract(lang, &content) {
            Ok(extracted) => (
                extracted
                    .symbols
                    .into_iter()
                    .map(|sym| (sym.name, sym.kind.to_owned(), sym.start_line))
                    .collect(),
                extracted.imports,
            ),
            Err(_) => (Vec::new(), Vec::new()),
        },
        None => (Vec::new(), Vec::new()),
    };
    PreparedFile {
        path,
        content,
        symbols,
        imports,
        tokens,
    }
}

fn has_skipped_replay_extension(path: &str) -> bool {
    let filename = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let Some((_, ext)) = filename.rsplit_once('.') else {
        return false;
    };
    SKIPPED_REPLAY_EXTENSIONS
        .iter()
        .any(|skip| ext.eq_ignore_ascii_case(skip))
}

fn is_admitted_replay_path(path: &str) -> bool {
    is_safe_relative(path)
        && !is_owner_path(Path::new(path))
        && !is_junk(path)
        && !has_skipped_replay_extension(path)
}

fn is_code_source(path: &str) -> bool {
    classify_path(path) == CandidateKind::Source && symbol_language(path).is_some()
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$')
}

fn collect_identifier_slices<'a>(content: &'a str, out: &mut HashSet<&'a str>) {
    let bytes = content.as_bytes();
    let mut start: Option<usize> = None;
    for (idx, &b) in bytes.iter().enumerate() {
        if is_ident_byte(b) {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(s) = start.take() {
            out.insert(&content[s..idx]);
        }
    }
    if let Some(s) = start {
        out.insert(&content[s..]);
    }
}

fn split_query_tokens(query: &str) -> Vec<&str> {
    let bytes = query.as_bytes();
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, &b) in bytes.iter().enumerate() {
        if is_ident_byte(b) {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(s) = start.take() {
            tokens.push(&query[s..idx]);
        }
    }
    if let Some(s) = start {
        tokens.push(&query[s..]);
    }
    tokens
}

fn decode_text(bytes: Vec<u8>) -> Option<Arc<str>> {
    if bytes.len() > SnapshotBlobStore::MAX_FILE_BYTES {
        return None;
    }
    match FileContent::decode(bytes) {
        FileContent::Text(text) => Some(Arc::from(text)),
        FileContent::Binary(_) => None,
    }
}

fn is_eligible_commit(commit: &ReplayCommit) -> bool {
    commit.changes.len() <= MAX_CHANGED_PATHS
        && commit.changes.iter().any(|c| is_code_source(&c.path))
}

fn load_first_parent_commits(repo_root: &Path, limit: Option<usize>) -> Vec<ReplayCommit> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_root)
        .arg("log")
        .arg("--first-parent");
    if let Some(n) = limit {
        cmd.arg("-n").arg(n.to_string());
    }
    let output = cmd
        .args([
            "--no-renames",
            "--raw",
            "--abbrev=40",
            "-z",
            "--format=COMMIT %H %P",
        ])
        .output()
        .expect("git log --first-parent");
    assert!(
        output.status.success(),
        "git log failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    parse_raw_log_z(&output.stdout)
}

fn parse_raw_log_z(bytes: &[u8]) -> Vec<ReplayCommit> {
    let tokens: Vec<&[u8]> = bytes.split(|&b| b == 0).collect();
    let mut commits = Vec::new();
    let mut current: Option<ReplayCommit> = None;
    let mut idx = 0usize;
    while idx < tokens.len() {
        let raw = tokens[idx];
        idx += 1;
        let trimmed = raw
            .iter()
            .position(|&b| b != b'\n' && b != b'\r')
            .map_or(&[][..], |pos| &raw[pos..]);
        if trimmed.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(trimmed);
        if let Some(rest) = text.strip_prefix("COMMIT ") {
            if let Some(prev) = current.take() {
                commits.push(prev);
            }
            let mut parts = rest.split_whitespace();
            let sha = parts.next().unwrap_or_default().to_owned();
            let parent = parts.next().map(str::to_owned);
            current = Some(ReplayCommit {
                sha,
                parent,
                changes: Vec::new(),
            });
            continue;
        }
        if text.starts_with(':')
            && let Some(commit) = current.as_mut()
            && idx < tokens.len()
        {
            let parts: Vec<&str> = text.split_whitespace().collect();
            let path = String::from_utf8_lossy(tokens[idx]).into_owned();
            idx += 1;
            if parts.len() >= 5 {
                let old_sha = parts[2].to_owned();
                let status = parts[4].chars().next().unwrap_or('M');
                commit.changes.push(CommitChange {
                    status,
                    old_sha,
                    path,
                });
            }
        }
    }
    if let Some(prev) = current {
        commits.push(prev);
    }
    commits
}

fn load_head_tree_entries(repo_root: &Path) -> Vec<(String, String)> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["ls-tree", "-r", "-l", "-z", "HEAD"])
        .output()
        .expect("git ls-tree");
    assert!(
        output.status.success(),
        "git ls-tree failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut out = Vec::new();
    for record in output.stdout.split(|&b| b == 0) {
        if record.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(record);
        let Some((meta, path)) = text.split_once('\t') else {
            continue;
        };
        let mut cols = meta.split_whitespace();
        let _mode = cols.next();
        let kind = cols.next();
        let sha = cols.next();
        let size = cols.next().and_then(|s| s.parse::<usize>().ok());
        if kind == Some("blob")
            && let Some(sha) = sha
            && size.is_some_and(|n| n <= SnapshotBlobStore::MAX_FILE_BYTES)
            && is_admitted_replay_path(path)
        {
            out.push((sha.to_owned(), path.to_owned()));
        }
    }
    out
}

fn cat_file_batch(repo_root: &Path, specs: &[String]) -> HashMap<String, Vec<u8>> {
    if specs.is_empty() {
        return HashMap::new();
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn git cat-file --batch");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let mut result = HashMap::with_capacity(specs.len());

    std::thread::scope(|scope| {
        scope.spawn(move || {
            for spec in specs {
                let _ = writeln!(stdin, "{spec}");
            }
            let _ = stdin.flush();
        });
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        for spec in specs {
            line.clear();
            let read = reader.read_line(&mut line).expect("cat-file header");
            if read == 0 {
                break;
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() == 3
                && let Ok(size) = parts[2].parse::<usize>()
            {
                let mut buf = vec![0u8; size];
                reader.read_exact(&mut buf).expect("cat-file payload");
                let mut lf = [0u8; 1];
                reader.read_exact(&mut lf).expect("cat-file trailing lf");
                if parts[1] == "blob" {
                    result.insert(spec.clone(), buf);
                }
            }
        }
    });

    let status = child.wait().expect("wait cat-file");
    assert!(status.success(), "git cat-file --batch failed: {status}");
    result
}

fn worker_count() -> usize {
    std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(32)
}

fn prepare_blobs_parallel(
    items: Vec<((String, String), Arc<str>)>,
) -> HashMap<(String, String), PreparedFile> {
    if items.is_empty() {
        return HashMap::new();
    }
    let workers = worker_count().max(1);
    let chunk_size = items.len().div_ceil(workers).max(1);
    let chunks: Vec<Vec<((String, String), PreparedFile)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|((sha, path), content)| {
                            (
                                (sha.clone(), path.clone()),
                                prepare_file(path.clone(), Arc::clone(content)),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("prepare file worker"))
            .collect()
    });
    let mut out = HashMap::with_capacity(items.len());
    for chunk in chunks {
        for (key, prepared) in chunk {
            out.insert(key, prepared);
        }
    }
    out
}

fn build_changed_reports_parallel(
    prefix: &[ReplayCommit],
    corpus: &ReplayCorpus,
    blob_texts: &HashMap<String, Arc<str>>,
) -> Vec<Option<ChangedSymbolsReport>> {
    let mut live_texts: HashMap<&str, Arc<str>> = corpus
        .path_to_id
        .iter()
        .filter_map(|(path, &id)| {
            corpus.files[id as usize]
                .as_ref()
                .map(|file| (path.as_str(), Arc::clone(&file.content)))
        })
        .collect();

    let mut tasks: Vec<(usize, Vec<PreparedFileDiff>)> = Vec::new();
    for (idx, commit) in prefix.iter().enumerate() {
        if is_eligible_commit(commit) {
            let diffs = commit
                .changes
                .iter()
                .map(|c| {
                    let before = match c.status {
                        'A' => None,
                        _ => blob_texts.get(&c.old_sha).cloned(),
                    };
                    let after = match c.status {
                        'D' => None,
                        _ => live_texts.get(c.path.as_str()).cloned(),
                    };
                    PreparedFileDiff {
                        path: c.path.clone(),
                        status: c.status,
                        before,
                        after,
                    }
                })
                .collect();
            tasks.push((idx, diffs));
        }
        for c in &commit.changes {
            if c.status == 'A' {
                live_texts.remove(c.path.as_str());
            } else if let Some(text) = blob_texts.get(&c.old_sha) {
                live_texts.insert(c.path.as_str(), Arc::clone(text));
            } else {
                live_texts.remove(c.path.as_str());
            }
        }
    }

    let workers = worker_count().max(1);
    let chunk_size = tasks.len().div_ceil(workers).max(1);
    let computed_chunks: Vec<Vec<(usize, ChangedSymbolsReport)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = tasks
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|(idx, diffs)| {
                            let commit = &prefix[*idx];
                            let files = diffs
                                .iter()
                                .map(|item| ChangedFileSymbols {
                                    path: item.path.clone(),
                                    kind: match item.status {
                                        'A' => ChangeKind::Added,
                                        'D' => ChangeKind::Removed,
                                        _ => ChangeKind::Modified,
                                    },
                                    before_hash: None,
                                    after_hash: None,
                                    detail: build_file_detail(
                                        &item.path,
                                        item.status,
                                        item.before.as_deref(),
                                        item.after.as_deref(),
                                    ),
                                })
                                .collect();
                            (
                                *idx,
                                ChangedSymbolsReport {
                                    before_revision: commit.parent.clone().unwrap_or_default(),
                                    after_revision: commit.sha.clone(),
                                    files,
                                },
                            )
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("diff worker"))
            .collect()
    });

    let mut reports: Vec<Option<ChangedSymbolsReport>> = vec![None; prefix.len()];
    for chunk in computed_chunks {
        for (idx, report) in chunk {
            reports[idx] = Some(report);
        }
    }
    reports
}

fn build_file_detail(
    path: &str,
    status: char,
    before_src: Option<&str>,
    after_src: Option<&str>,
) -> FileSymbolDetail {
    let Some(lang) = symbol_language(path) else {
        return FileSymbolDetail::FileLevel {
            reason: FileLevelReason::UnsupportedLanguage,
            message: format!(
                "no symbol extractor is available for `{path}`; reporting change at file level"
            ),
        };
    };
    if status != 'A' && before_src.is_none() {
        return FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingEarlierContent,
            message: format!("earlier content unavailable for `{path}`"),
        };
    }
    if status != 'D' && after_src.is_none() {
        return FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingLaterContent,
            message: format!("later content unavailable for `{path}`"),
        };
    }
    diff_file_symbols(lang, before_src, after_src).unwrap_or_else(|reason| {
        FileSymbolDetail::FileLevel {
            reason,
            message: format!("could not parse `{path}` as {lang}; reporting change at file level"),
        }
    })
}

fn classify_miss_reason(
    path: &str,
    is_test: bool,
    shown_set: &HashSet<&str>,
    changed: &ChangedSymbolsReport,
) -> &'static str {
    if shown_set.contains(path) {
        return "in_shown_not_blocking";
    }
    let other_code_files: Vec<_> = changed
        .files
        .iter()
        .filter(|f| f.path != path && is_code_source(&f.path))
        .collect();
    let has_mod_or_rem = other_code_files.iter().any(|f| {
        matches!(
            &f.detail,
            FileSymbolDetail::Symbols {
                removed,
                changed,
                ..
            } if !removed.is_empty() || !changed.is_empty()
        )
    });
    if !has_mod_or_rem {
        let has_added = other_code_files.iter().any(
            |f| matches!(&f.detail, FileSymbolDetail::Symbols { added, .. } if !added.is_empty()),
        );
        return if has_added {
            "only_added_symbols_in_other_sources"
        } else {
            "no_symbol_changes_in_other_sources"
        };
    }
    if is_test {
        "test_not_matched_by_sibling_or_mention"
    } else {
        "source_not_matched_in_blocking_or_shown"
    }
}

fn record_commit_metrics(
    commit: &ReplayCommit,
    changed: &ChangedSymbolsReport,
    report: &AffectedCandidatesReport,
    stats: &mut ReplayStats,
) {
    stats.eligible_count += 1;
    stats.blocking_counts.push(report.blocking.len());

    let blocking_set: HashSet<&str> = report.blocking.iter().map(|c| c.path.as_str()).collect();
    let shown_set: HashSet<&str> = report.shown.iter().map(|c| c.path.as_str()).collect();
    let mut blocked_by: HashMap<&str, Vec<&str>> = HashMap::new();
    for cand in &report.blocking {
        let sources = blocked_by.entry(cand.path.as_str()).or_default();
        for item in &cand.matches {
            if item.disposition == CandidateDisposition::Blocking {
                sources.push(item.cause.source_path.as_str());
            }
        }
    }

    let total_code_src_in_commit = commit
        .changes
        .iter()
        .filter(|c| is_code_source(&c.path))
        .count();
    let total_any_src_in_commit = commit
        .changes
        .iter()
        .filter(|c| classify_path(&c.path) == CandidateKind::Source)
        .count();

    for c in &commit.changes {
        if !matches!(c.status, 'M' | 'D') {
            continue;
        }
        if is_code_source(&c.path) {
            if total_code_src_in_commit >= 2 {
                stats.total_src += 1;
                stats.lang_src_total += 1;
                let hit = blocked_by
                    .get(c.path.as_str())
                    .is_some_and(|sources| sources.iter().any(|src| *src != c.path.as_str()));
                if hit {
                    stats.hit_src += 1;
                    stats.lang_src_hit += 1;
                } else {
                    if shown_set.contains(c.path.as_str()) {
                        stats.shown_hit_src += 1;
                    }
                    let reason = classify_miss_reason(&c.path, false, &shown_set, changed);
                    *stats.missed.entry((c.path.clone(), reason)).or_insert(0) += 1;
                }
            }
        } else if classify_path(&c.path) == CandidateKind::Source {
            if total_any_src_in_commit >= 2 {
                stats.non_lang_src_total += 1;
                let hit = blocked_by
                    .get(c.path.as_str())
                    .is_some_and(|sources| sources.iter().any(|src| *src != c.path.as_str()));
                if hit {
                    stats.non_lang_src_hit += 1;
                }
            }
        } else if classify_path(&c.path) == CandidateKind::Test {
            stats.total_test += 1;
            if blocking_set.contains(c.path.as_str()) {
                stats.hit_test += 1;
            } else {
                if shown_set.contains(c.path.as_str()) {
                    stats.shown_hit_test += 1;
                }
                let reason = classify_miss_reason(&c.path, true, &shown_set, changed);
                *stats.missed.entry((c.path.clone(), reason)).or_insert(0) += 1;
            }
        }
    }
}

fn step_corpus_backward(
    corpus: &mut ReplayCorpus,
    commit: &ReplayCommit,
    prepared: &HashMap<(String, String), PreparedFile>,
) {
    for c in &commit.changes {
        if c.status == 'A' {
            corpus.remove_path(&c.path);
        } else if let Some(item) = prepared.get(&(c.old_sha.clone(), c.path.clone())) {
            corpus.upsert_prepared(item);
        } else {
            corpus.remove_path(&c.path);
        }
    }
}

fn median_usize(values: &[usize]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        sorted[n / 2] as f64
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) as f64 / 2.0
    }
}

fn collect_replay_prefix(repo_root: &Path) -> Vec<ReplayCommit> {
    let mut commits = load_first_parent_commits(repo_root, Some(450));
    let mut eligible = commits.iter().filter(|c| is_eligible_commit(c)).count();
    if eligible < TARGET_ELIGIBLE_COMMITS {
        commits = load_first_parent_commits(repo_root, None);
        eligible = commits.iter().filter(|c| is_eligible_commit(c)).count();
    }
    assert!(
        eligible >= TARGET_ELIGIBLE_COMMITS,
        "expected at least {TARGET_ELIGIBLE_COMMITS} eligible commits, found {eligible}"
    );
    let mut seen = 0usize;
    let mut cutoff = commits.len();
    for (idx, commit) in commits.iter().enumerate() {
        if is_eligible_commit(commit) {
            seen += 1;
            if seen == TARGET_ELIGIBLE_COMMITS {
                cutoff = idx + 1;
                break;
            }
        }
    }
    commits.truncate(cutoff);
    commits
}

fn print_missed_diagnostic(missed: &BTreeMap<(String, &'static str), usize>) {
    let mut pairs: Vec<_> = missed.iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    eprintln!("history_replay top missed (path, reason):");
    for ((path, reason), count) in pairs.into_iter().take(25) {
        eprintln!("  {count}x ({path}, {reason})");
    }
}

#[test]
fn real_repo_history_replay_meets_noise_and_recall_criteria() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if !repo_root.join(".git").exists() {
        return;
    }
    let started = Instant::now();
    let prefix = collect_replay_prefix(&repo_root);
    let head_entries = load_head_tree_entries(&repo_root);

    let mut needed_shas = BTreeSet::new();
    let mut needed_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    for (sha, path) in &head_entries {
        needed_shas.insert(sha.clone());
        needed_pairs.insert((sha.clone(), path.clone()));
    }
    for commit in &prefix {
        for c in &commit.changes {
            if c.status != 'A'
                && c.old_sha.chars().any(|ch| ch != '0')
                && is_admitted_replay_path(&c.path)
            {
                needed_shas.insert(c.old_sha.clone());
                needed_pairs.insert((c.old_sha.clone(), c.path.clone()));
            }
        }
    }

    let shas: Vec<String> = needed_shas.into_iter().collect();
    let raw_blobs = cat_file_batch(&repo_root, &shas);
    let blob_texts: HashMap<String, Arc<str>> = raw_blobs
        .into_iter()
        .filter_map(|(sha, bytes)| decode_text(bytes).map(|text| (sha, text)))
        .collect();

    let prep_items: Vec<((String, String), Arc<str>)> = needed_pairs
        .into_iter()
        .filter_map(|(sha, path)| {
            let text = blob_texts.get(&sha)?;
            Some(((sha, path), Arc::clone(text)))
        })
        .collect();
    let prepared = prepare_blobs_parallel(prep_items);

    let mut corpus = ReplayCorpus::default();
    for (sha, path) in &head_entries {
        if let Some(item) = prepared.get(&(sha.clone(), path.clone())) {
            corpus.upsert_prepared(item);
        }
    }
    let mut reports = build_changed_reports_parallel(&prefix, &corpus, &blob_texts);
    let prep_elapsed = started.elapsed().as_secs_f64();

    let options = AffectedCandidatesOptions::default();
    let mut stats = ReplayStats {
        blocking_counts: Vec::with_capacity(TARGET_ELIGIBLE_COMMITS),
        ..ReplayStats::default()
    };

    for (idx, commit) in prefix.iter().enumerate() {
        if let Some(changed) = reports[idx].take() {
            let report = compute_affected_candidates(&changed, &corpus, &options)
                .expect("compute affected candidates");
            record_commit_metrics(commit, &changed, &report, &mut stats);
        }
        step_corpus_backward(&mut corpus, commit, &prepared);
    }

    let median_blocking = median_usize(&stats.blocking_counts);
    let total = stats.total_src + stats.total_test;
    let combined_recall = if total == 0 {
        1.0
    } else {
        (stats.hit_src + stats.hit_test) as f64 / total as f64
    };
    eprintln!(
        "history_replay: commits={} median_blocking={:.2} src={}/{} test={}/{} combined_recall={:.4} (shown_extra=src:{},test:{} lang_src={}/{} nonlang_src={}/{}) prep={:.2}s total={:.2}s",
        stats.eligible_count,
        median_blocking,
        stats.hit_src,
        stats.total_src,
        stats.hit_test,
        stats.total_test,
        combined_recall,
        stats.shown_hit_src,
        stats.shown_hit_test,
        stats.lang_src_hit,
        stats.lang_src_total,
        stats.non_lang_src_hit,
        stats.non_lang_src_total,
        prep_elapsed,
        started.elapsed().as_secs_f64()
    );
    if combined_recall < MIN_COMBINED_RECALL {
        print_missed_diagnostic(&stats.missed);
    }

    assert_eq!(stats.eligible_count, TARGET_ELIGIBLE_COMMITS);
    assert!(
        median_blocking <= 10.0,
        "median blocking {median_blocking:.2} exceeded 10.0"
    );
    assert!(
        combined_recall >= MIN_COMBINED_RECALL,
        "combined recall {combined_recall:.4} was below {MIN_COMBINED_RECALL}"
    );
}
