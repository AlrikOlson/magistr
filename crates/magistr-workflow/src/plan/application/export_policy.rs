//! Read the export setting shared by this project's working copies.
use std::{fs, io, path::Path};

use super::PlanError;
use crate::infra::{PROJECT_DIR, PROJECT_FILE, ProjectLocation};

pub fn ensure_file_export_allowed(root: &Path) -> Result<(), PlanError> {
    // YAML projects can keep the source and its projection inside .magistr.
    let project = if root.file_name().is_some_and(|name| name == PROJECT_DIR) {
        root.parent().unwrap_or(root)
    } else {
        root
    };
    let location = ProjectLocation::resolve(project)
        .map_err(|error| PlanError::ExportDisabled(error.to_string()))?;
    let path = location.authority_root.join(PROJECT_DIR).join(PROJECT_FILE);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(PlanError::ExportDisabled(format!(
                "{}: {error}",
                path.display()
            )));
        }
    };
    #[derive(serde::Deserialize)]
    struct Policy {
        #[serde(default = "default_enabled")]
        plan_exports: bool,
    }
    fn default_enabled() -> bool {
        true
    }
    let policy: Policy = serde_json::from_str(&raw).map_err(|error| {
        PlanError::ExportDisabled(format!("Cannot read {}: {error}", path.display()))
    })?;
    if !policy.plan_exports {
        return Err(PlanError::ExportDisabled(format!(
            "Plan file exports are disabled by plan_exports: false in {}. Use plan_status to search or page through tasks.",
            path.display()
        )));
    }
    Ok(())
}
