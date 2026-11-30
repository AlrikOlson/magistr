//! Atomically replace a plan projection under current project policy.
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use super::{ExportFormat, PlanError, ensure_file_export_allowed};
pub fn write_plan_file(
    root: &Path,
    format: ExportFormat,
    body: &str,
) -> Result<PathBuf, PlanError> {
    ensure_file_export_allowed(root)?;
    let destination = root.join(match format {
        ExportFormat::Markdown => "PLAN.md",
        ExportFormat::Json => "PLAN.json",
    });
    let temporary = prepare_projection(root, &destination, body)
        .map_err(|error| PlanError::ExportFailed(format!("{}: {error}", destination.display())))?;
    ensure_file_export_allowed(root)?;
    temporary
        .persist(&destination)
        .map_err(|error| PlanError::ExportFailed(format!("{}: {error}", destination.display())))?;
    Ok(destination)
}

fn prepare_projection(
    root: &Path,
    destination: &Path,
    body: &str,
) -> io::Result<tempfile::NamedTempFile> {
    let permissions = match fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.file_type().is_file() => Some(metadata.permissions()),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "refusing symlink or non-file export target: {}",
                    destination.display()
                ),
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut temporary = tempfile::Builder::new()
        .prefix(".plan-export-")
        .tempfile_in(root)?;
    temporary.write_all(body.as_bytes())?;
    if let Some(permissions) = permissions {
        temporary.as_file().set_permissions(permissions)?;
    }
    temporary.as_file().sync_all()?;
    Ok(temporary)
}
