use super::*;
use crate::{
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
