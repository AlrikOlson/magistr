//! End-to-end integration tests for `step-follow-up-list` over the real
//! `magistr mcp` unified server and real `--workspace-worker` parser process.

#[path = "support/magistr_command.rs"]
mod magistr_command;

#[path = "support/unified.rs"]
mod unified;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, RequestMetaObject};
use rmcp::service::{RoleClient, RunningService};
use serde_json::{Value, json};
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(30);

const LIB_RS_INITIAL: &str = "\
#[cfg(test)]
#[path = \"../tests/lib_test.rs\"]
mod tests;

pub fn compute_unique(x: i32) -> i32 {
    x + 1
}

pub fn shared_helper() -> i32 {
    1
}
";

const LIB_RS_EDITED: &str = "\
#[cfg(test)]
#[path = \"../tests/lib_test.rs\"]
mod tests;

pub fn compute_unique(x: i32, delta: i32) -> i32 {
    x + delta
}

pub fn shared_helper(seed: i32) -> i32 {
    seed + 1
}
";

const LIB_RS_EXTERNAL_DRIFT: &str = "\
#[cfg(test)]
#[path = \"../tests/lib_test.rs\"]
mod tests;

pub fn compute_unique(x: i32, delta: i32, scale: i32) -> i32 {
    (x + delta) * scale
}

pub fn shared_helper(seed: i32) -> i32 {
    seed + 1
}
";

const CALLER_RS: &str = "\
use crate::lib::compute_unique;

pub fn run_caller() -> i32 {
    compute_unique(10)
}
";

const OTHER_CALLER_RS: &str = "\
use crate::lib::compute_unique;

pub fn run_other() -> i32 {
    compute_unique(20)
}
";

const COMMON_RS: &str = "\
pub fn shared_helper() -> i32 {
    2
}
";

const LIB_TEST_RS: &str = "\
#[test]
fn verifies_compute() {
    let _ = crate::compute_unique(1);
}
";

const GUIDE_MD: &str = "\
# Guide

Call `compute_unique` with a single argument.
";

const UNRELATED_B_RS: &str = "\
pub fn process_beta(v: i32) -> i32 {
    v * 2
}
";

const UNRELATED_B_CALLER_RS: &str = "\
use crate::unrelated_b::process_beta;

pub fn run_beta() -> i32 {
    process_beta(3)
}
";

struct McpSession {
    child: tokio::process::Child,
    client: RunningService<RoleClient, ()>,
}

impl McpSession {
    async fn open(root: &Path, data_dir: &Path) -> Self {
        let mut std_cmd = magistr_command::magistr_command();
        std_cmd
            .args(["mcp", "--dir"])
            .arg(root)
            .env("MAGISTR_WORKFLOW_DATA_DIR", data_dir)
            .env("MAGISTR_WORKSPACE_NETWORK_FS", "0")
            .env_remove("MAGISTR_WORKSPACE_ORG_POLICY")
            .env_remove("MAGISTR_WORKSPACE_USER_CONFIG");
        let mut command = tokio::process::Command::from(std_cmd);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn magistr mcp");
        let stdin = child.stdin.take().expect("child stdin");
        let stdout = child.stdout.take().expect("child stdout");
        let client = tokio::time::timeout(WAIT, ().serve((stdout, stdin)))
            .await
            .expect("bounded MCP initialize")
            .expect("initialize against magistr mcp");
        Self { child, client }
    }

    async fn call_raw(&self, name: &str, args: Value, session_id: Option<&str>) -> (bool, Value) {
        let (public, args, composed) = unified::request(name, args);
        let mut request = CallToolRequestParams::new(public);
        request.arguments = args.as_object().cloned();
        if let Some(id) = session_id {
            let mut meta = RequestMetaObject::new();
            meta.insert("magistr/sessionId".to_owned(), json!(id));
            request.meta = Some(meta);
        }
        let result = tokio::time::timeout(WAIT, self.client.peer().call_tool(request))
            .await
            .expect("bounded MCP tool call")
            .expect("MCP tool response");
        let raw_err = result.is_error == Some(true);
        let structured = result.structured_content.clone().unwrap_or_else(|| {
            let text = result
                .content
                .iter()
                .find_map(|block| block.as_text().map(|t| t.text.as_str()))
                .expect("tool response content");
            serde_json::from_str(text).expect("tool response JSON")
        });
        let value = unified::value(structured, composed);
        let failed = raw_err || value["ok"] == false;
        (failed, value)
    }

    async fn call_ok(&self, name: &str, args: Value) -> Value {
        let (failed, value) = self.call_raw(name, args, None).await;
        assert!(!failed, "{name} unexpectedly failed: {value}");
        value
    }

    async fn call_err(&self, name: &str, args: Value) -> Value {
        let (failed, value) = self.call_raw(name, args, None).await;
        assert!(failed, "{name} unexpectedly succeeded: {value}");
        value
    }

    async fn call_session_ok(&self, name: &str, args: Value, session_id: &str) -> Value {
        let (failed, value) = self.call_raw(name, args, Some(session_id)).await;
        assert!(
            !failed,
            "{name} ({session_id}) unexpectedly failed: {value}"
        );
        value
    }

    async fn wait_for_warm_index(&self) {
        let deadline = Instant::now() + WAIT;
        loop {
            let status = self.call_ok("workspace_status", json!({})).await;
            let row = &status["results"][0];
            let index = &row["index"];
            let building = index["building"].as_bool().unwrap_or(true);
            let refresh_pending = index["refreshPending"].as_bool().unwrap_or(false);
            let generation = index["generation"].as_u64().unwrap_or(0);
            let freshness = index["freshness"].as_str().unwrap_or_default();
            let worker_stopped = row["worker"]["stopped"].as_bool().unwrap_or(true);
            if !building
                && !refresh_pending
                && generation > 0
                && freshness == "warm"
                && !worker_stopped
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "workspace index did not warm: {status}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn close(self) {
        let Self { mut child, client } = self;
        tokio::time::timeout(WAIT, client.cancel())
            .await
            .expect("bounded client cancel")
            .expect("client cancel");
        let status = tokio::time::timeout(WAIT, child.wait())
            .await
            .expect("bounded child exit")
            .expect("wait child");
        assert!(status.success(), "magistr mcp exited with {status}");
    }
}

fn setup_workspace(files: &[(&str, &str)]) -> (TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("project");
    let data_dir = tmp.path().join("workflow-state");
    std::fs::create_dir_all(root.join(".git")).expect("create .git");
    std::fs::create_dir_all(root.join(".magistr")).expect("create .magistr");
    let project_json = json!({
        "project": {
            "id": "unified-follow-ups-e2e",
            "name": "fixture",
            "description": "",
            "type": "cli"
        },
        "stack": {
            "language": "rust",
            "framework": "none",
            "package_manager": "cargo",
            "test_framework": "cargo-test",
            "linter": "clippy",
            "formatter": "rustfmt"
        },
        "checks": { "check": "exit 0", "test": "exit 0", "lint": "exit 0" },
        "format": { "command": "true", "extensions": ["rs"] },
        "testing": { "companion_pattern": "{name}.tests.{ext}", "test_dir": "alongside" },
        "reference_repos": [],
        "state_prefix": "fixture",
        "plan_backend": "native",
        "plan_exports": false
    });
    std::fs::write(
        root.join(".magistr/project.json"),
        serde_json::to_string_pretty(&project_json).expect("serialize project.json"),
    )
    .expect("write project.json");
    std::fs::write(
        root.join(".magistr/workspace.toml"),
        "[watcher]\nmode = \"poll\"\n",
    )
    .expect("write workspace.toml");
    for (rel, content) in files {
        let target = root.join(rel);
        std::fs::create_dir_all(target.parent().expect("parent dir")).expect("mkdir parent");
        std::fs::write(target, content).expect("write fixture file");
    }
    (tmp, root, data_dir)
}

async fn follow_ups(session: &McpSession) -> Vec<Value> {
    let status = session.call_ok("run_status", json!({})).await;
    status["follow_ups"].as_array().cloned().unwrap_or_default()
}

fn find_follow_up<'a>(items: &'a [Value], step_id: &str, path: &str) -> &'a Value {
    items
        .iter()
        .find(|item| item["step_id"] == step_id && item["path"] == path)
        .unwrap_or_else(|| panic!("missing follow-up ({step_id}, {path}) in {items:?}"))
}

async fn seed_run_with_steps(session: &McpSession, task_id: &str, steps: &[(&str, &str)]) {
    session
        .call_ok(
            "plan_add_task",
            json!({
                "id": task_id,
                "title": "Verify unified follow-ups",
                "status": "to_do",
                "priority": 100
            }),
        )
        .await;
    session
        .call_ok("plan_start_task", json!({ "id": task_id }))
        .await;
    session
        .call_ok(
            "run_open",
            json!({
                "description": "Follow-ups end-to-end",
                "scope": format!("task:{task_id}")
            }),
        )
        .await;
    for (step_id, step_type) in steps {
        session
            .call_ok(
                "arrange_steps",
                json!({
                    "action": "add",
                    "step_id": step_id,
                    "title": step_id,
                    "step_type": step_type
                }),
            )
            .await;
    }
}

async fn run_impl_step_transitions(session: &McpSession) {
    session
        .call_ok("start_step", json!({ "step_id": "impl" }))
        .await;

    // Pre-edit read MUST NOT clear post-edit follow-ups.
    session
        .call_ok("read", json!({ "file": "src/caller.rs" }))
        .await;

    session
        .call_ok(
            "write",
            json!({ "path": "src/lib.rs", "content": LIB_RS_EDITED }),
        )
        .await;

    let initial = follow_ups(session).await;
    for blocking in [
        "src/caller.rs",
        "src/other_caller.rs",
        "tests/lib_test.rs",
        "docs/guide.md",
    ] {
        let item = find_follow_up(&initial, "impl", blocking);
        assert_eq!(item["status"], "open", "{item}");
        assert_eq!(item["disposition"], "blocking", "{item}");
    }
    let shown = find_follow_up(&initial, "impl", "src/common.rs");
    assert_eq!(shown["status"], "open", "{shown}");
    assert_eq!(shown["disposition"], "shown", "{shown}");

    let refused = session
        .call_err("finish_step", json!({ "step_id": "impl" }))
        .await;
    assert_eq!(refused["code"], "open_follow_ups", "{refused}");
    let msg = refused["message"].as_str().expect("refusal message");
    for blocking in [
        "src/caller.rs",
        "src/other_caller.rs",
        "tests/lib_test.rs",
        "docs/guide.md",
    ] {
        assert!(msg.contains(blocking), "missing {blocking} in: {msg}");
    }
    assert!(!msg.contains("src/common.rs"), "shown item blocked: {msg}");

    session
        .call_ok("read", json!({ "file": "src/caller.rs" }))
        .await;
    session
        .call_ok(
            "edit",
            json!({
                "op": "replace_text",
                "file": "src/other_caller.rs",
                "old": "compute_unique(20)",
                "new": "compute_unique(20, 2)"
            }),
        )
        .await;
    let dismissed = session
        .call_ok(
            "run_follow_up",
            json!({
                "action": "dismiss",
                "paths": ["docs/guide.md"],
                "reason": "Doc uses example name only"
            }),
        )
        .await;
    let note_id = dismissed["decision_note"].as_u64().expect("decision_note");
    let note = session
        .call_ok("decision_get", json!({ "note": note_id }))
        .await;
    assert!(
        note["rationale"]
            .as_str()
            .expect("rationale")
            .contains("Doc uses example name only"),
        "{note}"
    );
    assert_eq!(note["run_ref"], "step:impl", "{note}");

    session
        .call_ok(
            "run_follow_up",
            json!({
                "action": "handoff",
                "paths": ["tests/lib_test.rs"],
                "to_step_id": "verify"
            }),
        )
        .await;

    let after = follow_ups(session).await;
    assert_eq!(
        find_follow_up(&after, "impl", "src/caller.rs")["status"],
        "looked_at"
    );
    assert_eq!(
        find_follow_up(&after, "impl", "src/other_caller.rs")["status"],
        "changed"
    );
    assert_eq!(
        find_follow_up(&after, "impl", "docs/guide.md")["status"],
        "dismissed"
    );
    assert_eq!(
        find_follow_up(&after, "impl", "tests/lib_test.rs")["status"],
        "handed_off"
    );
    assert_eq!(
        find_follow_up(&after, "verify", "tests/lib_test.rs")["status"],
        "open"
    );

    session
        .call_ok("finish_step", json!({ "step_id": "impl" }))
        .await;
}

async fn finish_verify_step_after_task_refusal(session: &McpSession, task_id: &str) {
    let task_refused = session
        .call_err("plan_complete_task", json!({ "id": task_id }))
        .await;
    let task_msg = task_refused["message"].as_str().expect("task refusal");
    assert!(
        task_msg.contains("tests/lib_test.rs") && task_msg.contains("verify"),
        "{task_msg}"
    );

    session
        .call_ok("start_step", json!({ "step_id": "verify" }))
        .await;
    session
        .call_ok(
            "edit",
            json!({
                "op": "replace_text",
                "file": "tests/lib_test.rs",
                "old": "crate::compute_unique(1)",
                "new": "crate::compute_unique(1, 1)"
            }),
        )
        .await;
    assert_eq!(
        find_follow_up(&follow_ups(session).await, "verify", "tests/lib_test.rs")["status"],
        "changed"
    );

    let check = session
        .call_ok(
            "check_step",
            json!({
                "step_id": "verify",
                "type": "test",
                "name": "unit",
                "command": "exit 0",
                "required": true
            }),
        )
        .await;
    assert_eq!(check["settlement"], "applied", "{check}");
    session
        .call_ok("finish_step", json!({ "step_id": "verify" }))
        .await;
}

async fn verify_external_drift_and_owner_reopen(session: &McpSession, root: &Path, task_id: &str) {
    // External write outside Magistr tools modifies the cause symbol signature again.
    std::fs::write(root.join("src/lib.rs"), LIB_RS_EXTERNAL_DRIFT).expect("external write");

    let reopened = follow_ups(session).await;
    for (step_id, path) in [
        ("impl", "src/caller.rs"),
        ("impl", "src/other_caller.rs"),
        ("impl", "docs/guide.md"),
        ("verify", "tests/lib_test.rs"),
    ] {
        assert_eq!(
            find_follow_up(&reopened, step_id, path)["status"],
            "open",
            "expected ({step_id}, {path}) to reopen after external edit"
        );
    }

    let drift_refused = session
        .call_err(
            "plan_complete_task",
            json!({ "id": task_id, "step_ref": "step:verify" }),
        )
        .await;
    let drift_msg = drift_refused["message"].as_str().expect("drift refusal");
    for path in [
        "src/caller.rs",
        "src/other_caller.rs",
        "docs/guide.md",
        "tests/lib_test.rs",
    ] {
        assert!(drift_msg.contains(path), "missing {path} in: {drift_msg}");
    }

    session
        .call_ok("read", json!({ "file": "src/caller.rs" }))
        .await;
    session
        .call_ok(
            "edit",
            json!({
                "op": "replace_text",
                "file": "src/other_caller.rs",
                "old": "compute_unique(20, 2)",
                "new": "compute_unique(20, 2, 1)"
            }),
        )
        .await;
    session
        .call_ok("read", json!({ "file": "tests/lib_test.rs" }))
        .await;
    let dismiss_again = session
        .call_ok(
            "run_follow_up",
            json!({
                "action": "dismiss",
                "step_id": "impl",
                "paths": ["docs/guide.md"],
                "reason": "Checked doc after external edit"
            }),
        )
        .await;
    let note2 = dismiss_again["decision_note"].as_u64().expect("note2");
    let fetched2 = session
        .call_ok("decision_get", json!({ "note": note2 }))
        .await;
    assert!(
        fetched2["rationale"]
            .as_str()
            .expect("rationale")
            .contains("Checked doc after external edit"),
        "{fetched2}"
    );

    // Criterion 4: owner reopens a dismissed follow-up on a Done step.
    let owner_reopen = session
        .call_ok(
            "run_follow_up",
            json!({
                "action": "reopen",
                "step_id": "impl",
                "paths": ["docs/guide.md"],
                "reason": "Owner spotted missed example"
            }),
        )
        .await;
    assert_eq!(
        owner_reopen["follow_ups"][0]["follow_up"]["status"], "open",
        "{owner_reopen}"
    );
    assert_eq!(
        owner_reopen["follow_ups"][0]["follow_up"]["dismissal"]["reopened_reason"],
        "Owner spotted missed example",
        "{owner_reopen}"
    );

    let owner_refused = session
        .call_err(
            "plan_complete_task",
            json!({ "id": task_id, "step_ref": "step:verify" }),
        )
        .await;
    assert!(
        owner_refused["message"]
            .as_str()
            .expect("owner refusal")
            .contains("docs/guide.md"),
        "{owner_refused}"
    );

    session
        .call_ok("read", json!({ "file": "docs/guide.md" }))
        .await;
    session
        .call_ok(
            "check_step",
            json!({
                "step_id": "verify",
                "type": "test",
                "name": "unit",
                "command": "exit 0",
                "required": true,
                "reuse": false
            }),
        )
        .await;

    verify_reopen_looked_at_blocks_until_reread(session, task_id).await;
    verify_reopen_changed_blocks_until_handled(session, task_id).await;

    let completed = session
        .call_ok(
            "plan_complete_task",
            json!({ "id": task_id, "step_ref": "step:verify" }),
        )
        .await;
    assert_eq!(completed["value"]["status"], "done", "{completed}");
}

async fn verify_reopen_changed_blocks_until_handled(session: &McpSession, task_id: &str) {
    assert_eq!(
        find_follow_up(&follow_ups(session).await, "impl", "src/other_caller.rs")["status"],
        "changed"
    );

    let reopened = session
        .call_ok(
            "run_follow_up",
            json!({
                "action": "reopen",
                "step_id": "impl",
                "paths": ["src/other_caller.rs"],
                "reason": "Re-verify edited caller"
            }),
        )
        .await;
    assert_eq!(
        reopened["follow_ups"][0]["follow_up"]["status"], "open",
        "{reopened}"
    );

    assert_eq!(
        find_follow_up(&follow_ups(session).await, "impl", "src/other_caller.rs")["status"],
        "open"
    );
    let refused = session
        .call_err(
            "plan_complete_task",
            json!({ "id": task_id, "step_ref": "step:verify" }),
        )
        .await;
    assert!(
        refused["message"]
            .as_str()
            .expect("refusal message")
            .contains("src/other_caller.rs"),
        "{refused}"
    );
    assert_eq!(
        find_follow_up(&follow_ups(session).await, "impl", "src/other_caller.rs")["status"],
        "open"
    );

    session
        .call_ok("read", json!({ "file": "src/other_caller.rs" }))
        .await;
    assert_eq!(
        find_follow_up(&follow_ups(session).await, "impl", "src/other_caller.rs")["status"],
        "looked_at"
    );
}

async fn verify_reopen_looked_at_blocks_until_reread(session: &McpSession, task_id: &str) {
    assert_eq!(
        find_follow_up(&follow_ups(session).await, "impl", "src/caller.rs")["status"],
        "looked_at"
    );

    // Advance the workspace read sequence while open_probes is empty so pre-reopen sync must still run.
    session
        .call_ok("read", json!({ "file": "src/common.rs" }))
        .await;

    let reopened = session
        .call_ok(
            "run_follow_up",
            json!({
                "action": "reopen",
                "step_id": "impl",
                "paths": ["src/caller.rs"],
                "reason": "Re-verify caller after earlier read"
            }),
        )
        .await;
    assert_eq!(
        reopened["follow_ups"][0]["follow_up"]["status"], "open",
        "{reopened}"
    );
    let watermark = reopened["follow_ups"][0]["follow_up"]["read_watermark_seq"]
        .as_u64()
        .expect("read_watermark_seq");
    assert!(
        watermark >= 2,
        "expected watermark >= latest read seq: {reopened}"
    );

    assert_eq!(
        find_follow_up(&follow_ups(session).await, "impl", "src/caller.rs")["status"],
        "open"
    );
    let refused = session
        .call_err(
            "plan_complete_task",
            json!({ "id": task_id, "step_ref": "step:verify" }),
        )
        .await;
    assert!(
        refused["message"]
            .as_str()
            .expect("refusal message")
            .contains("src/caller.rs"),
        "{refused}"
    );
    assert_eq!(
        find_follow_up(&follow_ups(session).await, "impl", "src/caller.rs")["status"],
        "open"
    );

    session
        .call_ok("read", json!({ "file": "src/caller.rs" }))
        .await;
    assert_eq!(
        find_follow_up(&follow_ups(session).await, "impl", "src/caller.rs")["status"],
        "looked_at"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unified_follow_ups_lifecycle_gates_reopen_and_decision_log() {
    let (_tmp, root, data_dir) = setup_workspace(&[
        ("src/lib.rs", LIB_RS_INITIAL),
        ("src/caller.rs", CALLER_RS),
        ("src/other_caller.rs", OTHER_CALLER_RS),
        ("src/common.rs", COMMON_RS),
        ("tests/lib_test.rs", LIB_TEST_RS),
        ("docs/guide.md", GUIDE_MD),
    ]);
    let session = McpSession::open(&root, &data_dir).await;
    session.wait_for_warm_index().await;

    seed_run_with_steps(&session, "t1", &[("impl", "implement"), ("verify", "test")]).await;
    run_impl_step_transitions(&session).await;
    finish_verify_step_after_task_refusal(&session, "t1").await;
    verify_external_drift_and_owner_reopen(&session, &root, "t1").await;

    session.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unified_follow_ups_isolate_concurrent_sessions_across_processes() {
    let (_tmp, root, data_dir) = setup_workspace(&[
        ("src/lib.rs", LIB_RS_INITIAL),
        ("src/caller.rs", CALLER_RS),
        ("tests/lib_test.rs", LIB_TEST_RS),
        ("src/unrelated_b.rs", UNRELATED_B_RS),
        ("src/unrelated_b_caller.rs", UNRELATED_B_CALLER_RS),
    ]);

    let session_a = McpSession::open(&root, &data_dir).await;
    session_a.wait_for_warm_index().await;
    let session_b = McpSession::open(&root, &data_dir).await;

    seed_run_with_steps(
        &session_a,
        "t-iso",
        &[("impl", "implement"), ("other", "implement")],
    )
    .await;
    session_a
        .call_ok("start_step", json!({ "step_id": "impl" }))
        .await;

    // Session B edits an unrelated file whose caller must NOT attach to Session A's step.
    let unrelated_edit = "\
pub fn process_beta(v: i32, factor: i32) -> i32 {
    v * factor
}
";
    session_b
        .call_ok(
            "write",
            json!({ "path": "src/unrelated_b.rs", "content": unrelated_edit }),
        )
        .await;

    // Session A edits src/lib.rs, creating blockers only for Session A's symbol callers.
    session_a
        .call_ok(
            "write",
            json!({ "path": "src/lib.rs", "content": LIB_RS_EDITED }),
        )
        .await;

    let items = follow_ups(&session_a).await;
    assert!(
        items
            .iter()
            .all(|f| f["path"] != "src/unrelated_b_caller.rs"),
        "foreign session change leaked into step follow-ups: {items:?}"
    );
    assert_eq!(
        find_follow_up(&items, "impl", "src/caller.rs")["status"],
        "open"
    );
    assert_eq!(
        find_follow_up(&items, "impl", "tests/lib_test.rs")["status"],
        "open"
    );

    // Foreign session read MUST NOT clear Session A's follow-up.
    session_b
        .call_ok("read", json!({ "file": "src/caller.rs" }))
        .await;
    let still_refused = session_a
        .call_err("finish_step", json!({ "step_id": "impl" }))
        .await;
    assert_eq!(still_refused["code"], "open_follow_ups", "{still_refused}");

    session_a
        .call_ok("read", json!({ "file": "src/caller.rs" }))
        .await;
    session_a
        .call_ok("read", json!({ "file": "tests/lib_test.rs" }))
        .await;
    session_a
        .call_ok("finish_step", json!({ "step_id": "impl" }))
        .await;

    // Also verify two explicit `_meta["magistr/sessionId"]` identities concurrently on one server.
    session_a
        .call_session_ok("start_step", json!({ "step_id": "other" }), "meta-alpha")
        .await;
    let unrelated_edit_2 = "\
pub fn process_beta(v: i32, factor: i32, bias: i32) -> i32 {
    v * factor + bias
}
";
    session_a
        .call_session_ok(
            "write",
            json!({ "path": "src/unrelated_b.rs", "content": unrelated_edit_2 }),
            "meta-beta",
        )
        .await;
    let after_meta = follow_ups(&session_a).await;
    assert!(
        after_meta
            .iter()
            .all(|f| !(f["step_id"] == "other" && f["path"] == "src/unrelated_b_caller.rs")),
        "foreign _meta session change leaked into other step: {after_meta:?}"
    );
    let (failed, done_other) = session_a
        .call_raw(
            "finish_step",
            json!({ "step_id": "other" }),
            Some("meta-alpha"),
        )
        .await;
    assert!(!failed, "meta-alpha finish_step failed: {done_other}");

    session_b.close().await;
    session_a.close().await;
}
