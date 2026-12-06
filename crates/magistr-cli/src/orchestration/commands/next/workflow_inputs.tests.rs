use super::*;
use crate::cli::{Cli, Command};
use crate::config::session_selection::SessionSelection;
use clap::Parser;

#[test]
fn workflow_inputs_accepts_antigravity_for_next_and_next_loop() {
    let dir = tempfile::tempdir().unwrap();
    let empty_path = dir.path().join("empty-path");
    std::fs::create_dir_all(&empty_path).unwrap();
    let home = dir.path().join("home");
    let binary = if cfg!(windows) { "agy.exe" } else { "agy" };
    let agy = home.join(".gemini").join("bin").join(binary);
    std::fs::create_dir_all(agy.parent().unwrap()).unwrap();
    std::fs::write(&agy, "").unwrap();
    let config_home = dir.path().join("xdg-config");
    std::fs::create_dir_all(&config_home).unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();

    if !crate::in_env::in_env(&[
        ("PATH", Some(empty_path.as_os_str())),
        ("HOME", Some(home.as_os_str())),
        ("USERPROFILE", Some(home.as_os_str())),
        ("LOCALAPPDATA", None),
        ("XDG_CONFIG_HOME", Some(config_home.as_os_str())),
    ]) {
        return;
    }

    let isolated_config_home = std::env::var("XDG_CONFIG_HOME").expect("isolated XDG_CONFIG_HOME");
    let base_inputs = ProjectInputs::from_lookup(&project, |key| match key {
        "XDG_CONFIG_HOME" => Some(isolated_config_home.clone()),
        _ => None,
    });

    for (args, looping) in [
        (["magistr", "next", "--agent", "antigravity"], false),
        (["magistr", "next-loop", "--agent", "antigravity"], true),
    ] {
        let parsed = Cli::try_parse_from(args).expect("parse workflow CLI flags");
        let options = match parsed.command {
            Some(Command::Next { agent, .. } | Command::NextLoop { agent, .. }) => agent,
            other => panic!("unexpected command: {other:?}"),
        };
        let prepared = options
            .prepare(&base_inputs.for_project(&project), looping, None, false)
            .expect("prepare antigravity workflow selection");
        let validated =
            workflow_inputs(&prepared, looping).expect("workflow_inputs accepts antigravity");
        assert_eq!(
            validated
                .session_selection()
                .map(|selection| selection.agent.as_str()),
            Some("antigravity")
        );
    }
}

#[test]
fn workflow_inputs_accepts_frozen_antigravity_and_rejects_chat_only_agents() {
    let dir = tempfile::tempdir().unwrap();
    let base = ProjectInputs::from_lookup(dir.path(), |_| None);

    for looping in [false, true] {
        let inputs = base.clone().with_session_selection(SessionSelection {
            agent: "antigravity".into(),
            model: None,
            effort: None,
            sources: Default::default(),
        });
        let validated =
            workflow_inputs(&inputs, looping).expect("antigravity is valid for next and next-loop");
        assert_eq!(
            validated
                .session_selection()
                .map(|selection| selection.agent.as_str()),
            Some("antigravity")
        );

        let chat_only = base.clone().with_session_selection(SessionSelection {
            agent: "openai".into(),
            model: None,
            effort: None,
            sources: Default::default(),
        });
        let err = workflow_inputs(&chat_only, looping)
            .expect_err("chat-only agent cannot edit project")
            .to_string();
        assert!(err.contains("antigravity"), "{err}");
    }
}
