use std::path::Path;

use super::*;
use crate::{
    affected_candidates::{CandidateDisposition, CandidateKind},
    commands::{EditInput, EditOp, WriteInput},
    file_content::FileContent,
    follow_up_sync::FollowUpSyncInput,
    journal::{JournalDb, JournalDbOptions, JournalFileChange, JournalFileKind, JournalOpInit},
    query::ReadInput,
    service::{WorkspaceOpenOptions, WorkspaceService},
    snapshot::SelectionPolicy,
};

fn test_options(root: &Path) -> WorkspaceOpenOptions {
    WorkspaceOpenOptions::new(root, "/nonexistent/magistr-worker").with_network_override("0")
}

fn write_rel(root: &Path, rel: &str, content: &str) {
    let target = root.join(rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(target, content).expect("write fixture file");
}

fn make_workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join(".git")).expect("create .git");
    write_rel(
        dir.path(),
        "src/lib.rs",
        "#[cfg(test)]\n#[path = \"../tests/lib_test.rs\"]\nmod tests;\n\npub fn compute(x: i32) -> i32 {\n    x + 1\n}\n",
    );
    write_rel(
        dir.path(),
        "src/caller.rs",
        "use crate::lib::compute;\n\npub fn run_compute() -> i32 {\n    compute(41)\n}\n",
    );
    write_rel(
        dir.path(),
        "tests/lib_test.rs",
        "#[test]\nfn verifies_compute() {}\n",
    );
    write_rel(dir.path(), "notes.txt", "alpha\n");
    dir
}

#[tokio::test]
async fn observe_follow_ups_tracks_candidates_watermarks_and_read_clearances() {
    let dir = make_workspace();
    let service = WorkspaceService::open(test_options(dir.path()))
        .await
        .expect("open workspace");
    let session = service.admit_session("sess-a").expect("admit sess-a");

    // Pre-edit read of sibling test does NOT clear post-edit follow-ups.
    let pre_read = service
        .read(&ReadInput::new("tests/lib_test.rs"), &session)
        .await;
    assert!(matches!(
        pre_read,
        crate::contracts::WorkspaceResponse::Success { .. }
    ));

    let baseline = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-a".to_owned(),
            previous_snapshot: None,
            since_journal_seq: 0,
            initialize_only: true,
            open_probes: Vec::new(),
        })
        .await
        .expect("initialize baseline");
    assert!(baseline.edited_files.is_empty());
    assert!(baseline.candidates.is_empty());
    assert!(baseline.latest_read_seq >= 1);

    // Journaled edit on notes.txt (worker-free) plus external edit on src/lib.rs.
    let mut edit = EditInput::new(EditOp::ReplaceText);
    edit.file = Some("notes.txt".to_owned());
    edit.old = Some("alpha".to_owned());
    edit.new = Some("beta".to_owned());
    edit.auto_apply = true;
    let edit_resp = service.edit(&edit, &session).await;
    assert!(matches!(
        edit_resp,
        crate::contracts::WorkspaceResponse::Success { .. }
    ));
    write_rel(
        dir.path(),
        "src/lib.rs",
        "#[cfg(test)]\n#[path = \"../tests/lib_test.rs\"]\nmod tests;\n\npub fn compute(x: i32, y: i32) -> i32 {\n    x + 1\n}\n",
    );

    let after_edit = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-a".to_owned(),
            previous_snapshot: Some(baseline.current_snapshot.clone()),
            since_journal_seq: baseline.latest_journal_seq,
            initialize_only: false,
            open_probes: Vec::new(),
        })
        .await
        .expect("observe after edit");
    assert_eq!(after_edit.edited_files, vec!["notes.txt".to_owned()]);
    assert!(after_edit.latest_journal_seq > baseline.latest_journal_seq);

    let caller = after_edit
        .candidates
        .iter()
        .find(|c| c.path == "src/caller.rs")
        .expect("caller candidate");
    assert_eq!(caller.disposition, CandidateDisposition::Blocking);
    assert_eq!(caller.kind, CandidateKind::Source);
    assert_eq!(caller.causes[0].symbol.as_deref(), Some("compute"));
    assert_eq!(
        caller.causes[0].symbol_change.as_deref(),
        Some("signature_changed")
    );
    assert_eq!(caller.read_watermark_seq, after_edit.latest_read_seq);
    assert!(caller.target_hash_at_open.is_some());

    let sibling = after_edit
        .candidates
        .iter()
        .find(|c| c.path == "tests/lib_test.rs")
        .expect("sibling test candidate");
    assert_eq!(sibling.disposition, CandidateDisposition::Blocking);
    assert_eq!(sibling.kind, CandidateKind::Test);

    // Probe before re-reading tests/lib_test.rs: pre-edit read must NOT clear it.
    let probes = vec![
        FollowUpSyncProbe {
            path: "src/caller.rs".to_owned(),
            target_hash_at_open: caller.target_hash_at_open.clone(),
            read_watermark_seq: caller.read_watermark_seq,
        },
        FollowUpSyncProbe {
            path: "tests/lib_test.rs".to_owned(),
            target_hash_at_open: sibling.target_hash_at_open.clone(),
            read_watermark_seq: sibling.read_watermark_seq,
        },
    ];
    let before_reread = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-a".to_owned(),
            previous_snapshot: Some(after_edit.current_snapshot.clone()),
            since_journal_seq: after_edit.latest_journal_seq,
            initialize_only: false,
            open_probes: probes.clone(),
        })
        .await
        .expect("probe before reread");
    assert!(before_reread.read_cleared.is_empty());

    // Read tests/lib_test.rs after the watermark: now read_cleared reports it.
    let post_read = service
        .read(&ReadInput::new("tests/lib_test.rs"), &session)
        .await;
    assert!(matches!(
        post_read,
        crate::contracts::WorkspaceResponse::Success { .. }
    ));

    let after_reread = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-a".to_owned(),
            previous_snapshot: Some(before_reread.current_snapshot.clone()),
            since_journal_seq: before_reread.latest_journal_seq,
            initialize_only: false,
            open_probes: probes,
        })
        .await
        .expect("probe after reread");
    assert_eq!(after_reread.read_cleared.len(), 1);
    assert_eq!(after_reread.read_cleared[0].path, "tests/lib_test.rs");
    assert_eq!(
        Some(after_reread.read_cleared[0].resolved_hash.clone()),
        sibling.target_hash_at_open
    );

    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn observe_follow_ups_isolates_foreign_sessions_and_tracks_external_edits() {
    let dir = make_workspace();
    let service = WorkspaceService::open(test_options(dir.path()))
        .await
        .expect("open workspace");
    let sess_a = service.admit_session("sess-a").expect("sess-a");
    let sess_b = service.admit_session("sess-b").expect("sess-b");

    let base_b = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-b".to_owned(),
            previous_snapshot: None,
            since_journal_seq: 0,
            initialize_only: true,
            open_probes: Vec::new(),
        })
        .await
        .expect("baseline b");

    // sess-a modifies notes.txt and creates docs/extra.md (both worker-free journal ops).
    let mut edit_a = EditInput::new(EditOp::ReplaceText);
    edit_a.file = Some("notes.txt".to_owned());
    edit_a.old = Some("alpha".to_owned());
    edit_a.new = Some("gamma".to_owned());
    edit_a.auto_apply = true;
    assert!(matches!(
        service.edit(&edit_a, &sess_a).await,
        crate::contracts::WorkspaceResponse::Success { .. }
    ));

    let write_a = WriteInput::new("docs/extra.md", "# Extra\n");
    assert!(matches!(
        service.write(&write_a, &sess_a).await,
        crate::contracts::WorkspaceResponse::Success { .. }
    ));

    // sess-b observes: sess-a's edits are completely ignored for sess-b!
    let obs_b = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-b".to_owned(),
            previous_snapshot: Some(base_b.current_snapshot.clone()),
            since_journal_seq: base_b.latest_journal_seq,
            initialize_only: false,
            open_probes: Vec::new(),
        })
        .await
        .expect("observe b after sess-a edits");
    assert!(obs_b.edited_files.is_empty());
    assert!(obs_b.candidates.is_empty());

    // sess-b writes notes_b.txt then an external edit modifies src/lib.rs.
    let write_b = WriteInput::new("notes_b.txt", "from b\n");
    assert!(matches!(
        service.write(&write_b, &sess_b).await,
        crate::contracts::WorkspaceResponse::Success { .. }
    ));
    write_rel(
        dir.path(),
        "src/lib.rs",
        "#[cfg(test)]\n#[path = \"../tests/lib_test.rs\"]\nmod tests;\n\npub fn compute(x: i32, z: i32) -> i32 {\n    x + 1\n}\n",
    );

    let obs_b2 = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-b".to_owned(),
            previous_snapshot: Some(obs_b.current_snapshot.clone()),
            since_journal_seq: obs_b.latest_journal_seq,
            initialize_only: false,
            open_probes: Vec::new(),
        })
        .await
        .expect("observe b after own + external edit");
    assert_eq!(obs_b2.edited_files, vec!["notes_b.txt".to_owned()]);
    assert!(
        obs_b2.candidates.iter().any(|c| c.path == "src/caller.rs"),
        "external edit to src/lib.rs must still surface src/caller.rs: {:?}",
        obs_b2.candidates
    );

    service.shutdown().await.expect("shutdown");
}

#[test]
fn compute_effective_before_skips_exclusive_foreign_ops_and_keeps_mixed_or_deleted() {
    let dir = make_workspace();
    let before = crate::snapshot::SourceSnapshot::capture(dir.path(), SelectionPolicy::default())
        .expect("before");

    let mut journal = JournalDb::open(JournalDbOptions::new(
        dir.path().join(".magistr/workspace/journal.db"),
    ))
    .expect("open journal");

    let foreign_lib_before =
        FileContent::Text(std::fs::read_to_string(dir.path().join("src/lib.rs")).unwrap());
    let foreign_lib_after =
        FileContent::Text("pub fn compute(x: i32, y: i32) -> i32 { x }\n".to_owned());
    std::fs::write(dir.path().join("src/lib.rs"), foreign_lib_after.as_bytes()).unwrap();

    let mixed_caller_before =
        FileContent::Text(std::fs::read_to_string(dir.path().join("src/caller.rs")).unwrap());
    let mixed_caller_mid = FileContent::Text("pub fn run_compute() -> i32 { 1 }\n".to_owned());
    let mixed_caller_after = FileContent::Text("pub fn run_compute() -> i32 { 2 }\n".to_owned());
    std::fs::write(
        dir.path().join("src/caller.rs"),
        mixed_caller_after.as_bytes(),
    )
    .unwrap();

    let deleted_notes =
        FileContent::Text(std::fs::read_to_string(dir.path().join("notes.txt")).unwrap());
    std::fs::remove_file(dir.path().join("notes.txt")).unwrap();

    journal
        .append(&JournalOpInit {
            tool: "edit".to_owned(),
            args_hash: "h1".to_owned(),
            session_id: "sess-a".to_owned(),
            files: vec![
                JournalFileChange {
                    kind: JournalFileKind::Write,
                    path: "src/lib.rs".to_owned(),
                    before: foreign_lib_before,
                    after: foreign_lib_after,
                },
                JournalFileChange {
                    kind: JournalFileKind::Write,
                    path: "src/caller.rs".to_owned(),
                    before: mixed_caller_before,
                    after: mixed_caller_mid.clone(),
                },
                JournalFileChange {
                    kind: JournalFileKind::Delete,
                    path: "notes.txt".to_owned(),
                    before: deleted_notes,
                    after: FileContent::Binary(vec![]),
                },
            ],
            undo_of: None,
        })
        .expect("append sess-a");

    journal
        .append(&JournalOpInit {
            tool: "edit".to_owned(),
            args_hash: "h2".to_owned(),
            session_id: "sess-b".to_owned(),
            files: vec![JournalFileChange {
                kind: JournalFileKind::Write,
                path: "src/caller.rs".to_owned(),
                before: mixed_caller_mid,
                after: mixed_caller_after,
            }],
            undo_of: None,
        })
        .expect("append sess-b");

    let current = crate::snapshot::SourceSnapshot::capture(dir.path(), SelectionPolicy::default())
        .expect("current");
    let (_, entries) = collect_journal_since(&journal, 0).expect("collect");

    let effective = compute_effective_before(&before, &current, &entries, "sess-b");
    let changes: Vec<String> = effective
        .manifest
        .changes_to(&current.manifest)
        .into_iter()
        .map(|c| c.path)
        .collect();
    assert_eq!(changes, vec!["src/caller.rs".to_owned()]);
}

#[test]
fn collect_journal_since_paginates_past_1000_operations() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut journal = JournalDb::open(JournalDbOptions::new(dir.path().join("journal.db")))
        .expect("open journal");
    let mut last_seq = 0_u64;
    for idx in 0..1050 {
        let res = journal
            .append(&JournalOpInit {
                tool: "edit".to_owned(),
                args_hash: format!("args-{idx}"),
                session_id: "sess-1".to_owned(),
                files: vec![JournalFileChange {
                    kind: JournalFileKind::Write,
                    path: "src/a.rs".to_owned(),
                    before: FileContent::Text(format!("v{idx}\n")),
                    after: FileContent::Text(format!("v{}\n", idx + 1)),
                }],
                undo_of: None,
            })
            .expect("append op");
        last_seq = u64::try_from(res.op.seq).expect("positive seq");
    }

    let (latest, entries) =
        collect_journal_since(&journal, 0).expect("collect >1000 journal entries");
    assert_eq!(entries.len(), 1050);
    assert_eq!(latest, last_seq);
    assert_eq!(entries[0].op.seq, 1);
    assert_eq!(entries.last().expect("last").op.seq as u64, last_seq);
}

#[test]
fn observe_follow_ups_handles_selection_policy_snapshot_identity() {
    let dir = make_workspace();
    let snap = crate::snapshot::SourceSnapshot::capture(dir.path(), SelectionPolicy::default())
        .expect("capture");
    assert!(snap.manifest.entries.contains_key("src/lib.rs"));
}
