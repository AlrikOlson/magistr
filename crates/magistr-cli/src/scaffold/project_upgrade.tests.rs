use super::*;
use crate::scaffold::pipeline::ScaffoldPipeline;

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    ScaffoldPipeline::headless(crate::types::Stack::default())
        .with_agents(&["codex".into(), "claude".into()])
        .generate(dir.path())
        .unwrap();
    dir
}

fn old_settings(root: &Path) -> String {
    let path = root.join(".magistr/project.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    // Settings saved before the plan words name the plan after the roadmap.
    let settings = doc.as_object_mut().unwrap();
    settings.remove("plan_backend");
    settings.remove("plan_exports");
    doc["roadmap_backend"] = "think-and-ship".into();
    doc["checks"]["check"] = "my-custom-check".into();
    doc["my_extension"] = serde_json::json!({"keep": [1,2,3]});
    let before = format!("{}\n", serde_json::to_string_pretty(&doc).unwrap());
    std::fs::write(path, &before).unwrap();
    before
}

#[test]
fn repair_previews_known_upgrades_then_preserves_custom_values_and_originals() {
    let dir = fixture();
    let root = dir.path();
    let before = old_settings(root);
    let mcp = serde_json::json!({"mcpServers":{
        "magistr":{"command":"magistr","args":["mcp-launch","magistr","."],"type":"stdio","env":{"MY_SETTING":"keep"}},
        "unrelated":{"command":"custom","args":["--keep"]}
    }});
    std::fs::write(root.join(".mcp.json"), mcp.to_string()).unwrap();
    let codex = "# Keep this comment\n[mcp_servers.magistr]\ncommand = 'magistr'\nargs = ['mcp-launch', 'magistr', '.']\nstartup_timeout_sec = 123\n[mcp_servers.unrelated]\ncommand = 'custom'\n";
    std::fs::write(root.join(".codex/config.toml"), codex).unwrap();
    let prepared = crate::scaffold::repair::prepare(
        root,
        &crate::config::inputs::ProjectInputs::from_lookup(root, |_| None),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join(".magistr/project.json")).unwrap(),
        before
    );
    assert!(!root.join(".magistr/upgrades").exists());
    assert_eq!(
        prepared
            .changes()
            .get(".magistr/project.json")
            .unwrap()
            .action,
        FileAction::Overwrite
    );
    prepared.apply().unwrap();
    let doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join(".magistr/project.json")).unwrap())
            .unwrap();
    assert_eq!(doc["plan_backend"], "native");
    assert!(doc.get("roadmap_backend").is_none());
    assert_eq!(doc["checks"]["check"], "my-custom-check");
    assert_eq!(doc["my_extension"], serde_json::json!({"keep":[1,2,3]}));
    let after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join(".mcp.json")).unwrap()).unwrap();
    assert_eq!(
        after["mcpServers"]["magistr"]["args"],
        serde_json::json!(["mcp", "--dir", "."])
    );
    assert_eq!(
        after["mcpServers"]["magistr"]["env"],
        mcp["mcpServers"]["magistr"]["env"]
    );
    assert_eq!(
        after["mcpServers"]["unrelated"],
        mcp["mcpServers"]["unrelated"]
    );
    let after = std::fs::read_to_string(root.join(".codex/config.toml")).unwrap();
    assert!(after.contains("# Keep this comment"));
    let parsed: toml::Value = toml::from_str(&after).unwrap();
    assert_eq!(
        parsed["mcp_servers"]["magistr"]["startup_timeout_sec"].as_integer(),
        Some(123)
    );
    assert_eq!(
        parsed["mcp_servers"]["magistr"]["args"][0].as_str(),
        Some("mcp")
    );
    let hash = crate::scaffold::manifest::content_hash(&before);
    assert_eq!(
        std::fs::read_to_string(root.join(format!(
            ".magistr/upgrades/configuration/{hash}/.magistr/project.json"
        )))
        .unwrap(),
        before
    );
    assert!(ProjectUpgrade::plan(root).unwrap().files.is_empty());
    assert!(crate::scaffold::repair::repair(root).unwrap().is_empty());
}

#[test]
fn automatic_apply_is_idempotent_and_does_not_generate_other_setup_files() {
    let dir = fixture();
    let before = old_settings(dir.path());
    std::fs::remove_file(dir.path().join(".claude/rules/tools.md")).unwrap();
    ProjectUpgrade::apply(dir.path()).unwrap();
    let after = std::fs::read(dir.path().join(".magistr/project.json")).unwrap();
    ProjectUpgrade::apply(dir.path()).unwrap();
    assert_eq!(
        std::fs::read(dir.path().join(".magistr/project.json")).unwrap(),
        after
    );
    assert!(!dir.path().join(".claude/rules/tools.md").exists());
    assert_ne!(after, before.as_bytes());
}

#[test]
fn unknown_config_and_backup_conflicts_leave_originals_untouched() {
    let dir = fixture();
    let before = old_settings(dir.path());
    let hash = crate::scaffold::manifest::content_hash(&before);
    let backup = dir.path().join(format!(
        ".magistr/upgrades/configuration/{hash}/.magistr/project.json"
    ));
    std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
    std::fs::write(backup, "different").unwrap();
    assert!(ProjectUpgrade::apply(dir.path()).is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".magistr/project.json")).unwrap(),
        before
    );
    let invalid = before.replace("think-and-ship", "unknown-backend");
    std::fs::write(dir.path().join(".magistr/project.json"), &invalid).unwrap();
    assert!(crate::scaffold::repair::plan(dir.path()).is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".magistr/project.json")).unwrap(),
        invalid
    );
}

#[test]
fn custom_transports_stay_custom_and_known_launchers_keep_extra_options() {
    for command in ["wrapper", "bun"] {
        let before = serde_json::json!({"command":command,"args":["mcp-launch","magistr","."],"env":{"KEEP":"yes"}});
        let mut after = before.clone();
        assert!(!ProjectUpgrade::connection(&mut after));
        assert_eq!(after, before);
    }
    let mut entry = serde_json::json!({"command":"/opt/bin/magistr","args":["mcp-launch","magistr","/project with spaces"],"env":{"KEEP":"yes"}});
    assert!(ProjectUpgrade::connection(&mut entry));
    assert_eq!(
        entry["args"],
        serde_json::json!(["mcp", "--dir", "/project with spaces"])
    );
    assert_eq!(entry["env"]["KEEP"], "yes");
}

#[test]
fn initial_setup_adopts_the_saved_identity_without_mutating_its_original() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".think-and-ship")).unwrap();
    let original = r#"{"id":"existing-project"}"#;
    std::fs::write(root.join(".think-and-ship/project.json"), original).unwrap();
    ScaffoldPipeline::headless(crate::types::Stack::default())
        .generate(root)
        .unwrap();
    let document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join(".magistr/project.json")).unwrap())
            .unwrap();
    assert_eq!(document["project"]["id"], "existing-project");
    assert!(
        root.join(magistr_engine::native::WorkflowUpgrade::REQUEST)
            .is_file()
    );
    assert_eq!(
        std::fs::read_to_string(root.join(".think-and-ship/project.json")).unwrap(),
        original
    );
}

#[test]
fn an_older_declared_identity_is_pinned_with_its_upgrade_request_before_settings() {
    let dir = fixture();
    let root = dir.path();
    let path = root.join(".magistr/project.json");
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    document["project"].as_object_mut().unwrap().remove("id");
    std::fs::write(&path, document.to_string()).unwrap();
    std::fs::create_dir(root.join(".think-and-ship")).unwrap();
    std::fs::write(
        root.join(".think-and-ship/project.json"),
        r#"{"id":"older-project"}"#,
    )
    .unwrap();
    let prepared = crate::scaffold::repair::prepare(
        root,
        &crate::config::inputs::ProjectInputs::from_lookup(root, |_| None),
    )
    .unwrap();
    assert_eq!(
        prepared.changes().files[0].path,
        magistr_engine::native::WorkflowUpgrade::REQUEST
    );
    assert!(
        !root
            .join(magistr_engine::native::WorkflowUpgrade::REQUEST)
            .exists()
    );
    prepared.apply().unwrap();
    let updated: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(updated["project"]["id"], "older-project");
    let request: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join(magistr_engine::native::WorkflowUpgrade::REQUEST)).unwrap(),
    )
    .unwrap();
    assert_eq!(request["project_id"], "older-project");
    assert_eq!(request["complete"], false);
    assert!(ProjectUpgrade::plan(root).unwrap().files.is_empty());
}

#[test]
fn a_yaml_plan_saved_before_the_plan_words_moves_to_its_current_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let before = "title: Saved\n# keep this note\nphases:\n  - id: one\n    name: One\n    status: pending\n  - id: two\n    name: Two\n    status: blocked\n  - id: three\n    name: Three\n    status: done\n";
    std::fs::write(root.join(".magistr-roadmap.yml"), before).unwrap();
    ProjectUpgrade::apply(root).unwrap();
    assert!(!root.join(".magistr-roadmap.yml").exists());
    let after = std::fs::read_to_string(root.join(".magistr-plan.yml")).unwrap();
    assert_eq!(
        after,
        "title: Saved\n# keep this note\nphases:\n  - id: one\n    name: One\n    status: to_do\n  - id: two\n    name: Two\n    status: waiting\n  - id: three\n    name: Three\n    status: done\n"
    );
    let store = magistr_core::plan::yaml_store::YamlStore::load(root.join(".magistr-plan.yml"))
        .expect("the current reader accepts the converted plan");
    assert_eq!(store.index().plan().phases.len(), 3);
    let hash = crate::scaffold::manifest::content_hash(before);
    assert_eq!(
        std::fs::read_to_string(root.join(format!(
            ".magistr/upgrades/configuration/{hash}/.magistr-roadmap.yml"
        )))
        .unwrap(),
        before,
        "the original is kept"
    );
    assert!(ProjectUpgrade::plan(root).unwrap().files.is_empty());
}

#[test]
fn a_yaml_plan_in_both_files_is_left_for_the_owner() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join(".magistr-roadmap.yml"),
        "title: Old\nphases: []\n",
    )
    .unwrap();
    std::fs::write(root.join(".magistr-plan.yml"), "title: New\nphases: []\n").unwrap();
    assert!(ProjectUpgrade::plan(root).is_err());
    assert!(root.join(".magistr-roadmap.yml").exists());
}

fn legacy_guard_script() -> &'static str {
    "#!/bin/sh\n# magistr guard hook — scaffolded by `magistr init`.\nevent=\"${1:?usage: magistr-guard.sh <stop|commit|write>}\"\nbin=\"${MAGISTR_BIN:-magistr}\"\nerr=$(\"$bin\" guard \"$event\" \"${CLAUDE_PROJECT_DIR:-.}\" 2>&1 >/dev/null)\nexit $?\n"
}

fn legacy_claude_settings() -> serde_json::Value {
    serde_json::json!({
        "customTopLevel": { "flag": true },
        "permissions": {
            "allow": ["Read", "Bash(cargo:*)"],
            "deny": ["Bash(git stash:*)"]
        },
        "hooks": {
            "Stop": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh stop",
                            "timeout": 15
                        }
                    ]
                }
            ],
            "PreToolUse": [
                {
                    "matcher": "Bash",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh commit",
                            "timeout": 15
                        }
                    ]
                },
                {
                    "matcher": "Edit|Write|MultiEdit|NotebookEdit",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh write",
                            "timeout": 15
                        }
                    ]
                },
                {
                    "matcher": "WebFetch",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "custom-fetch-check.sh",
                            "timeout": 5
                        }
                    ]
                }
            ],
            "UserPromptSubmit": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": "custom-prompt-banner.sh",
                            "timeout": 5
                        }
                    ]
                }
            ]
        }
    })
}

#[test]
fn claude_settings_and_guard_hook_upgrade_automatically_while_preserving_custom_entries() {
    let dir = fixture();
    let root = dir.path();

    let settings_before = format!(
        "{}\n",
        serde_json::to_string_pretty(&legacy_claude_settings()).unwrap()
    );
    let hook_before = legacy_guard_script();
    std::fs::write(root.join(".claude/settings.json"), &settings_before).unwrap();
    std::fs::write(root.join(".claude/hooks/magistr-guard.sh"), hook_before).unwrap();

    ProjectUpgrade::apply(root).unwrap();

    // Originals are preserved under .magistr/upgrades/configuration/{hash}/...
    let settings_hash = crate::scaffold::manifest::content_hash(&settings_before);
    assert_eq!(
        std::fs::read_to_string(root.join(format!(
            ".magistr/upgrades/configuration/{settings_hash}/.claude/settings.json"
        )))
        .unwrap(),
        settings_before
    );
    let hook_hash = crate::scaffold::manifest::content_hash(hook_before);
    assert_eq!(
        std::fs::read_to_string(root.join(format!(
            ".magistr/upgrades/configuration/{hook_hash}/.claude/hooks/magistr-guard.sh"
        )))
        .unwrap(),
        hook_before
    );

    // Settings gained UserPromptSubmit (turn) and PostToolUse (Read -> read) while preserving custom entries.
    let upgraded_settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join(".claude/settings.json")).unwrap())
            .unwrap();
    assert_eq!(
        upgraded_settings["customTopLevel"],
        serde_json::json!({ "flag": true })
    );
    assert_eq!(
        upgraded_settings["permissions"],
        legacy_claude_settings()["permissions"]
    );
    assert_eq!(
        upgraded_settings["hooks"]["PreToolUse"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    let ups = upgraded_settings["hooks"]["UserPromptSubmit"]
        .as_array()
        .unwrap();
    assert_eq!(ups.len(), 2);
    assert_eq!(ups[0]["hooks"][0]["command"], "custom-prompt-banner.sh");
    assert_eq!(
        ups[1]["hooks"][0]["command"],
        "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh turn"
    );
    assert_eq!(ups[1]["hooks"][0]["timeout"], 15);

    let post = upgraded_settings["hooks"]["PostToolUse"]
        .as_array()
        .unwrap();
    assert_eq!(post.len(), 1);
    assert_eq!(post[0]["matcher"], "Read");
    assert_eq!(
        post[0]["hooks"][0]["command"],
        "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh read"
    );
    assert_eq!(post[0]["hooks"][0]["timeout"], 15);

    assert_eq!(
        std::fs::read_to_string(root.join(".claude/hooks/magistr-guard.sh")).unwrap(),
        crate::scaffold::hook_guard_source().replace("\r\n", "\n")
    );

    // Idempotent on repeat calls.
    assert!(ProjectUpgrade::plan(root).unwrap().files.is_empty());
    let settings_bytes = std::fs::read(root.join(".claude/settings.json")).unwrap();
    let hook_bytes = std::fs::read(root.join(".claude/hooks/magistr-guard.sh")).unwrap();
    ProjectUpgrade::apply(root).unwrap();
    assert_eq!(
        std::fs::read(root.join(".claude/settings.json")).unwrap(),
        settings_bytes
    );
    assert_eq!(
        std::fs::read(root.join(".claude/hooks/magistr-guard.sh")).unwrap(),
        hook_bytes
    );

    // Since settings.json was customized relative to the manifest, repair still preserves it.
    let prepared = crate::scaffold::repair::prepare(
        root,
        &crate::config::inputs::ProjectInputs::from_lookup(root, |_| None),
    )
    .unwrap();
    assert_eq!(
        prepared
            .changes()
            .get(".claude/settings.json")
            .unwrap()
            .action,
        FileAction::Preserved
    );
}

#[test]
fn upgrade_keeps_uncustomized_claude_files_clean_for_repair_and_ignores_unrelated_or_missing() {
    let dir = fixture();
    let root = dir.path();

    // Simulate an older uncustomized installation whose hashes match the manifest.
    let old_settings_doc = r#"{"permissions":{"allow":["Read"],"deny":[]},"hooks":{"Stop":[{"hooks":[{"type":"command","command":"\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/magistr-guard.sh stop","timeout":15}]}]}}"#;
    let old_hook = legacy_guard_script().replace('\n', "\r\n");
    std::fs::write(root.join(".claude/settings.json"), old_settings_doc).unwrap();
    std::fs::write(root.join(".claude/hooks/magistr-guard.sh"), &old_hook).unwrap();
    let mut manifest = crate::scaffold::manifest::ScaffoldManifest::load(root);
    manifest.record(".claude/settings.json", old_settings_doc);
    manifest.record(".claude/hooks/magistr-guard.sh", &old_hook);
    manifest.save(root).unwrap();

    ProjectUpgrade::apply(root).unwrap();
    assert!(ProjectUpgrade::plan(root).unwrap().files.is_empty());

    let prepared = crate::scaffold::repair::prepare(
        root,
        &crate::config::inputs::ProjectInputs::from_lookup(root, |_| None),
    )
    .unwrap();
    assert_eq!(
        prepared
            .changes()
            .get(".claude/hooks/magistr-guard.sh")
            .unwrap()
            .action,
        FileAction::Unchanged
    );
    assert_ne!(
        prepared
            .changes()
            .get(".claude/settings.json")
            .unwrap()
            .action,
        FileAction::Preserved,
        "upgraded uncustomized settings must not look customized to repair"
    );

    crate::scaffold::repair::repair(root).unwrap();
    assert!(crate::scaffold::repair::repair(root).unwrap().is_empty());

    // Unrelated .claude/settings.json and custom magistr-guard.sh are left untouched.
    let custom_dir = tempfile::tempdir().unwrap();
    let custom_root = custom_dir.path();
    std::fs::create_dir_all(custom_root.join(".claude/hooks")).unwrap();
    let unrelated_settings =
        "{\"hooks\":{\"Stop\":[{\"hooks\":[{\"type\":\"command\",\"command\":\"other.sh\"}]}]}}\n";
    let custom_hook = "#!/bin/sh\necho custom hook\n";
    std::fs::write(
        custom_root.join(".claude/settings.json"),
        unrelated_settings,
    )
    .unwrap();
    std::fs::write(
        custom_root.join(".claude/hooks/magistr-guard.sh"),
        custom_hook,
    )
    .unwrap();
    ProjectUpgrade::apply(custom_root).unwrap();
    assert_eq!(
        std::fs::read_to_string(custom_root.join(".claude/settings.json")).unwrap(),
        unrelated_settings
    );
    assert_eq!(
        std::fs::read_to_string(custom_root.join(".claude/hooks/magistr-guard.sh")).unwrap(),
        custom_hook
    );

    // Codex-only / non-Claude projects never have .claude/ created.
    let codex_dir = tempfile::tempdir().unwrap();
    ScaffoldPipeline::headless(crate::types::Stack::default())
        .with_agents(&["codex".into()])
        .generate(codex_dir.path())
        .unwrap();
    assert!(!codex_dir.path().join(".claude").exists());
    ProjectUpgrade::apply(codex_dir.path()).unwrap();
    assert!(!codex_dir.path().join(".claude").exists());
}

#[test]
fn claude_settings_upgrade_skips_non_magistr_and_unrendered_templates_but_rejects_corrupt_magistr_json()
 {
    for non_magistr in ["old", r#"{ /* comment */ "hooks": {} }"#] {
        assert_eq!(
            ProjectUpgrade::content(".claude/settings.json", non_magistr).unwrap(),
            None,
            "non-Magistr settings `{non_magistr}` should be skipped"
        );
    }

    let unrendered = include_str!("../../templates/settings.json.tmpl");
    assert!(unrendered.contains("{{mcp_permissions}}"));
    assert!(unrendered.contains("magistr-guard.sh"));
    assert_eq!(
        ProjectUpgrade::content(".claude/settings.json", unrendered).unwrap(),
        None,
        "unrendered template settings should be skipped"
    );

    let corrupt =
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"magistr-guard.sh stop"}}]}"#;
    assert!(
        ProjectUpgrade::content(".claude/settings.json", corrupt).is_err(),
        "malformed JSON referencing magistr-guard.sh must fail closed"
    );

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::fs::write(
        root.join(".claude/settings.json"),
        r#"{ /* comment */ "hooks": {} }"#,
    )
    .unwrap();
    assert!(ProjectUpgrade::plan(root).unwrap().files.is_empty());

    std::fs::write(root.join(".claude/settings.json"), corrupt).unwrap();
    assert!(ProjectUpgrade::plan(root).is_err());
}
