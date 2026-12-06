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
import struct
import sys

from playwright.sync_api import sync_playwright

ROOT = Path(str(Path(__file__).resolve().parents[1]).removeprefix("\\\\?\\")).resolve()
VIEWS_DIR = ROOT / "crates/magistr-workflow/src/mcp/views"
OVERVIEW_HTML_PATH = VIEWS_DIR / "overview.html"
CHECK_CARD_HTML_PATH = VIEWS_DIR / "check-card.html"
STEP_RECEIPT_HTML_PATH = VIEWS_DIR / "step-receipt.html"
MAX_HTML_BYTES = 10 * 1024 * 1024
MAX_INLINE_HEIGHT = 800

FORBIDDEN_PATTERNS = [
    ("external_http", re.compile(r"https?://", re.IGNORECASE)),
    ("external_ws", re.compile(r"wss?://", re.IGNORECASE)),
    ("external_protocol_relative", re.compile(r"(?:^|[\s\"'=(])//", re.MULTILINE)),
    ("fetch_call", re.compile(r"\bfetch\s*\(")),
    ("xmlhttprequest", re.compile(r"\bXMLHttpRequest\b")),
    ("websocket", re.compile(r"\bWebSocket\b")),
    ("event_source", re.compile(r"\bEventSource\b")),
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
    sizeChanged: [],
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

    if (msg.method === "ui/notifications/size-changed") {{
      window.__harness.sizeChanged.push(msg);
      return;
    }}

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


def verify_static_sandbox(
    view_html: str,
    view_bytes: bytes,
    label: str = "overview.html",
    forbid_tools_call: bool = False,
) -> None:
    assert 0 < len(view_bytes) <= MAX_HTML_BYTES, f"{label} byte length out of range: {len(view_bytes)}"
    assert "<!doctype html>" in view_html, f"{label} must include <!doctype html>"
    for label_pat, pattern in FORBIDDEN_PATTERNS:
        match = pattern.search(view_html)
        assert match is None, f"Forbidden sandbox pattern {label_pat!r} matched {match.group(0)!r} in {label}"
    if forbid_tools_call:
        assert "tools/call" not in view_html, f"Immutable inline view {label} must not reference tools/call"


def png_dimensions(png_bytes: bytes) -> tuple[int, int]:
    assert png_bytes[:8] == b"\x89PNG\r\n\x1a\n", "Invalid PNG signature"
    w, h = struct.unpack(">II", png_bytes[16:24])
    return int(w), int(h)


def assert_inline_card_bounds(frame, viewport_width: int, label: str) -> dict[str, int]:
    metrics = frame.evaluate(
        """(vw) => {
          const doc = document.documentElement;
          const visible = (el) => {
            if (!el || el.closest("[hidden]")) return false;
            const st = getComputedStyle(el);
            return st.display !== "none" && st.visibility !== "hidden";
          };
          const boxOf = (el) => {
            const r = el.getBoundingClientRect();
            return {
              text: (el.textContent || "").trim().slice(0, 48),
              x: r.x,
              y: r.y,
              width: r.width,
              height: r.height
            };
          };
          const allLeafs = Array.from(document.querySelectorAll(
            "h1, .pill, .snapshot-badge, .reused-source, .metric-item, .banner, .cmd-block, .output-pre, .mini-row, .artifact-chip, .omitted-banner"
          )).filter(visible).map(boxOf);
          const groups = [
            ".badges", ".metrics-row", ".totals-row", ".row-list", ".artifacts-list", ".results-summary"
          ].flatMap((sel) =>
            Array.from(document.querySelectorAll(sel))
              .filter(visible)
              .map((g) => Array.from(g.children).filter(visible).map(boxOf))
          );
          const shell = document.querySelector(".app-shell");
          const contentHeight = shell ? Math.ceil(shell.getBoundingClientRect().height) : Math.ceil(doc.scrollHeight);
          return {
            scrollWidth: Math.ceil(doc.scrollWidth),
            clientWidth: Math.ceil(doc.clientWidth),
            scrollHeight: Math.ceil(doc.scrollHeight),
            clientHeight: Math.ceil(doc.clientHeight),
            contentHeight,
            allLeafs,
            groups
          };
        }""",
        viewport_width,
    )
    assert metrics["scrollWidth"] <= metrics["clientWidth"], (
        f"{label}: horizontal overflow at {viewport_width}px: "
        f"scrollWidth={metrics['scrollWidth']} > clientWidth={metrics['clientWidth']}"
    )
    assert 0 < metrics["contentHeight"] <= MAX_INLINE_HEIGHT, (
        f"{label}: content height {metrics['contentHeight']}px exceeds {MAX_INLINE_HEIGHT}px cap at {viewport_width}px"
    )
    assert 0 < metrics["scrollHeight"] <= MAX_INLINE_HEIGHT, (
        f"{label}: rendered height {metrics['scrollHeight']}px exceeds {MAX_INLINE_HEIGHT}px cap at {viewport_width}px"
    )
    assert metrics["allLeafs"], f"{label}: expected visible content elements"
    for item in metrics["allLeafs"]:
        assert item["width"] > 0 and item["height"] > 0, f"{label}: zero-sized element: {item}"
        assert item["x"] >= -0.5, f"{label}: element starts off left edge: {item}"
        assert item["x"] + item["width"] <= viewport_width + 0.5, (
            f"{label}: element overflows right edge ({viewport_width}px): {item}"
        )
        assert item["y"] >= 0, f"{label}: element clipped above top edge: {item}"
    for group in metrics["groups"]:
        for i, a in enumerate(group):
            for b in group[i + 1 :]:
                overlap_x = min(a["x"] + a["width"], b["x"] + b["width"]) - max(a["x"], b["x"])
                overlap_y = min(a["y"] + a["height"], b["y"] + b["height"]) - max(a["y"], b["y"])
                assert not (overlap_x > 1.0 and overlap_y > 1.0), (
                    f"{label}: overlapping elements at {viewport_width}px: {a} vs {b}"
                )
    return {
        "scrollWidth": metrics["scrollWidth"],
        "clientWidth": metrics["clientWidth"],
        "scrollHeight": metrics["scrollHeight"],
        "clientHeight": metrics["clientHeight"],
        "contentHeight": metrics["contentHeight"],
    }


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


def run_overview_checks(capture_dir: Path | None, write_receipt: bool = True) -> dict:
    view_bytes = OVERVIEW_HTML_PATH.read_bytes()
    view_html = view_bytes.decode("utf-8")
    verify_static_sandbox(view_html, view_bytes, label="overview.html")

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
        "suite": "overview",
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
    if capture_dir is not None and write_receipt:
        (capture_dir / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    return receipt


def build_inline_fixtures() -> dict:
    fail_command = (
        "cargo clippy -p magistr-workflow -p magistr-cli --all-targets "
        "--message-format=short -- -D warnings"
    )
    long_fail_lines = [
        f"$ {fail_command}",
        "[exit 101; queue 14ms; execution 2890ms]",
        "   Compiling magistr-workflow-contracts v0.1.0 (D:\\Code\\agents\\magistr\\crates\\magistr-workflow-contracts)",
        "   Compiling magistr-workflow v0.1.0 (D:\\Code\\agents\\magistr\\crates\\magistr-workflow)",
    ]
    for idx in range(1, 58):
        long_fail_lines.append(
            f"note[step-{idx:02d}]: checking workflow module crates/magistr-workflow/src/mcp/module_{idx:02d}.rs "
            f"for unused imports, dead_code, and missing capability guards under --all-targets"
        )
    long_fail_lines.extend(
        [
            "error: unused variable: `capabilities`",
            "  --> crates/magistr-workflow/src/mcp/app_views.rs:42:9",
            "   |",
            "42 |         capabilities: Option<&ClientCapabilities>",
            "   |         ^^^^^^^^^^^^ help: if this is intentional, prefix it with an underscore: `_capabilities`",
            "error: could not compile `magistr-workflow` (lib) due to 1 previous error",
        ]
    )
    long_fail_details = "\n".join(long_fail_lines)
    assert len(long_fail_lines) >= 60 and len(long_fail_details) >= 4500

    check_pass = {
        "settlement": "applied",
        "check": {
            "value": {
                "check_result_id": "cr-pass-01",
                "type": "test",
                "name": "magistr-workflow tests",
                "passed": True,
                "details": (
                    "$ cargo nextest run -p magistr-workflow\n"
                    "[exit 0; queue 11ms; execution 1420ms]\n"
                    "    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.72s\n"
                    "    Starting 48 tests across 2 binaries (run ID: 92b14a)\n"
                    "        PASS [   0.041s] magistr-workflow::mcp::app_views::tests::supports_mcp_apps\n"
                    "        PASS [   0.088s] magistr-workflow::mcp::app_views::tests::decorate_tools_preserves_meta\n"
                    "     Summary [   1.420s] 48 tests run: 48 passed, 0 skipped."
                ),
                "required": True,
                "verified": True,
                "command": "cargo nextest run -p magistr-workflow",
                "exit_code": 0,
                "results": {
                    "total": 48,
                    "passed": 48,
                    "failed": 0,
                    "skipped": 0,
                    "duration_ms": 1420,
                    "failures": [],
                },
                "timestamp": "2026-12-05T23:55:12Z",
            },
            "source": {"workspace_root": "D:\\Code\\agents\\magistr", "revision": "rev-100"},
        },
        "check_result": {
            "id": "cr-pass-01",
            "step_id": "agy-inline-cards",
            "attempt": 1,
            "execution": {"kind": "exited", "code": 0},
            "freshness": {"freshness": "unchanged"},
            "source_revision": "rev-100",
            "duration_ms": 1420,
        },
    }

    check_reused = {
        "settlement": "applied",
        "check": {
            "value": {
                "check_result_id": "cr-reused-02",
                "type": "lint",
                "name": "workspace-source",
                "passed": True,
                "details": "Reused verified evidence from unchanged inputs (cr-prev-01).",
                "required": True,
                "verified": True,
                "command": "./scripts/workspace-source-check.sh",
                "timestamp": "2026-12-05T23:55:30Z",
            }
        },
        "check_result": {
            "id": "cr-reused-02",
            "step_id": "agy-inline-cards",
            "attempt": 1,
            "execution": {"kind": "reused", "check_result_id": "cr-prev-01"},
            "freshness": {"freshness": "unchanged"},
            "source_revision": "rev-100",
            "duration_ms": 85,
        },
    }

    check_fail = {
        "settlement": "applied",
        "check": {
            "value": {
                "check_result_id": "cr-fail-03",
                "type": "lint",
                "name": "magistr-workflow clippy",
                "passed": False,
                "details": long_fail_details,
                "required": True,
                "verified": True,
                "command": fail_command,
                "exit_code": 101,
                "results": {
                    "total": 12,
                    "passed": 6,
                    "failed": 6,
                    "skipped": 0,
                    "duration_ms": 2890,
                    "failures": [
                        {
                            "name": "magistr_workflow::mcp::app_views::tests::capability_gate_preserves_plain_client_surface",
                            "message": "assertion failed: plain client received unexpected UI metadata on finish_step response",
                        },
                        {
                            "name": "magistr_workflow::mcp::app_views::tests::check_card_uri_registration_and_mime_type",
                            "message": "missing resource registration for ui://magistr/check-card.html in capabilities list",
                        },
                        {
                            "name": "magistr_workflow::mcp::app_views::tests::step_receipt_uri_registration_and_mime_type",
                            "message": "missing resource registration for ui://magistr/step-receipt.html in capabilities list",
                        },
                        {
                            "name": "magistr_workflow::run::mcp::handlers::tests::check_step_metadata_attaches_result_summary",
                            "message": "expected ui metadata on check_step tool definition",
                        },
                        {
                            "name": "magistr_workflow::run::mcp::handlers::tests::finish_step_receipt_records_execution_kind",
                            "message": "missing magistr/stepReceipt execution and duration_ms fields",
                        },
                        {
                            "name": "magistr_cli::unified_mcp::service::tests::ui_resources_and_capability_forwarding",
                            "message": "expected 3 registered views and forwarded io.modelcontextprotocol/ui capability",
                        },
                    ],
                },
                "timestamp": "2026-12-05T23:55:48Z",
            }
        },
        "check_result": {
            "id": "cr-fail-03",
            "step_id": "agy-inline-cards",
            "attempt": 2,
            "execution": {"kind": "exited", "code": 101},
            "freshness": {"freshness": "unchanged"},
            "source_revision": "rev-100",
            "duration_ms": 2890,
        },
    }

    wrapped_9_lines = "\n".join(
        f"fail[{idx}]: crates/magistr-workflow/src/run/application/completion_check_{idx}.rs:142: "
        + ("assertion failed comparing expected snapshot receipt payload " if idx < 9 else "error: could not compile `magistr-workflow`")
        for idx in range(1, 10)
    )
    # Trim each line so the 9-line payload sits right near the 900-char ceiling and wraps heavily at 360px.
    wrapped_9_lines = "\n".join(line[:98] for line in wrapped_9_lines.splitlines())
    check_fail_worst = {
        "settlement": "applied",
        "check": {
            "value": {
                **check_fail["check"]["value"],
                "details": wrapped_9_lines,
                "results": {
                    "total": 10,
                    "passed": 5,
                    "failed": 5,
                    "skipped": 0,
                    "duration_ms": 3140,
                    "failures": check_fail["check"]["value"]["results"]["failures"][:5],
                },
            }
        },
        "check_result": check_fail["check_result"],
    }

    check_stale = {
        "settlement": "stale",
        "check_result": {
            "id": "cr-stale-04",
            "step_id": "agy-inline-cards",
            "attempt": 3,
            "execution": {"kind": "exited", "code": 0},
            "freshness": {
                "freshness": "changed",
                "paths": ["crates/magistr-workflow/src/mcp/app_views.rs"],
            },
            "source_revision": "rev-101",
            "duration_ms": 1120,
        },
    }

    def trunc_head(text: str, limit: int) -> tuple[str, int]:
        if len(text) <= limit:
            return text, 0
        kept = limit - 1
        return text[:kept] + "…", len(text) - kept

    def trunc_tail(text: str, limit: int) -> tuple[str, int]:
        if len(text) <= limit:
            return text, 0
        kept = limit - 1
        return "…" + text[-kept:], len(text) - kept

    fail_chk_details, fail_chk_omitted = trunc_tail(
        "python scripts/check-doc-links.py --strict --all-crates\n"
        "Checking docs/architecture/overview.md, docs/development.md, and docs/reference/codex.md for broken links... "
        "warning: unresolved draft anchor docs/reference/antigravity.md#inline-cards-draft-preview in step receipt reference; "
        "1 non-blocking draft reference skipped while strict check exited 1.",
        240,
    )
    reused_chk_details, reused_chk_omitted = trunc_head(
        "Reused verified check_result cr-prev-01. Its command ./scripts/workspace-source-check.sh, selected inputs, "
        "configuration, toolchain, and environment digests still match the current workspace snapshot without drift across crates/magistr-workflow and crates/magistr-cli.",
        240,
    )
    pass_test_details, pass_test_omitted = trunc_head(
        "$ cargo nextest run -p magistr-workflow\n"
        "[exit 0; queue 11ms; execution 1420ms]\n"
        "Finished `test` profile [unoptimized + debuginfo] target(s) in 0.72s — "
        "Starting 48 tests across 2 binaries: 48 passed, 0 failed, 0 skipped; all app_views and run_use_cases checks succeeded.",
        240,
    )
    pass_fmt_details, pass_fmt_omitted = trunc_head(
        "$ cargo fmt --check --all\n"
        "Checked crates/magistr-workflow, crates/magistr-cli, crates/magistr-core, crates/magistr-engine, "
        "and crates/magistr-workflow-contracts: formatting verified clean with zero diff hunks across all workspace Rust source files.",
        240,
    )
    pass_clippy_details, pass_clippy_omitted = trunc_head(
        "$ cargo clippy -p magistr-workflow -p magistr-cli --all-targets -- -D warnings\n"
        "Checking magistr-workflow, magistr-cli, and integration tests with warnings denied: zero warnings across library, binary, and test targets.",
        240,
    )
    pass_pw_details, pass_pw_omitted = trunc_head(
        "$ python scripts/mcp-app-views-check.py --suite inline-cards\n"
        "Verified check-card.html and step-receipt.html sandbox isolation, theme switching, and inline viewport bounds across 360px and 680px.",
        240,
    )

    prog_1_desc, prog_1_desc_omit = trunc_head(
        "Created check-card.html with immutable snapshot rendering, capability-gated metadata, output tail/head truncation, "
        "exact omitted line and character counters, and compact failure lists constrained cleanly within the 800px inline conversation frame across desktop and narrow viewports.",
        280,
    )
    prog_1_res, prog_1_res_omit = trunc_head(
        "Self-contained check-card.html ready with zero network/storage usage, zero tools/call invocations, "
        "exact output shortening banner counters, and unclipped output lines inside the 800px inline card height budget.",
        240,
    )
    prog_2_desc, prog_2_desc_omit = trunc_head(
        "Updated step-receipt.html with compact 4-check and 3-progress display caps, failing-first ordering, "
        "reused evidence badges, single-line artifact chips, and 2-line progress description clamping across 360px and 680px viewports.",
        280,
    )
    prog_2_res, prog_2_res_omit = trunc_head(
        "Fits 800px cap across both 360px and 680px viewports even with dense 240-character check details, "
        "280-character progress descriptions, 240-character results, 3 artifacts, and omission banners.",
        240,
    )
    prog_3_desc, prog_3_desc_omit = trunc_head(
        "Wired RunUseCases::step_check_results and AppViews::build_step_receipt_snapshot in RunService::finish_step "
        "to populate execution, reused, and duration_ms directly from canonical CheckResult records.",
        280,
    )
    prog_3_res, prog_3_res_omit = trunc_head(
        "All integration and Playwright harness assertions verified across plain and MCP Apps clients without regressions.",
        240,
    )

    step_receipt_dense = {
        "structuredContent": {
            "value": {
                "id": "agy-inline-cards",
                "title": "Inline check cards and finished-step receipts in Antigravity",
                "type": "implement",
                "status": "done",
                "started_at": "2026-12-05T23:38:00Z",
                "completed_at": "2026-12-05T23:56:15Z",
                "progress_count": 6,
                "checks_count": 7,
                "artifacts_count": 3,
            },
            "source": {"workspace_root": "D:\\Code\\agents\\magistr", "revision": "rev-102"},
        },
        "_meta": {
            "magistr/stepReceipt": {
                "schema": 1,
                "captured_at": "2026-12-05T23:56:15Z",
                "step": {
                    "id": "agy-inline-cards",
                    "title": "Inline check cards and finished-step receipts in Antigravity",
                    "type": "implement",
                    "status": "done",
                    "started_at": "2026-12-05T23:38:00Z",
                    "completed_at": "2026-12-05T23:56:15Z",
                },
                "totals": {
                    "checks": 7,
                    "passed": 6,
                    "failed": 1,
                    "required_failed": 0,
                    "progress": 6,
                    "artifacts": 3,
                },
                "checks": [
                    {
                        "name": "optional doc links",
                        "type": "review",
                        "passed": False,
                        "required": False,
                        "verified": True,
                        "command": "python scripts/check-doc-links.py --strict --all-crates",
                        "exit_code": 1,
                        "timestamp": "2026-12-05T23:55:42Z",
                        "check_result_id": "cr-fail-01",
                        "execution": {"kind": "exited", "code": 1},
                        "reused": False,
                        "duration_ms": 420,
                        "details": fail_chk_details,
                        "details_omitted_chars": fail_chk_omitted,
                        "results": None,
                    },
                    {
                        "name": "workspace-source",
                        "type": "lint",
                        "passed": True,
                        "required": True,
                        "verified": True,
                        "command": "./scripts/workspace-source-check.sh",
                        "exit_code": None,
                        "timestamp": "2026-12-05T23:55:30Z",
                        "check_result_id": "cr-reused-02",
                        "execution": {"kind": "reused", "check_result_id": "cr-prev-01"},
                        "reused": True,
                        "duration_ms": 85,
                        "details": reused_chk_details,
                        "details_omitted_chars": reused_chk_omitted,
                        "results": None,
                    },
                    {
                        "name": "magistr-workflow tests",
                        "type": "test",
                        "passed": True,
                        "required": True,
                        "verified": True,
                        "command": "cargo nextest run -p magistr-workflow",
                        "exit_code": 0,
                        "timestamp": "2026-12-05T23:55:12Z",
                        "check_result_id": "cr-pass-03",
                        "execution": {"kind": "exited", "code": 0},
                        "reused": False,
                        "duration_ms": 1420,
                        "details": pass_test_details,
                        "details_omitted_chars": pass_test_omitted,
                        "results": None,
                    },
                    {
                        "name": "cargo fmt check",
                        "type": "lint",
                        "passed": True,
                        "required": True,
                        "verified": True,
                        "command": "cargo fmt --check --all",
                        "exit_code": 0,
                        "timestamp": "2026-12-05T23:55:20Z",
                        "check_result_id": "cr-pass-04",
                        "execution": {"kind": "exited", "code": 0},
                        "reused": False,
                        "duration_ms": 310,
                        "details": pass_fmt_details,
                        "details_omitted_chars": pass_fmt_omitted,
                        "results": None,
                    },
                    {
                        "name": "magistr-workflow clippy",
                        "type": "lint",
                        "passed": True,
                        "required": True,
                        "verified": True,
                        "command": fail_command,
                        "exit_code": 0,
                        "timestamp": "2026-12-05T23:55:36Z",
                        "check_result_id": "cr-pass-05",
                        "execution": {"kind": "exited", "code": 0},
                        "reused": False,
                        "duration_ms": 2110,
                        "details": pass_clippy_details,
                        "details_omitted_chars": pass_clippy_omitted,
                        "results": None,
                    },
                    {
                        "name": "playwright inline views",
                        "type": "test",
                        "passed": True,
                        "required": True,
                        "verified": True,
                        "command": "python scripts/mcp-app-views-check.py --suite inline-cards",
                        "exit_code": 0,
                        "timestamp": "2026-12-05T23:55:55Z",
                        "check_result_id": "cr-pass-06",
                        "execution": {"kind": "exited", "code": 0},
                        "reused": False,
                        "duration_ms": 1850,
                        "details": pass_pw_details,
                        "details_omitted_chars": pass_pw_omitted,
                        "results": None,
                    },
                ],
                "omitted_checks": 1,
                "progress": [
                    {
                        "id": 1,
                        "type": "code",
                        "description": prog_1_desc,
                        "description_omitted_chars": prog_1_desc_omit,
                        "result": prog_1_res,
                        "result_omitted_chars": prog_1_res_omit,
                        "files_touched": ["crates/magistr-workflow/src/mcp/views/check-card.html"],
                        "omitted_files": 0,
                        "timestamp": "2026-12-05T23:42:00Z",
                        "note": None,
                    },
                    {
                        "id": 2,
                        "type": "code",
                        "description": prog_2_desc,
                        "description_omitted_chars": prog_2_desc_omit,
                        "result": prog_2_res,
                        "result_omitted_chars": prog_2_res_omit,
                        "files_touched": ["crates/magistr-workflow/src/mcp/views/step-receipt.html"],
                        "omitted_files": 0,
                        "timestamp": "2026-12-05T23:46:00Z",
                        "note": None,
                    },
                    {
                        "id": 3,
                        "type": "test",
                        "description": prog_3_desc,
                        "description_omitted_chars": prog_3_desc_omit,
                        "result": prog_3_res,
                        "result_omitted_chars": prog_3_res_omit,
                        "files_touched": [
                            "crates/magistr-workflow/src/mcp/app_views.rs",
                            "scripts/mcp-app-views-check.py",
                        ],
                        "omitted_files": 0,
                        "timestamp": "2026-12-05T23:50:00Z",
                        "note": None,
                    },
                    {
                        "id": 4,
                        "type": "review",
                        "description": "Verified light and dark host tokens, keyboard focus, and zero sandbox escapes.",
                        "description_omitted_chars": 0,
                        "result": "Zero overflows or clipping",
                        "result_omitted_chars": 0,
                        "files_touched": [
                            "crates/magistr-workflow/src/mcp/views/check-card.html",
                            "crates/magistr-workflow/src/mcp/views/step-receipt.html",
                        ],
                        "omitted_files": 0,
                        "timestamp": "2026-12-05T23:53:00Z",
                        "note": None,
                    },
                    {
                        "id": 5,
                        "type": "code",
                        "description": "Added fallback handling when receipt metadata is omitted.",
                        "description_omitted_chars": 0,
                        "result": "Fallback verified",
                        "result_omitted_chars": 0,
                        "files_touched": ["crates/magistr-workflow/src/mcp/views/step-receipt.html"],
                        "omitted_files": 0,
                        "timestamp": "2026-12-05T23:55:00Z",
                        "note": None,
                    },
                ],
                "omitted_progress": 1,
                "artifacts": [
                    {
                        "type": "file",
                        "ref": "crates/magistr-workflow/src/mcp/views/check-card.html",
                        "description": "Inline check result MCP App view",
                        "description_omitted_chars": 0,
                    },
                    {
                        "type": "file",
                        "ref": "crates/magistr-workflow/src/mcp/views/step-receipt.html",
                        "description": "Inline step completion receipt MCP App view",
                        "description_omitted_chars": 0,
                    },
                    {
                        "type": "file",
                        "ref": "crates/magistr-workflow/src/mcp/app_views.rs",
                        "description": "MCP Apps capability gating and step receipt snapshot builder",
                        "description_omitted_chars": 0,
                    },
                ],
                "omitted_artifacts": 0,
            }
        },
    }

    step_receipt_fallback = {
        "structuredContent": {
            "value": {
                "id": "agy-inline-fallback",
                "title": "Verify plain StepOutput fallback rendering",
                "type": "test",
                "status": "done",
                "started_at": "2026-12-05T23:50:00Z",
                "completed_at": "2026-12-05T23:52:00Z",
                "progress_count": 2,
                "checks_count": 3,
                "artifacts_count": 1,
            }
        }
    }

    return {
        "check_pass": check_pass,
        "check_reused": check_reused,
        "check_fail": check_fail,
        "check_fail_worst": check_fail_worst,
        "check_stale": check_stale,
        "step_receipt_dense": step_receipt_dense,
        "step_receipt_fallback": step_receipt_fallback,
        "fail_command": fail_command,
        "long_fail_details": long_fail_details,
    }


def open_inline_view_page(context, view_html: str, handle_route, page_errors: list[str]):
    host_html = build_host_html(view_html, {})
    page = context.new_page()
    page.set_viewport_size({"width": 680, "height": MAX_INLINE_HEIGHT})
    page.route("**/*", handle_route)
    page.on("pageerror", lambda err: page_errors.append(str(err)))
    page.set_content(host_html)
    page.wait_for_function(
        "() => window.__harness && window.__harness.initializedSent && window.__harness.initializedAck"
    )
    init_msg = page.evaluate("() => window.__harness.messages.find((m) => m.method === 'ui/initialize')")
    assert init_msg is not None and init_msg["id"] == 1
    assert init_msg["params"]["protocolVersion"] == "2026-01-26"
    page.evaluate("() => window.__sendToView({ jsonrpc: '2.0', id: 9001, method: 'ping', params: {} })")
    page.wait_for_function("() => window.__harness.pingReplies.some((r) => r.id === 9001)")
    ping_reply = page.evaluate("() => window.__harness.pingReplies.find((r) => r.id === 9001)")
    assert ping_reply == {"jsonrpc": "2.0", "id": 9001, "result": {}}
    frame = next(f for f in page.frames if f != page.main_frame)
    return page, frame


def assert_inline_sandbox_clean(page, frame) -> None:
    tool_calls = page.evaluate("() => window.__harness.toolCalls.length")
    assert tool_calls == 0, f"Immutable inline view must make 0 tools/call requests, got {tool_calls}"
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


def assert_size_changed_valid(page) -> None:
    page.wait_for_function("() => window.__harness.sizeChanged.length >= 1")
    events = page.evaluate("() => window.__harness.sizeChanged")
    assert events, "Expected at least one ui/notifications/size-changed message"
    for evt in events:
        p = evt.get("params") or {}
        assert isinstance(p.get("width"), (int, float)) and p["width"] > 0, evt
        assert isinstance(p.get("height"), (int, float)) and 0 < p["height"] <= MAX_INLINE_HEIGHT, evt


def set_theme_and_settle(page, frame, theme: str) -> None:
    vars_map = DARK_HOST_VARS if theme == "dark" else LIGHT_HOST_VARS
    page.evaluate(
        "([t, vars]) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/host-context-changed', params: { theme: t, styles: { variables: vars } } })",
        [theme, vars_map],
    )
    frame.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")


def capture_inline_themes(
    page,
    frame,
    label: str,
    light_name: str,
    dark_name: str,
    capture_dir: Path | None,
    viewports: dict[str, dict[str, int]],
    images: dict[str, str],
) -> None:
    for filename, theme in ((light_name, "light"), (dark_name, "dark")):
        page.set_viewport_size({"width": 680, "height": MAX_INLINE_HEIGHT})
        set_theme_and_settle(page, frame, theme)
        m680 = assert_inline_card_bounds(frame, 680, f"{label} ({theme} 680px)")
        cap_h = max(360, min(MAX_INLINE_HEIGHT, m680["contentHeight"]))
        page.set_viewport_size({"width": 680, "height": cap_h})
        frame.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")
        assert_inline_card_bounds(frame, 680, f"{label} ({theme} capture {cap_h}px)")
        if capture_dir is not None:
            out_path = capture_dir / filename
            page.screenshot(path=str(out_path), full_page=False)
            png_bytes = out_path.read_bytes()
            png_w, png_h = png_dimensions(png_bytes)
            assert png_w == 680 and png_h <= MAX_INLINE_HEIGHT, (png_w, png_h)
            viewports[filename] = {"width": png_w, "height": png_h}
            images[filename] = sha256_bytes(png_bytes)
        else:
            viewports[filename] = {"width": 680, "height": cap_h}

    page.set_viewport_size({"width": 360, "height": MAX_INLINE_HEIGHT})
    set_theme_and_settle(page, frame, "light")
    assert_inline_card_bounds(frame, 360, f"{label} (narrow 360px)")
    page.set_viewport_size({"width": 680, "height": MAX_INLINE_HEIGHT})
    frame.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")


def run_inline_cards_checks(capture_dir: Path | None, write_receipt: bool = True) -> dict:
    check_bytes = CHECK_CARD_HTML_PATH.read_bytes()
    check_html = check_bytes.decode("utf-8")
    receipt_bytes = STEP_RECEIPT_HTML_PATH.read_bytes()
    receipt_html = receipt_bytes.decode("utf-8")

    verify_static_sandbox(check_html, check_bytes, label="check-card.html", forbid_tools_call=True)
    verify_static_sandbox(receipt_html, receipt_bytes, label="step-receipt.html", forbid_tools_call=True)

    fixtures = build_inline_fixtures()
    network_requests: list[str] = []
    page_errors: list[str] = []
    checks: dict[str, bool] = {
        "static_sandbox": True,
        "zero_network_and_storage": False,
        "zero_tools_call": False,
        "check_card_handshake_and_size": False,
        "check_card_pass_and_reused": False,
        "check_card_fail_truncation_and_bounds": False,
        "check_card_snapshot_invariance": False,
        "check_card_stale_and_error_states": False,
        "step_receipt_handshake_and_size": False,
        "step_receipt_dense_and_omissions": False,
        "step_receipt_fallback_and_error": False,
        "theme_switching": False,
    }
    viewports: dict[str, dict[str, int]] = {}
    images: dict[str, str] = {}
    if capture_dir is not None:
        capture_dir.mkdir(parents=True, exist_ok=True)

    with sync_playwright() as p:
        browser, renderer = launch_browser(p)
        renderer_version = browser.version
        context = browser.new_context(viewport={"width": 680, "height": MAX_INLINE_HEIGHT})
        context.add_init_script(RUNTIME_SANDBOX_SPY)

        def handle_route(route):
            url = route.request.url
            if re.match(r"^(https?|wss?)://", url, re.IGNORECASE):
                network_requests.append(url)
                route.abort()
                return
            route.continue_()

        # ── 1. check-card.html ──
        p_check, f_check = open_inline_view_page(context, check_html, handle_route, page_errors)
        assert_size_changed_valid(p_check)
        checks["check_card_handshake_and_size"] = True

        # tool-input busy state
        p_check.evaluate(
            "() => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-input', params: { arguments: {} } })"
        )
        assert f_check.locator("#loading-dot").is_visible()
        assert "Running check..." in f_check.locator("#check-card").inner_text()

        # Passing verified check + duplicate header stripping
        p_check.evaluate(
            "(payload) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { structuredContent: payload } })",
            fixtures["check_pass"],
        )
        f_check.locator("#loading-dot").wait_for(state="hidden")
        pass_text = f_check.locator("#check-card").inner_text()
        for expected in (
            "magistr-workflow tests",
            "Test",
            "Pass",
            "Exit 0",
            "1.4s",
            "Verified run",
            "Required",
            "agy-inline-cards",
            "Snapshot · Recorded 2026-12-05 23:55:12 UTC",
            "$ cargo nextest run -p magistr-workflow",
            "48 total",
            "48 passed",
        ):
            assert expected in pass_text, f"Missing {expected!r} in passing check card: {pass_text}"
        out_body_pass = f_check.locator("#output-body").inner_text()
        assert "[exit 0; queue 11ms" not in out_body_pass, f"Duplicate exit metadata not stripped: {out_body_pass}"
        assert not out_body_pass.lstrip().startswith("$ cargo nextest"), f"Duplicate cmd not stripped: {out_body_pass}"
        assert "Summary [" in out_body_pass
        assert not f_check.locator("#reused-pill").is_visible()
        assert not f_check.locator("#stale-pill").is_visible()
        assert_size_changed_valid(p_check)

        capture_inline_themes(
            p_check,
            f_check,
            "check-pass",
            "check-pass-light.png",
            "check-pass-dark.png",
            capture_dir,
            viewports,
            images,
        )

        # Snapshot invariance: timestamp stays fixed after theme change & idle wait
        ts_before = f_check.locator("#snapshot-label").inner_text()
        p_check.wait_for_timeout(50)
        set_theme_and_settle(p_check, f_check, "dark")
        dark_bg = f_check.evaluate("() => getComputedStyle(document.body).backgroundColor")
        assert dark_bg == "rgb(19, 20, 25)", dark_bg
        set_theme_and_settle(p_check, f_check, "light")
        light_bg = f_check.evaluate("() => getComputedStyle(document.body).backgroundColor")
        assert light_bg == "rgb(252, 250, 245)", light_bg
        assert f_check.locator("#snapshot-label").inner_text() == ts_before
        checks["check_card_snapshot_invariance"] = True
        checks["theme_switching"] = True

        # Reused check sub-check
        p_check.evaluate(
            "(payload) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { structuredContent: payload } })",
            fixtures["check_reused"],
        )
        reused_text = f_check.locator("#check-card").inner_text()
        assert "Reused earlier evidence" in reused_text, reused_text
        assert "Reused" in reused_text, reused_text
        assert "cr-prev-01" in reused_text, reused_text
        p_check.set_viewport_size({"width": 680, "height": MAX_INLINE_HEIGHT})
        f_check.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")
        assert_inline_card_bounds(f_check, 680, "check-reused 680px")
        p_check.set_viewport_size({"width": 360, "height": MAX_INLINE_HEIGHT})
        f_check.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")
        assert_inline_card_bounds(f_check, 360, "check-reused 360px")
        p_check.set_viewport_size({"width": 680, "height": MAX_INLINE_HEIGHT})
        f_check.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")
        checks["check_card_pass_and_reused"] = True

        # Failing check with long multi-line output + test failures omission
        p_check.evaluate(
            "(payload) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { structuredContent: payload } })",
            fixtures["check_fail"],
        )
        fail_text = f_check.locator("#check-card").inner_text()
        for expected in (
            "magistr-workflow clippy",
            "Fail",
            "Exit 101",
            "2.9s",
            "6 failed",
            "+3 more failing tests omitted",
        ):
            assert expected in fail_text, f"Missing {expected!r} in failing check card: {fail_text}"
        assert f_check.locator("#failures-list .failure-item").count() == 3
        banner_text = f_check.locator("#truncation-banner").inner_text()
        raw_lines = fixtures["long_fail_details"].splitlines()
        assert raw_lines[0].strip() == f"$ {fixtures['fail_command']}"
        assert raw_lines[1].startswith("[exit ")
        stripped_lines = raw_lines[2:]
        full_stripped = "\n".join(stripped_lines)
        kept_tail = "\n".join(stripped_lines[-9:])
        assert len(kept_tail) <= 900, f"Expected 9-line tail <= 900 chars, got {len(kept_tail)}"
        expected_omitted_lines = len(stripped_lines) - 9
        expected_omitted_chars = len(full_stripped) - len(kept_tail)
        expected_banner = (
            f"Output shortened · {expected_omitted_lines} earlier lines omitted "
            f"({expected_omitted_chars:,} characters)"
        )
        assert expected_banner in banner_text, f"Expected {expected_banner!r}, got {banner_text!r}"
        output_metrics = f_check.evaluate(
            """() => {
              const pre = document.getElementById('output-body');
              const st = getComputedStyle(pre);
              return {
                scrollTop: pre.scrollTop,
                scrollHeight: Math.ceil(pre.scrollHeight),
                clientHeight: Math.ceil(pre.clientHeight),
                maxHeight: st.maxHeight,
                overflowY: st.overflowY
              };
            }"""
        )
        assert output_metrics["scrollTop"] == 0, output_metrics
        assert output_metrics["scrollHeight"] <= output_metrics["clientHeight"], output_metrics
        assert output_metrics["maxHeight"] == "none", output_metrics
        assert output_metrics["overflowY"] in ("visible", "auto"), output_metrics
        fail_out = f_check.locator("#output-body").inner_text()
        assert "could not compile `magistr-workflow`" in fail_out, fail_out
        assert "step-01" not in fail_out, "Expected head lines to be omitted in failing tail output"
        assert not f_check.locator("#reused-pill").is_visible()
        assert not f_check.locator("#stale-pill").is_visible()
        assert_size_changed_valid(p_check)

        capture_inline_themes(
            p_check,
            f_check,
            "check-fail",
            "check-fail-light.png",
            "check-fail-dark.png",
            capture_dir,
            viewports,
            images,
        )

        # Worst-case 9 wrapped output lines + 5 long Rust failures + long command at 680px and 360px
        p_check.evaluate(
            "(payload) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { structuredContent: payload } })",
            fixtures["check_fail_worst"],
        )
        assert "+2 more failing tests omitted" in f_check.locator("#check-card").inner_text()
        p_check.set_viewport_size({"width": 680, "height": MAX_INLINE_HEIGHT})
        f_check.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")
        assert_inline_card_bounds(f_check, 680, "check-fail-worst 680px")
        p_check.set_viewport_size({"width": 360, "height": MAX_INLINE_HEIGHT})
        f_check.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")
        assert_inline_card_bounds(f_check, 360, "check-fail-worst 360px")
        p_check.set_viewport_size({"width": 680, "height": MAX_INLINE_HEIGHT})
        f_check.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")
        checks["check_card_fail_truncation_and_bounds"] = True

        # Stale check & isError check
        p_check.evaluate(
            "(payload) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { structuredContent: payload } })",
            fixtures["check_stale"],
        )
        stale_text = f_check.locator("#check-card").inner_text()
        assert "Stale" in stale_text and "marked stale" in stale_text, stale_text
        p_check.evaluate(
            "() => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { isError: true, content: [{ type: 'text', text: JSON.stringify({ kind: 'operation_failed', message: 'Check command could not start.' }) }] } })"
        )
        err_text = f_check.locator("#check-card").inner_text()
        assert "Error" in err_text and "Check command could not start." in err_text, err_text
        assert "{" not in err_text and "operation_failed" not in err_text, err_text
        checks["check_card_stale_and_error_states"] = True

        assert_inline_sandbox_clean(p_check, f_check)
        p_check.close()

        # ── 2. step-receipt.html ──
        p_rcpt, f_rcpt = open_inline_view_page(context, receipt_html, handle_route, page_errors)
        assert_size_changed_valid(p_rcpt)
        checks["step_receipt_handshake_and_size"] = True

        p_rcpt.evaluate(
            "() => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-input', params: { arguments: { step_id: 'agy-inline-cards' } } })"
        )
        assert f_rcpt.locator("#loading-dot").is_visible()
        assert "Finishing step..." in f_rcpt.locator("#receipt-card").inner_text()

        # Dense finished step receipt
        p_rcpt.evaluate(
            "(payload) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: payload })",
            fixtures["step_receipt_dense"],
        )
        f_rcpt.locator("#loading-dot").wait_for(state="hidden")
        dense_text = f_rcpt.locator("#receipt-card").inner_text()
        for expected in (
            "STEP RECEIPT",
            "Inline check cards and finished-step receipts in Antigravity",
            "Implement",
            "Done",
            "Snapshot · Completed 2026-12-05 23:56:15 UTC",
            "Elapsed: 18m 15s",
            "6 passed",
            "1 failed",
            "6 updates",
            "3 artifacts",
            "Reused",
            "+3 more checks omitted (7 total at completion)",
            "+3 more progress updates omitted (6 total at completion)",
            "check-card.html",
            "step-receipt.html",
            "app_views.rs",
        ):
            assert expected in dense_text, f"Missing {expected!r} in step receipt: {dense_text}"
        assert f_rcpt.locator("#checks-list .mini-row").count() == 4
        first_check_text = f_rcpt.locator("#checks-list .mini-row").first.inner_text()
        assert "optional doc links" in first_check_text and "Fail" in first_check_text, first_check_text
        assert f_rcpt.locator("#progress-list .mini-row").count() == 3
        assert f_rcpt.locator("#artifacts-list .artifact-chip").count() == 3
        artifacts_h = f_rcpt.evaluate(
            "() => Math.ceil(document.getElementById('artifacts-list').getBoundingClientRect().height)"
        )
        assert artifacts_h <= 92, f"Expected 3 compact artifact items <= 92px, got {artifacts_h}px"
        assert_size_changed_valid(p_rcpt)

        capture_inline_themes(
            p_rcpt,
            f_rcpt,
            "step-receipt",
            "step-receipt-light.png",
            "step-receipt-dark.png",
            capture_dir,
            viewports,
            images,
        )
        checks["step_receipt_dense_and_omissions"] = True

        # Fallback without _meta["magistr/stepReceipt"] + isError
        p_rcpt.evaluate(
            "(payload) => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: payload })",
            fixtures["step_receipt_fallback"],
        )
        fb_text = f_rcpt.locator("#receipt-card").inner_text()
        for expected in (
            "Verify plain StepOutput fallback rendering",
            "3 checks recorded at completion.",
            "2 progress updates recorded at completion.",
            "1 artifact recorded at completion.",
        ):
            assert expected in fb_text, f"Missing {expected!r} in fallback receipt: {fb_text}"
        p_rcpt.set_viewport_size({"width": 680, "height": MAX_INLINE_HEIGHT})
        f_rcpt.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")
        assert_inline_card_bounds(f_rcpt, 680, "step-receipt-fallback 680px")
        p_rcpt.set_viewport_size({"width": 360, "height": MAX_INLINE_HEIGHT})
        f_rcpt.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")
        assert_inline_card_bounds(f_rcpt, 360, "step-receipt-fallback 360px")
        p_rcpt.set_viewport_size({"width": 680, "height": MAX_INLINE_HEIGHT})
        f_rcpt.evaluate("() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))")

        p_rcpt.evaluate(
            "() => window.__sendToView({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: { isError: true, content: [{ type: 'text', text: JSON.stringify({ kind: 'required_checks_failed' }) }] } })"
        )
        err_rcpt = f_rcpt.locator("#receipt-card").inner_text()
        assert "Error" in err_rcpt and "required checks pass" in err_rcpt, err_rcpt
        assert "required_checks_failed" not in err_rcpt and "{" not in err_rcpt, err_rcpt
        checks["step_receipt_fallback_and_error"] = True

        assert_inline_sandbox_clean(p_rcpt, f_rcpt)
        checks["zero_tools_call"] = True
        p_rcpt.close()

        assert not network_requests, f"External network requests detected: {network_requests}"
        assert not page_errors, f"Uncaught page errors detected: {page_errors}"
        checks["zero_network_and_storage"] = True

        browser.close()

    receipt = {
        "schema": 1,
        "suite": "inline-cards",
        "renderer": renderer,
        "renderer_version": renderer_version,
        "timestamp": datetime.now(timezone.utc).isoformat(),
        "views": {
            "check-card.html": {
                "uri": "ui://magistr/check-card.html",
                "html_sha256": sha256_bytes(check_bytes),
                "html_bytes": len(check_bytes),
            },
            "step-receipt.html": {
                "uri": "ui://magistr/step-receipt.html",
                "html_sha256": sha256_bytes(receipt_bytes),
                "html_bytes": len(receipt_bytes),
            },
        },
        "viewports": viewports,
        "images": images,
        "checks": checks,
        "passed": all(checks.values()),
    }
    if capture_dir is not None and write_receipt:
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
    parser.add_argument(
        "--suite",
        choices=["overview", "inline-cards", "all"],
        default="all",
        help="Which MCP App view verification suite to run (default: all)",
    )
    args = parser.parse_args()

    if args.suite == "overview":
        receipt = run_overview_checks(args.capture_dir)
        print(
            f"PASS: MCP App overview view verified ({receipt['renderer']} {receipt['renderer_version']}, "
            f"{receipt['html_bytes']} bytes, {len(receipt['checks'])} checks)"
        )
        return 0

    if args.suite == "inline-cards":
        receipt = run_inline_cards_checks(args.capture_dir, write_receipt=True)
        views = receipt["views"]
        print(
            f"PASS: MCP App inline cards verified ({receipt['renderer']} {receipt['renderer_version']}, "
            f"check-card.html {views['check-card.html']['html_bytes']} bytes, "
            f"step-receipt.html {views['step-receipt.html']['html_bytes']} bytes, "
            f"{len(receipt['checks'])} checks)"
        )
        return 0

    overview_receipt = run_overview_checks(args.capture_dir, write_receipt=False)
    inline_receipt = run_inline_cards_checks(args.capture_dir, write_receipt=False)
    if args.capture_dir is not None:
        combined = {
            "schema": 1,
            "suite": "all",
            "renderer": inline_receipt["renderer"],
            "renderer_version": inline_receipt["renderer_version"],
            "timestamp": datetime.now(timezone.utc).isoformat(),
            "overview": {
                "html_sha256": overview_receipt["html_sha256"],
                "html_bytes": overview_receipt["html_bytes"],
                "checks": overview_receipt["checks"],
            },
            "inline_cards": {
                "views": inline_receipt["views"],
                "checks": inline_receipt["checks"],
            },
            "viewports": {**overview_receipt["viewports"], **inline_receipt["viewports"]},
            "images": {**overview_receipt["images"], **inline_receipt["images"]},
            "checks": {
                **{f"overview.{k}": v for k, v in overview_receipt["checks"].items()},
                **{f"inline_cards.{k}": v for k, v in inline_receipt["checks"].items()},
            },
            "passed": overview_receipt["passed"] and inline_receipt["passed"],
        }
        (args.capture_dir / "receipt.json").write_text(json.dumps(combined, indent=2) + "\n", encoding="utf-8")
    total_checks = len(overview_receipt["checks"]) + len(inline_receipt["checks"])
    print(
        f"PASS: MCP App overview and inline cards verified ({inline_receipt['renderer']} {inline_receipt['renderer_version']}, "
        f"overview {overview_receipt['html_bytes']} bytes, "
        f"check-card {inline_receipt['views']['check-card.html']['html_bytes']} bytes, "
        f"step-receipt {inline_receipt['views']['step-receipt.html']['html_bytes']} bytes, "
        f"{total_checks} checks)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
