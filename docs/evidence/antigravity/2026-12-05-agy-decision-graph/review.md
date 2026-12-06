# Iteration Review: `agy-decision-graph` (Decision Graph MCP App View)

- **Task:** `agy-decision-graph` — "A full page in the Antigravity App shows decision notes, investigations and the tasks they link to"
- **Renderer:** Headless Playwright `chromium 153.0.8010.12` (Windows WebKit browser revision is not installed locally)
- **Embedded view:** `crates/magistr-workflow/src/mcp/views/decision-graph.html` (`122,583` bytes, SHA-256 `4015d57a64138648429174836940c42173d845009e7791094d0ea0009201d0b6`)
- **Capture timestamp:** `2026-12-06T02:59:24.636597+00:00`
- **Receipt:** `docs/evidence/antigravity/2026-12-05-agy-decision-graph/receipt.json`

## Visual Inspection & Checklist

Every refreshed capture below was opened and inspected at full frame (`1280px` width with full-page height sized so no content, inspector section, or badge clipped).

| Capture | Viewport | Theme | Image SHA-256 | Result |
| --- | --- | --- | --- | --- |
| `decision-graph-overview-light.png` | `1280x1150` | Light | `5dbfab9ccda74c9fa405895d7695ef7193095c1284d23c3dde080c4f9c598784` | Pass |
| `decision-graph-overview-dark.png` | `1280x1150` | Dark | `6ad6e73ab867ad238a9e5e862d31125cbc3124a8cda87aaa32ca695367a41068` | Pass |
| `decision-graph-selected-note-light.png` | `1280x1174` | Light | `732c538ffd0d619fcec2dc4363f7991b5f40613ca6ce5592cc3e5a5a829e1dc0` | Pass |
| `decision-graph-selected-note-dark.png` | `1280x1174` | Dark | `453683508fdb8d759f34643469ea00e65052d0a11dcb418bb5e22eb9e2096fde` | Pass |
| `decision-graph-merged-investigation-light.png` | `1280x1213` | Light | `0f7100b0f84d64571e343489aa5c7bd03fd00dcc74abf1317b68791384f4e52a` | Pass |
| `decision-graph-merged-investigation-dark.png` | `1280x1213` | Dark | `2654ef69e45c9e275185d7bd0000c347b0c21ee55e20678e5fcb42177c365d8e` | Pass |

### Concrete Observations

1. **Chronological order, lane separation & SVG attachment geometry:**
   - Notes render strictly in chronological `#1..#14` order with zero clipping, horizontal scroll, or text collision.
   - Main-line notes (`#1, #2, #4, #10, #11, #13, #14`) run down Lane 0 cleanly.
   - Parallel investigations occupy non-overlapping lanes: `Virtual window scroll sync` (`Open`, Lane 1, `#2 -> #3 -> #7`), `App entrypoint surface check` (`Merged into #10`, Lane 2, `#4 -> #5 -> #8 -> #10`), and `Prose regex task linker` (`Abandoned`, dashed Lane 3, `#4 -> #6 -> #9` ending with a horizontal termination cap below `#9`). Once Lane 1 finishes at `#7`, `Keyboard focus polish` (`Open`, `#10 -> #12`) forks cleanly from `#10` onto Lane 1.
   - All SVG fork curves (`#2 -> #3`, `#4 -> #5`, `#4 -> #6`, `#10 -> #12`) and merge curve (`#8 -> #10`) originate and terminate cleanly at the exact node circle centers without slicing through hollow node interiors.
2. **Selected note inspector & structured links (`decision-graph-selected-note-{light,dark}.png`, overview `#13`/`#14`):**
   - Selecting `#5` highlights the row and displays the complete inspector in plain product language (`QUESTION`, `CONTEXT`, `EVIDENCE`, `CONCLUSION`, `NEXT ACTION` with structured tool/parameters/expected output, `RATIONALE`, `DEPENDENCIES & REVISIONS`, and `LINKED TASKS AND STEPS`), plus clickable investigation/parent/merge jumps (`From #4`, `Merged into #10`) and dependency/revision jumps (`#4 Supports`, `#2 Revises`, `#8/#10 Referenced by`).
   - Structured links show `run_status` step progress (`Progress #2`, `agy-decision-graph-views`), active `PlanRecord.refs` (`Decision graph`), plus older `done` (`> 8` `recent_done`, `#13` showing `1 link`) and `retired` (`#14` showing `1 link`) tasks (`Linked items 8` overall). Prose-only references (e.g. `#11`) produce zero auto-inferred links.
3. **Merged investigation view (`decision-graph-merged-investigation-{light,dark}.png`):**
   - Selecting merge target `#10` highlights the target node and clearly connects both `Investigation merged here: App entrypoint surface check · #8` and `Investigation started here: Keyboard focus polish (Open) · #12`, with high contrast across both light (`#fcfaf5` / `#29272e`) and dark (`#131419` / `#f5f3ee`) themes.
4. **Pinned filter, cross-log navigation, error extraction & 1,000-note scale (verified in suite):**
   - Pinned notes (`#1`, `#8`, `#12`) display distinct outer gold rings and `Pinned` pills, filter cleanly via `Pinned (3)`, and restore context via `Show in graph` (including cross-log `archive-probe` <-> default log jumps without blanking the inspector).
   - `execute` failures inspect failing receipt diagnostics before `composition.rs` stop boilerplate, and the 1,000-note fixture virtualizes to fewer than 80 DOM rows while supporting `ArrowDown`, `PageDown`, `End` (`#1000`), `Home` (`#1`), and `p` with zero horizontal overflow.

### Limitations & Host Note

- Screenshots were captured in Playwright headless Chromium (`153.0.8010.12`) using an MCP Apps `iframe srcdoc` JSON-RPC 2.0 host harness because Windows WebKit is not installed locally and interactive Antigravity App desktop checks require an unlocked interactive `WinSta0\Default` session.
- Automated Playwright checks covered 11 `decision-graph` checks (48 total across `--suite all`), and focused Rust unit and duplex MCP wire-parity tests covered `AppViews`, `UnifiedService`, `unified_mcp::Service`, and `MagistrService`.

## Verdict

**PASS** — Layout, typography, light/dark contrast, SVG fork/merge attachment geometry, abandoned termination cue, pinned indicators, plain product language, and unclipped inspector detail all meet visual review standards.
