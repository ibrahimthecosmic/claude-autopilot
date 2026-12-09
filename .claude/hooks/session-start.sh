#!/usr/bin/env bash
# SessionStart hook (startup, resume, clear, compact): prints the brief
# orientation, which Claude Code adds to the context. After a compaction this
# re-grounds the session in the committed state and the handoff.
root=$(git -C "${CLAUDE_PROJECT_DIR:-.}" rev-parse --show-toplevel 2>/dev/null) || root="${CLAUDE_PROJECT_DIR:-.}"
AW_SCRIPTS=scripts
# shellcheck source=/dev/null
[ -f "$root/.claude/aw/config" ] && . "$root/.claude/aw/config"
[ -x "$root/$AW_SCRIPTS/orient" ] && "$root/$AW_SCRIPTS/orient" --brief
exit 0
