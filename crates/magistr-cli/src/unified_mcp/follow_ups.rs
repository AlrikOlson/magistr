//! Automatic follow-up observation and synchronization between workflow and workspace owners.

use std::collections::BTreeMap;

use rmcp::{
    ErrorData,
    model::{CallToolResult, ErrorCode, RequestMetaObject},
    service::{RequestContext, RoleServer, ServiceError},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{catalog::Operation, client, service::Service};

enum SyncAction {
    PreSync { propagate_errors: bool },
    PreBaselineAndPostMutation,
    PostRead,
    PostStartStep,
    None,
}

#[derive(Debug, Deserialize)]
struct WorkflowFollowUpProbe {
    #[serde(default)]
    cursors: BTreeMap<String, WorkflowCursor>,
    #[serde(default)]
    open_probes: Vec<WorkflowOpenProbe>,
    #[serde(default)]
    has_open_run: bool,
}

#[derive(Debug, Deserialize)]
struct WorkflowCursor {
    #[serde(default)]
    snapshot: Option<Value>,
    #[serde(default)]
    journal_seq: u64,
}

#[derive(Debug, Deserialize)]
struct WorkflowOpenProbe {
    path: String,
    #[serde(default)]
    target_hash_at_open: Option<String>,
    #[serde(default)]
    read_watermark_seq: u64,
}

pub(super) async fn call_with_sync(
    service: &Service,
    operation: &Operation,
    args: Value,
    context: &RequestContext<RoleServer>,
) -> Result<CallToolResult, ErrorData> {
    let forwarded_meta = service.forwarded_meta(context);
    let session_id = effective_session_id(service, &forwarded_meta);
    let action = classify_operation(
        operation.tool.name.as_ref(),
        operation.native_name.as_str(),
        &args,
    );

    match action {
        SyncAction::PreSync { propagate_errors } => {
            if let Err(error) = reconcile(
                service,
                &forwarded_meta,
                &session_id,
                false,
                context.ct.clone(),
            )
            .await
            {
                if propagate_errors {
                    return Err(error);
                }
                tracing::warn!(%error, tool = %operation.tool.name, "follow-up pre-sync degraded");
            }
            service
                .call_native(operation, args, forwarded_meta, context.ct.clone())
                .await
        }
        SyncAction::PreBaselineAndPostMutation => {
            if let Err(error) = ensure_baseline_before_mutation(
                service,
                &forwarded_meta,
                &session_id,
                context.ct.clone(),
            )
            .await
            {
                tracing::warn!(%error, tool = %operation.tool.name, "pre-mutation baseline sync degraded");
            }
            let result = service
                .call_native(operation, args, forwarded_meta.clone(), context.ct.clone())
                .await?;
            if !is_tool_failure(&result)
                && let Err(error) = reconcile(
                    service,
                    &forwarded_meta,
                    &session_id,
                    false,
                    context.ct.clone(),
                )
                .await
            {
                tracing::warn!(%error, tool = %operation.tool.name, "post-mutation follow-up sync degraded");
            }
            Ok(result)
        }
        SyncAction::PostRead => {
            let result = service
                .call_native(operation, args, forwarded_meta.clone(), context.ct.clone())
                .await?;
            if !is_tool_failure(&result)
                && let Err(error) = reconcile(
                    service,
                    &forwarded_meta,
                    &session_id,
                    true,
                    context.ct.clone(),
                )
                .await
            {
                tracing::warn!(%error, tool = %operation.tool.name, "post-read follow-up sync degraded");
            }
            Ok(result)
        }
        SyncAction::PostStartStep => {
            let result = service
                .call_native(operation, args, forwarded_meta.clone(), context.ct.clone())
                .await?;
            if !is_tool_failure(&result)
                && let Err(error) = reconcile(
                    service,
                    &forwarded_meta,
                    &session_id,
                    false,
                    context.ct.clone(),
                )
                .await
            {
                tracing::warn!(%error, "start_step follow-up baseline sync degraded");
            }
            Ok(result)
        }
        SyncAction::None => {
            service
                .call_native(operation, args, forwarded_meta, context.ct.clone())
                .await
        }
    }
}

fn classify_operation(public_name: &str, native_name: &str, args: &Value) -> SyncAction {
    match (public_name, native_name) {
        ("finish_step" | "plan_complete_task" | "run_follow_up", _) => SyncAction::PreSync {
            propagate_errors: true,
        },
        ("run_status" | "context", _) | (_, "magistr_context") => SyncAction::PreSync {
            propagate_errors: false,
        },
        ("start_step", _) => SyncAction::PostStartStep,
        ("edit" | "write" | "files", _) => {
            if args.get("dryRun").and_then(Value::as_bool) == Some(true) {
                SyncAction::None
            } else {
                SyncAction::PreBaselineAndPostMutation
            }
        }
        ("undo", _) => {
            if args.get("action").and_then(Value::as_str) == Some("list") {
                SyncAction::None
            } else {
                SyncAction::PreBaselineAndPostMutation
            }
        }
        ("script", _) => {
            if args.get("dryRun").and_then(Value::as_bool) == Some(false) {
                SyncAction::PreBaselineAndPostMutation
            } else {
                SyncAction::PostRead
            }
        }
        ("read" | "search", _) => SyncAction::PostRead,
        _ => SyncAction::None,
    }
}

fn effective_session_id(service: &Service, meta: &RequestMetaObject) -> String {
    meta.get("magistr/sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| service.session_id.clone(), str::to_owned)
}

fn is_tool_failure(result: &CallToolResult) -> bool {
    result.is_error == Some(true) || client::value(result).get("ok") == Some(&Value::Bool(false))
}

async fn ensure_baseline_before_mutation(
    service: &Service,
    meta: &RequestMetaObject,
    session_id: &str,
    cancel: CancellationToken,
) -> Result<(), ErrorData> {
    let _guard = service.follow_up_sync_lock.lock().await;
    let Some(probe) = probe_workflow(service, meta, session_id, cancel.clone()).await? else {
        return Ok(());
    };
    if !probe.has_open_run || probe.cursors.contains_key(session_id) {
        return Ok(());
    }
    sync_once(service, meta, session_id, &probe, true, cancel).await
}

async fn reconcile(
    service: &Service,
    meta: &RequestMetaObject,
    session_id: &str,
    only_if_open_probes: bool,
    cancel: CancellationToken,
) -> Result<(), ErrorData> {
    let _guard = service.follow_up_sync_lock.lock().await;
    let Some(probe) = probe_workflow(service, meta, session_id, cancel.clone()).await? else {
        return Ok(());
    };
    if !probe.has_open_run || (only_if_open_probes && probe.open_probes.is_empty()) {
        return Ok(());
    }
    sync_once(service, meta, session_id, &probe, false, cancel).await
}

async fn probe_workflow(
    service: &Service,
    meta: &RequestMetaObject,
    session_id: &str,
    cancel: CancellationToken,
) -> Result<Option<WorkflowFollowUpProbe>, ErrorData> {
    let result = match client::custom_request(
        &service.workflow,
        "magistr/runFollowUpProbe",
        Some(json!({ "session_id": session_id })),
        meta.clone(),
        cancel,
    )
    .await
    {
        Ok(result) => result,
        Err(ServiceError::McpError(err)) if err.code == ErrorCode::METHOD_NOT_FOUND => {
            return Ok(None);
        }
        Err(err) => return Err(client::error(err)),
    };
    let probe: WorkflowFollowUpProbe = serde_json::from_value(result.0).map_err(client::error)?;
    Ok(Some(probe))
}

async fn sync_once(
    service: &Service,
    meta: &RequestMetaObject,
    session_id: &str,
    probe: &WorkflowFollowUpProbe,
    force_initialize_only: bool,
    cancel: CancellationToken,
) -> Result<(), ErrorData> {
    let cursor = probe.cursors.get(session_id);
    let initialize_only = force_initialize_only || cursor.is_none();
    let previous_snapshot = if initialize_only {
        None
    } else {
        cursor.and_then(|c| c.snapshot.clone())
    };
    let since_journal_seq = cursor.map_or(0, |c| c.journal_seq);
    let open_probes: Vec<Value> = probe
        .open_probes
        .iter()
        .map(|item| {
            json!({
                "path": item.path,
                "target_hash_at_open": item.target_hash_at_open,
                "read_watermark_seq": item.read_watermark_seq,
            })
        })
        .collect();

    let ws_params = json!({
        "session_id": session_id,
        "previous_snapshot": previous_snapshot,
        "since_journal_seq": since_journal_seq,
        "initialize_only": initialize_only,
        "open_probes": open_probes,
    });
    let ws_result = match client::custom_request(
        &service.workspace,
        "magistr/followUpSync",
        Some(ws_params),
        meta.clone(),
        cancel.clone(),
    )
    .await
    {
        Ok(result) => result,
        Err(ServiceError::McpError(err)) if err.code == ErrorCode::METHOD_NOT_FOUND => {
            return Ok(());
        }
        Err(err) => return Err(client::error(err)),
    };

    let sync = map_workspace_sync_to_workflow(session_id, &ws_result.0);
    let wf_params = json!({
        "sync": sync,
    });
    match client::custom_request(
        &service.workflow,
        "magistr/runFollowUpSync",
        Some(wf_params),
        meta.clone(),
        cancel,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(ServiceError::McpError(err)) if err.code == ErrorCode::METHOD_NOT_FOUND => Ok(()),
        Err(err) => Err(client::error(err)),
    }
}

fn map_workspace_sync_to_workflow(session_id: &str, output: &Value) -> Value {
    let candidates = output
        .get("candidates")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|cand| {
                    json!({
                        "path": cand.get("path").cloned().unwrap_or(Value::Null),
                        "kind": cand.get("kind").cloned().unwrap_or(Value::Null),
                        "disposition": cand.get("disposition").cloned().unwrap_or(Value::Null),
                        "confidence": cand.get("confidence").cloned().unwrap_or(Value::Null),
                        "location": {
                            "line": cand.get("line").cloned().unwrap_or(Value::Null),
                            "column": cand.get("column").cloned().unwrap_or(Value::Null),
                            "excerpt": cand.get("excerpt").cloned().unwrap_or(Value::Null),
                        },
                        "causes": cand.get("causes").cloned().unwrap_or_else(|| json!([])),
                        "target_hash_at_open": cand.get("target_hash_at_open").cloned().unwrap_or(Value::Null),
                        "read_watermark_seq": cand.get("read_watermark_seq").cloned().unwrap_or_else(|| json!(0)),
                        "affected_at_ms": cand.get("affected_at_ms").cloned().unwrap_or_else(|| json!(0)),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    json!({
        "session_id": session_id,
        "cursor": {
            "snapshot": output.get("current_snapshot").cloned().unwrap_or(Value::Null),
            "journal_seq": output.get("latest_journal_seq").cloned().unwrap_or_else(|| json!(0)),
        },
        "latest_read_seq": output.get("latest_read_seq").cloned().unwrap_or_else(|| json!(0)),
        "edited_files": output.get("edited_files").cloned().unwrap_or_else(|| json!([])),
        "read_cleared": output.get("read_cleared").cloned().unwrap_or_else(|| json!([])),
        "probed_current_hashes": output.get("probed_current_hashes").cloned().unwrap_or_else(|| json!({})),
        "candidates": candidates,
    })
}

#[cfg(test)]
#[path = "follow_ups.tests.rs"]
mod tests;
