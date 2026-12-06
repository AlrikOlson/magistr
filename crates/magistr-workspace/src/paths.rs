//! Magistr workspace paths and source-selection exclusions.
use std::path::{Component, Path};

/// Repository metadata and workspace runtime state are never source inputs.
/// Match components so nested state is excluded without hiding project settings.
pub(crate) fn is_owner_path(path: &Path) -> bool {
    let mut magistr = false;
    for part in path.components() {
        if let Component::Normal(name) = part {
            let name = name.to_string_lossy();
            if name.eq_ignore_ascii_case(".git")
                || (magistr
                    && [
                        "workspace",
                        "workflow-owner.lock",
                        "project-owner.lock",
                        "working-copy.lock",
                    ]
                    .iter()
                    .any(|owned| name.eq_ignore_ascii_case(owned)))
            {
                return true;
            }
            magistr = name.eq_ignore_ascii_case(".magistr");
        } else {
            magistr = false;
        }
    }
    false
}

/// Require a non-empty forward-slash relative path composed solely of normal segments.
/// Rejects backslashes, NUL bytes, empty/`.`/`..` segments, and platform prefixes or roots.
pub(crate) fn is_safe_relative(relative: &str) -> bool {
    if relative.is_empty()
        || relative.contains('\\')
        || relative.contains('\0')
        || relative
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return false;
    }
    let mut components = Path::new(relative).components().peekable();
    components.peek().is_some() && components.all(|c| matches!(c, Component::Normal(_)))
}

const TEST_DIRS: &[&str] = &[
    "test",
    "tests",
    "__tests__",
    "spec",
    "specs",
    "benches",
    "examples",
];

const DOC_EXTENSIONS: &[&str] = &["md", "mdx", "rst", "adoc", "asciidoc", "txt", "org"];

/// Whether `path` points to a test, spec, benchmark, or example file.
pub(crate) fn is_test_path(path: &str) -> bool {
    let mut segments = path.split(['/', '\\']).peekable();
    while let Some(segment) = segments.next() {
        if segments.peek().is_some() {
            if is_test_dir_segment(segment) {
                return true;
            }
            continue;
        }
        if let Some((stem, extension)) = segment.rsplit_once('.')
            && !extension.is_empty()
        {
            return is_test_filename(stem, is_doc_extension(extension));
        }
    }
    false
}

/// Whether `path` has a documentation extension and is not classified as a test path.
pub(crate) fn is_doc_path(path: &str) -> bool {
    if is_test_path(path) {
        return false;
    }
    let filename = path.rsplit(['/', '\\']).next().unwrap_or(path);
    filename
        .rsplit_once('.')
        .is_some_and(|(_, extension)| !extension.is_empty() && is_doc_extension(extension))
}

fn is_test_dir_segment(segment: &str) -> bool {
    TEST_DIRS
        .iter()
        .any(|candidate| segment.eq_ignore_ascii_case(candidate))
}

fn is_doc_extension(extension: &str) -> bool {
    DOC_EXTENSIONS
        .iter()
        .any(|candidate| extension.eq_ignore_ascii_case(candidate))
}

fn is_test_filename(stem: &str, is_doc: bool) -> bool {
    let lower = stem.to_ascii_lowercase();
    if [
        ".test", ".tests", ".spec", ".specs", "_test", "_tests", "_spec",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
    {
        return true;
    }
    if (stem.len() > 4 && (stem.ends_with("Test") || stem.ends_with("Spec")))
        || (stem.len() > 5 && stem.ends_with("Tests"))
    {
        return true;
    }
    !is_doc && lower.starts_with("test_") && lower.len() > 5
}

#[cfg(test)]
#[path = "paths.tests.rs"]
mod tests;
