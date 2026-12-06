use std::collections::{BTreeMap, BTreeSet};

use chrono::Utc;
use magistr_workflow_contracts::Observed;

use super::RunEngine;
use crate::run::application::{
    ApplyFollowUpSync, FollowUpDeliveryReport, FollowUpProbeSnapshot, FollowUpSyncSummary,
    HandoffFollowUpResult, IncomingFollowUp, OpenFollowUpProbe, RunError,
};
use crate::run::domain::{
    follow_up::{
        FollowUpCause, FollowUpConfidence, FollowUpDismissal, FollowUpDisposition, FollowUpStatus,
        StepFollowUp,
    },
    goal::GoalStatus,
    step::{Step, StepStatus},
};
use crate::run::follow_up_cursor::FollowUpCursor;
use crate::run::persistence::PersistedState;

impl RunEngine {
    #[must_use]
    pub fn probe_follow_ups(&self, session_id: Option<&str>) -> FollowUpProbeSnapshot {
        let caller = normalize_session(session_id);
        let has_open_run = self
            .goal
            .as_ref()
            .is_some_and(|g| matches!(g.status, GoalStatus::Open | GoalStatus::Active));
        let mut open_probes = Vec::new();
        for step in &self.steps {
            for item in &step.follow_ups {
                if item.status == FollowUpStatus::Open
                    && is_item_session_compatible(item.session_id.as_deref(), caller)
                {
                    open_probes.push(OpenFollowUpProbe {
                        step_id: step.id.clone(),
                        path: item.path.clone(),
                        session_id: item.session_id.clone(),
                        target_hash_at_open: item.target_hash_at_open.clone(),
                        read_watermark_seq: item.read_watermark_seq,
                    });
                }
            }
        }
        let open_count = if has_open_run {
            count_open_compatible(&self.steps, caller)
        } else {
            0
        };
        let open_blocking_count = if has_open_run {
            count_open_blocking(&self.steps, caller)
        } else {
            0
        };
        let last_reported_open_count = caller
            .and_then(|sid| self.reported_open_follow_ups.get(sid).copied())
            .unwrap_or(0);
        FollowUpProbeSnapshot {
            cursors: self.follow_up_cursors.clone(),
            open_probes,
            has_open_run,
            active_step_id: self
                .steps
                .iter()
                .find(|step| step.status == StepStatus::Active)
                .map(|step| step.id.clone()),
            open_count,
            open_blocking_count,
            last_reported_open_count,
        }
    }

    pub fn report_session_follow_ups(
        &mut self,
        session_id: Option<&str>,
        acknowledge: bool,
    ) -> Result<FollowUpDeliveryReport, RunError> {
        let caller = normalize_session(session_id).map(str::to_owned);
        let has_open_run = self
            .goal
            .as_ref()
            .is_some_and(|g| matches!(g.status, GoalStatus::Open | GoalStatus::Active));
        let open_count = if has_open_run {
            count_open_compatible(&self.steps, caller.as_deref())
        } else {
            0
        };
        let open_blocking_count = if has_open_run {
            count_open_blocking(&self.steps, caller.as_deref())
        } else {
            0
        };
        let previous_open_count = caller
            .as_deref()
            .and_then(|sid| self.reported_open_follow_ups.get(sid).copied())
            .unwrap_or(0);
        let changed = previous_open_count != open_count;
        let count_line = changed.then(|| {
            crate::run::follow_up_delivery::format_open_follow_up_count_line(
                open_count,
                open_blocking_count,
            )
        });
        if acknowledge
            && let Some(sid) = caller
            && changed
        {
            self.mutate(&[], |state| {
                state.reported_open_follow_ups.insert(sid, open_count);
                Ok(())
            })?;
        }
        Ok(FollowUpDeliveryReport {
            previous_open_count,
            open_count,
            open_blocking_count,
            changed,
            count_line,
        })
    }

    pub fn apply_follow_up_sync(
        &mut self,
        input: ApplyFollowUpSync,
    ) -> Result<Observed<FollowUpSyncSummary>, RunError> {
        self.apply_follow_up_sync_with_claim(input, None)
    }

    pub fn apply_follow_up_sync_with_claim(
        &mut self,
        input: ApplyFollowUpSync,
        claim_step_id: Option<&str>,
    ) -> Result<Observed<FollowUpSyncSummary>, RunError> {
        if !self
            .goal
            .as_ref()
            .is_some_and(|g| matches!(g.status, GoalStatus::Open | GoalStatus::Active))
        {
            return Ok(Observed {
                value: FollowUpSyncSummary::default(),
                source: self.observation.current()?.source,
            });
        }
        self.mutate(&[], |state| {
            Ok(state.apply_follow_up_sync_with_claim(input, claim_step_id))
        })
    }

    pub fn dismiss_follow_up(
        &mut self,
        step_id: &str,
        path: &str,
        reason: &str,
        decision_note: u64,
    ) -> Result<Observed<StepFollowUp>, RunError> {
        self.mutate(&[step_id], |state| {
            state
                .dismiss_follow_up(step_id, path, reason, decision_note)
                .map_err(Into::into)
        })
    }

    pub fn handoff_follow_up(
        &mut self,
        from_step_id: Option<&str>,
        path: &str,
        to_step_id: &str,
    ) -> Result<Observed<HandoffFollowUpResult>, RunError> {
        let from_id = match from_step_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => id.to_owned(),
            None => self
                .steps
                .iter()
                .find(|s| s.status == StepStatus::Active)
                .map(|s| s.id.clone())
                .ok_or_else(|| {
                    RunError::invalid_args(
                        "Provide the source step id or start a step before handing off a follow-up.",
                    )
                })?,
        };
        if from_id == to_step_id {
            return Err(RunError::invalid_args(format!(
                "Cannot hand off a follow-up to the same step '{to_step_id}'."
            )));
        }
        if !self.steps.iter().any(|s| s.id == to_step_id) {
            return Err(RunError::refused(
                "invalid_state",
                format!(
                    "Cannot hand off follow-up: step '{to_step_id}' does not exist in this run."
                ),
            ));
        }
        self.mutate(&[&from_id, to_step_id], |state| {
            state
                .handoff_follow_up(&from_id, path, to_step_id)
                .map_err(Into::into)
        })
    }

    pub fn reopen_follow_up(
        &mut self,
        step_id: Option<&str>,
        path: &str,
        reason: Option<&str>,
        read_watermark_seq: Option<u64>,
        target_hash: Option<String>,
    ) -> Result<Observed<StepFollowUp>, RunError> {
        self.reopen_follow_up_with_step(step_id, path, reason, read_watermark_seq, target_hash)
            .map(|observed| observed.map(|(_, item)| item))
    }

    pub fn reopen_follow_up_with_step(
        &mut self,
        step_id: Option<&str>,
        path: &str,
        reason: Option<&str>,
        read_watermark_seq: Option<u64>,
        target_hash: Option<String>,
    ) -> Result<Observed<(String, StepFollowUp)>, RunError> {
        let resolved_step_id = resolve_reopen_step(&self.steps, step_id, path)?;
        self.mutate(&[&resolved_step_id], |state| {
            let item = state.reopen_follow_up(
                &resolved_step_id,
                path,
                reason,
                read_watermark_seq,
                target_hash,
            )?;
            Ok((resolved_step_id.clone(), item))
        })
    }
}

impl PersistedState {
    pub(super) fn ensure_removable_follow_ups(
        &self,
        step_id: &str,
        idx: usize,
    ) -> Result<(), String> {
        let open_own: Vec<&str> = self.steps[idx]
            .follow_ups
            .iter()
            .filter(|f| {
                f.disposition == FollowUpDisposition::Blocking && f.status == FollowUpStatus::Open
            })
            .map(|f| f.path.as_str())
            .collect();
        if !open_own.is_empty() {
            return Err(format!(
                "Cannot remove step '{step_id}' while it still has open follow-up item(s): {}. Look at, dismiss, or hand them off first.",
                open_own.join(", ")
            ));
        }
        let handed_here: Vec<&str> = self
            .steps
            .iter()
            .filter(|s| s.id != step_id)
            .flat_map(|s| s.follow_ups.iter())
            .filter(|f| {
                f.disposition == FollowUpDisposition::Blocking
                    && f.status == FollowUpStatus::HandedOff
                    && f.handed_to_step.as_deref() == Some(step_id)
            })
            .map(|f| f.path.as_str())
            .collect();
        if !handed_here.is_empty() {
            return Err(format!(
                "Cannot remove step '{step_id}' because another step handed follow-up item(s) ({}) off to it. Handle or move them first.",
                handed_here.join(", ")
            ));
        }
        Ok(())
    }

    pub(super) fn apply_follow_up_sync_with_claim(
        &mut self,
        input: ApplyFollowUpSync,
        claim_step_id: Option<&str>,
    ) -> FollowUpSyncSummary {
        let mut summary = FollowUpSyncSummary::default();
        if !self
            .goal
            .as_ref()
            .is_some_and(|g| matches!(g.status, GoalStatus::Open | GoalStatus::Active))
        {
            return summary;
        }
        let caller = normalize_session(input.session_id.as_deref()).map(str::to_owned);
        if let (Some(step_id), Some(sid)) = (
            claim_step_id.map(str::trim).filter(|s| !s.is_empty()),
            caller.as_deref(),
        ) && let Some(step) = self.steps.iter_mut().find(|s| s.id == step_id)
            && step.owner_session_id.is_none()
        {
            step.owner_session_id = Some(sid.to_owned());
        }
        if let Some(cursor) = input.cursor {
            self.follow_up_cursors
                .insert(caller.clone().unwrap_or_default(), cursor);
        }
        self.latest_read_seq = self.latest_read_seq.max(input.latest_read_seq);
        let edited_set: BTreeSet<&str> = input.edited_files.iter().map(String::as_str).collect();
        let read_map: BTreeMap<&str, &str> = input
            .read_cleared
            .iter()
            .map(|entry| (entry.path.as_str(), entry.resolved_hash.as_str()))
            .collect();

        clear_open_items(
            &mut self.steps,
            caller.as_deref(),
            &edited_set,
            &read_map,
            &input.probed_current_hashes,
            &mut summary,
        );

        let mut caused: Vec<StepFollowUp> = Vec::new();
        for cand in input.candidates {
            if let Some(item) = apply_candidate(
                &mut self.steps,
                caller.as_deref(),
                cand,
                &edited_set,
                &input.probed_current_hashes,
                &mut summary,
            ) && item.status == FollowUpStatus::Open
            {
                if let Some(slot) = caused.iter_mut().find(|entry| entry.path == item.path) {
                    *slot = item;
                } else {
                    caused.push(item);
                }
            }
        }
        caused.sort_by_key(|item| match item.disposition {
            FollowUpDisposition::Blocking => 0u8,
            FollowUpDisposition::Shown => 1u8,
        });
        summary.caused_follow_ups = caused;
        summary.open_count = count_open_compatible(&self.steps, caller.as_deref());
        summary.open_blocking_count = count_open_blocking(&self.steps, caller.as_deref());
        summary
    }

    pub(super) fn dismiss_follow_up(
        &mut self,
        step_id: &str,
        path: &str,
        reason: &str,
        decision_note: u64,
    ) -> Result<StepFollowUp, String> {
        let trimmed = reason.trim();
        if trimmed.is_empty() {
            return Err("A dismissal reason is required.".into());
        }
        let idx = self.step_index(step_id)?;
        let item = self.steps[idx]
            .follow_ups
            .iter_mut()
            .find(|f| f.path == path)
            .ok_or_else(|| format!("Follow-up '{path}' was not found on step '{step_id}'."))?;
        if item.status == FollowUpStatus::HandedOff {
            let dest = item.handed_to_step.as_deref().unwrap_or("another step");
            return Err(format!(
                "Follow-up '{path}' on step '{step_id}' was handed off to '{dest}'; dismiss it there instead."
            ));
        }
        item.status = FollowUpStatus::Dismissed;
        item.handed_to_step = None;
        item.dismissal = Some(FollowUpDismissal {
            reason: trimmed.to_owned(),
            decision_note,
            dismissed_at: Utc::now().to_rfc3339(),
            reopened_at: None,
            reopened_reason: None,
        });
        Ok(item.clone())
    }

    pub(super) fn handoff_follow_up(
        &mut self,
        from_step_id: &str,
        path: &str,
        to_step_id: &str,
    ) -> Result<HandoffFollowUpResult, String> {
        if from_step_id == to_step_id {
            return Err(format!(
                "Cannot hand off a follow-up to the same step '{to_step_id}'."
            ));
        }
        let from_idx = self.step_index(from_step_id)?;
        let to_idx = self.step_index(to_step_id)?;
        let to_status = self.steps[to_idx].status;
        if !matches!(to_status, StepStatus::Planned | StepStatus::Waiting) {
            return Err(format!(
                "Cannot hand off follow-up '{path}' to step '{to_step_id}' because it is {}; hand off to a planned or waiting step instead.",
                step_status_label(to_status)
            ));
        }
        let to_owner = self.steps[to_idx].owner_session_id.clone();
        let source_item = {
            let item = self.steps[from_idx]
                .follow_ups
                .iter_mut()
                .find(|f| f.path == path)
                .ok_or_else(|| {
                    format!("Follow-up '{path}' was not found on step '{from_step_id}'.")
                })?;
            if item.status == FollowUpStatus::HandedOff {
                return Err(format!(
                    "Follow-up '{path}' on step '{from_step_id}' was already handed off."
                ));
            }
            item.status = FollowUpStatus::HandedOff;
            item.handed_to_step = Some(to_step_id.to_owned());
            item.clone()
        };

        let handed = upsert_handed_off_item(
            &mut self.steps[to_idx].follow_ups,
            &source_item,
            from_step_id,
            to_owner,
        );
        Ok(HandoffFollowUpResult {
            from_step_id: from_step_id.to_owned(),
            to_step_id: to_step_id.to_owned(),
            follow_up: handed,
        })
    }

    pub(super) fn reopen_follow_up(
        &mut self,
        step_id: &str,
        path: &str,
        reason: Option<&str>,
        read_watermark_seq: Option<u64>,
        target_hash: Option<String>,
    ) -> Result<StepFollowUp, String> {
        let resolved_cursor_hash = if target_hash.is_none() {
            resolve_cursor_manifest_digest(&self.follow_up_cursors, path)
        } else {
            None
        };
        let idx = self.step_index(step_id)?;
        let mut previous_dest: Option<String> = None;
        let updated = {
            let item = self.steps[idx]
                .follow_ups
                .iter_mut()
                .find(|f| f.path == path)
                .ok_or_else(|| format!("Follow-up '{path}' was not found on step '{step_id}'."))?;
            if item.status == FollowUpStatus::HandedOff {
                previous_dest = item.handed_to_step.take();
            }
            let previous_resolved_hash = item.resolved_target_hash.take();
            item.status = FollowUpStatus::Open;
            item.session_id = None;
            item.read_watermark_seq = match read_watermark_seq {
                Some(seq) => seq,
                None => item.read_watermark_seq.max(self.latest_read_seq),
            };
            item.target_hash_at_open = match target_hash {
                Some(hash) => Some(hash),
                None => resolved_cursor_hash
                    .or(previous_resolved_hash)
                    .or_else(|| item.target_hash_at_open.clone()),
            };
            if let Some(dismissal) = item.dismissal.as_mut() {
                dismissal.reopened_at = Some(Utc::now().to_rfc3339());
                dismissal.reopened_reason = reason
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
            item.clone()
        };
        if let Some(dest_id) = previous_dest
            && let Ok(dest_idx) = self.step_index(&dest_id)
        {
            self.steps[dest_idx].follow_ups.retain(|f| {
                !(f.path == path
                    && f.status == FollowUpStatus::Open
                    && f.handed_from_step.as_deref() == Some(step_id))
            });
        }
        Ok(updated)
    }
}

fn resolve_reopen_step(
    steps: &[Step],
    explicit_step: Option<&str>,
    path: &str,
) -> Result<String, RunError> {
    if let Some(id) = explicit_step.map(str::trim).filter(|s| !s.is_empty()) {
        let step = steps
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| RunError::refused("invalid_state", format!("step '{id}' not found")))?;
        if !step.follow_ups.iter().any(|f| f.path == path) {
            return Err(RunError::refused(
                "invalid_state",
                format!("Follow-up '{path}' was not found on step '{id}'."),
            ));
        }
        return Ok(id.to_owned());
    }
    let dismissed: Vec<&str> = steps
        .iter()
        .filter(|s| {
            s.follow_ups
                .iter()
                .any(|f| f.path == path && f.status == FollowUpStatus::Dismissed)
        })
        .map(|s| s.id.as_str())
        .collect();
    let candidates = if !dismissed.is_empty() {
        dismissed
    } else {
        steps
            .iter()
            .filter(|s| s.follow_ups.iter().any(|f| f.path == path))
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
            "Follow-up '{path}' appears on multiple steps ({}); specify which step to reopen.",
            many.join(", ")
        ))),
    }
}

fn normalize_session(session: Option<&str>) -> Option<&str> {
    session.map(str::trim).filter(|s| !s.is_empty())
}

fn is_item_session_compatible(item_session: Option<&str>, caller_session: Option<&str>) -> bool {
    match (item_session, caller_session) {
        (Some(item), Some(caller)) => item == caller,
        _ => true,
    }
}

fn clear_open_items(
    steps: &mut [Step],
    caller: Option<&str>,
    edited_set: &BTreeSet<&str>,
    read_map: &BTreeMap<&str, &str>,
    probed_hashes: &BTreeMap<String, Option<String>>,
    summary: &mut FollowUpSyncSummary,
) {
    for step in steps {
        for item in &mut step.follow_ups {
            if item.status != FollowUpStatus::Open {
                continue;
            }
            let compatible = is_item_session_compatible(item.session_id.as_deref(), caller);
            let probed = probed_hashes.get(&item.path);
            let hash_changed = match (item.target_hash_at_open.as_deref(), probed) {
                (Some(open_h), Some(cur_opt)) => cur_opt.as_deref() != Some(open_h),
                _ => false,
            };
            if (compatible && edited_set.contains(item.path.as_str())) || hash_changed {
                item.status = FollowUpStatus::Changed;
                if let Some(cur_opt) = probed {
                    item.resolved_target_hash = cur_opt.clone();
                }
                push_unique(&mut summary.cleared_changed, &item.path);
                continue;
            }
            if compatible && let Some(&resolved_hash) = read_map.get(item.path.as_str()) {
                item.status = FollowUpStatus::LookedAt;
                item.resolved_target_hash = Some(resolved_hash.to_owned());
                push_unique(&mut summary.cleared_looked_at, &item.path);
            }
        }
    }
}

fn apply_candidate(
    steps: &mut [Step],
    caller: Option<&str>,
    cand: IncomingFollowUp,
    edited_set: &BTreeSet<&str>,
    probed_hashes: &BTreeMap<String, Option<String>>,
    summary: &mut FollowUpSyncSummary,
) -> Option<StepFollowUp> {
    let same_edit_wave = edited_set.contains(cand.path.as_str());
    let probed_hash = probed_hashes.get(&cand.path).cloned().flatten();

    if let Some((step_idx, item_idx)) = find_existing_candidate_entry(steps, &cand.path, caller) {
        let step_is_done = steps[step_idx].status == StepStatus::Done;
        let existing_status = steps[step_idx].follow_ups[item_idx].status;
        if step_is_done
            && matches!(
                existing_status,
                FollowUpStatus::LookedAt | FollowUpStatus::Changed | FollowUpStatus::Dismissed
            )
            && !same_edit_wave
            && causes_drifted(&steps[step_idx].follow_ups[item_idx].causes, &cand.causes)
            && let Some(active_idx) = active_compatible_step_index(steps, caller)
        {
            if steps[active_idx].owner_session_id.is_none()
                && let Some(sid) = caller
            {
                steps[active_idx].owner_session_id = Some(sid.to_owned());
            }
            return upsert_on_step(
                &mut steps[active_idx],
                cand,
                caller,
                false,
                None,
                &mut summary.reopened,
            );
        }
        return update_existing_entry(
            &mut steps[step_idx].follow_ups[item_idx],
            cand,
            same_edit_wave,
            probed_hash,
            summary,
        );
    }

    let target_idx = resolve_attach_step_index(steps, caller, summary)?;
    if steps[target_idx].owner_session_id.is_none()
        && let Some(sid) = caller
    {
        steps[target_idx].owner_session_id = Some(sid.to_owned());
    }
    let out = if same_edit_wave {
        &mut summary.cleared_changed
    } else {
        &mut summary.opened
    };
    upsert_on_step(
        &mut steps[target_idx],
        cand,
        caller,
        same_edit_wave,
        probed_hash,
        out,
    )
}

fn find_existing_candidate_entry(
    steps: &[Step],
    path: &str,
    caller: Option<&str>,
) -> Option<(usize, usize)> {
    let find_in = |done_only: bool| -> Option<(usize, usize)> {
        for (s_idx, step) in steps.iter().enumerate() {
            let is_done = step.status == StepStatus::Done;
            if is_done != done_only {
                continue;
            }
            for (i_idx, item) in step.follow_ups.iter().enumerate() {
                if item.path != path {
                    continue;
                }
                if !is_item_session_compatible(item.session_id.as_deref(), caller) {
                    continue;
                }
                if item.status == FollowUpStatus::HandedOff && handoff_has_live_dest(steps, item) {
                    continue;
                }
                return Some((s_idx, i_idx));
            }
        }
        None
    };
    find_in(false).or_else(|| find_in(true))
}

fn handoff_has_live_dest(steps: &[Step], item: &StepFollowUp) -> bool {
    let Some(dest_id) = item.handed_to_step.as_deref() else {
        return false;
    };
    steps.iter().any(|s| {
        s.id == dest_id
            && s.status != StepStatus::Skipped
            && s.follow_ups.iter().any(|f| f.path == item.path)
    })
}

fn active_compatible_step_index(steps: &[Step], caller: Option<&str>) -> Option<usize> {
    steps.iter().position(|step| {
        step.status == StepStatus::Active
            && is_item_session_compatible(step.owner_session_id.as_deref(), caller)
    })
}

fn resolve_attach_step_index(
    steps: &[Step],
    caller: Option<&str>,
    summary: &mut FollowUpSyncSummary,
) -> Option<usize> {
    if let Some(active_idx) = steps.iter().position(|s| s.status == StepStatus::Active) {
        if !is_item_session_compatible(steps[active_idx].owner_session_id.as_deref(), caller) {
            summary.skipped_foreign_session = true;
            return None;
        }
        return Some(active_idx);
    }
    let sid = caller?;
    steps.iter().position(|s| {
        matches!(s.status, StepStatus::Planned | StepStatus::Waiting)
            && s.owner_session_id.as_deref() == Some(sid)
    })
}

fn update_existing_entry(
    item: &mut StepFollowUp,
    cand: IncomingFollowUp,
    same_edit_wave: bool,
    probed_hash: Option<String>,
    summary: &mut FollowUpSyncSummary,
) -> Option<StepFollowUp> {
    if item.status == FollowUpStatus::Open {
        apply_incoming_metadata(item, cand);
        if same_edit_wave {
            item.status = FollowUpStatus::Changed;
            if let Some(h) = probed_hash {
                item.resolved_target_hash = Some(h);
            }
            push_unique(&mut summary.cleared_changed, &item.path);
            return None;
        }
        return Some(item.clone());
    }
    if same_edit_wave {
        apply_incoming_metadata(item, cand);
        item.status = FollowUpStatus::Changed;
        if let Some(h) = probed_hash {
            item.resolved_target_hash = Some(h);
        }
        push_unique(&mut summary.cleared_changed, &item.path);
        return None;
    }
    if causes_drifted(&item.causes, &cand.causes) {
        apply_incoming_metadata(item, cand);
        item.status = FollowUpStatus::Open;
        item.resolved_target_hash = None;
        item.handed_to_step = None;
        if let Some(dismissal) = item.dismissal.as_mut() {
            dismissal.reopened_at = Some(Utc::now().to_rfc3339());
            dismissal.reopened_reason = Some("A later change modified the source again.".into());
        }
        push_unique(&mut summary.reopened, &item.path);
        return Some(item.clone());
    }
    None
}

fn upsert_on_step(
    step: &mut Step,
    cand: IncomingFollowUp,
    caller: Option<&str>,
    same_edit_wave: bool,
    probed_hash: Option<String>,
    recorded: &mut Vec<String>,
) -> Option<StepFollowUp> {
    if let Some(existing) = step.follow_ups.iter_mut().find(|f| f.path == cand.path) {
        apply_incoming_metadata(existing, cand);
        existing.status = if same_edit_wave {
            if let Some(h) = probed_hash {
                existing.resolved_target_hash = Some(h);
            }
            FollowUpStatus::Changed
        } else {
            existing.resolved_target_hash = None;
            existing.handed_to_step = None;
            FollowUpStatus::Open
        };
        push_unique(recorded, &existing.path);
        return (!same_edit_wave).then(|| existing.clone());
    }
    let path = cand.path.clone();
    let status = if same_edit_wave {
        FollowUpStatus::Changed
    } else {
        FollowUpStatus::Open
    };
    let created = StepFollowUp {
        path: cand.path,
        kind: cand.kind,
        disposition: cand.disposition,
        confidence: cand.confidence,
        status,
        session_id: caller.map(str::to_owned),
        causes: cand.causes,
        location: cand.location,
        target_hash_at_open: cand.target_hash_at_open,
        read_watermark_seq: cand.read_watermark_seq,
        affected_at_ms: cand.affected_at_ms,
        handed_to_step: None,
        handed_from_step: None,
        dismissal: None,
        resolved_target_hash: if same_edit_wave { probed_hash } else { None },
    };
    let result = (!same_edit_wave).then(|| created.clone());
    step.follow_ups.push(created);
    push_unique(recorded, &path);
    result
}

fn upsert_handed_off_item(
    target_list: &mut Vec<StepFollowUp>,
    source: &StepFollowUp,
    from_step_id: &str,
    to_owner: Option<String>,
) -> StepFollowUp {
    let session_id = to_owner;
    if let Some(existing) = target_list.iter_mut().find(|f| f.path == source.path) {
        merge_causes(&mut existing.causes, &source.causes);
        if source.disposition == FollowUpDisposition::Blocking {
            existing.disposition = FollowUpDisposition::Blocking;
        }
        existing.confidence = higher_confidence(existing.confidence, source.confidence);
        existing.status = FollowUpStatus::Open;
        existing.handed_from_step = Some(from_step_id.to_owned());
        existing.handed_to_step = None;
        existing.dismissal = None;
        existing.resolved_target_hash = None;
        existing.session_id = session_id;
        existing.read_watermark_seq = existing.read_watermark_seq.max(source.read_watermark_seq);
        existing.affected_at_ms = existing.affected_at_ms.max(source.affected_at_ms);
        if existing.target_hash_at_open.is_none() {
            existing.target_hash_at_open = source.target_hash_at_open.clone();
        }
        return existing.clone();
    }
    let handed = StepFollowUp {
        path: source.path.clone(),
        kind: source.kind,
        disposition: source.disposition,
        confidence: source.confidence,
        status: FollowUpStatus::Open,
        session_id,
        causes: source.causes.clone(),
        location: source.location.clone(),
        target_hash_at_open: source.target_hash_at_open.clone(),
        read_watermark_seq: source.read_watermark_seq,
        affected_at_ms: source.affected_at_ms,
        handed_to_step: None,
        handed_from_step: Some(from_step_id.to_owned()),
        dismissal: None,
        resolved_target_hash: None,
    };
    target_list.push(handed.clone());
    handed
}

fn apply_incoming_metadata(item: &mut StepFollowUp, cand: IncomingFollowUp) {
    merge_causes(&mut item.causes, &cand.causes);
    if cand.disposition == FollowUpDisposition::Blocking {
        item.disposition = FollowUpDisposition::Blocking;
    }
    item.confidence = higher_confidence(item.confidence, cand.confidence);
    if cand.location.line.is_some() || cand.location.excerpt.is_some() {
        item.location = cand.location;
    }
    if cand.target_hash_at_open.is_some() {
        item.target_hash_at_open = cand.target_hash_at_open;
    }
    item.read_watermark_seq = item.read_watermark_seq.max(cand.read_watermark_seq);
    item.affected_at_ms = item.affected_at_ms.max(cand.affected_at_ms);
}

fn causes_drifted(existing: &[FollowUpCause], incoming: &[FollowUpCause]) -> bool {
    incoming.iter().any(|inc| match inc.source_hash.as_deref() {
        Some(hash) => !existing.iter().any(|cur| {
            cur.source_path == inc.source_path && cur.source_hash.as_deref() == Some(hash)
        }),
        None => !existing.iter().any(|cur| {
            cur.source_path == inc.source_path
                && cur.symbol == inc.symbol
                && cur.symbol_change == inc.symbol_change
        }),
    })
}

fn merge_causes(existing: &mut Vec<FollowUpCause>, incoming: &[FollowUpCause]) {
    for inc in incoming {
        if let Some(slot) = existing
            .iter_mut()
            .find(|cur| cur.source_path == inc.source_path && cur.symbol == inc.symbol)
        {
            *slot = inc.clone();
        } else {
            existing.push(inc.clone());
        }
    }
}

fn higher_confidence(a: FollowUpConfidence, b: FollowUpConfidence) -> FollowUpConfidence {
    let rank = |c: FollowUpConfidence| match c {
        FollowUpConfidence::High => 3,
        FollowUpConfidence::Medium => 2,
        FollowUpConfidence::Low => 1,
    };
    if rank(b) > rank(a) { b } else { a }
}

fn count_open_compatible(steps: &[Step], caller: Option<&str>) -> usize {
    steps
        .iter()
        .flat_map(|step| step.follow_ups.iter().map(move |item| (step, item)))
        .filter(|(step, item)| {
            item.status == FollowUpStatus::Open
                && is_item_session_compatible(item.session_id.as_deref(), caller)
                && (item.session_id.is_none()
                    || is_item_session_compatible(step.owner_session_id.as_deref(), caller))
        })
        .count()
}

fn count_open_blocking(steps: &[Step], caller: Option<&str>) -> usize {
    steps
        .iter()
        .flat_map(|step| step.follow_ups.iter().map(move |item| (step, item)))
        .filter(|(step, item)| {
            item.disposition == FollowUpDisposition::Blocking
                && item.status == FollowUpStatus::Open
                && is_item_session_compatible(item.session_id.as_deref(), caller)
                && (item.session_id.is_none()
                    || is_item_session_compatible(step.owner_session_id.as_deref(), caller))
        })
        .count()
}

fn step_status_label(status: StepStatus) -> &'static str {
    match status {
        StepStatus::Planned => "planned",
        StepStatus::Active => "active",
        StepStatus::Waiting => "waiting",
        StepStatus::Done => "done",
        StepStatus::Skipped => "skipped",
    }
}

fn push_unique(list: &mut Vec<String>, path: &str) {
    if !list.iter().any(|entry| entry == path) {
        list.push(path.to_owned());
    }
}

fn normalize_follow_up_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut trimmed = replaced.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.to_owned()
}

fn resolve_cursor_manifest_digest(
    cursors: &BTreeMap<String, FollowUpCursor>,
    path: &str,
) -> Option<String> {
    let normalized = normalize_follow_up_path(path);
    let latest_entries = cursors
        .values()
        .filter_map(|cursor| {
            let snapshot = cursor.snapshot.as_ref()?;
            let entries = snapshot
                .get("manifest")
                .and_then(|manifest| manifest.get("entries"))
                .and_then(serde_json::Value::as_object)?;
            let captured_at_ms = snapshot
                .get("captured_at_ms")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            Some(((cursor.journal_seq, captured_at_ms), entries))
        })
        .max_by_key(|(order, _)| *order)
        .map(|(_, entries)| entries)?;
    let entry = latest_entries
        .get(&normalized)
        .or_else(|| latest_entries.get(path))
        .or_else(|| {
            latest_entries
                .iter()
                .find(|(key, _)| normalize_follow_up_path(key) == normalized)
                .map(|(_, val)| val)
        })?;
    if entry.get("kind").and_then(serde_json::Value::as_str) == Some("missing") {
        return None;
    }
    entry
        .get("digest")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|digest| !digest.is_empty())
        .map(str::to_owned)
}
