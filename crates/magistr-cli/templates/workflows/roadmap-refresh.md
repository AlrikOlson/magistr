---
name: roadmap-refresh
description: Research and update a focused part of Magistr's native plan without implementing features. Use for {{invoke}}roadmap-refresh or requests to revisit priorities, refresh stale plans, or research the project's direction.
---

# Refresh a Magistr plan area

Apply [craft](../craft/SKILL.md) and its runtime contract. Use **magistr** native
plan/reasoning tools, **magistr** workspace code grounding, and the host's web
tools. Do one focused research pass without starting an implementation goal.

1. Start with the user's topic. For a correction, call `plan_status` with
   `query` set to a distinctive phrase from the old direction. This searches titles,
   descriptions and acceptance criteria across active tasks. Include an exact
   `feature` or `status` only when the scope calls for it. For a whole-plan
   audit start with `{}` and include finished statuses separately if needed.
   When no topic was supplied, use the overview to choose one stale area.
   Follow each non-null `next_page` as the exact arguments to `plan_status`.
   Collect matching IDs before editing. If the plan changed during paging,
   repeat the original read. Use `plan_get` on relevant IDs (up to 20 per
   call) and read pertinent prior decisions. Stop on an empty plan.
2. Ground real entry points, dependencies, and current behavior with workspace.
   Use `decision_record` to capture the question, the user's direction and
   any exceptions together. Link affected tasks to the decision with
   `plan_link` and identify evidence that could change the plan.
3. Research current primary sources for APIs, versions, alternatives, and
   limitations. Compare findings against code and acceptance criteria. Record
   findings as evidence arrives, including changed conclusions, uncertainty,
   and refuted ideas, following the shared runtime's reasoning guidance.
4. Apply scoped descriptive, acceptance, and dependency corrections with
   `plan_update_task`. Put discoveries in `idea` by default; use
   `plan_link` for evidence. Mark work obsolete only with supporting evidence
   and within the user's requested scope.
5. `plan_reprioritize` records an ordering proposal; it does not apply it.
   Use the advertised mutation tools to apply priority/status changes already
   authorized by the user. Otherwise present the concrete proposal for review.
6. Synthesize the recorded findings and add `plan_record_refresh` provenance.
   Honor the runtime's plan/export policy. Report changes, remaining proposals,
   evidence, and the next useful decision. Stop without implementing a task.

Preserve active implementation goals and the existing shared state store.
