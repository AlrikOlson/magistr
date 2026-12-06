use super::*;

fn project(dir: &Path, lint_cmd: &str) {
    std::fs::create_dir_all(dir.join(".magistr")).expect("mkdir");
    let config = serde_json::json!({
        "project": {"name": "t", "description": "", "type": "cli"},
        "stack": {"language": "rust", "framework": "none", "package_manager": "cargo",
                  "test_framework": "cargo-nextest", "linter": "clippy", "formatter": "rustfmt"},
        "checks": {"check": "cargo check", "test": "cargo test", "lint": lint_cmd},
        "format": {"command": "cargo fmt", "extensions": ["rs"]},
        "spec": {"file": "PLAN.md", "unchecked_pattern": "^- \\\\[ \\\\]"},
        "state_prefix": "t",
        "reference_repos": [],
        "testing": {"companion_pattern": "{name}.tests.{ext}", "test_dir": "alongside"}
    });
    std::fs::write(dir.join(".magistr/project.json"), config.to_string()).expect("write");
}

fn workspace(dir: &Path, lint_cmd: &str) {
    std::fs::create_dir_all(dir.join(".magistr")).unwrap();
    std::fs::write(
        dir.join(".magistr/workspace.toml"),
        format!(
            "[commands]\n\"check\" = \"cargo check\"\n\"test\" = \"cargo test\"\n\"lint\" = \"{lint_cmd}\"\n\"format\" = \"cargo fmt\"\n"
        ),
    )
    .expect("write");
}

#[test]
fn no_workspace_toml_is_a_warning_pointing_at_init() {
    let tmp = tempfile::tempdir().expect("tempdir");
    project(tmp.path(), "cargo clippy");
    assert_eq!(workspace_drift(tmp.path()), None);
    let check = doctor_check(tmp.path());
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check
            .detail
            .as_deref()
            .unwrap_or("")
            .contains("magistr init")
    );
}

#[test]
fn matching_files_pass() {
    let tmp = tempfile::tempdir().expect("tempdir");
    project(tmp.path(), "cargo clippy");
    workspace(tmp.path(), "cargo clippy");
    assert_eq!(workspace_drift(tmp.path()), Some(vec![]));
    let check = doctor_check(tmp.path());
    assert_eq!(check.status, CheckStatus::Pass);
    assert_eq!(check.name, "workspace-commands");
}

#[test]
fn a_changed_check_is_a_warning_naming_both_sides() {
    let tmp = tempfile::tempdir().expect("tempdir");
    project(tmp.path(), "cargo clippy -- -D warnings");
    workspace(tmp.path(), "cargo clippy");
    let findings = workspace_drift(tmp.path()).expect("comparable");
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(findings[0].contains("`lint` drifted"), "{findings:?}");
    let check = doctor_check(tmp.path());
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check
            .detail
            .as_deref()
            .unwrap_or("")
            .contains("cargo clippy -- -D warnings")
    );
}

#[test]
fn workspace_without_project_json_warns_instead_of_guessing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    workspace(tmp.path(), "cargo clippy");
    assert_eq!(workspace_drift(tmp.path()), None);
    let check = doctor_check(tmp.path());
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check
            .detail
            .as_deref()
            .unwrap_or("")
            .contains("project.json")
    );
}

#[test]
fn scaffold_seeds_workspace_toml_from_existing_project_json_without_drift() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join(".magistr")).expect("mkdir");
    // Simulate a Rust checkout whose .magistr/project.json was customized with
    // custom_checks and a non-Rust formatter command.
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("Cargo.toml");
    let config = serde_json::json!({
        "project": {"name": "demo", "description": "Demo", "type": "application"},
        "stack": {"language": "swift", "framework": "none", "package_manager": "swiftpm",
                  "test_framework": "swift-testing", "linter": "swiftlint", "formatter": "swift-format"},
        "checks": {"check": "scripts/check.sh", "test": "scripts/test.sh", "lint": "scripts/lint.sh"},
        "format": {"command": "swift format format --in-place {file}", "extensions": ["swift"]},
        "state_prefix": "demo",
        "reference_repos": [],
        "testing": {"companion_pattern": "{name}Tests.{ext}", "test_dir": "Tests/"},
        "custom_checks": [
            {"name": "slow-verify", "command": "scripts/test-slow.sh Verify", "required": false}
        ]
    });
    std::fs::write(dir.join(".magistr/project.json"), config.to_string()).expect("project.json");

    let stack = crate::detect::detect_stack(dir).expect("detect");
    crate::scaffold::pipeline::ScaffoldPipeline::headless(stack)
        .with_agents(&["antigravity".to_owned()])
        .generate(dir)
        .expect("generate");

    assert_eq!(workspace_drift(dir), Some(vec![]));
    let check = doctor_check(dir);
    assert_eq!(check.status, CheckStatus::Pass, "{:?}", check.detail);

    // A human-customized [commands] table is never overwritten on re-generate.
    let custom_toml =
        "[commands]\n\"test\" = \"cargo nextest run\"\n\n[edit]\nconfirm_mode = \"token\"\n";
    std::fs::write(dir.join(".magistr/workspace.toml"), custom_toml).expect("custom toml");
    crate::scaffold::pipeline::ScaffoldPipeline::headless(
        crate::detect::detect_stack(dir).expect("detect"),
    )
    .with_agents(&["antigravity".to_owned()])
    .generate(dir)
    .expect("re-generate");
    assert_eq!(
        std::fs::read_to_string(dir.join(".magistr/workspace.toml")).unwrap(),
        custom_toml
    );
}
