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

/// Where the last turn's observation stopped: the revision of the observation,
/// kept in the snapshot archive, and the journal position it covers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TurnCursor {
    pub(crate) revision: String,
    pub(crate) journal_seq: u64,
}

/// A turn cursor written before cursors named their observation by revision:
/// it carried the whole observation.
#[derive(Deserialize)]
struct InlineTurnCursor {
    snapshot: SourceSnapshot,
    journal_seq: u64,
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

/// The stored turn cursor, or `None` when it is missing, unreadable or another
/// workspace's: the caller then starts a new baseline. A cursor that still
/// carries its observation inline is upgraded here, once: the observation moves
/// to the snapshot archive and the cursor keeps its revision.
pub(crate) fn read_turn_cursor(
    state_dir: &Path,
    identity: &WorkspaceIdentity,
) -> Result<Option<TurnCursor>, WorkspaceError> {
    let path = turn_cursor_path(state_dir);
    let Ok(metadata) = std::fs::symlink_metadata(&path) else {
        return Ok(None);
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Ok(None);
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return Ok(None);
    };
    if let Ok(cursor) = serde_json::from_slice::<TurnCursor>(&bytes) {
        return Ok(Some(cursor));
    }
    let Ok(inline) = serde_json::from_slice::<InlineTurnCursor>(&bytes) else {
        return Ok(None);
    };
    if !inline.snapshot.identity.same_workspace(identity) {
        return Ok(None);
    }
    inline.snapshot.retain().map_err(|error| {
        WorkspaceError::new(
            ErrorKind::EngineUnavailable,
            format!("cannot keep the turn cursor's observation in the snapshot archive: {error}"),
        )
    })?;
    let revision = inline.snapshot.revision();
    write_turn_cursor(state_dir, &revision, inline.journal_seq)?;
    Ok(Some(TurnCursor {
        revision,
        journal_seq: inline.journal_seq,
    }))
}

pub(crate) fn write_turn_cursor(
    state_dir: &Path,
    revision: &str,
    journal_seq: u64,
) -> Result<(), WorkspaceError> {
    let path = turn_cursor_path(state_dir);
    let cursor = TurnCursor {
        revision: revision.to_owned(),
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
