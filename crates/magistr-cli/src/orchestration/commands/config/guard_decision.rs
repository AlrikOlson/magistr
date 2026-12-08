//! The pure decision behind `magistr guard`: given the run/plan state, the
//! working tree and the hook's own input, does this hook event block — and why.
//!
//! Kept free of I/O so the rules the `/next` skill promises are tested as
//! plain functions; `cmd_guard` only gathers the inputs and maps the verdict
//! to an exit code.

use std::path::{Path, PathBuf};

use super::guard_routing::workspace_search_refusal;
use crate::cli::GuardEvent;

/// A tree the project has frozen (`.magistr/legacy-gui-ratchet.json`): it may
/// only shrink, so writes under it need a run goal that says so.
///
/// Nothing here names a particular tree — the declaration file does. That is
/// what let the second freeze (`crates/magistr-gui`) reuse the mechanism the
/// first one (`src/tui`) built without touching this decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FrozenTree {
    /// Project-relative root of the frozen tree, e.g. `crates/magistr-gui`.
    pub(crate) path: String,
    /// Words any one of which, in the active goal's scope, unlocks it
    /// (`legacy-gui` for a hotfix, `delete` for a deletion task).
    pub(crate) unlock: Vec<String>,
    /// Where work that was refused belongs instead, as the declaration words
    /// it. Appended to the block message; `None` leaves the message silent
    /// about it rather than guessing.
    pub(crate) replacement: Option<String>,
}

/// One recorded quality check, reduced to what the guard looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckSummary {
    /// The check's name (`check_step(name:)`); re-runs of a check share it, and
    /// only the latest result per name counts.
    pub(crate) name: String,
    /// A required check (the default for `check_step`).
    pub(crate) required: bool,
    /// Its recorded outcome.
    pub(crate) passed: bool,
    /// Recorded from a real exit code (`check_step(command:)`), not self-reported.
    pub(crate) verified: bool,
}

/// Everything the guard evaluates. Built by `cmd_guard` from the engines,
/// the hook JSON; built by hand in tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GuardInput {
    /// Validated goal status, lowercase (`defined` / `active` /
    /// `completed` / `abandoned`); `None` when no goal exists.
    pub(crate) goal_status: Option<String>,
    /// Number of steps in the validated execution plan.
    pub(crate) steps_total: usize,
    /// Every recorded check on the goal.
    pub(crate) checks: Vec<CheckSummary>,
    /// The task named by this goal's scope is still `in_progress`.
    pub(crate) task_in_progress: bool,
    /// Claude Code already continued once because of a Stop hook.
    pub(crate) stop_hook_active: bool,
    /// `tool_input.command` of a PreToolUse(Bash) hook.
    pub(crate) command: Option<String>,
    /// Validated goal scope; `None` when no goal exists.
    pub(crate) goal_scope: Option<String>,
    /// The tree the project declares frozen; `None` when it declares none.
    pub(crate) frozen: Option<FrozenTree>,
    /// `tool_input.file_path` (or `notebook_path`) of a PreToolUse hook on a
    /// file-editing tool, made relative to the project root; `None` when the
    /// hook carried none or the file lies outside the project.
    pub(crate) write_path: Option<String>,
    /// The project declares a `magistr` server in `.mcp.json`, so
    /// grep, rg, find and sed over the workspace have a replacement.
    pub(crate) workspace: bool,
    /// The canonical project root; relative paths in a Bash command resolve
    /// against it. `None` in a hand-built input disables routing.
    pub(crate) project_dir: Option<PathBuf>,
}

/// What the hook should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GuardVerdict {
    /// Let the event through, optionally saying why the guard did not apply.
    Allow(Option<String>),
    /// Block the event; the reason goes to stderr for the agent to act on.
    Block(String),
}

/// Decide `event` against `input`.
pub(crate) fn evaluate(event: GuardEvent, input: &GuardInput) -> GuardVerdict {
    match event {
        GuardEvent::Stop => evaluate_stop(input),
        GuardEvent::Commit => evaluate_commit(input),
        GuardEvent::Write => evaluate_write(input),
        GuardEvent::Turn | GuardEvent::Read => GuardVerdict::Allow(None),
    }
}

/// Whether deciding `event` reads the work records. Only a `git commit`, a
/// write under the frozen tree and a Stop that has not already continued
/// once do; every other event is decided from the hook and the project's
/// files alone, so records that cannot be read never hold it.
pub(crate) fn needs_work_records(event: GuardEvent, input: &GuardInput) -> bool {
    match event {
        GuardEvent::Stop => !input.stop_hook_active,
        GuardEvent::Commit => input.command.as_deref().is_some_and(is_git_commit),
        GuardEvent::Write => frozen_write(input).is_some(),
        GuardEvent::Turn | GuardEvent::Read => false,
    }
}

/// The verdict when the records `event` needs cannot be read, for example
/// while a new binary waits for the server that owns the store to restart
/// and upgrade it. A commit or a frozen-tree write stays refused, because
/// its gate cannot be checked. A Stop goes through and says so: it only
/// reminds about an unfinished plan item, and refusing it would hold the
/// agent until someone else restores the records.
pub(crate) fn unreadable_records(event: GuardEvent, error: &str) -> GuardVerdict {
    let reason = format!("Work records could not be read: {error}");
    match event {
        GuardEvent::Stop => {
            GuardVerdict::Allow(Some(format!("{reason} The plan item was not checked.")))
        }
        GuardEvent::Commit | GuardEvent::Write | GuardEvent::Turn | GuardEvent::Read => {
            GuardVerdict::Block(reason)
        }
    }
}

/// The frozen tree and the path of a write that lands under it.
fn frozen_write(input: &GuardInput) -> Option<(&FrozenTree, &str)> {
    let (Some(frozen), Some(path)) = (&input.frozen, &input.write_path) else {
        return None;
    };
    Path::new(path)
        .starts_with(&frozen.path)
        .then_some((frozen, path.as_str()))
}

/// Write: a file under the frozen tree is only writable while a defined or
/// active run goal's scope carries one of the tree's unlock words.
/// Everything else — no frozen tree, a path outside it, a hook without a
/// path — passes untouched.
fn evaluate_write(input: &GuardInput) -> GuardVerdict {
    let Some((frozen, path)) = frozen_write(input) else {
        return GuardVerdict::Allow(None);
    };
    let in_flight = matches!(input.goal_status.as_deref(), Some("open" | "active"));
    let scope = input
        .goal_scope
        .as_deref()
        .filter(|_| in_flight)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if let Some(word) = frozen
        .unlock
        .iter()
        .find(|w| scope.contains(&w.to_ascii_lowercase()))
    {
        return GuardVerdict::Allow(Some(format!(
            "{} is frozen; this write is admitted because the goal scope says '{word}'",
            frozen.path
        )));
    }
    let hotfix = frozen.unlock.first().map_or_else(
        || "<unlock word>".to_owned(),
        |word| word.to_ascii_lowercase(),
    );
    let elsewhere = frozen
        .replacement
        .as_deref()
        .map(|what| format!(" New work belongs in {what}."))
        .unwrap_or_default();
    GuardVerdict::Block(format!(
        "{path} is under the frozen tree {tree} — a frozen tree only shrinks (see \
         {tree}/README.md). Only a defined/active run goal whose scope contains \
         one of {unlock:?} may write here: run_open(scope: \"{hotfix}: \
         <what broke>\") for a hotfix, or a plan deletion task.{elsewhere}",
        tree = frozen.path,
        unlock = frozen.unlock,
    ))
}

/// Stop checks only the goal's own unfinished plan task. A dirty
/// checkout cannot identify this run's work: it may contain pre-existing or
/// concurrent changes, so it must never trigger staging or export instructions.
fn evaluate_stop(input: &GuardInput) -> GuardVerdict {
    if input.stop_hook_active {
        return GuardVerdict::Allow(Some(
            "stop hook already active for this turn; not blocking twice".to_owned(),
        ));
    }
    if input.goal_status.as_deref() == Some("finished") && input.task_in_progress {
        return GuardVerdict::Block(
            "This work is finished, but its plan item is still open. Complete that item \
             with plan_complete_task using its recorded verification step, or record \
             the work that remains. Preserve unrelated changes."
                .to_owned(),
        );
    }
    GuardVerdict::Allow(None)
}

/// Commit: a `git commit` while a required check failed, or before any
/// verified check was recorded for the goal, is refused. Any other Bash
/// command is only routed: grep, rg, find and sed aimed at the workspace
/// are refused in favour of magistr when the project declares it.
/// Projects without a goal pass.
fn evaluate_commit(input: &GuardInput) -> GuardVerdict {
    if !input.command.as_deref().is_some_and(is_git_commit) {
        return evaluate_routing(input);
    }
    if input.goal_status.is_none() {
        return GuardVerdict::Allow(Some(
            "no run goal is set; this commit is not gated".to_owned(),
        ));
    }
    // A finished run has nothing in flight a commit could be skipping —
    // its historical checks (including red runs later re-run green) are
    // records, not state.
    if input.goal_status.as_deref() == Some("finished") {
        return GuardVerdict::Allow(Some(
            "the run is already finished; this commit is not gated".to_owned(),
        ));
    }
    let latest = latest_check_per_check(&input.checks);
    if latest.iter().any(|c| c.required && !c.passed) {
        return GuardVerdict::Block(
            "a required quality check is recorded as FAILED — fix it and re-run the \
             affected checks (a named magistr_check or check_step(command: …)) before \
             git commit"
                .to_owned(),
        );
    }
    let verified_pass = latest.iter().any(|c| c.required && c.passed && c.verified);
    if !verified_pass && input.steps_total > 0 {
        return GuardVerdict::Block(
            "no verified quality check is recorded for this goal — run \
             a named magistr_check or check_step(command: …) (a real exit \
             code, not a self-reported pass) before git commit"
                .to_owned(),
        );
    }
    GuardVerdict::Allow(None)
}

/// Routing: a workspace search or edit through grep, rg, find or sed is
/// refused with the workspace alternative. Without workspace, or without a
/// project root to resolve paths against, nothing is routed.
fn evaluate_routing(input: &GuardInput) -> GuardVerdict {
    let (true, Some(command), Some(project)) =
        (input.workspace, &input.command, &input.project_dir)
    else {
        return GuardVerdict::Allow(None);
    };
    match workspace_search_refusal(command, project) {
        Some(reason) => GuardVerdict::Block(reason),
        None => GuardVerdict::Allow(None),
    }
}

/// The most recent result of each check, in first-seen order. The run trace
/// keeps every run; a check that failed and was then re-run green is green.
fn latest_check_per_check(checks: &[CheckSummary]) -> Vec<&CheckSummary> {
    let mut latest: Vec<&CheckSummary> = Vec::new();
    for check in checks {
        match latest.iter_mut().find(|c| c.name == check.name) {
            Some(slot) => *slot = check,
            None => latest.push(check),
        }
    }
    latest
}

/// Does this shell command line run `git commit` in any of its segments?
pub(crate) fn is_git_commit(command: &str) -> bool {
    command
        .split([';', '|', '\n'])
        .flat_map(|seg| seg.split("&&"))
        .any(|seg| {
            let mut words = seg.split_whitespace();
            // Skip leading env assignments (`FOO=bar git commit`).
            let mut head = words.next();
            while head.is_some_and(|w| w.contains('=') && !w.starts_with('-')) {
                head = words.next();
            }
            let is_git = head.is_some_and(|w| w == "git" || w.ends_with("/git"));
            is_git && words.any(|w| w == "commit")
        })
}

#[cfg(test)]
#[path = "guard_decision.tests.rs"]
mod tests;
