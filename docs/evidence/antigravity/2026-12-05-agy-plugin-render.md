# Verification Evidence: `agy-plugin-render` (2026-12-05)

## Environment and versions

- Magistr binary under test: debug build (`target/debug/magistr.exe`, package version `1.0.0-beta.2`) from the working tree implementing `agy-plugin-render`
- Antigravity CLI: `C:\Users\olson\.gemini\bin\agy.exe` version `1.5.25`
- Antigravity App installed: `C:\Users\olson\AppData\Local\Programs\Antigravity\Antigravity.exe` (`version: 1.104.0`, `override_ide_version 2.38.0`)
- Fixture project: temporary git repository `C:\Users\olson\AppData\Local\Temp\magistr-agy-render-check-554d5482` (deleted after verification)

## 1. `magistr init --agent antigravity --yes`

Command:

```powershell
magistr.exe init --agent antigravity --yes
```

Result: exit `0`, 20 files generated:

- `.magistr/.gitignore`
- `.magistr/project.json`
- `.magistr/workspace.toml`
- `.gitignore`
- `.agents/plugins/magistr/plugin.json`
- `.agents/plugins/magistr/mcp_config.json`
- `.agents/plugins/magistr/rules/workflow.md`
- `.agents/plugins/magistr/rules/conventions.md`
- `.agents/plugins/magistr/rules/tools.md`
- `.agents/plugins/magistr/skills/craft/SKILL.md`
- `.agents/plugins/magistr/skills/craft/references/runtime.md`
- `.agents/plugins/magistr/skills/init/SKILL.md`
- `.agents/plugins/magistr/skills/next/SKILL.md`
- `.agents/plugins/magistr/skills/next-loop/SKILL.md`
- `.agents/plugins/magistr/skills/roadmap/SKILL.md`
- `.agents/plugins/magistr/skills/roadmap-refresh/SKILL.md`
- `.agents/plugins/magistr/skills/signals/SKILL.md`
- `.agents/plugins/magistr/skills/validate/SKILL.md`
- `.agents/plugins/magistr/skills/workspace-routing/SKILL.md`
- `.agents/plugins/magistr/skills/workspace-routing/references/rust-patterns.md`

No root `.mcp.json`, `.claude/`, `.codex/`, or `.agents/skills/` files were created.

## 2. `agy plugin validate --strict --json`

Command:

```powershell
agy.exe plugin validate --strict --json <fixture>\.agents\plugins\magistr
```

Result: exit `0`, 0 errors, 0 warnings (`findings` contains only 1 `note` for the optional `logo`):

```json
{
  "dir": "C:\\Users\\olson\\AppData\\Local\\Temp\\magistr-agy-render-check-554d5482\\.agents\\plugins\\magistr",
  "manifest": "plugin.json",
  "name": "magistr",
  "agentPluginsSpec": false,
  "components": {
    "agents": 0,
    "hooks": 0,
    "mcpServers": 1,
    "rules": 3,
    "sidecars": 0,
    "skills": 9
  },
  "findings": [
    {
      "severity": "note",
      "file": "plugin.json",
      "message": "no logo: the plugin shows a generic icon. Add \"logo\": \"assets/logo.svg\" (a .png, .svg, .jpg, .jpeg or .webp file inside the plugin)"
    }
  ]
}
```

## 3. Check-budget MCP timeout propagation (`magistr repair --yes`)

- Initial `.agents/plugins/magistr/mcp_config.json` emitted `"timeoutSeconds": 900` (matching `CheckOptions::DEFAULT_TIMEOUT_SECS`).
- After adding `"verification": { "checks": { "slow": { "timeout_secs": 1800 } } }` to `<fixture>\.magistr\project.json` and running `magistr.exe repair --yes` (exit `0`), `.agents/plugins/magistr/mcp_config.json` updated to `"timeoutSeconds": 1800`.
- Re-running `agy.exe plugin validate --strict --json <fixture>\.agents\plugins\magistr` exited `0` with 0 errors and 0 warnings.

## 4. Live `agy 1.5.25` headless session check

Command (run in `<fixture>` with `target/debug` prepended to `PATH`):

```powershell
agy.exe -p "<prompt requesting mcp_magistr_magistr_context call, MCP server name, and loaded skill names>" --print-timeout 60s --output-format stream-json --dangerously-skip-permissions --effort low
```

Result: exit `0`, `status: "SUCCESS"`:

- `agy` launched the plugin's `magistr` MCP server and executed `mcp_magistr_magistr_context`, returning `project_id: "magistr-agy-render-check-6d4483"` and `project_root` pointing to the fixture directory.
- Final JSON response reported `mcp_server_seen: "magistr_magistr"` and listed all nine Magistr workflow skills among loaded skills: `craft`, `init`, `next`, `next-loop`, `roadmap`, `roadmap-refresh`, `signals`, `validate`, `workspace-routing`.
- Checking `agy.exe -p "/mcp" --print-timeout 30s --output-format json --dangerously-skip-permissions --effort low` exited `2` with `"/mcp is not available in print mode (it opens the interactive MCP server view)"`.

## 5. `magistr remove --yes` lifecycle check

- Customizing `.agents/plugins/magistr/rules/workflow.md` and running `magistr.exe remove --yes` (exit `0`) removed all 15 unchanged generated plugin files (`plugin.json`, `mcp_config.json`, remaining rules, and skills) while preserving the customized `rules/workflow.md`.
- After deleting the customized file and running `magistr.exe init --agent antigravity --yes`, all 16 plugin files were restored and `agy plugin validate --strict --json` passed again (exit `0`, recorded via server-executed `check_step`).

## 6. Template size and line limits (`workspace-routing` split)

- `crates/magistr-cli/templates/skills/workspace-routing/SKILL.md`: 21,643 bytes / 291 lines raw; 21,745 bytes / 292 lines rendered with provenance footer (`< 24,000` bytes and `< 500` lines).
- `crates/magistr-cli/templates/skills/workspace-routing/references/rust-patterns.md`: 4,193 bytes / 46 lines.
- All emitted rules and skill bodies across `Codex`, `Claude`, and `Antigravity` are checked against `< 24,000` bytes and `< 500` lines by `antigravity_emitter.tests.rs` and `workflow_skills.tests.rs`.

## 7. Headless Verification: Antigravity App Language Server & agy acp (2026-12-06)

Script: `scripts/agy-headless-check.py`

Command (run inside an Antigravity session providing `ANTIGRAVITY_LS_ADDRESS` and `ANTIGRAVITY_CSRF_TOKEN`):

```powershell
python scripts/agy-headless-check.py --require-app-ls
```

Note: Running with `--require-app-ls` inside an Antigravity session reads `ANTIGRAVITY_LS_ADDRESS` and `ANTIGRAVITY_CSRF_TOKEN` from the session environment to query the live App Language Server directly (and never prints or logs the CSRF token). When `ANTIGRAVITY_LS_ADDRESS` is unset and `--require-app-ls` is omitted, the harness skips the Language Server check instead of failing.

Observed result (exit `0`, 2026-12-06):

- **Fixture setup (`git init -q` + `target/debug/magistr.exe init --agent antigravity --yes`)**: generated `plugin.json`, `mcp_config.json`, 3 rule files (`conventions.md`, `tools.md`, `workflow.md`), and all 9 skill `SKILL.md` files under `<fixture>\.agents\plugins\magistr`.
- **Strict plugin validation (`agy.exe plugin validate --strict --json`)**: passed with `0` errors, `0` warnings, `1` optional `logo` note, and `components: {agents: 0, hooks: 0, mcpServers: 1, rules: 3, sidecars: 0, skills: 9}`.
- **ACP slash-command discovery (`agy acp` `initialize` + `session/new` -> `available_commands_update`)**: reported `acpCommandsCount: 27`, including all 9 Magistr workflow skills (`craft`, `init`, `next`, `next-loop`, `roadmap`, `roadmap-refresh`, `signals`, `validate`, `workspace-routing`).
- **Antigravity App Language Server (`GET /healthz` + `POST /exa.language_server_pb.LanguageServerService/GetAllPlugins`)**:
  - `pluginName: "magistr"`, `disabled: false` (matched by fixture plugin path)
  - `mcpServerName: "magistr_magistr"` (`originalServerName: "magistr"`), `timeoutSeconds: 900`, `eagerToolsCount: 12` (all 12 direct tools marked `eager: true`)
  - `rulesCount: 3` (`conventions.md`, `tools.md`, `workflow.md` matched under the fixture plugin `rules/` directory)
  - `skills`: all 9 workflow skills (`craft`, `init`, `next`, `next-loop`, `roadmap`, `roadmap-refresh`, `signals`, `validate`, `workspace-routing`)
- **Scope note**: This verifies live Antigravity App Language Server plugin loading (`GetAllPlugins` RPC) and `agy acp` command discovery headlessly; it does not claim interactive mouse-click or visual UI inspection of the Antigravity App Customizations screen or the interactive `agy` `/mcp` view.
