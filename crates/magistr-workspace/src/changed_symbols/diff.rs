use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use super::extract::{ExtractedSymbol, extract_symbols, symbol_language};
use super::{
    ChangedFileSymbols, ChangedSymbolsReport, FileLevelReason, FileSymbolDetail, SymbolChange,
    SymbolChangeKind,
};
use crate::file_content::FileContent;
use crate::snapshot::{EntryKind, ManifestEntry, SnapshotBlobStore, SourceSnapshot};

type SymbolKey<'a> = (&'a str, &'a str, Option<&'a str>);

enum SideContent {
    Absent,
    Text(String),
    NonText,
    MissingContent,
}

/// Compare extracted symbols between two optional source texts of `lang`.
pub(crate) fn diff_file_symbols(
    lang: &str,
    before_src: Option<&str>,
    after_src: Option<&str>,
) -> Result<FileSymbolDetail, FileLevelReason> {
    let before_syms = match before_src {
        Some(src) => extract_symbols(lang, src).ok_or(FileLevelReason::ParseFailed)?,
        None => Vec::new(),
    };
    let after_syms = match after_src {
        Some(src) => extract_symbols(lang, src).ok_or(FileLevelReason::ParseFailed)?,
        None => Vec::new(),
    };

    let mut groups: BTreeMap<SymbolKey<'_>, (Vec<&ExtractedSymbol>, Vec<&ExtractedSymbol>)> =
        BTreeMap::new();
    for sym in &before_syms {
        groups.entry(symbol_key(sym)).or_default().0.push(sym);
    }
    for sym in &after_syms {
        groups.entry(symbol_key(sym)).or_default().1.push(sym);
    }

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut changed = Vec::new();
    for (before_group, after_group) in groups.into_values() {
        diff_symbol_group(
            &before_group,
            &after_group,
            &mut added,
            &mut removed,
            &mut changed,
        );
    }

    sort_changes(&mut added);
    sort_changes(&mut removed);
    sort_changes(&mut changed);

    Ok(FileSymbolDetail::Symbols {
        language: lang.to_owned(),
        added,
        removed,
        changed,
    })
}

/// Diff two snapshots using `lookup_blob` and a safe live-disk fallback under `root`.
pub(crate) fn diff_snapshots(
    root: &Path,
    before: &SourceSnapshot,
    after: &SourceSnapshot,
    lookup_blob: &mut impl FnMut(&str) -> Option<FileContent>,
) -> ChangedSymbolsReport {
    let files = before
        .manifest
        .changes_to(&after.manifest)
        .into_iter()
        .map(|change| {
            let before_entry = before.manifest.entries.get(&change.path);
            let after_entry = after.manifest.entries.get(&change.path);
            let detail = diff_one_file(root, &change.path, before_entry, after_entry, lookup_blob);
            ChangedFileSymbols {
                path: change.path,
                kind: change.kind,
                before_hash: entry_hash(before_entry),
                after_hash: entry_hash(after_entry),
                detail,
            }
        })
        .collect();
    ChangedSymbolsReport {
        before_revision: before.revision(),
        after_revision: after.revision(),
        files,
    }
}

/// Read live file content from `root/rel_path` when it exists, is a regular
/// file within `SnapshotBlobStore::MAX_FILE_BYTES`, and matches `entry.digest`.
pub(crate) fn read_live_matching(
    root: &Path,
    rel_path: &str,
    entry: &ManifestEntry,
) -> Option<FileContent> {
    if entry.kind != EntryKind::Text
        || !is_sha256_hex(&entry.digest)
        || entry.size > SnapshotBlobStore::MAX_FILE_BYTES as u64
    {
        return None;
    }
    if !crate::paths::is_safe_relative(rel_path) {
        return None;
    }
    let absolute = root.join(rel_path);
    let meta = std::fs::symlink_metadata(&absolute).ok()?;
    if !meta.file_type().is_file()
        || meta.len() != entry.size
        || meta.len() > SnapshotBlobStore::MAX_FILE_BYTES as u64
    {
        return None;
    }
    let file = crate::source_open::open_source(root, &absolute).ok()?;
    if !file
        .metadata()
        .is_ok_and(|opened| opened.file_type().is_file() && opened.len() == entry.size)
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take((SnapshotBlobStore::MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > SnapshotBlobStore::MAX_FILE_BYTES {
        return None;
    }
    let content = FileContent::decode(bytes);
    (content.content_hash() == entry.digest).then_some(content)
}

pub(crate) fn is_sha256_hex(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn is_non_text_entry(entry: &ManifestEntry) -> bool {
    matches!(entry.kind, EntryKind::Binary | EntryKind::Symlink)
}

fn diff_one_file(
    root: &Path,
    path: &str,
    before_entry: Option<&ManifestEntry>,
    after_entry: Option<&ManifestEntry>,
    lookup_blob: &mut impl FnMut(&str) -> Option<FileContent>,
) -> FileSymbolDetail {
    if before_entry.is_some_and(is_non_text_entry) || after_entry.is_some_and(is_non_text_entry) {
        return file_level(
            FileLevelReason::NonText,
            format!("`{path}` is not a UTF-8 text file; reporting change at file level"),
        );
    }
    let Some(lang) = symbol_language(path) else {
        return file_level(
            FileLevelReason::UnsupportedLanguage,
            format!(
                "no symbol extractor is available for `{path}`; reporting change at file level"
            ),
        );
    };
    let before_side = resolve_side(root, path, before_entry, lookup_blob);
    let after_side = resolve_side(root, path, after_entry, lookup_blob);
    match (before_side, after_side) {
        (SideContent::NonText, _) | (_, SideContent::NonText) => file_level(
            FileLevelReason::NonText,
            format!("`{path}` is not a UTF-8 text file; reporting change at file level"),
        ),
        (SideContent::MissingContent, _) => file_level(
            FileLevelReason::MissingEarlierContent,
            missing_content_message(MissingSide::Earlier, before_entry),
        ),
        (_, SideContent::MissingContent) => file_level(
            FileLevelReason::MissingLaterContent,
            missing_content_message(MissingSide::Later, after_entry),
        ),
        (before_side, after_side) => {
            let before_src = match &before_side {
                SideContent::Text(text) => Some(text.as_str()),
                _ => None,
            };
            let after_src = match &after_side {
                SideContent::Text(text) => Some(text.as_str()),
                _ => None,
            };
            diff_file_symbols(lang, before_src, after_src).unwrap_or_else(|reason| {
                file_level(
                    reason,
                    format!("could not parse `{path}` as {lang}; reporting change at file level"),
                )
            })
        }
    }
}

fn resolve_side(
    root: &Path,
    path: &str,
    entry: Option<&ManifestEntry>,
    lookup_blob: &mut impl FnMut(&str) -> Option<FileContent>,
) -> SideContent {
    let Some(entry) = entry else {
        return SideContent::Absent;
    };
    if entry.kind == EntryKind::Missing {
        return SideContent::Absent;
    }
    if entry.kind != EntryKind::Text {
        return SideContent::NonText;
    }
    let content = if is_sha256_hex(&entry.digest) {
        lookup_blob(&entry.digest).or_else(|| read_live_matching(root, path, entry))
    } else {
        None
    };
    match content {
        Some(FileContent::Text(text)) => SideContent::Text(text),
        Some(FileContent::Binary(_)) => SideContent::NonText,
        None => SideContent::MissingContent,
    }
}

fn symbol_key(sym: &ExtractedSymbol) -> SymbolKey<'_> {
    (sym.name.as_str(), sym.kind.as_str(), sym.detail.as_deref())
}

fn diff_symbol_group(
    before: &[&ExtractedSymbol],
    after: &[&ExtractedSymbol],
    added: &mut Vec<SymbolChange>,
    removed: &mut Vec<SymbolChange>,
    changed: &mut Vec<SymbolChange>,
) {
    let mut used_before = vec![false; before.len()];
    let mut used_after = vec![false; after.len()];

    // Pass 1: exact match — unchanged symbols omitted.
    for (bi, b) in before.iter().enumerate() {
        if let Some(aj) = after
            .iter()
            .zip(&used_after)
            .position(|(a, used)| !*used && b.signature == a.signature && b.body == a.body)
        {
            used_before[bi] = true;
            used_after[aj] = true;
        }
    }

    // Pass 2: same signature -> BodyChanged.
    for (bi, b) in before.iter().enumerate() {
        if used_before[bi] {
            continue;
        }
        if let Some(aj) = after
            .iter()
            .zip(&used_after)
            .position(|(a, used)| !*used && b.signature == a.signature)
        {
            used_before[bi] = true;
            used_after[aj] = true;
            if let Some(entry) = symbol_modified(b, after[aj]) {
                changed.push(entry);
            }
        }
    }

    // Pass 3: same non-empty body -> SignatureChanged.
    for (bi, b) in before.iter().enumerate() {
        if used_before[bi] || b.body.is_none() {
            continue;
        }
        if let Some(aj) = after
            .iter()
            .zip(&used_after)
            .position(|(a, used)| !*used && b.body == a.body)
        {
            used_before[bi] = true;
            used_after[aj] = true;
            if let Some(entry) = symbol_modified(b, after[aj]) {
                changed.push(entry);
            }
        }
    }

    // Pass 4: pair remaining leftovers 1-to-1 in declaration order, then surplus.
    let rem_before: Vec<&ExtractedSymbol> = before
        .iter()
        .enumerate()
        .filter(|(bi, _)| !used_before[*bi])
        .map(|(_, sym)| *sym)
        .collect();
    let rem_after: Vec<&ExtractedSymbol> = after
        .iter()
        .enumerate()
        .filter(|(aj, _)| !used_after[*aj])
        .map(|(_, sym)| *sym)
        .collect();
    let paired = rem_before.len().min(rem_after.len());
    for (b, a) in rem_before[..paired].iter().zip(&rem_after[..paired]) {
        if let Some(entry) = symbol_modified(b, a) {
            changed.push(entry);
        }
    }
    removed.extend(rem_before[paired..].iter().copied().map(symbol_removed));
    added.extend(rem_after[paired..].iter().copied().map(symbol_added));
}

fn sort_changes(items: &mut [SymbolChange]) {
    items.sort_by(|a, b| {
        (
            a.after_lines.or(a.before_lines),
            a.before_lines,
            a.name.as_str(),
            a.kind.as_str(),
            a.detail.as_deref(),
        )
            .cmp(&(
                b.after_lines.or(b.before_lines),
                b.before_lines,
                b.name.as_str(),
                b.kind.as_str(),
                b.detail.as_deref(),
            ))
    });
}

enum MissingSide {
    Earlier,
    Later,
}

fn missing_content_message(side: MissingSide, entry: Option<&ManifestEntry>) -> &'static str {
    let oversized = entry.is_some_and(|e| {
        e.kind == EntryKind::Text && e.size > SnapshotBlobStore::MAX_FILE_BYTES as u64
    });
    match (side, oversized) {
        (MissingSide::Earlier, true) => {
            "earlier file content exceeds the 1 MiB blob size limit and is unavailable; reporting change at file level"
        }
        (MissingSide::Later, true) => {
            "later file content exceeds the 1 MiB blob size limit and is unavailable; reporting change at file level"
        }
        (MissingSide::Earlier, false) => {
            "earlier file content is not available (snapshot was not retained with content and digest is absent from workspace history); reporting change at file level"
        }
        (MissingSide::Later, false) => {
            "later file content is not available (snapshot was not retained with content and digest is absent from workspace history); reporting change at file level"
        }
    }
}

fn symbol_added(sym: &ExtractedSymbol) -> SymbolChange {
    SymbolChange {
        name: sym.name.clone(),
        kind: sym.kind.clone(),
        detail: sym.detail.clone(),
        change: SymbolChangeKind::Added,
        before_lines: None,
        after_lines: Some((sym.start_line, sym.end_line)),
    }
}

fn symbol_removed(sym: &ExtractedSymbol) -> SymbolChange {
    SymbolChange {
        name: sym.name.clone(),
        kind: sym.kind.clone(),
        detail: sym.detail.clone(),
        change: SymbolChangeKind::Removed,
        before_lines: Some((sym.start_line, sym.end_line)),
        after_lines: None,
    }
}

fn symbol_modified(before: &ExtractedSymbol, after: &ExtractedSymbol) -> Option<SymbolChange> {
    let change = match (
        before.signature != after.signature,
        before.body != after.body,
    ) {
        (false, false) => return None,
        (true, false) => SymbolChangeKind::SignatureChanged,
        (false, true) => SymbolChangeKind::BodyChanged,
        (true, true) => SymbolChangeKind::SignatureAndBodyChanged,
    };
    Some(SymbolChange {
        name: after.name.clone(),
        kind: after.kind.clone(),
        detail: after.detail.clone(),
        change,
        before_lines: Some((before.start_line, before.end_line)),
        after_lines: Some((after.start_line, after.end_line)),
    })
}

fn entry_hash(entry: Option<&ManifestEntry>) -> Option<String> {
    entry
        .filter(|e| e.kind != EntryKind::Missing && !e.digest.is_empty())
        .map(|e| e.digest.clone())
}

fn file_level(reason: FileLevelReason, message: impl Into<String>) -> FileSymbolDetail {
    FileSymbolDetail::FileLevel {
        reason,
        message: message.into(),
    }
}

#[cfg(test)]
#[path = "diff.tests.rs"]
mod tests;
