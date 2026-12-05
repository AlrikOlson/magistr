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
    let plain_ctx = plain_tools
        .tools
        .iter()
        .find(|t| t.name == "magistr_context")
        .expect("plain magistr_context");
    assert!(
        plain_ctx.meta.as_ref().is_none_or(|m| {
            !m.contains_key("ui") && !m.contains_key(AppViews::ANTIGRAVITY_META_KEY)
        }),
        "plain client magistr_context must not carry UI metadata"
    );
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
    assert!(
        plain_client
            .peer()
            .read_resource(ReadResourceRequestParams::new(AppViews::OVERVIEW_URI))
            .await
            .is_err(),
        "plain client must be refused when reading ui:// resources"
    );
    let _ = plain_client.cancel().await;
    plain_handle.abort();

    let apps_svc = service;
    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    let apps_handle = tokio::spawn(async move {
        let transport = super::super::protocol_cap::ProtocolCap::new(
            &apps_svc,
            rmcp::transport::IntoTransport::<RoleServer, std::io::Error, _>::into_transport(
                server_io,
            ),
        );
        let running = apps_svc.serve(transport).await.expect("serve apps");
        let _ = running.waiting().await;
    });
    let apps_client = CapabilityClient { enable_ui: true }
        .serve(client_io)
        .await
        .expect("apps client");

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

    for apps_tool in apps_tools
        .tools
        .iter()
        .filter(|t| t.name != "magistr_context")
    {
        let plain_tool = plain_tools
            .tools
            .iter()
            .find(|t| t.name == apps_tool.name)
            .expect("matching plain tool");
        assert_eq!(
            serde_json::to_string(apps_tool).expect("serialize apps tool"),
            serde_json::to_string(plain_tool).expect("serialize plain tool"),
            "non-context tool {} must remain unchanged",
            apps_tool.name
        );
    }

    let apps_resources = apps_client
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

    let overview_read = apps_client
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

    let _ = apps_client.cancel().await;
    apps_handle.abort();
}
