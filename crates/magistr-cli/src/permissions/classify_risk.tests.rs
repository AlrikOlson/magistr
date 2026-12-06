use super::*;

#[test]
fn incomplete_shell_input_has_unknown_risk() {
    for input in [
        serde_json::Value::Null,
        serde_json::json!({}),
        serde_json::json!("git status"),
        serde_json::json!({"command": null}),
        serde_json::json!({"command": false}),
        serde_json::json!({"command": 42}),
        serde_json::json!({"command": ["git", "status"]}),
        serde_json::json!({"command": {"command": "git status"}}),
        serde_json::json!({"command": ""}),
        serde_json::json!({"command": " \t\r\n"}),
        serde_json::json!({"command": "\u{2003}\u{00a0}"}),
    ] {
        assert_eq!(classify_risk("Bash", &input), RiskLevel::High, "{input}");
    }
}

#[test]
fn antigravity_tools_and_single_underscore_mcp_have_expected_risk() {
    for low in ["read_file", "search_web", "list_resources", "read_resource"] {
        assert_eq!(classify_risk(low, &serde_json::json!({})), RiskLevel::Low);
    }
    for medium in ["write_file", "edit_file", "mcp_magistr_read"] {
        assert_eq!(
            classify_risk(medium, &serde_json::json!({})),
            RiskLevel::Medium
        );
    }
    assert_eq!(
        classify_risk(
            "run_command",
            &serde_json::json!({"CommandLine": "git status"})
        ),
        RiskLevel::Low
    );
    assert_eq!(
        classify_risk(
            "run_command",
            &serde_json::json!({"CommandLine": "custom-tool --arg"})
        ),
        RiskLevel::Medium
    );
    assert_eq!(
        classify_risk(
            "run_command",
            &serde_json::json!({"CommandLine": "rm -rf /tmp/x"})
        ),
        RiskLevel::High
    );
    assert_eq!(
        classify_risk("run_command", &serde_json::json!({"CommandLine": "  "})),
        RiskLevel::High
    );
}

#[test]
fn run_prefixed_mcp_titles_and_command_line_titles_classify_correctly() {
    assert_eq!(
        normalized_mcp_tool_name("Run mcp_magistr_read"),
        Some("mcp_magistr_read")
    );
    assert_eq!(
        normalized_mcp_tool_name("run MCP__magistr__edit"),
        Some("MCP__magistr__edit")
    );
    assert_eq!(normalized_mcp_tool_name("Run tests"), None);
    assert_eq!(
        magistr_mcp_public_tool("Run mcp_magistr_read").as_deref(),
        Some("read")
    );
    assert_eq!(
        magistr_mcp_public_tool("Run mcp_magistr_magistr_write").as_deref(),
        Some("write")
    );
    assert_eq!(
        magistr_mcp_public_tool("mcp__magistr__edit").as_deref(),
        Some("edit")
    );
    assert_eq!(magistr_mcp_public_tool("Run mcp_other_read"), None);

    for title in [
        "Run mcp_magistr_read",
        "Run mcp_magistr_edit",
        "Run mcp_other_search",
    ] {
        assert_eq!(
            classify_risk(title, &serde_json::json!({})),
            RiskLevel::Medium,
            "{title}"
        );
    }

    assert_eq!(
        classify_risk("Run tests", &serde_json::json!({})),
        RiskLevel::High
    );
    assert_eq!(
        classify_risk("echo hi", &serde_json::json!({"CommandLine": "echo hi"})),
        RiskLevel::Low
    );
    assert_eq!(
        classify_risk("rm -rf /", &serde_json::json!({"CommandLine": "rm -rf /"})),
        RiskLevel::High
    );

    for title in ["Run mcp_other_exec", "mcp_other_exec"] {
        for input in [
            serde_json::json!({"CommandLine": "echo hi"}),
            serde_json::json!({"CommandLine": "cargo test"}),
        ] {
            assert_eq!(
                classify_risk(title, &input),
                RiskLevel::Medium,
                "MCP tool {title} with CommandLine {input} must stay Medium"
            );
        }
    }
}
