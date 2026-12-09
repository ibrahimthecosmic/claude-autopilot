#!/usr/bin/env bash
# PreToolUse hook (Bash, Edit, Write, NotebookEdit): the rules prose could not
# keep, enforced whatever the session remembers. A denial names the rule and
# the way through. Reads the hook JSON on stdin; needs jq.
#
#   1. Truncated builds: a build or test piped into head/tail is refused
#      (the run is repeated when the cut-off part matters); use scripts/logged.
#   2. Tests are evidence: a commit that removes test assertions or test
#      functions, or adds #[ignore] / .skip without a backlog number, is
#      refused unless prefixed AW_TEST_EDIT_OK=1 after saying why in chat.
#   3. Outward-facing git: push, force, tag push, hard reset, clean -f and
#      gh release/merge ask the user first.
#   4. Freeze, then measure: while scripts/logged --heavy holds the lock, an
#      edit to anything but plans/, docs/, specs/, .claude/ and root *.md is
#      refused (it would void the run). .tmp/edit-ok overrides.
# GUARD in .claude/aw/config picks the rules (a project with its own hook for
# one of them turns ours off).
set -u
command -v jq >/dev/null || exit 0
root=$(git -C "${CLAUDE_PROJECT_DIR:-.}" rev-parse --show-toplevel 2>/dev/null) || exit 0
cd "$root" || exit 0
input=$(cat)
tool=$(jq -r '.tool_name // empty' <<<"$input")
GUARD="pipe tests git freeze"
# shellcheck source=/dev/null
[ -f .claude/aw/config ] && . .claude/aw/config
on() { [[ " $GUARD " == *" $1 "* ]]; }

decide() { # decision reason
  jq -n --arg d "$1" --arg r "$2" '{hookSpecificOutput: {hookEventName: "PreToolUse",
    permissionDecision: $d, permissionDecisionReason: $r}}'
  exit 0
}

heavy_run() {
  [ -e .tmp/heavy.lock ] && ! flock -n .tmp/heavy.lock true 2>/dev/null
}

case "$tool" in
  Edit | Write | NotebookEdit)
    path=$(jq -r '.tool_input.file_path // .tool_input.notebook_path // empty' <<<"$input")
    case "$path" in "$root"/*) rel=${path#"$root"/} ;; *) exit 0 ;; esac
    case "$rel" in
      plans/* | docs/* | specs/* | .claude/* | .agents/* | .tmp/*) exit 0 ;;
      */*) ;;
      *.md) exit 0 ;;
    esac
    if on freeze && heavy_run && [ ! -e .tmp/edit-ok ]; then
      decide deny "Freeze, then measure: a heavy run ($(cat .tmp/heavy.lock.owner 2>/dev/null)) is using this tree and an edit to $rel can void it. Wait for it to end. If the edit cannot affect it, say why in chat and create .tmp/edit-ok (delete it after)."
    fi
    ;;
  Bash)
    cmd=$(jq -r '.tool_input.command // empty' <<<"$input")

    # 1. A build or test piped into head/tail.
    if on pipe && grep -Eq '(cargo|nextest|scripts/check|scripts/gate|pnpm|npm|deno|pytest|go test|make)\b[^|]*\|[[:space:]]*(head|tail)\b' <<<"$cmd"; then
      decide deny "Never pipe a build or test through head/tail: the cut-off part is what you will need. Run it as scripts/logged <name> <command…> (one summary line; full log in .tmp/logs/<name>-latest.log), then grep or read the log."
    fi

    # 3. Outward-facing or destructive git and gh.
    if on git && { grep -Eq '(^|[;&|[:space:]])git[[:space:]]+(-C[[:space:]]+[^[:space:]]+[[:space:]]+)?(push|reset[[:space:]]+--hard|clean[[:space:]]+-[a-zA-Z]*f)' <<<"$cmd" ||
      grep -Eq '(^|[;&|[:space:]])gh[[:space:]]+(release|pr[[:space:]]+merge|repo[[:space:]]+(delete|edit))' <<<"$cmd"; }; then
      decide ask "Outward-facing or destructive (AGENTS.md \"Ground rules\": stop and ask): confirm with the user."
    fi

    # 2. Commits that weaken tests.
    if on tests && grep -Eq '(^|[;&|[:space:]])git([[:space:]]+-C[[:space:]]+[^[:space:]]+)?[[:space:]]+commit' <<<"$cmd" &&
      ! grep -q 'AW_TEST_EDIT_OK=1' <<<"$cmd"; then
      if grep -Eq 'commit[^;&|]*[[:space:]](-[a-zA-Z]*a[a-zA-Z]*|--all)([[:space:]]|$)' <<<"$cmd"; then range=(HEAD); else range=(--cached); fi
      tests=(':(glob)**/tests/**' ':(glob)**/tests.rs' ':(glob)**/*_test.*' ':(glob)**/*.test.*' ':(glob)**/*.spec.*' ':(glob)**/test_*.py')
      diff=$(git diff "${range[@]}" -U0 --no-color -- "${tests[@]}" 2>/dev/null)
      removed=$(grep -E '^-[^-]' <<<"$diff" | grep -cE 'assert|expect\(|#\[test\]|#\[tokio::test|\b(it|test)\(' )
      ignored=$(grep -E '^\+[^+]' <<<"$diff" | grep -E '#\[ignore|\.skip\(|\.only\(|@pytest\.mark\.skip' | grep -vcE 'B[0-9]+')
      if [ "${removed:-0}" -gt 0 ] || [ "${ignored:-0}" -gt 0 ]; then
        decide deny "Tests are evidence (AGENTS.md \"Ground rules\"): this commit removes or changes $removed assertion/test lines and adds $ignored skip/ignore without a backlog number. If the test was wrong, not the code, say so in chat with the reason, then prefix the command with AW_TEST_EDIT_OK=1. An ignore needs a backlog item number in its reason."
      fi
    fi
    ;;
esac
exit 0
