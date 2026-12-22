---
name: pitfalls
description: Pre-flight checklist of this project's recurring traps and failure signatures — mistakes made more than once that fail silently or cost hours. Read BEFORE writing or changing an integration test, the fake claude in the test harness, or anything that runs the wrapper or a client in a test, and when a failure matches a signature in the table.
---

# Pitfalls

Every entry was learned by paying for it. Counts in brackets: how many
independent times it bit. Scan the section before writing the code, not
after a test fails. Long evidence goes in `references/<topic>.md`; the
lines here are the whole checklist.

## Failure signatures → causes

Check this table before reading code to debug.

| Signature (what you see) | Cause | Fix |
| ------------------------ | ----- | --- |
| The fake claude prints a line with its start missing (`GOT:xit` for `exit`), now and then | bash `read -t` timed out mid-line and the partial bytes were dropped | Keep `part` on a timeout (status > 128) and prepend it to the next read |
| `state Settling -> Busy (new prompt_id)` in the log right after a compaction, and the next typing a minute late | Claude Code's status line reports the `/compact`'s own `prompt_id` after `PostCompact`; the fake never did | The first `prompt_id` after a compaction is no turn (fixed); for anything else timing-dependent, see the entry on the fake's limits |
| `Claude Code didn't start because this folder isn't trusted.` from a scripted session | Enter on the trust dialog chose its default, "No, exit" (D11) | Down, then Enter; `scripts/live-check` does it |
| A live check waits for a command's output on the screen and never sees it | Claude Code folds a Bash call into "Ran 1 shell command": its output is not drawn | Have Claude redirect the output to a file and read the file (`scripts/live-check` poweroff phase) |
| A prompt sent after a cancelled `/compact` starts another compaction (`PreCompact` with `custom_instructions` of the prompt's length) | Claude Code puts the cancelled `/compact` back on the input line, so the prompt becomes its arguments | Clear the line first (Ctrl-U), in scripts and by hand; `scripts/live-check cancel` does it |
| New log files under `~/.local/state/claude-autopilot`, or a test that passes here and fails elsewhere | a test ran the wrapper or a client with the user's real XDG or Claude Code settings directories | Start it through the harness (`start`, `start_with`, `client`), which isolates them |

## Traps

<!-- Entry format:

## <What goes wrong, as a rule> [<count>]

- Mechanism: why it fails, and why nothing tells you.
- Guard: the rule, stated so it can be followed.
- Example: `path/to/file.rs` `function` (where it bit, or the worked fix).
- ⚠ The inverse, if it exists: where applying the guard is itself the bug.

When an entry can become a lint, a test or a hook, make it one and shorten
the entry to a pointer.
-->

## The fake claude must keep partial input across `read -t` timeouts [1]

- Mechanism: bash runs a trap (the fake's `SIGWINCH` report) only between
  commands, so the fake reads in 0.1 s slices. A slice that times out
  mid-line leaves the bytes read so far in the variable; overwriting it on
  the next read loses the line's start. It shows only under load, as a
  flaky test.
- Guard: on a timeout, append `part` to a saved prefix; on a full line,
  use prefix + part and clear the prefix.
- Example: `crates/claude-autopilot/tests/it/harness.rs` `FAKE`.
- ⚠ A blocking `read` fixes the loss but the trap never runs, so the
  resize test fails.

## The fake claude's event order is a guess: check timing live [1]

- Mechanism: the fake claude and the e2e tests run hooks and status line
  reports in the order we believe Claude Code uses. Where Claude Code
  differs (a late status line report, an extra event around `/compact`)
  every test still passes and the real session misbehaves.
- Guard: a change that depends on the order or timing of Claude Code's
  events (around `/compact`, `SessionStart`, the status line, `Stop`)
  gets a `scripts/live-check` run before its milestone closes, and a
  finding becomes a unit test of the planner with the real order.
- Example: the `/compact` `prompt_id` (`planner/typing.rs`
  `end_compaction`, test `the_compacts_own_prompt_id_is_no_turn`); found
  only by the M3 live check.

## The screen grid must be checked against a real long capture [1]

- Mechanism: `core::screen` skips every sequence it does not model, so a
  missing one (a scroll region, an insert-lines) fails no unit test; the
  grid only drifts, over a long session, and the account-move dialog then
  goes unmatched (safely, but unanswered).
- Guard: a change to `crates/claude-autopilot-core/src/screen.rs` is
  checked by replaying a real `scripts/live-check` capture
  (`$TMPDIR/claude-autopilot-live/pty.out`, many turns, a `/compact`)
  through `Screen` in a scratch test and reading the final grid; it must
  match the terminal. Count the capture's CSI finals first: one the model
  skips is the first suspect. Captures hold emails: never commit one.
- Example: Claude Code scrolls its transcript with `DECSTBM` + `SU`;
  found by replaying the M4 live switch capture.

## live-check prompts never forbid what a later step asks for [1]

- Mechanism: Claude, and Claude Code's auto-mode classifier, both honour
  an earlier "do not touch X" over a later task that needs X, so the
  later step is blocked ("Destructive or Unwanted Actions") and the check
  fails for a reason that is not the wrapper's.
- Guard: a `scripts/live-check` prompt names only what to do now; a
  task file says the user asks for it.
- Example: the switch phase's "do not touch notes.txt" before a handoff
  asking to append to notes.txt (M4 T7 first rerun).

## Tests never touch the user's directories [1]

- Mechanism: the wrapper writes its log under `XDG_STATE_HOME` (else
  `~/.local/state`), its socket and settings file under `XDG_RUNTIME_DIR`,
  and reads Claude Code's settings from the cwd's `.claude/` and
  `CLAUDE_CONFIG_DIR` (else `~/.claude`). A test that inherits them writes
  into the user's machine and reads the user's own status line, and still
  passes.
- Guard: run the binary only through the harness: `start`/`start_with`
  set a per-test `run/`, `state/` and `config/` and the cwd; `client`
  removes the session variables. A new directory or variable the wrapper
  reads gets isolated in the harness in the same commit.
- Example: `crates/claude-autopilot/tests/it/harness.rs` `start_with`; a
  first M2 run left five logs in the real state directory.
- The same holds for the machine: `start_with` puts fake `busctl` and
  `systemctl` first on `PATH` and points `CSWAP` at a missing file, so no
  test asks logind, powers the machine off or switches the user's
  account. A new external command the wrapper runs gets its fake there in
  the same commit. Worst case:
  `CSWAP` (the harness points it at a missing path, or a test's fake):
  the real cswap is per user, so a test switching accounts would move
  every session of the user's.

