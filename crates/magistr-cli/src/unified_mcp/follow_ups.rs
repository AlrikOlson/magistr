//! Automatic follow-up observation and synchronization between workflow and workspace owners.

use std::collections::{BTreeMap, BTreeSet};

use magistr_workflow::run::{
    DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES, DEFAULT_EDIT_FOLLOW_UP_MAX_ITEMS,
    application::{FollowUpDeliveryReport, FollowUpSyncSummary},
    domain::follow_up::{
        FollowUpCause, FollowUpConfidence, FollowUpDisposition, FollowUpKind, FollowUpLocation,
        FollowUpStatus, StepFollowUp,
    },
    format_edit_follow_ups,
};
use magistr_workspace::{
    affected_candidates::{CandidateConfidence, CandidateDisposition, CandidateKind},
    follow_up_sync::{FollowUpSyncCandidate, FollowUpSyncOutput},
};
use rmcp::{
    ErrorData, Peer,
    model::{CallToolResult, ContentBlock, ErrorCode, RequestMetaObject},
    service::{RequestContext, RoleClient, RoleServer, ServiceError},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{catalog::Operation, client, service::Service};

#[derive(Debug, Default)]
pub(super) struct DeliveryTracker {
    pub(super) had_applied_mutation: bool,
    pub(super) ran_reconcile: bool,
    pub(super) caused_follow_ups: Vec<StepFollowUp>,
}

impl DeliveryTracker {
    fn record_mutation(
        &mut self,
        caused: Vec<StepFollowUp>,
        cleared_looked_at: &[String],
        cleared_changed: &[String],
    ) {
        self.had_applied_mutation = true;
        self.prune_cleared(cleared_looked_at, cleared_changed);
        for item in caused {
            if let Some(existing) = self
                .caused_follow_ups
                .iter_mut()
                .find(|entry| entry.path == item.path)
            {
                *existing = item;
            } else {
                self.caused_follow_ups.push(item);
            }
        }
    }

    fn prune_cleared(&mut self, cleared_looked_at: &[String], cleared_changed: &[String]) {
        if cleared_looked_at.is_empty() && cleared_changed.is_empty() {
            return;
        }
        self.caused_follow_ups.retain(|item| {
            !cleared_looked_at.iter().any(|path| path == &item.path)
                && !cleared_changed.iter().any(|path| path == &item.path)
        });
    }
}

enum SyncAction {
    PreSync { propagate_errors: bool },
    PreBaselineAndPostMutation,
    PostRead,
    PostStartStep,
    None,
}

#[derive(Debug, Deserialize)]
pub(crate) struct WorkflowFollowUpProbe {
    #[serde(default)]
    pub(crate) cursors: BTreeMap<String, WorkflowCursor>,
    #[serde(default)]
    pub(crate) open_probes: Vec<WorkflowOpenProbe>,
    #[serde(default)]
    pub(crate) has_open_run: bool,
    #[serde(default)]
    pub(crate) active_step_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct WorkflowCursor {
    #[serde(default)]
    pub(crate) snapshot: Option<Value>,
    #[serde(default)]
    pub(crate) journal_seq: u64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct WorkflowOpenProbe {
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) target_hash_at_open: Option<String>,
    #[serde(default)]
    pub(crate) read_watermark_seq: u64,
}

pub(super) async fn call_with_sync(
    service: &Service,
    operation: &Operation,
    args: Value,
    context: &RequestContext<RoleServer>,
    tracker: &mut DeliveryTracker,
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
            match reconcile(
                service,
                &forwarded_meta,
                &session_id,
                false,
                context.ct.clone(),
                Some(tracker),
            )
            .await
            {
                Ok(()) => tracker.ran_reconcile = true,
                Err(error) => {
                    if propagate_errors {
                        return Err(error);
                    }
                    tracing::warn!(%error, tool = %operation.tool.name, "follow-up pre-sync degraded");
                }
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
                && let Err(error) = reconcile_mutation(
                    service,
                    &forwarded_meta,
                    &session_id,
                    context.ct.clone(),
                    tracker,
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
            if !is_tool_failure(&result) {
                match reconcile(
                    service,
                    &forwarded_meta,
                    &session_id,
                    true,
                    context.ct.clone(),
                    Some(tracker),
                )
                .await
                {
                    Ok(()) => tracker.ran_reconcile = true,
                    Err(error) => {
                        tracing::warn!(%error, tool = %operation.tool.name, "post-read follow-up sync degraded");
                    }
                }
            }
            Ok(result)
        }
        SyncAction::PostStartStep => {
            let result = service
                .call_native(operation, args, forwarded_meta.clone(), context.ct.clone())
                .await?;
            if !is_tool_failure(&result) {
                match reconcile(
                    service,
                    &forwarded_meta,
                    &session_id,
                    false,
                    context.ct.clone(),
                    Some(tracker),
                )
                .await
                {
                    Ok(()) => tracker.ran_reconcile = true,
                    Err(error) => {
                        tracing::warn!(%error, "start_step follow-up baseline sync degraded");
                    }
                }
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

pub(super) async fn finalize_reply(
    service: &Service,
    context: &RequestContext<RoleServer>,
    tracker: &DeliveryTracker,
    result: &mut CallToolResult,
) {
    let forwarded_meta = service.forwarded_meta(context);
    let session_id = effective_session_id(service, &forwarded_meta);

    if !tracker.had_applied_mutation
        && !tracker.ran_reconcile
        && let Err(error) = reconcile(
            service,
            &forwarded_meta,
            &session_id,
            true,
            context.ct.clone(),
            None,
        )
        .await
    {
        tracing::warn!(%error, "reply-time follow-up reconcile degraded");
    }

    let report =
        match report_session_follow_ups(service, &forwarded_meta, &session_id, context.ct.clone())
            .await
        {
            Ok(report) => report,
            Err(error) => {
                tracing::warn!(%error, "follow-up delivery report degraded");
                None
            }
        };

    if let Some(text) = reply_decoration_text(tracker, report.as_ref()) {
        result.content.push(ContentBlock::text(text));
    }
}

fn reply_decoration_text(
    tracker: &DeliveryTracker,
    report: Option<&FollowUpDeliveryReport>,
) -> Option<String> {
    if tracker.had_applied_mutation
        && !tracker.caused_follow_ups.is_empty()
        && let Some(formatted) = format_edit_follow_ups(
            &tracker.caused_follow_ups,
            DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES,
            DEFAULT_EDIT_FOLLOW_UP_MAX_ITEMS,
        )
    {
        return Some(formatted);
    }
    report.and_then(|item| item.changed.then(|| item.count_line.clone()).flatten())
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
    let probe = probe_workflow(service, meta, session_id, cancel.clone()).await?;
    if let Some(probe) = probe.as_ref().filter(|p| p.has_open_run) {
        if let Some(cursor) = probe.cursors.get(session_id) {
            if let Some(snapshot) = cursor.snapshot.as_ref() {
                let mut fallback = service.fallback_snapshots.lock().await;
                fallback.entry(session_id.to_owned()).or_insert_with(|| {
                    json!({
                        "snapshot": snapshot.clone(),
                        "journal_seq": cursor.journal_seq,
                    })
                });
            }
            return Ok(());
        }
        if let Some((ws_out, _)) = sync_once(service, meta, session_id, probe, true, cancel).await?
        {
            store_fallback_snapshot(service, session_id, &ws_out).await;
        }
        return Ok(());
    }
    let has_fallback = {
        let fallback = service.fallback_snapshots.lock().await;
        fallback.contains_key(session_id)
    };
    if has_fallback {
        return Ok(());
    }
    if let Some(ws_out) = call_workspace_follow_up_sync_peer(
        &service.workspace,
        meta,
        WorkspaceSyncRequest {
            session_id,
            previous_snapshot: None,
            since_journal_seq: 0,
            initialize_only: true,
            open_probes: &[],
        },
        cancel,
    )
    .await?
    {
        store_fallback_snapshot(service, session_id, &ws_out).await;
    }
    Ok(())
}

async fn reconcile(
    service: &Service,
    meta: &RequestMetaObject,
    session_id: &str,
    only_if_open_probes: bool,
    cancel: CancellationToken,
    tracker: Option<&mut DeliveryTracker>,
) -> Result<(), ErrorData> {
    let _guard = service.follow_up_sync_lock.lock().await;
    let Some(probe) = probe_workflow(service, meta, session_id, cancel.clone()).await? else {
        return Ok(());
    };
    if !probe.has_open_run || (only_if_open_probes && probe.open_probes.is_empty()) {
        return Ok(());
    }
    let Some((ws_out, wf_summary)) =
        sync_once(service, meta, session_id, &probe, false, cancel).await?
    else {
        return Ok(());
    };
    store_fallback_snapshot(service, session_id, &ws_out).await;
    if let Some(tracker) = tracker {
        tracker.prune_cleared(&wf_summary.cleared_looked_at, &wf_summary.cleared_changed);
    }
    Ok(())
}

async fn reconcile_mutation(
    service: &Service,
    meta: &RequestMetaObject,
    session_id: &str,
    cancel: CancellationToken,
    tracker: &mut DeliveryTracker,
) -> Result<(), ErrorData> {
    let _guard = service.follow_up_sync_lock.lock().await;
    let probe = probe_workflow(service, meta, session_id, cancel.clone()).await?;
    if let Some(probe) = probe.as_ref().filter(|p| p.has_open_run) {
        let Some((ws_out, wf_summary)) =
            sync_once(service, meta, session_id, probe, false, cancel).await?
        else {
            return Ok(());
        };
        tracker.ran_reconcile = true;
        store_fallback_snapshot(service, session_id, &ws_out).await;
        let caused = if !wf_summary.caused_follow_ups.is_empty() {
            wf_summary.caused_follow_ups
        } else if wf_summary.skipped_foreign_session || probe.active_step_id.is_none() {
            candidates_to_follow_ups(&ws_out, session_id)
        } else {
            Vec::new()
        };
        tracker.record_mutation(
            caused,
            &wf_summary.cleared_looked_at,
            &wf_summary.cleared_changed,
        );
        return Ok(());
    }

    let (previous_snapshot, since_journal_seq) = {
        let fallback = service.fallback_snapshots.lock().await;
        fallback
            .get(session_id)
            .map(|cursor| {
                (
                    cursor.get("snapshot").cloned(),
                    cursor
                        .get("journal_seq")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                )
            })
            .unwrap_or((None, 0))
    };
    let initialize_only = previous_snapshot.is_none();
    let Some(ws_out) = call_workspace_follow_up_sync_peer(
        &service.workspace,
        meta,
        WorkspaceSyncRequest {
            session_id,
            previous_snapshot,
            since_journal_seq,
            initialize_only,
            open_probes: &[],
        },
        cancel,
    )
    .await?
    else {
        return Ok(());
    };
    tracker.ran_reconcile = true;
    store_fallback_snapshot(service, session_id, &ws_out).await;
    let caused = if initialize_only {
        Vec::new()
    } else {
        candidates_to_follow_ups(&ws_out, session_id)
    };
    tracker.record_mutation(caused, &[], &[]);
    Ok(())
}

async fn probe_workflow(
    service: &Service,
    meta: &RequestMetaObject,
    session_id: &str,
    cancel: CancellationToken,
) -> Result<Option<WorkflowFollowUpProbe>, ErrorData> {
    probe_workflow_peer(&service.workflow, meta, Some(session_id), cancel).await
}

pub(crate) async fn probe_workflow_peer(
    workflow: &Peer<RoleClient>,
    meta: &RequestMetaObject,
    session_id: Option<&str>,
    cancel: CancellationToken,
) -> Result<Option<WorkflowFollowUpProbe>, ErrorData> {
    let params = session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|sid| json!({ "session_id": sid }));
    let result = match client::custom_request(
        workflow,
        "magistr/runFollowUpProbe",
        params,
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

async fn report_session_follow_ups(
    service: &Service,
    meta: &RequestMetaObject,
    session_id: &str,
    cancel: CancellationToken,
) -> Result<Option<FollowUpDeliveryReport>, ErrorData> {
    let _guard = service.follow_up_sync_lock.lock().await;
    report_session_follow_ups_peer(&service.workflow, meta, session_id, true, cancel).await
}

pub(crate) async fn report_session_follow_ups_peer(
    workflow: &Peer<RoleClient>,
    meta: &RequestMetaObject,
    session_id: &str,
    acknowledge: bool,
    cancel: CancellationToken,
) -> Result<Option<FollowUpDeliveryReport>, ErrorData> {
    let result = match client::custom_request(
        workflow,
        "magistr/runFollowUpReport",
        Some(json!({
            "session_id": session_id,
            "acknowledge": acknowledge,
        })),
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
    let report: FollowUpDeliveryReport = serde_json::from_value(result.0).map_err(client::error)?;
    Ok(Some(report))
}

async fn sync_once(
    service: &Service,
    meta: &RequestMetaObject,
    session_id: &str,
    probe: &WorkflowFollowUpProbe,
    force_initialize_only: bool,
    cancel: CancellationToken,
) -> Result<Option<(FollowUpSyncOutput, FollowUpSyncSummary)>, ErrorData> {
    sync_once_peers(
        &service.workflow,
        &service.workspace,
        meta,
        session_id,
        probe,
        force_initialize_only,
        cancel,
    )
    .await
}

pub(crate) async fn sync_once_peers(
    workflow: &Peer<RoleClient>,
    workspace: &Peer<RoleClient>,
    meta: &RequestMetaObject,
    session_id: &str,
    probe: &WorkflowFollowUpProbe,
    force_initialize_only: bool,
    cancel: CancellationToken,
) -> Result<Option<(FollowUpSyncOutput, FollowUpSyncSummary)>, ErrorData> {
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

    let Some(ws_out) = call_workspace_follow_up_sync_peer(
        workspace,
        meta,
        WorkspaceSyncRequest {
            session_id,
            previous_snapshot,
            since_journal_seq,
            initialize_only,
            open_probes: &open_probes,
        },
        cancel.clone(),
    )
    .await?
    else {
        return Ok(None);
    };

    let sync = map_workspace_sync_to_workflow(session_id, &ws_out)?;
    let wf_params = json!({
        "sync": sync,
    });
    let wf_result = match client::custom_request(
        workflow,
        "magistr/runFollowUpSync",
        Some(wf_params),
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
    let summary: FollowUpSyncSummary =
        serde_json::from_value(wf_result.0).map_err(client::error)?;
    Ok(Some((ws_out, summary)))
}

struct WorkspaceSyncRequest<'a> {
    session_id: &'a str,
    previous_snapshot: Option<Value>,
    since_journal_seq: u64,
    initialize_only: bool,
    open_probes: &'a [Value],
}

async fn call_workspace_follow_up_sync_peer(
    workspace: &Peer<RoleClient>,
    meta: &RequestMetaObject,
    request: WorkspaceSyncRequest<'_>,
    cancel: CancellationToken,
) -> Result<Option<FollowUpSyncOutput>, ErrorData> {
    let ws_params = json!({
        "session_id": request.session_id,
        "previous_snapshot": request.previous_snapshot,
        "since_journal_seq": request.since_journal_seq,
        "initialize_only": request.initialize_only,
        "open_probes": request.open_probes,
    });
    let ws_result = match client::custom_request(
        workspace,
        "magistr/followUpSync",
        Some(ws_params),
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
    let output: FollowUpSyncOutput = serde_json::from_value(ws_result.0).map_err(client::error)?;
    Ok(Some(output))
}

async fn store_fallback_snapshot(service: &Service, session_id: &str, output: &FollowUpSyncOutput) {
    if let Ok(snapshot) = serde_json::to_value(&output.current_snapshot) {
        let mut fallback = service.fallback_snapshots.lock().await;
        fallback.insert(
            session_id.to_owned(),
            json!({
                "snapshot": snapshot,
                "journal_seq": output.latest_journal_seq,
            }),
        );
    }
}

fn candidates_to_follow_ups(output: &FollowUpSyncOutput, session_id: &str) -> Vec<StepFollowUp> {
    candidates_to_step_follow_ups(&output.candidates, &output.edited_files, Some(session_id))
}

pub(crate) fn candidates_to_step_follow_ups(
    candidates: &[FollowUpSyncCandidate],
    excluded_paths: &[String],
    session_id: Option<&str>,
) -> Vec<StepFollowUp> {
    let excluded: BTreeSet<&str> = excluded_paths.iter().map(String::as_str).collect();
    let session = session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    candidates
        .iter()
        .filter(|cand| !excluded.contains(cand.path.as_str()))
        .map(|cand| candidate_to_step_follow_up(cand, session.clone()))
        .collect()
}

fn candidate_to_step_follow_up(
    cand: &FollowUpSyncCandidate,
    session_id: Option<String>,
) -> StepFollowUp {
    StepFollowUp {
        path: cand.path.clone(),
        kind: match cand.kind {
            CandidateKind::Source => FollowUpKind::Source,
            CandidateKind::Test => FollowUpKind::Test,
            CandidateKind::Doc => FollowUpKind::Doc,
        },
        disposition: match cand.disposition {
            CandidateDisposition::Blocking => FollowUpDisposition::Blocking,
            CandidateDisposition::Shown => FollowUpDisposition::Shown,
        },
        confidence: match cand.confidence {
            CandidateConfidence::High => FollowUpConfidence::High,
            CandidateConfidence::Medium => FollowUpConfidence::Medium,
            CandidateConfidence::Low => FollowUpConfidence::Low,
        },
        status: FollowUpStatus::Open,
        session_id,
        causes: cand
            .causes
            .iter()
            .map(|cause| FollowUpCause {
                source_path: cause.source_path.clone(),
                source_hash: cause.source_hash.clone(),
                symbol: cause.symbol.clone(),
                symbol_change: cause.symbol_change.clone(),
                reason: cause.reason.clone(),
            })
            .collect(),
        location: FollowUpLocation {
            line: cand.line,
            column: cand.column,
            excerpt: cand.excerpt.clone(),
        },
        target_hash_at_open: cand.target_hash_at_open.clone(),
        read_watermark_seq: cand.read_watermark_seq,
        affected_at_ms: cand.affected_at_ms,
        handed_to_step: None,
        handed_from_step: None,
        dismissal: None,
        resolved_target_hash: None,
    }
}

fn map_workspace_sync_to_workflow(
    session_id: &str,
    output: &FollowUpSyncOutput,
) -> Result<Value, ErrorData> {
    let candidates: Vec<Value> = output
        .candidates
        .iter()
        .map(|cand| {
            json!({
                "path": cand.path,
                "kind": cand.kind,
                "disposition": cand.disposition,
                "confidence": cand.confidence,
                "location": {
                    "line": cand.line,
                    "column": cand.column,
                    "excerpt": cand.excerpt,
                },
                "causes": cand.causes,
                "target_hash_at_open": cand.target_hash_at_open,
                "read_watermark_seq": cand.read_watermark_seq,
                "affected_at_ms": cand.affected_at_ms,
            })
        })
        .collect();
    let current_snapshot = serde_json::to_value(&output.current_snapshot).map_err(client::error)?;
    Ok(json!({
        "session_id": session_id,
        "cursor": {
            "snapshot": current_snapshot,
            "journal_seq": output.latest_journal_seq,
        },
        "latest_read_seq": output.latest_read_seq,
        "edited_files": output.edited_files,
        "read_cleared": output.read_cleared,
        "probed_current_hashes": output.probed_current_hashes,
        "candidates": candidates,
    }))
}

#[cfg(test)]
#[path = "follow_ups.tests.rs"]
mod tests;
