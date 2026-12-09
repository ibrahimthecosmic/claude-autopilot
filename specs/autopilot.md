# Autopilot

Milestone: M1–M5 · Code: `crates/claude-autopilot` (wrapper, I/O),
`crates/claude-autopilot-core` (the planner)

## Overview

`claude-autopilot` runs an interactive Claude Code session unattended, for
example overnight. It is aliased as `claude`: it starts the real `claude`
under a pseudo-terminal with every argument, and passes keys, output,
resizes, signals and the exit code through, so the session behaves as
plain `claude` does. Around that it does the things a person at the
keyboard would otherwise have to do:

1. **Compaction with instructions.** When the context passes the handoff
   threshold, or when Claude asks for it, Claude writes its handoff and
   hands the wrapper its compaction instructions; the wrapper types
   `/compact`, a hook supplies the instructions, and after compaction the
   wrapper types a continue message.
2. **Usage limits.** Before the 5-hour or weekly limit of the current
   account runs out, the wrapper tells Claude; Claude writes its handoff
   and asks for compaction; the wrapper compacts, switches to an account
   with quota left (`cswap switch`) and continues. With no account left it
   switches to the one that resets soonest and waits for the reset.
3. **Long processes.** Before waiting hours on a process (pglive's quality
   lane), Claude asks for compaction *without* continue: the session waits
   with a small context, so waking up does not re-read a large context
   whose prompt cache has expired.
4. **Power off.** When the user asked for it, Claude asks the wrapper to
   power the machine off once its last turn has ended.

Claude cannot run `/compact` itself (built-in commands other than a few are
not reachable through the Skill tool), and no other process can send a
command into a running session (cross-session messages arrive as plain
text). Typing into the terminal is the only unattended route, so the
wrapper owns the terminal.

## Goals and non-goals

- Goal: an overnight session needs nobody at the keyboard for compaction,
  account switching, limit waits, long-process waits or poweroff.
- Goal: indistinguishable from plain `claude` when no autopilot action is
  due (I1).
- Goal: light: event-driven, no CPU while idle, a few MB of memory (I6).
- Goal: works in any project; projects from agentic-workflow get extra
  integration (handoff skill, context-watch).
- Non-goal: Windows and macOS (Linux only: pidfd, inotify, systemd).
- Non-goal: calling Anthropic APIs, or managing accounts itself (that is
  cswap's job; the wrapper calls `cswap`).
- Non-goal: deciding *what* to keep in a compaction: Claude writes the
  instructions; the wrapper only carries them.
- Non-goal: driving several sessions at once from one wrapper.

## Design

### Processes and channels

```
terminal ⇄ wrapper (claude-autopilot) ⇄ pty ⇄ claude (real binary)
                 ▲  control socket                 │ hooks, status line,
                 └──────────────────────────────────┘ Bash tool (requests)
```

- **Wrapper**: the long-lived process. Owns the pty master, the user's
  terminal (raw mode) and the **control socket**. Runs the planner.
- **Session**: the real `claude` process, child of the wrapper, on the pty
  slave as its controlling terminal.
- **Control socket**: a Unix stream socket at
  `$XDG_RUNTIME_DIR/claude-autopilot/<wrapper pid>.sock` (mode 0600, the
  directory 0700). Its path is exported to the session as
  `CLAUDE_AUTOPILOT_SOCK`, so hooks, the status line and Claude's Bash tool
  inherit it. Protocol: one JSON line request, one JSON line reply, then
  close. Replies within 2 s; a client gives up after 3 s and degrades to a
  no-op (a hook never blocks Claude Code).
- **Log**: `$XDG_STATE_HOME/claude-autopilot/<UTC start>-<pid>.log`
  (default `~/.local/state/…`): one line per event and action, written
  before the action is taken (I3). `claude-autopilot status` prints its
  path.

### Real binary and pass-through

- The real binary is `CLAUDE_AUTOPILOT_CLAUDE` if set, else the first
  `claude` on `PATH` whose canonical path is not this executable.
- **Direct exec, no wrapper**, when any of: stdin or stdout is not a tty;
  an argument is `-p`, `--print`, `-v`, `--version`, `-h` or `--help`; the
  first positional argument is a Claude Code subcommand (`mcp`, `config`,
  `update`, `doctor`, `install`, `setup-token`, `plugin`, `migrate-installer`,
  the list kept in one place in the code); `CLAUDE_AUTOPILOT=off`.
- **Wrapped**: the wrapper adds one `--settings <file>` (written to the
  runtime directory) holding its hooks and status line. If the user passed
  `--settings` too, the wrapper merges its keys into a copy of the user's
  value (theirs win, except `statusLine` and the hook entries it adds).
- **Terminal**: the user's terminal goes to raw mode for the session and
  is restored on every exit path (normal exit, signal, panic). The pty
  takes the terminal's size at start and on every `SIGWINCH`.
- **Signals**: `SIGHUP`, `SIGTERM` and `SIGINT` (when not from the
  keyboard) are forwarded to the session. When the session exits, the
  wrapper restores the terminal and exits with the session's status (128 +
  signal for a killed session).

### Hooks and status line (installed through `--settings`)

All are subcommands of the same binary: `claude-autopilot hook <event>`
and `claude-autopilot statusline`. Each reads Claude Code's JSON on stdin,
sends one message on the control socket and prints what the event needs.
Without `CLAUDE_AUTOPILOT_SOCK`, or when the socket fails, each prints
nothing and exits 0 (the status line still runs the user's command).

| Event | Tells the wrapper | Prints |
| ----- | ----------------- | ------ |
| `SessionStart` (startup, resume) | session id, transcript path | the **agent guide**: a short paragraph saying the session runs under autopilot and how to make requests |
| `SessionStart` (compact) | compaction finished | "Compacted by autopilot; read <handoff> first" when a request named one |
| `UserPromptSubmit` | turn started (Busy) | pending notices, as `additionalContext` |
| `PostToolUse` | still Busy | pending notices, as `additionalContext` |
| `Stop` | turn ended (Idle) | when a notice is pending and `stop_hook_active` is false: `{"decision":"block","reason":<notice>}` so Claude handles it before stopping |
| `StopFailure` | turn ended on an API error, with `error` | nothing |
| `PreCompact` | compaction starting, `trigger` | the pending request's instructions, if any (stdout becomes the compaction instructions) |
| `PostCompact` | compaction finished | nothing |

**Status line**: `claude-autopilot statusline` sends the JSON it receives
(the **snapshot**: `rate_limits`, `context_window`, `session_id`) to the
wrapper, then runs the user's own status line command with the same stdin
and prints its output unchanged. The user's command is resolved at start
from the settings Claude Code would use (local project, project, user) and
passed in `CLAUDE_AUTOPILOT_STATUSLINE`; none → nothing printed.

### Requests (Claude → wrapper)

Claude runs these with its Bash tool. Each replies with one line saying
what will happen, or why not.

- `claude-autopilot request compact [--then continue|wait] [--wait-pid N]
  [--wait-file PATH] [--timeout DUR] [--handoff PATH] (--file F | stdin)`:
  compact with the instructions in F (≤ 10,000 characters, Claude Code's
  cap for PreCompact output; longer → rejected). `--then continue`
  (default) types the continue message after compaction; `--then wait`
  does not. `--wait-pid`/`--wait-file` (with `--then wait`) make the
  wrapper wake Claude when process N exits or PATH appears, or at
  `--timeout`. `--handoff` names the file the continue message points to
  (default `.tmp/handoff.md` when it exists).
- `claude-autopilot request poweroff`: power off after the turn ends.
  Replies with whether logind allows it without a password (`CanPowerOff`
  is `yes`); `challenge` or `no` → rejected, so Claude can tell the user.
- `claude-autopilot request cancel`: drop pending requests.
- `claude-autopilot status`: the planner's state, the last snapshot's
  figures, pending requests and the log path (for people and Claude).

### Notices (wrapper → Claude)

A notice is text delivered once, through the next `UserPromptSubmit`,
`PostToolUse` or `Stop` hook (whichever comes first). Kinds:

- **Context**: the snapshot's context tokens (`context_window.current_usage`
  input + cache read + cache creation) passed `HANDOFF_AT`. Text: stop
  starting new work, finish or park the step, write the handoff, then
  `claude-autopilot request compact --file …`. Re-armed when the context
  drops below the threshold (after a compaction).
- **Quota**: `rate_limits.five_hour` or `.seven_day` `used_percentage` ≥
  `QUOTA_WARN_AT` on the current account. Text names the window, the
  percentage, the reset time (UTC) and whether another account has quota;
  then the same handoff-and-compact instruction. Once per (account,
  window, `resets_at`).

### Planner (core, pure)

`claude-autopilot-core` holds the planner: `Planner::on_event(event, now)
→ Vec<Action>`. Events: snapshot, hook events, requests, user keystroke,
timer, pid exit, file appeared, command result, session exit. Actions:
type text, queue notice, run `cswap list`, run `cswap switch N`, power
off, set a timer, log. The wrapper performs actions and feeds results back
as events. No I/O, no clock: `now` is an argument.

**Turn state**: `Busy` from `UserPromptSubmit` to `Stop`/`StopFailure`;
`Idle` after; `Compacting` from typing `/compact` (or `PreCompact`) to
`SessionStart(compact)`/`PostCompact`; `Waiting` while a wait condition,
limit reset or poweroff delay runs.

**Typing** happens only in `Idle`, and only when the user typed nothing for
`IDLE_GUARD` (I2). The wrapper types the text, waits 300 ms, then sends
`\r` (the exact sequence is confirmed in M1; see D-entry). A typed command
that gets no reaction (no `PreCompact` within 60 s for `/compact`, no
`UserPromptSubmit` within 30 s for a message) is retried once, then
abandoned with a log line and a notice.

**Compaction flow** (request with `--then continue`):

1. Request stored (Claude is Busy: it ran the command).
2. `Stop` → Idle → guard passes → type `/compact`.
3. `PreCompact` → reply with the instructions → `Compacting`.
4. `SessionStart(compact)` or `PostCompact` → **account check** (below) →
   type the continue message: `Autopilot: compaction done. Read <handoff>
   and continue the task.`
5. With `--then wait`: no continue message; arm the wait condition. When it
   fires and the session is Idle *and no turn ran since the compaction*
   (Claude's own watcher may already have woken it), type `Autopilot: the
   process you waited for has ended (<pid or path>). Read <handoff> and
   continue.` A turn that ran meanwhile cancels the wake.

**Account check** (after every compaction, and on a limit failure):

- The current account is **exhausted** when either window's
  `used_percentage` ≥ `QUOTA_WARN_AT` in the latest snapshot taken on it
  (snapshots older than the last switch are ignored).
- Not exhausted → nothing.
- Exhausted → `cswap list --json`. **Available** accounts: `usageStatus`
  `ok` and every window < `QUOTA_WARN_AT`. Pick the one with the lowest
  maximum window percentage (ties: lowest slot number); `cswap switch N`;
  continue.
- None available → pick the account whose **available-at** (the latest
  `resetsAt` among its windows ≥ `QUOTA_WARN_AT`) is earliest, switch to
  it, and wait until available-at + `RESET_MARGIN`; then continue.
- Compaction happens before the switch because the prompt cache belongs
  to the account: compacting on the new account would read the whole
  context uncached.

**Limit hit without a handoff** (`StopFailure` with `error: rate_limit`):
compaction itself needs quota, so the order reverses: account check
(switch, or wait for the reset), then type `/compact` with the pending
request's instructions or, without one, the fallback instructions (keep
the task, every user decision, the handoff path, the next step), then the
continue message.

**Poweroff**: after the request, the next `Stop` starts `POWEROFF_DELAY`.
Any keystroke or new turn cancels it. At the deadline: log, then
`systemctl poweroff`.

### Configuration

Environment variables, or `~/.config/claude-autopilot/config` (`KEY=value`
lines, shell-style comments). Environment wins.

| Key | Default | Meaning |
| --- | ------- | ------- |
| `HANDOFF_AT` | `.claude/aw/config` if present, else `350k` | context notice threshold: tokens or a percent of `CONTEXT_WINDOW` |
| `CONTEXT_WINDOW` | aw config, else `1000000` | window size for percentages |
| `QUOTA_WARN_AT` | `90` | percent of a usage window that triggers the notice and makes an account exhausted |
| `RESET_MARGIN` | `5m` | wait past a reset before continuing |
| `IDLE_GUARD` | `30s` | no typing within this long after a user keystroke |
| `POWEROFF_DELAY` | `60s` | wait after the last turn before powering off |
| `CSWAP` | `cswap` | the cswap binary |
| `CLAUDE_AUTOPILOT_CLAUDE` | `PATH` lookup | the real claude binary |
| `CLAUDE_AUTOPILOT` | on | `off`: exec claude directly |

## Decisions

- Wrapper types into a pty — the only unattended route to `/compact`;
  rejected: cross-session messages (plain text only), Remote Control
  (needs a person), `claude -p --resume` (not for a running session) (D1)
- Instructions travel through the `PreCompact` hook's stdout, the wrapper
  types bare `/compact` — typing multi-line text into the TUI would submit
  early; rejected: `/compact <text>` typed (D2)
- Quota from the status line JSON, cswap only to choose an account — no
  usage API polling and no 429s; rejected: polling `cswap list` (D3)
- Compact, then switch — the prompt cache is per account; reversed only
  when the limit was already hit (D4)
- Rust, one binary for wrapper, hooks and status line, event loop on
  `poll` — light and consistent with cswap; rejected: Go (GC, larger RSS),
  Python (startup per hook) (D5)

## Edge cases and failure modes

- Hooks from `--settings` replace project hooks instead of merging →
  deliver hooks through a session plugin (`--plugin-dir`) instead
  (probe in M1, D-entry records the outcome).
- The user types while a typed command is pending → typing is deferred
  until `IDLE_GUARD` passes again; a half-typed line of theirs is never
  appended to (guard covers it).
- Compaction fails or never starts → retry once, then a notice and Idle;
  the session is left as is.
- Session exits while a request or wait is pending → nothing is typed;
  pending poweroff is dropped (a crash must not power off) and logged.
- No snapshot yet (status line not run) → no quota decisions; limit
  failures still trigger the account check with `cswap list`.
- `cswap` missing or failing → log, notice to Claude, and wait for the
  current account's reset instead of switching.
- Snapshot from before a switch → ignored for the new account.
- Clock jumps (suspend/resume) → timers are deadlines on the monotonic
  clock; reset times come from the wall clock and are re-checked on wake.
- Two wrappers in one project → independent sockets (per pid); each only
  drives its own session.
- Request while not under autopilot → `request` exits 2 with "not running
  under claude-autopilot".

## Interactions

- cswap: `cswap list --json` (schemaVersion 1: `accounts[].number`,
  `usageStatus`, `usage.fiveHour|sevenDay.{pct,resetsAt}`) and
  `cswap switch <n>`, which takes effect on the next message without a
  restart.
- agentic-workflow projects: `context-watch.sh` stays silent under
  `CLAUDE_AUTOPILOT_SOCK` (the wrapper owns the context notice); the
  `handoff` skill runs `claude-autopilot request compact` instead of
  printing a `/compact` line when under autopilot.

## Acceptance

Tests are named when the milestone that builds them opens.

- Pass-through: arguments, output, resize and exit code match plain
  claude (fake claude under a pty).
- Non-interactive invocations exec directly.
- A compaction request ends with `/compact` typed once, the instructions
  returned to `PreCompact`, and the continue message typed once.
- `--then wait` types nothing after compaction; the wait condition wakes
  exactly once, and not at all after a turn ran.
- No typing within `IDLE_GUARD` of a keystroke, nor while Busy.
- Quota notice once per window and reset; account choice per the rules;
  no-account wait until available-at + margin.
- `StopFailure(rate_limit)` → switch, then compact, then continue.
- Poweroff only after Stop + delay, cancelled by activity, dropped on exit.
- Idle wrapper: 0% CPU over 60 s, RSS < 5 MB.
