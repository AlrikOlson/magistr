//! Risk classification for tool calls.

use super::high_risk_bash_patterns::HIGH_RISK_BASH_PATTERNS;
use super::risk_level::RiskLevel;

/// Known low-risk (read-only) tool names.
const LOW_RISK_TOOLS: &[&str] = &[
    "Read",
    "read_file",
    "Glob",
    "Grep",
    "WebSearch",
    "search_web",
    "WebFetch",
    "ListMcpResourcesTool",
    "list_resources",
    "ReadMcpResourceTool",
    "read_resource",
    "TodoRead",
];

/// Known medium-risk (file modification) tool names.
const MEDIUM_RISK_TOOLS: &[&str] = &[
    "Write",
    "write_file",
    "Edit",
    "edit_file",
    "NotebookEdit",
    "TodoWrite",
];

/// Classify the risk level of a tool call.
///
/// Uses the tool name and input parameters to determine risk.
/// Shell commands are further analyzed for destructive patterns.
pub fn classify_risk(tool_name: &str, tool_input: &serde_json::Value) -> RiskLevel {
    // Check for known low-risk tools
    if LOW_RISK_TOOLS.contains(&tool_name) {
        return RiskLevel::Low;
    }

    // Check for known medium-risk tools
    if MEDIUM_RISK_TOOLS.contains(&tool_name) {
        return RiskLevel::Medium;
    }

    // MCP tools — default to medium (they can do arbitrary things), checked before
    // CommandLine inspection so an MCP call carrying a CommandLine field cannot
    // be downgraded to shell low-risk.
    if normalized_mcp_tool_name(tool_name).is_some() {
        return RiskLevel::Medium;
    }

    // Shell commands need deeper analysis
    if tool_name == "Bash"
        || tool_name == "run_command"
        || tool_input
            .get("CommandLine")
            .and_then(serde_json::Value::as_str)
            .is_some()
    {
        return classify_bash_risk(tool_input);
    }

    // Unknown tools — default to high (be conservative)
    RiskLevel::High
}

/// Strip an optional `"Run "` prefix when the remainder names an MCP tool.
pub(crate) fn normalized_mcp_tool_name(title: &str) -> Option<&str> {
    let candidate = if title
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("run "))
    {
        title.get(4..)?
    } else {
        title
    };
    candidate
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("mcp_"))
        .then_some(candidate)
}

/// Extract the public Magistr tool name from a raw or `"Run "`-prefixed MCP title.
pub(crate) fn magistr_mcp_public_tool(title: &str) -> Option<String> {
    let normalized = normalized_mcp_tool_name(title)?.to_ascii_lowercase();
    let tool_name = normalized
        .strip_prefix("mcp__magistr__")
        .or_else(|| normalized.strip_prefix("mcp_magistr_magistr_"))
        .or_else(|| normalized.strip_prefix("mcp_magistr_"))?;
    Some(tool_name.to_owned())
}

/// Classify risk for a shell tool call based on the command content.
fn classify_bash_risk(tool_input: &serde_json::Value) -> RiskLevel {
    let Some(command) = tool_input
        .get("command")
        .or_else(|| tool_input.get("CommandLine"))
        .and_then(serde_json::Value::as_str)
        .filter(|command| !command.trim().is_empty())
    else {
        // Unknown effects cannot establish read-only or reversible behavior.
        return RiskLevel::High;
    };

    // Check for high-risk patterns
    for pattern in HIGH_RISK_BASH_PATTERNS {
        if command.contains(pattern) {
            return RiskLevel::High;
        }
    }

    // Common safe commands → low risk
    let safe_prefixes = [
        "ls",
        "cat",
        "echo",
        "pwd",
        "which",
        "whoami",
        "date",
        "env",
        "printenv",
        "head",
        "tail",
        "wc",
        "sort",
        "uniq",
        "grep",
        "find",
        "tree",
        "file",
        "stat",
        "du",
        "df",
        "git status",
        "git log",
        "git diff",
        "git show",
        "git branch",
        "cargo check",
        "cargo test",
        "cargo clippy",
        "cargo build",
        "cargo fmt",
        "npm test",
        "npm run",
        "npx ",
        "node ",
        "python -m pytest",
        "pytest",
        "ruff",
        "mypy",
        "go test",
        "go build",
        "go vet",
    ];

    for prefix in &safe_prefixes {
        if command.starts_with(prefix) {
            return RiskLevel::Low;
        }
    }

    // Default: medium risk for unknown bash commands
    RiskLevel::Medium
}

#[cfg(test)]
#[path = "classify_risk.tests.rs"]
mod tests;
