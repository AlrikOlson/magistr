//! Evaluate whether a tool call should be allowed, denied, or prompted.

use super::auto_allow_rule::AutoAllowRule;
use super::classify_risk::{classify_risk, normalized_mcp_tool_name};
use super::decision_reason::DecisionReason;
use super::permission_decision::PermissionDecision;
use super::permission_profile::PermissionProfile;
use super::profile_action::ProfileAction;

/// Evaluate whether a tool call should be allowed, denied, or prompted.
///
/// Checks in order:
/// 1. Explicit auto-allow rules (from config)
/// 2. Batch approval patterns (check commands)
/// 3. Profile default for the risk level
pub fn evaluate(
    tool_name: &str,
    tool_input: &serde_json::Value,
    profile: PermissionProfile,
    auto_rules: &[AutoAllowRule],
    check_commands: &[String],
) -> PermissionDecision {
    let risk = classify_risk(tool_name, tool_input);

    // Check auto-allow rules first
    for rule in auto_rules {
        if rule.matches(tool_name, tool_input) {
            return PermissionDecision {
                tool_name: tool_name.to_string(),
                risk,
                action: ProfileAction::Allow,
                reason: DecisionReason::AutoAllowRule(rule.description.clone()),
            };
        }
    }

    // Check batch approval for check commands (never applies to MCP tools,
    // even if their payload happens to include a CommandLine field).
    if normalized_mcp_tool_name(tool_name).is_none()
        && (tool_name == "Bash"
            || tool_name == "run_command"
            || tool_input
                .get("CommandLine")
                .and_then(|v| v.as_str())
                .is_some())
        && let Some(cmd) = tool_input
            .get("command")
            .or_else(|| tool_input.get("CommandLine"))
            .and_then(|v| v.as_str())
    {
        for check_cmd in check_commands {
            if cmd.trim() == check_cmd.trim() || cmd.contains(check_cmd.as_str()) {
                return PermissionDecision {
                    tool_name: tool_name.to_string(),
                    risk,
                    action: ProfileAction::Allow,
                    reason: DecisionReason::BatchApproval(check_cmd.clone()),
                };
            }
        }
    }

    // Fall back to profile default
    let action = profile.default_action(risk);
    PermissionDecision {
        tool_name: tool_name.to_string(),
        risk,
        action,
        reason: DecisionReason::ProfileDefault,
    }
}
