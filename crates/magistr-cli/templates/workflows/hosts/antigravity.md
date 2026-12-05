## Antigravity adapter

Read root `AGENTS.md`, `.magistr/project.json`, and the plugin's rules under
`.agents/plugins/magistr/rules/`. Project skills live in
`.agents/plugins/magistr/skills/` and invoke with `/`.

Direct Magistr tools (`context`, `search`, `read`, `edit`, `write`,
`arrange_steps`, `start_step`, `record_progress`, `check_step`, `finish_step`,
`discover`, and `execute`) load eagerly from the `magistr` plugin connection.
Reach remaining Magistr operations through `discover` and `execute`. Use
Antigravity's web search tool (`search_web`) for external research and
`ask_question` when clarifying choices with the user.

Run `/next` and `/roadmap` in the current conversation. For `/next-loop`,
complete exactly one `/next` iteration, write the handoff, and stop; open a
fresh conversation for the next task instead of chaining in the same context or
using compaction as a substitute. Note that `/goal` keeps one conversation
working across tasks: even under `/goal`, finish one task completely (including
verification and commit) before starting the next.

During init, preserve existing Claude, Codex, and other host files, along with
project configuration and native state. Verify plugin validity
(`agy plugin validate --strict`), skill discovery, and read-only MCP
connectivity without starting a plan iteration.
