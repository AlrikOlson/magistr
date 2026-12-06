use std::collections::HashMap;
use std::ffi::OsStr;

use super::*;

#[test]
fn build_claude_command_clears_claudecode_and_sets_entrypoint() {
    let args = vec!["-p".to_owned(), "--verbose".to_owned()];
    let cwd = Path::new("/work");
    let cmd = build_claude_command(Path::new("claude"), &args, cwd);
    let std_cmd = cmd.as_std();

    assert_eq!(std_cmd.get_program(), OsStr::new("claude"));
    let cmd_args: Vec<&OsStr> = std_cmd.get_args().collect();
    assert_eq!(cmd_args, [OsStr::new("-p"), OsStr::new("--verbose")]);
    assert_eq!(std_cmd.get_current_dir(), Some(cwd));

    let envs: HashMap<&OsStr, Option<&OsStr>> = std_cmd.get_envs().collect();
    assert_eq!(envs.get(OsStr::new("CLAUDECODE")), Some(&None));
    assert_eq!(
        envs.get(OsStr::new("CLAUDE_CODE_ENTRYPOINT")),
        Some(&Some(OsStr::new("sdk-rust-acp")))
    );
}
