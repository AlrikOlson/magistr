use super::*;

use std::borrow::Cow;
use std::sync::Mutex;

use magistr_workflow::decision::DecisionService;
use magistr_workflow::decision::config::DecisionConfig;
use magistr_workflow::decision::engine::core::ReasoningServer;
use magistr_workflow::mcp::UnifiedService;
use magistr_workflow::plan::{PlanEngine, PlanService};
use magistr_workflow::request::{RequestEngine, RequestService};
use magistr_workflow::run::RunService;
use magistr_workflow::run::application::{
    CheckContract, EvidencePort, RunUseCases, SourceFreshness, SourceObservation, SourceWitness,
};
use magistr_workflow::run::domain::step::StepType;
use magistr_workflow::run::engine::RunEngine;
use rmcp::{
    ClientHandler,
    model::{
        ClientCapabilities, ClientConfig, ExtensionCapabilities, JsonObject, ResourceContents,
        ServerCapabilities, Tool,
    },
};
use serde_json::json;

#[test]
fn composed_results_preserve_both_wire_representations_and_failure() {
    let data = serde_json::json!({"ok":false,"receipts":[{"operation":"write","result":{"applied":true}}]});
    let result = response(data.clone(), true);
    assert_eq!(result.structured_content, Some(data.clone()));
    assert_eq!(
        serde_json::from_str::<Value>(&result.content[0].as_text().unwrap().text).unwrap(),
        data
    );
    assert_eq!(result.is_error, Some(true));
}

struct FixedWitness;

impl SourceWitness for FixedWitness {
    fn observation(&self) -> SourceObservation {
        SourceObservation {
            inputs: Vec::new(),
            execution_digest: "exec-digest-1".into(),
            workspace_root: ".".into(),
            workspace_generation: None,
            scheme: "test/1".into(),
            policy_digest: "policy-1".into(),
            revision: "rev-1".into(),
            source_digest: "src-1".into(),
            config_digest: "cfg-1".into(),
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
        Ok(Vec::new())
    }
}

fn build_workflow_unified() -> UnifiedService {
    let mut cfg = DecisionConfig::default();
    cfg.display.color_output = false;
    let mut engine = RunEngine::new("test-unified-mcp".into());
    engine
        .set_goal(
            "Verify unified MCP inline card forwarding".into(),
            vec![],
            vec![],
            "unified-inline".into(),
        )
        .expect("set goal");
    engine
        .add_step(
            "step-1".into(),
            "Verify inline cards through unified MCP".into(),
            StepType::Implement,
            None,
            None,
        )
        .expect("add step");
    engine.start_step("step-1").expect("start step");
    let use_cases =
        RunUseCases::new(Arc::new(Mutex::new(engine))).with_evidence(Arc::new(FixedEvidence));
    let run = RunService::from_use_cases(use_cases.clone());
    let plan = PlanService::new(PlanEngine::new("test-unified-mcp".into()), use_cases);
    let decision = DecisionService::new(ReasoningServer::new_for_project(
        cfg,
        "test-unified-mcp".into(),
    ));
    let sample_note: magistr_workflow::decision::domain::Note = serde_json::from_value(json!({
        "estimated_total": 2,
        "purpose": "Verify decision graph",
        "context": "Unified MCP test harness",
        "thought": "Decision log should return authored notes directly and through execute",
        "outcome": "Seeded decision note #1",
        "next_action": "Query decision_log",
        "rationale": "Real ReasoningServer round-trip"
    }))
    .expect("valid sample decision note");
    decision
        .use_cases()
        .record(sample_note)
        .expect("seed decision note");
    UnifiedService::new(
        decision,
        run,
        plan,
        RequestService::new(RequestEngine::new("test-unified-mcp".into())),
    )
}

type ObservedCapabilities = Arc<Mutex<Vec<(String, Option<ClientCapabilities>)>>>;

#[derive(Clone)]
struct StubWorkflow {
    unified: UnifiedService,
    context_payload: Value,
    plan_status_payload: Value,
    observed_capabilities: ObservedCapabilities,
}

impl ServerHandler for StubWorkflow {
    fn get_info(&self) -> ServerConfig {
        self.unified.get_info()
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        self.unified.supported_protocol_versions()
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let mut result = self.unified.list_tools(request, context).await?;
        result.tools.push(Tool::new(
            "magistr_context",
            "Read current project, work and verification context.",
            Arc::new(
                json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                })
                .as_object()
                .expect("object schema")
                .clone(),
            ),
        ));
        if !result.tools.iter().any(|t| t.name == "plan_status") {
            result.tools.push(Tool::new(
                "plan_status",
                "Search titles, descriptions and acceptance.",
                Arc::new(
                    json!({
                        "type": "object",
                        "properties": {},
                        "additionalProperties": true
                    })
                    .as_object()
                    .expect("object schema")
                    .clone(),
                ),
            ));
        }
        Ok(result)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        self.observed_capabilities
            .lock()
            .expect("observed_capabilities lock")
            .push((request.name.to_string(), context.client_capabilities()));
        if request.name == "magistr_context" {
            let mut result =
                CallToolResult::success(vec![ContentBlock::text(self.context_payload.to_string())]);
            result.structured_content = Some(self.context_payload.clone());
            return Ok(result.into());
        }
        if request.name == "plan_status" {
            let mut result = CallToolResult::success(vec![ContentBlock::text(
                self.plan_status_payload.to_string(),
            )]);
            result.structured_content = Some(self.plan_status_payload.clone());
            return Ok(result.into());
        }
        self.unified.call_tool(request, context).await
    }

    async fn list_resources(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        self.unified.list_resources(request, context).await
    }

    async fn list_resource_templates(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        self.unified.list_resource_templates(request, context).await
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        self.unified.read_resource(request, context).await
    }
}

#[derive(Clone)]
struct StubWorkspace;

impl ServerHandler for StubWorkspace {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let schema = Arc::new(
            json!({ "type": "object", "properties": {} })
                .as_object()
                .expect("object schema")
                .clone(),
        );
        let tools = ["search", "read", "edit", "write"]
            .into_iter()
            .map(|name| Tool::new(name, format!("Stub {name}"), Arc::clone(&schema)))
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if request.name == "script" {
            let src = request
                .arguments
                .as_ref()
                .and_then(|args| args.get("source"))
                .and_then(Value::as_str)
                .unwrap_or_default();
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
            let frame = if let Some(first) = history.first() {
                json!({ "kind": "done", "value": first["result"].clone() })
            } else if src.contains("magistr.call('decision_log'")
                || src.contains("magistr.call(\"decision_log\"")
            {
                json!({ "kind": "call", "operation": "decision_log", "arguments": {} })
            } else {
                json!({ "kind": "done", "value": Value::Null })
            };
            return Ok(CallToolResult::structured(json!({
                "ok": true,
                "results": [{ "value": frame }]
            }))
            .into());
        }
        Ok(CallToolResult::success(vec![ContentBlock::text(
            json!({ "stub": request.name }).to_string(),
        )])
        .into())
    }
}

#[derive(Clone)]
struct CapabilityClient {
    enable_ui: bool,
}

impl ClientHandler for CapabilityClient {
    fn get_info(&self) -> ClientConfig {
        let mut info = ClientConfig::default();
        if self.enable_ui {
            let mut ext = ExtensionCapabilities::new();
            ext.insert(AppViews::EXTENSION_ID.to_string(), JsonObject::new());
            info.capabilities = ClientCapabilities::builder()
                .enable_extensions_with(ext)
                .build();
        }
        info
    }
}

struct TestHarness {
    client: RunningService<RoleClient, CapabilityClient>,
    catalog: Catalog,
    expected_resources: ListResourcesResult,
    expected_pinned: rmcp::model::ReadResourceResult,
    observed_capabilities: ObservedCapabilities,
    workflow_client: RunningService<RoleClient, ForwardClient>,
    workspace_client: RunningService<RoleClient, ForwardClient>,
    handles: Vec<JoinHandle<()>>,
}

impl TestHarness {
    async fn start(enable_ui: bool, context_payload: Value, plan_status_payload: Value) -> Self {
        let forward = ForwardClient::default();
        let observed_capabilities = Arc::new(Mutex::new(Vec::new()));
        let workflow_srv = StubWorkflow {
            unified: build_workflow_unified(),
            context_payload,
            plan_status_payload,
            observed_capabilities: Arc::clone(&observed_capabilities),
        };
        let (wf_server_io, wf_client_io) = tokio::io::duplex(256 * 1024);
        let wf_handle = tokio::spawn(async move {
            let running = workflow_srv.serve(wf_server_io).await.expect("serve wf");
            let _ = running.waiting().await;
        });
        let workflow_client = forward
            .clone()
            .serve(wf_client_io)
            .await
            .expect("connect wf");

        let (ws_server_io, ws_client_io) = tokio::io::duplex(256 * 1024);
        let ws_handle = tokio::spawn(async move {
            let running = StubWorkspace.serve(ws_server_io).await.expect("serve ws");
            let _ = running.waiting().await;
        });
        let workspace_client = forward
            .clone()
            .serve(ws_client_io)
            .await
            .expect("connect ws");

        let catalog = Catalog::new(
            workflow_client.list_all_tools().await.expect("wf tools"),
            workspace_client.list_all_tools().await.expect("ws tools"),
        )
        .expect("build catalog");
        let expected_resources = workflow_client
            .list_resources(None)
            .await
            .expect("wf resources");
        let expected_pinned = workflow_client
            .read_resource(ReadResourceRequestParams::new("decisions://pinned"))
            .await
            .expect("wf pinned");

        let native_info = workflow_client.peer_info().expect("workflow peer_info");
        let mut info = ServerConfig::new(native_info.capabilities.clone());
        info.protocol_version = ProtocolVersion::V_2025_06_18;
        info.server_info = Implementation::new("magistr", env!("CARGO_PKG_VERSION"));

        let handler = Service {
            workflow: workflow_client.peer().clone(),
            workspace: workspace_client.peer().clone(),
            catalog: Arc::new(tokio::sync::RwLock::new(catalog.clone())),
            session_id: "test-unified-session".to_owned(),
            follow_up_sync_lock: Arc::new(tokio::sync::Mutex::new(())),
            fallback_snapshots: Arc::default(),
            access: super::super::Access::Full,
            forward,
            info,
        };

        let (svc_server_io, svc_client_io) = tokio::io::duplex(256 * 1024);
        let svc_handle = tokio::spawn(async move {
            let transport = crate::mcp_tools::protocol_cap::ProtocolCap::new(
                &handler,
                rmcp::transport::IntoTransport::<RoleServer, std::io::Error, _>::into_transport(
                    svc_server_io,
                ),
            );
            let running = handler.serve(transport).await.expect("serve unified");
            let _ = running.waiting().await;
        });

        let client = CapabilityClient { enable_ui }
            .serve(svc_client_io)
            .await
            .expect("connect outer client");

        Self {
            client,
            catalog,
            expected_resources,
            expected_pinned,
            observed_capabilities,
            workflow_client,
            workspace_client,
            handles: vec![svc_handle, wf_handle, ws_handle],
        }
    }

    async fn shutdown(self) {
        let _ = self.client.cancel().await;
        let _ = self.workflow_client.cancel().await;
        let _ = self.workspace_client.cancel().await;
        for handle in self.handles {
            handle.abort();
        }
    }
}

fn call_params(name: &str, args: Value) -> CallToolRequestParams {
    CallToolRequestParams::new(name.to_owned())
        .with_arguments(args.as_object().cloned().expect("object arguments"))
}

fn normalize_finish_timestamps(value: &mut Value) {
    if let Some(obj) = value.as_object_mut() {
        for key in ["started_at", "completed_at"] {
            if let Some(v) = obj.get_mut(key)
                && v.is_string()
            {
                *v = Value::String("<timestamp>".into());
            }
        }
        for child in obj.values_mut() {
            normalize_finish_timestamps(child);
        }
    }
}

async fn assert_plain_tools_and_resources(plain: &TestHarness, all_ui_uris: &[&str]) {
    let direct_tools = plain.catalog.direct_tools();
    assert_eq!(direct_tools.len(), 12, "expected 12 direct tools");
    for hidden in ["plan_status", "decision_log"] {
        assert!(
            !plain
                .catalog
                .operation(hidden)
                .unwrap_or_else(|_| panic!("{hidden} in catalog"))
                .direct,
            "{hidden} must remain non-direct in catalog"
        );
    }
    let direct_json = serde_json::to_string(&direct_tools).expect("serialize direct tools");

    let plain_list = plain
        .client
        .peer()
        .list_tools(None)
        .await
        .expect("plain tools/list");
    assert_eq!(
        serde_json::to_string(&plain_list.tools).expect("serialize plain tools"),
        direct_json,
        "plain client tools/list must match Catalog::direct_tools() byte-for-byte"
    );
    for hidden in ["plan_status", "decision_log"] {
        assert!(
            !plain_list.tools.iter().any(|t| t.name == hidden),
            "plain client must not list non-direct {hidden}"
        );
    }
    for tool in &plain_list.tools {
        if let Some(meta) = &tool.meta {
            assert!(
                !meta.contains_key("ui") && !meta.contains_key(AppViews::ANTIGRAVITY_META_KEY),
                "plain client tool {} must not carry UI metadata",
                tool.name
            );
        }
    }

    let plain_resources = plain
        .client
        .peer()
        .list_resources(None)
        .await
        .expect("plain resources/list");
    assert!(
        plain_resources
            .resources
            .iter()
            .all(|r| !AppViews::is_ui_uri(&r.uri)),
        "plain client must see zero ui:// resources"
    );
    assert_eq!(
        serde_json::to_string(&plain_resources.resources).expect("serialize plain resources"),
        serde_json::to_string(&plain.expected_resources.resources)
            .expect("serialize expected resources"),
        "plain client resources/list must match UnifiedService"
    );

    for &uri in all_ui_uris {
        let err = plain
            .client
            .peer()
            .read_resource(ReadResourceRequestParams::new(uri))
            .await
            .expect_err("plain client must be refused when reading ui:// resource");
        assert!(
            matches!(
                err,
                rmcp::service::ServiceError::McpError(ref data)
                    if data.code == rmcp::model::ErrorCode::RESOURCE_NOT_FOUND
            ),
            "plain client reading {uri} must return resource_not_found, got {err:?}"
        );
    }

    let plain_pinned = plain
        .client
        .peer()
        .read_resource(ReadResourceRequestParams::new("decisions://pinned"))
        .await
        .expect("plain decisions://pinned");
    assert_eq!(
        serde_json::to_string(&plain_pinned.contents).expect("serialize plain pinned"),
        serde_json::to_string(&plain.expected_pinned.contents).expect("serialize expected pinned"),
        "non-UI resource read must stay unchanged"
    );
}

async fn assert_plain_calls(
    plain: &TestHarness,
    sample_context: &Value,
) -> rmcp::model::CallToolResult {
    for hidden in ["plan_status", "decision_log"] {
        let err = plain
            .client
            .peer()
            .call_tool(call_params(hidden, json!({})))
            .await
            .expect_err("plain client must not call non-direct entrypoint directly");
        let msg = err.to_string();
        assert!(
            msg.contains("Use execute to call discovered operations."),
            "unexpected plain {hidden} error: {msg}"
        );
    }

    let context_call = plain
        .client
        .peer()
        .call_tool(CallToolRequestParams::new("context"))
        .await
        .expect("plain call_tool(context)");
    assert_ne!(context_call.is_error, Some(true));
    assert_eq!(
        context_call.structured_content,
        Some(sample_context.clone())
    );
    let text = context_call.content[0]
        .as_text()
        .expect("plain text context response");
    assert_eq!(
        serde_json::from_str::<Value>(&text.text).expect("parse context JSON"),
        *sample_context
    );

    let plain_check = plain
        .client
        .peer()
        .call_tool(call_params(
            "check_step",
            json!({
                "step_id": "step-1",
                "type": "test",
                "name": "unified-check",
                "command": "exit 0",
                "required": true
            }),
        ))
        .await
        .expect("plain call_tool(check_step)");
    assert_ne!(plain_check.is_error, Some(true));
    assert!(plain_check.meta.is_none());

    let plain_finish = plain
        .client
        .peer()
        .call_tool(call_params(
            "finish_step",
            json!({
                "step_id": "step-1",
                "artifacts": [{
                    "type": "file",
                    "ref": "src/lib.rs",
                    "description": "Updated lib"
                }]
            }),
        ))
        .await
        .expect("plain call_tool(finish_step)");
    assert_ne!(
        plain_finish.is_error,
        Some(true),
        "plain finish_step failed: {plain_finish:?}"
    );
    assert!(
        plain_finish.meta.is_none(),
        "plain finish_step must return meta: None"
    );
    let observed = plain
        .observed_capabilities
        .lock()
        .expect("plain observed_capabilities");
    let finish_caps = observed
        .iter()
        .find(|(name, _)| name == "finish_step")
        .expect("StubWorkflow observed plain finish_step")
        .1
        .as_ref();
    assert!(
        !AppViews::supports_mcp_apps(finish_caps),
        "plain client must not forward io.modelcontextprotocol/ui capability"
    );
    plain_finish
}

async fn assert_apps_tool_list(apps: &TestHarness) {
    let direct_tools = apps.catalog.direct_tools();
    let apps_list = apps
        .client
        .peer()
        .list_tools(None)
        .await
        .expect("apps tools/list");
    assert_eq!(apps_list.tools.len(), direct_tools.len() + 2);

    let expected_direct_names = [
        "context",
        "search",
        "read",
        "edit",
        "write",
        "arrange_steps",
        "start_step",
        "record_progress",
        "check_step",
        "finish_step",
        "discover",
        "execute",
    ];
    for name in expected_direct_names {
        assert!(
            apps_list.tools.iter().any(|t| t.name == name),
            "missing direct tool {name}"
        );
    }

    let context_tool = apps_list
        .tools
        .iter()
        .find(|t| t.name == "context")
        .expect("context tool");
    let context_meta = context_tool.meta.as_ref().expect("context _meta");
    assert_eq!(
        context_meta.get("ui"),
        Some(&json!({ "resourceUri": AppViews::OVERVIEW_URI }))
    );
    assert_eq!(
        context_meta.get(AppViews::ANTIGRAVITY_META_KEY),
        Some(&json!({
            "entrypoints": [{ "type": "aux_pane", "title": "Magistr" }]
        }))
    );

    let check_tool = apps_list
        .tools
        .iter()
        .find(|t| t.name == "check_step")
        .expect("check_step tool");
    let check_meta = check_tool.meta.as_ref().expect("check_step _meta");
    assert_eq!(
        check_meta.get("ui"),
        Some(&json!({ "resourceUri": AppViews::CHECK_CARD_URI }))
    );
    assert!(
        !check_meta.contains_key(AppViews::ANTIGRAVITY_META_KEY),
        "check_step must not declare aux_pane"
    );

    let finish_tool = apps_list
        .tools
        .iter()
        .find(|t| t.name == "finish_step")
        .expect("finish_step tool");
    let finish_meta = finish_tool.meta.as_ref().expect("finish_step _meta");
    assert_eq!(
        finish_meta.get("ui"),
        Some(&json!({ "resourceUri": AppViews::STEP_RECEIPT_URI }))
    );
    assert!(
        !finish_meta.contains_key(AppViews::ANTIGRAVITY_META_KEY),
        "finish_step must not declare aux_pane"
    );

    assert_eq!(
        apps_list
            .tools
            .iter()
            .filter(|t| t.name == "plan_status")
            .count(),
        1,
        "plan_status must be appended once for MCP Apps clients"
    );
    let plan_tool = apps_list
        .tools
        .iter()
        .find(|t| t.name == "plan_status")
        .expect("plan_status tool");
    let plan_meta = plan_tool.meta.as_ref().expect("plan_status _meta");
    assert_eq!(
        plan_meta.get("ui"),
        Some(&json!({
            "resourceUri": AppViews::PLAN_BOARD_URI,
            "visibility": ["app"]
        }))
    );
    assert_eq!(
        plan_meta.get(AppViews::ANTIGRAVITY_META_KEY),
        Some(&json!({
            "entrypoints": [{ "type": "global", "title": "Magistr Plan" }]
        }))
    );

    assert_eq!(
        apps_list
            .tools
            .iter()
            .filter(|t| t.name == "decision_log")
            .count(),
        1,
        "decision_log must be appended once for MCP Apps clients"
    );
    let decision_tool = apps_list
        .tools
        .iter()
        .find(|t| t.name == "decision_log")
        .expect("decision_log tool");
    let decision_meta = decision_tool.meta.as_ref().expect("decision_log _meta");
    assert_eq!(
        decision_meta.get("ui"),
        Some(&json!({
            "resourceUri": AppViews::DECISION_GRAPH_URI,
            "visibility": ["app"]
        }))
    );
    assert_eq!(
        decision_meta.get(AppViews::ANTIGRAVITY_META_KEY),
        Some(&json!({
            "entrypoints": [{ "type": "global", "title": "Magistr Decisions" }]
        }))
    );

    let unchanged_count = apps_list
        .tools
        .iter()
        .filter(|t| {
            !matches!(
                t.name.as_ref(),
                "context" | "check_step" | "finish_step" | "plan_status" | "decision_log"
            )
        })
        .map(|wire_tool| {
            let baseline_tool = direct_tools
                .iter()
                .find(|t| t.name == wire_tool.name)
                .expect("matching baseline direct tool");
            assert_eq!(
                serde_json::to_string(wire_tool).expect("serialize wire tool"),
                serde_json::to_string(baseline_tool).expect("serialize baseline tool"),
                "non-UI tool {} must remain untouched",
                wire_tool.name
            );
        })
        .count();
    assert_eq!(unchanged_count, 9);
}

async fn assert_apps_ui_resources(apps: &TestHarness) {
    let apps_resources = apps
        .client
        .peer()
        .list_resources(None)
        .await
        .expect("apps resources/list");
    let registered = AppViews::registered_html();
    assert_eq!(registered.len(), 5);
    assert_eq!(
        apps_resources
            .resources
            .iter()
            .filter(|r| AppViews::is_ui_uri(&r.uri))
            .count(),
        5
    );
    for &(uri, expected_html) in registered {
        let res = apps_resources
            .resources
            .iter()
            .find(|r| r.uri == uri)
            .unwrap_or_else(|| panic!("apps client must list {uri}"));
        assert_eq!(res.mime_type.as_deref(), Some(AppViews::MIME_TYPE));
        assert_eq!(
            res.meta.as_ref().and_then(|m| m.get("ui")),
            Some(&json!({ "prefersBorder": false }))
        );

        let read = apps
            .client
            .peer()
            .read_resource(ReadResourceRequestParams::new(uri))
            .await
            .unwrap_or_else(|e| panic!("apps read {uri}: {e:?}"));
        assert_eq!(read.contents.len(), 1);
        match &read.contents[0] {
            ResourceContents::TextResourceContents {
                uri: read_uri,
                mime_type,
                text,
                meta,
            } => {
                assert_eq!(read_uri, uri);
                assert_eq!(mime_type.as_deref(), Some(AppViews::MIME_TYPE));
                assert_eq!(text, expected_html);
                assert_eq!(
                    meta.as_ref().and_then(|m| m.get("ui")),
                    Some(&json!({ "prefersBorder": false }))
                );
            }
            other => panic!("expected text resource contents, got {other:?}"),
        }
    }
}

async fn assert_apps_tool_calls(
    apps: &TestHarness,
    sample_plan_status: &Value,
    plain_finish: &rmcp::model::CallToolResult,
) {
    let plan_call = apps
        .client
        .peer()
        .call_tool(call_params("plan_status", json!({})))
        .await
        .expect("apps call_tool(plan_status)");
    assert_ne!(
        plan_call.is_error,
        Some(true),
        "apps plan_status failed: {plan_call:?}"
    );
    assert_eq!(
        plan_call.structured_content,
        Some(sample_plan_status.clone())
    );
    let plan_text = plan_call.content[0]
        .as_text()
        .expect("apps text plan_status response");
    assert_eq!(
        serde_json::from_str::<Value>(&plan_text.text).expect("parse plan_status JSON"),
        *sample_plan_status
    );

    let decision_call = apps
        .client
        .peer()
        .call_tool(call_params("decision_log", json!({})))
        .await
        .expect("apps call_tool(decision_log)");
    assert_ne!(
        decision_call.is_error,
        Some(true),
        "apps decision_log failed: {decision_call:?}"
    );
    let decision_structured = decision_call
        .structured_content
        .as_ref()
        .expect("apps decision_log structured_content");
    assert_eq!(
        decision_structured["value"]["notes"][0]["purpose"],
        "Verify decision graph"
    );
    let decision_text = decision_call.content[0]
        .as_text()
        .expect("apps text decision_log response");
    assert_eq!(
        serde_json::from_str::<Value>(&decision_text.text).expect("parse decision_log JSON"),
        *decision_structured
    );

    let decision_exec = apps
        .client
        .peer()
        .call_tool(call_params(
            "execute",
            json!({ "source": "return magistr.call('decision_log', {});" }),
        ))
        .await
        .expect("apps call_tool(execute decision_log)");
    assert_ne!(
        decision_exec.is_error,
        Some(true),
        "apps execute(decision_log) failed: {decision_exec:?}"
    );
    let exec_structured = decision_exec
        .structured_content
        .as_ref()
        .expect("apps execute structured_content");
    assert_eq!(exec_structured["ok"], true);
    let receipts = exec_structured["receipts"]
        .as_array()
        .expect("execute receipts");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0]["operation"], "decision_log");
    assert_eq!(receipts[0]["failed"], false);
    assert_eq!(exec_structured["value"], *decision_structured);

    let apps_check = apps
        .client
        .peer()
        .call_tool(call_params(
            "check_step",
            json!({
                "step_id": "step-1",
                "type": "test",
                "name": "unified-check",
                "command": "exit 0",
                "required": true
            }),
        ))
        .await
        .expect("apps call_tool(check_step)");
    assert_ne!(apps_check.is_error, Some(true));
    assert!(apps_check.meta.is_none());

    let apps_finish = apps
        .client
        .peer()
        .call_tool(call_params(
            "finish_step",
            json!({
                "step_id": "step-1",
                "artifacts": [{
                    "type": "file",
                    "ref": "src/lib.rs",
                    "description": "Updated lib"
                }]
            }),
        ))
        .await
        .expect("apps call_tool(finish_step)");
    assert_ne!(
        apps_finish.is_error,
        Some(true),
        "apps finish_step failed: {apps_finish:?}"
    );
    {
        let observed = apps
            .observed_capabilities
            .lock()
            .expect("apps observed_capabilities");
        for expected_tool in ["plan_status", "decision_log", "finish_step"] {
            let caps = observed
                .iter()
                .find(|(name, _)| name == expected_tool)
                .unwrap_or_else(|| panic!("StubWorkflow observed apps {expected_tool}"))
                .1
                .as_ref();
            assert!(
                AppViews::supports_mcp_apps(caps),
                "Service::invoke must forward io.modelcontextprotocol/ui capability for {expected_tool}"
            );
        }
    }

    let mut plain_norm = plain_finish
        .structured_content
        .clone()
        .expect("plain finish structured");
    let mut apps_norm = apps_finish
        .structured_content
        .clone()
        .expect("apps finish structured");
    normalize_finish_timestamps(&mut plain_norm);
    normalize_finish_timestamps(&mut apps_norm);
    assert_eq!(apps_norm, plain_norm);

    let receipt = apps_finish
        .meta
        .as_ref()
        .and_then(|m| m.get(AppViews::STEP_RECEIPT_META_KEY))
        .expect("apps finish_step must forward _meta[\"magistr/stepReceipt\"]");
    assert_eq!(receipt["step"]["id"], "step-1");
    assert_eq!(receipt["totals"]["checks"], 1);
    assert_eq!(receipt["totals"]["artifacts"], 1);
    let receipt_checks = receipt["checks"].as_array().expect("receipt checks");
    assert_eq!(receipt_checks.len(), 1);
    assert_eq!(
        receipt_checks[0]["execution"],
        json!({ "kind": "exited", "code": 0 })
    );
    assert_eq!(receipt_checks[0]["reused"], false);
    assert!(receipt_checks[0]["duration_ms"].is_u64());
}

#[tokio::test]
async fn unified_mcp_service_serves_apps_only_to_capable_clients() {
    let sample_context = json!({
        "version": 1,
        "project_id": "test-unified-mcp",
        "phase": "implementing",
        "checks": []
    });
    let sample_plan_status = json!({
        "project_id": "test-unified-mcp",
        "counts": {
            "idea": 0,
            "to_do": 1,
            "in_progress": 1,
            "waiting": 0,
            "done": 0,
            "retired": 0,
            "total": 2,
            "waiting_on": { "disproved": 0, "condition": 0, "person": 0, "outside": 0, "total": 0 }
        },
        "next": "agy-plan-board",
        "active_total": 2,
        "omitted_active": 0,
        "match_count": 2,
        "tasks": [
            {
                "id": "agy-plan-board",
                "title": "A full page in the Antigravity App shows the whole plan by feature",
                "name": "Plan board",
                "status": "in_progress",
                "priority": 100,
                "band": "critical",
                "deps": [],
                "feature": "Antigravity"
            }
        ],
        "recent_done": [],
        "note": "",
        "next_page": null
    });
    let all_ui_uris = [
        AppViews::OVERVIEW_URI,
        AppViews::CHECK_CARD_URI,
        AppViews::STEP_RECEIPT_URI,
        AppViews::PLAN_BOARD_URI,
        AppViews::DECISION_GRAPH_URI,
    ];

    // Plain client (enable_ui: false): byte-for-byte unchanged tools/resources/calls.
    let plain = TestHarness::start(false, sample_context.clone(), sample_plan_status.clone()).await;
    assert_plain_tools_and_resources(&plain, &all_ui_uris).await;
    let plain_finish = assert_plain_calls(&plain, &sample_context).await;
    plain.shutdown().await;

    // MCP Apps client (enable_ui: true): decorates context/check_step/finish_step, appends
    // plan_status and decision_log, serves all 5 ui:// views, and forwards io.modelcontextprotocol/ui capability.
    let apps = TestHarness::start(true, sample_context, sample_plan_status.clone()).await;
    assert_apps_tool_list(&apps).await;
    assert_apps_ui_resources(&apps).await;
    assert_apps_tool_calls(&apps, &sample_plan_status, &plain_finish).await;
    apps.shutdown().await;
}
