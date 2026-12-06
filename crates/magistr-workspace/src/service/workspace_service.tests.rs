use super::*;
use crate::response::ResponseAdapter;

/// A worker executable that is never spawned: these tests read status,
/// list the journal and exercise admission over workspaces with nothing to
/// parse. The supervisor is lazy, so the path is never resolved.
fn options(root: &Path) -> WorkspaceOpenOptions {
    WorkspaceOpenOptions::new(root, "/nonexistent/magistr-worker").with_network_override("0")
}

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("workspace");
    std::fs::create_dir_all(dir.path().join(".git")).expect("repository marker");
    dir
}

#[tokio::test]
async fn read_source_preserves_complete_text_and_binary_bytes_without_a_parser() {
    let dir = workspace();
    std::fs::create_dir(dir.path().join("data")).expect("source directory");
    let text = format!("{}last line", "first\r\n😀\n".repeat(10_000));
    let cases = [
        ("data/text.txt", text.as_bytes()),
        ("data/binary.bin", &[0, 0xff, 0xfe, b'\r', b'\n'][..]),
        ("data/empty.txt", &[][..]),
    ];
    for (path, bytes) in &cases {
        std::fs::write(dir.path().join(path), bytes).expect("source");
    }
    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    for (path, bytes) in cases {
        let source = service
            .read_source(&path.replace('/', "\\"), None)
            .expect("exact source");
        assert_eq!(source.path, path);
        assert_eq!(source.content.as_bytes(), bytes);
        assert_eq!(
            source.content_hash,
            crate::file_content::FileContent::decode(bytes.to_vec()).content_hash()
        );
        assert_eq!(source.freshness, Freshness::Warm);
        assert_eq!(
            matches!(source.content, crate::file_content::FileContent::Binary(_)),
            path.ends_with(".bin")
        );
    }
    assert!(service.worker_status().await.pid.is_none());
    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn read_source_revalidates_the_hash_and_reports_a_deleted_selection() {
    let dir = workspace();
    let path = dir.path().join("selected.txt");
    std::fs::write(&path, b"first").expect("source");
    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    let first = service
        .read_source("selected.txt", None)
        .expect("selection");
    let unchanged = service
        .read_source("selected.txt", Some(&first.content_hash))
        .expect("same source");
    assert_eq!(unchanged.content, first.content);

    std::fs::write(&path, b"other").expect("same-length edit");
    let fresh = service
        .read_source("selected.txt", None)
        .expect("new source");
    let stale = service
        .read_source("selected.txt", Some(&first.content_hash))
        .expect_err("a changed selection is refused");
    assert_eq!(
        stale.kind,
        ErrorKind::StaleAnchor {
            content_hash: fresh.content_hash,
        }
    );
    std::fs::remove_file(path).expect("delete source");
    assert_eq!(
        service
            .read_source("selected.txt", Some(&first.content_hash))
            .expect_err("a deleted selection is refused")
            .kind,
        ErrorKind::FileNotFound
    );
    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn read_source_enforces_the_live_byte_ceiling_and_workspace_boundary() {
    let dir = workspace();
    let outside = workspace();
    let outside_path = outside.path().join("secret.txt");
    std::fs::write(&outside_path, b"private").expect("outside source");
    let path = dir.path().join("limit.bin");
    let file = std::fs::File::create(&path).expect("bounded source");
    file.set_len(1024 * 1024).expect("at ceiling");
    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    assert_eq!(
        service
            .read_source("limit.bin", None)
            .expect("the ceiling is inclusive")
            .content
            .as_bytes()
            .len(),
        1024 * 1024
    );
    file.set_len(1024 * 1024 + 1).expect("past ceiling");
    for (path, expected) in [
        ("limit.bin", ErrorKind::BudgetTooSmall),
        ("missing.txt", ErrorKind::FileNotFound),
        (".", ErrorKind::FileNotFound),
        ("../escape.txt", ErrorKind::PathOutsideWorkspace),
        (
            outside_path.to_str().expect("UTF-8 fixture path"),
            ErrorKind::PathOutsideWorkspace,
        ),
    ] {
        assert_eq!(
            service.read_source(path, None).expect_err("refused").kind,
            expected,
            "{path}"
        );
    }
    service.shutdown().await.expect("shutdown");
}

#[cfg(unix)]
#[tokio::test]
async fn read_source_refuses_a_symlink_to_another_workspace() {
    let dir = workspace();
    let outside = workspace();
    let outside_path = outside.path().join("secret.txt");
    std::fs::write(&outside_path, b"private").expect("outside source");
    std::os::unix::fs::symlink(&outside_path, dir.path().join("escape.txt")).expect("symlink");
    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    assert_eq!(
        service
            .read_source("escape.txt", None)
            .expect_err("outside source is refused")
            .kind,
        ErrorKind::PathOutsideWorkspace
    );
    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_missing_root_is_refused_with_the_retained_exit_code() {
    let dir = workspace();
    let missing = dir.path().join("absent");
    let refused = WorkspaceService::open(options(&missing))
        .await
        .err()
        .expect("no root, no workspace");
    assert!(matches!(refused, WorkspaceOpenError::RootMissing(_)));
    assert_eq!(refused.exit_code(), 66);
    assert!(
        refused
            .to_string()
            .starts_with("workspace root does not exist: ")
    );
}

#[tokio::test]
async fn a_second_owner_is_refused_while_the_first_is_alive() {
    let dir = workspace();
    let first = WorkspaceService::open(options(dir.path()))
        .await
        .expect("first owner");
    let refused = WorkspaceService::open(options(dir.path()))
        .await
        .err()
        .expect("the OS lock refuses a second owner");
    assert!(matches!(refused, WorkspaceOpenError::Locked(_)));
    assert_eq!(refused.exit_code(), 75);
    first.shutdown().await.expect("clean shutdown");
    let again = WorkspaceService::open(options(dir.path()))
        .await
        .expect("released by shutdown, not by age");
    again.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn status_observes_the_owned_runtime_and_changes_when_the_worker_stops() {
    let dir = workspace();
    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    let response = service.status().await;
    let sealed = ResponseAdapter::seal(&response).expect("sealed");
    let envelope = sealed.structured();
    let row = &envelope["results"][0];
    assert_eq!(row["journalMode"], "WAL");
    assert_eq!(row["appliedJournalMode"], "wal", "SQLite's measured answer");
    assert_eq!(row["networkFs"], false);
    assert_eq!(row["detectionMethod"], "env-override");
    assert_eq!(row["envelope"], serde_json::json!({"min": 1, "latest": 1}));
    assert_eq!(row["worker"]["stopped"], false);
    assert_eq!(
        row["worker"]["pid"],
        Value::Null,
        "observation does not start the worker"
    );
    assert_eq!(row["worker"]["quarantined"], 0);
    assert!(row["index"]["generation"].is_u64());
    assert!(row["index"]["freshness"].is_string());

    service
        .worker
        .shutdown()
        .await
        .expect("stop the owned worker");
    let WorkspaceResponse::Success { results, notes, .. } = service.status().await else {
        panic!("status");
    };
    assert!(results.rows()[0].worker.stopped);
    assert!(
        notes
            .expect("stopped worker")
            .iter()
            .any(|note| note.contains("worker stopped"))
    );
    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn admission_creates_the_state_dir_key_and_journal_and_the_listing_starts_empty() {
    let dir = workspace();
    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    let state = service.state_dir().to_path_buf();
    assert!(state.join("server.lock").is_file());
    assert!(state.join("keys/workspace.key").is_file());
    assert!(state.join("journal.db").is_file());
    assert!(state.join("reads.db").is_file());
    assert_eq!(
        service.read_record_stats().expect("read record stats"),
        ReadRecordStats {
            entries: 0,
            max_entries: ReadRecordOptions::DEFAULT_MAX_ENTRIES,
            sessions: 0,
            files: 0,
        }
    );
    assert!(state.join("trace.jsonl").exists() || service.trace().is_enabled());
    assert!(
        !service.elicitation_allowed(),
        "elicitation is never on by default"
    );
    // The first build is kicked at open; the task derives from its status.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let task = loop {
        if let Some(task) = service.index_task() {
            break task;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no build was ever kicked: {:?}",
            service.index.status()
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert!(task.created_at_ms > 0);
    let WorkspaceResponse::Success { results, notes, .. } = service
        .journal_list(
            &JournalListInput::default(),
            &service.admit_session("test").expect("session"),
        )
        .await
    else {
        panic!("listing expected");
    };
    assert!(results.rows().is_empty());
    assert_eq!(
        notes,
        Some(vec![
            "undo: the journal has no ops in workspace scope".to_owned()
        ])
    );
    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_token_confirm_mode_disables_elicitation_and_flags_ride_the_config() {
    let dir = workspace();
    let mut flags = serde_json::Map::new();
    flags.insert("edit.confirm_mode".into(), Value::String("token".into()));
    flags.insert("tracing.enabled".into(), Value::Bool(false));
    let service = WorkspaceService::open(options(dir.path()).with_session_flags(flags))
        .await
        .expect("owner");
    assert!(!service.elicitation_allowed());
    assert!(!service.trace().is_enabled());
    assert!(!service.offers_script());
    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_network_workspace_degrades_to_truncate_and_says_so_on_every_envelope() {
    let dir = workspace();
    let service = WorkspaceService::open(
        WorkspaceOpenOptions::new(dir.path(), "/nonexistent/magistr-worker")
            .with_network_override("1"),
    )
    .await
    .expect("owner");
    let WorkspaceResponse::Success { results, notes, .. } = service.status().await else {
        panic!("status");
    };
    assert_eq!(results.rows()[0].journal_mode, "TRUNCATE");
    assert_eq!(results.rows()[0].applied_journal_mode, "truncate");
    let notes = notes.expect("degradation note");
    assert!(notes[0].contains("degraded WAL→TRUNCATE"));
    let WorkspaceResponse::Success { notes, .. } = service
        .journal_list(
            &JournalListInput::default(),
            &service.admit_session("test").expect("session"),
        )
        .await
    else {
        panic!("listing");
    };
    let notes = notes.expect("notes");
    assert!(
        notes
            .last()
            .expect("workspace note last")
            .contains("network filesystem")
    );
    assert_eq!(
        service.reads.journal_mode().expect("reads journal mode"),
        "truncate"
    );
    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn open_refuses_future_read_record_user_version_without_touching_data() {
    let dir = workspace();
    let state = dir.path().join(".magistr/workspace");
    std::fs::create_dir_all(&state).expect("state dir");
    let reads_path = state.join("reads.db");
    {
        let raw = rusqlite::Connection::open(&reads_path).expect("open future reads db");
        raw.execute_batch(
            "CREATE TABLE future_reads (payload TEXT NOT NULL); \
             INSERT INTO future_reads VALUES ('keep'); \
             PRAGMA user_version = 99;",
        )
        .expect("seed future reads db");
    }

    let refused = WorkspaceService::open(options(dir.path()))
        .await
        .err()
        .expect("future reads.db refuses admission");
    assert!(matches!(refused, WorkspaceOpenError::UnsupportedVersion(_)));
    assert_eq!(refused.exit_code(), 65);

    let raw = rusqlite::Connection::open(&reads_path).expect("reopen future reads db");
    let preserved: String = raw
        .query_row("SELECT payload FROM future_reads", [], |row| row.get(0))
        .expect("future data preserved");
    assert_eq!(preserved, "keep");
}

#[tokio::test]
async fn read_records_session_ranges_validates_session_and_honors_max_entries() {
    let dir = workspace();
    std::fs::write(dir.path().join("notes.txt"), "l1\nl2\nl3\nl4\nl5\n").expect("source");
    let other_dir = workspace();

    let service = WorkspaceService::open(options(dir.path()).with_read_record_max_entries(2))
        .await
        .expect("owner");
    let other_service = WorkspaceService::open(options(other_dir.path()))
        .await
        .expect("other owner");
    let foreign_session = other_service.new_session().expect("foreign session");
    let alice = service.admit_session("alice").expect("alice");
    let bob = service.admit_session("bob").expect("bob");

    assert!(matches!(
        service
            .read(&ReadInput::new("notes.txt"), &foreign_session)
            .await,
        WorkspaceResponse::Failure {
            error: WorkspaceError {
                kind: ErrorKind::EngineUnavailable,
                ..
            },
            ..
        }
    ));
    let mut files_search = SearchInput::new("notes");
    files_search.mode = SearchMode::Files;
    assert!(matches!(
        service
            .search(&files_search, &foreign_session, CancellationToken::new())
            .await,
        WorkspaceResponse::Failure {
            error: WorkspaceError {
                kind: ErrorKind::EngineUnavailable,
                ..
            },
            ..
        }
    ));
    assert_eq!(
        service
            .record_reads(&foreign_session, &[])
            .expect_err("foreign session refused")
            .kind,
        ErrorKind::EngineUnavailable
    );
    assert_eq!(
        service
            .query_reads(&foreign_session, &[])
            .expect_err("foreign session refused")
            .kind,
        ErrorKind::EngineUnavailable
    );

    let read = service.read(&ReadInput::new("notes.txt"), &alice).await;
    assert!(matches!(read, WorkspaceResponse::Success { .. }));
    let files_ok = service
        .search(&files_search, &bob, CancellationToken::new())
        .await;
    assert!(matches!(files_ok, WorkspaceResponse::Success { .. }));

    let range = [ReadQueryRange {
        file: "notes.txt".to_owned(),
        start_line: 1,
        end_line: 5,
    }];
    assert!(service.query_reads(&alice, &range).expect("alice")[0].read);
    assert!(!service.query_reads(&bob, &range).expect("bob")[0].read);
    assert!(
        service
            .query_reads_for_session("alice", &range)
            .expect("alice by id")[0]
            .read
    );

    assert_eq!(
        service
            .query_reads(
                &alice,
                &[ReadQueryRange {
                    file: "notes.txt".to_owned(),
                    start_line: 5,
                    end_line: 2,
                }],
            )
            .expect_err("invalid range mapped")
            .kind,
        ErrorKind::PatternInvalid
    );

    service
        .record_reads(
            &bob,
            &[
                RecordedRead {
                    file: "a.txt".to_owned(),
                    start_line: 1,
                    end_line: 2,
                    content_hash: "h1".to_owned(),
                },
                RecordedRead {
                    file: "b.txt".to_owned(),
                    start_line: 1,
                    end_line: 2,
                    content_hash: "h2".to_owned(),
                },
            ],
        )
        .expect("bob reads evict alice");
    let stats = service.read_record_stats().expect("stats");
    assert_eq!(stats.entries, 2);
    assert_eq!(stats.max_entries, 2);
    assert!(!service.query_reads(&alice, &range).expect("evicted")[0].read);

    other_service.shutdown().await.expect("other shutdown");
    service.shutdown().await.expect("shutdown");
}

fn text_hash(text: &str) -> String {
    crate::file_content::FileContent::decode(text.as_bytes().to_vec()).content_hash()
}

fn assert_session_reads(
    service: &WorkspaceService,
    session_id: &str,
    expected: &[(&str, usize, usize, Option<&str>)],
) {
    let ranges: Vec<ReadQueryRange> = expected
        .iter()
        .map(|(file, start_line, end_line, _)| ReadQueryRange {
            file: (*file).to_owned(),
            start_line: *start_line,
            end_line: *end_line,
        })
        .collect();
    let matches = service
        .query_reads_for_session(session_id, &ranges)
        .expect("query session reads");
    for (idx, (matched, (_, _, _, expected_hash))) in matches.iter().zip(expected).enumerate() {
        assert_eq!(
            matched.read,
            expected_hash.is_some(),
            "read mismatch at index {idx}: {matched:?}"
        );
        assert_eq!(
            matched.content_hash.as_deref(),
            *expected_hash,
            "hash mismatch at index {idx}: {matched:?}"
        );
    }
}

#[tokio::test]
async fn read_records_truncated_chunks_imports_and_empty_files() {
    let dir = workspace();
    let long_text: String = (1..=90).map(|i| format!("l{i}\n")).collect();
    let long_hash = text_hash(&long_text);
    let imports_text = format!(
        "use std::fmt;\n\n{}fn target() {{ 1 }}\nfn tail() {{ 2 }}\n",
        "// padding line\n".repeat(32)
    );
    let imports_hash = text_hash(&imports_text);
    std::fs::write(dir.path().join("long.txt"), &long_text).expect("long file");
    std::fs::write(dir.path().join("imports.rs"), &imports_text).expect("imports file");
    std::fs::write(dir.path().join("empty.txt"), b"").expect("empty file");

    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    let session = service.admit_session("alice").expect("session");

    let mut truncated_input = ReadInput::new("long.txt");
    truncated_input.budget = 120;
    let WorkspaceResponse::Success {
        results: truncated_rows,
        ..
    } = service.read(&truncated_input, &session).await
    else {
        panic!("truncated read expected");
    };
    assert!(truncated_rows.truncation().is_some());
    assert_eq!(truncated_rows.rows().len(), 2);
    assert_session_reads(
        &service,
        session.id(),
        &[
            ("long.txt", 1, 32, Some(long_hash.as_str())),
            ("long.txt", 33, 90, None),
        ],
    );

    let mut imports_input = ReadInput::new("imports.rs");
    imports_input.lines = Some(crate::query::ReadRange { start: 35, end: 36 });
    imports_input.surround = crate::query::ReadSurround::Imports;
    assert!(matches!(
        service.read(&imports_input, &session).await,
        WorkspaceResponse::Success { .. }
    ));
    assert_session_reads(
        &service,
        session.id(),
        &[
            ("imports.rs", 1, 1, Some(imports_hash.as_str())),
            ("imports.rs", 35, 36, Some(imports_hash.as_str())),
            ("imports.rs", 10, 20, None),
        ],
    );

    assert!(matches!(
        service.read(&ReadInput::new("empty.txt"), &session).await,
        WorkspaceResponse::Success { .. }
    ));
    assert_session_reads(
        &service,
        session.id(),
        &[
            (
                "empty.txt",
                0,
                0,
                Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
            ),
            ("empty.txt", 1, 1, None),
        ],
    );

    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn read_record_persists_across_restarts_tracks_edits_and_enforces_fifo_bound() {
    let dir = workspace();
    let (a_initial, b_text) = ("alpha\nbeta\n", "b1\nb2\nneedle\nb4\nb5\nb6\n");
    std::fs::write(dir.path().join("a.txt"), a_initial).expect("a.txt");
    std::fs::write(dir.path().join("b.txt"), b_text).expect("b.txt");
    let (h1, hb) = (text_hash(a_initial), text_hash(b_text));

    let service = WorkspaceService::open(options(dir.path()).with_read_record_max_entries(4))
        .await
        .expect("owner");
    let alice = service.admit_session("alice").expect("alice");

    let mut read_a = ReadInput::new("a.txt");
    read_a.lines = Some(crate::query::ReadRange { start: 1, end: 2 });
    assert!(matches!(
        service.read(&read_a, &alice).await,
        WorkspaceResponse::Success { .. }
    ));

    let mut read_b = ReadInput::new("b.txt");
    read_b.lines = Some(crate::query::ReadRange { start: 2, end: 4 });
    assert!(matches!(
        service.read(&read_b, &alice).await,
        WorkspaceResponse::Success { .. }
    ));
    assert_session_reads(
        &service,
        alice.id(),
        &[
            ("b.txt", 2, 4, Some(hb.as_str())),
            ("b.txt", 1, 1, None),
            ("b.txt", 5, 5, None),
        ],
    );

    let mut edit = crate::commands::EditInput::new(crate::commands::EditOp::ReplaceText);
    edit.file = Some("a.txt".into());
    edit.old = Some("alpha".into());
    edit.new = Some("ALPHA".into());
    edit.auto_apply = true;
    let WorkspaceResponse::Success { results, .. } = service.edit(&edit, &alice).await else {
        panic!("edit expected");
    };
    assert!(results.rows()[0].applied);

    let mut read_a_line1 = ReadInput::new("a.txt");
    read_a_line1.lines = Some(crate::query::ReadRange { start: 1, end: 1 });
    assert!(matches!(
        service.read(&read_a_line1, &alice).await,
        WorkspaceResponse::Success { .. }
    ));
    let h2 = text_hash("ALPHA\nbeta\n");
    assert_ne!(h1, h2);
    assert_session_reads(
        &service,
        alice.id(),
        &[
            ("a.txt", 1, 1, Some(h2.as_str())),
            ("a.txt", 1, 2, Some(h1.as_str())),
        ],
    );

    service.shutdown().await.expect("first shutdown");
    let service = WorkspaceService::open(options(dir.path()).with_read_record_max_entries(4))
        .await
        .expect("first reopen");
    assert!(service.read_record_stats().expect("stats 1").entries <= 4);
    assert_session_reads(
        &service,
        "alice",
        &[
            ("a.txt", 1, 1, Some(h2.as_str())),
            ("a.txt", 1, 2, Some(h1.as_str())),
            ("b.txt", 2, 4, Some(hb.as_str())),
            ("b.txt", 1, 1, None),
        ],
    );

    let alice_reopened = service.admit_session("alice").expect("alice reopened");
    for idx in 1..=5 {
        let file = format!("c{idx}.txt");
        std::fs::write(dir.path().join(&file), format!("entry {idx}\n")).expect("extra file");
        assert!(matches!(
            service.read(&ReadInput::new(file), &alice_reopened).await,
            WorkspaceResponse::Success { .. }
        ));
    }

    service.shutdown().await.expect("second shutdown");
    let service = WorkspaceService::open(options(dir.path()).with_read_record_max_entries(4))
        .await
        .expect("second reopen");
    assert_eq!(service.read_record_stats().expect("stats 2").entries, 4);
    let c_hashes: Vec<String> = (1..=5)
        .map(|idx| text_hash(&format!("entry {idx}\n")))
        .collect();
    assert_session_reads(
        &service,
        "alice",
        &[
            ("a.txt", 1, 1, None),
            ("b.txt", 2, 4, None),
            ("c1.txt", 1, 1, None),
            ("c2.txt", 1, 1, Some(c_hashes[1].as_str())),
            ("c3.txt", 1, 1, Some(c_hashes[2].as_str())),
            ("c4.txt", 1, 1, Some(c_hashes[3].as_str())),
            ("c5.txt", 1, 1, Some(c_hashes[4].as_str())),
        ],
    );

    service.shutdown().await.expect("third shutdown");
}

fn changed_file_detail<'a>(
    report: &'a ChangedSymbolsReport,
    path: &str,
) -> &'a crate::changed_symbols::FileSymbolDetail {
    &report
        .files
        .iter()
        .find(|file| file.path == path)
        .unwrap_or_else(|| panic!("missing changed file {path}"))
        .detail
}

#[tokio::test]
async fn changed_symbols_reports_magistr_and_external_edits_retained_and_missing_content() {
    use crate::changed_symbols::{FileLevelReason, FileSymbolDetail, SymbolChangeKind};
    let dir = workspace();
    std::fs::create_dir_all(dir.path().join("src")).expect("src");
    std::fs::write(
        dir.path().join("src/sig.rs"),
        "pub fn alpha(a: i32) -> i32 {\n    a + 1\n}\n\npub fn unchanged() -> i32 {\n    0\n}\n",
    )
    .expect("sig.rs");
    std::fs::write(
        dir.path().join("src/body.rs"),
        "pub fn compute(x: i32) -> i32 {\n    x + 1\n}\n",
    )
    .expect("body.rs");
    std::fs::write(dir.path().join("src/gone.rs"), "pub fn old_helper() {}\n").expect("gone.rs");
    std::fs::write(dir.path().join("README.md"), "# Initial\n").expect("README.md");

    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    let before = service
        .source_snapshot(SelectionPolicy::default())
        .expect("before snapshot");
    service.retain_snapshot(&before).expect("retain before");

    // Magistr edit on unsupported `.md` (worker-free harness; source-language edits run in magistr-cli).
    let session = service.admit_session("editor").expect("session");
    let mut edit_md = EditInput::new(crate::commands::EditOp::ReplaceText);
    edit_md.file = Some("README.md".into());
    edit_md.old = Some("# Initial".into());
    edit_md.new = Some("# Updated".into());
    edit_md.auto_apply = true;
    assert!(matches!(
        service.edit(&edit_md, &session).await,
        WorkspaceResponse::Success { .. }
    ));

    // External edits outside Magistr: signature change, body change + added symbol, deletion, addition.
    std::fs::write(
        dir.path().join("src/sig.rs"),
        "pub fn alpha(a: i32, b: i32) -> i32 {\n    a + 1\n}\n\npub fn unchanged() -> i32 {\n    0\n}\n",
    )
    .expect("edit sig.rs");
    std::fs::write(
        dir.path().join("src/body.rs"),
        "pub fn compute(x: i32) -> i32 {\n    x + 2\n}\n\npub fn added_fn() -> i32 {\n    7\n}\n",
    )
    .expect("edit body.rs");
    std::fs::remove_file(dir.path().join("src/gone.rs")).expect("delete gone.rs");
    std::fs::write(dir.path().join("src/fresh.rs"), "pub fn fresh() {}\n").expect("add fresh.rs");

    let mid = service
        .source_snapshot(SelectionPolicy::default())
        .expect("mid snapshot");
    let report = service
        .changed_symbols(&before, &mid)
        .await
        .expect("changed_symbols before->mid");
    assert_eq!(report.files.len(), 5);
    assert!(matches!(
        changed_file_detail(&report, "README.md"),
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::UnsupportedLanguage,
            ..
        }
    ));
    assert!(matches!(
        changed_file_detail(&report, "src/sig.rs"),
        FileSymbolDetail::Symbols { added, removed, changed, .. }
            if added.is_empty()
                && removed.is_empty()
                && changed.len() == 1
                && changed[0].name == "alpha"
                && changed[0].change == SymbolChangeKind::SignatureChanged
    ));
    assert!(matches!(
        changed_file_detail(&report, "src/body.rs"),
        FileSymbolDetail::Symbols { added, removed, changed, .. }
            if removed.is_empty()
                && added.iter().any(|s| s.name == "added_fn")
                && changed.len() == 1
                && changed[0].name == "compute"
                && changed[0].change == SymbolChangeKind::BodyChanged
    ));
    assert!(matches!(
        changed_file_detail(&report, "src/gone.rs"),
        FileSymbolDetail::Symbols { removed, added, changed, .. }
            if added.is_empty() && changed.is_empty() && removed.len() == 1 && removed[0].name == "old_helper"
    ));
    assert!(matches!(
        changed_file_detail(&report, "src/fresh.rs"),
        FileSymbolDetail::Symbols { added, removed, changed, .. }
            if removed.is_empty() && changed.is_empty() && added.len() == 1 && added[0].name == "fresh"
    ));

    // Unretained `mid` snapshot followed by external write loses earlier content for `src/sig.rs`.
    std::fs::write(
        dir.path().join("src/sig.rs"),
        "pub fn alpha(a: i32, b: i32) -> i32 {\n    a + 99\n}\n\npub fn unchanged() -> i32 {\n    0\n}\n",
    )
    .expect("second external edit");
    let after = service
        .source_snapshot(SelectionPolicy::default())
        .expect("after snapshot");
    let unretained = service
        .changed_symbols(&mid, &after)
        .await
        .expect("changed_symbols mid->after");
    assert_eq!(unretained.files.len(), 1);
    assert_eq!(unretained.files[0].path, "src/sig.rs");
    assert!(matches!(
        unretained.files[0].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingEarlierContent,
            ..
        }
    ));

    service.shutdown().await.expect("shutdown");
}
