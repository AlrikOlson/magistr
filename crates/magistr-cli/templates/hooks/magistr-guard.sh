#!/bin/sh
# magistr guard hook — scaffolded by `magistr init`.
#
# Wired from .claude/settings.json as:
# - a Stop hook (`stop`),
# - a PreToolUse hook on Bash (`commit`: gating git commit on recorded checks,
#   and routing grep, rg, find and sed over the workspace to Magistr workspace
#   while leaving them free for paths outside it and for piped output),
# - a PreToolUse hook on Edit/Write/MultiEdit/NotebookEdit (`write`, refusing
#   writes under a frozen tree declared in .magistr/legacy-gui-ratchet.json),
# - a UserPromptSubmit hook (`turn`: injects per-turn outside-change context
#   on stdout without blocking), and
# - a PostToolUse hook on Read (`read`: records built-in reads in workspace
#   state without blocking).
#
# Forwards the hook JSON on stdin to `magistr guard`, forwarding stdout
# (`hookSpecificOutput` JSON) straight to Claude Code while capturing stderr.
# Exits 2 with the reason on stderr to block. A magistr that is missing from
# PATH, or predates `guard` or the requested event, allows through and says so
# — an old binary must never freeze a session.
event="${1:?usage: magistr-guard.sh <stop|commit|write|turn|read>}"
bin="${MAGISTR_BIN:-magistr}"

if ! command -v "$bin" >/dev/null 2>&1; then
  echo "magistr-guard: '$bin' is not on PATH; allowing (install magistr to enforce)" >&2
  exit 0
fi

exec 3>&1
err=$("$bin" guard "$event" "${CLAUDE_PROJECT_DIR:-.}" 2>&1 1>&3)
rc=$?
exec 3>&-

case "$err" in
  *"unrecognized subcommand"*|*"unexpected argument"*|*"invalid value"*)
    echo "magistr-guard: the magistr on PATH has no 'guard $event' verb; allowing (upgrade magistr to enforce)" >&2
    exit 0
    ;;
esac

[ -n "$err" ] && printf '%s\n' "$err" >&2
[ "$rc" -eq 2 ] && exit 2
exit 0
