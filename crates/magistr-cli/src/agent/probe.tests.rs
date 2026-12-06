use super::*;

#[test]
fn provider_model_set_default_fields() {
    let set = ProviderModelSet {
        provider_id: "claude".into(),
        label: "Claude Code".into(),
        models: vec![
            ProbeModel {
                id: "claude-sonnet-4".into(),
                name: "Sonnet 4".into(),
            },
            ProbeModel {
                id: "claude-opus-4".into(),
                name: "Opus 4".into(),
            },
        ],
        probed: true,
    };
    assert_eq!(set.models.len(), 2);
    assert_eq!(set.models[0].id, "claude-sonnet-4");
    assert_eq!(set.models[1].name, "Opus 4");
}

#[test]
fn empty_provider_model_set() {
    let set = ProviderModelSet {
        provider_id: "copilot".into(),
        label: "GitHub Copilot".into(),
        models: vec![],
        probed: false,
    };
    assert!(!set.probed);
    assert!(set.models.is_empty());
}

// ── Model names come from the agent, never from us ──────────

// magistr used to rewrite the agent's model names through a hard-coded alias
// map ("sonnet" -> "Claude Sonnet 4.6") and shell out to `claude auth status`
// to guess what "default" resolved to. Both were guesses about a lineup only
// the agent's bundled SDK knows, so they went stale silently and, after the
// registry moved to the 5-series, disagreed with `magistr models`. The names
// now pass through untouched.

#[test]
fn probe_model_names_are_passed_through_verbatim() {
    // What Claude Code advertises through the in-binary agent.
    let advertised = [
        ("default", "Default (recommended)"),
        ("sonnet", "Sonnet"),
        ("haiku", "Haiku"),
        ("opus[1m]", "Opus (1M context)"),
    ];
    let set = ProviderModelSet {
        provider_id: "claude".into(),
        label: "Claude Code".into(),
        models: advertised
            .iter()
            .map(|(id, name)| ProbeModel {
                id: (*id).into(),
                name: (*name).into(),
            })
            .collect(),
        probed: true,
    };
    for (i, (id, name)) in advertised.iter().enumerate() {
        assert_eq!(set.models[i].id, *id);
        assert_eq!(
            set.models[i].name, *name,
            "model names must be the agent's own, not a version we invented"
        );
    }
}

#[tokio::test]
async fn model_preview_reads_the_real_options_and_settles_without_a_prompt() {
    let (channel, observed, server) = magistr_acp::test_support::FakeAcpAgent::new().spawn();
    let folder = tempfile::tempdir().unwrap();
    let mut transport =
        AcpTransport::new_with_args("controlled".into(), vec![], Some(folder.path().into()))
            .unwrap();
    transport.connect_over(channel).await.unwrap();
    let models = probe_connected(transport).await.unwrap();
    assert_eq!(models[0].options[0].name, "Default");
    assert!(observed.prompts().is_empty());
    tokio::time::timeout(PROBE_TIMEOUT, server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[test]
fn format_probe_error_surfaces_antigravity_login_without_affecting_other_errors() {
    let signed_out = format_probe_error(
        "antigravity",
        "Connection error: ACP session/new failed: -32000 Authentication required".into(),
    );
    assert!(signed_out.contains("agy acp --login"), "{signed_out}");
    assert!(
        signed_out.contains("-32000 Authentication required"),
        "{signed_out}"
    );

    let non_auth = format_probe_error(
        "antigravity",
        "Connection error: ACP session/new failed: unknown flag".into(),
    );
    assert_eq!(
        non_auth,
        "Connection error: ACP session/new failed: unknown flag"
    );

    let already_logged = format_probe_error("antigravity", "Run `agy acp --login` first".into());
    assert_eq!(already_logged, "Run `agy acp --login` first");

    let claude = format_probe_error(
        "claude",
        "Connection error: ACP session/new failed: -32000 Authentication required".into(),
    );
    assert_eq!(
        claude,
        "Connection error: ACP session/new failed: -32000 Authentication required"
    );
}
