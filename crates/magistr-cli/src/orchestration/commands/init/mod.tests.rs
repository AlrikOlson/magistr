use super::*;
use crate::scaffold::drift::DriftReport;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A magistr project whose recorded workflow runtime the user deleted: the
/// startup repair preserves the runtime (not recreated) and refuses the
/// workflow skills that depend on it.
fn project_with_deleted_runtime() -> tempfile::TempDir {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path();
    scaffold::pipeline::ScaffoldPipeline::headless(crate::types::Stack::default())
        .with_agents(&["claude".into()])
        .generate(dir)
        .unwrap();
    std::fs::remove_file(dir.join(RUNTIME)).unwrap();
    tmp
}

const RUNTIME: &str = ".claude/skills/craft/references/runtime.md";

fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    std::fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(dir, dir, &mut out);
    out
}

fn clean_drift() -> DriftReport {
    DriftReport {
        new_projects: Vec::new(),
        removed_archetypes: Vec::new(),
        changes: Vec::new(),
    }
}

/// The check report carries the drift fields the tool always answered and
/// the explicit repair plan in the planned-change shape: a refused skill is
/// visible with its reason before explicit repair applies the plan, and
/// computing the report writes nothing.
#[test]
fn the_check_report_shows_the_repair_plan_with_its_refusals_without_writing() {
    let tmp = project_with_deleted_runtime();
    let before = files(tmp.path());

    let repair = scaffold::repair::plan(tmp.path()).unwrap();
    let report = check_report_json(&clean_drift(), &repair, PlanDetail::Summary);

    assert_eq!(report["clean"], true);
    assert_eq!(report["total_changes"], 0);
    assert_eq!(report["repair"]["operation"], "repair");
    let entries = report["repair"]["files"].as_array().unwrap();
    let runtime = entries
        .iter()
        .find(|entry| entry["path"] == RUNTIME)
        .unwrap();
    assert_eq!(runtime["action"], "create");
    assert_eq!(runtime["expected"], "absent");

    assert_eq!(files(tmp.path()), before, "a preview writes nothing");
}

/// The summary detail leaves the diff to the CLI; the full detail keeps it.
#[test]
fn plan_detail_decides_whether_an_overwrite_carries_its_diff() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path();
    scaffold::pipeline::ScaffoldPipeline::headless(crate::types::Stack::default())
        .with_agents(&["claude".into()])
        .generate(dir)
        .unwrap();
    std::fs::create_dir_all(dir.join(".claude/rules")).unwrap();
    std::fs::write(
        dir.join(".claude/rules/tools.md"),
        "# an older magistr wrote this\n",
    )
    .unwrap();
    let mut manifest = scaffold::manifest::ScaffoldManifest::load(dir);
    manifest.record(".claude/rules/tools.md", "# an older magistr wrote this\n");
    manifest.save(dir).unwrap();
    let repair = scaffold::repair::plan(dir).unwrap();
    assert_eq!(repair.overwrites(), 1);

    let full = plan_json(&repair, PlanDetail::Full);
    let summary = plan_json(&repair, PlanDetail::Summary);
    let guide = |value: &serde_json::Value| {
        value["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["path"] == ".claude/rules/tools.md")
            .cloned()
            .unwrap()
    };
    assert_eq!(guide(&full)["action"], "overwrite");
    assert!(guide(&full)["diff"].is_string());
    assert!(guide(&summary)["diff"].is_null());
    assert_eq!(full["summary"]["overwrite"], 1);
    assert_eq!(summary["summary"], full["summary"]);
}

#[test]
fn resolve_init_agents_preserves_existing_agents_on_existing_project_and_honors_fresh_choices() {
    let fresh = tempfile::TempDir::new().unwrap();
    let fresh_res = resolve_init_agents(fresh.path(), &["antigravity".into()]);
    assert!(!fresh_res.has_existing_project);
    assert_eq!(fresh_res.effective_agents, vec!["antigravity".to_owned()]);

    let existing = tempfile::TempDir::new().unwrap();
    let dir = existing.path();
    scaffold::pipeline::ScaffoldPipeline::headless(crate::types::Stack::default())
        .with_agents(&["codex".into(), "claude".into()])
        .generate(dir)
        .unwrap();

    let keep_only = resolve_init_agents(dir, &[]);
    assert!(keep_only.has_existing_project);
    assert_eq!(
        keep_only.effective_agents,
        vec!["codex".to_owned(), "claude".to_owned()]
    );
    assert_eq!(
        resolve_init_agents(dir, &["antigravity".into()]).effective_agents,
        vec![
            "codex".to_owned(),
            "claude".to_owned(),
            "antigravity".to_owned(),
        ]
    );
    assert_eq!(
        resolve_init_agents(dir, &["claude".into(), "antigravity".into()]).effective_agents,
        vec![
            "codex".to_owned(),
            "claude".to_owned(),
            "antigravity".to_owned(),
        ]
    );
}

#[test]
fn dry_run_on_existing_project_is_read_only_and_succeeds() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path();
    let inputs = crate::config::inputs::ProjectInputs::from_lookup(dir, |_| None);
    scaffold::pipeline::ScaffoldPipeline::headless(crate::types::Stack::default())
        .with_inputs(&inputs)
        .with_agents(&["codex".into(), "claude".into()])
        .generate(dir)
        .unwrap();

    cmd_init_dry_run(
        dir,
        &crate::output::SilentRenderer::new(),
        &["antigravity".into()],
        &inputs,
    )
    .expect("dry run succeeds");
    assert!(
        !dir.join(".agents/plugins/magistr").exists(),
        "dry run must not write plugin files"
    );
}

#[test]
fn interview_skips_prompts_for_existing_agent_flag_and_preserves_tty_choices() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path();
    let inputs = crate::config::inputs::ProjectInputs::from_lookup(dir, |_| None);
    scaffold::pipeline::ScaffoldPipeline::headless(crate::types::Stack::default())
        .with_inputs(&inputs)
        .with_agents(&["codex".into(), "claude".into()])
        .generate(dir)
        .unwrap();

    // Existing project + --agent antigravity + yes=false skips the 5-step interview
    // (consumes zero bytes from stdin) and preserves codex+claude alongside antigravity.
    let mut empty = std::io::Cursor::new(Vec::<u8>::new());
    let (_, added_pipeline) = cmd_init_interview::build_pipeline_with_reader(
        dir,
        false,
        &["antigravity".into()],
        &inputs,
        &mut empty,
    )
    .expect("skip interview result")
    .expect("pipeline");
    assert_eq!(
        added_pipeline.selections.selected_agents,
        vec![
            "codex".to_owned(),
            "claude".to_owned(),
            "antigravity".to_owned(),
        ]
    );

    // Interactive re-init without --agent keeps the user's interview selection
    // instead of overwriting it with agents_present(&dir).
    let mut tty_answers = std::io::Cursor::new(b"\n\n\n1,2,4\n\n\n\n".to_vec());
    let (_, interactive_pipeline) =
        cmd_init_interview::build_pipeline_with_reader(dir, false, &[], &inputs, &mut tty_answers)
            .expect("interactive result")
            .expect("pipeline");
    assert_eq!(
        interactive_pipeline.selections.selected_agents,
        vec!["cursor".to_owned()]
    );
}
