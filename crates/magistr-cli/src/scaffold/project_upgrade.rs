//! Recognized one-way setup upgrades. Planning never writes; all publication
//! uses the same verified administrative writer as init and repair.
use std::{collections::HashSet, path::Path};

use super::{AdminOperation, AdminService, ChangePlan, FileAction, PlannedChange};
use crate::{
    config::ProjectSettingsUpgrade,
    error::{MagistrError, Result},
};

pub(crate) struct ProjectUpgrade;

/// The YAML plan's file before the plan words, and its current name.
const OLDER_YAML_PLAN: &str = ".magistr-roadmap.yml";
const YAML_PLAN: &str = ".magistr-plan.yml";

impl ProjectUpgrade {
    pub(crate) fn content(path: &str, before: &str) -> Result<Option<String>> {
        match path {
            ".magistr/project.json" => ProjectSettingsUpgrade::prepare(before),
            OLDER_YAML_PLAN => Ok(Some(Self::yaml_plan(before))),
            ".mcp.json" => {
                let mut doc: serde_json::Value = serde_json::from_str(before)?;
                let changed = doc
                    .get_mut("mcpServers")
                    .and_then(|servers| servers.get_mut("magistr"))
                    .is_some_and(Self::connection);
                Ok(changed.then(|| {
                    format!(
                        "{}\n",
                        serde_json::to_string_pretty(&doc).expect("JSON value")
                    )
                }))
            }
            ".codex/config.toml" => {
                let mut doc = super::codex_config::CodexConfig::parse(before)?;
                let Some(server) = doc
                    .get_mut("mcp_servers")
                    .and_then(|v| v.get_mut("magistr"))
                else {
                    return Ok(None);
                };
                if server.get("url").is_some() {
                    return Ok(None);
                }
                let command = server
                    .get("command")
                    .and_then(toml_edit::Item::as_str)
                    .unwrap_or("");
                let Some(args) = server.get("args").and_then(toml_edit::Item::as_array) else {
                    return Ok(None);
                };
                let args: Option<Vec<String>> =
                    args.iter().map(|v| v.as_str().map(str::to_owned)).collect();
                let Some(args) = args.and_then(|args| Self::arguments(command, &args)) else {
                    return Ok(None);
                };
                server["args"] = toml_edit::value(args.into_iter().collect::<toml_edit::Array>());
                Ok(Some(doc.to_string()))
            }
            ".claude/settings.json" => Self::claude_settings(before),
            ".claude/hooks/magistr-guard.sh" => Ok(Self::hook_guard(before)),
            _ => Ok(None),
        }
    }

    /// The YAML plan in the plan words: phase statuses `pending` and
    /// `blocked` become `to_do` and `waiting`. A line rewrite keeps the
    /// author's comments, order and formatting.
    fn yaml_plan(before: &str) -> String {
        before
            .split_inclusive('\n')
            .map(|line| {
                let body = line.trim_end_matches(['\n', '\r']);
                let ending = &line[body.len()..];
                let Some((key, value)) = body.split_once(':') else {
                    return line.to_owned();
                };
                if key.trim() != "status" {
                    return line.to_owned();
                }
                let renamed = match value.trim() {
                    "pending" => "to_do",
                    "blocked" => "waiting",
                    _ => return line.to_owned(),
                };
                format!("{key}: {renamed}{ending}")
            })
            .collect()
    }

    pub(crate) fn connection(entry: &mut serde_json::Value) -> bool {
        if entry.get("url").is_some() {
            return false;
        }
        let command = entry["command"].as_str().unwrap_or("");
        let Some(args) = entry["args"].as_array() else {
            return false;
        };
        let args: Option<Vec<String>> =
            args.iter().map(|v| v.as_str().map(str::to_owned)).collect();
        let Some(args) = args.and_then(|args| Self::arguments(command, &args)) else {
            return false;
        };
        entry["args"] = serde_json::json!(args);
        true
    }

    fn arguments(command: &str, args: &[String]) -> Option<Vec<String>> {
        let name = Path::new(command).file_name()?.to_str()?;
        let offset = match name {
            "magistr" => 0,
            "npx"
                if args.len() == 7
                    && args[0] == "--yes"
                    && args[1] == "--package"
                    && args[2].starts_with("magistr@")
                    && args[3] == "magistr" =>
            {
                4
            }
            _ => return None,
        };
        if !matches!(&args[offset..], [verb, target, _] if verb == "mcp-launch" && target == "magistr")
        {
            return None;
        }
        let mut upgraded = args.to_vec();
        upgraded[offset] = "mcp".into();
        upgraded[offset + 1] = "--dir".into();
        Some(upgraded)
    }

    fn claude_settings(before: &str) -> Result<Option<String>> {
        if !before.contains("magistr-guard.sh") || before.contains("{{mcp_permissions}}") {
            return Ok(None);
        }
        let mut doc: serde_json::Value = serde_json::from_str(before)?;
        let Some(hooks) = doc
            .get_mut("hooks")
            .and_then(serde_json::Value::as_object_mut)
        else {
            return Ok(None);
        };
        let Some(prefix) = find_guard_hook_prefix(hooks) else {
            return Ok(None);
        };
        let mut changed = false;
        if ensure_user_prompt_submit_hook(hooks, &prefix)? {
            changed = true;
        }
        if ensure_post_tool_use_read_hook(hooks, &prefix)? {
            changed = true;
        }
        Ok(changed.then(|| {
            format!(
                "{}\n",
                serde_json::to_string_pretty(&doc).expect("JSON value")
            )
        }))
    }

    fn hook_guard(before: &str) -> Option<String> {
        let latest = super::hook_guard_source().replace("\r\n", "\n");
        let normalized = before.replace("\r\n", "\n");
        if normalized == latest {
            return None;
        }
        let recognized = normalized.starts_with("#!/bin/sh")
            && normalized.contains("# magistr guard hook")
            && normalized.contains("\"$bin\" guard \"$event\"");
        recognized.then_some(latest)
    }

    pub(crate) fn plan(root: &Path) -> Result<ChangePlan> {
        let mut plan = ChangePlan::new(AdminOperation::Repair);
        for path in [
            ".magistr/project.json",
            ".mcp.json",
            ".codex/config.toml",
            ".claude/settings.json",
            ".claude/hooks/magistr-guard.sh",
        ] {
            let before = super::read_target(root, path)
                .map_err(|e| MagistrError::Config(format!("{path}: {e}")))?;
            if let Some(before) = before
                && let Some(after) = Self::content(path, &before)?
            {
                plan.files
                    .push(PlannedChange::merged(path, Some(before), after));
            }
        }
        if let Some(after) = magistr_workspace::config::WorkspaceConfigUpgrade::preview(root)
            .map_err(|e| MagistrError::io(root.join("workbench.toml"), e))?
        {
            let before = super::read_target(root, ".magistr/workspace.toml")
                .map_err(|e| MagistrError::Config(e.to_string()))?;
            if before.as_deref() != Some(&after) {
                plan.files.push(PlannedChange::merged(
                    ".magistr/workspace.toml",
                    before,
                    after,
                ));
            }
        }
        Self::include_yaml_plan(root, &mut plan)?;
        super::project_identity_upgrade::ProjectIdentityUpgrade::include(root, &mut plan)?;
        Ok(plan)
    }

    /// Move a YAML plan saved before the plan words to its current file. The
    /// administrative writer keeps the original under the upgrade backups
    /// before removing it; a current file already in place is never replaced.
    fn include_yaml_plan(root: &Path, plan: &mut ChangePlan) -> Result<()> {
        let read = |path: &str| {
            super::read_target(root, path).map_err(|e| MagistrError::Config(format!("{path}: {e}")))
        };
        let Some(before) = read(OLDER_YAML_PLAN)? else {
            return Ok(());
        };
        let after = Self::yaml_plan(&before);
        match read(YAML_PLAN)? {
            Some(current) if current != after => {
                return Err(MagistrError::Config(format!(
                    "Both {OLDER_YAML_PLAN} and {YAML_PLAN} exist. Keep the plan you want in {YAML_PLAN}, remove the other, and retry; neither was changed."
                )));
            }
            Some(_) => {}
            None => plan
                .files
                .push(PlannedChange::merged(YAML_PLAN, None, after)),
        }
        plan.files.push(PlannedChange::removal(
            OLDER_YAML_PLAN,
            before,
            super::Ownership::User,
        ));
        Ok(())
    }

    /// Fold known conversions into the full setup preview without replacing the
    /// rest of its generated content or touching a customized transport.
    pub(crate) fn include(root: &Path, plan: &mut ChangePlan) -> Result<()> {
        for upgrade in Self::plan(root)?.files {
            if let Some(change) = plan.files.iter_mut().find(|c| c.path == upgrade.path) {
                if matches!(change.action, FileAction::Preserved | FileAction::Unchanged) {
                    *change = upgrade;
                } else if let Some(after) = Self::content(&change.path, &change.new_content)? {
                    *change =
                        PlannedChange::merged(&change.path, change.existing_content.clone(), after);
                }
            } else {
                plan.files.push(upgrade);
            }
        }
        super::project_identity_upgrade::ProjectIdentityUpgrade::include(root, plan)?;
        plan.files
            .sort_by_key(|change| change.path != magistr_engine::native::WorkflowUpgrade::REQUEST);
        Ok(())
    }

    pub(crate) fn apply(root: &Path) -> Result<()> {
        let plan = Self::plan(root)?;
        if plan.files.is_empty() {
            return Ok(());
        }
        let mut service = AdminService::open(root, plan.operation, HashSet::<String>::new());
        for change in &plan.files {
            if service.execute(change).outcome.is_failed() {
                break;
            }
        }
        match service.finish().partial_error() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

fn find_guard_hook_prefix(hooks: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    for entries in hooks.values() {
        let Some(groups) = entries.as_array() else {
            continue;
        };
        for group in groups {
            let Some(items) = group.get("hooks").and_then(serde_json::Value::as_array) else {
                continue;
            };
            for hook in items {
                let is_command = hook
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    .is_none_or(|kind| kind == "command");
                if !is_command {
                    continue;
                }
                let Some(command) = hook.get("command").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                if let Some(prefix) = guard_script_prefix(command) {
                    return Some(prefix.to_owned());
                }
            }
        }
    }
    None
}

fn guard_script_prefix(command: &str) -> Option<&str> {
    let needle = "magistr-guard.sh";
    let idx = command.find(needle)?;
    let end = idx + needle.len();
    let before_ok = idx == 0
        || matches!(
            command.as_bytes()[idx - 1],
            b'/' | b'\\' | b' ' | b'\t' | b'"' | b'\''
        );
    let after = &command[end..];
    if !before_ok {
        return None;
    }
    if after.is_empty() || after.starts_with(char::is_whitespace) {
        return Some(&command[..end]);
    }
    if (after.starts_with('"') || after.starts_with('\''))
        && (after.len() == 1 || after[1..].starts_with(char::is_whitespace))
    {
        return Some(&command[..end + 1]);
    }
    None
}

fn is_guard_event_command(hook: &serde_json::Value, event: &str) -> bool {
    let is_command = hook
        .get("type")
        .and_then(serde_json::Value::as_str)
        .is_none_or(|kind| kind == "command");
    if !is_command {
        return false;
    }
    let Some(command) = hook.get("command").and_then(serde_json::Value::as_str) else {
        return false;
    };
    let trimmed = command.trim_end();
    trimmed.ends_with(&format!("magistr-guard.sh {event}"))
        || trimmed.ends_with(&format!("magistr-guard.sh\" {event}"))
        || trimmed.ends_with(&format!("magistr-guard.sh' {event}"))
}

fn hook_group_array_mut<'a>(
    hooks: &'a mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<&'a mut Vec<serde_json::Value>> {
    let entry = hooks
        .entry(key)
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    if entry.is_null() {
        *entry = serde_json::Value::Array(Vec::new());
    }
    entry.as_array_mut().ok_or_else(|| {
        MagistrError::Config(format!(
            "Expected hooks.{key} in .claude/settings.json to be an array"
        ))
    })
}

fn ensure_user_prompt_submit_hook(
    hooks: &mut serde_json::Map<String, serde_json::Value>,
    prefix: &str,
) -> Result<bool> {
    let present = hooks
        .get("UserPromptSubmit")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|groups| {
            groups.iter().any(|group| {
                group
                    .get("hooks")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|items| items.iter().any(|h| is_guard_event_command(h, "turn")))
            })
        });
    if present {
        return Ok(false);
    }
    let groups = hook_group_array_mut(hooks, "UserPromptSubmit")?;
    groups.push(serde_json::json!({
        "hooks": [
            {
                "type": "command",
                "command": format!("{prefix} turn"),
                "timeout": 15,
            }
        ]
    }));
    Ok(true)
}

fn matcher_covers_read(matcher: Option<&str>) -> bool {
    matcher.is_some_and(|m| m == "Read" || m.split('|').any(|part| part.trim() == "Read"))
}

fn ensure_post_tool_use_read_hook(
    hooks: &mut serde_json::Map<String, serde_json::Value>,
    prefix: &str,
) -> Result<bool> {
    let present = hooks
        .get("PostToolUse")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|groups| {
            groups.iter().any(|group| {
                matcher_covers_read(group.get("matcher").and_then(serde_json::Value::as_str))
                    && group
                        .get("hooks")
                        .and_then(serde_json::Value::as_array)
                        .is_some_and(|items| {
                            items.iter().any(|h| is_guard_event_command(h, "read"))
                        })
            })
        });
    if present {
        return Ok(false);
    }
    let groups = hook_group_array_mut(hooks, "PostToolUse")?;
    groups.push(serde_json::json!({
        "matcher": "Read",
        "hooks": [
            {
                "type": "command",
                "command": format!("{prefix} read"),
                "timeout": 15,
            }
        ]
    }));
    Ok(true)
}

#[cfg(test)]
#[path = "project_upgrade.tests.rs"]
mod tests;
