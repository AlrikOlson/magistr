use super::*;

fn check(required: bool, passed: bool, verified: bool) -> CheckSummary {
    named("check", required, passed, verified)
}

fn named(name: &str, required: bool, passed: bool, verified: bool) -> CheckSummary {
    CheckSummary {
        name: name.into(),
        required,
        passed,
        verified,
    }
}

fn shipped() -> GuardInput {
    GuardInput {
        goal_status: Some("finished".into()),
        steps_total: 3,
        checks: vec![check(true, true, true)],
        ..GuardInput::default()
    }
}

fn in_flight() -> GuardInput {
    GuardInput {
        goal_status: Some("active".into()),
        steps_total: 3,
        ..GuardInput::default()
    }
}

// ── Stop ────────────────────────────────────────────────────────────

#[test]
fn stop_is_silent_while_the_goal_is_in_flight() {
    let input = GuardInput {
        task_in_progress: true,
        ..in_flight()
    };
    assert_eq!(
        evaluate(GuardEvent::Stop, &input),
        GuardVerdict::Allow(None)
    );
}

#[test]
fn stop_is_silent_without_an_goal() {
    let input = GuardInput {
        ..GuardInput::default()
    };
    assert_eq!(
        evaluate(GuardEvent::Stop, &input),
        GuardVerdict::Allow(None)
    );
}

#[test]
fn stop_allows_a_shipped_goal_with_a_clean_tree_and_closed_task() {
    assert_eq!(
        evaluate(GuardEvent::Stop, &shipped()),
        GuardVerdict::Allow(None)
    );
}

#[test]
fn stop_allows_a_shipped_goal_without_claiming_ownership_of_worktree_changes() {
    assert_eq!(
        evaluate(GuardEvent::Stop, &shipped()),
        GuardVerdict::Allow(None)
    );
}

#[test]
fn stop_blocks_a_shipped_goal_whose_task_is_still_in_progress() {
    let input = GuardInput {
        task_in_progress: true,
        ..shipped()
    };
    match evaluate(GuardEvent::Stop, &input) {
        GuardVerdict::Block(reason) => {
            assert!(reason.contains("plan item is still open"), "{reason}");
            assert!(reason.contains("plan_complete_task"), "{reason}");
        }
        other => panic!("expected Block, got {other:?}"),
    }
}

#[test]
fn stop_guidance_preserves_unrelated_changes_and_never_requests_exports() {
    let input = GuardInput {
        task_in_progress: true,
        ..shipped()
    };
    let GuardVerdict::Block(reason) = evaluate(GuardEvent::Stop, &input) else {
        panic!("the goal's own task must be closed");
    };
    assert!(reason.contains("Preserve unrelated changes"), "{reason}");
    assert!(!reason.contains("stage everything"), "{reason}");
    assert!(!reason.contains("PLAN"), "{reason}");
}

#[test]
fn stop_never_blocks_twice_in_one_turn() {
    let input = GuardInput {
        stop_hook_active: true,
        ..shipped()
    };
    assert!(matches!(
        evaluate(GuardEvent::Stop, &input),
        GuardVerdict::Allow(Some(_))
    ));
}

// ── Commit ──────────────────────────────────────────────────────────

#[test]
fn commit_ignores_bash_commands_that_are_not_git_commit() {
    for cmd in [
        "cargo nextest run",
        "git status",
        "git add -A && git log",
        "echo commit",
    ] {
        let input = GuardInput {
            command: Some(cmd.into()),
            checks: vec![check(true, false, true)],
            ..in_flight()
        };
        assert_eq!(
            evaluate(GuardEvent::Commit, &input),
            GuardVerdict::Allow(None),
            "{cmd}"
        );
    }
}

#[test]
fn commit_without_an_goal_is_not_checkd() {
    let input = GuardInput {
        command: Some("git commit -m x".into()),
        ..GuardInput::default()
    };
    assert!(matches!(
        evaluate(GuardEvent::Commit, &input),
        GuardVerdict::Allow(Some(_))
    ));
}

#[test]
fn commit_blocks_when_a_required_check_failed() {
    let input = GuardInput {
        command: Some("git add -A && git commit -m 'feat: x'".into()),
        checks: vec![check(true, true, true), check(true, false, true)],
        ..in_flight()
    };
    match evaluate(GuardEvent::Commit, &input) {
        GuardVerdict::Block(reason) => assert!(reason.contains("FAILED"), "{reason}"),
        other => panic!("expected Block, got {other:?}"),
    }
}

#[test]
fn commit_blocks_when_no_verified_check_exists_for_a_planned_goal() {
    let input = GuardInput {
        command: Some("git commit -q -F -".into()),
        checks: vec![check(true, true, false)], // self-reported only
        ..in_flight()
    };
    match evaluate(GuardEvent::Commit, &input) {
        GuardVerdict::Block(reason) => assert!(reason.contains("verified"), "{reason}"),
        other => panic!("expected Block, got {other:?}"),
    }
}

#[test]
fn commit_allows_after_a_verified_passing_required_check() {
    let input = GuardInput {
        command: Some("git commit -m 'feat: x'".into()),
        // an optional check's failure does not check the commit
        checks: vec![
            named("nextest", true, true, true),
            named("svelte-check", false, false, true),
        ],
        ..in_flight()
    };
    assert_eq!(
        evaluate(GuardEvent::Commit, &input),
        GuardVerdict::Allow(None)
    );
}

#[test]
fn commit_allows_a_shipped_goal_with_its_green_checks() {
    let input = GuardInput {
        command: Some("git commit -m 'docs: plan'".into()),
        ..shipped()
    };
    assert!(matches!(
        evaluate(GuardEvent::Commit, &input),
        GuardVerdict::Allow(Some(_))
    ));
}

// ── Bash routing to workspace ───────────────────────────────────────

fn with_workspace(command: &str) -> GuardInput {
    GuardInput {
        command: Some(command.into()),
        workspace: true,
        project_dir: Some(PathBuf::from("/proj")),
        ..in_flight()
    }
}

#[test]
fn a_workspace_grep_is_routed_to_workspace_whatever_the_checks_say() {
    let input = GuardInput {
        checks: vec![check(true, false, true)],
        ..with_workspace("grep -rn foo src")
    };
    match evaluate(GuardEvent::Commit, &input) {
        GuardVerdict::Block(reason) => assert!(reason.contains("magistr"), "{reason}"),
        other => panic!("expected Block, got {other:?}"),
    }
}

#[test]
fn a_search_outside_the_workspace_passes_even_with_workspace() {
    let input = with_workspace("find /elsewhere -name speech");
    assert_eq!(
        evaluate(GuardEvent::Commit, &input),
        GuardVerdict::Allow(None)
    );
}

#[test]
fn nothing_is_routed_without_workspace_or_a_project_root() {
    let no_workspace = GuardInput {
        workspace: false,
        ..with_workspace("grep -rn foo src")
    };
    let no_root = GuardInput {
        project_dir: None,
        ..with_workspace("grep -rn foo src")
    };
    for input in [no_workspace, no_root] {
        assert_eq!(
            evaluate(GuardEvent::Commit, &input),
            GuardVerdict::Allow(None)
        );
    }
}

#[test]
fn a_git_commit_is_checkd_and_not_routed() {
    let input = with_workspace("git commit -m x");
    match evaluate(GuardEvent::Commit, &input) {
        GuardVerdict::Block(reason) => assert!(reason.contains("verified"), "{reason}"),
        other => panic!("expected Block, got {other:?}"),
    }
}

// ── is_git_commit ───────────────────────────────────────────────────

#[test]
fn is_git_commit_recognises_the_usual_shapes() {
    assert!(is_git_commit("git commit -m x"));
    assert!(is_git_commit("git add -A && git commit -q -F -"));
    assert!(is_git_commit("GIT_AUTHOR_NAME=x git commit -m y"));
    assert!(is_git_commit(
        "/usr/bin/git -c commit.gpgsign=false commit -m y"
    ));
    assert!(is_git_commit("cargo fmt; git commit -am y"));
    assert!(!is_git_commit("git status --porcelain"));
    assert!(!is_git_commit("git log --oneline | cat"));
    assert!(!is_git_commit("echo 'git commit' > notes.txt"));
    assert!(!is_git_commit(""));
}

// ── Commit: latest result per check, shipped goals ──────────────

fn commit_input(status: &str, checks: Vec<CheckSummary>) -> GuardInput {
    GuardInput {
        goal_status: Some(status.into()),
        steps_total: 3,
        checks,
        command: Some("git commit -m x".into()),
        ..GuardInput::default()
    }
}

#[test]
fn commit_allowed_when_a_failed_check_was_re_run_green() {
    let input = commit_input(
        "active",
        vec![
            named("clippy", true, false, true),
            named("clippy", true, true, true),
        ],
    );
    assert_eq!(
        evaluate(GuardEvent::Commit, &input),
        GuardVerdict::Allow(None)
    );
}

#[test]
fn commit_blocked_when_the_latest_run_of_a_check_is_red() {
    let input = commit_input(
        "active",
        vec![
            named("clippy", true, true, true),
            named("clippy", true, false, true),
        ],
    );
    assert!(matches!(
        evaluate(GuardEvent::Commit, &input),
        GuardVerdict::Block(reason) if reason.contains("FAILED")
    ));
}

#[test]
fn commit_blocked_when_another_check_is_still_red() {
    let input = commit_input(
        "active",
        vec![
            named("clippy", true, false, true),
            named("nextest", true, true, true),
        ],
    );
    assert!(matches!(
        evaluate(GuardEvent::Commit, &input),
        GuardVerdict::Block(_)
    ));
}

#[test]
fn commit_is_not_checkd_once_the_run_is_finished() {
    let input = commit_input("finished", vec![named("clippy", true, false, true)]);
    assert!(matches!(
        evaluate(GuardEvent::Commit, &input),
        GuardVerdict::Allow(Some(note)) if note.contains("finished")
    ));
}

// ── Write: frozen tree ──────────────────────────────────────────────

fn frozen() -> FrozenTree {
    FrozenTree {
        path: "crates/magistr-gui".into(),
        unlock: vec!["legacy-gui".into(), "delete".into()],
        replacement: Some("the native GUI (gui2-1..gui2-4)".into()),
    }
}

fn write_input(path: &str, status: Option<&str>, scope: Option<&str>) -> GuardInput {
    GuardInput {
        goal_status: status.map(Into::into),
        goal_scope: scope.map(Into::into),
        steps_total: usize::from(status.is_some()),
        frozen: Some(frozen()),
        write_path: Some(path.into()),
        ..GuardInput::default()
    }
}

#[test]
fn write_is_not_checkd_without_a_frozen_declaration() {
    let input = GuardInput {
        frozen: None,
        ..write_input(
            "crates/magistr-gui/src/App.svelte",
            Some("active"),
            Some("task:unrelated"),
        )
    };
    assert_eq!(
        evaluate(GuardEvent::Write, &input),
        GuardVerdict::Allow(None)
    );
}

#[test]
fn write_is_not_checkd_without_a_file_path() {
    let input = GuardInput {
        write_path: None,
        ..write_input("", Some("active"), Some("task:unrelated"))
    };
    assert_eq!(
        evaluate(GuardEvent::Write, &input),
        GuardVerdict::Allow(None)
    );
}

#[test]
fn write_allows_paths_outside_the_frozen_tree() {
    for path in [
        "crates/magistr-desktop/src/lib.rs",
        // a sibling that merely shares the prefix
        "crates/magistr-gui-native/src/lib.rs",
        "src/main.rs",
        "tests/legacy_gui_guard.rs",
    ] {
        let input = write_input(path, Some("active"), Some("task:unrelated"));
        assert_eq!(
            evaluate(GuardEvent::Write, &input),
            GuardVerdict::Allow(None),
            "{path}"
        );
    }
}

#[test]
fn write_blocks_under_the_frozen_tree_with_an_unrelated_goal() {
    let input = write_input(
        "crates/magistr-gui/src/App.svelte",
        Some("active"),
        Some("task:acp-reconnect — src/acp/*.rs"),
    );
    match evaluate(GuardEvent::Write, &input) {
        GuardVerdict::Block(reason) => {
            assert!(
                reason.contains("crates/magistr-gui/src/App.svelte"),
                "{reason}"
            );
            assert!(reason.contains("frozen"), "{reason}");
            // the declaration's own words, not the code's
            assert!(
                reason.contains("the native GUI (gui2-1..gui2-4)"),
                "{reason}"
            );
            assert!(reason.contains("legacy-gui"), "{reason}");
        }
        other => panic!("expected Block, got {other:?}"),
    }
}

#[test]
fn write_blocks_under_the_frozen_tree_without_an_goal() {
    let input = write_input("crates/magistr-gui/src-tauri/src/main.rs", None, None);
    assert!(matches!(
        evaluate(GuardEvent::Write, &input),
        GuardVerdict::Block(_)
    ));
}

#[test]
fn write_allows_when_the_goal_scope_carries_an_unlock_word() {
    for scope in [
        "task:gui2-0-freeze-tauri — legacy-gui freeze",
        "task:gui2-4-cutover: delete crates/magistr-gui",
        "Legacy-GUI hotfix: the window will not open",
        "DELETE crates/magistr-gui",
    ] {
        let input = write_input(
            "crates/magistr-gui/src/App.svelte",
            Some("open"),
            Some(scope),
        );
        assert!(
            matches!(
                evaluate(GuardEvent::Write, &input),
                GuardVerdict::Allow(Some(note)) if note.contains("frozen")
            ),
            "{scope}"
        );
    }
}

/// A scope only unlocks while the goal is in flight — a shipped one is
/// a record, not a licence.
#[test]
fn write_ignores_the_scope_of_a_shipped_goal() {
    let input = write_input(
        "crates/magistr-gui/src/App.svelte",
        Some("finished"),
        Some("task:gui2-0-freeze-tauri — legacy-gui freeze"),
    );
    assert!(matches!(
        evaluate(GuardEvent::Write, &input),
        GuardVerdict::Block(_)
    ));
}

#[test]
fn write_matches_the_frozen_root_itself() {
    let input = write_input(
        "crates/magistr-gui/README.md",
        Some("active"),
        Some("task:other"),
    );
    assert!(matches!(
        evaluate(GuardEvent::Write, &input),
        GuardVerdict::Block(_)
    ));
}

/// A declaration that names no replacement says nothing about where the work
/// belongs rather than guessing a tree — the message is the declaration's,
/// not the code's.
#[test]
fn write_block_omits_the_replacement_clause_when_none_is_declared() {
    let input = GuardInput {
        frozen: Some(FrozenTree {
            replacement: None,
            ..frozen()
        }),
        ..write_input(
            "crates/magistr-gui/src/App.svelte",
            Some("active"),
            Some("task:unrelated"),
        )
    };
    match evaluate(GuardEvent::Write, &input) {
        GuardVerdict::Block(reason) => {
            assert!(reason.contains("frozen"), "{reason}");
            assert!(!reason.contains("New work belongs"), "{reason}");
        }
        other => panic!("expected Block, got {other:?}"),
    }
}

/// The unlock word is quoted from the declaration into the suggested scope,
/// so the message a second frozen tree prints is right without a code change.
#[test]
fn write_block_suggests_the_declared_unlock_word_as_the_hotfix_scope() {
    let input = GuardInput {
        frozen: Some(FrozenTree {
            path: "vendor/thing".into(),
            unlock: vec!["legacy-thing".into(), "delete".into()],
            replacement: Some("somewhere else".into()),
        }),
        ..write_input("vendor/thing/x.rs", Some("active"), Some("task:unrelated"))
    };
    match evaluate(GuardEvent::Write, &input) {
        GuardVerdict::Block(reason) => {
            assert!(
                reason.contains("run_open(scope: \"legacy-thing:"),
                "{reason}"
            );
            assert!(reason.contains("somewhere else"), "{reason}");
            assert!(!reason.contains("magistr-gui"), "{reason}");
        }
        other => panic!("expected Block, got {other:?}"),
    }
}

#[test]
fn turn_and_read_events_always_allow_even_with_failing_checks_or_frozen_paths() {
    let input = GuardInput {
        task_in_progress: true,
        checks: vec![check(true, false, true)],
        ..write_input(
            "crates/magistr-gui/src/App.svelte",
            Some("finished"),
            Some("task:unrelated"),
        )
    };
    assert_eq!(
        evaluate(GuardEvent::Turn, &input),
        GuardVerdict::Allow(None)
    );
    assert_eq!(
        evaluate(GuardEvent::Read, &input),
        GuardVerdict::Allow(None)
    );
}

// ── Which decisions read the work records ───────────────────────────

fn bash(command: &str) -> GuardInput {
    GuardInput {
        command: Some(command.into()),
        ..GuardInput::default()
    }
}

#[test]
fn only_a_git_commit_among_bash_commands_reads_the_records() {
    assert!(needs_work_records(
        GuardEvent::Commit,
        &bash("cargo fmt && git commit -m work")
    ));
    for command in ["echo ok", "git log -1", "rg needle src"] {
        assert!(
            !needs_work_records(GuardEvent::Commit, &bash(command)),
            "{command}"
        );
    }
}

#[test]
fn only_a_write_under_the_frozen_tree_reads_the_records() {
    let under = write_input("crates/magistr-gui/src/App.svelte", None, None);
    assert!(needs_work_records(GuardEvent::Write, &under));
    let outside = write_input("crates/magistr-gui-native/src/lib.rs", None, None);
    assert!(!needs_work_records(GuardEvent::Write, &outside));
    assert!(!needs_work_records(
        GuardEvent::Write,
        &GuardInput::default()
    ));
}

#[test]
fn a_stop_reads_the_records_once_and_delivery_events_never() {
    assert!(needs_work_records(GuardEvent::Stop, &GuardInput::default()));
    let again = GuardInput {
        stop_hook_active: true,
        ..GuardInput::default()
    };
    assert!(!needs_work_records(GuardEvent::Stop, &again));
    assert!(!needs_work_records(
        GuardEvent::Turn,
        &GuardInput::default()
    ));
    assert!(!needs_work_records(
        GuardEvent::Read,
        &GuardInput::default()
    ));
}

#[test]
fn unreadable_records_hold_a_gate_but_let_a_stop_through_with_the_reason() {
    let error = "Saved work is waiting for a one-time upgrade.";
    for gate in [GuardEvent::Commit, GuardEvent::Write] {
        match unreadable_records(gate, error) {
            GuardVerdict::Block(reason) => assert!(reason.contains(error), "{reason}"),
            other => panic!("expected Block, got {other:?}"),
        }
    }
    match unreadable_records(GuardEvent::Stop, error) {
        GuardVerdict::Allow(Some(note)) => {
            assert!(note.contains(error), "{note}");
            assert!(note.contains("not checked"), "{note}");
        }
        other => panic!("expected Allow with a note, got {other:?}"),
    }
}
