//! `magistr guard <stop|commit|write|turn|read> [DIR]` — the Claude Code hook
//! guard behind the scaffolded `.claude/hooks/magistr-guard.sh`.
//!
//! For `stop`, `commit`, and `write`, reads the hook's JSON on stdin (only when
//! stdin is not a terminal), the project's frozen-tree declaration
//! (`.magistr/legacy-gui-ratchet.json`) and whether `.mcp.json` declares
//! magistr, then the run/plan state through the in-process magistr engines
//! only when the decision depends on it, and exits 2 with the reason on
//! stderr to block the event.
//! For `turn` and `read`, runs non-blocking outside-change observation and
//! external read recording against the workspace/workflow owners, each under
//! its own time limit for the whole command: an owner that does not answer is
//! skipped, never waited for until Claude Code's hook timeout.

use std::io::{IsTerminal, Read};
use std::path::{Component, Path, PathBuf};

use color_eyre::eyre;

use super::guard_decision::{
    CheckSummary, FrozenTree, GuardInput, GuardVerdict, evaluate, needs_work_records,
    unreadable_records,
};
use super::guard_delivery::{self, TimeLimit};
use crate::cli::GuardEvent;

/// Exit code Claude Code reads as "block this event; stderr carries the reason".
const BLOCK_EXIT_CODE: i32 = 2;

/// The frozen-tree declaration, shared with `scripts/legacy-gui-ratchet.sh`
/// (the `legacy-gui` check). The name travels with whichever tree is
/// currently frozen — it was `legacy-tui-ratchet.json` while `src/tui` was —
/// because a project freezes one tree at a time and the file's name is how
/// the next reader learns which.
const RATCHET_FILE: &str = ".magistr/legacy-gui-ratchet.json";

/// The Claude Code MCP declaration `magistr init` scaffolds.
const MCP_FILE: &str = ".mcp.json";

/// The server key under `mcpServers` for the workspace tools.
const MAGISTR_WORKSPACE_SERVER: &str = "magistr";

pub async fn cmd_guard(event: GuardEvent, dir: &Path) -> eyre::Result<()> {
    let limit = delivery_time_limit(event);
    let given_dir = dir.to_path_buf();
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    if dir.is_dir() {
        // Best-effort idempotent upgrade; ignore stale conflicts when a
        // concurrent `magistr mcp` startup upgrades the same files.
        let _ = crate::scaffold::project_upgrade::ProjectUpgrade::apply(&dir);
    }
    let hook = read_hook_input();
    match (event, &limit) {
        (GuardEvent::Turn, Some(limit)) => {
            guard_delivery::handle_turn(&dir, limit).await;
            return Ok(());
        }
        (GuardEvent::Read, Some(limit)) => {
            guard_delivery::handle_read(&dir, &given_dir, &hook).await;
            // Nothing is printed for a read; settling only stops the limit.
            let _ = limit.settle();
            return Ok(());
        }
        _ => {}
    }

    let mut input = hook_fields(&hook);
    input.write_path = input
        .write_path
        .as_deref()
        .and_then(|raw| relative_write_path(&[&dir, &given_dir], raw));
    input.frozen = read_frozen(&dir);
    input.workspace = workspace_declared(&dir);
    input.project_dir = Some(dir.clone());

    if needs_work_records(event, &input) {
        match crate::plan::open_native_reader(&dir) {
            Ok(Some(engines)) => {
                if let Err(error) = read_engine_state(&mut input, &engines) {
                    return conclude(event, unreadable_records(event, &error));
                }
            }
            Err(error) => {
                return conclude(event, unreadable_records(event, &error.to_string()));
            }
            Ok(None) => {
                eprintln!(
                    "magistr guard: {} does not use the magistr plan backend; allowing",
                    dir.display()
                );
                return Ok(());
            }
        }
    }
    conclude(event, evaluate(event, &input))
}

/// Act on `verdict`: an allowed event returns, with its note on stderr; a
/// blocked one exits with [`BLOCK_EXIT_CODE`] and the reason on stderr.
fn conclude(event: GuardEvent, verdict: GuardVerdict) -> eyre::Result<()> {
    match verdict {
        GuardVerdict::Allow(note) => {
            if let Some(note) = note {
                eprintln!("magistr guard: {note}");
            }
            Ok(())
        }
        GuardVerdict::Block(reason) => {
            eprintln!("magistr guard ({}): {reason}", event.hook_name());
            std::process::exit(BLOCK_EXIT_CODE)
        }
    }
}

/// Start the time limit of a delivery hook (`turn`, `read`); the gating
/// events have none. These hooks only inform, so one that runs out of time
/// allows the event: it says why on stderr and exits 0 from the limit's own
/// thread, because the work it gives up on is still running in this process
/// and a normal return would wait for it.
fn delivery_time_limit(event: GuardEvent) -> Option<TimeLimit> {
    let limit = match event {
        GuardEvent::Turn => guard_delivery::TURN_TIME_LIMIT,
        GuardEvent::Read => guard_delivery::READ_TIME_LIMIT,
        GuardEvent::Stop | GuardEvent::Commit | GuardEvent::Write => return None,
    };
    Some(TimeLimit::start(limit, move || {
        eprintln!(
            "magistr guard ({}): Magistr did not answer within {} seconds; skipped for this event",
            event.hook_name(),
            limit.as_secs()
        );
        std::process::exit(0);
    }))
}

/// The hook JSON Claude Code pipes in, or `Null` when stdin is a terminal or
/// not JSON (a manual invocation).
fn read_hook_input() -> serde_json::Value {
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return serde_json::Value::Null;
    }
    let mut raw = String::new();
    if stdin.read_to_string(&mut raw).is_err() {
        return serde_json::Value::Null;
    }
    serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null)
}

/// The fields the guard reads from the hook JSON: `stop_hook_active` (Stop),
/// `tool_input.command` (PreToolUse on Bash) and `tool_input.file_path` /
/// `notebook_path` (PreToolUse on the file-editing tools, still as given —
/// `cmd_guard` makes it project-relative). Missing fields are inert.
pub(crate) fn hook_fields(hook: &serde_json::Value) -> GuardInput {
    let tool_input = &hook["tool_input"];
    GuardInput {
        stop_hook_active: hook["stop_hook_active"].as_bool().unwrap_or(false),
        command: tool_input["command"].as_str().map(str::to_owned),
        write_path: tool_input["file_path"]
            .as_str()
            .or_else(|| tool_input["notebook_path"].as_str())
            .map(str::to_owned),
        ..GuardInput::default()
    }
}

/// `raw` (absolute, or relative to the project) as a path relative to one of
/// `roots` — the canonical project dir and the dir as the hook named it, so
/// a symlinked checkout (macOS `/tmp` → `/private/tmp`) resolves either way.
/// `None` when the file lies outside the project.
pub(crate) fn relative_write_path(roots: &[&Path], raw: &str) -> Option<String> {
    let given = Path::new(raw);
    let mut candidates: Vec<PathBuf> = Vec::new();
    for root in roots {
        let abs = normalize(&if given.is_absolute() {
            given.to_path_buf()
        } else {
            root.join(given)
        });
        // The file itself may not exist yet (Write); its parent usually does.
        if let (Some(parent), Some(name)) = (abs.parent(), abs.file_name())
            && let Ok(parent) = parent.canonicalize()
        {
            candidates.push(parent.join(name));
        }
        candidates.push(abs);
    }
    candidates.iter().find_map(|abs| {
        roots
            .iter()
            .find_map(|root| abs.strip_prefix(root).ok())
            // Spelled with `/` whatever the host separator: the frozen
            // tree's prefix and the hook's paths are written that way.
            .map(|rel| {
                rel.components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/")
            })
    })
}

/// Lexical `.`/`..` resolution, no filesystem access.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The project's frozen tree, from `.magistr/legacy-gui-ratchet.json`
/// (`{"path": "crates/magistr-gui", "files": N, "loc": M, "unlock": [...],
/// "replacement": "…"}`). No file, or an unreadable one, means nothing is
/// frozen — the guard never blocks on its own inability to read.
///
/// A declaration that lists no `unlock` words falls back to `delete` alone:
/// the one verb every freeze admits, whatever the tree is called.
pub(crate) fn read_frozen(dir: &Path) -> Option<FrozenTree> {
    let raw = std::fs::read_to_string(dir.join(RATCHET_FILE)).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let path = json["path"].as_str()?.trim_matches('/').to_owned();
    let unlock = json["unlock"]
        .as_array()
        .map(|words| {
            words
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|words| !words.is_empty())
        .unwrap_or_else(|| vec!["delete".to_owned()]);
    let replacement = json["replacement"]
        .as_str()
        .map(str::trim)
        .filter(|what| !what.is_empty())
        .map(str::to_owned);
    Some(FrozenTree {
        path,
        unlock,
        replacement,
    })
}

/// Does the project's `.mcp.json` declare a `magistr` server? Only
/// then is a workspace grep, rg, find or sed routed to it; a project without
/// workspace keeps the shell tools, and an unreadable file counts as none.
pub(crate) fn workspace_declared(dir: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(dir.join(MCP_FILE)) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .is_some_and(|json| json["mcpServers"][MAGISTR_WORKSPACE_SERVER].is_object())
}

/// Read the required owners before computing any guard decision.
fn read_engine_state(
    input: &mut GuardInput,
    engines: &magistr_engine::NativeReader,
) -> Result<(), String> {
    let run = engines.run_snapshot()?;
    let tasks = engines.plan_tasks()?;
    apply_engine_state(input, &run, &tasks);
    Ok(())
}

/// Fold validated typed records into the guard input.
pub(crate) fn apply_engine_state(
    input: &mut GuardInput,
    run: &magistr_engine::RunData,
    tasks: &[magistr_workflow::plan::domain::Task],
) {
    use magistr_workflow::run::domain::goal::GoalStatus;
    input.goal_status = run.goal().map(|goal| {
        match goal.status {
            GoalStatus::Open => "open",
            GoalStatus::Active => "active",
            GoalStatus::Finished => "finished",
            GoalStatus::Abandoned => "abandoned",
        }
        .to_owned()
    });
    input.goal_scope = run.goal().map(|goal| goal.scope.clone());
    input.steps_total = run.steps().len();
    input.checks = run
        .steps()
        .iter()
        .flat_map(|step| &step.checks)
        .map(|check| CheckSummary {
            name: check.name.clone(),
            required: check.required,
            passed: check.passed,
            verified: check.verified,
        })
        .collect();
    input.task_in_progress = input
        .goal_scope
        .as_deref()
        .and_then(|scope| scope.strip_prefix("task:"))
        .is_some_and(|id| {
            tasks.iter().any(|task| {
                task.id == id
                    && task.status == magistr_workflow::plan::domain::TaskStatus::InProgress
            })
        });
}

#[cfg(test)]
#[path = "cmd_guard.tests.rs"]
mod tests;
