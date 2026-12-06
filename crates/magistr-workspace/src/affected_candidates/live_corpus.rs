use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::compute::{CandidateCorpus, CorpusDefinition, CorpusFile, CorpusMentionProbe};
use crate::changed_symbols::{is_sha256_hex, read_live_matching, symbol_language};
use crate::contracts::{ErrorKind, Freshness, WorkspaceError};
use crate::file_content::FileContent;
use crate::index::{IndexError, WorkspaceIndex};
use crate::snapshot::{EntryKind, ManifestEntry, SourceSnapshot};

const MAX_COLD_FALLBACK_FILES: usize = 256;
const MAX_UNKNOWN_DIRECT_SCAN: usize = 64;

#[derive(Debug, Clone)]
struct InMemoryFile {
    content: String,
    content_hash: Option<String>,
    symbols: Vec<(String, String, u32)>,
    imports: Vec<String>,
    junk: bool,
}

impl InMemoryFile {
    fn to_corpus_file(&self, path: &str) -> CorpusFile {
        CorpusFile {
            path: path.to_owned(),
            content: self.content.clone(),
            content_hash: self.content_hash.clone(),
            imports: self.imports.clone(),
            junk: self.junk,
        }
    }
}

enum CorpusMode {
    ColdFallback(BTreeMap<String, InMemoryFile>),
    Live {
        supplemental: BTreeMap<String, InMemoryFile>,
    },
}

/// Live workspace corpus backed by the derived workspace index and verified snapshot entries.
pub(crate) struct LiveWorkspaceCorpus<'a> {
    root: PathBuf,
    index: &'a WorkspaceIndex,
    snapshot_entries: BTreeMap<String, ManifestEntry>,
    mode: CorpusMode,
    unindexed_omitted: Option<(usize, usize)>,
    notes: Vec<String>,
}

impl<'a> LiveWorkspaceCorpus<'a> {
    pub(crate) fn new(
        root: PathBuf,
        index: &'a WorkspaceIndex,
        after: &'a SourceSnapshot,
    ) -> Result<Self, WorkspaceError> {
        let snapshot_entries = after.manifest.entries.clone();
        let admitted_paths = admitted_text_paths(&snapshot_entries);
        let status = index.status();
        let mut notes = Vec::new();

        if status.tier == 0 || status.generation == 0 || status.freshness == Freshness::Cold {
            if admitted_paths.len() > MAX_COLD_FALLBACK_FILES {
                return Err(WorkspaceError::new(
                    ErrorKind::IndexUnavailable,
                    "Affected candidates require a ready workspace index; retry once initial indexing completes.",
                ));
            }
            let fallback = scan_live_files(&root, &snapshot_entries, &admitted_paths);
            notes.push(
                "The workspace index is still warming, so files were scanned directly.".to_owned(),
            );
            return Ok(Self {
                root,
                index,
                snapshot_entries,
                mode: CorpusMode::ColdFallback(fallback),
                unindexed_omitted: None,
                notes,
            });
        }

        let unknown = match index.unknown_paths(&admitted_paths) {
            Ok(mut paths) => {
                paths.sort();
                paths
            }
            Err(IndexError::Unavailable(msg))
                if msg.contains("Index is opening")
                    && admitted_paths.len() <= MAX_COLD_FALLBACK_FILES =>
            {
                let fallback = scan_live_files(&root, &snapshot_entries, &admitted_paths);
                notes.push(
                    "The workspace index is still opening, so files were scanned directly."
                        .to_owned(),
                );
                return Ok(Self {
                    root,
                    index,
                    snapshot_entries,
                    mode: CorpusMode::ColdFallback(fallback),
                    unindexed_omitted: None,
                    notes,
                });
            }
            Err(error) => return Err(index_error(error)),
        };

        let scan_limit = unknown.len().min(MAX_UNKNOWN_DIRECT_SCAN);
        let direct_refs: Vec<&str> = unknown[..scan_limit].iter().map(String::as_str).collect();
        let supplemental = scan_live_files(&root, &snapshot_entries, &direct_refs);
        let mut unindexed_omitted = None;
        if unknown.len() > MAX_UNKNOWN_DIRECT_SCAN {
            let omitted = unknown.len() - MAX_UNKNOWN_DIRECT_SCAN;
            index.request_refresh();
            notes.push(format!(
                "{omitted} unindexed file(s) exceeded the direct scan limit and were omitted; an index refresh has been requested."
            ));
            unindexed_omitted = Some((MAX_UNKNOWN_DIRECT_SCAN, omitted));
        }

        Ok(Self {
            root,
            index,
            snapshot_entries,
            mode: CorpusMode::Live { supplemental },
            unindexed_omitted,
            notes,
        })
    }
}

impl CandidateCorpus for LiveWorkspaceCorpus<'_> {
    fn all_paths(&self) -> Vec<String> {
        self.snapshot_entries
            .iter()
            .filter(|(path, entry)| is_admitted_text(path, entry))
            .map(|(path, _)| path.clone())
            .collect()
    }

    fn file_source_snapshot(&self, path: &str) -> Option<(Option<String>, Option<String>)> {
        let entry = self.snapshot_entries.get(path)?;
        if entry.kind != EntryKind::Text {
            return None;
        }
        let hash = is_sha256_hex(&entry.digest).then(|| entry.digest.clone());
        let content = match &self.mode {
            CorpusMode::ColdFallback(files) => files.get(path).map(|file| file.content.clone()),
            CorpusMode::Live { supplemental } => supplemental
                .get(path)
                .map(|file| file.content.clone())
                .or_else(|| match read_live_matching(&self.root, path, entry) {
                    Some(FileContent::Text(text)) => Some(text),
                    _ => None,
                }),
        };
        Some((hash, content))
    }

    fn definitions(
        &self,
        symbol: &str,
        limit: usize,
    ) -> Result<(Vec<CorpusDefinition>, bool), WorkspaceError> {
        if symbol.trim().is_empty() || limit == 0 {
            return Ok((Vec::new(), false));
        }
        match &self.mode {
            CorpusMode::ColdFallback(files) => Ok(definitions_in_memory(files, symbol, limit)),
            CorpusMode::Live { supplemental } => self.live_definitions(supplemental, symbol, limit),
        }
    }

    fn mention_files(
        &self,
        query: &str,
        rarity_limit: usize,
    ) -> Result<CorpusMentionProbe, WorkspaceError> {
        if query.trim().is_empty() {
            return Ok(CorpusMentionProbe::default());
        }
        match &self.mode {
            CorpusMode::ColdFallback(files) => {
                let (files, truncated) = mention_files_in_memory(files, query, rarity_limit);
                Ok(CorpusMentionProbe {
                    files,
                    truncated,
                    extra_notes: Vec::new(),
                })
            }
            CorpusMode::Live { supplemental } => {
                self.live_mention_files(supplemental, query, rarity_limit)
            }
        }
    }

    fn read_file(&self, path: &str) -> Result<Option<CorpusFile>, WorkspaceError> {
        match &self.mode {
            CorpusMode::ColdFallback(files) => Ok(files.get(path).map(|f| f.to_corpus_file(path))),
            CorpusMode::Live { supplemental } => self.read_live_corpus_file(supplemental, path),
        }
    }

    fn corpus_notes(&self) -> Vec<String> {
        self.notes.clone()
    }

    fn unindexed_omitted(&self) -> Option<(usize, usize)> {
        self.unindexed_omitted
    }
}

impl LiveWorkspaceCorpus<'_> {
    fn live_definitions(
        &self,
        supplemental: &BTreeMap<String, InMemoryFile>,
        symbol: &str,
        limit: usize,
    ) -> Result<(Vec<CorpusDefinition>, bool), WorkspaceError> {
        let can_query_index = symbol.len() <= 1024 && !symbol.contains('\0');
        let (mut combined, index_truncated) = if can_query_index {
            let (rows, truncated) = self
                .index
                .symbol_definitions(symbol, limit)
                .map_err(index_error)?;
            let filtered = rows
                .into_iter()
                .filter(|row| {
                    !supplemental.contains_key(&row.file.path)
                        && self
                            .snapshot_entries
                            .get(&row.file.path)
                            .is_some_and(|entry| is_admitted_text(&row.file.path, entry))
                })
                .map(|row| CorpusDefinition {
                    path: row.file.path,
                    symbol_name: row.symbol.name,
                    kind: row.symbol.kind,
                    line: row.symbol.start_line,
                })
                .collect();
            (filtered, truncated)
        } else {
            (Vec::new(), false)
        };

        let (supp_defs, supp_truncated) = definitions_in_memory(supplemental, symbol, limit);
        combined.extend(supp_defs);
        combined.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.kind.cmp(&b.kind))
                .then_with(|| a.symbol_name.cmp(&b.symbol_name))
        });
        combined.dedup();
        let truncated = index_truncated || supp_truncated || combined.len() > limit;
        combined.truncate(limit);
        Ok((combined, truncated))
    }

    fn live_mention_files(
        &self,
        supplemental: &BTreeMap<String, InMemoryFile>,
        query: &str,
        rarity_limit: usize,
    ) -> Result<CorpusMentionProbe, WorkspaceError> {
        // `index.fts_paths(..., 0)` intentionally skips querying, so probe at least
        // one path to detect whether any live match exists when `rarity_limit == 0`.
        let probe_limit = rarity_limit.max(1);
        let can_fts = query.len() <= 1024
            && !query.contains('\0')
            && query.chars().any(char::is_alphanumeric);
        let (fts_paths, fts_truncated) = if can_fts {
            self.index
                .fts_paths(query, probe_limit)
                .map_err(index_error)?
        } else {
            (Vec::new(), false)
        };

        let mut seen = BTreeSet::new();
        let mut files = Vec::new();
        for path in fts_paths {
            if supplemental.contains_key(&path) {
                continue;
            }
            let admitted = self
                .snapshot_entries
                .get(&path)
                .is_some_and(|entry| is_admitted_text(&path, entry));
            if admitted && seen.insert(path.clone()) {
                files.push(path);
            }
        }

        let (supp_files, supp_truncated) =
            mention_files_in_memory(supplemental, query, rarity_limit);
        for path in supp_files {
            if seen.insert(path.clone()) {
                files.push(path);
            }
        }

        let truncated = fts_truncated || supp_truncated || files.len() > rarity_limit;
        files.truncate(rarity_limit);
        Ok(CorpusMentionProbe {
            files,
            truncated,
            extra_notes: Vec::new(),
        })
    }

    fn read_live_corpus_file(
        &self,
        supplemental: &BTreeMap<String, InMemoryFile>,
        path: &str,
    ) -> Result<Option<CorpusFile>, WorkspaceError> {
        if let Some(file) = supplemental.get(path) {
            return Ok(Some(file.to_corpus_file(path)));
        }
        let Some(entry) = self.snapshot_entries.get(path) else {
            return Ok(None);
        };
        if !is_admitted_text(path, entry) {
            return Ok(None);
        }
        let Some(FileContent::Text(content)) = read_live_matching(&self.root, path, entry) else {
            return Ok(None);
        };
        let content_hash = is_sha256_hex(&entry.digest).then(|| entry.digest.clone());
        let (imports, junk) = match self.index.file(path) {
            Ok(query) => match query.rows.into_iter().next() {
                Some(indexed) if indexed.content_hash == entry.digest => {
                    (indexed.imports, indexed.junk)
                }
                _ => (extract_imports(path, &content), false),
            },
            Err(_) => (extract_imports(path, &content), false),
        };
        Ok(Some(CorpusFile {
            path: path.to_owned(),
            content,
            content_hash,
            imports,
            junk,
        }))
    }
}

fn admitted_text_paths(entries: &BTreeMap<String, ManifestEntry>) -> Vec<&str> {
    entries
        .iter()
        .filter(|(path, entry)| is_admitted_text(path, entry))
        .map(|(path, _)| path.as_str())
        .collect()
}

fn is_admitted_text(path: &str, entry: &ManifestEntry) -> bool {
    entry.kind == EntryKind::Text
        && !crate::indexer::is_junk(path)
        && crate::paths::is_safe_relative(path)
        && !crate::paths::is_owner_path(Path::new(path))
}

fn scan_live_files(
    root: &Path,
    entries: &BTreeMap<String, ManifestEntry>,
    paths: &[&str],
) -> BTreeMap<String, InMemoryFile> {
    let mut out = BTreeMap::new();
    for &path in paths {
        let Some(entry) = entries.get(path) else {
            continue;
        };
        let Some(FileContent::Text(content)) = read_live_matching(root, path, entry) else {
            continue;
        };
        let content_hash = is_sha256_hex(&entry.digest).then(|| entry.digest.clone());
        let (symbols, imports) = extract_symbols_and_imports(path, &content);
        out.insert(
            path.to_owned(),
            InMemoryFile {
                content,
                content_hash,
                symbols,
                imports,
                junk: crate::indexer::is_junk(path),
            },
        );
    }
    out
}

fn extract_symbols_and_imports(
    path: &str,
    content: &str,
) -> (Vec<(String, String, u32)>, Vec<String>) {
    let Some(lang) = symbol_language(path) else {
        return (Vec::new(), Vec::new());
    };
    let Ok(extracted) = crate::indexer::extract(lang, content) else {
        return (Vec::new(), Vec::new());
    };
    let symbols = extracted
        .symbols
        .into_iter()
        .map(|sym| (sym.name, sym.kind.to_owned(), sym.start_line))
        .collect();
    (symbols, extracted.imports)
}

fn extract_imports(path: &str, content: &str) -> Vec<String> {
    let Some(lang) = symbol_language(path) else {
        return Vec::new();
    };
    crate::indexer::extract(lang, content)
        .map(|extracted| extracted.imports)
        .unwrap_or_default()
}

fn definitions_in_memory(
    files: &BTreeMap<String, InMemoryFile>,
    symbol: &str,
    limit: usize,
) -> (Vec<CorpusDefinition>, bool) {
    let qualified = symbol.contains("::");
    let suffix = (!qualified).then(|| format!("::{symbol}"));
    let mut defs = Vec::new();
    for (path, file) in files {
        for (name, kind, line) in &file.symbols {
            let matched = if qualified {
                name == symbol
            } else {
                name == symbol || suffix.as_deref().is_some_and(|sfx| name.ends_with(sfx))
            };
            if matched {
                defs.push(CorpusDefinition {
                    path: path.clone(),
                    symbol_name: name.clone(),
                    kind: kind.clone(),
                    line: *line,
                });
            }
        }
    }
    defs.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.symbol_name.cmp(&b.symbol_name))
    });
    let truncated = defs.len() > limit;
    defs.truncate(limit);
    (defs, truncated)
}

fn mention_files_in_memory(
    files: &BTreeMap<String, InMemoryFile>,
    query: &str,
    limit: usize,
) -> (Vec<String>, bool) {
    let mut matches = Vec::new();
    for (path, file) in files {
        if !file.junk && file.content.contains(query) {
            matches.push(path.clone());
            if matches.len() > limit {
                break;
            }
        }
    }
    let truncated = matches.len() > limit;
    matches.truncate(limit);
    (matches, truncated)
}

fn index_error(error: IndexError) -> WorkspaceError {
    WorkspaceError::new(
        ErrorKind::IndexUnavailable,
        format!("The workspace index is currently unavailable: {error}"),
    )
}
