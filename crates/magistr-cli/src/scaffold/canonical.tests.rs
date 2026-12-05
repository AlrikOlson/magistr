use super::*;
use tempfile::TempDir;

/// A Magistr source checkout: the workflow templates directory with one
/// synthetic template per workflow, the runtime, both host adapters and
/// the vendored routing skill.
fn source_checkout() -> TempDir {
    let tmp = TempDir::new().expect("tempdir");
    let workflows = tmp.path().join(WORKFLOW_TEMPLATES);
    std::fs::create_dir_all(workflows.join("hosts")).expect("mkdir");
    for (name, _) in WorkflowSkills::workflow_paths(Host::Claude) {
        std::fs::write(
            workflows.join(format!("{name}.md")),
            format!("# {name} via {{{{invoke}}}}{name}\n{{{{next_recovery_guidance}}}}\n"),
        )
        .expect("template");
    }
    std::fs::write(
        workflows.join("runtime.md"),
        "# runtime\n{{reasoning_guidance}}\n",
    )
    .expect("runtime");
    std::fs::write(workflows.join("hosts/claude.md"), "claude adapter\n").expect("adapter");
    std::fs::write(workflows.join("hosts/codex.md"), "codex adapter\n").expect("adapter");
    std::fs::write(
        workflows.join("hosts/antigravity.md"),
        "antigravity adapter\n",
    )
    .expect("adapter");
    let routing = tmp.path().join(ROUTING_TEMPLATE);
    std::fs::create_dir_all(routing.parent().expect("parent")).expect("mkdir");
    std::fs::write(&routing, "# routing skill\n").expect("routing");
    let rust_patterns = tmp.path().join(ROUTING_RUST_PATTERNS_TEMPLATE);
    std::fs::create_dir_all(rust_patterns.parent().expect("parent")).expect("mkdir");
    std::fs::write(&rust_patterns, "# rust patterns\n").expect("rust patterns");
    tmp
}

#[test]
fn an_ordinary_project_renders_the_embedded_templates() {
    let tmp = TempDir::new().expect("tempdir");
    let canonical = CanonicalSource::capture(tmp.path());
    let path = ".claude/skills/next/SKILL.md";
    assert!(!canonical.is_canonical(path));
    assert_eq!(
        canonical.resolve(path, "embedded".to_owned()),
        Ok("embedded".to_owned())
    );
}

#[test]
fn a_source_checkout_renders_the_live_templates_and_follows_later_edits() {
    let tmp = source_checkout();
    let canonical = CanonicalSource::capture(tmp.path());
    for host in [Host::Claude, Host::Codex, Host::Antigravity] {
        for (name, path) in WorkflowSkills::workflow_paths(host) {
            assert!(canonical.is_canonical(path), "{path}");
            let expected = WorkflowSkills::render_workflow(
                host,
                &format!("# {name} via {{{{invoke}}}}{name}\n{{{{next_recovery_guidance}}}}\n"),
            );
            assert!(expected.contains(&format!("via {}{name}", host.invocation())));
            assert!(!expected.contains("{{"), "{expected}");
            assert_eq!(canonical.resolve(path, "embedded".to_owned()), Ok(expected));
        }
        let runtime = canonical
            .resolve(WorkflowSkills::runtime_path(host), "embedded".to_owned())
            .expect("runtime");
        assert!(runtime.starts_with("# runtime\n"));
        assert!(runtime.contains(magistr_engine::prompt::PromptConfig::REASONING_GUIDANCE));
        assert!(
            runtime.ends_with(&format!("{} adapter\n", host.name())),
            "{runtime}"
        );
        let routing = canonical
            .resolve(WorkflowSkills::routing_path(host), "embedded".to_owned())
            .expect("routing");
        assert!(routing.starts_with("# routing skill\n<!-- maintained with"));
        let rust_patterns_path = WorkflowSkills::routing_rust_patterns_path(host);
        assert!(
            canonical.is_canonical(rust_patterns_path),
            "{rust_patterns_path}"
        );
        assert_eq!(
            canonical.resolve(rust_patterns_path, "embedded".to_owned()),
            Ok("# rust patterns\n".to_owned())
        );
    }

    // A later edit is followed by the next capture, without a rebuild.
    std::fs::write(
        tmp.path().join(WORKFLOW_TEMPLATES).join("next.md"),
        "# next, second edition\n",
    )
    .expect("edit");
    std::fs::write(
        tmp.path().join(ROUTING_RUST_PATTERNS_TEMPLATE),
        "# rust patterns, second edition\n",
    )
    .expect("edit rust patterns");
    let again = CanonicalSource::capture(tmp.path());
    assert_eq!(
        again.resolve(".claude/skills/next/SKILL.md", "embedded".to_owned()),
        Ok("# next, second edition\n".to_owned())
    );
    for host in [Host::Claude, Host::Codex, Host::Antigravity] {
        assert_eq!(
            again.resolve(
                WorkflowSkills::routing_rust_patterns_path(host),
                "embedded".to_owned()
            ),
            Ok("# rust patterns, second edition\n".to_owned())
        );
    }
}

#[test]
fn a_missing_template_in_a_source_checkout_refuses_its_paths_and_never_falls_back() {
    let tmp = source_checkout();
    let workflows = tmp.path().join(WORKFLOW_TEMPLATES);
    std::fs::remove_file(workflows.join("next.md")).expect("remove");
    std::fs::remove_file(workflows.join("hosts/claude.md")).expect("remove");
    let canonical = CanonicalSource::capture(tmp.path());

    for path in [
        ".claude/skills/next/SKILL.md",
        ".agents/skills/next/SKILL.md",
        ".agents/plugins/magistr/skills/next/SKILL.md",
    ] {
        let refusal = canonical
            .resolve(path, "embedded".to_owned())
            .expect_err("no fallback to the embedded copy");
        assert!(
            matches!(&refusal, Refusal::CanonicalUnavailable { source, .. } if source.ends_with("workflows/next.md")),
            "{refusal}"
        );
    }
    let refusal = canonical
        .resolve(
            WorkflowSkills::runtime_path(Host::Claude),
            "embedded".to_owned(),
        )
        .expect_err("the Claude runtime needs its adapter");
    assert!(
        matches!(&refusal, Refusal::CanonicalUnavailable { source, .. } if source.ends_with("hosts/claude.md")),
        "{refusal}"
    );
    // Inputs that are present still render; Codex and Antigravity runtimes have their adapters.
    for host in [Host::Codex, Host::Antigravity] {
        assert!(
            canonical
                .resolve(WorkflowSkills::runtime_path(host), "embedded".to_owned())
                .is_ok()
        );
    }
    assert!(
        canonical
            .resolve(".claude/skills/validate/SKILL.md", "embedded".to_owned())
            .is_ok()
    );
}

#[test]
fn an_unreadable_owned_routing_template_refuses_its_generated_paths() {
    let tmp = source_checkout();
    let skill = tmp.path().join(ROUTING_TEMPLATE);
    std::fs::remove_file(&skill).unwrap();
    std::fs::create_dir(&skill).unwrap();
    let canonical = CanonicalSource::capture(tmp.path());
    for host in [Host::Codex, Host::Claude, Host::Antigravity] {
        assert!(matches!(
            canonical.resolve(WorkflowSkills::routing_path(host), "embedded".into()),
            Err(Refusal::CanonicalUnavailable { .. })
        ));
    }
}

#[test]
fn a_missing_or_unreadable_rust_patterns_template_refuses_its_generated_paths() {
    for directory in [false, true] {
        let tmp = source_checkout();
        let rust_patterns = tmp.path().join(ROUTING_RUST_PATTERNS_TEMPLATE);
        std::fs::remove_file(&rust_patterns).unwrap();
        if directory {
            std::fs::create_dir(&rust_patterns).unwrap();
        }
        let canonical = CanonicalSource::capture(tmp.path());
        for host in [Host::Codex, Host::Claude, Host::Antigravity] {
            let refusal = canonical
                .resolve(
                    WorkflowSkills::routing_rust_patterns_path(host),
                    "embedded".into(),
                )
                .expect_err("missing or unreadable template must refuse");
            assert!(
                matches!(&refusal, Refusal::CanonicalUnavailable { source, .. } if source == ROUTING_RUST_PATTERNS_TEMPLATE),
                "{refusal}"
            );
        }
    }
}
