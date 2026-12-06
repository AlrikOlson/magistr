use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, limits::Limit,
    params,
};

use crate::diagnostics::now_unix_ms;
use crate::journal::JournalMode;

use super::intervals::{interval_covers, merge_recorded_reads, normalize_path, validate_range};
use super::{
    ReadQueryMatch, ReadQueryRange, ReadRecordError, ReadRecordOptions, ReadRecordStats,
    RecordedRead,
};

const VERSION: i64 = 1;
const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS session_reads (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    file TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    content_hash TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS session_reads_lookup
    ON session_reads (session_id, file, seq DESC);
";

type HashIntervals = Vec<(String, Vec<(usize, usize, u64)>)>;

/// Durable, bounded SQLite ledger of line ranges observed per session.
pub struct ReadRecordStore {
    db: Mutex<Connection>,
    max_entries: usize,
}

impl ReadRecordStore {
    /// Open or initialize the read record store at `options.path`.
    pub fn open(options: ReadRecordOptions) -> Result<Self, ReadRecordError> {
        if let Some(parent) = options
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut db = open_connection(&options.path)?;
        let version = check_existing_schema(&db)?;
        apply_pragmas(&db, options.journal_mode)?;
        if version == 0 {
            initialize_schema(&mut db)?;
        }
        Ok(Self {
            db: Mutex::new(db),
            max_entries: options.max_entries,
        })
    }

    /// Record normalized, coalesced line ranges for `session_id` and enforce FIFO bounds.
    pub fn record(
        &self,
        session_id: &str,
        entries: &[RecordedRead],
    ) -> Result<(), ReadRecordError> {
        if session_id.trim().is_empty() {
            return Err(ReadRecordError::InvalidRange(
                "session id cannot be empty".to_owned(),
            ));
        }
        let merged = merge_recorded_reads(entries)?;
        if merged.is_empty() {
            return Ok(());
        }
        let recorded_at_ms = i64::try_from(now_unix_ms()).map_err(|_| {
            ReadRecordError::InvalidRange("timestamp exceeds SQLite integer range".to_owned())
        })?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO session_reads \
                 (session_id, file, start_line, end_line, content_hash, recorded_at_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for entry in &merged {
                let start_line = i64::try_from(entry.start_line).map_err(|_| {
                    ReadRecordError::InvalidRange(
                        "start_line exceeds SQLite integer range".to_owned(),
                    )
                })?;
                let end_line = i64::try_from(entry.end_line).map_err(|_| {
                    ReadRecordError::InvalidRange(
                        "end_line exceeds SQLite integer range".to_owned(),
                    )
                })?;
                insert.execute(params![
                    session_id,
                    entry.file,
                    start_line,
                    end_line,
                    entry.content_hash,
                    recorded_at_ms,
                ])?;
            }
        }
        enforce_max_entries(&tx, self.max_entries)?;
        tx.commit()?;
        Ok(())
    }

    /// Return the highest recorded row sequence across the store, or `0` when empty.
    pub fn latest_seq(&self) -> Result<u64, ReadRecordError> {
        let db = self.connection()?;
        let seq: i64 = db.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM session_reads",
            [],
            |row| row.get(0),
        )?;
        u64::try_from(seq)
            .map_err(|_| ReadRecordError::InvalidRange("stored seq cannot be negative".to_owned()))
    }

    /// Check whether each requested file range is covered by prior reads in `session_id`.
    pub fn query(
        &self,
        session_id: &str,
        ranges: &[ReadQueryRange],
    ) -> Result<Vec<ReadQueryMatch>, ReadRecordError> {
        self.query_with_min_seq(session_id, None, ranges)
    }

    /// Check whether each requested file range is covered by reads in `session_id`
    /// recorded strictly after `min_seq`.
    pub fn query_after_seq(
        &self,
        session_id: &str,
        min_seq: u64,
        ranges: &[ReadQueryRange],
    ) -> Result<Vec<ReadQueryMatch>, ReadRecordError> {
        let min_seq = i64::try_from(min_seq).map_err(|_| {
            ReadRecordError::InvalidRange("min_seq exceeds SQLite integer range".to_owned())
        })?;
        self.query_with_min_seq(session_id, Some(min_seq), ranges)
    }

    /// Return `(content_hash, recorded_at_ms)` when `session_id` read any range of
    /// `file` strictly after `min_seq` and matching `expected_hash` (if provided).
    pub fn has_read_file_after_seq(
        &self,
        session_id: &str,
        min_seq: u64,
        file: &str,
        expected_hash: Option<&str>,
    ) -> Result<Option<(String, u64)>, ReadRecordError> {
        if session_id.trim().is_empty() {
            return Err(ReadRecordError::InvalidRange(
                "session id cannot be empty".to_owned(),
            ));
        }
        let min_seq = i64::try_from(min_seq).map_err(|_| {
            ReadRecordError::InvalidRange("min_seq exceeds SQLite integer range".to_owned())
        })?;
        let normalized = normalize_path(file);
        if normalized.trim().is_empty() {
            return Err(ReadRecordError::InvalidRange(
                "file path cannot be empty".to_owned(),
            ));
        }
        let db = self.connection()?;
        let row: Option<(String, i64)> = db
            .query_row(
                "SELECT content_hash, recorded_at_ms \
                 FROM session_reads \
                 WHERE session_id = ?1 AND file = ?2 AND seq > ?3 \
                 ORDER BY seq DESC LIMIT 1",
                params![session_id, normalized, min_seq],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((content_hash, recorded_at_ms_raw)) = row else {
            return Ok(None);
        };
        if expected_hash.is_some_and(|expected| content_hash != expected) {
            return Ok(None);
        }
        let recorded_at_ms = u64::try_from(recorded_at_ms_raw).map_err(|_| {
            ReadRecordError::InvalidRange("stored recorded_at_ms is negative".to_owned())
        })?;
        Ok(Some((content_hash, recorded_at_ms)))
    }

    fn query_with_min_seq(
        &self,
        session_id: &str,
        min_seq: Option<i64>,
        ranges: &[ReadQueryRange],
    ) -> Result<Vec<ReadQueryMatch>, ReadRecordError> {
        if session_id.trim().is_empty() {
            return Err(ReadRecordError::InvalidRange(
                "session id cannot be empty".to_owned(),
            ));
        }
        let mut normalized = Vec::with_capacity(ranges.len());
        let mut distinct_files = BTreeSet::new();
        for range in ranges {
            validate_range(range.start_line, range.end_line)?;
            let file = normalize_path(&range.file);
            distinct_files.insert(file.clone());
            normalized.push((file, range.start_line, range.end_line));
        }
        if normalized.is_empty() {
            return Ok(Vec::new());
        }

        let mut by_file: HashMap<String, HashIntervals> =
            HashMap::with_capacity(distinct_files.len());
        {
            let db = self.connection()?;
            for file in distinct_files {
                let hashes = load_file_hashes(&db, session_id, &file, min_seq)?;
                by_file.insert(file, hashes);
            }
        }

        let mut matches = Vec::with_capacity(normalized.len());
        for (file, start_line, end_line) in normalized {
            let hit = by_file.get(&file).and_then(|hashes| {
                hashes.iter().find_map(|(hash, intervals)| {
                    interval_covers(intervals, start_line, end_line).map(|ts| (hash.clone(), ts))
                })
            });
            match hit {
                Some((content_hash, recorded_at_ms)) => matches.push(ReadQueryMatch {
                    file,
                    start_line,
                    end_line,
                    read: true,
                    content_hash: Some(content_hash),
                    recorded_at_ms: Some(recorded_at_ms),
                }),
                None => matches.push(ReadQueryMatch {
                    file,
                    start_line,
                    end_line,
                    read: false,
                    content_hash: None,
                    recorded_at_ms: None,
                }),
            }
        }
        Ok(matches)
    }

    /// Return current row, session, and distinct-file occupancy statistics.
    pub fn stats(&self) -> Result<ReadRecordStats, ReadRecordError> {
        let db = self.connection()?;
        let (entries_raw, sessions_raw, files_raw): (i64, i64, i64) = db.query_row(
            "SELECT COUNT(*), COUNT(DISTINCT session_id), COUNT(DISTINCT file) FROM session_reads",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(ReadRecordStats {
            entries: usize::try_from(entries_raw).map_err(|_| {
                ReadRecordError::InvalidRange("entry count cannot be negative".to_owned())
            })?,
            max_entries: self.max_entries,
            sessions: usize::try_from(sessions_raw).map_err(|_| {
                ReadRecordError::InvalidRange("session count cannot be negative".to_owned())
            })?,
            files: usize::try_from(files_raw).map_err(|_| {
                ReadRecordError::InvalidRange("file count cannot be negative".to_owned())
            })?,
        })
    }

    /// Report the active SQLite journal mode reported by this store connection.
    pub fn journal_mode(&self) -> Result<String, ReadRecordError> {
        Ok(self
            .connection()?
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))?)
    }

    fn connection(&self) -> Result<MutexGuard<'_, Connection>, ReadRecordError> {
        self.db.lock().map_err(|_| ReadRecordError::Poisoned)
    }
}

fn open_connection(path: &Path) -> Result<Connection, ReadRecordError> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_millis(100))?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 65 * 1024 * 1024)?;
    Ok(db)
}

fn check_existing_schema(db: &Connection) -> Result<i64, ReadRecordError> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if !(0..=VERSION).contains(&version) {
        return Err(ReadRecordError::UnsupportedVersion(format!(
            "schema version {version}; this binary supports versions 1..={VERSION}"
        )));
    }
    if version == 0 {
        let count: i64 =
            db.query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))?;
        if count != 0 {
            return Err(ReadRecordError::UnsupportedVersion(
                "read record database has schema version 0 with unrecognized tables".to_owned(),
            ));
        }
        return Ok(0);
    }
    let has_table: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='session_reads')",
        [],
        |row| row.get(0),
    )?;
    if !has_table {
        return Err(ReadRecordError::UnsupportedVersion(
            "read record database schema is missing session_reads".to_owned(),
        ));
    }
    let integrity: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(ReadRecordError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
            Some(integrity),
        )));
    }
    Ok(version)
}

fn apply_pragmas(db: &Connection, journal_mode: JournalMode) -> Result<(), ReadRecordError> {
    let mode = match journal_mode {
        JournalMode::Wal => "WAL",
        JournalMode::Truncate => "TRUNCATE",
    };
    db.query_row(&format!("PRAGMA journal_mode={mode}"), [], |_| Ok(()))?;
    db.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")?;
    Ok(())
}

fn initialize_schema(db: &mut Connection) -> Result<(), ReadRecordError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version == 0 {
        tx.execute_batch(SCHEMA_SQL)?;
        tx.execute_batch(&format!("PRAGMA user_version = {VERSION}"))?;
    } else if version != VERSION {
        return Err(ReadRecordError::UnsupportedVersion(format!(
            "schema version {version}; this binary supports versions 1..={VERSION}"
        )));
    }
    tx.commit()?;
    Ok(())
}

fn enforce_max_entries(tx: &Transaction<'_>, max_entries: usize) -> Result<(), ReadRecordError> {
    if max_entries == 0 {
        tx.execute("DELETE FROM session_reads", [])?;
        return Ok(());
    }
    let total_raw: i64 =
        tx.query_row("SELECT COUNT(*) FROM session_reads", [], |row| row.get(0))?;
    let total = usize::try_from(total_raw).map_err(|_| {
        ReadRecordError::InvalidRange("stored row count cannot be negative".to_owned())
    })?;
    if total > max_entries {
        let excess = i64::try_from(total - max_entries).map_err(|_| {
            ReadRecordError::InvalidRange("eviction count exceeds SQLite integer range".to_owned())
        })?;
        tx.execute(
            "DELETE FROM session_reads WHERE seq IN \
             (SELECT seq FROM session_reads ORDER BY seq ASC LIMIT ?1)",
            [excess],
        )?;
    }
    Ok(())
}

fn load_file_hashes(
    db: &Connection,
    session_id: &str,
    file: &str,
    min_seq: Option<i64>,
) -> Result<HashIntervals, ReadRecordError> {
    let mut statement = match min_seq {
        Some(_) => db.prepare_cached(
            "SELECT start_line, end_line, content_hash, recorded_at_ms \
             FROM session_reads \
             WHERE session_id = ?1 AND file = ?2 AND seq > ?3 \
             ORDER BY seq DESC",
        )?,
        None => db.prepare_cached(
            "SELECT start_line, end_line, content_hash, recorded_at_ms \
             FROM session_reads \
             WHERE session_id = ?1 AND file = ?2 \
             ORDER BY seq DESC",
        )?,
    };
    let mut rows = match min_seq {
        Some(min_seq) => statement.query(params![session_id, file, min_seq])?,
        None => statement.query(params![session_id, file])?,
    };
    let mut by_hash: HashIntervals = Vec::new();
    let mut hash_index: HashMap<String, usize> = HashMap::new();
    while let Some(row) = rows.next()? {
        let start = usize::try_from(row.get::<_, i64>(0)?).map_err(|_| {
            ReadRecordError::InvalidRange("stored start_line is negative".to_owned())
        })?;
        let end = usize::try_from(row.get::<_, i64>(1)?)
            .map_err(|_| ReadRecordError::InvalidRange("stored end_line is negative".to_owned()))?;
        let hash: String = row.get(2)?;
        let recorded_at_ms = u64::try_from(row.get::<_, i64>(3)?).map_err(|_| {
            ReadRecordError::InvalidRange("stored recorded_at_ms is negative".to_owned())
        })?;
        if let Some(&idx) = hash_index.get(&hash) {
            by_hash[idx].1.push((start, end, recorded_at_ms));
        } else {
            let idx = by_hash.len();
            hash_index.insert(hash.clone(), idx);
            by_hash.push((hash, vec![(start, end, recorded_at_ms)]));
        }
    }
    Ok(by_hash)
}

#[cfg(test)]
#[path = "read_record_store.tests.rs"]
mod tests;
