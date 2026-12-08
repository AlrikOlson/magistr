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
