use super::*;
use std::collections::BTreeSet;

fn skill_names(files: &[ScaffoldFile]) -> BTreeSet<&str> {
    files
        .iter()
        .filter(|file| file.path.ends_with("/SKILL.md"))
        .map(|file| {
            let metadata = file.content.strip_prefix("---\n").expect("frontmatter");
            let metadata = metadata.split_once("\n---\n").expect("frontmatter end").0;
            let name = metadata
                .lines()
                .find_map(|line| line.strip_prefix("name: "))
                .expect("skill name");
            assert!(
                metadata
                    .lines()
                    .any(|line| line.starts_with("description: "))
            );
            assert_eq!(file.path.rsplit('/').nth(1), Some(name));
            name
        })
        .collect()
}

#[test]
fn each_host_discovers_the_same_nine_skills() {
    let codex = WorkflowSkills::codex_files();
    let claude = WorkflowSkills::claude_files();
    let antigravity = WorkflowSkills::antigravity_files();
    let expected = BTreeSet::from([
        "craft",
        "init",
        "next",
        "next-loop",
        "roadmap",
        "roadmap-refresh",
        "signals",
        "validate",
        "workspace-routing",
    ]);
    assert_eq!(skill_names(&codex), expected);
    assert_eq!(skill_names(&claude), expected);
    assert_eq!(skill_names(&antigravity), expected);
    assert!(
        codex
            .iter()
            .all(|file| file.path.starts_with(".agents/skills/"))
    );
    assert!(
        claude
            .iter()
            .all(|file| file.path.starts_with(".claude/skills/"))
    );
    assert!(
        antigravity
            .iter()
            .all(|file| file.path.starts_with(".agents/plugins/magistr/skills/"))
    );
    assert_eq!(
        codex.len(),
        11,
        "nine skills, shared runtime, and Rust patterns reference"
    );
    assert_eq!(claude.len(), 11);
    assert_eq!(antigravity.len(), 11);
}

#[test]
fn customized_codex_skills_and_their_reference_survive_reinit() {
    let files = WorkflowSkills::codex_files();
    assert!(!files.is_empty());
    assert!(
        files
            .iter()
            .all(|file| matches!(file.policy, UpdatePolicy::PreserveCustomized))
    );
    assert!(
        files
            .iter()
            .all(|file| !crate::scaffold::is_executable_path(file.path))
    );
}

#[test]
fn workflow_semantics_are_identical_across_hosts() {
    let codex = WorkflowSkills::codex_files();
    let claude = WorkflowSkills::claude_files();
    let antigravity = WorkflowSkills::antigravity_files();
    let names = skill_names(&claude);
    for ((codex, claude), antigravity) in codex.iter().zip(&claude).zip(&antigravity) {
        let rel = codex.path.strip_prefix(".agents/");
        assert_eq!(rel, claude.path.strip_prefix(".claude/"));
        assert_eq!(
            rel,
            antigravity.path.strip_prefix(".agents/plugins/magistr/")
        );
        if codex.path.ends_with("runtime.md") {
            let codex_shared = codex
                .content
                .split_once("<!-- Host adapter -->")
                .expect("adapter")
                .0;
            let claude_shared = claude
                .content
                .split_once("<!-- Host adapter -->")
                .expect("adapter")
                .0;
            let antigravity_shared = antigravity
                .content
                .split_once("<!-- Host adapter -->")
                .expect("adapter")
                .0;
            assert_eq!(codex_shared, claude_shared);
            assert_eq!(codex_shared, antigravity_shared);
            assert_ne!(codex.content, claude.content, "host mechanics differ");
            assert_ne!(codex.content, antigravity.content, "host mechanics differ");
            assert_ne!(claude.content, antigravity.content, "host mechanics differ");
        } else if codex.path.ends_with("workspace-routing/SKILL.md") {
            assert_eq!(codex.content, claude.content);
            assert_eq!(codex.content, antigravity.content);
            assert!(
                codex
                    .content
                    .starts_with(super::super::STATIC_SKILL_MAGISTR_WORKSPACE_ROUTING.trim_end())
            );
        } else if codex
            .path
            .ends_with("workspace-routing/references/rust-patterns.md")
        {
            assert_eq!(codex.content, claude.content);
            assert_eq!(codex.content, antigravity.content);
            assert_eq!(
                codex.content,
                super::super::STATIC_SKILL_MAGISTR_WORKSPACE_ROUTING_RUST_PATTERNS
            );
        } else {
            let mut normalized = codex.content.clone();
            for name in &names {
                normalized = normalized.replace(&format!("${name}"), &format!("/{name}"));
            }
            assert_eq!(normalized, claude.content, "{}", codex.path);
            assert_eq!(normalized, antigravity.content, "{}", antigravity.path);
        }
        assert!(
            !codex.content.contains("{{"),
            "unexpanded token in {}",
            codex.path
        );
        assert!(
            !claude.content.contains("{{"),
            "unexpanded token in {}",
            claude.path
        );
        assert!(
            !antigravity.content.contains("{{"),
            "unexpanded token in {}",
            antigravity.path
        );
    }
}

#[test]
fn next_loop_requires_a_fresh_host_session_between_tasks() {
    let mut checked = 0;
    for file in WorkflowSkills::codex_files()
        .into_iter()
        .chain(WorkflowSkills::claude_files())
        .chain(WorkflowSkills::antigravity_files())
    {
        if !file.path.ends_with("next-loop/SKILL.md") {
            continue;
        }
        checked += 1;
        assert!(
            file.content.contains("one agent session completes one"),
            "{} must define one task per session",
            file.path
        );
        assert!(
            file.content.contains("Stop the") && file.content.contains("current agent session"),
            "{} must require a session stop",
            file.path
        );
        assert!(
            file.content.contains("Do not invoke")
                && file.content.contains("again in this context"),
            "{} must forbid same-context chaining",
            file.path
        );
        assert!(
            file.content.contains("only from a fresh agent session"),
            "{} must require a fresh host session",
            file.path
        );
    }
    assert_eq!(checked, 3, "next-loop skill checked across all three hosts");
}

#[test]
fn generated_next_skills_use_the_native_iteration_recovery_contract() {
    let guidance = magistr_engine::prompt::PromptConfig::NEXT_RECOVERY_GUIDANCE.trim_end();
    let skills = WorkflowSkills::codex_files()
        .into_iter()
        .chain(WorkflowSkills::claude_files())
        .chain(WorkflowSkills::antigravity_files())
        .filter(|file| file.path.ends_with("/next/SKILL.md"))
        .collect::<Vec<_>>();
    assert_eq!(skills.len(), 3);
    for skill in skills {
        assert_eq!(skill.content.matches(guidance).count(), 1, "{}", skill.path);
        assert!(!skill.content.contains("{{next_recovery_guidance}}"));
        assert!(
            skill.content.find(guidance) < skill.content.find("## Research and plan"),
            "{} must recover before creating a plan",
            skill.path,
        );
    }
}

#[test]
fn generated_reasoning_guidance_is_shared_by_every_instruction_surface() {
    let guidance = magistr_engine::prompt::PromptConfig::REASONING_GUIDANCE;
    let guide = super::super::tool_guide::build_tool_guide();
    let section = super::super::workflow::build_section(&Default::default());
    let runtimes = WorkflowSkills::codex_files()
        .into_iter()
        .chain(WorkflowSkills::claude_files())
        .chain(WorkflowSkills::antigravity_files())
        .filter(|file| file.path.ends_with("runtime.md"));
    let mut surfaces = vec![guide, section];
    surfaces.extend(runtimes.map(|file| file.content));
    assert_eq!(surfaces.len(), 5);
    for content in surfaces {
        assert_eq!(content.matches(guidance).count(), 1, "{content}");
        assert!(!content.contains("{{reasoning_guidance}}"));
        assert!(!content.contains("open and close every iteration"));
        assert!(!content.contains("record your reasoning (open)"));
        assert!(!content.contains("record outcome (close)"));
    }
}

#[test]
fn every_generated_relative_workflow_link_resolves() {
    let temporary = tempfile::tempdir().expect("tempdir");
    for files in [
        WorkflowSkills::codex_files(),
        WorkflowSkills::claude_files(),
        WorkflowSkills::antigravity_files(),
    ] {
        for file in &files {
            let path = temporary.path().join(file.path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, &file.content).expect("write");
        }
        for file in &files {
            for after in file.content.split("](").skip(1) {
                let link = after.split(')').next().expect("link");
                if link.ends_with(".md") && !link.contains("://") {
                    let parent = temporary
                        .path()
                        .join(file.path)
                        .parent()
                        .expect("parent")
                        .to_path_buf();
                    assert!(
                        parent.join(link).is_file(),
                        "{} refers to missing {link}",
                        file.path
                    );
                }
            }
        }
    }
}

#[test]
fn generated_skills_stay_within_host_body_limits() {
    let skills: Vec<_> = WorkflowSkills::codex_files()
        .into_iter()
        .chain(WorkflowSkills::claude_files())
        .chain(WorkflowSkills::antigravity_files())
        .filter(|file| file.path.ends_with("/SKILL.md"))
        .collect();
    assert_eq!(skills.len(), 27, "nine skills per host");
    for file in skills {
        let (_, body) = file
            .content
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n"))
            .unwrap_or_else(|| panic!("missing YAML frontmatter in {}", file.path));
        let total_bytes = file.content.len();
        let total_lines = file.content.lines().count();
        let body_bytes = body.len();
        let body_lines = body.lines().count();
        assert!(
            total_bytes < 24_000 && body_bytes < 24_000,
            "{} is {total_bytes} total / {body_bytes} body bytes, must stay under 24,000 bytes",
            file.path
        );
        assert!(
            total_lines < 500 && body_lines < 500,
            "{} is {total_lines} total / {body_lines} body lines, must stay under 500 lines",
            file.path
        );
        if file.path.ends_with("workspace-routing/SKILL.md") {
            assert!(
                file.content
                    .contains("[references/rust-patterns.md](references/rust-patterns.md)"),
                "{} must link to references/rust-patterns.md",
                file.path
            );
        }
    }
}
