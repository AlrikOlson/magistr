use super::*;
use crate::agent::permission_request::permission_request as policy_request;
use crate::permissions::PermissionProfile;

use magistr_acp::AcpPermissionRequest;

fn request(name: &str, input: serde_json::Value) -> AcpPermissionRequest {
    let (response_tx, _) = tokio::sync::oneshot::channel();
    AcpPermissionRequest {
        tool_call_id: "test".into(),
        tool_title: name.into(),
        tool_input: input,
        tool_kind: None,
        options: vec![],
        response_tx,
    }
}

#[test]
fn plan_purpose_is_a_ceiling_even_under_yolo() {
    let mut policy = PlanPolicy::new(
        SessionPermissionPolicy::new(PermissionProfile::Yolo, vec![], vec![], vec![], true)
            .audit_to(None),
    );
    for name in [
        "mcp__magistr__plan_start_task",
        "mcp__magistr__start_step",
        "Bash",
        "Write",
        "mcp__workspace_mcp__edit",
        "mcp__magistr__plan_export",
    ] {
        assert_eq!(
            policy.decide(&policy_request(&request(name, serde_json::json!({})))),
            PolicyDecision::Deny
        );
    }
    for name in [
        "mcp__magistr__execute",
        "mcp__magistr__discover",
        "mcp__magistr__read",
    ] {
        assert_eq!(
            policy.decide(&policy_request(&request(name, serde_json::json!({})))),
            PolicyDecision::Allow
        );
    }
    // Each composed effect is checked by the purpose-bound MCP connection.
}

#[test]
fn plan_purpose_permits_antigravity_read_and_magistr_plan_tools_only() {
    let mut policy = PlanPolicy::new(
        SessionPermissionPolicy::new(PermissionProfile::Yolo, vec![], vec![], vec![], true)
            .audit_to(None),
    );
    for name in [
        "Run mcp_magistr_read",
        "Run mcp_magistr_read: Cargo.toml",
        "Run mcp_magistr_context",
        "Run mcp_magistr_execute",
        "Run mcp_magistr_discover",
        "Run mcp_magistr_search",
        "mcp_magistr_read",
        "read_file",
        "read_file: Cargo.toml",
        "search_web",
        "list_resources",
        "read_resource",
    ] {
        let req = policy_request(&request(name, serde_json::json!({})));
        assert!(PlanPolicy::permitted(&req), "expected permitted for {name}");
        assert_eq!(policy.decide(&req), PolicyDecision::Allow, "{name}");
    }

    for name in [
        "Run mcp_magistr_edit",
        "Run mcp_magistr_write",
        "edit_file",
        "write_file",
        "run_command",
        "Run mcp_other_read",
        "mcp__other__read",
    ] {
        let req = policy_request(&request(name, serde_json::json!({})));
        assert!(!PlanPolicy::permitted(&req), "expected denied for {name}");
        assert_eq!(policy.decide(&req), PolicyDecision::Deny, "{name}");
    }
}

#[test]
fn planning_keeps_the_project_model_policy() {
    let governance = magistr_engine::policy::GovernancePolicy {
        approved_models: vec!["approved".into()],
        ..Default::default()
    };
    let inner =
        SessionPermissionPolicy::new(PermissionProfile::Standard, vec![], vec![], vec![], false)
            .governed_by(governance.compile());
    let mut policy = PlanPolicy::new(inner);
    assert!(!policy.can_use_model("unapproved"));
    policy.model_changed(Some("approved".into()));
    assert!(policy.can_use_model("approved"));
}
