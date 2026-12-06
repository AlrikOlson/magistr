use super::*;
use magistr_cockpit::harness::fixtures;
use magistr_engine::{RunData, TaskStatus};
use serde_json::json;

fn run_state(scope: &str, status: magistr_workflow::run::domain::goal::GoalStatus) -> RunData {
    let mut goal = fixtures::goal("work");
    goal.scope = scope.into();
    goal.status = status;
    RunData {
        current: Some(magistr_engine::Run {
            run_id: "run".into(),
            step_instances: Default::default(),
            goal,
            steps: Vec::new(),
        }),
        retained: Vec::new(),
    }
}

fn task(id: &str, status: TaskStatus) -> magistr_workflow::plan::domain::Task {
    let mut task = fixtures::task(id);
    task.status = status;
    task
}

#[test]
fn hook_fields_read_stop_hook_active_and_the_bash_command() {
    let stop = hook_fields(&json!({"hook_event_name": "Stop", "stop_hook_active": true}));
    assert!(stop.stop_hook_active);
    assert_eq!(stop.command, None);

    let pre = hook_fields(&json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "git commit -m x", "description": "commit"}
    }));
    assert!(!pre.stop_hook_active);
    assert_eq!(pre.command.as_deref(), Some("git commit -m x"));
}

#[test]
fn hook_fields_are_inert_on_null_or_foreign_json() {
    let input = hook_fields(&serde_json::Value::Null);
    assert_eq!(input, GuardInput::default());
    let input = hook_fields(&json!({"something": "else"}));
    assert_eq!(input, GuardInput::default());
}

#[test]
fn apply_engine_state_reads_validated_typed_records() {
    use magistr_workflow::run::domain::goal::GoalStatus;
    let mut run = run_state("task:b", GoalStatus::Finished);
    run.current.as_mut().unwrap().steps = (0..4)
        .map(|id| fixtures::run_step(&id.to_string(), "work"))
        .collect();
    run.current.as_mut().unwrap().steps[0].checks = vec![
        fixtures::check("cargo check", true),
        fixtures::check("svelte-check", false),
        fixtures::check("manual", true),
    ];
    run.current.as_mut().unwrap().steps[0].checks[1].required = false;
    run.current.as_mut().unwrap().steps[0].checks[2].verified = false;
    let mut input = GuardInput::default();
    apply_engine_state(
        &mut input,
        &run,
        &[
            task("a", TaskStatus::Done),
            task("b", TaskStatus::InProgress),
        ],
    );
    assert_eq!(input.goal_status.as_deref(), Some("finished"));
    assert_eq!(input.steps_total, 4);
    assert_eq!(
        input
            .checks
            .iter()
            .map(|check| (
                check.name.as_str(),
                check.required,
                check.passed,
                check.verified
            ))
            .collect::<Vec<_>>(),
        [
            ("cargo check", true, true, true),
            ("svelte-check", false, false, true),
            ("manual", true, true, false)
        ]
    );
    assert!(input.task_in_progress);
}

#[test]
fn apply_engine_state_with_no_goal_and_no_tasks() {
    let mut input = GuardInput::default();
    apply_engine_state(&mut input, &RunData::default(), &[]);
    assert_eq!(input.goal_status, None);
    assert_eq!(input.steps_total, 0);
    assert!(input.checks.is_empty());
    assert!(!input.task_in_progress);
}

#[test]
fn stop_ignores_other_tasks_and_unscoped_goals() {
    for scope in ["task:finished", "task:ongoing-extra", "fix:hooks", ""] {
        let mut input = GuardInput::default();
        apply_engine_state(
            &mut input,
            &run_state(
                scope,
                magistr_workflow::run::domain::goal::GoalStatus::Finished,
            ),
            &[
                task("finished", TaskStatus::Done),
                task("ongoing", TaskStatus::InProgress),
            ],
        );
        assert_eq!(
            evaluate(GuardEvent::Stop, &input),
            GuardVerdict::Allow(None),
            "{scope}"
        );
    }
}

#[test]
fn stop_preserves_preexisting_and_untracked_files_after_completion() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let run = |args: &[&str]| {
        let result = std::process::Command::new("git")
            .args(args)
            .current_dir(tmp.path())
            .output()
            .expect("git");
        assert!(result.status.success(), "{result:?}");
        result.stdout
    };
    run(&["init", "-q"]);
    std::fs::write(tmp.path().join("workflow.md"), "old").expect("write");
    run(&["add", "workflow.md"]);
    run(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-qm",
        "baseline",
    ]);
    std::fs::write(tmp.path().join("workflow.md"), "other session").expect("write");
    std::fs::write(tmp.path().join("notes.txt"), "untracked").expect("write");
    let before = run(&["status", "--porcelain"]);
    assert!(!before.is_empty());
    let mut input = GuardInput::default();
    apply_engine_state(
        &mut input,
        &run_state(
            "task:work",
            magistr_workflow::run::domain::goal::GoalStatus::Finished,
        ),
        &[task("work", TaskStatus::Done)],
    );
    assert_eq!(
        evaluate(GuardEvent::Stop, &input),
        GuardVerdict::Allow(None)
    );
    assert_eq!(run(&["status", "--porcelain"]), before);
    assert!(!tmp.path().join("PLAN.md").exists());
}

// ── Write: hook fields, path resolution, frozen declaration ─────────

#[test]
fn hook_fields_read_the_file_path_of_an_edit_and_the_notebook_path() {
    let edit = hook_fields(&json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Edit",
        "tool_input": {"file_path": "/proj/crates/magistr-gui/src/App.svelte", "old_string": "a", "new_string": "b"}
    }));
    assert_eq!(
        edit.write_path.as_deref(),
        Some("/proj/crates/magistr-gui/src/App.svelte")
    );
    assert_eq!(edit.command, None);

    let nb = hook_fields(&json!({
        "tool_name": "NotebookEdit",
        "tool_input": {"notebook_path": "/proj/notes.ipynb"}
    }));
    assert_eq!(nb.write_path.as_deref(), Some("/proj/notes.ipynb"));
}

#[test]
fn relative_write_path_resolves_absolute_relative_and_dotted_paths() {
    let root = Path::new("/proj");
    let roots = [root];
    const REL: &str = "crates/magistr-gui/src/App.svelte";
    assert_eq!(
        relative_write_path(&roots, "/proj/crates/magistr-gui/src/App.svelte").as_deref(),
        Some(REL)
    );
    assert_eq!(relative_write_path(&roots, REL).as_deref(), Some(REL));
    assert_eq!(
        relative_write_path(&roots, "/proj/crates/./magistr-gui/x/../src/App.svelte").as_deref(),
        Some(REL)
    );
    assert_eq!(relative_write_path(&roots, "/elsewhere/x.rs"), None);
    assert_eq!(relative_write_path(&roots, "/proj/../other/x.rs"), None);
}

#[cfg(unix)]
#[test]
fn relative_write_path_sees_through_a_symlinked_project_dir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let real = tmp.path().join("real");
    std::fs::create_dir_all(real.join("crates/magistr-gui/src")).expect("mkdir");
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("symlink");
    let canonical = link.canonicalize().expect("canonicalize");
    // The hook names the file through the symlink; the guard canonicalized the dir.
    let raw = link
        .join("crates/magistr-gui/src/New.svelte")
        .display()
        .to_string();
    assert_eq!(
        relative_write_path(&[&canonical, &link], &raw).as_deref(),
        Some("crates/magistr-gui/src/New.svelte")
    );
}

#[test]
fn read_frozen_parses_the_declaration_and_defaults_the_unlock_words() {
    let tmp = tempfile::tempdir().expect("tempdir");
    assert_eq!(read_frozen(tmp.path()), None, "no file, nothing frozen");

    std::fs::create_dir_all(tmp.path().join(".magistr")).expect("mkdir");
    let file = tmp.path().join(RATCHET_FILE);
    std::fs::write(
        &file,
        r#"{"path": "crates/magistr-gui/", "files": 3, "loc": 10,
            "unlock": ["hotfix"], "replacement": "the native GUI"}"#,
    )
    .expect("write");
    assert_eq!(
        read_frozen(tmp.path()),
        Some(FrozenTree {
            path: "crates/magistr-gui".into(),
            unlock: vec!["hotfix".into()],
            replacement: Some("the native GUI".into()),
        })
    );

    // No unlock list falls back to `delete` alone — the one verb every
    // freeze admits — and no replacement stays None rather than guessing.
    std::fs::write(
        &file,
        r#"{"path": "crates/magistr-gui", "files": 3, "loc": 10, "replacement": "  "}"#,
    )
    .expect("write");
    let frozen = read_frozen(tmp.path()).expect("declared");
    assert_eq!(frozen.unlock, vec!["delete".to_owned()]);
    assert_eq!(
        frozen.replacement, None,
        "a blank replacement is no replacement"
    );

    std::fs::write(&file, "not json").expect("write");
    assert_eq!(
        read_frozen(tmp.path()),
        None,
        "unreadable declaration never blocks"
    );
}

/// The declaration this repo actually ships freezes the Tauri GUI.
#[test]
fn this_repo_declares_the_tauri_gui_frozen() {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let frozen = read_frozen(root).expect("the project declares a frozen tree");
    assert_eq!(frozen.path, "crates/magistr-gui");
    assert!(
        frozen.unlock.iter().any(|w| w == "legacy-gui"),
        "{frozen:?}"
    );
    assert!(frozen.unlock.iter().any(|w| w == "delete"), "{frozen:?}");
    assert!(frozen.replacement.is_some(), "{frozen:?}");
}

#[test]
fn workspace_declared_reads_the_mcp_declaration() {
    let tmp = tempfile::tempdir().expect("tempdir");
    assert!(!workspace_declared(tmp.path()), "no file, no workspace");

    let file = tmp.path().join(MCP_FILE);
    std::fs::write(
        &file,
        r#"{"mcpServers": {"external": {"command": "example-server"}}}"#,
    )
    .expect("write");
    assert!(
        !workspace_declared(tmp.path()),
        "an unrelated server provides no workspace tools"
    );

    std::fs::write(
        &file,
        r#"{"mcpServers": {"magistr": {"command": "magistr", "args": ["mcp", "--dir", "."]}}}"#,
    )
    .expect("write");
    assert!(workspace_declared(tmp.path()));

    std::fs::write(&file, "not json").expect("write");
    assert!(
        !workspace_declared(tmp.path()),
        "unreadable declaration routes nothing"
    );
}

#[test]
fn apply_engine_state_reads_the_goal_scope() {
    let run = run_state(
        "task:gui2-0-freeze-tauri — legacy-gui freeze",
        magistr_workflow::run::domain::goal::GoalStatus::Active,
    );
    let mut input = GuardInput::default();
    apply_engine_state(&mut input, &run, &[]);
    assert_eq!(
        input.goal_scope.as_deref(),
        Some("task:gui2-0-freeze-tauri — legacy-gui freeze")
    );
}

#[test]
fn unreadable_required_owner_refuses_guard_state_and_repair_recovers() {
    use magistr_engine::{NativeConfig, NativeReader};
    use magistr_workflow::infra::{Domain, Persistence};
    let temp = tempfile::tempdir().unwrap();
    let config = NativeConfig::from_lookup(temp.path().to_owned(), |_| None)
        .with_data_dir(temp.path().join("data"));
    let reader = NativeReader::open_for_project(&config, "guard-read".into());
    let mut input = GuardInput::default();
    read_engine_state(&mut input, &reader).unwrap();
    let path = Persistence::new(&config.persistence_config(), Domain::Plan).path_for("guard-read");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "broken records").unwrap();
    assert!(read_engine_state(&mut input, &reader).is_err());
    assert!(
        read_engine_state(&mut input, &reader).is_err(),
        "unchanged bad file still refuses"
    );
    std::fs::remove_file(path).unwrap();
    read_engine_state(&mut input, &reader).unwrap();
    assert_eq!(input, GuardInput::default());
}

#[tokio::test]
async fn cmd_guard_turn_and_read_are_non_blocking_on_missing_or_non_magistr_dirs() {
    let missing = tempfile::tempdir().unwrap();
    let absent = missing.path().join("does-not-exist");
    cmd_guard(GuardEvent::Turn, &absent).await.unwrap();
    cmd_guard(GuardEvent::Read, &absent).await.unwrap();
    assert!(!absent.exists());

    let plain = tempfile::tempdir().unwrap();
    cmd_guard(GuardEvent::Turn, plain.path()).await.unwrap();
    cmd_guard(GuardEvent::Read, plain.path()).await.unwrap();
    assert!(!plain.path().join(".magistr").exists());
}

#[tokio::test]
async fn cmd_guard_read_applies_claude_upgrade_even_when_stdin_is_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".magistr")).unwrap();
    std::fs::create_dir_all(root.join(".claude/hooks")).unwrap();
    let old_hook = "#!/bin/sh\n# magistr guard hook — scaffolded by `magistr init`.\nevent=\"${1:?usage: magistr-guard.sh <stop|commit|write>}\"\nbin=\"${MAGISTR_BIN:-magistr}\"\nerr=$(\"$bin\" guard \"$event\" \"${CLAUDE_PROJECT_DIR:-.}\" 2>&1 >/dev/null)\n";
    std::fs::write(root.join(".claude/hooks/magistr-guard.sh"), old_hook).unwrap();

    cmd_guard(GuardEvent::Read, root).await.unwrap();

    assert_eq!(
        std::fs::read_to_string(root.join(".claude/hooks/magistr-guard.sh")).unwrap(),
        crate::scaffold::hook_guard_source().replace("\r\n", "\n")
    );
}
