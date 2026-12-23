# claude-autopilot specs

`claude-autopilot` runs an interactive Claude Code session unattended: compaction
with instructions, account switching at usage limits, waits on long processes,
and poweroff. Overview: `specs/autopilot.md` "Overview".

The contract: every area is specified here before it is built, and a spec
changes in the same commit as the behaviour it describes. Procedure: `spec`
skill. Template: `specs/TEMPLATE.md`.

## Index

| Spec | Covers | Milestone | Status |
| ---- | ------ | --------- | ------ |
| [autopilot.md](autopilot.md) | the wrapper, control socket, hooks, status line, requests, notices, planner, compaction, quota and account switching, waits, poweroff, configuration | M1–M5 | Implemented |
| [accounts.md](accounts.md) | the account policy (ranked, quota and excluded accounts, thresholds per account), switch-back, the policy file and the accounts screen | M6 | Implemented |
| [switching.md](switching.md) | several wrapped sessions and one account: gathering before a switch, the peer files, the switch record | M8 | Implemented |

Statuses: Draft → Accepted (reviewed, questions resolved; code may start) →
Implemented (shipped; *Built:* notes record deviations) → Superseded (names
its successor).

## Invariants

Every spec is written against these; specs and commits cite them by number.

- **I1 — Transparent.** When no autopilot action is due, the wrapped
  session behaves as plain `claude`: every argument, byte, key, resize,
  signal and the exit status pass through; non-interactive invocations
  exec the real binary directly.
- **I2 — Never types over a person.** Nothing is typed into the session
  while Claude's turn runs or may still be running (Busy, Settling), or
  within `IDLE_GUARD` of a user key.
- **I3 — Once, and logged first.** Each request acts at most once (a
  notice may be re-delivered, capped, until it is acted on); every typed
  input and external action (account switch, poweroff) is written to the
  log before it happens, and none happens if the log cannot be written.
- **I4 — No quota polling.** Usage figures come from the status line;
  `cswap list` runs only to choose an account (at most once per account
  decision).
- **I5 — Fail safe.** Unknown state, missing data, a timeout or a failed
  command leads to doing nothing and logging it, never to a guess that
  types. Poweroff happens only when allowed at launch and requested, after
  the turn ended and `POWEROFF_DELAY` passed with no activity.
- **I6 — Light.** An idle wrapper blocks on events: no periodic wake-ups
  except pending deadlines, no CPU, RSS under 5 MB.

## Glossary

The names the code uses. Use them in specs, module headers and identifiers
alike: one term, one meaning.

| Term | Meaning |
| ---- | ------- |
| wrapper | the `claude-autopilot` process that owns the terminal and the pty |
| session | the real `claude` process the wrapper runs |
| leader | this binary run as `claude-autopilot-leader` on the pty: the session's parent, so that Ctrl-Z can stop it |
| turn | Claude working on one prompt: `UserPromptSubmit` to `Stop` |
| Starting / Busy / Settling / Idle / Compacting / Waiting | the planner's turn state |
| control socket | the wrapper's Unix socket; `CLAUDE_AUTOPILOT_SOCK` |
| runtime directory | where the control socket and the `--settings` file live: `$XDG_RUNTIME_DIR/claude-autopilot/` |
| client subcommand | `hook`, `statusline`, `status`, `request`, `accounts`: this binary's own commands, never starting a session (all but `accounts` talk to a wrapper) |
| snapshot | the latest status line JSON (rate limits, context) |
| request | Claude asking the wrapper for an action (`claude-autopilot request …`) |
| notice | text the wrapper delivers to Claude through a hook, once |
| planner | the pure state machine in the core crate: events in, actions out |
| account | a cswap slot (one Claude login) |
| window | a usage limit period: `five_hour` or `seven_day` |
| exhausted / available | an account with a window at or above / all windows below its threshold for that window |
| account policy | the modes, ranks and thresholds in force (`specs/accounts.md`); none: every account alike |
| policy file | `~/.config/claude-autopilot/accounts`, the account policy's one home |
| mode | how the wrapper may use an account: `ranked`, `quota` or `off` (excluded) |
| rank | a `ranked` account's place in the file, 1 the top |
| threshold | an account's percent at which a window makes it exhausted, one per window (5-hour, 7-day): its own, the file's default, or `QUOTA_WARN_AT` (`QUOTA_WEEKLY_WARN_AT` for the 7-day one) |
| eligible | an account the check may switch to: not current, not `off`, fetched now, every window below its threshold |
| switch-back | a switch, at an account check, up to a higher-ranked account that has reset |
| known available-at | when an account frees up, as this wrapper last learned it |
| accounts screen | `claude-autopilot accounts`, the full-screen policy editor |
| available-at | when an exhausted account's limiting windows all reset |
| account-move dialog | Claude Code's two prompts after an account change, answered by the wrapper only after its own switch |
| gathering | wrappers getting their sessions compacted before one of them switches the account |
| peer / live | another wrapper of this user / one whose lock file is held |
| wanter | a wrapper whose account check waits to switch |
| ready | a peer that a switch may move now |
| switch record | the last switch made by a wrapper, read by the others |
| screen | the wrapper's grid of the session's terminal cells, fed every output byte |
| continue message | the text typed after compaction so Claude resumes |
| wait condition | a pid exit, a file appearing or a timeout that wakes a waiting session |
| guard | the `IDLE_GUARD` rule (I2) |

## Single sources of truth

Each fact below is written in one spec only; others point to it.

| Fact | Home |
| ---- | ---- |
| Hook events, control protocol, requests, notices | `specs/autopilot.md` "Design" |
| Configuration keys and defaults | `specs/autopilot.md` "Configuration" |
| The policy file's format and the account choice | `specs/accounts.md` |
| Coordination between wrappers | `specs/switching.md` |
| User-facing usage | `README.md` (points to the spec for details) |
