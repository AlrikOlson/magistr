//! Antigravity project plugin emitter under `.agents/plugins/magistr/`.
//!
//! Emits the plugin manifest (`plugin.json`), the MCP server connection
//! (`mcp_config.json`) with eager direct tools and a timeout matching the
//! project's verification budget, always-on rules, and Antigravity-adapted
//! workflow skills.

use std::collections::HashMap;

use magistr_engine::native::CheckOptions;

use crate::mcp_target::McpTarget;

use super::STATIC_WORKFLOW;
use super::conventions::resolve_conventions;
use super::emitters::AgentEmitter;
use super::tool_guide;
use super::workflow_skills::WorkflowSkills;
use super::{ScaffoldFile, UpdatePolicy};

pub(crate) struct AntigravityEmitter;

impl AgentEmitter for AntigravityEmitter {
    fn id(&self) -> &'static str {
        "antigravity"
    }

    fn name(&self) -> &'static str {
        "Antigravity"
    }

    fn files(&self, vars: &HashMap<String, String>) -> Vec<ScaffoldFile> {
        let conventions = resolve_conventions(vars).full_document();
        let tools = tool_guide::build_tool_guide();

        let mut files = vec![
            ScaffoldFile {
                path: ".agents/plugins/magistr/plugin.json",
                content: plugin_manifest_json(),
                policy: UpdatePolicy::PreserveCustomized,
            },
            ScaffoldFile {
                path: ".agents/plugins/magistr/mcp_config.json",
                content: mcp_config_json(vars),
                policy: UpdatePolicy::PreserveCustomized,
            },
            ScaffoldFile {
                path: ".agents/plugins/magistr/rules/workflow.md",
                content: always_on_rule(STATIC_WORKFLOW),
                policy: UpdatePolicy::PreserveCustomized,
            },
            ScaffoldFile {
                path: ".agents/plugins/magistr/rules/conventions.md",
                content: always_on_rule(&conventions),
                policy: UpdatePolicy::PreserveCustomized,
            },
            ScaffoldFile {
                path: ".agents/plugins/magistr/rules/tools.md",
                content: always_on_rule(&tools),
                policy: UpdatePolicy::PreserveCustomized,
            },
        ];
        files.extend(WorkflowSkills::antigravity_files());
        files
    }

    fn removable_paths(&self) -> Vec<&'static str> {
        self.files(&HashMap::new())
            .into_iter()
            .map(|file| file.path)
            .collect()
    }
}

fn plugin_manifest_json() -> String {
    let manifest = serde_json::json!({
        "name": "magistr",
        "displayName": "Magistr",
        "description": "Plan, workflow, verification and verified source tools for coding agents.",
        "version": env!("CARGO_PKG_VERSION"),
    });
    format!(
        "{}\n",
        serde_json::to_string_pretty(&manifest).expect("serialize Antigravity plugin manifest")
    )
}

fn mcp_config_json(vars: &HashMap<String, String>) -> String {
    let root = vars.get("project_root").map_or(".", String::as_str);
    let mut eager_tools = serde_json::Map::new();
    for name in crate::unified_mcp::DIRECT
        .iter()
        .map(|(_, public, _)| *public)
        .chain(["discover", "execute"])
    {
        eager_tools.insert(name.to_owned(), serde_json::json!({ "eager": true }));
    }

    let config = serde_json::json!({
        "mcpServers": {
            "magistr": {
                "command": McpTarget.command(),
                "args": McpTarget.args(root),
                "timeoutSeconds": mcp_timeout_secs(vars),
                "tools": eager_tools,
            }
        }
    });
    format!(
        "{}\n",
        serde_json::to_string_pretty(&config).expect("serialize Antigravity MCP config")
    )
}

fn mcp_timeout_secs(vars: &HashMap<String, String>) -> u64 {
    vars.get("mcp_timeout_secs")
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0)
        .max(CheckOptions::DEFAULT_TIMEOUT_SECS)
}

fn always_on_rule(body: &str) -> String {
    format!("---\ntrigger: always_on\n---\n\n{body}")
}

/// Workspace-relative paths of sibling plugins under `.agents/plugins/` that
/// also launch `magistr mcp`, which would cause Antigravity to start a duplicate
/// Magistr MCP server alongside `.agents/plugins/magistr/`.
#[must_use]
pub(crate) fn duplicate_magistr_plugins(dir: &std::path::Path) -> Vec<String> {
    let plugins_dir = dir.join(".agents/plugins");
    let Ok(entries) = std::fs::read_dir(&plugins_dir) else {
        return Vec::new();
    };
    let mut duplicates = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == "magistr" || !path.is_dir() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(path.join("mcp_config.json")) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        if doc
            .get("mcpServers")
            .and_then(serde_json::Value::as_object)
            .is_some_and(|servers| servers.values().any(launches_magistr_mcp))
        {
            duplicates.push(format!(".agents/plugins/{name}"));
        }
    }
    duplicates.sort();
    duplicates
}

fn launches_magistr_mcp(server: &serde_json::Value) -> bool {
    let Some(args) = server.get("args").and_then(serde_json::Value::as_array) else {
        return false;
    };
    let arg_strs: Vec<&str> = args.iter().filter_map(serde_json::Value::as_str).collect();
    if !arg_strs.contains(&"mcp") {
        return false;
    }
    let Some(cmd) = server.get("command").and_then(serde_json::Value::as_str) else {
        return false;
    };
    let bin = std::path::Path::new(cmd)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(cmd);
    let is_magistr_bin =
        bin.eq_ignore_ascii_case("magistr") || bin.eq_ignore_ascii_case("magistr.exe");
    let is_npx_magistr = (bin.eq_ignore_ascii_case("npx") || bin.eq_ignore_ascii_case("npx.cmd"))
        && arg_strs.contains(&"magistr");
    is_magistr_bin || is_npx_magistr
}

/// User-facing warning for duplicate Magistr plugins found under `.agents/plugins/`.
#[must_use]
pub(crate) fn duplicate_plugins_warning(duplicates: &[String]) -> String {
    format!(
        "Duplicate Magistr plugin(s) found ({}) — remove them so Antigravity does not start two Magistr MCP servers.",
        duplicates.join(", ")
    )
}

/// The `magistr doctor` row checking `.agents/plugins/magistr/` validity and
/// warning on duplicate Magistr plugins in `.agents/plugins/`.
#[must_use]
pub(crate) fn doctor_check(dir: &std::path::Path) -> magistr_core::detection::lint::DoctorCheck {
    use magistr_core::detection::lint::{CheckStatus, DoctorCheck};

    let description = "Antigravity workspace plugin (.agents/plugins/magistr/)".to_owned();
    for rel in [
        ".agents/plugins/magistr/plugin.json",
        ".agents/plugins/magistr/mcp_config.json",
    ] {
        let full = dir.join(rel);
        let raw = match std::fs::read_to_string(&full) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return DoctorCheck {
                    name: "antigravity-plugin",
                    description,
                    status: CheckStatus::Fail,
                    detail: Some(format!(
                        "Missing `{rel}`. Run `magistr init --agent antigravity` or `magistr repair`."
                    )),
                };
            }
            Err(error) => {
                return DoctorCheck {
                    name: "antigravity-plugin",
                    description,
                    status: CheckStatus::Fail,
                    detail: Some(format!("Cannot read `{rel}`: {error}")),
                };
            }
        };
        match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(value) if value.is_object() => {}
            Ok(_) => {
                return DoctorCheck {
                    name: "antigravity-plugin",
                    description,
                    status: CheckStatus::Fail,
                    detail: Some(format!("`{rel}` must be a JSON object.")),
                };
            }
            Err(error) => {
                return DoctorCheck {
                    name: "antigravity-plugin",
                    description,
                    status: CheckStatus::Fail,
                    detail: Some(format!("`{rel}` is not valid JSON: {error}")),
                };
            }
        }
    }

    let duplicates = duplicate_magistr_plugins(dir);
    if !duplicates.is_empty() {
        return DoctorCheck {
            name: "antigravity-plugin",
            description,
            status: CheckStatus::Warn,
            detail: Some(duplicate_plugins_warning(&duplicates)),
        };
    }

    DoctorCheck {
        name: "antigravity-plugin",
        description,
        status: CheckStatus::Pass,
        detail: None,
    }
}

#[cfg(test)]
#[path = "antigravity_emitter.tests.rs"]
mod tests;
