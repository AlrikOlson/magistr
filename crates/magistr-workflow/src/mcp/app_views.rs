//! Interactive MCP Apps views served conditionally to capable clients.
//!
//! Clients that declare the `io.modelcontextprotocol/ui` extension receive
//! `ui://` view resources and tool `_meta` links to them; every other client
//! sees the plain text surface unchanged.

use std::collections::BTreeMap;

use rmcp::{
    RoleServer,
    model::{
        CallToolResult, ClientCapabilities, MetaObject, ReadResourceResult, Resource,
        ResourceContents, Tool,
    },
    service::RequestContext,
};

use crate::run::{
    application::CheckExecution,
    domain::{
        artifact::{Artifact, ArtifactType},
        check::{Check, CheckType},
        check_result::CheckResult,
        progress::Progress,
        step::{Step, StepStatus, StepType},
    },
};

const MAX_SNAPSHOT_BYTES: usize = 64 * 1024;
const MAX_RECEIPT_CHECKS: usize = 24;
const MAX_RECEIPT_PROGRESS: usize = 24;
const MAX_RECEIPT_ARTIFACTS: usize = 16;
const MAX_CHECK_DETAILS_CHARS: usize = 240;
const MAX_PROGRESS_DESC_CHARS: usize = 280;
const MAX_PROGRESS_RESULT_CHARS: usize = 240;
const MAX_PROGRESS_FILES: usize = 8;
const MAX_ARTIFACT_DESC_CHARS: usize = 160;
const APP_ENTRYPOINT_TOOLS: &[&str] = &["plan_status", "decision_log"];

/// Owns capability detection, tool metadata decoration, and `ui://` HTML view
/// resources for MCP Apps hosts.
pub struct AppViews;

impl AppViews {
    /// MCP Apps extension identifier declared in client capabilities.
    pub const EXTENSION_ID: &str = "io.modelcontextprotocol/ui";
    /// MIME type for MCP App HTML resources.
    pub const MIME_TYPE: &str = "text/html;profile=mcp-app";
    /// Antigravity host UI metadata key on decorated tools.
    pub const ANTIGRAVITY_META_KEY: &str = "com.google.antigravity/ui";
    /// Maximum allowed byte size for an embedded HTML view.
    pub const MAX_HTML_BYTES: usize = 10 * 1024 * 1024;
    /// Resource URI for the primary Magistr overview view.
    pub const OVERVIEW_URI: &str = "ui://magistr/overview.html";
    /// Resource URI for the inline check result card view.
    pub const CHECK_CARD_URI: &str = "ui://magistr/check-card.html";
    /// Resource URI for the inline finished-step receipt card view.
    pub const STEP_RECEIPT_URI: &str = "ui://magistr/step-receipt.html";
    /// Resource URI for the full-page Magistr plan board view.
    pub const PLAN_BOARD_URI: &str = "ui://magistr/plan-board.html";
    /// Resource URI for the full-page Magistr decision graph view.
    pub const DECISION_GRAPH_URI: &str = "ui://magistr/decision-graph.html";
    /// Tool result `_meta` key carrying the bounded finished-step receipt snapshot.
    pub const STEP_RECEIPT_META_KEY: &str = "magistr/stepReceipt";
    /// Maximum byte size allowed for a stored `CallToolResult`.
    pub const MAX_TOOL_RESULT_BYTES: usize = 1024 * 1024;
    /// Maximum inline conversation card height in pixels enforced by the host.
    pub const INLINE_MAX_HEIGHT_PX: u32 = 800;

    /// Returns `true` when client capabilities advertise MCP Apps support.
    #[must_use]
    pub fn supports_mcp_apps(capabilities: Option<&ClientCapabilities>) -> bool {
        capabilities
            .and_then(|caps| caps.extensions.as_ref())
            .is_some_and(|extensions| extensions.contains_key(Self::EXTENSION_ID))
    }

    /// Returns `true` when the requesting session supports MCP Apps.
    #[must_use]
    pub fn request_supports_mcp_apps(context: &RequestContext<RoleServer>) -> bool {
        Self::supports_mcp_apps(context.client_capabilities().as_ref())
    }

    /// Returns `true` for `ui://` resource URIs owned by [`AppViews`].
    #[must_use]
    pub fn is_ui_uri(uri: &str) -> bool {
        uri.starts_with("ui://")
    }

    /// Returns `true` when `name` is an MCP App entrypoint tool exposed to
    /// capable hosts outside the model's direct tool surface.
    #[must_use]
    pub fn is_app_entrypoint_tool(name: &str) -> bool {
        APP_ENTRYPOINT_TOOLS.contains(&name)
    }

    /// Append app-only entrypoint tools missing from `tools` with
    /// `_meta.ui.visibility = ["app"]`.
    pub fn append_app_entrypoint_tools<F>(tools: &mut Vec<Tool>, lookup: F)
    where
        F: Fn(&str) -> Option<Tool>,
    {
        for &name in APP_ENTRYPOINT_TOOLS {
            if !tools.iter().any(|t| t.name.as_ref() == name)
                && let Some(mut tool) = lookup(name)
            {
                merge_meta_object(
                    tool.meta.get_or_insert_with(MetaObject::new),
                    "ui",
                    serde_json::json!({ "visibility": ["app"] }),
                );
                tools.push(tool);
            }
        }
    }

    /// Attach MCP App view metadata to `context`, `magistr_context`,
    /// `check_step`, `finish_step`, `plan_status`, and `decision_log`, leaving
    /// all other tools untouched.
    pub fn decorate_tools(tools: &mut [Tool]) {
        for tool in tools {
            let binding = match tool.name.as_ref() {
                "context" | "magistr_context" => Some((
                    Self::OVERVIEW_URI,
                    Some(serde_json::json!([{ "type": "aux_pane", "title": "Magistr" }])),
                )),
                "check_step" => Some((Self::CHECK_CARD_URI, None)),
                "finish_step" => Some((Self::STEP_RECEIPT_URI, None)),
                "plan_status" => Some((
                    Self::PLAN_BOARD_URI,
                    Some(serde_json::json!([{ "type": "global", "title": "Magistr Plan" }])),
                )),
                "decision_log" => Some((
                    Self::DECISION_GRAPH_URI,
                    Some(serde_json::json!([{ "type": "global", "title": "Magistr Decisions" }])),
                )),
                _ => None,
            };
            let Some((resource_uri, entrypoints)) = binding else {
                continue;
            };
            let meta = tool.meta.get_or_insert_with(MetaObject::new);
            merge_meta_object(
                meta,
                "ui",
                serde_json::json!({ "resourceUri": resource_uri }),
            );
            if let Some(entrypoints) = entrypoints {
                merge_meta_object(
                    meta,
                    Self::ANTIGRAVITY_META_KEY,
                    serde_json::json!({ "entrypoints": entrypoints }),
                );
            }
        }
    }

    /// List the MCP App UI resources served to capable clients.
    #[must_use]
    pub fn list_ui_resources() -> Vec<Resource> {
        vec![
            ui_resource(
                Self::OVERVIEW_URI,
                "Magistr Overview",
                "Current project context, active step, and checks.",
            ),
            ui_resource(
                Self::CHECK_CARD_URI,
                "Magistr Check Result",
                "Point-in-time check result summary, command, and bounded output.",
            ),
            ui_resource(
                Self::STEP_RECEIPT_URI,
                "Magistr Step Receipt",
                "Point-in-time finished step receipt with checks, progress, and artifacts.",
            ),
            ui_resource(
                Self::PLAN_BOARD_URI,
                "Magistr Plan Board",
                "Full-page plan board grouped by feature with readiness, blockers, and task details.",
            ),
            ui_resource(
                Self::DECISION_GRAPH_URI,
                "Magistr Decisions",
                "Full-page decision graph showing notes, investigations, dependencies, and linked tasks.",
            ),
        ]
    }

    /// Read a registered `ui://` resource if `uri` matches a known view.
    #[must_use]
    pub fn read_ui_resource(uri: &str) -> Option<ReadResourceResult> {
        Self::registered_html()
            .iter()
            .find(|(registered_uri, _)| *registered_uri == uri)
            .map(|(_, html)| {
                ReadResourceResult::new(vec![ResourceContents::TextResourceContents {
                    uri: uri.into(),
                    mime_type: Some(Self::MIME_TYPE.into()),
                    text: (*html).into(),
                    meta: Some(ui_resource_meta()),
                }])
            })
    }

    /// Static `(uri, html)` pairs for every embedded MCP App view.
    #[must_use]
    pub fn registered_html() -> &'static [(&'static str, &'static str)] {
        &[
            (Self::OVERVIEW_URI, include_str!("views/overview.html")),
            (Self::CHECK_CARD_URI, include_str!("views/check-card.html")),
            (
                Self::STEP_RECEIPT_URI,
                include_str!("views/step-receipt.html"),
            ),
            (Self::PLAN_BOARD_URI, include_str!("views/plan-board.html")),
            (
                Self::DECISION_GRAPH_URI,
                include_str!("views/decision-graph.html"),
            ),
        ]
    }

    /// Attach a bounded finished-step receipt snapshot to `result.meta` when
    /// the requesting session supports MCP Apps, leaving plain clients and
    /// result content untouched.
    pub fn attach_step_receipt_meta(
        result: &mut CallToolResult,
        step: &Step,
        check_results: &BTreeMap<String, CheckResult>,
        context: &RequestContext<RoleServer>,
    ) {
        if !Self::request_supports_mcp_apps(context) {
            return;
        }
        let snapshot = Self::build_step_receipt_snapshot(step, check_results);
        let meta = result.meta.get_or_insert_with(MetaObject::new);
        meta.insert(Self::STEP_RECEIPT_META_KEY.to_string(), snapshot);
    }

    /// Build a bounded, point-in-time receipt snapshot from a completed `Step`.
    #[must_use]
    pub fn build_step_receipt_snapshot(
        step: &Step,
        check_results: &BTreeMap<String, CheckResult>,
    ) -> serde_json::Value {
        let captured_at = step
            .completed_at
            .clone()
            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
        let (checks, omitted_checks) = ordered_check_snapshots(&step.checks, check_results);
        let progress: Vec<serde_json::Value> = step
            .progress
            .iter()
            .take(MAX_RECEIPT_PROGRESS)
            .map(progress_snapshot)
            .collect();
        let artifacts: Vec<serde_json::Value> = step
            .artifacts
            .iter()
            .take(MAX_RECEIPT_ARTIFACTS)
            .map(artifact_snapshot)
            .collect();
        let mut snapshot = serde_json::json!({
            "schema": 1,
            "captured_at": captured_at,
            "step": {
                "id": step.id,
                "title": step.title,
                "type": step_type_wire(&step.step_type),
                "status": step_status_wire(step.status),
                "started_at": step.started_at,
                "completed_at": step.completed_at,
            },
            "totals": receipt_totals(step),
            "checks": checks,
            "omitted_checks": omitted_checks,
            "progress": progress,
            "omitted_progress": step.progress.len().saturating_sub(progress.len()),
            "artifacts": artifacts,
            "omitted_artifacts": step.artifacts.len().saturating_sub(artifacts.len()),
        });
        enforce_snapshot_budget(&mut snapshot, step);
        snapshot
    }
}

fn ui_resource(uri: &str, name: &str, description: &str) -> Resource {
    Resource::new(uri, name)
        .with_description(description)
        .with_mime_type(AppViews::MIME_TYPE)
        .with_meta(ui_resource_meta())
}

fn ui_resource_meta() -> MetaObject {
    let mut meta = MetaObject::new();
    meta.insert(
        "ui".to_string(),
        serde_json::json!({ "prefersBorder": false }),
    );
    meta
}

fn merge_meta_object(meta: &mut MetaObject, key: &str, entries: serde_json::Value) {
    if let Some(serde_json::Value::Object(existing)) = meta.get_mut(key)
        && let serde_json::Value::Object(new_entries) = entries
    {
        for (entry_key, entry_value) in new_entries {
            existing.insert(entry_key, entry_value);
        }
        return;
    }
    meta.insert(key.to_string(), entries);
}

fn receipt_totals(step: &Step) -> serde_json::Value {
    let passed = step.checks.iter().filter(|check| check.passed).count();
    let failed = step.checks.len().saturating_sub(passed);
    let required_failed = step
        .checks
        .iter()
        .filter(|check| check.required && !check.passed)
        .count();
    serde_json::json!({
        "checks": step.checks.len(),
        "passed": passed,
        "failed": failed,
        "required_failed": required_failed,
        "progress": step.progress.len(),
        "artifacts": step.artifacts.len(),
    })
}

fn ordered_check_snapshots(
    checks: &[Check],
    check_results: &BTreeMap<String, CheckResult>,
) -> (Vec<serde_json::Value>, usize) {
    let ordered: Vec<&Check> = checks
        .iter()
        .filter(|check| !check.passed)
        .chain(checks.iter().filter(|check| check.passed))
        .collect();
    let items: Vec<serde_json::Value> = ordered
        .iter()
        .take(MAX_RECEIPT_CHECKS)
        .map(|check| check_snapshot(check, check_results))
        .collect();
    let omitted = ordered.len().saturating_sub(items.len());
    (items, omitted)
}

fn check_snapshot(
    check: &Check,
    check_results: &BTreeMap<String, CheckResult>,
) -> serde_json::Value {
    let (details, details_omitted_chars) = if check.passed {
        truncate_head(&check.details, MAX_CHECK_DETAILS_CHARS)
    } else {
        truncate_tail(&check.details, MAX_CHECK_DETAILS_CHARS)
    };
    let record = check
        .check_result_id
        .as_deref()
        .and_then(|id| check_results.get(id));
    let execution = record.and_then(CheckResult::execution);
    let reused = matches!(execution, Some(CheckExecution::Reused { .. }));
    let duration_ms = record.and_then(|cr| cr.duration_ms);
    serde_json::json!({
        "name": check.name,
        "type": check_type_wire(&check.check_type),
        "passed": check.passed,
        "required": check.required,
        "verified": check.verified,
        "command": check.command,
        "exit_code": check.exit_code,
        "timestamp": check.timestamp,
        "check_result_id": check.check_result_id,
        "execution": execution,
        "reused": reused,
        "duration_ms": duration_ms,
        "details": details,
        "details_omitted_chars": details_omitted_chars,
        "results": check.results,
    })
}

fn progress_snapshot(entry: &Progress) -> serde_json::Value {
    let (description, description_omitted_chars) =
        truncate_head(&entry.description, MAX_PROGRESS_DESC_CHARS);
    let (result, result_omitted_chars) = truncate_head(&entry.result, MAX_PROGRESS_RESULT_CHARS);
    let files_touched: Vec<String> = entry
        .files_touched
        .iter()
        .take(MAX_PROGRESS_FILES)
        .cloned()
        .collect();
    let omitted_files = entry
        .files_touched
        .len()
        .saturating_sub(files_touched.len());
    serde_json::json!({
        "id": entry.id,
        "type": entry.progress_type.as_wire(),
        "description": description,
        "description_omitted_chars": description_omitted_chars,
        "result": result,
        "result_omitted_chars": result_omitted_chars,
        "files_touched": files_touched,
        "omitted_files": omitted_files,
        "timestamp": entry.timestamp,
        "note": entry.note,
    })
}

fn artifact_snapshot(artifact: &Artifact) -> serde_json::Value {
    let (description, description_omitted_chars) =
        truncate_head(&artifact.description, MAX_ARTIFACT_DESC_CHARS);
    serde_json::json!({
        "type": artifact_type_wire(&artifact.artifact_type),
        "ref": artifact.reference,
        "description": description,
        "description_omitted_chars": description_omitted_chars,
    })
}

fn enforce_snapshot_budget(snapshot: &mut serde_json::Value, step: &Step) {
    while !snapshot_fits(snapshot) && pop_largest_array_item(snapshot) {}
    if snapshot_fits(snapshot) {
        return;
    }
    if let Some(step_obj) = snapshot
        .get_mut("step")
        .and_then(serde_json::Value::as_object_mut)
    {
        let (title, _) = truncate_head(&step.title, MAX_CHECK_DETAILS_CHARS);
        let (id, _) = truncate_head(&step.id, 128);
        step_obj.insert("title".to_string(), serde_json::Value::String(title));
        step_obj.insert("id".to_string(), serde_json::Value::String(id));
        step_obj.insert("started_at".to_string(), serde_json::Value::Null);
        step_obj.insert("completed_at".to_string(), serde_json::Value::Null);
    }
    if !snapshot_fits(snapshot)
        && let Some(obj) = snapshot.as_object_mut()
    {
        obj.insert("captured_at".to_string(), serde_json::Value::Null);
    }
}

fn pop_largest_array_item(snapshot: &mut serde_json::Value) -> bool {
    let pairs = [
        ("checks", "omitted_checks"),
        ("artifacts", "omitted_artifacts"),
        ("progress", "omitted_progress"),
    ];
    let target = pairs
        .iter()
        .filter_map(|&(arr_key, omit_key)| {
            let len = snapshot
                .get(arr_key)
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len);
            (len > 0).then_some((len, arr_key, omit_key))
        })
        .max_by_key(|&(len, _, _)| len);
    let Some((_, arr_key, omit_key)) = target else {
        return false;
    };
    let popped = snapshot
        .get_mut(arr_key)
        .and_then(serde_json::Value::as_array_mut)
        .and_then(Vec::pop)
        .is_some();
    if popped {
        let current = snapshot
            .get(omit_key)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        if let Some(obj) = snapshot.as_object_mut() {
            obj.insert(omit_key.to_string(), serde_json::json!(current + 1));
        }
    }
    popped
}

fn snapshot_fits(snapshot: &serde_json::Value) -> bool {
    serde_json::to_vec(snapshot).is_ok_and(|bytes| bytes.len() <= MAX_SNAPSHOT_BYTES)
}

fn truncate_head(text: &str, max_chars: usize) -> (String, usize) {
    let total = text.chars().count();
    if total <= max_chars {
        return (text.to_string(), 0);
    }
    let Some(kept) = max_chars.checked_sub(1) else {
        return (String::new(), total);
    };
    let mut out: String = text.chars().take(kept).collect();
    out.push('…');
    (out, total - kept)
}

fn truncate_tail(text: &str, max_chars: usize) -> (String, usize) {
    let total = text.chars().count();
    if total <= max_chars {
        return (text.to_string(), 0);
    }
    let Some(kept) = max_chars.checked_sub(1) else {
        return (String::new(), total);
    };
    let mut out = String::from('…');
    out.extend(text.chars().skip(total - kept));
    (out, total - kept)
}

const fn step_type_wire(step_type: &StepType) -> &'static str {
    match step_type {
        StepType::Implement => "implement",
        StepType::Test => "test",
        StepType::Review => "review",
        StepType::Config => "config",
        StepType::Docs => "docs",
        StepType::Research => "research",
    }
}

const fn step_status_wire(status: StepStatus) -> &'static str {
    match status {
        StepStatus::Planned => "planned",
        StepStatus::Active => "active",
        StepStatus::Waiting => "waiting",
        StepStatus::Done => "done",
        StepStatus::Skipped => "skipped",
    }
}

const fn check_type_wire(check_type: &CheckType) -> &'static str {
    match check_type {
        CheckType::Test => "test",
        CheckType::Lint => "lint",
        CheckType::Typecheck => "typecheck",
        CheckType::Build => "build",
        CheckType::Review => "review",
        CheckType::Manual => "manual",
    }
}

const fn artifact_type_wire(artifact_type: &ArtifactType) -> &'static str {
    match artifact_type {
        ArtifactType::Commit => "commit",
        ArtifactType::Pr => "pr",
        ArtifactType::File => "file",
        ArtifactType::Config => "config",
        ArtifactType::Deployment => "deployment",
        ArtifactType::Release => "release",
    }
}

#[cfg(test)]
#[path = "app_views.tests.rs"]
mod tests;
