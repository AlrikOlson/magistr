//! Follow-up reconciliation and external read recording for Claude Code hooks.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use magistr_engine::native::ProjectLocation;
use magistr_workflow::run::domain::follow_up::StepFollowUp;
use magistr_workflow::run::domain::goal::GoalStatus;
use magistr_workflow::run::domain::step::StepStatus;
use magistr_workflow::run::{
    DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES, DEFAULT_EDIT_FOLLOW_UP_MAX_ITEMS,
    format_outside_changes_message,
};
use magistr_workspace::follow_up_sync::OutsideChangesOutput;
use rmcp::model::RequestMetaObject;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::unified_mcp::{
    NativeConnection, Owner, WorkflowFollowUpProbe, candidates_to_step_follow_ups, custom_request,
    probe_workflow_peer, report_session_follow_ups_peer, sync_once_peers,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExternalReadPayload {
    pub(crate) path: String,
    pub(crate) start_line: Option<usize>,
    pub(crate) end_line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnStepContext {
    pub(crate) preferred_session_id: Option<String>,
    pub(crate) active_owner: Option<String>,
}

/// How long `magistr guard turn` may run. The scaffolded hook gives the whole
/// command 15 seconds, after which Claude Code discards its output and reports
/// a hook timeout. An owner that is busy or stuck must cost a prompt less
/// than that.
pub(super) const TURN_TIME_LIMIT: Duration = Duration::from_secs(10);

/// How long `magistr guard read` may run. It runs after every built-in
/// `Read`, so it gives up sooner than the per-prompt hook.
pub(super) const READ_TIME_LIMIT: Duration = Duration::from_secs(3);

/// The time limit of one delivery hook. It covers the whole command, not one
/// request: the configuration upgrade, the work-record read and the owner
/// calls all count, including the parts that block a thread, so it is kept on
/// a thread of its own instead of the async runtime's timer.
pub(super) struct TimeLimit {
    settled: Arc<AtomicBool>,
}

impl TimeLimit {
    /// Start counting. If `limit` passes before [`Self::settle`], `on_expiry`
    /// runs once; a hook passes an action that ends the process, because the
    /// work it gives up on is still running. Without a thread to count on
    /// there is no limit and the hook runs as long as its work takes.
    pub(super) fn start(limit: Duration, on_expiry: impl FnOnce() + Send + 'static) -> Self {
        let settled = Arc::new(AtomicBool::new(false));
        let expiry = Arc::clone(&settled);
        let counting = std::thread::Builder::new()
            .name("magistr-guard-limit".into())
            .spawn(move || {
                std::thread::sleep(limit);
                if !expiry.swap(true, Ordering::AcqRel) {
                    on_expiry();
                }
            });
        if let Err(error) = counting {
            tracing::debug!(%error, "guard time limit could not start");
        }
        Self { settled }
    }

    /// Claim the outcome for the hook's own result. `false` means the limit
    /// passed first and its action is already running: print nothing.
    #[must_use]
    pub(super) fn settle(&self) -> bool {
        !self.settled.swap(true, Ordering::AcqRel)
    }
}

/// Handle `magistr guard read`: record a built-in Claude Code `Read` tool call
/// in the workspace read ledger without blocking or writing to stdout/stderr.
pub(super) async fn handle_read(dir: &Path, given_dir: &Path, hook: &Value) {
    let env_session = env_session_id();
    let _ = record_read(dir, given_dir, hook, env_session.as_deref()).await;
}

/// Record a built-in read if `dir` is an open Magistr project and the target
/// file lies inside it. Returns `true` when the workspace request succeeded.
pub(crate) async fn record_read(
    dir: &Path,
    given_dir: &Path,
    hook: &Value,
    env_session_id: Option<&str>,
) -> bool {
    if !is_attachable_magistr_project(dir) {
        return false;
    }
    let Some(payload) = extract_external_read(&[dir, given_dir], hook) else {
        return false;
    };
    let run = read_run_snapshot(dir);
    let session_ids = collect_read_session_ids(env_session_id, hook, run.as_ref());

    let ws = match NativeConnection::open_owner(dir.to_path_buf(), Owner::Workspace).await {
        Ok(ws) => ws,
        Err(error) => {
            tracing::debug!(%error, "guard read could not attach workspace");
            return false;
        }
    };
    let cancel = CancellationToken::new();
    let params = json!({
        "session_ids": session_ids,
        "path": payload.path,
        "start_line": payload.start_line,
        "end_line": payload.end_line,
    });
    let result = custom_request(
        ws.peer(),
        "magistr/recordExternalRead",
        Some(params),
        RequestMetaObject::default(),
        cancel,
    )
    .await;
    let _ = ws.close().await;
    match result {
        Ok(_) => true,
        Err(error) => {
            tracing::debug!(%error, "guard read recordExternalRead failed");
            false
        }
    }
}

/// Format the Claude Code `UserPromptSubmit` hook JSON payload for stdout.
pub(crate) fn format_turn_hook_output(msg: &str) -> Value {
    json!({
        "hookSpecificOutput": {
            "hookEventName": "UserPromptSubmit",
            "additionalContext": msg,
        }
    })
}

/// Handle `magistr guard turn`: observe workspace changes made outside Magistr
/// tools, reconcile any compatible active step, and print `UserPromptSubmit`
/// context JSON on stdout when changes were found and `limit` has not passed.
pub(super) async fn handle_turn(dir: &Path, limit: &TimeLimit) {
    let env_session = env_session_id();
    let message = observe_turn(dir, env_session.as_deref()).await;
    if limit.settle()
        && let Some(msg) = message
    {
        println!("{}", format_turn_hook_output(&msg));
    }
}

/// Observe outside changes on `dir`, reconcile with Workflow when an open
/// compatible active step exists, and return the plain-English context message.
pub(crate) async fn observe_turn(dir: &Path, env_session_id: Option<&str>) -> Option<String> {
    if !is_attachable_magistr_project(dir) {
        return None;
    }
    let ws = match NativeConnection::open_owner(dir.to_path_buf(), Owner::Workspace).await {
        Ok(ws) => ws,
        Err(error) => {
            tracing::debug!(%error, "guard turn could not attach workspace");
            return None;
        }
    };
    let cancel = CancellationToken::new();
    let meta = RequestMetaObject::default();
    let outside_output = match custom_request(
        ws.peer(),
        "magistr/observeOutsideChanges",
        None,
        meta.clone(),
        cancel.clone(),
    )
    .await
    {
        Ok(result) => match serde_json::from_value::<OutsideChangesOutput>(result.0) {
            Ok(parsed) => parsed,
            Err(error) => {
                tracing::debug!(%error, "guard turn could not parse observeOutsideChanges");
                let _ = ws.close().await;
                return None;
            }
        },
        Err(error) => {
            tracing::debug!(%error, "guard turn observeOutsideChanges failed");
            let _ = ws.close().await;
            return None;
        }
    };

    if outside_output.initialized_baseline || outside_output.outside_files.is_empty() {
        let _ = ws.close().await;
        return None;
    }

    let mut items: Vec<StepFollowUp> = candidates_to_step_follow_ups(
        &outside_output.candidates,
        &outside_output.outside_files,
        None,
    );

    if let Some(run) = read_run_snapshot(dir)
        && let Some(step_ctx) = turn_step_context(&run, env_session_id)
        && let Some(caused) = reconcile_turn_workflow(dir, &ws, &step_ctx, &cancel).await
        && !caused.is_empty()
    {
        items = caused;
    }

    let _ = ws.close().await;
    format_outside_changes_message(
        &outside_output.outside_files,
        &items,
        DEFAULT_EDIT_FOLLOW_UP_MAX_BYTES,
        DEFAULT_EDIT_FOLLOW_UP_MAX_ITEMS,
    )
}

async fn reconcile_turn_workflow(
    dir: &Path,
    ws: &NativeConnection,
    step_ctx: &TurnStepContext,
    cancel: &CancellationToken,
) -> Option<Vec<StepFollowUp>> {
    let wf = match NativeConnection::open_owner(dir.to_path_buf(), Owner::Workflow).await {
        Ok(wf) => wf,
        Err(error) => {
            tracing::debug!(%error, "guard turn could not attach workflow");
            return None;
        }
    };
    let caused = reconcile_turn_with_peer(wf.peer(), ws.peer(), step_ctx, cancel).await;
    let _ = wf.close().await;
    caused
}

async fn reconcile_turn_with_peer(
    wf_peer: &rmcp::Peer<rmcp::service::RoleClient>,
    ws_peer: &rmcp::Peer<rmcp::service::RoleClient>,
    step_ctx: &TurnStepContext,
    cancel: &CancellationToken,
) -> Option<Vec<StepFollowUp>> {
    let base_meta = RequestMetaObject::default();
    let (session_id, probe) =
        resolve_turn_session_and_probe(wf_peer, &base_meta, step_ctx, cancel).await?;
    if !probe.has_open_run || probe.active_step_id.is_none() {
        return None;
    }
    if step_ctx
        .active_owner
        .as_deref()
        .is_some_and(|owner| owner != session_id)
    {
        return None;
    }

    let wf_meta = session_meta(&session_id);
    let (_, summary) = match sync_once_peers(
        wf_peer,
        ws_peer,
        &wf_meta,
        &session_id,
        &probe,
        false,
        cancel.clone(),
    )
    .await
    {
        Ok(Some(synced)) => synced,
        Ok(None) => return None,
        Err(error) => {
            tracing::debug!(%error, "guard turn workflow sync failed");
            return None;
        }
    };

    if let Err(error) =
        report_session_follow_ups_peer(wf_peer, &wf_meta, &session_id, true, cancel.clone()).await
    {
        tracing::debug!(%error, "guard turn follow-up report acknowledgment failed");
    }
    Some(summary.caused_follow_ups)
}

async fn resolve_turn_session_and_probe(
    wf_peer: &rmcp::Peer<rmcp::service::RoleClient>,
    meta: &RequestMetaObject,
    step_ctx: &TurnStepContext,
    cancel: &CancellationToken,
) -> Option<(String, WorkflowFollowUpProbe)> {
    if let Some(sid) = step_ctx.preferred_session_id.as_deref() {
        let probe = probe_workflow_peer(wf_peer, meta, Some(sid), cancel.clone())
            .await
            .ok()??;
        return Some((sid.to_owned(), probe));
    }
    let initial = probe_workflow_peer(wf_peer, meta, None, cancel.clone())
        .await
        .ok()??;
    if !initial.has_open_run || initial.active_step_id.is_none() || initial.cursors.len() != 1 {
        return None;
    }
    let single = initial
        .cursors
        .keys()
        .next()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())?
        .to_owned();
    let probe = probe_workflow_peer(wf_peer, meta, Some(&single), cancel.clone())
        .await
        .ok()??;
    Some((single, probe))
}

fn session_meta(session_id: &str) -> RequestMetaObject {
    let mut meta = RequestMetaObject::new();
    meta.insert(
        "magistr/sessionId".to_owned(),
        Value::String(session_id.to_owned()),
    );
    meta
}

fn is_attachable_magistr_project(dir: &Path) -> bool {
    dir.join(".magistr").is_dir() && ProjectLocation::require_open(dir).is_ok()
}

fn env_session_id() -> Option<String> {
    std::env::var("MAGISTR_WORKSPACE_SESSION_ID")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn read_run_snapshot(dir: &Path) -> Option<magistr_engine::RunData> {
    let reader = crate::plan::open_native_reader(dir).ok().flatten()?;
    reader.run_snapshot().ok()
}

/// Extract normalized project-relative path and optional 1-based line range
/// from a Claude Code `PostToolUse:Read` hook payload.
pub(crate) fn extract_external_read(roots: &[&Path], hook: &Value) -> Option<ExternalReadPayload> {
    let tool_input = &hook["tool_input"];
    let raw_path = tool_input["file_path"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            hook["tool_response"]["file"]["filePath"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            tool_input["notebook_path"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })?;
    let rel_path = super::cmd_guard::relative_write_path(roots, raw_path)?;
    if rel_path.is_empty() {
        return None;
    }
    let (start_line, end_line) = extract_read_line_range(hook);
    Some(ExternalReadPayload {
        path: rel_path,
        start_line,
        end_line,
    })
}

fn positive_usize(value: &Value) -> Option<usize> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n >= 1)
}

fn extract_read_line_range(hook: &Value) -> (Option<usize>, Option<usize>) {
    let file_meta = &hook["tool_response"]["file"];
    if let Some(start) = positive_usize(&file_meta["startLine"]) {
        let end = positive_usize(&file_meta["numLines"])
            .map(|num_lines| start.saturating_add(num_lines).saturating_sub(1));
        return (Some(start), end);
    }
    let tool_input = &hook["tool_input"];
    let offset = positive_usize(&tool_input["offset"]);
    let limit = positive_usize(&tool_input["limit"]);
    match (offset, limit) {
        (Some(start), Some(count)) => (
            Some(start),
            Some(start.saturating_add(count).saturating_sub(1)),
        ),
        (Some(start), None) => (Some(start), None),
        (None, Some(count)) => (Some(1), Some(count)),
        (None, None) => (None, None),
    }
}

/// Collect workspace session IDs that should receive the external read:
/// `MAGISTR_WORKSPACE_SESSION_ID`, `hook["session_id"]`, and the active/open
/// `"mcp-"` step owner when unambiguous; falls back to `["claude-hook"]`.
pub(crate) fn collect_read_session_ids(
    env_session_id: Option<&str>,
    hook: &Value,
    run: Option<&magistr_engine::RunData>,
) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let mut push_unique = |candidate: Option<&str>| {
        if let Some(trimmed) = candidate.map(str::trim).filter(|s| !s.is_empty())
            && !ids.iter().any(|existing| existing == trimmed)
        {
            ids.push(trimmed.to_owned());
        }
    };
    push_unique(env_session_id);
    push_unique(hook["session_id"].as_str());
    if let Some(mcp_session) = run.and_then(unique_open_mcp_session_id) {
        push_unique(Some(mcp_session));
    }
    if ids.is_empty() {
        ids.push("claude-hook".to_owned());
    }
    ids
}

fn unique_open_mcp_session_id(run: &magistr_engine::RunData) -> Option<&str> {
    let has_open_goal = run
        .goal()
        .is_some_and(|goal| matches!(goal.status, GoalStatus::Open | GoalStatus::Active));
    if !has_open_goal {
        return None;
    }
    let open_mcp: BTreeSet<&str> = run
        .steps()
        .iter()
        .filter(|step| {
            matches!(
                step.status,
                StepStatus::Planned | StepStatus::Active | StepStatus::Waiting
            )
        })
        .filter_map(|step| step.owner_session_id.as_deref().map(str::trim))
        .filter(|sid| sid.starts_with("mcp-"))
        .collect();
    if open_mcp.len() == 1 {
        return open_mcp.into_iter().next();
    }
    None
}

/// Determine whether the run has an open/active goal and a compatible active step
/// that can receive reconciled follow-ups during `magistr guard turn`.
pub(crate) fn turn_step_context(
    run: &magistr_engine::RunData,
    env_session_id: Option<&str>,
) -> Option<TurnStepContext> {
    let has_open_goal = run
        .goal()
        .is_some_and(|goal| matches!(goal.status, GoalStatus::Open | GoalStatus::Active));
    if !has_open_goal {
        return None;
    }
    let active = run
        .steps()
        .iter()
        .find(|step| step.status == StepStatus::Active)?;
    let active_owner = active
        .owner_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let env_sid = env_session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if let (Some(env_s), Some(owner)) = (&env_sid, &active_owner)
        && env_s != owner
    {
        return None;
    }
    Some(TurnStepContext {
        preferred_session_id: env_sid.or_else(|| active_owner.clone()),
        active_owner,
    })
}

#[cfg(test)]
#[path = "guard_delivery.tests.rs"]
mod tests;
