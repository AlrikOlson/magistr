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

#[cfg(test)]
#[path = "paths.tests.rs"]
mod tests;
