use super::{ScaffoldFile, UpdatePolicy};

macro_rules! workflow {
    ($name:literal) => {
        (
            $name,
            concat!(".agents/skills/", $name, "/SKILL.md"),
            concat!(".claude/skills/", $name, "/SKILL.md"),
            concat!(".agents/plugins/magistr/skills/", $name, "/SKILL.md"),
            include_str!(concat!("../../templates/workflows/", $name, ".md")),
        )
    };
}

/// `(name, Codex path, Claude path, Antigravity path, embedded template)` per workflow.
const WORKFLOWS: &[(&str, &str, &str, &str, &str)] = &[
    workflow!("craft"),
    workflow!("init"),
    workflow!("next"),
    workflow!("next-loop"),
    workflow!("roadmap"),
    workflow!("roadmap-refresh"),
    workflow!("signals"),
    workflow!("validate"),
];
const RUNTIME: &str = include_str!("../../templates/workflows/runtime.md");

/// The agent host a workflow skill is rendered for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Host {
    Codex,
    Claude,
    Antigravity,
}

impl Host {
    /// The character that invokes a skill on this host.
    pub(super) fn invocation(self) -> &'static str {
        match self {
            Self::Codex => "$",
            Self::Claude | Self::Antigravity => "/",
        }
    }

    /// The host's name as its adapter template is filed.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
        }
    }

    fn path(
        self,
        codex: &'static str,
        claude: &'static str,
        antigravity: &'static str,
    ) -> &'static str {
        match self {
            Self::Codex => codex,
            Self::Claude => claude,
            Self::Antigravity => antigravity,
        }
    }

    fn adapter(self) -> &'static str {
        match self {
            Self::Codex => include_str!("../../templates/workflows/hosts/codex.md"),
            Self::Claude => include_str!("../../templates/workflows/hosts/claude.md"),
            Self::Antigravity => include_str!("../../templates/workflows/hosts/antigravity.md"),
        }
    }
}

/// Host adapters over the single maintained Magistr workflow contract.
///
/// The same rendering serves the embedded templates and a source checkout's
/// live ones (`canonical::CanonicalSource`), so the two never diverge in
/// what they substitute.
pub(super) struct WorkflowSkills;

impl WorkflowSkills {
    pub(super) fn codex_files() -> Vec<ScaffoldFile> {
        Self::files(Host::Codex)
    }

    pub(super) fn claude_files() -> Vec<ScaffoldFile> {
        Self::files(Host::Claude)
    }

    pub(super) fn antigravity_files() -> Vec<ScaffoldFile> {
        Self::files(Host::Antigravity)
    }

    /// `(workflow name, scaffold path)` for every workflow skill of `host`.
    pub(super) fn workflow_paths(host: Host) -> Vec<(&'static str, &'static str)> {
        WORKFLOWS
            .iter()
            .map(|(name, codex, claude, antigravity, _)| {
                (*name, host.path(codex, claude, antigravity))
            })
            .collect()
    }

    /// The scaffold path of `host`'s vendored routing skill.
    pub(super) fn routing_path(host: Host) -> &'static str {
        host.path(
            ".agents/skills/workspace-routing/SKILL.md",
            ".claude/skills/workspace-routing/SKILL.md",
            ".agents/plugins/magistr/skills/workspace-routing/SKILL.md",
        )
    }

    /// The scaffold path of `host`'s vendored Rust structural patterns reference.
    pub(super) fn routing_rust_patterns_path(host: Host) -> &'static str {
        host.path(
            ".agents/skills/workspace-routing/references/rust-patterns.md",
            ".claude/skills/workspace-routing/references/rust-patterns.md",
            ".agents/plugins/magistr/skills/workspace-routing/references/rust-patterns.md",
        )
    }

    /// The scaffold path of `host`'s shared workflow runtime.
    pub(super) fn runtime_path(host: Host) -> &'static str {
        host.path(
            ".agents/skills/craft/references/runtime.md",
            ".claude/skills/craft/references/runtime.md",
            ".agents/plugins/magistr/skills/craft/references/runtime.md",
        )
    }

    /// Render one workflow template for `host`.
    pub(super) fn render_workflow(host: Host, template: &str) -> String {
        template.replace("{{invoke}}", host.invocation()).replace(
            "{{next_recovery_guidance}}",
            magistr_engine::prompt::PromptConfig::NEXT_RECOVERY_GUIDANCE.trim_end(),
        )
    }

    /// Render the shared runtime with a host adapter appended.
    pub(super) fn render_runtime(runtime: &str, adapter: &str) -> String {
        format!(
            "{}\n\n<!-- Host adapter -->\n\n{}",
            runtime.trim_end().replace(
                "{{reasoning_guidance}}",
                magistr_engine::prompt::PromptConfig::REASONING_GUIDANCE
            ),
            adapter
        )
    }

    /// Render the vendored routing skill with its provenance marker.
    pub(super) fn render_routing(template: &str) -> String {
        format!(
            "{}\n<!-- maintained with {} — run `magistr repair` after upgrading Magistr -->\n",
            template.trim_end(),
            super::workspace::ROUTING_SKILL_SOURCE
        )
    }

    fn files(host: Host) -> Vec<ScaffoldFile> {
        let mut files: Vec<_> = WORKFLOWS
            .iter()
            .map(|(_, codex, claude, antigravity, content)| {
                Self::file(
                    host,
                    host.path(codex, claude, antigravity),
                    Self::render_workflow(host, content),
                )
            })
            .collect();
        files.push(Self::file(
            host,
            Self::routing_path(host),
            Self::render_routing(super::STATIC_SKILL_MAGISTR_WORKSPACE_ROUTING),
        ));
        files.push(Self::file(
            host,
            Self::routing_rust_patterns_path(host),
            super::STATIC_SKILL_MAGISTR_WORKSPACE_ROUTING_RUST_PATTERNS.to_owned(),
        ));
        files.push(Self::file(
            host,
            Self::runtime_path(host),
            Self::render_runtime(RUNTIME, host.adapter()),
        ));
        files
    }

    fn file(host: Host, path: &'static str, content: String) -> ScaffoldFile {
        ScaffoldFile {
            path,
            content,
            policy: match host {
                Host::Codex | Host::Antigravity => UpdatePolicy::PreserveCustomized,
                Host::Claude => UpdatePolicy::Overwrite,
            },
        }
    }
}

#[cfg(test)]
#[path = "workflow_skills.tests.rs"]
mod tests;
