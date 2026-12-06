use std::collections::HashMap;
use std::ffi::OsStr;

use super::*;

fn in_env(vars: &[(&str, Option<&OsStr>)]) -> bool {
    const MARKER: &str = "_MAGISTR_ACP_SPAWN_ENV_TEST";
    let thread = std::thread::current();
    let name = thread.name().expect("a named libtest thread");
    if std::env::var_os(MARKER).as_deref() == Some(OsStr::new(name)) {
        return true;
    }
    let mut child = std::process::Command::new(std::env::current_exe().expect("test executable"));
    child
        .args(["--exact", name, "--nocapture"])
        .env(MARKER, name);
    for (key, value) in vars {
        match value {
            Some(value) => {
                child.env(key, value);
            }
            None => {
                child.env_remove(key);
            }
        }
    }
    let output = child.output().expect("run isolated environment test");
    assert!(
        output.status.success(),
        "isolated test {name} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
        "isolated test {name} did not execute: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    false
}

#[test]
fn build_command_strips_loader_injection_vars_without_mutating_claude_env() {
    if !in_env(&[
        ("CLAUDECODE", Some(OsStr::new("1"))),
        ("CLAUDE_CODE_ENTRYPOINT", None),
        ("LD_PRELOAD", Some(OsStr::new(""))),
        ("LD_LIBRARY_PATH", Some(OsStr::new(""))),
        ("DYLD_INSERT_LIBRARIES", Some(OsStr::new(""))),
        ("DYLD_LIBRARY_PATH", Some(OsStr::new(""))),
        (
            "NODE_OPTIONS",
            Some(OsStr::new("--max-old-space-size=4096")),
        ),
        ("MAGISTR_TEST_KEEP", Some(OsStr::new("keep-me"))),
    ]) {
        return;
    }

    let cmd = build_command(
        Path::new("agent-bin"),
        &["--acp".to_owned()],
        Some(Path::new(".")),
    );
    let std_cmd = cmd.as_std();
    assert_eq!(std_cmd.get_program(), OsStr::new("agent-bin"));
    let args: Vec<&OsStr> = std_cmd.get_args().collect();
    assert_eq!(args, [OsStr::new("--acp")]);
    assert_eq!(std_cmd.get_current_dir(), Some(Path::new(".")));

    let envs: HashMap<&OsStr, Option<&OsStr>> = std_cmd.get_envs().collect();
    for stripped in [
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_LIBRARY_PATH",
        "NODE_OPTIONS",
    ] {
        assert!(
            matches!(envs.get(OsStr::new(stripped)), None | Some(None)),
            "{stripped} must be stripped from generic ACP subprocess environment"
        );
    }
    assert!(
        matches!(
            envs.get(OsStr::new("CLAUDE_CODE_ENTRYPOINT")),
            None | Some(None)
        ),
        "generic ACP transport must not inject CLAUDE_CODE_ENTRYPOINT"
    );
    assert_eq!(
        envs.get(OsStr::new("CLAUDECODE")),
        Some(&Some(OsStr::new("1"))),
        "generic ACP transport must not strip CLAUDECODE"
    );
    assert_eq!(
        envs.get(OsStr::new("MAGISTR_TEST_KEEP")),
        Some(&Some(OsStr::new("keep-me")))
    );
}
