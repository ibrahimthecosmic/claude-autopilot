#!/usr/bin/env bash
# UserPromptSubmit and PostToolUse hook: when the context passes HANDOFF_AT
# (.claude/aw/config: tokens such as 350k, or a percent of CONTEXT_WINDOW
# such as 35%), tell the agent to stop starting new work and run the
# handoff skill. The threshold is capped at 85% of the window, so it fires
# before Claude Code compacts on its own. It says so once at the threshold
# and again every tenth of the window above it; a compaction (the context
# drops below the threshold) re-arms it. The size is the last main-thread
# response's input tokens (fresh, cache read, cache written), which is what
# the status line shows. HANDOFF_AT=0 turns it off. Never blocks anything.
input=$(cat)
# claude-autopilot watches the context itself and tells the agent through
# its own hooks; a second notice would only repeat it.
[ -n "${CLAUDE_AUTOPILOT_SOCK:-}" ] && exit 0
root=$(git -C "${CLAUDE_PROJECT_DIR:-.}" rev-parse --show-toplevel 2>/dev/null) || root="${CLAUDE_PROJECT_DIR:-.}"
cd "$root" || exit 0
HANDOFF_AT=350k; CONTEXT_WINDOW=400000
# shellcheck source=/dev/null
[ -f .claude/aw/config ] && . .claude/aw/config
window=$CONTEXT_WINDOW
case "${HANDOFF_AT:-0}" in
  *%) limit=$(( ${HANDOFF_AT%\%} * window / 100 )) ;;
  *[kK]) limit=$(( ${HANDOFF_AT%[kK]} * 1000 )) ;;
  *[mM]) limit=$(( ${HANDOFF_AT%[mM]} * 1000000 )) ;;
  *) limit=$(( HANDOFF_AT )) ;;
esac 2>/dev/null || exit 0
[ "${limit:-0}" -gt 0 ] 2>/dev/null || exit 0
[ "$limit" -le $(( window * 85 / 100 )) ] || limit=$(( window * 85 / 100 ))

transcript=$(jq -r '.transcript_path // empty' <<<"$input")
session=$(jq -r '.session_id // "session"' <<<"$input" | tr -cd 'A-Za-z0-9_-')
event=$(jq -r '.hook_event_name // "UserPromptSubmit"' <<<"$input")
[ -f "$transcript" ] || exit 0

used=$(tac "$transcript" | grep -m 40 '"usage"' |
  jq -s '[.[] | select(.type == "assistant" and (.isSidechain | not)) | .message.usage
          | (.input_tokens // 0) + (.cache_read_input_tokens // 0) + (.cache_creation_input_tokens // 0)]
         | first // 0' 2>/dev/null)
[ -n "$used" ] && [ "$used" -gt 0 ] 2>/dev/null || exit 0
pct=$((used * 100 / window))

state=".tmp/context-watch/$session"
mkdir -p .tmp/context-watch
if [ "$used" -lt "$limit" ]; then rm -f "$state"; exit 0; fi
level=$(( (used - limit) / (window / 10) ))                 # 0 at the threshold, then every tenth
[ "$(cat "$state" 2>/dev/null)" = "$level" ] && exit 0
echo "$level" > "$state"

msg="Context is at $((used / 1000))k tokens (${pct}% of ${window}); the handoff threshold is $((limit / 1000))k (HANDOFF_AT=${HANDOFF_AT} in .claude/aw/config). Start no new task. Finish or park the current step, then run the handoff skill and give the user the /compact Keep/Drop line. If the user said to continue past it, say the figure once and go on."
jq -n --arg e "$event" --arg m "$msg" '{hookSpecificOutput: {hookEventName: $e, additionalContext: $m}}'
