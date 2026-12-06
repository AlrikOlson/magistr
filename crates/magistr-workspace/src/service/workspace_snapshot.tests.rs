use super::*;
use crate::{
    affected_candidates::{
        AffectedCandidatesOptions, BoundKind, CandidateConfidence, CandidateDisposition,
        CandidateKind,
    },
    changed_symbols::{FileLevelReason, FileSymbolDetail, SymbolChangeKind},
    commands::{EditInput, EditOp},
    contracts::ErrorKind,
    file_content::FileContent,
    snapshot::{ChangeKind, MutationStatus, SelectionPolicy, SnapshotError, SnapshotValidation},
};

fn options(root: &Path) -> WorkspaceOpenOptions {
    WorkspaceOpenOptions::new(root, "/nonexistent/magistr-worker").with_network_override("0")
}

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("workspace");
    std::fs::create_dir_all(dir.path().join(".git")).expect("repository marker");
    std::fs::write(dir.path().join("notes.txt"), "alpha\n").expect("source");
    dir
}

#[tokio::test]
async fn a_live_mutation_invalidates_an_earlier_snapshot_and_its_receipt_is_applied() {
    let dir = workspace();
    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    let before = service
        .source_snapshot(SelectionPolicy::default())
        .expect("capture before the check");
    assert_eq!(before.identity, service.identity());
    assert_eq!(before.identity.generation, Some(service.generation().get()));
    assert!(before.manifest.entries.contains_key("notes.txt"));
    assert!(
        service
            .validate_snapshot(&before)
            .expect("fresh")
            .is_unchanged()
    );

    let session = service.new_session().expect("session");
    let mut input = EditInput::new(EditOp::ReplaceText);
    input.file = Some("notes.txt".into());
    input.old = Some("alpha".into());
    input.new = Some("beta".into());
    input.auto_apply = true;
    let seq = match service.edit(&input, &session).await {
        WorkspaceResponse::Success { results, .. } => {
            let rows = results.rows();
            assert_eq!(rows.len(), 1);
            assert!(rows[0].applied);
            rows[0].journal_seq.expect("journaled")
        }
        WorkspaceResponse::Failure { error, notes, .. } => {
            panic!("edit refused: {} {:?}", error.message, notes)
        }
    };

    match service
        .validate_snapshot(&before)
        .expect("validate after the write")
    {
        SnapshotValidation::Changed(changes) => {
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].path, "notes.txt");
            assert_eq!(changes[0].kind, ChangeKind::Modified);
        }
        SnapshotValidation::Unchanged => panic!("the owner's own write must be observed"),
    }
    let receipt = service
        .mutation_receipt(seq)
        .await
        .expect("read")
        .expect("exists");
    assert_eq!(receipt.status, MutationStatus::Applied);
    assert_eq!(receipt.generation, Some(service.generation().get()));
    assert_eq!(receipt.session_id, session.id());
    assert!(receipt.revision.is_some());
    assert_eq!(receipt.files[0].path, "notes.txt");
    assert_eq!(
        receipt.files[0].after_hash,
        FileContent::Text("beta\n".into()).content_hash()
    );
    let after = service
        .source_snapshot(SelectionPolicy::default())
        .expect("capture after the write");
    assert_eq!(
        after.manifest.entries["notes.txt"].digest,
        receipt.files[0].after_hash
    );
    assert_ne!(before.revision(), after.revision());
    assert!(
        service
            .mutation_receipt(seq + 100)
            .await
            .expect("read")
            .is_none()
    );
    service.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn the_service_refuses_a_snapshot_of_another_workspace() {
    let dir = workspace();
    let other = workspace();
    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    let foreign =
        crate::snapshot::SourceSnapshot::capture(other.path(), SelectionPolicy::default())
            .expect("other workspace");
    let refused = service
        .validate_snapshot(&foreign)
        .expect_err("another checkout never substitutes");
    assert!(
        matches!(refused, SnapshotError::ForeignWorkspace { .. }),
        "{refused}"
    );
    let retain_refused = service
        .retain_snapshot(&foreign)
        .expect_err("foreign retain refused");
    assert_eq!(retain_refused.kind, ErrorKind::PathOutsideWorkspace);
    let own = service
        .source_snapshot(SelectionPolicy::default())
        .expect("own snapshot");
    let diff_refused = service
        .changed_symbols(&foreign, &own)
        .await
        .expect_err("foreign diff refused");
    assert_eq!(diff_refused.kind, ErrorKind::PathOutsideWorkspace);
    let diff_after_refused = service
        .changed_symbols(&own, &foreign)
        .await
        .expect_err("foreign after diff refused");
    assert_eq!(diff_after_refused.kind, ErrorKind::PathOutsideWorkspace);
    service.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn changed_symbols_uses_retained_blobs_journal_history_and_reports_missing_content() {
    let dir = workspace();
    std::fs::create_dir_all(dir.path().join("src")).expect("src");
    std::fs::write(
        dir.path().join("src/retained.rs"),
        "pub fn alpha() -> i32 { 1 }\n",
    )
    .expect("retained");
    std::fs::write(dir.path().join("src/removed.rs"), "pub fn old_fn() {}\n").expect("removed");
    std::fs::write(
        dir.path().join("src/unretained.rs"),
        "pub fn beta() -> i32 { 1 }\n",
    )
    .expect("unretained");

    let service = WorkspaceService::open(options(dir.path()))
        .await
        .expect("owner");
    let before = service
        .source_snapshot(SelectionPolicy::default())
        .expect("before");
    service.retain_snapshot(&before).expect("retain before");

    std::fs::write(
        dir.path().join("src/retained.rs"),
        "pub fn alpha(x: i32) -> i32 { x + 2 }\n",
    )
    .expect("edit retained");
    std::fs::remove_file(dir.path().join("src/removed.rs")).expect("delete removed");

    let mid = service
        .source_snapshot(SelectionPolicy::default())
        .expect("mid");
    let report_retained = service
        .changed_symbols(&before, &mid)
        .await
        .expect("diff before->mid");
    assert_eq!(report_retained.files.len(), 2);
    assert!(matches!(
        &report_retained.files[0].detail,
        FileSymbolDetail::Symbols { removed, .. } if removed.len() == 1 && removed[0].name == "old_fn"
    ));
    assert!(matches!(
        &report_retained.files[1].detail,
        FileSymbolDetail::Symbols { changed, .. }
            if changed.len() == 1 && changed[0].change == SymbolChangeKind::SignatureAndBodyChanged
    ));

    let session = service.new_session().expect("session");
    {
        use crate::journal::{JournalFileChange, JournalFileKind, JournalOpInit};
        let mut journal = service.journal.lock().await;
        journal
            .append(&JournalOpInit {
                tool: "edit".into(),
                args_hash: "args".into(),
                session_id: session.id().into(),
                files: vec![JournalFileChange {
                    kind: JournalFileKind::Write,
                    path: "src/unretained.rs".into(),
                    before: FileContent::Text("pub fn beta() -> i32 { 1 }\n".into()),
                    after: FileContent::Text("pub fn beta() -> i32 { 9 }\n".into()),
                }],
                undo_of: None,
            })
            .expect("journal append");
    }
    std::fs::write(
        dir.path().join("src/unretained.rs"),
        "pub fn beta() -> i32 { 9 }\n",
    )
    .expect("edit unretained");
    std::fs::write(
        dir.path().join("src/retained.rs"),
        "pub fn alpha(x: i32) -> i32 { x + 3 }\n",
    )
    .expect("external drift");

    let after = service
        .source_snapshot(SelectionPolicy::default())
        .expect("after");
    let report_after = service
        .changed_symbols(&mid, &after)
        .await
        .expect("diff mid->after");
    assert_eq!(report_after.files.len(), 2);
    assert_eq!(report_after.files[0].path, "src/retained.rs");
    assert!(matches!(
        &report_after.files[0].detail,
        FileSymbolDetail::FileLevel {
            reason: FileLevelReason::MissingEarlierContent,
            ..
        }
    ));
    assert_eq!(report_after.files[1].path, "src/unretained.rs");
    assert!(matches!(
        &report_after.files[1].detail,
        FileSymbolDetail::Symbols { changed, .. }
            if changed.len() == 1 && changed[0].name == "beta" && changed[0].change == SymbolChangeKind::BodyChanged
    ));

    // Retain `after`, delete files from disk, and verify identical/retained diffs still succeed.
    service.retain_snapshot(&after).expect("retain after");
    std::fs::remove_file(dir.path().join("src/retained.rs")).expect("rm retained");
    std::fs::remove_file(dir.path().join("src/unretained.rs")).expect("rm unretained");

    let report_from_blobs = service
        .changed_symbols(&before, &after)
        .await
        .expect("diff before->after via retained blobs");
    assert_eq!(report_from_blobs.files.len(), 3);
    let empty_report = service
        .changed_symbols(&after, &after)
        .await
        .expect("identical snapshots");
    assert!(empty_report.files.is_empty());

    service.shutdown().await.expect("clean shutdown");
}

fn write_file_rel(root: &Path, rel: &str, content: &str) {
    let target = root.join(rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).expect("parent dir");
    }
    std::fs::write(target, content).expect("write fixture file");
}

fn seed_affected_candidate_fixture(root: &Path) {
    write_file_rel(
        root,
        "src/lib.rs",
        "#[cfg(test)]\n#[path = \"../tests/lib_test.rs\"]\nmod tests;\n\npub fn unique_sig(a: i32) -> i32 {\n    a + 1\n}\n\npub fn unique_body(a: i32) -> i32 {\n    a + 2\n}\n\npub fn rare_ambig() -> i32 {\n    1\n}\n\npub fn common_ambig() -> i32 {\n    1\n}\n",
    );
    write_file_rel(
        root,
        "src/other_defs.rs",
        "pub fn rare_ambig() -> i32 {\n    2\n}\n\npub fn common_ambig() -> i32 {\n    2\n}\n",
    );
    write_file_rel(
        root,
        "src/caller.rs",
        "use crate::lib::{unique_body, unique_sig};\n\npub fn call_both() -> i32 {\n    unique_sig(1) + unique_body(2)\n}\n",
    );
    write_file_rel(root, "tests/lib_test.rs", "#[test]\nfn checks_lib() {}\n");
    write_file_rel(
        root,
        "src/rare_user.rs",
        "pub fn use_rare() -> i32 {\n    rare_ambig()\n}\n",
    );
    for name in ["src/common_a.rs", "src/common_b.rs", "src/common_c.rs"] {
        write_file_rel(
            root,
            name,
            "pub fn use_common() -> i32 {\n    common_ambig()\n}\n",
        );
    }
}

#[tokio::test]
async fn affected_candidates_cold_fallback_splits_blocking_and_shown_with_locations_and_rarity_ranking()
 {
    let dir = workspace();
    let root = dir.path();
    write_file_rel(
        root,
        "docs/guide.md",
        "# Guide\n\nCalls `unique_sig` and `unique_body`.\n",
    );
    seed_affected_candidate_fixture(root);

    let service = WorkspaceService::open(options(root)).await.expect("owner");
    assert_eq!(service.index_status().tier, 0);

    let before = service
        .source_snapshot(SelectionPolicy::default())
        .expect("before");
    service.retain_snapshot(&before).expect("retain before");

    write_file_rel(
        root,
        "src/lib.rs",
        "#[cfg(test)]\n#[path = \"../tests/lib_test.rs\"]\nmod tests;\n\npub fn unique_sig(a: i32, b: i32) -> i32 {\n    a + 1\n}\n\npub fn unique_body(a: i32) -> i32 {\n    a + 2\n}\n\npub fn rare_ambig() -> i32 {\n    10\n}\n\npub fn common_ambig() -> i32 {\n    20\n}\n",
    );
    let after = service
        .source_snapshot(SelectionPolicy::default())
        .expect("after");

    let report = service
        .affected_candidates(&before, &after)
        .await
        .expect("affected_candidates");
    assert_eq!(service.index_status().tier, 0);
    assert!(!report.truncated);
    assert!(report.bounds_reached.is_empty());
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.contains("scanned directly")),
        "worker-free harness at tier 0 must use cold fallback: {:?}",
        report.notes
    );

    let blocking_paths: Vec<&str> = report.blocking.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(
        blocking_paths,
        vec!["tests/lib_test.rs", "src/caller.rs", "docs/guide.md"]
    );
    let test_cand = &report.blocking[0];
    assert_eq!(test_cand.kind, CandidateKind::Test);
    assert!(test_cand.sibling_test);
    assert_eq!(test_cand.confidence, CandidateConfidence::High);
    assert_eq!(test_cand.cause.source_path, "src/lib.rs");
    assert_eq!(
        test_cand.cause.source_hash.as_deref(),
        Some(after.manifest.entries["src/lib.rs"].digest.as_str())
    );

    let caller_cand = &report.blocking[1];
    assert_eq!(caller_cand.kind, CandidateKind::Source);
    assert_eq!(caller_cand.confidence, CandidateConfidence::High);
    assert_eq!(caller_cand.cause.source_path, "src/lib.rs");
    assert_eq!(caller_cand.cause.symbol.as_deref(), Some("unique_sig"));
    assert_eq!(
        caller_cand.cause.symbol_change,
        Some(SymbolChangeKind::SignatureChanged)
    );
    assert_eq!(caller_cand.location.line, Some(1));
    assert_eq!(caller_cand.location.column, Some(31));
    assert_eq!(
        caller_cand.location.excerpt.as_deref(),
        Some("use crate::lib::{unique_body, unique_sig};")
    );

    let doc_cand = &report.blocking[2];
    assert_eq!(doc_cand.kind, CandidateKind::Doc);
    assert_eq!(doc_cand.confidence, CandidateConfidence::Medium);
    assert_eq!(doc_cand.cause.symbol.as_deref(), Some("unique_sig"));
    assert_eq!(doc_cand.location.line, Some(3));
    assert_eq!(doc_cand.location.column, Some(8));
    assert_eq!(
        doc_cand.location.excerpt.as_deref(),
        Some("Calls `unique_sig` and `unique_body`.")
    );

    let shown_paths: Vec<&str> = report.shown.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(
        shown_paths,
        vec![
            "src/other_defs.rs",
            "src/rare_user.rs",
            "src/common_a.rs",
            "src/common_b.rs",
            "src/common_c.rs"
        ]
    );
    assert_eq!(report.shown[0].disposition, CandidateDisposition::Shown);
    assert_eq!(report.shown[0].confidence, CandidateConfidence::Low);
    assert_eq!(report.shown[0].definition_count, Some(2));
    assert_eq!(report.shown[0].mention_file_count, Some(2));
    assert_eq!(report.shown[1].mention_file_count, Some(2));
    assert_eq!(report.shown[2].mention_file_count, Some(4));

    service.retain_snapshot(&after).expect("retain after");
    write_file_rel(
        root,
        "src/lib.rs",
        "#[cfg(test)]\n#[path = \"../tests/lib_test.rs\"]\nmod tests;\n\npub fn unique_sig(a: i32, b: i32) -> i32 {\n    a + 1\n}\n\npub fn unique_body(a: i32) -> i32 {\n    a + 99\n}\n\npub fn rare_ambig() -> i32 {\n    10\n}\n\npub fn common_ambig() -> i32 {\n    20\n}\n",
    );
    let after_body = service
        .source_snapshot(SelectionPolicy::default())
        .expect("after body");
    let body_report = service
        .affected_candidates(&after, &after_body)
        .await
        .expect("body report");
    let body_caller = body_report
        .blocking
        .iter()
        .find(|c| c.path == "src/caller.rs")
        .expect("body caller");
    assert_eq!(body_caller.cause.symbol.as_deref(), Some("unique_body"));
    assert_eq!(
        body_caller.cause.symbol_change,
        Some(SymbolChangeKind::BodyChanged)
    );

    service.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn affected_candidates_with_options_records_explicit_bounds_and_truncation() {
    let dir = workspace();
    let root = dir.path();
    write_file_rel(
        root,
        "src/lib.rs",
        "pub fn fanout_fn(x: i32) -> i32 {\n    x\n}\n",
    );
    for idx in 1..=3 {
        write_file_rel(
            root,
            &format!("src/c{idx}.rs"),
            "pub fn use_fanout() -> i32 {\n    fanout_fn(1)\n}\n",
        );
    }

    let service = WorkspaceService::open(options(root)).await.expect("owner");
    let before = service
        .source_snapshot(SelectionPolicy::default())
        .expect("before");
    service.retain_snapshot(&before).expect("retain before");

    write_file_rel(
        root,
        "src/lib.rs",
        "pub fn fanout_fn(x: i32, y: i32) -> i32 {\n    x + y\n}\n",
    );
    let after = service
        .source_snapshot(SelectionPolicy::default())
        .expect("after");

    let tight = AffectedCandidatesOptions {
        max_blocking_mention_files: 1,
        max_shown_candidates: 2,
        ..AffectedCandidatesOptions::default()
    };
    let report = service
        .affected_candidates_with_options(&before, &after, &tight)
        .await
        .expect("bounded report");
    assert!(report.truncated);
    assert!(report.blocking.is_empty());
    assert_eq!(report.shown.len(), 2);
    assert!(
        report
            .bounds_reached
            .iter()
            .any(|bound| bound.kind == BoundKind::BlockingMentionFanout)
    );
    assert!(
        report
            .bounds_reached
            .iter()
            .any(|bound| bound.kind == BoundKind::ShownCandidates)
    );

    service.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn affected_candidates_refuses_while_initial_index_is_warming_at_generation_zero() {
    let dir = workspace();
    let root = dir.path();
    for i in 0..260 {
        write_file_rel(
            root,
            &format!("src/f_{i:03}.rs"),
            &format!("pub fn fn_{i:03}() -> i32 {{ {i} }}\n"),
        );
    }

    let mut flags = serde_json::Map::new();
    flags.insert("watcher.mode".into(), Value::String("off".into()));
    let worker_opts = crate::worker::WorkerOptions {
        backoff: vec![std::time::Duration::from_millis(10)],
        ..crate::worker::WorkerOptions::default()
    };
    let service = WorkspaceService::open(
        options(root)
            .with_worker_options(worker_opts)
            .with_session_flags(flags),
    )
    .await
    .expect("owner");

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let status = service.index_status();
            if status.freshness == Freshness::Warming {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("index enters warming");
    assert_eq!(service.index_status().generation, 0);

    let before = service
        .source_snapshot(SelectionPolicy::default())
        .expect("before");
    service.retain_snapshot(&before).expect("retain before");

    write_file_rel(
        root,
        "docs/note.md",
        "# Note\n\nAdded during initial build.\n",
    );
    let after = service
        .source_snapshot(SelectionPolicy::default())
        .expect("after");

    let err = service
        .affected_candidates(&before, &after)
        .await
        .expect_err("warming index at generation 0 over >256 files must refuse");
    assert_eq!(err.kind, ErrorKind::IndexUnavailable);
    assert_eq!(service.index_status().generation, 0);

    service.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn affected_candidates_with_zero_and_small_rarity_probe_limit_report_bounds() {
    let dir = workspace();
    let root = dir.path();
    write_file_rel(
        root,
        "src/lib.rs",
        "pub fn unique_changed(x: i32) -> i32 {\n    x + 1\n}\n\npub fn shared_multi() -> i32 {\n    1\n}\n",
    );
    write_file_rel(
        root,
        "src/other_def.rs",
        "pub fn shared_multi() -> i32 {\n    2\n}\n",
    );
    write_file_rel(
        root,
        "src/caller_unique.rs",
        "pub fn call_unique() -> i32 {\n    unique_changed(1)\n}\n",
    );
    write_file_rel(
        root,
        "src/caller_a.rs",
        "pub fn call_a() -> i32 {\n    shared_multi()\n}\n",
    );
    write_file_rel(
        root,
        "src/caller_b.rs",
        "pub fn call_b() -> i32 {\n    shared_multi()\n}\n",
    );

    let service = WorkspaceService::open(options(root)).await.expect("owner");
    let before = service
        .source_snapshot(SelectionPolicy::default())
        .expect("before");
    service.retain_snapshot(&before).expect("retain before");

    write_file_rel(
        root,
        "src/lib.rs",
        "pub fn unique_changed(x: i32, y: i32) -> i32 {\n    x + y\n}\n\npub fn shared_multi() -> i32 {\n    1\n}\n",
    );
    let after_unique = service
        .source_snapshot(SelectionPolicy::default())
        .expect("after unique");

    let zero_probe = AffectedCandidatesOptions {
        max_rarity_probe_files: 0,
        max_candidate_files_per_symbol: 200,
        ..AffectedCandidatesOptions::default()
    };
    let zero_report = service
        .affected_candidates_with_options(&before, &after_unique, &zero_probe)
        .await
        .expect("zero probe report");
    assert!(zero_report.truncated);
    assert!(zero_report.blocking.is_empty());
    let zero_bound = zero_report
        .bounds_reached
        .iter()
        .find(|bound| bound.kind == BoundKind::CandidateFilesPerSymbol)
        .expect("CandidateFilesPerSymbol bound for max_rarity_probe_files = 0");
    assert_eq!(zero_bound.limit, 0);
    assert_eq!(zero_bound.kept, 0);
    assert_eq!(zero_bound.omitted, None);
    assert_eq!(zero_bound.subject.as_deref(), Some("unique_changed"));

    service
        .retain_snapshot(&after_unique)
        .expect("retain after_unique");
    write_file_rel(
        root,
        "src/lib.rs",
        "pub fn unique_changed(x: i32, y: i32) -> i32 {\n    x + y\n}\n\npub fn shared_multi() -> i32 {\n    10\n}\n",
    );
    let after_multi = service
        .source_snapshot(SelectionPolicy::default())
        .expect("after multi");

    let small_probe = AffectedCandidatesOptions {
        max_rarity_probe_files: 1,
        max_candidate_files_per_symbol: 200,
        ..AffectedCandidatesOptions::default()
    };
    let multi_report = service
        .affected_candidates_with_options(&after_unique, &after_multi, &small_probe)
        .await
        .expect("small probe report");
    assert!(multi_report.truncated);
    let multi_bound = multi_report
        .bounds_reached
        .iter()
        .find(|bound| bound.kind == BoundKind::CandidateFilesPerSymbol)
        .expect("CandidateFilesPerSymbol bound for multi-def symbol at max_rarity_probe_files = 1");
    assert_eq!(multi_bound.limit, 1);
    assert!(multi_bound.kept <= 1);
    assert_eq!(multi_bound.omitted, None);
    assert_eq!(multi_bound.subject.as_deref(), Some("shared_multi"));

    service.shutdown().await.expect("clean shutdown");
}
