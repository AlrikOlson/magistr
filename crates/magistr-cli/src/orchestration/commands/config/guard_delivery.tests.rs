use super::*;

use magistr_cockpit::harness::fixtures;
use magistr_engine::{NativeConfig, NativeEngines, ProjectAuthority, RunData, WriterRole};
use magistr_workflow::run::domain::goal::GoalStatus;
use magistr_workflow::run::domain::step::StepType;
use magistr_workspace::service::{WorkspaceOpenOptions, WorkspaceService};
use serde_json::json;

fn run_with_steps(
    goal_status: GoalStatus,
    steps: Vec<(&str, StepStatus, Option<&str>)>,
) -> RunData {
    let mut goal = fixtures::goal("work");
    goal.status = goal_status;
    let built_steps = steps
        .into_iter()
        .map(|(id, status, owner)| {
            let mut step = fixtures::run_step(id, id);
            step.status = status;
            step.owner_session_id = owner.map(str::to_owned);
            step
        })
        .collect();
    RunData {
        current: Some(magistr_engine::Run {
            run_id: "run-1".into(),
            step_instances: Default::default(),
            goal,
            steps: built_steps,
        }),
        retained: Vec::new(),
    }
}

#[test]
fn extract_external_read_prefers_response_ranges_and_rejects_outside_paths() {
    let root = Path::new("/proj");
    let roots = [root];

    let from_response = extract_external_read(
        &roots,
        &json!({
            "tool_input": { "file_path": "/proj/src/lib.rs", "offset": 1, "limit": 100 },
            "tool_response": { "file": { "filePath": "/proj/src/lib.rs", "startLine": 10, "numLines": 5 } }
        }),
    )
    .unwrap();
    assert_eq!(
        from_response,
        ExternalReadPayload {
            path: "src/lib.rs".into(),
            start_line: Some(10),
            end_line: Some(14),
        }
    );

    let from_input = extract_external_read(
        &roots,
        &json!({
            "tool_input": { "file_path": "src/lib.rs", "offset": 20, "limit": 15 }
        }),
    )
    .unwrap();
    assert_eq!(
        from_input,
        ExternalReadPayload {
            path: "src/lib.rs".into(),
            start_line: Some(20),
            end_line: Some(34),
        }
    );

    let limit_only = extract_external_read(
        &roots,
        &json!({
            "tool_input": { "notebook_path": "/proj/docs/note.ipynb", "limit": 25 }
        }),
    )
    .unwrap();
    assert_eq!(
        limit_only,
        ExternalReadPayload {
            path: "docs/note.ipynb".into(),
            start_line: Some(1),
            end_line: Some(25),
        }
    );

    let whole_file = extract_external_read(
        &roots,
        &json!({
            "tool_response": { "file": { "filePath": "/proj/README.md" } }
        }),
    )
    .unwrap();
    assert_eq!(
        whole_file,
        ExternalReadPayload {
            path: "README.md".into(),
            start_line: None,
            end_line: None,
        }
    );

    assert_eq!(
        extract_external_read(
            &roots,
            &json!({ "tool_input": { "file_path": "/elsewhere/secret.txt" } })
        ),
        None
    );
    assert_eq!(
        extract_external_read(&roots, &json!({ "tool_input": { "file_path": "" } })),
        None
    );
}

#[test]
fn collect_read_session_ids_deduplicates_and_handles_ambiguous_or_empty_runs() {
    let single_mcp = run_with_steps(
        GoalStatus::Active,
        vec![
            ("s0", StepStatus::Done, Some("mcp-retired")),
            ("s1", StepStatus::Active, Some("mcp-active")),
            ("s2", StepStatus::Planned, None),
        ],
    );
    assert_eq!(
        collect_read_session_ids(
            Some(" mcp-active "),
            &json!({ "session_id": "claude-1" }),
            Some(&single_mcp)
        ),
        vec!["mcp-active", "claude-1"]
    );
    assert_eq!(
        collect_read_session_ids(
            None,
            &json!({ "session_id": "claude-1" }),
            Some(&single_mcp)
        ),
        vec!["claude-1", "mcp-active"]
    );

    let ambiguous = run_with_steps(
        GoalStatus::Active,
        vec![
            ("s1", StepStatus::Active, Some("mcp-a")),
            ("s2", StepStatus::Waiting, Some("mcp-b")),
        ],
    );
    assert_eq!(
        collect_read_session_ids(None, &json!({ "session_id": "claude-1" }), Some(&ambiguous)),
        vec!["claude-1"]
    );

    let finished = run_with_steps(
        GoalStatus::Finished,
        vec![("s1", StepStatus::Done, Some("mcp-old"))],
    );
    assert_eq!(
        collect_read_session_ids(None, &json!({}), Some(&finished)),
        vec!["claude-hook"]
    );
}

#[test]
fn turn_step_context_checks_goal_status_active_step_and_foreign_owner() {
    let active_owned = run_with_steps(
        GoalStatus::Active,
        vec![("s1", StepStatus::Active, Some("mcp-1"))],
    );
    assert_eq!(
        turn_step_context(&active_owned, None),
        Some(TurnStepContext {
            preferred_session_id: Some("mcp-1".into()),
            active_owner: Some("mcp-1".into()),
        })
    );
    assert_eq!(turn_step_context(&active_owned, Some("mcp-other")), None);
    assert_eq!(
        turn_step_context(&active_owned, Some("mcp-1")),
        Some(TurnStepContext {
            preferred_session_id: Some("mcp-1".into()),
            active_owner: Some("mcp-1".into()),
        })
    );

    let no_active = run_with_steps(
        GoalStatus::Open,
        vec![("s1", StepStatus::Planned, Some("mcp-1"))],
    );
    assert_eq!(turn_step_context(&no_active, None), None);

    let finished = run_with_steps(
        GoalStatus::Finished,
        vec![("s1", StepStatus::Active, Some("mcp-1"))],
    );
    assert_eq!(turn_step_context(&finished, None), None);
}

#[test]
fn format_turn_hook_output_wraps_user_prompt_submit_additional_context() {
    let out = format_turn_hook_output("Changes made outside Magistr tools: notes.txt.");
    assert_eq!(
        out,
        json!({
            "hookSpecificOutput": {
                "hookEventName": "UserPromptSubmit",
                "additionalContext": "Changes made outside Magistr tools: notes.txt.",
            }
        })
    );
}

fn seed_native_project(root: &Path) -> NativeEngines {
    std::fs::create_dir_all(root.join(".magistr")).unwrap();
    std::fs::write(
        root.join(".magistr/project.json"),
        r#"{"project":{"name":"t","description":"","type":"cli"},"stack":{"language":"rust","framework":"none","package_manager":"cargo","test_framework":"cargo-test","linter":"clippy","formatter":"rustfmt"},"checks":{"check":"true","test":"true","lint":"true"},"format":{"extensions":["rs"],"command":"true"},"testing":{"companion_pattern":"{name}.tests.rs","test_dir":"alongside"},"reference_repos":[],"state_prefix":"t","plan_backend":"native"}"#,
    )
    .unwrap();
    let config = NativeConfig::from_env(root);
    ProjectAuthority::admit(&config, WriterRole::Host)
        .unwrap()
        .open()
}

#[test]
fn guard_read_records_external_read_against_claude_and_active_mcp_sessions_and_releases_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("proj");
    let data_dir = tmp.path().join("workflow-data");
    if !crate::in_env::in_env(&[
        ("MAGISTR_WORKFLOW_DATA_DIR", Some(data_dir.as_os_str())),
        ("MAGISTR_WORKSPACE_NETWORK_FS", Some("0".as_ref())),
    ]) {
        return;
    }

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/notes.txt"), "line1\nline2\nline3\nline4\n").unwrap();
    let engines = seed_native_project(&root);
    engines
        .run_open("goal".into(), vec![], vec![], "task:t1".into())
        .unwrap();
    engines
        .add_step("s1".into(), "Work".into(), StepType::Implement, None)
        .unwrap();
    engines.start_step("s1").unwrap();
    drop(engines);

    let canonical = root.canonicalize().unwrap();
    let orig_cwd = std::env::current_dir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let wf = NativeConnection::open_owner(canonical.clone(), Owner::Workflow)
            .await
            .unwrap();
        custom_request(
            wf.peer(),
            "magistr/runFollowUpSync",
            Some(json!({
                "sync": { "session_id": "mcp-active-1" },
                "claim_step_id": "s1"
            })),
            session_meta("mcp-active-1"),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        wf.close().await.unwrap();
    });
    std::env::set_current_dir(&orig_cwd).unwrap();

    let recorded = rt.block_on(record_read(
        &canonical,
        &root,
        &json!({
            "session_id": "claude-sess-1",
            "tool_input": { "file_path": root.join("src/notes.txt") },
            "tool_response": { "file": { "filePath": root.join("src/notes.txt"), "startLine": 2, "numLines": 2 } }
        }),
        None,
    ));
    assert!(recorded);

    // Lock was cleanly released by ws.close().await, and both sessions recorded the read.
    let ws = rt
        .block_on(WorkspaceService::open(
            WorkspaceOpenOptions::new(&canonical, std::env::current_exe().unwrap())
                .with_network_override("0"),
        ))
        .expect("workspace lock released cleanly");
    assert!(
        ws.has_read_file_after_seq("claude-sess-1", 0, "src/notes.txt", None)
            .unwrap()
            .is_some()
    );
    assert!(
        ws.has_read_file_after_seq("mcp-active-1", 0, "src/notes.txt", None)
            .unwrap()
            .is_some()
    );
    rt.block_on(ws.shutdown()).unwrap();
}

#[test]
fn guard_turn_observes_outside_changes_reconciles_workflow_and_is_quiet_afterward() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("proj");
    let data_dir = tmp.path().join("workflow-data");
    if !crate::in_env::in_env(&[
        ("MAGISTR_WORKFLOW_DATA_DIR", Some(data_dir.as_os_str())),
        ("MAGISTR_WORKSPACE_NETWORK_FS", Some("0".as_ref())),
    ]) {
        return;
    }

    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join("docs/guide.md"), "# Guide\nInitial\n").unwrap();
    let engines = seed_native_project(&root);
    engines
        .run_open("goal".into(), vec![], vec![], "task:t2".into())
        .unwrap();
    engines
        .add_step("s1".into(), "Work".into(), StepType::Implement, None)
        .unwrap();
    engines.start_step("s1").unwrap();
    drop(engines);

    let canonical = root.canonicalize().unwrap();
    let orig_cwd = std::env::current_dir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();

    // Seed baseline turn cursor & workflow session cursor cleanly.
    let before_digest = rt.block_on(async {
        let ws = NativeConnection::open_owner(canonical.clone(), Owner::Workspace)
            .await
            .unwrap();
        let wf = NativeConnection::open_owner(canonical.clone(), Owner::Workflow)
            .await
            .unwrap();
        custom_request(
            wf.peer(),
            "magistr/runFollowUpSync",
            Some(json!({
                "sync": { "session_id": "mcp-turn-1" },
                "claim_step_id": "s1"
            })),
            session_meta("mcp-turn-1"),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let probe = probe_workflow_peer(
            wf.peer(),
            &RequestMetaObject::default(),
            Some("mcp-turn-1"),
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .unwrap();
        let (ws_out, _) = sync_once_peers(
            wf.peer(),
            ws.peer(),
            &session_meta("mcp-turn-1"),
            "mcp-turn-1",
            &probe,
            true,
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .unwrap();
        wf.close().await.unwrap();
        ws.close().await.unwrap();
        ws_out.current_snapshot.manifest.entries["docs/guide.md"]
            .digest
            .clone()
    });
    std::env::set_current_dir(&orig_cwd).unwrap();

    // Baseline with no outside changes is quiet.
    assert_eq!(rt.block_on(observe_turn(&canonical, None)), None);
    std::env::set_current_dir(&orig_cwd).unwrap();

    // Outside edit is detected and reported on the next turn.
    std::fs::write(canonical.join("docs/guide.md"), "# Guide\nEdited outside\n").unwrap();
    let msg = rt
        .block_on(observe_turn(&canonical, None))
        .expect("outside change reported");
    std::env::set_current_dir(&orig_cwd).unwrap();
    assert!(
        msg.contains("Changes made outside Magistr tools: docs/guide.md."),
        "{msg}"
    );

    // Workflow cursor was updated by turn reconciliation and report acknowledgment ran.
    let after_digest = rt.block_on(async {
        let wf = NativeConnection::open_owner(canonical.clone(), Owner::Workflow)
            .await
            .unwrap();
        let probe = probe_workflow_peer(
            wf.peer(),
            &RequestMetaObject::default(),
            Some("mcp-turn-1"),
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .unwrap();
        let report = report_session_follow_ups_peer(
            wf.peer(),
            &session_meta("mcp-turn-1"),
            "mcp-turn-1",
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!report.changed);
        wf.close().await.unwrap();
        probe.cursors["mcp-turn-1"]
            .snapshot
            .as_ref()
            .unwrap()["manifest"]["entries"]["docs/guide.md"]["digest"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    std::env::set_current_dir(&orig_cwd).unwrap();
    assert_ne!(after_digest, before_digest);

    // Repeating immediately with no further changes is quiet.
    assert_eq!(rt.block_on(observe_turn(&canonical, None)), None);
    std::env::set_current_dir(&orig_cwd).unwrap();

    // Both Workspace and Workflow locks were cleanly released.
    let ws = rt
        .block_on(WorkspaceService::open(
            WorkspaceOpenOptions::new(&canonical, std::env::current_exe().unwrap())
                .with_network_override("0"),
        ))
        .expect("workspace lock released cleanly");
    rt.block_on(ws.shutdown()).unwrap();
}

#[test]
fn time_limit_runs_its_action_once_and_withholds_output_when_nothing_settles_it() {
    let (expired, expiry) = std::sync::mpsc::channel();
    let limit = TimeLimit::start(Duration::from_millis(30), move || {
        let _ = expired.send(());
    });

    // The hook's own thread is still busy, as it is while it blocks on an
    // owner that does not answer.
    expiry
        .recv_timeout(Duration::from_secs(30))
        .expect("the limit ran its action");
    assert!(!limit.settle(), "a hook past its limit prints nothing");
    assert!(
        expiry.recv_timeout(Duration::from_secs(30)).is_err(),
        "the action runs once"
    );
}

#[test]
fn settled_time_limit_never_runs_its_action() {
    let (expired, expiry) = std::sync::mpsc::channel();
    let limit = TimeLimit::start(Duration::from_millis(30), move || {
        let _ = expired.send(());
    });

    assert!(limit.settle(), "a hook inside its limit owns its output");
    assert!(!limit.settle(), "the outcome is claimed once");
    // The counting thread drops the unused action when the limit passes.
    assert!(expiry.recv_timeout(Duration::from_secs(30)).is_err());
}

#[test]
fn delivery_time_limits_leave_room_inside_the_scaffolded_hook_timeout() {
    // Process start, the configuration upgrade and reading stdin happen
    // before the limit starts counting.
    let startup = Duration::from_secs(3);
    let settings = include_str!("../../../../templates/settings.json.tmpl");
    for (event, limit) in [("turn", TURN_TIME_LIMIT), ("read", READ_TIME_LIMIT)] {
        let command = format!("magistr-guard.sh {event}\"");
        let after_command = settings
            .split(&command)
            .nth(1)
            .unwrap_or_else(|| panic!("the {event} hook is scaffolded"));
        let hook_timeout: u64 = after_command
            .split("\"timeout\":")
            .nth(1)
            .and_then(|rest| {
                rest.trim_start()
                    .split(|c: char| !c.is_ascii_digit())
                    .next()
            })
            .and_then(|digits| digits.parse().ok())
            .unwrap_or_else(|| panic!("the {event} hook declares a timeout"));
        assert!(
            limit + startup <= Duration::from_secs(hook_timeout),
            "guard {event} waits {limit:?} but Claude Code stops the hook after {hook_timeout} s"
        );
    }
}
