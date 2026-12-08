use magistr_workflow_contracts::Observed;

use crate::decision::domain::{NextAction, Note};
use crate::run::domain::{artifact::Artifact, follow_up::FollowUpStatus, step::Step};

use super::commands::run_error_from_completion_refusal;
use super::completion::{StepCompletionGuard, collect_step_open_follow_ups};
use super::{
    ApplyFollowUpSync, CompletionRefusal, DismissedFollowUps, FollowUpDeliveryReport,
    FollowUpOnStep, FollowUpProbeSnapshot, FollowUpSyncSummary, HandedOffFollowUps, RunError,
    RunUseCases, StepFollowUpsView,
};

impl RunUseCases {
    pub fn start_step_for_session(
        &self,
        step_id: &str,
        session_id: Option<&str>,
    ) -> Result<Observed<Step>, RunError> {
        self.lock()?.start_step_for_session(step_id, session_id)
    }

    pub fn complete_step_for_session(
        &self,
        step_id: &str,
        artifacts: Vec<Artifact>,
        session_id: Option<&str>,
    ) -> Result<Observed<Step>, RunError> {
        let verified = self
            .verify_step_for_complete_in_session(step_id, session_id)
            .map_err(run_error_from_completion_refusal)?;
        let mut engine = self.lock()?;
        let guard_ok = match verified {
            Some((_, guard)) => guard.matches(&engine, step_id)?,
            None => !StepCompletionGuard::step_has_required_checks(&engine, step_id)?,
        };
        if !guard_ok {
            return Err(RunError::refused(
                "stale_target",
                "The step changed while its required checks were verified; finish the step again.",
            ));
        }
        if let Some(step) = engine.steps.iter().find(|s| s.id == step_id) {
            let open = collect_step_open_follow_ups(step);
            if !open.is_empty() {
                let run_id = engine.snapshot().run_id;
                return Err(run_error_from_completion_refusal(
                    CompletionRefusal::OpenFollowUps {
                        target: step_id.to_owned(),
                        is_task: false,
                        run_id,
                        items: open,
                    },
                ));
            }
        }
        engine.complete_step(step_id, artifacts)
    }

    pub fn probe_follow_ups(
        &self,
        session_id: Option<&str>,
    ) -> Result<FollowUpProbeSnapshot, RunError> {
        Ok(self.lock()?.probe_follow_ups(session_id))
    }

    pub fn report_session_follow_ups(
        &self,
        session_id: Option<&str>,
        acknowledge: bool,
    ) -> Result<FollowUpDeliveryReport, RunError> {
        self.lock()?
            .report_session_follow_ups(session_id, acknowledge)
    }

    pub fn apply_follow_up_sync(
        &self,
        input: ApplyFollowUpSync,
    ) -> Result<Observed<FollowUpSyncSummary>, RunError> {
        self.apply_follow_up_sync_with_claim(input, None)
    }

    pub fn apply_follow_up_sync_with_claim(
        &self,
        input: ApplyFollowUpSync,
        claim_step_id: Option<&str>,
    ) -> Result<Observed<FollowUpSyncSummary>, RunError> {
        self.lock()?
            .apply_follow_up_sync_with_claim(input, claim_step_id)
    }

    pub fn sync_follow_ups_from_port(
        &self,
        session_id: Option<&str>,
    ) -> Result<Option<Observed<FollowUpSyncSummary>>, RunError> {
        let Some(port) = self.follow_ups.as_ref() else {
            return Ok(None);
        };
        let probe = self.probe_follow_ups(session_id)?;
        if !probe.has_open_run {
            return Ok(None);
        }
        let sync = port
            .sync_for_session(session_id, &probe)
            .map_err(|reason| RunError::refused("source_unavailable", reason))?;
        self.apply_follow_up_sync(sync).map(Some)
    }

    pub fn list_follow_ups(
        &self,
        step_id: Option<&str>,
    ) -> Result<Vec<StepFollowUpsView>, RunError> {
        let _ = self.sync_follow_ups_from_port(None)?;
        let engine = self.lock()?;
        if let Some(id) = step_id.map(str::trim).filter(|s| !s.is_empty()) {
            let step = engine.steps.iter().find(|s| s.id == id).ok_or_else(|| {
                RunError::refused("invalid_state", format!("step '{id}' not found"))
            })?;
            return Ok(vec![view_for_step(step)]);
        }
        Ok(engine.steps.iter().map(view_for_step).collect())
    }

    /// Dismiss the named follow-up items under one reason: one decision note
    /// records the reason for all of them, and one transaction dismisses them.
    /// Every path must resolve to an item before anything is recorded.
    pub fn dismiss_follow_ups(
        &self,
        step_id: Option<&str>,
        paths: &[String],
        reason: &str,
    ) -> Result<Observed<DismissedFollowUps>, RunError> {
        let trimmed_reason = reason.trim();
        if trimmed_reason.is_empty() {
            return Err(RunError::invalid_args("A dismissal reason is required."));
        }
        let paths = follow_up_paths(paths)?;
        let decision = self.decision.as_ref().ok_or_else(|| {
            RunError::refused(
                "decision_unavailable",
                "Cannot dismiss follow-ups because the decision log is not connected.",
            )
        })?;
        let targets = {
            let engine = self.lock()?;
            paths
                .iter()
                .map(|path| {
                    Ok((
                        resolve_dismiss_step(&engine.steps, step_id, path)?,
                        path.clone(),
                    ))
                })
                .collect::<Result<Vec<_>, RunError>>()?
        };
        let recorded = decision
            .record(dismiss_decision_note(&targets, trimmed_reason))
            .map_err(|error| RunError::refused("decision_failed", error.to_string()))?;
        let decision_note = u64::from(recorded.note.note);
        let observed = self
            .lock()?
            .dismiss_follow_ups(&targets, trimmed_reason, decision_note)?;
        Ok(observed.map(|follow_ups| DismissedFollowUps {
            decision_note,
            follow_ups,
        }))
    }

    /// Hand off the named follow-up items from one step to a pending step.
    pub fn handoff_follow_ups(
        &self,
        from_step_id: Option<&str>,
        paths: &[String],
        to_step_id: &str,
    ) -> Result<Observed<HandedOffFollowUps>, RunError> {
        let paths = follow_up_paths(paths)?;
        let trimmed_to = to_step_id.trim();
        if trimmed_to.is_empty() {
            return Err(RunError::invalid_args("A destination step id is required."));
        }
        self.lock()?
            .handoff_follow_ups(from_step_id, &paths, trimmed_to)
    }

    /// Reopen the named follow-up items.
    pub fn reopen_follow_ups(
        &self,
        step_id: Option<&str>,
        paths: &[String],
        reason: Option<&str>,
    ) -> Result<Observed<Vec<FollowUpOnStep>>, RunError> {
        let paths = follow_up_paths(paths)?;
        if self.follow_ups.is_some() {
            let _ = self.sync_follow_ups_from_port(None)?;
        }
        self.lock()?.reopen_follow_ups(step_id, &paths, reason)
    }
}

/// The trimmed paths a follow-up command names, each once, in the order given.
fn follow_up_paths(paths: &[String]) -> Result<Vec<String>, RunError> {
    let mut named: Vec<String> = Vec::with_capacity(paths.len());
    for path in paths {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err(RunError::invalid_args("A follow-up path cannot be empty."));
        }
        if !named.iter().any(|seen| seen == trimmed) {
            named.push(trimmed.to_owned());
        }
    }
    if named.is_empty() {
        return Err(RunError::invalid_args("Name at least one follow-up path."));
    }
    Ok(named)
}

fn view_for_step(step: &Step) -> StepFollowUpsView {
    StepFollowUpsView {
        step_id: step.id.clone(),
        step_title: step.title.clone(),
        step_status: step.status,
        owner_session_id: step.owner_session_id.clone(),
        follow_ups: step.follow_ups.clone(),
    }
}

fn resolve_dismiss_step(
    steps: &[Step],
    explicit: Option<&str>,
    path: &str,
) -> Result<String, RunError> {
    if let Some(id) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        let step = steps
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| RunError::refused("invalid_state", format!("step '{id}' not found")))?;
        let item = step
            .follow_ups
            .iter()
            .find(|f| f.path == path)
            .ok_or_else(|| {
                RunError::refused(
                    "invalid_state",
                    format!("Follow-up '{path}' was not found on step '{id}'."),
                )
            })?;
        if item.status == FollowUpStatus::HandedOff {
            let dest = item.handed_to_step.as_deref().unwrap_or("another step");
            return Err(RunError::refused(
                "invalid_state",
                format!(
                    "Follow-up '{path}' on step '{id}' was handed off to '{dest}'; dismiss it there instead."
                ),
            ));
        }
        return Ok(id.to_owned());
    }
    let open_matches: Vec<&str> = steps
        .iter()
        .filter(|s| {
            s.follow_ups
                .iter()
                .any(|f| f.path == path && f.status == FollowUpStatus::Open)
        })
        .map(|s| s.id.as_str())
        .collect();
    let candidates = if !open_matches.is_empty() {
        open_matches
    } else {
        steps
            .iter()
            .filter(|s| {
                s.follow_ups
                    .iter()
                    .any(|f| f.path == path && f.status != FollowUpStatus::HandedOff)
            })
            .map(|s| s.id.as_str())
            .collect()
    };
    match candidates.as_slice() {
        [only] => Ok((*only).to_owned()),
        [] => Err(RunError::refused(
            "invalid_state",
            format!("Follow-up '{path}' was not found in the current run."),
        )),
        many => Err(RunError::invalid_args(format!(
            "Follow-up '{path}' appears on multiple steps ({}); specify which step to dismiss.",
            many.join(", ")
        ))),
    }
}

/// One note for every item dismissed under one reason. `targets` holds
/// `(step id, path)` pairs and is never empty.
fn dismiss_decision_note(targets: &[(String, String)], reason: &str) -> Note {
    let step_id = targets.first().map_or("", |(step_id, _)| step_id.as_str());
    let items = targets
        .iter()
        .map(|(step, path)| format!("`{path}` on step `{step}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let what = if targets.len() == 1 {
        "follow-up"
    } else {
        "follow-ups"
    };
    Note {
        note: 0,
        estimated_total: 1,
        purpose: "decision".to_owned(),
        context: format!("The {what} {items}."),
        thought: format!("Therefore the {what} can be dismissed."),
        outcome: format!("Dismissed the {what} {items}."),
        next_action: NextAction::Text(format!("Continue step `{step_id}`.")),
        rationale: format!("To record why the {what} need no change: {reason}"),
        confidence: None,
        uncertainty_notes: None,
        revises_note: None,
        revision_reason: None,
        revised_by: None,
        is_final_note: None,
        thread_from: None,
        thread_id: None,
        thread_name: None,
        tools_used: None,
        dependencies: None,
        timestamp: None,
        duration_ms: None,
        log_id: None,
        pinned: None,
        cwd: None,
        run_ref: Some(format!("step:{step_id}")),
        record_id: None,
    }
}
