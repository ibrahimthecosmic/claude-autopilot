# M2 — Control socket, hooks, status line, planner skeleton, log

Status: Done 2026-12-09 · Branch: `m2-control-socket` · Opened 2026-12-09

## Goal
The wrapper hears the session: hooks and the status line report to it over
the control socket, the pure planner turns those events into a turn state,
every event and action is logged, and `claude-autopilot status` shows it.
It still types nothing (I1).

## Exit gate
e2e: a fake claude calling the hook and status line commands drives the
planner's turn state; live: the user's status line looks unchanged;
`claude-autopilot status` shows the snapshot; probe: a sandboxed Bash
reaches the socket (D11).

## Tasks
- [x] T1 Spec gaps found at opening, fixed (`spec` skill) and logged as a D-entry: own subcommands (`hook`, `statusline`, `status`, `request`) in the launch rule and their clash with a one-word prompt; `status` from outside the session (no `CLAUDE_AUTOPILOT_SOCK`: every live wrapper in the runtime directory); hook commands use the wrapper's absolute path; the shell that runs the user's status line; the agent guide moves to M3; Acceptance names M2's tests — done when the spec says so; touches `specs/`.
- [x] T2 Core: protocol messages (`event`/`request` families, one JSON line each way), hook and snapshot parsing with per-field validation (missing or ill-typed → unknown), and the planner skeleton: `Planner::on_event(event, now) → Vec<Action>` with Starting/Busy/Settling/Idle, the 3 s settle timer, other-session events dropped, `/clear` adopting the new session id, subagent events ignored, Esc/Ctrl-C while Busy → Settling, Busy > 2 h logged, background tasks recorded — done when unit tests cover each rule; touches `claude-autopilot-core` (adds serde_json, `Value` only, no derive).
- [x] T3 Binary: runtime directory (0700, refused with another owner or mode → plain pass-through, logged), control socket (`<pid>.sock`, 0600, stale file unlinked, path exported as `CLAUDE_AUTOPILOT_SOCK`), log file with its header lines (no log → no action), non-blocking connections with the 1 s read deadline and 2 s reply, timers on `CLOCK_BOOTTIME`, user keystrokes classified for the planner; all in the existing poll loop — done when tests cover each; touches `claude-autopilot`.
- [x] T4 Settings: the wrapper's `--settings` file (hooks for every event in the spec table, `statusLine` → `claude-autopilot statusline`, `autoContinueAtUsageLimit: false`, runtime directory in the sandbox's allowed Unix sockets), merged into the user's own `--settings` (path or inline JSON; theirs win except those keys); the user's `statusLine` resolved from local project, project and user settings → `CLAUDE_AUTOPILOT_STATUSLINE`, `padding`/`refreshInterval` kept — done when the merge and resolution rules have tests; touches both crates (merge rule pure: core).
- [x] T5 Client subcommands: `hook <event>` and `statusline` (send the event, give up after 3 s, degrade to a silent exit 0; `statusline` then runs the user's command on the same stdin and prints its output unchanged), and `status` (state, snapshot figures, log path) — done when tests cover each, including no socket and a dead socket; touches `claude-autopilot`.
- [x] T6 e2e: a fake claude that calls the hook and status line commands as Claude Code would drives the planner through Starting → Busy → Settling → Idle, `status` shows its snapshot, another session's events and subagent events change nothing — done when the tests named in the spec's Acceptance pass; touches `claude-autopilot` tests.
- [x] T7 Probe in a real wrapped session, recorded in a D-entry (spec changed where it is wrong): a sandboxed Bash reaches the socket with the allowlist entry; `autoContinueAtUsageLimit: false` takes effect from `--settings` (the docs scope it to user and managed settings); the shell Claude Code runs a `statusLine` command with (T5 uses a provisional `sh -c` until then).
- [x] T8 Live check (user): own status line unchanged under the wrapper; `claude-autopilot status` from another terminal shows the snapshot; idle wrapper 0% CPU over 60 s and RSS under 5 MB (I6); README "Status" updated.

## Notes
- User choices at opening (2026-12-09): serde_json through `Value` only, no derive; the agent guide moves to M3 with the requests it describes, so M2's hooks print nothing (the status line still prints the user's own).
- T1 (D13): client subcommands win over a one-word prompt; `status` asks every socket outside a session; messages ≤ 64 KiB with only the used fields; ≤ 16 connections; the status line starts the user's command before sending.
- T2: Claude Code's docs (statusline, hooks) checked against the spec: `SessionStart` source `fork`, adoption on `resume`/`fork`, snapshots do not move the settle period, the user's `--settings` first in the `statusLine` search, `sandbox.network.allowUnixSockets` documented for macOS only (T7 decides Linux). Library errors are hand-written enums (D14).
- T3: the integration harness gives every test its own `XDG_RUNTIME_DIR` and `XDG_STATE_HOME` (a first run wrote five logs to the real `~/.local/state`; removed). The fake claude prints `SOCK:` and runs `run:<command>` lines, for T5/T6; it keeps partial input across `read -t` timeouts (a lost first byte made a test flaky).
- T4: Claude Code's docs checked: hooks merge across settings sources (so the wrapper's are added, never replacing the user's), an omitted matcher matches every occurrence, hook `timeout` is in seconds (default 600), `CLAUDE_CONFIG_DIR` moves the user settings (as cswap uses it). The harness also isolates `CLAUDE_CONFIG_DIR` and runs the wrapper in the test directory; the fake prints `STATUSLINE:` and `ARGS:` (now with the wrapper's `--settings` first).
- T5: `statusline` execs the user's command after handing the snapshot to `statusline --send` (a helper copy, output discarded): the command's output, status and signals are its own, and no parent-death signal is needed (that would have taken a new `unsafe` `pre_exec`). Clients skip the real-claude lookup. `request` prints "not available" and exits 2 until M3.
- T7/T8 (D15): live run, sandbox on through the user's `--settings`: sandboxed Bash got `status`; the statusLine shell is `/bin/sh`; status line unchanged; idle wrapper 2.6 MB RSS, no CPU over 60 s. `autoContinueAtUsageLimit` is not shown in `/config`, so whether `--settings` sets it could not be seen: moved to B2 (verify in M4 at a real limit), with the user's agreement 2026-12-09.
- Typing, notices, requests other than `status`, compaction: M3. Nothing is typed in M2.

## Outcome
Landed: the runtime directory and control socket in the relay's poll loop
(non-blocking connections, 1 s deadline, timerfd on `CLOCK_BOOTTIME`), the
log, the pure core (`protocol`, `hook`, `snapshot`, `planner`, `settings`,
`status`, `keys`, `utc`), the wrapper's `--settings` file merged with the
user's, the user's status line resolved and run unchanged, and the client
subcommands `hook`, `statusline` and `status` (`request` waits for M3).
The wrapper types nothing yet (I1).
Exit gate: e2e `crates/claude-autopilot/tests/it/session.rs` and the
release lane (`scripts/check --all`, `.tmp/logs/check-all-20261209T151012Z.log`,
77 tests, cargo deny clean); live (D15): the user's status line unchanged,
`claude-autopilot status` showing the snapshot from another terminal and
from a sandboxed Bash, idle wrapper 2.6 MB RSS and no CPU over 60 s.
Follow-up: B2 (`autoContinueAtUsageLimit` from `--settings`, verify in M4).
