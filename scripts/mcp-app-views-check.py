#!/usr/bin/env python3
"""Headless Playwright verification and screenshot harness for MCP App views."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import html
import json
from pathlib import Path
import re
import sys

from playwright.sync_api import sync_playwright

ROOT = Path(str(Path(__file__).resolve().parents[1]).removeprefix("\\\\?\\")).resolve()
OVERVIEW_HTML_PATH = ROOT / "crates/magistr-workflow/src/mcp/views/overview.html"
MAX_HTML_BYTES = 10 * 1024 * 1024

FORBIDDEN_PATTERNS = [
    ("external_http", re.compile(r"https?://", re.IGNORECASE)),
    ("external_ws", re.compile(r"wss?://", re.IGNORECASE)),
    ("fetch_call", re.compile(r"\bfetch\s*\(")),
    ("xmlhttprequest", re.compile(r"\bXMLHttpRequest\b")),
    ("websocket", re.compile(r"\bWebSocket\b")),
    ("local_storage", re.compile(r"\blocalStorage\b")),
    ("session_storage", re.compile(r"\bsessionStorage\b")),
    ("indexed_db", re.compile(r"\bindexedDB\b")),
    ("document_cookie", re.compile(r"\bdocument\.cookie\b")),
]

LIGHT_HOST_VARS = {
    "--color-background-primary": "#fcfaf5",
    "--color-background-secondary": "#f1eee6",
    "--color-background-tertiary": "#e7e3d9",
    "--color-text-primary": "#29272e",
    "--color-text-secondary": "#534d5d",
    "--color-text-tertiary": "#655f70",
    "--color-text-success": "#1d5c40",
    "--color-text-danger": "#9e2241",
    "--color-text-warning": "#744f08",
    "--color-border-primary": "#c9c2b6",
    "--color-border-secondary": "#ded8cc",
    "--color-ring-primary": "#58409b",
    "--font-sans": "-apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, sans-serif",
}

DARK_HOST_VARS = {
    "--color-background-primary": "#131419",
    "--color-background-secondary": "#1c1e26",
    "--color-background-tertiary": "#292c38",
    "--color-text-primary": "#f5f3ee",
    "--color-text-secondary": "#c1c3cf",
    "--color-text-tertiary": "#9ea1b2",
    "--color-text-success": "#9fe0bc",
    "--color-text-danger": "#ffb4c2",
    "--color-text-warning": "#f0ce8b",
    "--color-border-primary": "#45495c",
    "--color-border-secondary": "#2e3240",
    "--color-ring-primary": "#c4b7ff",
    "--font-sans": "-apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, sans-serif",
}


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def build_fixtures() -> dict:
    context_payload = {
        "version": 1,
        "step": None,
        "check_result": {
            "id": "cr-reused-02",
            "duration_ms": 85,
            "outcome": {
                "passed": True,
                "verified": True,
                "command": "./scripts/workspace-source-check.sh",
                "exit_code": 0,
                "execution": {"kind": "reused", "check_result_id": "cr-prev-01"},
                "details": "Reused verified result from unchanged inputs (cr-prev-01).",
            },
        },
        "project_id": "magistr-5a5bc6",
        "project_root": "D:\\Code\\agents\\magistr",
        "owner_epoch": "240",
        "phase": "implementing",
        "phase_step": "app-view-serving-html-and-harness",
        "phase_cycle": "2026-12-05T22:55:47.805111200+00:00",
        "checks": [
            {
                "key": "check",
                "commands": [
                    {
                        "name": "check",
                        "command": "cargo check --workspace --all-targets",
                        "required": True,
                    }
                ],
            }
        ],
    }

    run_status = {
        "project_id": "magistr-5a5bc6",
        "execution": {
            "working_copy": "D:\\Code\\agents\\magistr",
            "execution_id": "default",
            "owner_generation": 240,
        },
        "run_id": "172bf104-1038-4284-80b3-b91038390c34",
        "goal": {
            "description": "Serve self-contained HTML views to capable hosts and keep text-only hosts byte-for-byte unchanged.",
            "acceptance_criteria": [
                "Capable hosts link ui:// views; text-only hosts remain unchanged.",
                "Self-contained HTML under 10 MiB with zero network or storage use.",
            ],
            "constraints": [],
            "scope": "task:app-view-serving",
            "verification": "focused",
            "status": "active",
            "project_id": "magistr-5a5bc6",
            "created_at": "2026-12-05T22:55:47.805111200+00:00",
        },
        "steps": {
            "planned": 2,
            "active": 1,
            "waiting": 0,
            "done": 1,
            "skipped": 0,
            "total": 4,
        },
        "step_list": [
            {
                "id": "app-view-serving-core",
                "title": "Add AppViews owner and wire capability-gated endpoints",
                "type": "implement",
                "status": "done",
                "estimate": None,
                "progress_count": 1,
                "checks_count": 1,
                "artifacts_count": 1,
            },
            {
                "id": "app-view-serving-html-and-harness",
                "title": "Build self-contained overview.html view and Playwright verification harness",
                "type": "implement",
                "status": "active",
                "estimate": None,
                "progress_count": 2,
                "checks_count": 3,
                "artifacts_count": 0,
            },
        ],
        "active_step": {
            "id": "app-view-serving-html-and-harness",
            "title": "Build self-contained overview.html view and Playwright verification harness",
            "type": "implement",
            "status": "active",
            "estimate": None,
            "started_at": "2026-12-05T23:05:10.187293500+00:00",
            "artifacts": [],
            "progress": [
                {
                    "id": 1,
                    "timestamp": "2026-12-05T23:08:00Z",
                    "type": "code",
                    "description": "Implemented MCP Apps message bridge and sandbox-safe overview layout.",
                    "files_touched": ["crates/magistr-workflow/src/mcp/views/overview.html"],
                    "tools_used": [],
                    "result": "Ready for headless verification",
                },
                {
                    "id": 2,
                    "timestamp": "2026-12-05T23:12:00Z",
                    "type": "code",
                    "description": "Added Playwright verification harness and layout checks.",
                    "files_touched": ["scripts/mcp-app-views-check.py"],
                    "tools_used": [],
                    "result": "Running view checks",
                },
            ],
            "checks": [
                {
                    "check_result_id": "cr-pass-01",
                    "type": "test",
                    "name": "app-views",
                    "passed": True,
                    "required": True,
                    "verified": True,
                    "command": "cargo nextest run -p magistr-workflow app_views",
                    "exit_code": 0,
                    "duration_ms": 1420,
                    "details": "Summary [ 1.42s] 10 tests run: 10 passed, 0 skipped.",
                    "timestamp": "2026-12-05T23:10:05Z",
                },
                {
                    "check_result_id": "cr-reused-02",
                    "type": "lint",
                    "name": "workspace-source",
                    "passed": True,
                    "required": True,
                    "verified": True,
                    "reused": True,
                    "execution": {"kind": "reused", "check_result_id": "cr-prev-01"},
                    "command": "./scripts/workspace-source-check.sh",
                    "exit_code": 0,
                    "duration_ms": 85,
                    "details": "Reused verified result from unchanged inputs (cr-prev-01).",
                    "timestamp": "2026-12-05T23:10:06Z",
                },
                {
                    "check_result_id": "cr-fail-03",
                    "type": "lint",
                    "name": "clippy",
                    "passed": False,
                    "required": True,
                    "verified": True,
                    "command": "cargo clippy -p magistr-workflow --all-targets -- -D warnings",
                    "exit_code": 101,
                    "duration_ms": 2890,
                    "details": "error: unused variable `capabilities` in src/mcp/app_views.rs:42:9\nnote: `-D warnings` implied by `-D warnings`",
                    "timestamp": "2026-12-05T23:10:09Z",
                },
            ],
        },
        "recent_progress": [],
        "checks": [
            {
                "step_id": "app-view-serving-html-and-harness",
                "name": "app-views",
                "type": "test",
                "passed": True,
                "required": True,
                "verified": True,
            },
            {
                "step_id": "app-view-serving-html-and-harness",
                "name": "workspace-source",
                "passed": True,
                "type": "lint",
                "required": True,
                "verified": True,
            },
            {
                "step_id": "app-view-serving-html-and-harness",
                "name": "clippy",
                "type": "lint",
                "passed": False,
                "required": True,
                "verified": True,
            },
        ],
        "artifacts": [],
        "decision_refs": [],
    }

    plan_status = {
        "project_id": "magistr-5a5bc6",
        "counts": {
            "idea": 4,
            "to_do": 25,
            "in_progress": 1,
            "waiting": 1,
            "done": 1,
            "retired": 0,
            "total": 32,
            "waiting_on": {"disproved": 0, "condition": 0, "person": 1, "outside": 0, "total": 1},
        },
        "next": "agy-session-provider",
        "active_total": 31,
        "omitted_active": 0,
        "match_count": 31,
        "tasks": [
            {
                "id": "agy-session-provider",
                "title": "magistr start, next and next-loop can run Antigravity sessions through agy's protocol server",
                "name": "Session provider",
                "status": "to_do",
                "priority": 100,
                "band": "critical",
                "deps": [],
                "feature": "Antigravity",
            }
        ],
        "recent_done": [],
        "note": "",
        "next_page": None,
    }

    return {
        "context": context_payload,
        "run_status": run_status,
        "plan_status": plan_status,
    }


def build_host_html(
    view_html: str,
    fixtures: dict,
    mock_mode: str = "normal",
    init_tool_name: str | None = None,
) -> str:
    escaped_srcdoc = html.escape(view_html, quote=True)
    init_host_context: dict = {"theme": "light", "styles": {"variables": LIGHT_HOST_VARS}}
    if init_tool_name is not None:
        init_host_context["toolInfo"] = {"tool": {"name": init_tool_name}}
    harness_config = json.dumps(
        {
            "initHostContext": init_host_context,
            "fixtures": fixtures,
            "mockMode": mock_mode,
        }
    ).replace("</", "<\\/")
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>MCP Apps Host Harness</title>
<style>
  html, body {{ margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; }}
  #app-frame {{ width: 100%; height: 100vh; border: 0; display: block; }}
</style>
<script>
(function () {{
  const cfg = {harness_config};
  window.__harness = {{
    messages: [],
    initializedSent: false,
    initializedAck: false,
    pingReplies: [],
    toolCalls: [],
    inFlight: 0,
    maxInFlight: 0,
    mockDelayMs: 0,
    mockMode: cfg.mockMode || "normal",
    initHostContext: cfg.initHostContext,
    fixtures: cfg.fixtures
  }};

  window.addEventListener("message", function (event) {{
    const msg = event.data;
    if (!msg || typeof msg !== "object" || msg.jsonrpc !== "2.0") return;
    window.__harness.messages.push(msg);
    const frame = document.getElementById("app-frame");
    const frameWin = frame && frame.contentWindow;
    if (!frameWin) return;

    if (msg.method === "ui/initialize" && msg.id !== undefined) {{
      window.__harness.initializedSent = true;
      frameWin.postMessage({{
        jsonrpc: "2.0",
        id: msg.id,
        result: {{
          protocolVersion: "2026-01-26",
          hostInfo: {{ name: "MagistrHarness", version: "1.0.0" }},
          hostCapabilities: {{}},
          hostContext: window.__harness.initHostContext
        }}
      }}, "*");
      return;
    }}

    if (msg.method === "ui/notifications/initialized") {{
      window.__harness.initializedAck = true;
      return;
    }}

    if (msg.id !== undefined && !msg.method) {{
      window.__harness.pingReplies.push(msg);
      return;
    }}

    if (msg.method === "tools/call" && msg.id !== undefined) {{
      window.__harness.toolCalls.push(msg);
      window.__harness.inFlight += 1;
      if (window.__harness.inFlight > window.__harness.maxInFlight) {{
        window.__harness.maxInFlight = window.__harness.inFlight;
      }}
      const delay = window.__harness.mockDelayMs || 0;
      const mode = window.__harness.mockMode;
      setTimeout(function () {{
        window.__harness.inFlight -= 1;
        let result = null;
        let rpcError = null;
        const name = msg.params && msg.params.name;
        if (mode === "server_error") {{
          result = {{ isError: true, content: [{{ type: "text", text: "Server error" }}] }};
        }} else if (mode === "invalid_receipt") {{
          result = {{ content: [{{ type: "text", text: JSON.stringify({{ unexpected: true }}) }}] }};
        }} else if (mode === "json_failure_message") {{
          result = {{
            isError: true,
            content: [{{
              type: "text",
              text: JSON.stringify({{
                ok: false,
                receipts: [],
                failure: {{
                  operation: "run_status",
                  code: "operation_failed",
                  message: "Stopped after this response. Earlier effects remain applied; do not replay the script."
                }},
                automaticReplay: false
              }})
            }}]
          }};
        }} else if (mode === "json_failure_code_only") {{
          result = {{
            isError: true,
            content: [{{
              type: "text",
              text: JSON.stringify({{ ok: false, failure: {{ code: "operation_limit" }} }})
            }}]
          }};
        }} else if (mode === "malformed_json_error") {{
          result = {{
            isError: true,
            content: [{{ type: "text", text: "{{malformed json payload" }}]
          }};
        }} else if (mode === "direct_service") {{
          if (name === "magistr_context") {{
            result = {{ structuredContent: window.__harness.fixtures.context }};
          }} else if (name === "run_status") {{
            result = {{ structuredContent: window.__harness.fixtures.run_status }};
          }} else if (name === "plan_status") {{
            result = {{ structuredContent: window.__harness.fixtures.plan_status }};
          }} else {{
            rpcError = {{
              code: -32602,
              message: "unknown tool '" + name + "'; expected a decision_*, run_*, plan_*, or request_* name"
            }};
          }}
        }} else if (mode === "direct_is_error") {{
          if (name === "magistr_context") {{
            result = {{ structuredContent: window.__harness.fixtures.context }};
          }} else if (name === "run_status") {{
            result = {{ structuredContent: window.__harness.fixtures.run_status }};
          }} else if (name === "plan_status") {{
            result = {{ structuredContent: window.__harness.fixtures.plan_status }};
          }} else {{
            result = {{ isError: true, content: [{{ type: "text", text: "Unknown tool" }}] }};
          }}
        }} else {{
          if (name === "context") {{
            result = {{ structuredContent: window.__harness.fixtures.context }};
          }} else if (name === "execute") {{
            result = {{
              structuredContent: {{
                ok: true,
                receipts: [
                  {{ operation: "run_status", arguments: {{}}, result: window.__harness.fixtures.run_status, failed: false }},
                  {{ operation: "plan_status", arguments: {{}}, result: window.__harness.fixtures.plan_status, failed: false }}
                ],
                value: {{
                  run: window.__harness.fixtures.run_status,
                  plan: window.__harness.fixtures.plan_status
                }}
              }}
            }};
          }} else {{
            result = {{ isError: true, content: [{{ type: "text", text: "Unknown tool" }}] }};
          }}
        }}
        if (rpcError) {{
          frameWin.postMessage({{
            jsonrpc: "2.0",
            id: msg.id,
            error: rpcError
          }}, "*");
        }} else {{
          frameWin.postMessage({{
            jsonrpc: "2.0",
            id: msg.id,
            result: result
          }}, "*");
        }}
      }}, delay);
    }}
  }});

  window.__sendToView = function (payload) {{
    document.getElementById("app-frame").contentWindow.postMessage(payload, "*");
  }};
}})();
</script>
</head>
<body>
<iframe id="app-frame" style="width:100%;height:100vh;border:0;display:block;" srcdoc="{escaped_srcdoc}"></iframe>
</body>
</html>
"""


RUNTIME_SANDBOX_SPY = """
(() => {
  if (window.__sandboxSpyInstalled) return;
  window.__sandboxSpyInstalled = true;
  window.__sandboxViolations = [];
  const record = (kind) => window.__sandboxViolations.push(kind);
  for (const name of ["fetch", "XMLHttpRequest", "WebSocket"]) {
    try {
      const orig = window[name];
      if (orig) {
        window[name] = function () {
          record(name);
          throw new Error("Blocked in sandbox: " + name);
        };
      }
    } catch (_) {}
  }
  try {
    if (window.indexedDB && typeof window.indexedDB.open === "function") {
      const origOpen = window.indexedDB.open.bind(window.indexedDB);
      window.indexedDB.open = function () {
        record("indexedDB.open");
        return origOpen.apply(this, arguments);
      };
    }
  } catch (_) {}
  for (const storeName of ["localStorage", "sessionStorage"]) {
    try {
      const store = window[storeName];
      if (store) {
        for (const fn of ["getItem", "setItem", "removeItem", "clear"]) {
          const origFn = store[fn].bind(store);
          store[fn] = function () {
            record(storeName + "." + fn);
            return origFn.apply(this, arguments);
          };
        }
      }
    } catch (_) {}
  }
  try {
    const desc = Object.getOwnPropertyDescriptor(Document.prototype, "cookie");
    if (desc && desc.configurable) {
      Object.defineProperty(document, "cookie", {
        configurable: true,
        get() { record("document.cookie:get"); return desc.get ? desc.get.call(document) : ""; },
        set(v) { record("document.cookie:set"); return desc.set ? desc.set.call(document, v) : undefined; }
      });
    }
  } catch (_) {}
})();
"""


def verify_static_sandbox(view_html: str, view_bytes: bytes) -> None:
    assert 0 < len(view_bytes) <= MAX_HTML_BYTES, f"overview.html byte length out of range: {len(view_bytes)}"
    assert "<!doctype html>" in view_html, "overview.html must include <!doctype html>"
    for label, pattern in FORBIDDEN_PATTERNS:
        match = pattern.search(view_html)
        assert match is None, f"Forbidden sandbox pattern {label!r} matched {match.group(0)!r} in overview.html"


def launch_browser(playwright):
    try:
        browser = playwright.webkit.launch(headless=True)
        return browser, "webkit"
    except Exception:
        browser = playwright.chromium.launch(headless=True)
        return browser, "chromium"


def assert_layout_bounds(frame, viewport_width: int) -> None:
    metrics = frame.evaluate(
        """(vw) => {
          const doc = document.documentElement;
          const items = Array.from(document.querySelectorAll("button, [role='option']")).filter((el) => {
            if (el.closest("[hidden]")) return false;
            const style = getComputedStyle(el);
            return style.display !== "none" && style.visibility !== "hidden";
          }).map((el) => {
            const r = el.getBoundingClientRect();
            return {
              text: (el.textContent || "").trim().slice(0, 48),
              x: r.x,
              y: r.y,
              width: r.width,
              height: r.height
            };
          });
          return {
            scrollWidth: doc.scrollWidth,
            clientWidth: doc.clientWidth,
            items
          };
        }""",
        viewport_width,
    )
    assert metrics["scrollWidth"] <= metrics["clientWidth"], (
        f"Horizontal overflow at {viewport_width}px: "
        f"scrollWidth={metrics['scrollWidth']} > clientWidth={metrics['clientWidth']}"
    )
    boxes = metrics["items"]
    assert boxes, "Expected visible interactive elements"
    for item in boxes:
        assert item["width"] > 0 and item["height"] > 0, f"Zero-sized element: {item}"
        assert item["x"] >= -0.5, f"Element starts off left edge: {item}"
        assert item["x"] + item["width"] <= viewport_width + 0.5, (
            f"Element overflows right edge ({viewport_width}px): {item}"
        )
        assert item["y"] >= 0, f"Element clipped above top edge: {item}"
    for i, a in enumerate(boxes):
        for b in boxes[i + 1 :]:
            overlap_x = min(a["x"] + a["width"], b["x"] + b["width"]) - max(a["x"], b["x"])
            overlap_y = min(a["y"] + a["height"], b["y"] + b["height"]) - max(a["y"], b["y"])
            assert not (overlap_x > 1.0 and overlap_y > 1.0), f"Overlapping interactive controls: {a} vs {b}"


def run_checks(capture_dir: Path | None) -> dict:
    view_bytes = OVERVIEW_HTML_PATH.read_bytes()
    view_html = view_bytes.decode("utf-8")
    verify_static_sandbox(view_html, view_bytes)

    fixtures = build_fixtures()
    host_html = build_host_html(view_html, fixtures)
    network_requests: list[str] = []
    page_errors: list[str] = []
    checks: dict[str, bool] = {
        "static_sandbox": True,
        "zero_network_and_storage": False,
        "mcp_apps_handshake": False,
        "empty_state_initial_render": False,
        "initial_tool_result_render": False,
        "concurrency_cap_max_4": False,
        "receipt_validation_non_destructive": False,
        "plain_language_error_extraction": False,
        "theme_switching": False,
        "keyboard_navigation": False,
        "layout_bounds_compact_360x760": False,
        "compact_unclipped_full_stack": False,
        "layout_bounds_desktop_960x720": False,
        "direct_surface_fallback": False,
    }

    with sync_playwright() as p:
        browser, renderer = launch_browser(p)
        renderer_version = browser.version
        context = browser.new_context(viewport={"width": 960, "height": 720})
        context.add_init_script(RUNTIME_SANDBOX_SPY)
        page = context.new_page()

        def handle_route(route):
            url = route.request.url
            if re.match(r"^(https?|wss?)://", url, re.IGNORECASE):
                network_requests.append(url)
                route.abort()
                return
            route.continue_()

        page.route("**/*", handle_route)
        page.on("pageerror", lambda err: page_errors.append(str(err)))
        page.set_content(host_html)

        # 2. Handshake: ui/initialize -> ui/notifications/initialized + ping
        page.wait_for_function(
            "() => window.__harness && window.__harness.initializedSent && window.__harness.initializedAck"
        )
        init_msg = page.evaluate(
            "() => window.__harness.messages.find((m) => m.method === 'ui/initialize')"
        )
        assert init_msg is not None and init_msg["id"] == 1
        assert init_msg["params"]["protocolVersion"] == "2026-01-26"
        assert init_msg["params"]["appInfo"]["name"] == "Magistr"

        page.evaluate(
            "() => window.__sendToView({ jsonrpc: '2.0', id: 9001, method: 'ping', params: {} })"
        )
        page.wait_for_function("() => window.__harness.pingReplies.some((r) => r.id === 9001)")
        ping_reply = page.evaluate(
            "() => window.__harness.pingReplies.find((r) => r.id === 9001)"
        )
        assert ping_reply == {"jsonrpc": "2.0", "id": 9001, "result": {}}
        checks["mcp_apps_handshake"] = True

        app_frame = next(f for f in page.frames if f != page.main_frame)

        # 2b. Empty-state initial render before any tool-input or tool-result
        assert app_frame.locator("#project-name").inner_text() == "Magistr"
        assert app_frame.locator("#phase-pill").inner_text() == "Waiting"
        assert app_frame.locator("#status-text").inner_text() == "Ready"
        assert app_frame.locator("#step-title").inner_text() == "No active step"
        assert app_frame.locator("#step-status-pill").inner_text() == "Idle"
        assert app_frame.locator("#checks-summary").inner_text() == "0 checks"
        assert app_frame.locator("#plan-total").inner_text() == "0 tasks"
        assert app_frame.locator("#next-ready-title").inner_text() == "No ready task"
        assert not app_frame.locator("#notice-banner").is_visible()
        checks["empty_state_initial_render"] = True

        # 3. Initial ui/notifications/tool-input & tool-result
        page.evaluate(
            "() => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-input', params: { arguments: {} } })"
        )
        assert app_frame.locator("#loading-dot").is_visible()

        page.evaluate(
            "(payload) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { structuredContent: payload } })",
            fixtures,
        )
        app_frame.locator("#loading-dot").wait_for(state="hidden")

        assert app_frame.locator("#project-name").inner_text() == "magistr-5a5bc6"
        assert app_frame.locator("#phase-pill").inner_text() == "Implementing"
        assert "Build self-contained overview.html" in app_frame.locator("#step-title").inner_text()
        assert app_frame.locator("#step-progress").inner_text() == "Progress: 2 updates"
        assert "Serve self-contained HTML views" in app_frame.locator("#goal-summary").inner_text()

        checks_text = app_frame.locator("#checks-list").inner_text()
        for expected in (
            "app-views",
            "Pass",
            "workspace-source",
            "Reused",
            "clippy",
            "Fail",
            "Exit 0",
            "Exit 101",
            "1.4s",
            "85ms",
            "2.9s",
        ):
            assert expected in checks_text, f"Missing {expected!r} in checks list: {checks_text}"

        assert app_frame.locator("#count-ready").inner_text() == "25"
        assert app_frame.locator("#count-in-progress").inner_text() == "1"
        assert app_frame.locator("#count-waiting").inner_text() == "1"
        assert app_frame.locator("#count-done").inner_text() == "1"
        assert "Antigravity sessions" in app_frame.locator("#next-ready-title").inner_text()
        checks["initial_tool_result_render"] = True

        # 4. Concurrency cap (6 concurrent calls, 50ms delay, maxInFlight in [2, 4])
        page.evaluate(
            """() => {
              window.__harness.toolCalls = [];
              window.__harness.inFlight = 0;
              window.__harness.maxInFlight = 0;
              window.__harness.mockDelayMs = 50;
            }"""
        )
        results_count = app_frame.evaluate(
            """async () => {
              const res = await Promise.all(
                [0, 1, 2, 3, 4, 5].map(() => window.magistrView.callServerTool("context", {}))
              );
              return res.length;
            }"""
        )
        assert results_count == 6
        concurrency = page.evaluate(
            "() => ({ count: window.__harness.toolCalls.length, maxInFlight: window.__harness.maxInFlight })"
        )
        assert concurrency["count"] == 6, concurrency
        assert 2 <= concurrency["maxInFlight"] <= 4, concurrency
        page.evaluate("() => { window.__harness.mockDelayMs = 0; }")
        checks["concurrency_cap_max_4"] = True

        # 5. Receipt validation: server_error and malformed receipt keep existing valid data intact
        snapshot_before = app_frame.evaluate(
            """() => ({
              project: document.getElementById("project-name").textContent,
              step: document.getElementById("step-title").textContent,
              checks: document.getElementById("checks-list").textContent,
              nextReady: document.getElementById("next-ready-title").textContent
            })"""
        )
        page.evaluate("() => { window.__harness.mockMode = 'server_error'; }")
        app_frame.locator("#refresh-btn").click()
        app_frame.locator("#notice-banner").wait_for(state="visible")
        assert "Server error" in app_frame.locator("#notice-message").inner_text()
        snapshot_after_err = app_frame.evaluate(
            """() => ({
              project: document.getElementById("project-name").textContent,
              step: document.getElementById("step-title").textContent,
              checks: document.getElementById("checks-list").textContent,
              nextReady: document.getElementById("next-ready-title").textContent
            })"""
        )
        assert snapshot_before == snapshot_after_err

        app_frame.locator("#notice-dismiss").click()
        app_frame.locator("#notice-banner").wait_for(state="hidden")
        page.evaluate("() => { window.__harness.mockMode = 'invalid_receipt'; }")
        app_frame.locator("#refresh-btn").click()
        app_frame.locator("#notice-banner").wait_for(state="visible")
        snapshot_after_invalid = app_frame.evaluate(
            """() => ({
              project: document.getElementById("project-name").textContent,
              step: document.getElementById("step-title").textContent,
              checks: document.getElementById("checks-list").textContent,
              nextReady: document.getElementById("next-ready-title").textContent
            })"""
        )
        assert snapshot_before == snapshot_after_invalid

        # 5b. Plain-language extraction for isError + JSON failure.message, failure.code, malformed JSON, and stopped.message
        app_frame.locator("#notice-dismiss").click()
        app_frame.locator("#notice-banner").wait_for(state="hidden")
        page.evaluate("() => { window.__harness.mockMode = 'json_failure_message'; }")
        app_frame.locator("#refresh-btn").click()
        app_frame.locator("#notice-banner").wait_for(state="visible")
        failure_msg_text = app_frame.locator("#notice-message").inner_text()
        assert "Stopped after this response." in failure_msg_text, failure_msg_text
        for leaked in ("{", "}", "automaticReplay", "operation_failed", "receipts"):
            assert leaked not in failure_msg_text, f"Leaked raw JSON/key {leaked!r}: {failure_msg_text}"
        assert snapshot_before == app_frame.evaluate(
            """() => ({
              project: document.getElementById("project-name").textContent,
              step: document.getElementById("step-title").textContent,
              checks: document.getElementById("checks-list").textContent,
              nextReady: document.getElementById("next-ready-title").textContent
            })"""
        )

        app_frame.locator("#notice-dismiss").click()
        app_frame.locator("#notice-banner").wait_for(state="hidden")
        page.evaluate("() => { window.__harness.mockMode = 'json_failure_code_only'; }")
        app_frame.locator("#refresh-btn").click()
        app_frame.locator("#notice-banner").wait_for(state="visible")
        code_only_text = app_frame.locator("#notice-message").inner_text()
        assert "Status query stopped before finishing." in code_only_text, code_only_text
        assert "{" not in code_only_text and "operation_limit" not in code_only_text, code_only_text

        app_frame.locator("#notice-dismiss").click()
        app_frame.locator("#notice-banner").wait_for(state="hidden")
        page.evaluate("() => { window.__harness.mockMode = 'malformed_json_error'; }")
        app_frame.locator("#refresh-btn").click()
        app_frame.locator("#notice-banner").wait_for(state="visible")
        malformed_text = app_frame.locator("#notice-message").inner_text()
        assert "Status query did not complete." in malformed_text, malformed_text
        assert "{" not in malformed_text, malformed_text

        app_frame.locator("#notice-dismiss").click()
        app_frame.locator("#notice-banner").wait_for(state="hidden")
        page.evaluate(
            "() => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { structuredContent: { ok: false, failure: { message: 'Work graph locked.' }, stopped: { message: 'Older stopped message.' } } } })"
        )
        app_frame.locator("#notice-banner").wait_for(state="visible")
        prefer_failure_text = app_frame.locator("#notice-message").inner_text()
        assert "Work graph locked." in prefer_failure_text and "Older stopped message" not in prefer_failure_text, prefer_failure_text

        app_frame.locator("#notice-dismiss").click()
        app_frame.locator("#notice-banner").wait_for(state="hidden")
        page.evaluate(
            "() => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { structuredContent: { ok: false, stopped: { message: 'Paused for review.' } } } })"
        )
        app_frame.locator("#notice-banner").wait_for(state="visible")
        stopped_text = app_frame.locator("#notice-message").inner_text()
        assert "Paused for review." in stopped_text, stopped_text

        page.evaluate("() => { window.__harness.mockMode = 'normal'; }")
        app_frame.locator("#refresh-btn").click()
        app_frame.locator("#notice-banner").wait_for(state="hidden")
        checks["receipt_validation_non_destructive"] = True
        checks["plain_language_error_extraction"] = True

        # 6. Theme switching
        page.evaluate(
            "(vars) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/host-context-changed', params: { theme: 'dark', styles: { variables: vars } } })",
            DARK_HOST_VARS,
        )
        dark_styles = app_frame.evaluate(
            """() => ({
              theme: document.documentElement.getAttribute("data-theme"),
              bg: getComputedStyle(document.body).backgroundColor,
              fg: getComputedStyle(document.body).color
            })"""
        )
        assert dark_styles["theme"] == "dark", dark_styles
        assert dark_styles["bg"] == "rgb(19, 20, 25)", dark_styles
        assert dark_styles["fg"] == "rgb(245, 243, 238)", dark_styles

        page.evaluate(
            "(vars) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/host-context-changed', params: { theme: 'light', styles: { variables: vars } } })",
            LIGHT_HOST_VARS,
        )
        light_styles = app_frame.evaluate(
            """() => ({
              theme: document.documentElement.getAttribute("data-theme"),
              bg: getComputedStyle(document.body).backgroundColor,
              fg: getComputedStyle(document.body).color
            })"""
        )
        assert light_styles["theme"] == "light", light_styles
        assert light_styles["bg"] == "rgb(252, 250, 245)", light_styles
        assert light_styles["fg"] == "rgb(41, 39, 46)", light_styles
        checks["theme_switching"] = True

        # 7. Keyboard navigation
        app_frame.locator("#refresh-btn").focus()
        page.keyboard.press("Tab")
        focused_in_list = app_frame.evaluate(
            "() => document.getElementById('checks-list').contains(document.activeElement)"
        )
        assert focused_in_list, "Tab from Refresh must move focus to check list"
        initial_detail = app_frame.locator("#check-detail").inner_text()
        assert "app-views" in initial_detail

        page.keyboard.press("ArrowDown")
        page.keyboard.press("Enter")
        second_detail = app_frame.locator("#check-detail").inner_text()
        assert "workspace-source" in second_detail and "Reused" in second_detail, second_detail

        page.keyboard.press("ArrowDown")
        third_detail = app_frame.locator("#check-detail").inner_text()
        assert "clippy" in third_detail and "Exit code: 101" in third_detail, third_detail

        page.keyboard.press("ArrowUp")
        page.keyboard.press("ArrowUp")
        assert "app-views" in app_frame.locator("#check-detail").inner_text()

        calls_before_r = page.evaluate("() => window.__harness.toolCalls.length")
        page.keyboard.press("r")
        page.wait_for_function(
            "(n) => window.__harness.toolCalls.length >= n + 2",
            arg=calls_before_r,
        )
        app_frame.locator("#loading-dot").wait_for(state="hidden")
        checks["keyboard_navigation"] = True

        # Blur active button so screenshots show calm resting hierarchy with selected check row.
        app_frame.evaluate("() => { if (document.activeElement) document.activeElement.blur(); }")

        # 8. Layout bounds and optional screenshots at 360x760 (expanded to full unclipped height) and 960x720 in light and dark
        scenarios = [
            ("overview-compact-light.png", 360, 760, "light", LIGHT_HOST_VARS),
            ("overview-compact-dark.png", 360, 760, "dark", DARK_HOST_VARS),
            ("overview-desktop-light.png", 960, 720, "light", LIGHT_HOST_VARS),
            ("overview-desktop-dark.png", 960, 720, "dark", DARK_HOST_VARS),
        ]
        viewports: dict[str, dict[str, int]] = {}
        images: dict[str, str] = {}
        if capture_dir is not None:
            capture_dir.mkdir(parents=True, exist_ok=True)

        compact_unclipped_count = 0
        for filename, width, height, theme, host_vars in scenarios:
            page.set_viewport_size({"width": width, "height": height})
            page.evaluate(
                "([t, vars]) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/host-context-changed', params: { theme: t, styles: { variables: vars } } })",
                [theme, host_vars],
            )
            app_frame.evaluate(
                "() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))"
            )
            assert_layout_bounds(app_frame, width)
            capture_height = height
            if width == 360:
                checks["layout_bounds_compact_360x760"] = True
                full_height = max(
                    760,
                    int(app_frame.evaluate("() => Math.ceil(document.documentElement.scrollHeight)")),
                )
                if full_height != height:
                    page.set_viewport_size({"width": width, "height": full_height})
                    app_frame.evaluate(
                        "() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))"
                    )
                    after_height = int(
                        app_frame.evaluate("() => Math.ceil(document.documentElement.scrollHeight)")
                    )
                    if after_height > full_height:
                        full_height = after_height
                        page.set_viewport_size({"width": width, "height": full_height})
                        app_frame.evaluate(
                            "() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))"
                        )
                assert app_frame.evaluate(
                    "() => document.documentElement.scrollWidth <= document.documentElement.clientWidth"
                ), "Horizontal overflow after compact full-height resize"
                assert app_frame.evaluate(
                    "() => document.documentElement.scrollHeight <= document.documentElement.clientHeight"
                ), "Compact view still overflows vertically after resize"
                next_ready_box = app_frame.locator("#next-ready-title").bounding_box()
                assert next_ready_box is not None and (
                    next_ready_box["y"] + next_ready_box["height"] <= full_height + 1.0
                ), f"NEXT READY clipped at compact full height {full_height}: {next_ready_box}"
                assert_layout_bounds(app_frame, width)
                capture_height = full_height
                compact_unclipped_count += 1
            else:
                checks["layout_bounds_desktop_960x720"] = True
            viewports[filename] = {"width": width, "height": capture_height}
            if capture_dir is not None:
                out_path = capture_dir / filename
                page.screenshot(path=str(out_path), full_page=False)
                images[filename] = sha256_bytes(out_path.read_bytes())

        assert compact_unclipped_count == 2
        checks["compact_unclipped_full_stack"] = True

        def assert_frame_sandbox(frame) -> None:
            frame_violations = frame.evaluate("() => window.__sandboxViolations || []")
            assert not frame_violations, f"Runtime sandbox violations detected: {frame_violations}"
            frame_storage = frame.evaluate(
                """() => {
                  let ls = 0, ss = 0, ck = "";
                  try { ls = window.localStorage.length; } catch (_) {}
                  try { ss = window.sessionStorage.length; } catch (_) {}
                  try { ck = document.cookie; } catch (_) {}
                  return { ls, ss, ck };
                }"""
            )
            assert frame_storage == {"ls": 0, "ss": 0, "ck": ""}, frame_storage

        assert_frame_sandbox(app_frame)

        # 9. MagistrService direct-surface support and auto-fallback verification
        def open_variant(mock_mode: str, init_tool_name: str | None = None):
            v_page = context.new_page()
            v_page.route("**/*", handle_route)
            v_page.on("pageerror", lambda err: page_errors.append(str(err)))
            v_page.set_content(
                build_host_html(
                    view_html,
                    fixtures,
                    mock_mode=mock_mode,
                    init_tool_name=init_tool_name,
                )
            )
            v_page.wait_for_function(
                "() => window.__harness && window.__harness.initializedSent && window.__harness.initializedAck"
            )
            v_frame = next(f for f in v_page.frames if f != v_page.main_frame)
            return v_page, v_frame

        # 9a. Auto-hydration fallback when MagistrService returns -32602 for execute after magistr_context tool-result
        p_auto, f_auto = open_variant("direct_service")
        magistr_ctx_payload = {
            "project_id": "magistr-5a5bc6",
            "phase": "implementing",
            "cycle": "2026-12-05T22:55:47.805111200+00:00",
            "checks": fixtures["context"]["checks"],
        }
        p_auto.evaluate(
            "(payload) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { structuredContent: payload } })",
            magistr_ctx_payload,
        )
        p_auto.wait_for_function(
            "() => window.__harness.toolCalls.length >= 3 && window.__harness.inFlight === 0"
        )
        f_auto.wait_for_function(
            "() => document.getElementById('count-ready').textContent === '25' && document.getElementById('step-title').textContent.includes('Build self-contained overview.html')"
        )
        f_auto.locator("#loading-dot").wait_for(state="hidden")
        auto_call_names = p_auto.evaluate(
            "() => window.__harness.toolCalls.map((c) => c.params && c.params.name)"
        )
        assert auto_call_names[0] == "execute", auto_call_names
        assert set(auto_call_names[1:3]) == {"run_status", "plan_status"}, auto_call_names
        assert not f_auto.locator("#notice-banner").is_visible(), (
            f"Unexpected notice during fallback: {f_auto.locator('#notice-message').inner_text()}"
        )
        assert f_auto.locator("#project-name").inner_text() == "magistr-5a5bc6"
        assert f_auto.locator("#phase-pill").inner_text() == "Implementing"

        # Subsequent refresh uses direct trio immediately without probing context/execute
        f_auto.locator("#refresh-btn").click()
        p_auto.wait_for_function(
            "() => window.__harness.toolCalls.length >= 6 && window.__harness.inFlight === 0"
        )
        f_auto.locator("#loading-dot").wait_for(state="hidden")
        auto_refresh_names = p_auto.evaluate(
            "() => window.__harness.toolCalls.slice(3).map((c) => c.params && c.params.name)"
        )
        assert set(auto_refresh_names) == {"magistr_context", "run_status", "plan_status"}, auto_refresh_names
        assert p_auto.evaluate("() => window.__harness.maxInFlight") <= 4
        assert not f_auto.locator("#notice-banner").is_visible()
        assert_frame_sandbox(f_auto)
        p_auto.close()

        # 9b. Explicit toolInfo.tool.name = "magistr_context" calls direct trio immediately on Refresh
        p_direct, f_direct = open_variant("direct_service", init_tool_name="magistr_context")
        f_direct.locator("#refresh-btn").click()
        p_direct.wait_for_function(
            "() => window.__harness.toolCalls.length >= 3 && window.__harness.inFlight === 0"
        )
        f_direct.wait_for_function(
            "() => document.getElementById('count-ready').textContent === '25' && document.getElementById('step-title').textContent.includes('Build self-contained overview.html')"
        )
        f_direct.locator("#loading-dot").wait_for(state="hidden")
        direct_names = p_direct.evaluate(
            "() => window.__harness.toolCalls.map((c) => c.params && c.params.name)"
        )
        assert set(direct_names) == {"magistr_context", "run_status", "plan_status"}, direct_names
        assert len(direct_names) == 3, direct_names
        assert not f_direct.locator("#notice-banner").is_visible()
        assert f_direct.locator("#project-name").inner_text() == "magistr-5a5bc6"
        assert_frame_sandbox(f_direct)
        p_direct.close()

        # 9c. Refresh auto-fallback when context/execute return isError Unknown tool
        p_probe, f_probe = open_variant("direct_is_error")
        f_probe.locator("#refresh-btn").click()
        p_probe.wait_for_function(
            "() => window.__harness.toolCalls.length >= 5 && window.__harness.inFlight === 0"
        )
        f_probe.wait_for_function(
            "() => document.getElementById('count-ready').textContent === '25' && document.getElementById('step-title').textContent.includes('Build self-contained overview.html')"
        )
        f_probe.locator("#loading-dot").wait_for(state="hidden")
        probe_names = p_probe.evaluate(
            "() => window.__harness.toolCalls.map((c) => c.params && c.params.name)"
        )
        assert set(probe_names[:2]) == {"context", "execute"}, probe_names
        assert set(probe_names[2:5]) == {"magistr_context", "run_status", "plan_status"}, probe_names
        assert not f_probe.locator("#notice-banner").is_visible()
        assert f_probe.locator("#project-name").inner_text() == "magistr-5a5bc6"
        assert_frame_sandbox(f_probe)
        p_probe.close()

        # 9d. ui/notifications/tool-input with name='magistr_context' switches to direct before hydration
        p_ti, f_ti = open_variant("direct_service")
        p_ti.evaluate(
            "() => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-input', params: { name: 'magistr_context', arguments: {} } })"
        )
        p_ti.evaluate(
            "(payload) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { structuredContent: payload } })",
            fixtures["context"],
        )
        p_ti.wait_for_function(
            "() => window.__harness.toolCalls.length >= 2 && window.__harness.inFlight === 0"
        )
        f_ti.wait_for_function(
            "() => document.getElementById('count-ready').textContent === '25' && document.getElementById('step-title').textContent.includes('Build self-contained overview.html')"
        )
        f_ti.locator("#loading-dot").wait_for(state="hidden")
        ti_names = p_ti.evaluate(
            "() => window.__harness.toolCalls.map((c) => c.params && c.params.name)"
        )
        assert set(ti_names) == {"run_status", "plan_status"}, ti_names
        assert len(ti_names) == 2, ti_names
        assert not f_ti.locator("#notice-banner").is_visible()
        assert_frame_sandbox(f_ti)
        p_ti.close()

        checks["direct_surface_fallback"] = True
        assert not network_requests, f"External network requests detected: {network_requests}"
        assert not page_errors, f"Uncaught page errors detected: {page_errors}"
        checks["zero_network_and_storage"] = True

        browser.close()

    receipt = {
        "schema": 1,
        "renderer": renderer,
        "renderer_version": renderer_version,
        "timestamp": datetime.now(timezone.utc).isoformat(),
        "html_sha256": sha256_bytes(view_bytes),
        "html_bytes": len(view_bytes),
        "viewports": viewports,
        "images": images,
        "checks": checks,
        "passed": all(checks.values()),
    }
    if capture_dir is not None:
        (capture_dir / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    return receipt


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--capture-dir",
        type=Path,
        default=None,
        help="Optional output directory for light/dark viewport screenshots and receipt.json",
    )
    args = parser.parse_args()
    receipt = run_checks(args.capture_dir)
    print(
        f"PASS: MCP App overview view verified ({receipt['renderer']} {receipt['renderer_version']}, "
        f"{receipt['html_bytes']} bytes, {len(receipt['checks'])} checks)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
