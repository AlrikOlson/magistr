//! File exports use the native plan writer's live project policy.
use std::path::Path;

use crate::error::{MagistrError, Result};

pub fn ensure_file_export_allowed(project_root: &Path) -> Result<()> {
    magistr_engine::native::ensure_file_export_allowed(project_root)
        .map_err(|error| MagistrError::Permission(error.to_string()))
}

#[cfg(test)]
#[path = "ensure_file_export_allowed.tests.rs"]
mod tests;
