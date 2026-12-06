#!/usr/bin/env python3
"""Headless verification harness for the Antigravity Magistr plugin.

Exercises `magistr init --agent antigravity --yes` in an isolated git fixture,
validates the rendered plugin with `agy plugin validate --strict --json`,
verifies ACP slash-command discovery via `agy acp`, and optionally queries the
running Antigravity App Language Server (`LanguageServerService/GetAllPlugins`)
to confirm the plugin, eager MCP tools, rules, and skills load cleanly.
"""

from __future__ import annotations

import argparse
from contextlib import nullcontext
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

EXPECTED_RULES = ("conventions.md", "tools.md", "workflow.md")
EXPECTED_SKILLS = (
    "craft",
    "init",
    "next",
    "next-loop",
    "roadmap",
    "roadmap-refresh",
    "signals",
    "validate",
    "workspace-routing",
)
EXPECTED_EAGER_TOOLS = (
    "arrange_steps",
    "check_step",
    "context",
    "discover",
    "edit",
    "execute",
    "finish_step",
    "read",
    "record_progress",
    "search",
    "start_step",
    "write",
)
ACP_TIMEOUT_SECS = 15.0
MIN_MCP_TIMEOUT_SECS = 900


def canonical_path(path: Path) -> Path:
    resolved = str(path.resolve())
    if resolved.startswith("\\\\?\\UNC\\"):
        resolved = "\\\\" + resolved.removeprefix("\\\\?\\UNC\\")
    else:
        resolved = resolved.removeprefix("\\\\?\\")
    return Path(resolved)


REPO_ROOT = canonical_path(Path(__file__).resolve().parents[1])


def normalize_fs_path(raw: str) -> str:
    value = raw.strip()
    if value.startswith("file://"):
        parsed = urllib.parse.urlparse(value)
        value = urllib.request.url2pathname(parsed.path)
    value = value.replace("\\", "/")
    if value.startswith("//?/UNC/"):
        value = "//" + value.removeprefix("//?/UNC/")
    elif value.startswith("//?/"):
        value = value.removeprefix("//?/")
    value = value.rstrip("/")
    if os.name == "nt":
        value = value.lower()
    return value


def resolve_explicit_bin(value: str, label: str) -> Path:
    candidate = Path(value)
    if candidate.is_file():
        return canonical_path(candidate)
    found = shutil.which(value)
    if found:
        return canonical_path(Path(found))
    raise RuntimeError(f"{label} binary not found: {value}")


def resolve_magistr_bin(explicit: str | None) -> Path:
    if explicit:
        return resolve_explicit_bin(explicit, "magistr")
    exe = "magistr.exe" if os.name == "nt" else "magistr"
    debug_bin = REPO_ROOT / "target" / "debug" / exe
    if debug_bin.is_file():
        return debug_bin
    found = shutil.which("magistr")
    if found:
        return canonical_path(Path(found))
    raise RuntimeError(
        f"magistr binary not found at {debug_bin} or on PATH; build it or pass --magistr-bin"
    )


def resolve_agy_bin(explicit: str | None) -> Path:
    if explicit:
        return resolve_explicit_bin(explicit, "agy")
    found = shutil.which("agy")
    if found:
        return canonical_path(Path(found))
    exe = "agy.exe" if os.name == "nt" else "agy"
    home_bin = Path.home() / ".gemini" / "bin" / exe
    if home_bin.is_file():
        return canonical_path(home_bin)
    raise RuntimeError(f"agy binary not found on PATH or at {home_bin}; pass --agy-bin")


def isolated_env(magistr_bin: Path | None = None) -> dict[str, str]:
    env = {
        key: val
        for key, val in os.environ.items()
        if key != "MAGISTR_PROJECT_ID"
        and key != "MAGISTR_WORKFLOW_DATA_DIR"
        and not key.startswith("MAGISTR_WORKSPACE_")
        and not key.startswith("MAGISTR_")
    }
    if magistr_bin is not None:
        bin_dir = str(magistr_bin.parent)
        current_path = env.get("PATH", "")
        env["PATH"] = f"{bin_dir}{os.pathsep}{current_path}" if current_path else bin_dir
    return env


def init_fixture(fixture: Path, magistr_bin: Path) -> Path:
    git_res = subprocess.run(
        ["git", "init", "-q"],
        cwd=fixture,
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
    )
    if git_res.returncode != 0:
        raise RuntimeError(
            f"git init failed ({git_res.returncode}): {git_res.stderr.strip()}"
        )

    init_res = subprocess.run(
        [str(magistr_bin), "init", "--agent", "antigravity", "--yes"],
        cwd=fixture,
        env=isolated_env(),
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    if init_res.returncode != 0:
        raise RuntimeError(
            f"magistr init failed ({init_res.returncode}): "
            f"{init_res.stdout.strip()} {init_res.stderr.strip()}".strip()
        )

    plugin_dir = fixture / ".agents" / "plugins" / "magistr"
    expected_files = [
        plugin_dir / "plugin.json",
        plugin_dir / "mcp_config.json",
        *(plugin_dir / "rules" / rule for rule in EXPECTED_RULES),
        *(plugin_dir / "skills" / skill / "SKILL.md" for skill in EXPECTED_SKILLS),
    ]
    missing = [str(p.relative_to(fixture)) for p in expected_files if not p.is_file()]
    if missing:
        raise RuntimeError(f"magistr init missing expected plugin files: {missing}")
    return plugin_dir


def validate_plugin(agy_bin: Path, fixture: Path, plugin_dir: Path) -> dict:
    res = subprocess.run(
        [str(agy_bin), "plugin", "validate", "--strict", "--json", str(plugin_dir)],
        cwd=fixture,
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    if res.returncode != 0:
        raise RuntimeError(
            f"agy plugin validate failed ({res.returncode}): "
            f"{res.stdout.strip()} {res.stderr.strip()}".strip()
        )
    try:
        payload = json.loads(res.stdout)
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"agy plugin validate emitted invalid JSON: {exc}") from exc

    findings = payload.get("findings", [])
    if not isinstance(findings, list):
        raise RuntimeError("agy plugin validate response missing findings list")

    bad = [
        f
        for f in findings
        if isinstance(f, dict)
        and str(f.get("severity", "")).lower() in ("error", "warning")
    ]
    if bad:
        raise RuntimeError(f"agy plugin validate reported errors/warnings: {bad}")

    notes = sum(
        1
        for f in findings
        if isinstance(f, dict) and str(f.get("severity", "")).lower() == "note"
    )
    return {
        "passed": True,
        "errors": 0,
        "warnings": 0,
        "notes": notes,
        "components": payload.get("components", {}),
    }


def _pump_stream(stream, out_queue: queue.Queue[str | None]) -> None:
    try:
        for line in stream:
            out_queue.put(line)
    finally:
        out_queue.put(None)


def _drain_stderr(stream, lines: list[str]) -> None:
    for line in stream:
        if len(lines) < 200:
            lines.append(line.rstrip("\r\n"))


def _read_acp_message(
    proc: subprocess.Popen[str],
    out_queue: queue.Queue[str | None],
    stderr_lines: list[str],
    deadline: float,
    phase: str,
) -> dict:
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError(
                f"timed out waiting for agy acp response during {phase}; "
                f"stderr={stderr_lines[-5:]}"
            )
        try:
            line = out_queue.get(timeout=remaining)
        except queue.Empty as exc:
            raise TimeoutError(
                f"timed out waiting for agy acp output during {phase}; "
                f"stderr={stderr_lines[-5:]}"
            ) from exc
        if line is None:
            rc = proc.poll()
            raise RuntimeError(
                f"agy acp closed stdout unexpectedly during {phase} (exit={rc}); "
                f"stderr={stderr_lines[-10:]}"
            )
        stripped = line.strip()
        if not stripped:
            continue
        try:
            msg = json.loads(stripped)
        except json.JSONDecodeError as exc:
            raise RuntimeError(
                f"agy acp emitted invalid JSON during {phase}: {exc}"
            ) from exc
        if not isinstance(msg, dict):
            raise RuntimeError(f"agy acp emitted non-object JSON during {phase}")
        return msg


def check_acp_commands(
    agy_bin: Path, magistr_bin: Path, fixture: Path
) -> tuple[int, list[str]]:
    proc = subprocess.Popen(
        [str(agy_bin), "acp"],
        cwd=fixture,
        env=isolated_env(magistr_bin),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
        bufsize=1,
    )
    out_queue: queue.Queue[str | None] = queue.Queue()
    stderr_lines: list[str] = []
    stdout_thread = threading.Thread(
        target=_pump_stream, args=(proc.stdout, out_queue), daemon=True
    )
    stderr_thread = threading.Thread(
        target=_drain_stderr, args=(proc.stderr, stderr_lines), daemon=True
    )
    stdout_thread.start()
    stderr_thread.start()

    try:
        assert proc.stdin is not None
        proc.stdin.write(
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "protocolVersion": 1,
                        "clientInfo": {
                            "name": "magistr-headless-check",
                            "version": "1.0",
                        },
                    },
                }
            )
            + "\n"
        )
        proc.stdin.flush()

        init_deadline = time.monotonic() + ACP_TIMEOUT_SECS
        while True:
            msg = _read_acp_message(
                proc, out_queue, stderr_lines, init_deadline, "initialize"
            )
            if msg.get("id") == 1:
                if "error" in msg:
                    raise RuntimeError(f"agy acp initialize error: {msg['error']}")
                break

        proc.stdin.write(
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "session/new",
                    "params": {"cwd": str(fixture), "mcpServers": []},
                }
            )
            + "\n"
        )
        proc.stdin.flush()

        session_deadline = time.monotonic() + ACP_TIMEOUT_SECS
        got_session_new = False
        available_commands: list[str] | None = None
        while not (got_session_new and available_commands is not None):
            msg = _read_acp_message(
                proc, out_queue, stderr_lines, session_deadline, "session/new"
            )
            if msg.get("id") == 2:
                if "error" in msg:
                    raise RuntimeError(f"agy acp session/new error: {msg['error']}")
                got_session_new = True
            elif msg.get("method") == "session/update":
                params = msg.get("params")
                update = params.get("update") if isinstance(params, dict) else None
                if (
                    isinstance(update, dict)
                    and update.get("sessionUpdate") == "available_commands_update"
                ):
                    raw_commands = update.get("availableCommands", [])
                    if not isinstance(raw_commands, list):
                        raise RuntimeError(
                            "agy acp availableCommands is not a list"
                        )
                    available_commands = [
                        cmd["name"]
                        for cmd in raw_commands
                        if isinstance(cmd, dict) and isinstance(cmd.get("name"), str)
                    ]

        command_set = set(available_commands)
        missing = [skill for skill in EXPECTED_SKILLS if skill not in command_set]
        if missing:
            raise RuntimeError(
                f"agy acp available_commands_update missing Magistr skills: {missing}"
            )
        return len(available_commands), sorted(
            skill for skill in EXPECTED_SKILLS if skill in command_set
        )
    finally:
        if proc.stdin is not None:
            try:
                proc.stdin.close()
            except OSError:
                pass
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
        for stream in (proc.stdout, proc.stderr):
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass
        stdout_thread.join(timeout=1.0)
        stderr_thread.join(timeout=1.0)


def _http_json(
    url: str,
    *,
    method: str = "GET",
    headers: dict[str, str] | None = None,
    body: bytes | None = None,
    timeout: float = 10.0,
) -> dict:
    req = urllib.request.Request(url, data=body, headers=headers or {}, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            status = getattr(resp, "status", 200)
            raw = resp.read().decode("utf-8")
    except urllib.error.HTTPError as exc:
        raise RuntimeError(
            f"Antigravity LS request to {url} failed with HTTP {exc.code}"
        ) from None
    except urllib.error.URLError as exc:
        raise RuntimeError(
            f"Antigravity LS request to {url} failed: {exc.reason}"
        ) from None

    if status != 200:
        raise RuntimeError(f"Antigravity LS request to {url} returned HTTP {status}")
    try:
        payload = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise RuntimeError(
            f"Antigravity LS response from {url} was not valid JSON: {exc}"
        ) from None
    if not isinstance(payload, dict):
        raise RuntimeError(f"Antigravity LS response from {url} was not a JSON object")
    return payload


def check_app_language_server(
    fixture: Path, plugin_dir: Path, require_app_ls: bool
) -> dict:
    addr = os.environ.get("ANTIGRAVITY_LS_ADDRESS", "").strip()
    if not require_app_ls and not addr:
        return {
            "checked": False,
            "skippedReason": "ANTIGRAVITY_LS_ADDRESS is not set",
        }
    if not addr:
        raise RuntimeError(
            "--require-app-ls specified, but ANTIGRAVITY_LS_ADDRESS is missing"
        )
    token = os.environ.get("ANTIGRAVITY_CSRF_TOKEN", "").strip()
    if not token:
        raise RuntimeError(
            "ANTIGRAVITY_CSRF_TOKEN is required when ANTIGRAVITY_LS_ADDRESS is set or --require-app-ls is specified"
        )

    health = _http_json(f"http://{addr}/healthz", timeout=10.0)
    if health.get("status") != "ok":
        raise RuntimeError(
            f"Antigravity LS /healthz did not report status == 'ok': {health.get('status')!r}"
        )

    request_body = json.dumps({"workspaceUris": [fixture.as_uri()]}).encode("utf-8")
    headers = {
        "Content-Type": "application/json",
        "Connect-Protocol-Version": "1",
        "x-codeium-csrf-token": token,
        "x-antigravity-csrf-token": token,
    }
    response = _http_json(
        f"http://{addr}/exa.language_server_pb.LanguageServerService/GetAllPlugins",
        method="POST",
        headers=headers,
        body=request_body,
        timeout=15.0,
    )

    plugins = response.get("plugins", [])
    if not isinstance(plugins, list):
        raise RuntimeError("Antigravity LS GetAllPlugins response missing plugins list")

    expected_plugin_path = normalize_fs_path(str(plugin_dir))
    matched_plugin = None
    seen_summary = []
    for plugin in plugins:
        if not isinstance(plugin, dict):
            continue
        p_name = plugin.get("name")
        p_path = str(plugin.get("path", ""))
        seen_summary.append({"name": p_name, "path": p_path})
        if (
            p_name == "magistr"
            and "/.agents/plugins/magistr" in p_path.replace("\\", "/")
            and normalize_fs_path(p_path) == expected_plugin_path
        ):
            matched_plugin = plugin
            break

    if matched_plugin is None:
        raise RuntimeError(
            f"magistr plugin for fixture not found in GetAllPlugins; seen={seen_summary}"
        )

    disabled = bool(matched_plugin.get("disabled"))
    if disabled:
        raise RuntimeError("magistr plugin is disabled in Antigravity LS GetAllPlugins")

    mcp_servers = matched_plugin.get("mcpServers", [])
    if not isinstance(mcp_servers, list):
        raise RuntimeError("magistr plugin mcpServers is not a list")
    magistr_srv = next(
        (
            srv
            for srv in mcp_servers
            if isinstance(srv, dict) and srv.get("serverName") == "magistr_magistr"
        ),
        None,
    )
    if magistr_srv is None:
        raise RuntimeError("magistr_magistr MCP server not found in GetAllPlugins")
    if magistr_srv.get("originalServerName") != "magistr":
        raise RuntimeError(
            f"unexpected originalServerName: {magistr_srv.get('originalServerName')!r}"
        )
    timeout_seconds = magistr_srv.get("timeoutSeconds")
    if not isinstance(timeout_seconds, (int, float)) or timeout_seconds < MIN_MCP_TIMEOUT_SECS:
        raise RuntimeError(
            f"unexpected timeoutSeconds ({timeout_seconds!r}); expected >= {MIN_MCP_TIMEOUT_SECS}"
        )

    tool_map = magistr_srv.get("toolConfig")
    if not isinstance(tool_map, dict):
        tool_map = magistr_srv.get("tools")
    if not isinstance(tool_map, dict):
        raise RuntimeError("magistr_magistr MCP server missing toolConfig/tools map")

    missing_eager = [
        tool
        for tool in EXPECTED_EAGER_TOOLS
        if not (isinstance(tool_map.get(tool), dict) and tool_map[tool].get("eager") is True)
    ]
    if missing_eager:
        raise RuntimeError(f"magistr_magistr missing eager direct tools: {missing_eager}")

    rules = matched_plugin.get("rules", [])
    if not isinstance(rules, list):
        raise RuntimeError("magistr plugin rules is not a list")
    matched_rules: list[str] = []
    for rule_name in EXPECTED_RULES:
        expected_rule_path = normalize_fs_path(str(plugin_dir / "rules" / rule_name))
        found_rule = False
        for rule in rules:
            if not isinstance(rule, dict):
                continue
            scope = rule.get("scope")
            project_scope = scope.get("projectScope") if isinstance(scope, dict) else None
            abs_file = (
                str(project_scope.get("absoluteFilePath", ""))
                if isinstance(project_scope, dict)
                else ""
            )
            mem_id = str(rule.get("memoryId", ""))
            if (
                normalize_fs_path(abs_file) == expected_rule_path
                or normalize_fs_path(mem_id) == expected_rule_path
            ):
                found_rule = True
                break
        if not found_rule:
            raise RuntimeError(f"expected rule {rule_name} not found in GetAllPlugins")
        matched_rules.append(rule_name)

    skills = matched_plugin.get("skills", [])
    if not isinstance(skills, list):
        raise RuntimeError("magistr plugin skills is not a list")
    skill_paths_by_name: dict[str, str] = {}
    for skill in skills:
        if not isinstance(skill, dict):
            continue
        name = skill.get("name")
        if isinstance(name, str):
            skill_paths_by_name[name] = str(skill.get("path", ""))

    matched_skills: list[str] = []
    for skill_name in EXPECTED_SKILLS:
        if skill_name not in skill_paths_by_name:
            raise RuntimeError(
                f"expected skill {skill_name} not found in GetAllPlugins"
            )
        raw_skill_path = skill_paths_by_name[skill_name]
        expected_skill_path = normalize_fs_path(
            str(plugin_dir / "skills" / skill_name / "SKILL.md")
        )
        if raw_skill_path and normalize_fs_path(raw_skill_path) != expected_skill_path:
            raise RuntimeError(
                f"skill {skill_name} resolved to unexpected path: {raw_skill_path}"
            )
        matched_skills.append(skill_name)

    return {
        "checked": True,
        "pluginName": matched_plugin.get("name"),
        "disabled": disabled,
        "mcpServerName": magistr_srv.get("serverName"),
        "timeoutSeconds": timeout_seconds,
        "eagerToolsCount": len(EXPECTED_EAGER_TOOLS),
        "rulesCount": len(matched_rules),
        "skills": sorted(matched_skills),
    }


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Verify Antigravity Magistr plugin generation, validation, ACP discovery, and LS loading."
    )
    parser.add_argument(
        "--magistr-bin",
        help="Path to the magistr binary (default: <repo>/target/debug/magistr[.exe], else PATH).",
    )
    parser.add_argument(
        "--agy-bin",
        help="Path to the agy binary (default: PATH, else ~/.gemini/bin/agy[.exe]).",
    )
    parser.add_argument(
        "--fixture-dir",
        help="Optional fixture directory to use instead of a temporary directory.",
    )
    parser.add_argument(
        "--require-app-ls",
        action="store_true",
        help="Fail if ANTIGRAVITY_LS_ADDRESS / ANTIGRAVITY_CSRF_TOKEN is unavailable instead of skipping the LS check.",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    magistr_bin = resolve_magistr_bin(args.magistr_bin)
    agy_bin = resolve_agy_bin(args.agy_bin)

    if args.fixture_dir:
        explicit_dir = Path(args.fixture_dir)
        explicit_dir.mkdir(parents=True, exist_ok=True)
        fixture_ctx = nullcontext(str(explicit_dir))
    else:
        fixture_ctx = tempfile.TemporaryDirectory(
            prefix="magistr-agy-headless-", ignore_cleanup_errors=True
        )

    with fixture_ctx as raw_dir:
        fixture = canonical_path(Path(raw_dir))
        plugin_dir = init_fixture(fixture, magistr_bin)
        validation = validate_plugin(agy_bin, fixture, plugin_dir)
        acp_count, acp_skills = check_acp_commands(agy_bin, magistr_bin, fixture)
        app_ls = check_app_language_server(fixture, plugin_dir, args.require_app_ls)

        summary = {
            "fixture": str(fixture),
            "validation": validation,
            "acpCommandsCount": acp_count,
            "acpMagistrSkills": acp_skills,
            "appLanguageServer": app_ls,
        }
        print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:
        print(f"agy-headless-check: ERROR: {exc}", file=sys.stderr)
        raise SystemExit(1)
