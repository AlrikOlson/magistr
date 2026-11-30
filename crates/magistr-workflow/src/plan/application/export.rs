//! File delivery for the native plan renderer.
use super::{ensure_file_export_allowed, write_plan_file};
use std::{
    io,
    path::{Path, PathBuf},
};

/// Resolve a workspace once at server startup: declared project root, git root,
/// then the starting directory. Export never resolves the process cwd again.
pub fn resolve_workspace_root(start: &Path) -> io::Result<PathBuf> {
    let start = start.canonicalize()?;
    let root = crate::infra::project_id::find_project_file(&start)
        .filter(|_| crate::infra::project_id::declared_identity_in(&start).is_some())
        .and_then(|file| file.parent()?.parent().map(Path::to_path_buf))
        .or_else(|| crate::infra::repo_sync::discover_repo_root(&start))
        .unwrap_or(start);
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "workspace must be a directory",
        ));
    }
    Ok(root)
}

impl super::PlanUseCases {
    /// Render and optionally deliver an export under the native owner lock,
    /// so an older rendering cannot replace a newer exported snapshot.
    pub fn export(
        &self,
        request: super::ExportRequest,
    ) -> Result<super::ExportOutcome, super::PlanError> {
        use super::{ExportOutcome, ExportTarget, PlanError};
        if request.target == ExportTarget::File {
            ensure_file_export_allowed(
                self.workspace_root
                    .as_deref()
                    .ok_or(PlanError::WorkspaceUnavailable)?,
            )?;
        }
        let engine = self.lock()?;
        let body = engine.export(request.format.as_str());
        if request.target == ExportTarget::Inline {
            return Ok(ExportOutcome::Inline {
                format: request.format,
                plan: body,
            });
        }
        let root = self
            .workspace_root
            .as_ref()
            .expect("file export workspace checked before rendering");
        let path = write_plan_file(root, request.format, &body)?;
        Ok(ExportOutcome::File {
            format: request.format,
            path,
            bytes: body.len(),
            written: true,
        })
    }
}
