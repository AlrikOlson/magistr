use super::*;

use std::borrow::Cow;

use magistr_workflow::decision::DecisionService;
use magistr_workflow::decision::config::DecisionConfig;
use magistr_workflow::decision::engine::core::ReasoningServer;
use magistr_workflow::mcp::UnifiedService;
use magistr_workflow::plan::{PlanEngine, PlanService};
use magistr_workflow::request::{RequestEngine, RequestService};
use magistr_workflow::run::RunService;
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

fn build_workflow_unified() -> UnifiedService {
    let mut cfg = DecisionConfig::default();
    cfg.display.color_output = false;
    let run = RunService::new(RunEngine::new("test-unified-mcp".into()));
    let plan = PlanService::new(PlanEngine::new("test-unified-mcp".into()), run.use_cases());
    UnifiedService::new(
        DecisionService::new(ReasoningServer::new(cfg)),
        run,
        plan,
        RequestService::new(RequestEngine::new("test-unified-mcp".into())),
    )
}

#[derive(Clone)]
struct StubWorkflow {
    unified: UnifiedService,
    context_payload: Value,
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
        Ok(result)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if request.name == "magistr_context" {
            let mut result =
                CallToolResult::success(vec![ContentBlock::text(self.context_payload.to_string())]);
            result.structured_content = Some(self.context_payload.clone());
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
    workflow_client: RunningService<RoleClient, ForwardClient>,
    workspace_client: RunningService<RoleClient, ForwardClient>,
    handles: Vec<JoinHandle<()>>,
}

impl TestHarness {
    async fn start(enable_ui: bool, context_payload: Value) -> Self {
        let forward = ForwardClient::default();
        let workflow_srv = StubWorkflow {
            unified: build_workflow_unified(),
            context_payload,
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

#[tokio::test]
async fn unified_mcp_service_serves_apps_only_to_capable_clients() {
    let sample_context = json!({
        "version": 1,
        "project_id": "test-unified-mcp",
        "phase": "implementing",
        "checks": []
    });

    // Plain client (enable_ui: false): byte-for-byte unchanged tools/resources/calls.
    let plain = TestHarness::start(false, sample_context.clone()).await;
    let direct_tools = plain.catalog.direct_tools();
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

    assert!(
        plain
            .client
            .peer()
            .read_resource(ReadResourceRequestParams::new(AppViews::OVERVIEW_URI))
            .await
            .is_err(),
        "plain client must be refused when reading ui:// resources"
    );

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
        sample_context
    );
    plain.shutdown().await;

    // MCP Apps client (enable_ui: true): decorates only `context` and serves `ui://`.
    let apps = TestHarness::start(true, sample_context).await;
    let direct_tools = apps.catalog.direct_tools();
    let apps_list = apps
        .client
        .peer()
        .list_tools(None)
        .await
        .expect("apps tools/list");
    assert_eq!(apps_list.tools.len(), direct_tools.len());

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

    for wire_tool in apps_list.tools.iter().filter(|t| t.name != "context") {
        let baseline_tool = direct_tools
            .iter()
            .find(|t| t.name == wire_tool.name)
            .expect("matching baseline direct tool");
        assert_eq!(
            serde_json::to_string(wire_tool).expect("serialize wire tool"),
            serde_json::to_string(baseline_tool).expect("serialize baseline tool"),
            "non-context tool {} must remain untouched",
            wire_tool.name
        );
    }

    let apps_resources = apps
        .client
        .peer()
        .list_resources(None)
        .await
        .expect("apps resources/list");
    let overview_res = apps_resources
        .resources
        .iter()
        .find(|r| r.uri == AppViews::OVERVIEW_URI)
        .expect("apps client must list ui://magistr/overview.html");
    assert_eq!(overview_res.mime_type.as_deref(), Some(AppViews::MIME_TYPE));
    assert_eq!(
        overview_res.meta.as_ref().and_then(|m| m.get("ui")),
        Some(&json!({ "prefersBorder": false }))
    );

    let overview_read = apps
        .client
        .peer()
        .read_resource(ReadResourceRequestParams::new(AppViews::OVERVIEW_URI))
        .await
        .expect("apps read ui://magistr/overview.html");
    assert_eq!(overview_read.contents.len(), 1);
    let expected_html = AppViews::registered_html()
        .iter()
        .find(|&&(uri, _)| uri == AppViews::OVERVIEW_URI)
        .expect("registered overview html")
        .1;
    match &overview_read.contents[0] {
        ResourceContents::TextResourceContents {
            uri,
            mime_type,
            text,
            meta,
        } => {
            assert_eq!(uri, AppViews::OVERVIEW_URI);
            assert_eq!(mime_type.as_deref(), Some(AppViews::MIME_TYPE));
            assert_eq!(text, expected_html);
            assert_eq!(
                meta.as_ref().and_then(|m| m.get("ui")),
                Some(&json!({ "prefersBorder": false }))
            );
        }
        other => panic!("expected text resource contents, got {other:?}"),
    }

    apps.shutdown().await;
}
