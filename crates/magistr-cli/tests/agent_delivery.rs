//! End-to-end integration tests for `agent-delivery` over the real `magistr`
//! binary (`magistr mcp` stdio server, real `--workspace-worker`, real
//! `magistr guard read|turn` subprocesses, and real `magistr init`).

#[path = "support/magistr_command.rs"]
mod magistr_command;

#[path = "support/unified.rs"]
mod unified;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use magistr_workflow::run::{DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES, DEFAULT_EDIT_FOLLOW_UP_MAX_ITEMS};
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
    RequestMetaObject,
};
use rmcp::service::{RoleClient, RunningService};
use rmcp::{ClientHandler, ServiceExt};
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
";

const LIB_RS_EDITED_BODY: &str = "\
pub fn compute_unique(x: i32, delta: i32) -> i32 {
    x + delta
}";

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

const EXTRA_RS_INITIAL: &str = "\
pub fn extra_unique(v: i32) -> i32 {
    v + 1
}
";

const EXTRA_RS_OUTSIDE_EDIT: &str = "\
pub fn extra_unique(v: i32, scale: i32) -> i32 {
    v * scale
}
";

const EXTRA_CALLER_RS: &str = "\
use crate::extra::extra_unique;

pub fn run_extra() -> i32 {
    extra_unique(5)
}
";

const LEGACY_GUARD_SCRIPT: &str = "\
#!/bin/sh
# magistr guard hook — scaffolded by `magistr init`.
event=\"${1:?usage: magistr-guard.sh <stop|commit|write>}\"
bin=\"${MAGISTR_BIN:-magistr}\"
err=$(\"$bin\" guard \"$event\" \"${CLAUDE_PROJECT_DIR:-.}\" 2>&1 >/dev/null)
exit $?
";

#[derive(Clone)]
struct NamedClient {
    name: &'static str,
}

impl ClientHandler for NamedClient {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new(self.name, "1.0.0"),
        )
    }
}

struct McpSession {
    child: tokio::process::Child,
    client: RunningService<RoleClient, NamedClient>,
}

impl McpSession {
    async fn open(root: &Path, data_dir: &Path, client_name: &'static str) -> Self {
        let mut std_cmd = magistr_command::magistr_command();
        let home = data_dir.parent().expect("data_dir parent");
        std_cmd
            .args(["mcp", "--dir"])
            .arg(root)
            .env("MAGISTR_WORKFLOW_DATA_DIR", data_dir)
            .env("XDG_DATA_HOME", home.join("xdg-data"))
            .env("XDG_CONFIG_HOME", home.join("xdg-config"))
            .env("MAGISTR_WORKSPACE_NETWORK_FS", "0")
            .env("NO_COLOR", "1")
            .env_remove("MAGISTR_WORKSPACE_ORG_POLICY")
            .env_remove("MAGISTR_WORKSPACE_USER_CONFIG")
            .env_remove("MAGISTR_LOG")
            .env_remove("MAGISTR_LOG_FILE");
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
        let client = tokio::time::timeout(
            WAIT,
            NamedClient { name: client_name }.serve((stdout, stdin)),
        )
        .await
        .expect("bounded MCP initialize")
        .expect("initialize against magistr mcp");
        Self { child, client }
    }

    async fn call_result_raw(
        &self,
        name: &str,
        args: Value,
        session_id: Option<&str>,
    ) -> (CallToolResult, bool, Value) {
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
        (result, failed, value)
    }

    async fn call_result_ok(&self, name: &str, args: Value) -> (CallToolResult, Value) {
        let (result, failed, value) = self.call_result_raw(name, args, None).await;
        assert!(!failed, "{name} unexpectedly failed: {value}");
        (result, value)
    }

    async fn call_ok(&self, name: &str, args: Value) -> Value {
        self.call_result_ok(name, args).await.1
    }

    async fn call_err(&self, name: &str, args: Value) -> Value {
        let (_, failed, value) = self.call_result_raw(name, args, None).await;
        assert!(failed, "{name} unexpectedly succeeded: {value}");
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

fn caller_source(idx: usize) -> String {
    format!(
        "use crate::lib::compute_unique;\n\npub fn run_caller_{idx}() -> i32 {{\n    compute_unique({idx})\n}}\n"
    )
}

fn many_caller_files() -> Vec<(String, String)> {
    let mut files = vec![
        ("src/lib.rs".to_owned(), LIB_RS_INITIAL.to_owned()),
        ("tests/lib_test.rs".to_owned(), LIB_TEST_RS.to_owned()),
        ("docs/guide.md".to_owned(), GUIDE_MD.to_owned()),
    ];
    for idx in 1..=12 {
        files.push((format!("src/caller_{idx}.rs"), caller_source(idx)));
    }
    files
}

fn setup_rust_fixture(files: &[(String, String)]) -> (TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("project");
    let data_dir = tmp.path().join("workflow-state");
    std::fs::create_dir_all(root.join(".git")).expect("create .git");
    std::fs::create_dir_all(root.join(".magistr")).expect("create .magistr");
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"agent-delivery-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write Cargo.toml");
    let project_json = json!({
        "project": {
            "id": "agent-delivery-e2e",
            "name": "agent-delivery-fixture",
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

async fn seed_active_step(session: &McpSession, task_id: &str, step_id: &str) {
    session
        .call_ok(
            "plan_add_task",
            json!({
                "id": task_id,
                "title": "Verify agent delivery",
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
                "description": "Agent delivery end-to-end",
                "scope": format!("task:{task_id}")
            }),
        )
        .await;
    session
        .call_ok(
            "arrange_steps",
            json!({
                "action": "add",
                "step_id": step_id,
                "title": step_id,
                "step_type": "implement"
            }),
        )
        .await;
    session
        .call_ok("start_step", json!({ "step_id": step_id }))
        .await;
}

fn assert_structured_and_primary_content_preserved(result: &CallToolResult) {
    let structured = result
        .structured_content
        .as_ref()
        .expect("structured_content must remain present");
    let primary = result.content[0]
        .as_text()
        .expect("content[0] must remain text");
    let parsed: Value = serde_json::from_str(&primary.text).expect("content[0] JSON");
    assert_eq!(parsed, *structured, "content[0] must stay untouched");
}

async fn edit_compute_unique(session: &McpSession) -> CallToolResult {
    let read_lib = session
        .call_result_ok("read", json!({ "file": "src/lib.rs" }))
        .await
        .0;
    assert_eq!(
        read_lib.content.len(),
        1,
        "pre-edit read with 0 open follow-ups must stay silent"
    );
    let lib_json = unified::value(
        read_lib
            .structured_content
            .clone()
            .expect("read structured_content"),
        false,
    );
    let expected_hash = lib_json["results"][0]["contentHash"]
        .as_str()
        .expect("src/lib.rs contentHash")
        .to_owned();

    let (edit_res, edit_val) = session
        .call_result_ok(
            "edit",
            json!({
                "op": "replace_body",
                "file": "src/lib.rs",
                "symbol": "compute_unique",
                "expectedHash": expected_hash,
                "content": LIB_RS_EDITED_BODY,
                "autoApply": true
            }),
        )
        .await;
    assert_structured_and_primary_content_preserved(&edit_res);
    assert_eq!(edit_val["ok"], true, "edit ok: {edit_val}");
    edit_res
}

fn assert_edit_follow_up_block(text: &str) {
    assert!(
        text.contains("src/lib.rs") && text.contains("compute_unique"),
        "expected cause naming src/lib.rs and compute_unique: {text}"
    );
    assert!(
        text.contains("src/caller_1.rs"),
        "expected caller location in follow-up block: {text}"
    );
    for raw_token in [
        "signature_changed",
        "body_changed",
        "signature_and_body_changed",
    ] {
        assert!(
            !text.contains(raw_token),
            "raw token {raw_token} leaked into user-facing text: {text}"
        );
    }
    assert!(
        text.len() <= DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES,
        "follow-up block exceeded {} bytes ({} bytes): {text}",
        DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES,
        text.len()
    );
    let item_lines = text.lines().filter(|line| line.starts_with("- ")).count();
    assert!(
        (1..=DEFAULT_EDIT_FOLLOW_UP_MAX_ITEMS).contains(&item_lines),
        "expected 1..={DEFAULT_EDIT_FOLLOW_UP_MAX_ITEMS} listed items, got {item_lines}: {text}"
    );
    assert!(
        text.contains("... and ") && text.contains(" more follow-up(s)"),
        "expected bounded remainder footer: {text}"
    );
}

fn parse_open_count_line(line: &str) -> usize {
    assert!(
        !line.contains('\n'),
        "count notice must be strictly a single line: {line}"
    );
    let rest = line
        .strip_prefix("Follow-ups: ")
        .unwrap_or_else(|| panic!("expected Follow-ups prefix: {line}"));
    let count_str = rest
        .split_whitespace()
        .next()
        .unwrap_or_else(|| panic!("expected open count number: {line}"));
    count_str
        .parse::<usize>()
        .unwrap_or_else(|err| panic!("invalid count in {line}: {err}"))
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

fn run_guard_command(
    root: &Path,
    data_dir: &Path,
    event: &str,
    stdin_payload: &Value,
) -> std::process::Output {
    let home = data_dir.parent().expect("data_dir parent");
    let mut cmd = magistr_command::magistr_command();
    cmd.args(["guard", event])
        .arg(root)
        .env("MAGISTR_WORKFLOW_DATA_DIR", data_dir)
        .env("XDG_DATA_HOME", home.join("xdg-data"))
        .env("XDG_CONFIG_HOME", home.join("xdg-config"))
        .env("MAGISTR_WORKSPACE_NETWORK_FS", "0")
        .env("NO_COLOR", "1")
        .env_remove("MAGISTR_WORKSPACE_ORG_POLICY")
        .env_remove("MAGISTR_WORKSPACE_USER_CONFIG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn magistr guard");
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().expect("guard stdin");
        stdin
            .write_all(stdin_payload.to_string().as_bytes())
            .expect("write guard stdin");
    }
    child.wait_with_output().expect("wait magistr guard")
}

fn find_backup_files(root: &Path, rel_suffix: &str) -> Vec<PathBuf> {
    let base = root.join(".magistr/upgrades/configuration");
    let Ok(entries) = std::fs::read_dir(&base) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok().map(|e| e.path().join(rel_suffix)))
        .filter(|path| path.is_file())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edit_replies_list_caused_follow_ups_with_bounds_and_other_replies_emit_single_line_deltas()
{
    let files = many_caller_files();
    let (_tmp, root, data_dir) = setup_rust_fixture(&files);
    let session = McpSession::open(&root, &data_dir, "test-client").await;
    session.wait_for_warm_index().await;
    seed_active_step(&session, "t-edit", "impl").await;

    // 1. Edit signature of compute_unique with 14 referencing files (> max 10 items).
    let edit_res = edit_compute_unique(&session).await;
    assert_eq!(
        edit_res.content.len(),
        2,
        "edit should append caused follow-ups block: {:?}",
        edit_res.content
    );
    let edit_text = &edit_res.content[1].as_text().expect("follow-up block").text;
    assert_edit_follow_up_block(edit_text);

    // 2. Immediately call search -> count already reported in edit reply, so stay silent.
    let (search_res, _) = session
        .call_result_ok("search", json!({ "query": "unrelated" }))
        .await;
    assert_structured_and_primary_content_preserved(&search_res);
    assert_eq!(
        search_res.content.len(),
        1,
        "search after edit with unchanged open count must be silent: {:?}",
        search_res.content
    );

    // 3. Read one affected caller -> single-line count delta (14 -> 13).
    let (read_res, _) = session
        .call_result_ok("read", json!({ "file": "src/caller_1.rs" }))
        .await;
    assert_structured_and_primary_content_preserved(&read_res);
    assert_eq!(
        read_res.content.len(),
        2,
        "read clearing a follow-up should emit count line: {:?}",
        read_res.content
    );
    let read_line = &read_res.content[1].as_text().expect("count line").text;
    let count_after_read = parse_open_count_line(read_line);
    assert_eq!(
        count_after_read, 13,
        "reading src/caller_1.rs should reduce 14 open follow-ups to 13: {read_line}"
    );

    // 4. Immediately call context (and discover) -> unchanged count stays silent.
    let (ctx_res, _) = session.call_result_ok("context", json!({})).await;
    assert_structured_and_primary_content_preserved(&ctx_res);
    assert_eq!(
        ctx_res.content.len(),
        1,
        "context with unchanged count must be silent: {:?}",
        ctx_res.content
    );

    let (disc_res, _) = session.call_result_ok("discover", json!({})).await;
    assert_eq!(
        disc_res.content.len(),
        1,
        "discover with unchanged count must be silent: {:?}",
        disc_res.content
    );

    // 5. Execute dismisses one item -> single-line count delta (13 -> 12).
    let (exec_one_res, exec_one_val) = session
        .call_result_ok(
            "execute",
            json!({
                "source": "return magistr.call(\"run_follow_up\", {\"action\": \"dismiss\", \"paths\": [\"docs/guide.md\"], \"reason\": \"Example signature only\"});"
            }),
        )
        .await;
    assert_structured_and_primary_content_preserved(&exec_one_res);
    assert_eq!(exec_one_val["ok"], true, "{exec_one_val}");
    assert_eq!(
        exec_one_res.content.len(),
        2,
        "execute reducing open count should emit single-line count notice: {:?}",
        exec_one_res.content
    );
    let line_12 = &exec_one_res.content[1]
        .as_text()
        .expect("count line 12")
        .text;
    assert_eq!(parse_open_count_line(line_12), 12, "{line_12}");

    // 6. Execute dismisses all remaining items -> single-line 0 open notice.
    let mut dismiss_calls = String::new();
    for idx in 2..=12 {
        dismiss_calls.push_str(&format!(
            "magistr.call(\"run_follow_up\", {{\"action\": \"dismiss\", \"paths\": [\"src/caller_{idx}.rs\"], \"reason\": \"Reviewed\"}});\n"
        ));
    }
    dismiss_calls.push_str(
        "return magistr.call(\"run_follow_up\", {\"action\": \"dismiss\", \"paths\": [\"tests/lib_test.rs\"], \"reason\": \"Reviewed\"});",
    );
    let (exec_clear_res, exec_clear_val) = session
        .call_result_ok(
            "execute",
            json!({
                "source": dismiss_calls,
                "maxOperations": 20
            }),
        )
        .await;
    assert_structured_and_primary_content_preserved(&exec_clear_res);
    assert_eq!(exec_clear_val["ok"], true, "{exec_clear_val}");
    assert_eq!(
        exec_clear_res.content.len(),
        2,
        "clearing remaining follow-ups should emit 0 open line: {:?}",
        exec_clear_res.content
    );
    let line_0 = &exec_clear_res.content[1]
        .as_text()
        .expect("count line 0")
        .text;
    assert!(!line_0.contains('\n'), "must be single line: {line_0}");
    assert_eq!(line_0, "Follow-ups: 0 open (all handled).");

    // 7. Following read/search reply stays silent at 0 open.
    let (after_read, _) = session
        .call_result_ok("read", json!({ "file": "src/caller_2.rs" }))
        .await;
    assert_eq!(
        after_read.content.len(),
        1,
        "read at 0 -> 0 must stay silent: {:?}",
        after_read.content
    );
    let (after_search, _) = session
        .call_result_ok("search", json!({ "query": "run_caller_2" }))
        .await;
    assert_eq!(
        after_search.content.len(),
        1,
        "search at 0 -> 0 must stay silent: {:?}",
        after_search.content
    );

    session.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claude_codex_cursor_copilot_receive_identical_replies_and_client_agnostic_init() {
    // 1. Verify `magistr init` configures all 4 agents against `magistr mcp`.
    let init_tmp = tempfile::tempdir().expect("init tempdir");
    let init_root = init_tmp.path().join("project");
    let init_home = init_tmp.path().join("home");
    std::fs::create_dir_all(init_root.join(".git")).expect("create .git");
    std::fs::create_dir_all(init_root.join("src")).expect("create src");
    std::fs::create_dir_all(init_root.join("tests")).expect("create tests");
    std::fs::create_dir_all(&init_home).expect("create home");
    std::fs::write(
        init_root.join("Cargo.toml"),
        "[package]\nname = \"init-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("Cargo.toml");
    std::fs::write(init_root.join("src/lib.rs"), LIB_RS_INITIAL).expect("lib.rs");
    std::fs::write(init_root.join("src/caller_1.rs"), caller_source(1)).expect("caller_1.rs");
    std::fs::write(init_root.join("tests/lib_test.rs"), LIB_TEST_RS).expect("lib_test.rs");

    let mut init_cmd = magistr_command::magistr_command();
    init_cmd
        .args([
            "init", "--yes", "--agent", "claude", "--agent", "codex", "--agent", "cursor",
            "--agent", "copilot",
        ])
        .arg(&init_root)
        .env("MAGISTR_WORKFLOW_DATA_DIR", init_home.join("workflow"))
        .env("XDG_DATA_HOME", init_home.join("xdg-data"))
        .env("XDG_CONFIG_HOME", init_home.join("xdg-config"))
        .env("MAGISTR_WORKSPACE_NETWORK_FS", "0")
        .env("NO_COLOR", "1");
    let init_out = init_cmd.output().expect("run magistr init");
    assert!(
        init_out.status.success(),
        "magistr init failed ({:?}):\nstdout: {}\nstderr: {}",
        init_out.status.code(),
        String::from_utf8_lossy(&init_out.stdout),
        String::from_utf8_lossy(&init_out.stderr)
    );

    // Claude / Cursor / Copilot share `.mcp.json` pointing to `magistr mcp --dir .`.
    let mcp_json: Value = serde_json::from_slice(
        &std::fs::read(init_root.join(".mcp.json")).expect("read .mcp.json"),
    )
    .expect("parse .mcp.json");
    assert_eq!(mcp_json["mcpServers"]["magistr"]["command"], "magistr");
    assert_eq!(
        mcp_json["mcpServers"]["magistr"]["args"],
        json!(["mcp", "--dir", "."])
    );
    assert!(init_root.join(".claude/settings.json").is_file());
    assert!(init_root.join(".claude/hooks/magistr-guard.sh").is_file());
    assert!(init_root.join("CLAUDE.md").is_file());

    let cursor_tools = std::fs::read_to_string(init_root.join(".cursor/rules/tools.mdc"))
        .expect("read cursor tools.mdc");
    assert!(cursor_tools.contains("discover"), "{cursor_tools}");
    assert!(init_root.join(".cursor/rules/workflow.mdc").is_file());

    let copilot_docs = std::fs::read_to_string(init_root.join(".github/copilot-instructions.md"))
        .expect("read copilot-instructions.md");
    assert!(copilot_docs.contains("discover"), "{copilot_docs}");

    // Codex configures `.codex/config.toml` pointing to `magistr mcp --dir .`.
    let codex_toml: toml::Value = toml::from_str(
        &std::fs::read_to_string(init_root.join(".codex/config.toml"))
            .expect("read .codex/config.toml"),
    )
    .expect("parse .codex/config.toml");
    assert_eq!(
        codex_toml["mcp_servers"]["magistr"]["command"].as_str(),
        Some("magistr")
    );
    assert_eq!(
        codex_toml["mcp_servers"]["magistr"]["args"],
        toml::Value::Array(vec![
            toml::Value::String("mcp".into()),
            toml::Value::String("--dir".into()),
            toml::Value::String(".".into()),
        ])
    );
    assert!(init_root.join("AGENTS.md").is_file());

    // 2. Drive identical edit + search + read across all 4 MCP client implementations.
    let files = many_caller_files();
    let clients = ["claude-code", "codex-cli", "cursor", "github-copilot-cli"];
    let mut baseline: Option<(String, String)> = None;

    for client_name in clients {
        let (_tmp, root, data_dir) = setup_rust_fixture(&files);
        let session = McpSession::open(&root, &data_dir, client_name).await;
        session.wait_for_warm_index().await;
        seed_active_step(&session, "t-client", "impl").await;

        let edit_res = edit_compute_unique(&session).await;
        assert_eq!(edit_res.content.len(), 2, "{client_name}: {edit_res:?}");
        let edit_block = edit_res.content[1]
            .as_text()
            .expect("edit follow-up block")
            .text
            .clone();
        assert_edit_follow_up_block(&edit_block);

        let (search_res, _) = session
            .call_result_ok("search", json!({ "query": "unrelated" }))
            .await;
        assert_eq!(
            search_res.content.len(),
            1,
            "{client_name}: search after edit must be silent"
        );

        let (read_res, _) = session
            .call_result_ok("read", json!({ "file": "src/caller_1.rs" }))
            .await;
        assert_eq!(read_res.content.len(), 2, "{client_name}: {read_res:?}");
        let read_line = read_res.content[1]
            .as_text()
            .expect("read count line")
            .text
            .clone();
        assert_eq!(parse_open_count_line(&read_line), 13, "{client_name}");

        session.close().await;

        if let Some((ref expected_edit, ref expected_read)) = baseline {
            assert_eq!(
                &edit_block, expected_edit,
                "edit follow-up reply differed for client {client_name}"
            );
            assert_eq!(
                &read_line, expected_read,
                "read count reply differed for client {client_name}"
            );
        } else {
            baseline = Some((edit_block, read_line));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claude_hooks_and_automatic_upgrade_handle_reads_and_outside_changes_while_mcp_runs() {
    let mut files = vec![
        ("src/lib.rs".to_owned(), LIB_RS_INITIAL.to_owned()),
        ("src/caller.rs".to_owned(), caller_source(1)),
        ("src/extra.rs".to_owned(), EXTRA_RS_INITIAL.to_owned()),
        ("src/extra_caller.rs".to_owned(), EXTRA_CALLER_RS.to_owned()),
    ];
    if cfg!(unix) {
        files.push(("src/other_caller.rs".to_owned(), caller_source(2)));
    }
    let (_tmp, root, data_dir) = setup_rust_fixture(&files);

    // Seed older `.claude/settings.json` (Stop + PreToolUse + custom entries) and older guard script.
    let legacy_settings = json!({
        "customTopLevel": { "flag": true },
        "permissions": {
            "allow": ["Read", "Bash(cargo:*)"],
            "deny": ["Bash(git stash:*)"]
        },
        "hooks": {
            "Stop": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh stop",
                            "timeout": 15
                        }
                    ]
                }
            ],
            "PreToolUse": [
                {
                    "matcher": "Bash",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh commit",
                            "timeout": 15
                        }
                    ]
                },
                {
                    "matcher": "Edit|Write|MultiEdit|NotebookEdit",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh write",
                            "timeout": 15
                        }
                    ]
                },
                {
                    "matcher": "WebFetch",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "custom-fetch-check.sh",
                            "timeout": 5
                        }
                    ]
                }
            ]
        }
    });
    let settings_before = format!(
        "{}\n",
        serde_json::to_string_pretty(&legacy_settings).expect("serialize legacy settings")
    );
    std::fs::create_dir_all(root.join(".claude/hooks")).expect("mkdir .claude/hooks");
    std::fs::write(root.join(".claude/settings.json"), &settings_before)
        .expect("write legacy settings");
    std::fs::write(
        root.join(".claude/hooks/magistr-guard.sh"),
        LEGACY_GUARD_SCRIPT,
    )
    .expect("write legacy hook");

    // 1. Start real `magistr mcp --dir <root>` -> automatically upgrades Claude setup on startup.
    let session = McpSession::open(&root, &data_dir, "claude-code").await;
    session.wait_for_warm_index().await;
    assert!(
        root.join(".magistr/workspace/server.lock").exists(),
        "live workspace server.lock should be held by magistr mcp"
    );

    let upgraded_settings: Value = serde_json::from_slice(
        &std::fs::read(root.join(".claude/settings.json")).expect("read upgraded settings"),
    )
    .expect("parse upgraded settings");
    assert_eq!(upgraded_settings["customTopLevel"], json!({ "flag": true }));
    assert_eq!(
        upgraded_settings["permissions"],
        legacy_settings["permissions"]
    );
    assert_eq!(
        upgraded_settings["hooks"]["PreToolUse"]
            .as_array()
            .expect("PreToolUse array")
            .len(),
        3,
        "custom WebFetch PreToolUse hook must be preserved"
    );
    let ups = upgraded_settings["hooks"]["UserPromptSubmit"]
        .as_array()
        .expect("UserPromptSubmit upgraded");
    assert_eq!(
        ups[0]["hooks"][0]["command"],
        "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh turn"
    );
    let post = upgraded_settings["hooks"]["PostToolUse"]
        .as_array()
        .expect("PostToolUse upgraded");
    assert_eq!(post[0]["matcher"], "Read");
    assert_eq!(
        post[0]["hooks"][0]["command"],
        "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh read"
    );

    let upgraded_hook = std::fs::read_to_string(root.join(".claude/hooks/magistr-guard.sh"))
        .expect("read upgraded hook");
    assert!(
        upgraded_hook.contains("<stop|commit|write|turn|read>")
            && upgraded_hook.contains("2>&1 1>&3")
            && !upgraded_hook.contains("2>&1 >/dev/null"),
        "hook script was not upgraded: {upgraded_hook}"
    );

    let settings_backups = find_backup_files(&root, ".claude/settings.json");
    assert!(
        settings_backups.iter().any(|path| {
            std::fs::read_to_string(path).ok().as_deref() == Some(settings_before.as_str())
        }),
        "expected backup of original .claude/settings.json under .magistr/upgrades/configuration/"
    );
    let hook_backups = find_backup_files(&root, ".claude/hooks/magistr-guard.sh");
    assert!(
        hook_backups.iter().any(|path| {
            std::fs::read_to_string(path).ok().as_deref() == Some(LEGACY_GUARD_SCRIPT)
        }),
        "expected backup of original .claude/hooks/magistr-guard.sh under .magistr/upgrades/configuration/"
    );

    // 2. Start active step and edit src/lib.rs -> creates open blocking follow-up on src/caller.rs.
    seed_active_step(&session, "t-hooks", "impl").await;
    let edit_res = edit_compute_unique(&session).await;
    assert_eq!(edit_res.content.len(), 2);

    let before_read = follow_ups(&session).await;
    assert_eq!(
        find_follow_up(&before_read, "impl", "src/caller.rs")["status"],
        "open"
    );

    // 3. While `magistr mcp` STILL runs, spawn `magistr guard read <root>` with PostToolUse(Read) JSON.
    let caller_abs = root.join("src/caller.rs");
    let read_payload = json!({
        "session_id": "claude-sess-1",
        "hook_event_name": "PostToolUse",
        "tool_name": "Read",
        "tool_input": {
            "file_path": caller_abs,
            "offset": 1,
            "limit": 20
        },
        "tool_response": {
            "type": "text",
            "file": {
                "filePath": root.join("src/caller.rs"),
                "startLine": 1,
                "numLines": 5
            }
        }
    });
    let guard_read = run_guard_command(&root, &data_dir, "read", &read_payload);
    assert!(
        guard_read.status.success(),
        "magistr guard read failed ({:?}): {}",
        guard_read.status.code(),
        String::from_utf8_lossy(&guard_read.stderr)
    );
    assert!(
        guard_read.stdout.is_empty(),
        "guard read must produce empty stdout, got: {}",
        String::from_utf8_lossy(&guard_read.stdout)
    );

    #[cfg(unix)]
    {
        let other_abs = root.join("src/other_caller.rs");
        let sh_payload = json!({
            "session_id": "claude-sess-1",
            "hook_event_name": "PostToolUse",
            "tool_name": "Read",
            "tool_input": {
                "file_path": other_abs,
                "offset": 1,
                "limit": 20
            },
            "tool_response": {
                "type": "text",
                "file": {
                    "filePath": root.join("src/other_caller.rs"),
                    "startLine": 1,
                    "numLines": 5
                }
            }
        });
        let home = data_dir.parent().expect("data_dir parent");
        let mut sh_cmd = std::process::Command::new("sh");
        sh_cmd
            .arg(root.join(".claude/hooks/magistr-guard.sh"))
            .arg("read")
            .env("MAGISTR_BIN", env!("CARGO_BIN_EXE_magistr"))
            .env("CLAUDE_PROJECT_DIR", &root)
            .env("MAGISTR_WORKFLOW_DATA_DIR", &data_dir)
            .env("XDG_DATA_HOME", home.join("xdg-data"))
            .env("XDG_CONFIG_HOME", home.join("xdg-config"))
            .env("MAGISTR_WORKSPACE_NETWORK_FS", "0")
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = sh_cmd.spawn().expect("spawn magistr-guard.sh read");
        {
            use std::io::Write;
            let mut stdin = child.stdin.take().expect("sh stdin");
            stdin
                .write_all(sh_payload.to_string().as_bytes())
                .expect("write sh stdin");
        }
        let sh_out = child.wait_with_output().expect("wait magistr-guard.sh");
        assert!(
            sh_out.status.success(),
            "magistr-guard.sh read failed ({:?}): {}",
            sh_out.status.code(),
            String::from_utf8_lossy(&sh_out.stderr)
        );
        assert!(
            sh_out.stdout.is_empty(),
            "magistr-guard.sh read must produce empty stdout, got: {}",
            String::from_utf8_lossy(&sh_out.stdout)
        );
    }

    let after_read = follow_ups(&session).await;
    assert_eq!(
        find_follow_up(&after_read, "impl", "src/caller.rs")["status"],
        "looked_at",
        "guard read must mark src/caller.rs as looked_at in live owner: {after_read:?}"
    );
    #[cfg(unix)]
    assert_eq!(
        find_follow_up(&after_read, "impl", "src/other_caller.rs")["status"],
        "looked_at",
        "magistr-guard.sh read must mark src/other_caller.rs as looked_at: {after_read:?}"
    );

    // 4. Modify `src/extra.rs` directly on disk outside Magistr's tools.
    std::fs::write(root.join("src/extra.rs"), EXTRA_RS_OUTSIDE_EDIT)
        .expect("outside edit extra.rs");

    // 5. Spawn `magistr guard turn <root>` -> emits UserPromptSubmit JSON with additionalContext.
    let turn_payload = json!({
        "session_id": "claude-sess-1",
        "hook_event_name": "UserPromptSubmit",
        "prompt": "next"
    });
    let guard_turn_1 = run_guard_command(&root, &data_dir, "turn", &turn_payload);
    assert!(
        guard_turn_1.status.success(),
        "magistr guard turn failed ({:?}): {}",
        guard_turn_1.status.code(),
        String::from_utf8_lossy(&guard_turn_1.stderr)
    );
    let turn_stdout = String::from_utf8(guard_turn_1.stdout).expect("utf8 turn stdout");
    let turn_json: Value = serde_json::from_str(turn_stdout.trim()).unwrap_or_else(|err| {
        panic!("expected valid JSON on guard turn stdout ({err}): {turn_stdout}")
    });
    assert_eq!(
        turn_json["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    let context = turn_json["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext string");
    assert!(
        context.contains("src/extra.rs"),
        "additionalContext should name outside-edited src/extra.rs: {context}"
    );
    assert!(
        context.contains("src/extra_caller.rs") && context.contains("extra_unique"),
        "additionalContext should name affected follow-up and cause: {context}"
    );

    // 6. Immediately spawn `magistr guard turn <root>` again with no changes -> empty stdout.
    let guard_turn_2 = run_guard_command(&root, &data_dir, "turn", &turn_payload);
    assert!(
        guard_turn_2.status.success(),
        "second guard turn failed ({:?}): {}",
        guard_turn_2.status.code(),
        String::from_utf8_lossy(&guard_turn_2.stderr)
    );
    assert!(
        guard_turn_2.stdout.is_empty(),
        "second guard turn with no outside changes must emit empty stdout, got: {}",
        String::from_utf8_lossy(&guard_turn_2.stdout)
    );

    // 7. Verify `finish_step` now blocks ONLY on src/extra_caller.rs (src/caller.rs stayed looked_at),
    //    and succeeds once src/extra_caller.rs is read.
    let refused = session
        .call_err("finish_step", json!({ "step_id": "impl" }))
        .await;
    assert_eq!(refused["code"], "open_follow_ups", "{refused}");
    let refused_msg = refused["message"].as_str().expect("refusal message");
    assert!(refused_msg.contains("src/extra_caller.rs"), "{refused_msg}");
    assert!(
        !refused_msg.contains("src/caller.rs"),
        "src/caller.rs was cleared by guard read and must not block finish_step: {refused_msg}"
    );

    session
        .call_ok("read", json!({ "file": "src/extra_caller.rs" }))
        .await;
    session
        .call_ok("finish_step", json!({ "step_id": "impl" }))
        .await;

    session.close().await;
}
