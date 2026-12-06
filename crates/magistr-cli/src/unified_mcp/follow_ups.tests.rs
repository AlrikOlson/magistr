use super::*;

use std::path::Path;
use std::sync::Arc;

use magistr_workspace::{
    commands::ScriptInterpreter,
    service::{WorkspaceOpenOptions, WorkspaceService},
};
use rmcp::{
    ClientHandler, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, ClientRequest, CustomRequest, CustomResult,
        Implementation, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
        ServerCapabilities, ServerConfig, ServerResult,
    },
    service::{RequestContext, RoleServer, RunningService},
};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::{
    mcp_tools::MagistrService,
    unified_mcp::{Access, catalog::Catalog, client::ForwardClient, service::Service},
    workspace_mcp::WorkspaceMcpService,
};

#[derive(Clone, Default)]
struct PlainClient;
impl ClientHandler for PlainClient {}

#[derive(Clone)]
struct TestWorkspaceProxy {
    inner: WorkspaceMcpService,
}

impl ServerHandler for TestWorkspaceProxy {
    fn get_info(&self) -> ServerConfig {
        self.inner.get_info()
    }

    fn supported_protocol_versions(&self) -> std::borrow::Cow<'static, [ProtocolVersion]> {
        self.inner.supported_protocol_versions()
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        self.inner.list_tools(request, context).await
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if request.name == "script"
            && request
                .arguments
                .as_ref()
                .and_then(|a| a.get("dryRun"))
                .and_then(Value::as_bool)
                == Some(true)
        {
            let src = request
                .arguments
                .as_ref()
                .and_then(|a| a.get("source"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let frame = eval_single_call_script(src);
            return Ok(CallToolResult::structured(json!({
                "ok": true,
                "results": [{ "value": frame }]
            }))
            .into());
        }
        self.inner.call_tool(request, context).await
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<CustomResult, ErrorData> {
        self.inner.on_custom_request(request, context).await
    }
}

fn eval_single_call_script(src: &str) -> Value {
    let start = src
        .find("const history = ")
        .map(|idx| idx + "const history = ".len())
        .expect("composition script must embed const history");
    let end = src[start..]
        .find(";\nlet cursor = 0;")
        .map(|offset| start + offset)
        .expect("composition script must terminate history array");
    let history: Vec<Value> =
        serde_json::from_str(&src[start..end]).expect("parse composition history");
    if let Some(first) = history.first() {
        return json!({ "kind": "done", "value": first["result"].clone() });
    }
    let marker = "return magistr.call(\"";
    let call_start = src.find(marker).expect("single magistr.call") + marker.len();
    let op_end = src[call_start..].find("\", ").expect("operation quote") + call_start;
    let op = &src[call_start..op_end];
    let args_start = op_end + 3;
    let args_end = src[args_start..].find(");").expect("call closing") + args_start;
    let args: Value = serde_json::from_str(&src[args_start..args_end]).expect("call args json");
    json!({ "kind": "call", "operation": op, "arguments": args })
}

fn write_rel(root: &Path, rel: &str, content: &str) {
    let target = root.join(rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(target, content).expect("write fixture");
}

fn setup_project(root: &Path) {
    std::fs::create_dir_all(root.join(".git")).expect("create .git");
    write_rel(
        root,
        ".magistr/project.json",
        &serde_json::to_string_pretty(&json!({
            "project": {"id": "unified-follow-ups-test", "name": "fixture", "description": "", "type": "cli"},
            "stack": {
                "language": "rust", "framework": "none", "package_manager": "cargo",
                "test_framework": "cargo-test", "linter": "clippy", "formatter": "rustfmt"
            },
            "checks": {"check": "true", "test": "true", "lint": "true"},
            "format": {"command": "true", "extensions": ["rs"]},
            "spec": {"file": "PLAN.md", "unchecked_pattern": "^\\s*- \\[ \\]"},
            "testing": {"companion_pattern": "{name}.tests.{ext}", "test_dir": "alongside"},
            "reference_repos": [],
            "state_prefix": "fixture",
            "plan_backend": "native"
        }))
        .expect("project.json"),
    );
    write_rel(
        root,
        "src/lib.rs",
        "#[cfg(test)]\n#[path = \"../tests/lib_test.rs\"]\nmod tests;\n\npub fn compute(x: i32) -> i32 {\n    x + 1\n}\n",
    );
    write_rel(
        root,
        "src/caller.rs",
        "use crate::lib::compute;\n\npub fn run_compute() -> i32 {\n    compute(41)\n}\n",
    );
    write_rel(
        root,
        "tests/lib_test.rs",
        "#[test]\nfn verifies_compute() {}\n",
    );
    write_rel(root, "notes.txt", "initial\n");
}

struct BridgeHarness {
    root: PathBufGuard,
    ws_service: Arc<WorkspaceService>,
    wf_client: RunningService<rmcp::RoleClient, ForwardClient>,
    ws_client: RunningService<rmcp::RoleClient, ForwardClient>,
    client_a: RunningService<rmcp::RoleClient, PlainClient>,
    client_b: RunningService<rmcp::RoleClient, PlainClient>,
    handles: Vec<JoinHandle<()>>,
}

struct PathBufGuard {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
}

impl BridgeHarness {
    async fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("project");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&root).expect("mkdir project");
        setup_project(&root);

        let tas = magistr_core::evidence::writer_config(&root, |_| None).with_data_dir(&data_dir);
        let wf_srv = MagistrService::new(root.clone(), &tas)
            .await
            .expect("open MagistrService");
        let ws_opts = WorkspaceOpenOptions::new(&root, "/nonexistent/magistr-worker")
            .with_network_override("0")
            .with_interpreter(ScriptInterpreter::from_bytes(
                include_bytes!("../../assets/qjs/qjs-wasi.wasm").to_vec(),
            ));
        let ws_service = Arc::new(
            WorkspaceService::open(ws_opts)
                .await
                .expect("open WorkspaceService"),
        );
        let ws_srv = TestWorkspaceProxy {
            inner: WorkspaceMcpService::new(Arc::clone(&ws_service)).expect("WorkspaceMcpService"),
        };

        let forward = ForwardClient::default();
        let (wf_server_io, wf_client_io) = tokio::io::duplex(256 * 1024);
        let wf_handle = tokio::spawn(async move {
            let running = wf_srv.serve(wf_server_io).await.expect("serve wf");
            let _ = running.waiting().await;
        });
        let wf_client = forward
            .clone()
            .serve(wf_client_io)
            .await
            .expect("connect wf");

        let (ws_server_io, ws_client_io) = tokio::io::duplex(256 * 1024);
        let ws_handle = tokio::spawn(async move {
            let running = ws_srv.serve(ws_server_io).await.expect("serve ws");
            let _ = running.waiting().await;
        });
        let ws_client = forward
            .clone()
            .serve(ws_client_io)
            .await
            .expect("connect ws");

        let catalog = Catalog::new(
            wf_client.list_all_tools().await.expect("wf tools"),
            ws_client.list_all_tools().await.expect("ws tools"),
        )
        .expect("catalog");
        let native_info = wf_client.peer_info().expect("wf peer_info");
        let mut info = ServerConfig::new(native_info.capabilities.clone());
        info.protocol_version = ProtocolVersion::V_2025_06_18;
        info.server_info = Implementation::new("magistr", env!("CARGO_PKG_VERSION"));
        info.capabilities = ServerCapabilities::builder().enable_tools().build();

        let (client_a, handle_a) = spawn_unified_client(
            wf_client.peer().clone(),
            ws_client.peer().clone(),
            catalog.clone(),
            "sess-a",
            forward.clone(),
            info.clone(),
        )
        .await;
        let (client_b, handle_b) = spawn_unified_client(
            wf_client.peer().clone(),
            ws_client.peer().clone(),
            catalog,
            "sess-b",
            forward,
            info,
        )
        .await;

        Self {
            root: PathBufGuard { _dir: dir, root },
            ws_service,
            wf_client,
            ws_client,
            client_a,
            client_b,
            handles: vec![wf_handle, ws_handle, handle_a, handle_b],
        }
    }

    async fn shutdown(self) {
        let _ = self.client_a.cancel().await;
        let _ = self.client_b.cancel().await;
        let _ = self.wf_client.cancel().await;
        let _ = self.ws_client.cancel().await;
        for handle in self.handles {
            let _ = handle.await;
        }
        if let Ok(ws_service) = Arc::try_unwrap(self.ws_service) {
            ws_service.shutdown().await.expect("shutdown workspace");
        }
    }
}

async fn spawn_unified_client(
    workflow: rmcp::Peer<rmcp::RoleClient>,
    workspace: rmcp::Peer<rmcp::RoleClient>,
    catalog: Catalog,
    session_id: &str,
    forward: ForwardClient,
    info: ServerConfig,
) -> (
    RunningService<rmcp::RoleClient, PlainClient>,
    JoinHandle<()>,
) {
    let handler = Service {
        workflow,
        workspace,
        catalog: Arc::new(tokio::sync::RwLock::new(catalog)),
        session_id: session_id.to_owned(),
        follow_up_sync_lock: Arc::new(tokio::sync::Mutex::new(())),
        access: Access::Full,
        forward,
        info,
    };
    let (srv_io, cli_io) = tokio::io::duplex(256 * 1024);
    let handle = tokio::spawn(async move {
        let running = handler.serve(srv_io).await.expect("serve unified");
        let _ = running.waiting().await;
    });
    let client = PlainClient.serve(cli_io).await.expect("connect unified");
    (client, handle)
}

async fn call_tool(
    client: &RunningService<rmcp::RoleClient, PlainClient>,
    name: &str,
    args: Value,
) -> CallToolResult {
    let mut req = CallToolRequestParams::new(name.to_owned());
    req.arguments = args.as_object().cloned();
    client.peer().call_tool(req).await.expect("call_tool")
}

#[tokio::test]
async fn unified_mcp_follow_up_bridge_enforces_watermarks_clearances_and_session_isolation() {
    let h = BridgeHarness::start().await;

    // Workspace tool surface stays untouched (10 core tools).
    let ws_tools = h.ws_client.list_all_tools().await.expect("ws tools");
    assert_eq!(ws_tools.len(), 10);

    // Unified Service must NOT expose internal follow-up custom requests externally,
    // while keeping tasks/list functional.
    let err = h
        .client_a
        .peer()
        .send_request(ClientRequest::CustomRequest(CustomRequest::new(
            "magistr/runFollowUpSync",
            Some(json!({})),
        )))
        .await
        .expect_err("magistr/runFollowUpSync must not be exposed on unified server");
    assert!(
        err.to_string().contains("METHOD_NOT_FOUND") || err.to_string().contains("-32601"),
        "unexpected error: {err:?}"
    );
    let tasks = h
        .client_a
        .peer()
        .send_request(ClientRequest::CustomRequest(CustomRequest::new(
            "tasks/list",
            None,
        )))
        .await
        .expect("tasks/list");
    assert!(matches!(tasks, ServerResult::CustomResult(_)));

    // Open a run with two steps (step-a for sess-a, step-b for sess-b).
    let opened = call_tool(
        &h.client_a,
        "execute",
        json!({ "source": "return magistr.call(\"run_open\", {\"description\": \"Verify follow-up bridge\"});" }),
    )
    .await;
    assert_ne!(opened.is_error, Some(true), "run_open failed: {opened:?}");

    assert_ne!(
        call_tool(
            &h.client_a,
            "arrange_steps",
            json!({ "action": "add", "step_id": "step-a", "title": "Session A step", "step_type": "implement" }),
        )
        .await
        .is_error,
        Some(true)
    );
    assert_ne!(
        call_tool(
            &h.client_a,
            "arrange_steps",
            json!({ "action": "add", "step_id": "step-b", "title": "Session B step", "step_type": "implement" }),
        )
        .await
        .is_error,
        Some(true)
    );

    // Pre-edit read of tests/lib_test.rs by sess-a MUST NOT clear post-edit follow-ups.
    let pre_read = call_tool(&h.client_a, "read", json!({ "file": "tests/lib_test.rs" })).await;
    assert_ne!(pre_read.is_error, Some(true));

    // Start step-a as sess-a (claims owner_session_id and establishes baseline).
    let start_a = call_tool(&h.client_a, "start_step", json!({ "step_id": "step-a" })).await;
    assert_ne!(start_a.is_error, Some(true));

    // Simulate a change to src/lib.rs + journaled edit on notes.txt as sess-a.
    write_rel(
        &h.root.root,
        "src/lib.rs",
        "#[cfg(test)]\n#[path = \"../tests/lib_test.rs\"]\nmod tests;\n\npub fn compute(x: i32, delta: i32) -> i32 {\n    x + delta\n}\n",
    );
    let edit_notes = call_tool(
        &h.client_a,
        "edit",
        json!({
            "op": "replace_text",
            "file": "notes.txt",
            "old": "initial",
            "new": "updated",
            "autoApply": true
        }),
    )
    .await;
    assert_ne!(
        edit_notes.is_error,
        Some(true),
        "edit failed: {edit_notes:?}"
    );

    // Now finish_step("step-a") MUST be refused with open_follow_ups!
    let finish_refused =
        call_tool(&h.client_a, "finish_step", json!({ "step_id": "step-a" })).await;
    let finish_val = client::value(&finish_refused);
    assert_eq!(finish_refused.is_error, Some(true), "{finish_val}");
    assert_eq!(finish_val["code"], "open_follow_ups", "{finish_val}");

    // Read tests/lib_test.rs AFTER the edit -> automatically clears tests/lib_test.rs to looked_at.
    let post_read = call_tool(&h.client_a, "read", json!({ "file": "tests/lib_test.rs" })).await;
    assert_ne!(post_read.is_error, Some(true));

    // Check run_status -> tests/lib_test.rs is looked_at, src/caller.rs is still open!
    let status = call_tool(
        &h.client_a,
        "execute",
        json!({ "source": "return magistr.call(\"run_status\", {});" }),
    )
    .await;
    let status_val = client::value(&status);
    let items = status_val["value"]["follow_ups"]
        .as_array()
        .expect("follow_ups array in run_status");
    let test_item = items
        .iter()
        .find(|f| f["step_id"] == "step-a" && f["path"] == "tests/lib_test.rs")
        .expect("tests/lib_test.rs item");
    assert_eq!(test_item["status"], "looked_at", "{test_item}");
    let caller_item = items
        .iter()
        .find(|f| f["step_id"] == "step-a" && f["path"] == "src/caller.rs")
        .expect("src/caller.rs item");
    assert_eq!(caller_item["status"], "open", "{caller_item}");

    // Put step-a into waiting so sess-b can start and finish step-b while step-a has open follow-ups.
    let block_a = call_tool(
        &h.client_a,
        "execute",
        json!({ "source": "return magistr.call(\"run_block_step\", {\"step_id\": \"step-a\", \"reason\": \"Wait for session B\"});" }),
    )
    .await;
    assert_ne!(block_a.is_error, Some(true), "block_a failed: {block_a:?}");

    let start_b = call_tool(&h.client_b, "start_step", json!({ "step_id": "step-b" })).await;
    assert_ne!(start_b.is_error, Some(true), "start_b failed: {start_b:?}");

    // Even if sess-b reads src/caller.rs and sess-a edits notes.txt, sess-b finishes cleanly
    // AND sess-b's read does NOT clear sess-a's open follow-up on src/caller.rs.
    let read_b = call_tool(&h.client_b, "read", json!({ "file": "src/caller.rs" })).await;
    assert_ne!(read_b.is_error, Some(true));
    let edit_a_concurrent = call_tool(
        &h.client_a,
        "edit",
        json!({
            "op": "replace_text",
            "file": "notes.txt",
            "old": "updated",
            "new": "updated-again",
            "autoApply": true
        }),
    )
    .await;
    assert_ne!(edit_a_concurrent.is_error, Some(true));

    let finish_b = call_tool(&h.client_b, "finish_step", json!({ "step_id": "step-b" })).await;
    assert_ne!(
        finish_b.is_error,
        Some(true),
        "session B must finish cleanly without seeing session A edits or follow-ups: {:?}",
        client::value(&finish_b)
    );

    // Resume step-a: sess-b's read did NOT clear src/caller.rs for sess-a!
    let resume_a = call_tool(&h.client_a, "start_step", json!({ "step_id": "step-a" })).await;
    assert_ne!(resume_a.is_error, Some(true));
    let still_refused = call_tool(&h.client_a, "finish_step", json!({ "step_id": "step-a" })).await;
    assert_eq!(still_refused.is_error, Some(true));
    assert_eq!(client::value(&still_refused)["code"], "open_follow_ups");

    // Dismiss src/caller.rs on step-a (with a decision note) and finish step-a cleanly.
    let decision = call_tool(
        &h.client_a,
        "execute",
        json!({
            "source": "return magistr.call(\"decision_record\", {\"estimated_total\": 1, \"purpose\": \"Review caller\", \"context\": \"Bridge test\", \"thought\": \"Verified caller\", \"outcome\": \"Safe\", \"next_action\": \"Dismiss\", \"rationale\": \"Verified in test\"});"
        }),
    )
    .await;
    assert_ne!(
        decision.is_error,
        Some(true),
        "decision failed: {decision:?}"
    );
    let dismiss = call_tool(
        &h.client_a,
        "execute",
        json!({
            "source": "return magistr.call(\"run_follow_up\", {\"action\": \"dismiss\", \"step_id\": \"step-a\", \"path\": \"src/caller.rs\", \"reason\": \"Verified signature in fixture\"});"
        }),
    )
    .await;
    assert_ne!(dismiss.is_error, Some(true), "dismiss failed: {dismiss:?}");

    let finish_ok = call_tool(&h.client_a, "finish_step", json!({ "step_id": "step-a" })).await;
    assert_ne!(
        finish_ok.is_error,
        Some(true),
        "step-a should finish once blocking follow-ups are cleared/dismissed: {:?}",
        client::value(&finish_ok)
    );

    h.shutdown().await;
}
