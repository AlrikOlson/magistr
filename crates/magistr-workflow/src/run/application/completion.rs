//! Whether the current run's check_results let a task or step complete.

use std::collections::{BTreeMap, BTreeSet};

use crate::run::domain::check::{Check, CheckType};
use crate::run::domain::check_result::CheckResult;
use crate::run::domain::check_result_settlement::CheckResultSettlement;
use crate::run::domain::follow_up::{FollowUpDisposition, FollowUpStatus, StepFollowUp};
use crate::run::domain::goal::VerificationMode;
use crate::run::domain::step::{Step, StepStatus};
use crate::run::engine::RunEngine;

use super::{
    AcceptedCheckResult, CheckContract, CheckExecution, CompletionEvidence, CompletionRefusal,
    OpenFollowUpBlocker, OutstandingCheck, RecoveredFailure, RunError, RunUseCases,
    SourceFreshness, SourceObservation, StepAdmission,
};

pub(super) struct StepCompletionGuard {
    run_id: String,
    step_instance: String,
    step_checks_len: usize,
    ledger_attempts_len: usize,
    acceptance_revision: String,
}

impl StepCompletionGuard {
    pub(super) fn matches(&self, engine: &RunEngine, step_id: &str) -> Result<bool, RunError> {
        let snapshot = engine.snapshot();
        if snapshot.run_id != self.run_id {
            return Ok(false);
        }
        if engine.acceptance_revision().unwrap_or_default() != self.acceptance_revision {
            return Ok(false);
        }
        let Ok(target) = snapshot.admit_step(Some(step_id)) else {
            return Ok(false);
        };
        if target.step_instance != self.step_instance {
            return Ok(false);
        }
        let Some(step) = snapshot.steps.iter().find(|step| step.id == step_id) else {
            return Ok(false);
        };
        if step.checks.len() != self.step_checks_len {
            return Ok(false);
        }
        let check_results = engine.check_results().for_run(&snapshot.run_id)?;
        let attempts_len = check_results
            .iter()
            .filter(|result| result.target.step_instance == self.step_instance)
            .count();
        Ok(attempts_len == self.ledger_attempts_len)
    }

    pub(super) fn step_has_required_checks(
        engine: &RunEngine,
        step_id: &str,
    ) -> Result<bool, RunError> {
        let snapshot = engine.snapshot();
        let Some(step) = snapshot.steps.iter().find(|step| step.id == step_id) else {
            return Ok(false);
        };
        if !matches!(step.status, StepStatus::Active | StepStatus::Waiting) {
            return Ok(false);
        }
        let Ok(target) = snapshot.admit_step(Some(step_id)) else {
            return Ok(false);
        };
        let check_results = engine.check_results().for_run(&snapshot.run_id)?;
        let by_check = attempts_by_check(&check_results, &target.step_instance);
        if by_check.is_empty() && step.checks.is_empty() {
            return Ok(false);
        }
        Ok(!required_step_attempts(&by_check, &step.checks).is_empty())
    }
}

impl RunUseCases {
    /// Decide whether the task scoped as `scope` may complete on the
    /// evidence of the current run. The verification step is the explicit
    /// `step` when given (it must be a step of the current run), else the
    /// instance the run's latest check_result was admitted on. Every check the
    /// host requires, and every required verified check_result on that
    /// instance, must have a latest check_result that was applied, passed,
    /// ran its configured command, saw the source and the applicable
    /// configuration unchanged during its run, and certifies the workspace,
    /// selection policy, source bytes, external configuration and
    /// acceptance revision current now (a new owner generation of the same
    /// bytes is not a change). A
    /// focused goal intentionally omits project-wide check contracts;
    /// its required acceptance-specific check_results still govern completion.
    /// Nothing here holds the engine lock while the source is observed.
    ///
    /// # Errors
    /// A typed [`CompletionRefusal`] naming what is missing and what would
    /// satisfy it.
    pub fn verify_completion(
        &self,
        scope: &str,
        step: Option<&str>,
    ) -> Result<CompletionEvidence, CompletionRefusal> {
        let port = self
            .evidence
            .as_ref()
            .ok_or(CompletionRefusal::NoEvidenceCapability)?;
        self.sync_follow_ups_for_completion(None)?;
        let (snapshot, acceptance_revision, ledger) = {
            let engine = self
                .lock()
                .map_err(|reason| CompletionRefusal::EvidenceUnavailable {
                    reason: reason.to_string(),
                })?;
            let acceptance = engine
                .acceptance_revision()
                .ok_or(CompletionRefusal::NoGoal)?;
            (
                engine.snapshot(),
                acceptance,
                engine.check_results().clone(),
            )
        };
        let goal = snapshot.goal.as_ref().ok_or(CompletionRefusal::NoGoal)?;
        if goal.scope != scope {
            return Err(CompletionRefusal::ForeignScope {
                expected: scope.to_owned(),
                actual: goal.scope.clone(),
            });
        }
        let check_results = ledger.for_run(&snapshot.run_id).map_err(|reason| {
            CompletionRefusal::EvidenceUnavailable {
                reason: reason.to_string(),
            }
        })?;
        if let Some(step_id) = step {
            let _ = snapshot.admit_step(Some(step_id)).map_err(|reason| {
                CompletionRefusal::StepNotCurrent {
                    step_id: step_id.to_owned(),
                    reason,
                }
            })?;
        }
        check_run_follow_ups(&snapshot, scope)?;
        let target: StepAdmission = match step {
            Some(step_id) => snapshot.admit_step(Some(step_id)).map_err(|reason| {
                CompletionRefusal::StepNotCurrent {
                    step_id: step_id.to_owned(),
                    reason,
                }
            })?,
            None => check_results
                .iter()
                .rev()
                .find(|check_result| check_result.settlement.is_some())
                .map(|check_result| check_result.target.clone())
                .ok_or_else(|| CompletionRefusal::NoCheckResults {
                    run_id: snapshot.run_id.clone(),
                })?,
        };
        let contracts = match goal.verification {
            VerificationMode::Full => {
                port.required_checks()
                    .map_err(|reason| CompletionRefusal::EvidenceUnavailable {
                        reason: reason.to_string(),
                    })?
            }
            VerificationMode::Focused => Vec::new(),
        };
        let current = port
            .observe()
            .map_err(|reason| CompletionRefusal::EvidenceUnavailable {
                reason: reason.to_string(),
            })?
            .observation();
        let by_check = attempts_by_check(&check_results, &target.step_instance);
        judge_task_evidence(
            port.as_ref(),
            &snapshot.run_id,
            &target,
            &current,
            &acceptance_revision,
            &contracts,
            &by_check,
        )
    }

    /// Decide whether `step_id` may finish on the evidence of the required
    /// checks recorded on it. Returns `Ok(None)` when the step is missing,
    /// already not active/waiting, or has no required checks; otherwise returns
    /// `Ok(Some(evidence))` if every required check passed and still matches
    /// the current source, or `Err(CompletionRefusal)` naming every blocker.
    pub fn verify_step_completion(
        &self,
        step_id: &str,
    ) -> Result<Option<CompletionEvidence>, CompletionRefusal> {
        Ok(self
            .verify_step_for_complete(step_id)?
            .map(|(evidence, _)| evidence))
    }

    pub(super) fn verify_step_for_complete(
        &self,
        step_id: &str,
    ) -> Result<Option<(CompletionEvidence, StepCompletionGuard)>, CompletionRefusal> {
        self.verify_step_for_complete_in_session(step_id, None)
    }

    pub(super) fn verify_step_for_complete_in_session(
        &self,
        step_id: &str,
        session_id: Option<&str>,
    ) -> Result<Option<(CompletionEvidence, StepCompletionGuard)>, CompletionRefusal> {
        self.sync_follow_ups_for_completion(session_id)?;
        let (snapshot, acceptance_revision, ledger, step_checks, open_follow_ups) = {
            let engine = self
                .lock()
                .map_err(|reason| CompletionRefusal::EvidenceUnavailable {
                    reason: reason.to_string(),
                })?;
            let snapshot = engine.snapshot();
            let Some(step) = snapshot.steps.iter().find(|step| step.id == step_id) else {
                return Ok(None);
            };
            if !matches!(step.status, StepStatus::Active | StepStatus::Waiting) {
                return Ok(None);
            }
            let open_follow_ups = collect_step_open_follow_ups(step);
            let step_checks = step.checks.clone();
            (
                snapshot,
                engine.acceptance_revision().unwrap_or_default(),
                engine.check_results().clone(),
                step_checks,
                open_follow_ups,
            )
        };
        if !open_follow_ups.is_empty() {
            return Err(CompletionRefusal::OpenFollowUps {
                target: step_id.to_owned(),
                is_task: false,
                run_id: snapshot.run_id,
                items: open_follow_ups,
            });
        }
        let target = snapshot.admit_step(Some(step_id)).map_err(|reason| {
            CompletionRefusal::StepNotCurrent {
                step_id: step_id.to_owned(),
                reason,
            }
        })?;
        let step_checks_len = step_checks.len();
        let check_results = ledger.for_run(&snapshot.run_id).map_err(|reason| {
            CompletionRefusal::EvidenceUnavailable {
                reason: reason.to_string(),
            }
        })?;
        let by_check = attempts_by_check(&check_results, &target.step_instance);
        let ledger_attempts_len = by_check.values().map(Vec::len).sum::<usize>();
        let required_attempts = required_step_attempts(&by_check, &step_checks);
        if required_attempts.is_empty() {
            return Ok(None);
        }

        let mut evidence = CompletionEvidence {
            run_id: snapshot.run_id.clone(),
            step_id: target.step_id.clone(),
            step_instance: target.step_instance.clone(),
            source_revision: String::new(),
            config_digest: String::new(),
            acceptance_revision: acceptance_revision.clone(),
            accepted: Vec::new(),
            recovered: Vec::new(),
            outstanding: Vec::new(),
        };
        let mut observations = BTreeMap::new();
        let mut observed_source = false;
        for (name, attempt) in required_attempts {
            match attempt {
                LatestStepAttempt::Direct(check) => {
                    evidence.outstanding.push(OutstandingCheck {
                        check: name.to_owned(),
                        check_result_id: None,
                        reason: direct_check_refusal(check),
                    });
                }
                LatestStepAttempt::Ledger(attempts) => {
                    let Some(latest) = attempts.last() else {
                        continue;
                    };
                    if let Some(reason) = reason_before_source(latest, None) {
                        record_judgement(&mut evidence, name, attempts, latest, Some(reason));
                        continue;
                    }
                    let port = self
                        .evidence
                        .as_ref()
                        .ok_or(CompletionRefusal::NoEvidenceCapability)?;
                    let current = observe_check_result(port.as_ref(), &mut observations, latest)?;
                    if !observed_source {
                        evidence.source_revision = current.revision.clone();
                        evidence.config_digest = current.config_digest.clone();
                        observed_source = true;
                    }
                    let refusal = reason_against_current(latest, &current, &acceptance_revision);
                    record_judgement(&mut evidence, name, attempts, latest, refusal);
                }
            }
        }
        if !evidence.is_complete() {
            return Err(CompletionRefusal::Outstanding(Box::new(evidence)));
        }
        Ok(Some((
            evidence,
            StepCompletionGuard {
                run_id: snapshot.run_id,
                step_instance: target.step_instance,
                step_checks_len,
                ledger_attempts_len,
                acceptance_revision,
            },
        )))
    }
}

enum LatestStepAttempt<'a> {
    Ledger(&'a [&'a CheckResult]),
    Direct(&'a Check),
}

fn required_step_attempts<'a>(
    by_check: &'a BTreeMap<&'a str, Vec<&'a CheckResult>>,
    step_checks: &'a [Check],
) -> Vec<(&'a str, LatestStepAttempt<'a>)> {
    let mut latest_step_checks: BTreeMap<&str, &Check> = BTreeMap::new();
    for check in step_checks {
        latest_step_checks.insert(check.name.as_str(), check);
    }
    let names: BTreeSet<&str> = by_check
        .keys()
        .copied()
        .chain(latest_step_checks.keys().copied())
        .collect();
    let mut required = Vec::new();
    for name in names {
        let ledger_attempts = by_check.get(name).map(Vec::as_slice);
        let latest_step = latest_step_checks.get(name).copied();
        let attempt = match (latest_step, ledger_attempts) {
            (Some(direct), Some(attempts)) if direct.check_result_id.is_none() => {
                if attempts
                    .last()
                    .is_some_and(|ledger| ledger_attempt_is_newer(ledger, direct))
                {
                    LatestStepAttempt::Ledger(attempts)
                } else {
                    LatestStepAttempt::Direct(direct)
                }
            }
            (Some(direct), None) => LatestStepAttempt::Direct(direct),
            (_, Some(attempts)) => LatestStepAttempt::Ledger(attempts),
            (None, None) => continue,
        };
        let is_required = match attempt {
            LatestStepAttempt::Ledger(attempts) => {
                attempts.last().is_some_and(|result| result.required)
            }
            LatestStepAttempt::Direct(check) => check.required,
        };
        if is_required {
            required.push((name, attempt));
        }
    }
    required
}

fn ledger_attempt_is_newer(ledger: &CheckResult, direct: &Check) -> bool {
    let parsed = (
        chrono::DateTime::parse_from_rfc3339(&ledger.admitted_at),
        chrono::DateTime::parse_from_rfc3339(&direct.timestamp),
    );
    match parsed {
        (Ok(admitted), Ok(recorded)) => {
            admitted > recorded || (ledger.settlement.is_none() && admitted >= recorded)
        }
        _ => {
            ledger.admitted_at > direct.timestamp
                || (ledger.settlement.is_none() && ledger.admitted_at >= direct.timestamp)
        }
    }
}

fn direct_check_refusal(check: &Check) -> String {
    if !check.passed {
        format!(
            "the latest attempt did not pass{}",
            check
                .exit_code
                .map(|code| format!(" (exit {code})"))
                .unwrap_or_default()
        )
    } else if !check.verified && check.check_type != CheckType::Review {
        "the latest attempt was self-reported, not run by the server".into()
    } else {
        "the latest attempt observed no source".into()
    }
}

/// Each check's check results on one step instance, oldest attempt first.
fn attempts_by_check<'a>(
    check_results: &'a [CheckResult],
    step_instance: &str,
) -> BTreeMap<&'a str, Vec<&'a CheckResult>> {
    let mut by_check: BTreeMap<&str, Vec<&CheckResult>> = BTreeMap::new();
    for check_result in check_results
        .iter()
        .filter(|check_result| check_result.target.step_instance == step_instance)
    {
        by_check
            .entry(&check_result.check)
            .or_default()
            .push(check_result);
    }
    for attempts in by_check.values_mut() {
        attempts.sort_by_key(|check_result| check_result.attempt);
    }
    by_check
}

/// Judge one check's attempts on the verification step: the latest decides,
/// earlier failures under an accepted latest are recovered.
fn judge(
    evidence: &mut CompletionEvidence,
    check: &str,
    attempts: &[&CheckResult],
    contract: Option<&CheckContract>,
    current: &SourceObservation,
    acceptance_revision: &str,
) {
    let Some(latest) = attempts.last() else {
        return;
    };
    let refusal = reason_to_refuse(latest, contract, current, acceptance_revision);
    record_judgement(evidence, check, attempts, latest, refusal);
}

fn record_judgement(
    evidence: &mut CompletionEvidence,
    check: &str,
    attempts: &[&CheckResult],
    latest: &CheckResult,
    refusal: Option<String>,
) {
    match refusal {
        Some(reason) => evidence.outstanding.push(OutstandingCheck {
            check: check.to_owned(),
            check_result_id: Some(latest.id.clone()),
            reason,
        }),
        None => {
            evidence.accepted.push(AcceptedCheckResult {
                check: check.to_owned(),
                check_result_id: latest.id.clone(),
                attempt: latest.attempt,
                source_revision: latest.source.as_ref().map(|s| s.revision.clone()),
            });
            for earlier in attempts.iter().filter(|r| r.attempt < latest.attempt) {
                if earlier.settlement.is_some() && !earlier.passed() {
                    evidence.recovered.push(RecoveredFailure {
                        check: check.to_owned(),
                        check_result_id: earlier.id.clone(),
                        attempt: earlier.attempt,
                        outcome: earlier
                            .execution()
                            .map_or_else(|| "unsettled".to_owned(), |e| e.label()),
                    });
                }
            }
        }
    }
}

/// Checks that reject a check_result solely from its own record, before
/// comparing against any current workspace observation.
fn reason_before_source(latest: &CheckResult, contract: Option<&CheckContract>) -> Option<String> {
    let execution = match latest.execution() {
        None => {
            return Some(
                "the latest attempt was admitted but never settled (interrupted or still running)"
                    .into(),
            );
        }
        Some(execution) => execution,
    };
    if let Some(CheckResultSettlement::Stale { reason }) = &latest.settlement {
        return Some(format!("the latest attempt settled stale: {reason}"));
    }
    if !latest.required {
        return Some("the latest attempt was recorded as not required".into());
    }
    if !execution.verified() {
        if matches!(execution, CheckExecution::ReuseUnavailable { .. }) || !execution.passed() {
            return Some(format!(
                "the latest attempt did not pass ({})",
                execution.label()
            ));
        }
        if contract.is_none() && latest.check_type == CheckType::Review {
            // A passing review check cannot run as a shell command; it still
            // must match the current source observation below.
        } else {
            return Some("the latest attempt was self-reported, not run by the server".into());
        }
    }
    if !execution.passed() {
        return Some(format!(
            "the latest attempt did not pass ({})",
            execution.label()
        ));
    }
    if let Some(contract) = contract
        && latest.command.as_deref().map(str::trim) != Some(contract.command.trim())
    {
        return Some(format!(
            "the latest attempt ran `{}`, not the configured `{}`",
            latest.command.as_deref().unwrap_or("<no command>"),
            contract.command
        ));
    }
    if latest.source.is_none() {
        return Some("the latest attempt observed no source".into());
    }
    match &latest.freshness {
        Some(SourceFreshness::Unchanged) => {}
        Some(SourceFreshness::Changed { paths }) => {
            return Some(format!(
                "the workspace changed while the check ran: {}",
                paths.join(", ")
            ));
        }
        Some(SourceFreshness::Diverged { .. }) => {
            return Some("the workspace changed while the check ran".into());
        }
        Some(SourceFreshness::Reconfigured { layers }) if layers.is_empty() => {
            return Some("the applicable configuration changed while the check ran".into());
        }
        Some(SourceFreshness::Reconfigured { layers }) => {
            return Some(format!(
                "the applicable configuration changed while the check ran: {}",
                layers.join(", ")
            ));
        }
        Some(SourceFreshness::Unobserved { reason }) => {
            return Some(format!(
                "the workspace could not be re-observed after the check: {reason}"
            ));
        }
        None => return Some("the latest attempt recorded no source validation".into()),
    }
    None
}

/// Checks that compare an otherwise-valid check_result against the current
/// source observation and acceptance revision.
fn reason_against_current(
    latest: &CheckResult,
    current: &SourceObservation,
    acceptance_revision: &str,
) -> Option<String> {
    let Some(source) = &latest.source else {
        return Some("the latest attempt observed no source".into());
    };
    if let Some(drift) = source.drift_to(current) {
        return Some(drift.to_string());
    }
    if latest.acceptance_revision != acceptance_revision {
        return Some("the goal's acceptance changed since the check ran".into());
    }
    None
}

/// The first reason the latest check_result is not current evidence, or `None`.
/// Each identity is judged on its own and named in the reason: the
/// workspace, the scheme, the selection policy, the source bytes, the
/// external configuration and the acceptance revision. The owner
/// generation is not judged.
fn reason_to_refuse(
    latest: &CheckResult,
    contract: Option<&CheckContract>,
    current: &SourceObservation,
    acceptance_revision: &str,
) -> Option<String> {
    reason_before_source(latest, contract)
        .or_else(|| reason_against_current(latest, current, acceptance_revision))
}

fn observe_check_result(
    port: &dyn super::EvidencePort,
    observations: &mut BTreeMap<String, SourceObservation>,
    check_result: &CheckResult,
) -> Result<SourceObservation, CompletionRefusal> {
    let inputs = check_result
        .source
        .as_ref()
        .map(|source| source.inputs.as_slice())
        .unwrap_or_default();
    let key = (&check_result.check, &check_result.command, inputs);
    let key =
        serde_json::to_string(&key).map_err(|error| CompletionRefusal::EvidenceUnavailable {
            reason: error.to_string(),
        })?;
    if let Some(observed) = observations.get(&key) {
        return Ok(Clone::clone(observed));
    }
    let observed = port
        .observe_check(&check_result.check, check_result.command.as_deref(), inputs)
        .map_err(|reason| CompletionRefusal::EvidenceUnavailable { reason })?
        .observation();
    observations.insert(key, observed.clone());
    Ok(observed)
}

impl RunUseCases {
    fn sync_follow_ups_for_completion(
        &self,
        session_id: Option<&str>,
    ) -> Result<(), CompletionRefusal> {
        self.sync_follow_ups_from_port(session_id)
            .map(|_| ())
            .map_err(|error| CompletionRefusal::EvidenceUnavailable {
                reason: error.to_string(),
            })
    }
}

fn judge_task_evidence(
    port: &dyn super::EvidencePort,
    run_id: &str,
    target: &StepAdmission,
    current: &SourceObservation,
    acceptance_revision: &str,
    contracts: &[CheckContract],
    by_check: &BTreeMap<&str, Vec<&CheckResult>>,
) -> Result<CompletionEvidence, CompletionRefusal> {
    let mut evidence = CompletionEvidence {
        run_id: run_id.to_owned(),
        step_id: target.step_id.clone(),
        step_instance: target.step_instance.clone(),
        source_revision: current.revision.clone(),
        config_digest: current.config_digest.clone(),
        acceptance_revision: acceptance_revision.to_owned(),
        accepted: Vec::new(),
        recovered: Vec::new(),
        outstanding: Vec::new(),
    };
    let mut observations = BTreeMap::new();
    let mut judged: Vec<&str> = Vec::new();
    for contract in contracts {
        judged.push(&contract.name);
        match by_check.get(contract.name.as_str()) {
            None => evidence.outstanding.push(OutstandingCheck {
                check: contract.name.clone(),
                check_result_id: None,
                reason: format!(
                    "required check has no check_result on step `{}` in this run (command: {})",
                    target.step_id, contract.command
                ),
            }),
            Some(attempts) => {
                let Some(latest) = attempts.last() else {
                    continue;
                };
                let current = observe_check_result(port, &mut observations, latest)?;
                judge(
                    &mut evidence,
                    &contract.name,
                    attempts,
                    Some(contract),
                    &current,
                    acceptance_revision,
                );
            }
        }
    }
    // Required checks the caller recorded beyond the configured checks
    // govern too: a failing acceptance-specific check is not evidence.
    for (check, attempts) in by_check {
        if judged.contains(check) {
            continue;
        }
        let Some(latest) = attempts.last() else {
            continue;
        };
        if !latest.required {
            continue;
        }
        if !latest.verified() && latest.passed() {
            // A self-reported pass neither certifies nor blocks.
            continue;
        }
        let current = observe_check_result(port, &mut observations, latest)?;
        judge(
            &mut evidence,
            check,
            attempts,
            None,
            &current,
            acceptance_revision,
        );
    }
    if evidence.is_complete() {
        Ok(evidence)
    } else {
        Err(CompletionRefusal::Outstanding(Box::new(evidence)))
    }
}

fn check_run_follow_ups(
    snapshot: &super::RunSnapshot,
    scope: &str,
) -> Result<(), CompletionRefusal> {
    let items = collect_run_open_follow_ups(&snapshot.steps);
    if items.is_empty() {
        Ok(())
    } else {
        Err(CompletionRefusal::OpenFollowUps {
            target: scope.to_owned(),
            is_task: true,
            run_id: snapshot.run_id.clone(),
            items,
        })
    }
}

pub(super) fn collect_step_open_follow_ups(step: &Step) -> Vec<OpenFollowUpBlocker> {
    let mut blockers = Vec::new();
    for item in &step.follow_ups {
        if item.disposition != FollowUpDisposition::Blocking || item.status != FollowUpStatus::Open
        {
            continue;
        }
        if let (Some(item_sid), Some(owner)) =
            (item.session_id.as_deref(), step.owner_session_id.as_deref())
            && item_sid != owner
        {
            continue;
        }
        blockers.push(OpenFollowUpBlocker {
            step_id: step.id.clone(),
            path: item.path.clone(),
            line: item.location.line,
            reason: follow_up_blocker_reason(item),
        });
    }
    blockers
}

fn collect_run_open_follow_ups(steps: &[Step]) -> Vec<OpenFollowUpBlocker> {
    let mut blockers = Vec::new();
    let mut seen_open: BTreeSet<(String, String)> = BTreeSet::new();
    for step in steps {
        for blocker in collect_step_open_follow_ups(step) {
            seen_open.insert((blocker.step_id.clone(), blocker.path.clone()));
            blockers.push(blocker);
        }
    }
    for step in steps {
        for item in &step.follow_ups {
            if item.disposition != FollowUpDisposition::Blocking
                || item.status != FollowUpStatus::HandedOff
            {
                continue;
            }
            if let Some(unresolved) = resolve_handoff_chain(steps, step, item, &seen_open) {
                blockers.push(unresolved);
            }
        }
    }
    blockers
}

fn resolve_handoff_chain(
    steps: &[Step],
    origin_step: &Step,
    origin_item: &StepFollowUp,
    seen_open: &BTreeSet<(String, String)>,
) -> Option<OpenFollowUpBlocker> {
    let mut visited = BTreeSet::new();
    visited.insert(origin_step.id.as_str());
    let mut current_item = origin_item;
    loop {
        let Some(dest_id) = current_item.handed_to_step.as_deref() else {
            return Some(OpenFollowUpBlocker {
                step_id: origin_step.id.clone(),
                path: origin_item.path.clone(),
                line: origin_item.location.line,
                reason: "handed off without a destination step".to_owned(),
            });
        };
        if !visited.insert(dest_id) {
            return Some(OpenFollowUpBlocker {
                step_id: origin_step.id.clone(),
                path: origin_item.path.clone(),
                line: origin_item.location.line,
                reason: format!("handoff to step `{dest_id}` forms a cycle"),
            });
        }
        let Some(dest_step) = steps.iter().find(|s| s.id == dest_id) else {
            return Some(OpenFollowUpBlocker {
                step_id: origin_step.id.clone(),
                path: origin_item.path.clone(),
                line: origin_item.location.line,
                reason: format!("handed off to missing step `{dest_id}`"),
            });
        };
        if dest_step.status == StepStatus::Skipped {
            return Some(OpenFollowUpBlocker {
                step_id: origin_step.id.clone(),
                path: origin_item.path.clone(),
                line: origin_item.location.line,
                reason: format!("handed off to skipped step `{dest_id}`"),
            });
        }
        let Some(dest_item) = dest_step
            .follow_ups
            .iter()
            .find(|f| f.path == origin_item.path)
        else {
            return Some(OpenFollowUpBlocker {
                step_id: origin_step.id.clone(),
                path: origin_item.path.clone(),
                line: origin_item.location.line,
                reason: format!("handed off to step `{dest_id}`, where the follow-up is missing"),
            });
        };
        match dest_item.status {
            FollowUpStatus::Open => {
                if seen_open.contains(&(dest_step.id.clone(), dest_item.path.clone())) {
                    return None;
                }
                return Some(OpenFollowUpBlocker {
                    step_id: dest_step.id.clone(),
                    path: dest_item.path.clone(),
                    line: dest_item.location.line,
                    reason: follow_up_blocker_reason(dest_item),
                });
            }
            FollowUpStatus::HandedOff => {
                current_item = dest_item;
            }
            FollowUpStatus::LookedAt | FollowUpStatus::Changed | FollowUpStatus::Dismissed => {
                return None;
            }
        }
    }
}

fn follow_up_blocker_reason(item: &StepFollowUp) -> String {
    if let Some(cause) = item.causes.first() {
        if !cause.reason.trim().is_empty() {
            return cause.reason.clone();
        }
        return format!("affected by changes to {}", cause.source_path);
    }
    if let Some(reason) = item
        .dismissal
        .as_ref()
        .and_then(|d| d.reopened_reason.as_deref())
        .filter(|s| !s.trim().is_empty())
    {
        return reason.to_owned();
    }
    "needs review before finishing".to_owned()
}
