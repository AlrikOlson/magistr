//! `magistr guard write` end to end: the frozen tree declared in
//! `.magistr/legacy-gui-ratchet.json` is only writable under a run goal
//! whose scope carries an unlock word. Drives the real binary and the
//! scaffolded hook script against a temp project on a temp magistr
//! store.

#[path = "support/magistr_command.rs"]
mod magistr_command;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use magistr_engine::{NativeConfig, NativeEngines, ProjectAuthority, WriterRole};
use tempfile::TempDir;

const RATCHET: &str = r#"{"path": "crates/magistr-gui", "files": 1, "loc": 1,
    "unlock": ["legacy-gui", "delete"],
    "replacement": "the native GUI (plan gui2-1..gui2-4)"}"#;

struct Project {
    _tmp: TempDir,
    root: PathBuf,
    data_dir: PathBuf,
}

impl Project {
    fn new(frozen: bool) -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let root = tmp.path().join("proj");
        let data_dir = tmp.path().join("workflow-data");
        std::fs::create_dir_all(root.join(".magistr")).expect("mkdir");
        std::fs::create_dir_all(root.join("crates/magistr-gui/src")).expect("mkdir");
        std::fs::write(root.join("crates/magistr-gui/src/App.svelte"), "<div />\n").expect("write");
        std::fs::write(
            root.join(".magistr/project.json"),
            r#"{"project": {"name": "t", "description": "", "type": "cli"},
                "stack": {"language": "rust", "framework": "none", "package_manager": "cargo",
                    "test_framework": "cargo-test", "linter": "clippy", "formatter": "rustfmt"},
                "checks": {"check": "true", "test": "true", "lint": "true"},
                "format": {"extensions": ["rs"], "command": "true"},
                "testing": {"companion_pattern": "{name}.tests.rs", "test_dir": "alongside"},
                "reference_repos": [], "state_prefix": "t",
                "plan_backend": "native"}"#,
        )
        .expect("write");
        if frozen {
            std::fs::write(root.join(".magistr/legacy-gui-ratchet.json"), RATCHET).expect("write");
        }
        Self {
            _tmp: tmp,
            root,
            data_dir,
        }
    }

    /// A host writer on the fixture store; dropped after each mutation so
    /// the guard subprocess (a reader) and the next mutation see it free.
    fn engines(&self) -> NativeEngines {
        let data_dir = self.data_dir.display().to_string();
        let config = NativeConfig::from_lookup(&self.root, |key| {
            (key == "MAGISTR_WORKFLOW_DATA_DIR").then(|| data_dir.clone())
        });
        ProjectAuthority::admit(&config, WriterRole::Host)
            .expect("host admitted")
            .open()
    }

    fn set_goal(&self, scope: &str) {
        self.engines()
            .run_open("goal".into(), vec![], vec![], scope.into())
            .expect("goal");
    }

    fn hook_json(&self, rel: &str) -> String {
        let file = self.root.join(rel);
        serde_json::json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Edit",
            "tool_input": {"file_path": file, "old_string": "a", "new_string": "b"}
        })
        .to_string()
    }

    /// `magistr guard write <root>` with the hook JSON on stdin.
    fn guard(&self, rel: &str) -> Output {
        self.run(
            magistr_command::magistr_command()
                .args(["guard", "write"])
                .arg(&self.root),
            rel,
        )
    }

    /// The scaffolded hook script, pointed at the built binary.
    #[cfg(unix)]
    fn hook_script(&self, rel: &str) -> Output {
        // The scaffold template is the owner of every generated hook; the
        // repository's own copy is generated from it and not tracked.
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("templates/hooks/magistr-guard.sh");
        self.run(
            Command::new("sh")
                .arg(script)
                .arg("write")
                .env("MAGISTR_BIN", env!("CARGO_BIN_EXE_magistr"))
                .env("CLAUDE_PROJECT_DIR", &self.root),
            rel,
        )
    }

    /// `magistr guard <event> <root>` with `hook` on stdin.
    fn guard_event(&self, event: &str, hook: &serde_json::Value) -> Output {
        self.run_hook(
            magistr_command::magistr_command()
                .args(["guard", event])
                .arg(&self.root),
            &hook.to_string(),
        )
    }

    /// Mark every saved run document as written by the previous run-store
    /// version, the state between installing a new binary and restarting
    /// the server that owns the store: readers refuse it until the owner
    /// upgrades it. Only the leading version is read for that decision.
    fn age_run_documents(&self) {
        let current = format!(
            "\"schema_version\":{}",
            magistr_workflow::run::persistence::Persistence::CURRENT_VERSION
        );
        let older = format!(
            "\"schema_version\":{}",
            magistr_workflow::run::persistence::Persistence::CURRENT_VERSION - 1
        );
        let mut aged = 0;
        let mut pending = vec![self.data_dir.join("run")];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).expect("read run store") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("read document");
                if path.extension().is_some_and(|ext| ext == "json") && text.contains(&current) {
                    std::fs::write(&path, text.replacen(&current, &older, 1)).expect("age");
                    aged += 1;
                }
            }
        }
        assert!(
            aged > 0,
            "no run document under {}",
            self.data_dir.display()
        );
    }

    fn run(&self, cmd: &mut Command, rel: &str) -> Output {
        self.run_hook(cmd, &self.hook_json(rel))
    }

    fn run_hook(&self, cmd: &mut Command, hook: &str) -> Output {
        use std::io::Write as _;
        let mut child = cmd
            .env("MAGISTR_WORKFLOW_DATA_DIR", &self.data_dir)
            .env_remove("MAGISTR_WORKFLOW_BROADCAST")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(hook.as_bytes())
            .expect("write stdin");
        child.wait_with_output().expect("wait")
    }
}

fn bash(command: &str) -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": command}
    })
}

/// A store waiting for its one-time upgrade cannot be read until the server
/// that owns it restarts. Only the decisions that read the records may wait
/// for that: everything else goes through, and Stop says why it did not
/// check, so a session is never held while it waits.
#[test]
fn a_store_waiting_for_its_upgrade_holds_only_the_decisions_that_read_it() {
    let project = Project::new(true);
    project.set_goal("task:unrelated");
    project.age_run_documents();

    let other = project.guard_event("commit", &bash("git log -1"));
    assert_eq!(other.status.code(), Some(0), "{}", stderr(&other));
    let outside = project.guard("src/main.rs");
    assert_eq!(outside.status.code(), Some(0), "{}", stderr(&outside));

    let commit = project.guard_event("commit", &bash("git commit -m work"));
    assert_eq!(commit.status.code(), Some(2), "{}", stderr(&commit));
    assert!(
        stderr(&commit).contains("could not be read"),
        "{}",
        stderr(&commit)
    );
    let frozen = project.guard("crates/magistr-gui/src/App.svelte");
    assert_eq!(frozen.status.code(), Some(2), "{}", stderr(&frozen));

    let stop = project.guard_event(
        "stop",
        &serde_json::json!({"hook_event_name": "Stop", "stop_hook_active": false}),
    );
    assert_eq!(stop.status.code(), Some(0), "{}", stderr(&stop));
    assert!(
        stderr(&stop).contains("could not be read"),
        "{}",
        stderr(&stop)
    );
}

#[test]
fn stop_hook_allows_completed_work_with_unrelated_changes_and_exports_disabled() {
    let project = Project::new(false);
    let config_path = project.root.join(".magistr/project.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    config["plan_exports"] = serde_json::json!(false);
    std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    for args in [
        vec!["init", "-q"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "baseline",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&project.root)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let changed = project.root.join("crates/magistr-gui/src/App.svelte");
    std::fs::write(&changed, "other session's work").unwrap();
    std::fs::write(project.root.join("notes.txt"), "untracked notes").unwrap();
    let status = || {
        Command::new("git")
            .args(["status", "--porcelain"])
            .current_dir(&project.root)
            .output()
            .unwrap()
            .stdout
    };
    {
        let engines = project.engines();
        engines
            .run_open(
                "finished work".into(),
                vec![],
                vec![],
                "fix:finished".into(),
            )
            .unwrap();
        engines.run_finish(vec![], None).unwrap();
    }
    // Establish the baseline after the writer has created its ownership files.
    // The stop hook itself must not change project files or Git status.
    let before = status();
    assert!(!before.is_empty());
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("templates/hooks/magistr-guard.sh");
    let out = project.run(
        Command::new("sh")
            .arg(script)
            .arg("stop")
            .env("MAGISTR_BIN", env!("CARGO_BIN_EXE_magistr"))
            .env("CLAUDE_PROJECT_DIR", &project.root),
        "",
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!stderr(&out).contains("stage everything"));
    assert_eq!(status(), before);
    assert_eq!(
        std::fs::read_to_string(changed).unwrap(),
        "other session's work"
    );
    assert!(!project.root.join("PLAN.md").exists());
    assert!(!project.root.join("PLAN.json").exists());
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_write_under_the_frozen_tree_is_denied_under_an_unrelated_goal() {
    let project = Project::new(true);
    project.set_goal("task:acp-reconnect — src/acp/*.rs");
    let out = project.guard("crates/magistr-gui/src/App.svelte");
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("frozen"), "{err}");
    // The declaration's own words reach the agent.
    assert!(err.contains("the native GUI"), "{err}");
    assert!(err.contains("legacy-gui"), "{err}");
}

#[test]
fn a_write_under_the_frozen_tree_is_denied_without_an_goal() {
    let project = Project::new(true);
    let out = project.guard("crates/magistr-gui/src/NewPanel.svelte");
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}

#[test]
fn a_legacy_gui_scoped_goal_unlocks_the_tree() {
    let project = Project::new(true);
    project.set_goal("task:gui2-0-freeze-tauri — legacy-gui freeze");
    let out = project.guard("crates/magistr-gui/src/App.svelte");
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stderr(&out).contains("admitted"), "{}", stderr(&out));
}

#[test]
fn a_delete_scoped_goal_unlocks_the_tree() {
    let project = Project::new(true);
    project.set_goal("task:gui2-4-cutover: delete crates/magistr-gui");
    let out = project.guard("crates/magistr-gui/src-tauri/src/main.rs");
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

#[test]
fn writes_outside_the_frozen_tree_pass() {
    let project = Project::new(true);
    project.set_goal("task:unrelated");
    for rel in [
        "crates/magistr-desktop/src/lib.rs",
        // a sibling that merely shares the prefix
        "crates/magistr-gui-native/src/lib.rs",
        "src/main.rs",
    ] {
        let out = project.guard(rel);
        assert_eq!(out.status.code(), Some(0), "{rel}: {}", stderr(&out));
    }
}

#[test]
fn a_project_without_a_ratchet_declaration_is_never_checkd() {
    let project = Project::new(false);
    project.set_goal("task:unrelated");
    let out = project.guard("crates/magistr-gui/src/App.svelte");
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

#[cfg(unix)]
#[test]
fn the_hook_script_forwards_the_write_event_and_the_block() {
    let project = Project::new(true);
    project.set_goal("task:unrelated");
    let out = project.hook_script("crates/magistr-gui/src/App.svelte");
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("frozen"), "{}", stderr(&out));

    project.set_goal("legacy-gui hotfix: the window will not open");
    let out = project.hook_script("crates/magistr-gui/src/App.svelte");
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

/// The mechanism is not the GUI's: a declaration naming any other tree, with
/// its own unlock word, blocks and admits exactly the same way — which is
/// what makes the next freeze a one-file change.
#[test]
fn the_freeze_is_declared_not_hardcoded() {
    let project = Project::new(true);
    std::fs::write(
        project.root.join(".magistr/legacy-gui-ratchet.json"),
        r#"{"path": "vendor/thing", "files": 1, "loc": 1, "unlock": ["legacy-thing"]}"#,
    )
    .expect("write");
    project.set_goal("task:unrelated");

    // The GUI is no longer the frozen tree.
    let out = project.guard("crates/magistr-gui/src/App.svelte");
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));

    let out = project.guard("vendor/thing/x.rs");
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("legacy-thing"), "{}", stderr(&out));

    project.set_goal("legacy-thing hotfix");
    let out = project.guard("vendor/thing/x.rs");
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

/// The check the hook depends on is wired: the settings template every
/// generated `.claude/settings.json` comes from routes the file-editing tools
/// at `magistr-guard.sh write`. Without the matcher the binary above is never
/// asked. The repository's own setup is generated from this template and not
/// tracked, so the template is the owner under test.
#[test]
fn the_settings_template_wires_the_write_hook() {
    let settings = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("templates/settings.json.tmpl"),
    )
    .expect("read settings.json.tmpl");
    // The permission list placeholder is the template's only non-JSON token.
    let settings = settings.replace("{{mcp_permissions}}", "\"mcp__magistr\"");
    let json: serde_json::Value =
        serde_json::from_str(&settings).expect("settings.json.tmpl is JSON once rendered");
    let matchers = json["hooks"]["PreToolUse"]
        .as_array()
        .expect("PreToolUse hooks");
    let write = matchers
        .iter()
        .find(|entry| {
            entry["matcher"]
                .as_str()
                .is_some_and(|m| m.contains("Edit"))
        })
        .expect("a matcher on the file-editing tools");
    assert_eq!(
        write["matcher"].as_str(),
        Some("Edit|Write|MultiEdit|NotebookEdit")
    );
    assert!(
        write["hooks"][0]["command"]
            .as_str()
            .is_some_and(|c| c.ends_with("magistr-guard.sh write")),
        "{write}"
    );
}
