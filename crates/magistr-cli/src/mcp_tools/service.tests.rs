use super::*;

use magistr_workflow::mcp::AppViews;
use rmcp::{
    ClientHandler, ServiceExt,
    model::{
        ClientCapabilities, ClientConfig, ExtensionCapabilities, ReadResourceRequestParams,
        ResourceContents,
    },
};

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
fn the_unrecorded_note_carries_the_reason() {
    let note = unrecorded_note("no step_id provided and no active step");
    assert!(note.starts_with("not recorded: "), "{note}");
    assert!(note.contains("no active step"), "{note}");
    // The remedy stays on the note — the agent must know what to do next.
    assert!(note.contains("start_step"), "{note}");
}

/// The junit failures a record parsed become rows once each: a test the
/// output scan already named is not repeated, one it missed is added with
/// its message's first line.
#[test]
fn junit_failures_become_rows_once() {
    let check: Check = serde_json::from_value(json!({
        "type": "test", "name": "test", "passed": false, "details": "", "required": true,
        "verified": true, "exit_code": 100, "timestamp": "2026-09-10T00:00:00Z",
        "results": {"total": 3, "passed": 1, "failed": 2, "skipped": 0, "failures": [
            {"name": "a::seen", "message": "assertion failed\nleft: 1"},
            {"name": "b::unseen", "message": "panicked at x\nmore"},
            {"name": "c::terse"}
        ]}
    }))
    .expect("a check record");
    let mut rows = vec![magistr_core::CheckFailureRow {
        severity: magistr_core::CheckRowSeverity::TestFailure,
        code: None,
        message: "test a::seen ... FAILED".to_owned(),
        file: None,
        line: None,
        column: None,
    }];
    junit_rows(&check, &mut rows);
    let messages: Vec<&str> = rows.iter().map(|row| row.message.as_str()).collect();
    assert_eq!(
        messages,
        vec![
            "test a::seen ... FAILED",
            "b::unseen: panicked at x",
            "c::terse"
        ]
    );
}

async fn assert_magistr_plain_surface(
    service: &MagistrService,
    all_ui_uris: &[&str],
) -> rmcp::model::ListToolsResult {
    let plain_svc = service.clone();
    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    let plain_handle = tokio::spawn(async move {
        let transport = super::super::protocol_cap::ProtocolCap::new(
            &plain_svc,
            rmcp::transport::IntoTransport::<RoleServer, std::io::Error, _>::into_transport(
                server_io,
            ),
        );
        let running = plain_svc.serve(transport).await.expect("serve plain");
        let _ = running.waiting().await;
    });
    let plain_client = CapabilityClient { enable_ui: false }
        .serve(client_io)
        .await
        .expect("plain client");

    let plain_tools = plain_client
        .peer()
        .list_tools(None)
        .await
        .expect("plain tools/list");
    for tool_name in ["magistr_context", "plan_status", "decision_log"] {
        let tool = plain_tools
            .tools
            .iter()
            .find(|t| t.name == tool_name)
            .unwrap_or_else(|| panic!("plain {tool_name}"));
        assert!(
            tool.meta.as_ref().is_none_or(|m| {
                !m.contains_key("ui") && !m.contains_key(AppViews::ANTIGRAVITY_META_KEY)
            }),
            "plain client {tool_name} must not carry UI metadata"
        );
    }
    for tool in &plain_tools.tools {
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
        "plain client must see zero ui:// resources"
    );
    for &uri in all_ui_uris {
        let err = plain_client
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
    let _ = plain_client.cancel().await;
    plain_handle.abort();
    plain_tools
}

async fn assert_magistr_apps_tools(
    apps_client: &rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
    plain_tools: &rmcp::model::ListToolsResult,
) {
    let apps_tools = apps_client
        .peer()
        .list_tools(None)
        .await
        .expect("apps tools/list");
    assert_eq!(apps_tools.tools.len(), plain_tools.tools.len());

    let apps_ctx = apps_tools
        .tools
        .iter()
        .find(|t| t.name == "magistr_context")
        .expect("apps magistr_context");
    let ctx_meta = apps_ctx.meta.as_ref().expect("magistr_context _meta");
    assert_eq!(
        ctx_meta.get("ui"),
        Some(&json!({ "resourceUri": AppViews::OVERVIEW_URI }))
    );
    assert_eq!(
        ctx_meta.get(AppViews::ANTIGRAVITY_META_KEY),
        Some(&json!({
            "entrypoints": [{ "type": "aux_pane", "title": "Magistr" }]
        }))
    );

    let apps_check = apps_tools
        .tools
        .iter()
        .find(|t| t.name == "check_step")
        .expect("apps check_step");
    let check_meta = apps_check.meta.as_ref().expect("check_step _meta");
    assert_eq!(
        check_meta.get("ui"),
        Some(&json!({ "resourceUri": AppViews::CHECK_CARD_URI }))
    );
    assert!(
        !check_meta.contains_key(AppViews::ANTIGRAVITY_META_KEY),
        "check_step must not declare aux_pane"
    );

    let apps_finish = apps_tools
        .tools
        .iter()
        .find(|t| t.name == "finish_step")
        .expect("apps finish_step");
    let finish_meta = apps_finish.meta.as_ref().expect("finish_step _meta");
    assert_eq!(
        finish_meta.get("ui"),
        Some(&json!({ "resourceUri": AppViews::STEP_RECEIPT_URI }))
    );
    assert!(
        !finish_meta.contains_key(AppViews::ANTIGRAVITY_META_KEY),
        "finish_step must not declare aux_pane"
    );

    let apps_plan = apps_tools
        .tools
        .iter()
        .find(|t| t.name == "plan_status")
        .expect("apps plan_status");
    let plan_meta = apps_plan.meta.as_ref().expect("plan_status _meta");
    assert_eq!(
        plan_meta.get("ui"),
        Some(&json!({ "resourceUri": AppViews::PLAN_BOARD_URI }))
    );
    assert!(
        plan_meta
            .get("ui")
            .and_then(|ui| ui.get("visibility"))
            .is_none(),
        "MagistrService already exposes plan_status and must not set visibility: [\"app\"]"
    );
    assert_eq!(
        plan_meta.get(AppViews::ANTIGRAVITY_META_KEY),
        Some(&json!({
            "entrypoints": [{ "type": "global", "title": "Magistr Plan" }]
        }))
    );

    let apps_decision = apps_tools
        .tools
        .iter()
        .find(|t| t.name == "decision_log")
        .expect("apps decision_log");
    let decision_meta = apps_decision.meta.as_ref().expect("decision_log _meta");
    assert_eq!(
        decision_meta.get("ui"),
        Some(&json!({ "resourceUri": AppViews::DECISION_GRAPH_URI }))
    );
    assert!(
        decision_meta
            .get("ui")
            .and_then(|ui| ui.get("visibility"))
            .is_none(),
        "MagistrService already exposes decision_log and must not set visibility: [\"app\"]"
    );
    assert_eq!(
        decision_meta.get(AppViews::ANTIGRAVITY_META_KEY),
        Some(&json!({
            "entrypoints": [{ "type": "global", "title": "Magistr Decisions" }]
        }))
    );

    for apps_tool in apps_tools.tools.iter().filter(|t| {
        !matches!(
            t.name.as_ref(),
            "magistr_context" | "check_step" | "finish_step" | "plan_status" | "decision_log"
        )
    }) {
        let plain_tool = plain_tools
            .tools
            .iter()
            .find(|t| t.name == apps_tool.name)
            .expect("matching plain tool");
        assert_eq!(
            serde_json::to_string(apps_tool).expect("serialize apps tool"),
            serde_json::to_string(plain_tool).expect("serialize plain tool"),
            "non-UI tool {} must remain unchanged",
            apps_tool.name
        );
    }
}

async fn assert_magistr_apps_resources(
    apps_client: &rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
) {
    let apps_resources = apps_client
        .peer()
        .list_resources(None)
        .await
        .expect("apps resources/list");
    assert_eq!(
        apps_resources
            .resources
            .iter()
            .filter(|r| AppViews::is_ui_uri(&r.uri))
            .count(),
        5
    );
    for &(uri, expected_html) in AppViews::registered_html() {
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

        let read = apps_client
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

async fn assert_magistr_apps_surface(
    service: MagistrService,
    plain_tools: &rmcp::model::ListToolsResult,
) {
    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    let apps_handle = tokio::spawn(async move {
        let transport = super::super::protocol_cap::ProtocolCap::new(
            &service,
            rmcp::transport::IntoTransport::<RoleServer, std::io::Error, _>::into_transport(
                server_io,
            ),
        );
        let running = service.serve(transport).await.expect("serve apps");
        let _ = running.waiting().await;
    });
    let apps_client = CapabilityClient { enable_ui: true }
        .serve(client_io)
        .await
        .expect("apps client");

    assert_magistr_apps_tools(&apps_client, plain_tools).await;
    assert_magistr_apps_resources(&apps_client).await;

    let _ = apps_client.cancel().await;
    apps_handle.abort();
}

#[tokio::test]
async fn magistr_service_gates_context_decoration_and_ui_resources_on_capability() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("project");
    std::fs::create_dir_all(&root).expect("project dir");
    let data_dir = tmp.path().join("data");
    let config = magistr_core::evidence::writer_config(&root, |_| None).with_data_dir(&data_dir);
    let service = MagistrService::new(root, &config)
        .await
        .expect("magistr service");

    let all_ui_uris = [
        AppViews::OVERVIEW_URI,
        AppViews::CHECK_CARD_URI,
        AppViews::STEP_RECEIPT_URI,
        AppViews::PLAN_BOARD_URI,
        AppViews::DECISION_GRAPH_URI,
    ];
    let plain_tools = assert_magistr_plain_surface(&service, &all_ui_uris).await;
    assert_magistr_apps_surface(service, &plain_tools).await;
}

fn service_call_params(name: &str, args: Value) -> CallToolRequestParams {
    CallToolRequestParams::new(name.to_owned())
        .with_arguments(args.as_object().cloned().expect("object arguments"))
}

fn normalize_wire_fields(value: &mut Value) {
    if let Some(obj) = value.as_object_mut() {
        for key in ["timestamp", "started_at", "completed_at"] {
            if let Some(v) = obj.get_mut(key)
                && v.is_string()
            {
                *v = Value::String("<timestamp>".into());
            }
        }
        for key in ["check_result_id", "source_revision"] {
            if let Some(v) = obj.get_mut(key)
                && v.is_string()
            {
                *v = Value::String(format!("<{key}>"));
            }
        }
        if let Some(v) = obj.get_mut("details")
            && let Some(text) = v.as_str()
            && text.starts_with("$ exit 0\n[exit 0;")
        {
            *v = Value::String("$ exit 0\n[exit 0; <timing>]\n".into());
        }
        if let Some(src) = obj.get_mut("source").and_then(Value::as_object_mut)
            && src.contains_key("stamp")
        {
            src.insert("stamp".into(), Value::String("<stamp>".into()));
        }
        if let Some(cr) = obj.get_mut("check_result").and_then(Value::as_object_mut) {
            if let Some(id) = cr.get_mut("id")
                && id.is_string()
            {
                *id = Value::String("<id>".into());
            }
            if let Some(dur) = cr.get_mut("duration_ms")
                && dur.is_number()
            {
                *dur = json!(0);
            }
        }
        for child in obj.values_mut() {
            normalize_wire_fields(child);
        }
    } else if let Some(arr) = value.as_array_mut() {
        for item in arr {
            normalize_wire_fields(item);
        }
    }
}

fn assert_delegated_result_matches(plain: &CallToolResult, apps: &CallToolResult, label: &str) {
    assert_eq!(plain.is_error, apps.is_error, "{label} is_error mismatch");
    assert_eq!(plain.content.len(), 1, "{label} plain content count");
    assert_eq!(apps.content.len(), 1, "{label} apps content count");
    let plain_text = &plain.content[0].as_text().expect("plain text").text;
    let apps_text = &apps.content[0].as_text().expect("apps text").text;
    let mut plain_text_val: Value = serde_json::from_str(plain_text).expect("plain text json");
    let mut apps_text_val: Value = serde_json::from_str(apps_text).expect("apps text json");
    normalize_wire_fields(&mut plain_text_val);
    normalize_wire_fields(&mut apps_text_val);
    assert_eq!(
        apps_text_val, plain_text_val,
        "{label} text payload must stay unchanged across capability"
    );

    let mut plain_sc = plain.structured_content.clone().expect("plain structured");
    let mut apps_sc = apps.structured_content.clone().expect("apps structured");
    normalize_wire_fields(&mut plain_sc);
    normalize_wire_fields(&mut apps_sc);
    assert_eq!(
        apps_sc, plain_sc,
        "{label} structuredContent must stay unchanged across capability"
    );
}

async fn exercise_magistr_service_step(enable_ui: bool) -> (CallToolResult, CallToolResult) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("project");
    std::fs::create_dir_all(&root).expect("project dir");
    std::fs::write(root.join("lib.rs"), "pub fn ok() -> bool { true }\n").expect("source file");
    let data_dir = tmp.path().join("data");
    let config = magistr_core::evidence::writer_config(&root, |_| None).with_data_dir(&data_dir);
    let service = MagistrService::new(root, &config)
        .await
        .expect("magistr service");

    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    let handle = tokio::spawn(async move {
        let transport = super::super::protocol_cap::ProtocolCap::new(
            &service,
            rmcp::transport::IntoTransport::<RoleServer, std::io::Error, _>::into_transport(
                server_io,
            ),
        );
        let running = service.serve(transport).await.expect("serve magistr");
        let _ = running.waiting().await;
    });
    let client = CapabilityClient { enable_ui }
        .serve(client_io)
        .await
        .expect("connect client");
    let peer = client.peer();

    let open = peer
        .call_tool(service_call_params(
            "run_open",
            json!({ "description": "Verify MagistrService inline delegation", "scope": "svc-inline" }),
        ))
        .await
        .expect("run_open");
    assert_ne!(open.is_error, Some(true), "run_open failed: {open:?}");

    let add = peer
        .call_tool(service_call_params(
            "arrange_steps",
            json!({
                "action": "add",
                "step_id": "step-1",
                "title": "Delegated step receipt",
                "step_type": "implement"
            }),
        ))
        .await
        .expect("arrange_steps add");
    assert_ne!(add.is_error, Some(true), "arrange_steps failed: {add:?}");

    let start = peer
        .call_tool(service_call_params(
            "start_step",
            json!({ "step_id": "step-1" }),
        ))
        .await
        .expect("start_step");
    assert_ne!(start.is_error, Some(true), "start_step failed: {start:?}");

    let progress = peer
        .call_tool(service_call_params(
            "record_progress",
            json!({
                "step_id": "step-1",
                "type": "code",
                "description": "Recorded work before check",
                "files_touched": ["lib.rs"],
                "result": "Ready"
            }),
        ))
        .await
        .expect("record_progress");
    assert_ne!(
        progress.is_error,
        Some(true),
        "record_progress failed: {progress:?}"
    );

    let check_res = peer
        .call_tool(service_call_params(
            "check_step",
            json!({
                "step_id": "step-1",
                "type": "test",
                "name": "delegated-exit-check",
                "command": "exit 0",
                "required": true
            }),
        ))
        .await
        .expect("check_step");
    assert_ne!(
        check_res.is_error,
        Some(true),
        "check_step failed: {check_res:?}"
    );

    let finish_res = peer
        .call_tool(service_call_params(
            "finish_step",
            json!({
                "step_id": "step-1",
                "artifacts": [{
                    "type": "file",
                    "ref": "lib.rs",
                    "description": "Verified library source"
                }]
            }),
        ))
        .await
        .expect("finish_step");
    assert_ne!(
        finish_res.is_error,
        Some(true),
        "finish_step failed: {finish_res:?}"
    );

    let _ = client.cancel().await;
    handle.abort();
    (check_res, finish_res)
}

#[tokio::test]
async fn magistr_service_delegates_check_and_finish_step_with_capability_gated_receipt() {
    let (plain_check, plain_finish) = exercise_magistr_service_step(false).await;
    assert!(
        plain_check.meta.is_none(),
        "plain check_step must carry no _meta"
    );
    assert!(
        plain_finish.meta.is_none(),
        "plain finish_step must carry no _meta"
    );

    let (apps_check, apps_finish) = exercise_magistr_service_step(true).await;
    assert!(
        apps_check.meta.is_none(),
        "apps check_step must carry no extra _meta"
    );

    assert_delegated_result_matches(&plain_check, &apps_check, "check_step");
    assert_delegated_result_matches(&plain_finish, &apps_finish, "finish_step");

    let receipt = apps_finish
        .meta
        .as_ref()
        .and_then(|m| m.get(AppViews::STEP_RECEIPT_META_KEY))
        .expect("apps finish_step must attach magistr/stepReceipt");
    assert_eq!(receipt["step"]["id"], "step-1");
    assert_eq!(receipt["totals"]["checks"], 1);
    assert_eq!(receipt["totals"]["passed"], 1);
    assert_eq!(receipt["totals"]["progress"], 1);
    assert_eq!(receipt["totals"]["artifacts"], 1);
    let checks = receipt["checks"].as_array().expect("receipt checks array");
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0]["name"], "delegated-exit-check");
    assert_eq!(checks[0]["reused"], false);
    assert_eq!(
        checks[0]["execution"],
        json!({ "kind": "exited", "code": 0 })
    );
    assert!(checks[0]["duration_ms"].is_u64());
}
