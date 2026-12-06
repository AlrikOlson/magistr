use std::collections::BTreeSet;
use std::path::Path;

use super::{CandidateKind, CandidateLocation};
use crate::query::identifier_match_positions;

const JS_TS_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs"];

const GENERIC_STEMS: &[&str] = &["mod", "lib", "main", "index", "__init__"];

/// Classify a workspace-relative path as source, test, or documentation.
pub(crate) fn classify_path(path: &str) -> CandidateKind {
    if crate::paths::is_test_path(path) {
        CandidateKind::Test
    } else if crate::paths::is_doc_path(path) {
        CandidateKind::Doc
    } else {
        CandidateKind::Source
    }
}

/// Find sorted, deduplicated live test paths paired with a source file.
pub(crate) fn sibling_tests(
    source_path: &str,
    source_content: Option<&str>,
    all_paths: &[String],
) -> Vec<String> {
    if classify_path(source_path) != CandidateKind::Source {
        return Vec::new();
    }
    let live: BTreeSet<&str> = all_paths.iter().map(String::as_str).collect();
    let (dir, filename) = match source_path.rsplit_once('/') {
        Some((dir, file)) => (Some(dir), file),
        None => (None, source_path),
    };
    let mut found = BTreeSet::new();
    if let Some((stem, ext)) = filename.rsplit_once('.')
        && !stem.is_empty()
        && !ext.is_empty()
    {
        collect_companion_paths(source_path, dir, stem, ext, &live, &mut found);
        collect_src_tests_mirror(source_path, stem, &live, &mut found);
    }
    if source_path.ends_with(".rs")
        && let Some(content) = source_content
    {
        collect_rust_path_attr_tests(source_path, dir, content, &live, &mut found);
    }
    found.into_iter().collect()
}

fn collect_companion_paths(
    source_path: &str,
    dir: Option<&str>,
    stem: &str,
    ext: &str,
    live: &BTreeSet<&str>,
    found: &mut BTreeSet<String>,
) {
    let companions = companion_names(stem, ext);
    let mut record = |candidate: String| {
        if candidate != source_path
            && live.contains(candidate.as_str())
            && classify_path(&candidate) == CandidateKind::Test
        {
            found.insert(candidate);
        }
    };
    for name in &companions {
        let candidate = match dir {
            Some(base) => format!("{base}/{name}"),
            None => name.clone(),
        };
        record(candidate);
    }
    let exact_name = format!("{stem}.{ext}");
    for subdir in ["tests", "test", "__tests__", "spec", "specs"] {
        let child_dir = match dir {
            Some(base) => format!("{base}/{subdir}"),
            None => subdir.to_owned(),
        };
        record(format!("{child_dir}/{exact_name}"));
        for name in &companions {
            record(format!("{child_dir}/{name}"));
        }
    }
}

fn companion_names(stem: &str, ext: &str) -> Vec<String> {
    let mut names = vec![
        format!("{stem}.tests.{ext}"),
        format!("{stem}_tests.{ext}"),
        format!("{stem}_test.{ext}"),
        format!("{stem}.test.{ext}"),
        format!("{stem}.spec.{ext}"),
        format!("{stem}_spec.{ext}"),
        format!("test_{stem}.{ext}"),
        format!("{stem}Test.{ext}"),
        format!("{stem}Tests.{ext}"),
        format!("{stem}Spec.{ext}"),
    ];
    let lower_ext = ext.to_ascii_lowercase();
    if JS_TS_EXTENSIONS.contains(&lower_ext.as_str()) {
        for candidate_ext in [ext, "ts", "tsx", "js", "jsx"] {
            names.push(format!("{stem}.test.{candidate_ext}"));
            names.push(format!("{stem}.tests.{candidate_ext}"));
            names.push(format!("{stem}.spec.{candidate_ext}"));
        }
    }
    names
}

fn collect_src_tests_mirror(
    source_path: &str,
    stem: &str,
    live: &BTreeSet<&str>,
    found: &mut BTreeSet<String>,
) {
    if GENERIC_STEMS.contains(&stem) {
        return;
    }
    let bytes = source_path.as_bytes();
    for (idx, _) in source_path.match_indices("src/") {
        if idx > 0 && bytes[idx - 1] != b'/' {
            continue;
        }
        let prefix = &source_path[..idx];
        let rel = &source_path[idx + 4..];
        let rel_stem = rel.rsplit_once('.').map_or(rel, |(s, _)| s);
        let rel_test_prefix = rel_stem
            .rsplit_once('/')
            .map(|(dir_part, _)| format!("{dir_part}/test_{stem}"))
            .unwrap_or_else(|| format!("test_{stem}"));
        let tests_prefix = format!("{prefix}tests/");
        for &candidate in live.range(tests_prefix.as_str()..) {
            if !candidate.starts_with(&tests_prefix) {
                break;
            }
            if candidate == source_path || classify_path(candidate) != CandidateKind::Test {
                continue;
            }
            let cand_rel = &candidate[tests_prefix.len()..];
            let cand_rel_stem = cand_rel.rsplit_once('.').map_or(cand_rel, |(s, _)| s);
            let cand_file = cand_rel.rsplit_once('/').map_or(cand_rel, |(_, f)| f);
            let cand_file_stem = cand_file.rsplit_once('.').map_or(cand_file, |(s, _)| s);
            if matches_mirror_stem(cand_rel_stem, rel_stem)
                || cand_rel_stem == rel_test_prefix
                || matches_mirror_stem(cand_file_stem, stem)
                || cand_file_stem == format!("test_{stem}")
            {
                found.insert(candidate.to_owned());
            }
        }
    }
}

fn matches_mirror_stem(candidate_stem: &str, target_stem: &str) -> bool {
    if candidate_stem == target_stem {
        return true;
    }
    let Some(rest) = candidate_stem.strip_prefix(target_stem) else {
        return false;
    };
    matches!(
        rest,
        "_test"
            | "_tests"
            | ".test"
            | ".tests"
            | "_spec"
            | ".spec"
            | ".specs"
            | "Test"
            | "Tests"
            | "Spec"
    )
}

fn collect_rust_path_attr_tests(
    source_path: &str,
    dir: Option<&str>,
    content: &str,
    live: &BTreeSet<&str>,
    found: &mut BTreeSet<String>,
) {
    for line in content.lines() {
        for rel in parse_rust_path_attrs(line) {
            let Some(resolved) = normalize_relative_path(dir, &rel) else {
                continue;
            };
            if resolved == source_path || !live.contains(resolved.as_str()) {
                continue;
            }
            if classify_path(&resolved) == CandidateKind::Test
                || resolved.ends_with("_tests.rs")
                || resolved.ends_with(".tests.rs")
                || resolved.ends_with("_test.rs")
                || resolved.starts_with("tests/")
                || resolved.contains("/tests/")
            {
                found.insert(resolved);
            }
        }
    }
}

fn parse_rust_path_attrs(line: &str) -> Vec<String> {
    let mut results = Vec::new();
    let mut rest = line.trim_start();
    if rest.starts_with("//") {
        return results;
    }
    while let Some(after_open) = rest.strip_prefix("#[") {
        let Some(close_idx) = find_attr_close(after_open) else {
            break;
        };
        let attr = &after_open[..close_idx];
        extract_path_value_from_attr(attr, &mut results);
        rest = after_open[close_idx + 1..].trim_start();
    }
    results
}

fn find_attr_close(text: &str) -> Option<usize> {
    let mut in_string = false;
    let mut escaped = false;
    for (idx, ch) in text.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
        } else if ch == ']' {
            return Some(idx);
        }
    }
    None
}

fn extract_path_value_from_attr(attr: &str, results: &mut Vec<String>) {
    let mut in_string = false;
    let mut escaped = false;
    let mut idx = 0;
    while idx < attr.len() {
        let ch = match attr[idx..].chars().next() {
            Some(c) => c,
            None => break,
        };
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            idx += ch.len_utf8();
            continue;
        }
        if ch == '"' {
            in_string = true;
            idx += 1;
            continue;
        }
        if attr[idx..].starts_with("path")
            && (idx == 0
                || attr[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(|prev| prev.is_whitespace() || matches!(prev, ',' | '(')))
        {
            let after_path = attr[idx + 4..].trim_start();
            if let Some(after_eq) = after_path.strip_prefix('=')
                && let Some(quoted) = after_eq.trim_start().strip_prefix('"')
                && let Some(value) = read_quoted_literal(quoted)
            {
                results.push(value);
            }
        }
        idx += ch.len_utf8();
    }
}

fn read_quoted_literal(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut escaped = false;
    for ch in text.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn normalize_relative_path(base_dir: Option<&str>, rel: &str) -> Option<String> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\0') {
        return None;
    }
    let mut parts: Vec<&str> = base_dir
        .map(|dir| dir.split('/').filter(|seg| !seg.is_empty()).collect())
        .unwrap_or_default();
    for segment in rel.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Stem used to link module imports back to `source_path`.
pub(crate) fn effective_source_stem(source_path: &str) -> Option<&str> {
    let path = Path::new(source_path);
    let stem = path.file_stem()?.to_str()?;
    if matches!(stem, "mod" | "index" | "__init__")
        && let Some(parent) = path
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
        && !matches!(parent, "" | "src" | "lib")
    {
        return Some(parent);
    }
    Some(stem)
}

/// Find identifier-bounded, case-sensitive mentions of `query` in `content`.
pub(crate) fn find_identifier_mentions(
    content: &str,
    query: &str,
    max_mentions: usize,
    max_locations: usize,
) -> (Vec<CandidateLocation>, usize, bool, bool) {
    if query.is_empty() {
        return (Vec::new(), 0, false, false);
    }
    let mut locations = Vec::new();
    let mut mention_count = 0usize;
    let mut mentions_capped = false;
    let mut locations_capped = false;

    for (line_idx, line) in content.split('\n').enumerate() {
        let trimmed_line = line.trim_end();
        for offset in identifier_match_positions(line, query) {
            if mention_count >= max_mentions {
                mentions_capped = true;
                return (locations, mention_count, mentions_capped, locations_capped);
            }
            mention_count += 1;
            if locations.len() < max_locations {
                let column =
                    u32::try_from(line[..offset].encode_utf16().count() + 1).unwrap_or(u32::MAX);
                locations.push(CandidateLocation {
                    line: Some(line_idx as u64 + 1),
                    column: Some(column),
                    excerpt: Some(trimmed_line.to_owned()),
                });
            } else {
                locations_capped = true;
            }
        }
    }

    (locations, mention_count, mentions_capped, locations_capped)
}
