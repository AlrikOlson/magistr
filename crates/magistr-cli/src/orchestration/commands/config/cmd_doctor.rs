use crate::error::{self, ResultExt};
use crate::lint;
use crate::output::OutputRenderer;
use crate::utils::format as fmt;
use color_eyre::eyre;

pub async fn cmd_doctor(dir: &std::path::Path, renderer: &dyn OutputRenderer) -> eyre::Result<()> {
    let dir = dir
        .canonicalize()
        .map_err(|e| error::MagistrError::io(dir, e))
        .suggest()?;

    let selected = crate::scaffold::agents_present(&dir);
    let mut checks = lint::doctor(&dir, selected.iter().any(|agent| agent == "claude"));
    let connection = crate::unified_mcp::check_connection(&dir).await;
    checks.push(lint::doctor::DoctorCheck {
        name: "mcp-connection",
        description: "MCP handshake and read-only context".into(),
        status: if connection.is_ok() {
            lint::doctor::CheckStatus::Pass
        } else {
            lint::doctor::CheckStatus::Fail
        },
        detail: connection.err().map(|error| format!("{error:#}")),
    });
    checks.extend(agent_checks(&dir, &selected));
    match crate::scaffold::repair::plan(&dir) {
        Ok(plan) => checks.push(lint::doctor::DoctorCheck {
            name: "setup-files",
            description: "Generated agent setup".into(),
            status: if plan.refusals() > 0 {
                lint::doctor::CheckStatus::Fail
            } else if plan.applies() > 0 {
                lint::doctor::CheckStatus::Warn
            } else {
                lint::doctor::CheckStatus::Pass
            },
            detail: (plan.applies() > 0 || plan.refusals() > 0).then(|| {
                format!(
                    "{} changes, {} refusals. Run magistr repair --dry-run to review.",
                    plan.applies(),
                    plan.refusals()
                )
            }),
        }),
        Err(error) => checks.push(lint::doctor::DoctorCheck {
            name: "setup-files",
            description: "Cannot inspect agent setup".into(),
            status: lint::doctor::CheckStatus::Fail,
            detail: Some(error.to_string()),
        }),
    }
    // The workspace `command` allowlist is seeded from project.json once; flag
    // the two drifting apart.
    checks.push(crate::scaffold::workspace_drift::doctor_check(&dir));

    if renderer.is_machine_readable() {
        let checks_json: Vec<serde_json::Value> = checks
            .iter()
            .map(|c| {
                serde_json::json!({
                    "name": c.name,
                    "description": c.description,
                    "status": c.status.label(),
                    "detail": c.detail,
                })
            })
            .collect();

        let fails = checks
            .iter()
            .filter(|c| c.status == lint::doctor::CheckStatus::Fail)
            .count();

        let result = serde_json::json!({
            "passed": fails == 0,
            "checks": checks_json,
        });

        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        println!(
            "{} — checking project health\n",
            fmt::bold("magistr doctor")
        );
        for c in &checks {
            let icon = c.status.icon();
            let colored_icon = match c.status {
                lint::doctor::CheckStatus::Pass => fmt::green(icon),
                lint::doctor::CheckStatus::Warn => fmt::yellow(icon),
                lint::doctor::CheckStatus::Fail => fmt::red(icon),
            };
            println!("  {colored_icon} {}: {}", c.name, c.description);
            if let Some(detail) = &c.detail {
                println!("    {}", fmt::dim(&format!("→ {detail}")));
            }
        }

        let fails = checks
            .iter()
            .filter(|c| c.status == lint::doctor::CheckStatus::Fail)
            .count();
        let warns = checks
            .iter()
            .filter(|c| c.status == lint::doctor::CheckStatus::Warn)
            .count();

        println!();
        if fails == 0 && warns == 0 {
            println!("{}", fmt::success("All checks passed!"));
        } else {
            println!("  {} fail(s), {} warning(s)", fails, warns);
        }
    }

    let has_failures = checks
        .iter()
        .any(|c| c.status == lint::doctor::CheckStatus::Fail);
    if has_failures {
        std::process::exit(1);
    }

    Ok(())
}

/// Agent binary and plugin checks reported by `magistr doctor`.
pub(crate) fn agent_checks(
    dir: &std::path::Path,
    selected: &[String],
) -> Vec<lint::doctor::DoctorCheck> {
    let mut checks = Vec::new();
    for agent in ["codex", "claude"] {
        if selected.iter().any(|selected| selected == agent) {
            checks.push(lint::doctor::DoctorCheck {
                name: agent,
                description: format!("{agent} installation"),
                status: if which::which(agent).is_ok() {
                    lint::doctor::CheckStatus::Pass
                } else {
                    lint::doctor::CheckStatus::Warn
                },
                detail: which::which(agent).err().map(|_| {
                    format!(
                        "Install {agent}, then open this project. Project files are already configured."
                    )
                }),
            });
        }
    }
    if selected.iter().any(|selected| selected == "antigravity") {
        let installed = crate::agent::runtime::find_antigravity_binary().is_some();
        checks.push(lint::doctor::DoctorCheck {
            name: "antigravity",
            description: "antigravity installation".into(),
            status: if installed {
                lint::doctor::CheckStatus::Pass
            } else {
                lint::doctor::CheckStatus::Warn
            },
            detail: (!installed).then(|| {
                "Install Antigravity (agy), then open this project. Project files are already configured."
                    .into()
            }),
        });
        checks.push(crate::scaffold::antigravity_emitter::doctor_check(dir));
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::*;
    use lint::doctor::CheckStatus;

    #[test]
    fn agent_checks_include_antigravity_and_flag_duplicate_plugins() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        crate::scaffold::pipeline::ScaffoldPipeline::headless(crate::types::Stack::default())
            .with_agents(&["antigravity".into()])
            .generate(dir)
            .unwrap();

        let selected = crate::scaffold::agents_present(dir);
        assert!(selected.contains(&"antigravity".to_owned()), "{selected:?}");

        let checks = agent_checks(dir, &selected);
        assert!(checks.iter().any(|c| c.name == "antigravity"));
        let plugin = checks
            .iter()
            .find(|c| c.name == "antigravity-plugin")
            .expect("antigravity-plugin row");
        assert_eq!(plugin.status, CheckStatus::Pass, "{:?}", plugin.detail);

        let dup = dir.join(".agents/plugins/magistr-dup");
        std::fs::create_dir_all(&dup).unwrap();
        std::fs::write(
            dup.join("mcp_config.json"),
            "{\"mcpServers\":{\"magistr\":{\"command\":\"magistr\",\"args\":[\"mcp\",\"--dir\",\".\"]}}}\n",
        )
        .unwrap();
        let warned = agent_checks(dir, &selected);
        let dup_plugin = warned
            .iter()
            .find(|c| c.name == "antigravity-plugin")
            .expect("antigravity-plugin row");
        assert_eq!(dup_plugin.status, CheckStatus::Warn);
        assert!(
            dup_plugin
                .detail
                .as_deref()
                .unwrap_or("")
                .contains(".agents/plugins/magistr-dup"),
            "{:?}",
            dup_plugin.detail
        );
    }
}
