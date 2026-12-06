use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use super::SnapshotError;

/// Bounded, content-addressed zstd blob store retaining captured text file bytes
/// so symbol snapshots remain readable after live files change or disappear.
#[derive(Clone, Debug)]
pub struct SnapshotBlobStore {
    dir: PathBuf,
    max_bytes: u64,
}

impl SnapshotBlobStore {
    pub const DEFAULT_MAX_BYTES: u64 = 128 * 1024 * 1024;
    pub const MAX_FILE_BYTES: usize = 1024 * 1024;

    #[must_use]
    pub fn open(root: &Path) -> Self {
        Self {
            dir: root.join(".magistr/workspace/source-snapshots/blobs"),
            max_bytes: Self::DEFAULT_MAX_BYTES,
        }
    }

    #[must_use]
    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    #[must_use]
    pub fn has(&self, digest: &str) -> bool {
        is_sha256_hex(digest) && is_regular_file(&self.blob_path(digest))
    }

    /// Store compressed `bytes` under `digest` if within size limits and not already
    /// present, then prune the oldest retained blobs down to `max_bytes`.
    pub fn put(&self, digest: &str, bytes: &[u8]) -> Result<(), SnapshotError> {
        validate_digest(digest)?;
        if bytes.len() > Self::MAX_FILE_BYTES {
            return Ok(());
        }
        if sha256_hex(bytes) != digest {
            return Err(SnapshotError::InvalidInput {
                path: digest.to_owned(),
                reason: "blob bytes do not match SHA-256 digest".to_owned(),
            });
        }
        let path = self.blob_path(digest);
        if is_regular_file(&path) {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir).map_err(|error| io_error(&self.dir, error))?;
        let compressed =
            zstd::stream::encode_all(bytes, 0).map_err(|error| io_error(&path, error))?;
        let mut temporary = tempfile::NamedTempFile::new_in(&self.dir)
            .map_err(|error| io_error(&self.dir, error))?;
        temporary
            .write_all(&compressed)
            .and_then(|()| temporary.flush())
            .and_then(|()| temporary.as_file().sync_all())
            .map_err(|error| io_error(&path, error))?;
        if let Err(error) = temporary.persist_noclobber(&path) {
            // Another writer storing these exact content-addressed bytes may have won the race.
            if error.error.kind() != std::io::ErrorKind::AlreadyExists || !is_regular_file(&path) {
                return Err(io_error(&path, error));
            }
        }
        #[cfg(unix)]
        std::fs::File::open(&self.dir)
            .and_then(|file| file.sync_all())
            .map_err(|error| io_error(&self.dir, error))?;
        self.prune_oldest(&format!("{digest}.zst"))
    }

    /// Read and verify compressed bytes for `digest`, returning `None` if absent.
    pub fn get(&self, digest: &str) -> Result<Option<Vec<u8>>, SnapshotError> {
        validate_digest(digest)?;
        let path = self.blob_path(digest);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(&path, error)),
        };
        if !meta.file_type().is_file() {
            return Err(io_error(&path, "snapshot blob is not a regular file"));
        }
        let file = std::fs::File::open(&path).map_err(|error| io_error(&path, error))?;
        let mut decoder = zstd::stream::read::Decoder::new(file)
            .map_err(|error| io_error(&path, format!("invalid zstd content: {error}")))?;
        decoder
            .window_log_max(26)
            .map_err(|error| io_error(&path, format!("invalid zstd window: {error}")))?;
        let mut bytes = Vec::new();
        decoder
            .take((Self::MAX_FILE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| io_error(&path, format!("invalid zstd content: {error}")))?;
        if bytes.len() > Self::MAX_FILE_BYTES {
            return Err(io_error(
                &path,
                "decompressed snapshot blob exceeds 1 MiB limit",
            ));
        }
        if sha256_hex(&bytes) != digest {
            return Err(io_error(
                &path,
                "corrupt snapshot blob: SHA-256 does not match digest",
            ));
        }
        Ok(Some(bytes))
    }

    fn blob_path(&self, digest: &str) -> PathBuf {
        self.dir.join(format!("{digest}.zst"))
    }

    fn prune_oldest(&self, keep_name: &str) -> Result<(), SnapshotError> {
        let mut total: u64 = 0;
        let mut evictable = Vec::new();
        for item in std::fs::read_dir(&self.dir).map_err(|error| io_error(&self.dir, error))? {
            let entry = item.map_err(|error| io_error(&self.dir, error))?;
            if !entry
                .file_type()
                .map_err(|error| io_error(&entry.path(), error))?
                .is_file()
            {
                continue;
            }
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".zst") else {
                continue;
            };
            if !is_sha256_hex(stem) {
                continue;
            }
            let meta = entry
                .metadata()
                .map_err(|error| io_error(&entry.path(), error))?;
            let size = meta.len();
            total = total.saturating_add(size);
            if name != keep_name {
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                evictable.push((modified, name.to_owned(), entry.path(), size));
            }
        }
        if total <= self.max_bytes {
            return Ok(());
        }
        evictable.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for (_, _, path, size) in evictable {
            if total <= self.max_bytes {
                break;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => total = total.saturating_sub(size),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    total = total.saturating_sub(size);
                }
                Err(error) => return Err(io_error(&path, error)),
            }
        }
        Ok(())
    }
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn is_sha256_hex(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn validate_digest(digest: &str) -> Result<(), SnapshotError> {
    if !is_sha256_hex(digest) {
        return Err(SnapshotError::InvalidInput {
            path: digest.to_owned(),
            reason: "blob digest must be 64 lowercase hex characters".to_owned(),
        });
    }
    Ok(())
}

fn is_regular_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

fn io_error(path: &Path, error: impl std::fmt::Display) -> SnapshotError {
    SnapshotError::Io {
        path: path.display().to_string(),
        detail: error.to_string(),
    }
}

#[cfg(test)]
#[path = "blob_store.tests.rs"]
mod tests;
