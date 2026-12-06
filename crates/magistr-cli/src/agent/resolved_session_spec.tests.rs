use super::*;
use crate::agent::permission_request::permission_request as policy_request;
use crate::agent::{AuthMethod, PermissionMode};
use crate::in_env as env_test;
use magistr_application::sessions::PolicyDecision;
use magistr_engine::policy::GovernancePolicy;

fn runtime(provider: &str) -> AgentRuntime {
    AgentRuntime {
        path: "never-spawned".into(),
        args: Vec::new(),
        auth: AuthMethod::Implicit,
        provider: provider.into(),
    }
}

#[test]
fn snapshots_keep_provider_model_mcp_and_policy_after_configuration_changes() {
    let dir = tempfile::tempdir().expect("project");
    std::fs::create_dir(dir.path().join(".claude")).expect("permissions directory");
    let permission_path = dir.path().join(".claude/permissions.toml");
    std::fs::write(&permission_path, "profile = 'yolo'\n").expect("initial policy");
    let mcp_path = dir.path().join(".mcp.json");
    std::fs::write(
        &mcp_path,
        r#"{"mcpServers":{"original":{"command":"original-server"}}}"#,
    )
    .expect("MCP");
    let mut defaults = UserConfig::default();
    defaults.session.default_provider = Some("claude".into());
    defaults.models.claude = Some("first-model".into());
    let spec = ResolvedSessionSpec::resolve_with_runtime(
        AgentConfig::new("original prompt", dir.path()),
        &defaults,
        runtime("claude"),
    )
    .expect("resolve");
    defaults.session.default_provider = Some("copilot".into());
    defaults.models.claude = Some("changed-model".into());
    std::fs::write(&permission_path, "profile = 'cautious'\n").expect("changed policy");
    std::fs::write(
        &mcp_path,
        r#"{"mcpServers":{"changed":{"command":"changed-server"}}}"#,
    )
    .expect("changed MCP");
    assert_eq!(spec.runtime().provider_id(), "claude");
    assert_eq!(spec.model(), Some("first-model"));
    assert_eq!(spec.prompt(), "original prompt");
    assert_eq!(
        spec.cwd(),
        dir.path().canonicalize().expect("canonical root")
    );
    assert_eq!(spec.permission_profile(), PermissionProfile::Yolo);
    assert_eq!(spec.provenance()["model"], SessionConfigSource::UserDefault);
    assert!(
        matches!(&spec.mcp_servers()[0], McpServer::Stdio(server) if server.name == "original")
    );
    let (mut policy, handling) = spec.into_session_policy();
    assert_eq!(handling, NoninteractivePolicy::Refuse);
    let (response_tx, _) = tokio::sync::oneshot::channel();
    let request = magistr_acp::AcpPermissionRequest {
        tool_call_id: "write".into(),
        tool_title: "Write".into(),
        tool_input: serde_json::json!({"file_path": dir.path().join("ordinary.txt")}),
        tool_kind: None,
        options: Vec::new(),
        response_tx,
    };
    assert_eq!(
        policy.decide(&policy_request(&request)),
        PolicyDecision::Allow,
        "running policy retains its resolved profile"
    );
    let next = ResolvedSessionSpec::resolve_with_runtime(
        AgentConfig::new("next", dir.path()),
        &defaults,
        runtime("copilot"),
    )
    .expect("next session");
    assert_eq!(next.permission_profile(), PermissionProfile::Cautious);
    assert!(
        next.model().is_none(),
        "Claude model defaults never cross providers"
    );
}

#[test]
fn inherited_models_pass_through_project_governance_before_launch() {
    let dir = tempfile::tempdir().expect("project");
    let identity = crate::people::Identity::resolve(
        dir.path(),
        &crate::config::inputs::ProjectInputs::from_lookup(dir.path(), |_| None),
    );
    let mut team = crate::people::PeopleConfig::new_with_owner(&identity);
    team.policy = GovernancePolicy {
        approved_models: vec!["approved".into()],
        ..GovernancePolicy::default()
    };
    team.save(dir.path()).expect("governance");
    let mut defaults = UserConfig::default();
    defaults.models.claude = Some("unapproved-default".into());
    let result = ResolvedSessionSpec::resolve_with_runtime(
        AgentConfig::new("hello", dir.path()),
        &defaults,
        runtime("claude"),
    );
    assert!(
        result.is_err(),
        "defaulted models must be governed like explicit models"
    );
    assert!(
        result
            .err()
            .expect("refusal")
            .to_string()
            .contains("unapproved-default")
    );
}

#[test]
fn explicit_choices_win_and_resume_keeps_runtime_model_without_an_override() {
    let dir = tempfile::tempdir().expect("project");
    let mut defaults = UserConfig::default();
    defaults.models.claude = Some("default-model".into());
    let explicit = ResolvedSessionSpec::resolve_with_runtime(
        AgentConfig::new("hello", dir.path())
            .provider("claude")
            .model("explicit")
            .effort("high"),
        &defaults,
        runtime("claude"),
    )
    .expect("explicit spec");
    assert_eq!(explicit.model(), Some("explicit"));
    assert_eq!(explicit.effort(), Some("high"));
    assert_eq!(
        explicit.provenance()["model"],
        SessionConfigSource::Explicit
    );
    let resumed = ResolvedSessionSpec::resolve_with_runtime(
        AgentConfig::new("continue", dir.path()).resume("retained-history"),
        &defaults,
        runtime("claude"),
    )
    .expect("resume");
    assert!(resumed.model().is_none());
    assert_eq!(
        resumed.provenance()["model"],
        SessionConfigSource::RuntimeResume
    );
    assert!(
        matches!(resumed.session_mode(), AcpSessionMode::Load { session_id } if session_id == "retained-history")
    );
}

#[test]
fn malformed_or_unsupported_mcp_configuration_is_not_silently_discarded() {
    let dir = tempfile::tempdir().expect("project");
    for invalid in [
        "{broken json",
        r#"{"mcpServers":{"remote":{"type":"http","url":"https://example.test/mcp"}}}"#,
        r#"{"mcpServers":{"invalid":{"command":"server","args":[3]}}}"#,
    ] {
        std::fs::write(dir.path().join(".mcp.json"), invalid).expect("configuration");
        let result = ResolvedSessionSpec::resolve_with_runtime(
            AgentConfig::new("hello", dir.path()),
            &UserConfig::default(),
            runtime("claude"),
        );
        assert!(
            result.is_err(),
            "invalid MCP configuration must refuse startup: {invalid}"
        );
        assert!(
            result
                .err()
                .expect("refused MCP")
                .to_string()
                .contains("MCP configuration")
        );
    }
}

#[test]
fn unsupported_provider_is_refused_before_runtime_discovery() {
    let dir = tempfile::tempdir().expect("project");
    let result = ResolvedSessionSpec::resolve_with_defaults(
        AgentConfig::new("hello", dir.path()).provider("unknown-provider"),
        &UserConfig::default(),
    );
    assert!(
        result
            .err()
            .expect("unknown provider")
            .to_string()
            .contains("Unsupported agent provider")
    );
}

#[test]
fn unknown_runtime_and_resumed_models_cannot_bypass_project_model_governance() {
    let dir = tempfile::tempdir().expect("project");
    let identity = crate::people::Identity::resolve(
        dir.path(),
        &crate::config::inputs::ProjectInputs::from_lookup(dir.path(), |_| None),
    );
    let mut team = crate::people::PeopleConfig::new_with_owner(&identity);
    team.policy = GovernancePolicy {
        approved_models: vec!["approved".into()],
        ..GovernancePolicy::default()
    };
    team.save(dir.path()).expect("governance");
    for config in [
        AgentConfig::new("hello", dir.path()),
        AgentConfig::new("hello", dir.path()).resume("retained-history"),
        AgentConfig::new("hello", dir.path()).model("default"),
    ] {
        let result = ResolvedSessionSpec::resolve_with_runtime(
            config,
            &UserConfig::default(),
            runtime("claude"),
        );
        assert!(
            result
                .err()
                .expect("unverifiable model refused")
                .to_string()
                .contains("explicit approved model")
        );
    }
}

#[test]
fn relative_root_is_frozen_as_an_absolute_canonical_project() {
    let dir = tempfile::tempdir_in(".").expect("relative project");
    let spec = ResolvedSessionSpec::resolve_with_runtime(
        AgentConfig::new("hello", dir.path()),
        &UserConfig::default(),
        runtime("claude"),
    )
    .expect("resolve relative root");
    assert!(
        spec.cwd().is_absolute(),
        "startup never depends on a later process working directory"
    );
    assert_eq!(
        spec.cwd(),
        dir.path().canonicalize().expect("canonical project")
    );
}

#[test]
fn malformed_user_defaults_are_refused_instead_of_selecting_another_provider() {
    let dir = tempfile::tempdir().expect("config root");
    std::fs::create_dir(dir.path().join("magistr")).expect("config directory");
    std::fs::write(
        dir.path().join("magistr/config.toml"),
        "[session\nbroken = true\n",
    )
    .expect("malformed config");
    if !env_test::in_env(&[("XDG_CONFIG_HOME", Some(dir.path().as_os_str()))]) {
        return;
    }
    let result = AgentConfig::new("hello", dir.path())
        .provider("openai")
        .resolve();
    assert!(
        result
            .err()
            .expect("invalid defaults")
            .to_string()
            .contains("Cannot resolve session user defaults")
    );
}

#[test]
fn malformed_project_governance_and_charter_refuse_session_resolution() {
    for file in ["people.json", "charter.json"] {
        let dir = tempfile::tempdir().expect("project");
        std::fs::create_dir(dir.path().join(".magistr")).expect("project configuration directory");
        std::fs::write(dir.path().join(".magistr").join(file), "{broken json")
            .expect("malformed policy");
        let result = ResolvedSessionSpec::resolve_with_runtime(
            AgentConfig::new("hello", dir.path()).permission_profile(PermissionProfile::Yolo),
            &UserConfig::default(),
            runtime("claude"),
        );
        assert!(
            result.is_err(),
            "invalid {file} must not discard existing restrictions"
        );
        assert!(
            result
                .err()
                .expect("refused policy")
                .to_string()
                .contains(file)
        );
    }
}

#[test]
fn legacy_provider_options_are_refused_before_runtime_start() {
    let dir = tempfile::tempdir().expect("project");

    let zero_turns = match ResolvedSessionSpec::resolve_with_runtime(
        AgentConfig::new("hello", dir.path())
            .provider("claude")
            .max_turns(0),
        &UserConfig::default(),
        runtime("claude"),
    ) {
        Ok(_) => panic!("zero-turn sessions cannot start"),
        Err(error) => error,
    };
    assert!(zero_turns.to_string().contains("max_turns"));

    let legacy_permissions = match ResolvedSessionSpec::resolve_with_runtime(
        AgentConfig::new("hello", dir.path())
            .provider("claude")
            .permission_mode(PermissionMode::AcceptEdits),
        &UserConfig::default(),
        runtime("claude"),
    ) {
        Ok(_) => panic!("legacy permission mode cannot override host policy"),
        Err(error) => error,
    };
    assert!(legacy_permissions.to_string().contains("permission_mode"));
}

#[test]
fn workflow_snapshots_require_the_exact_model_and_keep_unset_values() {
    let dir = tempfile::tempdir().unwrap();
    let snapshot = crate::config::session_selection::SessionSelection {
        agent: "codex".into(),
        model: Some("saved-model".into()),
        effort: None,
        sources: Default::default(),
    };
    let inputs = crate::config::inputs::ProjectInputs::from_lookup(dir.path(), |_| None)
        .with_session_selection(snapshot);
    let spec = ResolvedSessionSpec::resolve_with_runtime(
        AgentConfig::new("", dir.path()).with_inputs(&inputs),
        &UserConfig::default(),
        runtime("codex"),
    )
    .unwrap();
    assert_eq!(
        spec.session_model_choice(false).as_deref(),
        Some("saved-model")
    );
    assert!(
        spec.session_model_choice(true).is_none(),
        "a frozen choice cannot negotiate a nearest alternative"
    );
    assert!(spec.effort().is_none());
}
#[test]
fn changed_project_policy_cannot_substitute_a_workflows_saved_model() {
    let dir = tempfile::tempdir().unwrap();
    let inputs = crate::config::inputs::ProjectInputs::from_lookup(dir.path(), |_| None);
    let mut team = crate::people::PeopleConfig::new_with_owner(&crate::people::Identity::resolve(
        dir.path(),
        &inputs,
    ));
    team.policy = GovernancePolicy {
        approved_models: vec!["approved-new-model".into()],
        fallback_model: Some("approved-new-model".into()),
        ..GovernancePolicy::default()
    };
    team.save(dir.path()).unwrap();
    let config = AgentConfig::new("hello", dir.path()).model("old-model");
    let initial = ResolvedSessionSpec::resolve_with_runtime(
        config.clone(),
        &UserConfig::default(),
        runtime("codex"),
    )
    .unwrap();
    assert_eq!(
        initial.model(),
        Some("approved-new-model"),
        "a fresh selection still follows project routing"
    );
    let inputs = crate::config::inputs::ProjectInputs::from_lookup(dir.path(), |_| None)
        .with_session_selection(crate::config::session_selection::SessionSelection {
            agent: "codex".into(),
            model: Some("old-model".into()),
            effort: None,
            sources: Default::default(),
        });
    let error = ResolvedSessionSpec::resolve_with_runtime(
        config.with_inputs(&inputs),
        &UserConfig::default(),
        runtime("codex"),
    )
    .err()
    .expect("a saved model cannot change silently");
    assert!(
        error
            .to_string()
            .contains("selected model is no longer allowed")
    );
}
#[test]
fn application_execution_binds_every_tool_child_instead_of_configured_stale_ids() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join(".mcp.json"), serde_json::json!({ "mcpServers": { "magistr": { "command": "magistr", "args": ["mcp", "--dir", "."], "env": { "MAGISTR_EXECUTION_ID": "wrong", "MAGISTR_WORKSPACE_SESSION_ID": "wrong", "CUSTOM": "kept" } } } }).to_string()).unwrap();
    let inputs = crate::config::inputs::ProjectInputs::from_lookup(tmp.path(), |_| None);
    let mut config = AgentConfig::new("", tmp.path()).with_inputs(&inputs);
    config.execution_id = Some("resident-one".into());
    let spec = ResolvedSessionSpec::resolve_with_runtime(
        config,
        &UserConfig::default(),
        runtime("claude"),
    )
    .unwrap();
    let McpServer::Stdio(server) = &spec.mcp_servers()[0] else {
        panic!("stdio");
    };
    for key in ["MAGISTR_EXECUTION_ID", "MAGISTR_WORKSPACE_SESSION_ID"] {
        let values: Vec<_> = server
            .env
            .iter()
            .filter(|var| var.name == key)
            .map(|var| var.value.as_str())
            .collect();
        assert_eq!(values, ["resident-one"]);
    }
    assert!(
        server
            .env
            .iter()
            .any(|var| var.name == "CUSTOM" && var.value == "kept")
    );
}

#[test]
fn native_work_context_is_fresh_addressed_and_failure_is_not_absence() {
    use magistr_engine::native::{NativeReader, ProjectAuthority, StepType, WriterRole};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let data = temp.path().join("workflow");
    let inputs = crate::config::inputs::ProjectInputs::from_lookup(&root, |key| match key {
        "MAGISTR_WORKFLOW_DATA_DIR" => Some(data.to_string_lossy().into_owned()),
        "MAGISTR_EXECUTION_ID" => Some("selected".into()),
        _ => None,
    });
    let native = inputs.workflow();
    let writer = ProjectAuthority::admit(native, WriterRole::Host)
        .unwrap()
        .open();
    let resolve = |execution: Option<&str>| {
        let mut config = AgentConfig::new("Resume", &root)
            .with_inputs(&inputs)
            .resume("saved-conversation")
            .system_prompt("Project instructions");
        config.execution_id = execution.map(str::to_owned);
        ResolvedSessionSpec::resolve_with_runtime(
            config,
            &UserConfig::default(),
            runtime("scripted"),
        )
    };
    let absent = resolve(None).unwrap();
    assert!(
        absent
            .config
            .system_prompt
            .unwrap()
            .contains("\"current\": null")
    );
    writer
        .run_open(
            "Read the selected plan".into(),
            vec!["Keep full authored requirements".into()],
            vec!["Preserve unrelated changes".into()],
            "task:context".into(),
        )
        .unwrap();
    writer
        .add_step(
            "edit".into(),
            "Implement native context".into(),
            StepType::Implement,
            None,
        )
        .unwrap();
    writer.start_step("edit").unwrap();
    let run = NativeReader::open(native)
        .run_snapshot()
        .unwrap()
        .current
        .unwrap();
    let first = resolve(None).unwrap();
    let prompt = first.config.system_prompt.as_deref().unwrap();
    for value in [
        "Project instructions",
        "Read the selected plan",
        "Keep full authored requirements",
        "Preserve unrelated changes",
        "Implement native context",
        "\"active_step\": \"edit\"",
        run.run_id.as_str(),
        run.step_instances["edit"].as_str(),
        "run_status",
    ] {
        assert!(prompt.contains(value), "missing {value}: {prompt}");
    }
    assert_eq!(first.config.execution_id.as_deref(), Some("selected"));
    assert!(matches!(first.session_mode(), AcpSessionMode::Load { .. }));
    let other = resolve(Some("another")).unwrap();
    assert!(
        other
            .config
            .system_prompt
            .unwrap()
            .contains("\"current\": null")
    );

    writer.finish_step("edit", vec![]).unwrap();
    let resumed = resolve(None).unwrap().config.system_prompt.unwrap();
    assert!(resumed.contains("\"active_step\": null"));
    assert!(resumed.contains("\"status\": \"done\""));
    assert!(
        prompt.contains("\"active_step\": \"edit\""),
        "the earlier observation stays frozen"
    );

    let path = data
        .join("run")
        .join("executions")
        .join(native.execution_context().key())
        .join("sessions")
        .join(format!("{}.json", native.resolve_project_id()));
    let valid = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"{ unreadable work").unwrap();
    let failure = resolve(None)
        .err()
        .expect("bad current work must refuse startup");
    assert!(
        failure
            .to_string()
            .contains("Could not read the current work")
    );
    assert!(
        resolve(Some("another")).is_ok(),
        "failure belongs to the selected execution"
    );
    std::fs::write(&path, valid).unwrap();
    assert!(
        resolve(None)
            .unwrap()
            .config
            .system_prompt
            .unwrap()
            .contains("Read the selected plan")
    );

    let second = temp.path().join("other-project");
    std::fs::create_dir(&second).unwrap();
    let other_inputs = inputs.for_project(&second);
    let other = ResolvedSessionSpec::resolve_with_runtime(
        AgentConfig::new("Hello", &second).with_inputs(&other_inputs),
        &UserConfig::default(),
        runtime("scripted"),
    )
    .unwrap();
    assert!(
        other
            .config
            .system_prompt
            .unwrap()
            .contains("\"current\": null")
    );
}

struct NoSourceWrites;

impl magistr_application::effects::SourceWriter for NoSourceWrites {
    fn write_text(
        &self,
        _: &str,
        _: &str,
    ) -> magistr_application::effects::EffectFuture<
        '_,
        magistr_application::effects::SourceWriteReceipt,
    > {
        panic!("planning must never receive source authority");
    }
}

#[test]
fn saved_purpose_applies_startup_restrictions_without_replacing_identity_or_resume() {
    use crate::agent::persistence::SessionHistory;
    use magistr_application::sessions::SessionPurpose;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".mcp.json"),
        serde_json::json!({
            "mcpServers":{"magistr":crate::mcp_target::McpTarget.mcp_entry(".")}
        })
        .to_string(),
    )
    .unwrap();
    let mut config = AgentConfig::new("new planning request", dir.path())
        .model("saved-model")
        .resume("provider-planning-context")
        .permission_profile(PermissionProfile::Yolo);
    config.history = SessionHistory::for_purpose(SessionPurpose::Plan);
    config.system_prompt = Some("Project context".into());
    config.workflow_permissions = true;
    config.allowed_tools.push("Bash".into());
    let id = config.history.id();
    let spec = ResolvedSessionSpec::resolve_with_runtime(
        config,
        &UserConfig::default(),
        runtime("scripted"),
    )
    .unwrap()
    .with_source_route(SourceRoute::Admitted(std::sync::Arc::new(NoSourceWrites)));
    assert_eq!(spec.history().id(), id);
    assert_eq!(spec.history().purpose(), SessionPurpose::Plan);
    assert_eq!(spec.model(), Some("saved-model"));
    assert!(
        matches!(spec.session_mode(), AcpSessionMode::Load { session_id } if session_id == "provider-planning-context")
    );
    assert_eq!(spec.prompt(), "new planning request");
    assert!(!spec.workflow_permissions());
    assert!(!spec.source.is_admitted());
    assert_eq!(spec.source.refusal(), Some(&SourceRefusal::NoAuthority));
    assert_eq!(
        spec.config.allowed_tools,
        crate::agent::ToolPermissions::for_plan_request().into_strings()
    );
    let server = spec
        .mcp_servers
        .iter()
        .find_map(|server| match server {
            agent_client_protocol::schema::v1::McpServer::Stdio(server)
                if server.name == "magistr" =>
            {
                Some(server)
            }
            _ => None,
        })
        .expect("unified planning connection");
    assert!(
        server
            .args
            .ends_with(&["--access".into(), "planning".into()])
    );
    let instructions = spec.config.system_prompt.as_deref().unwrap();
    assert!(instructions.starts_with("Project context"));
    assert!(instructions.contains("Do not implement code"));
    let (mut policy, _) = spec.into_session_policy();
    for (name, expected) in [
        ("Write", PolicyDecision::Deny),
        ("mcp__magistr__edit", PolicyDecision::Deny),
        ("mcp__magistr__start_step", PolicyDecision::Deny),
        ("mcp__magistr__execute", PolicyDecision::Allow),
    ] {
        let (response_tx, _) = tokio::sync::oneshot::channel();
        let request = magistr_acp::AcpPermissionRequest {
            tool_call_id: name.into(),
            tool_title: name.into(),
            tool_input: serde_json::json!({}),
            tool_kind: None,
            options: Vec::new(),
            response_tx,
        };
        assert_eq!(policy.decide(&policy_request(&request)), expected, "{name}");
    }
}

#[test]
fn native_hosts_supply_the_connection_for_codex_only_setup() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".magistr")).unwrap();
    std::fs::write(dir.path().join(".magistr/project.json"), "{}").unwrap();
    let servers = resolved_mcp_servers(dir.path()).unwrap();
    assert_eq!(servers.len(), 1);
    let McpServer::Stdio(server) = &servers[0] else {
        panic!("native stdio")
    };
    assert_eq!(server.name, "magistr");
    assert_eq!(&server.args[..2], &["mcp", "--dir"]);
}

#[tokio::test]
async fn antigravity_keeps_acp_args_without_allow_tool_flags_and_carries_magistr_mcp_server() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir_all(project.join(".magistr")).unwrap();
    std::fs::write(project.join(".magistr/project.json"), "{}").unwrap();
    std::fs::write(
        project.join(".mcp.json"),
        r#"{"mcpServers":{"extra":{"command":"extra-server"}}}"#,
    )
    .unwrap();
    let data = temp.path().join("data");
    let inputs = crate::config::inputs::ProjectInputs::from_lookup(&project, |key| match key {
        "XDG_DATA_HOME" | "LOCALAPPDATA" => Some(data.display().to_string()),
        _ => None,
    });

    let bin = temp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let args_file = bin.join("args.txt");
    #[cfg(windows)]
    let script = {
        let path = bin.join("agy.cmd");
        std::fs::write(
            &path,
            "@echo off\r\n>\"%~dp0args.txt\" echo.%*\r\necho -32000 Authentication required 1>&2\r\nexit /b 1\r\n",
        )
        .unwrap();
        path
    };
    #[cfg(not(windows))]
    let script = {
        use std::os::unix::fs::PermissionsExt;
        let path = bin.join("agy");
        std::fs::write(
            &path,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args.txt\"\necho '-32000 Authentication required' >&2\nexit 1\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    };

    let agy_runtime = AgentRuntime {
        path: script,
        args: vec!["acp".into()],
        auth: AuthMethod::Antigravity,
        provider: "antigravity".into(),
    };
    let config = AgentConfig::new("hello", &project)
        .with_inputs(&inputs)
        .allowed_tools(["Bash", "Read", "Edit"]);
    let spec =
        ResolvedSessionSpec::resolve_with_runtime(config, &UserConfig::default(), agy_runtime)
            .expect("resolve antigravity spec");

    assert_eq!(spec.runtime().args, vec!["acp"]);
    assert!(
        spec.mcp_servers()
            .iter()
            .any(|server| matches!(server, McpServer::Stdio(s) if s.name == "extra"))
    );
    let magistr = spec
        .mcp_servers()
        .iter()
        .find_map(|server| match server {
            McpServer::Stdio(s) if s.name == "magistr" => Some(s),
            _ => None,
        })
        .expect("project Magistr MCP server");
    assert_eq!(&magistr.args[..2], &["mcp", "--dir"]);

    let err = match spec.connect_transport().await {
        Ok(_) => panic!("stub agy exits with auth error"),
        Err(err) => err.to_string(),
    };
    let recorded = std::fs::read_to_string(&args_file).expect("stub recorded argv");
    assert_eq!(recorded.trim(), "acp");
    assert!(
        !recorded.contains("--allow-tool"),
        "Antigravity must never receive --allow-tool flags: {recorded}"
    );
    assert!(
        err.contains("agy acp --login"),
        "auth failure should surface login guidance: {err}"
    );
}

#[test]
fn format_antigravity_auth_error_surfaces_login_command_without_credentials() {
    for detail in [
        "ACP initialize failed: -32000",
        "Connection error: ACP session/new failed: Authentication required",
        "not authenticated: sign in to continue",
        "Login required for workspace",
    ] {
        let formatted = format_antigravity_auth_error(detail)
            .unwrap_or_else(|| panic!("expected sign-in prompt for {detail:?}"));
        assert!(formatted.contains("agy acp --login"), "{formatted}");
        assert!(formatted.contains(detail), "{formatted}");
        assert!(!formatted.contains("password"), "{formatted}");
        assert!(!formatted.contains("token"), "{formatted}");
        assert!(!formatted.contains("credential"), "{formatted}");
    }

    assert!(
        format_antigravity_auth_error("Run `agy acp --login` first").is_none(),
        "must not duplicate login guidance"
    );
    assert!(
        format_antigravity_auth_error("ACP session/new failed: unknown model").is_none(),
        "non-auth errors must pass through unchanged"
    );
}

#[test]
fn connect_error_for_provider_preserves_provider_context_and_suggestions() {
    let antigravity_handshake = connect_error_for_provider(
        "antigravity",
        "Antigravity",
        "Connection error: ACP session/new failed: bad flag",
    );
    assert!(
        antigravity_handshake.to_string().contains(
            "Could not connect to Antigravity: Connection error: ACP session/new failed: bad flag"
        ),
        "{antigravity_handshake}"
    );
    assert!(
        antigravity_handshake.suggestion().is_none(),
        "Antigravity handshake errors must not receive Claude hints: {:?}",
        antigravity_handshake.suggestion()
    );

    let antigravity_auth = connect_error_for_provider(
        "antigravity",
        "Antigravity",
        "Connection error: ACP session/new failed: -32000 Authentication required",
    );
    assert!(
        antigravity_auth.to_string().contains("agy acp --login"),
        "{antigravity_auth}"
    );

    let claude_handshake = connect_error_for_provider(
        "claude",
        "Claude Code",
        "Connection error: ACP session/new failed: invalid setting",
    );
    assert!(
        claude_handshake
            .to_string()
            .contains("Could not connect to the agent: Connection error: ACP session/new failed: invalid setting"),
        "{claude_handshake}"
    );
    assert!(
        claude_handshake
            .suggestion()
            .is_some_and(|hint| hint.contains("settings.json")),
        "Claude handshake errors preserve diagnostic hints"
    );

    let copilot_handshake = connect_error_for_provider(
        "copilot",
        "GitHub Copilot",
        "Connection error: ACP session/new failed: bad flag",
    );
    assert!(
        copilot_handshake
            .to_string()
            .contains("Could not connect to GitHub Copilot: Connection error: ACP session/new failed: bad flag"),
        "{copilot_handshake}"
    );
    assert!(copilot_handshake.suggestion().is_none());
}
