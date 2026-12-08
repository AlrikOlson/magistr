use std::path::Path;

use super::*;
use crate::{
    affected_candidates::{CandidateDisposition, CandidateKind},
    commands::{EditInput, EditOp, WriteInput},
    file_content::FileContent,
    follow_up_sync::{ExternalReadInput, FollowUpSyncInput, OutsideChangesInput},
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
            previous_revision: None,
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
            previous_revision: Some(baseline.current_revision.clone()),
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
            previous_revision: Some(after_edit.current_revision.clone()),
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
            previous_revision: Some(before_reread.current_revision.clone()),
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
async fn observe_follow_ups_never_proposes_a_file_the_same_change_wrote() {
    // A cherry-pick or another tool writes a signature change and its caller's
    // update in one interval, outside any session's edits.
    let dir = make_workspace();
    let service = WorkspaceService::open(test_options(dir.path()))
        .await
        .expect("open workspace");
    let baseline = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-a".to_owned(),
            previous_revision: None,
            since_journal_seq: 0,
            initialize_only: true,
            open_probes: Vec::new(),
        })
        .await
        .expect("initialize baseline");
    write_rel(
        dir.path(),
        "src/lib.rs",
        "#[cfg(test)]\n#[path = \"../tests/lib_test.rs\"]\nmod tests;\n\npub fn compute(x: i32, delta: i32) -> i32 {\n    x + delta\n}\n",
    );
    write_rel(
        dir.path(),
        "src/caller.rs",
        "use crate::lib::compute;\n\npub fn run_compute() -> i32 {\n    compute(41, 1)\n}\n",
    );

    let observed = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-a".to_owned(),
            previous_revision: Some(baseline.current_revision.clone()),
            since_journal_seq: baseline.latest_journal_seq,
            initialize_only: false,
            open_probes: Vec::new(),
        })
        .await
        .expect("observe the change");

    assert!(observed.edited_files.is_empty());
    let paths: Vec<&str> = observed
        .candidates
        .iter()
        .map(|c| c.path.as_str())
        .collect();
    assert!(
        !paths.contains(&"src/caller.rs") && !paths.contains(&"src/lib.rs"),
        "files the change wrote are part of it: {paths:?}"
    );
    let untouched_test = observed
        .candidates
        .iter()
        .find(|c| c.path == "tests/lib_test.rs")
        .expect("the untouched paired test is still proposed");
    assert_eq!(untouched_test.disposition, CandidateDisposition::Blocking);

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
            previous_revision: None,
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
            previous_revision: Some(base_b.current_revision.clone()),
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
            previous_revision: Some(obs_b.current_revision.clone()),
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

#[tokio::test]
async fn record_external_read_clamps_ranges_skips_ineligible_files_and_deduplicates_sessions() {
    let dir = make_workspace();
    write_rel(dir.path(), "empty.txt", "");
    std::fs::create_dir_all(dir.path().join("assets")).expect("create assets");
    std::fs::write(dir.path().join("assets/blob.bin"), [0_u8, 159, 146, 150])
        .expect("write binary");
    let service = WorkspaceService::open(test_options(dir.path()))
        .await
        .expect("open workspace");

    let clamped = service
        .record_external_read(&ExternalReadInput {
            session_ids: vec![
                " sess-a ".to_owned(),
                "sess-b".to_owned(),
                "sess-a".to_owned(),
                "   ".to_owned(),
            ],
            path: "src/lib.rs".to_owned(),
            start_line: Some(0),
            end_line: Some(999),
        })
        .expect("record clamped external read");
    assert!(clamped.recorded);
    let entry = clamped.entry.expect("recorded entry");
    assert_eq!(entry.file, "src/lib.rs");
    assert_eq!(entry.start_line, 1);
    assert_eq!(entry.end_line, 7);
    assert!(
        service
            .has_read_file_after_seq("sess-a", 0, "src/lib.rs", Some(&entry.content_hash))
            .expect("query sess-a")
            .is_some()
    );
    assert!(
        service
            .has_read_file_after_seq("sess-b", 0, "src/lib.rs", Some(&entry.content_hash))
            .expect("query sess-b")
            .is_some()
    );

    let inverted = service
        .record_external_read(&ExternalReadInput {
            session_ids: vec!["sess-a".to_owned()],
            path: "notes.txt".to_owned(),
            start_line: Some(5),
            end_line: Some(2),
        })
        .expect("record inverted range");
    assert!(inverted.recorded);
    let inverted_entry = inverted.entry.expect("inverted entry");
    assert_eq!(inverted_entry.start_line, 1);
    assert_eq!(inverted_entry.end_line, 1);

    let empty = service
        .record_external_read(&ExternalReadInput {
            session_ids: vec!["sess-a".to_owned()],
            path: "empty.txt".to_owned(),
            start_line: None,
            end_line: None,
        })
        .expect("record empty file");
    assert!(empty.recorded);
    let empty_entry = empty.entry.expect("empty entry");
    assert_eq!(empty_entry.start_line, 1);
    assert_eq!(empty_entry.end_line, 1);

    for skipped in [
        "missing.rs",
        "../outside.rs",
        ".git/HEAD",
        "assets/blob.bin",
    ] {
        let out = service
            .record_external_read(&ExternalReadInput {
                session_ids: vec!["sess-a".to_owned()],
                path: skipped.to_owned(),
                start_line: None,
                end_line: None,
            })
            .expect("skip ineligible file cleanly");
        assert!(!out.recorded, "expected {skipped} not to record");
        assert!(out.entry.is_none());
    }

    let empty_sessions = service
        .record_external_read(&ExternalReadInput {
            session_ids: vec!["  ".to_owned()],
            path: "src/lib.rs".to_owned(),
            start_line: None,
            end_line: None,
        })
        .expect("skip empty sessions cleanly");
    assert!(!empty_sessions.recorded);
    assert!(empty_sessions.entry.is_none());

    service.shutdown().await.expect("shutdown");
}

async fn apply_replace_text(
    service: &WorkspaceService,
    session: &crate::service::WorkspaceSession,
    file: &str,
    old: &str,
    new: &str,
) {
    let mut edit = EditInput::new(EditOp::ReplaceText);
    edit.file = Some(file.to_owned());
    edit.old = Some(old.to_owned());
    edit.new = Some(new.to_owned());
    edit.auto_apply = true;
    assert!(matches!(
        service.edit(&edit, session).await,
        crate::contracts::WorkspaceResponse::Success { .. }
    ));
}

#[tokio::test]
async fn observe_outside_changes_seeds_and_recovers_turn_cursor() {
    let dir = make_workspace();
    let service = WorkspaceService::open(test_options(dir.path()))
        .await
        .expect("open workspace");
    let cursor_path = service.state_dir().join("turn-cursor.json");
    assert!(cursor_path.is_file(), "open must seed turn-cursor.json");

    let initial = service
        .observe_outside_changes(&OutsideChangesInput::default())
        .await
        .expect("initial observe after open");
    assert!(!initial.initialized_baseline);
    assert!(initial.outside_files.is_empty());
    assert!(initial.candidates.is_empty());

    // Missing, corrupt, or foreign turn-cursor.json re-initializes the baseline cleanly.
    std::fs::remove_file(&cursor_path).expect("remove turn-cursor.json");
    let reseeded = service
        .observe_outside_changes(&OutsideChangesInput::default())
        .await
        .expect("reseed missing cursor");
    assert!(reseeded.initialized_baseline);
    assert!(reseeded.outside_files.is_empty());

    std::fs::write(&cursor_path, "{not-json").expect("corrupt cursor");
    let from_corrupt = service
        .observe_outside_changes(&OutsideChangesInput::default())
        .await
        .expect("reseed corrupt cursor");
    assert!(from_corrupt.initialized_baseline);

    let other_dir = tempfile::tempdir().expect("foreign dir");
    let mut foreign_snapshot = service
        .source_snapshot(SelectionPolicy::default())
        .expect("observe");
    foreign_snapshot.identity.root = other_dir.path().canonicalize().expect("canonical foreign");
    let foreign_cursor = serde_json::json!({
        "snapshot": foreign_snapshot,
        "journal_seq": 0,
    });
    std::fs::write(
        &cursor_path,
        serde_json::to_vec(&foreign_cursor).expect("serialize foreign cursor"),
    )
    .expect("write foreign cursor");
    let from_foreign = service
        .observe_outside_changes(&OutsideChangesInput::default())
        .await
        .expect("reseed foreign cursor");
    assert!(from_foreign.initialized_baseline);

    // Reopening WorkspaceService must NOT overwrite existing turn-cursor.json.
    service.shutdown().await.expect("shutdown before reopen");
    write_rel(dir.path(), "notes.txt", "edited-while-closed\n");
    let reopened = WorkspaceService::open(test_options(dir.path()))
        .await
        .expect("reopen workspace");
    let while_closed = reopened
        .observe_outside_changes(&OutsideChangesInput::default())
        .await
        .expect("observe changes made while closed");
    assert!(!while_closed.initialized_baseline);
    assert_eq!(while_closed.outside_files, vec!["notes.txt".to_owned()]);
    reopened.shutdown().await.expect("final shutdown");
}

#[tokio::test]
async fn an_inline_turn_cursor_moves_its_observation_to_the_archive_and_keeps_observing() {
    let dir = make_workspace();
    let service = WorkspaceService::open(test_options(dir.path()))
        .await
        .expect("open workspace");
    let cursor_path = service.state_dir().join("turn-cursor.json");
    let earlier = service
        .source_snapshot(SelectionPolicy::default())
        .expect("observe");
    let inline = serde_json::json!({ "snapshot": earlier, "journal_seq": 0 });
    std::fs::write(
        &cursor_path,
        serde_json::to_vec(&inline).expect("serialize"),
    )
    .expect("write a cursor in the earlier format");
    write_rel(
        dir.path(),
        "notes.txt",
        "edited-after-the-earlier-cursor
",
    );

    let observed = service
        .observe_outside_changes(&OutsideChangesInput::default())
        .await
        .expect("observe from the earlier cursor");

    assert!(
        !observed.initialized_baseline,
        "the earlier baseline is kept"
    );
    assert_eq!(observed.outside_files, vec!["notes.txt".to_owned()]);
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cursor_path).expect("read cursor"))
            .expect("parse cursor");
    assert!(stored.get("snapshot").is_none(), "{stored}");
    assert_eq!(
        stored["revision"],
        serde_json::json!(observed.current_revision)
    );
    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_follow_up_pass_from_an_observation_no_longer_kept_starts_again_and_says_so() {
    let dir = make_workspace();
    let service = WorkspaceService::open(test_options(dir.path()))
        .await
        .expect("open workspace");
    let missing = "0".repeat(64);
    write_rel(
        dir.path(),
        "notes.txt",
        "changed
",
    );

    let observed = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-a".to_owned(),
            previous_revision: Some(missing.clone()),
            since_journal_seq: 0,
            initialize_only: false,
            open_probes: Vec::new(),
        })
        .await
        .expect("observe from a revision the archive lacks");

    assert!(observed.candidates.is_empty());
    assert!(
        observed.notes.iter().any(|note| note.contains(&missing)),
        "{:?}",
        observed.notes
    );
    let next = service
        .observe_follow_ups(&FollowUpSyncInput {
            session_id: "sess-a".to_owned(),
            previous_revision: Some(observed.current_revision.clone()),
            since_journal_seq: observed.latest_journal_seq,
            initialize_only: false,
            open_probes: Vec::new(),
        })
        .await
        .expect("observe from the new baseline");
    assert!(next.notes.is_empty(), "{:?}", next.notes);
    assert_eq!(next.current_revision, observed.current_revision);
    service.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn observe_outside_changes_ignores_journaled_edits_and_surfaces_outside_edits() {
    let dir = make_workspace();
    let service = WorkspaceService::open(test_options(dir.path()))
        .await
        .expect("open workspace");

    // Journaled edits across sessions are fast-forwarded and never treated as outside edits.
    let sess_a = service.admit_session("sess-a").expect("sess-a");
    let sess_b = service.admit_session("sess-b").expect("sess-b");
    apply_replace_text(&service, &sess_a, "notes.txt", "alpha", "beta").await;
    let mut write_extra = WriteInput::new("extra.txt", "extra\n");
    write_extra.auto_apply = true;
    assert!(matches!(
        service.write(&write_extra, &sess_b).await,
        crate::contracts::WorkspaceResponse::Success { .. }
    ));
    let after_journal = service
        .observe_outside_changes(&OutsideChangesInput::default())
        .await
        .expect("observe after journaled edits");
    assert!(!after_journal.initialized_baseline);
    assert!(after_journal.outside_files.is_empty());
    assert!(after_journal.candidates.is_empty());

    // Outside edits surface in outside_files + candidates (without double-listing outside_files),
    // while simultaneous journaled edits on other files remain ignored.
    apply_replace_text(&service, &sess_a, "notes.txt", "beta", "gamma").await;
    write_rel(
        dir.path(),
        "src/lib.rs",
        "#[cfg(test)]\n#[path = \"../tests/lib_test.rs\"]\nmod tests;\n\npub fn compute(x: i32, delta: i32) -> i32 {\n    x + delta\n}\n",
    );
    write_rel(
        dir.path(),
        "src/caller.rs",
        "use crate::lib::compute;\n\npub fn run_compute() -> i32 {\n    compute(41, 1)\n}\n",
    );

    let after_outside = service
        .observe_outside_changes(&OutsideChangesInput::default())
        .await
        .expect("observe outside edits");
    assert!(!after_outside.initialized_baseline);
    assert_eq!(
        after_outside.outside_files,
        vec!["src/caller.rs".to_owned(), "src/lib.rs".to_owned()]
    );
    assert!(
        after_outside
            .candidates
            .iter()
            .any(|cand| cand.path == "tests/lib_test.rs"),
        "expected tests/lib_test.rs candidate: {:?}",
        after_outside.candidates
    );
    assert!(
        !after_outside
            .candidates
            .iter()
            .any(|cand| cand.path == "src/caller.rs" || cand.path == "src/lib.rs"),
        "outside_files must not be double-listed in candidates: {:?}",
        after_outside.candidates
    );

    // Cursor updated: subsequent observation sees no changes.
    let quiet = service
        .observe_outside_changes(&OutsideChangesInput::default())
        .await
        .expect("observe after cursor advanced");
    assert!(!quiet.initialized_baseline);
    assert!(quiet.outside_files.is_empty());
    assert!(quiet.candidates.is_empty());

    // A journaled edit followed by an outside edit on the same file is detected as outside.
    apply_replace_text(&service, &sess_a, "notes.txt", "gamma", "delta").await;
    write_rel(dir.path(), "notes.txt", "outside-override\n");
    let mixed = service
        .observe_outside_changes(&OutsideChangesInput::default())
        .await
        .expect("observe mixed journal+outside on same file");
    assert_eq!(mixed.outside_files, vec!["notes.txt".to_owned()]);

    service.shutdown().await.expect("shutdown");
}
