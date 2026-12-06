//! Typed Run use cases, native persistence, and transport behavior.

use std::sync::{Arc, Mutex};

use magistr_workflow::run::RunService;
use magistr_workflow::run::application::{
    CheckExecution, CheckOutcome, CheckRequest, CheckSettlement, RunUseCases,
};
use magistr_workflow::run::domain::{check::CheckType, step::StepType};
use magistr_workflow::run::engine::RunEngine;
use magistr_workflow::run::mcp::handlers::{NoArgs, PlanAction, PlanArgs, RunArgs};
use magistr_workflow::run::persistence::{Persistence, PersistenceConfig};
use rmcp::handler::server::wrapper::Parameters;
use serde_json::{Value, json};

fn stored(root: &std::path::Path) -> RunUseCases {
    let persistence = Persistence::new(&PersistenceConfig {
        enabled: true,
        data_dir: root.into(),
    });
    RunUseCases::new(Arc::new(Mutex::new(
        RunEngine::new("project".into()).with_persistence(persistence),
    )))
}

fn planned(cases: &RunUseCases) {
    cases
        .set_goal("Current run".into(), vec![], vec![], "task:test".into())
        .unwrap();
    cases
        .add_step("verify".into(), "Verify".into(), StepType::Test, None, None)
        .unwrap();
    cases.start_step("verify").unwrap();
}

fn request() -> CheckRequest {
    CheckRequest {
        options: Default::default(),
        step_id: None,
        check_type: CheckType::Test,
        name: "test".into(),
        passed: None,
        details: "runner detail".into(),
        required: true,
        command: Some("exit 0".into()),
        report: None,
    }
}

fn outcome() -> CheckOutcome {
    CheckOutcome {
        passed: true,
        details: "completed execution output".into(),
        verified: true,
        command: Some("exit 0".into()),
        exit_code: Some(0),
        execution: CheckExecution::Exited { code: 0 },
        report: None,
        results: None,
    }
}

#[tokio::test]
async fn native_and_mcp_views_share_one_engine_and_response_contract() {
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    let args: magistr_workflow::run::mcp::handlers::RunOpenArgs =
        serde_json::from_value(json!({"description":"Goal"})).unwrap();
    assert_eq!(
        args.verification,
        magistr_workflow::run::domain::goal::VerificationMode::Focused
    );
    cases
        .set_goal("Goal".into(), vec![], vec![], "scope".into())
        .unwrap();
    assert_eq!(
        cases.snapshot().unwrap().goal.unwrap().verification,
        args.verification
    );
    let service = RunService::from_use_cases(cases.clone());
    assert!(Arc::ptr_eq(&cases.engine(), &service.engine()));
    let answer = service
        .arrange_steps(Parameters(PlanArgs {
            action: PlanAction::Add,
            step_id: "verify".into(),
            title: None,
            step_type: None,
            estimate: None,
            after: None,
            decision_thread: None,
        }))
        .await
        .unwrap();
    assert_eq!(
        answer.structured_content.unwrap()["value"],
        serde_json::to_value(cases.plan().unwrap()).unwrap()
    );
    assert_eq!(
        cases.snapshot().unwrap().steps[0].step_type,
        StepType::Implement
    );
    cases.start_step("verify").unwrap();
    let status = service.run_status(Parameters(NoArgs {})).await.unwrap();
    assert_eq!(
        status.structured_content.unwrap(),
        serde_json::to_value(cases.status().unwrap()).unwrap()
    );
    assert!(
        cases
            .start_step("verify")
            .unwrap_err()
            .to_string()
            .contains("already active")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn timed_out_checks_keep_the_resolved_budget_and_origin_after_reopen() {
    use magistr_workflow::run::application::TimeoutOrigin;
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    planned(&cases);
    let mut bounded = request();
    bounded.command = Some("sleep 30".into());
    bounded.options.timeout_secs = Some(1);
    bounded.options.timeout_origin = Some(TimeoutOrigin::Project);
    let admission = cases.admit_check(bounded).unwrap().value;
    assert_eq!(
        admission.request.options.timeout_origin,
        Some(TimeoutOrigin::PerCall)
    );
    let result = RunUseCases::execute_check(&admission).await;
    assert_eq!(result.execution, CheckExecution::TimedOut);
    assert!(!result.passed);
    let settled = cases.settle_check(admission, result).unwrap();
    let check_result = &settled.check_result().value;
    assert_eq!(check_result.options.timeout_secs, Some(1));
    assert_eq!(
        check_result.options.timeout_origin,
        Some(TimeoutOrigin::PerCall)
    );
    let reopened = stored(temp.path());
    let ledger = reopened.engine().lock().unwrap().check_results().clone();
    assert_eq!(
        ledger.get(&check_result.id).unwrap().as_ref(),
        Some(check_result)
    );
    let mut older = serde_json::to_value(check_result).unwrap();
    older.as_object_mut().unwrap().remove("options");
    let older: magistr_workflow::run::domain::check_result::CheckResult =
        serde_json::from_value(older).unwrap();
    assert_eq!(older.options.timeout_origin, None);
    assert_eq!(older.options.timeout_secs, None);
}

#[tokio::test]
async fn ordinary_completion_keeps_failed_required_checks_as_warnings() {
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    planned(&cases);
    let mut failed = outcome();
    failed.passed = false;
    failed.exit_code = Some(7);
    failed.execution = CheckExecution::Exited { code: 7 };
    cases.record_check(request(), failed).unwrap();
    let refusal = cases.complete_step("verify", vec![]).unwrap_err();
    assert_eq!(refusal.kind(), "required_checks_outstanding");
    assert!(refusal.message().contains("test"), "{refusal}");
    let service = RunService::from_use_cases(cases.clone());
    let report = service
        .run_finish(Parameters(RunArgs {
            artifacts: vec![],
            summary: None,
        }))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(
        report["value"],
        json!({ "status": "finished", "summary": null,
        "steps": { "total": 1, "done": 0 }, "artifacts_count": 0,
        "run_artifacts": [], "warnings": [
            "1 step(s) not completed: verify",
            "required checks failed: test (step: verify)"
        ],
        "recovered_failures": [], "outstanding_failures": ["test (step: verify)"] })
    );
    let restored = stored(temp.path());
    assert_eq!(
        serde_json::to_value(restored.status().unwrap()).unwrap()["goal"]["status"],
        "finished"
    );
}

#[tokio::test]
async fn check_result_keeps_its_admitted_step_when_active_step_changes() {
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    planned(&cases);
    let admission = cases.admit_check(request()).unwrap().value;
    cases.block_step("verify", "other work".into()).unwrap();
    cases
        .add_step("other".into(), "Other".into(), StepType::Test, None, None)
        .unwrap();
    cases.start_step("other").unwrap();
    let result = RunUseCases::execute_check(&admission).await;
    assert!(result.passed && result.verified);
    assert!(matches!(
        cases.settle_check(admission, result).unwrap(),
        CheckSettlement::Applied { .. }
    ));
    let snapshot = cases.snapshot().unwrap();
    assert_eq!(snapshot.active_step().unwrap().id, "other");
    assert_eq!(snapshot.steps[0].checks.len(), 1);
    assert!(snapshot.steps[1].checks.is_empty());
}

#[tokio::test]
async fn late_async_result_after_peer_rollover_is_returned_intact() {
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    planned(&cases);
    let admission = cases.admit_check(request()).unwrap().value;
    let admitted_run = admission.target.run_id.clone();
    let expected = serde_json::to_value(&admission).unwrap();
    let peer = stored(temp.path());
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, execution) = tokio::sync::oneshot::channel();
    let settling = cases.clone();
    let worker = tokio::spawn(async move {
        started.send(()).unwrap();
        let result = execution.await.unwrap();
        settling.settle_check(admission, result).unwrap()
    });
    ready.await.unwrap();
    let refusal = peer.complete_step("verify", vec![]).unwrap_err();
    assert_eq!(refusal.kind(), "required_checks_outstanding");
    assert!(refusal.message().contains("test"), "{refusal}");
    peer.finalize(vec![], None).unwrap();
    planned(&peer);
    assert_ne!(peer.admit_step(None).unwrap().run_id, admitted_run);
    release.send(outcome()).unwrap();
    let settlement = tokio::time::timeout(std::time::Duration::from_secs(3), worker)
        .await
        .unwrap()
        .unwrap();
    let CheckSettlement::Stale {
        admission,
        outcome: returned,
        check_result,
    } = settlement
    else {
        panic!("late run result applied");
    };
    assert_eq!(serde_json::to_value(&admission).unwrap(), expected);
    // The late result kept its own durable record under the original run.
    assert_eq!(check_result.value.id, admission.check_result_id);
    assert_eq!(check_result.value.target.run_id, admitted_run);
    assert!(!check_result.value.is_applied());
    assert!(check_result.value.passed());
    assert_eq!(
        serde_json::to_value(returned).unwrap(),
        serde_json::to_value(outcome()).unwrap()
    );
    assert!(cases.snapshot().unwrap().steps[0].checks.is_empty());
    assert!(
        stored(temp.path()).snapshot().unwrap().steps[0]
            .checks
            .is_empty()
    );
}

#[test]
fn step_removal_survives_stale_writer_and_reuse_gets_a_new_instance() {
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    planned(&cases);
    let admission = cases.admit_check(request()).unwrap().value;
    let stale = stored(temp.path());
    cases.block_step("verify", "replace step".into()).unwrap();
    cases.remove_step("verify").unwrap();
    assert!(stored(temp.path()).snapshot().unwrap().steps.is_empty());
    // Exercise the inherited merge path with an engine that has not refreshed.
    stale
        .engine()
        .lock()
        .unwrap()
        .add_step("other".into(), "Other".into(), StepType::Docs, None, None)
        .unwrap();
    assert!(
        stored(temp.path())
            .snapshot()
            .unwrap()
            .steps
            .iter()
            .all(|step| step.id != "verify")
    );
    cases
        .add_step(
            "verify".into(),
            "Replacement".into(),
            StepType::Test,
            None,
            None,
        )
        .unwrap();
    cases.start_step("verify").unwrap();
    assert_ne!(
        cases.admit_step(None).unwrap().step_instance,
        admission.target.step_instance
    );
    assert!(matches!(
        cases.settle_check(admission, outcome()).unwrap(),
        CheckSettlement::Stale { .. }
    ));
    assert!(
        stored(temp.path())
            .snapshot()
            .unwrap()
            .active_step()
            .unwrap()
            .checks
            .is_empty()
    );
}

#[test]
fn reset_during_execution_retains_the_committed_empty_run() {
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    planned(&cases);
    let admission = cases.admit_check(request()).unwrap().value;
    stored(temp.path()).reset().unwrap();
    let path = temp.path().join("run/sessions/project.json");
    let reset_bytes = std::fs::read(&path).unwrap();
    assert!(stored(temp.path()).snapshot().unwrap().steps.is_empty());
    assert!(matches!(
        cases.settle_check(admission, outcome()).unwrap(),
        CheckSettlement::Stale { .. }
    ));
    assert_eq!(
        std::fs::read(&path).unwrap(),
        reset_bytes,
        "late settlement cannot undo reset"
    );
}

#[test]
fn incomplete_execution_state_refuses_admission_and_preserves_the_record() {
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    planned(&cases);
    let path = temp.path().join("run/sessions/project.json");
    let mut incomplete: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    incomplete.as_object_mut().unwrap().remove("execution");
    let bytes = serde_json::to_vec(&incomplete).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let reopened = stored(temp.path());
    assert!(
        reopened.admit_step(None).is_err(),
        "a reader must not invent execution identity"
    );
    assert!(
        reopened.admit_check(request()).is_err(),
        "an incomplete record grants no check target"
    );
    assert_eq!(
        std::fs::read(path).unwrap(),
        bytes,
        "refusal never reconstructs the record"
    );
}

#[test]
fn editing_an_inflight_goal_keeps_its_run_and_admission() {
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    planned(&cases);
    let admission = cases.admit_check(request()).unwrap().value;
    cases
        .set_goal("Clarified goal".into(), vec![], vec![], "task:test".into())
        .unwrap();
    assert_eq!(cases.admit_step(None).unwrap(), admission.target);
    assert!(matches!(
        cases.settle_check(admission, outcome()).unwrap(),
        CheckSettlement::Applied { .. }
    ));
}

#[test]
fn invalid_check_arguments_are_refused_before_step_admission() {
    let cases = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new("empty".into()))));
    let mut invalid = request();
    invalid.command = None;
    let refused = cases.admit_check(invalid).unwrap_err();
    assert_eq!(refused.kind(), "invalid_args");
    assert_eq!(refused.effect(), "none");
    assert_eq!(refused.message(), "Provide a command or a check result.");
}

#[tokio::test]
async fn approval_defaults_and_refusals_match_the_mcp_adapter() {
    use magistr_workflow::run::application::ApprovalRequest;
    use magistr_workflow::run::mcp::handlers::{ApprovalOpenArgs, ApprovalWaitArgs};

    let cases = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new("headless".into()))));
    let service = RunService::from_use_cases(cases.clone());
    let request = ApprovalRequest {
        question: "Proceed?".into(),
        body: String::new(),
        options: None,
        default_key: Some("no".into()),
        timeout_secs: None,
    };
    let typed = cases.open_approval(request.clone()).await.unwrap();
    let wire = service
        .approval_open(Parameters(ApprovalOpenArgs {
            question: request.question,
            body: request.body,
            options: Value::Null,
            default_key: request.default_key,
            timeout_secs: request.timeout_secs,
        }))
        .await
        .unwrap();
    assert_eq!(
        wire.structured_content.unwrap(),
        serde_json::to_value(typed).unwrap()
    );
    let typed_error = cases.wait_approval("", None).await.unwrap_err();
    let wire_error = service
        .approval_wait(Parameters(ApprovalWaitArgs {
            approval_id: String::new(),
            wait_secs: None,
        }))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(wire_error["error_kind"], typed_error.kind());
    assert_eq!(wire_error["message"], typed_error.message());
}

#[test]
fn switching_scopes_restores_the_exact_unfinished_plan_across_restart() {
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    planned(&cases);
    let admitted = cases.admit_check(request()).unwrap().value;
    cases.settle_check(admitted, outcome()).unwrap();
    cases
        .block_step("verify", "Waiting for an answer".into())
        .unwrap();
    let original = serde_json::to_value(cases.snapshot().unwrap()).unwrap();

    cases
        .set_goal("Other work".into(), vec![], vec![], "task:other".into())
        .unwrap();
    assert!(cases.snapshot().unwrap().steps.is_empty());
    cases
        .add_step(
            "verify".into(),
            "Other verification".into(),
            StepType::Test,
            None,
            None,
        )
        .unwrap();
    cases.start_step("verify").unwrap();
    let other = serde_json::to_value(cases.snapshot().unwrap()).unwrap();

    let reopened = stored(temp.path());
    reopened
        .set_goal("Current run".into(), vec![], vec![], "task:test".into())
        .unwrap();
    assert_eq!(
        serde_json::to_value(reopened.snapshot().unwrap()).unwrap(),
        original
    );
    reopened
        .set_goal("Other work".into(), vec![], vec![], "task:other".into())
        .unwrap();
    assert_eq!(
        serde_json::to_value(reopened.snapshot().unwrap()).unwrap(),
        other
    );
}

#[tokio::test]
async fn mcp_scope_recovery_preserves_blocked_work_and_saved_goal_metadata() {
    use magistr_workflow::run::domain::goal::VerificationMode;
    use magistr_workflow::run::mcp::handlers::RunOpenArgs;

    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    cases
        .set_goal_with_verification(
            "Finish the benchmark".into(),
            vec!["Record every trial".into()],
            vec!["Preserve original evidence".into()],
            "benchmark".into(),
            VerificationMode::Focused,
        )
        .unwrap();
    cases
        .add_step(
            "trials".into(),
            "Run trials".into(),
            StepType::Test,
            None,
            None,
        )
        .unwrap();
    cases.start_step("trials").unwrap();
    let admitted = cases.admit_check(request()).unwrap().value;
    cases.settle_check(admitted, outcome()).unwrap();
    cases
        .block_step("trials", "Waiting for credentials".into())
        .unwrap();
    let benchmark = serde_json::to_value(cases.snapshot().unwrap()).unwrap();

    cases
        .set_goal_with_verification(
            "Read selected records".into(),
            vec!["Show all recorded content".into()],
            vec![],
            "task:rich-records".into(),
            VerificationMode::Focused,
        )
        .unwrap();
    cases
        .add_step(
            "render".into(),
            "Render records".into(),
            StepType::Implement,
            None,
            None,
        )
        .unwrap();
    cases.start_step("render").unwrap();
    let selected = serde_json::to_value(cases.snapshot().unwrap()).unwrap();

    // Recovery arguments seed only a new scope, never replace a saved goal.
    let reopened = stored(temp.path());
    let service = RunService::from_use_cases(reopened.clone());
    for (scope, expected) in [("benchmark", benchmark), ("task:rich-records", selected)] {
        let answer = service
            .run_open(Parameters(RunOpenArgs {
                description: "Newly supplied description".into(),
                acceptance_criteria: vec!["Newly supplied criterion".into()],
                constraints: vec!["Newly supplied constraint".into()],
                scope: scope.into(),
                verification: VerificationMode::Full,
            }))
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert_eq!(answer["value"], expected["goal"]);
        assert_eq!(
            serde_json::to_value(reopened.snapshot().unwrap()).unwrap(),
            expected
        );
        assert_eq!(
            serde_json::to_value(stored(temp.path()).snapshot().unwrap()).unwrap(),
            expected
        );
    }
}

#[test]
fn stale_writers_cannot_reselect_a_saved_plan_or_erase_its_latest_steps() {
    let temp = tempfile::tempdir().unwrap();
    let current = stored(temp.path());
    planned(&current);
    let mut stale =
        RunEngine::new("project".into()).with_persistence(Persistence::new(&PersistenceConfig {
            enabled: true,
            data_dir: temp.path().into(),
        }));
    current
        .add_step(
            "latest".into(),
            "Latest acknowledged step".into(),
            StepType::Implement,
            None,
            None,
        )
        .unwrap();
    current
        .set_goal("Other".into(), vec![], vec![], "task:other".into())
        .unwrap();
    let refused = stale
        .add_step(
            "stale".into(),
            "Stale mutation".into(),
            StepType::Implement,
            None,
            None,
        )
        .unwrap_err();
    assert_eq!(refused.kind(), "stale_target");
    let reopened = stored(temp.path());
    assert_eq!(
        reopened.snapshot().unwrap().goal.unwrap().scope,
        "task:other"
    );
    reopened
        .set_goal("Current run".into(), vec![], vec![], "task:test".into())
        .unwrap();
    let ids: Vec<_> = reopened
        .snapshot()
        .unwrap()
        .steps
        .into_iter()
        .map(|step| step.id)
        .collect();
    assert_eq!(ids, ["verify", "latest"]);
}

#[test]
fn a_reset_run_cannot_be_replaced_by_a_stale_track_selection() {
    let temp = tempfile::tempdir().unwrap();
    let cases = stored(temp.path());
    planned(&cases);
    cases
        .set_goal("Other".into(), vec![], vec![], "task:other".into())
        .unwrap();
    let mut stale =
        RunEngine::new("project".into()).with_persistence(Persistence::new(&PersistenceConfig {
            enabled: true,
            data_dir: temp.path().into(),
        }));
    cases.reset().unwrap();
    planned(&cases);
    let run = cases.snapshot().unwrap().run_id;
    let refused = stale
        .add_step(
            "stale".into(),
            "Stale step".into(),
            StepType::Test,
            None,
            None,
        )
        .unwrap_err();
    assert_eq!(refused.kind(), "stale_target");
    let actual = stored(temp.path()).snapshot().unwrap();
    assert_eq!(actual.run_id, run);
    assert_eq!(actual.steps.len(), 1);
}

struct FixedWitness(String);

impl magistr_workflow::run::application::SourceWitness for FixedWitness {
    fn observation(&self) -> magistr_workflow::run::application::SourceObservation {
        magistr_workflow::run::application::SourceObservation {
            inputs: Vec::new(),
            execution_digest: "exec-1".into(),
            workspace_root: self.0.clone(),
            workspace_generation: None,
            scheme: "fake/1".into(),
            policy_digest: "p".into(),
            revision: "r1".into(),
            source_digest: "r1".into(),
            config_digest: "c".into(),
            consistency: "optimistic".into(),
            captured_at_ms: 0,
        }
    }

    fn validate(&self) -> Result<magistr_workflow::run::application::SourceFreshness, String> {
        Ok(magistr_workflow::run::application::SourceFreshness::Unchanged)
    }
}

struct FixedEvidence(std::path::PathBuf);

impl magistr_workflow::run::application::EvidencePort for FixedEvidence {
    fn observe(
        &self,
    ) -> Result<Box<dyn magistr_workflow::run::application::SourceWitness>, String> {
        Ok(Box::new(FixedWitness(
            self.0.to_string_lossy().into_owned(),
        )))
    }

    fn required_checks(
        &self,
    ) -> Result<Vec<magistr_workflow::run::application::CheckContract>, String> {
        Ok(Vec::new())
    }
}

#[derive(Clone)]
struct UiTestClient;

impl rmcp::ClientHandler for UiTestClient {
    fn get_info(&self) -> rmcp::model::ClientConfig {
        let mut ext = rmcp::model::ExtensionCapabilities::new();
        ext.insert(
            magistr_workflow::mcp::AppViews::EXTENSION_ID.to_string(),
            rmcp::model::JsonObject::new(),
        );
        let mut info = rmcp::model::ClientConfig::default();
        info.capabilities = rmcp::model::ClientCapabilities::builder()
            .enable_extensions_with(ext)
            .build();
        info
    }
}

async fn spawn_run_service(
    cases: RunUseCases,
) -> (
    rmcp::service::RunningService<rmcp::RoleClient, UiTestClient>,
    tokio::task::JoinHandle<()>,
) {
    use rmcp::ServiceExt;
    let service = RunService::from_use_cases(cases);
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let handle = tokio::spawn(async move {
        let running = service.serve(server_io).await.expect("serve RunService");
        let _ = running.waiting().await;
    });
    let client = UiTestClient.serve(client_io).await.expect("connect client");
    (client, handle)
}

async fn call_run_tool(
    peer: &rmcp::service::Peer<rmcp::RoleClient>,
    name: &str,
    args: Value,
) -> rmcp::model::CallToolResult {
    peer.call_tool(
        rmcp::model::CallToolRequestParams::new(name.to_owned())
            .with_arguments(args.as_object().cloned().expect("object arguments")),
    )
    .await
    .unwrap_or_else(|error| panic!("{name} transport error: {error:?}"))
}

fn assert_finish_refused(
    result: &rmcp::model::CallToolResult,
    cases: &RunUseCases,
    step_id: &str,
    fragments: &[&str],
) {
    assert_eq!(
        result.is_error,
        Some(true),
        "expected MCP refusal: {result:?}"
    );
    assert!(
        result.meta.is_none(),
        "refused finish_step must emit no receipt: {:?}",
        result.meta
    );
    let sc = result
        .structured_content
        .as_ref()
        .expect("structured error content");
    assert_eq!(sc["error_kind"], "required_checks_outstanding");
    let message = sc["message"].as_str().expect("error message");
    for fragment in fragments {
        assert!(
            message.contains(fragment),
            "missing `{fragment}` in: {message}"
        );
    }
    let step = cases
        .snapshot()
        .unwrap()
        .steps
        .into_iter()
        .find(|s| s.id == step_id)
        .expect("step present");
    assert_eq!(
        step.status,
        magistr_workflow::run::domain::step::StepStatus::Active
    );
}

#[tokio::test]
async fn mcp_finish_step_refuses_failed_and_unverified_checks_without_receipt_and_allows_recovery_or_review()
 {
    use magistr_workflow::mcp::AppViews;
    use magistr_workflow::run::domain::step::StepStatus;

    let temp = tempfile::tempdir().unwrap();
    let persistence = Persistence::new(&PersistenceConfig {
        enabled: true,
        data_dir: temp.path().into(),
    });
    let cases = RunUseCases::new(Arc::new(Mutex::new(
        RunEngine::new("project".into()).with_persistence(persistence),
    )))
    .with_evidence(Arc::new(FixedEvidence(temp.path().to_path_buf())));
    planned(&cases);
    let (client, handle) = spawn_run_service(cases.clone()).await;
    let peer = client.peer();

    call_run_tool(
        peer,
        "check_step",
        json!({
            "step_id": "verify", "type": "test", "name": "unit",
            "command": "exit 1", "required": true
        }),
    )
    .await;
    let failed = call_run_tool(peer, "finish_step", json!({ "step_id": "verify" })).await;
    assert_finish_refused(&failed, &cases, "verify", &["unit"]);

    call_run_tool(
        peer,
        "check_step",
        json!({
            "step_id": "verify", "type": "test", "name": "claim",
            "passed": true, "required": true
        }),
    )
    .await;
    let unverified = call_run_tool(peer, "finish_step", json!({ "step_id": "verify" })).await;
    assert_finish_refused(
        &unverified,
        &cases,
        "verify",
        &["unit", "claim", "self-reported"],
    );

    for name in ["unit", "claim"] {
        call_run_tool(
            peer,
            "check_step",
            json!({
                "step_id": "verify", "type": "test", "name": name,
                "command": "exit 0", "required": true
            }),
        )
        .await;
    }
    let verified = call_run_tool(peer, "finish_step", json!({ "step_id": "verify" })).await;
    assert_ne!(
        verified.is_error,
        Some(true),
        "unexpected error: {verified:?}"
    );
    assert!(
        verified
            .meta
            .as_ref()
            .and_then(|m| m.get(AppViews::STEP_RECEIPT_META_KEY))
            .is_some()
    );
    assert_eq!(cases.snapshot().unwrap().steps[0].status, StepStatus::Done);

    cases
        .add_step(
            "review".into(),
            "Review".into(),
            StepType::Review,
            None,
            None,
        )
        .unwrap();
    cases.start_step("review").unwrap();
    call_run_tool(
        peer,
        "check_step",
        json!({
            "step_id": "review", "type": "review", "name": "code-review",
            "passed": true, "required": true
        }),
    )
    .await;
    let reviewed = call_run_tool(peer, "finish_step", json!({ "step_id": "review" })).await;
    assert_ne!(
        reviewed.is_error,
        Some(true),
        "unexpected error: {reviewed:?}"
    );
    assert!(
        reviewed
            .meta
            .as_ref()
            .and_then(|m| m.get(AppViews::STEP_RECEIPT_META_KEY))
            .is_some()
    );
    assert_eq!(cases.snapshot().unwrap().steps[1].status, StepStatus::Done);

    let _ = client.cancel().await;
    handle.abort();
}
