use std::sync::Arc;

use rmcp::{
    ClientHandler, ServiceExt,
    model::{
        ClientCapabilities, ClientConfig, ExtensionCapabilities, JsonObject, MetaObject,
        ReadResourceRequestParams, ResourceContents, Tool,
    },
};

use super::*;
use crate::decision::DecisionService;
use crate::decision::config::DecisionConfig;
use crate::decision::engine::core::ReasoningServer;
use crate::mcp::UnifiedService;
use crate::plan::{PlanEngine, PlanService};
use crate::request::{RequestEngine, RequestService};
use crate::run::RunService;
use crate::run::engine::RunEngine;

fn tool_with_name(name: &'static str) -> Tool {
    Tool::new(name, "Test tool", Arc::new(JsonObject::new()))
}

fn build_unified() -> UnifiedService {
    let mut cfg = DecisionConfig::default();
    cfg.display.color_output = false;
    let run = RunService::new(RunEngine::new("test-app-views".into()));
    let plan = PlanService::new(PlanEngine::new("test-app-views".into()), run.use_cases());
    UnifiedService::new(
        DecisionService::new(ReasoningServer::new(cfg)),
        run,
        plan,
        RequestService::new(RequestEngine::new("test-app-views".into())),
    )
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

#[test]
fn supports_mcp_apps_requires_the_ui_extension_key() {
    assert!(!AppViews::supports_mcp_apps(None));

    let empty = ClientCapabilities::default();
    assert!(!AppViews::supports_mcp_apps(Some(&empty)));

    let mut unrelated_ext = ExtensionCapabilities::new();
    unrelated_ext.insert("io.modelcontextprotocol/tasks".into(), JsonObject::new());
    let unrelated = ClientCapabilities::builder()
        .enable_extensions_with(unrelated_ext)
        .build();
    assert!(!AppViews::supports_mcp_apps(Some(&unrelated)));

    let mut ui_ext = ExtensionCapabilities::new();
    ui_ext.insert(AppViews::EXTENSION_ID.to_string(), JsonObject::new());
    let with_ui = ClientCapabilities::builder()
        .enable_extensions_with(ui_ext)
        .build();
    assert!(AppViews::supports_mcp_apps(Some(&with_ui)));
}

#[test]
fn is_ui_uri_matches_only_ui_scheme() {
    assert!(AppViews::is_ui_uri(AppViews::OVERVIEW_URI));
    assert!(AppViews::is_ui_uri("ui://magistr/other.html"));
    assert!(!AppViews::is_ui_uri("plan://view"));
    assert!(!AppViews::is_ui_uri("decisions://pinned"));
    assert!(!AppViews::is_ui_uri("https://example.com"));
    assert!(!AppViews::is_ui_uri(""));
}

#[test]
fn decorate_tools_attaches_ui_metadata_only_to_context_tools() {
    let mut context = tool_with_name("context");
    let mut existing = MetaObject::new();
    existing.insert("existingKey".into(), serde_json::json!(true));
    existing.insert("ui".into(), serde_json::json!({ "visibility": ["app"] }));
    context.meta = Some(existing);

    let mut tools = vec![
        context,
        tool_with_name("magistr_context"),
        tool_with_name("read"),
        tool_with_name("plan_status"),
    ];

    AppViews::decorate_tools(&mut tools);

    let ctx_meta = tools[0].meta.as_ref().expect("context meta");
    assert_eq!(ctx_meta.get("existingKey"), Some(&serde_json::json!(true)));
    assert_eq!(
        ctx_meta.get("ui"),
        Some(&serde_json::json!({
            "visibility": ["app"],
            "resourceUri": AppViews::OVERVIEW_URI
        }))
    );
    assert_eq!(
        ctx_meta.get(AppViews::ANTIGRAVITY_META_KEY),
        Some(&serde_json::json!({
            "entrypoints": [{ "type": "aux_pane", "title": "Magistr" }]
        }))
    );

    let magistr_ctx_meta = tools[1].meta.as_ref().expect("magistr_context meta");
    assert_eq!(
        magistr_ctx_meta.get("ui"),
        Some(&serde_json::json!({ "resourceUri": AppViews::OVERVIEW_URI }))
    );
    assert_eq!(
        magistr_ctx_meta.get(AppViews::ANTIGRAVITY_META_KEY),
        Some(&serde_json::json!({
            "entrypoints": [{ "type": "aux_pane", "title": "Magistr" }]
        }))
    );

    assert!(tools[2].meta.is_none(), "read must remain untouched");
    assert!(tools[3].meta.is_none(), "plan_status must remain untouched");
}

#[test]
fn registered_views_list_and_read_within_size_budget() {
    let resources = AppViews::list_ui_resources();
    assert_eq!(resources.len(), 1);
    let overview = &resources[0];
    assert_eq!(overview.uri, AppViews::OVERVIEW_URI);
    assert_eq!(overview.name, "Magistr Overview");
    assert_eq!(
        overview.description.as_deref(),
        Some("Current project context, active step, and checks.")
    );
    assert_eq!(overview.mime_type.as_deref(), Some(AppViews::MIME_TYPE));
    assert_eq!(
        overview.meta.as_ref().and_then(|m| m.get("ui")),
        Some(&serde_json::json!({ "prefersBorder": false }))
    );

    for &(uri, html) in AppViews::registered_html() {
        assert!(AppViews::is_ui_uri(uri));
        assert!(!html.is_empty());
        assert!(html.len() <= AppViews::MAX_HTML_BYTES);
    }

    let read = AppViews::read_ui_resource(AppViews::OVERVIEW_URI).expect("overview html");
    assert_eq!(read.contents.len(), 1);
    match &read.contents[0] {
        ResourceContents::TextResourceContents {
            uri,
            mime_type,
            text,
            meta,
        } => {
            assert_eq!(uri, AppViews::OVERVIEW_URI);
            assert_eq!(mime_type.as_deref(), Some(AppViews::MIME_TYPE));
            assert!(text.contains("<!doctype html>"));
            assert_eq!(
                meta.as_ref().and_then(|m| m.get("ui")),
                Some(&serde_json::json!({ "prefersBorder": false }))
            );
        }
        other => panic!("expected text resource contents, got {other:?}"),
    }

    assert!(AppViews::read_ui_resource("ui://magistr/missing.html").is_none());
}

#[tokio::test]
async fn unified_service_gates_ui_resources_on_client_capability() {
    let server = build_unified();
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let server_handle = tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("serve");
        let _ = running.waiting().await;
    });

    let plain_client = CapabilityClient { enable_ui: false }
        .serve(client_io)
        .await
        .expect("plain client");
    let plain_resources = plain_client
        .peer()
        .list_resources(None)
        .await
        .expect("plain resources/list");
    assert!(
        !plain_resources
            .resources
            .iter()
            .any(|r| AppViews::is_ui_uri(&r.uri)),
        "plain client must not see ui:// resources"
    );
    assert!(
        plain_client
            .peer()
            .read_resource(ReadResourceRequestParams::new(AppViews::OVERVIEW_URI))
            .await
            .is_err(),
        "plain client must be refused when reading ui:// resources"
    );
    let _ = plain_client.cancel().await;
    server_handle.abort();

    let server = build_unified();
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let server_handle = tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("serve");
        let _ = running.waiting().await;
    });
    let ui_client = CapabilityClient { enable_ui: true }
        .serve(client_io)
        .await
        .expect("ui client");
    let ui_resources = ui_client
        .peer()
        .list_resources(None)
        .await
        .expect("ui resources/list");
    assert!(
        ui_resources
            .resources
            .iter()
            .any(|r| r.uri == AppViews::OVERVIEW_URI),
        "capable client must see ui:// overview resource"
    );
    let overview = ui_client
        .peer()
        .read_resource(ReadResourceRequestParams::new(AppViews::OVERVIEW_URI))
        .await
        .expect("ui resources/read");
    assert_eq!(overview.contents.len(), 1);
    assert!(
        ui_client
            .peer()
            .read_resource(ReadResourceRequestParams::new("ui://magistr/missing.html"))
            .await
            .is_err(),
        "unknown ui:// resource must error"
    );
    let _ = ui_client.cancel().await;
    server_handle.abort();
}

#[test]
fn registered_html_passes_static_sandbox_audit() {
    let entries = AppViews::registered_html();
    assert!(
        !entries.is_empty(),
        "at least one UI view must be registered"
    );

    let forbidden_schemes = ["http://", "https://", "ws://", "wss://"];
    let forbidden_apis = [
        "fetch(",
        "XMLHttpRequest",
        "WebSocket",
        "localStorage",
        "sessionStorage",
        "indexedDB",
        "document.cookie",
    ];

    for &(uri, html) in entries {
        assert!(AppViews::is_ui_uri(uri), "{uri} must use ui://");
        assert!(!html.is_empty(), "{uri} must be non-empty");
        assert!(
            html.len() < AppViews::MAX_HTML_BYTES,
            "{uri} exceeds MAX_HTML_BYTES: {}",
            html.len()
        );

        let lower = html.to_ascii_lowercase();
        for scheme in forbidden_schemes {
            assert!(
                !lower.contains(scheme),
                "{uri} must not reference network scheme {scheme}"
            );
        }
        for api in forbidden_apis {
            assert!(
                !html.contains(api),
                "{uri} must not reference sandbox-prohibited API {api}"
            );
        }
        assert!(
            html.contains("const MAX_IN_FLIGHT = 4"),
            "{uri} must enforce MAX_IN_FLIGHT = 4 concurrency cap"
        );
    }
}

#[tokio::test]
async fn unified_service_tools_list_and_resources_wire_parity() {
    let server = build_unified();
    let direct_tools = server.list_tools_view();
    assert_eq!(direct_tools.len(), 56, "expected 56 UnifiedService tools");
    let direct_tools_json = serde_json::to_string(&direct_tools).expect("serialize direct tools");
    assert!(
        !direct_tools_json.contains(AppViews::ANTIGRAVITY_META_KEY),
        "baseline UnifiedService tools must not carry antigravity metadata"
    );

    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let server_handle = tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("serve plain");
        let _ = running.waiting().await;
    });

    let plain_client = CapabilityClient { enable_ui: false }
        .serve(client_io)
        .await
        .expect("plain client");
    let plain_list = plain_client
        .peer()
        .list_tools(None)
        .await
        .expect("plain tools/list");
    assert!(plain_list.next_cursor.is_none());
    let plain_tools_json =
        serde_json::to_string(&plain_list.tools).expect("serialize plain wire tools");
    assert_eq!(
        plain_tools_json, direct_tools_json,
        "plain client tools/list must match list_tools_view() byte-for-byte"
    );
    for tool in &plain_list.tools {
        if let Some(meta) = &tool.meta {
            assert!(
                !meta.contains_key("ui") && !meta.contains_key(AppViews::ANTIGRAVITY_META_KEY),
                "plain client tool {} must carry no UI metadata",
                tool.name
            );
        }
    }

    let plain_resources = plain_client
        .peer()
        .list_resources(None)
        .await
        .expect("plain resources/list");
    assert!(
        plain_resources
            .resources
            .iter()
            .all(|r| !AppViews::is_ui_uri(&r.uri)),
        "plain client must receive zero ui:// resources"
    );
    assert!(
        plain_client
            .peer()
            .read_resource(ReadResourceRequestParams::new(AppViews::OVERVIEW_URI))
            .await
            .is_err(),
        "plain client must be refused when reading ui:// resources"
    );
    let _ = plain_client.cancel().await;
    server_handle.abort();

    let server = build_unified();
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let server_handle = tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("serve apps");
        let _ = running.waiting().await;
    });

    let ui_client = CapabilityClient { enable_ui: true }
        .serve(client_io)
        .await
        .expect("ui client");
    let ui_list = ui_client
        .peer()
        .list_tools(None)
        .await
        .expect("ui tools/list");
    assert!(ui_list.next_cursor.is_none());
    // UnifiedService exposes only the 56 workflow-family tools (magistr_context / context are
    // owned by MagistrService and unified_mcp::Service in magistr-cli), so all 56 workflow tools
    // stay byte-for-byte unchanged even when UI capabilities are advertised.
    assert_eq!(
        serde_json::to_string(&ui_list.tools).expect("serialize ui wire tools"),
        direct_tools_json
    );

    let ui_resources = ui_client
        .peer()
        .list_resources(None)
        .await
        .expect("ui resources/list");
    let overview_resource = ui_resources
        .resources
        .iter()
        .find(|r| r.uri == AppViews::OVERVIEW_URI)
        .expect("capable client must list ui://magistr/overview.html");
    assert_eq!(
        overview_resource.mime_type.as_deref(),
        Some(AppViews::MIME_TYPE)
    );
    assert_eq!(
        overview_resource.meta.as_ref().and_then(|m| m.get("ui")),
        Some(&serde_json::json!({ "prefersBorder": false }))
    );

    let read = ui_client
        .peer()
        .read_resource(ReadResourceRequestParams::new(AppViews::OVERVIEW_URI))
        .await
        .expect("ui resources/read");
    assert_eq!(read.contents.len(), 1);
    let expected_html = AppViews::registered_html()
        .iter()
        .find(|&&(uri, _)| uri == AppViews::OVERVIEW_URI)
        .expect("registered overview html")
        .1;
    match &read.contents[0] {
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
                Some(&serde_json::json!({ "prefersBorder": false }))
            );
        }
        other => panic!("expected text resource contents, got {other:?}"),
    }

    let _ = ui_client.cancel().await;
    server_handle.abort();
}
