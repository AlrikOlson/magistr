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

#[cfg(test)]
#[path = "antigravity_emitter.tests.rs"]
mod tests;
