use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use magistr_workflow::decision::DecisionService;
use magistr_workflow::decision::application::DecisionUseCases;
use magistr_workflow::decision::config::DecisionConfig;
use magistr_workflow::decision::engine::core::ReasoningServer;
use magistr_workflow::mcp::UnifiedService;
use magistr_workflow::plan::application::{PlanUseCases, TaskDraft};
use magistr_workflow::plan::domain::TaskStatus;
use magistr_workflow::plan::{PlanEngine, PlanService};
use magistr_workflow::request::{RequestEngine, RequestService};
use magistr_workflow::run::application::{
    ApplyFollowUpSync, CheckContract, CheckExecution, CheckOutcome, CheckRequest,
    CompletionRefusal, EvidencePort, FollowUpPort, FollowUpProbeSnapshot, IncomingFollowUp,
    ReadClearedFile, RunUseCases, SourceFreshness, SourceObservation, SourceWitness,
};
use magistr_workflow::run::domain::check::CheckType;
use magistr_workflow::run::domain::follow_up::{
    FollowUpCause, FollowUpConfidence, FollowUpDisposition, FollowUpKind, FollowUpLocation,
    FollowUpStatus, StepFollowUp,
};
use magistr_workflow::run::domain::step::StepType;
use magistr_workflow::run::engine::RunEngine;
use magistr_workflow::run::persistence::{Persistence, PersistenceConfig};
fn paths(items: &[&str]) -> Vec<String> {
    items.iter().map(|path| (*path).to_owned()).collect()
}

use magistr_workflow::run::{
    DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES, DEFAULT_EDIT_FOLLOW_UP_MAX_ITEMS, FollowUpCursor, RunService,
    format_edit_follow_ups, format_open_follow_up_count_line, format_outside_changes_message,
};
use rmcp::model::{
    CallToolRequestParams, ClientRequest, CustomRequest, ErrorCode, RequestMetaObject, ServerResult,
};
use rmcp::service::{PeerRequestOptions, RoleClient, RunningService};
use rmcp::{ClientHandler, ServiceError, ServiceExt};
use serde_json::{Value, json};

struct FixedWitness;

impl SourceWitness for FixedWitness {
    fn observation(&self) -> SourceObservation {
        SourceObservation {
            inputs: Vec::new(),
            execution_digest: String::new(),
            workspace_root: "/w".into(),
            workspace_generation: None,
            scheme: "test/1".into(),
            policy_digest: "p".into(),
            revision: "r1".into(),
            source_digest: "r1".into(),
            config_digest: "c".into(),
            consistency: "optimistic".into(),
            captured_at_ms: 0,
        }
    }

    fn validate(&self) -> Result<SourceFreshness, String> {
        Ok(SourceFreshness::Unchanged)
    }
}

struct FixedEvidence;

impl EvidencePort for FixedEvidence {
    fn observe(&self) -> Result<Box<dyn SourceWitness>, String> {
        Ok(Box::new(FixedWitness))
    }

    fn required_checks(&self) -> Result<Vec<CheckContract>, String> {
        Ok(vec![CheckContract {
            name: "test".into(),
            command: "cargo test".into(),
            check_type: CheckType::Test,
        }])
    }
}

struct StubFollowUpPort {
    sync: Mutex<Option<ApplyFollowUpSync>>,
    seen_probes: Mutex<Vec<FollowUpProbeSnapshot>>,
}

impl StubFollowUpPort {
    fn with_sync(sync: ApplyFollowUpSync) -> Self {
        Self {
            sync: Mutex::new(Some(sync)),
            seen_probes: Mutex::new(Vec::new()),
        }
    }
}

impl FollowUpPort for StubFollowUpPort {
    fn sync_for_session(
        &self,
        _session_id: Option<&str>,
        probe: &FollowUpProbeSnapshot,
    ) -> Result<ApplyFollowUpSync, String> {
        self.seen_probes.lock().unwrap().push(probe.clone());
        Ok(self.sync.lock().unwrap().take().unwrap_or_default())
    }
}

#[derive(Clone)]
struct TestClient;
impl ClientHandler for TestClient {}

fn candidate(
    path: &str,
    disposition: FollowUpDisposition,
    source_hash: &str,
    target_hash: Option<&str>,
    line: Option<u64>,
) -> IncomingFollowUp {
    IncomingFollowUp {
        path: path.to_owned(),
        kind: FollowUpKind::Source,
        disposition,
        confidence: FollowUpConfidence::High,
        location: FollowUpLocation {
            line,
            column: None,
            excerpt: None,
        },
        causes: vec![FollowUpCause {
            source_path: "src/lib.rs".into(),
            source_hash: Some(source_hash.to_owned()),
            symbol: Some("handle_change".into()),
            symbol_change: Some("signature_changed".into()),
            reason: "signature changed in src/lib.rs".into(),
        }],
        target_hash_at_open: target_hash.map(str::to_owned),
        read_watermark_seq: 10,
        affected_at_ms: 1000,
    }
}

fn new_decision() -> DecisionUseCases {
    let mut cfg = DecisionConfig::default();
    cfg.display.color_output = false;
    DecisionUseCases::new(Arc::new(Mutex::new(ReasoningServer::new_for_project(
        cfg,
        "project".into(),
    ))))
}

fn composed_cases() -> (PlanUseCases, RunUseCases, DecisionUseCases) {
    let decision = new_decision();
    let run = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new("project".into()))))
        .with_decision(decision.clone())
        .with_evidence(Arc::new(FixedEvidence));
    let plan = PlanUseCases::new(
        Arc::new(Mutex::new(PlanEngine::new("project".into()))),
        run.clone(),
    );
    plan.add_task(TaskDraft {
        id: "t1".into(),
        title: "Follow-up task".into(),
        name: String::new(),
        status: TaskStatus::ToDo,
        priority: 100,
        description: String::new(),
        acceptance: vec![],
        deps: vec![],
        shared: false,
        feature: None,
        content: None,
    })
    .unwrap();
    plan.start_task("t1").unwrap();
    (plan, run, decision)
}

fn pass_required_check(run: &RunUseCases, step_id: &str) {
    let admission = run
        .admit_check(CheckRequest {
            options: Default::default(),
            step_id: Some(step_id.to_owned()),
            check_type: CheckType::Test,
            name: "test".into(),
            passed: None,
            details: String::new(),
            required: true,
            command: Some("cargo test".into()),
            report: None,
        })
        .unwrap();
    run.settle_check(
        admission.value,
        CheckOutcome {
            passed: true,
            details: String::new(),
            verified: true,
            command: Some("cargo test".into()),
            exit_code: Some(0),
            execution: CheckExecution::Exited { code: 0 },
            report: None,
            results: None,
        },
    )
    .unwrap();
}

#[test]
fn current_json_without_follow_up_cursors_loads_and_cursors_survive_cycle_switch_and_reset() {
    let dir = tempfile::tempdir().unwrap();
    let persistence = Persistence::new(&PersistenceConfig {
        enabled: true,
        data_dir: dir.path().into(),
    });
    let without_cursors = json!({
        "schema_version": 8,
        "project_id": "proj",
        "goal": {
            "description": "Legacy goal",
            "acceptance_criteria": [],
            "constraints": [],
            "scope": "scope-a",
            "status": "active",
            "project_id": "proj",
            "created_at": "2026-12-01T00:00:00Z"
        },
        "steps": [{
            "id": "s1",
            "title": "Step 1",
            "type": "implement",
            "status": "active",
            "estimate": null,
            "artifacts": [],
            "checks": [],
            "progress": []
        }],
        "next_progress_id": 1,
        "execution": {
            "run_id": "run-1",
            "steps": { "s1": "inst-1" }
        },
        "selection_revision": 1,
        "saved_cycles": []
    });
    std::fs::create_dir_all(persistence.path_for("proj").parent().unwrap()).unwrap();
    std::fs::write(
        persistence.path_for("proj"),
        serde_json::to_vec(&without_cursors).unwrap(),
    )
    .unwrap();

    let mut engine = RunEngine::new("proj".into()).with_persistence(persistence.clone());
    assert_eq!(engine.steps.len(), 1);
    assert!(engine.steps[0].follow_ups.is_empty());
    assert!(engine.probe_follow_ups(None).cursors.is_empty());

    engine
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("session-a".into()),
            cursor: Some(FollowUpCursor {
                revision: Some("r1".into()),
                journal_seq: 42,
            }),
            latest_read_seq: 42,
            candidates: vec![candidate(
                "src/v7.rs",
                FollowUpDisposition::Blocking,
                "h1",
                Some("tv7"),
                None,
            )],
            ..Default::default()
        })
        .unwrap();

    let mut reloaded = RunEngine::new("proj".into()).with_persistence(persistence.clone());
    assert_eq!(
        reloaded.probe_follow_ups(None).cursors["session-a"].journal_seq,
        42
    );
    let reopened_a = reloaded
        .reopen_follow_ups(Some("s1"), &paths(&["src/v7.rs"]), None)
        .unwrap()
        .value
        .remove(0)
        .follow_up;
    assert_eq!(reopened_a.read_watermark_seq, 42);

    reloaded
        .set_goal("Scope B".into(), vec![], vec![], "scope-b".into())
        .unwrap();
    assert!(reloaded.probe_follow_ups(None).cursors.is_empty());
    assert_eq!(
        reopen_zero_watermark_item(&mut reloaded, "sb", "src/b.rs"),
        0
    );

    reloaded
        .set_goal("Back to A".into(), vec![], vec![], "scope-a".into())
        .unwrap();
    assert_eq!(
        reloaded.probe_follow_ups(None).cursors["session-a"].journal_seq,
        42
    );
    let restored_a = reloaded
        .reopen_follow_ups(Some("s1"), &paths(&["src/v7.rs"]), None)
        .unwrap()
        .value
        .remove(0)
        .follow_up;
    assert_eq!(restored_a.read_watermark_seq, 42);

    reloaded.reset().unwrap();
    let mut after_reset = RunEngine::new("proj".into()).with_persistence(persistence);
    assert!(after_reset.probe_follow_ups(None).cursors.is_empty());
    after_reset
        .set_goal("Reset".into(), vec![], vec![], "scope-r".into())
        .unwrap();
    assert_eq!(
        reopen_zero_watermark_item(&mut after_reset, "sr", "src/r.rs"),
        0
    );
}

fn reopen_zero_watermark_item(engine: &mut RunEngine, step_id: &str, path: &str) -> u64 {
    engine
        .add_step(
            step_id.into(),
            step_id.into(),
            StepType::Implement,
            None,
            None,
        )
        .unwrap();
    engine.start_step(step_id).unwrap();
    let mut cand = candidate(path, FollowUpDisposition::Blocking, "h1", Some("th"), None);
    cand.read_watermark_seq = 0;
    engine
        .apply_follow_up_sync(ApplyFollowUpSync {
            candidates: vec![cand],
            ..Default::default()
        })
        .unwrap();
    engine
        .reopen_follow_ups(Some(step_id), &paths(&[path]), None)
        .unwrap()
        .value
        .remove(0)
        .follow_up
        .read_watermark_seq
}

#[test]
fn follow_up_lifecycle_sync_read_edit_and_cause_drift_reopen() {
    let (_plan, run, _decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step_for_session("s1", Some("sess-1")).unwrap();

    let open_sync = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            edited_files: vec!["src/same_wave.rs".into()],
            probed_current_hashes: BTreeMap::from([(
                "src/same_wave.rs".into(),
                Some("wave-h2".into()),
            )]),
            candidates: vec![
                candidate(
                    "src/caller.rs",
                    FollowUpDisposition::Blocking,
                    "h1",
                    Some("t1"),
                    Some(12),
                ),
                candidate(
                    "docs/notes.md",
                    FollowUpDisposition::Shown,
                    "h1",
                    None,
                    None,
                ),
                candidate(
                    "src/same_wave.rs",
                    FollowUpDisposition::Blocking,
                    "h1",
                    Some("w1"),
                    None,
                ),
            ],
            ..Default::default()
        })
        .unwrap()
        .value;
    assert_eq!(open_sync.opened, vec!["src/caller.rs", "docs/notes.md"]);
    assert_eq!(open_sync.cleared_changed, vec!["src/same_wave.rs"]);
    assert_eq!(open_sync.open_blocking_count, 1);

    let status_json = serde_json::to_value(run.status().unwrap()).unwrap();
    assert_eq!(status_json["step_list"][0]["follow_ups_count"], 3);
    assert_eq!(status_json["step_list"][0]["open_blocking_follow_ups"], 1);
    assert_eq!(status_json["step_list"][0]["open_shown_follow_ups"], 1);

    let read_sync = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            read_cleared: vec![ReadClearedFile {
                path: "src/caller.rs".into(),
                resolved_hash: "t1".into(),
            }],
            ..Default::default()
        })
        .unwrap()
        .value;
    assert_eq!(read_sync.cleared_looked_at, vec!["src/caller.rs"]);
    assert_eq!(read_sync.open_blocking_count, 0);
    assert_eq!(
        run.list_follow_ups(Some("s1")).unwrap()[0].follow_ups[0].status,
        FollowUpStatus::LookedAt
    );

    let drift_sync = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            candidates: vec![candidate(
                "src/caller.rs",
                FollowUpDisposition::Blocking,
                "h2",
                Some("t1"),
                Some(14),
            )],
            ..Default::default()
        })
        .unwrap()
        .value;
    assert_eq!(drift_sync.reopened, vec!["src/caller.rs"]);
    assert_eq!(drift_sync.open_blocking_count, 1);
    assert_eq!(
        run.list_follow_ups(Some("s1")).unwrap()[0].follow_ups[0].status,
        FollowUpStatus::Open
    );

    let edit_sync = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            probed_current_hashes: BTreeMap::from([("src/caller.rs".into(), Some("t2".into()))]),
            ..Default::default()
        })
        .unwrap()
        .value;
    assert_eq!(edit_sync.cleared_changed, vec!["src/caller.rs"]);
    assert_eq!(edit_sync.open_blocking_count, 0);
    let item = &run.list_follow_ups(Some("s1")).unwrap()[0].follow_ups[0];
    assert_eq!(item.status, FollowUpStatus::Changed);
    assert_eq!(item.resolved_target_hash.as_deref(), Some("t2"));
}

#[test]
fn step_completion_refuses_open_blocking_follow_ups_with_zero_checks_and_syncs_via_port() {
    let decision = new_decision();
    let run = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new("project".into()))))
        .with_decision(decision);
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step("s1").unwrap();
    run.apply_follow_up_sync(ApplyFollowUpSync {
        candidates: vec![
            candidate(
                "src/a.rs",
                FollowUpDisposition::Blocking,
                "h1",
                Some("ha"),
                Some(10),
            ),
            candidate(
                "src/b.rs",
                FollowUpDisposition::Blocking,
                "h1",
                Some("hb"),
                None,
            ),
            candidate(
                "docs/guide.md",
                FollowUpDisposition::Shown,
                "h1",
                None,
                None,
            ),
        ],
        ..Default::default()
    })
    .unwrap();

    let err = run.complete_step("s1", vec![]).unwrap_err();
    assert_eq!(err.kind(), "open_follow_ups");
    assert!(err.message().contains("src/a.rs:10"), "{err}");
    assert!(err.message().contains("src/b.rs"), "{err}");
    assert!(!err.message().contains("docs/guide.md"), "{err}");

    let port = Arc::new(StubFollowUpPort::with_sync(ApplyFollowUpSync {
        read_cleared: vec![ReadClearedFile {
            path: "src/a.rs".into(),
            resolved_hash: "ha".into(),
        }],
        edited_files: vec!["src/b.rs".into()],
        ..Default::default()
    }));
    let run_with_port = run.with_follow_ups(port.clone());
    let done = run_with_port.complete_step("s1", vec![]).unwrap();
    assert_eq!(done.value.follow_ups[0].status, FollowUpStatus::LookedAt);
    assert_eq!(done.value.follow_ups[1].status, FollowUpStatus::Changed);
    assert_eq!(done.value.follow_ups[2].status, FollowUpStatus::Open);
    assert_eq!(port.seen_probes.lock().unwrap().len(), 1);
}

#[test]
fn handoff_follow_up_and_remove_step_guard_and_task_completion_gate() {
    let (plan, run, _decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.add_step("s2".into(), "Step 2".into(), StepType::Test, None, None)
        .unwrap();
    run.add_step("s3".into(), "Step 3".into(), StepType::Review, None, None)
        .unwrap();
    run.start_step("s1").unwrap();
    pass_required_check(&run, "s1");

    run.apply_follow_up_sync(ApplyFollowUpSync {
        candidates: vec![candidate(
            "src/c.rs",
            FollowUpDisposition::Blocking,
            "h1",
            Some("hc"),
            Some(5),
        )],
        ..Default::default()
    })
    .unwrap();

    let c = paths(&["src/c.rs"]);
    assert!(run.handoff_follow_ups(Some("s1"), &c, "s1").is_err());
    assert!(run.handoff_follow_ups(Some("s1"), &c, "missing").is_err());
    assert!(run.handoff_follow_ups(Some("s1"), &[], "s2").is_err());

    let handed = run.handoff_follow_ups(Some("s1"), &c, "s2").unwrap().value;
    assert_eq!(handed.from_step_id, "s1");
    assert_eq!(handed.to_step_id, "s2");
    assert_eq!(handed.follow_ups.len(), 1);
    assert_eq!(handed.follow_ups[0].status, FollowUpStatus::Open);
    assert_eq!(handed.follow_ups[0].handed_from_step.as_deref(), Some("s1"));
    assert_eq!(
        run.list_follow_ups(Some("s1")).unwrap()[0].follow_ups[0].status,
        FollowUpStatus::HandedOff
    );

    assert!(run.remove_step("s2").is_err());
    run.complete_step("s1", vec![]).unwrap();
    assert!(run.handoff_follow_ups(Some("s2"), &c, "s1").is_err());

    let task_refusal = plan.complete_task("t1", Some("step:s1")).unwrap_err();
    assert!(
        task_refusal.to_string().contains("src/c.rs"),
        "{task_refusal}"
    );

    run.start_step("s2").unwrap();
    run.apply_follow_up_sync(ApplyFollowUpSync {
        read_cleared: vec![ReadClearedFile {
            path: "src/c.rs".into(),
            resolved_hash: "hc".into(),
        }],
        ..Default::default()
    })
    .unwrap();
    run.complete_step("s2", vec![]).unwrap();
    assert!(run.remove_step("s3").is_ok());

    let task_done = plan.complete_task("t1", Some("step:s1")).unwrap();
    assert_eq!(task_done.value.status, TaskStatus::Done);
}

#[test]
fn one_dismissal_settles_several_items_under_one_note_or_none_of_them() {
    let (_plan, run, decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step_for_session("s1", Some("session-a")).unwrap();
    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("session-a".into()),
        candidates: ["src/a.rs", "src/b.rs"]
            .into_iter()
            .map(|path| candidate(path, FollowUpDisposition::Blocking, "h1", Some("t1"), None))
            .collect(),
        ..Default::default()
    })
    .unwrap();
    let open_paths = |run: &RunUseCases| -> Vec<String> {
        run.list_follow_ups(Some("s1")).unwrap()[0]
            .follow_ups
            .iter()
            .filter(|item| item.status == FollowUpStatus::Open)
            .map(|item| item.path.clone())
            .collect()
    };

    let refused = run
        .dismiss_follow_ups(None, &paths(&["src/a.rs", "src/missing.rs"]), "Reviewed")
        .unwrap_err();
    assert_eq!(refused.kind(), "invalid_state", "{refused}");
    assert_eq!(open_paths(&run), vec!["src/a.rs", "src/b.rs"]);

    let dismissed = run
        .dismiss_follow_ups(
            None,
            &paths(&["src/a.rs", " src/b.rs ", "src/a.rs"]),
            "Both callers already pass the new argument",
        )
        .unwrap()
        .value;
    assert_eq!(dismissed.follow_ups.len(), 2, "each path is handled once");
    assert!(open_paths(&run).is_empty());
    for item in &dismissed.follow_ups {
        assert_eq!(item.step_id, "s1");
        assert_eq!(
            item.follow_up.dismissal.as_ref().unwrap().decision_note,
            dismissed.decision_note
        );
    }
    let note = decision
        .get_note(dismissed.decision_note as u32, false)
        .unwrap()
        .expect("one decision note recorded");
    assert!(
        note.context.contains("src/a.rs") && note.context.contains("src/b.rs"),
        "{}",
        note.context
    );
    assert!(
        note.rationale
            .contains("Both callers already pass the new argument")
    );
    assert_eq!(
        run.dismiss_follow_ups(None, &[], "Reviewed")
            .unwrap_err()
            .kind(),
        "invalid_args"
    );
}

#[test]
fn dismissal_records_decision_note_and_owner_reopen_on_done_step_blocks_task() {
    let (plan, run, decision) = composed_cases();
    let no_decision = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new("project".into()))));
    assert_eq!(
        no_decision
            .dismiss_follow_ups(None, &paths(&["src/d.rs"]), "reason")
            .unwrap_err()
            .kind(),
        "decision_unavailable"
    );

    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step_for_session("s1", Some("session-a")).unwrap();
    pass_required_check(&run, "s1");

    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("session-a".into()),
        candidates: vec![candidate(
            "src/d.rs",
            FollowUpDisposition::Blocking,
            "h1",
            Some("hd"),
            None,
        )],
        ..Default::default()
    })
    .unwrap();

    assert_eq!(
        run.dismiss_follow_ups(None, &paths(&["src/d.rs"]), "   ")
            .unwrap_err()
            .kind(),
        "invalid_args"
    );

    let dismissed = run
        .dismiss_follow_ups(
            None,
            &paths(&["src/d.rs"]),
            "Checked callers; signature still compatible",
        )
        .unwrap()
        .value;
    assert_eq!(dismissed.follow_ups.len(), 1);
    assert_eq!(dismissed.follow_ups[0].step_id, "s1");
    assert_eq!(
        dismissed.follow_ups[0].follow_up.status,
        FollowUpStatus::Dismissed
    );
    let note = decision
        .get_note(dismissed.decision_note as u32, false)
        .unwrap()
        .expect("decision note recorded");
    assert_eq!(note.run_ref.as_deref(), Some("step:s1"));
    assert!(
        note.rationale
            .contains("Checked callers; signature still compatible")
    );

    run.complete_step_for_session("s1", vec![], Some("session-a"))
        .unwrap();

    let reopened = run
        .reopen_follow_ups(
            Some("s1"),
            &paths(&["src/d.rs"]),
            Some("Owner spotted a missed caller"),
        )
        .unwrap()
        .value
        .remove(0)
        .follow_up;
    assert_eq!(reopened.status, FollowUpStatus::Open);
    assert_eq!(reopened.session_id, None);
    let meta = reopened.dismissal.as_ref().unwrap();
    assert!(meta.reopened_at.is_some());
    assert_eq!(
        meta.reopened_reason.as_deref(),
        Some("Owner spotted a missed caller")
    );

    let refusal = plan.complete_task("t1", Some("step:s1")).unwrap_err();
    assert!(refusal.to_string().contains("src/d.rs"), "{refusal}");

    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("session-b".into()),
        read_cleared: vec![ReadClearedFile {
            path: "src/d.rs".into(),
            resolved_hash: "hd".into(),
        }],
        ..Default::default()
    })
    .unwrap();

    let completed = plan.complete_task("t1", Some("step:s1")).unwrap();
    assert_eq!(completed.value.status, TaskStatus::Done);
}

#[tokio::test]
async fn foreign_session_changes_do_not_block_active_step_or_mcp_finish_step() {
    let run = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new("project".into()))))
        .with_decision(new_decision());
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step A".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step_for_session("s1", Some("session-a")).unwrap();

    let foreign = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("session-b".into()),
            candidates: vec![candidate(
                "src/foreign.rs",
                FollowUpDisposition::Blocking,
                "hb",
                Some("tb"),
                None,
            )],
            ..Default::default()
        })
        .unwrap()
        .value;
    assert!(foreign.skipped_foreign_session);
    assert!(foreign.opened.is_empty());
    assert!(
        run.list_follow_ups(Some("s1")).unwrap()[0]
            .follow_ups
            .is_empty()
    );

    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("session-a".into()),
        candidates: vec![candidate(
            "src/own.rs",
            FollowUpDisposition::Blocking,
            "ha",
            Some("ta"),
            Some(22),
        )],
        ..Default::default()
    })
    .unwrap();

    let service = RunService::from_use_cases(run.clone());
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let handle = tokio::spawn(async move {
        let running = service.serve(server_io).await.unwrap();
        let _ = running.waiting().await;
    });
    let client = TestClient.serve(client_io).await.unwrap();

    let mut meta = RequestMetaObject::new();
    meta.insert("magistr/sessionId".into(), json!("session-a"));
    let mut req = CallToolRequestParams::new("finish_step")
        .with_arguments(json!({ "step_id": "s1" }).as_object().unwrap().clone());
    req.meta = Some(meta.clone());
    let refused = client.peer().call_tool(req).await.unwrap();
    assert_eq!(refused.is_error, Some(true));
    assert!(refused.meta.is_none());
    let body: Value = refused.structured_content.unwrap();
    assert_eq!(body["error_kind"], "open_follow_ups");
    assert!(body["message"].as_str().unwrap().contains("src/own.rs:22"));

    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("session-a".into()),
        read_cleared: vec![ReadClearedFile {
            path: "src/own.rs".into(),
            resolved_hash: "ta".into(),
        }],
        ..Default::default()
    })
    .unwrap();

    let mut ok_req = CallToolRequestParams::new("finish_step")
        .with_arguments(json!({ "step_id": "s1" }).as_object().unwrap().clone());
    ok_req.meta = Some(meta);
    let finished = client.peer().call_tool(ok_req).await.unwrap();
    assert_ne!(finished.is_error, Some(true), "{finished:?}");

    let _ = client.cancel().await;
    handle.abort();
}

#[test]
fn cause_drift_after_step_done_attaches_to_newer_active_step_when_present() {
    let (_plan, run, _decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.add_step(
        "s2".into(),
        "Step 2".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();

    run.start_step_for_session("s1", Some("sess-1")).unwrap();
    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("sess-1".into()),
        candidates: vec![candidate(
            "src/drift.rs",
            FollowUpDisposition::Blocking,
            "h1",
            Some("td1"),
            None,
        )],
        ..Default::default()
    })
    .unwrap();
    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("sess-1".into()),
        read_cleared: vec![ReadClearedFile {
            path: "src/drift.rs".into(),
            resolved_hash: "td1".into(),
        }],
        ..Default::default()
    })
    .unwrap();
    run.complete_step_for_session("s1", vec![], Some("sess-1"))
        .unwrap();

    run.start_step_for_session("s2", Some("sess-1")).unwrap();
    let sync = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            candidates: vec![candidate(
                "src/drift.rs",
                FollowUpDisposition::Blocking,
                "h2",
                Some("td1"),
                None,
            )],
            ..Default::default()
        })
        .unwrap()
        .value;
    assert_eq!(sync.reopened, vec!["src/drift.rs"]);

    let views = run.list_follow_ups(None).unwrap();
    assert_eq!(views[0].follow_ups[0].status, FollowUpStatus::LookedAt);
    assert_eq!(views[1].follow_ups[0].status, FollowUpStatus::Open);
    assert_eq!(
        run.complete_step_for_session("s2", vec![], Some("sess-1"))
            .unwrap_err()
            .kind(),
        "open_follow_ups"
    );

    let refusal = CompletionRefusal::OpenFollowUps {
        target: "s2".into(),
        is_task: false,
        run_id: "r".into(),
        items: vec![],
    };
    assert!(refusal.to_string().contains("Cannot finish step `s2`"));
}

async fn call_custom(
    client: &RunningService<RoleClient, TestClient>,
    method: &str,
    params: Option<Value>,
) -> Result<Value, ServiceError> {
    let reply = client
        .peer()
        .send_request(ClientRequest::CustomRequest(CustomRequest::new(
            method, params,
        )))
        .await?;
    let ServerResult::CustomResult(res) = reply else {
        panic!("expected CustomResult, got {reply:?}");
    };
    Ok(res.0)
}

async fn call_tool_json(
    client: &RunningService<RoleClient, TestClient>,
    name: &str,
    args: Value,
) -> (bool, Value) {
    let mut req = CallToolRequestParams::new(name.to_owned());
    if let Some(obj) = args.as_object() {
        req = req.with_arguments(obj.clone());
    }
    let result = client.peer().call_tool(req).await.unwrap();
    let is_error = result.is_error == Some(true);
    let body = result.structured_content.unwrap_or(Value::Null);
    (is_error, body)
}

#[tokio::test]
async fn run_service_custom_requests_claim_probe_and_status_follow_ups() {
    let (_plan, run, _decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step("s1").unwrap();

    let service = RunService::from_use_cases(run.clone());
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let handle = tokio::spawn(async move {
        let running = service.serve(server_io).await.unwrap();
        let _ = running.waiting().await;
    });
    let client = TestClient.serve(client_io).await.unwrap();

    let synced = call_custom(
        &client,
        "magistr/runFollowUpSync",
        Some(json!({
            "claim_step_id": "s1",
            "sync": {
                "session_id": "sess-1",
                "cursor": { "snapshot": { "seq": 7 }, "journal_seq": 7 },
                "candidates": [candidate("src/mcp.rs", FollowUpDisposition::Blocking, "h1", Some("t1"), Some(18))]
            }
        })),
    )
    .await
    .unwrap();
    assert_eq!(synced["opened"], json!(["src/mcp.rs"]));
    assert_eq!(synced["open_blocking_count"], 1);
    assert_eq!(
        run.list_follow_ups(Some("s1")).unwrap()[0]
            .owner_session_id
            .as_deref(),
        Some("sess-1")
    );

    let probe_own = call_custom(
        &client,
        "magistr/runFollowUpProbe",
        Some(json!({ "session_id": "sess-1" })),
    )
    .await
    .unwrap();
    assert_eq!(probe_own["cursors"]["sess-1"]["journal_seq"], 7);
    assert_eq!(probe_own["open_probes"][0]["path"], "src/mcp.rs");
    assert_eq!(probe_own["active_step_id"], "s1");

    let probe_other = call_custom(
        &client,
        "magistr/runFollowUpProbe",
        Some(json!({ "session_id": "sess-other" })),
    )
    .await
    .unwrap();
    assert_eq!(probe_other["open_probes"], json!([]));

    let (status_err, status) = call_tool_json(&client, "run_status", json!({})).await;
    assert!(!status_err, "{status:?}");
    assert_eq!(status["follow_ups"][0]["step_id"], "s1");
    assert_eq!(status["follow_ups"][0]["path"], "src/mcp.rs");
    assert_eq!(status["follow_ups"][0]["status"], "open");

    let _ = client.cancel().await;
    handle.abort();
}

#[tokio::test]
async fn run_follow_up_mcp_tool_handles_dismiss_reopen_handoff_and_validation() {
    let (_plan, run, decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.add_step(
        "s2".into(),
        "Step 2".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step("s1").unwrap();
    run.apply_follow_up_sync(ApplyFollowUpSync {
        candidates: vec![candidate(
            "src/mcp.rs",
            FollowUpDisposition::Blocking,
            "h1",
            Some("t1"),
            Some(18),
        )],
        ..Default::default()
    })
    .unwrap();

    let service = RunService::from_use_cases(run.clone());
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let handle = tokio::spawn(async move {
        let running = service.serve(server_io).await.unwrap();
        let _ = running.waiting().await;
    });
    let client = TestClient.serve(client_io).await.unwrap();

    let (err_missing_reason, body) = call_tool_json(
        &client,
        "run_follow_up",
        json!({ "action": "dismiss", "paths": ["src/mcp.rs"] }),
    )
    .await;
    assert!(err_missing_reason);
    assert_eq!(body["error_kind"], "invalid_args");

    let (err_missing_to, body) = call_tool_json(
        &client,
        "run_follow_up",
        json!({ "action": "handoff", "paths": ["src/mcp.rs"] }),
    )
    .await;
    assert!(err_missing_to);
    assert_eq!(body["error_kind"], "invalid_args");

    let (err_unknown, body) = call_tool_json(
        &client,
        "run_follow_up",
        json!({ "action": "bogus", "paths": ["src/mcp.rs"] }),
    )
    .await;
    assert!(err_unknown);
    assert_eq!(body["error_kind"], "invalid_args");

    let (dismiss_err, dismissed) = call_tool_json(
        &client,
        "run_follow_up",
        json!({ "action": "dismiss", "paths": ["src/mcp.rs"], "reason": "verified safe" }),
    )
    .await;
    assert!(!dismiss_err, "{dismissed:?}");
    assert_eq!(dismissed["action"], "dismiss");
    assert_eq!(dismissed["follow_ups"][0]["step_id"], "s1");
    let note_id = dismissed["decision_note"].as_u64().unwrap() as u32;
    assert_eq!(
        dismissed["follow_ups"][0]["follow_up"]["status"],
        "dismissed"
    );
    assert_eq!(
        decision.get_note(note_id, true).unwrap().unwrap().note,
        note_id
    );

    let (reopen_err, reopened) = call_tool_json(
        &client,
        "run_follow_up",
        json!({ "action": "reopen", "paths": ["src/mcp.rs"], "reason": "recheck" }),
    )
    .await;
    assert!(!reopen_err, "{reopened:?}");
    assert_eq!(reopened["action"], "reopen");
    assert_eq!(reopened["follow_ups"][0]["step_id"], "s1");
    assert_eq!(reopened["follow_ups"][0]["follow_up"]["status"], "open");

    let (handoff_err, handed) = call_tool_json(
        &client,
        "run_follow_up",
        json!({ "action": "handoff", "step_id": "s1", "paths": ["src/mcp.rs"], "to_step_id": "s2" }),
    )
    .await;
    assert!(!handoff_err, "{handed:?}");
    assert_eq!(handed["action"], "handoff");
    assert_eq!(
        handed["follow_ups"][0]["step_id"], "s2",
        "a handed-off item is listed on the step that now holds it"
    );
    assert_eq!(handed["to_step_id"], "s2");
    assert_eq!(handed["follow_ups"][0]["follow_up"]["status"], "open");
    assert_eq!(
        handed["follow_ups"][0]["follow_up"]["handed_from_step"],
        "s1"
    );
    assert_eq!(
        run.list_follow_ups(Some("s1")).unwrap()[0].follow_ups[0].status,
        FollowUpStatus::HandedOff
    );

    let _ = client.cancel().await;
    handle.abort();
}

#[tokio::test]
async fn unified_service_forwards_follow_up_custom_requests_and_refuses_unknown() {
    let mut cfg = DecisionConfig::default();
    cfg.display.color_output = false;
    let decision = new_decision();
    let run_uc = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new("project".into()))))
        .with_decision(decision);
    let run = RunService::from_use_cases(run_uc.clone());
    run_uc
        .set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run_uc
        .add_step(
            "s1".into(),
            "Step 1".into(),
            StepType::Implement,
            None,
            None,
        )
        .unwrap();
    run_uc.start_step("s1").unwrap();

    let unified = UnifiedService::new(
        DecisionService::new(ReasoningServer::new(cfg)),
        run,
        PlanService::new(PlanEngine::new("project".into()), run_uc),
        RequestService::new(RequestEngine::new("project".into())),
    );
    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    let handle = tokio::spawn(async move {
        let running = unified.serve(server_io).await.unwrap();
        let _ = running.waiting().await;
    });
    let client = TestClient.serve(client_io).await.unwrap();

    let synced = call_custom(
        &client,
        "magistr/runFollowUpSync",
        Some(json!({
            "claim_step_id": "s1",
            "sync": {
                "session_id": "sess-u",
                "candidates": [candidate("src/u.rs", FollowUpDisposition::Blocking, "hu", Some("tu"), None)]
            }
        })),
    )
    .await
    .unwrap();
    assert_eq!(synced["opened"], json!(["src/u.rs"]));

    let probe = call_custom(
        &client,
        "magistr/runFollowUpProbe",
        Some(json!({ "session_id": "sess-u" })),
    )
    .await
    .unwrap();
    assert_eq!(probe["open_probes"][0]["path"], "src/u.rs");

    let (dismiss_err, dismissed) = call_tool_json(
        &client,
        "run_follow_up",
        json!({ "action": "dismiss", "paths": ["src/u.rs"], "reason": "handled" }),
    )
    .await;
    assert!(!dismiss_err, "{dismissed:?}");
    assert_eq!(dismissed["action"], "dismiss");

    let err = call_custom(&client, "magistr/unknownFollowUpMethod", None)
        .await
        .expect_err("unknown custom method should fail with METHOD_NOT_FOUND");
    match err {
        ServiceError::McpError(data) => assert_eq!(data.code, ErrorCode::METHOD_NOT_FOUND),
        other => panic!("expected McpError, got {other:?}"),
    }

    let _ = client.cancel().await;
    handle.abort();
}

struct ReadSeqFollowUpPort {
    latest_read_seq: Arc<AtomicU64>,
    caller_read_seq: Arc<AtomicU64>,
}

impl FollowUpPort for ReadSeqFollowUpPort {
    fn sync_for_session(
        &self,
        _session_id: Option<&str>,
        probe: &FollowUpProbeSnapshot,
    ) -> Result<ApplyFollowUpSync, String> {
        let current_read = self.caller_read_seq.load(Ordering::SeqCst);
        let read_cleared = probe
            .open_probes
            .iter()
            .filter(|item| item.path == "src/caller.rs" && current_read > item.read_watermark_seq)
            .map(|item| ReadClearedFile {
                path: item.path.clone(),
                resolved_hash: "tc1".into(),
            })
            .collect();
        Ok(ApplyFollowUpSync {
            latest_read_seq: self.latest_read_seq.load(Ordering::SeqCst),
            read_cleared,
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn reopen_looked_at_advances_read_watermark_and_blocks_until_reread() {
    let latest_read_seq = Arc::new(AtomicU64::new(10));
    let caller_read_seq = Arc::new(AtomicU64::new(0));
    let port = Arc::new(ReadSeqFollowUpPort {
        latest_read_seq: Arc::clone(&latest_read_seq),
        caller_read_seq: Arc::clone(&caller_read_seq),
    });
    let decision = new_decision();
    let run = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new("project".into()))))
        .with_decision(decision)
        .with_evidence(Arc::new(FixedEvidence))
        .with_follow_ups(port);
    let plan = PlanUseCases::new(
        Arc::new(Mutex::new(PlanEngine::new("project".into()))),
        run.clone(),
    );
    plan.add_task(TaskDraft {
        id: "t1".into(),
        title: "Follow-up task".into(),
        name: String::new(),
        status: TaskStatus::ToDo,
        priority: 100,
        description: String::new(),
        acceptance: vec![],
        deps: vec![],
        shared: false,
        feature: None,
        content: None,
    })
    .unwrap();
    plan.start_task("t1").unwrap();

    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step("s1").unwrap();
    pass_required_check(&run, "s1");

    run.apply_follow_up_sync(ApplyFollowUpSync {
        latest_read_seq: 10,
        candidates: vec![candidate(
            "src/caller.rs",
            FollowUpDisposition::Blocking,
            "h1",
            Some("tc1"),
            Some(12),
        )],
        ..Default::default()
    })
    .unwrap();

    caller_read_seq.store(25, Ordering::SeqCst);
    latest_read_seq.store(25, Ordering::SeqCst);
    run.apply_follow_up_sync(ApplyFollowUpSync {
        latest_read_seq: 25,
        read_cleared: vec![ReadClearedFile {
            path: "src/caller.rs".into(),
            resolved_hash: "tc1".into(),
        }],
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        run.list_follow_ups(Some("s1")).unwrap()[0].follow_ups[0].status,
        FollowUpStatus::LookedAt
    );
    run.complete_step("s1", vec![]).unwrap();

    let service = RunService::from_use_cases(run.clone());
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let handle = tokio::spawn(async move {
        let running = service.serve(server_io).await.unwrap();
        let _ = running.waiting().await;
    });
    let client = TestClient.serve(client_io).await.unwrap();

    let (reopen_err, reopened) = call_tool_json(
        &client,
        "run_follow_up",
        json!({
            "action": "reopen",
            "step_id": "s1",
            "paths": ["src/caller.rs"],
            "reason": "Re-verify caller"
        }),
    )
    .await;
    assert!(!reopen_err, "{reopened:?}");
    assert_eq!(reopened["follow_ups"][0]["follow_up"]["status"], "open");
    assert_eq!(
        reopened["follow_ups"][0]["follow_up"]["read_watermark_seq"],
        25
    );

    let (status_err, status) = call_tool_json(&client, "run_status", json!({})).await;
    assert!(!status_err, "{status:?}");
    assert_eq!(status["follow_ups"][0]["status"], "open");

    let refusal = plan.complete_task("t1", Some("step:s1")).unwrap_err();
    assert!(refusal.to_string().contains("src/caller.rs"), "{refusal}");

    caller_read_seq.store(26, Ordering::SeqCst);
    latest_read_seq.store(26, Ordering::SeqCst);
    let after_reread = run.list_follow_ups(Some("s1")).unwrap();
    assert_eq!(
        after_reread[0].follow_ups[0].status,
        FollowUpStatus::LookedAt
    );

    let completed = plan.complete_task("t1", Some("step:s1")).unwrap();
    assert_eq!(completed.value.status, TaskStatus::Done);

    let reopened = run
        .reopen_follow_ups(Some("s1"), &paths(&["src/caller.rs"]), None)
        .unwrap()
        .value
        .remove(0)
        .follow_up;
    assert_eq!(
        reopened.read_watermark_seq, 26,
        "a read before the reopen does not settle it"
    );

    let _ = client.cancel().await;
    handle.abort();
}

fn revision_cursor(seq: u64) -> FollowUpCursor {
    FollowUpCursor {
        revision: Some(format!("r{seq}")),
        journal_seq: seq,
    }
}

fn hash_probes(pairs: &[(&str, &str)]) -> BTreeMap<String, Option<String>> {
    pairs
        .iter()
        .map(|(path, digest)| ((*path).to_owned(), Some((*digest).to_owned())))
        .collect()
}

#[test]
fn a_reopened_item_takes_the_next_observation_as_its_baseline_and_stays_open_until_the_file_changes()
 {
    let (_plan, run, _decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step_for_session("s1", Some("sess-1")).unwrap();

    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("sess-1".into()),
        cursor: Some(revision_cursor(1)),
        candidates: vec![
            candidate(
                "src/changed.rs",
                FollowUpDisposition::Blocking,
                "s1",
                Some("H0"),
                None,
            ),
            candidate(
                "src/fallback.rs",
                FollowUpDisposition::Blocking,
                "s1",
                Some("F0"),
                None,
            ),
            candidate(
                "src/dismissed.rs",
                FollowUpDisposition::Blocking,
                "s1",
                Some("D0"),
                None,
            ),
            candidate(
                "./src\\norm.rs",
                FollowUpDisposition::Blocking,
                "s1",
                Some("N0"),
                None,
            ),
        ],
        ..Default::default()
    })
    .unwrap();

    let v1_probes = [
        ("src/changed.rs", "H1"),
        ("src/fallback.rs", "F1"),
        ("src/dismissed.rs", "D1"),
        ("./src\\norm.rs", "N1"),
    ];
    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("sess-1".into()),
        cursor: Some(revision_cursor(2)),
        edited_files: v1_probes.iter().map(|(p, _)| (*p).to_owned()).collect(),
        probed_current_hashes: hash_probes(&v1_probes),
        ..Default::default()
    })
    .unwrap();

    run.dismiss_follow_ups(
        Some("s1"),
        &paths(&["src/dismissed.rs"]),
        "Reviewed changed item",
    )
    .unwrap();

    let v1_paths: Vec<&str> = v1_probes.iter().map(|(path, _)| *path).collect();
    let reopened = run
        .reopen_follow_ups(Some("s1"), &paths(&v1_paths), Some("recheck"))
        .unwrap()
        .value;
    assert_eq!(reopened.len(), 4, "one call reopens every path");
    for item in &reopened {
        let path = &item.follow_up.path;
        assert_eq!(item.follow_up.status, FollowUpStatus::Open, "{path}");
        assert_eq!(item.follow_up.target_hash_at_open, None, "{path}");
        assert_eq!(item.follow_up.resolved_target_hash, None, "{path}");
    }

    let same_probe = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            probed_current_hashes: hash_probes(&v1_probes),
            ..Default::default()
        })
        .unwrap()
        .value;
    assert!(same_probe.cleared_changed.is_empty(), "{same_probe:?}");
    assert_eq!(same_probe.open_blocking_count, 4);
    let baselines: Vec<(String, Option<String>)> = run.list_follow_ups(Some("s1")).unwrap()[0]
        .follow_ups
        .iter()
        .map(|item| (item.path.clone(), item.target_hash_at_open.clone()))
        .collect();
    for (path, expected_hash) in v1_probes {
        assert!(
            baselines.contains(&(path.to_owned(), Some(expected_hash.to_owned()))),
            "the next observation is the reopened baseline: {baselines:?}"
        );
    }

    let next_probe = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            probed_current_hashes: hash_probes(&[
                ("src/changed.rs", "H2"),
                ("src/fallback.rs", "F2"),
                ("src/dismissed.rs", "D2"),
                ("./src\\norm.rs", "N2"),
            ]),
            ..Default::default()
        })
        .unwrap()
        .value;
    assert_eq!(next_probe.open_blocking_count, 0);
    assert_eq!(
        next_probe.cleared_changed,
        vec![
            "src/changed.rs",
            "src/fallback.rs",
            "src/dismissed.rs",
            "./src\\norm.rs"
        ]
    );
}

#[test]
fn handoff_to_unowned_step_lets_claiming_session_probe_clear_and_complete() {
    let (plan, run, _decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.add_step("s2".into(), "Step 2".into(), StepType::Test, None, None)
        .unwrap();

    run.start_step_for_session("s1", Some("sess-a")).unwrap();
    pass_required_check(&run, "s1");
    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("sess-a".into()),
        candidates: vec![candidate(
            "src/handoff.rs",
            FollowUpDisposition::Blocking,
            "h1",
            Some("th1"),
            Some(9),
        )],
        ..Default::default()
    })
    .unwrap();

    let handed = run
        .handoff_follow_ups(Some("s1"), &paths(&["src/handoff.rs"]), "s2")
        .unwrap()
        .value;
    assert_eq!(handed.follow_ups[0].session_id, None);
    run.complete_step_for_session("s1", vec![], Some("sess-a"))
        .unwrap();

    run.start_step_for_session("s2", Some("sess-b")).unwrap();
    pass_required_check(&run, "s2");
    let refused = run
        .complete_step_for_session("s2", vec![], Some("sess-b"))
        .unwrap_err();
    assert_eq!(refused.kind(), "open_follow_ups");
    assert!(refused.message().contains("src/handoff.rs"), "{refused}");

    let probe_b = run.probe_follow_ups(Some("sess-b")).unwrap();
    assert_eq!(probe_b.open_probes.len(), 1);
    assert_eq!(probe_b.open_probes[0].path, "src/handoff.rs");

    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("sess-b".into()),
        read_cleared: vec![ReadClearedFile {
            path: "src/handoff.rs".into(),
            resolved_hash: "th1".into(),
        }],
        ..Default::default()
    })
    .unwrap();

    run.complete_step_for_session("s2", vec![], Some("sess-b"))
        .unwrap();
    let completed = plan.complete_task("t1", Some("step:s2")).unwrap();
    assert_eq!(completed.value.status, TaskStatus::Done);
}

async fn call_tool_with_session(
    client: &RunningService<RoleClient, TestClient>,
    name: &str,
    args: Value,
    session_id: &str,
) -> (bool, Value) {
    let mut meta = RequestMetaObject::new();
    meta.insert("magistr/sessionId".into(), json!(session_id));
    let mut req = CallToolRequestParams::new(name.to_owned());
    if let Some(obj) = args.as_object() {
        req = req.with_arguments(obj.clone());
    }
    req.meta = Some(meta);
    let result = client.peer().call_tool(req).await.unwrap();
    let is_error = result.is_error == Some(true);
    let body = result.structured_content.unwrap_or(Value::Null);
    (is_error, body)
}

#[tokio::test]
async fn mcp_start_step_claims_owner_from_meta_and_blocks_foreign_session_finish_step() {
    let (_plan, run, _decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();

    let service = RunService::from_use_cases(run.clone());
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let handle = tokio::spawn(async move {
        let running = service.serve(server_io).await.unwrap();
        let _ = running.waiting().await;
    });
    let client = TestClient.serve(client_io).await.unwrap();

    let (start_err, started) =
        call_tool_with_session(&client, "start_step", json!({ "step_id": "s1" }), "sess-a").await;
    assert!(!start_err, "{started:?}");
    assert_eq!(
        run.list_follow_ups(Some("s1")).unwrap()[0]
            .owner_session_id
            .as_deref(),
        Some("sess-a")
    );

    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("sess-a".into()),
        candidates: vec![candidate(
            "src/stay.rs",
            FollowUpDisposition::Blocking,
            "hs",
            Some("ts"),
            Some(14),
        )],
        ..Default::default()
    })
    .unwrap();

    let (foreign_err, foreign_body) =
        call_tool_with_session(&client, "finish_step", json!({ "step_id": "s1" }), "sess-c").await;
    assert!(foreign_err, "{foreign_body:?}");
    assert_eq!(foreign_body["error_kind"], "open_follow_ups");
    assert!(
        foreign_body["message"]
            .as_str()
            .unwrap()
            .contains("src/stay.rs:14")
    );

    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("sess-a".into()),
        read_cleared: vec![ReadClearedFile {
            path: "src/stay.rs".into(),
            resolved_hash: "ts".into(),
        }],
        ..Default::default()
    })
    .unwrap();

    let (ok_err, ok_body) =
        call_tool_with_session(&client, "finish_step", json!({ "step_id": "s1" }), "sess-c").await;
    assert!(!ok_err, "{ok_body:?}");

    let _ = client.cancel().await;
    handle.abort();
}

struct ManifestAndSeqFollowUpPort {
    latest_read_seq: Arc<AtomicU64>,
    caller_read_seq: Arc<AtomicU64>,
    current_digest: Arc<Mutex<String>>,
}

impl FollowUpPort for ManifestAndSeqFollowUpPort {
    fn sync_for_session(
        &self,
        _session_id: Option<&str>,
        probe: &FollowUpProbeSnapshot,
    ) -> Result<ApplyFollowUpSync, String> {
        let digest = self.current_digest.lock().unwrap().clone();
        let current_read = self.caller_read_seq.load(Ordering::SeqCst);
        let probed_current_hashes = probe
            .open_probes
            .iter()
            .map(|item| (item.path.clone(), Some(digest.clone())))
            .collect();
        let read_cleared = probe
            .open_probes
            .iter()
            .filter(|item| item.path == "src/port.rs" && current_read > item.read_watermark_seq)
            .map(|item| ReadClearedFile {
                path: item.path.clone(),
                resolved_hash: digest.clone(),
            })
            .collect();
        Ok(ApplyFollowUpSync {
            cursor: Some(FollowUpCursor {
                revision: Some(format!("revision-{digest}")),
                journal_seq: 10,
            }),
            latest_read_seq: self.latest_read_seq.load(Ordering::SeqCst),
            probed_current_hashes,
            read_cleared,
            ..Default::default()
        })
    }
}

#[test]
fn follow_up_port_reopen_syncs_latest_seq_and_takes_the_next_observation_as_baseline() {
    let latest_read_seq = Arc::new(AtomicU64::new(10));
    let caller_read_seq = Arc::new(AtomicU64::new(0));
    let current_digest = Arc::new(Mutex::new("H1".to_owned()));
    let port = Arc::new(ManifestAndSeqFollowUpPort {
        latest_read_seq: Arc::clone(&latest_read_seq),
        caller_read_seq: Arc::clone(&caller_read_seq),
        current_digest: Arc::clone(&current_digest),
    });
    let run = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new("project".into()))))
        .with_decision(new_decision())
        .with_evidence(Arc::new(FixedEvidence))
        .with_follow_ups(port);

    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step("s1").unwrap();
    pass_required_check(&run, "s1");

    run.apply_follow_up_sync(ApplyFollowUpSync {
        latest_read_seq: 10,
        candidates: vec![candidate(
            "src/port.rs",
            FollowUpDisposition::Blocking,
            "h1",
            Some("H0"),
            Some(5),
        )],
        ..Default::default()
    })
    .unwrap();
    run.apply_follow_up_sync(ApplyFollowUpSync {
        edited_files: vec!["src/port.rs".into()],
        probed_current_hashes: BTreeMap::from([("src/port.rs".into(), Some("H1".into()))]),
        ..Default::default()
    })
    .unwrap();

    // Advance port read sequence and snapshot digest without calling apply_follow_up_sync manually.
    latest_read_seq.store(40, Ordering::SeqCst);
    *current_digest.lock().unwrap() = "H1_port".to_owned();

    let reopened = run
        .reopen_follow_ups(Some("s1"), &paths(&["src/port.rs"]), Some("port recheck"))
        .unwrap()
        .value
        .remove(0);
    assert_eq!(reopened.step_id, "s1");
    assert_eq!(reopened.follow_up.status, FollowUpStatus::Open);
    assert_eq!(reopened.follow_up.read_watermark_seq, 40);
    assert_eq!(reopened.follow_up.target_hash_at_open, None);

    let listed = &run.list_follow_ups(Some("s1")).unwrap()[0].follow_ups[0];
    assert_eq!(listed.status, FollowUpStatus::Open);
    assert_eq!(
        listed.target_hash_at_open.as_deref(),
        Some("H1_port"),
        "the next observation is the reopened baseline"
    );
    assert_eq!(
        run.complete_step("s1", vec![]).unwrap_err().kind(),
        "open_follow_ups"
    );

    caller_read_seq.store(41, Ordering::SeqCst);
    let done = run.complete_step("s1", vec![]).unwrap().value;
    assert_eq!(done.follow_ups[0].status, FollowUpStatus::LookedAt);
}

fn make_follow_up_item(
    path: &str,
    disposition: FollowUpDisposition,
    line: Option<u64>,
    column: Option<u32>,
    causes: Vec<FollowUpCause>,
) -> StepFollowUp {
    StepFollowUp {
        path: path.to_owned(),
        kind: FollowUpKind::Source,
        disposition,
        confidence: FollowUpConfidence::High,
        status: FollowUpStatus::Open,
        session_id: Some("sess-1".into()),
        causes,
        location: FollowUpLocation {
            line,
            column,
            excerpt: None,
        },
        target_hash_at_open: Some("th1".into()),
        read_watermark_seq: 1,
        affected_at_ms: 100,
        handed_to_step: None,
        handed_from_step: None,
        dismissal: None,
        resolved_target_hash: None,
    }
}

#[test]
fn apply_follow_up_sync_populates_caused_follow_ups_and_open_count() {
    let (_plan, run, _decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step_for_session("s1", Some("sess-1")).unwrap();

    let first = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            edited_files: vec!["src/same_wave.rs".into()],
            probed_current_hashes: BTreeMap::from([(
                "src/same_wave.rs".into(),
                Some("h-wave".into()),
            )]),
            candidates: vec![
                candidate("docs/a.md", FollowUpDisposition::Shown, "h1", None, None),
                candidate(
                    "src/same_wave.rs",
                    FollowUpDisposition::Blocking,
                    "h1",
                    Some("h-wave"),
                    Some(4),
                ),
                candidate(
                    "src/b.rs",
                    FollowUpDisposition::Blocking,
                    "h1",
                    Some("tb"),
                    Some(12),
                ),
                candidate(
                    "src/a.rs",
                    FollowUpDisposition::Blocking,
                    "h1",
                    Some("ta"),
                    Some(8),
                ),
            ],
            ..Default::default()
        })
        .unwrap()
        .value;

    assert_eq!(first.open_count, 3);
    assert_eq!(first.open_blocking_count, 2);
    let caused_paths: Vec<&str> = first
        .caused_follow_ups
        .iter()
        .map(|i| i.path.as_str())
        .collect();
    assert_eq!(caused_paths, vec!["src/b.rs", "src/a.rs", "docs/a.md"]);

    let mut refreshed_cand = candidate(
        "src/a.rs",
        FollowUpDisposition::Blocking,
        "h9",
        Some("ta"),
        Some(10),
    );
    refreshed_cand.causes = vec![FollowUpCause {
        source_path: "src/extra.rs".into(),
        source_hash: Some("h9".into()),
        symbol: Some("extra_fn".into()),
        symbol_change: Some("body_changed".into()),
        reason: "changed".into(),
    }];
    let refreshed = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            candidates: vec![refreshed_cand],
            ..Default::default()
        })
        .unwrap()
        .value;
    assert_eq!(refreshed.caused_follow_ups.len(), 1);
    assert_eq!(refreshed.caused_follow_ups[0].path, "src/a.rs");
    assert_eq!(refreshed.caused_follow_ups[0].causes.len(), 2);
}

#[test]
fn apply_follow_up_sync_excludes_unchanged_clears_and_foreign_sessions() {
    let (_plan, run, _decision) = composed_cases();
    run.set_goal("Goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    run.add_step(
        "s1".into(),
        "Step 1".into(),
        StepType::Implement,
        None,
        None,
    )
    .unwrap();
    run.start_step_for_session("s1", Some("sess-1")).unwrap();
    run.apply_follow_up_sync(ApplyFollowUpSync {
        session_id: Some("sess-1".into()),
        candidates: vec![
            candidate(
                "src/b.rs",
                FollowUpDisposition::Blocking,
                "h1",
                Some("tb"),
                Some(12),
            ),
            candidate("docs/a.md", FollowUpDisposition::Shown, "h1", None, None),
        ],
        ..Default::default()
    })
    .unwrap();

    let cleared = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            read_cleared: vec![ReadClearedFile {
                path: "src/b.rs".into(),
                resolved_hash: "tb".into(),
            }],
            ..Default::default()
        })
        .unwrap()
        .value;
    assert!(cleared.caused_follow_ups.is_empty());
    assert_eq!(cleared.open_count, 1);
    assert_eq!(cleared.open_blocking_count, 0);

    let repeat_unchanged = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            candidates: vec![candidate(
                "src/b.rs",
                FollowUpDisposition::Blocking,
                "h1",
                Some("tb"),
                Some(12),
            )],
            ..Default::default()
        })
        .unwrap()
        .value;
    assert!(repeat_unchanged.caused_follow_ups.is_empty());
    assert_eq!(repeat_unchanged.open_count, 1);

    let drifted = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-1".into()),
            candidates: vec![candidate(
                "src/b.rs",
                FollowUpDisposition::Blocking,
                "h2",
                Some("tb"),
                Some(14),
            )],
            ..Default::default()
        })
        .unwrap()
        .value;
    assert_eq!(drifted.reopened, vec!["src/b.rs"]);
    assert_eq!(drifted.caused_follow_ups.len(), 1);
    assert_eq!(drifted.caused_follow_ups[0].path, "src/b.rs");
    assert_eq!(drifted.open_count, 2);
    assert_eq!(drifted.open_blocking_count, 1);

    let foreign = run
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-foreign".into()),
            candidates: vec![candidate(
                "src/foreign.rs",
                FollowUpDisposition::Blocking,
                "hf",
                Some("tf"),
                None,
            )],
            ..Default::default()
        })
        .unwrap()
        .value;
    assert!(foreign.skipped_foreign_session);
    assert!(foreign.caused_follow_ups.is_empty());
    assert_eq!(foreign.open_count, 0);
}

#[test]
fn delivery_formatters_enforce_plain_language_and_strict_bounds() {
    assert_eq!(
        format_edit_follow_ups(
            &[],
            DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES,
            DEFAULT_EDIT_FOLLOW_UP_MAX_ITEMS
        ),
        None
    );
    assert_eq!(
        format_open_follow_up_count_line(0, 0),
        "Follow-ups: 0 open (all handled)."
    );
    assert_eq!(
        format_open_follow_up_count_line(3, 2),
        "Follow-ups: 3 open (2 required before finishing the step)."
    );
    assert_eq!(
        format_open_follow_up_count_line(2, 0),
        "Follow-ups: 2 open (none block finishing the step)."
    );
    assert!(!format_open_follow_up_count_line(3, 2).contains('\n'));

    let items = vec![
        make_follow_up_item(
            "docs/guide.md",
            FollowUpDisposition::Shown,
            None,
            None,
            vec![FollowUpCause {
                source_path: "src/lib.rs".into(),
                source_hash: None,
                symbol: None,
                symbol_change: None,
                reason: "Mentions updated behavior".into(),
            }],
        ),
        make_follow_up_item(
            "src/caller_one.rs",
            FollowUpDisposition::Blocking,
            Some(14),
            Some(9),
            vec![
                FollowUpCause {
                    source_path: "src/lib.rs".into(),
                    source_hash: Some("h1".into()),
                    symbol: Some("foo".into()),
                    symbol_change: Some("signature_changed".into()),
                    reason: "signature_changed".into(),
                },
                FollowUpCause {
                    source_path: "src/other.rs".into(),
                    source_hash: Some("h2".into()),
                    symbol: Some("bar".into()),
                    symbol_change: Some("body_changed".into()),
                    reason: "body_changed".into(),
                },
                FollowUpCause {
                    source_path: "src/third.rs".into(),
                    source_hash: Some("h3".into()),
                    symbol: Some("baz".into()),
                    symbol_change: Some("signature_and_body_changed".into()),
                    reason: "signature_and_body_changed".into(),
                },
            ],
        ),
        make_follow_up_item(
            "src/caller_two.rs",
            FollowUpDisposition::Blocking,
            Some(22),
            None,
            vec![FollowUpCause {
                source_path: "src/added.rs".into(),
                source_hash: None,
                symbol: Some("new_fn".into()),
                symbol_change: Some("added".into()),
                reason: String::new(),
            }],
        ),
    ];

    let full = format_edit_follow_ups(&items, DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES, 2).unwrap();
    assert!(
        full.contains("Follow-ups from this edit (3 total, 2 required before finishing the step):"),
        "{full}"
    );
    assert!(full.contains("- src/caller_one.rs:14:9 [required]: mentions `foo` (signature changed in src/lib.rs); mentions `bar` (changed in src/other.rs) (+1 more)"), "{full}");
    assert!(
        full.contains(
            "- src/caller_two.rs:22 [required]: mentions `new_fn` (added in src/added.rs)"
        ),
        "{full}"
    );
    assert!(full.contains("... and 1 more follow-up(s)."), "{full}");
    assert!(!full.contains("signature_changed"), "{full}");
    assert!(!full.contains("body_changed"), "{full}");
    assert!(!full.contains("signature_and_body_changed"), "{full}");

    let tight = format_edit_follow_ups(&items, 180, 10).unwrap();
    assert!(tight.len() <= 180, "len={} text={tight}", tight.len());
    assert!(
        tight.contains("... and 2 more follow-up(s) (1 required before finishing the step)."),
        "{tight}"
    );

    let shown_only =
        format_edit_follow_ups(&items[..1], DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES, 10).unwrap();
    assert!(
        shown_only
            .contains("Related places from this edit (1 total, none block finishing the step):"),
        "{shown_only}"
    );
    assert!(
        shown_only.contains("Mentions updated behavior (from src/lib.rs)"),
        "{shown_only}"
    );

    assert_eq!(format_outside_changes_message(&[], &items, 1600, 10), None);
    let outside_files: Vec<String> = (1..=7).map(|n| format!("src/f{n}.rs")).collect();
    let outside = format_outside_changes_message(&outside_files, &items, 260, 10).unwrap();
    assert!(outside.len() <= 260, "len={} text={outside}", outside.len());
    assert!(outside.starts_with("Changes made outside Magistr tools: src/f1.rs, src/f2.rs, src/f3.rs, src/f4.rs, src/f5.rs (+2 more)."), "{outside}");
    assert!(
        outside
            .contains("Follow-ups from this edit (3 total, 2 required before finishing the step):"),
        "{outside}"
    );
}

#[test]
fn format_edit_follow_ups_handles_utf8_truncation_and_deduplication() {
    let items = vec![
        make_follow_up_item(
            "src/dup.rs",
            FollowUpDisposition::Shown,
            None,
            None,
            vec![FollowUpCause {
                source_path: "src/a.rs".into(),
                source_hash: None,
                symbol: Some("alpha".into()),
                symbol_change: Some("added".into()),
                reason: String::new(),
            }],
        ),
        make_follow_up_item(
            "src/dup.rs",
            FollowUpDisposition::Blocking,
            Some(9),
            None,
            vec![FollowUpCause {
                source_path: "src/b_éééééééééé.rs".into(),
                source_hash: None,
                symbol: Some("beta_long_identifier_name".into()),
                symbol_change: Some("removed".into()),
                reason: String::new(),
            }],
        ),
    ];
    let formatted = format_edit_follow_ups(&items, 120, 10).unwrap();
    assert!(
        formatted.len() <= 120,
        "len={} text={formatted}",
        formatted.len()
    );
    assert!(formatted.contains("1 total, 1 required"), "{formatted}");
    assert!(formatted.contains("..."), "{formatted}");
}

async fn call_custom_with_session(
    client: &RunningService<RoleClient, TestClient>,
    method: &str,
    params: Option<Value>,
    session_id: &str,
) -> Result<Value, ServiceError> {
    let mut meta = RequestMetaObject::new();
    meta.insert("magistr/sessionId".into(), json!(session_id));
    let req = ClientRequest::CustomRequest(CustomRequest::new(method, params));
    let reply = client
        .peer()
        .send_cancellable_request(req, PeerRequestOptions::no_options().with_meta(meta))
        .await?
        .await_response()
        .await?;
    let ServerResult::CustomResult(res) = reply else {
        panic!("expected CustomResult, got {reply:?}");
    };
    Ok(res.0)
}

#[tokio::test]
async fn mcp_run_follow_up_report_tracks_transitions_and_sessions() {
    let run_uc = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new("proj".into()))))
        .with_decision(new_decision());
    run_uc
        .set_goal("Scope A".into(), vec![], vec![], "scope-a".into())
        .unwrap();
    run_uc
        .add_step(
            "s1".into(),
            "Step 1".into(),
            StepType::Implement,
            None,
            None,
        )
        .unwrap();
    run_uc.start_step_for_session("s1", Some("sess-a")).unwrap();

    let mut cfg = DecisionConfig::default();
    cfg.display.color_output = false;
    let unified = UnifiedService::new(
        DecisionService::new(ReasoningServer::new(cfg)),
        RunService::from_use_cases(run_uc.clone()),
        PlanService::new(PlanEngine::new("proj".into()), run_uc.clone()),
        RequestService::new(RequestEngine::new("proj".into())),
    );
    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    let handle = tokio::spawn(async move {
        let running = unified.serve(server_io).await.unwrap();
        let _ = running.waiting().await;
    });
    let client = TestClient.serve(client_io).await.unwrap();

    let steady_zero =
        call_custom_with_session(&client, "magistr/runFollowUpReport", None, "sess-a")
            .await
            .unwrap();
    assert_eq!(steady_zero["changed"], false);
    assert!(steady_zero.get("count_line").is_none());

    run_uc
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-a".into()),
            candidates: vec![
                candidate(
                    "src/one.rs",
                    FollowUpDisposition::Blocking,
                    "h1",
                    Some("t1"),
                    Some(5),
                ),
                candidate("docs/two.md", FollowUpDisposition::Shown, "h1", None, None),
            ],
            ..Default::default()
        })
        .unwrap();

    let peek = call_custom(
        &client,
        "magistr/runFollowUpReport",
        Some(json!({ "session_id": "sess-a", "acknowledge": false })),
    )
    .await
    .unwrap();
    assert_eq!(peek["previous_open_count"], 0);
    assert_eq!(peek["open_count"], 2);
    assert_eq!(peek["open_blocking_count"], 1);
    assert_eq!(peek["changed"], true);

    let ack_two = call_custom_with_session(&client, "magistr/runFollowUpReport", None, "sess-a")
        .await
        .unwrap();
    assert_eq!(ack_two["changed"], true);
    assert_eq!(
        ack_two["count_line"],
        "Follow-ups: 2 open (1 required before finishing the step)."
    );

    let steady_two = call_custom_with_session(&client, "magistr/runFollowUpReport", None, "sess-a")
        .await
        .unwrap();
    assert_eq!(steady_two["changed"], false);
    assert!(steady_two.get("count_line").is_none());

    let other_sess = call_custom_with_session(&client, "magistr/runFollowUpReport", None, "sess-b")
        .await
        .unwrap();
    assert_eq!(other_sess["open_count"], 0);
    assert_eq!(other_sess["changed"], false);

    run_uc
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-a".into()),
            read_cleared: vec![ReadClearedFile {
                path: "src/one.rs".into(),
                resolved_hash: "t1".into(),
            }],
            ..Default::default()
        })
        .unwrap();
    let one_left = call_custom_with_session(&client, "magistr/runFollowUpReport", None, "sess-a")
        .await
        .unwrap();
    assert_eq!(one_left["previous_open_count"], 2);
    assert_eq!(one_left["open_count"], 1);
    assert_eq!(one_left["open_blocking_count"], 0);
    assert_eq!(one_left["changed"], true);
    assert_eq!(
        one_left["count_line"],
        "Follow-ups: 1 open (none block finishing the step)."
    );

    run_uc
        .dismiss_follow_ups(Some("s1"), &paths(&["docs/two.md"]), "Reviewed")
        .unwrap();
    let zero_left = call_custom_with_session(&client, "magistr/runFollowUpReport", None, "sess-a")
        .await
        .unwrap();
    assert_eq!(zero_left["previous_open_count"], 1);
    assert_eq!(zero_left["open_count"], 0);
    assert_eq!(zero_left["changed"], true);
    assert_eq!(zero_left["count_line"], "Follow-ups: 0 open (all handled).");

    let _ = client.cancel().await;
    handle.abort();
}

#[test]
fn reported_open_follow_ups_survive_saved_cycles_reload_and_reset() {
    let dir = tempfile::tempdir().unwrap();
    let persistence = Persistence::new(&PersistenceConfig {
        enabled: true,
        data_dir: dir.path().into(),
    });
    let mut engine = RunEngine::new("proj".into()).with_persistence(persistence.clone());
    engine
        .set_goal("Scope A".into(), vec![], vec![], "scope-a".into())
        .unwrap();
    engine
        .add_step(
            "s1".into(),
            "Step 1".into(),
            StepType::Implement,
            None,
            None,
        )
        .unwrap();
    engine.start_step_for_session("s1", Some("sess-a")).unwrap();
    engine
        .apply_follow_up_sync(ApplyFollowUpSync {
            session_id: Some("sess-a".into()),
            candidates: vec![candidate(
                "src/one.rs",
                FollowUpDisposition::Blocking,
                "h1",
                Some("t1"),
                Some(5),
            )],
            ..Default::default()
        })
        .unwrap();

    let first_report = engine
        .report_session_follow_ups(Some("sess-a"), true)
        .unwrap();
    assert!(first_report.changed);
    assert_eq!(first_report.open_count, 1);

    engine
        .set_goal("Scope B".into(), vec![], vec![], "scope-b".into())
        .unwrap();
    let on_b = engine
        .report_session_follow_ups(Some("sess-a"), true)
        .unwrap();
    assert_eq!(on_b.previous_open_count, 0);
    assert_eq!(on_b.open_count, 0);
    assert!(!on_b.changed);

    engine
        .set_goal("Back to A".into(), vec![], vec![], "scope-a".into())
        .unwrap();
    assert_eq!(
        engine
            .probe_follow_ups(Some("sess-a"))
            .last_reported_open_count,
        1
    );
    let steady_on_a = engine
        .report_session_follow_ups(Some("sess-a"), true)
        .unwrap();
    assert!(!steady_on_a.changed);

    let reloaded = RunEngine::new("proj".into()).with_persistence(persistence);
    assert_eq!(
        reloaded
            .probe_follow_ups(Some("sess-a"))
            .last_reported_open_count,
        1
    );

    engine.reset().unwrap();
    assert_eq!(
        engine
            .probe_follow_ups(Some("sess-a"))
            .last_reported_open_count,
        0
    );
}
