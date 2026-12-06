use std::collections::BTreeMap;

use super::super::{from_read_response, from_search_response};
use super::*;
use crate::contracts::{
    Budget, EnvelopeVersion, ErrorKind, Freshness, ResultSet, TruncationReason, WorkspaceError,
    WorkspaceResponse,
};
use crate::journal::JournalMode;
use crate::query::{ReadRange, ReadRow, ReadSegment, ReadUnit, SearchGroup, SearchHit};

fn open_store(dir: &tempfile::TempDir, max_entries: usize) -> ReadRecordStore {
    let mut options = ReadRecordOptions::new(dir.path().join("read-record.db"));
    options.max_entries = max_entries;
    ReadRecordStore::open(options).expect("open read record store")
}

fn entry(file: &str, start_line: usize, end_line: usize, hash: &str) -> RecordedRead {
    RecordedRead {
        file: file.to_owned(),
        start_line,
        end_line,
        content_hash: hash.to_owned(),
    }
}

fn query_range(file: &str, start_line: usize, end_line: usize) -> ReadQueryRange {
    ReadQueryRange {
        file: file.to_owned(),
        start_line,
        end_line,
    }
}

fn read_unit(file: &str, start: usize, end: usize, total_lines: usize, hash: &str) -> ReadUnit {
    ReadUnit {
        file: file.to_owned(),
        range: ReadRange { start, end },
        total_lines,
        content_hash: hash.to_owned(),
        symbol: None,
        enclosing: None,
    }
}

fn read_segment(file: &str, start: usize, end: usize) -> ReadSegment {
    ReadSegment {
        file: file.to_owned(),
        start,
        end,
        text: format!("lines {start}..={end}"),
    }
}

fn read_success(results: ResultSet<ReadRow>) -> WorkspaceResponse<ReadRow> {
    WorkspaceResponse::Success {
        version: EnvelopeVersion::LATEST,
        freshness: Freshness::Warm,
        budget: Budget {
            requested: 4000,
            used: 120,
        },
        results,
        notes: None,
    }
}

fn search_hit(line: u64, before: Option<Vec<&str>>, after: Option<Vec<&str>>) -> SearchHit {
    SearchHit {
        line,
        column: 1,
        excerpt: format!("line {line}"),
        kind: None,
        confidence: None,
        provenance: None,
        duplicates: None,
        context_before: before.map(|items| items.into_iter().map(str::to_owned).collect()),
        context_after: after.map(|items| items.into_iter().map(str::to_owned).collect()),
        in_test_range: None,
    }
}

#[test]
fn chunk_merging_coalesces_adjacent_and_overlapping_reads_per_hash() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(&dir, ReadRecordOptions::DEFAULT_MAX_ENTRIES);

    store
        .record(
            "sess-1",
            &[
                entry(".\\src\\lib.rs", 33, 64, "hash-a"),
                entry("././src/lib.rs", 1, 32, "hash-a"),
                entry("src/lib.rs", 10, 20, "hash-a"),
                entry("src/lib.rs", 70, 80, "hash-a"),
                entry("src/lib.rs", 75, 90, "hash-a"),
            ],
        )
        .expect("record coalesced batch");

    assert_eq!(store.stats().expect("stats").entries, 2);

    let matches = store
        .query(
            "sess-1",
            &[
                query_range("src/lib.rs", 1, 64),
                query_range("./src\\lib.rs", 25, 45),
                query_range("src/lib.rs", 70, 90),
                query_range("src/lib.rs", 1, 90),
            ],
        )
        .expect("query coalesced ranges");

    assert_eq!(matches.len(), 4);
    assert!(matches[0].read);
    assert_eq!(matches[0].file, "src/lib.rs");
    assert_eq!(matches[0].content_hash.as_deref(), Some("hash-a"));
    assert!(matches[0].recorded_at_ms.is_some());
    assert!(matches[1].read);
    assert!(matches[2].read);
    assert!(!matches[3].read);
    assert_eq!(matches[3].content_hash, None);
    assert_eq!(matches[3].recorded_at_ms, None);
}

#[test]
fn separate_contiguous_records_coalesce_on_query() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(&dir, 100);

    store
        .record("sess-1", &[entry("src/main.rs", 1, 15, "hash-1")])
        .expect("first chunk");
    store
        .record("sess-1", &[entry("src/main.rs", 16, 30, "hash-1")])
        .expect("second chunk");

    let matches = store
        .query("sess-1", &[query_range("src/main.rs", 5, 25)])
        .expect("query spanning both chunks");
    assert!(matches[0].read);
    assert_eq!(matches[0].content_hash.as_deref(), Some("hash-1"));
}

#[test]
fn newest_hash_wins_with_fallback_to_older_covering_hash() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(&dir, 100);

    store
        .record("sess-1", &[entry("src/app.rs", 1, 100, "hash-old")])
        .expect("record old full read");
    store
        .record("sess-1", &[entry("src/app.rs", 1, 20, "hash-new")])
        .expect("record newer partial read");

    let matches = store
        .query(
            "sess-1",
            &[
                query_range("src/app.rs", 1, 20),
                query_range("src/app.rs", 21, 50),
                query_range("src/app.rs", 1, 30),
                query_range("src/app.rs", 1, 120),
            ],
        )
        .expect("query multi-hash");

    assert!(matches[0].read);
    assert_eq!(matches[0].content_hash.as_deref(), Some("hash-new"));
    assert!(matches[1].read);
    assert_eq!(matches[1].content_hash.as_deref(), Some("hash-old"));
    assert!(matches[2].read);
    assert_eq!(matches[2].content_hash.as_deref(), Some("hash-old"));
    assert!(!matches[3].read);
}

#[test]
fn empty_file_zero_range_is_recorded_and_invalid_ranges_are_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(&dir, 100);

    store
        .record("sess-1", &[entry("empty.txt", 0, 0, "empty-hash")])
        .expect("record empty file");
    let matches = store
        .query(
            "sess-1",
            &[
                query_range("empty.txt", 0, 0),
                query_range("empty.txt", 1, 1),
            ],
        )
        .expect("query empty file");
    assert!(matches[0].read);
    assert_eq!(matches[0].content_hash.as_deref(), Some("empty-hash"));
    assert!(!matches[1].read);

    assert!(matches!(
        store.record("sess-1", &[entry("bad.txt", 0, 5, "h")]),
        Err(ReadRecordError::InvalidRange(_))
    ));
    assert!(matches!(
        store.record("sess-1", &[entry("bad.txt", 10, 5, "h")]),
        Err(ReadRecordError::InvalidRange(_))
    ));
    assert!(matches!(
        store.record("   ", &[entry("ok.txt", 1, 2, "h")]),
        Err(ReadRecordError::InvalidRange(_))
    ));
    assert!(matches!(
        store.record("sess-1", &[entry("./", 1, 2, "h")]),
        Err(ReadRecordError::InvalidRange(_))
    ));
    assert!(matches!(
        store.record("sess-1", &[entry("ok.txt", 1, 2, "")]),
        Err(ReadRecordError::InvalidRange(_))
    ));
    assert!(matches!(
        store.query("sess-1", &[query_range("bad.txt", 5, 0)]),
        Err(ReadRecordError::InvalidRange(_))
    ));
    assert!(matches!(
        store.query("", &[query_range("ok.txt", 1, 2)]),
        Err(ReadRecordError::InvalidRange(_))
    ));
}

#[test]
fn from_read_response_respects_kept_segments_imports_and_empty_files() {
    let truncated = ResultSet::truncate(
        vec![
            ReadRow::Unit(read_unit("src\\lib.rs", 1, 100, 100, "hash-r1")),
            ReadRow::Imports(read_segment("src\\lib.rs", 1, 3)),
            ReadRow::Lines(read_segment("src\\lib.rs", 1, 32)),
            ReadRow::Lines(read_segment("src\\lib.rs", 33, 64)),
            ReadRow::Lines(read_segment("src\\lib.rs", 65, 96)),
        ],
        3,
        TruncationReason::Budget,
        vec!["narrow".to_owned()],
        "line:33".to_owned(),
    )
    .expect("truncate result set");
    assert_eq!(
        from_read_response(&read_success(truncated)),
        vec![entry("src/lib.rs", 1, 32, "hash-r1")]
    );

    let with_disjoint_imports = ResultSet::complete(vec![
        ReadRow::Unit(read_unit("src/lib.rs", 20, 30, 50, "hash-r2")),
        ReadRow::Imports(read_segment("src/lib.rs", 1, 4)),
        ReadRow::Lines(read_segment("src/lib.rs", 20, 30)),
    ]);
    assert_eq!(
        from_read_response(&read_success(with_disjoint_imports)),
        vec![
            entry("src/lib.rs", 1, 4, "hash-r2"),
            entry("src/lib.rs", 20, 30, "hash-r2"),
        ]
    );

    let empty_file = ResultSet::complete(vec![ReadRow::Unit(read_unit(
        "empty.rs",
        0,
        0,
        0,
        "hash-empty",
    ))]);
    assert_eq!(
        from_read_response(&read_success(empty_file)),
        vec![entry("empty.rs", 0, 0, "hash-empty")]
    );

    let unit_only_non_empty = ResultSet::complete(vec![ReadRow::Unit(read_unit(
        "nonempty.rs",
        1,
        50,
        50,
        "hash-skip",
    ))]);
    assert!(from_read_response(&read_success(unit_only_non_empty)).is_empty());

    let failure: WorkspaceResponse<ReadRow> = WorkspaceResponse::Failure {
        version: EnvelopeVersion::LATEST,
        error: WorkspaceError::new(ErrorKind::FileNotFound, "missing"),
        notes: None,
    };
    assert!(from_read_response(&failure).is_empty());
}

#[test]
fn from_search_response_uses_context_lines_and_skips_unhashed_groups() {
    let groups = ResultSet::complete(vec![
        SearchGroup {
            file: ".\\src\\search.rs".to_owned(),
            junk: false,
            total_hits: 3,
            hits: vec![
                search_hit(2, Some(vec!["line 1"]), Some(vec!["line 3", "line 4"])),
                search_hit(6, Some(vec!["line 5"]), None),
                search_hit(20, None, None),
            ],
        },
        SearchGroup {
            file: "src/files_only.rs".to_owned(),
            junk: false,
            total_hits: 1,
            hits: vec![search_hit(1, None, None)],
        },
    ]);
    let response = WorkspaceResponse::Success {
        version: EnvelopeVersion::LATEST,
        freshness: Freshness::Warm,
        budget: Budget {
            requested: 4000,
            used: 80,
        },
        results: groups,
        notes: None,
    };
    let hashes = BTreeMap::from([(".\\src\\search.rs".to_owned(), "hash-s1".to_owned())]);

    assert_eq!(
        from_search_response(&response, &hashes),
        vec![
            entry("src/search.rs", 1, 6, "hash-s1"),
            entry("src/search.rs", 20, 20, "hash-s1"),
        ]
    );

    let failure: WorkspaceResponse<SearchGroup> = WorkspaceResponse::Failure {
        version: EnvelopeVersion::LATEST,
        error: WorkspaceError::new(ErrorKind::PatternInvalid, "bad regex"),
        notes: None,
    };
    assert!(from_search_response(&failure, &hashes).is_empty());
}

#[test]
fn sessions_are_isolated_and_persist_across_reopen() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(&dir, 100);

    store
        .record(
            "session-a",
            &[
                entry("src/a.rs", 1, 20, "hash-a"),
                entry("src/shared.rs", 10, 30, "hash-shared"),
            ],
        )
        .expect("record session-a");
    store
        .record("session-b", &[entry("src/shared.rs", 1, 5, "hash-shared")])
        .expect("record session-b");

    let stats = store.stats().expect("stats");
    assert_eq!(
        stats,
        ReadRecordStats {
            entries: 3,
            max_entries: 100,
            sessions: 2,
            files: 2,
        }
    );
    drop(store);

    let reopened = open_store(&dir, 100);
    let a = reopened
        .query(
            "session-a",
            &[
                query_range("src/a.rs", 1, 20),
                query_range("src/shared.rs", 1, 5),
            ],
        )
        .expect("query session-a after reopen");
    assert!(a[0].read);
    assert!(!a[1].read);

    let b = reopened
        .query(
            "session-b",
            &[
                query_range("src/a.rs", 1, 20),
                query_range("src/shared.rs", 1, 5),
            ],
        )
        .expect("query session-b after reopen");
    assert!(!b[0].read);
    assert!(b[1].read);
}

#[test]
fn fifo_eviction_enforces_max_entries_and_zero_bound() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(&dir, 3);

    store
        .record(
            "sess-1",
            &[entry("a.rs", 1, 10, "h1"), entry("b.rs", 1, 10, "h2")],
        )
        .expect("batch 1");
    store
        .record(
            "sess-1",
            &[
                entry("c.rs", 1, 10, "h3"),
                entry("d.rs", 1, 10, "h4"),
                entry("e.rs", 1, 10, "h5"),
            ],
        )
        .expect("batch 2");

    assert_eq!(store.stats().expect("stats").entries, 3);
    let matches = store
        .query(
            "sess-1",
            &[
                query_range("a.rs", 1, 10),
                query_range("b.rs", 1, 10),
                query_range("c.rs", 1, 10),
                query_range("d.rs", 1, 10),
                query_range("e.rs", 1, 10),
            ],
        )
        .expect("query after eviction");
    assert!(!matches[0].read);
    assert!(!matches[1].read);
    assert!(matches[2].read);
    assert!(matches[3].read);
    assert!(matches[4].read);

    let zero_dir = tempfile::tempdir().expect("zero tempdir");
    let zero_store = open_store(&zero_dir, 0);
    zero_store
        .record("sess-1", &[entry("a.rs", 1, 10, "h1")])
        .expect("record with zero bound");
    assert_eq!(zero_store.stats().expect("zero stats").entries, 0);
    let zero_matches = zero_store
        .query("sess-1", &[query_range("a.rs", 1, 10)])
        .expect("query zero bound");
    assert!(!zero_matches[0].read);
}

#[test]
fn refuses_future_user_version_and_invalid_schemas_without_touching_data() {
    let dir = tempfile::tempdir().expect("tempdir");
    let future_path = dir.path().join("future.db");
    {
        let raw = rusqlite::Connection::open(&future_path).expect("open future db");
        raw.execute_batch(
            "CREATE TABLE future_table (payload TEXT NOT NULL); \
             INSERT INTO future_table VALUES ('keep'); \
             PRAGMA user_version = 99;",
        )
        .expect("seed future db");
    }

    let err = ReadRecordStore::open(ReadRecordOptions::new(&future_path))
        .err()
        .expect("must refuse future schema version");
    assert!(matches!(err, ReadRecordError::UnsupportedVersion(_)));

    let raw = rusqlite::Connection::open(&future_path).expect("reopen raw future db");
    let preserved: String = raw
        .query_row("SELECT payload FROM future_table", [], |row| row.get(0))
        .expect("future data preserved");
    assert_eq!(preserved, "keep");

    let missing_table_path = dir.path().join("missing-table.db");
    {
        let raw = rusqlite::Connection::open(&missing_table_path).expect("open missing-table db");
        raw.execute_batch("CREATE TABLE other (x INTEGER); PRAGMA user_version = 1;")
            .expect("seed missing-table db");
    }
    assert!(matches!(
        ReadRecordStore::open(ReadRecordOptions::new(&missing_table_path)),
        Err(ReadRecordError::UnsupportedVersion(_))
    ));

    let foreign_v0_path = dir.path().join("foreign-v0.db");
    {
        let raw = rusqlite::Connection::open(&foreign_v0_path).expect("open foreign v0 db");
        raw.execute_batch("CREATE TABLE foreign_data (x INTEGER);")
            .expect("seed foreign v0 db");
    }
    assert!(matches!(
        ReadRecordStore::open(ReadRecordOptions::new(&foreign_v0_path)),
        Err(ReadRecordError::UnsupportedVersion(_))
    ));
}

#[test]
fn bundled_sqlite_carries_wal_reset_fix_and_honors_journal_mode() {
    const WAL_RESET_FIX: i32 = 3_051_003;
    assert!(
        rusqlite::version_number() >= WAL_RESET_FIX,
        "linked SQLite {} predates the WAL-reset fix",
        rusqlite::version()
    );
    assert_eq!(
        rusqlite::version_number(),
        rusqlite::ffi::SQLITE_VERSION_NUMBER,
        "runtime SQLite differs from bundled header"
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let wal_store = open_store(&dir, 100);
    assert_eq!(wal_store.journal_mode().expect("wal mode"), "wal");

    let mut truncate_options = ReadRecordOptions::new(dir.path().join("truncate.db"));
    truncate_options.journal_mode = JournalMode::Truncate;
    let truncate_store = ReadRecordStore::open(truncate_options).expect("open truncate store");
    assert_eq!(
        truncate_store.journal_mode().expect("truncate mode"),
        "truncate"
    );
}

#[test]
fn watermark_seq_rejects_pre_watermark_reads_even_within_same_millisecond() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(&dir, 100);
    assert_eq!(store.latest_seq().expect("empty latest seq"), 0);

    store
        .record("sess-1", &[entry("src/a.rs", 1, 20, "hash-a1")])
        .expect("pre-edit read");
    let watermark = store.latest_seq().expect("watermark after first read");
    assert!(watermark >= 1);

    let blocked_ranges = store
        .query_after_seq("sess-1", watermark, &[query_range("src/a.rs", 1, 20)])
        .expect("query after seq before re-read");
    assert!(!blocked_ranges[0].read);
    assert_eq!(
        store
            .has_read_file_after_seq("sess-1", watermark, "src/a.rs", Some("hash-a1"))
            .expect("has_read before re-read"),
        None
    );

    store
        .record("sess-1", &[entry("./src\\a.rs", 1, 20, "hash-a1")])
        .expect("post-watermark read in same millisecond");
    assert!(store.latest_seq().expect("latest seq bumped") > watermark);

    let cleared_ranges = store
        .query_after_seq("sess-1", watermark, &[query_range("src/a.rs", 1, 20)])
        .expect("query after seq after re-read");
    assert!(cleared_ranges[0].read);
    assert_eq!(cleared_ranges[0].content_hash.as_deref(), Some("hash-a1"));

    let cleared = store
        .has_read_file_after_seq("sess-1", watermark, "src/a.rs", Some("hash-a1"))
        .expect("has_read after re-read")
        .expect("expected read clearance");
    assert_eq!(cleared.0, "hash-a1");

    assert_eq!(
        store
            .has_read_file_after_seq("sess-1", watermark, "src/a.rs", Some("hash-other"))
            .expect("mismatched hash check"),
        None
    );
    assert_eq!(
        store
            .has_read_file_after_seq("sess-2", watermark, "src/a.rs", Some("hash-a1"))
            .expect("other session isolation"),
        None
    );
}
