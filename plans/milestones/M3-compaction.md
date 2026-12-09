# M3 — Compaction: requests, notices, continue, waits

Status: Done 2026-12-09 · Branch: `m3-compaction` · Opened 2026-12-09

## Goal
Compaction: requests, context notice, continue, wait conditions;
agentic-workflow integration. The wrapper now types: `/compact` with
Claude's instructions, then a continue message, or nothing and a wait
woken by a pid exit, a file or a timeout.

## Exit gate
e2e with fake claude; live: one real early compaction ends with Claude
continuing from its handoff, and one `--then wait` woken by a pid exit.

## Tasks
- [x] T1 Spec gaps found at opening, fixed (`spec` skill), logged as a D-entry where a choice was made: how a hook's printed output travels back in the wrapper's reply; the configuration M3 reads (`HANDOFF_AT`, `CONTEXT_WINDOW`, `IDLE_GUARD`, the config file and `.claude/aw/config` format; the rest of "Configuration" stays M5); the agent guide, notice and fallback texts; staging (`request poweroff` M5, the quota notice M4); the re-type-after-transcript rule; Acceptance names M3's tests — done when the spec says so; touches `specs/`.
- [x] T2 Core: requests — `request compact|cancel` arguments parsed (pure), protocol messages for them, the one pending slot (replace says so), rejections (Compacting, > 10,000 characters, `--wait-*` without `--then wait`), `status` showing the pending request and waits — done when unit tests cover each rule; touches `claude-autopilot-core`.
- [x] T3 Core: typing and compaction in the planner — `Type` actions under the typing rules (Idle/Waiting, 3 s since an event, `IDLE_GUARD`, clean input line or Ctrl-U first, Vim off, text then `\r` after 500 ms), `PreCompact` (wrapper's, user's, auto with pending or fallback instructions), Compacting until `PostCompact`/`SessionStart(compact)` (10 min cap, `StopFailure` fails it), the continue message, no blind retries (60 s / 30 s) — done when unit tests cover each rule in "Typing" and "Compaction"; touches `claude-autopilot-core`.
- [x] T4 Core: notices and hook output — context notice (`HANDOFF_AT` clamped to 85%, again every 10%), failure notices, at most 3 deliveries 2 min apart, held while a compact is pending or Compacting, cleared on compaction; delivered as `additionalContext` (`UserPromptSubmit`, `PostToolUse`) or a `Stop` block; never to subagent events; the agent guide on `SessionStart` and the post-compact handoff line — done when unit tests cover each; touches `claude-autopilot-core`.
- [x] T5 Core: waits — `--then wait` arms pid, file and timeout (12 h default); the wake message typed once under the typing rules; other turns do not cancel it, `cancel` or a new request does; the 60 s wall-clock wake only while waiting — done when unit tests cover each; touches `claude-autopilot-core`.
- [x] T6 Binary: the `request` CLI (`--file` or stdin, the pidfd opened at request time and passed with `SCM_RIGHTS`, exits 0/1/2/3), hook clients printing the wrapper's output, the configuration loaded and logged — done when tests cover each; touches `claude-autopilot` (rustix `net` feature, no new crate).
- [x] T7 Binary: the loop performs the new actions — typing into the pty, the pidfd and inotify waits, the wall-clock timer; e2e with the fake claude: a requested compaction types `/compact`, returns the instructions to `PreCompact` and types the continue message once; `--then wait` wakes once on a pid exit; a notice reaches the fake through a hook — done when the tests named in the spec pass; touches `claude-autopilot`.
- [x] T8 agentic-workflow integration: `context-watch.sh` silent under `CLAUDE_AUTOPILOT_SOCK`; the `handoff` skill runs `claude-autopilot request compact` instead of printing a `/compact` line when under autopilot — in this repository's `.claude/` and in agentic-workflow's template (another repository: ask before committing there).
- [x] T9 Live check (user): one real early compaction ends with Claude continuing from its handoff; one `--then wait` woken by a pid exit; README "Status" updated.

## Notes
- The binary already depends on rustix: `pidfd_open` (process), inotify (fs) and `SCM_RIGHTS` (net, a feature to enable) cover T6/T7 without a new crate.
- T1 (D16, user 2026-12-09): no retype after a missed reaction (transcript check is B3); `request` paths are made absolute by the CLI against its own cwd. A hook's output travels in the reply's `print`, counted delivered when written. `.claude/aw/config` is read as `KEY=value` lines, never sourced. A typed compaction ends in Settling. Empty test modules for M3's Acceptance files exist so the doc check passes; tasks fill them.
- T2: the planner answers requests itself (`Input::Request` in, `Action::Reply` out; `status` stays in the wrapper, which adds pid, cwd and log). `Compacting` exists: any `PreCompact` enters it, `PostCompact`/`SessionStart(compact)` ends it (typed → Settling, auto mid-turn → Busy); events in between change nothing. T3 adds the 10 min cap and `StopFailure`. Bad `request` arguments are usage errors (exit 2); the wrapper re-checks with `Compact::check`.
- T3: typing lives in `planner/typing.rs`; `Action::Write` bytes are queued by the control channel and written by the relay after each poll (so the typed path already reaches the pty; T7 adds the e2e tests). Keys: `keys::Keys::enter_last` makes a read ending in Enter clean the line. `--then wait` currently only records the request (`waiting`); T5 arms it. Failure notices queue in `failures` (T4 delivers them). `config::Config` holds the values with defaults; T4 reads them.
- T4: notices in `planner/notices.rs`; the planner prints through `Action::Reply(Reply::Print)` (guide on every main-thread `SessionStart`, the handoff line once after a typed compaction). `config::read` takes the sources as text (`Sources { env, user_file, aw_file }`), so the binary only reads files and passes them (T6). The context notice is cleared by an accepted compact request and by any compaction.
- T5: waits in `planner/waits.rs`. The planner asks for the wall clock with `Timer::Wall`; the wrapper answers with `Input::Wall(unix secs)` (done in `control.rs`). `Action::Watch(Pid|File)` and `Action::Unwatch` are only logged by the binary until T7 adds the pidfd and inotify watches; the pidfd comes from the request (T6).
- T6: the `request` client is `src/request.rs`; `client::start_with_fd` sends a pidfd with `SCM_RIGHTS` and the control reads with `recvmsg` (rustix `net`). The wrapper keeps the pidfd beside the pending request (`request_pidfd`) and moves it to `wait_pidfd` on `Watch(Pid)`; T7 polls it. The log header now lists each config value with its source instead of "settings: built-in defaults". The harness isolates `XDG_CONFIG_HOME` and clears `HANDOFF_AT`, `CONTEXT_WINDOW`, `IDLE_GUARD`.
- T7: watches live in `src/watch.rs` (pidfd; inotify on the parent for `CREATE|MOVED_TO`, existence decides); `control.rs` polls them between the listener and the connections. The e2e tests play Claude Code from the test (`session::Session` runs the hooks in the fake), so the fake claude is unchanged.
- T8: done here; the same change is in agentic-workflow (template hook and skill, plus a case in its tests/run.sh; 75 passed), committed there as a356a9d (user go-ahead).
- T9: run by Claude at the user's request, driving a real Claude Code 2.1.340 session (Haiku) in a pty from a script in the session scratchpad. Both phases passed (`/compact` typed 2, continue 1, wake 1). It found that the `/compact`'s own `prompt_id`, reported after the compaction, made the planner go Busy until `idle_prompt` (60 s late); fixed in c1ca148 and re-run: Idle 3 s after each compaction.

## Outcome
Landed: requests (`request compact|cancel|poweroff`, the one pending slot,
the pidfd passed with `SCM_RIGHTS`), typing under the typing rules, the
compaction flow (the wrapper's, the user's and auto `PreCompact`, the
continue message, no retype: D16), notices (context, failure) delivered
through hooks, the agent guide, waits (pidfd, inotify, wall-clock timeout),
configuration from the environment and two files, and the agentic-workflow
integration (here and in its template, a356a9d there).
Exit gate: e2e `crates/claude-autopilot/tests/it/compaction.rs`; release
lane `.tmp/logs/check-all-20261209T162042Z.log` (126 tests, cargo deny
clean); live (T9, real Claude Code 2.1.340): an early compaction asked for
by Claude, continued from its handoff, and a `--then wait` woken by a pid
exit, each typed once. The live run found the `/compact` prompt_id bug
(c1ca148); the spec stays Accepted until M5 completes it.
Follow-up: none new; B3 (transcript check before a retype) stays open.

