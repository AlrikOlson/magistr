use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    contracts::{ErrorKind, WorkspaceError},
    file_content::FileContent,
    query::SourceObservation,
    read_record::{RecordedRead, normalize_path},
    snapshot::{SourceSnapshot, WorkspaceIdentity},
};

const TURN_CURSOR_FILE: &str = "turn-cursor.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TurnCursor {
    pub(crate) snapshot: SourceSnapshot,
    pub(crate) journal_seq: u64,
}

pub(crate) fn turn_cursor_path(state_dir: &Path) -> PathBuf {
    state_dir.join(TURN_CURSOR_FILE)
}

pub(crate) fn turn_cursor_missing(state_dir: &Path) -> bool {
    matches!(
        std::fs::symlink_metadata(turn_cursor_path(state_dir)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

pub(crate) fn read_turn_cursor(
    state_dir: &Path,
    identity: &WorkspaceIdentity,
) -> Option<TurnCursor> {
    let path = turn_cursor_path(state_dir);
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let cursor: TurnCursor = serde_json::from_slice(&bytes).ok()?;
    if !cursor.snapshot.identity.same_workspace(identity) {
        return None;
    }
    Some(cursor)
}

pub(crate) fn write_turn_cursor(
    state_dir: &Path,
    snapshot: &SourceSnapshot,
    journal_seq: u64,
) -> Result<(), WorkspaceError> {
    let path = turn_cursor_path(state_dir);
    let cursor = TurnCursor {
        snapshot: snapshot.clone(),
        journal_seq,
    };
    let mut temp = tempfile::NamedTempFile::new_in(state_dir).map_err(|error| {
        WorkspaceError::new(
            ErrorKind::EngineUnavailable,
            format!("cannot create temporary turn cursor: {error}"),
        )
    })?;
    serde_json::to_writer(&mut temp, &cursor).map_err(|error| {
        WorkspaceError::new(
            ErrorKind::EngineUnavailable,
            format!("cannot serialize turn cursor: {error}"),
        )
    })?;
    temp.as_file().sync_all().map_err(|error| {
        WorkspaceError::new(
            ErrorKind::EngineUnavailable,
            format!("cannot sync turn cursor: {error}"),
        )
    })?;
    temp.persist(&path).map_err(|error| {
        WorkspaceError::new(
            ErrorKind::EngineUnavailable,
            format!(
                "cannot persist turn cursor {}: {}",
                path.display(),
                error.error
            ),
        )
    })?;
    Ok(())
}

pub(crate) fn build_external_read(
    observation: SourceObservation,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Option<RecordedRead> {
    let FileContent::Text(text) = &observation.content else {
        return None;
    };
    let total_lines = text.lines().count().max(1);
    let start = start_line.unwrap_or(1).max(1).min(total_lines);
    let end = end_line.unwrap_or(total_lines).max(start).min(total_lines);
    Some(RecordedRead {
        file: normalize_path(&observation.path),
        start_line: start,
        end_line: end,
        content_hash: observation.content_hash,
    })
}
