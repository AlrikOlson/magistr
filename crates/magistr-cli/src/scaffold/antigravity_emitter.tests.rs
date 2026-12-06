use super::*;
use crate::config::inputs::ProjectInputs;
use crate::mcp_target::McpTarget;
use crate::scaffold::apply::apply_approved;
use crate::scaffold::manifest::ScaffoldManifest;
use crate::scaffold::pipeline::ScaffoldPipeline;
use crate::scaffold::preview::SetupPlan;
use crate::scaffold::{
    FileAction, Ownership, SetupSeeds, agents_present, generate_with_result, integrations,
    remove_scaffold, repair, scaffold_files, vars,
};
use crate::types::Stack;

fn test_vars() -> HashMap<String, String> {
    vars([("language", "rust")])
}

fn rust_fixture(dir: &std::path::Path) -> Stack {
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"ag-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write Cargo.toml");
    std::fs::create_dir_all(dir.join("src")).expect("create src dir");
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");
    crate::detect::detect_stack(dir).expect("detect Rust stack")
}

fn init_antigravity(dir: &std::path::Path) -> (Stack, Vec<String>) {
    let stack = rust_fixture(dir);
    let written = ScaffoldPipeline::headless(stack.clone())
        .with_agents(&["antigravity".to_owned()])
        .generate(dir)
        .expect("antigravity init");
    (stack, written)
}

#[test]
fn identity_matches_expected_agent_id_and_name() {
    assert_eq!(AntigravityEmitter.id(), "antigravity");
    assert_eq!(AntigravityEmitter.name(), "Antigravity");
}

#[test]
fn plugin_manifest_has_expected_fields_and_trailing_newline() {
    let files = AntigravityEmitter.files(&test_vars());
    let manifest = files
        .iter()
        .find(|file| file.path == ".agents/plugins/magistr/plugin.json")
        .expect("plugin.json emitted");
    assert!(manifest.content.ends_with('\n'));
    let parsed: serde_json::Value = serde_json::from_str(&manifest.content).expect("valid JSON");
    assert!(parsed.is_object(), "plugin.json must be a JSON object");
    assert_eq!(parsed["name"], "magistr");
    assert_eq!(parsed["displayName"], "Magistr");
    assert!(
        parsed["displayName"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "displayName must be non-empty"
    );
    assert_eq!(
        parsed["description"],
        "Plan, workflow, verification and verified source tools for coding agents."
    );
    assert!(
        parsed["description"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "description must be non-empty"
    );
    assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn mcp_config_schema_has_command_args_no_type_twelve_eager_tools_and_length_bounds() {
    let files = AntigravityEmitter.files(&test_vars());
    let mcp = files
        .iter()
        .find(|file| file.path == ".agents/plugins/magistr/mcp_config.json")
        .expect("mcp_config.json emitted");
    assert!(mcp.content.ends_with('\n'));

    let parsed: serde_json::Value = serde_json::from_str(&mcp.content).expect("valid JSON");
    let server = &parsed["mcpServers"]["magistr"];
    let server_obj = server.as_object().expect("magistr server object");
    assert!(!server_obj.contains_key("type"), "must omit type field");
    assert!(server.get("type").is_none(), "must omit type field");

    assert_eq!(server["command"], McpTarget.command());
    assert!(
        server["command"].as_str().is_some_and(|s| !s.is_empty()),
        "command must be a non-empty string"
    );
    assert_eq!(server["args"], serde_json::json!(McpTarget.args(".")));

    let timeout = server["timeoutSeconds"]
        .as_u64()
        .expect("timeoutSeconds integer");
    assert!(
        timeout >= 900,
        "timeoutSeconds must be >= 900, got {timeout}"
    );
    assert_eq!(timeout, 900);

    let tools = server["tools"].as_object().expect("tools object");
    assert_eq!(tools.len(), 12);
    assert_eq!(tools.len(), crate::unified_mcp::DIRECT.len() + 2);
    for tool in [
        "context",
        "search",
        "read",
        "edit",
        "write",
        "arrange_steps",
        "start_step",
        "record_progress",
        "check_step",
        "finish_step",
        "discover",
        "execute",
    ] {
        assert_eq!(tools.get(tool), Some(&serde_json::json!({ "eager": true })));
    }
    for tool in tools.keys() {
        let prefixed = format!("mcp_magistr_magistr_{tool}");
        assert!(
            prefixed.len() <= 64,
            "{prefixed} is {} chars, must be <= 64",
            prefixed.len()
        );
    }

    let mut custom_root = test_vars();
    custom_root.insert("project_root".into(), "/workspace/demo".into());
    custom_root.insert("mcp_timeout_secs".into(), "1800".into());
    let custom_files = AntigravityEmitter.files(&custom_root);
    let custom_mcp = custom_files
        .iter()
        .find(|file| file.path == ".agents/plugins/magistr/mcp_config.json")
        .expect("mcp_config.json emitted");
    let parsed_custom: serde_json::Value =
        serde_json::from_str(&custom_mcp.content).expect("valid JSON");
    assert_eq!(
        parsed_custom["mcpServers"]["magistr"]["args"],
        serde_json::json!(McpTarget.args("/workspace/demo"))
    );
    assert_eq!(
        parsed_custom["mcpServers"]["magistr"]["timeoutSeconds"],
        1800
    );

    let mut lower = test_vars();
    lower.insert("mcp_timeout_secs".into(), "120".into());
    let lower_files = AntigravityEmitter.files(&lower);
    let lower_mcp = lower_files
        .iter()
        .find(|file| file.path == ".agents/plugins/magistr/mcp_config.json")
        .expect("mcp_config.json emitted");
    let parsed_lower: serde_json::Value =
        serde_json::from_str(&lower_mcp.content).expect("valid JSON");
    assert_eq!(parsed_lower["mcpServers"]["magistr"]["timeoutSeconds"], 900);
}

#[test]
fn mcp_timeout_picks_up_higher_project_json_budget_through_setup_plan_and_generate() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path();
    let (stack, _) = init_antigravity(dir);

    let mcp_path = dir.join(".agents/plugins/magistr/mcp_config.json");
    let initial: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&mcp_path).expect("read initial mcp_config"))
            .expect("valid JSON");
    assert_eq!(initial["mcpServers"]["magistr"]["timeoutSeconds"], 900);

    // Raise top-level verification budget in .magistr/project.json to 1800.
    let project_path = dir.join(".magistr/project.json");
    let mut project: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&project_path).expect("read project.json"))
            .expect("valid project.json");
    project["verification"] = serde_json::json!({ "timeout_secs": 1800 });
    std::fs::write(
        &project_path,
        format!("{}\n", serde_json::to_string_pretty(&project).unwrap()),
    )
    .expect("write project.json with 1800 timeout");

    let pipeline =
        ScaffoldPipeline::headless(stack.clone()).with_agents(&["antigravity".to_owned()]);
    let setup_vars = pipeline.template_vars(dir);
    let setup = SetupPlan::compute(dir, &setup_vars, &HashMap::new(), &SetupSeeds::default())
        .expect("compute SetupPlan");
    assert_eq!(setup.vars["mcp_timeout_secs"], "1800");
    let planned_mcp = setup
        .plan
        .get(".agents/plugins/magistr/mcp_config.json")
        .expect("planned mcp_config.json");
    assert_eq!(planned_mcp.action, FileAction::Overwrite);
    let planned_json: serde_json::Value =
        serde_json::from_str(&planned_mcp.new_content).expect("valid planned JSON");
    assert_eq!(
        planned_json["mcpServers"]["magistr"]["timeoutSeconds"],
        1800
    );

    pipeline.generate(dir).expect("re-generate with 1800");
    let updated: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&mcp_path).expect("read updated mcp_config"))
            .expect("valid JSON");
    assert_eq!(updated["mcpServers"]["magistr"]["timeoutSeconds"], 1800);

    // A check-specific timeout higher than the top-level budget also propagates via generate_with_result.
    project["verification"]["checks"] = serde_json::json!({
        "slow-suite": { "timeout_secs": 2400 }
    });
    std::fs::write(
        &project_path,
        format!("{}\n", serde_json::to_string_pretty(&project).unwrap()),
    )
    .expect("write project.json with 2400 check timeout");
    let result = generate_with_result(dir, &setup_vars, &HashMap::new(), &SetupSeeds::default())
        .expect("generate_with_result");
    assert!(
        result
            .updated
            .contains(&".agents/plugins/magistr/mcp_config.json".to_owned()),
        "{result:?}"
    );
    let final_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&mcp_path).expect("read final mcp_config"))
            .expect("valid JSON");
    assert_eq!(final_json["mcpServers"]["magistr"]["timeoutSeconds"], 2400);
}

#[test]
fn mcp_timeout_picks_up_pre_upgrade_verification_gates_budget_through_generate() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join(".magistr")).expect("create .magistr dir");
    std::fs::write(
        dir.join(".magistr/project.json"),
        include_str!("../../../magistr-core/src/config/fixtures/before-check-words-project.json"),
    )
    .expect("write pre-upgrade project.json");

    let mut setup_vars = test_vars();
    setup_vars.insert("selected_agents".into(), "antigravity".into());

    let setup = SetupPlan::compute(dir, &setup_vars, &HashMap::new(), &SetupSeeds::default())
        .expect("compute SetupPlan");
    assert_eq!(setup.vars["mcp_timeout_secs"], "1800");
    assert_eq!(
        setup.vars["check_cmd"],
        "cargo check --workspace --all-targets"
    );
    assert_eq!(setup.vars["test_cmd"], "cargo nextest run --workspace");
    assert_eq!(
        setup.vars["lint_cmd"],
        "cargo clippy --workspace --all-targets -- -D warnings"
    );

    let result = generate_with_result(dir, &setup_vars, &HashMap::new(), &SetupSeeds::default())
        .expect("generate_with_result");
    assert!(
        result
            .created
            .contains(&".agents/plugins/magistr/mcp_config.json".to_owned()),
        "{result:?}"
    );

    let mcp_path = dir.join(".agents/plugins/magistr/mcp_config.json");
    let mcp_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&mcp_path).expect("read mcp_config"))
            .expect("valid JSON");
    assert_eq!(mcp_json["mcpServers"]["magistr"]["timeoutSeconds"], 1800);
}

#[test]
fn rules_have_valid_always_on_frontmatter_and_stay_under_24k_bytes() {
    let mut rich = test_vars();
    rich.insert(
        "ai_conventions".into(),
        "- Use thiserror for library errors\n- Keep unit tests in {name}.tests.rs".into(),
    );
    rich.insert(
        "ai_tips".into(),
        "- Run focused nextest suites before committing".into(),
    );

    for vars in [test_vars(), rich] {
        let files = AntigravityEmitter.files(&vars);
        assert!(
            files
                .iter()
                .all(|file| file.policy == UpdatePolicy::PreserveCustomized)
        );
        let rules: Vec<_> = files
            .iter()
            .filter(|file| file.path.starts_with(".agents/plugins/magistr/rules/"))
            .collect();
        assert_eq!(rules.len(), 3);
        for expected_rule in [
            ".agents/plugins/magistr/rules/workflow.md",
            ".agents/plugins/magistr/rules/conventions.md",
            ".agents/plugins/magistr/rules/tools.md",
        ] {
            assert!(
                rules.iter().any(|file| file.path == expected_rule),
                "missing rule {expected_rule}"
            );
        }
        for file in rules {
            assert!(file.path.ends_with(".md"), "{}", file.path);
            let rest = file
                .content
                .strip_prefix("---\n")
                .unwrap_or_else(|| panic!("{} missing opening YAML frontmatter", file.path));
            let (frontmatter, body) = rest
                .split_once("\n---\n")
                .unwrap_or_else(|| panic!("{} missing closing YAML frontmatter", file.path));
            let fm_lines: Vec<_> = frontmatter.lines().collect();
            assert_eq!(fm_lines, ["trigger: always_on"], "{}", file.path);
            assert!(
                !body.trim().is_empty(),
                "{} must have non-empty body",
                file.path
            );
            assert!(
                file.content.len() < 24_000,
                "{} is {} bytes, must be strictly < 24,000",
                file.path,
                file.content.len()
            );
        }
        let paths: Vec<_> = files.iter().map(|file| file.path).collect();
        assert_eq!(AntigravityEmitter.removable_paths(), paths);
    }
}

#[test]
fn antigravity_only_init_writes_only_plugin_files_and_skips_other_hosts() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path();
    let (_, written) = init_antigravity(dir);

    for expected in AntigravityEmitter.removable_paths() {
        assert!(dir.join(expected).is_file(), "missing {expected}");
        assert!(
            written.iter().any(|path| path == expected),
            "expected {expected} in written list"
        );
    }

    assert!(!dir.join(".mcp.json").exists());
    assert!(!dir.join("CLAUDE.md").exists());
    assert!(!dir.join(".claude").exists());
    assert!(!dir.join("AGENTS.md").exists());
    assert!(!dir.join(".codex").exists());
    assert!(!dir.join(".agents/skills").exists());
    assert!(!dir.join(".cursor").exists());
    assert!(!dir.join(".github").exists());
    assert!(!dir.join(".clinerules").exists());
    assert!(!dir.join(".windsurfrules").exists());
    assert!(!dir.join(".aider.conf.yml").exists());
    assert!(!dir.join(".magistr/instructions.md").exists());
    assert!(!dir.join(".magistr/conventions.md").exists());

    assert_eq!(agents_present(dir), vec!["antigravity".to_owned()]);
}

#[test]
fn antigravity_reinit_is_idempotent_and_preserves_customizations() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path();
    let (stack, _) = init_antigravity(dir);

    let pipeline = ScaffoldPipeline::headless(stack).with_agents(&["antigravity".to_owned()]);
    let vars = pipeline.template_vars(dir);

    // Unchanged re-generate is completely idempotent (only NeverOverwrite config is preserved).
    let first_reinit = generate_with_result(dir, &vars, &HashMap::new(), &SetupSeeds::default())
        .expect("idempotent re-generate");
    assert!(first_reinit.created.is_empty(), "{first_reinit:?}");
    assert!(first_reinit.updated.is_empty(), "{first_reinit:?}");
    assert!(
        !first_reinit
            .preserved
            .iter()
            .any(|p| p.starts_with(".agents/plugins/")),
        "{first_reinit:?}"
    );
    assert!(first_reinit.failed.is_empty(), "{first_reinit:?}");
    for path in AntigravityEmitter.removable_paths() {
        assert!(
            first_reinit.unchanged.iter().any(|p| p == path),
            "expected {path} unchanged: {first_reinit:?}"
        );
    }

    // Customize rule, MCP config, and skill files, then re-generate with a new timeout.
    let custom_rule = ".agents/plugins/magistr/rules/workflow.md";
    let custom_mcp = ".agents/plugins/magistr/mcp_config.json";
    let custom_skill = ".agents/plugins/magistr/skills/next/SKILL.md";
    std::fs::write(dir.join(custom_rule), "custom workflow rule\n").expect("write custom rule");
    std::fs::write(dir.join(custom_mcp), "{\"mcpServers\":{}}\n").expect("write custom mcp");
    std::fs::write(dir.join(custom_skill), "custom next skill\n").expect("write custom skill");

    let mut updated_vars = vars;
    updated_vars.insert("mcp_timeout_secs".into(), "1800".into());
    let second_reinit =
        generate_with_result(dir, &updated_vars, &HashMap::new(), &SetupSeeds::default())
            .expect("re-generate with customizations");
    assert!(second_reinit.updated.is_empty(), "{second_reinit:?}");
    for custom in [custom_rule, custom_mcp, custom_skill] {
        assert!(
            second_reinit.preserved.iter().any(|p| p == custom),
            "expected {custom} preserved: {second_reinit:?}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(dir.join(custom_rule)).unwrap(),
        "custom workflow rule\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(custom_mcp)).unwrap(),
        "{\"mcpServers\":{}}\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(custom_skill)).unwrap(),
        "custom next skill\n"
    );
}

#[test]
fn antigravity_repair_preserves_customizations_and_restores_deleted_files() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path();
    init_antigravity(dir);

    let customized = ".agents/plugins/magistr/rules/workflow.md";
    let missing_mcp = ".agents/plugins/magistr/mcp_config.json";
    let missing_runtime = ".agents/plugins/magistr/skills/craft/references/runtime.md";
    let expected_mcp = std::fs::read_to_string(dir.join(missing_mcp)).expect("read mcp");
    let expected_runtime =
        std::fs::read_to_string(dir.join(missing_runtime)).expect("read runtime");

    std::fs::write(dir.join(customized), "Local Antigravity workflow\n").expect("customize rule");
    std::fs::remove_file(dir.join(missing_mcp)).expect("delete mcp_config.json");
    std::fs::remove_file(dir.join(missing_runtime)).expect("delete runtime.md");

    let prepared =
        repair::prepare(dir, &ProjectInputs::from_lookup(dir, |_| None)).expect("prepare repair");
    assert_eq!(
        prepared.changes().get(customized).unwrap().action,
        FileAction::Preserved
    );
    assert_eq!(
        prepared.changes().get(missing_mcp).unwrap().action,
        FileAction::Create
    );
    assert_eq!(
        prepared.changes().get(missing_runtime).unwrap().action,
        FileAction::Create
    );
    assert!(!dir.join(missing_mcp).exists(), "preview stays read-only");
    assert!(
        !dir.join(missing_runtime).exists(),
        "preview stays read-only"
    );

    let applied = repair::repair(dir).expect("apply repair");
    assert!(applied.contains(&missing_mcp.to_owned()), "{applied:?}");
    assert!(applied.contains(&missing_runtime.to_owned()), "{applied:?}");
    assert_eq!(
        std::fs::read_to_string(dir.join(customized)).unwrap(),
        "Local Antigravity workflow\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(missing_mcp)).unwrap(),
        expected_mcp
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(missing_runtime)).unwrap(),
        expected_runtime
    );
    assert!(!dir.join(".claude").exists());
    assert!(!dir.join(".codex").exists());
    assert!(!dir.join(".mcp.json").exists());
    assert!(repair::repair(dir).expect("second repair").is_empty());
}

#[test]
fn antigravity_selective_apply_records_ownership_hashes_in_manifest() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path();
    let stack = rust_fixture(dir);
    let pipeline = ScaffoldPipeline::headless(stack).with_agents(&["antigravity".to_owned()]);
    let preview = pipeline.preview(dir).expect("preview");

    let selected_paths = [
        ".agents/plugins/magistr/plugin.json",
        ".agents/plugins/magistr/mcp_config.json",
        ".agents/plugins/magistr/rules/tools.md",
        ".agents/plugins/magistr/skills/next/SKILL.md",
    ];
    let selected: Vec<_> = selected_paths
        .iter()
        .map(|path| {
            preview
                .files
                .iter()
                .find(|change| change.path == *path)
                .unwrap_or_else(|| panic!("missing {path} in preview"))
        })
        .collect();

    let receipt = apply_approved(dir, &selected).expect("selective apply");
    assert_eq!(receipt.applied_paths().len(), selected.len());
    assert!(dir.join(".magistr/scaffold-manifest.json").is_file());

    let manifest = ScaffoldManifest::load(dir);
    for change in &selected {
        assert!(
            manifest.files.contains_key(&change.path),
            "missing ownership record for {}",
            change.path
        );
        assert!(
            !manifest.is_customized(&change.path, &change.new_content),
            "recorded hash must match written bytes for {}",
            change.path
        );
        assert!(
            manifest.is_customized(&change.path, "user edit\n"),
            "modified bytes must detect customization for {}",
            change.path
        );
        assert_eq!(
            std::fs::read_to_string(dir.join(&change.path)).unwrap(),
            change.new_content
        );
    }

    let unselected = ".agents/plugins/magistr/rules/workflow.md";
    assert!(!dir.join(unselected).exists());
    assert!(!manifest.files.contains_key(unselected));

    // Ownership records from selective apply allow remove_scaffold to clean up unchanged files.
    remove_scaffold(dir).expect("remove selectively applied files");
    assert!(!dir.join(".agents").exists());
}

#[test]
fn antigravity_integrations_removal_and_remove_scaffold_remove_unchanged_preserve_custom_and_prune()
{
    // 1. integrations::removal_plan + apply_removal with customized file kept and empty dirs pruned.
    let partial = tempfile::tempdir().expect("tempdir");
    let partial_dir = partial.path();
    init_antigravity(partial_dir);
    let customized = ".agents/plugins/magistr/rules/workflow.md";
    std::fs::write(partial_dir.join(customized), "User workflow rule\n").expect("customize rule");

    let plan = integrations::removal_plan(partial_dir).expect("removal plan");
    let customized_change = plan.get(customized).expect("customized entry in plan");
    assert_eq!(customized_change.action, FileAction::Preserved);
    assert_eq!(customized_change.ownership, Ownership::Customized);
    assert_eq!(
        plan.get(".agents/plugins/magistr/plugin.json")
            .unwrap()
            .action,
        FileAction::Remove
    );
    assert_eq!(
        plan.get(".agents/plugins/magistr/mcp_config.json")
            .unwrap()
            .action,
        FileAction::Remove
    );

    integrations::apply_removal(partial_dir, plan).expect("apply removal");
    assert_eq!(
        std::fs::read_to_string(partial_dir.join(customized)).unwrap(),
        "User workflow rule\n"
    );
    assert!(
        !partial_dir
            .join(".agents/plugins/magistr/plugin.json")
            .exists()
    );
    assert!(
        !partial_dir
            .join(".agents/plugins/magistr/mcp_config.json")
            .exists()
    );
    assert!(
        !partial_dir
            .join(".agents/plugins/magistr/rules/tools.md")
            .exists()
    );
    assert!(!partial_dir.join(".agents/plugins/magistr/skills").exists());
    assert!(partial_dir.join(".magistr/project.json").is_file());

    // 2. integrations::removal_plan + apply_removal removes everything and prunes .agents when uncustomized.
    let clean_int = tempfile::tempdir().expect("tempdir");
    init_antigravity(clean_int.path());
    let clean_plan = integrations::removal_plan(clean_int.path()).expect("clean removal plan");
    integrations::apply_removal(clean_int.path(), clean_plan).expect("clean apply removal");
    assert!(!clean_int.path().join(".agents").exists());
    assert!(clean_int.path().join(".magistr/project.json").is_file());

    // 3. remove_scaffold preserves customized + unrecorded files and prunes empty directories.
    let reset_partial = tempfile::tempdir().expect("tempdir");
    let reset_dir = reset_partial.path();
    init_antigravity(reset_dir);
    let custom_conv = ".agents/plugins/magistr/rules/conventions.md";
    let unrecorded = ".agents/plugins/magistr/custom-note.md";
    std::fs::write(reset_dir.join(custom_conv), "Custom conventions\n").expect("customize conv");
    std::fs::write(reset_dir.join(unrecorded), "User note\n").expect("write unrecorded");

    remove_scaffold(reset_dir).expect("remove_scaffold partial");
    assert_eq!(
        std::fs::read_to_string(reset_dir.join(custom_conv)).unwrap(),
        "Custom conventions\n"
    );
    assert_eq!(
        std::fs::read_to_string(reset_dir.join(unrecorded)).unwrap(),
        "User note\n"
    );
    assert!(
        !reset_dir
            .join(".agents/plugins/magistr/plugin.json")
            .exists()
    );
    assert!(!reset_dir.join(".agents/plugins/magistr/skills").exists());
    assert!(!reset_dir.join(".magistr").exists());

    // 4. remove_scaffold removes all files and prunes .agents when nothing is customized.
    let reset_clean = tempfile::tempdir().expect("tempdir");
    init_antigravity(reset_clean.path());
    remove_scaffold(reset_clean.path()).expect("remove_scaffold clean");
    assert!(!reset_clean.path().join(".agents").exists());
    assert!(!reset_clean.path().join(".magistr").exists());
}

#[test]
fn claude_and_codex_init_without_antigravity_emits_no_plugin_dir() {
    assert!(
        scaffold_files(&HashMap::new())
            .iter()
            .all(|file| !file.path.starts_with(".agents/plugins/"))
    );

    for agents in [Vec::new(), vec!["codex".to_owned(), "claude".to_owned()]] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        let stack = rust_fixture(dir);
        let pipeline = ScaffoldPipeline::headless(stack).with_agents(&agents);
        let preview = pipeline.preview(dir).expect("preview");
        assert!(
            preview
                .files
                .iter()
                .all(|file| !file.path.starts_with(".agents/plugins/")),
            "unexpected .agents/plugins path in preview for {agents:?}"
        );
        let written = pipeline.generate(dir).expect("generate");
        assert!(
            written
                .iter()
                .all(|path| !path.starts_with(".agents/plugins/")),
            "unexpected .agents/plugins path written for {agents:?}"
        );
        assert!(!dir.join(".agents/plugins").exists());
        assert!(dir.join(".claude/settings.json").is_file());
        assert!(dir.join("CLAUDE.md").is_file());
        assert!(dir.join(".codex/run").is_file());
        assert!(dir.join(".codex/config.toml").is_file());
        assert!(dir.join("AGENTS.md").is_file());
        assert!(dir.join(".agents/skills/next/SKILL.md").is_file());
        assert!(dir.join(".mcp.json").is_file());

        let present = agents_present(dir);
        assert!(present.contains(&"codex".to_owned()), "{present:?}");
        assert!(present.contains(&"claude".to_owned()), "{present:?}");
        assert!(!present.contains(&"antigravity".to_owned()), "{present:?}");
    }
}

#[test]
fn doctor_check_validates_plugin_and_flags_duplicate_magistr_plugins() {
    use magistr_core::detection::lint::CheckStatus;

    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path();
    init_antigravity(dir);

    let pass = doctor_check(dir);
    assert_eq!(pass.name, "antigravity-plugin");
    assert_eq!(pass.status, CheckStatus::Pass, "{:?}", pass.detail);
    assert!(duplicate_magistr_plugins(dir).is_empty());

    // Unrelated sibling plugin launching another tool is ignored.
    let other_dir = dir.join(".agents/plugins/other-tool");
    std::fs::create_dir_all(&other_dir).expect("mkdir other-tool");
    std::fs::write(other_dir.join("plugin.json"), "{\"name\":\"other-tool\"}\n").unwrap();
    std::fs::write(
        other_dir.join("mcp_config.json"),
        "{\"mcpServers\":{\"other\":{\"command\":\"node\",\"args\":[\"server.js\"]}}}\n",
    )
    .unwrap();
    assert!(duplicate_magistr_plugins(dir).is_empty());
    assert_eq!(doctor_check(dir).status, CheckStatus::Pass);

    // Sibling plugin launching magistr mcp triggers a warning naming it.
    let dup_dir = dir.join(".agents/plugins/magistr-viralviz");
    std::fs::create_dir_all(&dup_dir).expect("mkdir dup");
    std::fs::write(
        dup_dir.join("plugin.json"),
        "{\"name\":\"magistr-viralviz\"}\n",
    )
    .unwrap();
    std::fs::write(
        dup_dir.join("mcp_config.json"),
        "{\"mcpServers\":{\"magistr\":{\"command\":\"C:/tools/magistr/bin/magistr.exe\",\"args\":[\"mcp\",\"--dir\",\".\"]}}}\n",
    )
    .unwrap();
    assert_eq!(
        duplicate_magistr_plugins(dir),
        vec![".agents/plugins/magistr-viralviz".to_owned()]
    );
    let warn = doctor_check(dir);
    assert_eq!(warn.status, CheckStatus::Warn);
    assert!(
        warn.detail
            .as_deref()
            .unwrap_or("")
            .contains(".agents/plugins/magistr-viralviz"),
        "{:?}",
        warn.detail
    );

    // Non-object JSON fails the check.
    std::fs::write(dir.join(".agents/plugins/magistr/plugin.json"), "[]\n")
        .expect("non-object plugin.json");
    let non_obj = doctor_check(dir);
    assert_eq!(non_obj.status, CheckStatus::Fail);
    assert!(
        non_obj
            .detail
            .as_deref()
            .unwrap_or("")
            .contains("plugin.json"),
        "{:?}",
        non_obj.detail
    );

    // Missing file fails the check with Missing detail.
    std::fs::remove_file(dir.join(".agents/plugins/magistr/plugin.json"))
        .expect("remove plugin.json");
    let missing = doctor_check(dir);
    assert_eq!(missing.status, CheckStatus::Fail);
    assert!(
        missing
            .detail
            .as_deref()
            .unwrap_or("")
            .contains("Missing `.agents/plugins/magistr/plugin.json`"),
        "{:?}",
        missing.detail
    );

    // Restore valid plugin.json; malformed mcp_config.json fails the check.
    std::fs::write(
        dir.join(".agents/plugins/magistr/plugin.json"),
        "{\"name\":\"magistr\"}\n",
    )
    .expect("restore plugin.json");
    std::fs::write(
        dir.join(".agents/plugins/magistr/mcp_config.json"),
        "{not json",
    )
    .expect("corrupt mcp_config");
    let fail = doctor_check(dir);
    assert_eq!(fail.status, CheckStatus::Fail);
    assert!(
        fail.detail
            .as_deref()
            .unwrap_or("")
            .contains("mcp_config.json"),
        "{:?}",
        fail.detail
    );
}
