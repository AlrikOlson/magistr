use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rmcp::{
    ClientHandler, ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ClientCapabilities, ClientConfig,
        ExtensionCapabilities, JsonObject, ListToolsResult, MetaObject, PaginatedRequestParams,
        ProtocolVersion, ReadResourceRequestParams, ResourceContents, ServerCapabilities,
        ServerConfig, Tool,
    },
    service::RequestContext,
};

use super::*;
use crate::decision::DecisionService;
use crate::decision::config::DecisionConfig;
use crate::decision::engine::core::ReasoningServer;
use crate::mcp::UnifiedService;
use crate::plan::{PlanEngine, PlanService};
use crate::request::{RequestEngine, RequestService};
use crate::run::RunService;
use crate::run::application::{
    CheckContract, CheckRequest, EvidencePort, RunUseCases, SourceFreshness, SourceObservation,
    SourceWitness,
};
use crate::run::domain::{
    artifact::{Artifact, ArtifactType},
    check::{Check, CheckType},
    check_result::CheckResult,
    progress::{Progress, ProgressType},
    step::{Step, StepStatus, StepType},
};
use crate::run::engine::RunEngine;
use crate::run::report::{TestFailure, TestResults};

fn tool_with_name(name: &'static str) -> Tool {
    Tool::new(name, "Test tool", Arc::new(JsonObject::new()))
}

fn build_unified() -> UnifiedService {
    let mut cfg = DecisionConfig::default();
    cfg.display.color_output = false;
    let use_cases = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new(
        "test-app-views".into(),
    ))))
    .with_evidence(Arc::new(ReuseTestEvidence));
    let run = RunService::from_use_cases(use_cases.clone());
    let plan = PlanService::new(PlanEngine::new("test-app-views".into()), use_cases);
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

#[derive(Clone)]
struct ReceiptAttachStub {
    step: Step,
    check_results: BTreeMap<String, CheckResult>,
}

impl ServerHandler for ReceiptAttachStub {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(&[ProtocolVersion::V_2025_06_18])
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(vec![tool_with_name(
            "finish_step",
        )]))
    }

    async fn call_tool(
        &self,
        _request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let mut result = CallToolResult::structured(serde_json::json!({
            "value": {
                "id": self.step.id,
                "status": "done",
                "checks_count": self.step.checks.len(),
                "progress_count": self.step.progress.len(),
                "artifacts_count": self.step.artifacts.len(),
            },
            "source": { "kind": "memory" }
        }));
        AppViews::attach_step_receipt_meta(&mut result, &self.step, &self.check_results, &context);
        Ok(result.into())
    }
}

fn call_params(name: &str, args: serde_json::Value) -> CallToolRequestParams {
    CallToolRequestParams::new(name.to_owned())
        .with_arguments(args.as_object().cloned().expect("object arguments"))
}

fn sample_check(idx: usize, passed: bool, required: bool, details: String) -> Check {
    Check {
        check_result_id: Some(format!("cr-{idx}")),
        check_type: CheckType::Test,
        name: format!("check-{idx}"),
        passed,
        details,
        required,
        verified: true,
        command: Some(format!("cargo test check_{idx}")),
        exit_code: Some(if passed { 0 } else { 101 }),
        report: None,
        results: None,
        timestamp: format!("2026-12-06T00:00:{:02}Z", idx % 60),
    }
}

fn sample_progress(
    idx: usize,
    description: String,
    result: String,
    files_touched: Vec<String>,
) -> Progress {
    Progress {
        id: u32::try_from(idx + 1).expect("progress id"),
        step_id: "step-1".into(),
        timestamp: format!("2026-12-06T00:01:{:02}Z", idx % 60),
        progress_type: ProgressType::Code,
        description,
        files_touched,
        tools_used: vec!["edit".into()],
        result,
        note: None,
    }
}

fn sample_artifact(idx: usize, description: String) -> Artifact {
    Artifact {
        artifact_type: ArtifactType::File,
        reference: format!("src/file_{idx}.rs"),
        description,
    }
}

fn sample_completed_step(
    checks: Vec<Check>,
    progress: Vec<Progress>,
    artifacts: Vec<Artifact>,
) -> Step {
    Step {
        id: "step-1".into(),
        title: "Verify step receipt snapshot".into(),
        step_type: StepType::Implement,
        status: StepStatus::Done,
        estimate: Some("small".into()),
        started_at: Some("2026-12-06T00:00:00Z".into()),
        completed_at: Some("2026-12-06T00:05:00Z".into()),
        artifacts,
        checks,
        progress,
        waiting_reason: None,
        decision_thread: None,
        owner_session_id: None,
        follow_ups: Vec::new(),
    }
}

fn normalize_dynamic_fields(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        for key in ["timestamp", "started_at", "completed_at"] {
            if let Some(v) = obj.get_mut(key)
                && v.is_string()
            {
                assert!(
                    !v.as_str().unwrap_or_default().is_empty(),
                    "{key} must be non-empty"
                );
                *v = serde_json::Value::String("<timestamp>".into());
            }
        }
        for key in ["check_result_id", "id"] {
            if key == "check_result_id"
                && let Some(v) = obj.get_mut(key)
                && v.is_string()
            {
                *v = serde_json::Value::String("<id>".into());
            }
        }
        if let Some(cr) = obj
            .get_mut("check_result")
            .and_then(serde_json::Value::as_object_mut)
        {
            if let Some(id) = cr.get_mut("id")
                && id.is_string()
            {
                assert!(
                    !id.as_str().unwrap_or_default().is_empty(),
                    "check_result.id must be non-empty"
                );
                *id = serde_json::Value::String("<id>".into());
            }
            if let Some(dur) = cr.get_mut("duration_ms")
                && dur.is_number()
            {
                *dur = serde_json::json!(0);
            }
        }
        if let Some(v) = obj.get_mut("details")
            && let Some(s) = v.as_str()
            && let Some(start) = s.find("; queue ")
            && let Some(end) = s[start..].find(']')
        {
            let mut normalized = String::with_capacity(s.len());
            normalized.push_str(&s[..start]);
            normalized.push_str("; queue <ms>; execution <ms>]");
            normalized.push_str(&s[start + end + 1..]);
            *v = serde_json::Value::String(normalized);
        }
        for child in obj.values_mut() {
            normalize_dynamic_fields(child);
        }
    } else if let Some(arr) = value.as_array_mut() {
        for item in arr {
            normalize_dynamic_fields(item);
        }
    }
}

fn assert_wire_result_matches_baseline(plain: &CallToolResult, apps: &CallToolResult, label: &str) {
    assert_eq!(plain.is_error, apps.is_error, "{label} is_error mismatch");
    assert_eq!(
        plain.content.len(),
        1,
        "{label} plain expected 1 text content block"
    );
    assert_eq!(
        apps.content.len(),
        1,
        "{label} apps expected 1 text content block"
    );

    let plain_text = &plain.content[0].as_text().expect("plain text block").text;
    let apps_text = &apps.content[0].as_text().expect("apps text block").text;
    let plain_structured = plain
        .structured_content
        .as_ref()
        .expect("plain structured_content");
    let apps_structured = apps
        .structured_content
        .as_ref()
        .expect("apps structured_content");

    assert_eq!(
        plain_text,
        &serde_json::to_string(plain_structured).expect("serialize plain structured"),
        "{label} plain text must mirror structured_content"
    );
    assert_eq!(
        apps_text,
        &serde_json::to_string(apps_structured).expect("serialize apps structured"),
        "{label} apps text must mirror structured_content"
    );

    let mut plain_norm = plain_structured.clone();
    let mut apps_norm = apps_structured.clone();
    normalize_dynamic_fields(&mut plain_norm);
    normalize_dynamic_fields(&mut apps_norm);
    assert_eq!(
        serde_json::to_string(&apps_norm).expect("serialize normalized apps"),
        serde_json::to_string(&plain_norm).expect("serialize normalized plain"),
        "{label} normalized structured_content must match byte-for-byte"
    );

    let mut plain_text_val: serde_json::Value =
        serde_json::from_str(plain_text).expect("parse plain content json");
    let mut apps_text_val: serde_json::Value =
        serde_json::from_str(apps_text).expect("parse apps content json");
    normalize_dynamic_fields(&mut plain_text_val);
    normalize_dynamic_fields(&mut apps_text_val);
    assert_eq!(
        serde_json::to_string(&apps_text_val).expect("serialize normalized apps content"),
        serde_json::to_string(&plain_text_val).expect("serialize normalized plain content"),
        "{label} normalized text content must match byte-for-byte"
    );
}

async fn seed_step_over_wire(
    client: &rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
) {
    let peer = client.peer();
    let open = peer
        .call_tool(call_params(
            "run_open",
            serde_json::json!({
                "description": "Test inline cards",
                "scope": "inline-cards-parity"
            }),
        ))
        .await
        .expect("run_open");
    assert_ne!(open.is_error, Some(true), "run_open failed: {open:?}");

    let add = peer
        .call_tool(call_params(
            "arrange_steps",
            serde_json::json!({
                "action": "add",
                "step_id": "step-1",
                "title": "Inline card parity step",
                "step_type": "implement"
            }),
        ))
        .await
        .expect("arrange_steps add");
    assert_ne!(add.is_error, Some(true), "arrange_steps failed: {add:?}");

    let start = peer
        .call_tool(call_params(
            "start_step",
            serde_json::json!({ "step_id": "step-1" }),
        ))
        .await
        .expect("start_step");
    assert_ne!(start.is_error, Some(true), "start_step failed: {start:?}");

    let progress = peer
        .call_tool(call_params(
            "record_progress",
            serde_json::json!({
                "step_id": "step-1",
                "type": "code",
                "description": "Implemented parity step",
                "files_touched": ["src/lib.rs"],
                "result": "Ready to check"
            }),
        ))
        .await
        .expect("record_progress");
    assert_ne!(
        progress.is_error,
        Some(true),
        "record_progress failed: {progress:?}"
    );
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
    assert!(AppViews::is_ui_uri(AppViews::CHECK_CARD_URI));
    assert!(AppViews::is_ui_uri(AppViews::STEP_RECEIPT_URI));
    assert!(AppViews::is_ui_uri(AppViews::PLAN_BOARD_URI));
    assert!(AppViews::is_ui_uri(AppViews::DECISION_GRAPH_URI));
    assert!(AppViews::is_ui_uri("ui://magistr/other.html"));
    assert!(!AppViews::is_ui_uri("plan://view"));
    assert!(!AppViews::is_ui_uri("decisions://pinned"));
    assert!(!AppViews::is_ui_uri("https://example.com"));
    assert!(!AppViews::is_ui_uri(""));
}

#[test]
fn is_app_entrypoint_tool_matches_only_entrypoint_tools() {
    assert!(AppViews::is_app_entrypoint_tool("plan_status"));
    assert!(AppViews::is_app_entrypoint_tool("decision_log"));
    assert!(!AppViews::is_app_entrypoint_tool("plan_get"));
    assert!(!AppViews::is_app_entrypoint_tool("decision_get"));
    assert!(!AppViews::is_app_entrypoint_tool("decision_logs"));
    assert!(!AppViews::is_app_entrypoint_tool("decision_record"));
    assert!(!AppViews::is_app_entrypoint_tool("read"));
    assert!(!AppViews::is_app_entrypoint_tool("plan_export"));
    assert!(!AppViews::is_app_entrypoint_tool("context"));
    assert!(!AppViews::is_app_entrypoint_tool(""));
}

#[test]
fn append_app_entrypoint_tools_merges_visibility_without_duplicating() {
    let mut plan_with_existing_meta = tool_with_name("plan_status");
    let mut existing = MetaObject::new();
    existing.insert("existingKey".into(), serde_json::json!(true));
    existing.insert("ui".into(), serde_json::json!({ "customFlag": 1 }));
    plan_with_existing_meta.meta = Some(existing);

    let mut decision_with_existing_meta = tool_with_name("decision_log");
    let mut decision_existing = MetaObject::new();
    decision_existing.insert("existingDecisionKey".into(), serde_json::json!(true));
    decision_existing.insert("ui".into(), serde_json::json!({ "customDecisionFlag": 2 }));
    decision_with_existing_meta.meta = Some(decision_existing);

    let mut tools = vec![tool_with_name("context")];
    AppViews::append_app_entrypoint_tools(&mut tools, |name| match name {
        "plan_status" => Some(plan_with_existing_meta.clone()),
        "decision_log" => Some(decision_with_existing_meta.clone()),
        _ => None,
    });
    assert_eq!(tools.len(), 3);
    let appended_meta = tools[1].meta.as_ref().expect("appended plan_status meta");
    assert_eq!(
        appended_meta.get("existingKey"),
        Some(&serde_json::json!(true))
    );
    assert_eq!(
        appended_meta.get("ui"),
        Some(&serde_json::json!({
            "customFlag": 1,
            "visibility": ["app"]
        }))
    );

    let appended_decision_meta = tools[2].meta.as_ref().expect("appended decision_log meta");
    assert_eq!(
        appended_decision_meta.get("existingDecisionKey"),
        Some(&serde_json::json!(true))
    );
    assert_eq!(
        appended_decision_meta.get("ui"),
        Some(&serde_json::json!({
            "customDecisionFlag": 2,
            "visibility": ["app"]
        }))
    );

    // Calling again when both entrypoint tools are already present must not duplicate or alter them.
    let mut present_tools = vec![
        tool_with_name("context"),
        tool_with_name("plan_status"),
        tool_with_name("decision_log"),
    ];
    let lookup_called = std::cell::Cell::new(false);
    AppViews::append_app_entrypoint_tools(&mut present_tools, |name| {
        lookup_called.set(true);
        (name == "plan_status" || name == "decision_log").then(|| tool_with_name("plan_status"))
    });
    assert!(
        !lookup_called.get(),
        "must not call lookup when already present"
    );
    assert_eq!(
        present_tools
            .iter()
            .filter(|t| t.name == "plan_status")
            .count(),
        1
    );
    assert_eq!(
        present_tools
            .iter()
            .filter(|t| t.name == "decision_log")
            .count(),
        1
    );
    assert!(
        present_tools[1].meta.is_none(),
        "already-present plan_status must not gain app visibility"
    );
    assert!(
        present_tools[2].meta.is_none(),
        "already-present decision_log must not gain app visibility"
    );

    // Appending from empty meta followed by decorate_tools yields complete entrypoint metadata.
    let mut decorated = vec![tool_with_name("context")];
    AppViews::append_app_entrypoint_tools(&mut decorated, |name| match name {
        "plan_status" => Some(tool_with_name("plan_status")),
        "decision_log" => Some(tool_with_name("decision_log")),
        _ => None,
    });
    AppViews::decorate_tools(&mut decorated);
    let plan_meta = decorated[1].meta.as_ref().expect("decorated plan_status");
    assert_eq!(
        plan_meta.get("ui"),
        Some(&serde_json::json!({
            "visibility": ["app"],
            "resourceUri": AppViews::PLAN_BOARD_URI
        }))
    );
    assert_eq!(
        plan_meta.get(AppViews::ANTIGRAVITY_META_KEY),
        Some(&serde_json::json!({
            "entrypoints": [{ "type": "global", "title": "Magistr Plan" }]
        }))
    );

    let decision_meta = decorated[2].meta.as_ref().expect("decorated decision_log");
    assert_eq!(
        decision_meta.get("ui"),
        Some(&serde_json::json!({
            "visibility": ["app"],
            "resourceUri": AppViews::DECISION_GRAPH_URI
        }))
    );
    assert_eq!(
        decision_meta.get(AppViews::ANTIGRAVITY_META_KEY),
        Some(&serde_json::json!({
            "entrypoints": [{ "type": "global", "title": "Magistr Decisions" }]
        }))
    );
}

fn tool_with_ui_meta(
    name: &'static str,
    extra_key: Option<&str>,
    visibility: serde_json::Value,
) -> Tool {
    let mut tool = tool_with_name(name);
    let mut meta = MetaObject::new();
    if let Some(key) = extra_key {
        meta.insert(key.into(), serde_json::json!(true));
    }
    meta.insert("ui".into(), serde_json::json!({ "visibility": visibility }));
    tool.meta = Some(meta);
    tool
}

fn assert_decorated_tool_meta(
    tool: &Tool,
    label: &str,
    expected_extra_key: Option<&str>,
    expected_ui: serde_json::Value,
    expected_antigravity: Option<serde_json::Value>,
) {
    let meta = tool.meta.as_ref().unwrap_or_else(|| panic!("{label} meta"));
    if let Some(key) = expected_extra_key {
        assert_eq!(meta.get(key), Some(&serde_json::json!(true)));
    }
    assert_eq!(meta.get("ui"), Some(&expected_ui));
    match expected_antigravity {
        Some(expected) => {
            assert_eq!(meta.get(AppViews::ANTIGRAVITY_META_KEY), Some(&expected));
        }
        None => {
            assert!(
                !meta.contains_key(AppViews::ANTIGRAVITY_META_KEY),
                "{label} is an inline conversation card and must not declare aux_pane"
            );
        }
    }
}

fn assert_bare_global_entrypoint(name: &'static str, uri: &str, title: &str) {
    let mut tools = vec![tool_with_name(name)];
    AppViews::decorate_tools(&mut tools);
    assert_decorated_tool_meta(
        &tools[0],
        &format!("bare {name}"),
        None,
        serde_json::json!({ "resourceUri": uri }),
        Some(serde_json::json!({
            "entrypoints": [{ "type": "global", "title": title }]
        })),
    );
}

#[test]
fn decorate_tools_attaches_ui_metadata_only_to_context_tools() {
    let mut tools = vec![
        tool_with_ui_meta("context", Some("existingKey"), serde_json::json!(["app"])),
        tool_with_name("magistr_context"),
        tool_with_ui_meta("check_step", None, serde_json::json!(["model", "app"])),
        tool_with_name("finish_step"),
        tool_with_ui_meta(
            "plan_status",
            Some("existingPlanKey"),
            serde_json::json!(["app"]),
        ),
        tool_with_ui_meta(
            "decision_log",
            Some("existingDecisionKey"),
            serde_json::json!(["app"]),
        ),
        tool_with_name("read"),
        tool_with_name("plan_get"),
        tool_with_name("decision_get"),
        tool_with_name("start_step"),
    ];

    AppViews::decorate_tools(&mut tools);

    let aux_pane = Some(serde_json::json!({
        "entrypoints": [{ "type": "aux_pane", "title": "Magistr" }]
    }));
    assert_decorated_tool_meta(
        &tools[0],
        "context",
        Some("existingKey"),
        serde_json::json!({
            "visibility": ["app"],
            "resourceUri": AppViews::OVERVIEW_URI
        }),
        aux_pane.clone(),
    );
    assert_decorated_tool_meta(
        &tools[1],
        "magistr_context",
        None,
        serde_json::json!({ "resourceUri": AppViews::OVERVIEW_URI }),
        aux_pane,
    );
    assert_decorated_tool_meta(
        &tools[2],
        "check_step",
        None,
        serde_json::json!({
            "visibility": ["model", "app"],
            "resourceUri": AppViews::CHECK_CARD_URI
        }),
        None,
    );
    assert_decorated_tool_meta(
        &tools[3],
        "finish_step",
        None,
        serde_json::json!({ "resourceUri": AppViews::STEP_RECEIPT_URI }),
        None,
    );
    assert_decorated_tool_meta(
        &tools[4],
        "plan_status",
        Some("existingPlanKey"),
        serde_json::json!({
            "visibility": ["app"],
            "resourceUri": AppViews::PLAN_BOARD_URI
        }),
        Some(serde_json::json!({
            "entrypoints": [{ "type": "global", "title": "Magistr Plan" }]
        })),
    );
    assert_decorated_tool_meta(
        &tools[5],
        "decision_log",
        Some("existingDecisionKey"),
        serde_json::json!({
            "visibility": ["app"],
            "resourceUri": AppViews::DECISION_GRAPH_URI
        }),
        Some(serde_json::json!({
            "entrypoints": [{ "type": "global", "title": "Magistr Decisions" }]
        })),
    );

    assert!(tools[6].meta.is_none(), "read must remain untouched");
    assert!(tools[7].meta.is_none(), "plan_get must remain untouched");
    assert!(
        tools[8].meta.is_none(),
        "decision_get must remain untouched"
    );
    assert!(tools[9].meta.is_none(), "start_step must remain untouched");

    assert_bare_global_entrypoint("plan_status", AppViews::PLAN_BOARD_URI, "Magistr Plan");
    assert_bare_global_entrypoint(
        "decision_log",
        AppViews::DECISION_GRAPH_URI,
        "Magistr Decisions",
    );
}

#[test]
fn registered_views_list_and_read_within_size_budget() {
    let resources = AppViews::list_ui_resources();
    assert_eq!(resources.len(), 5);

    let expected_meta = [
        (
            AppViews::OVERVIEW_URI,
            "Magistr Overview",
            "Current project context, active step, and checks.",
        ),
        (
            AppViews::CHECK_CARD_URI,
            "Magistr Check Result",
            "Point-in-time check result summary, command, and bounded output.",
        ),
        (
            AppViews::STEP_RECEIPT_URI,
            "Magistr Step Receipt",
            "Point-in-time finished step receipt with checks, progress, and artifacts.",
        ),
        (
            AppViews::PLAN_BOARD_URI,
            "Magistr Plan Board",
            "Full-page plan board grouped by feature with readiness, blockers, and task details.",
        ),
        (
            AppViews::DECISION_GRAPH_URI,
            "Magistr Decisions",
            "Full-page decision graph showing notes, investigations, dependencies, and linked tasks.",
        ),
    ];

    for (idx, &(uri, name, description)) in expected_meta.iter().enumerate() {
        let resource = &resources[idx];
        assert_eq!(resource.uri, uri);
        assert_eq!(resource.name, name);
        assert_eq!(resource.description.as_deref(), Some(description));
        assert_eq!(resource.mime_type.as_deref(), Some(AppViews::MIME_TYPE));
        assert_eq!(
            resource.meta.as_ref().and_then(|m| m.get("ui")),
            Some(&serde_json::json!({ "prefersBorder": false }))
        );
    }

    let entries = AppViews::registered_html();
    assert_eq!(entries.len(), 5);
    for &(uri, html) in entries {
        assert!(AppViews::is_ui_uri(uri));
        assert!(!html.is_empty());
        assert!(html.len() < AppViews::MAX_HTML_BYTES);

        let read = AppViews::read_ui_resource(uri).expect("registered ui resource");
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
                assert!(text.contains("<!doctype html>"));
                assert_eq!(text, html);
                assert_eq!(
                    meta.as_ref().and_then(|m| m.get("ui")),
                    Some(&serde_json::json!({ "prefersBorder": false }))
                );
            }
            other => panic!("expected text resource contents, got {other:?}"),
        }
    }

    assert!(AppViews::read_ui_resource("ui://magistr/missing.html").is_none());
}

#[tokio::test]
async fn unified_service_gates_ui_resources_on_client_capability() {
    let all_uris = [
        AppViews::OVERVIEW_URI,
        AppViews::CHECK_CARD_URI,
        AppViews::STEP_RECEIPT_URI,
        AppViews::PLAN_BOARD_URI,
        AppViews::DECISION_GRAPH_URI,
    ];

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
    for uri in all_uris {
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
    assert_eq!(
        ui_resources
            .resources
            .iter()
            .filter(|r| AppViews::is_ui_uri(&r.uri))
            .count(),
        5
    );
    for uri in all_uris {
        assert!(
            ui_resources.resources.iter().any(|r| r.uri == uri),
            "capable client must see {uri}"
        );
        let read = ui_client
            .peer()
            .read_resource(ReadResourceRequestParams::new(uri))
            .await
            .expect("ui resources/read");
        assert_eq!(read.contents.len(), 1);
    }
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

fn assert_common_html_sandbox_invariants(uri: &str, html: &str) {
    let forbidden_schemes = ["http://", "https://", "ws://", "wss://"];
    let forbidden_apis = [
        "fetch(",
        "XMLHttpRequest",
        "WebSocket",
        "EventSource",
        "localStorage",
        "sessionStorage",
        "indexedDB",
        "document.cookie",
    ];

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
}

fn assert_plan_board_read_only(uri: &str, html: &str) {
    let forbidden_plan_board_ops = [
        "plan_export",
        "plan_add_task",
        "plan_set_status",
        "plan_update_task",
        "plan_retire_task",
        "plan_reprioritize",
        "plan_resolve_proposal",
        "plan_remove_proposal",
        "plan_set_feature",
        "plan_rename_feature",
        "plan_close_feature",
        "plan_focus_set",
        "plan_start_task",
        "plan_complete_task",
        "plan_set_waiting_on",
        "plan_clear_waiting_on",
        "plan_link",
        "tracker_setup",
        "arrange_steps",
        "start_step",
        "record_progress",
        "check_step",
        "finish_step",
        "run_open",
        "run_finish",
        "decision_record",
        "request_capture",
        "workspace_edit",
        "fs_write",
        "fs_edit",
        "\"write\"",
        "'write'",
        "\"edit\"",
        "'edit'",
        "\"undo\"",
        "'undo'",
    ];

    assert!(
        html.contains("const MAX_IN_FLIGHT = 4"),
        "{uri} must enforce MAX_IN_FLIGHT = 4 concurrency cap"
    );
    for forbidden_op in forbidden_plan_board_ops {
        assert!(
            !html.contains(forbidden_op),
            "{uri} must stay read-only and must not reference {forbidden_op}"
        );
    }
}

fn assert_decision_graph_read_only(uri: &str, html: &str) {
    let forbidden_decision_graph_ops = [
        "decision_record",
        "decision_wipe",
        "decision_pin",
        "decision_revise_estimate",
        "decision_set_thread_status",
        "decision_review",
        "decision_export",
        "plan_export",
        "plan_add_task",
        "plan_set_status",
        "plan_update_task",
        "plan_retire_task",
        "plan_reprioritize",
        "plan_resolve_proposal",
        "plan_remove_proposal",
        "plan_set_feature",
        "plan_rename_feature",
        "plan_close_feature",
        "plan_focus_set",
        "plan_start_task",
        "plan_complete_task",
        "plan_set_waiting_on",
        "plan_clear_waiting_on",
        "plan_link",
        "tracker_setup",
        "arrange_steps",
        "start_step",
        "record_progress",
        "check_step",
        "finish_step",
        "run_open",
        "run_finish",
        "run_reset",
        "run_block_step",
        "request_capture",
        "workspace_edit",
        "fs_write",
        "fs_edit",
        "\"write\"",
        "'write'",
        "\"edit\"",
        "'edit'",
        "\"undo\"",
        "'undo'",
    ];
    let allowed_decision_graph_ops = [
        "decision_log",
        "decision_logs",
        "decision_get",
        "decision_search",
        "plan_status",
        "plan_get",
        "run_status",
        "execute",
    ];

    assert!(
        html.contains("const MAX_IN_FLIGHT = 4"),
        "{uri} must enforce MAX_IN_FLIGHT = 4 concurrency cap"
    );
    for forbidden_op in forbidden_decision_graph_ops {
        assert!(
            !html.contains(forbidden_op),
            "{uri} must stay read-only and must not reference {forbidden_op}"
        );
    }
    for allowed_op in allowed_decision_graph_ops {
        assert!(
            html.contains(allowed_op),
            "{uri} must support allowed read-only op {allowed_op}"
        );
    }
}

#[test]
fn registered_html_passes_static_sandbox_audit() {
    let entries = AppViews::registered_html();
    assert_eq!(entries.len(), 5, "expected 5 registered UI views");

    for &(uri, html) in entries {
        assert_common_html_sandbox_invariants(uri, html);

        if uri == AppViews::OVERVIEW_URI {
            assert!(
                html.contains("const MAX_IN_FLIGHT = 4"),
                "{uri} must enforce MAX_IN_FLIGHT = 4 concurrency cap"
            );
        } else if uri == AppViews::PLAN_BOARD_URI {
            assert_plan_board_read_only(uri, html);
        } else if uri == AppViews::DECISION_GRAPH_URI {
            assert_decision_graph_read_only(uri, html);
        } else {
            assert!(
                uri == AppViews::CHECK_CARD_URI || uri == AppViews::STEP_RECEIPT_URI,
                "unexpected view URI {uri}"
            );
            assert!(
                !html.contains("tools/call"),
                "immutable snapshot card {uri} must make zero tools/call requests"
            );
        }
    }
}

#[test]
fn build_step_receipt_snapshot_orders_failed_checks_and_caps_counts() {
    let mut checks = Vec::new();
    for idx in 0..30 {
        let (passed, required, details) = match idx {
            5 => (
                false,
                true,
                format!("head-{}--TAIL-CHECK-5", "b".repeat(290)),
            ),
            19 => (false, false, "optional check 19 failed".into()),
            28 => (false, true, "required check 28 failed".into()),
            0 => (true, true, "a".repeat(300)),
            _ => (true, true, format!("ok-{idx}")),
        };
        checks.push(sample_check(idx, passed, required, details));
    }

    let mut progress = Vec::new();
    for idx in 0..26 {
        if idx == 0 {
            let files: Vec<String> = (0..12).map(|f| format!("src/mod_{f}.rs")).collect();
            progress.push(sample_progress(
                idx,
                "d".repeat(350),
                "r".repeat(300),
                files,
            ));
        } else {
            progress.push(sample_progress(
                idx,
                format!("progress-{idx}"),
                format!("done-{idx}"),
                vec![format!("src/p_{idx}.rs")],
            ));
        }
    }

    let mut artifacts = Vec::new();
    for idx in 0..18 {
        let desc = if idx == 0 {
            "x".repeat(200)
        } else {
            format!("artifact-{idx}")
        };
        artifacts.push(sample_artifact(idx, desc));
    }

    let step = sample_completed_step(checks, progress, artifacts);
    let snapshot = AppViews::build_step_receipt_snapshot(&step, &BTreeMap::new());

    assert_eq!(snapshot["schema"], 1);
    assert_eq!(snapshot["captured_at"], "2026-12-06T00:05:00Z");
    assert_eq!(
        snapshot["totals"],
        serde_json::json!({
            "checks": 30,
            "passed": 27,
            "failed": 3,
            "required_failed": 2,
            "progress": 26,
            "artifacts": 18,
        })
    );

    let snap_checks = snapshot["checks"].as_array().expect("checks array");
    assert_eq!(snap_checks.len(), 24);
    assert_eq!(snapshot["omitted_checks"], 6);
    assert_eq!(snap_checks[0]["name"], "check-5");
    assert_eq!(snap_checks[0]["passed"], false);
    assert_eq!(snap_checks[1]["name"], "check-19");
    assert_eq!(snap_checks[1]["passed"], false);
    assert_eq!(snap_checks[2]["name"], "check-28");
    assert_eq!(snap_checks[2]["passed"], false);
    assert_eq!(snap_checks[3]["name"], "check-0");
    assert_eq!(snap_checks[3]["passed"], true);

    let failed_details = snap_checks[0]["details"].as_str().expect("failed details");
    assert!(failed_details.starts_with('…'));
    assert!(failed_details.ends_with("--TAIL-CHECK-5"));
    assert_eq!(failed_details.chars().count(), 240);
    assert_eq!(snap_checks[0]["details_omitted_chars"], 309 - 239);

    let passed_details = snap_checks[3]["details"].as_str().expect("passed details");
    assert!(passed_details.ends_with('…'));
    assert_eq!(passed_details.chars().count(), 240);
    assert_eq!(snap_checks[3]["details_omitted_chars"], 300 - 239);

    let snap_progress = snapshot["progress"].as_array().expect("progress array");
    assert_eq!(snap_progress.len(), 24);
    assert_eq!(snapshot["omitted_progress"], 2);
    assert_eq!(snap_progress[0]["description_omitted_chars"], 350 - 279);
    assert_eq!(snap_progress[0]["result_omitted_chars"], 300 - 239);
    assert_eq!(
        snap_progress[0]["files_touched"]
            .as_array()
            .expect("files_touched")
            .len(),
        8
    );
    assert_eq!(snap_progress[0]["omitted_files"], 4);

    let snap_artifacts = snapshot["artifacts"].as_array().expect("artifacts array");
    assert_eq!(snap_artifacts.len(), 16);
    assert_eq!(snapshot["omitted_artifacts"], 2);
    assert_eq!(snap_artifacts[0]["description_omitted_chars"], 200 - 159);

    let encoded = serde_json::to_vec(&snapshot).expect("serialize snapshot");
    assert!(encoded.len() <= 64 * 1024);
}

#[test]
fn build_step_receipt_snapshot_enforces_64kib_budget_on_huge_step() {
    let huge_checks: Vec<Check> = (0..100)
        .map(|idx| {
            let mut check = sample_check(idx, idx % 5 != 0, true, "e".repeat(600));
            check.command = Some(format!("cargo test {} -- --nocapture", "arg_".repeat(40)));
            check.results = Some(TestResults {
                total: 50,
                passed: 40,
                failed: 10,
                skipped: 0,
                duration_ms: Some(1234),
                failures: (0..12)
                    .map(|f| TestFailure {
                        name: format!("suite_{idx}::case_{f}"),
                        message: Some("m".repeat(250)),
                    })
                    .collect(),
            });
            check
        })
        .collect();
    let huge_progress: Vec<Progress> = (0..100)
        .map(|idx| {
            let files: Vec<String> = (0..15)
                .map(|f| format!("crates/very_long_module_name_{idx}/src/file_{f}.rs"))
                .collect();
            sample_progress(idx, "p".repeat(600), "o".repeat(500), files)
        })
        .collect();
    let huge_artifacts: Vec<Artifact> = (0..100)
        .map(|idx| {
            let mut art = sample_artifact(idx, "z".repeat(400));
            art.reference = format!("crates/long_path_{idx}/src/{}.rs", "segment_".repeat(20));
            art
        })
        .collect();
    let huge_step = sample_completed_step(huge_checks, huge_progress, huge_artifacts);
    let huge_snapshot = AppViews::build_step_receipt_snapshot(&huge_step, &BTreeMap::new());
    let huge_bytes = serde_json::to_vec(&huge_snapshot).expect("serialize huge snapshot");
    assert!(
        huge_bytes.len() <= 64 * 1024,
        "huge snapshot exceeded 64 KiB cap: {}",
        huge_bytes.len()
    );
    assert!(
        huge_bytes.len() < AppViews::MAX_TOOL_RESULT_BYTES,
        "huge snapshot must remain well under MAX_TOOL_RESULT_BYTES"
    );
    assert_eq!(huge_snapshot["totals"]["checks"], 100);
    assert_eq!(huge_snapshot["totals"]["progress"], 100);
    assert_eq!(huge_snapshot["totals"]["artifacts"], 100);

    for (arr_key, omit_key) in [
        ("checks", "omitted_checks"),
        ("progress", "omitted_progress"),
        ("artifacts", "omitted_artifacts"),
    ] {
        let len = huge_snapshot[arr_key]
            .as_array()
            .expect("snapshot array")
            .len();
        let omitted = huge_snapshot[omit_key].as_u64().expect("omitted count");
        assert_eq!(
            len + usize::try_from(omitted).expect("usize omitted"),
            100,
            "{arr_key} + {omit_key} must equal 100"
        );
    }
}

#[tokio::test]
async fn attach_step_receipt_meta_gates_on_client_capability() {
    let step = sample_completed_step(
        vec![sample_check(0, true, true, "all good".into())],
        vec![sample_progress(
            0,
            "done".into(),
            "ok".into(),
            vec!["src/lib.rs".into()],
        )],
        vec![sample_artifact(0, "updated file".into())],
    );
    let check_results = BTreeMap::new();
    let expected_snapshot = AppViews::build_step_receipt_snapshot(&step, &check_results);

    let stub = ReceiptAttachStub {
        step: step.clone(),
        check_results: check_results.clone(),
    };
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let server_handle = tokio::spawn(async move {
        let running = stub.serve(server_io).await.expect("serve plain stub");
        let _ = running.waiting().await;
    });
    let plain_client = CapabilityClient { enable_ui: false }
        .serve(client_io)
        .await
        .expect("plain client");
    let plain_res = plain_client
        .peer()
        .call_tool(CallToolRequestParams::new("finish_step"))
        .await
        .expect("plain call_tool");
    assert!(
        plain_res.meta.is_none(),
        "plain client must receive no step receipt metadata"
    );
    let _ = plain_client.cancel().await;
    server_handle.abort();

    let stub = ReceiptAttachStub {
        step,
        check_results,
    };
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let server_handle = tokio::spawn(async move {
        let running = stub.serve(server_io).await.expect("serve ui stub");
        let _ = running.waiting().await;
    });
    let ui_client = CapabilityClient { enable_ui: true }
        .serve(client_io)
        .await
        .expect("ui client");
    let ui_res = ui_client
        .peer()
        .call_tool(CallToolRequestParams::new("finish_step"))
        .await
        .expect("ui call_tool");
    assert_eq!(ui_res.content, plain_res.content);
    assert_eq!(ui_res.structured_content, plain_res.structured_content);
    let receipt = ui_res
        .meta
        .as_ref()
        .and_then(|m| m.get(AppViews::STEP_RECEIPT_META_KEY))
        .expect("ui client must receive magistr/stepReceipt");
    assert_eq!(receipt, &expected_snapshot);
    let _ = ui_client.cancel().await;
    server_handle.abort();
}

async fn spawn_unified_client(
    enable_ui: bool,
) -> (
    rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
    tokio::task::JoinHandle<()>,
) {
    let server = build_unified();
    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    let server_handle = tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("serve unified");
        let _ = running.waiting().await;
    });
    let client = CapabilityClient { enable_ui }
        .serve(client_io)
        .await
        .expect("connect unified client");
    (client, server_handle)
}

async fn exercise_step_over_wire(
    client: &rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
) -> (CallToolResult, CallToolResult) {
    seed_step_over_wire(client).await;
    let check_res = client
        .peer()
        .call_tool(call_params(
            "check_step",
            serde_json::json!({
                "step_id": "step-1",
                "type": "test",
                "name": "parity-check",
                "command": "exit 0",
                "required": true
            }),
        ))
        .await
        .expect("call check_step");
    assert_ne!(
        check_res.is_error,
        Some(true),
        "check_step failed: {check_res:?}"
    );
    assert!(
        check_res.meta.is_none(),
        "check_step result carries no extra _meta"
    );

    let finish_res = client
        .peer()
        .call_tool(call_params(
            "finish_step",
            serde_json::json!({
                "step_id": "step-1",
                "artifacts": [{
                    "type": "file",
                    "ref": "src/lib.rs",
                    "description": "Updated lib"
                }]
            }),
        ))
        .await
        .expect("call finish_step");
    assert_ne!(
        finish_res.is_error,
        Some(true),
        "finish_step failed: {finish_res:?}"
    );
    (check_res, finish_res)
}

async fn assert_plain_unified_surface(
    client: &rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
    direct_tools_json: &str,
) -> (CallToolResult, CallToolResult) {
    let plain_list = client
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

    let plain_resources = client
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
    for uri in [
        AppViews::OVERVIEW_URI,
        AppViews::CHECK_CARD_URI,
        AppViews::STEP_RECEIPT_URI,
        AppViews::PLAN_BOARD_URI,
        AppViews::DECISION_GRAPH_URI,
    ] {
        let err = client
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

    let (plain_check, plain_finish) = exercise_step_over_wire(client).await;
    assert!(
        plain_finish.meta.is_none(),
        "plain finish_step must return meta: None"
    );
    (plain_check, plain_finish)
}

fn assert_wire_tool_meta(
    tools: &[Tool],
    name: &str,
    expected_uri: &str,
    expected_antigravity: Option<serde_json::Value>,
) {
    let tool = tools
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("ui {name} tool"));
    let meta = tool.meta.as_ref().unwrap_or_else(|| panic!("{name} _meta"));
    assert_eq!(
        meta.get("ui"),
        Some(&serde_json::json!({ "resourceUri": expected_uri }))
    );
    match expected_antigravity {
        Some(expected) => {
            assert_eq!(meta.get(AppViews::ANTIGRAVITY_META_KEY), Some(&expected));
        }
        None => {
            assert!(
                !meta.contains_key(AppViews::ANTIGRAVITY_META_KEY),
                "{name} must not declare aux_pane"
            );
        }
    }
}

async fn assert_apps_unified_tools(
    client: &rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
    direct_tools: &[Tool],
) {
    let ui_list = client.peer().list_tools(None).await.expect("ui tools/list");
    assert!(ui_list.next_cursor.is_none());
    assert_eq!(ui_list.tools.len(), direct_tools.len());

    assert_wire_tool_meta(&ui_list.tools, "check_step", AppViews::CHECK_CARD_URI, None);
    assert_wire_tool_meta(
        &ui_list.tools,
        "finish_step",
        AppViews::STEP_RECEIPT_URI,
        None,
    );
    assert_wire_tool_meta(
        &ui_list.tools,
        "plan_status",
        AppViews::PLAN_BOARD_URI,
        Some(serde_json::json!({
            "entrypoints": [{ "type": "global", "title": "Magistr Plan" }]
        })),
    );
    assert_wire_tool_meta(
        &ui_list.tools,
        "decision_log",
        AppViews::DECISION_GRAPH_URI,
        Some(serde_json::json!({
            "entrypoints": [{ "type": "global", "title": "Magistr Decisions" }]
        })),
    );

    let unchanged_count = ui_list
        .tools
        .iter()
        .filter(|t| {
            !matches!(
                t.name.as_ref(),
                "context"
                    | "magistr_context"
                    | "check_step"
                    | "finish_step"
                    | "plan_status"
                    | "decision_log"
            )
        })
        .map(|wire_tool| {
            let baseline = direct_tools
                .iter()
                .find(|t| t.name == wire_tool.name)
                .expect("matching baseline tool");
            assert_eq!(
                serde_json::to_string(wire_tool).expect("serialize wire tool"),
                serde_json::to_string(baseline).expect("serialize baseline tool"),
                "non-card tool {} must stay byte-for-byte identical",
                wire_tool.name
            );
        })
        .count();
    assert_eq!(unchanged_count, 53);
}

async fn assert_apps_ui_resources(
    client: &rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
) {
    let ui_resources = client
        .peer()
        .list_resources(None)
        .await
        .expect("ui resources/list");
    assert_eq!(
        ui_resources
            .resources
            .iter()
            .filter(|r| AppViews::is_ui_uri(&r.uri))
            .count(),
        5
    );
    for &(uri, expected_html) in AppViews::registered_html() {
        let resource = ui_resources
            .resources
            .iter()
            .find(|r| r.uri == uri)
            .unwrap_or_else(|| panic!("capable client must list {uri}"));
        assert_eq!(resource.mime_type.as_deref(), Some(AppViews::MIME_TYPE));
        assert_eq!(
            resource.meta.as_ref().and_then(|m| m.get("ui")),
            Some(&serde_json::json!({ "prefersBorder": false }))
        );

        let read = client
            .peer()
            .read_resource(ReadResourceRequestParams::new(uri))
            .await
            .expect("ui resources/read");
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
                    Some(&serde_json::json!({ "prefersBorder": false }))
                );
            }
            other => panic!("expected text resource contents, got {other:?}"),
        }
    }
}

async fn assert_apps_unified_surface(
    client: &rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
    direct_tools: &[Tool],
) {
    assert_apps_unified_tools(client, direct_tools).await;
    assert_apps_ui_resources(client).await;
}

async fn assert_receipt_immutable_across_later_step(
    ui_client: &rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
    ui_finish: &CallToolResult,
) {
    let receipt = ui_finish
        .meta
        .as_ref()
        .and_then(|m| m.get(AppViews::STEP_RECEIPT_META_KEY))
        .cloned()
        .expect("ui finish_step must carry magistr/stepReceipt");
    let captured_at = receipt["captured_at"].as_str().expect("captured_at string");
    assert!(!captured_at.is_empty());
    assert_eq!(receipt["captured_at"], receipt["step"]["completed_at"]);
    assert_eq!(receipt["step"]["id"], "step-1");
    assert_eq!(
        receipt["totals"],
        serde_json::json!({
            "checks": 1,
            "passed": 1,
            "failed": 0,
            "required_failed": 0,
            "progress": 1,
            "artifacts": 1,
        })
    );
    let receipt_json_before = serde_json::to_string(&receipt).expect("serialize receipt");

    let add_later = ui_client
        .peer()
        .call_tool(call_params(
            "arrange_steps",
            serde_json::json!({
                "action": "add",
                "step_id": "step-2",
                "title": "Later step",
                "step_type": "test"
            }),
        ))
        .await
        .expect("arrange_steps step-2");
    assert_ne!(add_later.is_error, Some(true));

    let start_later = ui_client
        .peer()
        .call_tool(call_params(
            "start_step",
            serde_json::json!({ "step_id": "step-2" }),
        ))
        .await
        .expect("start_step step-2");
    assert_ne!(start_later.is_error, Some(true));

    let check_later = ui_client
        .peer()
        .call_tool(call_params(
            "check_step",
            serde_json::json!({
                "step_id": "step-2",
                "type": "manual",
                "name": "later-check",
                "passed": false,
                "details": "failed later",
                "required": true
            }),
        ))
        .await
        .expect("check_step step-2");
    assert_ne!(check_later.is_error, Some(true));

    let status = ui_client
        .peer()
        .call_tool(CallToolRequestParams::new("run_status"))
        .await
        .expect("run_status");
    let status_val = status.structured_content.expect("run_status structured");
    assert_eq!(status_val["active_step"]["id"], "step-2");
    assert_eq!(status_val["steps"]["total"], 2);

    assert_eq!(
        serde_json::to_string(
            ui_finish
                .meta
                .as_ref()
                .and_then(|m| m.get(AppViews::STEP_RECEIPT_META_KEY))
                .expect("receipt meta still present")
        )
        .expect("re-serialize receipt"),
        receipt_json_before,
        "mutating RunEngine after finish_step must not alter returned receipt snapshot"
    );
}

#[tokio::test]
async fn unified_service_tools_list_and_resources_wire_parity() {
    let direct_tools = build_unified().list_tools_view();
    assert_eq!(direct_tools.len(), 57, "expected 57 UnifiedService tools");
    let direct_tools_json = serde_json::to_string(&direct_tools).expect("serialize direct tools");
    assert!(
        !direct_tools_json.contains(AppViews::ANTIGRAVITY_META_KEY),
        "baseline UnifiedService tools must not carry antigravity metadata"
    );

    let (plain_client, plain_handle) = spawn_unified_client(false).await;
    let (plain_check, plain_finish) =
        assert_plain_unified_surface(&plain_client, &direct_tools_json).await;
    let _ = plain_client.cancel().await;
    plain_handle.abort();

    let (ui_client, ui_handle) = spawn_unified_client(true).await;
    assert_apps_unified_surface(&ui_client, &direct_tools).await;
    let (ui_check, ui_finish) = exercise_step_over_wire(&ui_client).await;
    assert_wire_result_matches_baseline(&plain_check, &ui_check, "check_step");
    assert_wire_result_matches_baseline(&plain_finish, &ui_finish, "finish_step");
    assert_receipt_immutable_across_later_step(&ui_client, &ui_finish).await;

    let _ = ui_client.cancel().await;
    ui_handle.abort();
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

struct ReuseTestEvidence;

impl EvidencePort for ReuseTestEvidence {
    fn observe(&self) -> Result<Box<dyn SourceWitness>, String> {
        Ok(Box::new(FixedWitness))
    }

    fn can_reuse(&self, _request: &CheckRequest) -> bool {
        true
    }

    fn required_checks(&self) -> Result<Vec<CheckContract>, String> {
        Ok(Vec::new())
    }
}

async fn spawn_evidenced_ui_client() -> (
    rmcp::service::RunningService<rmcp::RoleClient, CapabilityClient>,
    tokio::task::JoinHandle<()>,
) {
    let mut cfg = DecisionConfig::default();
    cfg.display.color_output = false;
    let use_cases = RunUseCases::new(Arc::new(Mutex::new(RunEngine::new(
        "test-app-views".into(),
    ))))
    .with_evidence(Arc::new(ReuseTestEvidence));
    let run = RunService::from_use_cases(use_cases.clone());
    let plan = PlanService::new(PlanEngine::new("test-app-views".into()), use_cases);
    let server = UnifiedService::new(
        DecisionService::new(ReasoningServer::new(cfg)),
        run,
        plan,
        RequestService::new(RequestEngine::new("test-app-views".into())),
    );
    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    let server_handle = tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("serve unified");
        let _ = running.waiting().await;
    });
    let client = CapabilityClient { enable_ui: true }
        .serve(client_io)
        .await
        .expect("connect ui client");
    (client, server_handle)
}

async fn call_ok(
    peer: &rmcp::service::Peer<rmcp::RoleClient>,
    name: &str,
    args: serde_json::Value,
) -> CallToolResult {
    let res = peer
        .call_tool(call_params(name, args))
        .await
        .unwrap_or_else(|err| panic!("{name} failed: {err:?}"));
    assert_ne!(res.is_error, Some(true), "{name} returned error: {res:?}");
    res
}

fn assert_receipt_check_fields(checks: &[serde_json::Value], step0_cr_id: &str) {
    assert_eq!(checks.len(), 3, "expected 3 checks in receipt: {checks:?}");
    assert_eq!(checks[0]["name"], "optional-failing-check");
    assert_eq!(checks[0]["passed"], false);
    assert_eq!(checks[0]["reused"], false);
    assert_eq!(
        checks[0]["execution"],
        serde_json::json!({ "kind": "exited", "code": 7 })
    );
    assert!(
        checks[0]["duration_ms"].is_u64(),
        "failing Exited check must record duration_ms: {:?}",
        checks[0]
    );

    let unit_snap = checks[1..]
        .iter()
        .find(|c| c["name"] == "verified-unit")
        .expect("verified-unit in passing checks");
    assert_eq!(unit_snap["passed"], true);
    assert_eq!(unit_snap["reused"], false);
    assert_eq!(
        unit_snap["execution"],
        serde_json::json!({ "kind": "exited", "code": 0 })
    );
    assert!(
        unit_snap["duration_ms"].is_u64(),
        "verified Exited check must record duration_ms: {unit_snap:?}"
    );

    let reused_snap = checks[1..]
        .iter()
        .find(|c| c["name"] == "reusable-lint")
        .expect("reusable-lint in passing checks");
    assert_eq!(reused_snap["passed"], true);
    assert_eq!(reused_snap["reused"], true);
    assert_eq!(
        reused_snap["execution"],
        serde_json::json!({ "kind": "reused", "check_result_id": step0_cr_id })
    );
    assert!(
        reused_snap["duration_ms"].is_u64(),
        "reused check must record duration_ms: {reused_snap:?}"
    );
}

#[tokio::test]
async fn finish_step_receipt_includes_execution_reused_duration_and_failing_first() {
    let (client, server_handle) = spawn_evidenced_ui_client().await;
    let peer = client.peer();

    call_ok(
        peer,
        "run_open",
        serde_json::json!({ "description": "Test receipt check_result hydration", "scope": "receipt-checks" }),
    )
    .await;
    for step_id in ["step-0", "step-1"] {
        call_ok(
            peer,
            "arrange_steps",
            serde_json::json!({
                "action": "add",
                "step_id": step_id,
                "title": format!("Step {step_id}"),
                "step_type": "implement"
            }),
        )
        .await;
    }

    call_ok(
        peer,
        "start_step",
        serde_json::json!({ "step_id": "step-0" }),
    )
    .await;
    let seed_check = call_ok(
        peer,
        "check_step",
        serde_json::json!({
            "step_id": "step-0", "type": "lint", "name": "reusable-lint",
            "command": "exit 0", "required": true, "reuse": false
        }),
    )
    .await;
    let seed_sc = seed_check
        .structured_content
        .as_ref()
        .expect("seed structured");
    let step0_cr_id = seed_sc["check_result"]["id"]
        .as_str()
        .expect("id")
        .to_owned();
    assert_eq!(
        seed_sc["check_result"]["execution"],
        serde_json::json!({ "kind": "exited", "code": 0 })
    );
    call_ok(
        peer,
        "finish_step",
        serde_json::json!({ "step_id": "step-0" }),
    )
    .await;

    call_ok(
        peer,
        "start_step",
        serde_json::json!({ "step_id": "step-1" }),
    )
    .await;
    call_ok(
        peer,
        "check_step",
        serde_json::json!({
            "step_id": "step-1", "type": "test", "name": "verified-unit",
            "command": "exit 0", "required": true, "reuse": false
        }),
    )
    .await;
    let reused_check = call_ok(
        peer,
        "check_step",
        serde_json::json!({
            "step_id": "step-1", "type": "lint", "name": "reusable-lint",
            "command": "exit 0", "required": true, "reuse": true
        }),
    )
    .await;
    assert_eq!(
        reused_check.structured_content.as_ref().expect("sc")["check_result"]["execution"],
        serde_json::json!({ "kind": "reused", "check_result_id": step0_cr_id })
    );
    call_ok(
        peer,
        "check_step",
        serde_json::json!({
            "step_id": "step-1", "type": "review", "name": "optional-failing-check",
            "command": "exit 7", "required": false, "reuse": false
        }),
    )
    .await;
    let finish1 = call_ok(
        peer,
        "finish_step",
        serde_json::json!({ "step_id": "step-1" }),
    )
    .await;
    let receipt = finish1
        .meta
        .as_ref()
        .and_then(|m| m.get(AppViews::STEP_RECEIPT_META_KEY))
        .expect("finish_step must carry magistr/stepReceipt");
    let checks = receipt["checks"].as_array().expect("receipt checks array");
    assert_receipt_check_fields(checks, &step0_cr_id);

    let _ = client.cancel().await;
    server_handle.abort();
}
