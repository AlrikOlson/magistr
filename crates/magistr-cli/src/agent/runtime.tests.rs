use super::*;

// A capture with nothing set: no API key, no home — detection sees only PATH.
fn inputs() -> ProjectInputs {
    ProjectInputs::from_lookup("/proj", |_| None)
}

#[test]
fn an_unsupported_provider_never_falls_back_to_another_runtime() {
    for provider in ["cluade", "", "OPENAI"] {
        let result = AgentRuntime::detect_for(&inputs(), Some(provider));
        assert!(
            result
                .as_ref()
                .is_err_and(|error| error.to_string().contains("Unsupported agent provider")),
            "{provider:?} must be rejected before probing or launching another provider: {result:?}"
        );
    }
}

#[test]
fn explicit_codex_resolves_to_the_coding_adapter_without_auth_probing() {
    let runtime = AgentRuntime::detect_for(&inputs(), Some("codex")).expect("Codex adapter");
    assert_eq!(
        runtime.path,
        std::env::current_exe().expect("current executable")
    );
    assert_eq!(runtime.args, vec!["acp-agent", "--provider", "codex"]);
    assert_eq!(runtime.provider_id(), "codex");
    assert_eq!(runtime.provider_label(), "Codex");
    assert_eq!(runtime.auth, AuthMethod::Implicit);
    assert_ne!(runtime.provider_id(), magistr_acp_agent::OpenAi::NAME);
}

#[test]
fn installed_codex_is_an_available_choice_without_creating_a_provider() {
    let choices = AgentRuntime::detect_all_with(
        |name| (name == "codex").then(|| PathBuf::from("/tools/codex")),
        |_| panic!("Codex login belongs to startup"),
    );
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].provider_id(), "codex");
}

// ── AuthMethod ───────────────────────────────────────────────

#[test]
fn auth_method_labels_are_descriptive() {
    assert!(AuthMethod::ApiKey.label().contains("API key"));
    assert!(AuthMethod::CliLogin.label().contains("subscription"));
    assert!(AuthMethod::Copilot.label().contains("Copilot"));
    assert!(AuthMethod::Implicit.label().contains("implicit"));
}

// ── AgentRuntime::detect ────────────────────────────────────

fn binaries(claude: bool, copilot: bool) -> impl Fn(&str) -> Option<PathBuf> {
    move |name| match name {
        CLAUDE_CLI if claude => Some(PathBuf::from("/fixture/claude")),
        COPILOT_BINARY if copilot => Some(PathBuf::from("/fixture/copilot")),
        _ => None,
    }
}

#[test]
fn automatic_detection_prefers_direct_claude_auth_then_copilot_then_implicit_claude() {
    for auth in [AuthMethod::ApiKey, AuthMethod::CliLogin] {
        let runtime = AgentRuntime::detect_with(None, binaries(true, true), |_| auth.clone())
            .expect("authenticated Claude");
        assert_eq!(runtime.provider_id(), "claude");
        assert_eq!(runtime.auth, auth);
    }
    let runtime = AgentRuntime::detect_with(None, binaries(true, true), |_| AuthMethod::Implicit)
        .expect("Copilot before implicit Claude");
    assert_eq!(runtime.provider_id(), "copilot");
    assert_eq!(runtime.args, vec!["--acp"]);
    let runtime = AgentRuntime::detect_with(None, binaries(true, false), |_| AuthMethod::Implicit)
        .expect("implicit Claude fallback");
    assert_eq!(runtime.provider_id(), "claude");
    assert_eq!(runtime.auth, AuthMethod::Implicit);
    assert!(
        AgentRuntime::detect_with(None, binaries(false, false), |_| panic!(
            "no binary to authenticate"
        ))
        .is_err()
    );
}

#[test]
fn an_explicit_provider_never_falls_back_when_its_binary_is_missing() {
    for provider in ["claude", "copilot"] {
        let found = binaries(provider != "claude", provider != "copilot");
        let err = AgentRuntime::detect_with(Some(provider), found, |_| {
            panic!("no auth probe for missing preference")
        })
        .expect_err("preferred binary missing");
        assert!(err.to_string().contains("not found on PATH"), "{err}");
    }
}

#[test]
fn preferring_claude_lands_on_the_in_binary_agent() {
    let rt =
        AgentRuntime::detect_with(Some("claude"), binaries(true, true), |_| AuthMethod::ApiKey)
            .expect("fixture Claude");
    assert_eq!(rt.path, std::env::current_exe().expect("current_exe"));
    assert_eq!(rt.args, vec!["acp-agent", "--provider", "claude"]);
    assert_eq!(rt.provider_id(), "claude");
    assert_eq!(rt.provider_label(), "Claude Code");
}

#[test]
fn availability_requires_either_supported_binary() {
    for claude in [false, true] {
        for copilot in [false, true] {
            assert_eq!(
                AgentRuntime::is_any_binary_available_with(
                    |name| binaries(claude, copilot)(name).is_some()
                ),
                claude || copilot
            );
        }
    }
    assert_eq!(AgentRuntime::AGENT_BINARY, "claude");
}

#[test]
fn automatic_codex_and_binary_availability_agree() {
    let runtime = AgentRuntime::detect_with(
        None,
        |name| (name == "codex").then(|| PathBuf::from("/tools/codex")),
        |_| panic!("Codex authentication belongs to startup"),
    )
    .expect("installed Codex");
    assert_eq!(runtime.provider_id(), "codex");
    assert_eq!(runtime.args, vec!["acp-agent", "--provider", "codex"]);
    assert!(AgentRuntime::is_any_binary_available_with(
        |name| name == "codex"
    ));
}

#[test]
fn automatic_codex_precedes_implicit_claude_and_copilot() {
    let find = |name: &str| Some(PathBuf::from("/tools").join(name));
    let runtime =
        AgentRuntime::detect_with(None, find, |_| AuthMethod::Implicit).expect("installed Codex");
    assert_eq!(runtime.provider_id(), "codex");
    let runtime = AgentRuntime::detect_with(None, find, |_| AuthMethod::CliLogin)
        .expect("authenticated Claude");
    assert_eq!(runtime.provider_id(), "claude");
    let runtime = AgentRuntime::detect_with(Some("copilot"), find, |_| panic!("no Claude probe"))
        .expect("explicit Copilot");
    assert_eq!(runtime.provider_id(), "copilot");
}

#[test]
fn missing_commands_do_not_claim_missing_authentication() {
    let error = AgentRuntime::detect_with(None, |_| None, |_| panic!("no command"))
        .expect_err("no commands")
        .to_string();
    assert!(error.contains("No agents were found"), "{error}");
    assert!(error.contains("Codex"), "{error}");
    assert!(!error.contains("authentication"), "{error}");
    assert!(!error.contains("curl"), "{error}");
}

// ── Provider ID / label ──────────────────────────────────────

#[test]
fn provider_id_and_label_come_from_the_provider_not_the_auth() {
    let rt = |provider: &str, auth: AuthMethod| AgentRuntime {
        path: std::path::PathBuf::from("/usr/bin/test"),
        args: vec![],
        auth,
        provider: provider.to_owned(),
    };
    assert_eq!(rt("claude", AuthMethod::ApiKey).provider_id(), "claude");
    assert_eq!(
        rt("claude", AuthMethod::Implicit).provider_label(),
        "Claude Code"
    );
    assert_eq!(rt("copilot", AuthMethod::Copilot).provider_id(), "copilot");
    assert_eq!(
        rt("copilot", AuthMethod::Copilot).provider_label(),
        "GitHub Copilot"
    );
    assert_eq!(
        rt("scripted", AuthMethod::Implicit).provider_id(),
        "scripted"
    );
    assert_eq!(
        rt("scripted", AuthMethod::Implicit).provider_label(),
        "scripted"
    );
}

// ── detect_all ───────────────────────────────────────────────

#[test]
fn detect_all_lists_each_available_provider_once() {
    for claude in [false, true] {
        for copilot in [false, true] {
            let runtimes =
                AgentRuntime::detect_all_with(binaries(claude, copilot), |_| AuthMethod::CliLogin);
            let providers: Vec<_> = runtimes.iter().map(|r| r.provider_id()).collect();
            let expected: Vec<_> = [("claude", claude), ("copilot", copilot)]
                .into_iter()
                .filter_map(|(name, exists)| exists.then_some(name))
                .collect();
            assert_eq!(providers, expected);
            if claude {
                assert_eq!(runtimes[0].args, vec!["acp-agent", "--provider", "claude"]);
                assert_eq!(runtimes[0].auth, AuthMethod::CliLogin);
            }
        }
    }
}

// ── API providers ───────────────────────────────────────────

#[test]
fn preferring_an_api_provider_lands_on_the_in_binary_agent_without_any_binary_on_path() {
    for (name, label) in [
        ("openai", "OpenAI"),
        ("gemini", "Gemini"),
        ("ollama", "Ollama"),
    ] {
        let rt = AgentRuntime::detect_for(&inputs(), Some(name)).expect("served in-binary");
        assert_eq!(rt.path, std::env::current_exe().expect("current_exe"));
        assert_eq!(rt.args, vec!["acp-agent", "--provider", name]);
        assert_eq!(rt.auth, AuthMethod::Implicit);
        assert_eq!(rt.provider_id(), name);
        assert_eq!(rt.provider_label(), label);
    }
}

// ── AgentRuntime::in_binary ─────────────────────────────────

#[test]
fn in_binary_spawns_this_executable_as_the_acp_agent() {
    let runtime = AgentRuntime::in_binary("scripted").expect("current_exe");
    assert_eq!(
        runtime.path,
        std::env::current_exe().expect("current_exe"),
        "the agent is this very binary"
    );
    assert_eq!(runtime.args, vec!["acp-agent", "--provider", "scripted"]);
    assert_eq!(runtime.auth, AuthMethod::Implicit);
    assert_eq!(runtime.provider_id(), "scripted");
}

// ── Antigravity ─────────────────────────────────────────────

#[test]
fn explicit_antigravity_resolves_to_agy_acp_without_auth_probing() {
    let runtime = AgentRuntime::detect_with(
        Some("antigravity"),
        |name| (name == "agy").then(|| PathBuf::from("/fixture/agy")),
        |_| panic!("Antigravity checks auth at startup"),
    )
    .expect("Antigravity runtime");
    assert_eq!(runtime.path, PathBuf::from("/fixture/agy"));
    assert_eq!(runtime.args, vec!["acp"]);
    assert_eq!(runtime.auth, AuthMethod::Antigravity);
    assert_eq!(runtime.provider_id(), "antigravity");
    assert_eq!(runtime.provider_label(), "Antigravity");
    assert_eq!(
        AgentRuntime::provider_label_for("antigravity"),
        "Antigravity"
    );
    assert_eq!(AuthMethod::Antigravity.label(), "Antigravity CLI");
}

#[test]
fn automatic_detection_places_antigravity_after_copilot_and_before_implicit_claude() {
    let all_except = |skip: &'static str| {
        move |name: &str| {
            (name != skip && ["claude", "codex", "copilot", "agy"].contains(&name))
                .then(|| PathBuf::from("/fixture").join(name))
        }
    };

    // Authenticated Claude and Codex still outrank Copilot and Antigravity.
    let claude_direct = AgentRuntime::detect_with(None, all_except(""), |_| AuthMethod::CliLogin)
        .expect("authenticated Claude");
    assert_eq!(claude_direct.provider_id(), "claude");

    let codex = AgentRuntime::detect_with(None, all_except(""), |_| AuthMethod::Implicit)
        .expect("Codex before Copilot and Antigravity");
    assert_eq!(codex.provider_id(), "codex");

    // Without Codex or direct Claude auth, Copilot precedes Antigravity.
    let copilot = AgentRuntime::detect_with(None, all_except("codex"), |_| AuthMethod::Implicit)
        .expect("Copilot before Antigravity");
    assert_eq!(copilot.provider_id(), "copilot");

    // When preferred providers are absent, Antigravity is selected ahead of implicit Claude.
    let agy_over_implicit = AgentRuntime::detect_with(
        None,
        |name| matches!(name, "claude" | "agy").then(|| PathBuf::from("/fixture").join(name)),
        |_| AuthMethod::Implicit,
    )
    .expect("Antigravity before implicit Claude");
    assert_eq!(agy_over_implicit.provider_id(), "antigravity");
    assert_eq!(agy_over_implicit.args, vec!["acp"]);
    assert_eq!(agy_over_implicit.auth, AuthMethod::Antigravity);

    let agy_only = AgentRuntime::detect_with(
        None,
        |name| (name == "agy").then(|| PathBuf::from("/fixture/agy")),
        |_| panic!("no Claude binary to probe"),
    )
    .expect("Antigravity only");
    assert_eq!(agy_only.provider_id(), "antigravity");
}

#[test]
fn antigravity_missing_binary_error_mentions_gemini_bin() {
    let explicit_err = AgentRuntime::detect_with(
        Some("antigravity"),
        |_| None,
        |_| panic!("no auth probe when agy is missing"),
    )
    .expect_err("missing agy binary")
    .to_string();
    assert!(explicit_err.contains("not found on PATH"), "{explicit_err}");
    assert!(explicit_err.contains("~/.gemini/bin"), "{explicit_err}");
    assert!(explicit_err.contains("Antigravity"), "{explicit_err}");

    let auto_err = AgentRuntime::detect_with(None, |_| None, |_| panic!("no binary"))
        .expect_err("no agent installed")
        .to_string();
    assert!(auto_err.contains("Antigravity"), "{auto_err}");
}

#[test]
fn find_antigravity_in_prefers_path_and_falls_back_by_platform() {
    let dir = tempfile::tempdir().expect("tempdir");

    // PATH wins over fallback installs.
    let home_win = dir.path().join("home-win");
    let win_gemini = home_win.join(".gemini").join("bin").join("agy.exe");
    std::fs::create_dir_all(win_gemini.parent().unwrap()).unwrap();
    std::fs::write(&win_gemini, "").unwrap();
    let local_win = dir.path().join("local-win");
    let win_programs = local_win
        .join("Programs")
        .join("antigravity")
        .join("bin")
        .join("agy.exe");
    std::fs::create_dir_all(win_programs.parent().unwrap()).unwrap();
    std::fs::write(&win_programs, "").unwrap();

    let on_path = PathBuf::from("/on-path/agy");
    assert_eq!(
        find_antigravity_in(
            &|name| (name == "agy").then(|| on_path.clone()),
            Some(&home_win),
            Some(&local_win),
            true,
        ),
        Some(on_path.clone())
    );

    // Windows fallbacks when absent from PATH: ~/.gemini/bin/agy.exe then %LOCALAPPDATA%/Programs/antigravity/bin/agy.exe.
    assert_eq!(
        find_antigravity_in(&|_| None, Some(&home_win), Some(&local_win), true),
        Some(win_gemini)
    );
    let empty_home = dir.path().join("empty-home");
    assert_eq!(
        find_antigravity_in(&|_| None, Some(&empty_home), Some(&local_win), true),
        Some(win_programs)
    );
    assert_eq!(
        find_antigravity_in(&|_| None, Some(&empty_home), Some(&empty_home), true),
        None
    );

    // Unix fallbacks when absent from PATH: ~/.gemini/bin/agy then ~/.local/bin/agy.
    let home_unix = dir.path().join("home-unix");
    let unix_gemini = home_unix.join(".gemini").join("bin").join("agy");
    let unix_local = home_unix.join(".local").join("bin").join("agy");
    std::fs::create_dir_all(unix_local.parent().unwrap()).unwrap();
    std::fs::write(&unix_local, "").unwrap();
    assert_eq!(
        find_antigravity_in(&|_| None, Some(&home_unix), None, false),
        Some(unix_local)
    );
    std::fs::create_dir_all(unix_gemini.parent().unwrap()).unwrap();
    std::fs::write(&unix_gemini, "").unwrap();
    assert_eq!(
        find_antigravity_in(&|_| None, Some(&home_unix), None, false),
        Some(unix_gemini)
    );
    assert_eq!(
        find_antigravity_in(&|_| None, Some(&empty_home), None, false),
        None
    );
}

#[test]
fn detect_all_and_availability_include_antigravity() {
    let only_agy = AgentRuntime::detect_all_with(
        |name| (name == "agy").then(|| PathBuf::from("/tools/agy")),
        |_| panic!("no Claude probe"),
    );
    assert_eq!(only_agy.len(), 1);
    assert_eq!(only_agy[0].provider_id(), "antigravity");
    assert_eq!(only_agy[0].args, vec!["acp"]);
    assert_eq!(only_agy[0].auth, AuthMethod::Antigravity);

    let all = AgentRuntime::detect_all_with(
        |name| Some(PathBuf::from("/tools").join(name)),
        |_| AuthMethod::CliLogin,
    );
    let providers: Vec<_> = all.iter().map(AgentRuntime::provider_id).collect();
    assert_eq!(
        providers,
        vec!["claude", "codex", "ollama", "copilot", "antigravity"]
    );

    assert!(AgentRuntime::is_any_binary_available_with(
        |name| name == "agy"
    ));
    assert!(!AgentRuntime::is_any_binary_available_with(|_| false));
}

#[test]
fn env_fallback_detects_antigravity_from_temp_home_without_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let empty_path = dir.path().join("empty-path");
    std::fs::create_dir_all(&empty_path).unwrap();
    let home = dir.path().join("home");
    let binary = if cfg!(windows) { "agy.exe" } else { "agy" };
    let created = home.join(".gemini").join("bin").join(binary);
    std::fs::create_dir_all(created.parent().unwrap()).unwrap();
    std::fs::write(&created, "").unwrap();

    if !crate::in_env::in_env(&[
        ("PATH", Some(empty_path.as_os_str())),
        ("HOME", Some(home.as_os_str())),
        ("USERPROFILE", Some(home.as_os_str())),
        ("LOCALAPPDATA", None),
    ]) {
        return;
    }

    let expected = PathBuf::from(std::env::var_os("HOME").expect("isolated HOME"))
        .join(".gemini")
        .join("bin")
        .join(binary);
    assert!(AgentRuntime::is_any_binary_available());
    let runtime =
        AgentRuntime::detect_for(&inputs(), Some("antigravity")).expect("tempdir agy fallback");
    assert_eq!(runtime.path, expected);
    assert_eq!(runtime.args, vec!["acp"]);
    assert_eq!(runtime.auth, AuthMethod::Antigravity);
    assert_eq!(runtime.provider_id(), "antigravity");
    assert!(
        AgentRuntime::detect_all_for(&inputs())
            .iter()
            .any(|rt| rt.provider_id() == "antigravity")
    );
}
